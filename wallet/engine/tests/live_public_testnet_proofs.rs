//! LIVE PUBLIC TESTNET END-TO-END PROOFS (`#[ignore]` — opt-in via key env vars).

mod support;

use std::{fs, path::Path, time::Duration};

use alloy::{
    primitives::{U256, keccak256},
    signers::local::PrivateKeySigner,
};
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker, SandboxedPrivacyPoolsWorker,
        VerifiedArtifactCache, frozen_chain_manifests,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteRecord, PrivacyPoolsNoteStatus, PrivacyPoolsVaultState,
        PrivacyPoolsVaultStore,
    },
    privacy_pools_tx::{BuildSignedTxRequest, build_and_sign_eip1559_tx},
};
use serde_json::{Value, json};
use support::{
    EnvGuard, SEPOLIA_PUBLIC_RPC, broker_rpc, broker_rpc_raw, circuit_files_json,
    default_pp_cache_dir, find_node_bin, parse_u256_hex, parse_u64_hex, sign_pp_derivation,
    spawn_connect_proxy, temp_dir, unique_nanos, wait_for_live_receipt, worker_script_path,
};

#[cfg(feature = "lean-pcs-experimental")]
const DAISUGI_PUBLIC_RPC: &str = "https://rpc.daisugi-devnet-0.ethpandaops.io";

fn load_signer_from_env(var_name: &str) -> PrivateKeySigner {
    let path = std::env::var(var_name).unwrap_or_else(|_| panic!("{var_name} must point to a 0o600 local key JSON file"));
    let v: Value = serde_json::from_str(&fs::read_to_string(&path).expect("read key file")).expect("parse key json");
    v["private_key"].as_str().expect("private_key field").parse().expect("valid secp256k1 private key")
}

#[tokio::test]
#[ignore = "Broadcasts real public Sepolia transaction; run explicitly with CLOAK_LIVE_SEPOLIA_KEY_FILE"]
async fn live_public_sepolia_gate1_deposit_and_brokered_sync() {
    let signer = load_signer_from_env("CLOAK_LIVE_SEPOLIA_KEY_FILE");
    let depositor_hex = signer.address().to_checksum(None);
    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();

    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy.allow_url(BrokerRole::PpRpc, SEPOLIA_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url).unwrap();
    policy.allow_url(BrokerRole::PpAsp, sepolia.asp_base_url).unwrap();
    policy.allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud").unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    assert_eq!(parse_u64_hex(broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_chain", "eth_chainId", json!([])).await.as_str().unwrap()), 11_155_111);
    let bal_wei = parse_u256_hex(broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_bal", "eth_getBalance", json!([depositor_hex, "latest"])).await.as_str().unwrap());
    let deposit_wei: u128 = 50_000_000_000_000_000;
    assert!(bal_wei >= U256::from(deposit_wei + 5_000_000_000_000_000u128), "balance too low: {bal_wei}");
    let nonce = parse_u64_hex(broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_nonce", "eth_getTransactionCount", json!([depositor_hex, "pending"])).await.as_str().unwrap());
    let vcode = broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_vcode", "eth_getCode", json!([sepolia.deposit_verifier, "latest"])).await;
    assert_eq!(format!("{:#x}", keccak256(hex::decode(vcode.as_str().unwrap().trim_start_matches("0x")).unwrap())), sepolia.deposit_verifier_codehash);

    let cache = VerifiedArtifactCache::new(default_pp_cache_dir("ppv2-live-sep-cache"), vec!["https://gateway.pinata.cloud/ipfs".into()]).unwrap();
    let dep_files = cache.ensure_circuit(CeremonyTier::SepoliaStaging, "deposit", "live-sep-dep-cache", &mut broker).await.unwrap();
    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-live-sep-worker.stderr.log");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&find_node_bin(), &worker_script_path(), log_path).unwrap();

    let (sig_hex, _, addr_hash_hex) = sign_pp_derivation(&signer);
    worker.call("derive_account", json!({"signature": sig_hex, "signerAddress": depositor_hex, "addressHash": addr_hash_hex, "revocableKeyIndex": "0x0"}), &mut broker).await.unwrap();

    let now_nanos = unique_nanos();
    let mut secret_bytes = keccak256(format!("cloak-live-sep-secret-{now_nanos}").as_bytes()).0;
    secret_bytes[0] = 0x00;
    let mut nah_bytes = keccak256(format!("cloak-live-sep-nah-{depositor_hex}-{now_nanos}").as_bytes()).0;
    nah_bytes[0] = 0x00;

    let dep_res = worker.call("prove_and_encode_deposit", json!({
        "circuitFiles": circuit_files_json(&dep_files),
        "witness": {
            "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "value": format!("0x{deposit_wei:x}"), "context": "auto",
            "noteAddressHash": format!("0x{}", hex::encode(nah_bytes)), "depositSecret": format!("0x{}", hex::encode(secret_bytes)),
        },
        "noteData": {"hint": "0x0000000000000000000000000000000000000000000000000000000000000001", "data": "0x1234"},
        "aspCiphertext": "0x5678",
        "verifyOnChain": {"rpcUrl": SEPOLIA_PUBLIC_RPC, "verifierAddress": sepolia.deposit_verifier, "opId": "live-sep-verifier"}
    }), &mut broker).await.unwrap();
    assert_eq!((&dep_res["localVerified"], &dep_res["onChainVerified"]), (&json!(true), &json!(true)));
    let dep_calldata = dep_res["calldata"].as_str().unwrap().to_owned();

    let tx_obj = json!({"from": depositor_hex, "to": sepolia.entrypoint, "value": format!("0x{deposit_wei:x}"), "data": dep_calldata});
    let sim = broker_rpc_raw(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_sim", "eth_call", json!([tx_obj, "latest"])).await;
    assert!(sim.get("error").is_none() || sim["error"].is_null(), "pre-flight eth_call failed: {sim}");
    let est_gas = parse_u64_hex(broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_est_gas", "eth_estimateGas", json!([tx_obj])).await.as_str().unwrap());
    let latest_blk = broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_blk", "eth_getBlockByNumber", json!(["latest", false])).await;
    let base_fee: u128 = parse_u256_hex(latest_blk.get("baseFeePerGas").and_then(Value::as_str).unwrap_or("0x3b9aca00")).try_into().unwrap();
    let max_priority_fee: u128 = 1_500_000_000;
    let signed = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
        chain_id: 11_155_111, to: sepolia.entrypoint.into(), calldata_hex: dep_calldata,
        value_wei: deposit_wei.to_string(), nonce, gas_limit: (est_gas * 13 / 10).max(950_000),
        max_fee_per_gas_wei: (base_fee * 4).max(2_000_000_000) + max_priority_fee,
        max_priority_fee_per_gas_wei: max_priority_fee, allow_mainnet_signing: false,
    }, &signer).unwrap();

    let tx_hash = broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_broadcast", "eth_sendRawTransaction", json!([signed.raw_tx_hex])).await.as_str().unwrap().to_owned();
    assert_eq!(tx_hash.to_ascii_lowercase(), signed.tx_hash.to_ascii_lowercase());
    let receipt = wait_for_live_receipt(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_rcpt", &tx_hash, 40).await;
    assert_eq!(receipt["status"].as_str(), Some("0x1"));
    assert!(!receipt["logs"].as_array().unwrap().is_empty());

    let vault_dir = temp_dir("cloak-live-sep-vault");
    let store = PrivacyPoolsVaultStore::new(&vault_dir, 11_155_111, &[0x99; 32]).unwrap();
    let commitment = dep_res["pubSignals"][0].as_str().unwrap().to_owned();
    store.save(&PrivacyPoolsVaultState {
        chain_id: 11_155_111, verifier_codehash_verified: true,
        notes: vec![PrivacyPoolsNoteRecord {
            commitment, nullifier: "0x00".into(), label: dep_res["pubSignals"][1].as_str().unwrap_or("0x0").into(),
            asset_symbol: "ETH".into(), pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".into(),
            amount_raw: deposit_wei, status: PrivacyPoolsNoteStatus::AspScreeningPending,
            deposit_tx_hash: Some(tx_hash.clone()), created_at_unix: (now_nanos / 1_000_000_000) as i64,
        }],
        ..Default::default()
    }).unwrap();
    assert_eq!(store.load().unwrap().unwrap().notes[0].deposit_tx_hash.as_deref(), Some(tx_hash.as_str()));

    let quote = worker.call("fetch_live_relayer_quote", json!({
        "relayerBaseUrl": sepolia.relayer_base_url, "chainId": 11_155_111, "kind": "relayed_withdraw",
        "asset": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", "amount": deposit_wei.to_string(),
        "recipient": depositor_hex, "inputs": 1, "outputs": 1, "opId": "live-sep-relayer-quote"
    }), &mut broker).await.unwrap();
    assert!(quote["processor"].as_str().unwrap().starts_with("0x"));
    assert!(proxy_auths.lock().unwrap().len() >= 6);
    let _ = fs::remove_dir_all(&vault_dir);
}

#[cfg(feature = "lean-pcs-experimental")]
#[tokio::test]
#[ignore = "Broadcasts real live Daisugi devnet-0 txs; run explicitly with CLOAK_LIVE_DAISUGI_KEY_FILE"]
async fn live_public_daisugi_devnet_deploy_and_lean_sphincs_frame_tx() {
    use alloy::primitives::{Address, B256, TxKind};
    use cloak_lean_interop::{
        daisugi_rlp::{
            DaisugiFrame, DaisugiFrameSignature, DaisugiFrameTx, DaisugiMempoolWrapper,
            DaisugiWrapperContent, FRAME_MODE_SENDER, FRAME_MODE_VERIFY,
        },
        envelope::DependencyTriple,
    };
    use cloak_wallet::{
        frames_account::{
            FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
        },
        lean_sphincs::SIG_SIZE,
        pq_frames::{
            AccountSigner, DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY,
            DAISUGI_NATIVE_IMPLEMENTATION, DAISUGI_NATIVE_VERIFIER, FramesExecutionOutcome,
            FramesProfile, LeanSphincsAccountSigner, PqJournalEntryStatus, PqTxJournal,
            SignatureScheme, daisugi_clone_runtime_code, encode_daisugi_deploy_calldata,
            encode_daisugi_verify_calldata,
        },
    };

    let sponsor = load_signer_from_env("CLOAK_LIVE_DAISUGI_KEY_FILE");
    let sponsor_hex = sponsor.address().to_checksum(None);
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);
    let mut broker = support::build_rpc_broker(DAISUGI_PUBLIC_RPC, false, 60);

    assert_eq!(parse_u64_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_chain", "eth_chainId", json!([])).await.as_str().unwrap()), DAISUGI_DEVNET_CHAIN_ID);
    let bal_wei = parse_u256_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_bal", "eth_getBalance", json!([sponsor_hex, "latest"])).await.as_str().unwrap());
    assert!(bal_wei >= U256::from(2_000_000_000_000_000_000u128));
    let mut sponsor_nonce = parse_u64_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_nonce", "eth_getTransactionCount", json!([sponsor_hex, "pending"])).await.as_str().unwrap());

    let now_nanos = unique_nanos();
    let (fee_cap, prio_fee) = (5_000_000_000u128, 2_000_000_000u128);

    // PART A: Deploy 77B LeanSPHINCS smart account + live Type 0x06 Frame Tx.
    let pq_signer_a = LeanSphincsAccountSigner::from_seed_daisugi(keccak256(format!("cloak-live-daisugi-native-{now_nanos}").as_bytes()).0, B256::ZERO);
    let (pk_a, pq_account_a) = (pq_signer_a.public_key(), pq_signer_a.routing_address());
    let pq_account_a_hex = pq_account_a.to_checksum(None);
    let factory_addr: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();

    let (dep_a_hash, dep_a_raw) = support::sign_eip1559_raw(&sponsor, DAISUGI_DEVNET_CHAIN_ID, sponsor_nonce, TxKind::Call(factory_addr), U256::ZERO, encode_daisugi_deploy_calldata(pk_a, B256::ZERO).to_vec(), 300_000, fee_cap, prio_fee);
    sponsor_nonce += 1;
    let send_dep_a = broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_dep_a_send", "eth_sendRawTransaction", json!([dep_a_raw])).await;
    assert_eq!(send_dep_a.as_str().unwrap().to_ascii_lowercase(), dep_a_hash.to_ascii_lowercase());
    assert_eq!(wait_for_live_receipt(&mut broker, DAISUGI_PUBLIC_RPC, "dai_dep_a", &dep_a_hash, 40).await["status"].as_str(), Some("0x1"));

    let deployed_code = broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_code_a", "eth_getCode", json!([pq_account_a_hex, "latest"])).await;
    assert_eq!(hex::decode(deployed_code.as_str().unwrap().trim_start_matches("0x")).unwrap(), daisugi_clone_runtime_code(DAISUGI_NATIVE_IMPLEMENTATION.parse().unwrap(), pk_a));

    let (fund_a_hash, fund_a_raw) = support::sign_eip1559_raw(&sponsor, DAISUGI_DEVNET_CHAIN_ID, sponsor_nonce, TxKind::Call(pq_account_a), U256::from(500_000_000_000_000_000u128), Vec::new(), 50_000, fee_cap, prio_fee);
    broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_fund_a_send", "eth_sendRawTransaction", json!([fund_a_raw])).await;
    assert_eq!(wait_for_live_receipt(&mut broker, DAISUGI_PUBLIC_RPC, "dai_fund_a", &fund_a_hash, 40).await["status"].as_str(), Some("0x1"));

    let nonce_a = parse_u64_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_nonce_a", "eth_getTransactionCount", json!([pq_account_a_hex, "pending"])).await.as_str().unwrap());
    let recipient_a = PrivateKeySigner::random().address();
    let send_val_a: u128 = 1_000_000_000_000_000;
    let mut frame_tx_a = DaisugiFrameTx {
        chain_id: DAISUGI_DEVNET_CHAIN_ID, nonce_keys: Some(Vec::new()), nonce: nonce_a, sender: *pq_account_a.as_ref(),
        frames: vec![
            DaisugiFrame { mode: FRAME_MODE_VERIFY, flags: 0x03, target: None, execution_gas_limit: 450_000, state_gas_limit: 0, value_wei: 0, data: Vec::new() },
            DaisugiFrame { mode: FRAME_MODE_SENDER, flags: 0, target: Some(*recipient_a.as_ref()), execution_gas_limit: 50_000, state_gas_limit: 0, value_wei: send_val_a, data: Vec::new() },
        ],
        signatures: vec![DaisugiFrameSignature { scheme: 0, signer: None, msg: Vec::new(), signature: vec![0u8; SIG_SIZE] }],
        max_fee_per_gas: 50_000_000_000_000_000, max_priority_fee_per_gas: prio_fee, blob_versioned_hashes: Vec::new(),
    };
    let sig_hash_a = frame_tx_a.compute_sig_hash();
    let tagged_a = pq_signer_a.sign_digest(&sig_hash_a, &SignatureScheme::pinned_lean_sphincs()).unwrap();
    let sig_arr_a: [u8; SIG_SIZE] = tagged_a.signature_bytes.as_slice().try_into().unwrap();
    let verify_ok_a = broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_vcheck_a", "eth_call", json!([{"to": DAISUGI_NATIVE_VERIFIER, "data": format!("0x{}", hex::encode(encode_daisugi_verify_calldata(pk_a, &sig_hash_a, &sig_arr_a)))}, "latest"])).await;
    assert_eq!(verify_ok_a.as_str(), Some("0x0000000000000000000000000000000000000000000000000000000000000001"));

    frame_tx_a.signatures[0].signature = tagged_a.signature_bytes.clone();
    assert_eq!(frame_tx_a.compute_sig_hash(), sig_hash_a);
    let raw_frame_a = format!("0x{}", hex::encode(frame_tx_a.encode_eip2718(false)));
    let send_frame_a = broker_rpc_raw(&mut broker, DAISUGI_PUBLIC_RPC, "dai_frame_a_send", "eth_sendRawTransaction", json!([raw_frame_a])).await;
    assert!(send_frame_a.get("error").is_none() || send_frame_a["error"].is_null(), "frame tx failed: {send_frame_a}");
    let frame_a_hash = send_frame_a["result"].as_str().unwrap().to_owned();
    assert_eq!(wait_for_live_receipt(&mut broker, DAISUGI_PUBLIC_RPC, "dai_frame_a", &frame_a_hash, 40).await["status"].as_str(), Some("0x1"));
    assert_eq!(parse_u256_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_rec_a_bal", "eth_getBalance", json!([recipient_a.to_checksum(None), "latest"])).await.as_str().unwrap()), U256::from(send_val_a));

    // PART B: Full FramesAccountAdapter flow.
    let journal_dir = temp_dir("cloak-live-daisugi-journal");
    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID, FramesProfile::DaisugiDemo, DAISUGI_PUBLIC_RPC.into(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(), factory_addr, pq_signer_a,
        PqTxJournal::open(&journal_dir, DAISUGI_DEVNET_CHAIN_ID, &[0xA5; 32]).unwrap(),
        support::build_rpc_broker(DAISUGI_PUBLIC_RPC, false, 60),
    ).unwrap();

    let (recipient_b, send_val_b) = (PrivateKeySigner::random().address(), 2_000_000_000_000_000u128);
    let plan = adapter.prepare_intent(&PrepareFramesRequest {
        op_id: "live_daisugi_adapter_1".into(),
        calls: vec![FramesActionCall { target: recipient_b, value_wei: U256::from(send_val_b), data: Vec::new(), label: "Live Daisugi FramesAccountAdapter PQ send".into() }],
        atomic_batch: false, max_fee_ceiling_wei: 200_000_000_000_000_000,
    }).await.unwrap();
    assert!(plan.account_deployed && !plan.includes_first_use_deployment);

    let submitted = adapter.submit_daisugi_native_frame_tx(&plan, &OwnerFramesAuthorization {
        owner_authenticated: true, reviewed_intent_sha256: plan.approved_intent_sha256.clone(), now_unix: (now_nanos / 1_000_000_000) as i64,
    }, Vec::new()).await.unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);

    let mut reconciled = None;
    for _ in 0..40 {
        let r = adapter.reconcile("live_daisugi_adapter_1").await.unwrap();
        if r.outcome.is_some() {
            reconciled = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let rec = reconciled.expect("LIVE Daisugi FramesAccountAdapter tx must mine");
    assert_eq!(rec.outcome, Some(FramesExecutionOutcome::AllSucceeded { frame_count: 2 }));
    assert_eq!((rec.journal_status, rec.frame_statuses.len()), (PqJournalEntryStatus::ConfirmedAllSucceeded, 2));
    assert_eq!(parse_u256_hex(broker_rpc(&mut broker, DAISUGI_PUBLIC_RPC, "dai_rec_b_bal", "eth_getBalance", json!([recipient_b.to_checksum(None), "latest"])).await.as_str().unwrap()), U256::from(send_val_b));
    assert!(proxy_auths.lock().unwrap().len() >= 10);
    let _ = (std::any::type_name::<DaisugiMempoolWrapper>(), std::any::type_name::<DaisugiWrapperContent>(), std::any::type_name::<DependencyTriple>());
    let _ = fs::remove_dir_all(&journal_dir);
}
