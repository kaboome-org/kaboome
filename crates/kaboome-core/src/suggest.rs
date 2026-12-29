//! What a guest of a group event would like to change. Only the host's devices
//! change such an event, so the guest's edit travels as a suggestion (see
//! `sync.rs`, record `suggest`) and waits in the host's review like any other
//! change in the folder. See ARCHITECTURE.md › Groups.

use jiff::Timestamp;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::crypto::{AwsLc, CryptoProvider};
use crate::model::{Account, Event, Item};
use crate::vault::{Change, Result, Vault};

/// The fields a guest may suggest, only those they changed. Guests, host,
/// repetition and above all who gets to read the event are not among them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Start, end and whether it takes whole days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<(Timestamp, Timestamp, bool)>,
}

impl Edit {
    pub fn between(before: &Event, after: &Event) -> Edit {
        let text = |b: &String, a: &String| (a != b).then(|| a.clone());
        let time = |e: &Event| (e.start, e.end, e.all_day);
        Edit {
            summary: text(&before.summary, &after.summary),
            location: text(&before.location, &after.location),
            description: text(&before.description, &after.description),
            time: (time(before) != time(after)).then(|| time(after)),
        }
    }

    /// This edit on top of an earlier one the host has not decided on yet.
    pub fn over(self, earlier: Edit) -> Edit {
        Edit {
            summary: self.summary.or(earlier.summary),
            location: self.location.or(earlier.location),
            description: self.description.or(earlier.description),
            time: self.time.or(earlier.time),
        }
    }

    /// The event with the suggested fields; `None` if that changes nothing or
    /// makes no valid event.
    pub fn apply(&self, to: &Event) -> Option<Event> {
        let mut e = to.clone();
        if let Some((start, end, all_day)) = self.time {
            if end <= start {
                return None;
            }
            // A series takes its marks and left-out occurrences along.
            e.shift(start.duration_since(e.start));
            (e.end, e.all_day) = (end, all_day);
        }
        if let Some(s) = &self.summary {
            if s.trim().is_empty() {
                return None;
            }
            e.summary.clone_from(s);
        }
        if let Some(l) = &self.location {
            e.location.clone_from(l);
        }
        if let Some(d) = &self.description {
            e.description.clone_from(d);
        }
        (e != *to).then_some(e)
    }
}

/// A suggestion as received by a device of the host.
#[derive(Debug, Clone)]
pub struct Suggestion {
    pub group: Account,
    /// The record in the group's calendar.
    pub event_id: String,
    pub etag: String,
    pub uid: String,
    /// The guest who made it (see `group::member_tag`).
    pub tag: String,
    pub edit: Edit,
    /// Fingerprint of the change it became in the review; `None`: not there yet.
    pub offered: Option<String>,
}

impl Vault {
    /// Fingerprint of a change in the review: exactly this one is the guest's.
    fn change_fingerprint(&self, before: &Event, after: &Event) -> String {
        let ics = |e: &Event| Item::Event(e.clone()).to_ics(self.tz());
        let text = format!("{}\0{}", ics(before), ics(after));
        data_encoding::HEXLOWER.encode(&AwsLc.sha384(text.as_bytes())[..16])
    }

    pub fn suggestions(&self) -> Result<Vec<Suggestion>> {
        let mut stmt = self.db().prepare(
            "SELECT account, event_id, etag, uid, tag, edit, offered FROM suggestions ORDER BY account, event_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let (account, edit): (String, Vec<u8>) = (r.get(0)?, r.get(5)?);
            let (event_id, etag, uid, tag, offered) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(6)?);
            Ok((account, edit, event_id, etag, uid, tag, offered))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (account, edit, event_id, etag, uid, tag, offered) = row?;
            let Some(group) = Account::new(&account) else { continue };
            let edit = ciborium::from_reader(edit.as_slice()).unwrap_or_default();
            out.push(Suggestion { group, event_id, etag, uid, tag, edit, offered });
        }
        Ok(out)
    }

    pub(crate) fn save_suggestion(&self, s: &Suggestion) -> Result<()> {
        let mut edit = Vec::new();
        ciborium::into_writer(&s.edit, &mut edit).map_err(|e| crate::vault::VaultError::Invalid(e.to_string()))?;
        self.db().execute(
            "INSERT OR REPLACE INTO suggestions (account, event_id, etag, uid, tag, edit, offered)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![s.group.as_str(), s.event_id, s.etag, s.uid, s.tag, edit, s.offered],
        )?;
        Ok(())
    }

    pub(crate) fn forget_suggestion(&self, group: Account, event_id: &str) -> Result<()> {
        self.db().execute(
            "DELETE FROM suggestions WHERE account = ?1 AND event_id = ?2",
            params![group.as_str(), event_id],
        )?;
        Ok(())
    }

    /// Puts a suggestion into the review: the event as the guest would have it.
    pub(crate) fn offer_suggestion(&self, s: &mut Suggestion, before: &Event, after: &Event) -> Result<()> {
        // Remembered first: a change nobody can explain would stop the sync.
        s.offered = Some(self.change_fingerprint(before, after));
        self.save_suggestion(s)?;
        self.propose_update(&Item::Event(after.clone()))
    }

    /// The guest's suggestion behind a change in the review. Only if it is still
    /// exactly that: whatever else changed in the file is an ordinary edit.
    pub fn suggestion_of(&self, change: &Change) -> Result<Option<Suggestion>> {
        let Change::Modified { before: Item::Event(b), after: Item::Event(a) } = change else { return Ok(None) };
        let fp = self.change_fingerprint(b, a);
        Ok(self.suggestions()?.into_iter().find(|s| s.uid == a.uid && s.offered.as_ref() == Some(&fp)))
    }

    /// Who suggested a change in the review: the address first, as members choose
    /// their names freely.
    pub fn suggested_by(&self, change: &Change) -> Result<Option<String>> {
        let Some(s) = self.suggestion_of(change)? else { return Ok(None) };
        let member = self.members(s.group)?.into_iter().find(|m| m.tag == s.tag);
        Ok(Some(match member {
            Some(m) if !m.name.is_empty() => format!("{} ({})", m.email, m.name),
            Some(m) => m.email,
            None => s.tag,
        }))
    }
}
