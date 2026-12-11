//! Reproducible client-side proving & PQ-authorization benchmark runner (`cloak-lean-bench`).
//!
//! Emits structured JSON compatible with:
//! - `ethereum/csp-benchmarks` (Ethproofs client-side proving schema), AND
//! - `leanEthereum/leanBench` (hardware-grouped JSON dashboard schema),
//!
//! plus raw per-run timings, cold/warm separation, explicit `hiding_mode`, and peak RSS.

use std::{
    env, fs,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use cloak_lean_interop::{
    auth_pq::LeanSphincsProvider,
    derivation::{DerivationProfile, Erc8499Root},
    prover::{
        PrototypeKeccakMerkleProver, UpstreamWhirProofTelemetry, current_peak_rss_bytes,
        run_upstream_whir_pcs_roundtrip,
    },
    spec_profile::SpecFingerprint,
    traits::{AuthorizationProvider, ProofProvider, WitnessClassification},
};
use serde::Serialize;

const BENCH_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HardwareMeta {
    os: &'static str,
    arch: &'static str,
    cpu_count: usize,
    rustc_target_features: Vec<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CspBenchmarkEntry {
    schema: &'static str,
    workload: String,
    proof_system_revision: String,
    parameter_set: String,
    hiding_mode: String,
    is_zero_knowledge: bool,
    evidence_level: String,
    security_bits_target: u32,
    runs: usize,
    cold_prove_ms: f64,
    warm_prove_median_ms: f64,
    warm_prove_runs_ms: Vec<f64>,
    verify_median_ms: f64,
    proof_calldata_bytes: usize,
    payload_bytes_kind: &'static str,
    preprocessing_download_bytes: usize,
    peak_rss_bytes: u64,
    hardware: HardwareMeta,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LeanBenchEntry {
    schema: &'static str,
    suite: &'static str,
    algorithm_param_set: String,
    derivation_profile_id: String,
    upstream_lean_vm_rev: String,
    keygen_ms: f64,
    erc8499_restore_ms: f64,
    cold_sign_ms: f64,
    warm_sign_median_ms: f64,
    warm_sign_runs_ms: Vec<f64>,
    verify_median_ms: f64,
    signature_bytes: usize,
    public_key_bytes: usize,
    cache_bytes: usize,
    peak_rss_bytes: u64,
    hardware: HardwareMeta,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BenchmarkReport {
    generated_at_unix: u64,
    cloak_crate: &'static str,
    spec_profiles: Vec<SpecFingerprint>,
    csp_benchmarks: Vec<CspBenchmarkEntry>,
    upstream_leanpcs_whir: Vec<UpstreamWhirProofTelemetry>,
    lean_bench: Vec<LeanBenchEntry>,
    notes: Vec<&'static str>,
}

fn hardware_meta() -> HardwareMeta {
    let mut feats = Vec::new();
    #[cfg(target_arch = "aarch64")]
    {
        feats.push("neon");
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    {
        feats.push("avx2");
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    {
        feats.push("avx512f");
    }
    HardwareMeta {
        os: env::consts::OS,
        arch: env::consts::ARCH,
        cpu_count: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
        rustc_target_features: feats,
    }
}

fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut out_path: Option<PathBuf> = None;
    let mut runs: usize = 5;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--runs" if i + 1 < args.len() => {
                runs = args[i + 1].parse().unwrap_or(5).max(1);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let daisugi = SpecFingerprint::daisugi_devnet_0();
    let leanpcs = SpecFingerprint::leanpcs_draft_pr15(31_337);
    let ethrex = SpecFingerprint::ethrex_eip8288_candidate(31_337);
    let eip8182 = SpecFingerprint::eip8182_draft(31_337);

    // 1. Milestone A Prototype Membership Proving benchmark (NonZkPrototypeGf192, synthetic only).
    let prover = PrototypeKeccakMerkleProver::new(leanpcs.clone());
    let req = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(42);
    let cold_bundle = prover.prove_membership(&req).expect("cold prototype proof");
    let mut warm_prove_ms = Vec::with_capacity(runs);
    let mut verify_ms = Vec::with_capacity(runs);
    for r in 0..runs {
        let req_i = PrototypeKeccakMerkleProver::synthetic_depth32_fixture(100 + r as u64);
        let b = prover
            .prove_membership(&req_i)
            .expect("warm prototype proof");
        warm_prove_ms.push(b.prove_time_us as f64 / 1000.0);
        verify_ms.push(b.verify_time_us as f64 / 1000.0);
    }

    let csp_entry = CspBenchmarkEntry {
        schema: "ethereum/csp-benchmarks/v1-compatible",
        workload: "keccak256-merkle-membership-depth32-synthetic".to_string(),
        proof_system_revision: leanpcs.upstream_pins.lean_pcs_rev.clone(),
        parameter_set: "leanpcs-pr15-gf192-prototype".to_string(),
        hiding_mode: "non_zk_prototype_gf192".to_string(),
        is_zero_knowledge: false,
        evidence_level: cold_bundle.evidence.level().as_str().to_string(),
        security_bits_target: 128,
        runs,
        cold_prove_ms: cold_bundle.prove_time_us as f64 / 1000.0,
        warm_prove_median_ms: median(&warm_prove_ms),
        warm_prove_runs_ms: warm_prove_ms,
        verify_median_ms: median(&verify_ms),
        proof_calldata_bytes: cold_bundle.calldata_bytes,
        payload_bytes_kind: "synthetic_frame_calldata_not_full_proof",
        preprocessing_download_bytes: 0,
        peak_rss_bytes: current_peak_rss_bytes(),
        hardware: hardware_meta(),
    };

    // 1B. Real upstream leanEthereum/leanPCS WHIR `pcs_claim` (`n=15` = 32,768 GF(2^64) words).
    let whir_n15 = run_upstream_whir_pcs_roundtrip(
        &leanpcs,
        WitnessClassification::SyntheticTestFixture,
        15,
        42,
    )
    .expect("upstream leanPCS WHIR n=15 commit/open/verify");

    let whir_csp_entry = CspBenchmarkEntry {
        schema: "ethereum/csp-benchmarks/v1-compatible",
        workload: "upstream-leanpcs-whir-pcs-claim-n15-gf2_64_gf2_192".to_string(),
        proof_system_revision: leanpcs.upstream_pins.lean_pcs_rev.clone(),
        parameter_set: "leanpcs-pr15-whir-rate1_2-n15-nonzk".to_string(),
        hiding_mode: "non_zk_prototype_gf192".to_string(),
        is_zero_knowledge: false,
        evidence_level: whir_n15.evidence_level.as_str().to_string(),
        security_bits_target: 128,
        runs: 1,
        cold_prove_ms: (whir_n15.commit_time_us + whir_n15.open_time_us) as f64 / 1000.0,
        warm_prove_median_ms: whir_n15.open_time_us as f64 / 1000.0,
        warm_prove_runs_ms: vec![whir_n15.open_time_us as f64 / 1000.0],
        verify_median_ms: whir_n15.verify_time_us as f64 / 1000.0,
        proof_calldata_bytes: whir_n15.claim_wire_bytes,
        payload_bytes_kind: "pcs_claim_wire_bytes_only_not_full_whir_opening_proof",
        preprocessing_download_bytes: 0,
        peak_rss_bytes: whir_n15.peak_rss_bytes,
        hardware: hardware_meta(),
    };

    // 2. ERC-8499 + real upstream leanVM lean_sphincs signing benchmark (`leanBench` compatible).
    let restore_start = Instant::now();
    let root = Erc8499Root::from_bip39(BENCH_MNEMONIC, "").expect("bench mnemonic");
    let restore_ms = restore_start.elapsed().as_micros() as f64 / 1000.0;

    let profile = DerivationProfile::erc8499_leansphincs_primary();
    let (mut signer, keygen_us) =
        LeanSphincsProvider::from_erc8499(&root, 0, profile.clone()).expect("keygen");
    let msg = [0x5au8; 32];
    signer.clear_cache();
    let cold_sig = signer.authorize_canonical_hash(&msg).expect("cold sign");
    let mut warm_sign_ms = Vec::with_capacity(runs);
    let mut sig_verify_ms = Vec::with_capacity(runs);
    for r in 0..runs {
        let mut m = msg;
        m[0] ^= r as u8;
        let art = signer.authorize_canonical_hash(&m).expect("warm sign");
        warm_sign_ms.push(art.signing_time_us as f64 / 1000.0);
        let vs = Instant::now();
        signer
            .verify_signature(&m, &art.public_key_bytes, &art.signature_bytes)
            .expect("verify");
        sig_verify_ms.push(vs.elapsed().as_micros() as f64 / 1000.0);
    }

    let lean_bench_entry = LeanBenchEntry {
        schema: "leanEthereum/leanBench/v1-compatible",
        suite: "wallet-pq-authorization-leansphincs",
        algorithm_param_set: profile.algorithm_param_set.clone(),
        derivation_profile_id: profile.derivation_profile_id.clone(),
        upstream_lean_vm_rev: leanpcs.upstream_pins.lean_vm_rev.clone(),
        keygen_ms: keygen_us as f64 / 1000.0,
        erc8499_restore_ms: restore_ms,
        cold_sign_ms: cold_sig.signing_time_us as f64 / 1000.0,
        warm_sign_median_ms: median(&warm_sign_ms),
        warm_sign_runs_ms: warm_sign_ms,
        verify_median_ms: median(&sig_verify_ms),
        signature_bytes: cold_sig.signature_bytes.len(),
        public_key_bytes: cold_sig.public_key_bytes.len(),
        cache_bytes: cold_sig.cache_bytes,
        peak_rss_bytes: current_peak_rss_bytes(),
        hardware: hardware_meta(),
    };

    let report = BenchmarkReport {
        generated_at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        cloak_crate: "cloak-lean-interop@0.1.0",
        spec_profiles: vec![daisugi, leanpcs, ethrex, eip8182],
        csp_benchmarks: vec![csp_entry, whir_csp_entry],
        upstream_leanpcs_whir: vec![whir_n15],
        lean_bench: vec![lean_bench_entry],
        notes: vec![
            "leanBench signing uses REAL upstream leanEthereum/leanVM `lean_sphincs` (5e77be1c): 32B PK, 7,740B signature, ERC-8499 HBKD/v1 seed.",
            "upstream_leanpcs_whir executes REAL upstream leanEthereum/leanPCS `pcs_claim` (db77697f) WHIR commit/open/verify over 2^15 GF(2^64) words (non-ZK GF(2^192) prototype; synthetic only).",
            "Do not conflate leanSPHINCS wallet benchmarks with XMSS/leanSig validator benchmarks or NIST SLH-DSA baselines.",
            "No private wallet keys, phrases, or real user notes are included in this export.",
        ],
    };

    let json = serde_json::to_string_pretty(&report).expect("serialize benchmark report");
    if let Some(path) = out_path {
        fs::write(&path, &json).expect("write benchmark output");
        eprintln!("cloak-lean-bench: wrote {}", path.display());
    } else {
        println!("{json}");
    }
}
