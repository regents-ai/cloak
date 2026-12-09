//! Privacy Pools v2 Phase 1B Real ABI Encoding, Groth16 Proving, Live Relayer Quote,
//! EIP-1559 Signed Tx Construction, Base `ppUSDC` `PPRouter` Read-Only Verification,
//! and Dev-Only `cloak-wallet` IPC Integration Suite.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use alloy::signers::local::PrivateKeySigner;
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker, SandboxedPrivacyPoolsWorker,
        VerifiedArtifactCache, frozen_chain_manifests,
    },
    privacy_pools_tx::{
        BuildSignedTxRequest, SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES,
        SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING, build_and_sign_eip1559_tx,
    },
    protocol::Reply,
    session::{Report, Session},
};
use serde_json::json;
use support::{
    BASE_PUBLIC_RPC, EnvGuard, SEPOLIA_PUBLIC_RPC, circuit_files_json, default_pp_cache_dir,
    find_node_bin, sign_pp_derivation, spawn_connect_proxy, worker_script_path,
};

#[tokio::test]
async fn phase1b_real_sepolia_deposit_ragequit_transact_abi_eip1559_and_base_pprouter() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);

    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let base = manifests.iter().find(|m| m.chain_id == 8_453).unwrap();

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy.allow_url(BrokerRole::PpRpc, SEPOLIA_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpRpc, BASE_PUBLIC_RPC).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url).unwrap();
    policy.allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud").unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let cache = VerifiedArtifactCache::new(
        default_pp_cache_dir("ppv2-phase1b-cache"),
        vec!["https://gateway.pinata.cloud/ipfs".into()],
    ).unwrap();
    let dep_files = cache.ensure_circuit(CeremonyTier::SepoliaStaging, "deposit", "p1b-dep-cache", &mut broker).await.unwrap();
    let rq_files = cache.ensure_circuit(CeremonyTier::SepoliaStaging, "ragequit", "p1b-rq-cache", &mut broker).await.unwrap();
    let tx_files = cache.ensure_circuit(CeremonyTier::SepoliaStaging, "transact_1x1", "p1b-tx-cache", &mut broker).await.unwrap();

    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-phase1b-worker.stderr.log");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    let signer: PrivateKeySigner = "0x5566778899001122334455667788990011223344556677889900112233445566".parse().unwrap();
    let (sig_hex, owner_addr, addr_hash_hex) = sign_pp_derivation(&signer);
    worker.call("derive_account", json!({"signature": sig_hex, "signerAddress": owner_addr, "addressHash": addr_hash_hex, "revocableKeyIndex": "0x0"}), &mut broker).await.unwrap();

    // 1. Groth16 deposit proof + live Sepolia depositVerifier + signed EIP-1559 tx.
    let dep_res = worker.call("prove_and_encode_deposit", json!({
        "circuitFiles": circuit_files_json(&dep_files),
        "witness": {
            "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "value": "0xde0b6b3a7640000",
            "context": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "depositSecret": "0x00fedcba9876543210fedcba9876543210fedcba9876543210fedcba98765432",
        },
        "verifyOnChain": {"rpcUrl": SEPOLIA_PUBLIC_RPC, "verifierAddress": sepolia.deposit_verifier, "opId": "p1b-verify-deposit"}
    }), &mut broker).await.unwrap();
    assert_eq!((&dep_res["localVerified"], &dep_res["onChainVerified"], &dep_res["functionName"]), (&json!(true), &json!(true), &json!("deposit")));
    let signed_dep = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
        chain_id: 11_155_111, to: sepolia.entrypoint.into(), calldata_hex: dep_res["calldata"].as_str().unwrap().into(),
        value_wei: "1000000000000000000".into(), nonce: 0, gas_limit: 550_000,
        max_fee_per_gas_wei: 3_000_000_000, max_priority_fee_per_gas_wei: 100_000_000, allow_mainnet_signing: false,
    }, &signer).unwrap();
    assert!(signed_dep.raw_tx_hex.starts_with("0x02") && signed_dep.from == owner_addr);

    // 2. Groth16 ragequit proof + live Sepolia ragequitVerifier + signed EIP-1559 tx.
    let rq_res = worker.call("prove_and_encode_ragequit", json!({
        "circuitFiles": circuit_files_json(&rq_files),
        "ownerAddress": owner_addr, "tokenId": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
        "valueHex": "0x5f5e100", "labelHex": "0x123456789abcdef",
        "noteSecretHex": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "verifyOnChain": {"rpcUrl": SEPOLIA_PUBLIC_RPC, "verifierAddress": sepolia.ragequit_verifier, "opId": "p1b-verify-ragequit"}
    }), &mut broker).await.unwrap();
    assert_eq!((&rq_res["localVerified"], &rq_res["onChainVerified"], &rq_res["functionName"]), (&json!(true), &json!(true), &json!("ragequit")));
    let signed_rq = build_and_sign_eip1559_tx(&BuildSignedTxRequest {
        chain_id: 11_155_111, to: sepolia.pool_vault.into(), calldata_hex: rq_res["calldata"].as_str().unwrap().into(),
        value_wei: "0".into(), nonce: 1, gas_limit: 500_000,
        max_fee_per_gas_wei: 3_000_000_000, max_priority_fee_per_gas_wei: 100_000_000, allow_mainnet_signing: false,
    }, &signer).unwrap();
    assert!(signed_rq.raw_tx_hex.starts_with("0x02"));

    // 3. Live staging relayer quotes + Groth16 transact_1x1 + Base PPRouter calldata.
    let live_wd_quote = worker.call("fetch_live_relayer_quote", json!({
        "relayerBaseUrl": sepolia.relayer_base_url, "chainId": 11_155_111, "kind": "relayed_withdraw",
        "asset": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", "amount": "60000000",
        "recipient": "0x000000000000000000000000000000000000dEaD", "inputs": 1, "outputs": 1,
        "commit": true, "extraGas": false, "opId": "p1b-live-wd-quote"
    }), &mut broker).await.unwrap();
    assert_eq!(live_wd_quote["processor"].as_str().unwrap().to_ascii_lowercase(), sepolia.privacy_pool_relay.to_ascii_lowercase());

    let live_xfer_quote = worker.call("fetch_live_relayer_quote", json!({
        "relayerBaseUrl": sepolia.relayer_base_url, "chainId": 11_155_111, "kind": "private_transfer",
        "asset": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", "inputs": 1, "outputs": 2,
        "commit": true, "opId": "p1b-live-xfer-quote"
    }), &mut broker).await.unwrap();
    assert_eq!(live_xfer_quote["processor"].as_str().unwrap().to_ascii_lowercase(), sepolia.relayer_signer_eoa.to_ascii_lowercase());

    let tx_res = worker.call("prove_and_encode_transact_1x1", json!({
        "circuitFiles": circuit_files_json(&tx_files), "ownerAddress": owner_addr,
        "tokenId": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
        "inputValueHex": "0x5f5e100", "changeValueHex": "0x2625a00", "amountOutHex": "0x3938700",
        "labelHex": "0x123456789abcdef",
        "inputNoteSecretHex": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "changeNoteSecretHex": "0x00aabbccddeeff00112233445566778899aabbccddeeff001122334455667788",
        "contextHex": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "processorAddress": live_wd_quote["processor"], "transactParamsDataHex": live_wd_quote["feeCommitment"]["data"],
        "payoutRecipientAddress": "0x000000000000000000000000000000000000dEaD",
        "signedFeeCommitment": live_wd_quote["feeCommitment"], "minUnderlyingOut": "59900000"
    }), &mut broker).await.unwrap();
    assert_eq!((&tx_res["localVerified"], &tx_res["pubSignalsCount"], &tx_res["ppRouterWithdrawSelector"]), (&json!(true), &json!(8), &json!(SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING)));
    assert!(tx_res["relayPayload"]["signedFeeCommitment"]["signedRelayerCommitment"].is_string());
    assert_eq!((&tx_res["relayPayload"]["inputNullifierNumber"], &tx_res["relayPayload"]["outputCommitmentNumber"]), (&json!(1), &json!(1)));

    // 4. Live Base ppUSDC + PPRouter read-only verification.
    let base_pp = worker.call("inspect_base_pp_router", json!({
        "rpcUrl": BASE_PUBLIC_RPC, "ppUsdcAddress": "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094",
        "ppRouterAddress": "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e", "opId": "p1b-base-pprouter"
    }), &mut broker).await.unwrap();
    assert_eq!((&base_pp["symbol"], &base_pp["decimals"], &base_pp["withdrawToUnderlyingPresent"], &base_pp["depositExactSharesPresent"]), (&json!("ppUSDC"), &json!(18), &json!(true), &json!(true)));
    assert_eq!((&base_pp["withdrawToUnderlyingSelector"], &base_pp["depositExactSharesSelector"]), (&json!(SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING), &json!(SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES)));
    assert_eq!(base.chain_id, 8_453);
    assert!(proxy_auths.lock().unwrap().len() >= 5);

    worker.shutdown();
    let _ = std::fs::remove_file(log_path);
}

#[tokio::test]
async fn phase1b_dev_only_cloak_wallet_ipc_exposes_manifests_and_routes() {
    let mut session = Session::default();
    let report: Report = Arc::new(|_| {});

    match session.handle(r#"{"op":"privacyPoolsManifests"}"#, &report).await.unwrap() {
        Reply::PrivacyPoolsManifests(m) => {
            assert_eq!((m.sdk_package.as_str(), m.sdk_version.as_str(), m.circuit_count, m.manifests.len(), m.ceremony_by_chain.len()), ("@0xbow/privacy-pools-v2-sdk", "1.1.0", 27, 3, 3));
        }
        _ => panic!("expected PrivacyPoolsManifests reply"),
    }
    match session.handle(r#"{"op":"privacy_pools_routes","chainId":8453}"#, &report).await.unwrap() {
        Reply::PrivacyPoolsRoutes(r) => {
            assert_eq!((r.chain_id, r.ceremony_tier, r.pp_router_withdraw_selector.as_str(), r.pp_router_deposit_selector.as_str()), (8_453, CeremonyTier::Production, SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING, SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES));
        }
        _ => panic!("expected PrivacyPoolsRoutes reply"),
    }
}
