//! Checklists, recurring tasks and reminders for the UI (see
//! `kaboome_core::checklist` and `kaboome_core::reminders`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use kaboome_core::checklist::{self, EntryKind, Op, Point, Reminder};
use kaboome_core::crypto::AwsLc;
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
    let windows =
        t.planned_windows(tz, now - SignedDuration::from_hours(24 * 8), now + SignedDuration::from_hours(24 * 400));
    windows
        .iter()
        .find(|(_, s, e)| *s <= now && now < *e)
        .or_else(|| windows.iter().find(|(_, s, _)| *s > now))
        .or_else(|| windows.iter().rev().find(|(_, _, e)| *e <= now))
        .map(|(k, _, _)| *k)
}

/// The first occurrence after `now` that is not checked off yet.
pub fn next_open_occurrence(t: &Task, tz: &TimeZone, now: Timestamp) -> Option<Timestamp> {
    t.planned_windows(tz, now, now + SignedDuration::from_hours(24 * 400))
        .into_iter()
        .find(|(k, s, _)| *s > now && t.done_at.binary_search(k).is_err())
        .map(|(k, _, _)| k)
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

/// Checks a checklist line off (`delta` +1) or back (−1); a counter takes any amount.
#[tauri::command(async)]
pub fn check_line(state: State<AppState>, uid: String, key: String, delta: i32) -> Res<()> {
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
    /// Start and end of the free window that has begun, if one has. No end if nothing
    /// is planned ahead.
    pub free_window: Option<(String, Option<String>)>,
    /// The day whose tasks it is for (at night possibly the day before).
    pub free_day: Option<String>,
    /// The running task, past its estimate and still not done.
    pub overrun: Option<OverrunDto>,
}

/// A running task past its estimate. Stays the same from round to round (no
/// minutes counting up), so it only rings anew when something changes.
#[derive(Serialize, Clone, PartialEq)]
pub struct OverrunDto {
    pub task_uid: String,
    pub task: String,
    pub estimate_min: i64,
    /// When the estimate ran out.
    pub since: String,
}

impl Alarms {
    fn any(&self) -> bool {
        !self.reminders.is_empty() || self.free_window.is_some() || self.overrun.is_some()
    }
}

#[derive(Serialize, Clone, PartialEq)]
pub struct AlertDto {
    pub task_uid: String,
    pub task: String,
    pub key: String,
    pub text: String,
    pub at: String,
}

/// The alarm across rounds: what rings, what waits, native reminders that came.
static BELL: Mutex<reminders::Bell> = Mutex::new(reminders::Bell::new());

fn bell() -> std::sync::MutexGuard<'static, reminders::Bell> {
    BELL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reminders of Google and Outlook events acknowledged here, for a day: nothing is stored
/// on such an event. Only on this device.
const ACKS: &str = "reminders.acks";

/// The bell, which knows what was acknowledged before the app was started again.
fn bell_of(v: &Vault) -> std::sync::MutexGuard<'static, reminders::Bell> {
    static READ: AtomicBool = AtomicBool::new(false);
    let mut bell = bell();
    if !READ.swap(true, Ordering::Relaxed) {
        bell.remember(stored_acks(v));
    }
    bell
}

fn stored_acks(v: &Vault) -> Vec<(String, String, Timestamp)> {
    v.meta(ACKS).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// A reminder was answered on this device.
fn acknowledged(v: &Vault, uid: &str, key: &str, now: Timestamp) -> Res<()> {
    let mut bell = bell_of(v);
    bell.ack(uid, key, now);
    v.set_meta(ACKS, &serde_json::to_vec(&bell.acks(now)).map_err(err)?).map_err(err)
}

/// What alerts at `now`, and when a reminder was last acknowledged (on any device).
fn alarms_of(v: &Vault, after: Timestamp, now: Timestamp) -> Res<(Alarms, Option<Timestamp>)> {
    let snap = v.snapshot_shared().map_err(err)?;
    let tz = v.tz().clone();
    let busy = BusySources::collect(
        snap.values(),
        &tz,
        now - SignedDuration::from_hours(48),
        now + SignedDuration::from_hours(24),
    )
    .for_scheduler();
    let mut reminders: Vec<_> = bell_of(v)
        .reminders(kaboome_core::goal::all_settled(&snap, &tz).iter().map(|i| &**i), &tz, &busy, after, now)
        .into_iter()
        .map(|a| AlertDto { text: a.text_at(now), task_uid: a.task_uid, task: a.task, key: a.key, at: a.at.to_string() })
        .collect();
    // Mail reminders are device-local. Never put their text into a calendar record.
    if let Ok(rows) = kaboome_google::mail::client::actions::reminders(v) {
        for r in rows.into_iter().filter(|r| r.at <= now) {
            reminders.push(AlertDto {
                task_uid: format!("mail:{}", r.key),
                task: t!("mail.reminder"),
                key: r.key,
                text: r.header.title,
                at: r.at.to_string(),
            });
        }
    }
    let overrun = v.overrun(now).map_err(err)?.map(|o| OverrunDto {
        task_uid: o.task_uid,
        task: o.task,
        estimate_min: o.estimate.as_mins(),
        since: o.since.to_string(),
    });
    // Something runs: no free window then anyway.
    let free_window = v.free_window(now).map_err(err)?.map(|(s, e)| (s.to_string(), e.map(|e| e.to_string())));
    let free_day = match free_window {
        Some(_) => Some(kaboome_core::schedule::work_day(&v.states().map_err(err)?, now, v.tz()).to_string()),
        None => None,
    };
    let answered = reminders::last_ack(snap.values(), now).max(v.free_window_dismissed(now).map_err(err)?);
    Ok((Alarms { reminders, free_window, free_day, overrun }, answered))
}

/// What is alerting now, for the banner in the app.
#[tauri::command(async)]
pub fn alarms(state: State<AppState>) -> Res<Alarms> {
    let now = Timestamp::now();
    with_vault_wait(&state, |v| alarms_of(v, now - SignedDuration::from_mins(1), now).map(|a| a.0))
}

/// Acknowledges a reminder: it stops alerting here and, after the next sync,
/// on the other devices.
#[tauri::command(async)]
pub fn ack_reminder(state: State<AppState>, uid: String, key: String) -> Res<()> {
    let now = Timestamp::now();
    if uid.strip_prefix("mail:") == Some(key.as_str()) {
        if with_vault_wait(&state, |v| kaboome_google::mail::client::actions::acknowledge(v, &key).map_err(err))? {
            bell().ack(&uid, &key, now);
        }
        return Ok(());
    }
    with_vault_wait(&state, |v| {
        v.ack_reminder(&uid, &key, now).map_err(err)?;
        acknowledged(v, &uid, &key, now)
    })
}

/// "I need N more minutes" on a task past its estimate.
#[tauri::command(async)]
pub fn extend_overrun(state: State<AppState>, uid: String, minutes: i64) -> Res<()> {
    with_vault_wait(&state, |v| {
        v.extend_overrun(&uid, SignedDuration::from_mins(minutes.max(1)), Timestamp::now()).map_err(err)
    })?;
    bell().answered(Timestamp::now());
    Ok(())
}

/// Quiet about the running task's overrun until it stops.
#[tauri::command(async)]
pub fn mute_overrun(state: State<AppState>) -> Res<()> {
    with_vault_wait(&state, |v| v.mute_overrun().map_err(err))?;
    bell().answered(Timestamp::now());
    Ok(())
}

/// "Not now" about a free window: quiet until something else has come in between, after
/// the next sync on the other devices as well.
#[tauri::command(async)]
pub fn dismiss_free_window(state: State<AppState>) -> Res<()> {
    let now = Timestamp::now();
    with_vault_wait(&state, |v| v.dismiss_free_window(now, now).map_err(err))?;
    bell().answered(now);
    Ok(())
}

/// Whether this device rings for reminders (setting per device, default yes).
/// With several devices at hand, one can ring and the others stay quiet; the
/// banner in the app shows on all of them.
pub fn device_rings(v: &Vault) -> bool {
    v.meta("device.alerts").ok().flatten().as_deref() != Some(b"quiet")
}

#[tauri::command(async)]
pub fn device_alerts(state: State<AppState>) -> Res<bool> {
    with_vault_wait(&state, |v| Ok(device_rings(v)))
}

#[tauri::command(async)]
pub fn set_device_alerts(state: State<AppState>, ring: bool) -> Res<()> {
    with_vault_wait(&state, |v| v.set_meta("device.alerts", if ring { b"ring" } else { b"quiet" }).map_err(err))
}

/// How often the notifications are shown again (and the window comes to the
/// front, a silenced phone rings again) while nothing is done about them.
const REPEAT: SignedDuration = reminders::COOLDOWN;

/// A full round of the reminder loop, which also writes the widgets: every half minute.
const ROUND: SignedDuration = SignedDuration::from_secs(25);

/// How long the reminder loop sleeps, and whether it looks at the reminders after that:
/// every second while it rings here. However it is answered then (a task started, a break
/// entered, another device), it ends at once.
fn pause(ringing: bool) -> Duration {
    Duration::from_secs(if ringing { 1 } else { 5 })
}
fn looks(since_round: SignedDuration, ringing: bool) -> bool {
    ringing || since_round >= ROUND
}

/// Every half minute: reminders and free windows. Once the alarm rings it keeps
/// ringing (the sound, the banner in the app, the notifications again every
/// five minutes) until every reminder is acknowledged, a task is started… After
/// an answer nothing new rings for five minutes (`reminders::Bell`). Skips a
/// round while the folder is busy (sync) and catches up in the next one.
pub fn start_reminders(app: tauri::AppHandle, vault: Arc<Mutex<Option<Vault>>>) {
    std::thread::spawn(move || {
        take_over_alarm(&app);
        let mut last = Timestamp::now() - reminders::MISSED_FOR;
        let mut first = true;
        // What alerted last round, and when a notification was last shown.
        let mut state = Alarms::default();
        let mut shown: Option<Timestamp> = None;
        let mut widget = WidgetFiles::default();
        let mut tick: u32 = 0;
        let mut checked = Timestamp::now();
        loop {
            if tick > 0 {
                std::thread::sleep(pause(shown.is_some()));
            }
            tick += 1;
            // Check marks from the phone's widget are taken over within seconds;
            // reminders and the widget's agenda every 30 seconds.
            if cfg!(mobile)
                && let Ok(mut guard) = vault.try_lock()
                && let Some(v) = guard.as_mut()
                && (apply_widget_actions(&app, v) | apply_mail_actions(&app, v))
            {
                write_widget(&app, v, &mut widget);
                let _ = app.emit("changed", ());
            }
            // By the clock, not by rounds: on a sleeping phone the loop only runs
            // in the short moments KaboomeService wakes it.
            let now = Timestamp::now();
            let since = now.duration_since(checked);
            if tick > 1 && !looks(since, shown.is_some()) {
                continue;
            }
            let round = tick == 1 || since >= ROUND;
            if round {
                checked = now;
            }
            let loud: bool;
            let (current, last_ack) = {
                let Ok(guard) = vault.try_lock() else { continue };
                let Some(v) = guard.as_ref() else {
                    // Not open yet: the window does that, moments after the start.
                    last = last.max(now - reminders::MISSED_FOR);
                    continue;
                };
                if cfg!(mobile) && round {
                    write_widget(&app, v, &mut widget);
                }
                loud = device_rings(v);
                match alarms_of(v, last, now) {
                    Ok(a) => a,
                    Err(_) => continue,
                }
            };
            last = now;
            let changed = current != state;
            // A device set to quiet only shows the banner.
            let ring = bell().ring(current.any() && loud, last_ack, now);
            match ring {
                reminders::Ring::Ring { new } => {
                    let repeat = shown.is_none_or(|t| now.duration_since(t) >= REPEAT);
                    if new || changed || repeat {
                        notify(&app, &current);
                        shown = Some(now);
                    }
                }
                reminders::Ring::Quiet | reminders::Ring::Wait(_) => {
                    if shown.is_some() || (changed && !current.any()) {
                        quiet(&app);
                    }
                    shown = None;
                }
            }
            // What was left behind is in the new alarm now, or answered. In the calm after an
            // answer it is not yet: the app may end before that rings.
            if first && !matches!(ring, reminders::Ring::Wait(_)) {
                first = false;
                forget_left(&app);
            }
            if changed {
                let _ = app.emit("alarms", &current);
                state = current;
            }
        }
    });
}

/// Loud like a call: on a phone a full-screen alarm that rings until it is
/// answered (`KaboomeService.kt` reads `alarm.json`); on a computer the window
/// comes to the front, the Dock icon bounces and the app rings (`ring` event).
/// Plus the notifications, which stay in the list.
fn notify(app: &tauri::AppHandle, alarms: &Alarms) {
    let mut tasks: Vec<&str> = alarms.reminders.iter().map(|a| a.task_uid.as_str()).collect();
    tasks.dedup();
    let mut lines: Vec<(String, String)> = Vec::new();
    for uid in tasks {
        let mine: Vec<&AlertDto> = alarms.reminders.iter().filter(|a| a.task_uid == uid).collect();
        let body: Vec<String> = mine.iter().map(|a| a.text.clone()).collect();
        if !cfg!(mobile) {
            let _ = app.notification().builder().title(&mine[0].task).body(body.join("\n")).show();
        }
        lines.push((mine[0].task.clone(), body.join(" · ")));
    }
    if let Some(o) = &alarms.overrun {
        let body = t!("app.overrunBody", mins = o.estimate_min);
        if !cfg!(mobile) {
            let _ = app.notification().builder().title(&o.task).body(&body).show();
        }
        lines.insert(0, (o.task.clone(), body));
    }
    if alarms.free_window.is_some() {
        if !cfg!(mobile) {
            let _ = app.notification().builder().title(t!("app.freeWindowTitle")).body(t!("app.freeWindowBody")).show();
        }
        lines.push((t!("app.freeWindowTitle"), t!("app.freeWindowBody")));
    }
    ring(app, alarms, &lines);
}

/// Counts on from the time of the start: the phone takes an alarm with the number of the
/// last one for the same, also if that is from before the app was started again.
static RINGS: std::sync::LazyLock<std::sync::atomic::AtomicU64> =
    std::sync::LazyLock::new(|| (Timestamp::now().as_millisecond().max(0) as u64).into());

fn next_ring() -> u64 {
    RINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// What the phone's alarm screen shows and acknowledges (`alarm.json`).
#[derive(Serialize)]
struct Ring<'a> {
    /// Counts up with every round that should ring.
    ring: u64,
    title: String,
    lines: Vec<(String, String)>,
    /// The reminders "done" acknowledges: (task or occurrence uid, key).
    acks: Vec<(&'a str, &'a str)>,
    /// The task past its estimate: the alarm screen offers more time first.
    overrun: Option<&'a OverrunDto>,
    /// A free window: the alarm screen offers "Not now".
    free: bool,
}

fn ring(app: &tauri::AppHandle, alarms: &Alarms, lines: &[(String, String)]) {
    let n = next_ring();
    if cfg!(mobile) {
        use tauri::Manager;
        let Ok(dir) = app.path().app_data_dir() else { return };
        let data = Ring {
            ring: n,
            title: lines.first().map(|l| l.0.clone()).unwrap_or_default(),
            lines: lines.to_vec(),
            acks: alarms.reminders.iter().map(|a| (a.task_uid.as_str(), a.key.as_str())).collect(),
            overrun: alarms.overrun.as_ref(),
            free: alarms.free_window.is_some(),
        };
        let Ok(json) = serde_json::to_string(&data) else { return };
        let tmp = dir.join(".alarm.json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("alarm.json"));
        }
        return;
    }
    #[cfg(desktop)]
    {
        use tauri::Manager;
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.show();
            let _ = w.unminimize();
            let _ = w.set_focus();
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
        }
    }
    let _ = app.emit("ring", n);
}

/// Which reminders an `alarm.json` is about: (task or occurrence uid, key).
fn reminders_in(alarm: &str) -> Vec<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Left {
        acks: Vec<(String, String)>,
    }
    serde_json::from_str::<Left>(alarm).map(|l| l.acks).unwrap_or_default()
}

/// The alarm the app left behind when it ended (an update, or Android needed the memory):
/// perhaps answered since on another device, so it goes. What still waits rings anew.
fn take_over_alarm(app: &tauri::AppHandle) {
    if cfg!(mobile) {
        use tauri::Manager;
        if let Ok(dir) = app.path().app_data_dir() {
            bell().resume(set_aside(&dir));
        }
    }
}

/// Out of the phone's sight, but kept until it rings anew or is answered (`forget_left`): the
/// app may end again before that. Returns the reminders in it and in one set aside earlier.
fn set_aside(dir: &std::path::Path) -> Vec<(String, String)> {
    let (alarm, aside) = (dir.join("alarm.json"), dir.join(LEFT));
    let mut left: Vec<_> = std::fs::read_to_string(&aside).map(|a| reminders_in(&a)).unwrap_or_default();
    if let Ok(a) = std::fs::read_to_string(&alarm) {
        left.extend(reminders_in(&a));
        left.sort();
        left.dedup();
        let _ = std::fs::write(&aside, serde_json::json!({ "acks": left }).to_string());
        let _ = std::fs::remove_file(&alarm);
    }
    left
}

const LEFT: &str = ".alarm.left.json";

fn forget_left(app: &tauri::AppHandle) {
    if cfg!(mobile) {
        use tauri::Manager;
        if let Ok(dir) = app.path().app_data_dir() {
            let _ = std::fs::remove_file(dir.join(LEFT));
        }
    }
}

fn remove_alarm(app: &tauri::AppHandle) {
    if cfg!(mobile) {
        use tauri::Manager;
        if let Ok(dir) = app.path().app_data_dir() {
            let _ = std::fs::remove_file(dir.join("alarm.json"));
        }
    }
}

/// Nothing alerts any more: the phone's alarm stops ringing.
fn quiet(app: &tauri::AppHandle) {
    remove_alarm(app);
    let _ = app.emit("ring", 0u64);
}

/// The agenda for the Android home screen widget: the running task with its
/// checklist, then what is on from today through the planning horizon (see
/// `widget_days`), as rows the widget (Kotlin,
/// `KaboomeWidgetService`) shows as they are. Written to `widget.json` in the
/// app's data folder; only on phones. Rows with `check` can be checked off in the
/// widget: it queues the action in `widget-actions.jsonl`, see `apply_widget_actions`.
#[derive(Serialize, PartialEq)]
struct WidgetData {
    title: String,
    /// When this was written (local time), shown next to the refresh button.
    updated: String,
    rows: Vec<WidgetRow>,
    /// The "Today" widget: today's tasks and habits, see `widget_today`.
    tasks: Vec<WidgetRow>,
}

#[derive(Serialize, PartialEq, Default, Clone)]
struct WidgetRow {
    /// "running" (the task worked on now), "line" (one of its checklist lines),
    /// "day" (a heading) or "item"
    kind: &'static str,
    text: String,
    /// Headings of the agenda: their day, `YYYY-MM-DD` (the small widget leaves out today's).
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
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
    /// Events: the key of their details in `widget-details.json` (tapping the row
    /// shows them, `EventActivity`).
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// What the widget's details screen shows of an event, by UID, in
/// `widget-details.json`: written apart from `widget.json` and only when it
/// changes, since the widget redraws from `widget.json` and needs none of it.
/// Only what the screen shows; long notes and guest lists are cut short.
#[derive(Serialize, PartialEq, Default)]
struct WidgetDetail {
    title: String,
    /// The calendar's name.
    calendar: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    location: String,
    /// Plain text or HTML (Google), as the calendar has it.
    #[serde(skip_serializing_if = "String::is_empty")]
    notes: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    organizer: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    guests: Vec<WidgetGuest>,
    /// How many guests were left out (`WIDGET_GUESTS`).
    #[serde(skip_serializing_if = "is_zero")]
    more: usize,
    /// The video call (https only).
    #[serde(skip_serializing_if = "String::is_empty")]
    meet: String,
    /// `kaboome://open/<ref>`, to open the event in the app.
    #[serde(skip_serializing_if = "String::is_empty")]
    open: String,
}

#[derive(Serialize, PartialEq)]
struct WidgetGuest {
    /// The name, or the address without `mailto:`.
    name: String,
    /// iCalendar PARTSTAT (ACCEPTED, DECLINED, TENTATIVE, NEEDS-ACTION) or empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    status: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    optional: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// At most this many agenda rows (events and focus time).
const WIDGET_ROWS: usize = 200;
/// At most this many guests per event, and characters of notes.
const WIDGET_GUESTS: usize = 40;
const WIDGET_NOTES: usize = 1500;

/// How many days the widget's agenda reaches: the planning horizon, within reason.
fn widget_days(v: &Vault) -> i64 {
    (v.settings().horizon_days as i64).clamp(7, 31)
}

fn without_mailto(a: &str) -> &str {
    a.strip_prefix("mailto:").or_else(|| a.strip_prefix("MAILTO:")).unwrap_or(a)
}

fn widget_detail(v: &Vault, e: &kaboome_core::model::Event, link: &dyn Fn(&str) -> Option<String>) -> WidgetDetail {
    let guests: Vec<WidgetGuest> = e
        .attendees
        .iter()
        .map(|a| WidgetGuest {
            name: if a.name.trim().is_empty() {
                without_mailto(&a.address).to_owned()
            } else {
                a.name.trim().to_owned()
            },
            status: a.status.to_ascii_uppercase(),
            optional: a.optional,
            room: a.resource,
        })
        .filter(|g| !g.name.is_empty())
        .collect();
    let more = guests.len().saturating_sub(WIDGET_GUESTS);
    let mut notes: String = e.description.trim().chars().take(WIDGET_NOTES).collect();
    if notes.len() < e.description.trim().len() {
        notes.push('…');
    }
    WidgetDetail {
        title: e.summary.clone(),
        calendar: v.account_label(e.account),
        location: e.location.trim().to_owned(),
        notes,
        organizer: e.organizer.as_deref().map(|o| without_mailto(o).to_owned()).unwrap_or_default(),
        guests: guests.into_iter().take(WIDGET_GUESTS).collect(),
        more,
        meet: e.conference.clone().filter(|c| c.starts_with("https://")).unwrap_or_default(),
        open: link(&e.uid).unwrap_or_default(),
    }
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
    const COLORS: [&str; 8] = ["#2b7de0", "#d9592f", "#2b8f63", "#8659d0", "#cc4585", "#6b7285", "#a57a10", "#178a99"];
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

/// The time zone of this device, for what is shown. jiff notices within minutes if it changes.
fn device_zone(v: &Vault) -> TimeZone {
    TimeZone::try_system().unwrap_or_else(|_| v.tz().clone())
}

/// The widget's agenda and task list, and the details of the events in it.
/// `link` gives an item's deep link (it needs the keys). Days and times are those of
/// `here`, the zone of the device, like in the app. What repeats, and weekly goals, are
/// worked out in the zone of the planning, as everywhere.
fn widget_data(
    v: &Vault,
    now: Timestamp,
    here: &TimeZone,
    link: &dyn Fn(&str) -> Option<String>,
) -> Option<(WidgetData, std::collections::BTreeMap<String, WidgetDetail>)> {
    use kaboome_core::model::{BlockStatus, Item, Origin};
    use kaboome_core::schedule::day_of;
    let snap = v.snapshot_shared().ok()?;
    let tz = v.tz().clone();
    let hm = |t: Timestamp| t.to_zoned_datetime(here.clone()).strftime("%H:%M").to_string();
    let today = day_of(now, here);
    let from = today.to_zoned_datetime(here.clone()).ok()?.timestamp();
    let to = from + SignedDuration::from_hours(24 * widget_days(v));
    let mut details = std::collections::BTreeMap::new();
    let mut rows = Vec::new();
    let mut now_running = None;

    // The task worked on right now, with its checklist.
    let running = snap.values().find_map(|i| match i {
        Item::Block(b) if b.status == BlockStatus::Running => Some(b.clone()),
        _ => None,
    });
    if let Some(b) = &running
        && let Some(work_uid) = b.task_uid.clone()
        && let Some((t, occ)) = stored(&snap, &work_uid)
    {
        let row = WidgetRow {
            kind: "running",
            text: format!("▶ {}", t.summary),
            time: format!("{} {}", if de() { "seit" } else { "since" }, hm(b.start)),
            color: account_color(t.account.as_str()).into(),
            check: Some(WidgetAction { op: "task".into(), uid: work_uid.clone(), start: None, key: None }),
            ..Default::default()
        };
        // Checked off on another device while it ran here: no longer open.
        if !t.done && !occ.is_some_and(|o| t.done_at.binary_search(&o).is_ok()) {
            now_running = Some((work_uid.clone(), row.clone()));
        }
        rows.push(row);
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

    // (day, all day, start, row)
    let mut items: Vec<(jiff::civil::Date, bool, Timestamp, WidgetRow)> = Vec::new();
    for item in snap.values() {
        match item {
            Item::Event(e) => {
                let mut listed = false;
                for (s, end) in e.occurrences(&tz, from, to) {
                    // A whole day is kept as a date and read as from midnight in the planning's zone.
                    let day = day_of(s, if e.all_day { &tz } else { here });
                    let over = if e.all_day { day_of(end, &tz) <= today } else { end <= now };
                    if over {
                        continue;
                    }
                    listed = true;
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
                        detail: Some(e.uid.clone()),
                        ..Default::default()
                    };
                    items.push((day.max(today), e.all_day, s, row));
                }
                if listed {
                    details.insert(e.uid.clone(), widget_detail(v, e, link));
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
                items.push((day_of(b.start, here).max(today), false, b.start, row));
            }
            _ => {}
        }
    }
    items.sort_by(|a, b| (a.0, !a.1, a.2, &a.3.text).cmp(&(b.0, !b.1, b.2, &b.3.text)));
    let mut current: Option<jiff::civil::Date> = None;
    if items.len() > WIDGET_ROWS {
        items.truncate(WIDGET_ROWS);
        let keep: std::collections::BTreeSet<&str> = items.iter().filter_map(|i| i.3.detail.as_deref()).collect();
        details.retain(|uid, _| keep.contains(uid.as_str()));
    }
    for (day, _, _, row) in items {
        if current != Some(day) {
            current = Some(day);
            rows.push(WidgetRow {
                kind: "day",
                text: day_label(day, today),
                date: Some(day.to_string()),
                ..Default::default()
            });
        }
        rows.push(row);
    }
    let data = WidgetData {
        title: today.strftime("%-d").to_string(),
        updated: hm(now),
        rows,
        tasks: widget_today(v, &snap, today, now, here, now_running),
    };
    Some((data, details))
}

/// "2 of 3 this week", if the habit has a goal per week and `occurrence` is in this week.
fn goal_label(
    t: &Task,
    occurrence: Timestamp,
    snap: &std::collections::BTreeMap<String, Item>,
    tz: &TimeZone,
) -> Option<String> {
    let p = kaboome_core::goal::progress(&t.uid, occurrence, snap, tz)?;
    Some(t!("app.goalWeek", done = p.done, target = p.target))
}

/// A habit with this much more window than effort still has a fixed time.
const FIXED_TIME_SLACK: SignedDuration = SignedDuration::from_mins(15);

/// When a habit can be done: "07:00–21:00"; for a window of a day or more until when,
/// with the day unless that is today. Nothing if it is just the whole of today.
fn window_label(start: Timestamp, end: Timestamp, today: jiff::civil::Date, tz: &TimeZone) -> Option<String> {
    let (from, to) = (start.to_zoned_datetime(tz.clone()).datetime(), end.to_zoned_datetime(tz.clone()).datetime());
    let hm = |t: jiff::civil::DateTime| t.strftime("%H:%M").to_string();
    if to < from + SignedDuration::from_hours(24) {
        return Some(format!("{}–{}", hm(from), hm(to)));
    }
    let until = if de() { "bis" } else { "until" };
    // An end at midnight belongs to the day before.
    let midnight = to.time() == jiff::civil::Time::midnight();
    let last = if midnight { to.date().yesterday().ok()? } else { to.date() };
    match (last == today, midnight) {
        (true, true) => None,
        (true, false) => Some(format!("{until} {}", hm(to))),
        (false, true) => Some(format!("{until} {}", day_label(last, today))),
        (false, false) => Some(format!("{until} {}, {}", day_label(last, today), hm(to))),
    }
}

/// The rows of the "Today" widget: the task running now (`running`: its UID and row),
/// whatever its day, as in the app's list; then open tasks committed to today (or
/// earlier) and today's habits. What has no time today comes first, like all-day events; the rest
/// in the order of the day. Only the user gives a task a time, by tying it to a focus
/// block; focus time in general belongs to no task.
fn widget_today(
    v: &Vault,
    snap: &std::collections::BTreeMap<String, Item>,
    today: jiff::civil::Date,
    now: Timestamp,
    here: &TimeZone,
    running: Option<(String, WidgetRow)>,
) -> Vec<WidgetRow> {
    use kaboome_core::schedule::day_of;
    let tz = v.tz().clone();
    // Which occurrence of a habit is today's is up to the planning; elsewhere its days
    // begin at another hour.
    let planned_today = day_of(now, &tz);
    let me = v.member().ok().flatten();
    let runs = |uid: &str| running.as_ref().is_some_and(|(r, _)| r == uid);
    let hm = |t: Timestamp| t.to_zoned_datetime(here.clone()).strftime("%H:%M").to_string();
    let row = |t: &Task, uid: String, time: String| WidgetRow {
        kind: "item",
        text: t.summary.clone(),
        time,
        color: account_color(t.account.as_str()).into(),
        check: Some(WidgetAction { op: "task".into(), uid, start: None, key: None }),
        ..Default::default()
    };
    let mut tasks: Vec<(&Task, Option<(Timestamp, Timestamp)>)> = Vec::new();
    let mut habits: Vec<(Timestamp, bool, WidgetRow)> = Vec::new();
    for item in snap.values() {
        let Item::Task(t) = item else { continue };
        if t.done || t.by.as_deref().is_some_and(|by| Some(by) != me.as_deref()) {
            continue;
        }
        if !t.is_recurring() {
            if t.day.is_some_and(|d| d <= today) && !runs(&t.uid) {
                let block = t.block.as_ref().and_then(|b| snap.get(b)).and_then(|i| match i {
                    Item::Block(b) if day_of(b.start, here) == today => Some((b.start, b.end)),
                    _ => None,
                });
                tasks.push((t, block));
            }
            continue;
        }
        let t = kaboome_core::goal::settled(t, snap, &tz);
        for (key, start, end) in t.planned_windows(&tz, now, now + SignedDuration::from_hours(24)) {
            // One under way since yesterday (over midnight) is still up.
            let day = day_of(start, &tz);
            let uid = occurrence_uid(&t.uid, key);
            if day > planned_today || t.done_at.binary_search(&key).is_ok() || runs(&uid) {
                continue;
            }
            let window = window_label(start, end, today, here);
            let time = [window, goal_label(&t, key, snap, &tz)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let fixed = day == planned_today && end.duration_since(start) <= t.duration + FIXED_TIME_SLACK;
            habits.push((start, fixed, row(&t, uid, time)));
        }
    }
    // Like the task list in the app: without priority like a medium one.
    tasks.sort_by(|(a, _), (b, _)| {
        (a.effective_priority(), a.due, &a.summary).cmp(&(b.effective_priority(), b.due, &b.summary))
    });
    habits.sort_by(|a, b| (a.0, &a.2.text).cmp(&(b.0, &b.2.text)));
    let mut out: Vec<_> = running.into_iter().map(|(_, r)| r).collect();
    let mut timed = Vec::new();
    for (t, block) in tasks {
        match block {
            Some((start, end)) => timed.push((start, row(t, t.uid.clone(), format!("{}–{}", hm(start), hm(end))))),
            None => {
                let time = match (t.day, t.due) {
                    (Some(d), _) if d != today => day_label(d, today),
                    (_, Some(due)) => {
                        format!("{} {}", if de() { "fällig" } else { "due" }, day_label(day_of(due, here), today))
                    }
                    _ => String::new(),
                };
                out.push(row(t, t.uid.clone(), time));
            }
        }
    }
    for (start, fixed, r) in habits {
        if fixed { timed.push((start, r)) } else { out.push(r) }
    }
    timed.sort_by_key(|(start, _)| *start);
    out.extend(timed.into_iter().map(|(_, r)| r));
    out.truncate(80);
    out
}

/// What was last written for the widget, to write only what changed.
#[derive(Default)]
pub struct WidgetFiles {
    rows: Option<String>,
    details: Option<String>,
    mail: Option<String>,
    mail_failed: bool,
}

/// Writes the widget's agenda (`widget.json`) and the details of its events
/// (`widget-details.json`), each only if it changed since the last time. The
/// widget picks them up by itself (KaboomeService watches `widget.json`).
pub fn write_widget(app: &tauri::AppHandle, v: &Vault, last: &mut WidgetFiles) {
    use kaboome_core::keystore::Keystore;
    use tauri::Manager;
    // The keys for the deep links, if this device has them.
    let keys = kaboome_google::device::keystore(v).load(&AwsLc).ok().and_then(|k| k.derive(&AwsLc).ok());
    let link = |uid: &str| keys.as_ref().map(|k| kaboome_core::sync::deep_link(k, &AwsLc, uid));
    let Ok(dir) = app.path().app_data_dir() else { return };
    let write = |name: &str, json: String, last: &mut Option<String>| {
        if last.as_deref() == Some(json.as_str()) && dir.join(name).exists() {
            return;
        }
        let tmp = dir.join(format!(".{name}.tmp"));
        if std::fs::write(&tmp, &json).is_ok() && std::fs::rename(&tmp, dir.join(name)).is_ok() {
            *last = Some(json);
        }
    };
    if dir.join("mail-widget.enabled").exists() {
        match kaboome_google::mail::widget::snapshot(v) {
            Ok(data) => {
                last.mail_failed = false;
                write("mail-widget.json", data.to_string(), &mut last.mail);
            }
            Err(_) if !last.mail_failed => {
                last.mail_failed = true;
                crate::log_error(app, "mail widget", "Snapshot unavailable");
            }
            Err(_) => {}
        }
    } else {
        last.mail = None;
        last.mail_failed = false;
        let _ = std::fs::remove_file(dir.join("mail-widget.json"));
    }
    let Some((data, details)) = widget_data(v, Timestamp::now(), &device_zone(v), &link) else { return };
    // The details first: a row never points to details not written yet.
    if let Ok(json) = serde_json::to_string(&details) {
        write("widget-details.json", json, &mut last.details);
    }
    if let Ok(json) = serde_json::to_string(&data) {
        write("widget.json", json, &mut last.rows);
    }
}

// Each tap is an atomically published file; replay after a crash is harmless.
fn apply_mail_actions(app: &tauri::AppHandle, v: &mut Vault) -> bool {
    use tauri::Manager;
    let Ok(dir) = app.path().app_data_dir() else { return false };
    let Ok(files) = std::fs::read_dir(dir.join("mail-actions")) else { return false };
    let mut changed = false;
    for file in files.flatten() {
        let path = file.path();
        if path.extension().is_none_or(|ext| ext != "tap") {
            continue;
        }
        let Ok(line) = std::fs::read_to_string(&path) else { continue };
        if let Some((op, token)) = line.split_once(' ')
            && matches!(op, "accept" | "decline")
        {
            match kaboome_google::mail::widget::decide(v, token, op == "accept") {
                Ok(applied) => changed |= applied,
                Err(e) => crate::log_error(app, "mail widget", &e.to_string()),
            }
        }
        let _ = std::fs::remove_file(path);
    }
    if changed {
        crate::autosync::request();
    }
    changed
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
    let _gate = v.exclusive();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(a) = serde_json::from_str::<QueuedAction>(line) else { continue };
        let at =
            Timestamp::from_millisecond(a.at).ok().filter(|t| *t <= Timestamp::now()).unwrap_or_else(Timestamp::now);
        let r = match a.action.op.as_str() {
            // The refresh button: a whole sync (Google/Outlook), like the app's Sync.
            // Aside, on the sync's own connection: the folder stays free.
            "sync" => {
                crate::autosync::request();
                Ok(())
            }
            // "Done" on the phone's alarm screen.
            "ack" if a.action.uid.starts_with("mail:") && a.action.uid.strip_prefix("mail:") == a.action.key.as_deref() => {
                if kaboome_google::mail::client::actions::acknowledge(v, &a.action.uid[5..]).unwrap_or(false) {
                    bell().ack(&a.action.uid, &a.action.uid[5..], Timestamp::now());
                    any = true;
                }
                continue;
            }
            "ack" => match &a.action.key {
                Some(key) => {
                    let now = Timestamp::now();
                    if let Err(e) = acknowledged(v, &a.action.uid, key, now) {
                        crate::log_error(app, "reminder", &e);
                    }
                    v.ack_reminder(&a.action.uid, key, now)
                }
                None => continue,
            },
            // The alarm screen of a task past its estimate: more time, or quiet.
            "extend" => {
                bell().answered(Timestamp::now());
                v.extend_overrun(&a.action.uid, SignedDuration::from_mins(a.delta.max(1) as i64), at)
            }
            "mute" => {
                bell().answered(Timestamp::now());
                v.mute_overrun()
            }
            // "Not now" about a free window. The other devices should fall silent soon.
            "free" => {
                bell().answered(Timestamp::now());
                let r = v.dismiss_free_window(at, Timestamp::now());
                crate::autosync::request();
                r
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use kaboome_core::model::{Account, Event, Origin, Transp};

    /// A vault in a temporary folder, removed afterwards.
    struct TempVault(std::path::PathBuf, Vault);

    impl TempVault {
        fn new() -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "kaboome-test-habits-{}-{n}-{}",
                std::process::id(),
                Timestamp::now().as_nanosecond()
            ));
            let v = Vault::init(&dir).unwrap();
            TempVault(dir, v)
        }
    }

    impl Drop for TempVault {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tz() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn ts(s: &str) -> Timestamp {
        format!("{s}+01:00").parse().unwrap()
    }

    fn task(uid: &str, notes: &str) -> Task {
        Task {
            uid: uid.into(),
            account: Account::PRIVATE,
            summary: "Health".into(),
            description: notes.into(),
            priority: 0,
            duration: SignedDuration::from_mins(20),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: None,
            due: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        }
    }

    fn daily(uid: &str, notes: &str) -> Task {
        Task {
            earliest: Some(ts("2026-12-02T06:00:00")),
            due: Some(ts("2026-12-02T21:00:00")),
            rrule: Some("FREQ=DAILY".into()),
            ..task(uid, notes)
        }
    }

    fn event(uid: &str, origin: Origin, start: Timestamp) -> Event {
        Event {
            uid: uid.into(),
            account: Account::PRIVATE,
            origin,
            summary: "Dentist".into(),
            location: String::new(),
            description: String::new(),
            start,
            end: start + SignedDuration::from_hours(1),
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: Transp::Busy,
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
            invite: kaboome_core::model::Invite::Private,
            host: None,
            fixed: false,
        }
    }

    #[test]
    fn checklist_lines_show_their_state_and_reminders_in_words() {
        let mut t = task("t", "- [ ] Pills ⏰18:00\n- [0/8] Water ⏰90m\n- [0/2h] Copy-editing\n  - [x] Done already");
        let water = checklist::parse(&t.description).unwrap()[1].key.clone();
        for at in ["2026-12-02T08:00:00", "2026-12-02T09:00:00", "2026-12-02T10:00:00"] {
            t.ticks.push(checklist::Tick { at: ts(at), occurrence: None, key: water.clone(), op: Op::Add(1) });
        }
        let c = checklist_of(&t, None);
        assert_eq!(c.error, None);
        let got: Vec<_> = c.lines.iter().map(|l| (l.label.as_str(), l.kind, l.done, l.count, l.target, l.indent)).collect();
        assert_eq!(
            got,
            vec![
                ("Pills", "check", false, 0, 1, 0),
                ("Water", "count", false, 3, 8, 0),
                ("Copy-editing", "time", false, 0, 1, 0),
                ("Done already", "check", true, 1, 1, 2),
            ]
        );
        assert_eq!(c.lines[0].reminders, vec!["⏰ 18:00"]);
        assert_eq!(c.lines[1].reminders, vec!["⏰ every 1 h 30 min without a check"]);
        assert_eq!((c.lines[2].estimate_min, c.lines[2].remaining_min), (120, 120));
        assert_eq!(c.remaining_min, 120, "only open time lines count");
    }

    #[test]
    fn reminders_are_described_like_the_chips_in_the_app() {
        let d = |notes: &str| checklist::parse(notes).unwrap()[0].reminders.iter().map(describe).collect::<Vec<_>>();
        assert_eq!(d("- [ ] A ⏰20:00/30m"), vec!["⏰ from 20:00, every 30 min"]);
        assert_eq!(d("- [0/8] A ⏰3@+30m"), vec!["⏰ 3 by 30 min after the day starts"]);
        assert_eq!(d("- [ ] A ⏰-2dT09:00"), vec!["⏰ 2 d before due, 09:00"]);
        assert_eq!(d("- [ ] A ⏰-2h"), vec!["⏰ 2 h before due"]);
        assert_eq!(d("- [ ] A ⏰2027-01-13"), vec!["⏰ 2027-01-13"]);
        assert_eq!(d("- [ ] A ⏰2027-01-13T09:30"), vec!["⏰ 2027-01-13 09:30"]);
    }

    #[test]
    fn broken_notes_of_own_items_are_an_error_but_native_ones_are_read_leniently() {
        let notes = "- [ ] Pills ⏰nonsense";
        let c = checklist_of(&task("t", notes), None);
        assert!(c.error.is_some() && c.lines.is_empty());
        let mut e = event("e", Origin::Google, ts("2026-12-02T14:00:00"));
        e.description = format!("{notes}\n- [ ] Insurance card");
        let c = event_checklist(&e, e.start);
        assert_eq!(c.error, None);
        assert!(c.lines.iter().any(|l| l.label == "Insurance card"));
        e.origin = Origin::Local;
        assert!(event_checklist(&e, e.start).error.is_some());
    }

    #[test]
    fn the_current_occurrence_is_the_open_one_else_the_next_else_the_last() {
        let tz = tz();
        let t = daily("h", "");
        // In the window of Dec 3 (06:00–21:00).
        assert_eq!(current_occurrence(&t, &tz, ts("2026-12-03T12:00:00")), Some(ts("2026-12-03T06:00:00")));
        // In the evening: the next morning's.
        assert_eq!(current_occurrence(&t, &tz, ts("2026-12-03T22:00:00")), Some(ts("2026-12-04T06:00:00")));
        // A series that ended: its last one.
        let ended = Task { rrule: Some("FREQ=DAILY;COUNT=2".into()), ..t.clone() };
        assert_eq!(current_occurrence(&ended, &tz, ts("2026-12-06T12:00:00")), Some(ts("2026-12-03T06:00:00")));
        // The next open one skips occurrences already checked off.
        let done = Task { done_at: vec![ts("2026-12-04T06:00:00")], ..t };
        assert_eq!(next_open_occurrence(&done, &tz, ts("2026-12-03T12:00:00")), Some(ts("2026-12-05T06:00:00")));
    }

    #[test]
    fn occurrence_uids_lead_back_to_their_series() {
        let mut snap = std::collections::BTreeMap::new();
        snap.insert("h".to_owned(), Item::Task(daily("h", "")));
        snap.insert("e".to_owned(), Item::Event(event("e", Origin::Local, ts("2026-12-02T14:00:00"))));
        let start = ts("2026-12-03T06:00:00");
        let uid = occurrence_uid("h", start);
        let (t, occ) = stored(&snap, &uid).unwrap();
        assert_eq!((t.uid.as_str(), occ), ("h", Some(start)));
        assert_eq!(stored(&snap, "h").map(|(t, o)| (t.uid.clone(), o)), Some(("h".into(), None)));
        assert!(stored(&snap, "e").is_none(), "events are no tasks");
        assert!(stored(&snap, "missing").is_none());
    }

    #[test]
    fn account_colours_follow_the_rule_of_the_ui() {
        assert_eq!(account_color("private"), "#2b7de0");
        assert_eq!(account_color("work"), "#d9592f");
        // h = h * 31 + c over the characters (wrapping), slot 2 + h % 6.
        let slot = |id: &str| 2 + (id.chars().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32)) % 6) as usize;
        let colors = ["#2b7de0", "#d9592f", "#2b8f63", "#8659d0", "#cc4585", "#6b7285", "#a57a10", "#178a99"];
        for id in ["club", "family-calendar-with-a-long-name", "äöü", ""] {
            assert_eq!(account_color(id), colors[slot(id)], "{id}");
        }
    }

    #[test]
    fn day_labels_name_today_and_tomorrow() {
        if de() {
            return; // another test switched the language; the English labels are checked here
        }
        let today: jiff::civil::Date = "2026-12-02".parse().unwrap();
        assert_eq!(day_label(today, today), "Today · Wed Dec 2");
        assert_eq!(day_label("2026-12-03".parse().unwrap(), today), "Tomorrow · Thu Dec 3");
        assert_eq!(day_label("2026-12-07".parse().unwrap(), today), "Mon Dec 7");
    }

    #[test]
    fn queued_widget_actions_read_with_defaults() {
        let a: QueuedAction =
            serde_json::from_str(r#"{"op":"ack","uid":"h~20261202T050000Z","key":"water","at":1764658800000}"#).unwrap();
        assert_eq!((a.action.op.as_str(), a.action.key.as_deref(), a.done, a.delta), ("ack", Some("water"), false, 0));
        assert_eq!(a.at, 1764658800000);
        let a: QueuedAction = serde_json::from_str(r#"{"op":"extend","uid":"t","done":true,"delta":15}"#).unwrap();
        assert_eq!((a.action.start, a.action.key, a.done, a.delta, a.at), (None, None, true, 15, 0));
        assert!(serde_json::from_str::<QueuedAction>(r#"{"uid":"t"}"#).is_err(), "an action needs an op");
    }

    /// The phone may still know the last alarm of the app before it was started again, and
    /// shows an alarm with the same number as the old one.
    #[test]
    fn no_alarm_has_the_number_of_one_before_the_app_was_started() {
        let before = Timestamp::now().as_millisecond() as u64 - 60_000;
        let (first, second) = (next_ring(), next_ring());
        assert!(first > before && second > first, "{first}, {second}");
    }

    /// What the loop sees a second after the user did what "free time" asks for (#233).
    #[test]
    fn starting_a_task_leaves_nothing_to_ring_for() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let now = Timestamp::now();
        let task = Task { rrule: None, earliest: None, due: None, ..daily("t", "") };
        v.save_user_item(&Item::Task(task), false).unwrap();
        let rings = |v: &Vault, at: Timestamp| alarms_of(v, at - SignedDuration::from_secs(1), at).unwrap().0.any();
        assert!(rings(v, now), "free time, and a task is open");
        v.start_work("t", now).unwrap();
        assert!(!rings(v, now + SignedDuration::from_secs(1)));

        let sec = SignedDuration::from_secs;
        assert!(looks(sec(1), true) && pause(true) == Duration::from_secs(1), "at once while it rings");
        assert!(!looks(sec(5), false) && looks(sec(25), false), "else every half minute");
    }

    #[test]
    fn an_alarm_left_behind_survives_a_second_end_of_the_app() {
        let tv = TempVault::new();
        let dir = tv.1.state_dir();
        let one = |uid: &str| (uid.to_owned(), "start".to_owned());
        assert!(set_aside(&dir).is_empty());
        std::fs::write(dir.join("alarm.json"), r#"{"ring":3,"acks":[["a","start"]]}"#).unwrap();
        assert_eq!(set_aside(&dir), [one("a")]);
        assert!(!dir.join("alarm.json").exists(), "the phone does not ring with it");
        // Ended before the first round; then once more after another alarm.
        assert_eq!(set_aside(&dir), [one("a")]);
        std::fs::write(dir.join("alarm.json"), r#"{"ring":4,"acks":[["a","start"],["b","start"]]}"#).unwrap();
        assert_eq!(set_aside(&dir), [one("a"), one("b")]);
    }

    #[test]
    fn a_reminder_that_came_while_the_app_was_not_running_rings_unless_answered() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let now = Timestamp::now();
        for (uid, ago) in [("just-now", 5), ("long-ago", 40)] {
            let mut e = event(uid, Origin::Google, now - SignedDuration::from_mins(ago));
            e.end = now + SignedDuration::from_hours(1);
            v.put_synced(&Item::Event(e), "1.0.later").unwrap();
        }
        let rings = |v: &Vault, after: Timestamp| -> Vec<String> {
            let mine = |a: &AlertDto| a.task_uid.starts_with("just-now") || a.task_uid.starts_with("long-ago");
            alarms_of(v, after, now).unwrap().0.reminders.into_iter().filter(mine).map(|a| a.task_uid).collect()
        };
        let found = rings(v, now - reminders::MISSED_FOR);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("just-now"));
        acknowledged(v, &found[0], "start", now).unwrap();
        assert!(rings(v, now - reminders::MISSED_FOR).is_empty());
        assert!(stored_acks(v).iter().any(|(uid, ..)| *uid == found[0]), "also after a restart");
    }

    #[test]
    fn the_alarm_file_has_the_shape_the_phone_reads() {
        let alarms = Alarms {
            reminders: vec![AlertDto {
                task_uid: "h~20261202T050000Z".into(),
                task: "Health".into(),
                key: "water".into(),
                text: "Water: nothing for 1 h 30 min".into(),
                at: "2026-12-02T07:30:00Z".into(),
            }],
            free_window: None,
            free_day: None,
            overrun: None,
        };
        let ring = Ring {
            ring: 7,
            title: "Health".into(),
            lines: vec![("Health".into(), "Water: nothing for 1 h 30 min".into())],
            acks: alarms.reminders.iter().map(|a| (a.task_uid.as_str(), a.key.as_str())).collect(),
            overrun: None,
            free: true,
        };
        assert_eq!(
            reminders_in(&serde_json::to_string(&ring).unwrap()),
            alarms.reminders.iter().map(|a| (a.task_uid.clone(), a.key.clone())).collect::<Vec<_>>(),
            "read again after a restart"
        );
        assert!(reminders_in("{\"ring\":").is_empty(), "cut off");
        let json: serde_json::Value = serde_json::to_value(&ring).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "ring": 7,
                "title": "Health",
                "lines": [["Health", "Water: nothing for 1 h 30 min"]],
                "acks": [["h~20261202T050000Z", "water"]],
                "overrun": null,
                "free": true,
            })
        );
        assert!(alarms.any());
        assert!(!Alarms::default().any());
    }

    #[test]
    fn alarms_take_along_what_is_due_within_five_minutes() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let tz = v.tz().clone();
        // Two lines of a task, three and seven minutes from now.
        let now = Timestamp::now();
        let hm = |t: Timestamp| t.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%dT%H:%M").to_string();
        let soon = now + SignedDuration::from_mins(3);
        let later = now + SignedDuration::from_mins(7);
        let notes = format!("- [ ] Pills ⏰{}\n- [ ] Plants ⏰{}", hm(soon), hm(later));
        v.save_user_item(&Item::Task(task("t", &notes)), false).unwrap();
        let (alarms, last) = alarms_of(v, now - SignedDuration::from_secs(30), now).unwrap();
        let texts: Vec<_> = alarms.reminders.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, vec!["Pills is still open"], "{texts:?}");
        assert_eq!(last, None);
        // Acknowledged ahead: it does not come back when it is due.
        let key = alarms.reminders[0].key.clone();
        v.ack_reminder("t", &key, now).unwrap();
        let at = soon + SignedDuration::from_secs(30);
        let (alarms, last) = alarms_of(v, at - SignedDuration::from_secs(30), at).unwrap();
        assert_eq!(alarms.reminders.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), vec!["Plants is still open"]);
        assert!(last.is_some());
    }

    #[test]
    fn the_agenda_widget_lists_own_events_with_a_check_box() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let now = Timestamp::now();
        let start = now + SignedDuration::from_hours(1);
        v.save_user_item(&Item::Event(event("e", Origin::Local, start)), false).unwrap();
        let (w, details) = widget_data(v, now, &tz(), &|uid| Some(format!("kaboome://open/{uid}"))).unwrap();
        let dentist = w.rows.iter().find(|r| r.text == "Dentist").expect("the event is listed");
        assert_eq!(dentist.kind, "item");
        assert!(
            dentist.check.as_ref().is_some_and(|c| c.op == "event" && c.uid == "e"),
            "own events can be checked off"
        );
        let heading = w.rows.iter().find(|r| r.kind == "day").expect("under a day heading");
        assert_eq!(
            heading.date.as_deref().map(str::len),
            Some("2027-01-01".len()),
            "the small widget knows today by it"
        );
        let d = &details[dentist.detail.as_deref().expect("tapping it shows its details")];
        assert_eq!((d.title.as_str(), d.open.as_str()), ("Dentist", "kaboome://open/e"));
    }

    /// The planning is that of Berlin, the phone is in New York, on the day before the clocks
    /// change there (March 14; Berlin follows two weeks later).
    #[test]
    fn the_widgets_show_the_time_of_the_phone() {
        use kaboome_core::model::{Block, BlockStatus};
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let york = TimeZone::get("America/New_York").unwrap();
        let utc = |s: &str| s.parse::<Timestamp>().unwrap();
        let mut add = |uid: &str, start: &str, hours: i64, all_day: bool| {
            let mut e = event(&uid.replace(' ', "-"), Origin::Local, utc(start));
            (e.summary, e.end, e.all_day) = (uid.into(), utc(start) + SignedDuration::from_hours(hours), all_day);
            v.save_user_item(&Item::Event(e), false).unwrap();
        };
        // 13th, 22:00 in New York: in Berlin it is the 14th already.
        add("late", "2027-03-14T03:00:00Z", 1, false);
        add("after the change", "2027-03-14T14:00:00Z", 1, false);
        // The whole 13th: from midnight there, and from midnight in Berlin. And the 14th.
        add("made here", "2027-03-13T05:00:00Z", 24, true);
        add("made in Berlin", "2027-03-12T23:00:00Z", 24, true);
        add("tomorrow", "2027-03-13T23:00:00Z", 24, true);
        add("yesterday", "2027-03-11T23:00:00Z", 24, true);
        let mut paint = task("paint", "");
        (paint.summary, paint.day) = ("Paint".into(), Some("2027-03-13".parse().unwrap()));
        paint.block = Some("b".into());
        v.save_user_item(&Item::Task(paint), false).unwrap();
        let block = Block {
            uid: "b".into(),
            task_uid: Some("paint".into()),
            account: kaboome_core::model::Account::PRIVATE,
            summary: String::new(),
            start: utc("2027-03-14T01:00:00Z"),
            end: utc("2027-03-14T02:00:00Z"),
            transp: kaboome_core::model::Transp::Free,
            pinned: true,
            status: BlockStatus::Planned,
        };
        v.put_synced(&Item::Block(block), "1.0.later").unwrap();

        // 19:30 in New York, 00:30 on the 14th in Berlin.
        let w = widget_data(v, utc("2027-03-14T00:30:00Z"), &york, &|_| None).unwrap().0;
        assert_eq!((w.title.as_str(), w.updated.as_str()), ("13", "19:30"));
        let mut day = String::new();
        let mut agenda = Vec::new();
        for r in &w.rows {
            match &r.date {
                Some(d) => day = d[8..].to_owned(),
                None if r.detail.is_some() => agenda.push(format!("{day} {} {}", r.text, r.time)),
                None => {}
            }
        }
        let all_day = if de() { "ganztägig" } else { "all day" };
        assert_eq!(
            agenda,
            [
                format!("13 made here {all_day}"),
                format!("13 made in Berlin {all_day}"),
                "13 late 22:00–23:00".to_owned(),
                format!("14 tomorrow {all_day}"),
                "14 after the change 10:00–11:00".to_owned(),
            ]
        );
        let paint = w.tasks.iter().find(|r| r.text == "Paint").expect("committed to the 13th, which it still is");
        assert_eq!(paint.time, "20:00–21:00");
    }

    /// West of Berlin its next day begins in the evening. That is not today's habit twice.
    #[test]
    fn a_habit_is_listed_once_wherever_the_phone_is() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let utc = |s: &str| s.parse::<Timestamp>().unwrap();
        let mut water = task("water", "");
        water.summary = "Water".into();
        // From midnight to midnight in Berlin.
        (water.earliest, water.due) = (Some(utc("2026-12-01T23:00:00Z")), Some(utc("2026-12-02T23:00:00Z")));
        water.rrule = Some("FREQ=DAILY".into());
        v.put_synced(&Item::Task(water), "1.0.later").unwrap();
        let until = if de() { "bis" } else { "until" };
        let day = |s: &str| s.parse::<jiff::civil::Date>().unwrap();
        for (zone, time) in [
            ("Europe/Berlin", String::new()),
            ("Europe/London", format!("{until} 23:00")),
            ("America/New_York", format!("{until} 18:00")),
            ("Asia/Tokyo", format!("{until} {}, 08:00", day_label(day("2026-12-11"), day("2026-12-10")))),
        ] {
            let here = TimeZone::get(zone).unwrap();
            // Noon in Berlin, on the 10th everywhere here.
            let tasks = widget_data(v, utc("2026-12-10T11:00:00Z"), &here, &|_| None).unwrap().0.tasks;
            let listed: Vec<_> = tasks.iter().map(|r| (r.check.as_ref().unwrap().uid.as_str(), &r.time)).collect();
            let today = occurrence_uid("water", utc("2026-12-09T23:00:00Z"));
            assert_eq!(listed, [(today.as_str(), &time)], "{zone}");
        }
    }

    #[test]
    fn the_widget_lists_the_habits_of_today_until_they_are_done() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let tz = v.tz().clone();
        // Noon, so that the window below lies within one day.
        let day = kaboome_core::schedule::day_of(Timestamp::now(), &tz);
        let at = |h: i8| day.at(h, 0, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp();
        let mut sport = task("sport", "");
        sport.summary = "Sport".into();
        (sport.earliest, sport.due) = (Some(at(7)), Some(at(21)));
        sport.rrule = Some("FREQ=DAILY".into());
        sport.goal = Some(1);
        v.put_synced(&Item::Task(sport), "1.0.later").unwrap();
        let rows = |v: &Vault| {
            let tasks = widget_data(v, at(12), &tz, &|_| None).unwrap().0.tasks;
            tasks.into_iter().filter(|r| r.text == "Sport").collect::<Vec<_>>()
        };
        let row = &rows(v)[..];
        assert_eq!(row.len(), 1, "today's, not tomorrow's as well");
        assert_eq!(row[0].time, format!("07:00–21:00 · {}", t!("app.goalWeek", done = 0, target = 1)));
        let check = row[0].check.clone().unwrap();
        assert_eq!((check.op.as_str(), check.uid.as_str()), ("task", &*occurrence_uid("sport", at(7))));
        v.set_task_done(&check.uid, true).unwrap();
        assert!(rows(v).is_empty());
    }

    #[test]
    fn the_today_widget_puts_what_has_a_time_at_that_time_and_the_rest_on_top() {
        use kaboome_core::model::{Block, BlockStatus};
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let tz = v.tz().clone();
        let day = kaboome_core::schedule::day_of(Timestamp::now(), &tz);
        let at =
            |d: jiff::civil::Date, h: i8, m: i8| d.at(h, m, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp();
        let (yesterday, tomorrow) = (day.yesterday().unwrap(), day.tomorrow().unwrap());
        let mut put = |i: Item| v.put_synced(&i, "1.0.later").unwrap();
        for (uid, d) in [("b-today", day), ("b-yesterday", yesterday)] {
            put(Item::Block(Block {
                uid: uid.into(),
                task_uid: None,
                account: Account::PRIVATE,
                summary: String::new(),
                start: at(d, 14, 0),
                end: at(d, 15, 0),
                transp: Transp::Free,
                pinned: true,
                status: BlockStatus::Planned,
            }));
        }
        let named = |name: &str, day, block: Option<&str>| Task {
            summary: name.into(),
            day,
            block: block.map(Into::into),
            ..task(&name.replace(' ', "-"), "")
        };
        put(Item::Task(named("tied", Some(day), Some("b-today"))));
        put(Item::Task(named("free", Some(day), None)));
        put(Item::Task(Task { priority: 1, ..named("left over", Some(yesterday), Some("b-yesterday")) }));
        put(Item::Task(named("tomorrow", Some(tomorrow), None)));
        put(Item::Task(named("not committed", None, None)));
        put(Item::Task(Task { by: Some("someone else".into()), ..named("theirs", Some(day), None) }));
        // 20 minutes of effort each.
        for (name, from, to) in
            [("fixed", at(day, 13, 0), at(day, 13, 30)), ("any time", at(day, 6, 0), at(day, 21, 0))]
        {
            put(Item::Task(Task {
                earliest: Some(from),
                due: Some(to),
                rrule: Some("FREQ=DAILY".into()),
                ..named(name, None, None)
            }));
        }
        let rows = widget_data(v, at(day, 12, 0), &tz, &|_| None).unwrap().0.tasks;
        let rows: Vec<_> = rows.iter().map(|r| (r.text.as_str(), r.time.as_str())).collect();
        assert_eq!(
            rows,
            [
                ("left over", &*day_label(yesterday, day)),
                ("free", ""),
                ("any time", "06:00–21:00"),
                ("fixed", "13:00–13:30"),
                ("tied", "14:00–15:00"),
            ]
        );
    }

    #[test]
    fn the_today_widget_lists_the_running_task_first_and_once_whatever_its_day() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let tz = v.tz().clone();
        let day = kaboome_core::schedule::day_of(Timestamp::now(), &tz);
        let at = |d: jiff::civil::Date, h: i8| d.at(h, 0, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp();
        let tomorrow = day.tomorrow().unwrap();
        for (uid, d) in [("no day", None), ("tomorrow", Some(tomorrow)), ("today", Some(day)), ("other", Some(day))] {
            let t = Task { summary: uid.into(), day: d, ..task(&uid.replace(' ', "-"), "- [ ] a line") };
            v.put_synced(&Item::Task(t), "1.0.later").unwrap();
        }
        let sport = Task {
            summary: "sport".into(),
            earliest: Some(at(day, 7)),
            due: Some(at(day, 21)),
            rrule: Some("FREQ=DAILY".into()),
            ..task("sport", "")
        };
        v.put_synced(&Item::Task(sport), "1.0.later").unwrap();
        let rows = |v: &Vault| {
            let rows = widget_data(v, at(day, 12), &tz, &|_| None).unwrap().0.tasks;
            rows.into_iter().map(|r| (r.kind, r.text)).collect::<Vec<_>>()
        };
        let item = |s: &str| ("item", s.to_owned());
        assert_eq!(rows(v), [item("other"), item("today"), item("sport")]);
        let (sport_today, sport_tomorrow) =
            (occurrence_uid("sport", at(day, 7)), occurrence_uid("sport", at(tomorrow, 7)));
        for (uid, name, rest) in [
            ("no-day", "no day", &["other", "today", "sport"][..]),
            ("tomorrow", "tomorrow", &["other", "today", "sport"]),
            ("today", "today", &["other", "sport"]),
            (&sport_today, "sport", &["other", "today"]),
            (&sport_tomorrow, "sport", &["other", "today", "sport"]),
        ] {
            v.start_work(uid, at(day, 11)).unwrap();
            let mut expected = vec![("running", format!("▶ {name}"))];
            expected.extend(rest.iter().map(|r| item(r)));
            assert_eq!(rows(v), expected);
        }
        // Since when, by the clock of the phone.
        let york = TimeZone::get("America/New_York").unwrap();
        let since = at(day, 11).to_zoned_datetime(york.clone()).strftime("%H:%M").to_string();
        let first = widget_data(v, at(day, 12), &york, &|_| None).unwrap().0.tasks.swap_remove(0);
        assert!(first.kind == "running" && first.time.ends_with(&since), "{}", first.time);
    }

    #[test]
    fn the_window_of_a_habit_names_its_end_if_that_is_not_today() {
        let label = |from: &str, to: &str, today: &str| window_label(ts(from), ts(to), today.parse().unwrap(), &tz());
        let until = if de() { "bis" } else { "until" };
        let day = |d: &str, today: &str| day_label(d.parse().unwrap(), today.parse().unwrap());
        // 2026-12-07 is a Monday.
        let (mon, tue, wed) = ("2026-12-07", "2026-12-08", "2026-12-09");
        assert_eq!(label("2026-12-07T07:00:00", "2026-12-07T21:00:00", mon).unwrap(), "07:00–21:00");
        assert_eq!(label("2026-12-07T22:00:00", "2026-12-08T02:00:00", mon).unwrap(), "22:00–02:00");
        let long = |today| label("2026-12-07T07:00:00", "2026-12-09T21:00:00", today).unwrap();
        assert_eq!(long(mon), format!("{until} {}, 21:00", day(wed, mon)));
        assert_eq!(long(tue), format!("{until} {}, 21:00", day(wed, tue)));
        assert_eq!(long(wed), format!("{until} 21:00"));
        assert_eq!(label("2026-12-07T00:00:00", "2026-12-08T00:00:00", mon), None, "the whole day");
        let days = |today| label("2026-12-07T00:00:00", "2026-12-09T00:00:00", today);
        assert_eq!(days(mon), Some(format!("{until} {}", day(tue, mon))));
        assert_eq!(days(tue), None);
    }

    #[test]
    fn the_widget_reaches_past_a_week_and_brings_the_details_of_its_events() {
        use kaboome_core::model::Attendee;
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let now = Timestamp::now();
        let mut meeting = event("m", Origin::Google, now + SignedDuration::from_hours(24 * 12));
        meeting.summary = "Review".into();
        meeting.location = "Room 4, Berlin".into();
        meeting.description = "x".repeat(WIDGET_NOTES + 10);
        meeting.organizer = Some("mailto:boss@example.org".into());
        meeting.conference = Some("https://meet.google.com/abc-defg-hij".into());
        meeting.attendees = vec![
            Attendee {
                address: "mailto:ann@example.org".into(),
                name: "Ann".into(),
                status: "ACCEPTED".into(),
                ..Default::default()
            },
            Attendee {
                address: "mailto:bob@example.org".into(),
                status: "tentative".into(),
                optional: true,
                ..Default::default()
            },
            Attendee {
                address: "mailto:room4@example.org".into(),
                name: "Room 4".into(),
                resource: true,
                ..Default::default()
            },
        ];
        v.save_user_item(&Item::Event(meeting), false).unwrap();
        // Without the keys there is no deep link; the rest stays.
        let (w, details) = widget_data(v, now, &tz(), &|_| None).unwrap();
        let row = w.rows.iter().find(|r| r.text == "Review").expect("twelve days ahead is listed");
        let d = &details[row.detail.as_deref().unwrap()];
        assert_eq!(d.location, "Room 4, Berlin");
        assert_eq!(d.organizer, "boss@example.org");
        assert_eq!(d.meet, "https://meet.google.com/abc-defg-hij");
        assert_eq!(d.notes.chars().count(), WIDGET_NOTES + 1, "long notes are cut short");
        let guests: Vec<_> =
            d.guests.iter().map(|g| (g.name.as_str(), g.status.as_str(), g.optional, g.room)).collect();
        assert_eq!(
            guests,
            vec![
                ("Ann", "ACCEPTED", false, false),
                ("bob@example.org", "TENTATIVE", true, false),
                ("Room 4", "", false, true)
            ]
        );
        let json = serde_json::to_string(&details).unwrap();
        assert!(!json.contains("\"open\"") && !json.contains("\"more\""), "empty fields are left out: {json}");
        // Rows only name their details; the notes are not repeated in widget.json.
        assert!(!serde_json::to_string(&w).unwrap().contains("xxxx"));
    }

    #[test]
    fn a_widget_meeting_link_must_be_https() {
        let mut tv = TempVault::new();
        let v = &mut tv.1;
        let now = Timestamp::now();
        let mut e = event("e", Origin::Google, now + SignedDuration::from_hours(1));
        e.conference = Some("javascript:alert(1)".into());
        v.save_user_item(&Item::Event(e), false).unwrap();
        let (_, details) = widget_data(v, now, &tz(), &|_| None).unwrap();
        assert_eq!(details["e"].meet, "");
    }
}
