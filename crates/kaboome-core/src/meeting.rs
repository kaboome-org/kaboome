//! Derive join details locally, including from old snapshots. Never follow links.
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Zoom,
    Webex,
    Meet,
    Teams,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Details {
    pub id: Option<String>,
    pub phones: Vec<String>,
}

pub fn provider(link: &str) -> Option<Provider> {
    if link.contains(['\\', '\n', '\r', '\t', ' ']) {
        return None;
    }
    let u = Url::parse(link).ok()?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.port().is_some() {
        return None;
    }
    let host = u.domain()?;
    let domain = |d: &str| host == d || host.strip_suffix(d).is_some_and(|s| s.ends_with('.'));
    let path = u.path().to_ascii_lowercase();
    let has = |prefix: &str| path.strip_prefix(prefix).is_some_and(|s| !s.is_empty());
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new("^/[a-z]{3}-[a-z]{4}-[a-z]{3}/?$").unwrap());
    if host == "meet.google.com" && (CODE.is_match(&path) || has("/lookup/")) {
        Some(Provider::Meet)
    } else if (domain("zoom.us") || domain("zoom.com"))
        && (has("/j/") || has("/my/") || has("/s/") || has("/w/") || has("/wc/join/"))
    {
        Some(Provider::Zoom)
    } else if domain("webex.com")
        && (has("/meet/")
            || has("/join/")
            || path.ends_with("/j.php")
                && u.query_pairs().any(|(k, v)| k.eq_ignore_ascii_case("mtid") && !v.is_empty()))
    {
        Some(Provider::Webex)
    } else if matches!(host, "teams.microsoft.com" | "teams.live.com" | "teams.cloud.microsoft")
        && (has("/l/meetup-join/") || has("/meet/"))
    {
        Some(Provider::Teams)
    } else {
        None
    }
}

pub fn find(text: &str) -> Option<String> {
    static LINKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)https://[^\s<>"']+"#).unwrap());
    LINKS
        .find_iter(text)
        .map(|m| m.as_str().trim_end_matches(['.', ',', ')', ']', ';', '!', '}']).replace("&amp;", "&"))
        .find(|s| provider(s).is_some())
}

pub fn details(link: &str, text: &str) -> Details {
    static ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:meeting[- ]?(?:id|number|kennnummer|nummer)|access code|zugriffscode)\s*:?\s*([0-9][0-9 -]{4,24}[0-9])").unwrap()
    });
    static PHONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\+[1-9][0-9 ().-]{5,24}[0-9](?:,+[0-9,#*]+)?").unwrap());
    let id = ID.captures(text).map(|c| c[1].to_owned()).or_else(|| {
        let url = Url::parse(link).ok()?;
        let path = url.path().trim_matches('/');
        let value = match provider(link)? {
            Provider::Meet if !path.contains('/') => path,
            Provider::Teams if path.starts_with("meet/") => path.split('/').nth(1)?,
            Provider::Zoom => path.split('/').next_back()?,
            _ => return None,
        };
        (value.bytes().all(|b| b.is_ascii_digit()) || provider(link) == Some(Provider::Meet)).then(|| value.to_owned())
    });
    let mut phones = Vec::new();
    for m in PHONE.find_iter(text).take(12) {
        if !phones.iter().any(|s| s == m.as_str()) {
            phones.push(m.as_str().to_owned());
        }
    }
    Details { id, phones }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joins() {
        for (link, p) in [
            ("https://acme.zoom.us/j/123456789?pwd=A", Provider::Zoom),
            ("https://acme.webex.com/acme/j.php?MTID=x", Provider::Webex),
            ("https://meet.google.com/abc-defg-hij", Provider::Meet),
            ("https://teams.microsoft.com/l/meetup-join/19%3Ax/0?context=%7B", Provider::Teams),
        ] {
            assert_eq!(provider(link), Some(p));
            assert_eq!(find(&format!("Join ({link}).")).as_deref(), Some(link));
        }
        assert_eq!(
            find(r#"<a href="https://teams.live.com/meet/123?p=x&amp;b=y">join</a>"#).unwrap(),
            "https://teams.live.com/meet/123?p=x&b=y"
        );
        for bad in [
            "http://zoom.us/j/1",
            "https://zoom.us.evil.org/j/1",
            "https://evilzoom.us/j/1",
            "https://zoom.us@evil.org/j/1",
            "https://evil@zoom.us/j/1",
            "https://webex.com/help",
        ] {
            assert_eq!(find(bad), None);
        }
        let d = details("https://acme.webex.com/meet/jane", "Meeting-ID: 123 456 789\n+49 30 123456,,123#");
        assert_eq!(d.id.unwrap(), "123 456 789");
        assert_eq!(d.phones, ["+49 30 123456,,123#"]);
    }
}
