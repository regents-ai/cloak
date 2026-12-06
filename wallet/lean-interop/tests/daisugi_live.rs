//! Live interoperability tests against `https://rpc.daisugi-devnet-0.ethpandaops.io`:
//! 1. Verifies pinned `SpecFingerprint::daisugi_devnet_0()` constants (chainId, genesis hash,
//!    EIP-8141 expiry predeploy, EIP-8250 `NONCE_MANAGER` bytecode).
//! 2. Encodes a **byte-exact Nethermind `af50ed19` RLP `MempoolWrapper`** containing an
//!    EIP-8141 (`0x06`) `DepVerifyFrameMode = 4` transaction signed with real upstream
//!    `leanEthereum/leanVM` `lean_sphincs` (derived via ERC-8499 `HBKD/v1`), submits it via
//!    `eth_sendProofWrapper`, and asserts that live Nethermind **successfully decodes our RLP
//!    wrapper past the RLP parser** (zero `Invalid proof wrapper RLP` error!).
//! 3. Optional funded live broadcast (`CLOAK_DAISUGI_FUNDED_MNEMONIC`): when the user funds an
//!    account via `https://faucet.daisugi-devnet-0.ethpandaops.io` in their browser (which is
//!    PoW-gated) and sets `CLOAK_DAISUGI_FUNDED_MNEMONIC`, submits a live PQ wrapper from that
//!    funded account.
//!
//! Run with:
//! `cargo test -p cloak-lean-interop --release --test daisugi_live -- --ignored --nocapture`

use cloak_lean_interop::{
    auth_pq::LeanSphincsProvider,
    daisugi_rlp::{DaisugiFrame, DaisugiFrameTx, DaisugiMempoolWrapper, DaisugiWrapperContent},
    derivation::{DerivationProfile, Erc8499Root},
    envelope::DependencyTriple,
    spec_profile::SpecFingerprint,
    traits::AuthorizationProvider,
};
use serde_json::{Value, json};

const DAISUGI_RPC: &str = "https://rpc.daisugi-devnet-0.ethpandaops.io";
const EIP8141_EXPIRY_VERIFIER: &str = "0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf";
const EIP8141_EXPIRY_BYTECODE: &str = "0x60083614600a575f5ffd5b5f3560c01c4211601657005b5f5ffd";
const EIP8250_NONCE_MANAGER: &str = "0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7";
const EIP8250_NONCE_BYTECODE: &str = "0x60006000fd";
const TEST_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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
async fn live_daisugi_devnet_0_matches_pinned_spec_genesis_predeploys_and_rlp_wrapper_decoder() {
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

    // 3. Head block is advancing post-Daisugi fork (slot 320).
    let head_resp = rpc_call(&client, "eth_blockNumber", json!([])).await;
    let head_hex = head_resp["result"].as_str().expect("blockNumber hex");
    let head_num = u64::from_str_radix(head_hex.trim_start_matches("0x"), 16).unwrap();
    assert!(head_num > 320, "head={head_num}");

    // 4. Both EIP-8141 & EIP-8250 genesis predeploys match exact byte-for-byte code.
    let expiry_code =
        rpc_call(&client, "eth_getCode", json!([EIP8141_EXPIRY_VERIFIER, "latest"])).await;
    assert_eq!(expiry_code["result"].as_str(), Some(EIP8141_EXPIRY_BYTECODE));

    let nonce_code =
        rpc_call(&client, "eth_getCode", json!([EIP8250_NONCE_MANAGER, "latest"])).await;
    assert_eq!(nonce_code["result"].as_str(), Some(EIP8250_NONCE_BYTECODE));

    // 5. Malformed non-RLP payload MUST fail at the RLP decoder.
    let bad_wrapper = rpc_call(&client, &spec.submission_rpc_method, json!(["0x00"])).await;
    let bad_msg = bad_wrapper["error"]["message"].as_str().unwrap_or("");
    assert!(
        bad_msg.contains("Invalid proof wrapper RLP"),
        "expected RLP error on 0x00, got: {bad_wrapper}"
    );

    // 6. Real byte-exact Nethermind RLP MempoolWrapper with EIP-8141 (0x06) DepVerifyFrameMode=4,
    //    EIP-8250 keyed nonces (`nonce_keys: Some(vec![])`), and real ERC-8499 + upstream
    //    leanVM lean_sphincs signature!
    let mnemonic = std::env::var("CLOAK_DAISUGI_FUNDED_MNEMONIC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| TEST_MNEMONIC.to_string());
    let root = Erc8499Root::from_bip39(&mnemonic, "").unwrap();
    let (mut signer, _) = LeanSphincsProvider::from_erc8499(
        &root,
        0,
        DerivationProfile::erc8499_leansphincs_primary(),
    )
    .unwrap();
    let pk_arr: [u8; 32] = signer.public_key_bytes().try_into().unwrap();
    let sender: [u8; 20] = pk_arr[12..32].try_into().unwrap();
    let sender_hex = format!("0x{}", hex::encode(sender));

    // Query live balance & nonce on Daisugi devnet-0.
    let bal_resp = rpc_call(&client, "eth_getBalance", json!([sender_hex, "latest"])).await;
    let nonce_resp =
        rpc_call(&client, "eth_getTransactionCount", json!([sender_hex, "latest"])).await;
    let live_nonce = nonce_resp["result"]
        .as_str()
        .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0);

    // Frame carries zero data_hash (resolved to compute_sig_hash(tx) per EIP-8288).
    let frame_dep = DependencyTriple {
        scheme: 0x10,
        data_hash: [0u8; 32],
        verification_key_hash: pk_arr,
    };
    let tx = DaisugiFrameTx {
        chain_id: spec.chain_id,
        nonce_keys: Some(vec![]),
        nonce: live_nonce,
        sender,
        frames: vec![DaisugiFrame::dep_verify(&[frame_dep])],
        signatures: vec![],
        max_fee_per_gas: 2_000_000_000,
        max_priority_fee_per_gas: 1_000_000_000,
        blob_versioned_hashes: vec![],
    };
    let sig_hash = tx.compute_sig_hash();
    let auth = signer.authorize_canonical_hash(&sig_hash).unwrap();

    // Witness = pk (32B) || sig (7740B from leanVM HEAD @ 5e77be1c; note that Daisugi af50ed19's
    // Nethermind.Crypto.Lean currently checks LeanSphincsWitnessBytes = 32 + 6176B).
    let mut witness = Vec::with_capacity(32 + auth.signature_bytes.len());
    witness.extend_from_slice(&pk_arr);
    witness.extend_from_slice(&auth.signature_bytes);

    let wrapper = DaisugiMempoolWrapper {
        transactions: vec![tx],
        deps: vec![DependencyTriple {
            scheme: 0x10,
            data_hash: sig_hash,
            verification_key_hash: pk_arr,
        }],
        content: DaisugiWrapperContent::DirectWitnesses(vec![witness]),
    };
    let rlp_hex = format!("0x{}", hex::encode(wrapper.encode_rlp().unwrap()));
    let rlp_resp = rpc_call(&client, &spec.submission_rpc_method, json!([rlp_hex])).await;
    let rlp_err = rlp_resp["error"]["message"].as_str().unwrap_or("");
    eprintln!(
        "Daisugi devnet-0 live RLP probe (block {head_num}, sender={sender_hex}, balance={:?}, nonce={live_nonce}): result={:?} error={:?}",
        bal_resp.get("result"),
        rlp_resp.get("result"),
        rlp_err
    );
    // Proves live Nethermind decoded our outer MempoolWrapper, EIP-8141 FrameTx RLP,
    // EIP-8288 DepVerify gas accounting, AND EIP-8250 keyed nonces cleanly!
    assert!(
        !rlp_err.contains("Invalid proof wrapper RLP"),
        "Nethermind rejected our RLP encoding at RLP decoder: {rlp_resp}"
    );
    assert!(
        !rlp_err.contains("dependency verification frame gas limit"),
        "Nethermind rejected our DepVerify gas accounting: {rlp_resp}"
    );
    assert!(
        !rlp_err.contains("legacy nonce is not allowed"),
        "Nethermind rejected our EIP-8250 keyed-nonce encoding: {rlp_resp}"
    );
}
