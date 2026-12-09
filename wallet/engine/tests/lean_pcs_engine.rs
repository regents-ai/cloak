//! End-to-end engine tests for Phase 5 experimental `leanPCS`, Daisugi `devnet-0`,
//! ERC-8499 PQ key derivation, and chaos aggregator failure handling.
#![cfg(feature = "lean-pcs-experimental")]

mod support;

use cloak_lean_interop::{
    aggregator::{build_mock_aggregate_proof_hex, build_whir_aggregate_proof_hex},
    spec_profile::SpecFingerprint,
};
use cloak_wallet::{
    keys,
    lean_pcs::{
        LeanPcsBuildEnvelopeRequest, LeanPcsProveRequest, LeanPcsStatusRequest, handle_benchmark,
        handle_build_envelope, handle_prove_prototype, handle_status,
    },
    protocol::Code,
};
use serde_json::{Value, json};
use support::{EnvGuard, TEST_PHRASE, read_http_request_async, write_http_json_async};
use tokio::net::TcpListener;

async fn spawn_mock_aggregator(mode: &'static str, chain_id: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let Some((_, body)) = read_http_request_async(&mut stream).await else { continue };
            let payload: Value = serde_json::from_slice(&body).unwrap_or_default();
            let p = &payload["params"][0];
            let (profile_id, spec_digest, deps_hash) = (
                p["profileId"].as_str().unwrap_or(""),
                p["specDigestHex"].as_str().unwrap_or(""),
                p["depsHashHex"].as_str().unwrap_or(""),
            );
            let spec = if profile_id.starts_with("daisugi") {
                SpecFingerprint::daisugi_devnet_0()
            } else {
                SpecFingerprint::leanpcs_draft_pr15(chain_id)
            };
            let (ack_profile, ack_spec, agg, covered): (String, String, Value, Value) = match mode {
                "ack-only" => (profile_id.into(), spec_digest.into(), Value::Null, json!([])),
                "corrupt" => (profile_id.into(), spec_digest.into(), json!(format!("0x{}", hex::encode([0xbbu8; 64]))), json!([deps_hash])),
                "wrong-spec" => ("drifted-profile-000".into(), format!("0x{}", hex::encode([0x12u8; 32])), Value::Null, json!([])),
                "header-only-fake" => (
                    profile_id.into(),
                    spec_digest.into(),
                    Value::String(build_mock_aggregate_proof_hex(&spec, &[deps_hash.into()], b"fake-header-agg")),
                    json!([deps_hash]),
                ),
                _ => (
                    profile_id.into(),
                    spec_digest.into(),
                    Value::String(build_whir_aggregate_proof_hex(&spec, &[deps_hash.into()], b"engine-test-agg")),
                    json!([deps_hash]),
                ),
            };
            let resp = json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "receiptId": "rcpt-engine-test", "profileId": ack_profile, "specDigestHex": ack_spec,
                    "depsHashHex": deps_hash, "returnedAggregateHex": agg, "coveredDepsHashesHex": covered,
                }
            }).to_string();
            write_http_json_async(&mut stream, "200 OK", &resp).await;
        }
    });
    format!("http://{addr}/aggregate")
}

fn env_req(profile: &str, seed: Option<u64>, url: String) -> LeanPcsBuildEnvelopeRequest {
    LeanPcsBuildEnvelopeRequest {
        profile: Some(profile.into()),
        recipient: None,
        amount_decimal: None,
        synthetic_seed_tag: seed,
        aggregator_url: Some(url),
    }
}

#[tokio::test]
async fn engine_lean_pcs_status_prototype_guard_and_chaos_aggregator_modes() {
    let _env = EnvGuard::clear_proxy();
    let k = keys::from_phrase(TEST_PHRASE).unwrap();

    let daisugi = handle_status(&k, 31_337, &LeanPcsStatusRequest { profile: Some("daisugi-devnet-0".into()) }).unwrap();
    assert!(daisugi.experimental_enabled && !daisugi.is_zero_knowledge && daisugi.pq_public_key_hex.is_some());
    assert_eq!(daisugi.interoperating_execution_clients, 1);

    let synth = handle_prove_prototype(31_337, true, &LeanPcsProveRequest { synthetic_seed_tag: 12, witness_classification: "synthetic_test_fixture".into() }).unwrap();
    assert!(!synth.is_zero_knowledge && synth.verified_locally && synth.evidence_level == "synthetic_fixture");
    assert!(matches!(handle_prove_prototype(31_337, true, &LeanPcsProveRequest { synthetic_seed_tag: 12, witness_classification: "real_wallet_note".into() }).unwrap_err().code, Code::NonZkPrototypeGuard));
    assert!(matches!(handle_prove_prototype(31_337, false, &LeanPcsProveRequest { synthetic_seed_tag: 12, witness_classification: "synthetic_test_fixture".into() }).unwrap_err().code, Code::IncompleteRecovery));

    let ok_agg = handle_build_envelope(&k, 31_337, true, &env_req("leanpcs-draft-pr15", Some(9), spawn_mock_aggregator("honest", 31_337).await)).await.unwrap();
    assert_eq!(ok_agg.lifecycle_stage, "returned_metadata_opening_verified");
    assert_eq!(ok_agg.evidence_level, "pcs_opening_verified");

    let ack_only = handle_build_envelope(&k, 31_337, true, &env_req("daisugi-devnet-0", None, spawn_mock_aggregator("ack-only", 31_337).await)).await.unwrap();
    assert_eq!(ack_only.lifecycle_stage, "submitted_to_aggregator");
    assert_eq!(ack_only.evidence_level, "signature_verified");

    assert!(matches!(handle_build_envelope(&k, 31_337, true, &env_req("leanpcs-draft-pr15", Some(9), spawn_mock_aggregator("header-only-fake", 31_337).await)).await.unwrap_err().code, Code::Rejected));

    assert!(matches!(handle_build_envelope(&k, 31_337, true, &env_req("leanpcs-draft-pr15", Some(9), spawn_mock_aggregator("corrupt", 31_337).await)).await.unwrap_err().code, Code::Rejected));
    assert!(matches!(handle_build_envelope(&k, 31_337, true, &env_req("leanpcs-draft-pr15", Some(9), spawn_mock_aggregator("wrong-spec", 31_337).await)).await.unwrap_err().code, Code::SpecMismatch));

    let bench = handle_benchmark(&k, 31_337).unwrap();
    assert!(!bench.is_zero_knowledge && bench.signature_bytes > 1000);
}
