//! Which `⏰` reminders of checklists are due. See ARCHITECTURE.md › Checklists
//! and habits.
//!
//! The app asks every so often which reminders are still pending: due, and not
//! acknowledged since. A reminder stays loud until the user acknowledges it
//! (an `ack` entry in the checklist log, synced like any check mark, so
//! acknowledging on one device silences the others) or checks the line off.
//! A reminder that falls into something busy (a meeting, sleep) waits until it
//! is over. Reminders of events from Google or Outlook cannot be acknowledged
//! (Kaboome stores nothing on them): they come once, and the `Bell` keeps them
//! until they are acknowledged on this device.
//!
//! The `Bell` decides when it rings: once ringing it keeps on until everything
//! is answered, it takes along what comes within `COOLDOWN`, and after an
//! answer nothing new rings for `COOLDOWN`.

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
        // Checked off: its checklist and notes have nothing left to remind of
        // (e.g. the day entry of a habit that is done, see `history`).
        if e.is_done_at(s) {
            continue;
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

/// How far back the loop looks at the start for reminders of native events that came due
/// while the app was not running. Not longer: a computer that is started in the middle of a
/// meeting should not ring.
pub const MISSED_FOR: SignedDuration = SignedDuration::from_mins(15);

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
        .filter(|a| match unacknowledged(&by_uid, a, now) {
            Some(open) => open,
            // Native events: once, in the interval asked for.
            None => after < a.at,
        })
        .collect()
}

/// Whether an alert of one of Kaboome's own items is still unacknowledged;
/// `None` for native events (Google, Outlook), which keep no acknowledgements.
fn unacknowledged(by_uid: &std::collections::HashMap<&str, &Item>, a: &Alert, now: Timestamp) -> Option<bool> {
    let (uid, occurrence) = match crate::model::split_occurrence(&a.task_uid) {
        Some((u, o)) => (u, Some(o)),
        None => (a.task_uid.as_str(), None),
    };
    match by_uid.get(uid) {
        Some(Item::Task(t)) => Some(!acknowledged(&t.ticks, occurrence, &a.key, a.at, now)),
        Some(Item::Event(e)) if e.origin == crate::model::Origin::Local => {
            Some(!acknowledged(&e.ticks, occurrence, &a.key, a.at, now))
        }
        _ => None,
    }
}

/// How long after an alarm was answered no new one rings, and so how far ahead
/// a ringing alarm takes along what would come in the meantime: the
/// acknowledgement covers those too.
pub const COOLDOWN: SignedDuration = SignedDuration::from_mins(5);

/// Whether the line `key` (of `occurrence`) was acknowledged or ticked at or
/// after `at`, or shortly before it: an acknowledgement covers what the alarm
/// took along, up to `COOLDOWN` ahead. One from a clock that is ahead covers nothing:
/// it would silence what only comes due until then.
fn acknowledged(
    ticks: &[checklist::Tick],
    occurrence: Option<Timestamp>,
    key: &str,
    at: Timestamp,
    now: Timestamp,
) -> bool {
    ticks
        .iter()
        .filter(|t| has_happened(t.at, now))
        .any(|t| t.key == key && t.occurrence == occurrence && t.at + COOLDOWN >= at)
}

/// How far ahead of now an answer may be: a sync counts from its start, and clocks differ.
pub(crate) const CLOCKS_APART: SignedDuration = SignedDuration::from_mins(10);

/// Whether an answer given at `at` counts at `now`: not if that is still to come, from a
/// device whose clock is ahead. It would hold back every alarm until then.
pub(crate) fn has_happened(at: Timestamp, now: Timestamp) -> bool {
    at <= now + CLOCKS_APART
}

/// When a reminder was last acknowledged, on any device (the `ack` ticks sync).
pub fn last_ack<'a>(items: impl IntoIterator<Item = &'a Item>, now: Timestamp) -> Option<Timestamp> {
    items
        .into_iter()
        .flat_map(|i| match i {
            Item::Task(t) => t.ticks.as_slice(),
            Item::Event(e) => e.ticks.as_slice(),
            _ => &[],
        })
        .filter(|t| t.op == checklist::Op::Ack && has_happened(t.at, now))
        .map(|t| t.at)
        .max()
}

/// What the alarm does in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ring {
    /// Nothing alerts.
    Quiet,
    /// Something alerts, but an alarm was answered moments ago: it rings at
    /// this time, unless it is answered meanwhile.
    Wait(Timestamp),
    /// It rings, and keeps ringing until everything is answered. `new` the
    /// first round of this alarm.
    Ring { new: bool },
}

/// The alarm across rounds of the reminder loop (principle "loud until acted
/// on"), without the folder:
///
/// - Once it rings, it keeps ringing until nothing alerts any more.
/// - It takes along what comes within `COOLDOWN`, so one answer covers it.
/// - After an answer (here, or an `ack` from another device) nothing new rings
///   for `COOLDOWN`; whatever came meanwhile rings together after that.
/// - Reminders of native events come once (`pending`), and Kaboome stores
///   nothing on them: the bell keeps them until they are acknowledged here or
///   their event is over.
#[derive(Debug, Default)]
pub struct Bell {
    ringing: bool,
    /// When an alarm was last answered on this device.
    answered: Option<Timestamp>,
    /// Native reminders that came and wait to be acknowledged.
    natives: Vec<Alert>,
    /// Acknowledged native reminders: (task uid, key, when).
    native_acks: Vec<(String, String, Timestamp)>,
    /// What rang unanswered when the app ended: (task uid, key).
    left: Vec<(String, String)>,
}

impl Bell {
    pub const fn new() -> Self {
        Bell { ringing: false, answered: None, natives: Vec::new(), native_acks: Vec::new(), left: Vec::new() }
    }

    /// The app was started again: these reminders (task uid, key) rang when it ended. Own
    /// ones come back by themselves; for native ones only the bell knew that they wait.
    pub fn resume(&mut self, left: Vec<(String, String)>) {
        self.left = left;
    }

    /// What was acknowledged on this device before the app was started again.
    pub fn remember(&mut self, acks: Vec<(String, String, Timestamp)>) {
        self.native_acks.extend(acks);
    }

    /// The acknowledgements of the last day, to `remember` them after a restart.
    pub fn acks(&self, now: Timestamp) -> Vec<(String, String, Timestamp)> {
        self.native_acks.iter().filter(|(_, _, t)| now.duration_since(*t) < PENDING_FOR).cloned().collect()
    }

    /// The reminders alerting at `now`: those pending (see `pending`; `after`
    /// is when the loop last asked), the native ones still waiting, and what
    /// is due within `COOLDOWN`, earliest first, one per line.
    pub fn reminders<'a>(
        &mut self,
        items: impl IntoIterator<Item = &'a Item> + Clone,
        tz: &TimeZone,
        busy: &[Interval],
        after: Timestamp,
        now: Timestamp,
    ) -> Vec<Alert> {
        let by_uid: std::collections::HashMap<&str, &Item> = items.clone().into_iter().map(|i| (i.uid(), i)).collect();
        let mut out = Vec::new();
        let left = std::mem::take(&mut self.left);
        // Native ones come once: ask for those that rang before the start again.
        let earlier = if left.is_empty() { after } else { after.min(now - PENDING_FOR) };
        for a in pending(items.clone(), tz, busy, earlier, now) {
            if a.at <= after
                && unacknowledged(&by_uid, &a, now).is_none()
                && !left.iter().any(|(uid, key)| *uid == a.task_uid && *key == a.key)
            {
                continue;
            }
            if unacknowledged(&by_uid, &a, now).is_some() {
                out.push(a);
            } else if !self.natives.iter().any(|n| n.task_uid == a.task_uid && n.key == a.key && n.at == a.at) {
                self.natives.push(a);
            }
        }
        self.native_acks.retain(|(_, _, t)| now.duration_since(*t) < PENDING_FOR && has_happened(*t, now));
        let acks = &self.native_acks;
        let native_acked = |a: &Alert| acks.iter().any(|(u, k, t)| *u == a.task_uid && *k == a.key && *t + COOLDOWN >= a.at);
        self.natives.retain(|a| a.until.is_none_or(|u| now < u) && now.duration_since(a.at) < PENDING_FOR && !native_acked(a));
        out.extend(self.natives.iter().cloned());
        let soon = due(items, tz, busy, now, now + COOLDOWN)
            .into_iter()
            .filter(|a| a.at > now && unacknowledged(&by_uid, a, now).unwrap_or_else(|| !native_acked(a)));
        out.extend(soon);
        out.sort_by(|a, b| (&a.task_uid, &a.key, a.at).cmp(&(&b.task_uid, &b.key, b.at)));
        out.dedup_by(|a, b| a.task_uid == b.task_uid && a.key == b.key);
        out.sort_by(|a, b| (a.at, &a.task_uid, &a.key).cmp(&(b.at, &b.task_uid, &b.key)));
        out
    }

    /// A reminder was acknowledged here. Own items keep that in the folder
    /// (`Vault::ack_reminder`); for native events the bell remembers it.
    pub fn ack(&mut self, task_uid: &str, key: &str, now: Timestamp) {
        self.native_acks.push((task_uid.to_owned(), key.to_owned(), now));
        self.natives.retain(|a| !(a.task_uid == task_uid && a.key == key && now + COOLDOWN >= a.at));
        self.answered(now);
    }

    /// An alarm was answered here (a reminder acknowledged, more time for a
    /// task past its estimate…): nothing new rings for `COOLDOWN`.
    pub fn answered(&mut self, now: Timestamp) {
        self.answered = Some(self.answered.map_or(now, |a| a.max(now)));
    }

    /// What the alarm does this round. `alerting`: whether anything alerts
    /// (reminders, a free window, a task past its estimate); `last_ack`: the
    /// latest acknowledgement in the folder (`last_ack`), from any device.
    pub fn ring(&mut self, alerting: bool, last_ack: Option<Timestamp>, now: Timestamp) -> Ring {
        if !alerting {
            self.ringing = false;
            return Ring::Quiet;
        }
        if self.ringing {
            return Ring::Ring { new: false };
        }
        // The own clock may have been set right since.
        self.answered = self.answered.filter(|t| has_happened(*t, now));
        let calm = self.answered.max(last_ack).map(|t| t + COOLDOWN);
        match calm {
            Some(until) if now < until => Ring::Wait(until),
            _ => {
                self.ringing = true;
                Ring::Ring { new: true }
            }
        }
    }

    pub fn is_ringing(&self) -> bool {
        self.ringing
    }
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
            .planned_windows(tz, now - SignedDuration::from_hours(24), now + SignedDuration::from_mins(1))
            .into_iter()
            // Only while the window lasts: once it is over the day leaves the
            // series (`history`) with its ticks and acknowledgements, and an
            // alert about it could no longer be answered.
            .filter(|(_, s, e)| *s <= now && now < *e)
            .filter(|(k, _, _)| t.done_at.binary_search(k).is_err())
            .map(|(k, s, e)| Context {
                occurrence: Some(k),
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
    let mut state = checklist::state(e, ticks, ctx.occurrence);
    // What was counted counts, but when is only taken from a clock that is right.
    if state.last.is_some_and(|l| !has_happened(l, now)) {
        let before: Vec<_> = ticks.iter().filter(|t| has_happened(t.at, now)).cloned().collect();
        state.last = checklist::state(e, &before, ctx.occurrence).last;
    }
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
            goal: None,
            done_at: vec![],
            moved: vec![],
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
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            done: vec![],
            ticks: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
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

    #[test]
    fn a_day_that_is_over_reminds_no_more() {
        // Over at 21:00, the day leaves the series with its ticks and
        // acknowledgements (`history`): what it missed must not come back at night.
        let t = habit("- [0/8] Water ⏰3@10:00\n- [ ] Meditate ⏰18:00");
        let items = [Item::Task(t)];
        let at = |s: &str| pending(items.iter(), &tz(), &[], ts(s) - SignedDuration::from_mins(1), ts(s)).len();
        assert_eq!(at("2026-12-02T20:59:00"), 2);
        assert_eq!(at("2026-12-02T21:00:00"), 0);
        assert_eq!(at("2026-12-03T02:00:00"), 0);
    }

    fn ack(t: &mut Task, line: usize, at: &str) {
        let key = checklist::parse(&t.description).unwrap()[line].key.clone();
        t.ticks.push(checklist::Tick {
            at: ts(at),
            occurrence: Some(ts("2026-12-02T06:00:00")),
            key,
            op: checklist::Op::Ack,
        });
    }

    /// One round of the reminder loop, 30 seconds after the last: the lines alerting.
    fn round(bell: &mut Bell, items: &[Item], at: &str) -> Vec<String> {
        let now = ts(at);
        bell.reminders(items.iter(), &tz(), &[], now - SignedDuration::from_secs(30), now)
            .into_iter()
            .map(|a| a.line)
            .collect()
    }

    #[test]
    fn the_bell_keeps_ringing_until_everything_is_answered() {
        let mut bell = Bell::new();
        let t0 = ts("2026-12-02T18:00:00");
        assert_eq!(bell.ring(true, None, t0), Ring::Ring { new: true });
        // An hour of rounds without an answer: it never stops by itself.
        for i in 1..120 {
            assert_eq!(bell.ring(true, None, t0 + SignedDuration::from_secs(30 * i)), Ring::Ring { new: false });
        }
        assert!(bell.is_ringing());
        assert_eq!(bell.ring(false, None, t0 + SignedDuration::from_hours(1)), Ring::Quiet);
        assert!(!bell.is_ringing());
    }

    #[test]
    fn after_an_answer_nothing_new_rings_for_five_minutes() {
        let mut bell = Bell::new();
        let t0 = ts("2026-12-02T18:00:00");
        let mins = |m: i64| t0 + SignedDuration::from_mins(m);
        assert_eq!(bell.ring(true, None, t0), Ring::Ring { new: true });
        bell.answered(mins(1));
        assert_eq!(bell.ring(false, None, mins(1)), Ring::Quiet);
        // Something new two minutes later waits until five minutes after the answer…
        assert_eq!(bell.ring(true, None, mins(3)), Ring::Wait(mins(6)));
        assert_eq!(bell.ring(true, None, mins(5)), Ring::Wait(mins(6)));
        // …then rings, and goes on.
        assert_eq!(bell.ring(true, None, mins(6)), Ring::Ring { new: true });
        assert_eq!(bell.ring(true, None, mins(7)), Ring::Ring { new: false });
        // An acknowledgement from another device (synced) calms it the same way.
        let mut other = Bell::new();
        assert_eq!(other.ring(true, Some(mins(10)), mins(12)), Ring::Wait(mins(15)));
        assert_eq!(other.ring(true, Some(mins(10)), mins(15)), Ring::Ring { new: true });
        // Answered long ago: rings at once.
        assert_eq!(Bell::new().ring(true, Some(mins(-10)), t0), Ring::Ring { new: true });
    }

    #[test]
    fn an_alarm_takes_along_what_comes_within_five_minutes_and_one_answer_covers_it() {
        let mut t = habit("- [ ] Pills ⏰18:00\n- [ ] Plants ⏰18:04\n- [ ] Call mum ⏰18:07");
        let mut bell = Bell::new();
        let items = |t: &Task| [Item::Task(t.clone())];
        assert!(round(&mut bell, &items(&t), "2026-12-02T17:54:30").is_empty());
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T17:55:00"), vec!["Pills"], "5 minutes ahead");
        let got = round(&mut bell, &items(&t), "2026-12-02T18:00:00");
        assert_eq!(got, vec!["Pills", "Plants"], "18:04 comes along, 18:07 is too far");
        // "Got all" at 18:00:30: Plants is covered although it is not due yet.
        ack(&mut t, 0, "2026-12-02T18:00:30");
        ack(&mut t, 1, "2026-12-02T18:00:30");
        assert!(round(&mut bell, &items(&t), "2026-12-02T18:01:00").is_empty());
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T18:04:00"), vec!["Call mum"]);
        // Call mum is there, but it was answered moments ago: it waits.
        let last = last_ack(items(&t).iter(), ts("2026-12-02T18:04:00"));
        assert_eq!(last, Some(ts("2026-12-02T18:00:30")));
        assert_eq!(bell.ring(true, last, ts("2026-12-02T18:04:00")), Ring::Wait(ts("2026-12-02T18:05:30")));
        assert_eq!(bell.ring(true, last, ts("2026-12-02T18:05:30")), Ring::Ring { new: true });
        // Neither 18:04 nor anything else comes back after its time.
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T18:10:00"), vec!["Call mum"]);
        ack(&mut t, 2, "2026-12-02T18:10:30");
        assert!(round(&mut bell, &items(&t), "2026-12-02T18:11:00").is_empty());
    }

    #[test]
    fn an_acknowledgement_covers_only_five_minutes_ahead() {
        let mut t = habit("- [0/8] Water ⏰60m");
        let items = |t: &Task| [Item::Task(t.clone())];
        let mut bell = Bell::new();
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T07:00:00"), vec!["Water"]);
        ack(&mut t, 0, "2026-12-02T07:00:30");
        assert!(round(&mut bell, &items(&t), "2026-12-02T07:30:00").is_empty());
        // The next one an hour later is not covered: due again (and shown 5 minutes ahead).
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T07:55:00"), vec!["Water"]);
        assert_eq!(round(&mut bell, &items(&t), "2026-12-02T08:00:00"), vec!["Water"]);
    }

    #[test]
    fn native_reminders_stay_until_acknowledged_here() {
        let items = [Item::Event(event("", crate::model::Origin::Google))];
        let mut bell = Bell::new();
        // Shown ahead, then once due it stays although `pending` brings it only once.
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:24:00").len(), 1, "5 minutes ahead");
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:29:00").len(), 1);
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:29:30").len(), 1);
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:45:00").len(), 1, "unacknowledged while it runs");
        bell.ack("e~20261202T133000Z", "start", ts("2026-12-02T14:45:10"));
        assert!(round(&mut bell, &items, "2026-12-02T14:45:30").is_empty());
        // Unacknowledged it goes once the event is over.
        let mut other = Bell::new();
        round(&mut other, &items, "2026-12-02T14:29:00");
        assert!(round(&mut other, &items, "2026-12-02T15:30:30").is_empty());
    }

    #[test]
    fn native_reminders_that_rang_ring_on_after_a_restart() {
        let items = [Item::Event(event("", crate::model::Origin::Google))];
        let left = || vec![("e~20261202T133000Z".to_owned(), "start".to_owned())];
        // It rang when the app ended for an update at 14:29:30.
        let mut bell = Bell::new();
        bell.resume(left());
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:33:00").len(), 1);
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:33:30").len(), 1, "until it is answered");
        bell.ack("e~20261202T133000Z", "start", ts("2026-12-02T14:34:00"));
        assert!(round(&mut bell, &items, "2026-12-02T14:34:30").is_empty());
        // Answered before the first round (queued by the phone), over, or answered before the app ended.
        let mut bell = Bell::new();
        bell.resume(left());
        bell.ack("e~20261202T133000Z", "start", ts("2026-12-02T14:32:00"));
        assert!(round(&mut bell, &items, "2026-12-02T14:33:00").is_empty());
        let mut bell = Bell::new();
        bell.resume(left());
        assert!(round(&mut bell, &items, "2026-12-02T15:30:30").is_empty());
        assert!(round(&mut Bell::new(), &items, "2026-12-02T14:33:00").is_empty());
    }

    #[test]
    fn an_answer_to_a_native_reminder_outlives_the_app() {
        let items = [Item::Event(event("", crate::model::Origin::Google))];
        let mut before = Bell::new();
        assert_eq!(round(&mut before, &items, "2026-12-02T14:29:00").len(), 1);
        before.ack("e~20261202T133000Z", "start", ts("2026-12-02T14:29:20"));
        // Started again a few minutes later, looking back.
        let now = ts("2026-12-02T14:33:00");
        let first = |bell: &mut Bell| bell.reminders(items.iter(), &tz(), &[], now - MISSED_FOR, now).len();
        let mut after = Bell::new();
        after.remember(before.acks(now));
        after.resume(vec![("e~20261202T133000Z".into(), "start".into())]);
        assert_eq!(first(&mut after), 0);
        assert_eq!(first(&mut Bell::new()), 1, "not answered: it came while the app was not running");
        assert!(before.acks(now + SignedDuration::from_hours(25)).is_empty(), "for a day");
    }

    #[test]
    fn acknowledging_a_native_reminder_ahead_keeps_it_quiet_when_due() {
        let items = [Item::Event(event("", crate::model::Origin::Google))];
        let mut bell = Bell::new();
        let got = bell.reminders(items.iter(), &tz(), &[], ts("2026-12-02T14:24:30"), ts("2026-12-02T14:25:00"));
        assert_eq!(got.len(), 1);
        bell.ack(&got[0].task_uid, &got[0].key, ts("2026-12-02T14:25:00"));
        assert!(round(&mut bell, &items, "2026-12-02T14:29:00").is_empty());
        assert!(round(&mut bell, &items, "2026-12-02T14:29:30").is_empty());
    }

    /// An answer from a device whose clock is three hours ahead holds nothing back here:
    /// not the bell, not a later reminder of the same line, not "nothing for 90 minutes".
    #[test]
    fn an_answer_from_a_clock_that_is_ahead_silences_nothing() {
        let mut t = habit("- [ ] Pills ⏰18:00\n- [ ] Plants ⏰18:30\n- [ ] Ointment ⏰18:20");
        let items = |t: &Task| [Item::Task(t.clone())];
        // Pills answered there at 18:01, stamped 21:01; so was Plants, which is not due yet.
        ack(&mut t, 0, "2026-12-02T21:01:00");
        ack(&mut t, 1, "2026-12-02T21:01:00");
        let now = "2026-12-02T18:30:00";
        assert_eq!(last_ack(items(&t).iter(), ts(now)), None);
        assert_eq!(round(&mut Bell::new(), &items(&t), now), vec!["Pills", "Ointment", "Plants"]);
        let mut bell = Bell::new();
        assert_eq!(bell.ring(true, last_ack(items(&t).iter(), ts(now)), ts(now)), Ring::Ring { new: true });
        // An answer here is enough, and a few minutes ahead are no matter.
        ack(&mut t, 0, "2026-12-02T18:30:30");
        ack(&mut t, 1, "2026-12-02T18:38:00");
        assert_eq!(round(&mut Bell::new(), &items(&t), "2026-12-02T18:31:00"), vec!["Ointment"]);

        let mut t = habit("- [0/8] Water ⏰90m");
        let mut glass = |at: &str| {
            ack(&mut t, 0, at);
            t.ticks.last_mut().unwrap().op = checklist::Op::Add(1);
            items(&t)
        };
        glass("2026-12-02T12:00:00");
        let now = "2026-12-02T14:00:00";
        assert_eq!(round(&mut Bell::new(), &glass("2026-12-02T16:00:00"), now), vec!["Water"]);
        assert!(round(&mut Bell::new(), &glass("2026-12-02T13:55:00"), now).is_empty(), "a real one is enough");
    }

    /// The clock of this device itself was three hours ahead and is set right while the app
    /// runs: what was answered before holds nothing back afterwards.
    #[test]
    fn an_answer_given_before_the_own_clock_was_set_right_silences_nothing() {
        let items = [Item::Event(event("", crate::model::Origin::Google))];
        let mut bell = Bell::new();
        let got = bell.reminders(items.iter(), &tz(), &[], ts("2026-12-02T14:24:30"), ts("2026-12-02T14:25:00"));
        bell.ack(&got[0].task_uid, &got[0].key, ts("2026-12-02T17:25:00"));
        let now = ts("2026-12-02T14:28:00");
        assert_eq!(bell.ring(true, None, now), Ring::Ring { new: true });
        assert_eq!(round(&mut bell, &items, "2026-12-02T14:29:00").len(), 1, "the event is still to come");
    }

    #[test]
    fn last_ack_is_the_latest_acknowledgement_of_any_item() {
        let mut a = habit("- [ ] Pills ⏰18:00");
        let mut b = Task { uid: "b".into(), ..habit("- [ ] Plants ⏰18:00") };
        assert_eq!(last_ack([Item::Task(a.clone())].iter(), ts("2026-12-02T19:00:00")), None);
        ack(&mut a, 0, "2026-12-02T18:01:00");
        ack(&mut b, 0, "2026-12-02T18:03:00");
        // A check mark is no acknowledgement.
        tick(&mut b, "2026-12-02T18:09:00");
        let items = [Item::Task(a), Item::Task(b)];
        assert_eq!(last_ack(items.iter(), ts("2026-12-02T19:00:00")), Some(ts("2026-12-02T18:03:00")));
    }
}
