//! Optional device-only inboxes. Only sealed state goes into the local database.
//!
//! A mail server may answer slowly or never, so nothing waits for one: no lock is held over
//! a request, neither the sync's nor the folder's gate. What came back is written in short
//! steps (`Inbox::change`), each on what is stored now, and only while the mailbox is still
//! the one the request was made for.
use crate::{
    device::{Res, keystore},
    invitations::{self, Draft, MAX_BYTES},
};
use kaboome_core::{
    crypto::{AwsLc, IvSequence, MasterKeys, Sealer},
    keystore::Keystore,
    vault::Vault,
};
pub mod client;
#[cfg(test)]
mod mock;
pub mod send;
mod tidy;
mod web;
pub mod widget;
use kaboome_core::t;
use serde::{Deserialize, Serialize};
use std::{
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};
pub use web::authorize;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Imap,
    Gmail,
    Outlook,
}
const SOURCES: &[Source] = &[Source::Imap, Source::Gmail, Source::Outlook];

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Outlook => "Outlook",
            Self::Gmail => "Gmail",
            Self::Imap => "IMAP",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Outlook => "mail.outlook",
            Self::Gmail => "mail.gmail",
            Self::Imap => "mail.imap",
        }
    }
}
#[derive(Serialize, Deserialize, Default)]
struct Inbox {
    #[serde(default)]
    full: bool,
    /// Another one for every connection the user makes, also to the same account. Empty for
    /// those from before this was kept.
    #[serde(default)]
    born: String,
    secret: Zeroizing<String>,
    host: String,
    port: u16,
    user: String,
    validity: u32,
    last: u32,
    #[serde(default)]
    seen: Vec<String>,
    #[serde(default)]
    connected_at: Option<jiff::Timestamp>,
    #[serde(default)]
    recent: Vec<widget::Header>,
    drafts: Vec<Draft>,
    #[serde(skip)]
    skipped: usize,
}
/// The user disconnected the mailbox, or connected it anew, while a request was under way.
#[derive(Debug)]
struct Gone;
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("mail.stale"))
    }
}
impl std::error::Error for Gone {}

impl Inbox {
    fn new(secret: Zeroizing<String>) -> Res<Inbox> {
        Ok(Inbox { secret, born: Vault::new_uid(&AwsLc)?, ..Default::default() })
    }

    /// Changes what is stored, in one step and without the network. `self` becomes what is
    /// stored now, with what the user did meanwhile (dismissed a link …). Nothing is
    /// written if `f` fails or the mailbox is gone.
    fn change<T>(&mut self, v: &Vault, source: Source, f: impl FnOnce(&mut Inbox) -> Res<T>) -> Res<T> {
        let _gate = v.exclusive();
        let mut now = load(v, source)?.filter(|now| now.born == self.born).ok_or(Gone)?;
        now.skipped = self.skipped;
        let result = f(&mut now)?;
        save(v, source, &now)?;
        *self = now;
        Ok(result)
    }
}

#[derive(Serialize)]
pub struct Status {
    pub source: Source,
    pub drafts: Vec<Draft>,
    pub full: bool,
}

/// All mail.* entries are sealed. Prepare the entire batch before changing
/// anything, including review records and inboxes that have no drafts.
pub(crate) fn reseal(v: &mut Vault, old: &MasterKeys, new: &MasterKeys) -> Res<()> {
    let (old, new) = (old.derive(&AwsLc)?, new.derive(&AwsLc)?);
    let ivs = IvSequence::new(&AwsLc)?;
    let from = Sealer { provider: &AwsLc, keys: &old, ivs: &ivs };
    let to = Sealer { provider: &AwsLc, keys: &new, ivs: &ivs };
    let mut updates = Vec::new();
    for key in v.meta_keys("mail.")? {
        let Some(bytes) = v.meta(&key)? else { continue };
        // A 0.1.0 rotation could leave the mailbox under an earlier key.
        // Leave inaccessible bytes intact. They must not lock out recovery.
        let Ok(envelope) = std::str::from_utf8(&bytes) else { continue };
        let raw = match from.open("mail", &key, envelope) {
            Ok(raw) => raw,
            Err(_) if to.open("mail", &key, envelope).is_ok() => continue,
            Err(kaboome_core::crypto::CryptoError::Provider(e)) => return Err(e.into()),
            Err(_) => continue,
        };
        let sealed = to.seal("mail", &key, &raw)?;
        updates.push((key, sealed));
    }
    Ok(v.set_meta_batch(&updates)?)
}

fn save(v: &Vault, source: Source, inbox: &Inbox) -> Res<()> {
    seal(v, source.key(), inbox)
}
fn seal(v: &Vault, key: &str, value: &impl Serialize) -> Res<()> {
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let sealer = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs };
    let raw = Zeroizing::new(serde_json::to_vec(value)?);
    let sealed = sealer.seal("mail", key, &raw)?;
    Ok(v.set_meta(key, sealed.as_bytes())?)
}
fn load(v: &Vault, source: Source) -> Res<Option<Inbox>> {
    unseal(v, source.key())
}
fn unseal<T: serde::de::DeserializeOwned>(v: &Vault, key: &str) -> Res<Option<T>> {
    // Not in the middle of a key rotation: the entry and the key have to match.
    let _gate = v.exclusive();
    let Some(bytes) = v.meta(key)?.filter(|b| !b.is_empty()) else { return Ok(None) };
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let sealer = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs };
    let raw = sealer.open("mail", key, std::str::from_utf8(&bytes)?)?;
    Ok(Some(serde_json::from_slice(&raw)?))
}
pub fn status(v: &Vault) -> Res<Vec<Status>> {
    let mut result = Vec::new();
    for &source in SOURCES {
        if let Some(inbox) = load(v, source)? {
            result.push(Status { source, drafts: inbox.drafts, full: inbox.full });
        }
    }
    Ok(result)
}
pub fn forget(v: &Vault, source: Source) -> Res<()> {
    let _gate = v.exclusive();
    client::purge(v, source)?;
    Ok(v.set_meta(source.key(), b"")?)
}
pub fn dismiss(v: &Vault, source: Source, link: &str) -> Res<()> {
    let _gate = v.exclusive();
    if let Some(mut inbox) = load(v, source)? {
        inbox.drafts.retain(|d| d.link != link);
        save(v, source, &inbox)?;
    }
    Ok(())
}

pub fn connect_imap(v: &Vault, host: String, port: u16, user: String, password: String) -> Res<()> {
    let inbox = Inbox { host, port, user, ..Inbox::new(Zeroizing::new(password))? };
    if inbox.user.is_empty() || inbox.secret.is_empty() || port == 0 {
        return Err(t!("mail.settings").into());
    }
    let mut session = connect(&inbox).map_err(|_| t!("mail.connect"))?;
    session.examine("INBOX").map_err(|_| t!("mail.inbox"))?;
    let _ = session.logout();
    let _gate = v.exclusive();
    client::purge(v, Source::Imap)?;
    save(v, Source::Imap, &inbox)
}

#[derive(Debug)]
struct LoginRejected;
impl std::fmt::Display for LoginRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("mail.login", source = "IMAP"))
    }
}
impl std::error::Error for LoginRejected {}

/// The connection to the server: TLS, in tests also the stand-in of `mock`.
trait Stream: std::io::Read + std::io::Write {}
impl<T: std::io::Read + std::io::Write> Stream for T {}
type Session = imap::Session<tidy::Tidy<Box<dyn Stream>>>;

fn connect(inbox: &Inbox) -> Res<Session> {
    #[cfg(test)]
    if inbox.host == mock::HOST {
        return login(mock::stream(inbox.port)?, inbox);
    }
    let socket = (inbox.host.as_str(), inbox.port)
        .to_socket_addrs()?
        .take(4)
        .find_map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(8)).ok())
        .ok_or("Connection failed")?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    login(Box::new(secure(&inbox.host, tidy::Patient::new(socket))?), inbox)
}

fn secure<S: Stream>(host: &str, socket: S) -> Res<impl Stream + use<S>> {
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())?;
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(rustls::StreamOwned::new(rustls::ClientConnection::new(config.into(), name)?, socket))
}

fn login(stream: Box<dyn Stream>, inbox: &Inbox) -> Res<Session> {
    let mut client = imap::Client::new(tidy::Tidy::new(stream));
    client.read_greeting()?;
    client.login(&inbox.user, inbox.secret.as_str()).map_err(|(error, _)| match error {
        imap::error::Error::No(_) => LoginRejected.into(),
        other => other.into(),
    })
}

impl Inbox {
    /// Recent headers for the widget, unless the user turned that off meanwhile.
    fn show(&mut self, v: &Vault, recent: Vec<widget::Header>) -> Res<()> {
        if widget::enabled(v)? {
            self.recent = recent;
        }
        Ok(())
    }

    fn receive(&mut self, v: &Vault, raw: &[u8]) -> Res<()> {
        let result = match invitations::import(v, raw) {
            Ok(result) => result,
            // Retry pending revisions and storage failures. A malformed message
            // must not permanently block later mail.
            Err(e) if e.is::<kaboome_core::vault::VaultError>() || !v.review()?.is_empty() => return Err(e),
            Err(_) => {
                self.skipped += 1;
                return Ok(());
            }
        };
        for draft in result.links {
            if !self.drafts.iter().any(|d| d.link == draft.link)
                && self.drafts.len() < 100
                && draft.title.len() + draft.link.len() < 8192
            {
                self.drafts.push(draft);
            }
        }
        Ok(())
    }
    fn imap(&mut self, v: &Vault) -> Res<()> {
        let mut session = connect(self)?;
        let folder = session.examine("INBOX")?;
        let validity = folder.uid_validity.ok_or("Missing UIDVALIDITY")?;
        if self.validity != validity {
            self.change(v, Source::Imap, |now| {
                (now.last, now.validity) = (0, validity);
                Ok(())
            })?;
        }
        if widget::enabled(v)? {
            match widget::imap_headers(&mut session, folder.exists, validity) {
                Ok(recent) => self.change(v, Source::Imap, |now| now.show(v, recent))?,
                // The widget must not stop the check for mail, but who knows how much of the
                // answer is still to come: with a new connection.
                Err(_) => {
                    session = connect(self)?;
                    session.examine("INBOX")?;
                }
            }
        }
        if folder.exists == 0 {
            return Ok(());
        }
        // Bootstrap with the latest 25 messages. Subsequent runs resume by UID,
        // including after expunges. BODY.PEEK never marks mail as read.
        let mut ids: Vec<u32> = if self.last == 0 {
            session
                .fetch(format!("{}:*", folder.exists.saturating_sub(24).max(1)), "UID")?
                .iter()
                .filter_map(|m| m.uid)
                .collect()
        } else {
            session
                .uid_search(format!("UID {}:*", self.last.saturating_add(1)))?
                .into_iter()
                .filter(|&id| id > self.last)
                .collect()
        };
        ids.sort_unstable();
        for id in ids.into_iter().take(25) {
            let messages =
                session.uid_fetch(id.to_string(), format!("(UID RFC822.SIZE BODY.PEEK[]<0.{}>)", MAX_BYTES + 1))?;
            let mail = messages.iter().find(|m| m.uid == Some(id)).and_then(|m| m.body());
            self.change(v, Source::Imap, |now| {
                if let Some(raw) = mail.filter(|raw| raw.len() <= MAX_BYTES) {
                    now.receive(v, raw)?;
                }
                now.last = id;
                Ok(())
            })?;
        }
        let _ = session.logout();
        Ok(())
    }
}
fn warning(source: Source, error: &(dyn std::error::Error + 'static), online: impl FnOnce() -> bool) -> Option<String> {
    let source = source.name();
    if error.is::<invitations::PendingReview>() {
        return Some(t!("mail.pending", source = source));
    }
    if error.downcast_ref::<crate::oauth::OAuthError>().is_some_and(|e| e.is_expired()) || error.is::<LoginRejected>() {
        return Some(t!("mail.login", source = source));
    }
    online().then(|| t!("mail.failed", source = source))
}

/// Looks for new mail in every connected mailbox. Takes as long as the servers do: never
/// call it with a lock held. Returns what the user should know.
pub fn poll(v: &Vault, online: impl Fn() -> bool) -> Vec<String> {
    let mut warnings = Vec::new();
    for &source in SOURCES {
        let mut run = || -> Res<()> {
            if let Some(mut inbox) = load(v, source)? {
                match source {
                    Source::Imap => inbox.imap(v)?,
                    Source::Gmail | Source::Outlook => web::poll(v, source, &mut inbox)?,
                }
                if inbox.skipped > 0 {
                    warnings.push(t!("mail.skipped", source = source.name(), count = inbox.skipped));
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            if error.is::<Gone>() {
                continue;
            }
            match warning(source, error.as_ref(), &online) {
                Some(message) => warnings.push(message),
                None => break, // Lost the network during sync. Retry on the next pass.
            }
        }
    }
    warnings
}

pub fn store_login(v: &Vault, source: Source, secret: Zeroizing<String>) -> Res<()> {
    let _gate = v.exclusive();
    client::purge(v, source)?;
    save(v, source, &Inbox { connected_at: Some(jiff::Timestamp::now()), ..Inbox::new(secret)? })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_is_quiet_and_warnings_name_the_source() {
        let offline = std::io::Error::from(std::io::ErrorKind::NetworkUnreachable);
        assert!(warning(Source::Imap, &offline, || false).is_none());
        assert_eq!(warning(Source::Imap, &LoginRejected, || true).unwrap(), t!("mail.login", source = "IMAP"));
        let login = crate::oauth::OAuthError("private diagnostic".into(), true, false);
        assert_eq!(warning(Source::Outlook, &login, || true).unwrap(), t!("mail.login", source = "Outlook"));
        assert_eq!(
            warning(Source::Gmail, &invitations::PendingReview, || true).unwrap(),
            t!("mail.pending", source = "Gmail")
        );
        assert_eq!(warning(Source::Imap, &offline, || true).unwrap(), t!("mail.failed", source = "IMAP"));
    }
    #[test]
    fn inbox_is_sealed_and_drafts_can_be_dismissed() {
        let dir = std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap());
        let (v, _) = crate::device::create(&dir).unwrap();
        let mut inbox = Inbox { secret: Zeroizing::new("test-password".into()), ..Default::default() };
        let raw = b"Subject: Lunch\r\n\r\nhttps://zoom.us/j/123456789";
        inbox.receive(&v, raw).unwrap();
        inbox.receive(&v, raw).unwrap();
        save(&v, Source::Imap, &inbox).unwrap();
        let stored = String::from_utf8(v.meta("mail.imap").unwrap().unwrap()).unwrap();
        assert!(!stored.contains("test-password") && !stored.contains("zoom.us"));
        let state = status(&v).unwrap();
        assert_eq!(state[0].drafts.len(), 1);
        dismiss(&v, Source::Imap, &state[0].drafts[0].link).unwrap();
        assert!(status(&v).unwrap()[0].drafts.is_empty());
        forget(&v, Source::Imap).unwrap();
        assert!(status(&v).unwrap().is_empty());
    }
}
