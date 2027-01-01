//! One event with a record in two calendars (#274): moved on one device, and brought back at the
//! old place by an edit made on another, which did not reach the new one just then.
//!
//! Every device picks the same record (`Rank`) by what the two say themselves, never by what it
//! knows beyond that. The winner takes in the other one if this device still has the version both
//! were made from, is written, and only then the other one is deleted. Guests delete nothing.

use super::*;

/// The later one stays. A record of its own has one rank, whatever it is compared with: rules
/// for pairs went in a circle with three calendars, and three devices could delete all three.
type Rank<'a> = (u8, &'a str, &'a str, &'a str);

fn rank(r: &Read) -> Rank<'_> {
    let Place { moved, back, .. } = &r.record.place;
    let hlc = r.record.hlc.as_str();
    match moved {
        Some(m) if !back => (2, &m.at, "", &r.ev.id),
        // Says nothing: perhaps moved by a version up to 0.4.0.
        None if !back => (1, hlc, "", &r.ev.id),
        m => (0, m.as_ref().map_or("", |m| &m.at), hlc, &r.ev.id),
    }
}

/// A record as it is at the provider now.
struct Read {
    cal: Cal,
    ev: RemoteEvent,
    record: Record,
}

enum Found {
    Gone,
    /// Damaged, or this device cannot read it: nothing is decided with it.
    Unclear,
    There(Box<Read>),
}

/// The account of `like`, without losing the releases if it has that already.
fn at_place_of(i: &Item, like: &Item) -> Item {
    if i.account() == like.account() { i.clone() } else { i.clone().with_account(like.account()) }
}

fn is_hosted_by_other(i: &Item, me: &str) -> bool {
    matches!(i, Item::Event(e) if e.hosted_by_other(me))
}

impl Syncer<'_> {
    /// Notes the second record if `r` is in another calendar than the one this device knows, and
    /// both are there. An ordinary move otherwise.
    pub(super) fn finds_second(&mut self, r: &Record, cal: Cal, ev: &RemoteEvent, report: &Report) -> Result<bool> {
        let uid = r.item.uid();
        let Some(row) = self.row(uid)?.filter(|row| row.cal != cal && !row.is_tombstone()) else { return Ok(false) };
        if report.protected.contains(uid) || self.vault.is_pending(uid)? {
            return Ok(false);
        }
        if self.reaches(row.cal.account(), report) {
            match self.api.get(row.cal, &row.event_id) {
                Ok(e) if e.cancelled => return Ok(false),
                Err(ApiError::NotFound) => return Ok(false),
                Ok(_) => {
                    self.note_second(uid, cal, &ev.id)?;
                    return Ok(true);
                }
                Err(e) => {
                    let e = SyncError::from(e);
                    if !e.refused {
                        return Err(e);
                    }
                }
            }
        }
        // Nobody can tell yet whether the other one is still there.
        self.note_second(uid, row.cal, &row.event_id)?;
        Ok(false)
    }

    fn note_second(&self, uid: &str, cal: Cal, id: &str) -> Result<()> {
        let sql = "INSERT INTO second_records (uid, calendar, event_id) VALUES (?1, ?2, ?3)
                   ON CONFLICT (uid, calendar) DO UPDATE SET event_id = excluded.event_id";
        self.vault.db().execute(sql, params![uid, cal.key(), id])?;
        Ok(())
    }

    fn forget_second(&self, uid: &str, cal: Cal) -> Result<()> {
        let sql = "DELETE FROM second_records WHERE uid = ?1 AND calendar = ?2 AND says IS NULL";
        self.vault.db().execute(sql, params![uid, cal.key()])?;
        let sql = "UPDATE second_records SET event_id = '' WHERE uid = ?1 AND calendar = ?2";
        self.vault.db().execute(sql, params![uid, cal.key()])?;
        Ok(())
    }

    /// What the choices have to say. Only now, at the end: a sync that breaks off reports nothing,
    /// and the next one finds everything settled.
    pub(super) fn say_what_was_chosen(&mut self, report: &mut Report) -> Result<()> {
        let mut stmt = self.vault.db().prepare("SELECT says FROM second_records WHERE event_id = ''")?;
        for text in stmt.query_map([], |r| r.get::<_, Option<String>>(0))? {
            text?.unwrap_or_default().lines().for_each(|l| report.skip(l.to_owned()));
        }
        drop(stmt);
        self.vault.db().execute("DELETE FROM second_records WHERE event_id = ''", [])?;
        Ok(())
    }

    /// Keeps the version last known at a place the item leaves or is brought back to.
    pub(super) fn keep_base(&self, uid: &str, base: &Item, hlc: &str) -> Result<()> {
        self.vault.db().execute(
            "INSERT OR REPLACE INTO kept_base (uid, path, ics, hlc) VALUES (?1, ?2, ?3, ?4)",
            params![uid, base.rel_path(), base.to_ics(self.vault.tz()), hlc],
        )?;
        Ok(())
    }

    fn kept_base(&self, uid: &str) -> Result<Option<(Item, String)>> {
        let get = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?));
        let sql = "SELECT path, ics, hlc FROM kept_base WHERE uid = ?1";
        let Some((path, ics, hlc)) = self.vault.db().query_row(sql, params![uid], get).optional()? else {
            return Ok(None);
        };
        Ok(Item::from_ics(&ics, &path, self.vault.tz()).ok().map(|i| (i, hlc)))
    }

    /// The sync broke off after hearing of a deletion that was a move: the edit made here is
    /// still merged with it, against the version the mover had seen.
    pub(super) fn recall_base(&self, uid: &str, r: &Record, report: &mut Report) -> Result<()> {
        let seen = r.place.moved.as_ref().and_then(|m| m.seen.as_ref());
        if seen.is_none() || report.left.contains_key(uid) || self.row(uid)?.is_some_and(|r| r.holds_a_record()) {
            return Ok(());
        }
        if let Some(base) = self.kept_base(uid)?.filter(|(_, h)| Some(h) == seen) {
            self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
            report.left.insert(uid.to_owned(), Left { base, hidden: None });
        }
        Ok(())
    }

    /// Before anything is sent: where this device knows of two records, one is chosen.
    pub(super) fn settle_second_records(&mut self, now: &dyn Fn() -> Timestamp, report: &mut Report) -> Result<()> {
        let mut stmt =
            self.vault.db().prepare("SELECT uid, calendar, event_id FROM second_records WHERE event_id <> ''")?;
        let noted = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let noted: Vec<(String, String, String)> = noted.collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        for (uid, cal, id) in noted {
            let Some(cal) = Cal::from_key(&cal) else { continue };
            let known = self.row(&uid)?.map(|r| r.cal);
            if ![Some(cal), known].iter().flatten().all(|c| self.reaches(c.account(), report)) {
                continue;
            }
            match self.settle(&uid, cal, &id, now, report) {
                Err(e) if e.refused => {
                    let names = [Some(cal), known].into_iter().flatten().map(|c| self.vault.account_label(c.account()));
                    report.skipped.push(format!("{}, {uid}: {e}", names.collect::<Vec<_>>().join(" / ")));
                }
                done => done?,
            }
        }
        Ok(())
    }

    fn read_record(&mut self, cal: Cal, id: &str) -> Result<Found> {
        let ev = match self.api.get(cal, id) {
            Ok(ev) if !ev.cancelled => ev,
            Ok(_) | Err(ApiError::NotFound) => return Ok(Found::Gone),
            Err(e) => return Err(e.into()),
        };
        let group = match cal {
            Cal::Data => None,
            Cal::Primary(g) => match self.group_keys(g)? {
                Some(keys) => Some((g, keys)),
                None => return Ok(Found::Unclear),
            },
        };
        let key = group.as_ref().map_or(self.keys, |(_, k)| k).key_id();
        if ev.marker() != Some(RECORD) || Sealer::key_id_of(&ev.description).is_some_and(|k| k != key) {
            return Ok(Found::Unclear);
        }
        let opened = match group {
            None => self.try_open_with(self.keys, RECORD, &ev)?,
            Some((g, _)) => self.open_group_record(g, &ev)?,
        };
        Ok(match opened {
            Ok(mut record) => {
                record.item = without_acks(cal, record.item);
                Found::There(Box::new(Read { cal, ev, record }))
            }
            Err(_) => Found::Unclear,
        })
    }

    /// `cal` and `id`: the record besides the one in `remote`.
    fn settle(
        &mut self,
        uid: &str,
        cal: Cal,
        id: &str,
        now: &dyn Fn() -> Timestamp,
        report: &mut Report,
    ) -> Result<()> {
        let mut told = false;
        for _ in 0..4 {
            if self.vault.held(now())?.contains(uid) {
                report.held = true;
                return Ok(());
            }
            // Until the review nothing is decided.
            if report.protected.contains(uid) || report.put_off.contains_key(uid) || self.vault.is_pending(uid)? {
                return Ok(());
            }
            let row = self.row(uid)?;
            // Damaged, or to be sealed anew: that comes first.
            if row.as_ref().is_some_and(|r| r.cal == cal || (r.base.is_none() && !r.is_tombstone())) {
                return Ok(());
            }
            let other = match self.read_record(cal, id)? {
                Found::There(o) => *o,
                Found::Gone => return self.forget_second(uid, cal),
                Found::Unclear => return Ok(()),
            };
            // The one known here is gone: the other one is the event.
            let Some(row) = row.filter(|r| r.base.is_some()) else {
                self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                self.apply_only_record(other.record, cal, &other.ev, report)?;
                return self.forget_second(uid, cal);
            };
            let known = match self.read_record(row.cal, &row.event_id)? {
                Found::There(k) => *k,
                Found::Gone => {
                    self.apply_only_record(other.record, cal, &other.ev, report)?;
                    return self.forget_second(uid, cal);
                }
                Found::Unclear => return Ok(()),
            };
            if known.ev.etag != row.etag {
                self.apply_only_record(known.record, row.cal, &known.ev, report)?;
                continue;
            }
            let me = self.member_tag();
            if is_hosted_by_other(&known.record.item, &me) || is_hosted_by_other(&other.record.item, &me) {
                if rank(&other) > rank(&known) {
                    self.note_second(uid, row.cal, &row.event_id)?;
                    self.apply_only_record(other.record, cal, &other.ev, report)?;
                    self.forget_second(uid, cal)?;
                }
                return Ok(());
            }
            // An older version dropped what this device knows of the place. The others cannot
            // know it, so it goes into the record first. (Once: it may not fit in.)
            let place = self.place(uid, row.cal)?;
            let said = &known.record.place;
            if !told && ((place.moved.is_some() && said.moved.is_none()) || (place.back && !said.back)) {
                told = true;
                let version = (known.record.item, known.record.hlc);
                if let Outcome::Pushed = self.push_record(uid, Some(version), Some(row))? {
                    report.pushed += 1;
                }
                continue;
            }
            let Some(local) = self.vault.item_with_clock(uid)? else {
                // Deleted here. An edit this device has not seen beats that.
                let same = at_place_of(&other.record.item, &known.record.item) == known.record.item;
                if !same {
                    self.note_second(uid, row.cal, &row.event_id)?;
                    self.apply_only_record(other.record, cal, &other.ev, report)?;
                    return Ok(());
                }
                if self.delete_second(uid, &other, report)? {
                    return Ok(());
                }
                continue;
            };
            let known_wins = rank(&known) > rank(&other);
            let (winner, loser) = if known_wins { (known, other) } else { (other, known) };
            // If the sync ends in between, both are still known.
            self.note_second(uid, loser.cal, &loser.ev.id)?;
            if self.write_winner(uid, &winner, &loser, &row, local, report)?
                && self.delete_second(uid, &loser, report)?
            {
                return self.forget_second(uid, winner.cal);
            }
        }
        Ok(())
    }

    /// Returns whether it is gone. If not, it was changed meanwhile.
    fn delete_second(&mut self, uid: &str, r: &Read, report: &mut Report) -> Result<bool> {
        match self.api.delete(r.cal, &r.ev.id, &r.ev.etag) {
            Ok(()) => report.deleted_remote += 1,
            Err(ApiError::NotFound) => {}
            Err(ApiError::PreconditionFailed) => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        self.forget_second(uid, r.cal)?;
        Ok(true)
    }

    /// Puts the loser and what was edited here into the winner. `row`: the record this device
    /// knew, one of the two. Returns whether it was written.
    fn write_winner(
        &mut self,
        uid: &str,
        winner: &Read,
        loser: &Read,
        row: &Row,
        local: (Item, String),
        report: &mut Report,
    ) -> Result<bool> {
        let (w, l) = (&winner.record, &loser.record);
        let tz = self.vault.tz().clone();
        let group = match winner.cal {
            Cal::Primary(g) => Some(g),
            Cal::Data => None,
        };
        let there = at_place_of(&l.item, &w.item);
        let contained = w.place.merged == Some((loser.ev.id.clone(), loser.ev.etag.clone()));
        // Both have to be made from the very version this device kept. After a damage a record
        // may lack what that version had.
        let seen = w.place.moved.as_ref().filter(|_| !w.place.back).and_then(|m| m.seen.as_ref());
        let base = self.kept_base(uid)?.filter(|(_, h)| {
            seen == Some(h) && l.place.back && l.place.from.as_ref() == Some(h) && w.over.is_none() && l.over.is_none()
        });
        let (mut lost, mut hidden) = (false, false);
        let both = if contained {
            w.item.clone()
        } else if let Some((b, _)) = base {
            let b = at_place_of(&without_acks(winner.cal, b), &w.item);
            merge(Some(&b), (&w.item, &w.hlc), (&there, &l.hlc), &tz)
        } else {
            lost = there != w.item;
            let mut item = w.item.clone();
            hidden = only_what_both_show(&mut item, &l.item, group.is_some());
            item
        };
        // What was edited here and not sent yet, seen from the record known here.
        let (mut mine, clock) = local.clone();
        let acks = if row.cal == Cal::Data { Vec::new() } else { take_acks(&mut mine) };
        let known = row.base.as_ref().expect("neither damaged nor only a tombstone");
        let edited = mine != *known;
        let newest = if both == w.item { &w.hlc } else { (&w.hlc).max(&l.hlc) };
        let all = if edited {
            let [b, m] = [known, &mine].map(|i| at_place_of(i, &w.item));
            merge(Some(&b), (&m, &clock), (&both, newest), &tz)
        } else {
            both
        };
        let all = without_acks(winner.cal, all);

        // Written also if nothing changes, and never left out as needless: another device may
        // have found the other one better, before an older version changed this one, and be about
        // to delete this one. Its etag must be a new one by then.
        let hlc = if all == w.item { w.hlc.clone() } else { self.vault.tick()? };
        let keys = match group {
            Some(g) => self.group_keys(g)?,
            None => None,
        };
        let keys = keys.as_ref().unwrap_or(self.keys);
        let sealed = match group {
            Some(_) => all.clone().with_account(Account::new(group::PLACEHOLDER).expect("valid id")),
            None => all.clone(),
        };
        // It is no longer told what the mover had seen: compared with that once more, something
        // taken out of the winner since would come back.
        let place = Place {
            moved: w.place.moved.clone().map(|m| Moved { seen: None, ..m }),
            merged: Some((loser.ev.id.clone(), loser.ev.etag.clone())),
            ..w.place.clone()
        };
        let ev = self.seal_version(keys, &winner.ev.id, &sealed, &hlc, w.over.as_ref(), &place, group.is_some())?;
        // Noted before: written once, the winner says that it has taken in the other one.
        if !contained {
            let title = all.summary();
            let account = self.vault.account_label(w.item.account());
            let lost = lost.then(|| t!("sync.twoRecords", title = title, account = account));
            let hidden = hidden.then(|| t!("sync.twoRecordsHidden", title = title));
            let says: Vec<String> = lost.into_iter().chain(hidden).collect();
            let sql = "UPDATE second_records SET says = ?3 WHERE uid = ?1 AND calendar = ?2";
            let says = Some(says.join("\n")).filter(|s| !s.is_empty());
            self.vault.db().execute(sql, params![uid, loser.cal.key(), says])?;
        }
        let saved = match self.api.update(winner.cal, &ev, &winner.ev.etag) {
            Ok(saved) => saved,
            Err(ApiError::PreconditionFailed | ApiError::Conflict | ApiError::NotFound) => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        report.pushed += 1;

        let gate = self.vault.exclusive();
        let Some((now, now_hlc)) = self.vault.item_with_clock(uid)? else {
            // Deleted here just now: that goes to the record chosen.
            self.take_place(uid, winner, &saved.etag, &all, &hlc, &place)?;
            return Ok(true);
        };
        let mut item = with_acks(all.clone(), acks);
        // Moved here, and not sent yet: that comes next.
        if mine.account() != known.account() {
            item = item.with_account(mine.account());
        }
        let (item, clock) = if now == local.0 {
            let clock = if item == all { hlc.clone() } else { self.vault.tick()? };
            (item, clock)
        } else {
            (merge(Some(&local.0), (&now, &now_hlc), (&item, &hlc), &tz), self.vault.tick()?)
        };
        // The item first: with the row alone, it would pass for an edit of the winner.
        self.vault.observe(&w.hlc)?;
        self.vault.put_synced(&item, &clock)?;
        self.take_place(uid, winner, &saved.etag, &all, &hlc, &place)?;
        drop(gate);
        report.merged += 1;
        Ok(true)
    }

    fn take_place(&self, uid: &str, winner: &Read, etag: &str, item: &Item, hlc: &str, place: &Place) -> Result<()> {
        self.set_row(uid, winner.cal, &winner.ev.id, etag, Some(item), hlc)?;
        self.set_written_over(uid, winner.record.over.as_ref())?;
        self.set_place(uid, winner.cal, place)?;
        self.forget_moves(uid, winner.cal)
    }
}

/// Without a version to compare with, nobody can tell which of the two took details back.
fn only_what_both_show(item: &mut Item, other: &Item, group: bool) -> bool {
    let (Item::Event(e), Item::Event(o)) = (&mut *item, other) else { return false };
    if group {
        return !e.encrypt && o.encrypt && hide(item, true);
    }
    let before = e.released.len();
    e.released.retain(|r| o.released.contains(r));
    e.released.len() < before
}
