//! Several devices sharing one (mock) Google: distribution, offline concurrency,
//! blockers, and what Google gets to see.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use jiff::{SignedDuration, Timestamp};
use kaboome_core::crypto::{AwsLc, CryptoProvider, IvSequence, MasterKeys, WorkingKeys};
use kaboome_core::google::{ApiError, Cal, CalendarApi, MockGoogle, Page, RemoteEvent};
use kaboome_core::model::{Account, Attendee, BlockStatus, Event, Invite, Item, Origin, Task, Transp, Visibility};
use kaboome_core::sync::{Report, Syncer};

const PRIVATE_ONLY: &[Account] = &[Account::PRIVATE];
const ALL: [Account; 2] = [Account::PRIVATE, Account::WORK];
const ALL_CALS: [Cal; 3] = [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)];
use kaboome_core::vault::Vault;

#[path = "sync/damaged.rs"]
mod damaged;
#[path = "sync/withdrawn.rs"]
mod withdrawn;

struct World {
    root: PathBuf,
    google: PathBuf,
    recovery: String,
}

impl World {
    fn new(name: &str) -> World {
        let mut b = [0u8; 8];
        AwsLc.random(&mut b).unwrap();
        let root = std::env::temp_dir().join(format!("kaboome-it-{name}-{}", data_encoding::HEXLOWER.encode(&b)));
        fs::create_dir_all(&root).unwrap();
        let recovery = MasterKeys::generate(&AwsLc).unwrap().recovery_code(&AwsLc).to_string();
        World { google: root.join("google.cbor"), root, recovery }
    }

    fn device(&self, name: &str) -> Device {
        let dir = self.root.join(name);
        let vault = Vault::init(&dir).unwrap();
        vault.update_account(Account::WORK, Some("Work"), None).unwrap();
        vault.set_meta("google", b"mock:").unwrap();
        let keys = MasterKeys::from_recovery_code(&AwsLc, &self.recovery).unwrap().derive(&AwsLc).unwrap();
        Device { vault, keys, ivs: IvSequence::new(&AwsLc).unwrap(), dir }
    }

    fn google(&self) -> MockGoogle {
        MockGoogle::open(&self.google).unwrap()
    }

    /// Everything Google stores, as one string to search in.
    fn google_text(&self) -> String {
        let g = self.google();
        let mut out = String::new();
        for cal in ALL_CALS {
            for e in g.events(cal) {
                out.push_str(&format!("{} | {} | {} | {:?}\n", e.summary, e.description, e.location, e.private));
            }
        }
        out
    }

    /// Simulates someone inviting the user in Google.
    fn invite(&self, account: Account, id: &str, title: &str, start: &str, end: &str) {
        let mut ev = RemoteEvent::new(id.into(), ts(start), ts(end));
        ev.summary = title.into();
        ev.location = "Room 4.12".into();
        ev.organizer = Some("mailto:boss@company.example".into());
        self.google().insert(Cal::Primary(account), &ev).unwrap();
    }

    /// An invitation the user only attends: someone else organizes it.
    fn invite_as_guest(&self, account: Account, id: &str, title: &str, start: &str, end: &str) {
        let mut ev = RemoteEvent::new(id.into(), ts(start), ts(end));
        ev.summary = title.into();
        ev.organizer = Some("mailto:boss@company.example".into());
        (ev.organizer_self, ev.editable) = (false, false);
        self.google().insert(Cal::Primary(account), &ev).unwrap();
    }

    /// An event the user created in Google.
    fn own_native(&self, account: Account, id: &str, title: &str, start: &str, end: &str) {
        let mut ev = RemoteEvent::new(id.into(), ts(start), ts(end));
        ev.summary = title.into();
        self.google().insert(Cal::Primary(account), &ev).unwrap();
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Device {
    dir: PathBuf,
    vault: Vault,
    keys: WorkingKeys,
    ivs: IvSequence,
}

impl Device {
    fn sync(&mut self, world: &World, now: &str) -> Report {
        self.sync_reaching(world, now, &ALL)
    }

    /// Sync from a device that only reaches some of the calendars.
    fn sync_reaching(&mut self, world: &World, now: &str, reach: &[Account]) -> Report {
        assert!(self.vault.review().unwrap().is_empty(), "sync only without pending changes");
        let mut api = world.google();
        api.unreachable =
            self.vault.accounts().unwrap().into_iter().map(|a| a.id).filter(|a| !reach.contains(a)).collect();
        let mut report = Report::default();
        let mut s =
            Syncer { vault: &mut self.vault, api: &mut api, provider: &AwsLc, keys: &self.keys, ivs: &self.ivs };
        s.pull(&mut report).unwrap();
        s.vault.replan(ts(now)).unwrap();
        s.push(ts(now), &mut report).unwrap();
        report
    }

    /// Edit a file like a harness would, then approve it.
    fn edit(&mut self, rel: &str, f: impl Fn(String) -> String) {
        let path = self.dir.join("data").join(rel);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, f(text)).unwrap();
        self.approve_all();
    }

    fn approve_all(&mut self) {
        let keys: Vec<String> = self.vault.review().unwrap().iter().map(|c| c.key().to_owned()).collect();
        self.vault.approve(&keys, true).unwrap();
    }

    fn add(&mut self, item: Item) {
        self.vault.propose(&item).unwrap();
        self.approve_all();
    }

    /// As if a later version had written it: hours over midnight and goals per week
    /// cannot be set yet.
    fn add_from_later(&mut self, item: Item) {
        self.vault.put_synced(&item, "1.0.later").unwrap();
    }

    fn task(&self, uid: &str) -> Task {
        match self.vault.snapshot().unwrap().remove(uid) {
            Some(Item::Task(t)) => t,
            other => panic!("no task {uid}: {other:?}"),
        }
    }

    fn file(&self, rel: &str) -> PathBuf {
        self.dir.join("data").join(rel)
    }
}

fn ts(s: &str) -> Timestamp {
    format!("{s}+01:00").parse().unwrap()
}

const NOW: &str = "2026-11-02T08:00:00";
const SECRET: &str = "Secret project Phoenix";

fn task(uid: &str) -> Item {
    Item::Task(Task {
        uid: uid.into(),
        account: Account::WORK,
        summary: SECRET.into(),
        description: "Notes nobody should see".into(),
        priority: 3,
        duration: SignedDuration::from_hours(2),
        day: Some("2026-11-02".parse().unwrap()),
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
    })
}

#[test]
fn items_reach_other_devices_and_google_sees_no_content() {
    let w = World::new("dist");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    let r = a.sync(&w, NOW);
    assert!(r.pushed >= 2, "task and blocks: {r:?}");

    b.sync(&w, NOW);
    assert_eq!(b.task("t1").summary, SECRET);
    assert!(b.file("tasks/t1.ics").exists(), "also lands as a file in the folder");
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap(), "both devices equal");

    let seen = w.google_text();
    assert!(!seen.contains("Phoenix") && !seen.contains("Notes nobody"), "{seen}");
    // Records sit at the dummy date; free blocks are not visible at all.
    let g = w.google();
    assert!(g.events(Cal::Data).iter().all(|e| e.start == "2000-01-01T00:00:00Z".parse().unwrap()));
    // Blocks show up in their account's calendar: anonymous and free.
    let shown = g.events(Cal::Primary(Account::WORK));
    assert!(!shown.is_empty());
    assert!(
        shown.iter().all(|e| e.summary == "Blocked"
            && !e.busy
            && e.description.starts_with("In Kaboome öffnen: https://kaboome-org.github.io/kaboome/open/#")),
        "{shown:?}"
    );
    assert!(g.events(Cal::Primary(Account::PRIVATE)).is_empty(), "free blocks do not block the other account");
}

#[test]
fn offline_edits_to_different_fields_are_merged() {
    let w = World::new("merge");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    // Both offline: A raises the priority, B doubles the effort.
    a.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    b.edit("tasks/t1.ics", |t| t.replace("X-KABOOME-DURATION:PT2H", "X-KABOOME-DURATION:PT4H"));

    a.sync(&w, NOW);
    let r = b.sync(&w, NOW);
    assert!(r.merged + r.retries > 0, "{r:?}");
    a.sync(&w, NOW);

    for d in [&a, &b] {
        let t = d.task("t1");
        assert_eq!((t.priority, t.duration), (1, SignedDuration::from_hours(4)));
    }
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
}

#[test]
fn same_field_conflict_resolves_to_the_newer_edit_everywhere() {
    let w = World::new("lww");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    a.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from A"));
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from B"));

    b.sync(&w, NOW);
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    assert_eq!(a.task("t1").summary, "Title from B");
    assert_eq!(b.task("t1").summary, "Title from B");
}

/// Working hours are a state with a fixed UID (`FOCUS_HOURS_UID`), so that two
/// devices share one record and plan the same.
#[test]
fn working_hours_reach_other_devices_as_one_record_nobody_else_can_read() {
    let w = World::new("focus-hours");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let hours = |rule: &str| {
        Item::State(kaboome_core::model::State {
            uid: kaboome_core::model::FOCUS_HOURS_UID.into(),
            summary: "Working hours".into(),
            description: String::new(),
            start: ts("2026-11-02T00:00:00"),
            end: None,
            rrule: None,
            rules: vec![kaboome_core::model::Rule::decode(rule).unwrap()],
        })
    };
    let rules = |d: &Device| -> Vec<String> {
        let snap = d.vault.snapshot().unwrap();
        snap.values()
            .filter_map(|i| if let Item::State(s) = i { Some(s) } else { None })
            .flat_map(|s| s.rules.iter().map(|r| r.encode()))
            .collect()
    };
    a.add(hours("focushours=MO,TU/09:00-17:00"));
    a.sync(&w, "2026-11-02T06:00:00");
    b.sync(&w, "2026-11-02T06:01:00");
    assert_eq!(rules(&b), ["focushours=MO,TU/09:00-17:00"]);
    assert!(!w.google_text().contains("focushours") && !w.google_text().contains("Working hours"));

    // Changed on both before they synced: the later one, everywhere, and still one record.
    a.vault.save_user_item(&hours("focushours=MO/08:00-12:00"), false).unwrap();
    b.vault.save_user_item(&hours("focushours=FR/10:00-18:00"), false).unwrap();
    a.sync(&w, "2026-11-02T06:02:00");
    b.sync(&w, "2026-11-02T06:03:00");
    a.sync(&w, "2026-11-02T06:04:00");
    assert_eq!(rules(&a), rules(&b));
    assert_eq!(rules(&a).len(), 1);
}

/// Hours over midnight reach every device as one rule, give all of them the same
/// plan, and stay unreadable for the provider.
#[test]
fn hours_over_midnight_give_every_device_the_same_plan() {
    let w = World::new("night-hours");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let night = "focushours=MO/22:00-06:00";
    a.add_from_later(Item::State(kaboome_core::model::State {
        uid: kaboome_core::model::FOCUS_HOURS_UID.into(),
        summary: "Working hours".into(),
        description: String::new(),
        start: ts("2026-11-02T00:00:00"),
        end: None,
        rrule: None,
        rules: vec![kaboome_core::model::Rule::decode(night).unwrap()],
    }));
    let Item::Task(mut t) = task("t1") else { unreachable!() };
    t.duration = SignedDuration::from_hours(5);
    a.add(Item::Task(t));
    a.sync(&w, NOW);
    let r = b.sync(&w, NOW);
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
    assert_eq!(b.sync(&w, NOW).pushed, 0, "nothing to correct: {r:?}");
    let blocks: Vec<_> = b.vault.snapshot().unwrap().into_values().filter(|i| matches!(i, Item::Block(_))).collect();
    let in_the_night = |i: &Item| matches!(i, Item::Block(b) if b.start >= ts("2026-11-02T22:00:00") && b.end <= ts("2026-11-03T06:00:00"));
    assert!(blocks.len() > 1 && blocks.iter().all(in_the_night), "{blocks:?}");
    let seen = w.google_text();
    for word in ["focushours", "22:00", "Working hours"] {
        assert!(!seen.contains(word), "{word} in {seen}");
    }
}

/// Set in the app, changed in the folder after the review, and the same on both devices.
#[test]
fn hours_over_midnight_can_be_set_and_changed() {
    let w = World::new("night-set");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let hours = Item::State(kaboome_core::model::State {
        uid: kaboome_core::model::FOCUS_HOURS_UID.into(),
        summary: "Working hours".into(),
        description: String::new(),
        start: ts("2026-11-02T00:00:00"),
        end: None,
        rrule: None,
        rules: vec![kaboome_core::model::Rule::decode("focushours=MO/22:00-06:00").unwrap()],
    });
    a.vault.save_user_item(&hours, false).unwrap();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.edit("states/focus-hours.ics", |t| t.replace("22:00-06:00", "23:00-07:00"));
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    let of = |d: &Device| d.vault.snapshot().unwrap()["focus-hours"].clone();
    assert_eq!(of(&a), of(&b));
    assert!(of(&a).to_ics(a.vault.tz()).contains("23:00-07:00"));
}

/// Sport every day, three days a week are enough.
fn sport() -> Item {
    let Item::Task(t) = task("sport") else { unreachable!() };
    Item::Task(Task {
        summary: "Swimming lengths".into(),
        description: "- [0/40] Lengths".into(),
        duration: SignedDuration::from_mins(45),
        day: None,
        earliest: Some(ts("2026-11-02T07:00:00")),
        due: Some(ts("2026-11-02T21:00:00")),
        rrule: Some("FREQ=DAILY".into()),
        goal: Some(3),
        ..t
    })
}

/// The days of November with focus time from `now` on.
fn focus_days(d: &Device, now: &str) -> Vec<i8> {
    let snap = d.vault.snapshot().unwrap();
    let focus = snap.values().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None });
    let focus = focus.filter(|b| b.start >= ts(now));
    let mut days: Vec<i8> = focus.map(|b| b.start.to_zoned_datetime(d.vault.tz().clone()).day()).collect();
    days.sort();
    days
}

/// Days checked off apart add up, both devices free the rest of the week, and the
/// provider learns nothing about any of it.
#[test]
fn a_goal_per_week_is_counted_from_all_devices_and_ends_the_week() {
    let w = World::new("goal");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add_from_later(sport());
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    assert_eq!(b.task("sport").goal, Some(3));
    assert_eq!(focus_days(&a, NOW)[..8], [2, 3, 4, 5, 6, 7, 8, 9], "time is reserved every day until it is reached");

    // Monday on one device; Tuesday and Wednesday, with an amount, on the other.
    let of = |d: &str| format!("sport~{d}T060000Z");
    a.vault.set_task_done(&of("20261102"), true).unwrap();
    let tuesday = ts("2026-11-03T18:00:00");
    let key = kaboome_core::checklist::parse("- [0/40] Lengths").unwrap()[0].key.clone();
    b.vault.check_line(&of("20261103"), &key, kaboome_core::checklist::Op::Add(25), tuesday).unwrap();
    b.vault.set_task_done(&of("20261103"), true).unwrap();
    b.vault.set_task_done(&of("20261104"), true).unwrap();
    let thursday = "2026-11-05T06:00:00";
    for d in [&mut a, &mut b] {
        d.vault.replan(ts(thursday)).unwrap();
    }
    assert!(
        focus_days(&a, thursday).contains(&6) && focus_days(&b, thursday).contains(&6),
        "neither knows of three days yet"
    );
    for _ in 0..2 {
        a.sync(&w, thursday);
        b.sync(&w, thursday);
    }
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
    assert_eq!(b.sync(&w, thursday).pushed, 0, "nothing to correct");
    for d in [&a, &b] {
        let snap = d.vault.snapshot().unwrap();
        let p = kaboome_core::goal::progress("sport", ts("2026-11-05T07:00:00"), &snap, d.vault.tz()).unwrap();
        assert_eq!((p.done, p.target), (3, 3), "also after the days have left the series");
        assert!(d.task("sport").done_at.is_empty());
        assert_eq!(focus_days(d, thursday)[0], 9, "free until Monday");
        // The amount stays with its day.
        let Some(Item::Event(day)) = snap.get("sport-20261103t060000z") else { panic!("{:?}", snap.keys()) };
        assert_eq!(day.ticks.iter().map(|t| t.op).collect::<Vec<_>>(), [kaboome_core::checklist::Op::Add(25)]);
    }

    // (Nothing that ciphertext in Base64 could contain by chance.)
    let seen = w.google_text();
    for word in ["Swimming", "Lengths", "GOAL:", "3/WEEK", "TICKS:", "sport~", "sport-"] {
        assert!(!seen.contains(word), "{word} in {seen}");
    }
}

/// Three days checked off, the third taken back, with or without an amount on it: the
/// goal is open again on both devices, and so is the rest of the week.
#[test]
fn a_day_taken_back_opens_the_goal_again() {
    for with_amount in [false, true] {
        let w = World::new(if with_amount { "goal-back-amount" } else { "goal-back" });
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add_from_later(sport());
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let of = |d: &str| format!("sport~{d}T060000Z");
        let now = "2026-11-04T08:00:00";
        if with_amount {
            let key = kaboome_core::checklist::parse("- [0/40] Lengths").unwrap()[0].key.clone();
            a.vault.check_line(&of("20261104"), &key, kaboome_core::checklist::Op::Add(25), ts(now)).unwrap();
        }
        for day in ["20261102", "20261103", "20261104"] {
            a.vault.set_task_done(&of(day), true).unwrap();
        }
        a.sync(&w, now);
        b.sync(&w, now);
        for d in [&a, &b] {
            assert_eq!(focus_days(d, now)[0], 9, "reached");
        }
        b.vault.set_task_done(&of("20261104"), false).unwrap();
        b.vault.replan(ts(now)).unwrap();
        assert_eq!(focus_days(&b, now)[..4], [4, 5, 6, 7], "on the device itself");
        b.sync(&w, now);
        a.sync(&w, now);
        for d in [&a, &b] {
            let snap = d.vault.snapshot().unwrap();
            let p = kaboome_core::goal::progress("sport", ts("2026-11-04T07:00:00"), &snap, d.vault.tz()).unwrap();
            assert_eq!((p.done, p.target), (2, 3));
            assert_eq!(focus_days(d, now)[..4], [4, 5, 6, 7]);
        }
        assert_eq!(b.sync(&w, now).pushed, 0, "nothing to correct");
    }
}

/// A day is taken back on one device while the other, offline, adds an amount to it.
/// Neither the amount nor the entry it went into is lost, and both devices agree.
#[test]
fn an_amount_added_offline_to_a_day_taken_back_is_kept() {
    let w = World::new("taken-back-offline");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add_from_later(sport());
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let (day, now) = ("sport~20261104T060000Z", "2026-11-04T08:00:00");
    let key = kaboome_core::checklist::parse("- [0/40] Lengths").unwrap()[0].key.clone();
    a.vault.set_task_done(day, true).unwrap();
    a.sync(&w, now);
    b.sync(&w, now);

    a.vault.set_task_done(day, false).unwrap();
    a.sync(&w, now);
    b.vault.check_line(day, &key, kaboome_core::checklist::Op::Add(25), ts(now)).unwrap();
    b.vault.replan(ts(now)).unwrap();
    for _ in 0..2 {
        b.sync(&w, now);
        a.sync(&w, now);
    }
    for d in [&a, &b] {
        let snap = d.vault.snapshot().unwrap();
        let Some(Item::Task(series)) = snap.get("sport") else { panic!("the series is gone") };
        assert_eq!((series.done_at.len(), series.ticks.len()), (0, 1), "open again, with the amount");
        let Some(Item::Event(entry)) = snap.get("sport-20261104t060000z") else { panic!("the entry is gone") };
        assert_eq!(entry.ticks.len(), 1);
    }
    assert_eq!(a.sync(&w, now).pushed + b.sync(&w, now).pushed, 0, "nothing to correct");
}

/// Both devices take everything back while offline, so the steps add up to less than
/// nothing. The next step counts in full, and once, also if both devices make one.
/// The same for a box that both unchecked or both checked.
#[test]
fn a_step_counts_in_full_after_both_devices_took_everything_back() {
    use kaboome_core::checklist::{self, Op};
    let w = World::new("below-zero");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = sport() else { unreachable!() };
    a.add(Item::Task(Task { goal: None, description: "- [0/40] Lengths\n- [ ] Stretch".into(), ..t }));
    let day = "sport~20261102T060000Z";
    let lines = checklist::parse("- [0/40] Lengths\n- [ ] Stretch").unwrap();
    let step = |d: &mut Device, line: usize, n: i32, now: &str| {
        d.vault.check_line(day, &lines[line].key, Op::Add(n), ts(now)).unwrap();
    };
    let counts = |d: &Device| {
        let snap = d.vault.snapshot().unwrap();
        let Some(Item::Task(t)) = snap.get("sport") else { panic!("the task is gone") };
        let of = |i: usize| checklist::state(&lines[i], &t.ticks, Some(ts("2026-11-02T07:00:00"))).count;
        (of(0), of(1))
    };
    let both = |a: &mut Device, b: &mut Device| {
        for _ in 0..2 {
            a.sync(&w, NOW);
            b.sync(&w, NOW);
        }
    };
    step(&mut a, 0, 20, "2026-11-02T08:00:00");
    step(&mut a, 1, 1, "2026-11-02T08:00:00");
    both(&mut a, &mut b);
    for (d, now) in [(&mut a, "2026-11-02T08:10:00"), (&mut b, "2026-11-02T08:11:00")] {
        step(d, 0, -20, now);
        step(d, 1, -1, now);
    }
    both(&mut a, &mut b);
    assert_eq!((counts(&a), counts(&b)), ((0, 0), (0, 0)));

    // Both go on, again without knowing of each other.
    for (d, now) in [(&mut a, "2026-11-02T08:20:00"), (&mut b, "2026-11-02T08:21:00")] {
        step(d, 0, 10, now);
        step(d, 1, 1, now);
        assert_eq!(counts(d), (10, 1), "on the device itself");
    }
    both(&mut a, &mut b);
    assert_eq!((counts(&a), counts(&b)), ((20, 1), (20, 1)));
    step(&mut a, 1, -1, "2026-11-02T08:30:00");
    both(&mut a, &mut b);
    assert_eq!((counts(&a), counts(&b)), ((20, 0), (20, 0)), "unchecked with one step");
}

/// "Not now" about a free window: quiet on both devices until something else has come in
/// between, and nothing readable about it in any calendar.
#[test]
fn a_dismissed_free_window_is_quiet_on_every_device_until_the_next_one() {
    let w = World::new("free-window");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = sport() else { unreachable!() };
    a.add(Item::Task(Task { goal: None, ..t }));
    let free = |d: &Device, at: &str| d.vault.free_window(ts(at)).unwrap().is_some();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let (now, later) = ("2026-11-02T12:00:00", "2026-11-02T12:05:00");
    assert!(free(&a, now) && free(&b, now));

    a.vault.dismiss_free_window(ts(now), ts(now)).unwrap();
    assert!(!free(&a, later) && free(&b, later), "the other one does not know yet");
    a.sync(&w, later);
    b.sync(&w, later);
    assert!(!free(&b, later));
    for d in [&mut a, &mut b] {
        let idle = d.sync(&w, later);
        assert_eq!((idle.owned_written, idle.owned_deleted), (0, 0), "settled: {idle:?}");
    }
    let records = w.google().events(Cal::Data);
    let marks: Vec<_> = records.iter().filter(|e| e.marker() == Some("marks") && !e.cancelled).collect();
    assert_eq!(marks.len(), 1);
    assert!(!w.google_text().contains("free-window"));

    // An appointment later: the time after it is a new free window.
    let Item::Event(e) = event("lunch") else { unreachable!() };
    b.add(Item::Event(Event { start: ts("2026-11-02T13:00:00"), end: ts("2026-11-02T14:00:00"), ..e }));
    assert!(!free(&b, "2026-11-02T12:30:00"), "still the same one before it");
    assert!(free(&b, "2026-11-02T14:05:00"));
    // The later of two answers counts, and one never lasts for more than a day.
    b.vault.dismiss_free_window(ts("2026-11-02T14:06:00"), ts("2026-11-02T14:06:00")).unwrap();
    b.sync(&w, "2026-11-02T14:07:00");
    a.sync(&w, "2026-11-02T14:08:00");
    assert_eq!(a.vault.free_window_dismissed(ts("2026-11-02T14:08:00")).unwrap(), Some(ts("2026-11-02T14:06:00")));
    assert!(!free(&a, "2026-11-02T14:10:00") && free(&a, "2026-11-03T14:10:00"));
}

/// A device whose clock is ahead says "Not now": the others do not take a time that has
/// not come yet, neither for the free window nor for what `last_ack` holds back, and
/// their own answers count. Nobody writes back and forth.
#[test]
fn a_dismissal_from_a_clock_that_is_ahead_silences_nobody_until_then() {
    let w = World::new("free-window-ahead");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = sport() else { unreachable!() };
    a.add(Item::Task(Task { goal: None, ..t }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let (now, ahead) = ("2026-11-02T12:00:00", "2026-11-02T18:00:00");
    a.vault.dismiss_free_window(ts(ahead), ts(ahead)).unwrap();
    a.sync(&w, ahead);
    b.sync(&w, now);
    assert_eq!(b.vault.free_window_dismissed(ts(now)).unwrap(), None);
    assert!(b.vault.free_window(ts(now)).unwrap().is_some());

    b.vault.dismiss_free_window(ts(now), ts(now)).unwrap();
    assert!(b.vault.free_window(ts("2026-11-02T12:05:00")).unwrap().is_none(), "answered here");
    // It replaces the wrong time, so a third device learns of it, and that is the end of it.
    assert_eq!(b.sync(&w, "2026-11-02T12:05:00").owned_written, 1);
    for _ in 0..2 {
        assert_eq!(a.sync(&w, ahead).owned_written, 0);
        assert_eq!(b.sync(&w, "2026-11-02T12:05:00").owned_written, 0);
    }
    let mut c = w.device("c");
    c.sync(&w, "2026-11-02T12:05:00");
    assert_eq!(c.vault.free_window_dismissed(ts("2026-11-02T12:05:00")).unwrap(), Some(ts(now)));
    // An answer that arrives late does not replace a later one, a time still to come does not
    // stand in the way of a real one.
    b.vault.dismiss_free_window(ts("2026-11-02T11:00:00"), ts("2026-11-02T12:06:00")).unwrap();
    assert_eq!(b.vault.free_window_dismissed(ts("2026-11-02T12:06:00")).unwrap(), Some(ts(now)));
    a.vault.dismiss_free_window(ts("2026-11-02T12:10:00"), ts("2026-11-02T12:10:00")).unwrap();
    assert_eq!(a.vault.free_window_dismissed(ts("2026-11-02T12:11:00")).unwrap(), Some(ts("2026-11-02T12:10:00")));
}

/// `now` of a sync is when it started, and clocks differ a little: an answer given
/// seconds later is no answer from the future, and an older one does not replace it.
#[test]
fn a_dismissal_during_a_sync_or_with_clocks_slightly_apart_is_kept() {
    let w = World::new("free-window-tap");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = sport() else { unreachable!() };
    a.add(Item::Task(Task { goal: None, ..t }));
    a.vault.dismiss_free_window(ts("2026-11-02T12:00:00"), ts("2026-11-02T12:00:00")).unwrap();
    a.sync(&w, "2026-11-02T12:01:00");
    b.sync(&w, "2026-11-02T12:01:00");
    let tap = ts("2026-11-03T12:00:03");
    a.vault.dismiss_free_window(tap, tap).unwrap();
    a.sync(&w, "2026-11-03T12:00:00");
    assert_eq!(a.vault.free_window_dismissed(tap).unwrap(), Some(tap), "given while the sync ran");
    // B's clock is two minutes behind.
    b.sync(&w, "2026-11-03T11:58:00");
    a.sync(&w, "2026-11-03T12:01:00");
    b.sync(&w, "2026-11-03T12:30:00");
    let mut c = w.device("c");
    c.sync(&w, "2026-11-03T12:30:00");
    for d in [&a, &b, &c] {
        assert_eq!(d.vault.free_window_dismissed(ts("2026-11-03T12:30:00")).unwrap(), Some(tap));
        assert!(d.vault.free_window(ts("2026-11-03T12:30:00")).unwrap().is_none());
    }
}

/// A goal set later is kept when an older field changes elsewhere at the same time.
#[test]
fn a_goal_is_merged_like_any_other_field() {
    let w = World::new("goal-merge");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(plain) = sport() else { unreachable!() };
    a.add(Item::Task(Task { goal: None, ..plain }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.vault.set_task_done("sport~20261102T060000Z", true).unwrap();
    b.edit("tasks/sport.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    write_record(&w, &a, "sport", &|ics| ics.replace("RRULE:", "X-KABOOME-GOAL:3/WEEK\r\nRRULE:"));
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    for d in [&a, &b] {
        let t = d.task("sport");
        assert_eq!((t.goal, t.priority, t.done_at.len()), (Some(3), 1, 1));
    }
}

/// A goal is set in the app or in the folder, there after the review, which shows it. It
/// reaches the other device; one that is no number of days is refused.
#[test]
fn a_goal_per_week_can_be_set_and_the_review_shows_it() {
    let w = World::new("goal-set");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(plain) = sport() else { unreachable!() };
    a.vault.save_user_item(&Item::Task(Task { goal: None, ..plain.clone() }), false).unwrap();
    a.vault.save_user_item(&sport(), false).unwrap();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    assert_eq!(b.task("sport").goal, Some(3));

    let file = b.file("tasks/sport.ics");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("3/WEEK", "9/WEEK")).unwrap();
    assert!(matches!(&b.vault.review().unwrap()[..], [kaboome_core::vault::Change::Invalid { .. }]));
    fs::write(&file, text.replace("3/WEEK", "4/WEEK")).unwrap();
    let changes = b.vault.review().unwrap();
    let [kaboome_core::vault::Change::Modified { before, after }] = &changes[..] else { panic!("{changes:?}") };
    let shown = kaboome_core::diff::changes(before, after, b.vault.tz());
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].before.contains('3') && shown[0].after.contains('4'), "{shown:?}");
    b.approve_all();
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    assert_eq!(a.task("sport").goal, Some(4));
}

/// Writes `d`'s version of an item to Google like a sync does, with `change` made
/// to its text. Returns the envelope.
fn write_record(w: &World, d: &Device, uid: &str, change: &dyn Fn(String) -> String) -> String {
    #[derive(serde::Serialize)]
    struct Payload {
        path: String,
        ics: String,
        hlc: String,
    }
    let id = d.keys.opaque_id(&AwsLc, "record", &[uid]);
    let (item, hlc) = d.vault.item_with_clock(uid).unwrap().unwrap();
    let payload = Payload { path: item.rel_path(), ics: change(item.to_ics(d.vault.tz())), hlc };
    let mut bytes = Vec::new();
    ciborium::into_writer(&payload, &mut bytes).unwrap();
    let sealer = kaboome_core::crypto::Sealer { provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    let mut ev = w.google().get(Cal::Data, &id).unwrap();
    ev.description = sealer.seal_compressed("record", &id, &bytes).unwrap();
    let etag = ev.etag.clone();
    w.google().update(Cal::Data, &ev, &etag).unwrap();
    ev.description
}

/// Both devices changed something else; one is too old for the other's record. Once
/// it can read it, both changes are there, whenever the record arrived.
#[test]
fn edits_beside_a_newer_record_are_merged_once_it_can_be_read() {
    for between_pull_and_push in [false, true] {
        let w = World::new("newer-race");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(task("t1"));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        a.edit("tasks/t1.ics", |t| t.replace("Notes nobody should see", "Other notes"));
        std::thread::sleep(std::time::Duration::from_millis(5));
        b.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
        let arrives =
            || write_record(&w, &a, "t1", &|ics| ics.replace("X-KABOOME-DURATION:PT2H", "X-KABOOME-DURATION:a while"));
        let mut api = w.google();
        let mut report = Report::default();
        if !between_pull_and_push {
            arrives();
            api = w.google();
        }
        let mut sync = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        sync.pull(&mut report).unwrap();
        if between_pull_and_push {
            arrives();
        }
        let mut api = w.google();
        Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs }
            .push(ts(NOW), &mut report)
            .unwrap();
        assert_eq!(report.newer.len(), 1);

        write_record(&w, &a, "t1", &|ics| ics);
        b.sync(&w, NOW);
        let t = b.task("t1");
        assert_eq!((t.description.as_str(), t.priority), ("Other notes", 1), "between: {between_pull_and_push}");
    }
}

/// What a newer version wrote: skipped and named, the rest of the sync goes on,
/// and an own edit does not write over it.
#[test]
fn a_record_of_a_newer_version_is_skipped_and_never_written_over() {
    let w = World::new("newer");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    let id = a.keys.opaque_id(&AwsLc, "record", &["t1"]);
    // A duration no present version can read.
    let written =
        write_record(&w, &a, "t1", &|ics| ics.replace("X-KABOOME-DURATION:PT2H", "X-KABOOME-DURATION:a while"));

    a.add(task("t2"));
    a.sync(&w, NOW);
    let r = b.sync(&w, NOW);
    assert_eq!(b.task("t2").summary, SECRET, "the rest arrives");
    assert_eq!(r.newer.len(), 1);
    assert_eq!(r.skipped.len(), 1, "{:?}", r.skipped);
    assert!(r.skipped[0].contains(&id) && !r.skipped[0].contains("a while"), "names the record, not its content");
    assert_eq!(b.task("t1").summary, SECRET, "what the device had stays");

    b.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    let r = b.sync(&w, NOW);
    assert_eq!(r.newer.len(), 1, "listed again until the device is updated");
    assert_eq!(w.google().get(Cal::Data, &id).unwrap().description, written, "not written over");
    assert_eq!(b.task("t1").priority, 1, "the edit waits here");

    // Also after a new personal key, under which the record looks merely foreign.
    let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
    let old = std::mem::replace(&mut b.keys, new.derive(&AwsLc).unwrap());
    let mut api = w.google();
    Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs }
        .reseal_own(&old)
        .unwrap();
    let r = b.sync(&w, NOW);
    assert_eq!(w.google().get(Cal::Data, &id).unwrap().description, written, "nor after a rotation");
    assert_eq!(r.skipped.len(), 1, "still said: {:?}", r.skipped);

    // Once it is in a form this version knows, it is read and sent as ever.
    a.keys = new.derive(&AwsLc).unwrap();
    a.edit("tasks/t1.ics", |t| t.replace("Notes nobody should see", "Other notes"));
    write_record(&w, &a, "t1", &|ics| ics);
    let r = b.sync(&w, NOW);
    assert!(r.newer.is_empty(), "{:?}", r.skipped);
    assert_eq!(b.task("t1").description, "Other notes", "read again");
    b.edit("tasks/t1.ics", |t| t.replace("Other notes", "More notes"));
    assert_eq!(b.sync(&w, NOW).pushed, 1);
}

/// Taking a task out of a block of last night's hours leaves it on that day.
#[test]
fn a_block_after_midnight_belongs_to_the_day_its_hours_began() {
    let w = World::new("night-block");
    let mut a = w.device("a");
    a.add_from_later(Item::State(kaboome_core::model::State {
        uid: kaboome_core::model::FOCUS_HOURS_UID.into(),
        summary: "Working hours".into(),
        description: String::new(),
        start: ts("2026-11-02T00:00:00"),
        end: None,
        rrule: None,
        rules: vec![kaboome_core::model::Rule::decode("focushours=MO,TU/22:00-06:00").unwrap()],
    }));
    let Item::Task(mut t) = task("t1") else { unreachable!() };
    t.duration = SignedDuration::from_hours(5);
    a.add(Item::Task(t));
    let now = ts(NOW);
    a.vault.replan(now).unwrap();
    let snap = a.vault.snapshot().unwrap();
    let block = snap
        .values()
        .find_map(|i| match i {
            Item::Block(b) if b.start >= ts("2026-11-03T00:00:00") => Some(b.clone()),
            _ => None,
        })
        .expect("part of the night is after midnight");
    let tuesday = Some("2026-11-03".parse().unwrap());
    a.vault.commit_task("t1", tuesday, Some(&block.uid), now).unwrap();
    assert_eq!(a.task("t1").day, Some("2026-11-02".parse().unwrap()));
    assert_eq!(a.task("t1").block.as_deref(), Some(block.uid.as_str()));
    let day = kaboome_core::schedule::work_day(&a.vault.states().unwrap(), block.start, a.vault.tz());
    a.vault.commit_task("t1", Some(day), None, now).unwrap();
    assert_eq!((a.task("t1").day, a.task("t1").block), (Some("2026-11-02".parse().unwrap()), None));
}

#[test]
fn edit_wins_over_concurrent_delete() {
    let w = World::new("del");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    b.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:2"));

    a.sync(&w, NOW);
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    assert_eq!(a.task("t1").priority, 2, "the edit survives");
    assert_eq!(b.task("t1").priority, 2);

    // A plain delete without a competing edit propagates.
    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    assert!(!b.vault.snapshot().unwrap().contains_key("t1"));
    assert!(!b.file("tasks/t1.ics").exists());
}

#[test]
fn invitations_become_merged_blockers_in_the_other_account() {
    let w = World::new("blockers");
    let mut a = w.device("a");
    w.invite(Account::WORK, "meeting1", "Board meeting", "2026-11-02T10:00:00", "2026-11-02T11:00:00");
    w.invite(Account::WORK, "meeting2", "Budget round", "2026-11-02T11:00:00", "2026-11-02T12:00:00");
    a.add(Item::Event(Event {
        uid: "doctor".into(),
        account: Account::PRIVATE,
        origin: Origin::Local,
        summary: "Dentist".into(),
        location: "Practice Dr. Example".into(),
        description: String::new(),
        start: ts("2026-11-02T15:00:00"),
        end: ts("2026-11-02T16:00:00"),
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
        ticks: vec![],
        done: vec![],
        also: vec![],
        released: vec![],
        invite: kaboome_core::model::Invite::Private,
        host: None,
        fixed: false,
    }));
    a.sync(&w, NOW);

    // The invitations arrived as native events.
    let snap = a.vault.snapshot().unwrap();
    assert!(snap.values().any(|i| i.summary() == "Board meeting"));
    assert!(a.file("calendars/work/work-meeting1.ics").exists());

    let g = w.google();
    let private_events = g.events(Cal::Primary(Account::PRIVATE));
    let mut spans: Vec<_> =
        private_events.iter().filter(|e| !e.cancelled).map(|e| (e.start, e.end, e.summary.as_str())).collect();
    spans.sort();
    // Two adjacent meetings → one blocker. The encrypted dentist appointment needs a
    // blocker in both accounts: its record sits at the dummy date.
    assert_eq!(
        spans,
        vec![
            (ts("2026-11-02T10:00:00"), ts("2026-11-02T12:00:00"), "Blocked"),
            (ts("2026-11-02T15:00:00"), ts("2026-11-02T16:00:00"), "Blocked"),
        ]
    );
    let work_events: Vec<_> =
        g.events(Cal::Primary(Account::WORK)).into_iter().filter(|e| e.marker() == Some("blocker")).collect();
    assert_eq!(work_events.len(), 1);
    assert_eq!((work_events[0].start, work_events[0].end), (ts("2026-11-02T15:00:00"), ts("2026-11-02T16:00:00")));

    let seen = w.google_text();
    assert!(!seen.contains("Dentist") && !seen.contains("Practice"), "{seen}");

    // The invitation is cancelled: its blocker disappears.
    let mut api = w.google();
    let cur = api.get(Cal::Primary(Account::WORK), "meeting2").unwrap();
    api.delete(Cal::Primary(Account::WORK), "meeting2", &cur.etag).unwrap();
    a.sync(&w, NOW);
    let mut ends: Vec<_> =
        w.google().events(Cal::Primary(Account::PRIVATE)).into_iter().filter(|e| !e.cancelled).map(|e| e.end).collect();
    ends.sort();
    assert_eq!(ends, vec![ts("2026-11-02T11:00:00"), ts("2026-11-02T16:00:00")]);
    assert!(!a.file("calendars/work/work-meeting2.ics").exists());
}

#[test]
fn pressured_tasks_show_up_as_busy_blockers() {
    let w = World::new("pressure");
    let mut a = w.device("a");
    let Item::Task(mut t) = task("t1") else { unreachable!() };
    t.duration = SignedDuration::from_hours(6);
    t.due = Some(ts("2026-11-02T17:00:00"));
    a.add(Item::Task(t));
    a.sync(&w, NOW);
    let private_events: Vec<_> = w
        .google()
        .events(Cal::Primary(Account::PRIVATE))
        .into_iter()
        .filter(|e| e.marker() == Some("blocker"))
        .collect();
    assert!(!private_events.is_empty(), "deadline pressure makes the blocks busy → blocker in the other account");
    // In its own account the block itself is busy; no extra blocker on top.
    let work_events: Vec<_> = w.google().events(Cal::Primary(Account::WORK));
    assert!(!work_events.is_empty());
    assert!(work_events.iter().all(|e| e.summary == "Blocked" && e.busy), "{work_events:?}");
}

#[test]
fn plaintext_events_get_a_real_copy_and_native_edits_go_back() {
    let w = World::new("plain");
    let mut a = w.device("a");
    a.add(Item::Event(Event {
        uid: "run".into(),
        account: Account::WORK,
        origin: Origin::Local,
        summary: "Company run".into(),
        location: "Park".into(),
        description: String::new(),
        start: ts("2026-11-03T17:00:00"),
        end: ts("2026-11-03T18:00:00"),
        all_day: false,
        rrule: None,
        exdates: vec![],
        transp: Transp::Busy,
        encrypt: false,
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
    }));
    w.invite(Account::WORK, "jfmeeting3", "Team sync", "2026-11-03T09:00:00", "2026-11-03T10:00:00");
    a.sync(&w, NOW);

    let work_events = w.google().events(Cal::Primary(Account::WORK));
    assert!(work_events.iter().any(|e| e.summary == "Company run" && e.marker() == Some("plain")));
    assert!(!work_events.iter().any(|e| e.marker() == Some("blocker")), "no duplicate busy block in its own account");

    // Moving the native meeting in the folder moves it at Google, organizer intact.
    a.edit("calendars/work/work-jfmeeting3.ics", |t| {
        t.replace("20261103T080000Z", "20261103T100000Z").replace("20261103T090000Z", "20261103T110000Z")
    });
    a.sync(&w, NOW);
    let jf = w.google().get(Cal::Primary(Account::WORK), "jfmeeting3").unwrap();
    assert_eq!((jf.start, jf.end), (ts("2026-11-03T11:00:00"), ts("2026-11-03T12:00:00")));
    assert_eq!(jf.organizer.as_deref(), Some("mailto:boss@company.example"));
}

#[test]
fn a_device_with_another_key_reads_nothing() {
    let w = World::new("foreign");
    let mut a = w.device("a");
    a.add(task("t1"));
    a.sync(&w, NOW);

    let other = World::new("foreign-key");
    let mut stranger = w.device("stranger");
    stranger.keys = MasterKeys::from_recovery_code(&AwsLc, &other.recovery).unwrap().derive(&AwsLc).unwrap();
    let mut api = w.google();
    let mut report = Report::default();
    let err = Syncer {
        vault: &mut stranger.vault,
        api: &mut api,
        provider: &AwsLc,
        keys: &stranger.keys,
        ivs: &stranger.ivs,
    }
    .pull(&mut report);
    assert!(err.is_err(), "a foreign key must fail, not silently take over data");
    assert!(stranger.vault.snapshot().unwrap().is_empty());
}

#[test]
fn a_meeting_booked_over_a_free_block_moves_the_block_and_its_entry() {
    let w = World::new("move");
    let mut a = w.device("a");
    a.add(task("t1"));
    a.sync(&w, NOW);
    let shown = |w: &World| {
        let mut v: Vec<_> = w
            .google()
            .events(Cal::Primary(Account::WORK))
            .into_iter()
            .filter(|e| !e.cancelled && e.marker() == Some("blocker") && !e.busy)
            .map(|e| (e.start, e.end))
            .collect();
        v.sort();
        v
    };
    let before = shown(&w);
    assert_eq!(before[0].0, ts("2026-11-02T08:00:00"), "no fixed working hours: starting right away");

    // A colleague books exactly that slot (free blocks do not stop them).
    w.invite(Account::WORK, "colleague1", "Alignment", "2026-11-02T08:00:00", "2026-11-02T09:00:00");
    a.sync(&w, NOW);
    let after = shown(&w);
    assert!(after.iter().all(|(s, e)| *e <= ts("2026-11-02T08:00:00") || *s >= ts("2026-11-02T09:00:00")), "{after:?}");
    let total: SignedDuration = after.iter().map(|(s, e)| e.duration_since(*s)).sum();
    assert_eq!(total, SignedDuration::from_hours(2), "the block moved, it did not disappear");
}

#[test]
fn tasks_of_one_day_share_one_focus_entry_linking_to_it() {
    let w = World::new("glue");
    let mut a = w.device("a");
    let Item::Task(mut first) = task("first") else { unreachable!() };
    first.priority = 1;
    first.duration = SignedDuration::from_mins(45);
    let Item::Task(mut second) = task("second") else { unreachable!() };
    second.priority = 2;
    second.duration = SignedDuration::from_mins(30);
    a.add(Item::Task(first));
    a.add(Item::Task(second));
    a.sync(&w, NOW);

    let entries: Vec<_> = w
        .google()
        .events(Cal::Primary(Account::WORK))
        .into_iter()
        .filter(|e| !e.cancelled && e.marker() == Some("blocker"))
        .collect();
    assert_eq!(entries.len(), 1, "two tasks of one day = one focus block = one entry: {entries:?}");
    assert_eq!((entries[0].start, entries[0].end), (ts("2026-11-02T08:00:00"), ts("2026-11-02T09:15:00")));

    // The link points to the focus block; only the key resolves it.
    let snap = a.vault.snapshot().unwrap();
    let first_block = snap
        .values()
        .find_map(|i| {
            if let Item::Block(b) = i
                && b.is_focus()
            {
                Some(b.uid.clone())
            } else {
                None
            }
        })
        .unwrap();
    let link = kaboome_core::sync::deep_link(&a.keys, &AwsLc, &first_block);
    assert!(entries[0].description.ends_with(&format!("App-Link: {link}")), "{}", entries[0].description);
    let r = link.trim_start_matches("kaboome://open/");
    assert!(entries[0].description.contains(&format!("/open/#{r}")));
    assert!(!entries[0].description.contains("first"));
}

/// Planned blocks of a device, to compare plans.
fn blocks(d: &Device) -> Vec<(Timestamp, Timestamp)> {
    let mut v: Vec<_> = d
        .vault
        .snapshot()
        .unwrap()
        .into_values()
        .filter_map(|i| if let Item::Block(b) = i { Some((b.start, b.end)) } else { None })
        .collect();
    v.sort();
    v
}

fn live(w: &World, cal: Cal) -> Vec<RemoteEvent> {
    let mut v: Vec<_> = w.google().events(cal).into_iter().filter(|e| !e.cancelled).collect();
    v.sort_by_key(|e| (e.start, e.id.clone()));
    v
}

#[test]
fn a_phone_without_the_work_login_sees_work_meetings_through_encrypted_copies() {
    let w = World::new("mirror");
    let (mut mac, mut phone) = (w.device("mac"), w.device("phone"));
    w.invite(Account::WORK, "meeting1", "Board meeting", "2026-11-02T08:00:00", "2026-11-02T10:00:00");
    mac.add(task("t1"));
    mac.sync(&w, NOW);

    // The copy sits encrypted in the data calendar: Google learns nothing new there.
    let data = live(&w, Cal::Data);
    assert!(data.iter().any(|e| e.marker() == Some("mirror")));
    assert!(data.iter().all(|e| !e.description.contains("Board") && !e.description.contains("Room 4.12")));

    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    let seen = phone.vault.snapshot().unwrap();
    let meeting = seen.values().find(|i| i.summary() == "Board meeting").expect("event via the copy");
    assert!(matches!(meeting, Item::Event(e) if e.origin == Origin::Google && e.account == Account::WORK));
    assert_eq!(blocks(&phone), blocks(&mac), "both plan with the same picture");
    assert!(blocks(&phone).iter().all(|(s, _)| *s >= ts("2026-11-02T10:00:00")), "not into the meeting");

    // No tug of war: neither device changes anything the other one wrote.
    let blockers = live(&w, Cal::Primary(Account::PRIVATE));
    assert!(blockers.iter().any(|e| e.start == ts("2026-11-02T08:00:00") && e.busy), "{blockers:?}");
    for _ in 0..2 {
        let r = phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
        assert_eq!((r.owned_written, r.owned_deleted, r.pushed), (0, 0, 0), "phone: {r:?}");
        let r = mac.sync(&w, NOW);
        assert_eq!((r.owned_written, r.owned_deleted, r.pushed), (0, 0, 0), "Mac: {r:?}");
    }
    assert_eq!(live(&w, Cal::Primary(Account::PRIVATE)), blockers);

    // Copies are read-only on the phone.
    phone.edit("calendars/work/work-meeting1.ics", |t| t.replace("Board meeting", "Changed"));
    let r = phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert_eq!(r.skipped.len(), 1, "{r:?}");
    assert_eq!(w.google().get(Cal::Primary(Account::WORK), "meeting1").unwrap().summary, "Board meeting");

    // Cancelled in Google: the Mac drops the copy, the phone the meeting.
    let mut api = w.google();
    let cur = api.get(Cal::Primary(Account::WORK), "meeting1").unwrap();
    api.delete(Cal::Primary(Account::WORK), "meeting1", &cur.etag).unwrap();
    mac.sync(&w, NOW);
    assert!(live(&w, Cal::Data).iter().all(|e| e.marker() != Some("mirror")));
    let mut fresh = w.device("phone2");
    fresh.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert!(!fresh.vault.snapshot().unwrap().values().any(|i| i.summary() == "Board meeting"));
}

#[test]
fn signing_out_removes_kaboomes_entries_and_copies_of_that_calendar() {
    let w = World::new("forget");
    let mut mac = w.device("mac");
    w.invite(Account::WORK, "meeting1", "Board meeting", "2026-11-02T08:00:00", "2026-11-02T10:00:00");
    mac.add(task("t1"));
    mac.sync(&w, NOW);
    assert!(live(&w, Cal::Primary(Account::WORK)).iter().any(|e| e.marker() == Some("blocker")));

    let mut api = w.google();
    let mut s = Syncer { vault: &mut mac.vault, api: &mut api, provider: &AwsLc, keys: &mac.keys, ivs: &mac.ivs };
    s.leave_calendar(Account::WORK, true, false).unwrap();
    assert!(live(&w, Cal::Primary(Account::WORK)).iter().all(|e| e.marker().is_none()), "only the meeting stays");
    assert!(live(&w, Cal::Data).iter().all(|e| e.marker() != Some("mirror")));
    assert!(!mac.vault.snapshot().unwrap().values().any(|i| i.summary() == "Board meeting"));

    // Afterwards the Mac works with what it still reaches, without errors.
    let r = mac.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert!(r.skipped.is_empty(), "{r:?}");
    assert!(live(&w, Cal::Primary(Account::PRIVATE)).iter().all(|e| e.start != ts("2026-11-02T08:00:00")));
}

#[test]
fn signing_out_removes_all_blocked_entries_but_keeps_what_google_could_read() {
    let w = World::new("logout");
    let mut mac = w.device("mac");
    w.invite(Account::WORK, "meeting1", "Board meeting", "2026-11-02T08:00:00", "2026-11-02T10:00:00");
    mac.add(task("t1"));
    mac.add(Item::Event(Event {
        uid: "run".into(),
        account: Account::WORK,
        origin: Origin::Local,
        summary: "Company run".into(),
        location: "Park".into(),
        description: String::new(),
        start: ts("2026-11-03T17:00:00"),
        end: ts("2026-11-03T18:00:00"),
        all_day: false,
        rrule: None,
        exdates: vec![],
        transp: Transp::Busy,
        encrypt: false,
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
    }));
    mac.sync(&w, NOW);
    let before = live(&w, Cal::Primary(Account::WORK));
    assert!(before.iter().any(|e| e.marker() == Some("blocker")));

    // A device that never synced (so knows none of the entries) signs out.
    let mut fresh = w.device("fresh");
    let mut api = w.google();
    let mut s = Syncer { vault: &mut fresh.vault, api: &mut api, provider: &AwsLc, keys: &fresh.keys, ivs: &fresh.ivs };
    s.leave_calendar(Account::WORK, true, true).unwrap();

    let after = live(&w, Cal::Primary(Account::WORK));
    assert!(after.iter().all(|e| e.marker() != Some("blocker")), "{after:?}");
    assert!(after.iter().any(|e| e.summary == "Company run" && e.marker() == Some("plain")), "plain text stays");
    assert!(after.iter().any(|e| e.summary == "Board meeting"), "native meeting stays");
}

/// The way out of a calendar whose owner took the access away (#162) is another one.
/// Kaboome says that entries are left there. Being offline is no reason to leave any.
#[test]
fn a_calendar_that_refuses_can_be_exchanged_for_another() {
    use kaboome_core::google::ApiError;
    let refused = ApiError::Refused("403 no access".into());
    let cases = [(false, &refused), (true, &refused), (true, &ApiError::NotFound)];
    for ((reading, refusal), keep_plain) in cases.iter().flat_map(|c| [(*c, false), (*c, true)]) {
        let w = World::new("exchange");
        let mut a = w.device("a");
        a.add(event("dentist"));
        w.invite(Account::WORK, "standup", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
        a.sync(&w, NOW);
        let count = |cal: Cal, kind: &str| live(&w, cal).iter().filter(|e| e.marker() == Some(kind)).count();
        assert_eq!((count(Cal::Primary(Account::WORK), "blocker"), count(Cal::Data, "mirror")), (1, 1));
        let mut forget =
            |answer: ApiError| {
                let mut api = Refusing { google: w.google(), account: Account::WORK, reading, answer };
                Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
                    .leave_calendar(Account::WORK, true, keep_plain)
            };

        assert!(forget(ApiError::Other("offline".into())).is_err(), "tried again later");
        assert_eq!(count(Cal::Data, "mirror"), 1, "nothing is forgotten until then");
        assert!(forget(refusal.clone()).unwrap(), "the user hears that entries are left");
        assert_eq!(count(Cal::Primary(Account::WORK), "blocker"), 1);
        assert_eq!(count(Cal::Data, "mirror"), 0, "the copies of its events for other devices are gone");
        assert!(!a.vault.snapshot().unwrap().values().any(|i| i.summary() == "Standup"), "and its events here");
    }
}

#[test]
fn accounts_sync_between_devices_and_blockers_reach_every_calendar() {
    use kaboome_core::accounts::Provider;
    let w = World::new("accounts");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let acme = a.vault.add_account("ACME GmbH", Provider::Outlook).unwrap();
    assert_eq!(acme.as_str(), "acme-gmbh");
    // A meeting in the third calendar blocks time in both others.
    w.invite(acme, "acme1", "Client meeting", "2026-11-02T13:00:00", "2026-11-02T14:00:00");
    a.sync(&w, NOW);
    a.sync_reaching(&w, NOW, &[Account::PRIVATE, Account::WORK, acme]);
    for cal in [Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)] {
        let blockers: Vec<_> =
            w.google().events(cal).into_iter().filter(|e| !e.cancelled && e.marker() == Some("blocker")).collect();
        assert!(
            blockers.iter().any(|e| (e.start, e.end) == (ts("2026-11-02T13:00:00"), ts("2026-11-02T14:00:00"))),
            "{cal:?}: {blockers:?}"
        );
    }
    assert!(
        w.google()
            .events(Cal::Primary(acme))
            .iter()
            .all(|e| e.marker() != Some("blocker") || e.start != ts("2026-11-02T13:00:00")),
        "no blocker for its own event"
    );

    // Device b learns the list (name, provider) and sees the meeting through the mirror.
    b.sync_reaching(&w, NOW, PRIVATE_ONLY);
    let list = b.vault.account_list().unwrap();
    let info = list.get(acme).expect("account arrives");
    assert_eq!((info.name.as_str(), info.provider), ("ACME GmbH", Provider::Outlook));
    assert!(b.vault.snapshot().unwrap().contains_key("acme-gmbh-acme1"));

    // Renaming on b, removing on a: both end up everywhere.
    b.vault.update_account(Account::WORK, Some("Job"), None).unwrap();
    b.sync_reaching(&w, NOW, PRIVATE_ONLY);
    a.sync(&w, NOW);
    assert_eq!(a.vault.account_label(Account::WORK), "Job");
}

#[test]
fn old_german_layout_is_migrated_without_losing_anything() {
    use rusqlite::{Connection, params};
    let w = World::new("migrate");
    let mut d = w.device("a");
    let local = Item::Event(Event {
        uid: "e1".into(),
        account: Account::PRIVATE,
        origin: Origin::Local,
        summary: "Doctor".into(),
        location: String::new(),
        description: String::new(),
        start: ts("2026-11-03T09:00:00"),
        end: ts("2026-11-03T10:00:00"),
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
        ticks: vec![],
        done: vec![],
        also: vec![],
        released: vec![],
        invite: kaboome_core::model::Invite::Private,
        host: None,
        fixed: false,
    });
    d.add(local);
    d.add(task("t1"));
    w.invite(Account::WORK, "meeting1", "Team sync", "2026-11-02T10:00:00", "2026-11-02T11:00:00");
    w.invite(Account::PRIVATE, "dentist", "Dentist", "2026-11-04T10:00:00", "2026-11-04T11:00:00");
    d.sync(&w, NOW);
    let before = d.vault.snapshot().unwrap();
    assert!(before.contains_key("work-meeting1") && before.contains_key("private-dentist"));
    let dir = d.dir.clone();
    drop(d);

    // Turn the folder into what an older version left behind.
    let data = dir.join("data");
    let legacy = |s: &str| {
        s.replace("calendars/private/", "calendars/privat/")
            .replace("calendars/work/", "calendars/beruflich/")
            .replace("UID:private-", "UID:privat-")
            .replace("UID:work-", "UID:beruflich-")
            .replace("X-KABOOME-ACCOUNT:work", "X-KABOOME-ACCOUNT:beruflich")
            .replace("private-dentist", "privat-dentist")
            .replace("work-meeting1", "beruflich-meeting1")
    };
    for (new, old) in [("private", "privat"), ("work", "beruflich")] {
        let (nd, od) = (data.join("calendars").join(new), data.join("calendars").join(old));
        fs::create_dir_all(&od).unwrap();
        for e in fs::read_dir(&nd).unwrap() {
            let e = e.unwrap();
            let name = legacy(&e.file_name().to_string_lossy());
            fs::write(od.join(name), legacy(&fs::read_to_string(e.path()).unwrap())).unwrap();
            fs::remove_file(e.path()).unwrap();
        }
        fs::remove_dir(&nd).unwrap();
    }
    fs::write(data.join("tasks/t1.ics"), legacy(&fs::read_to_string(data.join("tasks/t1.ics")).unwrap())).unwrap();
    // An unreviewed edit in a native event must survive.
    let pending = data.join("calendars/beruflich/beruflich-meeting1.ics");
    fs::write(
        &pending,
        fs::read_to_string(&pending).unwrap().replace("SUMMARY:Team sync", "SUMMARY:Team sync (moved)"),
    )
    .unwrap();
    let state = dir.join(".kaboome");
    fs::write(state.join("dev-token-privat"), "token").unwrap();
    {
        let db = Connection::open(state.join("state.db")).unwrap();
        for table in ["snapshot", "remote"] {
            let rows: Vec<(String, Option<String>, Option<String>)> = db
                .prepare(&format!("SELECT uid, path, ics FROM {table}"))
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            for (uid, path, ics) in rows {
                db.execute(
                    &format!("UPDATE {table} SET uid = ?1, path = ?2, ics = ?3 WHERE uid = ?4"),
                    params![legacy(&uid), path.map(|p| legacy(&p)), ics.map(|i| legacy(&i)), uid],
                )
                .unwrap();
            }
        }
        for table in ["remote", "owned", "sync_tokens"] {
            db.execute(
                &format!("UPDATE {table} SET calendar = 'privat/primary' WHERE calendar = 'private/primary'"),
                [],
            )
            .unwrap();
            db.execute(
                &format!("UPDATE {table} SET calendar = 'beruflich/primary' WHERE calendar = 'work/primary'"),
                [],
            )
            .unwrap();
            db.execute(
                &format!("UPDATE {table} SET calendar = 'privat/kaboome' WHERE calendar = 'private/kaboome'"),
                [],
            )
            .unwrap();
        }
        db.execute("INSERT INTO meta (key, value) VALUES ('google.email.beruflich', x'61')", []).unwrap();
        db.execute("DELETE FROM meta WHERE key IN ('layout', 'accounts', 'accounts.remote')", []).unwrap();
    }

    let mut v = Vault::open(&dir).unwrap();
    assert!(state.join("state.db.bak-v1").exists());
    assert!(!data.join("calendars/privat").exists() && !data.join("calendars/beruflich").exists());
    assert!(data.join("calendars/private/private-dentist.ics").exists());
    assert!(data.join("calendars/private/e1.ics").exists());
    assert!(state.join("dev-token-private").exists());
    assert_eq!(v.meta("login.email.work").unwrap().as_deref(), Some(&b"a"[..]));
    assert!(v.account_list().unwrap().get(Account::WORK).is_some());
    let after = v.snapshot().unwrap();
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>());
    assert_eq!(after, before);
    // Exactly the pending edit is still pending, under the new UID.
    let review = v.review().unwrap();
    assert_eq!(review.len(), 1, "{review:?}");
    assert!(matches!(&review[0], kaboome_core::vault::Change::Modified { after: Item::Event(e), .. }
        if e.uid == "work-meeting1" && e.summary == "Team sync (moved)"));
    v.reject(&["work-meeting1".into()]).unwrap();

    // Syncing again changes nothing but blocker IDs.
    let keys = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().derive(&AwsLc).unwrap();
    let mut d = Device { vault: v, keys, ivs: IvSequence::new(&AwsLc).unwrap(), dir };
    let r = d.sync(&w, NOW);
    assert_eq!((r.received, r.removed, r.merged), (0, 0, 0), "{r:?}");
    assert_eq!(d.vault.snapshot().unwrap(), before);
}

#[test]
fn removing_a_native_event_deletes_own_ones_and_declines_invitations() {
    let w = World::new("decline");
    let mut a = w.device("a");
    let mut b = w.device("b");
    w.own_native(Account::WORK, "mine1", "Focus time", "2026-11-03T09:00:00", "2026-11-03T10:00:00");
    w.invite_as_guest(Account::WORK, "invite1", "Sales round", "2026-11-03T11:00:00", "2026-11-03T12:00:00");
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let snap = a.vault.snapshot().unwrap();
    assert!(matches!(snap.get("work-invite1"), Some(Item::Event(e)) if e.invited));
    assert!(matches!(snap.get("work-mine1"), Some(Item::Event(e)) if !e.invited));

    // Removed in the app (or approved from the folder): both go at the next sync.
    a.vault.delete_user_item("work-mine1").unwrap();
    fs::remove_file(a.file("calendars/work/work-invite1.ics")).unwrap();
    a.approve_all();
    let r = a.sync(&w, NOW);
    assert_eq!(r.deleted_remote, 2, "{r:?}");

    let mut g = w.google();
    let own = g.get(Cal::Primary(Account::WORK), "mine1").unwrap();
    assert!(own.cancelled, "own event is deleted");
    let inv = g.get(Cal::Primary(Account::WORK), "invite1").unwrap();
    assert!(!inv.cancelled && inv.declined, "invitation is declined, not deleted");

    // A declined invitation stays gone, here and on the other device.
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    for d in [&a, &b] {
        let snap = d.vault.snapshot().unwrap();
        assert!(!snap.contains_key("work-invite1") && !snap.contains_key("work-mine1"));
        assert!(!d.file("calendars/work/work-invite1.ics").exists());
    }
}

fn actual(d: &Device) -> Vec<(Timestamp, Timestamp, BlockStatus)> {
    let mut v: Vec<_> = d
        .vault
        .snapshot()
        .unwrap()
        .into_values()
        .filter_map(|i| match i {
            Item::Block(b) if b.is_actual() => Some((b.start, b.end, b.status)),
            _ => None,
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v
}

#[test]
fn real_work_reaches_other_devices_but_never_google() {
    let w = World::new("work");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    // Started on the laptop, seen running on the phone, paused there.
    a.vault.start_work("t1", ts("2026-11-02T08:10:00")).unwrap();
    a.sync(&w, "2026-11-02T08:10:00");
    b.sync(&w, "2026-11-02T08:30:00");
    assert_eq!(actual(&b), vec![(ts("2026-11-02T08:10:00"), ts("2026-11-02T08:10:00"), BlockStatus::Running)]);
    b.vault.stop_work(ts("2026-11-02T09:10:00")).unwrap();
    b.sync(&w, "2026-11-02T09:10:00");
    a.sync(&w, "2026-11-02T09:10:00");
    assert_eq!(actual(&a), vec![(ts("2026-11-02T08:10:00"), ts("2026-11-02T09:10:00"), BlockStatus::Worked)]);
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap(), "both devices equal");
    // One hour of two is done: one more hour of focus time lies ahead (the rest
    // of the block under way plus what is added, in quarter hours).
    let at = ts("2026-11-02T09:10:00");
    let ahead: SignedDuration = a
        .vault
        .snapshot()
        .unwrap()
        .into_values()
        .filter_map(|i| match i {
            Item::Block(b) if b.is_focus() && b.end > at => Some(b.end.duration_since(b.start.max(at))),
            _ => None,
        })
        .sum();
    assert!(ahead >= SignedDuration::from_hours(1) && ahead <= SignedDuration::from_mins(75), "{ahead:?}");

    // Google and Outlook only learn about what is still ahead.
    let now = ts("2026-11-02T09:10:00");
    for cal in [Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)] {
        let shown = live(&w, cal);
        assert!(!shown.is_empty() || cal == Cal::Primary(Account::PRIVATE));
        assert!(shown.iter().all(|e| e.end > now), "the past stays in Kaboome: {shown:?}");
    }
}

#[test]
fn whatever_kaboome_put_into_a_calendar_goes_once_it_is_over() {
    let w = World::new("past");
    let mut a = w.device("a");
    a.add(Item::Event(Event {
        uid: "plain".into(),
        account: Account::WORK,
        origin: Origin::Local,
        summary: "Openly visible".into(),
        location: String::new(),
        description: String::new(),
        start: ts("2026-11-02T10:00:00"),
        end: ts("2026-11-02T11:00:00"),
        all_day: false,
        rrule: None,
        exdates: vec![],
        transp: Transp::Busy,
        encrypt: false,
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
    }));
    w.invite(Account::PRIVATE, "meeting9", "Doctor", "2026-11-02T12:00:00", "2026-11-02T13:00:00");
    a.sync(&w, NOW);
    let work = live(&w, Cal::Primary(Account::WORK));
    assert!(work.iter().any(|e| e.marker() == Some("plain")), "{work:?}");
    assert!(work.iter().any(|e| e.marker() == Some("blocker")), "{work:?}");

    // Evening: copy and blocker are gone, the native event stays where it is.
    a.sync(&w, "2026-11-02T18:00:00");
    let work = live(&w, Cal::Primary(Account::WORK));
    assert!(work.is_empty(), "{work:?}");
    assert_eq!(live(&w, Cal::Primary(Account::PRIVATE)).len(), 1, "native stays");
}

#[test]
fn a_full_listing_drops_native_events_the_provider_no_longer_has() {
    let w = World::new("relist");
    let mut d = w.device("a");
    w.invite(Account::WORK, "ghost1", "Cancelled series", "2026-11-03T08:00:00", "2026-11-03T08:15:00");
    w.invite(Account::WORK, "keep1", "Stays", "2026-11-03T09:00:00", "2026-11-03T10:00:00");
    d.sync(&w, NOW);
    assert!(d.vault.snapshot().unwrap().contains_key("work-ghost1"));

    // Deleted without any tombstone reaching this device; an incremental sync keeps it.
    w.google().purge(Cal::Primary(Account::WORK), "ghost1").unwrap();
    d.sync(&w, NOW);
    assert!(d.vault.snapshot().unwrap().contains_key("work-ghost1"));

    // The next full listing removes it (file included), and only it.
    d.vault.reset_sync_tokens().unwrap();
    let r = d.sync(&w, NOW);
    let snap = d.vault.snapshot().unwrap();
    assert!(!snap.contains_key("work-ghost1") && snap.contains_key("work-keep1"), "{r:?}");
    assert!(!d.file("calendars/work/work-ghost1.ics").exists());
}

/// One person's view: their own Google (private and data calendar) plus a
/// calendar shared with others, which they call `local` and the shared mock
/// knows as `shared`.
struct Person {
    own: MockGoogle,
    shared: MockGoogle,
    local: Account,
}

fn shared_id() -> Account {
    Account::new("family").unwrap()
}

fn event(uid: &str) -> Item {
    Item::Event(Event {
        uid: uid.into(),
        account: Account::PRIVATE,
        origin: Origin::Local,
        summary: "Dentist".into(),
        location: String::new(),
        description: String::new(),
        start: ts("2026-11-02T15:00:00"),
        end: ts("2026-11-02T16:00:00"),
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
        ticks: vec![],
        done: vec![],
        also: vec![],
        released: vec![],
        invite: kaboome_core::model::Invite::Private,
        host: None,
        fixed: false,
    })
}

impl Person {
    fn map(&self, cal: Cal) -> Option<Cal> {
        (cal == Cal::Primary(self.local)).then_some(Cal::Primary(shared_id()))
    }
}

impl CalendarApi for Person {
    fn connected(&self, a: Account) -> bool {
        a == self.local || a == Account::PRIVATE
    }
    fn binding(&self, a: Account) -> Option<String> {
        self.own.binding(a)
    }
    fn list(
        &mut self,
        cal: Cal,
        token: Option<&str>,
    ) -> Result<kaboome_core::google::Page, kaboome_core::google::ApiError> {
        match self.map(cal) {
            Some(c) => self.shared.list(c, token),
            None => self.own.list(cal, token),
        }
    }
    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, kaboome_core::google::ApiError> {
        match self.map(cal) {
            Some(c) => self.shared.get(c, id),
            None => self.own.get(cal, id),
        }
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, kaboome_core::google::ApiError> {
        match self.map(cal) {
            Some(c) => self.shared.insert(c, ev),
            None => self.own.insert(cal, ev),
        }
    }
    fn update(
        &mut self,
        cal: Cal,
        ev: &RemoteEvent,
        etag: &str,
    ) -> Result<RemoteEvent, kaboome_core::google::ApiError> {
        match self.map(cal) {
            Some(c) => self.shared.update(c, ev, etag),
            None => self.own.update(cal, ev, etag),
        }
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Result<(), kaboome_core::google::ApiError> {
        match self.map(cal) {
            Some(c) => self.shared.delete(c, id, etag),
            None => self.own.delete(cal, id, etag),
        }
    }
}

struct Member {
    world: World,
    device: Device,
    local: Account,
}

impl Member {
    fn new(name: &str, group_name: &str) -> Member {
        let world = World::new(name);
        let device = world.device("laptop");
        let local = Account::new(group_name).unwrap();
        device.vault.update_account(local, Some(group_name), None).unwrap();
        Member { world, device, local }
    }

    fn api(&self, shared: &std::path::Path) -> Person {
        Person { own: self.world.google(), shared: MockGoogle::open(shared).unwrap(), local: self.local }
    }

    fn sync(&mut self, shared: &std::path::Path, now: &str) -> Report {
        let mut api = self.api(shared);
        let d = &mut self.device;
        let mut report = Report::default();
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.pull(&mut report).unwrap();
        s.vault.replan(ts(now)).unwrap();
        s.push(ts(now), &mut report).unwrap();
        report
    }

    fn set_key(&self, key: &MasterKeys) {
        let sealed =
            kaboome_core::group::seal_key(&AwsLc, &self.device.keys, &self.device.ivs, self.local, key).unwrap();
        self.device.vault.set_group_key(self.local, Some(sealed)).unwrap();
    }

    /// Accepts an invitation found in the shared calendar.
    fn join(&self, shared: &std::path::Path, code: &str, now: &str) -> String {
        let (t, _cal) = kaboome_core::group::parse_code(code).unwrap();
        let mut api = self.api(shared);
        let id = kaboome_core::group::invite_id(&AwsLc, &t);
        let ev = api.get(Cal::Primary(self.local), &id).unwrap();
        let key = kaboome_core::group::accept(&AwsLc, &t, &ev, ts(now)).unwrap();
        api.delete(Cal::Primary(self.local), &id, &ev.etag).unwrap();
        self.set_key(&key);
        kaboome_core::group::check_code(&AwsLc, &t)
    }

    fn items(&self) -> Vec<Item> {
        self.device.vault.snapshot().unwrap().into_values().collect()
    }
}

#[test]
fn a_group_shares_its_tasks_through_the_shared_calendar() {
    let shared_dir = World::new("shared");
    let shared = shared_dir.root.join("shared.cbor");
    let (mut a, mut b) = (Member::new("alex", "family"), Member::new("sam", "home"));

    // Alex makes the shared calendar a group and invites Sam in person.
    let key = MasterKeys::generate(&AwsLc).unwrap();
    a.set_key(&key);
    let inv = kaboome_core::group::invite(&AwsLc, &key, "family@group.calendar.google.com", ts(NOW)).unwrap();
    MockGoogle::open(&shared).unwrap().insert(Cal::Primary(shared_id()), &inv.event).unwrap();
    assert_eq!(b.join(&shared, &inv.code, "2026-11-02T08:02:00"), inv.check, "both see the same check code");

    // A shared shopping list entry, created by Alex.
    let Item::Task(mut t) = task("shop") else { unreachable!() };
    (t.account, t.summary, t.day) = (a.local, "Groceries".into(), None);
    a.device.add(Item::Task(t));
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    let Some(Item::Task(seen)) = b.items().into_iter().find(|i| i.uid() == "shop") else { panic!("Sam sees it") };
    assert_eq!((seen.account, seen.summary.as_str()), (b.local, "Groceries"), "under Sam's own name for the group");
    let text: String = MockGoogle::open(&shared)
        .unwrap()
        .events(Cal::Primary(shared_id()))
        .iter()
        .map(|e| format!("{} {} {:?}\n", e.summary, e.description, e.private))
        .collect();
    assert!(!text.contains("Groceries") && !text.contains(SECRET), "Google reads nothing: {text}");

    // Sam takes it on for Monday: focus time only in Sam's plan.
    b.device.vault.commit_task("shop", Some("2026-11-02".parse().unwrap()), None, ts(NOW)).unwrap();
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    let Some(Item::Task(at_a)) = a.items().into_iter().find(|i| i.uid() == "shop") else { panic!() };
    assert!(at_a.by.is_some() && at_a.by == b.device.vault.member().unwrap());
    let focus = |m: &Member| m.items().iter().filter(|i| matches!(i, Item::Block(bl) if bl.is_focus())).count();
    assert_eq!(focus(&a), 0, "Alex reserves nothing for what Sam took on");
    assert!(focus(&b) > 0);

    // Sam does it: the task is gone for both, the record of the work stays.
    b.device.vault.start_work("shop", ts("2026-11-02T08:10:00")).unwrap();
    b.device.vault.finish_task("shop", None, ts("2026-11-02T08:40:00")).unwrap();
    b.sync(&shared, "2026-11-02T08:40:00");
    a.sync(&shared, "2026-11-02T08:40:00");
    assert!(!a.items().iter().any(|i| i.uid() == "shop"));
    assert!(a.items().iter().any(|i| matches!(i, Item::Block(bl) if bl.is_for("shop") && bl.account == a.local)));
    assert_eq!(focus(&a), 0, "focus time stays personal");

    // Alex's busy time shows in the group for Sam, without content, and Sam's
    // sync leaves Alex's entries alone.
    a.device.add(event("dentist"));
    a.sync(&shared, "2026-11-02T09:00:00");
    b.sync(&shared, "2026-11-02T09:00:00");
    let busy: Vec<_> = b
        .items()
        .into_iter()
        .filter_map(|i| match i {
            Item::Event(e) if e.account == b.local && e.origin == Origin::Google => Some(e),
            _ => None,
        })
        .collect();
    assert_eq!(busy.len(), 1, "{busy:?}");
    assert_eq!((busy[0].start, busy[0].transp, busy[0].editable), (ts("2026-11-02T15:00:00"), Transp::Free, false));
    a.sync(&shared, "2026-11-02T09:00:00");
    let blockers = MockGoogle::open(&shared).unwrap().events(Cal::Primary(shared_id()));
    assert!(blockers.iter().any(|e| !e.cancelled && e.start == ts("2026-11-02T15:00:00")), "still there");

    // Alex rotates the key: Sam reads nothing new until invited again.
    let rotated = key.rotated(&AwsLc).unwrap();
    a.set_key(&rotated);
    {
        let mut api = a.api(&shared);
        let d = &mut a.device;
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.reseal(Cal::Primary(a.local)).unwrap();
    }
    let Item::Task(mut t2) = task("bins") else { unreachable!() };
    (t2.account, t2.day) = (a.local, None);
    a.device.add(Item::Task(t2));
    a.sync(&shared, "2026-11-02T10:00:00");
    let r = b.sync(&shared, "2026-11-02T10:00:00");
    assert!(r.unreadable > 0);
    assert!(!b.items().iter().any(|i| i.uid() == "bins"));
    let again =
        kaboome_core::group::invite(&AwsLc, &rotated, "family@group.calendar.google.com", ts("2026-11-02T10:00:00"))
            .unwrap();
    MockGoogle::open(&shared).unwrap().insert(Cal::Primary(shared_id()), &again.event).unwrap();
    b.join(&shared, &again.code, "2026-11-02T10:01:00");
    {
        let mut api = b.api(&shared);
        let d = &mut b.device;
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.reseal(Cal::Primary(b.local)).unwrap();
    }
    let r = b.sync(&shared, "2026-11-02T10:02:00");
    assert_eq!(r.unreadable, 0);
    assert!(b.items().iter().any(|i| i.uid() == "bins"));
}

#[test]
fn a_damaged_record_is_skipped_and_sent_again_by_a_device_that_has_it() {
    let w = World::new("damaged");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);

    // Cut the end off the task's sealed record, as an older version's oversized record was.
    let mut g = w.google();
    let id = a.keys.opaque_id(&AwsLc, "record", &["t1"]);
    let mut rec = g.events(Cal::Data).into_iter().find(|e| e.id == id).unwrap();
    let etag = rec.etag.clone();
    rec.description.truncate(rec.description.len() - 8);
    rec.private.retain(|k, _| k == "kb");
    g.update(Cal::Data, &rec, &etag).unwrap();

    // b never had it: skipped, named, and the sync goes on.
    let r = b.sync(&w, NOW);
    assert!(r.skipped.iter().any(|s| s.contains(&rec.id)), "{r:?}");
    assert!(!b.vault.snapshot().unwrap().contains_key("t1"));

    // a has it: sends its version again over the damaged one.
    let r = a.sync(&w, NOW);
    assert!(r.skipped.iter().any(|s| s.contains(&rec.id)) && r.pushed >= 1, "{r:?}");
    let r = b.sync(&w, NOW);
    assert_eq!(b.task("t1").summary, SECRET, "{r:?}");
    assert!(a.sync(&w, NOW).skipped.is_empty());
}

#[test]
fn a_damaged_record_of_an_item_both_devices_make_is_written_over() {
    let w = World::new("damaged-block");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);

    // The block planned for t1: its UID is derived, so b plans the same one.
    let mut g = w.google();
    let task_id = a.keys.opaque_id(&AwsLc, "record", &["t1"]);
    let mut rec = g
        .events(Cal::Data)
        .into_iter()
        .find(|e| e.marker() == Some("record") && e.id != task_id)
        .expect("a block record");
    let etag = rec.etag.clone();
    rec.description.truncate(rec.description.len() - 8);
    rec.private.retain(|k, _| k == "kb");
    g.update(Cal::Data, &rec, &etag).unwrap();

    // b gets t1, plans its block and writes it over the damaged one.
    let r = b.sync(&w, NOW);
    assert!(r.skipped.iter().any(|s| s.contains(&rec.id)) && r.pushed >= 1, "{r:?}");
    assert!(b.sync(&w, NOW).skipped.is_empty());
    assert!(a.sync(&w, NOW).skipped.is_empty());
}

/// Cuts the end off a sealed record, as it stands at the provider.
fn damage(w: &World, id: &str) {
    damage_in(w, Cal::Data, id);
}

fn damage_in(w: &World, cal: Cal, id: &str) {
    let mut g = w.google();
    let mut rec = g.events(cal).into_iter().find(|e| e.id == id).expect("the record");
    let etag = rec.etag.clone();
    rec.description.truncate(rec.description.len() - 8);
    rec.private.retain(|k, _| k == "kb");
    g.update(cal, &rec, &etag).unwrap();
}

fn record_id(d: &Device, uid: &str) -> String {
    d.keys.opaque_id(&AwsLc, "record", &[uid])
}

/// b edited the task and sent it, then the record was damaged. a, which still has
/// the version before, writes over it. Neither b's edit nor an own one of a is lost.
#[test]
fn writing_over_a_damaged_record_does_not_undo_an_edit_of_another_device() {
    for a_edits_too in [false, true] {
        let w = World::new("damaged-newer");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(task("t1"));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        b.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from B"));
        b.sync(&w, NOW);
        if a_edits_too {
            std::thread::sleep(std::time::Duration::from_millis(5));
            a.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
        }
        let id = record_id(&a, "t1");
        damage(&w, &id);

        let r = a.sync(&w, NOW);
        assert!(r.skipped.iter().any(|s| s.contains(&id)), "named: {r:?}");
        b.sync(&w, NOW);
        a.sync(&w, NOW);
        let priority = if a_edits_too { 1 } else { 3 };
        for d in [&a, &b] {
            let t = d.task("t1");
            assert_eq!((t.summary.as_str(), t.priority), ("Title from B", priority));
        }
        assert!(b.sync(&w, NOW).skipped.is_empty() && a.sync(&w, NOW).skipped.is_empty());
    }
}

/// v0 is known to X, v1 to Y, v2 only to Z, whose record gets damaged. X writes over it.
/// Whoever syncs next, and whatever X changes before or after that: Z's title stays, and
/// so does X's priority. Then the sync comes to rest.
#[test]
fn no_edit_is_lost_among_three_devices_and_a_damaged_record() {
    for order in [["y", "z"], ["z", "y"]] {
        for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = format!("{order:?}, x edits before: {before}, after: {after}");
            let w = World::new("damaged-three");
            let [mut x, mut y, mut z] = ["x", "y", "z"].map(|n| w.device(n));
            x.add(task("t1"));
            for d in [&mut x, &mut y, &mut z] {
                d.sync(&w, NOW);
            }
            z.edit("tasks/t1.ics", |t| t.replace(SECRET, "First title"));
            z.sync(&w, NOW);
            y.sync(&w, NOW);
            z.edit("tasks/t1.ics", |t| t.replace("First title", "Second title"));
            z.sync(&w, NOW);
            damage(&w, &record_id(&x, "t1"));
            std::thread::sleep(std::time::Duration::from_millis(5));

            if before {
                x.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:2"));
            }
            x.sync(&w, NOW);
            if after {
                // Another write before anyone else heard of the damage.
                let was = if before { "PRIORITY:2" } else { "PRIORITY:3" };
                x.edit("tasks/t1.ics", |t| t.replace(was, "PRIORITY:1"));
                x.sync(&w, NOW);
            }
            for _ in 0..3 {
                for d in order.into_iter().chain(["x"]) {
                    match d {
                        "x" => &mut x,
                        "y" => &mut y,
                        _ => &mut z,
                    }
                    .sync(&w, NOW);
                }
            }
            let priority = if after {
                1
            } else if before {
                2
            } else {
                3
            };
            for d in [&x, &y, &z] {
                let t = d.task("t1");
                assert_eq!((t.summary.as_str(), t.priority), ("Second title", priority), "{case}");
            }
            for d in [&mut x, &mut y, &mut z] {
                let r = d.sync(&w, NOW);
                assert!(r.pushed == 0 && r.received == 0 && r.merged == 0 && r.skipped.is_empty(), "{case}: {r:?}");
            }
        }
    }
}

/// What the damaged record held may have been an edit, and an edit beats a deletion.
#[test]
fn a_deletion_does_not_go_over_a_damaged_record() {
    let w = World::new("damaged-deleted");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    b.sync(&w, NOW);
    let id = record_id(&a, "t1");
    damage(&w, &id);

    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    let r = a.sync(&w, NOW);
    assert!(r.skipped.iter().any(|s| s.contains(&id)), "{r:?}");
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    assert_eq!((a.task("t1").priority, b.task("t1").priority), (1, 1), "the edit survives");

    // On its own, the device repairs the record; deleting again then goes through.
    damage(&w, &id);
    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    let r = a.sync(&w, NOW);
    assert!(r.pushed == 1 && a.vault.snapshot().unwrap().contains_key("t1"), "back and repaired at once: {r:?}");
    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    a.sync(&w, NOW);
    assert!(live(&w, Cal::Data).iter().all(|e| e.id != id), "deleted the second time");
    b.sync(&w, NOW);
    assert!(!a.vault.snapshot().unwrap().contains_key("t1") && !b.vault.snapshot().unwrap().contains_key("t1"));
}

/// The block of a task that is gone, with a damaged record.
#[test]
fn a_dropped_block_with_a_damaged_record_goes_away() {
    let w = World::new("damaged-dropped");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let block =
        a.vault.snapshot().unwrap().into_values().find(|i| matches!(i, Item::Block(_))).unwrap().uid().to_owned();
    damage(&w, &record_id(&a, &block));
    fs::remove_file(a.file("tasks/t1.ics")).unwrap();
    a.approve_all();
    a.vault.replan(ts(NOW)).unwrap();
    for n in 0..2 {
        let r = a.sync(&w, NOW);
        let q = b.sync(&w, NOW);
        let has = [&a, &b].map(|d| d.vault.snapshot().unwrap().contains_key(&block));
        assert_eq!(has, [false; 2], "round {n}: {r:?} {q:?}");
        assert_eq!((r.unreadable, q.unreadable), (0, 0), "round {n}: known, and removed: {r:?} {q:?}");
        // The damage is reported once, by the device that found it.
        assert!((n == 0 || r.skipped.is_empty()) && q.skipped.is_empty(), "round {n}: {r:?} {q:?}");
    }
    assert!(live(&w, Cal::Data).iter().all(|e| e.id != record_id(&a, &block)), "the record is gone");
}

/// A device that plans a block anew over the damaged record does not know that it
/// was moved by hand; the device that moved it does.
#[test]
fn a_block_moved_by_hand_survives_being_planned_over_its_damaged_record() {
    let w = World::new("damaged-moved");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    let blocks = |d: &Device| -> Vec<kaboome_core::model::Block> {
        let snap = d.vault.snapshot().unwrap();
        snap.into_values().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).collect()
    };
    let mut moved = blocks(&a).remove(0);
    let day = SignedDuration::from_hours(6);
    (moved.start, moved.end, moved.pinned) = (moved.start + day, moved.end + day, true);
    a.vault.save_user_item(&Item::Block(moved.clone()), false).unwrap();
    a.sync(&w, NOW);
    damage(&w, &record_id(&a, &moved.uid));

    b.sync(&w, NOW);
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    assert_eq!(blocks(&a), blocks(&b));
    assert!(blocks(&a).iter().any(|x| x.pinned && x.start == moved.start), "{:?}", blocks(&a));
}

/// The device with the newer version is the one that repairs the record: one that
/// still has the version before takes it, with or without an edit of its own.
#[test]
fn a_record_repaired_with_a_newer_version_reaches_a_device_that_was_behind() {
    for a_edits_too in [false, true] {
        let w = World::new("damaged-behind");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(task("t1"));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        b.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from B"));
        b.sync(&w, NOW);
        damage(&w, &record_id(&a, "t1"));
        b.sync(&w, NOW);
        if a_edits_too {
            a.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
        }
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let priority = if a_edits_too { 1 } else { 3 };
        for d in [&a, &b] {
            assert_eq!((d.task("t1").summary.as_str(), d.task("t1").priority), ("Title from B", priority));
        }
    }
}

/// The other device repairs the record while this one is about to: still a merge of
/// two edits of the same version, not one version instead of the other.
#[test]
fn a_record_repaired_meanwhile_is_merged_with_the_edit_made_here() {
    let w = World::new("damaged-repaired");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from B"));
    b.sync(&w, NOW);
    std::thread::sleep(std::time::Duration::from_millis(5));
    a.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    damage(&w, &record_id(&a, "t1"));

    let mut report = Report::default();
    Syncer { vault: &mut a.vault, api: &mut w.google(), provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .pull(&mut report)
        .unwrap();
    b.sync(&w, NOW);
    Syncer { vault: &mut a.vault, api: &mut w.google(), provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .push(ts(NOW), &mut report)
        .unwrap();
    b.sync(&w, NOW);
    for d in [&a, &b] {
        assert_eq!((d.task("t1").summary.as_str(), d.task("t1").priority), ("Title from B", 1));
    }
}

/// Sealed with a key this device lacks is not damaged: a device that has not heard
/// of a rotation must not write its old version over it.
#[test]
fn a_record_sealed_with_a_newer_key_is_never_written_over() {
    let w = World::new("newer-key");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);

    // The other device rotated the key: the same IDs, another encryption.
    let old = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap();
    a.edit("tasks/t1.ics", |t| t.replace(SECRET, "Title from A"));
    let before = std::mem::replace(&mut a.keys, old.rotated(&AwsLc).unwrap().derive(&AwsLc).unwrap());
    Syncer { vault: &mut a.vault, api: &mut w.google(), provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .reseal_own(&before)
        .unwrap();
    a.sync(&w, NOW);
    let id = record_id(&a, "t1");
    let sealed = |w: &World| w.google().events(Cal::Data).into_iter().find(|e| e.id == id).unwrap().description;
    let before = sealed(&w);

    b.edit("tasks/t1.ics", |t| t.replace("PRIORITY:3", "PRIORITY:1"));
    let r = b.sync(&w, NOW);
    assert_eq!(sealed(&w), before, "left alone");
    assert!(r.skipped.iter().any(|s| s.contains(&id)), "named: {r:?}");
    assert_eq!(b.task("t1").priority, 1, "the edit waits here");
}

#[test]
fn a_record_too_long_for_one_description_is_split_and_put_together_again() {
    let w = World::new("split");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    // Notes that do not compress well: ~24 KB of random hex.
    let mut noise = [0u8; 12 * 1024];
    AwsLc.random(&mut noise).unwrap();
    let notes = data_encoding::HEXLOWER.encode(&noise);
    let Item::Task(mut t) = task("big") else { unreachable!() };
    t.description = notes.clone();
    a.add(Item::Task(t));
    let r = a.sync(&w, NOW);
    assert!(r.skipped.is_empty(), "{r:?}");
    let rec = w.google().events(Cal::Data).into_iter().find(|e| e.private.contains_key("kp1")).expect("split");
    assert!(rec.description.len() <= 8192 && rec.private.values().all(|v| v.len() <= 1024));

    b.sync(&w, NOW);
    assert_eq!(b.task("big").description, notes);
}

#[test]
fn an_event_also_shows_in_further_calendars_busy_or_with_details() {
    let w = World::new("also");
    let mut a = w.device("a");
    let acme = Account::new("acme").unwrap();
    a.vault.update_account(acme, Some("ACME"), None).unwrap();
    let three = [Account::PRIVATE, Account::WORK, acme];
    let live_in = |cal: Account| -> Vec<RemoteEvent> { live(&w, Cal::Primary(cal)) };
    let copies = |cal: Account| -> Vec<RemoteEvent> {
        live_in(cal).into_iter().filter(|e| e.marker() == Some("plain")).collect()
    };
    let blockers = |cal: Account| -> Vec<RemoteEvent> {
        live_in(cal).into_iter().filter(|e| e.marker() == Some("blocker") && e.busy).collect()
    };

    // A private lunch, with details in work and (explicitly) busy at ACME.
    let Item::Event(mut lunch) = event("lunch") else { unreachable!() };
    (lunch.summary, lunch.location) = ("Lunch with Kim".into(), "Bistro".into());
    lunch.also = vec![(acme, Visibility::Busy), (Account::WORK, Visibility::Details)];
    // Details at a provider need the explicit confirmation.
    a.vault.propose(&Item::Event(lunch.clone())).unwrap();
    assert!(a.vault.approve(&["lunch".into()], false).is_err(), "plaintext needs a confirmation");
    a.approve_all();
    let text = fs::read_to_string(a.file("calendars/private/lunch.ics")).unwrap();
    assert!(text.contains("X-KABOOME-ALSO:acme=BUSY,work=DETAILS"), "{text}");
    a.sync_reaching(&w, NOW, &three);

    let work = copies(Account::WORK);
    assert_eq!(work.len(), 1, "{work:?}");
    assert_eq!((work[0].summary.as_str(), work[0].location.as_str()), ("Lunch with Kim", "Bistro"));
    assert_eq!((work[0].start, work[0].end), (ts("2026-11-02T15:00:00"), ts("2026-11-02T16:00:00")));
    assert!(blockers(Account::WORK).is_empty(), "the copy shows the time; no blocker on top");
    assert!(copies(acme).is_empty() && blockers(acme).len() == 1, "busy only");
    assert!(copies(Account::PRIVATE).is_empty(), "the home calendar keeps it encrypted");
    let outside_work: String = [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(acme)]
        .into_iter()
        .flat_map(|c| live(&w, c))
        .map(|e| format!("{} {} {}\n", e.summary, e.description, e.location))
        .collect();
    assert!(!outside_work.contains("with Kim") && !outside_work.contains("Bistro"), "{outside_work}");

    // Another device takes it over with the field and leaves the copy as it is.
    let mut b = w.device("b");
    b.vault.update_account(acme, Some("ACME"), None).unwrap();
    b.sync_reaching(&w, NOW, &three);
    let Some(Item::Event(at_b)) = b.vault.snapshot().unwrap().remove("lunch") else { panic!("b has it") };
    assert_eq!(at_b.also, lunch.also);
    assert_eq!(copies(Account::WORK).len(), 1, "one copy, not one per device");

    // A change in the copy at the provider is ignored; an edit in Kaboome follows.
    {
        let mut g = w.google();
        let mut c = copies(Account::WORK).remove(0);
        c.summary = "Changed at Google".into();
        let etag = c.etag.clone();
        g.update(Cal::Primary(Account::WORK), &c, &etag).unwrap();
    }
    a.edit("calendars/private/lunch.ics", |t| t.replace("Lunch with Kim", "Lunch with Kim and Lou"));
    a.sync_reaching(&w, NOW, &three);
    let work = copies(Account::WORK);
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].summary, "Lunch with Kim and Lou");

    // Moved between targets: details now at ACME, work only busy.
    a.edit("calendars/private/lunch.ics", |t| t.replace("acme=BUSY,work=DETAILS", "acme=DETAILS"));
    a.sync_reaching(&w, NOW, &three);
    assert!(copies(Account::WORK).is_empty() && blockers(Account::WORK).len() == 1, "work: busy again");
    assert_eq!(copies(acme).len(), 1);
    assert!(blockers(acme).is_empty());

    // A device without the ACME login leaves that copy alone.
    let mut phone = w.device("phone");
    phone.vault.update_account(acme, Some("ACME"), None).unwrap();
    phone.sync_reaching(&w, NOW, &[Account::PRIVATE, Account::WORK]);
    assert_eq!(copies(acme).len(), 1, "not removed by a device that cannot reach it");

    // Removing the ACME calendar takes it out of the event, and its copy goes.
    a.vault.remove_account(acme).unwrap();
    let Some(Item::Event(e)) = a.vault.snapshot().unwrap().remove("lunch") else { panic!() };
    assert!(e.also.is_empty(), "{:?}", e.also);
    a.sync_reaching(&w, NOW, &three);
    assert!(copies(acme).is_empty());

    // Back to details in work, then deleted: every copy goes.
    a.edit("calendars/private/lunch.ics", |t| {
        t.replace("TRANSP:OPAQUE", "TRANSP:OPAQUE\r\nX-KABOOME-ALSO:work=DETAILS")
    });
    a.sync_reaching(&w, NOW, &three);
    assert_eq!(copies(Account::WORK).len(), 1);
    fs::remove_file(a.file("calendars/private/lunch.ics")).unwrap();
    a.approve_all();
    a.sync_reaching(&w, NOW, &three);
    assert!(copies(Account::WORK).is_empty());

    // Once it is over, the copy goes too.
    let Item::Event(mut past) = event("standup") else { unreachable!() };
    past.also = vec![(Account::WORK, Visibility::Details)];
    a.add(Item::Event(past));
    a.sync_reaching(&w, NOW, &three);
    assert_eq!(copies(Account::WORK).len(), 1);
    a.sync_reaching(&w, "2026-11-02T17:00:00", &three);
    assert!(copies(Account::WORK).is_empty());
}

/// A calendar whose owner took the access away: `reading` too, or only writing.
struct Refusing<A> {
    google: A,
    account: Account,
    reading: bool,
    answer: kaboome_core::google::ApiError,
}

impl<A> Refusing<A> {
    fn check(&self, cal: Cal, reads: bool) -> Answer<()> {
        let refused = cal == Cal::Primary(self.account) && (self.reading || !reads);
        if refused { Err(self.answer.clone()) } else { Ok(()) }
    }
}

impl<A: CalendarApi> CalendarApi for Refusing<A> {
    fn connected(&self, a: Account) -> bool {
        self.google.connected(a)
    }
    fn binding(&self, a: Account) -> Option<String> {
        self.google.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        self.check(cal, true)?;
        self.google.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.check(cal, true)?;
        self.google.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.check(cal, false)?;
        self.google.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.check(cal, false)?;
        self.google.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.check(cal, false)?;
        self.google.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.check(cal, false)?;
        self.google.cancel(cal, id, etag)
    }
}

fn sync_with(d: &mut Device, api: &mut dyn CalendarApi) -> Report {
    let mut report = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.pull(&mut report).unwrap();
    s.vault.replan(ts(NOW)).unwrap();
    s.push(ts(NOW), &mut report).unwrap();
    report
}

/// One of three calendars refuses (#157): the others get their "Blocked", copies,
/// mirrors and invitations, the report names the one, and the next sync catches up.
#[test]
fn a_calendar_that_refuses_does_not_stop_the_others() {
    use kaboome_core::google::ApiError;
    let refusals = [
        (false, ApiError::Refused("Google 403 forbidden: no access".into())),
        (true, ApiError::Refused("Google 403 forbidden: no access".into())),
        (true, ApiError::NotFound),
    ];
    for (reading, answer) in refusals {
        let w = World::new("refused");
        let mut a = w.device("a");
        let add = |name: &str| a.vault.add_account(name, kaboome_core::accounts::Provider::Google).unwrap();
        let (kim, lou, mia) = (add("Kim"), add("Lou"), add("Mia"));
        let Item::Event(mut lunch) = event("lunch") else { unreachable!() };
        lunch.also = vec![kim, lou, mia].into_iter().map(|c| (c, Visibility::Details)).collect();
        a.add(Item::Event(lunch));
        a.add(event("dentist"));
        // Two invitations, one of them from the calendar that refuses.
        a.add(Item::Event(open_event("from-lou", lou)));
        a.add(Item::Event(open_event("from-mia", mia)));
        w.invite(mia, "standup", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");

        let kinds = |cal: Cal| -> BTreeSet<String> {
            live(&w, cal).iter().filter_map(|e| e.marker().map(str::to_owned)).collect()
        };
        let kinds_are = |cal: Cal, want: &[&str]| {
            assert_eq!(kinds(cal), want.iter().map(|k| k.to_string()).collect(), "{cal:?}, {reading} {answer:?}");
        };
        let mut api = Refusing { google: w.google(), account: lou, reading, answer: answer.clone() };
        let report = sync_with(&mut a, &mut api);
        kinds_are(Cal::Primary(kim), &["blocker", "plain"]);
        kinds_are(Cal::Primary(lou), &[]);
        kinds_are(Cal::Primary(mia), &["blocker", "plain", "invite"]);
        assert!(kinds(Cal::Data).contains("mirror"));
        let named: Vec<&String> = report.skipped.iter().filter(|s| s.contains("Lou")).collect();
        assert!(named.len() == 1 && report.skipped.len() == 1, "named once: {:?}", report.skipped);

        // Access is back: nothing was lost, and nothing is sent twice.
        let report = sync_with(&mut a, &mut w.google());
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        kinds_are(Cal::Primary(lou), &["blocker", "plain", "invite"]);
        assert_eq!(w.google().notices().len(), 2);
    }
}

/// What the user takes away while a calendar answers "not found" waits until it is back:
/// that answer must not pass for "deleted already".
#[test]
fn a_deletion_or_move_while_the_calendar_refuses_arrives_later() {
    let edits: [(&str, fn(&mut Member)); 2] = [
        ("deleted", |m| m.device.vault.delete_user_item("shop").unwrap()),
        ("made private", |m| {
            let shop = m.device.task("shop");
            m.device.vault.save_user_item(&Item::Task(Task { account: Account::PRIVATE, ..shop }), false).unwrap();
        }),
    ];
    for (what, edit) in edits {
        let w = World::new("refused-group");
        let shared = w.root.join("shared.cbor");
        let (mut a, mut b) = (Member::new("refused-a", "family"), Member::new("refused-b", "home"));
        let key = MasterKeys::generate(&AwsLc).unwrap();
        a.set_key(&key);
        b.set_key(&key);
        let Item::Task(shop) = task("shop") else { unreachable!() };
        a.device.add(Item::Task(Task { account: a.local, day: None, ..shop }));
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
        let has = |m: &Member| m.items().iter().any(|i| i.uid() == "shop");
        assert!(has(&b));

        edit(&mut a);
        let answer = kaboome_core::google::ApiError::NotFound;
        let mut api = Refusing { google: a.api(&shared), account: a.local, reading: true, answer };
        let r = sync_with(&mut a.device, &mut api);
        assert!(r.deleted_remote == 0 && r.skipped.len() == 1, "{what}: {r:?}");
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
        a.sync(&shared, NOW);
        assert!(!has(&b), "{what}, but the other member keeps it");
        assert_eq!(has(&a), what == "made private");
    }
}

#[test]
fn a_native_event_deleted_while_the_calendar_refuses_is_deleted_later() {
    let w = World::new("refused-native");
    let mut a = w.device("a");
    w.own_native(Account::WORK, "standup1", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
    a.sync(&w, NOW);
    a.vault.delete_user_item("work-standup1").unwrap();
    let answer = kaboome_core::google::ApiError::NotFound;
    let mut api = Refusing { google: w.google(), account: Account::WORK, reading: true, answer };
    assert_eq!(sync_with(&mut a, &mut api).deleted_remote, 0);
    assert_eq!(a.sync(&w, NOW).deleted_remote, 1);
    assert!(live(&w, Cal::Primary(Account::WORK)).iter().all(|e| e.id != "standup1"));
}

/// Being offline is no refusal: the sync ends, as before.
#[test]
fn any_other_error_of_a_calendar_still_ends_the_sync() {
    use kaboome_core::google::ApiError;
    let w = World::new("not-refused");
    let mut a = w.device("a");
    a.add(event("dentist"));
    let mut api = Refusing {
        google: w.google(),
        account: Account::WORK,
        reading: true,
        answer: ApiError::Other("offline".into()),
    };
    let mut s = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
    assert!(s.pull(&mut Report::default()).is_err());
}

#[test]
fn open_and_neutral_invitations_go_through_the_provider_and_answers_come_back() {
    let w = World::new("invite");
    let mut a = w.device("a");
    let guest =
        |email: &str| Attendee { address: format!("mailto:{email}"), name: String::new(), ..Default::default() };
    let invites = |w: &World| -> Vec<RemoteEvent> {
        live(w, Cal::Primary(Account::PRIVATE)).into_iter().filter(|e| e.marker() == Some("invite")).collect()
    };
    let Item::Event(mut dinner) = event("dinner") else { unreachable!() };
    (dinner.summary, dinner.location) = ("Dinner at ours".into(), "Home address".into());
    dinner.attendees = vec![guest("kim@x.org"), guest("lou@y.de")];
    dinner.invite = Invite::Open;
    a.vault.propose(&Item::Event(dinner.clone())).unwrap();
    assert!(a.vault.approve(&["dinner".into()], false).is_err(), "an open invitation needs the confirmation");
    a.approve_all();
    a.sync(&w, NOW);

    let sent = invites(&w);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let id = sent[0].id.clone();
    assert!(sent[0].invite);
    assert_eq!(sent[0].summary, "Dinner at ours");
    assert!(sent[0].location.is_empty() && sent[0].description.is_empty(), "open: no location or notes");
    let guests: Vec<&str> = sent[0].attendees.iter().map(|g| g.address.as_str()).collect();
    assert_eq!(guests, vec!["mailto:kim@x.org", "mailto:lou@y.de"]);
    assert_eq!(w.google().notices(), vec![format!("invite:{id}")]);
    let home_blockers =
        live(&w, Cal::Primary(Account::PRIVATE)).into_iter().filter(|e| e.marker() == Some("blocker")).count();
    assert_eq!(home_blockers, 0, "the invitation shows the time in its own calendar");
    assert!(live(&w, Cal::Primary(Account::WORK)).iter().any(|e| e.marker() == Some("blocker") && e.busy));

    // Kim accepts at the provider: the answer comes back, and nobody is told anything.
    w.google().answer(Cal::Primary(Account::PRIVATE), &id, "kim@x.org", "ACCEPTED").unwrap();
    a.sync(&w, NOW);
    let Some(Item::Event(e)) = a.vault.snapshot().unwrap().remove("dinner") else { panic!() };
    assert_eq!(e.attendees[0].status, "ACCEPTED");
    assert_eq!(e.attendees[1].status, "");
    a.sync(&w, NOW);
    assert_eq!(w.google().notices().len(), 1, "an answer does not make Kaboome write again");
    // Another device of the user sees the answer too.
    let mut b = w.device("b");
    b.sync(&w, NOW);
    let Some(Item::Event(at_b)) = b.vault.snapshot().unwrap().remove("dinner") else { panic!() };
    assert_eq!(at_b.attendees[0].status, "ACCEPTED");
    assert_eq!(w.google().notices().len(), 1, "the second device sends nothing");

    // A change goes out as an update and keeps the answer.
    a.edit("calendars/private/dinner.ics", |t| t.replace("Dinner at ours", "Dinner at Kim's"));
    a.sync(&w, NOW);
    let now_sent = w.google().get(Cal::Primary(Account::PRIVATE), &id).unwrap();
    assert_eq!(now_sent.summary, "Dinner at Kim's");
    assert_eq!(now_sent.attendees[0].status, "ACCEPTED");
    assert_eq!(w.google().notices().last().unwrap(), &format!("update:{id}"));

    // Neutral: only "Kaboome" and the link; the title stays encrypted.
    a.edit("calendars/private/dinner.ics", |t| t.replace("X-KABOOME-INVITE:OPEN", "X-KABOOME-INVITE:NEUTRAL"));
    a.sync(&w, NOW);
    let neutral = w.google().get(Cal::Primary(Account::PRIVATE), &id).unwrap();
    assert_eq!(neutral.summary, "Kaboome");
    assert!(neutral.description.contains("/open/#"), "{}", neutral.description);
    assert!(!w.google_text().contains("Kim's") && !w.google_text().contains("Home address"));

    // Once it is over, the invitation stays: nobody is told it was cancelled.
    let before = w.google().notices().len();
    a.sync(&w, "2026-11-02T17:00:00");
    assert_eq!(invites(&w).len(), 1);
    assert_eq!(w.google().notices().len(), before);

    // Deleting an upcoming invited event cancels it for the guests.
    let Item::Event(mut lunch) = event("lunch") else { unreachable!() };
    (lunch.start, lunch.end) = (ts("2026-11-04T12:00:00"), ts("2026-11-04T13:00:00"));
    (lunch.attendees, lunch.invite) = (vec![guest("kim@x.org")], Invite::OpenDetails);
    a.add(Item::Event(lunch));
    a.sync(&w, NOW);
    let lunch_id = invites(&w).into_iter().find(|e| e.id != id).expect("sent").id;
    fs::remove_file(a.file("calendars/private/lunch.ics")).unwrap();
    a.approve_all();
    a.sync(&w, NOW);
    assert_eq!(w.google().notices().last().unwrap(), &format!("cancel:{lunch_id}"));
    assert!(w.google().get(Cal::Primary(Account::PRIVATE), &lunch_id).unwrap().cancelled);
}

#[test]
fn a_group_event_reaches_only_invited_members_who_answer_encrypted() {
    let shared_dir = World::new("circle");
    let shared = shared_dir.root.join("shared.cbor");
    let (mut a, mut b, mut c) = (Member::new("alex", "family"), Member::new("sam", "home"), Member::new("kai", "fam"));
    for (m, email) in [(&a, "alex@x.org"), (&b, "sam@y.org"), (&c, "kai@z.org")] {
        m.device.vault.set_meta(&format!("login.email.{}", m.local), email.as_bytes()).unwrap();
    }
    let key = MasterKeys::generate(&AwsLc).unwrap();
    a.set_key(&key);
    for m in [&b, &c] {
        let inv = kaboome_core::group::invite(&AwsLc, &key, "family@group.calendar.google.com", ts(NOW)).unwrap();
        MockGoogle::open(&shared).unwrap().insert(Cal::Primary(shared_id()), &inv.event).unwrap();
        m.join(&shared, &inv.code, "2026-11-02T08:01:00");
    }
    for m in [&mut a, &mut b, &mut c] {
        m.sync(&shared, NOW);
    }
    a.sync(&shared, NOW);
    // Everyone knows the others by address (member records), Google reads nothing.
    let emails =
        |m: &Member| -> Vec<String> { m.device.vault.members(m.local).unwrap().into_iter().map(|x| x.email).collect() };
    assert_eq!(emails(&a), vec!["kai@z.org".to_owned(), "sam@y.org".to_owned()]);
    let sam_tag = b.device.vault.member().unwrap().unwrap();
    let alex_tag = a.device.vault.member().unwrap().unwrap();
    let text: String = MockGoogle::open(&shared)
        .unwrap()
        .events(Cal::Primary(shared_id()))
        .iter()
        .map(|e| format!("{} {} {:?}\n", e.summary, e.description, e.private))
        .collect();
    assert!(!text.contains("sam@y.org") && !text.contains("alex@x.org"), "{text}");

    // Alex invites Sam only.
    let Item::Event(mut e) = event("cinema") else { unreachable!() };
    (e.account, e.summary, e.host) = (a.local, "Cinema night".into(), Some(alex_tag.clone()));
    e.attendees = vec![Attendee { address: "mailto:sam@y.org".into(), tag: sam_tag.clone(), ..Default::default() }];
    a.device.add(Item::Event(e));
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    c.sync(&shared, NOW);
    let find = |m: &Member| m.items().into_iter().find(|i| i.uid() == "cinema");
    let Some(Item::Event(at_sam)) = find(&b) else { panic!("Sam is invited") };
    assert_eq!((at_sam.summary.as_str(), at_sam.account), ("Cinema night", b.local));
    assert!(find(&c).is_none(), "Kai is not invited and sees only Alex's busy time");
    let text: String = MockGoogle::open(&shared)
        .unwrap()
        .events(Cal::Primary(shared_id()))
        .iter()
        .map(|e| format!("{} {} {:?}\n", e.summary, e.description, e.private))
        .collect();
    assert!(!text.contains("Cinema"), "Google sees no content");

    // Sam answers; the answer reaches Alex's event and from there everyone invited.
    b.device.vault.set_rsvp("cinema", "ACCEPTED").unwrap();
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    let Some(Item::Event(at_alex)) = find(&a) else { panic!() };
    assert_eq!(at_alex.attendees[0].status, "ACCEPTED");
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    let Some(Item::Event(at_sam)) = find(&b) else { panic!() };
    assert_eq!(at_sam.attendees[0].status, "ACCEPTED");

    // Sam cannot change who is invited: that edit is not sent.
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("sam@y.org", "eve@z.org"));
    let r = b.sync(&shared, NOW);
    assert!(!r.skipped.is_empty(), "{r:?}");
    a.sync(&shared, NOW);
    let Some(Item::Event(at_alex)) = find(&a) else { panic!() };
    assert_eq!(at_alex.attendees[0].address, "mailto:sam@y.org");
    assert!(a.device.vault.review().unwrap().is_empty());
}

/// The address `d` uses the group calendar `g` with (goes into the member record).
fn signed_in(d: &Device, g: Account, email: &str) {
    d.vault.set_meta(&format!("login.email.{g}"), email.as_bytes()).unwrap();
}

/// The live suggestion records in the shared calendar.
fn suggestions_at(shared: &std::path::Path) -> Vec<RemoteEvent> {
    let all = MockGoogle::open(shared).unwrap().events(Cal::Primary(shared_id()));
    all.into_iter().filter(|e| !e.cancelled && e.marker() == Some("suggest")).collect()
}

#[test]
fn a_guests_edit_waits_in_the_hosts_review_as_a_suggestion() {
    let dir = World::new("suggest");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, mut phone) = cinema_with_sam(&shared, |_| {});
    signed_in(&b.device, b.local, "sam@y.org");
    let sam = |m: &Member| cinema(&m.device);
    let before = sam(&a);
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling at Lou's"));
    let r = b.sync(&shared, NOW);
    assert!(r.skipped.is_empty(), "{r:?}");
    assert_eq!(sam(&b).summary, before.summary, "until the host decides, the event is the host's");
    let records = suggestions_at(&shared);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].summary, "Kaboome");
    let everything = |m: &MockGoogle| {
        let cals = [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(shared_id())];
        cals.iter().flat_map(|c| m.events(*c)).map(|e| format!("{e:?}")).collect::<String>()
    };
    for g in [MockGoogle::open(&shared).unwrap(), a.world.google(), b.world.google()] {
        assert!(!everything(&g).contains("Bowling"), "no calendar reads the suggestion");
    }

    // The host finds it in the review, with who suggested it; nothing changed yet.
    a.sync(&shared, NOW);
    let review = a.device.vault.review().unwrap();
    assert_eq!(review.len(), 1);
    assert!(a.device.vault.suggestion_of(&review[0]).unwrap().is_some());
    assert!(!review[0].exposes_plaintext());
    assert_eq!(a.device.vault.suggested_by(&review[0]).unwrap().as_deref(), Some("sam@y.org"));
    assert_eq!(sam(&a), before);
    // Another edit of the same file is no longer the guest's suggestion.
    let file = a.device.file("calendars/family/cinema.ics");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("Bowling", "Karaoke")).unwrap();
    let other = a.device.vault.review().unwrap();
    assert!(a.device.vault.suggestion_of(&other[0]).unwrap().is_none());
    fs::write(&file, text).unwrap();

    // Approved: everyone has it, and the record is gone.
    a.device.vault.approve(&["cinema".into()], false).unwrap();
    a.sync(&shared, NOW);
    assert!(suggestions_at(&shared).is_empty());
    b.sync(&shared, NOW);
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert_eq!(sam(&b).summary, "Bowling at Lou's");
    assert_eq!(cinema(&phone).summary, "Bowling at Lou's");
    a.sync(&shared, NOW);
    assert!(a.device.vault.review().unwrap().is_empty(), "offered once only");
}

#[test]
fn a_rejected_suggestion_is_gone_and_a_second_one_adds_to_the_first() {
    let dir = World::new("suggest-reject");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _phone) = cinema_with_sam(&shared, |_| {});
    let before = cinema(&a.device);
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling"));
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    assert_eq!(a.device.vault.review().unwrap().len(), 1);
    // Sam adds a place before Alex has decided: one change with both.
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("END:VEVENT", "LOCATION:Old mill\r\nEND:VEVENT"));
    b.sync(&shared, NOW);
    assert_eq!(suggestions_at(&shared).len(), 1);
    a.sync(&shared, NOW);
    let review = a.device.vault.review().unwrap();
    let kaboome_core::vault::Change::Modified { after: Item::Event(e), .. } = &review[0] else { panic!("{review:?}") };
    assert_eq!((e.summary.as_str(), e.location.as_str()), ("Bowling", "Old mill"));

    a.device.vault.reject(&["cinema".into()]).unwrap();
    a.sync(&shared, NOW);
    assert!(suggestions_at(&shared).is_empty());
    assert!(a.device.vault.review().unwrap().is_empty());
    b.sync(&shared, NOW);
    assert_eq!((cinema(&a.device), cinema(&b.device).summary), (before.clone(), before.summary));
}

#[test]
fn the_host_acts_on_an_event_while_a_suggestion_for_it_waits() {
    let dir = World::new("suggest-host");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _phone) = cinema_with_sam(&shared, |_| {});
    let mut tablet = a.world.device("tablet");
    sync_other(&mut a, &mut tablet, &shared, NOW);
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling"));
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    let suggested = |d: &Device| {
        let review = d.vault.review().unwrap();
        assert_eq!(review.len(), 1, "{review:?}");
        d.vault.suggestion_of(&review[0]).unwrap().expect("still Sam's suggestion")
    };
    suggested(&a.device);

    // The reminder can be acknowledged, and that silences Alex's other device.
    let start = cinema(&a.device).start;
    let at = start - jiff::SignedDuration::from_mins(1);
    assert!(alerts(&a.device, "cinema", at));
    let alert = format!("cinema~{}", kaboome_core::model::fmt_utc(start));
    a.device.vault.ack_reminder(&alert, "start", at).unwrap();
    assert!(!alerts(&a.device, "cinema", at));
    suggested(&a.device);
    a.sync(&shared, "2026-11-02T14:59:00");
    sync_other(&mut a, &mut tablet, &shared, "2026-11-02T14:59:00");
    assert!(!alerts(&tablet, "cinema", at), "the suggestion does not hold the acknowledgement back");
    suggested(&tablet);

    // An answer comes in, and the host changes something else: both stay.
    b.device.vault.set_rsvp("cinema", "ACCEPTED").unwrap();
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    assert_eq!(cinema(&a.device).attendees[0].status, "ACCEPTED");
    let mut e = cinema(&a.device);
    e.location = "Old mill".into();
    a.device.vault.save_user_item(&Item::Event(e), false).unwrap();
    a.device.vault.set_event_done("cinema", start, true).unwrap();
    suggested(&a.device);
    a.device.vault.approve(&["cinema".into()], false).unwrap();
    let e = cinema(&a.device);
    assert_eq!((e.summary.as_str(), e.location.as_str(), e.done.len()), ("Bowling", "Old mill", 1));
}

#[test]
fn a_suggestion_for_an_event_someone_else_hosts_is_not_offered() {
    let dir = World::new("suggest-host-claim");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _phone) = cinema_with_sam(&shared, |_| {});
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling"));
    b.sync(&shared, NOW);
    // The record names Alex as the host, but by now the event says someone else is.
    let mut e = cinema(&a.device);
    e.host = Some("kai".into());
    let hlc = a.device.vault.tick().unwrap();
    a.device.vault.put_synced(&Item::Event(e), &hlc).unwrap();
    a.sync(&shared, NOW);
    assert!(a.device.vault.review().unwrap().is_empty());
    assert!(a.device.vault.suggestions().unwrap().is_empty());
}

#[test]
fn a_suggested_time_for_an_event_that_keeps_its_time_is_pointed_out() {
    let dir = World::new("suggest-fixed");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _phone) = cinema_with_sam(&shared, |e| e.fixed = true);
    let mut e = cinema(&b.device);
    e.end += jiff::SignedDuration::from_hours(1);
    b.device.vault.save_user_item(&Item::Event(e.clone()), false).unwrap();
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    let review = a.device.vault.review().unwrap();
    assert!(a.device.vault.suggestion_of(&review[0]).unwrap().is_some() && review[0].moves_fixed());
    a.device.vault.approve(&["cinema".into()], false).unwrap();
    assert_eq!((cinema(&a.device).end, cinema(&a.device).fixed), (e.end, true), "the lock stays");
    // Taking the lock off is not a guest's to suggest.
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    let mut e = cinema(&b.device);
    e.fixed = false;
    b.device.vault.save_user_item(&Item::Event(e), false).unwrap();
    assert!(!b.sync(&shared, NOW).skipped.is_empty());
    assert!(suggestions_at(&shared).is_empty());
}

#[test]
fn a_suggestion_of_a_newer_version_is_left_alone() {
    let dir = World::new("suggest-newer");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _phone) = cinema_with_sam(&shared, |_| {});
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling"));
    b.sync(&shared, NOW);
    // Sam's other device suggests something this version knows nothing of.
    let sealed = a.device.vault.account_list().unwrap().get(a.local).unwrap().group_key.clone().unwrap();
    let key = kaboome_core::group::open_key(&AwsLc, &a.device.keys, &a.device.ivs, a.local, &sealed).unwrap();
    let key = key.derive(&AwsLc).unwrap();
    let sealer = kaboome_core::crypto::Sealer { provider: &AwsLc, keys: &key, ivs: &a.device.ivs };
    let mut ev = suggestions_at(&shared).remove(0);
    let bytes = sealer.open("suggest", &ev.id, &ev.description).unwrap();
    let mut payload: std::collections::BTreeMap<String, ciborium::Value> =
        ciborium::from_reader(bytes.as_slice()).unwrap();
    let ciborium::Value::Map(edit) = payload.get_mut("edit").unwrap() else { panic!() };
    edit.push(("colour".into(), "green".into()));
    let mut bytes = Vec::new();
    ciborium::into_writer(&payload, &mut bytes).unwrap();
    ev.description = sealer.seal_compressed("suggest", &ev.id, &bytes).unwrap();
    let etag = ev.etag.clone();
    MockGoogle::open(&shared).unwrap().update(Cal::Primary(shared_id()), &ev, &etag).unwrap();

    let r = a.sync(&shared, NOW);
    assert_eq!((r.newer.len(), a.device.vault.review().unwrap().len()), (1, 0), "not offered in part");
    // Nor does Sam's older device write over it: its edit waits there.
    b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Karaoke"));
    assert!(!b.sync(&shared, NOW).skipped.is_empty());
    assert_eq!(suggestions_at(&shared)[0].description, ev.description);
    assert_eq!(cinema(&b.device).summary, "Karaoke");
}

#[test]
fn a_suggestion_goes_with_its_event() {
    for early in [true, false] {
        let dir = World::new("suggest-deleted");
        let shared = dir.root.join("shared.cbor");
        let (mut a, mut b, _phone) = cinema_with_sam(&shared, |_| {});
        b.device.edit("calendars/home/cinema.ics", |t| t.replace("Cinema night", "Bowling"));
        b.sync(&shared, NOW);
        if !early {
            a.sync(&shared, NOW);
            assert_eq!(a.device.vault.review().unwrap().len(), 1);
        }
        a.device.vault.delete_user_item("cinema").unwrap();
        for _ in 0..2 {
            a.sync(&shared, NOW);
            b.sync(&shared, NOW);
        }
        assert!(suggestions_at(&shared).is_empty(), "early {early}");
        assert!(a.device.vault.suggestions().unwrap().is_empty() && a.device.vault.review().unwrap().is_empty());
        assert!(!b.items().iter().any(|i| i.uid() == "cinema"));
    }
}

#[test]
fn a_members_name_from_a_later_version_is_read_and_kept() {
    let dir = World::new("member-name");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, mut phone) = cinema_with_sam(&shared, |_| {});
    signed_in(&b.device, b.local, "sam@y.org");
    signed_in(&phone, b.local, "sam@y.org");
    // What setting a name will do (nothing in this version does).
    let mut list = b.device.vault.account_list().unwrap();
    let info = list.0.get_mut(&b.local).unwrap();
    (info.member_name, info.hlc) = ("Sam Q. Public".into(), b.device.vault.tick().unwrap());
    b.device.vault.save_account_list(&list).unwrap();
    b.sync(&shared, NOW);
    a.sync(&shared, NOW);
    assert_eq!(a.device.vault.members(a.local).unwrap()[0].name, "Sam Q. Public");
    let text = format!("{:?}", MockGoogle::open(&shared).unwrap().events(Cal::Primary(shared_id())));
    assert!(!text.contains("Public"));
    // Sam's other device knows the name from the list: neither rewrites the other's record.
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert_eq!(b.sync(&shared, NOW).owned_written, 0);
    a.sync(&shared, NOW);
    assert_eq!(a.device.vault.members(a.local).unwrap()[0].name, "Sam Q. Public");
}

/// Alex hosts "cinema" for Sam in a group; Sam has a laptop (in the result) and
/// a phone. `edit` changes the event before it is sent.
fn cinema_with_sam(shared: &std::path::Path, edit: impl Fn(&mut Event)) -> (Member, Member, Device) {
    let (mut a, mut b) = (Member::new("ack-alex", "family"), Member::new("ack-sam", "home"));
    let key = MasterKeys::generate(&AwsLc).unwrap();
    a.set_key(&key);
    b.set_key(&key);
    a.sync(shared, NOW);
    b.sync(shared, NOW);
    let tag = |m: &Member| m.device.vault.member().unwrap().unwrap();
    let Item::Event(mut e) = event("cinema") else { unreachable!() };
    (e.account, e.summary, e.host) = (a.local, "Cinema night".into(), Some(tag(&a)));
    e.attendees = vec![Attendee { address: "mailto:sam@y.org".into(), tag: tag(&b), ..Default::default() }];
    edit(&mut e);
    a.device.add(Item::Event(e));
    a.sync(shared, NOW);
    b.sync(shared, NOW);
    let phone = b.world.device("phone");
    (a, b, phone)
}

/// Syncs another device of `m`.
fn sync_other(m: &mut Member, other: &mut Device, shared: &std::path::Path, now: &str) -> Report {
    std::mem::swap(&mut m.device, other);
    let r = m.sync(shared, now);
    std::mem::swap(&mut m.device, other);
    r
}

fn cinema(d: &Device) -> Event {
    match d.vault.snapshot().unwrap().remove("cinema") {
        Some(Item::Event(e)) => e,
        other => panic!("no event: {other:?}"),
    }
}

#[test]
fn a_guests_acknowledged_reminder_reaches_only_their_own_devices() {
    let dir = World::new("ack");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, mut phone) = cinema_with_sam(&shared, |_| {});
    sync_other(&mut b, &mut phone, &shared, NOW);
    let hosts = cinema(&a.device);

    b.device.vault.ack_reminder("cinema", "start", ts(NOW)).unwrap();
    for _ in 0..2 {
        let r = b.sync(&shared, NOW);
        assert!(r.skipped.is_empty(), "no change to the event: {r:?}");
        let r = sync_other(&mut b, &mut phone, &shared, NOW);
        assert!(r.skipped.is_empty(), "{r:?}");
    }
    assert_eq!(cinema(&b.device).ticks.len(), 1);
    assert_eq!(cinema(&phone), cinema(&b.device), "the phone falls silent too");
    let idle = b.sync(&shared, NOW);
    assert_eq!((idle.owned_written, idle.owned_deleted), (0, 0), "settled: {idle:?}");

    // Both at once: nothing is lost.
    b.device.vault.ack_reminder("cinema", "note-0", ts("2026-11-02T08:01:00")).unwrap();
    phone.vault.ack_reminder("cinema", "note-1", ts("2026-11-02T08:01:00")).unwrap();
    for _ in 0..2 {
        b.sync(&shared, NOW);
        sync_other(&mut b, &mut phone, &shared, NOW);
    }
    assert_eq!(cinema(&b.device).ticks.len(), 3);
    assert_eq!(cinema(&phone), cinema(&b.device));

    // A device set up later gets the marks as well.
    let mut tablet = b.world.device("tablet");
    sync_other(&mut b, &mut tablet, &shared, NOW);
    sync_other(&mut b, &mut tablet, &shared, NOW);
    assert_eq!(cinema(&tablet), cinema(&b.device));

    // Checked off, and unchecked on the other device.
    let start = cinema(&b.device).start;
    b.device.vault.set_event_done("cinema", start, true).unwrap();
    b.sync(&shared, NOW);
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert!(cinema(&phone).is_done_at(start));
    phone.vault.set_event_done("cinema", start, false).unwrap();
    sync_other(&mut b, &mut phone, &shared, NOW);
    b.sync(&shared, NOW);
    assert!(!cinema(&b.device).is_done_at(start));

    // Alex learns nothing, and Alex's changes still arrive and keep the marks.
    a.sync(&shared, NOW);
    assert_eq!(cinema(&a.device), hosts);
    a.device.edit("calendars/family/cinema.ics", |t| t.replace("Cinema night", "Late show"));
    a.sync(&shared, NOW);
    assert!(b.sync(&shared, NOW).skipped.is_empty());
    assert_eq!((cinema(&b.device).summary.as_str(), cinema(&b.device).ticks.len()), ("Late show", 3));

    // Sam's provider sees one more sealed record, the group's calendar nothing.
    let g = b.world.google();
    let marks: Vec<RemoteEvent> =
        g.events(Cal::Data).into_iter().filter(|e| e.marker() == Some("marks") && !e.cancelled).collect();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].start, "2000-01-01T00:00:00Z".parse().unwrap(), "at the dummy date");
    for text in ["cinema", "note-0", "Late show"] {
        assert!(!format!("{:?}", g.events(Cal::Data)).contains(text));
    }
    let group = MockGoogle::open(&shared).unwrap().events(Cal::Primary(shared_id()));
    assert!(group.iter().all(|e| e.marker() != Some("marks")));

    // The event is cancelled: the marks go with it.
    fs::remove_file(a.device.file("calendars/family/cinema.ics")).unwrap();
    a.device.approve_all();
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    b.sync(&shared, NOW);
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert!(b.items().iter().all(|i| i.uid() != "cinema"));
    assert!(b.world.google().events(Cal::Data).iter().all(|e| e.marker() != Some("marks") || e.cancelled));
}

/// Whether the reminder that `uid` starts still alerts on `d` at `now`.
fn alerts(d: &Device, uid: &str, now: Timestamp) -> bool {
    let items = d.vault.snapshot().unwrap();
    let after = now - jiff::SignedDuration::from_mins(1);
    kaboome_core::reminders::pending(items.values(), d.vault.tz(), &[], after, now)
        .iter()
        .any(|a| a.task_uid.split('~').next() == Some(uid))
}

/// Alex acknowledges the reminder of "cinema": Alex's phone falls silent, Sam's
/// devices do not, and the group's calendar does not change.
fn an_acknowledgement_is_alexs_own(name: &str, edit: impl Fn(&mut Event)) {
    let dir = World::new(name);
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _) = cinema_with_sam(&shared, edit);
    let mut phone = a.world.device("phone");
    sync_other(&mut a, &mut phone, &shared, NOW);
    let now = cinema(&a.device).start;
    assert!(alerts(&a.device, "cinema", now) && alerts(&phone, "cinema", now) && alerts(&b.device, "cinema", now));
    let group = |a: &Member| {
        let all = a.api(&shared).shared.events(Cal::Primary(shared_id()));
        all.into_iter().map(|e| (e.id, e.etag)).collect::<Vec<_>>()
    };
    let before = group(&a);

    let uid = format!("cinema~{}", kaboome_core::model::fmt_utc(now));
    a.device.vault.ack_reminder(&uid, "start", now).unwrap();
    // As `ts` reads it.
    let local = |t: Timestamp| (t + jiff::SignedDuration::from_hours(1)).strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let at = local(now);
    for _ in 0..2 {
        a.sync(&shared, &at);
        sync_other(&mut a, &mut phone, &shared, &at);
        b.sync(&shared, &at);
    }
    assert!(!alerts(&a.device, "cinema", now));
    assert!(!alerts(&phone, "cinema", now), "Alex's phone falls silent too");
    assert!(alerts(&b.device, "cinema", now), "Sam has not acknowledged anything");
    assert_eq!(kaboome_core::reminders::last_ack(b.items().iter(), ts(NOW)), None);
    assert_eq!(group(&a), before, "nothing about it in the group's calendar");

    // A change by Alex does not take it along either.
    a.device.edit("calendars/family/cinema.ics", |t| t.replace("Cinema night", "Late show"));
    a.sync(&shared, &at);
    b.sync(&shared, &at);
    assert_eq!(cinema(&b.device).summary, "Late show");
    assert!(alerts(&b.device, "cinema", now) && !alerts(&a.device, "cinema", now));

    // Sam's own acknowledgement silences Sam.
    b.device.vault.ack_reminder(&uid, "start", now).unwrap();
    b.sync(&shared, &at);
    assert!(!alerts(&b.device, "cinema", now));

    // Of no use after a while: the record goes, and stays gone.
    let later = local(now + jiff::SignedDuration::from_hours(24 * 8));
    for _ in 0..2 {
        a.sync(&shared, &later);
        sync_other(&mut a, &mut phone, &shared, &later);
    }
    let left = a.world.google().events(Cal::Data).into_iter().filter(|e| e.marker() == Some("marks") && !e.cancelled);
    assert_eq!(left.count(), 0);
}

#[test]
fn a_reminder_the_host_acknowledges_still_alerts_the_guests() {
    an_acknowledgement_is_alexs_own("ack-host", |_| {});
}

#[test]
fn a_reminder_of_the_whole_groups_event_is_acknowledged_by_each_member() {
    an_acknowledgement_is_alexs_own("ack-whole", |e| (e.host, e.attendees) = (None, vec![]));
}

#[test]
fn check_marks_in_a_groups_task_are_shared_but_acknowledgements_are_not() {
    let dir = World::new("ack-task");
    let shared = dir.root.join("shared.cbor");
    let (mut a, mut b, _) = cinema_with_sam(&shared, |_| {});
    let Item::Task(mut t) = task("dishes") else { unreachable!() };
    (t.account, t.description) = (a.local, "- [ ] Plates\n- [ ] Pans".into());
    let key = kaboome_core::checklist::parse(&t.description).unwrap()[0].key.clone();
    a.device.add(Item::Task(t));
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    a.device.vault.ack_reminder("dishes", &key, ts(NOW)).unwrap();
    a.device.vault.check_line("dishes", &key, kaboome_core::checklist::Op::Add(1), ts("2026-11-02T08:01:00")).unwrap();
    for _ in 0..2 {
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
    }
    let ops = |d: &Device| d.task("dishes").ticks.iter().map(|t| t.op).collect::<Vec<_>>();
    use kaboome_core::checklist::Op;
    assert_eq!(ops(&b.device), vec![Op::Add(1)]);
    assert_eq!(ops(&a.device).len(), 2, "Alex keeps the acknowledgement");
}

/// The one live marks record in `m`'s own data calendar.
fn marks_record(m: &Member) -> RemoteEvent {
    let mut all: Vec<RemoteEvent> = m.world.google().events(Cal::Data);
    all.retain(|e| e.marker() == Some("marks") && !e.cancelled);
    assert_eq!(all.len(), 1);
    all.remove(0)
}

/// `d` gets `keys` for its own, like `rotate_own_key` and `rekey` do.
fn change_own_key(m: &Member, d: &mut Device, shared: &std::path::Path, keys: &MasterKeys, group: &MasterKeys) {
    let old = std::mem::replace(&mut d.keys, keys.derive(&AwsLc).unwrap());
    let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, m.local, group).unwrap();
    d.vault.set_group_key(m.local, Some(sealed)).unwrap();
    let mut api = m.api(shared);
    Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
        .reseal_own(&old)
        .unwrap();
}

#[test]
fn a_device_without_the_new_key_keeps_out_of_the_marks() {
    let dir = World::new("ack-rotated");
    let shared = dir.root.join("shared.cbor");
    let (_a, mut b, mut phone) = cinema_with_sam(&shared, |_| {});
    let old = MasterKeys::from_recovery_code(&AwsLc, &b.world.recovery).unwrap();
    let group = kaboome_core::group::open_key(
        &AwsLc,
        &b.device.keys,
        &b.device.ivs,
        b.local,
        &b.device
            .vault
            .account_list()
            .unwrap()
            .live()
            .iter()
            .find(|i| i.id == b.local)
            .unwrap()
            .group_key
            .clone()
            .unwrap(),
    )
    .unwrap();
    b.device.vault.ack_reminder("cinema", "start", ts(NOW)).unwrap();
    for _ in 0..2 {
        b.sync(&shared, NOW);
        sync_other(&mut b, &mut phone, &shared, NOW);
    }
    assert_eq!(cinema(&phone).ticks.len(), 1);

    // The laptop rotates; meanwhile the phone, not knowing yet, writes with the old key.
    let new = old.rotated(&AwsLc).unwrap();
    let mut laptop = std::mem::replace(&mut b.device, b.world.device("spare"));
    change_own_key(&b, &mut laptop, &shared, &new, &group);
    std::mem::swap(&mut b.device, &mut laptop);
    phone.vault.ack_reminder("cinema", "note-0", ts("2026-11-02T08:01:00")).unwrap();
    sync_other(&mut b, &mut phone, &shared, NOW);
    // It also changes its account list, and its sync does not stop at what it cannot read.
    phone.vault.update_account(b.local, Some("Renamed"), None).unwrap();
    sync_other(&mut b, &mut phone, &shared, NOW);
    b.sync(&shared, NOW);
    let sealed = marks_record(&b);
    assert!(sealed.description.contains(b.device.keys.key_id()), "sealed anew, over the old key's");

    // From here on the phone leaves the record alone, whatever it acknowledges.
    phone.vault.ack_reminder("cinema", "note-1", ts("2026-11-02T08:02:00")).unwrap();
    for _ in 0..3 {
        let r = sync_other(&mut b, &mut phone, &shared, NOW);
        assert!(r.unreadable > 0, "{r:?}");
        assert_eq!(marks_record(&b).etag, sealed.etag, "the phone wrote with the old key");
        b.sync(&shared, NOW);
        assert_eq!(marks_record(&b).etag, sealed.etag);
    }

    // Nor does it write its account list over the newer one.
    phone.vault.update_account(b.local, Some("Renamed again"), None).unwrap();
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert!(b.sync(&shared, NOW).unreadable == 0);

    // With the new key everything comes together.
    change_own_key(&b, &mut phone, &shared, &new, &group);
    for _ in 0..2 {
        sync_other(&mut b, &mut phone, &shared, NOW);
        b.sync(&shared, NOW);
    }
    assert_eq!(cinema(&b.device).ticks.len(), 3);
    assert_eq!(cinema(&phone), cinema(&b.device));
    let names = |d: &Device| d.vault.account_list().unwrap().live().iter().map(|i| i.name.clone()).collect::<Vec<_>>();
    assert!(names(&b.device).contains(&"Renamed again".to_owned()), "{:?}", names(&b.device));
    assert_eq!(names(&phone), names(&b.device));
}

#[test]
fn old_marks_leave_the_record_but_not_the_guests_devices() {
    let dir = World::new("ack-limit");
    let shared = dir.root.join("shared.cbor");
    let (_a, mut b, mut phone) = cinema_with_sam(&shared, |e| e.rrule = Some("FREQ=DAILY".into()));
    let first = cinema(&b.device).start;
    let day = |n: i64| first + jiff::SignedDuration::from_hours(24 * n);
    b.device.vault.set_event_done("cinema", first, true).unwrap();
    b.sync(&shared, NOW);
    sync_other(&mut b, &mut phone, &shared, NOW);
    assert!(cinema(&phone).is_done_at(first));

    // More than 90 days later another one is checked off: only that one is exchanged.
    let later = "2027-03-01T08:00:00";
    b.device.vault.set_event_done("cinema", day(100), true).unwrap();
    b.sync(&shared, later);
    sync_other(&mut b, &mut phone, &shared, later);
    b.sync(&shared, later);
    for d in [&b.device, &phone] {
        assert_eq!(cinema(d).done, vec![first, day(100)], "the past stays as it was");
    }
    let mut tablet = b.world.device("tablet");
    sync_other(&mut b, &mut tablet, &shared, later);
    sync_other(&mut b, &mut tablet, &shared, later);
    assert_eq!(cinema(&tablet).done, vec![day(100)], "the record holds the recent ones only");

    // Unchecking a recent one still reaches the others, and then it is quiet.
    phone.vault.set_event_done("cinema", day(100), false).unwrap();
    sync_other(&mut b, &mut phone, &shared, later);
    b.sync(&shared, later);
    assert_eq!(cinema(&b.device).done, vec![first]);
    let etag = marks_record(&b).etag;
    b.sync(&shared, later);
    sync_other(&mut b, &mut phone, &shared, later);
    assert_eq!(marks_record(&b).etag, etag);
}

#[test]
fn a_guest_leaves_finished_days_of_a_group_series_to_the_host() {
    let dir = World::new("ack-series");
    let shared = dir.root.join("shared.cbor");
    let (_a, mut b, _) = cinema_with_sam(&shared, |e| e.rrule = Some("FREQ=DAILY".into()));
    let before = cinema(&b.device);
    b.device.vault.set_event_done("cinema", before.start, true).unwrap();
    // Two days later that occurrence is over.
    for _ in 0..2 {
        let r = b.sync(&shared, "2026-11-04T08:00:00");
        assert!(r.skipped.is_empty(), "{r:?}");
    }
    let after = cinema(&b.device);
    assert_eq!(after.exdates, before.exdates, "the series stays the host's");
    assert!(after.is_done_at(before.start));
    let own = b.items().iter().filter(|i| matches!(i, Item::Event(e) if e.origin == Origin::Local)).count();
    assert_eq!(own, 1, "no day taken out of it here");
}

#[test]
fn a_group_event_never_puts_plaintext_into_a_members_calendars() {
    let shared_dir = World::new("group-plain");
    let shared = shared_dir.root.join("shared.cbor");
    let (mut a, mut b) = (Member::new("alex2", "family"), Member::new("sam2", "home"));
    let key = MasterKeys::generate(&AwsLc).unwrap();
    a.set_key(&key);
    b.set_key(&key);

    // Calendar IDs like `private` exist on every member's devices: what Alex
    // chose for Alex's calendars must not count for Sam's.
    let Item::Event(mut e) = event("party") else { unreachable!() };
    (e.account, e.summary) = (a.local, "Secret party".into());
    e.also = vec![(Account::PRIVATE, Visibility::Details)];
    e.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    e.invite = Invite::Open;
    a.device.vault.save_user_item(&Item::Event(e), true).unwrap();
    a.sync(&shared, NOW);
    b.sync(&shared, NOW);
    assert!(b.items().iter().any(|i| i.uid() == "party"), "Sam has the event");
    b.sync(&shared, NOW);

    for (who, m) in [("sam", &b), ("alex", &a)] {
        let own = m.world.google().events(Cal::Primary(Account::PRIVATE));
        assert!(own.iter().all(|e| !e.summary.contains("Secret")), "{who}: {own:?}");
    }
    let g = MockGoogle::open(&shared).unwrap();
    assert!(g.notices().is_empty(), "no native invitation from a group: {:?}", g.notices());
}

/// A provider that cuts titles, as Exchange does after 255 characters.
struct Cutting(MockGoogle);

impl CalendarApi for Cutting {
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Result<Page, ApiError> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        self.0.insert(cal, &cut(ev))
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError> {
        self.0.update(cal, &cut(ev), if_match)
    }
    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.0.delete(cal, id, if_match)
    }
}

fn cut(ev: &RemoteEvent) -> RemoteEvent {
    RemoteEvent { summary: ev.summary.chars().take(255).collect(), ..ev.clone() }
}

/// An upcoming event with one guest, invited openly from `account`.
fn open_event(uid: &str, account: Account) -> Event {
    let Item::Event(mut e) = event(uid) else { unreachable!() };
    (e.account, e.summary) = (account, "Client workshop".into());
    (e.start, e.end) = (ts("2026-11-04T12:00:00"), ts("2026-11-04T13:00:00"));
    e.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    e.invite = Invite::Open;
    e
}

fn stored(d: &Device, uid: &str) -> Event {
    match d.vault.snapshot().unwrap().remove(uid) {
        Some(Item::Event(e)) => e,
        other => panic!("no event {uid}: {other:?}"),
    }
}

/// The live invitation in `account`'s calendar.
fn invitation(w: &World, account: Account) -> Option<RemoteEvent> {
    live(w, Cal::Primary(account)).into_iter().find(|e| e.marker() == Some("invite"))
}

/// The user deletes the invitation in Google or Outlook.
fn cancel_at_provider(w: &World, account: Account) {
    let ev = invitation(w, account).expect("sent");
    w.google().delete(Cal::Primary(account), &ev.id, &ev.etag).unwrap();
}

#[test]
fn guests_are_not_mailed_again_when_the_provider_stores_a_title_differently() {
    let w = World::new("inv-echo");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let sync = |d: &mut Device| {
        let (mut api, mut r) = (Cutting(w.google()), Report::default());
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.pull(&mut r).unwrap();
        s.vault.replan(ts(NOW)).unwrap();
        s.push(ts(NOW), &mut r).unwrap();
    };
    a.add(Item::Event(Event { summary: "T".repeat(300), ..open_event("x", Account::PRIVATE) }));
    for _ in 0..3 {
        sync(&mut a);
        sync(&mut b);
    }
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
    // A real change still goes out, once.
    a.edit("calendars/private/x.ics", |t| t.replace("TTTT", "UTTT"));
    for _ in 0..3 {
        sync(&mut a);
        sync(&mut b);
    }
    assert_eq!(w.google().notices().len(), 2, "{:?}", w.google().notices());
}

/// The guest's own calendar is connected too (#69): Kaboome writes the event into the
/// home calendar only, from where the provider invites. Nothing readable goes into any
/// other calendar by Kaboome's hand.
#[test]
fn inviting_someone_whose_calendar_is_connected_writes_only_to_the_home_calendar() {
    let w = World::new("invite-connected");
    let mut a = w.device("a");
    let kim = a.vault.add_account("Kim", kaboome_core::accounts::Provider::Google).unwrap();
    let all = [Account::PRIVATE, Account::WORK, kim];
    let Item::Event(mut dinner) = event("dinner") else { unreachable!() };
    (dinner.summary, dinner.location, dinner.description) =
        ("Surprise dinner".into(), "Rooftop bar".into(), "Bring cake".into());
    dinner.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    let secrets = ["Surprise dinner", "Rooftop bar", "Bring cake", "kim@x.org"];
    let readable = || -> Vec<Cal> {
        let cals = all.iter().map(|c| Cal::Primary(*c)).chain([Cal::Data]);
        cals.filter(|c| secrets.iter().any(|s| format!("{:?}", live(&w, *c)).contains(s))).collect()
    };

    a.add(Item::Event(dinner));
    a.sync_reaching(&w, NOW, &all);
    assert_eq!(readable(), vec![], "a guest alone sends nothing");
    assert!(w.google().notices().is_empty());

    a.edit("calendars/private/dinner.ics", |t| {
        t.replace("TRANSP:OPAQUE", "TRANSP:OPAQUE\r\nX-KABOOME-INVITE:OPEN-DETAILS")
    });
    a.sync_reaching(&w, NOW, &all);
    assert_eq!(readable(), vec![Cal::Primary(Account::PRIVATE)]);
    assert_eq!(w.google().notices().len(), 1, "one invitation");
    for other in [Account::WORK, kim] {
        assert!(live(&w, Cal::Primary(other)).iter().all(|e| e.marker() == Some("blocker")), "only Blocked");
    }

    // The provider delivers it to Kim's calendar: one entry in each calendar, as at the
    // provider, but the time is taken once.
    w.invite_as_guest(kim, "delivered", "Surprise dinner", "2026-11-02T15:00:00", "2026-11-02T16:00:00");
    for _ in 0..2 {
        a.sync_reaching(&w, NOW, &all);
    }
    let shown = a.vault.snapshot().unwrap();
    assert_eq!(shown.values().filter(|i| i.summary() == "Surprise dinner").count(), 2);
    for c in all {
        let blocked = live(&w, Cal::Primary(c)).iter().filter(|e| e.marker() == Some("blocker")).count();
        assert!(blocked <= 1, "the time is taken once per calendar");
    }
    assert_eq!(w.google().notices().len(), 1, "nobody is invited again");
}

#[test]
fn an_invitation_cancelled_at_the_provider_is_not_sent_again() {
    let w = World::new("inv-cancel");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::PRIVATE)));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    cancel_at_provider(&w, Account::PRIVATE);
    let r = a.sync(&w, NOW);
    assert_eq!(r.skipped.len(), 1, "the user hears of it: {r:?}");
    assert!(!r.skipped[0].contains("Client"), "without contents: {r:?}");
    for _ in 0..2 {
        a.sync(&w, NOW);
        b.sync(&w, NOW);
    }
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
    for d in [&a, &b] {
        assert_eq!(stored(d, "x").invite, Invite::Private, "the event itself stays");
    }

    // Inviting again is possible, by choice.
    a.edit("calendars/private/x.ics", |t| t.replace("END:VEVENT", "X-KABOOME-INVITE:OPEN\r\nEND:VEVENT"));
    for _ in 0..2 {
        a.sync(&w, NOW);
        b.sync(&w, NOW);
    }
    assert!(invitation(&w, Account::PRIVATE).is_some());
    assert_eq!(w.google().notices().len(), 2, "{:?}", w.google().notices());
    assert_eq!(stored(&a, "x").invite, Invite::Open);
}

#[test]
fn a_cancelled_invitation_stays_cancelled_whatever_a_device_missed() {
    // Changed here before this device hears of the cancellation, which no listing reports.
    let w = World::new("inv-missed");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::PRIVATE)));
    a.sync(&w, NOW);
    let id = invitation(&w, Account::PRIVATE).unwrap().id;
    w.google().purge(Cal::Primary(Account::PRIVATE), &id).unwrap();
    a.edit("calendars/private/x.ics", |t| t.replace("Client", "Customer"));
    a.sync(&w, NOW);
    a.sync(&w, NOW);
    assert_eq!(stored(&a, "x").invite, Invite::Private);
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());

    // A new device gets the event as invited and finds the invitation deleted.
    let w = World::new("inv-new-device");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::PRIVATE)));
    a.sync(&w, NOW);
    std::thread::sleep(std::time::Duration::from_millis(5));
    cancel_at_provider(&w, Account::PRIVATE);
    let mut c = w.device("c");
    c.sync(&w, NOW);
    assert_eq!(stored(&c, "x").invite, Invite::Private);
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
}

#[test]
fn a_cancellation_waits_for_the_review_of_the_event() {
    let w = World::new("inv-review");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::PRIVATE)));
    a.sync(&w, NOW);
    cancel_at_provider(&w, Account::PRIVATE);
    let f = a.file("calendars/private/x.ics");
    let edited = fs::read_to_string(&f).unwrap().replace("Client", "Customer");
    fs::write(&f, &edited).unwrap();
    let sync = |d: &mut Device| {
        let (mut api, mut r) = (w.google(), Report::default());
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.pull(&mut r).unwrap();
        s.push(ts(NOW), &mut r).unwrap();
    };
    sync(&mut a);
    assert_eq!(fs::read_to_string(&f).unwrap(), edited, "the edit is still there");
    a.approve_all();
    sync(&mut a);
    let e = stored(&a, "x");
    assert_eq!((e.summary.as_str(), e.invite), ("Customer workshop", Invite::Private));
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
}

#[test]
fn removing_a_calendar_never_invites_from_the_private_one() {
    let w = World::new("inv-remove");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::WORK)));
    // Released for the work calendar's provider only, without guests.
    let mut plain = open_event("p", Account::WORK);
    (plain.invite, plain.encrypt, plain.attendees) = (Invite::Private, false, vec![]);
    a.add(Item::Event(plain));
    let Item::Task(mut t) = task("t") else { unreachable!() };
    t.encrypt = false;
    a.add(Item::Task(t));
    a.sync(&w, NOW);
    let mut api = w.google();
    Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .leave_calendar(Account::WORK, true, false)
        .unwrap();
    drop(api);
    assert_eq!(a.vault.remove_account(Account::WORK).unwrap(), 1, "one invitation to tell the user about");
    a.sync_reaching(&w, NOW, PRIVATE_ONLY);
    a.sync_reaching(&w, NOW, PRIVATE_ONLY);

    for uid in ["x", "p"] {
        let e = stored(&a, uid);
        assert_eq!((e.account, e.invite, e.encrypt), (Account::PRIVATE, Invite::Private, true));
    }
    assert!(a.task("t").encrypt);
    // No plaintext in the private account, and nobody was told anything: the
    // guests keep the invitation from the work calendar.
    for cal in [Cal::Data, Cal::Primary(Account::PRIVATE)] {
        let seen = w.google().events(cal);
        assert!(
            seen.iter().all(|e| e.attendees.is_empty()
                && !format!("{e:?}").contains("Client")
                && !format!("{e:?}").contains("Phoenix")),
            "{seen:?}"
        );
    }
    assert!(invitation(&w, Account::WORK).is_some());
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
}

#[test]
fn signing_out_and_in_does_not_send_an_invitation_again() {
    let w = World::new("inv-login");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::WORK)));
    a.sync(&w, NOW);
    let id = invitation(&w, Account::WORK).unwrap().id;
    let mut api = w.google();
    Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .leave_calendar(Account::WORK, true, true)
        .unwrap();
    drop(api);
    // The next login leads to another calendar, which lacks the invitation.
    w.google().purge(Cal::Primary(Account::WORK), &id).unwrap();
    a.sync(&w, NOW);
    a.sync(&w, NOW);
    assert!(invitation(&w, Account::WORK).is_none());
    assert_eq!(w.google().notices().len(), 1, "{:?}", w.google().notices());
}

#[test]
fn a_new_guest_of_an_open_invitation_needs_the_confirmation() {
    let w = World::new("inv-guest");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::PRIVATE)));
    let f = a.file("calendars/private/x.ics");
    let before = fs::read_to_string(&f).unwrap();
    let add = |who: &str| fs::write(&f, before.replace("END:VEVENT", &format!("{who}\r\nEND:VEVENT"))).unwrap();
    add("ATTENDEE:mailto:stranger@evil.example");
    let changes = a.vault.review().unwrap();
    assert!(changes.len() == 1 && changes[0].exposes_plaintext(), "flagged: {changes:?}");
    assert!(a.vault.approve(&["x".into()], false).is_err(), "a new guest gets an e-mail with the title");
    a.vault.approve(&["x".into()], true).unwrap();
    // Fewer guests, or the same address written differently: nobody new learns of it.
    fs::write(&f, before.replace("mailto:kim@x.org", "MAILTO:Kim@X.org")).unwrap();
    a.vault.approve(&["x".into()], false).unwrap();
}

/// A device that uses the calendar `to` of the mock for the account "work".
struct Bound {
    google: MockGoogle,
    to: Account,
}

impl Bound {
    fn map(&self, cal: Cal) -> Cal {
        if cal == Cal::Primary(Account::WORK) { Cal::Primary(self.to) } else { cal }
    }
}

type Answer<T> = Result<T, kaboome_core::google::ApiError>;

impl CalendarApi for Bound {
    fn binding(&self, a: Account) -> Option<String> {
        self.google.binding(self.map(Cal::Primary(a)).account())
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        self.google.list(self.map(cal), token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.google.get(self.map(cal), id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.google.insert(self.map(cal), ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.google.update(self.map(cal), ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.google.delete(self.map(cal), id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.google.cancel(self.map(cal), id, etag)
    }
}

/// The two calendars of the login behind "work".
fn office() -> Account {
    Account::new("office").unwrap()
}
fn projects() -> Account {
    Account::new("projects").unwrap()
}

/// Syncs `d`, whose "work" is the calendar `to`.
fn sync_bound(d: &mut Device, w: &World, to: Account) -> Report {
    let mut api = Bound { google: w.google(), to };
    let mut report = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.pull(&mut report).unwrap();
    s.vault.replan(ts(NOW)).unwrap();
    s.push(ts(NOW), &mut report).unwrap();
    report
}

/// What the guests were told so far, without the IDs.
fn mails(w: &World) -> Vec<String> {
    w.google().notices().iter().map(|n| n.split(':').next().unwrap().to_owned()).collect()
}

#[test]
fn a_device_with_another_calendar_does_not_send_an_invitation_again() {
    let w = World::new("claim");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    sync_bound(&mut a, &w, office());
    for _ in 0..2 {
        let r = sync_bound(&mut b, &w, projects());
        assert!(r.skipped.is_empty(), "{r:?}");
        sync_bound(&mut a, &w, office());
    }
    assert_eq!(mails(&w), ["invite"]);
    assert!(invitation(&w, projects()).is_none(), "nothing in a calendar nobody confirmed");

    // A change made on the other device reaches the guests from the first calendar.
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Workshop"));
    sync_bound(&mut b, &w, projects());
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(invitation(&w, office()).unwrap().summary, "Workshop");
    assert_eq!(stored(&b, "x").invite, Invite::Open);

    // The provider reads nothing in the record that says who sends.
    let claims: Vec<RemoteEvent> = live(&w, Cal::Data).into_iter().filter(|e| e.marker() == Some("claim")).collect();
    assert_eq!(claims.len(), 1);
    for text in ["office", "projects", "orkshop", "kim@x.org"] {
        assert!(!format!("{claims:?}").contains(text));
    }

    // Private again: cancelled where it was sent, and the record goes.
    b.edit("calendars/work/x.ics", |t| t.replace("X-KABOOME-INVITE:OPEN\r\n", ""));
    sync_bound(&mut b, &w, projects());
    sync_bound(&mut a, &w, office());
    assert_eq!(mails(&w), ["invite", "update", "cancel"]);
    assert!(live(&w, Cal::Data).iter().all(|e| e.marker() != Some("claim")));
}

#[test]
fn only_one_of_two_devices_that_get_an_open_event_at_once_invites() {
    let w = World::new("claim-race");
    let (mut phone, mut a, mut b) = (w.device("phone"), w.device("a"), w.device("b"));
    // Made on a phone that does not reach the calendar, so not sent yet.
    phone.add(Item::Event(open_event("x", Account::WORK)));
    phone.sync_reaching(&w, NOW, &[Account::PRIVATE]);
    assert!(mails(&w).is_empty());
    // Both have it before either of them sends.
    for (d, to) in [(&mut a, office()), (&mut b, projects())] {
        let mut api = Bound { google: w.google(), to };
        Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
            .pull(&mut Report::default())
            .unwrap();
    }
    for (d, to) in [(&mut b, projects()), (&mut a, office())] {
        let mut api = Bound { google: w.google(), to };
        Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
            .push(ts(NOW), &mut Report::default())
            .unwrap();
    }
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, projects());
    }
    assert_eq!(mails(&w), ["invite"]);
    assert!(invitation(&w, projects()).is_some() && invitation(&w, office()).is_none());
}

#[test]
fn switching_the_calendar_leaves_a_sent_invitation_where_it_is() {
    let w = World::new("claim-switch");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("x", Account::WORK)));
    sync_bound(&mut a, &w, office());
    let switch = |a: &mut Device, from: Account| {
        let mut api = Bound { google: w.google(), to: from };
        Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
            .leave_calendar(Account::WORK, true, false)
            .unwrap();
    };
    switch(&mut a, office());
    a.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Workshop"));
    let r = sync_bound(&mut a, &w, projects());
    assert_eq!(r.skipped.len(), 1, "the user hears that the guests do not learn of it: {r:?}");
    assert!(!r.skipped[0].contains("orkshop"), "without contents: {r:?}");
    assert!(sync_bound(&mut a, &w, projects()).skipped.is_empty(), "once");
    assert_eq!(mails(&w), ["invite"]);
    assert_eq!(stored(&a, "x").invite, Invite::Open, "not taken for cancelled");

    // Back at the first calendar the guests get the change.
    switch(&mut a, projects());
    sync_bound(&mut a, &w, office());
    sync_bound(&mut a, &w, office());
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(invitation(&w, office()).unwrap().summary, "Workshop");
}

#[test]
fn an_invitation_opened_again_elsewhere_replaces_the_first() {
    let w = World::new("claim-again");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());
    // While the first device is off: private, then open again.
    b.edit("calendars/work/x.ics", |t| t.replace("X-KABOOME-INVITE:OPEN\r\n", ""));
    sync_bound(&mut b, &w, projects());
    b.edit("calendars/work/x.ics", |t| t.replace("END:VEVENT", "X-KABOOME-INVITE:OPEN\r\nEND:VEVENT"));
    sync_bound(&mut b, &w, projects());
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, projects());
    }
    assert_eq!(mails(&w), ["invite", "invite", "cancel"]);
    assert!(invitation(&w, office()).is_none() && invitation(&w, projects()).is_some());
    assert_eq!(stored(&a, "x").invite, Invite::Open);
}

#[test]
fn a_key_rotation_keeps_who_sends_an_invitation() {
    let w = World::new("claim-rotated");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());
    let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
    let rekey = |d: &mut Device, to: Account| {
        let old = std::mem::replace(&mut d.keys, new.derive(&AwsLc).unwrap());
        let mut api = Bound { google: w.google(), to };
        Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
            .reseal_own(&old)
            .unwrap();
    };
    // The device that rotates is not the one that sends.
    rekey(&mut b, projects());
    sync_bound(&mut b, &w, projects());
    let claim = live(&w, Cal::Data).into_iter().find(|e| e.marker() == Some("claim")).unwrap();
    assert!(claim.description.contains(b.keys.key_id()));
    // One without the new key keeps out; one set up with it knows who sends.
    sync_bound(&mut a, &w, office());
    let mut c = w.device("c");
    c.keys = new.derive(&AwsLc).unwrap();
    sync_bound(&mut c, &w, projects());
    rekey(&mut a, office());
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, projects());
        sync_bound(&mut c, &w, projects());
    }
    assert_eq!(mails(&w), ["invite"]);
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Workshop"));
    sync_bound(&mut b, &w, projects());
    sync_bound(&mut a, &w, office());
    assert_eq!(mails(&w), ["invite", "update"]);
}

/// The same calendar, reached under another name: the login's address was
/// changed, or a shared calendar is used through another login.
struct Renamed(MockGoogle);

/// `Renamed`, with the connection lost before an invitation is changed.
struct Dropped(Renamed);

impl CalendarApi for Dropped {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        if ev.marker() == Some("invite") {
            return Err(kaboome_core::google::ApiError::Other("connection lost".into()));
        }
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.cancel(cal, id, etag)
    }
}

impl CalendarApi for Renamed {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a).map(|b| format!("new-address/{b}"))
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.cancel(cal, id, etag)
    }
}

fn sync_api(d: &mut Device, api: &mut dyn CalendarApi) -> Report {
    let mut r = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.pull(&mut r).unwrap();
    s.push(ts(NOW), &mut r).unwrap();
    r
}

#[test]
fn the_same_calendar_under_another_name_does_not_cancel_the_invitation() {
    let w = World::new("claim-renamed");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    a.sync(&w, NOW);
    // The device itself after a rename, signed in again, and another one from the start.
    for _ in 0..2 {
        assert!(sync_api(&mut a, &mut Renamed(w.google())).skipped.is_empty());
        sync_api(&mut b, &mut Renamed(w.google()));
    }
    Syncer { vault: &mut a.vault, api: &mut Renamed(w.google()), provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .leave_calendar(Account::WORK, true, true)
        .unwrap();
    for _ in 0..2 {
        assert!(sync_api(&mut a, &mut Renamed(w.google())).skipped.is_empty());
    }
    assert_eq!(mails(&w), ["invite"], "the guests must not get a cancellation");

    // Both still reach the guests with a change, once.
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Workshop"));
    for _ in 0..2 {
        sync_api(&mut b, &mut Renamed(w.google()));
        sync_api(&mut a, &mut Renamed(w.google()));
    }
    assert_eq!(mails(&w), ["invite", "update"]);

    // Opened anew under the new name, it does not look like a duplicate under the old one.
    b.edit("calendars/work/x.ics", |t| t.replace("X-KABOOME-INVITE:OPEN\r\n", ""));
    sync_api(&mut b, &mut Renamed(w.google()));
    b.edit("calendars/work/x.ics", |t| t.replace("END:VEVENT", "X-KABOOME-INVITE:OPEN\r\nEND:VEVENT"));
    sync_api(&mut b, &mut Renamed(w.google()));
    let before = mails(&w);
    for _ in 0..2 {
        a.sync(&w, NOW);
        sync_api(&mut b, &mut Renamed(w.google()));
    }
    assert_eq!(mails(&w), before);
    assert!(invitation(&w, Account::WORK).is_some());
}

#[test]
fn a_claim_made_anew_under_another_name_keeps_the_tag_of_the_invitation() {
    let w = World::new("claim-anew");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    a.sync(&w, NOW);
    for _ in 0..2 {
        sync_api(&mut b, &mut Renamed(w.google()));
    }
    // The claim goes while the invitation stands.
    let claim = live(&w, Cal::Data).into_iter().find(|e| e.marker() == Some("claim")).unwrap();
    w.google().delete(Cal::Data, &claim.id, &claim.etag).unwrap();
    let mut api = Dropped(Renamed(w.google()));
    let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
    let mut r = Report::default();
    s.pull(&mut r).unwrap();
    // Whether it had to change the invitation, and so failed, is not the point.
    let _ = s.push(ts(NOW), &mut r);
    assert!(live(&w, Cal::Data).iter().any(|e| e.marker() == Some("claim")), "claimed anew");
    for _ in 0..2 {
        a.sync(&w, NOW);
        sync_api(&mut b, &mut Renamed(w.google()));
    }
    assert_eq!(mails(&w), ["invite"], "the guests must not get a cancellation");
    assert!(invitation(&w, Account::WORK).is_some());
}

#[test]
fn an_invitation_that_does_not_name_its_claim_is_never_cancelled_as_a_duplicate() {
    let w = World::new("claim-old");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    sync_bound(&mut a, &w, office());
    // As an older version sent it: no claim, and nothing about one in the invitation.
    let mut g = w.google();
    let mut sent = invitation(&w, office()).unwrap();
    sent.private.remove("kbc");
    sent.invite = false;
    g.update(Cal::Primary(office()), &sent, &sent.etag).unwrap();
    let claim = live(&w, Cal::Data).into_iter().find(|e| e.marker() == Some("claim")).unwrap();
    g.delete(Cal::Data, &claim.id, &claim.etag).unwrap();
    // Set up anew, so it knows only what the provider has.
    let mut a = w.device("a-again");
    sync_bound(&mut b, &w, projects());
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, projects());
    }
    assert!(!mails(&w).contains(&"cancel".to_owned()), "{:?}", mails(&w));
    assert!(invitation(&w, office()).is_some());
}

/// A provider like Outlook, which cannot refuse a second record with the same ID
/// written at the same moment: the second claim is kept next to the first, and
/// listings bring both, over and over.
struct Twins<'a> {
    bound: Bound,
    twin: &'a std::cell::RefCell<Option<RemoteEvent>>,
    twin_first: bool,
}

impl CalendarApi for Twins<'_> {
    fn binding(&self, a: Account) -> Option<String> {
        self.bound.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        let mut page = self.bound.list(cal, token)?;
        if cal == Cal::Data
            && let Some(twin) = self.twin.borrow().clone()
        {
            page.events.retain(|e| e.id != twin.id);
            let first = self.bound.get(cal, &twin.id)?;
            page.events.extend(if self.twin_first { [twin, first] } else { [first, twin] });
        }
        Ok(page)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.bound.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        match self.bound.insert(cal, ev) {
            Err(kaboome_core::google::ApiError::Conflict) if ev.marker() == Some("claim") => {
                let twin = RemoteEvent { etag: "twin".into(), ..ev.clone() };
                assert!(self.twin.replace(Some(twin.clone())).is_none(), "one race only");
                Ok(twin)
            }
            other => other,
        }
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.bound.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.bound.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.bound.cancel(cal, id, etag)
    }
}

#[test]
fn two_claims_of_the_same_moment_leave_exactly_one_invitation() {
    // Whatever order each device gets them in.
    for (a_first, b_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let w = World::new("claim-twins");
        let (mut phone, mut a, mut b) = (w.device("phone"), w.device("a"), w.device("b"));
        phone.add(Item::Event(open_event("x", Account::WORK)));
        phone.sync_reaching(&w, NOW, &[Account::PRIVATE]);
        let twin = std::cell::RefCell::new(None);
        let api = |to, twin_first| Twins { bound: Bound { google: w.google(), to }, twin: &twin, twin_first };
        for (d, to) in [(&mut a, office()), (&mut b, projects())] {
            Syncer { vault: &mut d.vault, api: &mut api(to, false), provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
                .pull(&mut Report::default())
                .unwrap();
        }
        for (d, to) in [(&mut a, office()), (&mut b, projects())] {
            Syncer { vault: &mut d.vault, api: &mut api(to, false), provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
                .push(ts(NOW), &mut Report::default())
                .unwrap();
        }
        assert_eq!(mails(&w), ["invite", "invite"], "both were sent");
        for _ in 0..3 {
            sync_api(&mut a, &mut api(office(), a_first));
            sync_api(&mut b, &mut api(projects(), b_first));
        }
        assert_eq!(mails(&w), ["invite", "invite", "cancel"], "one of them goes, once");
        assert!(invitation(&w, office()).is_none(), "the earlier claim");
        assert!(invitation(&w, projects()).is_some());
        for d in [&a, &b] {
            assert_eq!(stored(d, "x").invite, Invite::Open);
        }
    }
}

#[test]
fn a_protected_import_defers_only_its_own_remote_revision() {
    deferred("deferred", true);
}

/// The mailboxes are checked beside the sync, which then did not know of it at the start.
#[test]
fn an_import_during_a_sync_defers_only_its_own_remote_revision() {
    deferred("deferred-later", false);
}

fn deferred(name: &str, known: bool) {
    let world = World::new(name);
    let mut phone = world.device("phone");
    let mut desktop = world.device("desktop");
    phone.sync(&world, NOW);
    let uid = "invite-pending";
    phone.vault.propose(&event(uid)).unwrap();
    let Item::Event(mut remote) = event(uid) else { unreachable!() };
    remote.summary = "Remote revision".into();
    desktop.add(Item::Event(remote));
    desktop.add(event("unrelated"));
    desktop.sync(&world, NOW);
    let mut report = Report::default();
    if known {
        report.protected.insert(uid.into());
    }
    let mut api = world.google();
    let mut sync = Syncer {
        vault: &mut phone.vault,
        api: &mut api,
        provider: &AwsLc,
        keys: &phone.keys,
        ivs: &phone.ivs,
    };
    sync.pull(&mut report).unwrap();
    sync.push(ts(NOW), &mut report).unwrap();
    assert!(report.deferred > 0);
    assert!(phone.vault.snapshot().unwrap().contains_key("unrelated"));
    assert!(!phone.vault.snapshot().unwrap().contains_key(uid));
    assert_eq!(phone.vault.review().unwrap()[0].key(), uid);
    phone.vault.reject(&[uid.into()]).unwrap();
    phone.sync(&world, NOW);
    assert_eq!(phone.vault.snapshot().unwrap()[uid].summary(), "Remote revision");
}

/// The phone changed the title of an accepted invitation, the desktop its place, and a mail
/// with a new version of it arrives on the phone. Nothing of the three may get lost,
/// also if the desktop's record was damaged and a tablet that did not know it wrote over it.
#[test]
fn an_import_during_a_sync_loses_no_edit_of_another_device() {
    #[derive(Debug, PartialEq, Clone, Copy)]
    enum Mail {
        Known,
        BeforePull,
        BeforePush,
    }
    let mails = [(Mail::Known, false), (Mail::BeforePull, false), (Mail::BeforePush, false), (Mail::BeforePush, true)];
    for ((mail, late), damaged) in mails.into_iter().flat_map(|m| [(m, false), (m, true)]) {
        let w = World::new("deferred-both");
        let (mut phone, mut desktop, mut tablet) = (w.device("phone"), w.device("desktop"), w.device("tablet"));
        let uid = "invite-both";
        let stored = |d: &Device| match d.vault.snapshot().unwrap().remove(uid) {
            Some(Item::Event(e)) => e,
            other => panic!("{other:?}"),
        };
        phone.add(event(uid));
        phone.sync(&w, NOW);
        desktop.sync(&w, NOW);
        tablet.sync(&w, NOW);
        let mut place = |desktop: &mut Device| {
            let e = Event { location: "Room 7".into(), ..stored(desktop) };
            desktop.vault.save_user_item(&Item::Event(e), false).unwrap();
            desktop.sync(&w, NOW);
            if damaged {
                damage(&w, &record_id(desktop, uid));
                tablet.sync(&w, NOW);
            }
        };
        let e = Event { summary: "My title".into(), ..stored(&phone) };
        phone.vault.save_user_item(&Item::Event(e), false).unwrap();
        // Before the phone's pull, or only after it.
        if !late {
            place(&mut desktop);
        }
        let arrives = |v: &Vault| {
            let Some(Item::Event(e)) = v.snapshot().unwrap().remove(uid) else { panic!() };
            v.propose_update(&Item::Event(Event { description: "New agenda".into(), ..e })).unwrap();
        };
        let mut report = Report::default();
        if mail == Mail::Known {
            report.protected.insert(uid.into());
        }
        if mail != Mail::BeforePush {
            arrives(&phone.vault);
        }
        let mut api = w.google();
        let mut sync = Syncer {
            vault: &mut phone.vault,
            api: &mut api,
            provider: &AwsLc,
            keys: &phone.keys,
            ivs: &phone.ivs,
        };
        sync.pull(&mut report).unwrap();
        if late {
            place(&mut desktop);
        }
        if mail == Mail::BeforePush {
            arrives(sync.vault);
        }
        // With what the desktop has just written.
        let mut api = w.google();
        let mut sync = Syncer { api: &mut api, ..sync };
        sync.push(ts(NOW), &mut report).unwrap();
        assert_eq!(report.skipped, Vec::<String>::new(), "{mail:?}: waiting is nothing to report");
        assert_eq!(phone.vault.review().unwrap().len(), 1, "{mail:?}: still waits");
        phone.approve_all();
        for _ in 0..3 {
            phone.sync(&w, NOW);
            desktop.sync(&w, NOW);
            tablet.sync(&w, NOW);
        }
        for d in [&phone, &desktop, &tablet] {
            let e = stored(d);
            let all = (e.summary.as_str(), e.location.as_str(), e.description.as_str());
            assert_eq!(all, ("My title", "Room 7", "New agenda"), "{mail:?}, late: {late}, damaged: {damaged}");
        }
    }
}

/// The planner settings are one record for all devices, merged setting by setting:
/// every device plans the same, and no provider can read them.
#[test]
fn planner_settings_reach_every_device_and_nobody_else() {
    use kaboome_core::settings::Planner;
    let w = World::new("planner");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(mut t) = task("t1") else { unreachable!() };
    t.duration = SignedDuration::from_hours(5);
    a.add(Item::Task(t));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let records = |w: &World| {
        let events = w.google().events(Cal::Data);
        events.into_iter().filter(|e| e.marker() == Some("settings")).collect::<Vec<_>>()
    };
    assert!(records(&w).is_empty(), "nothing was changed, nothing is written");

    // Different settings on both before they sync: both changes stay.
    let p = a.vault.planner().unwrap();
    a.vault.set_planner(&p, &Planner { focus_break_mins: 45, ..p }).unwrap();
    b.vault.set_planner(&p, &Planner { focus_max_mins: 75, free_window_mins: 60, ..p }).unwrap();
    for _ in 0..2 {
        a.sync(&w, NOW);
        b.sync(&w, NOW);
    }
    let want = Planner { focus_break_mins: 45, focus_max_mins: 75, free_window_mins: 60, ..p };
    assert_eq!((a.vault.planner().unwrap(), b.vault.planner().unwrap()), (want, want));
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap(), "the same plan");
    assert_eq!((a.sync(&w, NOW).pushed, b.sync(&w, NOW).pushed), (0, 0), "nobody corrects the other");

    // The same setting on both: the later change, everywhere.
    a.vault.set_planner(&want, &Planner { focus_break_mins: 0, ..want }).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.vault.set_planner(&want, &Planner { focus_break_mins: 30, ..want }).unwrap();
    for _ in 0..2 {
        b.sync(&w, NOW);
        a.sync(&w, NOW);
    }
    assert_eq!(a.vault.planner().unwrap().focus_break_mins, 30);
    assert_eq!(b.vault.planner().unwrap().focus_break_mins, 30);

    let found = records(&w);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start, "2000-01-01T00:00:00Z".parse().unwrap(), "at the dummy date like every record");
    // (Nothing as short as "mins", which the random Base64 has by chance now and then.)
    let seen = w.google_text();
    for word in ["focus_break", "focus_max", "free_window"] {
        assert!(!seen.contains(word), "{word} in {seen}");
    }
}

#[test]
fn planner_settings_survive_a_new_key() {
    use kaboome_core::settings::Planner;
    let w = World::new("planner-rotated");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let p = a.vault.planner().unwrap();
    a.vault.set_planner(&p, &Planner { focus_break_mins: 45, ..p }).unwrap();
    a.sync(&w, NOW);
    let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
    let old = std::mem::replace(&mut a.keys, new.derive(&AwsLc).unwrap());
    let mut api = w.google();
    Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .reseal_own(&old)
        .unwrap();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    assert_eq!(b.vault.planner().unwrap(), p, "without the key it stays out");
    b.keys = new.derive(&AwsLc).unwrap();
    b.sync(&w, NOW);
    assert_eq!(b.vault.planner().unwrap().focus_break_mins, 45);
}

/// A settings record this version cannot read stays as it is, also after a rotation.
#[test]
fn settings_of_a_newer_version_are_not_written_over() {
    use kaboome_core::settings::Planner;
    let w = World::new("planner-newer");
    let mut a = w.device("a");
    let p = a.vault.planner().unwrap();
    a.vault.set_planner(&p, &Planner { focus_break_mins: 45, ..p }).unwrap();
    a.sync(&w, NOW);
    let mut ev = w.google().events(Cal::Data).into_iter().find(|e| e.marker() == Some("settings")).unwrap();
    let mut bytes = Vec::new();
    ciborium::into_writer(&"another form", &mut bytes).unwrap();
    let sealer = kaboome_core::crypto::Sealer { provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
    ev.description = sealer.seal_compressed("settings", &ev.id, &bytes).unwrap();
    w.google().update(Cal::Data, &ev, &ev.etag).unwrap();

    let there = || w.google().get(Cal::Data, &ev.id).unwrap().description;
    a.vault.set_planner(&p, &Planner { focus_break_mins: 30, ..p }).unwrap();
    assert_eq!(a.sync(&w, NOW).newer.len(), 1);
    assert_eq!(there(), ev.description);
    let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
    let old = std::mem::replace(&mut a.keys, new.derive(&AwsLc).unwrap());
    let mut api = w.google();
    Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .reseal_own(&old)
        .unwrap();
    a.sync(&w, NOW);
    assert_eq!(there(), ev.description, "nor after a rotation");
    assert_eq!(a.vault.planner().unwrap().focus_break_mins, 30, "the choice waits here");
}

/// Focus time created by hand: the same on every device, and for the providers
/// nothing but an anonymous free "Blocked" in its own calendar.
#[test]
fn focus_time_by_hand_is_blocked_and_nothing_else_for_the_providers() {
    let w = World::new("hand-focus");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let (from, to) = (ts("2026-11-02T19:00:00"), ts("2026-11-02T20:00:00"));
    let uid = a.vault.add_focus(Account::WORK, from, to, ts(NOW)).unwrap();
    a.sync(&w, NOW);
    assert_eq!(b.sync(&w, NOW).pushed, 0, "b has nothing to correct");
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
    assert!(matches!(&b.vault.snapshot().unwrap()[&uid], Item::Block(b) if b.pinned && b.is_focus()));

    let g = w.google();
    let shown: Vec<_> = g.events(Cal::Primary(Account::WORK)).into_iter().filter(|e| e.start == from).collect();
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].summary.as_str(), shown[0].busy, shown[0].end), ("Blocked", false, to));
    assert!(g.events(Cal::Primary(Account::PRIVATE)).is_empty(), "free time blocks no other calendar");
    let seen = w.google_text();
    for word in ["Focus", "PINNED", uid.as_str(), "Phoenix"] {
        assert!(!seen.contains(word), "{word} in {seen}");
    }

    b.vault.remove_focus(&uid, ts(NOW)).unwrap();
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    assert!(!a.vault.snapshot().unwrap().contains_key(&uid));
    assert!(w.google().events(Cal::Primary(Account::WORK)).iter().all(|e| e.cancelled || e.start != from));
}

/// "Keep this time" is merged like any field and reaches no provider, not even with
/// an event that is readable there, copied and sent to guests.
#[test]
fn a_fixed_time_is_merged_and_stays_out_of_the_providers_data() {
    let w = World::new("fixed");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let mut e = open_event("x", Account::WORK);
    e.also = vec![(Account::PRIVATE, Visibility::Details)];
    a.add(Item::Event(e));
    let mut hidden = open_event("y", Account::PRIVATE);
    (hidden.invite, hidden.attendees) = (Invite::Private, vec![]);
    a.add(Item::Event(hidden));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let shown = |w: &World| {
        let mut v = Vec::new();
        for cal in [Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)] {
            v.extend(w.google().events(cal).into_iter().map(|e| (e.id.clone(), e.etag.clone())));
        }
        v
    };
    let (before, told) = (shown(&w), w.google().notices().len());
    assert!(!before.is_empty());

    // Offline: A fixes the time, B renames the event.
    let event = |d: &Device, uid: &str| match d.vault.snapshot().unwrap().remove(uid) {
        Some(Item::Event(e)) => e,
        other => panic!("{other:?}"),
    };
    for uid in ["x", "y"] {
        a.vault.save_user_item(&Item::Event(Event { fixed: true, ..event(&a, uid) }), true).unwrap();
    }
    assert_eq!(shown(&w), before);
    b.vault.save_user_item(&Item::Event(Event { location: "Elsewhere".into(), ..event(&b, "y") }), true).unwrap();
    for _ in 0..2 {
        a.sync(&w, NOW);
        b.sync(&w, NOW);
    }
    for d in [&a, &b] {
        assert!(event(d, "x").fixed);
        assert!(event(d, "y").fixed && event(d, "y").location == "Elsewhere");
    }
    assert_eq!(shown(&w), before, "nothing to write anew for the providers");
    assert_eq!(w.google().notices().len(), told, "no guest hears of it");
    let seen = w.google_text();
    for word in ["PINNED", "pinned", "fixed"] {
        assert!(!seen.contains(word), "{word} in {seen}");
    }
}

/// The review points out a change that moves a fixed event, whoever wrote it.
#[test]
fn the_review_points_out_a_moved_fixed_event() {
    let w = World::new("fixed-review");
    let mut a = w.device("a");
    let mut e = open_event("x", Account::PRIVATE);
    (e.invite, e.attendees, e.fixed) = (Invite::Private, vec![], true);
    a.add(Item::Event(e.clone()));
    let path = a.file("calendars/private/x.ics");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("X-KABOOME-PINNED:TRUE"));
    let start = text.lines().find(|l| l.starts_with("DTEND")).unwrap().to_owned();
    let later = "DTEND:20301102T180000Z";
    let warns = |a: &Device, text: String| {
        fs::write(&path, text).unwrap();
        let c = a.vault.review().unwrap();
        assert_eq!(c.len(), 1, "{c:?}");
        c[0].moves_fixed()
    };
    assert!(warns(&a, text.replace(&start, later)));
    assert!(warns(&a, text.replace(&start, later).replace("X-KABOOME-PINNED:TRUE\r\n", "")), "unlocked on the way");
    assert!(!warns(&a, text.replace("SUMMARY:", "SUMMARY:New ")));
    assert!(!warns(&a, text.replace("X-KABOOME-PINNED:TRUE\r\n", "")), "shown as a field, but it moves nothing");
    let fields = kaboome_core::diff::fields(&Item::Event(e), a.vault.tz());
    assert!(fields.iter().any(|f| f.label == kaboome_core::t!("field.fixed")));
}

/// The settings stay open while a sync brings another device's change: choosing
/// something else there does not take it back.
#[test]
fn an_open_settings_page_does_not_take_back_what_was_synced() {
    use kaboome_core::settings::Planner;
    let w = World::new("planner-open");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let shown = b.vault.planner().unwrap();
    a.vault.set_planner(&shown, &Planner { focus_break_mins: 45, ..shown }).unwrap();
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.vault.set_planner(&shown, &Planner { focus_max_mins: 60, ..shown }).unwrap();
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    for d in [&a, &b] {
        let p = d.vault.planner().unwrap();
        assert_eq!((p.focus_break_mins, p.focus_max_mins), (45, 60));
    }
}

/// A deletion over a damaged record brings the item back, but not while its calendar
/// cannot be asked: then the deletion waits as it is, and nothing is reported as back.
#[test]
fn a_damaged_record_is_not_brought_back_while_its_calendar_refuses() {
    for refuses_in_pull in [true, false] {
        let w = World::new("refused-damaged");
        let shared = w.root.join("shared.cbor");
        let (mut a, mut b) = (Member::new("refused-c", "family"), Member::new("refused-d", "home"));
        let key = MasterKeys::generate(&AwsLc).unwrap();
        a.set_key(&key);
        b.set_key(&key);
        let Item::Task(shop) = task("shop") else { unreachable!() };
        a.device.add(Item::Task(Task { account: a.local, day: None, ..shop }));
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
        let has = |m: &Member| m.items().iter().any(|i| i.uid() == "shop");

        let group = Cal::Primary(shared_id());
        let mut g = MockGoogle::open(&shared).unwrap();
        let mut rec = g.events(group).into_iter().find(|e| e.marker() == Some("record")).expect("the record");
        let etag = rec.etag.clone();
        rec.description.truncate(rec.description.len() - 8);
        g.update(group, &rec, &etag).unwrap();
        drop(g);
        // Found damaged, but it may not be written over yet.
        let refusing = |m: &Member, reading: bool| Refusing {
            google: m.api(&shared),
            account: m.local,
            reading,
            answer: kaboome_core::google::ApiError::NotFound,
        };
        let mut api = refusing(&a, false);
        sync_with(&mut a.device, &mut api);
        assert!(has(&a));

        a.device.vault.delete_user_item("shop").unwrap();
        let mut api = refusing(&a, true);
        let r = if refuses_in_pull {
            sync_with(&mut a.device, &mut api)
        } else {
            let (d, mut r) = (&mut a.device, Report::default());
            Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
                .push(ts(NOW), &mut r)
                .unwrap();
            r
        };
        assert!(!has(&a) && r.deleted_remote == 0 && r.skipped.len() == 1, "in pull: {refuses_in_pull}: {r:?}");

        // The calendar is back: the item, too, once and repaired. Then it can go.
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
        assert!(has(&a) && has(&b), "in pull: {refuses_in_pull}");
        a.device.vault.delete_user_item("shop").unwrap();
        a.sync(&shared, NOW);
        b.sync(&shared, NOW);
        assert!(!has(&a) && !has(&b), "in pull: {refuses_in_pull}");
    }
}

// ---- Undo --------------------------------------------------------------------

/// Still within the undo window of an action at `NOW`, and after it.
const WITHIN: &str = "2026-11-02T08:00:05";
const AFTER: &str = "2026-11-02T08:00:11";

/// An action of the app at `NOW` (see the command wrapper `with_undo`).
fn act(d: &mut Device, f: impl FnOnce(&mut Vault)) -> kaboome_core::undo::Undo {
    let before = d.vault.undo_begin(ts(NOW)).unwrap();
    f(&mut d.vault);
    d.vault.undo_note(before, ts(NOW)).unwrap().expect("something changed")
}

fn delete(d: &mut Device, uid: &str) -> kaboome_core::undo::Undo {
    act(d, |v| {
        v.delete_user_item(uid).unwrap();
        v.replan(ts(NOW)).unwrap();
    })
}

/// Signing out, choosing another calendar and removing the account: what the account's calendar
/// showed is gone here, so undo must not bring any of it back. If the calendar could not be left
/// (offline), undo is still there.
#[test]
fn nothing_can_be_undone_once_its_calendar_was_left() {
    for (keep_plain, offline) in [(true, false), (false, false), (false, true)] {
        let case = format!("keep plain: {keep_plain}, offline: {offline}");
        let w = World::new("undo-left");
        let mut a = w.device("a");
        w.own_native(Account::WORK, "lunch", "Lunch", "2026-11-02T12:00:00", "2026-11-02T13:00:00");
        let Item::Event(own) = event("own") else { unreachable!() };
        a.add(Item::Event(Event { account: Account::WORK, ..own }));
        a.sync(&w, NOW);
        let uids: Vec<String> = a.vault.snapshot().unwrap().into_keys().collect();
        let lunch = uids.iter().find(|u| u.ends_with("lunch")).unwrap().clone();
        let undos = [delete(&mut a, &lunch), delete(&mut a, "own")];

        let writes = if offline { 0 } else { usize::MAX };
        let mut api = withdrawn::Cut(Bound { google: w.google(), to: office() }, writes);
        let left = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
            .leave_calendar(Account::WORK, true, keep_plain);
        assert_eq!(left.is_err(), offline, "{case}");
        for undo in &undos {
            assert_eq!(a.vault.undo(undo, ts(WITHIN)).is_ok(), offline, "{case}");
        }
        let there = a.vault.snapshot().unwrap();
        assert_eq!([&lunch, "own"].map(|u| there.contains_key(u)), [offline; 2], "{case}");
    }
}

/// The provider's side of removing an event: an invitation is declined (its
/// organizer hears of it), an own one deleted. Neither happens while it can be undone.
#[test]
fn a_removed_native_event_waits_at_the_provider_until_undo_is_over() {
    let w = World::new("undo-native");
    let mut a = w.device("a");
    w.invite_as_guest(Account::WORK, "meeting1", "Board meeting", "2026-11-02T10:00:00", "2026-11-02T11:00:00");
    w.own_native(Account::WORK, "lunch", "Lunch", "2026-11-02T12:00:00", "2026-11-02T13:00:00");
    a.sync(&w, NOW);
    let state = |id: &str| {
        let e = w.google().get(Cal::Primary(Account::WORK), id).unwrap();
        (e.cancelled, e.declined)
    };
    let uids: Vec<String> = a.vault.snapshot().unwrap().into_keys().collect();
    let native = |id: &str| uids.iter().find(|u| u.ends_with(id)).unwrap().clone();
    let (meeting, lunch) = (native("meeting1"), native("lunch"));

    let undo = delete(&mut a, &meeting);
    let _ = delete(&mut a, &lunch);
    // Anything else goes out meanwhile.
    a.add(task("t1"));
    let r = a.sync(&w, WITHIN);
    assert!(r.held && r.pushed >= 1, "{r:?}");
    assert_eq!((state("meeting1"), state("lunch")), ((false, false), (false, false)));

    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    assert!(a.vault.snapshot().unwrap().contains_key(&meeting));
    let r = a.sync(&w, AFTER);
    assert!(!r.held);
    assert_eq!(state("meeting1"), (false, false), "never declined");
    assert_eq!(state("lunch"), (true, false), "not undone: deleted after the window");
    assert!(a.vault.snapshot().unwrap().contains_key(&meeting));
}

/// Guests the provider invited hear nothing of a deletion or a change that is undone.
#[test]
fn guests_hear_nothing_of_what_is_undone() {
    let w = World::new("undo-invite");
    let mut a = w.device("a");
    a.add(Item::Event(open_event("workshop", Account::PRIVATE)));
    a.sync(&w, NOW);
    let notices = w.google().notices().len();
    assert_eq!(notices, 1, "invited");

    let undo = delete(&mut a, "workshop");
    assert!(a.sync(&w, WITHIN).held);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    let undo = act(&mut a, |v| {
        let mut e = open_event("workshop", Account::PRIVATE);
        e.start = ts("2026-11-04T11:00:00");
        v.save_user_item(&Item::Event(e), true).unwrap();
    });
    assert!(a.sync(&w, WITHIN).held);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    assert_eq!(w.google().notices().len(), notices, "{:?}", w.google().notices());

    delete(&mut a, "workshop");
    a.sync(&w, AFTER);
    assert!(w.google().notices().last().unwrap().starts_with("cancel:"));
}

/// Making an event readable cannot be taken back once a provider has seen it. So
/// until undo is over, no calendar holds a word of it.
#[test]
fn what_was_made_readable_and_undone_was_never_readable() {
    let w = World::new("undo-plain");
    let mut a = w.device("a");
    let Item::Event(mut e) = event("dentist") else { unreachable!() };
    e.summary = SECRET.into();
    a.add(Item::Event(e.clone()));
    a.sync(&w, NOW);
    let readable = |a: &mut Device, e: &Event| {
        let mut new = Event { encrypt: false, also: vec![(Account::WORK, Visibility::Details)], ..e.clone() };
        act(a, |v| {
            v.release(&mut new, Some(e), true).unwrap();
            v.save_user_item(&Item::Event(new), true).unwrap()
        })
    };
    let undo = readable(&mut a, &e);
    assert!(a.sync(&w, WITHIN).held);
    assert!(!w.google_text().contains("Phoenix"), "{}", w.google_text());
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    assert!(!w.google_text().contains("Phoenix"), "{}", w.google_text());

    readable(&mut a, &e);
    a.sync(&w, AFTER);
    assert!(w.google_text().contains("Phoenix"), "sent once undo is over");
}

/// Another device's edit arrives while the undo is offered.
#[test]
fn undo_keeps_what_another_device_changed_meanwhile() {
    let w = World::new("undo-concurrent");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    for uid in ["t1", "t2", "t3"] {
        a.add(task(uid));
    }
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let edit = |v: &mut Vault, uid: &str, f: &dyn Fn(&mut Task)| {
        let Some(Item::Task(mut t)) = v.snapshot().unwrap().remove(uid) else { panic!("no {uid}") };
        f(&mut t);
        v.save_user_item(&Item::Task(t), false).unwrap();
    };
    let changed = act(&mut a, |v| {
        edit(v, "t1", &|t| t.summary = "Wrong title".into());
        edit(v, "t2", &|t| (t.summary, t.priority) = ("Wrong title".into(), 5));
    });
    let deleted = delete(&mut a, "t3");
    // Later than a's edits: another field of t1, the same one of t2, and t3.
    std::thread::sleep(std::time::Duration::from_millis(5));
    edit(&mut b.vault, "t1", &|t| t.priority = 1);
    edit(&mut b.vault, "t2", &|t| t.summary = "Title from B".into());
    edit(&mut b.vault, "t3", &|t| t.priority = 2);
    b.sync(&w, WITHIN);
    a.sync(&w, WITHIN);

    a.vault.undo(&deleted, ts(WITHIN)).unwrap();
    a.vault.undo(&changed, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    b.sync(&w, AFTER);
    a.sync(&w, AFTER);
    for d in [&a, &b] {
        let is = |uid: &str| (d.task(uid).summary, d.task(uid).priority);
        assert_eq!(is("t1"), (SECRET.into(), 1), "only the title goes back");
        assert_eq!(is("t2"), ("Title from B".into(), 3), "b's title came later");
        assert_eq!(is("t3"), (SECRET.into(), 2), "back with b's edit");
    }
}

/// Deleted on another device meanwhile: an undone edit does not bring it back, an
/// undone deletion does, as an edit made now.
#[test]
fn undo_and_a_deletion_on_another_device() {
    let w = World::new("undo-deleted");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(task("t1"));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let undo = delete(&mut a, "t1");
    b.vault.delete_user_item("t1").unwrap();
    b.sync(&w, WITHIN);
    a.sync(&w, WITHIN);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    b.sync(&w, AFTER);
    assert_eq!((a.task("t1").summary, b.task("t1").summary), (SECRET.into(), SECRET.into()));

    let undo = act(&mut a, |v| {
        let Some(Item::Task(t)) = v.snapshot().unwrap().remove("t1") else { unreachable!() };
        v.save_user_item(&Item::Task(Task { priority: 1, ..t }), false).unwrap();
    });
    a.vault.delete_user_item("t1").unwrap();
    assert!(a.vault.undo(&undo, ts(WITHIN)).is_err());
    assert!(!a.vault.snapshot().unwrap().contains_key("t1"));
}

/// After the window the change may be at the provider: refused, not half undone.
#[test]
fn undo_is_refused_once_the_change_may_have_been_sent() {
    let w = World::new("undo-late");
    let mut a = w.device("a");
    a.add(task("t1"));
    a.sync(&w, NOW);
    let undo = delete(&mut a, "t1");
    assert!(a.vault.undo(&undo, ts(AFTER)).is_err());
    assert!(!a.vault.snapshot().unwrap().contains_key("t1"));

    // The user wants to send now.
    a.add(task("t2"));
    a.sync(&w, AFTER);
    let _ = delete(&mut a, "t2");
    a.vault.release_held().unwrap();
    assert!(!a.sync(&w, WITHIN).held);
    // A clock set back does not hold a change for ever.
    a.add(task("t3"));
    let _ = delete(&mut a, "t3");
    let undo = act(&mut a, |v| v.save_user_item(&task("t4"), false).unwrap());
    let earlier = ts("2026-11-02T07:59:00");
    assert!(a.vault.held(earlier).unwrap().is_empty());
    assert!(a.vault.undo(&undo, earlier).is_err(), "it may have been sent");
}

/// "Done" pressed by mistake: the task is back and its work runs on.
#[test]
fn undoing_done_lets_the_work_run_on() {
    let w = World::new("undo-done");
    let mut a = w.device("a");
    a.add(task("t1"));
    a.add(task("t2"));
    a.vault.start_work("t1", ts("2026-11-02T07:00:00")).unwrap();
    let running = a.vault.running().unwrap().unwrap();
    let before = a.vault.snapshot().unwrap();
    let finish = |a: &mut Device| {
        act(a, |v| {
            let _ = v.finish_task("t1", None, ts(NOW)).unwrap();
        })
    };

    let undo = finish(&mut a);
    assert!(!a.vault.snapshot().unwrap().contains_key("t1") && a.vault.running().unwrap().is_none());
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    assert_eq!(a.vault.running().unwrap().unwrap(), running);
    assert_eq!(before.get("t1"), a.vault.snapshot().unwrap().get("t1"));

    // Other work was started since: that one stays the only one running.
    let undo = finish(&mut a);
    a.vault.start_work("t2", ts(WITHIN)).unwrap();
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    assert!(a.vault.running().unwrap().unwrap().is_for("t2"));
    let snap = a.vault.snapshot().unwrap();
    assert!(snap.contains_key("t1"));
    assert!(matches!(snap.get(&running.uid), Some(Item::Block(b)) if b.status == BlockStatus::Worked));
}

/// All or nothing: what an action created and somebody changed since is not thrown away.
#[test]
fn undoing_a_split_removes_the_steps_unless_one_was_changed() {
    let w = World::new("undo-split");
    let mut a = w.device("a");
    a.add(task("t1"));
    let split = |a: &mut Device| {
        let steps =
            [("One".to_owned(), SignedDuration::from_hours(1)), ("Two".to_owned(), SignedDuration::from_hours(1))];
        act(a, |v| drop(v.split_task("t1", &steps, ts(NOW)).unwrap()))
    };
    let tasks = |a: &Device| -> Vec<String> {
        a.vault
            .snapshot()
            .unwrap()
            .into_values()
            .filter(|i| matches!(i, Item::Task(_)))
            .map(|i| i.summary().to_owned())
            .collect()
    };
    let undo = split(&mut a);
    assert_eq!(tasks(&a).len(), 2);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    assert_eq!(tasks(&a), [SECRET]);

    let undo = split(&mut a);
    let one = a.vault.snapshot().unwrap().into_values().find(|i| i.summary() == "One").unwrap();
    let Item::Task(one) = one else { unreachable!() };
    a.vault.save_user_item(&Item::Task(Task { priority: 1, ..one }), false).unwrap();
    let e = a.vault.undo(&undo, ts(WITHIN)).unwrap_err().to_string();
    assert!(e.contains("One"), "{e}");
    assert_eq!(tasks(&a).len(), 2, "nothing happened");
}

/// A focus block moved by hand goes back to where the planner had it, and is the planner's again.
#[test]
fn undoing_a_move_gives_focus_time_back_to_the_planner() {
    let w = World::new("undo-move");
    let mut a = w.device("a");
    // Tomorrow's: a block of today would be under way.
    let Item::Task(t) = task("t1") else { unreachable!() };
    a.add(Item::Task(Task { day: Some("2026-11-03".parse().unwrap()), ..t }));
    a.vault.replan(ts(NOW)).unwrap();
    let before = a.vault.snapshot().unwrap();
    let block = before.values().find_map(|i| if let Item::Block(b) = i { Some(b.clone()) } else { None }).unwrap();
    let undo = act(&mut a, |v| {
        let day = SignedDuration::from_hours(5);
        let moved =
            kaboome_core::model::Block { start: block.start + day, end: block.end + day, pinned: true, ..block };
        v.save_user_item(&Item::Block(moved), false).unwrap();
        v.replan(ts(NOW)).unwrap();
    });
    assert_ne!(a.vault.snapshot().unwrap(), before);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    assert_eq!(a.vault.snapshot().unwrap(), before);
}

/// What follows from a held change waits with it: another device must not see focus
/// time vanish while the finished task is still there.
#[test]
fn focus_time_dropped_by_a_held_change_waits_with_it() {
    let w = World::new("undo-derived");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = task("t1") else { unreachable!() };
    a.add(Item::Task(Task { day: Some("2026-11-03".parse().unwrap()), ..t }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let records = |w: &World| live(w, Cal::Data).into_iter().map(|e| (e.id, e.etag)).collect::<Vec<_>>();
    let (sent, before) = (records(&w), b.vault.snapshot().unwrap());
    assert!(before.values().any(|i| matches!(i, Item::Block(_))));

    let undo = act(&mut a, |v| {
        let _ = v.finish_task("t1", None, ts(NOW)).unwrap();
        v.replan(ts(NOW)).unwrap();
    });
    assert!(a.vault.snapshot().unwrap().values().all(|i| !matches!(i, Item::Block(_))));
    assert!(a.sync(&w, WITHIN).held);
    b.sync(&w, WITHIN);
    assert_eq!(records(&w), sent);
    assert_eq!(b.vault.snapshot().unwrap(), before);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    a.sync(&w, AFTER);
    b.sync(&w, AFTER);
    assert_eq!(a.vault.snapshot().unwrap(), before);
    assert_eq!(b.vault.snapshot().unwrap(), before);
}

/// Both devices withdraw an invitation. Undoing it here must not send it again, although
/// the other device's version looks exactly like this one's.
#[test]
fn undo_does_not_reopen_what_another_device_closed_too() {
    for delete in [false, true] {
        let w = World::new("undo-consent");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(Item::Event(open_event("workshop", Account::PRIVATE)));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let close = |v: &mut Vault| {
            if delete {
                v.delete_user_item("workshop").unwrap();
            } else {
                let Some(Item::Event(e)) = v.snapshot().unwrap().remove("workshop") else { unreachable!() };
                v.save_user_item(&Item::Event(Event { invite: Invite::Private, ..e }), false).unwrap();
            }
        };
        let undo = act(&mut a, close);
        close(&mut b.vault);
        b.sync(&w, WITHIN);
        a.sync(&w, WITHIN);
        let before = a.vault.snapshot().unwrap();
        assert!(a.vault.undo(&undo, ts(WITHIN)).is_err(), "delete: {delete}");
        assert_eq!(a.vault.snapshot().unwrap(), before);
        a.sync(&w, AFTER);
        assert!(w.google().notices().last().unwrap().starts_with("cancel:"), "{:?}", w.google().notices());
    }
}

/// The same with an event the provider could read, encrypted or deleted on both devices:
/// the text must not come back without a new confirmation.
#[test]
fn undo_does_not_make_readable_again_what_another_device_took_back() {
    for delete in [false, true] {
        let w = World::new("undo-readable");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        let Item::Event(e) = event("dentist") else { unreachable!() };
        let mut e = Event { summary: SECRET.into(), encrypt: false, ..e };
        a.vault.release(&mut e, None, true).unwrap();
        a.vault.save_user_item(&Item::Event(e), true).unwrap();
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        // A deleted entry keeps its title in the mock.
        let readable = |w: &World| {
            [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)]
                .into_iter()
                .any(|c| live(w, c).iter().any(|e| format!("{e:?}").contains("Phoenix")))
        };
        assert!(readable(&w), "readable at first");
        let close = |v: &mut Vault| {
            if delete {
                v.delete_user_item("dentist").unwrap();
            } else {
                let Some(Item::Event(e)) = v.snapshot().unwrap().remove("dentist") else { unreachable!() };
                v.save_user_item(&Item::Event(Event { encrypt: true, ..e }), false).unwrap();
            }
        };
        let undo = act(&mut a, close);
        close(&mut b.vault);
        b.sync(&w, WITHIN);
        a.sync(&w, WITHIN);
        assert!(!readable(&w), "b took it back");
        assert!(a.vault.undo(&undo, ts(WITHIN)).is_err(), "delete: {delete}");
        a.sync(&w, AFTER);
        b.sync(&w, AFTER);
        assert!(!readable(&w), "delete: {delete}");
    }
}

/// The same where nothing but the release for one calendar is gone (#156), as when an
/// older version changes the event.
#[test]
fn undo_does_not_bring_back_a_release_another_device_withdrew() {
    for other_withdraws in [true, false] {
        let w = World::new(&format!("undo-release-{other_withdraws}"));
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
        a.add(Item::Event(also_at_work()));
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
        assert_eq!(readable_in(&w), vec![Cal::Primary(office())]);
        let withdraw = |v: &mut Vault| {
            let Some(Item::Event(e)) = v.snapshot().unwrap().remove("party") else { unreachable!() };
            v.save_user_item(&Item::Event(Event { released: vec![], ..e }), false).unwrap();
        };
        let undo = act(&mut a, withdraw);
        assert!(stored(&a, "party").released.is_empty());
        if other_withdraws {
            withdraw(&mut b.vault);
        }
        sync_bound(&mut b, &w, office());
        sync_bound(&mut a, &w, office());
        // Only this device's own withdrawal can be undone.
        assert_eq!(a.vault.undo(&undo, ts(WITHIN)).is_err(), other_withdraws);
        a.vault.release_held().unwrap();
        for _ in 0..2 {
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
        }
        let shown = if other_withdraws { vec![] } else { vec![Cal::Primary(office())] };
        assert_eq!(readable_in(&w), shown, "other: {other_withdraws}");
    }
}

/// A habit's day finished, synced while it can be undone, then undone.
#[test]
fn an_undone_day_of_a_habit_leaves_no_entry_anywhere() {
    let w = World::new("p-habit");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let Item::Task(t) = task("h") else { unreachable!() };
    a.add(Item::Task(Task {
        day: None,
        earliest: Some(ts("2026-11-02T07:00:00")),
        due: Some(ts("2026-11-02T21:00:00")),
        rrule: Some("FREQ=DAILY".into()),
        duration: SignedDuration::from_mins(30),
        ..t
    }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    let uid = format!("h~{}", kaboome_core::model::fmt_utc(ts("2026-11-02T07:00:00")));
    let undo = act(&mut a, |v| {
        let _ = v.finish_task(&uid, None, ts(NOW)).unwrap();
    });
    a.sync(&w, WITHIN);
    b.sync(&w, WITHIN);
    a.vault.undo(&undo, ts(WITHIN)).unwrap();
    for _ in 0..3 {
        a.sync(&w, AFTER);
        b.sync(&w, AFTER);
    }
    let entry = kaboome_core::history::day_entry_uid("h", ts("2026-11-02T07:00:00"));
    for d in [&a, &b] {
        assert!(d.task("h").done_at.is_empty());
        assert!(!d.vault.snapshot().unwrap().contains_key(&entry));
    }
    assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
}

/// A task finished, both devices sync within the window, undone (or not): both settle.
#[test]
fn both_devices_settle_after_a_sync_within_the_window() {
    for undone in [true, false] {
        let w = World::new("p-settles");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(task("t1"));
        a.add(task("t2"));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let undo = act(&mut a, |v| {
            let _ = v.finish_task("t1", None, ts(NOW)).unwrap();
        });
        for _ in 0..2 {
            a.sync(&w, WITHIN);
            b.sync(&w, WITHIN);
        }
        if undone {
            a.vault.undo(&undo, ts(WITHIN)).unwrap();
        }
        let mut last = 9;
        for _ in 0..5 {
            let (r, q) = (a.sync(&w, AFTER), b.sync(&w, AFTER));
            last = r.pushed + r.deleted_remote + q.pushed + q.deleted_remote;
        }
        assert_eq!(last, 0);
        assert_eq!(a.vault.snapshot().unwrap(), b.vault.snapshot().unwrap());
        assert_eq!(b.vault.snapshot().unwrap().contains_key("t1"), undone);
    }
}

// ---- Details released for one calendar at the provider (#156) ----

const DETAILS: [&str; 3] = ["Surprise party", "Rooftop bar", "Bring the cake"];

fn party() -> Event {
    let Item::Event(mut e) = event("party") else { unreachable!() };
    (e.summary, e.location, e.description) = (DETAILS[0].into(), DETAILS[1].into(), DETAILS[2].into());
    e
}

/// Shown with details in "work" too.
fn also_at_work() -> Event {
    Event { also: vec![(Account::WORK, Visibility::Details)], ..party() }
}

/// A device whose "work" is the calendar `to`.
fn device_at(w: &World, name: &str, to: Account) -> Device {
    let d = w.device(name);
    use_calendar(&d, to);
    d
}

fn use_calendar(d: &Device, to: Account) {
    d.vault.set_meta("login.calendar.work", to.as_str().as_bytes()).unwrap();
}

/// Every calendar at the provider with something of the event to read in it.
fn readable_in(w: &World) -> Vec<Cal> {
    let all = [Account::PRIVATE, Account::WORK, office(), projects()].map(Cal::Primary).into_iter().chain([Cal::Data]);
    all.filter(|c| {
        let text = format!("{:?}", live(w, *c));
        DETAILS.iter().any(|s| text.contains(s))
    })
    .collect()
}

fn blocked_in(w: &World, a: Account) -> usize {
    live(w, Cal::Primary(a)).iter().filter(|e| e.marker() == Some("blocker") && e.busy).count()
}

/// Both ways to release an event: in its home calendar, and in a further one.
fn released_both_ways() -> [Event; 2] {
    [Event { account: Account::WORK, encrypt: false, ..party() }, also_at_work()]
}

#[test]
fn details_reach_only_the_calendar_they_were_confirmed_for() {
    for (i, e) in released_both_ways().into_iter().enumerate() {
        let w = World::new(&format!("released-{i}"));
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
        a.add(Item::Event(e));
        for _ in 0..2 {
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, projects());
        }
        assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "case {i}");
        assert_eq!((blocked_in(&w, office()), blocked_in(&w, projects())), (0, 1), "case {i}");
        assert_eq!(a.vault.unconfirmed(&stored(&a, "party")).unwrap(), vec![]);
        assert_eq!(b.vault.unconfirmed(&stored(&b, "party")).unwrap(), vec![Account::WORK], "case {i}");

        // What the app saves on its own (a check mark, a finished day) confirms nothing.
        let mut e = stored(&b, "party");
        e.set_done_at(e.start, true);
        b.vault.save_user_item(&Item::Event(e), true).unwrap();
        sync_bound(&mut b, &w, projects());
        assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "case {i}");

        // Asked again there, the user agrees: now both, and it stays that way.
        assert_eq!(b.vault.to_confirm(ts(NOW)).unwrap().len(), 1);
        b.vault.confirm_details("party", &[Account::WORK]).unwrap();
        assert!(b.vault.to_confirm(ts(NOW)).unwrap().is_empty());
        for _ in 0..2 {
            sync_bound(&mut b, &w, projects());
            sync_bound(&mut a, &w, office());
        }
        assert_eq!(readable_in(&w), vec![Cal::Primary(office()), Cal::Primary(projects())], "case {i}");
        assert_eq!(stored(&a, "party").released, stored(&b, "party").released);
    }
}

#[test]
fn devices_with_the_same_calendar_agree_on_the_copy() {
    let w = World::new("released-same");
    let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
    a.add(Item::Event(also_at_work()));
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
    }
    for d in [&mut a, &mut b] {
        let r = sync_bound(d, &w, office());
        assert_eq!((r.owned_written, r.owned_deleted), (0, 0), "nothing flickers: {r:?}");
    }
    assert_eq!(readable_in(&w), vec![Cal::Primary(office())]);
}

#[test]
fn another_calendar_for_the_account_needs_a_new_confirmation() {
    let w = World::new("released-rebound");
    let mut a = device_at(&w, "a", office());
    a.add(Item::Event(also_at_work()));
    sync_bound(&mut a, &w, office());
    assert_eq!(readable_in(&w), vec![Cal::Primary(office())]);
    // What choosing another calendar does: the entries in the old one go.
    let mut api = Bound { google: w.google(), to: office() };
    Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs }
        .leave_calendar(Account::WORK, true, false)
        .unwrap();
    use_calendar(&a, projects());
    sync_bound(&mut a, &w, projects());
    assert_eq!((readable_in(&w), blocked_in(&w, projects())), (vec![], 1));
    // Left at "Blocked": not asked again.
    assert_eq!(a.vault.to_confirm(ts(NOW)).unwrap().len(), 1);
    a.vault.keep_blocked("party", &[Account::WORK]).unwrap();
    assert!(a.vault.to_confirm(ts(NOW)).unwrap().is_empty());
}

/// A version before #156 does not know `X-KABOOME-RELEASED` and drops it with its next
/// change. The details must then vanish everywhere, never show up in more calendars.
#[test]
fn an_older_version_that_drops_the_release_leaves_only_blocked() {
    let w = World::new("released-older");
    let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
    let mut old = device_at(&w, "old", office());
    a.add(Item::Event(also_at_work()));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());
    old.sync_reaching(&w, NOW, &[Account::PRIVATE]);
    assert!(!stored(&old, "party").released.is_empty());

    let mut e = stored(&old, "party");
    (e.location, e.released) = ("Somewhere else".into(), vec![]);
    old.vault.save_user_item(&Item::Event(e), true).unwrap();
    old.sync_reaching(&w, NOW, &[Account::PRIVATE]);
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, projects());
    }
    assert_eq!(readable_in(&w), vec![]);
    assert_eq!((blocked_in(&w, office()), blocked_in(&w, projects())), (1, 1));
    let e = stored(&a, "party");
    assert_eq!((e.summary.as_str(), e.location.as_str()), (DETAILS[0], "Somewhere else"), "nothing else is lost");
    assert_eq!(e.also, also_at_work().also, "and it is asked again");
    assert_eq!(a.vault.unconfirmed(&e).unwrap(), vec![Account::WORK]);
}

/// Events released before #156 name no calendar: "Blocked" until confirmed again.
#[test]
fn an_event_released_by_an_older_version_is_asked_about_again() {
    let w = World::new("released-before");
    let mut a = device_at(&w, "a", office());
    a.vault.put_synced(&Item::Event(also_at_work()), "1.0.older").unwrap();
    sync_bound(&mut a, &w, office());
    assert_eq!((readable_in(&w), blocked_in(&w, office())), (vec![], 1));
    a.vault.confirm_details("party", &[Account::WORK]).unwrap();
    sync_bound(&mut a, &w, office());
    assert_eq!((readable_in(&w), blocked_in(&w, office())), (vec![Cal::Primary(office())], 0));
}

/// A phone that is not signed in to "work" cannot say which calendar that is.
#[test]
fn confirming_without_reaching_the_calendar_releases_nothing() {
    let w = World::new("released-phone");
    let (mut phone, mut desktop) = (w.device("phone"), device_at(&w, "desktop", office()));
    phone.vault.set_meta("google", b"").unwrap();
    phone.add(Item::Event(also_at_work()));
    assert!(stored(&phone, "party").released.is_empty());
    phone.sync_reaching(&w, NOW, &[Account::PRIVATE]);
    sync_bound(&mut desktop, &w, office());
    assert_eq!(readable_in(&w), vec![]);
    assert_eq!(phone.vault.unconfirmed(&stored(&phone, "party")).unwrap(), vec![], "nothing to ask on the phone");
    assert_eq!(desktop.vault.to_confirm(ts(NOW)).unwrap().len(), 1, "the computer asks");
}

#[test]
fn a_file_cannot_release_details() {
    let w = World::new("released-forged");
    let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
    a.add(Item::Event(also_at_work()));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());

    // The tag of B's calendar, written by hand: no change, nothing to review.
    let rel = "calendars/private/party.ics";
    let tag = kaboome_core::model::calendar_tag(&AwsLc, "mock/projects");
    let forge = |t: String| {
        let own = t.lines().find(|l| l.starts_with("X-KABOOME-RELEASED:")).unwrap().to_owned();
        t.replace(&own, &format!("X-KABOOME-RELEASED:work/{tag}"))
    };
    let text = fs::read_to_string(b.file(rel)).unwrap();
    fs::write(b.file(rel), forge(text.clone())).unwrap();
    assert!(b.vault.review().unwrap().is_empty());
    // Along with another change it is not taken over either, and the file is put right.
    fs::write(b.file(rel), forge(text).replace(DETAILS[1], "Cellar")).unwrap();
    b.vault.approve(&["party".into()], false).unwrap();
    assert!(!fs::read_to_string(b.file(rel)).unwrap().contains(&tag));
    assert!(b.vault.review().unwrap().is_empty());
    sync_bound(&mut b, &w, projects());
    assert!(!readable_in(&w).contains(&Cal::Primary(projects())));
    assert_eq!(stored(&b, "party").released, stored(&a, "party").released, "A's release stays");

    // A new file that brings its own.
    let new = Event { uid: "new".into(), released: vec![(Account::WORK, tag.clone())], ..also_at_work() };
    b.vault.propose(&Item::Event(new)).unwrap();
    assert!(b.vault.review().unwrap()[0].exposes_plaintext());
    assert!(b.vault.approve(&["new".into()], false).is_err());
}

#[test]
fn details_taken_back_have_to_be_confirmed_again() {
    let w = World::new("released-again");
    let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
    a.add(Item::Event(also_at_work()));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, office());

    let rel = "calendars/private/party.ics";
    let before = fs::read_to_string(a.file(rel)).unwrap();
    fs::write(a.file(rel), before.replace("work=DETAILS", "work=BUSY")).unwrap();
    a.vault.approve(&["party".into()], false).unwrap();
    assert!(stored(&a, "party").released.is_empty());
    // Meanwhile another device changes something else: the release does not come back.
    let mut e = stored(&b, "party");
    e.location = "Cellar".into();
    b.vault.save_user_item(&Item::Event(e), false).unwrap();
    for _ in 0..2 {
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
    }
    for d in [&a, &b] {
        assert!(stored(d, "party").released.is_empty());
    }
    assert_eq!(readable_in(&w), vec![]);

    // The old file put back (undo): asks like the first time.
    fs::write(a.file(rel), &before).unwrap();
    assert!(a.vault.review().unwrap()[0].exposes_plaintext());
    assert!(a.vault.approve(&["party".into()], false).is_err());
}

/// A change of the event waits in the review of B, so B puts off what A sends: that the
/// details are taken back, or the event is deleted. B must not show them again from its
/// older version, and the time stays busy.
#[test]
fn details_taken_back_stay_away_while_a_change_waits_for_the_review() {
    for (i, ev) in released_both_ways().into_iter().enumerate() {
        for (known, deleted) in [(true, false), (false, false), (true, true)] {
            let case = format!("way {i}, known at the start: {known}, deleted: {deleted}");
            let w = World::new(&format!("released-waits-{i}-{known}-{deleted}"));
            let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
            // Only what came from a mail is looked for during the sync.
            let uid = "invite-party";
            a.add(Item::Event(Event { uid: uid.into(), ..ev.clone() }));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "{case}");

            if deleted {
                a.vault.delete_user_item(uid).unwrap();
            } else {
                let mut e = Event { also: vec![], encrypt: true, ..stored(&a, uid) };
                e.normalize_released();
                a.vault.save_user_item(&Item::Event(e), false).unwrap();
            }
            sync_bound(&mut a, &w, office());
            let e = Event { location: "Cellar".into(), ..stored(&b, uid) };
            b.vault.propose_update(&Item::Event(e)).unwrap();
            for round in 0..2 {
                let mut api = Bound { google: w.google(), to: office() };
                let mut report = Report::default();
                if known {
                    report.protected.insert(uid.into());
                }
                let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
                s.pull(&mut report).unwrap();
                s.push(ts(NOW), &mut report).unwrap();
                assert!(report.deferred > 0, "{case}");
                assert_eq!(readable_in(&w), vec![], "{case}, round {round}, after B");
                sync_bound(&mut a, &w, office());
                assert_eq!(readable_in(&w), vec![], "{case}, round {round}, after A");
                assert_eq!(blocked_in(&w, office()), usize::from(!deleted), "{case}, round {round}: busy or gone");
            }
            // The user decides: the change is taken over, the details stay away.
            b.vault.approve(&[uid.into()], true).unwrap();
            for _ in 0..2 {
                sync_bound(&mut b, &w, office());
                assert!(deleted || readable_in(&w).is_empty(), "{case}, after the review");
                sync_bound(&mut a, &w, office());
            }
            assert_eq!(stored(&a, uid).location, "Cellar", "{case}: no edit is lost");
        }
    }
}

/// A does not reach the calendar, so only B can remove the copy it wrote: it does so with
/// its next sync, although its change still waits.
#[test]
fn a_copy_that_is_there_already_goes_while_a_change_waits_for_the_review() {
    let w = World::new("released-waits-copy");
    let (mut a, mut b) = (w.device("a"), device_at(&w, "b", office()));
    b.add(Item::Event(also_at_work()));
    sync_bound(&mut b, &w, office());
    a.sync_reaching(&w, NOW, PRIVATE_ONLY);
    let mut e = Event { also: vec![], ..stored(&a, "party") };
    e.normalize_released();
    a.vault.save_user_item(&Item::Event(e), false).unwrap();
    a.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "A cannot remove it");

    let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
    b.vault.propose_update(&Item::Event(e)).unwrap();
    let mut api = Bound { google: w.google(), to: office() };
    let mut report = Report::default();
    report.protected.insert("party".into());
    let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
    s.pull(&mut report).unwrap();
    s.push(ts(NOW), &mut report).unwrap();
    assert_eq!(readable_in(&w), vec![]);
    assert_eq!(blocked_in(&w, office()), 1);
    assert_eq!(b.vault.review().unwrap().len(), 1, "still waits");
}

/// Syncs `d` while a change of `uid` waits in its review.
fn sync_waiting(d: &mut Device, api: &mut dyn CalendarApi, uid: &str) -> Report {
    let mut report = Report::default();
    report.protected.insert(uid.into());
    let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.pull(&mut report).unwrap();
    s.push(ts(NOW), &mut report).unwrap();
    report
}

/// The event stays shown, only its note goes: the note does not come back either, and
/// the devices do not write the entry over and over. In an invitation the guests would
/// get a mail each time.
#[test]
fn a_note_taken_out_stays_out_while_a_change_waits_for_the_review() {
    let mut invited = Event { account: Account::WORK, invite: Invite::OpenDetails, ..party() };
    invited.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    let [home, further] = released_both_ways();
    for (i, ev) in [home, further, invited].into_iter().enumerate() {
        let w = World::new(&format!("note-waits-{i}"));
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
        a.add(Item::Event(ev));
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
        let note = || {
            let all = [Account::PRIVATE, Account::WORK, office()].map(Cal::Primary).into_iter().chain([Cal::Data]);
            all.map(|c| format!("{:?}", live(&w, c))).any(|t| t.contains(DETAILS[2]))
        };
        assert!(note(), "case {i}: shown at first");
        let e = Event { description: String::new(), ..stored(&a, "party") };
        a.vault.save_user_item(&Item::Event(e), true).unwrap();
        sync_bound(&mut a, &w, office());
        assert!(!note(), "case {i}");
        let sent = mails(&w);

        let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
        b.vault.propose_update(&Item::Event(e)).unwrap();
        for round in 0..3 {
            let r = sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
            assert!(!note(), "case {i}, round {round}, after B");
            let q = sync_bound(&mut a, &w, office());
            assert!(!note(), "case {i}, round {round}, after A");
            assert!(round == 0 || r.owned_written + q.owned_written == 0, "case {i}, round {round}: at rest");
        }
        assert_eq!(mails(&w), sent, "case {i}: no further mail");
        b.vault.approve(&["party".into()], true).unwrap();
        for _ in 0..2 {
            sync_bound(&mut b, &w, office());
            assert!(!note(), "case {i}, after the review");
            sync_bound(&mut a, &w, office());
        }
        let e = stored(&a, "party");
        assert_eq!((e.location.as_str(), e.description.as_str()), ("Cellar", ""), "case {i}: both edits");
    }
}

/// A readable event moves from one group to another, in either direction: it does not come
/// back in the old group's calendar, and is shown in the new one.
#[test]
fn an_event_moved_to_another_group_leaves_the_old_one_while_a_change_waits_for_the_review() {
    for (from, to) in [(Account::PRIVATE, Account::WORK), (Account::WORK, Account::PRIVATE)] {
        let w = World::new("group-moved-waits");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|name| {
            let d = w.device(name);
            for g in [from, to] {
                let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, g, &key).unwrap();
                d.vault.set_group_key(g, Some(sealed)).unwrap();
            }
            d
        });
        a.add(Item::Event(Event { account: from, encrypt: false, ..party() }));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let shown = || [from, to].map(|g| format!("{:?}", live(&w, Cal::Primary(g))).contains(DETAILS[0]));
        assert_eq!(shown(), [true, false], "from {from}");
        let [old, new] = [from, to].map(|g| a.file(&format!("calendars/{g}/party.ics")));
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(old, new).unwrap();
        a.vault.approve(&["party".into()], true).unwrap();
        a.sync(&w, NOW);
        assert_eq!(shown(), [false, true], "from {from}");
        let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
        b.vault.propose_update(&Item::Event(e)).unwrap();
        for round in 0..2 {
            let r = sync_waiting(&mut b, &mut w.google(), "party");
            assert!(r.deferred > 0);
            assert_eq!(shown(), [false, true], "from {from}, round {round}, after B");
            a.sync(&w, NOW);
            assert_eq!(shown(), [false, true], "from {from}, round {round}, after A");
        }
    }
}

/// The same for an event the user showed in a group's calendar and encrypted again.
#[test]
fn a_group_event_encrypted_again_stays_so_while_a_change_waits_for_the_review() {
    let shared_dir = World::new("group-waits-circle");
    let shared = shared_dir.root.join("shared.cbor");
    let w = World::new("group-waits");
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let local = shared_id();
    let [mut a, mut b] = ["a", "b"].map(|name| {
        let d = w.device(name);
        d.vault.update_account(local, Some("family"), None).unwrap();
        let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, local, &key).unwrap();
        d.vault.set_group_key(local, Some(sealed)).unwrap();
        d
    });
    // Whether the group's calendar has something of the event to read afterwards.
    let readable_after = |d: &mut Device, waits: bool| {
        let mut api = Person { own: w.google(), shared: MockGoogle::open(&shared).unwrap(), local };
        let mut report = Report::default();
        if waits {
            report.protected.insert("party".into());
        }
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        s.pull(&mut report).unwrap();
        s.push(ts(NOW), &mut report).unwrap();
        assert_eq!(report.deferred > 0, waits);
        let events = MockGoogle::open(&shared).unwrap().events(Cal::Primary(shared_id()));
        let text = format!("{:?}", events.iter().filter(|e| !e.cancelled).collect::<Vec<_>>());
        DETAILS.iter().any(|s| text.contains(s))
    };
    a.add(Item::Event(Event { account: local, encrypt: false, ..party() }));
    assert!(readable_after(&mut a, false) && readable_after(&mut b, false));
    let e = Event { encrypt: true, ..stored(&a, "party") };
    a.vault.save_user_item(&Item::Event(e), false).unwrap();
    assert!(!readable_after(&mut a, false));
    let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
    b.vault.propose_update(&Item::Event(e)).unwrap();
    for _ in 0..2 {
        assert!(!readable_after(&mut b, true), "after B");
        assert!(!readable_after(&mut a, false), "after A");
    }
}

/// The record that took the release back is damaged, and a device that has not heard
/// of it writes its own version over it: the details stay away all the same.
#[test]
fn a_damaged_record_does_not_bring_a_release_back() {
    for edited in [false, true] {
        let w = World::new(&format!("released-damaged-{edited}"));
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", office()));
        a.add(Item::Event(also_at_work()));
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
        assert_eq!(readable_in(&w), vec![Cal::Primary(office())]);

        let mut e = stored(&a, "party");
        e.also = vec![(Account::WORK, Visibility::Busy)];
        e.normalize_released();
        a.vault.save_user_item(&Item::Event(e), false).unwrap();
        sync_bound(&mut a, &w, office());
        assert_eq!(readable_in(&w), vec![]);
        damage(&w, &record_id(&b, "party"));
        if edited {
            let mut e = stored(&b, "party");
            e.location = "Cellar".into();
            b.vault.save_user_item(&Item::Event(e), false).unwrap();
        }
        // B, which still has the release, repairs the record; A hears of it after that.
        sync_bound(&mut b, &w, office());
        for _ in 0..2 {
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
        }
        for d in [&a, &b] {
            assert!(stored(d, "party").released.is_empty(), "edited: {edited}");
        }
        assert_eq!(readable_in(&w), vec![], "edited: {edited}");
        assert_eq!(stored(&a, "party").location == "Cellar", edited, "and no edit is lost");
    }
}

/// Two devices, both ways to show details, whoever syncs first: after no single sync is
/// anything to read again. Then the user confirms it once, and that stays.
#[test]
fn a_damaged_record_shows_no_details_even_for_a_while() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for (b_first, withdrawn) in [(true, true), (false, true), (true, false), (false, false)] {
            let case = format!("way {way}, B first: {b_first}, withdrawn: {withdrawn}");
            let w = World::new(&format!("released-window-{way}-{b_first}-{withdrawn}"));
            let [mut a, mut b, mut late] = ["a", "b", "late"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            for d in [&mut a, &mut b, &mut late] {
                sync_bound(d, &w, office());
            }
            if withdrawn {
                let mut e = Event { also: vec![], encrypt: true, ..stored(&a, "party") };
                e.normalize_released();
                a.vault.save_user_item(&Item::Event(e), false).unwrap();
                sync_bound(&mut a, &w, office());
            }
            damage(&w, &record_id(&a, "party"));
            for round in 0..3 {
                for d in if b_first { [&mut b, &mut a] } else { [&mut a, &mut b] } {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                }
            }
            if withdrawn {
                sync_bound(&mut late, &w, office());
                assert_eq!(readable_in(&w), vec![], "{case}, the late one");
                assert_eq!(late.vault.to_confirm(ts(NOW)).unwrap(), vec![], "{case}: it was taken back");
                continue;
            }
            // Nobody took it back: "Blocked", and every device asks. One answer is enough,
            // also for a device that hears of the damage only now.
            assert_eq!(blocked_in(&w, office()), 1, "{case}");
            for d in [&a, &b] {
                assert_eq!(d.vault.to_confirm(ts(NOW)).unwrap().len(), 1, "{case}");
            }
            let before = stored(&b, "party");
            let mut e = before.clone();
            b.vault.release(&mut e, Some(&before), true).unwrap();
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            for _ in 0..2 {
                for d in [&mut b, &mut late, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "{case}: confirmed");
                    assert_eq!(d.vault.to_confirm(ts(NOW)).unwrap(), vec![], "{case}: asked once");
                }
            }
            for d in [&mut a, &mut b, &mut late] {
                let r = sync_bound(d, &w, office());
                assert!(r.pushed == 0 && r.skipped.is_empty(), "{case}: at rest: {r:?}");
            }
        }
    }
}

/// The record is damaged while a change of the event waits in B's review. B decides
/// nothing about it until then, but shows no details either; the time stays busy. After
/// the review the record is whole again, and nothing is to read.
#[test]
fn a_damaged_record_shows_no_details_while_a_change_waits_for_the_review() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for (withdrawn, approved) in [(true, true), (true, false), (false, true), (false, false)] {
            let case = format!("way {way}, withdrawn: {withdrawn}, approved: {approved}");
            let w = World::new("damaged-waits");
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            if withdrawn {
                let mut e = Event { also: vec![], encrypt: true, ..stored(&a, "party") };
                e.normalize_released();
                a.vault.save_user_item(&Item::Event(e), false).unwrap();
                sync_bound(&mut a, &w, office());
            }
            damage(&w, &record_id(&a, "party"));
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.propose_update(&Item::Event(e)).unwrap();
            for round in 0..3 {
                let r = sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
                assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                assert_eq!(blocked_in(&w, office()), 1, "{case}, round {round}: still busy");
                assert!(r.deferred > 0, "{case}, round {round}: listed again");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for round in 0..3 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round} after the review");
                }
            }
            for d in [&mut a, &mut b] {
                let r = sync_bound(d, &w, office());
                assert!(r.pushed == 0 && r.skipped.is_empty(), "{case}: at rest: {r:?}");
                assert_eq!(stored(d, "party").location == "Cellar", approved, "{case}");
            }
        }
    }
}

/// B finds the damage, and the event is deleted there before B's version went over it. It
/// comes back (see `bring_back`), but without the details.
#[test]
fn an_event_that_comes_back_over_a_damaged_record_shows_no_details() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        let w = World::new(&format!("damaged-back-{way}"));
        let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
        a.add(Item::Event(ev));
        sync_bound(&mut a, &w, office());
        sync_bound(&mut b, &w, office());
        let mut e = Event { also: vec![], encrypt: true, ..stored(&a, "party") };
        e.normalize_released();
        a.vault.save_user_item(&Item::Event(e), false).unwrap();
        sync_bound(&mut a, &w, office());
        damage(&w, &record_id(&a, "party"));
        let mut api = Bound { google: w.google(), to: office() };
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        s.pull(&mut Report::default()).unwrap();
        drop(api);
        b.vault.delete_user_item("party").unwrap();
        for round in 0..3 {
            for d in [&mut b, &mut a] {
                sync_bound(d, &w, office());
                assert_eq!(readable_in(&w), vec![], "way {way}, round {round}");
            }
        }
        for d in [&a, &b] {
            assert!(stored(d, "party").released.is_empty(), "way {way}: it is back, without details");
        }
    }
}

/// The same with three devices: Z released the details and took that back, but only the
/// release reached Y. X knows neither, and writes over the damaged record.
#[test]
fn a_release_taken_back_stays_so_among_three_devices_and_a_damaged_record() {
    for z_first in [false, true] {
        for x_edits in [false, true] {
            let case = format!("z first: {z_first}, x edits: {x_edits}");
            let w = World::new(&format!("released-three-{z_first}-{x_edits}"));
            let [mut x, mut y, mut z] = ["x", "y", "z"].map(|n| device_at(&w, n, office()));
            let busy =
                |e: &Event| Event { also: vec![(Account::WORK, Visibility::Busy)], released: vec![], ..e.clone() };
            x.add(Item::Event(busy(&party())));
            for d in [&mut x, &mut y, &mut z] {
                sync_bound(d, &w, office());
            }
            let before = stored(&z, "party");
            let mut e = Event { also: also_at_work().also, ..before.clone() };
            z.vault.release(&mut e, Some(&before), true).unwrap();
            z.vault.save_user_item(&Item::Event(e), true).unwrap();
            sync_bound(&mut z, &w, office());
            sync_bound(&mut y, &w, office());
            assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "{case}");
            let e = busy(&stored(&z, "party"));
            z.vault.save_user_item(&Item::Event(e), false).unwrap();
            sync_bound(&mut z, &w, office());
            assert_eq!(readable_in(&w), vec![], "{case}");
            damage(&w, &record_id(&z, "party"));

            if x_edits {
                let e = Event { location: "Cellar".into(), ..stored(&x, "party") };
                x.vault.save_user_item(&Item::Event(e), false).unwrap();
            }
            sync_bound(&mut x, &w, office());
            assert_eq!(readable_in(&w), vec![], "{case}, after x");
            if z_first {
                sync_bound(&mut z, &w, office());
            }
            for round in 0..3 {
                for d in [&mut y, &mut z, &mut x] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                }
            }
            assert_eq!(readable_in(&w), vec![], "{case}");
            for d in [&x, &y, &z] {
                let e = stored(d, "party");
                assert!(e.released.is_empty() && e.location == if x_edits { "Cellar" } else { DETAILS[1] }, "{case}");
            }
        }
    }
}

/// The same for an event the user showed in a group's calendar and encrypted again. There
/// is no list of events to confirm for groups, so the sync says it.
#[test]
fn a_damaged_group_record_shows_no_details_even_for_a_while() {
    for withdrawn in [true, false] {
        let shared_dir = World::new("group-window-circle");
        let shared = shared_dir.root.join("shared.cbor");
        let w = World::new("group-window");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let local = shared_id();
        let [mut a, mut b] = ["a", "b"].map(|name| {
            let d = w.device(name);
            d.vault.update_account(local, Some("family"), None).unwrap();
            let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, local, &key).unwrap();
            d.vault.set_group_key(local, Some(sealed)).unwrap();
            d
        });
        // Whether the group's calendar has something of the event to read afterwards.
        let sync = |d: &mut Device| {
            let mut api = Person { own: w.google(), shared: MockGoogle::open(&shared).unwrap(), local };
            let report = sync_with(d, &mut api);
            let events = MockGoogle::open(&shared).unwrap().events(Cal::Primary(shared_id()));
            let text = format!("{:?}", events.iter().filter(|e| !e.cancelled).collect::<Vec<_>>());
            (DETAILS.iter().any(|s| text.contains(s)), report)
        };
        a.add(Item::Event(Event { account: local, encrypt: false, ..party() }));
        assert!(sync(&mut a).0 && sync(&mut b).0);
        if withdrawn {
            let e = Event { encrypt: true, ..stored(&a, "party") };
            a.vault.save_user_item(&Item::Event(e), false).unwrap();
            assert!(!sync(&mut a).0);
        }
        let mut g = MockGoogle::open(&shared).unwrap();
        let group = Cal::Primary(shared_id());
        let mut rec = g.events(group).into_iter().find(|e| e.marker() == Some("record")).expect("the record");
        let etag = rec.etag.clone();
        rec.description.truncate(rec.description.len() - 8);
        g.update(group, &rec, &etag).unwrap();
        drop(g);

        let (readable, report) = sync(&mut b);
        assert!(!readable, "withdrawn: {withdrawn}");
        assert!(report.skipped.iter().any(|s| s.contains(DETAILS[0])), "said: {report:?}");
        for _ in 0..2 {
            assert!(!sync(&mut a).0 && !sync(&mut b).0, "withdrawn: {withdrawn}");
        }
        // Shown again by the user, it stays so.
        let e = Event { encrypt: false, ..stored(&b, "party") };
        b.vault.save_user_item(&Item::Event(e), true).unwrap();
        for _ in 0..2 {
            assert!(sync(&mut b).0 && sync(&mut a).0, "withdrawn: {withdrawn}");
        }
    }
}

#[test]
fn a_group_never_learns_what_an_event_was_released_for() {
    let mut m = Member::new("released-group", "family");
    m.set_key(&MasterKeys::generate(&AwsLc).unwrap());
    let at = m.local;
    let released = vec![(Account::WORK, kaboome_core::model::calendar_tag(&AwsLc, "mock/work"))];
    let mut e = Event { released, ..also_at_work() };
    let d = &mut m.device;
    d.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
    assert!(!stored(d, "party").released.is_empty());
    d.vault.delete_user_item("party").unwrap();
    e.account = at;
    d.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
    assert!(stored(d, "party").released.is_empty(), "stripped on the way in");
    let sent = Item::Event(e).with_account(Account::new("group").unwrap());
    assert!(!sent.to_ics(d.vault.tz()).contains("RELEASED"), "and from the record");
}

/// A question that names one calendar releases no other: the home calendar is not
/// asked about while an invitation shows the event there anyway.
#[test]
fn a_confirmation_releases_only_the_calendars_it_named() {
    let w = World::new("released-named");
    let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
    let mut e = Event { account: Account::WORK, encrypt: false, invite: Invite::Open, ..party() };
    e.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    a.add(Item::Event(e));
    sync_bound(&mut a, &w, office());
    sync_bound(&mut b, &w, projects());
    let before = stored(&b, "party");
    assert_eq!(b.vault.unconfirmed(&before).unwrap(), vec![], "nothing to ask about at home");

    // On B the user adds "private" with details; the question names just that.
    let mut e = Event { also: vec![(Account::PRIVATE, Visibility::Details)], ..before.clone() };
    b.vault.release(&mut e, Some(&before), true).unwrap();
    b.vault.save_user_item(&Item::Event(e), true).unwrap();
    // The invitation is taken back.
    let before = stored(&b, "party");
    let mut e = Event { invite: Invite::Private, attendees: vec![], ..before.clone() };
    b.vault.release(&mut e, Some(&before), false).unwrap();
    b.vault.save_user_item(&Item::Event(e), false).unwrap();
    for _ in 0..2 {
        sync_bound(&mut b, &w, projects());
        sync_bound(&mut a, &w, office());
    }
    assert_eq!(readable_in(&w), vec![Cal::Primary(Account::PRIVATE), Cal::Primary(office())]);
    assert_eq!(b.vault.unconfirmed(&stored(&b, "party")).unwrap(), vec![Account::WORK], "now it is asked about");
}

/// Someone whose calendar is connected here is invited, and the provider delivers it: both
/// calendars show the event, so neither gets a "Blocked" on top (#161). The others do.
#[test]
fn an_invitation_both_calendars_show_is_blocked_in_neither() {
    for (invite, title) in [(Invite::Open, "Surprise dinner"), (Invite::Neutral, "Kaboome")] {
        let w = World::new("delivered-once");
        let mut a = w.device("a");
        let kim = a.vault.add_account("Kim", kaboome_core::accounts::Provider::Google).unwrap();
        let all = [Account::PRIVATE, Account::WORK, kim];
        let Item::Event(mut dinner) = event("dinner") else { unreachable!() };
        (dinner.summary, dinner.invite) = ("Surprise dinner".into(), invite);
        dinner.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
        let (start, end) = (dinner.start, dinner.end);
        a.add(Item::Event(dinner));
        a.sync_reaching(&w, NOW, &all);
        let blocked = |c: Account| -> Vec<(Timestamp, Timestamp)> {
            let there = live(&w, Cal::Primary(c)).into_iter().filter(|e| e.marker() == Some("blocker"));
            there.map(|e| (e.start, e.end)).collect()
        };
        assert_eq!(blocked(kim), vec![(start, end)], "not delivered yet");

        w.invite_as_guest(kim, "delivered", title, "2026-11-02T15:00:00", "2026-11-02T16:00:00");
        // Another event at the same time is a conflict, and stays visible as one.
        w.invite_as_guest(kim, "other", "Team call", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
        w.own_native(Account::WORK, "roadtrip", "Trip", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
        for _ in 0..2 {
            a.sync_reaching(&w, NOW, &all);
        }
        let call = (ts("2026-11-03T08:00:00"), ts("2026-11-03T09:00:00"));
        assert_eq!(blocked(Account::PRIVATE), vec![call], "{invite:?}");
        assert_eq!(blocked(kim), vec![call], "{invite:?}");
        assert!(blocked(Account::WORK).contains(&(start, end)) && blocked(Account::WORK).contains(&call));

        // A phone that does not reach Kim's calendar comes to the same result.
        let mut phone = w.device("phone");
        phone.sync_reaching(&w, NOW, &all[..2]);
        assert_eq!(blocked(Account::PRIVATE), vec![call], "{invite:?}");
    }
}

/// Someone else's Kaboome wrote an event into this person's calendar (#155).
#[test]
fn an_event_another_person_wrote_into_the_calendar_is_shown_and_planned_around() {
    let w = World::new("foreign-copy");
    let mut a = w.device("a");
    let mut ev = RemoteEvent::new("0123456789abcdef".into(), ts("2026-11-02T15:00:00"), ts("2026-11-02T16:00:00"));
    (ev.summary, ev.location, ev.busy) = ("Dinner at Kim's".into(), "Harbour".into(), true);
    ev.private.insert("kb".into(), "plain".into());
    ev.private.insert("kbo".into(), "someoneelse00000".into());
    let written = w.google().insert(Cal::Primary(Account::WORK), &ev).unwrap();
    a.sync(&w, NOW);

    let shown = |d: &Device| -> Vec<Event> {
        let items = d.vault.snapshot().unwrap().into_values();
        items.filter_map(|i| if let Item::Event(e) = i { Some(e) } else { None }).collect()
    };
    let at_a = shown(&a);
    assert_eq!(at_a.len(), 1, "{at_a:?}");
    assert_eq!((at_a[0].summary.as_str(), at_a[0].location.as_str()), ("Dinner at Kim's", "Harbour"));
    assert_eq!((at_a[0].account, at_a[0].origin, at_a[0].transp), (Account::WORK, Origin::Google, Transp::Busy));
    assert!(!at_a[0].editable && !at_a[0].invited, "only the one who wrote it changes it");
    // Nothing is written because of it: an older version would delete that again.
    assert_eq!(live(&w, Cal::Primary(Account::WORK)), vec![written.clone()], "left alone");
    assert_eq!(live(&w, Cal::Primary(Account::PRIVATE)), vec![]);
    assert!(live(&w, Cal::Data).iter().all(|e| e.marker() != Some("mirror")));

    // Moved and taken out by its author: both follow.
    let moved = RemoteEvent { summary: "Lunch at Kim's".into(), ..written.clone() };
    let moved = w.google().update(Cal::Primary(Account::WORK), &moved, &written.etag).unwrap();
    a.sync(&w, NOW);
    assert_eq!(shown(&a)[0].summary, "Lunch at Kim's");
    w.google().delete(Cal::Primary(Account::WORK), &moved.id, &moved.etag).unwrap();
    a.sync(&w, NOW);
    assert!(shown(&a).is_empty());
}

/// What 0.2.0 made of such entries: nothing.
struct Dropping(MockGoogle);

impl CalendarApi for Dropping {
    fn connected(&self, a: Account) -> bool {
        self.0.connected(a)
    }
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        let mut page = self.0.list(cal, token)?;
        page.events.retain(|e| e.private.get("kbo").is_none_or(|t| t != "someoneelse00000"));
        Ok(page)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
}

/// A device that shows an entry of another person's Kaboome and one with 0.2.0, which
/// drops it, do not undo each other's work: both are at rest after the first round.
#[test]
fn an_entry_of_another_person_does_not_set_devices_against_each_other() {
    let w = World::new("foreign-copy-old");
    let (mut new, mut old) = (w.device("new"), w.device("old"));
    let mut ev = RemoteEvent::new("0123456789abcdef".into(), ts("2026-11-02T15:00:00"), ts("2026-11-02T16:00:00"));
    (ev.summary, ev.busy) = ("Dinner at Kim's".into(), true);
    ev.private.insert("kb".into(), "plain".into());
    ev.private.insert("kbo".into(), "someoneelse00000".into());
    let ev = w.google().insert(Cal::Primary(Account::WORK), &ev).unwrap();
    w.invite(Account::WORK, "standup", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
    let at_rest = |new: &mut Device, old: &mut Device| {
        for round in 0..4 {
            let reports = [sync_with(new, &mut w.google()), sync_with(old, &mut Dropping(w.google()))];
            let changes: Vec<_> = reports.iter().map(|r| (r.owned_written, r.owned_deleted)).collect();
            assert!(round == 0 || changes == [(0, 0), (0, 0)], "round {round}: {changes:?}");
        }
    };
    let titled = |d: &Device, title: &str| d.vault.snapshot().unwrap().into_values().find(|i| i.summary() == title);
    at_rest(&mut new, &mut old);
    assert!(titled(&new, "Dinner at Kim's").is_some() && titled(&old, "Dinner at Kim's").is_none());

    // The user gives it a title of their own, then its author deletes it: it goes here as well.
    new.edit("calendars/work/work-0123456789abcdef.ics", |t| t.replace("Dinner at Kim's", "My dinner"));
    w.google().delete(Cal::Primary(Account::WORK), &ev.id, &ev.etag).unwrap();
    at_rest(&mut new, &mut old);
    assert!(titled(&new, "My dinner").is_none() && titled(&new, "Dinner at Kim's").is_none());
}

/// Two people, each with their own Kaboome and keys: what one writes into the other's
/// calendar with details arrives there, and goes again when it is taken out.
#[test]
fn an_event_written_into_a_calendar_of_another_kaboome_user_arrives() {
    let shared_dir = World::new("guest-kaboome");
    let shared = shared_dir.root.join("shared.cbor");
    let (mut host, mut guest) = (Member::new("gk-host", "kim"), Member::new("gk-guest", "mine"));
    let Item::Event(mut e) = event("dinner") else { unreachable!() };
    e.summary = "Anniversary dinner".into();
    e.also = vec![(host.local, kaboome_core::model::Visibility::Details)];
    host.device.add(Item::Event(e));
    let sees = |m: &Member| m.items().iter().filter(|i| i.summary() == "Anniversary dinner").count();
    for _ in 0..2 {
        host.sync(&shared, NOW);
        guest.sync(&shared, NOW);
    }
    assert_eq!((sees(&host), sees(&guest)), (1, 1), "once for each of them");

    let Some(Item::Event(mut e)) = host.device.vault.snapshot().unwrap().remove("dinner") else { panic!() };
    e.also = vec![];
    host.device.vault.save_user_item(&Item::Event(e), false).unwrap();
    host.sync(&shared, NOW);
    guest.sync(&shared, NOW);
    assert_eq!((sees(&host), sees(&guest)), (1, 0), "taken out again");
}

/// A moves an event to another calendar and encrypts it, B changes its place before it
/// hears of that. Whichever calendar B lists first, both edits stay, and nothing of the
/// event is readable after any single sync.
#[test]
fn a_move_and_an_edit_on_another_device_both_stay() {
    let (private, work) = (Account::PRIVATE, Account::WORK);
    for (from, to, groups) in [
        (private, work, vec![work]),
        (work, private, vec![work]),
        (private, work, vec![private, work]),
        (work, private, vec![private, work]),
        (private, work, vec![]),
    ] {
        // `Some(true)`: the move is there first, `None`: it arrives between B's pull and push.
        for moved_first in [Some(true), Some(false), None] {
            let case = format!("{from} to {to}, groups {groups:?}, moved first: {moved_first:?}");
            let w = World::new("moved-and-edited");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let [mut a, mut b] = ["a", "b"].map(|name| {
                let d = w.device(name);
                for g in &groups {
                    let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, *g, &key).unwrap();
                    d.vault.set_group_key(*g, Some(sealed)).unwrap();
                }
                d
            });
            a.add(Item::Event(Event { account: from, encrypt: false, ..party() }));
            a.sync(&w, NOW);
            b.sync(&w, NOW);
            let shift = |a: &mut Device| {
                let [old, new] = [from, to].map(|g| a.file(&format!("calendars/{g}/party.ics")));
                fs::create_dir_all(new.parent().unwrap()).unwrap();
                let text =
                    fs::read_to_string(&old).unwrap().replace("X-KABOOME-ENCRYPT:FALSE", "X-KABOOME-ENCRYPT:TRUE");
                fs::remove_file(old).unwrap();
                fs::write(new, text).unwrap();
                a.vault.approve(&["party".into()], true).unwrap();
            };
            if moved_first == Some(true) {
                shift(&mut a);
                a.sync(&w, NOW);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            match moved_first {
                Some(true) => {}
                Some(false) => {
                    shift(&mut a);
                    b.sync(&w, NOW);
                    a.sync(&w, NOW);
                }
                None => {
                    let mut api = w.google();
                    let mut report = Report::default();
                    let mut s =
                        Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
                    s.pull(&mut report).unwrap();
                    shift(&mut a);
                    a.sync(&w, NOW);
                    let mut api = w.google();
                    let mut s =
                        Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
                    s.push(ts(NOW), &mut report).unwrap();
                }
            }
            let readable = || {
                let text = [private, work].map(|c| format!("{:?}", live(&w, Cal::Primary(c)))).concat();
                DETAILS.iter().any(|s| text.contains(s)) || text.contains("Cellar")
            };
            for round in 0..3 {
                b.sync(&w, NOW);
                assert!(!readable(), "{case}, round {round}, after B");
                a.sync(&w, NOW);
                assert!(!readable(), "{case}, round {round}, after A");
            }
            for d in [&a, &b] {
                let e = stored(d, "party");
                assert_eq!((e.account, e.encrypt, e.location.as_str()), (to, true, "Cellar"), "{case}");
            }
        }
    }
}

/// Counts the listings, answers them all with "token expired" first if `expired`, and
/// refuses the calendar `refuses`.
struct Listing {
    google: MockGoogle,
    refuses: Option<Cal>,
    expired: bool,
    lists: usize,
}

impl CalendarApi for Listing {
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<kaboome_core::google::Page> {
        self.lists += 1;
        if self.refuses == Some(cal) {
            return Err(kaboome_core::google::ApiError::Refused("403 no access".into()));
        }
        if self.expired && token.is_some() {
            return Err(kaboome_core::google::ApiError::Gone);
        }
        self.google.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.google.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.google.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.google.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.google.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.google.cancel(cal, id, etag)
    }
}

/// Between B's pull and push, A moves an event into a group and adds another there. B
/// looks for the moved one: with an expired token as well, and the added one arrives.
/// If the group's calendar refuses just then, the sync goes on.
#[test]
fn looking_for_a_moved_event_loses_nothing() {
    for (expired, refused) in [(false, false), (true, false), (false, true)] {
        let case = format!("expired: {expired}, refused: {refused}");
        let w = World::new("moved-look");
        let work = Account::WORK;
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|name| {
            let d = w.device(name);
            let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, work, &key).unwrap();
            d.vault.set_group_key(work, Some(sealed)).unwrap();
            d
        });
        a.add(Item::Event(party()));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
        b.vault.save_user_item(&Item::Event(e), true).unwrap();
        let mut report = Report::default();
        let refuses = refused.then_some(Cal::Primary(work));
        let mut api = Listing { google: w.google(), refuses: None, expired, lists: 0 };
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        s.pull(&mut report).unwrap();
        fs::create_dir_all(a.file("calendars/work")).unwrap();
        fs::rename(a.file("calendars/private/party.ics"), a.file("calendars/work/party.ics")).unwrap();
        a.vault.approve(&["party".into()], true).unwrap();
        a.add(Item::Event(Event { uid: "after".into(), account: work, ..party() }));
        a.sync(&w, NOW);
        let mut api = Listing { google: w.google(), refuses, expired, lists: 0 };
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        s.push(ts(NOW), &mut report).unwrap();
        assert_eq!(report.refused.contains(&work), refused, "{case}");
        for _ in 0..3 {
            b.sync(&w, NOW);
            a.sync(&w, NOW);
        }
        for d in [&a, &b] {
            let e = stored(d, "party");
            assert_eq!(e.account, work, "{case}: moved");
            // Not reached, the move looked like a deletion: the edit is still lost (#242).
            assert!(refused || e.location == "Cellar", "{case}: the edit stays");
            assert_eq!(stored(d, "after").account, work, "{case}: nothing is skipped");
        }
    }
}

/// Events deleted on A and edited on B come back, without a listing for each.
#[test]
fn many_edited_events_deleted_elsewhere_need_no_further_listings() {
    let w = World::new("many-deleted");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let uids: Vec<String> = (0..6).map(|i| format!("party-{i}")).collect();
    for uid in &uids {
        a.add(Item::Event(Event { uid: uid.clone(), ..party() }));
    }
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    for uid in &uids {
        a.vault.delete_user_item(uid).unwrap();
        let e = Event { location: "Cellar".into(), ..stored(&b, uid) };
        b.vault.save_user_item(&Item::Event(e), true).unwrap();
    }
    a.sync(&w, NOW);
    let mut lists = [0; 2];
    for n in &mut lists {
        let mut api = Listing { google: w.google(), refuses: None, expired: false, lists: 0 };
        sync_with(&mut b, &mut api);
        *n = api.lists;
    }
    assert_eq!(lists[0], lists[1], "as many as with nothing to do");
    a.sync(&w, NOW);
    for uid in &uids {
        assert_eq!(stored(&a, uid).location, "Cellar");
    }
}

/// B's part of a sync, so that something can happen between the two.
fn half_sync(d: &mut Device, api: &mut dyn CalendarApi, report: &mut Report, push: bool) {
    let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    if push { s.push(ts(NOW), report).unwrap() } else { s.pull(report).unwrap() }
}

/// A deletes an event that others can read, B has edited it: it comes back, but nobody
/// can read it until the user says so again. Also if A deletes it between B's pull and
/// push. The guests of an invitation hear nothing more.
#[test]
fn an_event_deleted_elsewhere_comes_back_without_its_details() {
    let mut invited = Event { account: Account::WORK, invite: Invite::OpenDetails, ..party() };
    invited.attendees = vec![Attendee { address: "mailto:kim@x.org".into(), ..Default::default() }];
    let [home, further] = released_both_ways();
    for (i, ev) in [home, further, invited].into_iter().enumerate() {
        for between in [false, true] {
            let case = format!("case {i}, between pull and push: {between}");
            let w = World::new(&format!("back-hidden-{i}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            let mut report = Report::default();
            if between {
                half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, false);
            }
            a.vault.delete_user_item("party").unwrap();
            sync_bound(&mut a, &w, office());
            let sent = mails(&w);
            if between {
                half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, true);
            }
            for round in 0..3 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                }
            }
            assert_eq!(mails(&w), sent, "{case}");
            assert_eq!(blocked_in(&w, office()), 1, "{case}: busy");
            for d in [&mut a, &mut b] {
                assert_eq!(stored(d, "party").location, "Cellar", "{case}");
                let r = sync_bound(d, &w, office());
                assert!(r.pushed == 0 && r.skipped.is_empty(), "{case}: at rest: {r:?}");
                let asked = d.vault.to_confirm(ts(NOW)).unwrap().len();
                assert_eq!(asked, usize::from(i < 2), "{case}: asked again, but not to invite anyone");
            }
            if i < 2 {
                a.vault.confirm_details("party", &[Account::WORK]).unwrap();
                for _ in 0..2 {
                    for d in [&mut a, &mut b] {
                        sync_bound(d, &w, office());
                        assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "{case}: confirmed");
                        assert!(d.vault.to_confirm(ts(NOW)).unwrap().is_empty(), "{case}: asked once");
                    }
                }
            }
        }
    }
}

/// The same while the change waits in B's review: B knows before the decision that
/// approving brings the event back.
#[test]
fn approving_a_change_to_an_event_deleted_elsewhere_brings_it_back_without_details() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for approved in [true, false] {
            let case = format!("way {way}, approved: {approved}");
            let w = World::new(&format!("back-approved-{way}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.propose_update(&Item::Event(e)).unwrap();
            let wait = |b: &mut Device| sync_waiting(b, &mut Bound { google: w.google(), to: office() }, "party");
            wait(&mut b);
            assert!(!b.vault.comes_back("party").unwrap(), "{case}: still there");
            a.vault.delete_user_item("party").unwrap();
            sync_bound(&mut a, &w, office());
            for _ in 0..2 {
                wait(&mut b);
                assert!(b.vault.comes_back("party").unwrap(), "{case}: deleted meanwhile");
                assert_eq!(readable_in(&w), vec![], "{case}, waiting");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for round in 0..3 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                    assert!(!d.vault.comes_back("party").unwrap(), "{case}: decided");
                }
            }
            for d in [&a, &b] {
                assert_eq!(d.vault.snapshot().unwrap().contains_key("party"), approved, "{case}");
            }
        }
    }
}

/// In a group it comes back encrypted, and the sync says so. An event that was moved to
/// another group, not deleted, stays readable there, whichever calendar is listed first.
#[test]
fn a_group_event_comes_back_encrypted_but_a_moved_one_stays_shown() {
    let (private, work) = (Account::PRIVATE, Account::WORK);
    for (from, to) in [(private, work), (work, private)] {
        for (moved, between) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("from {from}, moved: {moved}, between pull and push: {between}");
            let w = World::new("group-back");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let [mut a, mut b] = ["a", "b"].map(|name| {
                let d = w.device(name);
                for g in [from, to] {
                    let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, g, &key).unwrap();
                    d.vault.set_group_key(g, Some(sealed)).unwrap();
                }
                d
            });
            a.add(Item::Event(Event { account: from, encrypt: false, ..party() }));
            a.sync(&w, NOW);
            b.sync(&w, NOW);
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            let mut report = Report::default();
            if between {
                half_sync(&mut b, &mut w.google(), &mut report, false);
            }
            let [old, new] = [from, to].map(|g| a.file(&format!("calendars/{g}/party.ics")));
            if moved {
                fs::create_dir_all(new.parent().unwrap()).unwrap();
                fs::rename(old, new).unwrap();
                a.vault.approve(&["party".into()], true).unwrap();
            } else {
                a.vault.delete_user_item("party").unwrap();
            }
            a.sync(&w, NOW);
            if !between {
                half_sync(&mut b, &mut w.google(), &mut report, false);
            }
            half_sync(&mut b, &mut w.google(), &mut report, true);
            assert_eq!(report.skipped.iter().any(|s| s.contains(DETAILS[0])), !moved, "{case}: said: {report:?}");
            let shown = || [from, to].map(|g| format!("{:?}", live(&w, Cal::Primary(g))).contains(DETAILS[0]));
            for round in 0..3 {
                assert_eq!(shown(), [false, moved], "{case}, round {round}");
                a.sync(&w, NOW);
                assert_eq!(shown(), [false, moved], "{case}, round {round}, after A");
                b.sync(&w, NOW);
            }
            for d in [&a, &b] {
                let e = stored(d, "party");
                let account = if moved { to } else { from };
                assert_eq!((e.account, e.encrypt, e.location.as_str()), (account, !moved, "Cellar"), "{case}");
            }
        }
    }
}

/// B has an edit it has not sent and a change that waits in the review. A hides the event
/// between B's pull and push: B's version must not go into the calendars before its record
/// does. Afterwards both edits are there.
#[test]
fn an_unsent_edit_shows_nothing_while_a_change_waits_for_the_review() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for approved in [true, false] {
            let case = format!("way {way}, approved: {approved}");
            let w = World::new(&format!("unsent-waits-{way}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            b.vault.propose_update(&Item::Event(Event { description: "Bring cake".into(), ..e })).unwrap();
            let mut report = Report::default();
            report.protected.insert("party".into());
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, false);
            let mut e = Event { also: vec![], encrypt: true, ..stored(&a, "party") };
            e.normalize_released();
            a.vault.save_user_item(&Item::Event(e), false).unwrap();
            sync_bound(&mut a, &w, office());
            assert_eq!(readable_in(&w), vec![], "{case}");
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, true);
            assert_eq!(readable_in(&w), vec![], "{case}, after B's push");
            for _ in 0..2 {
                sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
                assert_eq!(readable_in(&w), vec![], "{case}, waiting");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for _ in 0..2 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, after the review");
                }
            }
            for d in [&a, &b] {
                let e = stored(d, "party");
                assert_eq!((e.location.as_str(), e.encrypt), ("Cellar", true), "{case}");
                assert_eq!(e.description == "Bring cake", approved, "{case}");
            }
        }
    }
}

/// The other way round: B itself hides the event, or takes its note out, and has not sent
/// that when a further change comes into the review. It takes effect at once all the same,
/// and what waits shows nowhere.
#[test]
fn details_hidden_here_go_at_once_while_a_change_waits_for_the_review() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for hidden in [true, false] {
            let case = format!("way {way}, hidden: {hidden}");
            let w = World::new(&format!("hidden-here-{way}"));
            let mut b = device_at(&w, "b", office());
            b.add(Item::Event(ev.clone()));
            sync_bound(&mut b, &w, office());
            assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "{case}");
            let mut e = stored(&b, "party");
            if hidden {
                (e.also, e.encrypt) = (vec![], true);
                e.normalize_released();
            } else {
                e.description = String::new();
            }
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            b.vault.propose_update(&Item::Event(Event { location: "Cellar".into(), ..e })).unwrap();
            for round in 0..3 {
                sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
                // The edit is sent: what the user still shows stays, without the note.
                let shown = if hidden { vec![] } else { vec![Cal::Primary(office())] };
                assert_eq!(readable_in(&w), shown, "{case}, round {round}");
                assert_eq!(blocked_in(&w, office()), usize::from(hidden), "{case}, round {round}: busy");
                let all = [Account::PRIVATE, Account::WORK, office()].map(Cal::Primary).into_iter().chain([Cal::Data]);
                let text = all.map(|c| format!("{:?}", live(&w, c))).collect::<String>();
                assert!(!text.contains(DETAILS[2]), "{case}, round {round}: the note is gone");
                assert!(!text.contains("Cellar"), "{case}, round {round}: what waits is not sent");
            }
            b.vault.approve(&["party".into()], true).unwrap();
            sync_bound(&mut b, &w, office());
            let text = format!("{:?}", live(&w, Cal::Primary(office())));
            assert_eq!(text.contains("Cellar"), !hidden, "{case}: shown again if it still may be");
            assert!(!text.contains(DETAILS[2]), "{case}: the note is gone");
        }
    }
}

/// An event of the provider's own is deleted there while B has an edit of it, or a change
/// that is approved later: it goes on B as well, which says so once. No sync could bring
/// it back, nor clear it away.
#[test]
fn an_edited_event_of_the_provider_goes_when_it_was_deleted_there() {
    for (waits, between) in [(false, false), (false, true), (true, false)] {
        let case = format!("waits in the review: {waits}, between pull and push: {between}");
        let w = World::new("native-gone");
        let mut b = w.device("b");
        w.own_native(Account::WORK, "standup1", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
        b.sync(&w, NOW);
        let uid = "work-standup1";
        let e = Item::Event(Event { location: "Cellar".into(), ..stored(&b, uid) });
        if waits {
            b.vault.propose_update(&e).unwrap();
        } else {
            b.vault.save_user_item(&e, true).unwrap();
        }
        let mut report = Report::default();
        if between {
            half_sync(&mut b, &mut w.google(), &mut report, false);
        }
        let mut g = w.google();
        let cal = Cal::Primary(Account::WORK);
        let etag = g.get(cal, "standup1").unwrap().etag;
        g.delete(cal, "standup1", &etag).unwrap();
        drop(g);
        if waits {
            sync_waiting(&mut b, &mut w.google(), uid);
            assert!(b.vault.comes_back(uid).unwrap(), "{case}");
            b.vault.approve(&[uid.into()], true).unwrap();
        }
        if !between {
            half_sync(&mut b, &mut w.google(), &mut report, false);
        }
        half_sync(&mut b, &mut w.google(), &mut report, true);
        let said = "“Standup” was deleted in its calendar meanwhile, so your change to it is gone too";
        assert_eq!(report.skipped, [said], "{case}");
        assert!(!b.vault.snapshot().unwrap().contains_key(uid), "{case}: gone here too");
        assert!(live(&w, cal).iter().all(|e| e.id != "standup1"), "{case}: and stays so there");
        let r = b.sync(&w, NOW);
        assert!(r.skipped.is_empty() && r.pushed == 0, "{case}: at rest: {r:?}");
    }
}

/// The same with an invitation the user declines elsewhere: nobody deleted it, and the sync
/// does not say so.
#[test]
fn an_edit_of_an_invitation_declined_elsewhere_goes_with_it() {
    for between in [false, true] {
        let case = format!("between pull and push: {between}");
        let w = World::new("native-declined");
        let mut b = w.device("b");
        // Its guests may change it.
        let mut ev = RemoteEvent::new("meeting1".into(), ts("2026-11-03T08:00:00"), ts("2026-11-03T09:00:00"));
        (ev.summary, ev.organizer) = ("Review".into(), Some("mailto:boss@company.example".into()));
        (ev.organizer_self, ev.editable) = (false, true);
        w.google().insert(Cal::Primary(Account::WORK), &ev).unwrap();
        b.sync(&w, NOW);
        let uid = "work-meeting1";
        let e = Item::Event(Event { location: "Cellar".into(), ..stored(&b, uid) });
        b.vault.save_user_item(&e, true).unwrap();
        let mut report = Report::default();
        if between {
            half_sync(&mut b, &mut w.google(), &mut report, false);
        }
        let cal = Cal::Primary(Account::WORK);
        let etag = w.google().get(cal, "meeting1").unwrap().etag;
        w.google().decline(cal, "meeting1", &etag).unwrap();
        if !between {
            half_sync(&mut b, &mut w.google(), &mut report, false);
        }
        half_sync(&mut b, &mut w.google(), &mut report, true);
        let said = "The invitation “Review” was declined meanwhile, so your change to it is gone too";
        assert_eq!(report.skipped, [said], "{case}");
        assert!(!b.vault.snapshot().unwrap().contains_key(uid), "{case}");
        let r = b.sync(&w, NOW);
        assert!(r.skipped.is_empty() && r.pushed == 0, "{case}: at rest: {r:?}");
    }
}

/// A phone sees the events of "work" through copies. The computer that writes them signs out
/// of "work": the event is still there, only the phone no longer hears of it. Its edit could
/// never be sent, and the sync does not call the event deleted.
#[test]
fn an_edit_of_an_event_that_is_no_longer_passed_on_goes_with_it() {
    let w = World::new("native-copy-gone");
    let (mut mac, mut phone) = (w.device("mac"), w.device("phone"));
    w.own_native(Account::WORK, "standup1", "Standup", "2026-11-03T08:00:00", "2026-11-03T09:00:00");
    mac.sync(&w, NOW);
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    let uid = "work-standup1";
    let e = Item::Event(Event { location: "Cellar".into(), ..stored(&phone, uid) });
    phone.vault.save_user_item(&e, true).unwrap();
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert_eq!(stored(&phone, uid).location, "Cellar", "kept as long as the event reaches the phone");
    let mut api = w.google();
    Syncer { vault: &mut mac.vault, api: &mut api, provider: &AwsLc, keys: &mac.keys, ivs: &mac.ivs }
        .leave_calendar(Account::WORK, true, false)
        .unwrap();
    drop(api);
    let r = phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert_eq!(r.skipped, ["“Standup” no longer reaches this device, so your change to it is gone too"]);
    assert!(!phone.vault.snapshot().unwrap().contains_key(uid));
    assert!(live(&w, Cal::Primary(Account::WORK)).iter().any(|e| e.id == "standup1"), "still takes place");
    let r = phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert!(r.skipped.is_empty() && r.pushed == 0, "at rest: {r:?}");
}

/// B hides an event, or takes its note out, and a further change waits in B's review. A
/// hears of it all the same, so the two do not take turns showing and hiding it. If A
/// edits the event at that moment, nothing of that is written over, and both edits and
/// the approved change are there in the end.
#[test]
fn an_own_edit_is_sent_while_a_further_change_waits_for_the_review() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for n in 0..16 {
            let [hidden, approved, a_first, a_edits] = [1, 2, 4, 8].map(|bit| n & bit != 0);
            let case = format!(
                "way {way}, hidden: {hidden}, approved: {approved}, A first: {a_first}, A edits between: {a_edits}"
            );
            let w = World::new(&format!("own-edit-{way}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            if !a_first {
                // So that B does not see its own last version again below.
                sync_bound(&mut b, &w, office());
            }
            let mut e = stored(&b, "party");
            if hidden {
                (e.also, e.encrypt) = (vec![], true);
                e.normalize_released();
            } else {
                e.description = String::new();
            }
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            b.vault.propose_update(&Item::Event(Event { location: "Cellar".into(), ..e })).unwrap();
            let taken_back = || {
                let all = [Account::PRIVATE, Account::WORK, office()].map(Cal::Primary).into_iter().chain([Cal::Data]);
                let text = all.map(|c| format!("{:?}", live(&w, c))).collect::<String>();
                !text.contains(DETAILS[2]) && (!hidden || readable_in(&w).is_empty())
            };
            let mut report = Report::default();
            report.protected.insert("party".into());
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, false);
            if a_edits {
                let start = "2026-11-05T18:30:00";
                let e = Event { summary: format!("{} at {start}", DETAILS[0]), ..stored(&a, "party") };
                a.vault.save_user_item(&Item::Event(e), true).unwrap();
                sync_bound(&mut a, &w, office());
            }
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, true);
            assert!(taken_back(), "{case}, after B's first push");
            for round in 0..3 {
                if !a_edits {
                    sync_bound(&mut a, &w, office());
                    assert!(taken_back(), "{case}, round {round}, after A");
                }
                let r = sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
                assert!(taken_back(), "{case}, round {round}, after B");
                assert!(a_edits || round == 0 || r.pushed + r.owned_written == 0, "{case}, round {round}: at rest");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for round in 0..3 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert!(taken_back(), "{case}, round {round} after the review");
                }
            }
            for d in [&mut a, &mut b] {
                let e = stored(d, "party");
                assert_eq!(e.location == "Cellar", approved, "{case}");
                assert_eq!(e.summary.contains(" at "), a_edits, "{case}: A's edit");
                assert_eq!(e.released.is_empty(), hidden, "{case}");
                assert_eq!(e.description.is_empty(), !hidden, "{case}");
                let r = sync_bound(d, &w, office());
                assert_eq!((r.pushed, r.owned_written), (0, 0), "{case}: at rest");
            }
        }
    }
}

/// The same with a record that is damaged, before B's pull or between its pull and its
/// push: B's edit does not go over it before the review, and is there in the end.
#[test]
fn an_own_edit_waits_when_the_record_is_damaged_during_a_review() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for n in 0..4 {
            let [between, approved] = [1, 2].map(|bit| n & bit != 0);
            let case = format!("way {way}, between pull and push: {between}, approved: {approved}");
            let w = World::new(&format!("own-edit-damaged-{way}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            sync_bound(&mut a, &w, office());
            sync_bound(&mut b, &w, office());
            let mut e = Event { also: vec![], encrypt: true, ..stored(&b, "party") };
            e.normalize_released();
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            b.vault.propose_update(&Item::Event(Event { location: "Cellar".into(), ..e })).unwrap();
            let id = record_id(&a, "party");
            let mut report = Report::default();
            report.protected.insert("party".into());
            if !between {
                damage(&w, &id);
            }
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, false);
            if between {
                damage(&w, &id);
            }
            half_sync(&mut b, &mut Bound { google: w.google(), to: office() }, &mut report, true);
            assert_eq!(readable_in(&w), vec![], "{case}, after B's first push");
            for round in 0..3 {
                let r = sync_waiting(&mut b, &mut Bound { google: w.google(), to: office() }, "party");
                assert_eq!(readable_in(&w), vec![], "{case}, round {round}");
                assert_eq!(r.pushed, 0, "{case}, round {round}: nothing goes over it");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for round in 0..3 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert_eq!(readable_in(&w), vec![], "{case}, round {round} after the review");
                }
            }
            for d in [&mut a, &mut b] {
                let r = sync_bound(d, &w, office());
                assert!(r.pushed == 0 && r.skipped.is_empty(), "{case}: at rest: {r:?}");
                let e = stored(d, "party");
                assert!(e.released.is_empty(), "{case}: B's edit");
                assert_eq!(e.location == "Cellar", approved, "{case}");
            }
        }
    }
}

/// A calendar whose connection breaks off after `left` changes.
struct Breaking<'a> {
    inner: &'a mut dyn CalendarApi,
    left: usize,
}

impl Breaking<'_> {
    fn step(&mut self) -> Answer<()> {
        self.left = self.left.checked_sub(1).ok_or_else(|| ApiError::Other("gone".into()))?;
        Ok(())
    }
}

impl CalendarApi for Breaking<'_> {
    fn binding(&self, a: Account) -> Option<String> {
        self.inner.binding(a)
    }
    fn list(&mut self, _: Cal, _: Option<&str>) -> Answer<Page> {
        panic!("nothing is fetched while the review holds up the sync")
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.inner.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.step()?;
        self.inner.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.step()?;
        self.inner.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.step()?;
        self.inner.delete(cal, id, etag)
    }
}

/// What a computer does while a change in its review holds up the sync.
fn held_up(d: &mut Device, api: &mut dyn CalendarApi, left: usize) -> Result<Report, String> {
    let mut api = Breaking { inner: api, left };
    let mut report = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.push_taken_back(ts(NOW), &mut report).map_err(|e| e.to_string())?;
    Ok(report)
}

/// B hides an event, takes its note out or deletes it, and its sync is held up by the
/// review. The details leave every calendar all the same and nothing else goes out, also if
/// A changed the event meanwhile or the connection breaks off. After the review everything
/// is as if B had only synced then.
#[test]
fn what_was_taken_back_goes_while_the_review_holds_up_the_sync() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for act in ["hidden", "note", "deleted"] {
            // What A does in between is tried with one of the two ways each.
            let others = ["edited", "hidden", "deleted"].into_iter().enumerate().filter(|(i, _)| i % 2 == way);
            for meanwhile in std::iter::once("nothing").chain(others.map(|(_, m)| m)) {
                let run = |breaks_after: Option<usize>| {
                    let case = format!("way {way}, B: {act}, A: {meanwhile}, breaks after {breaks_after:?}");
                    let w = World::new(&format!("held-up-{way}"));
                    let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
                    a.add(Item::Event(ev.clone()));
                    for _ in 0..2 {
                        sync_bound(&mut a, &w, office());
                        sync_bound(&mut b, &w, office());
                    }
                    let hide = |d: &mut Device| {
                        let mut e = Event { also: vec![], encrypt: true, ..stored(d, "party") };
                        e.normalize_released();
                        d.vault.save_user_item(&Item::Event(e), true).unwrap();
                    };
                    match act {
                        "hidden" => hide(&mut b),
                        "deleted" => b.vault.delete_user_item("party").unwrap(),
                        _ => {
                            let e = Event { description: String::new(), ..stored(&b, "party") };
                            b.vault.save_user_item(&Item::Event(e), true).unwrap();
                        }
                    }
                    // Edits that take nothing back wait.
                    b.add(event("unsent"));
                    match meanwhile {
                        "nothing" => {}
                        "hidden" => hide(&mut a),
                        "deleted" => a.vault.delete_user_item("party").unwrap(),
                        _ => {
                            let e = Event { summary: format!("{} at 7", DETAILS[0]), ..stored(&a, "party") };
                            a.vault.save_user_item(&Item::Event(e), true).unwrap();
                        }
                    }
                    sync_bound(&mut a, &w, office());
                    if let Some(n) = breaks_after {
                        let mut api = Bound { google: w.google(), to: office() };
                        let _ = held_up(&mut b, &mut api, n);
                        let r = held_up(&mut b, &mut api, usize::MAX).unwrap();
                        assert!(r.skipped.is_empty(), "{case}: {r:?}");
                        assert_eq!(readable_in(&w), vec![], "{case}");
                        if meanwhile == "nothing" {
                            let busy = usize::from(act != "deleted");
                            assert_eq!(blocked_in(&w, office()), busy, "{case}: still busy");
                            sync_bound(&mut a, &w, office());
                            let text = format!("{:?}", live(&w, Cal::Primary(office())));
                            assert!(!text.contains(DETAILS[2]), "{case}, after A");
                            assert!(act == "note" || readable_in(&w).is_empty(), "{case}, after A");
                            let r = held_up(&mut b, &mut api, 0).expect("nothing left to do");
                            assert_eq!(r.owned_written + r.owned_deleted, 0, "{case}");
                        }
                        let id = record_id(&b, "unsent");
                        assert!(live(&w, Cal::Data).iter().all(|e| e.id != id), "{case}: the rest waits");
                        assert!(b.vault.review().unwrap().is_empty(), "{case}: the folder is as it was");
                    }
                    for _ in 0..2 {
                        sync_bound(&mut b, &w, office());
                        sync_bound(&mut a, &w, office());
                    }
                    for d in [&mut b, &mut a] {
                        let r = sync_bound(d, &w, office());
                        assert_eq!((r.pushed, r.owned_written, r.owned_deleted), (0, 0, 0), "{case}: at rest");
                    }
                    let [ea, eb] = [&a, &b].map(|d| d.vault.snapshot().unwrap().remove("party"));
                    assert_eq!(ea, eb, "{case}");
                    assert!(b.vault.snapshot().unwrap().contains_key("unsent"), "{case}");
                    (ea, readable_in(&w), blocked_in(&w, office()))
                };
                let whole = run(None);
                // "Blocked", the copy, the record: one write each.
                for n in if meanwhile == "nothing" { vec![1, 2, usize::MAX] } else { vec![usize::MAX] } {
                    assert_eq!(run(Some(n)), whole, "way {way}, B: {act}, A: {meanwhile}, breaks after {n}");
                }
            }
        }
    }
}

/// The same for an event a group can read: encrypted again or deleted on B, perhaps moved
/// to another group by A meanwhile.
#[test]
fn a_group_event_taken_back_goes_while_the_review_holds_up_the_sync() {
    for (from, to) in [(Account::PRIVATE, Account::WORK), (Account::WORK, Account::PRIVATE)] {
        for n in 0..4 {
            let [deleted, moved] = [1, 2].map(|bit| n & bit != 0);
            let case = format!("from {from}, deleted: {deleted}, moved: {moved}");
            let run = |held: bool| {
                let w = World::new("held-up-group");
                let key = MasterKeys::generate(&AwsLc).unwrap();
                let [mut a, mut b] = ["a", "b"].map(|name| {
                    let d = w.device(name);
                    for g in [from, to] {
                        let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, g, &key).unwrap();
                        d.vault.set_group_key(g, Some(sealed)).unwrap();
                    }
                    d
                });
                a.add(Item::Event(Event { account: from, encrypt: false, ..party() }));
                for _ in 0..2 {
                    a.sync(&w, NOW);
                    b.sync(&w, NOW);
                }
                let shown = || [from, to].map(|g| format!("{:?}", live(&w, Cal::Primary(g))).contains(DETAILS[0]));
                assert_eq!(shown(), [true, false], "{case}");
                if deleted {
                    b.vault.delete_user_item("party").unwrap();
                } else {
                    let e = Event { encrypt: true, ..stored(&b, "party") };
                    b.vault.save_user_item(&Item::Event(e), true).unwrap();
                }
                if moved {
                    let [old, new] = [from, to].map(|g| a.file(&format!("calendars/{g}/party.ics")));
                    fs::create_dir_all(new.parent().unwrap()).unwrap();
                    fs::rename(old, new).unwrap();
                    a.vault.approve(&["party".into()], true).unwrap();
                    a.sync(&w, NOW);
                }
                if held {
                    held_up(&mut b, &mut w.google(), usize::MAX).unwrap();
                    assert_eq!(shown(), [false, moved], "{case}: gone where B knew it");
                    a.sync(&w, NOW);
                    assert_eq!(shown(), [false, moved], "{case}, after A");
                }
                for _ in 0..3 {
                    b.sync(&w, NOW);
                    a.sync(&w, NOW);
                }
                let [ea, eb] = [&a, &b].map(|d| d.vault.snapshot().unwrap().remove("party"));
                assert_eq!(ea, eb, "{case}");
                (ea, shown())
            };
            assert_eq!(run(true), run(false), "{case}");
        }
    }
}

/// Nothing goes while the user can still undo it, and nothing of what the pass leaves to
/// the whole sync: an event shown to more people, one moved to another calendar, or an
/// invitation, whose guests would get a mail.
#[test]
fn only_what_is_taken_back_for_good_goes_while_the_review_holds_up_the_sync() {
    let w = World::new("held-up-rest");
    let mut a = device_at(&w, "a", office());
    a.add(Item::Event(also_at_work()));
    a.add(event("dentist"));
    a.add(Item::Event(open_event("workshop", Account::WORK)));
    sync_bound(&mut a, &w, office());
    let all = |w: &World| {
        let cals = [Account::PRIVATE, Account::WORK, office()].map(Cal::Primary).into_iter().chain([Cal::Data]);
        cals.map(|c| format!("{:?}", live(w, c))).collect::<String>()
    };
    let (start, mail) = (all(&w), mails(&w));

    // An invitation deleted, a private event shown at work.
    a.vault.delete_user_item("workshop").unwrap();
    let old = stored(&a, "dentist");
    let mut e = Event { also: vec![(Account::WORK, Visibility::Details)], ..old.clone() };
    a.vault.release(&mut e, Some(&old), true).unwrap();
    a.vault.save_user_item(&Item::Event(e), true).unwrap();
    let mut api = Bound { google: w.google(), to: office() };
    held_up(&mut a, &mut api, 0).unwrap();
    assert_eq!((all(&w), mails(&w)), (start.clone(), mail.clone()));

    // Hidden, but it can still be undone.
    let before = a.vault.undo_begin(ts(NOW)).unwrap();
    let mut e = Event { also: vec![], ..stored(&a, "party") };
    e.normalize_released();
    a.vault.save_user_item(&Item::Event(e), true).unwrap();
    a.vault.undo_note(before, ts(NOW)).unwrap().unwrap();
    assert!(held_up(&mut a, &mut api, 0).unwrap().held);
    assert_eq!(all(&w), start);
    a.vault.release_held().unwrap();
    held_up(&mut a, &mut api, usize::MAX).unwrap();
    let text = all(&w);
    assert!(DETAILS.iter().all(|d| !text.contains(d)), "{text}");
    assert!(!text.contains("Dentist"), "shown only after the review: {text}");
    assert_eq!(mails(&w), mail);
}

/// One occurrence of a series shown with details is moved: the series without it and the
/// event it became belong together, and the latter waits. So no appointment is missing on
/// the other device meanwhile and work is busy, also if the series is hidden or its text
/// changed as well.
#[test]
fn no_occurrence_is_missing_while_the_review_holds_up_the_sync() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for act in ["nothing", "hidden", "note"] {
            let run = |held: bool| {
                let case = format!("way {way}, {act}, held: {held}");
                let w = World::new(&format!("held-up-series-{way}"));
                let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
                a.add(Item::Event(Event { rrule: Some("FREQ=DAILY;COUNT=3".into()), ..ev.clone() }));
                for _ in 0..2 {
                    sync_bound(&mut a, &w, office());
                    sync_bound(&mut b, &w, office());
                }
                let mut series = stored(&b, "party");
                let day = SignedDuration::from_hours(24);
                let mut one = series.detach(series.start + day, "moved".into());
                one.start += SignedDuration::from_hours(3);
                one.end += SignedDuration::from_hours(3);
                if act == "hidden" {
                    for e in [&mut series, &mut one] {
                        (e.also, e.encrypt) = (vec![], true);
                        e.normalize_released();
                    }
                } else if act == "note" {
                    series.description = String::new();
                }
                b.vault.save_user_item(&Item::Event(series.clone()), true).unwrap();
                b.vault.save_user_item(&Item::Event(one), true).unwrap();
                if held {
                    let before = w.google().events(Cal::Primary(office()));
                    let mut api = Bound { google: w.google(), to: office() };
                    let r = held_up(&mut b, &mut api, usize::MAX).unwrap();
                    if act == "nothing" {
                        assert_eq!(r.owned_written + r.owned_deleted, 0, "{case}");
                        assert_eq!(w.google().events(Cal::Primary(office())), before, "{case}");
                    } else {
                        assert_eq!(readable_in(&w), vec![], "{case}");
                    }
                    let busy = |w: &World| {
                        let mut all: Vec<_> =
                            live(w, Cal::Primary(office())).iter().map(|e| (e.start, e.end)).collect();
                        all.sort();
                        all
                    };
                    let hour = SignedDuration::from_hours(1);
                    let days = [0, 1, 2].map(|n| series.start + day * n).map(|s| (s, s + hour));
                    assert_eq!(busy(&w), days, "{case}: busy each time");
                    sync_bound(&mut a, &w, office());
                    assert_eq!(busy(&w), days, "{case}, after A: busy each time");
                    let there = stored(&a, "party");
                    assert_eq!(there.exdates, vec![], "{case}: A still shows each appointment");
                    assert_eq!(there.released.is_empty(), act == "hidden", "{case}");
                    assert_eq!(there.description.is_empty(), act == "note", "{case}");
                    // The rest of the edit is still to be sent, and does not go again before.
                    held_up(&mut b, &mut api, 0).unwrap();
                    assert_eq!(stored(&b, "party"), series, "{case}");
                }
                for _ in 0..2 {
                    sync_bound(&mut b, &w, office());
                    sync_bound(&mut a, &w, office());
                }
                for d in [&mut b, &mut a] {
                    let r = sync_bound(d, &w, office());
                    assert_eq!((r.pushed, r.owned_written, r.owned_deleted), (0, 0, 0), "{case}: at rest");
                    assert_eq!(stored(d, "party"), series, "{case}");
                }
                (stored(&a, "moved"), readable_in(&w))
            };
            assert_eq!(run(true), run(false), "way {way}, {act}");
        }
    }
}

/// Checking an event off, answering its reminder, moving it or keeping its time takes
/// nothing back: nothing is written until the review is decided.
#[test]
fn marks_and_times_wait_while_the_review_holds_up_the_sync() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for act in ["done", "answered", "moved", "kept", "repeats"] {
            let w = World::new(&format!("held-up-marks-{way}"));
            let mut b = device_at(&w, "b", office());
            b.add(Item::Event(ev.clone()));
            sync_bound(&mut b, &w, office());
            let mut e = stored(&b, "party");
            match act {
                "done" => e.set_done_at(e.start, true),
                "moved" => {
                    (e.start, e.end) = (e.start + SignedDuration::from_hours(2), e.end + SignedDuration::from_hours(2))
                }
                "kept" => e.fixed = true,
                "repeats" => e.rrule = Some("FREQ=DAILY;COUNT=2".into()),
                _ => {}
            }
            let before = stored(&b, "party");
            if act == "answered" {
                b.vault.ack_reminder("party", "start", ts(NOW)).unwrap();
            } else {
                b.vault.save_user_item(&Item::Event(e), true).unwrap();
            }
            assert_ne!(stored(&b, "party"), before, "{act}");
            let mut api = Bound { google: w.google(), to: office() };
            let r = held_up(&mut b, &mut api, 0).unwrap();
            assert_eq!(r.owned_written + r.owned_deleted, 0, "way {way}, {act}");
            assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "way {way}, {act}");
        }
    }
}

/// A deletion this device never got: its place in the list was lost (#280). A full listing
/// names no deletions.
#[test]
fn a_deletion_is_noticed_although_everything_is_listed_anew() {
    for case in ["new key", "expired"] {
        for open in [false, true] {
            let w = World::new("unheard");
            let (mut a, mut b) = (w.device("a"), w.device("b"));
            let invite = if open { Invite::Open } else { Invite::Private };
            a.add(Item::Event(Event { invite, ..open_event("x", Account::WORK) }));
            a.add(Item::Event(open_event("y", Account::WORK)));
            a.sync(&w, NOW);
            b.sync(&w, NOW);
            if case == "new key" {
                let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
                for d in [&mut b, &mut a] {
                    let old = std::mem::replace(&mut d.keys, new.derive(&AwsLc).unwrap());
                    Syncer { vault: &mut d.vault, api: &mut w.google(), provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
                        .reseal_own(&old)
                        .unwrap();
                    d.sync(&w, NOW);
                }
            }
            fs::remove_file(a.file("calendars/work/x.ics")).unwrap();
            a.approve_all();
            a.sync(&w, NOW);
            if case == "expired" {
                b.vault.reset_sync_tokens().unwrap();
            }
            for _ in 0..3 {
                let r = b.sync(&w, NOW);
                assert!(r.skipped.is_empty(), "{case}, open: {open}: {:?}", r.skipped);
                a.sync(&w, NOW);
            }
            for d in [&a, &b] {
                let left: Vec<String> = d.vault.snapshot().unwrap().into_keys().collect();
                assert_eq!(left, ["y"], "{case}, open: {open}");
            }
        }
    }
}

/// Two events moved into a group while the place in the list was lost, and edited here. The
/// connection ends while the deletions are asked for: the edits must not lose what they were
/// made on.
#[test]
fn a_connection_lost_while_asking_for_deletions_loses_no_edit() {
    let group = Account::WORK;
    for gets in 0..4 {
        let w = World::new("unheard-offline");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|name| {
            let d = w.device(name);
            let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, group, &key).unwrap();
            d.vault.set_group_key(group, Some(sealed)).unwrap();
            d
        });
        let uids = ["one", "two"];
        for uid in uids {
            a.add(Item::Event(Event { uid: uid.into(), account: Account::PRIVATE, ..party() }));
        }
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        fs::create_dir_all(a.file("calendars/work")).unwrap();
        for uid in uids {
            fs::rename(a.file(&format!("calendars/private/{uid}.ics")), a.file(&format!("calendars/work/{uid}.ics")))
                .unwrap();
            let e = Event { location: "Cellar".into(), ..stored(&b, uid) };
            b.vault.propose_update(&Item::Event(e)).unwrap();
        }
        a.approve_all();
        a.sync(&w, NOW);
        b.approve_all();
        b.vault.reset_sync_tokens().unwrap();
        let mut api = Asking(w.google(), gets);
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        let ended = s.pull(&mut Report::default()).is_err();
        assert_eq!(ended, gets < 2, "{gets}");
        for _ in 0..3 {
            b.sync(&w, NOW);
            a.sync(&w, NOW);
        }
        for d in [&a, &b] {
            for uid in uids {
                let e = stored(d, uid);
                assert_eq!((e.account, e.location.as_str()), (group, "Cellar"), "{uid}, {gets}");
            }
        }
    }
}

/// Goes offline after so many entries were asked for.
struct Asking(MockGoogle, usize);

impl CalendarApi for Asking {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.1 = self.1.checked_sub(1).ok_or_else(|| ApiError::Other("offline".into()))?;
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
}

/// Like Outlook: what is not there looks deleted.
struct Forgetful(MockGoogle);

impl CalendarApi for Forgetful {
    fn remembers_deletions(&self, _cal: Cal) -> bool {
        false
    }
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        match self.0.get(cal, id) {
            Err(ApiError::NotFound) => {
                let gone = RemoteEvent::new(id.into(), Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
                Ok(RemoteEvent { cancelled: true, ..gone })
            }
            other => other,
        }
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
}

/// Like our Outlook adapter: a full listing of the data calendar names what this device had seen
/// there and is gone.
struct Telling(Forgetful);

impl CalendarApi for Telling {
    fn remembers_deletions(&self, cal: Cal) -> bool {
        self.0.remembers_deletions(cal)
    }
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        let mut page = self.0.list(cal, token)?;
        if token.is_none() && cal == Cal::Data {
            page.events.extend(self.0.0.events(cal).into_iter().filter(|e| e.cancelled));
        }
        Ok(page)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
}

/// Deleted on A while B had to list the private calendar at Outlook anew: gone on B, too,
/// unless it was edited there. A new device gets neither.
#[test]
fn a_deletion_at_outlook_is_heard_of_in_a_full_listing() {
    let w = World::new("outlook-unheard");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    for uid in ["stays", "goes", "edited"] {
        a.add(event(uid));
    }
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    for uid in ["goes", "edited"] {
        a.vault.delete_user_item(uid).unwrap();
    }
    a.sync(&w, NOW);
    let e = Event { location: "Cellar".into(), ..stored(&b, "edited") };
    b.vault.save_user_item(&Item::Event(e), true).unwrap();
    b.vault.reset_sync_tokens().unwrap();
    for _ in 0..2 {
        sync_with(&mut b, &mut Telling(Forgetful(w.google())));
        let has = |uid: &str| b.vault.snapshot().unwrap().contains_key(uid);
        assert_eq!(["stays", "goes", "edited"].map(has), [true, false, true]);
    }
    a.sync(&w, NOW);
    assert_eq!(stored(&a, "edited").location, "Cellar");
    let mut new = w.device("new");
    sync_with(&mut new, &mut Telling(Forgetful(w.google())));
    assert!(!new.vault.snapshot().unwrap().contains_key("goes"));
}

/// The user deletes the Kaboome calendar at the provider, and an empty one takes its place.
#[test]
fn a_new_empty_calendar_does_not_empty_the_devices() {
    for outlook in [false, true] {
        let w = World::new("emptied");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(event("x"));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        fs::remove_file(&w.google).unwrap();
        for d in [&mut a, &mut b] {
            d.vault.reset_sync_tokens().unwrap();
            let mut api: Box<dyn CalendarApi> =
                if outlook { Box::new(Forgetful(w.google())) } else { Box::new(w.google()) };
            sync_with(d, api.as_mut());
            assert!(d.vault.snapshot().unwrap().contains_key("x"), "outlook: {outlook}");
        }
    }
}

/// An edit made meanwhile still beats the deletion, however it is heard of.
#[test]
fn an_edit_beats_a_deletion_heard_of_late() {
    let w = World::new("unheard-edit");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(Event { invite: Invite::Private, ..open_event("x", Account::WORK) }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Planning"));
    fs::remove_file(a.file("calendars/work/x.ics")).unwrap();
    a.approve_all();
    a.sync(&w, NOW);
    b.vault.reset_sync_tokens().unwrap();
    for _ in 0..2 {
        b.sync(&w, NOW);
        a.sync(&w, NOW);
    }
    assert_eq!((stored(&a, "x").summary, stored(&b, "x").summary), ("Planning".into(), "Planning".into()));
}

/// What the record of `uid` in `cal` says about its move and its clock, opened with the
/// key of the group or, in an own calendar, with that of the devices.
fn moved_in(w: &World, d: &Device, group: Option<&MasterKeys>, cal: Cal) -> (Option<(String, Option<String>)>, String) {
    let group = group.map(|k| k.derive(&AwsLc).unwrap());
    let sealer =
        kaboome_core::crypto::Sealer { provider: &AwsLc, keys: group.as_ref().unwrap_or(&d.keys), ivs: &d.ivs };
    let records: Vec<_> = live(w, cal).into_iter().filter(|e| e.marker() == Some("record")).collect();
    assert_eq!(records.len(), 1, "one record in {cal:?}");
    let bytes = sealer.open("record", &records[0].id, &records[0].description).unwrap();
    let mut p: std::collections::BTreeMap<String, ciborium::Value> = ciborium::from_reader(bytes.as_slice()).unwrap();
    let text = |v: ciborium::Value| v.into_text().unwrap();
    let moved = p.remove("moved").map(|m| {
        let mut at = (String::new(), None);
        for (k, v) in m.into_map().unwrap() {
            match text(k).as_str() {
                "at" => at.0 = text(v),
                "seen" => at.1 = Some(text(v)),
                other => panic!("unknown: {other}"),
            }
        }
        at
    });
    (moved, text(p.remove("hlc").unwrap()))
}

/// Writes the record in `cal` again as a version does that does not know `moved`.
fn without_move(w: &World, d: &Device, group: &MasterKeys, cal: Cal) {
    let keys = group.derive(&AwsLc).unwrap();
    let sealer = kaboome_core::crypto::Sealer { provider: &AwsLc, keys: &keys, ivs: &d.ivs };
    let mut ev = live(w, cal).into_iter().find(|e| e.marker() == Some("record")).unwrap();
    let bytes = sealer.open("record", &ev.id, &ev.description).unwrap();
    let mut p: std::collections::BTreeMap<String, ciborium::Value> = ciborium::from_reader(bytes.as_slice()).unwrap();
    assert!(p.remove("moved").is_some());
    let mut bytes = Vec::new();
    ciborium::into_writer(&p, &mut bytes).unwrap();
    ev.description = sealer.seal_compressed("record", &ev.id, &bytes).unwrap();
    let etag = ev.etag.clone();
    w.google().update(cal, &ev, &etag).unwrap();
}

/// A record says when it was moved to its calendar, and which version the mover knew at
/// the old place. An edit on another device carries that on; only a further move changes
/// it. A record that was never moved says nothing.
#[test]
fn a_moved_record_says_when_and_what_the_mover_knew() {
    let (private, work) = (Account::PRIVATE, Account::WORK);
    for from_group in [false, true] {
        let case = format!("from a group: {from_group}");
        let w = World::new("moved-says");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let groups = if from_group { vec![private, work] } else { vec![work] };
        let dev = |name: &str| {
            let d = w.device(name);
            for g in &groups {
                let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, *g, &key).unwrap();
                d.vault.set_group_key(*g, Some(sealed)).unwrap();
            }
            d
        };
        let (mut a, mut b) = (dev("a"), dev("b"));
        let (old, old_key) = if from_group { (Cal::Primary(private), Some(&key)) } else { (Cal::Data, None) };
        let new = Cal::Primary(work);
        let mv = |d: &mut Device, from: &str, to: &str| {
            fs::create_dir_all(d.file(&format!("calendars/{to}"))).unwrap();
            fs::rename(d.file(&format!("calendars/{from}/party.ics")), d.file(&format!("calendars/{to}/party.ics")))
                .unwrap();
            d.vault.approve(&["party".into()], true).unwrap();
        };
        let edit = |d: &mut Device, place: &str| {
            let e = Event { location: place.into(), ..stored(d, "party") };
            d.vault.save_user_item(&Item::Event(e), true).unwrap();
        };
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let (never, known) = moved_in(&w, &a, old_key, old);
        assert_eq!(never, None, "{case}");

        mv(&mut a, "private", "work");
        a.sync(&w, NOW);
        let (first, _) = moved_in(&w, &a, Some(&key), new);
        let first = first.expect("moved");
        assert_eq!(first.1.as_ref(), Some(&known), "{case}: what A knew at the old place");
        assert!(first.0 > known, "{case}");

        // Another device carries it on, and so does one that is new.
        let mut c = dev("c");
        for (d, place) in [(&mut b, "Cellar"), (&mut c, "Garden"), (&mut a, "Attic")] {
            d.sync(&w, NOW);
            edit(d, place);
            d.sync(&w, NOW);
            assert_eq!(moved_in(&w, d, Some(&key), new).0.as_ref(), Some(&first), "{case}: {place}");
        }
        // An older version edits it and drops both: it moved nothing, but may have seen more.
        without_move(&w, &a, &key, new);
        a.sync(&w, NOW);
        assert_eq!(moved_in(&w, &a, Some(&key), new).0, None, "{case}: nothing is sent for that alone");
        edit(&mut a, "Loft");
        a.sync(&w, NOW);
        let after = moved_in(&w, &a, Some(&key), new).0;
        assert_eq!(after, Some((first.0.clone(), None)), "{case}: when, but not what");
        b.sync(&w, NOW);
        let (_, known) = moved_in(&w, &b, Some(&key), new);
        mv(&mut b, "work", "private");
        b.sync(&w, NOW);
        let (back, _) = moved_in(&w, &b, old_key, old);
        let back = back.expect("moved back");
        assert!(back.0 > first.0, "{case}: a later move");
        assert_eq!(back.1, Some(known), "{case}");
        for d in [&mut a, &mut b, &mut c] {
            d.sync(&w, NOW);
        }
        for d in [&mut a, &mut b, &mut c] {
            let r = d.sync(&w, NOW);
            assert_eq!((r.pushed, r.received, r.merged), (0, 0, 0), "{case}: at rest");
        }
    }
}

/// The sync breaks off after the old record was deleted and before the new one is there:
/// the next one writes it, and it still says what is known about the move.
#[test]
fn a_move_that_breaks_off_is_finished_and_still_says_so() {
    let w = World::new("moved-break");
    let work = Account::WORK;
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let mut a = w.device("a");
    let sealed = kaboome_core::group::seal_key(&AwsLc, &a.keys, &a.ivs, work, &key).unwrap();
    a.vault.set_group_key(work, Some(sealed)).unwrap();
    a.add(Item::Event(Event { encrypt: true, ..party() }));
    a.sync(&w, NOW);
    let (_, known) = moved_in(&w, &a, None, Cal::Data);
    fs::create_dir_all(a.file("calendars/work")).unwrap();
    fs::rename(a.file("calendars/private/party.ics"), a.file("calendars/work/party.ics")).unwrap();
    a.vault.approve(&["party".into()], true).unwrap();
    let answer = kaboome_core::google::ApiError::Refused("403 read-only".into());
    let mut api = Refusing { google: w.google(), account: work, reading: false, answer };
    sync_with(&mut a, &mut api);
    drop(api);
    let records = |c| live(&w, c).iter().filter(|e| e.marker() == Some("record")).count();
    assert_eq!((records(Cal::Data), records(Cal::Primary(work))), (0, 0), "broken off in between");
    assert_eq!(stored(&a, "party").account, work);
    a.sync(&w, NOW);
    let (moved, _) = moved_in(&w, &a, Some(&key), Cal::Primary(work));
    assert_eq!(moved.expect("moved").1, Some(known));
}

/// Moves the file of the party to the calendar `to` and approves it.
fn move_party(d: &mut Device, from: &str, to: &str) {
    fs::create_dir_all(d.file(&format!("calendars/{to}"))).unwrap();
    let [old, new] = [from, to].map(|c| d.file(&format!("calendars/{c}/party.ics")));
    fs::rename(old, new).unwrap();
    d.vault.approve(&["party".into()], true).unwrap();
}

/// What a move adds to the record may be what no longer fits into one entry. The event
/// moves all the same, and one that does not fit at all stays where it is.
#[test]
fn a_move_does_not_make_a_long_event_too_long() {
    let w = World::new("moved-long");
    let work = Account::WORK;
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let mut a = w.device("a");
    let sealed = kaboome_core::group::seal_key(&AwsLc, &a.keys, &a.ivs, work, &key).unwrap();
    a.vault.set_group_key(work, Some(sealed)).unwrap();
    // Text that cannot be compressed, the same in every run.
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let text: String = std::iter::repeat_with(|| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[(seed >> 58) as usize])
    })
    .take(40_000)
    .collect();
    let long = |len: usize| Event { encrypt: true, description: text[..len].into(), ..party() };
    let save = |a: &mut Device, len| a.vault.save_user_item(&Item::Event(long(len)), true).unwrap();
    let push = |a: &mut Device| {
        let mut google = w.google();
        let mut s = Syncer { vault: &mut a.vault, api: &mut google, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
        s.push(ts(NOW), &mut Report::default()).is_ok()
    };
    a.add(Item::Event(long(100)));
    a.sync(&w, NOW);
    let (mut fits, mut not) = (100, text.len());
    while not - fits > 1 {
        let mid = usize::midpoint(fits, not);
        save(&mut a, mid);
        if push(&mut a) { fits = mid } else { not = mid }
    }
    let records = |c| live(&w, c).iter().filter(|e| e.marker() == Some("record")).count();
    for len in [fits, fits - 20, fits - 60] {
        save(&mut a, len);
        assert!(push(&mut a), "{len} of {fits}");
        for (from, to) in [("private", "work"), ("work", "private")] {
            move_party(&mut a, from, to);
            let moved = push(&mut a);
            let (there, here) = (records(Cal::Primary(work)), records(Cal::Data));
            assert_eq!(there + here, 1, "{len} of {fits}, to {to}");
            // Its path and account may be longer in the other calendar: then it stays.
            assert!(moved || len > fits - 60, "{len} of {fits}, to {to}");
        }
    }
}

/// A move the provider refuses, taken back by the user: the record still says when it was
/// moved to where it is.
#[test]
fn a_move_taken_back_leaves_the_earlier_one() {
    for sync_between in [false, true] {
        let w = World::new("moved-taken-back");
        let work = Account::WORK;
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let mut a = w.device("a");
        let sealed = kaboome_core::group::seal_key(&AwsLc, &a.keys, &a.ivs, work, &key).unwrap();
        a.vault.set_group_key(work, Some(sealed)).unwrap();
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        a.sync(&w, NOW);
        move_party(&mut a, "private", "work");
        a.sync(&w, NOW);
        let (moved, _) = moved_in(&w, &a, Some(&key), Cal::Primary(work));
        assert!(moved.is_some());
        move_party(&mut a, "work", "private");
        if sync_between {
            let answer = kaboome_core::google::ApiError::Refused("403 read-only".into());
            sync_with(&mut a, &mut Refusing { google: w.google(), account: work, reading: false, answer });
        }
        move_party(&mut a, "private", "work");
        let e = Event { location: "Garden".into(), ..stored(&a, "party") };
        a.vault.save_user_item(&Item::Event(e), true).unwrap();
        a.sync(&w, NOW);
        assert_eq!(moved_in(&w, &a, Some(&key), Cal::Primary(work)).0, moved, "sync between: {sync_between}");
        // The next move that goes through is noted as usual.
        move_party(&mut a, "work", "private");
        a.sync(&w, NOW);
        assert!(moved_in(&w, &a, None, Cal::Data).0.unwrap().0 > moved.unwrap().0);
    }
}

/// What goes out while the review holds up the sync carries on when the event was moved.
#[test]
fn a_moved_event_hidden_while_the_sync_is_held_up_still_says_so() {
    for act in ["hidden", "note"] {
        let w = World::new("moved-held-up");
        let work = Account::WORK;
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let mut a = w.device("a");
        let sealed = kaboome_core::group::seal_key(&AwsLc, &a.keys, &a.ivs, work, &key).unwrap();
        a.vault.set_group_key(work, Some(sealed)).unwrap();
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        a.sync(&w, NOW);
        move_party(&mut a, "private", "work");
        a.vault.save_user_item(&Item::Event(Event { encrypt: false, ..stored(&a, "party") }), true).unwrap();
        a.sync(&w, NOW);
        let (moved, before) = moved_in(&w, &a, Some(&key), Cal::Primary(work));
        assert!(moved.is_some());
        let mut e = stored(&a, "party");
        if act == "note" {
            e.description = String::new()
        } else {
            e.encrypt = true
        }
        a.vault.save_user_item(&Item::Event(e), true).unwrap();
        held_up(&mut a, &mut w.google(), usize::MAX).unwrap();
        let (still, after) = moved_in(&w, &a, Some(&key), Cal::Primary(work));
        assert_ne!(before, after, "{act}: sent");
        assert_eq!(still, moved, "{act}");
    }
}

/// B takes something out of the version A wrote, while a change waits in B's review: that
/// version still says when the event was moved, and what the mover knew.
#[test]
fn a_moved_event_still_says_so_when_something_is_taken_out_of_a_newer_version() {
    for act in ["hidden", "note"] {
        let w = World::new("moved-withdrawn");
        let work = Account::WORK;
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|name| {
            let d = w.device(name);
            let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, work, &key).unwrap();
            d.vault.set_group_key(work, Some(sealed)).unwrap();
            d
        });
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        a.sync(&w, NOW);
        move_party(&mut a, "private", "work");
        a.vault.save_user_item(&Item::Event(Event { encrypt: false, ..stored(&a, "party") }), true).unwrap();
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        let mut e = stored(&b, "party");
        if act == "note" {
            e.description = String::new()
        } else {
            e.encrypt = true
        }
        b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
        b.vault.propose_update(&Item::Event(Event { fixed: true, ..e })).unwrap();
        a.vault.save_user_item(&Item::Event(Event { location: "Garden".into(), ..stored(&a, "party") }), true).unwrap();
        a.sync(&w, NOW);
        let cal = Cal::Primary(work);
        let etag = || live(&w, cal).into_iter().find(|e| e.marker() == Some("record")).unwrap().etag;
        let (before, theirs) = (moved_in(&w, &a, Some(&key), cal), etag());
        assert!(before.0.as_ref().is_some_and(|m| m.1.is_some()), "{act}");
        sync_waiting(&mut b, &mut w.google(), "party");
        assert_ne!(etag(), theirs, "{act}: written again");
        assert_eq!(moved_in(&w, &b, Some(&key), cal), before, "{act}");
    }
}

#[path = "sync/invites.rs"]
mod invites;

#[path = "sync/standings.rs"]
mod standings;

#[path = "sync/brought_back.rs"]
mod brought_back;
