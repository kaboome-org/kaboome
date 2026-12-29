//! What "Add device" shows as QR code: the recovery code and, if this device has
//! one, the Google client, so that a phone needs no client file of its own (#149).
//! The code to copy is the bare recovery code (`device::recovery_code`).
//!
//! Format: `kaboome-pair:1:{"code":…,"id":…,"secret":…}`. Versions that only know the
//! recovery code refuse it: the `1` is not in the code's Base32 alphabet. A field
//! added later is ignored; whatever must not be ignored needs a new version.
//!
//! Errors never repeat what was scanned.

use kaboome_core::t;
use kaboome_core::vault::Vault;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Client;
use crate::device::{Res, client, recovery_code};

const PREFIX: &str = "kaboome-pair:";
const VERSION: &str = "1";
/// Longer than any client of Google's. Beyond it, a camera would have a hard time.
const MAX_LEN: usize = 400;

#[derive(Serialize, Deserialize)]
struct Payload {
    code: Zeroizing<String>,
    id: String,
    secret: Zeroizing<String>,
}

/// What a new device was given: the recovery code and maybe a Google client, as
/// the content of a client file.
pub(crate) struct Pairing {
    pub code: Zeroizing<String>,
    pub client: Option<Zeroizing<String>>,
}

/// The text for the QR code. Without a Google client it is the bare recovery code,
/// which every version reads.
pub fn qr_text(v: &Vault) -> Res<Zeroizing<String>> {
    let code = recovery_code(v)?;
    let Ok(client) = client(v) else { return Ok(code) };
    let (id, secret) = client.credentials();
    // Without the dashes, which are only there for people, the QR code gets smaller.
    let payload =
        Payload { code: Zeroizing::new(code.replace('-', "")), id: id.into(), secret: Zeroizing::new(secret.into()) };
    let json = Zeroizing::new(serde_json::to_string(&payload)?);
    let text = Zeroizing::new(format!("{PREFIX}{VERSION}:{}", *json));
    Ok(if text.len() > MAX_LEN { code } else { text })
}

/// Reads a scanned QR code or a typed recovery code. The recovery code itself is
/// not checked here.
pub(crate) fn parse(text: &str) -> Res<Pairing> {
    let text = text.trim();
    let Some(rest) = text.strip_prefix(PREFIX) else {
        return Ok(Pairing { code: Zeroizing::new(text.to_owned()), client: None });
    };
    let broken = || t!("device.pairingBroken");
    let (version, json) = rest.split_once(':').ok_or_else(broken)?;
    if version != VERSION {
        let number = !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit());
        return Err(if number { t!("device.pairingNewer") } else { broken() }.into());
    }
    let p: Payload = serde_json::from_str(json).map_err(|_| broken())?;
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
    if !plain(&p.id) || !plain(&p.secret) {
        return Err(broken().into());
    }
    Ok(Pairing { code: p.code, client: Some(Client::file(&p.id, &p.secret)) })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kaboome_core::crypto::{AwsLc, MasterKeys};
    use kaboome_core::keystore::Keystore;

    use super::*;
    use crate::device::{self, keystore};

    // Made up, as long as real ones.
    const ID: &str = "123456789012-madeupmadeupmadeupmadeupmadeup12.apps.googleusercontent.com";
    const SECRET: &str = "MADEUP-not_a_real_secret_0123456789";

    fn temp(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("kaboome-pairing-{name}-{}-{nanos}", std::process::id()))
    }

    /// A device with that client, imported like in the app.
    fn desktop(name: &str) -> (PathBuf, Vault) {
        let dir = temp(name);
        let (v, _) = device::create(&dir).unwrap();
        device::import_client(&v, kaboome_core::accounts::Provider::Google, &Client::file(ID, SECRET)).unwrap();
        (dir, v)
    }

    fn key(v: &Vault) -> Vec<u8> {
        keystore(v).load(&AwsLc).unwrap().to_bytes().to_vec()
    }

    #[test]
    fn a_scanned_code_brings_the_key_and_the_google_client() {
        let (a, desktop) = desktop("roundtrip");
        let b = temp("phone");
        let phone = device::join(&b, &qr_text(&desktop).unwrap()).unwrap();
        assert_eq!(key(&phone), key(&desktop));
        let got = client(&phone).unwrap();
        assert_eq!(got.credentials(), (ID, SECRET));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = phone.state_dir().join("client_secret_imported.json");
            assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        for d in [a, b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// A copy of the built-in client would hide the one of every later update.
    #[test]
    fn a_client_the_app_has_anyway_is_not_stored() {
        let (a, desktop) = desktop("builtin");
        let text = qr_text(&desktop).unwrap();
        let (same, other) = (Client::file(ID, "older-secret"), Client::file("another-id", SECRET));
        for (builtin, stored) in [(Some(&same), false), (Some(&other), true), (None, true)] {
            let b = temp("builtin-phone");
            let phone = device::join_with(&b, &text, builtin.map(|s| s.as_str())).unwrap();
            assert_eq!(key(&phone), key(&desktop));
            assert_eq!(phone.state_dir().join("client_secret_imported.json").exists(), stored);
            let _ = std::fs::remove_dir_all(b);
        }
        let _ = std::fs::remove_dir_all(a);
    }

    #[test]
    fn the_code_to_copy_has_nothing_of_the_client() {
        let (dir, v) = desktop("text");
        let code = recovery_code(&v).unwrap();
        assert!(MasterKeys::from_recovery_code(&AwsLc, &code).is_ok());
        assert_eq!(code.len(), 136, "the recovery code and nothing else");
        assert!(!code.contains(SECRET) && !code.contains(ID) && !code.contains(PREFIX));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_a_client_the_qr_code_is_the_recovery_code() {
        let dir = temp("mock");
        let (v, _) = device::create(&dir).unwrap();
        v.set_meta("google", b"mock:nowhere").unwrap();
        assert_eq!(qr_text(&v).unwrap(), recovery_code(&v).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Versions before this one hand the scanned text to `from_recovery_code`.
    #[test]
    fn older_versions_refuse_the_new_code() {
        let (dir, v) = desktop("old");
        let e = MasterKeys::from_recovery_code(&AwsLc, &qr_text(&v).unwrap()).expect_err("refused").to_string();
        assert!(!e.contains(SECRET) && !e.contains(ID), "{e}");
        // Also with a client that happens to use only letters of the alphabet.
        let harmless = format!("{PREFIX}{VERSION}:AAAA");
        assert!(MasterKeys::from_recovery_code(&AwsLc, &harmless).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_code_creates_nothing_and_is_not_repeated() {
        let (dir, v) = desktop("damaged");
        let good = qr_text(&v).unwrap();
        let bad = [
            good[..good.len() - 5].to_owned(),
            good.replace(ID, ""),
            good.replace(SECRET, "two words"),
            good.replacen("\"code\":\"", "\"code\":\"AAAA", 1),
            good.replacen(":1:", ":x:", 1),
            good.replacen(":1:", "", 1),
            good.replacen(":1:", ":2:", 1),
        ];
        for text in bad {
            let target = temp("never");
            let e = device::join(&target, &text).err().expect("refused").to_string();
            assert!(!target.exists(), "nothing is created");
            for part in [SECRET, ID, "two words", &recovery_code(&v).unwrap().replace('-', "")[..12]] {
                assert!(!e.contains(part), "the error repeats the code: {e}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_later_format_asks_for_an_update() {
        let e = parse("kaboome-pair:2:whatever").err().unwrap().to_string();
        assert_eq!(e, t!("device.pairingNewer"));
        let p = parse(r#"kaboome-pair:1:{"code":"C","id":"i","secret":"s","later":[1]}"#).unwrap();
        assert_eq!(p.code.as_str(), "C", "an additional field is ignored");
    }

    #[test]
    fn a_client_too_long_for_a_camera_is_left_out() {
        let (dir, v) = desktop("long");
        let json = Client::file(&"x".repeat(MAX_LEN), SECRET);
        device::import_client(&v, kaboome_core::accounts::Provider::Google, &json).unwrap();
        assert_eq!(qr_text(&v).unwrap(), recovery_code(&v).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }
}
