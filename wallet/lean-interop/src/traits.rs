//! Core stability-boundary traits separating account authorization, local proving,
//! and aggregation transport.

use serde::{Deserialize, Serialize};

use crate::{
    InteropError,
    derivation::DerivationProfile,
    envelope::{DependencyEnvelope, PcsOpeningClaim},
    spec_profile::{HidingMode, SpecFingerprint},
};

/// Distinct authorization scheme identifiers (never aliased across incompatible variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthScheme {
    EcdsaEoa,
    Eip7702Ephemeral,
    LeanSphincsLeanVmV0,
    StatefulFewTimeTestV0,
}

/// Signed authorization artifact with timing and size metrics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthArtifact {
    pub scheme: AuthScheme,
    pub param_set: String,
    pub public_key_bytes: Vec<u8>,
    pub signature_bytes: Vec<u8>,
    pub signing_time_us: u64,
    pub warm_cache_used: bool,
    pub cache_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stateful_index_reserved: Option<u64>,
}

/// Account authorization boundary decoupled from application proof systems.
pub trait AuthorizationProvider: Send + Sync {
    fn scheme(&self) -> AuthScheme;
    fn param_set(&self) -> &str;
    fn derivation_profile(&self) -> &DerivationProfile;
    fn public_key_bytes(&self) -> Vec<u8>;
    fn signature_byte_length(&self) -> u32;
    fn authorize_canonical_hash(
        &mut self,
        canonical_signing_hash: &[u8; 32],
    ) -> Result<AuthArtifact, InteropError>;
    fn verify_signature(
        &self,
        canonical_signing_hash: &[u8; 32],
        public_key_bytes: &[u8],
        signature_bytes: &[u8],
    ) -> Result<(), InteropError>;
}

/// Witness classification enforcing the non-ZK prototype safety boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WitnessClassification {
    /// Synthetic test data safe for `HidingMode::NonZkPrototypeGf192`.
    SyntheticTestFixture,
    /// Real user wallet note/key material — HARD-BLOCKED under non-ZK prototype modes.
    RealWalletNote,
}

/// Input to the local membership prover.
#[derive(Clone, Debug)]
pub struct MembershipProofRequest {
    pub classification: WitnessClassification,
    pub tree_depth: u8,
    pub leaf_index: u64,
    pub leaf_preimage: Vec<u8>,
    pub siblings: Vec<[u8; 32]>,
    pub expected_root: [u8; 32],
}

/// Output of a local native proof run with reproducible performance telemetry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProofBundle {
    pub spec: SpecFingerprint,
    pub hiding_mode: HidingMode,
    pub is_zero_knowledge: bool,
    pub statement: [u8; 32],
    pub piop_address: [u8; 20],
    pub piop_key: [u8; 32],
    pub verifier_key: [u8; 32],
    pub transcript: Vec<u8>,
    pub pcs_claims: Vec<PcsOpeningClaim>,
    pub calldata_bytes: usize,
    pub prove_time_us: u64,
    pub verify_time_us: u64,
    pub peak_rss_bytes: u64,
}

/// Local proof generation boundary versioned by `SpecFingerprint` and `HidingMode`.
pub trait ProofProvider: Send + Sync {
    fn spec(&self) -> &SpecFingerprint;
    fn prove_membership(
        &self,
        request: &MembershipProofRequest,
    ) -> Result<LocalProofBundle, InteropError>;
}

/// Pluggable async transport for submitting envelopes to a builder/devnet aggregator
/// (in `cloak-wallet`, injected with Cloak's Tor-isolated `http::build_client("aggregate", ...)`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregatorAck {
    pub receipt_id: String,
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub deps_hash_hex: String,
    /// Optional immediate aggregate returned by a builder (never trusted without `LocalVerifier`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_aggregate_hex: Option<String>,
    /// Dependency hashes claimed to be covered by `returned_aggregate_hex`.
    #[serde(default)]
    pub covered_deps_hashes_hex: Vec<String>,
}

/// Trait allowing deterministic mock/chaos transports in unit tests and real Tor HTTP in `cloak-wallet`.
pub trait SyncAggregatorTransport: Send + Sync {
    fn submit_envelope(
        &self,
        envelope: &DependencyEnvelope,
    ) -> Result<AggregatorAck, InteropError>;
}
