use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use k256::ecdsa::SigningKey;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::storage::{self, SecretBacking, SecretBackingStatus, SecretStore, StorageError};
use crate::vault::{VaultSigner, VaultEntry, VaultError, WalletKind, WalletRecoveryVault};

const CREDENTIALS_ENTROPY: &[u8] = b"regents-cloak-credentials-v1";
const MAX_CREDENTIALS_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum CredentialError {
    #[error("{0}")]
    Storage(#[from] StorageError),
    #[error("{0}")]
    Vault(#[from] VaultError),
    #[error("{0}")]
    Backup(&'static str),
    #[error("Couldn’t match {0} to this profile. Nothing restored. Keep the backup for a different profile.")]
    ConflictingWallet(&'static str),
    #[error("Couldn’t match {0} to this profile. Nothing restored. Use Verify to choose one account.")]
    ConflictingWalletInArchive(&'static str),
    #[error("Cloak couldn't read or save your wallets. Check free space, then try again.")]
    Io(#[from] std::io::Error),
    #[error("Your saved wallets couldn't be read. Import a backup to restore them.")]
    CorruptedStore(String),
}

/// The destination and secret chosen for one new signer. A cancelled picker
/// never creates this value. Signers are not exposed until the file reopens.
pub struct NewWalletBackup {
    pub destination: PathBuf,
    pub passphrase: zeroize::Zeroizing<String>,
}

impl NewWalletBackup {
    pub fn create_work_key(self, dir: &Path, kind: WalletKind) -> Result<VaultEntry, CredentialError> {
        // Create runs from the CLI too. Only the owner’s backup action exports an existing key.
        match EncryptedCredentialStore::work_wallet(dir, kind) {
            Ok(None) => {}
            Ok(Some(_)) => return Err(CredentialError::Backup("Wallet already exists. Use Back Up in Cloud.")),
            Err(()) => return Err(CredentialError::Backup("Cloak couldn’t read the existing wallet.")),
        }
        let (address, private_key_hex) = generate_secp256k1_evm_keypair();
        let key = VaultEntry::new(kind, address, private_key_hex);
        self.save(std::slice::from_ref(&key), &[])?;
        Ok(key)
    }

    pub fn create_signer_key(self, kind: VaultSigner) -> Result<VaultEntry<VaultSigner>, CredentialError> {
        let (address, private_key_hex) = generate_secp256k1_evm_keypair();
        let key = VaultEntry { kind, address, private_key_hex, chain_id: kind.chain_id() };
        self.save(&[], std::slice::from_ref(&key))?;
        Ok(key)
    }

    pub fn create_colony_key(self, dir: &Path) -> Result<VaultEntry<VaultSigner>, CredentialError> {
        if let Some(key) = crate::colony_e2e::export_colony_worker_entry_in(dir)
            .map_err(|_| CredentialError::Backup("Cloak couldn’t read the existing Colony worker key."))?
        {
            self.save(&[], std::slice::from_ref(&key))?;
            return Ok(key);
        }
        if crate::antseed_mcp::read_antseed_colony_ledger_readonly(dir)
            .map_err(|_| CredentialError::Backup("Couldn’t check earlier Colony earnings."))?
            .settlement.worker_address.is_some()
        {
            return Err(CredentialError::Backup("Restore your previous Colony worker key from a wallet backup."));
        }
        self.create_signer_key(VaultSigner::AntseedColony)
    }

    pub fn save(&self, wallets: &[VaultEntry], signers: &[VaultEntry<VaultSigner>]) -> Result<(), CredentialError> {
        let file = WalletRecoveryVault::seal_all(
            wallets, &[], signers, &self.passphrase, WalletRecoveryVault::DEFAULT_ROUNDS, Utc::now(),
        )?;
        EncryptedCredentialStore::save_verified_backup(&self.destination, &file, &self.passphrase)
    }
}

/// Internal persisted self-custodial wallet record; redacts `private_key_hex` in `Debug` and zeroizes on `Drop`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWallet {
    pub id: Uuid,
    pub kind: WalletKind,
    pub address: String,
    pub label: String,
    pub private_key_hex: String,
    pub created_at: DateTime<Utc>,
}

impl fmt::Debug for StoredWallet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredWallet")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("address", &self.address)
            .field("label", &self.label)
            .field("private_key_hex", &"<redacted>")
            .field("created_at", &self.created_at)
            .finish()
    }
}

impl Drop for StoredWallet {
    fn drop(&mut self) {
        self.private_key_hex.zeroize();
    }
}

/// A wallet's private key hex copied out for one signing, wiped from memory when dropped.
pub type WalletSigningKey = zeroize::Zeroizing<String>;

/// Safe public wallet summary DTO — structurally NEVER contains private key material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultWalletSummary {
    pub id: Uuid,
    pub kind: WalletKind,
    pub address: String,
    pub label: String,
    pub created_at: DateTime<Utc>,
}

impl VaultWalletSummary {
    fn from_archive(e: &VaultEntry, created_at: DateTime<Utc>) -> Self {
        Self { id: Uuid::new_v4(), kind: e.kind, address: e.address.clone(), label: e.kind.title().into(), created_at }
    }
}

impl From<&StoredWallet> for VaultWalletSummary {
    fn from(w: &StoredWallet) -> Self {
        Self { id: w.id, kind: w.kind, address: w.address.clone(), label: w.label.clone(), created_at: w.created_at }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultExportSummary {
    pub path: String,
    #[serde(default)]
    pub partial: bool,
    pub entry_count: usize,
    pub sha256_prefix: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultInspectSummary {
    pub version: u32,
    pub exported_at: DateTime<Utc>,
    pub entries: Vec<VaultWalletSummary>,
    #[serde(default)]
    pub identity_count: usize,
    #[serde(skip)]
    pub archive_digest: [u8; 32],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signers: Vec<(VaultSigner, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultImportSummary {
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_restored: Vec<String>,
    pub wallets: Vec<VaultWalletSummary>,
}

impl VaultImportSummary {
    pub fn summary(&self) -> String {
        let mut text = format!("Restored {} · Already here {}", self.imported_count, self.skipped_duplicates);
        if !self.not_restored.is_empty() {
            text.push_str(&format!(" · Couldn’t restore {}. Keep your backup.", self.not_restored.join(", ")));
        }
        text
    }
}

/// Non-secret provider key metadata inspected from provider APIs (e.g. OpenRouter `GET /api/v1/key`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderKeyMetadata {
    #[serde(default)] pub label: Option<String>,
    #[serde(default)] pub credit_limit_micro_usd: Option<u64>,
    #[serde(default)] pub usage_micro_usd: Option<u64>,
    #[serde(default)] pub expires_at: Option<String>,
    #[serde(default)] pub is_free_tier: Option<bool>,
    #[serde(default)] pub checked_at: Option<DateTime<Utc>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedCredentials {
    near_api_key: Option<String>,
    venice_api_key: Option<String>,
    #[serde(default)]
    surplus_api_key: Option<String>,
    #[serde(default)]
    provider_keys: BTreeMap<String, String>,
    #[serde(default)]
    provider_key_meta: BTreeMap<String, ProviderKeyMetadata>,
    #[serde(default)]
    wallets: Vec<StoredWallet>,
}

impl Drop for PersistedCredentials {
    fn drop(&mut self) {
        for k in [&mut self.near_api_key, &mut self.venice_api_key, &mut self.surplus_api_key].into_iter().flatten() {
            k.zeroize();
        }
        for v in self.provider_keys.values_mut() { v.zeroize(); }
    }
}

fn trimmed_key(slot: &Option<String>) -> Option<&str> {
    slot.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn replace_key(slot: &mut Option<String>, key: Option<String>) {
    if let Some(old) = slot {
        old.zeroize();
    }
    *slot = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
}

/// Encrypted at-rest store for provider API keys and self-custodial secp256k1 EVM wallets.
pub struct EncryptedCredentialStore {
    path: PathBuf,
    secret_store: SecretStore,
    payload: PersistedCredentials,
    locked_reason: Option<String>,
}

impl fmt::Debug for EncryptedCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedCredentialStore")
            .field("path", &self.path)
            .field("locked", &self.locked_reason.is_some())
            .field("has_near_key", &self.has_near_key())
            .field("has_venice_key", &self.has_venice_key())
            .field("has_surplus_key", &self.has_surplus_key())
            .field("provider_key_count", &self.payload.provider_keys.len())
            .field("wallet_count", &self.payload.wallets.len())
            .finish()
    }
}

impl EncryptedCredentialStore {
    pub fn default_path() -> PathBuf {
        storage::default_data_dir().join("credentials.enc")
    }

    pub fn open_default() -> Result<Self, CredentialError> {
        Self::open(Self::default_path(), SecretStore::default_store())
    }

    pub fn read_sealed_if_present(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
        storage::read_bounded_regular_file_if_present(path, MAX_CREDENTIALS_BYTES, "credentials.enc")
    }

    fn load_payload(path: &Path, secret_store: &SecretStore) -> Result<PersistedCredentials, CredentialError> {
        let bytes = Self::read_sealed_if_present(path)?.ok_or_else(|| {
            CredentialError::CorruptedStore(format!(
                "Saved credentials file at {} is missing. Restore it or import a backup before unlocking.",
                path.display()
            ))
        })?;
        Self::decode_payload(secret_store, &bytes)
    }

    fn check_sealed_size(bytes: &[u8]) -> std::io::Result<()> {
        if bytes.len() as u64 > MAX_CREDENTIALS_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Saved credentials exceed the 4 MiB limit."));
        }
        Ok(())
    }

    fn decode_payload(secret_store: &SecretStore, bytes: &[u8]) -> Result<PersistedCredentials, CredentialError> {
        Self::check_sealed_size(bytes)?;
        let mut plain = secret_store.unprotect(bytes, CREDENTIALS_ENTROPY)?;
        let decoded = serde_json::from_slice::<PersistedCredentials>(&plain);
        plain.zeroize();
        decoded.map_err(|e| CredentialError::CorruptedStore(e.to_string()))
    }

    /// Only this initialization path treats a missing file as an empty store.
    pub fn open(path: impl Into<PathBuf>, secret_store: SecretStore) -> Result<Self, CredentialError> {
        let path = path.into();
        match Self::read_sealed_if_present(&path)? {
            Some(bytes) => Self::open_from_bytes(path, secret_store, &bytes),
            None => Ok(Self { path, secret_store, payload: PersistedCredentials::default(), locked_reason: None }),
        }
    }

    /// Decodes the verified ciphertext directly. The path is retained for subsequent saves.
    pub fn open_from_bytes(
        path: impl Into<PathBuf>,
        secret_store: SecretStore,
        bytes: &[u8],
    ) -> Result<Self, CredentialError> {
        let payload = Self::decode_payload(&secret_store, bytes)?;
        Ok(Self { path: path.into(), secret_store, payload, locked_reason: None })
    }

    /// Opens an existing encrypted credential store at `path`, refusing to initialize an empty store
    /// if the file is missing (used when retrying unlock of a previously locked store).
    pub fn open_existing(path: impl Into<PathBuf>, secret_store: SecretStore) -> Result<Self, CredentialError> {
        let path = path.into();
        let payload = Self::load_payload(&path, &secret_store)?;
        Ok(Self { path, secret_store, payload, locked_reason: None })
    }

    /// Opens a fail-closed read-only placeholder when an existing `credentials.enc` could not be unlocked.
    /// Preserves the on-disk file untouched and rejects all mutations so newly funded wallets can never be lost in a throwaway store.
    pub fn open_locked(path: impl Into<PathBuf>, secret_store: SecretStore, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            secret_store,
            payload: PersistedCredentials::default(),
            locked_reason: Some(reason.into()),
        }
    }

    pub fn is_locked(&self) -> bool { self.locked_reason.is_some() }
    pub fn locked_reason(&self) -> Option<&str> { self.locked_reason.as_deref() }

    /// Retries unlocking a locked store from `self.path` using the existing `SecretStore` without restarting Cloak.
    /// Returns `Ok(true)` when a locked store transitions to unlocked, `Ok(false)` when already unlocked,
    /// or `Err` while staying locked and preserving `credentials.enc` untouched.
    pub fn try_unlock(&mut self) -> Result<bool, CredentialError> {
        if !self.is_locked() {
            return Ok(false);
        }
        match Self::load_payload(&self.path, &self.secret_store) {
            Ok(payload) => {
                self.payload = payload;
                self.locked_reason = None;
                Ok(true)
            }
            Err(err) => {
                self.locked_reason = Some(err.to_string());
                Err(err)
            }
        }
    }

    fn ensure_unlocked(&self) -> Result<(), CredentialError> {
        if let Some(reason) = &self.locked_reason {
            return Err(CredentialError::CorruptedStore(format!(
                "Saved credentials at {} could not be unlocked ({reason}). Cloak refuses to create new wallets or overwrite saved keys until the vault is unlocked or recovered.",
                self.path.display()
            )));
        }
        Ok(())
    }

    pub fn path(&self) -> &Path { &self.path }
    pub fn secret_backing(&self) -> SecretBacking {
        SecretStore::file_backing(&self.path).unwrap_or_else(|| self.secret_store.backing())
    }
    pub fn secret_backing_status(&self) -> SecretBackingStatus {
        SecretBackingStatus::from_backing(self.secret_backing())
    }
    pub fn has_near_key(&self) -> bool { self.near_api_key().is_some() }
    pub fn has_venice_key(&self) -> bool { self.venice_api_key().is_some() }
    pub fn has_surplus_key(&self) -> bool { self.surplus_api_key().is_some() }
    pub fn near_api_key(&self) -> Option<&str> { trimmed_key(&self.payload.near_api_key) }
    pub fn venice_api_key(&self) -> Option<&str> { trimmed_key(&self.payload.venice_api_key) }
    pub fn surplus_api_key(&self) -> Option<&str> { trimmed_key(&self.payload.surplus_api_key) }

    pub fn set_near_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        replace_key(&mut self.payload.near_api_key, key);
        self.persist()
    }

    pub fn set_venice_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        replace_key(&mut self.payload.venice_api_key, key);
        self.persist()
    }

    pub fn set_surplus_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        replace_key(&mut self.payload.surplus_api_key, key);
        self.persist()
    }

    pub fn provider_api_key(&self, provider_id: &str) -> Option<&str> {
        let id = crate::provider_registry::ProviderId::parse(provider_id);
        match id.as_str() {
            "near" => self.near_api_key(),
            "venice" => self.venice_api_key(),
            "surplus" => self.surplus_api_key(),
            key => self.payload.provider_keys.get(key).map(String::as_str).map(str::trim).filter(|s| !s.is_empty()),
        }
    }

    pub fn set_provider_api_key(&mut self, provider_id: &str, key: Option<String>) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        let id = crate::provider_registry::ProviderId::parse(provider_id);
        match id.as_str() {
            "near" => return self.set_near_api_key(key),
            "venice" => return self.set_venice_api_key(key),
            "surplus" => return self.set_surplus_api_key(key),
            norm => {
                if let Some(mut old) = self.payload.provider_keys.remove(norm) { old.zeroize(); }
                if let Some(clean) = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
                    self.payload.provider_keys.insert(norm.to_string(), clean);
                } else {
                    self.payload.provider_key_meta.remove(norm);
                }
            }
        }
        self.persist()
    }

    pub fn provider_key_meta(&self, provider_id: &str) -> Option<&ProviderKeyMetadata> {
        self.payload.provider_key_meta.get(crate::provider_registry::ProviderId::parse(provider_id).as_str())
    }

    pub fn configured_provider_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = self.payload.provider_keys.keys().cloned().collect();
        for (id, has) in [("near", self.has_near_key()), ("venice", self.has_venice_key()), ("surplus", self.has_surplus_key())] {
            if has && !out.iter().any(|k| k == id) { out.push(id.into()); }
        }
        out.sort();
        out
    }

    pub fn create_wallet(&mut self, kind: WalletKind, label: impl Into<String>) -> Result<VaultWalletSummary, CredentialError> {
        self.new_wallet(kind, label.into(), None)
    }

    /// Persist the new account only once its own portable backup can recover the same address.
    pub fn create_wallet_with_backup(
        &mut self,
        kind: WalletKind,
        label: impl Into<String>,
        destination: &Path,
        passphrase: &str,
    ) -> Result<VaultWalletSummary, CredentialError> {
        self.new_wallet(kind, label.into(), Some((destination, passphrase)))
    }

    fn new_wallet(
        &mut self,
        kind: WalletKind,
        label: String,
        backup: Option<(&Path, &str)>,
    ) -> Result<VaultWalletSummary, CredentialError> {
        self.ensure_unlocked()?;
        let setup = backup.is_some() && crate::shared_wallet::eligible(kind);
        let dir = self.path.parent().ok_or(CredentialError::Backup("Choose a wallet profile."))?;
        if setup {
            crate::shared_wallet::before_restore(dir)
                .map_err(|_| CredentialError::Backup("Open Wallets and check existing accounts before creating this wallet."))?;
        }
        let (address, private_key_hex) = generate_secp256k1_evm_keypair();
        let clean = label.trim();
        let wallet = StoredWallet {
            id: Uuid::new_v4(),
            kind,
            address,
            label: if clean.is_empty() { kind.title().into() } else { clean.into() },
            private_key_hex,
            created_at: Utc::now(),
        };
        if let Some((path, pass)) = backup {
            let entry = VaultEntry::new(kind, &wallet.address, &wallet.private_key_hex);
            let bytes = WalletRecoveryVault::seal(&[entry], pass, WalletRecoveryVault::DEFAULT_ROUNDS, wallet.created_at)?;
            Self::save_verified_backup(path, &bytes, pass)?;
        }
        let summary = VaultWalletSummary::from(&wallet);
        self.payload.wallets.push(wallet);
        if let Err(err) = self.persist() {
            self.payload.wallets.pop();
            return Err(err);
        }
        if setup {
            crate::shared_wallet::provider_created(dir, &summary)
                .map_err(|_| CredentialError::Backup("Wallet saved. Reopen Wallets to check the connection."))?;
        }
        Ok(summary)
    }

    pub fn list_wallets(&self) -> Vec<VaultWalletSummary> {
        self.payload.wallets.iter().map(VaultWalletSummary::from).collect()
    }

    pub fn wallet_address_for_kind(&self, kind: WalletKind) -> Option<&str> {
        self.payload.wallets.iter().find(|w| w.kind == kind).map(|w| w.address.as_str())
    }

    pub fn wallet_private_key_for_kind(&self, kind: WalletKind) -> Option<&str> {
        self.payload.wallets.iter().find(|w| w.kind == kind).map(|w| w.private_key_hex.as_str())
    }

    pub fn wallet_signing_key_for_kind(&self, kind: WalletKind) -> Option<WalletSigningKey> {
        self.wallet_private_key_for_kind(kind).map(|k| WalletSigningKey::new(k.to_string()))
    }

    pub fn wallet_private_key_by_id(&self, id: Uuid) -> Option<(&str, &str)> {
        self.payload.wallets.iter().find(|w| w.id == id).map(|w| (w.address.as_str(), w.private_key_hex.as_str()))
    }

    // A new backup must never replace the last recoverable copy or change its parent directory's permissions.
    pub(crate) fn save_verified_backup(path: &Path, sealed: &[u8], passphrase: &str) -> Result<(), CredentialError> {
        let saved = storage::save_new_encrypted_backup(path, sealed)?;
        WalletRecoveryVault::open(&saved, passphrase)?;
        Ok(())
    }

    fn work_wallet(dir: &Path, kind: WalletKind) -> Result<Option<VaultEntry>, ()> {
        match kind {
            WalletKind::Taskmarket => crate::taskmarket::TaskmarketController::export_wallet_entry_in(dir).map_err(|_| ()),
            WalletKind::Imd => crate::imd::wallet::ImdWalletCustody::export_wallet_entry_in(dir).map_err(|_| ()),
            WalletKind::Poidh => crate::poidh::export_poidh_wallet_entry(dir).map_err(|_| ()),
            _ => Ok(None),
        }
    }

    // Only called after the archive has verified every key and address.
    fn restore_signer(dir: &Path, entry: &VaultEntry) -> Result<(), ()> {
        match entry.kind {
            WalletKind::Taskmarket => { crate::taskmarket::TaskmarketController::import_wallet_entry_in(dir, entry).map_err(|_| ())?; },
            WalletKind::Poidh => { crate::poidh::import_poidh_wallet_entry(dir, entry).map_err(|_| ())?; },
            WalletKind::Imd => { crate::imd::wallet::ImdWalletCustody::import_wallet_entry_in(dir, entry).map_err(|_| ())?; },
            _ => return Err(()),
        }
        Self::work_wallet(dir, entry.kind)?
            .filter(|w| w.address.eq_ignore_ascii_case(&entry.address))
            .map(|_| ()).ok_or(())
    }

    pub fn export_cloakvault(&self, passphrase: &str, destination: &Path) -> Result<VaultExportSummary, CredentialError> {
        self.export_cloakvault_with_rounds(passphrase, destination, WalletRecoveryVault::DEFAULT_ROUNDS)
    }

    pub fn export_cloakvault_with_rounds(&self, passphrase: &str, destination: &Path, rounds: u32) -> Result<VaultExportSummary, CredentialError> {
        self.ensure_unlocked()?;
        let mut entries: Vec<VaultEntry> = self
            .payload
            .wallets
            .iter()
            .map(|w| VaultEntry::new(w.kind, w.address.clone(), w.private_key_hex.clone()))
            .collect();
        let mut identities = Vec::new();
        let mut signers = Vec::new();
        let mut missing = Vec::new();
        if let Some(dir) = self.path.parent() {
            // Prefer the active signer when older restores left another key for the same app.
            // Preserve distinct older keys so an otherwise complete backup never discards funds.
            for kind in [WalletKind::Taskmarket, WalletKind::Imd, WalletKind::Poidh] {
                match Self::work_wallet(dir, kind) {
                    Ok(Some(active)) => {
                        entries.retain(|e| e.kind != kind || !e.address.eq_ignore_ascii_case(&active.address));
                        entries.insert(0, active);
                    }
                    Ok(None) => {}
                    Err(()) => missing.push(kind.title()),
                }
            }
            match crate::seal_exec::export_seal_signer_entry_in(dir) {
                Ok(signer) => signers.extend(signer),
                Err(_) => missing.push(VaultSigner::Seal.title()),
            }
            let zama = crate::zama::export_zama_wallet_entries_in(dir);
            if zama.unreadable_count > 0 {
                missing.push(VaultSigner::Zama.title());
            }
            signers.extend(zama.entries);
            match crate::colony_e2e::export_colony_worker_entry_in(dir) {
                Ok(signer) => signers.extend(signer),
                Err(_) => missing.push(VaultSigner::AntseedColony.title()),
            }
            match crate::arkhai::identity::export_vault_identity(dir) {
                Ok(id) => identities.extend(id),
                Err(_) => missing.push("Arkhai identity"),
            }
        }
        let sealed = WalletRecoveryVault::seal_all(&entries, &identities, &signers, passphrase, rounds, Utc::now())?;
        Self::save_verified_backup(destination, &sealed, passphrase)?;
        let count = entries.len() + identities.len() + signers.len();
        let unit = match (identities.is_empty(), count) {
            (true, 1) => "wallet", (true, _) => "wallets", (false, 1) => "identity", (false, _) => "entries",
        };
        let summary = if missing.is_empty() {
            format!("Saved and verified {count} encrypted {unit} at {}. Keep a copy off this device.", destination.display())
        } else {
            format!("Partial backup at {}. Couldn’t read {}. Keep your earlier backups.", destination.display(), missing.join(", "))
        };
        Ok(VaultExportSummary {
            path: destination.to_string_lossy().to_string(),
            partial: !missing.is_empty(),
            entry_count: count,
            sha256_prefix: hex::encode(&Sha256::digest(&sealed)[..8]),
            summary: format!("{summary} Back up each shared wallet separately in Wallets → Recovery (.cloakseed)."),
        })
    }

    pub fn read_cloakvault(source: &Path) -> std::io::Result<Vec<u8>> {
        storage::read_bounded_regular_file_if_present(source, WalletRecoveryVault::MAX_VAULT_BYTES as u64, "cloakvault")?
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Selected .cloakvault file was not found."))
    }

    pub fn inspect_cloakvault(source: &Path, passphrase: &str) -> Result<VaultInspectSummary, CredentialError> {
        Self::inspect_cloakvault_bytes(&Self::read_cloakvault(source)?, passphrase)
    }

    pub fn inspect_cloakvault_bytes(bytes: &[u8], passphrase: &str) -> Result<VaultInspectSummary, CredentialError> {
        let payload = WalletRecoveryVault::open(bytes, passphrase)?;
        let entries = payload
            .entries
            .iter()
            .map(|e| VaultWalletSummary::from_archive(e, payload.exported_at))
            .collect();
        Ok(VaultInspectSummary {
            version: WalletRecoveryVault::CURRENT_VERSION,
            exported_at: payload.exported_at,
            identity_count: payload.identities.len(),
            archive_digest: Sha256::digest(bytes).into(),
            signers: payload.signers.iter().map(|s| (s.kind, s.address.clone())).collect(),
            entries,
        })
    }

    pub fn import_cloakvault(&mut self, source: &Path, passphrase: &str) -> Result<VaultImportSummary, CredentialError> {
        self.ensure_unlocked()?;
        self.import_cloakvault_bytes(&Self::read_cloakvault(source)?, passphrase)
    }

    pub fn import_cloakvault_bytes(&mut self, bytes: &[u8], passphrase: &str) -> Result<VaultImportSummary, CredentialError> {
        self.restore_cloakvault(bytes, passphrase, None)
    }

    /// A single selection uses the same order as Inspect. Bind it to the exact file
    /// already verified, so replacing a backup cannot change the chosen account.
    pub fn restore_cloakvault(
        &mut self,
        bytes: &[u8],
        passphrase: &str,
        selection: Option<([u8; 32], usize)>,
    ) -> Result<VaultImportSummary, CredentialError> {
        self.ensure_unlocked()?;
        let mut payload = WalletRecoveryVault::open(bytes, passphrase)?;
        if let Some((digest, index)) = selection {
            if digest != <[u8; 32]>::from(Sha256::digest(bytes))
                || index >= payload.entries.len() + payload.signers.len() + payload.identities.len()
            {
                return Err(CredentialError::Backup("This backup changed. Verify it again."));
            }
            let mut slots = 0..;
            payload.entries.retain(|_| slots.next() == Some(index));
            payload.signers.retain(|_| slots.next() == Some(index));
            payload.identities.retain(|_| slots.next() == Some(index));
        }
        let mut skipped_duplicates = 0;
        let mut not_restored = Vec::new();
        let mut incoming = Vec::new();
        let mut dedicated: Vec<(&VaultEntry, bool)> = Vec::new();
        let dir = self.path.parent().unwrap_or(Path::new(".")).to_path_buf();

        let multiple = payload.entries.len() + payload.identities.len() + payload.signers.len() > 1;
        let conflict_for = |title| if multiple {
            CredentialError::ConflictingWalletInArchive(title)
        } else {
            CredentialError::ConflictingWallet(title)
        };
        // Resolve conflicts across the archive before installing any of its keys.
        // Each writer still checks its destination while it holds its own lock.
        for entry in &payload.entries {
            let kind = entry.kind;
            let conflict = || conflict_for(kind.title());
            if matches!(kind, WalletKind::Taskmarket | WalletKind::Poidh | WalletKind::Imd) {
                let previous = if kind == WalletKind::Taskmarket {
                    let (saved, configured) = crate::taskmarket::TaskmarketController::recovery_wallet(&dir)
                        .map_err(|_| conflict())?;
                    if configured.is_some_and(|a| !a.eq_ignore_ascii_case(&entry.address)) {
                        return Err(conflict());
                    }
                    saved
                } else {
                    Self::work_wallet(&dir, kind).map_err(|_| conflict())?
                };
                if previous.as_ref().is_some_and(|w| !w.address.eq_ignore_ascii_case(&entry.address))
                    || dedicated.iter().any(|(key, _)| key.kind == kind)
                {
                    return Err(conflict());
                }
                dedicated.push((entry, previous.is_some()));
            } else if self.wallet_address_for_kind(kind).is_none() {
                incoming.push(entry);
            } else if self.payload.wallets.iter().any(|w| w.kind == kind && w.address.eq_ignore_ascii_case(&entry.address)) {
                skipped_duplicates += 1;
            } else {
                return Err(conflict());
            }
        }
        let mut zama = Vec::new();
        let mut signers: Vec<&VaultEntry<VaultSigner>> = Vec::new();
        for entry in &payload.signers {
            let conflict = || conflict_for(entry.kind.title());
            let existing = match entry.kind {
                VaultSigner::Zama => {
                    zama.push(entry);
                    continue;
                }
                VaultSigner::Seal => crate::seal_exec::export_seal_signer_entry_in(&dir).map_err(|_| conflict())?,
                VaultSigner::AntseedColony => {
                    crate::colony_e2e::verify_payout_address(&dir, &entry.address).map_err(|_| conflict())?;
                    crate::colony_e2e::export_colony_worker_entry_in(&dir).map_err(|_| conflict())?
                }
            };
            if let Some(saved) = existing {
                if !saved.address.eq_ignore_ascii_case(&entry.address) {
                    return Err(conflict());
                }
                skipped_duplicates += 1;
            } else if signers.iter().any(|k| k.kind == entry.kind) {
                return Err(conflict());
            } else {
                signers.push(entry);
            }
        }
        if !zama.is_empty() {
            let meta = crate::zama::signer::zama_meta_store(&dir).load_read_only()?;
            crate::zama::signer::plan_zama_restore(&dir, &meta, &zama)
                .map_err(|_| CredentialError::Backup("Couldn’t open a saved Zama account. Nothing restored."))?;
        }
        if let Some(identity) = payload.identities.first() {
            let conflict = || conflict_for("Arkhai identity");
            let current = crate::arkhai::identity::load_public_identity(&dir).map_err(|_| conflict())?;
            if payload.identities.len() > 1 || current.is_some_and(|id| id.principal != identity.principal) {
                return Err(conflict());
            }
        }

        let restoring_accounts = incoming.iter().any(|w| crate::shared_wallet::eligible(w.kind));
        if restoring_accounts {
            crate::shared_wallet::before_restore(&dir)
                .map_err(|_| CredentialError::Backup("Check existing wallet connections first. Nothing restored."))?;
        }
        let original = self.payload.wallets.len();
        for entry in incoming {
            self.payload.wallets.push(StoredWallet {
                id: Uuid::new_v4(),
                kind: entry.kind,
                address: entry.address.clone(),
                label: entry.kind.title().into(),
                private_key_hex: entry.private_key_hex.clone(),
                created_at: payload.exported_at,
            });
        }
        let mut imported_count = self.payload.wallets.len() - original;
        if imported_count > 0 && let Err(err) = self.persist() {
            self.payload.wallets.truncate(original);
            return Err(err);
        }
        if restoring_accounts && crate::shared_wallet::prepare_on_unlock(&dir, || Ok(())).is_err() {
            not_restored.push("Wallet list refresh · reopen Wallets to verify the imported accounts".into());
        }
        let mut wallets = self.list_wallets();
        for (entry, existed) in dedicated {
            match Self::restore_signer(&dir, entry) {
                Ok(()) if existed => skipped_duplicates += 1,
                Ok(()) => imported_count += 1,
                Err(()) => {
                    not_restored.push(entry.kind.title().to_owned());
                    continue;
                }
            }
            wallets.retain(|w| w.kind != entry.kind);
            wallets.push(VaultWalletSummary::from_archive(entry, payload.exported_at));
        }
        match crate::zama::signer::restore_zama_signers(&dir, &zama) {
            Ok(added) => {
                imported_count += added;
                skipped_duplicates += zama.len() - added;
            }
            Err(_) => not_restored.push(VaultSigner::Zama.title().into()),
        }
        for entry in signers {
            let outcome = match entry.kind {
                VaultSigner::Seal => crate::seal_exec::import_seal_signer_entry_in(&dir, entry).map_err(|_| ()),
                VaultSigner::Zama => continue,
                VaultSigner::AntseedColony => {
                    crate::colony_e2e::import_colony_worker_entry_in(&dir, entry).map_err(|_| ())
                }
            };
            match outcome {
                Ok(true) => imported_count += 1,
                Ok(false) => skipped_duplicates += 1,
                Err(()) => not_restored.push(entry.kind.title().into()),
            }
        }
        for id in &payload.identities {
            match crate::arkhai::identity::import_vault_identity(&dir, id) {
                Ok(true) => imported_count += 1,
                Ok(false) => skipped_duplicates += 1,
                Err(_) => not_restored.push("Arkhai identity".into()),
            }
        }
        not_restored.sort_unstable();
        not_restored.dedup();
        Ok(VaultImportSummary { imported_count, skipped_duplicates, not_restored, wallets })
    }

    /// Existing provider clients probe credentials.enc before checking for an account.
    /// On a fresh profile publish an empty envelope exclusively. Never overwrite a legacy file.
    pub(crate) fn ensure_provider_store(dir: &Path) -> Result<(), CredentialError> {
        let path = dir.join("credentials.enc");
        storage::with_file_lock(&path, || {
            if Self::read_sealed_if_present(&path)?.is_none() {
                let bytes = serde_json::to_vec(&PersistedCredentials::default()).map_err(std::io::Error::other)?;
                let sealed = SecretStore::new(dir).protect(&bytes, CREDENTIALS_ENTROPY)?;
                storage::save_new_encrypted_backup(&path, &sealed)?;
            }
            Ok(())
        })
    }

    fn persist(&self) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        let mut plain = serde_json::to_vec(&self.payload).map_err(|e| CredentialError::CorruptedStore(e.to_string()))?;
        let sealed = self.secret_store.protect(&plain, CREDENTIALS_ENTROPY);
        plain.zeroize();
        let sealed = sealed?;
        Self::check_sealed_size(&sealed)?;
        storage::write_owner_only_atomically(&self.path, &sealed)?;
        Ok(())
    }
}

/// Generates a real secp256k1 EVM keypair, returning `(eip55_address, "0x<64-hex>")`.
pub fn generate_secp256k1_evm_keypair() -> (String, String) {
    let sk = SigningKey::random(&mut OsRng);
    let address = derive_eip55_address(&sk);
    let mut bytes = sk.to_bytes();
    let pk_hex = format!("0x{}", hex::encode(bytes));
    bytes.zeroize();
    (address, pk_hex)
}

/// Derives the EIP-55 checksummed Ethereum address from a secp256k1 `SigningKey`.
pub fn derive_eip55_address(signing_key: &SigningKey) -> String {
    let encoded = signing_key.verifying_key().to_encoded_point(false);
    to_eip55_checksum(&keccak256(&encoded.as_bytes()[1..])[12..32])
}

/// Formats a 20-byte Ethereum address with its exact EIP-55 mixed-case checksum.
pub fn to_eip55_checksum(address_bytes: &[u8]) -> String {
    let lower = hex::encode(address_bytes);
    let hash = keccak256(lower.as_bytes());
    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (i, ch) in lower.chars().enumerate() {
        let nibble = if i % 2 == 0 { hash[i / 2] >> 4 } else { hash[i / 2] & 0x0f };
        out.push(if ch.is_ascii_alphabetic() && nibble >= 8 { ch.to_ascii_uppercase() } else { ch });
    }
    out
}

/// Computes Ethereum Keccak-256 (0x01 domain separator, not NIST SHA3).
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    hasher.update(data);
    let mut out = [0u8; 32];
    hasher.finalize(&mut out);
    out
}

/// Computes Keccak-256 over concatenated 32-byte ABI/EIP-712 words.
pub(crate) fn keccak_words(words: &[[u8; 32]]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(words.len() * 32);
    for word in words {
        buf.extend_from_slice(word);
    }
    keccak256(&buf)
}

/// Signs a 32-byte prehashed digest with secp256k1 and returns Ethereum `(r || s || v)` (`v ∈ {27, 28}`).
pub(crate) fn sign_secp256k1_digest_65(
    signing_key: &SigningKey,
    digest: &[u8; 32],
) -> Result<[u8; 65], String> {
    let (sig, rec) = signing_key
        .sign_prehash_recoverable(digest)
        .map_err(|e| e.to_string())?;
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&sig.to_bytes());
    out[64] = rec.to_byte() + 27;
    Ok(out)
}

/// Validates a 32-byte secp256k1 hex key and derives its normalized lowercase 64-hex + EIP-55 address.
pub(crate) fn normalize_secp256k1_key_hex(
    raw_hex: &str,
) -> Result<(WalletSigningKey, String), String> {
    let trimmed = raw_hex.trim();
    let body = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if body.len() != 64 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected 32-byte hex private key".into());
    }
    let clean = zeroize::Zeroizing::new(body.to_ascii_lowercase());
    let decoded = zeroize::Zeroizing::new(hex::decode(clean.as_str()).map_err(|e| e.to_string())?);
    let sk = SigningKey::from_slice(decoded.as_slice()).map_err(|e| e.to_string())?;
    Ok((clean, derive_eip55_address(&sk)))
}

#[derive(Debug)]
pub(crate) enum SealedWalletError {
    AlreadyExists,
    DifferentWalletExists,
    Corrupted(String),
    InvalidKey(String),
    Storage(String),
}

/// Shared symlink-safe, `O_NOFOLLOW` sealed EVM wallet custody enforcing `NoOverwriteExistingSealedWallet`.
pub(crate) struct SealedEvmWalletSpec<'a> {
    pub seal_path: &'a Path,
    pub store: &'a SecretStore,
    pub aad: &'a [u8],
    pub max_bytes: u64,
}

impl SealedEvmWalletSpec<'_> {
    /// Reads and unseals `wallet.seal` if present, opportunistically migrating `LocalKeyFile` to OS keyring.
    pub(crate) fn unseal(&self) -> Result<Option<(WalletSigningKey, String)>, SealedWalletError> {
        self.open_key(true)
    }

    fn open_key(&self, migrate: bool) -> Result<Option<(WalletSigningKey, String)>, SealedWalletError> {
        let Some(ct) = storage::read_bounded_regular_file_if_present(
            self.seal_path,
            self.max_bytes,
            "sealed wallet",
        )
        .map_err(|e| SealedWalletError::Storage(e.to_string()))?
        else {
            return Ok(None);
        };
        let pt = zeroize::Zeroizing::new(
            self.store
                .unprotect(&ct, self.aad)
                .map_err(|e| SealedWalletError::Corrupted(e.to_string()))?,
        );
        let text = zeroize::Zeroizing::new(
            String::from_utf8(pt.to_vec())
                .map_err(|e| SealedWalletError::Corrupted(e.to_string()))?,
        );
        let (clean, addr) = normalize_secp256k1_key_hex(&text)
            .map_err(SealedWalletError::Corrupted)?;
        if migrate && SecretStore::envelope_backing(&ct) == Some(SecretBacking::LocalKeyFile)
            && self.store.backing().is_os_managed()
            && let Ok(re_sealed) = self.store.protect(clean.as_bytes(), self.aad)
        {
            let _ = storage::write_owner_only_atomically(self.seal_path, &re_sealed);
        }
        Ok(Some((clean, addr)))
    }

    pub(crate) fn seal_clean(&self, clean_hex: &str) -> Result<(), SealedWalletError> {
        let sealed = self
            .store
            .protect(clean_hex.as_bytes(), self.aad)
            .map_err(|e| SealedWalletError::Storage(e.to_string()))?;
        storage::write_owner_only_atomically(self.seal_path, &sealed)
            .map_err(|e| SealedWalletError::Storage(e.to_string()))
    }

    pub(crate) fn create_idempotent(&self) -> Result<String, SealedWalletError> {
        if let Some((_, existing_addr)) = self.unseal()? {
            return Ok(existing_addr);
        }
        let raw = zeroize::Zeroizing::new(SigningKey::random(&mut OsRng).to_bytes());
        let clean = zeroize::Zeroizing::new(hex::encode(*raw));
        let (_, addr) = normalize_secp256k1_key_hex(&clean)
            .map_err(SealedWalletError::InvalidKey)?;
        self.seal_clean(&clean)?;
        Ok(addr)
    }

    pub(crate) fn import_key(
        &self,
        raw_hex: &str,
        overwrite_existing: bool,
        idempotent_same_addr: bool,
    ) -> Result<String, SealedWalletError> {
        let (clean, addr) =
            normalize_secp256k1_key_hex(raw_hex).map_err(SealedWalletError::InvalidKey)?;
        storage::reject_symlink_path(self.seal_path)
            .map_err(|e| SealedWalletError::Storage(e.to_string()))?;
        match fs::symlink_metadata(self.seal_path) {
            Ok(_) if !overwrite_existing => {
                if !idempotent_same_addr {
                    return Err(SealedWalletError::AlreadyExists);
                }
                let (_, existing_addr) = self.unseal()?.ok_or_else(|| {
                    SealedWalletError::Corrupted("existing sealed wallet is unreadable".into())
                })?;
                if existing_addr.eq_ignore_ascii_case(&addr) {
                    return Ok(existing_addr);
                }
                return Err(SealedWalletError::DifferentWalletExists);
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SealedWalletError::Storage(e.to_string())),
        }
        self.seal_clean(&clean)?;
        Ok(addr)
    }

    pub(crate) fn restore_if_absent(&self, key_hex: &str) -> Result<bool, SealedWalletError> {
        let existed = self.seal_path.try_exists().map_err(|e| SealedWalletError::Storage(e.to_string()))?;
        let address = self.import_key(key_hex, false, true)?;
        if !existed && !self.open_key(false)?.is_some_and(|(_, saved)| saved.eq_ignore_ascii_case(&address)) {
            return Err(SealedWalletError::Corrupted("Could not verify the restored signing key.".into()));
        }
        Ok(!existed)
    }

    pub(crate) fn export_vault_entry<K>(
        &self,
        kind: K,
        chain_id: u64,
    ) -> Result<Option<VaultEntry<K>>, SealedWalletError> {
        let Some((clean, address)) = self.open_key(false)? else {
            return Ok(None);
        };
        Ok(Some(VaultEntry {
            kind,
            address,
            private_key_hex: format!("0x{}", clean.as_str()),
            chain_id,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::is_valid_evm_address;

    #[test]
    fn eip55_checksum_and_known_secp256k1_vector_match_ethereum_spec() {
        let mut key_bytes = [0u8; 32];
        key_bytes[31] = 1;
        let sk = SigningKey::from_slice(&key_bytes).unwrap();
        assert_eq!(derive_eip55_address(&sk), "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf");
        let raw = hex::decode("5aaeb6053f3e94c9b9a09f33669435e7ef1beaed").unwrap();
        assert_eq!(to_eip55_checksum(&raw), "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
    }

    #[test]
    fn encrypted_store_persists_keys_redacts_debug_and_roundtrips_cloakvault() {
        let dir = tempfile::tempdir().unwrap();
        let cred_path = dir.path().join("credentials.enc");
        let mut store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(dir.path())).unwrap();

        let (near_secret, venice_secret) = ("near-live-secret-key-xyz987654321", "venice-live-secret-key-abc123456");
        store.set_near_api_key(Some(near_secret.into())).unwrap();
        store.set_venice_api_key(Some(venice_secret.into())).unwrap();

        let w_tempo = store.create_wallet(WalletKind::Tempo, "Primary Tempo").unwrap();
        let w_tempo2 = store.create_wallet(WalletKind::Tempo, "Second Tempo").unwrap();
        let w_venice = store.create_wallet(WalletKind::Venice, "Base USDC").unwrap();
        assert!(is_valid_evm_address(&w_tempo.address) && is_valid_evm_address(&w_venice.address) && w_tempo.address != w_venice.address && w_tempo.address != w_tempo2.address);
        let mut tm = crate::taskmarket::TaskmarketController::open(dir.path().to_path_buf()).unwrap();
        let tm_status = tm.create_dedicated_wallet().unwrap();

        let dbg = format!("{store:?}");
        let disk = String::from_utf8_lossy(&fs::read(&cred_path).unwrap()).into_owned();
        for s in [near_secret, venice_secret] {
            assert!(!dbg.contains(s) && !disk.contains(s));
        }
        assert!(!serde_json::to_string(&store.list_wallets()).unwrap().contains("privateKey"));

        let reopened = EncryptedCredentialStore::open(&cred_path, SecretStore::new(dir.path())).unwrap();
        assert_eq!((reopened.near_api_key(), reopened.venice_api_key(), reopened.list_wallets().len()), (Some(near_secret), Some(venice_secret), 3));

        let vault_file = dir.path().join("recovery.cloakvault");
        let pass = "vault-recovery-passphrase-2026";
        assert_eq!(reopened.export_cloakvault_with_rounds(pass, &vault_file, 100_000).unwrap().entry_count, 4);
        assert!(vault_file.exists());
        let inspected = EncryptedCredentialStore::inspect_cloakvault(&vault_file, pass).unwrap();
        assert_eq!((inspected.version, inspected.entries.len()), (1, 4));
        assert!(inspected.entries.iter().any(|e| e.kind == WalletKind::Taskmarket && Some(e.address.as_str()) == tm_status.wallet_address.as_deref()));

        let dir2 = tempfile::tempdir().unwrap();
        let mut store2 = EncryptedCredentialStore::open(dir2.path().join("credentials.enc"), SecretStore::new(dir2.path())).unwrap();
        let first = store2.import_cloakvault(&vault_file, pass).unwrap();
        assert_eq!((first.imported_count, first.skipped_duplicates), (4, 0));
        let restored_tm = crate::taskmarket::TaskmarketController::open(dir2.path().to_path_buf()).unwrap().wallet_status();
        assert_eq!(restored_tm.wallet_address, tm_status.wallet_address);
        let second = store2.import_cloakvault(&vault_file, pass).unwrap();
        assert_eq!((second.imported_count, second.skipped_duplicates, second.wallets.len()), (0, 4, 4));
    }

    #[test]
    fn locked_store_fails_closed_and_preserves_existing_credentials_file() {
        let dir = tempfile::tempdir().unwrap();
        let cred_path = dir.path().join("credentials.enc");
        fs::write(&cred_path, b"corrupt-or-unreadable-vault-bytes").unwrap();
        let mut locked = EncryptedCredentialStore::open_locked(&cred_path, SecretStore::new(dir.path()), "keyring locked");
        assert!(locked.is_locked());
        assert_eq!(locked.locked_reason(), Some("keyring locked"));
        assert!(locked.create_wallet(WalletKind::Tempo, "Blocked").is_err());
        assert!(locked.set_near_api_key(Some("near-key".into())).is_err());
        assert!(locked.set_provider_api_key("venice", Some("venice-key".into())).is_err());
        assert!(locked.export_cloakvault_with_rounds("pw", &dir.path().join("out.cloakvault"), 100_000).is_err());
        assert_eq!(fs::read(&cred_path).unwrap(), b"corrupt-or-unreadable-vault-bytes");
    }

    #[test]
    fn locked_store_recovers_wallets_and_keys_on_try_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let cred_path = dir.path().join("credentials.enc");
        let mut live = EncryptedCredentialStore::open(&cred_path, SecretStore::with_local_key_file(dir.path())).unwrap();
        live.set_near_api_key(Some("near-recovered-key-42".into())).unwrap();
        let created = live.create_wallet(WalletKind::Venice, "Base USDC").unwrap();
        drop(live);

        let sealed_backup = fs::read(&cred_path).unwrap();
        fs::write(&cred_path, b"temporarily-unreadable-keyring-state").unwrap();

        let mut store = EncryptedCredentialStore::open_locked(
            &cred_path,
            SecretStore::with_local_key_file(dir.path()),
            "keyring locked",
        );
        assert!(store.is_locked());
        assert!(store.try_unlock().is_err());
        assert!(store.is_locked());
        assert!(store.list_wallets().is_empty());

        fs::write(&cred_path, &sealed_backup).unwrap();
        assert!(store.try_unlock().unwrap());
        assert!(!store.is_locked());
        assert_eq!(store.locked_reason(), None);
        assert_eq!(store.near_api_key(), Some("near-recovered-key-42"));
        assert_eq!(store.list_wallets().len(), 1);
        assert_eq!(store.list_wallets()[0].address, created.address);
        assert!(!store.try_unlock().unwrap());
    }

    #[test]
    fn try_unlock_refuses_missing_credentials_file_instead_of_unlocking_empty() {
        let dir = tempfile::tempdir().unwrap();
        let cred_path = dir.path().join("credentials.enc");
        let mut store = EncryptedCredentialStore::open_locked(
            &cred_path,
            SecretStore::with_local_key_file(dir.path()),
            "keyring locked",
        );
        assert!(store.is_locked());
        let err = store.try_unlock().unwrap_err();
        assert!(matches!(err, CredentialError::CorruptedStore(_)));
        assert!(store.is_locked());
        assert!(store.create_wallet(WalletKind::Tempo, "Blocked").is_err());
        assert!(!cred_path.exists());
    }
}
