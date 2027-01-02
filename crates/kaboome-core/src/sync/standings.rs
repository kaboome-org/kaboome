//! Standing meetings between the user's devices and towards the guests (#277).
//!
//! `standing::decide` says what to do; this does it, always in the same order:
//! 1. the claim of the invitation: which calendar sends it,
//! 2. the record of the week, only if nobody has changed it since it was read,
//! 3. the event, an ordinary own one, whose invitation the rest of the sync sends,
//! 4. the record again, once the event is at the provider: it has followed.
//!
//! So only one device places or moves, and one that stops in between leaves behind what
//! another can finish. Both kinds of records are unknown to older versions, which ignore them.

use super::*;
use crate::standing::{self, Fate, Heard, Kept, Look, Standing, Step, Terms, Week, WeekOf, Why};
use jiff::civil::Date;

pub(super) const STANDING: &str = "standing";
pub(super) const WEEK: &str = "standing-week";
/// Invitations of others the user has accepted (UIDs, on this device only): a meeting gives way
/// to them, not to those without an answer.
const ACCEPTED: &str = "accepted-invitations";
/// How long the record of a week is kept after it.
const KEEP_WEEKS: i64 = 28;
/// How many weeks before that are looked through for claims left over.
const TIDY_WEEKS: i64 = 52;

/// What came of writing a record.
enum Written {
    Yes,
    /// Another device was faster: its version is taken over, and looked at next time.
    No,
}

impl Syncer<'_> {
    fn week_id(&self, uid: &str, monday: Date) -> String {
        self.keys.opaque_id(self.provider, WEEK, &[uid, &monday.to_string()])
    }

    fn standing_id(&self, uid: &str) -> String {
        self.keys.opaque_id(self.provider, STANDING, &[uid])
    }

    pub(super) fn note_accepted(&self, uid: &str, ev: &RemoteEvent) -> Result<()> {
        self.set_listed(ACCEPTED, uid, ev.accepted && !ev.cancelled)
    }

    // ---- Receiving ---------------------------------------------------------------

    pub(super) fn receive_standing(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        // Only Kaboome's own cleaning up would delete it, and terms are never cleaned up.
        let known = self.vault.kept_standings()?.into_iter().find(|k| self.standing_id(&k.mine.uid) == ev.id);
        let theirs = match self.open_kept::<Standing>(STANDING, ev, report)? {
            Found::Record(s) if self.standing_id(&s.uid) == ev.id => Some(s),
            Found::Locked => {
                if let Some(mut k) = known {
                    k.locked = true;
                    self.vault.keep_standing(&k)?;
                }
                return Ok(());
            }
            _ => None,
        };
        for hlc in theirs.iter().flat_map(Standing::clocks) {
            self.vault.observe(hlc)?;
        }
        let _gate = self.vault.exclusive();
        let mut kept = match (known, &theirs) {
            (Some(k), _) => k,
            (None, Some(t)) => Kept::new(t.clone()),
            // Not readable, and nothing here to put in its place.
            (None, None) => return Ok(()),
        };
        if let Some(t) = &theirs {
            kept.mine.merge(t);
        }
        (kept.there, kept.locked) = (Some((ev.etag.clone(), theirs)), false);
        Ok(self.vault.keep_standing(&kept)?)
    }

    pub(super) fn receive_week(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        let known = self.vault.kept_week(&ev.id)?;
        let theirs = match self.open_kept::<WeekOf>(WEEK, ev, report)? {
            Found::Gone => return Ok(self.vault.drop_week(&ev.id)?),
            Found::Record(w) if self.week_id(&w.standing, w.monday) == ev.id => Some(w),
            Found::Locked => {
                if let Some(mut k) = known {
                    k.locked = true;
                    self.vault.keep_week(&ev.id, &k)?;
                }
                return Ok(());
            }
            _ => None,
        };
        let _gate = self.vault.exclusive();
        let mut kept = match (known, &theirs) {
            (Some(k), _) => k,
            (None, Some(t)) => Kept::new(t.clone()),
            (None, None) => return Ok(()),
        };
        if let Some(t) = &theirs {
            kept.mine.week = kept.mine.week.merge(t.week.clone());
        }
        (kept.there, kept.locked) = (Some((ev.etag.clone(), theirs)), false);
        Ok(self.vault.keep_week(&ev.id, &kept)?)
    }

    fn open_kept<T: serde::de::DeserializeOwned>(
        &mut self,
        marker: &str,
        ev: &RemoteEvent,
        report: &mut Report,
    ) -> Result<Found<T>> {
        if ev.cancelled {
            return Ok(Found::Gone);
        }
        // Of a device that did not know of the rotation: written over with the new key.
        if self.retired_key(ev)? {
            return Ok(Found::Unreadable);
        }
        if self.unknown_key(ev, None, report)? {
            return Ok(Found::Locked);
        }
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        match sealer.open(marker, &ev.id, &joined_envelope(ev)) {
            Ok(bytes) => match ciborium::from_reader(bytes.as_slice()) {
                Ok(record) => {
                    self.set_newer(&ev.id, false)?;
                    Ok(Found::Record(record))
                }
                Err(_) => {
                    self.leave_newer(Cal::Data, ev, report)?;
                    Ok(Found::Locked)
                }
            },
            Err(e) if is_damaged(&e) => {
                report.skip(t!("sync.damaged", entry = entry_context(Cal::Data, ev), error = e));
                Ok(Found::Unreadable)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// After a rotation of the own key: what is there is written over.
    pub(super) fn reseal_standings(&mut self) -> Result<()> {
        fn again<T>(k: &mut Kept<T>) {
            k.locked = false;
            if let Some((_, there)) = &mut k.there {
                *there = None;
            }
        }
        for mut k in self.vault.kept_standings()? {
            again(&mut k);
            self.vault.keep_standing(&k)?;
        }
        for (id, mut k) in self.vault.kept_weeks()? {
            again(&mut k);
            self.vault.keep_week(&id, &k)?;
        }
        Ok(())
    }

    // ---- Writing -----------------------------------------------------------------

    fn write_kept<T: Serialize>(
        &mut self,
        marker: &str,
        id: &str,
        there: Option<&str>,
        record: &T,
    ) -> Result<Option<String>> {
        let mut bytes = Vec::new();
        ciborium::into_writer(record, &mut bytes).map_err(|e| SyncError::new(e.to_string()))?;
        let ev = self.seal_bytes(marker, id, &bytes)?;
        let saved = match there {
            Some(etag) => self.api.update(Cal::Data, &ev, etag),
            None => self.api.insert(Cal::Data, &ev),
        };
        match saved {
            Ok(saved) => Ok(Some(saved.etag)),
            Err(ApiError::Conflict | ApiError::PreconditionFailed | ApiError::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// What stands there now. `false`: it was deleted, and may be written over with this etag.
    fn kept_at_provider(&mut self, id: &str) -> Result<Option<RemoteEvent>> {
        match self.api.get(Cal::Data, id) {
            Ok(ev) => Ok(Some(ev)),
            Err(ApiError::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn push_standings(&mut self, report: &mut Report) -> Result<()> {
        for kept in self.vault.kept_standings()? {
            let up_to_date = kept.there.as_ref().is_some_and(|(_, t)| t.as_ref() == Some(&kept.mine));
            if up_to_date || kept.locked {
                continue;
            }
            let id = self.standing_id(&kept.mine.uid);
            let etag = kept.there.as_ref().map(|(etag, _)| etag.as_str());
            match self.write_kept(STANDING, &id, etag, &kept.mine)? {
                Some(etag) => {
                    let _gate = self.vault.exclusive();
                    // It may have been edited meanwhile.
                    let mut now = self.vault.kept_standing(&kept.mine.uid)?.unwrap_or_else(|| kept.clone());
                    now.there = Some((etag, Some(kept.mine)));
                    self.vault.keep_standing(&now)?;
                    report.owned_written += 1;
                }
                // Merged now, written with the next sync.
                None => match self.kept_at_provider(&id)? {
                    Some(ev) if !ev.cancelled => self.receive_standing(&ev, report)?,
                    gone => {
                        let there = gone.map(|ev| (ev.etag, None));
                        self.vault.keep_standing(&Kept { there, ..kept })?;
                    }
                },
            }
        }
        Ok(())
    }

    /// An answer heard or a reply of the user, that is only known here. Also from a device that
    /// does not reach the calendar the invitations are sent from: another one acts on it.
    fn push_weeks(&mut self, report: &mut Report) -> Result<()> {
        for (id, mut kept) in self.vault.kept_weeks()? {
            if !kept.locked && kept.there.as_ref().is_none_or(|(_, t)| t.as_ref() != Some(&kept.mine)) {
                let week = kept.mine.week.clone();
                self.write_week(&id, &mut kept, week, report)?;
            }
        }
        Ok(())
    }

    /// Writes the record of a week, on the condition that it still is what this device read.
    fn write_week(&mut self, id: &str, kept: &mut Kept<WeekOf>, week: Week, report: &mut Report) -> Result<Written> {
        let next = WeekOf { week, ..kept.mine.clone() };
        let etag = kept.there.as_ref().map(|(etag, _)| etag.as_str());
        match self.write_kept(WEEK, id, etag, &next)? {
            Some(etag) => {
                (kept.there, kept.mine) = (Some((etag, Some(next.clone()))), next);
                self.vault.keep_week(id, kept)?;
                report.owned_written += 1;
                Ok(Written::Yes)
            }
            None => {
                match self.kept_at_provider(id)? {
                    Some(ev) if !ev.cancelled => self.receive_week(&ev, report)?,
                    // Deleted there, but not by this device: next time over it.
                    gone => {
                        kept.there = gone.map(|ev| (ev.etag, None));
                        self.vault.keep_week(id, kept)?;
                    }
                }
                Ok(Written::No)
            }
        }
    }

    // ---- Doing ----------------------------------------------------------------------

    /// Places, moves and cancels the meetings of the coming weeks. Before the items are sent,
    /// so that the invitations go out with the same sync.
    pub(super) fn reconcile_standings(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        self.push_standings(report)?;
        self.push_weeks(report)?;
        let kept = self.vault.kept_standings()?;
        if kept.is_empty() {
            return Ok(());
        }
        // While the last change can still be undone nobody is invited because of it.
        if self.settled(now, report)?.is_none() {
            return Ok(());
        }
        let groups = self.groups()?;
        for k in kept.into_iter().filter(|k| !k.locked) {
            let Some(terms) = k.mine.terms() else { continue };
            self.note_deleted(&k.mine, report)?;
            // Only who can send may decide. A group's guests are never invited by the provider.
            if !self.reaches(terms.account, report) || groups.contains(&terms.account) {
                continue;
            }
            // Nor from a calendar nobody has confirmed. To end it shows nobody anything.
            if !k.mine.is_ended() && !terms.sent_from(self.tag_of(terms.account).as_deref()) {
                continue;
            }
            let mut weeks: BTreeSet<Date> = terms.weeks(now).into_iter().collect();
            let known = self.vault.kept_weeks()?.into_iter().map(|(_, w)| w.mine);
            weeks.extend(known.filter(|w| w.standing == k.mine.uid).map(|w| w.monday));
            for monday in weeks {
                self.settle_week(&k.mine, &terms, monday, now, report)?;
            }
        }
        self.tidy_weeks(now, report)
    }

    /// The calendar at the provider this device uses for the account.
    fn tag_of(&self, account: Account) -> Option<String> {
        Some(crate::model::calendar_tag(self.provider, &self.api.binding(account)?))
    }

    /// The meetings this device must not send a first invitation for: the user has confirmed
    /// another calendar than the one it uses. What it has sent already it goes on updating.
    pub(super) fn meetings_sent_elsewhere(&self) -> Result<BTreeSet<String>> {
        let here: BTreeSet<String> = self
            .vault
            .kept_standings()?
            .into_iter()
            .filter(|k| k.mine.terms().is_some_and(|t| t.sent_from(self.tag_of(t.account).as_deref())))
            .map(|k| k.mine.uid)
            .collect();
        let weeks = self.vault.kept_weeks()?.into_iter().map(|(_, w)| w.mine);
        Ok(weeks.filter(|w| !here.contains(&w.standing)).map(|w| w.event).collect())
    }

    fn settle_week(
        &mut self,
        standing: &Standing,
        terms: &Terms,
        monday: Date,
        now: Timestamp,
        report: &mut Report,
    ) -> Result<()> {
        let id = self.week_id(&standing.uid, monday);
        let uid = standing.meeting_uid(self.keys, self.provider, monday);
        let kept = self.vault.kept_week(&id)?;
        // What waits in the review, or in a version not readable here, is the user's to decide.
        if kept.as_ref().is_some_and(|k| k.locked)
            || report.protected.contains(&uid)
            || report.put_off.contains_key(&uid)
            || self.vault.is_pending(&uid)?
            || self.newer_records()?.contains(&self.keys.opaque_id(self.provider, RECORD, &[&uid]))
        {
            return Ok(());
        }
        let event = match self.vault.item_with_clock(&uid)? {
            Some((Item::Event(e), _)) => Some(e),
            _ => None,
        };
        // Called back at the provider, or made private here: no meeting with guests any more.
        let meeting = event.as_ref().filter(|e| e.invite.is_native());
        let heard = self.vault.heard(&uid)?;
        let all = heard.as_ref().map(Heard::answers).unwrap_or_default();
        // Only those to the time it has now.
        let current = heard.filter(|h| meeting.is_some_and(|e| e.start == h.start));
        let answers = if current.is_some() { all.clone() } else { vec![] };
        let gone = event.is_none() && self.was_deleted(kept.as_ref().map(|k| &k.mine))?
            || event.is_some() && meeting.is_none();
        let step = {
            let around = self.vault.around_meeting(
                &standing.uid,
                &uid,
                terms,
                monday,
                &self.listed(ACCEPTED)?,
                &self.member_tag(),
            )?;
            let room = |slot: Interval| self.vault.meeting_leaves_room(&around, slot, terms.priority, now);
            let decide = |guests_busy: &[Interval]| {
                standing::decide(&Look {
                    now,
                    standing,
                    week: monday,
                    record: kept.as_ref().map(|k| &k.mine.week),
                    event: meeting.map(|e| (e.start, e.end)),
                    gone,
                    answers: &answers,
                    busy: &around.busy,
                    firm: &around.firm,
                    guests_busy,
                    leaves_room: &room,
                })
            };
            match decide(&[]) {
                // Only now is anybody asked, and only about this week.
                Step::Place(_) | Step::Move(..) => {
                    let meeting = meeting.map(|e| (e.start, e.end));
                    decide(&guests_busy(self.vault, self.api, terms, monday, now, meeting, report)?)
                }
                step => step,
            }
        };
        self.vault.set_standing_question(&uid, if let Step::Ask(why) = step { Some(why) } else { None })?;
        // `finish_standings` does, once it is at the provider.
        if step == Step::Note {
            return Ok(());
        }
        // Where the user has moved it nobody has said no yet.
        let known = if matches!(step, Step::Follow(_)) { &all } else { &answers };
        let next = Week::after(kept.as_ref().map(|k| &k.mine.week), &step, meeting.map(|e| e.start), known);
        let first = kept.is_none();
        let mut kept = match (kept, &next) {
            (Some(k), _) => k,
            (None, Some(w)) => Kept::new(WeekOf {
                standing: standing.uid.clone(),
                monday,
                event: uid.clone(),
                account: terms.account,
                week: w.clone(),
            }),
            (None, None) => return Ok(()),
        };
        // 1. The claim, before there is a record or an event. To a device that cannot read the
        // record (an older version) the event is one like any other, and it would invite from its
        // own calendar. And a record without claim and event says that the event was deleted.
        let places = matches!(step, Step::Place(_) | Step::Finish(..));
        if places && event.is_none() {
            if !self.claim_first(terms.account, &uid, report)? {
                return Ok(());
            }
            // Under an account the meeting had before.
            for before in self.claimed_under(&kept.mine)?.into_iter().filter(|a| *a != terms.account) {
                self.drop_claim(before, &uid, report)?;
            }
        }
        // 2. The record.
        if let Some(week) = next {
            if let Written::No = self.write_week(&id, &mut kept, week, report)? {
                return Ok(());
            }
            // Where a second record for the same week cannot be refused, both are read back
            // first; the next sync goes on (`Step::Finish`).
            if first && !self.api.unique_ids(Cal::Data) {
                return Ok(());
            }
        }
        // 3. The event.
        match step {
            Step::Place(at) | Step::Move(at, _) | Step::Finish(at, _) => {
                self.put_meeting(&uid, terms, event, at)?;
            }
            Step::Nothing if kept.mine.week.done => {
                if let (Some(e), Some(heard)) = (event, current) {
                    self.show_answers(e, &heard)?;
                }
            }
            // The guests are asked anew, as after a move by Kaboome.
            Step::Follow(at) if current.is_none() => self.put_meeting(&uid, terms, event, at)?,
            Step::Skip(Why::Removed) | Step::Follow(_) | Step::Nothing | Step::Note | Step::Ask(_) => {}
            Step::Skip(_) | Step::Cancel => {
                let _gate = self.vault.exclusive();
                self.vault.remove_synced(&uid)?;
            }
        }
        Ok(())
    }

    /// Step 4: the event has followed. Only once it is at the provider: "done" without an event
    /// means to every other device that the user has deleted it.
    pub(super) fn finish_standings(&mut self, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        for (id, mut kept) in self.vault.kept_weeks()? {
            let week = &kept.mine.week;
            // Not while the record itself has yet to be written.
            if week.done || kept.locked || kept.there.as_ref().is_none_or(|(_, t)| t.as_ref() != Some(&kept.mine)) {
                continue;
            }
            let there = self.row(&kept.mine.event)?.map(|r| r.base);
            let followed = match (week.fate, there) {
                (Fate::Placed(at), Some(Some(Item::Event(e)))) => e.start == at,
                (Fate::Skipped(_), None) => self.vault.item_with_clock(&kept.mine.event)?.is_none(),
                _ => false,
            };
            if followed {
                let week = Week { done: true, ..week.clone() };
                self.write_week(&id, &mut kept, week, report)?;
            }
        }
        Ok(())
    }

    /// Claims the invitation of a meeting nobody has been invited to yet. `false`: another
    /// device is about to, or the claim cannot be read here; the next sync goes on.
    fn claim_first(&mut self, account: Account, uid: &str, report: &mut Report) -> Result<bool> {
        match self.claim(account, uid, None, report)? {
            Sender::Here(_) => Ok(true),
            Sender::Unknown => Ok(false),
            // Of a device that stopped before there was an event. The user has confirmed
            // this calendar since.
            Sender::Elsewhere(_) => self.take_claim(account, uid, report),
        }
    }

    fn put_meeting(&mut self, uid: &str, terms: &Terms, event: Option<Event>, at: Timestamp) -> Result<()> {
        let _gate = self.vault.exclusive();
        let mut e = event.clone().unwrap_or_else(|| terms.event(uid, at));
        // As long as it is: the user may have made it longer.
        (e.start, e.end) = (at, at + e.end.duration_since(e.start));
        // They were asked about another time.
        for a in &mut e.attendees {
            a.status = "NEEDS-ACTION".into();
        }
        if event.as_ref() == Some(&e) {
            return Ok(());
        }
        let hlc = self.vault.tick()?;
        self.vault.put_synced(&Item::Event(e), &hlc)?;
        Ok(self.vault.note_meeting(uid)?)
    }

    /// The event of a week that is not `done` is deleted here: said in the record before the
    /// deletion goes out, also by a device that decides nothing else about the meeting.
    fn note_deleted(&mut self, standing: &Standing, report: &mut Report) -> Result<()> {
        for (id, mut kept) in self.vault.kept_weeks()? {
            let uid = kept.mine.event.clone();
            let week = &kept.mine.week;
            if kept.mine.standing != standing.uid
                || kept.locked
                || !is_first(week)
                || self.row(&uid)?.is_none_or(|r| r.base.is_none())
                || self.vault.item_with_clock(&uid)?.is_some()
                || report.protected.contains(&uid)
                || report.put_off.contains_key(&uid)
                || self.vault.is_pending(&uid)?
            {
                continue;
            }
            if let Some(week) = Week::after(Some(week), &Step::Skip(Why::Removed), None, &[]) {
                self.write_week(&id, &mut kept, week, report)?;
            }
        }
        Ok(())
    }

    /// The accounts under which the invitation of this week's meeting is claimed: one, or two
    /// while the user has just chosen another one.
    fn claimed_under(&self, week: &WeekOf) -> Result<Vec<Account>> {
        let claims = self.owned_by(CLAIM)?;
        let accounts: BTreeSet<Account> = self.accounts()?.into_iter().chain([week.account]).collect();
        Ok(accounts.into_iter().filter(|a| claims.contains_key(&self.claim_id(*a, &week.event))).collect())
    }

    /// Whether the event of a week that is not `done` was deleted, rather than never written.
    fn was_deleted(&mut self, week: Option<&WeekOf>) -> Result<bool> {
        let Some(week) = week.filter(|w| is_first(&w.week)) else { return Ok(false) };
        let uid = &week.event;
        if self.row(uid)?.is_some() || self.vault.had_meeting(uid)? {
            return Ok(true);
        }
        // Written before the record, and it goes with the event, also by older versions. Under
        // whatever account: the user may have changed it since.
        if self.claimed_under(week)?.is_empty() {
            return Ok(true);
        }
        // Outlook cannot say more.
        if !self.api.remembers_deletions(Cal::Data) {
            return Ok(false);
        }
        match self.api.get(Cal::Data, &self.keys.opaque_id(self.provider, RECORD, &[uid])) {
            Ok(ev) => Ok(ev.cancelled),
            Err(ApiError::NotFound) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The merge of two devices' versions may have left an answer to an earlier time in the event.
    fn show_answers(&mut self, mut e: Event, heard: &Heard) -> Result<()> {
        let _gate = self.vault.exclusive();
        let mut changed = false;
        for a in &mut e.attendees {
            let said = heard.answers.get(&standing::plain(&a.address)).filter(|s| !s.is_empty() && **s != a.status);
            if let Some(said) = said {
                a.status.clone_from(said);
                changed = true;
            }
        }
        if changed {
            let hlc = self.vault.tick()?;
            self.vault.put_synced(&Item::Event(e), &hlc)?;
        }
        Ok(())
    }

    /// Notes the answers in an invitation as the provider has it now. Those to the present
    /// time make older ones void (see `Week::hear`).
    pub(super) fn hear_answers(&mut self, uid: &str, ev: &RemoteEvent) -> Result<()> {
        for (id, mut kept) in self.vault.kept_weeks()?.into_iter().filter(|(_, k)| k.mine.event == uid) {
            let heard = Heard::new(ev.start, &ev.attendees);
            self.vault.set_heard(uid, &heard)?;
            if kept.mine.week.fate == Fate::Placed(ev.start) && kept.mine.week.hear(&heard.answers()) {
                self.vault.keep_week(&id, &kept)?;
            }
        }
        Ok(())
    }

    fn tidy_weeks(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        let old = crate::schedule::day_of(now, self.vault.tz());
        for (id, kept) in self.vault.kept_weeks()? {
            if i64::from((old - kept.mine.monday).get_days()) < 7 + KEEP_WEEKS || kept.locked {
                continue;
            }
            if let Some((etag, _)) = &kept.there {
                self.delete_remote(Cal::Data, &id, etag)?;
                report.owned_deleted += 1;
            }
            for account in self.claimed_under(&kept.mine)? {
                self.drop_claim(account, &kept.mine.event, report)?;
            }
            self.vault.drop_week(&id)?;
        }
        // Claims of weeks without a record: the device stopped in between.
        let claims = self.owned_by(CLAIM)?;
        if claims.is_empty() {
            return Ok(());
        }
        let accounts = self.accounts()?;
        for k in self.vault.kept_standings()? {
            for back in 1..=TIDY_WEEKS {
                let Ok(week) = standing::monday(old).checked_sub(jiff::Span::new().days(KEEP_WEEKS + 7 * back)) else {
                    break;
                };
                let uid = k.mine.meeting_uid(self.keys, self.provider, week);
                for account in &accounts {
                    if claims.contains_key(&self.claim_id(*account, &uid)) {
                        self.drop_claim(*account, &uid, report)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// When the guests who are needed are busy, if the user lets Kaboome ask. Nothing is kept.
/// Without an answer the meeting is set up all the same: they can decline. If the provider
/// refuses (the permission is missing), it is not asked again until the user turns it on anew.
fn guests_busy(
    vault: &Vault,
    api: &mut dyn CalendarApi,
    terms: &Terms,
    monday: Date,
    now: Timestamp,
    meeting: Option<Interval>,
    report: &mut Report,
) -> Result<Vec<Interval>> {
    if !vault.asks_when_guests_are_free(terms.account)? {
        return Ok(vec![]);
    }
    let who: Vec<String> = terms.guests.iter().filter(|g| !g.optional).map(|g| standing::plain(&g.address)).collect();
    let Some(tz) = terms.tz().filter(|_| !who.is_empty()) else { return Ok(vec![]) };
    let from = crate::schedule::day_start(monday, &tz);
    let to = crate::schedule::day_start(monday.checked_add(jiff::Span::new().days(7)).unwrap_or(monday), &tz);
    let mut busy = match api.guests_busy(terms.account, &who, from.max(now), to) {
        Ok(busy) => busy,
        Err(ApiError::Refused(_)) => {
            vault.ask_when_guests_are_free(terms.account, false)?;
            report.skipped.push(t!("standing.freeBusyRefused", account = vault.account_label(terms.account)));
            vec![]
        }
        Err(_) => vec![],
    };
    // This meeting is in their calendars, too.
    busy.retain(|b| Some(*b) != meeting);
    Ok(busy)
}

/// Whether the event of the week is the first one, and nobody has noted that it is there.
fn is_first(week: &Week) -> bool {
    !week.done && week.from.is_empty() && matches!(week.fate, Fate::Placed(_))
}

enum Found<T> {
    Record(T),
    /// Deleted.
    Gone,
    /// Damaged, or sealed with a key given up.
    Unreadable,
    /// Not for this device to read, nor to write over.
    Locked,
}
