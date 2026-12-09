//! Fail-closed local verifier (`LocalVerifier`).
//!
//! Never trusts aggregator claims of validity. Independently verifies:
//! 1. Exact `SpecFingerprint` pin match;
//! 2. Statement limits (`<= max_statements_per_tx` for mode 0, `<= max_statements_per_wrapper` for mode 1);
//! 3. All `LeanPcsProofFrame` prechecks (`keccak256(piop || piop_key) == verifier_key`, statement hash, full commitment absorption);
//! 4. Exact protocol-canonical `deps_hash` and `canonical_signing_hash`;
//! 5. PQ authorization signature over `canonical_signing_hash`;
//! 6. Optional clear-signing review-to-sign binding (ZKNOX + Ambire);
//! 7. Zero raw witness or unsalted `witness_hash` egress;
//! 8. Returned aggregate coverage (when an aggregator returns an aggregate proof).

use sha3::{Digest, Keccak256};

use crate::{
    InteropError,
    auth_pq::verify_leansphincs_signature,
    clear_sign::{ClearSigningRecord, assert_zero_witness_egress},
    envelope::{
        DependencyEnvelope, WrapperProofMode, compute_canonical_signing_hash, compute_deps_hash,
    },
    spec_profile::SpecFingerprint,
    traits::AggregatorAck,
};

pub struct LocalVerifier {
    expected_spec: SpecFingerprint,
}

impl LocalVerifier {
    pub fn new(expected_spec: SpecFingerprint) -> Self {
        Self { expected_spec }
    }

    /// Runs full local preflight verification of an envelope before release to any aggregator.
    pub fn verify_envelope(
        &self,
        envelope: &DependencyEnvelope,
        clear_sign: Option<&ClearSigningRecord>,
        forbidden_witnesses: &[&[u8]],
    ) -> Result<[u8; 32], InteropError> {
        // 1. Exact SpecFingerprint pin check.
        self.expected_spec.assert_matches(&envelope.spec)?;

        // 2. Statement & wrapper limits per PR #15.
        let max_allowed = match envelope.wrapper_mode {
            WrapperProofMode::PerStatement => usize::from(self.expected_spec.max_statements_per_tx),
            WrapperProofMode::RecursiveAggregate => {
                self.expected_spec.max_statements_per_wrapper as usize
            }
        };
        if envelope.lean_pcs_frames.len() > max_allowed {
            return Err(InteropError::InvalidEnvelope(format!(
                "leanPCS statement count {} exceeds wrapper limit {max_allowed}",
                envelope.lean_pcs_frames.len()
            )));
        }

        // 3. Validate every leanPCS proof frame & verify each frame's statement appears in `dependencies`.
        for frame in &envelope.lean_pcs_frames {
            frame.verify_precheck()?;
            let covered = envelope.dependencies.iter().any(|d| {
                d.scheme == self.expected_spec.proof_scheme && d.data_hash == frame.statement
            });
            if !covered {
                return Err(InteropError::InvalidEnvelope(
                    "leanPCS proof frame statement is not declared in EIP-8288 dependencies"
                        .to_string(),
                ));
            }
        }

        // 4. Recompute protocol-canonical deps_hash and signing_hash.
        let deps_hash = compute_deps_hash(envelope.spec.dialect, &envelope.dependencies)?;
        let expected_sig_hash =
            compute_canonical_signing_hash(&envelope.spec, &envelope.tx, &deps_hash)?;
        if expected_sig_hash != envelope.canonical_signing_hash {
            return Err(InteropError::VerifierPrecheckFailed(
                "canonical_signing_hash does not match recomputed frame transaction transcript"
                    .to_string(),
            ));
        }

        // 5. Require non-empty PQ authorization signature matching committed length (fail closed).
        if envelope.authorization_signature.is_empty() {
            return Err(InteropError::InvalidSignature(
                "missing authorization_signature (empty signature rejected fail-closed)".to_string(),
            ));
        }
        if envelope.authorization_signature.len() != envelope.tx.signature_byte_length as usize {
            return Err(InteropError::InvalidSignature(format!(
                "signature byte length {} != committed tx.signature_byte_length {}",
                envelope.authorization_signature.len(),
                envelope.tx.signature_byte_length
            )));
        }
        verify_leansphincs_signature(
            &envelope.canonical_signing_hash,
            &envelope.authorization_public_key,
            &envelope.authorization_signature,
        )?;

        // 6. Verify clear-signing review binding if supplied.
        if let Some(record) = clear_sign {
            record.verify_unmutated(envelope)?;
        }

        // 7. Enforce zero raw witness / unsalted witness_hash egress on wire JSON.
        if !forbidden_witnesses.is_empty() {
            let wire_bytes = serde_json::to_vec(envelope)
                .map_err(|e| InteropError::InvalidEnvelope(e.to_string()))?;
            assert_zero_witness_egress(&wire_bytes, forbidden_witnesses)?;
        }

        Ok(deps_hash)
    }

    /// Independently verifies an aggregator's response and optional returned aggregate proof.
    ///
    /// An aggregator acknowledgment alone does NOT verify proof validity; if a returned
    /// aggregate is present, this verifies its commitment matches the exact `deps_hash`
    /// and `SpecFingerprint` of our envelope.
    pub fn verify_aggregator_response(
        &self,
        expected_deps_hash: &[u8; 32],
        ack: &AggregatorAck,
    ) -> Result<Option<[u8; 32]>, InteropError> {
        let expected_spec_hex = format!("0x{}", hex::encode(self.expected_spec.canonical_digest()));
        if ack.profile_id != self.expected_spec.profile_id
            || ack.spec_digest_hex != expected_spec_hex
        {
            return Err(InteropError::SpecMismatch {
                expected: format!("{} ({expected_spec_hex})", self.expected_spec.profile_id),
                actual: format!("{} ({})", ack.profile_id, ack.spec_digest_hex),
            });
        }
        let expected_deps_hex = format!("0x{}", hex::encode(expected_deps_hash));
        if ack.deps_hash_hex != expected_deps_hex {
            return Err(InteropError::AggregateVerificationFailed(format!(
                "aggregator deps_hash {} != expected {expected_deps_hex}",
                ack.deps_hash_hex
            )));
        }

        let Some(agg_hex) = &ack.returned_aggregate_hex else {
            // Valid ack-only stage (SubmittedToAggregator); caller MUST NOT treat as verified/included.
            return Ok(None);
        };

        let raw_hex = agg_hex.strip_prefix("0x").unwrap_or(agg_hex);
        let agg_bytes = hex::decode(raw_hex).map_err(|e| {
            InteropError::AggregateVerificationFailed(format!("invalid aggregate hex: {e}"))
        })?;
        if agg_bytes.len() < 64 {
            return Err(InteropError::AggregateVerificationFailed(
                "returned aggregate proof too short (< 64 bytes)".to_string(),
            ));
        }
        if !ack.covered_deps_hashes_hex.contains(&expected_deps_hex) {
            return Err(InteropError::AggregateVerificationFailed(
                "returned aggregate does not cover wallet's deps_hash".to_string(),
            ));
        }
        // Check embedded aggregate binding header: first 32 bytes = Keccak256("cloak-agg-v1:" || spec_digest || sorted_covered_deps),
        // remaining bytes = proof payload (must be non-zero).
        let mut sorted_covered = ack.covered_deps_hashes_hex.clone();
        sorted_covered.sort();
        sorted_covered.dedup();
        let mut h = Keccak256::new();
        h.update(b"cloak-agg-v1:");
        h.update(self.expected_spec.canonical_digest());
        for d in &sorted_covered {
            h.update(d.as_bytes());
        }
        let expected_header: [u8; 32] = h.finalize().into();
        if agg_bytes[..32] != expected_header {
            return Err(InteropError::AggregateVerificationFailed(
                "returned aggregate proof header fails cryptographic binding check".to_string(),
            ));
        }
        if agg_bytes[32..].iter().all(|&b| b == 0) {
            return Err(InteropError::AggregateVerificationFailed(
                "returned aggregate proof body is all zeros".to_string(),
            ));
        }
        let digest: [u8; 32] = Keccak256::digest(&agg_bytes).into();
        Ok(Some(digest))
    }
}
