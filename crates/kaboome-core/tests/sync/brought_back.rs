//! A record that was deleted and brought back by an edit says so (#274): whoever finds the
//! event in two calendars can tell it from one that was moved there.

use super::*;

const WORK: Cal = Cal::Primary(Account::WORK);

/// The one record in `cal`: whether it says that it was brought back, and whether it says
/// when it was moved. With `drop`, it is written again as by a version that knows neither.
fn noted(w: &World, d: &Device, group: Option<&MasterKeys>, cal: Cal, drop: bool) -> (bool, bool) {
    let group = group.map(|k| k.derive(&AwsLc).unwrap());
    let keys = group.as_ref().unwrap_or(&d.keys);
    let sealer = kaboome_core::crypto::Sealer { provider: &AwsLc, keys, ivs: &d.ivs };
    let mut records: Vec<_> = live(w, cal).into_iter().filter(|e| e.marker() == Some("record")).collect();
    assert_eq!(records.len(), 1, "one record in {cal:?}");
    let mut ev = records.remove(0);
    let bytes = sealer.open("record", &ev.id, &ev.description).unwrap();
    let mut p: std::collections::BTreeMap<String, ciborium::Value> = ciborium::from_reader(bytes.as_slice()).unwrap();
    let back = p.remove("back").map(|b| b.into_bool().unwrap());
    assert_ne!(back, Some(false), "left out then");
    let moved = p.remove("moved").is_some();
    if drop {
        let mut bytes = Vec::new();
        ciborium::into_writer(&p, &mut bytes).unwrap();
        ev.description = sealer.seal_compressed("record", &ev.id, &bytes).unwrap();
        let etag = ev.etag.clone();
        w.google().update(cal, &ev, &etag).unwrap();
    }
    (back.is_some(), moved)
}

fn with_group(w: &World, name: &str, key: &MasterKeys) -> Device {
    let d = w.device(name);
    let sealed = kaboome_core::group::seal_key(&AwsLc, &d.keys, &d.ivs, Account::WORK, key).unwrap();
    d.vault.set_group_key(Account::WORK, Some(sealed)).unwrap();
    d
}

fn edit(d: &mut Device, place: &str) {
    let e = Event { location: place.into(), ..stored(d, "party") };
    d.vault.save_user_item(&Item::Event(e), true).unwrap();
}

/// A deletes the event, B has edited it: B's edit brings it back. The record says so, every
/// later edit carries that on, and a move ends it.
#[test]
fn a_record_an_edit_brought_back_says_so_until_it_is_moved() {
    for (in_group, moved, between) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
        (true, true, false),
        (true, true, true),
    ] {
        let case = format!("in a group: {in_group}, moved before: {moved}, deleted between pull and push: {between}");
        let w = World::new("brought-back");
        let key = MasterKeys::generate(&AwsLc).unwrap();
        let [mut a, mut b] = ["a", "b"].map(|n| with_group(&w, n, &key));
        let account = if in_group && !moved { Account::WORK } else { Account::PRIVATE };
        a.add(Item::Event(Event { encrypt: true, account, ..party() }));
        a.sync(&w, NOW);
        if moved {
            move_party(&mut a, "private", "work");
            a.sync(&w, NOW);
        }
        b.sync(&w, NOW);
        let (cal, k) = if in_group { (WORK, Some(&key)) } else { (Cal::Data, None) };
        assert_eq!(noted(&w, &a, k, cal, false), (false, moved), "{case}");

        edit(&mut b, "Cellar");
        let mut report = Report::default();
        if between {
            half_sync(&mut b, &mut w.google(), &mut report, false);
        }
        a.vault.delete_user_item("party").unwrap();
        a.sync(&w, NOW);
        assert!(live(&w, cal).iter().all(|e| e.marker() != Some("record")), "{case}: deleted");
        if between {
            half_sync(&mut b, &mut w.google(), &mut report, true);
        } else {
            b.sync(&w, NOW);
        }
        assert_eq!(noted(&w, &b, k, cal, false), (true, moved), "{case}: brought back");

        // The others carry it on, also a new device.
        let mut c = with_group(&w, "c", &key);
        for (d, place) in [(&mut a, "Garden"), (&mut c, "Attic"), (&mut b, "Loft")] {
            d.sync(&w, NOW);
            edit(d, place);
            d.sync(&w, NOW);
            assert_eq!(noted(&w, d, k, cal, false), (true, moved), "{case}: {place}");
        }
        // An older version drops it. Whoever knew it writes it again with the next edit.
        noted(&w, &a, k, cal, true);
        a.sync(&w, NOW);
        assert_eq!(noted(&w, &a, k, cal, false), (false, false), "{case}: nothing is sent for that alone");
        edit(&mut a, "Hall");
        a.sync(&w, NOW);
        assert_eq!(noted(&w, &a, k, cal, false), (true, moved), "{case}: known here");

        // Moved away, and later to the place where it was deleted and brought back.
        let (here, there) = if in_group { ("work", "private") } else { ("private", "work") };
        let (to, to_key) = if in_group { (Cal::Data, None) } else { (WORK, Some(&key)) };
        for d in [&mut b, &mut c] {
            d.sync(&w, NOW);
        }
        move_party(&mut c, here, there);
        c.sync(&w, NOW);
        assert_eq!(noted(&w, &c, to_key, to, false), (false, true), "{case}: moved");
        b.sync(&w, NOW);
        move_party(&mut b, there, here);
        b.sync(&w, NOW);
        assert_eq!(noted(&w, &b, k, cal, false), (false, true), "{case}: moved back");
        for _ in 0..2 {
            for d in [&mut a, &mut b, &mut c] {
                d.sync(&w, NOW);
            }
        }
        for d in [&mut a, &mut b, &mut c] {
            edit(d, "Cinema");
            d.sync(&w, NOW);
            assert_eq!(noted(&w, d, k, cal, false), (false, true), "{case}: and stays so");
            let r = d.sync(&w, NOW);
            assert_eq!((r.pushed, r.received, r.merged), (0, 0, 0), "{case}: at rest");
        }
    }
}

/// The connection ends after so many writes, whether they went through or not.
struct Ends(MockGoogle, usize);

impl Ends {
    fn step(&mut self) -> Answer<()> {
        self.1 = self.1.checked_sub(1).ok_or_else(|| ApiError::Other("gone".into()))?;
        Ok(())
    }
}

impl CalendarApi for Ends {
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

/// A move back to a calendar the event was in before goes over what was deleted there, and
/// breaks off after any of its writes. The next sync finishes it. That brings nothing back.
#[test]
fn a_move_that_breaks_off_brings_nothing_back() {
    for listed_anew in [false, true] {
        for writes in 0..5 {
            let case = format!("listed anew: {listed_anew}, writes: {writes}");
            let w = World::new("broken-off-not-back");
            let key = MasterKeys::generate(&AwsLc).unwrap();
            let mut a = with_group(&w, "a", &key);
            a.add(Item::Event(Event { encrypt: true, account: Account::WORK, ..party() }));
            a.sync(&w, NOW);
            for (from, to) in [("work", "private"), ("private", "work")] {
                if to == "work" {
                    move_party(&mut a, from, to);
                    let mut api = Ends(w.google(), writes);
                    let (mut report, keys) = (Report::default(), &a.keys);
                    let mut s = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys, ivs: &a.ivs };
                    let done = s.pull(&mut report).and_then(|()| s.push(ts(NOW), &mut report));
                    assert!(done.is_ok() || writes < 4, "{case}: {done:?}");
                } else {
                    move_party(&mut a, from, to);
                    a.sync(&w, NOW);
                }
            }
            if listed_anew {
                a.vault.reset_sync_tokens().unwrap();
            }
            for _ in 0..2 {
                a.sync(&w, NOW);
                assert_eq!(noted(&w, &a, Some(&key), WORK, false), (false, true), "{case}");
            }
        }
    }
}
