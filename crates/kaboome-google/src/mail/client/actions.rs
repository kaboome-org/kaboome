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
    let mut data = cache(v, source, folder)?;
    let Some(row) = data.page.rows.iter_mut().find(|r| r.id == id) else { return Err(t!("mail.stale").into()) };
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
    if destination.is_some() {
        data.page.rows.retain(|r| r.id != id);
        data.letters.retain(|r| r.id != id);
        if folder == Folder::Inbox {
            if source == Source::Imap {
                i.recent.clear();
            } else {
                i.recent.retain(|r| r.id != id);
            }
        }
        remove_reminder(v, source, id, folder)?;
    } else {
        row.unread = action == Action::Unread;
        for h in &mut i.recent {
            if source != Source::Imap && h.id == id {
                h.unread = row.unread;
            }
        }
    }
    save(v, source, &i)?;
    seal(v, &key(source, folder), &data)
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
        reminders.extend(stored(v, source)?);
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

fn remove_reminder(v: &Vault, source: Source, id: &str, folder: Folder) -> Res<()> {
    let _gate = v.exclusive();
    let mut rows = stored(v, source)?;
    rows.retain(|r| r.header.id != id || r.folder != folder);
    seal(v, &reminder_key(source), &rows)
}

pub fn acknowledge(v: &Vault, key: &str) -> Res<()> {
    let _gate = v.exclusive();
    for &source in SOURCES {
        let mut rows = stored(v, source)?;
        if let Some(index) = rows.iter().position(|r| r.key == key) {
            rows.remove(index);
            return seal(v, &reminder_key(source), &rows);
        }
    }
    Ok(())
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
        let header =
            Header { source: s, id: "id".into(), sender: "Test".into(), title: "Private".into(), at: 0, unread: true };
        seal(&v, &key(s, f), &Cache { page: Page { rows: vec![header], next: None }, letters: vec![] }).unwrap();
        let at = Timestamp::now() + jiff::SignedDuration::from_hours(3);
        later(&v, s, f, "id", at).unwrap();
        let first = reminders(&v).unwrap().remove(0).key;
        later(&v, s, f, "id", at).unwrap();
        acknowledge(&v, &first).unwrap();
        let rows = reminders(&v).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(v.snapshot().unwrap().is_empty());
        acknowledge(&v, &rows[0].key).unwrap();
        assert!(reminders(&v).unwrap().is_empty());
        assert!(apply(&v, s, f, "missing", Action::Trash).is_err());
    }
}
