//! Tests of the command layer: the pure helpers, and the command bodies on a
//! vault in a temporary folder. Nothing here touches the user's folder, the
//! app's config folder or the network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

/// A folder under the system's temp dir, removed again on drop.
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new(name: &str) -> TempDir {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let dir = std::env::temp_dir().join(format!("kaboome-desktop-test-{name}-{}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh vault in a temp folder. Bind both (`let (_dir, v) = …`): the
/// folder must outlive the vault.
pub(crate) fn temp_vault(name: &str) -> (TempDir, Vault) {
    let dir = TempDir::new(name);
    let v = Vault::init(&dir.path().join("vault")).unwrap();
    (dir, v)
}

#[test]
fn a_command_waits_while_another_one_uses_the_folder() {
    let (_dir, v) = temp_vault("wait");
    let vault = Mutex::new(Some(v));
    let (held, begin) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            let guard = vault.lock().unwrap();
            held.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(guard);
        });
        begin.recv().unwrap();
        assert_eq!(in_folder(&vault, |v| task_rows(v, Timestamp::now())).map(|t| t.len()), Ok(0));
    });
    *vault.lock().unwrap() = None;
    assert_eq!(in_folder(&vault, |_| Ok(())), Err(t!("app.noFolder")), "that is worth telling");
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

pub(crate) fn event(uid: &str, title: &str, start: &str, end: &str) -> Event {
    Event {
        uid: uid.into(),
        account: Account::PRIVATE,
        origin: Origin::Local,
        summary: title.into(),
        location: String::new(),
        description: String::new(),
        start: ts(start),
        end: ts(end),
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

fn put(v: &mut Vault, item: Item) {
    v.save_user_item(&item, true).unwrap();
}

fn stored(v: &Vault, uid: &str) -> Option<Item> {
    v.snapshot().unwrap().remove(uid)
}

fn stored_event(v: &Vault, uid: &str) -> Event {
    match stored(v, uid) {
        Some(Item::Event(e)) => e,
        other => panic!("no event {uid}: {other:?}"),
    }
}

fn task_json(title: &str) -> serde_json::Value {
    json!({
        "uid": "",
        "title": title,
        "notes": "",
        "account": "private",
        "priority": 3,
        "duration_min": 30,
        "due": null,
        "earliest": null,
        "done": false,
        "encrypt": true,
    })
}

fn task_from(value: serde_json::Value) -> Res<Task> {
    task_from_dto(serde_json::from_value(value).unwrap())
}

fn event_json(title: &str, start: &str, end: &str) -> serde_json::Value {
    json!({
        "uid": "",
        "title": title,
        "location": "",
        "notes": "",
        "account": "private",
        "start": start,
        "end": end,
        "repeat": "",
        "busy": true,
        "encrypt": true,
    })
}

/// `save_event` without the app state: the same checks, then the same body.
fn save_event_in(v: &mut Vault, value: serde_json::Value, only_this: Option<bool>) -> Res<String> {
    let dto: EventDto = serde_json::from_value(value).unwrap();
    let (span, occurrence) = check_event(&dto)?;
    store_event(v, dto, span, occurrence, true, only_this)
}

fn state_json(title: &str, start: &str, end: Option<&str>) -> serde_json::Value {
    json!({ "uid": "", "title": title, "notes": "", "start": start, "end": end, "rules": [] })
}

/// `save_state` without the app state.
fn save_state_in(v: &mut Vault, value: serde_json::Value) -> Res<String> {
    let dto: StateDto = serde_json::from_value(value).unwrap();
    let (start, end, repeat, rules) = check_state(&dto)?;
    store_state(v, dto, start, end, repeat, rules)
}

// ---------------------------------------------------------------- links

#[test]
fn https_and_app_links_may_be_opened() {
    assert!(link_allowed("https://meet.google.com/abc-defg-hij"));
    assert!(link_allowed("HTTPS://calendar.google.com/"));
    assert!(link_allowed("duolingo://lesson"));
    assert!(link_allowed("ms-teams+x.1://join"));
}

#[test]
fn plain_http_local_files_and_scripts_are_refused() {
    for url in [
        "http://example.com",
        "file:///etc/passwd",
        "javascript://%0Aalert(1)",
        "JavaScript://%0Aalert(1)",
        "data://text/html,hi",
        "vbscript://x",
        "about://blank",
        "blob://x",
        "smb://server/share",
        "ftp://server",
        "kaboome://open/x",
    ] {
        assert!(!link_allowed(url), "{url}");
    }
}

#[test]
fn malformed_links_are_refused() {
    for url in [
        "",
        "https://",
        "://host",
        "javascript:alert(1)",
        "https://exa mple.com",
        "https://example.com/\n",
        "https://example.com/\u{7}",
        "1abc://x",
        "ab_c://x",
        "ü://x",
    ] {
        assert!(!link_allowed(url), "{url:?}");
    }
}

const REF: &str = "0123456789abcdefghijklmnopqrstuv";

#[test]
fn deep_links_to_an_item_yield_its_reference() {
    let url = tauri::Url::parse(&format!("kaboome://open/{REF}")).unwrap();
    assert_eq!(parse_link(&url).as_deref(), Some(REF));
}

#[test]
fn other_deep_links_are_ignored() {
    for url in [
        format!("https://open/{REF}"),
        format!("kaboome://other/{REF}"),
        format!("kaboome://open/{}", &REF[1..]),
        format!("kaboome://open/{REF}0"),
        format!("kaboome://open/{REF}/"),
        format!("kaboome://open/w{}", &REF[1..]),
        format!("kaboome://open/A{}", &REF[1..]),
        format!("kaboome://open/../{}", &REF[3..]),
    ] {
        assert_eq!(parse_link(&tauri::Url::parse(&url).unwrap()), None, "{url}");
    }
}

fn task(title: &str, notes: &str) -> Shared {
    Shared { kind: "task", title: title.into(), notes: notes.into(), ..Default::default() }
}

#[test]
fn calendar_inserts_become_an_event() {
    let url = tauri::Url::parse(
        "kaboome://event?title=ICE%20599&text=Gleis%207&location=Berlin%20Hbf&begin=1797400000000&end=1797410000000&allday=false",
    )
    .unwrap();
    assert_eq!(
        parse_share(&url),
        Some(Shared {
            kind: "event",
            title: "ICE 599".into(),
            notes: "Gleis 7".into(),
            location: "Berlin Hbf".into(),
            start: Some(1_797_400_000_000),
            end: Some(1_797_410_000_000),
            all_day: false,
        })
    );
    // An end before the start is dropped; without title and start there is nothing.
    let url = tauri::Url::parse("kaboome://event?title=Zug&begin=1000&end=500").unwrap();
    assert_eq!(parse_share(&url).and_then(|s| s.end), None);
    assert_eq!(parse_share(&tauri::Url::parse("kaboome://event?title=%20").unwrap()), None);
}

#[test]
fn shared_text_becomes_a_task() {
    let url = tauri::Url::parse("kaboome://share?title=&text=Milch%20kaufen%0Aund%20Brot").unwrap();
    assert_eq!(
        parse_share(&url),
        Some(task("Milch kaufen", "Milch kaufen\nund Brot"))
    );
    let url = tauri::Url::parse("kaboome://share?title=Artikel&text=https%3A%2F%2Fexample.org%2Fa").unwrap();
    assert_eq!(parse_share(&url), Some(task("Artikel", "https://example.org/a")));
    let url = tauri::Url::parse("kaboome://share?text=%20nur%20eins%20").unwrap();
    assert_eq!(parse_share(&url), Some(task("nur eins", "")));
}

#[test]
fn empty_or_foreign_shares_are_ignored() {
    for url in ["kaboome://share?title=%20&text=", "kaboome://share", "kaboome://open/x?text=a", "https://share?text=a"] {
        assert_eq!(parse_share(&tauri::Url::parse(url).unwrap()), None, "{url}");
    }
}

#[test]
fn long_shared_titles_are_cut() {
    let s = shared_task("", &"ä".repeat(200)).unwrap();
    assert_eq!(s.title.chars().count(), 121);
    assert!(s.title.ends_with('…'));
    assert_eq!(s.notes.chars().count(), 200);
}

// ---------------------------------------------------------------- small helpers

#[test]
fn qr_code_is_an_svg_of_the_trimmed_text() {
    let svg = qr_svg("  ABCD-EFGH  ".into()).unwrap();
    assert!(svg.contains("<svg"), "{svg}");
    assert!(svg.contains("#000000") && svg.contains("#ffffff"));
    assert_eq!(svg, qr_svg("ABCD-EFGH".into()).unwrap(), "surrounding blanks do not change the code");
}

#[test]
fn the_code_of_add_device_stays_readable_for_a_camera() {
    let dir = std::env::temp_dir().join(format!("kaboome-device-qr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (v, _) = kaboome_google::device::create(&dir).unwrap();
    // Made up, as long as real ones.
    let client = r#"{"installed": {"client_id": "123456789012-madeupmadeupmadeupmadeupmadeup12.apps.googleusercontent.com",
        "client_secret": "MADEUP-not_a_real_secret_0123456789", "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": "https://oauth2.googleapis.com/token"}}"#;
    kaboome_google::device::import_client(&v, Provider::Google, client).unwrap();
    let text = kaboome_google::pairing::qr_text(&v).unwrap();
    assert!(text.contains("MADEUP"));
    // Same level as `qr_svg`. The dialog shows it 320 px wide: 65 modules and the
    // quiet zone leave more than 4 px for each.
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).unwrap();
    assert!(code.width() <= 65, "{} modules", code.width());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn qr_code_for_too_much_text_is_an_error() {
    assert!(qr_svg("x".repeat(5000)).is_err());
}

#[test]
fn providers_are_parsed_by_name() {
    assert_eq!(provider_of("google").unwrap(), Provider::Google);
    assert_eq!(provider_of("Outlook").unwrap(), Provider::Outlook);
    assert_eq!(provider_of("microsoft").unwrap(), Provider::Outlook);
    assert_eq!(provider_of("yahoo").unwrap_err(), t!("app.unknownProvider"));
}

#[test]
fn span_of_an_open_state_ends_where_it_starts_and_tasks_have_none() {
    let st = kaboome_core::model::State {
        uid: "s".into(),
        summary: "Sick".into(),
        description: String::new(),
        start: ts("2031-01-01T08:00:00Z"),
        end: None,
        rrule: None,
        rules: vec![],
    };
    assert_eq!(span(&Item::State(st)), Some(("2031-01-01T08:00:00Z".into(), "2031-01-01T08:00:00Z".into())));
    let e = event("e", "x", "2031-01-01T08:00:00Z", "2031-01-01T09:00:00Z");
    assert_eq!(span(&Item::Event(e)), Some(("2031-01-01T08:00:00Z".into(), "2031-01-01T09:00:00Z".into())));
    let t = task_from(task_json("Taxes")).unwrap();
    assert_eq!(span(&Item::Task(t)), None);
}

#[test]
fn only_live_accounts_are_accepted() {
    let (_dir, v) = temp_vault("accounts");
    assert_eq!(account_of(&v, "private").unwrap(), Account::PRIVATE);
    assert_eq!(account_of(&v, "nonexistent").unwrap_err(), t!("app.unknownAccount"));
    assert_eq!(account_of(&v, "").unwrap_err(), t!("app.unknownAccount"));
    assert_eq!(account_of(&v, "../private").unwrap_err(), t!("app.unknownAccount"));
}

#[test]
fn agent_model_falls_back_to_the_default_until_one_is_chosen() {
    let (_dir, v) = temp_vault("model");
    assert_eq!(current_model(&v, kaboome_agent::BackendKind::Ollama), kaboome_agent::DEFAULT_MODEL);
    v.set_meta("agent.model", b"qwen3:8b").unwrap();
    assert_eq!(current_model(&v, kaboome_agent::BackendKind::Ollama), "qwen3:8b");

    // Every backend keeps its own model, and Claude is not taken without consent.
    use kaboome_agent::BackendKind;
    assert_eq!(current_model(&v, BackendKind::Claude), "default");
    v.set_meta(model_key(BackendKind::Claude), b"sonnet").unwrap();
    assert_eq!(current_model(&v, BackendKind::Claude), "sonnet");
    assert_eq!(current_model(&v, BackendKind::Ollama), "qwen3:8b");
    assert!(BackendKind::Claude.store(&v, false).is_err());
    assert!(BackendKind::load(&v).is_local());
}

#[test]
fn choosing_a_model_in_the_chat_needs_consent_only_on_the_way_to_claude() {
    use kaboome_agent::BackendKind::{self, Claude, Ollama};
    let (_dir, v) = temp_vault("choose");
    choose_model(&v, Ollama, "qwen3:8b", false).unwrap();
    let chosen = |v: &Vault| (BackendKind::load(v), current_model(v, BackendKind::load(v)));

    // Without consent nothing changes, not even the model remembered for Claude.
    assert_eq!(choose_model(&v, Claude, "opus", false).unwrap_err(), t!("agent.claudeConsent"));
    assert_eq!(chosen(&v), (Ollama, "qwen3:8b".into()));
    assert_eq!(current_model(&v, Claude), "default");

    choose_model(&v, Claude, "opus", true).unwrap();
    assert_eq!(chosen(&v), (Claude, "opus".into()));
    // From one Claude model to another nothing new is sent to anyone.
    choose_model(&v, Claude, "haiku", false).unwrap();
    assert_eq!(chosen(&v), (Claude, "haiku".into()));
    assert!(choose_model(&v, Claude, "--settings=x", true).is_err());
    // A cloud model of Ollama is not a local one, whatever was agreed to.
    assert!(choose_model(&v, Ollama, "gpt-oss:120b-cloud", true).is_err());
    assert_eq!(chosen(&v), (Claude, "haiku".into()));

    // Back and forth: the way back is free, the way to Claude asks again.
    choose_model(&v, Ollama, "qwen3:8b", false).unwrap();
    assert_eq!(chosen(&v), (Ollama, "qwen3:8b".into()));
    assert!(choose_model(&v, Claude, "haiku", false).is_err());
}

// ---------------------------------------------------------------- tasks

#[test]
fn task_from_the_dialog_is_trimmed_clamped_and_gets_a_uid() {
    let mut j = task_json("  Taxes  ");
    j["priority"] = json!(42);
    j["category"] = json!("  Admin ");
    j["due"] = json!("");
    j["earliest"] = json!("");
    j["repeat"] = json!("   ");
    let t = task_from(j).unwrap();
    assert_eq!(t.summary, "Taxes");
    assert_eq!(t.category, "Admin");
    assert_eq!(t.priority, 9);
    assert_eq!((t.due, t.earliest, t.rrule), (None, None, None), "blank fields mean none");
    assert!(!t.uid.is_empty());
    assert_ne!(t.uid, task_from(task_json("Taxes")).unwrap().uid, "every new task gets its own uid");
}

#[test]
fn task_without_title_or_duration_is_refused() {
    assert_eq!(task_from(task_json("   ")).unwrap_err(), t!("app.titleMissing"));
    let mut j = task_json("Taxes");
    j["duration_min"] = json!(0);
    assert_eq!(task_from(j).unwrap_err(), t!("app.checkDuration"));
    let mut j = task_json("Taxes");
    j["duration_min"] = json!(-5);
    assert_eq!(task_from(j).unwrap_err(), t!("app.checkDuration"));
}

#[test]
fn task_must_be_startable_before_it_is_due() {
    let mut j = task_json("Taxes");
    j["earliest"] = json!("2031-01-02T00:00:00Z");
    j["due"] = json!("2031-01-02T00:00:00Z");
    assert_eq!(task_from(j.clone()).unwrap_err(), t!("app.earliestBeforeDue"));
    j["earliest"] = json!("2031-01-01T00:00:00Z");
    assert!(task_from(j).is_ok());
}

#[test]
fn task_with_unparsable_dates_or_account_is_refused() {
    let mut j = task_json("Taxes");
    j["due"] = json!("next tuesday");
    assert!(task_from(j).is_err());
    let mut j = task_json("Taxes");
    j["account"] = json!("not an account!");
    assert_eq!(task_from(j).unwrap_err(), t!("app.unknownAccount"));
}

#[test]
fn saved_task_shows_up_in_the_list() {
    let (_dir, mut v) = temp_vault("save-task");
    let uid = store_task(&mut v, task_from(task_json("Taxes")).unwrap(), false).unwrap();
    let rows = task_rows(&v, Timestamp::now()).unwrap();
    let row = rows.iter().find(|r| r.uid == uid).expect("listed");
    assert_eq!(row.title, "Taxes");
    assert_eq!(row.work_uid, uid, "a plain task is worked on as itself");
    assert_eq!(row.duration_min, 30);
    assert!(!row.done && !row.group && !row.taken_by_other);
}

#[test]
fn task_in_an_unknown_calendar_is_not_saved() {
    let (_dir, mut v) = temp_vault("task-account");
    let mut j = task_json("Taxes");
    j["account"] = json!("nowhere");
    let t = task_from(j).unwrap();
    assert_eq!(store_task(&mut v, t, false).unwrap_err(), t!("app.unknownAccount"));
    assert!(v.snapshot().unwrap().is_empty());
}

#[test]
fn recurring_task_needs_a_valid_rule_and_a_window() {
    let (_dir, mut v) = temp_vault("task-rrule");
    let mut j = task_json("Stretch");
    j["repeat"] = json!("FREQ=DAILY");
    // No window: the same check as for a file in the folder refuses it.
    assert!(store_task(&mut v, task_from(j.clone()).unwrap(), false).is_err());
    j["earliest"] = json!("2031-01-01T07:00:00Z");
    j["due"] = json!("2031-01-01T09:00:00Z");
    j["repeat"] = json!("FREQ=SOMETIMES");
    assert!(store_task(&mut v, task_from(j.clone()).unwrap(), false).is_err());
    assert!(v.snapshot().unwrap().is_empty());
    j["repeat"] = json!("FREQ=DAILY");
    let uid = store_task(&mut v, task_from(j).unwrap(), false).unwrap();
    assert!(matches!(stored(&v, &uid), Some(Item::Task(t)) if t.rrule.as_deref() == Some("FREQ=DAILY")));
}

#[test]
fn editing_a_routine_keeps_what_was_checked_off() {
    let (_dir, mut v) = temp_vault("task-keep");
    let mut j = task_json("Stretch");
    j["earliest"] = json!("2031-01-01T07:00:00Z");
    j["due"] = json!("2031-01-01T09:00:00Z");
    j["repeat"] = json!("FREQ=DAILY");
    let uid = store_task(&mut v, task_from(j.clone()).unwrap(), false).unwrap();
    let Some(Item::Task(mut t)) = stored(&v, &uid) else { panic!() };
    t.done_at = vec![ts("2031-01-02T07:00:00Z")];
    put(&mut v, Item::Task(t));

    // The dialog sends the task without its marks.
    j["uid"] = json!(uid);
    j["title"] = json!("Stretch more");
    store_task(&mut v, task_from(j.clone()).unwrap(), false).unwrap();
    let Some(Item::Task(t)) = stored(&v, &uid) else { panic!() };
    assert_eq!(t.summary, "Stretch more");
    assert_eq!(t.done_at, vec![ts("2031-01-02T07:00:00Z")]);

    // No longer recurring: the occurrence marks go.
    j["repeat"] = json!("");
    store_task(&mut v, task_from(j).unwrap(), false).unwrap();
    let Some(Item::Task(t)) = stored(&v, &uid) else { panic!() };
    assert!(t.rrule.is_none() && t.done_at.is_empty());
}

#[test]
fn task_list_puts_open_tasks_first_then_by_priority_and_due_date() {
    let (_dir, mut v) = temp_vault("task-order");
    let mk = |v: &mut Vault, title: &str, prio: u8, due: Option<&str>, done: bool| {
        let mut j = task_json(title);
        j["priority"] = json!(prio);
        j["due"] = json!(due);
        j["done"] = json!(done);
        store_task(v, task_from(j).unwrap(), false).unwrap();
    };
    mk(&mut v, "done", 1, None, true);
    mk(&mut v, "low", 7, None, false);
    mk(&mut v, "urgent later", 1, Some("2031-03-01T00:00:00Z"), false);
    mk(&mut v, "urgent soon", 1, Some("2031-02-01T00:00:00Z"), false);
    mk(&mut v, "urgent undated", 1, None, false);
    let titles: Vec<String> = task_rows(&v, Timestamp::now()).unwrap().into_iter().map(|r| r.title).collect();
    assert_eq!(titles, ["urgent soon", "urgent later", "urgent undated", "low", "done"]);
}

/// A task without priority (0) is listed like a medium one, as the core plans
/// it (`Task::effective_priority`), not with the most urgent ones.
#[test]
fn task_without_priority_is_listed_after_urgent_ones() {
    let (_dir, mut v) = temp_vault("task-noprio");
    for (title, prio) in [("none", 0u8), ("urgent", 1), ("low", 9)] {
        let mut j = task_json(title);
        j["priority"] = json!(prio);
        store_task(&mut v, task_from(j).unwrap(), false).unwrap();
    }
    let titles: Vec<String> = task_rows(&v, Timestamp::now()).unwrap().into_iter().map(|r| r.title).collect();
    assert_eq!(titles, ["urgent", "none", "low"]);
}

#[test]
fn deserialized_task_ignores_read_only_fields_from_the_ui() {
    let mut j = task_json("Taxes");
    j["notice"] = json!("overdue");
    j["moved"] = json!(true);
    j["window"] = json!(["a", "b"]);
    let dto: TaskDto = serde_json::from_value(j).unwrap();
    assert!(dto.notice.is_none() && !dto.moved && dto.window.is_none());
}

// ---------------------------------------------------------------- calendar

#[test]
fn calendar_lists_each_occurrence_of_a_series_and_marks_it_not_draggable() {
    let (_dir, mut v) = temp_vault("cal-series");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    put(&mut v, Item::Event(e));
    put(&mut v, Item::Event(event("one", "Dentist", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z")));
    put(&mut v, Item::Event(event("later", "Later", "2031-02-07T09:00:00Z", "2031-02-07T10:00:00Z")));

    let items =
        calendar_items(&v, ts("2031-01-06T00:00:00Z"), ts("2031-01-09T00:00:00Z"), ts("2031-01-01T00:00:00Z")).unwrap();
    let events: Vec<&CalItem> = items.iter().filter(|i| i.kind == "event").collect();
    let yoga: Vec<&str> = events.iter().filter(|i| i.uid == "yoga").map(|i| i.start.as_str()).collect();
    assert_eq!(yoga, ["2031-01-06T17:00:00Z", "2031-01-07T17:00:00Z", "2031-01-08T17:00:00Z"]);
    assert!(events.iter().filter(|i| i.uid == "yoga").all(|i| i.recurring && !i.editable));
    let one = events.iter().find(|i| i.uid == "one").unwrap();
    assert!(!one.recurring && one.editable && one.busy && one.origin == "local");
    assert!(!events.iter().any(|i| i.uid == "later"), "outside the range");
}

#[test]
fn calendar_shows_states_long_or_open_ones_in_the_all_day_row() {
    let (_dir, mut v) = temp_vault("cal-states");
    let (from, to) = (ts("2031-01-06T00:00:00Z"), ts("2031-01-13T00:00:00Z"));
    save_state_in(&mut v, state_json("Sick", "2031-01-07T08:00:00Z", None)).unwrap();
    save_state_in(&mut v, state_json("Club", "2031-01-08T18:00:00Z", Some("2031-01-08T20:00:00Z"))).unwrap();
    save_state_in(&mut v, state_json("Away", "2031-01-09T00:00:00Z", Some("2031-01-10T00:00:00Z"))).unwrap();
    let items = calendar_items(&v, from, to, ts("2031-01-01T00:00:00Z")).unwrap();
    let get = |title: &str| items.iter().find(|i| i.title == title && i.kind == "state").expect(title);
    let sick = get("Sick");
    assert!(sick.all_day && sick.end == to.to_string(), "open: shown up to the end of the range");
    assert_eq!(sick.account, "states");
    assert!(!get("Club").all_day);
    assert!(get("Away").all_day);
    assert!(items.iter().filter(|i| i.kind == "state").all(|i| !i.editable && !i.busy));
}

#[test]
fn calendar_shows_focus_blocks_and_missed_ones() {
    let (_dir, mut v) = temp_vault("cal-blocks");
    let block = |uid: &str, start: &str, end: &str| Block {
        uid: uid.into(),
        task_uid: None,
        account: Account::PRIVATE,
        summary: "whatever".into(),
        start: ts(start),
        end: ts(end),
        transp: Transp::Busy,
        pinned: true,
        status: BlockStatus::Planned,
    };
    put(&mut v, Item::Block(block("b1", "2031-01-06T08:00:00Z", "2031-01-06T09:00:00Z")));
    put(&mut v, Item::Block(block("b2", "2031-01-06T10:00:00Z", "2031-01-06T11:00:00Z")));
    let now = ts("2031-01-06T09:30:00Z");
    let items = calendar_items(&v, ts("2031-01-06T00:00:00Z"), ts("2031-01-07T00:00:00Z"), now).unwrap();
    let get = |uid: &str| items.iter().find(|i| i.uid == uid).expect(uid);
    assert_eq!(get("b1").status, "missed");
    assert_eq!(get("b2").status, "planned");
    assert_eq!(get("b2").title, t!("app.focus"), "focus time is not named after any task");
    assert!(get("b2").pinned && get("b2").editable);
}

// ---------------------------------------------------------------- search

#[test]
fn search_needs_every_word_in_title_place_or_notes() {
    let (_dir, mut v) = temp_vault("search-words");
    let mut e = event("e1", "Team Meeting", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    e.location = "Room 4.12".into();
    e.description = "Bring the Budget".into();
    put(&mut v, Item::Event(e));
    put(&mut v, Item::Event(event("e2", "Team lunch", "2031-01-07T12:00:00Z", "2031-01-07T13:00:00Z")));
    let now = ts("2031-01-01T00:00:00Z");
    let find = |q: &str| -> Vec<String> {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        find_events(&v, &words, now).unwrap().into_iter().map(|h| h.uid).collect()
    };
    assert_eq!(find("team"), ["e1", "e2"]);
    assert_eq!(find("TEAM budget"), ["e1"]);
    assert_eq!(find("4.12 meeting"), ["e1"]);
    assert!(find("team dinner").is_empty());
}

#[test]
fn search_lists_upcoming_events_first_then_the_past_newest_first() {
    let (_dir, mut v) = temp_vault("search-order");
    for (uid, s, e) in [
        ("past-old", "2030-06-01T09:00:00Z", "2030-06-01T10:00:00Z"),
        ("future-far", "2031-06-01T09:00:00Z", "2031-06-01T10:00:00Z"),
        ("past-recent", "2030-12-01T09:00:00Z", "2030-12-01T10:00:00Z"),
        ("future-near", "2031-01-05T09:00:00Z", "2031-01-05T10:00:00Z"),
    ] {
        put(&mut v, Item::Event(event(uid, "Review", s, e)));
    }
    let hits = find_events(&v, &["review".into()], ts("2031-01-01T00:00:00Z")).unwrap();
    let uids: Vec<&str> = hits.iter().map(|h| h.uid.as_str()).collect();
    assert_eq!(uids, ["future-near", "future-far", "past-recent", "past-old"]);
}

#[test]
fn search_finds_a_series_at_its_next_occurrence() {
    let (_dir, mut v) = temp_vault("search-series");
    let mut e = event("weekly", "Standup", "2030-01-07T09:00:00Z", "2030-01-07T09:15:00Z");
    e.rrule = Some("FREQ=WEEKLY".into());
    put(&mut v, Item::Event(e));
    let hits = find_events(&v, &["standup".into()], ts("2031-01-01T00:00:00Z")).unwrap();
    assert_eq!(hits.len(), 1, "a series is one hit");
    assert!(hits[0].recurring);
    assert_eq!(hits[0].start, "2031-01-06T09:00:00Z");
}

#[test]
fn search_finds_states_by_their_notes() {
    let (_dir, mut v) = temp_vault("search-states");
    let mut j = state_json("Away", "2031-01-07T00:00:00Z", Some("2031-01-09T00:00:00Z"));
    j["notes"] = json!("Conference in Lisbon");
    save_state_in(&mut v, j).unwrap();
    let hits = find_events(&v, &["lisbon".into()], ts("2031-01-01T00:00:00Z")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].kind, hits[0].account.as_str(), hits[0].all_day), ("state", "states", true));
}

// ---------------------------------------------------------------- events

#[test]
fn event_editor_checks_times_and_title_first() {
    let bad_order = event_json("x", "2031-01-07T10:00:00Z", "2031-01-07T10:00:00Z");
    let dto: EventDto = serde_json::from_value(bad_order).unwrap();
    assert_eq!(check_event(&dto).unwrap_err(), t!("app.endAfterStart"));
    let untitled = event_json("  ", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    let dto: EventDto = serde_json::from_value(untitled).unwrap();
    assert_eq!(check_event(&dto).unwrap_err(), t!("app.titleMissing"));
    let garbage = event_json("x", "tomorrow", "2031-01-07T10:00:00Z");
    let dto: EventDto = serde_json::from_value(garbage).unwrap();
    assert!(check_event(&dto).is_err());
}

#[test]
fn new_event_is_saved_and_read_back_by_the_editor() {
    let (_dir, mut v) = temp_vault("event-new");
    let mut j = event_json(" Dentist ", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    j["location"] = json!("Main St 1");
    j["busy"] = json!(false);
    let uid = save_event_in(&mut v, j, None).unwrap();
    let dto = event_dto(&v, &uid, None).unwrap();
    assert_eq!(dto.title, "Dentist");
    assert_eq!(dto.location, "Main St 1");
    assert_eq!((dto.start.as_str(), dto.end.as_str()), ("2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z"));
    assert!(!dto.busy && dto.editable && dto.origin == "local" && dto.occurrence.is_none());
}

#[test]
fn unknown_event_is_reported_as_not_found() {
    let (_dir, v) = temp_vault("event-missing");
    assert_eq!(event_dto(&v, "nope", None).err(), Some(t!("app.eventNotFound")));
}

#[test]
fn series_rule_is_stored_without_its_prefix_and_bad_rules_are_refused() {
    let (_dir, mut v) = temp_vault("event-rrule");
    let mut j = event_json("Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    j["repeat"] = json!("RRULE:FREQ=WEEKLY;BYDAY=MO");
    let uid = save_event_in(&mut v, j.clone(), None).unwrap();
    assert_eq!(stored_event(&v, &uid).rrule.as_deref(), Some("FREQ=WEEKLY;BYDAY=MO"));
    j["repeat"] = json!("FREQ=FORTNIGHTLY");
    assert!(save_event_in(&mut v, j, None).is_err());
}

#[test]
fn editor_opened_on_an_occurrence_shows_its_times() {
    let (_dir, mut v) = temp_vault("event-occ");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    put(&mut v, Item::Event(e));
    put(&mut v, Item::Event(event("one", "Dentist", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z")));
    let dto = event_dto(&v, "yoga", Some(ts("2031-01-08T17:00:00Z"))).unwrap();
    assert_eq!((dto.start.as_str(), dto.end.as_str()), ("2031-01-08T17:00:00Z", "2031-01-08T18:00:00Z"));
    assert_eq!(dto.occurrence.as_deref(), Some("2031-01-08T17:00:00Z"));
    assert_eq!(dto.repeat, "FREQ=DAILY");
    // A single event has no occurrences: the time is ignored.
    let dto = event_dto(&v, "one", Some(ts("2031-01-08T17:00:00Z"))).unwrap();
    assert_eq!(dto.start, "2031-01-07T09:00:00Z");
    assert!(dto.occurrence.is_none());
}

#[test]
fn saving_just_this_occurrence_takes_it_out_of_the_series() {
    let (_dir, mut v) = temp_vault("event-only-this");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    e.done = vec![ts("2031-01-08T17:00:00Z")];
    put(&mut v, Item::Event(e));
    let mut j = event_json("Yoga (outside)", "2031-01-08T16:00:00Z", "2031-01-08T17:30:00Z");
    j["uid"] = json!("yoga");
    j["repeat"] = json!("FREQ=DAILY");
    j["occurrence"] = json!("2031-01-08T17:00:00Z");
    let uid = save_event_in(&mut v, j, Some(true)).unwrap();
    assert_ne!(uid, "yoga");

    let series = stored_event(&v, "yoga");
    assert_eq!(series.summary, "Yoga");
    assert_eq!(series.exdates, vec![ts("2031-01-08T17:00:00Z")]);
    assert!(series.done.is_empty(), "the check mark went along");
    let one = stored_event(&v, &uid);
    assert_eq!(one.summary, "Yoga (outside)");
    assert!(one.rrule.is_none());
    assert_eq!((one.start, one.end), (ts("2031-01-08T16:00:00Z"), ts("2031-01-08T17:30:00Z")));
    assert_eq!(one.done, vec![ts("2031-01-08T16:00:00Z")], "checked off at its new time");
}

#[test]
fn editing_the_whole_series_from_an_occurrence_moves_it_by_as_much() {
    let (_dir, mut v) = temp_vault("event-series-shift");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    e.exdates = vec![ts("2031-01-07T17:00:00Z")];
    e.done = vec![ts("2031-01-09T17:00:00Z")];
    put(&mut v, Item::Event(e));
    // The 8th's occurrence moved one hour later and made 30 minutes longer.
    let mut j = event_json("Yoga", "2031-01-08T18:00:00Z", "2031-01-08T19:30:00Z");
    j["uid"] = json!("yoga");
    j["repeat"] = json!("FREQ=DAILY");
    j["occurrence"] = json!("2031-01-08T17:00:00Z");
    assert_eq!(save_event_in(&mut v, j, Some(false)).unwrap(), "yoga");
    let e = stored_event(&v, "yoga");
    assert_eq!((e.start, e.end), (ts("2031-01-06T18:00:00Z"), ts("2031-01-06T19:30:00Z")));
    assert_eq!(e.exdates, vec![ts("2031-01-07T18:00:00Z")]);
    assert_eq!(e.done, vec![ts("2031-01-09T18:00:00Z")]);
}

#[test]
fn moving_a_single_event_in_the_editor_keeps_its_check_mark() {
    let (_dir, mut v) = temp_vault("event-move-done");
    let mut e = event("e", "Run", "2031-01-07T07:00:00Z", "2031-01-07T08:00:00Z");
    e.done = vec![ts("2031-01-07T07:00:00Z")];
    put(&mut v, Item::Event(e));
    let mut j = event_json("Run", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    j["uid"] = json!("e");
    save_event_in(&mut v, j, None).unwrap();
    assert_eq!(stored_event(&v, "e").done, vec![ts("2031-01-07T09:00:00Z")]);
}

#[test]
fn editing_an_import_keeps_the_join_link() {
    let (_dir, mut v) = temp_vault("event-import");
    let mut e = event("import", "Call", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    e.conference = Some("https://zoom.us/j/123456789".into());
    e.dial_in.phones.push("+4930123456".into());
    put(&mut v, Item::Event(e));
    let mut j = event_json("Renamed", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    j["uid"] = json!("import");
    save_event_in(&mut v, j, None).unwrap();
    let e = event_dto(&v, "import", None).unwrap();
    assert_eq!(e.conference.as_deref(), Some("https://zoom.us/j/123456789"));
    assert_eq!(e.meeting.phones, ["+4930123456"]);
}

#[test]
fn provider_events_without_edit_rights_cannot_be_changed() {
    let (_dir, mut v) = temp_vault("event-google");
    let mut e = event("g", "Board meeting", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    (e.origin, e.editable, e.invited) = (Origin::Google, false, true);
    put(&mut v, Item::Event(e));
    let mut j = event_json("Renamed", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    j["uid"] = json!("g");
    assert_eq!(save_event_in(&mut v, j, None).unwrap_err(), t!("app.editInGoogle"));
    let err = move_entry(&mut v, "g", ts("2031-01-07T11:00:00Z"), ts("2031-01-07T12:00:00Z"), None).unwrap_err();
    assert_eq!(err, t!("app.moveInGoogle"));
    assert_eq!(stored_event(&v, "g").summary, "Board meeting");
}

#[test]
fn editable_provider_event_keeps_its_origin_and_details() {
    let (_dir, mut v) = temp_vault("event-google-edit");
    let mut e = event("g", "Board meeting", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    e.origin = Origin::Google;
    e.organizer = Some("mailto:me@example.com".into());
    put(&mut v, Item::Event(e));
    let mut j = event_json("Board meeting (moved)", "2031-01-07T11:00:00Z", "2031-01-07T12:00:00Z");
    j["uid"] = json!("g");
    save_event_in(&mut v, j, None).unwrap();
    let e = stored_event(&v, "g");
    assert_eq!(e.origin, Origin::Google);
    assert_eq!(e.summary, "Board meeting (moved)");
    assert_eq!(e.start, ts("2031-01-07T11:00:00Z"));
    assert_eq!(e.organizer.as_deref(), Some("mailto:me@example.com"));
}

#[test]
fn saving_an_event_over_a_task_uid_is_refused() {
    let (_dir, mut v) = temp_vault("event-not-event");
    let uid = store_task(&mut v, task_from(task_json("Taxes")).unwrap(), false).unwrap();
    let mut j = event_json("x", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    j["uid"] = json!(uid);
    assert_eq!(save_event_in(&mut v, j, None).unwrap_err(), t!("app.notEvent"));
}

#[test]
fn deleting_one_occurrence_leaves_the_rest_of_the_series() {
    let (_dir, mut v) = temp_vault("event-delete-occ");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    put(&mut v, Item::Event(e));
    remove_event(&mut v, "yoga", Some(ts("2031-01-07T17:00:00Z"))).unwrap();
    assert_eq!(stored_event(&v, "yoga").exdates, vec![ts("2031-01-07T17:00:00Z")]);
    remove_event(&mut v, "yoga", None).unwrap();
    assert!(stored(&v, "yoga").is_none());
}

#[test]
fn deleting_an_occurrence_of_a_single_event_deletes_the_event() {
    let (_dir, mut v) = temp_vault("event-delete-one");
    put(&mut v, Item::Event(event("e", "x", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z")));
    remove_event(&mut v, "e", Some(ts("2031-01-07T09:00:00Z"))).unwrap();
    assert!(stored(&v, "e").is_none());
}

// ---------------------------------------------------------------- drag and drop

#[test]
fn dragging_a_series_needs_the_occurrence_and_moves_only_that_one() {
    let (_dir, mut v) = temp_vault("move-series");
    let mut e = event("yoga", "Yoga", "2031-01-06T17:00:00Z", "2031-01-06T18:00:00Z");
    e.rrule = Some("FREQ=DAILY".into());
    put(&mut v, Item::Event(e));
    let (s, end) = (ts("2031-01-07T19:00:00Z"), ts("2031-01-07T20:00:00Z"));
    assert_eq!(move_entry(&mut v, "yoga", s, end, None).unwrap_err(), t!("app.recurringInDialog"));
    move_entry(&mut v, "yoga", s, end, Some(ts("2031-01-07T17:00:00Z"))).unwrap();
    assert_eq!(stored_event(&v, "yoga").exdates, vec![ts("2031-01-07T17:00:00Z")]);
    let moved: Vec<Event> = v
        .snapshot()
        .unwrap()
        .into_values()
        .filter_map(|i| if let Item::Event(e) = i { Some(e) } else { None })
        .filter(|e| e.uid != "yoga")
        .collect();
    assert_eq!(moved.len(), 1);
    assert_eq!((moved[0].start, moved[0].end, moved[0].rrule.as_deref()), (s, end, None));
}

#[test]
fn dragging_an_event_moves_its_check_mark_along() {
    let (_dir, mut v) = temp_vault("move-event");
    let mut e = event("e", "Run", "2031-01-07T07:00:00Z", "2031-01-07T08:00:00Z");
    e.done = vec![ts("2031-01-07T07:00:00Z")];
    put(&mut v, Item::Event(e));
    move_entry(&mut v, "e", ts("2031-01-07T09:00:00Z"), ts("2031-01-07T09:30:00Z"), None).unwrap();
    let e = stored_event(&v, "e");
    assert_eq!((e.start, e.end), (ts("2031-01-07T09:00:00Z"), ts("2031-01-07T09:30:00Z")));
    assert_eq!(e.done, vec![ts("2031-01-07T09:00:00Z")]);
}

#[test]
fn dragged_planned_block_is_pinned_where_it_was_put() {
    let (_dir, mut v) = temp_vault("move-block");
    put(
        &mut v,
        Item::Block(Block {
            uid: "b".into(),
            task_uid: None,
            account: Account::PRIVATE,
            summary: String::new(),
            start: ts("2031-01-07T08:00:00Z"),
            end: ts("2031-01-07T09:00:00Z"),
            transp: Transp::Busy,
            pinned: false,
            status: BlockStatus::Planned,
        }),
    );
    move_entry(&mut v, "b", ts("2031-01-07T14:00:00Z"), ts("2031-01-07T15:00:00Z"), None).unwrap();
    let Some(Item::Block(b)) = stored(&v, "b") else { panic!("the block survives the replan") };
    assert!(b.pinned);
    assert_eq!((b.start, b.end), (ts("2031-01-07T14:00:00Z"), ts("2031-01-07T15:00:00Z")));
}

#[test]
fn running_work_can_only_get_an_earlier_start_not_a_future_one() {
    let (_dir, mut v) = temp_vault("move-running");
    let uid = store_task(&mut v, task_from(task_json("Taxes")).unwrap(), false).unwrap();
    let block = v.start_work(&uid, Timestamp::now()).unwrap();
    // Whole seconds: that is how times are stored.
    let earlier = Timestamp::from_second(Timestamp::now().as_second() - 20 * 60).unwrap();
    move_entry(&mut v, &block.uid, earlier, earlier + SignedDuration::from_mins(5), None).unwrap();
    let Some(Item::Block(b)) = stored(&v, &block.uid) else { panic!() };
    assert_eq!((b.start, b.end, b.status), (earlier, earlier, BlockStatus::Running));

    let future = Timestamp::now() + SignedDuration::from_hours(3);
    move_entry(&mut v, &block.uid, future, future + SignedDuration::from_hours(1), None).unwrap();
    let Some(Item::Block(b)) = stored(&v, &block.uid) else { panic!() };
    assert!(b.start <= Timestamp::now(), "work cannot have started in the future");
}

#[test]
fn dragging_something_unknown_is_reported() {
    let (_dir, mut v) = temp_vault("move-missing");
    let err = move_entry(&mut v, "nope", ts("2031-01-07T09:00:00Z"), ts("2031-01-07T10:00:00Z"), None).unwrap_err();
    assert_eq!(err, t!("app.entryNotFound"));
}

// ---------------------------------------------------------------- states

#[test]
fn state_needs_a_title_and_an_end_after_its_start() {
    let dto = |j| -> StateDto { serde_json::from_value(j).unwrap() };
    let untitled = dto(state_json(" ", "2031-01-07T08:00:00Z", None));
    assert_eq!(check_state(&untitled).unwrap_err(), t!("app.titleMissing"));
    let backwards = dto(state_json("Sick", "2031-01-07T08:00:00Z", Some("2031-01-07T08:00:00Z")));
    assert_eq!(check_state(&backwards).unwrap_err(), t!("app.endAfterStart"));
    let (_, end, repeat, rules) = check_state(&dto(state_json("Sick", "2031-01-07T08:00:00Z", Some("")))).unwrap();
    assert_eq!((end, repeat, rules.len()), (None, None, 0), "an empty end is open");
}

#[test]
fn repeating_state_needs_an_end_and_a_valid_rule() {
    let mut j = state_json("Club", "2031-01-06T18:00:00Z", None);
    j["repeat"] = json!("FREQ=WEEKLY");
    let dto: StateDto = serde_json::from_value(j.clone()).unwrap();
    assert_eq!(check_state(&dto).unwrap_err(), t!("app.stateRepeatEnd"));
    j["end"] = json!("2031-01-06T20:00:00Z");
    j["repeat"] = json!("FREQ=NEVER");
    let dto: StateDto = serde_json::from_value(j).unwrap();
    assert!(check_state(&dto).is_err());
}

#[test]
fn state_rules_are_decoded_and_unknown_ones_refused() {
    let mut j = state_json("Sick", "2031-01-07T08:00:00Z", None);
    j["rules"] = json!(["nofocus", "focusmax=PT2H", "pause=abc"]);
    let dto: StateDto = serde_json::from_value(j.clone()).unwrap();
    let (_, _, _, rules) = check_state(&dto).unwrap();
    assert_eq!(rules.len(), 3);
    j["rules"] = json!(["nofocus", "fly=away"]);
    let dto: StateDto = serde_json::from_value(j).unwrap();
    assert_eq!(check_state(&dto).unwrap_err(), t!("app.badRule", rule = "fly=away".to_string()));
}

#[test]
fn saved_state_is_listed_with_its_rules_in_words() {
    let (_dir, mut v) = temp_vault("state-list");
    let task = store_task(&mut v, task_from(task_json("Gym")).unwrap(), false).unwrap();
    let mut j = state_json("Sick", "2031-01-07T08:00:00Z", Some("2031-01-10T08:00:00Z"));
    j["rules"] = json!([format!("pause={task}"), "nofocus"]);
    let uid = save_state_in(&mut v, j).unwrap();
    let list = state_dtos(&v, ts("2031-01-08T00:00:00Z")).unwrap();
    let st = list.iter().find(|s| s.uid == uid).unwrap();
    assert!(st.active);
    assert_eq!(st.rules, [format!("pause={task}"), "nofocus".to_string()]);
    assert_eq!(st.rules_text, [t!("app.rulePause", task = "Gym"), t!("app.ruleNoFocus")]);
    assert!(!state_dtos(&v, ts("2031-01-11T00:00:00Z")).unwrap()[0].active);
}

#[test]
fn states_that_ended_over_a_week_ago_are_no_longer_listed() {
    let (_dir, mut v) = temp_vault("state-old");
    save_state_in(&mut v, state_json("Old", "2031-01-01T08:00:00Z", Some("2031-01-02T08:00:00Z"))).unwrap();
    let mut j = state_json("Club", "2030-01-06T18:00:00Z", Some("2030-01-06T20:00:00Z"));
    j["repeat"] = json!("FREQ=WEEKLY");
    save_state_in(&mut v, j).unwrap();
    let titles = |now: &str| -> Vec<String> { state_dtos(&v, ts(now)).unwrap().into_iter().map(|s| s.title).collect() };
    assert_eq!(titles("2031-01-08T00:00:00Z"), ["Club", "Old"]);
    assert_eq!(titles("2031-01-10T00:00:00Z"), ["Club"], "a series is always listed");
}

/// An `RRULE:` prefix from the UI goes, as for events (else the file would get
/// `RRULE:RRULE:FREQ=…`).
#[test]
fn state_rule_is_stored_without_its_prefix_like_an_event_rule() {
    let (_dir, mut v) = temp_vault("state-rrule");
    let mut j = state_json("Club", "2031-01-06T18:00:00Z", Some("2031-01-06T20:00:00Z"));
    j["repeat"] = json!("RRULE:FREQ=WEEKLY");
    let uid = save_state_in(&mut v, j).unwrap();
    let Some(Item::State(s)) = stored(&v, &uid) else { panic!() };
    assert_eq!(s.rrule.as_deref(), Some("FREQ=WEEKLY"));
}

// ---------------------------------------------------------------- review

#[test]
fn review_lists_additions_changes_and_deletions_with_their_times() {
    let (_dir, mut v) = temp_vault("review");
    put(&mut v, Item::Event(event("e1", "Dentist", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z")));
    let mut g = event("g", "Invite", "2031-01-08T09:00:00Z", "2031-01-08T10:00:00Z");
    (g.origin, g.invited) = (Origin::Google, true);
    put(&mut v, Item::Event(g));
    let mut own = event("own", "Mine", "2031-01-09T09:00:00Z", "2031-01-09T10:00:00Z");
    own.origin = Origin::Google;
    put(&mut v, Item::Event(own));
    assert!(review_items(&v).unwrap().is_empty());

    // An assistant proposes: a new event, a moved one, and two removals.
    v.propose(&Item::Event(event("e2", "Lunch", "2031-01-07T12:00:00Z", "2031-01-07T13:00:00Z"))).unwrap();
    v.propose_update(&Item::Event(event("e1", "Dentist", "2031-01-07T11:00:00Z", "2031-01-07T12:00:00Z"))).unwrap();
    v.propose_delete("g").unwrap();
    v.propose_delete("own").unwrap();
    let items = review_items(&v).unwrap();
    let get = |key: &str| items.iter().find(|i| i.key == key).unwrap_or_else(|| panic!("{key}"));

    let added = get("e2");
    assert_eq!((added.change, added.item_kind, added.title.as_str()), ("added", "event", "Lunch"));
    assert!(added.time_before.is_none());
    assert_eq!(added.time_after, Some(("2031-01-07T12:00:00Z".into(), "2031-01-07T13:00:00Z".into())));
    assert!(added.fields.iter().all(|f| f.before.is_empty()));

    let modified = get("e1");
    assert_eq!(modified.change, "modified");
    assert_eq!(modified.time_before, Some(("2031-01-07T09:00:00Z".into(), "2031-01-07T10:00:00Z".into())));
    assert_eq!(modified.time_after, Some(("2031-01-07T11:00:00Z".into(), "2031-01-07T12:00:00Z".into())));
    assert!(!modified.fields.is_empty());

    let declined = get("g");
    assert_eq!((declined.change, declined.native), ("deleted", Some("decline")));
    assert!(declined.time_after.is_none());
    assert_eq!((get("own").change, get("own").native), ("deleted", Some("delete")));
}

#[test]
fn the_review_says_what_approving_would_bring_back() {
    let (_dir, mut v) = temp_vault("review-back");
    for uid in ["changed", "removed", "there"] {
        put(&mut v, Item::Event(event(uid, "Dentist", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z")));
    }
    for uid in ["changed", "there"] {
        v.propose_update(&Item::Event(event(uid, "Dentist", "2031-01-07T11:00:00Z", "2031-01-07T12:00:00Z"))).unwrap();
    }
    v.propose_delete("removed").unwrap();
    let mut native = event("native", "Dentist", "2031-01-07T09:00:00Z", "2031-01-07T10:00:00Z");
    native.origin = Origin::Google;
    put(&mut v, Item::Event(native.clone()));
    native.location = "Main Street".into();
    v.propose_update(&Item::Event(native)).unwrap();
    // What a sync notes that finds them deleted; `sync.rs` of the core tests that.
    v.set_meta("sync.deleted_elsewhere", b"changed\nnative\nremoved").unwrap();
    let items = review_items(&v).unwrap();
    let mut gone: Vec<_> = items.iter().map(|i| (i.key.as_str(), i.gone)).collect();
    gone.sort();
    let want = [("changed", Some("returns")), ("native", Some("stays")), ("removed", None), ("there", None)];
    assert_eq!(gone, want, "a deletion that waits brings nothing back, and nobody but the provider a native event");
}

#[test]
fn further_calendars_are_saved_checked_and_details_need_a_confirmation() {
    let (_dir, mut v) = temp_vault("also");
    v.update_account(Account::WORK, Some("Work"), None).unwrap();
    let mut j = event_json("Lunch", "2026-11-02T12:00:00Z", "2026-11-02T13:00:00Z");
    j["also"] = json!([
        { "account": "work", "details": true },
        { "account": "private", "details": true },
    ]);
    // Without the confirmation, details at a provider are refused.
    let dto: EventDto = serde_json::from_value(j.clone()).unwrap();
    let (span, occurrence) = check_event(&dto).unwrap();
    assert!(store_event(&mut v, dto, span, occurrence, false, None).is_err());
    let uid = save_event_in(&mut v, j.clone(), None).unwrap();
    let e = stored_event(&v, &uid);
    assert_eq!(e.also, vec![(Account::WORK, Visibility::Details)], "the home calendar is not a further one");
    assert!(e.encrypt, "the home calendar keeps it encrypted");

    // Read back for the editor, then switched to busy: no confirmation needed.
    let back = event_dto(&v, &uid, None).unwrap();
    assert_eq!((back.also.len(), back.also[0].account.as_str(), back.also[0].details), (1, "work", true));
    let mut busy = j.clone();
    busy["uid"] = json!(uid);
    busy["also"] = json!([{ "account": "work", "details": false }]);
    let dto: EventDto = serde_json::from_value(busy).unwrap();
    let (span, occurrence) = check_event(&dto).unwrap();
    store_event(&mut v, dto, span, occurrence, false, None).unwrap();
    assert_eq!(stored_event(&v, &uid).also, vec![(Account::WORK, Visibility::Busy)]);

    // Unknown calendars are refused.
    j["also"] = json!([{ "account": "nowhere", "details": false }]);
    assert!(save_event_in(&mut v, j, None).is_err());
}

#[test]
fn guests_are_saved_checked_and_suggested_from_the_calendar_and_address_book() {
    let (_dir, mut v) = temp_vault("guests");
    let mut j = event_json("Dinner", "2026-11-02T18:00:00Z", "2026-11-02T20:00:00Z");
    j["attendees"] = json!([
        { "address": "Kim.Lee@Example.org", "name": " Kim Lee ", "status": "", "resource": false, "optional": false },
        { "address": "mailto:kim.lee@example.org", "name": "", "status": "", "resource": false, "optional": false },
        { "address": "lou@example.org", "name": "", "status": "", "resource": false, "optional": true },
    ]);
    let uid = save_event_in(&mut v, j.clone(), None).unwrap();
    let e = stored_event(&v, &uid);
    let got: Vec<(&str, &str, bool)> =
        e.attendees.iter().map(|a| (a.address.as_str(), a.name.as_str(), a.optional)).collect();
    assert_eq!(got, vec![("mailto:kim.lee@example.org", "Kim Lee", false), ("mailto:lou@example.org", "", true)]);
    assert!(e.encrypt, "a guest list alone sends nothing anywhere");

    j["attendees"] =
        json!([{ "address": "not an address", "name": "", "status": "", "resource": false, "optional": false }]);
    assert!(save_event_in(&mut v, j, None).is_err());

    // Suggestions: the guest from the calendar first, then the address book.
    v.save_contacts(
        Account::PRIVATE,
        &[kaboome_core::people::Contact { email: "kira@x.de".into(), name: "Kira".into() }],
    )
    .unwrap();
    let found: Vec<String> = people_for(&v, "ki").unwrap().into_iter().map(|p| p.email).collect();
    assert_eq!(found, vec!["kim.lee@example.org".to_owned(), "kira@x.de".to_owned()]);
    let typed = people_for(&v, "new@z.org").unwrap();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].source, kaboome_core::people::Source::Typed);
}

#[test]
fn someone_whose_calendar_is_connected_can_be_a_guest_but_not_the_user() {
    let (_dir, mut v) = temp_vault("connected-guest");
    let add = |name: &str| v.add_account(name, kaboome_core::accounts::Provider::Google).unwrap();
    // A partner's calendar, and a second one of the user's own login.
    let (kim, sports) = (add("Kim"), add("Sports"));
    for (account, email) in [(Account::PRIVATE, "Me@x.org"), (kim, "Kim@x.org"), (sports, "me@x.org")] {
        std::fs::write(kaboome_google::device::token_path(&v, account), "t").unwrap();
        v.set_meta(&format!("login.email.{account}"), email.as_bytes()).unwrap();
    }
    let found: Vec<_> = people_for(&v, "").unwrap().into_iter().map(|p| (p.email, p.source)).collect();
    assert_eq!(found, vec![("kim@x.org".to_owned(), kaboome_core::people::Source::Connected)]);
    assert_eq!(people_for(&v, "kim@x.org").unwrap().len(), 1);
    assert!(people_for(&v, "me@x.org").unwrap().is_empty());

    // Known from an event: found by name.
    let mut j = event_json("Lunch", "2026-11-02T12:00:00Z", "2026-11-02T13:00:00Z");
    j["attendees"] =
        json!([{ "address": "kim@x.org", "name": "Kim Lee", "status": "", "resource": false, "optional": false }]);
    save_event_in(&mut v, j, None).unwrap();
    let found: Vec<_> = people_for(&v, "lee").unwrap().into_iter().map(|p| (p.email, p.name)).collect();
    assert_eq!(found, vec![("kim@x.org".to_owned(), "Kim Lee".to_owned())]);

    // The login of a group's calendar is the user's own.
    v.set_meta("login.email.sports", b"me.too@x.org").unwrap();
    assert_eq!(people_for(&v, "too").unwrap().len(), 1, "could be a partner's");
    v.set_group_key(sports, Some("sealed".into())).unwrap();
    assert!(people_for(&v, "too").unwrap().is_empty());

    // Without a login for the private calendar, nobody knows whose the others are.
    v.set_meta("login.email.private", b"").unwrap();
    assert!(people_for(&v, "").unwrap().is_empty());
}

#[test]
fn an_invitation_needs_guests_no_repetition_and_a_confirmation() {
    let (_dir, mut v) = temp_vault("invite");
    let mut j = event_json("Dinner", "2026-11-02T18:00:00Z", "2026-11-02T20:00:00Z");
    j["invite"] = json!("open");
    assert!(save_event_in(&mut v, j.clone(), None).is_err(), "no guests");
    j["attendees"] =
        json!([{ "address": "kim@x.org", "name": "", "status": "", "resource": false, "optional": false }]);
    j["repeat"] = json!("FREQ=WEEKLY");
    assert!(save_event_in(&mut v, j.clone(), None).is_err(), "recurring");
    j["repeat"] = json!("");
    let dto: EventDto = serde_json::from_value(j.clone()).unwrap();
    let (span, occurrence) = check_event(&dto).unwrap();
    assert!(store_event(&mut v, dto, span, occurrence, false, None).is_err(), "the provider reads it: confirm first");
    let uid = save_event_in(&mut v, j, None).unwrap();
    assert_eq!(stored_event(&v, &uid).invite, Invite::Open);
    assert_eq!(event_dto(&v, &uid, None).unwrap().invite, "open");
}

#[test]
fn guests_in_a_group_must_be_members_and_get_their_tags() {
    let (_dir, mut v) = temp_vault("group-guests");
    let g = Account::new("family").unwrap();
    v.update_account(g, Some("Family"), None).unwrap();
    v.set_group_key(g, Some("sealed".into())).unwrap();
    v.set_meta("member", b"me-tag").unwrap();
    let mut j = event_json("Cinema", "2026-11-02T18:00:00Z", "2026-11-02T20:00:00Z");
    j["account"] = json!("family");
    j["attendees"] =
        json!([{ "address": "sam@y.org", "name": "", "status": "", "resource": false, "optional": false }]);
    assert!(save_event_in(&mut v, j.clone(), None).is_err(), "Sam is no known member yet");
    let sam = kaboome_core::vault::Member { tag: "sam-tag".into(), email: "sam@y.org".into(), name: String::new() };
    v.set_member(g, "x", &sam).unwrap();
    let uid = save_event_in(&mut v, j, None).unwrap();
    let e = stored_event(&v, &uid);
    assert_eq!((e.host.as_deref(), e.attendees[0].tag.as_str()), (Some("me-tag"), "sam-tag"));
    assert!(answer(&v, &uid, "ACCEPTED").is_err(), "the host does not answer their own event");
}

/// A folder with the group "family" (Sam is a member, this person is `me-tag`).
fn group_vault(name: &str) -> (TempDir, Vault) {
    let (dir, mut v) = temp_vault(name);
    let g = Account::new("family").unwrap();
    v.update_account(g, Some("Family"), None).unwrap();
    v.set_group_key(g, Some("sealed".into())).unwrap();
    v.set_meta("member", b"me-tag").unwrap();
    let sam = kaboome_core::vault::Member { tag: "sam-tag".into(), email: "sam@y.org".into(), name: String::new() };
    v.set_member(g, "x", &sam).unwrap();
    v.replan(Timestamp::now()).unwrap();
    (dir, v)
}

fn group_event_json(title: &str) -> serde_json::Value {
    let mut j = event_json(title, "2031-01-07T18:00:00Z", "2031-01-07T20:00:00Z");
    j["account"] = json!("family");
    j["attendees"] =
        json!([{ "address": "sam@y.org", "name": "", "status": "", "resource": false, "optional": false }]);
    j
}

#[test]
fn removing_the_last_guest_does_not_show_a_group_event_to_everyone() {
    let (_dir, mut v) = group_vault("last-guest");
    let mut j = group_event_json("Surprise party");
    let uid = save_event_in(&mut v, j.clone(), None).unwrap();
    assert!(event_dto(&v, &uid, None).unwrap().hosted);
    (j["uid"], j["attendees"]) = (json!(uid), json!([]));
    save_event_in(&mut v, j.clone(), None).unwrap();
    let e = stored_event(&v, &uid);
    assert_eq!(e.host.as_deref(), Some("me-tag"));
    assert!(e.concerns("me-tag") && !e.concerns("sam-tag") && !e.concerns("kai-tag"), "only the host sees it");
    // The whole group only when chosen.
    j["whole_group"] = json!(true);
    save_event_in(&mut v, j, None).unwrap();
    let e = stored_event(&v, &uid);
    assert!(e.host.is_none() && e.concerns("kai-tag"));
}

#[test]
fn a_changed_occurrence_of_a_group_series_still_reaches_its_guests() {
    let (_dir, mut v) = group_vault("group-occurrence");
    let mut j = group_event_json("Choir");
    j["repeat"] = json!("FREQ=WEEKLY");
    let series = save_event_in(&mut v, j.clone(), None).unwrap();
    (j["uid"], j["title"]) = (json!(series), json!("Choir, other room"));
    (j["start"], j["end"]) = (json!("2031-01-14T18:00:00Z"), json!("2031-01-14T20:00:00Z"));
    j["occurrence"] = json!("2031-01-14T18:00:00Z");
    // Someone who is no member is refused, and the series stays whole.
    let mut stranger = j.clone();
    stranger["attendees"][0]["address"] = json!("eve@z.org");
    assert!(save_event_in(&mut v, stranger, Some(true)).is_err());
    assert!(stored_event(&v, &series).exdates.is_empty());

    let one = save_event_in(&mut v, j, Some(true)).unwrap();
    assert_ne!(one, series);
    let e = stored_event(&v, &one);
    assert_eq!((e.host.as_deref(), e.attendees[0].tag.as_str()), (Some("me-tag"), "sam-tag"));
    assert!(e.concerns("sam-tag") && !e.concerns("kai-tag"));
}

#[test]
fn a_guest_cannot_move_a_group_event() {
    let (_dir, mut v) = group_vault("group-move");
    let uid = save_event_in(&mut v, group_event_json("Cinema"), None).unwrap();
    let (from, to) = (ts("2031-01-06T00:00:00Z"), ts("2031-01-09T00:00:00Z"));
    let editable =
        |v: &Vault| calendar_items(v, from, to, from).unwrap().iter().find(|i| i.uid == uid).unwrap().editable;
    assert!(editable(&v), "the host drags it");
    // The same event as Sam's device has it.
    v.set_meta("member", b"sam-tag").unwrap();
    assert!(!editable(&v), "dragging is not offered");
    let err = move_entry(&mut v, &uid, ts("2031-01-07T10:00:00Z"), ts("2031-01-07T12:00:00Z"), None).unwrap_err();
    assert_eq!(err, t!("sync.notHost"));
    assert_eq!(stored_event(&v, &uid).start, ts("2031-01-07T18:00:00Z"));
}

#[test]
fn a_guest_suggests_only_title_time_place_and_notes() {
    let (_dir, mut v) = group_vault("group-suggest");
    let mut j = group_event_json("Choir");
    j["repeat"] = json!("FREQ=WEEKLY");
    let uid = save_event_in(&mut v, j.clone(), None).unwrap();
    let before = stored_event(&v, &uid);
    // The same event as Sam's device has it, opened at its second occurrence.
    v.set_meta("member", b"sam-tag").unwrap();
    (j["uid"], j["title"], j["location"]) = (json!(uid), json!("Choir, new room"), json!("Town hall"));
    (j["start"], j["end"]) = (json!("2031-01-14T19:00:00Z"), json!("2031-01-14T20:30:00Z"));
    j["occurrence"] = json!("2031-01-14T18:00:00Z");
    // None of these are a guest's to change.
    (j["account"], j["encrypt"], j["repeat"]) = (json!("private"), json!(false), json!(""));
    j["attendees"] = json!([]);
    save_event_in(&mut v, j, None).unwrap();
    let e = stored_event(&v, &uid);
    assert_eq!((e.summary.as_str(), e.location.as_str()), ("Choir, new room", "Town hall"));
    assert_eq!((e.start, e.end), (ts("2031-01-07T19:00:00Z"), ts("2031-01-07T20:30:00Z")));
    let same = |e: &Event| (e.account, e.encrypt, e.rrule.clone(), e.attendees.clone(), e.host.clone());
    assert_eq!(same(&e), same(&before));
}

#[test]
fn working_hours_are_one_setting_that_bounds_focus_time() {
    let (_dir, mut v) = temp_vault("focus-hours");
    // Monday morning, before work.
    let now = ts("2031-01-06T05:00:00Z");
    let hours = |days: &[u8], from: &str, to: &str| {
        Some(FocusHoursDto { days: days.to_vec(), from: from.into(), to: to.into() })
    };
    assert_eq!(stored_focus_hours(&mut v).unwrap(), None, "off by default");
    store_focus_hours(&mut v, None, now).unwrap();

    let task = store_task(&mut v, task_from(task_json("Report")).unwrap(), false).unwrap();
    v.commit_task(&task, Some("2031-01-06".parse().unwrap()), None, now).unwrap();
    store_focus_hours(&mut v, hours(&[0, 1, 2, 3, 4], "09:00", "17:00"), now).unwrap();
    assert_eq!(stored_focus_hours(&mut v).unwrap(), hours(&[0, 1, 2, 3, 4], "09:00", "17:00"));
    let blocks = |v: &Vault| -> Vec<(Timestamp, Timestamp)> {
        let snap = v.snapshot_shared().unwrap();
        snap.values().filter_map(|i| if let Item::Block(b) = i { Some((b.start, b.end)) } else { None }).collect()
    };
    // Berlin is an hour ahead of UTC in winter.
    assert!(!blocks(&v).is_empty());
    assert!(blocks(&v).iter().all(|(s, e)| *s >= ts("2031-01-06T08:00:00Z") && *e <= ts("2031-01-06T16:00:00Z")));

    // It is no entry of the calendar, the list of states or the search.
    assert!(state_dtos(&v, now).unwrap().is_empty());
    let words = [t!("app.focusHours").split(' ').next().unwrap().to_lowercase()];
    assert!(find_events(&v, &words, now).unwrap().is_empty());

    // Changing keeps the one record; turning it off and on again works.
    store_focus_hours(&mut v, hours(&[5], "10:00", "24:00"), now).unwrap();
    assert_eq!(stored_focus_hours(&mut v).unwrap(), hours(&[5], "10:00", "24:00"));
    store_focus_hours(&mut v, None, now).unwrap();
    assert_eq!(stored_focus_hours(&mut v).unwrap(), None);
    store_focus_hours(&mut v, hours(&[0], "08:00", "09:00"), now).unwrap();
    assert_eq!(stored_focus_hours(&mut v).unwrap(), hours(&[0], "08:00", "09:00"));

    // Nights: set, with other days, and off and on again.
    for days in [&[0][..], &[0, 1, 2]] {
        store_focus_hours(&mut v, hours(days, "22:00", "06:00"), now).unwrap();
        assert_eq!(stored_focus_hours(&mut v).unwrap(), hours(days, "22:00", "06:00"));
    }
    assert!(blocks(&v).iter().all(|(s, e)| *s >= ts("2031-01-06T21:00:00Z") && *e <= ts("2031-01-07T05:00:00Z")));
    store_focus_hours(&mut v, None, now).unwrap();
    store_focus_hours(&mut v, hours(&[0], "22:00", "06:00"), now).unwrap();
    store_focus_hours(&mut v, hours(&[0], "22:00", "00:00"), now).unwrap();
    assert_eq!(stored_focus_hours(&mut v).unwrap(), hours(&[0], "22:00", "24:00"));

    for bad in [
        hours(&[], "09:00", "17:00"),
        hours(&[0], "09:00", "09:00"),
        hours(&[0], "9", "17:00"),
        hours(&[0], "09:00", "24:30"),
    ] {
        assert_eq!(store_focus_hours(&mut v, bad, now).unwrap_err(), t!("app.badHours"));
    }
}

#[test]
fn free_time_outside_the_working_hours_does_not_call_for_work() {
    let (_dir, mut v) = temp_vault("focus-hours-alarm");
    store_task(&mut v, task_from(task_json("Report")).unwrap(), false).unwrap();
    let evening = ts("2031-01-06T19:00:00Z");
    assert!(v.free_window(evening).unwrap().is_some(), "without hours any free time counts");
    let hours = FocusHoursDto { days: vec![0, 1, 2, 3, 4], from: "09:00".into(), to: "17:00".into() };
    store_focus_hours(&mut v, Some(hours), evening).unwrap();
    assert!(v.free_window(evening).unwrap().is_none());
    let (_, until) = v.free_window(ts("2031-01-07T10:00:00Z")).unwrap().expect("in the hours it does");
    assert_eq!(until, Some(ts("2031-01-07T16:00:00Z")), "and ends with them");

    let night = FocusHoursDto { days: vec![0], from: "22:00".into(), to: "06:00".into() };
    store_focus_hours(&mut v, Some(night), evening).unwrap();
    let shown = stored_focus_hours(&mut v).unwrap().unwrap();
    assert_eq!((shown.from.as_str(), shown.to.as_str()), ("22:00", "06:00"));
    assert!(v.free_window(evening).unwrap().is_none(), "not yet");
    let (from, until) = v.free_window(ts("2031-01-07T01:00:00Z")).unwrap().expect("the night goes on after midnight");
    assert_eq!((from, until), (ts("2031-01-06T21:00:00Z"), Some(ts("2031-01-07T05:00:00Z"))));
}

#[test]
fn planner_settings_change_the_plan_and_are_checked() {
    let (_dir, mut v) = temp_vault("planner");
    let now = ts("2031-01-06T05:00:00Z");
    let mut json = task_json("Report");
    json["duration_min"] = json!(240);
    let task = store_task(&mut v, task_from(json).unwrap(), false).unwrap();
    v.commit_task(&task, Some("2031-01-06".parse().unwrap()), None, now).unwrap();
    let blocks = |v: &Vault| -> Vec<(Timestamp, Timestamp)> {
        let snap = v.snapshot_shared().unwrap();
        let mut b: Vec<_> =
            snap.values().filter_map(|i| if let Item::Block(b) = i { Some((b.start, b.end)) } else { None }).collect();
        b.sort();
        b
    };
    let gap = |b: &[(Timestamp, Timestamp)]| b[1].0.duration_since(b[0].1).as_mins();
    assert_eq!(gap(&blocks(&v)), 15, "the default");

    let p = v.planner().unwrap();
    store_planner(&mut v, &p, &Planner { focus_break_mins: 30, focus_max_mins: 60, ..p }, now).unwrap();
    assert_eq!(blocks(&v).len(), 4, "{:?}", blocks(&v));
    assert!(blocks(&v).windows(2).all(|w| gap(w) >= 30), "{:?}", blocks(&v));

    let bad = Planner { focus_min_mins: 120, focus_max_mins: 60, ..p };
    assert_eq!(store_planner(&mut v, &p, &bad, now).unwrap_err(), t!("vault.badPlanner"));
    assert_eq!(v.planner().unwrap().focus_max_mins, 60, "unchanged");
    // A page that still shows the first values changes only what the user chose there.
    store_planner(&mut v, &p, &Planner { free_window_mins: 60, ..p }, now).unwrap();
    let want = Planner { focus_break_mins: 30, focus_max_mins: 60, free_window_mins: 60, ..p };
    assert_eq!(v.planner().unwrap(), want);
}

#[test]
fn a_fixed_time_is_kept_by_the_editor_and_does_not_hold_the_user_back() {
    let (_dir, mut v) = temp_vault("fixed");
    let mut json = event_json("Dentist", "2031-01-07T13:00:00Z", "2031-01-07T14:00:00Z");
    json["repeat"] = json!("FREQ=WEEKLY");
    json["fixed"] = json!(true);
    let uid = save_event_in(&mut v, json.clone(), None).unwrap();
    assert!(event_dto(&v, &uid, None).unwrap().fixed);
    let day = |d: &str| ts(&format!("{d}T00:00:00Z"));
    let items = calendar_items(&v, day("2031-01-07"), day("2031-01-08"), day("2031-01-06")).unwrap();
    assert!(items[0].fixed);

    // The user moves one occurrence: it leaves the series and both keep the lock.
    let (s, e) = (ts("2031-01-14T15:00:00Z"), ts("2031-01-14T16:00:00Z"));
    move_entry(&mut v, &uid, s, e, Some(ts("2031-01-14T13:00:00Z"))).unwrap();
    let items = calendar_items(&v, day("2031-01-07"), day("2031-01-15"), day("2031-01-06")).unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.fixed));

    json["uid"] = json!(uid);
    json["fixed"] = json!(false);
    save_event_in(&mut v, json, None).unwrap();
    assert!(!stored_event(&v, &uid).fixed);
}

#[test]
fn a_habit_shows_its_week_and_leaves_the_list_once_the_goal_is_reached() {
    let (_dir, mut v) = temp_vault("goal");
    let mut j = task_json("Sport");
    j["repeat"] = json!("FREQ=DAILY");
    // Monday, 6 January 2031.
    (j["earliest"], j["due"]) = (json!("2031-01-06T07:00:00Z"), json!("2031-01-06T20:00:00Z"));
    let mut t = task_from_dto(serde_json::from_value(j).unwrap()).unwrap();
    t.goal = Some(2);
    let uid = t.uid.clone();
    v.put_synced(&Item::Task(t.clone()), "1.0.later").unwrap();
    let of = |day: &str| habits::occurrence_uid(&uid, format!("2031-01-{day}T07:00:00Z").parse().unwrap());
    let rows = |v: &Vault, now: &str| -> Vec<(String, u8, bool)> {
        let rows = task_rows(v, now.parse().unwrap()).unwrap();
        rows.into_iter().map(|r| (r.work_uid, r.goal.unwrap().progress.done, r.goal.unwrap().this_week)).collect()
    };
    v.set_task_done(&of("06"), true).unwrap();
    assert_eq!(rows(&v, "2031-01-07T10:00:00Z"), [(of("07"), 1, true), (of("08"), 1, true)]);
    v.set_task_done(&of("07"), true).unwrap();
    assert_eq!(rows(&v, "2031-01-08T10:00:00Z"), [(of("13"), 0, false)], "back next Monday");

    // The dialog carries the goal: saving another title keeps it.
    let mut dto = serde_json::to_value(&task_rows(&v, "2031-01-07T10:00:00Z".parse().unwrap()).unwrap()[0]).unwrap();
    assert_eq!(dto["goal_days"], 2);
    dto["title"] = json!("Swimming");
    let save = |v: &mut Vault, dto: &serde_json::Value| {
        store_task(v, task_from_dto(serde_json::from_value(dto.clone()).unwrap()).unwrap(), false)
    };
    save(&mut v, &dto).unwrap();
    let goal = |v: &Vault| match v.snapshot_shared().unwrap().get(&uid) {
        Some(Item::Task(t)) => t.goal,
        _ => panic!("the task is gone"),
    };
    assert_eq!(goal(&v), Some(2));
    // On as many days as the rule has, or more, is every time. No number of days: refused.
    for (rule, days, want) in [
        ("FREQ=DAILY", 5, Some(5)),
        ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", 5, None),
        ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", 4, Some(4)),
        ("FREQ=WEEKLY", 1, None),
    ] {
        (dto["repeat"], dto["goal_days"]) = (json!(rule), json!(days));
        save(&mut v, &dto).unwrap();
        assert_eq!(goal(&v), want, "{rule} {days}");
    }
    (dto["repeat"], dto["goal_days"]) = (json!("FREQ=DAILY"), json!(0));
    assert!(save(&mut v, &dto).is_err());
    (dto["repeat"], dto["goal_days"]) = (json!(null), json!(3));
    save(&mut v, &dto).unwrap();
    assert_eq!(goal(&v), None, "without a rule there is none");
}

/// Details confirmed on another device, for another calendar: the editor learns of it,
/// saving something else confirms nothing, and the answer to the note does.
#[test]
fn details_not_confirmed_for_this_devices_calendar_are_asked_about() {
    let (_dir, mut v) = temp_vault("unconfirmed");
    v.set_meta("google", b"mock:").unwrap();
    let start = Timestamp::now() + jiff::SignedDuration::from_hours(48);
    let end = start + jiff::SignedDuration::from_hours(1);
    let mut value = event_json("Dinner", &start.to_string(), &end.to_string());
    value["encrypt"] = json!(false);
    let uid = save_event_in(&mut v, value.clone(), None).unwrap();
    assert!(event_dto(&v, &uid, None).unwrap().unconfirmed.is_empty(), "confirmed in the editor");

    // From now on this device uses another calendar.
    v.set_meta("login.calendar.private", b"other").unwrap();
    assert_eq!(event_dto(&v, &uid, None).unwrap().unconfirmed, ["private"]);
    (value["uid"], value["title"]) = (json!(uid), json!("Late dinner"));
    let dto: EventDto = serde_json::from_value(value).unwrap();
    let (span, occurrence) = check_event(&dto).unwrap();
    store_event(&mut v, dto, span, occurrence, false, None).unwrap();
    assert_eq!(stored_event(&v, &uid).summary, "Late dinner");
    let open = v.to_confirm(Timestamp::now()).unwrap();
    assert_eq!((open.len(), &open[0].1), (1, &vec![Account::PRIVATE]));
    v.confirm_details(&uid, &open[0].1).unwrap();
    assert!(event_dto(&v, &uid, None).unwrap().unconfirmed.is_empty());
    // Back at the first calendar: that release still stands.
    v.set_meta("login.calendar.private", b"primary").unwrap();
    assert!(event_dto(&v, &uid, None).unwrap().unconfirmed.is_empty());
}

/// The buttons of a routine's row (start, done, log) and "I did work on this" send the
/// row's `work_uid`: one day is done, the routine goes on (#246).
#[test]
fn the_rows_of_a_routine_act_on_their_day() {
    let start: Timestamp = "2031-01-06T07:00:00Z".parse().unwrap();
    let at = |h: i64| start + jiff::SignedDuration::from_hours(h);
    for way in ["done", "start and done", "log"] {
        let (_dir, mut v) = temp_vault("routine-row");
        let mut j = task_json("Sport");
        j["repeat"] = json!("FREQ=DAILY");
        (j["earliest"], j["due"]) = (json!(start.to_string()), json!(at(13).to_string()));
        let t = task_from_dto(serde_json::from_value(j).unwrap()).unwrap();
        v.save_user_item(&Item::Task(t.clone()), false).unwrap();
        let row = task_rows(&v, at(1)).unwrap().remove(0);
        assert_eq!(row.work_uid, habits::occurrence_uid(&t.uid, start), "{way}");
        match way {
            "log" => drop(v.log_work(&row.work_uid, at(1), at(2), true, at(3)).unwrap()),
            _ => {
                if way != "done" {
                    v.start_work(&row.work_uid, at(1)).unwrap();
                }
                v.finish_task(&row.work_uid, None, at(2)).unwrap();
            }
        }
        let Some(Item::Task(now)) = v.snapshot().unwrap().remove(&t.uid) else { panic!("{way}: gone") };
        assert_eq!((now.done, now.done_at), (false, vec![start]), "{way}");
        assert!(!task_rows(&v, at(3)).unwrap().is_empty(), "{way}: the next days stay in the list");
    }
}
