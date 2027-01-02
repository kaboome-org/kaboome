//! Standing meetings through the sync: one sender, and what guests and calendars get.

use super::invites::{Failing, says, settle};
use super::*;
use kaboome_core::standing::{Best, Fate, Guest, Hours, Reason, Reply, Terms, WeekOf, Why};

const TITLE: &str = "One-on-one Zanzibar";

/// What a device that uses `account` for it confirms.
fn calendar(account: Account) -> String {
    kaboome_core::model::calendar_tag(&AwsLc, &format!("mock/{account}"))
}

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
    t.confirmed = Some(t.to_confirm(&calendar(account)));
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
    t.confirmed = Some(t.to_confirm(&calendar(Account::WORK)));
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
                // Long ones only: "best" turns up in sealed text (Base64) by chance.
                for word in ["Europe/Berlin", "2026-11-16", "timezone", "allowed", "refused"] {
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

fn try_sync(d: &mut Device, w: &World, now: Timestamp, writes: usize, pull: bool, push: bool) {
    let mut api = Failing(w.google(), writes);
    let mut report = Report::default();
    let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
    if pull && s.pull(&mut report).is_err() {
        return;
    }
    if push {
        let _ = s.push(now, &mut report);
    }
}

/// Whatever is interrupted wherever, and in whatever order the devices sync: one invitation,
/// one mail per move, and in the end everybody has the same.
#[test]
fn interrupted_and_interleaved_syncs_send_no_mail_too_many() {
    let from: u64 = std::env::var("KB_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let runs: u64 = std::env::var("KB_RUNS").ok().and_then(|s| s.parse().ok()).unwrap_or(12);
    for seed in from..from + runs {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % n
        };
        let w = World::new("standing-probe");
        let mut devices = [w.device("a"), w.device("b"), w.device("c")];
        // Every four weeks, so there is only one to look at.
        let mut t = terms(Account::WORK);
        t.every = 4;
        devices[0].vault.save_standing(None, &t).unwrap();
        // In every other run days go by, up to the meeting and beyond.
        let (mut now, slow) = (ts(NOW), seed % 2 == 0);
        let mut log = Vec::new();
        for n in 0..25 {
            let d = next(3) as usize;
            let act = next(9);
            let writes = next(7) as usize;
            if slow {
                now += SignedDuration::from_hours(next(36) as i64);
            }
            log.push((d, act, writes, now));
            if std::env::var("KB_TRACE").is_ok() {
                let i = invitation(&w, Account::WORK)
                    .map(|i| (i.start, i.attendees.iter().map(|g| g.status.clone()).collect::<Vec<_>>()));
                eprintln!("T {:?} {i:?}", mails(&w).len());
                for d in &devices {
                    let k = d.vault.standing_weeks().unwrap();
                    eprintln!(
                        "    ev {:?} week {:?}",
                        meeting(d).map(|e| (e.start, e.attendees[0].status.clone(), e.invite)),
                        k.first().map(|k| (k.week.turn, k.week.fate, k.week.done, &k.week.old_answers))
                    );
                }
                eprintln!("  -> {:?}", (d, act, writes));
            }
            match act {
                0 | 1 => try_sync(&mut devices[d], &w, now, writes, true, true),
                2 => try_sync(&mut devices[d], &w, now, usize::MAX, true, false),
                3 => try_sync(&mut devices[d], &w, now, usize::MAX, false, true),
                4 => {
                    if let Some(i) = invitation(&w, Account::WORK) {
                        let who = ["kim@x.org", "lou@y.de"][writes % 2];
                        let what = ["DECLINED", "ACCEPTED"][d % 2];
                        w.google().answer(Cal::Primary(Account::WORK), &i.id, who, what).unwrap();
                    }
                }
                // Something the user takes on, right where the meeting is.
                5 if writes < 3 => {
                    if let Some(i) = invitation(&w, Account::WORK) {
                        let ev = RemoteEvent::new(format!("clash{n:02}"), i.start, i.end);
                        w.google().insert(Cal::Primary(Account::PRIVATE), &ev).unwrap();
                    }
                }
                _ => try_sync(&mut devices[d], &w, now, usize::MAX, true, true),
            }
        }
        if std::env::var("KB_TRACE").is_ok() {
            eprintln!("settling");
        }
        for _ in 0..6 {
            devices.iter_mut().for_each(|d| try_sync(d, &w, now, usize::MAX, true, true));
        }
        let quiet = mails(&w);
        devices.iter_mut().for_each(|d| try_sync(d, &w, now, usize::MAX, true, true));
        let case = format!("seed {seed}: {log:?}\n{quiet:?}");
        assert_eq!(mails(&w), quiet, "{case}");
        let weeks: Vec<_> = devices.iter().map(|d| d.vault.standing_weeks().unwrap()).collect();
        assert!(weeks.iter().all(|x| *x == weeks[0] && x.len() <= 1), "{case}\n{weeks:#?}");
        let Some(WeekOf { week, .. }) = weeks[0].first() else {
            assert!(quiet.is_empty() && slow, "{case}");
            continue;
        };
        let count = |kind: &str| quiet.iter().filter(|m| *m == kind).count();
        let starts: Vec<_> = devices.iter().map(|d| meeting(d).map(|e| e.start)).collect();
        // Stopped half way and over before anybody synced again: that mail is not sent any more.
        let over = |at: Timestamp| at <= now;
        let missed =
            !week.done || week.from.iter().any(|at| over(*at)) || matches!(week.fate, Fate::Placed(at) if over(at));
        assert!(slow || !missed, "{case}\n{week:?}");
        assert!(count("invite") <= 1 && count("update") < week.turn as usize, "{case}\n{week:?}");
        // With knowledge of days ago a move that was sent can look unfinished, and does not count.
        if !slow {
            assert_eq!(count("update"), week.moves as usize, "{case}\n{week:?}");
        } else if !missed {
            assert!(count("update") >= week.moves.into(), "{case}\n{week:?}");
        }
        match week.fate {
            Fate::Placed(at) if !missed => {
                assert_eq!((count("invite"), count("cancel")), (1, 0), "{case}\n{week:?}");
                assert_eq!(starts, [Some(at); 3], "{case}");
                assert_eq!(invitation(&w, Account::WORK).unwrap().start, at, "{case}");
            }
            Fate::Placed(_) => {}
            Fate::Skipped(_) if !missed => {
                assert_eq!(count("cancel"), count("invite"), "{case}\n{week:?}");
                assert_eq!(starts, [None; 3], "{case}");
            }
            Fate::Skipped(_) => {}
        }
    }
}

#[test]
fn of_two_meetings_in_one_place_one_gives_way() {
    let w = World::new("standing-both");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let mut other = terms(Account::WORK);
    other.title = "Budget".into();
    other.confirmed = Some(other.to_confirm(&calendar(Account::WORK)));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    a.vault.save_standing(None, &other).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    let at = |d: &Device, title: &str| {
        let all = d.vault.snapshot().unwrap().into_values();
        all.filter_map(|i| if let Item::Event(e) = i { Some(e) } else { None }).find(|e| e.summary == title).unwrap()
    };
    let (one, two) = (at(&a, TITLE), at(&a, "Budget"));
    assert_ne!(one.start, two.start);
    // The user puts one where the other is.
    let utc = |t: Timestamp| t.strftime("%Y%m%dT%H%M%SZ").to_string();
    a.edit(&format!("calendars/work/{}.ics", two.uid), |t| {
        t.replace(&utc(two.end), "END")
            .replace(&utc(two.start), &utc(one.start))
            .replace("END:V", "\0")
            .replace(":END", &format!(":{}", utc(one.end)))
            .replace('\0', "END:V")
    });
    assert_eq!(at(&a, "Budget").start, one.start);
    // Two devices see it at the same moment.
    assert_eq!(at(&a, "Budget").start, at(&a, TITLE).start);
    a.sync_reaching(&w, NOW, PRIVATE_ONLY);
    let mut c = w.device("c");
    for push in [false, true] {
        for d in [&mut b, &mut c] {
            half_sync(d, &mut w.google(), &mut Report::default(), push);
        }
    }
    settle(&w, &mut [&mut a, &mut b, &mut c]);
    assert_ne!(at(&b, TITLE).start, at(&b, "Budget").start);
    assert_eq!(mails(&w), ["invite", "invite", "update", "update"], "the user's and one more");
}

#[test]
fn nothing_is_decided_while_a_change_waits_for_the_review() {
    let w = World::new("standing-review");
    let mut a = w.device("a");
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a]);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    let f = a.file(&format!("calendars/work/{}.ics", meeting(&a).unwrap().uid));
    let before = fs::read_to_string(&f).unwrap();
    fs::write(&f, before.replace(TITLE, "Renamed by a script")).unwrap();
    assert_eq!(a.vault.review().unwrap().len(), 1);
    try_sync(&mut a, &w, ts(NOW), usize::MAX, true, true);
    assert_eq!(mails(&w), ["invite"]);
    fs::write(&f, before).unwrap();
    settle(&w, &mut [&mut a]);
    assert_eq!(mails(&w), ["invite", "update"]);
}

#[test]
fn a_new_key_changes_nothing_for_the_guests() {
    let w = World::new("standing-key");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let uid = a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    let new = MasterKeys::from_recovery_code(&AwsLc, &w.recovery).unwrap().rotated(&AwsLc).unwrap();
    let rekey = |d: &mut Device| {
        let old = std::mem::replace(&mut d.keys, new.derive(&AwsLc).unwrap());
        Syncer { vault: &mut d.vault, api: &mut w.google(), provider: &AwsLc, keys: &d.keys, ivs: &d.ivs }
            .reseal_own(&old)
            .unwrap();
    };
    rekey(&mut b);
    b.sync(&w, NOW);
    let records = |marker: &str| live(&w, Cal::Data).into_iter().filter(|e| e.marker() == Some(marker)).collect();
    let [terms, weeks]: [Vec<RemoteEvent>; 2] = ["standing", "standing-week"].map(records);
    assert!(terms.len() == 1 && terms[0].description.contains(b.keys.key_id()), "sealed anew");
    assert!(weeks.len() == 1 && weeks[0].description.contains(b.keys.key_id()), "sealed anew");
    // One without it writes over nothing, whatever it wants to change.
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    a.vault.end_standing(&uid).unwrap();
    a.sync(&w, NOW);
    let now: [Vec<RemoteEvent>; 2] = ["standing", "standing-week"].map(records);
    assert_eq!(now, [terms, weeks]);
    assert_eq!(mails(&w), ["invite"]);
    let mut c = w.device("c");
    c.keys = new.derive(&AwsLc).unwrap();
    settle(&w, &mut [&mut c]);
    assert_eq!(mails(&w), ["invite", "update"], "one set up with it goes on");
    rekey(&mut a);
    a.sync(&w, NOW);
    b.sync(&w, NOW);
    settle(&w, &mut [&mut a, &mut b, &mut c]);
    assert_eq!(mails(&w), ["invite", "update", "cancel"], "ended on a meanwhile");
}

#[test]
fn damaged_or_deleted_records_are_written_again() {
    let w = World::new("standing-damaged");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    for gone in [false, true] {
        for marker in ["standing", "standing-week"] {
            let ev = live(&w, Cal::Data).into_iter().find(|e| e.marker() == Some(marker)).unwrap();
            if gone {
                w.google().delete(Cal::Data, &ev.id, &ev.etag).unwrap();
            } else {
                let bad = RemoteEvent { description: ev.description[..ev.description.len() / 2].into(), ..ev.clone() };
                w.google().update(Cal::Data, &bad, &ev.etag).unwrap();
            }
        }
        a.sync(&w, NOW);
        settle(&w, &mut [&mut a, &mut b]);
        assert_eq!(mails(&w), ["invite"], "gone: {gone}");
        assert_eq!(a.vault.standings().unwrap(), b.vault.standings().unwrap());
        // A device set up now still learns of both.
        let mut c = w.device(if gone { "c" } else { "d" });
        settle(&w, &mut [&mut c]);
        assert_eq!(c.vault.standings().unwrap(), a.vault.standings().unwrap());
        assert_eq!(c.vault.standing_weeks().unwrap(), a.vault.standing_weeks().unwrap());
    }
    assert_eq!(mails(&w), ["invite"]);
}

#[test]
fn only_a_device_that_reaches_the_calendar_decides() {
    let w = World::new("standing-reach");
    let (mut phone, mut desk) = (w.device("phone"), w.device("desk"));
    phone.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert!(meeting(&phone).is_none() && phone.vault.standing_weeks().unwrap().is_empty());
    desk.sync(&w, NOW);
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    assert_eq!(meeting(&phone).unwrap().start, ts(BEST));
    // What the user says on the phone reaches the guests by the other device.
    let event = meeting(&phone).unwrap().uid;
    phone.vault.answer_standing(&event, Reply::Skip, ts(NOW)).unwrap();
    phone.sync_reaching(&w, NOW, PRIVATE_ONLY);
    settle(&w, &mut [&mut desk]);
    assert_eq!(mails(&w), ["invite", "cancel"]);
    assert_eq!(fate(&desk), Fate::Skipped(Why::Asked));
}

/// Like `Loose`, and the second record of a week is really kept beside the first. Listings
/// bring both, over and over, in either order.
struct TwinWeeks<'a> {
    google: MockGoogle,
    twin: &'a std::cell::RefCell<Option<RemoteEvent>>,
    twin_first: bool,
}

impl CalendarApi for TwinWeeks<'_> {
    fn binding(&self, a: Account) -> Option<String> {
        self.google.binding(a)
    }
    fn unique_ids(&self, _cal: Cal) -> bool {
        false
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        let mut page = self.google.list(cal, token)?;
        if cal == Cal::Data
            && let Some(twin) = self.twin.borrow().clone()
        {
            page.events.retain(|e| e.id != twin.id);
            let first = self.google.get(cal, &twin.id)?;
            page.events.extend(if self.twin_first { [twin, first] } else { [first, twin] });
        }
        Ok(page)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        self.google.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Answer<RemoteEvent> {
        match self.google.insert(cal, ev) {
            Err(ApiError::Conflict) if ev.marker() == Some("standing-week") => {
                let twin = RemoteEvent { etag: "twin".into(), ..ev.clone() };
                assert!(self.twin.replace(Some(twin.clone())).is_none(), "one race only");
                Ok(twin)
            }
            other => other,
        }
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

#[test]
fn two_first_records_of_one_moment_at_outlook_are_one_invitation() {
    for (a_first, b_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let w = World::new("standing-twins");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
        let far = "2026-10-01T08:00:00";
        a.sync(&w, far);
        b.sync(&w, far);
        // B knows of something at the best time that A has not seen yet: another slot.
        half_sync(&mut a, &mut w.google(), &mut Report::default(), false);
        w.own_native(Account::PRIVATE, "clash", "Dentist", BEST, "2026-11-17T14:30:00");
        half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
        let twin = std::cell::RefCell::new(None);
        let api = |twin_first| TwinWeeks { google: w.google(), twin: &twin, twin_first };
        half_sync(&mut a, &mut api(false), &mut Report::default(), true);
        half_sync(&mut b, &mut api(false), &mut Report::default(), true);
        assert!(twin.borrow().is_some() && mails(&w).is_empty());
        for _ in 0..4 {
            sync_with(&mut a, &mut api(a_first));
            sync_with(&mut b, &mut api(b_first));
        }
        // At most one correction, if the earlier of the two was the one in the way.
        let sent = mails(&w);
        assert!(sent == ["invite"] || sent == ["invite", "update"], "{sent:?}");
        assert_eq!(meeting(&a).unwrap().start, ts(SECOND));
        assert_eq!(meeting(&a), meeting(&b));
        let quiet = w.google().events(Cal::Data);
        sync_with(&mut a, &mut api(a_first));
        sync_with(&mut b, &mut api(b_first));
        assert_eq!(mails(&w), sent);
        assert_eq!(w.google().events(Cal::Data), quiet, "no writing in turns");
    }
}

#[test]
fn an_old_no_does_not_count_where_the_user_moved_it() {
    let w = World::new("standing-hand");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let both = |a: &mut Device, b: &mut Device| {
        for _ in 0..3 {
            sync_with(a, &mut Stubborn(w.google()));
            sync_with(b, &mut Stubborn(w.google()));
        }
    };
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    both(&mut a, &mut b);
    let uid = meeting(&a).unwrap().uid;
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    // The user is faster than Kaboome.
    half_sync(&mut a, &mut w.google(), &mut Report::default(), false);
    a.edit(&format!("calendars/work/{uid}.ics"), |t| {
        t.replace("20261117T130000Z", "20261119T090000Z").replace("20261117T133000Z", "20261119T093000Z")
    });
    both(&mut a, &mut b);
    assert_eq!(meeting(&b).unwrap().start, ts("2026-11-19T10:00:00"), "it stays there");
    assert_eq!(mails(&w), ["invite", "update"]);
}

#[test]
fn nobody_is_invited_while_the_last_change_can_be_undone() {
    let w = World::new("standing-undo");
    let mut a = w.device("a");
    a.add(event("dentist"));
    a.sync(&w, NOW);
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    delete(&mut a, "dentist");
    a.sync(&w, WITHIN);
    assert!(meeting(&a).is_none() && a.vault.standing_weeks().unwrap().is_empty());
    a.sync(&w, AFTER);
    assert!(meeting(&a).is_some());
    assert_eq!(mails(&w), ["invite"]);
}

#[test]
fn a_meeting_a_newer_version_wrote_is_left_alone() {
    let w = World::new("standing-newer");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    settle(&w, &mut [&mut a, &mut b]);
    let uid = meeting(&a).unwrap().uid;
    write_record(&w, &a, &uid, &|ics| ics.replace("DTSTART:20261117T130000Z", "DTSTART:some time"));
    b.sync(&w, NOW);
    says(&w, Account::WORK, "kim@x.org", "DECLINED");
    let week = b.vault.standing_weeks().unwrap();
    b.sync(&w, NOW);
    assert_eq!(b.vault.standing_weeks().unwrap(), week);
    assert_eq!(mails(&w), ["invite"]);
}

#[test]
fn a_group_calendar_sends_nothing() {
    let shared_dir = World::new("standing-group");
    let shared = shared_dir.root.join("shared.cbor");
    let mut m = Member::new("alex3", "family");
    m.set_key(&MasterKeys::generate(&AwsLc).unwrap());
    m.device.vault.save_standing(None, &terms(m.local)).unwrap();
    for _ in 0..3 {
        m.sync(&shared, NOW);
    }
    assert!(meeting(&m.device).is_none());
    assert!(MockGoogle::open(&shared).unwrap().notices().is_empty());
}

#[test]
fn two_meetings_that_met_by_chance_do_not_both_move() {
    let w = World::new("standing-met");
    let (mut a, mut b) = (w.device("a"), w.device("b"));
    let mut other = terms(Account::WORK);
    other.title = "Budget".into();
    other.confirmed = Some(other.to_confirm(&calendar(Account::WORK)));
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    a.vault.save_standing(None, &other).unwrap();
    let far = "2026-10-01T08:00:00";
    a.sync(&w, far);
    b.sync(&w, far);
    // A claims and writes down the first one and stops. B, which has not seen its event, places the second
    // one there as well, and A goes on without having looked.
    half_sync(&mut b, &mut w.google(), &mut Report::default(), false);
    try_sync(&mut a, &w, ts(NOW), 2, true, true);
    half_sync(&mut b, &mut w.google(), &mut Report::default(), true);
    half_sync(&mut a, &mut w.google(), &mut Report::default(), true);
    let sent: Vec<_> =
        live(&w, Cal::Primary(Account::WORK)).into_iter().filter(|e| e.marker() == Some("invite")).collect();
    assert_eq!(sent.iter().map(|e| e.start).collect::<Vec<_>>(), [ts(BEST), ts(BEST)], "in one place");
    // Both devices see it at the same moment.
    for push in [false, true] {
        for d in [&mut a, &mut b] {
            half_sync(d, &mut w.google(), &mut Report::default(), push);
        }
    }
    settle(&w, &mut [&mut a, &mut b]);
    assert_eq!(mails(&w), ["invite", "invite", "update"]);
}

fn is_record(e: &RemoteEvent) -> bool {
    !e.cancelled && e.private.get("kb").is_some_and(|m| m == "record")
}

fn delete_meeting(d: &mut Device) {
    let uid = meeting(d).expect("placed").uid;
    fs::remove_file(d.file(&format!("calendars/work/{uid}.ics"))).unwrap();
    d.approve_all();
}

/// The device that sent the invitation stopped before it noted so, and the user deletes the
/// meeting. The record looks as if nobody had been invited yet.
#[test]
fn a_meeting_deleted_before_it_was_noted_as_sent_stays_deleted() {
    let mut seen = BTreeSet::new();
    for by in ["the sender", "another device", "a device that cannot decide"] {
        for writes in 0..10 {
            let w = World::new("standing-gone");
            let (mut a, mut b, mut c) = (w.device("a"), w.device("b"), w.device("c"));
            a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
            try_sync(&mut a, &w, ts(NOW), writes, true, true);
            let undone = |d: &Device| d.vault.standing_weeks().unwrap().first().is_some_and(|k| !k.week.done);
            match by {
                "the sender" => {
                    if meeting(&a).is_none() || !undone(&a) {
                        continue;
                    }
                    delete_meeting(&mut a);
                }
                _ => {
                    try_sync(&mut b, &w, ts(NOW), 0, true, false);
                    if meeting(&b).is_none() || !undone(&b) {
                        continue;
                    }
                    delete_meeting(&mut b);
                    if by == "another device" {
                        b.sync(&w, NOW);
                    } else {
                        let ev = w.google().events(Cal::Data).into_iter().find(is_record).expect("the event");
                        w.google().delete(Cal::Data, &ev.id, &ev.etag).unwrap();
                    }
                }
            }
            seen.insert(by);
            let sent = mails(&w).iter().filter(|m| *m == "invite").count();
            // Until it has synced, only the sender knows of the deletion.
            if by == "the sender" {
                a.sync(&w, NOW);
            }
            // A third device, which never saw the event, may be the first to look.
            settle(&w, &mut [&mut c, &mut a, &mut b]);
            for d in [&a, &b, &c] {
                assert_eq!(meeting(d), None, "{by}, {writes}");
                assert_eq!(fate(d), Fate::Skipped(Why::Removed), "{by}, {writes}");
            }
            assert_eq!(mails(&w).iter().filter(|m| *m == "invite").count(), sent, "{by}, {writes}: {:?}", mails(&w));
        }
    }
    assert_eq!(seen.len(), 3, "every way was tried: {seen:?}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Records {
    Readable,
    Damaged,
    /// A version up to 0.4.0 does not know them.
    Ignored,
}

/// How a device sees the records of standing meetings.
struct Sees<T>(T, Records);

impl<T> Sees<T> {
    fn seen(&self, mut ev: RemoteEvent) -> Option<RemoteEvent> {
        if self.1 != Records::Readable && ev.marker().is_some_and(|m| m.starts_with("standing")) {
            if self.1 == Records::Ignored {
                return None;
            }
            ev.description = "damaged".into();
        }
        Some(ev)
    }
}

impl<T: CalendarApi> CalendarApi for Sees<T> {
    fn binding(&self, a: Account) -> Option<String> {
        self.0.binding(a)
    }
    fn list(&mut self, cal: Cal, token: Option<&str>) -> Answer<Page> {
        let page = self.0.list(cal, token)?;
        let events = page.events.into_iter().filter_map(|e| self.seen(e)).collect();
        Ok(Page { events, ..page })
    }
    fn get(&mut self, cal: Cal, id: &str) -> Answer<RemoteEvent> {
        let ev = self.0.get(cal, id)?;
        self.seen(ev).ok_or(ApiError::NotFound)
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

/// "Work" is one calendar on A, where the user confirmed, and another one on B. Whichever
/// syncs first, also if A stops half way: title and guests only ever reach A's.
#[test]
fn only_the_confirmed_calendar_sends() {
    let sync = |d: &mut Device, w: &World, to: Account, now: &str, writes: usize, records: Records| {
        let mut api = Sees(Failing(Bound { google: w.google(), to }, writes), records);
        let mut report = Report::default();
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        let _ = s.pull(&mut report).and_then(|()| s.push(ts(now), &mut report));
    };
    let shown_in = |w: &World| -> Vec<Cal> {
        let all = [Account::PRIVATE, Account::WORK, office(), projects()].map(Cal::Primary);
        let shows = |c: &Cal| {
            let text = format!("{:?}", w.google().events(*c));
            [TITLE, "kim@x.org", "lou@y.de"].iter().any(|s| text.contains(s))
        };
        all.into_iter().chain([Cal::Data]).filter(shows).collect()
    };
    let (early, later) = ("2026-10-20T08:00:00", NOW);
    let mut half_way = BTreeSet::new();
    let cases = [Records::Readable, Records::Damaged, Records::Ignored];
    for (records, writes) in cases.into_iter().flat_map(|r| (0..9).chain([usize::MAX]).map(move |n| (r, n))) {
        let w = World::new("standing-other-calendar");
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
        let mut t = terms(Account::WORK);
        t.confirmed = a.vault.confirm_standing(&t).unwrap();
        a.vault.save_standing(None, &t).unwrap();
        for _ in 0..2 {
            sync(&mut a, &w, office(), early, usize::MAX, Records::Readable);
            sync(&mut b, &w, projects(), early, usize::MAX, records);
        }
        assert!(a.vault.sends_standing(&t).unwrap() && !b.vault.sends_standing(&t).unwrap());
        assert_eq!(shown_in(&w), vec![], "not due yet");
        // The week comes within reach.
        sync(&mut b, &w, projects(), later, usize::MAX, records);
        assert_eq!((shown_in(&w), mails(&w).len()), (vec![], 0), "B waits for A");
        assert!(meeting(&b).is_none() && b.vault.standing_weeks().unwrap().is_empty(), "nor does it decide");
        sync(&mut a, &w, office(), later, writes, Records::Readable);
        sync(&mut b, &w, projects(), later, usize::MAX, records);
        if meeting(&b).is_some() && mails(&w).is_empty() {
            half_way.insert(format!("{records:?}"));
        }
        assert!(!shown_in(&w).contains(&Cal::Primary(projects())), "{records:?}, A stopped after {writes}");
        for _ in 0..3 {
            sync(&mut a, &w, office(), later, usize::MAX, Records::Readable);
            sync(&mut b, &w, projects(), later, usize::MAX, records);
        }
        assert_eq!(shown_in(&w), vec![Cal::Primary(office())], "{records:?}, A stopped after {writes}");
        assert_eq!(mails(&w), ["invite"], "{records:?}, A stopped after {writes}");
        assert_eq!(meeting(&b).unwrap().start, ts(BEST));
        if records != Records::Readable {
            continue;
        }
        // Ended on B: A calls the invitation back.
        let uid = b.vault.standings().unwrap()[0].uid.clone();
        b.vault.end_standing(&uid).unwrap();
        sync(&mut b, &w, projects(), later, usize::MAX, records);
        assert!(meeting(&b).is_none(), "gone at once, also if A never syncs again");
        for _ in 0..2 {
            sync(&mut b, &w, projects(), later, usize::MAX, records);
            sync(&mut a, &w, office(), later, usize::MAX, Records::Readable);
        }
        assert_eq!(mails(&w), ["invite", "cancel"], "{records:?}, A stopped after {writes}");
    }
    assert_eq!(half_way.len(), 3, "B was seen with a meeting nobody was invited to yet");
}

/// A claimed the invitation and stopped; then the user confirmed B's calendar instead. The
/// claim nobody used does not keep B from inviting.
#[test]
fn a_calendar_confirmed_later_takes_over_a_claim_without_an_invitation() {
    let mut taken = 0;
    for writes in 0..5 {
        let w = World::new("standing-reconfirmed");
        let (mut a, mut b) = (device_at(&w, "a", office()), device_at(&w, "b", projects()));
        let mut t = terms(Account::WORK);
        t.confirmed = a.vault.confirm_standing(&t).unwrap();
        let uid = a.vault.save_standing(None, &t).unwrap();
        let mut api = Failing(Bound { google: w.google(), to: office() }, writes);
        let mut s = Syncer { vault: &mut a.vault, api: &mut api, provider: &AwsLc, keys: &a.keys, ivs: &a.ivs };
        let _ = s.pull(&mut Report::default()).and_then(|()| s.push(ts(NOW), &mut Report::default()));
        let mut api = Bound { google: w.google(), to: projects() };
        let mut s = Syncer { vault: &mut b.vault, api: &mut api, provider: &AwsLc, keys: &b.keys, ivs: &b.ivs };
        s.pull(&mut Report::default()).unwrap();
        // Only while there is no event yet, and B has heard of the terms.
        if b.vault.standings().unwrap().is_empty() || meeting(&b).is_some() {
            continue;
        }
        t.confirmed = b.vault.confirm_standing(&t).unwrap();
        b.vault.save_standing(Some(&uid), &t).unwrap();
        taken += usize::from(w.google().events(Cal::Data).iter().any(|e| e.marker() == Some("claim")));
        for _ in 0..3 {
            sync_bound(&mut b, &w, projects());
            sync_bound(&mut a, &w, office());
        }
        assert_eq!(mails(&w), ["invite"], "A stopped after {writes}");
        let at = |c: Account| format!("{:?}", w.google().events(Cal::Primary(c))).contains(TITLE);
        assert_eq!((at(office()), at(projects())), (false, true), "A stopped after {writes}");
    }
    assert!(taken > 0, "a claim without an event was seen");
}

#[test]
fn a_claim_nobody_needed_goes_with_its_week() {
    let claims = |w: &World| live(w, Cal::Data).iter().filter(|e| e.marker() == Some("claim")).count();
    let mut left = 0;
    for writes in 0..5 {
        let w = World::new("standing-claim-left");
        let (mut a, mut b) = (w.device("a"), w.device("b"));
        let mut t = terms(Account::WORK);
        let uid = a.vault.save_standing(None, &t).unwrap();
        try_sync(&mut a, &w, ts(NOW), writes, true, true);
        if claims(&w) == 0 || live(&w, Cal::Data).iter().any(is_record) {
            continue;
        }
        left += 1;
        // A never comes back, and B pauses the meeting: there will be no event.
        try_sync(&mut b, &w, ts(NOW), 0, true, false);
        t.paused = true;
        b.vault.save_standing(Some(&uid), &t).unwrap();
        for now in [NOW, "2027-01-11T08:00:00"] {
            try_sync(&mut b, &w, ts(now), usize::MAX, true, true);
        }
        assert_eq!((claims(&w), mails(&w).len()), (0, 0), "{writes}");
    }
    assert!(left > 0, "a claim without an event was seen");
}

#[test]
fn guests_are_asked_only_if_the_user_wants_it_and_only_when_it_matters() {
    let slot = |from: &str, to: &str| (ts(&format!("2026-11-17T{from}:00")), ts(&format!("2026-11-17T{to}:00")));
    for on in [false, true] {
        let w = World::new("standing-freebusy");
        let mut a = w.device("a");
        w.google().set_guest_busy("kim@x.org", vec![slot("13:30", "15:00")]).unwrap();
        // Optional: neither asked nor waited for.
        w.google().set_guest_busy("lou@y.de", vec![slot("09:00", "16:00")]).unwrap();
        a.vault.ask_when_guests_are_free(Account::WORK, on).unwrap();
        a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
        settle(&w, &mut [&mut a]);
        assert_eq!(meeting(&a).unwrap().start, ts(if on { "2026-11-17T13:00:00" } else { BEST }));
        let asked = w.google().asked().to_vec();
        if !on {
            assert!(asked.is_empty(), "{asked:?}");
            continue;
        }
        let week = ("kim@x.org".to_owned(), ts("2026-11-16T00:00:00"), ts("2026-11-23T00:00:00"));
        assert_eq!(asked, [week], "once, one guest, one week");
        // Their calendar fills up, and this meeting is in it: nothing moves, nobody is asked.
        w.google().set_guest_busy("kim@x.org", vec![slot("09:00", "16:00")]).unwrap();
        settle(&w, &mut [&mut a]);
        assert_eq!((w.google().asked().len(), mails(&w).len()), (1, 1));
        // No free time left: a refusal ends the week instead of asking for a time that cannot be.
        let week = vec![(ts("2026-11-16T00:00:00"), ts("2026-11-23T00:00:00"))];
        w.google().set_guest_busy("kim@x.org", week).unwrap();
        says(&w, Account::WORK, "kim@x.org", "DECLINED");
        settle(&w, &mut [&mut a]);
        assert_eq!(fate(&a), Fate::Skipped(Why::NoSlot));
        assert_eq!(mails(&w), ["invite", "cancel"]);
    }
}

/// Like Google with a client whose consent screen lacks the permission.
struct NoFreeBusy(MockGoogle, usize);

impl CalendarApi for NoFreeBusy {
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
        self.0.update(cal, ev, etag)
    }
    fn delete(&mut self, cal: Cal, id: &str, etag: &str) -> Answer<()> {
        self.0.delete(cal, id, etag)
    }
    fn guests_busy(
        &mut self,
        _: Account,
        _: &[String],
        _: Timestamp,
        _: Timestamp,
    ) -> Answer<Vec<(Timestamp, Timestamp)>> {
        self.1 += 1;
        Err(ApiError::Refused("insufficientPermissions".into()))
    }
}

#[test]
fn without_the_permission_it_is_said_once_and_the_meeting_is_set_up_all_the_same() {
    let w = World::new("standing-no-scope");
    let mut a = w.device("a");
    a.vault.ask_when_guests_are_free(Account::WORK, true).unwrap();
    a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
    // A second meeting in the same sync is not a second question.
    let other = Terms { title: "Planning".into(), first: "2026-11-23".parse().unwrap(), ..terms(Account::WORK) };
    let other = Terms { confirmed: Some(other.to_confirm(&calendar(Account::WORK))), ..other };
    a.vault.save_standing(None, &other).unwrap();
    let mut api = NoFreeBusy(w.google(), 0);
    let mut said = vec![];
    for _ in 0..3 {
        said.extend(sync_with(&mut a, &mut api).skipped);
    }
    assert_eq!((api.1, said.len()), (1, 1), "{said:?}");
    assert!(!a.vault.asks_when_guests_are_free(Account::WORK).unwrap());
    assert_eq!(meeting(&a).unwrap().start, ts(BEST));
}

/// Outlook says the same of a deleted event and of one that was never there (#307). The
/// sender stopped before it noted `done`, and a device that never had the event looks first.
#[test]
fn at_outlook_a_deleted_meeting_is_not_sent_again_by_a_device_that_never_had_it() {
    let sync = |d: &mut Device, w: &World, writes: usize, push: bool| {
        let mut api = Failing(Forgetful(w.google()), writes);
        let mut report = Report::default();
        let mut s = Syncer { vault: &mut d.vault, api: &mut api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
        let _ = s.pull(&mut report).and_then(|()| if push { s.push(ts(NOW), &mut report) } else { Ok(()) });
    };
    let mut seen = BTreeSet::new();
    for by in ["the sender", "another device", "one that cannot decide", "an older version"] {
        for writes in 0..12 {
            let w = World::new("standing-gone-outlook");
            let (mut a, mut c) = (w.device("a"), w.device("c"));
            let mut b = if by == "one that cannot decide" { device_at(&w, "b", office()) } else { w.device("b") };
            a.vault.save_standing(None, &terms(Account::WORK)).unwrap();
            sync(&mut a, &w, writes, true);
            let undone = |d: &Device| d.vault.standing_weeks().unwrap().first().is_some_and(|k| !k.week.done);
            sync(&mut b, &w, 0, false);
            if !undone(&b) || meeting(&b).is_none() {
                continue;
            }
            seen.insert(by);
            let sent = mails(&w).iter().filter(|m| *m == "invite").count();
            let delete = |cal, id: &str| {
                if let Ok(ev) = w.google().get(cal, id) {
                    w.google().delete(cal, id, &ev.etag).unwrap();
                }
            };
            match by {
                "the sender" => {
                    delete_meeting(&mut a);
                    sync(&mut a, &w, usize::MAX, true);
                }
                "another device" => {
                    delete_meeting(&mut b);
                    sync(&mut b, &w, usize::MAX, true);
                }
                "one that cannot decide" => {
                    delete_meeting(&mut b);
                    let mut api = Bound { google: w.google(), to: office() };
                    sync_with(&mut b, &mut api);
                }
                // Knows neither records of the meetings nor what they mean: the event and its
                // claim go, nothing else.
                _ => {
                    let gone = |e: &RemoteEvent| is_record(e) || e.marker() == Some("claim");
                    for e in w.google().events(Cal::Data).iter().filter(|e| gone(e)) {
                        delete(Cal::Data, &e.id);
                    }
                }
            }
            for _ in 0..3 {
                for d in [&mut c, &mut a, &mut b] {
                    if by == "one that cannot decide" && d.dir == w.root.join("b") {
                        sync_with(d, &mut Bound { google: w.google(), to: office() });
                    } else {
                        sync(d, &w, usize::MAX, true);
                    }
                }
            }
            assert_eq!(mails(&w).iter().filter(|m| *m == "invite").count(), sent, "{by}, {writes}: {:?}", mails(&w));
            for d in [&a, &b, &c] {
                assert_eq!(meeting(d), None, "{by}, {writes}");
                assert_eq!(fate(d), Fate::Skipped(Why::Removed), "{by}, {writes}");
            }
        }
    }
    assert_eq!(seen.len(), 4, "every way was tried: {seen:?}");
}

/// The meeting goes to another account while its first week is half done: a claim under the
/// account it had is not a deleted event. At Outlook that is so between any two syncs.
#[test]
fn a_meeting_moved_to_another_account_half_way_is_still_sent() {
    let club = Account::new("club").unwrap();
    for outlook in [false, true] {
        let mut half = 0;
        for (removed, writes) in [false, true].into_iter().flat_map(|r| (0..9).chain([usize::MAX]).map(move |n| (r, n)))
        {
            let w = World::new("standing-other-account");
            let mut a = w.device("a");
            a.vault.update_account(club, Some("Club"), None).unwrap();
            let uid = a.vault.save_standing(None, &terms(club)).unwrap();
            let sync = |d: &mut Device, writes: usize| {
                let (mut loose, mut google) = (Failing(Loose(w.google()), writes), Failing(w.google(), writes));
                let api: &mut dyn CalendarApi = if outlook { &mut loose } else { &mut google };
                let mut report = Report::default();
                let mut s = Syncer { vault: &mut d.vault, api, provider: &AwsLc, keys: &d.keys, ivs: &d.ivs };
                let _ = s.pull(&mut report).and_then(|()| s.push(ts(NOW), &mut report));
            };
            sync(&mut a, writes);
            if !mails(&w).is_empty() || meeting(&a).is_some() {
                continue;
            }
            let claimed = w.google().events(Cal::Data).iter().any(|e| e.marker() == Some("claim"));
            half += usize::from(claimed);
            let recorded = !a.vault.standing_weeks().unwrap().is_empty();
            a.vault.save_standing(Some(&uid), &terms(Account::WORK)).unwrap();
            if removed {
                a.vault.remove_account(club).unwrap();
            }
            for _ in 0..4 {
                sync(&mut a, usize::MAX);
            }
            let case = format!("outlook {outlook}, removed {removed}, {writes}");
            assert_eq!(fate(&a), Fate::Placed(ts(BEST)), "{case}");
            assert_eq!(mails(&w), ["invite"], "{case}");
            assert_eq!(invitation(&w, Account::WORK).unwrap().start, ts(BEST), "{case}");
            let claims = live(&w, Cal::Data).iter().filter(|e| e.marker() == Some("claim")).count();
            // Without a record nobody knows that a removed account had one: it stays, sealed.
            assert!(claims == 1 || removed && !recorded, "the other one is gone: {case}, {claims}");
        }
        assert!(half > 0, "a claim under the first account was seen");
    }
}

/// Too close to the meeting to act: the user is asked, until they answer or it is settled.
#[test]
fn a_late_refusal_is_a_question_to_the_user() {
    for reply in [Some(Reply::Stay), Some(Reply::Skip), None] {
        let w = World::new("standing-question");
        let mut a = w.device("a");
        a.vault.save_standing(None, &Terms { every: 4, ..terms(Account::WORK) }).unwrap();
        settle(&w, &mut [&mut a]);
        let event = meeting(&a).unwrap().uid;
        says(&w, Account::WORK, "kim@x.org", "DECLINED");
        let late = ts("2026-11-17T12:45:00");
        try_sync(&mut a, &w, late, usize::MAX, true, true);
        assert_eq!(a.vault.standing_question(&event).unwrap(), Some(Reason::Declined));
        assert_eq!(mails(&w), ["invite"], "nothing happens by itself");
        match reply {
            Some(r) => a.vault.answer_standing(&event, r, late).unwrap(),
            None => says(&w, Account::WORK, "kim@x.org", "ACCEPTED"),
        }
        for _ in 0..2 {
            try_sync(&mut a, &w, late, usize::MAX, true, true);
            assert_eq!(a.vault.standing_question(&event).unwrap(), None, "{reply:?}");
        }
        let gone = reply == Some(Reply::Skip);
        assert_eq!(meeting(&a).is_none(), gone, "{reply:?}");
        assert_eq!(mails(&w).contains(&"cancel".to_owned()), gone);
    }
}
