//! Invitations of an event whose record was damaged (#260).
//!
//! The damaged record may have held a change that the guests have got already. This device
//! does not know it until the one that made it syncs again, but it sees that the invitation
//! in the calendar shows something else. So only what was changed *here* is sent; the rest
//! stays as it stands there.

use super::*;

/// What to do with an invitation that is not as the event says.
pub(super) enum Differs {
    /// Send it. `Some`: to note once it is sent, see `Syncer::note_shown`.
    Send(Option<Shown>),
    /// Nothing of it was changed here.
    Leave,
    /// Changed since the pull: with the next sync.
    Later,
}

/// Fingerprints of title, text, place, time and guests.
type Parts = [String; 5];

/// What the guests were shown, as far as this device decides it.
pub(super) struct Shown {
    /// What was known of the damages then: the last one, and the clocks of the versions before.
    heard: String,
    /// A part that is still like this was not changed here.
    parts: Parts,
}

/// Guests without their answers, which are not Kaboome's to decide.
pub(super) fn guests(ev: &RemoteEvent) -> String {
    let mut guests: Vec<String> = (ev.attendees.iter())
        .map(|a| format!("{}/{}", a.address.trim_start_matches("mailto:").to_lowercase(), a.optional))
        .collect();
    guests.sort();
    guests.join(",")
}

/// Takes one part of an invitation over from another version of it.
fn take(ev: &mut RemoteEvent, part: usize, from: &RemoteEvent) {
    match part {
        0 => ev.summary.clone_from(&from.summary),
        1 => ev.description.clone_from(&from.description),
        2 => ev.location.clone_from(&from.location),
        3 => (ev.start, ev.end, ev.all_day, ev.busy) = (from.start, from.end, from.all_day, from.busy),
        _ => ev.attendees.clone_from(&from.attendees),
    }
}

impl Syncer<'_> {
    fn parts(&self, ev: &RemoteEvent) -> Parts {
        let time = format!("{} {} {} {}", ev.start.as_second(), ev.end.as_second(), ev.all_day, ev.busy);
        [ev.summary.clone(), ev.description.clone(), ev.location.clone(), time, guests(ev)]
            .map(|text| data_encoding::HEXLOWER.encode(&self.provider.sha384(text.as_bytes())[..16]))
    }

    /// `ev` is the invitation of `e` as this device would send it; what it must leave as it
    /// is, is put in. `etag`: of the one it knows in the calendar, which says the `same` or not.
    pub(super) fn after_damage(
        &mut self,
        cal: Cal,
        e: &Event,
        ev: &mut RemoteEvent,
        etag: &str,
        same: bool,
    ) -> Result<Differs> {
        let Some(row) = self.row(&e.uid)? else { return Ok(Differs::Send(None)) };
        if row.over.is_some() {
            return Ok(Differs::Leave); // found just now: first the record
        }
        let Some(over) = row.written_over else { return Ok(Differs::Send(None)) };
        let mine = self.parts(ev);
        let clocks = over.contains.iter().map(|c| c.newest.as_ref().map_or("", |(_, hlc)| hlc));
        let heard = std::iter::once(over.damage.as_str()).chain(clocks).collect::<Vec<_>>().join(" ");
        let noted = self.shown(&e.uid)?;
        if same {
            if !noted.is_some_and(|n| n.heard == heard && n.parts == mine) {
                self.note_shown(&e.uid, &Shown { heard, parts: mine })?;
            }
            return Ok(Differs::Send(None));
        }
        let there = match self.api.get(cal, &ev.id) {
            Ok(there) if !there.cancelled => there,
            Ok(_) | Err(ApiError::NotFound) => return Ok(Differs::Send(None)),
            Err(e) => return Err(e.into()),
        };
        if there.etag != etag {
            return Ok(Differs::Later);
        }
        // News of the damage, or of what was there before it: a part that is as in such a version
        // is no change since. If the invitation is older than that version, it is only behind.
        let news = noted.as_ref().is_none_or(|n| n.heard != heard);
        let written = parse_hlc(&google_clock(&there)).0;
        let mut before = Vec::new();
        for c in over.contains.iter().filter(|_| news) {
            if let Some((Item::Event(k), hlc)) = &c.newest
                && k.invite.is_native()
                && written > parse_hlc(hlc).0
            {
                before.push(self.parts(&self.invite_event(k, &ev.id)));
            }
        }
        let mut known = noted.map(|n| n.parts).unwrap_or_default();
        for (n, part) in mine.iter().enumerate() {
            if before.iter().any(|b| b[n] == *part) {
                known[n].clone_from(part);
            }
        }
        let shown = self.parts(&there);
        let mut changed = false;
        for (n, mine) in mine.into_iter().enumerate() {
            if mine != shown[n] && mine == known[n] {
                take(ev, n, &there);
            } else {
                changed |= mine != shown[n];
                known[n] = mine;
            }
        }
        if !changed {
            self.note_shown(&e.uid, &Shown { heard, parts: known })?;
            return Ok(Differs::Leave);
        }
        ev.private.remove(SENT);
        let sent = self.invite_fingerprint(ev);
        ev.private.insert(SENT.into(), sent);
        Ok(Differs::Send(Some(Shown { heard, parts: known })))
    }

    fn shown(&self, uid: &str) -> Result<Option<Shown>> {
        let sql = "SELECT heard, parts FROM shown_to_guests WHERE uid = ?1";
        let get = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?));
        let raw: Option<(String, String)> = self.vault.db().query_row(sql, params![uid], get).optional()?;
        Ok(raw.and_then(|(heard, parts)| {
            let parts = parts.split(' ').map(str::to_owned).collect::<Vec<_>>().try_into().ok()?;
            Some(Shown { heard, parts })
        }))
    }

    pub(super) fn note_shown(&self, uid: &str, shown: &Shown) -> Result<()> {
        self.vault.db().execute(
            "INSERT OR REPLACE INTO shown_to_guests (uid, heard, parts) VALUES (?1, ?2, ?3)",
            params![uid, shown.heard, shown.parts.join(" ")],
        )?;
        Ok(())
    }
}
