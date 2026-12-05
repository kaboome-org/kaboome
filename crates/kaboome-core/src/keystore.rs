//! Where the master keys live between runs.
//!
//! The target is a hardware-backed OS keystore (Keychain with user presence,
//! Android StrongBox, TPM), see ARCHITECTURE.md › Crypto. Until that exists,
//! `DevFileKeystore` keeps them in a 0600 file. It is for development only.

use std::fs;
use std::path::PathBuf;

use zeroize::Zeroizing;

use crate::crypto::{CryptoProvider, MasterKeys};

pub trait Keystore {
    fn load(&self, p: &dyn CryptoProvider) -> Result<MasterKeys, String>;
    fn store(&self, p: &dyn CryptoProvider, keys: &MasterKeys) -> Result<(), String>;
    /// Replaces the stored keys (after a rotation).
    fn replace(&self, p: &dyn CryptoProvider, keys: &MasterKeys) -> Result<(), String>;
}

/// DEVELOPMENT ONLY: keys in a plain file next to the state database.
pub struct DevFileKeystore(pub PathBuf);

impl Keystore for DevFileKeystore {
    fn load(&self, p: &dyn CryptoProvider) -> Result<MasterKeys, String> {
        let code = Zeroizing::new(
            fs::read_to_string(&self.0).map_err(|e| t!("keys.notFound", path = self.0.display(), error = e))?,
        );
        MasterKeys::from_recovery_code(p, &code).map_err(|e| e.to_string())
    }

    fn store(&self, p: &dyn CryptoProvider, keys: &MasterKeys) -> Result<(), String> {
        use std::io::Write;
        let code = keys.recovery_code(p);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(&self.0).map_err(|e| format!("{}: {e}", self.0.display()))?;
        f.write_all(code.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| e.to_string())
    }

    fn replace(&self, p: &dyn CryptoProvider, keys: &MasterKeys) -> Result<(), String> {
        let tmp = self.0.with_extension("new");
        let _ = fs::remove_file(&tmp);
        DevFileKeystore(tmp.clone()).store(p, keys)?;
        fs::rename(&tmp, &self.0).map_err(|e| format!("{}: {e}", self.0.display()))
    }
}
