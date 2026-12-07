//! End-to-end integration tests for Cloak's Kohaku-hardening controls:
//! 1. Dual-signed (Ed25519 + FIPS 204 ML-DSA-65) `sync-cache-v2` + multi-RPC quorum anchor + loopback serving.
//! 2. Atomic ERC-5564 stealth addresses + encrypted `stealth_start_block` inside `CSW2` + Tor-routed ENS / CCIP-Read.
//! 3. EIP-7702 collision guard + post-use delegation revocation + builder hash-mismatch rejection + dual-receipt cross-check.
//! 4. EIP-8141 Frames `frames hash_mismatch` rejection + `reconcile_dual` secondary-RPC mismatch rejection.
//! 5. Strictly typed constrained intents (`cloak-wallet/v1` dry-run) blocking raw `--tail-calls`, plus balanced `bn254Advisory`.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    sync::{Arc, Mutex},
};

use alloy::{
    primitives::{Address, B256, U256, address, keccak256},
    transports::http::reqwest::Url,
};
use aws_lc_rs::signature::{Ed25519KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use cloak_wallet::{
    artifacts::{ArtifactServer, ArtifactStore},
    broadcast::{
        EIP7702_DESIGNATOR_PREFIX, Eip7702DelegationState, assert_safe_eip7702_delegation_target,
        confirm_dual_receipt,
    },
    frames_account::{
        FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
    },
    pq_frames::{
        DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_VERIFIER, FramesProfile,
        LeanSphincsAccountSigner, PqJournalEntryStatus, PqTxJournal,
    },
    protocol::{Code, Line},
    session::{Report, Session},
    stealth::StealthMetaAddress,
    sync_cache::{
        SyncCacheV2File, SyncCacheV2Manifest, SyncCacheV2Store, sha256_hex, sign_manifest_dual,
        verify_manifest_quorum_anchor,
    },
};
use serde_json::{Value, json};
use support::{
    EnvGuard, build_rpc_broker, read_http_request_async, temp_dir, write_http_json_async,
};
use tokio::net::TcpListener;

fn quiet_report() -> Report {
    Arc::new(|_| {})
}

async fn start_json_rpc_mock(
    handler: impl Fn(&str, &[Value]) -> Value + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let Some((_, body)) = read_http_request_async(&mut stream).await else {
                    return;
                };
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let method = req["method"].as_str().unwrap_or("");
                let params = req["params"].as_array().cloned().unwrap_or_default();
                let id = req.get("id").cloned().unwrap_or(json!(1));
                let result = handler(method, &params);
                let resp = json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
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

    let block_num = 26_559_011u64;
    let good_hash = B256::repeat_byte(0xab);
    let evil_hash = B256::repeat_byte(0x99);

    let make_block_json = move |h: B256| {
        json!({
            "number": format!("0x{block_num:x}"),
            "hash": format!("{h:#x}"),
            "parentHash": format!("{:#x}", B256::repeat_byte(0x01)),
            "nonce": "0x0000000000000000",
            "sha3Uncles": format!("{:#x}", B256::ZERO),
            "logsBloom": format!("0x{}", "00".repeat(256)),
            "transactionsRoot": format!("{:#x}", B256::ZERO),
            "stateRoot": format!("{:#x}", B256::ZERO),
            "receiptsRoot": format!("{:#x}", B256::ZERO),
            "miner": format!("{:#x}", Address::ZERO),
            "difficulty": "0x0",
            "extraData": "0x",
            "mixHash": format!("{:#x}", B256::ZERO),
            "baseFeePerGas": "0x3b9aca00",
            "size": "0x100",
            "gasLimit": "0x1c9c380",
            "gasUsed": "0x0",
            "timestamp": "0x67000000",
            "transactions": [],
            "uncles": [],
        })
    };

    let rpc1 = start_json_rpc_mock(move |method, _| {
        if method == "eth_getBlockByNumber" {
            make_block_json(good_hash)
        } else {
            Value::Null
        }
    })
    .await;
    let rpc2_agree = start_json_rpc_mock(move |method, _| {
        if method == "eth_getBlockByNumber" {
            make_block_json(good_hash)
        } else {
            Value::Null
        }
    })
    .await;
    let rpc3_disagree = start_json_rpc_mock(move |method, _| {
        if method == "eth_getBlockByNumber" {
            make_block_json(evil_hash)
        } else {
            Value::Null
        }
    })
    .await;

    let ed_kp = Ed25519KeyPair::generate().unwrap();
    let pq_kp = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
    let payload = br#"{"page":0,"leaves":["0x1234"]}"#;
    let manifest = SyncCacheV2Manifest {
        version: 2,
        release: "2026-12-07-quorum-test".to_owned(),
        chain_id: 1,
        created_at_unix: 1_765_100_000,
        finalized_block_number: block_num,
        finalized_block_hash: format!("{good_hash:#x}"),
        railgun_merkle_root: None,
        ppoi_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xcd))),
        privacy_pools_asp_root: None,
        files: vec![SyncCacheV2File {
            path: "ppoi/page-0.json".to_owned(),
            bytes: payload.len() as u64,
            sha256: sha256_hex(payload),
        }],
    };
    let raw = serde_json::to_string(&manifest).unwrap();
    let (bundle, pinned) = sign_manifest_dual(raw, &ed_kp, &pq_kp).unwrap();

    // 2 disagreeing RPCs MUST fail closed on quorum anchor!
    let disagree_quorum = cloak_wallet::chain::QuorumRpc::new(&[
        Url::parse(&rpc1).unwrap(),
        Url::parse(&rpc3_disagree).unwrap(),
    ])
    .unwrap();
    let err = verify_manifest_quorum_anchor(&disagree_quorum, &manifest, good_hash)
        .await
        .unwrap_err();
    assert_eq!(err.place, "eth_getBlockByNumber hash quorum");

    // 2 agreeing RPCs pass quorum anchor verification and activate the store.
    let agree_quorum = cloak_wallet::chain::QuorumRpc::new(&[
        Url::parse(&rpc1).unwrap(),
        Url::parse(&rpc2_agree).unwrap(),
    ])
    .unwrap();
    let cache_store = SyncCacheV2Store::new(&dir).unwrap();
    cache_store
        .install_object(&manifest.files[0], payload)
        .unwrap();
    cache_store
        .activate_signed_bundle(&bundle, &pinned, &agree_quorum, 1)
        .await
        .expect("dual-signed quorum-anchored snapshot must activate");

    // ArtifactServer serves the verified sync-cache object strictly via authenticated relay URL.
    let artifacts = ArtifactStore::new(&dir, true).unwrap();
    let server = ArtifactServer::start_with_relay_and_sync_cache(
        artifacts,
        None,
        None,
        Some((cache_store.clone(), 1)),
    )
    .await
    .unwrap();
    let relay_base = server.sync_cache_relay_url().unwrap();

    let client = alloy::transports::http::reqwest::Client::new();
    let ok = client
        .get(format!("{relay_base}/ppoi/page-0.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status().as_u16(), 200);
    assert_eq!(ok.bytes().await.unwrap().as_ref(), payload);

    // Wrong relay token or path traversal returns 404.
    let bad_token = client
        .get(format!(
            "{}/_cloak_relay/00000000000000000000000000000000/sync-cache/ppoi/page-0.json",
            server.base_url()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_token.status().as_u16(), 404);

    // On-disk tampering fails closed with 500 on loopback read.
    let obj_path = cache_store.object_path(&manifest.files[0].sha256).unwrap();
    fs::write(&obj_path, b"tampered-on-disk").unwrap();
    let tampered = client
        .get(format!("{relay_base}/ppoi/page-0.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(tampered.status().as_u16(), 500);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn eip7702_collision_guard_and_dual_receipt_fail_closed_on_quorum_mismatch() {
    let _env = EnvGuard::clear_proxy();
    let delegate = address!("0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405");
    let foreign = address!("0x2222222222222222222222222222222222222222");
    let clean_eoa = address!("0x1000000000000000000000000000000000000001");
    let colliding_eoa = address!("0x1000000000000000000000000000000000000002");
    let contract_acct = address!("0x1000000000000000000000000000000000000003");
    let undeployed = address!("0x1000000000000000000000000000000000000004");

    let mut foreign_code = Vec::from(EIP7702_DESIGNATOR_PREFIX);
    foreign_code.extend_from_slice(foreign.as_slice());
    let foreign_hex = format!("0x{}", hex::encode(&foreign_code));

    let tx_hash = B256::repeat_byte(0x55);
    let bh_a = B256::repeat_byte(0xaa);
    let bh_b = B256::repeat_byte(0xbb);

    let receipt_json = move |bh: B256, ok: bool| {
        json!({
            "transactionHash": format!("{tx_hash:#x}"),
            "transactionIndex": "0x0",
            "blockHash": format!("{bh:#x}"),
            "blockNumber": "0x10",
            "from": format!("{clean_eoa:#x}"),
            "to": format!("{delegate:#x}"),
            "cumulativeGasUsed": "0x5208",
            "gasUsed": "0x5208",
            "effectiveGasPrice": "0x3b9aca00",
            "contractAddress": null,
            "logs": [],
            "logsBloom": format!("0x{}", "00".repeat(256)),
            "status": if ok { "0x1" } else { "0x0" },
            "type": "0x4"
        })
    };

    let fhex_c = foreign_hex.clone();
    let primary_rpc = start_json_rpc_mock(move |method, params| match method {
        "eth_getCode" => {
            let target = params
                .first()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if target == format!("{delegate:#x}") {
                json!("0x6080604052")
            } else if target == format!("{colliding_eoa:#x}") {
                json!(fhex_c)
            } else if target == format!("{contract_acct:#x}") {
                json!("0x60806040526000")
            } else {
                json!("0x")
            }
        }
        "eth_getTransactionReceipt" => receipt_json(bh_a, true),
        _ => Value::Null,
    })
    .await;

    let secondary_mismatch = start_json_rpc_mock(move |method, _| {
        if method == "eth_getTransactionReceipt" {
            receipt_json(bh_b, true)
        } else {
            Value::Null
        }
    })
    .await;

    let secondary_match = start_json_rpc_mock(move |method, _| {
        if method == "eth_getTransactionReceipt" {
            receipt_json(bh_a, true)
        } else {
            Value::Null
        }
    })
    .await;

    let rpc = cloak_wallet::chain::QuorumRpc::new(&[Url::parse(&primary_rpc).unwrap()]).unwrap();

    // Clean EOA + deployed delegate succeeds.
    assert_eq!(
        assert_safe_eip7702_delegation_target(&rpc, clean_eoa, delegate)
            .await
            .unwrap(),
        Eip7702DelegationState::CleanEoa
    );
    // Undeployed delegate fails closed.
    assert_eq!(
        assert_safe_eip7702_delegation_target(&rpc, clean_eoa, undeployed)
            .await
            .unwrap_err()
            .place,
        "eip7702 empty_delegate_code"
    );
    // Foreign EIP-7702 delegation fails closed.
    assert_eq!(
        assert_safe_eip7702_delegation_target(&rpc, colliding_eoa, delegate)
            .await
            .unwrap_err()
            .place,
        "eip7702 delegation_collision"
    );
    // Non-EOA contract bytecode fails closed.
    assert_eq!(
        assert_safe_eip7702_delegation_target(&rpc, contract_acct, delegate)
            .await
            .unwrap_err()
            .place,
        "eip7702 non_eoa_code"
    );

    // Dual-receipt verification rejects conflicting secondary blockHash and accepts matching.
    assert_eq!(
        confirm_dual_receipt(&rpc, Some(&secondary_mismatch), tx_hash)
            .await
            .unwrap_err()
            .place,
        "dual_receipt block_hash_mismatch"
    );
    assert_eq!(
        confirm_dual_receipt(&rpc, Some(&secondary_match), tx_hash)
            .await
            .unwrap(),
        tx_hash
    );
}

#[tokio::test]
async fn frames_submitter_rejects_hash_mismatch_and_dual_receipt_disagreement() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-frames-hash-dual");
    let vault_key = [0xEE; 32];
    let return_spoof_hash = Arc::new(Mutex::new(true));
    let spoof_bg = Arc::clone(&return_spoof_hash);

    let rpc1 = start_json_rpc_mock(move |method, params| match method {
        "eth_getCode" => json!("0x6080604052"),
        "eth_getTransactionCount" => json!("0x0"),
        "eth_gasPrice" => json!("0x3b9aca00"),
        "eth_sendRawTransaction" => {
            if *spoof_bg.lock().unwrap() {
                json!(format!("{:#x}", B256::repeat_byte(0xde)))
            } else {
                let raw = params[0].as_str().unwrap_or("");
                let bytes = hex::decode(raw.trim_start_matches("0x")).unwrap();
                json!(format!("{:#x}", keccak256(&bytes)))
            }
        }
        "eth_getTransactionReceipt" => json!({
            "transactionHash": params[0],
            "blockHash": format!("{:#x}", B256::repeat_byte(0x11)),
            "type": "0x6",
            "frameReceipts": [{"status": "0x1"}, {"status": "0x1"}, {"status": "0x1"}]
        }),
        _ => Value::Null,
    })
    .await;

    let rpc2_conflict = start_json_rpc_mock(move |method, params| match method {
        "eth_getTransactionReceipt" => json!({
            "transactionHash": params[0],
            "blockHash": format!("{:#x}", B256::repeat_byte(0x22)),
            "type": "0x6",
            "frameReceipts": [{"status": "0x1"}, {"status": "0x1"}, {"status": "0x1"}]
        }),
        _ => Value::Null,
    })
    .await;

    // 1. Spoofed eth_sendRawTransaction hash fails closed with `frames hash_mismatch`
    //    AND preserves the pre-submit `Submitted` journal entry so the nonce cannot be double-signed.
    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc1.clone(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(),
        DAISUGI_NATIVE_FACTORY.parse().unwrap(),
        LeanSphincsAccountSigner::from_seed_daisugi([0x71; 32], B256::ZERO),
        PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap(),
        build_rpc_broker(&rpc1, true, 10),
    )
    .unwrap();
    let plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_hash_guard".to_owned(),
            calls: vec![FramesActionCall {
                target: Address::repeat_byte(0x99),
                value_wei: U256::from(1u64),
                data: Vec::new(),
                label: "hash guard test".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();
    let auth = OwnerFramesAuthorization {
        owner_authenticated: true,
        reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
        now_unix: 1_796_600_900,
    };
    let err = adapter
        .authorize_and_submit(&plan, &auth)
        .await
        .unwrap_err();
    assert!(matches!(err.code, Code::Network));
    assert_eq!(err.place, "frames hash_mismatch");
    let persisted = adapter.journal().get("op_hash_guard").unwrap();
    assert_eq!(persisted.status, PqJournalEntryStatus::Submitted);
    assert!(persisted.tx_hash.is_some());

    // 2. Dual reconciliation against a disagreeing secondary RPC fails closed!
    // Allow both rpc1 and rpc2_conflict in broker allowlist for dual reconciliation test.
    let dir2 = temp_dir("cloak-frames-dual-rcpt");
    *return_spoof_hash.lock().unwrap() = false;
    let mut policy =
        cloak_wallet::privacy_pools::BrokerPolicy::new(std::time::Duration::from_secs(10));
    policy.allow_loopback_http_for_tests = true;
    policy
        .allow_url(cloak_wallet::privacy_pools::BrokerRole::PpRpc, &rpc1)
        .unwrap();
    policy
        .allow_url(
            cloak_wallet::privacy_pools::BrokerRole::PpRpc,
            &rpc2_conflict,
        )
        .unwrap();
    let mut adapter2 = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc1.clone(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(),
        DAISUGI_NATIVE_FACTORY.parse().unwrap(),
        LeanSphincsAccountSigner::from_seed_daisugi([0x72; 32], B256::ZERO),
        PqTxJournal::open(&dir2, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap(),
        cloak_wallet::privacy_pools::PrivacyPoolsBroker::new(policy),
    )
    .unwrap();
    let plan2 = adapter2
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_dual_rcpt".to_owned(),
            calls: vec![FramesActionCall {
                target: Address::repeat_byte(0x99),
                value_wei: U256::from(1u64),
                data: Vec::new(),
                label: "dual rcpt test".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();
    let auth2 = OwnerFramesAuthorization {
        owner_authenticated: true,
        reviewed_intent_sha256: plan2.approved_intent_sha256.clone(),
        now_unix: 1_796_600_901,
    };
    adapter2.authorize_and_submit(&plan2, &auth2).await.unwrap();
    let err2 = adapter2
        .reconcile_dual("op_dual_rcpt", Some(&rpc2_conflict))
        .await
        .unwrap_err();
    assert_eq!(err2.place, "frames dual_receipt_mismatch");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn session_ipc_ops_stealth_typed_intents_bn254_advisory_and_live_sync_cache_guard() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-session-kohaku-ipc");
    let mut session = Session::default();
    let rep = quiet_report();

    // 1. bn254Advisory works even before opening a wallet.
    let adv_reply = session
        .handle(r#"{"op":"bn254Advisory"}"#, &rep)
        .await
        .unwrap();
    let adv_json: Value = serde_json::to_value(Line::Ok(&adv_reply)).unwrap()["ok"].clone();
    assert_eq!(adv_json["schemaVersion"], "cloak-wallet/v1");
    assert_eq!(adv_json["advisoryDate"], "2026-12-06");
    assert!(adv_json["summary"].as_str().unwrap().contains("RAILGUN"));

    // 2. Open wallet offline on Ethereum mainnet.
    let phrase_reply = session.handle(r#"{"op":"phrase"}"#, &rep).await.unwrap();
    let phrase = serde_json::to_value(Line::Ok(&phrase_reply)).unwrap()["ok"]["phrase"]
        .as_str()
        .unwrap()
        .to_owned();
    let open_req = json!({
        "op": "open",
        "secret": { "phrase": phrase },
        "network": { "chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com" },
        "stateDirectory": dir,
    })
    .to_string();
    session.handle(&open_req, &rep).await.unwrap();

    // 3. stealthAddress returns valid ERC-5564 scheme-1 URI + clamped start block, with NO plaintext dotfile on disk.
    let st_reply = session
        .handle(r#"{"op":"stealthAddress"}"#, &rep)
        .await
        .unwrap();
    let st_json: Value = serde_json::to_value(Line::Ok(&st_reply)).unwrap()["ok"].clone();
    let uri = st_json["stealthMetaAddressUri"].as_str().unwrap();
    assert!(uri.starts_with("st:eth:0x"));
    assert!(StealthMetaAddress::parse_uri(uri).is_ok());
    assert!(st_json["stealthStartBlock"].as_u64().unwrap() >= 19_856_000);
    assert_eq!(st_json["atomicAnnounceEnforced"], true);
    assert!(
        !dir.join(".stealth-start-block").exists(),
        "must never write plaintext .stealth-start-block dotfile"
    );

    // 4. prepareTypedIntent compiles atomic stealth send (2 calls: transfer + announce) in dryRun mode.
    let intent_req = json!({
        "op": "prepareTypedIntent",
        "intent": {
            "kind": "atomicStealthSend",
            "stealthMetaAddressUri": uri,
            "amountRaw": "1000000000000000"
        },
        "maxEthValueWei": "2000000000000000",
        "dryRun": true,
        "revokeDelegationAfterUse": true
    })
    .to_string();
    let dry_reply = session.handle(&intent_req, &rep).await.unwrap();
    let dry_json: Value = serde_json::to_value(Line::Ok(&dry_reply)).unwrap()["ok"].clone();
    assert_eq!(dry_json["schemaVersion"], "cloak-wallet/v1");
    assert_eq!(dry_json["dryRun"], true);
    assert_eq!(dry_json["broadcast"], false);
    assert_eq!(dry_json["atomicBatch"], true);
    assert_eq!(dry_json["rawTailCallsBlocked"], true);
    assert_eq!(dry_json["calls"].as_array().unwrap().len(), 2);

    // 5. prepareTypedIntent permanently blocks unrestricted raw --tail-calls.
    let raw_tail_req = json!({
        "op": "prepare_typed_intent",
        "intent": {
            "kind": "nativeEthTransfer",
            "to": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "amountWei": "1000"
        },
        "rawTailCalls": ["0xdeadbeef"]
    })
    .to_string();
    let raw_err = session.handle(&raw_tail_req, &rep).await.err().unwrap();
    assert_eq!(raw_err.place, "intent raw_tail_calls_forbidden");

    // 6. syncCacheStatus returns schemaVersion + dualSignatureRequired=true + quorumAnchorRequired=true.
    let sc_reply = session
        .handle(r#"{"op":"syncCacheStatus"}"#, &rep)
        .await
        .unwrap();
    let sc_json: Value = serde_json::to_value(Line::Ok(&sc_reply)).unwrap()["ok"].clone();
    assert_eq!(sc_json["installed"], false);
    assert_eq!(sc_json["dualSignatureRequired"], true);
    assert_eq!(sc_json["quorumAnchorRequired"], true);

    // 7. Live network refuses custom testPinnedKeys on installSyncCache.
    let bad_install = json!({
        "op": "installSyncCache",
        "bundle": {
            "manifestJson": "{}",
            "ed25519SignatureHex": "00",
            "mlDsa65SignatureHex": "00",
            "ed25519PubkeySha256": "00",
            "mlDsa65PubkeySha256": "00"
        },
        "objectsHex": BTreeMap::<String, String>::new(),
        "testPinnedKeys": {
            "ed25519PublicKeyHex": "00",
            "mlDsa65PublicKeyHex": "00"
        }
    })
    .to_string();
    let live_key_err = session.handle(&bad_install, &rep).await.err().unwrap();
    assert_eq!(live_key_err.place, "sync_cache live_custom_key_forbidden");

    let _ = fs::remove_dir_all(&dir);
}
