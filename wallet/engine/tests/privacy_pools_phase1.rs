//! Privacy Pools v2 Phase 1 Sepolia Lifecycle & Failure-Mode Integration Suite.

mod support;

use std::{
    collections::BTreeSet,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use alloy::{
    primitives::{U256, keccak256},
    signers::local::PrivateKeySigner,
};
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CapabilitiesSyncRequest, CeremonyTier, CustodyAuthorizationModel,
        HostAuthorization, PrepareOperationRequest, PrivacyPoolsBackend, PrivacyPoolsBroker,
        PrivacyPoolsOpKind, VaultBackupRequest, VerifiedArtifactCache, base64_decode,
        base64_encode, frozen_chain_manifests, pinned_circuit_artifacts,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteStatus, PrivacyPoolsVaultStore, SandboxedBackendConfig,
        SandboxedPrivacyPoolsBackend,
    },
    protocol::{Code, Failure},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{
    EnvGuard, SEPOLIA_PUBLIC_RPC, allow_all_pp_roles, broker_rpc, default_pp_cache_dir,
    find_node_bin, read_http_request, sign_pp_derivation, spawn_connect_proxy, temp_dir,
    worker_script_path, write_http_json,
};

fn compute_poseidon_lean_imt_root(node_bin: &Path, leaves: &[&str]) -> String {
    let node_modules = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/node_modules")
        .canonicalize()
        .unwrap();
    let leaves_json = serde_json::to_string(leaves).unwrap();
    let script = format!(
        "const sdk = require('@0xbow/privacy-pools-v2-sdk');(async()=>{{const h=new sdk.PoseidonHashService();await h.initialize();const m=new sdk.MerkleService({{hashService:h}});const t=m.generateTree({leaves_json}.map(l=>sdk.bigintToHex(BigInt(l))));process.stdout.write(BigInt(t.root).toString());}})();"
    );
    let out = std::process::Command::new(node_bin)
        .env("NODE_PATH", node_modules)
        .arg("-e")
        .arg(script)
        .output()
        .expect("compute poseidon root");
    assert!(out.status.success(), "poseidon helper failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn compute_poseidon_label_hash(node_bin: &Path, label: &str) -> String {
    let node_modules = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/node_modules")
        .canonicalize()
        .unwrap();
    let script = format!(
        "const sdk = require('@0xbow/privacy-pools-v2-sdk');(async()=>{{const h=new sdk.PoseidonHashService();await h.initialize();const n=new sdk.NoteComputationService({{hashService:h,cryptoService:new sdk.CryptoService()}});const lh=n.computeLabelHash(sdk.bigintToHex(BigInt({label:?})));process.stdout.write(BigInt(lh).toString());}})();"
    );
    let out = std::process::Command::new(node_bin)
        .env("NODE_PATH", node_modules)
        .arg("-e")
        .arg(script)
        .output()
        .expect("compute poseidon label hash");
    assert!(out.status.success(), "label hash helper failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

struct EmulatorState {
    verifier_bytecode_hex: String,
    finalized_block_hex: Option<String>,
    asp_leaves: Vec<String>,
    asp_root_decimal: String,
    relayer_relay_addr: String,
    relayer_outage: bool,
    relayer_timeout_mode: Option<bool>,
    spent_nullifiers: BTreeSet<String>,
    rpc_send_count: usize,
    relay_submit_count: usize,
}

fn spawn_sepolia_emulator(state: Arc<Mutex<EmulatorState>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let st = Arc::clone(&state);
            let (ep, pv, rel_eoa) = (sepolia.entrypoint.to_owned(), sepolia.pool_vault.to_owned(), sepolia.relayer_signer_eoa.to_owned());
            std::thread::spawn(move || {
                let mut stream = incoming;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let Some((head, body)) = read_http_request(&mut stream) else { return };
                let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
                let (status, resp_body) = if path == "/rpc" {
                    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let mut g = st.lock().unwrap();
                    let result = match req["method"].as_str().unwrap_or("") {
                        "eth_blockNumber" => json!("0xb2f400"),
                        "eth_getBlockByNumber" => g.finalized_block_hex.as_ref().map_or(Value::Null, |h| json!({"number": h})),
                        "eth_getCode" => json!(g.verifier_bytecode_hex),
                        "eth_call" => {
                            let data = req["params"][0]["data"].as_str().unwrap_or("");
                            if data.len() == 10 {
                                json!(format!("0x{:064x}", U256::from_str_radix(&g.asp_root_decimal, 10).unwrap_or(U256::ZERO)))
                            } else if data.len() >= 74 {
                                let nf = U256::from_str_radix(&data[10..74], 16).unwrap_or(U256::ZERO).to_string();
                                json!(format!("0x{:064x}", u8::from(g.spent_nullifiers.contains(&nf))))
                            } else {
                                json!("0x0")
                            }
                        }
                        "eth_sendRawTransaction" => {
                            g.rpc_send_count += 1;
                            json!(format!("0x{:064x}", 0xde00_0000u64 + g.rpc_send_count as u64))
                        }
                        _ => Value::Null,
                    };
                    ("200 OK", json!({"jsonrpc": "2.0", "id": req["id"], "result": result}).to_string())
                } else if path.starts_with("/association-set/leaves") {
                    ("200 OK", json!({"leaves": st.lock().unwrap().asp_leaves}).to_string())
                } else if path == "/v1/details" {
                    let g = st.lock().unwrap();
                    ("200 OK", json!({
                        "version": "1.0.0",
                        "chains": [{
                            "id": 11155111, "name": "sepolia", "type": "evm",
                            "contracts": {"entrypoint": ep, "poolVault": pv, "relay": g.relayer_relay_addr},
                            "swapsSupported": false, "relayerAddress": rel_eoa,
                            "assets": [
                                {"address": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", "ticker": "ETH", "fixedFeeAmount": "21000"},
                                {"address": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", "ticker": "USDC", "fixedFeeAmount": "21000"}
                            ]
                        }]
                    }).to_string())
                } else if path == "/v1/quote" {
                    let g = st.lock().unwrap();
                    if g.relayer_outage {
                        ("503 Service Unavailable", r#"{"error":"relayer unavailable"}"#.into())
                    } else {
                        ("200 OK", json!({"feeRaw": "21000", "processor": g.relayer_relay_addr}).to_string())
                    }
                } else if path == "/v1/relay" {
                    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let mut g = st.lock().unwrap();
                    g.relay_submit_count += 1;
                    let mark_spent = |g: &mut EmulatorState| {
                        if let Some(nfs) = req["nullifiers"].as_array() {
                            g.spent_nullifiers.extend(nfs.iter().filter_map(|v| v.as_str().map(str::to_owned)));
                        }
                    };
                    if let Some(mark_before_drop) = g.relayer_timeout_mode {
                        if mark_before_drop {
                            mark_spent(&mut g);
                        }
                        drop(stream);
                        return;
                    }
                    mark_spent(&mut g);
                    ("200 OK", json!({"txHash": format!("0x{:064x}", 0xaa00_0000u64 + g.relay_submit_count as u64)}).to_string())
                } else {
                    ("404 Not Found", "{}".into())
                };
                write_http_json(&mut stream, status, &resp_body);
            });
        }
    });
    port
}

async fn fetch_live_sepolia_verifier_bytecode(proxy_port: u16) -> String {
    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let _env = EnvGuard::with_proxy(proxy_port);
    let mut broker = support::build_rpc_broker(SEPOLIA_PUBLIC_RPC, false, 20);
    let code = broker_rpc(&mut broker, SEPOLIA_PUBLIC_RPC, "fetch-verifier-code", "eth_getCode", json!([sepolia.deposit_verifier, "latest"]))
        .await
        .as_str()
        .unwrap()
        .to_owned();
    assert!(code.starts_with("0x") && code.len() > 200);
    assert_eq!(format!("0x{}", hex::encode(keccak256(hex::decode(code.trim_start_matches("0x")).unwrap()))), sepolia.deposit_verifier_codehash);
    code
}

fn prep_req(op_id: &str, kind: PrivacyPoolsOpKind, amount: &str, recipient: Option<&str>, prewarmed: bool) -> PrepareOperationRequest {
    PrepareOperationRequest {
        op_id: op_id.into(),
        chain_id: 11_155_111,
        kind,
        asset_symbol: "USDC".into(),
        amount_decimal: amount.into(),
        recipient: recipient.map(str::to_owned),
        artifacts_prewarmed: prewarmed,
        state_synced: true,
    }
}

fn sync_req(op_id: &str) -> CapabilitiesSyncRequest {
    CapabilitiesSyncRequest { chain_id: 11_155_111, op_id: op_id.into(), from_block: None }
}

async fn auth_for(backend: &mut SandboxedPrivacyPoolsBackend, plan: &cloak_wallet::privacy_pools::PreparedOperationPlan) -> Result<cloak_wallet::privacy_pools::AuthorizedOperation, Failure> {
    backend.authorize(plan, &HostAuthorization {
        op_id: plan.op_id.clone(),
        approved_plan_sha256: plan.plan_sha256.clone(),
        owner_authenticated: true,
        custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
    }).await
}

fn make_emu_backend(base_url: &str, dir: &Path, log_name: &str, key: &[u8; 32], quote_ttl: i64, node: &Path, script: &Path) -> SandboxedPrivacyPoolsBackend {
    let mut policy = BrokerPolicy::new(Duration::from_secs(10));
    policy.allow_loopback_http_for_tests = true;
    allow_all_pp_roles(&mut policy, base_url);
    SandboxedPrivacyPoolsBackend::new(
        SandboxedBackendConfig {
            chain_id: 11_155_111,
            rpc_url: format!("{base_url}/rpc"),
            asp_base_url: base_url.into(),
            relayer_base_url: base_url.into(),
            node_bin: node.to_path_buf(),
            worker_script: script.to_path_buf(),
            stderr_log: dir.join(log_name),
            require_finalized_block: true,
            quote_ttl_seconds: quote_ttl,
        },
        PrivacyPoolsBroker::new(policy),
        VerifiedArtifactCache::new(dir.join("cache"), vec![]).unwrap(),
        PrivacyPoolsVaultStore::new(&dir.join("vault"), 11_155_111, key).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn phase1_priority1_live_sepolia_groth16_deposit_proof_asp_and_relayer() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);

    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let mut policy = BrokerPolicy::new(Duration::from_secs(60));
    policy.allow_url(BrokerRole::PpRpc, SEPOLIA_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpAsp, sepolia.asp_base_url).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url).unwrap();
    policy.allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud").unwrap();

    let work_dir = temp_dir("ppv2-phase1-live-sepolia");
    let cache = VerifiedArtifactCache::new(default_pp_cache_dir("ppv2-phase1-artifacts"), vec!["https://gateway.pinata.cloud/ipfs".into()]).unwrap();
    let mut backend = SandboxedPrivacyPoolsBackend::new(
        SandboxedBackendConfig {
            chain_id: 11_155_111, rpc_url: SEPOLIA_PUBLIC_RPC.into(),
            asp_base_url: sepolia.asp_base_url.into(), relayer_base_url: sepolia.relayer_base_url.into(),
            node_bin: node, worker_script: script, stderr_log: work_dir.join("worker.stderr.log"),
            require_finalized_block: true, quote_ttl_seconds: 120,
        },
        PrivacyPoolsBroker::new(policy),
        cache,
        PrivacyPoolsVaultStore::new(&work_dir.join("vault"), 11_155_111, &[0x11u8; 32]).unwrap(),
    ).unwrap();

    let sync = backend.capabilities_and_sync(&sync_req("live-sepolia-sync")).await.unwrap();
    assert_eq!(sync.chain_id, 11_155_111);
    assert!(sync.synced_block > 10_994_884 && sync.asp_root_verified_on_chain && sync.bulk_sync_only && !sync.on_chain_asp_root.is_empty());

    let cached = backend.prewarm_circuit("deposit", "live-sepolia-prewarm").await.unwrap();
    assert_eq!(cached.ceremony_tier, CeremonyTier::SepoliaStaging);
    assert_eq!(std::fs::metadata(&cached.proving_key_path).unwrap().permissions().mode() & 0o777, 0o400);

    let witness = json!({
        "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "value": "0xde0b6b3a7640000",
        "context": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "depositSecret": "0x00fedcba9876543210fedcba9876543210fedcba9876543210fedcba98765432",
    });
    let proof_out = backend.prove_deposit_from_cache(witness, true, "live-sepolia-prove-deposit").await.unwrap();
    assert_eq!((&proof_out["localVerified"], &proof_out["onChainVerified"]), (&json!(true), &json!(true)));

    let tamper_dir = temp_dir("ppv2-phase1-tampered-cache");
    let tamper_cache = VerifiedArtifactCache::new(tamper_dir.clone(), vec![]).unwrap();
    let pin = pinned_circuit_artifacts(CeremonyTier::SepoliaStaging).iter().find(|p| p.circuit == "deposit").unwrap();
    let bad_dir = tamper_dir.join(CeremonyTier::SepoliaStaging.as_dir_name()).join("deposit");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("deposit.wasm"), b"CORRUPTED-CACHE-BYTES").unwrap();
    let mut dummy_broker = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(2)));
    assert_eq!(tamper_cache.ensure_circuit(CeremonyTier::SepoliaStaging, "deposit", "tamper-check", &mut dummy_broker).await.unwrap_err().place, "pp artifact cache_tampered");
    assert_ne!(hex::encode(Sha256::digest(b"CORRUPTED-CACHE-BYTES")), pin.wasm_sha256);
    assert!(proxy_auths.lock().unwrap().len() >= 4);

    let _ = std::fs::remove_dir_all(work_dir);
    let _ = std::fs::remove_dir_all(tamper_dir);
}

#[tokio::test]
async fn phase1_sepolia_full_lifecycle_asp_pending_transfer_withdraw_restore_ragequit() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let (proxy_port, _) = spawn_connect_proxy();
    let live_verifier_bytecode = fetch_live_sepolia_verifier_bytecode(proxy_port).await;
    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();

    let emu_state = Arc::new(Mutex::new(EmulatorState {
        verifier_bytecode_hex: live_verifier_bytecode,
        finalized_block_hex: Some("0xb2f3f0".into()),
        asp_leaves: vec!["111".into(), "222".into()],
        asp_root_decimal: compute_poseidon_lean_imt_root(&node, &["111", "222"]),
        relayer_relay_addr: sepolia.privacy_pool_relay.into(),
        relayer_outage: false, relayer_timeout_mode: None,
        spent_nullifiers: BTreeSet::new(), rpc_send_count: 0, relay_submit_count: 0,
    }));
    let base_url = format!("http://127.0.0.1:{}", spawn_sepolia_emulator(Arc::clone(&emu_state)));
    let work_dir = temp_dir("ppv2-phase1-lifecycle");
    let mut backend = make_emu_backend(&base_url, &work_dir, "worker-1.stderr.log", &[0x22u8; 32], 120, &node, &script);
    backend.set_clock_override(Some(1_765_000_000));

    let signer: PrivateKeySigner = "0x22334455667788990011aabbccddeeff22334455667788990011aabbccddeeff".parse().unwrap();
    let (sig_hex, signer_addr, addr_hash_hex) = sign_pp_derivation(&signer);
    backend.unlock_account(&sig_hex, &signer_addr, &addr_hash_hex, "0x0").await.unwrap();

    assert!(backend.capabilities_and_sync(&sync_req("sync-1")).await.unwrap().asp_root_verified_on_chain);
    assert_eq!(backend.balances_for_asset("USDC"), (0, 0));

    // Deposit 100 USDC -> AspScreeningPending; early spend fails closed.
    let dep_plan = backend.prepare(&prep_req("dep-100", PrivacyPoolsOpKind::Deposit, "100", None, true)).await.unwrap();
    assert!(dep_plan.privacy_impact_summary.contains("ASP Screening Pending"));
    let dep_auth = auth_for(&mut backend, &dep_plan).await.unwrap();
    let dep_sub = backend.prove_and_submit(&dep_auth).await.unwrap();
    assert_eq!(dep_sub.status, "asp_screening_pending");
    assert!(dep_sub.persisted_recovery_row);
    assert_eq!(backend.balances_for_asset("USDC"), (0, 100_000_000));
    assert_eq!(backend.prepare(&prep_req("xfer-too-early", PrivacyPoolsOpKind::PrivateTransfer, "40", Some("0x000000000000000000000000000000000000beef"), true)).await.unwrap_err().place, "pp note asp_pending");

    // ASP approves note label (ASP leaves are Poseidon(label) = computeLabelHash(label)).
    let note_label = backend.vault_state().notes[0].label.clone();
    let note_label_hash = compute_poseidon_label_hash(&node, &note_label);
    {
        let mut g = emu_state.lock().unwrap();
        g.asp_leaves.push(note_label_hash);
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    backend.capabilities_and_sync(&sync_req("sync-approved")).await.unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (100_000_000, 0));
    assert_eq!(backend.vault_state().notes[0].status, PrivacyPoolsNoteStatus::AspApprovedSpendable);

    // Private transfer 40 USDC -> 59.979 USDC remaining; withdraw without fee headroom fails; withdraw 59.958 succeeds.
    let xfer_plan = backend.prepare(&prep_req("xfer-40", PrivacyPoolsOpKind::PrivateTransfer, "40", Some("0x000000000000000000000000000000000000beef"), true)).await.unwrap();
    let xfer_auth = auth_for(&mut backend, &xfer_plan).await.unwrap();
    assert_eq!(backend.prove_and_submit(&xfer_auth).await.unwrap().status, "submitted");
    assert_eq!(backend.balances_for_asset("USDC"), (59_979_000, 0));

    assert_eq!(backend.prepare(&prep_req("wd-over-fee", PrivacyPoolsOpKind::RelayedWithdraw, "59.979", Some("0x000000000000000000000000000000000000cafe"), true)).await.unwrap_err().place, "pp insufficient_balance");

    let wd_plan = backend.prepare(&prep_req("wd-59-958", PrivacyPoolsOpKind::RelayedWithdraw, "59.958", Some("0x000000000000000000000000000000000000cafe"), true)).await.unwrap();
    let wd_auth = auth_for(&mut backend, &wd_plan).await.unwrap();
    assert_eq!(backend.prove_and_submit(&wd_auth).await.unwrap().status, "submitted");
    assert_eq!(backend.balances_for_asset("USDC"), (0, 0));

    // Deposit 25 USDC -> CSW2 export + tamper check + cold restore + explicit Ragequit.
    let dep2_plan = backend.prepare(&prep_req("dep-25", PrivacyPoolsOpKind::Deposit, "25", None, true)).await.unwrap();
    let dep2_auth = auth_for(&mut backend, &dep2_plan).await.unwrap();
    backend.prove_and_submit(&dep2_auth).await.unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (0, 25_000_000));

    let (storage_ok, perms, opaque_ok) = backend.vault_store().audit_storage();
    assert!(storage_ok && perms == "0600" && opaque_ok);
    let blob_b64 = backend.export_and_restore(&VaultBackupRequest { mode: "export".into(), encrypted_csw2_blob_base64: None }).await.unwrap().encrypted_csw2_blob_base64.unwrap();
    drop(backend);

    let restore_dir = temp_dir("ppv2-phase1-cold-restore");
    let mut backend2 = make_emu_backend(&base_url, &restore_dir, "worker-2.stderr.log", &[0x22u8; 32], 120, &node, &script);
    backend2.set_clock_override(Some(1_765_000_050));

    let mut bad_bytes = base64_decode(&blob_b64).unwrap();
    *bad_bytes.last_mut().unwrap() ^= 0xff;
    assert!(matches!(backend2.export_and_restore(&VaultBackupRequest { mode: "restore".into(), encrypted_csw2_blob_base64: Some(base64_encode(&bad_bytes)) }).await.unwrap_err().code, Code::StateUnreadable));

    assert_eq!(backend2.export_and_restore(&VaultBackupRequest { mode: "restore".into(), encrypted_csw2_blob_base64: Some(blob_b64) }).await.unwrap().restored_note_count, 3);
    assert_eq!(backend2.balances_for_asset("USDC"), (0, 25_000_000));

    let rq_plan = backend2.prepare(&prep_req("ragequit-25", PrivacyPoolsOpKind::RagequitPublicExit, "25", None, true)).await.unwrap();
    assert!(rq_plan.privacy_impact_summary.contains("PUBLIC EXIT WARNING"));
    let rq_auth = auth_for(&mut backend2, &rq_plan).await.unwrap();
    assert_eq!(backend2.prove_and_submit(&rq_auth).await.unwrap().status, "ragequit_public_exit_submitted");
    assert_eq!(backend2.balances_for_asset("USDC"), (0, 0));

    let sig_body = sig_hex.trim_start_matches("0x");
    for p in [work_dir.join("worker-1.stderr.log"), restore_dir.join("worker-2.stderr.log")] {
        assert!(!std::fs::read_to_string(p).unwrap_or_default().contains(sig_body));
    }
    let _ = std::fs::remove_dir_all(work_dir);
    let _ = std::fs::remove_dir_all(restore_dir);
}

#[tokio::test]
async fn phase1_mandatory_failure_modes_quote_expiry_asp_drift_timeout_crash_outage() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let (proxy_port, _) = spawn_connect_proxy();
    let live_verifier_bytecode = fetch_live_sepolia_verifier_bytecode(proxy_port).await;
    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();

    let emu_state = Arc::new(Mutex::new(EmulatorState {
        verifier_bytecode_hex: live_verifier_bytecode.clone(),
        finalized_block_hex: Some("0xb2f3f0".into()),
        asp_leaves: vec!["500".into(), "501".into()],
        asp_root_decimal: compute_poseidon_lean_imt_root(&node, &["500", "501"]),
        relayer_relay_addr: sepolia.privacy_pool_relay.into(),
        relayer_outage: false, relayer_timeout_mode: None,
        spent_nullifiers: BTreeSet::new(), rpc_send_count: 0, relay_submit_count: 0,
    }));
    let base_url = format!("http://127.0.0.1:{}", spawn_sepolia_emulator(Arc::clone(&emu_state)));
    let work_dir = temp_dir("ppv2-phase1-failure-modes");
    let mut backend = make_emu_backend(&base_url, &work_dir, "worker.stderr.log", &[0x33u8; 32], 30, &node, &script);
    backend.set_clock_override(Some(1_765_100_000));

    let signer: PrivateKeySigner = "0x33445566778899001122aabbccddeeff33445566778899001122aabbccddeeff".parse().unwrap();
    let (sig_hex, signer_addr, addr_hash_hex) = sign_pp_derivation(&signer);
    backend.unlock_account(&sig_hex, &signer_addr, &addr_hash_hex, "0x0").await.unwrap();

    // Failure Modes A/B/C: verifier codehash mismatch, RPC finality unavailable, relayer processor mismatch.
    emu_state.lock().unwrap().verifier_bytecode_hex = "0x6000".into();
    assert_eq!(backend.capabilities_and_sync(&sync_req("sync-bad-verifier")).await.unwrap_err().place, "pp verifier codehash_mismatch");
    emu_state.lock().unwrap().verifier_bytecode_hex = live_verifier_bytecode;

    emu_state.lock().unwrap().finalized_block_hex = None;
    assert_eq!(backend.capabilities_and_sync(&sync_req("sync-no-finality")).await.unwrap_err().place, "pp rpc finality_unavailable");
    emu_state.lock().unwrap().finalized_block_hex = Some("0xb2f3f0".into());

    emu_state.lock().unwrap().relayer_relay_addr = "0x000000000000000000000000000000000000dead".into();
    assert_eq!(backend.capabilities_and_sync(&sync_req("sync-bad-relayer")).await.unwrap_err().place, "pp relayer processor_mismatch");
    emu_state.lock().unwrap().relayer_relay_addr = sepolia.privacy_pool_relay.into();

    backend.capabilities_and_sync(&sync_req("sync-clean")).await.unwrap();

    // Failure Mode D: un-prewarmed prepare refused.
    assert_eq!(backend.prepare(&prep_req("dep-unwarm", PrivacyPoolsOpKind::Deposit, "49.9", None, false)).await.unwrap_err().place, "pp prepare prewarm_required");

    // Seed two 50 USDC approved notes.
    for op_id in ["dep-a", "dep-b"] {
        let p = backend.prepare(&prep_req(op_id, PrivacyPoolsOpKind::Deposit, "50", None, true)).await.unwrap();
        let a = auth_for(&mut backend, &p).await.unwrap();
        backend.prove_and_submit(&a).await.unwrap();
    }
    {
        let label_hashes: Vec<String> = backend
            .vault_state()
            .notes
            .iter()
            .map(|n| compute_poseidon_label_hash(&node, &n.label))
            .collect();
        let mut g = emu_state.lock().unwrap();
        g.asp_leaves.extend(label_hashes);
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    backend.capabilities_and_sync(&sync_req("sync-approve-ab")).await.unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (100_000_000, 0));

    let cafe = Some("0x000000000000000000000000000000000000cafe");

    // Failure Mode E: relayer outage -> fails closed, zero silent self-relay.
    let rpc_sends_before = emu_state.lock().unwrap().rpc_send_count;
    emu_state.lock().unwrap().relayer_outage = true;
    assert_eq!(backend.prepare(&prep_req("wd-outage", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap_err().place, "pp relayer unavailable");
    assert_eq!(emu_state.lock().unwrap().rpc_send_count, rpc_sends_before);
    emu_state.lock().unwrap().relayer_outage = false;

    // Failure Mode F: quote expires during proving.
    let exp_plan = backend.prepare(&prep_req("wd-expire", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap();
    let exp_auth = auth_for(&mut backend, &exp_plan).await.unwrap();
    backend.set_clock_override(Some(1_765_100_040));
    assert_eq!(backend.prove_and_submit(&exp_auth).await.unwrap_err().place, "pp quote expired_during_proving");

    // Failure Mode G: ASP root drifts mid-preparation.
    let drift_plan = backend.prepare(&prep_req("wd-asp-drift", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap();
    let drift_auth = auth_for(&mut backend, &drift_plan).await.unwrap();
    {
        let mut g = emu_state.lock().unwrap();
        g.asp_leaves.push("999999".into());
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    assert_eq!(backend.prove_and_submit(&drift_auth).await.unwrap_err().place, "pp asp root_changed_mid_prep");
    backend.capabilities_and_sync(&sync_req("sync-post-drift")).await.unwrap();

    // Failure Mode H: relayer timeout AFTER nullifier spent + worker crash -> reconcile blocks retry & recovers change note!
    emu_state.lock().unwrap().relayer_timeout_mode = Some(true);
    let t_plan = backend.prepare(&prep_req("wd-timeout-spent", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap();
    let t_auth = auth_for(&mut backend, &t_plan).await.unwrap();
    assert_eq!(backend.prove_and_submit(&t_auth).await.unwrap_err().place, "pp relayer submit_ambiguous");
    backend.simulate_worker_crash();

    let rec_spent = backend.reconcile("wd-timeout-spent").await.unwrap();
    assert!(rec_spent.on_chain_nullifier_spent && !rec_spent.safe_to_retry && rec_spent.status == "confirmed_on_chain");
    let (spendable_after_crash, _) = backend.balances_for_asset("USDC");
    assert_eq!(spendable_after_crash, 50_079_000);
    backend.unlock_account(&sig_hex, &signer_addr, &addr_hash_hex, "0x0").await.unwrap();

    // Failure Mode I: relayer timeout BEFORE nullifier spent -> reconcile unlocks InFlight note for safe retry!
    emu_state.lock().unwrap().relayer_timeout_mode = Some(false);
    let u_plan = backend.prepare(&prep_req("wd-timeout-unspent", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap();
    let u_auth = auth_for(&mut backend, &u_plan).await.unwrap();
    assert_eq!(backend.prove_and_submit(&u_auth).await.unwrap_err().place, "pp relayer submit_ambiguous");

    let rec_unspent = backend.reconcile("wd-timeout-unspent").await.unwrap();
    assert!(!rec_unspent.on_chain_nullifier_spent && rec_unspent.safe_to_retry && rec_unspent.status == "not_spent_on_chain");
    assert_eq!(backend.balances_for_asset("USDC").0, spendable_after_crash);
    let retry_plan = backend.prepare(&prep_req("wd-timeout-unspent-retry", PrivacyPoolsOpKind::RelayedWithdraw, "49.9", cafe, true)).await.unwrap();
    assert_eq!(retry_plan.op_id, "wd-timeout-unspent-retry");

    let _ = std::fs::remove_dir_all(work_dir);
}
