//! Sending has exactly one entry point, called by the visible composer's Send button.
//! No queue or retry. A timeout after submission has an unknown outcome.
use super::{client::Folder, *};
use crate::http::url_encode;
use lettre::{
    Address, Message, SmtpTransport, Transport, message::header::ContentType,
    transport::smtp::authentication::Credentials,
};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize)]
pub struct Smtp {
    host: String,
    port: u16,
    starttls: bool,
    user: String,
    password: Zeroizing<String>,
    from: String,
}
const SMTP: &str = "mail.imap.smtp";

#[derive(Deserialize)]
pub struct DraftMail {
    to: String,
    subject: String,
    text: String,
    reply: Option<(Folder, String)>,
}

fn address(s: &str) -> Res<Address> {
    if s.contains(['\r', '\n', '\0']) || s.len() > 320 {
        return Err(t!("mail.address").into());
    }
    s.trim().parse().map_err(|_| t!("mail.address").into())
}

fn transport(config: &Smtp) -> Res<SmtpTransport> {
    let builder = if config.starttls {
        SmtpTransport::starttls_relay(&config.host)?
    } else {
        SmtpTransport::relay(&config.host)?
    };
    Ok(builder
        .port(config.port)
        .timeout(Some(Duration::from_secs(30)))
        .credentials(Credentials::new(config.user.clone(), config.password.to_string()))
        .build())
}

pub fn configure(v: &Vault, config: Smtp) -> Res<()> {
    let mut i = client::account(v, Source::Imap)?;
    address(&config.from)?;
    if config.host.is_empty()
        || config.port == 0
        || config.user.is_empty()
        || config.password.is_empty()
        || !transport(&config)?.test_connection()?
    {
        return Err(t!("mail.smtp").into());
    }
    i.change(v, Source::Imap, |_| seal(v, SMTP, &config))
}

pub fn configured(v: &Vault) -> Res<bool> {
    Ok(v.meta(SMTP)?.is_some_and(|s| !s.is_empty()))
}

fn validate(d: &DraftMail) -> Res<Address> {
    if d.subject.chars().any(char::is_control)
        || d.subject.len() > 998
        || d.text.trim().is_empty()
        || d.text.len() > MAX_BYTES
    {
        return Err(t!("mail.draft").into());
    }
    address(&d.to)
}

fn message(d: &DraftMail, from: &str, parent: Option<&str>) -> Res<Message> {
    let to = validate(d)?;
    let mut builder = Message::builder()
        .from(address(from)?.into())
        .to(to.into())
        .subject(&d.subject)
        .header(ContentType::TEXT_PLAIN)
        .message_id(None);
    if let Some(mid) = parent
        .filter(|m| m.len() <= 500 && m.starts_with('<') && m.ends_with('>') && m.bytes().all(|b| b.is_ascii_graphic()))
    {
        builder = builder.in_reply_to(mid.to_owned()).references(mid.to_owned());
    }
    Ok(builder.body(d.text.clone())?)
}

// Refused and unreachable connections precede submission. A timeout or
// broken connection may also occur after DATA and remains ambiguous.
fn unreachable(mut cause: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::{Error, ErrorKind};
    loop {
        if let Some(io) = cause.downcast_ref::<Error>() {
            return matches!(
                io.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
                    | ErrorKind::AddrNotAvailable
            );
        }
        let Some(next) = cause.source() else {
            return false;
        };
        cause = next;
    }
}

pub fn send(v: &Vault, source: Source, draft: DraftMail) -> Res<()> {
    let to = validate(&draft)?;
    let mut i = client::account(v, source)?;
    let parent = match &draft.reply {
        Some((folder, id)) => Some(client::read(v, source, *folder, id.clone())?),
        None => None,
    };
    let reply = parent.as_ref().filter(|l| l.reply.eq_ignore_ascii_case(to.to_string().as_str()));
    let mid = reply.map(|l| l.message_id.as_str());
    if source == Source::Imap {
        let config: Smtp = unseal(v, SMTP)?.ok_or_else(|| t!("mail.smtp"))?;
        let message = message(&draft, &config.from, mid)?;
        let smtp = transport(&config)?;
        // Resolve, authenticate and verify TLS before there is any message
        // on the wire. A failed preflight has an unambiguous outcome.
        if !smtp.test_connection().map_err(|_| t!("mail.smtp"))? {
            return Err(t!("mail.smtp").into());
        }
        smtp.send(&message).map_err(|e| {
            if unreachable(&e) {
                t!("mail.smtp")
            } else if e.is_transient() || e.is_permanent() || e.is_tls() || e.is_client() {
                t!("mail.rejected")
            } else {
                t!("mail.sendFailed")
            }
        })?;
        return Ok(());
    }
    let (agent, access) = web::access(v, source, &mut i)?;
    let (url, body) = if source == Source::Gmail {
        let profile = "https://gmail.googleapis.com/gmail/v1/users/me/profile";
        let info: Value =
            serde_json::from_slice(&web::get(&agent, &access, profile, 65536)?.ok_or_else(|| t!("mail.address"))?)?;
        let from = info["emailAddress"].as_str().ok_or_else(|| t!("mail.address"))?;
        let raw = message(&draft, from, mid)?.formatted();
        let mut body = json!({"raw":data_encoding::BASE64URL_NOPAD.encode(&raw)});
        if let Some(letter) = reply {
            let url = format!("{}/{}?format=minimal&fields=threadId", web::GMAIL, url_encode(&letter.id));
            if let Some(bytes) = web::get(&agent, &access, &url, 65536)? {
                let info: Value = serde_json::from_slice(&bytes)?;
                if let Some(thread) = info["threadId"].as_str() {
                    body["threadId"] = json!(thread);
                }
            }
        }
        (format!("{}/send", web::GMAIL), body)
    } else {
        let mut msg = json!({"subject":draft.subject,"body":{"contentType":"Text","content":draft.text},
            "toRecipients":[{"emailAddress":{"address":to.to_string()}}]});
        if let Some(letter) = reply {
            // Supply the visible recipient; never introduce hidden Cc/Bcc recipients.
            let url = format!("{}/messages/{}/reply", web::GRAPH, url_encode(&letter.id));
            msg["ccRecipients"] = json!([]);
            (url, json!({"message":msg}))
        } else {
            (format!("{}/sendMail", web::GRAPH), json!({"message":msg,"saveToSentItems":true}))
        }
    };
    let result = agent
        .post(&url)
        .header("Authorization", format!("Bearer {}", access.token.as_str()))
        .send_json(body)
        .map_err(|_| t!("mail.sendFailed"))?;
    if result.status().is_client_error() {
        return Err(t!("mail.rejected").into());
    }
    if !result.status().is_success() {
        return Err(t!("mail.sendFailed").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_failure_and_unknown_delivery_are_distinct() {
        use std::io::{Error, ErrorKind};
        assert!(unreachable(&Error::from(ErrorKind::ConnectionRefused)));
        assert!(!unreachable(&Error::from(ErrorKind::TimedOut)));
        assert!(!unreachable(&Error::from(ErrorKind::ConnectionReset)));
    }
    #[test]
    fn preflight_errors_do_not_claim_submission() {
        let (v, _) = crate::device::create(&std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap())).unwrap();
        let s = Source::Imap;
        save(&v, s, &Inbox { full: true, ..Default::default() }).unwrap();
        let check = |to: &str| {
            let draft = DraftMail { to: to.into(), subject: "Hi".into(), text: "Hello".into(), reply: None };
            let err = send(&v, s, draft).unwrap_err();
            client::safe_error(s, err.as_ref())
        };
        assert_eq!(check("wrong"), t!("mail.address"));
        assert_eq!(check("hello@example.org"), t!("mail.smtp"));
    }
    #[test]
    fn only_a_visible_recipient_and_a_safe_reply_header() {
        let mut d =
            DraftMail {
                to: "test@example.org".into(), subject: "Grüße".into(), text: "Mon 10:00".into(), reply: None
            };
        let raw = message(&d, "from@example.org", Some("<thread@example.org>")).unwrap().formatted();
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("In-Reply-To: <thread@example.org>"));
        assert!(!text.contains("Bcc:"));
        let malicious = message(&d, "from@example.org", Some("<x>\r\nBcc: other@example.org")).unwrap().formatted();
        assert!(!String::from_utf8(malicious).unwrap().contains("Bcc:"));
        d.subject = "test\r\nBcc: other@example.org".into();
        assert!(validate(&d).is_err());
        assert!(address("someone@example.org,other@example.org").is_err());
        assert!(address("someone@example.org\n").is_err());
    }
}
