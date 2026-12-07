use std::collections::HashSet;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use chrono::{DateTime, SecondsFormat, Utc};
use k256::ecdsa::SigningKey;
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use thiserror::Error;
use zeroize::Zeroize;

use crate::credentials::derive_eip55_address;
use crate::storage;

/// Portable, password-encrypted self-custodial wallet recovery vault (`.cloakvault`).
///
/// Wire format is byte-for-byte interoperable with macOS `WalletRecoveryVault.swift`:
/// - KDF: PBKDF2-HMAC-SHA512 (`600_000` default rounds, allowed `100_000..=5_000_000`)
///   with a fresh 32-byte CSPRNG salt.
/// - AEAD: `ChaCha20Poly1305` (256-bit key, 96-bit nonce, 128-bit Poly1305 tag)
///   stored as Apple CryptoKit `combined` layout: `nonce (12B) || ciphertext || tag (16B)`.
/// - AAD: UTF-8 `"{format}|v{version}|{kdf}|{rounds}|{saltBase64}"`.
pub struct WalletRecoveryVault;

impl WalletRecoveryVault {
    pub const FORMAT_NAME: &'static str = "regents-cloak-wallet-vault";
    pub const CURRENT_VERSION: u32 = 1;
    pub const KDF_NAME: &'static str = "pbkdf2-hmac-sha512";
    pub const DEFAULT_ROUNDS: u32 = 600_000;
    pub const MIN_ROUNDS: u32 = 100_000;
    pub const MAX_ROUNDS: u32 = 5_000_000;
    pub const MINIMUM_PASSPHRASE_LENGTH: usize = 12;
    pub const FILE_EXTENSION: &'static str = "cloakvault";

    /// Encrypts `entries` into a versioned `.cloakvault` JSON envelope.
    pub fn seal(
        entries: &[VaultEntry],
        passphrase: &str,
        rounds: u32,
        exported_at: DateTime<Utc>,
    ) -> Result<Vec<u8>, VaultError> {
        if entries.is_empty() {
            return Err(VaultError::EmptyEntries);
        }
        if passphrase.trim().chars().count() < Self::MINIMUM_PASSPHRASE_LENGTH {
            return Err(VaultError::PassphraseTooShort {
                minimum: Self::MINIMUM_PASSPHRASE_LENGTH,
            });
        }
        if !(Self::MIN_ROUNDS..=Self::MAX_ROUNDS).contains(&rounds) {
            return Err(VaultError::InvalidEnvelope(
                "KDF rounds out of allowed range".to_string(),
            ));
        }
        validate_entries(entries)?;

        let mut salt = [0u8; 32];
        OsRng.fill_bytes(&mut salt);
        let salt_base64 = BASE64.encode(salt);

        let mut key = derive_key(passphrase, &salt, rounds);
        let aad = additional_authenticated_data(
            Self::FORMAT_NAME,
            Self::CURRENT_VERSION,
            Self::KDF_NAME,
            rounds,
            &salt_base64,
        );

        let payload = WirePayload {
            exported_at: exported_at.to_rfc3339_opts(SecondsFormat::Secs, true),
            entries: entries.to_vec(),
        };
        let mut plaintext = serde_json::to_vec(&payload)
            .map_err(|_| VaultError::InvalidEntry("Could not encode wallet payload.".to_string()))?;

        let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| VaultError::KdfFailed)?;
        key.zeroize();

        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let encrypted = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: &plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::KdfFailed);
        plaintext.zeroize();
        let ciphertext_and_tag = encrypted?;

        // CryptoKit `ChaChaPoly.SealedBox.combined` layout: nonce (12) || ciphertext || tag (16).
        let mut combined = Vec::with_capacity(12 + ciphertext_and_tag.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ciphertext_and_tag);

        let envelope = VaultEnvelope {
            ciphertext_base64: BASE64.encode(&combined),
            format: Self::FORMAT_NAME.to_string(),
            kdf: Self::KDF_NAME.to_string(),
            rounds,
            salt_base64,
            version: Self::CURRENT_VERSION,
        };
        serde_json::to_vec_pretty(&envelope)
            .map_err(|_| VaultError::InvalidEnvelope("Could not encode vault envelope.".to_string()))
    }

    /// Decrypts and authenticates a `.cloakvault` JSON envelope using `passphrase`.
    pub fn open(data: &[u8], passphrase: &str) -> Result<VaultPayload, VaultError> {
        let envelope: VaultEnvelope = serde_json::from_slice(data).map_err(|_| {
            VaultError::InvalidEnvelope("File is not a valid Cloak wallet backup.".to_string())
        })?;
        if envelope.format != Self::FORMAT_NAME {
            return Err(VaultError::InvalidEnvelope(format!(
                "Unrecognized backup format '{}'.",
                envelope.format
            )));
        }
        if envelope.version != Self::CURRENT_VERSION {
            return Err(VaultError::InvalidEnvelope(format!(
                "Unsupported backup version {}.",
                envelope.version
            )));
        }
        if envelope.kdf != Self::KDF_NAME {
            return Err(VaultError::InvalidEnvelope(format!(
                "Unsupported KDF '{}'.",
                envelope.kdf
            )));
        }
        if !(Self::MIN_ROUNDS..=Self::MAX_ROUNDS).contains(&envelope.rounds) {
            return Err(VaultError::InvalidEnvelope(
                "Invalid KDF iteration count.".to_string(),
            ));
        }
        let salt = BASE64
            .decode(&envelope.salt_base64)
            .map_err(|_| VaultError::InvalidEnvelope("Invalid salt.".to_string()))?;
        if salt.len() != 32 {
            return Err(VaultError::InvalidEnvelope("Invalid salt.".to_string()));
        }
        let combined = BASE64
            .decode(&envelope.ciphertext_base64)
            .map_err(|_| VaultError::InvalidEnvelope("Corrupted ciphertext.".to_string()))?;
        // 12-byte nonce + 16-byte Poly1305 tag minimum.
        if combined.len() < 28 {
            return Err(VaultError::InvalidEnvelope(
                "Corrupted ciphertext.".to_string(),
            ));
        }

        let mut key = derive_key(passphrase, &salt, envelope.rounds);
        let aad = additional_authenticated_data(
            &envelope.format,
            envelope.version,
            &envelope.kdf,
            envelope.rounds,
            &envelope.salt_base64,
        );

        let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| VaultError::KdfFailed)?;
        key.zeroize();

        let nonce = Nonce::from_slice(&combined[..12]);
        let mut plaintext = cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &combined[12..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::AuthenticationFailed)?;

        let decoded: Result<VaultPayload, _> = serde_json::from_slice(&plaintext);
        plaintext.zeroize();
        let payload = decoded.map_err(|_| {
            VaultError::InvalidEnvelope("Decrypted payload format was unreadable.".to_string())
        })?;
        if payload.entries.is_empty() {
            return Err(VaultError::EmptyEntries);
        }
        validate_entries(&payload.entries)?;
        Ok(payload)
    }

    /// Writes sealed `.cloakvault` bytes atomically with owner-only permissions.
    pub fn write(data: &[u8], path: &Path) -> std::io::Result<()> {
        storage::write_owner_only_atomically(path, data)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WalletKind {
    Venice,
    Tempo,
    Arc,
    Surplus,
}

impl WalletKind {
    pub const ALL: [Self; 4] = [Self::Venice, Self::Tempo, Self::Arc, Self::Surplus];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Venice => "Venice Base Wallet",
            Self::Tempo => "Boundless Tempo Wallet",
            Self::Arc => "Arc Mainnet Wallet",
            Self::Surplus => "Surplus Base Wallet",
        }
    }

    pub const fn network_label(self) -> &'static str {
        match self {
            Self::Venice => "Base (chainID 8453 · USDC)",
            Self::Tempo => "Tempo (chainID 4217 · USDC.e)",
            Self::Arc => "Arc Mainnet (chainID 5042 · USDC)",
            Self::Surplus => "Base (chainID 8453 · USDC · Isolated)",
        }
    }

    pub const fn chain_id(self) -> u64 {
        match self {
            Self::Venice | Self::Surplus => 8453,
            Self::Tempo => 4217,
            Self::Arc => 5042,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEntry {
    pub address: String,
    #[serde(rename = "chainID")]
    pub chain_id: u64,
    pub kind: WalletKind,
    /// Lowercase `0x`-prefixed 32-byte private key hex.
    pub private_key_hex: String,
}

impl VaultEntry {
    pub fn new(kind: WalletKind, address: impl Into<String>, private_key_hex: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            chain_id: kind.chain_id(),
            kind,
            private_key_hex: private_key_hex.into(),
        }
    }

    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        let trimmed = self
            .private_key_hex
            .strip_prefix("0x")
            .or_else(|| self.private_key_hex.strip_prefix("0X"))
            .unwrap_or(&self.private_key_hex);
        if trimmed.len() != 64 {
            return None;
        }
        let decoded = hex::decode(trimmed).ok()?;
        let arr: [u8; 32] = decoded.try_into().ok()?;
        Some(arr)
    }
}

impl Drop for VaultEntry {
    fn drop(&mut self) {
        self.private_key_hex.zeroize();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultPayload {
    pub exported_at: DateTime<Utc>,
    pub entries: Vec<VaultEntry>,
}

/// Wire encoding matching Swift `JSONEncoder` `.iso8601` + `.sortedKeys`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePayload {
    entries: Vec<VaultEntry>,
    exported_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEnvelope {
    pub ciphertext_base64: String,
    pub format: String,
    pub kdf: String,
    pub rounds: u32,
    pub salt_base64: String,
    pub version: u32,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VaultError {
    #[error("No wallets are available to export.")]
    EmptyEntries,
    #[error("Use a recovery passphrase of at least {minimum} characters.")]
    PassphraseTooShort { minimum: usize },
    #[error("Invalid wallet entry: {0}")]
    InvalidEntry(String),
    #[error("Could not derive encryption key from passphrase.")]
    KdfFailed,
    #[error("Backup file is invalid or unsupported: {0}")]
    InvalidEnvelope(String),
    #[error("Wrong passphrase or backup file was tampered with.")]
    AuthenticationFailed,
}

pub fn is_valid_evm_address(address: &str) -> bool {
    let Some(hex_part) = address.strip_prefix("0x") else {
        return false;
    };
    hex_part.len() == 40 && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Derives the canonical EIP-55 checksummed Ethereum address from a 32-byte
/// secp256k1 private key (`0 < k < n`), returning `None` for out-of-range scalars.
pub fn derive_evm_address_from_key(private_key: &[u8; 32]) -> Option<String> {
    let signing_key = SigningKey::from_slice(private_key).ok()?;
    Some(derive_eip55_address(&signing_key))
}

fn validate_entries(entries: &[VaultEntry]) -> Result<(), VaultError> {
    let mut seen = HashSet::new();
    for entry in entries {
        if !seen.insert(entry.kind) {
            return Err(VaultError::InvalidEntry(format!(
                "Duplicate {} entry in backup.",
                entry.kind.title()
            )));
        }
        if entry.chain_id != entry.kind.chain_id() {
            return Err(VaultError::InvalidEntry(format!(
                "{} chain ID mismatch.",
                entry.kind.title()
            )));
        }
        if !is_valid_evm_address(&entry.address) {
            return Err(VaultError::InvalidEntry(format!(
                "{} has an invalid EVM address.",
                entry.kind.title()
            )));
        }
        let mut bytes = match entry.key_bytes() {
            Some(bytes) if bytes.iter().any(|&b| b != 0) => bytes,
            _ => {
                return Err(VaultError::InvalidEntry(format!(
                    "{} key must be a non-zero 32-byte key.",
                    entry.kind.title()
                )));
            }
        };
        let derived = derive_evm_address_from_key(&bytes);
        bytes.zeroize();
        let Some(derived) = derived else {
            return Err(VaultError::InvalidEntry(format!(
                "{} private key is outside the secp256k1 scalar range.",
                entry.kind.title()
            )));
        };
        if !derived.eq_ignore_ascii_case(&entry.address) {
            return Err(VaultError::InvalidEntry(format!(
                "{} private key does not match address {} (derived {derived}).",
                entry.kind.title(),
                entry.address
            )));
        }
    }
    Ok(())
}

/// Exact versioned AAD matching `WalletRecoveryVault.swift`:
/// `"{format}|v{version}|{kdf}|{rounds}|{saltBase64}"`
pub fn additional_authenticated_data(
    format: &str,
    version: u32,
    kdf: &str,
    rounds: u32,
    salt_base64: &str,
) -> String {
    format!("{format}|v{version}|{kdf}|{rounds}|{salt_base64}")
}

fn derive_key(passphrase: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut derived = [0u8; 32];
    pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), salt, rounds, &mut derived);
    derived
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_for_key(kind: WalletKind, private_key_hex: &str) -> VaultEntry {
        let trimmed = private_key_hex.strip_prefix("0x").unwrap_or(private_key_hex);
        let bytes: [u8; 32] = hex::decode(trimmed).unwrap().try_into().unwrap();
        let addr = derive_evm_address_from_key(&bytes).unwrap();
        VaultEntry::new(kind, addr, private_key_hex)
    }

    fn sample_entries() -> Vec<VaultEntry> {
        vec![
            entry_for_key(
                WalletKind::Venice,
                "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            entry_for_key(
                WalletKind::Tempo,
                "0xfedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
            ),
            entry_for_key(
                WalletKind::Arc,
                "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
        ]
    }

    #[test]
    fn seal_and_open_roundtrip_and_aad_matches_swift() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let entries = sample_entries();
        let passphrase = "correct-horse-battery-staple";

        // Use MIN_ROUNDS (100_000) in unit tests for fast CI; default constant stays 600_000.
        assert_eq!(WalletRecoveryVault::DEFAULT_ROUNDS, 600_000);
        let sealed = WalletRecoveryVault::seal(&entries, passphrase, 100_000, now).unwrap();

        let env: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        assert_eq!(env.format, "regents-cloak-wallet-vault");
        assert_eq!(env.version, 1);
        assert_eq!(env.kdf, "pbkdf2-hmac-sha512");
        assert_eq!(env.rounds, 100_000);

        let aad = additional_authenticated_data(
            &env.format,
            env.version,
            &env.kdf,
            env.rounds,
            &env.salt_base64,
        );
        assert_eq!(
            aad,
            format!(
                "regents-cloak-wallet-vault|v1|pbkdf2-hmac-sha512|100000|{}",
                env.salt_base64
            )
        );

        let opened = WalletRecoveryVault::open(&sealed, passphrase).unwrap();
        assert_eq!(opened.exported_at, now);
        assert_eq!(opened.entries, entries);
    }

    #[test]
    fn wrong_passphrase_and_tampering_rejected() {
        let now = Utc::now();
        let entries = sample_entries();
        let sealed = WalletRecoveryVault::seal(&entries, "strong-passphrase-1234", 100_000, now).unwrap();

        // Wrong passphrase -> AuthenticationFailed
        assert_eq!(
            WalletRecoveryVault::open(&sealed, "wrong-passphrase-1234"),
            Err(VaultError::AuthenticationFailed)
        );

        // Tampering ciphertext flips Poly1305 tag -> AuthenticationFailed
        let mut env: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        let mut raw = BASE64.decode(&env.ciphertext_base64).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        env.ciphertext_base64 = BASE64.encode(&raw);
        let tampered = serde_json::to_vec(&env).unwrap();
        assert_eq!(
            WalletRecoveryVault::open(&tampered, "strong-passphrase-1234"),
            Err(VaultError::AuthenticationFailed)
        );

        // Tampering rounds in envelope breaks AAD binding -> AuthenticationFailed
        let mut env2: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        env2.rounds = 100_001;
        let downgraded = serde_json::to_vec(&env2).unwrap();
        assert_eq!(
            WalletRecoveryVault::open(&downgraded, "strong-passphrase-1234"),
            Err(VaultError::AuthenticationFailed)
        );
    }

    #[test]
    fn rejects_short_passphrase_empty_entries_and_zero_keys() {
        let now = Utc::now();
        assert_eq!(
            WalletRecoveryVault::seal(&[], "long-enough-passphrase", 100_000, now),
            Err(VaultError::EmptyEntries)
        );
        assert_eq!(
            WalletRecoveryVault::seal(&sample_entries(), "too-short", 100_000, now),
            Err(VaultError::PassphraseTooShort { minimum: 12 })
        );
        let zero_entry = vec![VaultEntry::new(
            WalletKind::Arc,
            "0x3333333333333333333333333333333333333333",
            "0x0000000000000000000000000000000000000000000000000000000000000000",
        )];
        assert!(matches!(
            WalletRecoveryVault::seal(&zero_entry, "long-enough-passphrase", 100_000, now),
            Err(VaultError::InvalidEntry(_))
        ));
    }

    #[test]
    fn rejects_mismatched_address_and_out_of_range_secp256k1_scalar() {
        let now = Utc::now();
        // Valid secp256k1 key = 1 derives 0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf, NOT 0x1111...
        let mismatched = vec![VaultEntry::new(
            WalletKind::Venice,
            "0x1111111111111111111111111111111111111111",
            "0x0000000000000000000000000000000000000000000000000000000000000001",
        )];
        let err = WalletRecoveryVault::seal(&mismatched, "long-enough-passphrase", 100_000, now)
            .unwrap_err();
        assert!(
            matches!(err, VaultError::InvalidEntry(ref msg) if msg.contains("does not match address")),
            "unexpected error: {err:?}"
        );

        // secp256k1 curve order n is outside the valid private key scalar range (0 < k < n).
        let out_of_range = vec![VaultEntry::new(
            WalletKind::Arc,
            "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf",
            "0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141",
        )];
        let err = WalletRecoveryVault::seal(&out_of_range, "long-enough-passphrase", 100_000, now)
            .unwrap_err();
        assert!(
            matches!(err, VaultError::InvalidEntry(ref msg) if msg.contains("secp256k1 scalar range")),
            "unexpected error: {err:?}"
        );
    }
}
