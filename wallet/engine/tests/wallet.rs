//! Drives the real `cloak-wallet` binary over stdin/stdout NDJSON against the real
//! `cloak-wallet-testchain` binary.

mod support;

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

use alloy::{
    primitives::{Address, U256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use serde_json::{Value, json};
use support::{
    Chain, Engine, Folder, TEST_PHRASE, THIRD, TestChain, UNREACHABLE, amount, find_state2_file,
    private, public_eth, public_usdc, quote_and_send, read_http_request, viewing_key,
    write_http_json,
};

fn between(progress: &[(Duration, Value)], from: &str, to: &str) -> f64 {
    let at = |step: &str| {
        progress
            .iter()
            .find(|(_, line)| line["step"] == step)
            .unwrap_or_else(|| panic!("no {step} step"))
            .0
    };
    (at(to) - at(from)).as_secs_f64()
}

#[allow(clippy::too_many_arguments)]
fn bc_quote(
    action: Value,
    url: &str,
    addr: &str,
    usdc: &str,
    fee: &str,
    cap: &str,
    retry_key: Option<&str>,
    fallbacks: Option<Value>,
) -> Value {
    let mut b = json!({"url": url, "railgunAddress": addr, "feeToken": usdc, "feeAmount": fee, "maxFeeCap": cap});
    if let Some(fb) = fallbacks {
        b["fallbackBroadcasters"] = fb;
    }
    let mut bc = json!({"mode": "public_broadcaster", "broadcaster": b});
    if let Some(k) = retry_key {
        bc["retryRecoveryKey"] = json!(k);
    }
    json!({"op": "quote", "action": action, "broadcast": bc})
}

#[allow(clippy::too_many_arguments)]
fn hw_derive_req(
    vendor: &str,
    model: &str,
    transport: &str,
    fw: &str,
    app: Option<&str>,
    addr: &str,
    sig: &str,
    disc: bool,
) -> Value {
    let mut v = json!({
        "op": "hardware_derive_wallet", "vendor": vendor, "model": model, "transport": transport,
        "firmwareVersion": fw, "accountIndex": 0, "deviceAddress": addr,
        "signatureHex": sig, "disclosureAcknowledged": disc
    });
    if let Some(a) = app {
        v["appVersion"] = json!(a);
    }
    v
}

#[test]
fn deposit_send_withdraw_restart_view_and_damage() {
    let folder = Folder::new("flows");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let weth = test_chain.description["weth"].as_str().unwrap().to_owned();
    let mut engine = Engine::start();

    // 1. New phrase, open, faucet.
    let phrase = engine.phrase();
    assert_eq!(phrase.split(' ').count(), 12);
    let opened = engine.open(json!({"phrase": phrase}), test_chain.network(), &folder.join("a"));
    assert_eq!(opened["canSend"], true);
    assert_eq!(opened["snapshot"], Value::Null);
    let (progress, answer) = engine.call(&json!({"op": "sync"}));
    answer.unwrap();
    assert!(!progress.is_empty() && progress.iter().all(|(_, l)| l["target"].is_u64()));
    let funded = engine.ok(json!({"op": "faucet"}));
    assert_eq!(public_eth(&funded), U256::from(10_000_000_000_000_000_000u128));
    assert_eq!(public_usdc(&funded), U256::from(1_000_000_000u64));
    assert_eq!(funded["public"][1]["token"], usdc);
    assert_eq!(funded["private"], json!([{"token": usdc, "symbol": "USDC", "decimals": 6, "available": "0", "pending": "0"}]));

    // 2. Deposit 100 USDC: approval + shield.
    let (quote, sent, progress) = quote_and_send(&mut engine, json!({"kind": "deposit", "token": usdc, "amount": "100000000"}));
    assert_eq!((&quote["protocolFee"], &quote["arrives"]), (&json!("250000"), &json!("99750000")));
    assert_eq!(quote["transactions"].as_array().unwrap().len(), 2);
    assert_eq!(sent["transactions"].as_array().unwrap().len(), 2);
    let steps: Vec<_> = progress.iter().map(|(_, l)| l["step"].clone()).collect();
    assert_eq!(steps, [json!("sending"), json!("confirming")]);
    let deposited = &sent["snapshot"];
    assert_eq!(private(deposited, &usdc)["available"], "99750000");
    assert_eq!(public_usdc(deposited), U256::from(900_000_000u64));
    assert!(public_eth(&funded) - public_eth(deposited) <= amount(&quote["networkFee"]));

    // 3. Deposit 1 ETH -> WETH.
    let (quote, sent, _) = quote_and_send(&mut engine, json!({"kind": "deposit", "token": null, "amount": "1000000000000000000"}));
    assert_eq!(quote["arrives"], "997500000000000000");
    assert_eq!(quote["transactions"].as_array().unwrap().len(), 1);
    let wrapped = &sent["snapshot"];
    assert_eq!(private(wrapped, &weth)["available"], "997500000000000000");
    assert_eq!(private(wrapped, &weth)["symbol"], "WETH");
    assert_eq!(wrapped["private"][0]["token"], usdc);
    let spent_eth = public_eth(deposited) - public_eth(wrapped);
    assert!(spent_eth >= U256::from(10u128.pow(18)) && spent_eth <= U256::from(10u128.pow(18)) + amount(&quote["networkFee"]));

    // 4. Send 40 USDC to second wallet.
    let mut second = Engine::start();
    let second_phrase = second.phrase();
    let second_opened = second.open(json!({"phrase": second_phrase}), test_chain.network(), &folder.join("b"));
    let (quote, sent, progress) = quote_and_send(
        &mut engine,
        json!({"kind": "send", "token": usdc, "amount": "40000000", "to": second_opened["privateAddress"]}),
    );
    assert_eq!((&quote["protocolFee"], &quote["arrives"]), (&json!("0"), &json!("40000000")));
    let steps: Vec<_> = progress.iter().map(|(_, l)| l["step"].clone()).collect();
    assert_eq!(steps, [json!("proving"), json!("sending"), json!("confirming")]);
    let _ = between(&progress, "proving", "sending");
    let after_send = &sent["snapshot"];
    assert_eq!(private(after_send, &usdc)["available"], "59750000");
    assert!(public_eth(wrapped) - public_eth(after_send) <= amount(&quote["networkFee"]));
    let received = second.ok(json!({"op": "sync"}));
    assert_eq!(private(&received, &usdc)["available"], "40000000");
    assert_eq!(private(&received, &usdc)["pending"], "0");
    second.finish();

    // 5. Withdraw 20 USDC to THIRD.
    let (quote, sent, progress) = quote_and_send(
        &mut engine,
        json!({"kind": "withdraw", "token": usdc, "amount": "20000000", "to": THIRD.to_checksum(None)}),
    );
    assert_eq!((&quote["protocolFee"], &quote["arrives"]), (&json!("50000"), &json!("19950000")));
    let _ = between(&progress, "proving", "sending");
    let withdrawn = sent["snapshot"].clone();
    assert_eq!(private(&withdrawn, &usdc)["available"], "39750000");
    assert_eq!(chain.token_balance(test_chain.usdc(), THIRD), U256::from(19_950_000u64));

    // 6. Kill, restart offline.
    engine.kill();
    let mut restarted = Engine::start();
    let reopened = restarted.open(json!({"phrase": phrase}), test_chain.unreachable(), &folder.join("a"));
    assert_eq!(reopened["snapshot"], withdrawn);
    assert_eq!(private(&reopened["snapshot"], &usdc)["available"], "39750000");
    assert_eq!(restarted.err_code(json!({"op": "sync"})), "network");
    restarted.finish();

    // 7. Viewing key wallet.
    let mut viewer = Engine::start();
    let viewed = viewer.open(json!({"viewingKey": viewing_key(&phrase)}), test_chain.network(), &folder.join("view"));
    assert_eq!((&viewed["walletID"], &viewed["privateAddress"]), (&opened["walletID"], &opened["privateAddress"]));
    assert_eq!((&viewed["publicAddress"], &viewed["canSend"]), (&Value::Null, &json!(false)));
    let seen = viewer.ok(json!({"op": "sync"}));
    assert_eq!((&seen["private"], &seen["public"]), (&withdrawn["private"], &json!([])));
    assert_eq!(
        viewer.err_code(json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1", "to": opened["privateAddress"]}})),
        "view-only"
    );
    viewer.finish();

    // 9. Opaque v2 state filename + flipped byte rejected.
    let legacy_path = format!(
        "{}/{}-31337-{}.state",
        folder.join("a"),
        opened["walletID"].as_str().unwrap(),
        test_chain.description["instance"].as_str().unwrap()
    );
    assert!(!Path::new(&legacy_path).exists());
    let state = find_state2_file(&folder.join("a"));
    assert!(state.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("tc-")));
    let mut sealed = fs::read(&state).unwrap();
    let mid = sealed.len() / 2;
    sealed[mid] ^= 0x01;
    fs::write(&state, sealed).unwrap();
    let mut damaged = Engine::start();
    assert_eq!(
        damaged.err_code(json!({"op": "open", "secret": {"phrase": phrase}, "network": test_chain.network(), "stateDirectory": folder.join("a")})),
        "state-unreadable"
    );
    damaged.finish();

    drop(chain);
    test_chain.stop();
}

#[test]
fn refusals_send_nothing() {
    let folder = Folder::new("refusals");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let mut engine = Engine::start();
    let phrase = engine.phrase();
    let opened = engine.open(json!({"phrase": phrase}), test_chain.network(), &folder.join("a"));
    let owner: Address = opened["publicAddress"].as_str().unwrap().parse().unwrap();
    let own_address = opened["privateAddress"].clone();
    engine.ok(json!({"op": "faucet"}));
    let (deposited_quote, deposited, _) = quote_and_send(&mut engine, json!({"kind": "deposit", "token": usdc, "amount": "10000000"}));
    let all_eth = public_eth(&deposited["snapshot"]).to_string();
    let before = chain.transaction_count(owner);

    let (code, message) = engine.refused(json!({"op": "send", "quote": deposited_quote}));
    assert_eq!((code.as_str(), message.as_str()), ("rejected", "This quote is out of date. Get a new quote."));

    for (req, expected_code, expected_msg) in [
        (json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "10000000", "to": own_address}}), "insufficient-funds", "Not enough USDC in the private wallet."),
        (json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1000000", "to": "0zk1qyk9nn28x0u3rwn5pknglda68wrn7gw6"}}), "invalid-address", "That address is not a private address."),
        (json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": "0x12345"}}), "invalid-address", "That address is not a public address."),
        (json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "0", "to": own_address}}), "invalid-amount", "The amount must be more than zero."),
        (json!({"op": "quote", "action": {"kind": "deposit", "token": null, "amount": all_eth}}), "insufficient-funds", "Leave some ETH for the network fee."),
    ] {
        let (c, m) = engine.refused(req);
        assert_eq!((c.as_str(), m.as_str()), (expected_code, expected_msg));
    }

    let mut quote = engine.ok(json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1000000", "to": own_address}}));
    quote["action"]["amount"] = json!("50000000");
    assert_eq!(engine.err_code(json!({"op": "send", "quote": quote})), "insufficient-funds");

    let mut quote = engine.ok(json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": THIRD.to_checksum(None)}}));
    assert_eq!((quote["protocolFee"].as_str(), quote["arrives"].as_str()), (Some("2500"), Some("997500")));
    quote["protocolFee"] = json!("0");
    quote["arrives"] = json!("1000000");
    let (c, m) = engine.refused(json!({"op": "send", "quote": quote}));
    assert_eq!((c.as_str(), m.as_str()), ("rejected", "This quote is out of date. Get a new quote."));

    let mut tampered = engine.ok(json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": THIRD.to_checksum(None)}}));
    tampered["action"]["to"] = json!(owner.to_checksum(None));
    let (c, m) = engine.refused(json!({"op": "send", "quote": tampered}));
    assert_eq!((c.as_str(), m.as_str()), ("rejected", "This quote is out of date. Get a new quote."));
    assert_eq!(chain.transaction_count(owner), before);
    engine.finish();

    let mut on_eth = Engine::start();
    on_eth.open(json!({"phrase": phrase}), json!({"chainID": 1, "rpc": UNREACHABLE}), &folder.join("ethereum"));
    assert_eq!(on_eth.err_code(json!({"op": "faucet"})), "not-test-chain");
    on_eth.finish();
    drop(chain);
    test_chain.stop();
}

#[test]
fn gasless_broadcaster_zero_eth_oracle_and_retry_safety() {
    let folder = Folder::new("phase1-gasless");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_url = test_chain.description["broadcasterUrl"].as_str().unwrap().to_owned();
    let broadcaster_addr = test_chain.description["broadcasterAddress"].as_str().unwrap().to_owned();

    let mut wallet_a = Engine::start();
    let phrase_a = wallet_a.phrase();
    wallet_a.open(json!({"phrase": phrase_a}), test_chain.network(), &folder.join("a"));
    wallet_a.ok(json!({"op": "faucet"}));
    quote_and_send(&mut wallet_a, json!({"kind": "deposit", "token": usdc, "amount": "100000000"}));

    let mut wallet_b = Engine::start();
    let phrase_b = wallet_b.phrase();
    let opened_b = wallet_b.open(json!({"phrase": phrase_b}), test_chain.network(), &folder.join("b"));
    let owner_b: Address = opened_b["publicAddress"].as_str().unwrap().parse().unwrap();
    let addr_b = opened_b["privateAddress"].as_str().unwrap().to_owned();

    let mut wallet_c = Engine::start();
    let phrase_c = wallet_c.phrase();
    let opened_c = wallet_c.open(json!({"phrase": phrase_c}), test_chain.network(), &folder.join("c"));
    let addr_c = opened_c["privateAddress"].as_str().unwrap().to_owned();

    quote_and_send(&mut wallet_a, json!({"kind": "send", "token": usdc, "amount": "50000000", "to": addr_b}));
    wallet_a.finish();

    let synced_b = wallet_b.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced_b, &usdc)["available"], "50000000");
    assert_eq!(public_eth(&synced_b), U256::ZERO);
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Abusive broadcaster fee rejected; bad EIP-55 checksum rejected.
    let bad_fee = bc_quote(json!({"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c}), &broadcaster_url, &broadcaster_addr, &usdc, "40000000", "45000000", None, None);
    assert_eq!(wallet_b.err_code(bad_fee), "rejected");
    assert_eq!(
        wallet_b.err_code(json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAEd"}})),
        "invalid-address"
    );

    // Gasless send (20 USDC + 0.20 fee).
    let q_req = bc_quote(json!({"kind": "send", "token": usdc, "amount": "20000000", "to": addr_c}), &broadcaster_url, &broadcaster_addr, &usdc, "200000", "250000", None, None);
    let gasless_quote = wallet_b.ok(q_req);
    assert_eq!(gasless_quote["broadcastMode"], "public_broadcaster");
    assert_eq!(gasless_quote["oracleSanity"]["verified"], true);
    let sent = wallet_b.ok(json!({"op": "send", "quote": gasless_quote}));
    assert_eq!(sent["broadcastMode"], "public_broadcaster");
    assert_eq!(private(&sent["snapshot"], &usdc)["available"], "29800000");
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(private(&wallet_c.ok(json!({"op": "sync"})), &usdc)["available"], "20000000");

    let mut broadcaster_view = Engine::start();
    broadcaster_view.open(json!({"viewingKey": viewing_key(TEST_PHRASE)}), test_chain.network(), &folder.join("broadcaster-view"));
    assert_eq!(private(&broadcaster_view.ok(json!({"op": "sync"})), &usdc)["available"], "200000");

    // Gasless withdraw (10 USDC -> THIRD + 0.20 fee).
    let w_req = bc_quote(json!({"kind": "withdraw", "token": usdc, "amount": "10000000", "to": THIRD.to_checksum(None)}), &broadcaster_url, &broadcaster_addr, &usdc, "200000", "250000", None, None);
    let w_quote = wallet_b.ok(w_req);
    let withdrawn = wallet_b.ok(json!({"op": "send", "quote": w_quote}));
    assert_eq!(private(&withdrawn["snapshot"], &usdc)["available"], "19600000");
    assert_eq!(chain.token_balance(test_chain.usdc(), THIRD), U256::from(9_975_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(private(&broadcaster_view.ok(json!({"op": "sync"})), &usdc)["available"], "400000");
    broadcaster_view.finish();

    // Hung broadcaster persists RecoveryRow; alternate-broadcaster retry succeeds once.
    let f_req = bc_quote(json!({"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c}), &format!("{UNREACHABLE}/submit"), &broadcaster_addr, &usdc, "200000", "250000", None, None);
    let f_quote = wallet_b.ok(f_req);
    assert_eq!(wallet_b.err_code(json!({"op": "send", "quote": f_quote})), "network");
    wallet_b.finish();

    let mut wallet_b_retry = Engine::start();
    let reopened_b = wallet_b_retry.open(json!({"phrase": phrase_b}), test_chain.network(), &folder.join("b"));
    let recovery_keys = reopened_b["pendingRecoveryKeys"].as_array().unwrap();
    assert_eq!(recovery_keys.len(), 1);
    let recovery_key = recovery_keys[0].as_str().unwrap().to_owned();

    let r_req = bc_quote(json!({"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c}), &broadcaster_url, &broadcaster_addr, &usdc, "200000", "250000", Some(&recovery_key), None);
    let r_quote = wallet_b_retry.ok(r_req);
    let retried = wallet_b_retry.ok(json!({"op": "send", "quote": r_quote}));
    assert_eq!(private(&retried["snapshot"], &usdc)["available"], "14400000");
    assert_eq!(private(&wallet_c.ok(json!({"op": "sync"})), &usdc)["available"], "25000000");
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Automatic multi-broadcaster failover with different primary 0zk address.
    assert_ne!(addr_c, broadcaster_addr);
    let fo_req = bc_quote(
        json!({"kind": "send", "token": usdc, "amount": "4000000", "to": addr_c}),
        &format!("{UNREACHABLE}/submit"),
        &addr_c,
        &usdc,
        "200000",
        "250000",
        None,
        Some(json!([{"url": broadcaster_url, "railgunAddress": broadcaster_addr}])),
    );
    let fo_quote = wallet_b_retry.ok(fo_req);
    let fo_sent = wallet_b_retry.ok(json!({"op": "send", "quote": fo_quote}));
    assert_eq!(fo_sent["broadcasterFailoverAttempts"], 1);
    assert_eq!(fo_sent["broadcasterUsedUrl"], broadcaster_url);
    assert_eq!(private(&fo_sent["snapshot"], &usdc)["available"], "10200000");
    assert_eq!(private(&wallet_c.ok(json!({"op": "sync"})), &usdc)["available"], "29000000");
    assert_eq!(chain.transaction_count(owner_b), 0);

    wallet_b_retry.finish();
    wallet_c.finish();
    drop(chain);
    test_chain.stop();
}

#[test]
fn multi_rpc_quorum_and_tampered_artifact_rejection() {
    fn spawn_rpc_proxy(target_port: u16, spoof_block_number: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for incoming in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut client = incoming;
                    let Some((_, body)) = read_http_request(&mut client) else { return };
                    if spoof_block_number
                        && let Ok(req) = serde_json::from_slice::<Value>(&body)
                        && req["method"] == "eth_blockNumber"
                    {
                        write_http_json(&mut client, "200 OK", &json!({"jsonrpc": "2.0", "id": req["id"], "result": "0xdeadbeef"}).to_string());
                        return;
                    }
                    if let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", target_port)) {
                        let fwd = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = upstream.write_all(fwd.as_bytes());
                        let _ = upstream.write_all(&body);
                        let mut reply = Vec::new();
                        let _ = upstream.read_to_end(&mut reply);
                        let _ = client.write_all(&reply);
                    }
                });
            }
        });
        port
    }

    let folder = Folder::new("phase1-quorum");
    let test_chain = TestChain::start(&folder);
    let anvil_port = test_chain.anvil_port();
    let (honest_1, honest_2, lying) = (spawn_rpc_proxy(anvil_port, false), spawn_rpc_proxy(anvil_port, false), spawn_rpc_proxy(anvil_port, true));

    let mut engine = Engine::start();
    let phrase = engine.phrase();
    let opened = engine.open(
        json!({"phrase": phrase}),
        json!({"chainID": 31337, "rpc": format!("http://127.0.0.1:{honest_1}"), "rpcs": [format!("http://127.0.0.1:{honest_2}")], "testChain": test_chain.description}),
        &folder.join("q1"),
    );
    assert_eq!(opened["rpcQuorumCount"], 2);
    engine.ok(json!({"op": "sync"}));
    engine.finish();

    let mut mismatched = Engine::start();
    mismatched.open(
        json!({"phrase": phrase}),
        json!({"chainID": 31337, "rpc": format!("http://127.0.0.1:{honest_1}"), "rpcs": [format!("http://127.0.0.1:{lying}")], "testChain": test_chain.description}),
        &folder.join("q2"),
    );
    assert_eq!(mismatched.err_code(json!({"op": "sync"})), "network");
    mismatched.finish();

    let art_dir = folder.join("art");
    let tampered = Path::new(&art_dir).join("artifacts/railgun/01x01");
    fs::create_dir_all(&tampered).unwrap();
    for f in ["vkey.json.br", "proving_key.bin.br", "wasm.br"] {
        fs::write(tampered.join(f), b"tampered-bytes").unwrap();
    }
    let mut strict = Engine::start();
    let opened_art = strict.ok(json!({
        "op": "open", "secret": {"phrase": phrase}, "network": test_chain.network(),
        "stateDirectory": art_dir, "requirePrewarmedArtifacts": true
    }));
    assert_eq!(opened_art["artifacts"]["ready"], false);
    assert!(opened_art["artifacts"]["missingCircuits"].as_array().unwrap().contains(&json!("railgun/01x01")));
    strict.finish();
    test_chain.stop();
}

#[test]
fn phase2_views_and_phase3_swap_ai_fund_e2e() {
    let folder = Folder::new("phase3-e2e");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let swap_router: Address = test_chain.description["swapRouter"].as_str().unwrap().parse().unwrap();
    let ai_escrow_str = test_chain.description["aiEscrow"].as_str().unwrap().to_owned();
    let ai_escrow: Address = ai_escrow_str.parse().unwrap();

    let mut wallet_a = Engine::start();
    let chain_ids: Vec<u64> = wallet_a.ok(json!({"op": "supported_chains"}))["chains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["chainId"].as_u64().unwrap())
        .collect();
    assert_eq!(chain_ids, vec![1, 42161, 137, 8453, 4217, 5042, 11155111, 31337]);

    let phrase_a = wallet_a.phrase();
    wallet_a.open(json!({"phrase": phrase_a}), test_chain.network(), &folder.join("a"));
    wallet_a.ok(json!({"op": "faucet"}));
    quote_and_send(&mut wallet_a, json!({"kind": "deposit", "token": usdc, "amount": "100000000"}));

    let mut wallet_b = Engine::start();
    let phrase_b = wallet_b.phrase();
    let opened_b = wallet_b.open(json!({"phrase": phrase_b}), test_chain.network(), &folder.join("b"));
    let owner_b: Address = opened_b["publicAddress"].as_str().unwrap().parse().unwrap();
    let addr_b = opened_b["privateAddress"].as_str().unwrap().to_owned();
    quote_and_send(&mut wallet_a, json!({"kind": "send", "token": usdc, "amount": "60000000", "to": addr_b}));
    let act_a = wallet_a.ok(json!({"op": "activity_history"}));
    assert_eq!((&act_a["isEncryptedAtRest"], act_a["entries"].as_array().unwrap().len()), (&json!(true), 2));
    wallet_a.finish();

    assert_eq!(private(&wallet_b.ok(json!({"op": "sync"})), &usdc)["available"], "60000000");
    assert_eq!(chain.transaction_count(owner_b), 0);

    let pool_stats = wallet_b.ok(json!({"op": "pool_stats"}));
    assert_eq!(pool_stats["isDistinctDepositorEstimate"], false);
    let buckets = pool_stats["buckets"].as_array().unwrap();
    assert!(buckets.len() >= 7);
    let usdc_100 = buckets.iter().find(|b| b["tokenSymbol"] == "USDC" && b["bucketAmountDecimal"] == "100").unwrap();
    assert!(usdc_100["depositCount"].as_i64().unwrap() >= 1);
    assert_eq!(wallet_b.ok(json!({"op": "poolStats"}))["chainId"], 31337);

    let notes_arr = wallet_b.ok(json!({"op": "notes_and_utxos"}))["notes"].as_array().unwrap().clone();
    assert_eq!(notes_arr.len(), 1);
    assert!(notes_arr[0]["id"].as_str().unwrap().starts_with("utxo-t"));
    assert_eq!((&notes_arr[0]["amountDecimal"], &notes_arr[0]["lockReason"]["kind"]), (&json!("60"), &json!("spendable")));

    // Private Swap (20 USDC -> ETH) + tampered SHA-256 refusal + replay refusal.
    let swap_recipient_str = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
    let swap_recipient: Address = swap_recipient_str.parse().unwrap();
    let recipient_eth_before = chain.eth_balance(swap_recipient);
    let swap_quote = wallet_b.ok(json!({
        "op": "private_swap_quote", "sourceChainId": 31337, "destinationChainId": 31337,
        "sellTokenSymbol": "USDC", "sellTokenAddress": usdc, "buyTokenSymbol": "ETH",
        "sellAmountDecimal": "20", "maxSlippageBps": 50, "preferredRail": "cow", "recipientAddress": swap_recipient_str
    }));
    let (swap_qid, swap_sha) = (swap_quote["quoteId"].as_str().unwrap().to_owned(), swap_quote["exactQuoteSha256"].as_str().unwrap().to_owned());
    assert_eq!(swap_sha.len(), 64);
    assert!(swap_quote["isolatedTorCircuitId"].as_str().is_some());
    assert_eq!(
        wallet_b.err_code(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": "0".repeat(64)})),
        "rejected"
    );
    assert_eq!(wallet_b.ok(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": swap_sha}))["status"], "confirmed");
    assert_eq!(chain.token_balance(test_chain.usdc(), swap_router), U256::from(19_950_000u64));
    let min_buy_e8 = cloak_wallet::phase3_swap_ai::parse_decimal_to_units(swap_quote["minBuyAmountDecimal"].as_str().unwrap(), 8).unwrap();
    assert!(chain.eth_balance(swap_recipient).saturating_sub(recipient_eth_before) >= U256::from(min_buy_e8) * U256::from(10_000_000_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(wallet_b.err_code(json!({"op": "private_swap_execute", "quoteId": swap_qid, "exactQuoteSha256": swap_sha})), "rejected");

    // 1-Click Private AI Funding #1 (Venice Base USDC).
    let ai_q1 = wallet_b.ok(json!({
        "op": "fund_private_ai_quote", "target": "venice_base_usdc", "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC", "sourceTokenAddress": usdc, "sourceAmountDecimal": "10",
        "maxSlippageBps": 50, "requireIsolatedTorCircuit": true
    }));
    assert_eq!((&ai_q1["target"], &ai_q1["addressIndex"]), (&json!("veniceBaseUsdc"), &json!(0)));
    let eph0_str = ai_q1["freshEphemeralAddress"].as_str().unwrap().to_owned();
    let eph0: Address = eph0_str.parse().unwrap();
    assert_ne!(eph0, owner_b);
    let exec1_req = json!({
        "op": "fund_private_ai_execute", "quoteId": ai_q1["quoteId"],
        "exactQuoteSha256": ai_q1["exactQuoteSha256"], "freshEphemeralAddress": eph0_str,
        "isolatedTorCircuitId": ai_q1["isolatedTorCircuitId"]
    });
    assert_eq!(wallet_b.ok(exec1_req)["status"], "confirmed");
    assert_eq!(chain.token_balance(test_chain.usdc(), eph0), U256::from(9_975_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(
        wallet_b.err_code(json!({
            "op": "private_ai_fund_execute", "quoteId": ai_q1["quoteId"],
            "exactQuoteSha256": ai_q1["exactQuoteSha256"], "freshEphemeralAddress": eph0_str,
            "isolatedTorCircuitId": ai_q1["isolatedTorCircuitId"]
        })),
        "rejected"
    );
    wallet_b.finish();

    // Restart -> 2-hop AI funding #2 -> sweep vault #0 -> notes -> privacy_audit.
    let mut wallet_b2 = Engine::start();
    wallet_b2.open(json!({"phrase": phrase_b}), test_chain.network(), &folder.join("b"));
    let ai_q2 = wallet_b2.ok(json!({
        "op": "private_ai_fund_quote", "target": "boundless_tempo_usdce", "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC", "sourceTokenAddress": usdc, "sourceAmountDecimal": "10",
        "maxSlippageBps": 50, "requireIsolatedTorCircuit": true, "destinationDepositAddress": ai_escrow_str
    }));
    assert_eq!((&ai_q2["target"], &ai_q2["addressIndex"], &ai_q2["destinationDepositAddress"]), (&json!("boundlessTempoUsdce"), &json!(1), &json!(ai_escrow_str)));
    let eph1_str = ai_q2["freshEphemeralAddress"].as_str().unwrap().to_owned();
    let eph1: Address = eph1_str.parse().unwrap();
    assert!(eph1 != eph0 && eph1 != owner_b);
    let ai_exec2 = wallet_b2.ok(json!({
        "op": "private_ai_fund_execute", "quoteId": ai_q2["quoteId"],
        "exactQuoteSha256": ai_q2["exactQuoteSha256"], "freshEphemeralAddress": eph1_str,
        "isolatedTorCircuitId": ai_q2["isolatedTorCircuitId"]
    }));
    assert_eq!((&ai_exec2["status"], &ai_exec2["activationStatus"]), (&json!("confirmed"), &json!("activated")));
    assert!(ai_exec2["activationTxHash"].as_str().is_some_and(|h| h.starts_with("0x")));
    assert_eq!(chain.token_balance(test_chain.usdc(), eph1), U256::ZERO);
    assert_eq!(chain.token_balance(test_chain.usdc(), ai_escrow), U256::from(9_975_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);

    let act_b = wallet_b2.ok(json!({"op": "activity_history"}));
    assert_eq!((&act_b["isEncryptedAtRest"], act_b["entries"].as_array().unwrap().len()), (&json!(true), 3));

    let v_list = wallet_b2.ok(json!({"op": "ephemeral_vaults"}))["vaults"].as_array().unwrap().clone();
    assert_eq!(v_list.len(), 2);
    assert_eq!((&v_list[0]["addressIndex"], &v_list[0]["liveUsdcDecimal"], &v_list[0]["status"], &v_list[0]["activationStatus"]), (&json!(0), &json!("9.975"), &json!("funded"), &json!("funded_ephemeral_only")));
    assert_eq!((&v_list[1]["addressIndex"], &v_list[1]["liveUsdcDecimal"], &v_list[1]["status"], &v_list[1]["activationStatus"], &v_list[1]["destinationDepositAddress"]), (&json!(1), &json!("0"), &json!("activated"), &json!("activated"), &json!(ai_escrow_str)));
    assert!(v_list[1]["activationTxHash"].as_str().is_some());

    let priv_before_sweep = amount(&private(&wallet_b2.ok(json!({"op": "sync"})), &usdc)["available"]);
    let swept = wallet_b2.ok(json!({"op": "sweep_ephemeral", "addressIndex": 0}));
    assert_eq!((&swept["status"], &swept["sweptTokenSymbol"], &swept["sweptAmountDecimal"], &swept["destinationPrivateAddress"]), (&json!("swept"), &json!("USDC"), &json!("9.975"), &json!(addr_b)));
    assert_eq!(chain.token_balance(test_chain.usdc(), eph0), U256::ZERO);
    assert_eq!((chain.transaction_count(owner_b), chain.token_balance(test_chain.usdc(), owner_b)), (0, U256::ZERO));
    assert!(amount(&private(&wallet_b2.ok(json!({"op": "sync"})), &usdc)["available"]) > priv_before_sweep + U256::from(9_900_000u64));

    let vaults_after = wallet_b2.ok(json!({"op": "ephemeralVaults"}));
    assert_eq!((&vaults_after["vaults"][0]["status"], &vaults_after["vaults"][0]["liveUsdcDecimal"], &vaults_after["vaults"][1]["status"]), (&json!("swept"), &json!("0"), &json!("activated")));
    assert!(vaults_after["vaults"][0]["sweepTxHash"].as_str().is_some());

    let notes_after = wallet_b2.ok(json!({"op": "notesAndUtxos"}));
    assert!(notes_after["notes"].as_array().unwrap().iter().any(|n| n["lockReason"]["kind"] == "spent" && n["id"].as_str().unwrap().starts_with("spent-t")));

    let audit = wallet_b2.ok(json!({"op": "privacy_audit"}));
    assert_eq!((&audit["stateFileEncryptedV2"], &audit["statePermissionsOctal"], &audit["opaqueStateFilename"]), (&json!(true), &json!("0600"), &json!(true)));
    assert!(audit["tamperedArtifactPaths"].as_array().unwrap().is_empty());
    assert_eq!((&audit["rpcQuorumAgreed"], &audit["chainlinkLive"], &audit["ethUsdPrice"], &audit["usdcUsdPrice"], &audit["tlsResumptionDisabled"]), (&json!(true), &json!(true), &json!("2500"), &json!("1"), &json!(true)));
    assert_eq!((&audit["ephemeralVaultCount"], &audit["ephemeralReuseCount"], &audit["mainEoaCollisionCount"], &audit["consumedQuoteCount"]), (&json!(2), &json!(0), &json!(0), &json!(3)));

    wallet_b2.finish();
    drop(chain);
    test_chain.stop();
}

#[test]
fn hardware_derived_custody_usb_mock_hid_e2e() {
    let folder = Folder::new("phase4b-hw");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);

    let mock_devices = json!([
        {"deviceId": "usb-ledger-safe-01", "vendor": "ledger", "model": "nano_x", "transport": "usb_hid", "firmwareVersion": "2.2.4", "appVersion": "1.12.0"},
        {"deviceId": "usb-ledger-unsafe-app", "vendor": "ledger", "model": "nano_x", "transport": "usb_hid", "firmwareVersion": "2.2.4", "appVersion": "1.10.4"},
        {"deviceId": "ble-ledger-blocked", "vendor": "ledger", "model": "nano_x", "transport": "bluetooth", "firmwareVersion": "2.2.4", "appVersion": "1.12.0"}
    ]).to_string();

    let mut engine = Engine::start_with_env(&[("CLOAK_WALLET_MOCK_HID_DEVICES", &mock_devices)]);
    let hw = engine.ok(json!({"op": "hardware_devices", "accountIndex": 0}));
    assert_eq!((&hw["usbOnly"], &hw["bluetoothBlocked"], &hw["custodyModel"], &hw["minimumVersions"]["ledgerEthereumApp"]), (&json!(true), &json!(true), &json!("hardware_derived_software"), &json!("1.11.0")));
    let devices = hw["devices"].as_array().unwrap();
    assert_eq!((devices.len(), &devices[0]["versionAllowed"], &devices[1]["versionAllowed"], &devices[2]["versionAllowed"]), (3, &json!(true), &json!(false), &json!(false)));
    assert!(devices[1]["blockReason"].as_str().unwrap().contains("1.11.0"));
    assert!(devices[2]["blockReason"].as_str().unwrap().contains("Bluetooth"));
    let challenge = hw["challengeMessage"].as_str().unwrap().to_owned();
    assert_eq!(challenge, cloak_wallet::hardware::challenge_message(0));

    let hw_signer = PrivateKeySigner::random();
    let hw_addr = hw_signer.address().to_checksum(None);
    let mut sig_bytes = hw_signer.sign_hash_sync(&cloak_wallet::hardware::eip191_hash(&challenge)).unwrap().as_bytes();
    if sig_bytes[64] < 27 {
        sig_bytes[64] += 27;
    }
    let sig_hex = format!("0x{}", hex::encode(sig_bytes));

    for req in [
        hw_derive_req("ledger", "nano_x", "bluetooth", "2.2.4", Some("1.12.0"), &hw_addr, &sig_hex, true),
        hw_derive_req("ledger", "nano_x", "usb_hid", "2.2.4", Some("1.10.4"), &hw_addr, &sig_hex, true),
        hw_derive_req("ledger", "nano_s", "usb_hid", "2.1.0", Some("1.12.0"), &hw_addr, &sig_hex, true),
        hw_derive_req("trezor", "trezor_safe_3", "usb_hid", "2.6.9", None, &hw_addr, &sig_hex, true),
        hw_derive_req("ledger", "nano_x", "usb_hid", "2.2.4", Some("1.12.0"), &hw_addr, &sig_hex, false),
        hw_derive_req("ledger", "nano_x", "usb_hid", "2.2.4", Some("1.12.0"), &THIRD.to_checksum(None), &sig_hex, true),
    ] {
        assert_eq!(engine.err_code(req), "rejected");
    }

    let mut valid_req = hw_derive_req("ledger", "nano_x", "usb_hid", "2.2.4", Some("1.12.0"), &hw_addr, &sig_hex, true);
    valid_req["op"] = json!("hardwareDeriveWallet");
    let derived = engine.ok(valid_req);
    let (derived_phrase, derived_id, derived_0zk) = (
        derived["phrase"].as_str().unwrap().to_owned(),
        derived["walletID"].as_str().unwrap().to_owned(),
        derived["privateAddress"].as_str().unwrap().to_owned(),
    );
    assert_eq!(derived["custodyModel"], "hardware_derived_software");
    assert!(derived_0zk.starts_with("0zk"));

    let opened = engine.open(json!({"phrase": derived_phrase}), test_chain.network(), &folder.join("hw-a"));
    assert_eq!((&opened["walletID"], &opened["privateAddress"]), (&json!(derived_id), &json!(derived_0zk)));
    engine.ok(json!({"op": "faucet"}));
    let (_, sent, _) = quote_and_send(&mut engine, json!({"kind": "deposit", "token": usdc, "amount": "50000000"}));
    assert_eq!(private(&sent["snapshot"], &usdc)["available"], "49875000");
    engine.finish();

    let mut recovered = Engine::start();
    let rederived = recovered.ok(json!({
        "op": "hardware_derive_seed", "vendor": "ledger", "model": "stax", "transport": "usb_hid",
        "firmware_version": "1.4.0", "app_version": "1.12.0", "account_index": 0,
        "device_address": hw_addr, "signature_hex": sig_hex, "disclosure_acknowledged": true
    }));
    assert_eq!((&rederived["walletID"], &rederived["privateAddress"]), (&json!(derived_id), &json!(derived_0zk)));
    recovered.open(json!({"phrase": rederived["phrase"]}), test_chain.network(), &folder.join("hw-recovered"));
    assert_eq!(private(&recovered.ok(json!({"op": "sync"})), &usdc)["available"], "49875000");
    recovered.finish();
    test_chain.stop();
}

#[test]
#[ignore = "reads Ethereum mainnet through public services"]
fn mainnet_viewing_key_sync() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/mainnet-demo-wallet.json")).unwrap();
    let folder = Folder::new("mainnet");
    let network = json!({"chainID": fixture["chainID"], "rpc": "https://ethereum-rpc.publicnode.com"});
    let secret = json!({"viewingKey": fixture["viewingKey"]});
    let mut engine = Engine::start();
    let opened = engine.open(secret.clone(), network.clone(), &folder.join("state"));
    let mut snapshot = Value::Null;
    for round in 1..=2 {
        let began = Instant::now();
        let (progress, answer) = engine.call(&json!({"op": "sync"}));
        let took = began.elapsed();
        let times: Vec<Duration> = std::iter::once(Duration::ZERO).chain(progress.iter().map(|(at, _)| *at)).chain(std::iter::once(took)).collect();
        let silence = times.windows(2).map(|p| (p[1] - p[0]).as_secs_f64()).fold(0.0, f64::max);
        println!("sync {round}: {:.1} s, {} progress lines, longest silence {silence:.1} s", took.as_secs_f64(), progress.len());
        snapshot = answer.unwrap_or_else(|(c, m)| panic!("sync {round}: {c}: {m}"));
    }
    let state = folder.join(&format!("state/{}-1.state", opened["walletID"].as_str().unwrap()));
    println!("state file: {} bytes", fs::metadata(state).unwrap().len());
    engine.finish();

    let mut again = Engine::start();
    let reopened = again.open(secret, network, &folder.join("state"));
    assert_eq!(reopened["snapshot"], snapshot);
    again.finish();
}
