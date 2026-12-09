//! Core stability-boundary traits separating account authorization, local proving,
//! verification evidence tiers, and aggregation transport.

use serde::{Deserialize, Serialize};
use crate::{
    InteropError, derivation::DerivationProfile,
    envelope::{DependencyEnvelope, PcsOpeningClaim},
    spec_profile::{HidingMode, SpecFingerprint},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum AuthScheme { EcdsaEoa, Eip7702Ephemeral, LeanSphincsLeanVmV0, StatefulFewTimeTestV0 }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AuthArtifact {
    pub scheme: AuthScheme, pub param_set: String, pub public_key_bytes: Vec<u8>, pub signature_bytes: Vec<u8>,
    pub signing_time_us: u64, pub warm_cache_used: bool, pub cache_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")] pub stateful_index_reserved: Option<u64>,
}

pub trait AuthorizationProvider: Send + Sync {
    fn scheme(&self) -> AuthScheme;
    fn param_set(&self) -> &str;
    fn derivation_profile(&self) -> &DerivationProfile;
    fn public_key_bytes(&self) -> Vec<u8>;
    fn signature_byte_length(&self) -> u32;
    fn authorize_canonical_hash(&mut self, canonical_signing_hash: &[u8; 32]) -> Result<AuthArtifact, InteropError>;
    fn verify_signature(&self, canonical_signing_hash: &[u8; 32], public_key_bytes: &[u8], signature_bytes: &[u8]) -> Result<(), InteropError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum WitnessClassification { SyntheticTestFixture, RealWalletNote }

#[derive(Clone, Debug)]
pub struct MembershipProofRequest {
    pub classification: WitnessClassification, pub tree_depth: u8, pub leaf_index: u64,
    pub leaf_preimage: Vec<u8>, pub siblings: Vec<[u8; 32]>, pub expected_root: [u8; 32],
}

/// Mechanically distinct 8-level verification evidence ladder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum EvidenceLevel {
    SyntheticFixture = 0, StructurallyValid = 1, SignatureVerified = 2, PcsOpeningVerified = 3,
    ApplicationRelationVerified = 4, AggregateVerified = 5, Included = 6, Finalized = 7,
}
impl EvidenceLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SyntheticFixture => "synthetic_fixture", Self::StructurallyValid => "structurally_valid",
            Self::SignatureVerified => "signature_verified", Self::PcsOpeningVerified => "pcs_opening_verified",
            Self::ApplicationRelationVerified => "application_relation_verified", Self::AggregateVerified => "aggregate_verified",
            Self::Included => "included", Self::Finalized => "finalized",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum ProofClass { SyntheticPrototypeFixture, PcsOpeningOnly, VerifiedApplicationProof }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HidingAttestation {
    pub compiled_hiding_mode: HidingMode, pub is_zero_knowledge: bool, pub backend_id: String, pub backend_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub artifact_manifest_sha256: Option<String>,
}
impl HidingAttestation {
    pub(crate) fn new(compiled_hiding_mode: HidingMode, backend_id: impl Into<String>, backend_revision: impl Into<String>, artifact_manifest_sha256: Option<String>) -> Self {
        Self { compiled_hiding_mode, is_zero_knowledge: compiled_hiding_mode.is_zero_knowledge(), backend_id: backend_id.into(), backend_revision: backend_revision.into(), artifact_manifest_sha256 }
    }
}

#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct VerificationEvidence {
    pub level: EvidenceLevel, pub spec_digest_hex: String, pub target_digest_hex: String, pub hiding: HidingAttestation, pub summary: String,
}
impl VerificationEvidence {
    pub(crate) fn new(level: EvidenceLevel, spec_digest_hex: impl Into<String>, target_digest_hex: impl Into<String>, hiding: HidingAttestation, summary: impl Into<String>) -> Self {
        Self { level, spec_digest_hex: spec_digest_hex.into(), target_digest_hex: target_digest_hex.into(), hiding, summary: summary.into() }
    }
    pub const fn satisfies(&self, required: EvidenceLevel) -> bool { (self.level as u8) >= (required as u8) }
    pub fn require(&self, required: EvidenceLevel) -> Result<(), InteropError> {
        if self.satisfies(required) { Ok(()) } else { Err(InteropError::InsufficientEvidence { required, actual: self.level }) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct LocalProofBundle {
    pub spec: SpecFingerprint, pub hiding_mode: HidingMode, pub is_zero_knowledge: bool, pub proof_class: ProofClass,
    pub hiding_attestation: HidingAttestation, pub evidence: VerificationEvidence, pub statement: [u8; 32],
    pub piop_address: [u8; 20], pub piop_key: [u8; 32], pub verifier_key: [u8; 32], pub transcript: Vec<u8>,
    pub pcs_claims: Vec<PcsOpeningClaim>, pub calldata_bytes: usize, pub prove_time_us: u64, pub verify_time_us: u64, pub peak_rss_bytes: u64,
}
impl LocalProofBundle {
    pub fn assert_application_relation_verified(&self) -> Result<(), InteropError> {
        if self.proof_class != ProofClass::VerifiedApplicationProof {
            return Err(InteropError::InsufficientEvidence { required: EvidenceLevel::ApplicationRelationVerified, actual: self.evidence.level });
        }
        self.evidence.require(EvidenceLevel::ApplicationRelationVerified)
    }
}

pub trait ProofProvider: Send + Sync {
    fn spec(&self) -> &SpecFingerprint;
    fn compiled_hiding_mode(&self) -> HidingMode;
    fn compiled_proof_class(&self) -> ProofClass;
    fn compiled_hiding_attestation(&self) -> HidingAttestation;
    fn prove_membership(&self, request: &MembershipProofRequest) -> Result<LocalProofBundle, InteropError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AggregatorAck {
    pub receipt_id: String, pub profile_id: String, pub spec_digest_hex: String, pub deps_hash_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub returned_aggregate_hex: Option<String>,
    #[serde(default)] pub covered_deps_hashes_hex: Vec<String>,
}

pub trait SyncAggregatorTransport: Send + Sync {
    fn submit_envelope(&self, envelope: &DependencyEnvelope) -> Result<AggregatorAck, InteropError>;
}
