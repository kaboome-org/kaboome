//! Which `⏰` reminders of checklists are due. See ARCHITECTURE.md › Checklists
//! and habits.
//!
//! The app asks every so often which reminders are still pending: due, and not
//! acknowledged since. A reminder stays loud until the user acknowledges it
//! (an `ack` entry in the checklist log, synced like any check mark, so
//! acknowledging on one device silences the others) or checks the line off.
//! A reminder that falls into something busy (a meeting, sleep) waits until it
//! is over. Reminders of events from Google or Outlook cannot be acknowledged
//! (Kaboome stores nothing on them): they come once.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::checklist::{self, Entry, Point, Reminder};
use crate::model::{Item, OCCURRENCE_SEP, Task, fmt_utc};
use crate::schedule::Interval;

/// A reminder to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    /// The task, or for a recurring task the occurrence (`<uid>~<start>`).
    pub task_uid: String,
    pub task: String,
    pub key: String,
    pub line: String,
    pub reason: Reason,
    pub at: Timestamp,
    /// When it stops alerting even unacknowledged: an event's reminder once the
    /// occurrence is over (telling that it starts makes no sense then).
    pub until: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Nothing checked off for this long (`⏰90m`).
    Idle(SignedDuration),
    /// Fewer than `target` by now (`⏰3@10:00`).
    Behind { count: u32, target: u32 },
    /// Still open (`⏰18:00`, `⏰20:00/30m`).
    Open,
    /// Still open, the task is due in this long (`⏰-2d`).
    Due(SignedDuration),
    /// An event starts in this long (1 minute before by default, `⏰15m`).
    Starts(SignedDuration),
}

impl Alert {
    /// Like `text`, as it reads at `now`: an event that began meanwhile says so.
    pub fn text_at(&self, now: Timestamp) -> String {
        match self.reason {
            Reason::Starts(d) if self.line == self.task => {
                let left = (self.at + d).duration_since(now);
                if left <= SignedDuration::ZERO {
                    t!("reminder.started")
                } else {
                    Alert { reason: Reason::Starts(left.max(SignedDuration::from_secs(60))), ..self.clone() }.text()
                }
            }
            _ => self.text(),
        }
    }

    /// One line for a notification, in the current language.
    pub fn text(&self) -> String {
        match self.reason {
            Reason::Idle(d) => t!("reminder.idle", line = &self.line, time = human(d)),
            Reason::Behind { count, target } => {
                t!("reminder.behind", line = &self.line, count = count, target = target)
            }
            Reason::Open => t!("reminder.open", line = &self.line),
            Reason::Due(d) => t!("reminder.due", line = &self.line, time = human(d)),
            Reason::Starts(d) if self.line != self.task => {
                t!("reminder.lineBeforeStart", line = &self.line, time = human(d))
            }
            Reason::Starts(d) if d.as_mins() < 1 => t!("reminder.startsNow"),
            Reason::Starts(d) => t!("reminder.starts", time = human(d)),
        }
    }
}

/// "1 h 30 min", "45 min", "2 d"
pub fn human(d: SignedDuration) -> String {
    let m = d.as_mins().max(0);
    match (m / 1440, m % 1440 / 60, m % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, 0, _) => format!("{d} d"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// When a reminder for the item as a whole (`⏰15m` in the notes) is due.
fn once_at(r: &Reminder, ctx: &Context, tz: &TimeZone) -> Option<Timestamp> {
    match *r {
        Reminder::Once(p) => resolve(p, ctx, tz),
        Reminder::Repeat { from: Some(p), .. } => resolve(p, ctx, tz),
        _ => None,
    }
}

/// How far back and ahead event occurrences are looked at: reminders up to a
/// week before the event (`⏰-7d`).
const EVENT_LOOKAHEAD: SignedDuration = SignedDuration::from_hours(24 * 8);

/// Reminders of an event: 1 minute before each timed occurrence, the `⏰` in
/// its notes, and those of its checklist lines. Busy time does not delay them
/// (the event itself is busy).
fn event_alerts(e: &crate::model::Event, tz: &TimeZone, after: Timestamp, now: Timestamp) -> Vec<Alert> {
    let notes = checklist::note_reminders(&e.description);
    let entries = if e.origin == crate::model::Origin::Local {
        checklist::parse(&e.description).unwrap_or_default()
    } else {
        checklist::parse_lenient(&e.description)
    };
    let has_lines = entries.iter().any(|x| !x.reminders.is_empty());
    // Without own reminders only the default one matters: a narrow look is enough.
    let (from, to) = if notes.is_empty() && !has_lines {
        (after, now + SignedDuration::from_mins(2))
    } else {
        (now - SignedDuration::from_hours(24), now + EVENT_LOOKAHEAD)
    };
    let mut out = Vec::new();
    for (s, end) in e.occurrences(tz, from, to) {
        let ctx = Context {
            occurrence: Some(s),
            window: (s - EVENT_LOOKAHEAD, end.max(s + SignedDuration::from_mins(1))),
            day: Some(s.to_zoned_datetime(tz.clone()).date()),
            anchor: s,
            due: Some(s),
        };
        let uid = format!("{}{OCCURRENCE_SEP}{}", e.uid, fmt_utc(s));
        let over = end.max(s + SignedDuration::from_mins(1));
        let mut push = |key: String, line: String, at: Timestamp, reason: Reason| {
            if after < at && at <= now {
                let until = matches!(reason, Reason::Starts(_)).then_some(over);
                out.push(Alert { task_uid: uid.clone(), task: e.summary.clone(), key, line, reason, at, until });
            }
        };
        if !e.all_day {
            let at = s - SignedDuration::from_mins(1);
            push("start".into(), e.summary.clone(), at, Reason::Starts(s.duration_since(at)));
        }
        for (i, r) in notes.iter().enumerate() {
            if let Some(at) = once_at(r, &ctx, tz) {
                let reason = if at < s { Reason::Starts(s.duration_since(at)) } else { Reason::Open };
                push(format!("note-{i}"), e.summary.clone(), at, reason);
            }
        }
        for x in &entries {
            for r in &x.reminders {
                if let Some((at, reason)) = fire(x, r, &e.ticks, &ctx, tz, &[], now) {
                    let reason = match reason {
                        Reason::Due(d) => Reason::Starts(d),
                        other => other,
                    };
                    push(x.key.clone(), x.label.clone(), at, reason);
                }
            }
        }
    }
    out
}

/// How far back unacknowledged reminders keep alerting.
pub const PENDING_FOR: SignedDuration = SignedDuration::from_hours(24);

/// Reminders that are due and not acknowledged: still alerting at `now`.
/// `after` is when the app last asked: reminders of events from Google or
/// Outlook only come in that interval, once.
pub fn pending<'a>(
    items: impl IntoIterator<Item = &'a Item> + Clone,
    tz: &TimeZone,
    busy: &[Interval],
    after: Timestamp,
    now: Timestamp,
) -> Vec<Alert> {
    let by_uid: std::collections::HashMap<&str, &Item> = items.clone().into_iter().map(|i| (i.uid(), i)).collect();
    due(items, tz, busy, (now - PENDING_FOR).min(after), now)
        .into_iter()
        .filter(|a| a.until.is_none_or(|u| now < u))
        .filter(|a| {
            let (uid, occurrence) = match crate::model::split_occurrence(&a.task_uid) {
                Some((u, o)) => (u, Some(o)),
                None => (a.task_uid.as_str(), None),
            };
            match by_uid.get(uid) {
                Some(Item::Task(t)) => !acknowledged(&t.ticks, occurrence, &a.key, a.at),
                Some(Item::Event(e)) if e.origin == crate::model::Origin::Local => {
                    !acknowledged(&e.ticks, occurrence, &a.key, a.at)
                }
                // Native events: once, in the interval asked for.
                _ => after < a.at,
            }
        })
        .collect()
}

/// Whether the line `key` (of `occurrence`) was acknowledged or ticked at or after `at`.
fn acknowledged(ticks: &[checklist::Tick], occurrence: Option<Timestamp>, key: &str, at: Timestamp) -> bool {
    ticks.iter().any(|t| t.key == key && t.occurrence == occurrence && t.at >= at)
}

/// Where a reminder of one task (occurrence) is evaluated.
struct Context {
    occurrence: Option<Timestamp>,
    window: (Timestamp, Timestamp),
    /// The day of the occurrence (for `⏰10:00`).
    day: Option<Date>,
    /// The start of the day: the first free moment of the window (after sleep).
    anchor: Timestamp,
    due: Option<Timestamp>,
}

/// Reminders that became due after `after` and up to `now`.
pub fn due<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    tz: &TimeZone,
    busy: &[Interval],
    after: Timestamp,
    now: Timestamp,
) -> Vec<Alert> {
    let mut busy = busy.to_vec();
    busy.sort();
    let mut out = Vec::new();
    for item in items {
        if let Item::Event(e) = item {
            out.extend(event_alerts(e, tz, after, now));
            continue;
        }
        let Item::Task(t) = item else { continue };
        if t.done {
            continue;
        }
        let Ok(entries) = checklist::parse(&t.description) else { continue };
        let notes = checklist::note_reminders(&t.description);
        if entries.iter().all(|e| e.reminders.is_empty()) && notes.is_empty() {
            continue;
        }
        for ctx in contexts(t, tz, &busy, now) {
            let task_uid = match ctx.occurrence {
                Some(s) => format!("{}{OCCURRENCE_SEP}{}", t.uid, fmt_utc(s)),
                None => t.uid.clone(),
            };
            for (i, r) in notes.iter().enumerate() {
                if let Some(at) = once_at(r, &ctx, tz)
                    && after < at
                    && at <= now
                {
                    let reason = match ctx.due {
                        Some(d) if at < d => Reason::Due(d.duration_since(at)),
                        _ => Reason::Open,
                    };
                    out.push(Alert {
                        task_uid: task_uid.clone(),
                        task: t.summary.clone(),
                        key: format!("note-{i}"),
                        line: t.summary.clone(),
                        reason,
                        at,
                        until: None,
                    });
                }
            }
            for e in &entries {
                for r in &e.reminders {
                    if let Some((at, reason)) = fire(e, r, &t.ticks, &ctx, tz, &busy, now)
                        && after < at
                        && at <= now
                    {
                        out.push(Alert {
                            task_uid: match ctx.occurrence {
                                Some(s) => format!("{}{OCCURRENCE_SEP}{}", t.uid, fmt_utc(s)),
                                None => t.uid.clone(),
                            },
                            task: t.summary.clone(),
                            key: e.key.clone(),
                            line: e.label.clone(),
                            reason,
                            at,
                            until: None,
                        });
                    }
                }
            }
        }
    }
    // One alert per line: several rules at once say the same thing.
    out.sort_by(|a, b| (&a.task_uid, &a.key, b.at).cmp(&(&b.task_uid, &b.key, a.at)));
    out.dedup_by(|a, b| a.task_uid == b.task_uid && a.key == b.key);
    out
}

fn contexts(t: &Task, tz: &TimeZone, busy: &[Interval], now: Timestamp) -> Vec<Context> {
    if t.is_recurring() {
        return t
            .windows(tz, now - SignedDuration::from_hours(24), now + SignedDuration::from_mins(1))
            .into_iter()
            .filter(|(s, e)| *s <= now && now < *e + SignedDuration::from_hours(12))
            .filter(|(s, _)| t.done_at.binary_search(s).is_err())
            .map(|(s, e)| Context {
                occurrence: Some(s),
                window: (s, e),
                day: Some(s.to_zoned_datetime(tz.clone()).date()),
                anchor: first_free(s, busy).min(e),
                due: Some(e),
            })
            .collect();
    }
    let midnight =
        now.to_zoned_datetime(tz.clone()).date().to_zoned_datetime(tz.clone()).map(|z| z.timestamp()).unwrap_or(now);
    vec![Context {
        occurrence: None,
        window: (Timestamp::MIN, Timestamp::MAX),
        day: None,
        anchor: t.earliest.unwrap_or_else(|| first_free(midnight, busy)),
        due: t.due,
    }]
}

/// The first moment at or after `t` that nothing busy covers.
fn first_free(mut t: Timestamp, busy: &[Interval]) -> Timestamp {
    loop {
        match busy.iter().find(|(s, e)| *s <= t && t < *e) {
            Some((_, e)) => t = *e,
            None => return t,
        }
    }
}

fn resolve(p: Point, ctx: &Context, tz: &TimeZone) -> Option<Timestamp> {
    let at = |d: jiff::civil::DateTime| d.to_zoned_datetime(tz.clone()).ok().map(|z| z.timestamp());
    match p {
        Point::DateTime(dt) => at(dt),
        Point::Date(d) => at(d.at(9, 0, 0, 0)),
        Point::TimeOfDay(time) => at(ctx.day?.to_datetime(time)),
        Point::AfterStart(d) => Some(ctx.anchor + d),
        Point::BeforeDue { by, at: time } => {
            let t = ctx.due? - by;
            match time {
                Some(time) => at(t.to_zoned_datetime(tz.clone()).date().to_datetime(time)),
                None => Some(t),
            }
        }
    }
}

/// When `r` last became due up to `now` (moved past busy time), and why.
fn fire(
    e: &Entry,
    r: &Reminder,
    ticks: &[checklist::Tick],
    ctx: &Context,
    tz: &TimeZone,
    busy: &[Interval],
    now: Timestamp,
) -> Option<(Timestamp, Reason)> {
    let state = checklist::state(e, ticks, ctx.occurrence);
    let (at, reason) = match *r {
        Reminder::Target { count, by } => {
            let target = match e.kind {
                checklist::EntryKind::Count { target, .. } => target,
                _ => count,
            };
            (state.count < count).then_some(())?;
            (resolve(by, ctx, tz)?, Reason::Behind { count: state.count, target: count.min(target) })
        }
        _ if state.done => return None,
        Reminder::Once(p) => {
            let at = resolve(p, ctx, tz)?;
            let reason = match (p, ctx.due) {
                (Point::BeforeDue { .. }, Some(due)) => Reason::Due(due.duration_since(at)),
                _ => Reason::Open,
            };
            (at, reason)
        }
        Reminder::Repeat { from, every } => {
            let start = match (from, state.last) {
                (Some(p), last) => {
                    let base = resolve(p, ctx, tz)?;
                    match last {
                        Some(l) if l >= base => l + every,
                        _ => base,
                    }
                }
                (None, Some(l)) => l.max(ctx.anchor) + every,
                (None, None) => ctx.anchor + every,
            };
            if now < start {
                return None;
            }
            let k = (now.duration_since(start).as_secs() / every.as_secs().max(1)) as i32;
            let at = start + every * k;
            let reason = match from {
                Some(_) => Reason::Open,
                None => Reason::Idle(at.duration_since(state.last.unwrap_or(ctx.anchor).max(ctx.anchor))),
            };
            (at, reason)
        }
    };
    if at < ctx.window.0 || at >= ctx.window.1 || at > now {
        return None;
    }
    let at = first_free(at, busy);
    (at < ctx.window.1).then_some((at, reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Account;

    fn tz() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn ts(s: &str) -> Timestamp {
        format!("{s}+01:00").parse().unwrap()
    }

    fn habit(notes: &str) -> Task {
        Task {
            uid: "h".into(),
            account: Account::PRIVATE,
            summary: "Health".into(),
            description: notes.into(),
            priority: 0,
            duration: SignedDuration::from_mins(20),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: Some(ts("2026-12-02T06:00:00")),
            due: Some(ts("2026-12-02T21:00:00")),
            done: false,
            encrypt: true,
            rrule: Some("FREQ=DAILY".into()),
            done_at: vec![],
            ticks: vec![],
        }
    }

    fn tick(t: &mut Task, at: &str) {
        let key = checklist::parse(&t.description).unwrap()[0].key.clone();
        t.ticks.push(checklist::Tick {
            at: ts(at),
            occurrence: Some(ts("2026-12-02T06:00:00")),
            key,
            op: checklist::Op::Add(1),
        });
    }

    /// Everything that fires on a day, asked every 5 minutes like the app does.
    fn day(t: &Task, busy: &[Interval]) -> Vec<(String, Reason)> {
        let item = Item::Task(t.clone());
        let mut out = Vec::new();
        let mut at = ts("2026-12-02T00:00:00");
        while at < ts("2026-12-03T00:00:00") {
            let next = at + SignedDuration::from_mins(5);
            for a in due([&item], &tz(), busy, at, next) {
                out.push((a.at.to_zoned_datetime(tz()).strftime("%H:%M").to_string(), a.reason));
            }
            at = next;
        }
        out
    }

    #[test]
    fn idle_reminders_start_after_sleep_and_wait_for_meetings() {
        let mut t = habit("- [0/8] Water ⏰90m");
        let sleep = (ts("2026-12-01T23:00:00"), ts("2026-12-02T07:00:00"));
        let meeting = (ts("2026-12-02T10:00:00"), ts("2026-12-02T11:00:00"));
        tick(&mut t, "2026-12-02T07:10:00");
        let got = day(&t, &[sleep, meeting]);
        // 07:10 + 90m = 08:40, then every 90 minutes; 10:10 falls into the meeting.
        assert_eq!(got[0], ("08:40".into(), Reason::Idle(SignedDuration::from_mins(90))));
        assert_eq!(got[1].0, "11:00");
        assert!(got.iter().all(|(at, _)| at.as_str() < "21:00"), "{got:?}");
    }

    #[test]
    fn targets_and_times_of_day() {
        let mut t = habit("- [0/8] Water ⏰3@+30m\n- [ ] Meditate ⏰18:00");
        let sleep = (ts("2026-12-01T23:00:00"), ts("2026-12-02T07:00:00"));
        tick(&mut t, "2026-12-02T07:05:00");
        let got = day(&t, &[sleep]);
        assert_eq!(
            got,
            vec![("07:30".into(), Reason::Behind { count: 1, target: 3 }), ("18:00".into(), Reason::Open),]
        );
        // Done for the day: nothing more.
        t.done_at = vec![ts("2026-12-02T06:00:00")];
        assert!(day(&t, &[sleep]).is_empty());
    }

    fn event(notes: &str, origin: crate::model::Origin) -> crate::model::Event {
        crate::model::Event {
            uid: "e".into(),
            account: Account::PRIVATE,
            origin,
            summary: "Dentist".into(),
            location: String::new(),
            description: notes.into(),
            start: ts("2026-12-02T14:30:00"),
            end: ts("2026-12-02T15:30:00"),
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: crate::model::Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: vec![],
            conference: None,
            link: None,
            editable: true,
            invited: false,
            done: vec![],
            ticks: vec![],
        }
    }

    fn event_day(e: &crate::model::Event) -> Vec<(String, String)> {
        let item = Item::Event(e.clone());
        let mut out = Vec::new();
        let mut at = ts("2026-12-01T00:00:00");
        while at < ts("2026-12-03T00:00:00") {
            let next = at + SignedDuration::from_secs(30);
            for a in due([&item], &tz(), &[], at, next) {
                out.push((a.at.to_zoned_datetime(tz()).strftime("%d. %H:%M").to_string(), a.text()));
            }
            at = next;
        }
        out
    }

    #[test]
    fn events_remind_a_minute_before_and_as_their_notes_say() {
        let got = event_day(&event("", crate::model::Origin::Google));
        assert_eq!(got, vec![("02. 14:29".into(), "starts in 1 min".into())]);
        let notes = "Bring the X-rays ⏰15m ⏰-1dT18:00\n- [ ] Insurance card ⏰-2h\n- [ ] Ask about the bill";
        let got = event_day(&event(notes, crate::model::Origin::Local));
        assert_eq!(
            got,
            vec![
                ("01. 18:00".into(), "starts in 20 h 30 min".into()),
                ("02. 12:30".into(), "Insurance card: before it starts, in 2 h".into()),
                ("02. 14:15".into(), "starts in 15 min".into()),
                ("02. 14:29".into(), "starts in 1 min".into()),
            ]
        );
        // A checked line stays quiet.
        let mut e = event(notes, crate::model::Origin::Local);
        let key = checklist::parse(notes).unwrap()[0].key.clone();
        e.ticks = vec![checklist::Tick {
            at: ts("2026-12-02T09:00:00"),
            occurrence: Some(e.start),
            key,
            op: checklist::Op::Add(1),
        }];
        assert!(!event_day(&e).iter().any(|(_, t)| t.contains("Insurance")));
    }

    #[test]
    fn event_reminders_go_quiet_once_the_event_is_over() {
        let items = [Item::Event(event("", crate::model::Origin::Local))];
        let at = |t: &str| pending(items.iter(), &tz(), &[], ts(t) - SignedDuration::from_mins(1), ts(t));
        let before = at("2026-12-02T14:29:30");
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].text_at(ts("2026-12-02T14:29:30")), "starts in 1 min");
        let during = at("2026-12-02T14:40:00");
        assert_eq!(during.len(), 1, "unacknowledged, still loud while it runs");
        assert_eq!(during[0].text_at(ts("2026-12-02T14:40:00")), "has started");
        assert!(at("2026-12-02T15:31:00").is_empty(), "over: quiet");
    }

    #[test]
    fn before_due_for_plain_tasks() {
        let t = Task {
            rrule: None,
            earliest: None,
            due: Some(ts("2026-12-04T17:00:00")),
            ..habit("- [ ] Approve cover ⏰-2dT09:00")
        };
        let got = day(&t, &[]);
        assert_eq!(got, vec![("09:00".into(), Reason::Due(SignedDuration::from_mins(2 * 1440 + 8 * 60)))]);
        assert_eq!(human(SignedDuration::from_mins(90)), "1 h 30 min");
    }

    #[test]
    fn reminders_stay_pending_until_acknowledged() {
        let mut t = habit("- [0/8] Water ⏰60m");
        let key = checklist::parse(&t.description).unwrap()[0].key.clone();
        let occ = Some(ts("2026-12-02T06:00:00"));
        let pending_at = |t: &Task, at: &str| {
            let items = [Item::Task(t.clone())];
            pending(items.iter(), &tz(), &[], ts(at) - SignedDuration::from_mins(1), ts(at)).len()
        };
        // Due once nothing is counted for an hour; still loud half an hour later.
        assert_eq!(pending_at(&t, "2026-12-02T06:30:00"), 0);
        assert_eq!(pending_at(&t, "2026-12-02T07:00:00"), 1);
        assert_eq!(pending_at(&t, "2026-12-02T07:20:00"), 1, "asking again does not silence it");
        t.ticks.push(checklist::Tick {
            at: ts("2026-12-02T07:25:00"),
            occurrence: occ,
            key: key.clone(),
            op: checklist::Op::Ack,
        });
        assert_eq!(pending_at(&t, "2026-12-02T07:30:00"), 0, "acknowledged");
        assert_eq!(pending_at(&t, "2026-12-02T08:00:00"), 1, "due again an hour later");
        let decoded = checklist::Tick::decode(&t.ticks[0].encode()).unwrap();
        assert_eq!(decoded.op, checklist::Op::Ack);
    }
}
