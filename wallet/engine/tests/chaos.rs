//! RailOxide Phase 4A — Deterministic 5-Vector Shielded Wallet Chaos Harness.
//! Strictly isolated to `CARGO_TARGET_TMPDIR`, local Anvil `cloak-wallet-testchain`,
//! and ephemeral `127.0.0.1:0` local mock servers.

mod support;

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use alloy::{
    primitives::{Address, I256, U256, Uint, address},
    sol,
    sol_types::SolCall,
};
use cloak_wallet::{
    phase3_swap_ai::{
        compute_ai_fund_quote_sha256, compute_swap_quote_sha256, verify_ai_fund_execute,
        verify_oracle_reference, verify_swap_execute, verify_swap_quote,
    },
    protocol::{
        ChainlinkOracleReference, PrivateAIFundingExecuteRequest, PrivateAIFundingQuote,
        PrivateSwapExecuteRequest, PrivateSwapQuote, PrivateSwapQuoteRequest,
    },
};
use serde_json::{Value, json};
use support::{
    Chain, ChmodGuard, Engine, Folder, THIRD, TestChain, amount, find_state2_file, private,
    read_http_request, seed_zero_eth_shielded_wallet, spawn_canary_listener, write_http_json,
};

sol! {
    function latestRoundData() external view returns (
        uint80 roundId, int256 answer, uint256 startedAt, uint256 updatedAt, uint80 answeredInRound
    );
}

type ChainlinkRoundTuple = (u64, i128, u64, u64, u64);

#[derive(Clone, Default)]
struct ChaosRpcPolicy {
    block_number_delta: Option<i64>,
    spoof_block_timestamp_delta: Option<i64>,
    spoof_balance_hex: Option<String>,
    chainlink_round_overrides: Vec<(String, ChainlinkRoundTuple)>,
}

fn forward_json_rpc(target_port: u16, body: &[u8]) -> Option<Value> {
    let mut upstream = TcpStream::connect(("127.0.0.1", target_port)).ok()?;
    let forward = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    upstream.write_all(forward.as_bytes()).ok()?;
    upstream.write_all(body).ok()?;
    let mut reply = Vec::new();
    upstream.read_to_end(&mut reply).ok()?;
    let pos = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
    serde_json::from_slice(&reply[pos + 4..]).ok()
}

fn encode_chainlink_round(r: ChainlinkRoundTuple) -> String {
    let encoded = latestRoundDataCall::abi_encode_returns(&latestRoundDataReturn {
        roundId: Uint::<80, 2>::from(r.0),
        answer: I256::try_from(r.1).unwrap(),
        startedAt: U256::from(r.2),
        updatedAt: U256::from(r.3),
        answeredInRound: Uint::<80, 2>::from(r.4),
    });
    format!("0x{}", hex::encode(encoded))
}

fn spawn_chaos_rpc_proxy(target_port: u16, policy: ChaosRpcPolicy) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            let policy = policy.clone();
            std::thread::spawn(move || {
                let mut client = incoming;
                let Some((_, body)) = read_http_request(&mut client) else { return };
                let Ok(req) = serde_json::from_slice::<Value>(&body) else { return };
                let (method, id) = (req["method"].as_str().unwrap_or(""), req["id"].clone());
                if method == "eth_getBalance" && let Some(bal) = &policy.spoof_balance_hex {
                    write_http_json(&mut client, "200 OK", &json!({"jsonrpc": "2.0", "id": id, "result": bal}).to_string());
                    return;
                }
                if method == "eth_call"
                    && !policy.chainlink_round_overrides.is_empty()
                    && let Some(call_obj) = req["params"].as_array().and_then(|a| a.first())
                {
                    let to_addr = call_obj["to"].as_str().unwrap_or("").to_ascii_lowercase();
                    let data = call_obj["input"].as_str().or_else(|| call_obj["data"].as_str()).unwrap_or("");
                    if data.to_ascii_lowercase().starts_with("0xfeaf968c")
                        && let Some((_, tuple)) = policy.chainlink_round_overrides.iter().find(|(t, _)| t == &to_addr)
                    {
                        let out = json!({"jsonrpc": "2.0", "id": id, "result": encode_chainlink_round(*tuple)}).to_string();
                        write_http_json(&mut client, "200 OK", &out);
                        return;
                    }
                }
                let Some(mut upstream_json) = forward_json_rpc(target_port, &body) else { return };
                if method == "eth_blockNumber"
                    && let Some(delta) = policy.block_number_delta
                    && let Some(hex_num) = upstream_json["result"].as_str()
                    && let Ok(num) = u64::from_str_radix(hex_num.trim_start_matches("0x"), 16)
                {
                    upstream_json["result"] = json!(format!("0x{:x}", num.saturating_add_signed(delta)));
                }
                if method == "eth_getBlockByNumber"
                    && let Some(delta) = policy.spoof_block_timestamp_delta
                    && let Some(ts_hex) = upstream_json["result"]["timestamp"].as_str()
                    && let Ok(ts) = u64::from_str_radix(ts_hex.trim_start_matches("0x"), 16)
                {
                    upstream_json["result"]["timestamp"] = json!(format!("0x{:x}", ts.saturating_add_signed(delta)));
                }
                write_http_json(&mut client, "200 OK", &upstream_json.to_string());
            });
        }
    });
    (port, stop)
}

#[derive(Clone, Copy)]
enum HostileBroadcasterMode {
    Http500,
    TcpReset,
}

fn spawn_hostile_broadcaster(mode: HostileBroadcasterMode) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut stream = incoming;
                match mode {
                    HostileBroadcasterMode::TcpReset => drop(stream),
                    HostileBroadcasterMode::Http500 => {
                        let _ = read_http_request(&mut stream);
                        write_http_json(&mut stream, "500 Internal Server Error", r#"{"error":"broadcaster crashed mid-relay"}"#);
                    }
                }
            });
        }
    });
    (format!("http://127.0.0.1:{port}/submit"), hits)
}

fn spawn_dropping_credit_proxy(real_ai_url: &str) -> String {
    let target_port: u16 = real_ai_url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut client = incoming;
                let Some((head, body)) = read_http_request(&mut client) else { return };
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/credit") {
                    write_http_json(&mut client, "500 Internal Server Error", r#"{"ok":false,"error":"simulated Tor circuit drop on credit notice"}"#);
                    return;
                }
                let mut parts = first_line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("POST"), parts.next().unwrap_or("/"));
                if let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", target_port)) {
                    let forward = format!(
                        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = upstream.write_all(forward.as_bytes());
                    let _ = upstream.write_all(&body);
                    let mut reply = Vec::new();
                    let _ = upstream.read_to_end(&mut reply);
                    let _ = client.write_all(&reply);
                }
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn bc_quote_req(usdc: &str, to: &str, url: &str, b_addr: &str, fee: &str, retry: Option<&str>) -> Value {
    let mut bc = json!({
        "mode": "public_broadcaster",
        "broadcaster": {"url": url, "railgunAddress": b_addr, "feeToken": usdc, "feeAmount": fee, "maxFeeCap": "250000"}
    });
    if let Some(k) = retry {
        bc["retryRecoveryKey"] = json!(k);
    }
    json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": to}, "broadcast": bc})
}

fn ai_quote_req(usdc: &str, target: &str) -> Value {
    json!({
        "op": "private_ai_fund_quote", "target": target, "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC", "sourceTokenAddress": usdc, "sourceAmountDecimal": "10",
        "maxSlippageBps": 50, "requireIsolatedTorCircuit": true
    })
}

fn ai_exec_req(q: &Value) -> Value {
    json!({
        "op": "private_ai_fund_execute", "quoteId": q["quoteId"],
        "exactQuoteSha256": q["exactQuoteSha256"],
        "freshEphemeralAddress": q["freshEphemeralAddress"],
        "isolatedTorCircuitId": q["isolatedTorCircuitId"]
    })
}

fn swap_quote_req(usdc: &str, recipient: Option<String>) -> Value {
    let mut v = json!({
        "op": "private_swap_quote", "sourceChainId": 31337, "destinationChainId": 31337,
        "sellTokenSymbol": "USDC", "sellTokenAddress": usdc, "buyTokenSymbol": "ETH",
        "sellAmountDecimal": "10", "maxSlippageBps": 50, "preferredRail": "cow"
    });
    if let Some(r) = recipient {
        v["recipientAddress"] = json!(r);
    }
    v
}

fn sample_swap_quote_at(now: i64, expires_at: i64) -> (PrivateSwapQuoteRequest, PrivateSwapQuote) {
    let req = PrivateSwapQuoteRequest {
        source_chain_id: 1, destination_chain_id: 1,
        sell_token_symbol: "USDC".into(), sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".into()),
        buy_token_symbol: "ETH".into(), buy_token_address: None, sell_amount_decimal: "2500".into(),
        max_slippage_bps: 50, preferred_rail: Some("cow".into()), recipient_address: None,
    };
    let mut quote = PrivateSwapQuote {
        quote_id: "chaos-swap-q1".into(), rail: "cow".into(), source_chain_id: 1, destination_chain_id: 1,
        sell_token_symbol: "USDC".into(), sell_token_address: req.sell_token_address.clone(),
        buy_token_symbol: "ETH".into(), buy_token_address: None, sell_amount_decimal: "2500".into(),
        expected_buy_amount_decimal: "0.995".into(), min_buy_amount_decimal: "0.990025".into(),
        fee_decimal: "12.5".into(), slippage_bps: 50, price_impact_bps: 15,
        chainlink_oracle: ChainlinkOracleReference {
            feed_address: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419".into(),
            pair_label: "USDC/ETH".into(), reference_rate_decimal: "0.0004".into(),
            updated_at_unix: now - 30, heartbeat_seconds: 3_600, round_id: Some("100".into()),
        },
        isolated_tor_circuit_id: Some("cloak-swap-chaos".into()),
        router_address: Some("0xC92E8bdf79f0507f65a392b0ab4667716BFE0110".into()),
        recipient_address: Some("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed".into()),
        expires_at_unix: expires_at, exact_quote_sha256: String::new(),
    };
    quote.exact_quote_sha256 = compute_swap_quote_sha256(&quote);
    (req, quote)
}

fn sample_ai_quote_at(now: i64, expires_at: i64) -> (PrivateAIFundingQuote, PrivateAIFundingExecuteRequest) {
    let fresh = "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359";
    let mut quote = PrivateAIFundingQuote {
        quote_id: "chaos-ai-q1".into(), target: "veniceBaseUsdc".into(),
        source_chain_id: 1, destination_chain_id: 8_453,
        source_token_symbol: "USDC".into(), source_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".into()),
        source_amount_decimal: "25".into(), destination_token_symbol: "USDC".into(),
        fresh_ephemeral_address: fresh.into(), destination_deposit_address: None, address_index: 0,
        isolated_tor_circuit_id: "cloak-ai-chaos-1".into(),
        route_summary: "Shielded USDC -> Across -> fresh Base ephemeral".into(),
        estimated_ai_credits_usd: "24.75".into(), min_received_decimal: "24.5".into(),
        fee_decimal: "0.25".into(), chainlink_reference_rate_decimal: "1".into(),
        chainlink_oracle: ChainlinkOracleReference {
            feed_address: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6".into(),
            pair_label: "USDC/USD".into(), reference_rate_decimal: "1".into(),
            updated_at_unix: now - 10, heartbeat_seconds: 3_600, round_id: Some("100".into()),
        },
        expires_at_unix: expires_at, exact_quote_sha256: String::new(),
        privacy_guarantees: vec!["Fresh single-use ephemeral address".into()],
        residual_risks: vec!["Timing correlation".into()],
    };
    quote.exact_quote_sha256 = compute_ai_fund_quote_sha256(&quote);
    let exec = PrivateAIFundingExecuteRequest {
        quote_id: quote.quote_id.clone(), exact_quote_sha256: quote.exact_quote_sha256.clone(),
        fresh_ephemeral_address: fresh.into(), isolated_tor_circuit_id: quote.isolated_tor_circuit_id.clone(),
    };
    (quote, exec)
}

// ============================================================================
// VECTOR 1: Mid-Proof / Mid-Save SIGKILL & .state2 Bit-Flip / Truncation Chaos
// ============================================================================

#[test]
fn chaos_v1_state2_bitflip_and_truncation_matrix_fail_closed() {
    let folder = Folder::new("chaos-v1-bitflip");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"].as_str().unwrap().to_owned();
    let (phrase_b, _, addr_b, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "v1", "50000000");

    let (dead_broadcaster_url, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::TcpReset);
    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let ai_q = engine.ok(ai_quote_req(&usdc, "venice_base_usdc"));
    engine.ok(ai_exec_req(&ai_q));
    let failing_quote = engine.ok(bc_quote_req(&usdc, &addr_b, &dead_broadcaster_url, &broadcaster_addr, "200000", None));
    assert_eq!(engine.err_code(json!({"op": "send", "quote": failing_quote})), "network");
    engine.finish();

    let state_path = find_state2_file(&dir_b);
    let golden_bytes = fs::read(&state_path).unwrap();
    assert!(golden_bytes.starts_with(b"CSW2"));
    assert_eq!(fs::metadata(&state_path).unwrap().permissions().mode() & 0o777, 0o600);

    let assert_corrupt_rejected = |tag: &str, bytes: &[u8]| {
        let attack_dir = folder.join(tag);
        fs::create_dir_all(&attack_dir).unwrap();
        let target = Path::new(&attack_dir).join(state_path.file_name().unwrap());
        fs::write(&target, bytes).unwrap();
        let mut victim = Engine::start();
        let code = victim.err_code(json!({
            "op": "open", "secret": {"phrase": phrase_b},
            "network": test_chain.network(), "stateDirectory": attack_dir
        }));
        assert_eq!(code, "state-unreadable", "{tag} must fail closed");
        assert_eq!(fs::read(&target).unwrap(), bytes, "{tag} must not be silently reset");
        victim.finish();
    };

    for offset in [0, 3, 4, 15, 16, golden_bytes.len() / 2, golden_bytes.len() - 16, golden_bytes.len() - 1] {
        let mut mutated = golden_bytes.clone();
        mutated[offset] ^= 0x80;
        assert_corrupt_rejected(&format!("flip-{offset}"), &mutated);
    }
    for len in [0, 3, 15, 16, golden_bytes.len() / 2, golden_bytes.len() - 1] {
        assert_corrupt_rejected(&format!("trunc-{len}"), &golden_bytes[..len]);
    }

    let mut intact = Engine::start();
    let reopened = intact.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(reopened["pendingRecoveryKeys"].as_array().unwrap().len(), 1);
    assert_eq!(intact.ok(json!({"op": "ephemeral_vaults"}))["vaults"].as_array().unwrap().len(), 1);
    assert_eq!(intact.ok(ai_quote_req(&usdc, "boundless_tempo_usdce"))["addressIndex"], 1);
    intact.finish();
    test_chain.stop();
}

#[test]
fn chaos_v1_real_sigkill_mid_proof_preserves_state_and_recovery_rows() {
    let folder = Folder::new("chaos-v1-sigkill");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"].as_str().unwrap().to_owned();
    let (phrase_b, _, addr_b, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "kill", "50000000");

    let (dead_broadcaster_url, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);
    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let q1 = engine.ok(bc_quote_req(&usdc, &addr_b, &dead_broadcaster_url, &broadcaster_addr, "200000", None));
    assert_eq!(engine.err_code(json!({"op": "send", "quote": q1})), "network");

    let live_url = test_chain.description["broadcasterUrl"].as_str().unwrap();
    // In-flight nullifier protection rejects an unlinked fresh quote while q1's recovery row is active.
    assert_eq!(engine.err_code(bc_quote_req(&usdc, &addr_b, live_url, &broadcaster_addr, "200000", None)), "rejected");
    engine.finish();

    let mut retrying = Engine::start();
    let opened = retrying.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let recovery_key = opened["pendingRecoveryKeys"][0].as_str().unwrap().to_owned();
    let tmp_path = find_state2_file(&dir_b).with_extension("state2.tmp");
    fs::write(&tmp_path, b"CSW2\x00\x01truncated-mid-save").unwrap();

    let live_quote = retrying.ok(bc_quote_req(&usdc, &addr_b, live_url, &broadcaster_addr, "200000", Some(&recovery_key)));
    retrying.send_raw_line(&json!({"op": "send", "quote": live_quote}));
    let saw_proving = (0..8).any(|_| retrying.read_next_json().is_some_and(|m| m["progress"]["step"] == "proving"));
    assert!(saw_proving, "expected proving progress line before SIGKILL");
    retrying.kill();

    let mut recovered = Engine::start();
    let reopened = recovered.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(private(&reopened["snapshot"], &usdc)["available"], "50000000");
    assert_eq!(reopened["pendingRecoveryKeys"].as_array().unwrap().len(), 1);
    recovered.finish();
    test_chain.stop();
}

// ============================================================================
// VECTOR 2: Hostile RPC Quorum, Chainlink Oracle, Broadcaster & Replay Chaos
// ============================================================================

#[test]
fn chaos_v2_hostile_rpc_quorum_chainlink_broadcaster_and_replay() {
    let folder = Folder::new("chaos-v2-hostile");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let anvil_port = test_chain.anvil_port();
    let real_ts = chain.latest_block_timestamp();
    let broadcaster_url = test_chain.description["broadcasterUrl"].as_str().unwrap().to_owned();
    let broadcaster_addr = test_chain.description["broadcasterAddress"].as_str().unwrap().to_owned();
    let (phrase_b, owner_b, addr_b, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "v2", "60000000");

    // 2A & 2B: RPC quorum tip drift (+33 > 32) and balance disagreement fail closed.
    let (honest_rpc, _s1) = spawn_chaos_rpc_proxy(anvil_port, ChaosRpcPolicy::default());
    for (tag, policy) in [
        ("drift", ChaosRpcPolicy { block_number_delta: Some(33), ..Default::default() }),
        ("bal-lie", ChaosRpcPolicy { spoof_balance_hex: Some("0x56bc75e2d63100000".into()), ..Default::default() }),
    ] {
        let (bad_rpc, _s) = spawn_chaos_rpc_proxy(anvil_port, policy);
        let mut e = Engine::start();
        e.open(
            json!({"phrase": phrase_b}),
            json!({"chainID": 31337, "rpc": format!("http://127.0.0.1:{honest_rpc}"), "rpcs": [format!("http://127.0.0.1:{bad_rpc}")], "testChain": test_chain.description}),
            &folder.join(tag),
        );
        assert_eq!(e.err_code(json!({"op": "sync"})), "network", "{tag} must fail quorum");
        e.finish();
    }

    // 2C: Hostile Chainlink oracle payloads targeting ETH/USD feed.
    let eth_usd_feed = test_chain.description["ethUsdFeed"].as_str().unwrap().to_ascii_lowercase();
    for (label, tuple) in [
        ("zero-price", (10, 0, real_ts, real_ts, 10)),
        ("negative-price", (10, -100_000_000, real_ts, real_ts, 10)),
        ("incomplete-round", (10, 250_000_000_000, real_ts, real_ts, 9)),
        ("stale-round", (10, 250_000_000_000, real_ts - 90_000, real_ts - 90_000, 10)),
        ("future-skewed-round", (10, 250_000_000_000, real_ts + 300, real_ts + 300, 10)),
    ] {
        let (bad_rpc, _s) = spawn_chaos_rpc_proxy(
            anvil_port,
            ChaosRpcPolicy { chainlink_round_overrides: vec![(eth_usd_feed.clone(), tuple)], ..Default::default() },
        );
        let mut e = Engine::start();
        e.open(
            json!({"phrase": phrase_b}),
            json!({"chainID": 31337, "rpc": format!("http://127.0.0.1:{bad_rpc}"), "testChain": test_chain.description}),
            &folder.join(&format!("oracle-{label}")),
        );
        assert_eq!(e.err_code(swap_quote_req(&usdc, None)), "rejected", "hostile oracle ({label}) must fail");
        e.finish();
    }

    // 2D: Abusive fee cap + hung broadcaster -> RecoveryRow -> alternate retry succeeds once -> replay refused.
    let (http500_broadcaster, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);
    let mut e_bc = Engine::start();
    e_bc.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(e_bc.err_code(bc_quote_req(&usdc, &addr_b, &broadcaster_url, &broadcaster_addr, "300000", None)), "rejected");
    let q_fail = e_bc.ok(bc_quote_req(&usdc, &addr_b, &http500_broadcaster, &broadcaster_addr, "200000", None));
    assert_eq!(e_bc.err_code(json!({"op": "send", "quote": q_fail})), "network");
    e_bc.kill();

    let mut e_retry = Engine::start();
    let reopened = e_retry.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let recovery_key = reopened["pendingRecoveryKeys"][0].as_str().unwrap().to_owned();
    let q_retry = e_retry.ok(bc_quote_req(&usdc, &addr_b, &broadcaster_url, &broadcaster_addr, "200000", Some(&recovery_key)));
    e_retry.ok(json!({"op": "send", "quote": q_retry}));
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(
        e_retry.err_code(bc_quote_req(&usdc, &addr_b, &broadcaster_url, &broadcaster_addr, "200000", Some(&recovery_key))),
        "invalid-request"
    );

    // 2E: Tampered exactQuoteSha256 & cross-restart replay protection.
    let swap_q = e_retry.ok(swap_quote_req(&usdc, Some(THIRD.to_checksum(None))));
    let (swap_qid, swap_sha) = (swap_q["quoteId"].as_str().unwrap().to_owned(), swap_q["exactQuoteSha256"].as_str().unwrap().to_owned());
    let mut flipped_sha = swap_sha.clone();
    flipped_sha.replace_range(0..1, if flipped_sha.starts_with('a') { "b" } else { "a" });
    assert_eq!(e_retry.err_code(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": flipped_sha})), "rejected");
    e_retry.ok(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": swap_sha}));
    e_retry.finish();

    let mut e_restart = Engine::start();
    e_restart.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(e_restart.err_code(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": swap_sha})), "rejected");
    e_restart.finish();
    drop(chain);
    test_chain.stop();
}

// ============================================================================
// VECTOR 3: Stale / Future-Skewed / Expired Quote Boundary Chaos
// ============================================================================

#[test]
fn chaos_v3_expired_stale_and_future_skewed_boundaries_rejected() {
    let now = 1_800_000_000i64;
    let main_eoa = address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
    let (req, valid_swap) = sample_swap_quote_at(now, now + 180);

    assert!(verify_swap_quote(&req, &valid_swap, now, &[]).is_ok());
    assert!(verify_swap_quote(&req, &valid_swap, valid_swap.expires_at_unix, &[]).is_err());
    assert!(verify_swap_quote(&req, &valid_swap, valid_swap.expires_at_unix + 1, &[]).is_err());
    let exec_swap = PrivateSwapExecuteRequest {
        quote_id: valid_swap.quote_id.clone(),
        exact_quote_sha256: valid_swap.exact_quote_sha256.clone(),
        isolated_tor_circuit_id: valid_swap.isolated_tor_circuit_id.clone(),
    };
    assert!(verify_swap_execute(&exec_swap, &valid_swap, valid_swap.expires_at_unix, &[]).is_err());

    for (updated, hb) in [(now - 3601, 3600), (now + 121, 3600), (now - 30, 0)] {
        let mut o = valid_swap.chainlink_oracle.clone();
        o.updated_at_unix = updated;
        o.heartbeat_seconds = hb;
        assert!(verify_oracle_reference(&o, now).is_err());
    }

    let (ai_quote, ai_exec) = sample_ai_quote_at(now, now + 180);
    assert!(verify_ai_fund_execute(&ai_exec, &ai_quote, Some(main_eoa), &[], &[], now).is_ok());
    assert!(verify_ai_fund_execute(&ai_exec, &ai_quote, Some(main_eoa), &[], &[], ai_quote.expires_at_unix).is_err());

    for bad_updated in [now - 3601, now + 121] {
        let mut q = ai_quote.clone();
        q.chainlink_oracle.updated_at_unix = bad_updated;
        q.exact_quote_sha256 = compute_ai_fund_quote_sha256(&q);
        let mut r = ai_exec.clone();
        r.exact_quote_sha256 = q.exact_quote_sha256.clone();
        assert!(verify_ai_fund_execute(&r, &q, Some(main_eoa), &[], &[], now).is_err());
    }
    let mut no_circuit_req = ai_exec;
    no_circuit_req.isolated_tor_circuit_id = "   ".into();
    assert!(verify_ai_fund_execute(&no_circuit_req, &ai_quote, Some(main_eoa), &[], &[], now).is_err());
}

// ============================================================================
// VECTOR 4 & 5 + RED-1..RED-6 REPRO SUITE
// ============================================================================

#[test]
fn chaos_v4_https_proxy_circuit_drop_fails_closed_with_zero_clearnet_leak() {
    let folder = Folder::new("chaos-v4-proxy-drop");
    let (proxy_port, proxy_hits) = spawn_canary_listener();
    let (canary_port, canary_hits) = spawn_canary_listener();

    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    let mut engine = Engine::start_with_env(&[("HTTPS_PROXY", &proxy_url)]);
    let phrase = engine.phrase();
    engine.open(
        json!({"phrase": phrase}),
        json!({"chainID": 1, "rpc": format!("https://127.0.0.1:{canary_port}")}),
        &folder.join("tor-drop"),
    );
    assert_eq!(engine.err_code(json!({"op": "sync"})), "network");
    assert!(proxy_hits.load(Ordering::SeqCst) >= 1);
    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);
    engine.finish();
}

#[test]
fn chaos_v5_ephemeral_sweep_containment_only_0zk_pool_zero_main_eoa_linkage() {
    let folder = Folder::new("chaos-v5-sweep");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let (phrase_b, owner_b, addr_b, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "v5", "40000000");

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let ai_q = engine.ok(ai_quote_req(&usdc, "venice_base_usdc"));
    let eph_addr: Address = ai_q["freshEphemeralAddress"].as_str().unwrap().parse().unwrap();
    assert_ne!(eph_addr, owner_b);
    engine.ok(ai_exec_req(&ai_q));
    assert_eq!(chain.token_balance(test_chain.usdc(), eph_addr), U256::from(9_975_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);

    let priv_before = amount(&private(&engine.ok(json!({"op": "sync"})), &usdc)["available"]);
    let swept = engine.ok(json!({"op": "sweepEphemeral", "addressIndex": 0}));
    assert_eq!(swept["destinationPrivateAddress"], addr_b);
    assert!(swept["destinationPrivateAddress"].as_str().unwrap().starts_with("0zk"));
    assert_eq!(chain.token_balance(test_chain.usdc(), eph_addr), U256::ZERO);
    assert_eq!(chain.token_balance(test_chain.usdc(), owner_b), U256::ZERO);
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert!(amount(&private(&engine.ok(json!({"op": "sync"})), &usdc)["available"]) > priv_before + U256::from(9_900_000u64));

    let swept_eth = engine.ok(json!({"op": "sweepEphemeral", "addressIndex": 0}));
    assert_eq!(swept_eth["destinationPrivateAddress"], addr_b);
    assert_eq!(swept_eth["sweptTokenSymbol"], "ETH");
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(chain.token_balance(test_chain.usdc(), owner_b), U256::ZERO);
    assert_eq!(engine.err_code(json!({"op": "sweepEphemeral", "addressIndex": 0})), "insufficient-funds");
    assert_eq!(chain.transaction_count(owner_b), 0);

    let audit = engine.ok(json!({"op": "privacy_audit"}));
    assert_eq!(audit["mainEoaCollisionCount"], 0);
    assert_eq!(audit["ephemeralReuseCount"], 0);
    assert_eq!(audit["stateFileEncryptedV2"], true);
    assert_eq!(audit["statePermissionsOctal"], "0600");

    engine.finish();
    drop(chain);
    test_chain.stop();
}

#[test]
fn chaos_red1_http_url_must_not_bypass_https_proxy_clearnet_leak() {
    let folder = Folder::new("chaos-red1-http-leak");
    let (proxy_port, _) = spawn_canary_listener();
    let (canary_port, canary_hits) = spawn_canary_listener();
    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    let mut engine = Engine::start_with_env(&[("HTTPS_PROXY", &proxy_url)]);
    let phrase = engine.phrase();
    let open_res = engine.call(&json!({
        "op": "open", "secret": {"phrase": phrase},
        "network": {"chainID": 1, "rpc": format!("http://127.0.0.1:{canary_port}")},
        "stateDirectory": folder.join("leak")
    }));
    if open_res.1.is_ok() {
        let _ = engine.call(&json!({"op": "sync"}));
    }
    engine.finish();
    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn chaos_red2_quorum_block_timestamp_spoof_must_fail_closed() {
    let folder = Folder::new("chaos-red2-ts-spoof");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let anvil_port = test_chain.anvil_port();
    let stale_ts = chain.latest_block_timestamp() - 90_000;
    let stale_overrides = vec![
        (test_chain.description["ethUsdFeed"].as_str().unwrap().to_ascii_lowercase(), (10, 250_000_000_000, stale_ts, stale_ts, 10)),
        (test_chain.description["usdcUsdFeed"].as_str().unwrap().to_ascii_lowercase(), (10, 100_000_000, stale_ts, stale_ts, 10)),
    ];
    let (lying_primary, _s1) = spawn_chaos_rpc_proxy(anvil_port, ChaosRpcPolicy {
        spoof_block_timestamp_delta: Some(-90_000),
        chainlink_round_overrides: stale_overrides.clone(),
        ..Default::default()
    });
    let (honest_secondary, _s2) = spawn_chaos_rpc_proxy(anvil_port, ChaosRpcPolicy {
        chainlink_round_overrides: stale_overrides,
        ..Default::default()
    });
    let mut engine = Engine::start();
    let phrase = engine.phrase();
    engine.open(
        json!({"phrase": phrase}),
        json!({"chainID": 31337, "rpc": format!("http://127.0.0.1:{lying_primary}"), "rpcs": [format!("http://127.0.0.1:{honest_secondary}")], "testChain": test_chain.description}),
        &folder.join("q-ts"),
    );
    let (_, answer) = engine.call(&swap_quote_req(&usdc, None));
    engine.finish();
    drop(chain);
    test_chain.stop();
    assert!(answer.is_err(), "lying primary timestamp spoof must fail closed: {answer:?}");
}

#[test]
fn chaos_red3_unwritable_state_must_block_broadcaster_submit() {
    let folder = Folder::new("chaos-red3-recovery-drop");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"].as_str().unwrap().to_owned();
    let (phrase_b, _, addr_b, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "red3", "30000000");
    let (counting_url, broadcaster_hits) = spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let quote = engine.ok(bc_quote_req(&usdc, &addr_b, &counting_url, &broadcaster_addr, "200000", None));
    let mut guard = ChmodGuard::new();
    guard.set_mode(find_state2_file(&dir_b), 0o400, 0o600);
    guard.set_mode(&dir_b, 0o500, 0o700);
    let _ = engine.call(&json!({"op": "send", "quote": quote}));
    drop(guard);
    engine.finish();
    test_chain.stop();
    assert_eq!(broadcaster_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn chaos_red4_far_future_quote_ttl_must_fail_closed() {
    let now = 1_800_000_000i64;
    let one_year_later = now + 365 * 86_400;
    let main_eoa = address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
    let (swap_req, swap_quote) = sample_swap_quote_at(now, one_year_later);
    assert!(verify_swap_quote(&swap_req, &swap_quote, now, &[]).is_err());
    let (ai_quote, ai_exec) = sample_ai_quote_at(now, one_year_later);
    assert!(verify_ai_fund_execute(&ai_exec, &ai_quote, Some(main_eoa), &[], &[], now).is_err());
}

#[test]
fn chaos_red5_sweep_ephemeral_must_reject_injected_destination_fields() {
    let folder = Folder::new("chaos-red5-sweep-inject");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let (phrase_b, owner_b, _, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "red5", "30000000");

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let ai_q = engine.ok(ai_quote_req(&usdc, "venice_base_usdc"));
    engine.ok(ai_exec_req(&ai_q));
    let code = engine.err_code(json!({
        "op": "sweepEphemeral", "addressIndex": 0,
        "destination": owner_b.to_checksum(None), "to": THIRD.to_checksum(None)
    }));
    engine.finish();
    test_chain.stop();
    assert_eq!(code, "invalid-request");
}

#[test]
fn chaos_red6_ai_fund_midflight_credit_drop_must_not_strand_ephemeral_vault() {
    let folder = Folder::new("chaos-red6-stranded-vault");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let (phrase_b, _, _, dir_b) = seed_zero_eth_shielded_wallet(&test_chain, &folder, "red6", "30000000");

    let mut custom_desc = test_chain.description.clone();
    custom_desc["aiFundUrl"] = json!(spawn_dropping_credit_proxy(test_chain.description["aiFundUrl"].as_str().unwrap()));
    let custom_net = json!({"chainID": 31337, "rpc": custom_desc["rpc"], "testChain": custom_desc});

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), custom_net.clone(), &dir_b);
    let ai_q = engine.ok(ai_quote_req(&usdc, "venice_base_usdc"));
    let eph_addr: Address = ai_q["freshEphemeralAddress"].as_str().unwrap().parse().unwrap();
    assert!(engine.call(&ai_exec_req(&ai_q)).1.is_err());
    assert_eq!(chain.token_balance(test_chain.usdc(), eph_addr), U256::from(9_975_000u64));
    engine.finish();

    let mut restarted = Engine::start();
    restarted.open(json!({"phrase": phrase_b}), custom_net, &dir_b);
    let vaults = restarted.ok(json!({"op": "ephemeral_vaults"}));
    restarted.finish();
    drop(chain);
    test_chain.stop();
    assert_eq!(vaults["vaults"].as_array().unwrap().len(), 1);
}
