//! A separate OAuth grant, independent of the calendar login. Message bodies
//! are discarded after parsing. Only message IDs survive as a rolling cursor.
use super::{Inbox, Source, save};
use crate::{
    device::{self, Res},
    http::{self, url_encode},
    invitations::MAX_BYTES,
    msoauth, oauth,
};
use kaboome_core::{crypto::AwsLc, vault::Vault};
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
        Source::Imap => Err("Use IMAP settings".into()),
        Source::Gmail => Ok(oauth::login_scoped(&http::agent(), &device::client(v)?, &AwsLc, None, open, &[READ], &[])?.token),
    }
}

fn get(agent: &ureq::Agent, access: &oauth::AccessToken, url: &str, limit: usize) -> Res<Option<Vec<u8>>> {
    let mut response = agent.get(url).header("Authorization", format!("Bearer {}", access.token.as_str())).call()?;
    if response.status().as_u16() == 404 {
        return Ok(None);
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

fn gmail_raw(bytes: &[u8]) -> Res<Vec<u8>> {
    let json: Value = serde_json::from_slice(bytes)?;
    let encoded = json["raw"].as_str().ok_or("Missing MIME message")?;
    Ok(data_encoding::BASE64URL_NOPAD.decode(encoded.trim_end_matches('=').as_bytes())?)
}

fn unseen(page: &Value, field: &str, seen: &[String]) -> Vec<String> {
    page[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .filter(|id| !seen.iter().any(|old| old == id))
        .map(str::to_owned)
        .collect()
}

pub(super) fn poll(v: &Vault, source: Source, inbox: &mut Inbox) -> Res<()> {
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
            (
                access,
                format!("{GRAPH}/mailFolders/inbox/messages?$select=id&$orderby=receivedDateTime%20desc&$top=100"),
                "value",
            )
        }
        Source::Gmail => (
            oauth::refresh(&agent, &device::client(v)?, &inbox.secret)?,
            format!("{GMAIL}?labelIds=INBOX&maxResults=100"),
            "messages",
        ),
    };
    let bytes = get(&agent, &access, &list, 512 * 1024)?.ok_or("Inbox unavailable")?;
    let page: Value = serde_json::from_slice(&bytes)?;
    let mut ids = unseen(&page, field, &inbox.seen);
    // Bootstrap from the latest 25. Mark the older part of the window as
    // observed so it does not trickle into the calendar on subsequent syncs.
    if inbox.seen.is_empty() && ids.len() > 25 {
        inbox.seen.extend(ids.split_off(25));
    }
    for id in ids.into_iter().rev().take(25) {
        let escaped = url_encode(&id);
        let raw = match source {
            Source::Imap => unreachable!(),
            Source::Outlook => get(&agent, &access, &graph_message(&escaped), MAX_BYTES)?,

            Source::Gmail => get(&agent, &access, &format!("{GMAIL}/{escaped}?format=raw"), 2 * MAX_BYTES)?
                .map(|b| gmail_raw(&b))
                .transpose()?,
        };
        if let Some(raw) = raw.filter(|b| b.len() <= MAX_BYTES) {
            inbox.receive(v, &raw)?;
        } else {
            inbox.skipped += 1;
        }
        inbox.seen.push(id);
        if inbox.seen.len() > 256 {
            inbox.seen.remove(0);
        }
        save(v, source, inbox)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_mail_is_read_only() {
        assert!(!msoauth::SCOPES.contains(&MAIL_READ));
        assert_eq!(GRAPH_SCOPES, ["offline_access", "Mail.Read"]);
        let page = serde_json::json!({"value":[{"id":"a/b+="},{"id":"old"}]});
        let ids = unseen(&page, "value", &["old".into()]);
        assert_eq!(ids.len(), 1);
        assert!(graph_message(&url_encode(&ids[0])).ends_with("/messages/a%2Fb%2B%3D/$value"));
    }
    #[test]
    fn gmail_mime_and_replay() {
        assert!(!oauth::SCOPES.contains(&READ));
        assert_eq!(gmail_raw(br#"{"raw":"SGk="}"#).unwrap(), b"Hi");
        let page = serde_json::json!({"messages":[{"id":"new"},{"id":"old"}]});
        assert_eq!(unseen(&page, "messages", &["old".into()]), ["new"]);
    }
}
