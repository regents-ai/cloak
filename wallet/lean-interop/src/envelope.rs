//! Protocol-canonical codecs for EIP-8141 proof frames, EIP-8288 dependency tuples,
//! Daisugi `devnet-0` `eth_sendProofWrapper`, and `leanPCS` PR #15 `LEANPCS_VERIFIER`.
//!
//! Follows strict length-framed canonical encodings (reviewed against `arkworks-rs/spongefish`
//! canonical decoding rules) and reproduces exact upstream protocol hashes separately from
//! Cloak's local clear-signing/audit digest.

use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::{
    InteropError,
    spec_profile::{ProtocolDialect, SpecFingerprint},
};

/// Minimum length of a multilinear polynomial commitment in `leanPCS` (32 bytes = full digest).
pub const MIN_COMMITMENT_BYTES: usize = 32;

/// One EIP-8288 dependency triple `(scheme, data_hash, verification_key_hash)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyTriple {
    pub scheme: u8,
    pub data_hash: [u8; 32],
    pub verification_key_hash: [u8; 32],
}

/// One multilinear PCS opening claim `(commitment, eval_point, claimed_value)` for `leanPCS`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcsOpeningClaim {
    /// Full commitment bytes (must be >= 32 bytes; truncated commitments are rejected).
    pub commitment: Vec<u8>,
    /// Evaluation point field elements (length-framed canonical bytes).
    pub eval_point: Vec<[u8; 32]>,
    /// Claimed multilinear evaluation (32-byte canonical encoding).
    pub claimed_value: [u8; 32],
}

impl PcsOpeningClaim {
    /// Absorbs the FULL commitment bytes, evaluation point length + coordinates, and claimed
    /// value into a domain-separated canonical claim digest (prevents commitment malleability).
    pub fn canonical_digest(&self) -> Result<[u8; 32], InteropError> {
        if self.commitment.len() < MIN_COMMITMENT_BYTES {
            return Err(InteropError::CommitmentMalleability(format!(
                "PCS commitment length {} < minimum {} bytes",
                self.commitment.len(),
                MIN_COMMITMENT_BYTES
            )));
        }
        if self.commitment.iter().all(|&b| b == 0) {
            return Err(InteropError::CommitmentMalleability(
                "all-zero PCS commitment rejected".to_string(),
            ));
        }
        if self.eval_point.is_empty() {
            return Err(InteropError::InvalidEnvelope(
                "PCS evaluation point must be non-empty".to_string(),
            ));
        }
        let mut h = Keccak256::new();
        h.update(b"leanpcs/claim/v1");
        h.update((self.commitment.len() as u32).to_be_bytes());
        h.update(&self.commitment);
        h.update((self.eval_point.len() as u32).to_be_bytes());
        for coord in &self.eval_point {
            h.update(coord);
        }
        h.update(self.claimed_value);
        Ok(h.finalize().into())
    }
}

/// One `leanPCS` PR #15 proof frame payload:
/// `proof = statement(32) || piop(20) || piop_key(32) || transcript`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsProofFrame {
    /// Verifier key bound to `keccak256(piop || piop_key)`.
    pub verifier_key: [u8; 32],
    /// Statement hash committing to the ordered `pcs_claims`.
    pub statement: [u8; 32],
    /// 20-byte PIOP contract address (must not be a precompile or zero address).
    pub piop_address: [u8; 20],
    /// 32-byte PIOP application verification key.
    pub piop_key: [u8; 32],
    /// PIOP transcript bytes (contains NO opening proofs and NO raw witnesses).
    pub transcript: Vec<u8>,
    /// Ordered PCS claims hashed to `statement`.
    pub pcs_claims: Vec<PcsOpeningClaim>,
}

impl LeanPcsProofFrame {
    /// Computes the exact PR #15 `LEANPCS_VERIFIER` key precheck: `keccak256(piop || piop_key)`.
    pub fn expected_verifier_key(piop_address: &[u8; 20], piop_key: &[u8; 32]) -> [u8; 32] {
        let mut h = Keccak256::new();
        h.update(piop_address);
        h.update(piop_key);
        h.finalize().into()
    }

    /// Computes the canonical statement hash over the ordered PCS claims.
    pub fn compute_statement_hash(claims: &[PcsOpeningClaim]) -> Result<[u8; 32], InteropError> {
        if claims.is_empty() {
            return Err(InteropError::InvalidEnvelope(
                "leanPCS statement must contain at least one PCS claim".to_string(),
            ));
        }
        let mut h = Keccak256::new();
        h.update(b"leanpcs/statement/v1");
        h.update((claims.len() as u32).to_be_bytes());
        for claim in claims {
            h.update(claim.canonical_digest()?);
        }
        Ok(h.finalize().into())
    }

    /// Encodes the exact PR #15 wire `proof` bytes: `statement || piop || piop_key || transcript`.
    pub fn encode_proof_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + 20 + 32 + self.transcript.len());
        out.extend_from_slice(&self.statement);
        out.extend_from_slice(&self.piop_address);
        out.extend_from_slice(&self.piop_key);
        out.extend_from_slice(&self.transcript);
        out
    }

    /// Runs the stateless PR #15 `leanpcs_verifier` prechecks (key binding, non-precompile
    /// PIOP address, statement hash match across all ordered PCS claims).
    pub fn verify_precheck(&self) -> Result<(), InteropError> {
        // Reject zero or Ethereum precompile range (0x01..=0x1ff).
        let is_zero = self.piop_address.iter().all(|&b| b == 0);
        let is_precompile = self.piop_address[..18].iter().all(|&b| b == 0)
            && u16::from_be_bytes([self.piop_address[18], self.piop_address[19]]) <= 0x01ff;
        if is_zero || is_precompile {
            return Err(InteropError::VerifierPrecheckFailed(
                "PIOP address cannot be zero or a precompile".to_string(),
            ));
        }
        let expected_key = Self::expected_verifier_key(&self.piop_address, &self.piop_key);
        if expected_key != self.verifier_key {
            return Err(InteropError::VerifierPrecheckFailed(
                "keccak256(piop || piop_key) != verifier_key".to_string(),
            ));
        }
        let expected_stmt = Self::compute_statement_hash(&self.pcs_claims)?;
        if expected_stmt != self.statement {
            return Err(InteropError::VerifierPrecheckFailed(
                "statement hash does not match ordered PCS claims".to_string(),
            ));
        }
        Ok(())
    }
}

/// Core semantic fields of an EIP-8141 frame transaction (`type 0x06`) with EIP-8250 keyed nonce.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameTransactionPayload {
    pub chain_id: u64,
    /// EIP-8250 keyed nonce `(nonce_key, nonce_seq)`.
    pub nonce_key: [u8; 24],
    pub nonce_seq: u64,
    /// Sender smart-account address (20 bytes).
    pub sender: [u8; 20],
    /// Target / recipient address (20 bytes).
    pub recipient: [u8; 20],
    /// Value in wei (decimal base-unit string, never float).
    pub value_wei: String,
    /// Ordered execution calldata bytes (e.g., Kohaku/RAILGUN calldata or membership call).
    pub calldata: Vec<u8>,
    /// EIP-8141 `[max_fee_per_gas, max_priority_fee_per_gas]` in wei.
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub verification_gas_limit: u64,
    pub execution_gas_limit: u64,
    /// Expected length in bytes of the PQ signature (committed in EIP-8141 per EIPs#12502).
    pub signature_byte_length: u32,
    /// Ordered EIP-8141 frame execution tags (changing order changes canonical signing hash).
    pub frame_order: Vec<String>,
}

/// Wrapper mode matching `leanPCS` PR #15 / EIP-8288.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapperProofMode {
    /// Mode `0`: one STARK per statement/dependency (bounded by `MAX_PCS_STATEMENTS_PER_TX`).
    PerStatement = 0,
    /// Mode `1`: one recursive STARK covering up to `MAX_PCS_STATEMENTS_PER_WRAPPER`.
    RecursiveAggregate = 1,
}

/// Complete EIP-8141 + EIP-8288 / Daisugi / `leanPCS` envelope ready for local verification
/// and submission to a builder/mempool aggregator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyEnvelope {
    pub spec: SpecFingerprint,
    pub tx: FrameTransactionPayload,
    pub wrapper_mode: WrapperProofMode,
    /// EIP-8288 dependency triples (sorted & deduplicated when computing `deps_hash`).
    pub dependencies: Vec<DependencyTriple>,
    /// Optional `leanPCS` PR #15 proof frames (empty for signature-only Daisugi wrappers).
    #[serde(default)]
    pub lean_pcs_frames: Vec<LeanPcsProofFrame>,
    /// Exact protocol-canonical signing hash (commits to `tx`, `spec.dialect`, `frame_order`,
    /// `signature_byte_length`, and `deps_hash`).
    pub canonical_signing_hash: [u8; 32],
    /// PQ authorization signature bytes (if already signed).
    #[serde(default)]
    pub authorization_signature: Vec<u8>,
    /// Public key bytes for the active authorization scheme.
    #[serde(default)]
    pub authorization_public_key: Vec<u8>,
    /// Optional local wrapper proof bytes (never included in canonical on-chain tx payload).
    #[serde(default)]
    pub wrapper_proof_bytes: Vec<u8>,
}

/// Exact PR #15 `get_deps_hash(deps)` encoding:
/// sorts & deduplicates triples, then hashes `concat(31_zero_bytes || scheme || data_hash || vk_hash)`
/// with Keccak-256 (matching Daisugi `DEPS_HASH = keccak256` and PR #15).
pub fn compute_deps_hash(
    dialect: ProtocolDialect,
    deps: &[DependencyTriple],
) -> Result<[u8; 32], InteropError> {
    if deps.is_empty() {
        return Err(InteropError::InvalidEnvelope(
            "dependency envelope must declare at least one dependency".to_string(),
        ));
    }
    let mut sorted = deps.to_vec();
    sorted.sort();
    sorted.dedup();
    if sorted.len() != deps.len() {
        return Err(InteropError::InvalidEnvelope(
            "duplicate dependency triples rejected".to_string(),
        ));
    }

    match dialect {
        ProtocolDialect::DaisugiDevnet0 => {
            // Daisugi devnet-0 hashes leanSPHINCS (0x10) and leanSTARK (0x11) lists separately,
            // with 0x11 domain-tagged `eip8288/leanstark-deps`.
            let mut h_sphincs = Keccak256::new();
            let mut h_stark = Keccak256::new();
            h_stark.update(b"eip8288/leanstark-deps");
            let mut has_stark = false;
            for d in &sorted {
                match d.scheme {
                    0x10 => {
                        h_sphincs.update([0u8; 31]);
                        h_sphincs.update([d.scheme]);
                        h_sphincs.update(d.data_hash);
                        h_sphincs.update(d.verification_key_hash);
                    }
                    0x11 => {
                        has_stark = true;
                        h_stark.update([0u8; 31]);
                        h_stark.update([d.scheme]);
                        h_stark.update(d.data_hash);
                        h_stark.update(d.verification_key_hash);
                    }
                    other => {
                        return Err(InteropError::InvalidEnvelope(format!(
                            "unknown Daisugi devnet-0 scheme 0x{other:02x} (only 0x10 and 0x11 accepted)"
                        )));
                    }
                }
            }
            let mut root = Keccak256::new();
            root.update(b"daisugi-devnet-0/deps-root/v1");
            root.update(h_sphincs.finalize());
            if has_stark {
                root.update(h_stark.finalize());
            }
            Ok(root.finalize().into())
        }
        ProtocolDialect::LeanPcsDraftPr15
        | ProtocolDialect::EthrexEip8288Candidate
        | ProtocolDialect::Eip8182Draft => {
            // Exact PR #15 single digest encoding:
            // DEPS_HASH(concat(31_zero_bytes || scheme || data_hash || vk_hash))
            let mut h = Keccak256::new();
            for d in &sorted {
                h.update([0u8; 31]);
                h.update([d.scheme]);
                h.update(d.data_hash);
                h.update(d.verification_key_hash);
            }
            Ok(h.finalize().into())
        }
    }
}

/// Computes the byte-exact protocol-canonical signing hash for a frame transaction under a
/// specific `SpecFingerprint` dialect (commits to signature length per EIPs#12502, fees,
/// frame ordering, verifier ID, and `deps_hash`).
pub fn compute_canonical_signing_hash(
    spec: &SpecFingerprint,
    tx: &FrameTransactionPayload,
    deps_hash: &[u8; 32],
) -> Result<[u8; 32], InteropError> {
    if tx.chain_id != spec.chain_id {
        return Err(InteropError::SpecMismatch {
            expected: format!("chain_id={}", spec.chain_id),
            actual: format!("chain_id={}", tx.chain_id),
        });
    }
    if tx.frame_order.is_empty() {
        return Err(InteropError::InvalidEnvelope(
            "frame_order must be non-empty".to_string(),
        ));
    }
    if tx.max_priority_fee_per_gas > tx.max_fee_per_gas {
        return Err(InteropError::InvalidEnvelope(
            "max_priority_fee_per_gas cannot exceed max_fee_per_gas".to_string(),
        ));
    }

    let mut h = Keccak256::new();
    h.update([spec.frame_tx_type]);
    let dialect_tag: &[u8] = match spec.dialect {
        ProtocolDialect::DaisugiDevnet0 => b"eip8141/daisugi-devnet-0/sig-hash/v1",
        ProtocolDialect::LeanPcsDraftPr15 => b"eip8141/leanpcs-pr15/sig-hash/v1",
        ProtocolDialect::EthrexEip8288Candidate => b"eip8141/ethrex-eip8288/sig-hash/v1",
        ProtocolDialect::Eip8182Draft => b"eip8141/eip8182-draft/sig-hash/v1",
    };
    h.update((dialect_tag.len() as u16).to_be_bytes());
    h.update(dialect_tag);
    h.update(tx.chain_id.to_be_bytes());
    h.update(tx.nonce_key);
    h.update(tx.nonce_seq.to_be_bytes());
    h.update(tx.sender);
    h.update(tx.recipient);
    h.update((tx.value_wei.len() as u16).to_be_bytes());
    h.update(tx.value_wei.as_bytes());
    h.update((tx.calldata.len() as u32).to_be_bytes());
    h.update(&tx.calldata);
    h.update(tx.max_fee_per_gas.to_be_bytes());
    h.update(tx.max_priority_fee_per_gas.to_be_bytes());
    h.update(tx.verification_gas_limit.to_be_bytes());
    h.update(tx.execution_gas_limit.to_be_bytes());
    // EIPs#12502: signature hash commits to signature byte length.
    h.update(tx.signature_byte_length.to_be_bytes());
    // Commit to exact frame order.
    h.update((tx.frame_order.len() as u16).to_be_bytes());
    for frame in &tx.frame_order {
        h.update((frame.len() as u16).to_be_bytes());
        h.update(frame.as_bytes());
    }
    if let Some(vid) = &spec.verifier_id_hex {
        h.update((vid.len() as u16).to_be_bytes());
        h.update(vid.as_bytes());
    }
    h.update(deps_hash);
    Ok(h.finalize().into())
}

/// Encodes a `DependencyEnvelope` into the Daisugi `eth_sendProofWrapper` JSON-RPC parameter
/// object so Cloak fixtures can be submitted directly to Daisugi / mock / ethrex endpoints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofWrapperRpcPayload {
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub tx_type: String,
    pub wrapper_mode: u8,
    pub deps_hash_hex: String,
    pub canonical_signing_hash_hex: String,
    pub encoded_envelope_hex: String,
}

impl DependencyEnvelope {
    pub fn to_rpc_wrapper_payload(&self) -> Result<ProofWrapperRpcPayload, InteropError> {
        let deps_hash = compute_deps_hash(self.spec.dialect, &self.dependencies)?;
        let encoded =
            serde_json::to_vec(self).map_err(|e| InteropError::InvalidEnvelope(e.to_string()))?;
        Ok(ProofWrapperRpcPayload {
            profile_id: self.spec.profile_id.clone(),
            spec_digest_hex: format!("0x{}", hex::encode(self.spec.canonical_digest())),
            tx_type: format!("0x{:02x}", self.spec.frame_tx_type),
            wrapper_mode: self.wrapper_mode as u8,
            deps_hash_hex: format!("0x{}", hex::encode(deps_hash)),
            canonical_signing_hash_hex: format!("0x{}", hex::encode(self.canonical_signing_hash)),
            encoded_envelope_hex: format!("0x{}", hex::encode(encoded)),
        })
    }
}
