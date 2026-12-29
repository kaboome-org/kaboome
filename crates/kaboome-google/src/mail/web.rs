//! A separate OAuth grant, independent of the calendar login. Message bodies
//! are discarded after parsing. The connection time and recent IDs form the local cursor.
use super::{Inbox, Source, save};
use crate::{
    device::{self, Res},
    http::{self, url_encode},
    invitations::MAX_BYTES,
    msoauth, oauth,
};
use jiff::Timestamp;
use kaboome_core::{crypto::AwsLc, t, vault::Vault};
use serde_json::Value;
use std::io::Read;
use zeroize::Zeroizing;

const GRAPH: &str = "https://graph.microsoft.com/v1.0/me";
const MAIL_READ: &str = "Mail.Read";
const GRAPH_SCOPES: &[&str] = &["offline_access", MAIL_READ];
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/messages";
const READ: &str = "https://www.googleapis.com/auth/gmail.readonly";

pub fn authorize(v: &Vault, source: Source, open: &dyn Fn(&str) -> bool) -> Res<Zeroizing<String>> {
    match source {
        Source::Outlook => Ok(msoauth::login_scoped(
            &http::agent_microsoft(),
            &device::outlook_client(v)?,
            &AwsLc,
            None,
            open,
            GRAPH_SCOPES,
            MAIL_READ,
            &[],
        )?
        .token),
        Source::Imap => Err(t!("mail.settings").into()),
        Source::Gmail => {
            Ok(oauth::login_scoped(&http::agent(), &device::client(v)?, &AwsLc, None, open, &[READ], &[])?.token)
        }
    }
}

fn get(agent: &ureq::Agent, access: &oauth::AccessToken, url: &str, limit: usize) -> Res<Option<Vec<u8>>> {
    let mut response = agent.get(url).header("Authorization", format!("Bearer {}", access.token.as_str())).call()?;
    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    if response.status().as_u16() == 401 {
        return Err(oauth::expired().into());
    }
    if !response.status().is_success() {
        return Err("Mailbox request failed".into());
    }
    let mut bytes = Vec::new();
    response.body_mut().as_reader().take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= limit).then_some(bytes))
}
fn graph_message(escaped: &str) -> String {
    format!("{GRAPH}/messages/{escaped}/$value")
}

fn gmail_list(since: Timestamp) -> String {
    format!("{GMAIL}?labelIds=INBOX&maxResults=100&q=after%3A{}", since.as_second())
}

fn graph_list(since: Timestamp) -> String {
    let time = url_encode(&since.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
    format!(
        "{GRAPH}/mailFolders/inbox/messages?$select=id,receivedDateTime&$filter=receivedDateTime%20ge%20{time}&$orderby=receivedDateTime%20desc&$top=100"
    )
}

fn gmail_raw(bytes: &[u8], since: Timestamp) -> Res<Option<Vec<u8>>> {
    let json: Value = serde_json::from_slice(bytes)?;
    // Gmail's list endpoint only accepts whole seconds and returns IDs.
    // Check milliseconds from the message metadata before decoding MIME.
    let received = json["internalDate"].as_str().ok_or("Missing internalDate")?.parse::<i64>()?;
    if received < since.as_millisecond() {
        return Ok(None);
    }
    let encoded = json["raw"].as_str().ok_or("Missing MIME message")?;
    Ok(Some(data_encoding::BASE64URL_NOPAD.decode(encoded.trim_end_matches('=').as_bytes())?))
}

fn unseen(page: &Value, field: &str, seen: &[String], since: Timestamp) -> Vec<String> {
    page[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            field == "messages"
                || m["receivedDateTime"]
                    .as_str()
                    .and_then(|time| time.parse::<Timestamp>().ok())
                    .is_some_and(|time| time >= since)
        })
        .filter_map(|m| m["id"].as_str())
        .filter(|id| !seen.iter().any(|old| old == id))
        .map(str::to_owned)
        .collect()
}

// Older sealed inboxes had no connection date. Save the upgrade boundary
// before any request, even if the first page is empty or the network fails.
fn connection_time(v: &Vault, source: Source, inbox: &mut Inbox, now: Timestamp) -> Res<Timestamp> {
    if let Some(time) = inbox.connected_at {
        return Ok(time);
    }
    inbox.connected_at = Some(now);
    save(v, source, inbox)?;
    Ok(now)
}

pub(super) fn poll(v: &Vault, source: Source, inbox: &mut Inbox) -> Res<()> {
    let since = connection_time(v, source, inbox, Timestamp::now())?;
    let agent = match source {
        Source::Outlook => http::agent_microsoft(),
        _ => http::agent(),
    };
    let (access, list, field) = match source {
        Source::Imap => return Err("Not a web inbox".into()),
        Source::Outlook => {
            let (access, rotated) =
                msoauth::refresh_for(&agent, &device::outlook_client(v)?, &inbox.secret, GRAPH_SCOPES)?;
            if let Some(token) = rotated {
                inbox.secret = token;
                // Persist rotation even when listing the inbox fails.
                save(v, source, inbox)?;
            }
            (access, graph_list(since), "value")
        }
        Source::Gmail => (oauth::refresh(&agent, &device::client(v)?, &inbox.secret)?, gmail_list(since), "messages"),
    };
    let bytes = get(&agent, &access, &list, 512 * 1024)?.ok_or("Inbox unavailable")?;
    let page: Value = serde_json::from_slice(&bytes)?;
    if super::widget::enabled(v)?
        && let Ok(recent) = headers(&agent, &access, source)
    {
        inbox.recent = recent;
        save(v, source, inbox)?;
    }
    let ids = unseen(&page, field, &inbox.seen, since);
    for id in ids.into_iter().rev().take(25) {
        let escaped = url_encode(&id);
        let raw = match source {
            Source::Imap => unreachable!(),
            Source::Outlook => {
                let body = get(&agent, &access, &graph_message(&escaped), MAX_BYTES)?;
                if body.is_none() {
                    inbox.skipped += 1;
                }
                body
            }
            Source::Gmail => match get(&agent, &access, &format!("{GMAIL}/{escaped}?format=raw"), 2 * MAX_BYTES)? {
                Some(bytes) => gmail_raw(&bytes, since)?,
                None => {
                    inbox.skipped += 1;
                    None
                }
            },
        };
        if let Some(raw) = raw {
            if raw.len() <= MAX_BYTES {
                inbox.receive(v, &raw)?;
            } else {
                inbox.skipped += 1;
            }
        }
        inbox.seen.push(id);
        if inbox.seen.len() > 256 {
            inbox.seen.remove(0);
        }
        save(v, source, inbox)?;
    }
    Ok(())
}

// A separate, read-only view of current headers. Never feed these IDs to the
// invitation cursor, even when archived messages move back into the window.
fn headers(agent: &ureq::Agent, access: &oauth::AccessToken, source: Source) -> Res<Vec<super::widget::Header>> {
    let (list, field) = match source {
        Source::Outlook => (
            format!(
                "{GRAPH}/mailFolders/inbox/messages?$select=id,receivedDateTime,from,subject,isRead&$orderby=receivedDateTime%20desc&$top=10"
            ),
            "value",
        ),
        Source::Gmail => (format!("{GMAIL}?labelIds=INBOX&maxResults=10"), "messages"),
        _ => unreachable!(),
    };
    let page: Value = serde_json::from_slice(&get(agent, access, &list, 256 * 1024)?.ok_or("Missing headers")?)?;
    let mut result = Vec::new();
    let short = |v: &Value| v.as_str().unwrap_or_default().chars().take(200).collect::<String>();
    for m in page[field].as_array().into_iter().flatten().take(10) {
        let Some(id) = m["id"].as_str().filter(|s| s.len() <= 2048) else { continue };
        let (sender, title, at, unread) = match source {
            Source::Gmail => {
                let url = format!(
                    "{GMAIL}/{}?format=metadata&metadataHeaders=From&metadataHeaders=Subject&fields=internalDate,labelIds,payload(headers)",
                    url_encode(id)
                );
                let Some(bytes) = get(agent, access, &url, 65536)? else { continue };
                let msg: Value = serde_json::from_slice(&bytes)?;
                let values = |name: &'static str| {
                    msg["payload"]["headers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(move |h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                        .filter_map(|h| h["value"].as_str())
                };
                (
                    crate::invitations::sender(values("From").map(mailparse::addrparse)),
                    values("Subject").next().unwrap_or_default().chars().take(200).collect(),
                    msg["internalDate"].as_str().unwrap_or_default().parse()?,
                    msg["labelIds"].as_array().is_some_and(|l| l.iter().any(|x| x == "UNREAD")),
                )
            }
            Source::Outlook => (
                short(&m["from"]["emailAddress"]["address"]),
                short(&m["subject"]),
                m["receivedDateTime"].as_str().unwrap_or_default().parse::<Timestamp>()?.as_millisecond(),
                m["isRead"] == false,
            ),
            _ => unreachable!(),
        };
        result.push(super::widget::Header { sender, title, at, unread, source, id: id.into() });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_connection_time_survives_empty_polls() {
        let dir = std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap());
        let (v, _) = device::create(&dir).unwrap();
        let mut inbox = Inbox::default();
        let first = Timestamp::from_second(1000).unwrap();
        assert_eq!(connection_time(&v, Source::Gmail, &mut inbox, first).unwrap(), first);
        let mut restored = super::super::load(&v, Source::Gmail).unwrap().unwrap();
        assert_eq!(connection_time(&v, Source::Gmail, &mut restored, Timestamp::now()).unwrap(), first);
    }
    #[test]
    fn graph_mail_is_read_only() {
        assert!(!msoauth::SCOPES.contains(&MAIL_READ));
        assert_eq!(GRAPH_SCOPES, ["offline_access", "Mail.Read"]);
        let since = "2026-01-01T00:00:00Z".parse().unwrap();
        assert!(graph_list(since).contains("$filter=receivedDateTime%20ge%202026-01-01T00%3A00%3A00Z"));
        let page = serde_json::json!({"value":[
            {"id":"a/b+=","receivedDateTime":"2026-01-01T01:00:00Z"},
            {"id":"old","receivedDateTime":"2026-01-01T00:00:00Z"},
            {"id":"unseen-archived","receivedDateTime":"2025-12-31T23:59:59Z"}
        ]});
        let ids = unseen(&page, "value", &["old".into()], since);
        assert_eq!(ids.len(), 1);
        assert!(graph_message(&url_encode(&ids[0])).ends_with("/messages/a%2Fb%2B%3D/$value"));
    }
    #[test]
    fn gmail_mime_and_replay() {
        assert!(!oauth::SCOPES.contains(&READ));
        let since = Timestamp::from_millisecond(1234567).unwrap();
        assert!(gmail_list(since).ends_with("q=after%3A1234"));
        assert_eq!(gmail_raw(br#"{"internalDate":"1234567","raw":"SGk="}"#, since).unwrap().unwrap(), b"Hi");
        assert!(gmail_raw(br#"{"internalDate":"1234566","raw":"SGk="}"#, since).unwrap().is_none());
        let page = serde_json::json!({"messages":[{"id":"new"},{"id":"old"}]});
        assert_eq!(unseen(&page, "messages", &["old".into()], since), ["new"]);
    }
}
