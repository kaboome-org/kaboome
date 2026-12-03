//! What really happened: starting, pausing and finishing work on a task, and
//! checking off Kaboome's own events. See ARCHITECTURE.md › Actual times.
//!
//! The plan lives in planned blocks, reality in worked and running ones (both are
//! `Block`s, see `BlockStatus`). Every operation here is a user action from the
//! app: written and approved in one step, then the plan is redone around it.

use jiff::{SignedDuration, Timestamp};

use crate::checklist::{self, Op, Tick};
use crate::crypto::AwsLc;
use crate::model::{Block, BlockStatus, Item, Origin, Task, Transp, split_occurrence};
use crate::vault::{Result, Vault, VaultError};

/// Work shorter than this was a slip of the finger and leaves no trace.
pub const MIN_WORK: SignedDuration = SignedDuration::from_mins(1);
/// Cutting a planned block at "now" keeps the missed part only if it is at least
/// this long; a few minutes of lateness are not worth a "missed" entry.
const MIN_MISSED: SignedDuration = SignedDuration::from_mins(15);
/// How long the checklist log of a recurring task keeps an occurrence.
const KEEP_TICKS: SignedDuration = SignedDuration::from_hours(24 * 62);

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
                Some(Item::Task(t)) if t.is_recurring() => Ok(t.occurrence(start)),
                _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
            };
        }
        match snap.get(uid) {
            Some(Item::Task(t)) => Ok(t.clone()),
            _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
        }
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

    /// Marks a task (or an occurrence) done or open again.
    pub fn set_task_done(&mut self, uid: &str, done: bool) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(uid)?;
        let before = t.clone();
        match occurrence {
            Some(start) => t.set_done_at(start, done),
            None => t.done = done,
        }
        if t != before {
            self.save_user_item(&Item::Task(t), false)?;
        }
        Ok(())
    }

    /// Records something in the checklist of a task's notes: checked (+1),
    /// unchecked (−1), an estimate of the time left. `key` names the line.
    pub fn check_line(&mut self, task_uid: &str, key: &str, op: Op, now: Timestamp) -> Result<()> {
        let (mut t, occurrence) = self.stored_task(task_uid)?;
        let entries = checklist::parse(&t.description).map_err(|e| VaultError::Invalid(e.to_string()))?;
        if !entries.iter().any(|e| e.key == key) {
            return Err(VaultError::Invalid(t!("vault.lineNotFound")));
        }
        t.ticks.push(Tick { at: whole_second(now), occurrence, key: key.to_owned(), op });
        if t.is_recurring() {
            // Old occurrences only matter for a while (history, statistics).
            let keep_from = now - KEEP_TICKS;
            t.ticks.retain(|x| x.occurrence.is_none_or(|o| o >= keep_from));
        }
        checklist::normalize(&mut t.ticks);
        self.save_user_item(&Item::Task(t), false)?;
        Ok(())
    }

    /// Records something in the checklist of one of Kaboome's own events, for
    /// the occurrence starting at `start` (see `check_line`).
    pub fn check_event_line(&mut self, uid: &str, start: Timestamp, key: &str, op: Op, now: Timestamp) -> Result<()> {
        let mut e = match self.snapshot_shared()?.get(uid) {
            Some(Item::Event(e)) if e.origin == Origin::Local => e.clone(),
            _ => return Err(VaultError::Invalid(t!("vault.notOwnEventLines"))),
        };
        let entries = checklist::parse(&e.description).map_err(|x| VaultError::Invalid(x.to_string()))?;
        if !entries.iter().any(|x| x.key == key) {
            return Err(VaultError::Invalid(t!("vault.lineNotFound")));
        }
        e.ticks.push(Tick { at: whole_second(now), occurrence: Some(start), key: key.to_owned(), op });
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
        let Ok((t, occurrence)) = self.stored_task(&block.task_uid) else { return };
        let Ok(entries) = checklist::parse(&t.description) else { return };
        let Some(line) = checklist::current_time_line(&entries, &t.ticks, occurrence) else { return };
        let worked = block.end.duration_since(block.start);
        if worked > SignedDuration::ZERO {
            let key = line.key.clone();
            let _ = self.check_line(&block.task_uid, &key, Op::Worked(worked), now);
        }
    }

    /// The block whose work is going on right now, if any.
    pub fn running(&self) -> Result<Option<Block>> {
        Ok(self.blocks()?.into_iter().find(|b| b.status == BlockStatus::Running))
    }

    /// Real work on a task so far, a running block counted up to `now`.
    pub fn worked(&self, task_uid: &str, now: Timestamp) -> Result<SignedDuration> {
        Ok(self
            .blocks()?
            .iter()
            .filter(|b| b.task_uid == task_uid && b.is_actual())
            .map(|b| {
                let (s, e) = b.span(now);
                e.duration_since(s)
            })
            .sum())
    }

    /// Starts work on a task now. Whatever else runs stops (one at a time), a
    /// finished task is opened again, and planned blocks under way end here: what
    /// lay before now was missed.
    pub fn start_work(&mut self, task_uid: &str, now: Timestamp) -> Result<Block> {
        let now = whole_second(now);
        let mut task = self.task(task_uid)?;
        if let Some(r) = self.running()? {
            if r.task_uid == task_uid {
                return Ok(r);
            }
            self.end_running(r, now)?;
        }
        if task.done {
            self.set_task_done(task_uid, false)?;
            task.done = false;
        }
        self.cut_planned_at(now, |_| true, None)?;
        let block = Block {
            uid: Vault::new_uid(&AwsLc)?,
            task_uid: task.uid.clone(),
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

    /// Pauses: the running block (if any) becomes worked time up to now.
    /// Returns it, or `None` if nothing ran or it was too short to keep.
    pub fn stop_work(&mut self, now: Timestamp) -> Result<Option<Block>> {
        let now = whole_second(now);
        let Some(r) = self.running()? else { return Ok(None) };
        let kept = self.end_running(r, now)?;
        self.replan(now)?;
        Ok(kept)
    }

    /// Marks a task done. Its running work stops; `block`, a planned block of it
    /// that is under way (the check mark in the calendar), counts as worked up to
    /// now; its other planned blocks under way end here. Returns the real work on
    /// the task in total.
    pub fn finish_task(&mut self, task_uid: &str, block: Option<&str>, now: Timestamp) -> Result<SignedDuration> {
        let now = whole_second(now);
        let task = self.task(task_uid)?;
        if let Some(r) = self.running()?.filter(|r| r.task_uid == task_uid) {
            self.end_running(r, now)?;
        }
        let done_here = block.and_then(|uid| {
            self.blocks().ok()?.into_iter().find(|b| {
                b.uid == uid
                    && b.task_uid == task_uid
                    && b.status == BlockStatus::Planned
                    && b.start < now
                    && now < b.end
            })
        });
        if let Some(mut b) = done_here.clone() {
            (b.end, b.status, b.pinned) = (now, BlockStatus::Worked, false);
            self.save_user_item(&Item::Block(b.clone()), false)?;
            self.book_work(&b, now);
        }
        self.cut_planned_at(now, |b| b.task_uid == task_uid, done_here.as_ref().map(|b| b.uid.as_str()))?;
        if !task.done {
            self.set_task_done(task_uid, true)?;
        }
        self.replan(now)?;
        self.worked(task_uid, now)
    }

    /// "Done after all": a missed block becomes worked time, as planned. For
    /// recording afterwards what happened without pressing start.
    pub fn confirm_block(&mut self, uid: &str, now: Timestamp) -> Result<()> {
        let mut b = match self.snapshot_shared()?.get(uid) {
            Some(Item::Block(b)) if b.is_missed(now) => b.clone(),
            _ => return Err(VaultError::Invalid(t!("vault.blockNotMissed"))),
        };
        (b.status, b.pinned) = (BlockStatus::Worked, false);
        self.save_user_item(&Item::Block(b.clone()), false)?;
        self.book_work(&b, now);
        self.replan(now)?;
        Ok(())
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

    /// Planned blocks under way at `now` (and chosen by `which`) end at `now`:
    /// what lay before is kept as missed, unless it is too short to matter.
    fn cut_planned_at(&mut self, now: Timestamp, which: impl Fn(&Block) -> bool, except: Option<&str>) -> Result<()> {
        for mut b in self.blocks()? {
            let under_way = b.status == BlockStatus::Planned && b.start < now && now < b.end;
            if !under_way || !which(&b) || Some(b.uid.as_str()) == except {
                continue;
            }
            if now.duration_since(b.start) < MIN_MISSED {
                self.delete_user_item(&b.uid)?;
            } else {
                b.end = now;
                self.save_user_item(&Item::Block(b), false)?;
            }
        }
        Ok(())
    }
}

/// A plaintext event stays plaintext: checking it off is no new consent.
fn is_plaintext(uid: &str, v: &Vault) -> Result<bool> {
    Ok(matches!(v.snapshot_shared()?.get(uid), Some(Item::Event(e)) if !e.encrypt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Account, Event};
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
            min_chunk: SignedDuration::from_mins(30),
            max_chunk: SignedDuration::from_hours(2),
            earliest: None,
            due: None,
            done: false,
            encrypt: true,
            rrule: None,
            done_at: vec![],
            ticks: vec![],
        };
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

    #[test]
    fn start_pause_finish_leave_what_happened() {
        let (_d, mut v) = setup(3);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let planned = blocks(&v);
        assert_eq!(planned[0].start, ts("2026-11-02T09:00:00"));

        // Started 30 minutes into the first planned block: that half hour was missed.
        let r = v.start_work("t", ts("2026-11-02T09:30:00")).unwrap();
        assert_eq!(r.status, BlockStatus::Running);
        let b = blocks(&v);
        assert_eq!((b[0].uid.as_str(), b[0].end), (planned[0].uid.as_str(), ts("2026-11-02T09:30:00")));
        assert!(b[0].is_missed(ts("2026-11-02T09:30:00")));
        assert_eq!(v.running().unwrap().unwrap().uid, r.uid);

        // Pause after 45 minutes: worked time, and 2h15 still to plan.
        let w = v.stop_work(ts("2026-11-02T10:15:00")).unwrap().unwrap();
        assert_eq!(
            (w.start, w.end, w.status),
            (ts("2026-11-02T09:30:00"), ts("2026-11-02T10:15:00"), BlockStatus::Worked)
        );
        assert!(v.running().unwrap().is_none());
        let ahead: SignedDuration = blocks(&v)
            .iter()
            .filter(|b| b.status == BlockStatus::Planned && b.start >= ts("2026-11-02T10:15:00"))
            .map(|b| b.end.duration_since(b.start))
            .sum();
        assert_eq!(ahead, SignedDuration::from_mins(135));

        // Second round, then done: the future plan disappears, history stays.
        v.start_work("t", ts("2026-11-02T11:00:00")).unwrap();
        let total = v.finish_task("t", None, ts("2026-11-02T11:20:00")).unwrap();
        assert_eq!(total, SignedDuration::from_mins(65));
        let after = blocks(&v);
        assert!(after.iter().all(|b| b.end <= ts("2026-11-02T11:20:00")), "{after:?}");
        assert_eq!(after.iter().filter(|b| b.status == BlockStatus::Worked).count(), 2);
        let Item::Task(t) = &v.snapshot().unwrap()["t"] else { panic!() };
        assert!(t.done);

        // Everything survives a reload from the folder.
        let reread = Vault::open(&_d.0).unwrap();
        assert_eq!(reread.snapshot().unwrap(), v.snapshot().unwrap());
        assert!(reread.review().unwrap().is_empty());
    }

    #[test]
    fn only_one_task_runs_at_a_time_and_slips_leave_no_trace() {
        let (_d, mut v) = setup(2);
        other_task(&mut v);
        v.start_work("t", ts("2026-11-02T09:00:00")).unwrap();
        v.start_work("u", ts("2026-11-02T09:40:00")).unwrap();
        let actual: Vec<_> = blocks(&v).into_iter().filter(Block::is_actual).collect();
        assert_eq!(actual.len(), 2);
        assert_eq!((actual[0].task_uid.as_str(), actual[0].status), ("t", BlockStatus::Worked));
        assert_eq!((actual[1].task_uid.as_str(), actual[1].status), ("u", BlockStatus::Running));

        v.start_work("t", ts("2026-11-02T09:40:30")).unwrap();
        assert!(!blocks(&v).iter().any(|b| b.task_uid == "u" && b.is_actual()), "30 seconds are a mistake");
    }

    #[test]
    fn checking_a_block_under_way_records_it_and_finishes_the_task() {
        let (_d, mut v) = setup(4);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let first = blocks(&v)[0].clone();
        let total = v.finish_task("t", Some(&first.uid), ts("2026-11-02T10:00:00")).unwrap();
        assert_eq!(total, SignedDuration::from_hours(1));
        let b = blocks(&v);
        assert_eq!(b.len(), 1);
        assert_eq!(
            (b[0].uid.as_str(), b[0].status, b[0].end),
            (first.uid.as_str(), BlockStatus::Worked, ts("2026-11-02T10:00:00"))
        );
    }

    #[test]
    fn missed_blocks_can_be_confirmed_afterwards() {
        let (_d, mut v) = setup(4);
        v.replan(ts("2026-11-02T09:00:00")).unwrap();
        let first = blocks(&v)[0].clone();
        // Next day: the plan of yesterday was missed and the work planned anew.
        let later = ts("2026-11-03T09:00:00");
        v.replan(later).unwrap();
        assert!(blocks(&v).iter().any(|b| b.uid == first.uid && b.is_missed(later)));
        assert!(v.confirm_block("t", later).is_err());
        v.confirm_block(&first.uid, later).unwrap();
        assert_eq!(v.worked("t", later).unwrap(), first.end.duration_since(first.start));
        let ahead: SignedDuration = blocks(&v)
            .iter()
            .filter(|b| b.status == BlockStatus::Planned && b.start >= later)
            .map(|b| b.end.duration_since(b.start))
            .sum();
        assert_eq!(ahead, SignedDuration::from_hours(4) - first.end.duration_since(first.start));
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
            link: None,
            editable: true,
            invited: false,
            ticks: vec![],
            done: vec![],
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
    fn recurring_tasks_plan_each_occurrence_and_let_missed_ones_lapse() {
        let (_d, mut v) = setup(1);
        habit(&mut v);
        v.replan(ts("2026-11-02T08:00:00")).unwrap();
        let first = blocks(&v);
        let today = format!("h~{}", crate::model::fmt_utc(ts("2026-11-02T07:00:00")));
        assert_eq!(first[0].task_uid, today);
        assert_eq!(first[0].start, ts("2026-11-02T08:00:00"));
        assert_eq!(first.iter().filter(|b| b.task_uid == today).count(), 1);
        assert!(first.iter().any(|b| b.task_uid.ends_with(&crate::model::fmt_utc(ts("2026-11-03T07:00:00")))));

        // Done today: the series remembers the occurrence, the rest of today is free.
        v.finish_task(&today, None, ts("2026-11-02T08:10:00")).unwrap();
        let Item::Task(h) = v.snapshot().unwrap()["h"].clone() else { panic!() };
        assert_eq!(h.done_at, vec![ts("2026-11-02T07:00:00")]);
        assert!(!h.done, "the series goes on");

        // Tomorrow's occurrence is missed entirely: after its window it is not made up.
        v.replan(ts("2026-11-03T22:00:00")).unwrap();
        let tomorrow = format!("h~{}", crate::model::fmt_utc(ts("2026-11-03T07:00:00")));
        assert!(blocks(&v).iter().filter(|b| b.task_uid == tomorrow).all(|b| b.end <= ts("2026-11-03T21:00:00")));
        assert!(!blocks(&v).iter().any(|b| b.task_uid == tomorrow && b.start >= ts("2026-11-03T22:00:00")));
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
}
