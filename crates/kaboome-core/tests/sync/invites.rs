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
    fn unique_ids(&self, cal: Cal) -> bool {
        self.0.unique_ids(cal)
    }
    fn remembers_deletions(&self, cal: Cal) -> bool {
        self.0.remembers_deletions(cal)
    }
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
