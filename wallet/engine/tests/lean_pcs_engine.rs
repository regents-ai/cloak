//! End-to-end engine tests for Phase 5 experimental `leanPCS`, Daisugi `devnet-0`,
//! ERC-8499 PQ key derivation, and chaos aggregator failure handling.

#![cfg(feature = "lean-pcs-experimental")]

use cloak_lean_interop::{
    aggregator::build_mock_aggregate_proof_hex, spec_profile::SpecFingerprint,
};
use cloak_wallet::{
    keys,
    lean_pcs::{
        LeanPcsBuildEnvelopeRequest, LeanPcsProveRequest, LeanPcsStatusRequest, handle_benchmark,
        handle_build_envelope, handle_prove_prototype, handle_status,
    },
    protocol::Code,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const TEST_PHRASE: &str = "test test test test test test test test test test test junk";

async fn spawn_mock_aggregator(mode: &'static str, chain_id: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut raw_bytes = Vec::new();
            let mut chunk = [0u8; 8192];
            let mut expected_total: Option<usize> = None;
            while let Ok(n) = stream.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                raw_bytes.extend_from_slice(&chunk[..n]);
                if expected_total.is_none()
                    && let Some(pos) = raw_bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&raw_bytes[..pos]);
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + content_len);
                }
                if let Some(total) = expected_total
                    && raw_bytes.len() >= total
                {
                    break;
                }
            }
            let raw = String::from_utf8_lossy(&raw_bytes);
            let Some((_, body)) = raw.split_once("\r\n\r\n") else {
                continue;
            };
            let payload: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let p = &payload["params"][0];
            let profile_id = p["profileId"].as_str().unwrap_or("");
            let spec_digest_hex = p["specDigestHex"].as_str().unwrap_or("");
            let deps_hash_hex = p["depsHashHex"].as_str().unwrap_or("");
            let spec = if profile_id.starts_with("daisugi") {
                SpecFingerprint::daisugi_devnet_0()
            } else {
                SpecFingerprint::leanpcs_draft_pr15(chain_id)
            };
            let (ack_profile, ack_spec, agg, covered) = match mode {
                "ack-only" => (
                    profile_id.to_string(),
                    spec_digest_hex.to_string(),
                    serde_json::Value::Null,
                    serde_json::json!([]),
                ),
                "corrupt" => (
                    profile_id.to_string(),
                    spec_digest_hex.to_string(),
                    serde_json::Value::String(format!("0x{}", hex::encode([0xbbu8; 64]))),
                    serde_json::json!([deps_hash_hex]),
                ),
                "wrong-spec" => (
                    "drifted-profile-000".to_string(),
                    format!("0x{}", hex::encode([0x12u8; 32])),
                    serde_json::Value::Null,
                    serde_json::json!([]),
                ),
                _ => {
                    let hex_agg = build_mock_aggregate_proof_hex(
                        &spec,
                        &[deps_hash_hex.to_string()],
                        b"engine-test-agg",
                    );
                    (
                        profile_id.to_string(),
                        spec_digest_hex.to_string(),
                        serde_json::Value::String(hex_agg),
                        serde_json::json!([deps_hash_hex]),
                    )
                }
            };
            let json = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "receiptId": "rcpt-engine-test",
                    "profileId": ack_profile,
                    "specDigestHex": ack_spec,
                    "depsHashHex": deps_hash_hex,
                    "returnedAggregateHex": agg,
                    "coveredDepsHashesHex": covered,
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                json.len(),
                json
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}/aggregate")
}

#[tokio::test]
async fn engine_lean_pcs_status_prototype_guard_and_chaos_aggregator_modes() {
    // Ensure local loopback test aggregator isn't routed through an unrelated proxy env var.
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }
    let k = keys::from_phrase(TEST_PHRASE).unwrap();

    // 1. Daisugi status & leanPCS PR #15 status
    let daisugi = handle_status(
        &k,
        31_337,
        &LeanPcsStatusRequest {
            profile: Some("daisugi-devnet-0".to_string()),
        },
    )
    .unwrap();
    assert!(daisugi.experimental_enabled);
    assert_eq!(daisugi.interoperating_execution_clients, 1);
    assert!(!daisugi.is_zero_knowledge);
    assert!(daisugi.pq_public_key_hex.is_some());

    // 2. Synthetic prototype membership passes; real wallet note and incomplete recovery fail closed!
    let synth = handle_prove_prototype(
        31_337,
        true,
        &LeanPcsProveRequest {
            synthetic_seed_tag: 12,
            witness_classification: "synthetic_test_fixture".to_string(),
        },
    )
    .unwrap();
    assert!(!synth.is_zero_knowledge);
    assert!(synth.verified_locally);

    let real_err = handle_prove_prototype(
        31_337,
        true,
        &LeanPcsProveRequest {
            synthetic_seed_tag: 12,
            witness_classification: "real_wallet_note".to_string(),
        },
    )
    .unwrap_err();
    assert!(matches!(real_err.code, Code::NonZkPrototypeGuard));

    let incomplete_err = handle_prove_prototype(
        31_337,
        false,
        &LeanPcsProveRequest {
            synthetic_seed_tag: 12,
            witness_classification: "synthetic_test_fixture".to_string(),
        },
    )
    .unwrap_err();
    assert!(matches!(incomplete_err.code, Code::IncompleteRecovery));

    // 3. Honest returned aggregate -> returned_aggregate_verified
    let honest_url = spawn_mock_aggregator("honest", 31_337).await;
    let ok_agg = handle_build_envelope(
        &k,
        31_337,
        true,
        &LeanPcsBuildEnvelopeRequest {
            profile: Some("leanpcs-draft-pr15".to_string()),
            recipient: None,
            amount_decimal: None,
            synthetic_seed_tag: Some(9),
            aggregator_url: Some(honest_url),
        },
    )
    .await
    .unwrap();
    assert_eq!(ok_agg.lifecycle_stage, "returned_aggregate_verified");

    // 4. Ack-only -> submitted_to_aggregator (never falsely marked verified!)
    let ack_url = spawn_mock_aggregator("ack-only", 31_337).await;
    let ack_only = handle_build_envelope(
        &k,
        31_337,
        true,
        &LeanPcsBuildEnvelopeRequest {
            profile: Some("daisugi-devnet-0".to_string()),
            recipient: None,
            amount_decimal: None,
            synthetic_seed_tag: None,
            aggregator_url: Some(ack_url),
        },
    )
    .await
    .unwrap();
    assert_eq!(ack_only.lifecycle_stage, "submitted_to_aggregator");

    // 5. Corrupt aggregate -> rejected fail-closed!
    let corrupt_url = spawn_mock_aggregator("corrupt", 31_337).await;
    let corrupt_err = handle_build_envelope(
        &k,
        31_337,
        true,
        &LeanPcsBuildEnvelopeRequest {
            profile: Some("leanpcs-draft-pr15".to_string()),
            recipient: None,
            amount_decimal: None,
            synthetic_seed_tag: Some(9),
            aggregator_url: Some(corrupt_url),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(corrupt_err.code, Code::Rejected));

    // 6. Spec drift -> Code::SpecMismatch fail-closed!
    let drift_url = spawn_mock_aggregator("wrong-spec", 31_337).await;
    let drift_err = handle_build_envelope(
        &k,
        31_337,
        true,
        &LeanPcsBuildEnvelopeRequest {
            profile: Some("leanpcs-draft-pr15".to_string()),
            recipient: None,
            amount_decimal: None,
            synthetic_seed_tag: Some(9),
            aggregator_url: Some(drift_url),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(drift_err.code, Code::SpecMismatch));

    // 7. Benchmark handler runs cleanly
    let bench = handle_benchmark(&k, 31_337).unwrap();
    assert!(!bench.is_zero_knowledge);
    assert!(bench.signature_bytes > 1000);
}
