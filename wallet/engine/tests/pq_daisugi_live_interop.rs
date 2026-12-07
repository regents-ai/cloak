//! LIVE Daisugi Devnet (`chainId = 701563864`) Cryptographic Interop Verification via `PrivacyPoolsBroker`.

mod support;

use alloy::primitives::{Address, B256, keccak256};
use cloak_wallet::{
    lean_sphincs::SIG_SIZE,
    pq_frames::{
        AccountSigner, DAISUGI_DEVNET_CHAIN_ID, DAISUGI_FACTORY_RUNTIME_CODE_SELECTOR,
        DAISUGI_GENESIS_HASH, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_IMPLEMENTATION,
        DAISUGI_NATIVE_VERIFIER, DAISUGI_RPC_URL, LeanSphincsAccountSigner, SignatureScheme,
        daisugi_clone_runtime_code, encode_daisugi_deploy_calldata,
        encode_daisugi_predict_calldata, encode_daisugi_verify_calldata,
    },
    privacy_pools::PrivacyPoolsBroker,
};
use serde_json::json;
use support::{EnvGuard, broker_rpc, build_rpc_broker, parse_u64_hex, spawn_connect_proxy};

async fn daisugi_eth_call(broker: &mut PrivacyPoolsBroker, op: &str, to: &str, data: &[u8]) -> String {
    broker_rpc(broker, DAISUGI_RPC_URL, op, "eth_call", json!([{"to": to, "data": format!("0x{}", hex::encode(data))}, "latest"]))
        .await
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn live_daisugi_devnet_lean_sphincs_verifier_and_factory_create2_interop() {
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let _env = EnvGuard::with_proxy(proxy_port);
    let mut broker = build_rpc_broker(DAISUGI_RPC_URL, false, 30);

    // 1. Live chainId & genesis hash.
    let chain_id = parse_u64_hex(broker_rpc(&mut broker, DAISUGI_RPC_URL, "daisugi_chain", "eth_chainId", json!([])).await.as_str().unwrap());
    assert_eq!(chain_id, DAISUGI_DEVNET_CHAIN_ID);
    let genesis = broker_rpc(&mut broker, DAISUGI_RPC_URL, "daisugi_genesis", "eth_getBlockByNumber", json!(["0x0", false])).await;
    assert_eq!(genesis["hash"].as_str().unwrap(), DAISUGI_GENESIS_HASH);

    // 2. Disposable LeanSPHINCS wallet CREATE2 prediction, runtime code, and deploy sim parity.
    let salt = B256::ZERO;
    let signer = LeanSphincsAccountSigner::from_seed_daisugi(keccak256(b"cloak-daisugi-live-interop-disposable-test-key-2026-12-06").0, salt);
    let (pk, local_addr) = (signer.public_key(), signer.routing_address());

    let live_predict = hex::decode(daisugi_eth_call(&mut broker, "daisugi_predict", DAISUGI_NATIVE_FACTORY, &encode_daisugi_predict_calldata(pk, salt)).await.trim_start_matches("0x")).unwrap();
    assert_eq!(local_addr, Address::from_slice(&live_predict[12..32]));

    let mut rt_call = Vec::with_capacity(36);
    rt_call.extend_from_slice(&DAISUGI_FACTORY_RUNTIME_CODE_SELECTOR);
    rt_call.extend_from_slice(&pk.0);
    let live_rt = hex::decode(daisugi_eth_call(&mut broker, "daisugi_rtcode", DAISUGI_NATIVE_FACTORY, &rt_call).await.trim_start_matches("0x")).unwrap();
    assert_eq!(usize::from_be_bytes(live_rt[56..64].try_into().unwrap()), 77);
    assert_eq!(&live_rt[64..64 + 77], &daisugi_clone_runtime_code(DAISUGI_NATIVE_IMPLEMENTATION.parse().unwrap(), pk));

    let live_deploy = hex::decode(daisugi_eth_call(&mut broker, "daisugi_deploy_sim", DAISUGI_NATIVE_FACTORY, &encode_daisugi_deploy_calldata(pk, salt)).await.trim_start_matches("0x")).unwrap();
    assert_eq!(Address::from_slice(&live_deploy[12..32]), local_addr);

    // 3. On-chain nativeVerifier verification of real 7,740-byte LeanSPHINCS signature + tamper negatives.
    let msg_digest = keccak256(b"cloak-daisugi-live-evm-verify-v5-2026-12-06").0;
    let sig_arr: [u8; SIG_SIZE] = signer.sign_digest(&msg_digest, &SignatureScheme::pinned_lean_sphincs()).unwrap().signature_bytes.as_slice().try_into().unwrap();
    let ok_word = "0x0000000000000000000000000000000000000000000000000000000000000001";
    let false_word = "0x0000000000000000000000000000000000000000000000000000000000000000";

    assert_eq!(daisugi_eth_call(&mut broker, "daisugi_verify_ok", DAISUGI_NATIVE_VERIFIER, &encode_daisugi_verify_calldata(pk, &msg_digest, &sig_arr)).await, ok_word);

    let mut bad_sig = sig_arr;
    bad_sig[0] ^= 0x01;
    assert_eq!(daisugi_eth_call(&mut broker, "daisugi_verify_badsig", DAISUGI_NATIVE_VERIFIER, &encode_daisugi_verify_calldata(pk, &msg_digest, &bad_sig)).await, false_word);

    let mut bad_msg = msg_digest;
    bad_msg[31] ^= 0x01;
    assert_eq!(daisugi_eth_call(&mut broker, "daisugi_verify_badmsg", DAISUGI_NATIVE_VERIFIER, &encode_daisugi_verify_calldata(pk, &bad_msg, &sig_arr)).await, false_word);

    assert!(proxy_auths.lock().unwrap().len() >= 8);
    println!("LIVE_DAISUGI_INTEROP_VERIFIED chain_id={chain_id} create2={} pk={} verifier_ok=true tampered_sig=false tampered_msg=false", local_addr.to_checksum(None), pk.to_hex());
}
