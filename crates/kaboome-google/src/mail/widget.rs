//! Android's private, body-free projection. A tap addresses one exact review
//! revision, never an arbitrary path or even another change to the same UID.
use super::*;
use kaboome_core::{
    meeting,
    model::{Item, Origin},
    vault::Change,
};
use mailparse::MailHeaderMap;
use serde_json::{Value, json};

#[derive(Clone, Serialize, Deserialize)]
pub struct Header {
    pub sender: String,
    pub title: String,
    pub at: i64,
    pub unread: bool,
    pub source: Source,
    pub id: String,
    /// IMAP external links use Message-ID. Only UIDVALIDITY:UID can address a move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imap_uid: Option<String>,
}

pub fn enabled(v: &Vault) -> Res<bool> {
    Ok(v.meta("widget.recent")?.as_deref() == Some(b"1"))
}

pub fn set_enabled(v: &Vault, on: bool) -> Res<()> {
    let _gate = v.exclusive();
    v.set_meta("widget.recent", if on { b"1" } else { b"0" })?;
    if !on {
        for &source in SOURCES {
            if let Some(mut inbox) = load(v, source)? {
                inbox.recent.clear();
                save(v, source, &inbox)?;
            }
        }
    }
    Ok(())
}

pub(super) fn imap_headers(session: &mut Session, count: u32, validity: u32) -> Res<Vec<Header>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let msgs = session.fetch(
        format!("{}:*", count.saturating_sub(9).max(1)),
        "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER]<0.16384>)",
    )?;
    Ok(msgs
        .iter()
        .filter_map(|m| {
            let (headers, _) = mailparse::parse_headers(m.header()?).ok()?;
            let get = |name| headers.get_first_value(name).unwrap_or_default().chars().take(200).collect();
            Some(Header {
                sender: invitations::header_sender(&headers),
                title: get("Subject"),
                at: m.internal_date()?.timestamp_millis(),
                unread: !m.flags().contains(&imap::types::Flag::Seen),
                source: Source::Imap,
                id: get("Message-ID"),
                imap_uid: Some(format!("{validity}:{}", m.uid?)),
            })
        })
        .collect())
}

fn revision(v: &Vault, change: &Change) -> Res<String> {
    let (kind, before, after) = match change {
        Change::Added(i) => ("add", String::new(), i.to_ics(v.tz())),
        Change::Modified { before, after } => ("update", before.to_ics(v.tz()), after.to_ics(v.tz())),
        Change::Deleted(i) => ("cancel", i.to_ics(v.tz()), String::new()),
        Change::Invalid { .. } => return Err("Invalid proposal".into()),
    };
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    Ok(keys.opaque_id(&AwsLc, "mail-review", &[change.key(), kind, &before, &after]))
}

pub(crate) fn remember(v: &Vault, uid: &str, sender: &str) -> Res<()> {
    if let Some(c) = v.review()?.iter().find(|c| c.key() == uid) {
        seal(v, &format!("mail.review.{uid}"), &(revision(v, c)?, sender))?;
    }
    Ok(())
}

pub(crate) fn is_proposal(v: &Vault, change: &Change) -> Res<bool> {
    Ok(pending(v, change)?.is_some())
}

fn pending(v: &Vault, c: &Change) -> Res<Option<Value>> {
    let (kind, item) = match c {
        Change::Added(i) => ("add", i),
        Change::Modified { after, .. } => ("update", after),
        Change::Deleted(i) => ("cancel", i),
        _ => return Ok(None),
    };
    let Item::Event(e) = item else { return Ok(None) };
    if !e.uid.starts_with("invite-") || !e.encrypt || !e.account.is_private() || e.origin != Origin::Local {
        return Ok(None);
    }
    let Some((token, mut sender)) = unseal::<(String, String)>(v, &format!("mail.review.{}", e.uid))? else {
        return Ok(None);
    };
    if token != revision(v, c)? {
        return Ok(None);
    }
    if sender.is_empty() {
        sender = e.organizer.clone().unwrap_or_default();
    }
    let link = e.conference.as_deref().unwrap_or_default();
    let provider = meeting::provider(link);
    Ok(Some(json!({"token":token, "kind":kind, "title":e.summary.chars().take(200).collect::<String>(),
        "sender":sender.chars().take(200).collect::<String>(), "at":e.start.as_millisecond(), "end":e.end.as_millisecond(),
        "provider":provider.map(|p|format!("{p:?}")).unwrap_or_default(),
        "meet":if provider.is_some() && kind != "cancel" && link.len() <= 8192 {link} else {""}})))
}

fn draft_token(v: &Vault, source: Source, draft: &Draft) -> Res<String> {
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    Ok(keys.opaque_id(&AwsLc, "mail-draft", &[source.key(), &draft.link, &draft.sender, &draft.title]))
}

fn archive_token(v: &Vault, h: &Header) -> Res<Option<String>> {
    let id = if h.source == Source::Imap {
        let Some(id) = h.imap_uid.as_deref() else { return Ok(None) };
        id
    } else {
        &h.id
    };
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    Ok(Some(keys.opaque_id(&AwsLc, "widget-archive", &[h.source.key(), id, &h.at.to_string(), &h.sender, &h.title])))
}

/// Resolve a current widget tap into a preview only. No deep link changes mail.
pub fn archive_target(v: &Vault, token: &str) -> Res<Header> {
    if token.len() == 32 && enabled(v)? {
        for &source in SOURCES {
            let Some(i) = load(v, source)?.filter(|i| i.full) else { continue };
            for h in &i.recent {
                if archive_token(v, h)?.as_deref() == Some(token) {
                    let id = h.imap_uid.as_ref().unwrap_or(&h.id);
                    let page = client::list(v, source, client::Folder::Inbox, true, false)?;
                    if let Some(row) = page.rows.into_iter().find(|r| r.id == *id && r.at == h.at) {
                        return Ok(row);
                    }
                }
            }
        }
    }
    Err(t!("mail.stale").into())
}

pub fn snapshot(v: &Vault) -> Res<Value> {
    let _gate = v.exclusive();
    let mut rows = Vec::new();
    for change in v.review()? {
        if let Some(row) = pending(v, &change)? {
            rows.push(row);
        }
    }
    rows.sort_by_key(|r| r["at"].as_i64());
    let mut recent = Vec::new();
    let mut connected = false;
    let show = enabled(v)?;
    for &source in SOURCES {
        if let Some(inbox) = load(v, source)? {
            connected = true;
            for d in inbox.drafts {
                let Some(p) = meeting::provider(&d.link) else { continue };
                rows.push(json!({"kind":"draft","token":draft_token(v, source, &d)?, "sender":d.sender, "title":d.title.chars().take(200).collect::<String>(),
                    "meet":d.link,"provider":format!("{p:?}")}));
            }
            if show {
                recent.extend(inbox.recent.into_iter().map(|h| (h, inbox.full)));
            }
        }
    }
    recent.sort_by_key(|(h, _)| std::cmp::Reverse(h.at));
    recent.truncate(10);
    for (h, full) in recent {
        let mut row = json!(h);
        row.as_object_mut().unwrap().remove("imap_uid");
        if full && let Some(token) = archive_token(v, &h)? {
            row["archive"] = json!(token);
            row["token"] = json!(token);
        }
        rows.push(row);
    }
    Ok(json!({"connected":connected, "rows":rows}))
}

pub fn clear_review(v: &Vault, uids: &[String]) -> Res<()> {
    for uid in uids.iter().filter(|uid| uid.starts_with("invite-")) {
        v.set_meta(&format!("mail.review.{uid}"), b"")?;
    }
    Ok(())
}

pub fn decide(v: &mut Vault, token: &str, accept: bool) -> Res<bool> {
    let _gate = v.exclusive();
    for c in v.review()? {
        if pending(v, &c)?.is_some_and(|r| r["token"] == token) {
            let uid = c.key().to_owned();
            if accept {
                v.approve(std::slice::from_ref(&uid), false)?;
                v.replan(jiff::Timestamp::now())?;
            } else {
                v.reject(std::slice::from_ref(&uid))?;
            }
            clear_review(v, &[uid])?;
            return Ok(true);
        }
    }
    if !accept {
        for &source in SOURCES {
            if let Some(inbox) = load(v, source)? {
                for d in inbox.drafts {
                    if draft_token(v, source, &d)? == token {
                        dismiss(v, source, &d.link)?;
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Vault {
        crate::device::create(&std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap())).unwrap().0
    }

    #[test]
    fn only_the_displayed_invitation_can_be_approved() {
        let mut v = vault();
        let invite = |n, method| {
            format!(
                "From: Pat <pat@example.org>\r\nContent-Type: text/calendar\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:abc\r\nSEQUENCE:{n}\r\nSUMMARY:Lunch {n}\r\nDESCRIPTION:private notes\r\nDTSTART:20300101T100000Z\r\nDURATION:PT1H\r\nURL:https://zoom.us/j/1234\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        invitations::import(&v, invite(1, "REQUEST").as_bytes()).unwrap();
        let data = snapshot(&v).unwrap();
        assert!(!data.to_string().contains("private notes"));
        let row = &data["rows"][0];
        assert_eq!(row["sender"], "Pat <pat@example.org>");
        assert_eq!(row["provider"], "Zoom");
        let token = row["token"].as_str().unwrap();
        assert!(!decide(&mut v, "forged", true).unwrap());
        assert!(v.snapshot().unwrap().is_empty());
        assert!(decide(&mut v, token, true).unwrap());
        invitations::import(&v, invite(2, "UPDATE").as_bytes()).unwrap();
        assert!(!decide(&mut v, token, true).unwrap());
        let next = snapshot(&v).unwrap();
        assert_eq!(next["rows"][0]["kind"], "update");
        assert!(decide(&mut v, next["rows"][0]["token"].as_str().unwrap(), false).unwrap());
        invitations::import(&v, invite(3, "CANCEL").as_bytes()).unwrap();
        let cancel = snapshot(&v).unwrap();
        assert_eq!(cancel["rows"][0]["meet"], "");
        assert!(decide(&mut v, cancel["rows"][0]["token"].as_str().unwrap(), true).unwrap());
        assert!(v.review().unwrap().is_empty());
    }

    #[test]
    fn archive_preview_requires_full_access_and_current_uid() {
        let v = vault();
        let s = Source::Imap;
        let mut i = Inbox::default();
        i.recent.push(Header {
            source: s,
            id: "<mid@example.org>".into(),
            sender: "A".into(),
            title: "Test".into(),
            at: 0,
            unread: true,
            imap_uid: Some("1:2".into()),
        });
        set_enabled(&v, true).unwrap();
        save(&v, s, &i).unwrap();
        assert!(snapshot(&v).unwrap()["rows"][0]["archive"].is_null());
        i.full = true;
        save(&v, s, &i).unwrap();
        let snapshot = snapshot(&v).unwrap();
        let row = &snapshot["rows"][0];
        let token = row["archive"].as_str().unwrap();
        assert!(row["imap_uid"].is_null());
        assert_eq!(row["id"], "<mid@example.org>");
        i.recent[0].imap_uid = Some("2:2".into());
        save(&v, s, &i).unwrap();
        assert!(archive_target(&v, token).is_err());
        assert!(archive_target(&v, "forged").is_err());
    }
    #[test]
    fn headers_are_opt_in_bounded_and_after_drafts() {
        let mut v = vault();
        for &source in SOURCES {
            let mut inbox = Inbox { secret: Zeroizing::new("hidden password".into()), ..Default::default() };
            inbox.recent = (0..5)
                .map(|at| Header {
                    sender: "Ada".into(),
                    title: "Lunch".into(),
                    at,
                    unread: true,
                    source,
                    id: at.to_string(),
                    imap_uid: None,
                })
                .collect();
            inbox.receive(&v, b"From: Sam\r\nSubject: Call\r\n\r\nprivate body https://zoom.us/j/1234").unwrap();
            save(&v, source, &inbox).unwrap();
        }
        let hidden = snapshot(&v).unwrap();
        assert_eq!(hidden["rows"].as_array().unwrap().len(), 3);
        assert!(!hidden.to_string().contains("private body"));
        assert!(!hidden.to_string().contains("hidden password"));
        let draft = hidden["rows"][0]["token"].as_str().unwrap();
        assert!(!decide(&mut v, draft, true).unwrap());
        assert!(decide(&mut v, draft, false).unwrap());
        set_enabled(&v, true).unwrap();
        let data = snapshot(&v).unwrap();
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows[1]["kind"], "draft");
        assert_eq!(rows[2]["at"], 4);
        assert_eq!(rows[2]["unread"], true);
        set_enabled(&v, false).unwrap();
        assert!(load(&v, Source::Outlook).unwrap().unwrap().recent.is_empty());
    }
    const INVITE: &[u8] = b"From: Pat <pat@example.org>\r\nContent-Type: text/calendar\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc\r\nSEQUENCE:1\r\nSUMMARY:Lunch\r\nDTSTART:20300101T100000Z\r\nDURATION:PT1H\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn with_mock() -> Vault {
        let v = vault();
        let file = std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap());
        v.set_meta("google", format!("mock:{}", file.display()).as_bytes()).unwrap();
        v
    }

    #[test]
    fn sync_goes_on_while_an_invitation_waits() {
        let mut v = with_mock();
        crate::device::sync(&mut v, jiff::Timestamp::now()).unwrap();
        invitations::import(&v, INVITE).unwrap();
        crate::device::sync(&mut v, jiff::Timestamp::now()).unwrap();
        assert_eq!(v.review().unwrap().len(), 1);
        assert!(v.snapshot().unwrap().is_empty());
        let uid = v.review().unwrap()[0].key().to_owned();
        clear_review(&v, &[uid]).unwrap();
        assert!(crate::device::sync(&mut v, jiff::Timestamp::now()).is_err());
    }

    #[test]
    fn the_widget_survives_a_key_rotation() {
        let mut v = with_mock();
        invitations::import(&v, INVITE).unwrap();
        store_login(&v, Source::Gmail, Zeroizing::new("mock".into())).unwrap();
        let old = keystore(&v).load(&AwsLc).unwrap().recovery_code(&AwsLc);
        crate::device::rotate_own_key(&mut v).unwrap();
        assert!(snapshot(&v).unwrap()["connected"].as_bool().unwrap());
        crate::device::rekey(&mut v, &old).unwrap();
        assert_eq!(status(&v).unwrap().len(), 1);
        assert_eq!(snapshot(&v).unwrap()["rows"].as_array().unwrap().len(), 1);
    }
    /// As 0.1.0 leaves it: the key was changed, the inbox still sealed with the one before.
    fn left_behind() -> Vault {
        let v = with_mock();
        store_login(&v, Source::Gmail, Zeroizing::new("mock".into())).unwrap();
        let old = keystore(&v).load(&AwsLc).unwrap();
        keystore(&v).replace(&AwsLc, &old.rotated(&AwsLc).unwrap()).unwrap();
        v
    }

    #[test]
    fn an_unreadable_inbox_does_not_stop_a_key_rotation() {
        crate::device::rotate_own_key(&mut left_behind()).unwrap();
    }

    #[test]
    fn an_unreadable_inbox_does_not_stop_a_rekey() {
        let mut v = left_behind();
        let new = keystore(&v).load(&AwsLc).unwrap().rotated(&AwsLc).unwrap().recovery_code(&AwsLc);
        crate::device::rekey(&mut v, &new).unwrap();
    }
}
