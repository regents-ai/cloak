//! Windows DPAPI + `.cloakvault` key-wrapping vault for Cloak Shielded Wallet.
//! Mirrors macOS `ShieldedWalletVault.swift`: one profile-bound shielded wallet,
//! non-overwriting `add_unique`, symlink refusal, owner-only ACLs, and zeroize on drop.

use std::{fmt::Display, fs, path::PathBuf};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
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
fn vp_err(e: impl Display) -> WalletVaultError { WalletVaultError::VaultProtection(e.to_string()) }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShieldedSecret { Phrase(String), ViewingKey(String) }
impl Drop for ShieldedSecret { fn drop(&mut self) { match self { Self::Phrase(t) | Self::ViewingKey(t) => t.zeroize() } } }
impl ShieldedSecret {
    pub fn normalized_phrase(raw: &str) -> Result<Self, WalletVaultError> {
        let norm = raw.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>().join(" ");
        (!norm.is_empty()).then_some(Self::Phrase(norm)).ok_or(WalletVaultError::InvalidSecret)
    }
    pub fn normalized_viewing_key(raw: &str) -> Result<Self, WalletVaultError> {
        let t = raw.trim().to_string();
        (!t.is_empty()).then_some(Self::ViewingKey(t)).ok_or(WalletVaultError::InvalidSecret)
    }
    pub fn to_zeroizing_json(&self) -> Result<Zeroizing<Vec<u8>>, WalletVaultError> { serde_json::to_vec(self).map(Zeroizing::new).map_err(|_| WalletVaultError::InvalidSecret) }
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, WalletVaultError> {
        let s = serde_json::from_slice::<Self>(bytes).map_err(|_| WalletVaultError::InvalidSecret)?;
        let ok = match &s { Self::Phrase(p) | Self::ViewingKey(p) => !p.trim().is_empty() };
        ok.then_some(s).ok_or(WalletVaultError::InvalidSecret)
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
        use cloak_core::SecretBacking as B;
        match self.store.backing() { B::WindowsDpapi => "dpapi-current-user", B::SecretService => "unix-secret-service-chacha20poly1305", B::MacosKeychain => "unix-macos-keychain-chacha20poly1305", B::PassphraseDerived => "unix-passphrase-chacha20poly1305", B::LocalKeyFile => "unix-local-keyfile-chacha20poly1305" }
    }
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.protect(plaintext, entropy).map_err(|e| e.to_string()) }
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.unprotect(ciphertext, entropy).map_err(|e| e.to_string()) }
}

camel_struct!(@plain struct SealedWalletEnvelope { version: u32, profile_hash: String, cipher: String, payload_base64: String });

pub struct ShieldedWalletVault { data_dir: PathBuf, protector: Box<dyn VaultProtector> }
impl ShieldedWalletVault {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self { let dir = data_dir.into(); Self { protector: Box::new(OsDpapiProtector::new(dir.clone())), data_dir: dir } }
    #[cfg(test)]
    pub fn with_protector(data_dir: impl Into<PathBuf>, protector: Box<dyn VaultProtector>) -> Self { Self { data_dir: data_dir.into(), protector } }
    pub fn folder(&self) -> PathBuf { self.data_dir.join(VAULT_FOLDER_NAME) }
    pub fn vault_path(&self) -> PathBuf { self.folder().join(VAULT_FILE_NAME) }
    pub fn secret_backing_status(&self) -> cloak_core::SecretBackingStatus {
        let b = fs::read(self.vault_path()).ok().and_then(|b| serde_json::from_slice::<SealedWalletEnvelope>(&b).ok()).and_then(|e| BASE64.decode(e.payload_base64.as_bytes()).ok()).and_then(|ct| SecretStore::envelope_backing(&ct));
        cloak_core::SecretBackingStatus::from_backing(b.unwrap_or_else(|| SecretStore::new(&self.data_dir).backing()))
    }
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
        let env: SealedWalletEnvelope = fs::read(self.vault_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or(WalletVaultError::CorruptVault)?;
        let (entropy, profile_hash) = self.profile_binding();
        if env.version != VAULT_ENVELOPE_VERSION || env.profile_hash != profile_hash { return Err(WalletVaultError::CorruptVault); }
        let ct = BASE64.decode(env.payload_base64.as_bytes()).map_err(|_| WalletVaultError::CorruptVault)?;
        let plain = Zeroizing::new(self.protector.unprotect(&ct, &entropy).map_err(vp_err)?);
        let _ = ShieldedSecret::from_json_bytes(&plain)?;
        Ok(Some(plain))
    }
    pub fn read_secret(&self) -> Result<Option<ShieldedSecret>, WalletVaultError> { self.read_secret_bytes()?.map(|b| ShieldedSecret::from_json_bytes(&b)).transpose() }
    pub fn add_unique(&self, secret: &ShieldedSecret) -> Result<(), WalletVaultError> {
        let _ = self.prepare_folder()?;
        let path = self.vault_path();
        if self.exists()? { return Err(WalletVaultError::AlreadySaved); }
        let (entropy, profile_hash) = self.profile_binding();
        let ct = self.protector.protect(&secret.to_zeroizing_json()?, &entropy).map_err(vp_err)?;
        let encoded = serde_json::to_vec_pretty(&SealedWalletEnvelope { version: VAULT_ENVELOPE_VERSION, profile_hash, cipher: self.protector.cipher_id().into(), payload_base64: BASE64.encode(&ct) }).map_err(vp_err)?;
        if path.exists() { return Err(WalletVaultError::AlreadySaved); }
        write_owner_only_atomically(&path, &encoded).map_err(vp_err)?;
        set_owner_only_file_permissions(&path).map_err(vp_err)
    }
    pub fn forget_all(&self) -> Result<(), WalletVaultError> {
        let folder = self.prepare_folder()?;
        match fs::remove_file(self.vault_path()) { Ok(()) => {} Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(WalletVaultError::NotFound), Err(_) => return Err(WalletVaultError::CleanupFailed) }
        for entry in fs::read_dir(&folder).map_err(|_| WalletVaultError::CleanupFailed)? {
            let p = entry.map_err(|_| WalletVaultError::CleanupFailed)?.path();
            if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("state") || e.eq_ignore_ascii_case("state2")) {
                fs::remove_file(&p).map_err(|_| WalletVaultError::CleanupFailed)?;
            }
        }
        Ok(())
    }
    fn profile_binding(&self) -> (Vec<u8>, String) {
        let canon = fs::canonicalize(&self.data_dir).unwrap_or_else(|_| self.data_dir.clone());
        let entropy = [ENTROPY_DOMAIN, canon.to_string_lossy().replace('\\', "/").as_bytes()].concat();
        let hash = hex::encode(Sha256::digest(&entropy));
        (entropy, hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    struct XorTestProtector(u8);
    impl VaultProtector for XorTestProtector {
        fn cipher_id(&self) -> &'static str { "test-xor" }
        fn protect(&self, pt: &[u8], ent: &[u8]) -> Result<Vec<u8>, String> { let k = Sha256::digest(ent); Ok(pt.iter().enumerate().map(|(i, b)| b ^ k[i % k.len()] ^ self.0).collect()) }
        fn unprotect(&self, ct: &[u8], ent: &[u8]) -> Result<Vec<u8>, String> { self.protect(ct, ent) }
    }
    fn xor_vault(dir: &Path, key: u8) -> ShieldedWalletVault { ShieldedWalletVault::with_protector(dir, Box::new(XorTestProtector(key))) }

    #[test]
    fn vault_roundtrip_non_overwrite_forget_and_profile_binding() {
        let (dir, dir_f, dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let vault = ShieldedWalletVault::new(dir.path());
        assert!(!vault.exists().unwrap() && vault.read_secret().unwrap().is_none());
        let secret = ShieldedSecret::normalized_phrase("  Abandon ABANDON abandon abandon abandon abandon abandon abandon abandon abandon abandon about ").unwrap();
        assert_eq!(secret, ShieldedSecret::Phrase("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about".into()));
        vault.add_unique(&secret).unwrap();
        assert!(vault.exists().unwrap() && !String::from_utf8_lossy(&fs::read(vault.vault_path()).unwrap()).contains("abandon"));
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!((fs::metadata(vault.folder()).unwrap().permissions().mode() & 0o777, fs::metadata(vault.vault_path()).unwrap().permissions().mode() & 0o777), (0o700, 0o600));
        }
        assert!(matches!(vault.add_unique(&ShieldedSecret::normalized_viewing_key("0zk-view-key-example").unwrap()), Err(WalletVaultError::AlreadySaved)));
        assert_eq!(vault.read_secret().unwrap().unwrap(), secret);

        let vf = xor_vault(dir_f.path(), 0x5A);
        vf.add_unique(&ShieldedSecret::normalized_viewing_key("vk_12345").unwrap()).unwrap();
        let files: Vec<_> = ["wallet1-1.state", "wallet1-11155111.state", "wallet1-1.state2", "notes.txt"].into_iter().map(|n| vf.folder().join(n)).collect();
        for f in &files { fs::write(f, b"data").unwrap(); }
        vf.forget_all().unwrap();
        assert!(files[..3].iter().all(|f| !f.exists()) && !vf.exists().unwrap() && files[3].exists());

        let (va, vb) = (xor_vault(dir_a.path(), 0x33), xor_vault(dir_b.path(), 0x33));
        va.add_unique(&ShieldedSecret::normalized_viewing_key("vk_bound_to_a").unwrap()).unwrap();
        vb.prepare_folder().unwrap();
        fs::copy(va.vault_path(), vb.vault_path()).unwrap();
        assert!(matches!(vb.read_secret(), Err(WalletVaultError::CorruptVault)));
    }
}
