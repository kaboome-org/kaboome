//! OAuth 2.0 against the Microsoft identity platform for a public desktop client
//! (no secret): authorization code with PKCE (S256) and a loopback redirect, then
//! refresh tokens. Microsoft rotates refresh tokens, so `refresh` hands back the
//! new one. Secrets are never logged or printed.
//!
//! Azure app registration: platform "Mobile and desktop applications", redirect
//! URI `http://localhost` (Microsoft ignores the port of localhost redirects, so
//! the ephemeral loopback port matches), "Allow public client flows" on, delegated
//! Graph permissions `Calendars.ReadWrite`, `User.Read`, `offline_access`.

use std::fmt;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use data_encoding::BASE64URL_NOPAD;
use kaboome_core::crypto::CryptoProvider;
use kaboome_core::t;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::http::url_encode;
use crate::oauth::{AccessToken, OAuthError, err, expired, random_b64, wait_for_code};

const LOGIN: &str = "https://login.microsoftonline.com";

/// Delegated scopes, as narrow as the features allow.
pub const SCOPES: &[&str] = &[
    // Refresh tokens.
    "offline_access",
    // Read and write events, create the hidden "Kaboome" data calendar.
    "Calendars.ReadWrite",
    // The signed-in user's address (`/me`).
    "User.Read",
];

/// Optional: suggest people the user works with (Graph `/me/people`) when
/// inviting. Requested only when the user turns it on; never required.
pub const PEOPLE_SCOPE: &str = "People.Read";

/// The scope without which nothing works (users may not untick it, but admins
/// can restrict consent).
const REQUIRED: &str = "Calendars.ReadWrite";

/// An app registration of type "Mobile and desktop applications" (public client).
#[derive(Clone, PartialEq, Eq)]
pub struct MsClient {
    pub client_id: String,
    /// `common`, `organizations`, `consumers`, a tenant GUID or a domain.
    pub tenant: String,
}

impl fmt::Debug for MsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MsClient({}, {})", self.client_id, self.tenant)
    }
}

#[derive(Deserialize)]
struct ClientFile {
    client_id: String,
    tenant: Option<String>,
}

impl MsClient {
    /// `{"client_id": "<GUID>", "tenant": "common"}`; `tenant` defaults to `common`.
    pub fn from_json(text: &str) -> Result<MsClient, OAuthError> {
        // Errors must not echo the content.
        let f: ClientFile =
            serde_json::from_str(text).map_err(|_| err("Microsoft client: not valid JSON with a client_id"))?;
        if !is_guid(&f.client_id) {
            return Err(err("Microsoft client: client_id is not a GUID"));
        }
        let tenant = f.tenant.unwrap_or_else(|| "common".to_owned());
        if !is_tenant(&tenant) {
            return Err(err("Microsoft client: invalid tenant"));
        }
        Ok(MsClient { client_id: f.client_id.to_ascii_lowercase(), tenant })
    }

    fn authorize_url(&self) -> String {
        format!("{LOGIN}/{}/oauth2/v2.0/authorize", self.tenant)
    }

    fn token_url(&self) -> String {
        format!("{LOGIN}/{}/oauth2/v2.0/token", self.tenant)
    }
}

fn is_guid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_tenant(s: &str) -> bool {
    (1..=253).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !s.starts_with(['.', '-'])
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    scope: Option<String>,
}

/// Opens the browser for consent and returns the refresh token. `extra`: optional
/// scopes (e.g. `PEOPLE_SCOPE`) asked for on top of the required ones.
pub fn login(
    agent: &ureq::Agent,
    client: &MsClient,
    p: &dyn CryptoProvider,
    login_hint: Option<&str>,
    extra: &[String],
    open_browser: &dyn Fn(&str) -> bool,
) -> Result<crate::oauth::Grant, OAuthError> {
    login_scoped(agent, client, p, login_hint, open_browser, SCOPES, REQUIRED, extra)
}

/// A login with its own scopes (e.g. the inbox, see `mail`), apart from the calendar's.
#[allow(clippy::too_many_arguments)]
pub(crate) fn login_scoped(
    agent: &ureq::Agent,
    client: &MsClient,
    p: &dyn CryptoProvider,
    login_hint: Option<&str>,
    open_browser: &dyn Fn(&str) -> bool,
    scopes: &[&str],
    required: &str,
    extra: &[String],
) -> Result<crate::oauth::Grant, OAuthError> {
    // Listen on 127.0.0.1, but name `localhost` in the redirect: that is what the
    // Azure portal lets one register for desktop apps (the port is ignored).
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| err(t!("oauth.loopback", error = e)))?;
    let redirect = format!("http://localhost:{}", listener.local_addr().map_err(|e| err(e.to_string()))?.port());

    let verifier = Zeroizing::new(random_b64(p, 64)?);
    let challenge = BASE64URL_NOPAD.encode(&p.sha256(verifier.as_bytes()));
    let state = random_b64(p, 24)?;
    let scope = scopes.iter().copied().chain(extra.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");

    let mut url = format!(
        "{}?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}\
         &code_challenge={challenge}&code_challenge_method=S256&state={state}&prompt=select_account",
        client.authorize_url(),
        url_encode(&client.client_id),
        url_encode(&redirect),
        url_encode(&scope),
    );
    if let Some(hint) = login_hint {
        url.push_str(&format!("&login_hint={}", url_encode(hint)));
    }
    if !open_browser(&url) {
        eprintln!("{}\n\n{url}\n", t!("oauth.openBrowser"));
    }

    let back = wait_for_code(&listener, &state)?;
    let code = back.code.clone();
    let exchange = || {
        let form = [
            ("client_id", client.client_id.as_str()),
            ("scope", scope.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", verifier.as_str()),
        ];
        let resp = token_request(agent, client, &form)?;
        let granted = resp.scope.as_deref().unwrap_or_default();
        if !has_scope(granted, required) {
            return Err(err(t!("oauth.missingScopes", scopes = required)));
        }
        let extra = extra.iter().filter(|s| has_scope(granted, s)).cloned().collect();
        let token =
            resp.refresh_token.map(Zeroizing::new).ok_or_else(|| err("Microsoft did not return a refresh token"))?;
        Ok(crate::oauth::Grant { token, extra })
    };
    back.exchange(exchange)
}

/// A fresh access token, and the rotated refresh token if Microsoft sent one
/// (the caller must store it: the old one may stop working).
pub fn refresh(
    agent: &ureq::Agent,
    client: &MsClient,
    refresh_token: &str,
) -> Result<(AccessToken, Option<Zeroizing<String>>), OAuthError> {
    refresh_for(agent, client, refresh_token, SCOPES)
}

/// Like `refresh`, for a token with exactly these scopes (e.g. `PEOPLE_SCOPE`,
/// kept apart so a withdrawn optional consent never breaks the calendar).
pub fn refresh_for(
    agent: &ureq::Agent,
    client: &MsClient,
    refresh_token: &str,
    scopes: &[&str],
) -> Result<(AccessToken, Option<Zeroizing<String>>), OAuthError> {
    let scope = scopes.join(" ");
    let form = [
        ("client_id", client.client_id.as_str()),
        ("scope", scope.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    let resp = token_request(agent, client, &form)?;
    let access = AccessToken {
        token: Zeroizing::new(resp.access_token),
        // Renew a minute early.
        expires: Instant::now() + Duration::from_secs(resp.expires_in.saturating_sub(60)),
    };
    let rotated = resp.refresh_token.filter(|r| r != refresh_token).map(Zeroizing::new);
    Ok((access, rotated))
}

/// Granted scopes come back as `Calendars.ReadWrite` or with the resource prefix
/// `https://graph.microsoft.com/Calendars.ReadWrite`.
fn has_scope(granted: &str, wanted: &str) -> bool {
    granted.split(' ').any(|s| s.rsplit('/').next().is_some_and(|s| s.eq_ignore_ascii_case(wanted)))
}

fn token_request(agent: &ureq::Agent, client: &MsClient, form: &[(&str, &str)]) -> Result<TokenResponse, OAuthError> {
    let mut resp =
        agent.post(&client.token_url()).send_form(form.iter().copied()).map_err(crate::oauth::request_err)?;
    let status = resp.status().as_u16();
    let text = Zeroizing::new(resp.body_mut().read_to_string().unwrap_or_default());
    if status != 200 {
        #[derive(Deserialize)]
        struct MsErr {
            error: Option<String>,
            /// `[50173]` etc.: AADSTS codes, safe to show (no secrets).
            error_codes: Option<Vec<u64>>,
        }
        let e = serde_json::from_str::<MsErr>(&text).ok();
        let code = e.as_ref().and_then(|e| e.error.clone()).unwrap_or_default();
        let aadsts = e.and_then(|e| e.error_codes).and_then(|c| c.first().copied());
        let code = match aadsts {
            Some(n) => format!("{code} AADSTS{n}"),
            None => code,
        };
        return Err(if code.starts_with("invalid_grant") || code.starts_with("interaction_required") {
            expired()
        } else {
            err(t!("oauth.rejected", status = status, code = code))
        });
    }
    serde_json::from_str(&text).map_err(|_| err(t!("oauth.unexpected")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    #[test]
    fn client_json_is_validated() {
        let c = MsClient::from_json(&format!(r#"{{"client_id": "{ID}"}}"#)).unwrap();
        assert_eq!((c.client_id.as_str(), c.tenant.as_str()), (ID, "common"));
        let c =
            MsClient::from_json(&format!(r#"{{"client_id": "{ID}", "tenant": "contoso.onmicrosoft.com"}}"#)).unwrap();
        assert_eq!(c.token_url(), "https://login.microsoftonline.com/contoso.onmicrosoft.com/oauth2/v2.0/token");
        assert!(c.authorize_url().ends_with("/contoso.onmicrosoft.com/oauth2/v2.0/authorize"));

        for bad in [
            r#"{"client_id": "secret-value-xyz"}"#.to_owned(),
            r#"{"client_id": "0f1e2d3c4b5a69788796a5b4c3d2e1f0"}"#.to_owned(),
            format!(r#"{{"client_id": "{ID}", "tenant": "evil.example/x?"}}"#),
            format!(r#"{{"client_id": "{ID}", "tenant": ""}}"#),
            "not json secret-value-xyz".to_owned(),
        ] {
            let e = MsClient::from_json(&bad).unwrap_err();
            assert!(!e.0.contains("secret-value-xyz") && !e.0.contains("evil"), "no echo: {e}");
        }
    }

    #[test]
    fn granted_scopes_with_or_without_resource() {
        assert!(has_scope(
            "https://graph.microsoft.com/Calendars.ReadWrite https://graph.microsoft.com/User.Read",
            REQUIRED
        ));
        assert!(has_scope("openid calendars.readwrite offline_access", REQUIRED));
        assert!(!has_scope("Calendars.Read User.Read", REQUIRED));
        assert!(!has_scope("", REQUIRED));
    }
}
