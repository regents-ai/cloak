//! Clear-signing binding, review-to-sign mutation guard, and zero-witness-egress checks.
//!
//! Incorporates lessons from:
//! - **ZKNOX (`ZKNOX-HW-PRIVACY`):** signing an opaque 32-byte digest requires a clear-signing
//!   chain connecting human-readable intent -> canonical encoding -> protocol signing hash ->
//!   signature.
//! - **Ambire:** any mutation to the transaction after user review forces renewed confirmation.
//! - **Privacy audit (4H):** neither raw private witnesses nor unsalted witness hashes may ever
//!   appear in outbound wire payloads.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{CryptoPosture, InteropError, envelope::DependencyEnvelope};

/// Plain-language review intent presented to the user before authorization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanReadableIntent {
    pub action_summary: String,
    pub chain_id: u64,
    pub recipient_display: String,
    pub asset_symbol: String,
    pub amount_decimal: String,
    pub max_network_fee_wei: String,
    pub protocol_profile_id: String,
    pub crypto_posture: CryptoPosture,
}

/// Auditable clear-signing fixture linking human review -> canonical tx -> protocol hash -> sig.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearSigningRecord {
    pub intent: HumanReadableIntent,
    pub canonical_protocol_signing_hash: [u8; 32],
    /// Local audit digest binding BOTH the human-readable review fields AND the exact
    /// canonical protocol signing hash (distinct from the protocol-defined signing hash).
    pub local_clear_signing_digest: [u8; 32],
}

impl ClearSigningRecord {
    pub fn bind(
        intent: HumanReadableIntent,
        envelope: &DependencyEnvelope,
    ) -> Result<Self, InteropError> {
        validate_intent_matches_envelope(&intent, envelope)?;
        let digest = compute_local_clear_signing_digest(&intent, &envelope.canonical_signing_hash);
        Ok(Self {
            intent,
            canonical_protocol_signing_hash: envelope.canonical_signing_hash,
            local_clear_signing_digest: digest,
        })
    }

    /// Re-verifies that the envelope at sign/broadcast time has NOT drifted from the exact
    /// reviewed intent and canonical signing hash.
    pub fn verify_unmutated(&self, envelope: &DependencyEnvelope) -> Result<(), InteropError> {
        if envelope.canonical_signing_hash != self.canonical_protocol_signing_hash {
            return Err(InteropError::ReviewMutationDetected(
                "canonical signing hash mutated after user review; renewed confirmation required"
                    .to_string(),
            ));
        }
        validate_intent_matches_envelope(&self.intent, envelope)?;
        let recomputed =
            compute_local_clear_signing_digest(&self.intent, &envelope.canonical_signing_hash);
        if recomputed != self.local_clear_signing_digest {
            return Err(InteropError::ReviewMutationDetected(
                "local clear-signing audit digest mismatch".to_string(),
            ));
        }
        Ok(())
    }
}

fn validate_intent_matches_envelope(
    intent: &HumanReadableIntent,
    envelope: &DependencyEnvelope,
) -> Result<(), InteropError> {
    if intent.chain_id != envelope.tx.chain_id {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed chain_id {} != envelope chain_id {}",
            intent.chain_id, envelope.tx.chain_id
        )));
    }
    if intent.protocol_profile_id != envelope.spec.profile_id {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed profile {} != envelope profile {}",
            intent.protocol_profile_id, envelope.spec.profile_id
        )));
    }
    let expected_recipient = format!("0x{}", hex::encode(envelope.tx.recipient));
    if !intent
        .recipient_display
        .trim()
        .eq_ignore_ascii_case(&expected_recipient)
    {
        return Err(InteropError::ReviewMutationDetected(format!(
            "reviewed recipient {} != envelope recipient {expected_recipient}",
            intent.recipient_display
        )));
    }
    let tx_wei = envelope.tx.value_wei.trim().parse::<u128>().map_err(|_| {
        InteropError::ReviewMutationDetected("malformed envelope tx.value_wei".to_string())
    })?;
    if intent.asset_symbol.trim().eq_ignore_ascii_case("ETH") {
        let displayed_wei = parse_decimal_wei(&intent.amount_decimal).ok_or_else(|| {
            InteropError::ReviewMutationDetected(format!(
                "invalid ETH amount_decimal: {}",
                intent.amount_decimal
            ))
        })?;
        if displayed_wei != tx_wei {
            return Err(InteropError::ReviewMutationDetected(format!(
                "reviewed ETH amount ({} -> {displayed_wei} wei) != envelope value_wei {tx_wei}",
                intent.amount_decimal
            )));
        }
    }
    Ok(())
}

fn parse_decimal_wei(raw: &str) -> Option<u128> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('-') || s.starts_with('+') {
        return None;
    }
    let (whole_str, frac_str) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s, ""),
    };
    if whole_str.is_empty() && frac_str.is_empty() {
        return None;
    }
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) || !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac_str.len() > 18 {
        return None;
    }
    let whole = if whole_str.is_empty() { 0u128 } else { whole_str.parse::<u128>().ok()? };
    let mut padded = frac_str.to_owned();
    while padded.len() < 18 {
        padded.push('0');
    }
    let frac = padded.parse::<u128>().ok()?;
    whole.checked_mul(1_000_000_000_000_000_000u128)?.checked_add(frac)
}

pub fn compute_local_clear_signing_digest(
    intent: &HumanReadableIntent,
    canonical_signing_hash: &[u8; 32],
) -> [u8; 32] {
    let encoded_intent =
        serde_json::to_vec(intent).expect("HumanReadableIntent serialization is infallible");
    let mut h = Keccak256::new();
    h.update(b"cloak/clear-signing-audit/v1:");
    h.update((encoded_intent.len() as u32).to_be_bytes());
    h.update(&encoded_intent);
    h.update(canonical_signing_hash);
    h.finalize().into()
}

/// Local-only witness sensitivity guardrail.
///
/// Scans any outbound wire payload (`DependencyEnvelope` JSON/hex bytes) to guarantee that
/// neither raw private witness material nor its unsalted SHA-256 / Keccak-256 hash ever
/// crosses the wire to an aggregator, RPC, or peer.
pub fn assert_zero_witness_egress(
    outbound_wire_bytes: &[u8],
    forbidden_raw_witnesses: &[&[u8]],
) -> Result<(), InteropError> {
    let wire_utf8_lower = String::from_utf8_lossy(outbound_wire_bytes).to_ascii_lowercase();
    for witness in forbidden_raw_witnesses {
        if witness.len() >= 16 {
            if outbound_wire_bytes
                .windows(witness.len())
                .any(|w| w == *witness)
            {
                return Err(InteropError::WitnessEgressBlocked(
                    "raw private witness bytes detected in outbound wire payload".to_string(),
                ));
            }
            let witness_hex = hex::encode(witness);
            if wire_utf8_lower.contains(&witness_hex) {
                return Err(InteropError::WitnessEgressBlocked(
                    "hex-encoded raw witness detected in outbound wire payload".to_string(),
                ));
            }
        }
        // Also forbid unsalted Keccak-256(witness) and SHA-256(witness) — neither is a hiding commitment.
        let unsalted_keccak: [u8; 32] = Keccak256::digest(witness).into();
        let unsalted_sha256: [u8; 32] = sha2::Sha256::digest(witness).into();
        for digest in [unsalted_keccak, unsalted_sha256] {
            let digest_hex = hex::encode(digest);
            let digest_json_array = serde_json::to_string(&digest.to_vec()).unwrap_or_default();
            if outbound_wire_bytes.windows(32).any(|w| w == digest)
                || wire_utf8_lower.contains(&digest_hex)
                || (!digest_json_array.is_empty() && wire_utf8_lower.contains(&digest_json_array))
            {
                return Err(InteropError::WitnessEgressBlocked(
                    "unsalted witness_hash detected in outbound wire payload (not a hiding commitment)"
                        .to_string(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn witness_egress_guard_blocks_raw_witness_and_unsalted_hash() {
        let secret_note = b"secret-railgun-note-preimage-0123456789";
        let unsalted_hash: [u8; 32] = Keccak256::digest(secret_note).into();
        let ok_wire = b"{\"statement\":\"0xdeadbeef\"}";
        assert!(assert_zero_witness_egress(ok_wire, &[secret_note]).is_ok());
        assert!(matches!(
            assert_zero_witness_egress(secret_note, &[secret_note]),
            Err(InteropError::WitnessEgressBlocked(_))
        ));
        let leaked_hash_wire = format!("{{\"witnessHash\":\"0x{}\"}}", hex::encode(unsalted_hash));
        assert!(matches!(
            assert_zero_witness_egress(leaked_hash_wire.as_bytes(), &[secret_note]),
            Err(InteropError::WitnessEgressBlocked(_))
        ));
    }
}
