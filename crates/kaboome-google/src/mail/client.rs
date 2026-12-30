//! Device-only mail reader. Keep the calendar importer and its cursor independent.
//! No HTML reaches a WebView. Fetch bounded MIME only after a message is selected.
pub use super::web::authorize_full;
pub mod actions;
use super::{widget::Header, *};
use crate::http::url_encode;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use mailparse::MailHeaderMap;
use std::cell::RefCell;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Folder {
    Inbox,
    Archive,
    Sent,
    Trash,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Page {
    pub rows: Vec<Header>,
    pub next: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Letter {
    pub id: String,
    pub text: String,
    pub reply: String,
    pub message_id: String,
    pub meeting: Option<String>,
    pub calendar: bool,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    page: Page,
    letters: Vec<Letter>,
}

fn key(source: Source, folder: Folder) -> String {
    format!(
        "{}.folder.{}",
        source.key(),
        match folder {
            Folder::Inbox => "inbox",
            Folder::Sent => "sent",
            Folder::Archive => "archive",
            Folder::Trash => "trash",
        }
    )
}

pub(super) fn purge(v: &Vault, source: Source) -> Res<()> {
    for k in v.meta_keys(&format!("{}.", source.key()))? {
        v.set_meta(&k, b"")?;
    }
    Ok(())
}

pub fn enable(v: &Vault, source: Source, grant: Option<Zeroizing<String>>) -> Res<()> {
    let _gate = v.exclusive();
    let mut account = match (source, grant) {
        (Source::Imap, None) => load(v, source)?.ok_or_else(|| t!("mail.settings"))?,
        (Source::Gmail | Source::Outlook, Some(secret)) => {
            // The account picker may have selected a different mailbox.
            purge(v, source)?;
            Inbox { connected_at: Some(jiff::Timestamp::now()), ..Inbox::new(secret)? }
        }
        _ => return Err(t!("mail.settings").into()),
    };
    account.full = true;
    save(v, source, &account)
}

pub(super) fn account(v: &Vault, source: Source) -> Res<Inbox> {
    load(v, source)?.filter(|i| i.full).ok_or_else(|| t!("mail.consent").into())
}

fn cache(v: &Vault, source: Source, folder: Folder) -> Res<Cache> {
    Ok(unseal(v, &key(source, folder))?.unwrap_or_default())
}

fn mailbox(session: &mut Session, folder: Folder) -> Res<String> {
    if folder == Folder::Inbox {
        return Ok("INBOX".into());
    }
    let names = match folder {
        Folder::Sent => ["Sent", "Sent Items", "Sent Messages"],
        Folder::Trash => ["Trash", "Deleted Items", "Deleted Messages"],
        _ => ["Archive", "Archives", "All Mail"],
    };
    let list = session.list(None, Some("*"))?;
    let attr = format!("\\{}", names[0]);
    let found = list
        .iter()
        .find(|f| {
            f.attributes()
                .iter()
                .any(|a| matches!(a,imap::types::NameAttribute::Custom(s) if s.eq_ignore_ascii_case(&attr)))
        })
        .or_else(|| list.iter().find(|f| names.iter().any(|n| n.eq_ignore_ascii_case(f.name()))));
    Ok(found.ok_or_else(|| t!("mail.folder"))?.name().to_owned())
}

const PAGE: usize = 20;
fn imap_page(i: &Inbox, folder: Folder, cursor: &str) -> Res<Page> {
    let mut session = connect(i)?;
    let name = mailbox(&mut session, folder)?;
    let info = session.examine(&name)?;
    let validity = info.uid_validity.ok_or_else(|| t!("mail.folder"))?;
    let end = cursor.parse::<u32>().unwrap_or(info.exists).min(info.exists);
    if end == 0 {
        return Ok(Page::default());
    }
    let start = end.saturating_sub(PAGE as u32 - 1).max(1);
    let msgs = session.fetch(format!("{start}:{end}"), "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER]<0.16384>)")?;
    let rows = msgs
        .iter()
        .rev()
        .filter_map(|m| {
            let (headers, _) = mailparse::parse_headers(m.header()?).ok()?;
            let get = |name| headers.get_first_value(name).unwrap_or_default().chars().take(300).collect();
            Some(Header {
                imap_uid: None,
                source: Source::Imap,
                id: format!("{validity}:{}", m.uid?),
                sender: if folder == Folder::Sent { get("To") } else { invitations::header_sender(&headers) },
                title: get("Subject"),
                at: m.internal_date()?.timestamp_millis(),
                unread: !m.flags().contains(&imap::types::Flag::Seen),
            })
        })
        .collect();
    Ok(Page { rows, next: (start > 1).then(|| (start - 1).to_string()) })
}

pub fn list(v: &Vault, source: Source, folder: Folder, refresh: bool, more: bool) -> Res<Page> {
    let mut i = account(v, source)?;
    let data = cache(v, source, folder)?;
    if !refresh {
        return Ok(data.page);
    }
    let cursor = if more { data.page.next.as_deref().ok_or_else(|| t!("mail.folder"))? } else { "" };
    let mut page = match source {
        Source::Imap => imap_page(&i, folder, cursor)?,
        _ => {
            let (agent, token) = web::access(v, source, &mut i)?;
            web::headers(&agent, &token, source, folder, PAGE, cursor)?
        }
    };
    i.change(v, source, |_| {
        let mut data = cache(v, source, folder)?;
        if more {
            page.rows.retain(|r| !data.page.rows.iter().any(|old| old.id == r.id));
            data.page.rows.extend(page.rows);
            data.page.next = page.next;
        } else {
            data.page = page;
        }
        data.letters.retain(|l| data.page.rows.iter().any(|r| r.id == l.id));
        seal(v, &key(source, folder), &data)?;
        Ok(data.page)
    })
}

fn imap_id(id: &str, validity: Option<u32>) -> Res<u32> {
    if let Some((v, uid)) = id.split_once(':')
        && validity.is_some()
        && v.parse::<u32>().ok() == validity
        && let Ok(n) = uid.parse::<u32>()
        && n > 0
    {
        return Ok(n);
    }
    Err(t!("mail.stale").into())
}

fn mime(v: &Vault, source: Source, folder: Folder, id: &str) -> Res<Vec<u8>> {
    let mut i = account(v, source)?;
    let data = cache(v, source, folder)?;
    if !data.page.rows.iter().any(|h| h.id == id) {
        return Err(t!("mail.stale").into());
    }
    let raw = match source {
        Source::Imap => {
            let mut session = connect(&i)?;
            let name = mailbox(&mut session, folder)?;
            let uid = imap_id(id, session.examine(name)?.uid_validity)?;
            let messages = session.uid_fetch(uid.to_string(), format!("(UID BODY.PEEK[]<0.{}>)", MAX_BYTES + 1))?;
            messages.iter().find(|m| m.uid == Some(uid)).and_then(|m| m.body()).map(Vec::from)
        }
        _ => {
            let (agent, access) = web::access(v, source, &mut i)?;
            let id = url_encode(id);
            if source == Source::Gmail {
                let url = format!("{}/{}?format=raw", web::GMAIL, id);
                let bytes = web::get(&agent, &access, &url, 2 * MAX_BYTES)?.ok_or_else(|| t!("mail.stale"))?;
                web::gmail_raw(&bytes, jiff::Timestamp::MIN)?
            } else {
                web::get(&agent, &access, &web::graph_message(&id), MAX_BYTES)?
            }
        }
    };
    raw.filter(|b| b.len() <= MAX_BYTES).ok_or_else(|| t!("mail.stale").into())
}

#[derive(Default)]
struct Text {
    out: RefCell<String>,
    hidden: RefCell<Vec<String>>,
    href: RefCell<Option<String>>,
}
impl TokenSink for Text {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let mut hidden = self.hidden.borrow_mut();
                // Raw text can contain strings that look like opening tags.
                // Only the matching closing tag ends these elements.
                if let Some(raw) = hidden.last().filter(|s| s.as_str() != "template") {
                    if tag.kind == TagKind::EndTag && raw == name {
                        hidden.pop();
                    }
                } else if matches!(name, "style" | "script" | "template" | "title") {
                    if tag.kind == TagKind::StartTag {
                        hidden.push(name.to_owned());
                    } else if hidden.last().is_some_and(|last| last == name) {
                        hidden.pop();
                    }
                } else if hidden.is_empty() {
                    match name {
                        "a" if tag.kind == TagKind::StartTag => {
                            *self.href.borrow_mut() = tag
                                .attrs
                                .iter()
                                .find(|a| &*a.name.local == "href")
                                .map(|a| a.value.trim())
                                .filter(|s| {
                                    let lower = s.to_ascii_lowercase();
                                    (lower.starts_with("https://") || lower.starts_with("http://"))
                                        && !s.chars().any(char::is_control)
                                })
                                .map(str::to_owned);
                        }
                        "a" => {
                            if let Some(url) = self.href.take() {
                                self.out.borrow_mut().push_str(&format!(" <{url}>"));
                            }
                        }
                        "p" | "div" | "br" | "li" | "tr" => self.out.borrow_mut().push('\n'),
                        _ => (),
                    }
                }
            }
            Token::CharacterTokens(t) if self.hidden.borrow().is_empty() => self.out.borrow_mut().push_str(&t),
            _ => (),
        }
        TokenSinkResult::Continue
    }
}
fn plain(html: &str) -> String {
    let q = BufferQueue::default();
    q.push_back(html.into());
    let tok = Tokenizer::new(Text::default(), Default::default());
    let _ = tok.feed(&q);
    tok.end();
    tok.sink.out.into_inner()
}

fn parse(id: String, raw: &[u8]) -> Res<Letter> {
    let m = mailparse::parse_mail(raw)?;
    let get = |k| m.headers.get_first_value(k).unwrap_or_default();
    let address = |k| mailparse::addrparse(&get(k)).ok()?.extract_single_info().map(|a| a.addr);
    let reply = address("Reply-To").or_else(|| address("From")).unwrap_or_default();
    let mut text = None;
    let mut html = None;
    let mut calendar = false;
    for part in m.parts().filter(|p| p.subparts.is_empty()) {
        let d = part.get_content_disposition();
        if part.ctype.mimetype == "text/calendar"
            || d.params
                .get("filename")
                .or(part.ctype.params.get("name"))
                .is_some_and(|s| s.to_ascii_lowercase().ends_with(".ics"))
        {
            calendar = true;
        }
        if d.disposition == mailparse::DispositionType::Attachment {
            continue;
        }
        match part.ctype.mimetype.as_str() {
            "text/plain" if text.is_none() => text = part.get_body().ok(),
            "text/html" if html.is_none() => html = part.get_body().ok(),
            _ => (),
        }
    }
    let html = html.as_deref().map(plain);
    let text = text.filter(|s| !s.trim().is_empty()).or_else(|| html.clone()).unwrap_or_default();
    let meeting = kaboome_core::meeting::find(&text).or_else(|| html.as_deref().and_then(kaboome_core::meeting::find));
    let mut chars = text.chars();
    let text = chars.by_ref().take(65536).collect();
    Ok(Letter { id, text, meeting, reply, message_id: get("Message-ID"), calendar, truncated: chars.next().is_some() })
}

pub fn safe_error(source: Source, e: &(dyn std::error::Error + 'static)) -> String {
    if let Some(msg) = warning(source, e, || false) {
        return msg;
    }
    let text = e.to_string();
    for known in [
        t!("mail.address"),
        t!("mail.draft"),
        t!("mail.smtp"),
        t!("mail.rejected"),
        t!("mail.sendFailed"),
        t!("mail.settings"),
        t!("mail.consent"),
        t!("mail.folder"),
        t!("mail.stale"),
    ] {
        if text == known {
            return known;
        }
    }
    t!("mail.operation", source = source.name())
}

pub fn cached(v: &Vault, source: Source, folder: Folder, id: &str) -> Res<Option<Letter>> {
    account(v, source)?;
    Ok(cache(v, source, folder)?.letters.into_iter().find(|l| l.id == id))
}

pub fn read(v: &Vault, source: Source, folder: Folder, id: String) -> Res<Letter> {
    let mut i = account(v, source)?;
    if let Some(l) = cache(v, source, folder)?.letters.into_iter().find(|l| l.id == id) {
        return Ok(l);
    }
    let letter = parse(id.clone(), &mime(v, source, folder, &id)?)?;
    i.change(v, source, |_| {
        let mut data = cache(v, source, folder)?;
        data.letters.retain(|l| l.id != id);
        if data.letters.len() >= 20 {
            data.letters.remove(0);
        }
        data.letters.push(letter.clone());
        seal(v, &key(source, folder), &data)
    })?;
    Ok(letter)
}

pub fn propose(v: &Vault, source: Source, folder: Folder, id: &str) -> Res<invitations::Import> {
    let mut i = account(v, source)?;
    let raw = mime(v, source, folder, id)?;
    i.change(v, source, |_| invitations::import(v, &raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn html_visibility_and_inert_links() {
        let html = |body: &str| parse("1".into(), format!("Content-Type: text/html\r\n\r\n{body}").as_bytes()).unwrap();
        let l = html("<html><head><style>a{}</style><title>TITLE</title><body><p>Hello</p></body>");
        assert!(l.text.contains("Hello") && !l.text.contains("TITLE"));
        let l = html(r#"<a href="https://zoom.us/j/1234567890">Join</a><a href="javascript:bad">no</a>"#);
        assert!(l.text.contains("Join <https://zoom.us/j/1234567890>") && !l.text.contains("javascript"));
        assert!(l.meeting.is_some());
        assert_eq!(plain(r#"<script>const s = "<style>";</script>Visible"#), "Visible");
        let body = b"Content-Type: multipart/alternative; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nJoin us\r\n--x\r\nContent-Type: text/html\r\n\r\n<a href='https://zoom.us/j/1234567890'>Join us</a>\r\n--x--\r\n";
        let letter = parse("1".into(), body).unwrap();
        assert_eq!(letter.text.trim(), "Join us");
        assert!(letter.meeting.is_some());
    }
    #[test]
    fn inert_reader_and_uid_scope() {
        let l=parse("1".into(),b"From: Sam <sam@example.org>\r\nContent-Type: text/html\r\n\r\n<div>Hello &amp; welcome</div><script>remote()</script><img src='https://tracker.example'>").unwrap();
        assert_eq!(l.text.trim(), "Hello & welcome");
        assert_eq!(l.reply, "sam@example.org");
        assert!(imap_id("2:3", Some(3)).is_err());
        assert!(imap_id("2:1:*", Some(2)).is_err());
        assert_eq!(imap_id("2:3", Some(2)).unwrap(), 3);
    }
    #[test]
    fn cache_is_sealed_local_and_removed_on_disconnect() {
        let (v, _) = crate::device::create(&std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap())).unwrap();
        let s = Source::Gmail;
        store_login(&v, s, Zeroizing::new("mock".into())).unwrap();
        assert!(list(&v, s, Folder::Inbox, false, false).is_err());
        enable(&v, s, Some(Zeroizing::new("full".into()))).unwrap();
        let key = key(s, Folder::Inbox);
        seal(
            &v,
            &key,
            &Cache {
                page: Page::default(),
                letters: vec![parse("1".into(), b"Subject: hi\r\n\r\nprivate message").unwrap()],
            },
        )
        .unwrap();
        assert!(!String::from_utf8(v.meta(&key).unwrap().unwrap()).unwrap().contains("private message"));
        assert_eq!(read(&v, s, Folder::Inbox, "1".into()).unwrap().text, "private message");
        assert!(v.snapshot().unwrap().is_empty());
        forget(&v, s).unwrap();
        assert!(cache(&v, s, Folder::Inbox).unwrap().letters.is_empty());
    }
}
