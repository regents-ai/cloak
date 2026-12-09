//! Fail-closed local verifier (`LocalVerifier`) and `AggregateProofVerifier`.
//! Every entry point returns a mechanically distinct [`VerificationEvidence`] so structural checks,
//! signature checks, PCS openings, and cryptographic aggregate proofs can never be conflated.

use std::sync::Arc;
use crate::{
    InteropError, auth_pq::verify_leansphincs_signature_with_evidence,
    clear_sign::{ClearSigningRecord, assert_zero_witness_egress},
    envelope::{DependencyEnvelope, WrapperProofMode, compute_canonical_signing_hash, compute_deps_hash},
    spec_profile::{HidingMode, SpecFingerprint},
    traits::{AggregatorAck, EvidenceLevel, HidingAttestation, VerificationEvidence},
};

pub const WHIR_AGGREGATE_WIRE_MAGIC: &[u8; 6] = b"LWHIR1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AuthorizationRequirement { #[default] Required, ExplicitUnsignedDraft }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedAggregateClaim {
    pub digest: [u8; 32],
    pub verified_level: EvidenceLevel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AggregateVerificationOutcome {
    AckOnly { evidence: VerificationEvidence },
    /// A metadata-bound PCS opening fixture (`LWHIR1`) verified via `pcs_claim::verify` over
    /// synthetic words bound to `(spec_digest, covered_deps_hashes)` — does NOT prove dependency validity.
    MetadataBoundOpeningVerified { opening_digest: [u8; 32], evidence: VerificationEvidence },
    /// A real dependency-validating aggregate proof cryptographically verified all covered dependencies.
    Verified { aggregate_digest: [u8; 32], evidence: VerificationEvidence },
}

pub trait AggregateProofVerifier: Send + Sync {
    fn backend_id(&self) -> &'static str;
    fn backend_revision(&self) -> &'static str;
    fn compiled_hiding_mode(&self) -> HidingMode;
    fn verify_aggregate(&self, expected_spec: &SpecFingerprint, expected_deps_hash: &[u8; 32], ack: &AggregatorAck, agg_bytes: &[u8]) -> Result<VerifiedAggregateClaim, InteropError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FailClosedAggregateVerifier;

impl AggregateProofVerifier for FailClosedAggregateVerifier {
    fn backend_id(&self) -> &'static str { "fail-closed-no-aggregate-verifier" }
    fn backend_revision(&self) -> &'static str { "none" }
    fn compiled_hiding_mode(&self) -> HidingMode { HidingMode::NonZkPrototypeGf192 }
    fn verify_aggregate(&self, _: &SpecFingerprint, _: &[u8; 32], _: &AggregatorAck, _: &[u8]) -> Result<VerifiedAggregateClaim, InteropError> {
        Err(InteropError::AggregateVerificationFailed("no real aggregate proof verifier is compiled/configured (fail-closed; refusing unverified aggregate bytes)".into()))
    }
}

#[cfg(feature = "leanpcs-whir")]
pub mod whir_aggregate {
    use super::*;
    use crate::prover::{UPSTREAM_WHIR_BACKEND_ID, UPSTREAM_WHIR_BACKEND_REV};
    use serde::{Deserialize, Serialize};
    use sha3::{Digest, Keccak256};

    #[derive(Clone, Debug, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
    pub struct WhirPrunedBatchWire { pub leaf_data: Vec<Vec<u64>>, pub sibling_hashes: Vec<[u8; 32]> }
    #[derive(Clone, Debug, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
    pub struct WhirClaimOpeningWire { pub claim_bytes_hex: String, pub stream_limbs: Vec<[u64; 3]>, pub pruned_batches: Vec<WhirPrunedBatchWire> }
    #[derive(Clone, Debug, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
    pub struct WhirAggregateWirePayload { pub version: u8, pub spec_digest_hex: String, pub covered_deps_hashes_hex: Vec<String>, pub claims: Vec<WhirClaimOpeningWire> }

    pub fn derive_whir_binding_point(n: usize, spec_digest: &[u8; 32], sorted_covered_deps: &[String], claim_root: &[u8; 32]) -> Vec<primitives::field::F192> {
        (0..n).map(|j| {
            let mut h = Keccak256::new();
            h.update(b"cloak-whir-agg-point-v1:"); h.update(spec_digest);
            h.update((sorted_covered_deps.len() as u32).to_be_bytes());
            for dep in sorted_covered_deps { h.update((dep.len() as u32).to_be_bytes()); h.update(dep.as_bytes()); }
            h.update(claim_root); h.update((j as u32).to_be_bytes());
            let d: [u8; 32] = h.finalize().into();
            primitives::field::F192::new(u64::from_be_bytes(d[0..8].try_into().unwrap()), u64::from_be_bytes(d[8..16].try_into().unwrap()), u64::from_be_bytes(d[16..24].try_into().unwrap()))
        }).collect()
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct WhirAggregateProofVerifier;

    impl AggregateProofVerifier for WhirAggregateProofVerifier {
        fn backend_id(&self) -> &'static str { UPSTREAM_WHIR_BACKEND_ID }
        fn backend_revision(&self) -> &'static str { UPSTREAM_WHIR_BACKEND_REV }
        fn compiled_hiding_mode(&self) -> HidingMode { HidingMode::NonZkPrototypeGf192 }

        fn verify_aggregate(&self, expected_spec: &SpecFingerprint, expected_deps_hash: &[u8; 32], ack: &AggregatorAck, agg_bytes: &[u8]) -> Result<VerifiedAggregateClaim, InteropError> {
            let Some(json_body) = agg_bytes.strip_prefix(WHIR_AGGREGATE_WIRE_MAGIC) else {
                return Err(InteropError::AggregateVerificationFailed("returned aggregate missing LWHIR1 proof wire framing (header-only/mock aggregates rejected)".into()));
            };
            let payload: WhirAggregateWirePayload = serde_json::from_slice(json_body)
                .map_err(|e| InteropError::AggregateVerificationFailed(format!("malformed LWHIR1 aggregate proof payload: {e}")))?;
            if payload.version != 1 { return Err(InteropError::AggregateVerificationFailed(format!("unsupported LWHIR1 aggregate version {}", payload.version))); }
            let expected_spec_digest = expected_spec.canonical_digest();
            let expected_spec_hex = format!("0x{}", hex::encode(expected_spec_digest));
            if payload.spec_digest_hex != expected_spec_hex {
                return Err(InteropError::AggregateVerificationFailed(format!("aggregate spec_digest {} != expected {expected_spec_hex}", payload.spec_digest_hex)));
            }
            let expected_deps_hex = format!("0x{}", hex::encode(expected_deps_hash));
            let (mut ack_sorted, mut payload_sorted) = (ack.covered_deps_hashes_hex.clone(), payload.covered_deps_hashes_hex.clone());
            ack_sorted.sort(); ack_sorted.dedup(); payload_sorted.sort(); payload_sorted.dedup();
            if payload_sorted != ack_sorted || !payload_sorted.contains(&expected_deps_hex) {
                return Err(InteropError::AggregateVerificationFailed("aggregate covered_deps_hashes mismatch or omits wallet deps_hash".into()));
            }
            if payload.claims.is_empty() { return Err(InteropError::AggregateVerificationFailed("aggregate contains zero verifiable WHIR PCS claims".into())); }
            for (idx, item) in payload.claims.iter().enumerate() {
                let claim_bytes = hex::decode(item.claim_bytes_hex.strip_prefix("0x").unwrap_or(&item.claim_bytes_hex))
                    .map_err(|e| InteropError::AggregateVerificationFailed(format!("claim[{idx}] invalid hex: {e}")))?;
                let decoded = pcs_claim::PcsClaim::decode(&claim_bytes)
                    .ok_or_else(|| InteropError::AggregateVerificationFailed(format!("claim[{idx}] failed PcsClaim::decode well-formedness check")))?;
                if decoded.point != derive_whir_binding_point(usize::from(decoded.n), &expected_spec_digest, &payload_sorted, &decoded.root) {
                    return Err(InteropError::AggregateVerificationFailed(format!("claim[{idx}] evaluation point is not bound to this spec & covered_deps_hashes")));
                }
                let wire_proof = verifier::Proof {
                    stream: item.stream_limbs.iter().map(|&[c0, c1, c2]| verifier::E::new(c0, c1, c2)).collect(),
                    merkle_openings: verifier::MerkleOpenings::Pruned(
                        item.pruned_batches.iter().map(|b| verifier::PrunedMerklePaths {
                            leaf_data: b.leaf_data.iter().map(|row| row.iter().map(|&w| verifier::K(w)).collect()).collect(),
                            sibling_hashes: b.sibling_hashes.clone(),
                        }).collect(),
                    ),
                };
                if !pcs_claim::verify(&claim_bytes, &wire_proof) {
                    return Err(InteropError::AggregateVerificationFailed(format!("claim[{idx}] failed real upstream pcs_claim::verify")));
                }
            }
            // Honest evidence boundary: `LWHIR1` verifies a real WHIR PCS opening over synthetic words
            // bound to `(spec_digest, covered_deps_hashes)` — it does NOT verify dependency or app-relation validity.
            Ok(VerifiedAggregateClaim { digest: Keccak256::digest(agg_bytes).into(), verified_level: EvidenceLevel::PcsOpeningVerified })
        }
    }
}

#[cfg(feature = "leanpcs-whir")]
pub use whir_aggregate::WhirAggregateProofVerifier;

pub struct LocalVerifier {
    expected_spec: SpecFingerprint,
    aggregate_verifier: Arc<dyn AggregateProofVerifier>,
}

impl LocalVerifier {
    pub fn new(expected_spec: SpecFingerprint) -> Self {
        #[cfg(feature = "leanpcs-whir")]
        let aggregate_verifier: Arc<dyn AggregateProofVerifier> = Arc::new(WhirAggregateProofVerifier);
        #[cfg(not(feature = "leanpcs-whir"))]
        let aggregate_verifier: Arc<dyn AggregateProofVerifier> = Arc::new(FailClosedAggregateVerifier);
        Self { expected_spec, aggregate_verifier }
    }

    pub fn with_aggregate_verifier(expected_spec: SpecFingerprint, aggregate_verifier: Arc<dyn AggregateProofVerifier>) -> Self {
        Self { expected_spec, aggregate_verifier }
    }

    pub fn verify_envelope(&self, envelope: &DependencyEnvelope, clear_sign: Option<&ClearSigningRecord>, forbidden_witnesses: &[&[u8]]) -> Result<[u8; 32], InteropError> {
        self.verify_envelope_with_evidence(envelope, AuthorizationRequirement::Required, clear_sign, forbidden_witnesses).map(|(d, _)| d)
    }

    pub fn verify_envelope_with_policy(&self, envelope: &DependencyEnvelope, auth_requirement: AuthorizationRequirement, clear_sign: Option<&ClearSigningRecord>, forbidden_witnesses: &[&[u8]]) -> Result<[u8; 32], InteropError> {
        self.verify_envelope_with_evidence(envelope, auth_requirement, clear_sign, forbidden_witnesses).map(|(d, _)| d)
    }

    pub fn verify_envelope_with_evidence(
        &self,
        envelope: &DependencyEnvelope,
        auth_requirement: AuthorizationRequirement,
        clear_sign: Option<&ClearSigningRecord>,
        forbidden_witnesses: &[&[u8]],
    ) -> Result<([u8; 32], VerificationEvidence), InteropError> {
        self.expected_spec.assert_matches(&envelope.spec)?;
        let spec_digest_hex = format!("0x{}", hex::encode(self.expected_spec.canonical_digest()));
        let max_allowed = match envelope.wrapper_mode {
            WrapperProofMode::PerStatement => usize::from(self.expected_spec.max_statements_per_tx),
            WrapperProofMode::RecursiveAggregate => self.expected_spec.max_statements_per_wrapper as usize,
        };
        if envelope.lean_pcs_frames.len() > max_allowed {
            return Err(InteropError::InvalidEnvelope(format!("leanPCS statement count {} exceeds wrapper limit {max_allowed}", envelope.lean_pcs_frames.len())));
        }
        for frame in &envelope.lean_pcs_frames {
            frame.verify_precheck()?;
            if !envelope.dependencies.iter().any(|d| d.scheme == self.expected_spec.proof_scheme && d.data_hash == frame.statement) {
                return Err(InteropError::InvalidEnvelope("leanPCS proof frame statement is not declared in EIP-8288 dependencies".into()));
            }
        }
        let deps_hash = compute_deps_hash(envelope.spec.dialect, &envelope.dependencies)?;
        if compute_canonical_signing_hash(&envelope.spec, &envelope.tx, &deps_hash)? != envelope.canonical_signing_hash {
            return Err(InteropError::VerifierPrecheckFailed("canonical_signing_hash does not match recomputed frame transaction transcript".into()));
        }
        let evidence = if envelope.authorization_signature.is_empty() {
            if auth_requirement == AuthorizationRequirement::Required {
                return Err(InteropError::InvalidSignature("executable envelope missing required authorization_signature".into()));
            }
            VerificationEvidence::new(
                EvidenceLevel::StructurallyValid, &spec_digest_hex, format!("0x{}", hex::encode(deps_hash)),
                HidingAttestation::new(self.expected_spec.hiding_mode, "cloak-local-structural-envelope-checker", self.expected_spec.upstream_pins.lean_pcs_rev.clone(), Some(self.expected_spec.artifact_manifest_digest.clone())),
                "Unsigned draft envelope passed structural prechecks only (no cryptographic signature verified)",
            )
        } else {
            if envelope.authorization_signature.len() != envelope.tx.signature_byte_length as usize {
                return Err(InteropError::InvalidSignature(format!("signature byte length {} != committed tx.signature_byte_length {}", envelope.authorization_signature.len(), envelope.tx.signature_byte_length)));
            }
            verify_leansphincs_signature_with_evidence(&spec_digest_hex, &envelope.canonical_signing_hash, &envelope.authorization_public_key, &envelope.authorization_signature)?
        };
        if let Some(record) = clear_sign { record.verify_unmutated(envelope)?; }
        if !forbidden_witnesses.is_empty() {
            let wire_bytes = serde_json::to_vec(envelope).map_err(|e| InteropError::InvalidEnvelope(e.to_string()))?;
            assert_zero_witness_egress(&wire_bytes, forbidden_witnesses)?;
        }
        Ok((deps_hash, evidence))
    }

    pub fn verify_aggregator_response(&self, expected_deps_hash: &[u8; 32], ack: &AggregatorAck) -> Result<Option<[u8; 32]>, InteropError> {
        match self.verify_aggregator_response_with_evidence(expected_deps_hash, ack)? {
            AggregateVerificationOutcome::AckOnly { .. } => Ok(None),
            AggregateVerificationOutcome::MetadataBoundOpeningVerified { opening_digest, .. } => Ok(Some(opening_digest)),
            AggregateVerificationOutcome::Verified { aggregate_digest, .. } => Ok(Some(aggregate_digest)),
        }
    }

    pub fn verify_aggregator_response_with_evidence(&self, expected_deps_hash: &[u8; 32], ack: &AggregatorAck) -> Result<AggregateVerificationOutcome, InteropError> {
        let expected_spec_hex = format!("0x{}", hex::encode(self.expected_spec.canonical_digest()));
        if ack.profile_id != self.expected_spec.profile_id || ack.spec_digest_hex != expected_spec_hex {
            return Err(InteropError::SpecMismatch { expected: format!("{} ({expected_spec_hex})", self.expected_spec.profile_id), actual: format!("{} ({})", ack.profile_id, ack.spec_digest_hex) });
        }
        let expected_deps_hex = format!("0x{}", hex::encode(expected_deps_hash));
        if ack.deps_hash_hex != expected_deps_hex {
            return Err(InteropError::AggregateVerificationFailed(format!("aggregator deps_hash {} != expected {expected_deps_hex}", ack.deps_hash_hex)));
        }
        let Some(agg_hex) = &ack.returned_aggregate_hex else {
            return Ok(AggregateVerificationOutcome::AckOnly {
                evidence: VerificationEvidence::new(
                    EvidenceLevel::StructurallyValid, expected_spec_hex, expected_deps_hex,
                    HidingAttestation::new(self.expected_spec.hiding_mode, "aggregator-receipt-ack-only", self.expected_spec.upstream_pins.lean_pcs_rev.clone(), Some(self.expected_spec.artifact_manifest_digest.clone())),
                    "Aggregator acknowledged receipt with matching spec/deps_hash (no aggregate proof verified)",
                ),
            });
        };
        if !ack.covered_deps_hashes_hex.contains(&expected_deps_hex) {
            return Err(InteropError::AggregateVerificationFailed("returned aggregate does not cover wallet's deps_hash".into()));
        }
        let agg_bytes = hex::decode(agg_hex.strip_prefix("0x").unwrap_or(agg_hex))
            .map_err(|e| InteropError::AggregateVerificationFailed(format!("invalid aggregate hex: {e}")))?;
        let claim = self.aggregate_verifier.verify_aggregate(&self.expected_spec, expected_deps_hash, ack, &agg_bytes)?;
        let hiding = HidingAttestation::new(self.aggregate_verifier.compiled_hiding_mode(), self.aggregate_verifier.backend_id(), self.aggregate_verifier.backend_revision(), Some(self.expected_spec.artifact_manifest_digest.clone()));
        let digest_hex = format!("0x{}", hex::encode(claim.digest));
        match claim.verified_level {
            EvidenceLevel::AggregateVerified => Ok(AggregateVerificationOutcome::Verified {
                aggregate_digest: claim.digest,
                evidence: VerificationEvidence::new(EvidenceLevel::AggregateVerified, expected_spec_hex, digest_hex, hiding, "Returned aggregate proof cryptographically verified all covered dependencies"),
            }),
            EvidenceLevel::PcsOpeningVerified => Ok(AggregateVerificationOutcome::MetadataBoundOpeningVerified {
                opening_digest: claim.digest,
                evidence: VerificationEvidence::new(EvidenceLevel::PcsOpeningVerified, expected_spec_hex, digest_hex, hiding, "Metadata-bound WHIR PCS opening fixture verified via pcs_claim::verify (NOT application-relation or dependency-validity aggregation)"),
            }),
            other => Err(InteropError::InsufficientEvidence { required: EvidenceLevel::PcsOpeningVerified, actual: other }),
        }
    }
}
