//! One event in two calendars: an edit brought it back at the old place while the device did
//! not reach the calendar it had been moved to (#274).

use super::*;

const PRIVATE: Account = Account::PRIVATE;
const WORK: Account = Account::WORK;

fn member(w: &World, name: &str, groups: &[Account], key: &MasterKeys) -> Device {
    let d = w.device(name);
    for g in groups {
        let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, *g, key).unwrap();
        d.vault.set_group_key(*g, Some(sealed)).unwrap();
    }
    d
}

/// Where a record lives: in a group's calendar, or in the data calendar.
fn home(account: Account, groups: &[Account]) -> Cal {
    if groups.contains(&account) { Cal::Primary(account) } else { Cal::Data }
}

fn records(w: &World, cals: [Cal; 2]) -> usize {
    let record = |e: &RemoteEvent| e.marker() == Some("record");
    cals.map(|c| live(w, c).iter().filter(|e| record(e)).count()).iter().sum()
}

/// B edits the event, A moves it, and B cannot reach the new calendar for one sync, so its edit
/// brings the event back at the old place. Once B reaches both, one record stays, the one that
/// was moved. B's edit is in it, or the sync names the event. After a deletion nothing is left,
/// not even for a new device.
#[test]
fn a_moved_event_brought_back_at_the_old_place_ends_as_one_record() {
    let mut wrong = Vec::new();
    // Not from a group to the data calendar: a sync that does not reach that one ends at once.
    for (from, to, groups) in
        [(PRIVATE, WORK, vec![WORK]), (PRIVATE, WORK, vec![PRIVATE, WORK]), (WORK, PRIVATE, vec![PRIVATE, WORK])]
    {
        for a_first in [false, true] {
            let case = format!("{from} to {to}, groups {groups:?}, A first: {a_first}");
            let w = World::new("two-records");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let [mut a, mut b] = ["a", "b"].map(|n| member(&w, n, &groups, &key));
            let cals = [from, to].map(|c| home(c, &groups));
            a.add(Item::Event(Event { account: from, encrypt: true, ..party() }));
            a.sync(&w, NOW);
            b.sync(&w, NOW);
            let e = Event { location: "Cellar".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            move_party(&mut a, &from.to_string(), &to.to_string());
            a.sync(&w, NOW);
            let mut away = Listing { google: w.google(), refuses: Some(cals[1]), expired: false, lists: 0 };
            let mut named = sync_with(&mut b, &mut away).skipped.iter().any(|s| s.contains("party"));
            drop(away);
            let mut last = 0;
            for _ in 0..4 {
                let order = if a_first { [&mut a, &mut b] } else { [&mut b, &mut a] };
                last = 0;
                for d in order {
                    let r = d.sync(&w, NOW);
                    named |= r.skipped.iter().any(|s| s.contains(DETAILS[0]));
                    last += r.pushed + r.deleted_remote;
                }
            }
            let (one, two) = (stored(&a, "party"), stored(&b, "party"));
            let mut say = |ok: bool, what: String| {
                if !ok {
                    wrong.push(format!("{case}: {what}"))
                }
            };
            say(records(&w, cals) == 1, format!("{} records", records(&w, cals)));
            say(one.account == to && two.account == to, format!("A sees it in {}, B in {}", one.account, two.account));
            say(one.location == two.location, "A and B differ".into());
            say(one.location == "Cellar" || named, "B's edit is lost, and nobody says so".into());
            say(last == 0, format!("{last} writes in the last round"));
            a.vault.delete_user_item("party").unwrap();
            for _ in 0..2 {
                a.sync(&w, NOW);
                b.sync(&w, NOW);
            }
            say(records(&w, cals) == 0, "a record is left after the deletion".into());
            let mut new = member(&w, "new", &groups, &key);
            new.sync(&w, NOW);
            say(!new.vault.snapshot().unwrap().contains_key("party"), "a new device gets it back".into());
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The provider, with the connection gone after `calls` calls. With `lost`, the last one went
/// through, and only its answer is missing. `only_deletes`: no deletion gets through at all.
struct Stops {
    google: MockGoogle,
    calls: usize,
    lost: bool,
    only_deletes: bool,
}

fn gone<T>() -> Answer<T> {
    Err(ApiError::Other("gone".into()))
}

impl Stops {
    fn call<T>(&mut self, f: impl FnOnce(&mut MockGoogle) -> Answer<T>) -> Answer<T> {
        if self.calls == 0 {
            return gone();
        }
        self.calls -= 1;
        let answer = f(&mut self.google);
        if self.calls == 0 && self.lost { gone() } else { answer }
    }
}

impl CalendarApi for Stops {
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        self.call(|g| g.list(cal, token))
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.call(|g| g.get(cal, id))
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        self.call(|g| g.insert(cal, ev))
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.call(|g| g.update(cal, ev, etag))
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        if self.only_deletes {
            return gone();
        }
        self.call(|g| g.delete(cal, id, etag))
    }
}

fn try_sync(d: &mut Device, api: &mut dyn CalendarApi) -> Result<Report, String> {
    let mut report = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    s.pull(&mut report).and_then(|()| s.push(ts(NOW), &mut report)).map_err(|e| e.to_string())?;
    Ok(report)
}

fn place(d: &mut Device, at: &str) {
    let e = Event { location: at.into(), ..stored(d, "party") };
    d.vault.save_user_item(&Item::Event(e), true).unwrap();
}

type Fields = std::collections::BTreeMap<String, ciborium::Value>;

/// Writes the record in `cal` anew, changed by `f`.
fn rewrite(w: &World, d: &Device, group: Option<&MasterKeys>, cal: Cal, f: impl FnOnce(&mut Fields)) {
    let group = group.map(|k| k.derive(&AwsLc).unwrap());
    let sealer =
        kaboome_core::crypto::Sealer { provider: &AwsLc, keys: group.as_ref().unwrap_or(&d.keys), ivs: &d.ivs };
    let mut ev = live(w, cal).into_iter().find(|e| e.marker() == Some("record")).expect("a record");
    let mut p: Fields =
        ciborium::from_reader(sealer.open("record", &ev.id, &ev.description).unwrap().as_slice()).unwrap();
    f(&mut p);
    let mut bytes = Vec::new();
    ciborium::into_writer(&p, &mut bytes).unwrap();
    ev.description = sealer.seal_compressed("record", &ev.id, &bytes).unwrap();
    let etag = ev.etag.clone();
    w.google().update(cal, &ev, &etag).unwrap();
}

/// The event is in the group (moved there by A) and in the data calendar (brought back by B's
/// edit, "Cellar"). A third device C knows it as it was before. Nobody has seen both yet.
fn two(w: &World, key: &MasterKeys) -> [Device; 3] {
    two_with(w, key, false)
}

/// With `shown`, A has opened the event for the group's provider after the move.
fn two_with(w: &World, key: &MasterKeys, shown: bool) -> [Device; 3] {
    let [mut a, mut b, mut c] = ["a", "b", "c"].map(|n| member(w, n, &[WORK], key));
    a.add(Item::Event(Event { encrypt: true, ..party() }));
    a.sync(w, NOW);
    b.sync(w, NOW);
    c.sync(w, NOW);
    place(&mut b, "Cellar");
    move_party(&mut a, "private", "work");
    if shown {
        let e = Event { encrypt: false, ..stored(&a, "party") };
        a.vault.save_user_item(&Item::Event(e), true).unwrap();
    }
    a.sync(w, NOW);
    let mut away = Listing { google: w.google(), refuses: Some(BOTH[1]), expired: false, lists: 0 };
    sync_with(&mut b, &mut away);
    assert_eq!(records(w, BOTH), 2);
    [a, b, c]
}

const BOTH: [Cal; 2] = [Cal::Data, Cal::Primary(WORK)];

/// Every device syncs until nothing happens any more. Then there is one record, in the group.
/// Returns whether a sync named the event.
fn at_rest(w: &World, devices: &mut [&mut Device], case: &str) -> bool {
    let mut named = false;
    let mut last = 1;
    for _ in 0..3 {
        last = 0;
        for d in devices.iter_mut() {
            let r = d.sync(w, NOW);
            named |= r.skipped.iter().any(|s| s.contains(DETAILS[0]));
            last += r.pushed + r.deleted_remote + r.received + r.merged;
            assert!(records(w, BOTH) > 0, "{case}: no record is left");
        }
    }
    assert_eq!(last, 0, "{case}: at rest");
    assert_eq!((records(w, BOTH), records(w, [BOTH[1]; 2])), (1, 2), "{case}: one record, in the group");
    for d in devices.iter() {
        assert_eq!(stored(d, "party").account, WORK, "{case}");
        assert_eq!(stored(d, "party").location, stored(devices[0], "party").location, "{case}");
    }
    named
}

/// The device that chooses loses the connection after any of its calls, with and without the
/// call having gone through. The next syncs finish it, and the edit is not lost.
#[test]
fn choosing_one_record_survives_a_break_after_any_call() {
    for (who, lost) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
        let mut calls = 1;
        loop {
            let case = format!("device {who}, answer lost: {lost}, calls: {calls}");
            let w = World::new("two-break");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let mut d = two(&w, &key);
            let mut api = Stops { google: w.google(), calls, lost, only_deletes: false };
            let tried = try_sync(&mut d[who], &mut api);
            let done = tried.is_ok() && api.calls > 0;
            drop(api);
            assert!(records(&w, BOTH) > 0, "{case}");
            let [a, b, c] = &mut d;
            // C has neither version both sides were made from in time: the edit may go, but named.
            let mut named = at_rest(&w, &mut [a, b, c], &case);
            named |= tried.is_ok_and(|r| r.skipped.iter().any(|s| s.contains(DETAILS[0])));
            assert!(stored(a, "party").location == "Cellar" || (who == 2 && named), "{case}");
            if done {
                break;
            }
            calls += 1;
        }
        assert!(calls > 5, "it was tried");
    }
}

/// A chose and wrote the winner, but could not delete the other record. The user takes the merged
/// text out, and then a device finds both that still has the version they were made from. The text
/// stays out: also if an older version dropped the note that it is in the winner already, and if
/// the winner was damaged before that device had seen it.
#[test]
fn a_text_taken_out_after_the_choice_does_not_come_back() {
    for what in ["", "note dropped", "damaged"] {
        let w = World::new("two-again");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b, mut c] = two(&w, &key);
        let stops = || Stops { google: w.google(), calls: 1000, lost: false, only_deletes: true };
        assert!(try_sync(&mut a, &mut stops()).is_err(), "the deletion does not get through");
        assert_eq!(records(&w, BOTH), 2);
        assert!(try_sync(&mut c, &mut stops()).is_err());
        assert_eq!(stored(&c, "party").location, "Cellar", "{what}");
        // As it was before B's edit: whoever compares with that version again takes the edit for new.
        place(&mut c, DETAILS[1]);
        // Its edit goes with the choice it has to make again.
        assert!(try_sync(&mut c, &mut stops()).is_err());
        assert_eq!(records(&w, BOTH), 2);
        match what {
            "note dropped" => rewrite(&w, &a, Some(&key), BOTH[1], |p| {
                assert!(p.contains_key("moved") && p.remove("merged").is_some());
            }),
            "damaged" => {
                let id = live(&w, BOTH[1]).into_iter().find(|e| e.marker() == Some("record")).unwrap().id;
                damage_in(&w, BOTH[1], &id);
            }
            _ => {}
        }
        b.sync(&w, NOW);
        let location = |d: &Device| stored(d, "party").location;
        if what != "damaged" {
            assert_eq!(location(&b), DETAILS[1], "{what}");
        }
        at_rest(&w, &mut [&mut b, &mut a, &mut c], what);
        assert_eq!(location(&b), DETAILS[1], "{what}");
    }
}

/// Older versions drop what they do not know. Whatever is missing in either record, one stays, the
/// devices agree, and the edit is in it or the sync names the event.
#[test]
fn a_record_that_says_less_still_ends_as_one() {
    let sets: [&[&str]; 4] = [&[], &["from"], &["back", "from"], &["seen"]];
    for in_data in [&sets[0], &sets[1], &sets[2]] {
        for in_group in [&[][..], &["seen"], &["moved"]] {
            for first in 0..3 {
                let case = format!("missing: {in_data:?} and {in_group:?}, first: {first}");
                let w = World::new("two-less");
                let key = MasterKeys::generate(&AwsLc).unwrap();
                let mut d = two(&w, &key);
                let drop = |p: &mut Fields, names: &[&str]| {
                    for n in names {
                        if *n == "seen" {
                            let Some(ciborium::Value::Map(m)) = p.get_mut("moved") else { panic!() };
                            m.retain(|(k, _)| k.as_text() != Some("seen"));
                        } else {
                            assert!(p.remove(*n).is_some(), "{n}");
                        }
                    }
                };
                rewrite(&w, &d[1], None, BOTH[0], |p| drop(p, in_data));
                rewrite(&w, &d[0], Some(&key), BOTH[1], |p| drop(p, in_group));
                d.rotate_left(first);
                let [a, b, c] = &mut d;
                let mut named = false;
                let mut last = 1;
                for _ in 0..5 {
                    last = 0;
                    for d in [&mut *a, &mut *b, &mut *c] {
                        let r = d.sync(&w, NOW);
                        named |= r.skipped.iter().any(|s| s.contains(DETAILS[0]));
                        last += r.pushed + r.deleted_remote + r.received + r.merged;
                        assert!(records(&w, BOTH) > 0, "{case}: none is left");
                    }
                }
                assert_eq!((last, records(&w, BOTH)), (0, 1), "{case}");
                let [x, y, z] = [&*a, b, c].map(|d| stored(d, "party"));
                assert!(x.location == y.location && y.location == z.location, "{case}");
                assert!(x.account == y.account && y.account == z.account, "{case}");
                assert!(x.location == "Cellar" || named, "{case}: the edit is lost without a word");
                a.vault.delete_user_item("party").unwrap();
                for d in [&mut *a, &mut *b, &mut *c] {
                    d.sync(&w, NOW);
                }
                assert_eq!(records(&w, BOTH), 0, "{case}");
            }
        }
    }
}

/// While A chooses, an older version changes both records, so that another device finds the
/// other one better and deletes the one A is about to keep. A record is left all the same.
#[test]
fn a_change_in_between_never_costs_both_records() {
    struct Meanwhile<'a>(MockGoogle, Option<Box<dyn FnOnce() -> MockGoogle + 'a>>);
    impl CalendarApi for Meanwhile<'_> {
        fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
            self.0.list(cal, token)
        }
        fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
            self.0.get(cal, id)
        }
        fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
            self.0.insert(cal, ev)
        }
        fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
            if ev.marker() == Some("record")
                && let Some(f) = self.1.take()
            {
                self.0 = f();
            }
            self.0.update(cal, ev, etag)
        }
        fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
            if let Some(f) = self.1.take() {
                self.0 = f();
            }
            self.0.delete(cal, id, etag)
        }
    }
    let w = World::new("two-meanwhile");
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let [mut a, mut b, mut c] = two(&w, &key);
    let keys = member(&w, "keys", &[WORK], &key);
    let between = || {
        let mut clock = String::new();
        rewrite(&w, &keys, Some(&key), BOTH[1], |p| {
            p.remove("moved");
            clock = p["hlc"].as_text().unwrap().to_owned();
        });
        // Only the other one changes hands: the version A is about to delete stays as it is.
        c.sync(&w, NOW);
        w.google()
    };
    let mut api = Meanwhile(w.google(), Some(Box::new(between)));
    let _ = try_sync(&mut a, &mut api);
    drop(api);
    assert!(records(&w, BOTH) > 0, "one is left");
    at_rest(&w, &mut [&mut a, &mut b, &mut c], "");
}

/// The winner is written also if nothing in it changes: its new etag is what stops another device
/// that wanted to delete it.
#[test]
fn the_record_that_stays_is_always_written() {
    let w = World::new("two-written");
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let [mut a, _, mut c] = two(&w, &key);
    let stops = || Stops { google: w.google(), calls: 1000, lost: false, only_deletes: true };
    let state = || live(&w, BOTH[1]).into_iter().find(|e| e.marker() == Some("record")).unwrap().etag;
    let mut etags = vec![state()];
    for d in [&mut a, &mut c] {
        assert!(try_sync(d, &mut stops()).is_err());
        etags.push(state());
    }
    assert!(etags[0] != etags[1] && etags[1] != etags[2], "{etags:?}");
}

/// C still knows the event at the old place and has an edit of its own that was never sent, or
/// has moved the event itself. Nothing of that is lost.
#[test]
fn an_edit_not_sent_yet_goes_into_the_record_that_stays() {
    for first in 0..3 {
        let w = World::new("two-unsent");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let mut d = two(&w, &key);
        let e = Event { description: "Bring candles".into(), ..stored(&d[2], "party") };
        d[2].vault.save_user_item(&Item::Event(e), true).unwrap();
        d.rotate_left(first);
        let [x, y, z] = &mut d;
        let named = at_rest(&w, &mut [x, y, z], &format!("first: {first}"));
        for d in &d {
            let e = stored(d, "party");
            assert_eq!(e.description, "Bring candles", "first: {first}");
            assert!(e.location == "Cellar" || named, "first: {first}");
        }
    }
}

/// A shows the details in the group after the move, and B's record does not. If the version both
/// were made from is known, that was A's decision and counts. If not, nobody can tell which of
/// the two took them back: no calendar shows them, and the sync says so.
#[test]
fn details_show_only_if_that_was_surely_meant() {
    for known in [true, false] {
        for first in 0..3 {
            let case = format!("base known: {known}, first: {first}");
            let w = World::new("two-hidden");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let mut d = two_with(&w, &key, true);
            if !known {
                rewrite(&w, &d[1], None, BOTH[0], |p| assert!(p.remove("from").is_some()));
            }
            // C never had the chance to keep that version.
            let known = known && first != 2;
            d.rotate_left(first);
            let [x, y, z] = &mut d;
            let named = at_rest(&w, &mut [x, y, z], &case);
            let text = ALL_CALS.map(|cal| format!("{:?}", live(&w, cal))).concat();
            assert_eq!(DETAILS.iter().any(|t| text.contains(t)), known, "{case}");
            assert_eq!((stored(&d[0], "party").encrypt, named), (!known, !known), "{case}");
        }
    }
}

/// Refuses some calendars.
struct Without(MockGoogle, Vec<Cal>);

impl CalendarApi for Without {
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        if self.1.contains(&cal) { Err(ApiError::Refused("403".into())) } else { self.0.list(cal, token) }
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        if self.1.contains(&cal) { Err(ApiError::Refused("403".into())) } else { self.0.get(cal, id) }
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

/// A moved the event to one group, B brought it back and moved it to another, and C brought it back
/// once more. In whatever order they hear of that, the last move stays, in all calendars together.
#[test]
fn an_event_in_three_calendars_ends_as_one_record() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let w = World::new("three-records");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let mut family = Account::PRIVATE;
        let mut d = ["a", "b", "c"].map(|n| {
            let d = w.device(n);
            family = d.vault.add_account("Family", kaboome_core::accounts::Provider::Google).unwrap();
            for g in [WORK, family] {
                let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, g, &key).unwrap();
                d.vault.set_group_key(g, Some(sealed)).unwrap();
            }
            d
        });
        let cals = [Cal::Data, Cal::Primary(WORK), Cal::Primary(family)];
        let count = |w: &World| cals.map(|c| records(w, [c; 2]) / 2);
        let [a, b, c] = &mut d;
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        for d in [&mut *a, &mut *b, &mut *c] {
            d.sync(&w, NOW);
        }
        place(b, "Cellar");
        place(c, "Attic");
        move_party(a, "private", "work");
        a.sync(&w, NOW);
        try_sync(b, &mut Without(w.google(), vec![cals[1]])).unwrap();
        move_party(b, "private", family.as_str());
        try_sync(b, &mut Without(w.google(), vec![cals[1]])).unwrap();
        try_sync(c, &mut Without(w.google(), vec![cals[1], cals[2]])).unwrap();
        assert_eq!(count(&w), [1, 1, 1]);
        let mut last = 1;
        for _ in 0..5 {
            last = 0;
            for i in order {
                let r = try_sync(&mut d[i], &mut w.google()).unwrap();
                last += r.pushed + r.deleted_remote + r.received + r.merged;
                assert!(count(&w).iter().sum::<usize>() > 0, "{order:?}: none is left");
            }
        }
        assert_eq!((last, count(&w)), (0, [0, 0, 1]), "{order:?}");
        let seen = d.iter().map(|d| stored(d, "party")).map(|e| (e.account, e.location)).collect::<BTreeSet<_>>();
        assert_eq!(seen.len(), 1, "{order:?}: {seen:?}");
    }
}

/// A guest sees the record that stays and leaves both alone: only the host's devices decide.
#[test]
fn a_guest_deletes_neither_of_two_records() {
    let w = World::new("two-guest");
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let both = [Cal::Primary(PRIVATE), Cal::Primary(WORK)];
    let [mut a, mut b, mut guest] = ["a", "b", "guest"].map(|n| member(&w, n, &[PRIVATE, WORK], &key));
    a.add(Item::Event(Event { encrypt: true, ..party() }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    guest.sync(&w, NOW);
    guest.vault.delete_user_item("party").unwrap();
    place(&mut b, "Cellar");
    move_party(&mut a, "private", "work");
    a.sync(&w, NOW);
    try_sync(&mut b, &mut Without(w.google(), vec![both[1]])).unwrap();
    let me = guest.vault.member().unwrap().unwrap();
    for cal in both {
        rewrite(&w, &a, Some(&key), cal, |p| {
            let text = |n: &str| p[n].as_text().unwrap().to_owned();
            let tz = guest.vault.tz();
            let Item::Event(mut e) = Item::from_ics(&text("ics"), &text("path"), tz).unwrap() else { panic!() };
            e.host = Some("somebody-else".into());
            e.attendees = vec![Attendee { address: "mailto:sam@y.org".into(), tag: me.clone(), ..Default::default() }];
            p.insert("ics".into(), ciborium::Value::Text(Item::Event(e).to_ics(tz)));
        });
    }
    let state = || both.map(|c| live(&w, c).into_iter().find(|e| e.marker() == Some("record")).map(|e| e.etag));
    let before = state();
    let mut new = member(&w, "new", &[PRIVATE, WORK], &key);
    for d in [&mut new, &mut guest] {
        for _ in 0..3 {
            d.sync(&w, NOW);
            assert_eq!(state(), before);
        }
        assert_eq!(stored(d, "party").account, WORK);
    }
}

/// The user deletes the event while there are two records of it. If the other one says nothing new,
/// both go; an edit made there beats the deletion.
#[test]
fn a_deletion_reaches_both_records() {
    for edited in [false, true] {
        let w = World::new("two-deleted");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b, mut c] = two(&w, &key);
        if !edited {
            let mut group = None;
            rewrite(&w, &a, Some(&key), BOTH[1], |p| group = Some(p["ics"].clone()));
            // The same in both, but for the calendar.
            rewrite(&w, &a, None, BOTH[0], |p| {
                let ics = p["ics"].as_text().unwrap().replace("Cellar", DETAILS[1]);
                p.insert("ics".into(), ciborium::Value::Text(ics));
            });
        }
        a.vault.delete_user_item("party").unwrap();
        for _ in 0..3 {
            for d in [&mut a, &mut b, &mut c] {
                d.sync(&w, NOW);
            }
        }
        assert_eq!(records(&w, BOTH), usize::from(edited), "edited: {edited}");
        assert_eq!(a.vault.snapshot().unwrap().contains_key("party"), edited);
    }
}

/// B hears of the deletion at the old place, and the connection breaks off before it hears of the
/// new one. Its edit is still merged with the move (#242).
#[test]
fn an_edit_survives_a_sync_that_breaks_off_in_the_middle_of_a_move() {
    let w = World::new("two-between");
    let key = MasterKeys::generate(&AwsLc).unwrap();
    let [mut a, mut b] = ["a", "b"].map(|n| member(&w, n, &[WORK], &key));
    a.add(Item::Event(Event { encrypt: true, ..party() }));
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    place(&mut b, "Cellar");
    let e = Event { description: "Bring candles".into(), ..stored(&a, "party") };
    a.vault.save_user_item(&Item::Event(e), true).unwrap();
    a.sync(&w, NOW);
    b.vault.reset_sync_tokens().unwrap();
    b.sync(&w, NOW);
    a.sync(&w, NOW);
    let e = Event { description: "Bring wine".into(), ..stored(&b, "party") };
    b.vault.save_user_item(&Item::Event(e), true).unwrap();
    move_party(&mut a, "private", "work");
    place(&mut a, "Attic");
    a.sync(&w, NOW);
    let mut api = Stops { google: w.google(), calls: 1, lost: false, only_deletes: false };
    assert!(try_sync(&mut b, &mut api).is_err());
    for _ in 0..2 {
        b.sync(&w, NOW);
        a.sync(&w, NOW);
    }
    for d in [&a, &b] {
        let e = stored(d, "party");
        assert_eq!((e.location.as_str(), e.description.as_str(), e.account), ("Attic", "Bring wine", WORK));
    }
    assert_eq!(records(&w, BOTH), 1);
}

/// The move can also come between B's pull and its push, and B can edit the event again before it
/// reaches the new calendar, with or without A having synced meanwhile. The edits are kept (#242).
#[test]
fn an_edit_is_kept_whenever_the_move_comes() {
    for (between, again, a_syncs) in
        [(false, true, false), (false, true, true), (true, false, false), (true, true, true)]
    {
        let case = format!("between: {between}, again: {again}, A syncs: {a_syncs}");
        let w = World::new("two-whenever");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|n| member(&w, n, &[WORK], &key));
        a.add(Item::Event(Event { encrypt: true, ..party() }));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        place(&mut b, "Cellar");
        let mut report = Report::default();
        if between {
            let mut api = Without(w.google(), vec![BOTH[1]]);
            let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
            s.pull(&mut report).unwrap();
        }
        move_party(&mut a, "private", "work");
        a.sync(&w, NOW);
        let mut api = Without(w.google(), vec![BOTH[1]]);
        if between {
            let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
            s.push(ts(NOW), &mut report).unwrap();
        } else {
            try_sync(&mut b, &mut api).unwrap();
        }
        assert_eq!(records(&w, BOTH), 2, "{case}");
        if again {
            let e = Event { description: "Bring candles".into(), ..stored(&b, "party") };
            b.vault.save_user_item(&Item::Event(e), true).unwrap();
            try_sync(&mut b, &mut Without(w.google(), vec![BOTH[1]])).unwrap();
        }
        if a_syncs {
            a.sync(&w, NOW);
        }
        let named = at_rest(&w, &mut [&mut b, &mut a], &case);
        let e = stored(&a, "party");
        assert_eq!((e.location.as_str(), named), ("Cellar", false), "{case}");
        assert_eq!(e.description == "Bring candles", again, "{case}");
    }
}
