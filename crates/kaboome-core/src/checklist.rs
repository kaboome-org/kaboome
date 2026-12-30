//! Checklists in task notes: Markdown task-list lines with counters, time
//! estimates and reminders. See ARCHITECTURE.md › Checklists and habits.
//!
//! ```text
//! - [ ] Cover approved            a check box ([x] = checked in the notes)
//! - [0/8] Glass of water ⏰90m     a counter with a target
//! - [0/6h] Copy-editing           time: estimate 6h (the first part is time already done)
//! ```
//!
//! The notes are a template: they only change when someone edits them. What is
//! checked off lives in a log on the task (`Tick`, iCalendar X-KABOOME-TICKS),
//! per occurrence of a recurring task. Concurrent ticks from two devices are
//! merged as a set, so none gets lost.
//!
//! Reminders (`⏰…`) and other tokens stand at the end of a line only, each
//! without spaces. A line whose box is not a valid box (e.g. a Markdown link
//! `- [Name](url)`) is plain text.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

/// A checklist line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 0-based line in the notes.
    pub line: usize,
    /// Leading spaces (for display only).
    pub indent: usize,
    pub label: String,
    /// Stable id of the line within the task: derived from the label (and a
    /// counter for repeated labels). Renaming a line starts its log afresh.
    pub key: String,
    pub kind: EntryKind,
    pub reminders: Vec<Reminder>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Check {
        checked: bool,
    },
    Count {
        done: u32,
        target: u32,
    },
    /// Work in time: `done` already in the template, `estimate` in total.
    Time {
        done: SignedDuration,
        estimate: SignedDuration,
    },
}

/// A point in time as written after `⏰`, resolved against a task (occurrence).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// `2027-01-13T09:00`
    DateTime(DateTime),
    /// `2027-01-13`: at 09:00.
    Date(Date),
    /// `10:00`: on the day of the occurrence (recurring tasks only).
    TimeOfDay(Time),
    /// `+30m`: after the start of the day (first free moment of the window).
    AfterStart(SignedDuration),
    /// `-2d`, `-2dT09:00`: before the task's due date, optionally at a time of day.
    BeforeDue { by: SignedDuration, at: Option<Time> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reminder {
    /// `⏰18:00`: once, if the line is still open.
    Once(Point),
    /// `⏰90m`: whenever nothing was checked off for this long.
    /// `⏰20:00/30m`: from that point on, every 30 minutes until done.
    Repeat { from: Option<Point>, every: SignedDuration },
    /// `⏰3@10:00`: if fewer than 3 are checked off by then (counters only).
    Target { count: u32, by: Point },
}

/// A problem in the notes, for the user: line (1-based) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", t!("checklist.error", line = self.line, error = self.message))
    }
}

pub const ALARM: char = '⏰';

/// The most a counter can be changed by at once. Every version refuses to read more.
pub const MAX_ADD: i32 = 1000;

/// All checklist lines of `notes`, or the first problem.
pub fn parse(notes: &str) -> Result<Vec<Entry>, ParseError> {
    parse_with(notes, true)
}

/// Like `parse`, but a broken token or line is skipped instead of failing: for
/// notes that are not Kaboome's to reject (events from Google or Outlook).
pub fn parse_lenient(notes: &str) -> Vec<Entry> {
    parse_with(notes, false).unwrap_or_default()
}

fn parse_with(notes: &str, strict: bool) -> Result<Vec<Entry>, ParseError> {
    let mut out: Vec<Entry> = Vec::new();
    'lines: for (i, raw) in notes.lines().enumerate() {
        let Some((indent, kind, rest)) = parse_box(raw) else { continue };
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let mut reminders = Vec::new();
        while let Some(last) = words.last() {
            let Some(spec) = last.strip_prefix(ALARM) else { break };
            let error = match parse_reminder(spec) {
                None => Some(t!("checklist.badReminder", token = *last)),
                Some(Reminder::Target { .. }) if !matches!(kind, EntryKind::Count { .. }) => {
                    Some(t!("checklist.targetNeedsCounter", token = *last))
                }
                Some(r) => {
                    reminders.insert(0, r);
                    None
                }
            };
            if let Some(message) = error
                && strict
            {
                return Err(ParseError { line: i + 1, message });
            }
            words.pop();
        }
        let label = words.join(" ");
        if label.is_empty() {
            if strict {
                return Err(ParseError { line: i + 1, message: t!("checklist.noLabel") });
            }
            continue 'lines;
        }
        let base = key_of(&label);
        let same = out.iter().filter(|e| e.key == base || e.key.starts_with(&format!("{base}-"))).count();
        let key = if same == 0 { base } else { format!("{base}-{}", same + 1) };
        out.push(Entry { line: i, indent, label, key, kind, reminders });
    }
    Ok(out)
}

/// Reminders at the end of the other lines of the notes (not checklist lines),
/// for the item as a whole. A plain duration means "this long before":
/// `⏰15m` = `⏰-15m`. Broken tokens are skipped.
pub fn note_reminders(notes: &str) -> Vec<Reminder> {
    let mut out = Vec::new();
    for raw in notes.lines() {
        if parse_box(raw).is_some() {
            continue;
        }
        let words: Vec<&str> = raw.split_whitespace().collect();
        for w in words.iter().rev() {
            let Some(spec) = w.strip_prefix(ALARM) else { break };
            match parse_reminder(spec) {
                Some(Reminder::Repeat { from: None, every }) => {
                    out.push(Reminder::Once(Point::BeforeDue { by: every, at: None }))
                }
                Some(r @ Reminder::Once(_)) | Some(r @ Reminder::Repeat { from: Some(_), .. }) => out.push(r),
                _ => {}
            }
        }
    }
    out
}

/// A change to the checklist of some notes, by line number (1-based, as
/// listed). For tools that must not rewrite notes by hand (AI harnesses).
#[derive(Debug, Default)]
pub struct LinesEdit {
    pub add: Vec<String>,
    pub remove: Vec<usize>,
    pub check: Vec<usize>,
    pub uncheck: Vec<usize>,
}

/// `Draft` → `- [ ] Draft`; `[0/8] Water` → `- [0/8] Water`; full lines stay.
pub fn as_line(s: &str) -> String {
    let s = s.trim().trim_start_matches(['-', '*']).trim_start();
    if s.starts_with('[') && s.contains("] ") && !s.contains("](") { format!("- {s}") } else { format!("- [ ] {s}") }
}

/// Applies `edit` to `notes`: new lines go after the last checklist line (or at
/// the end), everything else in the notes stays. `recurring`: check marks are
/// not part of the notes then (each occurrence starts empty).
pub fn edit_lines(notes: &str, recurring: bool, edit: &LinesEdit) -> Result<String, String> {
    let entries = parse(notes).map_err(|e| e.to_string())?;
    let index = |key: &str, n: usize| -> Result<usize, String> {
        if n == 0 || n > entries.len() {
            Err(format!("{key}: line {n} does not exist; the checklist has {} lines", entries.len()))
        } else {
            Ok(n - 1)
        }
    };
    if (!edit.check.is_empty() || !edit.uncheck.is_empty()) && recurring {
        return Err("lines of a recurring item are checked off each time in the app; only add or remove lines".into());
    }
    if edit.add.iter().all(|a| a.trim().is_empty())
        && edit.remove.is_empty()
        && edit.check.is_empty()
        && edit.uncheck.is_empty()
    {
        return Err("nothing to change: give lines to add, remove, check or uncheck".into());
    }
    let mut lines: Vec<String> = notes.lines().map(str::to_owned).collect();
    for (nums, key, mark) in [(&edit.check, "check", "x"), (&edit.uncheck, "uncheck", " ")] {
        for &n in nums {
            let e = &entries[index(key, n)?];
            if !matches!(e.kind, EntryKind::Check { .. }) {
                return Err(format!("line {n} is a counter or time line; those are counted in the app"));
            }
            let line = &mut lines[e.line];
            if let Some(pos) = line.find('[') {
                line.replace_range(pos..pos + 3, &format!("[{mark}]"));
            }
        }
    }
    let mut gone = Vec::new();
    for &n in &edit.remove {
        gone.push(entries[index("remove", n)?].line);
    }
    let added: Vec<String> = edit.add.iter().filter(|a| !a.trim().is_empty()).map(|a| as_line(a)).collect();
    let insert_at = entries.last().map_or(lines.len(), |e| e.line + 1);
    let mut out: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if i == insert_at {
            out.extend(added.iter().cloned());
        }
        if !gone.contains(&i) {
            out.push(l.clone());
        }
    }
    if insert_at >= lines.len() {
        if !out.is_empty() && entries.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        out.extend(added);
    }
    let text = out.join("\n");
    parse(&text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Whether any reminder needs the day of an occurrence (`⏰10:00`).
pub fn needs_occurrence(entries: &[Entry]) -> bool {
    entries.iter().flat_map(|e| &e.reminders).any(|r| {
        let points = match r {
            Reminder::Once(p) | Reminder::Target { by: p, .. } => vec![*p],
            Reminder::Repeat { from, .. } => from.iter().copied().collect(),
        };
        points.iter().any(|p| matches!(p, Point::TimeOfDay(_)))
    })
}

/// `- [ ] rest` / `* [3/8] rest` → (indent, kind, rest)
fn parse_box(line: &str) -> Option<(usize, EntryKind, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let s = line[indent..].strip_prefix("- [").or_else(|| line[indent..].strip_prefix("* ["))?;
    let close = s.find(']')?;
    let (inner, rest) = (&s[..close], &s[close + 1..]);
    let rest = rest.strip_prefix(' ')?;
    let kind = match inner {
        " " => EntryKind::Check { checked: false },
        "x" | "X" => EntryKind::Check { checked: true },
        _ => {
            let (a, b) = inner.split_once('/')?;
            if let (Ok(done), Ok(target)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
                if target == 0 {
                    return None;
                }
                EntryKind::Count { done, target }
            } else {
                let estimate = parse_dur(b.trim())?;
                let done = if a.trim() == "0" { SignedDuration::ZERO } else { parse_dur(a.trim())? };
                if estimate <= SignedDuration::ZERO {
                    return None;
                }
                EntryKind::Time { done, estimate }
            }
        }
    };
    Some((indent, kind, rest))
}

/// `90m`, `2h`, `1h30m`, `3d` (d only where days make sense).
pub fn parse_dur(s: &str) -> Option<SignedDuration> {
    let mut total: i64 = 0;
    let mut num = String::new();
    let mut any = false;
    for c in s.chars() {
        match c {
            '0'..='9' => num.push(c),
            'd' | 'h' | 'm' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total = total.checked_add(n.checked_mul(match c {
                    'd' => 86_400,
                    'h' => 3_600,
                    _ => 60,
                })?)?;
                any = true;
            }
            _ => return None,
        }
    }
    (any && num.is_empty()).then(|| SignedDuration::from_secs(total))
}

pub fn fmt_dur(d: SignedDuration) -> String {
    let m = d.as_mins().max(0);
    match (m / 60, m % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h{m}m"),
    }
}

fn parse_time(s: &str) -> Option<Time> {
    let (h, m) = s.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    Time::new(h.parse().ok()?, m.parse().ok()?, 0, 0).ok()
}

fn parse_point(s: &str) -> Option<Point> {
    if let Some(d) = s.strip_prefix('+') {
        return parse_dur(d).filter(|d| *d > SignedDuration::ZERO).map(Point::AfterStart);
    }
    if let Some(rest) = s.strip_prefix('-') {
        let (d, at) = match rest.split_once('T') {
            Some((d, t)) => (d, Some(parse_time(t)?)),
            None => (rest, None),
        };
        return Some(Point::BeforeDue { by: parse_dur(d)?, at });
    }
    if let Some((d, t)) = s.split_once('T') {
        return Some(Point::DateTime(Date::strptime("%Y-%m-%d", d).ok()?.to_datetime(parse_time(t)?)));
    }
    if s.len() == 10 {
        return Date::strptime("%Y-%m-%d", s).ok().map(Point::Date);
    }
    parse_time(s).map(Point::TimeOfDay)
}

fn parse_reminder(s: &str) -> Option<Reminder> {
    if let Some((n, p)) = s.split_once('@') {
        let count: u32 = n.parse().ok().filter(|n| *n > 0)?;
        return Some(Reminder::Target { count, by: parse_point(p)? });
    }
    if let Some((p, every)) = s.split_once('/') {
        let every = parse_dur(every).filter(|d| *d >= SignedDuration::from_mins(5))?;
        return Some(Reminder::Repeat { from: Some(parse_point(p)?), every });
    }
    // A plain duration repeats; a time-like token is a point.
    if !s.contains(':') && !s.starts_with(['+', '-']) && s.len() != 10 {
        let every = parse_dur(s).filter(|d| *d >= SignedDuration::from_mins(5))?;
        return Some(Reminder::Repeat { from: None, every });
    }
    parse_point(s).map(Reminder::Once)
}

fn key_of(label: &str) -> String {
    let norm: String = label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    // FNV-1a: a short stable id, not a security feature.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in norm.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08x}", (h >> 32) as u32 ^ h as u32)
}

// ── The log ────────────────────────────────────────────────────────────────

/// One thing that happened to a checklist line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tick {
    pub at: Timestamp,
    /// The occurrence (its window start) of a recurring task; `None` otherwise.
    pub occurrence: Option<Timestamp>,
    pub key: String,
    pub op: Op,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Op {
    /// +1 / −1: checked or unchecked, one more or less on a counter.
    Add(i32),
    /// "About this much left" (time lines).
    Remaining(SignedDuration),
    /// Worked time booked onto a time line.
    Worked(SignedDuration),
    /// A reminder of this line was acknowledged: it stays quiet until it is due
    /// again. Keys of reminders that belong to no line (`note-0`, `start`) are
    /// acknowledged the same way.
    Ack,
}

impl Tick {
    /// `20261202T074000Z - 1a2b3c4d +1`
    pub fn encode(&self) -> String {
        let occ = self.occurrence.map_or("-".into(), crate::model::fmt_utc);
        let op = match self.op {
            Op::Add(n) => format!("{n:+}"),
            Op::Remaining(d) => format!("r={}", crate::model::fmt_duration(d)),
            Op::Worked(d) => format!("w={}", crate::model::fmt_duration(d)),
            Op::Ack => "ack".into(),
        };
        format!("{} {occ} {} {op}", crate::model::fmt_utc(self.at), self.key)
    }

    pub fn decode(s: &str) -> Option<Tick> {
        let mut parts = s.split_whitespace();
        let at = utc(parts.next()?)?;
        let occ = match parts.next()? {
            "-" => None,
            o => Some(utc(o)?),
        };
        let key = parts.next()?;
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        let op = parts.next()?;
        let op = if op == "ack" {
            Op::Ack
        } else if let Some(d) = op.strip_prefix("r=") {
            Op::Remaining(crate::model::parse_duration(d)?)
        } else if let Some(d) = op.strip_prefix("w=") {
            Op::Worked(crate::model::parse_duration(d)?)
        } else {
            Op::Add(op.parse().ok().filter(|n: &i32| n.abs() <= MAX_ADD)?)
        };
        parts.next().is_none().then(|| Tick { at, occurrence: occ, key: key.to_owned(), op })
    }
}

fn utc(s: &str) -> Option<Timestamp> {
    let dt = DateTime::strptime("%Y%m%dT%H%M%SZ", s).ok()?;
    dt.to_zoned_datetime(TimeZone::UTC).ok().map(|z| z.timestamp())
}

/// Where a line stands, from its template and its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub done: bool,
    /// Checked (0/1) or counted.
    pub count: u32,
    /// Time lines: worked so far and the estimate of what is left.
    pub worked: SignedDuration,
    pub remaining: SignedDuration,
    /// When it was last checked off or counted up (for reminders).
    pub last: Option<Timestamp>,
}

/// The state of `entry` from the ticks of one occurrence (or of a plain task).
pub fn state(entry: &Entry, ticks: &[Tick], occurrence: Option<Timestamp>) -> State {
    let mine: Vec<&Tick> = ticks.iter().filter(|t| t.key == entry.key && t.occurrence == occurrence).collect();
    let added: i64 = mine.iter().filter_map(|t| if let Op::Add(n) = t.op { Some(n as i64) } else { None }).sum();
    let last = mine.iter().filter(|t| matches!(t.op, Op::Add(n) if n > 0)).map(|t| t.at).max();
    match entry.kind {
        EntryKind::Check { checked } => {
            let count = (checked as i64 + added).clamp(0, 1) as u32;
            State { done: count == 1, count, worked: SignedDuration::ZERO, remaining: SignedDuration::ZERO, last }
        }
        EntryKind::Count { done, target } => {
            let count = (done as i64 + added).max(0) as u32;
            State { done: count >= target, count, worked: SignedDuration::ZERO, remaining: SignedDuration::ZERO, last }
        }
        EntryKind::Time { done, estimate } => {
            let worked = done + mine.iter().filter_map(|t| if let Op::Worked(d) = t.op { Some(d) } else { None }).sum();
            let said =
                mine.iter().filter_map(|t| if let Op::Remaining(d) = t.op { Some((t.at, d)) } else { None }).max();
            // An estimate given later counts from then: work booked since is taken off.
            let remaining = match said {
                Some((at, d)) => {
                    let since: SignedDuration = mine
                        .iter()
                        .filter(|t| t.at > at)
                        .filter_map(|t| if let Op::Worked(d) = t.op { Some(d) } else { None })
                        .sum();
                    (d - since).max(SignedDuration::ZERO)
                }
                None => (estimate - worked).max(SignedDuration::ZERO),
            };
            let checked = added > 0;
            let done = checked || (said.is_some() && remaining.is_zero());
            let remaining = if checked { SignedDuration::ZERO } else { remaining };
            State { done, count: done as u32, worked, remaining, last }
        }
    }
}

/// The first open time line: where worked time is booked.
pub fn current_time_line<'a>(entries: &'a [Entry], ticks: &[Tick], occurrence: Option<Timestamp>) -> Option<&'a Entry> {
    entries.iter().find(|e| matches!(e.kind, EntryKind::Time { .. }) && !state(e, ticks, occurrence).done)
}

/// Canonical order, no duplicates.
pub fn normalize(ticks: &mut Vec<Tick>) {
    ticks.sort();
    ticks.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn lines_boxes_and_tokens() {
        let notes = "Intro\n- [ ] Cover\n  - [x] Draft\n- [0/8] Glass of water ⏰3@+30m ⏰90m\n- [1h/6h] Copy-editing\n- [Duolingo](duolingo://) daily\n* [2/3] Pages ⏰-2dT09:00";
        let e = parse(notes).unwrap();
        assert_eq!(e.len(), 5);
        assert_eq!(e[0].kind, EntryKind::Check { checked: false });
        assert_eq!((e[1].indent, e[1].kind), (2, EntryKind::Check { checked: true }));
        assert_eq!(e[2].label, "Glass of water");
        assert_eq!(e[2].kind, EntryKind::Count { done: 0, target: 8 });
        assert_eq!(
            e[2].reminders,
            vec![
                Reminder::Target { count: 3, by: Point::AfterStart(SignedDuration::from_mins(30)) },
                Reminder::Repeat { from: None, every: SignedDuration::from_mins(90) },
            ]
        );
        assert_eq!(
            e[3].kind,
            EntryKind::Time { done: SignedDuration::from_hours(1), estimate: SignedDuration::from_hours(6) }
        );
        assert_eq!(
            e[4].reminders,
            vec![Reminder::Once(Point::BeforeDue {
                by: SignedDuration::from_hours(48),
                at: Some(Time::constant(9, 0, 0, 0))
            })]
        );
        assert_ne!(e[0].key, e[1].key);
    }

    #[test]
    fn more_reminder_forms_and_errors() {
        let r = |s: &str| parse(&format!("- [0/3] x {s}")).map(|e| e[0].reminders.clone());
        assert_eq!(r("⏰10:00").unwrap(), vec![Reminder::Once(Point::TimeOfDay(Time::constant(10, 0, 0, 0)))]);
        assert_eq!(
            r("⏰20:00/30m").unwrap(),
            vec![Reminder::Repeat {
                from: Some(Point::TimeOfDay(Time::constant(20, 0, 0, 0))),
                every: SignedDuration::from_mins(30)
            }]
        );
        assert!(matches!(r("⏰2027-01-13T09:00").unwrap()[0], Reminder::Once(Point::DateTime(_))));
        assert!(matches!(r("⏰2027-01-13").unwrap()[0], Reminder::Once(Point::Date(_))));
        for bad in ["⏰soon", "⏰25:00", "⏰1m", "⏰0@10:00", "⏰3@x"] {
            let err = r(bad).unwrap_err();
            assert_eq!(err.line, 1, "{bad}");
        }
        assert!(parse("- [ ] x ⏰3@10:00").is_err(), "targets need a counter");
        assert!(parse("- [ ] ⏰90m").is_err(), "a line needs a label");
        // A token in the middle is text.
        assert_eq!(parse("- [ ] ⏰90m before text").unwrap()[0].reminders, vec![]);
    }

    #[test]
    fn note_reminders_and_lenient_parsing() {
        let notes = "Agenda ⏰15m\nBring slides ⏰-1dT18:00 ⏰09:00\n- [ ] Print ⏰-30m\nbroken ⏰soon";
        assert_eq!(
            note_reminders(notes),
            vec![
                Reminder::Once(Point::BeforeDue { by: SignedDuration::from_mins(15), at: None }),
                Reminder::Once(Point::TimeOfDay(Time::constant(9, 0, 0, 0))),
                Reminder::Once(Point::BeforeDue {
                    by: SignedDuration::from_hours(24),
                    at: Some(Time::constant(18, 0, 0, 0))
                }),
            ]
        );
        let lenient = parse_lenient("- [ ] ok ⏰bad\n- [ ] ⏰90m\n- [0/2] fine");
        assert_eq!(lenient.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), vec!["ok", "fine"]);
        assert!(parse("- [ ] ok ⏰bad").is_err());
    }

    #[test]
    fn lines_are_edited_by_number_and_the_rest_stays() {
        let notes = "Agenda first\n- [ ] A\n- [0/3] B\nmore text";
        let e = |add: &[&str], remove: &[usize], check: &[usize]| LinesEdit {
            add: add.iter().map(|s| s.to_string()).collect(),
            remove: remove.to_vec(),
            check: check.to_vec(),
            uncheck: vec![],
        };
        assert_eq!(
            edit_lines(notes, false, &e(&["C"], &[], &[1])).unwrap(),
            "Agenda first\n- [x] A\n- [0/3] B\n- [ ] C\nmore text"
        );
        assert_eq!(edit_lines(notes, false, &e(&[], &[1], &[])).unwrap(), "Agenda first\n- [0/3] B\nmore text");
        assert_eq!(
            edit_lines("Just text", false, &e(&["[0/2h] Draft"], &[], &[])).unwrap(),
            "Just text\n\n- [0/2h] Draft"
        );
        assert!(edit_lines(notes, false, &e(&[], &[], &[2])).is_err(), "a counter is counted in the app");
        assert!(edit_lines(notes, true, &e(&[], &[], &[1])).is_err());
        assert!(edit_lines(notes, false, &e(&[], &[7], &[])).is_err());
        assert!(edit_lines(notes, false, &e(&["X ⏰soon"], &[], &[])).is_err(), "the result must be valid");
    }

    #[test]
    fn repeated_labels_get_their_own_keys() {
        let e = parse("- [ ] Water\n- [ ] Water\n- [ ] water").unwrap();
        assert_eq!(e[1].key, format!("{}-2", e[0].key));
        assert_eq!(e[2].key, format!("{}-3", e[0].key));
    }

    #[test]
    fn ticks_roundtrip_and_count() {
        let e = &parse("- [0/8] Water").unwrap()[0];
        let t = |at: &str, n: i32| Tick {
            at: ts(at),
            occurrence: Some(ts("2026-12-02T06:00:00Z")),
            key: e.key.clone(),
            op: Op::Add(n),
        };
        let ticks = vec![t("2026-12-02T07:00:00Z", 1), t("2026-12-02T08:00:00Z", 1), t("2026-12-02T08:01:00Z", -1)];
        for tick in &ticks {
            assert_eq!(Tick::decode(&tick.encode()).as_ref(), Some(tick), "{}", tick.encode());
        }
        let s = state(e, &ticks, Some(ts("2026-12-02T06:00:00Z")));
        assert_eq!((s.count, s.done, s.last), (1, false, Some(ts("2026-12-02T08:00:00Z"))));
        assert_eq!(state(e, &ticks, None).count, 0, "other occurrences do not count");
        assert!(Tick::decode("x - k +1").is_none());
    }

    #[test]
    fn time_lines_take_worked_time_and_estimates() {
        let e = &parse("- [0/6h] Copy-editing").unwrap()[0];
        let t = |at: &str, op: Op| Tick { at: ts(at), occurrence: None, key: e.key.clone(), op };
        let mut ticks = vec![t("2026-12-02T10:00:00Z", Op::Worked(SignedDuration::from_hours(5)))];
        let s = state(e, &ticks, None);
        assert_eq!((s.worked, s.remaining), (SignedDuration::from_hours(5), SignedDuration::from_hours(1)));
        ticks.push(t("2026-12-02T11:00:00Z", Op::Remaining(SignedDuration::from_hours(3))));
        ticks.push(t("2026-12-02T12:00:00Z", Op::Worked(SignedDuration::from_hours(1))));
        let s = state(e, &ticks, None);
        assert_eq!(
            (s.worked, s.remaining, s.done),
            (SignedDuration::from_hours(6), SignedDuration::from_hours(2), false)
        );
        ticks.push(t("2026-12-02T13:00:00Z", Op::Remaining(SignedDuration::ZERO)));
        assert!(state(e, &ticks, None).done);
        let r = Tick::decode(&ticks[1].encode()).unwrap();
        assert_eq!(r, ticks[1]);
    }
}
