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

/// Mechanically distinct verification evidence property tags (non-ordinal: no level implies another).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum EvidenceLevel {
    SyntheticFixture, StructurallyValid, SignatureVerified, PcsOpeningVerified,
    ApplicationRelationVerified, AggregateVerified, Included, Finalized,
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

/// Orthogonal verified properties (never inferred by scalar rank; Serialize-only, unforgeable externally).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub struct VerifiedProperties {
    synthetic_fixture: bool, structurally_valid: bool, signature_verified: bool, pcs_opening_verified: bool,
    application_relation_verified: bool, aggregate_verified: bool, included: bool, finalized: bool,
}
impl VerifiedProperties {
    pub(crate) const fn only(level: EvidenceLevel) -> Self {
        let mut s = Self { synthetic_fixture: false, structurally_valid: false, signature_verified: false, pcs_opening_verified: false, application_relation_verified: false, aggregate_verified: false, included: false, finalized: false };
        match level {
            EvidenceLevel::SyntheticFixture => s.synthetic_fixture = true,
            EvidenceLevel::StructurallyValid => s.structurally_valid = true,
            EvidenceLevel::SignatureVerified => s.signature_verified = true,
            EvidenceLevel::PcsOpeningVerified => s.pcs_opening_verified = true,
            EvidenceLevel::ApplicationRelationVerified => s.application_relation_verified = true,
            EvidenceLevel::AggregateVerified => s.aggregate_verified = true,
            EvidenceLevel::Included => s.included = true,
            EvidenceLevel::Finalized => s.finalized = true,
        }
        s
    }
    pub(crate) const fn union(self, o: Self) -> Self {
        Self {
            synthetic_fixture: self.synthetic_fixture || o.synthetic_fixture, structurally_valid: self.structurally_valid || o.structurally_valid,
            signature_verified: self.signature_verified || o.signature_verified, pcs_opening_verified: self.pcs_opening_verified || o.pcs_opening_verified,
            application_relation_verified: self.application_relation_verified || o.application_relation_verified,
            aggregate_verified: self.aggregate_verified || o.aggregate_verified, included: self.included || o.included, finalized: self.finalized || o.finalized,
        }
    }
    pub const fn has(&self, level: EvidenceLevel) -> bool {
        match level {
            EvidenceLevel::SyntheticFixture => self.synthetic_fixture, EvidenceLevel::StructurallyValid => self.structurally_valid,
            EvidenceLevel::SignatureVerified => self.signature_verified, EvidenceLevel::PcsOpeningVerified => self.pcs_opening_verified,
            EvidenceLevel::ApplicationRelationVerified => self.application_relation_verified, EvidenceLevel::AggregateVerified => self.aggregate_verified,
            EvidenceLevel::Included => self.included, EvidenceLevel::Finalized => self.finalized,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum ProofClass { SyntheticPrototypeFixture, PcsOpeningOnly, VerifiedApplicationProof }

/// Untrusted serialized display DTO for [`HidingAttestation`] (cannot be upgraded into trusted evidence).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HidingAttestationReport {
    pub compiled_hiding_mode: HidingMode, pub is_zero_knowledge: bool, pub backend_id: String, pub backend_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub artifact_manifest_sha256: Option<String>,
}

/// Trusted compile-time backend hiding attestation (private fields, Serialize-only, unforgeable externally).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub struct HidingAttestation {
    compiled_hiding_mode: HidingMode, is_zero_knowledge: bool, backend_id: String, backend_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")] artifact_manifest_sha256: Option<String>,
}
impl HidingAttestation {
    pub(crate) fn new(compiled_hiding_mode: HidingMode, backend_id: impl Into<String>, backend_revision: impl Into<String>, artifact_manifest_sha256: Option<String>) -> Self {
        Self { compiled_hiding_mode, is_zero_knowledge: compiled_hiding_mode.is_zero_knowledge(), backend_id: backend_id.into(), backend_revision: backend_revision.into(), artifact_manifest_sha256 }
    }
    pub const fn compiled_hiding_mode(&self) -> HidingMode { self.compiled_hiding_mode }
    pub const fn is_zero_knowledge(&self) -> bool { self.is_zero_knowledge }
    pub fn backend_id(&self) -> &str { &self.backend_id }
    pub fn backend_revision(&self) -> &str { &self.backend_revision }
    pub fn artifact_manifest_sha256(&self) -> Option<&str> { self.artifact_manifest_sha256.as_deref() }
    pub fn to_report(&self) -> HidingAttestationReport {
        HidingAttestationReport { compiled_hiding_mode: self.compiled_hiding_mode, is_zero_knowledge: self.is_zero_knowledge, backend_id: self.backend_id.clone(), backend_revision: self.backend_revision.clone(), artifact_manifest_sha256: self.artifact_manifest_sha256.clone() }
    }
}

/// Untrusted serialized display DTO for [`VerificationEvidence`] (deserializable for logs/UI only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct VerificationEvidenceReport {
    pub level: EvidenceLevel, pub spec_digest_hex: String, pub target_digest_hex: String, pub hiding: HidingAttestationReport, pub summary: String,
}

/// Trusted verification evidence produced exclusively by crate verifiers (private fields, Serialize-only).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub struct VerificationEvidence {
    level: EvidenceLevel, properties: VerifiedProperties, spec_digest_hex: String, target_digest_hex: String, hiding: HidingAttestation, summary: String,
}
impl VerificationEvidence {
    pub(crate) fn new(level: EvidenceLevel, spec_digest_hex: impl Into<String>, target_digest_hex: impl Into<String>, hiding: HidingAttestation, summary: impl Into<String>) -> Self {
        Self { level, properties: VerifiedProperties::only(level), spec_digest_hex: spec_digest_hex.into(), target_digest_hex: target_digest_hex.into(), hiding, summary: summary.into() }
    }
    pub const fn level(&self) -> EvidenceLevel { self.level }
    pub const fn properties(&self) -> VerifiedProperties { self.properties }
    pub fn spec_digest_hex(&self) -> &str { &self.spec_digest_hex }
    pub fn target_digest_hex(&self) -> &str { &self.target_digest_hex }
    pub fn hiding(&self) -> &HidingAttestation { &self.hiding }
    pub fn summary(&self) -> &str { &self.summary }
    pub const fn satisfies(&self, required: EvidenceLevel) -> bool { self.properties.has(required) }
    pub fn require(&self, required: EvidenceLevel) -> Result<(), InteropError> {
        if self.satisfies(required) { Ok(()) } else { Err(InteropError::InsufficientEvidence { required, actual: self.level }) }
    }
    pub fn to_report(&self) -> VerificationEvidenceReport {
        VerificationEvidenceReport { level: self.level, spec_digest_hex: self.spec_digest_hex.clone(), target_digest_hex: self.target_digest_hex.clone(), hiding: self.hiding.to_report(), summary: self.summary.clone() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub struct LocalProofBundle {
    pub spec: SpecFingerprint, pub hiding_mode: HidingMode, pub is_zero_knowledge: bool, pub proof_class: ProofClass,
    pub hiding_attestation: HidingAttestation, pub evidence: VerificationEvidence, pub statement: [u8; 32],
    pub piop_address: [u8; 20], pub piop_key: [u8; 32], pub verifier_key: [u8; 32], pub transcript: Vec<u8>,
    pub pcs_claims: Vec<PcsOpeningClaim>, pub calldata_bytes: usize, pub prove_time_us: u64, pub verify_time_us: u64, pub peak_rss_bytes: u64,
}
impl LocalProofBundle {
    pub fn assert_application_relation_verified(&self) -> Result<(), InteropError> {
        if self.proof_class != ProofClass::VerifiedApplicationProof {
            return Err(InteropError::InsufficientEvidence { required: EvidenceLevel::ApplicationRelationVerified, actual: self.evidence.level() });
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
