//! Sync between the local snapshot and Google. See ARCHITECTURE.md › Sync and merge.
//!
//! - Encrypted records (one per item) live in the hidden data calendar at a dummy date.
//! - Native events are read from both primary calendars; approved edits go back.
//! - Blockers and plaintext copies in the primary calendars are derived and reconciled.
//! - Mirrors: a device that reaches a calendar keeps encrypted copies of its native
//!   events in the data calendar. Devices without access (a private phone without
//!   the work login) read those, so every device plans with the same picture and
//!   none of them removes blockers the others need.
//!
//! The `remote` table holds, per item, the last version known to be at Google.
//! It is the base for three-way merges, and a snapshot item differing from it is
//! what still has to be pushed. That makes the outbox implicit and crash-safe.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::accounts::AccountList;
use crate::checklist::{Op, Tick, normalize};
use crate::crypto::{CryptoError, CryptoProvider, IvSequence, Sealer, WorkingKeys};
use crate::google::{ApiError, Cal, CalendarApi, RemoteEvent};
use crate::group;
use crate::merge::{merge, merge_sharing};
use crate::model::{Account, BlockStatus, Event, Invite, Item, Origin, Transp};
use crate::reminders::has_happened;
use crate::schedule::{Interval, subtract};
use crate::settings::Shared;
use crate::suggest::{Edit, Suggestion};
use crate::vault::{Vault, VaultError, parse_hlc};

mod damages;
mod invited;
mod standings;

use damages::{Contained, WrittenOver};
use invited::{Differs, guests};

#[derive(Debug)]
pub struct SyncError {
    message: String,
    /// The provider does not let this device use a calendar (or it is gone there).
    /// Of no concern to the others, see `Syncer::unless_refused`.
    refused: bool,
}

impl SyncError {
    fn new(message: impl Into<String>) -> SyncError {
        SyncError { message: message.into(), refused: false }
    }

    /// Says where it happened.
    fn within(self, context: &str) -> SyncError {
        SyncError { message: format!("{context}: {}", self.message), ..self }
    }
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SyncError {}

macro_rules! from_err {
    ($($t:ty),*) => {$(
        impl From<$t> for SyncError {
            fn from(e: $t) -> Self {
                SyncError::new(e.to_string())
            }
        }
    )*};
}
from_err!(VaultError, CryptoError, rusqlite::Error);

impl From<ApiError> for SyncError {
    fn from(e: ApiError) -> Self {
        SyncError { message: e.to_string(), refused: matches!(e, ApiError::Refused(_) | ApiError::NotFound) }
    }
}

type Result<T> = std::result::Result<T, SyncError>;
/// Every item with its clock, none of them still to be undone (see `Syncer::settled`).
type Settled = BTreeMap<String, (Item, String)>;
/// An opened entry, or why a damaged one could not be opened.
type Opened = std::result::Result<Record, Unopened>;

/// A record as it was opened.
struct Record {
    item: Item,
    hlc: String,
    over: Option<WrittenOver>,
    place: Place,
}

/// A record as another device left it at the provider, read but not taken over.
struct Theirs {
    cal: Cal,
    ev: RemoteEvent,
    item: Item,
    hlc: String,
}

/// See `left_to_withdraw`.
enum Withdrawn {
    /// Their version without what was taken back.
    Without(Box<Item>),
    /// Their version holds nothing of it.
    Already,
}

/// What became of an entry that was received.
#[derive(PartialEq)]
enum Taken {
    Yes,
    Damaged,
    /// Whole, but this device lacks the key or does not understand it.
    Foreign,
}

/// An opened suggestion, if it is one this device can read and trust.
type OpenedSuggestion = std::result::Result<Option<SuggestPayload>, Unopened>;

/// Why a sealed entry was not opened, without stopping the sync.
enum Unopened {
    /// Damaged at the provider (see `is_damaged`).
    Damaged(CryptoError),
    /// Intact, but this version does not understand what it says: a newer one
    /// wrote it. Never written over; read again until this device is updated.
    Newer,
}

/// What Google keeps of a description: it cuts longer ones without a word.
const DESCRIPTION_MAX: usize = 8000;
/// What Google keeps of an extended property's value (1024 characters).
const PART_MAX: usize = 1000;
/// Extended properties of one event may hold 32 KB together.
const PARTS_MAX: usize = 28;

/// Puts a sealed envelope into `ev`: the description, and what does not fit
/// there into the private extended properties `kp1`, `kp2` … `None` if it does
/// not fit at all. The envelope is ASCII (Base64), so cutting by bytes is safe.
fn split_envelope(ev: &mut RemoteEvent, envelope: &str) -> Option<()> {
    let head = envelope.len().min(DESCRIPTION_MAX);
    ev.description = envelope[..head].to_owned();
    let rest = &envelope.as_bytes()[head..];
    let parts: Vec<&[u8]> = rest.chunks(PART_MAX).collect();
    if parts.len() > PARTS_MAX {
        return None;
    }
    for (i, part) in parts.into_iter().enumerate() {
        ev.private.insert(format!("kp{}", i + 1), String::from_utf8_lossy(part).into_owned());
    }
    Some(())
}

/// The sealed envelope of `ev`, put together again (see `split_envelope`).
fn joined_envelope(ev: &RemoteEvent) -> String {
    let mut out = ev.description.trim().to_owned();
    for i in 1.. {
        match ev.private.get(&format!("kp{i}")) {
            Some(part) => out.push_str(part),
            None => break,
        }
    }
    out
}

/// A sealed entry that cannot be opened as it stands at the provider: cut off,
/// changed by hand, … (not: sealed with a key this device lacks).
fn is_damaged(e: &CryptoError) -> bool {
    matches!(e, CryptoError::Decrypt | CryptoError::Malformed(_))
}

/// "Kaboome data calendar, entry 0abc… (record, 2816 characters)": where an
/// entry that failed stands, without anything of its content.
fn entry_context(cal: Cal, ev: &RemoteEvent) -> String {
    let calendar = match cal {
        Cal::Data => t!("sync.dataCalendar"),
        Cal::Primary(a) => a.as_str().to_owned(),
    };
    t!(
        "sync.entry",
        cal = calendar,
        id = ev.id,
        kind = ev.marker().unwrap_or("-"),
        len = joined_envelope(ev).chars().count()
    )
}

#[derive(Debug, Default)]
pub struct Report {
    /// Pending imports whose files must remain untouched until review.
    pub protected: BTreeSet<String>,
    /// Leave the cursor in place if a remote revision of a protected item arrived.
    pub deferred: usize,
    /// Items taken over from Google (other devices, native events).
    pub received: usize,
    /// Items removed here because they were deleted elsewhere.
    pub removed: usize,
    /// Concurrent edits merged field by field.
    pub merged: usize,
    pub pushed: usize,
    pub deleted_remote: usize,
    /// Pushes that hit a newer version at Google and were merged and retried.
    pub retries: usize,
    /// Blockers and plaintext copies written or deleted.
    pub owned_written: usize,
    pub owned_deleted: usize,
    /// Changes that cannot be sent, with the reason.
    pub skipped: Vec<String>,
    /// Records sealed with a key this device does not have (rotated elsewhere) or
    /// written by a newer version: the calendar is listed again next time.
    pub unreadable: usize,
    /// Entry IDs of the records a newer version wrote (see `Unopened::Newer`).
    pub newer: BTreeSet<String>,
    /// Per record whose version at the provider was put off: where it was found, and that
    /// version (`None`: deleted). What is derived from the records follows it: this
    /// device's version is older and may show what was taken back since.
    put_off: BTreeMap<String, (Cal, Option<Item>)>,
    /// The user's own invitations as the pull left them, to see what is edited during the sync.
    pulled_invites: BTreeMap<String, Event>,
    /// Those of them that hold nothing any more that the user took back here.
    agreed: BTreeSet<String>,
    /// Records deleted in one calendar and kept because of an edit here. If the record
    /// turns up in another calendar, it was moved there.
    left: BTreeMap<String, Left>,
    /// Something waits because it can still be undone (see `undo.rs`): sync again soon.
    pub held: bool,
    /// Calendars the provider refused in this sync: left out of the rest of it, tried
    /// again with the next one.
    pub refused: BTreeSet<Account>,
}

/// An item edited here and deleted elsewhere (see `Report::left`).
#[derive(Debug)]
struct Left {
    /// The version both sides had, with its clock.
    base: (Item, String),
    /// Its details were taken back here: the version with them, and the one without.
    hidden: Option<(Item, Item)>,
}

/// One record of the data calendar that all devices share as a whole, merged
/// entry by entry instead of against a base: the account list and the settings.
trait SharedRecord: Serialize + serde::de::DeserializeOwned + Default + PartialEq {
    const MARKER: &str;
    /// Key in `meta` of what is at the provider.
    const BASE: &str;
    fn load(v: &Vault) -> std::result::Result<Self, VaultError>;
    fn save(&self, v: &Vault) -> std::result::Result<(), VaultError>;
    fn merge_with(&mut self, other: &Self);
    fn clocks(&self) -> impl Iterator<Item = &str>;
}

impl SharedRecord for AccountList {
    const MARKER: &str = ACCOUNTS;
    const BASE: &str = "accounts.remote";
    fn load(v: &Vault) -> std::result::Result<Self, VaultError> {
        v.account_list()
    }
    fn save(&self, v: &Vault) -> std::result::Result<(), VaultError> {
        v.save_account_list(self)
    }
    fn merge_with(&mut self, other: &Self) {
        self.merge(other);
    }
    fn clocks(&self) -> impl Iterator<Item = &str> {
        self.0.values().map(|i| i.hlc.as_str())
    }
}

impl SharedRecord for Shared {
    const MARKER: &str = SETTINGS;
    const BASE: &str = "settings.remote";
    fn load(v: &Vault) -> std::result::Result<Self, VaultError> {
        v.shared_settings()
    }
    fn save(&self, v: &Vault) -> std::result::Result<(), VaultError> {
        v.save_shared_settings(self)
    }
    fn merge_with(&mut self, other: &Self) {
        self.merge(other);
    }
    fn clocks(&self) -> impl Iterator<Item = &str> {
        self.0.values().map(|e| e.hlc.as_str())
    }
}

impl Report {
    /// The version at the provider (`None`: deleted there) waits for the user's review.
    ///
    /// Moved to another calendar, it is new there and deleted here, in any order.
    fn put_off(&mut self, uid: &str, cal: Cal, remote: Option<&Item>) {
        self.deferred += 1;
        let moved = remote.is_none() && matches!(self.put_off.get(uid), Some((c, Some(_))) if *c != cal);
        if !moved {
            self.put_off.insert(uid.to_owned(), (cal, remote.cloned()));
        }
    }

    /// Names what was left out, once: pulling and pushing may meet the same entry.
    fn skip(&mut self, why: String) {
        if !self.skipped.contains(&why) {
            self.skipped.push(why);
        }
    }
}

/// What a record's ciphertext contains.
#[derive(Serialize, Deserialize)]
struct Payload {
    path: String,
    ics: String,
    hlc: String,
    /// See `Over`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    over: Option<Over>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moved: Option<Moved>,
    /// See `Place`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    back: bool,
}

/// What a record says about how it came to the calendar it is in.
#[derive(Clone, Default)]
struct Place {
    moved: Option<Moved>,
    /// It was deleted here and brought back by an edit. The event may have been moved on by
    /// a version that does not say so, and be in another calendar as well. Carried on like
    /// `moved`, until the record is moved. Versions up to 0.4.0 drop it.
    back: bool,
}

/// The record was moved here from another calendar. Set by whoever moves it and carried
/// on by every later version, also by one that brings it back or goes over a damaged
/// record: only a further move changes it. Versions up to 0.4.0 drop it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Moved {
    /// When. Not the clock of the record, which rises with every edit.
    at: String,
    /// The clock of the last version the mover knew at the old place, if it knew one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen: Option<String>,
}

/// This record was damaged, once or more, and written over by a device that could not read it, and
/// so may have missed edits. Every later version carries this on: a device that hears of
/// the damage for the first time must not take what is missing for taken back.
#[derive(Serialize, Deserialize)]
struct Over {
    /// Which damage, the last one: the etag of the damaged entry.
    damage: String,
    /// The newest version from before it that is contained in this one: path, ICS and
    /// clock. `None`: not known.
    known: Option<(String, String, String)>,
    /// The damage before `known` (empty: there was none), and what this version contains from
    /// before that one. `None`: written by a version up to 0.4.0. See sync/damages.rs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    earlier: Option<(String, Vec<Earlier>)>,
    /// Where stretches begin: which one, after which one, from which version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    forks: Vec<(String, String, (String, String, String))>,
    /// Versions of the above that only fit in like this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    short: Vec<Short>,
}

/// An older version whose notes are told by what differs from those of the record it is in. Long
/// ones are mostly the same in both, but too far apart for the compression to notice.
#[derive(Serialize, Deserialize)]
struct Short {
    stretch: String,
    /// For one of `Over::forks`: the stretch it is from.
    from: Option<String>,
    path: String,
    /// Without the notes.
    ics: String,
    hlc: String,
    /// The notes: so many bytes from the start of the record's, this, and so many from their end.
    start: usize,
    middle: String,
    end: usize,
    /// Of the notes. An app that does not know this field may have changed the record's.
    sum: String,
}

fn notes_of(item: &mut Item) -> Option<&mut String> {
    match item {
        Item::Event(e) => Some(&mut e.description),
        Item::Task(t) => Some(&mut t.description),
        _ => None,
    }
}

impl Short {
    /// `None`: `known` has no notes.
    fn new(
        p: &dyn CryptoProvider,
        tz: &jiff::tz::TimeZone,
        (stretch, from): (&str, Option<&str>),
        (known, hlc): &(Item, String),
        record: &Item,
    ) -> Option<Short> {
        let (mut rest, mut record) = (known.clone(), record.clone());
        let notes = std::mem::take(notes_of(&mut rest)?);
        let theirs = notes_of(&mut record).map(std::mem::take).unwrap_or_default();
        let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
            a.take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum()
        };
        let start = same(&mut notes.chars().zip(theirs.chars()));
        let end = same(&mut notes[start..].chars().rev().zip(theirs[start..].chars().rev()));
        Some(Short {
            stretch: stretch.to_owned(),
            from: from.map(str::to_owned),
            path: rest.rel_path(),
            ics: rest.to_ics(tz),
            hlc: hlc.clone(),
            start,
            middle: notes[start..notes.len() - end].to_owned(),
            end,
            sum: short_sum(p, &notes),
        })
    }

    fn whole(&self, p: &dyn CryptoProvider, tz: &jiff::tz::TimeZone, record: &Item) -> Option<(Item, String)> {
        let mut record = record.clone();
        let theirs = notes_of(&mut record).map(std::mem::take).unwrap_or_default();
        let (start, end) = (theirs.get(..self.start)?, theirs.get(theirs.len().checked_sub(self.end)?..)?);
        let notes = format!("{start}{}{end}", self.middle);
        let mut item = Item::from_ics(&self.ics, &self.path, tz).ok()?;
        if short_sum(p, &notes) != self.sum {
            return None;
        }
        *notes_of(&mut item)? = notes;
        Some((item, self.hlc.clone()))
    }
}

fn short_sum(p: &dyn CryptoProvider, text: &str) -> String {
    data_encoding::HEXLOWER.encode(&p.sha384(text.as_bytes())[..16])
}

/// See `damages::Contained`.
type Earlier = (String, Option<(String, String, String)>);

/// Put before the clock of a `remote` row whose record is damaged at the provider.
/// The row then still holds the last version known, which is no longer there.
const DAMAGED_TAG: &str = "!";

const RECORD: &str = "record";
const BLOCKER: &str = "blocker";
const PLAIN: &str = "plain";
/// Private property naming whose entry it is (see `group::member_tag`).
const OWNER: &str = "kbo";
const MIRROR: &str = "mirror";
/// A native event that invites the guests of an own event (`Invite::is_native`).
const INVITE: &str = "invite";
/// Private property of an invitation: the fingerprint of what Kaboome sent. The
/// provider may store it differently (cut titles, normalized addresses), so what
/// it returns says nothing about whether the guests are up to date.
const SENT: &str = "kbf";
/// Tag of the claim an invitation was sent under (see `CLAIM`). Only one that
/// says it belongs to another claim is a duplicate.
const SENT_UNDER: &str = "kbc";
/// Fingerprint (table `owned`) of an invitation cancelled at the provider whose
/// event could not be changed yet, because folder edits of it wait for review.
const CANCELLED: &str = "cancelled";
/// Fingerprint (table `owned`) of an invitation that was sent from another
/// calendar than the one this device uses for the account now.
const ELSEWHERE: &str = "elsewhere";
/// Which calendar an invitation is sent from: a record in the data calendar,
/// sealed with the own key and written before the guests are invited. The first
/// device to write it sends, others only if they use the same calendar. Also the
/// bookkeeping key (table `owned`): clock and tag of that calendar, separated by
/// a space (see `Syncer::claim`).
const CLAIM: &str = "claim";
/// Bookkeeping key: claims whose event this device has had, so it may remove
/// them once the event is gone or private.
const CLAIM_SEEN: &str = "claim-seen";
/// In front of a tag (key `CLAIM`): to be sealed anew after a rotation.
const RESEAL_TAG: &str = "reseal:";
/// In place of a tag (key `CLAIM`): nobody can read it any more, so nobody sends.
const UNREADABLE_TAG: &str = "?";
/// A group member's record in the group calendar: tag, address, name (sealed with the group key).
const MEMBER: &str = "member";
/// A guest's answer to a group event someone else hosts (sealed with the group key).
const RSVP: &str = "rsvp";
/// What a guest would change in a group event someone else hosts (sealed with the
/// group key). The host's devices put it into their review and remove the record
/// once the host has decided.
const SUGGEST: &str = "suggest";

/// What this person acknowledged in a group's items, and what they checked off
/// in a group event someone else hosts: only for their own devices, so sealed
/// with their own key in the data calendar. Also the bookkeeping key (table
/// `owned`) for what stands there.
const MARKS: &str = "marks";
/// Bookkeeping key for the marks both sides had last (the base for merging).
const MARKS_BASE: &str = "marks-base";
/// In place of the marks (key `MARKS`): sealed with a key this device lacks, so
/// it keeps out until it has the key.
const LOCKED: &str = "locked";
/// In place of the marks (key `MARKS`): nobody can read what stands there any
/// more (damaged, or sealed with a key given up), so it is written over.
const RESEAL: &str = "reseal";
/// Own keys given up in a rotation (their IDs, one per line; table `meta`).
const RETIRED_KEYS: &str = "retired-keys";
/// Entries a newer version wrote (their IDs, one per line; table `meta`). Kept
/// until this device can read them, also while a rotated key hides them.
const NEWER: &str = "newer-records";
/// Events another person's Kaboome wrote into a calendar here (their UIDs, one per
/// line; table `meta`), see `written_by_others`.
const BY_OTHERS: &str = "written-by-others";
/// Marks of a series are exchanged this long. Checked-off occurrences stay on
/// the devices that have them, the log of ticks goes.
const KEEP_MARKS: SignedDuration = SignedDuration::from_hours(24 * 90);
/// Acknowledgements are exchanged this long; reminders alert for a day at most
/// (`reminders::PENDING_FOR`).
const KEEP_ACKS: SignedDuration = SignedDuration::from_hours(24 * 7);

/// The marks record that belongs to no item: when a free window was last dismissed, as
/// an acknowledgement. In place of an item's UID, and the key of its tick. 0.2.0 keeps
/// such a record in its bookkeeping and leaves it alone.
const FREE_WINDOW: &str = "free-window";
/// The dismissal this device wrote there last (table `meta`).
const DISMISSED_SENT: &str = "free-window.sent";

/// What a marks record holds: `t` + tick or `d` + occurrence, see `marks_of`.
#[derive(Serialize, Deserialize)]
struct MarksPayload {
    uid: String,
    marks: BTreeSet<String>,
}

/// Who sends an invitation, as seen from this device (see `Syncer::claim`), with
/// the tag in the claim.
enum Sender {
    /// The calendar this device uses for the account.
    Here(String),
    /// Another calendar of the account, going by its tag.
    Elsewhere(String),
    /// The claim cannot be read (yet): nothing is sent, changed or cancelled.
    Unknown,
}

impl Sender {
    /// `known`: what the bookkeeping has (see `CLAIM`), `own`: the tag of this
    /// device's calendar.
    fn of(known: Option<&str>, own: &str) -> Sender {
        // Still to be sealed anew, but known.
        match known.map(|k| k.strip_prefix(RESEAL_TAG).unwrap_or(k)).and_then(|k| k.split_once(' ')) {
            Some((_, tag)) if tag == own => Sender::Here(tag.to_owned()),
            Some((_, tag)) => Sender::Elsewhere(tag.to_owned()),
            None => Sender::Unknown,
        }
    }
}

/// What a claim holds, see `CLAIM`.
#[derive(Serialize, Deserialize)]
struct ClaimPayload {
    /// When it was made: of two for one invitation the later one counts, on every
    /// device alike (Outlook accepts both, Google replaces a deleted one).
    hlc: String,
    from: String,
}

/// The checklist log of an item, if it can have one.
fn ticks_mut(i: &mut Item) -> Option<&mut Vec<Tick>> {
    match i {
        Item::Task(t) => Some(&mut t.ticks),
        Item::Event(e) => Some(&mut e.ticks),
        _ => None,
    }
}

/// Takes the acknowledged reminders out of an item.
fn take_acks(i: &mut Item) -> Vec<Tick> {
    ticks_mut(i).map_or_else(Vec::new, |t| t.extract_if(.., |t| t.op == Op::Ack).collect())
}

/// An item as it is in `cal`. Whoever acknowledges a reminder silences their own
/// devices only, so a group's records say nothing of it (see `MARKS`), and what
/// other versions of Kaboome write there does not count.
fn without_acks(cal: Cal, mut i: Item) -> Item {
    if cal != Cal::Data {
        take_acks(&mut i);
    }
    i
}

/// Puts acknowledged reminders into an item.
fn with_acks(mut i: Item, acks: Vec<Tick>) -> Item {
    if let Some(ticks) = ticks_mut(&mut i) {
        ticks.extend(acks);
        normalize(ticks);
    }
    i
}

/// Check marks and acknowledged reminders of an item, one string each; with
/// `acks_only` just the latter.
fn marks_of(i: &Item, acks_only: bool) -> BTreeSet<String> {
    let (ticks, done) = match i {
        Item::Task(t) => (&t.ticks, &t.done_at),
        Item::Event(e) => (&e.ticks, &e.done),
        _ => return BTreeSet::new(),
    };
    let ticks = ticks.iter().filter(|t| !acks_only || t.op == Op::Ack).map(|t| format!("t{}", t.encode()));
    ticks.chain(done.iter().filter(|_| !acks_only).map(|d| format!("d{d}"))).collect()
}

/// Puts `marks` (see `marks_of`) into an item in place of those it has. Unknown
/// ones are left out.
fn set_marks(i: &mut Item, marks: &BTreeSet<String>, acks_only: bool) {
    let new = marks.iter().filter_map(|m| tick_mark(m)).filter(|t| !acks_only || t.op == Op::Ack);
    if let Some(ticks) = ticks_mut(i) {
        ticks.retain(|t| acks_only && t.op != Op::Ack);
        ticks.extend(new);
        normalize(ticks);
    }
    if let Item::Event(e) = i
        && !acks_only
    {
        e.done = marks.iter().filter_map(|m| done_mark(m)).collect();
        e.done.sort();
    }
}

fn tick_mark(m: &str) -> Option<Tick> {
    m.strip_prefix('t').and_then(Tick::decode)
}

/// The occurrence of a checked-off one among the marks (see `marks_of`).
fn done_mark(m: &str) -> Option<Timestamp> {
    m.strip_prefix('d').and_then(|d| d.parse().ok())
}

/// Whether a mark is too old at `now` to be exchanged. `series`: of an item that
/// repeats, whose marks would pile up otherwise.
fn expired(m: &str, series: bool, now: Timestamp) -> bool {
    match tick_mark(m) {
        Some(t) if t.op == Op::Ack => t.at < now - KEEP_ACKS,
        Some(t) => series && t.at < now - KEEP_MARKS,
        None => series && done_mark(m).is_some_and(|t| t < now - KEEP_MARKS),
    }
}

/// Marks as kept in the table `owned` (none contains a line break).
fn join_marks(marks: &BTreeSet<String>) -> String {
    marks.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
}

fn split_marks(s: &str) -> BTreeSet<String> {
    s.lines().map(str::to_owned).collect()
}

/// What came of sending an invitation.
enum Sent {
    Yes(RemoteEvent),
    /// The user cancelled it at the provider.
    Cancelled,
    /// This device is behind: the next sync sends it, if it is still needed.
    Later,
}

/// Whether only the guests' answers differ. The provider reports them: nobody has edited the
/// event, so they do not bring it back when it was deleted elsewhere.
fn same_but_answers(a: &Event, b: &Event) -> bool {
    let plain = |e: &Event| {
        let mut e = e.clone();
        e.attendees.iter_mut().for_each(|g| g.status.clear());
        e
    };
    a.invite.is_native() && plain(a) == plain(b)
}

/// Whether two versions of an event differ in their marks only.
fn same_but_marks(a: &Event, b: &Event) -> bool {
    let mut a = a.clone();
    (a.ticks, a.done) = (b.ticks.clone(), b.done.clone());
    a == *b
}

/// What a member record holds.
#[derive(Serialize, Deserialize)]
struct MemberPayload {
    tag: String,
    email: String,
    name: String,
}

/// What an RSVP record holds.
#[derive(Serialize, Deserialize)]
struct RsvpPayload {
    uid: String,
    tag: String,
    status: String,
}

/// What a suggestion record holds.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SuggestPayload {
    uid: String,
    tag: String,
    /// Whose devices take care of it.
    host: String,
    edit: Edit,
}

/// The account list (names, providers), one record for all devices.
const ACCOUNTS: &str = "accounts";
/// The planner settings changed in the app (`settings::Shared`).
const SETTINGS: &str = "settings";
/// Mirrors reach this far back, so the recent past also shows on other devices.
const MIRROR_PAST_DAYS: i64 = 30;

/// Bookkeeping key: the claim (its tag) the invitations in `account`'s calendar
/// were sent under, see `SENT_UNDER`.
fn sent_under_key(account: Account) -> String {
    format!("sent-under/{account}")
}

/// Bookkeeping key (table `owned`) for the mirrors of an account's native events.
fn mirror_key(account: Account) -> String {
    format!("mirror/{}", account.as_str())
}
/// Bookkeeping key (table `owned`) for the invitations sent from an account's calendar.
fn invite_key(account: Account) -> String {
    format!("invite/{}", account.as_str())
}
/// The only title Kaboome's own entries carry at Google; the content stays encrypted.
const BLOCKED_TITLE: &str = "Blocked";

/// Every record sits on this day, so Google does not learn when anything happens.
fn dummy_day() -> (Timestamp, Timestamp) {
    let start: Timestamp = "2000-01-01T00:00:00Z".parse().expect("valid");
    (start, start + SignedDuration::from_hours(24))
}

/// calendar, event_id, etag, path, ics, hlc
type RawRow = (String, String, String, Option<String>, Option<String>, String);

struct Row {
    cal: Cal,
    event_id: String,
    etag: String,
    /// What stands at the provider. `None`: unknown, or not readable there.
    base: Option<Item>,
    hlc: String,
    /// The record is damaged: the last version known before that, if any.
    over: Option<Option<Item>>,
    /// What stands at the provider was once written over a damaged record.
    written_over: Option<WrittenOver>,
}

impl Row {
    fn last_known(&self) -> Option<&Item> {
        self.base.as_ref().or(self.over.as_ref().and_then(Option::as_ref))
    }

    /// Not only the etag of something deleted, kept so that an event can be written over it.
    fn holds_a_record(&self) -> bool {
        self.base.is_some() || self.over.is_some()
    }
}

/// Focus time as the planner put it, not moved by hand.
fn is_planned(i: &Item) -> bool {
    matches!(i, Item::Block(b) if b.status == BlockStatus::Planned && !b.pinned)
}

enum Outcome {
    Pushed,
    DeletedRemote,
    /// Nothing for this record: a guest's own marks travel apart (see `MARKS`).
    Unchanged,
    Skipped(String),
    /// Google has a newer version: fetch it, merge, try again.
    Retry(Cal, String),
}

pub struct Syncer<'a> {
    pub vault: &'a mut Vault,
    pub api: &'a mut dyn CalendarApi,
    pub provider: &'a dyn CryptoProvider,
    pub keys: &'a WorkingKeys,
    pub ivs: &'a IvSequence,
}

impl Syncer<'_> {
    /// Fetches what changed at Google and takes it over (merging concurrent edits).
    pub fn pull(&mut self, report: &mut Report) -> Result<()> {
        let tag = self.member_tag();
        if self.vault.meta("member")?.as_deref() != Some(tag.as_bytes()) {
            self.vault.set_meta("member", tag.as_bytes())?;
        }
        let invites = self.note_invite_edits(None)?;
        // The data calendar first: it may bring accounts added on other devices.
        self.pull_calendar(Cal::Data, report)?;
        for account in self.accounts()? {
            let pulled = self.pull_calendar(Cal::Primary(account), report);
            self.unless_refused(account, pulled, report)?;
        }
        self.say_what_came_back(report)?;
        let gone = report.put_off.iter().filter(|(_, (_, theirs))| theirs.is_none()).map(|(uid, _)| uid.as_str());
        self.vault.set_deleted_elsewhere(gone)?;
        self.note_invite_edits(Some(&invites))?;
        report.pulled_invites = self.invites_here()?;
        self.offer_suggestions(report)
    }

    /// One calendar the provider refuses must not stop the others: it is named in the
    /// report and left out until the next sync. Any other error ends the sync, as does
    /// a refused data calendar.
    fn unless_refused(&self, account: Account, done: Result<()>, report: &mut Report) -> Result<()> {
        match done {
            Err(e) if e.refused => {
                if report.refused.insert(account) {
                    let name = self.vault.account_label(account);
                    report.skipped.push(t!("sync.refused", account = name, error = e));
                }
                Ok(())
            }
            other => other,
        }
    }

    /// Whether this sync still uses the account's calendar.
    fn reaches(&self, account: Account, report: &Report) -> bool {
        self.api.connected(account) && !report.refused.contains(&account)
    }

    fn pull_calendar(&mut self, cal: Cal, report: &mut Report) -> Result<()> {
        if !self.api.connected(cal.account()) {
            return Ok(());
        }
        let token = self.token(cal)?;
        let (page, full) = match self.api.list(cal, token.as_deref()) {
            Err(ApiError::Gone) => (self.api.list(cal, None)?, true),
            other => (other?, token.is_none()),
        };
        let seen: BTreeSet<String> = page.events.iter().map(|e| e.id.clone()).collect();
        let unreadable = report.unreadable;
        let deferred = report.deferred;
        for ev in page.events {
            self.receive(cal, ev, report)?;
        }
        // Something was sealed with a key this device lacks (rotated on another
        // device or by another member): keep the old position, so it is read
        // again once the key is here.
        if report.unreadable > unreadable || report.deferred > deferred {
            return Ok(());
        }
        // A full listing is the whole truth about a calendar's native events: what
        // it lacks was deleted while this device did not hear of it (e.g. a series
        // whose occurrences were never reported one by one).
        if full && let Cal::Primary(account) = cal {
            self.drop_unlisted(cal, account, &seen, report)?;
        }
        if full {
            self.hear_deletions(cal, &seen, report)?;
        }
        self.vault.db().execute(
            "INSERT INTO sync_tokens (calendar, token) VALUES (?1, ?2)
             ON CONFLICT(calendar) DO UPDATE SET token = excluded.token",
            params![cal.key(), page.next_sync_token],
        )?;
        Ok(())
    }

    /// The calendars pushing an item touches, apart from the data calendar: where it is
    /// at the provider, and the group it goes to.
    fn calendars_of(&self, uid: &str) -> Result<Vec<Account>> {
        let mut out = Vec::new();
        if let Some(Row { cal: Cal::Primary(a), .. }) = self.row(uid)? {
            out.push(a);
        }
        if let Some((item, _)) = self.vault.item_with_clock(uid)? {
            out.extend(self.group_of(&item)?.filter(|g| !out.contains(g)));
        }
        Ok(out)
    }

    /// Sends local changes, then reconciles blockers and plaintext copies.
    ///
    /// Nothing is sent about a record whose last change can still be undone, and
    /// nothing derived from the records (which cannot be told apart by record).
    pub fn push(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        // Holds end by the clock, and a sync can take longer than one lasts.
        let began = std::time::Instant::now();
        let clock = || now + SignedDuration::try_from(began.elapsed()).unwrap_or_default();
        self.push_shared::<AccountList>(report)?;
        self.push_shared::<Shared>(report)?;
        self.reconcile_standings(clock(), report)?;
        let mut uids: BTreeSet<String> = self.vault.snapshot()?.into_keys().collect();
        let mut stmt = self.vault.db().prepare("SELECT uid FROM remote")?;
        for uid in stmt.query_map([], |r| r.get::<_, String>(0))? {
            uids.insert(uid?);
        }
        drop(stmt);
        for uid in uids {
            if report.protected.contains(&uid) && !self.sends_own_edit(&uid, report)? {
                continue;
            }
            let calendars = self.calendars_of(&uid)?;
            // Waits as it is until the calendar is back. Tried now, "not found" would pass
            // for "deleted already", and a deletion would never arrive.
            if calendars.iter().any(|a| report.refused.contains(a)) {
                continue;
            }
            match self.push_item(&uid, clock(), report) {
                // Perhaps just this event: the rest of that calendar is still tried.
                Err(e) if e.refused && !calendars.is_empty() => {
                    let names: Vec<String> = calendars.iter().map(|a| self.vault.account_label(*a)).collect();
                    report.skipped.push(format!("{}, {uid}: {e}", names.join(" / ")));
                }
                done => done?,
            }
        }
        for table in ["moved", "brought_back"] {
            let sql = format!("DELETE FROM {table} WHERE uid NOT IN (SELECT uid FROM snapshot)");
            self.vault.db().execute(&sql, [])?;
        }
        self.withdraw_put_off(clock(), report)?;
        self.reconcile_owned(clock(), report)?;
        self.reconcile_mirrors(clock(), report)?;
        self.reconcile_invites(clock(), report)?;
        self.finish_standings(report)?;
        self.reconcile_group_records(clock(), report)?;
        self.reconcile_dismissed(clock(), report)?;
        self.reconcile_marks(clock(), report)
    }

    /// The items to derive entries at the provider from; `None` while the last change
    /// of any can still be undone.
    fn settled(&mut self, now: Timestamp, report: &mut Report) -> Result<Option<Settled>> {
        // Both in one step: a change after it is not seen, one before it is held.
        let _gate = self.vault.exclusive();
        if !self.vault.held(now)?.is_empty() {
            report.held = true;
            return Ok(None);
        }
        Ok(Some(self.vault.snapshot_with_clock()?))
    }

    /// Before an account is signed out or bound to another calendar: removes
    /// Kaboome's entries there and the mirrors of its events (if reachable,
    /// `remote`), then everything this device knew about that calendar. Another
    /// device with access re-creates the mirrors on its next sync.
    ///
    /// `keep_plain` (signing out): only the "Blocked" entries go, found by listing
    /// the whole calendar, so also those other devices wrote. Plaintext copies stay:
    /// Google could read them anyway, and they are taken over again on the next login.
    ///
    /// A calendar the provider refuses is forgotten all the same: waiting would not help,
    /// and leaving it is just what the user needs then. The answer says whether entries
    /// are left there, without the provider's words: they may repeat an address. Any other error, like being offline, ends it before that.
    pub fn leave_calendar(&mut self, account: Account, remote: bool, keep_plain: bool) -> Result<bool> {
        let cal = Cal::Primary(account);
        let mut left = false;
        if remote && self.api.connected(account) {
            match self.clear_calendar(cal, keep_plain) {
                Err(e) if e.refused => left = true,
                done => done?,
            }
            if self.api.connected(Cal::Data.account()) {
                for (id, (etag, _)) in self.owned_by(&mirror_key(account))? {
                    self.delete_remote(Cal::Data, &id, &etag)?;
                }
            }
        }
        // Undo must not bring back what the calendar showed.
        self.vault.release_held()?;
        let db = self.vault.db();
        // Invitations stay at the provider: the guests keep them. That they were sent
        // stays known here, so another login or calendar does not send them again.
        db.execute(
            "DELETE FROM owned WHERE calendar IN (?1, ?2, ?3)",
            params![cal.key(), mirror_key(account), sent_under_key(account)],
        )?;
        // The data calendar is listed again in full, so mirrors from other devices come in.
        db.execute("DELETE FROM sync_tokens WHERE calendar IN (?1, ?2)", params![cal.key(), Cal::Data.key()])?;
        db.execute("DELETE FROM sync_tokens WHERE calendar = ?1", params![format!("{}/primary", account)])?;
        let natives: Vec<String> = self
            .vault
            .snapshot()?
            .into_values()
            .filter(|i| matches!(i, Item::Event(e) if e.origin == Origin::Google && e.account == account))
            .map(|i| i.uid().to_owned())
            .collect();
        for uid in natives {
            self.vault.remove_synced(&uid)?;
            self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
        }
        Ok(left)
    }

    /// Removes Kaboome's entries from a calendar, see `leave_calendar`. One it may not
    /// remove does not spare the others.
    fn clear_calendar(&mut self, cal: Cal, keep_plain: bool) -> Result<()> {
        // Also where the entries are known: a calendar that is gone answers "not found" for
        // each of them, which would pass for "deleted already".
        let there = self.api.list(cal, None)?.events;
        let entries: Vec<(String, String)> = if keep_plain {
            let tag = self.member_tag();
            let blockers = there.into_iter().filter(|e| {
                !e.cancelled && e.marker() == Some(BLOCKER) && e.private.get(OWNER).is_none_or(|t| *t == tag)
            });
            blockers.map(|e| (e.id, e.etag)).collect()
        } else {
            let owned = self.owned()?.into_iter().filter(|((c, _), _)| *c == cal);
            owned.map(|((_, id), (etag, _))| (id, etag)).collect()
        };
        let mut refused = Ok(());
        for (id, etag) in entries {
            match self.delete_remote(cal, &id, &etag) {
                Err(e) if e.refused => refused = Err(e),
                done => done?,
            }
        }
        refused
    }

    /// After a rotation of the own key, which was `old` before: see `reseal`.
    /// What is still sealed with `old` need not be spared (see `receive_marks`).
    pub fn reseal_own(&mut self, old: &WorkingKeys) -> Result<()> {
        let mut retired = self.retired_keys()?;
        retired.insert(old.key_id().to_owned());
        retired.remove(self.keys.key_id());
        let list: Vec<String> = retired.into_iter().collect();
        self.vault.set_meta(RETIRED_KEYS, list.join("\n").as_bytes())?;
        self.reseal(Cal::Data)
    }

    fn retired_keys(&self) -> Result<BTreeSet<String>> {
        let list = self.vault.meta(RETIRED_KEYS)?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&list).lines().map(str::to_owned).collect())
    }

    /// Whether an entry was sealed with an own key given up since.
    fn retired_key(&self, ev: &RemoteEvent) -> Result<bool> {
        Ok(match Sealer::key_id_of(&ev.description) {
            Some(k) if k != self.keys.key_id() => self.retired_keys()?.contains(k),
            _ => false,
        })
    }

    /// After a key rotation: everything Kaboome keeps encrypted in `cal` (the
    /// data calendar, or a group's) is sealed anew with the current key on the
    /// next push. Merges lose their base once; nothing else changes.
    pub fn reseal(&mut self, cal: Cal) -> Result<()> {
        let db = self.vault.db();
        match cal {
            Cal::Data => {
                db.execute("UPDATE remote SET path = NULL, ics = NULL WHERE calendar = ?1", params![cal.key()])?;
                db.execute("DELETE FROM owned WHERE calendar LIKE 'mirror/%'", [])?;
                db.execute("DELETE FROM owned WHERE calendar = ?1 AND fingerprint = ?2", params![MARKS, LOCKED])?;
                db.execute("UPDATE owned SET fingerprint = ?2 WHERE calendar = ?1", params![MARKS, RESEAL])?;
                db.execute("UPDATE owned SET fingerprint = '' WHERE calendar = ?1", params![MARKS_BASE])?;
                db.execute("DELETE FROM owned WHERE calendar = ?1 AND fingerprint = ?2", params![CLAIM, LOCKED])?;
                db.execute(
                    "UPDATE owned SET fingerprint = ?2 || fingerprint
                     WHERE calendar = ?1 AND fingerprint <> ?3 AND fingerprint NOT LIKE ?2 || '%'",
                    params![CLAIM, RESEAL_TAG, UNREADABLE_TAG],
                )?;
                if self.api.connected(Cal::Data.account()) {
                    self.reseal_shared::<AccountList>()?;
                    self.reseal_shared::<Shared>()?;
                }
                self.reseal_standings()?;
            }
            Cal::Primary(a) => {
                let natives = format!("{}-%", a.as_str());
                db.execute(
                    "UPDATE remote SET path = NULL, ics = NULL WHERE calendar = ?1 AND uid NOT LIKE ?2",
                    params![cal.key(), natives],
                )?;
            }
        }
        // Read everything again: what was unreadable before may be readable now.
        self.vault.db().execute("DELETE FROM sync_tokens WHERE calendar = ?1", params![cal.key()])?;
        Ok(())
    }

    fn drop_unlisted(
        &mut self,
        cal: Cal,
        account: Account,
        seen: &BTreeSet<String>,
        report: &mut Report,
    ) -> Result<()> {
        let rows: Vec<(String, String)> = {
            let mut stmt = self.vault.db().prepare("SELECT uid, event_id FROM remote WHERE calendar = ?1")?;
            let rows = stmt.query_map(params![cal.key()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for (uid, event_id) in rows {
            if seen.contains(&event_id) || native_uid(account, &event_id) != uid {
                continue;
            }
            // Not `cancelled`: that it was deleted is likely, but not said.
            let gone = RemoteEvent::new(event_id, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
            self.apply(&uid, None, cal, &gone, report)?;
        }
        Ok(())
    }

    /// A full listing names no deletions: records this device knows and did not get are asked
    /// for one by one. Only what the provider calls deleted goes. Merely not found, it stays:
    /// the calendar may have been deleted and made anew, and this may be the last copy. Outlook
    /// cannot tell the two apart, so there a deletion missed like this is not noticed.
    fn hear_deletions(&mut self, cal: Cal, seen: &BTreeSet<String>, report: &mut Report) -> Result<()> {
        if !self.api.remembers_deletions(cal) {
            return Ok(());
        }
        let rows: Vec<(String, String)> = {
            let mut stmt = self.vault.db().prepare("SELECT uid, event_id FROM remote WHERE calendar = ?1")?;
            let rows = stmt.query_map(params![cal.key()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        // All are asked for first: what `apply` keeps in `left` for a record that turns up in
        // another calendar is gone if the connection ends in between.
        let mut gone = Vec::new();
        for (uid, event_id) in rows.into_iter().filter(|(_, id)| !seen.contains(id)) {
            match self.api.get(cal, &event_id) {
                Ok(ev) if ev.cancelled => gone.push((uid, ev)),
                Ok(_) | Err(ApiError::NotFound) => {}
                Err(e) => return Err(e.into()),
            }
        }
        for (uid, ev) in gone {
            self.apply(&uid, None, cal, &ev, report)?;
        }
        Ok(())
    }

    fn delete_remote(&mut self, cal: Cal, id: &str, etag: &str) -> Result<()> {
        match self.api.delete(cal, id, etag) {
            Err(ApiError::PreconditionFailed) => {
                let cur = self.api.get(cal, id)?;
                self.api.delete(cal, id, &cur.etag)?;
                Ok(())
            }
            Err(ApiError::NotFound) | Ok(()) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Takes over one entry of a calendar. An error names the entry (calendar,
    /// ID, kind and the length of its description), so a record that cannot be
    /// read can be found again in the calendar.
    fn receive(&mut self, cal: Cal, ev: RemoteEvent, report: &mut Report) -> Result<Taken> {
        let context = entry_context(cal, &ev);
        self.receive_entry(cal, ev, report).map_err(|e| e.within(&context))
    }

    fn receive_entry(&mut self, cal: Cal, ev: RemoteEvent, report: &mut Report) -> Result<Taken> {
        if ev.cancelled {
            self.set_newer(&ev.id, false)?;
        }
        // A deleted invitation, even if the provider only says which ID is gone.
        if ev.cancelled
            && let Cal::Primary(account) = cal
            && self.owned_by(&invite_key(account))?.contains_key(&ev.id)
        {
            self.invite_cancelled(account, &ev.id, &ev.etag, report)?;
            return Ok(Taken::Yes);
        }
        match (cal, ev.marker()) {
            (Cal::Data, Some(RECORD)) if ev.cancelled => {
                if let Some(uid) = self.uid_for(cal, &ev.id)? {
                    self.apply(&uid, None, cal, &ev, report)?;
                }
            }
            (Cal::Data, Some(RECORD)) => {
                if self.unknown_key(&ev, None, report)? {
                    return Ok(Taken::Foreign);
                }
                let record = match self.try_open_with(self.keys, RECORD, &ev)? {
                    Ok(x) => x,
                    Err(e) => return self.unopened_record(cal, &ev, &e, report),
                };
                self.apply_record(record, cal, &ev, report)?;
            }
            (Cal::Data, Some(MIRROR)) => self.receive_mirror(&ev, report)?,
            (Cal::Data, Some(MARKS)) => {
                self.receive_marks(&ev, report)?;
            }
            (Cal::Data, Some(CLAIM)) => self.receive_claim(&ev, report)?,
            (Cal::Data, Some(ACCOUNTS)) if !ev.cancelled => self.receive_shared::<AccountList>(&ev, report)?,
            (Cal::Data, Some(SETTINGS)) if !ev.cancelled => self.receive_shared::<Shared>(&ev, report)?,
            (Cal::Data, Some(standings::STANDING)) => self.receive_standing(&ev, report)?,
            (Cal::Data, Some(standings::WEEK)) => self.receive_week(&ev, report)?,
            // Anything else in the data calendar is not ours.
            (Cal::Data, _) => {}
            (Cal::Primary(g), Some(MEMBER)) if self.is_group(g)? => self.receive_member(g, &ev, report)?,
            (Cal::Primary(g), Some(RSVP)) if self.is_group(g)? => self.receive_rsvp(g, &ev, report)?,
            (Cal::Primary(g), Some(SUGGEST)) if self.is_group(g)? => self.receive_suggestion(g, &ev, report)?,
            // A group's records, written by any member.
            (Cal::Primary(g), Some(RECORD)) if self.is_group(g)? => {
                if ev.cancelled {
                    if let Some(uid) = self.uid_for(cal, &ev.id)? {
                        self.apply(&uid, None, cal, &ev, report)?;
                    }
                    return Ok(Taken::Yes);
                }
                if self.unknown_key(&ev, Some(g), report)? {
                    return Ok(Taken::Foreign);
                }
                let record = match self.open_group_record(g, &ev)? {
                    Ok(x) => x,
                    Err(e) => return self.unopened_record(cal, &ev, &e, report),
                };
                // An event some members are invited to: the others only see the
                // host's busy time (their blockers), not the event.
                if let Item::Event(e) = &record.item
                    && !e.concerns(&self.member_tag())
                {
                    let uid = record.item.uid().to_owned();
                    self.apply(&uid, None, cal, &ev, report)?;
                    return Ok(Taken::Yes);
                }
                self.apply_record(record, cal, &ev, report)?;
            }
            (Cal::Primary(account), Some(INVITE)) => {
                if ev.private.get(OWNER).is_none_or(|t| *t == self.member_tag()) {
                    self.receive_invite(account, &ev)?;
                }
            }
            (Cal::Primary(account), Some(marker @ (BLOCKER | PLAIN))) => {
                let mine = ev.private.get(OWNER).is_none_or(|t| *t == self.member_tag());
                if mine {
                    self.track_owned(cal, &ev)?;
                } else if marker == PLAIN && !self.is_group(account)? {
                    // Someone else wrote an event into this person's calendar: shown and
                    // planned around like any other there. Only they can change it; their
                    // Kaboome would overwrite an edit. (In a group its record shows it.)
                    let uid = native_uid(account, &ev.id);
                    let remote = (!ev.cancelled).then(|| {
                        let mut e = native_event(account, &ev, &uid);
                        e.editable = false;
                        (Item::Event(e), google_clock(&ev))
                    });
                    self.set_listed(BY_OTHERS, &uid, true)?;
                    self.apply(&uid, remote, cal, &ev, report)?;
                    // Deleted by its author, it stays if it was changed here or waits in the review.
                    let kept = self.vault.item_with_clock(&uid)?.is_some();
                    self.set_listed(BY_OTHERS, &uid, kept)?;
                } else if ev.marker() == Some(BLOCKER) {
                    // Another member's busy time: shown in the group, never planned around.
                    let uid = native_uid(account, &ev.id);
                    let remote = (!ev.cancelled && ev.busy).then(|| {
                        let mut e = native_event(account, &ev, &uid);
                        (e.transp, e.editable, e.invited, e.description) = (Transp::Free, false, false, String::new());
                        (Item::Event(e), google_clock(&ev))
                    });
                    self.apply(&uid, remote, cal, &ev, report)?;
                }
            }
            // Records, invitations … of others in a calendar that is not a group here.
            (Cal::Primary(_), Some(_)) => {}
            (Cal::Primary(account), None) => {
                let uid = native_uid(account, &ev.id);
                // Remember even declined invitations so mail cannot resurrect them.
                if let Some(id) = &ev.ical_uid {
                    let key = self.keys.opaque_id(self.provider, "invitation", &[id]);
                    self.vault.set_meta(&format!("native.{key}"), uid.as_bytes())?;
                }
                self.note_accepted(&uid, &ev)?;
                // A declined invitation is gone from Kaboome's point of view.
                let remote = (!ev.cancelled && !ev.declined)
                    .then(|| (Item::Event(native_event(account, &ev, &uid)), google_clock(&ev)));
                self.apply(&uid, remote, cal, &ev, report)?;
            }
        }
        Ok(Taken::Yes)
    }

    /// A record that cannot be taken over as it stands at the provider.
    ///
    /// Damaged: if this device has the item, its version is sent again over it (the
    /// next push). If it deleted the item, the item comes back: what cannot be read
    /// any more may have been an edit, and an edit beats a deletion. Otherwise the
    /// entry is skipped and listed again next time.
    ///
    /// One written by a newer version is left alone: this device keeps what it has.
    fn unopened_record(&mut self, cal: Cal, ev: &RemoteEvent, why: &Unopened, report: &mut Report) -> Result<Taken> {
        let entry = entry_context(cal, ev);
        let error = match why {
            Unopened::Damaged(e) => e,
            Unopened::Newer => {
                self.set_newer(&ev.id, true)?;
                if report.newer.insert(ev.id.clone()) {
                    report.unreadable += 1;
                    report.skip(t!("sync.newer", entry = entry));
                }
                return Ok(Taken::Foreign);
            }
        };
        let uid = self.uid_for(cal, &ev.id)?;
        if let Some(uid) = &uid
            && (report.protected.contains(uid) || uid.starts_with("invite-") && self.vault.is_pending(uid)?)
        {
            // Until the review nothing is written over it. What it said is unknown, so
            // only the busy time shows (see `hide_details`).
            let mut mine = self.vault.item_with_clock(uid)?.map(|(i, _)| i);
            if let Some(i) = &mut mine {
                let group = self.group_of(i)?.is_some();
                hide(i, group);
            }
            report.put_off(uid, cal, mine.as_ref());
            return Ok(Taken::Damaged);
        }
        let mut dropped = None;
        if let Some(uid) = uid {
            let known = self.vault.item_with_clock(&uid)?.is_some();
            if known || self.bring_back(&uid)? {
                self.set_damaged(&uid, cal, &ev.id, &ev.etag, report)?;
                report.skip(if known {
                    t!("sync.damaged", entry = entry, error = error)
                } else {
                    t!("sync.damagedKept", entry = entry, error = error)
                });
                return Ok(Taken::Damaged);
            }
            dropped = self.row(&uid)?.is_some_and(|r| r.last_known().is_some_and(is_planned)).then_some(uid);
        }
        if let Some(uid) = dropped {
            // Gone here: the push removes the record.
            self.set_damaged(&uid, cal, &ev.id, &ev.etag, report)?;
            return Ok(Taken::Damaged);
        }
        report.unreadable += 1;
        report.skip(t!("sync.damagedUnknown", entry = entry, error = error));
        Ok(Taken::Damaged)
    }

    /// Restores an item deleted here from the last version known to be at the provider.
    ///
    /// Not focus time the planner dropped: no edit of the user's can be lost with it,
    /// and the planner would only drop it again.
    fn bring_back(&mut self, uid: &str) -> Result<bool> {
        let Some(row) = self.row(uid)? else { return Ok(false) };
        let Some(mut item) = row.base.or(row.over.flatten()).filter(|i| !is_planned(i)) else { return Ok(false) };
        let group = self.group_of(&item)?.is_some();
        hide(&mut item, group);
        let _gate = self.vault.exclusive();
        self.vault.put_synced(&item, &row.hlc)?;
        Ok(true)
    }

    /// An entry other than an item's record that a newer version wrote.
    fn leave_newer(&mut self, cal: Cal, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        self.unopened_record(cal, ev, &Unopened::Newer, report).map(|_| ())
    }

    fn newer_records(&self) -> Result<BTreeSet<String>> {
        self.listed(NEWER)
    }

    fn set_newer(&self, id: &str, newer: bool) -> Result<()> {
        self.set_listed(NEWER, id, newer)
    }

    /// Events another person's Kaboome wrote into a calendar here. They are shown and
    /// planned around, but nothing is derived from them at the provider yet: devices
    /// up to 0.2.0 do not know them and would delete the "Blocked" and the encrypted
    /// copy again at every sync. A later version can write both (#155).
    fn written_by_others(&self) -> Result<BTreeSet<String>> {
        self.listed(BY_OTHERS)
    }

    /// IDs kept in the table `meta`, one per line.
    fn listed(&self, key: &str) -> Result<BTreeSet<String>> {
        let list = self.vault.meta(key)?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&list).lines().map(str::to_owned).collect())
    }

    fn set_listed(&self, key: &str, id: &str, there: bool) -> Result<()> {
        let mut ids = self.listed(key)?;
        let changed = if there { ids.insert(id.to_owned()) } else { ids.remove(id) };
        if changed {
            self.vault.set_meta(key, ids.into_iter().collect::<Vec<_>>().join("\n").as_bytes())?;
        }
        Ok(())
    }

    /// Whether the entry was sealed with a key this device does not have (the
    /// own key or, with `group`, the group's): counted and skipped.
    fn unknown_key(&self, ev: &RemoteEvent, group: Option<Account>, report: &mut Report) -> Result<bool> {
        let expected = match group {
            None => self.keys.key_id().to_owned(),
            Some(g) => match self.group_keys(g)? {
                Some(k) => k.key_id().to_owned(),
                None => {
                    report.unreadable += 1;
                    return Ok(true);
                }
            },
        };
        let found = Sealer::key_id_of(&ev.description);
        if found.is_some_and(|k| k != expected) {
            report.unreadable += 1;
            return Ok(true);
        }
        Ok(false)
    }

    /// The member tag of this person (see `group::member_tag`).
    fn member_tag(&self) -> String {
        group::member_tag(self.provider, self.keys)
    }

    /// Whether `a` is a group (it has a group key).
    /// The accounts that are groups.
    fn groups(&self) -> Result<Vec<Account>> {
        let list = self.vault.account_list()?;
        Ok(list.live().into_iter().filter(|i| i.group_key.is_some()).map(|i| i.id).collect())
    }

    fn is_group(&self, a: Account) -> Result<bool> {
        Ok(self.vault.account_list()?.get(a).is_some_and(|i| i.group_key.is_some()))
    }

    /// The working keys of a group, if this device has its key.
    fn group_keys(&self, a: Account) -> Result<Option<WorkingKeys>> {
        let list = self.vault.account_list()?;
        let Some(sealed) = list.get(a).and_then(|i| i.group_key.clone()) else { return Ok(None) };
        let mk = group::open_key(self.provider, self.keys, self.ivs, a, &sealed)?;
        Ok(Some(mk.derive(self.provider)?))
    }

    /// The group whose calendar holds `item`: tasks, Kaboome's own events and
    /// worked time of a group. Focus time and states stay personal.
    fn group_of(&self, item: &Item) -> Result<Option<Account>> {
        let a = match item {
            Item::Task(t) => t.account,
            Item::Event(e) if e.origin == Origin::Local => e.account,
            Item::Block(b) if b.status != BlockStatus::Planned => b.account,
            _ => return Ok(None),
        };
        Ok(self.is_group(a)?.then_some(a))
    }

    fn open_group_record(&self, g: Account, ev: &RemoteEvent) -> Result<Opened> {
        let keys = self.group_keys(g)?.ok_or_else(|| SyncError::new(t!("sync.noGroupKey", account = g.as_str())))?;
        let mut record = match self.try_open_with(&keys, RECORD, ev)? {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };
        record.item = record.item.with_account(g);
        if let Some(over) = &mut record.over {
            for c in &mut over.contains {
                c.newest = c.newest.take().map(|(b, h)| (b.with_account(g), h));
            }
            for (_, (b, _)) in over.forks.values_mut() {
                *b = b.clone().with_account(g);
            }
        }
        // Only what belongs into a group comes from there.
        if self.group_of(&record.item)? != Some(g) {
            return Ok(Err(Unopened::Newer));
        }
        Ok(Ok(record))
    }

    /// A copy of another calendar's event. Taken over only if this device does not
    /// reach that calendar itself; otherwise it is just bookkeeping for reconciling.
    fn receive_mirror(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        if ev.cancelled {
            self.vault
                .db()
                .execute("DELETE FROM owned WHERE event_id = ?1 AND calendar LIKE 'mirror/%'", params![ev.id])?;
            if let Some(uid) = self.uid_for(Cal::Data, &ev.id)? {
                self.apply(&uid, None, Cal::Data, ev, report)?;
            }
            return Ok(());
        }
        if self.unknown_key(ev, None, report)? {
            // Written by a device that did not know of the rotation: sent again (`reconcile_mirrors`).
            if self.retired_key(ev)? {
                self.vault
                    .db()
                    .execute("DELETE FROM owned WHERE event_id = ?1 AND calendar LIKE 'mirror/%'", params![ev.id])?;
            }
            return Ok(());
        }
        let (item, hlc) = match self.try_open_with(self.keys, MIRROR, ev)? {
            Ok(Record { item, hlc, .. }) => (item, hlc),
            Err(Unopened::Newer) => return self.leave_newer(Cal::Data, ev, report),
            Err(Unopened::Damaged(e)) => {
                // Whoever reaches that calendar writes the copy again (see `reconcile_mirrors`).
                self.vault
                    .db()
                    .execute("DELETE FROM owned WHERE event_id = ?1 AND calendar LIKE 'mirror/%'", params![ev.id])?;
                report.unreadable += 1;
                report.skipped.push(t!("sync.damagedUnknown", entry = entry_context(Cal::Data, ev), error = e));
                return Ok(());
            }
        };
        let account = match &item {
            Item::Event(e) if e.origin == Origin::Google => e.account,
            _ => {
                report.skip(t!("sync.mirrorNotEvent", id = ev.id));
                return Ok(());
            }
        };
        if self.api.connected(account) {
            let fp = self.item_fingerprint(&item);
            return self.set_owned_key(&mirror_key(account), &ev.id, &ev.etag, &fp);
        }
        let uid = item.uid().to_owned();
        self.apply(&uid, Some((item, hlc)), Cal::Data, ev, report)
    }

    fn apply_record(&mut self, r: Record, cal: Cal, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        let uid = r.item.uid().to_owned();
        self.apply_over(&uid, Some((r.item, r.hlc)), r.over, cal, ev, report)?;
        // Nothing is decided by it yet. Not if the record was put off.
        if !self.row(&uid)?.is_some_and(|row| row.cal == cal && row.etag == ev.etag) {
            return Ok(());
        }
        // Missing: never moved here, or an older version wrote the record. That one moved
        // nothing, so the time stays if it was in this calendar. But it may have seen
        // more than the mover had, and nobody knows what.
        let known = self.place(&uid, cal)?;
        // That it was brought back holds until the next move, for a missing one as well.
        let same_move = match (&r.place.moved, &known.moved) {
            (Some(theirs), Some(mine)) => theirs.at == mine.at,
            (theirs, _) => theirs.is_none(),
        };
        let back = r.place.back || (known.back && same_move);
        let moved = r.place.moved.or(known.moved.map(|m| Moved { seen: None, ..m }));
        if let Some(m) = &moved {
            self.vault.observe(&m.at)?;
        }
        self.set_place(&uid, cal, &Place { moved, back })?;
        self.forget_moves(&uid, cal)
    }

    /// Takes over a remote version (or deletion) of `uid`, merging with local edits.
    fn apply(
        &mut self,
        uid: &str,
        remote: Option<(Item, String)>,
        cal: Cal,
        ev: &RemoteEvent,
        report: &mut Report,
    ) -> Result<()> {
        self.apply_over(uid, remote, None, cal, ev, report)
    }

    /// `over`: see `Over`.
    fn apply_over(
        &mut self,
        uid: &str,
        remote: Option<(Item, String)>,
        over: Option<WrittenOver>,
        cal: Cal,
        ev: &RemoteEvent,
        report: &mut Report,
    ) -> Result<()> {
        if report.protected.contains(uid) {
            // Nothing newer: what this device sent itself.
            if let (Some(r), Some((theirs, _)), None) = (self.row(uid)?, &remote, &over)
                && (r.cal, &r.event_id) == (cal, &ev.id)
                && r.base.as_ref() == Some(&without_acks(cal, theirs.clone()))
            {
                return self.set_row(uid, cal, &ev.id, &ev.etag, r.base.as_ref(), &r.hlc);
            }
            report.put_off(uid, cal, remote.as_ref().map(|(r, _)| r));
            return Ok(());
        }
        // Local edits may arrive meanwhile on another connection (the app's).
        let _gate = self.vault.exclusive();
        // So may a mail with an invitation or its new version.
        if uid.starts_with("invite-") && self.vault.is_pending(uid)? {
            report.put_off(uid, cal, remote.as_ref().map(|(r, _)| r));
            return Ok(());
        }
        let row = self.row(uid)?;
        // What this device last knew to be at the provider. If the record was damaged and
        // is whole again, that is the version before the damage; for a deletion it does
        // not count, so that the item stays.
        let whole = remote.is_some();
        let was_here = row.as_ref().is_some_and(Row::holds_a_record);
        let had = row.is_some() || self.vault.item_with_clock(uid)?.is_some();
        let noted = row.as_ref().and_then(|r| r.written_over.clone());
        let mine = match row {
            Some(r) => r.base.or(r.over.flatten().filter(|_| whole)).map(|b| (b, r.hlc)),
            None => match report.left.remove(uid).filter(|_| whole) {
                Some(left) => {
                    // Moved, not deleted: whoever could read it still may.
                    if let Some((shown, hidden)) = left.hidden
                        && let Some((l, hlc)) = self.vault.item_with_clock(uid)?
                        && l == hidden
                    {
                        self.vault.put_synced(&shown, &hlc)?;
                    }
                    Some(left.base)
                }
                None => None,
            },
        };
        let (mut base, mut unknown_base) = (mine.as_ref().map(|(b, _)| b.clone()), false);
        let mine_left = mine.clone().filter(|_| !whole);
        // Written over a damaged record by a device that did not know what was in it: then the
        // base may be an older one. What comes of it contains what both sides knew. (A device
        // that never had the item just takes it.)
        let (mut over, mut first_heard, mut shared) = (over, false, vec![]);
        if let Some(theirs) = over.take_if(|_| had) {
            let heard = theirs.heard(noted.as_ref(), mine, self.vault.tz());
            unknown_base = heard.base.is_none();
            base = heard.base.map(|(b, _)| b);
            (over, first_heard, shared) = (Some(heard.over), heard.news, heard.shared);
        }
        let mut base = base.map(|b| without_acks(cal, b));
        let mut shared: Vec<_> = shared.into_iter().map(|b| without_acks(cal, b)).collect();
        // What the other version shows was confirmed after the damage, and counts.
        if first_heard {
            if let Some((shown, _)) = self.hide_details(uid)? {
                self.say_hidden(&shown, "sync.hiddenInGroup", report)?;
            }
            for b in base.iter_mut().chain(&mut shared) {
                let group = self.group_of(b)?.is_some();
                hide(b, group);
            }
        }
        // Acknowledged reminders are the user's own: no change to a group's item.
        let mut acks = Vec::new();
        let local = self.vault.item_with_clock(uid)?.map(|(mut l, h)| {
            if cal != Cal::Data {
                acks = take_acks(&mut l);
            }
            (l, h)
        });
        let remote = remote.map(|(r, rh)| (without_acks(cal, r), rh));
        let Some((r, rh)) = remote else {
            // If it was edited here while deleted elsewhere, the edit wins and is sent
            // again (reviving the event), without its details: the user took them away
            // with the event, and is asked again. A guest's marks in a group event are no such
            // edit: the host's cancellation reaches them.
            let me = self.member_tag();
            let only_marks = |l: &Item| match (l, &base) {
                (Item::Event(l), Some(Item::Event(b))) => {
                    (l.hosted_by_other(&me) && same_but_marks(l, b)) || same_but_answers(l, b)
                }
                _ => false,
            };
            if let Some((l, _)) = &local
                && (base.as_ref() == Some(l) || only_marks(l))
            {
                self.vault.remove_synced(uid)?;
                report.removed += 1;
            } else if let Some((l, _)) = &local
                && is_native(l)
            {
                self.drop_gone_native(uid, l, cal, ev, report)?;
            } else {
                if was_here && self.vault.item_with_clock(uid)?.is_some() {
                    self.set_brought_back(uid, cal)?;
                }
                if let Some(base) = mine_left {
                    let hidden = self.hide_details(uid)?;
                    report.left.insert(uid.to_owned(), Left { base, hidden });
                }
            }
            self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
            return Ok(());
        };
        self.vault.observe(&rh)?;
        match local {
            // Deleted here, unchanged there: the deletion is pushed later.
            None if base.as_ref() == Some(&r) => {}
            None if matches!((&base, &r), (Some(Item::Event(b)), Item::Event(r)) if same_but_answers(r, b)) => {}
            // New, or edited there while deleted here (the edit wins).
            None => {
                self.vault.put_synced(&r, &rh)?;
                report.received += 1;
            }
            Some((l, _)) if l == r => {}
            Some((l, _)) if base.as_ref() == Some(&l) => {
                self.vault.put_synced(&with_acks(r.clone(), acks), &rh)?;
                report.received += 1;
            }
            // Only changed here: pushed later.
            Some(_) if base.as_ref() == Some(&r) => {}
            // Planned on another device without having seen this one, which may have been
            // moved by hand.
            Some((l, _)) if unknown_base && matches!(l, Item::Block(_)) => {
                let hlc = self.vault.tick()?;
                self.vault.put_synced(&with_acks(l, acks), &hlc)?;
                report.merged += 1;
            }
            Some((l, lh)) => {
                let merged = merge_sharing(base.as_ref(), &shared, (&l, &lh), (&r, &rh), self.vault.tz());
                // Without a base the newer version stays as it is, and as old as it is: with
                // a new clock it would win over one that is newer still.
                let hlc = if base.is_none() { lh.max(rh.clone()) } else { self.vault.tick()? };
                self.vault.put_synced(&with_acks(merged, acks), &hlc)?;
                report.merged += 1;
            }
        }
        self.set_row(uid, cal, &ev.id, &ev.etag, Some(&r), &rh)?;
        self.set_written_over(uid, over.as_ref())
    }

    fn push_item(&mut self, uid: &str, now: Timestamp, report: &mut Report) -> Result<()> {
        for _ in 0..4 {
            // The app holds a record in the same step that changes it.
            let gate = self.vault.exclusive();
            let held = self.vault.held(now)?;
            if held.contains(uid) {
                report.held = true;
                return Ok(());
            }
            let newer = self.newer_records()?;
            let local = self.vault.item_with_clock(uid)?;
            let row = self.row(uid)?;
            drop(gate);
            // Focus time follows from the rest: another device would see it change without
            // the reason, and plan it anew.
            let block = |i: Option<&Item>| matches!(i, Some(Item::Block(_)));
            if !held.is_empty()
                && (block(local.as_ref().map(|(i, _)| i)) || block(row.as_ref().and_then(|r| r.last_known())))
            {
                report.held = true;
                return Ok(());
            }
            let in_sync = match (&local, &row) {
                (None, None) => true,
                (Some((l, _)), Some(r)) => {
                    r.base.as_ref() == Some(&without_acks(r.cal, l.clone()))
                        && !r.written_over.as_ref().is_some_and(|o| o.unsent)
                }
                _ => false,
            };
            if in_sync {
                return Ok(());
            }
            // What this version cannot read it must not write over (nor delete).
            if !newer.is_empty() {
                let id = match (&row, &local) {
                    (Some(r), _) => r.event_id.clone(),
                    (None, Some((item, _))) => self.record_id(item)?,
                    (None, None) => return Ok(()),
                };
                if newer.contains(&id) {
                    if report.newer.insert(id) {
                        report.skipped.push(t!("sync.newer", entry = uid));
                    }
                    return Ok(());
                }
            }
            // A copy of a calendar this device does not reach: read-only here.
            if matches!(&row, Some(r) if r.cal == Cal::Data && matches!(&r.base, Some(Item::Event(e)) if e.origin == Origin::Google))
            {
                report.skipped.push(t!("sync.mirrorReadOnly", uid = uid));
                return Ok(());
            }
            let group_row = matches!(&row, Some(r) if matches!(r.cal, Cal::Primary(g) if self.is_group(g).unwrap_or(false))
                && r.event_id != native_event_id(g_of(r.cal), uid));
            let native = matches!(&local, Some((Item::Event(e), _)) if e.origin == Origin::Google)
                || (matches!(&row, Some(r) if r.cal != Cal::Data) && !group_row);
            let mut local = local;
            // Deleted since the record was found damaged (see `unopened_record`): it is
            // back, and sent at once, so that this happens only once.
            if !native
                && local.is_none()
                && let Some(r) = row.as_ref().filter(|r| r.over.is_some())
            {
                // Not while its calendar refuses: then the deletion waits as it is.
                if r.cal != Cal::Data {
                    self.api.get(r.cal, &r.event_id)?;
                }
                if self.bring_back(uid)? {
                    report.skip(format!("{uid}: {}", t!("sync.deletionWaits")));
                    local = self.vault.item_with_clock(uid)?;
                }
            }
            let outcome = if native { self.push_native(uid, local, row)? } else { self.push_record(uid, local, row)? };
            match outcome {
                Outcome::Pushed => report.pushed += 1,
                Outcome::DeletedRemote => report.deleted_remote += 1,
                Outcome::Unchanged => {}
                Outcome::Skipped(why) => report.skipped.push(format!("{uid}: {why}")),
                Outcome::Retry(cal, id) => {
                    report.retries += 1;
                    let current = self.api.get(cal, &id)?;
                    // Deleted or moved while a change waits: the next pull puts that off.
                    if current.cancelled && report.protected.contains(uid) {
                        return Ok(());
                    }
                    if current.cancelled
                        && let Some((l, _)) = self.vault.item_with_clock(uid)?.filter(|(l, _)| is_native(l))
                    {
                        self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                        self.drop_gone_native(uid, &l, cal, &current, report)?;
                        return Ok(());
                    }
                    if current.cancelled {
                        // Perhaps moved to another calendar since the pull: then it is new
                        // there, and is merged against the base this row still has. (No
                        // base: the pull has seen the deletion, and nothing elsewhere.)
                        let row = self.row(uid)?.filter(|r| (r.cal, &r.event_id) == (cal, &id));
                        let was_here = !native && row.as_ref().is_some_and(Row::holds_a_record);
                        if !native && row.is_some_and(|r| r.base.is_some()) {
                            // Asked first: that its invitation is gone makes the event private.
                            let answered = self.only_answered(uid)?;
                            if self.moved_since(uid, cal, &id, report)? {
                                continue;
                            }
                            // There, but it waits for the review: so does this edit.
                            if report.put_off.contains_key(uid) {
                                return Ok(());
                            }
                            if let Some(event) = answered {
                                let gone = self.invite_gone(&event);
                                report.skipped.retain(|s| *s != gone);
                                self.vault.remove_synced(uid)?;
                                self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                                report.removed += 1;
                                return Ok(());
                            }
                            if let Some((shown, _)) = self.hide_details(uid)? {
                                self.say_hidden(&shown, "sync.backInGroup", report)?;
                            }
                        }
                        // Not for a move to where the event had been before.
                        if was_here {
                            self.set_brought_back(uid, cal)?;
                        }
                        // Deleted elsewhere: keep the tombstone's etag so the update revives it.
                        self.set_row(uid, cal, &id, &current.etag, None, "")?;
                    } else {
                        let etag = current.etag.clone();
                        let entry = entry_context(cal, &current);
                        let record = current.marker() == Some(RECORD);
                        let retired = cal == Cal::Data && self.retired_key(&current)?;
                        let deferred = report.deferred;
                        let taken = self.receive(cal, current, report)?;
                        // An invitation for it arrived meanwhile: both sides wait until
                        // the user has decided. The row is not damaged, just not merged.
                        if report.deferred > deferred {
                            return Ok(());
                        }
                        // From a newer version: it stays, and so does the base to merge
                        // this device's change with once it can be read.
                        if self.newer_records()?.contains(&id) {
                            return Ok(());
                        }
                        let here = self.vault.item_with_clock(uid)?.is_some();
                        match taken {
                            // Where this device's own item belongs (one it made itself,
                            // like a block with a derived UID): its version goes over it.
                            Taken::Damaged if here => self.set_damaged(uid, cal, &id, &etag, report)?,
                            Taken::Foreign if here && retired => self.set_damaged(uid, cal, &id, &etag, report)?,
                            // Focus time dropped here: its record goes, damaged or not.
                            Taken::Damaged if self.row(uid)?.is_some_and(|r| r.over.is_some()) => {}
                            Taken::Damaged => return Ok(()),
                            // A version this device cannot read stays: the change waits here.
                            Taken::Foreign => {
                                report.skip(t!("sync.waits", entry = entry));
                                return Ok(());
                            }
                            // A group event that no longer concerns this person.
                            Taken::Yes if record && here && self.row(uid)?.is_none() => {
                                report.skip(format!("{uid}: {}", t!("sync.notHost")));
                                return Ok(());
                            }
                            Taken::Yes => {}
                        }
                    }
                    continue;
                }
            }
            return Ok(());
        }
        // Only this item waits, everything else goes on.
        report.skip(t!("sync.tooManyEdits", uid = uid));
        Ok(())
    }

    /// An event of the provider's own is gone for this device and was edited here. Kaboome
    /// cannot create it anew there, so it goes here as well, and the sync says why, and that
    /// the edit went with it.
    fn drop_gone_native(
        &mut self,
        uid: &str,
        item: &Item,
        cal: Cal,
        ev: &RemoteEvent,
        report: &mut Report,
    ) -> Result<()> {
        self.vault.remove_synced(uid)?;
        report.removed += 1;
        let title = item.summary();
        report.skip(match cal {
            Cal::Primary(_) if ev.declined && !ev.cancelled => t!("sync.nativeDeclined", title = title),
            Cal::Primary(_) if ev.cancelled => t!("sync.nativeDeleted", title = title),
            // Only the copy another device made of it, or no longer listed: nobody says that
            // the event itself was deleted.
            _ => t!("sync.nativeGone", title = title),
        });
        Ok(())
    }

    /// The event, if nothing but guests' answers changed here (see `same_but_answers`).
    fn only_answered(&self, uid: &str) -> Result<Option<Event>> {
        let base = self.row(uid)?.and_then(|r| r.base);
        Ok(match (self.vault.item_with_clock(uid)?, base) {
            (Some((Item::Event(l), _)), Some(Item::Event(b))) if same_but_answers(&l, &b) => Some(l),
            _ => None,
        })
    }

    fn invite_gone(&self, e: &Event) -> String {
        t!("sync.inviteCancelled", when = crate::diff::local(e.start, self.vault.tz()))
    }

    /// Whether an edit the user made here before another change came into the review is
    /// sent although that one waits. Otherwise the other devices would not hear of it and
    /// go on showing what it took back. Only over the version it was made on: a newer one
    /// waits for the review, and so does the edit.
    fn sends_own_edit(&self, uid: &str, report: &Report) -> Result<bool> {
        let Some((item, _)) = self.vault.item_with_clock(uid)? else { return Ok(false) };
        Ok(!is_native(&item) && !report.put_off.contains_key(uid) && self.row(uid)?.is_some_and(|r| r.base.is_some()))
    }

    /// Whether the record of `uid`, gone from `cal` since the pull, turns up in another
    /// calendar. They are listed now: waiting for the next pull could be for good, as a
    /// full listing need not name a deletion.
    fn moved_since(&mut self, uid: &str, cal: Cal, id: &str, report: &mut Report) -> Result<bool> {
        let others: Vec<_> =
            self.accounts()?.into_iter().filter(|a| self.reaches(*a, report)).map(Cal::Primary).collect();
        for other in std::iter::once(Cal::Data).chain(others).filter(|c| *c != cal) {
            let pulled = self.pull_calendar(other, report);
            match other {
                Cal::Primary(a) => self.unless_refused(a, pulled, report)?,
                Cal::Data => pulled?,
            }
        }
        self.say_what_came_back(report)?;
        Ok(self.row(uid)?.is_some_and(|r| (r.cal, r.event_id.as_str()) != (cal, id)))
    }

    /// The entry ID of an item's record: in the data calendar, or in its group's.
    fn record_id(&self, item: &Item) -> Result<String> {
        let keys = match self.group_of(item)? {
            Some(g) => self.group_keys(g)?,
            None => None,
        };
        Ok(keys.as_ref().unwrap_or(self.keys).opaque_id(self.provider, RECORD, &[item.uid()]))
    }

    fn push_record(&mut self, uid: &str, local: Option<(Item, String)>, mut row: Option<Row>) -> Result<Outcome> {
        // A group event someone else hosts: only the host's devices change it.
        // This person answers with an RSVP record instead; a removal here only
        // forgets it on this device.
        let me = self.member_tag();
        let other_host = |i: Option<&Item>| matches!(i, Some(Item::Event(e)) if e.hosted_by_other(&me));
        if other_host(local.as_ref().map(|(i, _)| i))
            || (local.is_none() && other_host(row.as_ref().and_then(|r| r.base.as_ref())))
        {
            if local.is_none() {
                self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                return Ok(Outcome::DeletedRemote);
            }
            if let (Some((Item::Event(l), _)), Some(Item::Event(b))) =
                (&local, row.as_ref().and_then(|r| r.base.as_ref()))
            {
                if same_but_marks(l, b) {
                    return Ok(Outcome::Unchanged);
                }
                // Only if the suggestion says all of it: nothing of the edit gets lost.
                let edit = Edit::between(b, l);
                if edit.apply(b).is_some_and(|a| same_but_marks(&a, l)) {
                    return self.send_suggestion(l, b, edit);
                }
            }
            return Ok(Outcome::Skipped(t!("sync.notHost")));
        }
        // Where the record lives: the data calendar, or a group's calendar.
        let group = match &local {
            Some((item, _)) => self.group_of(item)?,
            None => row.as_ref().and_then(|r| match r.cal {
                Cal::Primary(g) => Some(g),
                Cal::Data => None,
            }),
        };
        let cal = group.map_or(Cal::Data, Cal::Primary);
        let group_keys = match group {
            Some(g) => {
                Some(self.group_keys(g)?.ok_or_else(|| SyncError::new(t!("sync.noGroupKey", account = g.as_str())))?)
            }
            None => None,
        };
        let keys = group_keys.as_ref().unwrap_or(self.keys);
        if !self.api.connected(cal.account()) {
            return Ok(Outcome::Skipped(t!("sync.groupOffline", account = cal.account().as_str())));
        }
        // Moved into or out of a group: the old record goes. (Deleted here, `cal` is its own.)
        let old = if local.is_some() { row.take_if(|r| r.cal != cal) } else { None };
        let id = row.as_ref().map_or_else(|| keys.opaque_id(self.provider, RECORD, &[uid]), |r| r.event_id.clone());
        let Some((item, hlc)) = local.map(|(i, h)| (without_acks(cal, i), h)) else {
            let row = row.expect("without a local version there is a row");
            return match self.api.delete(cal, &row.event_id, &row.etag) {
                Ok(()) | Err(ApiError::NotFound) => {
                    self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                    Ok(Outcome::DeletedRemote)
                }
                Err(ApiError::PreconditionFailed) => Ok(Outcome::Retry(cal, row.event_id)),
                Err(e) => Err(e.into()),
            };
        };
        // An edit made before the version it now goes over: that one had a newer clock, but nothing
        // new in it. Within a stretch the clocks have to rise (see sync/damages.rs).
        let hlc = match &row {
            Some(r) if r.over.is_none() && r.hlc > hlc => self.vault.tick()?,
            _ => hlc,
        };
        let sealed_item = match group {
            Some(_) => item.clone().with_account(Account::new(group::PLACEHOLDER).expect("valid id")),
            None => item.clone(),
        };
        let written_over = row.as_mut().and_then(|r| match r.over.take() {
            Some(known) => {
                let known = known.map(|k| (k, r.hlc.clone()));
                Some(WrittenOver::found(r.etag.clone(), known, r.written_over.take()))
            }
            None => r.written_over.take().map(|o| WrittenOver { unsent: false, ..o }),
        });
        let place = match &old {
            Some(r) => {
                let seen = Some(r.hlc.clone()).filter(|h| r.over.is_none() && !h.is_empty());
                Place { moved: Some(Moved { at: self.vault.tick()?, seen }), back: false }
            }
            None => self.place(uid, cal)?,
        };
        // Sealed before the old record goes: too long for one entry, it stays where it is.
        // Without what else is noted if it only fits like that.
        let ev = match &written_over {
            Some(o) => {
                // Where stretches begin goes first, then the versions known, the oldest first.
                let mut forms = (0..Self::forms_of(o)).flat_map(|form| {
                    let over = || self.over_to_seal(o, form, group.is_some(), &sealed_item);
                    [(Some(over()), place.clone()), (Some(over()), Place::default())]
                });
                let seal = |(over, place)| self.seal_record(keys, &id, &sealed_item, &hlc, over, place);
                let first = seal(forms.next().expect("at least one form"));
                forms.fold(first, |ev, form| ev.or_else(|_| seal(form)))?
            }
            None => {
                let seal = |place| self.seal_record(keys, &id, &sealed_item, &hlc, None, place);
                seal(place.clone()).or_else(|_| seal(Place::default()))?
            }
        };
        if let Some(r) = old {
            // Noted first: if the sync breaks off after the deletion, it is still known.
            self.set_place(uid, cal, &place)?;
            match self.api.delete(r.cal, &r.event_id, &r.etag) {
                Ok(()) | Err(ApiError::NotFound) => {}
                Err(ApiError::PreconditionFailed) => return Ok(Outcome::Retry(r.cal, r.event_id)),
                Err(e) => return Err(e.into()),
            }
            self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
        }
        let res = match &row {
            Some(r) => self.api.update(cal, &ev, &r.etag),
            None => self.api.insert(cal, &ev),
        };
        match res {
            Ok(saved) => {
                self.set_row(uid, cal, &id, &saved.etag, Some(&item), &hlc)?;
                self.set_written_over(uid, written_over.as_ref())?;
                self.forget_moves(uid, cal)?;
                Ok(Outcome::Pushed)
            }
            Err(ApiError::PreconditionFailed | ApiError::Conflict | ApiError::NotFound) => Ok(Outcome::Retry(cal, id)),
            Err(e) => Err(e.into()),
        }
    }

    fn push_native(&mut self, uid: &str, local: Option<(Item, String)>, row: Option<Row>) -> Result<Outcome> {
        let Some(row) = row else {
            return Ok(Outcome::Skipped(t!("sync.googleCreateOnly")));
        };
        let Cal::Primary(account) = row.cal else { unreachable!("native events live in primary calendars") };
        let Some((item, hlc)) = local else {
            // Removed here: deleted if it is the user's own event, declined if it is
            // an invitation. Who organizes it is decided by the current version at
            // the provider, not by the (possibly older) local copy.
            let cur = match self.api.get(row.cal, &row.event_id) {
                Ok(cur) => Some(cur),
                Err(ApiError::NotFound) => None,
                Err(e) => return Err(e.into()),
            };
            let res = match &cur {
                None => Ok(()),
                Some(c) if c.cancelled || c.declined => Ok(()),
                Some(c) if c.etag != row.etag => Err(ApiError::PreconditionFailed),
                Some(c) if c.organizer_self => self.api.delete(row.cal, &row.event_id, &row.etag),
                Some(_) => self.api.decline(row.cal, &row.event_id, &row.etag),
            };
            return match res {
                Ok(()) | Err(ApiError::NotFound) => {
                    self.vault.db().execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
                    Ok(Outcome::DeletedRemote)
                }
                Err(ApiError::PreconditionFailed) => Ok(Outcome::Retry(row.cal, row.event_id)),
                Err(e) => Err(e.into()),
            };
        };
        let Item::Event(e) = &item else {
            return Ok(Outcome::Skipped(t!("sync.googleKind")));
        };
        if e.account != account {
            return Ok(Outcome::Skipped(t!("sync.googleAccount")));
        }
        if !e.editable {
            return Ok(Outcome::Skipped(t!("sync.googleReadOnly", uid = uid)));
        }
        // Patch onto the current event, so organizer, attendees etc. stay as they are.
        let mut ev = self.api.get(row.cal, &row.event_id)?;
        if ev.etag != row.etag {
            return Ok(Outcome::Retry(row.cal, row.event_id));
        }
        ev.summary.clone_from(&e.summary);
        ev.description.clone_from(&e.description);
        ev.location.clone_from(&e.location);
        (ev.start, ev.end, ev.all_day, ev.busy) = (e.start, e.end, e.all_day, e.transp == Transp::Busy);
        match self.api.update(row.cal, &ev, &row.etag) {
            Ok(saved) => {
                self.set_row(uid, row.cal, &row.event_id, &saved.etag, Some(&item), &hlc)?;
                Ok(Outcome::Pushed)
            }
            Err(ApiError::PreconditionFailed) => Ok(Outcome::Retry(row.cal, row.event_id)),
            Err(e) => Err(e.into()),
        }
    }

    /// Makes the blockers and plaintext copies at Google match what the snapshot implies.
    fn reconcile_owned(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        let Some(snapshot) = self.settled(now, report)? else { return Ok(()) };
        let mut snapshot: BTreeMap<String, Item> = snapshot.into_iter().map(|(uid, (i, _))| (uid, i)).collect();
        // Edits whose record is not sent yet, because a change to it waits in the review.
        let mut unsent = Vec::new();
        for uid in report.protected.iter().chain(report.put_off.keys()) {
            let base = self.row(uid)?.and_then(|r| r.base);
            if base.is_some()
                && !report.agreed.contains(uid)
                && snapshot.get(uid).is_some_and(|mine| Some(mine) != base.as_ref())
            {
                unsent.push(uid);
            }
        }
        for (uid, (_, theirs)) in &report.put_off {
            match theirs {
                Some(t) => snapshot.insert(uid.clone(), t.clone()),
                None => snapshot.remove(uid),
            };
        }
        // Either side may have taken details back that the other still has: this device with
        // the edit, another one since the pull. Until the review only the busy time shows.
        for uid in unsent {
            if let Some(item) = snapshot.get_mut(uid) {
                let group = self.group_of(item)?.is_some();
                hide(item, group);
            }
        }
        // Only what is still ahead: the past is Kaboome's alone. Whatever Kaboome
        // put into a calendar goes again once it is over; only native events stay.
        let desired = self.derived(&snapshot, now, now, report)?;
        let owned = self.owned()?;
        for ((cal, id), ev) in &desired {
            if self.reaches(cal.account(), report) {
                let done = self.write_owned(*cal, ev, owned.get(&(*cal, id.clone())), report);
                self.unless_refused(cal.account(), done, report)?;
            }
        }
        for ((cal, id), (etag, _)) in owned {
            if !desired.contains_key(&(cal, id.clone())) && self.reaches(cal.account(), report) {
                let done = self.delete_owned(cal, &id, &etag, report);
                self.unless_refused(cal.account(), done, report)?;
            }
        }
        Ok(())
    }

    /// The blockers and plaintext copies that `snapshot` implies, from `lo` to the horizon
    /// after `now`.
    fn derived(
        &self,
        snapshot: &BTreeMap<String, Item>,
        lo: Timestamp,
        now: Timestamp,
        report: &Report,
    ) -> Result<BTreeMap<(Cal, String), RemoteEvent>> {
        let settings = self.vault.settings().clone();
        let gap = SignedDuration::from_mins(settings.blocker_merge_gap_mins as i64);
        let hi = now + SignedDuration::from_hours(24 * settings.horizon_days as i64);
        let tz = self.vault.tz().clone();
        let known = self.accounts()?;
        let groups = self.groups()?;

        // The calendars at the provider this device uses for the accounts.
        let tags: BTreeMap<Account, String> = known
            .iter()
            .filter_map(|a| Some((*a, crate::model::calendar_tag(self.provider, &self.api.binding(*a)?))))
            .collect();

        // What makes a calendar look busy or (for tasks) planned-but-free, with the
        // item behind each piece so the entry can link back to it. Worked and
        // running blocks are what happened, not what is planned: never shown.
        // The calendars listed with each busy piece show it already (natively or
        // as a plaintext copy) and get no "Blocked" on top.
        let mut busy: Vec<(Vec<Account>, Interval, String)> = Vec::new();
        let mut free: Vec<(Account, Interval, String)> = Vec::new();
        // Who shows what: an invitation to someone whose calendar is connected here too
        // is delivered there, so one event comes as two entries. Told by title and time,
        // which every device knows, also one that does not reach both calendars.
        let mut showing: BTreeMap<(&str, Interval), BTreeSet<Account>> = BTreeMap::new();
        let others = self.written_by_others()?;
        for item in snapshot.values().filter(|i| !others.contains(i.uid())) {
            match item {
                Item::Event(e) if e.transp == Transp::Busy => {
                    let shown = if e.origin == Origin::Google { vec![e.account] } else { plaintext_targets(e, &known, &groups, &tags) };
                    for occ in e.occurrences(&tz, lo, hi) {
                        if !groups.contains(&e.account) && !shown.is_empty() {
                            showing.entry((e.title_shown(), occ)).or_default().extend(&shown);
                        }
                        busy.push((shown.clone(), occ, e.uid.clone()));
                    }
                }
                Item::Block(b) if !b.is_actual() && b.end > lo && b.start < hi => match b.transp {
                    Transp::Busy => busy.push((vec![], (b.start, b.end), b.uid.clone())),
                    Transp::Free => free.push((b.account, (b.start, b.end), b.uid.clone())),
                },
                _ => {}
            }
        }

        for (shown, occ, uid) in busy.iter_mut().filter(|(shown, ..)| !shown.is_empty()) {
            if let Some(Item::Event(e)) = snapshot.get(uid)
                && let Some(all) = showing.get(&(e.title_shown(), *occ))
            {
                *shown = all.iter().copied().collect();
            }
        }

        let tag = self.member_tag();
        let mut desired: BTreeMap<(Cal, String), RemoteEvent> = BTreeMap::new();
        for account in known.iter().copied().filter(|a| self.reaches(*a, report)) {
            let busy_here: Vec<(Interval, String)> =
                busy.iter().filter(|(shown, ..)| !shown.contains(&account)).map(|(_, i, u)| (*i, u.clone())).collect();
            let busy_merged = merge_runs(busy_here, gap);
            let busy_spans: Vec<Interval> = busy_merged.iter().map(|(i, _)| *i).collect();
            // Free task blocks only in their own calendar, and only where nothing busy is shown.
            let free_here: Vec<(Interval, String)> = free
                .iter()
                .filter(|(a, ..)| *a == account)
                .flat_map(|(_, i, u)| subtract(&[*i], &busy_spans).into_iter().map(move |p| (p, u.clone())))
                .collect();
            for (merged, is_busy) in [(busy_merged, true), (merge_runs(free_here, SignedDuration::ZERO), false)] {
                for ((s, e), first) in merged.into_iter().filter(|((s, e), _)| *e > lo && *s < hi) {
                    let id = self.keys.opaque_id(
                        self.provider,
                        BLOCKER,
                        &[
                            account.as_str(),
                            if is_busy { "busy" } else { "free" },
                            &s.as_second().to_string(),
                            &e.as_second().to_string(),
                        ],
                    );
                    let mut ev = RemoteEvent::new(id.clone(), s, e);
                    ev.summary = BLOCKED_TITLE.into();
                    ev.busy = is_busy;
                    ev.description = link_text(&settings.link_base, self.keys, self.provider, &first);
                    ev.private.insert("kb".into(), BLOCKER.into());
                    ev.private.insert(OWNER.into(), tag.clone());
                    desired.insert((Cal::Primary(account), id), ev);
                }
            }
        }
        for item in snapshot.values() {
            let Item::Event(e) = item else { continue };
            // Plaintext copies: in the home calendar of a released event, and in every
            // calendar it is also shown in with details. Derived like blockers: edits
            // and deletions follow, edits made in a copy at the provider are overwritten.
            for target in plaintext_targets(e, &known, &groups, &tags) {
                if !self.api.connected(target) {
                    continue;
                }
                // One copy per occurrence in the window (also for recurring events).
                // The invitation itself shows it in the home calendar.
                if target == e.account && e.invite.is_native() && !groups.contains(&e.account) {
                    continue;
                }
                for (s, end) in e.occurrences(&tz, lo, hi) {
                    let start = s.as_second().to_string();
                    let id = if target == e.account {
                        self.keys.opaque_id(self.provider, PLAIN, &[&e.uid, &start])
                    } else {
                        self.keys.opaque_id(self.provider, PLAIN, &[&e.uid, &start, target.as_str()])
                    };
                    let mut ev = RemoteEvent::new(id.clone(), s, end);
                    (ev.summary, ev.description, ev.location) =
                        (e.summary.clone(), e.description.clone(), e.location.clone());
                    (ev.all_day, ev.busy) = (e.all_day, e.transp == Transp::Busy);
                    ev.private.insert("kb".into(), PLAIN.into());
                    ev.private.insert(OWNER.into(), tag.clone());
                    desired.insert((Cal::Primary(target), id), ev);
                }
            }
        }
        Ok(desired)
    }

    /// While a change in the review holds up the sync: takes out of the calendars what the
    /// user hid, deleted or rewrote here of events shown with details, and tells the other
    /// devices, which would put it back. Nothing is taken over and nothing else is sent, not even
    /// what else changed in the same event: an occurrence moved out of a series would be gone
    /// elsewhere, as the event it became waits.
    ///
    /// The copies go first, "Blocked" takes their place, also where the text only changed:
    /// the new text is shown by the next whole sync. If another device changed the record
    /// meanwhile, it goes from that version (see `withdraw`); a deletion waits then.
    pub fn push_taken_back(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        let Some(local) = self.settled(now, report)? else { return Ok(()) };
        let mut stmt = self.vault.db().prepare("SELECT uid FROM remote")?;
        let uids = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        // As this device last knew it at the provider, which its entries there follow, and
        // the same without the details.
        let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
        // Versions of other devices this one has not taken over.
        let (mut newer, mut copies_of) = (BTreeMap::new(), BTreeMap::new());
        let mut taken_back = Vec::new();
        for uid in uids {
            let Some(row) = self.row(&uid)? else { continue };
            let mine = local.get(&uid).map(|(i, _)| i);
            let Some(there) = row.base.as_ref().or(mine).cloned() else { continue };
            let mut then = Some(there.clone());
            if row.base.is_some()
                && let Some(mut sent) = self.taken_back(&there, mine)?
            {
                if sent.is_some()
                    && self.reaches(row.cal.account(), report)
                    // If it cannot be read, only this one waits: the copies go first, of all.
                    && let Ok(Some(theirs)) = self.current(row.cal, &row.event_id)
                    && theirs.ev.etag != row.etag
                    && let Some(left) = self.left_to_withdraw(&uid, &theirs)?
                {
                    sent = Some(match left {
                        Withdrawn::Without(item) => {
                            copies_of.insert(uid.clone(), theirs.item.clone());
                            *item
                        }
                        // Its copies are fine. Those this device knows may still be there: the
                        // other one need not reach that calendar.
                        Withdrawn::Already => theirs.item.clone(),
                    });
                    newer.insert(uid.clone(), theirs);
                }
                then = sent;
                if let Some(item) = &mut then {
                    let group = self.group_of(item)?.is_some();
                    hide(item, group);
                }
                taken_back.push(uid.clone());
            }
            if let Some(item) = then {
                after.insert(uid.clone(), item);
            }
            before.insert(uid, there);
        }
        if taken_back.is_empty() {
            return Ok(());
        }

        let wanted = self.derived(&after, now, now, report)?;
        let mut gone = self.derived(&before, now, now, report)?;
        // Copies of what is over go with the whole sync, which does not come now.
        let past = self.derived(&before, now - SignedDuration::from_hours(24 * 60), now, report)?;
        gone.extend(past.into_iter().filter(|(_, ev)| ev.marker() == Some(PLAIN)));
        // Copies another device wrote of its version, which this one has not heard of.
        let copies = self.derived(&copies_of, now, now, report)?;
        let copies: Vec<_> = copies.into_iter().filter(|(_, ev)| ev.marker() == Some(PLAIN)).map(|(k, _)| k).collect();
        let owned = self.owned()?;
        for ((cal, id), ev) in wanted.iter().filter(|(k, _)| !gone.contains_key(k)) {
            if self.reaches(cal.account(), report) {
                let done = self.write_owned(*cal, ev, owned.get(&(*cal, id.clone())), report);
                self.unless_refused(cal.account(), done, report)?;
            }
        }
        for (cal, id) in gone.into_keys().filter(|k| !wanted.contains_key(k)) {
            if let Some((etag, _)) = owned.get(&(cal, id.clone()))
                && self.reaches(cal.account(), report)
            {
                let done = self.delete_owned(cal, &id, etag, report);
                self.unless_refused(cal.account(), done, report)?;
            }
        }
        for (cal, id) in copies.into_iter().filter(|k| !owned.contains_key(k)) {
            if self.reaches(cal.account(), report) {
                let done = match self.api.get(cal, &id) {
                    Ok(ev) if !ev.cancelled => self.delete_remote(cal, &id, &ev.etag),
                    Ok(_) | Err(ApiError::NotFound) => Ok(()),
                    Err(e) => Err(e.into()),
                };
                self.unless_refused(cal.account(), done, report)?;
            }
        }

        for uid in taken_back {
            let calendars = self.calendars_of(&uid)?;
            if calendars.iter().any(|a| report.refused.contains(a)) {
                continue;
            }
            let done = match newer.get(&uid) {
                Some(theirs) => self.withdraw(&uid, theirs, now).map(drop),
                None => self.push_over_known(&uid, now),
            };
            match done {
                Err(e) if e.refused && !calendars.is_empty() => report.skipped.push(format!("{uid}: {e}")),
                done => done?,
            }
        }
        Ok(())
    }

    /// What the user took back also goes from the newer versions that are put off until the
    /// review. Else the devices that wrote them would show it until then.
    fn withdraw_put_off(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        let waiting: Vec<_> = report
            .put_off
            .iter()
            .filter(|(uid, _)| report.protected.contains(*uid))
            .filter_map(|(uid, (cal, theirs))| Some((uid.clone(), *cal, theirs.clone()?)))
            .collect();
        for (uid, cal, theirs) in waiting {
            if !matches!(&theirs, Item::Event(e) if e.origin == Origin::Local) || !self.reaches(cal.account(), report) {
                continue;
            }
            let id = self.record_id(&theirs)?;
            let done = match self.current(cal, &id) {
                Ok(Some(theirs)) => self.withdraw(&uid, &theirs, now),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            match done {
                Ok(Some(item)) => {
                    report.put_off.insert(uid.clone(), (cal, Some(item)));
                    report.agreed.insert(uid);
                }
                Ok(None) => {}
                Err(e) if e.refused && cal != Cal::Data => report.skip(format!("{uid}: {e}")),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// The record `id` as it is at the provider now; `None` if it is gone or cannot be read.
    fn current(&mut self, cal: Cal, id: &str) -> Result<Option<Theirs>> {
        let ev = match self.api.get(cal, id) {
            Ok(ev) if !ev.cancelled && ev.marker() == Some(RECORD) => ev,
            Ok(_) | Err(ApiError::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let opened = match cal {
            Cal::Data => self.try_open_with(self.keys, RECORD, &ev)?,
            Cal::Primary(g) if self.is_group(g)? => self.open_group_record(g, &ev)?,
            Cal::Primary(_) => return Ok(None),
        };
        Ok(opened.ok().map(|r| Theirs { cal, ev, item: r.item, hlc: r.hlc }))
    }

    /// Whether `theirs`, which another device wrote without having heard of the edits made
    /// here, still holds something these took back. `None`: this cannot be told.
    fn left_to_withdraw(&self, uid: &str, theirs: &Theirs) -> Result<Option<Withdrawn>> {
        let (Some((mine, hlc)), Some(row)) = (self.vault.item_with_clock(uid)?, self.row(uid)?) else {
            return Ok(None);
        };
        let Some(base) = &row.base else { return Ok(None) };
        let (mine, there) = (without_acks(theirs.cal, mine), without_acks(theirs.cal, theirs.item.clone()));
        // As the next whole sync will decide it.
        let merged = merge(Some(base), (&mine, &hlc), (&there, &theirs.hlc), self.vault.tz());
        if let Some(Some(item)) = self.taken_back(&theirs.item, Some(&merged))? {
            return Ok(Some(Withdrawn::Without(Box::new(item))));
        }
        let (Item::Event(there), Item::Event(merged)) = (&there, &merged) else { return Ok(None) };
        let same_text = (&there.summary, &there.location, &there.description)
            == (&merged.summary, &merged.location, &merged.description);
        let agreed = same_text
            && there.account == merged.account
            && !there.invite.is_native()
            && !merged.invite.is_native()
            && (there.encrypt || !merged.encrypt)
            && there.released.iter().all(|r| merged.released.contains(r));
        Ok(agreed.then_some(Withdrawn::Already))
    }

    /// Takes out of `theirs` what the edits made here took back, and changes nothing else in
    /// it: neither its clock nor what else it notes. This device does not take it over, the
    /// review comes first. Returns what is there then, `None` if it could not be done.
    fn withdraw(&mut self, uid: &str, theirs: &Theirs, now: Timestamp) -> Result<Option<Item>> {
        let gate = self.vault.exclusive();
        let held = self.vault.held(now)?.contains(uid);
        let left = self.left_to_withdraw(uid, theirs)?;
        drop(gate);
        let item = match left {
            None => return Ok(None),
            Some(_) if held => return Ok(None),
            Some(Withdrawn::Already) => return Ok(Some(theirs.item.clone())),
            Some(Withdrawn::Without(item)) => *item,
        };
        let (keys, sealed) = match theirs.cal {
            Cal::Data => (None, item.clone()),
            Cal::Primary(g) => {
                let Some(keys) = self.group_keys(g)? else { return Ok(None) };
                let placeholder = Account::new(group::PLACEHOLDER).expect("valid id");
                (Some(keys), item.clone().with_account(placeholder))
            }
        };
        let keys = keys.as_ref().unwrap_or(self.keys);
        let sealer = Sealer { provider: self.provider, keys, ivs: self.ivs };
        let bytes = sealer.open(RECORD, &theirs.ev.id, &joined_envelope(&theirs.ev))?;
        let mut payload: ciborium::Value =
            ciborium::from_reader(bytes.as_slice()).map_err(|e| SyncError::new(e.to_string()))?;
        for (key, value) in payload.as_map_mut().into_iter().flatten() {
            match key.as_text() {
                Some("path") => *value = sealed.rel_path().into(),
                Some("ics") => *value = sealed.to_ics(self.vault.tz()).into(),
                _ => {}
            }
        }
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        ciborium::into_writer(&payload, &mut *bytes).map_err(|e| SyncError::new(e.to_string()))?;
        let ev = self.seal_bytes_with(keys, RECORD, &theirs.ev.id, &bytes)?;
        match self.api.update(theirs.cal, &ev, &theirs.ev.etag) {
            Ok(_) => Ok(Some(item)),
            // Changed once more: the next sync looks again.
            Err(ApiError::PreconditionFailed | ApiError::Conflict | ApiError::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Sends a record only over the version this device knows. Unlike `push_item` it never
    /// fetches a newer one: the edit then waits for the next whole sync.
    fn push_over_known(&mut self, uid: &str, now: Timestamp) -> Result<()> {
        let gate = self.vault.exclusive();
        let held = self.vault.held(now)?.contains(uid);
        let local = self.vault.item_with_clock(uid)?;
        let Some(row) = self.row(uid)? else { return Ok(()) };
        drop(gate);
        let Some(base) = &row.base else { return Ok(()) };
        let Some(sent) = self.taken_back(base, local.as_ref().map(|(i, _)| i))? else { return Ok(()) };
        // What else changed here is sent later: it still differs from the version then known.
        let sent = sent.zip(local.map(|(_, hlc)| hlc));
        if held || row.over.is_some() || self.newer_records()?.contains(&row.event_id) {
            return Ok(());
        }
        self.push_record(uid, sent, Some(row)).map(drop)
    }

    /// What to send if `mine` (`None`: deleted) takes back something others can read in
    /// `there`, the version at the provider: that version without it (`Some(None)`: the
    /// deletion). `None` if it takes nothing back or shows the event to somebody new. Also
    /// for an invitation, which stays as it is until the review, for an event moved to
    /// another calendar, and for one somebody else hosts.
    fn taken_back(&self, there: &Item, mine: Option<&Item>) -> Result<Option<Option<Item>>> {
        let Item::Event(was) = there else { return Ok(None) };
        let shown = hide(&mut there.clone(), self.group_of(there)?.is_some());
        if !shown || was.origin != Origin::Local || was.invite.is_native() || was.hosted_by_other(&self.member_tag()) {
            return Ok(None);
        }
        let is = match mine {
            None => return Ok(Some(None)),
            Some(Item::Event(is)) if is.account == was.account && !is.invite.is_native() => is,
            Some(_) => return Ok(None),
        };
        if (was.encrypt && !is.encrypt) || !is.released.iter().all(|r| was.released.contains(r)) {
            return Ok(None);
        }
        // What a copy shows, and where.
        let mut sent = was.clone();
        sent.summary.clone_from(&is.summary);
        sent.location.clone_from(&is.location);
        sent.description.clone_from(&is.description);
        if (is.encrypt, &is.released) != (was.encrypt, &was.released) {
            sent.encrypt = is.encrypt;
            sent.released.clone_from(&is.released);
            sent.also.clone_from(&is.also);
        }
        Ok((sent != *was).then_some(Some(Item::Event(sent))))
    }

    /// Writes a blocker or plaintext copy, unless it is there already (`known`: etag and
    /// fingerprint).
    fn write_owned(
        &mut self,
        cal: Cal,
        ev: &RemoteEvent,
        known: Option<&(String, String)>,
        report: &mut Report,
    ) -> Result<()> {
        let fp = self.fingerprint(ev);
        let saved = match known {
            Some((_, f)) if *f == fp => return Ok(()),
            Some((etag, _)) => match self.api.update(cal, ev, etag) {
                // Changed or removed there meanwhile. If the calendar itself is gone,
                // this says so again.
                Err(ApiError::PreconditionFailed | ApiError::NotFound) => self.upsert(cal, ev)?,
                other => other?,
            },
            // Exists already (another device, or a deleted one): taken over.
            None => self.upsert(cal, ev)?,
        };
        self.set_owned(cal, &ev.id, &saved.etag, &fp)?;
        report.owned_written += 1;
        Ok(())
    }

    fn delete_owned(&mut self, cal: Cal, id: &str, etag: &str, report: &mut Report) -> Result<()> {
        self.delete_remote(cal, id, etag)?;
        self.vault.db().execute("DELETE FROM owned WHERE calendar = ?1 AND event_id = ?2", params![cal.key(), id])?;
        report.owned_deleted += 1;
        Ok(())
    }

    /// An encrypted entry for the data calendar: a record or a mirror (`marker`).
    fn seal_event(&self, marker: &str, id: &str, item: &Item, hlc: &str) -> Result<RemoteEvent> {
        let (path, ics) = (item.rel_path(), item.to_ics(self.vault.tz()));
        let payload = Payload { path, ics, hlc: hlc.to_owned(), over: None, moved: None, back: false };
        self.seal_payload(self.keys, marker, id, &payload)
    }

    fn seal_record(
        &self,
        keys: &WorkingKeys,
        id: &str,
        item: &Item,
        hlc: &str,
        over: Option<Over>,
        Place { moved, back }: Place,
    ) -> Result<RemoteEvent> {
        let (path, ics) = (item.rel_path(), item.to_ics(self.vault.tz()));
        self.seal_payload(keys, RECORD, id, &Payload { path, ics, hlc: hlc.to_owned(), over, moved, back })
    }

    fn seal_payload(&self, keys: &WorkingKeys, marker: &str, id: &str, payload: &Payload) -> Result<RemoteEvent> {
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        ciborium::into_writer(payload, &mut *bytes).map_err(|e| SyncError::new(e.to_string()))?;
        self.seal_bytes_with(keys, marker, id, &bytes)
    }

    fn seal_bytes(&self, marker: &str, id: &str, bytes: &[u8]) -> Result<RemoteEvent> {
        self.seal_bytes_with(self.keys, marker, id, bytes)
    }

    fn seal_bytes_with(&self, keys: &WorkingKeys, marker: &str, id: &str, bytes: &[u8]) -> Result<RemoteEvent> {
        let sealer = Sealer { provider: self.provider, keys, ivs: self.ivs };
        let (start, end) = dummy_day();
        let mut ev = RemoteEvent::new(id.to_owned(), start, end);
        ev.summary = "Kaboome".into();
        let envelope = sealer.seal_compressed(marker, id, bytes)?;
        split_envelope(&mut ev, &envelope).ok_or_else(|| {
            SyncError::new(t!("sync.recordTooLarge", what = format!("{marker} {id}"), len = envelope.len()))
        })?;
        (ev.all_day, ev.busy) = (true, false);
        ev.private.insert("kb".into(), marker.into());
        Ok(ev)
    }

    /// Opens a sealed entry. One that is damaged at the provider (see `is_damaged`)
    /// or not understood comes back as the inner error instead of stopping the sync.
    fn try_open_with(&self, keys: &WorkingKeys, marker: &str, ev: &RemoteEvent) -> Result<Opened> {
        let sealer = Sealer { provider: self.provider, keys, ivs: self.ivs };
        let bytes = match sealer.open(marker, &ev.id, &joined_envelope(ev)) {
            Ok(b) => b,
            Err(e) if is_damaged(&e) => return Ok(Err(Unopened::Damaged(e))),
            Err(e) => return Err(e.into()),
        };
        // Authentic, so a Kaboome wrote it: if it does not parse, one that knows more than this one.
        let Ok(p) = ciborium::from_reader::<Payload, _>(bytes.as_slice()) else { return Ok(Err(Unopened::Newer)) };
        let parse = |path: &str, ics: &str| Item::from_ics(ics, path, self.vault.tz());
        let Ok(item) = parse(&p.path, &p.ics) else { return Ok(Err(Unopened::Newer)) };
        // The ID is bound to the UID; an entry moved under another ID is rejected.
        if keys.opaque_id(self.provider, marker, &[item.uid()]) != ev.id {
            return Ok(Err(Unopened::Damaged(CryptoError::Malformed("crypto.otherId"))));
        }
        self.set_newer(&ev.id, false)?;
        let version = |v: Option<(String, String, String)>| {
            v.and_then(|(path, ics, h)| Some((parse(&path, &ics).ok()?.modernize(), h)))
        };
        let over = p.over.map(|o| {
            let whole = |s: &Short| s.whole(self.provider, self.vault.tz(), &item).map(|(i, h)| (i.modernize(), h));
            let part = |stretch: String, known| {
                let short = o.short.iter().find(|s| s.from.is_none() && s.stretch == stretch);
                let newest = version(known).or_else(|| whole(short?));
                Contained { stretch, newest }
            };
            let only_last = o.earlier.is_none();
            let (stretch, earlier) = o.earlier.unwrap_or_default();
            let earlier = earlier.into_iter().map(|(stretch, known)| part(stretch, known));
            let contains = earlier.chain([part(stretch, o.known)]).collect();
            let forks = o.forks.into_iter().filter_map(|(s, from, v)| Some((s, (from, version(Some(v))?))));
            let short = o.short.iter().filter_map(|s| Some((s.stretch.clone(), (s.from.clone()?, whole(s)?))));
            let forks = forks.chain(short).collect();
            WrittenOver { damage: o.damage, contains, forks, unsent: false, only_last }
        });
        // Copies written by older versions carry German account names in native UIDs.
        Ok(Ok(Record { item: item.modernize(), hlc: p.hlc, over, place: Place { moved: p.moved, back: p.back } }))
    }

    /// Keeps the encrypted copies of every reachable calendar's events (except the
    /// one holding the data calendar: whoever reads the copies reaches that one).
    fn reconcile_mirrors(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        let horizon = self.vault.settings().horizon_days as i64;
        let (lo, hi) =
            (now - SignedDuration::from_hours(24 * MIRROR_PAST_DAYS), now + SignedDuration::from_hours(24 * horizon));
        let Some(snapshot) = self.settled(now, report)? else { return Ok(()) };
        // Another device reaches the calendar with a newer version: its copy stays.
        let newer = self.newer_records()?;
        let others = self.written_by_others()?;
        let reachable: Vec<Account> =
            self.accounts()?.into_iter().filter(|a| *a != Cal::Data.account() && self.api.connected(*a)).collect();
        for account in reachable {
            let key = mirror_key(account);
            let desired: BTreeMap<String, (&Item, &String)> = snapshot
                .iter()
                .filter(|(uid, (i, _))| {
                    !others.contains(*uid)
                        && matches!(i, Item::Event(e) if e.origin == Origin::Google && e.account == account && e.end > lo && e.start < hi)
                })
                .map(|(uid, (i, h))| (self.keys.opaque_id(self.provider, MIRROR, &[uid]), (i, h)))
                .collect();
            let owned = self.owned_by(&key)?;
            for (id, (item, hlc)) in desired.iter().filter(|(id, _)| !newer.contains(*id)) {
                let fp = self.item_fingerprint(item);
                let ev = match owned.get(id) {
                    Some((_, f)) if *f == fp => continue,
                    _ => self.seal_event(MIRROR, id, item, hlc)?,
                };
                let saved = match owned.get(id) {
                    Some((etag, _)) => match self.api.update(Cal::Data, &ev, etag) {
                        Err(ApiError::PreconditionFailed | ApiError::NotFound) => self.upsert(Cal::Data, &ev)?,
                        other => other?,
                    },
                    None => self.upsert(Cal::Data, &ev)?,
                };
                self.set_owned_key(&key, id, &saved.etag, &fp)?;
                report.owned_written += 1;
            }
            for (id, (etag, _)) in owned {
                if desired.contains_key(&id) {
                    continue;
                }
                self.delete_remote(Cal::Data, &id, &etag)?;
                self.vault.db().execute("DELETE FROM owned WHERE calendar = ?1 AND event_id = ?2", params![key, id])?;
                report.owned_deleted += 1;
            }
        }
        Ok(())
    }

    /// The native invitation of an own event, as it should be at the provider.
    fn invite_event(&self, e: &Event, id: &str) -> RemoteEvent {
        let mut ev = RemoteEvent::new(id.to_owned(), e.start, e.end);
        match e.invite {
            Invite::Neutral => {
                ev.summary = e.title_shown().into();
                ev.description = link_text(&self.vault.settings().link_base, self.keys, self.provider, &e.uid);
            }
            Invite::OpenDetails => {
                (ev.summary, ev.description, ev.location) =
                    (e.summary.clone(), e.description.clone(), e.location.clone());
            }
            Invite::Open | Invite::Private => ev.summary = e.summary.clone(),
        }
        (ev.all_day, ev.busy, ev.invite) = (e.all_day, e.transp == Transp::Busy, true);
        ev.attendees = e.attendees.clone();
        ev.private.insert("kb".into(), INVITE.into());
        ev.private.insert(OWNER.into(), self.member_tag());
        let sent = self.invite_fingerprint(&ev);
        ev.private.insert(SENT.into(), sent);
        ev
    }

    /// Fingerprint of an invitation: what Kaboome decides, not the guests' answers
    /// (an answer must not make Kaboome write, and so notify everyone, again).
    fn invite_fingerprint(&self, ev: &RemoteEvent) -> String {
        let text = format!("{}\0{}", self.fingerprint(ev), guests(ev));
        data_encoding::HEXLOWER.encode(&self.provider.sha384(text.as_bytes())[..16])
    }

    /// Own events invited openly or neutrally (see `Invite`): one native event with
    /// the guests in the home calendar, created, changed and cancelled with
    /// notifications. Unlike blockers, an invitation is left alone once the event
    /// is over (deleting it would tell the guests it was cancelled).
    fn reconcile_invites(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        self.reseal_claims(report)?;
        self.note_late_invite_edits(&report.pulled_invites)?;
        let Some(snapshot) = self.settled(now, report)? else { return Ok(()) };
        let known = self.accounts()?;
        let groups = self.groups()?;
        // id → (event, its clock, still to come)
        let mut wanted: BTreeMap<(Account, String), (&Event, &str, bool)> = BTreeMap::new();
        for (item, hlc) in snapshot.values() {
            if let Item::Event(e) = item
                && e.origin == Origin::Local
                && e.invite.is_native()
                && !e.attendees.is_empty()
                && e.rrule.is_none()
                && known.contains(&e.account)
                // Guests in a group are invited encrypted, never by the provider.
                && !groups.contains(&e.account)
            {
                let id = self.keys.opaque_id(self.provider, INVITE, &[&e.uid]);
                wanted.insert((e.account, id), (e, hlc.as_str(), e.end > now));
            }
        }
        let claims: BTreeSet<String> =
            wanted.iter().map(|((account, _), (e, ..))| self.claim_id(*account, &e.uid)).collect();
        for account in known {
            if self.reaches(account, report) {
                let done = self.reconcile_invites_of(account, &wanted, report);
                self.unless_refused(account, done, report)?;
            }
        }
        self.drop_claims(&claims, report)
    }

    /// `wanted`: see `reconcile_invites`.
    fn reconcile_invites_of(
        &mut self,
        account: Account,
        wanted: &BTreeMap<(Account, String), (&Event, &str, bool)>,
        report: &mut Report,
    ) -> Result<()> {
        let key = invite_key(account);
        let cal = Cal::Primary(account);
        let owned = self.owned_by(&key)?;
        let under_key = sent_under_key(account);
        let sent_under = self.owned_by(&under_key)?;
        let elsewhere = self.meetings_sent_elsewhere()?;
        for ((a, id), (e, hlc, ahead)) in wanted {
            // One whose newer version was put off stays as it is until the review: the
            // guests would get a mail each time two devices correct each other.
            let waits = report.put_off.contains_key(&e.uid) || report.protected.contains(&e.uid);
            if *a != account || !*ahead || waits {
                continue;
            }
            if elsewhere.contains(&e.uid) && owned.get(id).is_none_or(|(_, f)| f == ELSEWHERE) {
                continue;
            }
            let mut ev = self.invite_event(e, id);
            let mut fp = self.invite_fingerprint(&ev);
            if let Some((etag, f)) = owned.get(id)
                && f == CANCELLED
            {
                self.invite_cancelled(account, id, etag, report)?;
                continue;
            }
            let under = sent_under.get(id).map(|(_, tag)| tag);
            let tag = match self.claim(account, &e.uid, under, report).map_err(in_data_calendar)? {
                Sender::Here(tag) => tag,
                Sender::Unknown => continue,
                // The same calendar under another name (a renamed login, one shared
                // between two logins): the invitation in it is the claimed one.
                Sender::Elsewhere(tag) if under == Some(&tag) => tag,
                Sender::Elsewhere(tag) => {
                    let ours = owned.get(id).is_some_and(|(_, f)| f != ELSEWHERE);
                    if !ours || !self.is_sent_here(account, id, &tag, e, report)? {
                        continue;
                    }
                    tag
                }
            };
            if !tag.is_empty() {
                ev.private.insert(SENT_UNDER.into(), tag.clone());
            }
            self.mark_made(&mut ev, &e.uid, vec![])?;
            if let Some((etag, _)) = owned.get(id).filter(|(_, f)| *f != fp && f != ELSEWHERE) {
                match self.after_damage(cal, &e.uid, &mut ev, etag)? {
                    Differs::Send => {}
                    // The mark of its claim may be out of date all the same.
                    Differs::Leave if under.is_none_or(|u| *u == tag) => continue,
                    Differs::Leave => {}
                    Differs::Later => continue,
                }
                fp = self.invite_fingerprint(&ev);
            }
            let saved = match owned.get(id) {
                // Up to date, and not marked with a claim that is gone.
                Some((_, f)) if *f == fp && under.is_none_or(|u| *u == tag) => {
                    self.forget_invite_edits(&e.uid)?;
                    if under.is_none() && !tag.is_empty() {
                        self.set_owned_key(&under_key, id, "", &tag)?;
                    }
                    continue;
                }
                // Back at the calendar it was sent from.
                Some((_, f)) if f == ELSEWHERE => self.send_invite(cal, &ev, &e.uid, hlc)?,
                Some((etag, _)) => self.update_invite(cal, &ev, &e.uid, etag)?,
                None => self.send_invite(cal, &ev, &e.uid, hlc)?,
            };
            let saved = match saved {
                Sent::Yes(saved) => saved,
                Sent::Cancelled => {
                    self.invite_cancelled(account, id, "", report)?;
                    continue;
                }
                Sent::Later => continue,
            };
            self.set_owned_key(&key, id, &saved.etag, &fp)?;
            self.forget_invite_edits(&e.uid)?;
            if !tag.is_empty() {
                self.set_owned_key(&under_key, id, "", &tag)?;
            }
            self.hear_answers(&e.uid, &saved)?;
            report.owned_written += 1;
        }
        for (id, (etag, _)) in owned {
            match wanted.get(&(account, id.clone())) {
                Some(_) => {}
                // Gone, back to private, or moved to another calendar: cancelled.
                None => {
                    self.cancel_invite(cal, &id, &etag)?;
                    self.forget_invite(account, &id)?;
                    report.owned_deleted += 1;
                }
            }
            // Over or cancelled: no longer Kaboome's business.
            if !wanted.get(&(account, id.clone())).is_some_and(|(_, _, ahead)| *ahead) {
                self.vault.db().execute("DELETE FROM owned WHERE calendar = ?1 AND event_id = ?2", params![key, id])?;
            }
        }
        Ok(())
    }

    fn cancel_invite(&mut self, cal: Cal, id: &str, etag: &str) -> Result<()> {
        match self.api.cancel(cal, id, etag) {
            Err(ApiError::PreconditionFailed) => {
                let cur = self.api.get(cal, id)?;
                self.api.cancel(cal, id, &cur.etag)?;
            }
            Err(ApiError::NotFound) | Ok(()) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// An invitation this device knows as sent, while the claim (`tag`) names
    /// another calendar. Cancelling mails the guests, so only for a proven
    /// duplicate: one that says it was sent under another claim (set to private and
    /// open again on another device meanwhile). `true`: it is the claimed one, just
    /// the calendar has another name here. Otherwise it is left alone.
    fn is_sent_here(&mut self, account: Account, id: &str, tag: &str, e: &Event, report: &mut Report) -> Result<bool> {
        let cal = Cal::Primary(account);
        let here = match self.api.get(cal, id) {
            Ok(cur) => Some(cur).filter(|c| {
                !c.cancelled && c.marker() == Some(INVITE) && c.private.get(OWNER) == Some(&self.member_tag())
            }),
            Err(ApiError::NotFound) => None,
            Err(e) => return Err(e.into()),
        };
        match here.as_ref().and_then(|c| c.private.get(SENT_UNDER)) {
            Some(under) if under == tag => return Ok(true),
            Some(_) => {
                // As it was looked at, not what it may have become meanwhile.
                let etag = here.map(|c| c.etag).unwrap_or_default();
                match self.api.cancel(cal, id, &etag) {
                    Ok(()) | Err(ApiError::NotFound) => {}
                    Err(ApiError::PreconditionFailed) => return Ok(false),
                    Err(e) => return Err(e.into()),
                }
                self.forget_invite(account, id)?;
                report.owned_deleted += 1;
            }
            None => {
                report.skipped.push(t!("sync.inviteElsewhere", when = crate::diff::local(e.start, self.vault.tz())));
                self.set_owned_key(&invite_key(account), id, "", ELSEWHERE)?;
            }
        }
        Ok(false)
    }

    /// Forgets that invitation `id` was sent from `account`'s calendar.
    fn forget_invite(&self, account: Account, id: &str) -> Result<()> {
        self.vault.db().execute(
            "DELETE FROM owned WHERE calendar IN (?1, ?2) AND event_id = ?3",
            params![invite_key(account), sent_under_key(account), id],
        )?;
        Ok(())
    }

    fn claim_id(&self, account: Account, uid: &str) -> String {
        self.keys.opaque_id(self.provider, CLAIM, &[account.as_str(), uid])
    }

    /// `known`: clock and tag, as in the bookkeeping.
    fn seal_claim(&self, id: &str, known: &str) -> Result<RemoteEvent> {
        let (hlc, from) = known.split_once(' ').unwrap_or_default();
        let mut bytes = Vec::new();
        ciborium::into_writer(&ClaimPayload { hlc: hlc.to_owned(), from: from.to_owned() }, &mut bytes)
            .map_err(|e| SyncError::new(e.to_string()))?;
        self.seal_bytes(CLAIM, id, &bytes)
    }

    /// Who sends the invitation of event `uid`: another device may
    /// use another calendar for the same account, and the guests are invited from
    /// one only. Nobody has claimed it yet: this device does. `under`: the tag this
    /// device knows the invitation to carry. If the claim is gone, the new one takes
    /// that tag, or the invitation would look like a duplicate until it is marked anew.
    fn claim(&mut self, account: Account, uid: &str, under: Option<&String>, report: &mut Report) -> Result<Sender> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(Sender::Here(String::new()));
        }
        let Some(binding) = self.api.binding(account) else { return Ok(Sender::Here(String::new())) };
        let own = self.keys.opaque_id(self.provider, "calendar", &[&binding]);
        let id = self.claim_id(account, uid);
        if let Some((_, from)) = self.owned_by(CLAIM)?.remove(&id) {
            return Ok(Sender::of(Some(&from), &own));
        }
        let claim = format!("{} {}", self.vault.tick()?, under.unwrap_or(&own));
        let ev = self.seal_claim(&id, &claim)?;
        let saved = match self.api.insert(Cal::Data, &ev) {
            Err(ApiError::Conflict) => {
                let cur = self.api.get(Cal::Data, &id)?;
                if !cur.cancelled {
                    self.receive_claim(&cur, report)?;
                    let from = self.owned_by(CLAIM)?.remove(&id).map(|(_, from)| from);
                    return Ok(Sender::of(from.as_deref(), &own));
                }
                match self.api.update(Cal::Data, &ev, &cur.etag) {
                    // Another device was faster: known with the next sync.
                    Err(ApiError::PreconditionFailed) => return Ok(Sender::Unknown),
                    other => other?,
                }
            }
            other => other?,
        };
        self.set_owned_key(CLAIM, &id, &saved.etag, &claim)?;
        report.owned_written += 1;
        Ok(Sender::of(Some(&claim), &own))
    }

    /// Makes this device's calendar the one that sends, over a claim that names another. Only
    /// if nobody has been invited.
    fn take_claim(&mut self, account: Account, uid: &str, report: &mut Report) -> Result<bool> {
        let Some(binding) = self.api.binding(account) else { return Ok(false) };
        let own = self.keys.opaque_id(self.provider, "calendar", &[&binding]);
        let id = self.claim_id(account, uid);
        let Some((etag, _)) = self.owned_by(CLAIM)?.remove(&id) else { return Ok(false) };
        let claim = format!("{} {own}", self.vault.tick()?);
        let ev = self.seal_claim(&id, &claim)?;
        match self.api.update(Cal::Data, &ev, &etag) {
            Ok(saved) => self.set_owned_key(CLAIM, &id, &saved.etag, &claim)?,
            // Changed meanwhile: known with the next sync.
            Err(ApiError::PreconditionFailed) => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        report.owned_written += 1;
        Ok(true)
    }

    /// Removes one claim, if this device knows and can read it.
    fn drop_claim(&mut self, account: Account, uid: &str, report: &mut Report) -> Result<()> {
        let id = self.claim_id(account, uid);
        if let Some((etag, claim)) = self.owned_by(CLAIM)?.remove(&id)
            && claim != LOCKED
        {
            self.delete_remote(Cal::Data, &id, &etag)?;
            self.forget_claim(&id)?;
            report.owned_deleted += 1;
        }
        Ok(())
    }

    fn receive_claim(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        if ev.cancelled {
            return self.forget_claim(&ev.id);
        }
        if !self.retired_key(ev)? && self.unknown_key(ev, None, report)? {
            return self.set_owned_key(CLAIM, &ev.id, &ev.etag, LOCKED);
        }
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        let from = sealer
            .open(CLAIM, &ev.id, &joined_envelope(ev))
            .ok()
            .and_then(|b| ciborium::from_reader::<ClaimPayload, _>(b.as_slice()).ok())
            .filter(|p| !p.hlc.is_empty() && !p.hlc.contains(' '));
        let from = match (from, self.owned_by(CLAIM)?.remove(&ev.id)) {
            (Some(p), known) => {
                self.vault.observe(&p.hlc)?;
                // An earlier one than this device knows: see `ClaimPayload::hlc`.
                let known = known.map(|(_, k)| k).unwrap_or_default();
                let known = known.strip_prefix(RESEAL_TAG).unwrap_or(&known);
                if known.split_once(' ').is_some_and(|(hlc, _)| hlc > p.hlc.as_str()) {
                    return Ok(());
                }
                format!("{} {}", p.hlc, p.from)
            }
            // Not readable any more, but known here: written again.
            (None, Some((_, known))) if known != LOCKED && known != UNREADABLE_TAG => {
                format!("{RESEAL_TAG}{}", known.trim_start_matches(RESEAL_TAG))
            }
            (None, _) => UNREADABLE_TAG.to_owned(),
        };
        self.set_owned_key(CLAIM, &ev.id, &ev.etag, &from)
    }

    fn forget_claim(&self, id: &str) -> Result<()> {
        self.vault.db().execute(
            "DELETE FROM owned WHERE calendar IN (?1, ?2) AND event_id = ?3",
            params![CLAIM, CLAIM_SEEN, id],
        )?;
        Ok(())
    }

    /// Claims sealed with a key given up, or damaged, are written again as they were.
    fn reseal_claims(&mut self, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        for (id, (etag, tag)) in self.owned_by(CLAIM)? {
            let Some(from) = tag.strip_prefix(RESEAL_TAG) else { continue };
            let ev = self.seal_claim(&id, from)?;
            match self.api.update(Cal::Data, &ev, &etag) {
                Ok(saved) => {
                    self.set_owned_key(CLAIM, &id, &saved.etag, from)?;
                    report.owned_written += 1;
                }
                // Changed meanwhile: what stands there now counts.
                Err(ApiError::PreconditionFailed) => {
                    let cur = self.api.get(Cal::Data, &id)?;
                    self.receive_claim(&cur, report)?;
                }
                Err(ApiError::NotFound) => self.forget_claim(&id)?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Removes the claims of events that are gone, private or in another calendar
    /// now (not among `wanted`), if this device knew the event.
    fn drop_claims(&mut self, wanted: &BTreeSet<String>, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        let claims = self.owned_by(CLAIM)?;
        for id in claims.keys().filter(|id| wanted.contains(*id)) {
            self.set_owned_key(CLAIM_SEEN, id, "", "")?;
        }
        for id in self.owned_by(CLAIM_SEEN)?.into_keys().filter(|id| !wanted.contains(id)) {
            match claims.get(&id) {
                // A device that has the key does it.
                Some((_, tag)) if tag == LOCKED => continue,
                Some((etag, _)) => {
                    self.delete_remote(Cal::Data, &id, etag)?;
                    report.owned_deleted += 1;
                }
                None => {}
            }
            self.forget_claim(&id)?;
        }
        Ok(())
    }

    /// Changes an invitation that was sent. No longer there: the user deleted it at the
    /// provider (which told the guests).
    fn update_invite(&mut self, cal: Cal, ev: &RemoteEvent, uid: &str, etag: &str) -> Result<Sent> {
        match self.api.update(cal, ev, etag) {
            Err(ApiError::PreconditionFailed) => match self.api.get(cal, &ev.id) {
                Ok(cur) if cur.cancelled => Ok(Sent::Cancelled),
                Ok(cur) => self.send_over(cal, ev, uid, cur),
                Err(ApiError::NotFound) => Ok(Sent::Cancelled),
                Err(e) => Err(e.into()),
            },
            Err(ApiError::NotFound) => Ok(Sent::Cancelled),
            other => Ok(Sent::Yes(other?)),
        }
    }

    /// Sends an invitation this device does not know as sent. If it was sent before and
    /// cancelled at the provider after the event's last change (`hlc`), it stays cancelled.
    /// A later change (set to private and open again) invites the guests anew.
    fn send_invite(&mut self, cal: Cal, ev: &RemoteEvent, uid: &str, hlc: &str) -> Result<Sent> {
        match self.api.insert(cal, ev) {
            Err(ApiError::Conflict) => {}
            other => return Ok(Sent::Yes(other?)),
        }
        let cur = self.api.get(cal, &ev.id)?;
        if !cur.cancelled {
            return self.send_over(cal, ev, uid, cur);
        }
        if parse_hlc(&google_clock(&cur)).0 > parse_hlc(hlc).0 {
            return Ok(Sent::Cancelled);
        }
        Ok(Sent::Yes(self.api.update(cal, ev, &cur.etag)?))
    }

    /// Sends `ev` over `cur`, which another device of the user has sent meanwhile.
    fn send_over(&mut self, cal: Cal, ev: &RemoteEvent, uid: &str, cur: RemoteEvent) -> Result<Sent> {
        // Exactly this: no second mail. (Under a claim that is gone: marked anew, or a
        // device that sent it would take it for a duplicate.)
        let under = cur.private.get(SENT_UNDER);
        if cur.private.get(SENT) == ev.private.get(SENT) && under.is_none_or(|u| Some(u) == ev.private.get(SENT_UNDER))
        {
            return Ok(Sent::Yes(cur));
        }
        // The event changed as well since the pull: the guests would hear of an old version.
        if let Some(row) = self.row(uid)? {
            match self.api.get(row.cal, &row.event_id) {
                Ok(now) if now.etag == row.etag => {}
                Ok(_) | Err(ApiError::NotFound) => return Ok(Sent::Later),
                Err(e) => return Err(e.into()),
            }
        }
        let mut ev = ev.clone();
        // Answers to the same time are not overwritten with what was known.
        if (cur.start, cur.end) == (ev.start, ev.end) {
            for a in &mut ev.attendees {
                if let Some(now) = cur.attendees.iter().find(|c| c.address.eq_ignore_ascii_case(&a.address)) {
                    a.status.clone_from(&now.status);
                }
            }
        }
        Ok(Sent::Yes(self.api.update(cal, &ev, &cur.etag)?))
    }

    /// An invitation was cancelled at the provider: the user's decision. Its event
    /// goes back to `Private`, so nobody is invited again, and the report says so.
    fn invite_cancelled(&mut self, account: Account, id: &str, etag: &str, report: &mut Report) -> Result<()> {
        let key = invite_key(account);
        let _gate = self.vault.exclusive();
        let found = self.invited_event(account, id)?.filter(|e| e.invite.is_native());
        if let Some(mut e) = found {
            // Edits wait for review: not over them, but remembered for the next sync.
            if self.vault.is_pending(&e.uid)? {
                return self.set_owned_key(&key, id, etag, CANCELLED);
            }
            e.invite = Invite::Private;
            report.skipped.push(self.invite_gone(&e));
            let hlc = self.vault.tick()?;
            self.vault.put_synced(&Item::Event(e), &hlc)?;
        }
        self.forget_invite(account, id)
    }

    /// The own event behind invitation `id` in `account`'s calendar.
    fn invited_event(&self, account: Account, id: &str) -> Result<Option<Event>> {
        Ok(self.vault.snapshot_shared()?.values().find_map(|i| match i {
            Item::Event(e)
                if e.origin == Origin::Local
                    && e.account == account
                    && self.keys.opaque_id(self.provider, INVITE, &[&e.uid]) == id =>
            {
                Some(e.clone())
            }
            _ => None,
        }))
    }

    /// An invitation Kaboome sent, as the provider has it now: the guests'
    /// answers go into the event (the only thing taken over from there).
    fn receive_invite(&mut self, account: Account, ev: &RemoteEvent) -> Result<()> {
        // Known invitations that are gone went to `invite_cancelled` already.
        if ev.cancelled {
            return Ok(());
        }
        let key = invite_key(account);
        let _gate = self.vault.exclusive();
        let Some(mut e) = self.invited_event(account, &ev.id)? else { return Ok(()) };
        // Known as sent, also on the user's other devices: none of them sends it again.
        // What counts is what was sent, not how the provider stored it. Invitations of
        // older versions do not say; there, what this device knows comes first.
        let fp = match ev.private.get(SENT) {
            Some(sent) => sent.clone(),
            None => match self.owned_by(&key)?.remove(&ev.id) {
                Some((_, known)) if known != CANCELLED && known != ELSEWHERE => known,
                _ => self.invite_fingerprint(ev),
            },
        };
        self.set_owned_key(&key, &ev.id, &ev.etag, &fp)?;
        if let Some(tag) = ev.private.get(SENT_UNDER) {
            self.set_owned_key(&sent_under_key(account), &ev.id, "", tag)?;
        }
        self.hear_answers(&e.uid, ev)?;
        let answer = |address: &str| {
            let address = address.trim_start_matches("mailto:").to_lowercase();
            ev.attendees
                .iter()
                .find(|a| a.address.trim_start_matches("mailto:").to_lowercase() == address)
                .map(|a| a.status.clone())
        };
        let mut changed = false;
        for a in e.attendees.iter_mut() {
            if let Some(status) = answer(&a.address)
                && !status.is_empty()
                && status != a.status
            {
                a.status = status;
                changed = true;
            }
        }
        // Not over edits waiting for review: the answers come again with the next change.
        if changed && !self.vault.is_pending(&e.uid)? {
            let hlc = self.vault.tick()?;
            self.vault.put_synced(&Item::Event(e), &hlc)?;
        }
        Ok(())
    }

    /// The marks another device of this person wrote: remembered here and merged
    /// by `reconcile_marks`, as the event itself may only arrive later. `false`:
    /// nobody can read them any more, so this device's marks may go over them.
    fn receive_marks(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<bool> {
        if ev.cancelled {
            self.forget_marks(&ev.id)?;
            return Ok(false);
        }
        // Sealed with a newer key: a device that has it takes care of this entry.
        // With one given up: written by a device that did not know yet.
        if !self.retired_key(ev)? && self.unknown_key(ev, None, report)? {
            self.set_owned_key(MARKS, &ev.id, &ev.etag, LOCKED)?;
            return Ok(true);
        }
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        let payload = sealer.open(MARKS, &ev.id, &joined_envelope(ev)).ok().and_then(|bytes| {
            let p: MarksPayload = ciborium::from_reader(bytes.as_slice()).ok()?;
            (self.keys.opaque_id(self.provider, MARKS, &[&p.uid]) == ev.id).then_some(p)
        });
        let Some(p) = payload else {
            self.set_owned_key(MARKS, &ev.id, &ev.etag, RESEAL)?;
            // Without a base nothing counts as removed there.
            self.vault.db().execute(
                "UPDATE owned SET fingerprint = '' WHERE calendar = ?1 AND event_id = ?2",
                params![MARKS_BASE, ev.id],
            )?;
            return Ok(false);
        };
        self.set_owned_key(MARKS, &ev.id, &ev.etag, &join_marks(&p.marks))?;
        Ok(true)
    }

    fn forget_marks(&self, id: &str) -> Result<()> {
        self.vault.db().execute(
            "DELETE FROM owned WHERE calendar IN (?1, ?2) AND event_id = ?3",
            params![MARKS, MARKS_BASE, id],
        )?;
        Ok(())
    }

    /// What this person acknowledged in a group's items, and checked off in group
    /// events someone else hosts, merged between their own devices. Neither the
    /// others nor the group's calendar learn of it.
    fn reconcile_marks(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        let Some(snapshot) = self.settled(now, report)? else { return Ok(()) };
        let me = self.member_tag();
        // Only in events of another host: everywhere else check marks are shared.
        let acks_only = |i: &Item| !matches!(i, Item::Event(e) if e.hosted_by_other(&me));
        let (mut known, mut bases) = (self.owned_by(MARKS)?, self.owned_by(MARKS_BASE)?);
        let mut ids = BTreeSet::new();
        let mut uids = Vec::new();
        for (i, _) in snapshot.values() {
            if matches!(i, Item::Task(_) | Item::Event(_)) && self.group_of(i)?.is_some() {
                let id = self.keys.opaque_id(self.provider, MARKS, &[i.uid()]);
                if known.contains_key(&id) || bases.contains_key(&id) || !marks_of(i, acks_only(i)).is_empty() {
                    uids.push((i.uid().to_owned(), id.clone()));
                }
                ids.insert(id);
            }
        }
        for (uid, id) in uids {
            let theirs = known.remove(&id);
            let stands = theirs.as_ref().map_or("", |(_, m)| m.as_str());
            if stands == LOCKED {
                continue;
            }
            let reseal = stands == RESEAL;
            let last = split_marks(&bases.remove(&id).map(|(_, m)| m).unwrap_or_default());
            let mut there = if reseal { BTreeSet::new() } else { split_marks(stands) };
            // Nothing left in it that any device still exchanges.
            let over;
            let merged = {
                let _gate = self.vault.exclusive();
                let Some((mut item, _)) = self.vault.item_with_clock(&uid)? else { continue };
                // The shared version: only what differs from it is this person's.
                let Some(shared) = self.row(&uid)?.and_then(|r| r.base) else { continue };
                if self.vault.is_pending(&uid)? {
                    continue;
                }
                let acks_only = acks_only(&item);
                let (all, shared) = (marks_of(&item, acks_only), marks_of(&shared, acks_only));
                let series = match &item {
                    Item::Task(t) => t.is_recurring(),
                    Item::Event(e) => e.rrule.is_some(),
                    _ => false,
                };
                // Old marks leave the record, so that it does not grow for ever.
                let old = |m: &str| expired(m, series, now);
                over = !there.is_empty() && there.iter().all(|m| old(m));
                there.retain(|m| !old(m));
                // Here they stay as they are: no change. Only a series' log goes.
                let log = |m: &str| series && tick_mark(m).is_some_and(|t| t.at < now - KEEP_MARKS);
                let mine: BTreeSet<String> = all.difference(&shared).filter(|m| !old(m) || log(m)).cloned().collect();
                // Missing there because it got old by another device's clock.
                let aging = |m: &str| expired(m, series, now + SignedDuration::from_hours(24));
                // Three-way: added on one side stays, removed on one side goes.
                let merged: BTreeSet<String> = mine
                    .union(&there)
                    .filter(|m| !last.contains(*m) || (mine.contains(*m) && (there.contains(*m) || aging(m))))
                    .filter(|m| !shared.contains(*m) && !old(m))
                    .cloned()
                    .collect();
                if merged != mine {
                    let kept = all.difference(&mine).chain(&merged).cloned().collect();
                    set_marks(&mut item, &kept, acks_only);
                    let hlc = self.vault.tick()?;
                    self.vault.put_synced(&item, &hlc)?;
                }
                merged
            };
            if over
                && merged.is_empty()
                && let Some((etag, _)) = &theirs
            {
                self.delete_remote(Cal::Data, &id, etag)?;
                self.forget_marks(&id)?;
                report.owned_deleted += 1;
                continue;
            }
            let mut etag = theirs.map(|(etag, _)| etag);
            if reseal || merged != there {
                match self.write_marks(&uid, &id, etag.take(), &merged, report)? {
                    Some(new) => etag = Some(new),
                    None => continue,
                }
            }
            if let Some(etag) = etag {
                self.set_owned_key(MARKS, &id, &etag, &join_marks(&merged))?;
                self.set_owned_key(MARKS_BASE, &id, "", &join_marks(&merged))?;
            }
        }
        // Items gone from here (or from the group). Only those this device had
        // marks for: it may just not have got the others yet.
        for id in self.owned_by(MARKS_BASE)?.into_keys().filter(|id| !ids.contains(id)) {
            if let Some((etag, _)) = self.owned_by(MARKS)?.remove(&id).filter(|(_, m)| m != LOCKED) {
                self.delete_remote(Cal::Data, &id, &etag)?;
                report.owned_deleted += 1;
            }
            self.forget_marks(&id)?;
        }
        Ok(())
    }

    /// Writes a marks record over the one with `etag`. `None`: another device was faster;
    /// what it wrote is remembered and merged next time (or left alone, if this device
    /// lacks the key).
    fn write_marks(
        &mut self,
        uid: &str,
        id: &str,
        etag: Option<String>,
        marks: &BTreeSet<String>,
        report: &mut Report,
    ) -> Result<Option<String>> {
        let mut bytes = Vec::new();
        ciborium::into_writer(&MarksPayload { uid: uid.to_owned(), marks: marks.clone() }, &mut bytes)
            .map_err(|e| SyncError::new(e.to_string()))?;
        let ev = self.seal_bytes(MARKS, id, &bytes)?;
        let sent = match &etag {
            Some(etag) => self.api.update(Cal::Data, &ev, etag),
            None => self.api.insert(Cal::Data, &ev),
        };
        let saved = match sent {
            Err(ApiError::NotFound) => self.upsert(Cal::Data, &ev)?,
            Err(ApiError::PreconditionFailed | ApiError::Conflict) => {
                let cur = self.api.get(Cal::Data, id)?;
                if self.receive_marks(&cur, report)? {
                    return Ok(None);
                }
                self.api.update(Cal::Data, &ev, &cur.etag)?
            }
            other => other?,
        };
        report.owned_written += 1;
        Ok(Some(saved.etag))
    }

    /// The last time a free window was dismissed, between the person's own devices:
    /// the latest counts. A time still to come (a clock that is ahead) is not taken, and a
    /// real answer replaces it. The device with that clock takes its own for the later one:
    /// so that this ends, no device sends the same answer twice (`DISMISSED_SENT`).
    fn reconcile_dismissed(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        let id = self.keys.opaque_id(self.provider, MARKS, &[FREE_WINDOW]);
        let known = self.owned_by(MARKS)?.remove(&id);
        let stands = known.as_ref().map_or("", |(_, m)| m.as_str());
        if stands == LOCKED {
            return Ok(());
        }
        let theirs = split_marks(stands).iter().filter_map(|m| tick_mark(m)).map(|t| t.at).max();
        let mine = {
            let _gate = self.vault.exclusive();
            let mine = self.vault.free_window_dismissed(now)?;
            if let Some(t) = theirs.filter(|t| has_happened(*t, now) && mine.is_none_or(|m| m < *t)) {
                self.vault.dismiss_free_window(t, now)?;
            }
            mine
        };
        let Some(at) = mine else { return Ok(()) };
        let sent = self.vault.meta(DISMISSED_SENT)?.is_some_and(|s| s == at.to_string().as_bytes());
        if theirs.is_some_and(|t| sent || (at <= t && has_happened(t, now))) {
            return Ok(());
        }
        let tick = Tick { at, occurrence: None, key: FREE_WINDOW.into(), op: Op::Ack };
        let marks = BTreeSet::from([format!("t{}", tick.encode())]);
        if let Some(etag) = self.write_marks(FREE_WINDOW, &id, known.map(|(etag, _)| etag), &marks, report)? {
            self.set_owned_key(MARKS, &id, &etag, &join_marks(&marks))?;
            self.vault.set_meta(DISMISSED_SENT, at.to_string().as_bytes())?;
        }
        Ok(())
    }

    /// Per group: this person's member record (address and name, so others can
    /// invite them) and their answers to events others host (RSVP records).
    fn reconcile_group_records(&mut self, now: Timestamp, report: &mut Report) -> Result<()> {
        let me = self.member_tag();
        let Some(snapshot) = self.settled(now, report)? else { return Ok(()) };
        let snapshot: BTreeMap<String, Item> = snapshot.into_iter().map(|(uid, (i, _))| (uid, i)).collect();
        for g in self.accounts()? {
            if self.is_group(g)? && self.reaches(g, report) {
                let done = self.reconcile_records_of(g, &me, &snapshot, report);
                self.unless_refused(g, done, report)?;
            }
        }
        Ok(())
    }

    fn reconcile_records_of(
        &mut self,
        g: Account,
        me: &str,
        snapshot: &BTreeMap<String, Item>,
        report: &mut Report,
    ) -> Result<()> {
        let Some(keys) = self.group_keys(g)? else { return Ok(()) };
        let cal = Cal::Primary(g);
        // (key, id) → (fingerprint, payload)
        let mut desired: Vec<(String, String, String, Vec<u8>)> = Vec::new();
        let email = self.vault.meta(&format!("login.email.{g}"))?.map(|v| String::from_utf8_lossy(&v).into_owned());
        if let Some(email) = email.filter(|e| !e.is_empty()) {
            let name = self.vault.account_list()?.get(g).map(|i| i.member_name.clone()).unwrap_or_default();
            let m = MemberPayload { tag: me.to_owned(), email, name };
            let mut bytes = Vec::new();
            ciborium::into_writer(&m, &mut bytes).map_err(|e| SyncError::new(e.to_string()))?;
            let id = keys.opaque_id(self.provider, MEMBER, &[me]);
            desired.push((format!("{MEMBER}/{g}"), id, format!("{}\0{}", m.email, m.name), bytes));
        }
        for item in snapshot.values() {
            let Item::Event(e) = item else { continue };
            if e.account != g || !e.hosted_by_other(me) || !e.attendees.iter().any(|a| a.tag == me) {
                continue;
            }
            let Some(status) = self.vault.rsvp(&e.uid)? else { continue };
            let r = RsvpPayload { uid: e.uid.clone(), tag: me.to_owned(), status: status.clone() };
            let mut bytes = Vec::new();
            ciborium::into_writer(&r, &mut bytes).map_err(|e| SyncError::new(e.to_string()))?;
            let id = keys.opaque_id(self.provider, RSVP, &[&e.uid, me]);
            desired.push((format!("{RSVP}/{g}"), id, status, bytes));
        }
        for (key, id, fp, bytes) in desired {
            let owned = self.owned_by(&key)?;
            let saved = match owned.get(&id) {
                Some((_, f)) if *f == fp => continue,
                Some((etag, _)) => {
                    let ev = self.seal_bytes_with(&keys, key.split('/').next().unwrap_or(RSVP), &id, &bytes)?;
                    match self.api.update(cal, &ev, etag) {
                        Err(ApiError::PreconditionFailed | ApiError::NotFound) => self.upsert(cal, &ev)?,
                        other => other?,
                    }
                }
                None => {
                    let ev = self.seal_bytes_with(&keys, key.split('/').next().unwrap_or(RSVP), &id, &bytes)?;
                    self.upsert(cal, &ev)?
                }
            };
            self.set_owned_key(&key, &id, &saved.etag, &fp)?;
            report.owned_written += 1;
        }
        Ok(())
    }

    /// Opens a member or RSVP record of group `g`; `None` (counted) if this
    /// device lacks the key or the entry is damaged.
    fn open_group_bytes(
        &self,
        g: Account,
        marker: &str,
        ev: &RemoteEvent,
        report: &mut Report,
    ) -> Result<Option<Vec<u8>>> {
        if self.unknown_key(ev, Some(g), report)? {
            return Ok(None);
        }
        let Some(keys) = self.group_keys(g)? else { return Ok(None) };
        let sealer = Sealer { provider: self.provider, keys: &keys, ivs: self.ivs };
        match sealer.open(marker, &ev.id, &joined_envelope(ev)) {
            Ok(b) => Ok(Some(b.to_vec())),
            Err(e) if is_damaged(&e) => {
                report.skipped.push(t!("sync.damagedUnknown", entry = entry_context(Cal::Primary(g), ev), error = e));
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A member record: who is in the group, with which address.
    fn receive_member(&mut self, g: Account, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        let key = format!("{MEMBER}/{g}");
        if ev.cancelled {
            self.vault.remove_member(g, &ev.id)?;
            self.vault.db().execute("DELETE FROM owned WHERE calendar = ?1 AND event_id = ?2", params![key, ev.id])?;
            return Ok(());
        }
        let Some(bytes) = self.open_group_bytes(g, MEMBER, ev, report)? else { return Ok(()) };
        let Ok(m) = ciborium::from_reader::<MemberPayload, _>(bytes.as_slice()) else {
            return self.leave_newer(Cal::Primary(g), ev, report);
        };
        let keys = self.group_keys(g)?.expect("opened with it");
        // The ID is bound to the tag: nobody files a record under someone else's.
        if keys.opaque_id(self.provider, MEMBER, &[&m.tag]) != ev.id {
            report.skip(t!("sync.recordId", id = ev.id));
            return Ok(());
        }
        if m.tag == self.member_tag() {
            return self.set_owned_key(&key, &ev.id, &ev.etag, &format!("{}\0{}", m.email, m.name));
        }
        let email = crate::people::normalize_email(&m.email).unwrap_or_default();
        // Members choose their names themselves: one short line.
        let name: String = m.name.chars().filter(|c| !c.is_control()).take(80).collect();
        self.vault.set_member(g, &ev.id, &crate::vault::Member { tag: m.tag, email, name })?;
        Ok(())
    }

    /// A guest's answer. On the host's devices it goes into the event, which is
    /// then sent to everyone with the next push.
    fn receive_rsvp(&mut self, g: Account, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        if ev.cancelled {
            return Ok(());
        }
        let Some(bytes) = self.open_group_bytes(g, RSVP, ev, report)? else { return Ok(()) };
        let Ok(r) = ciborium::from_reader::<RsvpPayload, _>(bytes.as_slice()) else {
            return self.leave_newer(Cal::Primary(g), ev, report);
        };
        let keys = self.group_keys(g)?.expect("opened with it");
        if keys.opaque_id(self.provider, RSVP, &[&r.uid, &r.tag]) != ev.id {
            report.skip(t!("sync.recordId", id = ev.id));
            return Ok(());
        }
        let me = self.member_tag();
        if r.tag == me {
            return self.set_owned_key(&format!("{RSVP}/{g}"), &ev.id, &ev.etag, &r.status);
        }
        let status = match r.status.as_str() {
            "ACCEPTED" | "DECLINED" | "TENTATIVE" | "NEEDS-ACTION" => r.status.clone(),
            _ => return Ok(()),
        };
        let _gate = self.vault.exclusive();
        let Some((Item::Event(mut e), _)) = self.vault.item_with_clock(&r.uid)? else { return Ok(()) };
        if e.account != g || e.host.as_deref() != Some(me.as_str()) {
            return Ok(());
        }
        let mut changed = false;
        for a in e.attendees.iter_mut().filter(|a| a.tag == r.tag && a.status != status) {
            a.status.clone_from(&status);
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        if self.vault.is_pending(&e.uid)? {
            // A change of the event waits for review: the answer is read again after it.
            report.deferred += 1;
            return Ok(());
        }
        let hlc = self.vault.tick()?;
        Ok(self.vault.put_synced(&Item::Event(e), &hlc)?)
    }

    /// A guest's edit of an event someone else hosts (`wanted`; `base`: as the host
    /// has it) goes to the host as a suggestion. Here the event is again what the
    /// host says, until they take the suggestion over.
    fn send_suggestion(&mut self, wanted: &Event, base: &Event, edit: Edit) -> Result<Outcome> {
        let g = base.account;
        let keys = self.group_keys(g)?.ok_or_else(|| SyncError::new(t!("sync.noGroupKey", account = g.as_str())))?;
        if !self.api.connected(g) {
            return Ok(Outcome::Skipped(t!("sync.groupOffline", account = g.as_str())));
        }
        let (cal, me) = (Cal::Primary(g), self.member_tag());
        let id = keys.opaque_id(self.provider, SUGGEST, &[&base.uid, &me]);
        // An earlier suggestion the host has not decided on yet stays part of it.
        let earlier = match self.api.get(cal, &id) {
            Ok(cur) => Some(cur),
            Err(ApiError::NotFound) => None,
            Err(e) => return Err(e.into()),
        };
        let edit = match earlier.as_ref().filter(|e| !e.cancelled) {
            Some(ev) => match self.open_suggestion(&keys, ev)? {
                Ok(Some(p)) => edit.over(p.edit),
                Ok(None) => edit,
                // Another device of this person is newer: not over it, the edit waits here.
                Err(_) => return Ok(Outcome::Skipped(t!("sync.newer", entry = entry_context(cal, ev)))),
            },
            None => edit,
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(
            &SuggestPayload { uid: base.uid.clone(), tag: me, host: base.host.clone().unwrap_or_default(), edit },
            &mut bytes,
        )
        .map_err(|e| SyncError::new(e.to_string()))?;
        let ev = self.seal_bytes_with(&keys, SUGGEST, &id, &bytes)?;
        let sent = match &earlier {
            Some(cur) => self.api.update(cal, &ev, &cur.etag),
            None => self.api.insert(cal, &ev),
        };
        match sent {
            Ok(_) => {}
            // Another device of this person, or the host, was faster: the next sync.
            Err(ApiError::PreconditionFailed | ApiError::Conflict | ApiError::NotFound) => {
                return Ok(Outcome::Unchanged);
            }
            Err(e) => return Err(e.into()),
        }
        let _gate = self.vault.exclusive();
        // Edited again meanwhile: that is suggested with the next sync.
        let now = self.vault.item_with_clock(&base.uid)?.map(|(i, _)| i);
        if now.as_ref() == Some(&Item::Event(wanted.clone())) {
            // This person's own marks move back along with the event.
            let mut mine = wanted.clone();
            mine.shift(base.start.duration_since(wanted.start));
            let mut e = base.clone();
            (e.ticks, e.done) = (mine.ticks, mine.done);
            let hlc = self.vault.tick()?;
            self.vault.put_synced(&Item::Event(e), &hlc)?;
        }
        Ok(Outcome::Pushed)
    }

    /// `None`: it cannot be read (another key, damaged) or is filed under an ID
    /// that is not its own.
    fn open_suggestion(&self, keys: &WorkingKeys, ev: &RemoteEvent) -> Result<OpenedSuggestion> {
        let sealer = Sealer { provider: self.provider, keys, ivs: self.ivs };
        let Ok(bytes) = sealer.open(SUGGEST, &ev.id, &joined_envelope(ev)) else { return Ok(Ok(None)) };
        let Ok(p) = ciborium::from_reader::<SuggestPayload, _>(bytes.as_slice()) else {
            return Ok(Err(Unopened::Newer));
        };
        Ok(Ok((keys.opaque_id(self.provider, SUGGEST, &[&p.uid, &p.tag]) == ev.id).then_some(p)))
    }

    /// A guest's suggestion: remembered here, offered once everything is pulled
    /// (the event may only come after it).
    fn receive_suggestion(&mut self, g: Account, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        let known = self.vault.suggestions()?.into_iter().find(|s| s.group == g && s.event_id == ev.id);
        if known.as_ref().is_some_and(|k| !ev.cancelled && k.etag == ev.etag) {
            return Ok(());
        }
        let payload = if ev.cancelled || self.unknown_key(ev, Some(g), report)? {
            None
        } else {
            match self.group_keys(g)?.map(|keys| self.open_suggestion(&keys, ev)).transpose()? {
                Some(Err(why)) => {
                    self.unopened_record(Cal::Primary(g), ev, &why, report)?;
                    None
                }
                Some(Ok(p)) => {
                    self.set_newer(&ev.id, false)?;
                    p
                }
                None => None,
            }
        };
        // Decided on another device of the host, or replaced by a newer one.
        if let Some(k) = &known {
            self.withdraw_suggestion(k)?;
        }
        if let Some(p) = payload.filter(|p| p.host == self.member_tag()) {
            let (event_id, etag) = (ev.id.clone(), ev.etag.clone());
            let s = Suggestion { group: g, event_id, etag, uid: p.uid, tag: p.tag, edit: p.edit, offered: false };
            self.vault.save_suggestion(&s)?;
        }
        Ok(())
    }

    /// Takes a suggestion out of the review again, unless the host changed it there.
    fn withdraw_suggestion(&mut self, s: &Suggestion) -> Result<()> {
        let _gate = self.vault.exclusive();
        for c in self.vault.review()?.iter().filter(|c| c.key() == s.uid) {
            if self.vault.suggestion_of(c)?.is_some_and(|x| x.event_id == s.event_id) {
                self.vault.reject(std::slice::from_ref(&s.uid))?;
            }
        }
        Ok(self.vault.forget_suggestion(s.group, &s.event_id)?)
    }

    /// Suggestions go into the host's review, one per event at a time. Those the
    /// host has decided on, or that have no event any more, are removed.
    fn offer_suggestions(&mut self, report: &Report) -> Result<()> {
        // Something could not be read or taken over: an event may only be missing here for now.
        let complete = report.unreadable == 0 && report.deferred == 0;
        let me = self.member_tag();
        for mut s in self.vault.suggestions()? {
            let done = {
                let _gate = self.vault.exclusive();
                let waiting = self.vault.review()?.into_iter().find(|c| c.is_of(&s.uid));
                match (waiting, self.vault.item_with_clock(&s.uid)?) {
                    // In the review already (also if the app stopped while putting it there).
                    (Some(c), _) => {
                        if !s.offered && self.vault.suggestion_of(&c)?.is_some_and(|x| x.event_id == s.event_id) {
                            s.offered = true;
                            self.vault.save_suggestion(&s)?;
                        }
                        false
                    }
                    (None, None) => complete,
                    (None, Some((Item::Event(e), _))) if !s.offered => {
                        // Only from someone who is a guest (still), for an event of the group this
                        // person hosts: the record merely claims it.
                        let guest = e.account == s.group
                            && e.host.as_deref() == Some(me.as_str())
                            && e.attendees.iter().any(|a| a.tag == s.tag);
                        !(guest && self.vault.offer_suggestion(&mut s, &e)?)
                    }
                    (None, Some(_)) => true,
                }
            };
            if done && self.api.connected(s.group) {
                match self.api.delete(Cal::Primary(s.group), &s.event_id, &s.etag) {
                    // Changed since it was offered: that version comes with the next listing.
                    Ok(()) | Err(ApiError::NotFound | ApiError::PreconditionFailed) => {}
                    Err(e) => return Err(e.into()),
                }
                self.vault.forget_suggestion(s.group, &s.event_id)?;
            }
        }
        Ok(())
    }

    /// Known accounts: the list (synced) plus any found in the data.
    fn accounts(&self) -> Result<Vec<Account>> {
        Ok(self.vault.accounts()?.into_iter().map(|a| a.id).collect())
    }

    fn shared_id<T: SharedRecord>(&self) -> String {
        self.keys.opaque_id(self.provider, T::MARKER, &["list"])
    }

    /// A shared record another device wrote: merged entry by entry.
    fn receive_shared<T: SharedRecord>(&mut self, ev: &RemoteEvent, report: &mut Report) -> Result<()> {
        // Another one than this key's: the wrong recovery code, not a damaged entry.
        if ev.id != self.shared_id::<T>() {
            return Err(SyncError::new(t!("sync.recordId", id = ev.id)));
        }
        // Of a device that did not know of the rotation: this one's version goes over it,
        // and that device adds its changes once it has the key.
        if self.retired_key(ev)? {
            return self.set_shared_base(&ev.etag, &T::default());
        }
        if self.unknown_key(ev, None, report)? {
            return Ok(());
        }
        let sealer = Sealer { provider: self.provider, keys: self.keys, ivs: self.ivs };
        let bytes = match sealer.open(T::MARKER, &ev.id, &joined_envelope(ev)) {
            Ok(b) => b,
            // Written again by the next push (see `push_shared`).
            Err(e) if is_damaged(&e) => {
                self.set_shared_base(&ev.etag, &T::default())?;
                report.skipped.push(t!("sync.damaged", entry = entry_context(Cal::Data, ev), error = e));
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let Ok(theirs) = ciborium::from_reader::<T, _>(bytes.as_slice()) else {
            return self.leave_newer(Cal::Data, ev, report);
        };
        self.set_newer(&ev.id, false)?;
        for hlc in theirs.clocks() {
            self.vault.observe(hlc)?;
        }
        let _gate = self.vault.exclusive();
        let mut mine = T::load(self.vault)?;
        mine.merge_with(&theirs);
        mine.save(self.vault)?;
        self.set_shared_base(&ev.etag, &theirs)
    }

    /// What is at the provider, as this device last saw it, with its etag.
    fn shared_base<T: SharedRecord>(&self) -> Result<Option<(String, T)>> {
        match self.vault.meta(T::BASE)? {
            Some(raw) => Ok(ciborium::from_reader(raw.as_slice()).ok()),
            None => Ok(None),
        }
    }

    fn set_shared_base<T: SharedRecord>(&self, etag: &str, value: &T) -> Result<()> {
        let mut buf = Vec::new();
        ciborium::into_writer(&(etag, value), &mut buf).map_err(|e| SyncError::new(e.to_string()))?;
        Ok(self.vault.set_meta(T::BASE, &buf)?)
    }

    /// Before sealing everything anew: overwrite what is there, whatever key sealed it.
    fn reseal_shared<T: SharedRecord>(&mut self) -> Result<()> {
        match self.api.get(Cal::Data, &self.shared_id::<T>()) {
            Ok(cur) => self.set_shared_base(&cur.etag, &T::default()),
            Err(ApiError::NotFound) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Sends a shared record if it changed here.
    fn push_shared<T: SharedRecord>(&mut self, report: &mut Report) -> Result<()> {
        if !self.api.connected(Cal::Data.account()) {
            return Ok(());
        }
        let id = self.shared_id::<T>();
        for _ in 0..4 {
            let local = T::load(self.vault)?;
            let base = self.shared_base::<T>()?;
            // Nothing there and nothing to say is in sync, too.
            if base.as_ref().map_or(local == T::default(), |(_, l)| *l == local) {
                return Ok(());
            }
            // Written by a newer version, or sealed with a key this device lacks: not
            // over it, sent once this device can read it.
            if self.newer_records()?.contains(&id) {
                return Ok(());
            }
            let mut bytes = zeroize::Zeroizing::new(Vec::new());
            ciborium::into_writer(&local, &mut *bytes).map_err(|e| SyncError::new(e.to_string()))?;
            let ev = self.seal_bytes(T::MARKER, &id, &bytes)?;
            let res = match &base {
                Some((etag, _)) => self.api.update(Cal::Data, &ev, etag),
                None => self.api.insert(Cal::Data, &ev),
            };
            match res {
                Ok(saved) => {
                    report.pushed += 1;
                    return self.set_shared_base(&saved.etag, &local);
                }
                Err(ApiError::PreconditionFailed | ApiError::Conflict | ApiError::NotFound) => {
                    report.retries += 1;
                    let cur = self.api.get(Cal::Data, &id)?;
                    if cur.cancelled {
                        self.set_shared_base(&cur.etag, &T::default())?;
                    } else {
                        let unreadable = report.unreadable;
                        self.receive_shared::<T>(&cur, report)?;
                        if report.unreadable > unreadable {
                            return Ok(());
                        }
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(SyncError::new(t!("sync.tooManyEdits", uid = T::MARKER)))
    }

    /// Insert, or take over an entry that exists already (another device, a deleted one).
    fn upsert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent> {
        match self.api.insert(cal, ev) {
            Err(ApiError::Conflict) => {
                let cur = self.api.get(cal, &ev.id)?;
                Ok(self.api.update(cal, ev, &cur.etag)?)
            }
            other => Ok(other?),
        }
    }

    /// Content fingerprint of an item, independent of how it was encrypted.
    fn item_fingerprint(&self, item: &Item) -> String {
        data_encoding::HEXLOWER.encode(&self.provider.sha384(item.to_ics(self.vault.tz()).as_bytes())[..16])
    }

    fn fingerprint(&self, ev: &RemoteEvent) -> String {
        let text = format!(
            "{}\0{}\0{}\0{}\0{}\0{}\0{}",
            ev.summary,
            ev.description,
            ev.location,
            ev.start.as_second(),
            ev.end.as_second(),
            ev.busy,
            ev.all_day
        );
        data_encoding::HEXLOWER.encode(&self.provider.sha384(text.as_bytes())[..16])
    }

    fn track_owned(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<()> {
        if ev.cancelled {
            self.vault
                .db()
                .execute("DELETE FROM owned WHERE calendar = ?1 AND event_id = ?2", params![cal.key(), ev.id])?;
            Ok(())
        } else {
            let fp = self.fingerprint(ev);
            self.set_owned(cal, &ev.id, &ev.etag, &fp)
        }
    }

    fn owned(&self) -> Result<BTreeMap<(Cal, String), (String, String)>> {
        let mut stmt = self.vault.db().prepare("SELECT calendar, event_id, etag, fingerprint FROM owned")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (cal, id, etag, fp) = row?;
            if let Some(cal) = Cal::from_key(&cal) {
                out.insert((cal, id), (etag, fp));
            }
        }
        Ok(out)
    }

    /// Bookkeeping rows under a key that is not a calendar (mirrors): id → (etag, fingerprint).
    fn owned_by(&self, key: &str) -> Result<BTreeMap<String, (String, String)>> {
        let mut stmt = self.vault.db().prepare("SELECT event_id, etag, fingerprint FROM owned WHERE calendar = ?1")?;
        let rows = stmt.query_map(params![key], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn set_owned(&self, cal: Cal, id: &str, etag: &str, fp: &str) -> Result<()> {
        self.set_owned_key(&cal.key(), id, etag, fp)
    }

    fn set_owned_key(&self, key: &str, id: &str, etag: &str, fp: &str) -> Result<()> {
        self.vault.db().execute(
            "INSERT INTO owned (calendar, event_id, etag, fingerprint) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(calendar, event_id) DO UPDATE SET etag = excluded.etag, fingerprint = excluded.fingerprint",
            params![key, id, etag, fp],
        )?;
        Ok(())
    }

    fn token(&self, cal: Cal) -> Result<Option<String>> {
        Ok(self
            .vault
            .db()
            .query_row("SELECT token FROM sync_tokens WHERE calendar = ?1", params![cal.key()], |r| r.get(0))
            .optional()?)
    }

    fn uid_for(&self, cal: Cal, event_id: &str) -> Result<Option<String>> {
        Ok(self
            .vault
            .db()
            .query_row(
                "SELECT uid FROM remote WHERE calendar = ?1 AND event_id = ?2",
                params![cal.key(), event_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn row(&self, uid: &str) -> Result<Option<Row>> {
        let raw: Option<RawRow> = self
            .vault
            .db()
            .query_row(
                "SELECT calendar, event_id, etag, path, ics, hlc FROM remote WHERE uid = ?1",
                params![uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?;
        let Some((cal, event_id, etag, path, ics, hlc)) = raw else { return Ok(None) };
        let cal = Cal::from_key(&cal).ok_or_else(|| SyncError::new(t!("sync.unknownCalendar", cal = cal)))?;
        let base = match (path, ics) {
            (Some(path), Some(ics)) => {
                Some(without_acks(cal, Item::from_ics(&ics, &path, self.vault.tz()).map_err(SyncError::new)?))
            }
            _ => None,
        };
        let written_over = self.written_over(uid)?;
        Ok(Some(match hlc.strip_prefix(DAMAGED_TAG) {
            Some(hlc) => Row { cal, event_id, etag, base: None, hlc: hlc.to_owned(), over: Some(base), written_over },
            None => Row { cal, event_id, etag, base, hlc, over: None, written_over },
        }))
    }

    /// In how many ways `over_to_seal` can put it, the most complete first.
    fn forms_of(over: &WrittenOver) -> usize {
        2 * over.contains.len() + 3
    }

    /// `over` as it goes into `record`. `form`: 0 = everything as it is. Then, for the length,
    /// first `forks` and then `contains` as `Short`, the oldest first, so that an older version of
    /// the app can still read the last one. At the end, in the same order, they are left out.
    fn over_to_seal(&self, over: &WrittenOver, form: usize, in_group: bool, record: &Item) -> Over {
        let tz = self.vault.tz();
        let own = |(k, h): &(Item, String)| match in_group {
            true => (k.clone().with_account(Account::new(group::PLACEHOLDER).expect("valid id")), h.clone()),
            false => (k.clone(), h.clone()),
        };
        let plain = |(k, h): &(Item, String)| (k.rel_path(), k.to_ics(tz), h.clone());
        let all = over.contains.len();
        // So many of `contains` are short, and so many left out.
        let (short, out) = (form.saturating_sub(1).min(all), form.saturating_sub(all + 2));
        let mut shorts = Vec::new();
        let mut parts: Vec<Earlier> = Vec::new();
        for (n, c) in over.contains.iter().enumerate() {
            let known = c.newest.as_ref().filter(|_| n >= out).map(own);
            let told = known.as_ref().filter(|_| n < short);
            let told = told.and_then(|v| Short::new(self.provider, tz, (&c.stretch, None), v, record));
            parts.push((c.stretch.clone(), known.filter(|_| told.is_none()).as_ref().map(plain)));
            shorts.extend(told);
        }
        let mut forks = Vec::new();
        for (stretch, (from, v)) in over.forks.iter().filter(|_| form < all + 2) {
            let told = match form {
                0 => None,
                _ => Short::new(self.provider, tz, (stretch, Some(from)), &own(v), record),
            };
            if told.is_none() {
                forks.push((stretch.clone(), from.clone(), plain(&own(v))));
            }
            shorts.extend(told);
        }
        let (stretch, known) = parts.pop().expect("never empty");
        Over { damage: over.damage.clone(), known, earlier: Some((stretch, parts)), forks, short: shorts }
    }

    /// Versions up to 0.4.0 read and write only the table `written_over`.
    fn written_over(&self, uid: &str) -> Result<Option<WrittenOver>> {
        let db = self.vault.db();
        let read = |r: &rusqlite::Row| {
            let known: [Option<String>; 3] = [r.get(1)?, r.get(2)?, r.get(3)?];
            let newest = match known {
                [Some(path), Some(ics), Some(hlc)] => {
                    Item::from_ics(&ics, &path, self.vault.tz()).ok().map(|item| (item, hlc))
                }
                _ => None,
            };
            Ok((r.get(0)?, newest, r.get(4)?))
        };
        let last: Option<(String, _, bool)> = db
            .query_row("SELECT damage, path, ics, hlc, unsent FROM written_over WHERE uid = ?1", params![uid], read)
            .optional()?;
        let Some((damage, known, unsent)) = last else { return Ok(None) };
        let mut stmt = db.prepare_cached(
            "SELECT stretch, path, ics, hlc, 0 FROM contained WHERE uid = ?1 AND damage = ?2 ORDER BY n",
        )?;
        let mut contains = Vec::new();
        for part in stmt.query_map(params![uid, damage], read)? {
            let (stretch, newest, _): (String, _, bool) = part?;
            contains.push(Contained { stretch, newest });
        }
        if contains.is_empty() {
            contains.push(Contained { stretch: String::new(), newest: known });
        }
        let mut stmt =
            db.prepare_cached("SELECT stretch, path, ics, hlc, 0, went_on_from FROM forks WHERE uid = ?1")?;
        let mut forks = BTreeMap::new();
        for fork in stmt.query_map(params![uid], |r| Ok((r.get::<_, String>(5)?, read(r)?)))? {
            let (from, (stretch, version, _)) = fork?;
            forks.extend(version.map(|v| (stretch, (from, v))));
        }
        Ok(Some(WrittenOver { damage, contains, forks, unsent, only_last: false }))
    }

    /// Notes with the row of `uid` what its record says about damages.
    fn set_written_over(&self, uid: &str, over: Option<&WrittenOver>) -> Result<()> {
        let db = self.vault.db();
        db.execute("DELETE FROM written_over WHERE uid = ?1", params![uid])?;
        db.execute("DELETE FROM contained WHERE uid = ?1", params![uid])?;
        db.execute("DELETE FROM forks WHERE uid = ?1", params![uid])?;
        let Some(o) = over else { return Ok(()) };
        for (stretch, (from, (i, hlc))) in &o.forks {
            db.execute(
                "INSERT INTO forks (uid, stretch, went_on_from, path, ics, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![uid, stretch, from, i.rel_path(), i.to_ics(self.vault.tz()), hlc],
            )?;
        }
        for (n, c) in o.contains.iter().enumerate() {
            let k = c.newest.as_ref();
            let (path, ics) = (k.map(|(i, _)| i.rel_path()), k.map(|(i, _)| i.to_ics(self.vault.tz())));
            let hlc = k.map(|(_, h)| h);
            if n + 1 == o.contains.len() {
                db.execute(
                    "INSERT INTO written_over (uid, damage, path, ics, hlc, unsent) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![uid, o.damage, path, ics, hlc, o.unsent],
                )?;
            }
            db.execute(
                "INSERT INTO contained (uid, n, damage, stretch, path, ics, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![uid, n as i64, o.damage, c.stretch, path, ics, hlc],
            )?;
        }
        Ok(())
    }

    /// What is known about how the record of `uid` came to `cal`. Kept per calendar: a move
    /// that is refused and taken back must not replace what holds for the record still there.
    fn place(&self, uid: &str, cal: Cal) -> Result<Place> {
        let db = self.vault.db();
        let sql = "SELECT at, seen FROM moved WHERE uid = ?1 AND calendar = ?2";
        let get = |r: &rusqlite::Row| Ok(Moved { at: r.get(0)?, seen: r.get(1)? });
        let moved = db.query_row(sql, params![uid, cal.key()], get).optional()?;
        let sql = "SELECT EXISTS (SELECT 1 FROM brought_back WHERE uid = ?1 AND calendar = ?2)";
        Ok(Place { moved, back: db.query_row(sql, params![uid, cal.key()], |r| r.get(0))? })
    }

    fn set_place(&self, uid: &str, cal: Cal, place: &Place) -> Result<()> {
        if let Some(m) = &place.moved {
            self.vault.db().execute(
                "INSERT OR REPLACE INTO moved (uid, calendar, at, seen) VALUES (?1, ?2, ?3, ?4)",
                params![uid, cal.key(), m.at, m.seen],
            )?;
        }
        if place.back {
            return self.set_brought_back(uid, cal);
        }
        let sql = "DELETE FROM brought_back WHERE uid = ?1 AND calendar = ?2";
        self.vault.db().execute(sql, params![uid, cal.key()])?;
        Ok(())
    }

    /// The record of `uid` was deleted in `cal`, and an edit made here brings it back.
    fn set_brought_back(&self, uid: &str, cal: Cal) -> Result<()> {
        let sql = "INSERT OR IGNORE INTO brought_back (uid, calendar) VALUES (?1, ?2)";
        self.vault.db().execute(sql, params![uid, cal.key()])?;
        Ok(())
    }

    /// The record of `uid` is in `cal`: what was noted for other calendars is over.
    fn forget_moves(&self, uid: &str, cal: Cal) -> Result<()> {
        for table in ["moved", "brought_back"] {
            let sql = format!("DELETE FROM {table} WHERE uid = ?1 AND calendar <> ?2");
            self.vault.db().execute(&sql, params![uid, cal.key()])?;
        }
        Ok(())
    }

    /// Takes the details of `uid` back until the user shows them again (see `hide`), and
    /// returns the version with them and the one without. For an item whose newest version
    /// is gone, and perhaps said the same: its record was damaged, or it was deleted
    /// elsewhere while edited here. The clock stays, this is no newer version than it was.
    fn hide_details(&mut self, uid: &str) -> Result<Option<(Item, Item)>> {
        let _gate = self.vault.exclusive();
        let Some((shown, hlc)) = self.vault.item_with_clock(uid)? else { return Ok(None) };
        let mut item = shown.clone();
        if !hide(&mut item, self.group_of(&shown)?.is_some()) {
            return Ok(None);
        }
        self.vault.put_synced(&item, &hlc)?;
        Ok(Some((shown, item)))
    }

    /// Groups have no list of events to confirm, so the sync says it.
    fn say_hidden(&self, item: &Item, key: &str, report: &mut Report) -> Result<()> {
        if self.group_of(item)?.is_some() {
            report.skip(crate::i18n::tr(key, &[("title", item.summary().to_string())]));
        }
        Ok(())
    }

    /// What `Report::left` still holds after all calendars: deleted elsewhere, not moved.
    fn say_what_came_back(&mut self, report: &mut Report) -> Result<()> {
        for left in std::mem::take(&mut report.left).into_values() {
            if let Some((shown, _)) = left.hidden {
                self.say_hidden(&shown, "sync.backInGroup", report)?;
            }
        }
        Ok(())
    }

    /// The record of `uid` is damaged at the provider: this device's version goes over
    /// it, naming the last version known (see `Over`).
    fn set_damaged(&mut self, uid: &str, cal: Cal, event_id: &str, etag: &str, report: &mut Report) -> Result<()> {
        let row = self.row(uid)?;
        if !row.as_ref().is_some_and(|r| r.over.is_some() && r.etag == etag)
            && let Some((shown, _)) = self.hide_details(uid)?
        {
            self.say_hidden(&shown, "sync.hiddenInGroup", report)?;
        }
        let known = row.filter(|r| r.cal == cal).map(|r| (r.base.or(r.over.flatten()), r.hlc));
        let (base, hlc) = known.unwrap_or_default();
        self.set_row(uid, cal, event_id, etag, base.as_ref(), &format!("{DAMAGED_TAG}{hlc}"))
    }

    fn set_row(&self, uid: &str, cal: Cal, event_id: &str, etag: &str, base: Option<&Item>, hlc: &str) -> Result<()> {
        let (path, ics) = match base {
            Some(i) => (Some(i.rel_path()), Some(i.to_ics(self.vault.tz()))),
            None => (None, None),
        };
        self.vault.db().execute(
            "INSERT INTO remote (uid, calendar, event_id, etag, path, ics, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(uid) DO UPDATE SET calendar = excluded.calendar, event_id = excluded.event_id,
                 etag = excluded.etag, path = excluded.path, ics = excluded.ics, hlc = excluded.hlc",
            params![uid, cal.key(), event_id, etag, path, ics, hlc],
        )?;
        Ok(())
    }
}

/// The description of a "Blocked" entry. Calendars only make https links
/// clickable, so the first link goes through the static redirect page; the
/// reference sits after "#" and never reaches that server.
pub fn link_text(base: &str, keys: &WorkingKeys, p: &dyn CryptoProvider, uid: &str) -> String {
    let r = link_ref(keys, p, uid);
    format!("In Kaboome öffnen: {}/open/#{r}\nApp-Link: kaboome://open/{r}", base.trim_end_matches('/'))
}

/// `kaboome://open/<ref>`: the reference is an opaque HMAC of the item's UID, so
/// Google learns nothing from it; only a device with the key can resolve it.
pub fn deep_link(keys: &WorkingKeys, p: &dyn CryptoProvider, uid: &str) -> String {
    format!("kaboome://open/{}", link_ref(keys, p, uid))
}

pub fn link_ref(keys: &WorkingKeys, p: &dyn CryptoProvider, uid: &str) -> String {
    keys.opaque_id(p, "link", &[uid])
}

/// Merges touching or overlapping intervals (closer than `gap`) and keeps, for each
/// merged run, the item that starts first.
fn merge_runs(mut v: Vec<(Interval, String)>, gap: SignedDuration) -> Vec<(Interval, String)> {
    v.retain(|((s, e), _)| s < e);
    v.sort();
    let mut out: Vec<(Interval, String)> = Vec::new();
    for ((s, e), uid) in v {
        match out.last_mut() {
            Some(((_, last_end), _)) if s <= *last_end + gap => *last_end = (*last_end).max(e),
            _ => out.push(((s, e), uid)),
        }
    }
    out
}

/// An event that belongs to the provider, not to Kaboome.
fn is_native(item: &Item) -> bool {
    matches!(item, Item::Event(e) if e.origin == Origin::Google)
}

/// Takes the details of an event back from every calendar at the provider, except for an
/// invitation (its claim says whether it still counts). The user is asked again about each
/// (`Vault::to_confirm`), but not in a group: there `encrypt` is all there is.
fn hide(item: &mut Item, group: bool) -> bool {
    let Item::Event(e) = item else { return false };
    let shown = !e.released.is_empty() || (group && !e.encrypt);
    e.released.clear();
    e.encrypt |= group;
    shown
}

/// The calendars that get a plaintext copy of `e` (see
/// `Event::plaintext_targets`), limited to the calendars in the account list.
/// An event of a group reaches every member's devices, and calendar IDs such as
/// `private` exist on all of them: `X-KABOOME-ALSO` and a native invitation are
/// one member's choice and never count there. Only the event's own release
/// (`encrypt` off, in the group's calendar) does.
///
/// Everywhere else the user released the details for one calendar at the provider.
/// If this device uses another one for the account (`tags`), it stays with "Blocked".
fn plaintext_targets(
    e: &Event,
    known: &[Account],
    groups: &[Account],
    tags: &BTreeMap<Account, String>,
) -> Vec<Account> {
    if groups.contains(&e.account) {
        return (!e.encrypt && known.contains(&e.account)).then_some(e.account).into_iter().collect();
    }
    let invited = |a: Account| a == e.account && e.invite.is_native();
    let shown = |a: Account| invited(a) || e.is_released_to(a, tags.get(&a).map(String::as_str));
    e.plaintext_targets().into_iter().filter(|a| known.contains(a) && shown(*a)).collect()
}

/// A refusal of the data calendar while working on another one: ends the sync.
fn in_data_calendar(e: SyncError) -> SyncError {
    SyncError { refused: false, ..e }
}

fn native_uid(account: Account, event_id: &str) -> String {
    format!("{}-{event_id}", account.as_str())
}

/// The event ID behind a native UID of `account` (empty if it is none).
fn native_event_id(account: Account, uid: &str) -> &str {
    uid.strip_prefix(account.as_str()).and_then(|r| r.strip_prefix('-')).unwrap_or("")
}

fn g_of(cal: Cal) -> Account {
    cal.account()
}

fn native_event(account: Account, ev: &RemoteEvent, uid: &str) -> Event {
    Event {
        uid: uid.to_owned(),
        account,
        origin: Origin::Google,
        summary: ev.summary.clone(),
        location: ev.location.clone(),
        description: ev.description.clone(),
        start: ev.start,
        end: ev.end,
        all_day: ev.all_day,
        rrule: None,
        exdates: vec![],
        transp: if ev.busy { Transp::Busy } else { Transp::Free },
        encrypt: false,
        organizer: ev.organizer.clone(),
        attendees: ev.attendees.clone(),
        conference: ev.conference.clone(),
        dial_in: ev.dial_in.clone(),
        link: ev.link.clone(),
        editable: ev.editable,
        invited: !ev.organizer_self,
        ticks: vec![],
        done: vec![],
        also: vec![],
        released: vec![],
        invite: crate::model::Invite::Private,
        host: None,
        fixed: false,
    }
}

/// Native events have no HLC; their `updated` time stands in.
fn google_clock(ev: &RemoteEvent) -> String {
    format!("{:013}.00000.google", ev.updated.as_millisecond().max(0))
}
