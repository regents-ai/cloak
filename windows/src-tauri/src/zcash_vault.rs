//! Isolated Zcash custody vault (`<data_dir>/Zcash Wallet/<network>/`): 24-word ZIP-32 seed + metadata
//! and separate 32-byte SQLCipher DB key. On Linux, requires `org.freedesktop.secrets` OR explicit passphrase
//! — NEVER silently falls back to `SecretBacking::LocalKeyFile`.
use std::fs;
use std::path::{Path, PathBuf};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cloak_core::{SecretBacking, SecretStore};
use crate::platform_io::{RegularFileCheck, canonical_profile_path, check_regular_non_symlink, prepare_non_symlink_owner_dir, write_owner_only_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

const ZCASH_VAULT_FOLDER: &str = "Zcash Wallet";
const SEED_FILE_NAME: &str = "seed.cloakzcash";
const DBKEY_FILE_NAME: &str = "dbkey.cloakzcash";
const ENVELOPE_VERSION: u32 = 1;
const ZCASH_ENTROPY_DOMAIN: &[u8] = b"sh.regents.cloak.zcash-wallet/v1/";
pub const MIN_UNLOCK_PASSPHRASE_CHARS: usize = 12;

pub fn is_valid_unlock_passphrase(passphrase: &str) -> bool {
    passphrase.trim().chars().count() >= MIN_UNLOCK_PASSPHRASE_CHARS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "lowercase")]
pub enum ZcashNetwork { Testnet, Mainnet }
impl ZcashNetwork {
    pub fn as_str(self) -> &'static str { match self { Self::Testnet => "testnet", Self::Mainnet => "mainnet" } }
    pub fn from_str_strict(raw: &str) -> Option<Self> { match raw.trim().to_ascii_lowercase().as_str() { "testnet" => Some(Self::Testnet), "mainnet" => Some(Self::Mainnet), _ => None } }
    pub fn is_mainnet_enabled() -> bool { option_env!("CLOAK_ZCASH_MAINNET_AUDITED").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")) }
}

#[derive(Debug, Error)]
pub enum ZcashVaultError {
    #[error("Zcash Mainnet is locked until Phase 4 independent cryptographic security audit completes. Use Testnet Beta.")] MainnetDisabled,
    #[error("A Zcash wallet is already saved for this network on this device.")] AlreadySaved,
    #[error("No Zcash wallet is saved for this network on this device.")] NotFound,
    #[error("Cloak Zcash wallets require an independent 24-word BIP-39 seed (12-word EVM phrases are never compatible).")] Requires24WordSeed,
    #[error("BIP-39 passphrases are not supported in Zcash Beta v1. Cloak refuses to derive silently with an empty passphrase.")] UnsupportedPassphrase,
    #[error("Refusing silent LocalKeyFile fallback for Zcash custody on Linux. Enable Freedesktop Secret Service (org.freedesktop.secrets) or configure an explicit unlock passphrase.")] LocalKeyFileForbidden,
    #[cfg_attr(windows, allow(dead_code))]
    #[error("Linux Secret Service (org.freedesktop.secrets) is unavailable. Enter an explicit Zcash unlock passphrase (≥12 characters) to protect your seed and SQLCipher key.")] PassphraseRequired,
    #[error("Cloak couldn’t open the Zcash wallet folder.")] FolderUnavailable,
    #[error("Cloak couldn’t protect or unseal the Zcash vault ({0}).")] VaultProtection(String),
    #[error("The saved Zcash vault envelope could not be verified.")] CorruptVault,
    #[error("Cloak couldn’t remove saved Zcash vault files.")] CleanupFailed,
}

camel_struct!(pub struct ZcashRecoveryMetadata { pub network: ZcashNetwork, pub use_qsk: bool, pub birthday_height: u64, pub birthday_anchor: Option<String>, pub derivation_scheme: String, pub account_index: u32 });
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ZcashSeedRecord { pub mnemonic24: String, pub metadata: ZcashRecoveryMetadata }
impl Drop for ZcashSeedRecord { fn drop(&mut self) { self.mnemonic24.zeroize(); } }
impl ZcashSeedRecord {
    pub fn normalized(phrase: &str, metadata: ZcashRecoveryMetadata, passphrase: Option<&str>) -> Result<Self, ZcashVaultError> {
        if passphrase.is_some_and(|p| !p.is_empty()) { return Err(ZcashVaultError::UnsupportedPassphrase); }
        let words: Vec<String> = phrase.split_whitespace().map(str::to_ascii_lowercase).collect();
        if words.len() != 24 { return Err(ZcashVaultError::Requires24WordSeed); }
        Ok(Self { mnemonic24: words.join(" "), metadata })
    }
}

camel_struct!(pub struct ZcashSecretBackingDto { pub backing: SecretBacking, pub label: String, pub description: String, pub is_os_managed: bool, pub requires_passphrase: bool });
impl ZcashSecretBackingDto {
    pub fn from_backing(backing: SecretBacking, requires_passphrase: bool) -> Self { Self { backing, label: backing.label().into(), description: backing.description().into(), is_os_managed: backing.is_os_managed(), requires_passphrase } }
}

pub trait ZcashVaultProtector: Send + Sync {
    fn backing(&self) -> SecretBacking;
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String>;
}

pub struct StrictSecretStoreProtector { store: SecretStore }
impl StrictSecretStoreProtector {
    pub fn new_strict(key_dir: impl Into<PathBuf>, passphrase: Option<&str>, secret_service_available: bool) -> Result<Self, ZcashVaultError> {
        let dir = key_dir.into();
        #[cfg(windows)] { let _ = (passphrase, secret_service_available); Ok(Self { store: SecretStore::new(dir) }) }
        #[cfg(not(windows))] {
            let store = if let Some(pass) = passphrase.filter(|p| !p.trim().is_empty()) {
                if !is_valid_unlock_passphrase(pass) {
                    return Err(ZcashVaultError::PassphraseRequired);
                }
                SecretStore::with_passphrase(dir, pass)
                    .map_err(|e| ZcashVaultError::VaultProtection(e.to_string()))?
            } else if secret_service_available {
                SecretStore::with_required_secret_service(dir)
            } else {
                return Err(ZcashVaultError::PassphraseRequired);
            };
            if store.backing() == SecretBacking::LocalKeyFile { return Err(ZcashVaultError::LocalKeyFileForbidden); }
            Ok(Self { store })
        }
    }
    pub fn for_vault(vault: &ZcashWalletVault, key_dir: impl Into<PathBuf>, passphrase: Option<&str>, secret_service_available: bool) -> Result<Self, ZcashVaultError> {
        #[cfg(not(windows))]
        if vault.saved_backing() == Some(SecretBacking::PassphraseDerived) {
            return Self::new_strict(key_dir, passphrase, false);
        }
        #[cfg(windows)]
        let _ = vault;
        Self::new_strict(key_dir, passphrase, secret_service_available)
    }
    #[cfg(all(test, not(windows)))] pub fn from_store_for_test(store: SecretStore) -> Self { Self { store } }
}
impl ZcashVaultProtector for StrictSecretStoreProtector {
    fn backing(&self) -> SecretBacking { self.store.backing() }
    fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.protect(plaintext, entropy).map_err(|e| e.to_string()) }
    fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> { self.store.unprotect(ciphertext, entropy).map_err(|e| e.to_string()) }
}

camel_struct!(@plain struct SealedZcashEnvelope { version: u32, network: ZcashNetwork, profile_hash: String, backing: SecretBacking, payload_base64: String });
pub struct ZcashWalletVault { data_dir: PathBuf, network: ZcashNetwork }
impl ZcashWalletVault {
    pub fn new(data_dir: impl Into<PathBuf>, network: ZcashNetwork) -> Self { Self { data_dir: data_dir.into(), network } }
    pub fn network_dir(&self) -> PathBuf { self.data_dir.join(ZCASH_VAULT_FOLDER).join(self.network.as_str()) }
    pub fn seed_path(&self) -> PathBuf { self.network_dir().join(SEED_FILE_NAME) }
    pub fn dbkey_path(&self) -> PathBuf { self.network_dir().join(DBKEY_FILE_NAME) }
    #[cfg(not(windows))]
    pub fn saved_backing(&self) -> Option<SecretBacking> {
        if !matches!(check_regular_non_symlink(&self.seed_path()), RegularFileCheck::Present) { return None; }
        serde_json::from_slice::<SealedZcashEnvelope>(&fs::read(self.seed_path()).ok()?).ok()
            .filter(|e| e.version == ENVELOPE_VERSION && e.network == self.network)
            .map(|e| e.backing)
    }
    pub fn probe_secret_backing(secret_service_available: bool) -> ZcashSecretBackingDto {
        #[cfg(windows)] { let _ = secret_service_available; ZcashSecretBackingDto::from_backing(SecretBacking::WindowsDpapi, false) }
        #[cfg(not(windows))] { if secret_service_available { ZcashSecretBackingDto::from_backing(SecretBacking::SecretService, false) } else { ZcashSecretBackingDto::from_backing(SecretBacking::PassphraseDerived, true) } }
    }
    pub fn probe_secret_backing_for(&self, secret_service_available: bool) -> ZcashSecretBackingDto {
        #[cfg(windows)] { Self::probe_secret_backing(secret_service_available) }
        #[cfg(not(windows))] {
            if self.saved_backing() == Some(SecretBacking::PassphraseDerived) {
                return ZcashSecretBackingDto::from_backing(SecretBacking::PassphraseDerived, true);
            }
            Self::probe_secret_backing(secret_service_available)
        }
    }
    pub fn prepare_dir(&self) -> Result<PathBuf, ZcashVaultError> {
        for d in [self.data_dir.join(ZCASH_VAULT_FOLDER), self.network_dir()] {
            prepare_non_symlink_owner_dir(&d).map_err(|()| ZcashVaultError::FolderUnavailable)?;
        }
        Ok(self.network_dir())
    }
    pub fn exists(&self) -> Result<bool, ZcashVaultError> {
        match check_regular_non_symlink(&self.seed_path()) {
            RegularFileCheck::Present => Ok(true), RegularFileCheck::Missing => Ok(false),
            RegularFileCheck::Corrupt => Err(ZcashVaultError::CorruptVault), RegularFileCheck::IoError => Err(ZcashVaultError::FolderUnavailable),
        }
    }
    fn require_non_keyfile(p: &dyn ZcashVaultProtector) -> Result<SecretBacking, ZcashVaultError> { let b = p.backing(); if b == SecretBacking::LocalKeyFile { Err(ZcashVaultError::LocalKeyFileForbidden) } else { Ok(b) } }
    pub fn save_new_wallet(&self, record: &ZcashSeedRecord, protector: &dyn ZcashVaultProtector) -> Result<(), ZcashVaultError> {
        let mut db_key = Zeroizing::new([0u8; 32]); cloak_core::state::fill_os_random(&mut *db_key); self.save_new_wallet_with_db_key(record, &db_key, protector)
    }
    pub fn save_new_wallet_with_db_key(&self, record: &ZcashSeedRecord, db_key: &[u8; 32], protector: &dyn ZcashVaultProtector) -> Result<(), ZcashVaultError> {
        if self.network == ZcashNetwork::Mainnet && !ZcashNetwork::is_mainnet_enabled() { return Err(ZcashVaultError::MainnetDisabled); }
        if record.metadata.network != self.network || record.mnemonic24.split_whitespace().count() != 24 { return Err(ZcashVaultError::Requires24WordSeed); }
        let backing = Self::require_non_keyfile(protector)?; let _ = self.prepare_dir()?; if self.exists()? { return Err(ZcashVaultError::AlreadySaved); }
        let seed_json = Zeroizing::new(serde_json::to_vec(record).map_err(|e| ZcashVaultError::VaultProtection(e.to_string()))?);
        let (seed_env, dbkey_env) = (self.seal_blob(&seed_json, b"seed", backing, protector)?, self.seal_blob(db_key, b"dbkey", backing, protector)?);
        write_owner_only_file(&self.seed_path(), &seed_env).map_err(|e| ZcashVaultError::VaultProtection(e.to_string()))?;
        if let Err(err) = write_owner_only_file(&self.dbkey_path(), &dbkey_env) {
            let _ = fs::remove_file(self.seed_path()); return Err(ZcashVaultError::VaultProtection(err.to_string()));
        }
        Ok(())
    }
    pub fn read_seed(&self, protector: &dyn ZcashVaultProtector) -> Result<Option<ZcashSeedRecord>, ZcashVaultError> {
        if !self.exists()? { return Ok(None); }
        let rec: ZcashSeedRecord = serde_json::from_slice(&self.open_blob(&self.seed_path(), b"seed", protector)?).map_err(|_| ZcashVaultError::CorruptVault)?;
        if rec.metadata.network != self.network { return Err(ZcashVaultError::CorruptVault); }
        Ok(Some(rec))
    }
    pub fn read_db_key_hex(&self, protector: &dyn ZcashVaultProtector) -> Result<Option<Zeroizing<String>>, ZcashVaultError> {
        if !self.exists()? { return Ok(None); }
        let plain = self.open_blob(&self.dbkey_path(), b"dbkey", protector)?;
        if plain.len() != 32 { return Err(ZcashVaultError::CorruptVault); }
        Ok(Some(Zeroizing::new(hex::encode(&*plain))))
    }
    pub fn forget_all(&self) -> Result<(), ZcashVaultError> { let dir = self.network_dir(); if dir.exists() { fs::remove_dir_all(&dir).map_err(|_| ZcashVaultError::CleanupFailed)?; } Ok(()) }
    fn seal_blob(&self, pt: &[u8], kind: &[u8], backing: SecretBacking, protector: &dyn ZcashVaultProtector) -> Result<Vec<u8>, ZcashVaultError> {
        let ent = self.entropy_bytes(kind); let ct = protector.protect(pt, &ent).map_err(ZcashVaultError::VaultProtection)?;
        serde_json::to_vec_pretty(&SealedZcashEnvelope { version: ENVELOPE_VERSION, network: self.network, profile_hash: hex::encode(Sha256::digest(&ent)), backing, payload_base64: BASE64.encode(&ct) }).map_err(|e| ZcashVaultError::VaultProtection(e.to_string()))
    }
    fn open_blob(&self, path: &Path, kind: &[u8], protector: &dyn ZcashVaultProtector) -> Result<Zeroizing<Vec<u8>>, ZcashVaultError> {
        let _ = Self::require_non_keyfile(protector)?;
        if fs::symlink_metadata(path).map_or(true, |m| m.file_type().is_symlink() || !m.is_file()) { return Err(ZcashVaultError::CorruptVault); }
        let env: SealedZcashEnvelope = serde_json::from_slice(&fs::read(path).map_err(|_| ZcashVaultError::CorruptVault)?).map_err(|_| ZcashVaultError::CorruptVault)?;
        let ent = self.entropy_bytes(kind);
        if env.version != ENVELOPE_VERSION || env.network != self.network || env.backing == SecretBacking::LocalKeyFile || env.profile_hash != hex::encode(Sha256::digest(&ent)) { return Err(ZcashVaultError::CorruptVault); }
        Ok(Zeroizing::new(protector.unprotect(&BASE64.decode(env.payload_base64.as_bytes()).map_err(|_| ZcashVaultError::CorruptVault)?, &ent).map_err(ZcashVaultError::VaultProtection)?))
    }
    fn entropy_bytes(&self, kind: &[u8]) -> Vec<u8> {
        [ZCASH_ENTROPY_DOMAIN, self.network.as_str().as_bytes(), b"/", kind, b"/", canonical_profile_path(&self.data_dir).as_bytes()].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SEED_24: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
    #[test]
    fn forbids_silent_local_key_file_and_requires_passphrase_when_keyring_absent() {
        let dir = tempfile::tempdir().unwrap(); let vault = ZcashWalletVault::new(dir.path(), ZcashNetwork::Testnet);
        let meta = ZcashRecoveryMetadata { network: ZcashNetwork::Testnet, use_qsk: true, birthday_height: 2_800_000, birthday_anchor: None, derivation_scheme: "zip32-nu7-ironwood".into(), account_index: 0 };
        let rec = ZcashSeedRecord::normalized(SEED_24, meta.clone(), None).unwrap();
        #[cfg(not(windows))] {
            for bad in [None, Some(""), Some("            "), Some("12345678901")] {
                assert!(matches!(StrictSecretStoreProtector::new_strict(dir.path(), bad, false), Err(ZcashVaultError::PassphraseRequired)));
            }
            assert!(matches!(StrictSecretStoreProtector::new_strict(dir.path(), Some("12345678901"), true), Err(ZcashVaultError::PassphraseRequired)));
            assert!(StrictSecretStoreProtector::new_strict(dir.path(), Some("123456789012"), false).is_ok());
            let forbidden = StrictSecretStoreProtector::from_store_for_test(SecretStore::with_local_key_file(dir.path()));
            assert!(matches!(vault.save_new_wallet(&rec, &forbidden), Err(ZcashVaultError::LocalKeyFileForbidden)));
        }
        let pass_prot = StrictSecretStoreProtector::new_strict(dir.path(), Some("correct-horse-battery-staple-2026"), false).unwrap();
        #[cfg(not(windows))] assert_eq!(pass_prot.backing(), SecretBacking::PassphraseDerived);
        vault.save_new_wallet(&rec, &pass_prot).unwrap();
        assert!(vault.exists().unwrap() && matches!(vault.save_new_wallet(&rec, &pass_prot), Err(ZcashVaultError::AlreadySaved)) && vault.read_seed(&pass_prot).unwrap().unwrap() == rec && vault.read_db_key_hex(&pass_prot).unwrap().unwrap().len() == 64);
        #[cfg(not(windows))] {
            assert!(vault.probe_secret_backing_for(true).requires_passphrase);
            assert!(matches!(StrictSecretStoreProtector::for_vault(&vault, dir.path(), None, true), Err(ZcashVaultError::PassphraseRequired)));
            let pass_when_ss_up = StrictSecretStoreProtector::for_vault(&vault, dir.path(), Some("correct-horse-battery-staple-2026"), true).unwrap();
            assert_eq!(vault.read_seed(&pass_when_ss_up).unwrap().unwrap(), rec);
        }
        assert!(matches!(ZcashSeedRecord::normalized("abandon ability able about above absent absorb abstract absurd abuse access accident", meta.clone(), None), Err(ZcashVaultError::Requires24WordSeed)));
        assert!(matches!(ZcashSeedRecord::normalized(SEED_24, meta, Some("extra")), Err(ZcashVaultError::UnsupportedPassphrase)));
        let main_rec = ZcashSeedRecord::normalized(SEED_24, ZcashRecoveryMetadata { network: ZcashNetwork::Mainnet, use_qsk: true, birthday_height: 2_800_000, birthday_anchor: None, derivation_scheme: "zip32-nu7-ironwood".into(), account_index: 0 }, None).unwrap();
        assert!(matches!(ZcashWalletVault::new(dir.path(), ZcashNetwork::Mainnet).save_new_wallet(&main_rec, &pass_prot), Err(ZcashVaultError::MainnetDisabled)));
    }
}
