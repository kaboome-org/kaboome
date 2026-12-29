//! Cryptography: provider abstraction, key hierarchy, IV construction and the
//! envelope format stored in Google event descriptions. See ARCHITECTURE.md › Crypto.
//!
//! Primitives (CNSA 2.0 / FIPS 140-3 / BSI TR-02102-1):
//! AES-256-GCM, HKDF-SHA-512, HMAC-SHA-384, SHA-384, module DRBG.

use std::fmt;
use std::sync::Mutex;

use data_encoding::{BASE32_NOPAD, BASE32HEX_NOPAD, BASE64URL_NOPAD, HEXLOWER};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    /// Authentication failed: wrong key, tampered data or wrong context (AAD).
    Decrypt,
    /// The envelope was sealed with a different key generation.
    UnknownKey(String),
    Malformed(&'static str),
    Provider(&'static str),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptoError::Decrypt => f.write_str(&t!("crypto.decrypt")),
            CryptoError::UnknownKey(id) => f.write_str(&t!("crypto.unknownKey", id = id)),
            CryptoError::Malformed(what) => f.write_str(&t!("crypto.malformed", what = crate::i18n::tr(what, &[]))),
            CryptoError::Provider(what) => f.write_str(&t!("crypto.provider", what = what)),
        }
    }
}

impl std::error::Error for CryptoError {}

/// The only place primitives are executed. Each platform plugs in its
/// FIPS 140-3 validated module (CoreCrypto, BoringCrypto, CNG, AWS-LC FIPS).
pub trait CryptoProvider: Send + Sync {
    fn random(&self, out: &mut [u8]) -> Result<(), CryptoError>;
    /// Returns ciphertext ‖ 16-byte tag.
    fn aes256gcm_seal(
        &self,
        key: &[u8; 32],
        iv: &[u8; 12],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CryptoError>;
    fn aes256gcm_open(
        &self,
        key: &[u8; 32],
        iv: &[u8; 12],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, CryptoError>;
    fn hkdf_sha512(&self, ikm: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) -> Result<(), CryptoError>;
    fn hmac_sha384(&self, key: &[u8], msg: &[u8]) -> [u8; 48];
    fn sha384(&self, msg: &[u8]) -> [u8; 48];
    /// Only where a protocol prescribes it (OAuth PKCE S256), never for own constructions.
    fn sha256(&self, msg: &[u8]) -> [u8; 32];
    /// `sha256` of a whole file (a release's `SHA256SUMS`), read piece by piece.
    fn sha256_reader(&self, data: &mut dyn std::io::Read) -> std::io::Result<[u8; 32]>;
}

/// AWS-LC. Built in FIPS mode (`aws-lc-rs/fips`) it is the validated module on
/// Linux; elsewhere it serves as the development provider until the platform
/// module is wired in.
pub struct AwsLc;

impl CryptoProvider for AwsLc {
    fn random(&self, out: &mut [u8]) -> Result<(), CryptoError> {
        aws_lc_rs::rand::fill(out).map_err(|_| CryptoError::Provider("DRBG"))
    }

    fn aes256gcm_seal(
        &self,
        key: &[u8; 32],
        iv: &[u8; 12],
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| CryptoError::Provider("AES key"))?);
        let mut buf = plaintext.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(*iv), Aad::from(aad), &mut buf)
            .map_err(|_| CryptoError::Provider("AES-GCM seal"))?;
        Ok(buf)
    }

    fn aes256gcm_open(
        &self,
        key: &[u8; 32],
        iv: &[u8; 12],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| CryptoError::Provider("AES key"))?);
        let mut buf = Zeroizing::new(sealed.to_vec());
        let len = key
            .open_in_place(Nonce::assume_unique_for_key(*iv), Aad::from(aad), &mut buf)
            .map_err(|_| CryptoError::Decrypt)?
            .len();
        buf.truncate(len);
        Ok(buf)
    }

    fn hkdf_sha512(&self, ikm: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) -> Result<(), CryptoError> {
        use aws_lc_rs::hkdf::{HKDF_SHA512, KeyType, Salt};
        struct Len(usize);
        impl KeyType for Len {
            fn len(&self) -> usize {
                self.0
            }
        }
        let info = [info];
        Salt::new(HKDF_SHA512, salt)
            .extract(ikm)
            .expand(&info, Len(out.len()))
            .and_then(|okm| okm.fill(out))
            .map_err(|_| CryptoError::Provider("HKDF"))
    }

    fn hmac_sha384(&self, key: &[u8], msg: &[u8]) -> [u8; 48] {
        use aws_lc_rs::hmac::{HMAC_SHA384, Key, sign};
        let tag = sign(&Key::new(HMAC_SHA384, key), msg);
        tag.as_ref().try_into().expect("HMAC-SHA-384 yields 48 bytes")
    }

    fn sha384(&self, msg: &[u8]) -> [u8; 48] {
        use aws_lc_rs::digest::{SHA384, digest};
        digest(&SHA384, msg).as_ref().try_into().expect("SHA-384 yields 48 bytes")
    }

    fn sha256(&self, msg: &[u8]) -> [u8; 32] {
        use aws_lc_rs::digest::{SHA256, digest};
        digest(&SHA256, msg).as_ref().try_into().expect("SHA-256 yields 32 bytes")
    }

    fn sha256_reader(&self, data: &mut dyn std::io::Read) -> std::io::Result<[u8; 32]> {
        use aws_lc_rs::digest::{Context, SHA256};
        let mut hash = Context::new(&SHA256);
        let mut buf = vec![0; 64 * 1024];
        loop {
            match data.read(&mut buf)? {
                0 => return Ok(hash.finish().as_ref().try_into().expect("SHA-256 yields 32 bytes")),
                n => hash.update(&buf[..n]),
            }
        }
    }
}

/// Root secrets: the master key `K` (rotates) and the ID key `K_id` (long-lived).
pub struct MasterKeys {
    k: Zeroizing<[u8; 32]>,
    k_id: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for MasterKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKeys(<secret>)")
    }
}

const RECOVERY_CHECKSUM_LEN: usize = 4;

impl MasterKeys {
    pub fn generate(p: &dyn CryptoProvider) -> Result<Self, CryptoError> {
        let mut keys = MasterKeys { k: Zeroizing::new([0; 32]), k_id: Zeroizing::new([0; 32]) };
        p.random(keys.k.as_mut())?;
        p.random(keys.k_id.as_mut())?;
        Ok(keys)
    }

    /// `K ‖ K_id ‖ checksum`, Base32 in groups of four.
    pub fn recovery_code(&self, p: &dyn CryptoProvider) -> Zeroizing<String> {
        let mut raw = Zeroizing::new(Vec::with_capacity(64 + RECOVERY_CHECKSUM_LEN));
        raw.extend_from_slice(self.k.as_ref());
        raw.extend_from_slice(self.k_id.as_ref());
        let sum = p.sha384(&raw);
        raw.extend_from_slice(&sum[..RECOVERY_CHECKSUM_LEN]);
        let mut encoded = Zeroizing::new(BASE32_NOPAD.encode(&raw));
        let grouped =
            encoded.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-");
        encoded.zeroize();
        Zeroizing::new(grouped)
    }

    pub fn from_recovery_code(p: &dyn CryptoProvider, code: &str) -> Result<Self, CryptoError> {
        let cleaned: Zeroizing<String> = Zeroizing::new(
            code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect(),
        );
        let raw = Zeroizing::new(
            BASE32_NOPAD.decode(cleaned.as_bytes()).map_err(|_| CryptoError::Malformed("crypto.recoveryCode"))?,
        );
        if raw.len() != 64 + RECOVERY_CHECKSUM_LEN {
            return Err(CryptoError::Malformed("crypto.codeLength"));
        }
        let (body, sum) = raw.split_at(64);
        if p.sha384(body)[..RECOVERY_CHECKSUM_LEN] != *sum {
            return Err(CryptoError::Malformed("crypto.codeChecksum"));
        }
        let mut keys = MasterKeys { k: Zeroizing::new([0; 32]), k_id: Zeroizing::new([0; 32]) };
        keys.k.copy_from_slice(&body[..32]);
        keys.k_id.copy_from_slice(&body[32..]);
        Ok(keys)
    }

    /// `K ‖ K_id` (64 bytes), e.g. to seal a group key with the user's own key.
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(64));
        out.extend_from_slice(self.k.as_ref());
        out.extend_from_slice(self.k_id.as_ref());
        out
    }

    pub fn from_bytes(raw: &[u8]) -> Result<Self, CryptoError> {
        if raw.len() != 64 {
            return Err(CryptoError::Malformed("crypto.codeLength"));
        }
        let mut keys = MasterKeys { k: Zeroizing::new([0; 32]), k_id: Zeroizing::new([0; 32]) };
        keys.k.copy_from_slice(&raw[..32]);
        keys.k_id.copy_from_slice(&raw[32..]);
        Ok(keys)
    }

    /// A new `K` with the same `K_id`: the IDs at Google stay, the content gets
    /// a new key. Whoever only knows the old `K` reads nothing written afterwards.
    pub fn rotated(&self, p: &dyn CryptoProvider) -> Result<Self, CryptoError> {
        let mut keys = MasterKeys { k: Zeroizing::new([0; 32]), k_id: self.k_id.clone() };
        p.random(keys.k.as_mut())?;
        Ok(keys)
    }

    /// Derives the working keys. `K` itself is never used directly.
    pub fn derive(&self, p: &dyn CryptoProvider) -> Result<WorkingKeys, CryptoError> {
        let mut enc = Zeroizing::new([0u8; 32]);
        p.hkdf_sha512(self.k.as_ref(), b"", b"kaboome/enc/v1", enc.as_mut())?;
        let key_id = HEXLOWER.encode(&p.hmac_sha384(self.k.as_ref(), b"kaboome/key-id/v1")[..8]);
        let mut id = Zeroizing::new([0u8; 32]);
        p.hkdf_sha512(self.k_id.as_ref(), b"", b"kaboome/id/v1", id.as_mut())?;
        Ok(WorkingKeys { key_id, enc, id })
    }
}

/// Derived keys used at runtime.
pub struct WorkingKeys {
    key_id: String,
    enc: Zeroizing<[u8; 32]>,
    id: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for WorkingKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WorkingKeys(key_id={}, <secret>)", self.key_id)
    }
}

impl WorkingKeys {
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// Opaque, stable identifier usable as a Google event ID (base32hex, 32 chars).
    /// `domain` separates ID spaces (records, blockers, …).
    pub fn opaque_id(&self, p: &dyn CryptoProvider, domain: &str, parts: &[&str]) -> String {
        let mut msg = Vec::new();
        for field in std::iter::once(domain).chain(parts.iter().copied()) {
            msg.extend_from_slice(&(field.len() as u32).to_be_bytes());
            msg.extend_from_slice(field.as_bytes());
        }
        let mac = p.hmac_sha384(self.id.as_ref(), &msg);
        BASE32HEX_NOPAD.encode(&mac[..20]).to_ascii_lowercase()
    }
}

/// Deterministic IV construction, SP 800-38D § 8.2.1: 64-bit fixed field (random
/// per process) ‖ 32-bit invocation counter. Nothing is persisted, so restoring a
/// backup can never replay a counter.
pub struct IvSequence {
    state: Mutex<([u8; 8], u32)>,
}

impl IvSequence {
    pub fn new(p: &dyn CryptoProvider) -> Result<Self, CryptoError> {
        let mut fixed = [0u8; 8];
        p.random(&mut fixed)?;
        Ok(IvSequence { state: Mutex::new((fixed, 0)) })
    }

    pub fn next(&self, p: &dyn CryptoProvider) -> Result<[u8; 12], CryptoError> {
        let mut st = self.state.lock().map_err(|_| CryptoError::Provider("IV state poisoned"))?;
        if st.1 == u32::MAX {
            p.random(&mut st.0)?;
            st.1 = 0;
        }
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&st.0);
        iv[8..].copy_from_slice(&st.1.to_be_bytes());
        st.1 += 1;
        Ok(iv)
    }
}

const ENVELOPE_PREFIX: &str = "kaboome:";
/// Plain payload.
const V1: &str = "v1";
/// Payload compressed with Deflate before sealing (records, which grow with their
/// checklist log). Compression comes before padding, so the padded size still
/// reveals almost nothing.
const V2: &str = "v2";
const PAD_BLOCK: usize = 1024;
/// What a compressed payload may unpack to at most.
const MAX_PLAIN: u64 = 16 * 1024 * 1024;

/// Seals and opens the envelopes stored at Google.
pub struct Sealer<'a> {
    pub provider: &'a dyn CryptoProvider,
    pub keys: &'a WorkingKeys,
    pub ivs: &'a IvSequence,
}

impl Sealer<'_> {
    /// `kaboome:v1:<key-id>:<base64url(iv ‖ ciphertext ‖ tag)>`. The plaintext is
    /// length-prefixed and zero-padded to a multiple of 1 KiB so the size
    /// reveals almost nothing about the content.
    pub fn seal(&self, kind: &str, record_id: &str, payload: &[u8]) -> Result<String, CryptoError> {
        self.seal_as(V1, kind, record_id, payload)
    }

    /// Like `seal`, with the payload compressed first (`kaboome:v2:…`).
    pub fn seal_compressed(&self, kind: &str, record_id: &str, payload: &[u8]) -> Result<String, CryptoError> {
        use std::io::Read;
        let mut packed = Zeroizing::new(Vec::new());
        flate2::read::DeflateEncoder::new(payload, flate2::Compression::best())
            .read_to_end(&mut packed)
            .map_err(|_| CryptoError::Provider("Deflate"))?;
        self.seal_as(V2, kind, record_id, &packed)
    }

    fn seal_as(&self, version: &str, kind: &str, record_id: &str, payload: &[u8]) -> Result<String, CryptoError> {
        let len = u32::try_from(payload.len()).map_err(|_| CryptoError::Malformed("crypto.payloadTooLarge"))?;
        let padded_len = (4 + payload.len()).div_ceil(PAD_BLOCK) * PAD_BLOCK;
        let mut padded = Zeroizing::new(Vec::with_capacity(padded_len));
        padded.extend_from_slice(&len.to_be_bytes());
        padded.extend_from_slice(payload);
        padded.resize(padded_len, 0);

        let iv = self.ivs.next(self.provider)?;
        let aad = aad(version, self.keys.key_id(), record_id, kind);
        let sealed = self.provider.aes256gcm_seal(&self.keys.enc, &iv, &aad, &padded)?;
        let mut blob = Vec::with_capacity(12 + sealed.len());
        blob.extend_from_slice(&iv);
        blob.extend_from_slice(&sealed);
        Ok(format!("{ENVELOPE_PREFIX}{version}:{}:{}", self.keys.key_id(), BASE64URL_NOPAD.encode(&blob)))
    }

    /// Opens a `v1` or `v2` envelope.
    pub fn open(&self, kind: &str, record_id: &str, envelope: &str) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        let rest = envelope.trim().strip_prefix(ENVELOPE_PREFIX).ok_or(CryptoError::Malformed("crypto.notEnvelope"))?;
        let (version, rest) = rest.split_once(':').ok_or(CryptoError::Malformed("crypto.notEnvelope"))?;
        if version != V1 && version != V2 {
            return Err(CryptoError::Malformed("crypto.notEnvelope"));
        }
        let (key_id, b64) = rest.split_once(':').ok_or(CryptoError::Malformed("crypto.keyIdMissing"))?;
        if key_id != self.keys.key_id() {
            return Err(CryptoError::UnknownKey(key_id.to_owned()));
        }
        let blob = BASE64URL_NOPAD.decode(b64.as_bytes()).map_err(|_| CryptoError::Malformed("crypto.base64"))?;
        if blob.len() < 12 + 16 + PAD_BLOCK {
            return Err(CryptoError::Malformed("crypto.tooShort"));
        }
        let iv: [u8; 12] = blob[..12].try_into().unwrap();
        let padded =
            self.provider.aes256gcm_open(&self.keys.enc, &iv, &aad(version, key_id, record_id, kind), &blob[12..])?;
        let len = u32::from_be_bytes(padded[..4].try_into().unwrap()) as usize;
        if 4 + len > padded.len() || padded[4 + len..].iter().any(|b| *b != 0) {
            return Err(CryptoError::Malformed("crypto.padding"));
        }
        let payload = &padded[4..4 + len];
        if version == V1 {
            return Ok(Zeroizing::new(payload.to_vec()));
        }
        use std::io::Read;
        let mut out = Zeroizing::new(Vec::new());
        flate2::read::DeflateDecoder::new(payload)
            .take(MAX_PLAIN + 1)
            .read_to_end(&mut out)
            .map_err(|_| CryptoError::Malformed("crypto.inflate"))?;
        if out.len() as u64 > MAX_PLAIN {
            return Err(CryptoError::Malformed("crypto.inflate"));
        }
        Ok(out)
    }

    /// The key ID an envelope names, if it is one.
    pub fn key_id_of(envelope: &str) -> Option<&str> {
        let rest = envelope.trim().strip_prefix(ENVELOPE_PREFIX)?;
        let (_, rest) = rest.split_once(':')?;
        rest.split_once(':').map(|(k, _)| k)
    }
}

/// Length-prefixed fields, so no two different contexts encode to the same AAD.
fn aad(version: &str, key_id: &str, record_id: &str, kind: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for field in [version, key_id, record_id, kind] {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (MasterKeys, WorkingKeys, IvSequence) {
        let master = MasterKeys::generate(&AwsLc).unwrap();
        let keys = master.derive(&AwsLc).unwrap();
        let ivs = IvSequence::new(&AwsLc).unwrap();
        (master, keys, ivs)
    }

    #[test]
    fn seal_open_roundtrip_and_padding() {
        let (_, keys, ivs) = setup();
        let s = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs };
        let short = s.seal("task", "rec1", b"kurz").unwrap();
        let longer = s.seal("task", "rec1", &[b'x'; 200]).unwrap();
        assert_eq!(short.len(), longer.len(), "length must not reveal the content");
        assert_eq!(&*s.open("task", "rec1", &short).unwrap(), b"kurz");
    }

    #[test]
    fn context_is_bound() {
        let (_, keys, ivs) = setup();
        let s = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs };
        let env = s.seal("task", "rec1", b"secret").unwrap();
        assert_eq!(s.open("task", "rec2", &env), Err(CryptoError::Decrypt));
        assert_eq!(s.open("event", "rec1", &env), Err(CryptoError::Decrypt));

        let mut tampered = env.clone().into_bytes();
        let last = tampered.len() - 5;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(s.open("task", "rec1", std::str::from_utf8(&tampered).unwrap()).is_err());
    }

    #[test]
    fn compressed_envelopes_open_and_are_much_shorter_for_logs() {
        let (_, keys, ivs) = setup();
        let s = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs };
        let log: String = (0..80)
            .map(|i| format!("202612{:02}T0600{:02}Z 202612{:02}T060000Z 7c359578 +1,", 1 + i % 28, i % 60, 1 + i % 28))
            .collect();
        let plain = s.seal("record", "r", log.as_bytes()).unwrap();
        let packed = s.seal_compressed("record", "r", log.as_bytes()).unwrap();
        assert!(
            packed.starts_with("kaboome:v2:") && packed.len() * 2 < plain.len(),
            "{} vs {}",
            packed.len(),
            plain.len()
        );
        assert_eq!(&*s.open("record", "r", &packed).unwrap(), log.as_bytes());
        assert_eq!(&*s.open("record", "r", &plain).unwrap(), log.as_bytes(), "v1 still opens");
        assert_eq!(Sealer::key_id_of(&packed), Some(keys.key_id()));

        // The version is bound: a v2 envelope relabelled v1 (or cut short) does not open.
        let relabelled = packed.replacen("kaboome:v2:", "kaboome:v1:", 1);
        assert_eq!(s.open("record", "r", &relabelled), Err(CryptoError::Decrypt));
        assert!(s.open("record", "r", &packed[..packed.len() - 4]).is_err());
    }

    #[test]
    fn other_key_cannot_open() {
        let (_, keys, ivs) = setup();
        let (_, other, _) = setup();
        let env = Sealer { provider: &AwsLc, keys: &keys, ivs: &ivs }.seal("task", "r", b"x").unwrap();
        let res = Sealer { provider: &AwsLc, keys: &other, ivs: &ivs }.open("task", "r", &env);
        assert!(matches!(res, Err(CryptoError::UnknownKey(_))));
    }

    #[test]
    fn ivs_never_repeat_and_rollover_changes_fixed_field() {
        let ivs = IvSequence::new(&AwsLc).unwrap();
        let a = ivs.next(&AwsLc).unwrap();
        let b = ivs.next(&AwsLc).unwrap();
        assert_ne!(a, b);
        assert_eq!(a[..8], b[..8]);
        ivs.state.lock().unwrap().1 = u32::MAX;
        let c = ivs.next(&AwsLc).unwrap();
        assert_ne!(c[..8], a[..8]);
        assert_eq!(c[8..], [0, 0, 0, 0]);
    }

    #[test]
    fn recovery_code_roundtrip_and_typo_detection() {
        let (master, keys, _) = setup();
        let code = master.recovery_code(&AwsLc);
        let restored = MasterKeys::from_recovery_code(&AwsLc, &code.to_lowercase()).unwrap();
        assert_eq!(restored.derive(&AwsLc).unwrap().key_id(), keys.key_id());

        let mut typo = code.to_string().into_bytes();
        typo[0] = if typo[0] == b'A' { b'B' } else { b'A' };
        assert!(MasterKeys::from_recovery_code(&AwsLc, std::str::from_utf8(&typo).unwrap()).is_err());
    }

    #[test]
    fn opaque_ids_are_stable_valid_google_ids_and_domain_separated() {
        let (_, keys, _) = setup();
        let a = keys.opaque_id(&AwsLc, "record", &["uid-1"]);
        assert_eq!(a, keys.opaque_id(&AwsLc, "record", &["uid-1"]));
        assert_ne!(a, keys.opaque_id(&AwsLc, "blocker", &["uid-1"]));
        assert_ne!(keys.opaque_id(&AwsLc, "x", &["ab", "c"]), keys.opaque_id(&AwsLc, "x", &["a", "bc"]));
        // Google: 5–1024 chars from base32hex (a–v, 0–9).
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c)));
    }
}
