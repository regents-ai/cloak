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

/// Portable, password-encrypted self-custodial wallet recovery vault (`.cloakvault`),
/// byte-for-byte interoperable with macOS `WalletRecoveryVault.swift`.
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
    pub fn seal(entries: &[VaultEntry], passphrase: &str, rounds: u32, exported_at: DateTime<Utc>) -> Result<Vec<u8>, VaultError> {
        if entries.is_empty() { return Err(VaultError::EmptyEntries); }
        if passphrase.trim().chars().count() < Self::MINIMUM_PASSPHRASE_LENGTH {
            return Err(VaultError::PassphraseTooShort { minimum: Self::MINIMUM_PASSPHRASE_LENGTH });
        }
        if !(Self::MIN_ROUNDS..=Self::MAX_ROUNDS).contains(&rounds) {
            return Err(VaultError::InvalidEnvelope("KDF rounds out of allowed range".into()));
        }
        validate_entries(entries)?;

        let (mut salt, mut nonce_bytes) = ([0u8; 32], [0u8; 12]);
        OsRng.fill_bytes(&mut salt);
        OsRng.fill_bytes(&mut nonce_bytes);
        let salt_base64 = BASE64.encode(salt);
        let aad = additional_authenticated_data(Self::FORMAT_NAME, Self::CURRENT_VERSION, Self::KDF_NAME, rounds, &salt_base64);

        let mut plaintext = serde_json::to_vec(&WirePayload {
            exported_at: exported_at.to_rfc3339_opts(SecondsFormat::Secs, true),
            entries: entries.to_vec(),
        })
        .map_err(|_| VaultError::InvalidEntry("Could not encode wallet payload.".into()))?;

        let cipher = derive_cipher(passphrase, &salt, rounds)?;
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: &plaintext, aad: aad.as_bytes() })
            .map_err(|_| VaultError::KdfFailed);
        plaintext.zeroize();
        let ct_and_tag = encrypted?;

        let mut combined = Vec::with_capacity(12 + ct_and_tag.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ct_and_tag);

        serde_json::to_vec_pretty(&VaultEnvelope {
            ciphertext_base64: BASE64.encode(&combined),
            format: Self::FORMAT_NAME.into(),
            kdf: Self::KDF_NAME.into(),
            rounds,
            salt_base64,
            version: Self::CURRENT_VERSION,
        })
        .map_err(|_| VaultError::InvalidEnvelope("Could not encode vault envelope.".into()))
    }

    /// Decrypts and authenticates a `.cloakvault` JSON envelope using `passphrase`.
    pub fn open(data: &[u8], passphrase: &str) -> Result<VaultPayload, VaultError> {
        let env: VaultEnvelope = serde_json::from_slice(data)
            .map_err(|_| VaultError::InvalidEnvelope("File is not a valid Cloak wallet backup.".into()))?;
        if env.format != Self::FORMAT_NAME {
            return Err(VaultError::InvalidEnvelope(format!("Unrecognized backup format '{}'.", env.format)));
        }
        if env.version != Self::CURRENT_VERSION {
            return Err(VaultError::InvalidEnvelope(format!("Unsupported backup version {}.", env.version)));
        }
        if env.kdf != Self::KDF_NAME {
            return Err(VaultError::InvalidEnvelope(format!("Unsupported KDF '{}'.", env.kdf)));
        }
        if !(Self::MIN_ROUNDS..=Self::MAX_ROUNDS).contains(&env.rounds) {
            return Err(VaultError::InvalidEnvelope("Invalid KDF iteration count.".into()));
        }
        let salt = BASE64.decode(&env.salt_base64).ok().filter(|s| s.len() == 32)
            .ok_or_else(|| VaultError::InvalidEnvelope("Invalid salt.".into()))?;
        let combined = BASE64.decode(&env.ciphertext_base64).ok().filter(|c| c.len() >= 28)
            .ok_or_else(|| VaultError::InvalidEnvelope("Corrupted ciphertext.".into()))?;

        let aad = additional_authenticated_data(&env.format, env.version, &env.kdf, env.rounds, &env.salt_base64);
        let cipher = derive_cipher(passphrase, &salt, env.rounds)?;
        let mut plaintext = cipher
            .decrypt(Nonce::from_slice(&combined[..12]), Payload { msg: &combined[12..], aad: aad.as_bytes() })
            .map_err(|_| VaultError::AuthenticationFailed)?;
        let decoded = serde_json::from_slice::<VaultPayload>(&plaintext);
        plaintext.zeroize();
        let payload = decoded.map_err(|_| VaultError::InvalidEnvelope("Decrypted payload format was unreadable.".into()))?;
        if payload.entries.is_empty() {
            return Err(VaultError::EmptyEntries);
        }
        validate_entries(&payload.entries)?;
        Ok(payload)
    }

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
    OpenGradient,
    Taskmarket,
}

impl WalletKind {
    pub const ALL: [Self; 6] = [Self::Venice, Self::Tempo, Self::Arc, Self::Surplus, Self::OpenGradient, Self::Taskmarket];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Venice => "Venice Base Wallet",
            Self::Tempo => "Boundless Tempo Wallet",
            Self::Arc => "Arc Mainnet Wallet",
            Self::Surplus => "Surplus Base Wallet",
            Self::OpenGradient => "OpenGradient Base Wallet",
            Self::Taskmarket => "Taskmarket Wallet",
        }
    }

    pub const fn network_label(self) -> &'static str {
        match self {
            Self::Venice => "Base (chainID 8453 · USDC)",
            Self::Tempo => "Tempo (chainID 4217 · USDC.e)",
            Self::Arc => "Arc Mainnet (chainID 5042 · USDC)",
            Self::Surplus => "Base (chainID 8453 · USDC · Isolated)",
            Self::OpenGradient => "Base (chainID 8453 · $OPG · Isolated)",
            Self::Taskmarket => "Base / Tempo (USDC / OUSD)",
        }
    }

    pub const fn chain_id(self) -> u64 {
        match self {
            Self::Venice | Self::Surplus | Self::OpenGradient | Self::Taskmarket => 8453,
            Self::Tempo => 4217,
            Self::Arc => 5042,
        }
    }

    pub const fn accepts_chain_id(self, cid: u64) -> bool {
        match self {
            Self::Taskmarket => matches!(cid, 8453 | 84532 | 4217 | 42431),
            _ => cid == self.chain_id(),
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
    pub private_key_hex: String,
}

impl VaultEntry {
    pub fn new(kind: WalletKind, address: impl Into<String>, private_key_hex: impl Into<String>) -> Self {
        Self { address: address.into(), chain_id: kind.chain_id(), kind, private_key_hex: private_key_hex.into() }
    }

    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        let trimmed = self.private_key_hex.strip_prefix("0x").or_else(|| self.private_key_hex.strip_prefix("0X")).unwrap_or(&self.private_key_hex);
        (trimmed.len() == 64).then(|| hex::decode(trimmed).ok()?.try_into().ok()).flatten()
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
    address.strip_prefix("0x").is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn derive_evm_address_from_key(private_key: &[u8; 32]) -> Option<String> {
    Some(derive_eip55_address(&SigningKey::from_slice(private_key).ok()?))
}

fn validate_entries(entries: &[VaultEntry]) -> Result<(), VaultError> {
    let mut seen = HashSet::new();
    for e in entries {
        let title = e.kind.title();
        if !seen.insert((e.kind, e.address.to_ascii_lowercase())) {
            return Err(VaultError::InvalidEntry(format!("Duplicate {title} entry for {} in backup.", e.address)));
        }
        if !e.kind.accepts_chain_id(e.chain_id) { return Err(VaultError::InvalidEntry(format!("{title} chain ID mismatch."))); }
        if !is_valid_evm_address(&e.address) { return Err(VaultError::InvalidEntry(format!("{title} has an invalid EVM address."))); }
        let mut bytes = e.key_bytes().filter(|b| b.iter().any(|&x| x != 0))
            .ok_or_else(|| VaultError::InvalidEntry(format!("{title} key must be a non-zero 32-byte key.")))?;
        let derived = derive_evm_address_from_key(&bytes);
        bytes.zeroize();
        let derived = derived.ok_or_else(|| VaultError::InvalidEntry(format!("{title} private key is outside the secp256k1 scalar range.")))?;
        if !derived.eq_ignore_ascii_case(&e.address) {
            return Err(VaultError::InvalidEntry(format!("{title} private key does not match address {} (derived {derived}).", e.address)));
        }
    }
    Ok(())
}

/// Exact versioned AAD matching `WalletRecoveryVault.swift`: `"{format}|v{version}|{kdf}|{rounds}|{saltBase64}"`.
pub fn additional_authenticated_data(format: &str, version: u32, kdf: &str, rounds: u32, salt_base64: &str) -> String {
    format!("{format}|v{version}|{kdf}|{rounds}|{salt_base64}")
}

fn derive_cipher(passphrase: &str, salt: &[u8], rounds: u32) -> Result<ChaCha20Poly1305, VaultError> {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), salt, rounds, &mut key);
    let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| VaultError::KdfFailed);
    key.zeroize();
    cipher
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_for_key(kind: WalletKind, pk: &str) -> VaultEntry {
        let bytes: [u8; 32] = hex::decode(pk.strip_prefix("0x").unwrap_or(pk)).unwrap().try_into().unwrap();
        VaultEntry::new(kind, derive_evm_address_from_key(&bytes).unwrap(), pk)
    }

    fn sample_entries() -> Vec<VaultEntry> {
        vec![
            entry_for_key(WalletKind::Venice, "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
            entry_for_key(WalletKind::Tempo, "0xfedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"),
            entry_for_key(WalletKind::Arc, "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ]
    }

    #[test]
    fn seal_and_open_roundtrip_and_aad_matches_swift() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T18:00:00Z").unwrap().with_timezone(&Utc);
        let entries = sample_entries();
        let pass = "correct-horse-battery-staple";
        assert_eq!(WalletRecoveryVault::DEFAULT_ROUNDS, 600_000);
        let sealed = WalletRecoveryVault::seal(&entries, pass, 100_000, now).unwrap();
        let env: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        assert_eq!((env.format.as_str(), env.version, env.kdf.as_str(), env.rounds), ("regents-cloak-wallet-vault", 1, "pbkdf2-hmac-sha512", 100_000));
        assert_eq!(
            additional_authenticated_data(&env.format, env.version, &env.kdf, env.rounds, &env.salt_base64),
            format!("regents-cloak-wallet-vault|v1|pbkdf2-hmac-sha512|100000|{}", env.salt_base64)
        );
        let opened = WalletRecoveryVault::open(&sealed, pass).unwrap();
        assert_eq!((opened.exported_at, opened.entries), (now, entries));
    }

    #[test]
    fn wrong_passphrase_and_tampering_rejected() {
        let sealed = WalletRecoveryVault::seal(&sample_entries(), "strong-passphrase-1234", 100_000, Utc::now()).unwrap();
        assert_eq!(WalletRecoveryVault::open(&sealed, "wrong-passphrase-1234"), Err(VaultError::AuthenticationFailed));

        let mut env: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        let mut raw = BASE64.decode(&env.ciphertext_base64).unwrap();
        *raw.last_mut().unwrap() ^= 0x01;
        env.ciphertext_base64 = BASE64.encode(&raw);
        assert_eq!(WalletRecoveryVault::open(&serde_json::to_vec(&env).unwrap(), "strong-passphrase-1234"), Err(VaultError::AuthenticationFailed));

        let mut env2: VaultEnvelope = serde_json::from_slice(&sealed).unwrap();
        env2.rounds = 100_001;
        assert_eq!(WalletRecoveryVault::open(&serde_json::to_vec(&env2).unwrap(), "strong-passphrase-1234"), Err(VaultError::AuthenticationFailed));
    }

    #[test]
    fn rejects_short_passphrase_empty_entries_and_zero_keys() {
        let now = Utc::now();
        assert_eq!(WalletRecoveryVault::seal(&[], "long-enough-passphrase", 100_000, now), Err(VaultError::EmptyEntries));
        assert_eq!(WalletRecoveryVault::seal(&sample_entries(), "too-short", 100_000, now), Err(VaultError::PassphraseTooShort { minimum: 12 }));
        let zero = [VaultEntry::new(WalletKind::Arc, "0x3333333333333333333333333333333333333333", "0x0000000000000000000000000000000000000000000000000000000000000000")];
        assert!(matches!(WalletRecoveryVault::seal(&zero, "long-enough-passphrase", 100_000, now), Err(VaultError::InvalidEntry(_))));
    }

    #[test]
    fn rejects_mismatched_address_and_out_of_range_secp256k1_scalar() {
        let now = Utc::now();
        let mismatched = [VaultEntry::new(WalletKind::Venice, "0x1111111111111111111111111111111111111111", "0x0000000000000000000000000000000000000000000000000000000000000001")];
        assert!(matches!(WalletRecoveryVault::seal(&mismatched, "long-enough-passphrase", 100_000, now), Err(VaultError::InvalidEntry(m)) if m.contains("does not match address")));
        let oor = [VaultEntry::new(WalletKind::Arc, "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf", "0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141")];
        assert!(matches!(WalletRecoveryVault::seal(&oor, "long-enough-passphrase", 100_000, now), Err(VaultError::InvalidEntry(m)) if m.contains("secp256k1 scalar range")));
        // WL7 + A3: allow multiple distinct wallets of same kind AND Taskmarket wallet across chains
        let mut tm = entry_for_key(WalletKind::Taskmarket, "0xcccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc");
        tm.chain_id = 84532;
        let mut multi = vec![
            entry_for_key(WalletKind::Venice, "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
            entry_for_key(WalletKind::Venice, "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            tm,
        ];
        let sealed = WalletRecoveryVault::seal(&multi, "long-enough-passphrase", 100_000, now).unwrap();
        assert_eq!(WalletRecoveryVault::open(&sealed, "long-enough-passphrase").unwrap().entries.len(), 3);
        multi.push(multi[0].clone());
        assert!(matches!(WalletRecoveryVault::seal(&multi, "long-enough-passphrase", 100_000, now), Err(VaultError::InvalidEntry(m)) if m.contains("Duplicate")));
    }
}
