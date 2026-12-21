//! Post-quantum account authorization providers:
//! - `LeanSphincsProvider`: when built with default feature `leanvm-native`, calls the
//!   **real upstream `leanEthereum/leanVM` `lean_sphincs` crate (`5e77be1c`)** (32-byte
//!   secret key derived via ERC-8499 `HBKD/v1`, 32-byte public key, **7,740-byte** stateless
//!   signature, exact 515 Keccak-256 verification permutations).
//! - `StatefulFewTimeProvider`: experimental few-time signer modeling JARDÍN / Leafguard
//!   atomic pre-sign reservation semantics.

use std::time::Instant;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    InteropError,
    derivation::{DerivationProfile, Erc8499Root, StatefulReservationLedger},
    traits::{AuthArtifact, AuthScheme, AuthorizationProvider, VerificationEvidence},
};
#[cfg(feature = "leanvm-native")]
use crate::{
    spec_profile::HidingMode,
    traits::{EvidenceLevel, HidingAttestation},
};

pub const LEAN_SPHINCS_BACKEND_ID: &str = "leanEthereum/leanVM::lean_sphincs";
pub const LEAN_SPHINCS_BACKEND_REV: &str = "5e77be1c5fc2d4dbade2092993260b10bae593ae";

#[cfg(feature = "leanvm-native")]
pub const LEAN_SPHINCS_PK_BYTES: usize = lean_sphincs::PUB_KEY_SIZE; // 32
#[cfg(feature = "leanvm-native")]
pub const LEAN_SPHINCS_SIG_BYTES: usize = lean_sphincs::SIG_SIZE; // 7740

#[cfg(not(feature = "leanvm-native"))]
pub const LEAN_SPHINCS_PK_BYTES: usize = 32;
#[cfg(not(feature = "leanvm-native"))]
pub const LEAN_SPHINCS_SIG_BYTES: usize = 32 + 32 * 32 + 32 * 8;

/// Stateless `leanSPHINCS` authorization provider backed by upstream `leanEthereum/leanVM`.
pub struct LeanSphincsProvider {
    profile: DerivationProfile,
    #[cfg_attr(not(feature = "leanvm-native"), allow(dead_code))]
    sk_seed: Zeroizing<[u8; 32]>,
    public_key: [u8; LEAN_SPHINCS_PK_BYTES],
    warm_used: bool,
}

impl LeanSphincsProvider {
    /// Derives a stateless `leanSPHINCS` keypair via byte-exact ERC-8499 (`HBKD/v1`).
    pub fn from_erc8499(
        root: &Erc8499Root,
        account: u32,
        profile: DerivationProfile,
    ) -> Result<(Self, u64), InteropError> {
        if profile.requires_stateful_reservation {
            return Err(InteropError::DerivationPolicyViolation(
                "LeanSphincsProvider requires a stateless DerivationProfile".to_string(),
            ));
        }
        let start = Instant::now();
        let seed = root.derive_for_profile(&profile, account, None)?;
        if seed.len() < 32 {
            return Err(InteropError::DerivationPolicyViolation(
                "stateless leanSPHINCS seed requires >= 32 bytes".to_string(),
            ));
        }
        let mut sk_seed = Zeroizing::new([0u8; 32]);
        sk_seed.copy_from_slice(&seed[..32]);

        #[cfg(feature = "leanvm-native")]
        let public_key = lean_sphincs::key_gen(&sk_seed).to_bytes();

        #[cfg(not(feature = "leanvm-native"))]
        let public_key: [u8; 32] = Sha256::digest(sk_seed.as_slice()).into();

        let keygen_us = start.elapsed().as_micros() as u64;
        Ok((
            Self {
                profile,
                sk_seed,
                public_key,
                warm_used: false,
            },
            keygen_us,
        ))
    }

    pub fn clear_cache(&mut self) {
        self.warm_used = false;
    }

    pub fn cache_bytes(&self) -> usize {
        // Upstream lean_sphincs::sign currently recomputes the top tree per call (0 persistent cache).
        0
    }

    pub fn uses_upstream_leanvm(&self) -> bool {
        cfg!(feature = "leanvm-native")
    }
}

impl AuthorizationProvider for LeanSphincsProvider {
    fn scheme(&self) -> AuthScheme {
        AuthScheme::LeanSphincsLeanVmV0
    }

    fn param_set(&self) -> &str {
        &self.profile.algorithm_param_set
    }

    fn derivation_profile(&self) -> &DerivationProfile {
        &self.profile
    }

    fn public_key_bytes(&self) -> Vec<u8> {
        self.public_key.to_vec()
    }

    fn signature_byte_length(&self) -> u32 {
        LEAN_SPHINCS_SIG_BYTES as u32
    }

    fn authorize_canonical_hash(
        &mut self,
        canonical_signing_hash: &[u8; 32],
    ) -> Result<AuthArtifact, InteropError> {
        let start = Instant::now();
        let warm = self.warm_used;
        self.warm_used = true;

        #[cfg(feature = "leanvm-native")]
        let sig = lean_sphincs::sign(&self.sk_seed, canonical_signing_hash)
            .to_bytes()
            .to_vec();

        #[cfg(not(feature = "leanvm-native"))]
        {
            let _ = (canonical_signing_hash, start, warm);
            return Err(InteropError::NativeVerifierUnavailable(
                "leanvm-native feature is required for leanSPHINCS signing (non-native fallback removed)"
                    .to_string(),
            ));
        }

        #[cfg(feature = "leanvm-native")]
        Ok(AuthArtifact {
            scheme: self.scheme(),
            param_set: self.profile.algorithm_param_set.clone(),
            public_key_bytes: self.public_key.to_vec(),
            signature_bytes: sig,
            signing_time_us: start.elapsed().as_micros() as u64,
            warm_cache_used: warm,
            cache_bytes: self.cache_bytes(),
            stateful_index_reserved: None,
        })
    }

    fn verify_signature(
        &self,
        canonical_signing_hash: &[u8; 32],
        public_key_bytes: &[u8],
        signature_bytes: &[u8],
    ) -> Result<(), InteropError> {
        verify_leansphincs_signature(canonical_signing_hash, public_key_bytes, signature_bytes)
    }
}

/// Verifies a `leanSPHINCS` signature using upstream `leanEthereum/leanVM` with strict
/// exact-length checks (rejecting truncated/short or padded inputs per `liboqs` findings).
/// Fails closed with `InteropError::NativeVerifierUnavailable` when `leanvm-native` is disabled.
pub fn verify_leansphincs_signature(
    canonical_signing_hash: &[u8; 32],
    public_key_bytes: &[u8],
    signature_bytes: &[u8],
) -> Result<(), InteropError> {
    verify_leansphincs_signature_with_evidence(
        "unscoped",
        canonical_signing_hash,
        public_key_bytes,
        signature_bytes,
    )
    .map(|_| ())
}

/// Verifies a `leanSPHINCS` signature and returns a typed `VerificationEvidence` at
/// `EvidenceLevel::SignatureVerified`.
pub fn verify_leansphincs_signature_with_evidence(
    spec_digest_hex: &str,
    canonical_signing_hash: &[u8; 32],
    public_key_bytes: &[u8],
    signature_bytes: &[u8],
) -> Result<VerificationEvidence, InteropError> {
    #[cfg(not(feature = "leanvm-native"))]
    {
        let _ = (spec_digest_hex, canonical_signing_hash, public_key_bytes, signature_bytes);
        return Err(InteropError::NativeVerifierUnavailable(
            "leanvm-native feature is required for leanSPHINCS verification; refusing unverified signature"
                .to_string(),
        ));
    }

    #[cfg(feature = "leanvm-native")]
    {
        if public_key_bytes.len() != LEAN_SPHINCS_PK_BYTES {
            return Err(InteropError::InvalidSignature(format!(
                "public key length {} != {}",
                public_key_bytes.len(),
                LEAN_SPHINCS_PK_BYTES
            )));
        }
        if signature_bytes.len() != LEAN_SPHINCS_SIG_BYTES {
            return Err(InteropError::InvalidSignature(format!(
                "signature length {} != {} (short/malformed input rejected)",
                signature_bytes.len(),
                LEAN_SPHINCS_SIG_BYTES
            )));
        }
        let pk_arr: &[u8; lean_sphincs::PUB_KEY_SIZE] = public_key_bytes.try_into().unwrap();
        let sig_arr: &[u8; lean_sphincs::SIG_SIZE] = signature_bytes.try_into().unwrap();
        let pk = lean_sphincs::LeanSphincsPublicKey::from_bytes(pk_arr);
        let sig = lean_sphincs::LeanSphincsSignature::from_bytes(sig_arr);
        if !lean_sphincs::verify(&pk, canonical_signing_hash, &sig) {
            return Err(InteropError::InvalidSignature(
                "upstream leanVM lean_sphincs::verify returned false".to_string(),
            ));
        }
        Ok(VerificationEvidence::new(
            EvidenceLevel::SignatureVerified,
            spec_digest_hex,
            format!("0x{}", hex::encode(canonical_signing_hash)),
            HidingAttestation::new(
                HidingMode::SignatureAggregationOnly,
                LEAN_SPHINCS_BACKEND_ID,
                LEAN_SPHINCS_BACKEND_REV,
                None,
            ),
            "Upstream leanVM lean_sphincs::verify succeeded over canonical signing hash",
        ))
    }
}

/// Experimental stateful/few-time signer for Leafguard & JARDÍN lifecycle fault testing.
pub struct StatefulFewTimeProvider {
    profile: DerivationProfile,
    key_id: String,
    seed: Zeroizing<Vec<u8>>,
    pub ledger: StatefulReservationLedger,
    pub observed_min_epoch: u64,
}

impl StatefulFewTimeProvider {
    pub fn from_erc8499_stateful(
        root: &Erc8499Root,
        account: u32,
        context: &[u8; 32],
        instance: &[u8; 32],
        budget: u64,
    ) -> Result<Self, InteropError> {
        let profile = DerivationProfile::erc8499_stateful_few_time_test();
        let seed = root.derive_for_profile(&profile, account, Some((context, instance)))?;
        let key_id = format!("fewtime-{account}-{}", hex::encode(&instance[..4]));
        let mut ledger = StatefulReservationLedger::default();
        ledger.register_key(&key_id, budget);
        Ok(Self {
            profile,
            key_id,
            seed,
            ledger,
            observed_min_epoch: 0,
        })
    }

    pub fn sign_with_reservation(
        &mut self,
        canonical_signing_hash: &[u8; 32],
        persist_before_release: impl FnOnce(&StatefulReservationLedger) -> Result<(), InteropError>,
    ) -> Result<AuthArtifact, InteropError> {
        let start = Instant::now();
        let mut next_ledger = self.ledger.clone();
        let reserved_idx =
            next_ledger.reserve_before_sign(&self.key_id, self.observed_min_epoch)?;
        persist_before_release(&next_ledger)?;
        self.ledger = next_ledger;
        self.observed_min_epoch = self.ledger.persistence_epoch;

        let mut h = Sha256::new();
        h.update(b"cloak-fewtime-sig-v0:");
        h.update(self.seed.as_slice());
        h.update(reserved_idx.to_be_bytes());
        h.update(canonical_signing_hash);
        let mut sig = Vec::with_capacity(40);
        sig.extend_from_slice(&reserved_idx.to_be_bytes());
        sig.extend_from_slice(&h.finalize());

        Ok(AuthArtifact {
            scheme: AuthScheme::StatefulFewTimeTestV0,
            param_set: self.profile.algorithm_param_set.clone(),
            public_key_bytes: Sha256::digest(self.seed.as_slice()).to_vec(),
            signature_bytes: sig,
            signing_time_us: start.elapsed().as_micros() as u64,
            warm_cache_used: true,
            cache_bytes: 0,
            stateful_index_reserved: Some(reserved_idx),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[cfg(feature = "leanvm-native")]
    #[test]
    fn upstream_leanvm_leansphincs_signs_verifies_and_rejects_short_or_mutated_inputs() {
        let root = Erc8499Root::from_bip39(TEST_MNEMONIC, "").unwrap();
        let (mut signer, _keygen_us) = LeanSphincsProvider::from_erc8499(
            &root,
            0,
            DerivationProfile::erc8499_leansphincs_primary(),
        )
        .unwrap();
        assert!(signer.uses_upstream_leanvm());
        assert_eq!(signer.public_key_bytes().len(), 32);
        assert_eq!(signer.signature_byte_length(), 7_740);

        let msg = [0x42u8; 32];
        let cold = signer.authorize_canonical_hash(&msg).unwrap();
        assert_eq!(cold.signature_bytes.len(), 7_740);
        signer
            .verify_signature(&msg, &cold.public_key_bytes, &cold.signature_bytes)
            .expect("valid upstream leanSPHINCS signature");

        // Mutated message rejected
        let mut bad_msg = msg;
        bad_msg[0] ^= 0x01;
        assert!(
            signer
                .verify_signature(&bad_msg, &cold.public_key_bytes, &cold.signature_bytes)
                .is_err()
        );
        // Single flipped signature bit rejected
        let mut flipped_sig = cold.signature_bytes.clone();
        flipped_sig[100] ^= 0x80;
        assert!(
            signer
                .verify_signature(&msg, &cold.public_key_bytes, &flipped_sig)
                .is_err()
        );
        // Short / truncated signature rejected
        assert!(
            signer
                .verify_signature(&msg, &cold.public_key_bytes, &cold.signature_bytes[..64])
                .is_err()
        );
    }

    #[cfg(not(feature = "leanvm-native"))]
    #[test]
    fn without_leanvm_native_signing_and_verification_fail_closed() {
        let root = Erc8499Root::from_bip39(TEST_MNEMONIC, "").unwrap();
        let (mut signer, _) = LeanSphincsProvider::from_erc8499(
            &root,
            0,
            DerivationProfile::erc8499_leansphincs_primary(),
        )
        .unwrap();
        assert!(!signer.uses_upstream_leanvm());
        let msg = [0x42u8; 32];
        assert!(matches!(
            signer.authorize_canonical_hash(&msg),
            Err(InteropError::NativeVerifierUnavailable(_))
        ));
        assert!(matches!(
            signer.verify_signature(
                &msg,
                &[0x11u8; LEAN_SPHINCS_PK_BYTES],
                &[0x22u8; LEAN_SPHINCS_SIG_BYTES]
            ),
            Err(InteropError::NativeVerifierUnavailable(_))
        ));
        assert!(matches!(
            verify_leansphincs_signature(
                &msg,
                &[0x11u8; LEAN_SPHINCS_PK_BYTES],
                &[0x22u8; LEAN_SPHINCS_SIG_BYTES]
            ),
            Err(InteropError::NativeVerifierUnavailable(_))
        ));
    }

    #[test]
    fn stateful_provider_refuses_signature_if_persistence_crashes() {
        let root = Erc8499Root::from_bip39(TEST_MNEMONIC, "").unwrap();
        let mut signer =
            StatefulFewTimeProvider::from_erc8499_stateful(&root, 0, &[0xaa; 32], &[0xbb; 32], 4)
                .unwrap();
        let err = signer.sign_with_reservation(&[0x11; 32], |_| {
            Err(InteropError::StatefulReservationRequired(
                "simulated disk crash before persisting reservation".to_string(),
            ))
        });
        assert!(err.is_err());
        assert_eq!(signer.ledger.persistence_epoch, 0, "RAM epoch must not advance on persist failure");
        assert_eq!(signer.ledger.next_index.values().copied().next(), Some(0), "RAM index must not advance on persist failure");
    }
}
