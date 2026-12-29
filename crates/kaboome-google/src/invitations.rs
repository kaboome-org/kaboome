//! Untrusted iTIP and MIME enter through the same review boundary as folder edits.
use crate::device::{Res, keystore};
use kaboome_core::t;
use kaboome_core::{
    crypto::AwsLc,
    ics::{self, Prop},
    keystore::Keystore,
    meeting,
    model::{self, Item, Origin},
    vault::Vault,
};
use mailparse::{MailAddr, MailAddrList, MailHeader, MailHeaderMap, addrparse_header};

#[derive(Debug)]
pub(crate) struct PendingReview;

impl std::fmt::Display for PendingReview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("invite.pending"))
    }
}
impl std::error::Error for PendingReview {}

pub const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default, serde::Serialize)]
pub struct Import {
    pub staged: usize,
    pub links: Vec<Draft>,
}
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Draft {
    pub title: String,
    pub link: String,
    pub details: String,
    #[serde(default)]
    pub sender: String,
}

/// Who a mail is from, as it is shown beside the decision about its invitation:
/// `Name <address>`, rebuilt from the parsed header, so that the address at the
/// end is always the real one. The name is anyone's choice: only that gets
/// shorter. Without one clear sender it says so instead of picking one.
pub(crate) fn sender(from: impl IntoIterator<Item = Result<MailAddrList, mailparse::MailParseError>>) -> String {
    const MAX: usize = 200;
    let mut found = Vec::new();
    for list in from {
        let Ok(list) = list else { return t!("invite.senderUnclear") };
        for a in list.into_inner() {
            match a {
                MailAddr::Single(s) => found.push(s),
                MailAddr::Group(g) => found.extend(g.addrs),
            }
        }
    }
    // Reversed text could make an address read like another one.
    let hidden = |c: char| {
        c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
    };
    let odd = |c: char| hidden(c) || c.is_whitespace() || "<>()\",;:".contains(c);
    if found.iter().any(|s| s.addr.contains(odd) || s.addr.matches('@').count() != 1) {
        return t!("invite.senderUnclear");
    }
    // Of an address too long to be real, the end counts: the domain.
    let tail = |a: &str, max: usize| match a.chars().count() {
        n if n > max => format!("…{}", a.chars().skip(n - max + 1).collect::<String>()),
        _ => a.to_string(),
    };
    match found.as_slice() {
        [] => String::new(),
        [one] => {
            let address = tail(&one.addr, 150);
            let name = one.display_name.as_deref().unwrap_or_default();
            let name: String = name.chars().filter(|&c| !hidden(c) && !"<>\"".contains(c)).collect();
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let room = MAX - 4 - address.chars().count();
            match name.chars().count() {
                0 => address,
                n if n > room => format!("{}… <{address}>", name.chars().take(room).collect::<String>()),
                _ => format!("{name} <{address}>"),
            }
        }
        many => {
            let list = many.iter().take(3).map(|s| tail(&s.addr, 50)).collect::<Vec<_>>().join(", ");
            t!("invite.senders", n = many.len(), list = list)
        }
    }
}

/// The same from the headers of a mail; more than one `From` counts as several senders.
/// A mail without any is unclear: nothing else in it, like the organizer, can stand in.
pub(crate) fn header_sender(headers: &[MailHeader]) -> String {
    let sender = sender(headers.get_all_headers("From").into_iter().map(addrparse_header));
    if sender.is_empty() { t!("invite.senderUnclear") } else { sender }
}

pub fn import(v: &Vault, raw: &[u8]) -> Res<Import> {
    if raw.len() > MAX_BYTES {
        return Err(t!("invite.size").into());
    }
    let mut result = Import::default();
    if let Ok(s) = std::str::from_utf8(raw)
        && s.trim_start_matches('\u{feff}').trim_start().to_ascii_uppercase().starts_with("BEGIN:VCALENDAR")
    {
        result.staged = stage(v, s.trim_start_matches('\u{feff}').trim(), None, "")? as usize;
        return Ok(result);
    }
    let mail = mailparse::parse_mail(raw).map_err(|_| t!("invite.mime"))?;
    let sender = header_sender(&mail.headers);
    let mut calendar = false;
    let mut text = String::new();
    for part in mail.parts().filter(|p| p.subparts.is_empty()) {
        let ct = &part.ctype;
        let disp = part.get_content_disposition();
        if ct.mimetype == "text/calendar"
            || disp
                .params
                .get("filename")
                .or(ct.params.get("name"))
                .is_some_and(|s| s.to_ascii_lowercase().ends_with(".ics"))
        {
            calendar = true;
            result.staged += stage(
                v,
                &part.get_body().map_err(|_| t!("invite.mime"))?,
                ct.params.get("method").map(String::as_str),
                &sender,
            )? as usize;
        } else if matches!(ct.mimetype.as_str(), "text/plain" | "text/html") {
            text.push_str(&part.get_body().map_err(|_| t!("invite.mime"))?);
            text.push('\n');
        }
    }
    if !calendar && let Some(link) = meeting::find(&text) {
        let title = mail.headers.get_first_value("Subject").unwrap_or_else(|| "Meeting".into());
        let d = meeting::details(&link, &text);
        let mut lines = d.phones;
        if let Some(id) = d.id {
            lines.insert(0, format!("Meeting ID: {id}"));
        }
        result.links.push(Draft { title, link, sender, details: lines.join("\n") });
    }
    Ok(result)
}

pub fn schedule(v: &Vault, draft: Draft, start: jiff::Timestamp, end: jiff::Timestamp) -> Res<bool> {
    if meeting::provider(&draft.link).is_none()
        || end <= start
        || draft.title.len() + draft.details.len() + draft.link.len() > 16384
    {
        return Err(t!("invite.meeting").into());
    }
    let mut root = ics::Component::new("VCALENDAR");
    root.push(Prop::new("METHOD", "REQUEST"));
    let mut c = ics::Component::new("VEVENT");
    c.push_text("UID", &format!("link-{}-{}", start.as_second(), draft.link));
    c.push_text("SUMMARY", &draft.title);
    c.push_text("DESCRIPTION", &format!("{}\n{}", draft.link, draft.details));
    c.push(Prop::new("DTSTART", model::fmt_utc(start)));
    c.push(Prop::new("DTEND", model::fmt_utc(end)));
    root.children.push(c);
    stage(v, &ics::write(&root), None, &draft.sender)
}

fn stage(v: &Vault, s: &str, mime_method: Option<&str>, sender: &str) -> Res<bool> {
    // Bound nesting before building a recursively owned component tree.
    if s.lines().filter(|l| l.trim_start().to_ascii_uppercase().starts_with("BEGIN")).count() > 128 {
        return Err(t!("invite.components").into());
    }
    let root = ics::parse(s.trim())?;
    let method = root.value("METHOD").or(mime_method).unwrap_or("REQUEST").to_ascii_uppercase();
    if root.name != "VCALENDAR" || !matches!(method.as_str(), "REQUEST" | "UPDATE" | "CANCEL") {
        return Ok(false);
    }
    let mut events = root.children.into_iter().filter(|c| c.name == "VEVENT");
    let mut c = events.next().ok_or_else(|| t!("invite.event"))?;
    if events.next().is_some() || c.prop("RECURRENCE-ID").is_some() {
        return Err(t!("invite.series").into());
    }
    let original = c.text("UID").filter(|s| !s.trim().is_empty()).ok_or_else(|| t!("item.uidMissing"))?;
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let key = keys.opaque_id(&AwsLc, "invitation", &[original.trim()]);
    let uid = format!("invite-{key}");
    let cancel = method == "CANCEL" || c.value("STATUS").is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED"));
    let seq = c.value("SEQUENCE").unwrap_or("0").parse::<u32>().map_err(|_| t!("invite.sequence"))?;
    let stamp = c.value("DTSTAMP").unwrap_or("");
    if !stamp.is_empty()
        && (stamp.len() != 16
            || !stamp.is_ascii()
            || !stamp.ends_with('Z')
            || model::parse_time(c.prop("DTSTAMP").unwrap(), v.tz()).is_none())
    {
        return Err(t!("invite.stamp").into());
    }
    let version = format!("{seq:010}-{}-{stamp}", u8::from(cancel));
    let meta = format!("invitation.{key}");
    let _gate = v.exclusive();
    if v.meta(&format!("native.{key}"))?.is_some()
        || v.meta(&meta)?.is_some_and(|old| old.as_slice() >= version.as_bytes())
    {
        return Ok(false);
    }
    let snapshot = v.snapshot_shared()?;
    let previous = match snapshot.get(&uid) {
        Some(Item::Event(e)) if e.origin == Origin::Local && e.encrypt && e.account.is_private() => Some(e),
        Some(_) => return Ok(false),
        None => None,
    };
    if v.review()?.iter().any(|change| {
        change.key() == uid
            || matches!(change, kaboome_core::vault::Change::Invalid {before:Some(item),..} if item.uid()==uid)
    }) {
        return Err(PendingReview.into());
    }
    let mut changed = false;
    if cancel {
        if previous.is_some() {
            v.propose_delete(&uid)?;
            changed = true;
        }
    } else {
        let link = ["CONFERENCE", "URL", "LOCATION", "DESCRIPTION", "X-ALT-DESC"]
            .iter()
            .filter_map(|k| c.text(k))
            .find_map(|s| meeting::find(&s));
        if c.prop("DTEND").is_none()
            && let Some(duration) = c.value("DURATION")
        {
            let start =
                c.prop("DTSTART").and_then(|p| model::parse_time(p, v.tz())).ok_or_else(|| t!("invite.start"))?.0;
            let end = start
                .checked_add(model::parse_duration(duration).ok_or_else(|| t!("invite.duration"))?)
                .map_err(|_| t!("invite.duration"))?;
            c.push(Prop::new("DTEND", model::fmt_utc(end)));
        }
        c.children.clear();
        c.props.retain(|p| {
            matches!(
                p.name.as_str(),
                "SUMMARY"
                    | "LOCATION"
                    | "DESCRIPTION"
                    | "DTSTART"
                    | "DTEND"
                    | "RRULE"
                    | "EXDATE"
                    | "TRANSP"
                    | "ORGANIZER"
            )
        });
        c.push(Prop::new("UID", &uid));
        if let Some(url) = link {
            c.push(Prop::new("CONFERENCE", url));
        }
        let path = format!("calendars/private/{uid}.ics");
        let Item::Event(mut event) = Item::from_ics(&ics::write(&c), &path, v.tz())? else {
            return Err(t!("invite.invalid").into());
        };
        if let Some(url) = &event.conference {
            event.dial_in = meeting::details(url, &format!("{}\n{}", event.location, event.description));
        }
        let duplicate = v.current_items()?.values().any(|item| {
            let Item::Event(e) = item else { return false };
            if e.uid == uid || e.start != event.start {
                return false;
            }
            let same_title = !event.summary.is_empty() && e.summary == event.summary && e.end == event.end;
            let same_link = event.conference.as_ref().is_some_and(|url| {
                e.conference.as_ref() == Some(url) || e.description.contains(url) || e.location.contains(url)
            });
            same_title || same_link
        });
        if duplicate {
            return Ok(false);
        }
        if let Some(old) = previous {
            event.done.clone_from(&old.done);
            event.ticks.clone_from(&old.ticks);
            // The organizer may propose another time; the user's lock stays.
            event.fixed = old.fixed;
            if old != &event {
                v.propose_update(&Item::Event(event))?;
                changed = true;
            }
        } else {
            v.propose(&Item::Event(event))?;
            changed = true;
        }
    }
    if changed && cfg!(any(target_os = "android", test)) {
        crate::mail::widget::remember(v, &uid, sender)?;
    }
    v.set_meta(&meta, version.as_bytes())?;
    Ok(changed)
}

/// A provider may add the native copy days after a reviewed import.
/// Offer removal of the local copy once. Never modify the native event.
pub fn reconcile(v: &Vault) -> Res<()> {
    let _gate = v.exclusive();
    let snapshot = v.snapshot_shared()?;
    for (uid, item) in snapshot.iter() {
        let Some(key) = uid.strip_prefix("invite-") else { continue };
        let Item::Event(local) = item else { continue };
        if local.origin != Origin::Local || !local.encrypt || !local.account.is_private() {
            continue;
        }
        let Some(native) = v.meta(&format!("native.{key}"))? else { continue };
        let Some(Item::Event(provider)) = snapshot.get(std::str::from_utf8(&native)?) else { continue };
        let marker = format!("duplicate.{key}");
        if provider.origin == Origin::Google && v.meta(&marker)?.is_none() && v.review()?.is_empty() {
            v.propose_delete(uid)?;
            if cfg!(any(target_os = "android", test)) {
                crate::mail::widget::remember(v, uid, "")?;
            }
            v.set_meta(&marker, b"1")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vault() -> Vault {
        let path = std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap());
        crate::device::create(&path).unwrap().0
    }
    fn request(method: &str, seq: u32) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:../outside\r\nSEQUENCE:{seq}\r\nSUMMARY:Meeting {seq}\r\nDTSTART:20300101T100000Z\r\nDURATION:PT1H\r\nX-KABOOME-ENCRYPT:FALSE\r\nX-KABOOME-ORIGIN:google\r\nURL:https://zoom.us/j/123456789\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }
    #[test]
    fn the_sender_shown_is_the_one_in_the_header() {
        let of = |from: &str| {
            let v = vault();
            let mail = format!("{from}\r\nContent-Type: text/plain\r\n\r\nhttps://zoom.us/j/1234\r\n");
            let s = import(&v, mail.as_bytes()).unwrap().links.remove(0).sender;
            assert!(s.chars().count() <= 200, "{s}");
            s
        };
        assert_eq!(of("From: Pat <pat@example.org>"), "Pat <pat@example.org>");
        assert_eq!(of("From: \"Doe, Jane\" <jane@example.org>"), "Doe, Jane <jane@example.org>");
        assert_eq!(of("From: pat@example.org"), "pat@example.org");
        assert_eq!(of("From: =?utf-8?q?J=C3=B6rg?= <j@example.org>"), "Jörg <j@example.org>");
        // A name that looks like an address, short or long enough to push the real one out.
        assert_eq!(of("From: \"boss@example.org\" <x@evil.example>"), "boss@example.org <x@evil.example>");
        assert!(
            of(&format!("From: \"boss@example.org{}\" <x@evil.example>", " .".repeat(300)))
                .ends_with("… <x@evil.example>")
        );
        assert!(
            of("From: =?utf-8?q?Boss_=3Cboss=40example.org=3E?= <x@evil.example>")
                .ends_with("boss@example.org <x@evil.example>")
        );
        // Comments, long and with brackets.
        assert!(
            of(&format!("From: x@evil.example ({}boss@example.org . . .)", "p".repeat(300))).contains("x@evil.example")
        );
        for from in ["From: Boss <x@evil.example> (<boss@example.org>)", "From: x@evil.example (<boss@example.org>)"] {
            let s = of(from);
            assert!(s.contains("x@evil.example") && !s.ends_with("boss@example.org>"), "{s}");
        }
        // The end of the domain stays, and text cannot be turned around.
        assert!(of(&format!("From: Pat <pat@{}evil.example>", "a.".repeat(200))).ends_with(".evil.example>"));
        assert_eq!(of("From: \"Boss \u{202e}gro\" <x@evil.example>"), "Boss gro <x@evil.example>");
        // Several senders are named, not chosen from.
        for from in ["From: boss@example.org, X <x@evil.example>", "From: boss@example.org\r\nFrom: x@evil.example"] {
            let s = of(from);
            assert!(s.contains("boss@example.org, x@evil.example") && s != "boss@example.org, x@evil.example", "{s}");
        }
        assert_eq!(of("From: \"boss@example.org x\"@evil.example"), t!("invite.senderUnclear"));
        assert_eq!(of("Subject: none"), t!("invite.senderUnclear"));
    }
    #[test]
    fn lifecycle() {
        let mut v = vault();
        let raw = request("REQUEST", 1);
        let mime = format!("Content-Type: text/calendar; method=REQUEST\r\n\r\n{raw}");
        assert_eq!(import(&v, mime.as_bytes()).unwrap().staged, 1);
        assert!(v.snapshot().unwrap().is_empty());
        let keys = vec![v.review().unwrap()[0].key().to_owned()];
        assert!(keys[0].starts_with("invite-"));
        assert_eq!(import(&v, raw.as_bytes()).unwrap().staged, 0);
        assert!(import(&v, request("UPDATE", 2).as_bytes()).is_err());
        v.approve(&keys, false).unwrap();
        let Item::Event(e) = v.snapshot().unwrap().remove(&keys[0]).unwrap() else { panic!() };
        assert!(e.encrypt && e.origin == Origin::Local);
        assert_eq!(e.conference.unwrap(), "https://zoom.us/j/123456789");
        assert_eq!(import(&v, request("UPDATE", 2).as_bytes()).unwrap().staged, 1);
        v.approve(&keys, false).unwrap();
        assert_eq!(import(&v, raw.as_bytes()).unwrap().staged, 0);
        assert_eq!(import(&v, request("CANCEL", 3).as_bytes()).unwrap().staged, 1);
        v.reject(&keys).unwrap();
        assert_eq!(v.snapshot().unwrap().len(), 1);
    }
    #[test]
    fn a_new_version_of_an_invitation_keeps_the_fixed_time_mark() {
        let mut v = vault();
        import(&v, request("REQUEST", 1).as_bytes()).unwrap();
        let keys = vec![v.review().unwrap()[0].key().to_owned()];
        v.approve(&keys, false).unwrap();
        let Item::Event(mut e) = v.snapshot().unwrap().remove(&keys[0]).unwrap() else { panic!() };
        assert!(!e.fixed, "a mail cannot set it");
        e.fixed = true;
        v.save_user_item(&Item::Event(e), false).unwrap();
        let later = request("UPDATE", 2).replace("SUMMARY:", "SUMMARY:New ");
        assert_eq!(import(&v, later.as_bytes()).unwrap().staged, 1);
        v.approve(&keys, false).unwrap();
        let Item::Event(e) = v.snapshot().unwrap().remove(&keys[0]).unwrap() else { panic!() };
        assert!(e.fixed && e.summary.starts_with("New "), "{e:?}");
    }
    #[test]
    fn delayed_native_copy_only_proposes_removing_the_import() {
        let mut v = vault();
        import(&v, request("REQUEST", 1).as_bytes()).unwrap();
        let uid = v.review().unwrap()[0].key().to_owned();
        v.approve(std::slice::from_ref(&uid), false).unwrap();
        let Item::Event(mut native) = v.snapshot().unwrap().remove(&uid).unwrap() else { panic!() };
        native.uid = "private-native".into();
        native.origin = Origin::Google;
        native.encrypt = false;
        v.save_user_item(&Item::Event(native), false).unwrap();
        v.set_meta(&format!("native.{}", uid.strip_prefix("invite-").unwrap()), b"private-native").unwrap();
        reconcile(&v).unwrap();
        assert_eq!(v.review().unwrap()[0].key(), uid);
        assert_eq!(v.snapshot().unwrap().len(), 2);
        v.reject(&[uid]).unwrap();
        reconcile(&v).unwrap();
        assert!(v.review().unwrap().is_empty());
    }
    #[test]
    fn native_and_undated() {
        let v = vault();
        let key =
            keystore(&v).load(&AwsLc).unwrap().derive(&AwsLc).unwrap().opaque_id(&AwsLc, "invitation", &["../outside"]);
        v.set_meta(&format!("native.{key}"), b"1").unwrap();
        assert_eq!(import(&v, request("REQUEST", 1).as_bytes()).unwrap().staged, 0);
        let draft = import(&v, b"Subject: Lunch\r\n\r\nhttps://meet.google.com/abc-defg-hij").unwrap();
        assert_eq!(draft.links[0].title, "Lunch");
        assert!(v.review().unwrap().is_empty());
    }
}
