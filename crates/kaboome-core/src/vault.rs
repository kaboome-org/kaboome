//! The local folder: `data/` (vdir, editable by you and a harness) and the app's
//! snapshot of the last approved state in `.kaboome/state.db`.
//!
//! Nothing that changes in `data/` is taken over automatically. `review()` lists
//! the differences, `approve()` / `reject()` resolve them. App-originated changes
//! (scheduler, later Google) go through `apply_app_items()`, which never touches
//! a file that has unreviewed edits.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, SystemTime};

use jiff::SignedDuration;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OptionalExtension, params};

use crate::accounts::{AccountInfo, AccountList, Provider};
use crate::crypto::{AwsLc, CryptoProvider};
use crate::model::{Account, Block, Event, Invite, Item, Kind, Origin, State, Task, Visibility};
use crate::schedule::{self, BusySources, Input, Plan, Settings};
use crate::settings::{Planner, Shared};

mod files;

const MAX_FILE_BYTES: u64 = 1 << 20;
const AGENTS_MD: &str = include_str!("../assets/AGENTS.md");
/// Item folders besides `calendars/<account>/` (one per account, found on disk).
const ITEM_DIRS: [&str; 3] = ["tasks", "blocks", "states"];
/// Folder layout version (meta `layout`): 2 = English names (`calendars/private`).
const LAYOUT: &[u8] = b"2";

#[derive(Debug)]
pub enum VaultError {
    Io(PathBuf, std::io::Error),
    Db(rusqlite::Error),
    Invalid(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VaultError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            VaultError::Db(e) => write!(f, "state.db: {e}"),
            VaultError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for VaultError {}

impl From<rusqlite::Error> for VaultError {
    fn from(e: rusqlite::Error) -> Self {
        VaultError::Db(e)
    }
}

pub(crate) type Result<T> = std::result::Result<T, VaultError>;

fn io<T>(path: &Path, r: std::io::Result<T>) -> Result<T> {
    r.map_err(|e| VaultError::Io(path.to_owned(), e))
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // short-lived review entries
pub enum Change {
    Added(Item),
    Modified {
        before: Item,
        after: Item,
    },
    Deleted(Item),
    /// A file that cannot be read as a valid item. It can only be rejected.
    Invalid {
        path: String,
        error: String,
        before: Option<Item>,
    },
}

/// A change as the user saw it: its key and its `Change::stamp`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shown {
    pub key: String,
    pub stamp: String,
}

impl Change {
    pub fn shown(&self, tz: &TimeZone) -> Shown {
        Shown { key: self.key().to_owned(), stamp: self.stamp(tz) }
    }

    /// Stands for exactly this change, from what to what: another one if either side
    /// is edited afterwards.
    pub fn stamp(&self, tz: &TimeZone) -> String {
        let side = |i: &Item| [i.rel_path(), i.to_ics(tz)];
        let parts: Vec<String> = match self {
            Change::Added(i) => [vec!["added".into()], side(i).into()].concat(),
            Change::Modified { before, after } => {
                [vec!["modified".into()], side(before).into(), side(after).into()].concat()
            }
            Change::Deleted(i) => [vec!["deleted".into()], side(i).into()].concat(),
            Change::Invalid { path, error, .. } => vec!["invalid".into(), path.clone(), error.clone()],
        };
        // With lengths, so that no text can move from one part into the next.
        let joined: String = parts.iter().map(|p| format!("{}:{p}", p.len())).collect();
        data_encoding::HEXLOWER.encode(&AwsLc.sha256(joined.as_bytes()))
    }

    /// What `approve` / `reject` are addressed with: the UID, or the path for invalid files.
    pub fn key(&self) -> &str {
        match self {
            Change::Added(i) | Change::Deleted(i) | Change::Modified { after: i, .. } => i.uid(),
            Change::Invalid { path, .. } => path,
        }
    }

    /// Whether the item `uid` has this change. Not the same as `key() == uid`: a file
    /// that cannot be read is addressed by its path, but it is an edit of its item too.
    pub fn is_of(&self, uid: &str) -> bool {
        self.item_uid() == Some(uid)
    }

    fn item_uid(&self) -> Option<&str> {
        match self {
            Change::Invalid { before, .. } => before.as_ref().map(Item::uid),
            _ => Some(self.key()),
        }
    }

    /// Approving this would put plaintext at Google that is not there yet: into
    /// a calendar that did not get any from this item before.
    pub fn exposes_plaintext(&self) -> bool {
        match self {
            Change::Added(i) => i.wants_plaintext(),
            Change::Modified { before, after } => {
                // An invitation that shows more than before (neutral → open …),
                // or one that reaches someone new.
                let more = match (before, after) {
                    (Item::Event(b), Item::Event(a)) => {
                        a.invite.revealed() > b.invite.revealed() || a.invites_more_than(b)
                    }
                    _ => false,
                };
                let before = before.plaintext_targets();
                more || after.plaintext_targets().iter().any(|a| !before.contains(a))
            }
            _ => false,
        }
    }

    /// Takes an event away from the time the user fixed: moves it, leaves out an
    /// occurrence, or deletes it (perhaps to create it anew elsewhere). The assistant
    /// must not propose that, so whoever wrote it, the review points it out. Decided by
    /// the approved version; taking the lock off in the same change does not help.
    pub fn moves_fixed(&self) -> bool {
        match self {
            Change::Modified { before: Item::Event(b), after: Item::Event(a) } => {
                let time = |e: &Event| (e.start, e.end, e.all_day, e.rrule.clone(), e.exdates.clone());
                b.fixed && time(b) != time(a)
            }
            Change::Deleted(Item::Event(b)) => b.fixed,
            _ => false,
        }
    }
}

/// A member of a group as their member record says (see `sync.rs`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Member {
    /// Their member tag (see `group::member_tag`).
    pub tag: String,
    /// The address they use the group calendar with.
    pub email: String,
    pub name: String,
}

/// See `Vault::db_version`.
type DbVersion = (i64, i64);
type Snapshot = Arc<BTreeMap<String, Item>>;

/// What the planner plans with (see `Vault::planning`).
pub(crate) struct Planning {
    tasks: Vec<Task>,
    blocks: Vec<Block>,
    states: Vec<State>,
    busy: Vec<schedule::Interval>,
    me: Option<String>,
}

impl Planning {
    pub(crate) fn input<'a>(&'a self, settings: &'a Settings, now: jiff::Timestamp) -> Input<'a> {
        Input {
            now,
            settings,
            tasks: &self.tasks,
            busy: &self.busy,
            blocks: &self.blocks,
            states: &self.states,
            me: self.me.as_deref(),
        }
    }
}

/// Keeps local read-modify-write steps of several connections to one folder
/// apart (the app's and the sync's, see `Vault::sibling`). Held only briefly,
/// never across network calls. Re-entrant: a thread that holds it may take it again.
#[derive(Default)]
pub struct Gate {
    owner: Mutex<Option<(ThreadId, usize)>>,
    free: Condvar,
}

/// Held while it lives; see `Vault::exclusive`.
pub struct GateGuard(Arc<Gate>);

impl Gate {
    fn enter(self: &Arc<Gate>) -> GateGuard {
        let me = std::thread::current().id();
        let mut owner = self.owner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &mut *owner {
                None => {
                    *owner = Some((me, 1));
                    break;
                }
                Some((t, n)) if *t == me => {
                    *n += 1;
                    break;
                }
                Some(_) => owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner()),
            }
        }
        GateGuard(Arc::clone(self))
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        let mut owner = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, n)) = &mut *owner {
            *n -= 1;
            if *n == 0 {
                *owner = None;
                self.0.free.notify_one();
            }
        }
    }
}

pub struct Vault {
    root: PathBuf,
    data: PathBuf,
    db: Connection,
    settings: Settings,
    tz: TimeZone,
    device: String,
    /// The parsed snapshot, valid while the database has not changed (see `db_version`).
    /// Parsing thousands of items on every calendar request made the UI stutter.
    snap_cache: RefCell<Option<(DbVersion, Snapshot)>>,
    /// Parsed `data/` files by path, valid while size and mtime stay the same.
    file_cache: RefCell<HashMap<String, (SystemTime, u64, Item)>>,
    /// Shared with siblings (other connections to this folder in this process).
    gate: Arc<Gate>,
}

impl Vault {
    pub fn init(root: &Path) -> Result<Vault> {
        let data = root.join("data");
        if data.exists() {
            return Err(VaultError::Invalid(t!("vault.exists", path = data.display())));
        }
        let private = format!("calendars/{}", Account::PRIVATE);
        for dir in ITEM_DIRS
            .iter()
            .chain([&private.as_str()])
            .map(|d| data.join(d))
            .chain([data.join("skills"), root.join(".kaboome")])
        {
            create_private_dir(&dir)?;
        }
        let db = open_db(&root.join(".kaboome/state.db"))?;
        write_agents_md(&db, &data)?;
        save_settings(&db, &Settings::default())?;
        set_meta(&db, "layout", LAYOUT)?;
        let mut device = [0u8; 8];
        crate::crypto::AwsLc.random(&mut device).map_err(|e| VaultError::Invalid(e.to_string()))?;
        set_meta(&db, "device", data_encoding::HEXLOWER.encode(&device).as_bytes())?;
        Vault::open(root)
    }

    pub fn open(root: &Path) -> Result<Vault> {
        Vault::open_with(root, true)
    }

    /// For a process that may be older than the app by now, because another program
    /// keeps it running (`kb mcp`): neither migrates the folder nor puts this version's
    /// `AGENTS.md` into it, and refuses a layout it does not know.
    pub fn open_as_is(root: &Path) -> Result<Vault> {
        Vault::open_with(root, false)
    }

    fn open_with(root: &Path, update: bool) -> Result<Vault> {
        let db_path = root.join(".kaboome/state.db");
        if !db_path.exists() {
            return Err(VaultError::Invalid(t!("vault.missing", path = db_path.display())));
        }
        let mut db = open_db(&db_path)?;
        let settings = load_settings(&db)?;
        let tz = settings.tz().map_err(VaultError::Invalid)?;
        if get_meta(&db, "layout")?.as_deref() != Some(LAYOUT) {
            if !update {
                return Err(VaultError::Invalid(t!("vault.otherVersion")));
            }
            crate::migrate::english_layout(root, &mut db, &tz)?;
        }
        if update {
            refresh_agents_md(&db, root)?;
        }
        // Folders of later versions (`states/`) are created in older vaults too.
        for dir in ITEM_DIRS {
            let abs = root.join("data").join(dir);
            if !abs.exists() {
                create_private_dir(&abs)?;
            }
        }
        let device = String::from_utf8_lossy(&get_meta(&db, "device")?.unwrap_or_default()).into_owned();
        let vault = Vault {
            root: root.to_owned(),
            data: root.join("data"),
            db,
            settings,
            tz,
            device,
            snap_cache: RefCell::default(),
            file_cache: RefCell::default(),
            gate: Arc::default(),
        };
        if update {
            vault.remove_old_temp_files();
            // What the last one did not get done. If it cannot be done now, `review` says why.
            let _ = vault.finish_files().and_then(|()| vault.finish_files_of_older_versions());
        }
        Ok(vault)
    }

    /// A second connection to the same folder, for work that takes long (a sync
    /// over the network) while this one stays usable. Both share one `Gate`:
    /// whoever reads, changes and writes local state holds `exclusive()` meanwhile.
    pub fn sibling(&self) -> Result<Vault> {
        let db = open_db(&self.root.join(".kaboome/state.db"))?;
        let settings = load_settings(&db)?;
        Ok(Vault {
            root: self.root.clone(),
            data: self.data.clone(),
            db,
            tz: settings.tz().map_err(VaultError::Invalid)?,
            settings,
            device: self.device.clone(),
            snap_cache: RefCell::default(),
            file_cache: RefCell::default(),
            gate: Arc::clone(&self.gate),
        })
    }

    /// Waits until no sibling is in the middle of a local change, and keeps them
    /// out until the guard is dropped. Never hold it across a network call.
    pub fn exclusive(&self) -> GateGuard {
        self.gate.enter()
    }

    /// App-internal directory (`.kaboome/`), never part of `data/`.
    pub fn state_dir(&self) -> PathBuf {
        self.root.join(".kaboome")
    }

    pub fn meta(&self, key: &str) -> Result<Option<Vec<u8>>> {
        get_meta(&self.db, key)
    }

    pub fn set_meta(&self, key: &str, value: &[u8]) -> Result<()> {
        set_meta(&self.db, key, value)
    }

    /// Nonempty device metadata in one namespace, for key rotation.
    pub fn meta_keys(&self, prefix: &str) -> Result<Vec<String>> {
        let mut stmt = self.db.prepare("SELECT key FROM meta WHERE instr(key, ?1) = 1 AND length(value) > 0")?;
        Ok(stmt.query_map([prefix], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_meta_batch(&mut self, values: &[(String, String)]) -> Result<()> {
        let tx = self.db.transaction()?;
        for (key, value) in values {
            set_meta(&tx, key, value.as_bytes())?;
        }
        Ok(tx.commit()?)
    }

    pub(crate) fn db(&self) -> &Connection {
        &self.db
    }

    /// Next hybrid logical clock value: `<unix ms>.<counter>.<device>`, sortable as
    /// a string. Orders concurrent edits across devices without trusting their clocks.
    pub fn tick(&self) -> Result<String> {
        let last = self.meta("hlc")?.map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
        let (last_ms, last_ctr) = parse_hlc(&last);
        let now_ms = jiff::Timestamp::now().as_millisecond().max(0) as u64;
        let (ms, ctr) = if now_ms > last_ms { (now_ms, 0) } else { (last_ms, last_ctr + 1) };
        let hlc = format!("{ms:013}.{ctr:05}.{}", self.device);
        self.set_meta("hlc", hlc.as_bytes())?;
        Ok(hlc)
    }

    /// Advances the local clock past a value seen from another device.
    pub fn observe(&self, remote_hlc: &str) -> Result<()> {
        let last = self.meta("hlc")?.map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
        if parse_hlc(remote_hlc) > parse_hlc(&last) {
            let (ms, ctr) = parse_hlc(remote_hlc);
            self.set_meta("hlc", format!("{ms:013}.{ctr:05}.{}", self.device).as_bytes())?;
        }
        Ok(())
    }

    /// Replaces the cached address book of `account` (see `people`).
    pub fn save_contacts(&mut self, account: Account, contacts: &[crate::people::Contact]) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM contacts WHERE account = ?1", params![account.as_str()])?;
        for c in contacts {
            tx.execute(
                "INSERT OR REPLACE INTO contacts (account, email, name) VALUES (?1, ?2, ?3)",
                params![account.as_str(), c.email, c.name],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The members of group `g` known from their member records (not this person).
    pub fn members(&self, g: Account) -> Result<Vec<Member>> {
        let mut stmt = self.db.prepare("SELECT tag, email, name FROM members WHERE account = ?1 ORDER BY email")?;
        let rows =
            stmt.query_map(params![g.as_str()], |r| Ok(Member { tag: r.get(0)?, email: r.get(1)?, name: r.get(2)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_member(&self, g: Account, event_id: &str, m: &Member) -> Result<()> {
        self.db.execute(
            "INSERT INTO members (account, tag, event_id, email, name) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account, tag) DO UPDATE SET event_id = excluded.event_id, email = excluded.email,
                 name = excluded.name",
            params![g.as_str(), m.tag, event_id, m.email, m.name],
        )?;
        Ok(())
    }

    pub(crate) fn remove_member(&self, g: Account, event_id: &str) -> Result<()> {
        self.db.execute("DELETE FROM members WHERE account = ?1 AND event_id = ?2", params![g.as_str(), event_id])?;
        Ok(())
    }

    /// This person's answer to a group event someone else hosts (`ACCEPTED`,
    /// `DECLINED`, `TENTATIVE`); sent as an RSVP record on the next sync.
    pub fn set_rsvp(&self, uid: &str, status: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO rsvp (uid, status) VALUES (?1, ?2) ON CONFLICT(uid) DO UPDATE SET status = excluded.status",
            params![uid, status],
        )?;
        Ok(())
    }

    pub fn rsvp(&self, uid: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self.db.query_row("SELECT status FROM rsvp WHERE uid = ?1", params![uid], |r| r.get(0)).optional()?)
    }

    /// Every cached address book entry, of all accounts.
    pub fn contacts(&self) -> Result<Vec<crate::people::Contact>> {
        let mut stmt = self.db.prepare("SELECT email, name FROM contacts ORDER BY email")?;
        let rows = stmt.query_map([], |r| Ok(crate::people::Contact { email: r.get(0)?, name: r.get(1)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The next sync lists every calendar in full (merging as usual); nothing else is forgotten.
    pub fn reset_sync_tokens(&self) -> Result<()> {
        self.db.execute("DELETE FROM sync_tokens", [])?;
        Ok(())
    }

    /// Forgets everything known about the Google side (e.g. when switching from the
    /// mock to real Google). The next sync starts from scratch; local items stay.
    pub fn reset_sync_state(&self) -> Result<()> {
        self.db.execute_batch(
            "DELETE FROM remote; DELETE FROM moved; DELETE FROM brought_back; DELETE FROM owned;
             DELETE FROM sync_tokens;",
        )?;
        Ok(())
    }

    /// Snapshot items with their HLC.
    pub fn snapshot_with_clock(&self) -> Result<BTreeMap<String, (Item, String)>> {
        let mut stmt = self.db.prepare("SELECT path, ics, hlc FROM snapshot")?;
        let rows =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (path, text, hlc) = row?;
            let item = Item::from_ics(&text, &path, &self.tz)
                .map_err(|e| VaultError::Invalid(t!("vault.snapshotBroken", path = path, error = e)))?;
            out.insert(item.uid().to_owned(), (item, hlc));
        }
        Ok(out)
    }

    /// One snapshot item with its HLC.
    pub fn item_with_clock(&self, uid: &str) -> Result<Option<(Item, String)>> {
        use rusqlite::OptionalExtension;
        let row: Option<(String, String, String)> = self
            .db
            .query_row("SELECT path, ics, hlc FROM snapshot WHERE uid = ?1", params![uid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((path, text, hlc)) = row else { return Ok(None) };
        let item = Item::from_ics(&text, &path, &self.tz)
            .map_err(|e| VaultError::Invalid(t!("vault.snapshotBroken", path = path, error = e)))?;
        Ok(Some((item, hlc)))
    }

    /// Stores an item that came from sync (another device or Google): snapshot and
    /// `data/` together, without review. Refuses if the file has unreviewed edits.
    pub fn put_synced(&mut self, item: &Item, hlc: &str) -> Result<()> {
        self.aside(item.uid(), |v| v.put_synced_now(item, hlc))
    }

    fn put_synced_now(&mut self, item: &Item, hlc: &str) -> Result<()> {
        let old = self.item_with_clock(item.uid())?.map(|(i, _)| i);
        self.ensure_untouched(item.uid(), old.as_ref())?;
        if old.as_ref().is_none_or(|o| o.rel_path() != item.rel_path()) {
            // The target path must not hold an unreviewed file either.
            let rel = item.rel_path();
            if fs::symlink_metadata(self.data.join(&rel)).is_ok() {
                return Err(VaultError::Invalid(t!("vault.pendingData", what = rel)));
            }
        }
        let moved: Vec<String> = old.iter().map(Item::rel_path).filter(|p| *p != item.rel_path()).collect();
        let tz = self.tz.clone();
        self.store(std::slice::from_ref(item), &moved, |tx| upsert(tx, item, &tz, hlc))
    }

    /// Removes an item because it was deleted elsewhere.
    pub fn remove_synced(&mut self, uid: &str) -> Result<()> {
        self.aside(uid, |v| v.remove_synced_now(uid))
    }

    fn remove_synced_now(&mut self, uid: &str) -> Result<()> {
        let Some((old, _)) = self.item_with_clock(uid)? else { return Ok(()) };
        self.ensure_untouched(uid, Some(&old))?;
        self.store(&[], &[old.rel_path()], |tx| {
            tx.execute("DELETE FROM snapshot WHERE uid = ?1", params![uid])?;
            Ok(())
        })
    }

    /// The file of a snapshot item must still say exactly what the snapshot says.
    /// Checks this one file only, so syncing many items stays linear.
    fn ensure_untouched(&self, uid: &str, old: Option<&Item>) -> Result<()> {
        self.finish_files()?;
        let Some(old) = old else { return Ok(()) };
        let rel = old.rel_path();
        let same =
            self.read_file(&rel).ok().and_then(|t| Item::from_ics(&t, &rel, &self.tz).ok()).as_ref() == Some(old);
        if !same {
            return Err(VaultError::Invalid(t!("vault.pendingData", what = uid)));
        }
        Ok(())
    }

    /// The account list with tombstones (see `accounts.rs`).
    pub fn account_list(&self) -> Result<AccountList> {
        match self.meta("accounts")? {
            Some(raw) => {
                ciborium::from_reader(raw.as_slice()).map_err(|e| VaultError::Invalid(t!("vault.accounts", error = e)))
            }
            None => Ok(AccountList::initial("0")),
        }
    }

    pub fn save_account_list(&self, list: &AccountList) -> Result<()> {
        let mut buf = Vec::new();
        ciborium::into_writer(list, &mut buf).map_err(|e| VaultError::Invalid(e.to_string()))?;
        self.set_meta("accounts", &buf)
    }

    /// Live accounts, private first. Accounts that only show up in the data (a
    /// folder, an item, e.g. from a device that synced before the list did) are
    /// included with their id as name.
    pub fn accounts(&self) -> Result<Vec<AccountInfo>> {
        let list = self.account_list()?;
        let mut out: Vec<AccountInfo> = list.live().into_iter().cloned().collect();
        let mut seen: Vec<Account> = list.taken();
        let mut extra: Vec<Account> = self.calendar_dirs()?;
        extra.extend(self.snapshot_shared()?.values().map(|i| match i {
            Item::Event(e) => e.account,
            Item::Task(t) => t.account,
            Item::Block(b) => b.account,
            Item::State(_) => Account::PRIVATE,
        }));
        extra.sort();
        extra.dedup();
        for a in extra {
            if !seen.contains(&a) {
                seen.push(a);
                out.push(AccountInfo {
                    id: a,
                    name: String::new(),
                    provider: Provider::Google,
                    removed: false,
                    group_key: None,
                    member_name: String::new(),
                    hlc: String::new(),
                });
            }
        }
        Ok(out)
    }

    /// Display name: the given one, else "Personal"/"Privat" or the id.
    pub fn account_label(&self, a: Account) -> String {
        match self.account_list().ok().and_then(|l| l.get(a).map(|i| i.name.clone())) {
            Some(n) if !n.trim().is_empty() => n,
            _ => crate::i18n::account_name(a),
        }
    }

    /// Adds a calendar; returns its new id (derived from the name).
    pub fn add_account(&self, name: &str, provider: Provider) -> Result<Account> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(VaultError::Invalid(t!("vault.accountName")));
        }
        let mut list = self.account_list()?;
        let mut taken = list.taken();
        taken.extend(self.calendar_dirs()?);
        let id = Account::slug(name, &taken);
        let hlc = self.tick()?;
        list.0.insert(
            id,
            AccountInfo {
                id,
                name: name.to_owned(),
                provider,
                removed: false,
                group_key: None,
                member_name: String::new(),
                hlc,
            },
        );
        self.save_account_list(&list)?;
        create_private_dir(&self.data.join(format!("calendars/{id}")))?;
        Ok(id)
    }

    /// Changes name and/or provider of an account.
    pub fn update_account(&self, id: Account, name: Option<&str>, provider: Option<Provider>) -> Result<()> {
        let mut list = self.account_list()?;
        let hlc = self.tick()?;
        let entry = list.0.entry(id).or_insert_with(|| AccountInfo {
            id,
            name: String::new(),
            provider: Provider::Google,
            removed: false,
            group_key: None,
            member_name: String::new(),
            hlc: String::new(),
        });
        if let Some(n) = name {
            let n = n.trim();
            if n.chars().count() > 80 || (n.is_empty() && !id.is_private()) {
                return Err(VaultError::Invalid(t!("vault.accountName")));
            }
            entry.name = n.to_owned();
        }
        if let Some(p) = provider {
            entry.provider = p;
        }
        (entry.removed, entry.hlc) = (false, hlc);
        self.save_account_list(&list)
    }

    /// Removes an account from the list. Kaboome's own items in it (events, tasks,
    /// blocks) move to the private calendar, so nothing is lost; the provider's
    /// native events must have been forgotten before (signing out does that).
    ///
    /// Plaintext was released for the removed calendar's provider only: what moves
    /// is encrypted again, and an invitation goes back to `Private`, so the private
    /// calendar never invites the guests a second time (from another address).
    /// Returns how many upcoming or past invitations that concerned.
    pub fn remove_account(&mut self, id: Account) -> Result<usize> {
        if id.is_private() {
            return Err(VaultError::Invalid(t!("vault.privateRequired")));
        }
        if !self.own_review()?.is_empty() {
            return Err(VaultError::Invalid(t!("vault.pendingFolder", what = id.as_str())));
        }
        let snapshot = self.snapshot()?;
        if snapshot
            .values()
            .any(|i| matches!(i, Item::Event(e) if e.account == id && e.origin == crate::model::Origin::Google))
        {
            return Err(VaultError::Invalid(t!("vault.accountStillSignedIn")));
        }
        // Leaving a group: its items stay in the group's calendar for the others
        // and are only forgotten here.
        if self.account_list()?.get(id).is_some_and(|i| i.group_key.is_some()) {
            let gone: Vec<String> =
                snapshot.values().filter(|i| i.account() == id).map(|i| i.uid().to_owned()).collect();
            for uid in gone {
                self.remove_synced(&uid)?;
                self.db.execute("DELETE FROM remote WHERE uid = ?1", params![uid])?;
            }
            self.db.execute("DELETE FROM members WHERE account = ?1", params![id.as_str()])?;
            self.db.execute("DELETE FROM suggestions WHERE account = ?1", params![id.as_str()])?;
            self.tombstone_account(id)?;
            return Ok(0);
        }
        let mut invitations = 0;
        let moved: Vec<(Item, Item)> = snapshot
            .into_values()
            .filter_map(|i| {
                let mut n = i.clone();
                match &mut n {
                    Item::Event(e) if e.account == id => {
                        if e.invite.is_native() {
                            invitations += 1;
                            e.invite = Invite::Private;
                        }
                        // Readable in the private calendar only if it already was.
                        e.encrypt = e.visibility_in(Account::PRIVATE) != Some(Visibility::Details);
                        e.account = Account::PRIVATE;
                        e.also.retain(|(a, _)| *a != id);
                        e.normalize_also();
                        e.normalize_released();
                    }
                    // The removed calendar no longer gets copies.
                    Item::Event(e) if e.also.iter().any(|(a, _)| *a == id) => {
                        e.also.retain(|(a, _)| *a != id);
                        e.normalize_released();
                    }
                    Item::Task(t) if t.account == id => (t.account, t.encrypt) = (Account::PRIVATE, true),
                    Item::Block(b) if b.account == id => b.account = Account::PRIVATE,
                    _ => return None,
                }
                Some((i, n))
            })
            .collect();
        if !moved.is_empty() {
            let hlc = self.tick()?;
            let (old, new): (Vec<Item>, Vec<Item>) = moved.into_iter().unzip();
            let stay: Vec<String> = new.iter().map(Item::rel_path).collect();
            let gone: Vec<String> = old.iter().map(Item::rel_path).filter(|p| !stay.contains(p)).collect();
            let tz = self.tz.clone();
            self.store(&new, &gone, |tx| new.iter().try_for_each(|i| upsert(tx, i, &tz, &hlc)))?;
        }
        self.db.execute("DELETE FROM owned WHERE calendar = ?1", params![format!("invite/{id}")])?;
        self.tombstone_account(id)?;
        Ok(invitations)
    }

    fn tombstone_account(&mut self, id: Account) -> Result<()> {
        let mut list = self.account_list()?;
        if list.get(id).is_some() || !list.0.contains_key(&id) {
            let hlc = self.tick()?;
            let entry = list.0.entry(id).or_insert_with(|| AccountInfo {
                id,
                name: String::new(),
                provider: Provider::Google,
                removed: true,
                group_key: None,
                member_name: String::new(),
                hlc: String::new(),
            });
            (entry.removed, entry.group_key, entry.hlc) = (true, None, hlc);
            self.save_account_list(&list)?;
        }
        let dir = self.data.join(format!("calendars/{id}"));
        let _ = fs::remove_dir(&dir); // only if empty
        Ok(())
    }

    /// Makes an account a group (or, with `None`, an ordinary calendar again):
    /// `sealed` is the group key sealed with the user's own key. Synced to the
    /// user's other devices with the account list.
    pub fn set_group_key(&self, id: Account, sealed: Option<String>) -> Result<()> {
        let mut list = self.account_list()?;
        let hlc = self.tick()?;
        let entry = list
            .0
            .get_mut(&id)
            .filter(|e| !e.removed)
            .ok_or_else(|| VaultError::Invalid(t!("vault.unknownAccount", id = id.as_str())))?;
        (entry.group_key, entry.hlc) = (sealed, hlc);
        self.save_account_list(&list)
    }

    /// Whether `id` is a group.
    pub fn is_group(&self, id: Account) -> Result<bool> {
        Ok(self.account_list()?.get(id).is_some_and(|i| i.group_key.is_some()))
    }

    /// This person's tag in shared calendars (set by the first sync; see
    /// `group::member_tag`). Tasks of a group someone committed to carry it.
    pub fn member(&self) -> Result<Option<String>> {
        Ok(self.meta("member")?.map(|m| String::from_utf8_lossy(&m).into_owned()))
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The planner settings changed on any device (see `settings`).
    pub fn shared_settings(&self) -> Result<Shared> {
        load_shared(&self.db)
    }

    pub fn save_shared_settings(&self, s: &Shared) -> Result<()> {
        let mut buf = Vec::new();
        ciborium::into_writer(s, &mut buf).map_err(|e| VaultError::Invalid(e.to_string()))?;
        self.set_meta(SHARED_SETTINGS, &buf)
    }

    /// What the planner works with, as stored now (`settings` may be older).
    pub fn planner(&self) -> Result<Planner> {
        Ok(Planner::of(&load_settings(&self.db)?))
    }

    /// The user's choice, for all devices. Not offered by the app yet: versions up to
    /// 0.2.0-rc.2 ignore it, and the plans of old and new devices would not settle. Only what differs from what
    /// was `shown` was chosen: the rest may have changed on another device since.
    pub fn set_planner(&mut self, shown: &Planner, new: &Planner) -> Result<()> {
        if !new.is_valid() {
            return Err(VaultError::Invalid(t!("vault.badPlanner")));
        }
        let _gate = self.exclusive();
        let hlc = self.tick()?;
        let mut shared = self.shared_settings()?;
        shared.change(shown, new, &hlc);
        self.save_shared_settings(&shared)?;
        self.reload_settings()
    }

    /// Re-reads the settings, e.g. after another process (CLI) or a sync over
    /// another connection changed them.
    pub fn reload_settings(&mut self) -> Result<()> {
        let s = load_settings(&self.db)?;
        self.tz = s.tz().map_err(VaultError::Invalid)?;
        self.settings = s;
        Ok(())
    }

    pub fn update_settings(&mut self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut s = load_own_settings(&self.db)?;
        f(&mut s);
        s.tz().map_err(VaultError::Invalid)?;
        save_settings(&self.db, &s)?;
        self.reload_settings()
    }

    pub fn tz(&self) -> &TimeZone {
        &self.tz
    }

    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// The last approved state, keyed by UID.
    pub fn snapshot(&self) -> Result<BTreeMap<String, Item>> {
        Ok((*self.snapshot_shared()?).clone())
    }

    /// The snapshot without copying it: parsed once and reused until the database
    /// changes (by this connection or another process).
    pub fn snapshot_shared(&self) -> Result<Snapshot> {
        let version = self.db_version()?;
        if let Some((v, snap)) = &*self.snap_cache.borrow()
            && Some(*v) == version
        {
            return Ok(snap.clone());
        }
        let mut stmt = self.db.prepare("SELECT path, ics FROM snapshot")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (path, text) = row?;
            let item = Item::from_ics(&text, &path, &self.tz)
                .map_err(|e| VaultError::Invalid(t!("vault.snapshotBroken", path = path, error = e)))?;
            out.insert(item.uid().to_owned(), item);
        }
        let snap = Arc::new(out);
        if let Some(v) = version {
            *self.snap_cache.borrow_mut() = Some((v, snap.clone()));
        }
        Ok(snap)
    }

    /// Changes whenever the database content may have changed: rows written by this
    /// connection, or a commit by another one. `None` inside a transaction (it may
    /// still be rolled back), then nothing is cached.
    fn db_version(&self) -> Result<Option<DbVersion>> {
        if !self.db.is_autocommit() {
            return Ok(None);
        }
        let changes: i64 = self.db.query_row("SELECT total_changes()", [], |r| r.get(0))?;
        let other: i64 = self.db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok(Some((changes, other)))
    }

    /// Differences between `data/` and the snapshot, sorted by key.
    pub fn review(&self) -> Result<Vec<Change>> {
        self.finish_files()?;
        let snapshot = self.snapshot_shared()?;
        let by_path: HashMap<String, &Item> = snapshot.values().map(|i| (i.rel_path(), i)).collect();

        let mut seen: HashMap<String, String> = HashMap::new(); // uid -> path
        let mut changes = Vec::new();
        let mut added: Vec<Item> = Vec::new();
        let files = self.list_files()?;
        let mut cache = self.file_cache.borrow_mut();
        cache.retain(|rel, _| files.binary_search(rel).is_ok());
        for rel in files {
            let before = by_path.get(&rel).copied();
            let item = match self.parse_file_cached(&rel, &mut cache) {
                Ok(item) => item,
                Err(error) => {
                    changes.push(Change::Invalid { path: rel, error, before: before.cloned() });
                    continue;
                }
            };
            if let Some(other) = seen.insert(item.uid().to_owned(), rel.clone()) {
                changes.push(Change::Invalid {
                    path: rel,
                    error: t!("vault.uidElsewhere", uid = item.uid(), other = other),
                    before: before.cloned(),
                });
                continue;
            }
            match before {
                Some(b) if b.uid() == item.uid() => {
                    let after = from_folder(item, Some(b));
                    if *b != after {
                        changes.push(Change::Modified { before: b.clone(), after });
                    }
                }
                // Same path, different UID: the old item is gone, a new one appeared.
                Some(_) | None => added.push(item.clone()),
            }
        }
        drop(cache);

        for (uid, item) in snapshot.iter() {
            if seen.get(uid) == Some(&item.rel_path()) {
                continue;
            }
            // An event moved between account folders shows up as delete + add with the same UID.
            if let Some(pos) = added.iter().position(|a| a.uid() == uid) {
                let after = from_folder(&added.remove(pos), Some(item));
                changes.push(Change::Modified { before: item.clone(), after });
            } else if !changes.iter().any(|c| matches!(c, Change::Invalid { before: Some(b), .. } if b.uid() == uid)) {
                changes.push(Change::Deleted(item.clone()));
            }
        }
        for a in added {
            let a = from_folder(&a, None);
            match snapshot.get(a.uid()) {
                // UID exists in the snapshot under another path that still holds it.
                Some(_) => changes.push(Change::Invalid {
                    path: a.rel_path(),
                    error: t!("vault.uidTaken", uid = a.uid()),
                    before: None,
                }),
                None => changes.push(Change::Added(a)),
            }
        }
        changes.sort_by(|a, b| a.key().cmp(b.key()));
        Ok(changes)
    }

    /// Takes over the given changes into the snapshot. Returns the keys approved.
    /// Plaintext exposure needs `allow_plaintext`; invalid files cannot be approved.
    pub fn approve(&mut self, keys: &[String], allow_plaintext: bool) -> Result<Vec<String>> {
        let changes = self.select(keys)?;
        self.approve_reviewed(changes, allow_plaintext)
    }

    /// What the user approves in a review, whichever way it was selected.
    fn approve_reviewed(&mut self, changes: Vec<Change>, allow_plaintext: bool) -> Result<Vec<String>> {
        let back = |c: &Change| match c {
            Change::Modified { before, after } => crate::history::taken_back(before, after),
            _ => vec![],
        };
        let back = changes.iter().flat_map(back).collect();
        let approved = self.take_over(changes, allow_plaintext, None, &[])?;
        self.forget_days(back)?;
        Ok(approved)
    }

    /// Like `approve`, for changes as the user saw them. If one has been edited or
    /// decided since, nothing is approved: a yes counts only for what was shown.
    pub fn approve_shown(&mut self, shown: &[Shown], allow_plaintext: bool) -> Result<Vec<String>> {
        let changes = self.select_shown(shown)?;
        self.approve_reviewed(changes, allow_plaintext)
    }

    /// Takes changes into the approved state. `released`: which calendars the app's own change is
    /// released for, already decided (see `release`). Without it, allowing plaintext releases
    /// the calendars that are new, as this device uses them.
    /// `remove`: files that go with it. What was deleted in the folder has none any more.
    fn take_over(
        &mut self,
        mut changes: Vec<Change>,
        allow_plaintext: bool,
        released: Option<&[(Account, String)]>,
        remove: &[String],
    ) -> Result<Vec<String>> {
        let keys = changes.iter().map(|c| c.key().to_owned()).collect();
        if let Some(c) = changes.iter().find(|c| matches!(c, Change::Invalid { .. })) {
            return Err(VaultError::Invalid(t!("vault.invalidOnlyReject", key = c.key())));
        }
        if !allow_plaintext && let Some(c) = changes.iter().find(|c| c.exposes_plaintext()) {
            return Err(VaultError::Invalid(t!("vault.plaintextNeedsConfirm", key = c.key())));
        }
        for c in &mut changes {
            let (before, after) = match c {
                Change::Added(Item::Event(a)) => (vec![], a),
                Change::Modified { before, after: Item::Event(a) } => (before.plaintext_targets(), a),
                _ => continue,
            };
            match released {
                Some(r) => a_released(after, r),
                None if allow_plaintext => {
                    for t in after.release_targets().into_iter().filter(|t| !before.contains(t)) {
                        if let Some(tag) = self.calendar_tag(t)? {
                            after.release_to(t, tag);
                        }
                    }
                }
                None => {}
            }
            if self.is_group(after.account)? {
                after.released.clear();
            }
        }
        let hlc = self.tick()?;
        let (mut rewrites, mut gone) = (Vec::new(), Vec::new());
        for c in changes {
            match c {
                Change::Added(item) => rewrites.push(item),
                Change::Modified { before, after } => {
                    gone.push(before.uid().to_owned());
                    rewrites.push(pin_if_moved(&before, after));
                }
                Change::Deleted(item) => gone.push(item.uid().to_owned()),
                Change::Invalid { .. } => unreachable!("excluded above"),
            }
        }
        // Canonical rewrite, so the approved file equals the snapshot byte for byte.
        let tz = self.tz.clone();
        self.store(&rewrites, remove, |tx| {
            for uid in gone {
                tx.execute("DELETE FROM snapshot WHERE uid = ?1", params![uid])?;
            }
            rewrites.iter().try_for_each(|i| upsert(tx, i, &tz, &hlc))
        })?;
        Ok(keys)
    }

    /// Restores the snapshot state in `data/` for the given changes.
    pub fn reject(&mut self, keys: &[String]) -> Result<Vec<String>> {
        let changes = self.select(keys)?;
        self.discard(changes)
    }

    /// Like `reject`, for changes as the user saw them (see `approve_shown`).
    pub fn reject_shown(&mut self, shown: &[Shown]) -> Result<Vec<String>> {
        let changes = self.select_shown(shown)?;
        self.discard(changes)
    }

    fn discard(&mut self, changes: Vec<Change>) -> Result<Vec<String>> {
        let keys = changes.iter().map(|c| c.key().to_owned()).collect();
        for c in changes {
            match c {
                Change::Added(item) => self.remove_file(&item.rel_path())?,
                Change::Modified { before, after } => {
                    if before.rel_path() != after.rel_path() {
                        self.remove_file(&after.rel_path())?;
                    }
                    self.write_item(&before)?;
                }
                Change::Deleted(item) => self.write_item(&item)?,
                Change::Invalid { path, before, .. } => {
                    self.remove_file(&path)?;
                    if let Some(b) = before {
                        self.write_item(&b)?;
                    }
                }
            }
        }
        Ok(keys)
    }

    /// The approved states, whose rules bound the plan.
    pub fn states(&self) -> Result<Vec<State>> {
        let snap = self.snapshot_shared()?;
        Ok(snap.values().filter_map(|i| if let Item::State(s) = i { Some(s.clone()) } else { None }).collect())
    }

    /// Plans all tasks from the approved state and writes the resulting blocks.
    /// Returns the plan and the blocks left alone because of unreviewed edits.
    pub fn replan(&mut self, now: jiff::Timestamp) -> Result<(Plan, Vec<String>)> {
        // A sync may have brought other settings over its own connection.
        self.reload_settings()?;
        self.settle_history(now)?;
        let snapshot = self.snapshot()?;
        let planning = self.planning(&snapshot, now)?;
        // Local block UIDs only need to be deterministic; Google sees HMAC-derived IDs.
        let block_id = |task: &str, idx: u32| {
            let h = AwsLc.sha384(format!("kaboome/block/v1\0{task}\0{idx}").as_bytes());
            data_encoding::HEXLOWER.encode(&h[..16])
        };
        let input = planning.input(&self.settings, now);
        let plan = schedule::schedule(&input, &block_id).map_err(VaultError::Invalid)?;
        let skipped = self.apply_plan(&plan.blocks)?;
        Ok((plan, skipped))
    }

    /// What the planner plans with, from `snapshot`.
    pub(crate) fn planning(&self, snapshot: &BTreeMap<String, Item>, now: jiff::Timestamp) -> Result<Planning> {
        // Weeks whose goal is reached need no more focus time.
        let tasks: Vec<Task> = snapshot
            .values()
            .filter_map(
                |i| if let Item::Task(t) = i { Some(crate::goal::settled(t, snapshot, &self.tz)) } else { None },
            )
            .collect();
        let blocks: Vec<Block> =
            snapshot.values().filter_map(|i| if let Item::Block(b) = i { Some(b.clone()) } else { None }).collect();
        let states: Vec<State> =
            snapshot.values().filter_map(|i| if let Item::State(s) = i { Some(s.clone()) } else { None }).collect();
        let horizon = SignedDuration::from_hours(24 * (self.settings.horizon_days as i64 + 1));
        let busy =
            BusySources::collect(snapshot.values(), &self.tz, now - SignedDuration::from_hours(24), now + horizon)
                .for_scheduler();
        // The scheduler's horizon, not the wider one for busy time above.
        let plan_to = now + SignedDuration::from_hours(24 * self.settings.horizon_days as i64);
        let tasks = schedule::plannable_tasks(&tasks, &blocks, &states, &self.tz, now, plan_to);
        Ok(Planning { tasks, blocks, states, busy, me: self.member()? })
    }

    /// The items with unreviewed folder edits, also those whose file cannot be read.
    pub(crate) fn pending(&self) -> Result<BTreeSet<String>> {
        Ok(self.review()?.iter().filter_map(|c| c.item_uid().map(str::to_owned)).collect())
    }

    /// Writes the scheduler's plan: blocks are replaced by `plan`, except where
    /// a block file has unreviewed edits. Returns the UIDs left alone for that reason.
    pub fn apply_plan(&mut self, plan: &[Block]) -> Result<Vec<String>> {
        let pending = self.pending()?;
        let current: BTreeMap<String, Item> =
            self.snapshot()?.into_iter().filter(|(_, i)| i.kind() == Kind::Block).collect();
        let mut skipped = Vec::new();
        let mut writes = Vec::new();
        let mut deletes = Vec::new();
        for b in plan {
            let item = Item::Block(b.clone());
            if current.get(&b.uid) == Some(&item) {
                continue;
            }
            if pending.contains(&b.uid) {
                skipped.push(b.uid.clone());
            } else {
                writes.push(item);
            }
        }
        for (uid, item) in &current {
            if plan.iter().any(|b| &b.uid == uid) {
                continue;
            }
            if pending.contains(uid) {
                skipped.push(uid.clone());
            } else {
                deletes.push(item.clone());
            }
        }
        let hlc = self.tick()?;
        let (tz, gone) = (self.tz.clone(), deletes.iter().map(Item::rel_path).collect::<Vec<_>>());
        self.store(&writes, &gone, |tx| {
            for item in &deletes {
                tx.execute("DELETE FROM snapshot WHERE uid = ?1", params![item.uid()])?;
            }
            writes.iter().try_for_each(|i| upsert(tx, i, &tz, &hlc))
        })?;
        Ok(skipped)
    }

    /// Which calendar of which login this device uses for the account (see
    /// `CalendarApi::binding`). `None`: not signed in here, or none chosen yet.
    pub fn calendar_binding(&self, account: Account) -> Result<Option<String>> {
        let text = |key: String| -> Result<Option<String>> {
            Ok(self.meta(&key)?.map(|v| String::from_utf8_lossy(&v).into_owned()))
        };
        let chosen = text(format!("login.calendar.{account}"))?.filter(|c| c != "primary");
        if self.meta("google")?.is_some_and(|c| c.starts_with(b"mock:")) {
            return Ok(Some(format!("mock/{}", chosen.as_deref().unwrap_or(account.as_str()))));
        }
        if !self.token_path(account).exists() {
            return Ok(None);
        }
        let Some(email) = text(format!("login.email.{account}"))? else { return Ok(None) };
        let cal = chosen.unwrap_or_else(|| email.clone());
        // Without a chosen calendar there is nothing to tell apart.
        if cal.is_empty() {
            return Ok(None);
        }
        let provider = self.account_list()?.get(account).map(|i| i.provider).unwrap_or_default();
        // Google's calendar IDs are unique (the default one's is the address),
        // whatever login reaches them. Outlook's belong to a mailbox.
        let login = if provider == crate::accounts::Provider::Google { String::new() } else { email.to_lowercase() };
        Ok(Some(format!("{}\n{login}\n{cal}", provider.as_str())))
    }

    /// The account's login on this device.
    pub fn token_path(&self, account: Account) -> PathBuf {
        self.state_dir().join(format!("dev-token-{account}"))
    }

    pub(crate) fn calendar_tag(&self, account: Account) -> Result<Option<String>> {
        Ok(self.calendar_binding(account)?.map(|b| crate::model::calendar_tag(&AwsLc, &b)))
    }

    /// Sets which calendars at the provider `e` is released for: those from `before`
    /// that still get details and, if the user has just `confirmed` it, the ones the
    /// question named, as this device uses them: calendars that are new, and those
    /// `unconfirmed` so far. Any other one was not asked about, like a home calendar
    /// this device has never confirmed and an invitation hides. Not for a calendar this device does not reach: which
    /// one that is, only the device that does can say.
    pub fn release(&self, e: &mut Event, before: Option<&Event>, confirmed: bool) -> Result<()> {
        e.keep_released(before);
        if self.is_group(e.account)? {
            e.released.clear();
        } else if confirmed {
            let had = before.map(Event::plaintext_targets).unwrap_or_default();
            let open = before.map(|b| self.unconfirmed(b)).transpose()?.unwrap_or_default();
            for account in e.release_targets().into_iter().filter(|a| !had.contains(a) || open.contains(a)) {
                if let Some(tag) = self.calendar_tag(account)? {
                    e.release_to(account, tag);
                }
            }
        }
        Ok(())
    }

    /// Calendars this device reaches that show "Blocked" although the event is to be
    /// shown there with details: not confirmed for the calendar this device uses.
    pub fn unconfirmed(&self, e: &Event) -> Result<Vec<Account>> {
        let mut out = Vec::new();
        if self.is_group(e.account)? {
            return Ok(out);
        }
        for a in e.release_targets() {
            // The invitation itself shows it in the home calendar.
            if a == e.account && e.invite.is_native() {
                continue;
            }
            if let Some(tag) = self.calendar_tag(a)?
                && !e.is_released_to(a, Some(&tag))
            {
                out.push(a);
            }
        }
        Ok(out)
    }

    /// Events still ahead with calendars in `unconfirmed`, without those the user
    /// decided to leave at "Blocked" (`keep_blocked`). By start.
    pub fn to_confirm(&self, now: jiff::Timestamp) -> Result<Vec<(Event, Vec<Account>)>> {
        let kept = self.kept_blocked()?;
        let until = now + SignedDuration::from_hours(24 * 366);
        let mut out = Vec::new();
        for item in self.snapshot_shared()?.values() {
            let Item::Event(e) = item else { continue };
            let mut open = self.unconfirmed(e)?;
            if !open.is_empty() {
                let keys: Vec<String> = open.iter().map(|a| self.kept_key(&e.uid, *a)).collect::<Result<_>>()?;
                let mut keys = keys.iter();
                open.retain(|_| keys.next().is_some_and(|k| !kept.contains(k)));
            }
            if open.is_empty() {
                continue;
            }
            if let Some((start, end)) = e.occurrences(&self.tz, now, until).first() {
                out.push((Event { start: *start, end: *end, ..e.clone() }, open));
            }
        }
        out.sort_by(|(a, _), (b, _)| (a.start, &a.uid).cmp(&(b.start, &b.uid)));
        Ok(out)
    }

    /// The user confirmed again that these calendars show the event with details.
    pub fn confirm_details(&mut self, uid: &str, accounts: &[Account]) -> Result<()> {
        let Some((Item::Event(mut e), _)) = self.item_with_clock(uid)? else { return Ok(()) };
        for a in self.unconfirmed(&e)?.into_iter().filter(|a| accounts.contains(a)) {
            if let Some(tag) = self.calendar_tag(a)? {
                e.release_to(a, tag);
            }
        }
        self.save_user_item(&Item::Event(e), true)
    }

    /// The user leaves these calendars at "Blocked": this device does not ask again.
    pub fn keep_blocked(&mut self, uid: &str, accounts: &[Account]) -> Result<()> {
        let mut kept = self.kept_blocked()?;
        for a in accounts {
            kept.insert(self.kept_key(uid, *a)?);
        }
        let snapshot = self.snapshot_shared()?;
        kept.retain(|k| k.split_once('\t').is_some_and(|(_, uid)| snapshot.contains_key(uid)));
        self.set_meta("release.kept_blocked", kept.into_iter().collect::<Vec<_>>().join("\n").as_bytes())
    }

    fn kept_blocked(&self) -> Result<BTreeSet<String>> {
        let text = self.meta("release.kept_blocked")?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&text).lines().map(str::to_owned).collect())
    }

    /// Whether a change to this item waits in the review while the item was deleted on
    /// another device, as far as the last sync knows. Approving the change brings it
    /// back, without the details others could read (see `sync.rs`).
    pub fn comes_back(&self, uid: &str) -> Result<bool> {
        let text = self.meta("sync.deleted_elsewhere")?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&text).lines().any(|l| l == uid) && self.is_pending(uid)?)
    }

    pub(crate) fn set_deleted_elsewhere<'a>(&self, uids: impl Iterator<Item = &'a str>) -> Result<()> {
        let text = uids.collect::<Vec<_>>().join("\n");
        if self.meta("sync.deleted_elsewhere")?.unwrap_or_default() != text.as_bytes() {
            self.set_meta("sync.deleted_elsewhere", text.as_bytes())?;
        }
        Ok(())
    }

    /// The calendar comes along: another one is asked about again.
    fn kept_key(&self, uid: &str, account: Account) -> Result<String> {
        Ok(format!("{account}/{}\t{uid}", self.calendar_tag(account)?.unwrap_or_default()))
    }

    /// A change made by the user in the app: written and approved in one step.
    /// Refused if the item has unreviewed edits from the folder, so nothing a
    /// harness wrote gets overwritten unseen.
    pub fn save_user_item(&mut self, item: &Item, allow_plaintext: bool) -> Result<()> {
        self.aside(item.uid(), |v| v.save_user_item_now(item, allow_plaintext))
    }

    fn save_user_item_now(&mut self, item: &Item, allow_plaintext: bool) -> Result<()> {
        if self.review()?.iter().any(|c| c.is_of(item.uid())) {
            return Err(VaultError::Invalid(t!("vault.pendingFolder", what = item.summary())));
        }
        let old = self.item_with_clock(item.uid())?.map(|(i, _)| i);
        if old.as_ref().is_some_and(|old| old.rel_path() != item.rel_path()) {
            return Err(VaultError::Invalid(t!("vault.moveBetweenFolders")));
        }
        let released = if let Item::Event(e) = item { e.released.as_slice() } else { &[] };
        // As it reads once it is a file.
        let new = Item::from_ics(&item.to_ics(&self.tz), &item.rel_path(), &self.tz).map_err(VaultError::Invalid)?;
        let new = from_folder(&new, old.as_ref());
        let change = match old {
            None => Change::Added(new),
            Some(before) if before != new => Change::Modified { before, after: new },
            Some(Item::Event(mut e)) if e.released != released && !self.is_group(e.account)? => {
                // Nothing else changed: the review does not look at `released`.
                a_released(&mut e, released);
                let (e, hlc, tz) = (Item::Event(e), self.tick()?, self.tz.clone());
                return self.store(std::slice::from_ref(&e), &[], |tx| upsert(tx, &e, &tz, &hlc));
            }
            Some(_) => return Ok(()),
        };
        self.take_over(vec![change], allow_plaintext, Some(released), &[])?;
        Ok(())
    }

    /// A native event this device only knows from the encrypted copy another device
    /// keeps (it does not reach that calendar): it cannot be changed or removed here.
    pub fn is_read_only_copy(&self, uid: &str) -> Result<bool> {
        let cal: Option<String> =
            self.db.query_row("SELECT calendar FROM remote WHERE uid = ?1", params![uid], |r| r.get(0)).optional()?;
        let native = matches!(self.snapshot_shared()?.get(uid), Some(Item::Event(e)) if e.origin == Origin::Google);
        Ok(native && cal.as_deref() == Some("private/kaboome"))
    }

    /// Deletes an item on behalf of the user (app), without review.
    pub fn delete_user_item(&mut self, uid: &str) -> Result<()> {
        self.aside(uid, |v| v.delete_user_item_now(uid))
    }

    fn delete_user_item_now(&mut self, uid: &str) -> Result<()> {
        if self.review()?.iter().any(|c| c.is_of(uid)) {
            return Err(VaultError::Invalid(t!("vault.pendingFolder", what = uid)));
        }
        let Some((old, _)) = self.item_with_clock(uid)? else { return Ok(()) };
        let path = old.rel_path();
        self.take_over(vec![Change::Deleted(old)], false, None, &[path])?;
        Ok(())
    }

    /// Every item as it currently stands in `data/`: the approved state plus
    /// unreviewed edits (new and changed files; deleted ones left out; invalid
    /// ones keep their approved version).
    pub fn current_items(&self) -> Result<BTreeMap<String, Item>> {
        let mut map = self.snapshot()?;
        for c in self.review()? {
            match c {
                Change::Added(i) | Change::Modified { after: i, .. } => {
                    map.insert(i.uid().to_owned(), i);
                }
                Change::Deleted(i) => {
                    map.remove(i.uid());
                }
                Change::Invalid { .. } => {}
            }
        }
        Ok(map)
    }

    /// The item as it currently stands in `data/`: including unreviewed edits,
    /// `None` if it does not exist or its file is deleted. A file that cannot be read is
    /// an error that names it: the approved version is not what the folder says.
    pub fn current(&self, uid: &str) -> Result<Option<Item>> {
        for c in self.review()? {
            if c.is_of(uid) {
                return match c {
                    Change::Added(i) | Change::Modified { after: i, .. } => Ok(Some(i)),
                    Change::Deleted(_) => Ok(None),
                    Change::Invalid { path, error, .. } => {
                        Err(VaultError::Invalid(t!("vault.fileMistake", path = path, error = error)))
                    }
                };
            }
        }
        Ok(self.item_with_clock(uid)?.map(|(i, _)| i))
    }

    /// Writes a changed version of an existing item into `data/`. Like any edit
    /// in the folder, it only takes effect after review.
    pub fn propose_update(&self, item: &Item) -> Result<()> {
        let old =
            self.current(item.uid())?.ok_or_else(|| VaultError::Invalid(t!("vault.notFound", uid = item.uid())))?;
        if old.rel_path() != item.rel_path() {
            self.remove_file(&old.rel_path())?;
        }
        self.write_item(item)
    }

    /// Deletes an item's file; the deletion waits for review like any other edit.
    pub fn propose_delete(&self, uid: &str) -> Result<()> {
        let old = self.current(uid)?.ok_or_else(|| VaultError::Invalid(t!("vault.notFound", uid = uid)))?;
        self.remove_file(&old.rel_path())
    }

    /// Writes a new item into `data/` only. It becomes a pending change like any other edit.
    pub fn propose(&self, item: &Item) -> Result<()> {
        let path = self.data.join(item.rel_path());
        if fs::symlink_metadata(&path).is_ok() {
            return Err(VaultError::Invalid(t!("vault.exists", path = item.rel_path())));
        }
        self.write_item(item)
    }

    /// A fresh random UID (UUID v4 format) from the crypto module's DRBG.
    pub fn new_uid(p: &dyn CryptoProvider) -> Result<String> {
        let mut b = [0u8; 16];
        p.random(&mut b).map_err(|e| VaultError::Invalid(e.to_string()))?;
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let h = data_encoding::HEXLOWER.encode(&b);
        Ok(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
    }

    fn select_shown(&self, shown: &[Shown]) -> Result<Vec<Change>> {
        let mut all = self.review()?;
        shown
            .iter()
            .map(|s| {
                let same = |c: &Change| c.key() == s.key && c.stamp(&self.tz) == s.stamp;
                let i = all.iter().position(same).ok_or_else(|| VaultError::Invalid(t!("vault.changedSinceShown")))?;
                Ok(all.swap_remove(i))
            })
            .collect()
    }

    fn select(&self, keys: &[String]) -> Result<Vec<Change>> {
        let all = self.review()?;
        let mut out = Vec::new();
        for k in keys {
            let c = all
                .iter()
                .find(|c| c.key() == k)
                .ok_or_else(|| VaultError::Invalid(t!("vault.noPendingChange", key = k)))?;
            out.push(c.clone());
        }
        Ok(out)
    }

    /// Account folders under `data/calendars/` (only valid ids count).
    pub fn calendar_dirs(&self) -> Result<Vec<Account>> {
        let abs = self.data.join("calendars");
        let entries = match fs::read_dir(&abs) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(VaultError::Io(abs, e)),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = io(&abs, entry)?;
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && let Some(a) = Account::new(&entry.file_name().to_string_lossy())
            {
                out.push(a);
            }
        }
        out.sort();
        Ok(out)
    }

    fn list_files(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let calendars: Vec<String> = self.calendar_dirs()?.iter().map(|a| format!("calendars/{a}")).collect();
        for dir in ITEM_DIRS.iter().copied().chain(calendars.iter().map(String::as_str)) {
            let abs = self.data.join(dir);
            let entries = match fs::read_dir(&abs) {
                Ok(e) => e,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(VaultError::Io(abs, e)),
            };
            for entry in entries {
                let entry = io(&abs, entry)?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".ics") && !name.starts_with('.') {
                    out.push(format!("{dir}/{name}"));
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Parses a `data/` file, reusing the last result while its size and mtime are
    /// unchanged. Errors are not cached (the file is read again next time).
    ///
    /// A file changed within the last `RACY` is never taken from the cache: file
    /// systems keep mtimes coarser than the writes (Linux in kernel ticks of a few
    /// ms, FAT in 2 s), so a second write of the same size right after the first
    /// (a harness edit just after the app's) can keep the very same mtime.
    fn parse_file_cached<'c>(
        &self,
        rel: &str,
        cache: &'c mut HashMap<String, (SystemTime, u64, Item)>,
    ) -> std::result::Result<&'c Item, String> {
        let meta = fs::symlink_metadata(self.data.join(rel)).map_err(|e| e.to_string())?;
        let mtime = meta.modified().ok();
        let fresh = matches!(cache.get(rel), Some((m, l, _)) if Some(*m) == mtime && *l == meta.len());
        if !fresh {
            cache.remove(rel);
            // read_file checks the file type and size itself.
            let item = self.read_file(rel).and_then(|t| Item::from_ics(&t, rel, &self.tz))?;
            // Without an mtime, or with a recent one, the entry never counts as fresh.
            const RACY: Duration = Duration::from_secs(3);
            let settled = mtime.is_some_and(|m| m.elapsed().is_ok_and(|age| age >= RACY));
            let len = if settled { meta.len() } else { u64::MAX };
            cache.insert(rel.to_owned(), (mtime.unwrap_or(SystemTime::UNIX_EPOCH), len, item));
        }
        Ok(&cache[rel].2)
    }

    fn read_file(&self, rel: &str) -> std::result::Result<String, String> {
        read_file(&self.data, rel)
    }

    fn write_item(&self, item: &Item) -> Result<()> {
        write_private(&self.data.join(item.rel_path()), item.to_ics(&self.tz).as_bytes())
    }

    fn remove_file(&self, rel: &str) -> Result<()> {
        let path = self.data.join(rel);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(VaultError::Io(path, e)),
            _ => Ok(()),
        }
    }
}

/// Reads a file without following symlinks and with a size cap.
fn read_file(data: &Path, rel: &str) -> std::result::Result<String, String> {
    let path = data.join(rel);
    let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() {
        return Err(t!("vault.notRegularFile"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(t!("vault.tooLarge", kib = MAX_FILE_BYTES / 1024));
    }
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| t!("vault.notUtf8"))
}

/// An item as the folder has it. Which calendars an event is released for is no
/// file's to say: that stays as approved.
fn from_folder(item: &Item, before: Option<&Item>) -> Item {
    let mut item = item.clone();
    if let Item::Event(e) = &mut item {
        e.keep_released(before.and_then(|b| if let Item::Event(b) = b { Some(b) } else { None }));
    }
    item
}

fn a_released(e: &mut Event, released: &[(Account, String)]) {
    e.released = released.to_vec();
    e.normalize_released();
}

/// A block whose time was changed by hand stays where it was put.
fn pin_if_moved(before: &Item, after: Item) -> Item {
    match (before, after) {
        (Item::Block(b), Item::Block(mut a)) if (a.start, a.end) != (b.start, b.end) => {
            a.pinned = true;
            Item::Block(a)
        }
        (_, after) => after,
    }
}

/// `data/AGENTS.md` belongs to Kaboome: it tells AI harnesses how the folder
/// works, and it has to follow new features (checklists, reminders, …). Writes
/// the current text and remembers its hash, so a later version can tell its own
/// earlier text from edits made by someone else.
fn write_agents_md(db: &Connection, data: &Path) -> Result<()> {
    write_private(&data.join("AGENTS.md"), AGENTS_MD.as_bytes())?;
    set_meta(db, "agents_md", &AwsLc.sha256(AGENTS_MD.as_bytes()))
}

/// Brings `data/AGENTS.md` up to date when Kaboome's text changed. A file that
/// is not the text Kaboome wrote last (edited by hand, or from a version before
/// this was tracked) is kept as `.kaboome/AGENTS.md.<time>.bak` first. Own rules
/// for agents belong in `data/skills/`, which Kaboome never touches.
fn refresh_agents_md(db: &Connection, root: &Path) -> Result<()> {
    let data = root.join("data");
    let path = data.join("AGENTS.md");
    let current = std::fs::read(&path).ok();
    if current.as_deref() == Some(AGENTS_MD.as_bytes()) {
        return Ok(());
    }
    if let Some(old) = &current {
        let ours = get_meta(db, "agents_md")?.is_some_and(|h| h.as_slice() == AwsLc.sha256(old).as_slice());
        if !ours {
            let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();
            write_private(&root.join(format!(".kaboome/AGENTS.md.{stamp}.bak")), old)?;
        }
    }
    write_agents_md(db, &data)
}

pub(crate) fn upsert(tx: &rusqlite::Transaction, item: &Item, tz: &TimeZone, hlc: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO snapshot (uid, path, ics, hlc) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(uid) DO UPDATE SET path = excluded.path, ics = excluded.ics, hlc = excluded.hlc",
        params![item.uid(), item.rel_path(), item.to_ics(tz), hlc],
    )?;
    Ok(())
}

fn open_db(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    // Another connection (the sync's, see `Vault::sibling`) may be writing a moment.
    db.busy_timeout(Duration::from_secs(10))?;
    // secure_delete overwrites deleted content instead of leaving it in free pages.
    db.execute_batch(
        "PRAGMA secure_delete = ON;
         PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS snapshot (
             uid TEXT PRIMARY KEY, path TEXT NOT NULL UNIQUE, ics TEXT NOT NULL, hlc TEXT NOT NULL);
         -- Files in data/ still to be written or removed, and what they said until then
         -- (`NULL`: there was none). See vault/files.rs.
         CREATE TABLE IF NOT EXISTS unwritten (path TEXT PRIMARY KEY, was TEXT);
         -- Last state known to be at Google, per item: the base for three-way merges.
         -- A difference between snapshot and base is what still has to be pushed.
         CREATE TABLE IF NOT EXISTS remote (
             uid TEXT PRIMARY KEY, calendar TEXT NOT NULL, event_id TEXT NOT NULL,
             etag TEXT NOT NULL, path TEXT, ics TEXT, hlc TEXT NOT NULL);
         -- Records that were once written over a damaged one (see `Over` in sync.rs).
         CREATE TABLE IF NOT EXISTS written_over (
             uid TEXT PRIMARY KEY REFERENCES remote (uid) ON DELETE CASCADE,
             damage TEXT NOT NULL, path TEXT, ics TEXT, hlc TEXT, unsent INTEGER NOT NULL);
         -- What such a record contains from before each of its damages (see sync/damages.rs).
         CREATE TABLE IF NOT EXISTS contained (
             uid TEXT NOT NULL REFERENCES remote (uid) ON DELETE CASCADE, n INTEGER NOT NULL,
             damage TEXT NOT NULL, stretch TEXT NOT NULL, path TEXT, ics TEXT, hlc TEXT,
             PRIMARY KEY (uid, n));
         CREATE TABLE IF NOT EXISTS forks (
             uid TEXT NOT NULL REFERENCES remote (uid) ON DELETE CASCADE, stretch TEXT NOT NULL,
             went_on_from TEXT NOT NULL, path TEXT NOT NULL, ics TEXT NOT NULL, hlc TEXT NOT NULL,
             PRIMARY KEY (uid, stretch));
         -- Parts of sent invitations changed here and not sent yet, as bits (see sync/invited.rs).
         CREATE TABLE IF NOT EXISTS invite_edits (
             uid TEXT PRIMARY KEY REFERENCES remote (uid) ON DELETE CASCADE, parts INTEGER NOT NULL);
         -- When an item was last moved to another calendar (see `Moved` in sync.rs). Not tied
         -- to `remote`: that row goes for a moment while the record moves.
         CREATE TABLE IF NOT EXISTS moved (
             uid TEXT NOT NULL, calendar TEXT NOT NULL, at TEXT NOT NULL, seen TEXT,
             PRIMARY KEY (uid, calendar));
         -- Where an edit brought a deleted record back (see `Place` in sync.rs).
         CREATE TABLE IF NOT EXISTS brought_back (
             uid TEXT NOT NULL, calendar TEXT NOT NULL, PRIMARY KEY (uid, calendar));
         -- Events Kaboome owns in primary calendars (blockers, plaintext copies).
         CREATE TABLE IF NOT EXISTS owned (
             calendar TEXT NOT NULL, event_id TEXT NOT NULL, etag TEXT NOT NULL, fingerprint TEXT NOT NULL,
             PRIMARY KEY (calendar, event_id));
         CREATE TABLE IF NOT EXISTS sync_tokens (calendar TEXT PRIMARY KEY, token TEXT NOT NULL);
         -- Address books of the providers (opt-in per account), for suggestions only.
         -- Never synced, never written to a calendar.
         CREATE TABLE IF NOT EXISTS contacts (
             account TEXT NOT NULL, email TEXT NOT NULL, name TEXT NOT NULL,
             PRIMARY KEY (account, email));
         -- Members of the user's groups, from their member records (see sync.rs).
         CREATE TABLE IF NOT EXISTS members (
             account TEXT NOT NULL, tag TEXT NOT NULL, event_id TEXT NOT NULL,
             email TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (account, tag));
         -- This person's answers to group events others host.
         CREATE TABLE IF NOT EXISTS rsvp (uid TEXT PRIMARY KEY, status TEXT NOT NULL);
         -- What guests of group events this person hosts would change (see suggest.rs).
         CREATE TABLE IF NOT EXISTS suggestions (
             account TEXT NOT NULL, event_id TEXT NOT NULL, etag TEXT NOT NULL, uid TEXT NOT NULL,
             tag TEXT NOT NULL, edit BLOB NOT NULL, offered INTEGER NOT NULL, PRIMARY KEY (account, event_id));",
    )?;
    restrict_permissions(path)?;
    Ok(db)
}

pub(crate) fn get_meta(db: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    use rusqlite::OptionalExtension;
    Ok(db.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0)).optional()?)
}

pub(crate) fn set_meta(db: &Connection, key: &str, value: &[u8]) -> Result<()> {
    db.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub(crate) fn parse_hlc(s: &str) -> (u64, u32) {
    let mut parts = s.split('.');
    let ms = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let ctr = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (ms, ctr)
}

/// Key in `meta`: `settings::Shared`.
const SHARED_SETTINGS: &str = "settings.shared";

/// The settings in effect: this device's, with those shared by all devices on top.
fn load_settings(db: &Connection) -> Result<Settings> {
    let mut s = load_own_settings(db)?;
    load_shared(db)?.apply(&mut s);
    Ok(s)
}

fn load_own_settings(db: &Connection) -> Result<Settings> {
    let raw: Vec<u8> = db.query_row("SELECT value FROM meta WHERE key = 'settings'", [], |r| r.get(0))?;
    ciborium::from_reader(raw.as_slice()).map_err(|e| VaultError::Invalid(t!("vault.settings", error = e)))
}

fn load_shared(db: &Connection) -> Result<Shared> {
    match get_meta(db, SHARED_SETTINGS)? {
        Some(raw) => {
            ciborium::from_reader(raw.as_slice()).map_err(|e| VaultError::Invalid(t!("vault.settings", error = e)))
        }
        None => Ok(Shared::default()),
    }
}

fn save_settings(db: &Connection, s: &Settings) -> Result<()> {
    let mut buf = Vec::new();
    ciborium::into_writer(s, &mut buf).map_err(|e| VaultError::Invalid(e.to_string()))?;
    db.execute(
        "INSERT INTO meta (key, value) VALUES ('settings', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![buf],
    )?;
    Ok(())
}

pub(crate) fn create_private_dir(path: &Path) -> Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    io(path, b.create(path))
}

fn restrict_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        io(path, fs::set_permissions(path, fs::Permissions::from_mode(0o600)))?;
    }
    Ok(())
}

/// Atomic write (temp file + rename) with 0600 permissions. The rename replaces a
/// symlink at the target instead of writing through it. Another process may write the
/// same file meanwhile, so every write has a temp file of its own.
pub(crate) fn write_private(path: &Path, content: &[u8]) -> Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().expect("path has a directory");
    create_private_dir(dir)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let (tmp, mut f) = loop {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("{TEMP_PREFIX}{}-{n}.tmp", std::process::id()));
        match opts.open(&tmp) {
            // Left by an earlier process with the same number.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            f => break (tmp.clone(), io(&tmp, f)?),
        }
    };
    let written = f.write_all(content).and_then(|()| f.sync_all());
    drop(f);
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    io(&tmp, written)?;
    files::step()?;
    let moved = fs::rename(&tmp, path);
    if moved.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    io(path, moved)
}

const TEMP_PREFIX: &str = ".kaboome-";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Account, Task, Transp};
    use jiff::SignedDuration;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let mut b = [0u8; 8];
            crate::crypto::AwsLc.random(&mut b).unwrap();
            let p = std::env::temp_dir().join(format!("kaboome-test-{name}-{}", data_encoding::HEXLOWER.encode(&b)));
            TempDir(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn task(uid: &str) -> Item {
        Item::Task(Task {
            uid: uid.into(),
            account: Account::PRIVATE,
            summary: "Taxes".into(),
            description: String::new(),
            priority: 3,
            duration: SignedDuration::from_hours(2),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: None,
            due: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        })
    }

    /// One calendar, one binding: however the user came to it, and whatever the login.
    #[test]
    fn a_calendar_has_the_same_binding_on_every_device() {
        let bound = |provider: Provider, email: &str, chosen: Option<&str>| {
            let dir = TempDir::new("binding");
            let v = Vault::init(&dir.0).unwrap();
            let work = Account::WORK;
            v.update_account(work, Some("Work"), Some(provider)).unwrap();
            v.set_meta("login.email.work", email.as_bytes()).unwrap();
            if let Some(c) = chosen {
                v.set_meta("login.calendar.work", c.as_bytes()).unwrap();
            }
            assert_eq!(v.calendar_binding(work).unwrap(), None, "not signed in");
            write_private(&v.token_path(work), b"token").unwrap();
            v.calendar_binding(work).unwrap()
        };
        for provider in [Provider::Google, Provider::Outlook] {
            let default = bound(provider, "kim@x.org", None);
            assert!(default.is_some());
            // The default one picked from the list is stored as "primary".
            assert_eq!(bound(provider, "kim@x.org", Some("primary")), default);
            assert_ne!(bound(provider, "kim@x.org", Some("other")), default);
            assert_eq!(bound(provider, "kim@x.org", Some("")), None, "none chosen yet");
        }
        // Google's IDs are unique across logins, Outlook's are not.
        let same = |p| bound(p, "kim@x.org", Some("team")) == bound(p, "lou@x.org", Some("team"));
        assert!(same(Provider::Google) && !same(Provider::Outlook));
    }

    #[test]
    fn sibling_sees_and_makes_changes_of_the_other_connection() {
        let dir = TempDir::new("sibling");
        let mut app = Vault::init(&dir.0).unwrap();
        let mut sync = app.sibling().unwrap();
        // Cached snapshot first, so a stale cache would show.
        assert!(sync.snapshot_shared().unwrap().is_empty());
        app.save_user_item(&task("from-app"), false).unwrap();
        assert!(sync.snapshot_shared().unwrap().contains_key("from-app"));
        let mut other = task("from-sync");
        if let Item::Task(t) = &mut other {
            t.summary = "Synced".into();
        }
        sync.put_synced(&other, &sync.tick().unwrap()).unwrap();
        assert!(app.snapshot_shared().unwrap().contains_key("from-sync"));
        assert!(app.review().unwrap().is_empty(), "file and snapshot written together");
    }

    /// Everything pending, as a review shows it.
    fn shown(v: &Vault) -> Vec<Shown> {
        v.review().unwrap().iter().map(|c| c.shown(v.tz())).collect()
    }

    fn titled(uid: &str, title: &str) -> Item {
        let mut item = task(uid);
        if let Item::Task(t) = &mut item {
            t.summary = title.into();
        }
        item
    }

    #[test]
    fn a_decision_counts_only_for_what_was_shown() {
        let dir = TempDir::new("shown");
        let mut v = Vault::init(&dir.0).unwrap();
        v.save_user_item(&titled("t1", "Before"), false).unwrap();
        v.propose_update(&titled("t1", "Shown")).unwrap();
        v.propose(&titled("t2", "Also shown")).unwrap();
        let seen = shown(&v);
        assert_eq!(seen, shown(&v), "stable while nothing changes");

        // Edited after it was shown: neither it nor the one approved along with it.
        v.propose_update(&titled("t1", "Slipped in")).unwrap();
        assert!(v.approve_shown(&seen, false).is_err());
        assert!(v.reject_shown(&seen).is_err());
        assert_eq!(v.snapshot().unwrap()["t1"].summary(), "Before");
        assert!(!v.snapshot().unwrap().contains_key("t2"));
        assert_eq!(v.review().unwrap().len(), 2, "both still wait");

        // Shown again, it can be decided, once.
        let seen = shown(&v);
        assert_eq!(v.approve_shown(&seen, false).unwrap(), ["t1", "t2"]);
        assert_eq!(v.snapshot().unwrap()["t1"].summary(), "Slipped in");
        assert!(v.approve_shown(&seen, false).is_err());
    }

    #[test]
    fn a_decision_notices_a_new_start_and_a_deletion() {
        let dir = TempDir::new("shown-base");
        let mut v = Vault::init(&dir.0).unwrap();
        v.save_user_item(&titled("t1", "A"), false).unwrap();
        v.propose_update(&titled("t1", "B")).unwrap();
        let seen = shown(&v);
        // The same result, but instead of a deletion of something else.
        v.propose_delete("t1").unwrap();
        assert!(v.approve_shown(&seen, false).is_err());
        assert!(v.snapshot().unwrap().contains_key("t1"));
        let seen = shown(&v);
        assert_eq!(v.reject_shown(&seen).unwrap(), ["t1"]);
        assert!(v.review().unwrap().is_empty());
    }

    #[test]
    fn plain_text_still_needs_its_own_yes() {
        let dir = TempDir::new("shown-plain");
        let mut v = Vault::init(&dir.0).unwrap();
        let mut open = task("open");
        if let Item::Task(t) = &mut open {
            t.encrypt = false;
        }
        v.propose(&open).unwrap();
        v.propose(&titled("closed", "Closed")).unwrap();
        let seen = shown(&v);
        assert!(v.approve_shown(&seen, false).is_err());
        assert!(v.snapshot().unwrap().is_empty(), "nothing, also not the harmless one");
        assert_eq!(v.approve_shown(&seen, true).unwrap().len(), 2);
    }

    #[test]
    fn gate_is_reentrant_and_keeps_siblings_out() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = TempDir::new("gate");
        let app = Vault::init(&dir.0).unwrap();
        let sync = app.sibling().unwrap();
        let outer = app.exclusive();
        let inner = app.exclusive();
        drop(inner);
        let entered = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&entered);
        let t = std::thread::spawn(move || {
            let _g = sync.exclusive();
            flag.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!entered.load(Ordering::SeqCst), "still held after the inner guard went");
        drop(outer);
        t.join().unwrap();
        assert!(entered.load(Ordering::SeqCst));
    }

    #[test]
    fn agents_md_follows_kaboome_and_keeps_edits_as_backup() {
        let dir = TempDir::new("agents");
        let v = Vault::init(&dir.0).unwrap();
        let path = dir.0.join("data/AGENTS.md");
        let backups = || {
            std::fs::read_dir(dir.0.join(".kaboome"))
                .unwrap()
                .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("AGENTS.md."))
                .count()
        };
        // Kaboome's own older text: replaced without a backup.
        std::fs::write(&path, "old text from an earlier version").unwrap();
        set_meta(&v.db, "agents_md", &AwsLc.sha256(b"old text from an earlier version")).unwrap();
        drop(v);
        let v = Vault::open(&dir.0).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), AGENTS_MD);
        assert_eq!(backups(), 0);
        // Edited by hand: replaced, the edit is kept as a backup.
        std::fs::write(&path, "my own rules").unwrap();
        drop(v);
        let v = Vault::open(&dir.0).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), AGENTS_MD);
        assert_eq!(backups(), 1);
        drop(v);
        Vault::open(&dir.0).unwrap();
        assert_eq!(backups(), 1, "nothing to do when it is current");
    }

    #[test]
    fn edits_wait_for_approval() {
        let dir = TempDir::new("approve");
        let mut v = Vault::init(&dir.0).unwrap();
        v.propose(&task("t1")).unwrap();

        let changes = v.review().unwrap();
        assert!(matches!(changes.as_slice(), [Change::Added(_)]));
        assert!(v.snapshot().unwrap().is_empty(), "nothing is taken over automatically");

        v.approve(&["t1".into()], false).unwrap();
        assert!(v.review().unwrap().is_empty());
        assert_eq!(v.snapshot().unwrap().len(), 1);

        // Edit by a harness, then reject: the file goes back to the snapshot.
        let path = dir.0.join("data/tasks/t1.ics");
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&path, original.replace("PRIORITY:3", "PRIORITY:1")).unwrap();
        assert!(matches!(v.review().unwrap().as_slice(), [Change::Modified { .. }]));
        v.reject(&["t1".into()]).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        // Deletion is a change too.
        fs::remove_file(&path).unwrap();
        assert!(matches!(v.review().unwrap().as_slice(), [Change::Deleted(_)]));
        v.reject(&["t1".into()]).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn cached_snapshot_sees_writes_from_another_connection() {
        let dir = TempDir::new("cache");
        let mut a = Vault::init(&dir.0).unwrap();
        assert!(a.snapshot_shared().unwrap().is_empty());
        assert!(a.review().unwrap().is_empty());
        // Another process (e.g. the CLI) approves a task.
        let mut b = Vault::open(&dir.0).unwrap();
        b.propose(&task("t1")).unwrap();
        b.approve(&["t1".into()], false).unwrap();
        assert_eq!(a.snapshot_shared().unwrap().len(), 1);
        assert!(a.review().unwrap().is_empty());
        // And this connection's own writes count as well.
        a.delete_user_item("t1").unwrap();
        assert!(a.snapshot_shared().unwrap().is_empty());
    }

    #[test]
    fn moving_an_event_between_accounts_is_a_modification() {
        use crate::model::{Event, Origin};
        let dir = TempDir::new("move");
        let mut v = Vault::init(&dir.0).unwrap();
        let ev = Item::Event(Event {
            uid: "e1".into(),
            account: Account::PRIVATE,
            origin: Origin::Local,
            summary: "Doctor".into(),
            location: String::new(),
            description: String::new(),
            start: "2026-11-02T09:00:00Z".parse().unwrap(),
            end: "2026-11-02T10:00:00Z".parse().unwrap(),
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: vec![],
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            ticks: vec![],
            done: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        });
        v.propose(&ev).unwrap();
        v.approve(&["e1".into()], false).unwrap();
        fs::create_dir_all(dir.0.join("data/calendars/work")).unwrap();
        fs::rename(dir.0.join("data/calendars/private/e1.ics"), dir.0.join("data/calendars/work/e1.ics")).unwrap();
        let changes = v.review().unwrap();
        assert!(matches!(changes.as_slice(), [Change::Modified { .. }]), "{changes:?}");
        v.approve(&["e1".into()], false).unwrap();
        assert!(v.review().unwrap().is_empty());
    }

    #[test]
    fn app_edits_apply_directly_but_never_over_unreviewed_folder_edits() {
        let dir = TempDir::new("user");
        let mut v = Vault::init(&dir.0).unwrap();
        v.save_user_item(&task("t1"), false).unwrap();
        assert!(v.review().unwrap().is_empty());
        assert_eq!(v.snapshot().unwrap().len(), 1);

        let path = dir.0.join("data/tasks/t1.ics");
        fs::write(&path, fs::read_to_string(&path).unwrap().replace("PRIORITY:3", "PRIORITY:1")).unwrap();
        assert!(v.save_user_item(&task("t1"), false).is_err(), "a harness edit must not be silently overwritten");
        assert!(v.delete_user_item("t1").is_err());
        v.reject(&["t1".into()]).unwrap();
        v.delete_user_item("t1").unwrap();
        assert!(v.snapshot().unwrap().is_empty() && !path.exists());
    }

    #[test]
    fn plaintext_needs_explicit_consent() {
        let dir = TempDir::new("plain");
        let mut v = Vault::init(&dir.0).unwrap();
        let Item::Task(mut t) = task("t1") else { unreachable!() };
        t.encrypt = false;
        v.propose(&Item::Task(t)).unwrap();
        assert!(v.review().unwrap()[0].exposes_plaintext());
        assert!(v.approve(&["t1".into()], false).is_err());
        assert!(v.approve(&["t1".into()], true).is_ok());
    }

    #[test]
    fn invalid_and_symlinked_files_cannot_be_approved() {
        let dir = TempDir::new("invalid");
        let mut v = Vault::init(&dir.0).unwrap();
        fs::write(dir.0.join("data/tasks/broken.ics"), "BEGIN:VTODO\nUID:broken\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", dir.0.join("data/tasks/link.ics")).unwrap();

        let changes = v.review().unwrap();
        assert!(changes.iter().all(|c| matches!(c, Change::Invalid { .. })), "{changes:?}");
        assert!(v.approve(&["tasks/broken.ics".into()], false).is_err());
        v.reject(&changes.iter().map(|c| c.key().to_owned()).collect::<Vec<_>>()).unwrap();
        assert!(v.review().unwrap().is_empty());
        assert!(Path::new("/etc/hosts").exists(), "symlink target stays untouched");
    }

    #[test]
    fn moved_blocks_get_pinned_and_plan_respects_pending_edits() {
        let dir = TempDir::new("blocks");
        let mut v = Vault::init(&dir.0).unwrap();
        let block = Block {
            uid: "b1".into(),
            task_uid: Some("t1".into()),
            account: Account::PRIVATE,
            summary: "Taxes".into(),
            start: "2026-11-02T09:00:00Z".parse().unwrap(),
            end: "2026-11-02T10:00:00Z".parse().unwrap(),
            transp: Transp::Free,
            pinned: false,
            status: crate::model::BlockStatus::Planned,
        };
        v.apply_plan(std::slice::from_ref(&block)).unwrap();
        assert!(v.review().unwrap().is_empty(), "app changes are not pending changes");

        let path = dir.0.join("data/blocks/b1.ics");
        let text = fs::read_to_string(&path).unwrap().replace("20261102T090000Z", "20261102T080000Z");
        fs::write(&path, &text).unwrap();

        // The scheduler wants to drop the block, but it has unreviewed edits.
        assert_eq!(v.apply_plan(&[]).unwrap(), vec!["b1".to_string()]);
        assert!(path.exists());

        v.approve(&["b1".into()], false).unwrap();
        let Item::Block(b) = &v.snapshot().unwrap()["b1"] else { panic!() };
        assert!(b.pinned);
    }

    /// A file with a mistake in it is the user's edit as well: whatever the app does
    /// with the item, the file stays until the user corrects or rejects it.
    #[test]
    fn a_folder_edit_with_a_mistake_is_not_overwritten() {
        let dir = TempDir::new("mistake");
        let mut v = Vault::init(&dir.0).unwrap();
        let now: jiff::Timestamp = "2026-11-02T08:00:00Z".parse().unwrap();
        let mut planned = task("t1");
        let Item::Task(t) = &mut planned else { unreachable!() };
        t.day = Some("2026-11-03".parse().unwrap());
        v.save_user_item(&planned, false).unwrap();
        v.replan(now).unwrap();
        let block = v.snapshot().unwrap().into_values().find(|i| i.kind() == Kind::Block).expect("a block");
        let t1 = v.snapshot().unwrap().remove("t1").unwrap();
        let broken = |item: &Item| {
            let path = dir.0.join("data").join(item.rel_path());
            let text = std::fs::read_to_string(&path).unwrap().replace("END:V", "EDN:V");
            std::fs::write(&path, &text).unwrap();
            (path, text)
        };
        let files = [broken(&t1), broken(&block)];
        let untouched = |v: &Vault, what: &str| {
            for (path, text) in &files {
                assert_eq!(&std::fs::read_to_string(path).unwrap_or_default(), text, "{what}");
            }
            assert_eq!(v.review().unwrap().iter().filter(|c| matches!(c, Change::Invalid { .. })).count(), 2, "{what}");
        };
        untouched(&v, "to begin with");
        let mut renamed = planned.clone();
        let Item::Task(t) = &mut renamed else { unreachable!() };
        t.summary = "Renamed in the app".into();
        assert!(v.save_user_item(&renamed, false).is_err());
        untouched(&v, "saved in the app");
        assert!(v.delete_user_item("t1").is_err());
        untouched(&v, "deleted in the app");
        v.replan(now + SignedDuration::from_hours(30)).unwrap();
        untouched(&v, "planned again");
        assert_eq!(v.apply_plan(&[]).unwrap(), [block.uid()]);
        untouched(&v, "the plan no longer has the block");
        // Rejected: the app's version is back and can be changed again.
        let keys: Vec<String> = v.review().unwrap().iter().map(|c| c.key().to_owned()).collect();
        v.reject(&keys).unwrap();
        v.save_user_item(&renamed, false).unwrap();
        assert!(v.review().unwrap().is_empty());
    }

    #[test]
    fn accounts_can_be_added_and_removed_without_losing_items() {
        use crate::accounts::Provider;
        let dir = TempDir::new("accounts");
        let mut v = Vault::init(&dir.0).unwrap();
        assert!(dir.0.join("data/calendars/private").is_dir());
        let acme = v.add_account("ACME", Provider::Outlook).unwrap();
        assert!(dir.0.join("data/calendars/acme").is_dir());
        let Item::Task(mut t) = task("t1") else { unreachable!() };
        t.account = acme;
        v.save_user_item(&Item::Task(t), false).unwrap();
        assert!(v.remove_account(Account::PRIVATE).is_err(), "private is required");
        v.remove_account(acme).unwrap();
        let Item::Task(t) = &v.snapshot().unwrap()["t1"] else { panic!() };
        assert_eq!(t.account, Account::PRIVATE, "own items move to private");
        assert!(v.review().unwrap().is_empty());
        let ids: Vec<Account> = v.accounts().unwrap().into_iter().map(|a| a.id).collect();
        assert_eq!(ids, [Account::PRIVATE]);
        assert_ne!(v.add_account("ACME", Provider::Google).unwrap(), acme, "IDs are not reused");
    }
}
