//! Deterministic focus-time planner and blocker computation.
//! See docs/PRINCIPLES.md and ARCHITECTURE.md › Scheduler and › Mapping to Google.
//!
//! Tasks are not scheduled one by one. The user commits tasks to days; the
//! planner reserves **focus blocks** on each day, per calendar, that add up to
//! the remaining effort of the tasks committed to it. A focus block belongs to
//! no task: what to do in it is chosen when it begins.

use std::collections::{BTreeMap, HashSet};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::model::{Account, Block, BlockStatus, Item, Origin, Rule, State, Task, Transp, split_occurrence};

pub type Interval = (Timestamp, Timestamp);

const GRANULARITY: SignedDuration = SignedDuration::from_mins(15);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub timezone: String,
    pub horizon_days: u16,
    /// A day's focus blocks become busy once its slack (free time that day minus
    /// the focus time needed) drops below `pressure_factor × needed`, if one of
    /// its tasks has a deadline.
    pub pressure_factor: f64,
    /// Busy intervals closer than this are merged into one blocker.
    pub blocker_merge_gap_mins: u16,
    /// Base of the https links in "Blocked" entries (`<base>/open/#<ref>`), e.g.
    /// the GitHub Pages site. Must be the same on all devices.
    #[serde(default = "default_link_base")]
    pub link_base: String,
    /// Shortest and longest focus block, and the break between two of a day.
    #[serde(default = "default_focus_min")]
    pub focus_min_mins: u16,
    #[serde(default = "default_focus_max")]
    pub focus_max_mins: u16,
    #[serde(default = "default_focus_break")]
    pub focus_break_mins: u16,
    /// A gap between busy events at least this long is a free window: Kaboome
    /// keeps alerting until a task is started (see `alarm`).
    #[serde(default = "default_free_window")]
    pub free_window_mins: u16,
}

/// The project's GitHub Pages site (built from `site-src/` in the repository).
pub const DEFAULT_LINK_BASE: &str = "https://kaboome-org.github.io/kaboome";

fn default_link_base() -> String {
    DEFAULT_LINK_BASE.into()
}
fn default_focus_min() -> u16 {
    30
}
fn default_focus_max() -> u16 {
    120
}
fn default_focus_break() -> u16 {
    15
}
fn default_free_window() -> u16 {
    15
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            timezone: "Europe/Berlin".into(),
            horizon_days: 21,
            pressure_factor: 1.0,
            blocker_merge_gap_mins: 0,
            link_base: default_link_base(),
            focus_min_mins: default_focus_min(),
            focus_max_mins: default_focus_max(),
            focus_break_mins: default_focus_break(),
            free_window_mins: default_free_window(),
        }
    }
}

impl Settings {
    pub fn tz(&self) -> Result<TimeZone, String> {
        TimeZone::get(&self.timezone).map_err(|e| t!("vault.timezone", tz = format!("{:?}", self.timezone), error = e))
    }

    fn mins(m: u16) -> SignedDuration {
        SignedDuration::from_mins(m as i64)
    }
}

pub struct Input<'a> {
    pub now: Timestamp,
    pub settings: &'a Settings,
    /// Plannable tasks: plain ones and occurrences of recurring ones.
    pub tasks: &'a [Task],
    /// Everything that occupies time, except Kaboome's own blocks and blockers.
    pub busy: &'a [Interval],
    pub blocks: &'a [Block],
    pub states: &'a [State],
    /// This person's member tag: a group's tasks committed by someone else get
    /// no focus time here.
    pub me: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub blocks: Vec<Block>,
    /// Days whose focus time does not fit.
    pub at_risk: Vec<Risk>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Risk {
    pub day: Date,
    pub account: Account,
    /// Focus time that could not be reserved on that day.
    pub missing: SignedDuration,
}

/// Start of a local day.
pub fn day_start(d: Date, tz: &TimeZone) -> Timestamp {
    d.to_zoned_datetime(tz.clone()).map(|z| z.timestamp()).unwrap_or(Timestamp::MAX)
}

/// The local day `t` falls on.
pub fn day_of(t: Timestamp, tz: &TimeZone) -> Date {
    t.to_zoned_datetime(tz.clone()).date()
}

/// Real work on each task so far (a running block counted up to `now`).
pub fn worked_by_task(blocks: &[Block], now: Timestamp) -> BTreeMap<&str, SignedDuration> {
    let mut out: BTreeMap<&str, SignedDuration> = BTreeMap::new();
    for b in blocks.iter().filter(|b| b.is_actual()) {
        if let Some(t) = &b.task_uid {
            let (s, e) = b.span(now);
            *out.entry(t.as_str()).or_default() += e.duration_since(s);
        }
    }
    out
}

/// What is still to do on a task.
pub fn remaining(task: &Task, worked: &BTreeMap<&str, SignedDuration>) -> SignedDuration {
    (task.duration - worked.get(task.uid.as_str()).copied().unwrap_or_default()).max(SignedDuration::ZERO)
}

/// Reserves focus time. The result depends only on the input, so devices that see
/// the same state produce the same plan; `block_id` must be deterministic too.
pub fn schedule(input: &Input, block_id: &dyn Fn(&str, u32) -> String) -> Result<Plan, String> {
    let s = input.settings;
    let tz = s.tz()?;
    let now = input.now;
    let start = ceil_to(now, GRANULARITY);
    // At two in the night, hours that began yesterday still belong to yesterday.
    let today = work_day(input.states, now, &tz);
    let last_day =
        day_of(now, &tz).checked_add(jiff::ToSpan::days(s.horizon_days as i64)).map_err(|e| e.to_string())?;
    let (min, max, gap) =
        (Settings::mins(s.focus_min_mins), Settings::mins(s.focus_max_mins), Settings::mins(s.focus_break_mins));

    let worked = worked_by_task(input.blocks, now);
    // Focus time needed per (day, calendar): the remaining effort of what is committed to it.
    let mut need: BTreeMap<(Date, Account), SignedDuration> = BTreeMap::new();
    // The earliest deadline among each day's tasks: pressure counts the free time before it.
    let mut deadline: BTreeMap<(Date, Account), Timestamp> = BTreeMap::new();
    for t in input.tasks.iter().filter(|t| !t.done && t.by.as_deref().is_none_or(|b| Some(b) == input.me)) {
        let Some(day) = t.day.filter(|d| *d >= today && *d < last_day) else { continue };
        let r = remaining(t, &worked);
        if r > SignedDuration::ZERO {
            *need.entry((day, t.account)).or_default() += r;
            if let Some(due) = t.due {
                let d = deadline.entry((day, t.account)).or_insert(due);
                *d = (*d).min(due);
            }
        }
    }
    let pinned_by_task: HashSet<&str> = input.tasks.iter().filter_map(|t| t.block.as_deref()).collect();

    let mut out: Vec<Block> = Vec::new();
    let mut occupied = normalize(input.busy.to_vec());
    let mut have: BTreeMap<(Date, Account), SignedDuration> = BTreeMap::new();
    let mut movable: BTreeMap<(Date, Account), Vec<&Block>> = BTreeMap::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let actual: Vec<Interval> = input.blocks.iter().filter(|b| b.is_actual()).map(|b| b.span(now)).collect();

    for b in input.blocks {
        // What really happened stays, also once its task is done and gone.
        if b.is_actual() {
            occupied = normalize([occupied, vec![b.span(now)]].concat());
            used_ids.insert(b.uid.clone());
            out.push(b.clone());
            continue;
        }
        let key = (work_day(input.states, b.start, &tz), b.account);
        if b.end <= now {
            // Missed focus time stays for the record, unless real work covers it.
            if !actual.iter().any(|(s, e)| *s < b.end && b.start < *e) {
                used_ids.insert(b.uid.clone());
                out.push(b.clone());
            }
            continue;
        }
        // Planned blocks of a single task (older versions) give way to focus time.
        if b.task_uid.is_some() {
            continue;
        }
        let under_way = b.start < now;
        let pinned = b.pinned || pinned_by_task.contains(b.uid.as_str());
        // Focus time under way on a day with nothing left to do ends now.
        if under_way && !pinned && need.get(&key).is_none_or(|n| *n <= SignedDuration::ZERO) {
            let cut = Block { end: now, ..b.clone() };
            if !actual.iter().any(|(s, e)| *s < cut.end && cut.start < *e) {
                used_ids.insert(b.uid.clone());
                out.push(cut);
            }
            continue;
        }
        if under_way || pinned {
            *have.entry(key).or_default() += b.end.duration_since(b.start.max(now));
            occupied = normalize([occupied, vec![(b.start, b.end)]].concat());
            used_ids.insert(b.uid.clone());
            let mut kept = b.clone();
            kept.pinned = b.pinned || pinned_by_task.contains(b.uid.as_str());
            out.push(kept);
        } else {
            movable.entry(key).or_default().push(b);
        }
    }

    let mut at_risk = Vec::new();
    for (&(day, account), &needed) in &need {
        let mut want = round_up(round_up(needed) - have.get(&(day, account)).copied().unwrap_or_default());
        let to = day_start(day.tomorrow().map_err(|e| e.to_string())?, &tz);
        // After midnight, in hours that began on `day`, what held at its end still does.
        let from = day_start(day, &tz).max(start).min(to - SignedDuration::from_secs(1));
        let rules: Vec<&Rule> =
            input.states.iter().filter(|st| st.overlaps(from, to, &tz)).flat_map(|st| &st.rules).collect();
        if rules.iter().any(|r| matches!(r, Rule::NoFocus)) {
            if want > SignedDuration::ZERO {
                at_risk.push(Risk { day, account, missing: want });
            }
            continue;
        }
        let cap = rules.iter().filter_map(|r| if let Rule::FocusMax(d) = r { Some(*d) } else { None }).min();
        let mut capped = SignedDuration::ZERO;
        if let Some(cap) = cap {
            let already = have.get(&(day, account)).copied().unwrap_or_default();
            let allowed = (cap - already).max(SignedDuration::ZERO);
            if want > allowed {
                capped = want - allowed;
                want = allowed;
            }
        }
        // Outside the user's hours the day counts as taken; hours that cross midnight
        // reach into the next day, up to a state that rules out focus time there.
        let hours = work_time(input.states, day, &tz);
        let mut free = subtract(&subtract(&hours, &[(Timestamp::MIN, start)]), &occupied);
        if let Some(&(_, end)) = hours.last().filter(|(_, e)| *e > to) {
            let quiet = input.states.iter().filter(|st| st.rules.contains(&Rule::NoFocus));
            let quiet = quiet.flat_map(|st| st.occurrences(&tz, to, end));
            free = subtract(&free, &normalize(quiet.map(|(s, e)| (s.max(to), e.unwrap_or(end))).collect()));
        }
        let pressured = deadline.get(&(day, account)).is_some_and(|due| {
            let before: SignedDuration = subtract(&free, &[(*due, Timestamp::MAX)])
                .iter()
                .map(|(s, e)| e.duration_since(*s))
                .filter(|d| *d >= min.min(want))
                .sum();
            (before - want).as_secs_f64() < s.pressure_factor * want.as_secs_f64()
        });
        let transp = if pressured { Transp::Busy } else { Transp::Free };

        let mut own: Vec<Interval> = Vec::new();
        let mut placed: Vec<Block> = Vec::new();
        let mut place = |b: Block, free: &mut Vec<Interval>, own: &mut Vec<Interval>, want: &mut SignedDuration| {
            *free = subtract(free, &[(b.start, b.end)]);
            own.push((b.start, b.end));
            *want -= b.end.duration_since(b.start);
            placed.push(b);
        };
        // Stability: existing focus blocks that still fit stay (possibly shortened).
        let mut existing = movable.remove(&(day, account)).unwrap_or_default();
        existing.sort_by_key(|b| (b.start, b.uid.clone()));
        for b in existing {
            if want <= SignedDuration::ZERO {
                break;
            }
            let Some(len) = piece_len(want, b.end.duration_since(b.start), min, max) else { continue };
            let end = b.start + len;
            if contained(&subtract(&free, &padded(&own, gap)), b.start, end) {
                used_ids.insert(b.uid.clone());
                let kept = Block { end, transp, summary: FOCUS_TITLE.into(), ..b.clone() };
                place(kept, &mut free, &mut own, &mut want);
            }
        }
        let series = format!("focus~{account}~{}", day.strftime("%Y%m%d"));
        let mut idx = 0u32;
        while want > SignedDuration::ZERO {
            let avail = subtract(&free, &padded(&own, gap));
            let Some((s0, len)) =
                avail.iter().find_map(|(s, e)| Some((*s, piece_len(want, e.duration_since(*s), min, max)?)))
            else {
                break;
            };
            let uid = loop {
                let id = block_id(&series, idx);
                idx += 1;
                if used_ids.insert(id.clone()) {
                    break id;
                }
            };
            let b = Block {
                uid,
                task_uid: None,
                account,
                summary: FOCUS_TITLE.into(),
                start: s0,
                end: s0 + len,
                transp,
                pinned: false,
                status: BlockStatus::Planned,
            };
            place(b, &mut free, &mut own, &mut want);
        }
        let missing = want.max(SignedDuration::ZERO) + capped;
        if missing > SignedDuration::ZERO {
            at_risk.push(Risk { day, account, missing });
        }
        for b in &placed {
            occupied = normalize([occupied, vec![(b.start, b.end)]].concat());
        }
        out.extend(placed);
    }

    out.sort_by(|a, b| (a.start, &a.uid).cmp(&(b.start, &b.uid)));
    Ok(Plan { blocks: out, at_risk })
}

/// The title focus blocks carry in the folder; the app shows its own words.
pub const FOCUS_TITLE: &str = "Focus";

fn round_up(d: SignedDuration) -> SignedDuration {
    if d <= SignedDuration::ZERO {
        return SignedDuration::ZERO;
    }
    let step = GRANULARITY.as_secs();
    SignedDuration::from_secs(d.as_secs().div_euclid(step) * step + if d.as_secs() % step == 0 { 0 } else { step })
}

/// The tasks to plan: plain tasks as they are, recurring ones as their
/// occurrences, each committed to the day its window starts on. An occurrence is
/// planned while its window is not over; once it is, it lapses. Occurrences that
/// blocks refer to stay, so worked time remains attributable. States change
/// occurrences while they last (left out, other effort).
pub fn plannable_tasks(
    tasks: &[Task],
    blocks: &[Block],
    states: &[State],
    tz: &TimeZone,
    now: Timestamp,
    to: Timestamp,
) -> Vec<Task> {
    let mut out = Vec::new();
    for t in tasks {
        if !t.is_recurring() {
            if !t.done {
                out.push(t.clone());
            }
            continue;
        }
        let mut starts: std::collections::BTreeSet<Timestamp> = std::collections::BTreeSet::new();
        if !t.done {
            // Moved occurrences count where they were moved to.
            starts.extend(
                t.planned_windows(tz, now, to)
                    .into_iter()
                    .filter(|(_, s, e)| *e > now && (*e <= to || *s <= now))
                    .map(|(k, _, _)| k),
            );
        }
        for b in blocks {
            if let Some((series, start)) = b.task_uid.as_deref().and_then(split_occurrence)
                && series == t.uid
                && t.occurrence_window(start, tz).1 <= now
            {
                starts.insert(start);
            }
        }
        for key in starts {
            let mut o = t.occurrence_in(key, tz);
            let start = o.earliest.unwrap_or(key);
            o.day = Some(day_of(start, tz));
            let rules = states.iter().filter(|s| s.covers(start, tz)).flat_map(|s| &s.rules);
            let mut paused = false;
            for r in rules {
                match r {
                    Rule::Pause(uid) if *uid == t.uid => paused = true,
                    Rule::Effort(uid, d) if *uid == t.uid => o.duration = *d,
                    _ => {}
                }
            }
            if paused {
                continue;
            }
            if o.due.is_some_and(|d| d <= now) {
                o.done = true;
            }
            out.push(o);
        }
    }
    out
}

/// What the task list warns about: tasks with a deadline but no day (Kaboome
/// reserves nothing for them, the user decides), tasks committed to a day after
/// their deadline, and tasks committed to a day that is over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub task_uid: String,
    pub kind: NoticeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    /// A deadline, but no day.
    NoDay,
    /// Its day is after its deadline.
    DayAfterDue,
    /// Its day is over and it is not done: log what happened or rethink it.
    Overdue,
}

pub fn notices(tasks: &[Task], states: &[State], me: Option<&str>, tz: &TimeZone, now: Timestamp) -> Vec<Notice> {
    let today = work_day(states, now, tz);
    let mut out = Vec::new();
    for t in tasks.iter().filter(|t| !t.done && !t.is_recurring() && t.by.as_deref().is_none_or(|b| Some(b) == me)) {
        let kind = match (t.day, t.due) {
            (Some(d), _) if d < today => Some(NoticeKind::Overdue),
            (Some(d), Some(due)) if d > day_of(due - SignedDuration::from_secs(1), tz) => Some(NoticeKind::DayAfterDue),
            (None, Some(_)) => Some(NoticeKind::NoDay),
            _ => None,
        };
        if let Some(kind) = kind {
            out.push(Notice { task_uid: t.uid.clone(), kind });
        }
    }
    out
}

/// The hours a state sets for one day (`focushours`), as they are: those that
/// cross midnight end on the next day. `None` if it sets none, or does not hold then.
fn hours_from(st: &State, day: Date, tz: &TimeZone) -> Option<Vec<Interval>> {
    let next = day.tomorrow().ok()?;
    if !st.overlaps(day_start(day, tz), day_start(next, tz), tz) {
        return None;
    }
    let hours: Vec<_> =
        st.rules.iter().filter_map(|r| if let Rule::FocusHours(h) = r { Some(h) } else { None }).collect();
    if hours.is_empty() {
        return None;
    }
    let weekday = day.weekday().to_monday_zero_offset() as u8;
    // In local time, so nine o'clock stays nine o'clock when the clocks change.
    let at = |d: Date, min: u16| match min {
        1440 => day_start(next, tz),
        m => d
            .at((m / 60) as i8, (m % 60) as i8, 0, 0)
            .to_zoned_datetime(tz.clone())
            .map_or(day_start(next, tz), |z| z.timestamp()),
    };
    Some(
        hours
            .iter()
            .filter(|h| h.days().any(|d| d == weekday))
            .map(|h| (at(day, h.span().0), at(if h.over_midnight() { next } else { day }, h.span().1)))
            .collect(),
    )
}

/// The part of a calendar day the user's hours leave out (`focushours` of the
/// states of that day). Empty without such a rule: then any free time will do.
pub fn closed_hours(states: &[State], day: Date, tz: &TimeZone) -> Vec<Interval> {
    let Ok(next) = day.tomorrow() else { return vec![] };
    let whole = (day_start(day, tz), day_start(next, tz));
    let mut closed = Vec::new();
    for st in states {
        // The hours of one state add up, with those that began the evening before;
        // those of two states both have to hold.
        let Some(mut open) = hours_from(st, day, tz) else { continue };
        open.extend(day.yesterday().ok().and_then(|d| hours_from(st, d, tz)).unwrap_or_default());
        closed.extend(subtract(&[whole], &normalize(open)));
    }
    normalize(closed)
}

/// The part of the day after `day` that hours crossing midnight count to `day`.
fn after_midnight(states: &[State], day: Date, tz: &TimeZone) -> Vec<Interval> {
    let Ok(next) = day.tomorrow() else { return vec![] };
    let midnight = day_start(next, tz);
    let hours = states.iter().filter_map(|st| hours_from(st, day, tz)).flatten();
    normalize(hours.map(|(s, e)| (s.max(midnight), e)).collect())
}

/// The day focus time at `t` counts to: the one `t` falls on, or the one before
/// if the user's hours began there and crossed midnight.
pub fn work_day(states: &[State], t: Timestamp, tz: &TimeZone) -> Date {
    let day = day_of(t, tz);
    match day.yesterday() {
        Ok(y) if after_midnight(states, y, tz).iter().any(|(s, e)| *s <= t && t < *e) => y,
        _ => day,
    }
}

/// When focus time that counts to `day` may lie. Every moment counts to one day only.
fn work_time(states: &[State], day: Date, tz: &TimeZone) -> Vec<Interval> {
    let Ok(next) = day.tomorrow() else { return vec![] };
    let mut own = vec![(day_start(day, tz), day_start(next, tz))];
    if let Ok(y) = day.yesterday() {
        own = subtract(&own, &after_midnight(states, y, tz));
    }
    own = subtract(&own, &closed_hours(states, day, tz));
    own.extend(subtract(&after_midnight(states, day, tz), &closed_hours(states, next, tz)));
    normalize(own)
}

/// A free window: no busy event, nothing running, and the gap is long enough.
/// While it lasts Kaboome keeps alerting until a task is started.
/// Its end is `None` if nothing busy lies ahead.
pub fn free_window(
    busy: &[Interval],
    running: bool,
    now: Timestamp,
    min_len: SignedDuration,
) -> Option<(Timestamp, Option<Timestamp>)> {
    if running {
        return None;
    }
    let busy = normalize(busy.to_vec());
    if busy.iter().any(|(s, e)| *s <= now && now < *e) {
        return None;
    }
    let from = busy.iter().filter(|(_, e)| *e <= now).map(|(_, e)| *e).max().unwrap_or(Timestamp::MIN);
    let to = busy.iter().filter(|(s, _)| *s > now).map(|(s, _)| *s).min();
    // Only what is still ahead counts: a window nearly over is no reason to start.
    to.is_none_or(|to| to.duration_since(now) >= min_len).then_some((from, to))
}

/// Busy time by source, as needed by the scheduler and the blocker computation.
#[derive(Debug, Default)]
pub struct BusySources {
    /// Native Google events, per account.
    pub native: Vec<(Account, Interval)>,
    /// Kaboome's own events (not blocks).
    pub local_events: Vec<Interval>,
    /// Task blocks that are currently busy, per account. Each block already shows up
    /// in its own account's primary calendar, so only the other account needs a blocker.
    pub busy_blocks: Vec<(Account, Interval)>,
}

impl BusySources {
    /// Busy time overlapping `from`..`to`. Recurring local events count with every
    /// occurrence; native recurring events already arrive expanded from Google.
    pub fn collect<'a>(
        items: impl IntoIterator<Item = &'a Item>,
        tz: &TimeZone,
        from: Timestamp,
        to: Timestamp,
    ) -> Self {
        let mut out = BusySources::default();
        for item in items {
            match item {
                // Zero-length events (reminders, points in time) occupy no time.
                Item::Event(e) if e.end <= e.start => {}
                Item::Event(e) if e.transp == Transp::Busy && e.rrule.is_some() => {
                    for occ in e.occurrences(tz, from, to) {
                        match (e.origin, e.encrypt) {
                            (Origin::Google, _) | (Origin::Local, false) => out.native.push((e.account, occ)),
                            (Origin::Local, true) => out.local_events.push(occ),
                        }
                    }
                }
                // A plaintext event is a real event in its account's primary calendar,
                // so for blockers it counts like a native one.
                Item::Event(e) if e.transp == Transp::Busy => match (e.origin, e.encrypt) {
                    (Origin::Google, _) | (Origin::Local, false) => out.native.push((e.account, (e.start, e.end))),
                    (Origin::Local, true) => out.local_events.push((e.start, e.end)),
                },
                // What really happened is Kaboome's alone; only the plan is shown.
                Item::Block(b) if b.transp == Transp::Busy && !b.is_actual() => {
                    out.busy_blocks.push((b.account, (b.start, b.end)))
                }
                _ => {}
            }
        }
        out
    }

    /// What the scheduler must plan around.
    pub fn for_scheduler(&self) -> Vec<Interval> {
        self.native.iter().map(|(_, i)| *i).chain(self.local_events.iter().copied()).collect()
    }

    pub fn blockers(&self, target: Account, merge_gap: SignedDuration) -> Vec<Interval> {
        let shown: Vec<(Account, Interval)> = self.native.iter().chain(&self.busy_blocks).copied().collect();
        blockers(target, &shown, &self.local_events, merge_gap)
    }
}

/// Busy intervals one account's primary calendar must show as blockers: everything
/// busy except that calendar's own native events, merged so Google learns as
/// little as possible beyond "busy from … to …".
pub fn blockers(
    target: Account,
    native_busy: &[(Account, Interval)],
    local_busy: &[Interval],
    merge_gap: SignedDuration,
) -> Vec<Interval> {
    let mut all: Vec<Interval> = native_busy.iter().filter(|(a, _)| *a != target).map(|(_, i)| *i).collect();
    all.extend_from_slice(local_busy);
    normalize_with_gap(all, merge_gap)
}

fn ceil_to(t: Timestamp, step: SignedDuration) -> Timestamp {
    let secs = t.as_second();
    let step = step.as_secs();
    let rounded =
        if secs % step == 0 && t.subsec_nanosecond() == 0 { secs } else { (secs.div_euclid(step) + 1) * step };
    Timestamp::from_second(rounded).expect("within the valid range")
}

/// Sorts and merges overlapping or touching intervals; drops empty ones.
pub fn normalize(v: Vec<Interval>) -> Vec<Interval> {
    normalize_with_gap(v, SignedDuration::ZERO)
}

fn normalize_with_gap(mut v: Vec<Interval>, gap: SignedDuration) -> Vec<Interval> {
    v.retain(|(s, e)| s < e);
    v.sort();
    let mut out: Vec<Interval> = Vec::with_capacity(v.len());
    for (s, e) in v {
        match out.last_mut() {
            Some(last) if s <= last.1 + gap => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// `a` minus `b`; both normalized.
pub fn subtract(a: &[Interval], b: &[Interval]) -> Vec<Interval> {
    let mut out = Vec::new();
    for &(mut s, e) in a {
        for &(bs, be) in b {
            if be <= s || bs >= e {
                continue;
            }
            if bs > s {
                out.push((s, bs));
            }
            s = s.max(be);
            if s >= e {
                break;
            }
        }
        if s < e {
            out.push((s, e));
        }
    }
    out
}

/// How much of `want` to place into a gap of length `gap`, or `None` if the gap
/// is too small. Never leaves a rest shorter than `min`: such a rest is either
/// taken along or the piece is shortened so exactly `min` remains. A need
/// smaller than `min` is placed whole.
fn piece_len(
    want: SignedDuration,
    gap: SignedDuration,
    min: SignedDuration,
    max: SignedDuration,
) -> Option<SignedDuration> {
    let need = min.min(want);
    let mut len = max.min(want).min(gap);
    let rest = want - len;
    if rest > SignedDuration::ZERO && rest < min {
        len = want - min;
    }
    (len >= need && len > SignedDuration::ZERO).then_some(len)
}

/// A day's focus pieces, widened by the break that must separate them.
fn padded(own: &[Interval], gap: SignedDuration) -> Vec<Interval> {
    normalize(own.iter().map(|(s, e)| (*s - gap, *e + gap)).collect())
}

fn contained(free: &[Interval], s: Timestamp, e: Timestamp) -> bool {
    free.iter().any(|(fs, fe)| *fs <= s && e <= *fe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> Timestamp {
        // Local Berlin time in winter = UTC+1.
        format!("{s}+01:00").parse().unwrap()
    }

    fn date(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn task(uid: &str, hours: i64, day: Option<&str>, due: Option<&str>) -> Task {
        Task {
            uid: uid.into(),
            account: Account::WORK,
            summary: uid.into(),
            description: String::new(),
            priority: 0,
            duration: SignedDuration::from_hours(hours),
            earliest: None,
            due: due.map(ts),
            day: day.map(date),
            block: None,
            category: String::new(),
            by: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        }
    }

    fn id(series: &str, i: u32) -> String {
        format!("{series}-{i}")
    }

    /// Evenings and nights off (17:00–09:00 busy every day): 09:00–17:00 is free.
    fn nights() -> Vec<Interval> {
        (0..30)
            .map(|d| {
                let day = date("2026-11-01").checked_add(jiff::ToSpan::days(d)).unwrap();
                let s =
                    day.at(17, 0, 0, 0).to_zoned_datetime(TimeZone::get("Europe/Berlin").unwrap()).unwrap().timestamp();
                (s, s + SignedDuration::from_hours(16))
            })
            .collect()
    }

    fn run_with(now: &str, tasks: &[Task], busy: &[Interval], blocks: &[Block], states: &[State]) -> Plan {
        let settings = Settings::default();
        let busy = [busy.to_vec(), nights()].concat();
        schedule(&Input { now: ts(now), settings: &settings, tasks, busy: &busy, blocks, states, me: Some("me") }, &id)
            .unwrap()
    }

    /// Without the nights as busy events.
    fn run_free(now: &str, tasks: &[Task], blocks: &[Block], states: &[State]) -> Plan {
        let settings = Settings::default();
        schedule(&Input { now: ts(now), settings: &settings, tasks, busy: &[], blocks, states, me: Some("me") }, &id)
            .unwrap()
    }

    fn run(now: &str, tasks: &[Task], busy: &[Interval], blocks: &[Block]) -> Plan {
        run_with(now, tasks, busy, blocks, &[])
    }

    fn spans(plan: &Plan) -> Vec<(Timestamp, Timestamp)> {
        plan.blocks.iter().filter(|b| b.is_focus()).map(|b| (b.start, b.end)).collect()
    }

    // 2026-11-02 is a Monday.

    #[test]
    fn only_committed_tasks_get_focus_time() {
        let plan = run("2026-11-02T08:00:00", &[task("a", 2, None, None)], &[], &[]);
        assert!(plan.blocks.is_empty(), "no day, no focus time: the user decides");
    }

    #[test]
    fn a_day_gets_focus_time_for_all_its_tasks_together() {
        let tasks = [task("a", 1, Some("2026-11-03"), None), task("b", 2, Some("2026-11-03"), None)];
        let busy = [(ts("2026-11-03T10:00:00"), ts("2026-11-03T11:00:00"))];
        let plan = run("2026-11-02T08:00:00", &tasks, &busy, &[]);
        assert_eq!(
            spans(&plan),
            vec![
                (ts("2026-11-03T09:00:00"), ts("2026-11-03T10:00:00")),
                (ts("2026-11-03T11:00:00"), ts("2026-11-03T13:00:00")),
            ]
        );
        assert!(plan.blocks.iter().all(|b| b.task_uid.is_none() && b.account == Account::WORK));
        assert!(plan.blocks.iter().all(|b| b.transp == Transp::Free), "no deadline, no pressure");
    }

    #[test]
    fn group_tasks_someone_else_took_on_get_no_focus_time_here() {
        let mut theirs = task("t", 2, Some("2026-11-03"), None);
        theirs.by = Some("partner".into());
        assert!(run("2026-11-02T08:00:00", &[theirs.clone()], &[], &[]).blocks.is_empty());
        theirs.by = Some("me".into());
        assert!(!run("2026-11-02T08:00:00", &[theirs], &[], &[]).blocks.is_empty());
    }

    #[test]
    fn calendars_get_their_own_focus_time() {
        let mut p = task("p", 1, Some("2026-11-03"), None);
        p.account = Account::PRIVATE;
        let plan = run("2026-11-02T08:00:00", &[task("w", 1, Some("2026-11-03"), None), p], &[], &[]);
        let accounts: Vec<_> = plan.blocks.iter().map(|b| b.account).collect();
        assert_eq!(accounts.len(), 2);
        assert!(accounts.contains(&Account::PRIVATE) && accounts.contains(&Account::WORK));
    }

    #[test]
    fn deadline_pressure_turns_focus_busy() {
        let tight =
            run("2026-11-02T08:00:00", &[task("t", 6, Some("2026-11-02"), Some("2026-11-02T17:00:00"))], &[], &[]);
        assert!(tight.blocks.iter().all(|b| b.transp == Transp::Busy));
        let relaxed =
            run("2026-11-02T08:00:00", &[task("t", 2, Some("2026-11-02"), Some("2026-11-06T17:00:00"))], &[], &[]);
        assert!(relaxed.blocks.iter().all(|b| b.transp == Transp::Free));
    }

    #[test]
    fn too_much_for_a_day_is_reported() {
        let plan = run("2026-11-02T08:00:00", &[task("t", 10, Some("2026-11-02"), None)], &[], &[]);
        assert_eq!(plan.at_risk.len(), 1);
        assert_eq!(plan.at_risk[0].day, date("2026-11-02"));
        assert!(plan.at_risk[0].missing >= SignedDuration::from_hours(2));
    }

    #[test]
    fn replanning_is_stable_and_deterministic() {
        let tasks = [task("a", 3, Some("2026-11-03"), None), task("b", 2, Some("2026-11-04"), None)];
        let first = run("2026-11-02T08:00:00", &tasks, &[], &[]);
        let again = run("2026-11-02T08:00:00", &tasks, &[], &first.blocks);
        assert_eq!(first, again);
        let busy = [(ts("2026-11-03T09:00:00"), ts("2026-11-03T10:00:00"))];
        let moved = run("2026-11-02T08:00:00", &tasks, &busy, &first.blocks);
        assert!(first.blocks.iter().any(|b| moved.blocks.contains(b)), "unaffected blocks stay");
        assert!(moved.blocks.iter().all(|b| b.end <= busy[0].0 || b.start >= busy[0].1));
    }

    fn worked(uid: &str, task: &str, s: &str, e: &str) -> Block {
        Block {
            uid: uid.into(),
            task_uid: Some(task.into()),
            account: Account::WORK,
            summary: task.into(),
            start: ts(s),
            end: ts(e),
            transp: Transp::Busy,
            pinned: false,
            status: BlockStatus::Worked,
        }
    }

    fn focus(uid: &str, s: &str, e: &str) -> Block {
        Block {
            uid: uid.into(),
            task_uid: None,
            account: Account::WORK,
            summary: FOCUS_TITLE.into(),
            start: ts(s),
            end: ts(e),
            transp: Transp::Free,
            pinned: false,
            status: BlockStatus::Planned,
        }
    }

    fn future(plan: &Plan, now: &str) -> SignedDuration {
        plan.blocks.iter().filter(|b| b.is_focus() && b.start >= ts(now)).map(|b| b.end.duration_since(b.start)).sum()
    }

    #[test]
    fn worked_time_shrinks_the_focus_time_still_needed() {
        let w = worked("w", "a", "2026-11-02T09:00:00", "2026-11-02T10:00:00");
        let plan = run("2026-11-02T10:00:00", &[task("a", 3, Some("2026-11-02"), None)], &[], std::slice::from_ref(&w));
        assert!(plan.blocks.contains(&w));
        assert_eq!(future(&plan, "2026-11-02T10:00:00"), SignedDuration::from_hours(2));
    }

    #[test]
    fn worked_time_of_a_finished_task_stays() {
        let w = worked("w", "gone", "2026-11-02T09:00:00", "2026-11-02T10:00:00");
        let plan = run("2026-11-02T12:00:00", &[], &[], std::slice::from_ref(&w));
        assert_eq!(plan.blocks, vec![w]);
    }

    #[test]
    fn missed_focus_time_stays_unless_work_covers_it() {
        let missed = focus("m", "2026-11-02T09:00:00", "2026-11-02T10:00:00");
        let covered = focus("c", "2026-11-02T10:30:00", "2026-11-02T11:30:00");
        let w = worked("w", "a", "2026-11-02T10:30:00", "2026-11-02T11:00:00");
        let plan = run("2026-11-02T12:00:00", &[], &[], &[missed.clone(), covered, w]);
        assert!(plan.blocks.contains(&missed));
        assert!(!plan.blocks.iter().any(|b| b.uid == "c"));
    }

    #[test]
    fn a_block_a_task_is_meant_for_stays_put() {
        let b = focus("x", "2026-11-03T15:00:00", "2026-11-03T16:00:00");
        let mut t = task("a", 2, Some("2026-11-03"), None);
        t.block = Some("x".into());
        let plan = run("2026-11-02T08:00:00", &[t], &[], std::slice::from_ref(&b));
        let kept = plan.blocks.iter().find(|p| p.uid == "x").unwrap();
        assert_eq!((kept.start, kept.end, kept.pinned), (b.start, b.end, true));
        assert_eq!(future(&plan, "2026-11-02T08:00:00"), SignedDuration::from_hours(2));
    }

    #[test]
    fn old_single_task_blocks_give_way() {
        let mut old = focus("o", "2026-11-03T09:00:00", "2026-11-03T10:00:00");
        old.task_uid = Some("a".into());
        let plan = run("2026-11-02T08:00:00", &[], &[], &[old]);
        assert!(plan.blocks.is_empty());
    }

    #[test]
    fn states_stop_or_cap_focus_time() {
        let sick = State {
            uid: "s".into(),
            summary: "sick".into(),
            description: String::new(),
            start: ts("2026-11-03T00:00:00"),
            end: Some(ts("2026-11-04T00:00:00")),
            rrule: None,
            rules: vec![Rule::NoFocus],
        };
        let tasks = [task("a", 2, Some("2026-11-03"), None)];
        let plan = run_with("2026-11-02T08:00:00", &tasks, &[], &[], std::slice::from_ref(&sick));
        assert!(plan.blocks.is_empty());
        assert_eq!(plan.at_risk[0].missing, SignedDuration::from_hours(2));
        let tired = State { rules: vec![Rule::FocusMax(SignedDuration::from_hours(1))], ..sick };
        let plan = run_with("2026-11-02T08:00:00", &tasks, &[], &[], &[tired]);
        assert_eq!(future(&plan, "2026-11-02T08:00:00"), SignedDuration::from_hours(1));
    }

    fn hours(rules: &[&str]) -> State {
        State {
            uid: crate::model::FOCUS_HOURS_UID.into(),
            summary: "Working hours".into(),
            description: String::new(),
            start: ts("2026-10-01T00:00:00"),
            end: None,
            rrule: None,
            rules: rules.iter().map(|r| Rule::decode(r).unwrap()).collect(),
        }
    }

    #[test]
    fn working_hours_bound_focus_time() {
        // Monday, 2 November 2026.
        let tasks = [task("a", 4, Some("2026-11-02"), None)];
        let now = "2026-11-02T06:00:00";
        let without = run_with(now, &tasks, &[], &[], &[]);
        assert_eq!(without.blocks[0].start, ts("2026-11-02T09:00:00"), "by default right after the night");

        let st = [hours(&["focushours=MO,TU,WE,TH,FR/10:00-13:00"])];
        let plan = run_with(now, &tasks, &[], &[], &st);
        assert!(!plan.blocks.is_empty());
        for b in &plan.blocks {
            assert!(b.start >= ts("2026-11-02T10:00:00") && b.end <= ts("2026-11-02T13:00:00"), "{b:?}");
        }
        let planned: SignedDuration = plan.blocks.iter().map(|b| b.end.duration_since(b.start)).sum();
        assert_eq!(plan.at_risk.len(), 1, "what does not fit into the hours is reported");
        assert_eq!(plan.at_risk[0].missing + planned, SignedDuration::from_hours(4));
    }

    #[test]
    fn setting_hours_moves_blocks_that_lie_outside_but_not_pinned_ones() {
        let tasks = [task("a", 1, Some("2026-11-02"), None)];
        let now = "2026-11-02T06:00:00";
        let before = run_with(now, &tasks, &[], &[], &[]).blocks;
        let st = [hours(&["focushours=MO/14:00-18:00"])];
        assert_eq!(run_with(now, &tasks, &[], &before, &st).blocks[0].start, ts("2026-11-02T14:00:00"));
        let mut pinned = before.clone();
        pinned[0].pinned = true;
        pinned[0].start = ts("2026-11-02T20:00:00");
        pinned[0].end = ts("2026-11-02T21:00:00");
        assert_eq!(run_with(now, &tasks, &[], &pinned, &st).blocks, pinned, "moved there by the user");
    }

    #[test]
    fn hours_of_one_state_add_up_and_days_without_any_stay_free() {
        let tz = Settings::default().tz().unwrap();
        let split = [hours(&["focushours=MO/08:00-12:00", "focushours=MO,SA/14:00-24:00"])];
        assert_eq!(
            closed_hours(&split, date("2026-11-02"), &tz),
            [
                (ts("2026-11-02T00:00:00"), ts("2026-11-02T08:00:00")),
                (ts("2026-11-02T12:00:00"), ts("2026-11-02T14:00:00"))
            ]
        );
        assert_eq!(
            closed_hours(&split, date("2026-11-03"), &tz),
            [(ts("2026-11-03T00:00:00"), ts("2026-11-04T00:00:00"))]
        );
        assert_eq!(closed_hours(&[], date("2026-11-02"), &tz), []);
        // The clocks go forward on 28 March 2027: nine o'clock is then an hour earlier in UTC.
        let sunday = [hours(&["focushours=SU/09:00-10:00"])];
        assert_eq!(closed_hours(&sunday, date("2027-03-28"), &tz)[0].1, "2027-03-28T07:00:00Z".parse().unwrap());
    }

    /// 2 November 2026 is a Monday.
    const NIGHTS: &str = "focushours=MO,TU,WE,TH,FR/22:00-06:00";

    #[test]
    fn hours_over_midnight_count_to_the_day_they_began() {
        let st = [hours(&[NIGHTS])];
        // Six hours do not fit before midnight: the rest follows in the same night.
        let tasks = [task("a", 6, Some("2026-11-02"), None), task("b", 1, Some("2026-11-03"), None)];
        let now = "2026-11-02T12:00:00";
        let plan = run_free(now, &tasks, &[], &st);
        assert_eq!(plan.at_risk, []);
        let (monday, tuesday): (Vec<&Block>, Vec<&Block>) =
            plan.blocks.iter().partition(|b| b.start < ts("2026-11-03T06:00:00"));
        assert_eq!(monday[0].start, ts("2026-11-02T22:00:00"));
        assert!(monday.iter().all(|b| b.end <= ts("2026-11-03T06:00:00")));
        let total: SignedDuration = monday.iter().map(|b| b.end.duration_since(b.start)).sum();
        assert_eq!(total, SignedDuration::from_hours(6));
        assert_eq!(tuesday.len(), 1);
        assert_eq!(tuesday[0].start, ts("2026-11-03T22:00:00"), "Tuesday begins in the evening");
        assert_eq!(run_free(now, &tasks, &plan.blocks, &st), plan, "stable");

        // At two in the night Monday is not over, and what is left of it stays put.
        let night = run_free("2026-11-03T02:00:00", &tasks, &plan.blocks, &st);
        for b in monday.iter().filter(|b| b.start >= ts("2026-11-03T02:00:00")) {
            assert!(night.blocks.contains(b), "{b:?} in {:?}", night.blocks);
        }
        assert!(night.blocks.contains(tuesday[0]));
        let tz = Settings::default().tz().unwrap();
        assert_eq!(notices(&tasks, &st, None, &tz, ts("2026-11-03T02:00:00")), []);
        assert_eq!(notices(&tasks, &st, None, &tz, ts("2026-11-03T06:00:00"))[0].kind, NoticeKind::Overdue);
    }

    #[test]
    fn nights_open_the_morning_after_and_only_that() {
        let tz = Settings::default().tz().unwrap();
        let st = [hours(&[NIGHTS])];
        let day = |d: &str| closed_hours(&st, date(d), &tz);
        // Monday morning belongs to Sunday, which has no hours; Saturday morning to Friday.
        assert_eq!(day("2026-11-02"), [(ts("2026-11-02T00:00:00"), ts("2026-11-02T22:00:00"))]);
        assert_eq!(day("2026-11-03"), [(ts("2026-11-03T06:00:00"), ts("2026-11-03T22:00:00"))]);
        assert_eq!(day("2026-11-07"), [(ts("2026-11-07T06:00:00"), ts("2026-11-08T00:00:00"))]);
        assert_eq!(work_day(&st, ts("2026-11-07T05:59:00"), &tz), date("2026-11-06"));
        assert_eq!(work_day(&st, ts("2026-11-07T06:00:00"), &tz), date("2026-11-07"));
        assert_eq!(work_day(&[], ts("2026-11-07T02:00:00"), &tz), date("2026-11-07"));
        // Hours of the next day that overlap: every moment counts to one day only.
        let both = [hours(&["focushours=MO/22:00-06:00", "focushours=TU/05:00-10:00"])];
        assert_eq!(work_time(&both, date("2026-11-03"), &tz), [(ts("2026-11-03T06:00:00"), ts("2026-11-03T10:00:00"))]);
        // The night the clocks go forward is an hour shorter, but still ends at six.
        let sat = [hours(&["focushours=SA/22:00-06:00"])];
        let night = work_time(&sat, date("2027-03-27"), &tz);
        assert_eq!(night[0].1, "2027-03-28T04:00:00Z".parse().unwrap());
        assert_eq!(night[0].1.duration_since(night[0].0), SignedDuration::from_hours(7));
    }

    #[test]
    fn a_state_without_focus_time_also_holds_after_midnight() {
        let mut sick = hours(&["nofocus"]);
        (sick.uid, sick.start) = ("sick".into(), ts("2026-11-03T00:00:00"));
        let tasks = [task("a", 6, Some("2026-11-02"), None)];
        let plan = run_free("2026-11-02T12:00:00", &tasks, &[], &[hours(&[NIGHTS]), sick]);
        assert!(!plan.blocks.is_empty());
        assert!(plan.blocks.iter().all(|b| b.end <= ts("2026-11-03T00:00:00")), "{:?}", plan.blocks);
        assert_eq!(plan.at_risk.len(), 1);
    }

    #[test]
    fn repeating_states_hold_on_each_occurrence() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        // Kids at home every Tuesday afternoon, from 3 Nov 2026 on.
        let kids = State {
            uid: "k".into(),
            summary: "kids".into(),
            description: String::new(),
            start: ts("2026-11-03T13:00:00"),
            end: Some(ts("2026-11-03T18:00:00")),
            rrule: Some("FREQ=WEEKLY".into()),
            rules: vec![Rule::NoFocus],
        };
        assert!(kids.covers(ts("2026-11-10T14:00:00"), &tz));
        assert!(!kids.covers(ts("2026-11-10T19:00:00"), &tz));
        assert!(!kids.covers(ts("2026-11-11T14:00:00"), &tz));
        assert!(!kids.covers(ts("2026-10-27T14:00:00"), &tz), "not before it begins");
        assert!(kids.overlaps(ts("2026-11-17T00:00:00"), ts("2026-11-18T00:00:00"), &tz));
        let item = Item::State(kids);
        assert_eq!(Item::from_ics(&item.to_ics(&tz), "states/k.ics", &tz).unwrap(), item);
    }

    #[test]
    fn states_pause_or_change_routines() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let mut gym = task("gym", 1, None, Some("2026-11-02T21:00:00"));
        gym.earliest = Some(ts("2026-11-02T07:00:00"));
        gym.rrule = Some("FREQ=DAILY".into());
        let sick = State {
            uid: "s".into(),
            summary: "sick".into(),
            description: String::new(),
            start: ts("2026-11-03T00:00:00"),
            end: Some(ts("2026-11-05T00:00:00")),
            rrule: None,
            rules: vec![Rule::Pause("gym".into())],
        };
        let now = ts("2026-11-02T06:00:00");
        let occ = plannable_tasks(
            std::slice::from_ref(&gym),
            &[],
            std::slice::from_ref(&sick),
            &tz,
            now,
            now + SignedDuration::from_hours(24 * 5),
        );
        let days: Vec<_> = occ.iter().map(|o| o.day.unwrap().to_string()).collect();
        assert_eq!(days, ["2026-11-02", "2026-11-05", "2026-11-06"]);
        let light = State { rules: vec![Rule::Effort("gym".into(), SignedDuration::from_mins(20))], ..sick };
        let occ = plannable_tasks(&[gym], &[], &[light], &tz, now, now + SignedDuration::from_hours(48));
        assert_eq!(occ[1].duration, SignedDuration::from_mins(20));
    }

    #[test]
    fn notices_for_the_task_list() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let tasks = [
            task("noday", 1, None, Some("2026-11-05T12:00:00")),
            task("late", 1, Some("2026-11-06"), Some("2026-11-05T12:00:00")),
            task("over", 1, Some("2026-11-01"), None),
            task("fine", 1, Some("2026-11-03"), Some("2026-11-05T12:00:00")),
        ];
        let n = notices(&tasks, &[], None, &tz, ts("2026-11-02T08:00:00"));
        let kinds: Vec<_> = n.iter().map(|n| (n.task_uid.as_str(), n.kind)).collect();
        assert_eq!(
            kinds,
            [("noday", NoticeKind::NoDay), ("late", NoticeKind::DayAfterDue), ("over", NoticeKind::Overdue)]
        );
    }

    #[test]
    fn free_windows() {
        let busy = [
            (ts("2026-11-02T09:00:00"), ts("2026-11-02T10:00:00")),
            (ts("2026-11-02T10:10:00"), ts("2026-11-02T12:00:00")),
        ];
        let min = SignedDuration::from_mins(15);
        assert_eq!(free_window(&busy, false, ts("2026-11-02T09:30:00"), min), None, "busy");
        assert_eq!(free_window(&busy, false, ts("2026-11-02T10:00:00"), min), None, "too short");
        assert_eq!(
            free_window(&busy, false, ts("2026-11-02T12:05:00"), min),
            Some((ts("2026-11-02T12:00:00"), None)),
            "nothing ahead: no end, instead of a moment in the year 9999"
        );
        assert_eq!(
            free_window(&busy, false, ts("2026-11-02T08:00:00"), min).unwrap().1,
            Some(ts("2026-11-02T09:00:00"))
        );
        assert_eq!(free_window(&busy, true, ts("2026-11-02T12:05:00"), min), None, "something runs");
    }

    #[test]
    fn blockers_merge_and_exclude_own_natives() {
        let natives = [
            (Account::PRIVATE, (ts("2026-11-02T09:00:00"), ts("2026-11-02T10:00:00"))),
            (Account::WORK, (ts("2026-11-02T12:00:00"), ts("2026-11-02T13:00:00"))),
        ];
        let local = [(ts("2026-11-02T10:00:00"), ts("2026-11-02T10:30:00"))];
        let b = blockers(Account::WORK, &natives, &local, SignedDuration::ZERO);
        assert_eq!(b, vec![(ts("2026-11-02T09:00:00"), ts("2026-11-02T10:30:00"))]);
        assert_eq!(blockers(Account::PRIVATE, &natives, &local, SignedDuration::ZERO).len(), 2);
    }

    #[test]
    fn interval_ops() {
        let a = [(ts("2026-11-02T09:00:00"), ts("2026-11-02T17:00:00"))];
        let b = [
            (ts("2026-11-02T10:00:00"), ts("2026-11-02T11:00:00")),
            (ts("2026-11-02T16:00:00"), ts("2026-11-02T18:00:00")),
        ];
        assert_eq!(
            subtract(&a, &b),
            vec![
                (ts("2026-11-02T09:00:00"), ts("2026-11-02T10:00:00")),
                (ts("2026-11-02T11:00:00"), ts("2026-11-02T16:00:00"))
            ]
        );
    }
}
