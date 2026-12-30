//! All mailbox writes are addressed to a previously listed message. No
//! permanent delete, no blanket EXPUNGE, no implicit read on preview.
use super::*;
use jiff::Timestamp;
use serde_json::json;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Archive,
    Trash,
    Read,
    Unread,
}

pub fn apply(v: &Vault, source: Source, folder: Folder, id: &str, action: Action) -> Res<()> {
    let mut i = account(v, source)?;
    if !cache(v, source, folder)?.page.rows.iter().any(|r| r.id == id) {
        return Err(t!("mail.stale").into());
    }
    if (action == Action::Archive && folder != Folder::Inbox) || (action == Action::Trash && folder == Folder::Trash) {
        return Err(t!("mail.folder").into());
    }
    let destination = match action {
        Action::Archive => Some(Folder::Archive),
        Action::Trash => Some(Folder::Trash),
        _ => None,
    };
    if source == Source::Imap {
        let mut session = connect(&i)?;
        let name = mailbox(&mut session, folder)?;
        let selected = session.select(&name)?;
        let uid = imap_id(id, selected.uid_validity)?.to_string();
        if let Some(target) = destination {
            let dest = mailbox(&mut session, target)?;
            if dest == name {
                return Err(t!("mail.folder").into());
            }
            session.uid_mv(uid, dest)?;
        } else {
            session.uid_store(
                uid,
                if action == Action::Unread { r"-FLAGS.SILENT (\Seen)" } else { r"+FLAGS.SILENT (\Seen)" },
            )?;
        }
        let _ = session.logout();
    } else {
        let (agent, access) = web::access(v, source, &mut i)?;
        let auth = format!("Bearer {}", access.token.as_str());
        let escaped = url_encode(id);
        let result = if source == Source::Gmail {
            let (op, body) = match action {
                Action::Archive => ("modify", json!({"removeLabelIds":["INBOX"]})),
                Action::Trash => ("trash", json!({})),
                Action::Read => ("modify", json!({"removeLabelIds":["UNREAD"]})),
                Action::Unread => ("modify", json!({"addLabelIds":["UNREAD"]})),
            };
            agent.post(format!("{}/{escaped}/{op}", web::GMAIL)).header("Authorization", auth).send_json(body)?
        } else {
            let url = format!("{}/messages/{escaped}", web::GRAPH);
            if let Some(dest) = destination {
                let name = if dest == Folder::Archive { "archive" } else { "deleteditems" };
                agent
                    .post(format!("{url}/move"))
                    .header("Authorization", auth)
                    .send_json(json!({"destinationId":name}))?
            } else {
                agent.patch(url).header("Authorization", auth).send_json(json!({"isRead":action==Action::Read}))?
            }
        };
        if !result.status().is_success() {
            return Err(t!("mail.stale").into());
        }
    }
    i.change(v, source, |now| {
        let mut data = cache(v, source, folder)?;
        update_local(v, now, &mut data, source, folder, id, action)
    })
}

fn update_local(
    v: &Vault,
    i: &mut Inbox,
    data: &mut Cache,
    source: Source,
    folder: Folder,
    id: &str,
    action: Action,
) -> Res<()> {
    if matches!(action, Action::Archive | Action::Trash) {
        data.page.rows.retain(|r| r.id != id);
        data.letters.retain(|r| r.id != id);
        if folder == Folder::Inbox {
            if source == Source::Imap {
                i.recent.clear();
            } else {
                i.recent.retain(|r| r.id != id);
            }
        }
        moved(v, source, id, folder, if action == Action::Archive { Folder::Archive } else { Folder::Trash })?;
    } else {
        let unread = action == Action::Unread;
        // Perhaps no longer in the list, which was loaded anew meanwhile.
        for h in data.page.rows.iter_mut().filter(|r| r.id == id) {
            h.unread = unread;
        }
        for h in i.recent.iter_mut().filter(|h| source != Source::Imap && h.id == id) {
            h.unread = unread;
        }
    }
    seal(v, &key(source, folder), data)
}

#[derive(Serialize, Deserialize)]
pub struct Reminder {
    pub key: String,
    pub header: Header,
    pub folder: Folder,
    pub at: Timestamp,
}

fn reminder_key(source: Source) -> String {
    format!("{}.later", source.key())
}
fn stored(v: &Vault, source: Source) -> Res<Vec<Reminder>> {
    Ok(unseal(v, &reminder_key(source))?.unwrap_or_default())
}

pub fn reminders(v: &Vault) -> Res<Vec<Reminder>> {
    let mut reminders = Vec::new();
    for &source in SOURCES {
        if let Ok(rows) = stored(v, source) {
            reminders.extend(rows);
        }
    }
    reminders.sort_by_key(|r| r.at);
    Ok(reminders)
}

pub fn later(v: &Vault, source: Source, folder: Folder, id: &str, at: Timestamp) -> Res<()> {
    let _gate = v.exclusive();
    account(v, source)?;
    let header =
        cache(v, source, folder)?.page.rows.into_iter().find(|r| r.id == id).ok_or_else(|| t!("mail.stale"))?;
    if at <= Timestamp::now() {
        return Err(t!("invite.start").into());
    }
    let mut rows = stored(v, source)?;
    rows.retain(|r| r.header.id != id || r.folder != folder);
    rows.push(Reminder { key: Vault::new_uid(&AwsLc)?, header, folder, at });
    seal(v, &reminder_key(source), &rows)
}

// Keep the alert even if the provider assigned another ID. A detached
// snapshot has no actionable ID. Never reuse an IMAP UID in a new folder.
fn moved(v: &Vault, source: Source, id: &str, folder: Folder, destination: Folder) -> Res<()> {
    let _gate = v.exclusive();
    // A legacy reminder may be on an old key. The server move has already
    // succeeded. Leave the record untouched and update the mailbox cache.
    let Ok(mut rows) = stored(v, source) else { return Ok(()) };
    if let Some(r) = rows.iter_mut().find(|r| r.header.id == id && r.folder == folder) {
        r.folder = destination;
        if source != Source::Gmail {
            r.header.id.clear();
        }
        seal(v, &reminder_key(source), &rows)?;
    }
    Ok(())
}

/// Only an alarm that has already rung starts the quiet period.
pub fn acknowledge(v: &Vault, key: &str) -> Res<bool> {
    let _gate = v.exclusive();
    for &source in SOURCES {
        let Ok(mut rows) = stored(v, source) else { continue };
        if let Some(index) = rows.iter().position(|r| r.key == key) {
            let due = rows.remove(index).at <= Timestamp::now();
            seal(v, &reminder_key(source), &rows)?;
            return Ok(due);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminders_are_local_replaceable_and_acknowledged_by_revision() {
        let (v, _) = crate::device::create(&std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap())).unwrap();
        let s = Source::Gmail;
        let f = Folder::Inbox;
        enable(&v, s, Some(Zeroizing::new("mock".into()))).unwrap();
        let header = Header {
            imap_uid: None,
            source: s,
            id: "id".into(),
            sender: "Test".into(),
            title: "Private".into(),
            at: 0,
            unread: true,
        };
        seal(&v, &key(s, f), &Cache { page: Page { rows: vec![header], next: None }, letters: vec![] }).unwrap();
        let at = Timestamp::now() + jiff::SignedDuration::from_hours(3);
        later(&v, s, f, "id", at).unwrap();
        let first = reminders(&v).unwrap().remove(0).key;
        later(&v, s, f, "id", at).unwrap();
        v.set_meta(&reminder_key(Source::Imap), b"unreadable").unwrap();
        acknowledge(&v, &first).unwrap();
        update_local(&v, &mut account(&v, s).unwrap(), &mut cache(&v, s, f).unwrap(), s, f, "id", Action::Archive)
            .unwrap();
        assert!(cache(&v, s, f).unwrap().page.rows.is_empty());
        let rows = reminders(&v).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].folder == Folder::Archive);
        assert_eq!(rows[0].header.id, "id");
        assert!(v.snapshot().unwrap().is_empty());
        assert!(!acknowledge(&v, &rows[0].key).unwrap());
        assert!(reminders(&v).unwrap().is_empty());
        assert!(apply(&v, s, f, "missing", Action::Trash).is_err());
        moved(&v, Source::Imap, "1:2", f, Folder::Archive).unwrap();
        assert_eq!(v.meta(&reminder_key(Source::Imap)).unwrap().unwrap(), b"unreadable");
    }
}
