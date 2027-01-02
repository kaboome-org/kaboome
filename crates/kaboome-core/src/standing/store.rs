//! Standing meetings on this device: in the folder's database, not in `data/`. An agent or
//! a script must not be able to invite anybody, so there is no file they could write.

use crate::model::Account;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Answer, Confirmed, Fate, Reason, Standing, Step, Terms, Week, Why, away, leaves_room, moment, plain};
use crate::model::{Attendee, Event, Invite, Item, Origin, Transp};
use crate::schedule::{BusySources, Interval};
use crate::vault::{Planning, Vault, VaultError};

type Result<T> = std::result::Result<T, VaultError>;

/// A record here and what is known of it at the provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Kept<T> {
    pub mine: T,
    /// What stands at the provider, with its etag; `None` as value: something is there that
    /// has to be written over (damaged, or sealed with a key given up).
    pub there: Option<(String, Option<T>)>,
    /// This device cannot read what is there (no key, or a newer version): hands off.
    pub locked: bool,
}

impl<T> Kept<T> {
    pub fn new(mine: T) -> Kept<T> {
        Kept { mine, there: None, locked: false }
    }
}

/// One week of a standing meeting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeekOf {
    /// UID of the standing meeting.
    pub standing: String,
    /// Its Monday.
    pub monday: Date,
    /// UID of the event.
    pub event: String,
    /// The account whose invitation was claimed for it when the record was made. The user may
    /// have chosen another one since.
    pub account: Account,
    pub week: Week,
}

/// The guests' answers as the provider reported them last, and the time they are about. Not
/// taken from the event: there two devices' versions are merged, which can bring back a
/// "no" to a time that is long given up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    pub start: Timestamp,
    /// PARTSTAT by plain address.
    pub answers: BTreeMap<String, String>,
}

impl Heard {
    pub fn new(start: Timestamp, guests: &[Attendee]) -> Heard {
        Heard { start, answers: guests.iter().map(|a| (plain(&a.address), a.status.clone())).collect() }
    }

    pub fn answers(&self) -> Vec<Answer> {
        self.answers.iter().map(|(a, s)| Answer { address: a.clone(), declined: s == "DECLINED" }).collect()
    }
}

/// What the user says about a week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// "Got it", about a skipped week.
    Told,
    /// Leave the meeting where it is, whatever lies there.
    Stay,
    /// No meeting this week.
    Skip,
}

/// What lies around the meeting of one week.
pub(crate) struct Around {
    pub busy: Vec<Interval>,
    pub firm: Vec<Interval>,
    /// Everything but the meeting itself.
    others: BTreeMap<String, Item>,
    /// Only made when a slot is looked for.
    planning: OnceCell<Option<Planning>>,
}

const TERMS: &str = "standing/";
const WEEKS: &str = "standing-week/";
/// By the UID of the event.
const HEARD: &str = "standing-answers/";
/// The events of meetings this device has had, to notice that one was deleted.
const HAD: &str = "standing-had/";
/// What the user has to decide, by the UID of the event. On this device only.
const QUESTION: &str = "standing-question/";
/// By account.
const ASK: &str = "standing-ask/";

impl Vault {
    pub fn standings(&self) -> Result<Vec<Standing>> {
        Ok(self.kept_standings()?.into_iter().map(|k| k.mine).collect())
    }

    /// The weeks known, the earliest first.
    pub fn standing_weeks(&self) -> Result<Vec<WeekOf>> {
        let mut out: Vec<WeekOf> = self.kept_weeks()?.into_iter().map(|(_, k)| k.mine).collect();
        out.sort_by(|a, b| (a.monday, &a.standing).cmp(&(b.monday, &b.standing)));
        Ok(out)
    }

    /// What the user agrees to by confirming these terms on this device. `None`: it does not
    /// reach the calendar, so it cannot say which one that is.
    pub fn confirm_standing(&self, terms: &Terms) -> Result<Option<Confirmed>> {
        Ok(self.calendar_tag(terms.account)?.map(|c| terms.to_confirm(&c)))
    }

    /// Whether this device sends the invitations. Otherwise it waits for one that uses the
    /// calendar the user has confirmed, and the app has to say so.
    pub fn sends_standing(&self, terms: &Terms) -> Result<bool> {
        Ok(terms.sent_from(self.calendar_tag(terms.account)?.as_deref()))
    }

    /// Saves the terms as the user set them, new ones without `uid`. Whether they may be used
    /// is up to the caller (`Terms::check`); unconfirmed ones do nothing.
    pub fn save_standing(&mut self, uid: Option<&str>, terms: &Terms) -> Result<String> {
        let _gate = self.exclusive();
        let hlc = self.tick()?;
        let mut kept = match uid.map(|u| self.kept_standing(u)).transpose()?.flatten() {
            Some(k) => k,
            None => {
                let uid = match uid {
                    Some(u) => u.to_owned(),
                    None => Vault::new_uid(&crate::crypto::AwsLc)?,
                };
                Kept::new(Standing::new(uid, terms, &hlc))
            }
        };
        kept.mine.change(terms, &hlc);
        self.keep_standing(&kept)?;
        Ok(kept.mine.uid)
    }

    /// Ends a standing meeting. With the next sync what was sent for the time to come is
    /// cancelled.
    pub fn end_standing(&mut self, uid: &str) -> Result<()> {
        let _gate = self.exclusive();
        if let Some(mut kept) = self.kept_standing(uid)? {
            kept.mine.end();
            self.keep_standing(&kept)?;
        }
        Ok(())
    }

    /// The user's answer about a week; `event` as in `WeekOf`. Goes to the other devices.
    pub fn answer_standing(&mut self, event: &str, reply: Reply, now: Timestamp) -> Result<()> {
        let _gate = self.exclusive();
        self.set_standing_question(event, None)?;
        let begins = match self.item_with_clock(event)? {
            Some((Item::Event(e), _)) => Some(e.start),
            _ => None,
        };
        for (id, mut kept) in self.kept_weeks()? {
            let w = &mut kept.mine.week;
            if kept.mine.event != event {
                continue;
            }
            match (reply, w.fate) {
                (Reply::Told, _) => w.told = true,
                (Reply::Stay, Fate::Placed(_)) if begins.is_some_and(|s| s > now) => w.stay = true,
                (Reply::Skip, Fate::Placed(at)) if begins.unwrap_or(at) > now => {
                    if let Some(next) = Week::after(Some(w), &Step::Skip(Why::Asked), begins, &[]) {
                        *w = next;
                    }
                }
                _ => {}
            }
            self.keep_week(&id, &kept)?;
        }
        Ok(())
    }

    /// Without the meeting `uid` itself, one of `standing`. `accepted`: invitations the user
    /// said yes to.
    pub(crate) fn around_meeting(
        &self,
        standing: &str,
        uid: &str,
        terms: &Terms,
        monday: Date,
        accepted: &BTreeSet<String>,
        me: &str,
    ) -> Result<Around> {
        let mut others = self.snapshot()?;
        others.remove(uid);
        let tz = terms.tz().ok_or_else(|| VaultError::Invalid(terms.timezone.clone()))?;
        // A day more on both sides: what begins before the week can reach into it.
        // From noon, which exists on every day.
        let noon = moment(monday, 0, 12 * 60, &tz).ok_or_else(|| VaultError::Invalid(terms.timezone.clone()))?;
        let (from, to) = (noon - SignedDuration::from_hours(36), noon + SignedDuration::from_hours(24 * 8));
        let states: Vec<_> =
            others.values().filter_map(|i| if let Item::State(s) = i { Some(s.clone()) } else { None }).collect();
        let away = away(&states, self.tz(), from, to);
        // Of two standing meetings only one gives way, or both would at once.
        let weeks = self.standing_weeks()?;
        let yields: BTreeSet<&str> =
            weeks.iter().filter(|w| w.standing.as_str() > standing).map(|w| w.event.as_str()).collect();
        let collect = |firm: bool| {
            let there = others.values().filter(|i| match i {
                Item::Event(e) => !firm || (is_firm(e, accepted, me) && !yields.contains(e.uid.as_str())),
                _ => false,
            });
            let mut out = BusySources::collect(there, self.tz(), from, to).for_scheduler();
            out.retain(|(s, e)| *s < to && *e > from);
            out.extend(&away);
            out
        };
        let (busy, firm) = (collect(false), collect(true));
        Ok(Around { busy, firm, others, planning: OnceCell::new() })
    }

    /// See `standing::leaves_room`. Not known counts as no.
    pub(crate) fn meeting_leaves_room(&self, around: &Around, slot: Interval, priority: u8, now: Timestamp) -> bool {
        let planning = around.planning.get_or_init(|| self.planning(&around.others, now).ok());
        planning.as_ref().is_some_and(|p| leaves_room(&p.input(self.settings(), now), slot, priority))
    }

    pub(crate) fn kept_standings(&self) -> Result<Vec<Kept<Standing>>> {
        Ok(self.kept_all(TERMS)?.into_iter().map(|(_, k)| k).collect())
    }

    pub(crate) fn kept_standing(&self, uid: &str) -> Result<Option<Kept<Standing>>> {
        self.read(&format!("{TERMS}{uid}"))
    }

    pub(crate) fn keep_standing(&self, k: &Kept<Standing>) -> Result<()> {
        self.write(&format!("{TERMS}{}", k.mine.uid), k)
    }

    /// By the ID of the record at the provider.
    pub(crate) fn kept_weeks(&self) -> Result<Vec<(String, Kept<WeekOf>)>> {
        self.kept_all(WEEKS)
    }

    pub(crate) fn kept_week(&self, id: &str) -> Result<Option<Kept<WeekOf>>> {
        self.read(&format!("{WEEKS}{id}"))
    }

    pub(crate) fn keep_week(&self, id: &str, k: &Kept<WeekOf>) -> Result<()> {
        self.write(&format!("{WEEKS}{id}"), k)
    }

    /// Whether the user lets Kaboome ask this account's provider when guests are free.
    /// Per device, like the permission it needs.
    pub fn asks_when_guests_are_free(&self, account: Account) -> Result<bool> {
        Ok(self.read::<bool>(&format!("{ASK}{account}"))?.unwrap_or(false))
    }

    pub fn ask_when_guests_are_free(&self, account: Account, on: bool) -> Result<()> {
        self.write(&format!("{ASK}{account}"), &on)
    }

    /// Why the meeting cannot stay, if it is too close for Kaboome to act by itself.
    pub fn standing_question(&self, event: &str) -> Result<Option<Reason>> {
        self.read(&format!("{QUESTION}{event}"))
    }

    pub(crate) fn set_standing_question(&self, event: &str, why: Option<Reason>) -> Result<()> {
        match why {
            _ if why == self.standing_question(event)? => Ok(()),
            Some(why) => self.write(&format!("{QUESTION}{event}"), &why),
            None => self.set_meta(&format!("{QUESTION}{event}"), b""),
        }
    }

    /// Whether this device has had the event of a meeting.
    pub(crate) fn had_meeting(&self, event: &str) -> Result<bool> {
        Ok(self.read::<bool>(&format!("{HAD}{event}"))?.is_some())
    }

    pub(crate) fn note_meeting(&self, event: &str) -> Result<()> {
        self.write(&format!("{HAD}{event}"), &true)
    }

    pub(crate) fn heard(&self, event: &str) -> Result<Option<Heard>> {
        self.read(&format!("{HEARD}{event}"))
    }

    pub(crate) fn set_heard(&self, event: &str, heard: &Heard) -> Result<()> {
        self.write(&format!("{HEARD}{event}"), heard)
    }

    pub(crate) fn drop_week(&self, id: &str) -> Result<()> {
        if let Some(k) = self.kept_week(id)? {
            self.set_meta(&format!("{HEARD}{}", k.mine.event), b"")?;
            self.set_meta(&format!("{HAD}{}", k.mine.event), b"")?;
            self.set_standing_question(&k.mine.event, None)?;
        }
        self.set_meta(&format!("{WEEKS}{id}"), b"")
    }

    fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let Some(raw) = self.meta(key)?.filter(|b| !b.is_empty()) else { return Ok(None) };
        ciborium::from_reader(raw.as_slice()).map(Some).map_err(|e| VaultError::Invalid(format!("{key}: {e}")))
    }

    fn kept_all<T: DeserializeOwned>(&self, prefix: &str) -> Result<Vec<(String, Kept<T>)>> {
        let mut out = Vec::new();
        for key in self.meta_keys(prefix)? {
            if let Some(k) = self.read(&key)? {
                out.push((key[prefix.len()..].to_owned(), k));
            }
        }
        Ok(out)
    }

    fn write<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let mut raw = Vec::new();
        ciborium::into_writer(value, &mut raw).map_err(|e| VaultError::Invalid(e.to_string()))?;
        self.set_meta(key, &raw)
    }
}

/// Whether a meeting gives way to it: entered by the user, or an invitation they accepted.
fn is_firm(e: &Event, accepted: &BTreeSet<String>, me: &str) -> bool {
    if e.hosted_by_other(me) {
        return e.attendees.iter().any(|a| a.tag == me && a.status == "ACCEPTED");
    }
    e.origin != Origin::Google || !e.invited || accepted.contains(&e.uid)
}

impl Terms {
    /// The meeting as an event of its own, at `at`.
    pub(crate) fn event(&self, uid: &str, at: Timestamp) -> Event {
        Event {
            uid: uid.to_owned(),
            account: self.account,
            origin: Origin::Local,
            summary: self.title.clone(),
            location: String::new(),
            description: String::new(),
            start: at,
            end: at + SignedDuration::from_mins(self.minutes.into()),
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: self.attendees(),
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            done: vec![],
            ticks: vec![],
            also: vec![],
            released: vec![],
            invite: Invite::Open,
            host: None,
            fixed: false,
        }
    }

    pub(crate) fn attendees(&self) -> Vec<Attendee> {
        let guest = |g: &super::Guest| Attendee {
            address: format!("mailto:{}", plain(&g.address)),
            name: g.name.clone(),
            status: "NEEDS-ACTION".into(),
            optional: g.optional,
            ..Default::default()
        };
        self.guests.iter().map(guest).collect()
    }
}
