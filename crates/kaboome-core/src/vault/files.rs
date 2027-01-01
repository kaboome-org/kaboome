//! The database and the files in `data/` say the same, also if the app ends while it saves.
//!
//! What differs between them waits in the review as an edit made in the folder. So a file
//! that is only behind must not stay: approving it would undo what was saved, on all devices.
//! Every change therefore goes into the database first, together with a note of the files still
//! to be written and what they said until then (`unwritten`). Whoever opens the folder next
//! finishes what is noted.

use std::collections::BTreeSet;

use rusqlite::{Transaction, TransactionBehavior, params};

use super::*;

/// Where a save can end, for tests.
#[cfg(test)]
pub(super) mod ends {
    use std::cell::Cell;

    thread_local!(static LEFT: Cell<Option<usize>> = const { Cell::new(None) });

    /// Ends the save at the `n`th step from now (0 = the first).
    pub fn after(n: Option<usize>) {
        LEFT.set(n);
    }

    pub fn step() -> super::Result<()> {
        match LEFT.get() {
            // Once it has ended nothing more is done.
            Some(0) => Err(super::VaultError::Invalid("the app ended".into())),
            Some(n) => {
                LEFT.set(Some(n - 1));
                Ok(())
            }
            None => Ok(()),
        }
    }
}

#[cfg(not(test))]
mod ends {
    pub fn step() -> super::Result<()> {
        Ok(())
    }
}

pub(super) use ends::step;

/// `meta` key: this folder has been looked through for what older versions left.
pub(super) const CHECKED: &str = "files.checked";

impl Vault {
    /// Changes the database with `change`, writes the files of `write` and removes `remove`
    /// (relative paths): all of it, or after a break with the next opening.
    pub(super) fn store(
        &mut self,
        write: &[Item],
        remove: &[String],
        change: impl FnOnce(&Transaction) -> Result<()>,
    ) -> Result<()> {
        let paths: BTreeSet<String> = write.iter().map(Item::rel_path).chain(remove.iter().cloned()).collect();
        let tx = self.db.transaction()?;
        change(&tx)?;
        for path in &paths {
            // Unreadable counts as somebody else's: then it is left for the review.
            let was = match fs::symlink_metadata(self.data.join(path)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                _ => Some(read_file(&self.data, path).unwrap_or_default()),
            };
            tx.execute("INSERT OR REPLACE INTO unwritten (path, was) VALUES (?1, ?2)", params![path, was])?;
        }
        step()?;
        tx.commit()?;
        step()?;
        for path in remove {
            self.remove_file(path)?;
            step()?;
        }
        for item in write {
            self.write_item(item)?;
            step()?;
        }
        for path in &paths {
            self.db.execute("DELETE FROM unwritten WHERE path = ?1", params![path])?;
        }
        Ok(())
    }

    /// Finishes what `store` has noted and not done. A file that says something else than
    /// then was edited since and goes to the review.
    pub(super) fn finish_files(&self) -> Result<()> {
        let left: i64 = self.db.query_row("SELECT count(*) FROM unwritten", [], |r| r.get(0))?;
        if left == 0 {
            return Ok(());
        }
        // Nobody else changes the database meanwhile, also no other process.
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let rows: Vec<(String, Option<String>)> = {
            let mut stmt = tx.prepare("SELECT path, was FROM unwritten")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (path, was) in rows {
            let there = fs::symlink_metadata(self.data.join(&path)).is_ok();
            let behind = match was {
                None => !there,
                Some(was) => there && read_file(&self.data, &path).is_ok_and(|now| now == was),
            };
            if behind {
                let item: Option<String> =
                    tx.query_row("SELECT ics FROM snapshot WHERE path = ?1", params![path], |r| r.get(0)).optional()?;
                match item {
                    Some(ics) => {
                        let item = Item::from_ics(&ics, &path, &self.tz).map_err(VaultError::Invalid)?;
                        self.write_item(&item)?;
                    }
                    None => self.remove_file(&path)?,
                }
                step()?;
            }
            tx.execute("DELETE FROM unwritten WHERE path = ?1", params![path])?;
        }
        Ok(tx.commit()?)
    }

    /// Temp files of writes that broke off. Young ones may belong to another process.
    pub(super) fn remove_old_temp_files(&self) {
        const OLD: Duration = Duration::from_secs(3600);
        let calendars = self.calendar_dirs().unwrap_or_default().into_iter().map(|a| format!("calendars/{a}"));
        for dir in ITEM_DIRS.iter().map(|d| (*d).to_owned()).chain(calendars) {
            for entry in fs::read_dir(self.data.join(dir)).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // The second form is that of versions up to 0.4.0.
                let ours = name.ends_with(".tmp") && name.starts_with(TEMP_PREFIX)
                    || name.ends_with(".ics.tmp") && name.starts_with('.');
                let old = || {
                    let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
                    meta.modified().ok()?.elapsed().ok().filter(|age| *age > OLD)
                };
                if ours && old().is_some() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Once for a folder of a version up to 0.4.0, which noted nothing: files a sync was
    /// about to write when the app ended. Only what cannot well be an edit, the rest goes to the
    /// review as it did. A file that is replaced or removed is kept in `.kaboome/`.
    pub(super) fn finish_files_of_older_versions(&self) -> Result<()> {
        if self.meta(CHECKED)?.is_some() {
            return Ok(());
        }
        for change in self.review()? {
            match change {
                // The file says what was there before the newer version came in, and is older than it.
                Change::Modified { before, .. } => {
                    let (path, uid) = (before.rel_path(), before.uid());
                    let Some((_, hlc)) = self.item_with_clock(uid)? else { continue };
                    let written = fs::metadata(self.data.join(&path)).and_then(|m| m.modified()).ok();
                    let written = written.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
                    if self.says_what_was_synced(uid, &path)?
                        && written.is_some_and(|t| t.as_millis() < u128::from(parse_hlc(&hlc).0))
                    {
                        self.keep_aside(&path)?;
                        self.write_item(&before)?;
                    }
                }
                // Deleted elsewhere: the record is still noted as it was, and the item is gone.
                Change::Added(item) if self.item_with_clock(item.uid())?.is_none() => {
                    let path = item.rel_path();
                    if self.says_what_was_synced(item.uid(), &path)? {
                        self.keep_aside(&path)?;
                        self.remove_file(&path)?;
                    }
                }
                // Came from another device, and the sync had not even noted that it has it.
                Change::Deleted(item) => {
                    let Some((_, hlc)) = self.item_with_clock(item.uid())? else { continue };
                    let noted = self.synced(item.uid())?.is_some();
                    if !noted && !hlc.ends_with(&format!(".{}", self.device)) {
                        self.write_item(&item)?;
                    }
                }
                _ => {}
            }
        }
        self.set_meta(CHECKED, b"1")
    }

    /// The version last known at the provider: path and ICS.
    fn synced(&self, uid: &str) -> Result<Option<(Option<String>, Option<String>)>> {
        let sql = "SELECT path, ics FROM remote WHERE uid = ?1";
        Ok(self.db.query_row(sql, params![uid], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    fn says_what_was_synced(&self, uid: &str, path: &str) -> Result<bool> {
        let Some((Some(there), Some(ics))) = self.synced(uid)? else { return Ok(false) };
        // For whom details are released is no file's to say.
        let read = |text: &str| {
            let mut item = Item::from_ics(text, path, &self.tz).ok()?;
            if let Item::Event(e) = &mut item {
                e.released.clear();
            }
            Some(item)
        };
        let file = self.read_file(path).ok().and_then(|t| read(&t));
        Ok(there == path && file.is_some() && file == read(&ics))
    }

    fn keep_aside(&self, path: &str) -> Result<()> {
        let Ok(text) = self.read_file(path) else { return Ok(()) };
        let name = path.replace('/', "-");
        write_private(&self.state_dir().join("left-behind").join(name), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::AwsLc;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const NOW: &str = "2026-11-02T08:00:00Z";

    fn item(uid: &str, title: &str, account: Account) -> Item {
        let ics = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261104T140000Z\r\n\
             DTEND:20261104T150000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        Item::from_ics(&ics, &format!("calendars/{account}/{uid}.ics"), &TimeZone::UTC).unwrap()
    }

    fn task() -> Item {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Taxes\r\n\
                   X-KABOOME-DURATION:PT3H\r\nX-KABOOME-DAY;VALUE=DATE:20261103\r\nDUE:20261105T160000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        Item::from_ics(ics, "tasks/t.ics", &TimeZone::UTC).unwrap()
    }

    /// A folder with an event "x", an event "w" in another account, and a task to plan.
    fn folder() -> (Folder, Vault) {
        let mut b = [0u8; 8];
        AwsLc.random(&mut b).unwrap();
        let dir = Folder(std::env::temp_dir().join(format!("kaboome-files-{}", data_encoding::HEXLOWER.encode(&b))));
        let mut v = Vault::init(&dir.0).unwrap();
        v.update_account(Account::WORK, Some("Work"), None).unwrap();
        v.save_user_item(&item("x", "Old", Account::PRIVATE), false).unwrap();
        v.save_user_item(&item("w", "Work", Account::WORK), false).unwrap();
        v.save_user_item(&task(), false).unwrap();
        (dir, v)
    }

    /// Everything the database and the files say, and that they agree.
    fn agreed(v: &Vault, case: &str) -> BTreeMap<String, String> {
        assert!(v.review().unwrap().is_empty(), "{case}: {:?}", v.review().unwrap());
        let all = v.snapshot().unwrap();
        let mut files = v.list_files().unwrap();
        for i in all.values() {
            let path = i.rel_path();
            assert_eq!(v.read_file(&path).unwrap(), i.to_ics(&v.tz), "{case}: {path}");
            files.retain(|f| *f != path);
        }
        assert!(files.is_empty(), "{case}: {files:?}");
        let left: i64 = v.db.query_row("SELECT count(*) FROM unwritten", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "{case}");
        all.into_iter().map(|(uid, i)| (uid, format!("{} {}", i.rel_path(), i.to_ics(&v.tz)))).collect()
    }

    type Act = fn(&mut Vault) -> Result<()>;

    fn clock(v: &Vault) -> String {
        v.tick().unwrap()
    }

    const ACTS: &[(&str, Act)] = &[
        ("edit here", |v| v.save_user_item(&item("x", "New", Account::PRIVATE), false)),
        ("new here", |v| v.save_user_item(&item("n", "New", Account::PRIVATE), false)),
        ("deleted here", |v| v.delete_user_item("x")),
        ("edit from a sync", |v| v.put_synced(&item("x", "New", Account::PRIVATE), &clock(v))),
        ("new from a sync", |v| v.put_synced(&item("n", "New", Account::PRIVATE), &clock(v))),
        ("moved by a sync", |v| v.put_synced(&item("x", "New", Account::WORK), &clock(v))),
        ("deleted by a sync", |v| v.remove_synced("x")),
        ("planned", |v| v.replan(NOW.parse().unwrap()).map(drop)),
        ("account removed", |v| v.remove_account(Account::WORK).map(drop)),
    ];

    /// Wherever a save ends, all of it is there after the next opening or nothing, the files say
    /// the same, and nobody is asked to approve anything. Also if finishing it ends as well.
    #[test]
    fn a_save_that_breaks_off_leaves_nothing_for_the_review() {
        for (what, act) in ACTS {
            let (_d, mut v) = folder();
            let before = agreed(&v, what);
            act(&mut v).unwrap();
            let after = agreed(&v, what);
            assert_ne!(before, after, "{what} does something");
            let keys = |m: &BTreeMap<String, String>| m.keys().filter(|k| k.len() < 9).cloned().collect::<Vec<_>>();

            let (mut finished, mut broken) = (false, 0);
            for n in 0.. {
                for again in 0..3 {
                    let case = format!("{what}, ended at step {n}, then at {again}");
                    let (d, mut v) = folder();
                    ends::after(Some(n));
                    finished = act(&mut v).is_ok();
                    drop(v);
                    ends::after(Some(again));
                    drop(Vault::open(&d.0));
                    ends::after(None);
                    let now = agreed(&Vault::open(&d.0).unwrap(), &case);
                    // Blocks get random IDs and clocks differ, so what is compared is which there are.
                    let same = |m: &BTreeMap<String, String>| match *what {
                        "planned" => now.len() == m.len(),
                        _ => keys(&now) == keys(m) && now.get("x") == m.get("x") && now.get("w") == m.get("w"),
                    };
                    assert!(same(&before) || same(&after), "{case}: {now:#?}");
                    broken += usize::from(!finished);
                }
                if finished {
                    break;
                }
            }
            assert!(finished && broken >= 9, "{what}: {broken}");
        }
    }

    /// What somebody has changed in the folder since the break is their edit and is shown.
    #[test]
    fn an_edit_after_the_break_is_not_lost() {
        for (what, act) in ACTS.iter().filter(|(w, _)| *w == "edit from a sync" || *w == "deleted by a sync") {
            let (d, mut v) = folder();
            let path = "calendars/private/x.ics";
            // The database is done, the file not.
            ends::after(Some(1));
            assert!(act(&mut v).is_err());
            ends::after(None);
            drop(v);
            let file = d.0.join("data").join(path);
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains("SUMMARY:Old"), "{what}");
            fs::write(&file, text.replace("SUMMARY:Old", "SUMMARY:Mine")).unwrap();
            let v = Vault::open(&d.0).unwrap();
            let waits = v.review().unwrap();
            assert_eq!(waits.len(), 1, "{what}: {waits:?}");
            assert_eq!(v.current("x").unwrap().unwrap().summary(), "Mine", "{what}");
        }
    }

    /// An edit in the folder that is being approved waits again, or is approved.
    #[test]
    fn approving_that_breaks_off_loses_no_edit() {
        for n in 0.. {
            let (d, mut v) = folder();
            let file = d.0.join("data/calendars/private/x.ics");
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text.replace("SUMMARY:Old", "SUMMARY:Mine")).unwrap();
            ends::after(Some(n));
            let done = v.approve(&["x".into()], false).is_ok();
            ends::after(None);
            drop(v);
            let v = Vault::open(&d.0).unwrap();
            assert_eq!(v.current("x").unwrap().unwrap().summary(), "Mine", "step {n}");
            assert!(v.review().unwrap().len() <= 1);
            if done {
                assert!(v.review().unwrap().is_empty());
                break;
            }
        }
    }

    /// How 0.4.0 left a folder when it ended during a sync: the database is new, the file and
    /// what is noted of the provider are not.
    fn left_by_an_older_version(v: &mut Vault, uid: &str, old: Option<&Item>, new: Option<&Item>, hlc: &str) {
        let tz = v.tz.clone();
        let tx = v.db.transaction().unwrap();
        if let Some(old) = old {
            tx.execute(
                "INSERT INTO remote (uid, calendar, event_id, etag, path, ics, hlc) VALUES (?1, 'private/kaboome', ?1, '1', ?2, ?3, '1')",
                params![uid, old.rel_path(), old.to_ics(&tz)],
            )
            .unwrap();
        }
        match new {
            Some(new) => upsert(&tx, new, &tz, hlc).unwrap(),
            None => drop(tx.execute("DELETE FROM snapshot WHERE uid = ?1", params![uid]).unwrap()),
        }
        tx.execute("DELETE FROM meta WHERE key = ?1", params![CHECKED]).unwrap();
        tx.commit().unwrap();
    }

    fn at(offset: i64) -> String {
        format!("{:013}.00000.another", jiff::Timestamp::now().as_millisecond() + offset)
    }

    #[test]
    fn what_an_older_version_left_is_finished_once() {
        let (old, new) = (item("x", "Old", Account::PRIVATE), item("x", "New", Account::PRIVATE));
        let other = item("n", "New", Account::PRIVATE);
        for (what, uid, before, after) in [
            ("an edit", "x", Some(&old), Some(&new)),
            ("a deletion", "x", Some(&old), None),
            ("a new one", "n", None, Some(&other)),
        ] {
            let (d, mut v) = folder();
            left_by_an_older_version(&mut v, uid, before, after, &at(60_000));
            assert_eq!(v.review().unwrap().len(), 1, "{what}: as 0.4.0 shows it");
            drop(v);
            let v = Vault::open(&d.0).unwrap();
            let all = agreed(&v, what);
            assert_eq!(all.get(uid).cloned(), after.map(|i| format!("{} {}", i.rel_path(), i.to_ics(&v.tz))), "{what}");
            let kept = v.state_dir().join("left-behind/calendars-private-x.ics");
            assert_eq!(fs::read_to_string(kept).ok(), before.map(|i| i.to_ics(&v.tz)), "{what}");
        }
    }

    #[test]
    fn an_edit_in_the_folder_is_not_taken_for_something_left() {
        let (old, new) = (item("x", "Old", Account::PRIVATE), item("x", "New", Account::PRIVATE));
        let mine = item("x", "Mine", Account::PRIVATE);
        let file = |d: &Folder| d.0.join("data/calendars/private/x.ics");
        let waits = |d: &Folder, what: &str| {
            let waits = Vault::open(&d.0).unwrap().review().unwrap();
            assert_eq!(waits.len(), 1, "{what}: {waits:?}");
        };
        // Put back to the old version by hand, after the newer one was there.
        let (d, mut v) = folder();
        left_by_an_older_version(&mut v, "x", Some(&old), Some(&new), &at(-60_000));
        waits(&d, "put back");
        // Another text than the old version, whenever it was written.
        let (d, mut v) = folder();
        left_by_an_older_version(&mut v, "x", Some(&old), Some(&new), &at(60_000));
        fs::write(file(&d), mine.to_ics(&v.tz)).unwrap();
        waits(&d, "edited");
        // Edited, and deleted elsewhere.
        let (d, mut v) = folder();
        left_by_an_older_version(&mut v, "x", Some(&old), None, "");
        fs::write(file(&d), mine.to_ics(&v.tz)).unwrap();
        waits(&d, "edited, deleted elsewhere");
        // A file deleted in the folder, of an item the provider has.
        let (d, mut v) = folder();
        left_by_an_older_version(&mut v, "x", Some(&old), Some(&old), &at(-60_000));
        fs::remove_file(file(&d)).unwrap();
        waits(&d, "deleted in the folder");
        // And of one made here that no provider has yet.
        let (d, mut v) = folder();
        let own = v.tick().unwrap();
        left_by_an_older_version(&mut v, "x", None, Some(&old), &own);
        fs::remove_file(file(&d)).unwrap();
        waits(&d, "made here and deleted in the folder");
        // Looked at only once: later the note says it.
        let (d, mut v) = folder();
        left_by_an_older_version(&mut v, "x", Some(&old), Some(&new), &at(60_000));
        v.set_meta(CHECKED, b"1").unwrap();
        waits(&d, "looked through before");
    }

    /// `kb` or the MCP server looks at the review while the app saves. They do not share a gate.
    #[test]
    fn two_processes_do_not_get_in_each_others_way() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (d, mut v) = folder();
        let stop = AtomicBool::new(false);
        let (failed, looks) = std::thread::scope(|s| {
            let look = || {
                let v = Vault::open_as_is(&d.0).unwrap();
                let mut errors = (Vec::new(), 0);
                while !stop.load(Ordering::Relaxed) {
                    errors.0.extend(v.review().err().map(|e| e.to_string()));
                    errors.1 += 1;
                }
                errors
            };
            let others: Vec<_> = (0..3).map(|_| s.spawn(look)).collect();
            let start = std::time::Instant::now();
            let (mut failed, mut looks) = (Vec::new(), 0);
            for n in 0.. {
                if start.elapsed() > Duration::from_secs(2) {
                    break;
                }
                let new = item("x", &format!("v{n}"), Account::PRIVATE);
                failed.extend(v.put_synced(&new, &clock(&v)).err().map(|e| e.to_string()));
            }
            stop.store(true, Ordering::Relaxed);
            for other in others {
                let (errors, n) = other.join().unwrap();
                failed.extend(errors);
                looks += n;
            }
            (failed, looks)
        });
        assert!(failed.is_empty(), "{} failed, such as {}", failed.len(), failed[0]);
        assert!(looks > 0);
        agreed(&Vault::open(&d.0).unwrap(), "two processes");
    }

    #[test]
    fn old_temp_files_are_removed_and_nothing_else() {
        let (d, v) = folder();
        drop(v);
        let dir = d.0.join("data/calendars/private");
        let long_ago = SystemTime::now() - Duration::from_secs(7200);
        for (name, old, stays) in [
            (".kaboome-7-1.tmp", true, false),
            (".x.ics.tmp", true, false),
            (".kaboome-7-2.tmp", false, true),
            (".notes.tmp", true, true),
            ("mine.ics.tmp", true, true),
        ] {
            let path = dir.join(name);
            let f = fs::File::create(&path).unwrap();
            if old {
                f.set_modified(long_ago).unwrap();
            }
            drop(f);
            drop(Vault::open(&d.0).unwrap());
            assert_eq!(path.exists(), stays, "{name}");
        }
        agreed(&Vault::open(&d.0).unwrap(), "temp files");
    }
}
