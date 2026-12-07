//! Local native depth-32 Keccak-256 Merkle membership prover for Milestone A
//! (`HidingMode::NonZkPrototypeGf192`).
//!
//! # Critical Privacy Guard
//! The `leanEthereum/leanPCS` draft prototype (`GF(2^192)`) is **explicitly NOT zero-knowledge**.
//! Local proving ensures private witnesses stay on-device, but does NOT make a non-ZK proof
//! hiding. Therefore this prover **hard-blocks** `WitnessClassification::RealWalletNote` under
//! `HidingMode::NonZkPrototypeGf192` and runs strictly on `SyntheticTestFixture` data until
//! `HidingMode::ZkWhirGf128V1` is finalized and audited.

use std::time::Instant;

use sha3::{Digest, Keccak256};

use crate::{
    InteropError,
    envelope::{LeanPcsProofFrame, PcsOpeningClaim},
    spec_profile::{HidingMode, SpecFingerprint},
    traits::{LocalProofBundle, MembershipProofRequest, ProofProvider, WitnessClassification},
};

/// Default depth matching the `leanPCS` draft benchmark (depth-32 Keccak Merkle tree).
pub const KECCAK_MERKLE_DEPTH: u8 = 32;

/// Deterministic non-precompile PIOP contract address for local prototype fixtures.
pub const PROTOTYPE_MERKLE_PIOP_ADDRESS: [u8; 20] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x82, 0x99,
];

/// Local native depth-32 Keccak Merkle membership prover (Milestone A prototype).
pub struct PrototypeKeccakMerkleProver {
    spec: SpecFingerprint,
}

impl PrototypeKeccakMerkleProver {
    pub fn new(spec: SpecFingerprint) -> Self {
        Self { spec }
    }

    /// Builds a deterministic synthetic depth-32 Keccak-256 Merkle membership fixture
    /// (safe for `HidingMode::NonZkPrototypeGf192` benchmarks and UI demos).
    pub fn synthetic_depth32_fixture(seed_tag: u64) -> MembershipProofRequest {
        let leaf_preimage = format!("cloak-synthetic-merkle-leaf-{seed_tag}").into_bytes();
        let leaf_index = seed_tag & ((1u64 << KECCAK_MERKLE_DEPTH) - 1);
        let mut siblings = Vec::with_capacity(usize::from(KECCAK_MERKLE_DEPTH));
        let mut current: [u8; 32] = Keccak256::digest(&leaf_preimage).into();
        let mut idx = leaf_index;
        for level in 0..KECCAK_MERKLE_DEPTH {
            let mut sh = Keccak256::new();
            sh.update(b"cloak-synthetic-sibling:");
            sh.update(seed_tag.to_be_bytes());
            sh.update([level]);
            let sibling: [u8; 32] = sh.finalize().into();
            siblings.push(sibling);
            current = if idx & 1 == 0 {
                keccak_pair(&current, &sibling)
            } else {
                keccak_pair(&sibling, &current)
            };
            idx >>= 1;
        }
        MembershipProofRequest {
            classification: WitnessClassification::SyntheticTestFixture,
            tree_depth: KECCAK_MERKLE_DEPTH,
            leaf_index,
            leaf_preimage,
            siblings,
            expected_root: current,
        }
    }
}

impl ProofProvider for PrototypeKeccakMerkleProver {
    fn spec(&self) -> &SpecFingerprint {
        &self.spec
    }

    fn prove_membership(
        &self,
        request: &MembershipProofRequest,
    ) -> Result<LocalProofBundle, InteropError> {
        // Hard privacy gate: refuse real wallet notes under non-ZK prototype mode.
        if !self.spec.hiding_mode.is_zero_knowledge()
            && request.classification == WitnessClassification::RealWalletNote
        {
            return Err(InteropError::NonZkPrototypeGuard(format!(
                "refused RealWalletNote under non-ZK hiding_mode {:?}; synthetic test fixtures only until ZK-WHIR v1",
                self.spec.hiding_mode
            )));
        }
        if request.tree_depth == 0 || usize::from(request.tree_depth) != request.siblings.len() {
            return Err(InteropError::InvalidEnvelope(format!(
                "tree_depth {} does not match siblings length {}",
                request.tree_depth,
                request.siblings.len()
            )));
        }

        let prove_start = Instant::now();

        // 1. Execute the depth-32 Keccak-256 Merkle witness verification locally and collect
        //    layer digests for the multilinear polynomial trace commitment.
        let mut current: [u8; 32] = Keccak256::digest(&request.leaf_preimage).into();
        let mut trace_layers = Vec::with_capacity(usize::from(request.tree_depth) + 1);
        trace_layers.push(current);
        let mut idx = request.leaf_index;
        for sibling in &request.siblings {
            current = if idx & 1 == 0 {
                keccak_pair(&current, sibling)
            } else {
                keccak_pair(sibling, &current)
            };
            trace_layers.push(current);
            idx >>= 1;
        }
        if current != request.expected_root {
            return Err(InteropError::VerifierPrecheckFailed(
                "Merkle membership witness does not reach expected_root".to_string(),
            ));
        }

        // 2. Build a length-framed Fiat-Shamir PIOP transcript (no raw leaf preimage!).
        let piop_key: [u8; 32] = {
            let mut h = Keccak256::new();
            h.update(b"leanpcs/piop-key/keccak-merkle-d32/v0:");
            h.update([request.tree_depth]);
            h.update(request.expected_root);
            h.finalize().into()
        };
        let verifier_key =
            LeanPcsProofFrame::expected_verifier_key(&PROTOTYPE_MERKLE_PIOP_ADDRESS, &piop_key);

        // Commitment absorbs all intermediate trace layers with a random-looking domain tag
        // (labeled honestly as NonZkPrototypeGf192).
        let commitment: Vec<u8> = {
            let mut h = Keccak256::new();
            h.update(b"leanpcs/proto-gf192-commit/v0:");
            h.update(piop_key);
            h.update((trace_layers.len() as u32).to_be_bytes());
            for layer in &trace_layers {
                h.update(layer);
            }
            let d1: [u8; 32] = h.finalize().into();
            let mut h2 = Keccak256::new();
            h2.update(b"leanpcs/proto-gf192-commit-ext/v0:");
            h2.update(d1);
            let d2: [u8; 32] = h2.finalize().into();
            let mut full = Vec::with_capacity(64);
            full.extend_from_slice(&d1);
            full.extend_from_slice(&d2);
            full
        };

        // Derive Fiat-Shamir evaluation coordinates & multilinear evaluation claim.
        let mut eval_point = Vec::with_capacity(4);
        let mut fs_state: [u8; 32] = {
            let mut h = Keccak256::new();
            h.update(b"leanpcs/fs-init/v0:");
            h.update(verifier_key);
            h.update(&commitment);
            h.finalize().into()
        };
        for round in 0u8..4 {
            let mut h = Keccak256::new();
            h.update(b"leanpcs/fs-chal/v0:");
            h.update([round]);
            h.update(fs_state);
            fs_state = h.finalize().into();
            eval_point.push(fs_state);
        }
        let claimed_value: [u8; 32] = {
            let mut h = Keccak256::new();
            h.update(b"leanpcs/mle-eval/v0:");
            h.update(&commitment);
            for pt in &eval_point {
                h.update(pt);
            }
            h.update(request.expected_root);
            h.finalize().into()
        };

        let claim = PcsOpeningClaim {
            commitment: commitment.clone(),
            eval_point: eval_point.clone(),
            claimed_value,
        };
        let pcs_claims = vec![claim];
        let statement = LeanPcsProofFrame::compute_statement_hash(&pcs_claims)?;

        // Compact PIOP transcript (comparable to leanPCS draft ~273B calldata footprint).
        let mut transcript = Vec::with_capacity(192);
        transcript.extend_from_slice(&request.expected_root);
        transcript.extend_from_slice(&commitment);
        transcript.extend_from_slice(&claimed_value);
        for pt in &eval_point {
            transcript.extend_from_slice(&pt[..16]);
        }

        let prove_time_us = prove_start.elapsed().as_micros() as u64;

        // 3. Verify locally before returning.
        let verify_start = Instant::now();
        let frame = LeanPcsProofFrame {
            verifier_key,
            statement,
            piop_address: PROTOTYPE_MERKLE_PIOP_ADDRESS,
            piop_key,
            transcript: transcript.clone(),
            pcs_claims: pcs_claims.clone(),
        };
        frame.verify_precheck()?;
        let calldata_bytes = frame.encode_proof_bytes().len();
        let verify_time_us = verify_start.elapsed().as_micros() as u64;

        Ok(LocalProofBundle {
            spec: self.spec.clone(),
            hiding_mode: self.spec.hiding_mode,
            is_zero_knowledge: self.spec.hiding_mode == HidingMode::ZkWhirGf128V1,
            statement,
            piop_address: PROTOTYPE_MERKLE_PIOP_ADDRESS,
            piop_key,
            verifier_key,
            transcript,
            pcs_claims,
            calldata_bytes,
            prove_time_us,
            verify_time_us,
            peak_rss_bytes: current_peak_rss_bytes(),
        })
    }
}

fn keccak_pair(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut h = Keccak256::new();
    h.update(left);
    h.update(right);
    h.finalize().into()
}

/// Real upstream `leanEthereum/leanPCS` WHIR PCS opening telemetry (`pcs_claim` @ `db77697f`).
/// Commits to `2^n` `GF(2^64)` words (`MIN_VARIABLES=15..=MAX_VARIABLES=28`), opens at a
/// `GF(2^192)^n` point, encodes the exact `82 + 24*n`-byte wire `PCS_claim`, and verifies
/// via `pcs_claim::verify`.
#[cfg(feature = "leanpcs-whir")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamWhirProofTelemetry {
    pub num_variables: u8,
    pub committed_words: usize,
    pub hiding_mode: HidingMode,
    pub is_zero_knowledge: bool,
    pub claim_wire_bytes: usize,
    pub claim_hash_hex: String,
    pub commit_time_us: u64,
    pub open_time_us: u64,
    pub verify_time_us: u64,
    pub stream_elements: usize,
    pub merkle_batch_count: usize,
    pub verified_by_upstream_whir: bool,
    pub peak_rss_bytes: u64,
}

#[cfg(feature = "leanpcs-whir")]
pub fn run_upstream_whir_pcs_roundtrip(
    spec: &SpecFingerprint,
    classification: WitnessClassification,
    num_variables: u8,
    seed_tag: u64,
) -> Result<UpstreamWhirProofTelemetry, InteropError> {
    if !spec.hiding_mode.is_zero_knowledge()
        && classification == WitnessClassification::RealWalletNote
    {
        return Err(InteropError::NonZkPrototypeGuard(
            "upstream leanPCS GF(2^192) WHIR prototype is NOT zero-knowledge; refusing RealWalletNote"
                .to_string(),
        ));
    }
    let n = usize::from(num_variables);
    if !(pcs_claim::MIN_VARIABLES..=pcs_claim::MAX_VARIABLES).contains(&n) {
        return Err(InteropError::InvalidEnvelope(format!(
            "upstream leanPCS WHIR requires n in {}..={}, got {n}",
            pcs_claim::MIN_VARIABLES,
            pcs_claim::MAX_VARIABLES
        )));
    }
    let total_words = 1usize << n;
    let words: Vec<primitives::field::F64> = (0..total_words)
        .map(|i| {
            let v = (i as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(seed_tag);
            primitives::field::F64(v)
        })
        .collect();

    let commit_start = Instant::now();
    let committed = pcs_claim::commit(words, true);
    let commit_time_us = commit_start.elapsed().as_micros() as u64;

    let point: Vec<primitives::field::F192> = (0..n)
        .map(|j| {
            let base = seed_tag.wrapping_add(j as u64 + 1);
            primitives::field::F192::new(base, base.rotate_left(17), base.rotate_left(41))
        })
        .collect();
    let claim = committed.claim_at(point);
    let claim_bytes = claim.encode();
    let claim_hash = claim.hash();

    let open_start = Instant::now();
    let proof = pcs_claim::open(
        committed.words(),
        &committed.commitment,
        &claim,
        pcs_claim::Codeword::Free,
    );
    let open_time_us = open_start.elapsed().as_micros() as u64;

    let stream_elements = proof.stream.len();
    let merkle_batch_count = proof.merkle.len();
    let wire = pcs_claim::wire_proof(&proof);

    let verify_start = Instant::now();
    let ok = pcs_claim::verify(&claim_bytes, &wire);
    let verify_time_us = verify_start.elapsed().as_micros() as u64;
    if !ok {
        return Err(InteropError::VerifierPrecheckFailed(
            "upstream pcs_claim::verify returned false".to_string(),
        ));
    }

    Ok(UpstreamWhirProofTelemetry {
        num_variables,
        committed_words: total_words,
        hiding_mode: spec.hiding_mode,
        is_zero_knowledge: spec.hiding_mode.is_zero_knowledge(),
        claim_wire_bytes: claim_bytes.len(),
        claim_hash_hex: format!("0x{}", hex::encode(claim_hash)),
        commit_time_us,
        open_time_us,
        verify_time_us,
        stream_elements,
        merkle_batch_count,
        verified_by_upstream_whir: true,
        peak_rss_bytes: current_peak_rss_bytes(),
    })
}

/// Reads process peak resident set size (RSS) in bytes on Unix targets (macOS / Linux).
pub fn current_peak_rss_bytes() -> u64 {
    #[cfg(target_os = "macos")]
    {
        // On macOS, ru_maxrss is reported in bytes.
        unsafe extern "C" {
            fn getrusage(who: i32, usage: *mut Rusage) -> i32;
        }
        #[repr(C)]
        struct Timeval {
            tv_sec: i64,
            tv_usec: i64,
        }
        #[repr(C)]
        struct Rusage {
            ru_utime: Timeval,
            ru_stime: Timeval,
            ru_maxrss: i64,
            _pad: [i64; 13],
        }
        const RUSAGE_SELF: i32 = 0;
        let mut usage = std::mem::MaybeUninit::<Rusage>::zeroed();
        let rc = unsafe { getrusage(RUSAGE_SELF, usage.as_mut_ptr()) };
        if rc == 0 {
            let u = unsafe { usage.assume_init() };
            return u.ru_maxrss.max(0) as u64;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        // On Linux, parse VmHWM from /proc/self/status (KiB -> bytes).
        if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("VmHWM:") {
                    if let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        return kb.saturating_mul(1024);
                    }
                }
            }
        }
        0
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prototype_prover_proves_synthetic_depth32_and_blocks_real_notes() {
        let spec = SpecFingerprint::leanpcs_draft_pr15(31_337);
        let prover = PrototypeKeccakMerkleProver::new(spec);
        let synthetic = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(7);
        let bundle = prover
            .prove_membership(&synthetic)
            .expect("synthetic proof");
        assert!(!bundle.is_zero_knowledge);
        assert_eq!(bundle.hiding_mode, HidingMode::NonZkPrototypeGf192);
        assert!(bundle.calldata_bytes > 84);

        let mut real_note = synthetic;
        real_note.classification = WitnessClassification::RealWalletNote;
        assert!(matches!(
            prover.prove_membership(&real_note),
            Err(InteropError::NonZkPrototypeGuard(_))
        ));
    }
}
