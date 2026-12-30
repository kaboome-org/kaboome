//! One-time migration of a folder from the German layout of older versions
//! (`calendars/privat`, `calendars/beruflich`, native UIDs `privat-<id>`) to the
//! English one with dynamic accounts (`calendars/private`, `calendars/work`,
//! `private-<id>`).
//!
//! Lossless and restartable:
//! 1. `state.db` is copied to `state.db.bak-v1` first.
//! 2. Files move one by one (write new, then delete old). A file with
//!    unreviewed edits is moved as it is (only its UID line changes for native
//!    events), so the edit stays pending; untouched files are rewritten canonically.
//!    After a crash, the files still in the old folder are moved on the next start.
//! 3. The database (snapshot, sync bookkeeping, logins) is rewritten in one
//!    transaction that also sets the layout version.
//!
//! Blockers and mirrors at the providers get new IDs (they are derived from
//! the account id) and are replaced on the next sync.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use jiff::tz::TimeZone;
use rusqlite::{Connection, params};

use crate::accounts::{AccountInfo, AccountList, Provider};
use crate::model::{Account, Item, file_stem, legacy_native_rest, modern_path};
use crate::vault::{VaultError, create_private_dir, get_meta, set_meta, write_private};

type Result<T> = std::result::Result<T, VaultError>;

const LEGACY: [(&str, Account); 2] = [("privat", Account::PRIVATE), ("beruflich", Account::WORK)];

fn io<T>(path: &Path, r: std::io::Result<T>) -> Result<T> {
    r.map_err(|e| VaultError::Io(path.to_owned(), e))
}

/// `privat-x` → `private-x` (native events); other UIDs stay.
fn modern_uid(uid: &str) -> String {
    for (old, new) in LEGACY {
        if let Some(rest) = uid.strip_prefix(old).and_then(|r| r.strip_prefix('-')) {
            return format!("{new}-{rest}");
        }
    }
    uid.to_owned()
}

/// Calendar keys in `remote`, `owned`, `sync_tokens`.
fn modern_key(key: &str) -> String {
    match key.split_once('/') {
        Some((a, rest)) if Account::legacy(a).is_some() => format!("{}/{rest}", Account::legacy(a).unwrap()),
        Some(("mirror", a)) if Account::legacy(a).is_some() => format!("mirror/{}", Account::legacy(a).unwrap()),
        _ => key.to_owned(),
    }
}

/// Per-device login bookkeeping: `google.email.privat` → `login.email.private`
/// (the keys are no longer Google-specific), `google.data_calendar` →
/// `login.data_calendar`.
fn modern_meta_key(key: &str) -> Option<String> {
    if key == "google.data_calendar" {
        return Some("login.data_calendar".into());
    }
    let rest = key.strip_prefix("google.")?;
    let (head, last) = rest.rsplit_once('.')?;
    if !["email", "calendar", "calendar_name"].contains(&head) {
        return None;
    }
    let a = Account::legacy(last).or_else(|| Account::new(last))?;
    Some(format!("login.{head}.{a}"))
}

/// The UID in a file's text (unfolded), without parsing the rest.
fn uid_in(text: &str) -> Option<String> {
    let unfolded = text.replace("\r\n ", "").replace("\n ", "").replace("\r\n\t", "").replace("\n\t", "");
    unfolded.lines().find_map(|l| l.strip_prefix("UID:")).map(|u| u.trim().to_owned())
}

/// The snapshot item as it reads after the migration.
fn modern_item(text: &str, path: &str, tz: &TimeZone) -> Result<Item> {
    let item = Item::from_ics(text, path, tz)
        .map_err(|e| VaultError::Invalid(t!("vault.snapshotBroken", path = path, error = e)))?;
    Ok(item.modernize())
}

pub(crate) fn english_layout(root: &Path, db: &mut Connection, tz: &TimeZone) -> Result<()> {
    let state = root.join(".kaboome");
    let data = root.join("data");

    // 1. Backup.
    let backup = state.join("state.db.bak-v1");
    if !backup.exists() {
        db.execute("VACUUM INTO ?1", params![backup.to_string_lossy()])?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            io(&backup, fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)))?;
        }
    }

    // The snapshot as it was, by old path: decides which files are untouched.
    let mut old_snapshot: HashMap<String, (String, String, String)> = HashMap::new(); // path -> (uid, ics, hlc)
    {
        let mut stmt = db.prepare("SELECT uid, path, ics, hlc FROM snapshot")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?;
        for row in rows {
            let (uid, path, ics, hlc) = row?;
            old_snapshot.insert(path, (uid, ics, hlc));
        }
    }

    // 2. Files.
    let mut moved = Vec::new();
    for (old_name, account) in LEGACY {
        let old_dir = data.join("calendars").join(old_name);
        let entries = match fs::read_dir(&old_dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(VaultError::Io(old_dir, e)),
        };
        let new_dir = data.join("calendars").join(account.as_str());
        create_private_dir(&new_dir)?;
        for entry in entries {
            let entry = io(&old_dir, entry)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let src = entry.path();
            let meta = io(&src, fs::symlink_metadata(&src))?;
            if !meta.file_type().is_file() || !name.ends_with(".ics") || name.starts_with('.') {
                // Not an item (temp file, symlink, folder …): moved as it is.
                let dst = new_dir.join(&name);
                if !dst.exists() {
                    io(&src, fs::rename(&src, &dst))?;
                }
                continue;
            }
            let text = io(&src, fs::read_to_string(&src))?;
            let old_rel = format!("calendars/{old_name}/{name}");
            let untouched = old_snapshot.get(&old_rel).and_then(|(_, ics, _)| {
                let snap = Item::from_ics(ics, &old_rel, tz).ok()?;
                let file = Item::from_ics(&text, &old_rel, tz).ok()?;
                (snap == file).then_some(snap)
            });
            let (dst_name, content) = match untouched {
                // Canonical rewrite under the new name.
                Some(item) => {
                    let item = item.modernize();
                    let rel = item.rel_path();
                    (rel.rsplit_once('/').map(|(_, f)| f.to_owned()).unwrap_or(name.clone()), item.to_ics(tz))
                }
                // Unreviewed edit (or invalid file): keep the text, only the native UID changes.
                None => match uid_in(&text) {
                    Some(uid) if legacy_native_rest(&uid).is_some() => {
                        let new_uid = modern_uid(&uid);
                        let content = text.replacen(&format!("UID:{uid}"), &format!("UID:{new_uid}"), 1);
                        // A folded UID line is left alone (the review then shows it).
                        let renamed = if content != text && name == format!("{}.ics", file_stem(&uid)) {
                            format!("{}.ics", file_stem(&new_uid))
                        } else {
                            name.clone()
                        };
                        (renamed, content)
                    }
                    _ => (name.clone(), text),
                },
            };
            write_unsynced(&new_dir.join(&dst_name), content.as_bytes())?;
            moved.push(src);
        }
    }
    // One flush for all new files instead of one per file (15 000 fsyncs take a
    // minute on macOS). Only then are the old files deleted: until here every
    // item exists in the old place, and a restart simply moves it again.
    flush_all(&data)?;
    for src in &moved {
        io(src, fs::remove_file(src))?;
    }
    for (old_name, _) in LEGACY {
        let _ = fs::remove_dir(data.join("calendars").join(old_name));
    }

    // The harness notes name the folders; only those lines change.
    let agents = data.join("AGENTS.md");
    if let Ok(text) = fs::read_to_string(&agents) {
        let new = text
            .replace(
                "| `calendars/privat/<uid>.ics`, `calendars/beruflich/<uid>.ics` | `VEVENT`: Termine. Der Ordner bestimmt den Account |",
                "| `calendars/<kalender>/<uid>.ics` | `VEVENT`: Termine. Der Ordner bestimmt den Kalender (`private`, `work`, …; nur bestehende Ordner verwenden) |",
            )
            .replace(
                "| `X-KABOOME-ACCOUNT` | `privat` oder `beruflich` |",
                "| `X-KABOOME-ACCOUNT` | Kalender-ID, z. B. `private` oder `work` (wie die Ordner unter `calendars/`) |",
            );
        if new != text {
            write_private(&agents, new.as_bytes())?;
        }
    }

    // Login files of the Google backend: dev-token-privat → dev-token-private.
    for (old_name, account) in LEGACY {
        let old = state.join(format!("dev-token-{old_name}"));
        let new = state.join(format!("dev-token-{account}"));
        if old.exists() && !new.exists() {
            io(&old, fs::rename(&old, &new))?;
        }
    }

    // 3. Database.
    let tx = db.transaction()?;
    let rows: Vec<(String, String, String, String)> = {
        let mut stmt = tx.prepare("SELECT uid, path, ics, hlc FROM snapshot")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    tx.execute("DELETE FROM snapshot", [])?;
    for (_, path, ics, hlc) in &rows {
        let item = modern_item(ics, path, tz)?;
        tx.execute(
            "INSERT INTO snapshot (uid, path, ics, hlc) VALUES (?1, ?2, ?3, ?4)",
            params![item.uid(), item.rel_path(), item.to_ics(tz), hlc],
        )?;
    }

    type RemoteRow = (String, String, String, String, Option<String>, Option<String>, String);
    let remote: Vec<RemoteRow> = {
        let mut stmt = tx.prepare("SELECT uid, calendar, event_id, etag, path, ics, hlc FROM remote")?;
        let rows =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    tx.execute("DELETE FROM remote", [])?;
    for (uid, cal, event_id, etag, path, ics, hlc) in remote {
        let (path, ics) = match (path, ics) {
            (Some(p), Some(i)) => {
                let item = modern_item(&i, &p, tz)?;
                (Some(item.rel_path()), Some(item.to_ics(tz)))
            }
            (p, i) => (p.map(|p| modern_path(&p).into_owned()), i),
        };
        tx.execute(
            "INSERT INTO remote (uid, calendar, event_id, etag, path, ics, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![modern_uid(&uid), modern_key(&cal), event_id, etag, path, ics, hlc],
        )?;
    }

    for table in ["owned", "sync_tokens"] {
        let keys: Vec<String> = {
            let mut stmt = tx.prepare(&format!("SELECT DISTINCT calendar FROM {table}"))?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for key in keys {
            let new = modern_key(&key);
            if new != key {
                tx.execute(
                    &format!("UPDATE OR REPLACE {table} SET calendar = ?1 WHERE calendar = ?2"),
                    params![new, key],
                )?;
            }
        }
    }

    let meta: Vec<(String, Vec<u8>)> = {
        let mut stmt = tx.prepare("SELECT key, value FROM meta")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let mut work_in_use = rows.iter().any(|(_, path, ..)| path.starts_with("calendars/beruflich/"));
    for (key, value) in &meta {
        if let Some(new) = modern_meta_key(key) {
            work_in_use |= key.ends_with(".beruflich") && !key.contains("calendar");
            set_meta(&tx, &new, value)?;
            tx.execute("DELETE FROM meta WHERE key = ?1", params![key])?;
        }
    }
    if get_meta(&tx, "accounts")?.is_none() {
        let mut list = AccountList::initial("0");
        if work_in_use || data.join("calendars/work").exists() {
            list.0.insert(
                Account::WORK,
                AccountInfo {
                    id: Account::WORK,
                    name: "Work".into(),
                    provider: Provider::Google,
                    removed: false,
                    group_key: None,
                    member_name: String::new(),
                    hlc: "0".into(),
                },
            );
        }
        let mut buf = Vec::new();
        ciborium::into_writer(&list, &mut buf).map_err(|e| VaultError::Invalid(e.to_string()))?;
        set_meta(&tx, "accounts", &buf)?;
    }
    set_meta(&tx, "layout", b"2")?;
    tx.commit()?;
    Ok(())
}

/// Like `vault::write_private`, without waiting for the disk (see `flush_all`).
fn write_unsynced(path: &Path, content: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let dir = path.parent().expect("path has a directory");
    let tmp = dir.join(format!(".{}.tmp", path.file_name().unwrap().to_string_lossy()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let _ = fs::remove_file(&tmp);
    let mut f = io(&tmp, opts.open(&tmp))?;
    io(&tmp, f.write_all(content))?;
    drop(f);
    io(path, fs::rename(&tmp, path))
}

/// Everything written so far reaches the disk: `sync(2)` for all files, then a
/// full flush of the drive cache through one file (F_FULLFSYNC on macOS).
fn flush_all(data: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("/bin/sync").status();
    }
    let marker = data.join(".kaboome-migrate");
    write_private(&marker, b"")?;
    let _ = fs::remove_file(&marker);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_uids() {
        assert_eq!(modern_uid("privat-abc"), "private-abc");
        assert_eq!(modern_uid("beruflich-x_y"), "work-x_y");
        assert_eq!(modern_uid("1234-5678"), "1234-5678");
        assert_eq!(modern_key("privat/primary"), "private/primary");
        assert_eq!(modern_key("privat/kaboome"), "private/kaboome");
        assert_eq!(modern_key("mirror/beruflich"), "mirror/work");
        assert_eq!(modern_key("work/primary"), "work/primary");
        assert_eq!(modern_meta_key("google.calendar_name.beruflich").as_deref(), Some("login.calendar_name.work"));
        assert_eq!(modern_meta_key("google.data_calendar").as_deref(), Some("login.data_calendar"));
        assert_eq!(modern_meta_key("google"), None);
        assert_eq!(modern_meta_key("sync.schema"), None);
        assert_eq!(uid_in("BEGIN:VEVENT\nUID:privat-a\n b\nEND:VEVENT").as_deref(), Some("privat-ab"));
    }
}
