use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{Router, extract::Json, http::StatusCode, routing::post};
use cloak_core::SecurityProfile;
use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::poidh::{
    PoidhError, PoidhExecuteTxRequest, PoidhMcpContext, PoidhNetwork, PoidhOpStatus,
    PoidhPrepareTxRequest, PoidhRpcPolicy, PoidhTxAction, SIG_CREATE_CLAIM, SIG_JOIN_OPEN_BOUNTY,
    SIG_WITHDRAW, create_poidh_wallet, dispatch_poidh_mcp_tool, encode_create_claim_calldata,
    encode_empty_call, encode_join_open_bounty_calldata, encode_withdraw_calldata,
    execute_prepared_poidh_tx, export_poidh_wallet_entry, function_selector, import_poidh_wallet,
    is_allowed_m3_selector, list_poidh_ops, poidh_mcp_tool_definitions, poidh_wallet_status,
    prepare_poidh_tx, query_poidh_wallet_balance, reconcile_poidh_op,
};
use cloak_core::storage::{FINANCIAL_STATE_REL_PATHS, SecretStore};
use cloak_core::taskmarket::is_blocked_sensitive_path;
use cloak_core::vault::{VaultEntry, WalletKind, WalletRecoveryVault};
use serde_json::{Value, json};

fn pad_u64(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..32].copy_from_slice(&v.to_be_bytes());
    w
}

fn pad_address(addr: &str) -> [u8; 32] {
    let mut w = [0u8; 32];
    let raw = hex::decode(addr.trim_start_matches("0x")).unwrap();
    w[12..32].copy_from_slice(&raw);
    w
}

fn encode_abi_string_tail(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let padded_len = bytes.len().div_ceil(32) * 32;
    let mut out = Vec::with_capacity(32 + padded_len);
    out.extend_from_slice(&pad_u64(bytes.len() as u64));
    out.extend_from_slice(bytes);
    out.resize(32 + padded_len, 0);
    out
}

fn encode_open_bounty_tuple(id: u64, issuer: &str, amount_u64: u64) -> Vec<u8> {
    let name_tail = encode_abi_string_tail("Trailhead Sign");
    let desc_tail = encode_abi_string_tail("Clear daylight photo");
    let name_offset = 8u64 * 32;
    let desc_offset = name_offset + name_tail.len() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(id));
    out.extend_from_slice(&pad_address(issuer));
    out.extend_from_slice(&pad_u64(name_offset));
    out.extend_from_slice(&pad_u64(desc_offset));
    out.extend_from_slice(&pad_u64(amount_u64));
    out.extend_from_slice(&pad_address("0x0000000000000000000000000000000000000000"));
    out.extend_from_slice(&pad_u64(1_760_000_000));
    out.extend_from_slice(&pad_u64(0));
    out.extend_from_slice(&name_tail);
    out.extend_from_slice(&desc_tail);
    out
}

fn encode_participants(addrs: &[&str]) -> Vec<u8> {
    let offset_addrs = 64u64;
    let addrs_block_len = 32 + addrs.len() * 32;
    let offset_amts = offset_addrs + addrs_block_len as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&pad_u64(offset_addrs));
    out.extend_from_slice(&pad_u64(offset_amts));
    out.extend_from_slice(&pad_u64(addrs.len() as u64));
    for a in addrs {
        out.extend_from_slice(&pad_address(a));
    }
    out.extend_from_slice(&pad_u64(addrs.len() as u64));
    for _ in addrs {
        out.extend_from_slice(&pad_u64(1_000_000_000_000_000));
    }
    out
}

#[derive(Clone)]
struct MockRpcState {
    code_hex: String,
    balance_hex: String,
    pending_withdrawal_u64: u64,
    participants: Vec<String>,
    simulate_revert_selector: Option<[u8; 4]>,
    send_http_500: bool,
    receipt_status: Option<String>,
    broadcasted_raw_txs: Vec<String>,
}

impl Default for MockRpcState {
    fn default() -> Self {
        Self {
            code_hex: "0x".to_string(),
            balance_hex: "0xde0b6b3a7640000".to_string(), // 1 ETH
            pending_withdrawal_u64: 250_000_000_000_000_000,
            participants: vec!["0x1111111111111111111111111111111111111111".to_string()],
            simulate_revert_selector: None,
            send_http_500: false,
            receipt_status: Some("0x1".to_string()),
            broadcasted_raw_txs: Vec::new(),
        }
    }
}

#[test]
fn poidh_wallet_create_idempotent_import_refuses_overwrite_and_cloakvault_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let initial = poidh_wallet_status(dir.path());
    assert!(
        !initial.configured && !initial.key_stored_in_vault && initial.wallet_address.is_none()
    );

    let created = create_poidh_wallet(dir.path()).unwrap();
    let addr = created
        .wallet_address
        .clone()
        .expect("created wallet address");
    assert!(created.configured && created.key_stored_in_vault);

    // Idempotent second call keeps the same address and never overwrites wallet.seal.
    let created_again = create_poidh_wallet(dir.path()).unwrap();
    assert_eq!(created_again.wallet_address.as_deref(), Some(addr.as_str()));

    // Refuses replacing an existing POIDH wallet with a different private key.
    let other_key = "0x0000000000000000000000000000000000000000000000000000000000000002";
    let err = import_poidh_wallet(dir.path(), other_key).unwrap_err();
    assert!(matches!(err, PoidhError::Wallet(_)));

    // Sensitive path defense & uninstaller preservation protect data_dir/poidh/wallet.seal & ops.json.
    let seal_path = dir.path().join("poidh/wallet.seal");
    assert!(seal_path.is_file());
    assert!(is_blocked_sensitive_path(dir.path(), &seal_path));
    assert!(is_blocked_sensitive_path(
        dir.path(),
        &dir.path().join("poidh/ops.json")
    ));
    assert!(FINANCIAL_STATE_REL_PATHS.contains(&"poidh/wallet.seal"));
    assert!(FINANCIAL_STATE_REL_PATHS.contains(&"poidh/ops.json"));

    // WalletKind::Poidh accepts Ethereum (1), Base (8453), Arbitrum (42161) only.
    assert!(WalletKind::Poidh.accepts_chain_id(1));
    assert!(WalletKind::Poidh.accepts_chain_id(8453));
    assert!(WalletKind::Poidh.accepts_chain_id(42161));
    assert!(!WalletKind::Poidh.accepts_chain_id(10));

    // Export and restore through EncryptedCredentialStore `.cloakvault` roundtrip.
    let cred_path = dir.path().join("credentials.enc");
    let store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(dir.path())).unwrap();
    let vault_file = dir.path().join("poidh-recovery.cloakvault");
    let pass = "poidh-strong-recovery-passphrase";
    let exported = store
        .export_cloakvault_with_rounds(pass, &vault_file, 100_000)
        .unwrap();
    assert_eq!(exported.entry_count, 1);

    let opened = WalletRecoveryVault::open(&std::fs::read(&vault_file).unwrap(), pass).unwrap();
    assert_eq!(opened.entries.len(), 1);
    assert_eq!(opened.entries[0].kind, WalletKind::Poidh);
    assert_eq!(opened.entries[0].address, addr);

    // Export entry directly and verify idempotent import into same dir and fresh restore into dir2.
    let entry: VaultEntry = export_poidh_wallet_entry(dir.path()).unwrap().unwrap();
    assert_eq!(entry.address, addr);
    assert_eq!(
        import_poidh_wallet(dir.path(), &entry.private_key_hex)
            .unwrap()
            .wallet_address
            .as_deref(),
        Some(addr.as_str())
    );

    let dir2 = tempfile::tempdir().unwrap();
    let mut store2 = EncryptedCredentialStore::open(
        dir2.path().join("credentials.enc"),
        SecretStore::new(dir2.path()),
    )
    .unwrap();
    let imported = store2.import_cloakvault(&vault_file, pass).unwrap();
    assert_eq!(imported.imported_count, 1);
    assert_eq!(
        poidh_wallet_status(dir2.path()).wallet_address.as_deref(),
        Some(addr.as_str())
    );
}

#[test]
fn abi_calldata_selectors_and_allowlist_match_poidh_v3_sol() {
    let sel_claim = function_selector(SIG_CREATE_CLAIM);
    let sel_join = function_selector(SIG_JOIN_OPEN_BOUNTY);
    let sel_withdraw = function_selector(SIG_WITHDRAW);

    assert!(is_allowed_m3_selector(sel_claim));
    assert!(is_allowed_m3_selector(sel_join));
    assert!(is_allowed_m3_selector(sel_withdraw));

    // Non-M3 or arbitrary token selectors must be rejected.
    for blocked_sig in [
        "transfer(address,uint256)",
        "approve(address,uint256)",
        "cancelSoloBounty(uint256)",
        "voteClaim(uint256,bool)",
        "withdrawTo(address)",
    ] {
        assert!(
            !is_allowed_m3_selector(function_selector(blocked_sig)),
            "selector for {blocked_sig} must not be on M3 allowlist"
        );
    }

    let claim_data =
        encode_create_claim_calldata(285, "Sign", "Clear photo", "https://example.org/p.png");
    assert_eq!(&claim_data[..4], &sel_claim);
    assert_eq!(&claim_data[4..36], &pad_u64(285));
    // Dynamic head offsets after 4-byte selector: 4*32 = 128, then +64 ("Sign"), then +64 ("Clear photo").
    assert_eq!(&claim_data[36..68], &pad_u64(128));
    assert_eq!(&claim_data[68..100], &pad_u64(192));
    assert_eq!(&claim_data[100..132], &pad_u64(256));

    let join_data = encode_join_open_bounty_calldata(285);
    assert_eq!(join_data.len(), 36);
    assert_eq!(&join_data[..4], &sel_join);
    assert_eq!(&join_data[4..36], &pad_u64(285));

    let withdraw_data = encode_withdraw_calldata();
    assert_eq!(withdraw_data, sel_withdraw.to_vec());
}

#[tokio::test]
async fn prepare_execute_reconcile_full_lifecycle_and_safety_gates() {
    let issuer = "0x1111111111111111111111111111111111111111";
    let bounty_hex = format!(
        "0x{}",
        hex::encode(encode_open_bounty_tuple(
            285,
            issuer,
            1_000_000_000_000_000_000
        ))
    );
    let zero_word = format!("0x{}", hex::encode(pad_u64(0)));
    let min_contrib = format!("0x{}", hex::encode(pad_u64(10_000_000_000_000)));

    let state = Arc::new(Mutex::new(MockRpcState::default()));
    let state_clone = Arc::clone(&state);
    let rpc_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&rpc_hits);

    let app = Router::new().route(
        "/rpc",
        post(move |Json(reqs): Json<Vec<Value>>| {
            let st = Arc::clone(&state_clone);
            let hits = Arc::clone(&hits_clone);
            let bounty_hex = bounty_hex.clone();
            let zero_word = zero_word.clone();
            let min_contrib = min_contrib.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                let mut guard = st.lock().unwrap();
                if reqs.iter().any(|r| r["method"].as_str() == Some("eth_sendRawTransaction"))
                    && guard.send_http_500
                {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!([])));
                }
                let mut out = Vec::new();
                for req in reqs {
                    let id = req["id"].as_u64().unwrap();
                    let method = req["method"].as_str().unwrap_or("");
                    let entry = match method {
                        "eth_chainId" => json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"}),
                        "eth_getCode" => json!({"jsonrpc": "2.0", "id": id, "result": guard.code_hex}),
                        "eth_getBalance" => json!({"jsonrpc": "2.0", "id": id, "result": guard.balance_hex}),
                        "eth_getTransactionCount" => json!({"jsonrpc": "2.0", "id": id, "result": "0x7"}),
                        "eth_getBlockByNumber" => json!({"jsonrpc": "2.0", "id": id, "result": {"baseFeePerGas": "0x3b9aca00"}}),
                        "eth_maxPriorityFeePerGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"}),
                        "eth_estimateGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0x30d40"}),
                        "eth_sendRawTransaction" => {
                            let raw = req["params"][0].as_str().unwrap_or("").to_string();
                            guard.broadcasted_raw_txs.push(raw);
                            json!({"jsonrpc": "2.0", "id": id, "result": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"})
                        }
                        "eth_getTransactionReceipt" => {
                            if let Some(ref status_hex) = guard.receipt_status {
                                json!({"jsonrpc": "2.0", "id": id, "result": {"status": status_hex, "blockNumber": "0x10"}})
                            } else {
                                json!({"jsonrpc": "2.0", "id": id, "result": Value::Null})
                            }
                        }
                        "eth_getTransactionByHash" => json!({"jsonrpc": "2.0", "id": id, "result": Value::Null}),
                        "eth_call" => {
                            let data = req["params"][0]["data"].as_str().unwrap_or("");
                            let is_write_sim = req["params"][0].get("from").is_some();
                            if is_write_sim {
                                if let Some(sel) = guard.simulate_revert_selector {
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "error": {"code": 3, "message": "execution reverted", "data": format!("0x{}", hex::encode(sel))}
                                    })
                                } else {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x"})
                                }
                            } else if data.starts_with(&encode_empty_call("MIN_CONTRIBUTION()")) {
                                json!({"jsonrpc": "2.0", "id": id, "result": min_contrib})
                            } else if data.starts_with(&format!("0x{}", hex::encode(function_selector("pendingWithdrawals(address)")))) {
                                let pw = format!("0x{}", hex::encode(pad_u64(guard.pending_withdrawal_u64)));
                                json!({"jsonrpc": "2.0", "id": id, "result": pw})
                            } else if data.starts_with(&format!("0x{}", hex::encode(function_selector("bountyCurrentVotingClaim(uint256)")))) {
                                json!({"jsonrpc": "2.0", "id": id, "result": zero_word})
                            } else if data.starts_with(&format!("0x{}", hex::encode(function_selector("getParticipants(uint256)")))) {
                                let refs: Vec<&str> = guard.participants.iter().map(String::as_str).collect();
                                let enc = format!("0x{}", hex::encode(encode_participants(&refs)));
                                json!({"jsonrpc": "2.0", "id": id, "result": enc})
                            } else {
                                json!({"jsonrpc": "2.0", "id": id, "result": bounty_hex})
                            }
                        }
                        _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                    };
                    out.push(entry);
                }
                (StatusCode::OK, Json(Value::Array(out)))
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    let wallet = create_poidh_wallet(data_dir).unwrap();
    let payer = wallet.wallet_address.clone().unwrap();

    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("http://{addr}/rpc")),
        allow_loopback_rpc_for_test: true,
    };

    // 1. Live wallet balance read confirms EOA & pending withdrawals.
    let bal = query_poidh_wallet_balance(PoidhNetwork::Base, &payer, &policy)
        .await
        .unwrap();
    assert!(
        bal.is_eoa
            && bal.has_withdrawable
            && bal.balance_eth == "1 ETH"
            && bal.pending_withdrawal_eth == "0.25 ETH"
    );

    // 2. Disclosure & SSRF checks reject locally BEFORE any RPC call.
    let hits_before = rpc_hits.load(Ordering::SeqCst);
    let private_terms = vec!["ProjectOrion".to_string()];
    let leaky_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateClaim {
            bounty_url: "https://poidh.xyz/base/bounty/1271".into(),
            name: "Proof for ProjectOrion".into(),
            description: "Clean photo".into(),
            proof_url: "https://example.org/proof.png".into(),
        },
        policy: &policy,
        private_terms: &private_terms,
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&leaky_req).await,
        Err(PoidhError::Blocked(_))
    ));

    let ssrf_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateClaim {
            bounty_url: "https://poidh.xyz/base/bounty/1271".into(),
            name: "Proof".into(),
            description: "Clean photo".into(),
            proof_url: "https://127.0.0.1/internal.png".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&ssrf_req).await,
        Err(PoidhError::UnsafeProofUrl(_))
    ));
    assert_eq!(rpc_hits.load(Ordering::SeqCst), hits_before);

    // 3. Contract wallet (non-empty eth_getCode) is rejected.
    state.lock().unwrap().code_hex = "0x60806040".to_string();
    let claim_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::CreateClaim {
            bounty_url: "https://poidh.xyz/base/bounty/1271".into(),
            name: "Trailhead Sign".into(),
            description: "Daylight photo proof".into(),
            proof_url: "https://example.org/proof.png".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&claim_req).await,
        Err(PoidhError::TxRejected(_))
    ));
    state.lock().unwrap().code_hex = "0x".to_string();

    // 4. JoinOpenBounty enforces MIN_CONTRIBUTION and open-bounty participants > 0.
    let low_join = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::JoinOpenBounty {
            bounty_url: "https://poidh.xyz/base/bounty/1271".into(),
            amount_wei: "100".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&low_join).await,
        Err(PoidhError::TxRejected(_))
    ));

    state.lock().unwrap().participants.clear();
    let solo_join = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::JoinOpenBounty {
            bounty_url: "https://poidh.xyz/base/bounty/1271".into(),
            amount_wei: "100000000000000".into(),
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&solo_join).await,
        Err(PoidhError::TxRejected(_))
    ));
    state.lock().unwrap().participants = vec![issuer.to_string()];

    // 5. Simulation revert blocks preparation with decoded error message.
    state.lock().unwrap().simulate_revert_selector = Some(function_selector("IssuerCannotClaim()"));
    let rev_err = prepare_poidh_tx(&claim_req).await.unwrap_err();
    assert!(
        matches!(rev_err, PoidhError::TxRejected(ref m) if m.contains("bounty issuer cannot submit a claim"))
    );
    state.lock().unwrap().simulate_revert_selector = None;

    // 6. Zero withdrawable balance blocks Withdraw preparation.
    state.lock().unwrap().pending_withdrawal_u64 = 0;
    let withdraw_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::Withdraw {
            network: PoidhNetwork::Base,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&withdraw_req).await,
        Err(PoidhError::TxRejected(_))
    ));
    state.lock().unwrap().pending_withdrawal_u64 = 250_000_000_000_000_000;

    // 7. Happy-path Prepare -> Human gate & intent hash mismatch checks -> Execute -> Reconcile.
    let prepared = prepare_poidh_tx(&claim_req).await.unwrap();
    assert_eq!(prepared.status, PoidhOpStatus::Prepared);
    assert!(prepared.reviewed_intent_hash.starts_with("0x"));
    assert_eq!(prepared.nonce, 7);

    // Must fail without humanApproved == true.
    let no_human = PoidhExecuteTxRequest {
        data_dir,
        op_id: &prepared.op_id,
        reviewed_intent_hash: &prepared.reviewed_intent_hash,
        human_approved: false,
        policy: &policy,
    };
    assert!(matches!(
        execute_prepared_poidh_tx(&no_human).await,
        Err(PoidhError::Blocked(_))
    ));

    // Must fail if reviewedIntentHash is tampered.
    let bad_hash = PoidhExecuteTxRequest {
        data_dir,
        op_id: &prepared.op_id,
        reviewed_intent_hash: "0x0000000000000000000000000000000000000000000000000000000000000000",
        human_approved: true,
        policy: &policy,
    };
    assert!(matches!(
        execute_prepared_poidh_tx(&bad_hash).await,
        Err(PoidhError::IntentMismatch(_))
    ));

    // Valid execution broadcasts signed EIP-1559 0x02 tx and records Submitted.
    let ok_exec = PoidhExecuteTxRequest {
        data_dir,
        op_id: &prepared.op_id,
        reviewed_intent_hash: &prepared.reviewed_intent_hash,
        human_approved: true,
        policy: &policy,
    };
    let submitted = execute_prepared_poidh_tx(&ok_exec).await.unwrap();
    assert_eq!(submitted.status, PoidhOpStatus::Submitted);
    assert!(submitted.tx_hash.is_some());
    assert!(state.lock().unwrap().broadcasted_raw_txs[0].starts_with("0x02"));

    // Replay / double-execute on the same op_id must be refused.
    assert!(matches!(
        execute_prepared_poidh_tx(&ok_exec).await,
        Err(PoidhError::TxRejected(_))
    ));

    // Read-only reconciliation transitions Submitted -> Confirmed with block number.
    let confirmed = reconcile_poidh_op(data_dir, &prepared.op_id, &policy)
        .await
        .unwrap();
    assert_eq!(confirmed.status, PoidhOpStatus::Confirmed);
    assert_eq!(confirmed.block_number, Some(16));

    // 8. Transport failure during eth_sendRawTransaction leaves op in Dispatching with pre-committed tx_hash,
    // refuses re-signing, and reconciles cleanly to Reverted when receipt returns 0x0.
    let prep_w = prepare_poidh_tx(&withdraw_req).await.unwrap();
    state.lock().unwrap().send_http_500 = true;
    let exec_w = PoidhExecuteTxRequest {
        data_dir,
        op_id: &prep_w.op_id,
        reviewed_intent_hash: &prep_w.reviewed_intent_hash,
        human_approved: true,
        policy: &policy,
    };
    assert!(matches!(
        execute_prepared_poidh_tx(&exec_w).await,
        Err(PoidhError::RpcUnavailable(_))
    ));

    let listed = list_poidh_ops(data_dir).unwrap();
    let in_flight = listed.iter().find(|o| o.op_id == prep_w.op_id).unwrap();
    assert_eq!(in_flight.status, PoidhOpStatus::Dispatching);
    assert!(in_flight.tx_hash.is_some());

    // Cannot re-sign a Dispatching op!
    assert!(matches!(
        execute_prepared_poidh_tx(&exec_w).await,
        Err(PoidhError::TxRejected(_))
    ));

    state.lock().unwrap().send_http_500 = false;
    state.lock().unwrap().receipt_status = Some("0x0".to_string());
    let reverted = reconcile_poidh_op(data_dir, &prep_w.op_id, &policy)
        .await
        .unwrap();
    assert_eq!(reverted.status, PoidhOpStatus::Reverted);

    // 9. LocalOnly, AnonCloud, and Offline block prepare & balance reads fail-closed.
    for (prof, off) in [
        (SecurityProfile::LocalOnly, false),
        (SecurityProfile::AnonCloud, false),
        (SecurityProfile::PrivateCloud, true),
    ] {
        let mut blocked_pol = policy.clone();
        blocked_pol.profile = prof;
        blocked_pol.offline = off;
        assert!(matches!(
            query_poidh_wallet_balance(PoidhNetwork::Base, &payer, &blocked_pol).await,
            Err(PoidhError::Blocked(_))
        ));
    }

    // 10. MCP surface has 7 read-only + 1 local-only proposal tool (zero signing/broadcasting tools).
    let defs = poidh_mcp_tool_definitions();
    assert_eq!(defs.len(), 8);
    assert!(
        !defs
            .iter()
            .any(|d| d["name"].as_str().unwrap_or("").contains("sign")
                || d["name"].as_str().unwrap_or("").contains("execute")
                || d["name"].as_str().unwrap_or("").contains("submit"))
    );
    let mcp_ctx = PoidhMcpContext {
        data_dir,
        is_remote: false,
        security_profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        private_terms: &[],
        private_corpus: &[],
        app_name: None,
        policy_epoch: 1,
    };
    let status = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &mcp_ctx)
        .await
        .unwrap();
    assert_eq!(status["readOnly"], json!(true));
    assert_eq!(status["canSign"], json!(false));
    assert_eq!(status["canSubmit"], json!(false));

    server.abort();
}

#[tokio::test]
async fn concurrent_reconcile_never_regresses_confirmed_state_and_hostile_fee_overflow_fails_closed()
 {
    let slow_started = Arc::new(tokio::sync::Notify::new());
    let release_slow = Arc::new(tokio::sync::Notify::new());
    let slow_started_srv = Arc::clone(&slow_started);
    let release_slow_srv = Arc::clone(&release_slow);
    let pending_eth = format!("0x{}", hex::encode(pad_u64(250_000_000_000_000_000)));
    let pending_eth_overflow = pending_eth.clone();

    let app = Router::new()
        .route(
            "/rpc",
            post(move |Json(reqs): Json<Vec<Value>>| {
                let pw = pending_eth.clone();
                async move {
                    let out: Vec<Value> = reqs
                        .into_iter()
                        .map(|req| {
                            let id = req["id"].as_u64().unwrap();
                            match req["method"].as_str().unwrap_or("") {
                                "eth_chainId" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"})
                                }
                                "eth_getCode" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x"})
                                }
                                "eth_getBalance" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"})
                                }
                                "eth_getTransactionCount" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x1"})
                                }
                                "eth_getBlockByNumber" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"baseFeePerGas": "0x3b9aca00"}})
                                }
                                "eth_maxPriorityFeePerGas" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"})
                                }
                                "eth_estimateGas" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x30d40"})
                                }
                                "eth_sendRawTransaction" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0xcccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"})
                                }
                                "eth_getTransactionReceipt" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"status": "0x1", "blockNumber": "0x2a"}})
                                }
                                "eth_getTransactionByHash" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": Value::Null})
                                }
                                "eth_call" => {
                                    let is_sim = req["params"][0].get("from").is_some();
                                    json!({"jsonrpc": "2.0", "id": id, "result": if is_sim { "0x" } else { pw.as_str() }})
                                }
                                _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            }
                        })
                        .collect();
                    Json(Value::Array(out))
                }
            }),
        )
        .route(
            "/lagging-rpc",
            post(move |Json(reqs): Json<Vec<Value>>| {
                let started = Arc::clone(&slow_started_srv);
                let release = Arc::clone(&release_slow_srv);
                async move {
                    started.notify_one();
                    release.notified().await;
                    let out: Vec<Value> = reqs
                        .into_iter()
                        .map(|req| {
                            let id = req["id"].as_u64().unwrap();
                            match req["method"].as_str().unwrap_or("") {
                                "eth_chainId" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"})
                                }
                                "eth_getTransactionReceipt" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": Value::Null})
                                }
                                "eth_getTransactionByHash" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"hash": "0xcccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}})
                                }
                                _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            }
                        })
                        .collect();
                    Json(Value::Array(out))
                }
            }),
        )
        .route(
            "/overflow-fee-rpc",
            post(move |Json(reqs): Json<Vec<Value>>| {
                let pw = pending_eth_overflow.clone();
                async move {
                    let out: Vec<Value> = reqs
                        .into_iter()
                        .map(|req| {
                            let id = req["id"].as_u64().unwrap();
                            match req["method"].as_str().unwrap_or("") {
                                "eth_chainId" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"})
                                }
                                "eth_getCode" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x"})
                                }
                                "eth_getBalance" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"})
                                }
                                "eth_getTransactionCount" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0x1"})
                                }
                                "eth_getBlockByNumber" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"baseFeePerGas": "0xffffffffffffffffffffffffffffffff"}})
                                }
                                "eth_maxPriorityFeePerGas" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"})
                                }
                                "eth_call" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": pw})
                                }
                                _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            }
                        })
                        .collect();
                    Json(Value::Array(out))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    create_poidh_wallet(data_dir).unwrap();

    let fast_policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("http://{addr}/rpc")),
        allow_loopback_rpc_for_test: true,
    };

    // Hostile RPC baseFeePerGas = u128::MAX must fail closed with RpcDecode rather than saturating.
    let mut overflow_policy = fast_policy.clone();
    overflow_policy.rpc_url_override = Some(format!("http://{addr}/overflow-fee-rpc"));
    let overflow_req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::Withdraw {
            network: PoidhNetwork::Base,
        },
        policy: &overflow_policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        prepare_poidh_tx(&overflow_req).await,
        Err(PoidhError::RpcDecode(_))
    ));

    // Prepare and broadcast withdraw tx -> Submitted.
    let prep = prepare_poidh_tx(&PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::Withdraw {
            network: PoidhNetwork::Base,
        },
        policy: &fast_policy,
        private_terms: &[],
        private_corpus: &[],
    })
    .await
    .unwrap();
    let submitted = execute_prepared_poidh_tx(&PoidhExecuteTxRequest {
        data_dir,
        op_id: &prep.op_id,
        reviewed_intent_hash: &prep.reviewed_intent_hash,
        human_approved: true,
        policy: &fast_policy,
    })
    .await
    .unwrap();
    assert_eq!(submitted.status, PoidhOpStatus::Submitted);

    // Launch lagging reconcile (will return stale mempool tx after fast reconcile confirms).
    let mut lagging_policy = fast_policy.clone();
    lagging_policy.rpc_url_override = Some(format!("http://{addr}/lagging-rpc"));
    let slow_dir = data_dir.to_path_buf();
    let slow_op_id = prep.op_id.clone();
    let slow_task =
        tokio::spawn(
            async move { reconcile_poidh_op(&slow_dir, &slow_op_id, &lagging_policy).await },
        );
    slow_started.notified().await;

    // Fast reconcile confirms at block 42 (0x2a).
    let confirmed = reconcile_poidh_op(data_dir, &prep.op_id, &fast_policy)
        .await
        .unwrap();
    assert_eq!(confirmed.status, PoidhOpStatus::Confirmed);
    assert_eq!(confirmed.block_number, Some(42));
    let journal_bytes_after_confirm = std::fs::read(data_dir.join("poidh/ops.json")).unwrap();

    // Release lagging reconcile and verify it does NOT regress status or rewrite ops.json!
    release_slow.notify_one();
    let lagging_result = slow_task.await.unwrap().unwrap();
    assert_eq!(lagging_result.status, PoidhOpStatus::Confirmed);
    assert_eq!(lagging_result.block_number, Some(42));
    assert_eq!(
        std::fs::read(data_dir.join("poidh/ops.json")).unwrap(),
        journal_bytes_after_confirm
    );

    server.abort();
}

#[test]
fn poidh_m3_rejects_oversized_files_symlinks_and_private_key_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    let poidh_dir = data_dir.join("poidh");
    std::fs::create_dir_all(&poidh_dir).unwrap();

    // 1. Oversized private key hex input rejected before decoding.
    let huge_key = format!("0x{}", "a".repeat(256));
    assert!(matches!(
        import_poidh_wallet(data_dir, &huge_key),
        Err(PoidhError::Wallet(ref msg)) if msg.contains("maximum length")
    ));

    // 2. Oversized wallet.seal (> 64 KiB) rejected cleanly (poidh_wallet_status reports unconfigured, create refuses overwrite).
    let oversized_seal = vec![b'x'; 70 * 1024];
    std::fs::write(poidh_dir.join("wallet.seal"), &oversized_seal).unwrap();
    assert!(!poidh_wallet_status(data_dir).configured);
    assert!(matches!(
        create_poidh_wallet(data_dir),
        Err(PoidhError::Wallet(_))
    ));
    std::fs::remove_file(poidh_dir.join("wallet.seal")).unwrap();

    // 3. Oversized ops.json (> 4 MiB) rejected cleanly.
    let oversized_ops = vec![b' '; (4 * 1024 * 1024) + 16];
    std::fs::write(poidh_dir.join("ops.json"), &oversized_ops).unwrap();
    assert!(matches!(
        list_poidh_ops(data_dir),
        Err(PoidhError::Journal(ref msg)) if msg.contains("safety limit")
    ));
    std::fs::remove_file(poidh_dir.join("ops.json")).unwrap();

    // 4. Oversized drafts.json (> 1 MiB) rejected cleanly.
    let oversized_drafts = vec![b' '; (1024 * 1024) + 16];
    std::fs::write(poidh_dir.join("drafts.json"), &oversized_drafts).unwrap();
    assert!(matches!(
        cloak_core::poidh::list_poidh_drafts(data_dir),
        Err(PoidhError::Journal(ref msg)) if msg.contains("safety limit")
    ));
    std::fs::remove_file(poidh_dir.join("drafts.json")).unwrap();

    // 5. Symlinked ops.json (existing target and dangling) refused before opening.
    #[cfg(unix)]
    {
        let target = tmp.path().join("external-target.json");
        std::fs::write(&target, b"[]").unwrap();
        std::os::unix::fs::symlink(&target, poidh_dir.join("ops.json")).unwrap();
        assert!(matches!(
            list_poidh_ops(data_dir),
            Err(PoidhError::Journal(ref msg)) if msg.contains("symlink")
        ));
        std::fs::remove_file(poidh_dir.join("ops.json")).unwrap();

        // 6. Dangling symlinks at ops.json, drafts.json, and wallet.seal are rejected rather than treated as missing.
        let missing_target = tmp.path().join("does-not-exist-target");
        std::os::unix::fs::symlink(&missing_target, poidh_dir.join("ops.json")).unwrap();
        assert!(matches!(
            list_poidh_ops(data_dir),
            Err(PoidhError::Journal(ref msg)) if msg.contains("symlink")
        ));
        std::fs::remove_file(poidh_dir.join("ops.json")).unwrap();

        std::os::unix::fs::symlink(&missing_target, poidh_dir.join("drafts.json")).unwrap();
        assert!(matches!(
            cloak_core::poidh::list_poidh_drafts(data_dir),
            Err(PoidhError::Journal(ref msg)) if msg.contains("symlink")
        ));
        std::fs::remove_file(poidh_dir.join("drafts.json")).unwrap();

        std::os::unix::fs::symlink(&missing_target, poidh_dir.join("wallet.seal")).unwrap();
        assert!(!poidh_wallet_status(data_dir).configured);
        assert!(!poidh_wallet_status(data_dir).key_stored_in_vault);
        assert!(matches!(
            create_poidh_wallet(data_dir),
            Err(PoidhError::Wallet(ref msg)) if msg.contains("symlink")
        ));
        assert!(matches!(
            import_poidh_wallet(
                data_dir,
                "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            ),
            Err(PoidhError::Wallet(ref msg)) if msg.contains("symlink")
        ));
        std::fs::remove_file(poidh_dir.join("wallet.seal")).unwrap();

        // 7. Non-regular file (directory) at ops.json is rejected via symlink_metadata before open.
        std::fs::create_dir(poidh_dir.join("ops.json")).unwrap();
        assert!(matches!(
            list_poidh_ops(data_dir),
            Err(PoidhError::Journal(ref msg)) if msg.contains("not a regular file")
        ));
        std::fs::remove_dir(poidh_dir.join("ops.json")).unwrap();
    }

    // 8. Corrupted ops.json & drafts.json quarantine saved data with plain-English error copy.
    std::fs::write(poidh_dir.join("ops.json"), b"{not valid json").unwrap();
    assert!(matches!(
        list_poidh_ops(data_dir),
        Err(PoidhError::Journal(ref msg))
            if msg.contains("stopped to protect your saved data")
                && !msg.to_ascii_lowercase().contains("failing closed")
                && !msg.to_ascii_lowercase().contains("fail-closed")
                && !msg.to_ascii_lowercase().contains("fail closed")
    ));
    let _ = std::fs::remove_file(poidh_dir.join("ops.json"));

    std::fs::write(poidh_dir.join("drafts.json"), b"{not valid json").unwrap();
    assert!(matches!(
        cloak_core::poidh::list_poidh_drafts(data_dir),
        Err(PoidhError::Journal(ref msg))
            if msg.contains("stopped to protect your saved data")
                && !msg.to_ascii_lowercase().contains("failing closed")
                && !msg.to_ascii_lowercase().contains("fail-closed")
                && !msg.to_ascii_lowercase().contains("fail closed")
    ));
}
