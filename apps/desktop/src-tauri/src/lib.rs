//! Kaboome app (desktop and Android): a thin command layer over `kaboome-core`.
//! All logic lives in the core; this file only maps it to the UI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use jiff::{SignedDuration, Timestamp};
use kaboome_core::accounts::Provider;
use kaboome_core::crypto::AwsLc;
use kaboome_core::diff;
use kaboome_core::model::{
    Account, Attendee, Block, BlockStatus, Event, FOCUS_HOURS_UID, FocusHours, Invite, Item, Origin, Rule, Task,
    Transp, Visibility, hour_min, parse_hour_min,
};
use kaboome_core::schedule::NoticeKind;
use kaboome_core::settings::Planner;
use kaboome_core::vault::{Change, Shown, Vault};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_opener::OpenerExt;

use kaboome_core::t;

mod autosync;
mod habits;
mod mailbox;
mod mcp;
mod meetings;
pub use mcp::from_args as mcp_from_args;
#[cfg(test)]
mod tests;
mod updates;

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
    /// The app's connection to the folder. A sync works on its own one
    /// (`autosync`), so this is only ever held for a command's moment.
    vault: Arc<Mutex<Option<Vault>>>,
    /// A deep link that arrived before the UI was listening.
    pending_ref: Mutex<Option<String>>,
    /// Text shared to the app (Android share sheet) before the UI was listening.
    pending_share: Mutex<Option<Shared>>,
    /// A sign-in to Claude waiting for the browser or the pasted code.
    claude_login: Mutex<Option<kaboome_agent::claude::Login>>,
    /// What can still be undone (see `with_undo`), with the number the UI knows it by.
    undo: Mutex<Vec<(u32, kaboome_core::undo::Undo)>>,
}

/// Waits until no other command uses the folder. Never on the main thread, or the window
/// hangs meanwhile: such a command is `async` or `#[tauri::command(async)]`.
fn lock(vault: &Mutex<Option<Vault>>) -> Res<MutexGuard<'_, Option<Vault>>> {
    vault.lock().map_err(|_| t!("app.internal"))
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

/// For commands that work on the folder. They wait for each other: the window loads much at
/// once, and the reminders look into the folder too, which is nothing to tell the user.
/// See `lock` for the thread. A running sync does not hold the folder; at most its current
/// local step (a merge, the plan) is waited for.
fn with_vault_wait<T>(state: &State<AppState>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<T> {
    in_folder(&state.vault, f)
}

fn in_folder<T>(vault: &Mutex<Option<Vault>>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<T> {
    let mut guard = lock(vault)?;
    let v = guard.as_mut().ok_or_else(|| t!("app.noFolder"))?;
    let _gate = v.exclusive();
    f(v)
}

/// What an action returns, and the number to undo it with (`undo`); `None` if
/// nothing changed or undo is not offered.
#[derive(Serialize)]
struct Done<T> {
    value: T,
    undo: Option<u32>,
}

/// Like `with_vault_wait`, for an action the user can undo for a few seconds. Until
/// then nothing about it is sent (see `kaboome_core::undo`).
fn with_undo<T>(state: &State<AppState>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<Done<T>> {
    let (value, undo) = with_vault_wait(state, |v| {
        let before = v.undo_begin(Timestamp::now()).map_err(err)?;
        let value = f(v)?;
        Ok((value, v.undo_note(before, Timestamp::now()).map_err(err)?))
    })?;
    let Some(undo) = undo else { return Ok(Done { value, undo: None }) };
    let mut list = state.undo.lock().map_err(|_| t!("app.internal"))?;
    let now = Timestamp::now();
    list.retain(|(_, u)| !u.is_over(now));
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    list.push((id, undo));
    Ok(Done { value, undo: Some(id) })
}

/// `with_undo`, except for something new: deleting it does the same, and it need not wait.
fn with_undo_unless<T>(new: bool, state: &State<AppState>, f: impl FnOnce(&mut Vault) -> Res<T>) -> Res<Done<T>> {
    if new { Ok(Done { value: with_vault_wait(state, f)?, undo: None }) } else { with_undo(state, f) }
}

/// Takes the action `id` back (see `Done`).
#[tauri::command(async)]
fn undo(state: State<AppState>, id: u32) -> Res<()> {
    let found = {
        let mut list = state.undo.lock().map_err(|_| t!("app.internal"))?;
        list.iter().position(|(i, _)| *i == id).map(|i| list.remove(i).1)
    };
    let undo = found.ok_or_else(|| t!("undo.late"))?;
    with_vault_wait(&state, |v| v.undo(&undo, Timestamp::now()).map_err(err))
}

/// The user wants to send now (the Sync button): nothing waits any longer, and
/// nothing can be undone.
#[tauri::command(async)]
fn undo_end(state: State<AppState>) -> Res<()> {
    with_vault_wait(&state, |v| {
        state.undo.lock().map_err(|_| t!("app.internal"))?.clear();
        v.release_held().map_err(err)
    })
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
    /// Whether syncing can run: the private calendar is signed in (or the mock).
    ready: bool,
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
    /// This device reaches the calendar and knows which one it is.
    bound: bool,
    /// Signed in, but the provider rejected the login: sign in again.
    expired: bool,
    /// A group: a calendar shared with others, its tasks synced through it.
    group: bool,
    /// People from this account's address book are suggested when inviting (opt-in).
    contacts: bool,
    /// When guests are free is looked up for meetings that schedule themselves (opt-in).
    free_busy: bool,
}

#[tauri::command(async)]
fn status(app: tauri::AppHandle, state: State<AppState>) -> Res<Status> {
    let dir = vault_dir(&app);
    let mut guard = lock(&state.vault)?;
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
                    ready: false,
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
                bound: v.calendar_binding(a).is_ok_and(|b| b.is_some()),
                expired: email.is_some() && kaboome_google::device::login_expired(v, a),
                group: info.group_key.is_some(),
                contacts: kaboome_google::device::contacts_enabled(v, a).unwrap_or(false),
                free_busy: kaboome_google::device::free_busy_enabled(v, a).unwrap_or(false),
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
        ready: kaboome_google::device::ready(v),
    })
}

/// The UI language, for messages from the core (errors, review labels).
#[tauri::command]
fn set_locale(locale: String) {
    kaboome_core::i18n::set_lang(kaboome_core::i18n::Lang::parse(&locale));
}

#[cfg(target_os = "android")]
struct MeetingPlugin(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
fn meetings() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("meetings")
        .setup(|app, api| {
            let handle = api.register_android_plugin("dev.kaboome.desktop", "MeetingPlugin")?;
            app.manage(MeetingPlugin(handle));
            Ok(())
        })
        .build()
}

/// The model on the phone (AssistantPlugin.kt), as the backend sees it.
#[cfg(target_os = "android")]
struct AssistantPlugin(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
fn assistant() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("assistant")
        .setup(|app, api| {
            app.manage(AssistantPlugin(api.register_android_plugin("dev.kaboome.desktop", "AssistantPlugin")?));
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
struct PhoneModel(tauri::AppHandle);

/// The plugin names what went wrong in one word; the user gets a sentence.
#[cfg(target_os = "android")]
fn device_error(e: tauri::plugin::mobile::PluginInvokeError) -> String {
    let e = e.to_string();
    match () {
        () if e.contains("space") => t!("agent.deviceSpace"),
        () if e.contains("absent") => t!("agent.deviceAbsent"),
        () if e.contains("memory") => t!("agent.deviceMemory"),
        () if e.contains("stopped") => t!("agent.deviceStopped"),
        () => t!("agent.deviceFailed"),
    }
}

#[cfg(target_os = "android")]
impl kaboome_agent::device::DeviceModel for PhoneModel {
    fn send(&self, request: &kaboome_agent::device::Send) -> Result<kaboome_agent::device::Reply, String> {
        #[derive(Serialize)]
        struct Args {
            model: kaboome_agent::device::ModelFile,
            request: String,
        }
        let args = Args { model: kaboome_agent::device::MODEL, request: serde_json::to_string(request).map_err(err)? };
        self.0.state::<AssistantPlugin>().0.run_mobile_plugin("send", args).map_err(device_error)
    }
}

#[tauri::command(async)]
fn open_url(app: tauri::AppHandle, url: String) -> Res<()> {
    if !link_allowed(&url) {
        return Err(t!("app.badLink"));
    }
    #[cfg(target_os = "android")]
    if let Some(provider) = kaboome_core::meeting::provider(&url) {
        use kaboome_core::meeting::Provider::*;
        #[derive(Serialize)]
        struct Target<'a> {
            url: &'a str,
            packages: &'a [&'a str],
        }
        let packages: &[&str] = match provider {
            Zoom => &["us.zoom.videomeetings"],
            Webex => &["com.cisco.webex.meetings", "com.cisco.wx2.android"],
            Meet => &["com.google.android.apps.tachyon", "com.google.android.apps.meetings"],
            Teams => &["com.microsoft.teams"],
        };
        let target = Target { url: &url, packages };
        if app.state::<MeetingPlugin>().0.run_mobile_plugin::<()>("join", target).is_ok() {
            return Ok(());
        }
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
#[tauri::command(async)]
fn setup_create(app: tauri::AppHandle, state: State<AppState>) -> Res<String> {
    let mut guard = lock(&state.vault)?;
    if guard.is_some() {
        return Err(t!("app.alreadySetUp"));
    }
    let (v, code) = kaboome_google::device::create(&vault_dir(&app)).map_err(err)?;
    *guard = Some(v);
    Ok(code.to_string())
}

/// First start on another device: same key as an existing one.
#[tauri::command(async)]
fn setup_join(app: tauri::AppHandle, state: State<AppState>, code: String) -> Res<()> {
    let mut guard = lock(&state.vault)?;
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

/// The QR code of "Add device" as SVG: the recovery code and the Google client this
/// device uses. Drawn here, so that the client never reaches the page as text.
#[tauri::command(async)]
fn device_qr(state: State<AppState>) -> Res<String> {
    let text = with_vault_wait(&state, |v| kaboome_google::pairing::qr_text(v).map_err(err))?;
    qr_svg(text.to_string())
}

/// A QR code for `text` (e.g. a new recovery code or an invitation to a group),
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
    sign_in(app, &state, account, kaboome_google::device::login_extras).await
}

/// Turns suggestions from the account's address book on: signs in again asking
/// for the optional contact scopes too (incremental consent), then fetches them.
/// Returns whether the provider granted them.
#[tauri::command]
async fn enable_contacts(app: tauri::AppHandle, state: State<'_, AppState>, account: String) -> Res<bool> {
    sign_in(app, &state, account.clone(), kaboome_google::device::extras_with_contacts).await?;
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        if !kaboome_google::device::contacts_enabled(v, a).map_err(err)? {
            return Ok(false);
        }
        let problems = kaboome_google::device::refresh_contacts(v, Timestamp::now(), true).map_err(err)?;
        match problems.into_iter().next() {
            Some(p) => Err(p),
            None => Ok(true),
        }
    })
    .await
}

/// Turns address book suggestions off and forgets the cached entries.
#[tauri::command]
async fn disable_contacts(state: State<'_, AppState>, account: String) -> Res<()> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::disable_contacts(v, a).map_err(err)
    })
    .await
}

/// The browser sign-in; `extras`: the optional scopes to ask for (`login_extras`: those
/// the login has, so they survive it).
async fn sign_in(
    app: tauri::AppHandle,
    state: &State<'_, AppState>,
    account: String,
    extras: fn(&Vault, Account) -> kaboome_google::device::Res<Vec<String>>,
) -> Res<String> {
    let (account, client, extra) = on_vault(state, move |v| {
        let a = account_of(v, &account)?;
        let extra = extras(v, a).map_err(err)?;
        Ok((a, kaboome_google::device::login_client(v, a).map_err(err)?, extra))
    })
    .await?;
    let shared = Arc::clone(&state.vault);
    let log_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let open = |url: &str| app.opener().open_url(url, None::<&str>).is_ok();
        let grant = kaboome_google::device::browser_login(&client, None, &extra, &open).map_err(err)?;
        let guard = shared.lock().map_err(|_| t!("app.internal"))?;
        let v = guard.as_ref().ok_or_else(|| t!("app.noFolder"))?;
        kaboome_google::device::finish_login(v, client, account, grant).map_err(err)
    })
    .await
    .map_err(err)?;
    if let Err(e) = &result {
        log_error(&log_app, "login", e);
    }
    result
}

/// Suggestions for the guest list: people from the calendar, the user's groups
/// and (opt-in) address books, best first; a typed address nobody knows last.
#[tauri::command(async)]
fn people(state: State<AppState>, query: String) -> Res<Vec<kaboome_core::people::Person>> {
    with_vault_wait(&state, |v| people_for(v, &query))
}

fn people_for(v: &Vault, query: &str) -> Res<Vec<kaboome_core::people::Person>> {
    use kaboome_core::people::{Person, Source, from_calendar, suggest};
    let own = kaboome_google::device::own_addresses(v).map_err(err)?;
    // The login of another calendar may be a partner's, so it can be invited. Those of
    // the private calendar and of groups are always the user's, and without a login for
    // the private one nothing tells them apart.
    let email = |a: Account| -> Res<Option<String>> {
        let email = kaboome_google::device::email(v, a).map_err(err)?;
        Ok(email.and_then(|e| kaboome_core::people::normalize_email(&e)))
    };
    let me: Vec<String> = match email(Account::PRIVATE)? {
        None => own.clone(),
        Some(private) => {
            let mut me = vec![private];
            for info in v.account_list().map_err(err)?.live().into_iter().filter(|i| i.group_key.is_some()) {
                me.extend(email(info.id)?);
            }
            me
        }
    };
    let snapshot = v.snapshot_shared().map_err(err)?;
    let calendar = from_calendar(snapshot.values(), &me);
    let contacts: Vec<Person> = v
        .contacts()
        .map_err(err)?
        .into_iter()
        .map(|c| Person {
            email: c.email,
            name: c.name,
            source: Source::Contacts,
            kaboome: false,
            seen: 0,
            groups: vec![],
        })
        .collect();
    // Members of the user's groups: they can be invited encrypted.
    let mut members: Vec<Person> = Vec::new();
    for info in v.account_list().map_err(err)?.live().into_iter().filter(|i| i.group_key.is_some()) {
        for m in v.members(info.id).map_err(err)?.into_iter().filter(|m| !m.email.is_empty()) {
            members.push(Person {
                email: m.email,
                name: m.name,
                source: Source::Group,
                kaboome: true,
                seen: 0,
                groups: vec![info.id.as_str().to_owned()],
            });
        }
    }
    let connected = own
        .iter()
        .filter(|e| !me.contains(e))
        .map(|e| Person {
            email: e.clone(),
            name: String::new(),
            source: Source::Connected,
            kaboome: false,
            seen: 0,
            groups: vec![],
        })
        .collect();
    Ok(suggest(query, &[calendar, members, contacts, connected], &me, 12))
}

/// Answers a group event someone else hosts (`ACCEPTED`, `TENTATIVE`,
/// `DECLINED`): sent encrypted to the group with the next sync.
#[tauri::command(async)]
fn answer_event(state: State<AppState>, uid: String, status: String) -> Res<()> {
    with_vault_wait(&state, |v| answer(v, &uid, &status))
}

fn answer(v: &Vault, uid: &str, status: &str) -> Res<()> {
    let status = status.to_ascii_uppercase();
    if !["ACCEPTED", "TENTATIVE", "DECLINED"].contains(&status.as_str()) {
        return Err(t!("app.badAnswer"));
    }
    let me = v.member().map_err(err)?.unwrap_or_default();
    match v.snapshot_shared().map_err(err)?.get(uid) {
        Some(Item::Event(e)) if e.hosted_by_other(&me) && e.attendees.iter().any(|a| a.tag == me) => {
            v.set_rsvp(uid, &status).map_err(err)
        }
        _ => Err(t!("app.notInvited")),
    }
}

/// The guests of an event in a group calendar: each must be a member of that
/// group (their member tag is stored with them). Returns the host: whoever
/// organized it first, else this person. Without a host an event is the whole
/// group's, so one that had a host keeps it when its last guest goes (then only
/// the host sees it) unless the user chose to show it to everyone (`whole_group`).
fn group_guests(
    v: &Vault,
    account: Account,
    old_host: Option<String>,
    whole_group: bool,
    guests: &mut [Attendee],
) -> Res<Option<String>> {
    let is_group = v.account_list().map_err(err)?.get(account).is_some_and(|i| i.group_key.is_some());
    if !is_group {
        return Ok(None);
    }
    if guests.is_empty() {
        return Ok(old_host.filter(|_| !whole_group));
    }
    let me = v.member().map_err(err)?.ok_or_else(|| t!("app.syncGroupFirst"))?;
    let members = v.members(account).map_err(err)?;
    for g in guests.iter_mut() {
        let email = kaboome_core::people::normalize_email(&g.address).unwrap_or_default();
        let m = members
            .iter()
            .find(|m| m.email == email)
            .ok_or_else(|| t!("app.notGroupMember", address = email, group = v.account_label(account)))?;
        g.tag.clone_from(&m.tag);
    }
    Ok(Some(old_host.unwrap_or(me)))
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
) -> Res<Option<String>> {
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
async fn remove_account(state: State<'_, AppState>, account: String) -> Res<kaboome_google::device::Removed> {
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
        // Keys, accounts, calendars: not while a sync works with them.
        let _sync = autosync::exclusive();
        let mut guard = shared.lock().map_err(|_| t!("app.internal"))?;
        let v = guard.as_mut().ok_or_else(|| t!("app.noFolder"))?;
        let _gate = v.exclusive();
        f(v)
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
    /// An own event whose time the assistant leaves alone.
    fixed: bool,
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
    /// Focus time: the day it counts to. After midnight, in hours that began the
    /// day before, that is not the day it lies on.
    day: Option<String>,
}

#[tauri::command(async)]
fn calendar(state: State<AppState>, from: String, to: String) -> Res<Vec<CalItem>> {
    let (from, to): (Timestamp, Timestamp) = (from.parse().map_err(err)?, to.parse().map_err(err)?);
    with_vault_wait(&state, |v| calendar_items(v, from, to, Timestamp::now()))
}

/// What the calendar view shows between `from` and `to`.
fn calendar_items(v: &Vault, from: Timestamp, to: Timestamp, now: Timestamp) -> Res<Vec<CalItem>> {
    let mut out = Vec::new();
    let tz = v.tz().clone();
    let snap = v.snapshot_shared().map_err(err)?;
    let me = v.member().map_err(err)?.unwrap_or_default();
    let states = v.states().map_err(err)?;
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
                        fixed: e.fixed,
                        recurring: e.rrule.is_some(),
                        editable: e.editable && e.rrule.is_none() && !e.hosted_by_other(&me),
                        invited: e.invited,
                        task_uid: None,
                        status: "",
                        done: e.is_done_at(s),
                        lines_done: 0,
                        lines_total: 0,
                        next_line: None,
                        day: None,
                    });
                }
            }
            Item::Block(b) if b.span(now).1 > from && b.start < to => out.push({
                let lines = b
                    .task_uid
                    .as_deref()
                    .and_then(|u| habits::stored(&snap, u))
                    .map(|(t, occ)| habits::checklist_of(t, occ).lines)
                    .unwrap_or_default();
                CalItem {
                    uid: b.uid.clone(),
                    kind: "block",
                    // Focus time (no task) is for whatever is chosen when it begins.
                    title: if b.task_uid.is_none() { t!("app.focus") } else { b.summary.clone() },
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
                    fixed: false,
                    recurring: false,
                    editable: true,
                    invited: false,
                    task_uid: b.task_uid.clone(),
                    status: match b.status {
                        BlockStatus::Planned if b.is_missed(now) => "missed",
                        s => s.as_str(),
                    },
                    done: b.status == BlockStatus::Worked,
                    lines_done: lines.iter().filter(|l| l.done).count(),
                    lines_total: lines.len(),
                    next_line: lines.iter().find(|l| !l.done).map(|l| l.label.clone()),
                    day: b.is_focus().then(|| kaboome_core::schedule::work_day(&states, b.start, &tz).to_string()),
                }
            }),
            // States are a calendar of their own ("states"): long or open ones
            // in the all-day row, short ones at their time.
            // Working hours are a setting, not an entry of a day.
            Item::State(st) if st.uid == FOCUS_HOURS_UID => {}
            Item::State(st) => {
                for (s, end) in st.occurrences(&tz, from, to) {
                    let end = end.unwrap_or(to.max(s));
                    out.push(CalItem {
                        uid: st.uid.clone(),
                        kind: "state",
                        title: st.summary.clone(),
                        location: String::new(),
                        start: s.to_string(),
                        end: end.to_string(),
                        all_day: st.end.is_none() || end.duration_since(s) >= SignedDuration::from_hours(20),
                        busy: false,
                        account: "states".into(),
                        origin: "local",
                        encrypted: true,
                        pinned: false,
                        fixed: false,
                        recurring: st.rrule.is_some(),
                        editable: false,
                        invited: false,
                        task_uid: None,
                        status: "",
                        done: false,
                        lines_done: 0,
                        lines_total: 0,
                        next_line: None,
                        day: None,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Serialize)]
struct EventHit {
    uid: String,
    title: String,
    location: String,
    start: String,
    end: String,
    all_day: bool,
    account: String,
    /// "event" or "state".
    kind: &'static str,
    recurring: bool,
}

/// Events (and states) whose title, place or notes contain every word of
/// `query`: upcoming ones first (recurring ones at their next time), then the
/// past, newest first.
#[tauri::command(async)]
fn search_events(state: State<AppState>, query: String) -> Res<Vec<EventHit>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Ok(vec![]);
    }
    with_vault_wait(&state, |v| find_events(v, &words, Timestamp::now()))
}

/// The body of `search_events`: `words` are lowercase and not empty.
fn find_events(v: &Vault, words: &[String], now: Timestamp) -> Res<Vec<EventHit>> {
    let tz = v.tz().clone();
    let (back, ahead) =
        (now - SignedDuration::from_hours(24 * 366 * 2), now + SignedDuration::from_hours(24 * 366 * 2));
    let snap = v.snapshot_shared().map_err(err)?;
    let fits = |texts: &[&str]| {
        let all = texts.join("\n").to_lowercase();
        words.iter().all(|w| all.contains(w.as_str()))
    };
    // The next time from now on, else the last one before.
    let pick = |occ: Vec<(Timestamp, Timestamp)>| occ.iter().find(|(_, e)| *e > now).or(occ.last()).copied();
    let mut hits = Vec::new();
    for item in snap.values() {
        match item {
            Item::Event(e) if fits(&[&e.summary, &e.location, &e.description]) => {
                if let Some((s, end)) = pick(e.occurrences(&tz, back, ahead)) {
                    hits.push(EventHit {
                        uid: e.uid.clone(),
                        title: e.summary.clone(),
                        location: e.location.clone(),
                        start: s.to_string(),
                        end: end.to_string(),
                        all_day: e.all_day,
                        account: e.account.to_string(),
                        kind: "event",
                        recurring: e.rrule.is_some(),
                    });
                }
            }
            Item::State(st) if st.uid != FOCUS_HOURS_UID && fits(&[&st.summary, &st.description]) => {
                let occ = st.occurrences(&tz, back, ahead).into_iter().map(|(s, e)| (s, e.unwrap_or(ahead))).collect();
                if let Some((s, end)) = pick(occ) {
                    hits.push(EventHit {
                        uid: st.uid.clone(),
                        title: st.summary.clone(),
                        location: String::new(),
                        start: s.to_string(),
                        end: end.to_string(),
                        all_day: true,
                        account: "states".into(),
                        kind: "state",
                        recurring: st.rrule.is_some(),
                    });
                }
            }
            _ => {}
        }
    }
    let key = |h: &EventHit| h.end.parse::<Timestamp>().unwrap_or(now);
    hits.sort_by(|a, b| {
        let (ea, eb) = (key(a), key(b));
        match (ea > now, eb > now) {
            (true, true) => a.start.parse::<Timestamp>().ok().cmp(&b.start.parse::<Timestamp>().ok()),
            (false, false) => eb.cmp(&ea),
            (x, _) => x.cmp(&false).reverse(),
        }
    });
    hits.truncate(200);
    Ok(hits)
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
    due: Option<String>,
    earliest: Option<String>,
    done: bool,
    encrypt: bool,
    /// Category in the task list (free text; group tasks are listed under the group).
    #[serde(default)]
    category: String,
    /// Read-only (changed with `commit_task`): the day the user committed it to
    /// (`2026-11-02`), and the focus block of that day, if one was chosen.
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    block: Option<String>,
    /// Read-only: a group's task, and who took it on (member tag; `mine` if it is
    /// this person).
    #[serde(default)]
    group: bool,
    #[serde(default)]
    taken_by_other: bool,
    /// Read-only: what the list warns about ("noDay", "dayAfterDue", "overdue").
    #[serde(default, skip_deserializing)]
    notice: Option<NoticeKind>,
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
    /// Recurring tasks: on how many days of a week it is enough (`None`: every time).
    #[serde(default)]
    goal_days: Option<u8>,
    /// Read-only: what start, finish and check marks act on: the task itself, or
    /// for a recurring task its current occurrence (`<uid>~<start>`).
    #[serde(default)]
    work_uid: String,
    /// Read-only, occurrences only: their window (start, end), on the day they
    /// fall on, and whether the user moved them there.
    #[serde(default, skip_deserializing)]
    window: Option<(String, String)>,
    #[serde(default, skip_deserializing)]
    moved: bool,
    /// Read-only, habits with a goal per week: how the week of this occurrence stands.
    #[serde(default, skip_deserializing)]
    goal: Option<GoalDto>,
    /// Read-only: the checklist in the notes, for the current occurrence.
    #[serde(default, skip_deserializing)]
    checklist: habits::ChecklistDto,
}

/// "2 of 3 this week" (or in the week the occurrence falls into).
#[derive(Serialize, Clone, Copy)]
struct GoalDto {
    #[serde(flatten)]
    progress: kaboome_core::goal::Progress,
    this_week: bool,
}

/// One row of the task list: a task, or one occurrence of a routine.
#[allow(clippy::too_many_arguments)]
fn task_dto(
    t: &Task,
    occurrence: Option<Timestamp>,
    blocks: &[&Block],
    notices: &[kaboome_core::schedule::Notice],
    groups: &[Account],
    me: Option<&str>,
    tz: &jiff::tz::TimeZone,
    now: Timestamp,
) -> TaskDto {
    let work_uid = occurrence.map_or_else(|| t.uid.clone(), |o| habits::occurrence_uid(&t.uid, o));
    let done = t.done || occurrence.is_some_and(|o| t.done_at.binary_search(&o).is_ok());
    let mine: Vec<&&Block> = blocks.iter().filter(|b| b.is_for(&work_uid)).collect();
    let worked: SignedDuration = mine
        .iter()
        .filter(|b| b.is_actual())
        .map(|b| {
            let (s, e) = b.span(now);
            e.duration_since(s)
        })
        .sum();
    let running = mine.iter().find(|b| b.status == BlockStatus::Running).map(|b| b.start.to_string());
    // An occurrence: its window (moved, if it was) and the day it falls on.
    let window = occurrence.map(|o| t.occurrence_window(o, tz));
    TaskDto {
        uid: t.uid.clone(),
        title: t.summary.clone(),
        notes: t.description.clone(),
        account: t.account.as_str().into(),
        priority: t.priority,
        duration_min: t.duration.as_mins(),
        due: t.due.map(|d| d.to_string()),
        earliest: t.earliest.map(|d| d.to_string()),
        done,
        encrypt: t.encrypt,
        category: t.category.clone(),
        day: match window {
            Some((s, _)) => Some(kaboome_core::schedule::day_of(s, tz).to_string()),
            None => t.day.map(|d| d.to_string()),
        },
        block: t.block.clone(),
        group: groups.contains(&t.account),
        taken_by_other: t.by.is_some() && t.by.as_deref() != me,
        notice: notices.iter().find(|n| n.task_uid == t.uid).map(|n| n.kind),
        worked_min: worked.as_mins(),
        running_since: running,
        repeat: t.rrule.clone(),
        window: window.map(|(s, e)| (s.to_string(), e.to_string())),
        moved: occurrence.is_some_and(|o| t.moved_to(o).is_some()),
        goal_days: t.goal,
        goal: None,
        work_uid,
        checklist: habits::checklist_of(t, occurrence),
    }
}

fn goal_dto(
    t: &Task,
    occurrence: Timestamp,
    snap: &std::collections::BTreeMap<String, Item>,
    tz: &jiff::tz::TimeZone,
    today: jiff::civil::Date,
) -> Option<GoalDto> {
    use kaboome_core::goal;
    let progress = goal::progress(&t.uid, occurrence, snap, tz)?;
    let week = goal::week_of(kaboome_core::schedule::day_of(occurrence, tz));
    Some(GoalDto { progress, this_week: week == goal::week_of(today) })
}

#[tauri::command(async)]
fn tasks(state: State<AppState>) -> Res<Vec<TaskDto>> {
    with_vault_wait(&state, |v| task_rows(v, Timestamp::now()))
}

/// The task list: tasks, and routines once per current occurrence.
fn task_rows(v: &Vault, now: Timestamp) -> Res<Vec<TaskDto>> {
    let snap = v.snapshot_shared().map_err(err)?;
    let blocks: Vec<&Block> =
        snap.values().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).collect();
    let all: Vec<Task> =
        snap.values().filter_map(|i| if let Item::Task(t) = i { Some(t.clone()) } else { None }).collect();
    let me = v.member().map_err(err)?;
    let notices = kaboome_core::schedule::notices(&all, &v.states().map_err(err)?, me.as_deref(), v.tz(), now);
    let groups: Vec<Account> =
        v.accounts().map_err(err)?.into_iter().filter(|i| i.group_key.is_some()).map(|i| i.id).collect();
    let tz = v.tz().clone();
    let today = kaboome_core::schedule::day_of(now, &tz);
    let mut out: Vec<TaskDto> = snap
        .values()
        .filter_map(|i| if let Item::Task(t) = i { Some(kaboome_core::goal::settled(t, &snap, &tz)) } else { None })
        .flat_map(|t| {
            let t = &t;
            // A routine is listed once per occurrence that is open now or
            // falls on today or tomorrow (so tomorrow's can be planned and
            // checked off already); with none of those, its next one.
            let occurrences: Vec<Option<Timestamp>> = if t.is_recurring() {
                let horizon = kaboome_core::schedule::day_start(today, &tz) + SignedDuration::from_hours(24 * 2 + 2);
                let mut keys: Vec<(Timestamp, Timestamp)> = t
                    .planned_windows(&tz, now - SignedDuration::from_hours(24 * 8), horizon)
                    .into_iter()
                    .filter(|(k, s, e)| {
                        let day = kaboome_core::schedule::day_of(*s, &tz);
                        let open = *s <= now && now < *e;
                        let soon = *e > now && day <= today.tomorrow().unwrap_or(today);
                        (open || soon) && (open || t.done_at.binary_search(k).is_err())
                    })
                    .map(|(k, s, _)| (k, s))
                    .collect();
                keys.retain(|(k, _)| t.done_at.binary_search(k).is_err());
                if keys.is_empty() {
                    if let Some(next) = habits::next_open_occurrence(t, &tz, now) {
                        keys.push((next, next));
                    } else if let Some(c) = habits::current_occurrence(t, &tz, now) {
                        keys.push((c, c));
                    }
                }
                keys.sort_by_key(|(_, s)| *s);
                keys.into_iter().map(|(k, _)| Some(k)).collect()
            } else {
                vec![None]
            };
            occurrences
                .into_iter()
                .map(|occurrence| TaskDto {
                    goal: occurrence.and_then(|o| goal_dto(t, o, &snap, &tz, today)),
                    ..task_dto(t, occurrence, &blocks, &notices, &groups, me.as_deref(), &tz, now)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort_by(|a, b| {
        // Without priority (0) like a medium one, as the core plans it.
        let rank = |p: u8| if p == 0 { 5 } else { p };
        (a.done, rank(a.priority), a.due.clone().unwrap_or_else(|| "~".into()), &a.title).cmp(&(
            b.done,
            rank(b.priority),
            b.due.clone().unwrap_or_else(|| "~".into()),
            &b.title,
        ))
    });
    Ok(out)
}

#[tauri::command(async)]
fn save_task(state: State<AppState>, task: TaskDto, allow_plaintext: bool) -> Res<Done<String>> {
    let new = task.uid.is_empty();
    let t = task_from_dto(task)?;
    with_undo_unless(new, &state, |v| store_task(v, t, allow_plaintext))
}

/// A task from the dialog, checked as far as possible without the folder. A
/// new task (empty uid) gets a new one.
fn task_from_dto(task: TaskDto) -> Res<Task> {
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
        earliest: parse(&task.earliest)?,
        due: parse(&task.due)?,
        // Committing is `commit_task`; a new task lands in the list.
        day: None,
        block: None,
        category: task.category.trim().to_owned(),
        by: None,
        done: task.done,
        encrypt: task.encrypt,
        rrule: repeat_rule(task.repeat.as_deref()),
        goal: task.goal_days,
        done_at: vec![],
        moved: vec![],
        ticks: vec![],
    };
    if t.summary.is_empty() {
        return Err(t!("app.titleMissing"));
    }
    if t.duration <= SignedDuration::ZERO {
        return Err(t!("app.checkDuration"));
    }
    if let (Some(s), Some(d)) = (t.earliest, t.due)
        && s >= d
    {
        return Err(t!("app.earliestBeforeDue"));
    }
    Ok(t)
}

/// Saves a task from the dialog; returns its uid.
fn store_task(v: &mut Vault, t: Task, allow_plaintext: bool) -> Res<String> {
    let uid = t.uid.clone();
    account_of(v, t.account.as_str())?;
    let mut t = t;
    // What was checked off stays; the dialog does not carry it.
    if let Some(Item::Task(old)) = v.snapshot_shared().map_err(err)?.get(&t.uid) {
        (t.done_at, t.ticks, t.moved) = (old.done_at.clone(), old.ticks.clone(), old.moved.clone());
        (t.day, t.block, t.by) = (old.day, old.block.clone(), old.by.clone());
        if t.rrule.is_none() {
            t.done_at.clear();
            t.moved.clear();
        }
    }
    t.goal = kaboome_core::goal::sensible(t.goal, t.rrule.as_deref());
    // The same checks as for a file in the folder (window, checklist, rule).
    let item = Item::Task(t);
    Item::from_ics(&item.to_ics(v.tz()), &item.rel_path(), v.tz())?;
    v.save_user_item(&item, allow_plaintext).map_err(err)?;
    v.replan(Timestamp::now()).map_err(err)?;
    Ok(uid)
}

#[tauri::command(async)]
fn delete_task(state: State<AppState>, uid: String) -> Res<Done<()>> {
    with_undo(&state, |v| {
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
    #[serde(skip_deserializing)]
    meeting: kaboome_core::meeting::Details,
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
    /// Kaboome's own events: further calendars it also shows in, busy or with
    /// details (a plaintext copy there).
    #[serde(default)]
    also: Vec<AlsoDto>,
    /// Calendars that are to show details, but were not confirmed for the calendar
    /// this device uses: they show "Blocked", and saving asks again.
    #[serde(default, skip_deserializing)]
    unconfirmed: Vec<String>,
    /// Kaboome's own events: the assistant does not move it.
    #[serde(default)]
    fixed: bool,
    /// How guests are invited: `private` (nobody notified), `open`,
    /// `open-details`, `neutral` (see `Invite`).
    #[serde(default)]
    invite: String,
    /// A group event someone else hosts: read-only here, answered instead.
    #[serde(default, skip_deserializing)]
    host_other: bool,
    /// A group event for its host and guests only (not the whole group's).
    #[serde(default, skip_deserializing)]
    hosted: bool,
    /// From the editor: without guests, show such an event to the whole group.
    #[serde(default)]
    whole_group: bool,
    /// This person's answer to such an event, if given on this device.
    #[serde(default, skip_deserializing)]
    my_answer: Option<String>,
}

/// The invitation mode from the editor (empty: private).
fn invite_of(s: &str) -> Res<Invite> {
    if s.trim().is_empty() {
        return Ok(Invite::Private);
    }
    Invite::parse(s).ok_or_else(|| t!("item.invite", value = format!("{s:?}")))
}

/// One further calendar of an event (`Event::also`).
#[derive(Serialize, Deserialize)]
struct AlsoDto {
    account: String,
    /// A plaintext copy with title, location and notes; otherwise busy only.
    details: bool,
}

/// The guest list from the editor: checked addresses (`mailto:`, lower case), one
/// entry each. Answers already known (from `old`) stay with their address.
fn attendees_of(list: &[Attendee], old: &[Attendee]) -> Res<Vec<Attendee>> {
    use kaboome_core::people::normalize_email;
    let mut out: Vec<Attendee> = Vec::new();
    for a in list {
        let email = normalize_email(&a.address).ok_or_else(|| t!("app.badAddress", address = a.address.trim()))?;
        if out.iter().any(|o| normalize_email(&o.address).as_deref() == Some(email.as_str())) {
            continue;
        }
        let known = old.iter().find(|o| normalize_email(&o.address).as_deref() == Some(email.as_str()));
        out.push(Attendee {
            address: format!("mailto:{email}"),
            name: a.name.trim().to_owned(),
            status: known.map(|k| k.status.clone()).unwrap_or_default(),
            resource: false,
            optional: a.optional,
            tag: String::new(),
        });
    }
    Ok(out)
}

/// The further calendars from the editor, checked and in canonical form.
fn also_of(v: &Vault, also: &[AlsoDto], home: Account) -> Res<Vec<(Account, Visibility)>> {
    let mut out = Vec::new();
    for a in also {
        let vis = if a.details { Visibility::Details } else { Visibility::Busy };
        out.push((account_of(v, &a.account)?, vis));
    }
    // Canonical like `Event::normalize_also`: sorted, one each, not the home calendar.
    out.retain(|(a, _)| *a != home);
    out.sort();
    out.dedup_by_key(|(a, _)| *a);
    Ok(out)
}

fn yes() -> bool {
    true
}

#[tauri::command(async)]
fn get_event(state: State<AppState>, uid: String, occurrence: Option<String>) -> Res<EventDto> {
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    with_vault_wait(&state, |v| event_dto(v, &uid, occurrence))
}

/// An event for the editor; `occurrence`: opened from that occurrence of a series.
fn event_dto(v: &Vault, uid: &str, occurrence: Option<Timestamp>) -> Res<EventDto> {
    let Some(Item::Event(mut e)) = v.snapshot().map_err(err)?.remove(uid) else {
        return Err(t!("app.eventNotFound"));
    };
    let me = v.member().map_err(err)?.unwrap_or_default();
    // One occurrence of a series: shown with its own times.
    let occurrence = occurrence.filter(|_| e.rrule.is_some());
    if let Some(o) = occurrence {
        (e.start, e.end) = (o, o + e.end.duration_since(e.start));
    }
    let checklist = habits::event_checklist(&e, e.start);
    use kaboome_core::meeting;
    let conference = e.conference.clone().filter(|s| s.to_ascii_lowercase().starts_with("https://"))
        .or_else(|| meeting::find(&e.location))
        .or_else(|| meeting::find(&e.description))
        .or_else(|| meeting::find(&e.summary));
    let unconfirmed = v.unconfirmed(&e).map_err(err)?.iter().map(|a| a.to_string()).collect();
    let (host_other, my_answer) = (e.hosted_by_other(&me), v.rsvp(&e.uid).map_err(err)?);
    let mut meeting = conference.as_deref().map(|link| {
        meeting::details(link, &format!("{}\n{}", e.location, e.description))
    }).unwrap_or_default();
    meeting.id = meeting.id.or(e.dial_in.id);
    for phone in e.dial_in.phones {
        if !meeting.phones.contains(&phone) {
            meeting.phones.push(phone);
        }
    }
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
        conference,
        meeting,
        link: e.link,
        editable: e.editable,
        invited: e.invited,
        checklist,
        also: e
            .also
            .iter()
            .map(|(a, v)| AlsoDto { account: a.as_str().into(), details: *v == Visibility::Details })
            .collect(),
        unconfirmed,
        fixed: e.fixed,
        invite: e.invite.as_str().to_ascii_lowercase(),
        host_other,
        hosted: e.host.is_some(),
        whole_group: false,
        my_answer,
    })
}

#[tauri::command(async)]
fn save_event(
    state: State<AppState>,
    event: EventDto,
    allow_plaintext: bool,
    only_this: Option<bool>,
) -> Res<Done<String>> {
    let (span, occurrence) = check_event(&event)?;
    with_undo_unless(event.uid.is_empty(), &state, |v| {
        store_event(v, event, span, occurrence, allow_plaintext, only_this)
    })
}

/// An event whose details some calendars are to show, but do not until confirmed.
#[derive(Serialize)]
struct UnconfirmedDto {
    uid: String,
    title: String,
    start: String,
    all_day: bool,
    accounts: Vec<String>,
}

#[derive(Deserialize)]
struct UnconfirmedAnswer {
    uid: String,
    accounts: Vec<String>,
}

#[tauri::command(async)]
fn unconfirmed_details(state: State<AppState>) -> Res<Vec<UnconfirmedDto>> {
    with_vault_wait(&state, |v| {
        let open = v.to_confirm(Timestamp::now()).map_err(err)?;
        Ok(open
            .into_iter()
            .map(|(e, accounts)| UnconfirmedDto {
                uid: e.uid,
                title: e.summary,
                start: e.start.to_string(),
                all_day: e.all_day,
                accounts: accounts.iter().map(|a| a.to_string()).collect(),
            })
            .collect())
    })
}

/// The user's answer for the events listed: show the details (`show`), or leave
/// those calendars at "Blocked".
#[tauri::command(async)]
fn answer_unconfirmed(state: State<AppState>, events: Vec<UnconfirmedAnswer>, show: bool) -> Res<()> {
    with_vault_wait(&state, |v| {
        for e in &events {
            let accounts = e.accounts.iter().map(|a| account_of(v, a)).collect::<Res<Vec<_>>>()?;
            if show { v.confirm_details(&e.uid, &accounts) } else { v.keep_blocked(&e.uid, &accounts) }.map_err(err)?;
        }
        Ok(())
    })
}

/// What `save_event` checks before it takes the folder: (start, end) and the occurrence.
fn check_event(event: &EventDto) -> Res<((Timestamp, Timestamp), Option<Timestamp>)> {
    let start: Timestamp = event.start.parse().map_err(err)?;
    let end: Timestamp = event.end.parse().map_err(err)?;
    let occurrence: Option<Timestamp> = event.occurrence.as_deref().map(|o| o.parse().map_err(err)).transpose()?;
    if end <= start {
        return Err(t!("app.endAfterStart"));
    }
    if event.title.trim().is_empty() {
        return Err(t!("app.titleMissing"));
    }
    Ok(((start, end), occurrence))
}

/// Saves an event from the editor (checked: `start` before `end`, a title).
fn store_event(
    v: &mut Vault,
    event: EventDto,
    (start, end): (Timestamp, Timestamp),
    occurrence: Option<Timestamp>,
    allow_plaintext: bool,
    only_this: Option<bool>,
) -> Res<String> {
    let existing = if event.uid.is_empty() { None } else { v.snapshot().map_err(err)?.remove(&event.uid) };
    // A group event someone else hosts is answered, not changed: what a guest saves
    // here goes to the host as a suggestion with the next sync (see `Syncer`).
    let me = v.member().map_err(err)?.unwrap_or_default();
    if let Some(Item::Event(old)) = &existing
        && old.hosted_by_other(&me)
    {
        let mut wanted = old.clone();
        let from = occurrence.filter(|_| old.rrule.is_some()).unwrap_or(old.start);
        wanted.shift(start.duration_since(from));
        wanted.end = wanted.start + end.duration_since(start);
        wanted.all_day = event.all_day;
        wanted.summary = event.title.trim().to_owned();
        (wanted.location, wanted.description) = (event.location, event.notes);
        v.save_user_item(&Item::Event(wanted), false).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        return Ok(event.uid);
    }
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
        Some(Item::Event(mut series)) if series.rrule.is_some() && occurrence.is_some() && only_this == Some(true) => {
            let mut one = series.detach(occurrence.unwrap_or(series.start), Vault::new_uid(&AwsLc).map_err(err)?);
            one.summary = event.title.trim().to_owned();
            (one.location, one.description) = (event.location, event.notes);
            (one.start, one.end, one.all_day) = (start, end, event.all_day);
            one.transp = if event.busy { Transp::Busy } else { Transp::Free };
            one.encrypt = event.encrypt;
            one.fixed = event.fixed;
            one.account = account_of(v, &event.account)?;
            one.also = also_of(v, &event.also, one.account)?;
            one.attendees = attendees_of(&event.attendees, &one.attendees)?;
            v.release(&mut one, Some(&series), allow_plaintext).map_err(err)?;
            // Checked and tagged like any other guests, or the occurrence would reach none of them.
            one.host = group_guests(v, one.account, one.host.take(), event.whole_group, &mut one.attendees)?;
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
    let before = old.clone();
    let conference = old.as_ref().and_then(|e| e.conference.clone());
    let organizer = old.as_ref().and_then(|e| e.organizer.clone());
    let dial_in = old.as_ref().map(|e| e.dial_in.clone()).unwrap_or_default();
    // The whole series, edited from one occurrence: the series moves by as
    // much as that occurrence did, its marks (left out, checked) along with it.
    let old_attendees = old.as_ref().map(|o| o.attendees.clone()).unwrap_or_default();
    let old_host = old.as_ref().and_then(|o| o.host.clone());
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
    let rrule = repeat_rule(Some(&event.repeat));
    // Only rules the core can expand are stored.
    if let Some(r) = &rrule {
        kaboome_core::recur::parse(r)?;
    }
    let account = account_of(v, &event.account)?;
    let invite = invite_of(&event.invite)?;
    let mut attendees = attendees_of(&event.attendees, &old_attendees)?;
    let host = group_guests(v, account, old_host, event.whole_group, &mut attendees)?;
    if host.is_some() && invite.is_native() {
        return Err(t!("app.groupInviteEncrypted"));
    }
    if invite.is_native() && event.attendees.is_empty() {
        return Err(t!("item.inviteNoGuests"));
    }
    if invite.is_native() && rrule.is_some() {
        return Err(t!("item.inviteRecurring"));
    }
    let mut e = Event {
        uid: uid.clone(),
        account,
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
        organizer,
        attendees,
        conference,
        dial_in,
        link: None,
        editable: true,
        invited: false,
        done,
        ticks,
        also: also_of(v, &event.also, account)?,
        released: vec![],
        invite,
        host,
        fixed: event.fixed,
    };
    v.release(&mut e, before.as_ref(), allow_plaintext).map_err(err)?;
    v.save_user_item(&Item::Event(e), allow_plaintext).map_err(err)?;
    v.replan(Timestamp::now()).map_err(err)?;
    Ok(uid)
}

/// Removes an event. Native events (Google/Outlook) are removed at the provider
/// on the next sync: deleted if they are the user's own, declined if they are an
/// invitation. Copies of a calendar this device does not reach stay read-only.
#[tauri::command(async)]
fn delete_event(state: State<AppState>, uid: String, occurrence: Option<String>) -> Res<Done<()>> {
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    with_undo(&state, |v| remove_event(v, &uid, occurrence))
}

/// Removes an event, or with `occurrence` just that one of a local series.
fn remove_event(v: &mut Vault, uid: &str, occurrence: Option<Timestamp>) -> Res<()> {
    if v.is_read_only_copy(uid).map_err(err)? {
        return Err(t!("app.deleteOnOtherDevice"));
    }
    // A group event someone else hosts: removing it here means declining.
    let me = v.member().map_err(err)?.unwrap_or_default();
    if let Some(Item::Event(e)) = v.snapshot_shared().map_err(err)?.get(uid)
        && e.hosted_by_other(&me)
    {
        return answer(v, uid, "DECLINED");
    }
    // Just one occurrence of a series: it is left out.
    if let (Some(o), Some(Item::Event(mut e))) = (occurrence, v.snapshot().map_err(err)?.remove(uid))
        && e.rrule.is_some()
        && e.origin == Origin::Local
    {
        e.exclude(o);
        let plain = !e.encrypt;
        v.save_user_item(&Item::Event(e), plain).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        return Ok(());
    }
    v.delete_user_item(uid).map_err(err)?;
    v.replan(Timestamp::now()).map_err(err)?;
    Ok(())
}

/// Focus time the user reserves by hand (pinned). Returns its UID.
#[tauri::command(async)]
fn add_focus(state: State<AppState>, account: String, start: String, end: String) -> Res<Done<String>> {
    let (start, end): (Timestamp, Timestamp) = (start.parse().map_err(err)?, end.parse().map_err(err)?);
    with_undo(&state, |v| v.add_focus(account_of(v, &account)?, start, end, Timestamp::now()).map_err(err))
}

/// Gives up focus time created or moved by hand.
#[tauri::command(async)]
fn remove_focus(state: State<AppState>, uid: String) -> Res<Done<()>> {
    with_undo(&state, |v| v.remove_focus(&uid, Timestamp::now()).map_err(err))
}

/// Drag and drop in the calendar: a new time for an event or a task block.
/// A moved block stays where it was put (pinned); the plan adapts around it.
#[tauri::command(async)]
fn reschedule(
    state: State<AppState>,
    uid: String,
    start: String,
    end: String,
    occurrence: Option<String>,
) -> Res<Done<()>> {
    let start: Timestamp = start.parse().map_err(err)?;
    let end: Timestamp = end.parse().map_err(err)?;
    let occurrence: Option<Timestamp> = occurrence.map(|o| o.parse().map_err(err)).transpose()?;
    if end <= start {
        return Err(t!("app.endAfterStart"));
    }
    with_undo(&state, |v| move_entry(v, &uid, start, end, occurrence))
}

/// The body of `reschedule` (checked: `start` before `end`).
fn move_entry(v: &mut Vault, uid: &str, start: Timestamp, end: Timestamp, occurrence: Option<Timestamp>) -> Res<()> {
    let me = v.member().map_err(err)?.unwrap_or_default();
    let item = match v.snapshot().map_err(err)?.remove(uid) {
        // A group event someone else hosts is answered, not changed.
        Some(Item::Event(e)) if e.hosted_by_other(&me) => return Err(t!("sync.notHost")),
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
fn finish_task(state: State<AppState>, uid: String, block: Option<String>) -> Res<Done<i64>> {
    with_undo(&state, |v| Ok(v.finish_task(&uid, block.as_deref(), Timestamp::now()).map_err(err)?.as_mins()))
}

/// Focus time that passed without being tracked: "I did work on this task then".
#[tauri::command(async)]
fn confirm_block(state: State<AppState>, uid: String, task_uid: String, done: bool) -> Res<Done<()>> {
    with_undo(&state, |v| v.confirm_block(&uid, &task_uid, done, Timestamp::now()).map_err(err))
}

/// Commits a task to a day (`2026-11-02`), optionally to a focus block of that
/// day; `None` takes it back to the list.
#[tauri::command(async)]
fn commit_task(state: State<AppState>, uid: String, day: Option<String>, block: Option<String>) -> Res<Done<()>> {
    let day: Option<jiff::civil::Date> = day.filter(|d| !d.is_empty()).map(|d| d.parse().map_err(err)).transpose()?;
    with_undo(&state, |v| v.commit_task(&uid, day, block.as_deref(), Timestamp::now()).map_err(err))
}

/// Replaces a task by smaller steps (title, minutes).
#[tauri::command(async)]
fn split_task(state: State<AppState>, uid: String, steps: Vec<(String, i64)>) -> Res<Done<Vec<String>>> {
    let steps: Vec<(String, SignedDuration)> =
        steps.into_iter().map(|(s, m)| (s, SignedDuration::from_mins(m))).collect();
    with_undo(&state, |v| v.split_task(&uid, &steps, Timestamp::now()).map_err(err))
}

/// Work done without Kaboome running, logged afterwards.
#[tauri::command(async)]
fn log_work(state: State<AppState>, uid: String, start: String, end: String, done: bool) -> Res<Done<()>> {
    let (start, end): (Timestamp, Timestamp) = (start.parse().map_err(err)?, end.parse().map_err(err)?);
    with_undo(&state, |v| v.log_work(&uid, start, end, done, Timestamp::now()).map(drop).map_err(err))
}

/// A state (sick, away …) with its rules, for the UI.
#[derive(Serialize, Deserialize)]
struct StateDto {
    /// Empty for a new one.
    uid: String,
    title: String,
    notes: String,
    start: String,
    end: Option<String>,
    /// RRULE: repeats like an event; then `end` ends the first occurrence.
    #[serde(default)]
    repeat: Option<String>,
    /// As stored (`pause=<uid>`, `effort=<uid>/PT30M`, `nofocus`, `focusmax=PT2H`).
    rules: Vec<String>,
    /// Read-only: the rules in words.
    #[serde(default, skip_deserializing)]
    rules_text: Vec<String>,
    #[serde(default, skip_deserializing)]
    active: bool,
}

#[tauri::command(async)]
fn states(state: State<AppState>) -> Res<Vec<StateDto>> {
    with_vault_wait(&state, |v| state_dtos(v, Timestamp::now()))
}

/// States for the UI: repeating ones, and the others unless they ended over a week ago.
fn state_dtos(v: &Vault, now: Timestamp) -> Res<Vec<StateDto>> {
    let snap = v.snapshot_shared().map_err(err)?;
    let tz = v.tz().clone();
    let title = |uid: &str| snap.get(uid).map_or_else(|| uid.to_owned(), |i| i.summary().to_owned());
    let mut out: Vec<StateDto> = snap
        .values()
        .filter_map(|i| if let Item::State(s) = i { Some(s) } else { None })
        .filter(|s| s.uid != FOCUS_HOURS_UID)
        .filter(|s| s.rrule.is_some() || s.end.is_none_or(|e| e > now - SignedDuration::from_hours(24 * 7)))
        .map(|s| StateDto {
            uid: s.uid.clone(),
            title: s.summary.clone(),
            notes: s.description.clone(),
            start: s.start.to_string(),
            end: s.end.map(|e| e.to_string()),
            repeat: s.rrule.clone(),
            rules: s.rules.iter().map(Rule::encode).collect(),
            rules_text: s
                .rules
                .iter()
                .map(|r| match r {
                    Rule::Pause(u) => t!("app.rulePause", task = title(u)),
                    Rule::Effort(u, d) => t!("app.ruleEffort", task = title(u), mins = d.as_mins()),
                    Rule::NoFocus => t!("app.ruleNoFocus"),
                    Rule::FocusMax(d) => t!("app.ruleFocusMax", mins = d.as_mins()),
                    Rule::FocusHours(h) => {
                        let names = t!("date.weekdays");
                        let names: Vec<&str> = names.split(',').collect();
                        let days: Vec<&str> = h.days().filter_map(|d| names.get(d as usize).copied()).collect();
                        let (from, to) = h.span();
                        t!("app.ruleFocusHours", days = days.join(", "), from = hour_min(from), to = hour_min(to))
                    }
                })
                .collect(),
            active: s.covers(now, &tz),
        })
        .collect();
    out.sort_by(|a, b| a.start.cmp(&b.start));
    Ok(out)
}

/// The hours focus time is kept to, if the user set any (`FOCUS_HOURS_UID`).
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct FocusHoursDto {
    /// 0 is Monday.
    days: Vec<u8>,
    /// `09:00`
    from: String,
    to: String,
}

/// `None`: any free time will do, the default.
#[tauri::command(async)]
fn focus_hours(state: State<AppState>) -> Res<Option<FocusHoursDto>> {
    with_vault_wait(&state, stored_focus_hours)
}

fn stored_focus_hours(v: &mut Vault) -> Res<Option<FocusHoursDto>> {
    let snap = v.snapshot_shared().map_err(err)?;
    let Some(Item::State(s)) = snap.get(FOCUS_HOURS_UID) else { return Ok(None) };
    // The settings show one span; more of them can only come from the folder.
    Ok(s.rules.iter().find_map(|r| match r {
        Rule::FocusHours(h) => {
            Some(FocusHoursDto { days: h.days().collect(), from: hour_min(h.span().0), to: hour_min(h.span().1) })
        }
        _ => None,
    }))
}

#[tauri::command(async)]
fn set_focus_hours(state: State<AppState>, hours: Option<FocusHoursDto>) -> Res<()> {
    with_vault_wait(&state, |v| store_focus_hours(v, hours, Timestamp::now()))
}

fn store_focus_hours(v: &mut Vault, hours: Option<FocusHoursDto>, now: Timestamp) -> Res<()> {
    let old = match v.snapshot_shared().map_err(err)?.get(FOCUS_HOURS_UID) {
        Some(Item::State(s)) => Some(s.clone()),
        _ => None,
    };
    match hours {
        Some(h) => {
            let hours = parse_hour_min(&h.from)
                .zip(parse_hour_min(&h.to))
                .and_then(|(from, to)| FocusHours::new(h.days, from, to))
                .ok_or_else(|| t!("app.badHours"))?;
            let s = kaboome_core::model::State {
                uid: FOCUS_HOURS_UID.into(),
                summary: t!("app.focusHours"),
                description: String::new(),
                // From the beginning of the day on, and the same on every change.
                start: old.map_or_else(
                    || kaboome_core::schedule::day_start(kaboome_core::schedule::day_of(now, v.tz()), v.tz()),
                    |s| s.start,
                ),
                end: None,
                rrule: None,
                rules: vec![Rule::FocusHours(hours)],
            };
            v.save_user_item(&Item::State(s), false).map_err(err)?;
        }
        None if old.is_some() => v.delete_user_item(FOCUS_HOURS_UID).map_err(err)?,
        None => return Ok(()),
    }
    v.replan(now).map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
fn planner_settings(state: State<AppState>) -> Res<Planner> {
    with_vault_wait(&state, |v| v.planner().map_err(err))
}

/// For all devices of the user, so that they all make the same plan. `shown` is what the
/// page showed: only what differs from it is changed.
#[tauri::command(async)]
fn set_planner_settings(state: State<AppState>, shown: Planner, planner: Planner) -> Res<()> {
    with_vault_wait(&state, |v| store_planner(v, &shown, &planner, Timestamp::now()))
}

fn store_planner(v: &mut Vault, shown: &Planner, new: &Planner, now: Timestamp) -> Res<()> {
    v.set_planner(shown, new).map_err(err)?;
    v.replan(now).map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
fn save_state(state: State<AppState>, item: StateDto) -> Res<Done<String>> {
    let (start, end, repeat, rules) = check_state(&item)?;
    with_undo_unless(item.uid.is_empty(), &state, |v| store_state(v, item, start, end, repeat, rules))
}

/// A repetition rule as the UI sends it: blank is none, an `RRULE:` prefix goes.
fn repeat_rule(r: Option<&str>) -> Option<String> {
    let r = r?.trim();
    let r = r.strip_prefix("RRULE:").unwrap_or(r).trim();
    (!r.is_empty()).then(|| r.to_owned())
}

type CheckedState = (Timestamp, Option<Timestamp>, Option<String>, Vec<Rule>);

/// What `save_state` checks before it takes the folder: times, repetition, rules.
fn check_state(item: &StateDto) -> Res<CheckedState> {
    let start: Timestamp = item.start.parse().map_err(err)?;
    let end: Option<Timestamp> =
        item.end.as_deref().filter(|e| !e.is_empty()).map(|e| e.parse().map_err(err)).transpose()?;
    if item.title.trim().is_empty() {
        return Err(t!("app.titleMissing"));
    }
    if end.is_some_and(|e| e <= start) {
        return Err(t!("app.endAfterStart"));
    }
    let repeat = repeat_rule(item.repeat.as_deref());
    if let Some(r) = &repeat {
        kaboome_core::recur::parse(r).map_err(err)?;
        if end.is_none() {
            return Err(t!("app.stateRepeatEnd"));
        }
    }
    let rules = item
        .rules
        .iter()
        .map(|r| Rule::decode(r).ok_or_else(|| t!("app.badRule", rule = r.clone())))
        .collect::<Res<Vec<Rule>>>()?;
    Ok((start, end, repeat, rules))
}

fn store_state(
    v: &mut Vault,
    item: StateDto,
    start: Timestamp,
    end: Option<Timestamp>,
    repeat: Option<String>,
    rules: Vec<Rule>,
) -> Res<String> {
    let uid = if item.uid.is_empty() { Vault::new_uid(&AwsLc).map_err(err)? } else { item.uid.clone() };
    let s = kaboome_core::model::State {
        uid: uid.clone(),
        summary: item.title.trim().to_owned(),
        description: item.notes,
        start,
        end,
        rrule: repeat,
        rules,
    };
    v.save_user_item(&Item::State(s), false).map_err(err)?;
    v.replan(Timestamp::now()).map_err(err)?;
    Ok(uid)
}

#[tauri::command(async)]
fn delete_state(state: State<AppState>, uid: String) -> Res<Done<()>> {
    with_undo(&state, |v| {
        v.delete_user_item(&uid).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

/// Makes a calendar (Google, shared with others) a group with a new key.
#[tauri::command]
async fn make_group(state: State<'_, AppState>, account: String) -> Res<()> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::make_group(v, a).map_err(err)
    })
    .await
}

#[derive(Serialize)]
struct Invitation {
    code: String,
    check: String,
}

/// An invitation to show as QR code (valid five minutes).
#[tauri::command]
async fn group_invite(state: State<'_, AppState>, account: String) -> Res<Invitation> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        let (code, check) = kaboome_google::device::group_invite(v, a, Timestamp::now()).map_err(err)?;
        Ok(Invitation { code: code.to_string(), check })
    })
    .await
}

/// Joins a group with the code of an invitation; returns the check code.
#[tauri::command]
async fn group_join(
    state: State<'_, AppState>,
    account: String,
    code: String,
) -> Res<kaboome_google::device::Joined> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::group_join(v, a, code.trim(), Timestamp::now()).map_err(err)
    })
    .await
}

#[tauri::command]
async fn rotate_group_key(state: State<'_, AppState>, account: String) -> Res<()> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::rotate_group_key(v, a).map_err(err)
    })
    .await
}

/// A new personal key; returns the new recovery code (shown once).
#[tauri::command]
async fn rotate_own_key(state: State<'_, AppState>) -> Res<String> {
    on_vault(&state, |v| kaboome_google::device::rotate_own_key(v).map(|c| c.to_string()).map_err(err)).await
}

/// Takes over the recovery code after the key was rotated on another device.
#[tauri::command]
async fn rekey(state: State<'_, AppState>, code: String) -> Res<()> {
    on_vault(&state, move |v| kaboome_google::device::rekey(v, code.trim()).map_err(err)).await
}

/// Checks off (or unchecks) one occurrence of a Kaboome event.
#[tauri::command(async)]
fn set_event_done(state: State<AppState>, uid: String, start: String, done: bool) -> Res<Done<()>> {
    let start: Timestamp = start.parse().map_err(err)?;
    with_undo(&state, |v| v.set_event_done(&uid, start, done).map_err(err))
}

#[derive(Serialize)]
struct ReviewItem {
    key: String,
    /// Goes back with the decision, so that it counts for what was shown.
    stamp: String,
    change: &'static str,
    item_kind: &'static str,
    title: String,
    fields: Vec<FieldDto>,
    error: Option<String>,
    exposes_plaintext: bool,
    /// Moves an event whose time the user fixed.
    moves_fixed: bool,
    /// Deleted elsewhere while this change waited: approving brings it back ("returns"),
    /// but not a native event, which only its provider can create ("stays" deleted).
    gone: Option<&'static str>,
    /// Deleting a native event: an invitation is declined, an own event deleted
    /// at the provider (for everyone invited).
    native: Option<&'static str>,
    /// A guest of a group event suggests this change (address, name).
    suggested_by: Option<String>,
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
        Item::State(s) => Some((s.start.to_string(), s.end.unwrap_or(s.start).to_string())),
        Item::Task(_) => None,
    }
}

use kaboome_google::mail;

#[tauri::command(async)]
fn recent_mail(state: State<AppState>, enabled: Option<bool>) -> Res<bool> {
    with_vault_wait(&state, move |v| {
        if let Some(on) = enabled {
            mail::widget::set_enabled(v, on).map_err(err)?;
            if on {
                autosync::request();
            }
        }
        mail::widget::enabled(v).map_err(err)
    })
}

#[tauri::command(async)]
fn mail_status(state: State<AppState>) -> Res<Vec<mail::Status>> {
    with_vault_wait(&state, |v| mail::status(v).map_err(err))
}

/// Waits for no sync and no mail server: a check under way finds the mailbox gone.
#[tauri::command(async)]
fn mail_remove(state: State<AppState>, source: mail::Source, link: Option<String>) -> Res<()> {
    with_vault_wait(&state, |v| match link {
        Some(url) => mail::dismiss(v, source, &url).map_err(err),
        None => mail::forget(v, source).map_err(err),
    })
}

#[tauri::command(async)]
fn mail_authorize(app: tauri::AppHandle, state: State<AppState>, source: mail::Source) -> Res<()> {
    let v = with_vault_wait(&state, |v| v.sibling().map_err(err))?;
    let open = |url: &str| app.opener().open_url(url, None::<&str>).is_ok();
    let token = mail::authorize(&v, source, &open).map_err(err)?;
    mail::store_login(&v, source, token).map_err(err)
}

#[tauri::command(async)]
fn imap_connect(state: State<AppState>, host: String, port: u16, user: String, password: String) -> Res<()> {
    let v = with_vault_wait(&state, |v| v.sibling().map_err(err))?;
    mail::connect_imap(&v, host, port, user, password).map_err(err)
}

#[tauri::command(async)]
fn import_invitation(state: State<AppState>, raw: Vec<u8>) -> Res<kaboome_google::invitations::Import> {
    with_vault_wait(&state, |v| kaboome_google::invitations::import(v, &raw).map_err(err))
}

#[tauri::command(async)]
fn schedule_invitation(
    state: State<AppState>, draft: kaboome_google::invitations::Draft, start: String, end: String,
) -> Res<bool> {
    with_vault_wait(&state, |v| {
        kaboome_google::invitations::schedule(v, draft, start.parse().map_err(err)?, end.parse().map_err(err)?)
            .map_err(err)
    })
}

#[tauri::command(async)]
fn review(state: State<AppState>) -> Res<Vec<ReviewItem>> {
    with_vault_wait(&state, |v| review_items(v))
}

/// Pending changes in the folder, for the review list.
fn review_items(v: &Vault) -> Res<Vec<ReviewItem>> {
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
    v.review()
        .map_err(err)?
        .into_iter()
        .map(|c| {
            let suggested_by = v.suggested_by(&c).map_err(err)?;
            let exposes_plaintext = c.exposes_plaintext();
            let moves_fixed = c.moves_fixed();
            // A waiting deletion brings nothing back.
            let gone = match &c {
                Change::Modified { before, .. } if v.comes_back(c.key()).map_err(err)? => {
                    Some(if before.is_native() { "stays" } else { "returns" })
                }
                _ => None,
            };
            let key = c.key().to_owned();
            let stamp = c.stamp(&tz);
            Ok(match c {
                Change::Added(i) => ReviewItem {
                    key,
                    stamp,
                    change: "added",
                    item_kind: i.kind().as_str(),
                    title: i.summary().into(),
                    fields: fields(&i, true),
                    error: None,
                    exposes_plaintext,
                    moves_fixed,
                    gone,
                    native: None,
                    suggested_by: None,
                    time_before: None,
                    time_after: span(&i),
                },
                Change::Modified { before, after } => ReviewItem {
                    key,
                    stamp,
                    change: "modified",
                    item_kind: after.kind().as_str(),
                    title: after.summary().into(),
                    fields: diff::changes(&before, &after, &tz)
                        .into_iter()
                        .map(|f| FieldDto { label: f.label, before: f.before, after: f.after })
                        .collect(),
                    error: None,
                    exposes_plaintext,
                    moves_fixed,
                    gone,
                    native: None,
                    suggested_by,
                    time_before: span(&before),
                    time_after: span(&after),
                },
                Change::Deleted(i) => ReviewItem {
                    key,
                    stamp,
                    change: "deleted",
                    item_kind: i.kind().as_str(),
                    title: i.summary().into(),
                    fields: fields(&i, false),
                    error: None,
                    exposes_plaintext,
                    moves_fixed,
                    gone,
                    native: match &i {
                        Item::Event(e) if e.origin == Origin::Google && e.invited => Some("decline"),
                        Item::Event(e) if e.origin == Origin::Google => Some("delete"),
                        _ => None,
                    },
                    suggested_by: None,
                    time_before: span(&i),
                    time_after: None,
                },
                Change::Invalid { path, error, before } => ReviewItem {
                    key,
                    stamp,
                    change: "invalid",
                    item_kind: before.as_ref().map_or("event", |b| b.kind().as_str()),
                    title: path,
                    fields: vec![],
                    error: Some(error),
                    exposes_plaintext,
                    moves_fixed,
                    gone,
                    native: None,
                    suggested_by: None,
                    time_before: None,
                    time_after: None,
                },
            })
        })
        .collect()
}

/// `shown`: the changes as the user saw them, see `Vault::approve_shown`.
#[tauri::command(async)]
fn approve(state: State<AppState>, shown: Vec<Shown>, allow_plaintext: bool) -> Res<()> {
    with_vault_wait(&state, |v| {
        let keys = v.approve_shown(&shown, allow_plaintext).map_err(err)?;
        mail::widget::clear_review(v, &keys).map_err(err)?;
        v.replan(Timestamp::now()).map_err(err)?;
        Ok(())
    })
}

#[tauri::command(async)]
fn reject(state: State<AppState>, shown: Vec<Shown>) -> Res<()> {
    with_vault_wait(&state, |v| {
        let keys = v.reject_shown(&shown).map_err(err)?;
        mail::widget::clear_review(v, &keys).map_err(err)
    })
}

#[derive(Serialize, Clone, Default)]
struct SyncResult {
    /// No connection: nothing happened, the next attempt follows by itself.
    offline: bool,
    /// The changes in the review come first: only what the user hid was sent.
    review_first: bool,
    received: usize,
    merged: usize,
    removed: usize,
    pushed: usize,
    deleted_remote: usize,
    calendar_written: usize,
    calendar_removed: usize,
    skipped: Vec<String>,
    /// Something waits because it can still be undone: sync again soon.
    held: bool,
    /// Days whose committed tasks do not fit into the free time: day, calendar,
    /// minutes of focus time missing.
    at_risk: Vec<(String, String, i64)>,
}

/// One sync with Google/Outlook, on the folder the caller holds (see `autosync`).
fn sync_now(v: &mut Vault) -> Res<SyncResult> {
    let (r, plan) = kaboome_google::device::sync(v, Timestamp::now()).map_err(err)?;
    #[cfg(any(desktop, target_os = "android"))]
    {
        // The mailboxes are checked after the sync, on their own (`autosync::check_mail`).
        kaboome_google::invitations::reconcile(v).map_err(err)?;
    }
    // Context calendars every few hours (their errors stay with each of them).
    if let Err(e) = kaboome_google::context::refresh(v, false) {
        eprintln!("context calendars: {e}");
    }
    Ok(SyncResult {
        offline: false,
        review_first: false,
        received: r.received,
        merged: r.merged,
        removed: r.removed,
        pushed: r.pushed,
        deleted_remote: r.deleted_remote,
        calendar_written: r.owned_written,
        calendar_removed: r.owned_deleted,
        skipped: r.skipped,
        held: r.held,
        at_risk: plan
            .at_risk
            .iter()
            .map(|x| (x.day.to_string(), v.account_label(x.account), x.missing.as_mins()))
            .collect(),
    })
}

/// Context calendars (shared by colleagues, family …): only copied into
/// `data/context/calendars/` for a local assistant; see `kaboome_google::context`.
#[tauri::command(async)]
fn context_calendars(state: State<AppState>) -> Res<Vec<kaboome_google::context::ContextCalendar>> {
    with_vault_wait(&state, |v| kaboome_google::context::list(v).map_err(err))
}

/// Calendars an account can read that could become context calendars.
#[tauri::command]
async fn context_choices(state: State<'_, AppState>, account: String) -> Res<Vec<kaboome_core::google::CalendarChoice>> {
    on_vault(&state, move |v| kaboome_google::context::choices(v, &account).map_err(err)).await
}

#[tauri::command]
async fn add_context_calendar(state: State<'_, AppState>, account: String, calendar: String, name: String) -> Res<()> {
    on_vault(&state, move |v| kaboome_google::context::add(v, &account, &calendar, &name).map(drop).map_err(err)).await
}

#[tauri::command(async)]
fn remove_context_calendar(state: State<AppState>, id: String) -> Res<()> {
    with_vault_wait(&state, |v| kaboome_google::context::remove(v, &id).map_err(err))
}

/// Expert mode: opens the data folder in VS Code. Desktop only; the command and
/// its argument are fixed, nothing from the UI reaches the shell.
#[cfg(desktop)]
#[tauri::command(async)]
fn open_in_editor(state: State<AppState>) -> Res<()> {
    let dir = with_vault_wait(&state, |v| Ok(v.data_dir().to_owned()))?;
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
#[tauri::command(async)]
fn open_in_editor() -> Res<()> {
    Err(t!("app.desktopOnly"))
}

#[tauri::command]
fn has_editor() -> bool {
    cfg!(desktop)
}

/// Who can answer on this device, for the one list in the chat.
#[derive(Serialize)]
struct AgentModels {
    /// Which backend answers; `local` says whether everything stays on this device.
    backend: kaboome_agent::BackendKind,
    local: bool,
    /// Empty if the one stored is a cloud model of Ollama: it is not used.
    current: String,
    /// The local models that are there.
    models: Vec<String>,
    /// The local model used last (or the default), also when nothing answers for it now.
    local_model: String,
    /// Claude's models; none where Claude cannot be chosen (phones).
    claude_models: Vec<String>,
    /// Ollama has cloud models, which are left out.
    cloud_hidden: bool,
    /// running, stopped or missing: the chat shows the matching help.
    ollama: Option<kaboome_agent::OllamaState>,
    /// signed-in, signed-out, outdated, unknown or missing. Claude Code is only asked when Claude is chosen.
    claude: Option<kaboome_agent::claude::Status>,
    /// Which Claude Code that is.
    claude_cli: Option<kaboome_agent::claude::Info>,
}

fn meta_text(v: &Vault, key: &str) -> Option<String> {
    v.meta(key).ok().flatten().map(|m| String::from_utf8_lossy(&m).into_owned()).filter(|s| !s.is_empty())
}

/// Every backend remembers its own model.
fn model_key(backend: kaboome_agent::BackendKind) -> &'static str {
    match backend {
        kaboome_agent::BackendKind::Ollama | kaboome_agent::BackendKind::Device => "agent.model",
        kaboome_agent::BackendKind::Claude => "agent.claude.model",
    }
}

fn current_model(v: &Vault, backend: kaboome_agent::BackendKind) -> String {
    let default = match backend {
        kaboome_agent::BackendKind::Ollama => kaboome_agent::DEFAULT_MODEL,
        kaboome_agent::BackendKind::Device => kaboome_agent::device::MODEL.name,
        kaboome_agent::BackendKind::Claude => kaboome_agent::claude::MODELS[0],
    };
    meta_text(v, model_key(backend)).unwrap_or_else(|| default.into())
}

/// Where the user said Claude Code is, if it is not found by itself.
fn claude_path(v: &Vault) -> Option<PathBuf> {
    meta_text(v, "agent.claude.path").map(PathBuf::from)
}

/// The model this device's assistant runs on.
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn chosen_backend(app: &tauri::AppHandle, v: &Vault) -> Res<Box<dyn kaboome_agent::Backend>> {
    use kaboome_agent::{BackendKind, Ollama, OllamaBackend, claude};
    let backend = BackendKind::load(v);
    let model = current_model(v, backend);
    Ok(match backend {
        BackendKind::Ollama => Box::new(OllamaBackend { ollama: Ollama::local(), model }),
        #[cfg(target_os = "android")]
        BackendKind::Device => Box::new(kaboome_agent::device::DeviceBackend(PhoneModel(app.clone()))),
        #[cfg(not(target_os = "android"))]
        BackendKind::Device => return Err(t!("agent.deviceAbsent")),
        // Looked for when the turn starts: that can take a while, and `v` is locked here.
        BackendKind::Claude => Box::new(claude::ClaudeBackend { chosen: claude_path(v), model }),
    })
}

#[tauri::command]
async fn agent_models(state: State<'_, AppState>) -> Res<AgentModels> {
    use kaboome_agent::{BackendKind, Ollama, OllamaState, claude, launch};
    let (backend, current, local_model, path) = with_vault_wait(&state, |v| {
        let backend = BackendKind::load(v);
        Ok((backend, current_model(v, backend), current_model(v, BackendKind::default()), claude_path(v)))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut out = AgentModels {
            backend,
            local: backend.is_local(),
            current,
            models: vec![],
            local_model,
            claude_models: vec![],
            cloud_hidden: false,
            ollama: None,
            claude: None,
            claude_cli: None,
        };
        // The phone asks for the model's download by itself (`device_model`).
        if BackendKind::default() == BackendKind::Device {
            out.models = vec![out.local_model.clone()];
            return Ok(out);
        }
        out.claude_models = claude::MODELS.map(String::from).into();
        std::thread::scope(|s| {
            let status = (backend == BackendKind::Claude).then(|| s.spawn(|| claude::status(path.as_deref())));
            let o = Ollama::local();
            let found = launch::state(&o);
            let mut cloud = vec![];
            if found == OllamaState::Running {
                (out.models, cloud) = match o.tool_models() {
                    Ok(models) => (models.local, models.cloud),
                    // Only whoever uses Ollama has to hear about it.
                    Err(e) if backend == BackendKind::Ollama => return Err(e),
                    Err(_) => (vec![], vec![]),
                };
            }
            out.cloud_hidden = !cloud.is_empty();
            // One chosen earlier is neither shown as the one in use nor offered as the way back.
            if kaboome_agent::is_cloud_name(&out.local_model) || cloud.contains(&out.local_model) {
                out.cloud_hidden = true;
                out.local_model = kaboome_agent::DEFAULT_MODEL.into();
                if backend == BackendKind::Ollama {
                    out.current.clear();
                }
            }
            out.ollama = Some(found);
            if let Some(s) = status {
                let (status, cli) = s.join().unwrap_or((claude::Status::Missing, None));
                (out.claude, out.claude_cli) = (Some(status), cli);
            }
            Ok(())
        })?;
        Ok(out)
    })
    .await
    .map_err(err)?
}

#[tauri::command(async)]
fn agent_backend(state: State<AppState>) -> Res<kaboome_agent::BackendKind> {
    with_vault_wait(&state, |v| Ok(kaboome_agent::BackendKind::load(v)))
}

/// Chooses who answers on this device, backend and model in one. Going to Claude needs
/// `consent`: the dialog that says what is sent to Anthropic was just confirmed.
#[tauri::command(async)]
fn agent_choose(state: State<AppState>, backend: kaboome_agent::BackendKind, model: String, consent: bool) -> Res<()> {
    if cfg!(mobile) != (backend == kaboome_agent::BackendKind::Device) {
        return Err(t!("app.desktopOnly"));
    }
    with_vault_wait(&state, |v| choose_model(v, backend, &model, consent))
}

fn choose_model(v: &Vault, backend: kaboome_agent::BackendKind, model: &str, consent: bool) -> Res<()> {
    use kaboome_agent::{BackendKind, claude};
    if model.is_empty() || (backend == BackendKind::Claude && !claude::MODELS.contains(&model)) {
        return Err(t!("app.internal"));
    }
    if backend == BackendKind::Ollama && kaboome_agent::is_cloud_name(model) {
        return Err(t!("agent.cloudModel", model = model));
    }
    // Another model of the backend in use sends nothing to anyone new.
    if backend != BackendKind::load(v) {
        backend.store(v, consent)?;
    }
    v.set_meta(model_key(backend), model.as_bytes()).map_err(err)
}

/// Where the phone's model is: not there, on its way, being checked, ready.
#[derive(Serialize, serde::Deserialize)]
struct DeviceModelStatus {
    supported: bool,
    /// absent, downloading, waiting, verifying, ready or failed
    stage: String,
    /// Bytes loaded or checked so far.
    done: u64,
    #[serde(default)]
    bytes: u64,
}

#[tauri::command(async)]
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn device_model(app: tauri::AppHandle) -> Res<DeviceModelStatus> {
    #[cfg(target_os = "android")]
    {
        let model = kaboome_agent::device::MODEL;
        let mut s: DeviceModelStatus =
            app.state::<AssistantPlugin>().0.run_mobile_plugin("status", model).map_err(device_error)?;
        s.bytes = model.bytes;
        Ok(s)
    }
    #[cfg(not(target_os = "android"))]
    Ok(DeviceModelStatus { supported: false, stage: "absent".into(), done: 0, bytes: 0 })
}

/// Loads the model onto the phone; `metered`: also over mobile data.
#[tauri::command(async)]
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn device_model_download(app: tauri::AppHandle, metered: bool) -> Res<()> {
    #[cfg(target_os = "android")]
    {
        #[derive(Serialize)]
        struct Args {
            #[serde(flatten)]
            model: kaboome_agent::device::ModelFile,
            metered: bool,
        }
        let args = Args { model: kaboome_agent::device::MODEL, metered };
        app.state::<AssistantPlugin>().0.run_mobile_plugin("download", args).map_err(device_error)
    }
    #[cfg(not(target_os = "android"))]
    Err(t!("agent.deviceAbsent"))
}

/// Ends the answer the phone's model is working on; `agent_chat` then returns.
#[tauri::command(async)]
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn device_model_stop(app: tauri::AppHandle) -> Res<()> {
    #[cfg(target_os = "android")]
    return app.state::<AssistantPlugin>().0.run_mobile_plugin("stop", ()).map_err(device_error);
    #[cfg(not(target_os = "android"))]
    Ok(())
}

/// Stops the download or deletes the model.
#[tauri::command(async)]
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn device_model_remove(app: tauri::AppHandle) -> Res<()> {
    #[cfg(target_os = "android")]
    return app.state::<AssistantPlugin>().0.run_mobile_plugin("remove", ()).map_err(device_error);
    #[cfg(not(target_os = "android"))]
    Ok(())
}

/// Where Claude Code is on this computer; empty: look for it.
#[tauri::command(async)]
fn claude_set_path(state: State<AppState>, path: String) -> Res<()> {
    let path = path.trim();
    if !path.is_empty() && kaboome_agent::claude::find(Some(std::path::Path::new(path))).is_none() {
        return Err(t!("agent.claudeMissing"));
    }
    with_vault_wait(&state, |v| v.set_meta("agent.claude.path", path.as_bytes()).map_err(err))
}

fn claude_login_slot(state: &AppState) -> Res<MutexGuard<'_, Option<kaboome_agent::claude::Login>>> {
    state.claude_login.lock().map_err(|_| t!("app.internal"))
}

/// Starts Claude Code's own sign-in, which opens the browser. Returns the address,
/// for when it did not. A sign-in still waiting is cancelled.
#[tauri::command(async)]
fn claude_login(state: State<AppState>) -> Res<String> {
    let path = with_vault_wait(&state, |v| Ok(claude_path(v)))?;
    let cli = kaboome_agent::claude::find(path.as_deref()).ok_or_else(|| t!("agent.claudeMissing"))?;
    *claude_login_slot(&state)? = None;
    // Up to 30 s: not with the slot locked, so that cancelling never waits.
    let login = kaboome_agent::claude::Login::start(&cli)?;
    let url = login.url.clone();
    *claude_login_slot(&state)? = Some(login);
    Ok(url)
}

/// The code the sign-in page showed. It goes to Claude Code and is not kept.
#[tauri::command(async)]
fn claude_login_code(state: State<AppState>, code: String) -> Res<()> {
    claude_login_slot(&state)?.as_mut().ok_or_else(|| t!("agent.claudeLogin"))?.submit(&code)
}

/// Whether the sign-in is through: `false` while it waits for the browser or the code.
#[tauri::command(async)]
fn claude_login_done(state: State<AppState>) -> Res<bool> {
    let mut slot = claude_login_slot(&state)?;
    let Some(login) = slot.as_mut() else { return Err(t!("agent.claudeLogin")) };
    match login.finished() {
        None => Ok(false),
        Some(result) => {
            *slot = None;
            result.map(|()| true)
        }
    }
}

#[tauri::command(async)]
fn claude_login_cancel(state: State<AppState>) -> Res<()> {
    *claude_login_slot(&state)? = None;
    Ok(())
}

/// Starts the installed Ollama (the app on Windows and macOS, else `ollama
/// serve`) and waits until it answers. Desktop only.
#[cfg(desktop)]
#[tauri::command]
async fn agent_start_ollama() -> Res<kaboome_agent::OllamaState> {
    tauri::async_runtime::spawn_blocking(|| {
        kaboome_agent::launch::start(&kaboome_agent::Ollama::local(), std::time::Duration::from_secs(20))
    })
    .await
    .map_err(err)
}

#[cfg(not(desktop))]
#[tauri::command]
fn agent_start_ollama() -> Res<kaboome_agent::OllamaState> {
    Err(t!("app.desktopOnly"))
}

#[derive(Serialize)]
struct ChatTurn {
    #[serde(flatten)]
    turn: kaboome_agent::Turn,
    /// The chat it is saved in (`data/chats/<id>.json`).
    chat_id: String,
}

/// One assistant turn, saved with the chat. Tool steps are reported live as
/// `agent-step` events.
#[tauri::command]
async fn agent_chat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    history: Vec<kaboome_agent::Message>,
    text: String,
    chat_id: Option<String>,
) -> Res<ChatTurn> {
    let backend = with_vault_wait(&state, |v| chosen_backend(&app, v))?;
    let shared = Arc::clone(&state.vault);
    let turn = tauri::async_runtime::spawn_blocking(move || {
        kaboome_agent::run_turn(&*backend, &shared, &history, &text, &|step| {
            let _ = app.emit("agent-step", step);
        })
        .map(|turn| (turn, history))
    })
    .await
    .map_err(err)??;
    let (turn, mut all) = turn;
    all.extend(turn.messages.iter().cloned());
    let chat_id = with_vault_wait(&state, |v| {
        kaboome_agent::chats::save(v, chat_id.as_deref(), &all, &turn.proposals, Timestamp::now())
    })?;
    Ok(ChatTurn { turn, chat_id })
}

/// Earlier chats, newest first; with a query those containing all its words.
#[tauri::command(async)]
fn chats(state: State<AppState>, query: String) -> Res<Vec<kaboome_agent::chats::Summary>> {
    with_vault_wait(&state, |v| Ok(kaboome_agent::chats::search(v, &query, 200)))
}

#[tauri::command(async)]
fn open_chat(state: State<AppState>, id: String) -> Res<kaboome_agent::chats::Chat> {
    with_vault_wait(&state, |v| kaboome_agent::chats::load(v, &id))
}

#[tauri::command(async)]
fn delete_chat(state: State<AppState>, id: String) -> Res<()> {
    with_vault_wait(&state, |v| kaboome_agent::chats::delete(v, &id))
}

/// `kaboome://open/<ref>` → `<ref>`, strictly: anything else is ignored.
fn parse_link(url: &tauri::Url) -> Option<String> {
    if url.scheme() != "kaboome" || url.host_str() != Some("open") {
        return None;
    }
    let r = url.path().trim_start_matches('/');
    (r.len() == 32 && r.chars().all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c))).then(|| r.to_owned())
}

/// Something another app hands to Kaboome: text to become a new task, or an
/// event to add to the calendar ("save in calendar").
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Shared {
    /// "task", "event" or "mail".
    kind: &'static str,
    title: String,
    notes: String,
    location: String,
    /// Start and end of an event, in milliseconds since the epoch.
    start: Option<i64>,
    end: Option<i64>,
    all_day: bool,
}

fn query(url: &tauri::Url) -> HashMap<String, String> {
    url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

/// MainActivity turns Android's intents into these links:
/// `kaboome://share?title=…&text=…` (share sheet) and
/// `kaboome://event?title=…&text=…&location=…&begin=…&end=…&allday=…` (calendar insert).
fn parse_share(url: &tauri::Url) -> Option<Shared> {
    if url.scheme() != "kaboome" {
        return None;
    }
    let q = query(url);
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    match url.host_str() {
        Some("mail") => Some(Shared {
            kind: "mail",
            title: get("archive").chars().take(33).collect(),
            ..Default::default()
        }),
        Some("share") => shared_task(get("title"), get("text")),
        Some("event") => {
            let start = get("begin").parse::<i64>().ok().filter(|&ms| ms > 0);
            let end = get("end").parse::<i64>().ok().filter(|&e| start.is_some_and(|s| e > s));
            let title = get("title").trim();
            if title.is_empty() && start.is_none() {
                return None;
            }
            Some(Shared {
                kind: "event",
                title: title.to_owned(),
                notes: get("text").trim().to_owned(),
                location: get("location").trim().to_owned(),
                start,
                end,
                all_day: get("allday") == "true",
            })
        }
        _ => None,
    }
}

/// The subject (or else the first line of the text) is the title; the text goes
/// into the notes unless it says no more than the title.
fn shared_task(subject: &str, text: &str) -> Option<Shared> {
    const MAX_TITLE: usize = 120;
    let (subject, text) = (subject.trim(), text.trim());
    let first = text.lines().next().unwrap_or("").trim();
    let source = if subject.is_empty() { first } else { subject };
    if source.is_empty() {
        return None;
    }
    let title: String = match source.char_indices().nth(MAX_TITLE) {
        Some((i, _)) => format!("{}…", source[..i].trim_end()),
        None => source.to_owned(),
    };
    let notes = if text == title { String::new() } else { text.to_owned() };
    Some(Shared { kind: "task", title, notes, ..Default::default() })
}

fn handle_links(app: &tauri::AppHandle, urls: Vec<tauri::Url>) {
    for s in urls.iter().filter_map(parse_share) {
        if let Ok(mut p) = app.state::<AppState>().pending_share.lock() {
            *p = Some(s.clone());
        }
        let _ = app.emit("share", s);
    }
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
fn take_pending_share(state: State<AppState>) -> Res<Option<Shared>> {
    Ok(state.pending_share.lock().map_err(err)?.take())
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
                Item::Block(b) => ("block", b.start, b.task_uid.clone()),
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
                Item::Task(_) | Item::State(_) => ("task", now, None),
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
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(meetings()).plugin(updates::plugin()).plugin(assistant());
    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(scanner())
        .manage(AppState {
            vault: Arc::new(Mutex::new(None)),
            pending_ref: Mutex::new(None),
            pending_share: Mutex::new(None),
            claude_login: Mutex::new(None),
            undo: Mutex::default(),
        })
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
            autosync::start(handle.clone(), Arc::clone(&app.state::<AppState>().vault));
            updates::start(&handle);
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
            undo,
            undo_end,
            unconfirmed_details,
            answer_unconfirmed,
            delete_task,
            mcp::mcp_info,
            mcp::mcp_allow,
            mailbox::mail_enable,
            mailbox::mail_archive_preview,
            mailbox::mail_archive_confirm,
            mailbox::mail_action,
            mailbox::mail_later,
            mailbox::mail_reminders,
            mailbox::mail_smtp,
            mailbox::mail_smtp_ready,
            mailbox::mail_send,
            mailbox::mail_list,
            mailbox::mail_read,
            mailbox::mail_propose,
            recent_mail,
            mail_status,
            mail_remove,
            mail_authorize,
            imap_connect,
            import_invitation,
            schedule_invitation,
            review,
            approve,
            reject,
            autosync::sync,
            context_calendars,
            context_choices,
            add_context_calendar,
            remove_context_calendar,
            autosync::sync_if_due,
            agent_models,
            agent_start_ollama,
            agent_backend,
            agent_choose,
            device_model,
            device_model_download,
            device_model_remove,
            device_model_stop,
            claude_set_path,
            claude_login,
            claude_login_code,
            claude_login_done,
            claude_login_cancel,
            agent_chat,
            open_in_editor,
            has_editor,
            get_event,
            save_event,
            delete_event,
            take_pending_ref,
            take_pending_share,
            resolve_ref,
            setup_create,
            setup_join,
            recovery_code,
            device_qr,
            login,
            enable_contacts,
            disable_contacts,
            people,
            answer_event,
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
            commit_task,
            add_focus,
            remove_focus,
            split_task,
            log_work,
            states,
            save_state,
            meetings::meetings,
            meetings::save_meeting,
            meetings::end_meeting,
            meetings::answer_meeting,
            meetings::enable_free_busy,
            meetings::disable_free_busy,
            delete_state,
            focus_hours,
            set_focus_hours,
            planner_settings,
            set_planner_settings,
            make_group,
            group_invite,
            group_join,
            rotate_group_key,
            rotate_own_key,
            search_events,
            chats,
            open_chat,
            delete_chat,
            rekey,
            habits::alarms,
            habits::ack_reminder,
            habits::extend_overrun,
            habits::mute_overrun,
            habits::dismiss_free_window,
            habits::device_alerts,
            habits::set_device_alerts,
            set_event_done,
            set_locale,
            open_url,
            updates::app_version,
            updates::update_status,
            updates::update_enable,
            updates::update_check,
            updates::update_dismiss,
            updates::update_show,
            updates::update_install,
            updates::update_allowed,
            updates::update_settings,
            updates::update_cancel,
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
