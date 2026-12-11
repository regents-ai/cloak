//! Standalone experimental Ethereum EIP-8141/EIP-8288, Daisugi `devnet-0`, ERC-8499,
//! and `leanPCS` wallet interoperability crate (`cloak-lean-interop`).
//!
//! # Honest Scope
//! - All protocol profiles in this crate track evolving Ethereum draft specifications
//!   (`daisugi-devnet-0`, `leanPCS` PR #15, `EIP-8288`, `ERC-8499`) and are **not audited**
//!   for production mainnet funds.
//! - The current `leanPCS` prototype (`GF(2^192)`) is **not zero-knowledge**; real wallet
//!   note witnesses are rejected fail-closed under `HidingMode::NonZkPrototypeGf192`.
//! - Dual-licensed `MIT OR Apache-2.0` with zero dependency on proprietary Cloak internals.

pub mod aggregator;
pub mod auth_pq;
pub mod clear_sign;
pub mod daisugi_rlp;
pub mod derivation;
pub mod eip8182;
pub mod envelope;
pub mod prover;
pub mod spec_profile;
pub mod traits;
pub mod verifier;

pub use traits::{
    EvidenceLevel, HidingAttestation, HidingAttestationReport, ProofClass, VerificationEvidence,
    VerificationEvidenceReport, VerifiedProperties,
};

#[cfg(feature = "leanvm-native")]
pub use lean_sphincs;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Decomposed five-layer cryptographic security posture.
///
/// Adding post-quantum account authorization (e.g., `leanSPHINCS`) does NOT make
/// underlying classical privacy-rail spending keys, Groth16 proofs, or note encryption
/// post-quantum. Every layer is reported independently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoPosture {
    /// e.g. `"ecdsa-secp256k1"` | `"leanSPHINCS-leanvm-v0 (stateless hash-based, unaudited)"`
    pub account_authorization: String,
    /// e.g. `"groth16-bn254"` | `"leanpcs-gf192-nonzk-prototype (NOT hiding)"` | `"leanpcs-zk-whir-gf128-v1"`
    pub application_proof_and_wrapper: String,
    /// e.g. `"railgun-babyjubjub-eddsa (classical)"` | `"none (synthetic membership demo)"`
    pub privacy_rail_spend_auth: String,
    /// e.g. `"railgun-x25519-chacha20 (classical)"` | `"none"`
    pub note_encryption: String,
    /// e.g. `"erc8499-bip39-hash-v1"` | `"hardware-derived-eip191-software-custody"`
    pub recovery_and_upgrade_authority: String,
}

impl CryptoPosture {
    /// Honest posture for Cloak's existing Kohaku/RAILGUN rail paired with experimental
    /// `leanSPHINCS` account authorization on a frame devnet.
    pub fn railgun_with_experimental_pq_auth(derivation_profile_id: &str) -> Self {
        Self {
            account_authorization: "leanSPHINCS-leanvm-v0 (hash-based PQ, unaudited draft)"
                .to_string(),
            application_proof_and_wrapper: "railgun-groth16-bn254 (classical) + eip8288-wrapper"
                .to_string(),
            privacy_rail_spend_auth: "railgun-babyjubjub-eddsa (classical)".to_string(),
            note_encryption: "railgun-x25519-chacha20 (classical)".to_string(),
            recovery_and_upgrade_authority: format!(
                "{derivation_profile_id} (PQ auth) + bip32-babyjubjub (RAILGUN)"
            ),
        }
    }

    /// Honest posture for the Milestone A synthetic non-ZK `leanPCS` membership prototype.
    pub fn prototype_non_zk_membership(derivation_profile_id: &str) -> Self {
        Self {
            account_authorization: "leanSPHINCS-leanvm-v0 (hash-based PQ, unaudited draft)"
                .to_string(),
            application_proof_and_wrapper:
                "leanpcs-gf192-nonzk-prototype (SYNTHETIC ONLY — NOT zero-knowledge)".to_string(),
            privacy_rail_spend_auth: "none (synthetic membership test fixture)".to_string(),
            note_encryption: "none (synthetic membership test fixture)".to_string(),
            recovery_and_upgrade_authority: derivation_profile_id.to_string(),
        }
    }

    /// Honest posture for the experimental EIP-8182 (`da5347cd`) draft profile covering
    /// EIP-8141 frames, EIP-8250 keyed nullifier nonces, EIP-8272 recent roots, and EIP-8288.
    pub fn eip8182_draft_experimental(derivation_profile_id: &str) -> Self {
        Self {
            account_authorization:
                "eip-8182 private rule (leanSPHINCS-keccak256-v0, unaudited draft)".to_string(),
            application_proof_and_wrapper:
                "eip-8182 3x3 Keccak-256 STARK + EIP-8288 DEP_VERIFY (DRAFT ONLY — awaiting ZK-WHIR GF(2^128) & ZK outer PIOP)"
                    .to_string(),
            privacy_rail_spend_auth:
                "eip-8182 2-word rule interface + EIP-8250 3x single-use keyed nullifiers (draft)"
                    .to_string(),
            note_encryption:
                "opaque deliveryData (awaiting companion constant-size PQ note-encryption ERC)"
                    .to_string(),
            recovery_and_upgrade_authority: format!(
                "{derivation_profile_id} (ERC-8499) + hard-fork-governed ShieldedPool (no admin key)"
            ),
        }
    }
}

/// Unified fail-closed error taxonomy for `cloak-lean-interop`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", content = "detail", rename_all = "kebab-case")]
pub enum InteropError {
    InvalidMnemonic(String),
    InvalidKeyType(String),
    DerivationPolicyViolation(String),
    StatefulReservationRequired(String),
    SpecMismatch { expected: String, actual: String },
    NonZkPrototypeGuard(String),
    IncompleteRecovery(String),
    InvalidEnvelope(String),
    VerifierPrecheckFailed(String),
    CommitmentMalleability(String),
    ReviewMutationDetected(String),
    WitnessEgressBlocked(String),
    InvalidSignature(String),
    NativeVerifierUnavailable(String),
    InsufficientEvidence {
        required: EvidenceLevel,
        actual: EvidenceLevel,
    },
    AggregateVerificationFailed(String),
    LifecycleTransitionInvalid(String),
    TransportError(String),
}

impl fmt::Display for InteropError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMnemonic(m) => write!(f, "invalid BIP-39 mnemonic: {m}"),
            Self::InvalidKeyType(m) => write!(f, "invalid ERC-8499 key type: {m}"),
            Self::DerivationPolicyViolation(m) => write!(f, "derivation policy violation: {m}"),
            Self::StatefulReservationRequired(m) => {
                write!(f, "stateful pre-sign reservation required: {m}")
            }
            Self::SpecMismatch { expected, actual } => {
                write!(
                    f,
                    "spec fingerprint mismatch: expected {expected}, got {actual}"
                )
            }
            Self::NonZkPrototypeGuard(m) => write!(f, "non-ZK prototype guard refused: {m}"),
            Self::IncompleteRecovery(m) => write!(f, "incomplete wallet recovery: {m}"),
            Self::InvalidEnvelope(m) => write!(f, "invalid proof/dependency envelope: {m}"),
            Self::VerifierPrecheckFailed(m) => write!(f, "verifier precheck failed: {m}"),
            Self::CommitmentMalleability(m) => {
                write!(f, "commitment malleability/truncation rejected: {m}")
            }
            Self::ReviewMutationDetected(m) => write!(f, "review-to-sign mutation detected: {m}"),
            Self::WitnessEgressBlocked(m) => write!(f, "witness egress blocked: {m}"),
            Self::InvalidSignature(m) => write!(f, "invalid signature: {m}"),
            Self::NativeVerifierUnavailable(m) => {
                write!(f, "native cryptographic verifier unavailable: {m}")
            }
            Self::InsufficientEvidence { required, actual } => write!(
                f,
                "insufficient verification evidence: required {}, got {}",
                required.as_str(),
                actual.as_str()
            ),
            Self::AggregateVerificationFailed(m) => {
                write!(f, "aggregate proof verification failed: {m}")
            }
            Self::LifecycleTransitionInvalid(m) => {
                write!(f, "invalid aggregation lifecycle transition: {m}")
            }
            Self::TransportError(m) => write!(f, "transport error: {m}"),
        }
    }
}

impl std::error::Error for InteropError {}
