//! The page the browser shows after the sign-in, served from the loopback
//! redirect (Google and Microsoft): a small, self-contained HTML document in the
//! app's language and colours. No external resources; every inserted value is
//! escaped. A short inline script only tries to close the window after success,
//! the page works without it.

use kaboome_core::t;

/// What the page reports.
pub(crate) enum Page<'a> {
    /// Signed in.
    Done,
    /// The redirect arrived, but the token exchange waits for the network:
    /// the user should switch back to the app.
    Return,
    /// Something went wrong; the message is shown (escaped).
    Failed(&'a str),
}

/// The Kaboome logo (brand/logo.svg), drawn inline.
const LOGO: &str = r##"<svg class="logo" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" aria-hidden="true"><rect width="64" height="64" rx="15" fill="#4F3BE8"/><rect x="11" y="15" width="38" height="36" rx="7" fill="#FFF"/><rect x="11" y="15" width="38" height="9" rx="4" fill="#15131F"/><rect x="11" y="20" width="38" height="4" fill="#15131F"/><circle cx="30" cy="33" r="4.6" fill="#15131F"/><path d="M27.8 35 L32.2 35 L33.3 43.5 L26.7 43.5 Z" fill="#15131F"/><polygon points="48.0,37.0 49.9,43.4 55.8,40.2 52.6,46.1 59.0,48.0 52.6,49.9 55.8,55.8 49.9,52.6 48.0,59.0 46.1,52.6 40.2,55.8 43.4,49.9 37.0,48.0 43.4,46.1 40.2,40.2 46.1,43.4" fill="#FF6A3D" stroke="#4F3BE8" stroke-width="1.5" stroke-linejoin="round"/></svg>"##;

const ICON_OK: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
const ICON_RETURN: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 7l-5 5 5 5M5.5 12H19" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
const ICON_FAILED: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 6.5v7" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round"/><circle cx="12" cy="17.6" r="1.5" fill="currentColor"/></svg>"#;

/// Colours as in apps/desktop/src/app.css.
const STYLE: &str = "\
:root{--bg:#f8fafd;--surface:#fff;--line:#dadce0;--text:#1f1f1f;--soft:#5f6368;--accent:#0b57d0;\
--ok:#146c2e;--ok-soft:#e6f4ea;--danger:#b3261e;--danger-soft:#fce8e6;--accent-soft:#d3e3fd;color-scheme:light dark}\
@media (prefers-color-scheme:dark){:root{--bg:#131314;--surface:#1e1f20;--line:#3c4043;--text:#e3e3e3;--soft:#a8abaf;\
--accent:#a8c7fa;--ok:#6dd58c;--ok-soft:#0f5223;--danger:#f2b8b5;--danger-soft:#601410;--accent-soft:#0842a0}}\
*{box-sizing:border-box}\
html,body{margin:0;min-height:100%}\
body{display:flex;align-items:center;justify-content:center;min-height:100vh;padding:24px 16px;background:var(--bg);color:var(--text);\
font:15px/1.5 system-ui,-apple-system,\"Segoe UI\",Roboto,\"Helvetica Neue\",Arial,sans-serif}\
main{width:100%;max-width:420px;background:var(--surface);border:1px solid var(--line);border-radius:16px;\
padding:32px 28px;text-align:center;box-shadow:0 1px 2px rgb(60 64 67/30%),0 2px 6px 2px rgb(60 64 67/15%)}\
.brand{display:flex;align-items:center;justify-content:center;gap:10px;font-weight:600;font-size:17px;margin-bottom:28px}\
.logo{width:32px;height:32px}\
.icon{width:56px;height:56px;margin:0 auto 16px;border-radius:50%;display:flex;align-items:center;justify-content:center}\
.icon svg{width:30px;height:30px}\
.done .icon{background:var(--ok-soft);color:var(--ok)}\
.return .icon{background:var(--accent-soft);color:var(--accent)}\
.failed .icon{background:var(--danger-soft);color:var(--danger)}\
h1{font-size:22px;font-weight:600;margin:0 0 8px}\
p{margin:0;color:var(--soft)}\
.detail{margin:16px 0 0;padding:10px 12px;border-radius:8px;background:var(--danger-soft);color:var(--text);\
text-align:left;font-size:14px;overflow-wrap:anywhere}";

/// The whole HTML document. Language and texts follow the app language.
pub(crate) fn html(page: &Page) -> String {
    let (class, icon, title, hint) = match page {
        Page::Done => ("done", ICON_OK, t!("oauth.pageDoneTitle"), t!("oauth.pageDone")),
        Page::Return => ("return", ICON_RETURN, t!("oauth.pageReturnTitle"), t!("oauth.pageReturn")),
        Page::Failed(_) => ("failed", ICON_FAILED, t!("oauth.pageFailedTitle"), t!("oauth.pageFailed")),
    };
    let detail = match page {
        Page::Failed(e) => format!("<p class=\"detail\" role=\"alert\">{}</p>", escape(e)),
        _ => String::new(),
    };
    // Browsers only let a script close windows it opened, so this mostly does
    // nothing; the text already says the window can be closed.
    let close = match page {
        Page::Done => "<script>setTimeout(function(){window.close()},1500)</script>",
        _ => "",
    };
    let lang = match kaboome_core::i18n::lang() {
        kaboome_core::i18n::Lang::De => "de",
        kaboome_core::i18n::Lang::En => "en",
    };
    let title = escape(&title);
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title} · Kaboome</title><style>{STYLE}</style></head>\
         <body><main class=\"{class}\"><div class=\"brand\">{LOGO}<span>Kaboome</span></div>\
         <div class=\"icon\">{icon}</div><h1>{title}</h1><p>{hint}</p>{detail}</main>{close}</body></html>",
        hint = escape(&hint),
    )
}

/// The HTTP response with the page. Inline style and script only; nothing may
/// be loaded from elsewhere.
pub(crate) fn response(page: &Page) -> String {
    let body = html(page);
    format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Cache-Control: no-store\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Escapes text for HTML element content and attribute values.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(resp: &str) -> (&str, &str) {
        resp.split_once("\r\n\r\n").unwrap()
    }

    #[test]
    fn served_as_html_with_the_right_length() {
        for page in [Page::Done, Page::Return, Page::Failed("x")] {
            let resp = response(&page);
            let (head, body) = split(&resp);
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
            assert!(head.contains("\r\nContent-Type: text/html; charset=utf-8\r\n"), "{head}");
            assert!(head.contains("\r\nX-Content-Type-Options: nosniff\r\n"), "{head}");
            assert!(head.contains(&format!("\r\nContent-Length: {}\r\n", body.len())), "{head}");
            assert!(body.starts_with("<!doctype html>") && body.ends_with("</html>"));
        }
    }

    #[test]
    fn self_contained() {
        for page in [Page::Done, Page::Return, Page::Failed("x")] {
            let body = html(&page);
            for bad in ["http://", "https://", "src=", "href=", "@import", "url("] {
                // The SVG namespace is an identifier, not something loaded.
                let body = body.replace("xmlns=\"http://www.w3.org/2000/svg\"", "");
                assert!(!body.contains(bad), "{bad} in {body}");
            }
        }
    }

    #[test]
    fn the_error_is_escaped() {
        let evil = r#"<script>alert("x")</script> & 'y' <img src=x onerror=alert(1)>"#;
        let body = html(&Page::Failed(evil));
        assert!(!body.contains("<script>alert"), "{body}");
        assert!(!body.contains("<img"), "{body}");
        assert!(body.contains(
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;y&#39; &lt;img src=x onerror=alert(1)&gt;"
        ));
        // Only the success page has a script (the attempt to close the window).
        assert!(!body.contains("<script>"));
        assert!(html(&Page::Done).contains("window.close()"));
    }

    #[test]
    fn escape_leaves_plain_text_alone() {
        assert_eq!(escape("Anmeldung abgebrochen: access_denied – ä"), "Anmeldung abgebrochen: access_denied – ä");
        assert_eq!(escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&#39;");
    }
}
