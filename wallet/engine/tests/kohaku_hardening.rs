//! Integration tests for Kohaku-hardening controls AND live Base (8453) Privacy Pools v2 IPC.

mod support;

use std::{collections::BTreeMap, fs, sync::{Arc, Mutex}};

use alloy::{primitives::{Address, B256, U256, address, keccak256}, transports::http::reqwest::Url};
use aws_lc_rs::signature::{Ed25519KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use cloak_wallet::{
    artifacts::{ArtifactServer, ArtifactStore},
    broadcast::{EIP7702_DESIGNATOR_PREFIX, Eip7702DelegationState, assert_safe_eip7702_delegation_target, confirm_dual_receipt},
    frames_account::{FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest},
    pq_frames::{DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_VERIFIER, FramesProfile, LeanSphincsAccountSigner, PqJournalEntryStatus, PqTxJournal},
    protocol::{Code, Line},
    session::{Report, Session},
    stealth::StealthMetaAddress,
    sync_cache::{SyncCacheV2File, SyncCacheV2Manifest, SyncCacheV2Store, sha256_hex, sign_manifest_dual, verify_manifest_quorum_anchor},
};
use serde_json::{Value, json};
use support::{EnvGuard, build_rpc_broker, read_http_request_async, temp_dir, write_http_json_async};
use tokio::net::TcpListener;

fn quiet_report() -> Report { Arc::new(|_| {}) }

async fn start_json_rpc_mock(handler: impl Fn(&str, &[Value]) -> Value + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let Some((_, body)) = read_http_request_async(&mut stream).await else { return; };
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let result = handler(req["method"].as_str().unwrap_or(""), req["params"].as_array().map_or(&[], Vec::as_slice));
                let resp = json!({"jsonrpc": "2.0", "id": req.get("id").cloned().unwrap_or(json!(1)), "result": result}).to_string();
                write_http_json_async(&mut stream, "200 OK", &resp).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn sync_cache_v2_quorum_anchor_and_authenticated_loopback_serving() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-sync-cache-quorum");
    let (block_num, good_hash, evil_hash) = (26_559_011u64, B256::repeat_byte(0xab), B256::repeat_byte(0x99));
    let blk = move |h: B256| json!({
        "number": format!("0x{block_num:x}"), "hash": format!("{h:#x}"), "parentHash": format!("{:#x}", B256::repeat_byte(0x01)),
        "nonce": "0x0000000000000000", "sha3Uncles": format!("{:#x}", B256::ZERO), "logsBloom": format!("0x{}", "00".repeat(256)),
        "transactionsRoot": format!("{:#x}", B256::ZERO), "stateRoot": format!("{:#x}", B256::ZERO), "receiptsRoot": format!("{:#x}", B256::ZERO),
        "miner": format!("{:#x}", Address::ZERO), "difficulty": "0x0", "extraData": "0x", "mixHash": format!("{:#x}", B256::ZERO),
        "baseFeePerGas": "0x3b9aca00", "size": "0x100", "gasLimit": "0x1c9c380", "gasUsed": "0x0", "timestamp": "0x67000000", "transactions": [], "uncles": [],
    });
    let rpc1 = start_json_rpc_mock(move |m, _| if m == "eth_getBlockByNumber" { blk(good_hash) } else { Value::Null }).await;
    let rpc2 = start_json_rpc_mock(move |m, _| if m == "eth_getBlockByNumber" { blk(good_hash) } else { Value::Null }).await;
    let rpc3 = start_json_rpc_mock(move |m, _| if m == "eth_getBlockByNumber" { blk(evil_hash) } else { Value::Null }).await;

    let payload = br#"{"page":0,"leaves":["0x1234"]}"#;
    let manifest = SyncCacheV2Manifest {
        version: 2, release: "2026-12-07-quorum-test".into(), chain_id: 1, created_at_unix: 1_765_100_000,
        finalized_block_number: block_num, finalized_block_hash: format!("{good_hash:#x}"),
        railgun_merkle_root: None, ppoi_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xcd))), privacy_pools_asp_root: None,
        files: vec![SyncCacheV2File { path: "ppoi/page-0.json".into(), bytes: payload.len() as u64, sha256: sha256_hex(payload) }],
    };
    let (bundle, pinned) = sign_manifest_dual(serde_json::to_string(&manifest).unwrap(), &Ed25519KeyPair::generate().unwrap(), &PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap()).unwrap();

    let disagree = cloak_wallet::chain::QuorumRpc::new(&[Url::parse(&rpc1).unwrap(), Url::parse(&rpc3).unwrap()]).unwrap();
    assert_eq!(verify_manifest_quorum_anchor(&disagree, &manifest, good_hash).await.unwrap_err().place, "eth_getBlockByNumber hash quorum");

    let agree = cloak_wallet::chain::QuorumRpc::new(&[Url::parse(&rpc1).unwrap(), Url::parse(&rpc2).unwrap()]).unwrap();
    let store = SyncCacheV2Store::new(&dir).unwrap();
    store.install_object(&manifest.files[0], payload).unwrap();
    store.activate_signed_bundle(&bundle, &pinned, &agree, 1).await.unwrap();

    let server = ArtifactServer::start_with_relay_and_sync_cache(ArtifactStore::new(&dir, true).unwrap(), None, None, Some((store.clone(), 1))).await.unwrap();
    let relay = server.sync_cache_relay_url().unwrap();
    let client = alloy::transports::http::reqwest::Client::new();
    let ok = client.get(format!("{relay}/ppoi/page-0.json")).send().await.unwrap();
    assert_eq!((ok.status().as_u16(), ok.bytes().await.unwrap().as_ref()), (200, payload.as_slice()));
    assert_eq!(client.get(format!("{}/_cloak_relay/{}/sync-cache/ppoi/page-0.json", server.base_url(), "0".repeat(32))).send().await.unwrap().status().as_u16(), 404);
    fs::write(store.object_path(&manifest.files[0].sha256).unwrap(), b"tampered-on-disk").unwrap();
    assert_eq!(client.get(format!("{relay}/ppoi/page-0.json")).send().await.unwrap().status().as_u16(), 500);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn eip7702_collision_guard_and_dual_receipt_fail_closed_on_quorum_mismatch() {
    let _env = EnvGuard::clear_proxy();
    let delegate = address!("0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405");
    let foreign = address!("0x2222222222222222222222222222222222222222");
    let (clean_eoa, colliding_eoa, contract_acct, undeployed) = (
        address!("0x1000000000000000000000000000000000000001"), address!("0x1000000000000000000000000000000000000002"),
        address!("0x1000000000000000000000000000000000000003"), address!("0x1000000000000000000000000000000000000004"),
    );
    let foreign_hex = format!("0x{}{}", hex::encode(EIP7702_DESIGNATOR_PREFIX), hex::encode(foreign.as_slice()));
    let (tx_hash, bh_a, bh_b) = (B256::repeat_byte(0x55), B256::repeat_byte(0xaa), B256::repeat_byte(0xbb));
    let rcpt = move |bh: B256| json!({
        "transactionHash": format!("{tx_hash:#x}"), "transactionIndex": "0x0", "blockHash": format!("{bh:#x}"), "blockNumber": "0x10",
        "from": format!("{clean_eoa:#x}"), "to": format!("{delegate:#x}"), "cumulativeGasUsed": "0x5208", "gasUsed": "0x5208",
        "effectiveGasPrice": "0x3b9aca00", "contractAddress": null, "logs": [], "logsBloom": format!("0x{}", "00".repeat(256)), "status": "0x1", "type": "0x4"
    });
    let primary = start_json_rpc_mock(move |m, p| match m {
        "eth_getCode" => match p.first().and_then(Value::as_str).unwrap_or("").to_ascii_lowercase().as_str() {
            s if s == format!("{delegate:#x}") => json!("0x6080604052"),
            s if s == format!("{colliding_eoa:#x}") => json!(foreign_hex),
            s if s == format!("{contract_acct:#x}") => json!("0x60806040526000"),
            _ => json!("0x"),
        },
        "eth_getTransactionReceipt" => rcpt(bh_a),
        _ => Value::Null,
    }).await;
    let sec_bad = start_json_rpc_mock(move |m, _| if m == "eth_getTransactionReceipt" { rcpt(bh_b) } else { Value::Null }).await;
    let sec_ok = start_json_rpc_mock(move |m, _| if m == "eth_getTransactionReceipt" { rcpt(bh_a) } else { Value::Null }).await;
    let rpc = cloak_wallet::chain::QuorumRpc::new(&[Url::parse(&primary).unwrap()]).unwrap();
    assert_eq!(assert_safe_eip7702_delegation_target(&rpc, clean_eoa, delegate).await.unwrap(), Eip7702DelegationState::CleanEoa);
    assert_eq!(assert_safe_eip7702_delegation_target(&rpc, clean_eoa, undeployed).await.unwrap_err().place, "eip7702 empty_delegate_code");
    assert_eq!(assert_safe_eip7702_delegation_target(&rpc, colliding_eoa, delegate).await.unwrap_err().place, "eip7702 delegation_collision");
    assert_eq!(assert_safe_eip7702_delegation_target(&rpc, contract_acct, delegate).await.unwrap_err().place, "eip7702 non_eoa_code");
    assert_eq!(confirm_dual_receipt(&rpc, Some(&sec_bad), tx_hash).await.unwrap_err().place, "dual_receipt block_hash_mismatch");
    assert_eq!(confirm_dual_receipt(&rpc, Some(&sec_ok), tx_hash).await.unwrap(), tx_hash);
}

#[tokio::test]
async fn frames_submitter_rejects_hash_mismatch_and_dual_receipt_disagreement() {
    let _env = EnvGuard::clear_proxy();
    let (dir, dir2, vault_key) = (temp_dir("cloak-frames-hash-dual"), temp_dir("cloak-frames-dual-rcpt"), [0xEE; 32]);
    let spoof = Arc::new(Mutex::new(true));
    let spoof_bg = Arc::clone(&spoof);
    let rpc1 = start_json_rpc_mock(move |m, p| match m {
        "eth_getCode" => json!("0x6080604052"),
        "eth_getTransactionCount" => json!("0x0"),
        "eth_gasPrice" => json!("0x3b9aca00"),
        "eth_sendRawTransaction" => if *spoof_bg.lock().unwrap() {
            json!(format!("{:#x}", B256::repeat_byte(0xde)))
        } else {
            json!(format!("{:#x}", keccak256(hex::decode(p[0].as_str().unwrap_or("").trim_start_matches("0x")).unwrap())))
        },
        "eth_getTransactionReceipt" => json!({"transactionHash": p[0], "blockHash": format!("{:#x}", B256::repeat_byte(0x11)), "type": "0x6", "frameReceipts": [{"status": "0x1"}, {"status": "0x1"}, {"status": "0x1"}]}),
        _ => Value::Null,
    }).await;
    let rpc2 = start_json_rpc_mock(move |m, p| if m == "eth_getTransactionReceipt" {
        json!({"transactionHash": p[0], "blockHash": format!("{:#x}", B256::repeat_byte(0x22)), "type": "0x6", "frameReceipts": [{"status": "0x1"}, {"status": "0x1"}, {"status": "0x1"}]})
    } else { Value::Null }).await;

    let make_req = |id: &str| PrepareFramesRequest {
        op_id: id.into(), calls: vec![FramesActionCall { target: Address::repeat_byte(0x99), value_wei: U256::from(1u64), data: Vec::new(), label: id.into() }],
        atomic_batch: false, max_fee_ceiling_wei: 100_000_000_000_000_000,
    };
    let mut a1 = FramesAccountAdapter::new(DAISUGI_DEVNET_CHAIN_ID, FramesProfile::DaisugiDemo, rpc1.clone(), DAISUGI_NATIVE_VERIFIER.parse().unwrap(), DAISUGI_NATIVE_FACTORY.parse().unwrap(), LeanSphincsAccountSigner::from_seed_daisugi([0x71; 32], B256::ZERO), PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap(), build_rpc_broker(&rpc1, true, 10)).unwrap();
    let p1 = a1.prepare_intent(&make_req("op_hash_guard")).await.unwrap();
    let err = a1.authorize_and_submit(&p1, &OwnerFramesAuthorization { owner_authenticated: true, reviewed_intent_sha256: p1.approved_intent_sha256.clone(), now_unix: 1_796_600_900 }).await.unwrap_err();
    assert!(matches!(err.code, Code::Network) && err.place == "frames hash_mismatch");
    let rec = a1.journal().get("op_hash_guard").unwrap();
    assert_eq!(rec.status, PqJournalEntryStatus::Submitted);
    assert!(rec.tx_hash.is_some());

    *spoof.lock().unwrap() = false;
    let mut pol = cloak_wallet::privacy_pools::BrokerPolicy::new(std::time::Duration::from_secs(10));
    pol.allow_loopback_http_for_tests = true;
    pol.allow_url(cloak_wallet::privacy_pools::BrokerRole::PpRpc, &rpc1).unwrap();
    pol.allow_url(cloak_wallet::privacy_pools::BrokerRole::PpRpc, &rpc2).unwrap();
    let mut a2 = FramesAccountAdapter::new(DAISUGI_DEVNET_CHAIN_ID, FramesProfile::DaisugiDemo, rpc1, DAISUGI_NATIVE_VERIFIER.parse().unwrap(), DAISUGI_NATIVE_FACTORY.parse().unwrap(), LeanSphincsAccountSigner::from_seed_daisugi([0x72; 32], B256::ZERO), PqTxJournal::open(&dir2, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap(), cloak_wallet::privacy_pools::PrivacyPoolsBroker::new(pol)).unwrap();
    let p2 = a2.prepare_intent(&make_req("op_dual_rcpt")).await.unwrap();
    a2.authorize_and_submit(&p2, &OwnerFramesAuthorization { owner_authenticated: true, reviewed_intent_sha256: p2.approved_intent_sha256.clone(), now_unix: 1_796_600_901 }).await.unwrap();
    assert_eq!(a2.reconcile_dual("op_dual_rcpt", Some(&rpc2)).await.unwrap_err().place, "frames dual_receipt_mismatch");
    let _ = fs::remove_dir_all(&dir); let _ = fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn session_ipc_ops_stealth_typed_intents_bn254_advisory_and_base_privacy_pools_v2() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-session-kohaku-ipc");
    let (mut session, rep) = (Session::default(), quiet_report());

    let adv: Value = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"bn254Advisory"}"#, &rep).await.unwrap())).unwrap()["ok"].clone();
    assert_eq!((adv["schemaVersion"].as_str(), adv["advisoryDate"].as_str()), (Some("cloak-wallet/v1"), Some("2026-12-06")));

    let phrase = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"phrase"}"#, &rep).await.unwrap())).unwrap()["ok"]["phrase"].as_str().unwrap().to_owned();
    session.handle(&json!({"op":"open","secret":{"phrase":phrase},"network":{"chainID":1,"rpc":"https://ethereum-rpc.publicnode.com"},"stateDirectory":dir}).to_string(), &rep).await.unwrap();

    let st: Value = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"stealthAddress"}"#, &rep).await.unwrap())).unwrap()["ok"].clone();
    let uri = st["stealthMetaAddressUri"].as_str().unwrap();
    assert!(uri.starts_with("st:eth:0x") && StealthMetaAddress::parse_uri(uri).is_ok() && st["stealthStartBlock"].as_u64().unwrap() >= 19_856_000 && !dir.join(".stealth-start-block").exists());

    let dry: Value = serde_json::to_value(Line::Ok(&session.handle(&json!({"op":"prepareTypedIntent","intent":{"kind":"atomicStealthSend","stealthMetaAddressUri":uri,"amountRaw":"1000000000000000"},"maxEthValueWei":"2000000000000000","dryRun":true,"revokeDelegationAfterUse":true}).to_string(), &rep).await.unwrap())).unwrap()["ok"].clone();
    assert_eq!((dry["dryRun"].as_bool(), dry["broadcast"].as_bool(), dry["atomicBatch"].as_bool(), dry["rawTailCallsBlocked"].as_bool(), dry["calls"].as_array().unwrap().len()), (Some(true), Some(false), Some(true), Some(true), 2));
    assert_eq!(session.handle(&json!({"op":"prepare_typed_intent","intent":{"kind":"nativeEthTransfer","to":"0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed","amountWei":"1000"},"rawTailCalls":["0xdeadbeef"]}).to_string(), &rep).await.err().unwrap().place, "intent raw_tail_calls_forbidden");

    let sc: Value = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"syncCacheStatus"}"#, &rep).await.unwrap())).unwrap()["ok"].clone();
    assert_eq!((sc["installed"].as_bool(), sc["dualSignatureRequired"].as_bool(), sc["quorumAnchorRequired"].as_bool()), (Some(false), Some(true), Some(true)));
    assert_eq!(session.handle(&json!({"op":"installSyncCache","bundle":{"manifestJson":"{}","ed25519SignatureHex":"00","mlDsa65SignatureHex":"00","ed25519PubkeySha256":"00","mlDsa65PubkeySha256":"00"},"objectsHex":BTreeMap::<String,String>::new(),"testPinnedKeys":{"ed25519PublicKeyHex":"00","mlDsa65PublicKeyHex":"00"}}).to_string(), &rep).await.err().unwrap().place, "sync_cache live_custom_key_forbidden");

    // Reopen on Base (8453): verifies offline Base support, privacyPoolsState routes, and fail-closed guards.
    let base_open: Value = serde_json::to_value(Line::Ok(&session.handle(&json!({"op":"open","secret":{"phrase":phrase},"network":{"chainID":8453,"rpc":"https://base-rpc.publicnode.com"},"stateDirectory":dir}).to_string(), &rep).await.unwrap())).unwrap()["ok"].clone();
    assert_eq!(base_open["poiPosture"].as_str(), Some("privacy-pools-asp-only"));
    let base_st: Value = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"stealthAddress"}"#, &rep).await.unwrap())).unwrap()["ok"].clone();
    assert!(base_st["stealthMetaAddressUri"].as_str().unwrap().starts_with("st:base:0x"));
    let pp: Value = serde_json::to_value(Line::Ok(&session.handle(r#"{"op":"privacyPoolsState"}"#, &rep).await.unwrap())).unwrap()["ok"].clone();
    assert_eq!((pp["supportedOnChain"].as_bool(), pp["chainId"].as_u64(), pp["chainName"].as_str(), pp["aspLeafCount"].as_u64()), (Some(true), Some(8453), Some("base"), Some(0)));
    assert_eq!(pp["routes"].as_array().unwrap().len(), 3);
    assert_eq!(session.handle(&json!({"op":"privacyPoolsPrepare","kind":"deposit","assetSymbol":"USDC","amountDecimal":"10"}).to_string(), &rep).await.err().unwrap().place, "pp prepare prewarm_required");
    assert_eq!(session.handle(&json!({"op":"quote","action":{"kind":"deposit","token":null,"amount":"1000000000000000"}}).to_string(), &rep).await.err().unwrap().place, "railgun no_base_pool");
    let _ = fs::remove_dir_all(&dir);
}
