//! What really happened: starting, pausing and finishing work on a task, and
//! checking off Kaboome's own events. See ARCHITECTURE.md › Actual times.
//!
//! The plan lives in planned blocks, reality in worked and running ones (both are
//! `Block`s, see `BlockStatus`). Every operation here is a user action from the
//! app: written and approved in one step, then the plan is redone around it.

use jiff::{SignedDuration, Timestamp};

use crate::checklist::{self, Op, Tick};
use crate::crypto::AwsLc;
use crate::model::{Account, Block, BlockStatus, Item, Origin, Task, Transp, split_occurrence};
use crate::vault::{Result, Vault, VaultError};

/// Work shorter than this was a slip of the finger and leaves no trace.
pub const MIN_WORK: SignedDuration = SignedDuration::from_mins(1);
/// How long the checklist log of a recurring task keeps an occurrence.
const KEEP_TICKS: SignedDuration = SignedDuration::from_hours(24 * 62);

/// Where the snooze or mute of an overrun is kept (per device): `<running
/// block uid> <until>` or `<running block uid> run`.
const OVERRUN_QUIET: &str = "overrun.quiet";

/// When a free window was last dismissed on any of the person's devices (table
/// `meta`; synced, see `Syncer::reconcile_dismissed`).
const FREE_DISMISSED: &str = "free-window.dismissed";
/// How long that counts in a window that does not end.
const DISMISSED_FOR: SignedDuration = SignedDuration::from_hours(24);
/// How far ahead of now it may be: a sync counts from its start, and clocks differ.
const CLOCKS_APART: SignedDuration = SignedDuration::from_mins(10);

/// Whether a free window dismissed at `at` counts at `now`: not if that is still to
/// come, from a device whose clock is ahead. It would silence everything until then.
pub(crate) fn dismissal_counts(at: Timestamp, now: Timestamp) -> bool {
    at <= now + CLOCKS_APART
}

/// A running task past its estimate (see `Vault::overrun`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overrun {
    /// What start / finish act on (an occurrence `<uid>~<start>` for a recurring task).
    pub task_uid: String,
    pub task: String,
    pub estimate: SignedDuration,
    pub worked: SignedDuration,
    /// When the estimate ran out.
    pub since: Timestamp,
}

/// Times are kept to the second, like the files store them.
fn whole_second(t: Timestamp) -> Timestamp {
    Timestamp::from_second(t.as_second()).expect("within the valid range")
}

impl Vault {
    fn blocks(&self) -> Result<Vec<Block>> {
        Ok(self
            .snapshot_shared()?
            .values()
            .filter_map(|i| if let Item::Block(b) = i { Some(b.clone()) } else { None })
            .collect())
    }

    /// A task, or one occurrence of a recurring task (`<uid>~<start>`).
    fn task(&self, uid: &str) -> Result<Task> {
        let snap = self.snapshot_shared()?;
        if let Some((series, start)) = split_occurrence(uid) {
            return match snap.get(series) {
                Some(Item::Task(t)) if t.is_recurring() => Ok(t.occurrence_in(start, self.tz())),
                _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
            };
        }
        match snap.get(uid) {
            Some(Item::Task(t)) => Ok(t.clone()),
            _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
        }
    }

    /// What work on `uid` between `from` and `to` is booked on. Work on a routine is work on
    /// one of its days: the one whose window it falls into, else the nearest one of that
    /// date, and an open one before one that is done. Every other UID stays as it is.
    fn day_of_routine(&self, uid: &str, from: Timestamp, to: Timestamp) -> Result<String> {
        let (t, occurrence) = self.stored_task(uid)?;
        if occurrence.is_some() || !t.is_recurring() {
            return Ok(uid.to_owned());
        }
        let tz = self.tz();
        let day = crate::schedule::day_of(from, tz);
        let around = SignedDuration::from_hours(48);
        // Between the work and the window; nothing if they touch.
        let gap =
            |s: Timestamp, e: Timestamp| s.duration_since(to).max(from.duration_since(e)).max(SignedDuration::ZERO);
        t.planned_windows(tz, from - around, to + around)
            .into_iter()
            .filter(|(_, s, e)| {
                gap(*s, *e).is_zero() || [*s, *e].iter().any(|at| crate::schedule::day_of(*at, tz) == day)
            })
            .min_by_key(|(start, s, e)| (gap(*s, *e), t.done_at.contains(start), *s))
            .map(|(start, _, _)| t.occurrence(start).uid)
            .ok_or_else(|| VaultError::Invalid(t!("vault.routineNotOnDay", title = t.summary, day = day)))
    }

    /// What `finish_task` finishes for `task_uid`, and the running work that ends with it.
    /// Of a routine, the day that is running, also after midnight.
    pub fn finishing(&self, task_uid: &str, now: Timestamp) -> Result<(String, Option<Block>)> {
        let running = self.running()?.and_then(|mut r| {
            // Up to 0.3.0, `kb` started work on the routine itself.
            let of = self.day_of_routine(r.task_uid.as_deref()?, r.start, r.start).ok()?;
            let is_meant = of == task_uid || split_occurrence(&of).is_some_and(|(series, _)| series == task_uid);
            r.task_uid = Some(of);
            is_meant.then_some(r)
        });
        let uid = match &running {
            Some(Block { task_uid: Some(of), .. }) => of.clone(),
            _ => self.day_of_routine(task_uid, now, now)?,
        };
        Ok((uid, running))
    }

    /// The stored task behind `uid` (the series for an occurrence) and the
    /// occurrence's start, if it is one.
    fn stored_task(&self, uid: &str) -> Result<(Task, Option<Timestamp>)> {
        let (base, occurrence) = match split_occurrence(uid) {
            Some((series, start)) => (series, Some(start)),
            None => (uid, None),
        };
        match self.snapshot_shared()?.get(base) {
            Some(Item::Task(t)) if occurrence.is_none() || t.is_recurring() => Ok((t.clone(), occurrence)),
            _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
        }
    }

    /// Marks a task (or an occurrence) done or open again. A plain task that is
    /// done disappears: what remains is its worked time in the calendar. A
    /// recurring task only checks off the occurrence.
    pub fn set_task_done(&mut self, uid: &str, done: bool) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(uid)?;
        let before = t.clone();
        match occurrence {
            Some(start) => t.set_done_at(start, done),
            // Ending a routine is a change of the task (its editor), not a check mark.
            None if done && t.is_recurring() => {
                return Err(VaultError::Invalid(t!("vault.routineNeedsDay", title = t.summary)));
            }
            None if done => return self.delete_user_item(&t.uid),
            None => t.done = done,
        }
        if t != before {
            let (before, after) = (Item::Task(before), Item::Task(t));
            self.save_user_item(&after, false)?;
            self.forget_days(crate::history::taken_back(&before, &after))?;
        }
        Ok(())
    }

    /// Commits a task to a day (the user's decision), optionally to one focus
    /// block of that day; `None` takes it back to the list.
    pub fn commit_task(
        &mut self,
        uid: &str,
        mut day: Option<jiff::civil::Date>,
        block: Option<&str>,
        now: Timestamp,
    ) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(uid)?;
        // One occurrence of a routine: moved to another day (none: back to its own).
        if let Some(start) = occurrence {
            let before = t.moved.clone();
            let tz = self.tz().clone();
            t.set_moved(start, day, &tz);
            if t.moved != before {
                self.save_user_item(&Item::Task(t), false)?;
                self.replan(now)?;
            }
            return Ok(());
        }
        if t.is_recurring() {
            return Err(VaultError::Invalid(t!("vault.commitRecurring")));
        }
        let block = match (day, block) {
            (Some(d), Some(b)) => match self.snapshot_shared()?.get(b) {
                // After midnight in hours that began the day before, the block counts
                // to that day: so does the task meant for it.
                Some(Item::Block(fb)) if fb.is_focus() => {
                    let counts_to = crate::schedule::work_day(&self.states()?, fb.start, self.tz());
                    if d != counts_to && d != crate::schedule::day_of(fb.start, self.tz()) {
                        return Err(VaultError::Invalid(t!("vault.focusBlockNotOnDay")));
                    }
                    day = Some(counts_to);
                    Some(b.to_owned())
                }
                _ => return Err(VaultError::Invalid(t!("vault.focusBlockNotOnDay"))),
            },
            _ => None,
        };
        // In a group, committing means taking it on: the others see who did.
        let by = match day {
            Some(_) if self.is_group(t.account)? => self.member()?,
            _ => None,
        };
        if (t.day, &t.block, &t.by) != (day, &block, &by) {
            (t.day, t.block, t.by) = (day, block, by);
            self.save_user_item(&Item::Task(t), false)?;
            self.replan(now)?;
        }
        Ok(())
    }

    /// Replaces a task by smaller steps (title, effort each). The steps keep the
    /// task's calendar, category and deadline, but not its day: committing them
    /// again is the user's decision. Work done so far stays on record.
    pub fn split_task(&mut self, uid: &str, steps: &[(String, SignedDuration)], now: Timestamp) -> Result<Vec<String>> {
        let (t, occurrence) = self.stored_task(uid)?;
        if occurrence.is_some() || t.is_recurring() {
            return Err(VaultError::Invalid(t!("vault.commitRecurring")));
        }
        if steps.is_empty() || steps.iter().any(|(s, d)| s.trim().is_empty() || *d <= SignedDuration::ZERO) {
            return Err(VaultError::Invalid(t!("vault.splitSteps")));
        }
        let mut uids = Vec::new();
        for (summary, duration) in steps {
            let step = Task {
                uid: Vault::new_uid(&AwsLc)?,
                summary: summary.trim().to_owned(),
                description: String::new(),
                duration: *duration,
                day: None,
                block: None,
                ticks: vec![],
                ..t.clone()
            };
            uids.push(step.uid.clone());
            self.save_user_item(&Item::Task(step), !t.encrypt)?;
        }
        self.delete_user_item(&t.uid)?;
        self.replan(now)?;
        Ok(uids)
    }

    /// Records something in the checklist of a task's notes: checked (+1),
    /// unchecked (−1), an estimate of the time left. `key` names the line.
    pub fn check_line(&mut self, task_uid: &str, key: &str, op: Op, now: Timestamp) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(task_uid)?;
        let entries = checklist::parse(&t.description).map_err(|e| VaultError::Invalid(e.to_string()))?;
        let new = countable(&entries, &t.ticks, occurrence, key, op, now)?;
        if new.is_empty() {
            return Ok(());
        }
        new.into_iter().for_each(|tick| push_tick(&mut t.ticks, tick));
        if t.is_recurring() {
            // Old occurrences only matter for a while (history, statistics).
            let keep_from = now - KEEP_TICKS;
            t.ticks.retain(|x| x.occurrence.is_none_or(|o| o >= keep_from));
        }
        checklist::normalize(&mut t.ticks);
        self.save_user_item(&Item::Task(t), false)?;
        Ok(())
    }

    /// Acknowledges a reminder (`alert_uid` as `reminders::Alert::task_uid`, the
    /// line `key`): it stays quiet until it is due again. Synced, so the other
    /// devices fall silent too.
    pub fn ack_reminder(&mut self, alert_uid: &str, key: &str, now: Timestamp) -> Result<()> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(VaultError::Invalid(t!("vault.lineNotFound")));
        }
        let (uid, occurrence) = match split_occurrence(alert_uid) {
            Some((u, o)) => (u.to_owned(), Some(o)),
            None => (alert_uid.to_owned(), None),
        };
        let tick = Tick { at: whole_second(now), occurrence, key: key.to_owned(), op: Op::Ack };
        match self.snapshot_shared()?.get(&uid).cloned() {
            Some(Item::Task(mut t)) => {
                t.ticks.push(tick);
                checklist::normalize(&mut t.ticks);
                self.save_user_item(&Item::Task(t), false)
            }
            Some(Item::Event(mut e)) if e.origin == Origin::Local => {
                e.ticks.push(tick);
                checklist::normalize(&mut e.ticks);
                let plain = !e.encrypt;
                self.save_user_item(&Item::Event(e), plain)
            }
            // Native events keep nothing: their reminders come once anyway.
            _ => Ok(()),
        }
    }

    /// A free window that has begun: no busy event now, nothing running, and the
    /// gap ahead is long enough. Kaboome keeps alerting until a task is started.
    /// `None` if there is nothing to do at all.
    pub fn free_window(&self, now: Timestamp) -> Result<Option<crate::schedule::Interval>> {
        let snap = self.snapshot_shared()?;
        let open = snap.values().any(|i| matches!(i, Item::Task(t) if !t.done));
        if !open {
            return Ok(None);
        }
        let day = SignedDuration::from_hours(24);
        let mut busy =
            crate::schedule::BusySources::collect(snap.values(), self.tz(), now - day, now + day).for_scheduler();
        // Outside the user's working hours nothing calls for work.
        let states = self.states()?;
        for t in [now - day, now, now + day] {
            busy.extend(crate::schedule::closed_hours(&states, crate::schedule::day_of(t, self.tz()), self.tz()));
        }
        let running = snap.values().any(|i| matches!(i, Item::Block(b) if b.status == BlockStatus::Running));
        let min = SignedDuration::from_mins(self.planner()?.free_window_mins as i64);
        let window = crate::schedule::free_window(&busy, running, now, min);
        // Dismissed since it began: quiet until the next one.
        let dismissed = self.free_window_dismissed(now)?.filter(|t| now.duration_since(*t) < DISMISSED_FOR);
        Ok(window.filter(|(from, _)| dismissed.is_none_or(|t| t < *from)))
    }

    /// "Not now": the free window that has begun stays quiet until something else has
    /// come in between, on all of the person's devices. `at` is when the user said so;
    /// of two answers the later one counts.
    pub fn dismiss_free_window(&mut self, at: Timestamp, now: Timestamp) -> Result<()> {
        let at =
            whole_second(at.min(now + CLOCKS_APART)).max(self.free_window_dismissed(now)?.unwrap_or(Timestamp::MIN));
        self.set_meta(FREE_DISMISSED, at.to_string().as_bytes())
    }

    /// When a free window was last dismissed, see `dismissal_counts`.
    pub fn free_window_dismissed(&self, now: Timestamp) -> Result<Option<Timestamp>> {
        let at: Option<Timestamp> = self.meta(FREE_DISMISSED)?.and_then(|b| String::from_utf8(b).ok()?.parse().ok());
        Ok(at.filter(|t| dismissal_counts(*t, now)))
    }

    /// Records something in the checklist of one of Kaboome's own events, for
    /// the occurrence starting at `start` (see `check_line`).
    pub fn check_event_line(&mut self, uid: &str, start: Timestamp, key: &str, op: Op, now: Timestamp) -> Result<()> {
        let mut e = match self.snapshot_shared()?.get(uid) {
            Some(Item::Event(e)) if e.origin == Origin::Local => e.clone(),
            _ => return Err(VaultError::Invalid(t!("vault.notOwnEventLines"))),
        };
        let entries = checklist::parse(&e.description).map_err(|x| VaultError::Invalid(x.to_string()))?;
        let new = countable(&entries, &e.ticks, Some(start), key, op, now)?;
        if new.is_empty() {
            return Ok(());
        }
        new.into_iter().for_each(|tick| push_tick(&mut e.ticks, tick));
        if e.rrule.is_some() {
            let keep_from = now - KEEP_TICKS;
            e.ticks.retain(|x| x.occurrence.is_none_or(|o| o >= keep_from));
        }
        checklist::normalize(&mut e.ticks);
        let plain = !e.encrypt;
        self.save_user_item(&Item::Event(e), plain)?;
        Ok(())
    }

    /// "About this much left" for a whole task: its effort becomes the work done
    /// so far plus `remaining`, and the plan follows. Not for recurring tasks,
    /// whose effort is the same every time.
    pub fn set_remaining(&mut self, task_uid: &str, remaining: SignedDuration, now: Timestamp) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(task_uid)?;
        if occurrence.is_some() || t.is_recurring() {
            return Err(VaultError::Invalid(t!("vault.remainingRecurring")));
        }
        if remaining <= SignedDuration::ZERO {
            return Err(VaultError::Invalid(t!("vault.remainingPositive")));
        }
        let worked = self.worked(task_uid, now)?;
        let duration = SignedDuration::from_mins((worked + remaining).as_mins().max(1));
        if t.duration != duration {
            t.duration = duration;
            self.save_user_item(&Item::Task(t), false)?;
            self.replan(now)?;
        }
        Ok(())
    }

    /// Books worked time on the first open time line of the task's checklist:
    /// the one worked on, since work goes top down. Best effort: a task with
    /// unreviewed edits or without such a line is left alone.
    fn book_work(&mut self, block: &Block, now: Timestamp) {
        let Some(task_uid) = block.task_uid.clone() else { return };
        let Ok((t, occurrence)) = self.stored_task(&task_uid) else { return };
        let Ok(entries) = checklist::parse(&t.description) else { return };
        let Some(line) = checklist::current_time_line(&entries, &t.ticks, occurrence) else { return };
        let worked = block.end.duration_since(block.start);
        if worked > SignedDuration::ZERO {
            let key = line.key.clone();
            let _ = self.check_line(&task_uid, &key, Op::Worked(worked), now);
        }
    }

    /// The block whose work is going on right now, if any.
    pub fn running(&self) -> Result<Option<Block>> {
        Ok(self.blocks()?.into_iter().find(|b| b.status == BlockStatus::Running))
    }

    /// The running task once its estimate is used up and it is still not done:
    /// it alerts (like a reminder) until it is finished, given more time
    /// (`extend_overrun`) or muted for this run (`mute_overrun`). `None` while
    /// it is within its estimate, snoozed or muted.
    pub fn overrun(&self, now: Timestamp) -> Result<Option<Overrun>> {
        let Some(r) = self.running()? else { return Ok(None) };
        let Some(uid) = r.task_uid.clone() else { return Ok(None) };
        let Ok(task) = self.task(&uid) else { return Ok(None) };
        let worked = self.worked(&uid, now)?;
        if task.done || worked < task.duration {
            return Ok(None);
        }
        if let Some(quiet) = self.meta(OVERRUN_QUIET)? {
            let quiet = String::from_utf8_lossy(&quiet);
            if let Some((block, until)) = quiet.split_once(' ')
                && block == r.uid
                && (until == "run" || until.parse::<Timestamp>().is_ok_and(|u| now < u))
            {
                return Ok(None);
            }
        }
        let since = r.start.max(now - (worked - task.duration));
        Ok(Some(Overrun { task_uid: uid, task: task.summary, estimate: task.duration, worked, since }))
    }

    /// "I need N more minutes" on an overrun: a plain task's estimate becomes
    /// the work so far plus `more` (the plan follows); a recurring one, whose
    /// effort stays the same every time, is only snoozed. Either way it alerts
    /// again once that time is used up.
    pub fn extend_overrun(&mut self, task_uid: &str, more: SignedDuration, now: Timestamp) -> Result<()> {
        let (t, occurrence) = self.stored_task(task_uid)?;
        if occurrence.is_none() && !t.is_recurring() {
            return self.set_remaining(task_uid, more, now);
        }
        let Some(r) = self.running()?.filter(|r| r.is_for(task_uid)) else { return Ok(()) };
        self.set_meta(OVERRUN_QUIET, format!("{} {}", r.uid, whole_second(now + more)).as_bytes())
    }

    /// Quiet about the running task's overrun until it stops (this device).
    pub fn mute_overrun(&mut self) -> Result<()> {
        match self.running()? {
            Some(r) => self.set_meta(OVERRUN_QUIET, format!("{} run", r.uid).as_bytes()),
            None => Ok(()),
        }
    }

    /// Real work on a task so far, a running block counted up to `now`.
    pub fn worked(&self, task_uid: &str, now: Timestamp) -> Result<SignedDuration> {
        Ok(self
            .blocks()?
            .iter()
            .filter(|b| b.is_for(task_uid) && b.is_actual())
            .map(|b| {
                let (s, e) = b.span(now);
                e.duration_since(s)
            })
            .sum())
    }

    /// Starts work on a task now. Whatever else runs stops (one at a time) and a
    /// finished occurrence is opened again. A focus block under way stays: the
    /// work fills it.
    pub fn start_work(&mut self, task_uid: &str, now: Timestamp) -> Result<Block> {
        let now = whole_second(now);
        let given = task_uid;
        let task_uid = &self.day_of_routine(given, now, now)?;
        // A routine that was ended goes on if somebody starts it by its UID.
        if given != task_uid && self.task(given)?.done {
            self.set_task_done(given, false)?;
        }
        let mut task = self.task(task_uid)?;
        if let Some(r) = self.running()? {
            if r.is_for(task_uid) {
                return Ok(r);
            }
            self.end_running(r, now)?;
        }
        if task.done {
            self.set_task_done(task_uid, false)?;
            task.done = false;
        }
        let block = Block {
            uid: Vault::new_uid(&AwsLc)?,
            task_uid: Some(task.uid.clone()),
            account: task.account,
            summary: task.summary.clone(),
            start: now,
            end: now,
            transp: Transp::Busy,
            pinned: false,
            status: BlockStatus::Running,
        };
        self.save_user_item(&Item::Block(block.clone()), false)?;
        self.replan(now)?;
        Ok(block)
    }

    /// Reserves focus time by hand: a pinned block. It belongs to no task and has no
    /// title. It counts towards what is committed to its day in that calendar, so
    /// the planner reserves that much less; what goes beyond, or a day with nothing
    /// committed to it, changes nothing: the user asked for the block, so it stays.
    pub fn add_focus(&mut self, account: Account, start: Timestamp, end: Timestamp, now: Timestamp) -> Result<String> {
        let len = end.duration_since(start);
        if len < SignedDuration::from_mins(15) || len > SignedDuration::from_hours(24) {
            return Err(VaultError::Invalid(t!("vault.focusLength")));
        }
        if end <= now {
            return Err(VaultError::Invalid(t!("vault.focusPast")));
        }
        // The same time must not count twice. Blocks the planner placed give way.
        if self.blocks()?.iter().any(|b| b.start < end && start < b.end && self.is_held(b).unwrap_or(false)) {
            return Err(VaultError::Invalid(t!("vault.focusOverlap")));
        }
        let block = Block {
            uid: Vault::new_uid(&AwsLc)?,
            task_uid: None,
            account,
            summary: crate::schedule::FOCUS_TITLE.into(),
            start,
            end,
            transp: Transp::Free,
            pinned: true,
            status: BlockStatus::Planned,
        };
        // The planner moves its blocks out of the way, except one already under way:
        // that one ends where the new one begins.
        let under_way = |b: &Block| b.is_focus() && b.start < now && b.end > now && b.end > start && b.start < end;
        for b in self.blocks()?.into_iter().filter(under_way) {
            if b.start < start {
                self.save_user_item(&Item::Block(Block { end: start, ..b }), false)?;
            } else {
                self.delete_user_item(&b.uid)?;
            }
        }
        let uid = block.uid.clone();
        self.save_user_item(&Item::Block(block), false)?;
        self.replan(now)?;
        Ok(uid)
    }

    /// Gives up focus time that was created, moved or chosen for a task by hand.
    /// The tasks stay committed to their day, so the planner reserves anew what
    /// they still need.
    pub fn remove_focus(&mut self, uid: &str, now: Timestamp) -> Result<()> {
        match self.snapshot_shared()?.get(uid) {
            Some(Item::Block(b)) if b.end > now && self.is_held(b)? => {}
            _ => return Err(VaultError::Invalid(t!("vault.focusNotHeld"))),
        }
        let meant: Vec<Task> = self
            .snapshot_shared()?
            .values()
            .filter_map(|i| if let Item::Task(t) = i { Some(t.clone()) } else { None })
            .filter(|t| t.block.as_deref() == Some(uid))
            .collect();
        for t in meant {
            let plain = !t.encrypt;
            self.save_user_item(&Item::Task(Task { block: None, ..t }), plain)?;
        }
        self.delete_user_item(uid)?;
        self.replan(now)?;
        Ok(())
    }

    /// Focus time the planner leaves where it is: pinned, or meant for a task.
    fn is_held(&self, b: &Block) -> Result<bool> {
        let meant = |i: &Item| matches!(i, Item::Task(t) if t.block.as_deref() == Some(b.uid.as_str()));
        Ok(b.is_focus() && (b.pinned || self.snapshot_shared()?.values().any(meant)))
    }

    /// Pauses: the running block (if any) becomes worked time up to now.
    /// Returns it, or `None` if nothing ran or it was too short to keep.
    pub fn stop_work(&mut self, now: Timestamp) -> Result<Option<Block>> {
        let now = whole_second(now);
        let Some(r) = self.running()? else { return Ok(None) };
        let kept = self.end_running(r, now)?;
        self.replan(now)?;
        Ok(kept)
    }

    /// Marks a task done. Its running work stops; `block`, a focus block under
    /// way (the check mark in the calendar), counts as worked on it up to now.
    /// The task then disappears (see `set_task_done`); its worked time stays.
    /// Returns the real work on the task in total.
    pub fn finish_task(&mut self, task_uid: &str, block: Option<&str>, now: Timestamp) -> Result<SignedDuration> {
        let now = whole_second(now);
        let (uid, running) = self.finishing(task_uid, now)?;
        let task_uid = uid.as_str();
        let task = self.task(task_uid)?;
        if let Some(r) = running {
            self.end_running(r, now)?;
        }
        let done_here = block.and_then(|uid| {
            self.blocks().ok()?.into_iter().find(|b| {
                b.uid == uid
                    && (b.task_uid.is_none() || b.is_for(task_uid))
                    && b.status == BlockStatus::Planned
                    && b.start < now
                    && now < b.end
            })
        });
        if let Some(mut b) = done_here.clone() {
            (b.end, b.status, b.pinned) = (now, BlockStatus::Worked, false);
            b.task_uid = Some(task_uid.to_owned());
            b.summary = task.summary.clone();
            b.transp = Transp::Busy;
            // The rest of the focus block stays focus time.
            self.save_user_item(&Item::Block(b.clone()), false)?;
            self.book_work(&b, now);
        }
        let worked = self.worked(task_uid, now)?;
        if !task.done {
            self.set_task_done(task_uid, true)?;
        }
        self.replan(now)?;
        Ok(worked)
    }

    /// "Done after all": missed focus time becomes worked time on `task_uid`, as
    /// planned. For recording afterwards what happened without pressing start.
    /// `done` also marks the task done.
    pub fn confirm_block(&mut self, uid: &str, task_uid: &str, done: bool, now: Timestamp) -> Result<()> {
        let mut b = match self.snapshot_shared()?.get(uid) {
            Some(Item::Block(b)) if b.is_missed(now) => b.clone(),
            _ => return Err(VaultError::Invalid(t!("vault.blockNotMissed"))),
        };
        let task_uid = &self.day_of_routine(task_uid, b.start, b.end)?;
        let task = self.task(task_uid)?;
        (b.status, b.pinned, b.transp) = (BlockStatus::Worked, false, Transp::Busy);
        b.task_uid = Some(task.uid.clone());
        b.summary = task.summary.clone();
        b.account = task.account;
        self.save_user_item(&Item::Block(b.clone()), false)?;
        self.book_work(&b, now);
        if done {
            self.set_task_done(task_uid, true)?;
        }
        self.replan(now)?;
        Ok(())
    }

    /// Logs work done without Kaboome running (afterwards): `start`..`end` on a task.
    pub fn log_work(
        &mut self,
        task_uid: &str,
        start: Timestamp,
        end: Timestamp,
        done: bool,
        now: Timestamp,
    ) -> Result<Block> {
        let (start, end) = (whole_second(start), whole_second(end));
        if end.duration_since(start) < MIN_WORK || end > now {
            return Err(VaultError::Invalid(t!("vault.logSpan")));
        }
        let task_uid = &self.day_of_routine(task_uid, start, end)?;
        let task = self.task(task_uid)?;
        let b = Block {
            uid: Vault::new_uid(&AwsLc)?,
            task_uid: Some(task.uid.clone()),
            account: task.account,
            summary: task.summary.clone(),
            start,
            end,
            transp: Transp::Busy,
            pinned: false,
            status: BlockStatus::Worked,
        };
        self.save_user_item(&Item::Block(b.clone()), false)?;
        self.book_work(&b, now);
        if done {
            self.set_task_done(task_uid, true)?;
        }
        self.replan(now)?;
        Ok(b)
    }

    /// Checks off (or unchecks) the occurrence of one of Kaboome's own events
    /// starting at `start`, like a habit.
    pub fn set_event_done(&mut self, uid: &str, start: Timestamp, done: bool) -> Result<()> {
        let mut e = match self.snapshot_shared()?.get(uid) {
            Some(Item::Event(e)) if e.origin == Origin::Local => e.clone(),
            _ => return Err(VaultError::Invalid(t!("vault.notOwnEvent"))),
        };
        e.set_done_at(start, done);
        // Only an actual change touches the file (and the sync).
        if self.snapshot_shared()?.get(uid) != Some(&Item::Event(e.clone())) {
            self.save_user_item(&Item::Event(e), is_plaintext(uid, self)?)?;
        }
        Ok(())
    }

    /// Ends the running block at `now`: kept as worked time, or dropped if it was
    /// too short to mean anything.
    fn end_running(&mut self, mut r: Block, now: Timestamp) -> Result<Option<Block>> {
        if now.duration_since(r.start) < MIN_WORK {
            self.delete_user_item(&r.uid)?;
            return Ok(None);
        }
        (r.end, r.status) = (now, BlockStatus::Worked);
        self.save_user_item(&Item::Block(r.clone()), false)?;
        self.book_work(&r, now);
        Ok(Some(r))
    }
}

/// A plaintext event stays plaintext: checking it off is no new consent.
fn is_plaintext(uid: &str, v: &Vault) -> Result<bool> {
    Ok(matches!(v.snapshot_shared()?.get(uid), Some(Item::Event(e)) if !e.encrypt))
}

/// What to record on the line `key` for `op`: only counters take more than one at a
/// time, and nothing is taken back that was not counted (empty: nothing to record).
///
/// Steps made offline on two devices can add up to less than nothing, or to a box
/// checked twice. Then `op` alone would not show, so what is missing comes first. It
/// has the time of the last step: two devices that correct the same write the same
/// tick, and the log is a set.
fn countable(
    entries: &[checklist::Entry],
    ticks: &[Tick],
    occurrence: Option<Timestamp>,
    key: &str,
    op: Op,
    now: Timestamp,
) -> Result<Vec<Tick>> {
    let entry = entries.iter().find(|e| e.key == key).ok_or_else(|| VaultError::Invalid(t!("vault.lineNotFound")))?;
    let tick = |at: Timestamp, op: Op| Tick { at, occurrence, key: key.to_owned(), op };
    let now = whole_second(now);
    let Op::Add(n) = op else { return Ok(vec![tick(now, op)]) };
    let (start, most, max_step) = match entry.kind {
        checklist::EntryKind::Count { done, .. } => (done as i64, i64::MAX, checklist::MAX_ADD),
        checklist::EntryKind::Check { checked } => (checked as i64, 1, 1),
        checklist::EntryKind::Time { .. } => (0, 1, 1),
    };
    if n == 0 || n.abs() > max_step {
        return Err(VaultError::Invalid(t!("vault.countAmount")));
    }
    let steps = ticks.iter().filter(|t| t.key == key && t.occurrence == occurrence);
    let steps: Vec<_> =
        steps.filter_map(|t| if let Op::Add(n) = t.op { Some((t.at, n as i64)) } else { None }).collect();
    let sum = start + steps.iter().map(|(_, n)| n).sum::<i64>();
    let last = steps.iter().map(|(at, _)| *at).max().unwrap_or(now);
    let counted = sum.clamp(0, most);
    let step = (counted + n as i64).clamp(0, most) - counted;
    if step == 0 {
        return Ok(vec![]);
    }
    let mut out = vec![];
    let mut missing = counted - sum;
    while missing != 0 {
        let part = missing.clamp(-(checklist::MAX_ADD as i64), checklist::MAX_ADD as i64);
        out.push(tick(last, Op::Add(part as i32)));
        missing -= part;
    }
    out.push(tick(now, Op::Add(step as i32)));
    Ok(out)
}

/// Records `tick`. The log is a set with whole seconds: the same step twice within a
/// second would count once, so the second one gets the next free second.
fn push_tick(ticks: &mut Vec<Tick>, mut tick: Tick) {
    while ticks.contains(&tick) {
        tick.at += SignedDuration::from_secs(1);
    }
    ticks.push(tick);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Event;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let mut b = [0u8; 8];
            crate::crypto::CryptoProvider::random(&AwsLc, &mut b).unwrap();
            TempDir(std::env::temp_dir().join(format!("kaboome-test-work-{}", data_encoding::HEXLOWER.encode(&b))))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ts(s: &str) -> Timestamp {
        format!("{s}+01:00").parse().unwrap()
    }

    fn setup(hours: i64) -> (TempDir, Vault) {
        let dir = TempDir::new();
        let mut v = Vault::init(&dir.0).unwrap();
        let task = Task {
            uid: "t".into(),
            account: Account::PRIVATE,
            summary: "Report".into(),
            description: String::new(),
            priority: 1,
            duration: SignedDuration::from_hours(hours),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: None,
            due: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        };
        let task = Task { day: Some("2026-11-02".parse().unwrap()), ..task };
        v.save_user_item(&Item::Task(task), false).unwrap();
        (dir, v)
    }

    fn blocks(v: &Vault) -> Vec<Block> {
        let mut b = v.blocks().unwrap();
        b.sort_by_key(|b| b.start);
        b
    }

    fn other_task(v: &mut Vault) {
        let Item::Task(mut t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        (t.uid, t.summary) = ("u".into(), "Something else".into());
        v.save_user_item(&Item::Task(t), false).unwrap();
    }

    /// Focus time still ahead at `now`, including the rest of blocks under way.
    fn focus_ahead(v: &Vault, now: Timestamp) -> SignedDuration {
        blocks(v).iter().filter(|b| b.is_focus() && b.end > now).map(|b| b.end.duration_since(b.start.max(now))).sum()
    }

    #[test]
    fn focus_time_by_hand_counts_towards_the_day_and_stays() {
        let (_d, mut v) = setup(3);
        let now = ts("2026-11-02T09:00:00");
        v.replan(now).unwrap();
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(3));

        // One hour in the evening: the planner reserves an hour less elsewhere.
        let uid = v.add_focus(Account::PRIVATE, ts("2026-11-02T20:00:00"), ts("2026-11-02T21:00:00"), now).unwrap();
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(3), "{:?}", blocks(&v));
        let mine = blocks(&v).into_iter().find(|b| b.uid == uid).unwrap();
        assert!(mine.pinned && mine.is_focus() && mine.transp == Transp::Free);
        // For another calendar it does not count.
        let work = v.add_focus(Account::WORK, ts("2026-11-02T18:00:00"), ts("2026-11-02T19:00:00"), now).unwrap();
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(4));

        // More than the day needs, and a day that needs none: both stay, also later on.
        let long = v.add_focus(Account::PRIVATE, ts("2026-11-02T14:00:00"), ts("2026-11-02T17:00:00"), now).unwrap();
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(5), "nothing but the three by hand");
        v.commit_task("t", None, None, now).unwrap();
        let empty = v.add_focus(Account::PRIVATE, ts("2026-11-05T10:00:00"), ts("2026-11-05T11:00:00"), now).unwrap();
        v.replan(ts("2026-11-02T15:00:00")).unwrap();
        let kept = [&uid, &work, &long, &empty].iter().all(|u| blocks(&v).iter().any(|b| b.uid == **u));
        assert!(kept, "all four are still there");
    }

    #[test]
    fn focus_time_by_hand_can_be_given_up_again() {
        let (_d, mut v) = setup(1);
        let now = ts("2026-11-02T09:00:00");
        let uid = v.add_focus(Account::PRIVATE, ts("2026-11-02T20:00:00"), ts("2026-11-02T21:00:00"), now).unwrap();
        v.commit_task("t", Some("2026-11-02".parse().unwrap()), Some(&uid), now).unwrap();
        assert_eq!(blocks(&v).len(), 1);
        v.remove_focus(&uid, now).unwrap();
        let Item::Task(t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        assert_eq!((t.day, t.block), (Some("2026-11-02".parse().unwrap()), None), "still committed");
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(1), "reserved anew");
        assert_eq!(blocks(&v)[0].start, now);
        // What the planner placed itself would only come back.
        let placed = blocks(&v)[0].uid.clone();
        assert!(v.remove_focus(&placed, now).is_err());
        assert!(v.remove_focus("t", now).is_err());
    }

    #[test]
    fn focus_time_by_hand_cuts_a_block_under_way() {
        let focus = |v: &Vault| -> Vec<_> { blocks(v).iter().map(|b| (b.start, b.end)).collect() };
        let at = |h: &str| ts(&format!("2026-11-02T{h}:00"));
        // The planner's block has run from nine and would last until eleven.
        for (from, to, cut) in [("10:00", "11:00", "10:00"), ("09:45", "10:15", "09:45"), ("09:15", "10:00", "09:15")] {
            let (_d, mut v) = setup(2);
            v.replan(at("09:00")).unwrap();
            assert_eq!(focus(&v), [(at("09:00"), at("11:00"))]);
            v.add_focus(Account::PRIVATE, at(from), at(to), at("09:30")).unwrap();
            let b = focus(&v);
            assert_eq!(b[..2], [(at("09:00"), at(cut)), (at(from), at(to))], "{from}: {b:?}");
            assert!(b.windows(2).all(|w| w[0].1 <= w[1].0), "nothing counts twice: {b:?}");
        }
        // From its beginning or earlier: the new one takes its place.
        let (_d, mut v) = setup(2);
        v.replan(at("09:00")).unwrap();
        v.add_focus(Account::PRIVATE, at("08:30"), at("10:00"), at("09:30")).unwrap();
        let b = focus(&v);
        assert_eq!(b[0], (at("08:30"), at("10:00")), "{b:?}");
        assert!(b.windows(2).all(|w| w[0].1 <= w[1].0), "{b:?}");
    }

    #[test]
    fn focus_time_by_hand_must_make_sense() {
        let (_d, mut v) = setup(2);
        let now = ts("2026-11-02T09:00:00");
        v.replan(now).unwrap();
        let mut add = |s: &str, e: &str| v.add_focus(Account::PRIVATE, ts(s), ts(e), now);
        for (s, e, why) in [
            ("2026-11-02T12:00:00", "2026-11-02T12:00:00", t!("vault.focusLength")),
            ("2026-11-02T12:00:00", "2026-11-02T12:10:00", t!("vault.focusLength")),
            ("2026-11-02T12:00:00", "2026-11-04T12:00:00", t!("vault.focusLength")),
            ("2026-11-02T07:00:00", "2026-11-02T08:00:00", t!("vault.focusPast")),
        ] {
            assert_eq!(add(s, e).unwrap_err().to_string(), why);
        }
        // Over a block the planner placed it is fine, that one gives way; over one by hand it is not.
        let uid = add("2026-11-02T09:30:00", "2026-11-02T10:30:00").unwrap();
        let again = add("2026-11-02T10:00:00", "2026-11-02T11:00:00").unwrap_err();
        assert_eq!(again.to_string(), t!("vault.focusOverlap"));
        let b = blocks(&v);
        assert_eq!(focus_ahead(&v, now), SignedDuration::from_hours(2));
        assert!(b.windows(2).all(|w| w[0].end <= w[1].start), "{b:?}");
        assert!(b.iter().any(|b| b.uid == uid));
    }

    #[test]
    fn start_pause_finish_leave_what_happened() {
        let (_d, mut v) = setup(3);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let planned = blocks(&v);
        assert_eq!(planned[0].start, ts("2026-11-02T09:00:00"));
        assert!(planned.iter().all(Block::is_focus));

        // Started 30 minutes into the first focus block: the block stays, the work fills it.
        let r = v.start_work("t", ts("2026-11-02T09:30:00")).unwrap();
        assert_eq!(r.status, BlockStatus::Running);
        assert!(blocks(&v).iter().any(|b| b.uid == planned[0].uid && b.end == planned[0].end));
        assert_eq!(v.running().unwrap().unwrap().uid, r.uid);

        // Pause after 45 minutes: worked time, and 2h15 of focus time still ahead.
        let w = v.stop_work(ts("2026-11-02T10:15:00")).unwrap().unwrap();
        assert_eq!(
            (w.start, w.end, w.status),
            (ts("2026-11-02T09:30:00"), ts("2026-11-02T10:15:00"), BlockStatus::Worked)
        );
        assert!(v.running().unwrap().is_none());
        assert_eq!(focus_ahead(&v, ts("2026-11-02T10:15:00")), SignedDuration::from_mins(135));

        // Second round, then done: the task disappears, its worked time stays.
        v.start_work("t", ts("2026-11-02T11:00:00")).unwrap();
        let total = v.finish_task("t", None, ts("2026-11-02T11:20:00")).unwrap();
        assert_eq!(total, SignedDuration::from_mins(65));
        let after = blocks(&v);
        assert!(after.iter().all(|b| b.end <= ts("2026-11-02T11:20:00")), "{after:?}");
        let worked: Vec<_> = after.iter().filter(|b| b.status == BlockStatus::Worked).collect();
        assert_eq!(worked.len(), 2);
        assert!(worked.iter().all(|b| b.summary == "Report" && b.is_for("t")));
        assert!(!v.snapshot().unwrap().contains_key("t"), "done means gone");

        // Everything survives a reload from the folder.
        let reread = Vault::open(&_d.0).unwrap();
        assert_eq!(reread.snapshot().unwrap(), v.snapshot().unwrap());
        assert!(reread.review().unwrap().is_empty());
    }

    #[test]
    fn a_task_past_its_estimate_alerts_until_extended_muted_or_done() {
        let (_d, mut v) = setup(1);
        let at = |s: &str| ts(&format!("2026-11-02T{s}:00"));
        v.start_work("t", at("09:00")).unwrap();
        assert!(v.overrun(at("09:59")).unwrap().is_none(), "within the estimate");
        let o = v.overrun(at("10:00")).unwrap().unwrap();
        assert_eq!((o.task_uid.as_str(), o.since), ("t", at("10:00")));
        assert_eq!(v.overrun(at("10:03")).unwrap(), Some(Overrun { worked: SignedDuration::from_mins(63), ..o }));

        // "5 more minutes": the estimate grows to the work so far plus five.
        v.extend_overrun("t", SignedDuration::from_mins(5), at("10:03")).unwrap();
        let Item::Task(t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        assert_eq!(t.duration, SignedDuration::from_mins(68));
        assert!(v.overrun(at("10:07")).unwrap().is_none());
        assert_eq!(v.overrun(at("10:08")).unwrap().unwrap().since, at("10:08"));

        // Muted: quiet while this run goes on, back after a pause.
        v.mute_overrun().unwrap();
        assert!(v.overrun(at("10:30")).unwrap().is_none());
        v.stop_work(at("10:30")).unwrap();
        v.start_work("t", at("11:00")).unwrap();
        assert!(v.overrun(at("11:01")).unwrap().is_some());
        v.finish_task("t", None, at("11:02")).unwrap();
        assert!(v.overrun(at("11:03")).unwrap().is_none());
    }

    #[test]
    fn only_one_task_runs_at_a_time_and_slips_leave_no_trace() {
        let (_d, mut v) = setup(2);
        other_task(&mut v);
        v.start_work("t", ts("2026-11-02T09:00:00")).unwrap();
        v.start_work("u", ts("2026-11-02T09:40:00")).unwrap();
        let actual: Vec<_> = blocks(&v).into_iter().filter(Block::is_actual).collect();
        assert_eq!(actual.len(), 2);
        assert_eq!((actual[0].task_uid.as_deref(), actual[0].status), (Some("t"), BlockStatus::Worked));
        assert_eq!((actual[1].task_uid.as_deref(), actual[1].status), (Some("u"), BlockStatus::Running));

        v.start_work("t", ts("2026-11-02T09:40:30")).unwrap();
        assert!(!blocks(&v).iter().any(|b| b.is_for("u") && b.is_actual()), "30 seconds are a mistake");
    }

    #[test]
    fn checking_a_focus_block_under_way_records_it_and_finishes_the_task() {
        let (_d, mut v) = setup(4);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let first = blocks(&v)[0].clone();
        let total = v.finish_task("t", Some(&first.uid), ts("2026-11-02T10:00:00")).unwrap();
        assert_eq!(total, SignedDuration::from_hours(1));
        let b = blocks(&v);
        assert_eq!(b.len(), 1);
        assert_eq!(
            (b[0].uid.as_str(), b[0].status, b[0].end, b[0].task_uid.as_deref()),
            (first.uid.as_str(), BlockStatus::Worked, ts("2026-11-02T10:00:00"), Some("t"))
        );
    }

    #[test]
    fn missed_focus_time_can_be_logged_afterwards() {
        let (_d, mut v) = setup(4);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let first = blocks(&v)[0].clone();
        // Next day: yesterday's focus time was missed, and nothing is planned anew
        // by itself: committing the task again is the user's call.
        let later = ts("2026-11-03T09:00:00");
        v.replan(later).unwrap();
        assert!(blocks(&v).iter().any(|b| b.uid == first.uid && b.is_missed(later)));
        assert_eq!(focus_ahead(&v, later), SignedDuration::ZERO);
        assert!(v.confirm_block("t", "t", false, later).is_err());
        v.confirm_block(&first.uid, "t", false, later).unwrap();
        assert_eq!(v.worked("t", later).unwrap(), first.end.duration_since(first.start));

        v.commit_task("t", Some("2026-11-03".parse().unwrap()), None, later).unwrap();
        assert_eq!(focus_ahead(&v, later), SignedDuration::from_hours(4) - first.end.duration_since(first.start));
        v.log_work("t", ts("2026-11-03T07:00:00"), ts("2026-11-03T08:00:00"), true, later).unwrap();
        assert!(!v.snapshot().unwrap().contains_key("t"));
        assert_eq!(focus_ahead(&v, later), SignedDuration::ZERO);
    }

    #[test]
    fn a_task_can_be_split_into_smaller_steps() {
        let (_d, mut v) = setup(4);
        let now = ts("2026-11-02T09:00:00");
        let uids = v
            .split_task(
                "t",
                &[("Outline".into(), SignedDuration::from_hours(1)), ("Draft".into(), SignedDuration::from_hours(2))],
                now,
            )
            .unwrap();
        let snap = v.snapshot().unwrap();
        assert!(!snap.contains_key("t"));
        let Item::Task(step) = &snap[&uids[0]] else { panic!() };
        assert_eq!((step.summary.as_str(), step.day), ("Outline", None));
        assert!(v.split_task(&uids[1], &[], now).is_err());
    }

    #[test]
    fn own_events_are_checked_off_per_occurrence() {
        let (_d, mut v) = setup(1);
        let e = Event {
            uid: "sport".into(),
            account: Account::PRIVATE,
            origin: Origin::Local,
            summary: "Running".into(),
            location: String::new(),
            description: String::new(),
            start: ts("2026-11-02T07:00:00"),
            end: ts("2026-11-02T07:30:00"),
            all_day: false,
            rrule: Some("FREQ=DAILY".into()),
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: vec![],
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            ticks: vec![],
            done: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        };
        v.save_user_item(&Item::Event(e), false).unwrap();
        v.set_event_done("sport", ts("2026-11-03T07:00:00"), true).unwrap();
        v.set_event_done("sport", ts("2026-11-02T07:00:00"), true).unwrap();
        let Item::Event(e) = Vault::open(&_d.0).unwrap().snapshot().unwrap()["sport"].clone() else { panic!() };
        assert_eq!(e.done, vec![ts("2026-11-02T07:00:00"), ts("2026-11-03T07:00:00")]);
        assert!(e.is_done_at(ts("2026-11-03T07:00:00")) && !e.is_done_at(ts("2026-11-04T07:00:00")));
        v.set_event_done("sport", ts("2026-11-02T07:00:00"), false).unwrap();
        let Item::Event(e) = &v.snapshot().unwrap()["sport"] else { panic!() };
        assert_eq!(e.done, vec![ts("2026-11-03T07:00:00")]);
        assert!(v.set_event_done("t", ts("2026-11-03T07:00:00"), true).is_err());
    }

    fn habit(v: &mut Vault) -> Task {
        let Item::Task(t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        let h = Task {
            uid: "h".into(),
            summary: "Health".into(),
            description: "- [0/8] Water ⏰90m\n- [ ] Meditate".into(),
            duration: SignedDuration::from_mins(30),
            earliest: Some(ts("2026-11-02T07:00:00")),
            due: Some(ts("2026-11-02T21:00:00")),
            rrule: Some("FREQ=DAILY".into()),
            ..t
        };
        v.delete_user_item("t").unwrap();
        v.save_user_item(&Item::Task(h.clone()), false).unwrap();
        h
    }

    #[test]
    fn routines_get_focus_time_on_their_day_and_lapse() {
        let (_d, mut v) = setup(1);
        habit(&mut v);
        v.replan(ts("2026-11-02T08:00:00")).unwrap();
        let first = blocks(&v);
        assert_eq!((first[0].start, first[0].end), (ts("2026-11-02T08:00:00"), ts("2026-11-02T08:30:00")));
        assert!(first.iter().any(|b| crate::schedule::day_of(b.start, v.tz()).to_string() == "2026-11-03"));

        // Done today: the series remembers the occurrence and goes on.
        let today = format!("h~{}", crate::model::fmt_utc(ts("2026-11-02T07:00:00")));
        v.start_work(&today, ts("2026-11-02T08:00:00")).unwrap();
        v.finish_task(&today, None, ts("2026-11-02T08:10:00")).unwrap();
        let Item::Task(h) = v.snapshot().unwrap()["h"].clone() else { panic!() };
        assert_eq!(h.done_at, vec![ts("2026-11-02T07:00:00")]);
        assert!(!h.done, "the series goes on");
        assert!(blocks(&v).iter().all(|b| !b.is_focus() || b.start >= ts("2026-11-02T09:00:00")));

        // Tomorrow's occurrence is missed entirely: after its window it is not made up.
        v.replan(ts("2026-11-03T22:00:00")).unwrap();
        assert!(
            !blocks(&v)
                .iter()
                .any(|b| b.is_focus() && b.start >= ts("2026-11-03T22:00:00") && b.start < ts("2026-11-04T00:00:00"))
        );
    }

    /// Whoever passes the routine itself means one of its days; nothing here ends it (#246).
    #[test]
    fn work_on_a_routine_is_work_on_one_of_its_days() {
        let of = |d: u8| format!("h~{}", crate::model::fmt_utc(ts(&format!("2026-11-{d:02}T07:00:00"))));
        let series = |v: &Vault| match v.snapshot().unwrap()["h"].clone() {
            Item::Task(h) => h,
            _ => panic!(),
        };
        // The days done: in the series while their window is open, and with an entry of their own.
        let done = |v: &Vault| {
            let snap = v.snapshot().unwrap();
            let mut days: Vec<_> = crate::history::day_entries("h", &snap).map(|(day, _)| day).collect();
            days.extend(series(v).done_at);
            days.sort();
            days.dedup();
            days
        };
        let third = vec![ts("2026-11-03T07:00:00")];
        // Within the window, before it and after it: that day's.
        for at in ["09:00", "06:00", "22:00"] {
            let (_d, mut v) = setup(1);
            habit(&mut v);
            let now = ts(&format!("2026-11-03T{at}:00"));
            let r = v.start_work("h", now).unwrap();
            assert_eq!(r.task_uid, Some(of(3)), "{at}");
            assert_eq!(v.start_work("h", now + SignedDuration::from_mins(1)).unwrap().uid, r.uid, "runs already");
            v.finish_task("h", None, now + SignedDuration::from_mins(20)).unwrap();
            assert_eq!((series(&v).done, done(&v)), (false, third.clone()), "{at}");
            assert!(v.running().unwrap().is_none());
        }
        // Started before midnight, finished after it: the day it was started for.
        let (_d, mut v) = setup(1);
        habit(&mut v);
        v.start_work("h", ts("2026-11-03T20:50:00")).unwrap();
        v.finish_task("h", None, ts("2026-11-04T00:10:00")).unwrap();
        assert!(v.running().unwrap().is_none());
        assert_eq!(done(&v), third, "the 4th is still open");

        // Logged later: the day the work was on, not today.
        let (_d, mut v) = setup(1);
        habit(&mut v);
        let (start, end, now) = (ts("2026-11-03T08:00:00"), ts("2026-11-03T08:30:00"), ts("2026-11-04T09:00:00"));
        assert_eq!(v.log_work("h", start, end, true, now).unwrap().task_uid, Some(of(3)));
        assert_eq!((series(&v).done, done(&v)), (false, third.clone()));

        // "I did work on this then", about focus time that has passed.
        let (_d, mut v) = setup(1);
        habit(&mut v);
        v.replan(ts("2026-11-03T08:00:00")).unwrap();
        let b = blocks(&v).into_iter().find(|b| b.is_focus() && b.start >= ts("2026-11-03T07:00:00")).unwrap();
        v.confirm_block(&b.uid, "h", true, ts("2026-11-03T21:30:00")).unwrap();
        assert_eq!((series(&v).done, done(&v)), (false, third));

        // Committing is for one of its days, too.
        let before = series(&v);
        assert!(v.commit_task("h", Some("2026-11-05".parse().unwrap()), None, ts("2026-11-03T21:30:00")).is_err());
        assert_eq!(series(&v), before);

        // No day of the routine: said, and nothing is changed.
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let monthly = Task { rrule: Some("FREQ=MONTHLY".into()), ..h };
        v.save_user_item(&Item::Task(monthly.clone()), false).unwrap();
        let (start, now) = (ts("2026-11-05T08:00:00"), ts("2026-11-05T09:00:00"));
        assert!(v.start_work("h", now).is_err());
        assert!(v.finish_task("h", None, now).is_err());
        assert!(v.log_work("h", start, now, true, now).is_err());
        assert!(v.set_task_done("h", true).is_err());
        assert_eq!(series(&v), monthly);
        assert!(blocks(&v).iter().all(|b| !b.is_actual()));
    }

    /// Over midnight, the night that has just ended is nearer than the one to come; of two
    /// days on one date, the one still open is meant.
    #[test]
    fn the_nearest_day_of_a_routine_is_meant_and_an_open_one_first() {
        let of = |at: &str| format!("h~{}", crate::model::fmt_utc(ts(at)));
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let night =
            Task { earliest: Some(ts("2026-11-02T23:00:00")), due: Some(ts("2026-11-03T02:00:00")), ..h.clone() };
        v.save_user_item(&Item::Task(night), false).unwrap();
        for (at, want) in [
            ("2026-11-05T02:30:00", "2026-11-04T23:00:00"),
            ("2026-11-05T01:00:00", "2026-11-04T23:00:00"),
            ("2026-11-05T22:50:00", "2026-11-05T23:00:00"),
        ] {
            assert_eq!(v.day_of_routine("h", ts(at), ts(at)).unwrap(), of(want), "{at}");
        }

        let (_d, mut v) = setup(1);
        habit(&mut v);
        // Wednesday's was moved to Tuesday, where Tuesday's own is as well.
        v.commit_task(&of("2026-11-04T07:00:00"), Some("2026-11-03".parse().unwrap()), None, ts("2026-11-03T08:00:00"))
            .unwrap();
        let mut got = Vec::new();
        for m in [0, 10] {
            let now = ts("2026-11-03T09:00:00") + SignedDuration::from_mins(m);
            got.push(v.finishing("h", now).unwrap().0);
            v.finish_task("h", None, now).unwrap();
        }
        got.sort();
        assert_eq!(got, [of("2026-11-03T07:00:00"), of("2026-11-04T07:00:00")]);
    }

    /// Work that `kb` of 0.3.0 and older started on the routine itself.
    #[test]
    fn work_running_on_a_routine_itself_is_finished_for_its_day() {
        let (_d, mut v) = setup(1);
        habit(&mut v);
        let today = format!("h~{}", crate::model::fmt_utc(ts("2026-11-03T07:00:00")));
        let mut r = v.start_work(&today, ts("2026-11-03T08:00:00")).unwrap();
        r.task_uid = Some("h".into());
        v.save_user_item(&Item::Block(r), false).unwrap();
        // Finished in the app, which names the day.
        let worked = v.finish_task(&today, None, ts("2026-11-03T08:20:00")).unwrap();
        assert_eq!(worked, SignedDuration::from_mins(20));
        assert!(v.running().unwrap().is_none());
        let Item::Task(h) = v.snapshot().unwrap()["h"].clone() else { panic!() };
        assert_eq!((h.done, h.done_at), (false, vec![ts("2026-11-03T07:00:00")]));
    }

    #[test]
    fn checklist_lines_are_ticked_per_occurrence() {
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let key = checklist::parse(&h.description).unwrap()[0].key.clone();
        let today = format!("h~{}", crate::model::fmt_utc(ts("2026-11-02T07:00:00")));
        v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T07:40:00")).unwrap();
        v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T09:10:00")).unwrap();
        assert!(v.check_line(&today, "nope", Op::Add(1), ts("2026-11-02T09:10:00")).is_err());
        let Item::Task(h) = v.snapshot().unwrap()["h"].clone() else { panic!() };
        let e = &checklist::parse(&h.description).unwrap()[0];
        assert_eq!(checklist::state(e, &h.ticks, Some(ts("2026-11-02T07:00:00"))).count, 2);
        assert_eq!(checklist::state(e, &h.ticks, Some(ts("2026-11-03T07:00:00"))).count, 0);
        assert_eq!(h.description, "- [0/8] Water ⏰90m\n- [ ] Meditate", "the notes stay a template");
    }

    #[test]
    fn worked_time_goes_to_the_top_open_time_line_and_remaining_sets_the_effort() {
        let (_d, mut v) = setup(4);
        let Item::Task(mut t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        t.description = "- [0/1h] Outline\n- [0/3h] Draft".into();
        v.save_user_item(&Item::Task(t), false).unwrap();
        v.start_work("t", ts("2026-11-02T09:00:00")).unwrap();
        v.stop_work(ts("2026-11-02T09:45:00")).unwrap();
        let Item::Task(t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        let e = checklist::parse(&t.description).unwrap();
        let s = checklist::state(&e[0], &t.ticks, None);
        assert_eq!((s.worked, s.remaining), (SignedDuration::from_mins(45), SignedDuration::from_mins(15)));
        assert_eq!(checklist::state(&e[1], &t.ticks, None).worked, SignedDuration::ZERO);

        v.set_remaining("t", SignedDuration::from_hours(2), ts("2026-11-02T10:00:00")).unwrap();
        let Item::Task(t) = v.snapshot().unwrap()["t"].clone() else { panic!() };
        assert_eq!(t.duration, SignedDuration::from_mins(165));
        assert!(v.set_remaining("t", SignedDuration::ZERO, ts("2026-11-02T10:00:00")).is_err());
    }

    fn snap_task(v: &Vault, uid: &str) -> Task {
        let Item::Task(t) = v.snapshot().unwrap()[uid].clone() else { panic!("{uid}") };
        t
    }

    fn snap_event(v: &Vault, uid: &str) -> Option<Event> {
        match v.snapshot().unwrap().get(uid) {
            Some(Item::Event(e)) => Some(e.clone()),
            _ => None,
        }
    }

    #[test]
    fn counters_take_amounts_and_no_step_gets_lost() {
        let (_d, mut v) = setup(1);
        let mut h = habit(&mut v);
        h.description = "- [0/60] Push-ups\n- [ ] Stretch".into();
        v.save_user_item(&Item::Task(h.clone()), false).unwrap();
        let entries = checklist::parse(&h.description).unwrap();
        let (ups, stretch) = (entries[0].key.clone(), entries[1].key.clone());
        let day = ts("2026-11-02T07:00:00");
        let today = format!("h~{}", crate::model::fmt_utc(day));
        let now = ts("2026-11-02T09:00:00");
        let count = |v: &Vault| {
            let Some(Item::Task(t)) = v.snapshot().unwrap().remove("h") else { unreachable!() };
            checklist::state(&entries[0], &t.ticks, Some(day)).count
        };
        let mut add = |n: i32| v.check_line(&today, &ups, Op::Add(n), now).map(|()| count(&v));
        // Twice the same within one second is twice.
        assert_eq!((add(20).unwrap(), add(20).unwrap(), add(1).unwrap(), add(1).unwrap()), (20, 40, 41, 42));
        assert_eq!(add(-5).unwrap(), 37);
        // More than there is cannot be taken back, or the next ones would not count.
        assert_eq!((add(-100).unwrap(), add(-1).unwrap(), add(10).unwrap()), (0, 0, 10));
        assert!(add(0).is_err() && add(1001).is_err() && add(-1001).is_err());
        assert!(v.check_line(&today, &stretch, Op::Add(2), now).is_err(), "a box is checked or not");
        v.check_line(&today, &stretch, Op::Add(1), now).unwrap();
    }

    #[test]
    fn a_checked_off_day_of_a_habit_becomes_an_entry_and_leaves_the_series() {
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let key = checklist::parse(&h.description).unwrap()[1].key.clone();
        let day = ts("2026-11-02T07:00:00");
        let today = format!("h~{}", crate::model::fmt_utc(day));
        let entry_uid = crate::history::day_entry_uid("h", day);
        v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T07:40:00")).unwrap();
        v.set_task_done(&today, true).unwrap();
        v.replan(ts("2026-11-02T08:00:00")).unwrap();

        // Checked off: the entry is there right away; the series still shows the day.
        let e = snap_event(&v, &entry_uid).expect("entry on the day");
        assert!(e.all_day && e.transp == Transp::Free && e.rrule.is_none() && e.origin == Origin::Local);
        assert_eq!((e.summary.as_str(), e.description.as_str()), (h.summary.as_str(), h.description.as_str()));
        assert_eq!(crate::schedule::day_of(e.start, v.tz()).to_string(), "2026-11-02");
        assert!(e.is_done_at(e.start));
        assert_eq!(e.ticks.len(), 1);
        assert_eq!(checklist::state(&checklist::parse(&e.description).unwrap()[1], &e.ticks, Some(e.start)).count, 1);
        let s = snap_task(&v, "h");
        assert_eq!((s.done_at.as_slice(), s.ticks.len()), ([day].as_slice(), 1));

        // A line checked later that day joins the entry.
        let water = checklist::parse(&h.description).unwrap()[0].key.clone();
        v.check_line(&today, &water, Op::Add(1), ts("2026-11-02T12:00:00")).unwrap();
        v.replan(ts("2026-11-02T12:00:00")).unwrap();
        assert_eq!(snap_event(&v, &entry_uid).unwrap().ticks.len(), 2);

        // The day is over: the series forgets it, the entry keeps it.
        v.replan(ts("2026-11-02T22:00:00")).unwrap();
        let s = snap_task(&v, "h");
        assert!(s.ticks.is_empty() && s.done_at.is_empty(), "{s:?}");
        assert_eq!(snap_event(&v, &entry_uid).unwrap().ticks.len(), 2);
        assert!(v.review().unwrap().is_empty());
    }

    #[test]
    fn a_day_not_checked_off_leaves_no_entry_and_its_ticks_go() {
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let key = checklist::parse(&h.description).unwrap()[1].key.clone();
        let day = ts("2026-11-02T07:00:00");
        let today = format!("h~{}", crate::model::fmt_utc(day));
        v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T07:40:00")).unwrap();
        v.replan(ts("2026-11-02T08:00:00")).unwrap();
        assert_eq!(snap_task(&v, "h").ticks.len(), 1, "kept while the day runs");

        // Checked off and unchecked again on the day: no entry either.
        v.set_task_done(&today, true).unwrap();
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        assert!(snap_event(&v, &crate::history::day_entry_uid("h", day)).is_some());
        v.set_task_done(&today, false).unwrap();
        v.replan(ts("2026-11-02T10:00:00")).unwrap();
        assert!(snap_event(&v, &crate::history::day_entry_uid("h", day)).is_none());

        v.replan(ts("2026-11-02T22:00:00")).unwrap();
        assert!(snap_task(&v, "h").ticks.is_empty());
        assert!(snap_event(&v, &crate::history::day_entry_uid("h", day)).is_none());
    }

    #[test]
    fn a_day_taken_back_without_any_tick_leaves_no_entry() {
        let (_d, mut v) = setup(1);
        habit(&mut v);
        let day = ts("2026-11-02T07:00:00");
        let today = format!("h~{}", crate::model::fmt_utc(day));
        let entry = crate::history::day_entry_uid("h", day);
        v.set_task_done(&today, true).unwrap();
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        assert!(snap_event(&v, &entry).is_some());
        v.set_task_done(&today, false).unwrap();
        v.replan(ts("2026-11-02T10:00:00")).unwrap();
        assert!(snap_event(&v, &entry).is_none());
    }

    #[test]
    fn a_day_taken_back_in_the_folder_loses_its_entry_with_the_approval() {
        let (d, mut v) = setup(1);
        habit(&mut v);
        let day = ts("2026-11-02T07:00:00");
        let entry = crate::history::day_entry_uid("h", day);
        v.set_task_done(&format!("h~{}", crate::model::fmt_utc(day)), true).unwrap();
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let edit = |v: &Vault| {
            let open = Item::Task(Task { done_at: vec![], ..snap_task(v, "h") });
            std::fs::write(d.0.join("data").join(open.rel_path()), open.to_ics(v.tz())).unwrap();
        };
        edit(&v);
        assert!(snap_event(&v, &entry).is_some(), "not before the user agrees");
        v.reject(&["h".into()]).unwrap();
        assert!(snap_event(&v, &entry).is_some());
        edit(&v);
        // The way the app approves; `kb` uses `approve`.
        let shown: Vec<_> = v.review().unwrap().iter().map(|c| c.shown(v.tz())).collect();
        v.approve_shown(&shown, false).unwrap();
        assert!(snap_event(&v, &entry).is_none());
        assert!(v.review().unwrap().is_empty());
    }

    /// A day that has left the series looks almost like one that was taken back.
    #[test]
    fn a_finished_day_keeps_its_entry_whatever_happens_to_the_series() {
        let done = |v: &mut Vault, day: Timestamp| {
            v.set_task_done(&format!("h~{}", crate::model::fmt_utc(day)), true).unwrap();
            crate::history::day_entry_uid("h", day)
        };
        let monday = ts("2026-11-02T07:00:00");

        // Another device's clock is ahead: for it the day is over, here not quite.
        let (_d, mut v) = setup(1);
        habit(&mut v);
        let entry = done(&mut v, monday);
        v.replan(ts("2026-11-02T21:00:01")).unwrap();
        assert!(snap_task(&v, "h").done_at.is_empty());
        v.replan(ts("2026-11-02T20:59:00")).unwrap();
        assert!(snap_event(&v, &entry).is_some());

        // Thursday's was moved to Monday and done there. The series forgets the move as well.
        let (_d, mut v) = setup(1);
        habit(&mut v);
        let thursday = ts("2026-11-05T07:00:00");
        let mut t = snap_task(&v, "h");
        t.set_moved(thursday, Some("2026-11-02".parse().unwrap()), v.tz());
        v.save_user_item(&Item::Task(t), false).unwrap();
        let entry = done(&mut v, thursday);
        for now in ["2026-11-02T22:00:00", "2026-11-02T22:10:00", "2026-11-03T08:00:00"] {
            v.replan(ts(now)).unwrap();
            assert!(snap_event(&v, &entry).is_some(), "{now}");
        }
        assert!(snap_task(&v, "h").moved.is_empty());

        // The window is made longer after the day has left, the same evening or a day later.
        for (rule, amount, over, end) in [
            ("FREQ=DAILY", false, "2026-11-02T21:10:00", "2026-11-02T23:00:00"),
            ("FREQ=DAILY", true, "2026-11-02T21:10:00", "2026-11-02T23:00:00"),
            ("FREQ=WEEKLY", false, "2026-11-03T08:00:00", "2026-11-03T21:00:00"),
        ] {
            let (_d, mut v) = setup(1);
            let h = habit(&mut v);
            v.save_user_item(&Item::Task(Task { rrule: Some(rule.into()), ..h.clone() }), false).unwrap();
            if amount {
                let water = checklist::parse(&h.description).unwrap()[0].key.clone();
                let today = format!("h~{}", crate::model::fmt_utc(monday));
                v.check_line(&today, &water, Op::Add(1), ts("2026-11-02T12:00:00")).unwrap();
            }
            let entry = done(&mut v, monday);
            v.replan(ts(over)).unwrap();
            assert!(snap_task(&v, "h").done_at.is_empty());
            let longer = Task { due: Some(ts(end)), ..snap_task(&v, "h") };
            v.save_user_item(&Item::Task(longer), false).unwrap();
            v.replan(ts(over) + SignedDuration::from_mins(5)).unwrap();
            let kept = snap_event(&v, &entry).unwrap_or_else(|| panic!("{rule} {amount}"));
            assert_eq!(kept.ticks.len(), usize::from(amount));

            // The day is in the list again. A line checked now joins what is already there.
            let stretch = checklist::parse(&h.description).unwrap()[1].key.clone();
            let today = format!("h~{}", crate::model::fmt_utc(monday));
            v.check_line(&today, &stretch, Op::Add(1), ts(over) + SignedDuration::from_mins(6)).unwrap();
            for later in [SignedDuration::from_mins(7), SignedDuration::from_hours(20)] {
                v.replan(ts(over) + later).unwrap();
                let kept = snap_event(&v, &entry).unwrap_or_else(|| panic!("{rule} {amount} {later}"));
                assert!(kept.is_done_at(kept.start));
                assert_eq!(kept.ticks.len(), usize::from(amount) + 1, "{rule} {later}");
            }
            assert!(snap_task(&v, "h").ticks.is_empty(), "the series still forgets the day");
        }
    }

    #[test]
    fn ticks_arriving_late_for_a_finished_day_join_its_entry() {
        let (_d, mut v) = setup(1);
        let h = habit(&mut v);
        let key = checklist::parse(&h.description).unwrap()[1].key.clone();
        let day = ts("2026-11-02T07:00:00");
        v.set_task_done(&format!("h~{}", crate::model::fmt_utc(day)), true).unwrap();
        v.replan(ts("2026-11-03T08:00:00")).unwrap();
        let entry_uid = crate::history::day_entry_uid("h", day);
        assert!(snap_event(&v, &entry_uid).unwrap().ticks.is_empty());

        // Another device ticked that day while offline; the merge brings it into the series.
        let mut s = snap_task(&v, "h");
        s.ticks.push(Tick { at: ts("2026-11-02T08:00:00"), occurrence: Some(day), key, op: Op::Add(1) });
        s.done_at = vec![day];
        v.save_user_item(&Item::Task(s), false).unwrap();
        v.replan(ts("2026-11-03T08:05:00")).unwrap();
        assert_eq!(snap_event(&v, &entry_uid).unwrap().ticks.len(), 1);
        let s = snap_task(&v, "h");
        assert!(s.ticks.is_empty() && s.done_at.is_empty());
    }

    /// The entry waits in the review with an edit from the folder while the day ends.
    #[test]
    fn an_amount_is_not_lost_while_the_entry_of_its_day_waits_in_the_review() {
        for approve in [true, false] {
            let (d, mut v) = setup(1);
            let h = habit(&mut v);
            let key = checklist::parse(&h.description).unwrap()[1].key.clone();
            let day = ts("2026-11-02T07:00:00");
            let today = format!("h~{}", crate::model::fmt_utc(day));
            let uid = crate::history::day_entry_uid("h", day);
            v.set_task_done(&today, true).unwrap();
            v.replan(ts("2026-11-02T09:00:00")).unwrap();
            let edited = Item::Event(Event { summary: "Edited".into(), ..snap_event(&v, &uid).unwrap() });
            std::fs::write(d.0.join("data").join(edited.rel_path()), edited.to_ics(v.tz())).unwrap();
            v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T12:00:00")).unwrap();
            v.replan(ts("2026-11-02T22:00:00")).unwrap();
            assert!(snap_event(&v, &uid).unwrap().ticks.is_empty(), "the edit is not decided");

            if approve {
                v.approve(std::slice::from_ref(&uid), false).unwrap();
            } else {
                v.reject(std::slice::from_ref(&uid)).unwrap();
            }
            v.replan(ts("2026-11-02T22:10:00")).unwrap();
            let e = snap_event(&v, &uid).unwrap();
            assert_eq!((e.ticks.len(), e.summary == "Edited"), (1, approve));
            let s = snap_task(&v, "h");
            assert!(s.ticks.is_empty() && s.done_at.is_empty(), "then the series forgets the day");
        }
    }

    /// The user's edit of the entry has a mistake in it: the end of the day does not
    /// overwrite the file, nor does taking the day back, and no amount is lost.
    #[test]
    fn an_entry_with_a_mistake_in_its_file_is_left_alone_when_its_day_ends() {
        let (d, mut v) = setup(1);
        let h = habit(&mut v);
        let key = checklist::parse(&h.description).unwrap()[1].key.clone();
        let day = ts("2026-11-02T07:00:00");
        let today = format!("h~{}", crate::model::fmt_utc(day));
        let uid = crate::history::day_entry_uid("h", day);
        v.set_task_done(&today, true).unwrap();
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let path = d.0.join("data").join(Item::Event(snap_event(&v, &uid).unwrap()).rel_path());
        let good = std::fs::read_to_string(&path).unwrap();
        let bad = good.replace("SUMMARY:", "SUMMARY:Edited ").replace("DTSTART", "DTSTRAT");
        assert_ne!(good, bad);
        std::fs::write(&path, &bad).unwrap();
        v.check_line(&today, &key, Op::Add(1), ts("2026-11-02T12:00:00")).unwrap();
        v.set_task_done(&today, false).unwrap();
        v.set_task_done(&today, true).unwrap();
        v.replan(ts("2026-11-02T22:00:00")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);

        // Corrected and approved: the edit and the amount are both there.
        std::fs::write(&path, bad.replace("DTSTRAT", "DTSTART")).unwrap();
        v.approve(std::slice::from_ref(&uid), false).unwrap();
        v.replan(ts("2026-11-02T22:10:00")).unwrap();
        let e = snap_event(&v, &uid).unwrap();
        assert!(e.summary.starts_with("Edited ") && e.ticks.len() == 1, "{e:?}");
        assert!(snap_task(&v, "h").ticks.is_empty());
    }

    #[test]
    fn a_finished_occurrence_of_an_own_event_with_ticks_is_taken_out_of_the_series() {
        let (_d, mut v) = setup(1);
        let e = Event {
            uid: "shop".into(),
            account: Account::PRIVATE,
            origin: Origin::Local,
            summary: "Shopping".into(),
            location: String::new(),
            description: "- [ ] Bread\n- [ ] Milk".into(),
            start: ts("2026-11-02T17:00:00"),
            end: ts("2026-11-02T18:00:00"),
            all_day: false,
            rrule: Some("FREQ=WEEKLY".into()),
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: vec![],
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            ticks: vec![],
            done: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        };
        v.save_user_item(&Item::Event(e.clone()), false).unwrap();
        let key = checklist::parse(&e.description).unwrap()[0].key.clone();
        let day = ts("2026-11-02T17:00:00");
        v.check_event_line("shop", day, &key, Op::Add(1), ts("2026-11-02T17:10:00")).unwrap();
        v.replan(ts("2026-11-02T17:30:00")).unwrap();
        assert_eq!(snap_event(&v, "shop").unwrap().ticks.len(), 1, "still under way");

        v.replan(ts("2026-11-02T19:00:00")).unwrap();
        let series = snap_event(&v, "shop").unwrap();
        assert!(series.ticks.is_empty() && series.exdates == vec![day], "{series:?}");
        let one = snap_event(&v, &crate::history::day_entry_uid("shop", day)).unwrap();
        assert_eq!(
            (one.start, one.end, one.rrule.as_deref(), one.ticks.len()),
            (day, ts("2026-11-02T18:00:00"), None, 1)
        );
        // The next week is still part of the series.
        assert_eq!(series.occurrences(v.tz(), ts("2026-11-09T00:00:00"), ts("2026-11-10T00:00:00")).len(), 1);
    }
}
