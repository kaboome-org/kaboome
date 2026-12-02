//! What really happened: starting, pausing and finishing work on a task, and
//! checking off Kaboome's own events. See ARCHITECTURE.md › Actual times.
//!
//! The plan lives in planned blocks, reality in worked and running ones (both are
//! `Block`s, see `BlockStatus`). Every operation here is a user action from the
//! app: written and approved in one step, then the plan is redone around it.

use jiff::{SignedDuration, Timestamp};

use crate::crypto::AwsLc;
use crate::model::{Block, BlockStatus, Item, Origin, Task, Transp};
use crate::vault::{Result, Vault, VaultError};

/// Work shorter than this was a slip of the finger and leaves no trace.
pub const MIN_WORK: SignedDuration = SignedDuration::from_mins(1);
/// Cutting a planned block at "now" keeps the missed part only if it is at least
/// this long; a few minutes of lateness are not worth a "missed" entry.
const MIN_MISSED: SignedDuration = SignedDuration::from_mins(15);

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

    fn task(&self, uid: &str) -> Result<Task> {
        match self.snapshot_shared()?.get(uid) {
            Some(Item::Task(t)) => Ok(t.clone()),
            _ => Err(VaultError::Invalid(t!("vault.taskNotFound"))),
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
            task.done = false;
            self.save_user_item(&Item::Task(task.clone()), false)?;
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
        let mut task = self.task(task_uid)?;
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
            self.save_user_item(&Item::Block(b), false)?;
        }
        self.cut_planned_at(now, |b| b.task_uid == task_uid, done_here.as_ref().map(|b| b.uid.as_str()))?;
        if !task.done {
            task.done = true;
            self.save_user_item(&Item::Task(task), false)?;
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
        self.save_user_item(&Item::Block(b), false)?;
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
}
