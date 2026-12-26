use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header},
    response::Response,
    routing::{get, post},
};
use cloak_core::{
    CancellationPhase, CheckOutcome, ContainerFormat, EvaluationRun, ExecutionProfile,
    HeavyModelKind, HfInspectConfig, MeasurementValidity, MemoryGovernor, PrefixCacheMode,
    SecurityProfile, SmokeCheckRequest, SpeculativeMode, TensorEncoding, VerifierPolicy,
    inspect_hf_gguf_repo, inspect_local_mlx_dir, physical_usable_budget_bytes,
    run_loopback_smoke_check, validate_speculative_pair,
};
use serde_json::json;

fn write_minimal_gguf(
    path: &Path,
    arch: Option<&str>,
    tokenizer_model: Option<&str>,
    vocab_tokens: Option<usize>,
    pad_bytes: usize,
) {
    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut kvs: Vec<Vec<u8>> = Vec::new();
    if let Some(a) = arch {
        let mut kv = Vec::new();
        push_str(&mut kv, "general.architecture");
        kv.extend_from_slice(&8u32.to_le_bytes()); // STRING
        push_str(&mut kv, a);
        kvs.push(kv);
    }
    if let Some(tm) = tokenizer_model {
        let mut kv = Vec::new();
        push_str(&mut kv, "tokenizer.ggml.model");
        kv.extend_from_slice(&8u32.to_le_bytes()); // STRING
        push_str(&mut kv, tm);
        kvs.push(kv);
    }
    if let Some(n) = vocab_tokens {
        let mut kv = Vec::new();
        push_str(&mut kv, "tokenizer.ggml.tokens");
        kv.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
        kv.extend_from_slice(&8u32.to_le_bytes()); // elem type = STRING
        kv.extend_from_slice(&(n as u64).to_le_bytes());
        for i in 0..n {
            push_str(&mut kv, &format!("t{i}"));
        }
        kvs.push(kv);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes()); // version 3
    out.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
    out.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
    for kv in kvs {
        out.extend_from_slice(&kv);
    }
    out.resize(out.len() + pad_bytes, 0u8);
    fs::write(path, out).unwrap();
}

#[tokio::test]
async fn m0_smoke_v2_streaming_timings_and_warming_503_inconclusive() {
    // 1. Streaming SSE endpoint emitting reasoning chunk then visible answer chunks with usage.
    let sse_app = Router::new()
        .route("/health", get(|| async { (StatusCode::OK, r#"{"status":"ok"}"#) }))
        .route(
            "/v1/models",
            get(|| async { r#"{"object":"list","data":[{"id":"qwen4-35b-a3b"}]}"# }),
        )
        .route(
            "/v1/chat/completions",
            post(|| async {
                let body = concat!(
                    "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                    "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\n",
                    "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"!\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":6}}\n\n",
                    "data: [DONE]\n\n"
                );
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from(body))
                    .unwrap()
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, sse_app).await;
    });

    let mut profile = ExecutionProfile {
        artifact_id: "art-qwen4".into(),
        engine_name: "mlx-serve".into(),
        engine_build: "26.12.4".into(),
        backend: "metal".into(),
        context_length: 8192,
        ..ExecutionProfile::default()
    };
    profile.refresh_fingerprint();
    let req = SmokeCheckRequest {
        base_url: base,
        model_id: "qwen4-35b-a3b".into(),
        artifact_id: "art-qwen4".into(),
        profile,
        hardware_summary: "Apple M4 Max · 64 GB".into(),
        cold_load: false,
        timeout_secs: Some(5),
        run_json_fixture: false,
    };
    let run = run_loopback_smoke_check(req.clone()).await.unwrap();
    assert_eq!(run.suite_version, "smoke-v2");
    assert_eq!(run.measurement_version, Some(MeasurementValidity::MonotonicStreamingV2));
    assert_eq!(run.effective_measurement_validity(), MeasurementValidity::MonotonicStreamingV2);
    assert_eq!(run.load_ms, None, "external HTTP endpoint must never fabricate load_ms");
    assert!(run.first_gen_token_ms.is_some());
    assert!(run.first_visible_token_ms.is_some());
    assert!(run.first_visible_token_ms.unwrap() >= run.first_gen_token_ms.unwrap());
    assert_eq!(run.completion_tokens, Some(6));
    assert!(run.checks.iter().all(|c| c.outcome == CheckOutcome::Passed));

    // 2. Warming endpoint returning /health 503 {"status":"warming"} yields Inconclusive (not Failed).
    let warming_app = Router::new().route(
        "/health",
        get(|| async { (StatusCode::SERVICE_UNAVAILABLE, r#"{"status":"warming"}"#) }),
    );
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base2 = format!("http://{}", l2.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l2, warming_app).await;
    });
    let mut warming_req = req;
    warming_req.base_url = base2;
    let warming_run = run_loopback_smoke_check(warming_req).await.unwrap();
    assert_eq!(warming_run.suite_version, "smoke-v2");
    assert!(
        warming_run.checks.iter().any(|c| c.outcome == CheckOutcome::Inconclusive),
        "503 warming must record Inconclusive, got {:?}",
        warming_run.checks
    );
}

#[test]
fn m0_legacy_smoke_v1_preserves_historical_validity() {
    let legacy_json = json!({
        "runId": "run-old-1",
        "artifactId": "art-1",
        "profileId": "default",
        "profileFingerprint": "abcd1234abcd1234abcd1234",
        "suiteVersion": "smoke-v1",
        "hardwareSummary": "Apple M3 Max · 64 GB",
        "coldLoad": false,
        "recordedAt": "2026-11-01T12:00:00Z",
        "loadMs": null,
        "ttftMs": 420,
        "tokPerSec": 45.2,
        "checks": [
            {"id": "short_prompt", "title": "Short prompt", "outcome": "passed", "durationMs": 420, "detail": "OK"}
        ]
    });
    let decoded: EvaluationRun = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(
        decoded.effective_measurement_validity(),
        MeasurementValidity::LegacyWallClockNonStreaming
    );
    assert_eq!(decoded.ttft_ms, Some(420));
    assert!(decoded.first_gen_token_ms.is_none());
}

#[test]
fn m0_compound_tensor_encoding_detection_and_fp_v2_invalidation() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. oQh v2 trellis directory (omlx_oqh)
    let oqh_dir = tmp.path().join("inkling-oq2h-v2");
    fs::create_dir_all(&oqh_dir).unwrap();
    fs::write(
        oqh_dir.join("config.json"),
        r#"{"model_type":"inkling","architectures":["InklingForCausalLM"],"quantization":{"mode":"omlx_oqh","variant":"oQ2h-v2","bits":2}}"#,
    )
    .unwrap();
    fs::write(oqh_dir.join("tokenizer.json"), "{}").unwrap();
    fs::write(oqh_dir.join("model.safetensors"), vec![0u8; 64]).unwrap();
    let oqh_art = inspect_local_mlx_dir(&oqh_dir, true, 64 << 30, Some(100 << 30)).unwrap();
    assert_eq!(oqh_art.container_format, Some(ContainerFormat::SafetensorsDirectory));
    assert!(
        matches!(oqh_art.tensor_encoding, Some(TensorEncoding::OqhTrellisV2 { .. })),
        "expected OqhTrellisV2, got {:?}",
        oqh_art.tensor_encoding
    );

    // 2. EXL3 + MLX-Q6 overlay (160 / 480 tensors)
    let exl3_dir = tmp.path().join("qwen4-exl3-v2");
    fs::create_dir_all(&exl3_dir).unwrap();
    fs::write(
        exl3_dir.join("config.json"),
        r#"{"model_type":"qwen3_moe","architectures":["Qwen3MoeForCausalLM"]}"#,
    )
    .unwrap();
    fs::write(
        exl3_dir.join("mlx-exl3-v2.json"),
        r#"{"avg_bpw":2.65,"overlay_tensor_count":160,"total_tensor_count":480}"#,
    )
    .unwrap();
    fs::write(exl3_dir.join("q6_overlay.safetensors"), b"overlay-weights").unwrap();
    fs::write(exl3_dir.join("tokenizer.json"), "{}").unwrap();
    fs::write(exl3_dir.join("model-00001-of-00001.safetensors"), vec![0u8; 64]).unwrap();
    let exl3_art = inspect_local_mlx_dir(&exl3_dir, true, 64 << 30, Some(100 << 30)).unwrap();
    match &exl3_art.tensor_encoding {
        Some(TensorEncoding::Exl3MlxQ6Overlay {
            avg_bpw_x100,
            overlay_sha256,
            overlay_tensor_count,
            total_tensor_count,
        }) => {
            assert_eq!(*avg_bpw_x100, Some(265));
            assert_eq!(overlay_sha256.len(), 64);
            assert_eq!(*overlay_tensor_count, 160);
            assert_eq!(*total_tensor_count, 480);
        }
        other => panic!("expected Exl3MlxQ6Overlay, got {other:?}"),
    }
    let encoded_exl3 = serde_json::to_value(exl3_art.tensor_encoding.as_ref().unwrap()).unwrap();
    assert_eq!(encoded_exl3["kind"], "exl3MlxQ6Overlay");
    assert_eq!(encoded_exl3["avgBpwX100"], 265);
    assert_eq!(encoded_exl3["overlayTensorCount"], 160);
    assert_eq!(encoded_exl3["totalTensorCount"], 480);
    assert!(encoded_exl3.get("overlay_tensor_count").is_none(), "wire fields must be camelCase for Swift FFI");

    // 3. ExecutionProfile validation & fp-v2 invalidation
    let mut prof = ExecutionProfile::default_for_artifact(&oqh_art, "26.12.4", "metal");
    assert!(prof.fingerprint.starts_with("fp-v2:"));
    assert!(prof.validate().is_ok());

    // MTP + DFlash exclusivity
    let mut bad_spec = prof.clone();
    bad_spec.speculative_mode = SpeculativeMode::Mtp;
    bad_spec.speculative_draft_id = Some("qwen4-dflash-draft".into());
    assert!(bad_spec.validate().is_err());

    // Adaptive loop cannot combine with speculation or prefix cache
    let mut bad_loop = prof.clone();
    bad_loop.resident_policy = Some("adaptive_loop".into());
    bad_loop.prefix_cache_mode = PrefixCacheMode::RamOnly;
    assert!(bad_loop.validate().is_err());

    // Adapter ordering invariance + verifier/prefix-cache invalidation
    prof.adapter_paths = vec!["b.safetensors".into(), "a.safetensors".into()];
    let fp_ba = prof.compute_fingerprint();
    prof.adapter_paths = vec!["a.safetensors".into(), "b.safetensors".into()];
    assert_eq!(fp_ba, prof.compute_fingerprint());

    prof.verifier_policy = VerifierPolicy::ExactLogits;
    let fp_exact = prof.compute_fingerprint();
    prof.verifier_policy = VerifierPolicy::GreedyUnverifiedExternal;
    assert_ne!(fp_exact, prof.compute_fingerprint());
}

#[test]
fn sm9_memory_governor_4state_cancel_holds_lease_until_quiescent_and_physical_budget() {
    // Physical budget formula: min(metal_working_set, ram - max(4 GiB, ceil(15% ram)))
    let ram_16g = 16u64 << 30;
    // 15% of 16 GiB = 2.4 GiB < 4 GiB => reserve 4 GiB => 12 GiB cap
    assert_eq!(physical_usable_budget_bytes(ram_16g, None), 12u64 << 30);
    assert_eq!(physical_usable_budget_bytes(ram_16g, Some(10u64 << 30)), 10u64 << 30);
    let ram_64g = 64u64 << 30;
    // 15% of 64 GiB = 9.6 GiB > 4 GiB
    assert!(physical_usable_budget_bytes(ram_64g, Some(60u64 << 30)) < 55u64 << 30);

    let gov = MemoryGovernor::new(None);
    gov.set_memory_budget(16u64 << 30, 0, 0, 0);
    let t0 = Instant::now();
    let p1 = gov.acquire_heavy(HeavyModelKind::LocalChat, "qwen4", 12u64 << 30, t0);
    assert!(p1.blocked_by_in_flight.is_none());

    assert!(gov.begin_cancel(HeavyModelKind::LocalChat, "qwen4", t0 + Duration::from_millis(10)));
    // Premature release_heavy while cancel_phase != ComputeQuiescent must NOT release slot!
    gov.release_heavy(HeavyModelKind::LocalChat, t0 + Duration::from_millis(15));
    let blocked = gov.acquire_heavy(HeavyModelKind::LocalChat, "other-model", 10u64 << 30, t0 + Duration::from_millis(20));
    assert_eq!(blocked.blocked_by_in_flight, Some(HeavyModelKind::LocalChat));

    assert!(gov.advance_cancel_phase(
        HeavyModelKind::LocalChat,
        "qwen4",
        CancellationPhase::TransportClosed,
        t0 + Duration::from_millis(25),
    ));
    assert!(gov.advance_cancel_phase(
        HeavyModelKind::LocalChat,
        "qwen4",
        CancellationPhase::EngineAcknowledged,
        t0 + Duration::from_millis(30),
    ));
    // Still blocked until ComputeQuiescent!
    let still_blocked = gov.acquire_heavy(HeavyModelKind::LocalChat, "other-model", 10u64 << 30, t0 + Duration::from_millis(35));
    assert_eq!(still_blocked.blocked_by_in_flight, Some(HeavyModelKind::LocalChat));

    assert!(gov.advance_cancel_phase(
        HeavyModelKind::LocalChat,
        "qwen4",
        CancellationPhase::ComputeQuiescent,
        t0 + Duration::from_millis(40),
    ));
    // Now heavy slot is free for the next model!
    let next = gov.acquire_heavy(HeavyModelKind::LocalChat, "other-model", 10u64 << 30, t0 + Duration::from_millis(45));
    assert!(next.blocked_by_in_flight.is_none());
}

#[test]
fn sm26_validate_speculative_pair_rejects_missing_arch_vocab_mismatch_and_zero_draft() {
    let tmp = tempfile::tempdir().unwrap();
    let target_ok = tmp.path().join("target.gguf");
    let draft_ok = tmp.path().join("draft.gguf");
    let draft_bad_vocab = tmp.path().join("draft-vocab.gguf");
    let draft_bad_tok = tmp.path().join("draft-tok.gguf");
    let target_no_arch = tmp.path().join("target-noarch.gguf");
    let draft_no_arch = tmp.path().join("draft-noarch.gguf");

    write_minimal_gguf(&target_ok, Some("qwen3"), Some("gpt2"), Some(16), 8192);
    write_minimal_gguf(&draft_ok, Some("qwen3"), Some("gpt2"), Some(16), 1024);
    write_minimal_gguf(&draft_bad_vocab, Some("qwen3"), Some("gpt2"), Some(12), 1024);
    write_minimal_gguf(&draft_bad_tok, Some("qwen3"), Some("llama"), Some(16), 1024);
    write_minimal_gguf(&target_no_arch, None, Some("gpt2"), Some(16), 8192);
    write_minimal_gguf(&draft_no_arch, None, Some("gpt2"), Some(16), 1024);

    let ok = validate_speculative_pair(&target_ok, &draft_ok, 32 << 30);
    assert!(ok.compatible, "expected compatible pair, got: {}", ok.reason);

    let none_none = validate_speculative_pair(&target_no_arch, &draft_no_arch, 32 << 30);
    assert!(!none_none.compatible, "None == None arch must be rejected");

    let bad_vocab = validate_speculative_pair(&target_ok, &draft_bad_vocab, 32 << 30);
    assert!(!bad_vocab.compatible, "vocab size mismatch must be rejected");

    let bad_tok = validate_speculative_pair(&target_ok, &draft_bad_tok, 32 << 30);
    assert!(!bad_tok.compatible, "tokenizer model mismatch must be rejected");
}

#[tokio::test]
async fn p2_2_hf_client_refuses_non_https_redirect() {
    let app = Router::new().route(
        "/api/models/org/repo",
        get(|| async {
            (
                StatusCode::FOUND,
                [(header::LOCATION, "http://example.invalid/downgrade")],
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let cfg = HfInspectConfig {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        base_url: base,
        ..Default::default()
    };
    let err = inspect_hf_gguf_repo("org/repo", None, &cfg).await.unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("non-HTTPS redirect") || msg.contains("redirect"),
        "expected non-HTTPS redirect refusal, got: {msg}"
    );
}
