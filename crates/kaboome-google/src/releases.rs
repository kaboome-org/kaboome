//! New versions of Kaboome on GitHub: what the latest release is, whether it is
//! newer, and its files. Nothing here depends on a platform: the app says which
//! file it needs (Android: the APK).
//!
//! GitHub learns the device's IP address and the app's version (`User-Agent`),
//! nothing else. Requests go to the hosts in [`agent_for`] only.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use data_encoding::HEXLOWER;
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::t;
use semver::Version;
use serde::{Deserialize, Serialize};
use ureq::Agent;
use ureq::http::Response;

use crate::http;

/// The newest regular release. Pre-releases (the nightly) are never "latest".
const LATEST: &str = "https://api.github.com/repos/kaboome-org/kaboome/releases/latest";
const DOWNLOADS: &str = "https://github.com/kaboome-org/kaboome/releases/download";
/// The checksums of a release's files, in the format of `sha256sum` (build.yml).
const SUMS: &str = "SHA256SUMS";
/// Far above any real file; keeps a wrong answer from filling the storage.
const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_TEXT: u64 = 1024 * 1024;

/// A release that has the file for this platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Without the tag's `v`: `1.2.3`.
    pub version: String,
    /// The release notes (Markdown, foreign text: show it as text only).
    pub notes: String,
    /// Size of the platform's file in bytes (the first one if it has several).
    pub size: u64,
}

/// What GitHub answered to "which release is the latest?".
#[derive(Debug, PartialEq, Eq)]
pub enum Latest {
    /// The same as at the last time (`ETag`).
    Unchanged,
    /// `release` is `None` if there is none, or none for this platform.
    Now { release: Option<Release>, etag: Option<String> },
    /// Too many requests from this address; not again before (Unix seconds).
    Limited { until: i64 },
}

/// The version of a release tag (`v1.2.3`). Pre-releases and anything else: `None`.
fn tag_version(tag: &str) -> Option<Version> {
    let v = Version::parse(tag.strip_prefix('v')?).ok()?;
    (v.pre.is_empty() && v.build.is_empty()).then_some(v)
}

/// Whether `candidate` is a newer version than `current` (SemVer precedence).
/// Unreadable versions are never newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Ok(a), Ok(b)) => a.cmp_precedence(&b).is_gt(),
        _ => false,
    }
}

/// The checksum of `file` in a `SHA256SUMS`, as lowercase hex. `None` if it is
/// missing, malformed or listed with different sums.
fn checksum(sums: &str, file: &str) -> Option<String> {
    let mut found = None;
    for line in sums.lines() {
        let Some((sum, name)) = line.split_once(' ') else { continue };
        // Two characters separate them: a space, then a space (text) or `*` (binary).
        if name.strip_prefix([' ', '*']) != Some(file) {
            continue;
        }
        let sum = sum.to_ascii_lowercase();
        if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) || found.as_ref().is_some_and(|f| *f != sum) {
            return None;
        }
        found = Some(sum);
    }
    found
}

/// The release in GitHub's answer, if it is a regular one with checksums and `asset`: a
/// file, or the start of its name (`Kaboome-linux-x64*`) where nothing is downloaded.
fn parse(json: &str, asset: &str) -> Result<Option<Release>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Answer {
        tag_name: String,
        body: Option<String>,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
    }
    let a: Answer = serde_json::from_str(json)?;
    let wanted = |name: &str| match asset.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == asset,
    };
    let size = a.assets.iter().find(|x| wanted(&x.name)).map(|x| x.size);
    let complete = a.assets.iter().any(|x| x.name == SUMS);
    Ok(match (tag_version(&a.tag_name), size) {
        (Some(version), Some(size)) if complete && !a.draft && !a.prerelease => {
            Some(Release { version: version.to_string(), notes: a.body.unwrap_or_default(), size })
        }
        _ => None,
    })
}

/// The HTTP agent for a URL, by its host; `None` for hosts that have no business here.
fn agent_for(url: &str) -> Option<Agent> {
    match url.strip_prefix("https://")?.split(['/', '?', '#']).next()? {
        "api.github.com" | "github.com" => Some(http::agent_github()),
        // Where github.com redirects downloads to; these accept the strict profile.
        "release-assets.githubusercontent.com" | "objects.githubusercontent.com" => Some(http::agent()),
        _ => None,
    }
}

fn user_agent(app_version: &str) -> String {
    format!("Kaboome/{app_version}")
}

/// Asks GitHub for the latest release. `etag` is the one of the last answer,
/// `app_version` the version of this app, `now` the time in Unix seconds.
pub fn latest(asset: &str, app_version: &str, etag: Option<&str>, now: i64) -> Result<Latest, String> {
    let failed = |e: &dyn std::fmt::Display| t!("update.failed", error = e);
    let agent = agent_for(LATEST).expect("a known host");
    let mut req = agent
        .get(LATEST)
        .config()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .header("User-Agent", user_agent(app_version))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(etag) = etag {
        req = req.header("If-None-Match", etag);
    }
    let mut resp = req.call().map_err(|e| failed(&e))?;
    let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    match resp.status().as_u16() {
        200 => {
            let etag = header("etag");
            let text = resp.body_mut().with_config().limit(MAX_TEXT).read_to_string().map_err(|e| failed(&e))?;
            Ok(Latest::Now { release: parse(&text, asset).map_err(|e| failed(&e))?, etag })
        }
        304 => Ok(Latest::Unchanged),
        // No regular release yet.
        404 => Ok(Latest::Now { release: None, etag: None }),
        403 | 429 => {
            Ok(Latest::Limited { until: limited_until(header("retry-after"), header("x-ratelimit-reset"), now) })
        }
        status => Err(failed(&format!("HTTP {status}"))),
    }
}

/// When GitHub may be asked again after a refusal: `Retry-After` (seconds) or the
/// end of the rate limit's window (Unix seconds), at least a minute, at most a day.
fn limited_until(retry_after: Option<String>, reset: Option<String>, now: i64) -> i64 {
    let number = |s: Option<String>| s.and_then(|s| s.trim().parse::<i64>().ok());
    let until = number(retry_after).map(|s| now.saturating_add(s)).or(number(reset)).unwrap_or(now + 60 * 60);
    until.clamp(now + 60, now + 24 * 60 * 60)
}

/// A file of the release with this tag, following GitHub's redirect to its storage.
fn get(tag: &str, file: &str, app_version: &str) -> Result<Response<ureq::Body>, String> {
    let failed = |e: &dyn std::fmt::Display| t!("update.download", error = e);
    let mut url = format!("{DOWNLOADS}/{tag}/{file}");
    for _ in 0..4 {
        let agent = agent_for(&url).ok_or_else(|| failed(&"unexpected redirect"))?;
        let resp = agent
            .get(&url)
            .config()
            .max_redirects(0)
            // A phone on a slow line may take a while, but not without any progress.
            .timeout_global(Some(Duration::from_secs(60 * 60)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build()
            .header("User-Agent", user_agent(app_version))
            .call()
            .map_err(|e| failed(&e))?;
        match resp.status().as_u16() {
            200 => return Ok(resp),
            301 | 302 | 303 | 307 | 308 => {
                let to = resp.headers().get("location").and_then(|v| v.to_str().ok());
                url = to.ok_or_else(|| failed(&"redirect without a target"))?.to_owned();
            }
            status => return Err(failed(&format!("HTTP {status}"))),
        }
    }
    Err(failed(&"too many redirects"))
}

/// Downloads `asset` of `release` to `to` and compares it with the release's
/// checksums. Returns its SHA-256. On an error nothing is left behind.
/// `progress` gets the bytes loaded so far.
pub fn download(
    release: &Release,
    asset: &str,
    app_version: &str,
    to: &Path,
    progress: impl FnMut(u64),
) -> Result<String, String> {
    let failed = |e: &dyn std::fmt::Display| t!("update.download", error = e);
    let tag = format!("v{}", release.version);
    let sums = get(&tag, SUMS, app_version)?
        .body_mut()
        .with_config()
        .limit(MAX_TEXT)
        .read_to_string()
        .map_err(|e| failed(&e))?;
    let expected = checksum(&sums, asset).ok_or_else(|| t!("update.checksum"))?;
    if release.size > MAX_FILE {
        return Err(failed(&"the file is too large"));
    }
    let resp = get(&tag, asset, app_version)?;
    let mut body = resp.into_body().into_with_config().limit(MAX_FILE).reader();
    store(&mut body, release.size, &expected, to, progress).inspect_err(|_| {
        let _ = std::fs::remove_file(to);
    })?;
    Ok(expected)
}

/// Writes at most `size` bytes to `to` and checks size and checksum of the file.
fn store(
    from: &mut dyn Read,
    size: u64,
    expected: &str,
    to: &Path,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| t!("update.download", error = e);
    let mut file = File::create(to).map_err(|e| failed(&e))?;
    let mut buf = vec![0; 64 * 1024];
    let mut done = 0;
    loop {
        let n = from.read(&mut buf).map_err(|e| failed(&e))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > size {
            return Err(t!("update.checksum"));
        }
        file.write_all(&buf[..n]).map_err(|e| failed(&e))?;
        progress(done);
    }
    file.sync_all().map_err(|e| failed(&e))?;
    if done == size && matches(to, expected) { Ok(()) } else { Err(t!("update.checksum")) }
}

/// Whether the file exists and has this SHA-256 (lowercase hex).
pub fn matches(file: &Path, sha256: &str) -> bool {
    File::open(file).and_then(|mut f| AwsLc.sha256_reader(&mut f)).is_ok_and(|sum| HEXLOWER.encode(&sum) == sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APK: &str = "Kaboome-android.apk";

    #[test]
    fn newer_follows_semver_not_the_alphabet() {
        for (candidate, current) in
            [("0.2.0", "0.1.0"), ("0.1.1", "0.1.0"), ("1.0.0", "0.99.99"), ("0.10.0", "0.9.0"), ("0.2.0", "0.2.0-rc.1")]
        {
            assert!(is_newer(candidate, current), "{candidate} > {current}");
            assert!(!is_newer(current, candidate), "{current} < {candidate}");
        }
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0+build2", "0.1.0"), "build metadata does not count");
        for bad in ["", "nightly", "1.2", "v1.2.3", "1.2.3.4", "01.2.3"] {
            assert!(!is_newer(bad, "0.1.0"), "{bad}");
            assert!(!is_newer("0.1.0", bad), "{bad}");
        }
    }

    #[test]
    fn only_plain_version_tags_count() {
        assert_eq!(tag_version("v0.2.0").unwrap().to_string(), "0.2.0");
        for bad in ["0.2.0", "nightly", "v0.2", "v0.2.0-rc.1", "v0.2.0+x", "vv0.2.0", "v0.2.0/../x", ""] {
            assert_eq!(tag_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn checksums_are_read_like_sha256sum_writes_them() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let sums = format!("{b}  Kaboome-linux-x64.deb\n{a}  {APK}\n{b} *Kaboome-windows-x64.exe\n");
        assert_eq!(checksum(&sums, APK), Some(a.clone()));
        assert_eq!(checksum(&sums, "Kaboome-windows-x64.exe"), Some(b.clone()));
        assert_eq!(checksum(&sums.replace('\n', "\r\n"), APK), Some(a.clone()));
        assert_eq!(checksum(&format!("{}  {APK}", "AB".repeat(32)), APK), Some("ab".repeat(32)));
        // The same twice is fine, two different sums are not.
        assert_eq!(checksum(&format!("{a}  {APK}\n{a}  {APK}"), APK), Some(a.clone()));
        assert_eq!(checksum(&format!("{a}  {APK}\n{b}  {APK}"), APK), None);
    }

    #[test]
    fn missing_or_broken_checksums_are_none() {
        let a = "a".repeat(64);
        for sums in [
            String::new(),
            format!("{a}  other.apk"),
            format!("{a}  x{APK}"),
            format!("{a}  dir/{APK}"),
            format!("{a} {APK}"),
            format!("{}  {APK}", "a".repeat(63)),
            format!("{}  {APK}", "g".repeat(64)),
            "<html>Not Found</html>".into(),
        ] {
            assert_eq!(checksum(&sums, APK), None, "{sums}");
        }
    }

    fn answer(tag: &str, prerelease: bool, assets: &[&str]) -> String {
        let assets: Vec<_> = assets.iter().map(|n| serde_json::json!({"name": n, "size": 5})).collect();
        serde_json::json!({"tag_name": tag, "body": "### Added", "draft": false, "prerelease": prerelease, "assets": assets})
            .to_string()
    }

    #[test]
    fn a_release_counts_only_with_the_file_and_checksums() {
        let r = parse(&answer("v0.2.0", false, &[APK, SUMS]), APK).unwrap().unwrap();
        assert_eq!(r, Release { version: "0.2.0".into(), notes: "### Added".into(), size: 5 });
        assert_eq!(parse(&answer("v0.2.0", false, &[APK]), APK).unwrap(), None, "no checksums");
        assert_eq!(parse(&answer("v0.2.0", false, &[SUMS]), APK).unwrap(), None, "no APK");
        assert_eq!(parse(&answer("nightly", true, &[APK, SUMS]), APK).unwrap(), None);
        assert_eq!(parse(&answer("v0.2.0", true, &[APK, SUMS]), APK).unwrap(), None, "a pre-release");
        assert!(parse("{}", APK).is_err());
        // Where Kaboome only tells about it, a file of the platform is enough.
        let deb = answer("v0.2.0", false, &["Kaboome-linux-x64.deb", SUMS]);
        assert!(parse(&deb, "Kaboome-linux-x64*").unwrap().is_some());
        assert_eq!(parse(&deb, "Kaboome-linux-arm64*").unwrap(), None);
        assert_eq!(parse(&answer("v0.2.0", false, &["Kaboome-android.apk.idsig", SUMS]), APK).unwrap(), None);
    }

    #[test]
    fn requests_only_go_to_github() {
        for url in [LATEST, DOWNLOADS, "https://release-assets.githubusercontent.com/x?sig=1"] {
            assert!(agent_for(url).is_some(), "{url}");
        }
        for url in [
            "http://github.com/x",
            "https://github.com.example.org/x",
            "https://github.com@example.org/x",
            "https://example.org/https://github.com/",
            "https://github.com:8443/x",
            "https://example.org#github.com",
            "/relative",
        ] {
            assert!(agent_for(url).is_none(), "{url}");
        }
    }

    #[test]
    fn a_refusal_says_when_to_ask_again() {
        let s = |n: i64| Some(n.to_string());
        assert_eq!(limited_until(s(120), s(9_999), 1_000), 1_120);
        assert_eq!(limited_until(None, s(3_000), 1_000), 3_000);
        assert_eq!(limited_until(None, None, 1_000), 1_000 + 3_600);
        assert_eq!(limited_until(None, s(5), 1_000), 1_060, "already over");
        assert_eq!(limited_until(s(i64::MAX), None, 1_000), 1_000 + 86_400);
    }

    #[test]
    fn a_file_is_kept_only_if_size_and_checksum_fit() {
        let file = std::env::temp_dir().join(format!("kaboome-release-{}", std::process::id()));
        // echo -n hello | sha256sum
        let sum = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let mut seen = 0;
        store(&mut &b"hello"[..], 5, sum, &file, |n| seen = n).unwrap();
        assert_eq!(seen, 5);
        assert!(matches(&file, sum));
        assert!(store(&mut &b"hellO"[..], 5, sum, &file, |_| {}).is_err(), "other content");
        assert!(store(&mut &b"hello!"[..], 5, sum, &file, |_| {}).is_err(), "too long");
        assert!(store(&mut &b"hell"[..], 5, sum, &file, |_| {}).is_err(), "cut off");
        let _ = std::fs::remove_file(&file);
        assert!(!matches(&file, sum), "no file");
    }

    /// Network test: the GitHub profile reaches both hosts, and downloads arrive.
    #[test]
    #[ignore]
    fn github_answers() {
        assert!(latest(APK, "0.0.0", None, 0).is_ok());
        let resp = http::agent_github().get("https://github.com/kaboome-org/kaboome").call().unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        // A download is redirected to another host. An APK is a ZIP file.
        let mut start = [0; 2];
        get("nightly", APK, "0.0.0").unwrap().into_body().into_reader().read_exact(&mut start).unwrap();
        assert_eq!(&start, b"PK");
        // Still refused with the strict profile; if this fails, drop the exception.
        assert!(http::agent().get(LATEST).call().is_err());
    }
}
