//! Windows DPAPI + `.cloakvault` key-wrapping vault for Cloak Shielded Wallet.
//! Mirrors macOS `ShieldedWalletVault.swift`: one profile-bound shielded wallet,
//! non-overwriting `add_unique`, symlink refusal, owner-only ACLs, and zeroize on drop.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cloak_core::{SecretStore, make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically};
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
    #[error("A wallet is already saved on this device.")] AlreadySaved,
    #[error("No wallet is saved on this device.")] NotFound,
    #[error("The wallet secret format is not valid.")] InvalidSecret,
    #[error("Cloak couldn’t open the wallet’s folder.")] FolderUnavailable,
    #[error("Cloak couldn’t access the local credential vault ({0}).")] VaultProtection(String),
    #[error("The saved Cloak Private Funds vault could not be read or verified.")] CorruptVault,
    #[error("Cloak couldn’t delete the wallet’s saved state. Try again.")] CleanupFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShieldedSecret { Phrase(String), ViewingKey(String) }

impl Drop for ShieldedSecret {
    fn drop(&mut self) { match self { Self::Phrase(t) | Self::ViewingKey(t) => t.zeroize() } }
}

impl ShieldedSecret {
    pub fn normalized_phrase(raw: &str) -> Result<Self, WalletVaultError> {
        let norm: String = raw.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>().join(" ");
        if norm.is_empty() { Err(WalletVaultError::InvalidSecret) } else { Ok(Self::Phrase(norm)) }
    }
    pub fn normalized_viewing_key(raw: &str) -> Result<Self, WalletVaultError> {
        let t = raw.trim().to_string();
        if t.is_empty() { Err(WalletVaultError::InvalidSecret) } else { Ok(Self::ViewingKey(t)) }
    }
    pub fn to_zeroizing_json(&self) -> Result<Zeroizing<Vec<u8>>, WalletVaultError> {
        Ok(Zeroizing::new(serde_json::to_vec(self).map_err(|_| WalletVaultError::InvalidSecret)?))
    }
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, WalletVaultError> {
        let s: Self = serde_json::from_slice(bytes).map_err(|_| WalletVaultError::InvalidSecret)?;
        match &s {
            Self::Phrase(p) | Self::ViewingKey(p) if !p.trim().is_empty() => Ok(s),
            _ => Err(WalletVaultError::InvalidSecret),
        }
    }
}

pub trait VaultProtector: Send + Sync {
    fn cipher_id(&self) -> &'static str;
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
}

pub struct OsDpapiProtector { store: SecretStore }
impl OsDpapiProtector { pub fn new(key_dir: impl Into<PathBuf>) -> Self { Self { store: SecretStore::new(key_dir) } } }

impl VaultProtector for OsDpapiProtector {
    fn cipher_id(&self) -> &'static str {
        #[cfg(windows)] { "dpapi-current-user" }
        #[cfg(not(windows))] { "unix-chacha20poly1305" }
    }
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.protect(plaintext, entropy).map_err(|e| e.to_string()) }
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.unprotect(ciphertext, entropy).map_err(|e| e.to_string()) }
}

camel_struct!(@plain struct SealedWalletEnvelope { version: u32, profile_hash: String, cipher: String, payload_base64: String });

pub struct ShieldedWalletVault { data_dir: PathBuf, protector: Box<dyn VaultProtector> }

impl ShieldedWalletVault {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        Self { protector: Box::new(OsDpapiProtector::new(dir.clone())), data_dir: dir }
    }
    #[cfg(test)]
    pub fn with_protector(data_dir: impl Into<PathBuf>, protector: Box<dyn VaultProtector>) -> Self { Self { data_dir: data_dir.into(), protector } }
    pub fn folder(&self) -> PathBuf { self.data_dir.join(VAULT_FOLDER_NAME) }
    pub fn vault_path(&self) -> PathBuf { self.folder().join(VAULT_FILE_NAME) }

    pub fn prepare_folder(&self) -> Result<PathBuf, WalletVaultError> {
        let folder = self.folder();
        if fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_symlink()) { return Err(WalletVaultError::FolderUnavailable); }
        make_owner_only_dir(&folder).map_err(|_| WalletVaultError::FolderUnavailable)?;
        Ok(folder)
    }

    pub fn exists(&self) -> Result<bool, WalletVaultError> {
        match fs::symlink_metadata(self.vault_path()) {
            Ok(m) if !m.file_type().is_symlink() && m.is_file() => Ok(true),
            Ok(_) => Err(WalletVaultError::CorruptVault),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(WalletVaultError::FolderUnavailable),
        }
    }

    pub fn read_secret_bytes(&self) -> Result<Option<Zeroizing<Vec<u8>>>, WalletVaultError> {
        if !self.exists()? { return Ok(None); }
        let raw = fs::read(self.vault_path()).map_err(|_| WalletVaultError::CorruptVault)?;
        let env: SealedWalletEnvelope = serde_json::from_slice(&raw).map_err(|_| WalletVaultError::CorruptVault)?;
        if env.version != VAULT_ENVELOPE_VERSION || env.profile_hash != self.profile_hash_hex() {
            return Err(WalletVaultError::CorruptVault);
        }
        let ct = BASE64.decode(env.payload_base64.as_bytes()).map_err(|_| WalletVaultError::CorruptVault)?;
        let plain = Zeroizing::new(self.protector.unprotect(&ct, &self.entropy_bytes()).map_err(WalletVaultError::VaultProtection)?);
        let _ = ShieldedSecret::from_json_bytes(&plain)?;
        Ok(Some(plain))
    }

    pub fn read_secret(&self) -> Result<Option<ShieldedSecret>, WalletVaultError> {
        self.read_secret_bytes()?.map(|b| ShieldedSecret::from_json_bytes(&b)).transpose()
    }

    pub fn add_unique(&self, secret: &ShieldedSecret) -> Result<(), WalletVaultError> {
        let _ = self.prepare_folder()?;
        let path = self.vault_path();
        if self.exists()? { return Err(WalletVaultError::AlreadySaved); }
        let ct = self.protector.protect(&secret.to_zeroizing_json()?, &self.entropy_bytes()).map_err(WalletVaultError::VaultProtection)?;
        let encoded = serde_json::to_vec_pretty(&SealedWalletEnvelope {
            version: VAULT_ENVELOPE_VERSION, profile_hash: self.profile_hash_hex(),
            cipher: self.protector.cipher_id().to_string(), payload_base64: BASE64.encode(&ct),
        }).map_err(|e| WalletVaultError::VaultProtection(e.to_string()))?;
        if path.exists() { return Err(WalletVaultError::AlreadySaved); }
        write_owner_only_atomically(&path, &encoded).map_err(|e| WalletVaultError::VaultProtection(e.to_string()))?;
        set_owner_only_file_permissions(&path).map_err(|e| WalletVaultError::VaultProtection(e.to_string()))
    }

    pub fn forget_all(&self) -> Result<(), WalletVaultError> {
        let folder = self.prepare_folder()?;
        match fs::remove_file(self.vault_path()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(WalletVaultError::NotFound),
            Err(_) => return Err(WalletVaultError::CleanupFailed),
        }
        for entry in fs::read_dir(&folder).map_err(|_| WalletVaultError::CleanupFailed)? {
            let p = entry.map_err(|_| WalletVaultError::CleanupFailed)?.path();
            if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("state") || e.eq_ignore_ascii_case("state2")) {
                fs::remove_file(&p).map_err(|_| WalletVaultError::CleanupFailed)?;
            }
        }
        Ok(())
    }

    fn profile_hash_hex(&self) -> String { hex::encode(Sha256::digest(self.entropy_bytes())) }
    fn entropy_bytes(&self) -> Vec<u8> {
        let key = canonical_profile_key(&self.data_dir);
        let mut out = Vec::with_capacity(ENTROPY_DOMAIN.len() + key.len());
        out.extend_from_slice(ENTROPY_DOMAIN);
        out.extend_from_slice(key.as_bytes());
        out
    }
}

fn canonical_profile_key(dir: &Path) -> String {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()).to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct XorTestProtector(u8);
    impl VaultProtector for XorTestProtector {
        fn cipher_id(&self) -> &'static str { "test-xor" }
        fn protect(&self, pt: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
            let key = Sha256::digest(entropy);
            Ok(pt.iter().enumerate().map(|(i, b)| b ^ key[i % key.len()] ^ self.0).collect())
        }
        fn unprotect(&self, ct: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.protect(ct, entropy) }
    }

    #[test]
    fn roundtrip_and_non_overwrite_with_os_protector() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ShieldedWalletVault::new(dir.path());
        assert!(!vault.exists().unwrap() && vault.read_secret().unwrap().is_none());
        let secret = ShieldedSecret::normalized_phrase("  Abandon ABANDON abandon abandon abandon abandon abandon abandon abandon abandon abandon about ").unwrap();
        assert_eq!(secret, ShieldedSecret::Phrase("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about".into()));
        vault.add_unique(&secret).unwrap();
        assert!(vault.exists().unwrap());
        assert!(!String::from_utf8_lossy(&fs::read(vault.vault_path()).unwrap()).contains("abandon"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!((fs::metadata(vault.folder()).unwrap().permissions().mode() & 0o777, fs::metadata(vault.vault_path()).unwrap().permissions().mode() & 0o777), (0o700, 0o600));
        }
        assert!(matches!(vault.add_unique(&ShieldedSecret::normalized_viewing_key("0zk-view-key-example").unwrap()), Err(WalletVaultError::AlreadySaved)));
        assert_eq!(vault.read_secret().unwrap().unwrap(), secret);
    }

    #[test]
    fn forget_removes_state_files_and_vault() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ShieldedWalletVault::with_protector(dir.path(), Box::new(XorTestProtector(0x5A)));
        vault.add_unique(&ShieldedSecret::normalized_viewing_key("vk_12345").unwrap()).unwrap();
        let files: Vec<_> = ["wallet1-1.state", "wallet1-11155111.state", "wallet1-1.state2", "notes.txt"].into_iter().map(|n| vault.folder().join(n)).collect();
        for f in &files { fs::write(f, b"data").unwrap(); }
        vault.forget_all().unwrap();
        assert!(!files[0].exists() && !files[1].exists() && !files[2].exists() && !vault.exists().unwrap() && files[3].exists());
    }

    #[test]
    fn tampered_envelope_or_wrong_profile_fails_closed() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let vault_a = ShieldedWalletVault::with_protector(dir_a.path(), Box::new(XorTestProtector(0x33)));
        let vault_b = ShieldedWalletVault::with_protector(dir_b.path(), Box::new(XorTestProtector(0x33)));
        vault_a.add_unique(&ShieldedSecret::normalized_viewing_key("vk_bound_to_a").unwrap()).unwrap();
        vault_b.prepare_folder().unwrap();
        fs::copy(vault_a.vault_path(), vault_b.vault_path()).unwrap();
        assert!(matches!(vault_b.read_secret(), Err(WalletVaultError::CorruptVault)));
    }
}
