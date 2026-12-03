//! The agent's tools. Reading tools return compact text lines; proposing tools
//! only write into `data/`, so every change waits for review. There is no tool to
//! approve, to switch off encryption, or to reach the network.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use kaboome_core::checklist::{self, EntryKind};
use kaboome_core::crypto::AwsLc;
use kaboome_core::model::{Account, BlockStatus, Event, Item, Origin, Task, Transp, split_occurrence};
use kaboome_core::schedule::{BusySources, Interval, normalize};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

/// JSON schemas in Ollama's tool format.
pub fn definitions() -> Value {
    let f = |name: &str, desc: &str, props: Value, required: &[&str]| {
        json!({ "type": "function", "function": {
            "name": name, "description": desc,
            "parameters": { "type": "object", "properties": props, "required": required }
        }})
    };
    let time = json!({ "type": "string", "description": "Local time, e.g. 2026-11-02T14:30" });
    let date = json!({ "type": "string", "description": "Date, e.g. 2026-11-02" });
    let account = json!({ "type": "string", "description": "Calendar ID (see system prompt), default: private" });
    let repeat = json!({ "type": "string", "enum": ["none", "daily", "weekdays", "weekly", "monthly"],
                         "description": "Repetition: daily, weekdays (Mon–Fri), weekly, monthly" });
    let prio = json!({ "type": "string", "enum": ["P1", "P2", "P3", "P4", "none"], "description": "P1 = critical … P4 = low" });
    let lines_param = json!({ "type": "array", "items": { "type": "string" },
        "description": "Checklist lines. Plain text becomes a check box. Or write the box yourself: \
'[0/8] Glass of water' (counter), '[0/2h] Draft' (time estimate). Reminders at the end: \
⏰90m (every 90 min without a check), ⏰18:00 (recurring tasks only), ⏰3@10:00 (counter target), ⏰-2dT09:00 (before the deadline)" });
    json!([
        f(
            "list_calendar",
            "Events and scheduled task blocks in a time range.",
            json!({ "from": date, "days": { "type": "integer", "minimum": 1, "maximum": 14 } }),
            &["from", "days"]
        ),
        f(
            "list_tasks",
            "All tasks with effort, priority, deadline, how much is scheduled, repetition, and their checklist \
(numbered lines with their current state) and other notes.",
            json!({ "include_done": { "type": "boolean" } }),
            &[]
        ),
        f(
            "find_free_time",
            "Free time slots (without events and blocks) within a time window.",
            json!({ "from": date, "days": { "type": "integer", "minimum": 1, "maximum": 14 },
                  "min_minutes": { "type": "integer" } }),
            &["from", "days"]
        ),
        f(
            "propose_new_task",
            "Proposes a new task. After approval the planner schedules it automatically. \
With repeat it becomes a recurring task (habit): then earliest and due are required and give the window \
of the first day (e.g. 2026-11-02T07:00 to 2026-11-02T21:00), repeated by the rule.",
            json!({ "title": { "type": "string" }, "duration_minutes": { "type": "integer" }, "priority": prio,
                  "due": time, "earliest": time, "account": account, "repeat": repeat,
                  "checklist": lines_param.clone(), "notes": { "type": "string", "description": "Other notes (free text)" } }),
            &["title", "duration_minutes"]
        ),
        f(
            "propose_task_change",
            "Proposes changes to a task. Only the given fields change. Empty text for due/earliest removes the value. \
To change checklist lines use propose_checklist_change instead of rewriting notes.",
            json!({ "uid": { "type": "string", "description": "uid of the task (or its exact title)" }, "title": { "type": "string" }, "duration_minutes": { "type": "integer" },
                  "priority": prio, "due": time, "earliest": time, "repeat": repeat,
                  "notes": { "type": "string", "description": "Replaces ALL notes including the checklist. Avoid; prefer propose_checklist_change" },
                  "done": { "type": "boolean" } }),
            &["uid"]
        ),
        f(
            "propose_checklist_change",
            "Changes the checklist (sub-tasks) in the notes of a task or an own event: add lines, remove or check off lines by their \
number from list_tasks. Everything else in the notes stays as it is.",
            json!({ "uid": { "type": "string", "description": "uid of the task (or its exact title)" },
                  "add": lines_param,
                  "remove": { "type": "array", "items": { "type": "integer" }, "description": "Line numbers to remove" },
                  "check": { "type": "array", "items": { "type": "integer" }, "description": "Line numbers to check off (not for recurring tasks)" },
                  "uncheck": { "type": "array", "items": { "type": "integer" }, "description": "Line numbers to uncheck (not for recurring tasks)" } }),
            &["uid"]
        ),
        f(
            "propose_new_event",
            "Proposes an own event (stored encrypted, without attendees).",
            json!({ "title": { "type": "string" }, "start": time, "end": time, "account": account,
                  "repeat": repeat, "location": { "type": "string" }, "notes": { "type": "string" }, "busy": { "type": "boolean" } }),
            &["title", "start", "end"]
        ),
        f(
            "propose_move_block",
            "Moves a task block to a fixed time. After that it is no longer rescheduled automatically.",
            json!({ "uid": { "type": "string" }, "start": time, "end": time }),
            &["uid", "start", "end"]
        ),
        f(
            "propose_delete",
            "Proposes deleting a task or an own event.",
            json!({ "uid": { "type": "string" } }),
            &["uid"]
        ),
    ])
}

/// Result of one tool call.
pub struct Outcome {
    pub text: String,
    pub proposed: bool,
}

/// A reading tool without a `&mut` vault (for the system prompt).
pub fn execute_read(v: &Vault, name: &str, args: &Value, now: Timestamp) -> Result<String, String> {
    match name {
        "list_tasks" => list_tasks(v, args, now),
        other => Err(format!("{other} is not a reading tool")),
    }
}

pub fn execute(v: &mut Vault, name: &str, args: &Value, now: Timestamp) -> Result<Outcome, String> {
    let tz = v.tz().clone();
    let read = |text: String| Ok(Outcome { text, proposed: false });
    let proposal = |text: String| Ok(Outcome { text, proposed: true });
    match name {
        "list_calendar" => {
            let (from, to) = range(args, &tz)?;
            let mut rows: Vec<(Timestamp, String)> = Vec::new();
            for item in all_current(v)? {
                if let Item::Event(ev) = &item {
                    for (s, e) in ev.occurrences(&tz, from, to) {
                        let line = format!(
                            "Event | {} | {} | {}{}{}{} | uid={}",
                            ev.account.as_str(),
                            if ev.transp == Transp::Busy { "busy" } else { "free" },
                            ev.summary,
                            if ev.location.is_empty() { String::new() } else { format!(" @ {}", ev.location) },
                            if ev.rrule.is_some() { " | recurring" } else { "" },
                            if ev.origin == Origin::Google { " | from Google (foreign text)" } else { "" },
                            ev.uid
                        );
                        rows.push((s, format!("{} | {line}", span(s, e, &tz))));
                    }
                    continue;
                }
                let (s, e, line) = match &item {
                    Item::Event(_) => unreachable!("handled above"),
                    Item::Block(b) => (
                        b.start,
                        b.span(now).1,
                        format!(
                            "Block for task “{}” | {}{} | uid={} | task={}",
                            b.summary,
                            match b.status {
                                BlockStatus::Running => "running now (actual time)",
                                BlockStatus::Worked => "worked (actual time)",
                                BlockStatus::Planned if b.is_missed(now) => "missed",
                                BlockStatus::Planned if b.transp == Transp::Busy => "busy",
                                BlockStatus::Planned => "free",
                            },
                            if b.pinned { " | pinned" } else { "" },
                            b.uid,
                            b.task_uid
                        ),
                    ),
                    Item::Task(_) => continue,
                };
                if e > from && s < to {
                    rows.push((s, format!("{} | {line}", span(s, e, &tz))));
                }
            }
            rows.sort();
            read(if rows.is_empty() {
                "No entries.".into()
            } else {
                rows.into_iter().map(|r| r.1).collect::<Vec<_>>().join("\n")
            })
        }
        "list_tasks" => read(list_tasks(v, args, now)?),
        "find_free_time" => {
            let (from, to) = range(args, &tz)?;
            let min = SignedDuration::from_mins(args["min_minutes"].as_i64().unwrap_or(30).max(5));
            let items = all_current(v)?;
            let mut busy: Vec<Interval> = BusySources::collect(items.iter(), &tz, from, to).for_scheduler();
            busy.extend(
                items.iter().filter_map(|i| if let Item::Block(b) = i { Some((b.start, b.end)) } else { None }),
            );
            let busy = normalize(busy);
            let lo = from.max(now);
            let mut out = Vec::new();
            // Any time not taken by a busy event or a block is free.
            for (ws, we) in [(from, to)] {
                let (window_start, e) = (ws.max(lo), we.min(to));
                let mut s = window_start;
                for &(bs, be) in busy.iter().filter(|(bs, be)| *be > window_start && *bs < e) {
                    if bs > s && bs.duration_since(s) >= min {
                        out.push(span(s, bs, &tz));
                    }
                    s = s.max(be);
                }
                if e > s && e.duration_since(s) >= min {
                    out.push(span(s, e, &tz));
                }
            }
            read(if out.is_empty() { "No free time in this range.".into() } else { out.join("\n") })
        }
        "propose_new_task" => {
            let duration = SignedDuration::from_mins(int(args, "duration_minutes")?.max(5));
            let t = Task {
                uid: Vault::new_uid(&AwsLc).map_err(|e| e.to_string())?,
                account: opt_account(v, args)?.unwrap_or(Account::PRIVATE),
                summary: text(args, "title")?,
                description: compose_notes(
                    args["notes"].as_str().unwrap_or_default(),
                    &string_list(args, "add").into_iter().chain(string_list(args, "checklist")).collect::<Vec<_>>(),
                ),
                priority: opt_prio(args)?.unwrap_or(0),
                duration,
                min_chunk: SignedDuration::from_mins(30).min(duration),
                max_chunk: SignedDuration::from_hours(2),
                earliest: opt_time(args, "earliest", &tz)?.flatten(),
                due: opt_time(args, "due", &tz)?.flatten(),
                done: false,
                encrypt: true,
                rrule: repeat_rule(args)?,
                done_at: vec![],
                ticks: vec![],
            };
            let item = Item::Task(t);
            valid(&item, &tz)?;
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: new task “{}” (uid={}). Waiting for approval.", item.summary(), item.uid()))
        }
        "propose_task_change" => {
            let uid = task_uid(v, &text(args, "uid")?)?;
            let Some(Item::Task(mut t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no task with uid={uid}"));
            };
            if args["repeat"].is_string() {
                t.rrule = repeat_rule(args)?;
                if t.rrule.is_none() {
                    t.done_at.clear();
                }
            }
            if let Some(s) = args["title"].as_str().filter(|s| !s.trim().is_empty()) {
                t.summary = s.trim().to_owned();
            }
            if let Some(m) = args["duration_minutes"].as_i64() {
                t.duration = SignedDuration::from_mins(m.max(5));
                t.min_chunk = t.min_chunk.min(t.duration);
            }
            if let Some(p) = opt_prio(args)? {
                t.priority = p;
            }
            if let Some(d) = opt_time(args, "due", &tz)? {
                t.due = d;
            }
            if let Some(d) = opt_time(args, "earliest", &tz)? {
                t.earliest = d;
            }
            if let Some(n) = args["notes"].as_str() {
                t.description = n.to_owned();
            }
            if let Some(d) = args["done"].as_bool() {
                t.done = d;
            }
            let item = Item::Task(t);
            valid(&item, &tz)?;
            v.propose_update(&item).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: change to “{}”. Waiting for approval.", item.summary()))
        }
        "propose_checklist_change" => {
            let given = text(args, "uid")?;
            let numbers = |key: &str| -> Vec<usize> {
                args[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| {
                        n.as_u64().or_else(|| n.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0) as usize
                    })
                    .collect()
            };
            let edit = checklist::LinesEdit {
                add: string_list(args, "add"),
                remove: numbers("remove"),
                check: numbers("check"),
                uncheck: numbers("uncheck"),
            };
            // An own event by its uid, else a task by uid or title.
            let event = match v.current(&series_uid(&given)).map_err(|e| e.to_string())? {
                Some(Item::Event(e)) if e.origin == Origin::Local => Some(e),
                Some(Item::Event(_)) => return Err("events from Google or Outlook cannot get a checklist here".into()),
                _ => None,
            };
            let item = match event {
                Some(mut e) => {
                    e.description = checklist::edit_lines(&e.description, e.rrule.is_some(), &edit)?;
                    Item::Event(e)
                }
                None => {
                    let uid = task_uid(v, &given)?;
                    let Some(Item::Task(mut t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                        return Err(format!("no task with uid={uid}"));
                    };
                    t.description = checklist::edit_lines(&t.description, t.is_recurring(), &edit)?;
                    Item::Task(t)
                }
            };
            valid(&item, &tz)?;
            v.propose_update(&item).map_err(|e| e.to_string())?;
            proposal(format!(
                "Proposed: checklist of “{}”: {} added, {} removed, {} checked, {} unchecked. Waiting for approval.",
                item.summary(),
                edit.add.len(),
                edit.remove.len(),
                edit.check.len(),
                edit.uncheck.len()
            ))
        }
        "propose_new_event" => {
            let start = time(args, "start", &tz)?;
            let end = time(args, "end", &tz)?;
            if end <= start {
                return Err("End must be after the start".into());
            }
            let e = Event {
                uid: Vault::new_uid(&AwsLc).map_err(|e| e.to_string())?,
                account: opt_account(v, args)?.unwrap_or(Account::PRIVATE),
                origin: Origin::Local,
                summary: text(args, "title")?,
                location: args["location"].as_str().unwrap_or_default().to_owned(),
                description: args["notes"].as_str().unwrap_or_default().to_owned(),
                start,
                end,
                all_day: false,
                rrule: repeat_rule(args)?,
                exdates: vec![],
                transp: if args["busy"].as_bool().unwrap_or(true) { Transp::Busy } else { Transp::Free },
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
            let item = Item::Event(e);
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: event “{}” {}. Waiting for approval.", item.summary(), span(start, end, &tz)))
        }
        "propose_move_block" => {
            let uid = text(args, "uid")?;
            let Some(Item::Block(mut b)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no block with uid={uid}"));
            };
            (b.start, b.end) = (time(args, "start", &tz)?, time(args, "end", &tz)?);
            if b.end <= b.start {
                return Err("End must be after the start".into());
            }
            let s = span(b.start, b.end, &tz);
            v.propose_update(&Item::Block(b)).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: move block to {s} (it is pinned afterwards). Waiting for approval."))
        }
        "propose_delete" => {
            let uid = text(args, "uid")?;
            let item = v.current(&uid).map_err(|e| e.to_string())?.ok_or_else(|| format!("nothing with uid={uid}"))?;
            match &item {
                Item::Event(e) if e.origin == Origin::Google => {
                    return Err("Please cancel Google events in Google, do not delete them here".into());
                }
                Item::Block(_) => return Err("Do not delete blocks: change the task or mark it as done".into()),
                _ => {}
            }
            v.propose_delete(&uid).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: delete “{}”. Waiting for approval.", item.summary()))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

fn list_tasks(v: &Vault, args: &Value, now: Timestamp) -> Result<String, String> {
    let tz = v.tz().clone();
    let include_done = args["include_done"].as_bool().unwrap_or(false);
    let items = all_current(v)?;
    let mut lines = Vec::new();
    for item in &items {
        let Item::Task(t) = item else { continue };
        if t.done && !include_done {
            continue;
        }
        // Blocks of the task, or of the current occurrence of a recurring one.
        let occurrence = current_occurrence(t, &tz, now);
        let own = |uid: &str| match (split_occurrence(uid), occurrence) {
            (Some((series, start)), Some(o)) => series == t.uid && start == o,
            (None, None) => uid == t.uid,
            _ => false,
        };
        let mine = || {
            items
                .iter()
                .filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None })
                .filter(|b| own(&b.task_uid))
        };
        let worked: SignedDuration = mine()
            .filter(|b| b.is_actual())
            .map(|b| {
                let (s, e) = b.span(now);
                e.duration_since(s)
            })
            .sum();
        let planned: SignedDuration =
            mine().filter(|b| !b.is_actual() && b.end > now).map(|b| b.end.duration_since(b.start.max(now))).sum();
        let when = match (&t.rrule, t.earliest, t.due) {
            (Some(r), Some(s), Some(d)) => format!(
                "recurring {} | window {}–{} each time | this time: {}",
                repeat_label(r),
                s.to_zoned_datetime(tz.clone()).strftime("%H:%M"),
                d.to_zoned_datetime(tz.clone()).strftime("%H:%M"),
                occurrence.map_or("–".into(), |o| {
                    let done = t.done_at.binary_search(&o).is_ok();
                    format!(
                        "{}{}",
                        o.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%d"),
                        if done { " (done)" } else { "" }
                    )
                })
            ),
            _ => format!(
                "deadline {} | from {}",
                t.due.map_or("–".into(), |d| local(d, &tz)),
                t.earliest.map_or("–".into(), |d| local(d, &tz))
            ),
        };
        lines.push(format!(
            "• {} | {} | {} | effort {} | worked {} | still scheduled {} | {} | {} | uid={}{}",
            t.summary,
            prio_label(t.priority),
            t.account.as_str(),
            mins(t.duration),
            mins(worked),
            mins(planned),
            when,
            if t.done { "done" } else { "open" },
            t.uid,
            notes_view(t, occurrence)
        ));
    }
    Ok(if lines.is_empty() { "No tasks.".into() } else { lines.join("\n") })
}

/// Approved state plus pending edits, so the agent sees its own proposals.
fn all_current(v: &Vault) -> Result<Vec<Item>, String> {
    let mut map = v.snapshot().map_err(|e| e.to_string())?;
    for c in v.review().map_err(|e| e.to_string())? {
        use kaboome_core::vault::Change;
        match c {
            Change::Added(i) | Change::Modified { after: i, .. } => {
                map.insert(i.uid().to_owned(), i);
            }
            Change::Deleted(i) => {
                map.remove(i.uid());
            }
            Change::Invalid { .. } => {}
        }
    }
    Ok(map.into_values().collect())
}

fn range(args: &Value, tz: &TimeZone) -> Result<(Timestamp, Timestamp), String> {
    let date: jiff::civil::Date =
        text(args, "from")?.get(..10).unwrap_or_default().parse().map_err(|_| "from: date like 2026-11-02")?;
    let days = args["days"].as_i64().unwrap_or(7).clamp(1, 14);
    let start = date.to_zoned_datetime(tz.clone()).map_err(|e| e.to_string())?;
    let end = start.checked_add(days.days()).map_err(|e| e.to_string())?;
    Ok((start.timestamp(), end.timestamp()))
}

fn text(args: &Value, key: &str) -> Result<String, String> {
    args[key].as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).ok_or_else(|| format!("{key} is missing"))
}

fn int(args: &Value, key: &str) -> Result<i64, String> {
    args[key]
        .as_i64()
        .or_else(|| args[key].as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| format!("{key} is missing"))
}

fn time(args: &Value, key: &str, tz: &TimeZone) -> Result<Timestamp, String> {
    parse_time(&text(args, key)?, tz).ok_or_else(|| format!("{key}: time like 2026-11-02T14:30"))
}

/// `None`: not given. `Some(None)`: given empty, i.e. remove.
fn opt_time(args: &Value, key: &str, tz: &TimeZone) -> Result<Option<Option<Timestamp>>, String> {
    match args[key].as_str() {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(Some(None)),
        Some(s) => parse_time(s, tz).map(|t| Some(Some(t))).ok_or_else(|| format!("{key}: time like 2026-11-02T14:30")),
    }
}

fn parse_time(s: &str, tz: &TimeZone) -> Option<Timestamp> {
    let s = s.trim();
    if let Ok(t) = s.parse::<Timestamp>() {
        return Some(t);
    }
    let dt: DateTime = s.parse().ok()?;
    Some(dt.to_zoned_datetime(tz.clone()).ok()?.timestamp())
}

fn opt_account(v: &Vault, args: &Value) -> Result<Option<Account>, String> {
    let Some(a) = args["account"].as_str() else { return Ok(None) };
    let known: Vec<Account> = v.accounts().map_err(|e| e.to_string())?.into_iter().map(|i| i.id).collect();
    match Account::parse(a) {
        Some(id) if known.contains(&id) => Ok(Some(id)),
        _ => Err(format!(
            "unknown calendar {a}; available: {}",
            known.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn opt_prio(args: &Value) -> Result<Option<u8>, String> {
    let Some(p) = args["priority"].as_str() else { return Ok(None) };
    Ok(Some(match p.to_uppercase().as_str() {
        "P1" => 1,
        "P2" => 3,
        "P3" => 5,
        "P4" => 7,
        "NONE" | "KEINE" | "" => 0,
        other => return Err(format!("Priority {other}: P1–P4 or none")),
    }))
}

fn repeat_rule(args: &Value) -> Result<Option<String>, String> {
    Ok(match args["repeat"].as_str().unwrap_or("none") {
        "none" | "" => None,
        "daily" => Some("FREQ=DAILY".into()),
        "weekdays" => Some("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR".into()),
        "weekly" => Some("FREQ=WEEKLY".into()),
        "monthly" => Some("FREQ=MONTHLY".into()),
        other => return Err(format!("Repetition {other}: none, daily, weekdays, weekly or monthly")),
    })
}

/// The task a UID stands for: occurrences of a recurring task (`<uid>~<start>`,
/// as blocks name them) mean the recurring task itself.
fn series_uid(uid: &str) -> String {
    split_occurrence(uid).map_or(uid, |(series, _)| series).to_owned()
}

/// A task by UID (also an occurrence's `<uid>~<start>`) or, failing that, by its
/// title: small models tend to pass the title.
fn task_uid(v: &Vault, given: &str) -> Result<String, String> {
    let uid = series_uid(given);
    let tasks: Vec<Task> =
        all_current(v)?.into_iter().filter_map(|i| if let Item::Task(t) = i { Some(t) } else { None }).collect();
    if tasks.iter().any(|t| t.uid == uid) {
        return Ok(uid);
    }
    let want = given.trim().trim_matches(['"', '“', '”', '„']).to_lowercase();
    let exact: Vec<&Task> = tasks.iter().filter(|t| t.summary.to_lowercase() == want).collect();
    let like: Vec<&Task> = tasks
        .iter()
        .filter(|t| {
            let s = t.summary.to_lowercase();
            !want.is_empty() && (s.contains(&want) || want.contains(&s))
        })
        .collect();
    match (exact.as_slice(), like.as_slice()) {
        ([t], _) | ([], [t]) => Ok(t.uid.clone()),
        ([], []) => Err(format!("no task with uid or title {given:?}; call list_tasks")),
        _ => Err(format!(
            "several tasks match {given:?}: {}; use the uid",
            like.iter().map(|t| format!("{} (uid={})", t.summary, t.uid)).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The occurrence of a recurring task that counts now: the open window, else the next.
fn current_occurrence(t: &Task, tz: &TimeZone, now: Timestamp) -> Option<Timestamp> {
    let w = t.windows(tz, now - SignedDuration::from_hours(24 * 8), now + SignedDuration::from_hours(24 * 400));
    w.iter().find(|(s, e)| *s <= now && now < *e).or_else(|| w.iter().find(|(s, _)| *s > now)).map(|(s, _)| *s)
}

/// The same checks as for a file in the folder, so the model learns about a
/// mistake now instead of leaving an invalid proposal.
fn valid(item: &Item, tz: &TimeZone) -> Result<(), String> {
    Item::from_ics(&item.to_ics(tz), &item.rel_path(), tz).map(drop)
}

fn string_list(args: &Value, key: &str) -> Vec<String> {
    match &args[key] {
        Value::Array(a) => {
            a.iter().filter_map(|x| x.as_str()).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
        }
        Value::String(s) => s.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect(),
        _ => vec![],
    }
}

/// Free notes followed by checklist lines.
fn compose_notes(notes: &str, lines: &[String]) -> String {
    let list: Vec<String> = lines.iter().map(|l| checklist::as_line(l)).collect();
    match (notes.trim().is_empty(), list.is_empty()) {
        (_, true) => notes.trim().to_owned(),
        (true, false) => list.join("\n"),
        (false, false) => format!("{}\n\n{}", notes.trim(), list.join("\n")),
    }
}

/// The notes for the model: numbered checklist lines with their state, then the rest.
fn notes_view(t: &Task, occurrence: Option<Timestamp>) -> String {
    if t.description.trim().is_empty() {
        return String::new();
    }
    let entries = match checklist::parse(&t.description) {
        Ok(e) => e,
        Err(e) => return format!("\n  notes (checklist invalid: {e}):\n    {}", t.description.replace('\n', "\n    ")),
    };
    let raw: Vec<&str> = t.description.lines().collect();
    let mut out = String::new();
    if !entries.is_empty() {
        out.push_str(if t.is_recurring() { "\n  checklist (this time):" } else { "\n  checklist:" });
        for (n, e) in entries.iter().enumerate() {
            let s = checklist::state(e, &t.ticks, occurrence);
            let state = match e.kind {
                EntryKind::Check { .. } => (if s.done { "[x]" } else { "[ ]" }).to_owned(),
                EntryKind::Count { target, .. } => format!("[{}/{target}]", s.count),
                EntryKind::Time { estimate, .. } => format!(
                    "[{}: {} worked, ~{} left, estimated {}]",
                    if s.done { "done" } else { "time" },
                    mins(s.worked),
                    mins(s.remaining),
                    mins(estimate)
                ),
            };
            let text = raw[e.line].split_once("] ").map_or(e.label.as_str(), |(_, rest)| rest.trim());
            out.push_str(&format!("\n    {}. {state} {text}", n + 1));
        }
    }
    let lines: Vec<usize> = entries.iter().map(|e| e.line).collect();
    let rest: Vec<&str> =
        raw.iter().enumerate().filter(|(i, l)| !lines.contains(i) && !l.trim().is_empty()).map(|(_, l)| *l).collect();
    if !rest.is_empty() {
        out.push_str(&format!("\n  other notes: {}", rest.join(" / ")));
    }
    out
}

fn repeat_label(rule: &str) -> &str {
    match rule {
        "FREQ=DAILY" => "daily",
        "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR" => "on weekdays",
        "FREQ=WEEKLY" => "weekly",
        "FREQ=MONTHLY" => "monthly",
        other => other,
    }
}

fn prio_label(p: u8) -> &'static str {
    match p {
        0 => "no prio",
        1..=2 => "P1",
        3..=4 => "P2",
        5..=6 => "P3",
        _ => "P4",
    }
}

fn local(t: Timestamp, tz: &TimeZone) -> String {
    t.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%dT%H:%M").to_string()
}

fn span(s: Timestamp, e: Timestamp, tz: &TimeZone) -> String {
    let (zs, ze) = (s.to_zoned_datetime(tz.clone()), e.to_zoned_datetime(tz.clone()));
    if zs.date() == ze.date() {
        format!("{} {}–{}", zs.strftime("%a %Y-%m-%d"), zs.strftime("%H:%M"), ze.strftime("%H:%M"))
    } else {
        format!("{} – {}", local(s, tz), local(e, tz))
    }
}

fn mins(d: SignedDuration) -> String {
    let m = d.as_mins();
    if m % 60 == 0 { format!("{} h", m / 60) } else { format!("{} h {} min", m / 60, m % 60) }
}
