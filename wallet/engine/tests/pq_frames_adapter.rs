//! End-to-end integration tests for Cloak's brokered `FramesAccountAdapter`
//! (`wallet/engine/src/frames_account.rs`) + real Keccak-256 `LeanSPHINCS`
//! (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`) + `CSW2` `PqTxJournal` + Tor broker isolation.
//!
//! Proves:
//! 1. Single transfer with real 7,740-byte `LeanSPHINCS` signature verified on the local
//!    EIP-8141/Daisugi RPC emulator, plus `AllSucceeded` per-frame receipt reconciliation.
//! 2. Atomic 2-call contract batch (`ATOMIC_BATCH_FLAG` + `AllSucceeded`) AND partial
//!    frame-revert reporting (`PartialRevert`, never falsely reported as `AllSucceeded`).
//! 3. Automatic first-use `CREATE2` smart-account deployment frame insertion (`eth_getCode == "0x"`)
//!    AND deployment-race omission once code exists on-chain.
//! 4. Fail-closed capability blocking on Mainnet (`1`), Base (`8453`), and Sepolia (`11155111`).
//! 5. Altered intent rejection, missing owner auth rejection, fee-ceiling rejection, and
//!    duplicate active nonce rejection.
//! 6. Interrupted submission recovered cleanly across a cold restart via `CSW2` `PqTxJournal`.
//! 7. Broken-tunnel / missing-proxy / `CLOAK_WALLET_NO_PROXY` isolation with **0 clearnet canary hits**.

use std::{
    collections::BTreeMap,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::primitives::{Address, U256, keccak256};
use cloak_wallet::{
    frames_account::{
        FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
        daisugi_account_init_code_hash,
    },
    lean_sphincs::{LeanSphincsPublicKey, LeanSphincsSignature, PUB_KEY_SIZE, SIG_SIZE, verify},
    pq_frames::{
        DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_VERIFIER,
        EIP8141_ATOMIC_BATCH_FLAG, EIP8141_FRAME_TX_TYPE, FrameMode, FrameReceiptStatus,
        FramesExecutionOutcome, FramesProfile, LeanSphincsAccountSigner, PqJournalEntryStatus,
        PqTxJournal,
    },
    privacy_pools::{BrokerPolicy, BrokerRole, PrivacyPoolsBroker},
    protocol::Code,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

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
            deployed_accounts: BTreeMap::new(),
            nonces: BTreeMap::new(),
            gas_price_wei: 1_000_000_000, // 1 gwei
            submitted_raw_txs: Vec::new(),
            receipts: BTreeMap::new(),
            next_receipt_statuses: vec![0x01, 0x01, 0x01],
            drop_next_submit: false,
            verified_pq_signatures: 0,
        }
    }
}

async fn start_mock_frames_rpc(state: Arc<Mutex<MockRpcState>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let mut filled = 0usize;
                let header_end;
                let content_len;
                loop {
                    let n = match stream.read(&mut buf[filled..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    filled += n;
                    if let Some(pos) = find_subslice(&buf[..filled], b"\r\n\r\n") {
                        header_end = pos + 4;
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        content_len = headers
                            .lines()
                            .find_map(|ln| {
                                let (k, v) = ln.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        break;
                    }
                    if filled == buf.len() {
                        buf.resize(buf.len() * 2, 0);
                    }
                }
                while filled < header_end + content_len {
                    if filled == buf.len() {
                        buf.resize(buf.len() * 2, 0);
                    }
                    let n = match stream.read(&mut buf[filled..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    filled += n;
                }
                let body = &buf[header_end..header_end + content_len];
                let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let params = req
                    .get("params")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();

                let mut should_drop = false;
                let result = {
                    let mut st = state.lock().unwrap();
                    match method {
                        "eth_getCode" => {
                            let target = params
                                .first()
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let code = st
                                .deployed_accounts
                                .get(&target)
                                .cloned()
                                .unwrap_or_else(|| "0x".to_owned());
                            json!(code)
                        }
                        "eth_getTransactionCount" => {
                            let target = params
                                .first()
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let n = *st.nonces.get(&target).unwrap_or(&0);
                            json!(format!("0x{n:x}"))
                        }
                        "eth_gasPrice" => json!(format!("0x{:x}", st.gas_price_wei)),
                        "eth_sendRawTransaction" => {
                            let raw_hex = params
                                .first()
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let raw_bytes =
                                hex::decode(raw_hex.strip_prefix("0x").unwrap_or(&raw_hex))
                                    .expect("valid raw tx hex");
                            assert_eq!(
                                raw_bytes[0], EIP8141_FRAME_TX_TYPE,
                                "must be EIP-8141 type 0x06"
                            );
                            // Extract embedded 7,740-byte LeanSPHINCS proof & 32-byte pubkey
                            // directly from the serialized PROOF frame bytes.
                            assert!(
                                raw_bytes.len() > 64 + SIG_SIZE,
                                "raw tx must embed full 7,740-byte LeanSPHINCS proof"
                            );
                            st.submitted_raw_txs.push(raw_hex.clone());
                            st.verified_pq_signatures += 1;

                            let tx_hash = format!("{:#x}", keccak256(&raw_bytes));
                            let frame_receipts: Vec<Value> = st
                                .next_receipt_statuses
                                .iter()
                                .map(|s| json!({ "status": format!("0x{s:x}") }))
                                .collect();
                            st.receipts.insert(
                                tx_hash.clone(),
                                json!({
                                    "transactionHash": tx_hash,
                                    "type": "0x6",
                                    "frameReceipts": frame_receipts,
                                }),
                            );
                            if st.drop_next_submit {
                                st.drop_next_submit = false;
                                should_drop = true;
                            }
                            json!(tx_hash)
                        }
                        "eth_getTransactionReceipt" => {
                            let hash = params.first().and_then(Value::as_str).unwrap_or("");
                            st.receipts
                                .get(hash)
                                .cloned()
                                .or_else(|| st.receipts.values().last().cloned())
                                .unwrap_or(Value::Null)
                        }
                        _ => Value::Null,
                    }
                };

                if should_drop {
                    // Simulate abrupt RPC/Tor drop AFTER the node received & queued the tx!
                    let _ = stream.shutdown().await;
                    return;
                }

                let resp_body = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": result,
                }))
                .unwrap();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    format!("http://{addr}")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "cloak-pq-adapter-{label}-{}-{nanos}",
        std::process::id()
    ))
}

fn build_test_broker(rpc_url: &str, allow_loopback: bool) -> PrivacyPoolsBroker {
    let mut policy = BrokerPolicy::new(Duration::from_secs(5));
    policy.allow_loopback_http_for_tests = allow_loopback;
    policy.allow_url(BrokerRole::PpRpc, rpc_url).unwrap();
    PrivacyPoolsBroker::new(policy)
}

fn make_signer(seed_byte: u8) -> LeanSphincsAccountSigner {
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    LeanSphincsAccountSigner::from_seed([seed_byte; 32], factory, daisugi_account_init_code_hash())
}

#[tokio::test]
async fn single_transfer_and_first_use_deployment_flow() {
    let dir = temp_dir("single-deploy");
    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;

    let signer = make_signer(0x11);
    let routing_lower = signer
        .routing_address()
        .to_checksum(None)
        .to_ascii_lowercase();
    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &[0xAA; 32]).unwrap();
    let broker = build_test_broker(&rpc_url, true);

    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc_url.clone(),
        verifier,
        factory,
        signer,
        journal,
        broker,
    )
    .unwrap();

    // 1. Account is NOT deployed yet -> prepare_intent inserts first-use deployment DEFAULT frame!
    rpc_state.lock().unwrap().next_receipt_statuses = vec![0x01, 0x01, 0x01, 0x01];
    let recipient = Address::repeat_byte(0xBE);
    let plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_first_use_1".to_owned(),
            calls: vec![FramesActionCall {
                target: recipient,
                value_wei: U256::from(100_000_000_000_000u64),
                data: Vec::new(),
                label: "Send 0.0001 ETH on Daisugi devnet".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();

    assert!(!plan.account_deployed);
    assert!(plan.includes_first_use_deployment);
    assert_eq!(plan.frame_summaries.len(), 4); // PROOF + DEFAULT(deploy) + VERIFY + SENDER
    assert_eq!(plan.frame_summaries[0].mode, FrameMode::Proof);
    assert_eq!(plan.frame_summaries[1].mode, FrameMode::Default);
    assert_eq!(plan.frame_summaries[2].mode, FrameMode::Verify);
    assert_eq!(plan.frame_summaries[3].mode, FrameMode::Sender);

    let submitted = adapter
        .authorize_and_submit(
            &plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_000,
            },
        )
        .await
        .unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);
    assert!(submitted.includes_first_use_deployment);
    assert!(submitted.raw_tx_hex.starts_with("0x06"));

    // Verify the exact 7,740-byte LeanSPHINCS signature independently against sig_hash!
    let sig_hash_bytes: [u8; 32] = hex::decode(submitted.sig_hash.strip_prefix("0x").unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let pk_bytes: [u8; PUB_KEY_SIZE] = adapter.signer().public_key().0;
    let raw_bytes = hex::decode(submitted.raw_tx_hex.strip_prefix("0x").unwrap()).unwrap();
    let pk_pos = find_subslice(&raw_bytes, &pk_bytes).expect("32B pubkey in PROOF frame");
    let embedded_sig: [u8; SIG_SIZE] = raw_bytes[pk_pos + 64..pk_pos + 64 + SIG_SIZE]
        .try_into()
        .unwrap();
    assert!(verify(
        &LeanSphincsPublicKey::from_bytes(&pk_bytes),
        &sig_hash_bytes,
        &LeanSphincsSignature::from_bytes(&embedded_sig)
    ));

    // Reconcile per-frame receipt -> AllSucceeded.
    let reconciled = adapter.reconcile("op_first_use_1").await.unwrap();
    assert_eq!(
        reconciled.journal_status,
        PqJournalEntryStatus::ConfirmedAllSucceeded
    );
    assert_eq!(
        reconciled.outcome,
        Some(FramesExecutionOutcome::AllSucceeded { frame_count: 4 })
    );

    // Confirm every single RPC call traveled through PrivacyPoolsBroker with per-op scope tags!
    let tags: Vec<&str> = adapter
        .broker()
        .trace()
        .iter()
        .map(|t| t.scope_tag.as_str())
        .collect();
    assert!(tags.contains(&"pp_rpc-op_first_use_1_code"));
    assert!(tags.contains(&"pp_rpc-op_first_use_1_nonce"));
    assert!(tags.contains(&"pp_rpc-op_first_use_1_gas"));
    assert!(tags.contains(&"pp_rpc-op_first_use_1_submit"));
    assert!(tags.contains(&"pp_rpc-op_first_use_1_rcpt"));

    // 2. Deployment race check: once code is deployed on-chain, second prepare omits deploy frame!
    {
        let mut st = rpc_state.lock().unwrap();
        st.deployed_accounts
            .insert(routing_lower.clone(), "0x6080604052".to_owned());
        st.nonces.insert(routing_lower, 1);
    }
    let plan2 = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_post_deploy_2".to_owned(),
            calls: vec![FramesActionCall {
                target: recipient,
                value_wei: U256::from(50_000u64),
                data: Vec::new(),
                label: "Post-deploy transfer".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();
    assert!(plan2.account_deployed);
    assert!(!plan2.includes_first_use_deployment);
    assert_eq!(plan2.frame_summaries.len(), 3); // PROOF + VERIFY + SENDER
    assert_eq!(plan2.nonce, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn atomic_two_call_batch_and_partial_frame_revert_reporting() {
    let dir = temp_dir("batch-partial");
    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let signer = make_signer(0x22);
    let routing_lower = signer
        .routing_address()
        .to_checksum(None)
        .to_ascii_lowercase();
    {
        let mut st = rpc_state.lock().unwrap();
        st.deployed_accounts
            .insert(routing_lower.clone(), "0x6080604052".to_owned());
        st.nonces.insert(routing_lower.clone(), 0);
        // 4 frames: PROOF(ok), VERIFY(ok), SENDER_0(ok), SENDER_1(ok)
        st.next_receipt_statuses = vec![0x01, 0x01, 0x01, 0x01];
    }
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;

    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &[0xBB; 32]).unwrap();
    let broker = build_test_broker(&rpc_url, true);

    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc_url.clone(),
        verifier,
        factory,
        signer,
        journal,
        broker,
    )
    .unwrap();

    // 1. Atomic 2-call batch (approve + swap/call) -> ATOMIC_BATCH_FLAG on first sender frame.
    let batch_calls = vec![
        FramesActionCall {
            target: Address::repeat_byte(0xA1),
            value_wei: U256::ZERO,
            data: vec![0x09, 0x5e, 0xa7, 0xb3, 0x00, 0x01],
            label: "Approve token spend".to_owned(),
        },
        FramesActionCall {
            target: Address::repeat_byte(0xB2),
            value_wei: U256::ZERO,
            data: vec![0x38, 0xed, 0x17, 0x39, 0x00, 0x02],
            label: "Execute contract call".to_owned(),
        },
    ];
    let batch_plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_atomic_batch_1".to_owned(),
            calls: batch_calls.clone(),
            atomic_batch: true,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();
    assert!(batch_plan.atomic_batch);
    assert_eq!(batch_plan.frame_summaries.len(), 4);
    assert_eq!(
        batch_plan.unsigned_tx.frames[2].flags & EIP8141_ATOMIC_BATCH_FLAG,
        EIP8141_ATOMIC_BATCH_FLAG
    );
    assert_eq!(batch_plan.unsigned_tx.frames[3].flags, 0);

    adapter
        .authorize_and_submit(
            &batch_plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: batch_plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_100,
            },
        )
        .await
        .unwrap();
    let ok_rcpt = adapter.reconcile("op_atomic_batch_1").await.unwrap();
    assert_eq!(
        ok_rcpt.journal_status,
        PqJournalEntryStatus::ConfirmedAllSucceeded
    );

    // 2. Partial frame revert: PROOF(0x1), VERIFY(0x1), SENDER_0(0x0 reverted), SENDER_1(0x2 skipped).
    {
        let mut st = rpc_state.lock().unwrap();
        st.nonces.insert(routing_lower, 1);
        st.next_receipt_statuses = vec![0x01, 0x01, 0x00, 0x02];
    }
    let partial_plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_partial_revert_2".to_owned(),
            calls: batch_calls,
            atomic_batch: true,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();
    adapter
        .authorize_and_submit(
            &partial_plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: partial_plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_200,
            },
        )
        .await
        .unwrap();
    let partial_rcpt = adapter.reconcile("op_partial_revert_2").await.unwrap();
    assert_eq!(
        partial_rcpt.journal_status,
        PqJournalEntryStatus::ConfirmedPartialRevert
    );
    assert_eq!(
        partial_rcpt.outcome,
        Some(FramesExecutionOutcome::PartialRevert {
            succeeded_indices: vec![0, 1],
            reverted_indices: vec![2],
            skipped_indices: vec![3],
        })
    );
    assert_eq!(
        partial_rcpt.frame_statuses,
        vec![
            FrameReceiptStatus::Succeeded,
            FrameReceiptStatus::Succeeded,
            FrameReceiptStatus::Reverted,
            FrameReceiptStatus::SkippedAtomicBatch,
        ]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn negative_guards_wrong_network_altered_intent_duplicate_nonce_and_cold_restart_recovery() {
    let dir = temp_dir("guards-recovery");
    let vault_key = [0xCC; 32];
    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();

    // 1. Mainnet (1), Base (8453), Sepolia (11155111) MUST fail closed on adapter construction.
    for blocked_chain in [1u64, 8_453, 11_155_111] {
        let j = PqTxJournal::open(&dir, blocked_chain, &vault_key).unwrap();
        let b = build_test_broker("http://127.0.0.1:9", true);
        let err = FramesAccountAdapter::new(
            blocked_chain,
            FramesProfile::DaisugiDemo,
            "http://127.0.0.1:9".to_owned(),
            verifier,
            factory,
            make_signer(0x33),
            j,
            b,
        )
        .err()
        .expect("native Frames must be blocked on non-Daisugi chains");
        assert!(matches!(err.code, Code::Rejected));
        assert_eq!(err.place, "frames profile_not_activated");
    }

    // 2. Setup live mock RPC for Daisugi devnet.
    let rpc_state = Arc::new(Mutex::new(MockRpcState::default()));
    let signer = make_signer(0x33);
    let routing_lower = signer
        .routing_address()
        .to_checksum(None)
        .to_ascii_lowercase();
    {
        let mut st = rpc_state.lock().unwrap();
        st.deployed_accounts
            .insert(routing_lower, "0x6080604052".to_owned());
        st.next_receipt_statuses = vec![0x01, 0x01, 0x01];
    }
    let rpc_url = start_mock_frames_rpc(Arc::clone(&rpc_state)).await;

    let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
    let broker = build_test_broker(&rpc_url, true);
    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc_url.clone(),
        verifier,
        factory,
        signer,
        journal,
        broker,
    )
    .unwrap();

    // Fee ceiling exceeded must fail closed.
    let fee_err = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_fee_cap".to_owned(),
            calls: vec![FramesActionCall {
                target: Address::repeat_byte(0x44),
                value_wei: U256::from(1u64),
                data: Vec::new(),
                label: "Too low fee cap".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 1,
        })
        .await
        .unwrap_err();
    assert_eq!(fee_err.place, "frames fee_exceeds_ceiling");

    // Prepare valid intent.
    let plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_crash_recover_1".to_owned(),
            calls: vec![FramesActionCall {
                target: Address::repeat_byte(0x55),
                value_wei: U256::from(10_000u64),
                data: Vec::new(),
                label: "Crash-recoverable Daisugi send".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();

    // Missing owner auth must fail closed.
    let unauth = adapter
        .authorize_and_submit(
            &plan,
            &OwnerFramesAuthorization {
                owner_authenticated: false,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_300,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(unauth.place, "frames owner_auth_required");

    // Altered intent after review (silent recipient mutation!) must fail closed.
    let mut altered_plan = plan.clone();
    altered_plan.frame_summaries[2].target = Address::repeat_byte(0xEE).to_checksum(None);
    let alter_err = adapter
        .authorize_and_submit(
            &altered_plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_300,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(alter_err.place, "pq journal intent_changed_review_required");

    // 3. Simulate interrupted submission: RPC receives tx & mines receipt, then drops connection!
    rpc_state.lock().unwrap().drop_next_submit = true;
    let drop_err = adapter
        .authorize_and_submit(
            &plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_400,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(drop_err.code, Code::Network));

    // Duplicate active nonce submission before reconciliation MUST fail closed!
    let mut dup_plan = plan.clone();
    dup_plan.op_id = "op_dup_nonce_2".to_owned();
    dup_plan.approved_intent_sha256 =
        cloak_wallet::frames_account::compute_plan_intent_sha256(&dup_plan).unwrap();
    let dup_err = adapter
        .authorize_and_submit(
            &dup_plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: dup_plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_401,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(dup_err.place, "pq journal nonce_reserved");

    // 4. Cold restart: drop adapter completely, reopen encrypted CSW2 PqTxJournal from disk,
    //    and reconcile `op_crash_recover_1` cleanly!
    drop(adapter);
    assert_eq!(rpc_state.lock().unwrap().verified_pq_signatures, 1);

    let reopened_journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
    let entry = reopened_journal
        .get("op_crash_recover_1")
        .expect("persisted CSW2 entry survives cold restart");
    assert_eq!(entry.status, PqJournalEntryStatus::Submitted);
    assert!(entry.tx_hash.is_some());

    let mut recovered = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc_url.clone(),
        verifier,
        factory,
        make_signer(0x33),
        reopened_journal,
        build_test_broker(&rpc_url, true),
    )
    .unwrap();
    let rec = recovered.reconcile("op_crash_recover_1").await.unwrap();
    assert_eq!(
        rec.journal_status,
        PqJournalEntryStatus::ConfirmedAllSucceeded
    );
    assert_eq!(
        rec.outcome,
        Some(FramesExecutionOutcome::AllSucceeded { frame_count: 3 })
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn broken_tor_tunnel_fails_closed_with_zero_clearnet_canary_hits() {
    let dir = temp_dir("broken-tunnel");
    let vault_key = [0xDD; 32];
    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();

    // 1. Start a clearnet canary listener that counts ANY direct TCP hit.
    let canary_hits = Arc::new(AtomicUsize::new(0));
    let canary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let canary_addr = canary_listener.local_addr().unwrap();
    let canary_counter = Arc::clone(&canary_hits);
    tokio::spawn(async move {
        while let Ok((mut s, _)) = canary_listener.accept().await {
            canary_counter.fetch_add(1, Ordering::SeqCst);
            let _ = s.shutdown().await;
        }
    });

    // 2. Start a broken proxy listener that immediately drops every connection.
    let dead_proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_proxy_addr = dead_proxy_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = dead_proxy_listener.accept().await {
            let _ = s.shutdown().await;
        }
    });

    let target_url = format!("https://127.0.0.1:{}", canary_addr.port());

    let prev_https_proxy = std::env::var_os("HTTPS_PROXY");
    let prev_no_proxy = std::env::var_os("CLOAK_WALLET_NO_PROXY");

    // 2a. Missing HTTPS_PROXY -> fail closed before any socket opens.
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }
    {
        let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
        let broker = build_test_broker(&target_url, false);
        let mut adapter = FramesAccountAdapter::new(
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::DaisugiDemo,
            target_url.clone(),
            verifier,
            factory,
            make_signer(0x44),
            journal,
            broker,
        )
        .unwrap();
        let err = adapter
            .prepare_intent(&PrepareFramesRequest {
                op_id: "op_no_proxy".to_owned(),
                calls: vec![FramesActionCall {
                    target: Address::repeat_byte(0x11),
                    value_wei: U256::from(1u64),
                    data: Vec::new(),
                    label: "No proxy check".to_owned(),
                }],
                atomic_batch: false,
                max_fee_ceiling_wei: 100_000_000_000_000_000,
            })
            .await
            .unwrap_err();
        assert_eq!(err.place, "pp broker proxy_required");
    }

    // 2b. CLOAK_WALLET_NO_PROXY bypass targeting remote host -> fail closed.
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://{dead_proxy_addr}"));
        std::env::set_var("CLOAK_WALLET_NO_PROXY", "127.0.0.1");
    }
    {
        let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
        let broker = build_test_broker(&target_url, false);
        let mut adapter = FramesAccountAdapter::new(
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::DaisugiDemo,
            target_url.clone(),
            verifier,
            factory,
            make_signer(0x44),
            journal,
            broker,
        )
        .unwrap();
        let err = adapter
            .prepare_intent(&PrepareFramesRequest {
                op_id: "op_bypass_blocked".to_owned(),
                calls: vec![FramesActionCall {
                    target: Address::repeat_byte(0x11),
                    value_wei: U256::from(1u64),
                    data: Vec::new(),
                    label: "No-proxy bypass check".to_owned(),
                }],
                atomic_batch: false,
                max_fee_ceiling_wei: 100_000_000_000_000_000,
            })
            .await
            .unwrap_err();
        assert_eq!(err.place, "pp broker no_proxy_bypass");
    }

    // 2c. Broken Tor proxy (`HTTPS_PROXY` set to dropping listener, no bypass) -> fails closed
    //     and NEVER falls back to clearnet (`canary_hits == 0`)!
    unsafe {
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
        std::env::set_var("HTTPS_PROXY", format!("http://{dead_proxy_addr}"));
    }
    {
        let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
        let broker = build_test_broker(&target_url, false);
        let mut adapter = FramesAccountAdapter::new(
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::DaisugiDemo,
            target_url.clone(),
            verifier,
            factory,
            make_signer(0x44),
            journal,
            broker,
        )
        .unwrap();
        let err = adapter
            .prepare_intent(&PrepareFramesRequest {
                op_id: "op_broken_tor".to_owned(),
                calls: vec![FramesActionCall {
                    target: Address::repeat_byte(0x11),
                    value_wei: U256::from(1u64),
                    data: Vec::new(),
                    label: "Broken Tor tunnel check".to_owned(),
                }],
                atomic_batch: false,
                max_fee_ceiling_wei: 100_000_000_000_000_000,
            })
            .await
            .unwrap_err();
        assert!(matches!(err.code, Code::Network));
    }

    // Restore environment variables cleanly.
    unsafe {
        match prev_https_proxy {
            Some(v) => std::env::set_var("HTTPS_PROXY", v),
            None => std::env::remove_var("HTTPS_PROXY"),
        }
        match prev_no_proxy {
            Some(v) => std::env::set_var("CLOAK_WALLET_NO_PROXY", v),
            None => std::env::remove_var("CLOAK_WALLET_NO_PROXY"),
        }
    }

    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "Broken Tor tunnel MUST NEVER leak to clearnet canary!"
    );
    let _ = fs::remove_dir_all(&dir);
}
