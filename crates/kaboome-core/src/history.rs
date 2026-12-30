//! Finished days of a series leave it: what was checked off on a day of a
//! recurring task or one of Kaboome's own recurring events is kept on that day,
//! not in the series. Otherwise the series' checklist log (`X-KABOOME-TICKS`)
//! and its check marks grow with every day, until the record no longer fits
//! into the calendar it syncs through.
//!
//! * **Recurring task:** a day that is checked off becomes an entry in the
//!   calendar on that day (all-day, free, checked off) with the task's title,
//!   checklist and that day's ticks. Once the day's window is over, the series
//!   forgets the day. A day that was not checked off leaves no entry; its ticks
//!   go once its window is over.
//! * **Recurring event:** an occurrence that is over and has ticks or a check
//!   mark is taken out of the series as an event of its own (`Event::detach`).
//!
//! The entries' UIDs are derived from the series and the day, so two devices
//! doing this at the same time write the same entry, and ticks arriving late
//! (from a device that was offline) end up in it as well.

use std::collections::{BTreeMap, BTreeSet};

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::checklist::{self, Tick};
use crate::model::{Event, Item, Origin, Task, Transp, fmt_utc};
use crate::schedule::{day_of, day_start};
use crate::vault::{Result, Vault};

/// The UID of the entry that keeps the day of `series` starting at `occurrence`.
pub fn day_entry_uid(series: &str, occurrence: Timestamp) -> String {
    format!("{series}-{}", fmt_utc(occurrence).to_lowercase())
}

/// Which day of `series` the entry `uid` keeps: `day_entry_uid` backwards.
pub fn day_of_entry(series: &str, uid: &str) -> Option<Timestamp> {
    let day = uid.strip_prefix(series)?.strip_prefix('-')?.to_ascii_uppercase();
    let dt = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", day).ok()?;
    dt.to_zoned_datetime(TimeZone::UTC).ok().map(|z| z.timestamp())
}

/// The checked-off entries that days of `series` left in the calendar, with their day.
pub(crate) fn day_entries<'a>(
    series: &'a str,
    items: &'a BTreeMap<String, Item>,
) -> impl Iterator<Item = (Timestamp, &'a Event)> {
    let prefix = format!("{series}-");
    items.range(prefix.clone()..).take_while(move |(uid, _)| uid.starts_with(&prefix)).filter_map(move |(uid, i)| {
        match i {
            Item::Event(e) if !e.done.is_empty() => day_of_entry(series, uid).map(|day| (day, e)),
            _ => None,
        }
    })
}

/// The calendar entry for a checked-off day of a recurring task.
pub(crate) fn task_day_entry(t: &Task, uid: String, window_start: Timestamp, tz: &TimeZone) -> Event {
    let day = day_of(window_start, tz);
    let start = day_start(day, tz);
    let end = day.tomorrow().map(|d| day_start(d, tz)).unwrap_or(start + SignedDuration::from_hours(24));
    Event {
        uid,
        account: t.account,
        origin: Origin::Local,
        summary: t.summary.clone(),
        location: String::new(),
        description: t.description.clone(),
        start,
        end,
        all_day: true,
        rrule: None,
        exdates: vec![],
        transp: Transp::Free,
        encrypt: t.encrypt,
        organizer: None,
        attendees: vec![],
        conference: None,
        dial_in: Default::default(),
        link: None,
        editable: true,
        invited: false,
        done: vec![start],
        ticks: vec![],
        also: vec![],
        released: vec![],
        invite: crate::model::Invite::Private,
        host: None,
        fixed: false,
    }
}

/// Adds `ticks` (of one occurrence) to `entry`, as ticks of its only occurrence.
fn add_ticks(entry: &mut Event, ticks: &[Tick]) {
    let start = entry.start;
    entry.ticks.extend(ticks.iter().cloned().map(|t| Tick { occurrence: Some(start), ..t }));
    checklist::normalize(&mut entry.ticks);
}

/// What settling one series changes: the series itself and entries to write.
#[derive(Default)]
struct Settled {
    series: Option<Item>,
    write: Vec<Event>,
}

/// `pending`: items with unreviewed folder edits. A day whose entry is among them stays
/// in the series until that is decided, or what was ticked would be in neither.
fn settle_task(
    t: &Task,
    items: &BTreeMap<String, Item>,
    pending: &BTreeSet<String>,
    tz: &TimeZone,
    now: Timestamp,
) -> Settled {
    let existing = |uid: &str| match items.get(uid) {
        Some(Item::Event(e)) => Some(e.clone()),
        _ => None,
    };
    let mut out = Settled::default();
    let mut series = t.clone();
    let days: BTreeSet<Timestamp> =
        t.ticks.iter().filter_map(|x| x.occurrence).chain(t.done_at.iter().copied()).collect();
    for o in days {
        let uid = day_entry_uid(&t.uid, o);
        if pending.contains(&uid) {
            continue;
        }
        let (window_start, window_end) = t.occurrence_window(o, tz);
        let over = window_end <= now;
        let done = t.done_at.binary_search(&o).is_ok();
        let ticks: Vec<Tick> = t.ticks.iter().filter(|x| x.occurrence == Some(o)).cloned().collect();
        let before = existing(&uid);
        // An entry stays also if the day is open in the series: the series may have
        // forgotten a day that was done, and its window was made longer since. Where the
        // user takes a day back, the entry is deleted there and then (`taken_back`).
        if done || before.is_some() {
            let mut entry = before.clone().unwrap_or_else(|| task_day_entry(t, uid, window_start, tz));
            add_ticks(&mut entry, &ticks);
            if before.as_ref() != Some(&entry) {
                out.write.push(entry);
            }
        }
        if over {
            series.ticks.retain(|x| x.occurrence != Some(o));
            series.set_done_at(o, false);
            series.moved.retain(|(s, _)| *s != o);
        }
    }
    if series != *t {
        out.series = Some(Item::Task(series));
    }
    out
}

fn settle_event(
    e: &Event,
    existing: &dyn Fn(&str) -> Option<Event>,
    pending: &BTreeSet<String>,
    now: Timestamp,
) -> Settled {
    let mut out = Settled::default();
    let mut series = e.clone();
    let len = e.end.duration_since(e.start);
    let days: BTreeSet<Timestamp> = e.ticks.iter().filter_map(|x| x.occurrence).chain(e.done.iter().copied()).collect();
    for o in days.into_iter().filter(|o| *o + len <= now) {
        let uid = day_entry_uid(&e.uid, o);
        if pending.contains(&uid) {
            continue;
        }
        match existing(&uid) {
            // Taken out before: what came later joins it.
            Some(mut entry) => {
                let ticks: Vec<Tick> = series.ticks.iter().filter(|x| x.occurrence == Some(o)).cloned().collect();
                let before = entry.clone();
                add_ticks(&mut entry, &ticks);
                if series.is_done_at(o) && !entry.is_done_at(entry.start) {
                    entry.set_done_at(entry.start, true);
                }
                series.ticks.retain(|x| x.occurrence != Some(o));
                series.set_done_at(o, false);
                if entry != before {
                    out.write.push(entry);
                }
            }
            None => out.write.push(series.detach(o, uid)),
        }
    }
    if series != *e {
        out.series = Some(Item::Event(series));
    }
    out
}

/// The entries of days that were checked off in `before` and are taken back in `after`.
/// Only for what the user did: a series also forgets days that are over, and from the
/// items alone the two cannot be told apart. Those entries have to stay.
pub(crate) fn taken_back(before: &Item, after: &Item) -> Vec<String> {
    match (before, after) {
        (Item::Task(b), Item::Task(a)) if a.is_recurring() => {
            b.done_at.iter().filter(|o| !a.done_at.contains(o)).map(|o| day_entry_uid(&b.uid, *o)).collect()
        }
        _ => vec![],
    }
}

impl Vault {
    /// Deletes the entries of days that were taken back (`taken_back`), except those with
    /// unreviewed folder edits.
    pub(crate) fn forget_days(&mut self, entries: Vec<String>) -> Result<()> {
        for uid in entries {
            if !self.pending()?.contains(&uid) {
                self.delete_user_item(&uid)?;
            }
        }
        Ok(())
    }

    /// Moves finished days out of their series (see the module). Items with
    /// unreviewed folder edits are left alone until those are decided.
    pub fn settle_history(&mut self, now: Timestamp) -> Result<()> {
        // What can still be undone settles nothing yet: the entry would outlive the undo.
        if !self.held(now)?.is_empty() {
            return Ok(());
        }
        let snap = self.snapshot_shared()?;
        let pending = self.pending()?;
        let tz = self.tz().clone();
        let me = self.member()?.unwrap_or_default();
        let existing = |uid: &str| match snap.get(uid) {
            Some(Item::Event(e)) => Some(e.clone()),
            _ => None,
        };
        let mut all = Vec::new();
        for item in snap.values() {
            if pending.contains(item.uid()) {
                continue;
            }
            let settled = match item {
                Item::Task(t) if t.is_recurring() => settle_task(t, &snap, &pending, &tz, now),
                // A group's series is settled by its host; a guest cannot change it.
                Item::Event(e) if e.hosted_by_other(&me) => continue,
                Item::Event(e) if e.origin == Origin::Local && e.rrule.is_some() => {
                    settle_event(e, &existing, &pending, now)
                }
                _ => continue,
            };
            all.push(settled);
        }
        for s in all {
            // The day first, then the series: nothing is lost if this stops halfway.
            for entry in s.write {
                let plain = !entry.encrypt;
                self.save_user_item(&Item::Event(entry), plain)?;
            }
            if let Some(series) = s.series {
                let plain = match &series {
                    Item::Task(t) => !t.encrypt,
                    Item::Event(e) => !e.encrypt,
                    _ => false,
                };
                self.save_user_item(&series, plain)?;
            }
        }
        Ok(())
    }
}
