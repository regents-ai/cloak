use std::collections::HashSet;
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

use crate::storage::{self, SecretStore, StorageError};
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

/// Internal persisted self-custodial wallet record.
/// Custom `Debug` redacts `private_key_hex`, and `Drop` zeroizes key material in memory.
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

/// A wallet's private key hex copied out for one signing, wiped from memory
/// when dropped.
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
        Self {
            id: w.id,
            kind: w.kind,
            address: w.address.clone(),
            label: w.label.clone(),
            created_at: w.created_at,
        }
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

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedCredentials {
    near_api_key: Option<String>,
    venice_api_key: Option<String>,
    #[serde(default)]
    surplus_api_key: Option<String>,
    #[serde(default)]
    wallets: Vec<StoredWallet>,
}

impl Drop for PersistedCredentials {
    fn drop(&mut self) {
        if let Some(ref mut k) = self.near_api_key {
            k.zeroize();
        }
        if let Some(ref mut k) = self.venice_api_key {
            k.zeroize();
        }
        if let Some(ref mut k) = self.surplus_api_key {
            k.zeroize();
        }
    }
}

/// Encrypted at-rest store for provider API keys (`NEAR`, `Venice`) and self-custodial
/// secp256k1 EVM wallets, backed by `SecretStore` (Windows DPAPI / Unix ChaCha20-Poly1305).
///
/// Plaintext secrets never appear in `Debug`, `config.json`, or read DTOs.
pub struct EncryptedCredentialStore {
    path: PathBuf,
    secret_store: SecretStore,
    payload: PersistedCredentials,
}

impl fmt::Debug for EncryptedCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedCredentialStore")
            .field("path", &self.path)
            .field("has_near_key", &self.has_near_key())
            .field("has_venice_key", &self.has_venice_key())
            .field("has_surplus_key", &self.has_surplus_key())
            .field("wallet_count", &self.payload.wallets.len())
            .finish()
    }
}

impl EncryptedCredentialStore {
    pub fn default_path() -> PathBuf {
        storage::default_data_dir().join("credentials.enc")
    }

    /// Opens the default `<data_dir>/credentials.enc` store using the default `SecretStore`.
    pub fn open_default() -> Result<Self, CredentialError> {
        Self::open(Self::default_path(), SecretStore::default_store())
    }

    /// Opens or initializes an encrypted credential store at `path`.
    /// Fails closed if `path` exists but cannot be decrypted or decoded.
    pub fn open(
        path: impl Into<PathBuf>,
        secret_store: SecretStore,
    ) -> Result<Self, CredentialError> {
        let path = path.into();
        let payload = if path.exists() {
            let ciphertext = fs::read(&path)?;
            let mut plaintext = secret_store.unprotect(&ciphertext, CREDENTIALS_ENTROPY)?;
            let decoded: Result<PersistedCredentials, _> = serde_json::from_slice(&plaintext);
            plaintext.zeroize();
            decoded.map_err(|e| CredentialError::CorruptedStore(e.to_string()))?
        } else {
            PersistedCredentials::default()
        };

        Ok(Self {
            path,
            secret_store,
            payload,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn has_near_key(&self) -> bool {
        self.near_api_key().is_some()
    }

    pub fn has_venice_key(&self) -> bool {
        self.venice_api_key().is_some()
    }

    pub fn has_surplus_key(&self) -> bool {
        self.surplus_api_key().is_some()
    }

    pub fn near_api_key(&self) -> Option<&str> {
        self.payload
            .near_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn venice_api_key(&self) -> Option<&str> {
        self.payload
            .venice_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn surplus_api_key(&self) -> Option<&str> {
        self.payload
            .surplus_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn set_near_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        if let Some(ref mut old) = self.payload.near_api_key {
            old.zeroize();
        }
        self.payload.near_api_key = key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        self.persist()
    }

    pub fn set_venice_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        if let Some(ref mut old) = self.payload.venice_api_key {
            old.zeroize();
        }
        self.payload.venice_api_key = key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        self.persist()
    }

    pub fn set_surplus_api_key(&mut self, key: Option<String>) -> Result<(), CredentialError> {
        if let Some(ref mut old) = self.payload.surplus_api_key {
            old.zeroize();
        }
        self.payload.surplus_api_key = key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        self.persist()
    }

    /// Generates a fresh real secp256k1 EVM keypair with EIP-55 checksummed address,
    /// saves it encrypted at rest, and returns the private-key-free `VaultWalletSummary`.
    pub fn create_wallet(
        &mut self,
        kind: WalletKind,
        label: impl Into<String>,
    ) -> Result<VaultWalletSummary, CredentialError> {
        let (address, private_key_hex) = generate_secp256k1_evm_keypair();
        let clean_label = label.into().trim().to_string();
        let final_label = if clean_label.is_empty() {
            kind.title().to_string()
        } else {
            clean_label
        };

        let wallet = StoredWallet {
            id: Uuid::new_v4(),
            kind,
            address,
            label: final_label,
            private_key_hex,
            created_at: Utc::now(),
        };
        let summary = VaultWalletSummary::from(&wallet);
        self.payload.wallets.push(wallet);
        self.persist()?;
        Ok(summary)
    }

    /// Returns safe wallet summaries (NEVER contains private keys).
    pub fn list_wallets(&self) -> Vec<VaultWalletSummary> {
        self.payload
            .wallets
            .iter()
            .map(VaultWalletSummary::from)
            .collect()
    }

    /// Returns the first stored wallet's EIP-55 address for `kind`, if present.
    pub fn wallet_address_for_kind(&self, kind: WalletKind) -> Option<&str> {
        self.payload
            .wallets
            .iter()
            .find(|w| w.kind == kind)
            .map(|w| w.address.as_str())
    }

    /// Returns the first stored wallet's private key hex for `kind` solely for in-memory
    /// signing operations. Never log, serialize, or expose this value across IPC read DTOs.
    pub fn wallet_private_key_for_kind(&self, kind: WalletKind) -> Option<&str> {
        self.payload
            .wallets
            .iter()
            .find(|w| w.kind == kind)
            .map(|w| w.private_key_hex.as_str())
    }

    /// A copy of the first stored wallet's private key hex for `kind`, for one
    /// signing away from the store's lock. The copy is wiped when dropped.
    pub fn wallet_signing_key_for_kind(&self, kind: WalletKind) -> Option<WalletSigningKey> {
        self.wallet_private_key_for_kind(kind)
            .map(|key| WalletSigningKey::new(key.to_string()))
    }

    /// Returns one wallet's `(address, private_key_hex)` by `id` solely for explicit user-confirmed
    /// private key reveal (`reveal_wallet_private_key`, plan row 71). Never log this value.
    pub fn wallet_private_key_by_id(&self, id: Uuid) -> Option<(&str, &str)> {
        self.payload
            .wallets
            .iter()
            .find(|w| w.id == id)
            .map(|w| (w.address.as_str(), w.private_key_hex.as_str()))
    }

    /// Exports stored wallets into a portable, password-encrypted `.cloakvault` file
    /// using the standard OWASP 600,000 PBKDF2-HMAC-SHA512 rounds and atomic owner-only write.
    pub fn export_cloakvault(
        &self,
        passphrase: &str,
        destination: &Path,
    ) -> Result<VaultExportSummary, CredentialError> {
        self.export_cloakvault_with_rounds(
            passphrase,
            destination,
            WalletRecoveryVault::DEFAULT_ROUNDS,
        )
    }

    /// Exports stored wallets into a `.cloakvault` file with an explicit PBKDF2 round count
    /// (enforced within `100_000..=5_000_000`).
    pub fn export_cloakvault_with_rounds(
        &self,
        passphrase: &str,
        destination: &Path,
        rounds: u32,
    ) -> Result<VaultExportSummary, CredentialError> {
        let entries: Vec<VaultEntry> = self
            .payload
            .wallets
            .iter()
            .map(|w| VaultEntry::new(w.kind, w.address.clone(), w.private_key_hex.clone()))
            .collect();
        let sealed = WalletRecoveryVault::seal(&entries, passphrase, rounds, Utc::now())?;
        WalletRecoveryVault::write(&sealed, destination)?;

        let digest = Sha256::digest(&sealed);
        let sha256_prefix = hex::encode(&digest[..8]);
        let count = entries.len();
        let noun = if count == 1 { "wallet" } else { "wallets" };
        Ok(VaultExportSummary {
            path: destination.to_string_lossy().to_string(),
            entry_count: count,
            sha256_prefix,
            summary: format!("Exported {count} encrypted {noun} to {}", destination.display()),
        })
    }

    /// Pure read-only verification and inspection of a `.cloakvault` file without mutating state.
    pub fn inspect_cloakvault(
        source: &Path,
        passphrase: &str,
    ) -> Result<VaultInspectSummary, CredentialError> {
        let data = fs::read(source)?;
        let payload = WalletRecoveryVault::open(&data, passphrase)?;
        let entries = payload
            .entries
            .iter()
            .map(|e| VaultWalletSummary {
                id: Uuid::new_v4(),
                kind: e.kind,
                address: e.address.clone(),
                label: e.kind.title().to_string(),
                created_at: payload.exported_at,
            })
            .collect();
        Ok(VaultInspectSummary {
            version: WalletRecoveryVault::CURRENT_VERSION,
            exported_at: payload.exported_at,
            entries,
        })
    }

    /// Verifies and imports wallets from a `.cloakvault` file, deduplicating by
    /// `(kind, address.to_lowercase())` and persisting encrypted via `SecretStore`.
    pub fn import_cloakvault(
        &mut self,
        source: &Path,
        passphrase: &str,
    ) -> Result<VaultImportSummary, CredentialError> {
        let data = fs::read(source)?;
        let payload = WalletRecoveryVault::open(&data, passphrase)?;

        let mut existing_keys: HashSet<(WalletKind, String)> = self
            .payload
            .wallets
            .iter()
            .map(|w| (w.kind, w.address.to_lowercase()))
            .collect();

        let mut imported_count = 0usize;
        let mut skipped_duplicates = 0usize;

        for entry in &payload.entries {
            let dedup_key = (entry.kind, entry.address.to_lowercase());
            if !existing_keys.insert(dedup_key) {
                skipped_duplicates += 1;
                continue;
            }
            self.payload.wallets.push(StoredWallet {
                id: Uuid::new_v4(),
                kind: entry.kind,
                address: entry.address.clone(),
                label: entry.kind.title().to_string(),
                private_key_hex: entry.private_key_hex.clone(),
                created_at: payload.exported_at,
            });
            imported_count += 1;
        }

        if imported_count > 0 {
            self.persist()?;
        }

        Ok(VaultImportSummary {
            imported_count,
            skipped_duplicates,
            wallets: self.list_wallets(),
        })
    }

    fn persist(&self) -> Result<(), CredentialError> {
        let mut plaintext = serde_json::to_vec(&self.payload)
            .map_err(|e| CredentialError::CorruptedStore(e.to_string()))?;
        let sealed = self
            .secret_store
            .protect(&plaintext, CREDENTIALS_ENTROPY);
        plaintext.zeroize();
        let ciphertext = sealed?;
        storage::write_owner_only_atomically(&self.path, &ciphertext)?;
        Ok(())
    }
}

/// Generates a real secp256k1 EVM keypair, returning `(eip55_address, "0x<64-hex>")`.
pub fn generate_secp256k1_evm_keypair() -> (String, String) {
    let signing_key = SigningKey::random(&mut OsRng);
    let address = derive_eip55_address(&signing_key);
    let mut secret_bytes = signing_key.to_bytes();
    let private_key_hex = format!("0x{}", hex::encode(secret_bytes));
    secret_bytes.zeroize();
    (address, private_key_hex)
}

/// Derives the EIP-55 checksummed Ethereum address from a secp256k1 `SigningKey`.
pub fn derive_eip55_address(signing_key: &SigningKey) -> String {
    let verifying_key = signing_key.verifying_key();
    let encoded = verifying_key.to_encoded_point(false);
    // Uncompressed SEC1 point is 65 bytes: `0x04 || X (32B) || Y (32B)`.
    let pubkey_xy = &encoded.as_bytes()[1..];
    let hash = keccak256(pubkey_xy);
    to_eip55_checksum(&hash[12..32])
}

/// Formats a 20-byte Ethereum address with its exact EIP-55 mixed-case checksum.
pub fn to_eip55_checksum(address_bytes: &[u8]) -> String {
    let lower_hex = hex::encode(address_bytes);
    let checksum_hash = keccak256(lower_hex.as_bytes());
    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (i, ch) in lower_hex.chars().enumerate() {
        if ch.is_ascii_alphabetic() {
            let byte = checksum_hash[i / 2];
            let nibble = if i % 2 == 0 { byte >> 4 } else { byte & 0x0f };
            if nibble >= 8 {
                out.push(ch.to_ascii_uppercase());
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn keccak256(data: &[u8]) -> [u8; 32] {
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
        // Known secp256k1 private key = 1 -> 0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf
        let mut key_bytes = [0u8; 32];
        key_bytes[31] = 1;
        let sk = SigningKey::from_slice(&key_bytes).unwrap();
        assert_eq!(
            derive_eip55_address(&sk),
            "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf"
        );

        // Official EIP-55 test vector
        let raw = hex::decode("5aaeb6053f3e94c9b9a09f33669435e7ef1beaed").unwrap();
        assert_eq!(
            to_eip55_checksum(&raw),
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        );
    }

    #[test]
    fn encrypted_store_persists_keys_redacts_debug_and_roundtrips_cloakvault() {
        let dir = tempfile::tempdir().unwrap();
        let cred_path = dir.path().join("credentials.enc");
        let secret_store = SecretStore::new(dir.path());
        let mut store = EncryptedCredentialStore::open(&cred_path, secret_store).unwrap();

        let near_secret = "near-live-secret-key-xyz987654321";
        let venice_secret = "venice-live-secret-key-abc123456";
        store.set_near_api_key(Some(near_secret.to_string())).unwrap();
        store
            .set_venice_api_key(Some(venice_secret.to_string()))
            .unwrap();

        let w_tempo = store.create_wallet(WalletKind::Tempo, "Primary Tempo").unwrap();
        let w_venice = store.create_wallet(WalletKind::Venice, "Base USDC").unwrap();
        assert!(is_valid_evm_address(&w_tempo.address));
        assert!(is_valid_evm_address(&w_venice.address));
        assert_ne!(w_tempo.address, w_venice.address);

        // Debug output and raw on-disk ciphertext must NEVER contain plaintext keys!
        let dbg_str = format!("{store:?}");
        assert!(!dbg_str.contains(near_secret));
        assert!(!dbg_str.contains(venice_secret));
        let disk_bytes = fs::read(&cred_path).unwrap();
        let disk_lossy = String::from_utf8_lossy(&disk_bytes);
        assert!(!disk_lossy.contains(near_secret));
        assert!(!disk_lossy.contains(venice_secret));

        // Wallet summary JSON never leaks private keys
        let wallets_json = serde_json::to_string(&store.list_wallets()).unwrap();
        assert!(!wallets_json.contains("privateKey"));

        // Reopen from disk and confirm persistence
        let reopened =
            EncryptedCredentialStore::open(&cred_path, SecretStore::new(dir.path())).unwrap();
        assert_eq!(reopened.near_api_key(), Some(near_secret));
        assert_eq!(reopened.venice_api_key(), Some(venice_secret));
        assert_eq!(reopened.list_wallets().len(), 2);

        // Export -> Inspect -> Import (with deduplication!)
        let vault_file = dir.path().join("recovery.cloakvault");
        let passphrase = "vault-recovery-passphrase-2026";
        let exported = reopened
            .export_cloakvault_with_rounds(passphrase, &vault_file, 100_000)
            .unwrap();
        assert_eq!(exported.entry_count, 2);
        assert!(vault_file.exists());

        let inspected =
            EncryptedCredentialStore::inspect_cloakvault(&vault_file, passphrase).unwrap();
        assert_eq!(inspected.version, 1);
        assert_eq!(inspected.entries.len(), 2);

        // Import into a brand new store -> imports 2; second import skips 2 duplicates!
        let dir2 = tempfile::tempdir().unwrap();
        let mut store2 = EncryptedCredentialStore::open(
            dir2.path().join("credentials.enc"),
            SecretStore::new(dir2.path()),
        )
        .unwrap();
        let first_import = store2.import_cloakvault(&vault_file, passphrase).unwrap();
        assert_eq!(first_import.imported_count, 2);
        assert_eq!(first_import.skipped_duplicates, 0);

        let second_import = store2.import_cloakvault(&vault_file, passphrase).unwrap();
        assert_eq!(second_import.imported_count, 0);
        assert_eq!(second_import.skipped_duplicates, 2);
        assert_eq!(second_import.wallets.len(), 2);
    }
}
