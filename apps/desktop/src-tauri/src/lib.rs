//! Kaboome app (desktop and Android): a thin command layer over `kaboome-core`.
//! All logic lives in the core; this file only maps it to the UI.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use jiff::{SignedDuration, Timestamp};
use kaboome_core::accounts::Provider;
use kaboome_core::crypto::AwsLc;
use kaboome_core::diff;
use kaboome_core::model::{Account, Block, BlockStatus, Event, Item, Origin, Task, Transp, split_occurrence};
use kaboome_core::vault::{Change, Vault};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_opener::OpenerExt;

use kaboome_core::t;

mod habits;

/// The Google client of the app (a "Desktop app" client; its secret is not
/// confidential, see Google's docs on installed apps). Empty if the build had none.
const GOOGLE_CLIENT: &str = include_str!(concat!(env!("OUT_DIR"), "/google_client.json"));
/// The Microsoft app registration (`{"client_id": …, "tenant": …}`, a public
/// client without secret). Empty if the build had none.
const OUTLOOK_CLIENT: &str = include_str!(concat!(env!("OUT_DIR"), "/outlook_client.json"));

type Res<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct AppState {
    /// Held for the whole sync; other commands do not wait but report "busy".
    vault: Arc<Mutex<Option<Vault>>>,
    /// A deep link that arrived before the UI was listening.
    pending_ref: Mutex<Option<String>>,
}

fn lock(state: &AppState) -> Res<MutexGuard<'_, Option<Vault>>> {
    match state.vault.try_lock() {
        Ok(g) => Ok(g),
        Err(TryLockError::WouldBlock) => Err(t!("app.busySync")),
        Err(TryLockError::Poisoned(_)) => Err(t!("app.internal")),
    }
}

/// The folder the app works on. On a phone: inside the app's private storage.
#[cfg(mobile)]
fn vault_dir(app: &tauri::AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_default().join("Kaboome")
}

/// The folder the app works on: `$KABOOME_DIR` (remembered for later starts, e.g.
/// via a deep link), else the remembered one, else `~/Kaboome` (see `default_vault_dir`).
#[cfg(desktop)]
fn vault_dir(app: &tauri::AppHandle) -> PathBuf {
    let remembered = app.path().app_config_dir().ok().map(|d| d.join("vault-dir"));
    if let Some(dir) = std::env::var_os("KABOOME_DIR").map(PathBuf::from) {
        if let Some(file) = &remembered {
            let _ = std::fs::create_dir_all(file.parent().expect("has a directory"));
            let _ = std::fs::write(file, dir.to_string_lossy().as_bytes());
        }
        return dir;
    }
    remembered
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|s| PathBuf::from(s.trim()))
        .unwrap_or_else(|| default_vault_dir(app))
}

/// `$HOME/Kaboome`. On Windows `HOME` is usually not set, so the user's profile
/// folder comes from the system (`C:\Users\<name>\Kaboome`).
#[cfg(desktop)]
fn default_vault_dir(app: &tauri::AppHandle) -> PathBuf {
    // `HOME` first: where it is set, the folder stays where earlier versions put it.
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| app.path().home_dir().ok())
        .unwrap_or_default()
        .join("Kaboome")
}

/// Earlier versions built the default folder from `HOME` alone. Where that is
/// not set (Windows), the folder ended up as a relative `Kaboome`, i.e. inside
/// the working directory: usually the install folder, which an uninstall may
/// remove. Moves such a folder to the new default once; if moving fails, the
/// app keeps using it where it is.
#[cfg(desktop)]
fn move_legacy_vault(app: &tauri::AppHandle) {
    if std::env::var_os("HOME").is_some() || std::env::var_os("KABOOME_DIR").is_some() {
        return;
    }
    let Ok(config) = app.path().app_config_dir() else { return };
    let remembered = config.join("vault-dir");
    let target = default_vault_dir(app);
    if remembered.exists() || target.exists() || !target.is_absolute() {
        return;
    }
    let candidates = [
        std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("Kaboome"))),
        std::env::current_dir().ok().map(|d| d.join("Kaboome")),
    ];
    let Some(old) = candidates.into_iter().flatten().find(|d| d.join(".kaboome").is_dir()) else { return };
    if std::fs::rename(&old, &target).is_err() {
        let _ = std::fs::create_dir_all(&config);
        let _ = std::fs::write(&remembered, old.to_string_lossy().as_bytes());
    }
}

/// Like `with_vault`, but waits for a running sync instead of giving up: for
/// changes the user made, which must not get lost. Only for commands that run
/// off the main thread (`#[tauri::command(async)]`), so the window stays responsive.
fn with_vault_wait<T>(state: &State<AppState>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<T> {
    let mut guard = state.vault.lock().map_err(|_| t!("app.internal"))?;
    let v = guard.as_mut().ok_or_else(|| t!("app.noFolder"))?;
    f(v)
}

fn with_vault<T>(state: &State<AppState>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<T> {
    let mut guard = lock(state)?;
    let v = guard.as_mut().ok_or_else(|| t!("app.noFolder"))?;
    f(v)
}

#[derive(Serialize)]
struct Status {
    dir: String,
    open: bool,
    /// A Kaboome folder exists but could not be opened (then no setup is offered).
    exists: bool,
    error: Option<String>,
    backend: String,
    accounts: Vec<AccountStatus>,
    pending: usize,
    /// Whether sign-in has an OAuth client, per provider.
    clients: Clients,
}

#[derive(Serialize, Default)]
struct Clients {
    google: bool,
    outlook: bool,
}

#[derive(Serialize)]
struct AccountStatus {
    account: String,
    name: String,
    /// "google" or "outlook".
    provider: &'static str,
    /// The mandatory private calendar (holds the data calendar, cannot be removed).
    private: bool,
    email: Option<String>,
    /// Name of the chosen calendar; `None` for the primary one.
    calendar: Option<String>,
    /// Signed in, but no calendar chosen yet.
    needs_calendar: bool,
    /// Signed in, but the provider rejected the login: sign in again.
    expired: bool,
}

#[tauri::command]
fn status(app: tauri::AppHandle, state: State<AppState>) -> Res<Status> {
    let dir = vault_dir(&app);
    let mut guard = lock(&state)?;
    if guard.is_none() {
        match Vault::open(&dir) {
            Ok(v) => *guard = Some(v),
            Err(e) => {
                return Ok(Status {
                    dir: dir.display().to_string(),
                    open: false,
                    exists: dir.join(".kaboome").exists(),
                    error: Some(e.to_string()),
                    backend: String::new(),
                    accounts: vec![],
                    pending: 0,
                    clients: Clients::default(),
                });
            }
        }
    }
    let v = guard.as_ref().expect("just opened");
    let cfg = v.meta("google").map_err(err)?.map(|c| String::from_utf8_lossy(&c).into_owned()).unwrap_or_default();
    let backend = if cfg.starts_with("mock:") {
        "Mock"
    } else if cfg.starts_with("oauth:") {
        "Google"
    } else {
        "-"
    };
    let accounts = v
        .accounts()
        .map_err(err)?
        .into_iter()
        .map(|info| {
            let a = info.id;
            let email = kaboome_google::device::email(v, a).ok().flatten();
            let chosen = kaboome_google::device::calendar(v, a).ok().flatten();
            AccountStatus {
                account: a.as_str().to_owned(),
                name: v.account_label(a),
                provider: info.provider.as_str(),
                private: a.is_private(),
                needs_calendar: email.is_some() && chosen.as_deref() == Some(""),
                expired: email.is_some() && kaboome_google::device::login_expired(v, a),
                calendar: chosen
                    .filter(|c| !c.is_empty())
                    .and_then(|_| kaboome_google::device::calendar_name(v, a).ok().flatten()),
                email,
            }
        })
        .collect();
    Ok(Status {
        dir: dir.display().to_string(),
        open: true,
        exists: true,
        error: None,
        backend: backend.into(),
        accounts,
        pending: v.review().map_err(err)?.len(),
        clients: Clients {
            google: kaboome_google::device::has_client(v, Provider::Google),
            outlook: kaboome_google::device::has_client(v, Provider::Outlook),
        },
    })
}

/// The UI language, for messages from the core (errors, review labels).
#[tauri::command]
fn set_locale(locale: String) {
    kaboome_core::i18n::set_lang(kaboome_core::i18n::Lang::parse(&locale));
}

/// Opens a web link (Meet, Google Calendar) in the browser. Only https.
#[tauri::command]
fn open_url(app: tauri::AppHandle, url: String) -> Res<()> {
    if !link_allowed(&url) {
        return Err(t!("app.badLink"));
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

/// Links the app opens: https, and links into other apps (`duolingo://…`,
/// from checklists in task notes). Never local files, scripts or plain http.
fn link_allowed(url: &str) -> bool {
    if url.contains(char::is_whitespace) || url.chars().any(char::is_control) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    let scheme = scheme.to_ascii_lowercase();
    let well_formed = !scheme.is_empty()
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c));
    let refused = ["http", "file", "javascript", "data", "vbscript", "about", "blob", "smb", "ftp", "kaboome"];
    well_formed && !rest.is_empty() && !refused.contains(&scheme.as_str())
}

/// First start on this device: a new folder with a new key. Returns the
/// recovery code, which the UI shows exactly once.
#[tauri::command]
fn setup_create(app: tauri::AppHandle, state: State<AppState>) -> Res<String> {
    let mut guard = lock(&state)?;
    if guard.is_some() {
        return Err(t!("app.alreadySetUp"));
    }
    let (v, code) = kaboome_google::device::create(&vault_dir(&app)).map_err(err)?;
    *guard = Some(v);
    Ok(code.to_string())
}

/// First start on another device: same key as an existing one.
#[tauri::command]
fn setup_join(app: tauri::AppHandle, state: State<AppState>, code: String) -> Res<()> {
    let mut guard = lock(&state)?;
    if guard.is_some() {
        return Err(t!("app.alreadySetUp"));
    }
    let v = kaboome_google::device::join(&vault_dir(&app), code.trim()).map_err(err)?;
    *guard = Some(v);
    Ok(())
}

/// To set up another device.
#[tauri::command(async)]
fn recovery_code(state: State<AppState>) -> Res<String> {
    with_vault_wait(&state, |v| kaboome_google::device::recovery_code(v).map(|c| c.to_string()).map_err(err))
}

/// A QR code for `text` (the recovery code, to set up a phone by scanning it),
/// as SVG. Dark modules on a light background, with the quiet zone around.
#[tauri::command]
fn qr_svg(text: String) -> Res<String> {
    let code = qrcode::QrCode::with_error_correction_level(text.trim().as_bytes(), qrcode::EcLevel::M).map_err(err)?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

/// A live account id from the UI.
fn account_of(v: &Vault, s: &str) -> Res<Account> {
    let a = Account::parse(s).ok_or_else(|| t!("app.unknownAccount"))?;
    if !v.accounts().map_err(err)?.iter().any(|i| i.id == a) {
        return Err(t!("app.unknownAccount"));
    }
    Ok(a)
}

/// Login in the system browser (Google or Microsoft, by the account's provider).
/// Waits (max. 5 minutes) for the redirect; the folder stays usable meanwhile
/// and is only locked for the last step.
#[tauri::command]
async fn login(app: tauri::AppHandle, state: State<'_, AppState>, account: String) -> Res<String> {
    let (account, client) = on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        Ok((a, kaboome_google::device::login_client(v, a).map_err(err)?))
    })
    .await?;
    let shared = Arc::clone(&state.vault);
    let log_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let open = |url: &str| app.opener().open_url(url, None::<&str>).is_ok();
        let token = kaboome_google::device::browser_login(&client, None, &open).map_err(err)?;
        let guard = shared.lock().map_err(|_| t!("app.internal"))?;
        let v = guard.as_ref().ok_or_else(|| t!("app.noFolder"))?;
        kaboome_google::device::finish_login(v, client, account, token).map_err(err)
    })
    .await
    .map_err(err)?;
    if let Err(e) = &result {
        log_error(&log_app, "login", e);
    }
    result
}

/// Appends an error to `login.log` in the app's log folder, for diagnosing
/// problems where no console is at hand (phones). Messages carry no secrets.
fn log_error(app: &tauri::AppHandle, what: &str, error: &str) {
    use std::io::Write;
    let Ok(dir) = app.path().app_log_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("login.log")) {
        let _ = writeln!(f, "{} {what}: {error}", Timestamp::now());
    }
}

/// Signs out and removes Kaboome's entries in that calendar. Returns a warning if
/// the provider was not reachable for the clean-up.
#[tauri::command]
async fn logout(state: State<'_, AppState>, account: String) -> Res<Option<String>> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::logout(v, a).map_err(err)
    })
    .await
}

#[tauri::command]
async fn calendars(state: State<'_, AppState>, account: String) -> Res<Vec<kaboome_core::google::CalendarChoice>> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::calendars(v, a).map_err(err)
    })
    .await
}

#[tauri::command]
async fn set_calendar(
    state: State<'_, AppState>,
    account: String,
    choice: kaboome_core::google::CalendarChoice,
) -> Res<()> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::set_calendar(v, a, &choice).map_err(err)
    })
    .await
}

fn provider_of(s: &str) -> Res<Provider> {
    Provider::parse(s).ok_or_else(|| t!("app.unknownProvider"))
}

/// Besides the Kaboome folder, client files (`client_secret_….json`,
/// `outlook_client.json`) are found next to the program (on Windows the
/// install folder, which also holds `OAUTH-SETUP.txt`) and in the app's
/// config folder.
fn client_dirs(app: &tauri::AppHandle) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(desktop)]
    dirs.extend(std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)));
    dirs.extend(app.path().app_config_dir().ok());
    dirs
}

/// A client file the user picked in the app (Google `client_secret_….json` or
/// Microsoft `{"client_id": …}`): checked and kept in the Kaboome folder.
#[tauri::command(async)]
fn import_client(state: State<AppState>, provider: String, json: String) -> Res<()> {
    let provider = provider_of(&provider)?;
    with_vault_wait(&state, |v| kaboome_google::device::import_client(v, provider, &json).map_err(err))
}

/// A new Kaboome calendar (not signed in yet). Returns its id.
#[tauri::command(async)]
fn add_account(state: State<AppState>, name: String, provider: String) -> Res<String> {
    let provider = provider_of(&provider)?;
    with_vault_wait(&state, |v| {
        kaboome_google::device::add_account(v, &name, provider).map(|a| a.to_string()).map_err(err)
    })
}

#[tauri::command(async)]
fn rename_account(state: State<AppState>, account: String, name: String) -> Res<()> {
    with_vault_wait(&state, |v| {
        let a = account_of(v, &account)?;
        v.update_account(a, Some(&name), None).map_err(err)
    })
}

#[tauri::command(async)]
fn set_account_provider(state: State<AppState>, account: String, provider: String) -> Res<()> {
    let provider = provider_of(&provider)?;
    with_vault_wait(&state, |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::set_provider(v, a, provider).map_err(err)
    })
}

/// Removes a calendar: signs it out, removes Kaboome's entries there; Kaboome's
/// own events and tasks in it move to the private calendar.
#[tauri::command]
async fn remove_account(state: State<'_, AppState>, account: String) -> Res<Option<String>> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::remove_account(v, a).map_err(err)
    })
    .await
}

/// Network work on the folder, off the UI thread (like sync). Waits for a
/// running sync instead of failing.
async fn on_vault<T: Send + 'static>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&mut Vault) -> Res<T> + Send + 'static,
) -> Res<T> {
    let shared = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = shared.lock().map_err(|_| t!("app.internal"))?;
        f(guard.as_mut().ok_or_else(|| t!("app.noFolder"))?)
    })
    .await
    .map_err(err)?
}

/// Something with a place in the calendar view.
#[derive(Serialize)]
struct CalItem {
    uid: String,
    kind: &'static str,
    title: String,
    location: String,
    start: String,
    end: String,
    all_day: bool,
    busy: bool,
    account: String,
    /// "google" for native events, "local" otherwise.
    origin: &'static str,
    encrypted: bool,
    pinned: bool,
    recurring: bool,
    /// May be moved/resized here (local events, blocks, Google events with edit rights).
    editable: bool,
    /// An invitation from someone else: removing it declines it.
    invited: bool,
    task_uid: Option<String>,
    /// Blocks: "planned", "missed" (planned, over, not worked on), "running"
    /// (reaches up to now; `end` is its start) or "worked". Empty for events.
    status: &'static str,
    /// Checked off: an event occurrence, or worked time.
    done: bool,
    /// Blocks: progress of the task's checklist (lines done, lines in total) and
    /// the first open line, the one to work on.
    lines_done: usize,
    lines_total: usize,
    next_line: Option<String>,
}

#[tauri::command]
fn calendar(state: State<AppState>, from: String, to: String) -> Res<Vec<CalItem>> {
    let (from, to): (Timestamp, Timestamp) = (from.parse().map_err(err)?, to.parse().map_err(err)?);
    with_vault(&state, |v| {
        let mut out = Vec::new();
        let tz = v.tz().clone();
        let now = Timestamp::now();
        let snap = v.snapshot_shared().map_err(err)?;
        for item in snap.values() {
            match item {
                // Recurring events appear once per occurrence.
                Item::Event(e) => {
                    for (s, end) in e.occurrences(&tz, from, to) {
                        out.push(CalItem {
                            uid: e.uid.clone(),
                            kind: "event",
                            title: e.summary.clone(),
                            location: e.location.clone(),
                            start: s.to_string(),
                            end: end.to_string(),
                            all_day: e.all_day,
                            busy: e.transp == Transp::Busy,
                            account: e.account.to_string(),
                            origin: if e.origin == Origin::Google { "google" } else { "local" },
                            encrypted: e.encrypt,
                            pinned: false,
                            recurring: e.rrule.is_some(),
                            editable: e.editable && e.rrule.is_none(),
                            invited: e.invited,
                            task_uid: None,
                            status: "",
                            done: e.is_done_at(s),
                            lines_done: 0,
                            lines_total: 0,
                            next_line: None,
                        });
                    }
                }
                Item::Block(b) if b.span(now).1 > from && b.start < to => out.push({
                    let lines = habits::stored(&snap, &b.task_uid)
                        .map(|(t, occ)| habits::checklist_of(t, occ).lines)
                        .unwrap_or_default();
                    CalItem {
                        uid: b.uid.clone(),
                        kind: "block",
                        title: b.summary.clone(),
                        location: String::new(),
                        start: b.start.to_string(),
                        // Running: equal to `start`; the view stretches it to "now" itself,
                        // so the poll does not redraw the calendar every time.
                        end: b.end.to_string(),
                        all_day: false,
                        busy: b.transp == Transp::Busy,
                        account: b.account.to_string(),
                        origin: "local",
                        encrypted: true,
                        pinned: b.pinned,
                        recurring: false,
                        editable: true,
                        invited: false,
                        task_uid: Some(b.task_uid.clone()),
                        status: match b.status {
                            BlockStatus::Planned if b.is_missed(now) => "missed",
                            s => s.as_str(),
                        },
                        done: b.status == BlockStatus::Worked,
                        lines_done: lines.iter().filter(|l| l.done).count(),
                        lines_total: lines.len(),
                        next_line: lines.iter().find(|l| !l.done).map(|l| l.label.clone()),
                    }
                }),
                _ => {}
            }
        }
        Ok(out)
    })
}

#[derive(Serialize, Deserialize)]
struct TaskDto {
    /// Empty for a new task.
    uid: String,
    title: String,
    notes: String,
    account: String,
    priority: u8,
    duration_min: i64,
    min_chunk_min: i64,
    max_chunk_min: i64,
    due: Option<String>,
    earliest: Option<String>,
    done: bool,
    encrypt: bool,
    /// Read-only: planned minutes in the future, and whether the plan misses the due date.
    #[serde(default)]
    planned_min: i64,
    #[serde(default)]
    late: bool,
    #[serde(default)]
    next_block: Option<String>,
    /// Read-only: real work so far (a running block up to now), and since when
    /// work on it is going on, if it is.
    #[serde(default)]
    worked_min: i64,
    #[serde(default)]
    running_since: Option<String>,
    /// RRULE of a recurring task (habit); its window is `earliest`..`due` of the
    /// first occurrence.
    #[serde(default)]
    repeat: Option<String>,
    /// Read-only: what start, finish and check marks act on: the task itself, or
    /// for a recurring task its current occurrence (`<uid>~<start>`).
    #[serde(default)]
    work_uid: String,
    /// Read-only: the checklist in the notes, for the current occurrence.
    #[serde(default, skip_deserializing)]
    checklist: habits::ChecklistDto,
}

#[tauri::command]
fn tasks(state: State<AppState>) -> Res<Vec<TaskDto>> {
    with_vault(&state, |v| {
        let snap = v.snapshot_shared().map_err(err)?;
        let now = Timestamp::now();
        let blocks: Vec<&Block> =
            snap.values().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).collect();
        let mut out: Vec<TaskDto> = snap
            .values()
            .filter_map(|i| if let Item::Task(t) = i { Some(t) } else { None })
            .map(|t| {
                let occurrence = if t.is_recurring() { habits::current_occurrence(t, v.tz(), now) } else { None };
                let work_uid = occurrence.map_or_else(|| t.uid.clone(), |o| habits::occurrence_uid(&t.uid, o));
                let done = t.done || occurrence.is_some_and(|o| t.done_at.binary_search(&o).is_ok());
                let mine: Vec<&&Block> = blocks.iter().filter(|b| b.task_uid == work_uid).collect();
                let worked: SignedDuration = mine
                    .iter()
                    .filter(|b| b.is_actual())
                    .map(|b| {
                        let (s, e) = b.span(now);
                        e.duration_since(s)
                    })
                    .sum();
                // The plan from now on (the rest of a block under way included).
                let ahead: Vec<&&&Block> = mine.iter().filter(|b| !b.is_actual() && b.end > now).collect();
                let planned: SignedDuration = ahead.iter().map(|b| b.end.duration_since(b.start.max(now))).sum();
                let future = ahead.iter().map(|b| b.start).min();
                let running = mine.iter().find(|b| b.status == BlockStatus::Running).map(|b| b.start.to_string());
                // A recurring task is due at the end of its current occurrence's window.
                let due = occurrence.map_or(t.due, |o| t.occurrence(o).due);
                let late =
                    !done && (worked + planned < t.duration || due.is_some_and(|d| ahead.iter().any(|b| b.end > d)));
                TaskDto {
                    uid: t.uid.clone(),
                    title: t.summary.clone(),
                    notes: t.description.clone(),
                    account: t.account.as_str().into(),
                    priority: t.priority,
                    duration_min: t.duration.as_mins(),
                    min_chunk_min: t.min_chunk.as_mins(),
                    max_chunk_min: t.max_chunk.as_mins(),
                    due: t.due.map(|d| d.to_string()),
                    earliest: t.earliest.map(|d| d.to_string()),
                    done,
                    encrypt: t.encrypt,
                    planned_min: planned.as_mins(),
                    late,
                    next_block: future.map(|s| s.to_string()),
                    worked_min: worked.as_mins(),
                    running_since: running,
                    repeat: t.rrule.clone(),
                    work_uid,
                    checklist: habits::checklist_of(t, occurrence),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (a.done, a.priority.max(1), a.due.clone().unwrap_or_else(|| "~".into())).cmp(&(
                b.done,
                b.priority.max(1),
                b.due.clone().unwrap_or_else(|| "~".into()),
            ))
        });
        Ok(out)
    })
}

#[tauri::command(async)]
fn save_task(state: State<AppState>, task: TaskDto, allow_plaintext: bool) -> Res<String> {
    let parse = |s: &Option<String>| -> Res<Option<Timestamp>> {
        s.as_deref().filter(|s| !s.is_empty()).map(|s| s.parse().map_err(err)).transpose()
    };
    let uid = if task.uid.is_empty() { Vault::new_uid(&AwsLc).map_err(err)? } else { task.uid.clone() };
    let t = Task {
        uid: uid.clone(),
        account: Account::parse(&task.account).ok_or_else(|| t!("app.unknownAccount"))?,
        summary: task.title.trim().to_owned(),
        description: task.notes,
        priority: task.priority.min(9),
        duration: SignedDuration::from_mins(task.duration_min),
        min_chunk: SignedDuration::from_mins(task.min_chunk_min),
        max_chunk: SignedDuration::from_mins(task.max_chunk_min),
        earliest: parse(&task.earliest)?,
        due: parse(&task.due)?,
        done: task.done,
        encrypt: task.encrypt,
        rrule: task.repeat.clone().filter(|r| !r.trim().is_empty()),
        done_at: vec![],
        ticks: vec![],
    };
    if t.summary.is_empty() {
        return Err(t!("app.titleMissing"));
    }
    if t.duration <= SignedDuration::ZERO || t.min_chunk <= SignedDuration::ZERO || t.min_chunk > t.max_chunk {
        return Err(t!("app.checkChunks"));
    }
    if let (Some(s), Some(d)) = (t.earliest, t.due)
        && s >= d
    {
        return Err(t!("app.earliestBeforeDue"));
    }
    with_vault_wait(&state, |v| {
        account_of(v, t.account.as_str())?;
        let mut t = t;
        // What was checked off stays; the dialog does not carry it.
        if let Some(Item::Task(old)) = v.snapshot_shared().map_err(err)?.get(&t.uid) {
            (t.done_at, t.ticks) = (old.done_at.clone(), old.ticks.clone());
            if t.rrule.is_none() {
                t.done_at.clear();
            }
        }
        // The same checks as for a file in the folder (window, checklist, rule).
        let item = Item::Task(t);
        Item::from_ics(&item.to_ics(v.tz()), &item.rel_path(), v.tz())?;
        v.save_user_item(&item, allow_plaintext).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(uid)
    })
}

#[tauri::command(async)]
fn delete_task(state: State<AppState>, uid: String) -> Res<()> {
    with_vault_wait(&state, |v| {
        v.delete_user_item(&uid).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

/// An event for the editor and the details view. Google events carry their
/// details (read-only here) and can be edited where the user has the right.
#[derive(Serialize, Deserialize)]
struct EventDto {
    /// Empty for a new event.
    uid: String,
    title: String,
    location: String,
    notes: String,
    account: String,
    start: String,
    end: String,
    /// RRULE text (e.g. "FREQ=WEEKLY;BYDAY=TU"); empty for a single event.
    repeat: String,
    busy: bool,
    encrypt: bool,
    /// Whole days: `start` and `end` are local midnights, `end` exclusive.
    #[serde(default)]
    all_day: bool,
    #[serde(default)]
    origin: String,
    /// Read-only details (from Google).
    #[serde(default)]
    organizer: Option<String>,
    #[serde(default)]
    attendees: Vec<kaboome_core::model::Attendee>,
    #[serde(default)]
    conference: Option<String>,
    #[serde(default)]
    link: Option<String>,
    #[serde(default = "yes")]
    editable: bool,
    #[serde(default)]
    invited: bool,
    /// Read-only: the checklist in the notes, for this occurrence.
    #[serde(default, skip_deserializing)]
    checklist: habits::ChecklistDto,
    /// Opened from one occurrence of a series: its start (then `start`/`end` are
    /// that occurrence's). Saving or deleting can then mean just this one.
    #[serde(default)]
    occurrence: Option<String>,
}

fn yes() -> bool {
    true
}

#[tauri::command(async)]
fn get_event(state: State<AppState>, uid: String, occurrence: Option<String>) -> Res<EventDto> {
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    with_vault_wait(&state, |v| {
        let Some(Item::Event(mut e)) = v.snapshot().map_err(err)?.remove(&uid) else {
            return Err(t!("app.eventNotFound"));
        };
        // One occurrence of a series: shown with its own times.
        let occurrence = occurrence.filter(|_| e.rrule.is_some());
        if let Some(o) = occurrence {
            (e.start, e.end) = (o, o + e.end.duration_since(e.start));
        }
        let checklist = habits::event_checklist(&e, e.start);
        Ok(EventDto {
            occurrence: occurrence.map(|o| o.to_string()),
            uid: e.uid,
            title: e.summary,
            location: e.location,
            notes: e.description,
            account: e.account.as_str().into(),
            start: e.start.to_string(),
            end: e.end.to_string(),
            repeat: e.rrule.clone().unwrap_or_default(),
            busy: e.transp == Transp::Busy,
            encrypt: e.encrypt,
            all_day: e.all_day,
            origin: if e.origin == Origin::Google { "google".into() } else { "local".into() },
            organizer: e.organizer,
            attendees: e.attendees,
            conference: e.conference,
            link: e.link,
            editable: e.editable,
            invited: e.invited,
            checklist,
        })
    })
}

#[tauri::command(async)]
fn save_event(state: State<AppState>, event: EventDto, allow_plaintext: bool, only_this: Option<bool>) -> Res<String> {
    let start: Timestamp = event.start.parse().map_err(err)?;
    let end: Timestamp = event.end.parse().map_err(err)?;
    let occurrence: Option<Timestamp> = event.occurrence.as_deref().map(|o| o.parse().map_err(err)).transpose()?;
    if end <= start {
        return Err(t!("app.endAfterStart"));
    }
    if event.title.trim().is_empty() {
        return Err(t!("app.titleMissing"));
    }
    with_vault_wait(&state, |v| {
        let existing = if event.uid.is_empty() { None } else { v.snapshot().map_err(err)?.remove(&event.uid) };
        let (uid, old) = match existing {
            // Google events: what the editor shows; the next sync sends it to Google.
            Some(Item::Event(mut old)) if old.origin == Origin::Google => {
                if !old.editable {
                    return Err(t!("app.editInGoogle"));
                }
                old.summary = event.title.trim().to_owned();
                old.location = event.location;
                old.description = event.notes;
                (old.start, old.end, old.all_day) = (start, end, event.all_day);
                old.transp = if event.busy { Transp::Busy } else { Transp::Free };
                let uid = old.uid.clone();
                v.save_user_item(&Item::Event(old), false).map_err(err)?;
                v.replan(Timestamp::now()).map_err(err)?;
                return Ok(uid);
            }
            // Just this occurrence: it leaves the series and becomes an event of its own.
            Some(Item::Event(mut series))
                if series.rrule.is_some() && occurrence.is_some() && only_this == Some(true) =>
            {
                let mut one = series.detach(occurrence.unwrap_or(series.start), Vault::new_uid(&AwsLc).map_err(err)?);
                one.summary = event.title.trim().to_owned();
                (one.location, one.description) = (event.location, event.notes);
                (one.start, one.end, one.all_day) = (start, end, event.all_day);
                one.transp = if event.busy { Transp::Busy } else { Transp::Free };
                one.encrypt = event.encrypt;
                one.account = account_of(v, &event.account)?;
                if one.is_done_at(occurrence.unwrap_or(start)) {
                    one.done = vec![start];
                }
                for t in one.ticks.iter_mut() {
                    t.occurrence = Some(start);
                }
                let (uid, series_plain) = (one.uid.clone(), !series.encrypt);
                v.save_user_item(&Item::Event(series), series_plain).map_err(err)?;
                v.save_user_item(&Item::Event(one), allow_plaintext).map_err(err)?;
                v.replan(Timestamp::now()).map_err(err)?;
                return Ok(uid);
            }
            Some(Item::Event(old)) => (old.uid.clone(), Some(old)),
            Some(_) => return Err(t!("app.notEvent")),
            None => (Vault::new_uid(&AwsLc).map_err(err)?, None),
        };
        // The whole series, edited from one occurrence: the series moves by as
        // much as that occurrence did, its marks (left out, checked) along with it.
        let (start, end, exdates, done, ticks) = match old {
            Some(mut old) if old.rrule.is_some() => {
                if let Some(o) = occurrence {
                    old.shift(start.duration_since(o));
                    (old.start, old.start + end.duration_since(start), old.exdates, old.done, old.ticks)
                } else {
                    (start, end, old.exdates, old.done, old.ticks)
                }
            }
            // A single event keeps its check marks when it moves.
            Some(mut old) => {
                old.shift(start.duration_since(old.start));
                (start, end, vec![], old.done, old.ticks)
            }
            None => (start, end, vec![], vec![], vec![]),
        };
        let rrule = match event.repeat.trim() {
            "" => None,
            r => {
                // Only rules the core can expand are stored.
                kaboome_core::recur::parse(r)?;
                Some(r.trim_start_matches("RRULE:").to_owned())
            }
        };
        let e = Event {
            uid: uid.clone(),
            account: account_of(v, &event.account)?,
            origin: Origin::Local,
            summary: event.title.trim().to_owned(),
            location: event.location,
            description: event.notes,
            start,
            end,
            all_day: event.all_day,
            exdates: if rrule.is_some() { exdates } else { vec![] },
            rrule,
            transp: if event.busy { Transp::Busy } else { Transp::Free },
            encrypt: event.encrypt,
            organizer: None,
            attendees: vec![],
            conference: None,
            link: None,
            editable: true,
            invited: false,
            done,
            ticks,
        };
        v.save_user_item(&Item::Event(e), allow_plaintext).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(uid)
    })
}

/// Removes an event. Native events (Google/Outlook) are removed at the provider
/// on the next sync: deleted if they are the user's own, declined if they are an
/// invitation. Copies of a calendar this device does not reach stay read-only.
#[tauri::command(async)]
fn delete_event(state: State<AppState>, uid: String, occurrence: Option<String>) -> Res<()> {
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    with_vault_wait(&state, |v| {
        if v.is_read_only_copy(&uid).map_err(err)? {
            return Err(t!("app.deleteOnOtherDevice"));
        }
        // Just one occurrence of a series: it is left out.
        if let (Some(o), Some(Item::Event(mut e))) = (occurrence, v.snapshot().map_err(err)?.remove(&uid))
            && e.rrule.is_some()
            && e.origin == Origin::Local
        {
            e.exclude(o);
            let plain = !e.encrypt;
            v.save_user_item(&Item::Event(e), plain).map_err(err)?;
            v.replan(Timestamp::now()).map_err(err)?;
            return Ok(());
        }
        v.delete_user_item(&uid).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

/// Drag and drop in the calendar: a new time for an event or a task block.
/// A moved block stays where it was put (pinned); the plan adapts around it.
#[tauri::command(async)]
fn reschedule(state: State<AppState>, uid: String, start: String, end: String, occurrence: Option<String>) -> Res<()> {
    let start: Timestamp = start.parse().map_err(err)?;
    let end: Timestamp = end.parse().map_err(err)?;
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    if end <= start {
        return Err(t!("app.endAfterStart"));
    }
    with_vault_wait(&state, |v| {
        let item = match v.snapshot().map_err(err)?.remove(&uid) {
            Some(Item::Event(e)) if e.origin == Origin::Google && !e.editable => {
                return Err(t!("app.moveInGoogle"));
            }
            // One occurrence of a series moves alone, like "this event" in Google Calendar.
            Some(Item::Event(mut series)) if series.rrule.is_some() => {
                let Some(o) = occurrence else { return Err(t!("app.recurringInDialog")) };
                let mut one = series.detach(o, Vault::new_uid(&AwsLc).map_err(err)?);
                if one.is_done_at(o) {
                    one.done = vec![start];
                }
                for t in one.ticks.iter_mut() {
                    t.occurrence = Some(start);
                }
                (one.start, one.end) = (start, end);
                let plain = !series.encrypt;
                v.save_user_item(&Item::Event(series), plain).map_err(err)?;
                Item::Event(one)
            }
            Some(Item::Event(mut e)) => {
                // Check marks (keyed by the start) move along.
                e.shift(start.duration_since(e.start));
                e.end = end;
                Item::Event(e)
            }
            // Work going on: only its start can be corrected.
            Some(Item::Block(mut b)) if b.status == BlockStatus::Running => {
                (b.start, b.end) = (start.min(Timestamp::now()), start.min(Timestamp::now()));
                Item::Block(b)
            }
            // Worked time is corrected by hand; the plan never moves it anyway.
            Some(Item::Block(mut b)) if b.status == BlockStatus::Worked => {
                (b.start, b.end) = (start, end);
                Item::Block(b)
            }
            Some(Item::Block(mut b)) => {
                (b.start, b.end, b.pinned) = (start, end, true);
                Item::Block(b)
            }
            _ => return Err(t!("app.entryNotFound")),
        };
        // A copy of a plaintext series stays plaintext: no new consent needed.
        let plain = matches!(&item, Item::Event(e) if !e.encrypt);
        v.save_user_item(&item, plain).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

/// Starts work on a task now (whatever else runs stops).
#[tauri::command(async)]
fn start_task(state: State<AppState>, uid: String) -> Res<()> {
    with_vault_wait(&state, |v| v.start_work(&uid, Timestamp::now()).map(drop).map_err(err))
}

/// Pauses the running work. Returns the minutes just worked (0: nothing kept).
#[tauri::command(async)]
fn stop_task(state: State<AppState>) -> Res<i64> {
    with_vault_wait(&state, |v| {
        let kept = v.stop_work(Timestamp::now()).map_err(err)?;
        Ok(kept.map_or(0, |b| b.end.duration_since(b.start).as_mins()))
    })
}

/// Marks a task done; `block` is the calendar block it was checked in, if any.
/// Returns the minutes really worked on it.
#[tauri::command(async)]
fn finish_task(state: State<AppState>, uid: String, block: Option<String>) -> Res<i64> {
    with_vault_wait(&state, |v| Ok(v.finish_task(&uid, block.as_deref(), Timestamp::now()).map_err(err)?.as_mins()))
}

/// "Done after all" for a missed block.
#[tauri::command(async)]
fn confirm_block(state: State<AppState>, uid: String) -> Res<()> {
    with_vault_wait(&state, |v| v.confirm_block(&uid, Timestamp::now()).map_err(err))
}

/// Checks off (or unchecks) one occurrence of a Kaboome event.
#[tauri::command(async)]
fn set_event_done(state: State<AppState>, uid: String, start: String, done: bool) -> Res<()> {
    let start: Timestamp = start.parse().map_err(err)?;
    with_vault_wait(&state, |v| v.set_event_done(&uid, start, done).map_err(err))
}

#[derive(Serialize)]
struct ReviewItem {
    key: String,
    change: &'static str,
    item_kind: &'static str,
    title: String,
    fields: Vec<FieldDto>,
    error: Option<String>,
    exposes_plaintext: bool,
    /// Deleting a native event: an invitation is declined, an own event deleted
    /// at the provider (for everyone invited).
    native: Option<&'static str>,
    time_before: Option<(String, String)>,
    time_after: Option<(String, String)>,
}

#[derive(Serialize)]
struct FieldDto {
    label: String,
    before: String,
    after: String,
}

fn span(item: &Item) -> Option<(String, String)> {
    match item {
        Item::Event(e) => Some((e.start.to_string(), e.end.to_string())),
        Item::Block(b) => Some((b.start.to_string(), b.end.to_string())),
        Item::Task(_) => None,
    }
}

#[tauri::command(async)]
fn review(state: State<AppState>) -> Res<Vec<ReviewItem>> {
    with_vault_wait(&state, |v| {
        let tz = v.tz().clone();
        let fields = |i: &Item, after: bool| -> Vec<FieldDto> {
            diff::fields(i, &tz)
                .into_iter()
                .map(|f| {
                    let (before, after) = if after { (String::new(), f.value) } else { (f.value, String::new()) };
                    FieldDto { label: f.label, before, after }
                })
                .collect()
        };
        Ok(v.review()
            .map_err(err)?
            .into_iter()
            .map(|c| {
                let exposes_plaintext = c.exposes_plaintext();
                let key = c.key().to_owned();
                match c {
                    Change::Added(i) => ReviewItem {
                        key,
                        change: "added",
                        item_kind: i.kind().as_str(),
                        title: i.summary().into(),
                        fields: fields(&i, true),
                        error: None,
                        exposes_plaintext,
                        native: None,
                        time_before: None,
                        time_after: span(&i),
                    },
                    Change::Modified { before, after } => ReviewItem {
                        key,
                        change: "modified",
                        item_kind: after.kind().as_str(),
                        title: after.summary().into(),
                        fields: diff::changes(&before, &after, &tz)
                            .into_iter()
                            .map(|f| FieldDto { label: f.label, before: f.before, after: f.after })
                            .collect(),
                        error: None,
                        exposes_plaintext,
                        native: None,
                        time_before: span(&before),
                        time_after: span(&after),
                    },
                    Change::Deleted(i) => ReviewItem {
                        key,
                        change: "deleted",
                        item_kind: i.kind().as_str(),
                        title: i.summary().into(),
                        fields: fields(&i, false),
                        error: None,
                        exposes_plaintext,
                        native: match &i {
                            Item::Event(e) if e.origin == Origin::Google && e.invited => Some("decline"),
                            Item::Event(e) if e.origin == Origin::Google => Some("delete"),
                            _ => None,
                        },
                        time_before: span(&i),
                        time_after: None,
                    },
                    Change::Invalid { path, error, before } => ReviewItem {
                        key,
                        change: "invalid",
                        item_kind: before.as_ref().map_or("event", |b| b.kind().as_str()),
                        title: path,
                        fields: vec![],
                        error: Some(error),
                        exposes_plaintext,
                        native: None,
                        time_before: None,
                        time_after: None,
                    },
                }
            })
            .collect())
    })
}

#[tauri::command(async)]
fn approve(state: State<AppState>, keys: Vec<String>, allow_plaintext: bool) -> Res<()> {
    with_vault_wait(&state, |v| {
        v.approve(&keys, allow_plaintext).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

#[tauri::command(async)]
fn reject(state: State<AppState>, keys: Vec<String>) -> Res<()> {
    with_vault_wait(&state, |v| v.reject(&keys).map(|_| ()).map_err(err))
}

#[derive(Serialize)]
struct SyncResult {
    received: usize,
    merged: usize,
    removed: usize,
    pushed: usize,
    deleted_remote: usize,
    calendar_written: usize,
    calendar_removed: usize,
    skipped: Vec<String>,
    /// Tasks whose work does not fit before their deadline: name and minutes missing.
    at_risk: Vec<(String, i64)>,
    /// Recurring tasks with occurrences that find no free time in their window
    /// (those lapse, by design): name and how many.
    no_room: Vec<(String, usize)>,
}

#[tauri::command]
async fn sync(state: State<'_, AppState>) -> Res<SyncResult> {
    let shared = Arc::clone(&state.vault);
    // Network work runs off the UI thread and keeps the vault locked meanwhile.
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = match shared.try_lock() {
            Ok(g) => g,
            Err(_) => return Err(t!("app.syncAlreadyRunning")),
        };
        let v = guard.as_mut().ok_or_else(|| t!("app.noFolder"))?;
        let (r, plan) = kaboome_google::device::sync(v, Timestamp::now()).map_err(err)?;
        let names: std::collections::HashMap<String, String> =
            v.snapshot().map_err(err)?.into_values().map(|i| (i.uid().to_owned(), i.summary().to_owned())).collect();
        Ok(SyncResult {
            received: r.received,
            merged: r.merged,
            removed: r.removed,
            pushed: r.pushed,
            deleted_remote: r.deleted_remote,
            calendar_written: r.owned_written,
            calendar_removed: r.owned_deleted,
            skipped: r.skipped,
            at_risk: plan
                .at_risk
                .iter()
                .filter(|x| split_occurrence(&x.task_uid).is_none())
                .map(|x| (names.get(&x.task_uid).cloned().unwrap_or_default(), x.missing.as_mins()))
                .collect(),
            no_room: {
                let mut per: std::collections::BTreeMap<String, usize> = Default::default();
                for x in &plan.at_risk {
                    if let Some((series, _)) = split_occurrence(&x.task_uid) {
                        *per.entry(names.get(series).cloned().unwrap_or_default()).or_default() += 1;
                    }
                }
                per.into_iter().collect()
            },
        })
    })
    .await
    .map_err(err)?
}

/// Expert mode: opens the data folder in VS Code. Desktop only; the command and
/// its argument are fixed, nothing from the UI reaches the shell.
#[cfg(desktop)]
#[tauri::command]
fn open_in_editor(state: State<AppState>) -> Res<()> {
    let dir = with_vault(&state, |v| Ok(v.data_dir().to_owned()))?;
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("/usr/bin/open").args(["-b", "com.microsoft.VSCode"]).arg(&dir).status();
    #[cfg(not(target_os = "macos"))]
    let status = std::process::Command::new("code").arg(&dir).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => Err(t!("app.noVsCode")),
    }
}

#[cfg(not(desktop))]
#[tauri::command]
fn open_in_editor() -> Res<()> {
    Err(t!("app.desktopOnly"))
}

#[tauri::command]
fn has_editor() -> bool {
    cfg!(desktop)
}

#[derive(Serialize)]
struct AgentModels {
    models: Vec<String>,
    current: String,
}

fn current_model(v: &Vault) -> String {
    v.meta("agent.model")
        .ok()
        .flatten()
        .map(|m| String::from_utf8_lossy(&m).into_owned())
        .unwrap_or_else(|| kaboome_agent::DEFAULT_MODEL.into())
}

#[tauri::command]
async fn agent_models(state: State<'_, AppState>) -> Res<AgentModels> {
    let current = with_vault(&state, |v| Ok(current_model(v)))?;
    let models =
        tauri::async_runtime::spawn_blocking(|| kaboome_agent::Ollama::new(kaboome_agent::DEFAULT_URL)?.tool_models())
            .await
            .map_err(err)??;
    Ok(AgentModels { models, current })
}

#[tauri::command(async)]
fn agent_set_model(state: State<AppState>, model: String) -> Res<()> {
    with_vault_wait(&state, |v| v.set_meta("agent.model", model.as_bytes()).map_err(err))
}

/// One assistant turn. Tool steps are reported live as `agent-step` events.
#[tauri::command]
async fn agent_chat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    history: Vec<kaboome_agent::Message>,
    text: String,
) -> Res<kaboome_agent::Turn> {
    let model = with_vault(&state, |v| Ok(current_model(v)))?;
    let shared = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || {
        let ollama = kaboome_agent::Ollama::new(kaboome_agent::DEFAULT_URL)?;
        kaboome_agent::run_turn(&ollama, &model, &shared, &history, &text, &|step| {
            let _ = app.emit("agent-step", step);
        })
    })
    .await
    .map_err(err)?
}

/// `kaboome://open/<ref>` → `<ref>`, strictly: anything else is ignored.
fn parse_link(url: &tauri::Url) -> Option<String> {
    if url.scheme() != "kaboome" || url.host_str() != Some("open") {
        return None;
    }
    let r = url.path().trim_start_matches('/');
    (r.len() == 32 && r.chars().all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c))).then(|| r.to_owned())
}

fn handle_links(app: &tauri::AppHandle, urls: Vec<tauri::Url>) {
    for r in urls.iter().filter_map(parse_link) {
        if let Ok(mut p) = app.state::<AppState>().pending_ref.lock() {
            *p = Some(r.clone());
        }
        let _ = app.emit("open-ref", r);
        #[cfg(desktop)]
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.show();
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
    }
}

#[tauri::command]
fn take_pending_ref(state: State<AppState>) -> Res<Option<String>> {
    Ok(state.pending_ref.lock().map_err(err)?.take())
}

#[derive(Serialize)]
struct RefTarget {
    uid: String,
    kind: &'static str,
    /// Start of the (next) occurrence, to navigate the calendar there.
    start: String,
    task_uid: Option<String>,
}

/// Finds the item a deep link points to. Needs the key: the reference is an HMAC.
#[tauri::command(async)]
fn resolve_ref(state: State<AppState>, reference: String) -> Res<Option<RefTarget>> {
    use kaboome_core::keystore::Keystore;
    with_vault_wait(&state, |v| {
        let keys = kaboome_google::device::keystore(v).load(&AwsLc)?.derive(&AwsLc).map_err(err)?;
        let now = Timestamp::now();
        for item in v.snapshot().map_err(err)?.into_values() {
            if kaboome_core::sync::link_ref(&keys, &AwsLc, item.uid()) != reference {
                continue;
            }
            let (kind, start, task_uid) = match &item {
                Item::Block(b) => ("block", b.start, Some(b.task_uid.clone())),
                Item::Event(e) => {
                    let next = e
                        .occurrences(
                            v.tz(),
                            now - SignedDuration::from_hours(24),
                            now + SignedDuration::from_hours(24 * 400),
                        )
                        .first()
                        .map_or(e.start, |o| o.0);
                    ("event", next, None)
                }
                Item::Task(_) => ("task", now, None),
            };
            return Ok(Some(RefTarget { uid: item.uid().to_owned(), kind, start: start.to_string(), task_uid }));
        }
        Ok(None)
    })
}

/// The camera QR scanner exists on phones only.
#[cfg(mobile)]
fn scanner() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_barcode_scanner::init()
}

#[cfg(desktop)]
fn scanner() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("no-scanner").build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if !GOOGLE_CLIENT.trim().is_empty() {
        kaboome_google::device::set_builtin_client(GOOGLE_CLIENT);
    }
    kaboome_google::device::set_builtin_outlook_client(OUTLOOK_CLIENT);
    tauri::Builder::default()
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(scanner())
        .manage(AppState { vault: Arc::new(Mutex::new(None)), pending_ref: Mutex::new(None) })
        .setup(|app| {
            let handle = app.handle().clone();
            #[cfg(desktop)]
            move_legacy_vault(&handle);
            kaboome_google::device::set_client_dirs(client_dirs(&handle));
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                handle_links(&handle, urls);
            }
            let h = handle.clone();
            app.deep_link().on_open_url(move |event| handle_links(&h, event.urls()));
            #[cfg(mobile)]
            {
                use tauri_plugin_notification::{NotificationExt, PermissionState};
                if handle.notification().permission_state().ok() != Some(PermissionState::Granted) {
                    let _ = handle.notification().request_permission();
                }
            }
            habits::start_reminders(handle.clone(), Arc::clone(&app.state::<AppState>().vault));
            Ok(())
        })
        // On macOS, closing the window keeps Kaboome running (for reminders), like
        // other Mac apps; the Dock icon brings it back, ⌘Q quits.
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            status,
            calendar,
            tasks,
            save_task,
            delete_task,
            review,
            approve,
            reject,
            sync,
            agent_models,
            agent_set_model,
            agent_chat,
            open_in_editor,
            has_editor,
            get_event,
            save_event,
            delete_event,
            take_pending_ref,
            resolve_ref,
            setup_create,
            setup_join,
            recovery_code,
            login,
            import_client,
            logout,
            calendars,
            set_calendar,
            add_account,
            rename_account,
            set_account_provider,
            remove_account,
            reschedule,
            start_task,
            stop_task,
            finish_task,
            confirm_block,
            set_event_done,
            set_locale,
            open_url,
            qr_svg,
            habits::check_line,
            habits::set_task_done,
            habits::check_event_line,
            habits::set_event_line_remaining,
            habits::set_line_remaining,
            habits::set_remaining
        ])
        .build(tauri::generate_context!())
        .expect("Kaboome could not start")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event
                && let Some(w) = app.get_webview_window("main")
            {
                let _ = w.show();
                let _ = w.set_focus();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
