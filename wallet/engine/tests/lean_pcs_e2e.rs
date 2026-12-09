//! Real multi-process end-to-end tests for Phase 5 (`cloak-wallet` + `cloak-wallet-testchain`).
#![cfg(feature = "lean-pcs-experimental")]

mod support;

use std::{
    collections::BTreeSet,
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use sha2::{Digest as Sha2Digest, Sha256};
use support::{Engine, Folder, TestChain, read_http_request_async, viewing_key, write_http_json_async};
use tokio::net::TcpListener;

#[test]
fn full_multiprocess_e2e_lifecycle_chaos_aggregator_crash_recovery_and_view_only() {
    let dir = Folder::new("lean-pcs-e2e-lifecycle");
    let chain = TestChain::start(&dir);
    let state_dir = dir.join("state");
    fs::create_dir_all(&state_dir).unwrap();

    // 1. Spawn cloak-wallet subprocess #1, open, faucet.
    let mut w1 = Engine::start_clean_env(&[]);
    let phrase = w1.phrase();
    let opened = w1.open(json!({"phrase": phrase}), chain.network(), &state_dir);
    assert_eq!(opened["canSend"], true);
    assert_eq!(w1.ok(json!({"op": "faucet"}))["public"][1]["amount"], "1000000000");

    // 2. Verify live privacy_audit emits 5-layer cryptoPosture & 11-class Tor inventory.
    let audit = w1.ok(json!({"op": "privacy_audit"}));
    assert_eq!((&audit["stateFileEncryptedV2"], &audit["statePermissionsOctal"], &audit["opaqueStateFilename"]), (&json!(true), &json!("0600"), &json!(true)));
    assert!(audit["cryptoPosture"]["accountAuthorization"].is_string());
    assert!(audit["cryptoPosture"]["privacyRailSpendAuth"].as_str().unwrap().contains("classical"));
    assert_eq!(audit["networkPrivacyInventory"]["isolatedTorRequestClasses"].as_array().unwrap().len(), 11);

    // 3. Verify lean_pcs_status across Daisugi devnet-0.
    let daisugi_status = w1.ok(json!({"op": "lean_pcs_status", "profile": "daisugi-devnet-0"}));
    assert_eq!((&daisugi_status["experimentalEnabled"], &daisugi_status["interoperatingExecutionClients"], &daisugi_status["isZeroKnowledge"], &daisugi_status["derivationProfileId"]), (&json!(true), &json!(1), &json!(false), &json!("erc8499-bip39-hash-v1")));
    let pq_pk_first = daisugi_status["pqPublicKeyHex"].as_str().unwrap().to_owned();
    assert_eq!(pq_pk_first.len(), 66);

    // 4. Prototype membership & upstream WHIR pcs_claim pass on synthetic and hard-block RealWalletNote.
    let proto_ok = w1.ok(json!({"op": "lean_pcs_prove_prototype_membership", "syntheticSeedTag": 77, "witnessClassification": "synthetic_test_fixture"}));
    assert_eq!((&proto_ok["verifiedLocally"], &proto_ok["isZeroKnowledge"], &proto_ok["hidingMode"]), (&json!(true), &json!(false), &json!("non_zk_prototype_gf192")));
    assert_eq!(w1.err_code(json!({"op": "lean_pcs_prove_prototype_membership", "syntheticSeedTag": 77, "witnessClassification": "real_wallet_note"})), "non-zk-prototype-guard");

    let whir_ok = w1.ok(json!({"op": "lean_pcs_prove_whir_claim", "numVariables": 15, "syntheticSeedTag": 77, "witnessClassification": "synthetic_test_fixture"}));
    assert_eq!((&whir_ok["verifiedByUpstreamWhir"], &whir_ok["isZeroKnowledge"], &whir_ok["committedWords"], &whir_ok["claimWireBytes"], &whir_ok["hidingMode"]), (&json!(true), &json!(false), &json!(32_768), &json!(442), &json!("non_zk_prototype_gf192")));
    assert_eq!(w1.err_code(json!({"op": "lean_pcs_prove_whir_claim", "numVariables": 15, "syntheticSeedTag": 77, "witnessClassification": "real_wallet_note"})), "non-zk-prototype-guard");

    // 5. Chaos aggregator modes.
    let agg_base = chain.aggregator_base();
    let honest = w1.ok(json!({"op": "lean_pcs_build_envelope", "profile": "leanpcs-draft-pr15", "syntheticSeedTag": 19, "aggregatorUrl": format!("{agg_base}/aggregate")}));
    assert_eq!((&honest["lifecycleStage"], &honest["evidenceLevel"], &honest["signatureBytes"]), (&json!("returned_metadata_opening_verified"), &json!("pcs_opening_verified"), &json!(7740)));
    assert!(honest["receiptId"].as_str().unwrap().starts_with("tc-agg-"));

    let ack_only = w1.ok(json!({"op": "lean_pcs_build_envelope", "profile": "daisugi-devnet-0", "aggregatorUrl": format!("{agg_base}/aggregate/ack-only")}));
    assert_eq!((&ack_only["lifecycleStage"], &ack_only["signatureBytes"]), (&json!("submitted_to_aggregator"), &json!(7740)));
    let rlp_hex = ack_only["daisugiWrapperRlpHex"].as_str().unwrap();
    assert!(rlp_hex.starts_with("0xf") || rlp_hex.starts_with("0xc"));

    assert_eq!(w1.err_code(json!({"op": "lean_pcs_build_envelope", "profile": "leanpcs-draft-pr15", "aggregatorUrl": format!("{agg_base}/aggregate/corrupt")})), "rejected");
    assert_eq!(w1.err_code(json!({"op": "lean_pcs_build_envelope", "profile": "leanpcs-draft-pr15", "aggregatorUrl": format!("{agg_base}/aggregate/wrong-spec")})), "spec-mismatch");

    // 6. Benchmark.
    let bench = w1.ok(json!({"op": "lean_pcs_benchmark"}));
    assert_eq!((&bench["signatureBytes"], &bench["isZeroKnowledge"]), (&json!(7740), &json!(false)));

    // 7. Abrupt crash & fresh subprocess restart against encrypted .state2.
    w1.kill();
    let mut w2 = Engine::start_clean_env(&[]);
    let reopened = w2.open(json!({"phrase": phrase}), chain.network(), &state_dir);
    assert_eq!(reopened["snapshot"]["public"][1]["amount"], "1000000000");
    assert_eq!(w2.ok(json!({"op": "lean_pcs_status", "profile": "daisugi-devnet-0"}))["pqPublicKeyHex"].as_str(), Some(pq_pk_first.as_str()));
    w2.kill();

    // 8. Viewing-key isolation.
    let mut w3 = Engine::start_clean_env(&[]);
    let vk_open = w3.open(json!({"viewingKey": viewing_key(&phrase)}), chain.network(), &dir.join("vk-state"));
    assert_eq!(vk_open["canSend"], false);
    let vk_status = w3.ok(json!({"op": "lean_pcs_status"}));
    assert!(vk_status.get("pqPublicKeyHex").is_none() || vk_status["pqPublicKeyHex"].is_null());
    assert_eq!(w3.err_code(json!({"op": "lean_pcs_build_envelope"})), "view-only");
    assert_eq!(w3.err_code(json!({"op": "lean_pcs_benchmark"})), "view-only");
}

#[test]
fn real_subprocess_proxy_capture_verifies_tor_aggregate_isolation_zero_witness_and_502_fail_closed() {
    let dir = Folder::new("lean-pcs-e2e-proxy");
    let chain = TestChain::start(&dir);

    let rt = tokio::runtime::Runtime::new().unwrap();
    let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_referer = Arc::new(Mutex::new(false));
    let fail_closed = Arc::new(Mutex::new(false));

    let (proxy_addr, server_handle) = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (auth_c, body_c, ref_c, fail_c) = (seen_auth.clone(), seen_bodies.clone(), seen_referer.clone(), fail_closed.clone());
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (auth_c, body_c, ref_c, fail_c) = (auth_c.clone(), body_c.clone(), ref_c.clone(), fail_c.clone());
                tokio::spawn(async move {
                    let Some((head, body_bytes)) = read_http_request_async(&mut stream).await else { return };
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("proxy-authorization") {
                                auth_c.lock().unwrap().push(v.trim().to_owned());
                            }
                            if k.trim().eq_ignore_ascii_case("referer") {
                                *ref_c.lock().unwrap() = true;
                            }
                        }
                    }
                    let body = String::from_utf8_lossy(&body_bytes).into_owned();
                    body_c.lock().unwrap().push(body.clone());
                    if *fail_c.lock().unwrap() {
                        write_http_json_async(&mut stream, "502 Bad Gateway", "{}").await;
                    } else {
                        let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
                        let p = &parsed["params"][0];
                        let json_body = json!({
                            "jsonrpc": "2.0", "id": 1,
                            "result": {
                                "receiptId": "proxy-ack-1", "profileId": p["profileId"],
                                "specDigestHex": p["specDigestHex"], "depsHashHex": p["depsHashHex"],
                                "returnedAggregateHex": null, "coveredDepsHashesHex": [],
                            }
                        }).to_string();
                        write_http_json_async(&mut stream, "200 OK", &json_body).await;
                    }
                });
            }
        });
        (addr, handle)
    });

    let proxy_url = format!("http://{proxy_addr}");
    let mut w = Engine::start_clean_env(&[("HTTPS_PROXY", &proxy_url), ("CLOAK_WALLET_NO_PROXY", "127.0.0.1,localhost")]);
    let phrase = w.phrase();
    w.open(json!({"phrase": phrase}), chain.network(), &dir.join("proxy-state"));

    let seed_tag: u64 = 555;
    for _ in 0..2 {
        let res = w.ok(json!({
            "op": "lean_pcs_build_envelope", "profile": "leanpcs-draft-pr15",
            "syntheticSeedTag": seed_tag, "aggregatorUrl": "http://builder.invalid/aggregate",
        }));
        assert_eq!(res["lifecycleStage"], "submitted_to_aggregator");
    }

    let auths = seen_auth.lock().unwrap().clone();
    assert_eq!(auths.len(), 2);
    assert_eq!(auths.into_iter().collect::<BTreeSet<_>>().len(), 2);
    assert!(!*seen_referer.lock().unwrap());

    let raw_witness = format!("cloak-synthetic-merkle-leaf-{seed_tag}");
    let unsalted_sha256 = hex::encode(Sha256::digest(raw_witness.as_bytes()));
    let unsalted_keccak = hex::encode(alloy::primitives::keccak256(raw_witness.as_bytes()));
    for body in seen_bodies.lock().unwrap().iter() {
        let lower = body.to_ascii_lowercase();
        assert!(!lower.contains(&raw_witness.to_ascii_lowercase()));
        assert!(!lower.contains(&unsalted_sha256));
        assert!(!lower.contains(&unsalted_keccak));
    }

    *fail_closed.lock().unwrap() = true;
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        w.err_code(json!({"op": "lean_pcs_build_envelope", "profile": "leanpcs-draft-pr15", "syntheticSeedTag": seed_tag, "aggregatorUrl": "http://builder.invalid/aggregate"})),
        "network"
    );
    server_handle.abort();
}
