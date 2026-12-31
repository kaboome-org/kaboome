//! The slice of the Google Calendar API that Kaboome uses, and a file-backed mock
//! that behaves like it (sync tokens, tombstones, 409 on existing IDs, 412 on
//! stale etags). Several vaults can share one mock to play "several devices".

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::model::Account;

/// A calendar Kaboome talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cal {
    /// The primary calendar of an account: native events, blockers, plaintext copies.
    Primary(Account),
    /// The hidden "Kaboome" calendar in the `private` account: encrypted records.
    Data,
}

impl Cal {
    /// The account whose login reaches this calendar.
    pub fn account(self) -> Account {
        match self {
            Cal::Primary(a) => a,
            Cal::Data => Account::PRIVATE,
        }
    }

    /// Bookkeeping key in `state.db` (`<account>/primary`, `private/kaboome`).
    pub fn key(self) -> String {
        match self {
            Cal::Primary(a) => format!("{a}/primary"),
            Cal::Data => "private/kaboome".to_owned(),
        }
    }

    pub fn from_key(s: &str) -> Option<Cal> {
        match s.split_once('/')? {
            ("private", "kaboome") => Some(Cal::Data),
            (a, "primary") => Account::new(a).map(Cal::Primary),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEvent {
    pub id: String,
    pub etag: String,
    pub cancelled: bool,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub all_day: bool,
    /// `transparency: opaque` = busy.
    pub busy: bool,
    pub organizer: Option<String>,
    pub attendees: Vec<crate::model::Attendee>,
    /// Video call link (`hangoutLink` / `conferenceData`).
    #[serde(default)]
    pub conference: Option<String>,
    #[serde(default)]
    pub dial_in: crate::meeting::Details,
    #[serde(default)]
    pub ical_uid: Option<String>,
    /// `htmlLink`
    #[serde(default)]
    pub link: Option<String>,
    /// The signed-in user may change it (organizer, or guests may modify).
    #[serde(default = "yes")]
    pub editable: bool,
    /// The signed-in user organizes it (or it has no organizer: their own event).
    /// Otherwise it is an invitation, which is declined instead of deleted.
    #[serde(default = "yes")]
    pub organizer_self: bool,
    /// The signed-in user is a guest and has declined. Treated like a deletion.
    #[serde(default)]
    pub declined: bool,
    /// The signed-in user is a guest and has accepted: more than not having answered yet.
    #[serde(default)]
    pub accepted: bool,
    /// Kaboome's own event that invites its `attendees`: they are written to the
    /// provider and notified of creation, changes and cancellation. Every other
    /// write goes out without notifications and without attendees.
    #[serde(default)]
    pub invite: bool,
    /// `extendedProperties.private`.
    pub private: BTreeMap<String, String>,
    pub updated: Timestamp,
}

fn yes() -> bool {
    true
}

impl RemoteEvent {
    pub fn new(id: String, start: Timestamp, end: Timestamp) -> Self {
        RemoteEvent {
            id,
            etag: String::new(),
            cancelled: false,
            summary: String::new(),
            description: String::new(),
            location: String::new(),
            start,
            end,
            all_day: false,
            busy: true,
            organizer: None,
            attendees: Vec::new(),
            conference: None,
            dial_in: Default::default(),
            ical_uid: None,
            link: None,
            editable: true,
            organizer_self: true,
            declined: false,
            accepted: false,
            invite: false,
            private: BTreeMap::new(),
            updated: Timestamp::UNIX_EPOCH,
        }
    }

    /// Kaboome's marker (`record`, `blocker`, `plain`), if this event is Kaboome's own.
    pub fn marker(&self) -> Option<&str> {
        self.private.get("kb").map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// 404
    NotFound,
    /// 409: the ID exists (possibly as a deleted event).
    Conflict,
    /// 412: the etag in If-Match is stale.
    PreconditionFailed,
    /// 410: the sync token expired; a full sync is needed.
    Gone,
    /// 403: this calendar (or event) may not be read or changed. Not a passing error
    /// like a rate limit.
    Refused(String),
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NotFound => f.write_str(&t!("api.notFound")),
            ApiError::Conflict => f.write_str(&t!("api.conflict")),
            ApiError::PreconditionFailed => f.write_str(&t!("api.stale")),
            ApiError::Gone => f.write_str(&t!("api.gone")),
            ApiError::Refused(m) | ApiError::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ApiError {}

pub struct Page {
    pub events: Vec<RemoteEvent>,
    pub next_sync_token: String,
}

/// A calendar an account could use for Kaboome (the user may write to it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarChoice {
    pub id: String,
    pub name: String,
    pub primary: bool,
}

/// One calendar provider (or several, see `Router`). Kaboome's calendars (`Account`) are logical: which
/// real calendar is behind one, and whether this device reaches it at all, is
/// the provider's business. Calendars a device does not reach are skipped; it
/// sees their events through the encrypted copies other devices keep.
pub trait CalendarApi {
    /// Whether this device reaches the account's calendar. Others are skipped.
    fn connected(&self, _account: Account) -> bool {
        true
    }
    /// Whether a second entry with an ID that is taken is refused. If not, two devices can
    /// write one within the same moment.
    fn unique_ids(&self, _cal: Cal) -> bool {
        true
    }
    /// Whether `get` tells a deleted entry from one that was never there. If not, a calendar
    /// made anew looks as if everything in it had been deleted.
    fn remembers_deletions(&self, _cal: Cal) -> bool {
        true
    }
    /// Which calendar of which login this device uses for the account, the same on
    /// every device that uses it. `None`: not known.
    fn binding(&self, _account: Account) -> Option<String> {
        None
    }
    /// Calendars of the account the user could choose from.
    fn calendars(&mut self, _account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        Ok(Vec::new())
    }
    /// Every calendar the user can read, shared ones included (other people's,
    /// a family calendar …): for context calendars, never written to.
    fn readable_calendars(&mut self, _account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        Ok(Vec::new())
    }
    /// Read only: the events of any readable calendar between `from` and `to`,
    /// recurring ones as single occurrences.
    fn read_window(
        &mut self,
        _account: Account,
        _calendar: &str,
        _from: Timestamp,
        _to: Timestamp,
    ) -> Result<Vec<RemoteEvent>, ApiError> {
        Ok(Vec::new())
    }
    /// `events.list` with `showDeleted=true`, `singleEvents=true`. Without a token:
    /// a full listing; with one: only what changed since, tombstones included.
    fn list(&mut self, cal: Cal, sync_token: Option<&str>) -> Result<Page, ApiError>;
    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError>;
    /// Creates with the client-chosen `ev.id`.
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError>;
    /// Replaces the event if `if_match` is its current etag. Also revives a deleted event.
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError>;
    /// Always with `sendUpdates=none`.
    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError>;
    /// Declines an invitation (the signed-in user is a guest, not the organizer).
    /// Afterwards the event is reported with `declined` (or as deleted).
    fn decline(&mut self, _cal: Cal, _id: &str, _if_match: &str) -> Result<(), ApiError> {
        Err(ApiError::Other(t!("api.declineUnsupported")))
    }
    /// Deletes an own event that invites guests and tells them it was cancelled.
    fn cancel(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.delete(cal, id, if_match)
    }
    /// The account's address book (Google contacts, Microsoft people). Only
    /// called when the user turned it on; needs the optional scopes.
    fn contacts(&mut self, _account: Account) -> Result<Vec<crate::people::Contact>, ApiError> {
        Ok(Vec::new())
    }
    /// When these people (plain addresses) are busy between `from` and `to`: times only.
    /// Who does not share that, or is not known to the provider, is left out. Tells the
    /// provider whom the user wants to meet, so only called when the user turned it on.
    fn guests_busy(
        &mut self,
        _account: Account,
        _who: &[String],
        _from: Timestamp,
        _to: Timestamp,
    ) -> Result<Vec<(Timestamp, Timestamp)>, ApiError> {
        Ok(Vec::new())
    }
}

/// Several providers behind one `CalendarApi`: each account has its own (Google
/// or Outlook, one login each). The data calendar belongs to the private account.
#[derive(Default)]
pub struct Router {
    pub accounts: BTreeMap<Account, Box<dyn CalendarApi>>,
    /// See `CalendarApi::binding`.
    pub bindings: BTreeMap<Account, String>,
}

impl Router {
    fn api(&mut self, cal: Cal) -> Result<&mut Box<dyn CalendarApi>, ApiError> {
        let a = cal.account();
        self.accounts.get_mut(&a).ok_or_else(|| ApiError::Other(t!("google.notSignedIn", account = a.as_str())))
    }
}

impl CalendarApi for Router {
    fn connected(&self, account: Account) -> bool {
        self.accounts.get(&account).is_some_and(|api| api.connected(account))
    }
    fn unique_ids(&self, cal: Cal) -> bool {
        self.accounts.get(&cal.account()).is_none_or(|api| api.unique_ids(cal))
    }
    fn remembers_deletions(&self, cal: Cal) -> bool {
        self.accounts.get(&cal.account()).is_some_and(|api| api.remembers_deletions(cal))
    }
    fn binding(&self, account: Account) -> Option<String> {
        self.bindings.get(&account).cloned()
    }
    fn calendars(&mut self, account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        self.api(Cal::Primary(account))?.calendars(account)
    }
    fn readable_calendars(&mut self, account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        self.api(Cal::Primary(account))?.readable_calendars(account)
    }
    fn read_window(
        &mut self,
        account: Account,
        calendar: &str,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<RemoteEvent>, ApiError> {
        self.api(Cal::Primary(account))?.read_window(account, calendar, from, to)
    }
    fn list(&mut self, cal: Cal, sync_token: Option<&str>) -> Result<Page, ApiError> {
        self.api(cal)?.list(cal, sync_token)
    }
    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError> {
        self.api(cal)?.get(cal, id)
    }
    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        self.api(cal)?.insert(cal, ev)
    }
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError> {
        self.api(cal)?.update(cal, ev, if_match)
    }
    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.api(cal)?.delete(cal, id, if_match)
    }
    fn decline(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.api(cal)?.decline(cal, id, if_match)
    }
    fn contacts(&mut self, account: Account) -> Result<Vec<crate::people::Contact>, ApiError> {
        self.api(Cal::Primary(account))?.contacts(account)
    }
    fn guests_busy(
        &mut self,
        account: Account,
        who: &[String],
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(Timestamp, Timestamp)>, ApiError> {
        self.api(Cal::Primary(account))?.guests_busy(account, who, from, to)
    }
    fn cancel(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.api(cal)?.cancel(cal, id, if_match)
    }
}

/// Where Google cuts an event's description.
const MOCK_DESCRIPTION_MAX: usize = 8192;
/// Where Google cuts the value of an extended property.
const MOCK_PROPERTY_MAX: usize = 1024;

/// File-backed mock of Google Calendar.
pub struct MockGoogle {
    path: PathBuf,
    state: MockState,
    /// Accounts this simulated device has no access to.
    pub unreachable: std::collections::BTreeSet<Account>,
}

#[derive(Default, Serialize, Deserialize)]
struct MockState {
    seq: u64,
    calendars: BTreeMap<String, BTreeMap<String, (u64, RemoteEvent)>>,
    /// What guests were told: `invite:<id>`, `update:<id>`, `cancel:<id>`.
    #[serde(default)]
    notices: Vec<String>,
    /// Per address, when it is busy.
    #[serde(default)]
    guests: BTreeMap<String, Vec<(Timestamp, Timestamp)>>,
    /// Whose busy times were asked for, and for which time.
    #[serde(default)]
    asked: Vec<(String, Timestamp, Timestamp)>,
}

impl MockGoogle {
    pub fn open(path: &Path) -> Result<Self, ApiError> {
        let state = match fs::read(path) {
            Ok(bytes) => ciborium::from_reader(bytes.as_slice()).map_err(|e| ApiError::Other(format!("Mock: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MockState::default(),
            Err(e) => return Err(ApiError::Other(format!("Mock {}: {e}", path.display()))),
        };
        Ok(MockGoogle { path: path.to_owned(), state, unreachable: Default::default() })
    }

    /// Everything currently stored, as Google would see it.
    pub fn events(&self, cal: Cal) -> Vec<RemoteEvent> {
        self.state.calendars.get(&cal.key()).map(|c| c.values().map(|(_, e)| e.clone()).collect()).unwrap_or_default()
    }

    /// What the guests of Kaboome's invitations were told, in order. For tests.
    pub fn notices(&self) -> Vec<String> {
        self.state.notices.clone()
    }

    /// A guest answers an invitation (sets their `status`). For tests.
    pub fn answer(&mut self, cal: Cal, id: &str, guest: &str, status: &str) -> Result<(), ApiError> {
        let mut ev = self.current(cal, id).cloned().ok_or(ApiError::NotFound)?;
        for a in ev.attendees.iter_mut().filter(|a| a.address.trim_start_matches("mailto:") == guest) {
            a.status = status.to_owned();
        }
        self.store(cal, ev).map(drop)
    }

    /// Somebody who shares when they are busy. For tests.
    pub fn set_guest_busy(&mut self, guest: &str, busy: Vec<(Timestamp, Timestamp)>) -> Result<(), ApiError> {
        self.state.guests.insert(guest.to_owned(), busy);
        self.save()
    }

    pub fn asked(&self) -> &[(String, Timestamp, Timestamp)] {
        &self.state.asked
    }

    /// Removes an event without a trace (no tombstone), as providers do when a
    /// change never reaches a delta listing. For tests.
    pub fn purge(&mut self, cal: Cal, id: &str) -> Result<(), ApiError> {
        if let Some(c) = self.state.calendars.get_mut(&cal.key()) {
            c.remove(id);
        }
        self.save()
    }

    fn save(&self) -> Result<(), ApiError> {
        let mut buf = Vec::new();
        ciborium::into_writer(&self.state, &mut buf).map_err(|e| ApiError::Other(e.to_string()))?;
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, buf).and_then(|_| fs::rename(&tmp, &self.path)).map_err(|e| ApiError::Other(e.to_string()))
    }

    fn store(&mut self, cal: Cal, mut ev: RemoteEvent) -> Result<RemoteEvent, ApiError> {
        if !(5..=1024).contains(&ev.id.len()) || !ev.id.chars().all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c))
        {
            return Err(ApiError::Other(t!("api.badEventId", id = format!("{:?}", ev.id))));
        }
        // Like Google: longer descriptions and extended properties are cut without a word.
        if let Some((i, _)) = ev.description.char_indices().nth(MOCK_DESCRIPTION_MAX) {
            ev.description.truncate(i);
        }
        for v in ev.private.values_mut() {
            if let Some((i, _)) = v.char_indices().nth(MOCK_PROPERTY_MAX) {
                v.truncate(i);
            }
        }
        self.state.seq += 1;
        let seq = self.state.seq;
        ev.etag = format!("\"{seq}\"");
        ev.updated = Timestamp::now();
        self.state.calendars.entry(cal.key()).or_default().insert(ev.id.clone(), (seq, ev.clone()));
        self.save()?;
        Ok(ev)
    }

    fn current(&self, cal: Cal, id: &str) -> Option<&RemoteEvent> {
        self.state.calendars.get(&cal.key())?.get(id).map(|(_, e)| e)
    }
}

impl CalendarApi for MockGoogle {
    fn guests_busy(
        &mut self,
        _account: Account,
        who: &[String],
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(Timestamp, Timestamp)>, ApiError> {
        self.state.asked.extend(who.iter().map(|w| (w.clone(), from, to)));
        self.save()?;
        let busy = who.iter().filter_map(|w| self.state.guests.get(w)).flatten();
        Ok(busy.filter(|(s, e)| *s < to && from < *e).copied().collect())
    }

    fn connected(&self, account: Account) -> bool {
        !self.unreachable.contains(&account)
    }

    fn binding(&self, account: Account) -> Option<String> {
        Some(format!("mock/{account}"))
    }

    fn list(&mut self, cal: Cal, sync_token: Option<&str>) -> Result<Page, ApiError> {
        let since = match sync_token {
            Some(t) => Some(t.parse::<u64>().map_err(|_| ApiError::Gone)?),
            None => None,
        };
        let events = self
            .state
            .calendars
            .get(&cal.key())
            .map(|c| {
                c.values()
                    .filter(|(seq, e)| match since {
                        Some(s) => *seq > s,
                        None => !e.cancelled,
                    })
                    .map(|(_, e)| e.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(Page { events, next_sync_token: self.state.seq.to_string() })
    }

    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError> {
        self.current(cal, id).cloned().ok_or(ApiError::NotFound)
    }

    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        if self.current(cal, &ev.id).is_some() {
            return Err(ApiError::Conflict);
        }
        if ev.invite {
            self.state.notices.push(format!("invite:{}", ev.id));
        }
        self.store(cal, RemoteEvent { cancelled: false, ..ev.clone() })
    }

    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError> {
        let cur = self.current(cal, &ev.id).ok_or(ApiError::NotFound)?;
        if cur.etag != if_match {
            return Err(ApiError::PreconditionFailed);
        }
        if ev.invite {
            let kind = if cur.cancelled { "invite" } else { "update" };
            self.state.notices.push(format!("{kind}:{}", ev.id));
        }
        self.store(cal, RemoteEvent { cancelled: false, ..ev.clone() })
    }

    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let cur = self.current(cal, id).ok_or(ApiError::NotFound)?;
        if cur.cancelled {
            return Ok(());
        }
        if cur.etag != if_match {
            return Err(ApiError::PreconditionFailed);
        }
        let tomb = RemoteEvent { cancelled: true, ..cur.clone() };
        self.store(cal, tomb).map(|_| ())
    }

    fn cancel(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        self.delete(cal, id, if_match)?;
        self.state.notices.push(format!("cancel:{id}"));
        self.save()
    }

    fn decline(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let cur = self.current(cal, id).ok_or(ApiError::NotFound)?;
        if cur.organizer_self {
            return Err(ApiError::Other("Mock: own events cannot be declined".into()));
        }
        if cur.etag != if_match {
            return Err(ApiError::PreconditionFailed);
        }
        let declined = RemoteEvent { declined: true, ..cur.clone() };
        self.store(cal, declined).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let mut b = [0u8; 8];
        crate::crypto::CryptoProvider::random(&crate::crypto::AwsLc, &mut b).unwrap();
        std::env::temp_dir().join(format!("kaboome-mock-{name}-{}", data_encoding::HEXLOWER.encode(&b)))
    }

    #[test]
    fn behaves_like_google() {
        let path = tmp("api");
        let mut g = MockGoogle::open(&path).unwrap();
        let t = Timestamp::UNIX_EPOCH;
        let ev = RemoteEvent::new("abcde12345".into(), t, t);

        let created = g.insert(Cal::Data, &ev).unwrap();
        assert_eq!(g.insert(Cal::Data, &ev), Err(ApiError::Conflict));
        let first = g.list(Cal::Data, None).unwrap();
        assert_eq!(first.events.len(), 1);

        // Another "device" opens the same file.
        let mut other = MockGoogle::open(&path).unwrap();
        let updated = other.update(Cal::Data, &ev, &created.etag).unwrap();
        assert_eq!(other.update(Cal::Data, &ev, &created.etag), Err(ApiError::PreconditionFailed));

        let mut g = MockGoogle::open(&path).unwrap();
        let delta = g.list(Cal::Data, Some(&first.next_sync_token)).unwrap();
        assert_eq!(delta.events.len(), 1);

        g.delete(Cal::Data, &ev.id, &updated.etag).unwrap();
        let after = g.list(Cal::Data, Some(&delta.next_sync_token)).unwrap();
        assert!(after.events[0].cancelled, "deletions arrive as tombstones");
        assert_eq!(g.insert(Cal::Data, &ev), Err(ApiError::Conflict), "deleted IDs stay taken");
        let tomb = g.get(Cal::Data, &ev.id).unwrap();
        assert!(!g.update(Cal::Data, &ev, &tomb.etag).unwrap().cancelled, "update revives");
        let _ = fs::remove_file(path);
    }
}
