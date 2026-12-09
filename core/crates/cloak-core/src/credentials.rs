use std::collections::{BTreeMap, HashSet};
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
use crate::vault::{VaultEntry, VaultError, WalletKind, WalletRecoveryVault};

const CREDENTIALS_ENTROPY: &[u8] = b"regents-cloak-credentials-v1";

#[derive(Debug, Error)]
pub enum CredentialError {
    #[error("{0}")]
    Storage(#[from] StorageError),
    #[error("{0}")]
    Vault(#[from] VaultError),
    #[error("Cloak couldn't read or save your wallets. Check free space, then try again.")]
    Io(#[from] std::io::Error),
    #[error("Your saved wallets couldn't be read. Import a backup to restore them.")]
    CorruptedStore(String),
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

impl From<&StoredWallet> for VaultWalletSummary {
    fn from(w: &StoredWallet) -> Self {
        Self { id: w.id, kind: w.kind, address: w.address.clone(), label: w.label.clone(), created_at: w.created_at }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultExportSummary {
    pub path: String,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultImportSummary {
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    pub wallets: Vec<VaultWalletSummary>,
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

    /// Opens or initializes an encrypted credential store at `path` (fails closed on corrupt store).
    pub fn open(path: impl Into<PathBuf>, secret_store: SecretStore) -> Result<Self, CredentialError> {
        let path = path.into();
        let payload = if path.exists() {
            let mut plain = secret_store.unprotect(&fs::read(&path)?, CREDENTIALS_ENTROPY)?;
            let decoded = serde_json::from_slice::<PersistedCredentials>(&plain);
            plain.zeroize();
            decoded.map_err(|e| CredentialError::CorruptedStore(e.to_string()))?
        } else {
            PersistedCredentials::default()
        };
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

    pub fn has_provider_key(&self, provider_id: &str) -> bool { self.provider_api_key(provider_id).is_some() }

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

    pub fn set_provider_key_meta(&mut self, provider_id: &str, meta: Option<ProviderKeyMetadata>) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        let norm = crate::provider_registry::ProviderId::parse(provider_id).as_str().to_string();
        match meta {
            Some(m) => { self.payload.provider_key_meta.insert(norm, m); }
            None => { self.payload.provider_key_meta.remove(&norm); }
        }
        self.persist()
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
        self.ensure_unlocked()?;
        let (address, private_key_hex) = generate_secp256k1_evm_keypair();
        let clean = label.into().trim().to_string();
        let wallet = StoredWallet {
            id: Uuid::new_v4(),
            kind,
            address,
            label: if clean.is_empty() { kind.title().into() } else { clean },
            private_key_hex,
            created_at: Utc::now(),
        };
        let summary = VaultWalletSummary::from(&wallet);
        self.payload.wallets.push(wallet);
        self.persist()?;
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
        if let Some(dir) = self.path.parent()
            && let Ok(Some(tm)) = crate::taskmarket::TaskmarketController::export_wallet_entry_in(dir)
            && !entries.iter().any(|e| e.kind == WalletKind::Taskmarket && e.address.eq_ignore_ascii_case(&tm.address))
        {
            entries.push(tm);
        }
        let sealed = WalletRecoveryVault::seal(&entries, passphrase, rounds, Utc::now())?;
        WalletRecoveryVault::write(&sealed, destination)?;
        let count = entries.len();
        Ok(VaultExportSummary {
            path: destination.to_string_lossy().to_string(),
            entry_count: count,
            sha256_prefix: hex::encode(&Sha256::digest(&sealed)[..8]),
            summary: format!("Exported {count} encrypted {} to {}", if count == 1 { "wallet" } else { "wallets" }, destination.display()),
        })
    }

    pub fn inspect_cloakvault(source: &Path, passphrase: &str) -> Result<VaultInspectSummary, CredentialError> {
        let payload = WalletRecoveryVault::open(&fs::read(source)?, passphrase)?;
        let entries = payload
            .entries
            .iter()
            .map(|e| VaultWalletSummary {
                id: Uuid::new_v4(),
                kind: e.kind,
                address: e.address.clone(),
                label: e.kind.title().into(),
                created_at: payload.exported_at,
            })
            .collect();
        Ok(VaultInspectSummary { version: WalletRecoveryVault::CURRENT_VERSION, exported_at: payload.exported_at, entries })
    }

    pub fn import_cloakvault(&mut self, source: &Path, passphrase: &str) -> Result<VaultImportSummary, CredentialError> {
        self.ensure_unlocked()?;
        let payload = WalletRecoveryVault::open(&fs::read(source)?, passphrase)?;
        let mut existing: HashSet<(WalletKind, String)> = self
            .payload
            .wallets
            .iter()
            .map(|w| (w.kind, w.address.to_lowercase()))
            .collect();
        let (mut imported_count, mut skipped_duplicates) = (0usize, 0usize);
        for entry in &payload.entries {
            if entry.kind == WalletKind::Taskmarket && let Some(dir) = self.path.parent() {
                let _ = crate::taskmarket::TaskmarketController::import_wallet_entry_in(dir, entry);
            }
            if !existing.insert((entry.kind, entry.address.to_lowercase())) {
                skipped_duplicates += 1;
                continue;
            }
            self.payload.wallets.push(StoredWallet {
                id: Uuid::new_v4(),
                kind: entry.kind,
                address: entry.address.clone(),
                label: entry.kind.title().into(),
                private_key_hex: entry.private_key_hex.clone(),
                created_at: payload.exported_at,
            });
            imported_count += 1;
        }
        if imported_count > 0 {
            self.persist()?;
        }
        Ok(VaultImportSummary { imported_count, skipped_duplicates, wallets: self.list_wallets() })
    }

    fn persist(&self) -> Result<(), CredentialError> {
        self.ensure_unlocked()?;
        let mut plain = serde_json::to_vec(&self.payload).map_err(|e| CredentialError::CorruptedStore(e.to_string()))?;
        let sealed = self.secret_store.protect(&plain, CREDENTIALS_ENTROPY);
        plain.zeroize();
        storage::write_owner_only_atomically(&self.path, &sealed?)?;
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
}
