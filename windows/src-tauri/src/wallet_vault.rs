//! Windows DPAPI + `.cloakvault` key-wrapping vault for Cloak Shielded Wallet.
//!
//! Mirrors macOS `ShieldedWalletVault.swift` semantics:
//! - One shielded wallet per local Cloak profile (never synced to cloud).
//! - Adding a wallet never overwrites an existing saved secret (`AlreadySaved`);
//!   secrets are removed only by an explicit Forget operation.
//! - On Windows, encrypts secret bytes with Win32 DPAPI (`CryptProtectData` /
//!   `CryptUnprotectData`, current-user scope, `CRYPTPROTECT_UI_FORBIDDEN`) via
//!   `cloak_core::SecretStore` using profile-bound domain-separated entropy.
//! - Stores the sealed envelope in `<data_dir>/Shielded Wallet/wallet.cloakvault`
//!   with owner-only ACLs (`0o700` folder / `0o600` file on Unix, protected
//!   owner-only DACL on Windows).
//! - Scrubs plaintext secret buffers on drop via `zeroize::Zeroizing`.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cloak_core::{
    SecretStore, make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

const VAULT_FOLDER_NAME: &str = "Shielded Wallet";
const VAULT_FILE_NAME: &str = "wallet.cloakvault";
const VAULT_ENVELOPE_VERSION: u32 = 1;
const ENTROPY_DOMAIN: &[u8] = b"sh.regents.cloak.shielded-wallet/v1/";

#[derive(Debug, Error)]
pub enum WalletVaultError {
    #[error("A wallet is already saved on this PC.")]
    AlreadySaved,
    #[error("No wallet is saved on this PC.")]
    NotFound,
    #[error("The wallet secret format is not valid.")]
    InvalidSecret,
    #[error("Cloak couldn’t open the wallet’s folder.")]
    FolderUnavailable,
    #[error("Cloak couldn’t access the local Windows credential vault ({0}).")]
    VaultProtection(String),
    #[error("The saved shielded wallet vault could not be read or verified.")]
    CorruptVault,
    #[error("Cloak couldn’t delete the wallet’s saved state. Try again.")]
    CleanupFailed,
}

/// The shielded wallet secret in the exact JSON shape `cloak-wallet`'s `open`
/// expects: `{"phrase":"..."}` or `{"viewingKey":"..."}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShieldedSecret {
    Phrase(String),
    ViewingKey(String),
}

impl Drop for ShieldedSecret {
    fn drop(&mut self) {
        match self {
            ShieldedSecret::Phrase(text) | ShieldedSecret::ViewingKey(text) => text.zeroize(),
        }
    }
}

impl ShieldedSecret {
    /// Normalizes a user-entered recovery phrase (lowercase words separated by
    /// single ASCII spaces), mirroring `ShieldedWalletView.swift:407`.
    pub fn normalized_phrase(raw: &str) -> Result<Self, WalletVaultError> {
        let normalized: String = raw
            .split_whitespace()
            .map(|w| w.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        if normalized.is_empty() {
            return Err(WalletVaultError::InvalidSecret);
        }
        Ok(Self::Phrase(normalized))
    }

    /// Normalizes a user-entered viewing key (trimmed non-empty string).
    pub fn normalized_viewing_key(raw: &str) -> Result<Self, WalletVaultError> {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return Err(WalletVaultError::InvalidSecret);
        }
        Ok(Self::ViewingKey(trimmed))
    }

    /// Serializes to exact `cloak-wallet` JSON bytes inside a zeroizing buffer.
    pub fn to_zeroizing_json(&self) -> Result<Zeroizing<Vec<u8>>, WalletVaultError> {
        let bytes = serde_json::to_vec(self).map_err(|_| WalletVaultError::InvalidSecret)?;
        Ok(Zeroizing::new(bytes))
    }

    /// Parses and validates exact `cloak-wallet` secret JSON bytes.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, WalletVaultError> {
        let secret: Self =
            serde_json::from_slice(bytes).map_err(|_| WalletVaultError::InvalidSecret)?;
        match &secret {
            Self::Phrase(p) if !p.trim().is_empty() => Ok(secret),
            Self::ViewingKey(k) if !k.trim().is_empty() => Ok(secret),
            _ => Err(WalletVaultError::InvalidSecret),
        }
    }
}

/// Seam over OS key-wrapping (Windows DPAPI `CryptProtectData` / `CryptUnprotectData`
/// in production, replaceable by deterministic fakes in tests).
pub trait VaultProtector: Send + Sync {
    fn cipher_id(&self) -> &'static str;
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
}

/// Production OS key-wrapping adapter backed by `cloak_core::SecretStore`.
///
/// - On Windows: Win32 DPAPI (`CryptProtectData` / `CryptUnprotectData`,
///   current-user scope, `CRYPTPROTECT_UI_FORBIDDEN`).
/// - On Unix (macOS dev/CI builds): owner-only `0o600` local key + ChaCha20-Poly1305.
pub struct OsDpapiProtector {
    store: SecretStore,
}

impl OsDpapiProtector {
    pub fn new(key_dir: impl Into<PathBuf>) -> Self {
        Self {
            store: SecretStore::new(key_dir),
        }
    }
}

impl VaultProtector for OsDpapiProtector {
    fn cipher_id(&self) -> &'static str {
        #[cfg(windows)]
        {
            "dpapi-current-user"
        }
        #[cfg(not(windows))]
        {
            "unix-chacha20poly1305"
        }
    }

    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        self.store
            .protect(plaintext, entropy)
            .map_err(|e| e.to_string())
    }

    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        self.store
            .unprotect(ciphertext, entropy)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedWalletEnvelope {
    version: u32,
    profile_hash: String,
    cipher: String,
    payload_base64: String,
}

/// Deep module managing the profile-scoped shielded wallet folder and sealed
/// `.cloakvault` secret file.
pub struct ShieldedWalletVault {
    data_dir: PathBuf,
    protector: Box<dyn VaultProtector>,
}

impl ShieldedWalletVault {
    /// Creates a vault using the platform OS protector (DPAPI on Windows).
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        let protector = Box::new(OsDpapiProtector::new(dir.clone()));
        Self {
            data_dir: dir,
            protector,
        }
    }

    /// Creates a vault with an injected `VaultProtector` adapter (for tests).
    #[cfg(test)]
    pub fn with_protector(
        data_dir: impl Into<PathBuf>,
        protector: Box<dyn VaultProtector>,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            protector,
        }
    }

    /// Owner-only directory holding `wallet.cloakvault`, `*.state`, and `test-chain.json`.
    pub fn folder(&self) -> PathBuf {
        self.data_dir.join(VAULT_FOLDER_NAME)
    }

    /// Path to the DPAPI-wrapped `.cloakvault` file.
    pub fn vault_path(&self) -> PathBuf {
        self.folder().join(VAULT_FILE_NAME)
    }

    /// Ensures the wallet folder exists with owner-only permissions (`0o700` / owner DACL)
    /// and rejects symlinks.
    pub fn prepare_folder(&self) -> Result<PathBuf, WalletVaultError> {
        let folder = self.folder();
        if let Ok(meta) = fs::symlink_metadata(&folder)
            && meta.file_type().is_symlink()
        {
            return Err(WalletVaultError::FolderUnavailable);
        }
        make_owner_only_dir(&folder).map_err(|_| WalletVaultError::FolderUnavailable)?;
        Ok(folder)
    }

    /// Returns whether a shielded wallet secret is saved without decrypting it.
    pub fn exists(&self) -> Result<bool, WalletVaultError> {
        let path = self.vault_path();
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(WalletVaultError::CorruptVault);
                }
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(WalletVaultError::FolderUnavailable),
        }
    }

    /// Reads and decrypts the saved wallet secret JSON bytes into a zeroizing buffer,
    /// returning `Ok(None)` when no wallet is saved.
    pub fn read_secret_bytes(&self) -> Result<Option<Zeroizing<Vec<u8>>>, WalletVaultError> {
        let path = self.vault_path();
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(WalletVaultError::CorruptVault);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(WalletVaultError::FolderUnavailable),
        }

        let raw = fs::read(&path).map_err(|_| WalletVaultError::CorruptVault)?;
        let envelope: SealedWalletEnvelope =
            serde_json::from_slice(&raw).map_err(|_| WalletVaultError::CorruptVault)?;
        if envelope.version != VAULT_ENVELOPE_VERSION {
            return Err(WalletVaultError::CorruptVault);
        }

        let expected_hash = self.profile_hash_hex();
        if envelope.profile_hash != expected_hash {
            return Err(WalletVaultError::CorruptVault);
        }

        let ciphertext = BASE64
            .decode(envelope.payload_base64.as_bytes())
            .map_err(|_| WalletVaultError::CorruptVault)?;
        let entropy = self.entropy_bytes();
        let plaintext = Zeroizing::new(
            self.protector
                .unprotect(&ciphertext, &entropy)
                .map_err(WalletVaultError::VaultProtection)?,
        );

        // Validate secret structure before returning.
        let _ = ShieldedSecret::from_json_bytes(&plaintext)?;
        Ok(Some(plaintext))
    }

    /// Reads and decodes the typed secret (zeroized on drop).
    pub fn read_secret(&self) -> Result<Option<ShieldedSecret>, WalletVaultError> {
        match self.read_secret_bytes()? {
            Some(bytes) => Ok(Some(ShieldedSecret::from_json_bytes(&bytes)?)),
            None => Ok(None),
        }
    }

    /// Saves a new wallet secret uniquely. Never overwrites an existing wallet.
    pub fn add_unique(&self, secret: &ShieldedSecret) -> Result<(), WalletVaultError> {
        let _ = self.prepare_folder()?;
        let path = self.vault_path();
        if self.exists()? {
            return Err(WalletVaultError::AlreadySaved);
        }

        let plain = secret.to_zeroizing_json()?;
        let entropy = self.entropy_bytes();
        let ciphertext = self
            .protector
            .protect(&plain, &entropy)
            .map_err(WalletVaultError::VaultProtection)?;

        let envelope = SealedWalletEnvelope {
            version: VAULT_ENVELOPE_VERSION,
            profile_hash: self.profile_hash_hex(),
            cipher: self.protector.cipher_id().to_string(),
            payload_base64: BASE64.encode(&ciphertext),
        };
        let encoded = serde_json::to_vec_pretty(&envelope)
            .map_err(|e| WalletVaultError::VaultProtection(e.to_string()))?;

        // Re-check immediately before write to enforce non-overwriting semantics.
        if path.exists() {
            return Err(WalletVaultError::AlreadySaved);
        }
        write_owner_only_atomically(&path, &encoded)
            .map_err(|e| WalletVaultError::VaultProtection(e.to_string()))?;
        set_owner_only_file_permissions(&path)
            .map_err(|e| WalletVaultError::VaultProtection(e.to_string()))?;
        Ok(())
    }

    /// Deletes all saved `*.state` and `*.state2` files first, then removes `wallet.cloakvault`.
    /// Mirrors `ShieldedWallet.swift:312-333`: saved chain state is rebuildable by
    /// sync, so state goes first and a cleanup failure aborts before touching the secret.
    pub fn forget_all(&self) -> Result<(), WalletVaultError> {
        let folder = self.prepare_folder()?;
        let entries = fs::read_dir(&folder).map_err(|_| WalletVaultError::CleanupFailed)?;
        for entry in entries {
            let entry = entry.map_err(|_| WalletVaultError::CleanupFailed)?;
            let entry_path = entry.path();
            if entry_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("state") || ext.eq_ignore_ascii_case("state2")
                })
            {
                fs::remove_file(&entry_path).map_err(|_| WalletVaultError::CleanupFailed)?;
            }
        }

        let path = self.vault_path();
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(WalletVaultError::NotFound)
            }
            Err(_) => Err(WalletVaultError::CleanupFailed),
        }
    }

    /// Computes a stable profile hash bound to this Cloak data directory.
    fn profile_hash_hex(&self) -> String {
        let canonical = canonical_profile_key(&self.data_dir);
        let mut hasher = Sha256::new();
        hasher.update(ENTROPY_DOMAIN);
        hasher.update(canonical.as_bytes());
        hex::encode(hasher.finalize())
    }

    fn entropy_bytes(&self) -> Vec<u8> {
        let canonical = canonical_profile_key(&self.data_dir);
        let mut out = Vec::with_capacity(ENTROPY_DOMAIN.len() + canonical.len());
        out.extend_from_slice(ENTROPY_DOMAIN);
        out.extend_from_slice(canonical.as_bytes());
        out
    }
}

fn canonical_profile_key(dir: &Path) -> String {
    let resolved = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    resolved.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct XorTestProtector(u8);

    impl VaultProtector for XorTestProtector {
        fn cipher_id(&self) -> &'static str {
            "test-xor"
        }

        fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
            let key = Sha256::digest(entropy);
            Ok(plaintext
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ key[i % key.len()] ^ self.0)
                .collect())
        }

        fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
            self.protect(ciphertext, entropy)
        }
    }

    #[test]
    fn roundtrip_and_non_overwrite_with_os_protector() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ShieldedWalletVault::new(dir.path());
        assert!(!vault.exists().unwrap());
        assert!(vault.read_secret().unwrap().is_none());

        let secret = ShieldedSecret::normalized_phrase(
            "  Abandon ABANDON abandon abandon abandon abandon abandon abandon abandon abandon abandon about ",
        )
        .unwrap();
        assert_eq!(
            secret,
            ShieldedSecret::Phrase(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
                    .to_string()
            )
        );

        vault.add_unique(&secret).unwrap();
        assert!(vault.exists().unwrap());

        // Plaintext phrase must never appear in the on-disk `.cloakvault` file.
        let disk_bytes = fs::read(vault.vault_path()).unwrap();
        assert!(
            !String::from_utf8_lossy(&disk_bytes).contains("abandon"),
            "vault file must not contain plaintext recovery words"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(vault.folder()).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(vault.vault_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        // Adding a second wallet fails closed without overwriting.
        let other = ShieldedSecret::normalized_viewing_key("0zk-view-key-example").unwrap();
        assert!(matches!(
            vault.add_unique(&other),
            Err(WalletVaultError::AlreadySaved)
        ));

        // Reading restores the exact original secret.
        let loaded = vault.read_secret().unwrap().unwrap();
        assert_eq!(loaded, secret);
    }

    #[test]
    fn forget_removes_state_files_and_vault() {
        let dir = tempfile::tempdir().unwrap();
        let vault =
            ShieldedWalletVault::with_protector(dir.path(), Box::new(XorTestProtector(0x5A)));
        let secret = ShieldedSecret::normalized_viewing_key("vk_12345").unwrap();
        vault.add_unique(&secret).unwrap();

        let state_a = vault.folder().join("wallet1-1.state");
        let state_b = vault.folder().join("wallet1-11155111.state");
        let state_v2 = vault.folder().join("wallet1-1.state2");
        let keep_note = vault.folder().join("notes.txt");
        fs::write(&state_a, b"state-a").unwrap();
        fs::write(&state_b, b"state-b").unwrap();
        fs::write(&state_v2, b"state-v2").unwrap();
        fs::write(&keep_note, b"keep").unwrap();

        vault.forget_all().unwrap();
        assert!(!state_a.exists());
        assert!(!state_b.exists());
        assert!(!state_v2.exists());
        assert!(!vault.exists().unwrap());
        assert!(keep_note.exists());
    }

    #[test]
    fn tampered_envelope_or_wrong_profile_fails_closed() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let vault_a =
            ShieldedWalletVault::with_protector(dir_a.path(), Box::new(XorTestProtector(0x33)));
        let vault_b =
            ShieldedWalletVault::with_protector(dir_b.path(), Box::new(XorTestProtector(0x33)));

        let secret = ShieldedSecret::normalized_viewing_key("vk_bound_to_a").unwrap();
        vault_a.add_unique(&secret).unwrap();

        // Copy sealed file from profile A into profile B -> must fail closed on profile hash mismatch.
        vault_b.prepare_folder().unwrap();
        fs::copy(vault_a.vault_path(), vault_b.vault_path()).unwrap();
        assert!(matches!(
            vault_b.read_secret(),
            Err(WalletVaultError::CorruptVault)
        ));
    }
}
