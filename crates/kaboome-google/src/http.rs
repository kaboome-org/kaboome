//! HTTP client with a deliberately narrow TLS configuration.

use std::sync::Arc;
use std::time::Duration;

use rustls::crypto::SupportedKxGroup;
use rustls::crypto::aws_lc_rs::{self, cipher_suite, kx_group};
use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

/// TLS 1.3 only, AES-256-GCM-SHA384 only (CNSA 2.0 / BSI TR-02102-2).
///
/// Key exchange preference: ML-KEM-1024 (CNSA 2.0), then the hybrid X25519MLKEM768
/// (what Google offers today), then P-384. Google does not offer ML-KEM-1024 or
/// P-384 with ML-KEM, so the connection is post-quantum but not fully CNSA 2.0;
/// see ARCHITECTURE.md › Further specifications.
// TODO: pin to the Google Trust Services roots instead of the full WebPKI set.
pub fn agent() -> Agent {
    agent_with(STRICT_GROUPS.to_vec())
}

const STRICT_GROUPS: [&dyn SupportedKxGroup; 3] = [kx_group::MLKEM1024, kx_group::X25519MLKEM768, kx_group::SECP384R1];

/// The agent for api.github.com and github.com, and for nothing else: [`agent`]
/// plus X25519. Checked 2026-12: these two hosts refuse every group of the strict
/// profile and accept only X25519 and P-256. Such a connection is not post-quantum;
/// it carries only public data (`releases`), never anything about the user.
pub(crate) fn agent_github() -> Agent {
    let mut groups = STRICT_GROUPS.to_vec();
    groups.push(kx_group::X25519);
    agent_with(groups)
}

fn agent_with(kx_groups: Vec<&'static dyn SupportedKxGroup>) -> Agent {
    let mut provider = aws_lc_rs::default_provider();
    provider.cipher_suites = vec![cipher_suite::TLS13_AES_256_GCM_SHA384];
    provider.kx_groups = kx_groups;
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(60)))
        // Without a network the attempt ends quickly instead of after a minute.
        .timeout_resolve(Some(Duration::from_secs(8)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .build()
        .into()
}

/// The agent for Microsoft (login.microsoftonline.com, graph.microsoft.com): the
/// same strict profile as [`agent`]. Checked 2026-11: Microsoft accepts TLS 1.3 with
/// AES-256-GCM-SHA384, but offers no ML-KEM group (a ClientHello with only
/// MLKEM1024 or X25519MLKEM768 is reset); the handshake falls back to P-384 via
/// HelloRetryRequest, so Microsoft connections are not post-quantum.
pub fn agent_microsoft() -> Agent {
    agent()
}

/// Largest response body read. ureq's default (10 MiB) is too small for a full
/// or large incremental event listing (2500 events per page with descriptions).
const MAX_BODY: u64 = 256 * 1024 * 1024;

/// The response body as text; a read error is reported, never taken as empty.
pub fn read_body(resp: &mut ureq::http::Response<ureq::Body>) -> Result<String, ureq::Error> {
    resp.body_mut().with_config().limit(MAX_BODY).read_to_string()
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn url_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Network test: the strict TLS profile must still reach Google.
    /// `cargo test -p kaboome-google -- --ignored`
    #[test]
    #[ignore]
    fn strict_tls_reaches_google() {
        let mut resp = agent().get("https://www.googleapis.com/calendar/v3/users/me/calendarList").call().unwrap();
        assert_eq!(resp.status().as_u16(), 401, "without a token Google must answer 401");
        let _ = resp.body_mut().read_to_string();
    }

    /// Network test: the strict TLS profile must reach Microsoft's login and Graph.
    #[test]
    #[ignore]
    fn strict_tls_reaches_microsoft() {
        let a = agent_microsoft();
        let resp =
            a.get("https://login.microsoftonline.com/common/v2.0/.well-known/openid-configuration").call().unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let resp = a.get("https://graph.microsoft.com/v1.0/me").call().unwrap();
        assert_eq!(resp.status().as_u16(), 401, "without a token Graph must answer 401");
    }

    #[test]
    fn url_coding_roundtrip() {
        let s = "https://www.googleapis.com/auth/calendar.events ä&=";
        assert_eq!(url_decode(&url_encode(s)).unwrap(), s);
        assert_eq!(url_encode("a b"), "a%20b");
    }
}
