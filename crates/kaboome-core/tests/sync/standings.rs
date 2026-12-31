//! Standing meetings through the sync: one sender, and what guests and calendars get.

use super::*;
use kaboome_core::standing::{Best, Fate, Guest, Hours, Reply, Terms, Why};

const TITLE: &str = "One-on-one Zanzibar";

fn terms(account: Account) -> Terms {
    let guest = |address: &str, optional| Guest { address: address.into(), name: String::new(), optional };
    let mut t = Terms {
        title: TITLE.into(),
        guests: vec![guest("kim@x.org", false), guest("lou@y.de", true)],
        account,
        minutes: 30,
        every: 1,
        first: "2026-11-16".parse().unwrap(),
        best: Best { day: 1, at: 14 * 60 },
        allowed: [0, 1, 3, 4].map(|day| Hours { day, from: 9 * 60, to: 16 * 60 }).into(),
        priority: 0,
        timezone: "Europe/Berlin".into(),
        paused: false,
        confirmed: None,
    };
    t.confirmed = Some(t.to_confirm());
    t
}

const BEST: &str = "2026-11-17T14:00:00";
const SECOND: &str = "2026-11-17T13:30:00";

fn meeting(d: &Device) -> Option<Event> {
    d.vault.snapshot().unwrap().into_values().find_map(|i| match i {
        Item::Event(e) if e.summary == TITLE => Some(e),
        _ => None,
    })
}

fn fate(d: &Device) -> Fate {
    d.vault.standing_weeks().unwrap()[0].week.fate
}

fn says(w: &World, account: Account, who: &str, what: &str) {
    let id = invitation(w, account).expect("sent").id;
    w.google().answer(Cal::Primary(account), &id, who, what).unwrap();
}

/// Everybody syncs until nothing should move any more.
fn settle(w: &World, devices: &mut [&mut Device]) {
    for _ in 0..3 {
        for d in devices.iter_mut() {
            let r = d.sync(w, NOW);
            assert!(r.skipped.is_empty(), "{r:?}");
        }
    }
}

#[test]
fn two_devices_send_one_invitation() {
    let w = World::new("standing-one");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    a.sync(&w, NOW);
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite"]);
    for d in [&a, &b] {
        let e = meeting(d).expect("placed");
        assert_eq!((e.start, e.end), (ts(BEST), ts("2026-11-17T14:30:00")));
        assert_eq!(d.vault.standing_weeks().unwrap().len(), 1);
        assert!(d.vault.standing_weeks().unwrap()[0].week.done);
    }
    let before = w.google().events(Cal::Data);
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(w.google().events(Cal::Data), before, "nothing is written again");
}

#[test]
fn devices_that_sync_at_the_same_moment_send_one_invitation() {
    let w = World::new("standing-race");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    // Both know the terms, neither has placed anything.
    let far = "2026-10-01T08:00:00";
    a.sync(&w, far);
    b.sync(&w, far);
    assert_eq!(mails(&w).len(), 0, "too early");
    for d in [&mut a, &mut b] {
        half_sync(d, &mut w.google(), &mut Report::default(), false);
    }
    for d in [&mut a, &mut b] {
        half_sync(d, &mut w.google(), &mut Report::default(), true);
    }
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite"]);
    // The same with a refusal both have read.
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    for d in [&mut a, &mut b] {
        half_sync(d, &mut w.google(), &mut Report::default(), false);
    }
    for d in [&mut a, &mut b] {
        half_sync(d, &mut w.google(), &mut Report::default(), true);
    }
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(meeting(&a), meeting(&b));
}

#[test]
fn a_refusal_brings_one_new_time() {
    let w = World::new("standing-no");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    // Who need not come changes nothing.
    says(&w, Account::WORK, "lou@y.de", "DECLINED");
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite"]);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(meeting(&a).unwrap().start, ts(SECOND));
    let sent = invitation(&w, Account::WORK).unwrap();
    assert_eq!(sent.start, ts(SECOND));
    assert!(sent.attendees.iter().all(|g| g.status != "DECLINED"), "asked anew: {:?}", sent.attendees);
    // The next "no" is about the new time.
    says(&w, Account::WORK, "kim@x.org", "ACCEPTED");
    settle(&w, &mut [&mut a, &mut b]);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite", "update", "update"]);
}

#[test]
fn what_the_user_accepts_wins_and_an_open_invitation_does_not() {
    let w = World::new("standing-yes");
    let mut a = w.device("a");
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a]);
    w.invite_as_guest(Account::PRIVATE, "board01", "Board", BEST, "2026-11-17T15:00:00");
    settle(&w, &mut [&mut a]);
    assert_eq!(meeting(&a).unwrap().start, ts(BEST), "not answered yet");
    let cal = Cal::Primary(Account::PRIVATE);
    let cur = w.google().get(cal, "board01").unwrap();
    w.google().update(cal, &RemoteEvent { accepted: true, ..cur.clone() }, &cur.etag).unwrap();
    settle(&w, &mut [&mut a]);
    assert_eq!(meeting(&a).unwrap().start, ts(SECOND));
    assert_eq!(mails(&w), ["invite", "update"]);
}

#[test]
fn a_week_without_a_free_slot_is_left_out_and_said_once() {
    let w = World::new("standing-full");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let mut t = terms(Account::WORK);
    t.allowed = vec![Hours { day: 1, from: 14 * 60, to: 14 * 60 + 30 }];
    t.confirmed = Some(t.to_confirm());
    a.vault.save_standing(None, &t).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite", "cancel"]);
    assert!(meeting(&a).is_none() && meeting(&b).is_none());
    for d in [&a, &b] {
        assert_eq!(fate(d), Fate::Skipped(Why::NoSlot));
    }
    let week = b.vault.standing_weeks().unwrap().remove(0);
    assert!(!week.week.told);
    b.vault.answer_standing(&week.event, Reply::Told, ts(NOW)).unwrap();
    settle(&w, &mut [&mut b, &mut a]);
    assert!(a.vault.standing_weeks().unwrap()[0].week.told, "seen on one device is seen on all");
    assert_eq!(mails(&w).len(), 2);
}

#[test]
fn deleting_or_moving_a_meeting_is_the_users_word() {
    let w = World::new("standing-user");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    let uid = meeting(&b).unwrap().uid;
    b.edit(&format!("calendars/work/{uid}.ics"), |t| {
        let moved = t.replace("20261117T130000Z", "20261119T090000Z").replace("20261117T133000Z", "20261119T093000Z");
        assert_ne!(moved, t);
        moved
    });
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite", "update"]);
    assert_eq!(fate(&a), Fate::Placed(ts("2026-11-19T10:00:00")));
    cancel_at_provider(&w, Account::WORK);
    let r = a.sync(&w, NOW);
    assert_eq!(r.skipped.len(), 1, "says that the invitation is gone: {r:?}");
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(fate(&b), Fate::Skipped(Why::Removed));
    assert_eq!(mails(&w), ["invite", "update"], "not placed again");
}

#[test]
fn ending_it_cancels_what_is_still_to_come() {
    let w = World::new("standing-end");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let uid = a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    b.vault.end_standing(&uid).unwrap();
    settle(&w, &mut [&mut b, &mut a]);
    assert_eq!(mails(&w), ["invite", "cancel"]);
    assert!(meeting(&a).is_none() && meeting(&b).is_none());
}

#[test]
fn nothing_is_sent_without_the_users_confirmation() {
    let w = World::new("standing-ask");
    let mut a = w.device("a");
    let mut t = terms(Account::WORK);
    t.guests.push(Guest { address: "new@z.org".into(), name: String::new(), optional: true });
    a.vault.save_standing(None, &t).unwrap();
    settle(&w, &mut [&mut a]);
    assert_eq!(mails(&w).len(), 0);
    assert!(meeting(&a).is_none());
}

#[test]
fn only_the_invitation_shows_title_and_guests() {
    for account in ALL {
        let w = World::new("standing-plain");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.vault.save_standing(None, &terms(account)).unwrap();
        settle(&w, &mut [&mut a, &mut b]);
        says(&w, account, "kim@x.org", "DECLINED");
        settle(&w, &mut [&mut a, &mut b]);
        for cal in ALL_CALS {
            for e in w.google().events(cal) {
                let text = format!("{e:?}");
                let sent = cal == Cal::Primary(account) && e.marker() == Some("invite");
                assert_eq!(text.contains("Zanzibar"), sent, "{cal:?} {:?}", e.marker());
                assert_eq!(text.contains("kim@x.org"), sent, "{cal:?} {:?}", e.marker());
                for word in ["Europe/Berlin", "timezone", "best", "allowed", "refused", "Monday"] {
                    assert!(!text.contains(word), "{word} in {cal:?} {:?}", e.marker());
                }
            }
        }
    }
}

/// Like Outlook, where a second record with the same ID is not refused.
struct Loose(MockGoogle);

/// A provider that leaves the answers as they are when the time changes.
struct Stubborn(MockGoogle);

impl CalendarApi for Loose {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn unique_ids(&self, _cal: Cal) -> bool {
        false
    }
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
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.cancel(cal, id, etag)
    }
}

impl CalendarApi for Stubborn {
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
        self.0.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, etag: &str) -> Answer<RemoteEvent> {
        let was = self.0.get(cal, &ev.id)?.attendees;
        let mut ev = ev.clone();
        for a in &mut ev.attendees {
            if let Some(old) = was.iter().find(|o| o.address == a.address) {
                a.status.clone_from(&old.status);
            }
        }
        self.0.update(cal, &ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
    fn cancel(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.cancel(cal, id, etag)
    }
}

#[test]
fn at_outlook_the_record_is_read_back_before_anybody_is_invited() {
    let w = World::new("standing-loose");
    let mut a = w.device("a");
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    sync_with(&mut a, &mut Loose(w.google()));
    assert_eq!(mails(&w).len(), 0);
    for _ in 0..2 {
        sync_with(&mut a, &mut Loose(w.google()));
    }
    assert_eq!(mails(&w), ["invite"]);
}

#[test]
fn an_old_answer_reported_again_is_not_another_one() {
    let w = World::new("standing-stale");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let all = |a: &mut Device, b: &mut Device| {
        for _ in 0..3 {
            sync_with(a, &mut Stubborn(w.google()));
            sync_with(b, &mut Stubborn(w.google()));
        }
    };
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    all(&mut a, &mut b);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    all(&mut a, &mut b);
    assert_eq!(invitation(&w, Account::WORK).unwrap().attendees[0].status, "DECLINED", "still told");
    assert_eq!(mails(&w), ["invite", "update"]);
    // Once they have said yes to the new time, a "no" counts again.
    says(&w, Account::WORK, "kim@x.org", "ACCEPTED");
    all(&mut a, &mut b);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    all(&mut b, &mut a);
    assert_eq!(mails(&w), ["invite", "update", "update"]);
}

/// Not only for standing meetings: two devices send the same change of an invitation.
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
