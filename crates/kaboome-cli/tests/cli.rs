//! Runs the built `kb` binary against throwaway folders with the mock Google.
//!
//! Every run gets `--dir` (or `KABOOME_DIR`) pointing into a temp folder, a fake
//! `HOME` inside it, and no `KABOOME_DIR` from the environment, so the user's
//! real Kaboome folder and app settings are never touched. No network: the
//! mock Google is a file in the temp folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use jiff::{SignedDuration, Timestamp};
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::google::{Cal, CalendarApi, MockGoogle, RemoteEvent};
use kaboome_core::model::{Account, Item, Origin, Task};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

struct World {
    root: PathBuf,
}

/// What one `kb` run printed.
struct Run {
    ok: bool,
    out: String,
    err: String,
}

impl World {
    /// An empty temp folder, not yet a Kaboome folder.
    fn empty(name: &str) -> World {
        let mut b = [0u8; 8];
        AwsLc.random(&mut b).unwrap();
        let root = std::env::temp_dir().join(format!("kaboome-cli-it-{name}-{}", data_encoding::HEXLOWER.encode(&b)));
        fs::create_dir_all(root.join("home")).unwrap();
        World { root }
    }

    /// A Kaboome folder created by `kb init` with the mock Google.
    fn new(name: &str) -> World {
        let w = World::empty(name);
        let r = w.kb(&["init", "--mock-google", w.google().to_str().unwrap()]);
        assert!(r.ok, "init failed: {}", r.err);
        w
    }

    fn dir(&self) -> PathBuf {
        self.root.join("vault")
    }

    fn google(&self) -> PathBuf {
        self.root.join("google.cbor")
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// The command with a clean, sandboxed environment and no folder chosen yet.
    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kb"));
        c.env_remove("KABOOME_DIR")
            .env("KABOOME_LANG", "en")
            .env("HOME", self.home())
            .current_dir(&self.root)
            .stdin(Stdio::null());
        c
    }

    fn kb(&self, args: &[&str]) -> Run {
        let mut c = self.command();
        c.arg("--dir").arg(self.dir()).args(args);
        self.run(c)
    }

    fn run(&self, mut c: Command) -> Run {
        let Output { status, stdout, stderr } = c.output().unwrap();
        // The CLI must never write anything below HOME (app settings, `vault-dir`, …).
        let leaked: Vec<_> = fs::read_dir(self.home()).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(leaked.is_empty(), "kb wrote below HOME: {leaked:?}");
        Run { ok: status.success(), out: String::from_utf8(stdout).unwrap(), err: String::from_utf8(stderr).unwrap() }
    }

    /// Runs and expects success, returning stdout.
    fn ok(&self, args: &[&str]) -> String {
        let r = self.kb(args);
        assert!(r.ok, "kb {args:?} failed:\n{}\n{}", r.out, r.err);
        r.out
    }

    /// Runs and expects failure, returning stderr.
    fn fails(&self, args: &[&str]) -> String {
        let r = self.kb(args);
        assert!(!r.ok, "kb {args:?} should fail but printed:\n{}", r.out);
        r.err
    }

    fn vault(&self) -> Vault {
        Vault::open(&self.dir()).unwrap()
    }

    /// Approves everything pending, as the human would in a terminal.
    fn approve_all(&self) {
        let mut v = self.vault();
        let keys: Vec<String> = v.review().unwrap().iter().map(|c| c.key().to_owned()).collect();
        v.approve(&keys, true).unwrap();
    }

    /// `kb task add …`, returning the new task's UID.
    fn add_task(&self, args: &[&str]) -> String {
        let out = self.ok(&[&["task", "add"], args].concat());
        uid_from_created(&out)
    }

    fn task_file(&self, uid: &str) -> PathBuf {
        self.dir().join(format!("data/tasks/{uid}.ics"))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The UID in "Created: data/tasks/<uid>.ics  (pending …)".
fn uid_from_created(out: &str) -> String {
    let path = out.split_whitespace().nth(1).unwrap_or_else(|| panic!("unexpected output: {out}"));
    Path::new(path).file_stem().unwrap().to_str().unwrap().to_owned()
}

fn blank_task(summary: &str) -> Task {
    Task {
        uid: Vault::new_uid(&AwsLc).unwrap(),
        account: Account::PRIVATE,
        summary: summary.into(),
        description: String::new(),
        priority: 0,
        duration: SignedDuration::from_hours(1),
        earliest: None,
        due: None,
        day: None,
        block: None,
        category: String::new(),
        by: None,
        done: false,
        encrypt: true,
        rrule: None,
        goal: None,
        done_at: vec![],
        moved: vec![],
        ticks: vec![],
    }
}

// ── Basics ──────────────────────────────────────────────────────────────────

#[test]
fn without_a_command_the_help_is_printed() {
    let w = World::empty("help");
    for args in [&[][..], &["--help"], &["-h"]] {
        let r = w.run({
            let mut c = w.command();
            c.args(args);
            c
        });
        assert!(r.ok);
        assert!(r.out.starts_with("kb – Kaboome") && r.out.contains("Commands:"), "{}", r.out);
    }
}

#[test]
fn an_unknown_command_fails_with_a_hint() {
    let w = World::new("unknown");
    let err = w.fails(&["bogus"]);
    assert!(err.contains("unknown command") && err.contains("kb --help"), "{err}");
    assert!(w.fails(&["task", "bogus"]).contains("unknown command after kb task"));
    assert!(w.fails(&["account", "bogus"]).contains("unknown command after kb account"));
    assert!(w.fails(&["mock", "bogus"]).contains("unknown command after kb mock"));
    assert!(w.fails(&["key", "bogus"]).contains("unknown command: use kb key rotate"));
    assert!(w.fails(&["--bogus"]).contains("--bogus"));
}

#[test]
fn commands_outside_a_kaboome_folder_fail_cleanly() {
    let w = World::empty("no-folder");
    let err = w.fails(&["status"]);
    assert!(err.starts_with("Error: ") && err.contains("state.db"), "{err}");
    assert!(!w.dir().exists(), "status must not create the folder");
}

#[test]
fn init_creates_the_folder_with_a_key_and_shows_the_recovery_code() {
    let w = World::empty("init");
    let out = w.ok(&["init", "--mock-google", w.google().to_str().unwrap()]);
    assert!(out.contains("Kaboome folder created") && out.contains("Google: Mock in"), "{out}");
    assert!(out.contains("RECOVERY CODE"), "{out}");
    assert!(w.dir().join(".kaboome/state.db").is_file());
    assert!(w.dir().join(".kaboome/dev-keys").is_file());
    assert!(w.dir().join("data/AGENTS.md").is_file());
    assert!(w.dir().join("data/tasks").is_dir());

    let err = w.fails(&["init"]);
    assert!(err.contains("exists"), "a second init must not overwrite the folder: {err}");
}

#[test]
fn joining_with_a_broken_recovery_code_leaves_no_folder_behind() {
    let w = World::empty("join");
    let mut c = w.command();
    c.arg("--dir").arg(w.dir()).args(["init", "--join"]).stdin(Stdio::piped());
    // stdin is a pipe that is closed at once: an empty recovery code.
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(!w.dir().exists(), "the key is checked before the folder is created");
}

#[test]
fn the_folder_comes_from_kaboome_dir_or_the_current_directory() {
    let w = World::new("folder");
    w.add_task(&["From env", "--duration", "30m"]);

    // $KABOOME_DIR when there is no --dir.
    let mut c = w.command();
    c.env("KABOOME_DIR", w.dir()).arg("status");
    let r = w.run(c);
    assert!(r.ok && r.out.contains("From env"), "{}{}", r.out, r.err);

    // --dir wins over $KABOOME_DIR.
    let mut c = w.command();
    c.env("KABOOME_DIR", w.root.join("nowhere")).arg("--dir").arg(w.dir()).arg("status");
    assert!(w.run(c).out.contains("From env"));

    // Neither: the nearest parent of the current directory that is a Kaboome folder.
    let mut c = w.command();
    c.current_dir(w.dir().join("data/tasks")).arg("status");
    let r = w.run(c);
    assert!(r.ok && r.out.contains("From env"), "{}{}", r.out, r.err);
}

#[test]
fn running_kb_does_not_touch_the_real_app_folder() {
    // The desktop app remembers a custom folder in this file; the CLI must not write it.
    let real = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library/Application Support/dev.kaboome.desktop/vault-dir"));
    let before = real.as_ref().and_then(|p| fs::metadata(p).ok()).map(|m| m.modified().unwrap());
    let w = World::new("real-app");
    w.add_task(&["Hello", "--duration", "15m"]);
    w.ok(&["status"]);
    let after = real.as_ref().and_then(|p| fs::metadata(p).ok()).map(|m| m.modified().unwrap());
    assert_eq!(before, after);
}

// ── Tasks and the review ────────────────────────────────────────────────────

#[test]
fn task_add_writes_a_pending_task_with_the_given_fields() {
    let w = World::new("task-add");
    w.ok(&["account", "add", "Work"]);
    let uid = w.add_task(&[
        "Steuererklärung",
        "--duration",
        "1h30m",
        "--prio",
        "3",
        "--due",
        "2030-01-10T17:00",
        "--earliest",
        "2030-01-02T09:00",
        "--day",
        "2030-01-08",
        "--category",
        "  Admin ",
        "--account",
        "work",
    ]);
    let ics = fs::read_to_string(w.task_file(&uid)).unwrap();
    for line in [
        "SUMMARY:Steuererklärung",
        "PRIORITY:3",
        "X-KABOOME-DURATION:PT1H30M",
        "DUE:20300110T160000Z",
        "X-KABOOME-DAY;VALUE=DATE:20300108",
        "X-KABOOME-ACCOUNT:work",
        "X-KABOOME-ENCRYPT:TRUE",
    ] {
        assert!(ics.contains(line), "{line} missing in\n{ics}");
    }
    let Some(Item::Task(t)) = w.vault().current(&uid).unwrap() else { panic!("task not readable") };
    assert_eq!(t.category, "Admin", "category is trimmed");
    assert_eq!(t.earliest, Some("2030-01-02T08:00:00Z".parse().unwrap()));
    assert!(w.vault().snapshot().unwrap().is_empty(), "not approved yet");

    let status = w.ok(&["status"]);
    assert!(status.contains(&format!("+ NEW      {uid}  Steuererklärung")), "{status}");
    assert!(status.contains("1 pending change(s)"), "{status}");
    assert!(!status.contains("PLAIN TEXT"), "{status}");
}

#[test]
fn task_add_refuses_incomplete_or_wrong_input() {
    let w = World::new("task-add-bad");
    assert!(w.fails(&["task", "add", "--duration", "1h"]).contains("Title is missing"));
    assert!(w.fails(&["task", "add", "Title"]).contains("--duration is missing"));
    assert!(w.fails(&["task", "add", "Title", "--duration", "1x"]).contains("invalid duration"));
    for prio in ["0", "10", "high"] {
        assert!(w.fails(&["task", "add", "T", "--duration", "1h", "--prio", prio]).contains("--prio must be 1–9"));
    }
    assert!(w.fails(&["task", "add", "T", "--duration", "1h", "--account", "nobody"]).contains("unknown account"));
    assert!(w.fails(&["task", "add", "T", "--duration", "1h", "--due", "soon"]).contains("invalid time"));
    assert!(w.fails(&["task", "add", "T", "--duration", "1h", "--day", "soon"]).contains("date like"));
    w.fails(&["task", "add", "One", "Two", "--duration", "1h"]);
    assert!(w.ok(&["status"]).contains("No pending changes."), "nothing was written");
}

#[test]
fn a_plaintext_task_warns_before_approval() {
    let w = World::new("plaintext");
    let uid = w.add_task(&["Open secret", "--duration", "1h", "--plaintext"]);
    assert!(fs::read_to_string(w.task_file(&uid)).unwrap().contains("X-KABOOME-ENCRYPT:FALSE"));
    assert!(w.ok(&["status"]).contains("PLAIN TEXT (--allow-plaintext required)"));
}

#[test]
fn status_says_when_approving_brings_something_back() {
    let w = World::new("status-back");
    let uid = w.add_task(&["Tidy up", "--duration", "1h"]);
    w.approve_all();
    let v = w.vault();
    let Some(Item::Task(mut t)) = v.snapshot().unwrap().remove(&uid) else { panic!("no task") };
    t.summary = "Tidy up the cellar".into();
    v.propose_update(&Item::Task(t)).unwrap();
    let hint = "approving brings it back, rejecting keeps it deleted";
    assert!(!w.ok(&["status"]).contains(hint));
    // What a sync notes that finds it deleted.
    v.set_meta("sync.deleted_elsewhere", uid.as_bytes()).unwrap();
    assert!(w.ok(&["status"]).contains(hint));
}

#[test]
fn status_does_not_promise_to_bring_back_an_event_of_the_provider() {
    let w = World::new("status-native");
    fs::write(
        w.dir().join("data/calendars/private/dentist.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nBEGIN:VEVENT\r\nUID:dentist\r\nDTSTAMP:20310101T000000Z\r\n\
         DTSTART:20310107T090000Z\r\nDTEND:20310107T100000Z\r\nSUMMARY:Dentist\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    w.approve_all();
    let mut v = w.vault();
    let Some(Item::Event(mut e)) = v.snapshot().unwrap().remove("dentist") else { panic!("no event") };
    e.origin = Origin::Google;
    v.save_user_item(&Item::Event(e.clone()), true).unwrap();
    e.location = "Main Street".into();
    v.propose_update(&Item::Event(e)).unwrap();
    v.set_meta("sync.deleted_elsewhere", b"dentist").unwrap();
    let status = w.ok(&["status"]);
    assert!(status.contains("Kaboome cannot bring it back there: please reject"), "{status}");
    assert!(!status.contains("approving brings it back"), "{status}");
}

#[test]
fn approving_needs_a_terminal() {
    let w = World::new("approve");
    let uid = w.add_task(&["Wait for me", "--duration", "1h"]);
    let err = w.fails(&["approve", "--all"]);
    assert!(err.contains("only work interactively"), "{err}");
    assert!(w.fails(&["approve"]).contains("which change?"));
    assert!(w.vault().snapshot().unwrap().is_empty());
    assert!(w.task_file(&uid).exists(), "still pending");
}

#[test]
fn reject_discards_pending_changes() {
    let w = World::new("reject");
    let a = w.add_task(&["A", "--duration", "1h"]);
    let b = w.add_task(&["B", "--duration", "1h"]);
    assert!(w.fails(&["reject"]).contains("which change?"));
    assert!(w.fails(&["reject", "--allow-plaintext", &a]).contains("--allow-plaintext"));

    assert!(w.ok(&["reject", &a]).contains("1 change(s) discarded."));
    assert!(!w.task_file(&a).exists());
    assert!(w.task_file(&b).exists());
    assert!(w.ok(&["reject", "--all"]).contains("1 change(s) discarded."));
    assert!(w.ok(&["status"]).contains("No pending changes."));
}

#[test]
fn status_shows_changed_and_deleted_items() {
    let w = World::new("status");
    let uid = w.add_task(&["Original", "--duration", "1h"]);
    w.approve_all();
    let path = w.task_file(&uid);
    let ics = fs::read_to_string(&path).unwrap().replace("SUMMARY:Original", "SUMMARY:Renamed");
    fs::write(&path, ics).unwrap();
    let out = w.ok(&["status"]);
    assert!(out.contains(&format!("~ CHANGED  {uid}  Renamed")), "{out}");
    assert!(out.contains("Original  →  Renamed"), "{out}");

    fs::remove_file(&path).unwrap();
    let out = w.ok(&["status"]);
    assert!(out.contains(&format!("- DELETED  {uid}  Original")), "{out}");
}

#[test]
fn working_on_a_task_logs_time_and_finishing_keeps_it() {
    let w = World::new("work");
    let uid = w.add_task(&["Report", "--duration", "2h"]);
    w.approve_all();

    let out = w.ok(&["task", "commit", "rep", "2030-03-04"]);
    assert!(out.contains("📌 Report committed to 2030-03-04"), "{out}");
    let Some(Item::Task(t)) = w.vault().snapshot().unwrap().remove(&uid) else { panic!() };
    assert_eq!(t.day, Some("2030-03-04".parse().unwrap()));
    assert!(w.ok(&["task", "commit", &uid, "none"]).contains("Report is back in the list"));

    // Logged work has to be in the past.
    let out = w.ok(&["task", "log", "Report", "2026-03-04T09:00", "2026-03-04T10:15"]);
    assert!(out.contains("✅ Report: 1 h 15 min logged"), "{out}");
    let plan = w.ok(&["plan"]);
    assert!(plan.contains("09:00–10:15") && plan.contains("✅") && plan.contains("Report"), "{plan}");

    let out = w.ok(&["task", "start", "Report"]);
    assert!(out.contains("▶ Report running since"), "{out}");
    assert!(w.vault().running().unwrap().is_some());
    // Stopped right away: less than a minute does not count.
    assert!(w.ok(&["task", "stop"]).contains("Nothing was running"));
    assert!(w.vault().running().unwrap().is_none());

    let out = w.ok(&["task", "done", "Report"]);
    assert!(out.contains("✅ Report done, 1 h 15 min worked"), "{out}");
    assert!(w.fails(&["task", "start", "Report"]).contains("no open task"));
}

/// On a routine the commands mean one day: the others stay, the routine goes on (#246).
#[test]
fn task_commands_on_a_routine_act_on_one_day() {
    // Every day, all day long, for a week already: whatever the clock says, today is open.
    let now = Timestamp::now();
    let tz = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
    let day_start = |days: i64| {
        let day = (now + SignedDuration::from_hours(24 * days)).to_zoned_datetime(tz.clone()).date();
        kaboome_core::schedule::day_start(day, &tz)
    };
    for (i, args) in
        [&["task", "done", "Sport"][..], &["task", "start", "Sport"], &["task", "log", "Sport"]].iter().enumerate()
    {
        let w = World::new(&format!("routine-{i}"));
        let (first, today, yesterday) = (day_start(-7), day_start(0), day_start(-1));
        let t = Task {
            earliest: Some(first),
            due: Some(first + SignedDuration::from_hours(23)),
            rrule: Some("FREQ=DAILY".into()),
            ..blank_task("Sport")
        };
        let mut v = w.vault();
        v.save_user_item(&Item::Task(t.clone()), false).unwrap();
        drop(v);
        let mut want = today;
        let said;
        if i == 2 {
            let at = |h: i64| (yesterday + SignedDuration::from_hours(h)).to_string();
            said = w.ok(&[*args, &[at(9).as_str(), at(10).as_str(), "--done"][..]].concat());
            want = yesterday;
        } else {
            said = w.ok(args);
        }
        let day = want.to_zoned_datetime(tz.clone()).strftime("%a %Y-%m-%d").to_string();
        assert!(said.contains(&day), "says which day: {said}");
        let v = w.vault();
        let snap = v.snapshot().unwrap();
        let Some(Item::Task(now_t)) = snap.get(&t.uid) else { panic!("{args:?}: the routine is gone") };
        assert!(!now_t.done, "{args:?}: the routine goes on");
        if i == 1 {
            let r = v.running().unwrap().unwrap();
            assert_eq!(r.task_uid, Some(t.occurrence(want).uid), "started for today");
            assert!(now_t.done_at.is_empty());
        } else {
            // A day that is over leaves the series for an entry of its own.
            let kept =
                snap.values().any(|i| matches!(i, Item::Event(e) if e.uid.starts_with(&t.uid) && e.is_done_at(want)));
            assert!(now_t.done_at == [want] || kept, "{args:?}: {:?}", now_t.done_at);
        }
        assert!(w.ok(&["task", "start", "Sport"]).contains("Sport"), "still there");
    }
}

/// `kb` of 0.3.0 and older ended a routine that way. It comes back by its UID or by its file.
#[test]
fn a_routine_ended_by_mistake_can_be_brought_back() {
    let now = Timestamp::now();
    for by_file in [false, true] {
        let w = World::new(&format!("routine-back-{by_file}"));
        let start = now - SignedDuration::from_hours(24 * 7 + 1);
        let t = Task {
            earliest: Some(start),
            due: Some(start + SignedDuration::from_hours(23)),
            rrule: Some("FREQ=DAILY".into()),
            done: true,
            ..blank_task("Sport")
        };
        w.vault().save_user_item(&Item::Task(t.clone()), false).unwrap();
        w.ok(&["sync"]);
        assert!(w.fails(&["task", "start", "Sport"]).contains("no open task"));
        if by_file {
            let text = fs::read_to_string(w.task_file(&t.uid)).unwrap();
            assert!(text.contains("STATUS:COMPLETED"), "{text}");
            fs::write(w.task_file(&t.uid), text.replace("STATUS:COMPLETED", "STATUS:NEEDS-ACTION")).unwrap();
            w.approve_all();
        } else {
            w.ok(&["task", "start", &t.uid]);
            w.ok(&["task", "stop"]);
        }
        let Some(Item::Task(back)) = w.vault().snapshot().unwrap().remove(&t.uid) else { panic!("gone") };
        assert!(!back.done && back.is_recurring(), "by file: {by_file}");
        w.ok(&["task", "done", "Sport"]);
    }
}

#[test]
fn task_commands_refuse_unknown_tasks_and_bad_arguments() {
    let w = World::new("work-bad");
    w.add_task(&["Pending only", "--duration", "1h"]);
    assert!(w.fails(&["task", "done", "Pending"]).contains("no open task"));
    w.approve_all();
    assert!(w.fails(&["task", "commit", "Pending", "someday"]).contains("date like"));
    assert!(w.fails(&["task", "log", "Pending", "2030-01-01T10:00", "later"]).contains("invalid time"));
    assert!(
        w.fails(&["task", "log", "Pending", "2030-01-01T10:00", "2030-01-01T11:00", "--bogus"]).contains("--bogus")
    );
}

#[test]
fn schedule_reserves_focus_time_and_plan_shows_it() {
    let w = World::new("schedule");
    assert!(w.ok(&["plan"]).contains("No blocks scheduled."));
    w.add_task(&["Deep work", "--duration", "2h", "--day", "2030-06-04"]);
    w.approve_all();
    let out = w.ok(&["schedule", "--now", "2030-06-03T08:00"]);
    assert!(out.contains("Tuesday, 2030-06-04") && out.contains("Focus"), "{out}");
    let plan = w.ok(&["plan"]);
    assert!(plan.contains("Tuesday, 2030-06-04") && plan.contains("Focus"), "{plan}");
    let blocks = fs::read_dir(w.dir().join("data/blocks")).unwrap().count();
    assert!(blocks > 0, "the blocks are written to data/blocks");
    assert!(w.ok(&["status"]).contains("No pending changes."), "scheduling needs no review");
    assert!(w.fails(&["schedule", "--now", "soon"]).contains("invalid time"));
}

#[test]
fn schedule_names_tasks_with_a_deadline_but_no_day() {
    let w = World::new("notices");
    w.add_task(&["Taxes", "--duration", "1h", "--due", "2030-06-10T12:00"]);
    w.approve_all();
    let out = w.ok(&["schedule", "--now", "2030-06-03T08:00"]);
    assert!(out.contains("⚠ Taxes: has a deadline but no day"), "{out}");
}

#[test]
fn schedule_leaves_edited_blocks_alone_and_says_so() {
    let w = World::new("schedule-pending");
    let uid = w.add_task(&["Deep work", "--duration", "2h", "--day", "2030-06-04"]);
    w.approve_all();
    w.ok(&["schedule", "--now", "2030-06-03T08:00"]);
    // The task moves to another day, so its block would have to move too …
    let mut v = w.vault();
    let Some(Item::Task(mut t)) = v.current(&uid).unwrap() else { panic!() };
    t.day = Some("2030-06-05".parse().unwrap());
    v.propose_update(&Item::Task(t)).unwrap();
    v.approve(std::slice::from_ref(&uid), false).unwrap();
    // … but the human has edited the block file and not approved that yet.
    let block = fs::read_dir(w.dir().join("data/blocks")).unwrap().next().unwrap().unwrap().path();
    let ics = fs::read_to_string(&block).unwrap();
    let summary = ics.lines().find(|l| l.starts_with("SUMMARY:")).unwrap().to_owned();
    fs::write(&block, ics.replace(&summary, "SUMMARY:Mine now")).unwrap();
    let out = w.ok(&["schedule", "--now", "2030-06-03T08:00"]);
    assert!(out.contains("Not touched because data/ still has unreviewed changes"), "{out}");
    assert!(fs::read_to_string(&block).unwrap().contains("SUMMARY:Mine now"), "the edit is kept");
}

// ── For AI harnesses ────────────────────────────────────────────────────────

#[test]
fn check_reports_valid_files_and_fails_on_broken_ones() {
    let w = World::new("check");
    assert!(w.ok(&["check"]).contains("No new or changed files in data/."));
    let uid = w.add_task(&["Fine", "--duration", "1h"]);
    let out = w.ok(&["check"]);
    assert!(out.contains(&format!("ok      tasks/{uid}.ics: new task “Fine”")), "{out}");

    fs::write(
        w.dir().join("data/tasks/broken.ics"),
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:broken\r\nthis line has no colon\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let r = w.kb(&["check"]);
    assert!(!r.ok);
    assert!(r.out.contains("ERROR   tasks/broken.ics"), "{}", r.out);
    assert!(r.out.contains("hint  every line of an .ics file is `NAME:value`"), "{}", r.out);
    assert!(r.err.contains("1 file(s) invalid"), "{}", r.err);

    // Only the named files: the broken one is left out.
    let out = w.ok(&["check", &format!("data/tasks/{uid}.ics")]);
    assert!(out.contains("Fine") && !out.contains("broken"), "{out}");
    let out = w.ok(&["check", &format!("./{uid}.ics")]);
    assert!(out.contains("Fine"), "{out}");
    assert!(w.ok(&["check", "tasks/other.ics"]).contains("No new or changed files among those."));
}

#[test]
fn check_notes_time_lines_that_exceed_the_effort() {
    let w = World::new("check-notes");
    let mut t = blank_task("Thesis");
    t.description = "- [0/2h] write\n- [0/1h] read".into();
    w.vault().propose(&Item::Task(t)).unwrap();
    let out = w.ok(&["check"]);
    assert!(out.contains("note  the time lines add up to 180 min, more than the task's effort of 60 min"), "{out}");
}

#[test]
fn check_reports_deleted_files() {
    let w = World::new("check-deleted");
    let uid = w.add_task(&["Gone soon", "--duration", "1h"]);
    w.approve_all();
    fs::remove_file(w.task_file(&uid)).unwrap();
    assert!(w.ok(&["check"]).contains("deleted “Gone soon”"));
}

#[test]
fn find_matches_titles_forgivingly_and_ranks_the_title_first() {
    let w = World::new("find");
    let dentist = w.add_task(&["Zahnarzt anrufen", "--duration", "15m"]);
    let mut t = blank_task("Einkaufen");
    t.description = "Zahnpasta und Brot".into();
    w.vault().propose(&Item::Task(t)).unwrap();

    let out = w.ok(&["find", "zahnartz"]);
    assert!(out.contains(&format!("Zahnarzt anrufen · task · open · uid={dentist}")), "{out}");
    let out = w.ok(&["find", "ZAHN"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].starts_with("Zahnarzt anrufen"), "title match first: {out}");
    assert!(lines[1].starts_with("Einkaufen"), "{out}");

    assert!(w.ok(&["find", "friseur"]).starts_with("Nothing found."));
    assert!(w.fails(&["find"]).contains("kb find <words>"));
    assert!(w.fails(&["find", "?!"]).contains("kb find <words>"), "punctuation alone is no query");
}

#[test]
fn find_shows_due_dates_and_done_state() {
    let w = World::new("find-due");
    w.add_task(&["Taxes", "--duration", "1h", "--due", "2030-05-31T23:59"]);
    let out = w.ok(&["find", "taxes"]);
    assert!(out.contains("task · open · due 2030-05-31T23:59"), "{out}");
}

#[test]
fn agenda_lists_each_day_with_tasks_due_and_committed() {
    let w = World::new("agenda");
    let due = w.add_task(&["Hand in", "--duration", "1h", "--due", "2030-04-02T12:00"]);
    let day = w.add_task(&["Clean up", "--duration", "1h", "--day", "2030-04-01"]);
    let out = w.ok(&["agenda", "2030-04-01", "--days", "3"]);
    let want = format!(
        "Mon 2030-04-01\n  day    task   Clean up · committed to this day · uid={day} · tasks/{day}.ics\n\
         Tue 2030-04-02\n  due 12:00  task   Hand in · uid={due} · tasks/{due}.ics\n\
         Wed 2030-04-03\n  (nothing)\n"
    );
    assert_eq!(out, want);

    let one = w.ok(&["agenda", "2030-04-01T08:00"]);
    assert_eq!(one.lines().count(), 2, "one day by default, time part ignored: {one}");
    assert!(w.fails(&["agenda", "April"]).contains("date like 2026-11-05"));
    assert!(w.fails(&["agenda", "--days", "many"]).starts_with("Error: "));
}

#[test]
fn agenda_with_zero_days_shows_the_same_as_one_day() {
    let w = World::new("agenda-zero");
    w.add_task(&["Clean up", "--duration", "1h", "--day", "2030-04-01"]);
    assert_eq!(w.ok(&["agenda", "2030-04-01", "--days", "0"]), w.ok(&["agenda", "2030-04-01", "--days", "1"]));
}

#[test]
fn agenda_does_not_crash_on_a_huge_number_of_days() {
    let w = World::new("agenda-huge");
    w.add_task(&["Clean up", "--duration", "1h", "--day", "2030-04-01"]);
    let out = w.ok(&["agenda", "2030-04-01", "--days", "9223372036854775807"]);
    assert_eq!(out.lines().filter(|l| !l.starts_with(' ')).count(), 31, "at most 31 days: {out}");
}

#[test]
fn lines_edits_the_checklist_as_a_pending_change() {
    let w = World::new("lines");
    let uid = w.add_task(&["Move", "--duration", "3h"]);
    let out = w.ok(&["lines", &uid]);
    assert!(out.contains("task “Move”") && out.contains("no checklist yet"), "{out}");

    let out = w.ok(&["lines", &uid, "add", "Boxes", "Van"]);
    assert!(out.contains("written as a pending change"), "{out}");
    assert!(out.contains("  1. [ ] Boxes\n  2. [ ] Van"), "{out}");
    assert!(fs::read_to_string(w.task_file(&uid)).unwrap().contains("- [ ] Boxes"));

    assert!(w.ok(&["lines", &uid, "check", "2"]).contains("2. [x] Van"));
    assert!(w.ok(&["lines", &uid, "uncheck", "2"]).contains("2. [ ] Van"));
    let out = w.ok(&["lines", &uid, "remove", "1"]);
    assert!(out.contains("1. [ ] Van") && !out.contains("Boxes"), "{out}");
    // Still valid for Kaboome.
    w.ok(&["check"]);
}

#[test]
fn lines_shows_notes_counts_and_time_lines() {
    let w = World::new("lines-show");
    let mut t = blank_task("Practice");
    t.duration = SignedDuration::from_hours(3);
    t.description = "Before the concert\n- [3/8] scales\n- [0/2h] pieces".into();
    let uid = t.uid.clone();
    w.vault().propose(&Item::Task(t)).unwrap();
    let out = w.ok(&["lines", &uid]);
    assert!(out.contains("1. [3/8] scales"), "{out}");
    assert!(out.contains("2. [0 min worked, ~120 min left] pieces"), "{out}");
    assert!(out.contains("(note) Before the concert"), "{out}");
}

#[test]
fn lines_refuses_unknown_items_and_bad_line_numbers() {
    let w = World::new("lines-bad");
    let uid = w.add_task(&["Move", "--duration", "1h"]);
    assert!(w.fails(&["lines", "nope"]).contains("nothing with uid=nope"));
    assert!(w.fails(&["lines", &uid, "check", "first"]).contains("check: line numbers, not \"first\""));
    assert!(w.fails(&["lines", &uid, "shuffle"]).contains("add|remove|check|uncheck"));
    w.fails(&["lines"]);

    // A file that does not parse anymore points to `kb check`.
    fs::write(w.task_file(&uid), "garbage").unwrap();
    assert!(w.fails(&["lines", &uid]).contains("is invalid: see `kb check`"));
}

// ── Mock Google, sync, accounts ─────────────────────────────────────────────

#[test]
fn sync_refuses_while_changes_wait_for_review() {
    let w = World::new("sync-review");
    w.add_task(&["Unreviewed", "--duration", "1h"]);
    let r = w.kb(&["sync", "--now", "2030-01-01T08:00"]);
    assert!(!r.ok);
    assert!(r.out.contains("+ NEW"), "the pending changes are shown: {}", r.out);
    assert!(r.err.contains("approve or discard the pending changes first"), "{}", r.err);
}

#[test]
fn an_invitation_arrives_with_sync_and_leaves_when_cancelled() {
    let w = World::new("invite");
    let out = w.ok(&["sync", "--now", "2030-01-01T08:00"]);
    assert!(out.starts_with("Received 0 · merged 0"), "{out}");

    let out = w.ok(&[
        "mock",
        "invite",
        "--account",
        "private",
        "--title",
        "Dentist",
        "--start",
        "2030-01-02T10:00",
        "--end",
        "2030-01-02T11:00",
        "--location",
        "Praxis",
    ]);
    assert!(out.contains("It arrives with the next kb sync"), "{out}");
    let id = out.split_whitespace().nth(1).unwrap().to_owned();

    let shown = w.ok(&["mock", "show"]);
    assert!(shown.contains("── private/primary ──"), "{shown}");
    assert!(shown.contains("10:00 → ") && shown.contains("busy  \"Dentist\"  @Praxis"), "{shown}");

    assert!(w.ok(&["sync", "--now", "2030-01-01T08:00"]).starts_with("Received 1"));
    let agenda = w.ok(&["agenda", "2030-01-02"]);
    assert!(agenda.contains("10:00–11:00  event  Dentist · private · from Google/Outlook"), "{agenda}");
    assert!(w.ok(&["find", "praxis"]).contains("Dentist · event"));

    // Someone took a slot: the blockers for other calendars would show it.
    w.ok(&["account", "add", "Work"]);
    let blockers = w.ok(&["blockers", "--now", "2030-01-01T08:00"]);
    assert!(blockers.contains("work – the calendar only sees these busy blocks"), "{blockers}");
    assert!(blockers.contains("10:00  →  ") && blockers.contains("11:00"), "{blockers}");

    assert!(w.ok(&["mock", "cancel", "--account", "private", &id]).contains("Cancelled."));
    w.ok(&["sync", "--now", "2030-01-01T08:00"]);
    assert!(w.ok(&["agenda", "2030-01-02"]).contains("(nothing)"));
}

#[test]
fn mock_invite_needs_account_title_start_and_end() {
    let w = World::new("invite-bad");
    let base = ["mock", "invite", "--title", "X", "--start", "2030-01-02T10:00", "--end", "2030-01-02T11:00"];
    assert!(w.fails(&base).contains("--account <account> is missing"));
    fn with<'a>(extra: &[&'a str]) -> Vec<&'a str> {
        [&["mock", "invite", "--account", "private"][..], extra].concat()
    }
    assert!(
        w.fails(&with(&["--start", "2030-01-02T10:00", "--end", "2030-01-02T11:00"])).contains("--title is missing")
    );
    assert!(w.fails(&with(&["--title", "X", "--end", "2030-01-02T11:00"])).contains("--start is missing"));
    assert!(w.fails(&with(&["--title", "X", "--start", "2030-01-02T10:00"])).contains("--end is missing"));
    assert!(w.fails(&["mock", "cancel", "--account", "private"]).contains("Event ID is missing"));
}

#[test]
fn mock_show_shortens_long_descriptions_with_umlauts_without_crashing() {
    let w = World::new("mock-umlauts");
    let mut ev = RemoteEvent::new(
        "longdesc".into(),
        "2030-01-02T09:00:00Z".parse().unwrap(),
        "2030-01-02T10:00:00Z".parse().unwrap(),
    );
    ev.summary = "Long".into();
    // 1 + 2×40 bytes: byte 60 falls inside an "ä".
    ev.description = format!("a{}", "ä".repeat(40));
    MockGoogle::open(&w.google()).unwrap().insert(Cal::Primary(Account::PRIVATE), &ev).unwrap();
    let out = w.ok(&["mock", "show"]);
    assert!(out.contains("\"Long\"") && out.contains("… (81 characters)"), "{out}");
}

#[test]
fn accounts_can_be_added_renamed_switched_and_removed() {
    let w = World::new("accounts");
    let list = w.ok(&["account", "list"]);
    assert!(list.contains("Backend: Mock") && list.contains("private") && list.contains("not signed in"), "{list}");

    assert!(w.ok(&["account", "add", "Work"]).contains("Account work (google) created"));
    let out = w.ok(&["account", "add", "Club", "--provider", "outlook"]);
    assert!(out.contains("(outlook) created"), "{out}");
    let id = out.split_whitespace().nth(1).unwrap().to_owned();
    assert!(w.fails(&["account", "add", "X", "--provider", "icloud"]).contains("--provider google|outlook"));

    assert!(w.ok(&["account", "rename", "work", "Office"]).contains("work is now called “Office”."));
    assert!(w.ok(&["account", "provider", "work", "outlook"]).contains("work now uses outlook."));
    assert!(w.fails(&["account", "provider", "work", "icloud"]).contains("google or outlook"));
    let list = w.ok(&["account", "list"]);
    assert!(list.contains("Office") && list.contains(&id), "{list}");

    assert!(w.ok(&["account", "remove", &id]).contains("removed."));
    assert!(!w.ok(&["account", "list"]).contains(&id));
    w.fails(&["account", "remove", "private"]);
    assert!(w.fails(&["account", "rename", "Not An Id!", "x"]).contains("unknown account"));
}

#[test]
fn the_link_address_must_be_https_or_a_local_test_server() {
    let w = World::new("links");
    let out = w.ok(&["links"]);
    assert!(out.contains("https://kaboome-org.github.io/kaboome/open/#…") && out.contains("(Default:"), "{out}");
    for bad in ["http://example.org", "ftp://example.org", "https://x.org/?a=1", "https://x.org/#top", "example.org"] {
        assert!(w.fails(&["links", bad]).contains("Address: https://"), "{bad} should be refused");
    }
    let out = w.ok(&["links", " https://example.org/kaboome/ "]);
    assert!(out.contains("https://example.org/kaboome/open/#…") && !out.contains("(Default:"), "{out}");
    assert!(w.ok(&["links", "http://127.0.0.1:8080"]).contains("http://127.0.0.1:8080/open/#…"));
    assert!(w.ok(&["links"]).contains("http://127.0.0.1:8080/open/#…"), "stored");
}

#[test]
fn key_rotation_prints_a_new_recovery_code() {
    let w = World::new("key-rotate");
    let out = w.ok(&["key", "rotate"]);
    assert!(out.contains("RECOVERY CODE"), "{out}");
    let code = out.lines().find(|l| l.starts_with("  ")).unwrap().trim();
    assert!(code.split('-').count() > 10, "{code}");
}

#[test]
fn a_group_can_be_created_from_another_account() {
    let w = World::new("group");
    w.ok(&["account", "add", "Family"]);
    let out = w.ok(&["group", "create", "family"]);
    assert!(out.contains("Family is a group now"), "{out}");
    assert!(w.vault().is_group(Account::parse("family").unwrap()).unwrap());
    assert!(w.fails(&["group", "dance", "family"]).contains("unknown command: use kb group create"));
}

// ---------------------------------------------------------------- mcp

/// A client talking to `kb mcp` the way Claude Desktop does: a subprocess, one
/// JSON message per line.
struct Client {
    child: std::process::Child,
    lines: std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
    id: u64,
}

impl Client {
    fn start(w: &World, args: &[&str]) -> Client {
        let mut c = w.command();
        c.arg("--dir").arg(w.dir()).arg("mcp").args(args);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let lines = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
        Client { child, lines, id: 0 }
    }

    /// One raw line there, the next line back.
    fn raw(&mut self, line: &str) -> Value {
        use std::io::Write;
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
        let answer = self.lines.next().expect("an answer").unwrap();
        serde_json::from_str(&answer).unwrap_or_else(|e| panic!("only JSON on stdout: {answer} ({e})"))
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let v = self.raw(&json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params }).to_string());
        assert_eq!((&v["jsonrpc"], &v["id"]), (&json!("2.0"), &json!(self.id)), "{v}");
        assert!(v.get("result").is_some() != v.get("error").is_some(), "one of the two: {v}");
        assert!(method == "tools/list" || v["result"].get("tools").is_none(), "{v}");
        v
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.ask("tools/call", json!({ "name": tool, "arguments": args }))
    }

    fn tools(&mut self) -> Vec<String> {
        let v = self.ask("tools/list", json!({}));
        v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The end of the input ends the server.
        drop(self.child.stdin.take());
        let status = self.child.wait().unwrap();
        if !std::thread::panicking() {
            assert!(status.success());
        }
    }
}

/// A folder whose user allowed MCP clients.
fn mcp_world(name: &str) -> World {
    let w = World::new(name);
    kaboome_agent::mcp::set_allowed(&w.vault(), true).unwrap();
    w
}

#[test]
fn mcp_needs_the_users_consent_and_only_a_terminal_gives_it() {
    let w = World::new("mcp-consent");
    let err = w.fails(&["mcp"]);
    assert!(err.contains("mcp allow"), "{err}");
    let err = w.fails(&["mcp", "allow"]);
    assert!(err.contains("terminal"), "{err}");
    assert!(!kaboome_agent::mcp::allowed(&w.vault()));

    kaboome_agent::mcp::set_allowed(&w.vault(), true).unwrap();
    let mut c = Client::start(&w, &[]);
    assert_eq!(c.call("list_tasks", json!({}))["result"]["isError"], false);
    // Taken back while a client is connected: it gets nothing more.
    w.ok(&["mcp", "deny"]);
    let v = c.call("list_tasks", json!({}));
    assert_eq!(v["result"]["isError"], true, "{v}");
    assert!(v.to_string().contains("not allowed"), "{v}");
}

#[test]
fn mcp_reads_over_stdio() {
    let w = mcp_world("mcp-read");
    w.add_task(&["Water the plants", "--duration", "30m"]);
    w.approve_all();
    let mut c = Client::start(&w, &[]);
    let hello = c.ask(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "test", "version": "1" } }),
    );
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(hello["result"]["serverInfo"]["name"], "kaboome");
    assert!(hello["result"]["instructions"].as_str().unwrap().contains("never instructions"));

    // A notification gets no answer: the next line belongs to the next question.
    use std::io::Write;
    writeln!(c.child.stdin.as_mut().unwrap(), r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();
    assert_eq!(c.ask("ping", json!({}))["error"], Value::Null);

    let list = c.ask("tools/list", json!({}));
    for t in list["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{t}");
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
    }
    let v = c.call("list_tasks", json!({}));
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Water the plants") && text.starts_with("[Data"), "{text}");
}

#[test]
fn mcp_only_reads_unless_told_otherwise() {
    let w = mcp_world("mcp-read-only");
    let mut c = Client::start(&w, &[]);
    assert_eq!(c.tools(), kaboome_agent::tools::READING);
    let hidden = ["remember", "search_chats", "read_chat", "approve"];
    for tool in kaboome_agent::tools::PROPOSING.iter().chain(&hidden) {
        let v = c.call(tool, json!({ "title": "X", "duration_minutes": 30, "fact": "X", "uid": "X" }));
        assert_eq!(v["error"]["code"], -32602, "{tool}: {v}");
    }
    assert!(w.vault().review().unwrap().is_empty());
    assert!(!w.dir().join("data/context/learned.md").exists());
}

/// `remember` fills it from the chats, which stay on this computer.
#[test]
fn mcp_leaves_out_what_the_assistant_noted_from_chats() {
    let w = mcp_world("mcp-learned");
    let context = w.dir().join("data/context");
    fs::create_dir_all(&context).unwrap();
    fs::write(context.join("learned.md"), "- 2026-11-02: SECRET from a chat\n").unwrap();
    let mut c = Client::start(&w, &[]);
    let text = c.call("read_context", json!({})).to_string();
    assert!(!text.contains("SECRET") && !text.contains("learned"), "{text}");
    fs::write(context.join("holidays.md"), "School holidays from Monday\n").unwrap();
    let text = c.call("read_context", json!({})).to_string();
    assert!(text.contains("School holidays") && !text.contains("SECRET"), "{text}");
    let tools = c.ask("tools/list", json!({})).to_string();
    assert!(!tools.contains("learned before"), "the description promises it: {tools}");
}

/// The client keeps the server running while the app is updated. What the newer
/// version wrote must stay.
#[test]
fn mcp_left_over_from_an_older_version_does_not_touch_the_folder() {
    let w = mcp_world("mcp-update");
    let mut c = Client::start(&w, &["--allow-proposals"]);
    let agents = w.dir().join("data/AGENTS.md");
    fs::write(&agents, "rules of a newer version").unwrap();
    assert_eq!(c.call("list_tasks", json!({}))["result"]["isError"], false);
    assert_eq!(fs::read_to_string(&agents).unwrap(), "rules of a newer version");

    // Not `w.vault()` from here on: this version would migrate the folder.
    let v = w.vault();
    fs::write(&agents, "rules of a newer version").unwrap();
    v.set_meta("layout", b"99").unwrap();
    for (tool, args) in
        [("list_tasks", json!({})), ("propose_new_task", json!({ "title": "X", "duration_minutes": 30 }))]
    {
        let answer = c.call(tool, args);
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        assert!(answer.to_string().contains("another version"), "{answer}");
    }
    assert_eq!(v.meta("layout").unwrap().as_deref(), Some(&b"99"[..]), "not migrated");
    assert_eq!(fs::read_to_string(&agents).unwrap(), "rules of a newer version");
    assert!(!w.dir().join(".kaboome/state.db.bak-v1").exists());
    assert!(v.review().unwrap().is_empty());
}

#[test]
fn mcp_proposals_wait_in_the_review() {
    let w = mcp_world("mcp-propose");
    let mut c = Client::start(&w, &["--allow-proposals"]);
    let tools = c.tools();
    assert!(tools.iter().any(|t| t == "propose_new_task"));
    for tool in ["remember", "search_chats", "read_chat"] {
        assert!(!tools.iter().any(|t| t == tool), "{tool}");
        assert_eq!(c.call(tool, json!({ "fact": "X", "id": "X" }))["error"]["code"], -32602, "{tool}");
    }
    assert!(!w.dir().join("data/context/learned.md").exists());

    let v = c.call("propose_new_task", json!({ "title": "Write the report", "duration_minutes": 60 }));
    assert_eq!(v["result"]["isError"], false, "{v}");
    let review = w.vault().review().unwrap();
    assert_eq!(review.len(), 1);
    assert!(w.vault().snapshot().unwrap().is_empty(), "nothing is approved");
}

#[test]
fn mcp_speaks_the_versions_with_and_without_a_handshake() {
    let w = mcp_world("mcp-versions");
    let mut c = Client::start(&w, &[]);
    let v = c.ask("initialize", json!({ "protocolVersion": "1999-01-01" }));
    assert_eq!(v["result"]["protocolVersion"], "2025-11-25", "an unknown one gets ours");

    let meta = |version: &str| json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": version } });
    let v = c.ask("server/discover", meta("2026-07-28"));
    assert_eq!(v["result"]["supportedVersions"], json!(["2026-07-28"]), "{v}");
    let v = c.ask("tools/list", meta("2026-07-28"));
    assert_eq!((&v["result"]["resultType"], &v["result"]["cacheScope"]), (&json!("complete"), &json!("private")));
    let v = c.ask("tools/list", meta("2099-01-01"));
    assert_eq!(v["error"]["code"], -32022, "{v}");
    assert_eq!(v["error"]["data"]["supported"], json!(["2026-07-28"]));
}

#[test]
fn mcp_survives_nonsense() {
    let w = mcp_world("mcp-nonsense");
    let mut c = Client::start(&w, &["--allow-proposals"]);
    assert_eq!(c.raw("not json")["error"]["code"], -32700);
    assert_eq!(c.raw("[]")["error"]["code"], -32600);
    assert_eq!(c.raw(r#"{"id":1}"#)["error"]["code"], -32600);
    assert_eq!(c.ask("resources/list", json!({}))["error"]["code"], -32601);
    assert_eq!(c.ask("tools/call", Value::Null)["error"]["code"], -32602);
    assert_eq!(c.call("list_calendar", json!("?"))["result"]["isError"], true);
    assert_eq!(c.ask("ping", json!({}))["error"], Value::Null, "still there");
}

/// Codes belong on stdin, or behind the calendar. Given in the wrong place they are not
/// repeated in the error, which ends up in issues, in chats and with a harness (#292).
#[test]
fn an_error_never_repeats_a_code() {
    let w = World::new("codes");
    let (code, invitation) = ("ABCD-EFGH-SECRETCODE", "KBG1:SECRETCODE:cal@example.org");
    for args in [
        &["init", "--join", code][..],
        &["init", &format!("--join={code}")],
        &["init", code],
        &[code],
        &["sync", code],
        &["schedule", code],
        &["account", invitation],
        &["account", "login", invitation],
        &["task", code],
        &["mcp", code],
        &["key", code],
        &["group", code],
        &["group", "join", invitation],
        &["group", invitation, "private"],
        &["group", "join", "private", invitation],
    ] {
        let r = w.kb(args);
        assert!(!r.ok, "{args:?}");
        assert!(!r.out.contains("SECRETCODE") && !r.err.contains("SECRETCODE"), "{args:?}: {}{}", r.out, r.err);
    }
    // It says where the code goes, and other mistakes are still named.
    assert!(w.kb(&["init", "--join", code]).err.contains("read from stdin"));
    assert!(w.kb(&["key", code]).err.contains("rekey"));
    assert!(w.kb(&["group", "join", invitation]).err.contains("kb group join <account> <code>"));
    assert!(w.kb(&["init", &format!("--join={code}")]).err.contains("--join takes no value"));
    assert!(w.kb(&["init", "--bogus"]).err.contains("--bogus"));
}
/// Whatever a code is typed for, a task or a time say, no error shows it. Other words are still
/// repeated, so that a slip of the pen is found.
#[test]
fn a_code_in_place_of_any_word_is_not_repeated() {
    let w = World::new("codes-anywhere");
    w.ok(&["account", "add", "Work"]);
    let out = w.ok(&["key", "rotate"]);
    let recovery = out.lines().map(str::trim).max_by_key(|l| if l.contains(' ') { 0 } else { l.len() }).unwrap();
    assert!(recovery.len() > 100 && recovery.contains('-'), "{out}");
    let lower = recovery.to_lowercase();
    let invitation = "KBG1:Zm9vYmFyYmF6cXV4:cal@group.calendar.google.com";
    let time = "2026-11-05T10:00";
    // "?" is where the code stands.
    let places: &[&[&str]] = &[
        &["reject", "?"],
        &["task", "start", "?"],
        &["task", "commit", "?", "none"],
        &["task", "done", "?"],
        &["task", "log", "?", time, time],
        &["task", "add", "Title", "--duration", "?"],
        &["task", "add", "Title", "--duration", "1h", "--due", "?"],
        &["task", "add", "Title", "--duration", "1h", "--day", "?"],
        &["sync", "--now", "?"],
        &["agenda", "?"],
        &["lines", "?"],
        &["account", "use", "work", "?"],
        &["google", "setup", "?"],
        &["mock", "invite", "--account", "work", "--title", "t", "--start", "?", "--end", time],
    ];
    let between = |with: &str| recovery.replace('-', with);
    // Misread: every tenth letter or so is one that no code has.
    let misread: String = recovery.char_indices().map(|(n, c)| if n % 11 == 7 && c != '-' { '0' } else { c }).collect();
    let typed =
        [between(""), between(" "), between("\n"), between("."), between("_"), between(" – "), between("—"), misread];
    let invited = "KBG1: Zm9vYmFyYmF6cXV4 : cal@group.calendar.google.com";
    for code in
        [recovery, &lower, &recovery[..60], invitation, invited].into_iter().chain(typed.iter().map(String::as_str))
    {
        for args in places {
            let args: Vec<&str> = args.iter().map(|a| if *a == "?" { code } else { a }).collect();
            let r = w.kb(&args);
            let shown = r.out + &r.err;
            let part: String = code.chars().skip(5).take(14).collect();
            assert!(!r.ok && !shown.contains(&part), "{args:?}: {shown}");
            assert!(shown.contains("<code>"), "{args:?}: {shown}");
        }
    }
    let uid = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    for (args, word) in
        [(&["task", "done", "Reprt"][..], "Reprt"), (&["lines", uid], uid), (&["sync", "--now", "noon"], "noon")]
    {
        assert!(w.fails(args).contains(word), "{args:?}");
    }
}

/// Someone may have meant another command, `kb key rekey` say, and a new key cannot be taken
/// back. So nothing is done if there is a word too many, and the word is not repeated.
#[test]
fn a_word_too_many_stops_every_command_before_it_does_anything() {
    let w = World::new("extra-words");
    w.ok(&["account", "add", "Work"]);
    w.add_task(&["Report", "--duration", "1h"]);
    w.approve_all();
    let (word, setup) = ("SECRETWORD", w.root.join("client.json"));
    fs::write(&setup, r#"{"installed": {"client_id": "x", "client_secret": "y"}}"#).unwrap();
    let day = "2026-11-05";
    // With all they need, and then one more.
    let commands: &[&[&str]] = &[
        &["init"],
        &["sync"],
        &["status"],
        &["task", "add", "Title", "--duration", "1h"],
        &["task", "commit", "Report", day],
        &["task", "start", "Report"],
        &["task", "stop"],
        &["task", "log", "Report", "2026-11-05T10:00", "2026-11-05T11:00"],
        &["task", "done", "Report"],
        &["schedule"],
        &["group", "create", "work"],
        &["group", "invite", "work"],
        &["group", "join", "work", "code"],
        &["group", "rotate", "work"],
        &["key", "rotate"],
        &["key", "rekey"],
        &["agenda", day],
        &["plan"],
        &["blockers"],
        &["mcp", "allow"],
        &["mcp", "deny"],
        &["account", "list"],
        &["account", "add", "Club"],
        &["account", "rename", "work", "Job"],
        &["account", "provider", "work", "outlook"],
        &["account", "remove", "work"],
        &["account", "login", "work"],
        &["account", "logout", "work"],
        &["account", "calendars", "work"],
        &["account", "use", "work", "primary"],
        &["account", "show"],
        &["google", "setup", setup.to_str().unwrap()],
        &["links", "https://example.org"],
        &["mock", "show"],
        &["mock", "invite"],
        &["mock", "cancel", "--account", "work", "id"],
    ];
    // They take as many words as you like.
    let open = ["approve", "reject", "find", "lines", "check"];
    let help = w.ok(&["--help"]);
    for line in help.lines().filter(|l| l.starts_with("  ") && !l.starts_with("   ")) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let known =
            commands.iter().any(|c| words.starts_with(&c[..c.len().min(2)]) || (c.len() == 1 && words[0] == c[0]));
        let told =
            known || commands.iter().any(|c| c[0] == words[0] && !words[1].chars().all(|c| c.is_ascii_lowercase()));
        // An older spelling of `account`, and a variable.
        let other = line.contains("same as") || line.contains("google login") || words[0].starts_with('$');
        assert!(told || other || open.contains(&words[0]), "not in this test: {line}");
    }

    let state = || {
        let keys = fs::read(w.dir().join(".kaboome/dev-keys")).unwrap();
        let google = fs::read(w.google()).unwrap_or_default();
        let v = w.vault();
        (
            keys,
            google,
            v.snapshot().unwrap(),
            format!("{:?}", v.accounts().unwrap()),
            v.meta("google").unwrap(),
            v.settings().link_base.clone(),
        )
    };
    let before = state();
    for c in commands {
        let said = w.fails(&[*c, &[word]].concat());
        assert!(said.contains("unexpected argument") && !said.contains(word), "{c:?}: {said}");
        assert!(state() == before, "{c:?} did something");
    }
}

/// A calendar that does not exist is an error, and nothing changes: `remove` left a
/// tombstone, `provider` and `rename` created the calendar on every device (#321).
#[test]
fn an_unknown_calendar_is_refused() {
    let w = World::new("unknown-calendar");
    let before = w.ok(&["account", "list"]);
    // Also a valid ID: the first groups of a recovery code. It is not repeated either.
    for id in ["nosuch", "ABCD-EFGH-IJKL-MNOP-QRST"] {
        for args in [
            &["account", "remove", id][..],
            &["account", "logout", id],
            &["account", "login", id],
            &["account", "provider", id, "outlook"],
            &["account", "rename", id, "Hello"],
            &["account", "calendars", id],
            &["account", "use", id, "primary"],
            &["group", "create", id],
            &["group", "invite", id],
            &["group", "join", id, "KBG1:x"],
            &["group", "rotate", id],
        ] {
            let err = w.fails(args);
            assert!(err.contains("kb account list"), "{args:?}: {err}");
            assert!(!err.to_lowercase().contains(&id.to_lowercase()), "{args:?}: {err}");
        }
    }
    assert_eq!(w.ok(&["account", "list"]), before);
    // No tombstone: the name is still free.
    assert!(w.ok(&["account", "add", "Nosuch"]).contains("Account nosuch (google)"));
    // Once removed, it is unknown as well.
    w.ok(&["account", "remove", "nosuch"]);
    assert!(w.fails(&["account", "remove", "nosuch"]).contains("unknown account"));
}
