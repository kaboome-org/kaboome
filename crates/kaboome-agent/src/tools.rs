//! The agent's tools. Reading tools return compact text lines; proposing tools
//! only write into `data/`, so every change waits for review. There is no tool to
//! approve, to switch off encryption, or to reach the network.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use kaboome_core::crypto::AwsLc;
use kaboome_core::model::{Account, BlockStatus, Event, Item, Origin, Task, Transp};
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
    json!([
        f(
            "list_calendar",
            "Events and scheduled task blocks in a time range.",
            json!({ "from": date, "days": { "type": "integer", "minimum": 1, "maximum": 14 } }),
            &["from", "days"]
        ),
        f(
            "list_tasks",
            "All tasks with effort, priority, deadline and how much of them is scheduled.",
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
            "Proposes a new task. After approval the planner schedules it automatically.",
            json!({ "title": { "type": "string" }, "duration_minutes": { "type": "integer" }, "priority": prio,
                  "due": time, "earliest": time, "account": account, "notes": { "type": "string" } }),
            &["title", "duration_minutes"]
        ),
        f(
            "propose_task_change",
            "Proposes changes to a task. Only the given fields change. Empty text for due/earliest removes the value.",
            json!({ "uid": { "type": "string" }, "title": { "type": "string" }, "duration_minutes": { "type": "integer" },
                  "priority": prio, "due": time, "earliest": time, "notes": { "type": "string" },
                  "done": { "type": "boolean" } }),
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
        "list_tasks" => {
            let include_done = args["include_done"].as_bool().unwrap_or(false);
            let items = all_current(v)?;
            let mut lines = Vec::new();
            for item in &items {
                let Item::Task(t) = item else { continue };
                if t.done && !include_done {
                    continue;
                }
                let mine = || {
                    items.iter().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).filter(|b| b.task_uid == t.uid)
                };
                let worked: SignedDuration = mine()
                    .filter(|b| b.is_actual())
                    .map(|b| {
                        let (s, e) = b.span(now);
                        e.duration_since(s)
                    })
                    .sum();
                let planned: SignedDuration = mine()
                    .filter(|b| !b.is_actual() && b.end > now)
                    .map(|b| b.end.duration_since(b.start.max(now)))
                    .sum();
                lines.push(format!(
                    "{} | {} | {} | effort {} | worked {} | still scheduled {} | deadline {} | from {} | {}{} | uid={}",
                    t.summary,
                    prio_label(t.priority),
                    t.account.as_str(),
                    mins(t.duration),
                    mins(worked),
                    mins(planned),
                    t.due.map_or("–".into(), |d| local(d, &tz)),
                    t.earliest.map_or("–".into(), |d| local(d, &tz)),
                    if t.done { "done" } else { "open" },
                    if t.description.is_empty() { String::new() } else { format!(" | notes: {}", t.description) },
                    t.uid
                ));
            }
            read(if lines.is_empty() { "No tasks.".into() } else { lines.join("\n") })
        }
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
                description: args["notes"].as_str().unwrap_or_default().to_owned(),
                priority: opt_prio(args)?.unwrap_or(0),
                duration,
                min_chunk: SignedDuration::from_mins(30).min(duration),
                max_chunk: SignedDuration::from_hours(2),
                earliest: opt_time(args, "earliest", &tz)?.flatten(),
                due: opt_time(args, "due", &tz)?.flatten(),
                done: false,
                encrypt: true,
            };
            let item = Item::Task(t);
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(format!(
                "Proposed: new task “{}” (uid={}). Waiting for approval.",
                item.summary(),
                item.uid()
            ))
        }
        "propose_task_change" => {
            let uid = text(args, "uid")?;
            let Some(Item::Task(mut t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no task with uid={uid}"));
            };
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
            v.propose_update(&item).map_err(|e| e.to_string())?;
            proposal(format!("Proposed: change to “{}”. Waiting for approval.", item.summary()))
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
                done: vec![],
            };
            let item = Item::Event(e);
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(format!(
                "Proposed: event “{}” {}. Waiting for approval.",
                item.summary(),
                span(start, end, &tz)
            ))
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
    let start = date.to_zoned(tz.clone()).map_err(|e| e.to_string())?;
    let end = start.checked_add(days.days()).map_err(|e| e.to_string())?;
    Ok((start.timestamp(), end.timestamp()))
}

fn text(args: &Value, key: &str) -> Result<String, String> {
    args[key].as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).ok_or_else(|| format!("{key} is missing"))
}

fn int(args: &Value, key: &str) -> Result<i64, String> {
    args[key].as_i64().or_else(|| args[key].as_str().and_then(|s| s.parse().ok())).ok_or_else(|| format!("{key} is missing"))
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
    Some(dt.to_zoned(tz.clone()).ok()?.timestamp())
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
    t.to_zoned(tz.clone()).strftime("%Y-%m-%dT%H:%M").to_string()
}

fn span(s: Timestamp, e: Timestamp, tz: &TimeZone) -> String {
    let (zs, ze) = (s.to_zoned(tz.clone()), e.to_zoned(tz.clone()));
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
