//! End-to-End Base Mainnet (`8453`) Anvil Fork Proof for the Complete Privacy Pools v2 Cluster.
//! Exercises real `PrivacyPoolsLiveSession`, sandboxed worker, SHA-256-pinned Production Groth16
//! circuits (`deposit`, `ragequit`, `transact_1x1`, `transact_1x2`), and deployed Base contracts:
//! M5 Keystore auto-reg, M14/M3 ETH deposit + timestamp, M76 snapshot + typed tail sync,
//! M15 ASP `computeLabelHash` + `updateASPRoot`, relayed withdraw (`/withdrawal` + `PrivacyPoolRelay.relay`),
//! M4 PrivateTransfer (`transact_1x2` + recipient-only `Note` decryption), M5 `PoolVault.ragequit`,
//! M13 `USDC -> ppUSDC -> USDC` via `PPRouter`, plus M12/M46/A39/M77 regressions.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{primitives::{Address, U256, keccak256}, signers::local::PrivateKeySigner};
use cloak_wallet::{
    chain::QuorumRpc,
    privacy_pools::{
        BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker, PrivacyPoolsOpKind,
        SandboxedPrivacyPoolsWorker, VerifiedArtifactCache, frozen_chain_manifests,
        pinned_circuit_artifacts,
    },
    privacy_pools_lifecycle::{PrivacyPoolsNoteStatus, PrivacyPoolsRecoveryRow, PrivacyPoolsVaultStore},
    privacy_pools_live::{
        PrivacyPoolsExecuteRequest, PrivacyPoolsExecutedReply, PrivacyPoolsLiveSession,
        PrivacyPoolsPrepareRequest, PrivacyPoolsPreparedPlan,
    },
    privacy_pools_phase2::BASE_USDC_ADDRESS,
    session::Report,
};
use serde_json::{Value, json};
use support::{
    base_fork_rpc_url, curl_rpc, default_pp_cache_dir, encode_erc20_word_call, find_node_bin,
    parse_u256_hex, read_http_request, sign_pp_derivation, spawn_anvil_fork, temp_dir,
    wait_for_mined_receipt, worker_script_path, write_http_json,
};

const COINBASE_BASE_USDC_HOLDER: &str = "0x3304E22DDaa22bCdC5fCa2269b418046aE7b566A";
const BASE_ASP_POSTMAN_EOA: &str = "0xa05B43E1dcdCe0c6A40471a602038BC346900758";
const BASE_PP_USDC_ROUTER: &str = "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e";

fn unix_now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }
fn eth_call_hex(rpc: &str, to: &str, data: &str) -> String { curl_rpc(rpc, "eth_call", json!([{"to": to, "data": data}, "latest"])).unwrap()["result"].as_str().unwrap().to_owned() }
fn eth_bal(rpc: &str, addr: &str) -> U256 { parse_u256_hex(curl_rpc(rpc, "eth_getBalance", json!([addr, "latest"])).unwrap()["result"].as_str().unwrap()) }
fn erc20_bal(rpc: &str, token: &str, owner: Address) -> U256 { parse_u256_hex(&eth_call_hex(rpc, token, &format!("0x{}", hex::encode(encode_erc20_word_call([0x70, 0xa0, 0x82, 0x31], owner, None))))) }

fn run_node_helper(script: &str, stdin_json: &Value) -> Value {
    let nm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../privacy-pools-worker/node_modules").canonicalize().unwrap();
    let mut child = std::process::Command::new(find_node_bin())
        .env("NODE_PATH", nm).arg("-e").arg(script)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
        .spawn().expect("spawn node helper");
    child.stdin.as_mut().unwrap().write_all(stdin_json.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "node helper failed:\nstderr={}\nstdout={}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn prep_and_exec(
    sess: &mut PrivacyPoolsLiveSession,
    kind: PrivacyPoolsOpKind,
    asset: &str,
    amount: &str,
    recipient: Option<String>,
    prefer_yield: bool,
    rq_ack: bool,
    signer: &PrivateKeySigner,
    rpc: &QuorumRpc,
    noop: &Report,
) -> (PrivacyPoolsPreparedPlan, PrivacyPoolsExecutedReply) {
    let plan = sess.prepare(&PrivacyPoolsPrepareRequest {
        kind, asset_symbol: asset.into(), amount_decimal: amount.into(),
        recipient, note_commitment: None, prefer_yield_route: prefer_yield,
    }, signer, rpc).await.unwrap();
    let exec = sess.execute(&PrivacyPoolsExecuteRequest {
        op_id: plan.op_id.clone(), plan_sha256: plan.plan_sha256.clone(),
        owner_authenticated: true, explicit_ragequit_ack: rq_ack,
    }, signer, rpc, noop).await.unwrap();
    (plan, exec)
}

struct ForkShimState {
    fork_rpc_url: String, snapshot_json: String, asp_leaves: Vec<String>,
    relay_addr: String, relayer_eoa: String, pool_vault: String, entrypoint: String,
    last_relay_path: Option<String>,
}

fn spawn_fork_asp_and_relayer(state: Arc<Mutex<ForkShimState>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let st = Arc::clone(&state);
            std::thread::spawn(move || {
                let mut stream = incoming;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let Some((head, body)) = read_http_request(&mut stream) else { return };
                let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
                let (status, resp_body) = if path.starts_with("/association-set/leaves") {
                    ("200 OK", json!({ "leaves": st.lock().unwrap().asp_leaves }).to_string())
                } else if path.starts_with("/8453/public/event-snapshot/payload") {
                    ("200 OK", st.lock().unwrap().snapshot_json.clone())
                } else if path == "/v1/details" {
                    let g = st.lock().unwrap();
                    ("200 OK", json!({
                        "version": "1.2.0", "chains": [{
                            "id": 8453, "name": "base", "type": "evm",
                            "contracts": { "entrypoint": g.entrypoint, "poolVault": g.pool_vault, "relay": g.relay_addr },
                            "swapsSupported": true, "relayerAddress": g.relayer_eoa, "processors": [BASE_PP_USDC_ROUTER], "assets": []
                        }]
                    }).to_string())
                } else if path == "/v1/quote/evm/8453/receive" || path == "/v1/quote/evm/8453/transfer" {
                    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let is_receive = path.ends_with("/receive");
                    let (relay_addr, relayer_eoa) = { let g = st.lock().unwrap(); (g.relay_addr.clone(), g.relayer_eoa.clone()) };
                    let asset = req["asset"].as_str().unwrap().to_owned();
                    let fee_str = if asset.eq_ignore_ascii_case("0x4a5B11c3898367664D94B43bE1DcEA163BB1D094") { "10000000000000000" } else { "10000000000000" };
                    let recipient = req["recipient"].as_str().unwrap_or(&relayer_eoa).to_owned();
                    let data_hex = run_node_helper(
                        r#"const { EvmPayoutRoutingCodec } = require("@0xbow/privacy-pools-v2-sdk");
                        const i = JSON.parse(require("fs").readFileSync(0, "utf8"));
                        process.stdout.write(JSON.stringify({ data: new EvmPayoutRoutingCodec().encode({ recipient: i.r, feeRecipient: i.fr, feeAmount: BigInt(i.fa), nativeGas: 0n }) }));"#,
                        &json!({ "r": recipient, "fr": relayer_eoa, "fa": if is_receive { fee_str } else { "0" } }),
                    )["data"].as_str().unwrap().to_owned();
                    let exp_ms = (unix_now() + 300) * 1000;
                    let resp = if is_receive {
                        let amt = req["amount"].as_str().unwrap().parse::<u128>().unwrap();
                        let sent = (amt + fee_str.parse::<u128>().unwrap()).to_string();
                        json!({
                            "txCost": "1220000", "gasPrice": "6000000", "feeAmount": fee_str, "processor": relay_addr,
                            "amountSent": sent, "amountReceived": amt.to_string(),
                            "feeCommitment": { "asset": asset, "recipient": recipient, "feeAmount": fee_str, "amountSent": sent, "amountReceived": amt.to_string(), "data": data_hex, "expiration": exp_ms, "signedRelayerCommitment": format!("0x{}", "ab".repeat(65)) }
                        })
                    } else {
                        json!({
                            "txCost": "990000", "gasPrice": "6000000", "feeAmount": fee_str, "processor": relayer_eoa,
                            "feeCommitment": { "asset": asset, "feeAmount": fee_str, "data": data_hex, "expiration": exp_ms, "signedRelayerCommitment": format!("0x{}", "cd".repeat(65)) }
                        })
                    };
                    ("200 OK", resp.to_string())
                } else if path == "/v1/relay/evm/8453/withdrawal" || path == "/v1/relay/evm/8453/transfer" {
                    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let (fork_rpc, relay_addr, relayer_eoa, pool_vault) = {
                        let mut g = st.lock().unwrap(); g.last_relay_path = Some(path.to_owned());
                        (g.fork_rpc_url.clone(), g.relay_addr.clone(), g.relayer_eoa.clone(), g.pool_vault.clone())
                    };
                    let enc = run_node_helper(
                        r#"const { encodeFunctionData } = require("viem");
                        const i = JSON.parse(require("fs").readFileSync(0, "utf8")), req = i.req, p = req.proof;
                        const nIn = Number(req.inputNullifierNumber), nOut = Number(req.outputCommitmentNumber), ps = p.publicSignals, b = nIn + nOut;
                        const proof = {
                          pA: [BigInt(p.pi_a[0]), BigInt(p.pi_a[1])],
                          pB: [[BigInt(p.pi_b[0][1]), BigInt(p.pi_b[0][0])], [BigInt(p.pi_b[1][1]), BigInt(p.pi_b[1][0])]],
                          pC: [BigInt(p.pi_c[0]), BigInt(p.pi_c[1])],
                          pubSignals: [ps.slice(0, nIn).map(BigInt), ps.slice(nIn, b).map(BigInt), ...ps.slice(b, b + 6).map(x => [BigInt(x)])],
                        };
                        const pc = [{ name: "pA", type: "uint256[2]" }, { name: "pB", type: "uint256[2][2]" }, { name: "pC", type: "uint256[2]" }, { name: "pubSignals", type: "uint256[][]" }];
                        const tc = [{ name: "processor", type: "address" }, { name: "data", type: "bytes" }];
                        const nc = [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }];
                        let to, calldata;
                        if (i.wd && req.processorAddress && req.minUnderlyingOut !== undefined) {
                          to = req.processorAddress;
                          calldata = encodeFunctionData({ abi: [{ type: "function", name: "withdrawToUnderlying", stateMutability: "payable", outputs: [], inputs: [{ name: "proof", type: "tuple", components: pc }, { name: "transactParams", type: "tuple", components: tc }, { name: "noteData", type: "tuple[]", components: nc }, { name: "minUnderlyingOut", type: "uint256" }] }], functionName: "withdrawToUnderlying", args: [proof, { processor: to, data: req.signedFeeCommitment.data }, req.noteData, BigInt(req.minUnderlyingOut)] });
                        } else if (i.wd) {
                          to = i.relay;
                          calldata = encodeFunctionData({ abi: [{ type: "function", name: "relay", stateMutability: "payable", outputs: [], inputs: [{ name: "_proof", type: "tuple", components: pc }, { name: "_transactParams", type: "tuple", components: tc }, { name: "_noteData", type: "tuple[]", components: nc }] }], functionName: "relay", args: [proof, { processor: to, data: req.signedFeeCommitment.data }, req.noteData] });
                        } else {
                          to = i.vault;
                          calldata = encodeFunctionData({ abi: [{ type: "function", name: "transact", stateMutability: "nonpayable", outputs: [], inputs: [{ name: "_proof", type: "tuple", components: pc }, { name: "_transactParams", type: "tuple", components: tc }, { name: "_noteData", type: "tuple[]", components: nc }] }], functionName: "transact", args: [proof, { processor: i.eoa, data: req.signedFeeCommitment.data }, req.noteData] });
                        }
                        process.stdout.write(JSON.stringify({ to, calldata }));"#,
                        &json!({ "req": req, "wd": path.ends_with("/withdrawal"), "relay": relay_addr, "eoa": relayer_eoa, "vault": pool_vault }),
                    );
                    let send = curl_rpc(&fork_rpc, "eth_sendTransaction", json!([{ "from": relayer_eoa, "to": enc["to"], "data": enc["calldata"], "gas": "0x2dc6c0" }])).unwrap();
                    if let Some(err) = send.get("error") {
                        ("500 Internal Server Error", json!({ "error": err }).to_string())
                    } else {
                        let txh = send["result"].as_str().unwrap().to_owned();
                        if wait_for_mined_receipt(&fork_rpc, &txh)["status"].as_str() != Some("0x1") {
                            ("500 Internal Server Error", json!({ "error": "relayed tx reverted", "txHash": txh }).to_string())
                        } else { ("200 OK", json!({ "txHash": txh }).to_string()) }
                    }
                } else { ("404 Not Found", "{}".to_owned()) };
                write_http_json(&mut stream, status, &resp_body);
            });
        }
    });
    port
}

fn approve_label_on_fork(fork_rpc: &str, asp_registry: &str, shim_state: &Arc<Mutex<ForkShimState>>, raw_label: &str) {
    let leaves = shim_state.lock().unwrap().asp_leaves.clone();
    let res = run_node_helper(
        r#"const { PoseidonHashService, MerkleService, NoteComputationService, CryptoService, bigintToHex } = require("@0xbow/privacy-pools-v2-sdk");
        const { encodeFunctionData, toHex } = require("viem");
        (async () => {
          const i = JSON.parse(require("fs").readFileSync(0, "utf8"));
          const hs = new PoseidonHashService(); await hs.initialize();
          const lh = BigInt(new NoteComputationService({ hashService: hs, cryptoService: new CryptoService() }).computeLabelHash(bigintToHex(BigInt(i.rawLabel)))).toString();
          const root = BigInt(new MerkleService({ hashService: hs }).generateTree([...i.leaves, lh].map(l => bigintToHex(BigInt(l)))).root);
          const calldata = encodeFunctionData({ abi: [{ type: "function", name: "updateASPRoot", stateMutability: "nonpayable", outputs: [], inputs: [{ name: "_root", type: "uint256" }, { name: "_ipfsCID", type: "bytes" }] }], functionName: "updateASPRoot", args: [root, toHex("bafybeicloakforktestasp00000000000000000000000000000000000000")] });
          process.stdout.write(JSON.stringify({ labelHash: lh, calldata }));
        })();"#,
        &json!({ "leaves": leaves, "rawLabel": raw_label }),
    );
    let tx = curl_rpc(fork_rpc, "eth_sendTransaction", json!([{ "from": BASE_ASP_POSTMAN_EOA, "to": asp_registry, "data": res["calldata"], "gas": "0x7a120" }])).unwrap();
    assert!(tx.get("error").is_none(), "ASPRegistry.updateASPRoot failed: {tx}");
    assert_eq!(wait_for_mined_receipt(fork_rpc, tx["result"].as_str().unwrap())["status"].as_str(), Some("0x1"));
    shim_state.lock().unwrap().asp_leaves.push(res["labelHash"].as_str().unwrap().to_owned());
}

#[tokio::test]
async fn privacy_pools_v2_base_mainnet_fork_e2e_full_cluster_verification() {
    // 1. Fetch real live Base ASP snapshot & ASP leaves right before forking so snapshot <= fork head.
    let live = run_node_helper(
        r#"(async () => {
          const snap = await fetch("https://api-v2.0xbow.io/8453/public/event-snapshot/payload?entrypoint=0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3").then(r => r.json());
          const asp = await fetch("https://api-v2.0xbow.io/association-set/leaves?chainId=8453&entrypoint=0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3").then(r => r.json());
          process.stdout.write(JSON.stringify({ snap, leaves: asp.leaves }));
        })();"#,
        &json!({}),
    );
    let initial_asp_leaves: Vec<String> = live["leaves"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    assert!(!initial_asp_leaves.is_empty());

    // 2. Spawn live Base Mainnet (8453) Anvil fork and impersonate ASP postman, relayer EOA, and USDC whale.
    let fork = spawn_anvil_fork(&base_fork_rpc_url(), 8_453);
    let base = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 8_453).unwrap();
    for addr in [BASE_ASP_POSTMAN_EOA, base.relayer_signer_eoa, COINBASE_BASE_USDC_HOLDER] {
        curl_rpc(&fork.rpc_url, "anvil_impersonateAccount", json!([addr])).unwrap();
        curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([addr, "0x8ac7230489e80000"])).unwrap();
    }
    let shim_state = Arc::new(Mutex::new(ForkShimState {
        fork_rpc_url: fork.rpc_url.clone(), snapshot_json: live["snap"].to_string(), asp_leaves: initial_asp_leaves,
        relay_addr: base.privacy_pool_relay.to_owned(), relayer_eoa: base.relayer_signer_eoa.to_owned(),
        pool_vault: base.pool_vault.to_owned(), entrypoint: base.entrypoint.to_owned(), last_relay_path: None,
    }));
    let shim_url = format!("http://127.0.0.1:{}", spawn_fork_asp_and_relayer(Arc::clone(&shim_state)));
    let cache_dir = default_pp_cache_dir("ppv2-e2e-fork-cache");
    let (alice, bob) = (PrivateKeySigner::random(), PrivateKeySigner::random());
    let (dest_eth, dest_usdc) = (PrivateKeySigner::random().address(), PrivateKeySigner::random().address());

    for s in [&alice, &bob] {
        curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([s.address().to_checksum(None), "0xde0b6b3a7640000"])).unwrap();
    }
    let usdc_cd = format!("0x{}", hex::encode(encode_erc20_word_call([0xa9, 0x05, 0x9c, 0xbb], alice.address(), Some(&U256::from(100_000_000u64).to_be_bytes::<32>()))));
    let fund_tx = curl_rpc(&fork.rpc_url, "eth_sendTransaction", json!([{"from": COINBASE_BASE_USDC_HOLDER, "to": BASE_USDC_ADDRESS, "data": usdc_cd}])).unwrap();
    assert_eq!(wait_for_mined_receipt(&fork.rpc_url, fund_tx["result"].as_str().unwrap())["status"].as_str(), Some("0x1"));
    assert_eq!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, alice.address()), U256::from(100_000_000u64));

    let (alice_dir, bob_dir) = (temp_dir("ppv2-e2e-alice"), temp_dir("ppv2-e2e-bob"));
    let rpc = QuorumRpc::new(&[fork.rpc_url.parse().unwrap()]).unwrap();
    let noop: Report = Arc::new(|_| {});
    let open_sess = |dir: &Path, key: [u8; 32], req_fin: bool| {
        let mut s = PrivacyPoolsLiveSession::open_if_supported(8_453, fork.rpc_url.clone(), dir, &key).unwrap().unwrap();
        s.configure_loopback_test_harness(shim_url.clone(), shim_url.clone(), Some(cache_dir.clone()), req_fin).unwrap();
        s
    };
    let (mut alice_sess, mut bob_sess) = (open_sess(&alice_dir, [0xa1; 32], false), open_sess(&bob_dir, [0xb2; 32], false));
    assert!(alice_sess.live_state().artifacts_ready, "Pre-cached production circuits required in {cache_dir:?}");

    // 3. Initial sync against forked Base contracts + live event-snapshot (M76).
    let synced = alice_sess.sync(&alice).await.unwrap();
    assert!(synced.verifier_codehash_verified && synced.relayer_processor_verified && !synced.last_verified_asp_root.is_empty());
    assert!(!alice_sess.vault_state().keystore_registered);

    // 4. Direct ETH Deposit (0.02 ETH): auto-registers Keystore (M5), persists tx_hash pre-broadcast (M3), records on-chain timestamp (M14).
    let (_, dep_exec) = prep_and_exec(&mut alice_sess, PrivacyPoolsOpKind::Deposit, "ETH", "0.02", None, false, false, &alice, &rpc, &noop).await;
    assert_eq!(dep_exec.status, "asp_screening_pending");
    assert!(alice_sess.vault_state().keystore_registered);
    let alice_eth_note = alice_sess.notes_records()[0].clone();
    assert_eq!(alice_eth_note.status, PrivacyPoolsNoteStatus::AspScreeningPending);
    assert!(alice_sess.vault_state().note_created_timestamps.get(&alice_eth_note.commitment).copied().unwrap_or(0) >= 1_000_000_000);

    // 5. Approve Alice's ETH labelHash on real Base ASPRegistry -> Sync flips to AspApprovedSpendable (M15).
    approve_label_on_fork(&fork.rpc_url, base.asp_registry, &shim_state, &alice_eth_note.label);
    let post_asp_sync = alice_sess.sync(&alice).await.unwrap();
    assert_eq!(post_asp_sync.notes[0].status, PrivacyPoolsNoteStatus::AspApprovedSpendable);
    assert_eq!(post_asp_sync.spendable_by_asset.get("ETH").map(String::as_str), Some("0.02"));

    // 6. Relayed ETH Withdrawal (0.008 ETH) via /v1/relay/evm/8453/withdrawal & PrivacyPoolRelay.relay (transact_1x1).
    let (_, wd_exec) = prep_and_exec(&mut alice_sess, PrivacyPoolsOpKind::RelayedWithdraw, "ETH", "0.008", Some(dest_eth.to_checksum(None)), false, false, &alice, &rpc, &noop).await;
    assert_eq!(wd_exec.status, "confirmed_on_chain");
    assert_eq!(shim_state.lock().unwrap().last_relay_path.as_deref(), Some("/v1/relay/evm/8453/withdrawal"));
    assert_eq!(eth_bal(&fork.rpc_url, &dest_eth.to_checksum(None)), U256::from(8_000_000_000_000_000u64));
    let alice_change_note = alice_sess.notes_records().iter().find(|n| n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable && n.asset_symbol == "ETH").unwrap().clone();
    assert!(alice_sess.vault_state().note_created_timestamps.get(&alice_change_note.commitment).copied().unwrap_or(0) >= 1_000_000_000);

    // 7. Private Transfer (M4): unregistered Bob fails closed; registered Bob receives & solely decrypts Note event.
    alice_sess.sync(&alice).await.unwrap();
    let unreg_err = alice_sess.prepare(&PrivacyPoolsPrepareRequest {
        kind: PrivacyPoolsOpKind::PrivateTransfer, asset_symbol: "ETH".into(), amount_decimal: "0.005".into(),
        recipient: Some(bob.address().to_checksum(None)), note_commitment: None, prefer_yield_route: false,
    }, &alice, &rpc).await.unwrap_err();
    assert_eq!(unreg_err.place, "pp recipient viewing_key_unregistered");

    bob_sess.sync(&bob).await.unwrap();
    let (_, bob_dep) = prep_and_exec(&mut bob_sess, PrivacyPoolsOpKind::Deposit, "ETH", "0.01", None, false, false, &bob, &rpc, &noop).await;
    assert_eq!(bob_dep.status, "asp_screening_pending");

    alice_sess.sync(&alice).await.unwrap();
    let (_, xfer_exec) = prep_and_exec(&mut alice_sess, PrivacyPoolsOpKind::PrivateTransfer, "ETH", "0.005", Some(bob.address().to_checksum(None)), false, false, &alice, &rpc, &noop).await;
    assert_eq!(xfer_exec.status, "confirmed_on_chain");
    assert_eq!(shim_state.lock().unwrap().last_relay_path.as_deref(), Some("/v1/relay/evm/8453/transfer"));

    let note_topic = format!("{:#x}", keccak256(b"Note(bytes32,bytes)"));
    let xfer_rcpt = wait_for_mined_receipt(&fork.rpc_url, &xfer_exec.tx_hash);
    let note_events: Vec<(String, String)> = xfer_rcpt["logs"].as_array().unwrap().iter()
        .filter(|l| l["topics"].as_array().and_then(|t| t.first()).and_then(Value::as_str).is_some_and(|t0| t0.eq_ignore_ascii_case(&note_topic)))
        .map(|l| (l["topics"][1].as_str().unwrap().to_owned(), l["data"].as_str().unwrap().to_owned())).collect();
    assert_eq!(note_events.len(), 2);

    let mut bob_w = SandboxedPrivacyPoolsWorker::spawn(&find_node_bin(), &worker_script_path(), bob_dir.join("dec-bob.log")).unwrap();
    let mut alice_w = SandboxedPrivacyPoolsWorker::spawn(&find_node_bin(), &worker_script_path(), alice_dir.join("dec-alice.log")).unwrap();
    let mut dummy = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(5)));
    for (w, s) in [(&mut bob_w, &bob), (&mut alice_w, &alice)] {
        let (sig, addr, hash) = sign_pp_derivation(s);
        w.call("derive_account", json!({"signature": sig, "signerAddress": addr, "addressHash": hash, "revocableKeyIndex": "0x0"}), &mut dummy).await.unwrap();
    }
    let decoded = run_node_helper(
        r#"const { decodeAbiParameters } = require("viem"), i = JSON.parse(require("fs").readFileSync(0, "utf8"));
        process.stdout.write(JSON.stringify(i.events.map(([hint, raw]) => ({ hint, data: decodeAbiParameters([{ type: "bytes" }], raw)[0] }))));"#,
        &json!({ "events": note_events }),
    );
    let (mut bob_hits, mut alice_decrypted_bob) = (0usize, false);
    for nd in decoded.as_array().unwrap() {
        let bd = bob_w.call("decrypt_note_data", json!({ "noteData": nd }), &mut dummy).await.unwrap();
        let ad = alice_w.call("decrypt_note_data", json!({ "noteData": nd }), &mut dummy).await.unwrap();
        if bd["matched"] == Value::Bool(true) {
            bob_hits += 1;
            assert_eq!(bd["value"].as_str(), Some("5000000000000000"));
            if ad["matched"] == Value::Bool(true) { alice_decrypted_bob = true; }
        }
    }
    assert_eq!(bob_hits, 1);
    assert!(!alice_decrypted_bob);
    bob_w.shutdown();
    alice_w.shutdown();

    // 8. Public Exit (Ragequit) on real Base PoolVault.ragequit (M5).
    bob_sess.sync(&bob).await.unwrap();
    let bob_bal_before = eth_bal(&fork.rpc_url, &bob.address().to_checksum(None));
    let (_, rq_exec) = prep_and_exec(&mut bob_sess, PrivacyPoolsOpKind::RagequitPublicExit, "ETH", "0.01", None, false, true, &bob, &rpc, &noop).await;
    assert_eq!(rq_exec.status, "ragequit_confirmed");
    assert!(eth_bal(&fork.rpc_url, &bob.address().to_checksum(None)) > bob_bal_before + U256::from(8_000_000_000_000_000u64));
    assert_eq!(bob_sess.notes_records()[0].status, PrivacyPoolsNoteStatus::RagequitExited);

    // 9. Yield-Share USDC -> ppUSDC -> USDC via real Base PPRouter (M13).
    let min_err = alice_sess.prepare(&PrivacyPoolsPrepareRequest {
        kind: PrivacyPoolsOpKind::Deposit, asset_symbol: "USDC".into(), amount_decimal: "5".into(),
        recipient: None, note_commitment: None, prefer_yield_route: true,
    }, &alice, &rpc).await.unwrap_err();
    assert_eq!(min_err.place, "pp prepare min_amount");

    let (_, usdc_dep) = prep_and_exec(&mut alice_sess, PrivacyPoolsOpKind::Deposit, "USDC", "100", None, true, false, &alice, &rpc, &noop).await;
    assert_eq!(usdc_dep.status, "asp_screening_pending");
    let usdc_note = alice_sess.notes_records().iter().find(|n| n.asset_symbol == "USDC").unwrap().clone();
    assert!(usdc_note.amount_raw >= 95_000_000_000_000_000_000u128);
    assert!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, alice.address()) < U256::from(1_000_000u64));

    approve_label_on_fork(&fork.rpc_url, base.asp_registry, &shim_state, &usdc_note.label);
    let post_usdc_sync = alice_sess.sync(&alice).await.unwrap();
    let usdc_view = post_usdc_sync.notes.iter().find(|n| n.commitment == usdc_note.commitment).unwrap();
    assert_eq!(usdc_view.status, PrivacyPoolsNoteStatus::AspApprovedSpendable);
    assert!(usdc_view.amount_decimal.starts_with("99.") || usdc_view.amount_decimal.starts_with("98."));

    let (usdc_wd_plan, usdc_wd_exec) = prep_and_exec(&mut alice_sess, PrivacyPoolsOpKind::RelayedWithdraw, "USDC", "50", Some(dest_usdc.to_checksum(None)), true, false, &alice, &rpc, &noop).await;
    assert!(usdc_wd_plan.processor_address.eq_ignore_ascii_case(BASE_PP_USDC_ROUTER));
    assert_eq!(usdc_wd_exec.status, "confirmed_on_chain");
    assert!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, dest_usdc) >= U256::from(50_000_000u64));

    // 10. Failure & recovery regressions: M12, M46, A39, M77.
    let usdc_change = alice_sess.notes_records().iter().find(|n| n.asset_symbol == "USDC" && n.status == PrivacyPoolsNoteStatus::AspApprovedSpendable).unwrap().clone();
    {
        let dir_m12 = temp_dir("ppv2-e2e-m12-m46");
        let store = PrivacyPoolsVaultStore::new(&dir_m12, 8_453, &[0xc3u8; 32]).unwrap();
        let mut st = store.load().unwrap().unwrap_or_default();
        st.chain_id = 8_453;
        let (mut inflight_in, mut dropped_note) = (usdc_change.clone(), alice_change_note.clone());
        inflight_in.status = PrivacyPoolsNoteStatus::InFlight;
        dropped_note.status = PrivacyPoolsNoteStatus::InFlight;
        dropped_note.nullifier = "777777777777777777777777777777".into();
        st.notes.extend([inflight_in.clone(), dropped_note.clone()]);
        let (m12_key, m46_key) = (store.recovery_row_key("op-m12-live"), store.recovery_row_key("op-m46-dropped"));
        st.recovery_rows.insert(m12_key.clone(), PrivacyPoolsRecoveryRow {
            op_id: "op-m12-live".into(), kind: PrivacyPoolsOpKind::RelayedWithdraw, chain_id: 8_453, processor_address: BASE_PP_USDC_ROUTER.into(),
            plan_sha256: "e".repeat(64), asp_root: "root".into(), input_nullifiers: vec![inflight_in.nullifier.clone()], output_commitments: vec!["999".into()],
            status: "in_flight".into(), tx_hash: None, created_at_unix: unix_now(),
            pre_flight_note_statuses: BTreeMap::from([(inflight_in.nullifier.clone(), PrivacyPoolsNoteStatus::AspApprovedSpendable)]),
            pending_output_note: None, tx_nonce: None, fee_commitment_expires_at_unix: Some(unix_now() + 300), signer_address: Some(alice.address().to_checksum(None)),
        });
        st.recovery_rows.insert(m46_key.clone(), PrivacyPoolsRecoveryRow {
            op_id: "op-m46-dropped".into(), kind: PrivacyPoolsOpKind::RagequitPublicExit, chain_id: 8_453, processor_address: base.pool_vault.into(),
            plan_sha256: "f".repeat(64), asp_root: "root".into(), input_nullifiers: vec![dropped_note.nullifier.clone()], output_commitments: vec![],
            status: "in_flight".into(), tx_hash: Some(format!("0x{}", "de".repeat(32))), created_at_unix: unix_now(),
            pre_flight_note_statuses: BTreeMap::from([(dropped_note.nullifier.clone(), PrivacyPoolsNoteStatus::AspScreeningPending)]),
            pending_output_note: None, tx_nonce: Some(0), fee_commitment_expires_at_unix: None, signer_address: Some(alice.address().to_checksum(None)),
        });
        store.save(&st).unwrap();
        let mut rec_sess = open_sess(&dir_m12, [0xc3u8; 32], false);
        rec_sess.reconcile(None, &alice).await.unwrap();
        assert_eq!(rec_sess.vault_state().recovery_rows[&m12_key].status, "in_flight");
        assert_eq!(rec_sess.vault_state().recovery_rows[&m46_key].status, "dropped_on_chain");
        assert_eq!(rec_sess.notes_records().iter().find(|n| n.nullifier == dropped_note.nullifier).unwrap().status, PrivacyPoolsNoteStatus::AspScreeningPending);
        let _ = fs::remove_dir_all(&dir_m12);
    }

    // A39: Corrupted 0o400 cached artifact + stale 0o400 .tmp self-heals from pinned gateway.
    {
        let pin = pinned_circuit_artifacts(CeremonyTier::Production).iter().find(|p| p.circuit == "deposit").unwrap();
        let src_dir = cache_dir.join(CeremonyTier::Production.as_dir_name()).join("deposit");
        let (real_wasm, real_zkey, real_vkey) = (fs::read(src_dir.join("deposit.wasm")).unwrap(), fs::read(src_dir.join("deposit.zkey")).unwrap(), fs::read(src_dir.join("deposit.vkey.json")).unwrap());
        let gw_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let gw_url = format!("http://127.0.0.1:{}", gw_listener.local_addr().unwrap().port());
        let (cw, cz, cv) = (pin.wasm_cid.to_owned(), pin.proving_key_cid.to_owned(), pin.verification_key_cid.to_owned());
        std::thread::spawn(move || {
            for mut s in gw_listener.incoming().flatten() {
                let Some((head, _)) = read_http_request(&mut s) else { continue };
                let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                let payload = if path.ends_with(&cw) { &real_wasm[..] } else if path.ends_with(&cz) { &real_zkey[..] } else if path.ends_with(&cv) { &real_vkey[..] } else { b"" };
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len()).as_bytes());
                let _ = s.write_all(payload);
            }
        });
        let heal_dir = temp_dir("ppv2-e2e-a39-heal");
        let dep_dir = heal_dir.join(CeremonyTier::Production.as_dir_name()).join("deposit");
        fs::create_dir_all(&dep_dir).unwrap();
        for (name, bytes) in [("deposit.vkey.json", &b"CORRUPTED"[..]), ("deposit.vkey.json.tmp", &b"STALE"[..])] {
            fs::write(dep_dir.join(name), bytes).unwrap();
            fs::set_permissions(dep_dir.join(name), fs::Permissions::from_mode(0o400)).unwrap();
        }
        let mut pol = BrokerPolicy::new(Duration::from_secs(15));
        pol.allow_loopback_http_for_tests = true;
        pol.allow_url(BrokerRole::PpArtifact, &gw_url).unwrap();
        let mut broker = PrivacyPoolsBroker::new(pol);
        let healed = VerifiedArtifactCache::new(heal_dir.clone(), vec![gw_url]).unwrap().ensure_circuit(CeremonyTier::Production, "deposit", "a39-heal", &mut broker).await.unwrap();
        assert_eq!(fs::metadata(&healed.verification_key_path).unwrap().permissions().mode() & 0o777, 0o400);
        let _ = fs::remove_dir_all(&heal_dir);
    }

    // M77: Failing finalized block & eth_maxPriorityFeePerGas fail closed (no silent latest / 1 gwei fallback).
    {
        let bad_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bad_url = format!("http://127.0.0.1:{}", bad_listener.local_addr().unwrap().port());
        let (fork_fwd, fail_fin) = (fork.rpc_url.clone(), Arc::new(AtomicBool::new(true)));
        let fail_fin_bg = Arc::clone(&fail_fin);
        std::thread::spawn(move || {
            for mut s in bad_listener.incoming().flatten() {
                let Some((_, body)) = read_http_request(&mut s) else { continue };
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (id, method) = (req.get("id").cloned().unwrap_or(json!(1)), req["method"].as_str().unwrap_or(""));
                if method == "eth_maxPriorityFeePerGas" {
                    write_http_json(&mut s, "200 OK", &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"priority fee unavailable"}}).to_string());
                } else if method == "eth_getBlockByNumber" && req["params"][0].as_str() == Some("finalized") && fail_fin_bg.load(Ordering::SeqCst) {
                    write_http_json(&mut s, "200 OK", &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"finalized tag unsupported"}}).to_string());
                } else {
                    let fwd = curl_rpc(&fork_fwd, method, req["params"].clone()).unwrap_or(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"fwd"}}));
                    write_http_json(&mut s, "200 OK", &fwd.to_string());
                }
            }
        });
        let m77_dir = temp_dir("ppv2-e2e-m77");
        let mut m77_sess = PrivacyPoolsLiveSession::open_if_supported(8_453, bad_url, &m77_dir, &[0xd4u8; 32]).unwrap().unwrap();
        m77_sess.configure_loopback_test_harness(shim_url.clone(), shim_url.clone(), Some(cache_dir.clone()), true).unwrap();
        assert_eq!(m77_sess.sync(&alice).await.unwrap_err().place, "pp rpc finality_unavailable");
        fail_fin.store(false, Ordering::SeqCst);
        m77_sess.sync(&alice).await.unwrap();
        let prep_err = m77_sess.prepare(&PrivacyPoolsPrepareRequest {
            kind: PrivacyPoolsOpKind::Deposit, asset_symbol: "ETH".into(), amount_decimal: "0.02".into(),
            recipient: None, note_commitment: None, prefer_yield_route: false,
        }, &alice, &rpc).await.unwrap_err();
        assert_eq!(prep_err.place, "pp rpc error");
        assert!(prep_err.message.contains("eth_maxPriorityFeePerGas"));
        let _ = fs::remove_dir_all(&m77_dir);
    }

    let _ = fs::remove_dir_all(&alice_dir);
    let _ = fs::remove_dir_all(&bob_dir);
}
