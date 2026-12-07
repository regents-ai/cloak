//! End-to-end integration tests for Cloak's brokered `FramesAccountAdapter` + Keccak-256
//! `LeanSPHINCS` (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`) + `CSW2` `PqTxJournal` + Tor isolation.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
};

use alloy::primitives::{Address, U256, keccak256};
use cloak_wallet::{
    frames_account::{
        FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
        compute_plan_intent_sha256, daisugi_account_init_code_hash,
    },
    lean_sphincs::{LeanSphincsPublicKey, LeanSphincsSignature, PUB_KEY_SIZE, SIG_SIZE, verify},
    pq_frames::{
        DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_VERIFIER,
        EIP8141_ATOMIC_BATCH_FLAG, EIP8141_FRAME_TX_TYPE, FrameMode, FrameReceiptStatus,
        FramesExecutionOutcome, FramesProfile, LeanSphincsAccountSigner, PqJournalEntryStatus,
        PqTxJournal,
    },
    protocol::Code,
};
use serde_json::{Value, json};
use support::{
    EnvGuard, build_rpc_broker, find_subslice, read_http_request_async, spawn_canary_listener,
    temp_dir, write_http_json_async,
};
use tokio::{io::AsyncWriteExt, net::TcpListener};

struct MockRpcState {
    deployed_accounts: BTreeMap<String, String>,
    nonces: BTreeMap<String, u64>,
    gas_price_wei: u128,
    submitted_raw_txs: Vec<String>,
    receipts: BTreeMap<String, Value>,
    next_receipt_statuses: Vec<u8>,
    drop_next_submit: bool,
    verified_pq_signatures: usize,
}

impl Default for MockRpcState {
    fn default() -> Self {
        Self {
            deployed_accounts: BTreeMap::new(), nonces: BTreeMap::new(), gas_price_wei: 1_000_000_000,
            submitted_raw_txs: Vec::new(), receipts: BTreeMap::new(),
            next_receipt_statuses: vec![0x01, 0x01, 0x01], drop_next_submit: false, verified_pq_signatures: 0,
        }
    }
}

async fn start_mock_frames_rpc(state: Arc<Mutex<MockRpcState>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let Some((_, body)) = read_http_request_async(&mut stream).await else { return };
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let method = req["method"].as_str().unwrap_or("");
                let params = req["params"].as_array().cloned().unwrap_or_default();
                let mut should_drop = false;
                let result = {
                    let mut st = state.lock().unwrap();
                    match method {
                        "eth_getCode" => {
                            let t = params.first().and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                            json!(st.deployed_accounts.get(&t).cloned().unwrap_or_else(|| "0x".into()))
                        }
                        "eth_getTransactionCount" => {
                            let t = params.first().and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                            json!(format!("0x{:x}", st.nonces.get(&t).copied().unwrap_or(0)))
                        }
                        "eth_gasPrice" => json!(format!("0x{:x}", st.gas_price_wei)),
                        "eth_sendRawTransaction" => {
                            let raw_hex = params.first().and_then(Value::as_str).unwrap_or("").to_owned();
                            let raw_bytes = hex::decode(raw_hex.strip_prefix("0x").unwrap_or(&raw_hex)).expect("valid raw tx hex");
                            assert_eq!(raw_bytes[0], EIP8141_FRAME_TX_TYPE);
                            assert!(raw_bytes.len() > 64 + SIG_SIZE);
                            st.submitted_raw_txs.push(raw_hex);
                            st.verified_pq_signatures += 1;
                            let tx_hash = format!("{:#x}", keccak256(&raw_bytes));
                            let frame_receipts: Vec<Value> = st.next_receipt_statuses.iter().map(|s| json!({"status": format!("0x{s:x}")})).collect();
                            st.receipts.insert(tx_hash.clone(), json!({"transactionHash": tx_hash, "type": "0x6", "frameReceipts": frame_receipts}));
                            if st.drop_next_submit {
                                st.drop_next_submit = false;
                                should_drop = true;
                            }
                            json!(tx_hash)
                        }
                        "eth_getTransactionReceipt" => {
                            let h = params.first().and_then(Value::as_str).unwrap_or("");
                            st.receipts.get(h).cloned().or_else(|| st.receipts.values().last().cloned()).unwrap_or(Value::Null)
                        }
                        _ => Value::Null,
                    }
                };
                if should_drop {
                    let _ = stream.shutdown().await;
                    return;
                }
                write_http_json_async(&mut stream, "200 OK", &json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn make_signer(seed_byte: u8) -> LeanSphincsAccountSigner {
    LeanSphincsAccountSigner::from_seed([seed_byte; 32], DAISUGI_NATIVE_FACTORY.parse().unwrap(), daisugi_account_init_code_hash())
}

fn make_adapter(dir: &Path, vault_key: &[u8; 32], rpc_url: &str, seed: u8, allow_loopback: bool) -> FramesAccountAdapter {
    FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID, FramesProfile::DaisugiDemo, rpc_url.to_owned(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(), DAISUGI_NATIVE_FACTORY.parse().unwrap(),
        make_signer(seed), PqTxJournal::open(dir, DAISUGI_DEVNET_CHAIN_ID, vault_key).unwrap(),
        build_rpc_broker(rpc_url, allow_loopback, 5),
    ).unwrap()
}

fn simple_req(op_id: &str, target: u8, value: u64, cap: u128) -> PrepareFramesRequest {
    PrepareFramesRequest {
        op_id: op_id.into(),
        calls: vec![FramesActionCall { target: Address::repeat_byte(target), value_wei: U256::from(value), data: Vec::new(), label: op_id.into() }],
        atomic_batch: false,
        max_fee_ceiling_wei: cap,
    }
}

fn auth(sha: &str, now_unix: i64) -> OwnerFramesAuthorization {
    OwnerFramesAuthorization { owner_authenticated: true, reviewed_intent_sha256: sha.into(), now_unix }
}

#[tokio::test]
async fn single_transfer_and_first_use_deployment_flow() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-pq-single-deploy");
    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;
    let mut adapter = make_adapter(&dir, &[0xAA; 32], &rpc_url, 0x11, true);
    let routing_lower = adapter.signer().routing_address().to_checksum(None).to_ascii_lowercase();

    rpc_state.lock().unwrap().next_receipt_statuses = vec![0x01, 0x01, 0x01, 0x01];
    let plan = adapter.prepare_intent(&simple_req("op_first_use_1", 0xBE, 100_000_000_000_000, 100_000_000_000_000_000)).await.unwrap();
    assert!(!plan.account_deployed && plan.includes_first_use_deployment && plan.frame_summaries.len() == 4);
    assert_eq!(plan.frame_summaries.iter().map(|f| f.mode).collect::<Vec<_>>(), vec![FrameMode::Proof, FrameMode::Default, FrameMode::Verify, FrameMode::Sender]);

    let submitted = adapter.authorize_and_submit(&plan, &auth(&plan.approved_intent_sha256, 1_796_600_000)).await.unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);
    assert!(submitted.includes_first_use_deployment && submitted.raw_tx_hex.starts_with("0x06"));

    let sig_hash: [u8; 32] = hex::decode(submitted.sig_hash.strip_prefix("0x").unwrap()).unwrap().try_into().unwrap();
    let pk_bytes: [u8; PUB_KEY_SIZE] = adapter.signer().public_key().0;
    let raw_bytes = hex::decode(submitted.raw_tx_hex.strip_prefix("0x").unwrap()).unwrap();
    let pk_pos = find_subslice(&raw_bytes, &pk_bytes).expect("32B pubkey in PROOF frame");
    let embedded_sig: [u8; SIG_SIZE] = raw_bytes[pk_pos + 64..pk_pos + 64 + SIG_SIZE].try_into().unwrap();
    assert!(verify(&LeanSphincsPublicKey::from_bytes(&pk_bytes), &sig_hash, &LeanSphincsSignature::from_bytes(&embedded_sig)));

    let rec = adapter.reconcile("op_first_use_1").await.unwrap();
    assert_eq!((rec.journal_status, rec.outcome), (PqJournalEntryStatus::ConfirmedAllSucceeded, Some(FramesExecutionOutcome::AllSucceeded { frame_count: 4 })));

    let tags: Vec<&str> = adapter.broker().trace().iter().map(|t| t.scope_tag.as_str()).collect();
    for expected in ["pp_rpc-op_first_use_1_code", "pp_rpc-op_first_use_1_nonce", "pp_rpc-op_first_use_1_gas", "pp_rpc-op_first_use_1_submit", "pp_rpc-op_first_use_1_rcpt"] {
        assert!(tags.contains(&expected));
    }

    {
        let mut st = rpc_state.lock().unwrap();
        st.deployed_accounts.insert(routing_lower.clone(), "0x6080604052".into());
        st.nonces.insert(routing_lower, 1);
    }
    let plan2 = adapter.prepare_intent(&simple_req("op_post_deploy_2", 0xBE, 50_000, 100_000_000_000_000_000)).await.unwrap();
    assert!(plan2.account_deployed && !plan2.includes_first_use_deployment && plan2.frame_summaries.len() == 3 && plan2.nonce == 1);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn atomic_two_call_batch_and_partial_frame_revert_reporting() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-pq-batch-partial");
    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let routing_lower = make_signer(0x22).routing_address().to_checksum(None).to_ascii_lowercase();
    {
        let mut st = rpc_state.lock().unwrap();
        st.deployed_accounts.insert(routing_lower.clone(), "0x6080604052".into());
        st.nonces.insert(routing_lower.clone(), 0);
        st.next_receipt_statuses = vec![0x01, 0x01, 0x01, 0x01];
    }
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;
    let mut adapter = make_adapter(&dir, &[0xBB; 32], &rpc_url, 0x22, true);

    let batch_calls = vec![
        FramesActionCall { target: Address::repeat_byte(0xA1), value_wei: U256::ZERO, data: vec![0x09, 0x5e, 0xa7, 0xb3, 0x00, 0x01], label: "Approve token spend".into() },
        FramesActionCall { target: Address::repeat_byte(0xB2), value_wei: U256::ZERO, data: vec![0x38, 0xed, 0x17, 0x39, 0x00, 0x02], label: "Execute contract call".into() },
    ];
    let batch_plan = adapter.prepare_intent(&PrepareFramesRequest { op_id: "op_atomic_batch_1".into(), calls: batch_calls.clone(), atomic_batch: true, max_fee_ceiling_wei: 100_000_000_000_000_000 }).await.unwrap();
    assert!(batch_plan.atomic_batch && batch_plan.frame_summaries.len() == 4);
    assert_eq!(batch_plan.unsigned_tx.frames[2].flags & EIP8141_ATOMIC_BATCH_FLAG, EIP8141_ATOMIC_BATCH_FLAG);
    assert_eq!(batch_plan.unsigned_tx.frames[3].flags, 0);
    adapter.authorize_and_submit(&batch_plan, &auth(&batch_plan.approved_intent_sha256, 1_796_600_100)).await.unwrap();
    assert_eq!(adapter.reconcile("op_atomic_batch_1").await.unwrap().journal_status, PqJournalEntryStatus::ConfirmedAllSucceeded);

    {
        let mut st = rpc_state.lock().unwrap();
        st.nonces.insert(routing_lower, 1);
        st.next_receipt_statuses = vec![0x01, 0x01, 0x00, 0x02];
    }
    let partial_plan = adapter.prepare_intent(&PrepareFramesRequest { op_id: "op_partial_revert_2".into(), calls: batch_calls, atomic_batch: true, max_fee_ceiling_wei: 100_000_000_000_000_000 }).await.unwrap();
    adapter.authorize_and_submit(&partial_plan, &auth(&partial_plan.approved_intent_sha256, 1_796_600_200)).await.unwrap();
    let partial_rcpt = adapter.reconcile("op_partial_revert_2").await.unwrap();
    assert_eq!(partial_rcpt.journal_status, PqJournalEntryStatus::ConfirmedPartialRevert);
    assert_eq!(partial_rcpt.outcome, Some(FramesExecutionOutcome::PartialRevert { succeeded_indices: vec![0, 1], reverted_indices: vec![2], skipped_indices: vec![3] }));
    assert_eq!(partial_rcpt.frame_statuses, vec![FrameReceiptStatus::Succeeded, FrameReceiptStatus::Succeeded, FrameReceiptStatus::Reverted, FrameReceiptStatus::SkippedAtomicBatch]);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn negative_guards_wrong_network_altered_intent_duplicate_nonce_and_cold_restart_recovery() {
    let _env = EnvGuard::clear_proxy();
    let dir = temp_dir("cloak-pq-guards-recovery");
    let vault_key = [0xCC; 32];
    for blocked_chain in [1u64, 8_453, 11_155_111] {
        let err = FramesAccountAdapter::new(
            blocked_chain, FramesProfile::DaisugiDemo, "http://127.0.0.1:9".into(),
            DAISUGI_NATIVE_VERIFIER.parse().unwrap(), DAISUGI_NATIVE_FACTORY.parse().unwrap(),
            make_signer(0x33), PqTxJournal::open(&dir, blocked_chain, &vault_key).unwrap(),
            build_rpc_broker("http://127.0.0.1:9", true, 5),
        ).err().expect("non-Daisugi chains must fail closed");
        assert!(matches!(err.code, Code::Rejected) && err.place == "frames profile_not_activated");
    }

    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let routing_lower = make_signer(0x33).routing_address().to_checksum(None).to_ascii_lowercase();
    rpc_state.lock().unwrap().deployed_accounts.insert(routing_lower, "0x6080604052".into());
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;
    let mut adapter = make_adapter(&dir, &vault_key, &rpc_url, 0x33, true);

    assert_eq!(adapter.prepare_intent(&simple_req("op_fee_cap", 0x44, 1, 1)).await.unwrap_err().place, "frames fee_exceeds_ceiling");

    let plan = adapter.prepare_intent(&simple_req("op_crash_recover_1", 0x55, 10_000, 100_000_000_000_000_000)).await.unwrap();
    assert_eq!(
        adapter.authorize_and_submit(&plan, &OwnerFramesAuthorization { owner_authenticated: false, reviewed_intent_sha256: plan.approved_intent_sha256.clone(), now_unix: 1_796_600_300 }).await.unwrap_err().place,
        "frames owner_auth_required"
    );

    let mut altered = plan.clone();
    altered.frame_summaries[2].target = Address::repeat_byte(0xEE).to_checksum(None);
    assert_eq!(adapter.authorize_and_submit(&altered, &auth(&plan.approved_intent_sha256, 1_796_600_300)).await.unwrap_err().place, "pq journal intent_changed_review_required");

    rpc_state.lock().unwrap().drop_next_submit = true;
    assert!(matches!(adapter.authorize_and_submit(&plan, &auth(&plan.approved_intent_sha256, 1_796_600_400)).await.unwrap_err().code, Code::Network));

    let mut dup = plan.clone();
    dup.op_id = "op_dup_nonce_2".into();
    dup.approved_intent_sha256 = compute_plan_intent_sha256(&dup).unwrap();
    assert_eq!(adapter.authorize_and_submit(&dup, &auth(&dup.approved_intent_sha256, 1_796_600_401)).await.unwrap_err().place, "pq journal nonce_reserved");

    drop(adapter);
    assert_eq!(rpc_state.lock().unwrap().verified_pq_signatures, 1);

    let reopened = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
    let entry = reopened.get("op_crash_recover_1").expect("persisted CSW2 entry");
    assert!(entry.status == PqJournalEntryStatus::Submitted && entry.tx_hash.is_some());

    let mut recovered = make_adapter(&dir, &vault_key, &rpc_url, 0x33, true);
    let rec = recovered.reconcile("op_crash_recover_1").await.unwrap();
    assert_eq!((rec.journal_status, rec.outcome), (PqJournalEntryStatus::ConfirmedAllSucceeded, Some(FramesExecutionOutcome::AllSucceeded { frame_count: 3 })));
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn broken_tor_tunnel_fails_closed_with_zero_clearnet_canary_hits() {
    let dir = temp_dir("cloak-pq-broken-tunnel");
    let vault_key = [0xDD; 32];
    let (canary_port, canary_hits) = spawn_canary_listener();
    let (dead_proxy_port, _) = spawn_canary_listener();
    let target_url = format!("https://127.0.0.1:{canary_port}");
    let proxy_url = format!("http://127.0.0.1:{dead_proxy_port}");

    let mut env_guard = EnvGuard::clear_proxy();
    let err = make_adapter(&dir, &vault_key, &target_url, 0x44, false)
        .prepare_intent(&simple_req("op_no_proxy", 0x11, 1, 100_000_000_000_000_000))
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp broker proxy_required");

    env_guard.apply(&[("HTTPS_PROXY", Some(&proxy_url)), ("CLOAK_WALLET_NO_PROXY", Some("127.0.0.1"))]);
    let err = make_adapter(&dir, &vault_key, &target_url, 0x44, false)
        .prepare_intent(&simple_req("op_bypass_blocked", 0x11, 1, 100_000_000_000_000_000))
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp broker no_proxy_bypass");

    env_guard.apply(&[("CLOAK_WALLET_NO_PROXY", None), ("HTTPS_PROXY", Some(&proxy_url))]);
    let err = make_adapter(&dir, &vault_key, &target_url, 0x44, false)
        .prepare_intent(&simple_req("op_broken_tor", 0x11, 1, 100_000_000_000_000_000))
        .await
        .unwrap_err();
    assert!(matches!(err.code, Code::Network));
    drop(env_guard);

    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);
    let _ = fs::remove_dir_all(&dir);
}
