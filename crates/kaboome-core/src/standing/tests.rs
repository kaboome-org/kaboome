//! Every rule of #277 that can be decided without a calendar.

use super::*;
use crate::crypto::AwsLc;
use crate::model::{Block, BlockStatus, Transp};
use crate::schedule::Settings;

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

/// Local time in Berlin.
fn ts(s: &str) -> Timestamp {
    s.parse::<jiff::civil::DateTime>().unwrap().to_zoned_datetime(berlin()).unwrap().timestamp()
}

fn date(s: &str) -> Date {
    s.parse().unwrap()
}

fn span(from: &str, to: &str) -> Interval {
    (ts(from), ts(to))
}

fn guest(address: &str, optional: bool) -> Guest {
    Guest { address: address.into(), name: String::new(), optional }
}

/// The owner's example: best Tuesday 14:00, else 9 to 16, not on Wednesday or weekends.
fn terms() -> Terms {
    let mut t = Terms {
        title: "One-on-one".into(),
        guests: vec![guest("anna@example.org", false), guest("ben@example.org", true)],
        account: Account::WORK,
        minutes: 30,
        every: 1,
        first: date("2026-11-02"),
        best: Best { day: 1, at: 14 * 60 },
        allowed: [0, 1, 3, 4].map(|day| Hours { day, from: 9 * 60, to: 16 * 60 }).into(),
        priority: 0,
        timezone: "Europe/Berlin".into(),
        paused: false,
        confirmed: None,
    };
    t.confirmed = Some(t.to_confirm("here"));
    t
}

/// A Monday, two weeks ahead of the week most tests look at.
const NOW: &str = "2026-11-02T08:00";
const WEEK: &str = "2026-11-09";

struct World {
    now: Timestamp,
    standing: Standing,
    week: Date,
    record: Option<Week>,
    event: Option<Interval>,
    gone: bool,
    answers: Vec<Answer>,
    busy: Vec<Interval>,
    firm: Vec<Interval>,
    guests_busy: Vec<Interval>,
    /// Slots that would take the time of a more important task.
    taken: Vec<Interval>,
}

impl World {
    fn new(terms: &Terms) -> World {
        World {
            now: ts(NOW),
            standing: Standing::new("s".into(), terms, "1"),
            week: date(WEEK),
            record: None,
            event: None,
            gone: false,
            answers: vec![],
            busy: vec![],
            firm: vec![],
            guests_busy: vec![],
            taken: vec![],
        }
    }

    fn look<T>(&self, f: impl FnOnce(&Look) -> T) -> T {
        let leaves_room = |s: Interval| !self.taken.iter().any(|t| overlap(*t, s));
        f(&Look {
            now: self.now,
            standing: &self.standing,
            week: self.week,
            record: self.record.as_ref(),
            event: self.event,
            gone: self.gone,
            answers: &self.answers,
            busy: &self.busy,
            firm: &self.firm,
            guests_busy: &self.guests_busy,
            leaves_room: &leaves_room,
        })
    }

    fn step(&self) -> Step {
        self.look(decide)
    }

    fn after(&self, step: &Step) -> Option<Week> {
        Week::after(self.record.as_ref(), step, self.event.map(|e| e.0), &self.answers)
    }

    /// Only the record is written, then the device stops.
    fn stops(&mut self) -> Step {
        let step = self.step();
        self.record = self.after(&step).or(self.record.take());
        step
    }

    /// Decides and does it, like the sync will: the record first, then the event.
    fn act(&mut self) -> Step {
        let step = self.step();
        if let Some(w) = self.after(&step) {
            self.record = Some(w);
        }
        match step {
            Step::Place(at) | Step::Move(at, _) | Step::Finish(at, _) => {
                let length = self.event.map_or(SignedDuration::from_mins(30), |(s, e)| e.duration_since(s));
                self.event = Some((at, at + length));
            }
            Step::Skip(_) | Step::Cancel => self.event = None,
            Step::Nothing | Step::Note | Step::Follow(_) | Step::Ask(_) => return step,
        }
        if let Some(r) = self.record.as_mut() {
            r.done = true;
        }
        step
    }

    fn placed(terms: &Terms) -> World {
        let mut w = World::new(terms);
        assert_eq!(w.act(), Step::Place(ts("2026-11-10T14:00")));
        w
    }

    fn says(&mut self, address: &str, declined: bool) {
        self.answers.retain(|a| a.address != address);
        self.answers.push(Answer { address: address.into(), declined });
    }
}

const ANNA: &str = "mailto:Anna@example.org";
const BEN: &str = "mailto:ben@example.org";

// ---- Choosing ------------------------------------------------------------------------

#[test]
fn the_best_time_if_it_is_free_else_the_nearest_the_earlier_on_a_tie() {
    let mut w = World::new(&terms());
    assert_eq!(w.step(), Step::Place(ts("2026-11-10T14:00")));
    w.busy = vec![span("2026-11-10T14:00", "2026-11-10T14:30")];
    assert_eq!(w.step(), Step::Place(ts("2026-11-10T13:30")), "as far away as 14:30, and earlier");
    w.busy = vec![span("2026-11-10T13:00", "2026-11-10T14:15")];
    assert_eq!(w.step(), Step::Place(ts("2026-11-10T14:15")));
    // The whole Tuesday: Monday afternoon is nearer than Thursday morning.
    w.busy = vec![span("2026-11-10T00:00", "2026-11-11T00:00")];
    assert_eq!(w.step(), Step::Place(ts("2026-11-09T15:30")));
}

#[test]
fn only_within_the_allowed_times_of_that_week() {
    let mut w = World::new(&terms());
    // Only the Wednesday, evenings and the weekend are free.
    w.busy =
        ["09", "10", "12", "13"].map(|d| span(&format!("2026-11-{d}T09:00"), &format!("2026-11-{d}T16:00"))).into();
    assert_eq!(w.step(), Step::Skip(Why::NoSlot));
    // To the end of the allowed time, not beyond it.
    w.busy[3].1 = ts("2026-11-13T15:30");
    assert_eq!(w.step(), Step::Place(ts("2026-11-13T15:30")));
    w.busy[3].1 = ts("2026-11-13T15:31");
    assert_eq!(w.step(), Step::Skip(Why::NoSlot));
}

#[test]
fn guests_and_more_important_tasks_count_too() {
    let mut w = World::new(&terms());
    w.guests_busy = vec![span("2026-11-10T13:00", "2026-11-10T15:00")];
    assert_eq!(w.step(), Step::Place(ts("2026-11-10T15:00")));
    w.taken = vec![span("2026-11-10T15:00", "2026-11-10T16:00")];
    assert_eq!(w.step(), Step::Place(ts("2026-11-10T12:30")));
}

#[test]
fn the_best_time_counts_outside_of_the_allowed_ones_and_off_the_grid() {
    let t = Terms { best: Best { day: 2, at: 17 * 60 + 10 }, ..terms() };
    assert_eq!(t.check(), Ok(()));
    assert_eq!(World::new(&t).step(), Step::Place(ts("2026-11-11T17:10")));
}

#[test]
fn two_weeks_ahead_and_with_a_day_of_notice() {
    let mut w = World::new(&terms());
    w.week = date("2026-11-16");
    assert_eq!(w.step(), Step::Place(ts("2026-11-17T14:00")), "it begins in 14 days");
    w.week = date("2026-11-23");
    assert_eq!(w.step(), Step::Nothing, "in 21 days");
    // Tuesday noon: 14:00 is too soon, so Thursday morning, not Wednesday.
    w.week = date("2026-11-02");
    w.now = ts("2026-11-03T12:00");
    assert_eq!(w.step(), Step::Place(ts("2026-11-05T09:00")));
    // Set up on a Thursday evening: nothing left of this week, and nothing to tell.
    w.now = ts("2026-11-05T20:00");
    assert_eq!(w.step(), Step::Nothing);
    // A later week that went by without a device running is worth telling.
    w.week = date("2026-11-09");
    w.now = ts("2026-11-12T20:00");
    assert_eq!(w.step(), Step::Skip(Why::NoSlot));
}

#[test]
fn every_two_weeks_across_the_turn_of_the_year() {
    let t = Terms { every: 2, first: date("2026-12-16"), ..terms() };
    assert_eq!(t.weeks(ts("2026-12-22T09:00")), [date("2026-12-28")]);
    assert_eq!(t.weeks(ts("2026-12-29T09:00")), [date("2026-12-28"), date("2027-01-11")]);
    assert!(!t.is_in(date("2026-12-07")), "not before the first");
    assert!(!t.is_in(date("2026-12-30")), "a week is named by its Monday");
}

#[test]
fn the_clock_of_the_terms_counts_whatever_the_change_of_the_clocks() {
    // Clocks go forward on Sunday, March 28.
    let day = |at| vec![Hours { day: 6, from: 60, to: at }];
    let t = Terms { best: Best { day: 6, at: 150 }, allowed: day(4 * 60), minutes: 60, ..terms() };
    let starts: Vec<_> = t.starts(date("2027-03-22"), &berlin(), t.length()).into_iter().collect();
    // 1:00 to 1:45, then 3:00: there is no 2:30, and an hour from 1:15 ends at 3:15.
    let want = ["01:00", "01:15", "01:30", "01:45", "03:00"].map(|h| ts(&format!("2027-03-28T{h}")));
    assert_eq!(starts, want);
    // New York keeps its own 14:00.
    let t = Terms { timezone: "America/New_York".into(), ..terms() };
    let mut w = World::new(&t);
    assert_eq!(w.step(), Step::Place("2026-11-10T19:00:00Z".parse().unwrap()));
    w.week = date("2026-11-02");
    w.now = "2026-11-01T12:00:00Z".parse().unwrap();
    assert_eq!(w.step(), Step::Place("2026-11-03T19:00:00Z".parse().unwrap()));
}

// ---- Confirmation ----------------------------------------------------------------------

#[test]
fn nothing_is_sent_that_the_user_has_not_agreed_to() {
    let ok = terms();
    let more = [ok.guests.clone(), vec![guest("eve@example.org", true)]].concat();
    for t in [
        Terms { confirmed: None, ..ok.clone() },
        Terms { title: "Salary".into(), ..ok.clone() },
        Terms { account: Account::PRIVATE, ..ok.clone() },
        Terms { guests: more, ..ok.clone() },
    ] {
        assert!(!t.is_confirmed());
        assert_eq!(World::new(&t).step(), Step::Nothing);
        // Nor does a move tell the guests.
        let mut w = World::placed(&ok);
        w.standing = Standing::new("s".into(), &t, "2");
        w.says(ANNA, true);
        assert_eq!(w.step(), Step::Nothing);
    }
    // Fewer guests, another time: nobody sees anything new.
    let fewer = Terms { guests: vec![guest("ANNA@example.org", false)], minutes: 60, ..ok };
    assert!(fewer.is_confirmed());
}

#[test]
fn terms_that_make_no_sense_are_refused() {
    let ok = terms();
    assert_eq!(ok.check(), Ok(()));
    let hours = |h| Terms { allowed: vec![h], ..ok.clone() };
    for (t, fault) in [
        (Terms { title: " ".into(), ..ok.clone() }, Fault::Title),
        (Terms { guests: vec![], ..ok.clone() }, Fault::Guests),
        (Terms { guests: vec![guest("a@example.org", true)], ..ok.clone() }, Fault::Guests),
        (Terms { guests: vec![guest("anna", false)], ..ok.clone() }, Fault::Guests),
        (Terms { guests: vec![guest(ANNA, false), guest("anna@example.org", false)], ..ok.clone() }, Fault::Guests),
        (Terms { minutes: 0, ..ok.clone() }, Fault::Minutes),
        (Terms { every: 3, ..ok.clone() }, Fault::Every),
        (Terms { allowed: vec![], ..ok.clone() }, Fault::Hours),
        (hours(Hours { day: 7, from: 0, to: 600 }), Fault::Hours),
        (hours(Hours { day: 0, from: 600, to: 540 }), Fault::Hours),
        (hours(Hours { day: 0, from: 600, to: 620 }), Fault::Hours),
        (Terms { best: Best { day: 0, at: 1440 }, ..ok.clone() }, Fault::Hours),
        (Terms { timezone: "Mars/Base".into(), ..ok.clone() }, Fault::TimeZone),
    ] {
        assert_eq!(t.check(), Err(fault), "{t:?}");
        assert_eq!(World::new(&t).step(), Step::Nothing);
    }
}

// ---- Staying and moving --------------------------------------------------------------

#[test]
fn a_placed_meeting_stays_whatever_would_be_nicer() {
    let mut w = World::new(&terms());
    w.busy = vec![span("2026-11-10T14:00", "2026-11-10T14:30")];
    assert_eq!(w.act(), Step::Place(ts("2026-11-10T13:30")));
    // The best time is free again, the guest's calendar fills up, an invitation the user has
    // not answered lies there, an important task turned up.
    w.busy = vec![span("2026-11-10T13:00", "2026-11-10T14:00")];
    w.guests_busy = w.busy.clone();
    w.taken = w.busy.clone();
    w.says(ANNA, false);
    assert_eq!(w.step(), Step::Nothing);
    // An optional guest does not matter.
    w.says(BEN, true);
    assert_eq!(w.step(), Step::Nothing);
}

#[test]
fn a_no_moves_it_once_and_never_back() {
    let mut w = World::placed(&terms());
    w.says(ANNA, true);
    assert_eq!(w.act(), Step::Move(ts("2026-11-10T13:30"), Reason::Declined));
    // The provider goes on reporting the old answer: not a second move.
    for _ in 0..3 {
        assert_eq!(w.act(), Step::Nothing);
    }
    // It was reset, then she says no to the new time as well.
    w.says(ANNA, false);
    let answers = w.answers.clone();
    assert!(w.record.as_mut().unwrap().hear(&answers));
    assert_eq!(w.act(), Step::Nothing);
    w.says(ANNA, true);
    assert_eq!(w.act(), Step::Move(ts("2026-11-10T14:30"), Reason::Declined), "neither 14:00 nor 13:30");
}

#[test]
fn it_gives_way_to_what_the_user_accepted_or_entered() {
    let mut w = World::placed(&terms());
    w.firm = vec![span("2026-11-10T13:45", "2026-11-10T14:15")];
    assert_eq!(w.act(), Step::Move(ts("2026-11-10T14:15"), Reason::Conflict));
    assert_eq!(w.step(), Step::Nothing);
    // 14:00 was not declined: it may come back in another round.
    assert!(w.record.as_ref().unwrap().refused.is_empty());
    // Right next to it is no conflict.
    w.firm = vec![span("2026-11-10T14:45", "2026-11-10T16:00")];
    assert_eq!(w.step(), Step::Nothing);
}

#[test]
fn no_slot_left_skips_the_week_and_says_so() {
    let mut w = World::placed(&terms());
    w.says(ANNA, true);
    w.busy = vec![span("2026-11-09T00:00", "2026-11-16T00:00")];
    assert_eq!(w.act(), Step::Skip(Why::NoSlot));
    assert_eq!(w.event, None);
    assert!(!w.record.as_ref().unwrap().told, "until the user has seen it");
    w.busy.clear();
    assert_eq!(w.step(), Step::Nothing, "a skipped week stays skipped");
}

#[test]
fn after_three_moves_the_guests_are_left_alone() {
    let mut w = World::placed(&terms());
    for n in 0..3 {
        w.says(ANNA, true);
        assert!(matches!(w.act(), Step::Move(_, Reason::Declined)), "{n}");
        w.says(ANNA, false);
        let answers = w.answers.clone();
        w.record.as_mut().unwrap().hear(&answers);
    }
    w.says(ANNA, true);
    assert_eq!(w.act(), Step::Skip(Why::TooOften));
}

#[test]
fn at_short_notice_kaboome_moves_a_day_ahead_or_asks() {
    let mut w = World::placed(&terms());
    w.says(ANNA, true);
    // On the morning of the day: Wednesday is not allowed, so Thursday.
    w.now = ts("2026-11-10T09:00");
    assert_eq!(w.step(), Step::Move(ts("2026-11-12T09:00"), Reason::Declined));
    w.now = ts("2026-11-10T12:00");
    assert_eq!(w.step(), Step::Move(ts("2026-11-12T09:00"), Reason::Declined), "two hours before");
    w.now = ts("2026-11-10T12:01");
    assert_eq!(w.step(), Step::Ask(Reason::Declined));
    // "Leave it", then it begins.
    w.record.as_mut().unwrap().stay = true;
    assert_eq!(w.step(), Step::Nothing);
    w.record.as_mut().unwrap().stay = false;
    w.now = ts("2026-11-10T14:00");
    assert_eq!(w.step(), Step::Nothing);
}

// ---- The user's own hand ------------------------------------------------------------------

#[test]
fn what_the_user_does_themselves_counts() {
    // Moved by hand, outside of the allowed times: it stays there, without counting as a move.
    let mut w = World::placed(&terms());
    w.event = Some(span("2026-11-11T18:00", "2026-11-11T18:30"));
    assert_eq!(w.act(), Step::Follow(ts("2026-11-11T18:00")));
    assert_eq!(w.act(), Step::Nothing);
    assert_eq!(w.record.as_ref().unwrap().moves, 0);
    w.says(ANNA, true);
    assert!(matches!(w.step(), Step::Move(..)), "a no still counts");

    // Deleted: that week is over, and there is nothing to tell.
    let mut w = World::placed(&terms());
    w.event = None;
    assert_eq!(w.act(), Step::Skip(Why::Removed));
    assert!(w.record.as_ref().unwrap().told);
    assert_eq!(w.act(), Step::Nothing);
}

#[test]
fn pausing_stops_new_ones_and_ending_cancels() {
    let mut w = World::new(&Terms { paused: true, ..terms() });
    assert_eq!(w.step(), Step::Nothing);
    let mut placed = World::placed(&terms());
    placed.standing.change(&Terms { paused: true, ..terms() }, "2");
    assert_eq!(placed.step(), Step::Nothing);
    placed.says(ANNA, true);
    assert!(matches!(placed.step(), Step::Move(..)), "what is agreed on goes on");
    placed.standing.end();
    assert_eq!(placed.act(), Step::Cancel);
    assert_eq!(placed.act(), Step::Nothing);
    w.standing = placed.standing.clone();
    assert_eq!(w.step(), Step::Nothing, "and nothing new");
    // What has begun is left alone.
    let mut w = World::placed(&terms());
    w.standing.end();
    w.now = ts("2026-11-10T14:10");
    assert_eq!(w.step(), Step::Nothing);
}

// ---- Several devices ------------------------------------------------------------------

#[test]
fn a_device_that_stopped_half_way_is_neither_undone_nor_repeated() {
    // The record is written, the event is not: another device finishes it.
    let mut w = World::new(&terms());
    let step = w.step();
    w.record = w.after(&step);
    assert_eq!(w.step(), Step::Finish(ts("2026-11-10T14:00"), false), "not: the user deleted it");
    w.act();
    assert_eq!(w.act(), Step::Nothing);
    // The same with a move: not "the user moved it back".
    w.says(ANNA, true);
    let step = w.step();
    w.record = w.after(&step);
    assert_eq!(w.step(), Step::Finish(ts("2026-11-10T13:30"), false));
    assert_eq!(w.record.as_ref().unwrap().moves, 1);
    // And with a week that is skipped.
    let step = Step::Skip(Why::Asked);
    w.record = w.after(&step);
    assert_eq!(w.act(), Step::Cancel);
    assert_eq!((w.event, w.step()), (None, Step::Nothing));
}

#[test]
fn a_lost_record_invites_nobody_twice() {
    let mut w = World::placed(&terms());
    w.record = None;
    assert_eq!(w.act(), Step::Follow(ts("2026-11-10T14:00")));
    assert_eq!(w.act(), Step::Nothing);
}

#[test]
fn two_versions_of_a_week_give_one() {
    let w = World::placed(&terms());
    let one = w.record.clone().unwrap();
    let other = |f: &dyn Fn(&mut Week)| {
        let mut x = one.clone();
        f(&mut x);
        x
    };
    let all = [
        one.clone(),
        other(&|x| x.fate = Fate::Placed(ts("2026-11-10T13:30"))),
        other(&|x| x.fate = Fate::Skipped(Why::NoSlot)),
        other(&|x| x.turn = 2),
        other(&|x| x.done = false),
        other(&|x| x.told = true),
        other(&|x| x.refused = [ts("2026-11-10T14:00")].into()),
        other(&|x| x.old_answers = ["anna@example.org".to_owned()].into()),
    ];
    for a in &all {
        for b in &all {
            assert_eq!(a.clone().merge(b.clone()), b.clone().merge(a.clone()), "{a:?} {b:?}");
        }
        assert_eq!(a.clone().merge(a.clone()), *a);
    }
    assert_eq!(one.clone().merge(all[3].clone()).turn, 2, "the later turn counts");
    assert!(one.clone().merge(all[5].clone()).told, "answered on one device, quiet on all");
}

#[test]
fn terms_changed_on_two_devices_are_merged_field_by_field() {
    let base = Standing::new("s".into(), &terms(), "1");
    let (mut a, mut b) = (base.clone(), base.clone());
    a.change(&Terms { minutes: 45, ..terms() }, "2");
    b.change(&Terms { minutes: 60, every: 2, ..terms() }, "3");
    let merged = |x: &Standing, y: &Standing| {
        let mut m = x.clone();
        m.merge(y);
        m
    };
    assert_eq!(merged(&a, &b), merged(&b, &a));
    let t = merged(&a, &b).terms().unwrap();
    assert_eq!((t.minutes, t.every), (60, 2));
    // The title changed here, confirmed there with the old one: it has to be asked again.
    let mut a = base.clone();
    a.change(&Terms { title: "Other".into(), ..terms() }, "2");
    assert!(!merged(&a, &base).terms().unwrap().is_confirmed());
}

#[test]
fn an_edit_beats_the_end_if_it_was_not_known() {
    let base = Standing::new("s".into(), &terms(), "1");
    let mut ended = base.clone();
    ended.end();
    assert!(ended.is_ended());
    let mut edited = base.clone();
    edited.change(&Terms { minutes: 45, ..terms() }, "0.5");
    // Known only as an older change of that field: no edit the end did not know of.
    let mut m = ended.clone();
    m.merge(&edited);
    assert!(m.is_ended());
    edited.change(&Terms { minutes: 50, ..terms() }, "2");
    let (mut x, mut y) = (ended.clone(), edited.clone());
    x.merge(&edited);
    y.merge(&ended);
    assert_eq!(x, y);
    assert!(!x.is_ended());
    // Ended again, now knowing it.
    x.end();
    assert!(x.is_ended());
}

#[test]
fn what_a_newer_version_wrote_is_kept_or_left_alone() {
    let mut s = Standing::new("s".into(), &terms(), "1");
    s.fields.insert("room".into(), Field { value: Value::Text("4.12".into()), hlc: "2".into() });
    let mut raw = Vec::new();
    ciborium::into_writer(&s, &mut raw).unwrap();
    let mut read: Standing = ciborium::from_reader(raw.as_slice()).unwrap();
    assert_eq!(read, s);
    assert_eq!(read.terms(), Some(terms()));
    read.change(&Terms { minutes: 45, ..terms() }, "3");
    assert!(read.fields.contains_key("room"));
    // A value this version cannot read: nothing is decided.
    read.fields.insert("every".into(), Field { value: Value::Text("first Tuesday".into()), hlc: "4".into() });
    assert_eq!(read.terms(), None);
    let mut w = World::new(&terms());
    w.standing = read;
    assert_eq!(w.step(), Step::Nothing);
}

#[test]
fn a_week_reads_back_as_it_was_written() {
    let mut w = World::placed(&terms());
    w.says(ANNA, true);
    w.act();
    let week = w.record.unwrap();
    let mut raw = Vec::new();
    ciborium::into_writer(&week, &mut raw).unwrap();
    assert_eq!(ciborium::from_reader::<Week, _>(raw.as_slice()).unwrap(), week);
}

#[test]
fn every_device_finds_the_same_uid() {
    let keys = crate::crypto::MasterKeys::generate(&AwsLc).unwrap().derive(&AwsLc).unwrap();
    let s = Standing::new("s".into(), &terms(), "1");
    let uid = s.meeting_uid(&keys, &AwsLc, date(WEEK));
    assert_eq!(uid, s.clone().meeting_uid(&keys, &AwsLc, date(WEEK)));
    assert_ne!(uid, s.meeting_uid(&keys, &AwsLc, date("2026-11-16")));
    let other = Standing::new("t".into(), &terms(), "1");
    assert_ne!(uid, other.meeting_uid(&keys, &AwsLc, date(WEEK)));
}

// ---- More important tasks ------------------------------------------------------------------

fn task(uid: &str, hours: i64, priority: u8, due: Option<&str>) -> Task {
    Task {
        uid: uid.into(),
        account: Account::WORK,
        summary: uid.into(),
        description: String::new(),
        priority,
        duration: SignedDuration::from_hours(hours),
        earliest: None,
        due: due.map(ts),
        day: Some(date("2026-11-10")),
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

fn block(uid: &str, from: &str, to: &str, pinned: bool) -> Block {
    Block {
        uid: uid.into(),
        task_uid: None,
        account: Account::WORK,
        summary: String::new(),
        start: ts(from),
        end: ts(to),
        transp: Transp::Free,
        pinned,
        status: BlockStatus::Planned,
    }
}

/// The day is free from 9 to 17.
fn room(tasks: &[Task], blocks: &[Block], slot: Interval) -> bool {
    let busy = [span("2026-11-09T17:00", "2026-11-10T09:00"), span("2026-11-10T17:00", "2026-11-11T09:00")];
    let settings = Settings::default();
    let input = Input { now: ts(NOW), settings: &settings, tasks, busy: &busy, blocks, states: &[], me: None };
    leaves_room(&input, slot, 5)
}

#[test]
fn a_meeting_does_not_push_out_what_is_more_important() {
    let slot = span("2026-11-10T14:00", "2026-11-10T15:00");
    // Seven hours in blocks of two with breaks fill the day.
    assert!(!room(&[task("report", 7, 1, None)], &[], slot));
    assert!(room(&[task("report", 7, 5, None)], &[], slot), "as important as the meeting");
    assert!(room(&[task("report", 7, 0, None)], &[], slot), "no priority is a medium one");
    assert!(room(&[task("report", 4, 1, None)], &[], slot), "it fits beside it");
    assert!(room(&[Task { day: None, ..task("report", 7, 1, Some("2026-11-10T17:00")) }], &[], slot));
}

#[test]
fn nor_make_it_late_although_the_day_is_long_enough() {
    let slot = span("2026-11-10T09:00", "2026-11-10T12:00");
    let due = task("report", 2, 1, Some("2026-11-10T12:00"));
    assert!(!room(std::slice::from_ref(&due), &[], slot));
    assert!(room(std::slice::from_ref(&due), &[], span("2026-11-10T13:00", "2026-11-10T14:00")));
    // An hour is enough in time; that another task without a deadline waits is no harm.
    let small = [task("call", 1, 1, Some("2026-11-10T12:00")), task("rest", 3, 1, None)];
    assert!(room(&small, &[], span("2026-11-10T11:00", "2026-11-10T12:00")));
}

#[test]
fn nor_lie_on_focus_time_the_user_holds() {
    let slot = span("2026-11-10T14:00", "2026-11-10T15:00");
    let held = block("held", "2026-11-10T14:30", "2026-11-10T16:00", true);
    assert!(!room(&[], std::slice::from_ref(&held), slot), "whatever it is for");
    let loose = Block { pinned: false, ..held.clone() };
    assert!(room(&[], std::slice::from_ref(&loose), slot), "focus time the planner placed moves");
    let chosen = Task { block: Some("held".into()), ..task("small", 1, 9, None) };
    assert!(!room(&[chosen], &[loose], slot), "a task was committed to it");
    // Held for something less important, it is no help for the report.
    let held = block("held", "2026-11-10T09:00", "2026-11-10T11:00", true);
    let tasks = [task("report", 5, 1, None), Task { block: Some("held".into()), ..task("small", 2, 9, None) }];
    assert!(!room(&tasks, &[held], slot));
}

#[test]
fn hours_past_midnight_belong_to_the_day_before() {
    let states = [State {
        uid: "focus-hours".into(),
        summary: String::new(),
        description: String::new(),
        start: ts("2026-11-01T00:00"),
        end: None,
        rrule: None,
        rules: vec![Rule::decode("focushours=TU/22:00-02:00").unwrap()],
    }];
    let settings = Settings::default();
    let tasks = [task("report", 3, 1, None)];
    let input =
        Input { now: ts(NOW), settings: &settings, tasks: &tasks, busy: &[], blocks: &[], states: &states, me: None };
    assert!(!leaves_room(&input, span("2026-11-11T00:30", "2026-11-11T01:30"), 5));
    assert!(leaves_room(&input, span("2026-11-11T09:00", "2026-11-11T10:00"), 5));
}

#[test]
fn away_or_sick_is_not_free() {
    let sick = |end: Option<&str>, rule| State {
        uid: "s".into(),
        summary: "Sick".into(),
        description: String::new(),
        start: ts("2026-11-09T00:00"),
        end: end.map(ts),
        rrule: None,
        rules: vec![rule],
    };
    let (from, to) = span("2026-11-09T00:00", "2026-11-16T00:00");
    let states = [sick(None, Rule::NoFocus), sick(None, Rule::FocusMax(SignedDuration::from_hours(1)))];
    assert_eq!(away(&states, &berlin(), from, to), [(from, to)]);
    let until = [sick(Some("2026-11-11T00:00"), Rule::NoFocus)];
    let mut w = World::new(&terms());
    w.busy = away(&until, &berlin(), from, to);
    assert_eq!(w.step(), Step::Place(ts("2026-11-12T09:00")));
}

// ---- Stopped half way ----------------------------------------------------------------

const FIRST: &str = "2026-11-10T14:00";
const NEXT: &str = "2026-11-10T13:30";

/// The record says 13:30, the event is still at 14:00, which Anna declined.
fn half_moved(t: &Terms) -> World {
    let mut w = World::placed(t);
    w.says(ANNA, true);
    assert_eq!(w.stops(), Step::Move(ts(NEXT), Reason::Declined));
    w
}

#[test]
fn finishing_sends_nothing_that_is_no_longer_agreed_to() {
    for moved in [false, true] {
        let mut w = if moved { half_moved(&terms()) } else { World::new(&terms()) };
        if !moved {
            w.stops();
        }
        let agreed = w.standing.terms().unwrap();
        w.standing.change(&Terms { title: "Salary".into(), ..agreed.clone() }, "2");
        assert_eq!(w.step(), Step::Nothing, "moved: {moved}");
        w.standing.change(&agreed, "3");
        assert!(matches!(w.step(), Step::Finish(..)), "moved: {moved}");
    }
}

#[test]
fn what_the_user_does_to_a_half_done_step_counts() {
    let mut w = half_moved(&terms());
    w.event = Some(span("2026-11-12T10:00", "2026-11-12T10:30"));
    assert_eq!(w.act(), Step::Follow(ts("2026-11-12T10:00")));
    let mut w = half_moved(&terms());
    w.event = None;
    assert_eq!(w.act(), Step::Skip(Why::Removed));
    // The same while it is about to be cancelled.
    let mut w = World::placed(&Terms { allowed: vec![Hours { day: 1, from: 14 * 60, to: 14 * 60 + 30 }], ..terms() });
    w.firm = vec![span(FIRST, "2026-11-10T15:00")];
    assert_eq!(w.stops(), Step::Skip(Why::NoSlot));
    assert_eq!(w.step(), Step::Cancel);
    w.event = Some(span("2026-11-12T10:00", "2026-11-12T10:30"));
    assert_eq!(w.step(), Step::Follow(ts("2026-11-12T10:00")));
}

#[test]
fn an_event_that_is_there_is_not_written_again() {
    let mut w = half_moved(&terms());
    w.event = Some(span(NEXT, FIRST));
    w.answers.clear();
    assert!(!w.record.as_ref().unwrap().done);
    assert_eq!(w.act(), Step::Note, "and is noted, whoever sees it");
    assert_eq!(w.step(), Step::Nothing);
    // So that what comes later counts.
    w.record.as_mut().unwrap().hear(&[]);
    w.says(ANNA, true);
    assert_eq!(w.step(), Step::Move(ts("2026-11-10T14:30"), Reason::Declined));
}

#[test]
fn a_first_invitation_that_is_not_wanted_any_more_is_not_finished() {
    for change in [Terms { paused: true, ..terms() }, Terms { first: date("2026-12-07"), ..terms() }] {
        let mut w = World::new(&terms());
        w.stops();
        w.standing.change(&change, "2");
        assert_eq!(w.step(), Step::Nothing);
        w.now = ts("2026-11-09T15:00");
        assert_eq!(w.step(), Step::Nothing, "nor placed anew");
        // One the guests know of goes on.
        let mut w = half_moved(&terms());
        w.standing.change(&change, "2");
        assert_eq!(w.step(), Step::Finish(ts(NEXT), false));
    }
}

#[test]
fn leave_it_counts_for_a_half_done_move() {
    let mut w = half_moved(&terms());
    w.record.as_mut().unwrap().stay = true;
    assert_eq!(w.act(), Step::Follow(ts(FIRST)));
    let r = w.record.as_ref().unwrap();
    assert!(r.stay && r.done && r.fate == Fate::Placed(ts(FIRST)));
    w.now = ts("2026-11-10T13:00");
    assert_eq!(w.step(), Step::Nothing, "and nobody is asked again");
}

#[test]
fn a_slot_taken_meanwhile_is_not_finished() {
    let mut w = half_moved(&terms());
    w.firm = vec![span(NEXT, FIRST)];
    assert_eq!(w.act(), Step::Move(ts("2026-11-10T14:30"), Reason::Declined));
    assert_eq!(w.record.as_ref().unwrap().moves, 1);
    let mut w = World::new(&terms());
    w.stops();
    w.firm = vec![span(FIRST, "2026-11-10T14:30")];
    assert_eq!(w.step(), Step::Place(ts(NEXT)));
}

#[test]
fn only_a_guest_who_is_needed_rules_a_slot_out() {
    for (who, needed) in [(BEN, false), (ANNA, true)] {
        let mut w = World::placed(&terms());
        w.firm = vec![span(FIRST, "2026-11-10T14:30")];
        assert_eq!(w.stops(), Step::Move(ts(NEXT), Reason::Conflict));
        w.says(who, true);
        assert_eq!(w.act(), Step::Finish(ts(NEXT), needed));
        assert_eq!(w.record.as_ref().unwrap().refused.contains(&ts(FIRST)), needed);
    }
}

#[test]
fn skipping_while_another_device_moves_it_still_skips() {
    let mut w = half_moved(&terms());
    w.record = w.after(&Step::Skip(Why::Asked));
    // The other device's event arrives after all.
    w.event = Some(span(NEXT, FIRST));
    assert_eq!(w.step(), Step::Cancel);
}

#[test]
fn too_late_to_finish_is_decided_anew() {
    let mut w = half_moved(&terms());
    w.now = ts("2026-11-09T13:35");
    assert_eq!(w.act(), Step::Move(ts("2026-11-10T14:30"), Reason::Declined));
    assert_eq!(w.record.as_ref().unwrap().moves, 1, "the guests saw one");
    let mut w = half_moved(&terms());
    w.now = ts("2026-11-10T13:25");
    assert_eq!(w.step(), Step::Ask(Reason::Declined));
    // Not placed yet, and the slot is over.
    let mut w = World::new(&terms());
    w.stops();
    w.now = ts("2026-11-10T15:00");
    assert_eq!(w.step(), Step::Place(ts("2026-11-12T09:00")));
}

#[test]
fn a_late_no_to_the_old_time_does_not_move_it_twice() {
    let mut t = terms();
    t.guests.push(guest("carl@example.org", false));
    t.confirmed = Some(t.to_confirm("here"));
    let mut w = half_moved(&t);
    w.says("mailto:carl@example.org", true);
    assert_eq!(w.act(), Step::Finish(ts(NEXT), true));
    assert_eq!(w.step(), Step::Nothing, "the provider still reports both");
    let answers = std::mem::take(&mut w.answers);
    assert!(
        w.record
            .as_mut()
            .unwrap()
            .hear(&answers.iter().map(|a| Answer { declined: false, ..a.clone() }).collect::<Vec<_>>())
    );
    w.answers = answers;
    assert_eq!(w.step(), Step::Move(ts("2026-11-10T14:30"), Reason::Declined), "now they are new");
}

#[test]
fn a_meeting_made_longer_moves_as_long_as_it_is() {
    let mut w = World::placed(&terms());
    w.event = Some(span(FIRST, "2026-11-10T15:00"));
    w.firm = vec![span("2026-11-10T14:30", "2026-11-10T15:00")];
    w.busy = w.firm.clone();
    assert_eq!(w.act(), Step::Move(ts(NEXT), Reason::Conflict));
    assert_eq!(w.event, Some(span(NEXT, "2026-11-10T14:30")));
    assert_eq!(w.step(), Step::Nothing);
}

#[test]
fn a_week_that_was_never_to_be_placed_is_not_reported_as_skipped() {
    let t = Terms { first: date("2026-10-05"), ..terms() };
    let mut w = World::new(&Terms { paused: true, ..t.clone() });
    w.now = ts("2026-11-13T18:00");
    // Taken up again on Friday evening.
    let clock = |at: &str| format!("{:013}.00000.a", ts(at).as_millisecond());
    w.standing.change(&t, &clock("2026-11-13T17:59"));
    assert_eq!(w.step(), Step::Nothing);
    // On Monday: then no device was running, and the week is missed.
    let mut w = World { standing: Standing::new("s".into(), &t, &clock("2026-11-09T10:00")), ..w };
    assert_eq!(w.act(), Step::Skip(Why::NoSlot));
}

#[test]
fn versions_of_a_week_merge_the_same_in_any_order() {
    let mut all = Vec::new();
    for turn in [1, 2] {
        for fate in [Fate::Placed(ts(FIRST)), Fate::Skipped(Why::NoSlot), Fate::Skipped(Why::Asked)] {
            for bits in 0..8u8 {
                let mut w = Week { turn, ..Week::new(fate) };
                (w.done, w.stay, w.told, w.moves) = (bits & 1 > 0, bits & 2 > 0, bits & 4 > 0, bits % 3);
                if bits & 2 > 0 {
                    w.old_answers.insert("anna@example.org".into());
                }
                if bits & 4 > 0 {
                    w.refused.insert(ts(NEXT));
                    w.from.insert(ts(FIRST));
                }
                all.push(w);
            }
        }
    }
    let m = |a: &Week, b: &Week| a.clone().merge(b.clone());
    for a in &all {
        assert_eq!(m(a, a), *a);
        for b in &all {
            assert_eq!(m(a, b), m(b, a));
            for c in &all {
                assert_eq!(m(&m(a, b), c), m(a, &m(b, c)));
            }
        }
    }
    // What one side learned about the same step is not lost.
    let w = Week { old_answers: ["anna@example.org".into()].into(), ..Week::new(Fate::Placed(ts(FIRST))) };
    let (heard, sent) = (Week { old_answers: [].into(), ..w.clone() }, Week { done: true, ..w.clone() });
    let both = m(&Week { stay: true, ..heard }, &sent);
    assert!(both.done && both.stay && both.old_answers.is_empty());
}

#[test]
fn an_event_deleted_before_anybody_noted_it_is_not_written_again() {
    let mut w = World::new(&terms());
    let step = w.step();
    w.record = w.look(|l| Week::after(l.record, &step, None, &[]));
    assert!(matches!(w.step(), Step::Finish(_, false)), "never written: {:?}", w.step());
    w.gone = true;
    assert_eq!(w.step(), Step::Skip(Why::Removed));
}
