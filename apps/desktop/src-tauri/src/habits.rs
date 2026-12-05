//! Checklists, recurring tasks and reminders for the UI (see
//! `kaboome_core::checklist` and `kaboome_core::reminders`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use kaboome_core::checklist::{self, EntryKind, Op, Point, Reminder};
use kaboome_core::model::{Item, OCCURRENCE_SEP, Task, fmt_utc, split_occurrence};
use kaboome_core::reminders;
use kaboome_core::schedule::BusySources;
use kaboome_core::t;
use kaboome_core::vault::Vault;
use serde::Serialize;
use tauri::{Emitter, State};
use tauri_plugin_notification::NotificationExt;

use crate::{AppState, Res, err, with_vault_wait};

/// One line of a task's checklist, as it stands (for the current occurrence).
#[derive(Serialize, Clone)]
pub struct LineDto {
    pub key: String,
    pub label: String,
    pub indent: usize,
    /// "check", "count" or "time"
    pub kind: &'static str,
    pub done: bool,
    pub count: u32,
    pub target: u32,
    pub worked_min: i64,
    pub remaining_min: i64,
    pub estimate_min: i64,
    /// The reminders, in words.
    pub reminders: Vec<String>,
}

/// A task's checklist: its lines, or what is wrong with the notes.
#[derive(Serialize, Default)]
pub struct ChecklistDto {
    pub lines: Vec<LineDto>,
    pub error: Option<String>,
    /// Sum of what is left on the open time lines.
    pub remaining_min: i64,
}

pub fn checklist_of(t: &Task, occurrence: Option<Timestamp>) -> ChecklistDto {
    lines_of(&t.description, &t.ticks, occurrence, true)
}

/// The checklist of an event occurrence. Events from Google or Outlook are read
/// leniently: their notes are not Kaboome's to reject.
pub fn event_checklist(e: &kaboome_core::model::Event, occurrence: Timestamp) -> ChecklistDto {
    lines_of(&e.description, &e.ticks, Some(occurrence), e.origin == kaboome_core::model::Origin::Local)
}

fn lines_of(notes: &str, ticks: &[checklist::Tick], occurrence: Option<Timestamp>, strict: bool) -> ChecklistDto {
    let entries = if strict {
        match checklist::parse(notes) {
            Ok(e) => e,
            Err(e) => return ChecklistDto { error: Some(e.to_string()), ..Default::default() },
        }
    } else {
        checklist::parse_lenient(notes)
    };
    let lines: Vec<LineDto> = entries
        .iter()
        .map(|e| {
            let s = checklist::state(e, ticks, occurrence);
            let (kind, target, estimate) = match e.kind {
                EntryKind::Check { .. } => ("check", 1, SignedDuration::ZERO),
                EntryKind::Count { target, .. } => ("count", target, SignedDuration::ZERO),
                EntryKind::Time { estimate, .. } => ("time", 1, estimate),
            };
            LineDto {
                key: e.key.clone(),
                label: e.label.clone(),
                indent: e.indent,
                kind,
                done: s.done,
                count: s.count,
                target,
                worked_min: s.worked.as_mins(),
                remaining_min: s.remaining.as_mins(),
                estimate_min: estimate.as_mins(),
                reminders: e.reminders.iter().map(describe).collect(),
            }
        })
        .collect();
    let remaining_min = lines.iter().filter(|l| l.kind == "time" && !l.done).map(|l| l.remaining_min).sum();
    ChecklistDto { lines, error: None, remaining_min }
}

fn point(p: &Point) -> String {
    match p {
        Point::DateTime(dt) => dt.strftime("%Y-%m-%d %H:%M").to_string(),
        Point::Date(d) => d.strftime("%Y-%m-%d").to_string(),
        Point::TimeOfDay(t) => t.strftime("%H:%M").to_string(),
        Point::AfterStart(d) => t!("chip.afterStart", time = reminders::human(*d)),
        Point::BeforeDue { by, at: None } => t!("chip.beforeDue", time = reminders::human(*by)),
        Point::BeforeDue { by, at: Some(at) } => {
            t!("chip.beforeDueAt", time = reminders::human(*by), at = at.strftime("%H:%M"))
        }
    }
}

fn describe(r: &Reminder) -> String {
    match r {
        Reminder::Once(p) => t!("chip.at", at = point(p)),
        Reminder::Repeat { from: None, every } => t!("chip.idle", time = reminders::human(*every)),
        Reminder::Repeat { from: Some(p), every } => t!("chip.from", at = point(p), time = reminders::human(*every)),
        Reminder::Target { count, by } => t!("chip.target", count = count, at = point(by)),
    }
}

/// The occurrence of a recurring task the app works with now: the one whose
/// window is open, else the next one, else the last one.
pub fn current_occurrence(t: &Task, tz: &TimeZone, now: Timestamp) -> Option<Timestamp> {
    let windows = t.windows(tz, now - SignedDuration::from_hours(24 * 8), now + SignedDuration::from_hours(24 * 400));
    windows
        .iter()
        .find(|(s, e)| *s <= now && now < *e)
        .or_else(|| windows.iter().find(|(s, _)| *s > now))
        .or_else(|| windows.iter().rev().find(|(_, e)| *e <= now))
        .map(|(s, _)| *s)
}

pub fn occurrence_uid(series: &str, start: Timestamp) -> String {
    format!("{series}{OCCURRENCE_SEP}{}", fmt_utc(start))
}

/// The stored task behind a task or occurrence UID, and the occurrence start.
pub fn stored<'a>(
    snap: &'a std::collections::BTreeMap<String, Item>,
    uid: &str,
) -> Option<(&'a Task, Option<Timestamp>)> {
    let (base, occ) = match split_occurrence(uid) {
        Some((s, start)) => (s, Some(start)),
        None => (uid, None),
    };
    match snap.get(base) {
        Some(Item::Task(t)) => Some((t, occ)),
        _ => None,
    }
}

/// Checks a checklist line off (`delta` +1) or back (−1), counts a counter.
#[tauri::command(async)]
pub fn check_line(state: State<AppState>, uid: String, key: String, delta: i32) -> Res<()> {
    if delta != 1 && delta != -1 {
        return Err(t!("app.internal"));
    }
    with_vault_wait(&state, |v| v.check_line(&uid, &key, Op::Add(delta), Timestamp::now()).map_err(err))
}

/// Marks a task, or an occurrence of a recurring one, done or open again.
#[tauri::command(async)]
pub fn set_task_done(state: State<AppState>, uid: String, done: bool) -> Res<()> {
    with_vault_wait(&state, |v| {
        v.set_task_done(&uid, done).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

/// Checks a checklist line of one of Kaboome's own events off (+1) or back
/// (−1), for the occurrence starting at `start`.
#[tauri::command(async)]
pub fn check_event_line(state: State<AppState>, uid: String, start: String, key: String, delta: i32) -> Res<()> {
    if delta != 1 && delta != -1 {
        return Err(t!("app.internal"));
    }
    let start: Timestamp = start.parse().map_err(err)?;
    with_vault_wait(&state, |v| v.check_event_line(&uid, start, &key, Op::Add(delta), Timestamp::now()).map_err(err))
}

/// "About this much left" on a time line of an event's checklist.
#[tauri::command(async)]
pub fn set_event_line_remaining(
    state: State<AppState>,
    uid: String,
    start: String,
    key: String,
    minutes: i64,
) -> Res<()> {
    let start: Timestamp = start.parse().map_err(err)?;
    let d = SignedDuration::from_mins(minutes.max(0));
    with_vault_wait(&state, |v| v.check_event_line(&uid, start, &key, Op::Remaining(d), Timestamp::now()).map_err(err))
}

/// "About this much left" on a time line (minutes; 0 = done).
#[tauri::command(async)]
pub fn set_line_remaining(state: State<AppState>, uid: String, key: String, minutes: i64) -> Res<()> {
    let d = SignedDuration::from_mins(minutes.max(0));
    with_vault_wait(&state, |v| v.check_line(&uid, &key, Op::Remaining(d), Timestamp::now()).map_err(err))
}

/// "About this much left" on a whole task: its effort becomes worked + this.
#[tauri::command(async)]
pub fn set_remaining(state: State<AppState>, uid: String, minutes: i64) -> Res<()> {
    with_vault_wait(&state, |v| {
        v.set_remaining(&uid, SignedDuration::from_mins(minutes), Timestamp::now()).map_err(err)
    })
}

/// What is alerting right now (principle "loud until acted on"): reminders not
/// acknowledged yet, and a free window in which no task was started.
#[derive(Serialize, Clone, PartialEq, Default)]
pub struct Alarms {
    pub reminders: Vec<AlertDto>,
    /// Start and end of the free window that has begun, if one has.
    pub free_window: Option<(String, String)>,
}

#[derive(Serialize, Clone, PartialEq)]
pub struct AlertDto {
    pub task_uid: String,
    pub task: String,
    pub key: String,
    pub text: String,
    pub at: String,
}

fn alarms_of(v: &Vault, after: Timestamp, now: Timestamp) -> Res<Alarms> {
    let snap = v.snapshot_shared().map_err(err)?;
    let tz = v.tz().clone();
    let busy = BusySources::collect(
        snap.values(),
        &tz,
        now - SignedDuration::from_hours(48),
        now + SignedDuration::from_hours(24),
    )
    .for_scheduler();
    let reminders = reminders::pending(snap.values(), &tz, &busy, after, now)
        .into_iter()
        .map(|a| AlertDto { text: a.text_at(now), task_uid: a.task_uid, task: a.task, key: a.key, at: a.at.to_string() })
        .collect();
    let free_window = v.free_window(now).map_err(err)?.map(|(s, e)| (s.to_string(), e.to_string()));
    Ok(Alarms { reminders, free_window })
}

/// What is alerting now, for the banner in the app.
#[tauri::command(async)]
pub fn alarms(state: State<AppState>) -> Res<Alarms> {
    let now = Timestamp::now();
    with_vault_wait(&state, |v| alarms_of(v, now - SignedDuration::from_mins(1), now))
}

/// Acknowledges a reminder: it stops alerting here and, after the next sync,
/// on the other devices.
#[tauri::command(async)]
pub fn ack_reminder(state: State<AppState>, uid: String, key: String) -> Res<()> {
    with_vault_wait(&state, |v| v.ack_reminder(&uid, &key, Timestamp::now()).map_err(err))
}

/// How often a notification is repeated while nothing is done about it.
const REPEAT: SignedDuration = SignedDuration::from_mins(2);

/// Every half minute: reminders and free windows. They keep alerting (a
/// notification every two minutes, and the banner in the app) until the
/// reminder is acknowledged or a task is started. Skips a round while the
/// folder is busy (sync) and catches up in the next one.
pub fn start_reminders(app: tauri::AppHandle, vault: Arc<Mutex<Option<Vault>>>) {
    std::thread::spawn(move || {
        let mut last = Timestamp::now() - SignedDuration::from_mins(1);
        // What alerted last round, and when a notification was last shown.
        let mut state = Alarms::default();
        let mut shown: Option<Timestamp> = None;
        let mut widget: Option<String> = None;
        let mut tick: u32 = 0;
        loop {
            if tick > 0 {
                std::thread::sleep(Duration::from_secs(5));
            }
            tick += 1;
            // Check marks from the phone's widget are taken over within seconds;
            // reminders and the widget's agenda every 30 seconds.
            if cfg!(mobile)
                && let Ok(mut guard) = vault.try_lock()
                && let Some(v) = guard.as_mut()
                && apply_widget_actions(&app, v)
            {
                write_widget(&app, v, &mut widget);
                let _ = app.emit("changed", ());
            }
            if tick % 6 != 1 {
                continue;
            }
            let now = Timestamp::now();
            let current = {
                let Ok(guard) = vault.try_lock() else { continue };
                let Some(v) = guard.as_ref() else {
                    last = now;
                    continue;
                };
                if cfg!(mobile) {
                    write_widget(&app, v, &mut widget);
                }
                match alarms_of(v, last, now) {
                    Ok(a) => a,
                    Err(_) => continue,
                }
            };
            last = now;
            let repeat = shown.is_none_or(|t| now.duration_since(t) >= REPEAT);
            let new = current != state;
            if (new || repeat) && (!current.reminders.is_empty() || current.free_window.is_some()) {
                notify(&app, &current);
                shown = Some(now);
            }
            if new {
                let _ = app.emit("alarms", &current);
                if current.reminders.is_empty() && current.free_window.is_none() {
                    shown = None;
                }
                state = current;
            }
        }
    });
}

fn notify(app: &tauri::AppHandle, alarms: &Alarms) {
    let mut tasks: Vec<&str> = alarms.reminders.iter().map(|a| a.task_uid.as_str()).collect();
    tasks.dedup();
    for uid in tasks {
        let mine: Vec<&AlertDto> = alarms.reminders.iter().filter(|a| a.task_uid == uid).collect();
        let body: Vec<String> = mine.iter().map(|a| a.text.clone()).collect();
        let _ = app.notification().builder().title(&mine[0].task).body(body.join("\n")).show();
    }
    if alarms.free_window.is_some() {
        let _ = app.notification().builder().title(t!("app.freeWindowTitle")).body(t!("app.freeWindowBody")).show();
    }
}

/// The agenda for the Android home screen widget: the running task with its
/// checklist, then what is on from today for a week, as rows the widget (Kotlin,
/// `KaboomeWidgetService`) shows as they are. Written to `widget.json` in the
/// app's data folder; only on phones. Rows with `check` can be checked off in the
/// widget: it queues the action in `widget-actions.jsonl`, see `apply_widget_actions`.
#[derive(Serialize, PartialEq)]
struct WidgetData {
    title: String,
    /// When this was written (local time), shown next to the refresh button.
    updated: String,
    rows: Vec<WidgetRow>,
    /// The task list, shown beside the agenda when the widget is wide enough:
    /// what is committed to today, then the other open tasks by category.
    tasks: Vec<WidgetRow>,
}

#[derive(Serialize, PartialEq, Default)]
struct WidgetRow {
    /// "running" (the task worked on now), "line" (one of its checklist lines),
    /// "day" (a heading) or "item"
    kind: &'static str,
    text: String,
    time: String,
    /// The calendar's colour, `#rrggbb`.
    color: String,
    /// A task block (shown lighter, like a task in Google Calendar).
    task: bool,
    done: bool,
    /// Counters: how many of how many.
    count: u32,
    target: u32,
    check: Option<WidgetAction>,
}

/// What checking a row off does (sent back by the widget, with the new state).
#[derive(Serialize, serde::Deserialize, PartialEq, Clone)]
struct WidgetAction {
    /// "task" (done / open again), "event" (an own event's occurrence), "line" (+1 / −1)
    op: String,
    uid: String,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    key: Option<String>,
}

/// The calendar colours of the UI (app.css `--cal-*`), by the same rule as
/// `accountSlot` in accounts.svelte.ts.
fn account_color(id: &str) -> &'static str {
    const COLORS: [&str; 8] = ["#039be5", "#0b8043", "#f4511e", "#7986cb", "#e67c73", "#616161", "#c0ca33", "#3f51b5"];
    let slot = match id {
        "private" => 0,
        "work" => 1,
        _ => {
            let mut h: u32 = 0;
            for c in id.chars() {
                h = h.wrapping_mul(31).wrapping_add(c as u32);
            }
            2 + (h % 6) as usize
        }
    };
    COLORS[slot]
}

fn de() -> bool {
    kaboome_core::i18n::lang() == kaboome_core::i18n::Lang::De
}

fn day_label(d: jiff::civil::Date, today: jiff::civil::Date) -> String {
    let days_de = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
    let days_en = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let wd = d.weekday().to_monday_zero_offset() as usize;
    let name = if de() { days_de[wd] } else { days_en[wd] };
    let date = if de() { d.strftime("%-d.%-m.").to_string() } else { d.strftime("%b %-d").to_string() };
    match (d - today).get_days() {
        0 => format!("{} · {name} {date}", if de() { "Heute" } else { "Today" }),
        1 => format!("{} · {name} {date}", if de() { "Morgen" } else { "Tomorrow" }),
        _ => format!("{name} {date}"),
    }
}

fn widget_data(v: &Vault, now: Timestamp) -> Option<WidgetData> {
    use kaboome_core::model::{BlockStatus, Item, Origin};
    let snap = v.snapshot_shared().ok()?;
    let tz = v.tz().clone();
    let hm = |t: Timestamp| t.to_zoned_datetime(tz.clone()).strftime("%H:%M").to_string();
    let today = now.to_zoned_datetime(tz.clone()).date();
    let from = today.to_zoned_datetime(tz.clone()).ok()?.timestamp();
    let to = from + SignedDuration::from_hours(24 * 7);
    let mut rows = Vec::new();

    // The task worked on right now, with its checklist.
    let running = snap.values().find_map(|i| match i {
        Item::Block(b) if b.status == BlockStatus::Running => Some(b.clone()),
        _ => None,
    });
    if let Some(b) = &running
        && let Some(work_uid) = b.task_uid.clone()
        && let Some((t, occ)) = stored(&snap, &work_uid)
    {
        rows.push(WidgetRow {
            kind: "running",
            text: format!("▶ {}", t.summary),
            time: format!("{} {}", if de() { "seit" } else { "since" }, hm(b.start)),
            color: account_color(t.account.as_str()).into(),
            check: Some(WidgetAction { op: "task".into(), uid: work_uid.clone(), start: None, key: None }),
            ..Default::default()
        });
        for l in checklist_of(t, occ).lines {
            rows.push(WidgetRow {
                kind: "line",
                time: match l.kind {
                    "count" => format!("{}/{}", l.count, l.target),
                    "time" if !l.done => format!("~{} min", l.remaining_min),
                    _ => String::new(),
                },
                text: l.label.clone(),
                done: l.done,
                count: l.count,
                target: l.target,
                check: Some(WidgetAction {
                    op: "line".into(),
                    uid: work_uid.clone(),
                    start: None,
                    key: Some(l.key.clone()),
                }),
                ..Default::default()
            });
        }
    }

    // (start, end, all day, row)
    let mut items: Vec<(Timestamp, bool, WidgetRow)> = Vec::new();
    for item in snap.values() {
        match item {
            Item::Event(e) => {
                for (s, end) in e.occurrences(&tz, from, to) {
                    if end <= now && !e.all_day {
                        continue;
                    }
                    let time = if e.all_day {
                        (if de() { "ganztägig" } else { "all day" }).to_owned()
                    } else {
                        format!("{}–{}", hm(s), hm(end))
                    };
                    let check = (e.origin == Origin::Local).then(|| WidgetAction {
                        op: "event".into(),
                        uid: e.uid.clone(),
                        start: Some(s.to_string()),
                        key: None,
                    });
                    let row = WidgetRow {
                        kind: "item",
                        text: e.summary.clone(),
                        time,
                        color: account_color(e.account.as_str()).into(),
                        done: e.is_done_at(s),
                        check,
                        ..Default::default()
                    };
                    items.push((s, e.all_day, row));
                }
            }
            // Focus time: what to do in it is chosen when it begins.
            Item::Block(b) if b.is_focus() && b.end > now && b.start < to => {
                let row = WidgetRow {
                    kind: "item",
                    text: t!("app.focus"),
                    time: format!("{}–{}", hm(b.start), hm(b.end)),
                    color: account_color(b.account.as_str()).into(),
                    task: true,
                    ..Default::default()
                };
                items.push((b.start, false, row));
            }
            _ => {}
        }
    }
    items.sort_by(|a, b| (a.0, !a.1, &a.2.text).cmp(&(b.0, !b.1, &b.2.text)));
    let mut current: Option<jiff::civil::Date> = None;
    for (s, _, row) in items.into_iter().take(80) {
        let day = s.to_zoned_datetime(tz.clone()).date().max(today);
        if current != Some(day) {
            current = Some(day);
            rows.push(WidgetRow { kind: "day", text: day_label(day, today), ..Default::default() });
        }
        rows.push(row);
    }
    Some(WidgetData { title: today.strftime("%-d").to_string(), updated: hm(now), rows, tasks: widget_tasks(v, &snap, today) })
}

/// The task list for the widget (one-off tasks; habits are checked off in the app).
fn widget_tasks(
    v: &Vault,
    snap: &std::collections::BTreeMap<String, kaboome_core::model::Item>,
    today: jiff::civil::Date,
) -> Vec<WidgetRow> {
    use kaboome_core::model::Item;
    let mut open: Vec<&kaboome_core::model::Task> = snap
        .values()
        .filter_map(|i| if let Item::Task(t) = i { Some(t) } else { None })
        .filter(|t| !t.done && t.rrule.is_none())
        .collect();
    open.sort_by(|a, b| (a.priority == 0, a.priority, a.due, &a.summary).cmp(&(b.priority == 0, b.priority, b.due, &b.summary)));
    let row = |t: &kaboome_core::model::Task| WidgetRow {
        kind: "item",
        text: t.summary.clone(),
        time: match (t.day, t.due) {
            (Some(d), _) if d != today => day_label(d, today),
            (_, Some(due)) => format!("{} {}", if de() { "fällig" } else { "due" }, day_label(due.to_zoned_datetime(v.tz().clone()).date(), today)),
            _ => String::new(),
        },
        color: account_color(t.account.as_str()).into(),
        check: Some(WidgetAction { op: "task".into(), uid: t.uid.clone(), start: None, key: None }),
        ..Default::default()
    };
    let mut out = Vec::new();
    let (mine, rest): (Vec<_>, Vec<_>) = open.into_iter().partition(|t| t.day.is_some_and(|d| d <= today));
    if !mine.is_empty() {
        out.push(WidgetRow { kind: "day", text: (if de() { "Heute vorgenommen" } else { "Committed to today" }).into(), ..Default::default() });
        out.extend(mine.into_iter().map(row));
    }
    let label = |t: &kaboome_core::model::Task| {
        if v.is_group(t.account).unwrap_or(false) {
            format!("👥 {}", v.account_label(t.account))
        } else if t.category.is_empty() {
            (if de() { "Sonstiges" } else { "Other" }).to_owned()
        } else {
            t.category.clone()
        }
    };
    let mut groups: std::collections::BTreeMap<(u8, String), Vec<WidgetRow>> = Default::default();
    for t in rest {
        let l = label(t);
        let rank = if l.starts_with('👥') { 2 } else if t.category.is_empty() { 1 } else { 0 };
        groups.entry((rank, l)).or_default().push(row(t));
    }
    for ((_, l), rows) in groups {
        out.push(WidgetRow { kind: "day", text: l, ..Default::default() });
        out.extend(rows);
    }
    out.truncate(80);
    out
}

/// Writes the widget's agenda if it changed since the last time.
pub fn write_widget(app: &tauri::AppHandle, v: &Vault, last: &mut Option<String>) {
    use tauri::Manager;
    let Some(data) = widget_data(v, Timestamp::now()) else { return };
    let Ok(json) = serde_json::to_string(&data) else { return };
    if last.as_deref() == Some(json.as_str()) {
        return;
    }
    let Ok(dir) = app.path().app_data_dir() else { return };
    let tmp = dir.join(".widget.json.tmp");
    if std::fs::write(&tmp, &json).is_ok() && std::fs::rename(&tmp, dir.join("widget.json")).is_ok() {
        *last = Some(json);
    }
}

/// One check mark from the widget: the action, the state it asks for, and when.
#[derive(serde::Deserialize)]
struct QueuedAction {
    #[serde(flatten)]
    action: WidgetAction,
    /// task / event: done or open; line: +1 or −1
    #[serde(default)]
    done: bool,
    #[serde(default)]
    delta: i32,
    /// Milliseconds since the epoch, when it was tapped.
    #[serde(default)]
    at: i64,
}

/// Takes over the check marks made in the widget (`widget-actions.jsonl`, written
/// by Kotlin). Returns whether anything was applied.
pub fn apply_widget_actions(app: &tauri::AppHandle, v: &mut Vault) -> bool {
    use tauri::Manager;
    let Ok(dir) = app.path().app_data_dir() else { return false };
    let queue = dir.join("widget-actions.jsonl");
    if !queue.exists() {
        return false;
    }
    // Taken out of the way first, so taps meanwhile start a new file.
    let taken = dir.join(".widget-actions.processing");
    if std::fs::rename(&queue, &taken).is_err() {
        return false;
    }
    let text = std::fs::read_to_string(&taken).unwrap_or_default();
    let _ = std::fs::remove_file(&taken);
    let mut any = false;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(a) = serde_json::from_str::<QueuedAction>(line) else { continue };
        let at =
            Timestamp::from_millisecond(a.at).ok().filter(|t| *t <= Timestamp::now()).unwrap_or_else(Timestamp::now);
        let r = match a.action.op.as_str() {
            // The refresh button: a whole sync (Google/Outlook), like the app's Sync.
            "sync" => kaboome_google::device::sync(v, Timestamp::now())
                .map(drop)
                .map_err(|e| kaboome_core::vault::VaultError::Invalid(e.to_string())),
            "task" if a.done => v.finish_task(&a.action.uid, None, at).map(drop),
            "task" => v.set_task_done(&a.action.uid, false).and_then(|_| v.replan(at).map(drop)),
            "event" => match a.action.start.as_deref().and_then(|s| s.parse::<Timestamp>().ok()) {
                Some(start) => v.set_event_done(&a.action.uid, start, a.done),
                None => continue,
            },
            "line" => match &a.action.key {
                Some(key) => v.check_line(&a.action.uid, key, Op::Add(if a.delta < 0 { -1 } else { 1 }), at),
                None => continue,
            },
            _ => continue,
        };
        match r {
            Ok(()) => any = true,
            Err(e) => crate::log_error(app, "widget", &e.to_string()),
        }
    }
    any
}
