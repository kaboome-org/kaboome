//! Groups: a calendar shared with others (a partner, a household), whose task
//! list is synced through that same calendar. See docs/PRINCIPLES.md › Groups.
//!
//! - A group is an account (Google only) whose calendar is shared at Google.
//! - Its records (tasks, own events, worked time) are stored in that calendar,
//!   encrypted with a **group key** every member holds, at the same dummy date
//!   as the private records. Focus time and states stay personal.
//! - The group key is kept in the account list, sealed with the user's own key,
//!   so the user's other devices get it with the list.
//! - Members exchange the key in person: an invitation is a QR code (`T` and the
//!   calendar's ID) plus an encrypted entry in the shared calendar that holds the
//!   key for five minutes. Neither works without the other.
//! - Leaving: turning off the sharing at Google is enough, the data source is
//!   gone. Optionally the key is rotated, so whatever is written afterwards is
//!   unreadable with the old one.

use data_encoding::{BASE32_NOPAD, BASE32HEX_NOPAD, BASE64URL_NOPAD};
use jiff::{SignedDuration, Timestamp};
use zeroize::Zeroizing;

use crate::crypto::{CryptoError, CryptoProvider, IvSequence, MasterKeys, Sealer, WorkingKeys};
use crate::google::RemoteEvent;
use crate::model::Account;

/// Marker of the invitation entry in the shared calendar.
pub const PAIR: &str = "pair";
/// How long an invitation can be accepted.
pub const INVITE_VALID: SignedDuration = SignedDuration::from_mins(5);
/// What every invitation code begins with.
pub const CODE_PREFIX: &str = "KBG1";
const SEALED_KIND: &str = "groupkey";

/// The group key sealed with the user's own key, for the account list.
pub fn seal_key(
    p: &dyn CryptoProvider,
    own: &WorkingKeys,
    ivs: &IvSequence,
    group: Account,
    key: &MasterKeys,
) -> Result<String, CryptoError> {
    Sealer { provider: p, keys: own, ivs }.seal(SEALED_KIND, group.as_str(), &key.to_bytes())
}

pub fn open_key(
    p: &dyn CryptoProvider,
    own: &WorkingKeys,
    ivs: &IvSequence,
    group: Account,
    sealed: &str,
) -> Result<MasterKeys, CryptoError> {
    let raw = Sealer { provider: p, keys: own, ivs }.open(SEALED_KIND, group.as_str(), sealed)?;
    MasterKeys::from_bytes(&raw)
}

/// An invitation: the code to show as QR (or type), the check code both sides
/// compare, and the entry to put into the shared calendar.
pub struct Invite {
    pub code: Zeroizing<String>,
    pub check: String,
    pub event: RemoteEvent,
}

fn pair_key(p: &dyn CryptoProvider, t: &[u8]) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let mut k = Zeroizing::new([0u8; 32]);
    p.hkdf_sha512(t, b"", b"kaboome/group-pair/v1", k.as_mut())?;
    Ok(k)
}

/// The ID of the invitation entry: only someone holding `T` finds it.
pub fn invite_id(p: &dyn CryptoProvider, t: &[u8]) -> String {
    BASE32HEX_NOPAD.encode(&p.hmac_sha384(t, b"kaboome/group-pair-id/v1")[..20]).to_ascii_lowercase()
}

/// Six digits both members compare, so nobody can slip in their own invitation.
pub fn check_code(p: &dyn CryptoProvider, t: &[u8]) -> String {
    let mac = p.hmac_sha384(t, b"kaboome/group-sas/v1");
    format!("{:06}", u32::from_be_bytes(mac[..4].try_into().expect("4 bytes")) % 1_000_000)
}

pub fn invite(
    p: &dyn CryptoProvider,
    group: &MasterKeys,
    calendar_id: &str,
    now: Timestamp,
) -> Result<Invite, CryptoError> {
    let mut t = Zeroizing::new([0u8; 32]);
    p.random(t.as_mut())?;
    let mut iv = [0u8; 12];
    p.random(&mut iv)?;
    let id = invite_id(p, t.as_ref());
    let until = (now + INVITE_VALID).as_second();
    let mut plain = Zeroizing::new(group.to_bytes().to_vec());
    plain.extend_from_slice(&until.to_be_bytes());
    let sealed = p.aes256gcm_seal(&*pair_key(p, t.as_ref())?, &iv, id.as_bytes(), &plain)?;
    let mut blob = iv.to_vec();
    blob.extend_from_slice(&sealed);
    let start: Timestamp = "2000-01-01T00:00:00Z".parse().expect("valid");
    let mut ev = RemoteEvent::new(id, start, start + SignedDuration::from_hours(24));
    ev.summary = "Kaboome".into();
    ev.description = format!("kaboome:pair:v1:{}", BASE64URL_NOPAD.encode(&blob));
    (ev.all_day, ev.busy) = (true, false);
    ev.private.insert("kb".into(), PAIR.into());
    let code = Zeroizing::new(format!("{CODE_PREFIX}:{}:{calendar_id}", BASE32_NOPAD.encode(t.as_ref())));
    Ok(Invite { code, check: check_code(p, t.as_ref()), event: ev })
}

/// `T` and the shared calendar's ID from an invitation code.
pub fn parse_code(code: &str) -> Result<(Zeroizing<Vec<u8>>, String), CryptoError> {
    let code = code.trim();
    let rest =
        code.strip_prefix(CODE_PREFIX).and_then(|r| r.strip_prefix(':')).ok_or(CryptoError::Malformed("group.code"))?;
    let (t, cal) = rest.split_once(':').ok_or(CryptoError::Malformed("group.code"))?;
    let t: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    let t = Zeroizing::new(BASE32_NOPAD.decode(t.as_bytes()).map_err(|_| CryptoError::Malformed("group.code"))?);
    if t.len() != 32 || cal.trim().is_empty() {
        return Err(CryptoError::Malformed("group.code"));
    }
    Ok((t, cal.trim().to_owned()))
}

/// Opens the invitation entry: the group key, if the invitation is still valid.
pub fn accept(p: &dyn CryptoProvider, t: &[u8], ev: &RemoteEvent, now: Timestamp) -> Result<MasterKeys, CryptoError> {
    let b64 =
        ev.description.trim().strip_prefix("kaboome:pair:v1:").ok_or(CryptoError::Malformed("crypto.notEnvelope"))?;
    let blob = BASE64URL_NOPAD.decode(b64.as_bytes()).map_err(|_| CryptoError::Malformed("crypto.base64"))?;
    if blob.len() < 12 + 16 {
        return Err(CryptoError::Malformed("crypto.tooShort"));
    }
    let iv: [u8; 12] = blob[..12].try_into().expect("12 bytes");
    let plain = p.aes256gcm_open(&*pair_key(p, t)?, &iv, invite_id(p, t).as_bytes(), &blob[12..])?;
    if plain.len() != 72 {
        return Err(CryptoError::Malformed("crypto.codeLength"));
    }
    let until = i64::from_be_bytes(plain[64..].try_into().expect("8 bytes"));
    if now.as_second() > until {
        return Err(CryptoError::Malformed("group.expired"));
    }
    MasterKeys::from_bytes(&plain[..64])
}

/// The tag Kaboome's entries of one person carry in shared calendars
/// (`extendedProperties.private.kbo`), so members leave each other's alone.
/// The same on all of the person's devices; meaningless to anyone else.
pub fn member_tag(p: &dyn CryptoProvider, own: &WorkingKeys) -> String {
    own.opaque_id(p, "member", &["v1"])[..16].to_owned()
}

/// What Kaboome stores in a group calendar instead of the member's own id for
/// the group (each member names the group differently).
pub const PLACEHOLDER: &str = "group";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::AwsLc;

    #[test]
    fn an_invitation_carries_the_key_for_five_minutes() {
        let p = AwsLc;
        let key = MasterKeys::generate(&p).unwrap();
        let now: Timestamp = "2026-12-05T10:00:00Z".parse().unwrap();
        let inv = invite(&p, &key, "abc@group.calendar.google.com", now).unwrap();
        let (t, cal) = parse_code(&inv.code).unwrap();
        assert_eq!(cal, "abc@group.calendar.google.com");
        assert_eq!(check_code(&p, &t), inv.check);
        assert_eq!(invite_id(&p, &t), inv.event.id);
        let got = accept(&p, &t, &inv.event, now + SignedDuration::from_mins(4)).unwrap();
        assert_eq!(*got.to_bytes(), *key.to_bytes());
        assert!(accept(&p, &t, &inv.event, now + SignedDuration::from_mins(6)).is_err(), "expired");
        let mut wrong = t.to_vec();
        wrong[0] ^= 1;
        assert!(accept(&p, &wrong, &inv.event, now).is_err());
        // With the "@", which Base64 does not have: "abc" alone turns up in it by chance.
        assert!(!inv.event.description.contains("abc@group"), "nothing readable at Google");
    }

    #[test]
    fn group_keys_are_sealed_with_the_own_key_and_rotate_keeping_ids() {
        let p = AwsLc;
        let own = MasterKeys::generate(&p).unwrap().derive(&p).unwrap();
        let ivs = IvSequence::new(&p).unwrap();
        let g = Account::new("family").unwrap();
        let key = MasterKeys::generate(&p).unwrap();
        let sealed = seal_key(&p, &own, &ivs, g, &key).unwrap();
        assert_eq!(*open_key(&p, &own, &ivs, g, &sealed).unwrap().to_bytes(), *key.to_bytes());
        assert!(open_key(&p, &own, &ivs, Account::PRIVATE, &sealed).is_err(), "bound to the group");
        let rotated = key.rotated(&p).unwrap();
        let (a, b) = (key.derive(&p).unwrap(), rotated.derive(&p).unwrap());
        assert_ne!(a.key_id(), b.key_id());
        assert_eq!(a.opaque_id(&p, "record", &["x"]), b.opaque_id(&p, "record", &["x"]));
    }
}
