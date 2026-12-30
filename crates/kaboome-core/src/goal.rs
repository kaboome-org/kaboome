//! Goals per week of recurring tasks (habits): "on 3 days a week", whichever they are.
//!
//! The rule of the task says on which days it may happen, the goal how many are
//! enough. Progress is not stored but counted, from what syncs anyway: the check
//! marks in the series, and the entries that finished days leave in the calendar
//! (`history`). So every device counts the same, and nothing can disagree with it.
//!
//! Once the goal of a week is reached, the open days of that week count as done: no
//! focus time, no reminders. Kaboome does not choose the days; that would be
//! assigning a task to a day (docs/PRINCIPLES.md, 2).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

use crate::history::day_entries;
use crate::model::{Item, Task};
use crate::schedule::{day_of, day_start};

/// How a recurring task stands in one week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    pub done: u8,
    pub target: u8,
}

impl Progress {
    pub fn is_reached(&self) -> bool {
        self.done >= self.target
    }
}

/// The Monday of `day`'s week.
pub fn week_of(day: Date) -> Date {
    day.checked_sub(Span::new().days(day.weekday().to_monday_zero_offset() as i64)).unwrap_or(day)
}

/// The days on which `t` was done, by week. A day that was moved counts where the rule
/// has it, so that nothing changes when it leaves the series.
fn done_days(t: &Task, items: &BTreeMap<String, Item>, tz: &TimeZone) -> BTreeMap<Date, BTreeSet<Date>> {
    let kept = day_entries(&t.uid, items).map(|(day, _)| day);
    let mut out: BTreeMap<Date, BTreeSet<Date>> = BTreeMap::new();
    for occurrence in kept.chain(t.done_at.iter().copied()) {
        let day = day_of(occurrence, tz);
        out.entry(week_of(day)).or_default().insert(day);
    }
    out
}

/// How the recurring task `uid` stands in the week of `occurrence`; `None` without a goal.
/// It is looked up here, so that nobody counts the days `settled` has added.
pub fn progress(uid: &str, occurrence: Timestamp, items: &BTreeMap<String, Item>, tz: &TimeZone) -> Option<Progress> {
    let Some(Item::Task(t)) = items.get(uid) else { return None };
    let target = t.goal?;
    let done = done_days(t, items, tz).get(&week_of(day_of(occurrence, tz))).map_or(0, |d| d.len() as u8);
    Some(Progress { done, target })
}

/// `t` with the open days of every week whose goal is reached checked off. Only for
/// planning, reminding and showing: it must never be saved.
pub fn settled(t: &Task, items: &BTreeMap<String, Item>, tz: &TimeZone) -> Task {
    let mut out = t.clone();
    let Some(target) = t.goal else { return out };
    for (week, days) in done_days(t, items, tz) {
        if days.len() < target as usize {
            continue;
        }
        let next = week.checked_add(Span::new().days(7)).unwrap_or(week);
        for (start, _) in t.windows(tz, day_start(week, tz), day_start(next, tz)) {
            if week_of(day_of(start, tz)) == week {
                out.set_done_at(start, true);
            }
        }
    }
    out
}

/// All items, tasks with a goal as `settled` has them.
pub fn all_settled<'a>(items: &'a BTreeMap<String, Item>, tz: &TimeZone) -> Vec<Cow<'a, Item>> {
    let settle = |i: &'a Item| match i {
        Item::Task(t) if t.goal.is_some() => Cow::Owned(Item::Task(settled(t, items, tz))),
        i => Cow::Borrowed(i),
    };
    items.values().map(settle).collect()
}

/// On how many days of a week at most `rule` lets a task happen: a goal makes sense only
/// below that. A rule nobody can read allows all of them.
pub fn most_days(rule: &str) -> u8 {
    use crate::recur::Freq;
    match crate::recur::parse(rule) {
        Ok(r) => match r.freq {
            Freq::Daily => 7u64.div_ceil(r.interval.clamp(1, 7) as u64) as u8,
            Freq::Weekly => r.by_day.len().clamp(1, 7) as u8,
            Freq::Monthly | Freq::Yearly => 1,
        },
        Err(_) => 7,
    }
}

/// `goal`, if it asks for less than `rule` anyway does.
pub fn sensible(goal: Option<u8>, rule: Option<&str>) -> Option<u8> {
    goal.filter(|g| rule.is_some_and(|r| *g < most_days(r)))
}

/// `3/WEEK`
pub fn encode(per_week: u8) -> String {
    format!("{per_week}/WEEK")
}

pub fn decode(s: &str) -> Option<u8> {
    s.trim().strip_suffix("/WEEK")?.parse().ok().filter(|n| (1..=7).contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Account;
    use jiff::SignedDuration;

    fn ts(s: &str) -> Timestamp {
        format!("{s}+01:00").parse().unwrap()
    }

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    /// Sport, every day 07:00 to 21:00 from Monday, 2 November 2026; 3 days are enough.
    fn sport() -> Task {
        Task {
            uid: "sport".into(),
            account: Account::PRIVATE,
            summary: "Sport".into(),
            description: "- [0/60] Push-ups ⏰18:00".into(),
            priority: 0,
            duration: SignedDuration::from_mins(45),
            earliest: Some(ts("2026-11-02T07:00:00")),
            due: Some(ts("2026-11-02T21:00:00")),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            done: false,
            encrypt: true,
            rrule: Some("FREQ=DAILY".into()),
            goal: Some(3),
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        }
    }

    fn of(items: impl IntoIterator<Item = Item>) -> BTreeMap<String, Item> {
        items.into_iter().map(|i| (i.uid().to_owned(), i)).collect()
    }

    #[test]
    fn goals_are_read_strictly() {
        assert_eq!((encode(3).as_str(), decode("3/WEEK"), decode("7/WEEK")), ("3/WEEK", Some(3), Some(7)));
        for bad in ["", "0/WEEK", "8/WEEK", "3/MONTH", "3", "-1/WEEK", "3 km/WEEK"] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
        let tz = berlin();
        let item = Item::Task(sport());
        let text = item.to_ics(&tz);
        assert!(text.contains("X-KABOOME-GOAL:3/WEEK"), "{text}");
        assert_eq!(Item::from_ics(&text, &item.rel_path(), &tz).unwrap(), item);
        // Without a rule there is nothing to count; the task itself stays readable.
        let once = text.replace("RRULE:FREQ=DAILY\r\n", "").replace("- [0/60] Push-ups ⏰18:00", "");
        let Item::Task(t) = Item::from_ics(&once, &item.rel_path(), &tz).unwrap() else { panic!() };
        assert_eq!((t.goal, t.rrule), (None, None));
        let unruled = Item::Task(Task { rrule: None, ..sport() });
        assert!(!unruled.to_ics(&tz).contains("GOAL"));
    }

    #[test]
    fn a_goal_is_less_than_the_rule_asks_for() {
        for (rule, most) in [
            ("FREQ=DAILY", 7),
            ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", 5),
            ("FREQ=WEEKLY;BYDAY=SA", 1),
            ("FREQ=WEEKLY", 1),
            ("FREQ=DAILY;INTERVAL=2", 4),
            ("FREQ=DAILY;INTERVAL=3", 3),
            ("FREQ=DAILY;INTERVAL=30", 1),
            ("FREQ=MONTHLY", 1),
            ("FREQ=YEARLY", 1),
        ] {
            assert_eq!(most_days(rule), most, "{rule}");
            assert_eq!(sensible(Some(most), Some(rule)), None, "{rule}: every time");
            assert_eq!(sensible(Some(most - 1), Some(rule)), Some(most - 1), "{rule}");
        }
        assert_eq!((sensible(Some(3), None), sensible(None, Some("FREQ=DAILY"))), (None, None));
    }

    #[test]
    fn days_in_the_series_and_in_the_calendar_count_once_each() {
        let tz = berlin();
        let (mon, tue, sun) = (ts("2026-11-02T07:00:00"), ts("2026-11-03T07:00:00"), ts("2026-11-08T07:00:00"));
        let mut t = sport();
        t.done_at = vec![mon, tue];
        // Monday has left its entry already, but is still in the series; so has last Sunday.
        let entry = |start: Timestamp, series: &str, done: bool| {
            let mut e = crate::history::task_day_entry(&t, crate::history::day_entry_uid(series, start), start, &tz);
            if !done {
                e.done.clear();
            }
            Item::Event(e)
        };
        let last_sunday = ts("2026-11-01T07:00:00");
        let items = of([
            Item::Task(t.clone()),
            entry(mon, "sport", true),
            entry(last_sunday, "sport", true),
            entry(sun, "sport", false),
            // Another series whose name only begins the same.
            entry(sun, "sport-2", true),
        ]);
        let at = |o| progress("sport", o, &items, &tz).unwrap();
        assert_eq!(at(sun), Progress { done: 2, target: 3 });
        assert_eq!(at(last_sunday), Progress { done: 1, target: 3 });
        assert_eq!(progress("other", mon, &items, &tz), None);
        assert_eq!(settled(&t, &items, &tz), t, "not reached: nothing changes");
    }

    #[test]
    fn a_reached_goal_settles_the_rest_of_that_week_only() {
        let tz = berlin();
        let mut t = sport();
        t.done_at = ["02", "03", "05"].map(|d| ts(&format!("2026-11-{d}T07:00:00"))).to_vec();
        let items = of([Item::Task(t.clone())]);
        let s = settled(&t, &items, &tz);
        let days: Vec<_> = s.done_at.iter().map(|d| day_of(*d, &tz).day()).collect();
        assert_eq!(days, [2, 3, 4, 5, 6, 7, 8], "Monday to Sunday, and nothing of the next week");
        // Shown is what was done, not what was settled.
        let progress = progress("sport", ts("2026-11-06T07:00:00"), &items, &tz).unwrap();
        assert_eq!(progress, Progress { done: 3, target: 3 });
        assert!(progress.is_reached());
    }

    #[test]
    fn a_reached_goal_reminds_of_nothing_more_that_week() {
        let tz = berlin();
        let mut t = sport();
        let due = |t: &Task| {
            let items = of([Item::Task(t.clone())]);
            let all = all_settled(&items, &tz);
            let (from, now) = (ts("2026-11-06T17:59:30"), ts("2026-11-06T18:00:10"));
            crate::reminders::due(all.iter().map(|i| &**i), &tz, &[], from, now).len()
        };
        t.done_at = ["02", "03"].map(|d| ts(&format!("2026-11-{d}T07:00:00"))).to_vec();
        assert_eq!(due(&t), 1);
        t.set_done_at(ts("2026-11-05T07:00:00"), true);
        assert_eq!(due(&t), 0);
    }
}
