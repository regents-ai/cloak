//! Live interoperability test against `https://rpc.daisugi-devnet-0.ethpandaops.io`
//! verifying our pinned `SpecFingerprint::daisugi_devnet_0()` constants against the live
//! Nethermind + Lighthouse devnet.
//!
//! Marked `#[ignore = "live network"]` for offline CI; run explicitly with:
//! `cargo test -p cloak-lean-interop --test daisugi_live -- --ignored --nocapture`

use cloak_lean_interop::spec_profile::SpecFingerprint;
use serde_json::{Value, json};

const DAISUGI_RPC: &str = "https://rpc.daisugi-devnet-0.ethpandaops.io";
const EIP8141_EXPIRY_VERIFIER: &str = "0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf";
const EIP8141_EXPIRY_BYTECODE: &str = "0x60083614600a575f5ffd5b5f3560c01c4211601657005b5f5ffd";
const EIP8250_NONCE_MANAGER: &str = "0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7";
const EIP8250_NONCE_BYTECODE: &str = "0x60006000fd";

async fn rpc_call(client: &reqwest::Client, method: &str, params: Value) -> Value {
    client
        .post(DAISUGI_RPC)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        }))
        .send()
        .await
        .expect("Daisugi RPC reachable")
        .json::<Value>()
        .await
        .expect("Daisugi RPC valid JSON")
}

#[tokio::test]
#[ignore = "live network"]
async fn live_daisugi_devnet_0_matches_pinned_spec_genesis_predeploys_and_wrapper_validation() {
    let spec = SpecFingerprint::daisugi_devnet_0();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap();

    // 1. Chain ID matches 701563864 (0x29d103d8).
    let chain_resp = rpc_call(&client, "eth_chainId", json!([])).await;
    let chain_hex = chain_resp["result"].as_str().expect("chainId hex");
    let chain_id = u64::from_str_radix(chain_hex.trim_start_matches("0x"), 16).unwrap();
    assert_eq!(chain_id, spec.chain_id);

    // 2. EL genesis block 0 hash matches exact pinned spec hash.
    let gen_resp = rpc_call(&client, "eth_getBlockByNumber", json!(["0x0", false])).await;
    let gen_hash = gen_resp["result"]["hash"].as_str().expect("genesis hash");
    assert_eq!(Some(gen_hash), spec.el_genesis_block_hash.as_deref());

    // 3. Head block is advancing post-genesis.
    let head_resp = rpc_call(&client, "eth_blockNumber", json!([])).await;
    let head_hex = head_resp["result"].as_str().expect("blockNumber hex");
    let head_num = u64::from_str_radix(head_hex.trim_start_matches("0x"), 16).unwrap();
    assert!(head_num > 320, "Daisugi fork activates at slot 320; head={head_num}");

    // 4. Both EIP-8141 & EIP-8250 genesis predeploys match exact byte-for-byte code.
    let expiry_code = rpc_call(&client, "eth_getCode", json!([EIP8141_EXPIRY_VERIFIER, "latest"])).await;
    assert_eq!(expiry_code["result"].as_str(), Some(EIP8141_EXPIRY_BYTECODE));

    let nonce_code = rpc_call(&client, "eth_getCode", json!([EIP8250_NONCE_MANAGER, "latest"])).await;
    assert_eq!(nonce_code["result"].as_str(), Some(EIP8250_NONCE_BYTECODE));

    // 5. eth_sendProofWrapper is wired on Nethermind and rejects non-RLP malformed input.
    let bad_wrapper = rpc_call(&client, &spec.submission_rpc_method, json!(["0x00"])).await;
    let err_msg = bad_wrapper["error"]["message"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("Invalid proof wrapper RLP"),
        "expected Nethermind RLP wrapper rejection, got: {bad_wrapper}"
    );
    eprintln!(
        "Daisugi devnet-0 live verification passed at block {head_num} (chainId={chain_id}, genesis={gen_hash})"
    );
}
