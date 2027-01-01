//! Invitations sent from several devices of one person: no mail twice, none out of date.

use super::*;

/// Goes offline after so many writes.
pub struct Failing<T>(pub T, pub usize);

impl<T> Failing<T> {
    fn left(&mut self) -> Answer<()> {
        self.1 = self.1.checked_sub(1).ok_or_else(|| ApiError::Other("offline".into()))?;
        Ok(())
    }
}

impl<T: CalendarApi> CalendarApi for Failing<T> {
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
        self.left()?;
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        self.left()?;
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.left()?;
        self.0.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.left()?;
        self.0.cancel(cal, id, etag)
    }
}

pub fn says(w: &World, account: Account, who: &str, what: &str) {
    let id = invitation(w, account).expect("sent").id;
    w.google().answer(Cal::Primary(account), &id, who, what).unwrap();
}

/// Everybody syncs until nothing should move any more.
pub fn settle(w: &World, devices: &mut [&mut Device]) {
    for _ in 0..3 {
        for d in devices.iter_mut() {
            let r = d.sync(w, NOW);
            assert!(r.skipped.is_empty(), "{r:?}");
        }
    }
}

#[test]
fn the_same_change_from_two_devices_is_one_mail_and_keeps_the_answers() {
    let w = World::new("inv-same-change");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    settle(&w, &mut [&mut a, &mut b]);
    a.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Planning"));
    half_sync(&mut a, &mut w.google(), &mut Report::default(), false);
    half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Planning"));
    half_sync(&mut a, &mut w.google(), &mut Report::default(), true);
    says(&w, Account::WORK, "kim@x.org", "ACCEPTED");
    half_sync(&mut b, &mut w.google(), &mut Report::default(), true);
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(invitation(&w, Account::WORK).unwrap().attendees[0].status, "ACCEPTED");
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite", "update"]);
    // A change of its own over an answer it has not seen.
    half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
    says(&w, Account::WORK, "kim@x.org", "TENTATIVE");
    b.edit("calendars/work/x.ics", |t| t.replace("Planning", "Review"));
    half_sync(&mut b, &mut w.google(), &mut Report::default(), true);
    assert_eq!(invitation(&w, Account::WORK).unwrap().attendees[0].status, "TENTATIVE");
}

#[test]
fn a_deleted_event_does_not_come_back_for_an_answer() {
    // B sends first, A sends first, or B hears of the deletion with its next pull.
    for order in 0..3 {
        let w = World::new("inv-answer-deleted");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.add(Item::Event(open_event("x", Account::WORK)));
        settle(&w, &mut [&mut a, &mut b]);
        says(&w, Account::WORK, "kim@x.org", "ACCEPTED");
        half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
        fs::remove_file(a.file("calendars/work/x.ics")).unwrap();
        a.approve_all();
        let pushing = match order {
            0 => vec![&mut b, &mut a],
            1 => vec![&mut a, &mut b],
            _ => vec![&mut a],
        };
        for d in pushing {
            half_sync(d, &mut w.google(), &mut Report::default(), true);
        }
        settle(&w, &mut [&mut a, &mut b]);
        assert!(!a.vault.snapshot().unwrap().contains_key("x"), "{order}");
        assert!(!b.vault.snapshot().unwrap().contains_key("x"), "{order}");
        assert_eq!(mails(&w), ["invite", "cancel"]);
    }
}

#[test]
fn a_device_that_is_behind_does_not_send_the_old_version() {
    let w = World::new("inv-behind");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    // The connection is lost after the event, before the invitation.
    for writes in 1.. {
        let mut api = Failing(w.google(), writes);
        let mut s = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
        let _ = s.pull(&mut Report::default()).and_then(|()| s.push(ts(NOW), &mut Report::default()));
        if live(&w, Cal::Data).iter().any(|e| e.marker() == Some("record")) {
            break;
        }
    }
    assert!(mails(&w).is_empty());
    b.sync(&w, NOW);
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Planning"));
    b.sync(&w, NOW);
    half_sync(&mut a, &mut w.google(), &mut Report::default(), true);
    assert_eq!(invitation(&w, Account::WORK).unwrap().summary, "Planning");
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite", "update"]);
}

#[test]
fn an_edit_still_brings_a_deleted_event_back() {
    let w = World::new("inv-edit-deleted");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.add(Item::Event(open_event("x", Account::WORK)));
    settle(&w, &mut [&mut a, &mut b]);
    says(&w, Account::WORK, "kim@x.org", "ACCEPTED");
    half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
    b.edit("calendars/work/x.ics", |t| t.replace("Client workshop", "Planning"));
    fs::remove_file(a.file("calendars/work/x.ics")).unwrap();
    a.approve_all();
    half_sync(&mut a, &mut w.google(), &mut Report::default(), true);
    for _ in 0..3 {
        b.sync(&w, NOW);
        a.sync(&w, NOW);
    }
    assert_eq!(stored(&a, "x").summary, "Planning");
    assert_eq!(stored(&b, "x").summary, "Planning");
}

// ---- After the record of the event was damaged (#260) ---------------------------

const NOTE: &str = "Bring the slides";

fn guest(email: &str) -> Attendee {
    Attendee { address: format!("mailto:{email}"), ..Default::default() }
}

/// An invitation with details and two guests, sent and known on all three devices.
fn sent(name: &str) -> (World, [Device; 3]) {
    let w = World::new(name);
    let mut ds = ["a", "b", "c"].map(|n| w.device(n));
    let e = open_event("shop", Account::PRIVATE);
    let attendees = vec![guest("kim@x.org"), guest("lou@y.de")];
    let (description, location) = (NOTE.into(), "Room 1".into());
    ds[0].add(Item::Event(Event { description, location, attendees, invite: Invite::OpenDetails, ..e }));
    for d in &mut ds {
        d.sync(&w, NOW);
    }
    assert_eq!(w.google().notices().len(), 1);
    (w, ds)
}

fn change(d: &mut Device, f: impl FnOnce(&mut Event)) {
    let mut e = stored(d, "shop");
    f(&mut e);
    d.vault.save_user_item(&Item::Event(e), true).unwrap();
}

/// What the guests see: title, notes, place, start and who else is invited.
fn shown(w: &World) -> (String, String, String, Timestamp, usize) {
    let e = invitation(w, Account::PRIVATE).expect("sent");
    (e.summary, e.description, e.location, e.start, e.attendees.len())
}

/// A changes the invitation, then the record is damaged before the others have heard of it.
/// None of them, nor a new device, sends the guests the old version again.
#[test]
fn guests_do_not_get_an_old_version_after_the_record_was_damaged() {
    type Change = fn(&mut Event);
    let changes: [(&str, Change); 5] = [
        ("note", |e| e.description.clear()),
        ("only the title", |e| e.invite = Invite::Open),
        ("title", |e| e.summary = "Another title".into()),
        ("time", |e| e.end = ts("2026-11-04T14:00:00")),
        ("guest", |e| drop(e.attendees.pop())),
    ];
    for (what, f) in changes {
        for first in 0..3 {
            let case = format!("{what}, first: {first}");
            let (w, [mut a, mut b, mut c]) = sent("invited-old");
            change(&mut a, f);
            a.sync(&w, NOW);
            let after = shown(&w);
            assert_eq!(w.google().notices().len(), 2, "{case}");
            damage(&w, &record_id(&a, "shop"));
            let mut new = w.device("new");
            // Someone who has the item writes over the record; then the others hear of it.
            for d in match first {
                0 => [&mut b, &mut c, &mut new],
                1 => [&mut c, &mut new, &mut b],
                _ => [&mut new, &mut b, &mut c],
            } {
                d.sync(&w, NOW);
                assert_eq!(shown(&w), after, "{case}");
            }
            for _ in 0..3 {
                for d in [&mut a, &mut b, &mut new, &mut c] {
                    d.sync(&w, NOW);
                    assert_eq!(shown(&w), after, "{case}");
                }
            }
            assert_eq!(w.google().notices().len(), 2, "{case}: {:?}", w.google().notices());
            assert_eq!(stored(&a, "shop"), stored(&b, "shop"), "{case}");
            // Nothing is held for good, not even a change back to what it was.
            for note in ["New note", NOTE] {
                change(&mut b, |e| (e.description, e.invite) = (note.into(), Invite::OpenDetails));
                b.sync(&w, NOW);
                assert_eq!(shown(&w).1, note, "{case}");
            }
        }
    }
}

/// B has changed the time and not sent it yet: the guests get that, and only that.
#[test]
fn an_own_change_reaches_the_guests_without_the_old_note() {
    for later in [false, true] {
        let (w, [mut a, mut b, mut c]) = sent("invited-own");
        change(&mut a, |e| e.description.clear());
        a.sync(&w, NOW);
        damage(&w, &record_id(&a, "shop"));
        let start = ts("2026-11-04T12:30:00");
        if later {
            b.sync(&w, NOW);
        }
        change(&mut b, |e| e.start = start);
        b.sync(&w, NOW);
        for _ in 0..3 {
            for d in [&mut c, &mut b, &mut a] {
                d.sync(&w, NOW);
                let s = shown(&w);
                assert_eq!((s.1.as_str(), s.3), ("", start), "later: {later}");
            }
        }
        assert_eq!(w.google().notices().len(), 3, "later: {later}: {:?}", w.google().notices());
        // A change and the way back, also while A is still asleep.
        for title in ["Changed", "Client workshop"] {
            change(&mut b, |e| e.summary = title.into());
            b.sync(&w, NOW);
            assert_eq!(shown(&w).0, title, "later: {later}");
        }
    }
}

/// A sent the changed record but broke off before the invitation, then the record was
/// damaged. B knows the new version: the guests have to hear of it.
#[test]
fn a_change_the_guests_have_not_got_is_still_sent() {
    let (w, [mut a, mut b, _]) = sent("invited-behind");
    change(&mut a, |e| e.summary = "Another title".into());
    let mut api = Failing(w.google(), 1);
    let mut r = Report::default();
    let mut s = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
    s.pull(&mut r).unwrap();
    assert!(s.push(ts(NOW), &mut r).is_err());
    assert_eq!(shown(&w).0, "Client workshop");
    // B takes the record over, but does not get to the invitation either.
    let mut api = Failing(w.google(), 0);
    let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
    s.pull(&mut r).unwrap();
    assert!(s.push(ts(NOW), &mut r).is_err());
    assert_eq!(stored(&b, "shop").summary, "Another title");
    damage(&w, &record_id(&a, "shop"));
    b.sync(&w, NOW);
    assert_eq!(shown(&w).0, "Another title");
}

/// Three devices change a field each, in any order, and the record is damaged now and then:
/// no guest sees an older value again, and in the end the invitation is as the event.
#[test]
fn an_invitation_never_goes_back_however_often_the_record_is_damaged() {
    let runs = std::env::var("KB_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(4);
    let run = |seed: u64, damages: usize, long: bool| -> Result<(), String> {
        let mut rnd = damaged::random(seed);
        let (w, mut ds) = sent("invited-random");
        let mut last = [0u64; 3];
        let mut seen = [0u64; 3];
        let mut log = vec![];
        let mut at: Vec<u64> = (0..damages).map(|_| 2 + rnd(10)).collect();
        at.sort_unstable();
        // Title, note and place hold a number that rises.
        let number = |s: &str| s.split(' ').find_map(|n| n.parse().ok()).unwrap_or(0);
        let mut look = |w: &World, log: &Vec<String>| {
            let s = shown(w);
            for (n, now) in [&s.0, &s.1, &s.2].map(|t| number(t)).into_iter().enumerate() {
                if now < seen[n] {
                    return Err(format!("seed {seed}: part {n} back to {now} from {}: {}", seen[n], log.join(", ")));
                }
                seen[n] = now;
            }
            Ok(seen)
        };
        // A note so long that the record hardly has room for what is said about the damages.
        let size = if long { 29_000 } else { 1 };
        let note: String = (0..size).map(|_| char::from(b'a' + rnd(26) as u8)).collect();
        for d in &mut ds {
            change(d, |e| {
                (e.summary, e.description, e.location) = ("t 0".into(), format!("0 {note}"), "p 0".into());
            });
            d.sync(&w, NOW);
        }
        for n in 1..=16 {
            if at.contains(&n) {
                damage(&w, &record_id(&ds[0], "shop"));
                log.push("DAMAGE".to_owned());
            }
            let i = rnd(3) as usize;
            if rnd(2) == 0 {
                change(&mut ds[i], |e| match i {
                    0 => e.summary = format!("t {n}"),
                    1 => e.description = format!("{n} {note}"),
                    _ => e.location = format!("p {n}"),
                });
                last[i] = n;
                log.push(format!("edit {i}"));
            } else {
                ds[i].sync(&w, NOW);
                log.push(format!("sync {i}"));
                look(&w, &log)?;
            }
        }
        let mut now = [0; 3];
        let mut mails = 0;
        for _ in 0..5 {
            mails = w.google().notices().len();
            for d in &mut ds {
                d.sync(&w, NOW);
                now = look(&w, &log)?;
            }
        }
        if now != last || mails != w.google().notices().len() {
            return Err(format!("seed {seed}: {now:?}, not {last:?}, or not at rest: {}", log.join(", ")));
        }
        Ok(())
    };
    for damages in 1..=3 {
        // The first ones went wrong while only one version from before the damage was looked at.
        let known: &[u64] = [&[898, 972][..], &[], &[156, 261]][damages - 1];
        for long in [false, true] {
            let seeds = known.iter().copied().filter(|_| !long).chain(1..=runs);
            let failed: Vec<_> = seeds.filter_map(|s| run(s, damages, long).err()).collect();
            println!("{damages} damages, long {long}: {} of {runs}", failed.len());
            if std::env::var("KB_COUNT").is_err() {
                assert!(
                    failed.is_empty(),
                    "{damages} damages, long {long}, {} of {runs}:\n{}",
                    failed.len(),
                    failed.join("\n")
                );
            }
        }
    }
}

/// The values return to earlier ones, details are taken out and the invitation is switched to
/// "only the title" and back: once all have synced, the guests see what the event says.
#[test]
fn an_invitation_is_as_the_event_in_the_end_after_any_damage() {
    let runs = std::env::var("KB_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(5);
    for (damages, seed) in (1..=3).flat_map(|d| (1..=runs).map(move |s| (d, s))) {
        let mut rnd = damaged::random(seed);
        let (w, mut ds) = sent("invited-returns");
        let mut log = vec![];
        let at: Vec<u64> = (0..damages).map(|_| 2 + rnd(12)).collect();
        for n in 1..=18 {
            if at.contains(&n) {
                damage(&w, &record_id(&ds[0], "shop"));
                log.push("DAMAGE".to_owned());
            }
            let i = rnd(3) as usize;
            if rnd(2) == 1 {
                ds[i].sync(&w, NOW);
                log.push(format!("sync {i}"));
                continue;
            }
            let text = ["", "one", "two"][rnd(3) as usize];
            let mode = rnd(4) == 0;
            change(&mut ds[i], |e| match i {
                0 if mode && e.invite == Invite::Open => e.invite = Invite::OpenDetails,
                0 if mode => e.invite = Invite::Open,
                0 => e.description = text.into(),
                1 => e.summary = format!("Title {text}"),
                _ => e.location = text.into(),
            });
            log.push(format!("edit {i} {text:?} {mode}"));
        }
        for _ in 0..4 {
            for d in &mut ds {
                d.sync(&w, NOW);
            }
        }
        let mails = w.google().notices().len();
        for d in &mut ds {
            d.sync(&w, NOW);
        }
        let case = format!("{damages} damages, seed {seed}: {}", log.join(", "));
        assert_eq!(w.google().notices().len(), mails, "{case}");
        let (e, s) = (stored(&ds[0], "shop"), shown(&w));
        let details = e.invite == Invite::OpenDetails;
        let text = |t: &str| if details { t.to_owned() } else { String::new() };
        assert_eq!((s.0, s.1, s.2), (e.summary.clone(), text(&e.description), text(&e.location)), "{case}");
    }
}

/// From which version it was made is nobody's business but the user's.
#[test]
fn an_invitation_says_only_sealed_from_which_version_it_is() {
    let (w, [a, ..]) = sent("invited-sealed");
    let (_, clock) = a.vault.item_with_clock("shop").unwrap().unwrap();
    let e = invitation(&w, Account::PRIVATE).unwrap();
    let parts: Vec<_> = e.private.iter().filter(|(k, _)| k.starts_with("kbv")).collect();
    assert!(parts.len() > 1 && parts.iter().all(|(_, v)| v.len() <= 1000), "{parts:?}");
    assert!(parts[0].1.starts_with("kaboome:"), "{parts:?}");
    let device = clock.rsplit('.').next().unwrap();
    assert!(!format!("{e:?}").contains(device) && !format!("{e:?}").contains(&clock));
}

/// Somebody edits the event while the sync lists the first calendar.
struct Meanwhile(MockGoogle, Option<(Vault, fn(&mut Event))>);

impl CalendarApi for Meanwhile {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        if let Some((mut app, edit)) = self.1.take() {
            let Some(Item::Event(mut e)) = app.snapshot().unwrap().remove("shop") else { panic!() };
            edit(&mut e);
            app.save_user_item(&Item::Event(e), true).unwrap();
        }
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
}

/// A's new note is not known to B, as the record was damaged. What the user takes back on B
/// goes all the same, and at once: a part of it, or all by showing "only the title". Also if that
/// happens while B's sync runs.
#[test]
fn what_is_taken_back_goes_also_while_another_change_is_missing() {
    let taken: [(&str, fn(&mut Event)); 3] = [
        ("only the title", |e| e.invite = Invite::Open),
        ("neutral", |e| e.invite = Invite::Neutral),
        ("place", |e| e.location.clear()),
    ];
    for (what, take_back) in taken {
        for when in ["with the damage", "later", "while it fetches", "while it syncs"] {
            let case = format!("{what}, {when}");
            let (w, [mut a, mut b, mut c]) = sent("invited-back");
            // No note at first: for B the text does not change with "only the title".
            change(&mut a, |e| e.description.clear());
            for d in [&mut a, &mut b, &mut c] {
                d.sync(&w, NOW);
            }
            change(&mut a, |e| e.description = "A new note".into());
            a.sync(&w, NOW);
            damage(&w, &record_id(&a, "shop"));
            if when == "later" {
                b.sync(&w, NOW);
            }
            if when == "while it fetches" {
                // Another connection to the folder, as the app's, edits during the first listing.
                let app = Vault::open(&b.dir).unwrap();
                let mut api = Meanwhile(w.google(), Some((app, take_back)));
                let mut r = Report::default();
                let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
                s.pull(&mut r).unwrap();
                s.push(ts(NOW), &mut r).unwrap();
                assert!(api.1.is_none());
            } else if when == "while it syncs" {
                let (mut api, mut r) = (w.google(), Report::default());
                let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
                s.pull(&mut r).unwrap();
                let Some(Item::Event(mut e)) = s.vault.snapshot().unwrap().remove("shop") else { panic!() };
                take_back(&mut e);
                s.vault.save_user_item(&Item::Event(e), true).unwrap();
                s.push(ts(NOW), &mut r).unwrap();
            } else {
                change(&mut b, take_back);
                b.sync(&w, NOW);
            }
            // A's note stays if only the place was taken out.
            let note = what == "place";
            let hidden = |w: &World| {
                let s = shown(w);
                assert_eq!((s.1.contains("new note"), s.2.as_str()), (note, ""), "{case}: {s:?}");
            };
            hidden(&w);
            // Without A, which may never come back, and then with it.
            for d in 0..8 {
                [&mut c, &mut b][d % 2].sync(&w, NOW);
                hidden(&w);
            }
            for _ in 0..3 {
                for d in [&mut a, &mut b, &mut c] {
                    d.sync(&w, NOW);
                    hidden(&w);
                }
            }
            assert_eq!(stored(&a, "shop"), stored(&b, "shop"), "{case}");
        }
    }
}
