//! What the user took back stays away while a change waits in the review, also if another
//! device has edited the same event before it heard of it (#273).

use super::*;

/// B hides an event, or takes its note out, and a further change waits in B's review. A has
/// edited the event without knowing of either. Until the review is decided, nothing that was
/// taken back is readable after any sync of either device, and they come to rest. Then all
/// three edits are there.
#[test]
fn what_was_taken_back_stays_away_although_another_device_has_edited_the_event() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for n in 0..12 {
            let [note, computer] = [1, 2].map(|bit| n & bit != 0);
            let edit = ["place", "time", "mark"][n / 4];
            let approved = (n / 4 + n + way) % 2 == 0;
            let case =
                format!("way {way}, only the note: {note}, computer: {computer}, approved: {approved}, A: {edit}");
            let w = World::new(&format!("withdrawn-{way}"));
            let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
            a.add(Item::Event(ev.clone()));
            for _ in 0..2 {
                sync_bound(&mut a, &w, office());
                sync_bound(&mut b, &w, office());
            }
            let mut e = stored(&b, "party");
            if note {
                e.description = String::new();
            } else {
                (e.also, e.encrypt) = (vec![], true);
                e.normalize_released();
            }
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            // Another change to the event waits.
            b.vault.propose_update(&Item::Event(Event { fixed: true, ..e.clone() })).unwrap();

            let mut theirs = stored(&a, "party");
            let later = theirs.start + SignedDuration::from_hours(2);
            match edit {
                "place" => theirs.location = "Cellar".into(),
                "time" => (theirs.start, theirs.end) = (later, later + SignedDuration::from_hours(1)),
                _ => theirs.set_done_at(theirs.start, true),
            }
            a.vault.save_user_item(&Item::Event(theirs.clone()), true).unwrap();
            sync_bound(&mut a, &w, office());

            let all = |w: &World| {
                let cals = [Account::PRIVATE, Account::WORK, office()].map(Cal::Primary).into_iter().chain([Cal::Data]);
                cals.map(|c| format!("{:?}", live(w, c))).collect::<String>()
            };
            let taken_back = |w: &World| {
                let text = all(w);
                !text.contains(DETAILS[2]) && (note || (readable_in(w).is_empty() && !text.contains("Cellar")))
            };
            for round in 0..3 {
                let mut api = Bound { google: w.google(), to: office() };
                let r = if computer {
                    held_up(&mut b, &mut api, usize::MAX).unwrap()
                } else {
                    sync_waiting(&mut b, &mut api, "party")
                };
                assert!(taken_back(&w), "{case}, round {round}, after B");
                let rest = r.pushed + r.owned_written + r.owned_deleted;
                assert!(round < 2 || rest == 0, "{case}, round {round}, B at rest: {r:?}");
                assert_eq!(stored(&b, "party"), e, "{case}: B's folder is as it was");
                let r = sync_bound(&mut a, &w, office());
                assert!(taken_back(&w), "{case}, round {round}, after A");
                let rest = r.pushed + r.owned_written + r.owned_deleted;
                assert!(round < 2 || rest == 0, "{case}, round {round}, A at rest: {r:?}");
            }
            if approved {
                b.vault.approve(&["party".into()], true).unwrap();
            } else {
                b.vault.reject(&["party".into()]).unwrap();
            }
            for round in 0..2 {
                for d in [&mut b, &mut a] {
                    sync_bound(d, &w, office());
                    assert!(taken_back(&w), "{case}, round {round} after the review");
                }
            }
            for d in [&mut a, &mut b] {
                let r = sync_bound(d, &w, office());
                assert_eq!((r.pushed, r.owned_written, r.owned_deleted), (0, 0, 0), "{case}: at rest");
                let e = stored(d, "party");
                assert_eq!(e.released.is_empty(), !note, "{case}: hidden");
                assert_eq!(e.description.is_empty(), note, "{case}: the note");
                assert_eq!(e.fixed, approved, "{case}: the review");
                assert_eq!(
                    (&e.location, e.start, &e.done),
                    (&theirs.location, theirs.start, &theirs.done),
                    "{case}: A"
                );
            }
        }
    }
}

/// A calendar whose connection breaks off after so many writes.
pub(super) struct Cut(pub(super) Bound, pub(super) usize);

impl Cut {
    fn step(&mut self) -> Answer<()> {
        self.1 = self.1.checked_sub(1).ok_or_else(|| ApiError::Other("gone".into()))?;
        Ok(())
    }
}

impl CalendarApi for Cut {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.step()?;
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.step()?;
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.step()?;
        self.0.delete(cal, id, etag)
    }
}

/// One attempt of B to sync while a change to "party" waits in its review.
fn try_waiting(b: &mut Device, w: &World, computer: bool, writes: usize) -> Result<Report, String> {
    let mut api = Cut(Bound { google: w.google(), to: office() }, writes);
    let mut report = Report::default();
    report.protected.insert("party".into());
    let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
    let done = if computer {
        s.push_taken_back(ts(NOW), &mut report)
    } else {
        s.pull(&mut report).and_then(|()| s.push(ts(NOW), &mut report))
    };
    done.map(|()| report).map_err(|e| e.to_string())
}

fn hide_it(d: &mut Device) {
    let mut e = Event { also: vec![], encrypt: true, ..stored(d, "party") };
    e.normalize_released();
    d.vault.save_user_item(&Item::Event(e), true).unwrap();
}

/// The same when B's connection breaks off, B can still undo the hiding, or A goes on: edits
/// again, hides the event as well or deletes it. The end is the same as without anything
/// waiting, except that a deleted event comes back, without its details.
#[test]
fn a_withdrawal_gets_through_whatever_else_happens() {
    for (way, ev) in released_both_ways().into_iter().enumerate() {
        for computer in [false, true] {
            for then in ["cut 0", "cut 1", "cut 2", "undo", "edits again", "hides", "deletes"] {
                let run = |waits: bool| {
                    let case = format!("way {way}, computer: {computer}, {then}, waits: {waits}");
                    let w = World::new(&format!("withdrawn-more-{way}"));
                    let [mut a, mut b] = ["a", "b"].map(|n| device_at(&w, n, office()));
                    a.add(Item::Event(ev.clone()));
                    for _ in 0..2 {
                        sync_bound(&mut a, &w, office());
                        sync_bound(&mut b, &w, office());
                    }
                    let before = b.vault.undo_begin(ts(NOW)).unwrap();
                    hide_it(&mut b);
                    if then == "undo" {
                        b.vault.undo_note(before, ts(NOW)).unwrap().unwrap();
                    }
                    if waits {
                        let e = Event { fixed: true, ..stored(&b, "party") };
                        b.vault.propose_update(&Item::Event(e)).unwrap();
                    }
                    let edit = |a: &mut Device, place: &str| {
                        let e = Event { location: place.into(), ..stored(a, "party") };
                        a.vault.save_user_item(&Item::Event(e), true).unwrap();
                        sync_bound(a, &w, office());
                    };
                    edit(&mut a, "Cellar");
                    if waits {
                        match then {
                            "undo" => {
                                let shown = readable_in(&w);
                                try_waiting(&mut b, &w, computer, 0).unwrap();
                                assert_eq!(readable_in(&w), shown, "{case}: nothing goes while it can be undone");
                                b.vault.release_held().unwrap();
                            }
                            cut if cut.starts_with("cut") => {
                                let _ = try_waiting(&mut b, &w, computer, cut[4..].parse().unwrap());
                            }
                            _ => {}
                        }
                        for round in 0..3 {
                            let r = try_waiting(&mut b, &w, computer, usize::MAX).unwrap();
                            assert_eq!(readable_in(&w), vec![], "{case}, round {round}, after B");
                            assert!(r.skipped.is_empty(), "{case}: {r:?}");
                            sync_bound(&mut a, &w, office());
                            assert_eq!(readable_in(&w), vec![], "{case}, round {round}, after A");
                            match (then, round) {
                                ("edits again", 0) => edit(&mut a, "Attic"),
                                ("hides", 0) => hide_it(&mut a),
                                ("deletes", 0) => a.vault.delete_user_item("party").unwrap(),
                                _ => {}
                            }
                            sync_bound(&mut a, &w, office());
                            assert_eq!(readable_in(&w), vec![], "{case}, round {round}, after A's edit");
                        }
                        b.vault.reject(&["party".into()]).unwrap();
                    } else {
                        b.vault.release_held().unwrap();
                        sync_bound(&mut b, &w, office());
                        sync_bound(&mut a, &w, office());
                        match then {
                            "edits again" => edit(&mut a, "Attic"),
                            "deletes" => a.vault.delete_user_item("party").unwrap(),
                            _ => {}
                        }
                        sync_bound(&mut a, &w, office());
                    }
                    for _ in 0..2 {
                        for d in [&mut b, &mut a] {
                            sync_bound(d, &w, office());
                            assert_eq!(readable_in(&w), vec![], "{case}: after the review");
                        }
                    }
                    for d in [&mut a, &mut b] {
                        let r = sync_bound(d, &w, office());
                        assert_eq!((r.pushed, r.owned_written, r.owned_deleted), (0, 0, 0), "{case}: at rest");
                    }
                    let [ea, eb] = [&a, &b].map(|d| d.vault.snapshot().unwrap().remove("party"));
                    assert_eq!(ea, eb, "{case}");
                    (ea, blocked_in(&w, office()))
                };
                let (waited, whole) = (run(true), run(false));
                if then == "deletes" {
                    // B's edit was made on the version before, and beats the deletion.
                    let e = waited.0.expect("back");
                    assert!(matches!(&e, Item::Event(e) if e.released.is_empty()), "way {way}: {e:?}");
                    continue;
                }
                assert_eq!(waited, whole, "way {way}, computer: {computer}, {then}");
            }
        }
    }
}

/// The same in a calendar shared as a group: encrypted again by B, edited or moved to another
/// group by A.
#[test]
fn an_event_encrypted_again_stays_so_although_another_member_device_has_edited_it() {
    for computer in [false, true] {
        for edit in ["place", "note", "moved"] {
            let case = format!("computer: {computer}, A: {edit}");
            let (from, to) = (Account::WORK, Account::PRIVATE);
            let w = World::new("withdrawn-group");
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
            let shown = || {
                [from, to]
                    .map(|g| format!("{:?}", live(&w, Cal::Primary(g))))
                    .iter()
                    .any(|t| DETAILS.iter().any(|d| t.contains(d)))
            };
            assert!(shown(), "{case}");
            let e = Event { encrypt: true, ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e.clone()), true).unwrap();
            b.vault.propose_update(&Item::Event(Event { fixed: true, ..e })).unwrap();
            match edit {
                "place" => {
                    let e = Event { location: "Cellar".into(), ..stored(&a, "party") };
                    a.vault.save_user_item(&Item::Event(e), true).unwrap();
                }
                "note" => {
                    let e = Event { description: "Bring candles".into(), ..stored(&a, "party") };
                    a.vault.save_user_item(&Item::Event(e), true).unwrap();
                }
                _ => {
                    let [old, new] = [from, to].map(|g| a.file(&format!("calendars/{g}/party.ics")));
                    fs::create_dir_all(new.parent().unwrap()).unwrap();
                    fs::rename(old, new).unwrap();
                    a.vault.approve(&["party".into()], true).unwrap();
                }
            }
            a.sync(&w, NOW);
            // A computer fetches nothing, so it does not find where the event went.
            let found = !(computer && edit == "moved");
            for round in 0..3 {
                if computer {
                    held_up(&mut b, &mut w.google(), usize::MAX).unwrap();
                } else {
                    sync_waiting(&mut b, &mut w.google(), "party");
                }
                assert!(!found || !shown(), "{case}, round {round}, after B");
                a.sync(&w, NOW);
                assert!(!found || !shown(), "{case}, round {round}, after A");
            }
            b.vault.reject(&["party".into()]).unwrap();
            for _ in 0..3 {
                b.sync(&w, NOW);
                a.sync(&w, NOW);
            }
            assert!(!shown(), "{case}: after the review");
            let e = stored(&a, "party");
            assert_eq!(e, stored(&b, "party"), "{case}");
            assert!(e.encrypt, "{case}");
            assert_eq!(e.location == "Cellar", edit == "place", "{case}");
            assert_eq!(e.description == "Bring candles", edit == "note", "{case}");
            assert_eq!(e.account, if edit == "moved" { to } else { from }, "{case}");
        }
    }
}

/// A hides the event as well, or takes the same note out, but does not reach "work". Its
/// record then holds nothing of it any more, yet the copy at work is still for B to take out.
#[test]
fn the_copy_goes_although_the_other_device_has_taken_back_the_same() {
    for computer in [false, true] {
        for note in [false, true] {
            let case = format!("computer: {computer}, only the note: {note}");
            let w = World::new("withdrawn-both");
            let [mut a, mut b] = ["a", "b"].map(|n| w.device(n));
            b.add(Item::Event(also_at_work()));
            for _ in 0..2 {
                b.sync(&w, NOW);
                a.sync_reaching(&w, NOW, PRIVATE_ONLY);
            }
            let at_work = || format!("{:?}", live(&w, Cal::Primary(Account::WORK)));
            assert!(at_work().contains(DETAILS[2]), "{case}");
            for d in [&mut a, &mut b] {
                if note {
                    let e = Event { description: String::new(), ..stored(d, "party") };
                    d.vault.save_user_item(&Item::Event(e), true).unwrap();
                } else {
                    hide_it(d);
                }
            }
            let e = Event { fixed: true, ..stored(&b, "party") };
            b.vault.propose_update(&Item::Event(e)).unwrap();
            a.sync_reaching(&w, NOW, PRIVATE_ONLY);
            for round in 0..3 {
                let r = if computer {
                    held_up(&mut b, &mut w.google(), usize::MAX).unwrap()
                } else {
                    sync_waiting(&mut b, &mut w.google(), "party")
                };
                assert!(!at_work().contains(DETAILS[2]), "{case}, round {round}: {}", at_work());
                assert!(note || !at_work().contains(DETAILS[0]), "{case}, round {round}");
                assert!(!live(&w, Cal::Primary(Account::WORK)).is_empty(), "{case}, round {round}: busy");
                assert!(round < 1 || r.owned_written + r.owned_deleted == 0, "{case}, round {round}: at rest {r:?}");
                a.sync_reaching(&w, NOW, PRIVATE_ONLY);
            }
        }
    }
}

/// A calendar that refuses everything.
struct Refusing(MockGoogle, Cal);

impl Refusing {
    fn ask(&self, cal: Cal) -> Answer<()> {
        if cal == self.1 { Err(ApiError::Refused("403".into())) } else { Ok(()) }
    }
}

impl CalendarApi for Refusing {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        self.ask(cal)?;
        self.0.list(cal, token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.ask(cal)?;
        self.0.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.ask(cal)?;
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.ask(cal)?;
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.ask(cal)?;
        self.0.delete(cal, id, etag)
    }
}

/// A group whose calendar refuses holds up only its own event: another one that was hidden
/// goes all the same.
#[test]
fn a_calendar_that_refuses_keeps_nothing_else_readable() {
    for computer in [false, true] {
        let w = World::new("withdrawn-refused");
        let mut b = w.device("b");
        let group = Account::new("family").unwrap();
        b.vault.update_account(group, Some("Family"), None).unwrap();
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let sealed = kaboome_core::group::seal_key(&AwsLc, &b.keys, &b.ivs, group, &key).unwrap();
        b.vault.set_group_key(group, Some(sealed)).unwrap();
        let reach = [Account::PRIVATE, Account::WORK, group];
        b.add(Item::Event(also_at_work()));
        // Before and after the other one in the order they are gone through.
        for uid in ["a-shared", "z-shared"] {
            let Item::Event(e) = event(uid) else { unreachable!() };
            b.add(Item::Event(Event { account: group, encrypt: false, ..e }));
        }
        b.sync_reaching(&w, NOW, &reach);
        let at_work = || format!("{:?}", live(&w, Cal::Primary(Account::WORK)));
        assert!(at_work().contains(DETAILS[0]));
        hide_it(&mut b);
        for uid in ["a-shared", "z-shared"] {
            let e = Event { encrypt: true, ..stored(&b, uid) };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
        }
        let mut api = Refusing(w.google(), Cal::Primary(group));
        let mut report = Report::default();
        report.protected.insert("party".into());
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        if computer {
            s.push_taken_back(ts(NOW), &mut report).unwrap();
        } else {
            s.pull(&mut report).unwrap();
            s.push(ts(NOW), &mut report).unwrap();
        }
        assert!(DETAILS.iter().all(|d| !at_work().contains(d)), "computer: {computer}: {}", at_work());
    }
}
