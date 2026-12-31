//! Undo for what the user just did in the app.
//!
//! An action is noted as the versions of every record before and after it, in
//! memory only. While its undo is offered (`WINDOW`), the records concerned are
//! **held**: a sync sends nothing about them (see `Syncer::push`). So there is
//! nothing to take back at the provider, where a declined invitation or a readable
//! copy could not be taken back, and no tombstone another device could have seen.
//!
//! Undoing is a new edit against what is there *now*: a sync may have brought
//! changes of other devices meanwhile, and the user may have gone on working.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use rusqlite::OptionalExtension;

use crate::merge::merge;
use crate::model::{Block, BlockStatus, Invite, Item};
use crate::vault::{Result, Vault, VaultError};

/// How long an action can be undone, and nothing about it is sent.
pub const WINDOW: SignedDuration = SignedDuration::from_secs(10);

/// `meta` key: the held records, a line each: end (ms since the epoch), UID.
const HELD: &str = "undo.held";
/// An end further away than this is none: the clock was set back.
const FAR: SignedDuration = SignedDuration::from_secs(WINDOW.as_secs() + 5);

/// The state an action starts from (see `Vault::undo_begin`).
pub struct Before(Arc<BTreeMap<String, Item>>);

/// What one action changed.
pub struct Undo {
    /// Per record, the version before and after; never both `None`.
    steps: Vec<(Option<Item>, Option<Item>)>,
    /// Per step, the clock of the version last known at the provider. Held records are
    /// not sent, so another one means that another device changed the record.
    remote: Vec<Option<String>>,
    until: Timestamp,
}

/// Focus time nobody touched: the planner makes it anew, so it is no change of the user's.
fn derived(i: Option<&Item>) -> bool {
    matches!(i, None | Some(Item::Block(Block { status: BlockStatus::Planned, pinned: false, .. })))
}

/// Who gets to see an item, and what of it.
fn audience(i: &Item) -> impl PartialEq + use<> {
    match i {
        Item::Event(e) => {
            let guests: Vec<String> = e.attendees.iter().map(|a| a.address.clone()).collect();
            (Some(e.account), e.encrypt, e.also.clone(), e.released.clone(), e.invite, guests, e.host.clone())
        }
        Item::Task(t) => (Some(t.account), t.encrypt, vec![], vec![], Invite::Private, vec![], None),
        Item::Block(b) => (Some(b.account), true, vec![], vec![], Invite::Private, vec![], None),
        Item::State(_) => (None, true, vec![], vec![], Invite::Private, vec![], None),
    }
}

impl Undo {
    pub fn is_over(&self, now: Timestamp) -> bool {
        now >= self.until || self.until > now + FAR
    }
}

fn running(i: Option<&Item>) -> bool {
    matches!(i, Some(Item::Block(Block { status: BlockStatus::Running, .. })))
}

impl Vault {
    /// Call before the action, `undo_note` after it, both under one `exclusive`,
    /// or a sync could send the change before it is held.
    pub fn undo_begin(&mut self, now: Timestamp) -> Result<Before> {
        // Tidying up finished days is no part of the action that happens to trigger it.
        self.settle_history(now)?;
        Ok(Before(self.snapshot_shared()?))
    }

    /// Holds what changed since `before` and returns how to undo it; `None` if nothing did.
    pub fn undo_note(&mut self, before: Before, now: Timestamp) -> Result<Option<Undo>> {
        let after = self.snapshot_shared()?;
        let uids: BTreeSet<&String> = before.0.keys().chain(after.keys()).collect();
        let mut held = Vec::new();
        let mut steps = Vec::new();
        for uid in uids {
            let (b, a) = (before.0.get(uid), after.get(uid));
            if b == a || (derived(b) && derived(a)) {
                continue;
            }
            held.push(uid.as_str());
            steps.push((b.cloned(), a.cloned()));
        }
        if steps.is_empty() {
            return Ok(None);
        }
        let until = now + WINDOW;
        let mut lines: Vec<String> = self.holds(now)?.into_iter().map(|(ms, uid)| format!("{ms} {uid}")).collect();
        lines.extend(held.iter().map(|uid| format!("{} {uid}", until.as_millisecond())));
        self.set_meta(HELD, lines.join("\n").as_bytes())?;
        let uid = |(b, a): &(Option<Item>, Option<Item>)| b.as_ref().or(a.as_ref()).map(|i| i.uid().to_owned());
        let remote = steps.iter().filter_map(uid).map(|u| self.remote_clock(&u)).collect::<Result<_>>()?;
        Ok(Some(Undo { steps, remote, until }))
    }

    /// Takes an action back, all of it or nothing: a record is as before, except for
    /// what was changed since. Refused once the change may have been sent, or if the hold
    /// ended before (see `release_held`).
    pub fn undo(&mut self, undo: &Undo, now: Timestamp) -> Result<()> {
        let _gate = self.exclusive();
        let held = self.held(now)?;
        let mut changed = undo.steps.iter().filter_map(|(b, a)| b.as_ref().or(a.as_ref()));
        if undo.is_over(now) || !changed.all(|i| held.contains(i.uid())) {
            return Err(VaultError::Invalid(t!("undo.late")));
        }
        let pending: Vec<String> = self.review()?.iter().map(|c| c.key().to_owned()).collect();
        let current = self.snapshot_shared()?;
        let mut writes = Vec::new();
        let mut removals = Vec::new();
        for ((before, after), seen) in undo.steps.iter().zip(&undo.remote) {
            let any = before.as_ref().or(after.as_ref()).expect("a step has a version");
            let uid = any.uid();
            if pending.iter().any(|p| p == uid) {
                return Err(VaultError::Invalid(t!("vault.pendingFolder", what = any.summary())));
            }
            let now_there = current.get(uid);
            // Other work was started since. Only one runs at a time, so this stays worked time.
            if running(before.as_ref()) && current.values().any(|i| i.uid() != uid && running(Some(i))) {
                continue;
            }
            let written = writes.len();
            match (before, after, now_there) {
                (b, _, c) if b.as_ref() == c => {}
                // Created: goes, unless there is more to lose by now.
                (None, a, c) if a.as_ref() == c => removals.push(uid.to_owned()),
                (None, _, _) => return Err(VaultError::Invalid(t!("undo.changed", what = any.summary()))),
                (Some(b), _, None) if after.is_none() => writes.push(b.clone()),
                (Some(_), _, None) => return Err(VaultError::Invalid(t!("undo.gone", what = any.summary()))),
                // Deleted, but an edit from another device brought it back: with that edit.
                (Some(_), None, Some(_)) => {}
                // Changed: what the action changed goes back, what changed since stays.
                (Some(b), Some(a), Some(c)) => {
                    let m = if a == c { b.clone() } else { merge(Some(a), (b, "0"), (c, "1"), self.tz()) };
                    if &m != c {
                        writes.push(m);
                    }
                }
            }
            // Another device touched the record, perhaps to keep it from the same people:
            // nothing gets a wider audience again on the strength of an older consent.
            if let Some(w) = writes.get(written)
                && *seen != self.remote_clock(uid)?
                && now_there.is_none_or(|c| audience(c) != audience(w))
                && self.is_exposed(w)?
            {
                return Err(VaultError::Invalid(t!("undo.changed", what = any.summary())));
            }
        }
        for uid in &removals {
            self.remove_synced(uid)?;
        }
        for item in &writes {
            // Not `save_user_item`: this is no new decision (readable at the provider,
            // pinned because it was moved), but a version the user had before.
            let hlc = self.tick()?;
            self.put_synced(item, &hlc)?;
        }
        self.replan(now)?;
        Ok(())
    }

    fn remote_clock(&self, uid: &str) -> Result<Option<String>> {
        Ok(self.db().query_row("SELECT hlc FROM remote WHERE uid = ?1", [uid], |r| r.get(0)).optional()?)
    }

    /// Whether anyone but the user can read the item, or hears of it.
    fn is_exposed(&self, i: &Item) -> Result<bool> {
        let (account, open) = match i {
            Item::Event(e) => (e.account, !e.encrypt || !e.also.is_empty() || e.invite != Invite::Private),
            Item::Task(t) => (t.account, !t.encrypt),
            Item::Block(b) => (b.account, false),
            Item::State(_) => return Ok(false),
        };
        Ok(open || self.account_list()?.get(account).is_some_and(|a| a.group_key.is_some()))
    }

    fn holds(&self, now: Timestamp) -> Result<Vec<(i64, String)>> {
        let raw = self.meta(HELD)?.unwrap_or_default();
        let (from, to) = (now.as_millisecond(), (now + FAR).as_millisecond());
        Ok(String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter_map(|(ms, uid)| Some((ms.parse().ok()?, uid.to_owned())))
            .filter(|(ms, _)| (from + 1..=to).contains(ms))
            .collect())
    }

    /// The records nothing may be sent about yet.
    pub fn held(&self, now: Timestamp) -> Result<BTreeSet<String>> {
        Ok(self.holds(now)?.into_iter().map(|(_, uid)| uid).collect())
    }

    /// Ends every hold, and with it what can be undone: the user wants to send now, or a
    /// calendar was left.
    pub fn release_held(&self) -> Result<()> {
        self.set_meta(HELD, b"")
    }
}
