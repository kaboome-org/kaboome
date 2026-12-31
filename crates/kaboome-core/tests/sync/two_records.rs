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
