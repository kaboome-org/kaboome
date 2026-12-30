//! The agent's tools. Reading tools return compact text lines; proposing tools
//! only write into `data/`, so every change waits for review. There is no tool to
//! approve, to switch off encryption, or to reach the network.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use kaboome_core::checklist::{self, EntryKind};
use kaboome_core::crypto::AwsLc;
use kaboome_core::model::{
    Account, Block, BlockStatus, Event, Item, Origin, Rule, State, Task, Transp, parse_duration, split_occurrence,
};
use kaboome_core::schedule::{self, BusySources, Interval, NoticeKind, day_of, day_start, normalize};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

/// The tools an MCP client gets (`mcp::Server`): these only read …
pub const READING: &[&str] = &[
    "list_calendar",
    "list_tasks",
    "find_free_time",
    "list_states",
    "task_history",
    "review_yesterday",
    "read_context",
];

/// … and these write a pending change into `data/`, which waits for the review.
/// Not offered to a client at all: `remember`, which writes without a review into a
/// file the assistant reads in every chat, and `search_chats` and `read_chat`, because
/// those conversations may have been meant for the local model only. A new tool is in
/// neither list until somebody decides.
pub const PROPOSING: &[&str] = &[
    "propose_new_task",
    "propose_task_change",
    "propose_checklist_change",
    "propose_new_event",
    "propose_move_block",
    "propose_delete",
    "propose_split_task",
    "propose_log_work",
    "propose_state",
    "propose_decline_events",
];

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
    let day = json!({ "type": "string", "description": "The day to commit the task to, e.g. 2026-11-02; empty takes it back to the list. Only when the user wants it" });
    let category =
        json!({ "type": "string", "description": "Category in the task list, e.g. Household, Work, Errands" });
    let account = json!({ "type": "string", "description": "Calendar ID (see system prompt), default: private" });
    let repeat = json!({ "type": "string", "enum": ["none", "daily", "weekdays", "weekly", "monthly"],
                         "description": "Repetition: daily, weekdays (Mon–Fri), weekly, monthly" });
    let goal = json!({ "type": "integer", "minimum": 0, "maximum": 6,
                       "description": "Recurring tasks: enough on this many days of a week, whichever they are (e.g. 3). 0 = every time" });
    let prio = json!({ "type": "string", "enum": ["P1", "P2", "P3", "P4", "none"], "description": "P1 = critical … P4 = low" });
    let lines_param = json!({ "type": "array", "items": { "type": "string" },
        "description": "Checklist lines. Plain text becomes a check box. Or write the box yourself: \
'[0/8] Glass of water' (counter), '[0/2h] Draft' (time estimate). Reminders at the end: \
⏰90m (every 90 min without a check), ⏰18:00 (recurring tasks only), ⏰3@10:00 (counter target), ⏰-2dT09:00 (before the deadline)" });
    json!([
        f(
            "list_calendar",
            "Events, reserved focus time and the time actually worked in a time range.",
            json!({ "from": date, "days": { "type": "integer", "minimum": 1, "maximum": 14 } }),
            &["from", "days"]
        ),
        f(
            "list_tasks",
            "All open tasks with category, the day the user committed them to, effort, time worked, priority, \
deadline, repetition, and their checklist (numbered lines with their current state) and other notes.",
            json!({ "include_done": { "type": "boolean" } }),
            &[]
        ),
        f(
            "find_free_time",
            "Free time slots (without busy events, focus time and worked time) within a time window. Any time of day: \
hours the user set for focus time do not limit it, so check them before suggesting a slot for focus work.",
            json!({ "from": date, "days": { "type": "integer", "minimum": 1, "maximum": 14 },
                  "min_minutes": { "type": "integer" } }),
            &["from", "days"]
        ),
        f(
            "propose_new_task",
            "Proposes a new task. After approval it lands in the task list; the user commits it to a day \
(you may suggest one with `day`). With repeat it becomes a recurring task (habit): then earliest and due are \
required and give the window of the first day (e.g. 2026-11-02T07:00 to 2026-11-02T21:00), repeated by the rule.",
            json!({ "title": { "type": "string" }, "duration_minutes": { "type": "integer" }, "priority": prio,
                  "due": time, "earliest": time, "account": account, "repeat": repeat, "days_per_week": goal.clone(),
                  "day": day.clone(), "category": category.clone(),
                  "checklist": lines_param.clone(), "notes": { "type": "string", "description": "Other notes (free text)" } }),
            &["title", "duration_minutes"]
        ),
        f(
            "propose_task_change",
            "Proposes changes to a task. Only the given fields change. Empty text for due/earliest removes the value. \
To change checklist lines use propose_checklist_change instead of rewriting notes.",
            json!({ "uid": { "type": "string", "description": "uid of the task (or its exact title)" }, "title": { "type": "string" }, "duration_minutes": { "type": "integer" },
                  "priority": prio, "due": time, "earliest": time, "repeat": repeat, "days_per_week": goal, "day": day, "category": category,
                  "notes": { "type": "string", "description": "Replaces ALL notes including the checklist. Avoid; prefer propose_checklist_change" },
                  "done": { "type": "boolean", "description": "Recurring tasks only: checks off (or, with false, opens) one day, today or the one in the uid" } }),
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
            "Moves a block of focus time to a fixed time. After that it is no longer moved automatically.",
            json!({ "uid": { "type": "string" }, "start": time, "end": time }),
            &["uid", "start", "end"]
        ),
        f(
            "propose_delete",
            "Proposes deleting a task, an own event or a state.",
            json!({ "uid": { "type": "string" } }),
            &["uid"]
        ),
        f(
            "propose_split_task",
            "Proposes replacing a task by smaller steps (when it keeps not happening, or is too big to start). \
The steps keep calendar, category and deadline; the user commits them to days again.",
            json!({ "uid": { "type": "string", "description": "uid of the task (or its exact title)" },
                  "steps": { "type": "array", "items": { "type": "object", "properties": {
                      "title": { "type": "string" }, "duration_minutes": { "type": "integer" } },
                      "required": ["title", "duration_minutes"] } } }),
            &["uid", "steps"]
        ),
        f(
            "propose_log_work",
            "Proposes logging work on a task after the fact (it happened, but was not tracked). \
With done the task is finished afterwards and disappears from the list; of a recurring task only that day.",
            json!({ "uid": { "type": "string", "description": "uid of the task (or its exact title)" },
                  "start": time, "end": time, "done": { "type": "boolean" } }),
            &["uid", "start", "end"]
        ),
        f(
            "list_states",
            "The user's states (sick, away, looking after the kids …) with their period and rules.",
            json!({}),
            &[]
        ),
        f(
            "propose_state",
            "Proposes a new state, or a change to one (with uid). Rules say what changes while it lasts: \
'pause=<task uid or title>' leaves out a recurring task, 'effort=<task uid or title>/30m' gives it another effort, \
'nofocus' reserves no focus time, 'focusmax=2h' at most this much focus time per day, \
'focushours=MO,TU,WE,TH,FR/09:00-17:00' keeps focus time to these hours. Learn the rules from \
what the user tells you (\"when I am sick I skip the workout\"). A state can repeat like an event \
(e.g. kids at home every Wednesday afternoon): then start and end give the first occurrence.",
            json!({ "uid": { "type": "string", "description": "Only to change an existing state" },
                  "title": { "type": "string", "description": "e.g. Sick, Away, Kids at home" },
                  "start": time, "end": { "type": "string", "description": "Local time; empty: until further notice" },
                  "repeat": repeat,
                  "rules": { "type": "array", "items": { "type": "string" } },
                  "notes": { "type": "string" } }),
            &["title", "start"]
        ),
        f(
            "task_history",
            "What really happened: work logged per title over the last days (how often, how long, last time). \
Use it to learn how often things come up (groceries, chores) and how long they really take.",
            json!({ "days": { "type": "integer", "minimum": 1, "maximum": 365 } }),
            &[]
        ),
        f(
            "review_yesterday",
            "Follow-up on the past days: tasks committed to a day that is over and not done, focus time that \
passed without work, and what was worked on.",
            json!({ "days": { "type": "integer", "minimum": 1, "maximum": 14, "description": "How many past days, default 1" } }),
            &[]
        ),
        f(
            "read_context",
            "The user's context files in the folder (data/context/: event calendars as notes, school holidays, \
what you learned before …).",
            json!({}),
            &[]
        ),
        f(
            "propose_decline_events",
            "Proposes declining every invitation from other people from one day to another (both included), e.g. \
\"decline everything during my vacation\": find the vacation first (list_states, list_calendar, ask if unclear). \
Each one lands in the review; nothing is declined before the user approves. Optionally only one calendar, or \
only invitations whose title contains some text. The user's own events are not touched (propose_delete).",
            json!({ "from": date, "to": date, "account": account,
                  "title_contains": { "type": "string" } }),
            &["from", "to"]
        ),
        f(
            "search_chats",
            "Searches earlier conversations with the user (newest first): what they said, decided or asked \
for before. Without query: the latest chats.",
            json!({ "query": { "type": "string", "description": "Words that must all occur" },
                  "limit": { "type": "integer", "minimum": 1, "maximum": 20 } }),
            &[]
        ),
        f(
            "read_chat",
            "What was said in an earlier conversation (id from search_chats).",
            json!({ "id": { "type": "string" } }),
            &["id"]
        ),
        f(
            "remember",
            "Writes something you learned about the user into data/context/learned.md (a plain file the user \
can read and correct), e.g. 'Groceries: about every 4 days' or 'Laundry takes 2 h, not 1 h'. One fact per call; \
only what the user said or what task_history shows.",
            json!({ "fact": { "type": "string" } }),
            &["fact"]
        ),
    ])
}

/// Result of one tool call.
pub struct Outcome {
    pub text: String,
    /// The items it proposed something for: the keys of the changes in the review.
    pub proposals: Vec<String>,
}

/// A reading tool without a `&mut` vault (for the system prompt).
pub fn execute_read(v: &Vault, name: &str, args: &Value, now: Timestamp) -> Result<String, String> {
    match name {
        "list_tasks" => list_tasks(v, args, now),
        "list_states" => list_states(v, now),
        "task_history" => task_history(v, args, now),
        "review_yesterday" => review_yesterday(v, args, now),
        "read_context" => Ok(read_context(v, usize::MAX, true)),
        "search_chats" => {
            let limit = args["limit"].as_u64().unwrap_or(8).clamp(1, 20) as usize;
            let found = crate::chats::search(v, args["query"].as_str().unwrap_or_default(), limit);
            let tz = v.tz().clone();
            Ok(if found.is_empty() {
                "No chats found.".into()
            } else {
                found
                    .iter()
                    .map(|c| format!("• {} | {} | {} | id={}", local(c.updated, &tz), c.title, c.snippet, c.id))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        "read_chat" => Ok(crate::chats::transcript(&crate::chats::load(v, &text(args, "id")?)?, 12 * 1024)),
        other => Err(format!("{other} is not a reading tool")),
    }
}

pub fn execute(v: &mut Vault, name: &str, args: &Value, now: Timestamp) -> Result<Outcome, String> {
    let tz = v.tz().clone();
    let read = |text: String| Ok(Outcome { text, proposals: vec![] });
    let proposal = |uids: Vec<String>, text: String| Ok(Outcome { text, proposals: uids });
    match name {
        "list_calendar" => {
            let (from, to) = range(args, &tz)?;
            let mut rows: Vec<(Timestamp, String)> = Vec::new();
            for item in all_current(v)? {
                if let Item::Event(ev) = &item {
                    for (s, e) in ev.occurrences(&tz, from, to) {
                        let line = format!(
                            "Event | {} | {} | {}{}{}{}{} | uid={}",
                            ev.account.as_str(),
                            if ev.transp == Transp::Busy { "busy" } else { "free" },
                            ev.summary,
                            if ev.location.is_empty() { String::new() } else { format!(" @ {}", ev.location) },
                            if ev.rrule.is_some() { " | recurring" } else { "" },
                            if ev.fixed { " | time fixed, do not move" } else { "" },
                            if ev.origin == Origin::Google {
                                " | from Google (foreign text)"
                            } else if ev.uid.starts_with("invite-") {
                                " | imported invitation (foreign text)"
                            } else {
                                ""
                            },
                            ev.uid
                        );
                        rows.push((s, format!("{} | {line}", span(s, e, &tz))));
                    }
                    continue;
                }
                let (s, e, line) = match &item {
                    Item::Event(_) => unreachable!("handled above"),
                    Item::Block(b) if b.is_focus() => (
                        b.start,
                        b.end,
                        format!(
                            "Focus time | {}{} | uid={}",
                            if b.is_missed(now) {
                                "passed"
                            } else if b.transp == Transp::Busy {
                                "busy (deadline pressure)"
                            } else {
                                "free"
                            },
                            if b.pinned { " | pinned" } else { "" },
                            b.uid,
                        ),
                    ),
                    Item::Block(b) => (
                        b.start,
                        b.span(now).1,
                        format!(
                            "Worked on “{}” | {} | uid={}{}",
                            b.summary,
                            if b.status == BlockStatus::Running { "running now" } else { "done" },
                            b.uid,
                            b.task_uid.as_deref().map(|t| format!(" | task={t}")).unwrap_or_default()
                        ),
                    ),
                    Item::Task(_) | Item::State(_) => continue,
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
        "list_tasks" | "list_states" | "task_history" | "review_yesterday" | "read_context" | "search_chats"
        | "read_chat" => {
            read(execute_read(v, name, args, now)?)
        }
        "remember" => {
            let fact = text(args, "fact")?.replace(['\n', '\r'], " ");
            let dir = v.data_dir().join("context");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(LEARNED);
            let mut body = std::fs::read_to_string(&path).unwrap_or_else(|_| {
                "# What the assistant learned\n\nCorrect or delete lines freely; the assistant reads this file.\n\n"
                    .into()
            });
            if body.lines().any(|l| l.trim_start_matches("- ").split_once(": ").is_some_and(|(_, f)| f == fact)) {
                return read("Already noted.".into());
            }
            body.push_str(&format!("- {}: {fact}\n", day_of(now, &tz)));
            std::fs::write(&path, body).map_err(|e| e.to_string())?;
            read(format!("Noted in data/context/{LEARNED}."))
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
            let rrule = repeat_rule(args)?;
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
                earliest: opt_time(args, "earliest", &tz)?.flatten(),
                due: opt_time(args, "due", &tz)?.flatten(),
                day: opt_day(args)?.flatten(),
                block: None,
                category: args["category"].as_str().unwrap_or_default().trim().to_owned(),
                by: None,
                done: false,
                encrypt: true,
                goal: opt_goal(args, rrule.as_deref())?.flatten(),
                rrule,
                done_at: vec![],
                moved: vec![],
                ticks: vec![],
            };
            let item = Item::Task(t);
            valid(&item, &tz)?;
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(
                vec![item.uid().into()],
                format!("Proposed: new task “{}” (uid={}). Waiting for approval.", item.summary(), item.uid()),
            )
        }
        "propose_task_change" => {
            let uid = task_uid(v, &text(args, "uid")?)?;
            let Some(Item::Task(mut t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no task with uid={uid}"));
            };
            if args["repeat"].is_string() {
                t.rrule = repeat_rule(args)?;
                if t.rrule.is_none() {
                    t.goal = None;
                    t.done_at.clear();
                    t.moved.clear();
                }
                t.goal = kaboome_core::goal::sensible(t.goal, t.rrule.as_deref());
            }
            if let Some(g) = opt_goal(args, t.rrule.as_deref())? {
                t.goal = g;
            }
            if let Some(s) = args["title"].as_str().filter(|s| !s.trim().is_empty()) {
                t.summary = s.trim().to_owned();
            }
            if let Some(m) = args["duration_minutes"].as_i64() {
                t.duration = SignedDuration::from_mins(m.max(5));
            }
            if let Some(d) = opt_day(args)? {
                if t.is_recurring() && d.is_some() {
                    return Err("recurring tasks belong to their days already".into());
                }
                if d != t.day {
                    t.block = None;
                }
                t.day = d;
            }
            if let Some(c) = args["category"].as_str() {
                t.category = c.trim().to_owned();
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
            let mut day = String::new();
            if let Some(d) = args["done"].as_bool() {
                if t.is_recurring() {
                    // One of its days, never all of it.
                    let start = match split_occurrence(args["uid"].as_str().unwrap_or_default().trim()) {
                        // The time in it may be wrong: then the day it falls on.
                        Some((_, at)) if !t.has_occurrence(at, &tz) => t.day_meant(&tz, at, at)?,
                        Some((_, at)) => at,
                        None => t.day_meant(&tz, now, now)?,
                    };
                    t.set_done_at(start, d);
                    let state = if d { "done" } else { "not done" };
                    day = format!(", {state} on {}", t.date_of(start, &tz).strftime("%a %Y-%m-%d"));
                } else if d {
                    return Err(
                        "to finish a task, use propose_delete (done tasks disappear) or propose_log_work with done"
                            .into(),
                    );
                } else {
                    t.done = false;
                }
            }
            let item = Item::Task(t);
            valid(&item, &tz)?;
            v.propose_update(&item).map_err(|e| e.to_string())?;
            proposal(
                vec![item.uid().into()],
                format!("Proposed: change to “{}”{day}. Waiting for approval.", item.summary()),
            )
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
            proposal(
                vec![item.uid().into()],
                format!(
                    "Proposed: checklist of “{}”: {} added, {} removed, {} checked, {} unchecked. Waiting for approval.",
                    item.summary(),
                    edit.add.len(),
                    edit.remove.len(),
                    edit.check.len(),
                    edit.uncheck.len()
                ),
            )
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
                dial_in: Default::default(),
                link: None,
                editable: true,
                invited: false,
                ticks: vec![],
                done: vec![],
                also: vec![],
                released: vec![],
                invite: kaboome_core::model::Invite::Private,
                host: None,
                fixed: false,
            };
            let item = Item::Event(e);
            v.propose(&item).map_err(|e| e.to_string())?;
            proposal(
                vec![item.uid().into()],
                format!("Proposed: event “{}” {}. Waiting for approval.", item.summary(), span(start, end, &tz)),
            )
        }
        "propose_move_block" => {
            let uid = text(args, "uid")?;
            let mut b = match v.current(&uid).map_err(|e| e.to_string())? {
                Some(Item::Block(b)) => b,
                Some(Item::Event(e)) if e.fixed => {
                    return Err(format!(
                        "The time of “{}” is fixed: the user does not want it moved. Do not propose another time \
for it, also not by deleting it and creating it anew; plan around it.",
                        e.summary
                    ));
                }
                Some(Item::Event(_)) => return Err("events cannot be moved with this tool, only focus time".into()),
                _ => return Err(format!("no block with uid={uid}")),
            };
            if !b.is_focus() {
                return Err("only focus time can be moved; worked time is what happened".into());
            }
            (b.start, b.end) = (time(args, "start", &tz)?, time(args, "end", &tz)?);
            if b.end <= b.start {
                return Err("End must be after the start".into());
            }
            let s = span(b.start, b.end, &tz);
            v.propose_update(&Item::Block(b)).map_err(|e| e.to_string())?;
            proposal(
                vec![uid],
                format!("Proposed: move focus time to {s} (it is pinned afterwards). Waiting for approval."),
            )
        }
        "propose_delete" => {
            let uid = text(args, "uid")?;
            let item = v.current(&uid).map_err(|e| e.to_string())?.ok_or_else(|| format!("nothing with uid={uid}"))?;
            match &item {
                Item::Event(e) if e.origin == Origin::Google => {
                    return Err("Please cancel Google events in Google, do not delete them here".into());
                }
                Item::Block(_) => {
                    return Err(
                        "Do not delete blocks: focus time follows the committed tasks, worked time is what happened"
                            .into(),
                    );
                }
                _ => {}
            }
            v.propose_delete(&uid).map_err(|e| e.to_string())?;
            let fixed = if matches!(&item, Item::Event(e) if e.fixed) {
                " The time of this event is fixed: the user wants to keep it. Do not create it anew at another time, \
and tell the user that you proposed to delete a fixed event."
            } else {
                ""
            };
            proposal(vec![uid], format!("Proposed: delete “{}”. Waiting for approval.{fixed}", item.summary()))
        }
        "propose_decline_events" => {
            let day = |k: &str| -> Result<jiff::civil::Date, String> {
                text(args, k)?.get(..10).unwrap_or_default().parse().map_err(|_| format!("{k}: date like 2026-11-02"))
            };
            let (first, last) = (day("from")?, day("to")?);
            if last < first {
                return Err("to must not be before from".into());
            }
            if last.since(first).map_err(|e| e.to_string())?.get_days() > 92 {
                return Err("At most three months at once".into());
            }
            let from = day_start(first, &tz);
            let to = day_start(last.tomorrow().map_err(|e| e.to_string())?, &tz);
            let only = args["account"].as_str().filter(|a| !a.trim().is_empty()).map(|a| a.trim().to_owned());
            let needle = args["title_contains"].as_str().map(|t| t.trim().to_lowercase()).unwrap_or_default();
            let (mut declined, mut series, mut uids) = (Vec::new(), Vec::new(), Vec::new());
            for item in all_current(v)? {
                let Item::Event(e) = &item else { continue };
                if e.origin != Origin::Google
                    || !e.invited
                    || only.as_deref().is_some_and(|a| a != e.account.as_str())
                    || !e.summary.to_lowercase().contains(&needle)
                    || e.occurrences(&tz, from, to).is_empty()
                {
                    continue;
                }
                // Declining a series here would decline it for good, not just these days.
                let whole = e.occurrences(&tz, Timestamp::MIN, Timestamp::MAX);
                if e.rrule.is_some() && whole.iter().any(|(s, en)| *en <= from || *s >= to) {
                    series.push(format!("“{}”", e.summary));
                    continue;
                }
                v.propose_delete(&e.uid).map_err(|err| err.to_string())?;
                uids.push(e.uid.clone());
                let (s, en) = e.occurrences(&tz, from, to)[0];
                declined.push(format!("“{}” ({})", e.summary, span(s, en, &tz)));
            }
            let mut out = if declined.is_empty() {
                "No invitations from others in that time.".to_owned()
            } else {
                format!("Proposed: decline {} invitation(s): {}. Waiting for approval.", declined.len(), declined.join(", "))
            };
            if !series.is_empty() {
                out.push_str(&format!(
                    "\nNot declined, because they are recurring series that go on outside that time (declining \
would end them for good): {}. The user can decline those single dates in Google.",
                    series.join(", ")
                ));
            }
            proposal(uids, out)
        }
        "propose_split_task" => {
            let uid = task_uid(v, &text(args, "uid")?)?;
            let Some(Item::Task(t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no task with uid={uid}"));
            };
            if t.is_recurring() {
                return Err("recurring tasks cannot be split; propose a change of their effort or checklist".into());
            }
            let steps: Vec<(String, SignedDuration)> = args["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    let title = s["title"].as_str().unwrap_or_default().trim().to_owned();
                    let mins = s["duration_minutes"]
                        .as_i64()
                        .or_else(|| s["duration_minutes"].as_str().and_then(|m| m.parse().ok()))
                        .unwrap_or(0);
                    (title, SignedDuration::from_mins(mins))
                })
                .collect();
            if steps.len() < 2 || steps.iter().any(|(t, d)| t.is_empty() || *d < SignedDuration::from_mins(5)) {
                return Err("steps: at least two, each with a title and at least 5 minutes".into());
            }
            let mut uids = Vec::new();
            for (summary, duration) in &steps {
                let step = Task {
                    uid: Vault::new_uid(&AwsLc).map_err(|e| e.to_string())?,
                    summary: summary.clone(),
                    description: String::new(),
                    duration: *duration,
                    day: None,
                    block: None,
                    by: None,
                    ticks: vec![],
                    ..t.clone()
                };
                let item = Item::Task(step);
                valid(&item, &tz)?;
                v.propose(&item).map_err(|e| e.to_string())?;
                uids.push(item.uid().to_owned());
            }
            v.propose_delete(&uid).map_err(|e| e.to_string())?;
            uids.push(uid);
            proposal(
                uids,
                format!(
                    "Proposed: replace “{}” by {}. Waiting for approval; the user commits the steps to days.",
                    t.summary,
                    steps.iter().map(|(s, d)| format!("“{s}” ({})", mins(*d))).collect::<Vec<_>>().join(", ")
                ),
            )
        }
        "propose_log_work" => {
            let uid = task_uid(v, &text(args, "uid")?)?;
            let Some(Item::Task(t)) = v.current(&uid).map_err(|e| e.to_string())? else {
                return Err(format!("no task with uid={uid}"));
            };
            let (start, end) = (time(args, "start", &tz)?, time(args, "end", &tz)?);
            if end.duration_since(start) < SignedDuration::from_mins(1) || end > now {
                return Err("start before end, and both in the past".into());
            }
            let done = args["done"].as_bool().unwrap_or(false);
            // A recurring task's work goes on the day it was on, which is also the one that is
            // done. Time alone may lie on none: then the last one before it.
            let day = match t.day_meant(&tz, start, end) {
                _ if !t.is_recurring() => None,
                Ok(day) => Some(day),
                Err(e) if done => return Err(e),
                Err(_) => t.windows(&tz, start - SignedDuration::from_hours(24 * 8), end).last().map(|(s, _)| *s),
            };
            let task_ref = day.map_or_else(|| t.uid.clone(), |d| t.occurrence(d).uid);
            let b = Block {
                uid: Vault::new_uid(&AwsLc).map_err(|e| e.to_string())?,
                task_uid: Some(task_ref),
                account: t.account,
                summary: t.summary.clone(),
                start,
                end,
                transp: Transp::Busy,
                pinned: false,
                status: BlockStatus::Worked,
            };
            let mut uids = vec![b.uid.clone()];
            v.propose(&Item::Block(b)).map_err(|e| e.to_string())?;
            if let (true, Some(day)) = (done, day) {
                let mut t = t.clone();
                t.set_done_at(day, true);
                v.propose_update(&Item::Task(t)).map_err(|e| e.to_string())?;
                uids.push(uid);
            } else if done {
                v.propose_delete(&uid).map_err(|e| e.to_string())?;
                uids.push(uid);
            }
            proposal(
                uids,
                format!(
                    "Proposed: worked on “{}” {}{}. Waiting for approval.",
                    t.summary,
                    span(start, end, &tz),
                    if done { ", then done" } else { "" }
                ),
            )
        }
        "propose_state" => {
            let existing = match args["uid"].as_str().filter(|u| !u.trim().is_empty()) {
                Some(u) => match v.current(u.trim()).map_err(|e| e.to_string())? {
                    Some(Item::State(s)) => Some(s),
                    _ => return Err(format!("no state with uid={u}; call list_states")),
                },
                None => None,
            };
            let start = time(args, "start", &tz)?;
            let end = match args["end"].as_str().map(str::trim) {
                None | Some("") => None,
                Some(e) => Some(parse_time(e, &tz).ok_or("end: time like 2026-11-02T14:30")?),
            };
            if end.is_some_and(|e| e <= start) {
                return Err("End must be after the start".into());
            }
            let mut rules = Vec::new();
            for r in string_list(args, "rules") {
                rules.push(state_rule(v, &r)?);
            }
            let rrule = if args["repeat"].is_string() {
                repeat_rule(args)?
            } else {
                existing.as_ref().and_then(|s| s.rrule.clone())
            };
            if rrule.is_some() && end.is_none() {
                return Err("A repeating state needs an end for its first occurrence".into());
            }
            let s = State {
                uid: match &existing {
                    Some(s) => s.uid.clone(),
                    None => Vault::new_uid(&AwsLc).map_err(|e| e.to_string())?,
                },
                summary: text(args, "title")?,
                description: args["notes"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| existing.as_ref().map(|s| s.description.clone()))
                    .unwrap_or_default(),
                start,
                end,
                rrule,
                rules,
            };
            let item = Item::State(s);
            valid(&item, &tz)?;
            match existing {
                Some(_) => v.propose_update(&item),
                None => v.propose(&item),
            }
            .map_err(|e| e.to_string())?;
            proposal(vec![item.uid().into()], format!("Proposed: state “{}”. Waiting for approval.", item.summary()))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

/// The file `remember` writes, in `data/context/`.
pub const LEARNED: &str = "learned.md";

/// `30m`, `1h30m`, `90` (minutes) or ISO 8601 (`PT2H`).
fn friendly_duration(s: &str) -> Option<SignedDuration> {
    let s = s.trim().replace(' ', "").to_uppercase();
    let d = match s.parse::<i64>() {
        Ok(m) => Some(SignedDuration::from_mins(m)),
        Err(_) => parse_duration(&s).or_else(|| parse_duration(&format!("PT{s}"))),
    };
    d.filter(|d| *d > SignedDuration::ZERO)
}

/// A rule as the model writes it, with the task given by uid or title.
fn state_rule(v: &Vault, r: &str) -> Result<Rule, String> {
    let bad =
        || format!("rule {r:?}: pause=<task>, effort=<task>/30m, nofocus, focusmax=2h or focushours=MO,TU/09:00-17:00");
    let (k, val) = r.split_once('=').unwrap_or((r, ""));
    let rule = match k.trim().to_ascii_lowercase().as_str() {
        "pause" => Rule::Pause(task_uid(v, val)?),
        "effort" => {
            let (task, d) = val.rsplit_once('/').ok_or_else(bad)?;
            Rule::Effort(task_uid(v, task)?, friendly_duration(d).ok_or_else(bad)?)
        }
        "focusmax" => Rule::FocusMax(friendly_duration(val).ok_or_else(bad)?),
        _ => Rule::decode(r).ok_or_else(bad)?,
    };
    if matches!(&rule, Rule::FocusHours(h) if h.over_midnight()) {
        return Err(kaboome_core::t!("vault.nightHours"));
    }
    if let Rule::Pause(uid) | Rule::Effort(uid, _) = &rule
        && !matches!(v.current(uid).map_err(|e| e.to_string())?, Some(Item::Task(t)) if t.is_recurring())
    {
        return Err(format!("rule {r:?}: pause and effort are for recurring tasks"));
    }
    Ok(rule)
}

fn list_states(v: &Vault, now: Timestamp) -> Result<String, String> {
    let tz = v.tz().clone();
    let items = all_current(v)?;
    let title = |uid: &str| {
        items.iter().find(|i| i.uid() == uid).map_or_else(|| uid.to_owned(), |i| format!("“{}”", i.summary()))
    };
    let mut states: Vec<&State> =
        items.iter().filter_map(|i| if let Item::State(s) = i { Some(s) } else { None }).collect();
    states.sort_by_key(|s| s.start);
    let lines: Vec<String> = states
        .iter()
        .map(|s| {
            let rules: Vec<String> = s
                .rules
                .iter()
                .map(|r| match r {
                    Rule::Pause(u) => format!("pauses {}", title(u)),
                    Rule::Effort(u, d) => format!("{} takes {}", title(u), mins(*d)),
                    Rule::NoFocus => "no focus time".into(),
                    Rule::FocusMax(d) => format!("at most {} focus time a day", mins(*d)),
                    Rule::FocusHours(_) => format!("keeps focus time to hours ({})", r.encode()),
                })
                .collect();
            format!(
                "• {} | {} – {}{} | {} | rules: {} | uid={}{}",
                s.summary,
                local(s.start, &tz),
                s.end.map_or("until further notice".into(), |e| local(e, &tz)),
                s.rrule.as_deref().map_or(String::new(), |r| format!(", repeats {}", repeat_label(r))),
                if s.covers(now, &tz) {
                    "now"
                } else if s.start > now || s.overlaps(now, now + SignedDuration::from_hours(24 * 366), &tz) {
                    "coming"
                } else {
                    "over"
                },
                if rules.is_empty() { "none".into() } else { rules.join(", ") },
                s.uid,
                if s.description.trim().is_empty() {
                    String::new()
                } else {
                    format!("\n  notes: {}", s.description.trim())
                }
            )
        })
        .collect();
    Ok(if lines.is_empty() { "No states.".into() } else { lines.join("\n") })
}

/// Worked time per title over the last `days`: how often, how long, how far apart.
fn task_history(v: &Vault, args: &Value, now: Timestamp) -> Result<String, String> {
    let tz = v.tz().clone();
    let days = args["days"].as_i64().unwrap_or(60).clamp(1, 365);
    let from = now - SignedDuration::from_hours(24 * days);
    let mut by_title: std::collections::BTreeMap<String, Vec<(Timestamp, SignedDuration)>> = Default::default();
    for item in all_current(v)? {
        if let Item::Block(b) = item
            && b.is_actual()
        {
            let (s, e) = b.span(now);
            if e > from {
                by_title.entry(b.summary.trim().to_owned()).or_default().push((s, e.duration_since(s)));
            }
        }
    }
    let mut lines = Vec::new();
    for (title, mut work) in by_title {
        work.sort();
        // Sessions on the same day count once for how often it happens.
        let mut days: Vec<jiff::civil::Date> = work.iter().map(|(s, _)| day_of(*s, &tz)).collect();
        days.dedup();
        let total: SignedDuration = work.iter().map(|w| w.1).sum();
        let every = match days.as_slice() {
            [first, .., last] => {
                let span = (*last - *first).get_days() as f64;
                format!(" | about every {:.1} days", span / (days.len() - 1) as f64)
            }
            _ => String::new(),
        };
        lines.push(format!(
            "• {title} | {} days | {} in total, {} a day on average{every} | last {}",
            days.len(),
            mins(total),
            mins(total / days.len() as i32),
            days.last().map(|d| d.to_string()).unwrap_or_default()
        ));
    }
    Ok(if lines.is_empty() { format!("No work logged in the last {days} days.") } else { lines.join("\n") })
}

/// Principle 7: what was committed and did not happen, and focus time unused.
fn review_yesterday(v: &Vault, args: &Value, now: Timestamp) -> Result<String, String> {
    let tz = v.tz().clone();
    let days = args["days"].as_i64().unwrap_or(1).clamp(1, 14);
    let today = day_of(now, &tz);
    let first = today.checked_sub(days.days()).map_err(|e| e.to_string())?;
    let (from, to) = (day_start(first, &tz), day_start(today, &tz));
    let items = all_current(v)?;
    let tasks: Vec<Task> =
        items.iter().filter_map(|i| if let Item::Task(t) = i { Some(t.clone()) } else { None }).collect();
    let blocks: Vec<&Block> =
        items.iter().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).collect();
    let me = v.member().ok().flatten();
    let mut out = Vec::new();
    for n in schedule::notices(&tasks, &v.states().map_err(|e| e.to_string())?, me.as_deref(), &tz, now) {
        if n.kind != NoticeKind::Overdue {
            continue;
        }
        let Some(t) = tasks.iter().find(|t| t.uid == n.task_uid) else { continue };
        let worked: SignedDuration = blocks
            .iter()
            .filter(|b| b.is_for(&t.uid) && b.is_actual())
            .map(|b| {
                let (s, e) = b.span(now);
                e.duration_since(s)
            })
            .sum();
        out.push(format!(
            "• Not checked off: “{}” | committed to {} | effort {} | worked {} | uid={}",
            t.summary,
            t.day.map(|d| d.to_string()).unwrap_or_default(),
            mins(t.duration),
            mins(worked),
            t.uid
        ));
    }
    for b in blocks.iter().filter(|b| b.is_focus() && b.end > from && b.start < to && b.end <= now) {
        let used = blocks.iter().any(|w| w.is_actual() && w.start < b.end && w.span(now).1 > b.start);
        if !used {
            out.push(format!("• Focus time without work: {} | uid={}", span(b.start, b.end, &tz), b.uid));
        }
    }
    for b in blocks.iter().filter(|b| b.is_actual() && b.start >= from && b.start < to) {
        let (s, e) = b.span(now);
        out.push(format!("• Worked: “{}” {}", b.summary, span(s, e, &tz)));
    }
    Ok(if out.is_empty() { "Nothing open from the past days.".into() } else { out.join("\n") })
}

/// `data/context/*` (text files), alphabetically, up to `max` bytes.
pub fn read_context(v: &Vault, max: usize, learned: bool) -> String {
    let dir = v.data_dir().join("context");
    let Ok(entries) = std::fs::read_dir(&dir) else { return "No context files (data/context/ is empty).".into() };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| learned || !e.file_name().eq_ignore_ascii_case(LEARNED))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md" || x == "txt"))
        .collect();
    files.sort();
    let mut out = String::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let chunk = format!("\n### {}\n{}\n", f.file_name().unwrap_or_default().to_string_lossy(), text.trim());
        if out.len() + chunk.len() > max {
            out.push_str("\n… (more: call read_context)");
            break;
        }
        out.push_str(&chunk);
    }
    if out.is_empty() { "No context files (data/context/ is empty).".into() } else { out }
}

fn list_tasks(v: &Vault, args: &Value, now: Timestamp) -> Result<String, String> {
    let tz = v.tz().clone();
    let include_done = args["include_done"].as_bool().unwrap_or(false);
    let items = all_current(v)?;
    let by_uid = items.iter().map(|i| (i.uid().to_owned(), i.clone())).collect();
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
                .filter(|b| b.task_uid.as_deref().is_some_and(own))
        };
        let worked: SignedDuration = mine()
            .filter(|b| b.is_actual())
            .map(|b| {
                let (s, e) = b.span(now);
                e.duration_since(s)
            })
            .sum();
        let when = match (&t.rrule, t.earliest, t.due) {
            (Some(r), Some(s), Some(d)) => format!(
                "recurring {}{} | window {}–{} each time | this time: {}",
                repeat_label(r),
                occurrence
                    .and_then(|o| kaboome_core::goal::progress(&t.uid, o, &by_uid, &tz))
                    .map(|p| format!(", enough on {} day(s) a week ({} done in that week)", p.target, p.done))
                    .unwrap_or_default(),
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
        let category = if t.category.is_empty() { "no category" } else { t.category.as_str() };
        let day = match (t.is_recurring(), t.day) {
            (true, _) => "every time in its window".to_owned(),
            (false, Some(d)) => {
                format!("committed to {d}{}", if t.block.is_some() { " (a set focus block)" } else { "" })
            }
            (false, None) => "not committed to a day".to_owned(),
        };
        lines.push(format!(
            "• {} | {category} | {day} | {} | {}{} | effort {} | worked {} | {} | {} | uid={}{}",
            t.summary,
            prio_label(t.priority),
            t.account.as_str(),
            t.by.as_deref().map(|b| format!(" (taken on by {b})")).unwrap_or_default(),
            mins(t.duration),
            mins(worked),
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

/// `None`: not given. `Some(None)`: given empty, i.e. back to the list.
fn opt_day(args: &Value) -> Result<Option<Option<jiff::civil::Date>>, String> {
    match args["day"].as_str().map(str::trim) {
        None => Ok(None),
        Some("") => Ok(Some(None)),
        Some(s) => s
            .get(..10)
            .and_then(|d| d.parse().ok())
            .map(|d| Some(Some(d)))
            .ok_or_else(|| "day: date like 2026-11-02".into()),
    }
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

/// The goal per week for a task with `rule`: `Some(None)` is every time, `None` not given.
fn opt_goal(args: &Value, rule: Option<&str>) -> Result<Option<Option<u8>>, String> {
    let given = &args["days_per_week"];
    let whole = |f: f64| (f.fract() == 0.0 && f.abs() < 100.0).then_some(f as i64);
    let number = given.as_f64().or_else(|| given.as_str().and_then(|s| s.trim().parse().ok()));
    let Some(n) = number.and_then(whole) else {
        return if given.is_null() || given == "" { Ok(None) } else { Err("days_per_week: a whole number".into()) };
    };
    let Some(rule) = rule else {
        return if n == 0 { Ok(None) } else { Err("days_per_week is for recurring tasks: set repeat as well".into()) };
    };
    let most = kaboome_core::goal::most_days(rule) as i64;
    match n {
        0 => Ok(Some(None)),
        n if n == most => Ok(Some(None)),
        n if (1..most).contains(&n) => Ok(Some(Some(n as u8))),
        2..=6 if n > most => Err(format!(
            "days_per_week: this repetition has only {most} day(s) a week. For {n} days a week, whichever they are, \
set repeat to daily and days_per_week to {n}"
        )),
        _ => Err("days_per_week: 1 to 6, or 0 for every time".into()),
    }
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
