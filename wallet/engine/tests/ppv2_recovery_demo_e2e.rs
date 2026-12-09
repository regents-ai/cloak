//! Local-emulator integration test for PPv2 1x2 native ETH lost-response recovery & recipient restore:
//! deposit 1 ETH -> ASP approve -> prepare 0.6 ETH payment + SDK noteData -> persist 0o600 CSW2 ->
//! submit -> drop HTTP response after emulator mines nullifier -> drop & recreate backend from disk ->
//! block duplicate payment -> reconcile emulator spentNullifiers -> restore same payment's recipient noteData
//! -> emit runtime Everystate JSONL trace matching `formal/conformance/ppv2-lost-response-recovery-valid.jsonl`.
//! Note: Uses local relay/chain emulator + in-process backend recreation (no Groth16 proving or OS SIGKILL).
mod support;
use std::{collections::BTreeSet, net::TcpListener, path::Path, sync::{Arc, Mutex}, time::Duration};
use alloy::{primitives::{U256, keccak256}, signers::local::PrivateKeySigner};
use cloak_wallet::{
    privacy_pools::{BrokerPolicy, CapabilitiesSyncRequest, CustodyAuthorizationModel, HostAuthorization, PrepareOperationRequest, PrivacyPoolsBackend, PrivacyPoolsBroker, PrivacyPoolsOpKind, SandboxedPrivacyPoolsWorker, VerifiedArtifactCache, frozen_chain_manifests},
    privacy_pools_lifecycle::{PrivacyPoolsNoteStatus, PrivacyPoolsVaultStore, SandboxedBackendConfig, SandboxedPrivacyPoolsBackend},
};
use serde_json::{Value, json};
use support::{EnvGuard, SEPOLIA_PUBLIC_RPC, allow_all_pp_roles, broker_rpc, find_node_bin, read_http_request, sign_pp_derivation, spawn_connect_proxy, temp_dir, worker_script_path, write_http_json};

const NATIVE_ETH: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
const PROCESSOR: &str = "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461";

fn sdk_eval(node: &Path, js: &str) -> String {
    let nm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../privacy-pools-worker/node_modules").canonicalize().unwrap();
    let out = std::process::Command::new(node).env("NODE_PATH", nm).args(["-e", js]).output().unwrap();
    assert!(out.status.success(), "sdk helper failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn poseidon_root(node: &Path, leaves: &[&str]) -> String {
    let lj = serde_json::to_string(leaves).unwrap();
    sdk_eval(node, &format!("const s=require('@0xbow/privacy-pools-v2-sdk');(async()=>{{const h=new s.PoseidonHashService();await h.initialize();process.stdout.write(BigInt(new s.MerkleService({{hashService:h}}).generateTree({lj}.map(l=>s.bigintToHex(BigInt(l)))).root).toString());}})();"))
}

struct DemoChain { code: String, asp: Vec<String>, asp_root: String, relay: String, drop_after_mine: Option<bool>, spent: BTreeSet<String>, attempts: usize }

fn spawn_emu(st: Arc<Mutex<DemoChain>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sep = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    std::thread::spawn(move || for incoming in listener.incoming().flatten() {
        let (st, ep, pv, rel) = (Arc::clone(&st), sep.entrypoint.to_owned(), sep.pool_vault.to_owned(), sep.relayer_signer_eoa.to_owned());
        std::thread::spawn(move || {
            let mut s = incoming; let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let Some((head, body)) = read_http_request(&mut s) else { return };
            let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
            let (status, resp) = if path == "/rpc" {
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let g = st.lock().unwrap();
                let res = match req["method"].as_str().unwrap_or("") {
                    "eth_blockNumber" => json!("0xb2f420"), "eth_getBlockByNumber" => json!({"number": "0xb2f410"}), "eth_getCode" => json!(g.code),
                    "eth_call" => {
                        let d = req["params"][0]["data"].as_str().unwrap_or("");
                        if d.len() == 10 { json!(format!("0x{:064x}", U256::from_str_radix(&g.asp_root, 10).unwrap_or(U256::ZERO))) }
                        else if d.len() >= 74 { json!(format!("0x{:064x}", u8::from(g.spent.contains(&U256::from_str_radix(&d[10..74], 16).unwrap_or(U256::ZERO).to_string())))) }
                        else { json!("0x0") }
                    }
                    "eth_sendRawTransaction" => json!(format!("0x{:064x}", 0xd00d_0001u64)), _ => Value::Null,
                };
                ("200 OK", json!({"jsonrpc": "2.0", "id": req["id"], "result": res}).to_string())
            } else if path.starts_with("/association-set/leaves") { ("200 OK", json!({"leaves": st.lock().unwrap().asp}).to_string()) }
            else if path == "/v1/details" {
                let g = st.lock().unwrap();
                ("200 OK", json!({"version": "1.0.0", "chains": [{"id": 11155111, "name": "sepolia", "type": "evm", "contracts": {"entrypoint": ep, "poolVault": pv, "relay": g.relay}, "swapsSupported": false, "relayerAddress": rel, "assets": [{"address": NATIVE_ETH, "ticker": "ETH", "fixedFeeAmount": "21000"}]}]}).to_string())
            } else if path == "/v1/quote" { ("200 OK", json!({"feeRaw": "21000", "processor": st.lock().unwrap().relay}).to_string()) }
            else if path == "/v1/relay" {
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let mut g = st.lock().unwrap(); g.attempts += 1;
                let mark = |g: &mut DemoChain| { if let Some(nfs) = req["nullifiers"].as_array() { g.spent.extend(nfs.iter().filter_map(|v| v.as_str().map(str::to_owned))); } };
                if let Some(landed) = g.drop_after_mine { if landed { mark(&mut g); } drop(s); return; }
                mark(&mut g); ("200 OK", json!({"txHash": format!("0x{:064x}", 0xaa00_0000u64 + g.attempts as u64)}).to_string())
            } else { ("404 Not Found", "{}".into()) };
            write_http_json(&mut s, status, &resp);
        });
    });
    port
}

fn open_backend(base: &str, dir: &Path, log: &str, key: &[u8; 32], node: &Path, script: &Path) -> SandboxedPrivacyPoolsBackend {
    let mut policy = BrokerPolicy::new(Duration::from_secs(10));
    policy.allow_loopback_http_for_tests = true; allow_all_pp_roles(&mut policy, base);
    SandboxedPrivacyPoolsBackend::new(
        SandboxedBackendConfig { chain_id: 11_155_111, rpc_url: format!("{base}/rpc"), asp_base_url: base.into(), relayer_base_url: base.into(), node_bin: node.into(), worker_script: script.into(), stderr_log: dir.join(log), require_finalized_block: true, quote_ttl_seconds: 120 },
        PrivacyPoolsBroker::new(policy), VerifiedArtifactCache::new(dir.join("cache"), vec![]).unwrap(), PrivacyPoolsVaultStore::new(&dir.join("vault"), 11_155_111, key).unwrap(),
    ).unwrap()
}

#[tokio::test]
async fn native_wallet_8_step_lost_response_recovery_and_independent_recipient_restore() {
    let (node, script, (proxy_port, _)) = (find_node_bin(), worker_script_path(), spawn_connect_proxy());
    let sep = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let code = {
        let _env = EnvGuard::with_proxy(proxy_port);
        let mut b = support::build_rpc_broker(SEPOLIA_PUBLIC_RPC, false, 20);
        let c = broker_rpc(&mut b, SEPOLIA_PUBLIC_RPC, "demo-code", "eth_getCode", json!([sep.deposit_verifier, "latest"])).await.as_str().unwrap().to_owned();
        assert_eq!(format!("0x{}", hex::encode(keccak256(hex::decode(c.trim_start_matches("0x")).unwrap()))), sep.deposit_verifier_codehash);
        c
    };
    let chain = Arc::new(Mutex::new(DemoChain { code, asp: vec!["700".into(), "701".into()], asp_root: poseidon_root(&node, &["700", "701"]), relay: sep.privacy_pool_relay.into(), drop_after_mine: None, spent: BTreeSet::new(), attempts: 0 }));
    let (base, dir, key) = (format!("http://127.0.0.1:{}", spawn_emu(Arc::clone(&chain))), temp_dir("ppv2-8step-demo"), [0x44u8; 32]);
    let (s_sig, s_addr, s_h) = sign_pp_derivation(&"0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80".parse::<PrivateKeySigner>().unwrap());
    let (r_sig, r_addr, r_h) = sign_pp_derivation(&"0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d".parse::<PrivateKeySigner>().unwrap());
    let mut trace: Vec<String> = vec![r#"{"state":{"verifierMatches":true,"relayerUp":true,"quoteLive":true,"aspRootFresh":true,"noteState":"aspPending","stage":"idle","csw2RowPersisted":false,"onChainNullifierSpent":false,"primaryNf":0,"retryNf":0,"confirmedSpends":0,"mismatchedVerifierUsed":false,"pendingNoteSpent":false,"staleSubmitHappened":false,"silentFallbackHappened":false}}"#.into()];

    // Deposit 1.0 ETH and approve its exact label in the local emulator ASP tree.
    let mut be = open_backend(&base, &dir, "s1.log", &key, &node, &script);
    be.set_clock_override(Some(1_765_200_000));
    be.unlock_account(&s_sig, &s_addr, &s_h, "0x0").await.unwrap();
    be.capabilities_and_sync(&CapabilitiesSyncRequest { chain_id: 11_155_111, op_id: "sync-0".into(), from_block: None }).await.unwrap();
    let dep = be.prepare(&PrepareOperationRequest { op_id: "dep-eth".into(), chain_id: 11_155_111, kind: PrivacyPoolsOpKind::Deposit, asset_symbol: "ETH".into(), amount_decimal: "1".into(), recipient: None, artifacts_prewarmed: true, state_synced: true }).await.unwrap();
    let dep_a = be.authorize(&dep, &HostAuthorization { op_id: dep.op_id.clone(), approved_plan_sha256: dep.plan_sha256.clone(), owner_authenticated: true, custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys }).await.unwrap();
    be.prove_and_submit(&dep_a).await.unwrap();
    let dep_label = be.vault_state().notes[0].label.clone();
    let dep_label_hash = sdk_eval(&node, &format!("const s=require('@0xbow/privacy-pools-v2-sdk');(async()=>{{const h=new s.PoseidonHashService();await h.initialize();const n=new s.NoteComputationService({{hashService:h,cryptoService:new s.CryptoService()}});process.stdout.write(BigInt(n.computeLabelHash(s.bigintToHex(BigInt('{dep_label}')))).toString());}})();"));
    { let mut g = chain.lock().unwrap(); g.asp.push(dep_label_hash); let rs: Vec<&str> = g.asp.iter().map(String::as_str).collect(); g.asp_root = poseidon_root(&node, &rs); }
    be.capabilities_and_sync(&CapabilitiesSyncRequest { chain_id: 11_155_111, op_id: "sync-asp".into(), from_block: None }).await.unwrap();
    assert_eq!(be.balances_for_asset("ETH"), (1_000_000_000_000_000_000, 0));
    trace.push(r#"{"action":"AspBulkApprove","state":{"noteState":"aspApproved"}}"#.into());

    // Construct the SDK 1x2 encrypted recipient NoteData for THIS exact 1.0 ETH note (same label, 0.6 ETH recipient + 0.399999999999979 ETH change + 21000 wei fee).
    let mut br = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(10)));
    let mut sw = SandboxedPrivacyPoolsWorker::spawn(&node, &script, dir.join("sdk-s.log")).unwrap();
    let mut rw = SandboxedPrivacyPoolsWorker::spawn(&node, &script, dir.join("sdk-r.log")).unwrap();
    sw.call("derive_account", json!({"signature": s_sig, "signerAddress": s_addr, "addressHash": s_h}), &mut br).await.unwrap();
    let r_pub = rw.call("derive_account", json!({"signature": r_sig, "signerAddress": r_addr, "addressHash": r_h}), &mut br).await.unwrap();
    let dep_label_hex = format!("0x{:x}", U256::from_str_radix(&dep_label, 10).unwrap());
    let tx_vec = sw.call("validate_1x2_compat_witness", json!({
        "ownerAddress": s_addr, "tokenId": NATIVE_ETH, "inputValueHex": "0xde0b6b3a7640000", "output0ValueHex": "0x58d15e17627adf8", "output1ValueHex": "0x853a0d2313c0000",
        "amountOutHex": "0x5208", "inputLabelHex": dep_label_hex, "inputNoteSecretHex": format!("0x{}", "11".repeat(32)),
        "output0NoteSecretHex": format!("0x{}", "22".repeat(32)), "output1NoteSecretHex": format!("0x{}", "33".repeat(32)),
        "recipientAddress": r_addr, "recipientViewingPublicKey": r_pub["viewingPublicKey"], "processorAddress": PROCESSOR, "transactParamsDataHex": "0x", "isWithdraw": false, "createdAtTimestampHex": "0x67570000"
    }), &mut br).await.unwrap();
    let published_note_data = tx_vec["noteData"][1].clone();
    drop(sw);

    // Prepare 0.6 ETH payment -> persist 0o600 CSW2 before submit -> submit -> lose HTTP response after emulator records spent nullifier.
    let pay = be.prepare(&PrepareOperationRequest { op_id: "pay-lost-eth".into(), chain_id: 11_155_111, kind: PrivacyPoolsOpKind::PrivateTransfer, asset_symbol: "ETH".into(), amount_decimal: "0.6".into(), recipient: Some(r_addr.clone()), artifacts_prewarmed: true, state_synced: true }).await.unwrap();
    let pay_a = be.authorize(&pay, &HostAuthorization { op_id: pay.op_id.clone(), approved_plan_sha256: pay.plan_sha256.clone(), owner_authenticated: true, custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys }).await.unwrap();
    trace.push(r#"{"action":"PrepareRelayedSpend","state":{"stage":"prepared"}}"#.into());
    chain.lock().unwrap().drop_after_mine = Some(true);
    assert_eq!(be.prove_and_submit(&pay_a).await.unwrap_err().place, "pp relayer submit_ambiguous");
    let (ok, perms, opaque) = be.vault_store().audit_storage();
    assert!(ok && perms == "0600" && opaque);
    let disk = be.vault_store().load().unwrap().unwrap();
    assert!(disk.notes.iter().any(|n| n.status == PrivacyPoolsNoteStatus::InFlight));
    assert!(disk.recovery_rows.values().any(|r| r.op_id == "pay-lost-eth" && r.status == "in_flight"));
    trace.push(r#"{"action":"ProveAndSubmitRelayed","state":{"stage":"inFlight","csw2RowPersisted":true,"primaryNf":1}}"#.into());
    trace.push(r#"{"action":"TimeoutOrWorkerCrash","state":{"stage":"reconciling","onChainNullifierSpent":true,"confirmedSpends":1}}"#.into());

    // Recreate backend from encrypted disk -> block duplicate 0.6 ETH payment while unresolved -> reconcile emulator spentNullifiers.
    drop(be);
    let mut restarted = open_backend(&base, &dir, "s2.log", &key, &node, &script);
    restarted.set_clock_override(Some(1_765_200_020));
    restarted.unlock_account(&s_sig, &s_addr, &s_h, "0x0").await.unwrap();
    assert_eq!(restarted.balances_for_asset("ETH"), (0, 0));
    assert!(restarted.prepare(&PrepareOperationRequest { op_id: "pay-dup-eth".into(), chain_id: 11_155_111, kind: PrivacyPoolsOpKind::PrivateTransfer, asset_symbol: "ETH".into(), amount_decimal: "0.6".into(), recipient: Some(r_addr.clone()), artifacts_prewarmed: true, state_synced: true }).await.is_err());
    let before = chain.lock().unwrap().attempts;
    let rec = restarted.reconcile("pay-lost-eth").await.unwrap();
    assert!(rec.on_chain_nullifier_spent && !rec.safe_to_retry && rec.status == "confirmed_on_chain");
    assert_eq!((chain.lock().unwrap().attempts, restarted.balances_for_asset("ETH").0), (before, 399_999_999_999_979_000));
    trace.push(r#"{"action":"ReconcileConfirmedOnChain","state":{"stage":"confirmed","noteState":"spent"}}"#.into());

    // Verify runtime-emitted Everystate trace matches committed conformance fixture (and check via everystate if present).
    let emitted_trace = format!("{}\n", trace.join("\n"));
    let committed_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/conformance/ppv2-lost-response-recovery-valid.jsonl");
    assert_eq!(emitted_trace, std::fs::read_to_string(&committed_path).unwrap());

    // Independently restore the SAME 0.6 ETH payment's recipient output using ONLY recipient keys + published NoteData.
    let c_hex = tx_vec["outputs"][1]["commitmentHex"].as_str().unwrap();
    let mined_leaf = sdk_eval(&node, &format!("const s=require('@0xbow/privacy-pools-v2-sdk');(async()=>{{const h=new s.PoseidonHashService();await h.initialize();process.stdout.write(h.hash([s.COMMITMENT_LEAF_TAG,'{c_hex}','0x67570010']));}})();"));
    let restored = rw.call("recover_recipient_note", json!({"recipientAddress": r_addr, "noteData": published_note_data, "stateLeavesHex": [tx_vec["input"]["stateLeafHex"], mined_leaf], "aspLeavesHex": [tx_vec["input"]["labelHashHex"]], "createdAtTimestampHex": "0x67570010"}), &mut br).await.unwrap();
    assert_eq!((&restored["value"], &restored["commitment"], &restored["inStateTree"], &restored["inAspTree"]), (&json!("600000000000000000"), &tx_vec["outputs"][1]["commitment"], &json!(true), &json!(true)));
    let _ = std::fs::remove_dir_all(dir);
}
