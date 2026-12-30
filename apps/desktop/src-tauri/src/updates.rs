//! Updates from GitHub releases: when to ask, what to offer, and on Android the
//! download and installation (`UpdatePlugin.kt`). Elsewhere Kaboome only says that
//! there is a newer version and opens its page. What a release is and how it
//! is fetched and checked is in `kaboome_google::releases`.
//!
//! The state is per device and lies next to the Kaboome folder, not in it.

use std::path::PathBuf;
use std::sync::Mutex;

use jiff::Timestamp;
use kaboome_core::t;
use kaboome_google::releases::{self, Latest, Release};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::{Res, err};

/// What a newer version leads to: "install" (the app does it), "page" (the release's
/// page in the browser) or "notes" (its notes first, then the page).
const WAY: &str = if cfg!(target_os = "android") {
    "install"
} else if cfg!(target_os = "ios") {
    "page"
} else {
    "notes"
};

/// The file of a release for this platform, or how its files begin (`*`): a release
/// without one is none for this device.
const ASSET: &str = if cfg!(target_os = "android") {
    "Kaboome-android.apk"
} else if cfg!(target_os = "ios") {
    "Kaboome-ios*"
} else if cfg!(target_os = "macos") {
    "Kaboome-macos*"
} else if cfg!(target_os = "windows") {
    if cfg!(target_arch = "aarch64") { "Kaboome-windows-arm64*" } else { "Kaboome-windows-x64*" }
} else if cfg!(target_arch = "aarch64") {
    "Kaboome-linux-arm64*"
} else {
    "Kaboome-linux-x64*"
};

const HOUR: i64 = 60 * 60;
/// Between two checks, and how long "Later" keeps quiet.
const DAY: i64 = 24 * HOUR;
/// How long an installation waits for the permission to install apps.
const PERMISSION_WAIT: i64 = HOUR / 2;

/// `update.json`: what this device knows about updates.
#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(default)]
struct Saved {
    /// The user turned the automatic check off.
    off: bool,
    /// The last successful check, and when the next one is due (Unix seconds).
    checked: Option<i64>,
    next: i64,
    /// GitHub's rate limit: no request before this time, not even by hand.
    limited: i64,
    etag: Option<String>,
    release: Option<Release>,
    /// "Skip this version".
    skipped: Option<String>,
    /// "Later": quiet until then.
    later: i64,
    /// The file in the cache: version and SHA-256.
    downloaded: Option<(String, String)>,
    /// An installation waits for the permission since then. Kept in the file,
    /// because Android may restart the app when the user grants it.
    waiting: Option<i64>,
}

/// Whether `now` lies within `span` seconds before `until`. A time further
/// ahead comes from a clock that was wrong, and does not count.
fn before(now: i64, until: i64, span: i64) -> bool {
    now < until && until - now <= span
}

impl Saved {
    fn due(&self, now: i64) -> bool {
        !self.off && !before(now, self.next, DAY) && !before(now, self.limited, DAY)
    }

    /// The release newer than the running version, if any.
    fn newer(&self, current: &str) -> Option<&Release> {
        self.release.as_ref().filter(|r| releases::is_newer(&r.version, current))
    }

    /// The release for the quiet hint beside the version: also after "Later".
    fn hint(&self, current: &str) -> Option<&Release> {
        self.newer(current).filter(|r| self.skipped.as_deref() != Some(r.version.as_str()))
    }

    /// The release for the banner now.
    fn offer(&self, current: &str, now: i64) -> Option<&Release> {
        self.hint(current).filter(|_| !before(now, self.later, DAY))
    }

    /// Whether an installation still waits for the permission.
    fn waits(&self, now: i64) -> bool {
        self.waiting.is_some_and(|since| (0..PERMISSION_WAIT).contains(&(now - since)))
    }

    /// Takes over what GitHub answered.
    fn answered(&mut self, answer: &Result<Latest, String>, now: i64) {
        match answer {
            Ok(Latest::Unchanged) => {}
            Ok(Latest::Now { release, etag }) => {
                self.release = release.clone();
                self.etag = etag.clone();
            }
            Ok(Latest::Limited { until }) => {
                self.limited = *until;
                return;
            }
            Err(_) => {
                self.next = now + HOUR;
                return;
            }
        }
        self.checked = Some(now);
        self.next = now + DAY;
    }
}

/// One change of the file at a time.
static FILE: Mutex<()> = Mutex::new(());
/// One check at a time.
static CHECK: Mutex<()> = Mutex::new(());
/// One download at a time.
static DOWNLOAD: Mutex<()> = Mutex::new(());

fn file(app: &tauri::AppHandle) -> Res<PathBuf> {
    Ok(app.path().app_data_dir().map_err(err)?.join("update.json"))
}

fn read(app: &tauri::AppHandle) -> Saved {
    file(app).ok().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Changes the state and stores it. Returns the new one.
fn change(app: &tauri::AppHandle, f: impl FnOnce(&mut Saved)) -> Res<Saved> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut saved = read(app);
    f(&mut saved);
    let path = file(app)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::create_dir_all(path.parent().expect("has a directory")).map_err(err)?;
    std::fs::write(&tmp, serde_json::to_vec(&saved).map_err(err)?).map_err(err)?;
    std::fs::rename(&tmp, &path).map_err(err)?;
    Ok(saved)
}

fn current(app: &tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

#[derive(Serialize, Clone)]
pub struct UpdateStatus {
    /// See `WAY`.
    way: &'static str,
    /// Whether it looks for updates by itself.
    enabled: bool,
    current: String,
    /// The last successful check (RFC 3339).
    checked: Option<String>,
    /// The newer version for the hint beside the version, unless skipped.
    newer: Option<Release>,
    /// The same for the banner, which "Later" hides for a day.
    offer: Option<Release>,
    /// An installation waits for the permission to install apps.
    waiting: bool,
}

fn status(app: &tauri::AppHandle, saved: &Saved) -> UpdateStatus {
    let current = current(app);
    let now = now();
    UpdateStatus {
        way: WAY,
        enabled: !saved.off,
        checked: saved.checked.and_then(|s| Timestamp::from_second(s).ok()).map(|t| t.to_string()),
        newer: saved.hint(&current).cloned(),
        offer: saved.offer(&current, now).cloned(),
        waiting: saved.waits(now) && saved.newer(&current).is_some(),
        current,
    }
}

/// Asks GitHub and stores the answer. `by_hand`: "Check now", whether due or not.
fn check(app: &tauri::AppHandle, by_hand: bool) -> Res<()> {
    let _one = CHECK.lock().unwrap_or_else(|e| e.into_inner());
    // Read only now: another check may just have finished.
    let saved = read(app);
    if !by_hand && !saved.due(now()) {
        return Ok(());
    }
    if before(now(), saved.limited, DAY) {
        return Err(t!("update.limited"));
    }
    let answer = releases::latest(ASSET, &current(app), saved.etag.as_deref(), now());
    change(app, |s| s.answered(&answer, now()))?;
    match answer {
        Ok(Latest::Limited { .. }) => Err(t!("update.limited")),
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Checks aside if one is due and tells the window (`update`). Cheap if not:
/// called at the start and after each background sync.
pub fn check_if_due(app: &tauri::AppHandle) {
    if !read(app).due(now()) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // Without a connection there is nothing to report; it is tried again later.
        if check(&app, false).is_ok() {
            let _ = app.emit("update", status(&app, &read(&app)));
        }
    });
}

/// At the start of the app: removes the file of an update that is installed by
/// now, and looks for a new one.
pub fn start(app: &tauri::AppHandle) {
    let saved = read(app);
    if saved.downloaded.as_ref().is_some_and(|(v, _)| !releases::is_newer(v, &current(app))) {
        if let Ok(f) = cached(app) {
            let _ = std::fs::remove_file(f);
        }
        let _ = change(app, |s| s.downloaded = None);
    }
    check_if_due(app);
}

/// The installed app: its version, and for a nightly the short commit it was built from (else empty).
#[derive(Serialize, Clone, Debug)]
pub struct AppVersion {
    version: String,
    commit: &'static str,
}

#[tauri::command]
pub fn app_version(app: tauri::AppHandle) -> AppVersion {
    AppVersion { version: current(&app), commit: env!("KABOOME_COMMIT") }
}

#[tauri::command(async)]
pub fn update_status(app: tauri::AppHandle) -> UpdateStatus {
    status(&app, &read(&app))
}

/// The automatic check on or off. Turned on, it checks if one is due.
#[tauri::command(async)]
pub fn update_enable(app: tauri::AppHandle, on: bool) -> Res<UpdateStatus> {
    let saved = change(&app, |s| s.off = !on)?;
    check_if_due(&app);
    Ok(status(&app, &saved))
}

/// "Check now": also shows a version that was skipped or put off.
#[tauri::command(async)]
pub fn update_check(app: tauri::AppHandle) -> Res<UpdateStatus> {
    check(&app, true)?;
    let saved = change(&app, |s| {
        s.skipped = None;
        s.later = 0;
    })?;
    Ok(status(&app, &saved))
}

/// "Later" or "Skip this version".
#[tauri::command(async)]
pub fn update_dismiss(app: tauri::AppHandle, version: String, skip: bool) -> Res<UpdateStatus> {
    let saved = change(&app, |s| {
        s.waiting = None;
        if skip { s.skipped = Some(version) } else { s.later = now() + DAY }
    })?;
    Ok(status(&app, &saved))
}

/// The hint was tapped on Android: the banner is back, also after "Later".
#[tauri::command(async)]
pub fn update_show(app: tauri::AppHandle) -> Res<UpdateStatus> {
    let saved = change(&app, |s| s.later = 0)?;
    Ok(status(&app, &saved))
}

/// The downloaded update, in the app's private cache.
fn cached(app: &tauri::AppHandle) -> Res<PathBuf> {
    Ok(app.path().app_cache_dir().map_err(err)?.join("update.apk"))
}

/// The checked file of the offered `version`, downloaded unless it is there already.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn fetch(app: &tauri::AppHandle, version: &str) -> Res<PathBuf> {
    let _one = DOWNLOAD.try_lock().map_err(|_| t!("update.running"))?;
    let saved = read(app);
    let release =
        saved.newer(&current(app)).filter(|r| r.version == version).cloned().ok_or_else(|| t!("update.gone"))?;
    let path = cached(app)?;
    if saved.downloaded.is_some_and(|(v, sum)| v == version && releases::matches(&path, &sum)) {
        let _ = app.emit("update-progress", 100);
        return Ok(path);
    }
    std::fs::create_dir_all(path.parent().expect("has a directory")).map_err(err)?;
    let mut percent = 0;
    let sum = releases::download(&release, ASSET, &current(app), &path, |done| {
        let p = done * 100 / release.size.max(1);
        if p != percent {
            percent = p;
            let _ = app.emit("update-progress", p);
        }
    })?;
    change(app, |s| s.downloaded = Some((version.to_owned(), sum)))?;
    Ok(path)
}

/// What became of "Download and install".
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum Installed {
    /// Android does not let Kaboome install apps yet: explain how to allow it.
    Permission,
    /// The user said no to Android's question, or so Android says.
    Cancelled,
    /// A protection of the phone blocked it, or Android gave no answer: explain where to look.
    Blocked,
    /// Done (usually Android has ended the app before this arrives).
    Done,
}

/// Downloads and checks the offered version, then lets Android install it.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn update_install(app: tauri::AppHandle, version: String) -> Res<Installed> {
    let handle = app.clone();
    let wanted = version.clone();
    let path = tauri::async_runtime::spawn_blocking(move || fetch(&handle, &wanted)).await.map_err(err)??;
    if !android::allowed(&app).await? {
        return Ok(Installed::Permission);
    }
    change(&app, |s| s.waiting = None)?;
    android::install(&app, &path, &version).await
}

#[cfg(not(target_os = "android"))]
#[tauri::command]
pub async fn update_install(version: String) -> Res<Installed> {
    let _ = version;
    Err(t!("update.gone"))
}

/// Whether Android lets Kaboome install apps now ("Install unknown apps").
#[tauri::command]
pub async fn update_allowed(app: tauri::AppHandle) -> Res<bool> {
    #[cfg(target_os = "android")]
    return android::allowed(&app).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(false)
    }
}

/// Opens "Install unknown apps" for Kaboome in Android's settings.
#[tauri::command]
pub async fn update_settings(app: tauri::AppHandle) -> Res<()> {
    #[cfg(target_os = "android")]
    {
        // From here on the installation goes on by itself once it is allowed.
        change(&app, |s| s.waiting = Some(now()))?;
        return android::settings(&app).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err(t!("update.gone"))
    }
}

/// The user closed the dialog about the permission: do not go on by itself.
#[tauri::command(async)]
pub fn update_cancel(app: tauri::AppHandle) -> Res<()> {
    change(&app, |s| s.waiting = None).map(|_| ())
}

#[cfg(target_os = "android")]
pub use android::plugin;

#[cfg(target_os = "android")]
mod android {
    use std::path::Path;

    use tauri::plugin::mobile::PluginInvokeError;
    use tauri::plugin::{Builder, PluginHandle, TauriPlugin};

    use super::*;

    struct UpdatePlugin(PluginHandle<tauri::Wry>);

    pub fn plugin() -> TauriPlugin<tauri::Wry> {
        Builder::new("updates")
            .setup(|app, api| {
                let handle = api.register_android_plugin("dev.kaboome.desktop", "UpdatePlugin")?;
                app.manage(UpdatePlugin(handle));
                Ok(())
            })
            .build()
    }

    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        yes: bool,
    }

    pub async fn allowed(app: &tauri::AppHandle) -> Res<bool> {
        let plugin = app.state::<UpdatePlugin>();
        plugin.0.run_mobile_plugin_async::<Answer>("allowed", ()).await.map(|a| a.yes).map_err(err)
    }

    pub async fn settings(app: &tauri::AppHandle) -> Res<()> {
        let plugin = app.state::<UpdatePlugin>();
        plugin.0.run_mobile_plugin_async::<Answer>("settings", ()).await.map(|_| ()).map_err(err)
    }

    /// Checks the signing certificate and installs. Answers once the user decided.
    pub async fn install(app: &tauri::AppHandle, apk: &Path, version: &str) -> Res<Installed> {
        #[derive(Serialize)]
        struct Args<'a> {
            path: &'a Path,
            version: &'a str,
        }
        let plugin = app.state::<UpdatePlugin>();
        let e = match plugin.0.run_mobile_plugin_async::<Answer>("install", Args { path: apk, version }).await {
            Ok(_) => return Ok(Installed::Done),
            Err(e) => e,
        };
        let code = match &e {
            PluginInvokeError::InvokeRejected(r) => r.code.clone().unwrap_or_default(),
            _ => String::new(),
        };
        // The codes of UpdateLogic.kt.
        let message = match code.as_str() {
            "cancelled" => return Ok(Installed::Cancelled),
            "blocked" => {
                // The reason Android names, for a bug report.
                crate::log_error(app, "update", &e.to_string());
                return Ok(Installed::Blocked);
            }
            "signature" => t!("update.signature"),
            "package" => t!("update.wrongApp"),
            "storage" => t!("update.storage"),
            _ => t!("update.install", error = e),
        };
        if code == "signature" || code == "package" {
            // Not to be used again.
            let _ = std::fs::remove_file(apk);
        }
        Err(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn release(version: &str) -> Release {
        Release { version: version.into(), notes: String::new(), size: 1 }
    }

    fn known(version: &str) -> Saved {
        Saved { release: Some(release(version)), ..Default::default() }
    }

    fn offered(s: &Saved, now: i64) -> Option<&str> {
        s.offer("0.1.0", now).map(|r| r.version.as_str())
    }

    #[test]
    fn a_check_is_due_once_a_day() {
        let mut s = Saved::default();
        assert!(s.due(NOW), "the first one right away");
        s.answered(&Ok(Latest::Unchanged), NOW);
        assert!(!s.due(NOW + DAY - 1));
        assert!(s.due(NOW + DAY));
        assert!(s.due(NOW - 10 * DAY), "the clock was wrong before");
        s.off = true;
        assert!(!s.due(NOW + DAY), "turned off");
    }

    #[test]
    fn after_a_failure_it_waits_an_hour() {
        let mut s = known("0.2.0");
        s.answered(&Err("offline".into()), NOW);
        assert!(!s.due(NOW + HOUR - 1));
        assert!(s.due(NOW + HOUR));
        assert_eq!(s.checked, None);
        assert_eq!(offered(&s, NOW), Some("0.2.0"), "what is known stays");
    }

    #[test]
    fn the_rate_limit_is_respected() {
        let mut s = Saved::default();
        s.answered(&Ok(Latest::Limited { until: NOW + 600 }), NOW);
        assert!(!s.due(NOW + 599));
        assert!(s.due(NOW + 600));
    }

    #[test]
    fn unchanged_keeps_the_release_and_a_new_answer_replaces_it() {
        let mut s = Saved { etag: Some("a".into()), ..known("0.2.0") };
        s.answered(&Ok(Latest::Unchanged), NOW);
        assert_eq!((offered(&s, NOW), s.etag.as_deref()), (Some("0.2.0"), Some("a")));
        s.answered(&Ok(Latest::Now { release: Some(release("0.3.0")), etag: Some("b".into()) }), NOW);
        assert_eq!((offered(&s, NOW), s.etag.as_deref()), (Some("0.3.0"), Some("b")));
        s.answered(&Ok(Latest::Now { release: None, etag: None }), NOW);
        assert_eq!(offered(&s, NOW), None, "the release was withdrawn");
    }

    #[test]
    fn only_newer_versions_are_offered() {
        assert_eq!(offered(&known("0.1.0"), NOW), None);
        assert_eq!(offered(&known("0.0.9"), NOW), None);
        assert_eq!(offered(&known("0.10.0"), NOW), Some("0.10.0"));
        // A release candidate is told about the release, but not the other way round.
        assert!(known("0.2.0").offer("0.2.0-rc.1", NOW).is_some());
        assert!(known("0.2.0-rc.1").offer("0.2.0", NOW).is_none());
    }

    #[test]
    fn skipping_hides_that_version_only() {
        let mut s = Saved { skipped: Some("0.2.0".into()), ..known("0.2.0") };
        assert_eq!(offered(&s, NOW), None);
        s.release = Some(release("0.2.1"));
        assert_eq!(offered(&s, NOW), Some("0.2.1"));
        s.skipped = Some("0.2.1".into());
        assert_eq!(s.hint("0.1.0"), None, "also in the hint beside the version");
    }

    #[test]
    fn later_is_quiet_for_a_day() {
        let s = Saved { later: NOW + DAY, ..known("0.2.0") };
        assert_eq!(offered(&s, NOW), None);
        assert_eq!(offered(&s, NOW + DAY), Some("0.2.0"));
        assert!(s.hint("0.1.0").is_some(), "the hint beside the version stays");
        assert_eq!(s.hint("0.2.0"), None, "until it is installed");
    }

    #[test]
    fn every_platform_looks_for_its_own_files() {
        assert!(ASSET.starts_with("Kaboome-"));
        assert_eq!(ASSET.ends_with('*'), WAY != "install", "what is downloaded has one exact name");
    }

    #[test]
    fn waiting_for_the_permission_ends() {
        let s = Saved { waiting: Some(NOW), ..Default::default() };
        assert!(s.waits(NOW + 60));
        assert!(!s.waits(NOW + PERMISSION_WAIT), "nothing installs by surprise much later");
        assert!(!s.waits(NOW - 60));
        assert!(!Saved::default().waits(NOW));
    }

    #[test]
    fn an_older_or_broken_file_still_reads() {
        let s: Saved = serde_json::from_str(r#"{"off":true,"unknown":1}"#).unwrap();
        assert_eq!(s, Saved { off: true, ..Default::default() });
    }
}
