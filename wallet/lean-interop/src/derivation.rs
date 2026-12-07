//! Byte-exact **ERC-8499 (Hash-Based Key Derivation from BIP-39)** plus versioned
//! `DerivationProfile` and stateful pre-sign reservation guards.
//!
//! Reference: `ethereum/ERCs/ERCS/erc-8499.md` (created 2026-11-13):
//! - `S = BIP39-Seed(M, P)` (64 bytes via PBKDF2-HMAC-SHA512, 2048 iterations)
//! - `R = HKDF-Extract(salt = ascii("HBKD/v1"), IKM = S)` using HMAC-SHA512
//! - `seed = HKDF-Expand(R, purpose || be32(account) || be16(L) || len8(name) || name || tail, L)`
//!   - `purpose = 0x01`: stateless key (`tail = ""`)
//!   - `purpose = 0x02`: stateful key (`tail = context(32B) || instance(32B)`)
//!   - `purpose = 0x03`: application secret (`tail = ""`)
//! - Never passes through BIP-32 or any elliptic-curve operation.

use std::collections::BTreeMap;

use alloy::signers::local::coins_bip39::{English, Mnemonic};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use zeroize::Zeroizing;

use crate::InteropError;

type HmacSha512 = Hmac<Sha512>;

/// ERC-8499 fixed HKDF-Extract salt.
pub const ERC8499_SALT: &[u8] = b"HBKD/v1";

/// ERC-8499 purpose bytes.
pub const PURPOSE_STATELESS_KEY: u8 = 0x01;
pub const PURPOSE_STATEFUL_KEY: u8 = 0x02;
pub const PURPOSE_APP_SECRET: u8 = 0x03;

/// ERC-8499 minimum and maximum derived lengths (`32 <= L <= 16320`).
pub const MIN_DERIVED_LEN: u16 = 32;
pub const MAX_DERIVED_LEN: u16 = 16_320;

/// Built-in stateless SLH-DSA key types defined directly by ERC-8499 (no `/` prefix).
pub const ERC8499_SLH_DSA_KEY_TYPES: &[(&str, u16)] = &[
    ("SLH-DSA-SHA2-128s", 48),
    ("SLH-DSA-SHA2-128f", 48),
    ("SLH-DSA-SHAKE-128s", 48),
    ("SLH-DSA-SHAKE-128f", 48),
    ("SLH-DSA-SHA2-192s", 72),
    ("SLH-DSA-SHA2-192f", 72),
    ("SLH-DSA-SHAKE-192s", 72),
    ("SLH-DSA-SHAKE-192f", 72),
    ("SLH-DSA-SHA2-256s", 96),
    ("SLH-DSA-SHA2-256f", 96),
    ("SLH-DSA-SHAKE-256s", 96),
    ("SLH-DSA-SHAKE-256f", 96),
];

/// Versioned derivation policy pinned alongside every PQ account so backup restoration
/// never silently shifts across incompatible key types or parameter sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivationProfile {
    pub derivation_profile_id: String,
    pub key_type: String,
    pub seed_length_bytes: u16,
    pub algorithm_param_set: String,
    pub requires_stateful_reservation: bool,
    pub migration_policy: String,
}

impl DerivationProfile {
    /// Primary Cloak ERC-8499 profile for stateless `leanSPHINCS` under `leanVM`.
    /// Uses an explicit `<definer>/` prefix per ERC-8499 because `leanSPHINCS` is not a
    /// bare FIPS-205 `SLH-DSA-*` name.
    pub fn erc8499_leansphincs_primary() -> Self {
        Self {
            derivation_profile_id: "erc8499-bip39-hash-v1".to_string(),
            key_type: "regents.sh/leanSPHINCS-leanvm-v0".to_string(),
            seed_length_bytes: 48,
            algorithm_param_set: "eip-8288/leanSPHINCS-leanvm-v0".to_string(),
            requires_stateful_reservation: false,
            migration_policy:
                "Immutable per profile; parameter upgrades allocate a new ERC-8499 key_type string and retain prior key types during restore scan."
                    .to_string(),
        }
    }

    /// Standard ERC-8499 FIPS 205 `SLH-DSA-SHA2-128s` profile (also used for root fingerprint).
    pub fn erc8499_slh_dsa_sha2_128s() -> Self {
        Self {
            derivation_profile_id: "erc8499-bip39-hash-v1".to_string(),
            key_type: "SLH-DSA-SHA2-128s".to_string(),
            seed_length_bytes: 48,
            algorithm_param_set: "FIPS-205/SLH-DSA-SHA2-128s".to_string(),
            requires_stateful_reservation: false,
            migration_policy: "Normative ERC-8499 core key type.".to_string(),
        }
    }

    /// Experimental stateful/few-time test profile (e.g., JARDÍN / XMSS lifecycle testing).
    /// MUST use ERC-8499 purpose `0x02` and atomic pre-sign reservation.
    pub fn erc8499_stateful_few_time_test() -> Self {
        Self {
            derivation_profile_id: "erc8499-bip39-hash-v1-stateful".to_string(),
            key_type: "regents.sh/fewtime-test-v0".to_string(),
            seed_length_bytes: 64,
            algorithm_param_set: "jardin-fewtime-test-v0".to_string(),
            requires_stateful_reservation: true,
            migration_policy:
                "Stateful instances are never restored across devices via stateless 0x01; rotation generates a fresh 32-byte random instance."
                    .to_string(),
        }
    }
}

/// Zeroized 64-byte ERC-8499 root secret `R`.
pub struct Erc8499Root {
    prk: Zeroizing<[u8; 64]>,
}

impl Erc8499Root {
    /// Derives `R = HKDF-Extract("HBKD/v1", BIP39-Seed(M, P))` with strict English
    /// wordlist and BIP-39 checksum enforcement.
    pub fn from_bip39(phrase: &str, passphrase: &str) -> Result<Self, InteropError> {
        let normalized = normalize_bip39_phrase(phrase)?;
        let mnemonic = Mnemonic::<English>::new_from_phrase(&normalized)
            .map_err(|e| InteropError::InvalidMnemonic(e.to_string()))?;
        let pass = if passphrase.is_empty() {
            None
        } else {
            Some(passphrase)
        };
        let seed = Zeroizing::new(
            mnemonic
                .to_seed(pass)
                .map_err(|e| InteropError::InvalidMnemonic(e.to_string()))?,
        );
        Ok(Self::from_bip39_seed(seed.as_ref()))
    }

    /// Derives `R` directly from a precomputed 64-byte BIP-39 seed (useful for test vectors).
    pub fn from_bip39_seed(bip39_seed: &[u8]) -> Self {
        let prk = hkdf_extract_sha512(ERC8499_SALT, bip39_seed);
        Self { prk }
    }

    /// Exposes the 64-byte root PRK strictly for deterministic ERC-8499 vector testing.
    #[cfg(test)]
    pub fn raw_root_for_test(&self) -> &[u8; 64] {
        &self.prk
    }

    /// Derives a stateless key seed (`purpose = 0x01`) per ERC-8499.
    pub fn derive_stateless_seed(
        &self,
        account: u32,
        key_type: &str,
        len: u16,
    ) -> Result<Zeroizing<Vec<u8>>, InteropError> {
        validate_key_type(key_type, false, len)?;
        let info = build_info(PURPOSE_STATELESS_KEY, account, len, key_type, None)?;
        hkdf_expand_sha512(&self.prk, &info, len)
    }

    /// Derives a stateful key seed (`purpose = 0x02`) per ERC-8499, binding both
    /// 32-byte `context` and 32-byte random `instance`. Refuses bare `SLH-DSA-*` names.
    pub fn derive_stateful_seed(
        &self,
        account: u32,
        key_type: &str,
        len: u16,
        context: &[u8; 32],
        instance: &[u8; 32],
    ) -> Result<Zeroizing<Vec<u8>>, InteropError> {
        validate_key_type(key_type, true, len)?;
        let mut tail = [0u8; 64];
        tail[..32].copy_from_slice(context);
        tail[32..].copy_from_slice(instance);
        let info = build_info(PURPOSE_STATEFUL_KEY, account, len, key_type, Some(&tail))?;
        hkdf_expand_sha512(&self.prk, &info, len)
    }

    /// Derives an application secret (`purpose = 0x03`) per ERC-8499.
    pub fn derive_app_secret(
        &self,
        account: u32,
        label: &str,
        len: u16,
    ) -> Result<Zeroizing<Vec<u8>>, InteropError> {
        validate_ascii_name(label)?;
        if !(MIN_DERIVED_LEN..=MAX_DERIVED_LEN).contains(&len) {
            return Err(InteropError::DerivationPolicyViolation(format!(
                "length {len} outside ERC-8499 range 32..=16320"
            )));
        }
        let info = build_info(PURPOSE_APP_SECRET, account, len, label, None)?;
        hkdf_expand_sha512(&self.prk, &info, len)
    }

    /// Derives a seed strictly obeying a pinned `DerivationProfile`.
    pub fn derive_for_profile(
        &self,
        profile: &DerivationProfile,
        account: u32,
        stateful_tail: Option<(&[u8; 32], &[u8; 32])>,
    ) -> Result<Zeroizing<Vec<u8>>, InteropError> {
        if profile.requires_stateful_reservation {
            let (ctx, inst) = stateful_tail.ok_or_else(|| {
                InteropError::DerivationPolicyViolation(
                    "stateful profile MUST NOT use stateless derivation; provide (context, instance)"
                        .to_string(),
                )
            })?;
            self.derive_stateful_seed(
                account,
                &profile.key_type,
                profile.seed_length_bytes,
                ctx,
                inst,
            )
        } else {
            if stateful_tail.is_some() {
                return Err(InteropError::DerivationPolicyViolation(
                    "stateless profile must not receive stateful tail".to_string(),
                ));
            }
            self.derive_stateless_seed(account, &profile.key_type, profile.seed_length_bytes)
        }
    }

    /// Computes an 8-hex-character root fingerprint from a derived `SLH-DSA-SHA2-128s`
    /// account-0 public key (per ERC-8499: NEVER directly from `R` or raw seed bytes).
    pub fn fingerprint_from_slh_dsa_128s_pk(pk_bytes: &[u8]) -> Result<String, InteropError> {
        if pk_bytes.len() != 32 {
            return Err(InteropError::InvalidKeyType(format!(
                "SLH-DSA-SHA2-128s public key must be 32 bytes (2n), got {}",
                pk_bytes.len()
            )));
        }
        let digest = Sha256::digest(pk_bytes);
        Ok(hex::encode(&digest[..4]))
    }
}

/// Atomic pre-sign reservation ledger preventing one-time / few-time key reuse across
/// crashes, stale backups, or cloned devices (Leafguard / JARDÍN safety lesson).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatefulReservationLedger {
    /// Maps `key_id` -> next unreserved leaf/signature index.
    pub next_index: BTreeMap<String, u64>,
    /// Hard budget per `key_id`.
    pub max_budget: BTreeMap<String, u64>,
    /// Monotonic local epoch counter to detect stale backup rollbacks.
    pub persistence_epoch: u64,
}

impl StatefulReservationLedger {
    pub fn register_key(&mut self, key_id: impl Into<String>, budget: u64) {
        let id = key_id.into();
        self.next_index.entry(id.clone()).or_insert(0);
        self.max_budget.insert(id, budget);
    }

    /// Atomically reserves the next index **before** invoking the signer.
    /// The caller MUST persist this ledger durably to disk before releasing any signature.
    pub fn reserve_before_sign(
        &mut self,
        key_id: &str,
        expected_min_epoch: u64,
    ) -> Result<u64, InteropError> {
        if self.persistence_epoch < expected_min_epoch {
            return Err(InteropError::StatefulReservationRequired(format!(
                "stale backup rollback detected (ledger epoch {} < observed {})",
                self.persistence_epoch, expected_min_epoch
            )));
        }
        let budget = *self.max_budget.get(key_id).ok_or_else(|| {
            InteropError::StatefulReservationRequired(format!("unregistered stateful key {key_id}"))
        })?;
        let next = self.next_index.entry(key_id.to_string()).or_insert(0);
        if *next >= budget {
            return Err(InteropError::StatefulReservationRequired(format!(
                "stateful key {key_id} exhausted signing budget ({budget})"
            )));
        }
        let reserved = *next;
        *next += 1;
        self.persistence_epoch += 1;
        Ok(reserved)
    }
}

fn normalize_bip39_phrase(phrase: &str) -> Result<Zeroizing<String>, InteropError> {
    let mut normalized = Zeroizing::new(String::with_capacity(phrase.len()));
    let mut count = 0usize;
    for word in phrase.split_whitespace() {
        if count > 0 {
            normalized.push(' ');
        }
        normalized.extend(word.chars().flat_map(char::to_lowercase));
        count += 1;
    }
    if !matches!(count, 12 | 15 | 18 | 21 | 24) {
        return Err(InteropError::InvalidMnemonic(format!(
            "expected 12..24 BIP-39 words, got {count}"
        )));
    }
    Ok(normalized)
}

fn validate_ascii_name(name: &str) -> Result<(), InteropError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 255 {
        return Err(InteropError::InvalidKeyType(
            "name length must be 1..=255 bytes".to_string(),
        ));
    }
    if !bytes.iter().all(|b| (0x21..=0x7e).contains(b)) {
        return Err(InteropError::InvalidKeyType(
            "name must contain printable non-space ASCII (0x21..=0x7e)".to_string(),
        ));
    }
    Ok(())
}

fn validate_key_type(key_type: &str, is_stateful: bool, len: u16) -> Result<(), InteropError> {
    validate_ascii_name(key_type)?;
    if !(MIN_DERIVED_LEN..=MAX_DERIVED_LEN).contains(&len) {
        return Err(InteropError::DerivationPolicyViolation(format!(
            "derived length {len} outside 32..=16320"
        )));
    }
    if let Some((_, expected_len)) = ERC8499_SLH_DSA_KEY_TYPES
        .iter()
        .find(|(name, _)| *name == key_type)
    {
        if is_stateful {
            return Err(InteropError::DerivationPolicyViolation(format!(
                "ERC-8499 forbids deriving stateful seed under stateless SLH-DSA key type {key_type}"
            )));
        }
        if len != *expected_len {
            return Err(InteropError::DerivationPolicyViolation(format!(
                "ERC-8499 requires L={expected_len} for {key_type}, got {len}"
            )));
        }
        return Ok(());
    }
    // ERC-8499: any non-core key type MUST start with `<definer>/`.
    if !key_type.contains('/') || key_type.starts_with('/') || key_type.ends_with('/') {
        return Err(InteropError::InvalidKeyType(format!(
            "custom key type `{key_type}` must be namespaced as `<definer>/<scheme>` per ERC-8499"
        )));
    }
    Ok(())
}

fn build_info(
    purpose: u8,
    account: u32,
    len: u16,
    name: &str,
    tail: Option<&[u8; 64]>,
) -> Result<Vec<u8>, InteropError> {
    let name_bytes = name.as_bytes();
    let mut info = Vec::with_capacity(1 + 4 + 2 + 1 + name_bytes.len() + tail.map_or(0, |_| 64));
    info.push(purpose);
    info.extend_from_slice(&account.to_be_bytes());
    info.extend_from_slice(&len.to_be_bytes());
    info.push(
        u8::try_from(name_bytes.len())
            .map_err(|_| InteropError::InvalidKeyType("key type exceeds 255 bytes".to_string()))?,
    );
    info.extend_from_slice(name_bytes);
    if let Some(t) = tail {
        info.extend_from_slice(t);
    }
    Ok(info)
}

/// RFC 5869 `HKDF-Extract(salt, IKM)` with HMAC-SHA512.
fn hkdf_extract_sha512(salt: &[u8], ikm: &[u8]) -> Zeroizing<[u8; 64]> {
    let mut mac = <HmacSha512 as Mac>::new_from_slice(salt).expect("HMAC accepts any salt length");
    mac.update(ikm);
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&mac.finalize().into_bytes());
    out
}

/// RFC 5869 `HKDF-Expand(PRK, info, L)` with HMAC-SHA512.
fn hkdf_expand_sha512(
    prk: &[u8; 64],
    info: &[u8],
    len: u16,
) -> Result<Zeroizing<Vec<u8>>, InteropError> {
    let target = usize::from(len);
    let n = target.div_ceil(64);
    if n > 255 {
        return Err(InteropError::DerivationPolicyViolation(
            "HKDF-SHA512 cannot expand beyond 255 * 64 bytes".to_string(),
        ));
    }
    let mut okm = Zeroizing::new(Vec::with_capacity(target));
    let mut prev = Zeroizing::new(Vec::<u8>::new());
    for counter in 1..=n {
        let mut mac = <HmacSha512 as Mac>::new_from_slice(prk).expect("HMAC accepts 64-byte PRK");
        mac.update(&prev);
        mac.update(info);
        mac.update(&[counter as u8]);
        let block = mac.finalize().into_bytes();
        prev.clear();
        prev.extend_from_slice(&block);
        let remaining = target - okm.len();
        okm.extend_from_slice(&block[..remaining.min(64)]);
    }
    Ok(okm)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn erc8499_derivation_is_deterministic_and_isolated_by_account_and_type() {
        let root = Erc8499Root::from_bip39(TEST_MNEMONIC, "").expect("valid mnemonic");
        let s0 = root
            .derive_stateless_seed(0, "SLH-DSA-SHA2-128s", 48)
            .expect("slh-dsa seed");
        let s1 = root
            .derive_stateless_seed(1, "SLH-DSA-SHA2-128s", 48)
            .expect("account 1 seed");
        let lean = root
            .derive_for_profile(&DerivationProfile::erc8499_leansphincs_primary(), 0, None)
            .expect("leanSPHINCS seed");
        assert_eq!(s0.len(), 48);
        assert_ne!(s0.as_slice(), s1.as_slice());
        assert_ne!(s0.as_slice(), lean.as_slice());
        // Passphrase isolation
        let root_pass = Erc8499Root::from_bip39(TEST_MNEMONIC, "TREZOR").expect("passphrase");
        assert_ne!(root.raw_root_for_test(), root_pass.raw_root_for_test());
    }

    #[test]
    fn erc8499_rejects_stateful_under_slh_dsa_and_unnamespaced_custom_types() {
        let root = Erc8499Root::from_bip39(TEST_MNEMONIC, "").unwrap();
        assert!(
            root.derive_stateful_seed(0, "SLH-DSA-SHA2-128s", 48, &[1u8; 32], &[2u8; 32])
                .is_err()
        );
        assert!(
            root.derive_stateless_seed(0, "my-custom-scheme", 48)
                .is_err()
        );
        assert!(
            root.derive_for_profile(
                &DerivationProfile::erc8499_stateful_few_time_test(),
                0,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn stateful_reservation_blocks_stale_backup_rollback_and_budget_exhaustion() {
        let mut ledger = StatefulReservationLedger::default();
        ledger.register_key("jardin-key-0", 2);
        assert_eq!(ledger.reserve_before_sign("jardin-key-0", 0).unwrap(), 0);
        assert_eq!(ledger.reserve_before_sign("jardin-key-0", 1).unwrap(), 1);
        // Budget exhausted
        assert!(ledger.reserve_before_sign("jardin-key-0", 2).is_err());
        // Stale backup rollback detected
        let mut stale = StatefulReservationLedger::default();
        stale.register_key("jardin-key-0", 10);
        assert!(stale.reserve_before_sign("jardin-key-0", 5).is_err());
    }
}
