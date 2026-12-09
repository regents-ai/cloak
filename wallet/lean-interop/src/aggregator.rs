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
    traits::{AggregatorAck, SyncAggregatorTransport},
    verifier::LocalVerifier,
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

/// Stateful tracker enforcing monotonic, evidence-gated transitions for one submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationLifecycle {
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub stage: AggregationStage,
}

impl AggregationLifecycle {
    /// Step 1: requires `LocalVerifier::verify_envelope` to succeed first.
    pub fn start_verified(
        verifier: &LocalVerifier,
        envelope: &DependencyEnvelope,
        clear_sign: Option<&ClearSigningRecord>,
        forbidden_witnesses: &[&[u8]],
    ) -> Result<(Self, [u8; 32]), InteropError> {
        let deps_hash = verifier.verify_envelope(envelope, clear_sign, forbidden_witnesses)?;
        let lifecycle = Self {
            profile_id: envelope.spec.profile_id.clone(),
            spec_digest_hex: format!("0x{}", hex::encode(envelope.spec.canonical_digest())),
            stage: AggregationStage::LocalAuthAndProofVerified {
                canonical_signing_hash_hex: format!(
                    "0x{}",
                    hex::encode(envelope.canonical_signing_hash)
                ),
                deps_hash_hex: format!("0x{}", hex::encode(deps_hash)),
                local_audit_digest_hex: clear_sign
                    .map(|c| format!("0x{}", hex::encode(c.local_clear_signing_digest))),
            },
        };
        Ok((lifecycle, deps_hash))
    }

    /// Step 2 (and optional Step 3): submits to an untrusted aggregator and transitions
    /// strictly to `SubmittedToAggregator` (on ack-only) or `ReturnedAggregateVerified`
    /// ONLY if `LocalVerifier::verify_aggregator_response` cryptographically passes.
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
        let verified_agg = verifier.verify_aggregator_response(expected_deps_hash, ack)?;
        let deps_hash_hex = format!("0x{}", hex::encode(expected_deps_hash));
        self.stage = match verified_agg {
            None => AggregationStage::SubmittedToAggregator {
                receipt_id: ack.receipt_id.clone(),
                endpoint: endpoint.to_string(),
                deps_hash_hex,
            },
            Some(agg_digest) => AggregationStage::ReturnedAggregateVerified {
                receipt_id: ack.receipt_id.clone(),
                aggregate_digest_hex: format!("0x{}", hex::encode(agg_digest)),
                deps_hash_hex,
            },
        };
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
        Ok(())
    }
}

/// Helper that builds a valid mock/builder aggregate proof matching `LocalVerifier`'s header check
/// (used by `wallet/testchain` and unit tests).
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
