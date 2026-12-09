//! Live Anvil State-Fork Proofs for Privacy Pools v2 Gate 1 (Sepolia `11155111`)
//! and Phase 2 (Base Mainnet `8453`: `ppUSDC` -> Disjoint Zero-ETH Ephemeral EOA -> x402 EIP-3009 & Permit2).

mod support;

use std::{fs, path::Path, time::Duration};

use alloy::{
    primitives::{Address, TxKind, U256, keccak256},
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
    privacy_pools_phase2::{
        BASE_PERMIT2_ADDRESS, BASE_PERMIT2_DOMAIN_SEPARATOR_HEX, BASE_PP_USDC_ADDRESS,
        BASE_USDC_ADDRESS, BASE_USDC_DOMAIN_SEPARATOR_HEX, DEFAULT_MAX_TURN_MICRO_USD,
        Phase2AiTarget, Phase2HandoffPlanRequest, X402PaymentScheme, base_permit2_domain_separator,
        base_usdc_domain_separator, build_phase2_handoff_plan, sign_base_permit2_upto,
        sign_base_usdc_eip3009,
    },
    privacy_pools_tx::{BuildSignedTxRequest, build_and_sign_eip1559_tx},
};
use serde_json::{Value, json};
use support::{
    BASE_PUBLIC_RPC, EnvGuard, SEPOLIA_PUBLIC_RPC, base_fork_rpc_url, circuit_files_json, curl_rpc,
    default_pp_cache_dir, encode_erc20_word_call, find_node_bin, fork_max_fee, parse_u256_hex,
    parse_u64_hex, sign_eip1559_raw, sign_pp_derivation, spawn_anvil_fork, spawn_connect_proxy,
    temp_dir, wait_for_mined_receipt, worker_script_path,
};

const COINBASE_BASE_USDC_HOLDER: &str = "0x3304E22DDaa22bCdC5fCa2269b418046aE7b566A";

fn eth_call_str(rpc: &str, to: &str, data: &str) -> String {
    curl_rpc(rpc, "eth_call", json!([{"to": to, "data": data}, "latest"])).unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn eth_bal(rpc: &str, addr: &str) -> U256 {
    parse_u256_hex(curl_rpc(rpc, "eth_getBalance", json!([addr, "latest"])).unwrap()["result"].as_str().unwrap())
}

fn erc20_bal(rpc: &str, token: &str, owner: Address) -> U256 {
    let data = format!("0x{}", hex::encode(encode_erc20_word_call([0x70, 0xa0, 0x82, 0x31], owner, None)));
    parse_u256_hex(&eth_call_str(rpc, token, &data))
}

fn sign_call(signer: &PrivateKeySigner, chain_id: u64, nonce: u64, to: Address, data: Vec<u8>, gas: u64, max_fee: u128) -> String {
    sign_eip1559_raw(signer, chain_id, nonce, TxKind::Call(to), U256::ZERO, data, gas, max_fee, (max_fee / 10).max(1)).1
}

#[tokio::test]
async fn gate1_sepolia_live_fork_real_groth16_deposit_mined_onchain_and_relayer_quote() {
    let fork = spawn_anvil_fork(SEPOLIA_PUBLIC_RPC, 11_155_111);
    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();

    let vcode = curl_rpc(&fork.rpc_url, "eth_getCode", json!([sepolia.deposit_verifier, "latest"])).unwrap()["result"].as_str().unwrap().to_owned();
    assert_eq!(format!("{:#x}", keccak256(hex::decode(vcode.trim_start_matches("0x")).unwrap())), sepolia.deposit_verifier_codehash);

    let signer = PrivateKeySigner::random();
    let depositor_hex = signer.address().to_checksum(None);
    curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([depositor_hex, "0x4563918244f40000"])).unwrap();

    let (proxy_port, _) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy.allow_url(BrokerRole::PpRpc, SEPOLIA_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url).unwrap();
    policy.allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud").unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let cache = VerifiedArtifactCache::new(default_pp_cache_dir("ppv2-gate1-cache"), vec!["https://gateway.pinata.cloud/ipfs".into()]).unwrap();
    let dep_files = cache.ensure_circuit(CeremonyTier::SepoliaStaging, "deposit", "gate1-dep-cache", &mut broker).await.unwrap();

    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-gate1-worker.stderr.log");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&find_node_bin(), &worker_script_path(), log_path).unwrap();
    let (sig_hex, _, addr_hash_hex) = sign_pp_derivation(&signer);
    worker.call("derive_account", json!({"signature": sig_hex, "signerAddress": depositor_hex, "addressHash": addr_hash_hex, "revocableKeyIndex": "0x0"}), &mut broker).await.unwrap();

    let deposit_wei: u128 = 50_000_000_000_000_000;
    let unique_secret = format!("0x00{}", hex::encode(&keccak256(signer.address().as_slice()).as_slice()[1..]));
    let dep_res = worker.call("prove_and_encode_deposit", json!({
        "circuitFiles": circuit_files_json(&dep_files),
        "witness": {
            "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "value": format!("0x{deposit_wei:x}"), "context": "auto",
            "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "depositSecret": unique_secret,
        },
        "noteData": {"hint": "0x0000000000000000000000000000000000000000000000000000000000000001", "data": "0x1234"},
        "aspCiphertext": "0x5678",
        "verifyOnChain": {"rpcUrl": SEPOLIA_PUBLIC_RPC, "verifierAddress": sepolia.deposit_verifier, "opId": "gate1-live-verifier"}
    }), &mut broker).await.unwrap();
    assert_eq!((&dep_res["localVerified"], &dep_res["onChainVerified"]), (&json!(true), &json!(true)));

    let vault_before = eth_bal(&fork.rpc_url, sepolia.pool_vault);
    let signed_dep = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
        chain_id: 11_155_111, to: sepolia.entrypoint.into(), calldata_hex: dep_res["calldata"].as_str().unwrap().into(),
        value_wei: deposit_wei.to_string(), nonce: 0, gas_limit: 1_500_000,
        max_fee_per_gas_wei: fork_max_fee(&fork.rpc_url), max_priority_fee_per_gas_wei: 1_000_000_000, allow_mainnet_signing: false,
    }, &signer).unwrap();

    let send_resp = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([signed_dep.raw_tx_hex])).unwrap();
    assert!(send_resp.get("error").is_none(), "Sepolia deposit failed: {send_resp}");
    let mined_hash = send_resp["result"].as_str().unwrap().to_owned();
    assert_eq!(mined_hash.to_ascii_lowercase(), signed_dep.tx_hash.to_ascii_lowercase());

    let receipt = wait_for_mined_receipt(&fork.rpc_url, &mined_hash);
    assert_eq!(receipt["status"].as_str(), Some("0x1"));
    assert!(!receipt["logs"].as_array().unwrap().is_empty());
    assert_eq!(eth_bal(&fork.rpc_url, sepolia.pool_vault) - vault_before, U256::from(deposit_wei));

    let dir = temp_dir("cloak-gate1-vault");
    let store = PrivacyPoolsVaultStore::new(&dir, 11_155_111, &[0x71; 32]).unwrap();
    store.save(&PrivacyPoolsVaultState {
        chain_id: 11_155_111, verifier_codehash_verified: true,
        notes: vec![PrivacyPoolsNoteRecord {
            commitment: dep_res["pubSignals"][0].as_str().unwrap().into(), nullifier: "0x01".into(), label: "0x02".into(),
            asset_symbol: "ETH".into(), pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".into(),
            amount_raw: deposit_wei, status: PrivacyPoolsNoteStatus::AspScreeningPending,
            deposit_tx_hash: Some(mined_hash.clone()), created_at_unix: 1_796_600_000,
        }],
        ..Default::default()
    }).unwrap();
    let reloaded = store.load().unwrap().expect("CSW2 vault reload");
    assert_eq!((reloaded.notes[0].status, reloaded.notes[0].deposit_tx_hash.as_deref()), (PrivacyPoolsNoteStatus::AspScreeningPending, Some(mined_hash.as_str())));

    let quote = worker.call("fetch_live_relayer_quote", json!({
        "relayerBaseUrl": sepolia.relayer_base_url, "chainId": 11_155_111, "kind": "relayed_withdraw",
        "asset": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", "amount": deposit_wei.to_string(),
        "recipient": depositor_hex, "inputs": 1, "outputs": 1, "opId": "gate1-relayer-quote"
    }), &mut broker).await.unwrap();
    assert!(quote["processor"].as_str().unwrap().starts_with("0x"));
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn phase2_base_live_fork_ppusdc_to_zero_eth_ephemeral_eoa_x402_eip3009_and_permit2() {
    let fork = spawn_anvil_fork(&base_fork_rpc_url(), 8_453);
    let manifests = frozen_chain_manifests();
    let base = manifests.iter().find(|m| m.chain_id == 8_453).unwrap();

    let usdc_dom = eth_call_str(&fork.rpc_url, BASE_USDC_ADDRESS, "0x3644e515");
    assert_eq!(usdc_dom.as_str(), BASE_USDC_DOMAIN_SEPARATOR_HEX);
    assert_eq!(format!("{:#x}", base_usdc_domain_separator()), usdc_dom);
    let permit2_dom = eth_call_str(&fork.rpc_url, BASE_PERMIT2_ADDRESS, "0x3644e515");
    assert_eq!(permit2_dom.as_str(), BASE_PERMIT2_DOMAIN_SEPARATOR_HEX);
    assert_eq!(format!("{:#x}", base_permit2_domain_separator()), permit2_dom);
    let live_rate: u128 = parse_u256_hex(&eth_call_str(&fork.rpc_url, BASE_PP_USDC_ADDRESS, "0x3ba0b9a9")).try_into().unwrap();
    assert!(live_rate >= 1_000_000);
    let pv_code = curl_rpc(&fork.rpc_url, "eth_getCode", json!([base.deposit_verifier, "latest"])).unwrap()["result"].as_str().unwrap().to_owned();
    assert_eq!(format!("{:#x}", keccak256(hex::decode(pv_code.trim_start_matches("0x")).unwrap())), base.deposit_verifier_codehash);

    let (proxy_port, _) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy.allow_url(BrokerRole::PpRpc, BASE_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, base.relayer_base_url).unwrap();
    policy.allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud").unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let cache = VerifiedArtifactCache::new(default_pp_cache_dir("ppv2-base-cache"), vec!["https://gateway.pinata.cloud/ipfs".into()]).unwrap();
    let prod_dep_files = cache.ensure_circuit(CeremonyTier::Production, "deposit", "phase2-base-prod-dep-cache", &mut broker).await.unwrap();
    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-phase2-base-worker.stderr.log");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&find_node_bin(), &worker_script_path(), log_path).unwrap();

    let base_deposit_wei: u128 = 10_000_000_000_000_000;
    let prod_dep_res = worker.call("prove_and_encode_deposit", json!({
        "circuitFiles": circuit_files_json(&prod_dep_files),
        "witness": {
            "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "value": format!("0x{base_deposit_wei:x}"), "context": "auto",
            "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "depositSecret": "0x00abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234567",
        },
        "noteData": {"hint": "0x0000000000000000000000000000000000000000000000000000000000000002", "data": "0xabcd"},
        "aspCiphertext": "0xef01",
        "verifyOnChain": {"rpcUrl": BASE_PUBLIC_RPC, "verifierAddress": base.deposit_verifier, "opId": "phase2-base-live-verifier"}
    }), &mut broker).await.unwrap();
    assert_eq!((&prod_dep_res["localVerified"], &prod_dep_res["onChainVerified"]), (&json!(true), &json!(true)));
    let prod_dep_calldata = prod_dep_res["calldata"].as_str().unwrap().to_owned();

    let (main_eoa, ephemeral, facilitator, pay_to) = (PrivateKeySigner::random(), PrivateKeySigner::random(), PrivateKeySigner::random(), PrivateKeySigner::random().address());
    let (usdc_addr, permit2_addr): (Address, Address) = (BASE_USDC_ADDRESS.parse().unwrap(), BASE_PERMIT2_ADDRESS.parse().unwrap());
    let base_dep_max_fee = fork_max_fee(&fork.rpc_url);

    let mut base_dep_req = BuildSignedTxRequest {
        chain_id: 8_453, to: base.entrypoint.into(), calldata_hex: prod_dep_calldata,
        value_wei: base_deposit_wei.to_string(), nonce: 0, gas_limit: 1_500_000,
        max_fee_per_gas_wei: base_dep_max_fee, max_priority_fee_per_gas_wei: (base_dep_max_fee / 10).max(1), allow_mainnet_signing: false,
    };
    assert_eq!(build_and_sign_eip1559_tx(&base_dep_req, &main_eoa).unwrap_err().place, "pp tx mainnet_locked");

    curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([main_eoa.address().to_checksum(None), "0xde0b6b3a7640000"])).unwrap();
    let base_vault_before = eth_bal(&fork.rpc_url, base.pool_vault);
    base_dep_req.allow_mainnet_signing = true;
    let signed_base_dep = build_and_sign_eip1559_tx(&base_dep_req, &main_eoa).unwrap();
    let base_dep_hash = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([signed_base_dep.raw_tx_hex])).unwrap()["result"].as_str().unwrap().to_owned();
    assert_eq!(wait_for_mined_receipt(&fork.rpc_url, &base_dep_hash)["status"].as_str(), Some("0x1"));
    assert_eq!(eth_bal(&fork.rpc_url, base.pool_vault) - base_vault_before, U256::from(base_deposit_wei));

    let base_quote = worker.call("fetch_live_relayer_quote", json!({
        "relayerBaseUrl": base.relayer_base_url, "chainId": 8_453, "kind": "relayed_withdraw",
        "asset": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", "amount": base_deposit_wei.to_string(),
        "recipient": ephemeral.address().to_checksum(None), "inputs": 1, "outputs": 1, "opId": "phase2-base-prod-relayer-quote"
    }), &mut broker).await.unwrap();
    assert!(base_quote["processor"].as_str().unwrap().starts_with("0x"));
    assert_eq!(eth_bal(&fork.rpc_url, &ephemeral.address().to_checksum(None)), U256::ZERO);

    let plan = build_phase2_handoff_plan(&Phase2HandoffPlanRequest {
        op_id: "p2_base_fork_1".into(), target: Phase2AiTarget::SurplusBaseUsdc, scheme: X402PaymentScheme::ExactEip3009,
        main_eoa_address: main_eoa.address().to_checksum(None), fresh_ephemeral_address: ephemeral.address().to_checksum(None),
        ephemeral_index: 0, used_ephemeral_addresses: Vec::new(), pay_to_address: pay_to.to_checksum(None),
        facilitator_address: None, pp_usdc_shares_raw: 1_000_000_000_000_000_000,
        live_exchange_rate_micro_usdc_per_share: live_rate, max_slippage_bps: 100,
        x402_amount_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD, max_turn_cap_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD,
        timeout_seconds: 180, has_unsettled_x402_guard: false, base_production_ceremony_verified: true,
    }).unwrap();
    assert!(!plan.requires_ephemeral_eth && plan.min_underlying_out_micro_usdc == (live_rate as u64 * 99) / 100);

    // Fund zero-ETH ephemeral EOA with 1.00 real Base USDC via impersonated whale.
    curl_rpc(&fork.rpc_url, "anvil_impersonateAccount", json!([COINBASE_BASE_USDC_HOLDER])).unwrap();
    curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([COINBASE_BASE_USDC_HOLDER, "0xde0b6b3a7640000"])).unwrap();
    let xfer_data = format!("0x{}", hex::encode(encode_erc20_word_call([0xa9, 0x05, 0x9c, 0xbb], ephemeral.address(), Some(&U256::from(1_000_000u64).to_be_bytes::<32>()))));
    assert!(curl_rpc(&fork.rpc_url, "eth_sendTransaction", json!([{"from": COINBASE_BASE_USDC_HOLDER, "to": BASE_USDC_ADDRESS, "data": xfer_data}])).unwrap().get("error").is_none());
    assert_eq!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, ephemeral.address()), U256::from(1_000_000u64));

    // Sign & settle real Base USDC EIP-3009 ($0.25) from facilitator while ephemeral stays 0 wei ETH!
    let block_ts = parse_u64_hex(curl_rpc(&fork.rpc_url, "eth_getBlockByNumber", json!(["latest", false])).unwrap()["result"]["timestamp"].as_str().unwrap());
    let signed_3009 = sign_base_usdc_eip3009(&ephemeral, pay_to, DEFAULT_MAX_TURN_MICRO_USD, block_ts.saturating_sub(60), block_ts + 300, keccak256(b"cloak-phase2-base-eip3009-nonce-1")).unwrap();
    curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([facilitator.address().to_checksum(None), "0xde0b6b3a7640000"])).unwrap();
    let base_max_fee = fork_max_fee(&fork.rpc_url);
    let settle_hash = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([sign_call(&facilitator, 8_453, 0, usdc_addr, signed_3009.transfer_calldata.clone(), 200_000, base_max_fee)])).unwrap()["result"].as_str().unwrap().to_owned();
    assert_eq!(wait_for_mined_receipt(&fork.rpc_url, &settle_hash)["status"].as_str(), Some("0x1"));
    assert_eq!(eth_bal(&fork.rpc_url, &ephemeral.address().to_checksum(None)), U256::ZERO);
    assert_eq!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, pay_to), U256::from(250_000u64));
    assert_eq!(erc20_bal(&fork.rpc_url, BASE_USDC_ADDRESS, ephemeral.address()), U256::from(750_000u64));

    // Replay of same EIP-3009 nonce MUST revert.
    let replay_resp: Value = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([sign_call(&facilitator, 8_453, 1, usdc_addr, signed_3009.transfer_calldata, 200_000, base_max_fee)])).unwrap();
    if let Some(h) = replay_resp["result"].as_str() {
        assert_eq!(wait_for_mined_receipt(&fork.rpc_url, h)["status"].as_str(), Some("0x0"));
    }

    // Permit2 approve + signature recovery.
    curl_rpc(&fork.rpc_url, "anvil_setBalance", json!([ephemeral.address().to_checksum(None), "0x2386f26fc10000"])).unwrap();
    let approve_cd = encode_erc20_word_call([0x09, 0x5e, 0xa7, 0xb3], permit2_addr, Some(&U256::from(DEFAULT_MAX_TURN_MICRO_USD).to_be_bytes::<32>()));
    let approve_hash = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([sign_call(&ephemeral, 8_453, 0, usdc_addr, approve_cd, 120_000, base_max_fee)])).unwrap()["result"].as_str().unwrap().to_owned();
    assert_eq!(wait_for_mined_receipt(&fork.rpc_url, &approve_hash)["status"].as_str(), Some("0x1"));
    let allow_cd = format!("0x{}", hex::encode(encode_erc20_word_call([0xdd, 0x62, 0xed, 0x3e], ephemeral.address(), Some(permit2_addr.as_slice()))));
    assert_eq!(parse_u256_hex(&eth_call_str(&fork.rpc_url, BASE_USDC_ADDRESS, &allow_cd)), U256::from(DEFAULT_MAX_TURN_MICRO_USD));

    let permit2_signed = sign_base_permit2_upto(&ephemeral, DEFAULT_MAX_TURN_MICRO_USD, U256::from(123_456_789u64), block_ts + 300, pay_to, facilitator.address(), block_ts.saturating_sub(60)).unwrap();
    let sig_obj = alloy::primitives::Signature::try_from(hex::decode(permit2_signed.signature_hex.trim_start_matches("0x")).unwrap().as_slice()).unwrap();
    assert_eq!(sig_obj.recover_address_from_prehash(&permit2_signed.digest).unwrap(), ephemeral.address());
}
