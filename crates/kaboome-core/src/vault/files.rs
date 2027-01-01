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
}
