//! Sync in the background: every device tries at least every 10 minutes,
//! whether the window is open or not (on a phone as long as the app's process
//! lives, see `KaboomeService.kt`). Without a connection an attempt ends quietly
//! after a few seconds and is tried again a minute later, so a phone that wakes
//! up is not held up by a sync that cannot get through.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::Duration;

use jiff::Timestamp;
use kaboome_core::t;
use kaboome_core::vault::Vault;
use serde::Serialize;
use tauri::Emitter;

use crate::{Res, SyncResult, err};

/// At least this often, on every device.
const EVERY: i64 = 10 * 60;
/// After an attempt without a connection.
const RETRY_OFFLINE: i64 = 60;
/// After one that left something out because it could still be undone.
const RETRY_HELD: i64 = kaboome_core::undo::WINDOW.as_secs() + 2;
/// How long the connection check may take.
const PROBE: Duration = Duration::from_secs(4);

/// Seconds since the epoch of the last attempt (manual or automatic).
static LAST_ATTEMPT: AtomicI64 = AtomicI64::new(0);
/// The last attempt found no connection.
static LAST_OFFLINE: AtomicBool = AtomicBool::new(false);
/// Wakes the loop (the app came to the front).
static POKE: OnceLock<Mutex<Sender<()>>> = OnceLock::new();

fn now_secs() -> i64 {
    Timestamp::now().as_second()
}

fn due() -> bool {
    due_at(now_secs(), LAST_ATTEMPT.load(Ordering::Relaxed), LAST_OFFLINE.load(Ordering::Relaxed))
}

/// Whether an attempt is due at `now`, after the last one at `last` (seconds).
fn due_at(now: i64, last: i64, offline: bool) -> bool {
    let wait = if offline { RETRY_OFFLINE } else { EVERY };
    now - last >= wait
}

/// Whether the providers can be reached at all: a TCP connection to Google or
/// Microsoft within a few seconds. Name lookup can hang while the network comes
/// up, so the check runs aside and is given up after `PROBE`.
pub fn online() -> bool {
    let (tx, rx) = channel();
    for host in ["www.googleapis.com:443", "graph.microsoft.com:443"] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            use std::net::{TcpStream, ToSocketAddrs};
            let ok = host
                .to_socket_addrs()
                .ok()
                .and_then(|mut a| a.next())
                .is_some_and(|a| TcpStream::connect_timeout(&a, PROBE).is_ok());
            let _ = tx.send(ok);
        });
    }
    drop(tx);
    let deadline = std::time::Instant::now() + PROBE + Duration::from_secs(1);
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(true) => return true,
            Ok(false) => continue,
            Err(_) => return false,
        }
    }
    false
}

/// Why a sync did not run or did not finish.
pub enum Failed {
    /// Another sync is running, or no folder is open yet: try again soon.
    Busy(String),
    /// No connection: nothing to report.
    Offline,
    /// The changes in the review come first.
    Review(String),
    Error(String),
}

/// One sync at a time; also taken by commands that must not overlap with one
/// (sign-in, keys, groups: see `exclusive`). Order of the locks: this one, the app's
/// folder (`AppState::vault`), the folder's gate (`Vault::exclusive`). Nothing about mail
/// takes this one, and no lock is held while a mail server is asked.
static SYNC: Mutex<()> = Mutex::new(());

/// Waits for a running sync and keeps the next one out until dropped: for
/// commands that change keys, accounts or calendars over the network.
pub fn exclusive() -> MutexGuard<'static, ()> {
    SYNC.lock().unwrap_or_else(|e| e.into_inner())
}

/// One sync, for the Sync button and the loop alike. Checks the connection
/// before anything else, so that without one nothing waits for it.
pub fn run(vault: &Arc<Mutex<Option<Vault>>>) -> Result<SyncResult, Failed> {
    let r = run_with(vault, online, crate::sync_now);
    if r.is_ok()
        && let Some(mail) = MAIL.get()
    {
        let _ = mail.lock().unwrap_or_else(|e| e.into_inner()).send(());
    }
    r
}

/// Asks for a check of the mailboxes, after every sync.
static MAIL: OnceLock<Mutex<Sender<()>>> = OnceLock::new();

/// Checks the mailboxes, one check at a time, whenever asked to. On a thread and a
/// connection to the folder of its own: a mail server that hangs holds up nothing but this.
/// What was asked for during a check is one more check after it.
fn check_mail(
    asked: Receiver<()>,
    vault: &Mutex<Option<Vault>>,
    check: impl Fn(&Vault) -> Vec<String>,
    done: impl Fn(Vec<String>),
) {
    while asked.recv().is_ok() {
        while asked.try_recv().is_ok() {}
        let own = vault.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(Vault::sibling);
        match own {
            Some(Ok(v)) => done(check(&v)),
            Some(Err(e)) => done(vec![err(e)]),
            None => {}
        }
    }
}

/// `run` with the connection check and the sync given, for tests.
///
/// The sync works on its own connection to the folder (`Vault::sibling`), so
/// the app's stays free: events can be opened, moved and edited meanwhile. Local
/// changes of both sides are kept apart by the folder's gate (`Vault::exclusive`).
fn run_with(
    vault: &Arc<Mutex<Option<Vault>>>,
    online: impl Fn() -> bool,
    sync: impl FnOnce(&mut Vault) -> Res<SyncResult>,
) -> Result<SyncResult, Failed> {
    if !online() {
        LAST_ATTEMPT.store(now_secs(), Ordering::Relaxed);
        LAST_OFFLINE.store(true, Ordering::Relaxed);
        return Err(Failed::Offline);
    }
    let _running = match SYNC.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return Err(Failed::Busy(t!("app.syncAlreadyRunning"))),
    };
    // The app's connection only for a moment, to open the sync's own.
    let mut own = {
        let guard = vault.lock().unwrap_or_else(|e| e.into_inner());
        let Some(v) = guard.as_ref() else { return Err(Failed::Busy(t!("app.noFolder"))) };
        v.sibling().map_err(|e| Failed::Error(err(e)))?
    };
    LAST_ATTEMPT.store(now_secs(), Ordering::Relaxed);
    let r = sync(&mut own);
    // Also after an error: what was hidden goes although the review holds up the sync.
    let held = match &r {
        Ok(r) => r.held,
        Err(_) => own.held(Timestamp::now()).is_ok_and(|h| !h.is_empty()),
    };
    drop(own);
    if held {
        LAST_ATTEMPT.store(now_secs() - EVERY + RETRY_HELD, Ordering::Relaxed);
    }
    match r {
        Ok(r) => {
            LAST_OFFLINE.store(false, Ordering::Relaxed);
            Ok(r)
        }
        // The connection went away midway (or was never really there): quiet.
        Err(_) if !online() => {
            LAST_OFFLINE.store(true, Ordering::Relaxed);
            Err(Failed::Offline)
        }
        Err(e) => {
            LAST_OFFLINE.store(false, Ordering::Relaxed);
            Err(if e == t!("device.pendingReview") { Failed::Review(e) } else { Failed::Error(e) })
        }
    }
}

/// What the loop tells the window after an automatic sync.
#[derive(Serialize, Clone)]
struct Synced {
    result: Option<SyncResult>,
    error: Option<String>,
}

/// What the loop reports of an attempt: results and errors, but neither a
/// missing connection nor a busy folder.
fn report(r: Result<SyncResult, Failed>) -> Option<Synced> {
    match r {
        Ok(r) => Some(Synced { result: Some(r), error: None }),
        Err(Failed::Error(e)) => Some(Synced { result: None, error: Some(e) }),
        // A computer shows what waits. On the phone only a broken file holds up the sync.
        Err(Failed::Review(e)) if cfg!(target_os = "android") => Some(Synced { result: None, error: Some(e) }),
        Err(Failed::Review(_)) => None,
        Err(Failed::Offline | Failed::Busy(_)) => None,
    }
}

/// What the Sync button shows of an attempt: no connection is a result, not an error.
fn button_result(r: Result<SyncResult, Failed>) -> Res<SyncResult> {
    match r {
        Ok(r) => Ok(r),
        Err(Failed::Offline) => Ok(SyncResult { offline: true, ..Default::default() }),
        Err(Failed::Review(_)) if !cfg!(target_os = "android") => {
            Ok(SyncResult { review_first: true, ..Default::default() })
        }
        Err(Failed::Busy(e) | Failed::Review(e) | Failed::Error(e)) => Err(e),
    }
}

/// Whether the loop may try: the folder is open, or in use by a command (then
/// `run` waits that moment).
fn folder_open(vault: &Mutex<Option<Vault>>) -> bool {
    vault.try_lock().map(|g| g.is_some()).unwrap_or(true)
}

/// Whether the private calendar is signed in (or the mock is used). A busy
/// folder counts as yes: the sync finds out itself.
fn signed_in(vault: &Mutex<Option<Vault>>) -> bool {
    vault.try_lock().map(|g| g.as_ref().is_some_and(kaboome_google::device::ready)).unwrap_or(true)
}

/// Wants a sync on the loop's next round, whether one is due or not (the
/// widget's refresh button): the loop syncs aside, without holding the folder.
pub fn request() {
    LAST_ATTEMPT.store(0, Ordering::Relaxed);
    sync_if_due();
}

/// The app came to the front: sync now if one is due (a phone that slept).
#[tauri::command]
pub fn sync_if_due() {
    if let Some(p) = POKE.get()
        && let Ok(tx) = p.lock()
    {
        let _ = tx.send(());
    }
}

pub fn start(app: tauri::AppHandle, vault: Arc<Mutex<Option<Vault>>>) {
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    let _ = POKE.set(Mutex::new(tx));
    if cfg!(any(desktop, target_os = "android")) {
        let (tx, asked) = channel();
        let _ = MAIL.set(Mutex::new(tx));
        let (window, folder) = (app.clone(), Arc::clone(&vault));
        std::thread::spawn(move || {
            check_mail(
                asked,
                &folder,
                |v| kaboome_google::mail::poll(v, online),
                |warnings| drop(window.emit("mail-checked", warnings)),
            )
        });
    }
    // The first attempt soon after the start, once the folder is open.
    LAST_ATTEMPT.store(now_secs() - EVERY + 5, Ordering::Relaxed);
    std::thread::spawn(move || {
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Nothing to sync before the folder is open (first start, pairing)
            // and the private calendar is signed in (the app asks for that).
            if !folder_open(&vault) || !signed_in(&vault) || !due() {
                continue;
            }
            let _ = app.emit("sync-running", true);
            let r = run(&vault);
            if !matches!(r, Err(Failed::Offline)) {
                // Online anyway: a phone that stays in the pocket learns of updates here.
                crate::updates::check_if_due(&app);
            }
            let out = report(r);
            let _ = app.emit("sync-running", false);
            if let Some(s) = out {
                let _ = app.emit("synced", s);
            }
        }
    });
}

/// The Sync button: the same as the loop, but it says when there is no connection.
#[tauri::command]
pub async fn sync(state: tauri::State<'_, crate::AppState>) -> Res<SyncResult> {
    let shared = Arc::clone(&state.vault);
    tauri::async_runtime::spawn_blocking(move || button_result(run(&shared))).await.map_err(err)?
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::tests::temp_vault;

    /// `run_with` writes the shared attempt state: one test at a time.
    static SHARED: Mutex<()> = Mutex::new(());

    fn shared() -> std::sync::MutexGuard<'static, ()> {
        SHARED.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_last(attempt: i64, offline: bool) {
        LAST_ATTEMPT.store(attempt, Ordering::Relaxed);
        LAST_OFFLINE.store(offline, Ordering::Relaxed);
    }

    fn some_result() -> SyncResult {
        SyncResult { received: 3, pushed: 1, ..Default::default() }
    }

    #[test]
    fn sync_is_due_every_ten_minutes() {
        assert!(!due_at(1_000, 1_000, false));
        assert!(!due_at(1_000 + EVERY - 1, 1_000, false));
        assert!(due_at(1_000 + EVERY, 1_000, false));
        assert!(due_at(1_000 + 10 * EVERY, 1_000, false));
    }

    #[test]
    fn without_a_connection_it_is_tried_again_after_a_minute() {
        assert!(!due_at(1_000 + RETRY_OFFLINE - 1, 1_000, true));
        assert!(due_at(1_000 + RETRY_OFFLINE, 1_000, true));
    }

    #[test]
    fn first_attempt_follows_five_seconds_after_the_start() {
        // What `start` stores as the last attempt.
        let start = 1_000_000;
        let last = start - EVERY + 5;
        assert!(!due_at(start, last, false));
        assert!(due_at(start + 5, last, false));
    }

    #[test]
    fn offline_attempt_does_not_touch_the_folder_or_sync() {
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-offline");
        let vault = Arc::new(Mutex::new(Some(v)));
        let held = vault.lock().unwrap();
        let before = now_secs();
        let r = run_with(&vault, || false, |_| panic!("no sync without a connection"));
        drop(held);
        assert!(matches!(r, Err(Failed::Offline)));
        assert!(LAST_OFFLINE.load(Ordering::Relaxed));
        assert!(LAST_ATTEMPT.load(Ordering::Relaxed) >= before, "counts as an attempt");
        assert!(!due(), "the next one waits a minute");
    }

    #[test]
    fn what_could_still_be_undone_is_sent_soon_after() {
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-held");
        let vault = Arc::new(Mutex::new(Some(v)));
        let r = run_with(&vault, || true, |_| Ok(SyncResult { held: true, ..some_result() }));
        assert!(r.is_ok_and(|r| r.held));
        let last = LAST_ATTEMPT.load(Ordering::Relaxed);
        assert!(!due_at(now_secs(), last, false), "not while it is held");
        assert!(due_at(now_secs() + RETRY_HELD, last, false));

        // The same when the review holds up the sync: what was hidden goes all the same.
        for held in [false, true] {
            if held {
                let mut guard = vault.lock().unwrap();
                let v = guard.as_mut().unwrap();
                let before = v.undo_begin(Timestamp::now()).unwrap();
                let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:x\r\nSUMMARY:Tax return\r\nX-KABOOME-DURATION:PT1H\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
                let item = kaboome_core::model::Item::from_ics(ics, "tasks/x.ics", v.tz()).unwrap();
                v.save_user_item(&item, true).unwrap();
                v.undo_note(before, Timestamp::now()).unwrap().unwrap();
            }
            assert!(run_with(&vault, || true, |_| Err("review".into())).is_err());
            let last = LAST_ATTEMPT.load(Ordering::Relaxed);
            assert_eq!(due_at(now_secs() + RETRY_HELD, last, false), held);
        }
    }

    #[test]
    fn second_sync_is_reported_as_busy_and_does_not_count_as_an_attempt() {
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-busy");
        let vault = Arc::new(Mutex::new(Some(v)));
        let running = exclusive();
        let r = run_with(&vault, || true, |_| panic!("a sync is running"));
        drop(running);
        assert!(matches!(r, Err(Failed::Busy(e)) if e == t!("app.syncAlreadyRunning")));
        assert_eq!(LAST_ATTEMPT.load(Ordering::Relaxed), 0);
        assert!(due(), "tried again on the next round");
    }

    #[test]
    fn the_app_keeps_its_folder_while_a_sync_runs() {
        use kaboome_core::model::Item;
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-free");
        let vault = Arc::new(Mutex::new(Some(v)));
        let r = run_with(
            &vault,
            || true,
            |own| {
                // Meanwhile the app reads and writes on its own connection.
                let mut guard = vault.try_lock().expect("the folder is free during a sync");
                let app = guard.as_mut().unwrap();
                let e = crate::tests::event(
                    "during-sync",
                    "Made during sync",
                    "2026-12-18T10:00:00Z",
                    "2026-12-18T11:00:00Z",
                );
                app.save_user_item(&Item::Event(e), false).unwrap();
                drop(guard);
                // … and the sync sees it.
                assert!(own.snapshot().unwrap().contains_key("during-sync"));
                Ok(some_result())
            },
        );
        assert!(r.is_ok());
    }

    #[test]
    fn a_hanging_mail_server_holds_up_no_sync() {
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-mail");
        let vault = Arc::new(Mutex::new(Some(v)));
        let (ask, asked) = channel();
        let (started, hangs) = channel();
        let (answer, server) = channel::<()>();
        let (out, warnings) = channel();
        let folder = Arc::clone(&vault);
        let mail = std::thread::spawn(move || {
            let check = |_: &Vault| {
                started.send(()).unwrap();
                server.recv().unwrap();
                vec!["IMAP".to_string()]
            };
            check_mail(asked, &folder, check, |w| out.send(w).unwrap())
        });
        let soon = Duration::from_secs(10);
        ask.send(()).unwrap();
        hangs.recv_timeout(soon).unwrap();
        // The Sync button and the next automatic syncs, each asking for mail again.
        for _ in 0..3 {
            let r = button_result(run_with(&vault, || true, |_| Ok(some_result())));
            assert!(r.is_ok_and(|r| r.received == 3 && r.skipped.is_empty()));
            ask.send(()).unwrap();
        }
        // Sign-in, keys, and the app itself.
        drop(SYNC.try_lock().expect("the sync lock is free"));
        drop(vault.try_lock().expect("the folder is free").as_ref().unwrap().exclusive());
        assert!(hangs.try_recv().is_err(), "one check at a time");
        assert!(warnings.try_recv().is_err());
        // Once it answers: one more check for the three.
        answer.send(()).unwrap();
        assert_eq!(warnings.recv_timeout(soon).unwrap(), ["IMAP"]);
        hangs.recv_timeout(soon).unwrap();
        answer.send(()).unwrap();
        warnings.recv_timeout(soon).unwrap();
        drop(ask);
        mail.join().unwrap();
        assert!(hangs.try_recv().is_err());
    }

    #[test]
    fn nothing_is_synced_before_a_folder_is_open() {
        let _g = shared();
        set_last(0, false);
        let vault = Arc::new(Mutex::new(None));
        let r = run_with(&vault, || true, |_| panic!("no folder"));
        assert!(matches!(r, Err(Failed::Busy(e)) if e == t!("app.noFolder")));
    }

    #[test]
    fn successful_sync_clears_the_offline_mark() {
        let _g = shared();
        set_last(0, true);
        let (_dir, v) = temp_vault("autosync-ok");
        let vault = Arc::new(Mutex::new(Some(v)));
        let before = now_secs();
        let r = run_with(&vault, || true, |_| Ok(some_result()));
        assert!(matches!(&r, Ok(r) if r.received == 3 && r.pushed == 1 && !r.offline));
        assert!(!LAST_OFFLINE.load(Ordering::Relaxed));
        assert!(LAST_ATTEMPT.load(Ordering::Relaxed) >= before);
        assert!(!due());
    }

    #[test]
    fn sync_error_with_the_connection_up_is_reported() {
        let _g = shared();
        set_last(0, true);
        let (_dir, v) = temp_vault("autosync-error");
        let vault = Arc::new(Mutex::new(Some(v)));
        let r = run_with(&vault, || true, |_| Err("token expired".into()));
        assert!(matches!(r, Err(Failed::Error(e)) if e == "token expired"));
        assert!(!LAST_OFFLINE.load(Ordering::Relaxed), "ten minutes until the next attempt");
        // That the review comes first is no error: the app shows what waits.
        let r = run_with(&vault, || true, |_| Err(t!("device.pendingReview")));
        assert!(matches!(&r, Err(Failed::Review(_))));
        assert!(button_result(r).is_ok_and(|r| r.review_first));
        assert!(report(Err(Failed::Review("first".into()))).is_none());
    }

    #[test]
    fn sync_error_after_the_connection_dropped_is_quiet() {
        let _g = shared();
        set_last(0, false);
        let (_dir, v) = temp_vault("autosync-dropped");
        let vault = Arc::new(Mutex::new(Some(v)));
        let checks = Cell::new(0);
        let r = run_with(
            &vault,
            || {
                checks.set(checks.get() + 1);
                // The second check runs after the sync: the folder is free by then.
                if checks.get() == 2 {
                    assert!(vault.try_lock().is_ok(), "the folder is released before the second check");
                }
                checks.get() == 1
            },
            |_| Err("connection reset".into()),
        );
        assert!(matches!(r, Err(Failed::Offline)));
        assert_eq!(checks.get(), 2);
        assert!(LAST_OFFLINE.load(Ordering::Relaxed));
    }

    #[test]
    fn loop_reports_results_and_errors_but_not_offline_or_busy() {
        let ok = report(Ok(some_result())).unwrap();
        assert!(ok.result.is_some_and(|r| r.received == 3) && ok.error.is_none());
        let failed = report(Err(Failed::Error("boom".into()))).unwrap();
        assert!(failed.result.is_none() && failed.error.as_deref() == Some("boom"));
        assert!(report(Err(Failed::Offline)).is_none());
        assert!(report(Err(Failed::Busy("busy".into()))).is_none());
    }

    #[test]
    fn sync_button_shows_offline_as_a_result_and_busy_as_an_error() {
        assert!(button_result(Err(Failed::Offline)).is_ok_and(|r| r.offline && r.received == 0));
        assert_eq!(button_result(Err(Failed::Busy("busy".into()))).err().as_deref(), Some("busy"));
        assert_eq!(button_result(Err(Failed::Error("boom".into()))).err().as_deref(), Some("boom"));
        assert!(button_result(Ok(some_result())).is_ok_and(|r| r.pushed == 1));
    }

    #[test]
    fn loop_waits_for_a_folder_but_not_for_a_busy_one() {
        assert!(!folder_open(&Mutex::new(None)));
        let (_dir, v) = temp_vault("autosync-open");
        let vault = Mutex::new(Some(v));
        assert!(folder_open(&vault));
        let held = vault.lock().unwrap();
        assert!(folder_open(&vault), "taken: `run` reports it as busy");
        drop(held);
    }
}
