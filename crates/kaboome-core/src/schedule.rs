//! Deterministic task scheduler and blocker computation.
//! See ARCHITECTURE.md › Scheduler and › Mapping to Google.

use std::collections::{HashMap, HashSet};

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::model::{Account, Block, BlockStatus, Item, Origin, Task, Transp, split_occurrence};

pub type Interval = (Timestamp, Timestamp);

const GRANULARITY: SignedDuration = SignedDuration::from_mins(15);
const BREAK_BETWEEN_CHUNKS: SignedDuration = SignedDuration::from_mins(15);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub timezone: String,
    pub horizon_days: u16,
    /// A task's blocks become busy once its slack (free capacity before the due
    /// date minus remaining work) drops below `pressure_factor × remaining`.
    pub pressure_factor: f64,
    /// Busy intervals closer than this are merged into one blocker.
    pub blocker_merge_gap_mins: u16,
    /// Base of the https links in "Blocked" entries (`<base>/open/#<ref>`), e.g.
    /// the GitHub Pages site. Must be the same on all devices.
    #[serde(default = "default_link_base")]
    pub link_base: String,
}

/// The project's GitHub Pages site (built from `site-src/` in the repository).
pub const DEFAULT_LINK_BASE: &str = "https://kaboome-org.github.io/kaboome";

fn default_link_base() -> String {
    DEFAULT_LINK_BASE.into()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            timezone: "Europe/Berlin".into(),
            horizon_days: 21,
            pressure_factor: 1.0,
            blocker_merge_gap_mins: 0,
            link_base: default_link_base(),
        }
    }
}

impl Settings {
    pub fn tz(&self) -> Result<TimeZone, String> {
        TimeZone::get(&self.timezone).map_err(|e| t!("vault.timezone", tz = format!("{:?}", self.timezone), error = e))
    }
}

pub struct Input<'a> {
    pub now: Timestamp,
    pub settings: &'a Settings,
    pub tasks: &'a [Task],
    /// Everything that occupies time, except Kaboome's own blocks and blockers.
    pub busy: &'a [Interval],
    pub blocks: &'a [Block],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub blocks: Vec<Block>,
    pub at_risk: Vec<Risk>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Risk {
    pub task_uid: String,
    /// Work that could not be placed before the due date (or within the horizon).
    pub missing: SignedDuration,
}

/// Plans all open tasks. The result depends only on the input, so devices that
/// see the same state produce the same plan; `block_id` must be deterministic too.
pub fn schedule(input: &Input, block_id: &dyn Fn(&str, u32) -> String) -> Result<Plan, String> {
    let now = ceil_to(input.now, GRANULARITY);
    let horizon_end = now + SignedDuration::from_hours(24 * input.settings.horizon_days as i64);
    // Every minute counts as available unless something busy occupies it.
    // Sleep, meals or office hours are expressed as (recurring) busy events.
    let whole = vec![(now, horizon_end)];

    let tasks: HashMap<&str, &Task> = input.tasks.iter().map(|t| (t.uid.as_str(), t)).collect();
    let mut occupied = normalize(input.busy.to_vec());
    let mut out: Vec<Block> = Vec::new();
    let mut consumed: HashMap<&str, SignedDuration> = HashMap::new();
    let mut movable: HashMap<&str, Vec<&Block>> = HashMap::new();
    let mut used_ids: HashSet<String> = HashSet::new();

    // What really happened (worked and running blocks) stays and counts as done
    // work. A planned block that has begun stays where it is: the part still ahead
    // counts as planned, the part behind is not work done. Once over, it is
    // "missed" and kept for the record only, unless real work on the same task
    // overlaps it: then the real block tells what happened. Future blocks of
    // deleted or finished tasks disappear; pinned ones stay and count as planned.
    let actual: Vec<(&str, Interval)> =
        input.blocks.iter().filter(|b| b.is_actual()).map(|b| (b.task_uid.as_str(), b.span(input.now))).collect();
    let overlaps_work = |b: &Block| actual.iter().any(|(t, (s, e))| *t == b.task_uid && *s < b.end && b.start < *e);
    for b in input.blocks {
        let Some(task) = tasks.get(b.task_uid.as_str()) else { continue };
        let (start, end) = b.span(input.now);
        let counted = if b.is_actual() {
            Some(end.duration_since(start))
        } else if b.start < input.now {
            if overlaps_work(b) {
                continue;
            }
            Some(b.end.duration_since(input.now).max(SignedDuration::ZERO))
        } else if b.pinned {
            Some(b.end.duration_since(b.start))
        } else {
            None
        };
        match counted {
            Some(d) => {
                *consumed.entry(&task.uid).or_default() += d;
                occupied = normalize([occupied, vec![(start, end)]].concat());
                used_ids.insert(b.uid.clone());
                out.push(b.clone());
            }
            None if !task.done => movable.entry(&task.uid).or_default().push(b),
            None => {}
        }
    }

    let mut order: Vec<&Task> = input.tasks.iter().filter(|t| !t.done).collect();
    order.sort_by(|a, b| {
        (a.effective_priority(), a.due.unwrap_or(Timestamp::MAX), &a.uid).cmp(&(
            b.effective_priority(),
            b.due.unwrap_or(Timestamp::MAX),
            &b.uid,
        ))
    });

    let mut at_risk = Vec::new();
    for task in order {
        let mut remaining = task.duration - consumed.get(task.uid.as_str()).copied().unwrap_or_default();
        if remaining <= SignedDuration::ZERO {
            continue;
        }
        let lo = task.earliest.map_or(now, |e| e.max(now));
        let deadline = task.due.map_or(horizon_end, |d| d.min(horizon_end));
        let mut free = subtract(&clip(&whole, lo, horizon_end), &occupied);

        let min_piece = task.min_chunk.min(remaining);
        let capacity: SignedDuration =
            clip(&free, lo, deadline).iter().map(|(s, e)| e.duration_since(*s)).filter(|d| *d >= min_piece).sum();
        let slack = capacity - remaining;
        let pressured =
            task.due.is_some() && slack.as_secs_f64() < input.settings.pressure_factor * remaining.as_secs_f64();
        let transp = if pressured { Transp::Busy } else { Transp::Free };

        let mut placed: Vec<Block> = Vec::new();
        let mut place = |start: Timestamp,
                         end: Timestamp,
                         uid: String,
                         free: &mut Vec<Interval>,
                         remaining: &mut SignedDuration| {
            *free = subtract(free, &[(start, end)]);
            *remaining -= end.duration_since(start);
            placed.push(Block {
                uid,
                task_uid: task.uid.clone(),
                account: task.account,
                summary: task.summary.clone(),
                start,
                end,
                transp,
                pinned: false,
                status: BlockStatus::Planned,
            });
        };

        // Stability: keep existing blocks that still fit, so plans change as little as possible.
        let mut own: Vec<Interval> = Vec::new();
        let mut existing = movable.remove(task.uid.as_str()).unwrap_or_default();
        existing.sort_by_key(|b| (b.start, b.uid.clone()));
        for b in existing {
            if remaining <= SignedDuration::ZERO {
                break;
            }
            // Same size rules as new pieces; a block may be shortened, never extended.
            let Some(len) = piece_len(task, remaining, b.end.duration_since(b.start)) else { continue };
            let end = b.start + len;
            if contained(&subtract(&free, &padded(&own)), b.start, end) {
                used_ids.insert(b.uid.clone());
                own.push((b.start, end));
                place(b.start, end, b.uid.clone(), &mut free, &mut remaining);
            }
        }

        // Fill the rest greedily, earliest first. Pieces of the same task keep a short
        // break between them, so they never merge into one block longer than max_chunk.
        let mut next_idx = 0u32;
        while remaining > SignedDuration::ZERO {
            let avail = subtract(&free, &padded(&own));
            let Some((start, len)) =
                avail.iter().find_map(|(s, e)| Some((*s, piece_len(task, remaining, e.duration_since(*s))?)))
            else {
                break;
            };
            let uid = loop {
                let id = block_id(&task.uid, next_idx);
                next_idx += 1;
                if used_ids.insert(id.clone()) {
                    break id;
                }
            };
            own.push((start, start + len));
            place(start, start + len, uid, &mut free, &mut remaining);
        }

        let late: SignedDuration = placed
            .iter()
            .filter_map(|b| task.due.filter(|d| b.end > *d).map(|d| b.end.duration_since(b.start.max(d))))
            .sum();
        let missing = remaining.max(SignedDuration::ZERO) + late;
        if missing > SignedDuration::ZERO {
            at_risk.push(Risk { task_uid: task.uid.clone(), missing });
        }
        for b in &placed {
            occupied = normalize([occupied, vec![(b.start, b.end)]].concat());
        }
        out.extend(placed);
    }

    out.sort_by(|a, b| (a.start, &a.uid).cmp(&(b.start, &b.uid)));
    Ok(Plan { blocks: out, at_risk })
}

/// The tasks to plan: plain tasks as they are, recurring ones as their
/// occurrences. An occurrence is planned while its window is not over; once it
/// is, it lapses (planned as done, nothing is made up later). Occurrences that
/// blocks refer to stay, so worked time and the record of missed blocks remain.
pub fn plannable_tasks(tasks: &[Task], blocks: &[Block], tz: &TimeZone, now: Timestamp, to: Timestamp) -> Vec<Task> {
    let mut out = Vec::new();
    for t in tasks {
        if !t.is_recurring() {
            out.push(t.clone());
            continue;
        }
        let mut starts: std::collections::BTreeSet<Timestamp> = std::collections::BTreeSet::new();
        if !t.done {
            // Windows still open, and only those the horizon covers completely: one
            // cut off at the horizon would look as if it could not be done in time.
            starts.extend(
                t.windows(tz, now, to).into_iter().filter(|(s, e)| *e > now && (*e <= to || *s <= now)).map(|(s, _)| s),
            );
        }
        // Past occurrences stay known through their blocks (worked, missed);
        // current and future ones come from the windows above.
        let len = match (t.earliest, t.due) {
            (Some(s), Some(d)) => d.duration_since(s),
            _ => SignedDuration::ZERO,
        };
        for b in blocks {
            if let Some((series, start)) = split_occurrence(&b.task_uid)
                && series == t.uid
                && start + len <= now
            {
                starts.insert(start);
            }
        }
        for start in starts {
            let mut o = t.occurrence(start);
            if o.due.is_some_and(|d| d <= now) {
                o.done = true;
            }
            out.push(o);
        }
    }
    out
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

fn clip(v: &[Interval], lo: Timestamp, hi: Timestamp) -> Vec<Interval> {
    v.iter().map(|&(s, e)| (s.max(lo), e.min(hi))).filter(|(s, e)| s < e).collect()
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

/// How much of `remaining` to place into a gap of length `gap`, or `None` if the
/// gap is too small. Never leaves a rest shorter than `min_chunk`: such a rest is
/// either taken along or the piece is shortened so exactly `min_chunk` remains.
fn piece_len(task: &Task, remaining: SignedDuration, gap: SignedDuration) -> Option<SignedDuration> {
    let need = task.min_chunk.min(remaining);
    let mut len = task.max_chunk.min(remaining).min(gap);
    let rest = remaining - len;
    if rest > SignedDuration::ZERO && rest < task.min_chunk {
        len = remaining - task.min_chunk;
    }
    (len >= need).then_some(len)
}

/// A task's own pieces, widened by the break that must separate them.
fn padded(own: &[Interval]) -> Vec<Interval> {
    normalize(own.iter().map(|(s, e)| (*s - BREAK_BETWEEN_CHUNKS, *e + BREAK_BETWEEN_CHUNKS)).collect())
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

    fn task(uid: &str, prio: u8, hours: i64, due: Option<&str>) -> Task {
        Task {
            uid: uid.into(),
            account: Account::WORK,
            summary: uid.into(),
            description: String::new(),
            priority: prio,
            duration: SignedDuration::from_hours(hours),
            min_chunk: SignedDuration::from_mins(30),
            max_chunk: SignedDuration::from_hours(2),
            earliest: None,
            due: due.map(ts),
            done: false,
            encrypt: true,
            rrule: None,
            done_at: vec![],
            ticks: vec![],
        }
    }

    fn id(task: &str, i: u32) -> String {
        format!("{task}-{i}")
    }

    /// The tests plan around "evenings and nights off" (17:00–09:00 busy every day),
    /// which leaves the classic 09:00–17:00 day free.
    fn nights() -> Vec<Interval> {
        (0..30)
            .map(|d| {
                let day = jiff::civil::date(2026, 11, 1).checked_add(jiff::ToSpan::days(d)).unwrap();
                let s =
                    day.at(17, 0, 0, 0).to_zoned_datetime(TimeZone::get("Europe/Berlin").unwrap()).unwrap().timestamp();
                (s, s + SignedDuration::from_hours(16))
            })
            .collect()
    }

    fn run(now: &str, tasks: &[Task], busy: &[Interval], blocks: &[Block]) -> Plan {
        let settings = Settings::default();
        let busy = [busy.to_vec(), nights()].concat();
        schedule(&Input { now: ts(now), settings: &settings, tasks, busy: &busy, blocks }, &id).unwrap()
    }

    #[test]
    fn without_busy_events_any_time_is_used() {
        let settings = Settings::default();
        let tasks = [task("a", 1, 2, None)];
        let plan = schedule(
            &Input { now: ts("2026-11-02T23:00:00"), settings: &settings, tasks: &tasks, busy: &[], blocks: &[] },
            &id,
        )
        .unwrap();
        assert_eq!(plan.blocks[0].start, ts("2026-11-02T23:00:00"), "no fixed working hours anymore");
    }

    #[test]
    fn recurring_sleep_blocks_every_night() {
        use crate::model::{Event, Item};
        let sleep = Item::Event(Event {
            uid: "sleep".into(),
            account: Account::PRIVATE,
            origin: Origin::Local,
            summary: "Sleep".into(),
            location: String::new(),
            description: String::new(),
            start: ts("2026-11-01T23:00:00"),
            end: ts("2026-11-02T07:00:00"),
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
        });
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let busy =
            BusySources::collect([&sleep], &tz, ts("2026-11-02T22:00:00"), ts("2026-11-05T00:00:00")).for_scheduler();
        assert_eq!(busy.len(), 3, "every night in the range");
        let settings = Settings::default();
        let tasks = [task("a", 1, 2, None)];
        let plan = schedule(
            &Input { now: ts("2026-11-02T22:00:00"), settings: &settings, tasks: &tasks, busy: &busy, blocks: &[] },
            &id,
        )
        .unwrap();
        let spans: Vec<_> = plan.blocks.iter().map(|b| (b.start, b.end)).collect();
        assert_eq!(
            spans,
            vec![
                (ts("2026-11-02T22:00:00"), ts("2026-11-02T23:00:00")),
                (ts("2026-11-03T07:00:00"), ts("2026-11-03T08:00:00"))
            ]
        );
    }

    // 2026-11-02 is a Monday.

    #[test]
    fn fills_work_hours_in_chunks_around_meetings() {
        let busy = [(ts("2026-11-02T10:00:00"), ts("2026-11-02T11:00:00"))];
        let plan = run("2026-11-02T08:00:00", &[task("a", 1, 3, None)], &busy, &[]);
        let spans: Vec<_> = plan.blocks.iter().map(|b| (b.start, b.end)).collect();
        assert_eq!(
            spans,
            vec![
                (ts("2026-11-02T09:00:00"), ts("2026-11-02T10:00:00")),
                (ts("2026-11-02T11:00:00"), ts("2026-11-02T13:00:00")),
            ]
        );
        assert!(plan.blocks.iter().all(|b| b.transp == Transp::Free), "no deadline, no pressure");
    }

    #[test]
    fn higher_priority_goes_first() {
        let plan = run("2026-11-02T08:00:00", &[task("low", 4, 2, None), task("high", 1, 2, None)], &[], &[]);
        assert_eq!(plan.blocks[0].task_uid, "high");
        assert_eq!(plan.blocks[0].start, ts("2026-11-02T09:00:00"));
        assert_eq!(plan.blocks[1].task_uid, "low");
    }

    #[test]
    fn deadline_pressure_turns_blocks_busy() {
        // 8h of work hours before the deadline, 6h of work: slack 2h < 1 × 6h.
        let tight = run("2026-11-02T08:00:00", &[task("t", 1, 6, Some("2026-11-02T17:00:00"))], &[], &[]);
        assert!(tight.blocks.iter().all(|b| b.transp == Transp::Busy));
        let relaxed = run("2026-11-02T08:00:00", &[task("t", 1, 2, Some("2026-11-06T17:00:00"))], &[], &[]);
        assert!(relaxed.blocks.iter().all(|b| b.transp == Transp::Free));
    }

    #[test]
    fn unplaceable_work_is_reported() {
        let plan = run("2026-11-02T08:00:00", &[task("t", 1, 10, Some("2026-11-02T17:00:00"))], &[], &[]);
        assert_eq!(plan.at_risk.len(), 1);
        assert!(plan.at_risk[0].missing >= SignedDuration::from_hours(2));
    }

    #[test]
    fn replanning_is_stable_and_deterministic() {
        let tasks = [task("a", 2, 3, None), task("b", 3, 2, None)];
        let first = run("2026-11-02T08:00:00", &tasks, &[], &[]);
        let again = run("2026-11-02T08:00:00", &tasks, &[], &first.blocks);
        assert_eq!(first, again);

        // A new meeting only displaces what it collides with.
        let busy = [(ts("2026-11-02T09:00:00"), ts("2026-11-02T10:00:00"))];
        let moved = run("2026-11-02T08:00:00", &tasks, &busy, &first.blocks);
        let kept: Vec<_> = first.blocks.iter().filter(|b| moved.blocks.contains(b)).collect();
        assert!(!kept.is_empty(), "unaffected blocks should stay");
        assert!(moved.blocks.iter().all(|b| b.end <= busy[0].0 || b.start >= busy[0].1));
    }

    #[test]
    fn new_pieces_never_touch_kept_pieces_of_the_same_task() {
        let tasks = [task("a", 2, 4, None)];
        let first = run("2026-11-02T08:00:00", &tasks, &[], &[]);
        // Grow the task: the extra hour must not be glued onto an existing block.
        let grown = [task("a", 2, 5, None)];
        let plan = run("2026-11-02T08:00:00", &grown, &[], &first.blocks);
        let mut spans: Vec<_> = plan.blocks.iter().map(|b| (b.start, b.end)).collect();
        spans.sort();
        for w in spans.windows(2) {
            assert!(w[1].0 >= w[0].1 + BREAK_BETWEEN_CHUNKS, "{w:?}");
        }
    }

    #[test]
    fn no_slivers_below_min_chunk() {
        // 2h10 with max 2h would naively leave a 10-minute piece.
        let mut t = task("a", 1, 0, None);
        t.duration = SignedDuration::from_mins(130);
        let plan = run("2026-11-02T08:00:00", &[t], &[], &[]);
        assert!(plan.blocks.iter().all(|b| b.end.duration_since(b.start) >= SignedDuration::from_mins(30)), "{plan:?}");
        let total: SignedDuration = plan.blocks.iter().map(|b| b.end.duration_since(b.start)).sum();
        assert_eq!(total, SignedDuration::from_mins(130));
    }

    #[test]
    fn glued_existing_blocks_are_separated() {
        let mk = |uid: &str, s: &str, e: &str| Block {
            uid: uid.into(),
            task_uid: "a".into(),
            account: Account::WORK,
            summary: "a".into(),
            start: ts(s),
            end: ts(e),
            transp: Transp::Free,
            pinned: false,
            status: BlockStatus::Planned,
        };
        let glued = [
            mk("x", "2026-11-02T13:00:00", "2026-11-02T15:00:00"),
            mk("y", "2026-11-02T15:00:00", "2026-11-02T16:00:00"),
        ];
        let plan = run("2026-11-02T08:00:00", &[task("a", 1, 3, None)], &[], &glued);
        assert!(plan.blocks.iter().any(|b| b.uid == "x"), "the first block stays");
        assert!(!plan.blocks.iter().any(|b| b.uid == "y"), "the glued-on block is moved");
    }

    fn block(uid: &str, task: &str, s: &str, e: &str, status: BlockStatus) -> Block {
        Block {
            uid: uid.into(),
            task_uid: task.into(),
            account: Account::WORK,
            summary: task.into(),
            start: ts(s),
            end: ts(e),
            transp: Transp::Free,
            pinned: false,
            status,
        }
    }

    fn future_hours(plan: &Plan, now: &str) -> SignedDuration {
        plan.blocks
            .iter()
            .filter(|b| b.status == BlockStatus::Planned && b.start >= ts(now))
            .map(|b| b.end.duration_since(b.start))
            .sum()
    }

    #[test]
    fn only_real_work_counts_as_progress() {
        let t = task("a", 1, 3, None);
        let worked = block("w", "a", "2026-11-02T09:00:00", "2026-11-02T10:00:00", BlockStatus::Worked);
        let missed = block("m", "a", "2026-11-02T10:30:00", "2026-11-02T11:30:00", BlockStatus::Planned);
        let plan = run("2026-11-02T12:00:00", &[t], &[], &[worked.clone(), missed.clone()]);
        assert!(plan.blocks.contains(&worked), "actual time stays");
        assert!(plan.blocks.contains(&missed), "a missed block stays for the record");
        assert!(missed.is_missed(ts("2026-11-02T12:00:00")));
        assert_eq!(
            future_hours(&plan, "2026-11-02T12:00:00"),
            SignedDuration::from_hours(2),
            "only the actual hour counts"
        );
    }

    #[test]
    fn a_running_block_counts_up_to_now_and_holds_its_time() {
        let t = task("a", 1, 3, None);
        let running = block("r", "a", "2026-11-02T09:00:00", "2026-11-02T09:00:00", BlockStatus::Running);
        let plan = run("2026-11-02T10:00:00", &[t], &[], std::slice::from_ref(&running));
        assert!(plan.blocks.contains(&running), "unchanged, the end too");
        assert_eq!(future_hours(&plan, "2026-11-02T10:00:00"), SignedDuration::from_hours(2));
        assert!(plan.blocks.iter().filter(|b| b.uid != "r").all(|b| b.start >= ts("2026-11-02T10:00:00")));
    }

    #[test]
    fn planned_blocks_covered_by_real_work_give_way() {
        let t = task("a", 1, 3, None);
        let planned = block("p", "a", "2026-11-02T09:00:00", "2026-11-02T11:00:00", BlockStatus::Planned);
        let worked = block("w", "a", "2026-11-02T09:30:00", "2026-11-02T10:30:00", BlockStatus::Worked);
        let plan = run("2026-11-02T12:00:00", &[t], &[], &[planned, worked.clone()]);
        assert!(!plan.blocks.iter().any(|b| b.uid == "p"), "the plan is replaced by reality");
        assert!(plan.blocks.contains(&worked));
    }

    #[test]
    fn a_block_under_way_stays_and_counts_its_rest() {
        let t = task("a", 1, 3, None);
        let current = block("c", "a", "2026-11-02T09:00:00", "2026-11-02T11:00:00", BlockStatus::Planned);
        let plan = run("2026-11-02T10:00:00", &[t], &[], std::slice::from_ref(&current));
        assert!(plan.blocks.contains(&current));
        // 3h − 1h still ahead in the current block = 2h more.
        assert_eq!(future_hours(&plan, "2026-11-02T10:00:00"), SignedDuration::from_hours(2));
    }

    #[test]
    fn finished_tasks_keep_their_history_but_lose_the_future() {
        let mut t = task("a", 1, 3, None);
        t.done = true;
        let blocks = [
            block("w", "a", "2026-11-02T09:00:00", "2026-11-02T10:00:00", BlockStatus::Worked),
            block("m", "a", "2026-11-02T10:30:00", "2026-11-02T11:00:00", BlockStatus::Planned),
            block("f", "a", "2026-11-02T14:00:00", "2026-11-02T15:00:00", BlockStatus::Planned),
        ];
        let plan = run("2026-11-02T12:00:00", &[t], &[], &blocks);
        let uids: Vec<_> = plan.blocks.iter().map(|b| b.uid.as_str()).collect();
        assert_eq!(uids, ["w", "m"]);
    }

    #[test]
    fn overtime_needs_no_more_blocks() {
        let t = task("a", 1, 1, None);
        let worked = block("w", "a", "2026-11-02T09:00:00", "2026-11-02T10:30:00", BlockStatus::Worked);
        let plan = run("2026-11-02T12:00:00", &[t], &[], std::slice::from_ref(&worked));
        assert_eq!(plan.blocks, vec![worked]);
        assert!(plan.at_risk.is_empty());
    }

    #[test]
    fn pinned_future_blocks_count_as_planned() {
        let t = task("a", 1, 3, None);
        let mut pinned = block("p", "a", "2026-11-03T09:00:00", "2026-11-03T11:00:00", BlockStatus::Planned);
        pinned.pinned = true;
        let plan = run("2026-11-02T12:00:00", &[t], &[], std::slice::from_ref(&pinned));
        assert!(plan.blocks.contains(&pinned));
        assert_eq!(future_hours(&plan, "2026-11-02T12:00:00"), SignedDuration::from_hours(3));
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
        let p = blockers(Account::PRIVATE, &natives, &local, SignedDuration::ZERO);
        assert_eq!(p.len(), 2);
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
