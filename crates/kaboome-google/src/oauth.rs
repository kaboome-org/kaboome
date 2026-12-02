//! OAuth 2.0 for installed apps: authorization code with PKCE (S256) and a
//! loopback redirect, then refresh tokens. Secrets are never logged or printed.

use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use data_encoding::BASE64URL_NOPAD;
use kaboome_core::crypto::CryptoProvider;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::http::{url_decode, url_encode};
use kaboome_core::t;


/// Scopes, as narrow as the features allow.
pub const SCOPES: &[&str] = &[
    // Read and write events (native events, blockers, records).
    "https://www.googleapis.com/auth/calendar.events",
    // Create the hidden "Kaboome" data calendar.
    "https://www.googleapis.com/auth/calendar.app.created",
    // Find the data calendar on a second device and hide it in the calendar list.
    "https://www.googleapis.com/auth/calendar.calendarlist",
];

/// The message, and whether the grant is gone (expired or revoked): then only a
/// new sign-in helps.
#[derive(Debug)]
pub struct OAuthError(pub String, pub bool);

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OAuthError {}

pub(crate) fn err(msg: impl Into<String>) -> OAuthError {
    OAuthError(msg.into(), false)
}

/// The refresh token no longer works (`invalid_grant`).
pub(crate) fn expired() -> OAuthError {
    OAuthError(t!("oauth.expired"), true)
}

impl OAuthError {
    pub fn is_expired(&self) -> bool {
        self.1
    }
}

/// Marker next to a stored login: its grant was rejected, a new sign-in is due.
/// The UI offers "sign in again" while it exists; a new login removes it.
pub fn expired_marker(token_path: &Path) -> PathBuf {
    let mut p = token_path.as_os_str().to_owned();
    p.push(".expired");
    PathBuf::from(p)
}

/// Sets the marker (best effort: the error itself still reaches the user).
pub(crate) fn note_expired(token_path: &Path) {
    let _ = std::fs::write(expired_marker(token_path), b"");
}

/// The downloaded `client_secret_….json` of a "Desktop app" client.
pub struct Client {
    pub client_id: String,
    client_secret: Zeroizing<String>,
    auth_uri: String,
    token_uri: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Client({}, <secret>)", self.client_id)
    }
}

#[derive(Deserialize)]
struct ClientFile {
    installed: Option<ClientFields>,
}

#[derive(Deserialize)]
struct ClientFields {
    client_id: String,
    client_secret: String,
    auth_uri: String,
    token_uri: String,
}

impl Client {
    pub fn load(path: &Path) -> Result<Client, OAuthError> {
        let text = Zeroizing::new(
            std::fs::read_to_string(path).map_err(|e| err(t!("oauth.clientFile", path = path.display(), error = e)))?,
        );
        Client::from_json(&text)
    }

    /// The content of a `client_secret_….json`, e.g. built into the app.
    pub fn from_json(text: &str) -> Result<Client, OAuthError> {
        // Errors must not echo the file content.
        let file: ClientFile =
            serde_json::from_str(text).map_err(|_| err(t!("oauth.clientJson")))?;
        let f = file.installed.ok_or_else(|| err(t!("oauth.clientType")))?;
        for uri in [&f.auth_uri, &f.token_uri] {
            if !uri.starts_with("https://accounts.google.com/") && !uri.starts_with("https://oauth2.googleapis.com/") {
                return Err(err(t!("oauth.clientUri")));
            }
        }
        Ok(Client {
            client_id: f.client_id,
            client_secret: Zeroizing::new(f.client_secret),
            auth_uri: f.auth_uri,
            token_uri: f.token_uri,
        })
    }
}

#[cfg(test)]
impl Client {
    pub(crate) fn for_tests() -> Client {
        Client {
            client_id: "test".into(),
            client_secret: Zeroizing::new(String::new()),
            auth_uri: String::new(),
            token_uri: String::new(),
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    scope: Option<String>,
}

pub struct AccessToken {
    pub token: Zeroizing<String>,
    pub expires: Instant,
}

/// Opens the browser for consent and returns the refresh token.
pub fn login(
    agent: &ureq::Agent,
    client: &Client,
    p: &dyn CryptoProvider,
    login_hint: Option<&str>,
    open_browser: &dyn Fn(&str) -> bool,
) -> Result<Zeroizing<String>, OAuthError> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| err(t!("oauth.loopback", error = e)))?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| err(e.to_string()))?.port());

    let verifier = Zeroizing::new(random_b64(p, 64)?);
    let challenge = BASE64URL_NOPAD.encode(&p.sha256(verifier.as_bytes()));
    let state = random_b64(p, 24)?;

    let mut url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}\
         &code_challenge_method=S256&state={state}&access_type=offline&prompt=consent",
        client.auth_uri,
        url_encode(&client.client_id),
        url_encode(&redirect),
        url_encode(&SCOPES.join(" ")),
    );
    if let Some(hint) = login_hint {
        url.push_str(&format!("&login_hint={}", url_encode(hint)));
    }
    if !open_browser(&url) {
        eprintln!("{}\n\n{url}\n", t!("oauth.openBrowser"));
    }

    let code = Zeroizing::new(wait_for_code(&listener, &state)?);
    let form = [
        ("code", code.as_str()),
        ("client_id", client.client_id.as_str()),
        ("client_secret", client.client_secret.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", verifier.as_str()),
    ];
    let resp = token_request(agent, client, &form)?;
    let granted: Vec<&str> = resp.scope.as_deref().unwrap_or_default().split(' ').collect();
    // Google lets users untick individual permissions on the consent screen.
    let missing: Vec<&str> = SCOPES.iter().copied().filter(|s| !granted.contains(s)).collect();
    if !missing.is_empty() {
        return Err(err(t!("oauth.missingScopes", scopes = missing.join(", "))));
    }
    resp.refresh_token.map(Zeroizing::new).ok_or_else(|| err(t!("oauth.noRefreshToken")))
}

pub fn refresh(agent: &ureq::Agent, client: &Client, refresh_token: &str) -> Result<AccessToken, OAuthError> {
    let form = [
        ("client_id", client.client_id.as_str()),
        ("client_secret", client.client_secret.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    let resp = token_request(agent, client, &form)?;
    Ok(AccessToken {
        token: Zeroizing::new(resp.access_token),
        // Renew a minute early.
        expires: Instant::now() + Duration::from_secs(resp.expires_in.saturating_sub(60)),
    })
}

fn token_request(agent: &ureq::Agent, client: &Client, form: &[(&str, &str)]) -> Result<TokenResponse, OAuthError> {
    let mut resp = agent
        .post(&client.token_uri)
        .send_form(form.iter().copied())
        .map_err(|e| err(t!("oauth.request", error = e)))?;
    let status = resp.status().as_u16();
    if status != 200 {
        #[derive(Deserialize)]
        struct GoogleErr {
            error: Option<String>,
        }
        let code = resp.body_mut().read_json::<GoogleErr>().ok().and_then(|e| e.error).unwrap_or_default();
        return Err(match code.as_str() {
            "invalid_grant" => expired(),
            _ => err(t!("oauth.rejected", status = status, code = code)),
        });
    }
    let text = Zeroizing::new(resp.body_mut().read_to_string().map_err(|e| err(e.to_string()))?);
    serde_json::from_str(&text).map_err(|_| err(t!("oauth.unexpected")))
}

pub(crate) fn random_b64(p: &dyn CryptoProvider, n: usize) -> Result<String, OAuthError> {
    let mut b = Zeroizing::new(vec![0u8; n]);
    p.random(&mut b).map_err(|e| err(e.to_string()))?;
    Ok(BASE64URL_NOPAD.encode(&b))
}

/// Waits (max. 5 minutes) for Google's redirect to the loopback port.
pub(crate) fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String, OAuthError> {
    listener.set_nonblocking(true).map_err(|e| err(e.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle_redirect(stream, state) {
                    return result;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(err(t!("oauth.timeout")));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(err(e.to_string())),
        }
    }
}

/// `None` for unrelated requests (e.g. favicon), so waiting continues.
fn handle_redirect(mut stream: TcpStream, state: &str) -> Option<Result<String, OAuthError>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).ok()?;
    let target = line.split_whitespace().nth(1)?;
    let query = target.strip_prefix("/?")?;
    let mut params = std::collections::HashMap::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        params.insert(k, Zeroizing::new(url_decode(v)?));
    }
    let (ok, result) = match (params.get("state"), params.get("code"), params.get("error")) {
        (Some(s), _, _) if s.as_str() != state => (false, Err(err(t!("oauth.wrongState")))),
        (_, _, Some(e)) => (false, Err(err(t!("oauth.cancelled", error = e.as_str())))),
        (Some(_), Some(code), None) => (true, Ok(code.to_string())),
        _ => return None,
    };
    let body = if ok { t!("oauth.pageDone") } else { t!("oauth.pageFailed") };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    Some(result)
}
