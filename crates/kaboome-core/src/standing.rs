//! Standing meetings: one-on-ones and the like that find their own time (#277).
//!
//! The user writes one set of terms (who, how long, how often, the best time and the allowed
//! ones) and confirms it once. For each week Kaboome picks a slot; the meeting itself is an
//! ordinary single event with an invitation. This module decides, it does not act: no
//! folder, no provider, no clock of its own. The same input gives the same answer on every
//! device.
//!
//! Two records, both only for the user's own devices:
//! - `Standing`: the terms, field by field with the time of the last change.
//! - `Week`: what became of one week. A device writes it **before** it touches the event, so
//!   that only one of them places or moves (see `Week::done`).

use std::collections::{BTreeMap, BTreeSet};

use ciborium::value::Value;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use serde::{Deserialize, Serialize};

use crate::crypto::{CryptoProvider, WorkingKeys};
use crate::model::{Account, Rule, State, Task};
use crate::schedule::{self, Input, Interval};

mod store;

pub(crate) use store::{Heard, Kept};
pub use store::{Reply, WeekOf};

/// Slots begin on this grid, besides the best time itself.
const GRID: u16 = 15;
/// How long before a week begins its meeting is placed.
const AHEAD_DAYS: i64 = 14;
/// A new slot is at least this far away: guests need to hear of it.
const NOTICE: SignedDuration = SignedDuration::from_hours(24);
/// This close to the meeting Kaboome asks instead of moving it.
const TOO_LATE: SignedDuration = SignedDuration::from_hours(2);
/// Every move is a mail to every guest.
const MOST_MOVES: u8 = 3;

const DAY_MINS: u16 = 24 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guest {
    /// E-mail address, without `mailto:`.
    pub address: String,
    #[serde(default)]
    pub name: String,
    /// Invited, but the meeting does not depend on them.
    #[serde(default)]
    pub optional: bool,
}

/// A time of the week, in the time zone of the terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Best {
    /// 0 is Monday.
    pub day: u8,
    /// Minutes since midnight.
    pub at: u16,
}

/// When the meeting may take place on one weekday, from its beginning to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hours {
    pub day: u8,
    pub from: u16,
    /// Up to 1440, midnight at the end of the day.
    pub to: u16,
}

/// What the user agreed to when they confirmed: the provider and the guests see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmed {
    pub title: String,
    pub guests: BTreeSet<String>,
    pub account: Account,
}

/// The terms as the user sets them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    pub title: String,
    pub guests: Vec<Guest>,
    /// The calendar the invitations are sent from.
    pub account: Account,
    pub minutes: u16,
    /// Every 1, 2 or 4 weeks.
    pub every: u8,
    /// A day of the first week.
    pub first: Date,
    /// It counts even outside of `allowed`.
    pub best: Best,
    pub allowed: Vec<Hours>,
    /// As for tasks: 1 to 9, the lower the more important, 0 for none.
    pub priority: u8,
    /// Of the device the terms were made on. "14:00" stays 14:00 wherever the user is.
    pub timezone: String,
    /// Nothing new is placed. What is placed already goes on as usual.
    pub paused: bool,
    pub confirmed: Option<Confirmed>,
}

/// Why terms cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Title,
    /// No required guest, or one without an address, or one twice.
    Guests,
    Minutes,
    Every,
    /// No allowed time, one that ends before it begins, or none long enough.
    Hours,
    TimeZone,
}

impl Terms {
    pub fn check(&self) -> Result<(), Fault> {
        if self.title.trim().is_empty() {
            return Err(Fault::Title);
        }
        let addresses: BTreeSet<String> = self.guests.iter().map(|g| plain(&g.address)).collect();
        if addresses.len() != self.guests.len()
            || addresses.iter().any(|a| !a.contains('@'))
            || self.guests.iter().all(|g| g.optional)
        {
            return Err(Fault::Guests);
        }
        if !(5..=DAY_MINS / 2).contains(&self.minutes) {
            return Err(Fault::Minutes);
        }
        if ![1, 2, 4].contains(&self.every) {
            return Err(Fault::Every);
        }
        let fits = |h: &Hours| h.day < 7 && h.to <= DAY_MINS && h.from.saturating_add(self.minutes) <= h.to;
        if self.best.day > 6
            || self.best.at >= DAY_MINS
            || self.allowed.iter().any(|h| h.day > 6 || h.to > DAY_MINS || h.from >= h.to)
            || !self.allowed.iter().any(fits)
        {
            return Err(Fault::Hours);
        }
        self.tz().map(|_| ()).ok_or(Fault::TimeZone)
    }

    pub fn tz(&self) -> Option<TimeZone> {
        TimeZone::get(&self.timezone).ok()
    }

    fn length(&self) -> SignedDuration {
        SignedDuration::from_mins(self.minutes.into())
    }

    /// What a confirmation has to be about.
    pub fn to_confirm(&self) -> Confirmed {
        Confirmed {
            title: self.title.clone(),
            guests: self.guests.iter().map(|g| plain(&g.address)).collect(),
            account: self.account,
        }
    }

    /// Whether the user has agreed to all that provider and guests would see. Another title,
    /// calendar or one more guest asks again; one guest less shows nobody anything new.
    pub fn is_confirmed(&self) -> bool {
        let now = self.to_confirm();
        self.confirmed
            .as_ref()
            .is_some_and(|c| c.title == now.title && c.account == now.account && now.guests.is_subset(&c.guests))
    }

    /// Whether the meeting takes place in the week that begins on Monday `week`.
    pub fn is_in(&self, week: Date) -> bool {
        let weeks = (week - monday(self.first)).get_days() / 7;
        week == monday(week) && weeks >= 0 && weeks % i32::from(self.every.max(1)) == 0
    }

    /// The weeks (their Mondays) to look at now: this one, and those that begin within two
    /// weeks.
    pub fn weeks(&self, now: Timestamp) -> Vec<Date> {
        let Some(tz) = self.tz() else { return vec![] };
        let today = schedule::day_of(now, &tz);
        let mut out = Vec::new();
        let mut week = monday(today);
        while (week - today).get_days() as i64 <= AHEAD_DAYS {
            if self.is_in(week) {
                out.push(week);
            }
            let Ok(next) = week.checked_add(7.days()) else { break };
            week = next;
        }
        out
    }

    fn best_in(&self, week: Date, tz: &TimeZone) -> Option<Timestamp> {
        moment(week, self.best.day, self.best.at, tz)
    }

    /// Every start the terms allow in that week, in order, whether anybody is free or not.
    fn starts(&self, week: Date, tz: &TimeZone) -> BTreeSet<Timestamp> {
        let mut out: BTreeSet<Timestamp> = self.best_in(week, tz).into_iter().collect();
        for h in &self.allowed {
            let Some(end) = moment(week, h.day, h.to, tz) else { continue };
            out.extend(
                (h.from..h.to)
                    .step_by(GRID.into())
                    .filter_map(|at| moment(week, h.day, at, tz))
                    // By the clock of the world: with the clocks set forward an hour is missing.
                    .filter(|s| *s + self.length() <= end),
            );
        }
        out
    }
}

/// The Monday of a week.
pub fn monday(day: Date) -> Date {
    day.checked_sub(i64::from(day.weekday().to_monday_zero_offset()).days()).unwrap_or(day)
}

/// `at` minutes after midnight on a weekday; `None` if the clocks skip that time.
fn moment(week: Date, day: u8, at: u16, tz: &TimeZone) -> Option<Timestamp> {
    let date = week.checked_add(i64::from(day).days()).ok()?;
    let (date, at) = if at == DAY_MINS { (date.tomorrow().ok()?, 0) } else { (date, at) };
    let local = date.at((at / 60) as i8, (at % 60) as i8, 0, 0);
    let there = local.to_zoned_datetime(tz.clone()).ok()?;
    (there.datetime() == local).then(|| there.timestamp())
}

/// An address to compare by.
pub(crate) fn plain(address: &str) -> String {
    let a = address.trim();
    let mail = a.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:"));
    a[if mail { 7 } else { 0 }..].to_lowercase()
}

// ---- The record of the terms ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Field {
    value: Value,
    /// When it last changed (hybrid logical clock, see `Vault::tick`).
    hlc: String,
}

/// The terms as they are synced: field by field, the later change wins. Fields a newer
/// version added are kept and passed on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub uid: String,
    fields: BTreeMap<String, Field>,
    /// Ended by the user, who knew these versions of the fields. A change they did not know
    /// of brings the meeting back: an edit beats a deletion.
    ended: Option<BTreeMap<String, String>>,
}

impl Standing {
    pub fn new(uid: String, terms: &Terms, hlc: &str) -> Standing {
        let mut s = Standing { uid, fields: BTreeMap::new(), ended: None };
        s.change(terms, hlc);
        s
    }

    /// `None` if this version does not understand them: then it leaves the meeting alone.
    pub fn terms(&self) -> Option<Terms> {
        let map = self.fields.iter().map(|(k, f)| (Value::Text(k.clone()), f.value.clone())).collect();
        Value::Map(map).deserialized().ok()
    }

    /// Enters what is different in `terms`, as changed at `hlc`.
    pub fn change(&mut self, terms: &Terms, hlc: &str) {
        let Ok(Value::Map(map)) = Value::serialized(terms) else { return };
        for (name, value) in map {
            let Value::Text(name) = name else { continue };
            if self.fields.get(&name).is_none_or(|f| f.value != value) {
                self.fields.insert(name, Field { value, hlc: hlc.to_owned() });
            }
        }
    }

    pub fn end(&mut self) {
        self.ended = Some(self.fields.iter().map(|(k, f)| (k.clone(), f.hlc.clone())).collect());
    }

    pub fn is_ended(&self) -> bool {
        self.ended
            .as_ref()
            .is_some_and(|knew| self.fields.iter().all(|(name, f)| knew.get(name).is_some_and(|h| f.hlc <= *h)))
    }

    /// The same on every device, in whatever order they hear of each other.
    pub fn merge(&mut self, other: &Standing) {
        for (name, theirs) in &other.fields {
            if self.fields.get(name).is_none_or(|mine| later(theirs, mine)) {
                self.fields.insert(name.clone(), theirs.clone());
            }
        }
        // Whoever ended it last knew the most; both knew of what both had seen.
        if let Some(theirs) = &other.ended {
            let mine = self.ended.get_or_insert_default();
            for (name, hlc) in theirs {
                let known = mine.entry(name.clone()).or_default();
                if *known < *hlc {
                    known.clone_from(hlc);
                }
            }
        }
    }

    pub fn clocks(&self) -> impl Iterator<Item = &str> {
        self.fields.values().map(|f| f.hlc.as_str())
    }

    /// The UID of the meeting in a week: the same on every device, and the only link between
    /// the event and the terms.
    pub fn meeting_uid(&self, keys: &WorkingKeys, p: &dyn CryptoProvider, week: Date) -> String {
        keys.opaque_id(p, "standing", &[&self.uid, &week.to_string()])
    }
}

/// Two changes at one moment cannot happen on one device; between two any fixed order will do.
fn later(a: &Field, b: &Field) -> bool {
    (&a.hlc, format!("{:?}", a.value)) > (&b.hlc, format!("{:?}", b.value))
}

// ---- What became of a week ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Why {
    /// No slot suits everybody.
    NoSlot,
    /// Moved too often already.
    TooOften,
    /// The user deleted it, in Kaboome or at the provider.
    Removed,
    /// The user said "skip this week".
    Asked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Fate {
    Placed(Timestamp),
    Skipped(Why),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Week {
    pub fate: Fate,
    /// Counts every change of `fate`.
    pub turn: u32,
    /// The event says what `fate` says. Not yet: whoever sees this finishes it, for the
    /// device that began may be gone. Two that do write the same.
    pub done: bool,
    pub moves: u8,
    /// Slots a guest declined.
    pub refused: BTreeSet<Timestamp>,
    /// Guests whose "no" is from before the last move. The provider may still report it, and
    /// it must not move the meeting a second time.
    pub old_answers: BTreeSet<String>,
    /// The user wants it to stay in this slot, whatever comes.
    pub stay: bool,
    /// The user knows that this week is skipped.
    pub told: bool,
}

impl Week {
    fn new(fate: Fate) -> Week {
        Week {
            fate,
            turn: 1,
            done: false,
            moves: 0,
            refused: BTreeSet::new(),
            old_answers: BTreeSet::new(),
            stay: false,
            told: false,
        }
    }

    /// The record after `step`, to be written before anything else happens. `None` if the
    /// step changes nothing in it.
    pub fn after(before: Option<&Week>, step: &Step, answers: &[Answer]) -> Option<Week> {
        let fate = match step {
            Step::Place(at) | Step::Move(at, _) | Step::Follow(at) => Fate::Placed(*at),
            Step::Skip(why) => Fate::Skipped(*why),
            Step::Nothing | Step::Finish(_) | Step::Ask(_) | Step::Cancel => return None,
        };
        let Some(before) = before else {
            return Some(Week { done: matches!(step, Step::Follow(_)), ..Week::new(fate) });
        };
        let mut w = Week { fate, turn: before.turn + 1, done: false, stay: false, ..before.clone() };
        if let Step::Move(_, reason) = step {
            w.moves += 1;
            if let (Reason::Declined, Fate::Placed(was)) = (reason, before.fate) {
                w.refused.insert(was);
            }
        }
        if let Fate::Placed(_) = fate {
            w.old_answers = answers.iter().filter(|a| a.declined).map(|a| plain(&a.address)).collect();
        }
        // The user did both themselves.
        w.told = matches!(fate, Fate::Skipped(Why::Removed | Why::Asked));
        // The event is there already, or gone already.
        w.done = matches!(step, Step::Follow(_) | Step::Skip(Why::Removed));
        Some(w)
    }

    /// Takes note of the answers as the provider reports them. Whoever does not say no any
    /// more has seen the new time, so their next "no" is a new one. Whether that changed
    /// anything.
    pub fn hear(&mut self, answers: &[Answer]) -> bool {
        let before = self.old_answers.len();
        self.old_answers.retain(|a| answers.iter().any(|x| x.declined && plain(&x.address) == *a));
        self.old_answers.len() != before
    }

    /// Of two versions of a week, the later step counts. What is only noted along the way
    /// (seen, stays, done, who has answered anew) adds up. Only with a private calendar at
    /// Outlook can there be two steps for one turn: then any fixed order will do.
    pub fn merge(self, other: Week) -> Week {
        let step = |w: &Week| (w.turn, matches!(w.fate, Fate::Skipped(_)), w.fate, w.moves, w.refused.clone());
        let (first, second) = if step(&self) >= step(&other) { (self, other) } else { (other, self) };
        if step(&first) != step(&second) {
            return first;
        }
        Week {
            done: first.done || second.done,
            stay: first.stay || second.stay,
            told: first.told || second.told,
            old_answers: first.old_answers.intersection(&second.old_answers).cloned().collect(),
            ..first
        }
    }
}

// ---- Deciding -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub address: String,
    pub declined: bool,
}

/// All a decision about one week depends on.
pub struct Look<'a> {
    pub now: Timestamp,
    pub standing: &'a Standing,
    /// Its Monday.
    pub week: Date,
    pub record: Option<&'a Week>,
    /// The event as it is now, if there is one.
    pub event: Option<Interval>,
    pub answers: &'a [Answer],
    /// When the user is not available, without this meeting: busy events of all calendars,
    /// also invitations not answered yet, and see `away`.
    pub busy: &'a [Interval],
    /// The part of it that a meeting gives way to: what the user accepted or entered.
    pub firm: &'a [Interval],
    /// Of the required guests, as far as it is known.
    pub guests_busy: &'a [Interval],
    /// Whether more important tasks keep their time (see `leaves_room`).
    pub leaves_room: &'a dyn Fn(Interval) -> bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Declined,
    /// Something the user accepted or entered lies there now.
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Place(Timestamp),
    Move(Timestamp, Reason),
    /// The record is ahead of the event: write the event (at that time, or cancel it).
    Finish(Option<Timestamp>),
    /// The user moved the meeting themselves: the record follows.
    Follow(Timestamp),
    /// No meeting this week; what was sent is cancelled.
    Skip(Why),
    /// The terms were ended: the meeting is cancelled without a word about a skipped week.
    Cancel,
    /// Too close to the meeting for Kaboome to act by itself.
    Ask(Reason),
}

/// What to do about one week.
pub fn decide(look: &Look) -> Step {
    let Some(terms) = look.standing.terms().filter(|t| t.check().is_ok()) else { return Step::Nothing };
    let Some(tz) = terms.tz() else { return Step::Nothing };
    let ended = look.standing.is_ended();
    let Some(record) = look.record else {
        // The record was lost, the meeting is there: nobody is invited twice.
        if let Some((start, _)) = look.event {
            return if start > look.now { Step::Follow(start) } else { Step::Nothing };
        }
        let wanted = !ended && !terms.paused && terms.is_confirmed() && terms.weeks(look.now).contains(&look.week);
        if !wanted {
            return Step::Nothing;
        }
        return match choose(&terms, &tz, look, &BTreeSet::new()) {
            Some(at) => Step::Place(at),
            // Set up on a Friday: this week was never meant.
            None if look.week == monday(terms.first) && in_time(&terms, &tz, look).is_empty() => Step::Nothing,
            None => Step::Skip(Why::NoSlot),
        };
    };
    let at = match record.fate {
        Fate::Placed(at) => at,
        Fate::Skipped(_) if !record.done && look.event.is_some_and(|(s, _)| s > look.now) => {
            return Step::Finish(None);
        }
        Fate::Skipped(_) => return Step::Nothing,
    };
    if ended {
        return if at > look.now && look.event.is_some() { Step::Cancel } else { Step::Nothing };
    }
    if !record.done {
        return if at > look.now { Step::Finish(Some(at)) } else { Step::Nothing };
    }
    let Some((start, end)) = look.event else {
        return if at > look.now { Step::Skip(Why::Removed) } else { Step::Nothing };
    };
    if start != at {
        return Step::Follow(start);
    }
    if start <= look.now || record.stay {
        return Step::Nothing;
    }
    let Some(reason) = reason(&terms, look, record, (start, end)) else { return Step::Nothing };
    // Guests get a mail: not with a title or to somebody the user has not agreed to.
    if !terms.is_confirmed() {
        return Step::Nothing;
    }
    if start.duration_since(look.now) < TOO_LATE {
        return Step::Ask(reason);
    }
    if record.moves >= MOST_MOVES {
        return Step::Skip(Why::TooOften);
    }
    let mut refused = record.refused.clone();
    if reason == Reason::Declined {
        refused.insert(start);
    }
    match choose(&terms, &tz, look, &refused) {
        Some(to) => Step::Move(to, reason),
        None => Step::Skip(Why::NoSlot),
    }
}

/// Why a placed meeting cannot stay. Nothing else moves it: not a better slot, nor a guest's
/// calendar filling up.
fn reason(terms: &Terms, look: &Look, record: &Week, at: Interval) -> Option<Reason> {
    let required: BTreeSet<String> = terms.guests.iter().filter(|g| !g.optional).map(|g| plain(&g.address)).collect();
    let no = |a: &Answer| {
        let address = plain(&a.address);
        a.declined && required.contains(&address) && !record.old_answers.contains(&address)
    };
    if look.answers.iter().any(no) {
        return Some(Reason::Declined);
    }
    look.firm.iter().any(|b| overlap(*b, at)).then_some(Reason::Conflict)
}

/// The starts far enough ahead.
fn in_time(terms: &Terms, tz: &TimeZone, look: &Look) -> Vec<Timestamp> {
    terms.starts(look.week, tz).into_iter().filter(|s| *s >= look.now + NOTICE).collect()
}

/// The free slot nearest to the best time, on a tie the earlier one. None that overlaps a
/// declined one.
fn choose(terms: &Terms, tz: &TimeZone, look: &Look, refused: &BTreeSet<Timestamp>) -> Option<Timestamp> {
    // The clocks may skip the best time; what is nearest to its place in the week will do.
    let best = terms.best_in(look.week, tz).unwrap_or_else(|| {
        let day = look.week.checked_add(i64::from(terms.best.day).days()).unwrap_or(look.week);
        schedule::day_start(day, tz) + SignedDuration::from_mins(terms.best.at.into())
    });
    let mut starts = in_time(terms, tz, look);
    starts.sort_by_key(|s| (s.duration_since(best).abs(), *s));
    starts.into_iter().find(|s| {
        let slot = (*s, *s + terms.length());
        // Who cannot come at two cannot come at a quarter to two either.
        !refused.iter().any(|r| overlap((*r, *r + terms.length()), slot))
            && !look.busy.iter().chain(look.firm).chain(look.guests_busy).any(|b| overlap(*b, slot))
            && (look.leaves_room)(slot)
    })
}

fn overlap(a: Interval, b: Interval) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// When the user is away or sick: states that rule out focus time.
pub fn away(states: &[State], tz: &TimeZone, from: Timestamp, to: Timestamp) -> Vec<Interval> {
    states
        .iter()
        .filter(|s| s.rules.contains(&Rule::NoFocus))
        .flat_map(|s| s.occurrences(tz, from, to))
        .map(|(s, e)| (s, e.unwrap_or(to)))
        .collect()
}

/// Whether tasks more important than `priority` keep their focus time, and in time, if `slot`
/// is taken. The planner is asked with and without it. Tasks without a day reserve nothing,
/// so they keep nothing free either.
pub fn leaves_room(input: &Input, slot: Interval, priority: u8) -> bool {
    let rank = |p: u8| if p == 0 { 5 } else { p };
    let tz = match input.settings.tz() {
        Ok(tz) => tz,
        Err(_) => return false,
    };
    let chosen: BTreeSet<&str> = input.tasks.iter().filter_map(|t| t.block.as_deref()).collect();
    let held = |b: &&crate::model::Block| b.pinned || chosen.contains(b.uid.as_str());
    // The planner leaves these where they are and says nothing.
    if input.blocks.iter().filter(held).any(|b| b.end > input.now && overlap((b.start, b.end), slot)) {
        return false;
    }
    let tasks: Vec<Task> = input.tasks.iter().filter(|t| t.effective_priority() < rank(priority)).cloned().collect();
    if tasks.is_empty() {
        return true;
    }
    // Focus time held for something less important is no help for these tasks.
    let wanted: BTreeSet<&str> = tasks.iter().filter_map(|t| t.block.as_deref()).collect();
    let (others, blocks): (Vec<_>, Vec<_>) = input
        .blocks
        .iter()
        .cloned()
        .partition(|b| b.end > input.now && held(&b) && !b.is_actual() && !wanted.contains(b.uid.as_str()));
    let mut busy = input.busy.to_vec();
    busy.extend(others.iter().map(|b| (b.start, b.end)));
    let plan = |busy: &[Interval]| {
        let id = |series: &str, i: u32| format!("{series}~{i}");
        schedule::schedule(&Input { tasks: &tasks, busy, blocks: &blocks, ..*input }, &id).ok()
    };
    let Some(without) = plan(&busy) else { return false };
    busy.push(slot);
    let Some(with) = plan(&busy) else { return false };
    // Over all days: hours past midnight belong to the day before.
    let missing = |p: &schedule::Plan| p.at_risk.iter().map(|r| r.missing).sum::<SignedDuration>();
    if missing(&with) > missing(&without) {
        return false;
    }
    // "It fits into the day" is not "in time".
    let worked = schedule::worked_by_task(input.blocks, input.now);
    tasks.iter().filter(|t| t.due.is_some()).all(|t| {
        let (Some(due), Some(day)) = (t.due, t.day) else { return true };
        let by_then = |p: &schedule::Plan| -> SignedDuration {
            p.blocks
                .iter()
                .filter(|b| b.is_focus() && b.account == t.account)
                .filter(|b| schedule::work_day(input.states, b.start, &tz) == day)
                .map(|b| b.end.min(due).duration_since(b.start.max(input.now)).max(SignedDuration::ZERO))
                .sum()
        };
        let needed: SignedDuration = tasks
            .iter()
            .filter(|o| o.day == t.day && o.account == t.account && o.due.is_some_and(|d| d <= due))
            .map(|o| schedule::remaining(o, &worked))
            .sum();
        by_then(&with) >= needed.min(by_then(&without))
    })
}

#[cfg(test)]
mod tests;
