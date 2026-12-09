//! Accurate 5-stage EIP-8288 / Daisugi aggregation lifecycle and builder-first client.
//!
//! EIP-8288 recursive aggregation participates in block validity, so a wallet cannot require
//! the final block aggregate before submitting its transaction. This module enforces the exact
//! observable evidence stages:
//! 1. `LocalAuthAndProofVerified`
//! 2. `SubmittedToAggregator` (ack only — NEVER treated as cryptographic proof or inclusion)
//! 3. `ReturnedAggregateVerified` (optional; only when builder returns an aggregate AND `LocalVerifier` passes)
//! 4. `IncludedInBlock` (confirmed via execution RPC / `QuorumRpc`)
//! 5. `FinalizedUnderChainPolicy` (confirmed under selected finality depth)

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{
    InteropError,
    clear_sign::ClearSigningRecord,
    envelope::DependencyEnvelope,
    spec_profile::SpecFingerprint,
    traits::{AggregatorAck, EvidenceLevel, SyncAggregatorTransport, VerificationEvidence, VerifiedProperties},
    verifier::{AggregateVerificationOutcome, LocalVerifier},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum AggregationStage {
    LocalAuthAndProofVerified {
        canonical_signing_hash_hex: String,
        deps_hash_hex: String,
        local_audit_digest_hex: Option<String>,
    },
    SubmittedToAggregator {
        receipt_id: String,
        endpoint: String,
        deps_hash_hex: String,
    },
    ReturnedMetadataOpeningVerified {
        receipt_id: String,
        opening_digest_hex: String,
        deps_hash_hex: String,
    },
    ReturnedAggregateVerified {
        receipt_id: String,
        aggregate_digest_hex: String,
        deps_hash_hex: String,
    },
    IncludedInBlock {
        block_number: u64,
        tx_hash_hex: String,
        deps_hash_hex: String,
    },
    FinalizedUnderChainPolicy {
        block_number: u64,
        confirmations: u64,
        tx_hash_hex: String,
    },
}

impl AggregationStage {
    /// Returns the exact verified [`EvidenceLevel`] established by this stage.
    /// Note that `SubmittedToAggregator` does NOT upgrade evidence beyond `SignatureVerified`.
    pub const fn evidence_level(&self) -> EvidenceLevel {
        match self {
            Self::LocalAuthAndProofVerified { .. } | Self::SubmittedToAggregator { .. } => {
                EvidenceLevel::SignatureVerified
            }
            Self::ReturnedMetadataOpeningVerified { .. } => EvidenceLevel::PcsOpeningVerified,
            Self::ReturnedAggregateVerified { .. } => EvidenceLevel::AggregateVerified,
            Self::IncludedInBlock { .. } => EvidenceLevel::Included,
            Self::FinalizedUnderChainPolicy { .. } => EvidenceLevel::Finalized,
        }
    }
}

/// Stateful tracker enforcing monotonic, orthogonal property-gated transitions (Serialize-only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationLifecycle {
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub stage: AggregationStage,
    pub evidence_level: EvidenceLevel,
    verified_properties: VerifiedProperties,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_evidence: Option<VerificationEvidence>,
}

impl AggregationLifecycle {
    pub const fn verified_properties(&self) -> VerifiedProperties { self.verified_properties }
    pub const fn satisfies(&self, required: EvidenceLevel) -> bool { self.verified_properties.has(required) }
    pub fn last_evidence(&self) -> Option<&VerificationEvidence> { self.last_evidence.as_ref() }

    /// Step 1: requires `LocalVerifier::verify_envelope_with_evidence` to achieve `SignatureVerified`.
    pub fn start_verified(
        verifier: &LocalVerifier,
        envelope: &DependencyEnvelope,
        clear_sign: Option<&ClearSigningRecord>,
        forbidden_witnesses: &[&[u8]],
    ) -> Result<(Self, [u8; 32]), InteropError> {
        let (deps_hash, evidence) = verifier.verify_envelope_with_evidence(
            envelope,
            crate::verifier::AuthorizationRequirement::Required,
            clear_sign,
            forbidden_witnesses,
        )?;
        evidence.require(EvidenceLevel::SignatureVerified)?;
        let stage = AggregationStage::LocalAuthAndProofVerified {
            canonical_signing_hash_hex: format!(
                "0x{}",
                hex::encode(envelope.canonical_signing_hash)
            ),
            deps_hash_hex: format!("0x{}", hex::encode(deps_hash)),
            local_audit_digest_hex: clear_sign
                .map(|c| format!("0x{}", hex::encode(c.local_clear_signing_digest))),
        };
        let lifecycle = Self {
            profile_id: envelope.spec.profile_id.clone(),
            spec_digest_hex: format!("0x{}", hex::encode(envelope.spec.canonical_digest())),
            evidence_level: stage.evidence_level(),
            verified_properties: evidence.properties(),
            last_evidence: Some(evidence),
            stage,
        };
        Ok((lifecycle, deps_hash))
    }

    /// Step 2 (and optional Step 3): submits to an untrusted aggregator and transitions
    /// strictly to `SubmittedToAggregator` (on ack-only — keeping evidence at `SignatureVerified`)
    /// or `ReturnedAggregateVerified` ONLY if `LocalVerifier` emits `EvidenceLevel::AggregateVerified`.
    pub fn submit_and_verify_response(
        &mut self,
        verifier: &LocalVerifier,
        expected_deps_hash: &[u8; 32],
        endpoint: &str,
        ack: &AggregatorAck,
    ) -> Result<(), InteropError> {
        if !matches!(
            self.stage,
            AggregationStage::LocalAuthAndProofVerified { .. }
        ) {
            return Err(InteropError::LifecycleTransitionInvalid(
                "can only submit from LocalAuthAndProofVerified stage".to_string(),
            ));
        }
        let outcome = verifier.verify_aggregator_response_with_evidence(expected_deps_hash, ack)?;
        let deps_hash_hex = format!("0x{}", hex::encode(expected_deps_hash));
        match outcome {
            AggregateVerificationOutcome::AckOnly { .. } => {
                self.stage = AggregationStage::SubmittedToAggregator {
                    receipt_id: ack.receipt_id.clone(),
                    endpoint: endpoint.to_string(),
                    deps_hash_hex,
                };
                self.evidence_level = EvidenceLevel::SignatureVerified;
            }
            AggregateVerificationOutcome::MetadataBoundOpeningVerified {
                opening_digest,
                evidence,
            } => {
                evidence.require(EvidenceLevel::PcsOpeningVerified)?;
                self.stage = AggregationStage::ReturnedMetadataOpeningVerified {
                    receipt_id: ack.receipt_id.clone(),
                    opening_digest_hex: format!("0x{}", hex::encode(opening_digest)),
                    deps_hash_hex,
                };
                self.evidence_level = EvidenceLevel::PcsOpeningVerified;
                self.verified_properties = self.verified_properties.union(evidence.properties());
                self.last_evidence = Some(evidence);
            }
            AggregateVerificationOutcome::Verified {
                aggregate_digest,
                evidence,
            } => {
                evidence.require(EvidenceLevel::AggregateVerified)?;
                self.stage = AggregationStage::ReturnedAggregateVerified {
                    receipt_id: ack.receipt_id.clone(),
                    aggregate_digest_hex: format!("0x{}", hex::encode(aggregate_digest)),
                    deps_hash_hex,
                };
                self.evidence_level = EvidenceLevel::AggregateVerified;
                self.verified_properties = self.verified_properties.union(evidence.properties());
                self.last_evidence = Some(evidence);
            }
        }
        Ok(())
    }

    /// Step 4: records chain inclusion (valid from either `SubmittedToAggregator` OR
    /// `ReturnedAggregateVerified`, since EIP-8288 block aggregation may occur at block build time).
    pub fn mark_included(
        &mut self,
        block_number: u64,
        tx_hash_hex: String,
    ) -> Result<(), InteropError> {
        if block_number == 0 {
            return Err(InteropError::LifecycleTransitionInvalid(
                "block_number must be > 0 to mark inclusion".to_string(),
            ));
        }
        if tx_hash_hex.trim().is_empty() {
            return Err(InteropError::LifecycleTransitionInvalid(
                "tx_hash_hex must be non-empty to mark inclusion".to_string(),
            ));
        }
        let deps_hash_hex = match &self.stage {
            AggregationStage::SubmittedToAggregator { deps_hash_hex, .. }
            | AggregationStage::ReturnedMetadataOpeningVerified { deps_hash_hex, .. }
            | AggregationStage::ReturnedAggregateVerified { deps_hash_hex, .. } => {
                deps_hash_hex.clone()
            }
            _ => {
                return Err(InteropError::LifecycleTransitionInvalid(
                    "cannot mark included before submission".to_string(),
                ));
            }
        };
        self.stage = AggregationStage::IncludedInBlock {
            block_number,
            tx_hash_hex,
            deps_hash_hex,
        };
        self.evidence_level = EvidenceLevel::Included;
        self.verified_properties = self.verified_properties.union(VerifiedProperties::only(EvidenceLevel::Included));
        Ok(())
    }

    /// Step 5: records finality once required confirmations are observed.
    pub fn mark_finalized(
        &mut self,
        confirmations: u64,
        required: u64,
    ) -> Result<(), InteropError> {
        if required == 0 {
            return Err(InteropError::LifecycleTransitionInvalid(
                "required confirmations must be >= 1".to_string(),
            ));
        }
        if confirmations < required {
            return Err(InteropError::LifecycleTransitionInvalid(format!(
                "confirmations {confirmations} < required {required}"
            )));
        }
        let (block_number, tx_hash_hex) = match &self.stage {
            AggregationStage::IncludedInBlock {
                block_number,
                tx_hash_hex,
                ..
            } => (*block_number, tx_hash_hex.clone()),
            _ => {
                return Err(InteropError::LifecycleTransitionInvalid(
                    "cannot finalize before block inclusion".to_string(),
                ));
            }
        };
        self.stage = AggregationStage::FinalizedUnderChainPolicy {
            block_number,
            confirmations,
            tx_hash_hex,
        };
        self.evidence_level = EvidenceLevel::Finalized;
        self.verified_properties = self.verified_properties.union(VerifiedProperties::only(EvidenceLevel::Finalized));
        Ok(())
    }
}

/// Legacy header-only mock aggregate helper retained solely for adversarial regression tests
/// proving `LocalVerifier` rejects unverifiable header-only aggregate bytes fail-closed.
pub fn build_mock_aggregate_proof_hex(
    spec: &SpecFingerprint,
    covered_deps_hashes_hex: &[String],
    body_seed: &[u8],
) -> String {
    let mut sorted = covered_deps_hashes_hex.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut h = Keccak256::new();
    h.update(b"cloak-agg-v1:");
    h.update(spec.canonical_digest());
    for d in &sorted {
        h.update(d.as_bytes());
    }
    let header: [u8; 32] = h.finalize().into();
    let body: [u8; 32] = Keccak256::digest(body_seed).into();
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&header);
    out.extend_from_slice(&body);
    format!("0x{}", hex::encode(out))
}

/// Builds a REAL upstream `leanPCS` WHIR `LWHIR1` aggregate opening proof (`n = 15`) bound to
/// `(spec.canonical_digest(), covered_deps_hashes_hex)` and verifiable via `pcs_claim::verify`.
#[cfg(feature = "leanpcs-whir")]
pub fn build_whir_aggregate_proof_hex(spec: &SpecFingerprint, covered_deps_hashes_hex: &[String], seed_bytes: &[u8]) -> String {
    use crate::verifier::{WHIR_AGGREGATE_WIRE_MAGIC, whir_aggregate::{WhirAggregateWirePayload, WhirClaimOpeningWire, WhirPrunedBatchWire, derive_whir_binding_point}};
    let (n, spec_digest) = (pcs_claim::MIN_VARIABLES, spec.canonical_digest());
    let mut sorted = covered_deps_hashes_hex.to_vec(); sorted.sort(); sorted.dedup();
    let mut seed_h = Keccak256::new();
    seed_h.update(b"cloak-whir-agg-words-v1:"); seed_h.update(spec_digest);
    for d in &sorted { seed_h.update(d.as_bytes()); }
    seed_h.update(seed_bytes);
    let seed_u64 = u64::from_be_bytes(seed_h.finalize()[..8].try_into().unwrap());
    let words: Vec<primitives::field::F64> = (0..(1usize << n)).map(|i| primitives::field::F64((i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(seed_u64))).collect();
    let committed = pcs_claim::commit(words, true);
    let claim = committed.claim_at(derive_whir_binding_point(n, &spec_digest, &sorted, &committed.commitment.root));
    let claim_bytes = claim.encode();
    let wire = pcs_claim::wire_proof(&pcs_claim::open(committed.words(), &committed.commitment, &claim, pcs_claim::Codeword::Free));
    let pruned_batches = match wire.merkle_openings {
        verifier::MerkleOpenings::Pruned(batches) => batches.into_iter().map(|b| WhirPrunedBatchWire {
            leaf_data: b.leaf_data.into_iter().map(|row| row.into_iter().map(|k| k.0).collect()).collect(),
            sibling_hashes: b.sibling_hashes,
        }).collect(),
        verifier::MerkleOpenings::Raw(_) => Vec::new(),
    };
    let payload = WhirAggregateWirePayload {
        version: 1, spec_digest_hex: format!("0x{}", hex::encode(spec_digest)), covered_deps_hashes_hex: sorted,
        claims: vec![WhirClaimOpeningWire { claim_bytes_hex: format!("0x{}", hex::encode(claim_bytes)), stream_limbs: wire.stream.into_iter().map(|e| [e.c0, e.c1, e.c2]).collect(), pruned_batches }],
    };
    let mut framed = Vec::from(WHIR_AGGREGATE_WIRE_MAGIC.as_slice());
    framed.extend_from_slice(&serde_json::to_vec(&payload).expect("serialize LWHIR1 payload"));
    format!("0x{}", hex::encode(framed))
}

/// Async JSON-RPC builder/Daisugi aggregator client over an caller-injected `reqwest::Client`
/// (in `cloak-wallet`, injected with Cloak's Tor-isolated `http::build_client("aggregate", ...)`).
pub struct HttpAggregatorClient {
    endpoint: String,
    client: reqwest::Client,
}

impl HttpAggregatorClient {
    pub fn new(endpoint: impl Into<String>, client: reqwest::Client) -> Self {
        Self {
            endpoint: endpoint.into(),
            client,
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub async fn submit_envelope(
        &self,
        envelope: &DependencyEnvelope,
    ) -> Result<AggregatorAck, InteropError> {
        let payload = envelope.to_rpc_wrapper_payload()?;
        let rpc_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": envelope.spec.submission_rpc_method,
            "params": [payload],
        });
        let resp = self
            .client
            .post(&self.endpoint)
            .json(&rpc_body)
            .send()
            .await
            .map_err(|e| InteropError::TransportError(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(InteropError::TransportError(format!(
                "aggregator HTTP status {}",
                resp.status()
            )));
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| InteropError::TransportError(format!("invalid JSON-RPC reply: {e}")))?;
        if let Some(err) = body.get("error") {
            return Err(InteropError::TransportError(format!(
                "aggregator JSON-RPC error: {err}"
            )));
        }
        let result = body
            .get("result")
            .ok_or_else(|| InteropError::TransportError("missing JSON-RPC result".to_string()))?;
        serde_json::from_value(result.clone())
            .map_err(|e| InteropError::TransportError(format!("invalid AggregatorAck: {e}")))
    }
}

/// Synchronous wrapper for deterministic in-process tests.
pub fn submit_with_sync_transport(
    verifier: &LocalVerifier,
    envelope: &DependencyEnvelope,
    clear_sign: Option<&ClearSigningRecord>,
    forbidden_witnesses: &[&[u8]],
    endpoint: &str,
    transport: &dyn SyncAggregatorTransport,
) -> Result<AggregationLifecycle, InteropError> {
    let (mut lifecycle, deps_hash) =
        AggregationLifecycle::start_verified(verifier, envelope, clear_sign, forbidden_witnesses)?;
    let ack = transport.submit_envelope(envelope)?;
    lifecycle.submit_and_verify_response(verifier, &deps_hash, endpoint, &ack)?;
    Ok(lifecycle)
}
