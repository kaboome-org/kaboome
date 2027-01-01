//! Invitations of an event whose record was damaged (#260).
//!
//! The damaged record may have held a change that the guests have got already, and which this
//! device does not know until the one that made it syncs again. So an invitation says, sealed,
//! from which version of the record it was made. As long as that is one this device has not
//! heard of, it only sends what was changed *here* and leaves the rest as it stands in the
//! calendar. Once the record contains that version, the invitation is sent whole as ever.

use super::*;

/// Properties with the sealed `Vec<Made>`, in parts.
const MADE_FROM: &str = "kbv";

/// A version of a record: its stretch (see damages.rs) and its clock.
type Made = (String, String);

/// What to do with an invitation that is not as the event says.
pub(super) enum Differs {
    Send,
    /// Nothing of it was changed here.
    Leave,
    /// Changed since the pull: with the next sync.
    Later,
}

/// Guests without their answers, which are not Kaboome's to decide.
pub(super) fn guests(ev: &RemoteEvent) -> String {
    let mut guests: Vec<String> = (ev.attendees.iter())
        .map(|a| format!("{}/{}", a.address.trim_start_matches("mailto:").to_lowercase(), a.optional))
        .collect();
    guests.sort();
    guests.join(",")
}

/// Whether title, text, place, time and guests are the same in both.
fn same_parts(a: &RemoteEvent, b: &RemoteEvent) -> [bool; 5] {
    let time = |e: &RemoteEvent| (e.start, e.end, e.all_day, e.busy);
    [
        a.summary == b.summary,
        a.description == b.description,
        a.location == b.location,
        time(a) == time(b),
        guests(a) == guests(b),
    ]
}

/// Takes one of these parts over from another version of the invitation.
fn take(ev: &mut RemoteEvent, part: usize, from: &RemoteEvent) {
    match part {
        0 => ev.summary.clone_from(&from.summary),
        1 => ev.description.clone_from(&from.description),
        2 => ev.location.clone_from(&from.location),
        3 => (ev.start, ev.end, ev.all_day, ev.busy) = (from.start, from.end, from.all_day, from.busy),
        _ => ev.attendees.clone_from(&from.attendees),
    }
}

/// Whether the version this row stands for contains `made`.
fn contains(row: &Row, (stretch, hlc): &Made) -> bool {
    let over = row.written_over.as_ref();
    if over.map_or("", |o| &o.damage) == stretch {
        return row.hlc >= *hlc;
    }
    over.and_then(|o| o.contains.iter().find(|c| c.stretch == *stretch))
        .is_some_and(|c| c.newest.as_ref().is_none_or(|(_, newest)| newest >= hlc))
}

impl Syncer<'_> {
    /// Notes in the invitation from which version of `uid` it is made, besides `others`.
    pub(super) fn mark_made(&self, ev: &mut RemoteEvent, uid: &str, mut others: Vec<Made>) -> Result<()> {
        ev.private.retain(|k, _| !k.starts_with(MADE_FROM));
        if let Some(row) = self.row(uid)? {
            others.push((row.written_over.map_or_else(String::new, |o| o.damage), row.hlc));
        }
        let mut bytes = Vec::new();
        ciborium::into_writer(&others, &mut bytes).map_err(|e| SyncError::new(e.to_string()))?;
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        let sealed = sealer.seal(INVITE, &ev.id, &bytes)?;
        for (n, part) in sealed.as_bytes().chunks(PART_MAX).enumerate() {
            ev.private.insert(format!("{MADE_FROM}{n}"), String::from_utf8_lossy(part).into_owned());
        }
        Ok(())
    }

    /// Empty for one sent by a version up to 0.4.0, or sealed with a key that was given up.
    fn made_from(&self, ev: &RemoteEvent) -> Vec<Made> {
        let parts = (0..).map_while(|n| ev.private.get(&format!("{MADE_FROM}{n}")));
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        let bytes = sealer.open(INVITE, &ev.id, &parts.map(String::as_str).collect::<String>());
        bytes.ok().and_then(|b| ciborium::from_reader(b.as_slice()).ok()).unwrap_or_default()
    }

    /// Before the pull, when the difference to the last known version is still what the user did
    /// here: notes which parts of sent invitations that concerns.
    pub(super) fn note_invite_edits(&self) -> Result<()> {
        for (uid, item) in self.vault.snapshot_shared()?.iter() {
            let Item::Event(e) = item else { continue };
            if e.origin != Origin::Local || !e.invite.is_native() {
                continue;
            }
            let Some(row) = self.row(uid)? else { continue };
            let Some(Item::Event(known)) = row.last_known() else { continue };
            let same = same_parts(&self.invite_event(e, ""), &self.invite_event(known, ""));
            let changed = (0..5).filter(|n| !same[*n]).fold(0, |bits, n| bits | 1 << n);
            if changed != 0 {
                self.vault.db().execute(
                    "INSERT INTO invite_edits (uid, parts) VALUES (?1, ?2)
                     ON CONFLICT(uid) DO UPDATE SET parts = parts | excluded.parts",
                    params![uid, changed],
                )?;
            }
        }
        Ok(())
    }

    /// The guests have got what was changed here.
    pub(super) fn forget_invite_edits(&self, uid: &str) -> Result<()> {
        self.vault.db().execute("DELETE FROM invite_edits WHERE uid = ?1", params![uid])?;
        Ok(())
    }

    /// `ev` is the invitation of `uid` as this device would send it; what it must leave as it
    /// is, is put in. `etag`: of the one it knows in the calendar.
    pub(super) fn after_damage(&mut self, cal: Cal, uid: &str, ev: &mut RemoteEvent, etag: &str) -> Result<Differs> {
        let Some(row) = self.row(uid)? else { return Ok(Differs::Send) };
        if row.over.is_some() {
            return Ok(Differs::Leave); // found just now: first the record
        }
        if row.written_over.is_none() {
            return Ok(Differs::Send);
        }
        let there = match self.api.get(cal, &ev.id) {
            Ok(there) if !there.cancelled => there,
            Ok(_) | Err(ApiError::NotFound) => return Ok(Differs::Send),
            Err(e) => return Err(e.into()),
        };
        let unheard: Vec<Made> = self.made_from(&there).into_iter().filter(|m| !contains(&row, m)).collect();
        if unheard.is_empty() {
            return Ok(Differs::Send);
        }
        if there.etag != etag {
            return Ok(Differs::Later);
        }
        let edited: u8 = (self.vault.db())
            .query_row("SELECT parts FROM invite_edits WHERE uid = ?1", params![uid], |r| r.get(0))
            .optional()?
            .unwrap_or(0);
        let mut send = false;
        for (n, same) in same_parts(ev, &there).into_iter().enumerate() {
            if edited & 1 << n == 0 {
                take(ev, n, &there);
            } else {
                send |= !same;
            }
        }
        if !send {
            self.forget_invite_edits(uid)?;
            return Ok(Differs::Leave);
        }
        self.mark_made(ev, uid, unheard)?;
        ev.private.remove(SENT);
        let sent = self.invite_fingerprint(ev);
        ev.private.insert(SENT.into(), sent);
        Ok(Differs::Send)
    }
}
