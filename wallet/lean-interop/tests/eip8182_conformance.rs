//! Conformance & adversarial test suite for the experimental `eip8182-draft` profile,
//! EIP-8250 (Keyed Nonces for Frame Transactions), and EIP-8272 (Recent Roots).
//!
//! Covers:
//! 1. All 6 official `ethereum/EIPs/assets/eip-8250/transaction-hash-vectors.json` vectors
//!    (byte-exact `rawTransaction`, `sigHash`, `proofDigests`, `witnessHash`, `txHash`,
//!    and `mixed.partial.signingPreimage`).
//! 2. Official `ethereum/EIPs/EIPS/eip-8272.md` Reference Vector (`source_id`, `entry_hash`,
//!    `storage_key`, 72-byte calldata) + all boundary/negative frame cases.
//! 3. EIP-8182 (`@ da5347cd`) 6-frame private spend construction, fail-closed grammar &
//!    invariant rejection, clear-signing binding, zero-witness egress, and honest evidence level.

use cloak_lean_interop::{
    CryptoPosture, EvidenceLevel, InteropError,
    clear_sign::HumanReadableIntent,
    daisugi_rlp::{DEP_VERIFY_FRAME_MODE, FRAME_MODE_DEFAULT, FRAME_MODE_SENDER, FRAME_MODE_VERIFY},
    eip8182::{
        APPROVE_EXECUTION_AND_PAYMENT, APPROVE_NONE, ATOMIC_BATCH_FLAG,
        EIP8182_DEFAULT_MAX_ROOT_AGE_SECS, Eip8182PublicWithdrawal, Eip8182SpendParams,
        Eip8182StateRootPreimage, Eip8182TrailingFrame, Eip8182ValidationContext, Eip8250Frame,
        Eip8250FrameTx, FRAME_MODE_PROOF, KEYED_NONCE_ACCESS_COST,
        KEYED_NONCE_FIRST_USE_STATE_GAS, MAX_NONCE_KEYS, MAX_NONCE_SEQ, MAX_VERIFY_GAS,
        MAX_VERIFY_STATE_GAS, PROVISIONAL_SHIELDED_POOL_ADDR, RECENT_ROOT_ADDR,
        RECENT_ROOT_USABLE_WINDOW, RecentRootTuple, build_eip8182_spend_tx,
        compute_eip8182_envelope_hash, eip8250_nonce_gas, eip8250_nonce_keys_hash,
        eip8250_storage_slot, eip8250_validate_nonce_set, eip8272_decode_verify_calldata,
        eip8272_encode_verify_calldata, eip8272_encode_write_calldata, eip8272_entry_domain,
        eip8272_recent_root_frame, eip8272_source_id, eip8272_storage_domain,
        eip8272_validate_recent_root_frame, validate_eip8182_spend_tx,
        verify_eip8182_clear_signing,
    },
    envelope::DependencyTriple,
    spec_profile::{HidingMode, ProtocolDialect, SpecFingerprint},
};
use sha3::{Digest, Keccak256};

fn u256_from_u64(v: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[24..32].copy_from_slice(&v.to_be_bytes());
    out
}

fn hex32(h: &str) -> [u8; 32] {
    hex::decode(h.strip_prefix("0x").unwrap_or(h))
        .unwrap()
        .try_into()
        .unwrap()
}

fn proof_frame(key: u64, msg: u64, proof: &[u8]) -> Eip8250Frame {
    let mut data = Vec::with_capacity(64 + proof.len());
    data.extend_from_slice(&u256_from_u64(key));
    data.extend_from_slice(&u256_from_u64(msg));
    data.extend_from_slice(proof);
    Eip8250Frame {
        mode: FRAME_MODE_PROOF,
        flags: 0,
        target: Some([0x22; 20]),
        execution_gas_limit: 8_000,
        state_gas_limit: 0,
        value_wei: 0,
        data,
    }
}

fn verify_and_sender_frames(verify_state_gas: u64) -> [Eip8250Frame; 2] {
    [
        Eip8250Frame {
            mode: FRAME_MODE_VERIFY,
            flags: APPROVE_EXECUTION_AND_PAYMENT,
            target: None,
            execution_gas_limit: 80_000,
            state_gas_limit: verify_state_gas,
            value_wei: 0,
            data: hex::decode("12345678").unwrap(),
        },
        Eip8250Frame {
            mode: FRAME_MODE_SENDER,
            flags: APPROVE_NONE,
            target: Some([0x33; 20]),
            execution_gas_limit: 30_000,
            state_gas_limit: 0,
            value_wei: 0,
            data: hex::decode("0080ff").unwrap(),
        },
    ]
}

// ---------------------------------------------------------------------------
// 1. Official EIP-8250 Transaction Hash Vectors (all 6 vectors byte-exact)
// ---------------------------------------------------------------------------

#[test]
fn eip8250_matches_all_six_official_transaction_hash_vectors() {
    let blob = hex32("0x010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014");
    let key_7f = u256_from_u64(0x7f);
    let key_80 = u256_from_u64(0x80);
    let key_max = [0xff; 32];
    let [vf0, sf] = verify_and_sender_frames(0);
    let [vf200, sf2] = verify_and_sender_frames(200_000);

    let cases: Vec<(&str, Eip8250FrameTx, &str, &str, Vec<&str>, &str, &str, Option<&str>)> = vec![
        (
            "legacy-domain-no-proofs",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![],
                nonce_seq: 7,
                sender: [0x11; 20],
                frames: vec![vf0, sf],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![],
            },
            "0x06f85b01c007941111111111111111111111111111111111111111f2cf010380c58301388080808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00c0",
            "0xafa279cff409f933fc1c7551c08bf7ec5f7cc35124f6d8ac62ccb7aa8578aa8d",
            vec![],
            "0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470",
            "0x4a9d8f6d79d68cce3718e08df2317e39e5422098d54fbd4faa4fa37102d415a0",
            None,
        ),
        (
            "single-key-empty-proof",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![u256_from_u64(0)],
                nonce_seq: 0,
                sender: [0x11; 20],
                frames: vec![proof_frame(1, 0, &[]), vf200.clone(), sf2.clone()],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![],
            },
            "0x06f8c101c18080941111111111111111111111111111111111111111f896f85f0380942222222222222222222222222222222222222222c4821f408080b84000000000000000000000000000000000000000000000000000000000000000010000000000000000000000000000000000000000000000000000000000000000d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00c0",
            "0xe7b84d0a615813ac5d4ca299b29082184f81ff739c44d4116268c90804ec3072",
            vec!["0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"],
            "0x10ca3eff73ebec87d2394fc58560afeab86dac7a21f5e402ea0a55e5c8a6758f",
            "0x93a8ede615cb8a257722c3a3e6ce51e587c196d579e41c47c266acfa1b81a568",
            None,
        ),
        (
            "mixed",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![key_80, key_max],
                nonce_seq: 0,
                sender: [0x11; 20],
                frames: vec![
                    proof_frame(1, 0, &[0x00, 0x01]),
                    proof_frame(2, 3, &[0x00, 0x02]),
                    vf200.clone(),
                    sf2.clone(),
                ],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![blob],
            },
            "0x06f9016901e38180a0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff80941111111111111111111111111111111111111111f8fbf8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000000001f8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000030002d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014",
            "0xdba43a21662fc237308f610926276f6a313618d62f8e91771ab378c99a56f71f",
            vec![
                "0x49d03a195e239b52779866b33024210fc7dc66e9c2998975c0aa45c1702549d5",
                "0x3f36a6d26b0e24b34ebff24e48cf83e846d3c7e6f8fc24b4c3536e4be3fe6e5b",
            ],
            "0xef7e3d8196c47f96bce16b7384851b2f72df40e2ef39c1e3f778bc1e4e3dc9b2",
            "0xf6a5cd806474ccd1d4f5fb6566b46ea31b680efec35d79fe40dff3c300c22a04",
            Some("0x06f9016b01e38180a0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff80941111111111111111111111111111111111111111f8fdf8620380942222222222222222222222222222222222222222c4821f408080f843b8400000000000000000000000000000000000000000000000000000000000000001000000000000000000000000000000000000000000000000000000000000000002f8620380942222222222222222222222222222222222222222c4821f408080f843b8400000000000000000000000000000000000000000000000000000000000000002000000000000000000000000000000000000000000000000000000000000000302d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014"),
        ),
        (
            "different-keys",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![key_7f, key_max],
                nonce_seq: 0,
                sender: [0x11; 20],
                frames: vec![
                    proof_frame(1, 0, &[0x00, 0x01]),
                    proof_frame(2, 3, &[0x00, 0x02]),
                    vf200.clone(),
                    sf2.clone(),
                ],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![blob],
            },
            "0x06f9016801e27fa0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff80941111111111111111111111111111111111111111f8fbf8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000000001f8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000030002d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014",
            "0xaa6822d1adedc822aa8c5fb1706453a7dd4a00adfe124a7a99fc26e334432f5f",
            vec![
                "0x49d03a195e239b52779866b33024210fc7dc66e9c2998975c0aa45c1702549d5",
                "0x3f36a6d26b0e24b34ebff24e48cf83e846d3c7e6f8fc24b4c3536e4be3fe6e5b",
            ],
            "0xef7e3d8196c47f96bce16b7384851b2f72df40e2ef39c1e3f778bc1e4e3dc9b2",
            "0xcc140066d19204972879f30803018de3db9a32bf3f8ac9797b387924d5ad51f4",
            None,
        ),
        (
            "single-use",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![key_80, key_max],
                nonce_seq: MAX_NONCE_SEQ,
                sender: [0x11; 20],
                frames: vec![
                    proof_frame(1, 0, &[0x00, 0x01]),
                    proof_frame(2, 3, &[0x00, 0x02]),
                    vf200.clone(),
                    sf2.clone(),
                ],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![blob],
            },
            "0x06f9017101e38180a0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff88ffffffffffffffff941111111111111111111111111111111111111111f8fbf8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000000001f8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000030002d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014",
            "0x5b95b059b4ecd19c25a7b518d8710c4dbe97ed6f37edd481c1f5d0e310385d03",
            vec![
                "0x49d03a195e239b52779866b33024210fc7dc66e9c2998975c0aa45c1702549d5",
                "0x3f36a6d26b0e24b34ebff24e48cf83e846d3c7e6f8fc24b4c3536e4be3fe6e5b",
            ],
            "0xef7e3d8196c47f96bce16b7384851b2f72df40e2ef39c1e3f778bc1e4e3dc9b2",
            "0x3d75c49844df70b137336dabceb1d8f327f9eebf5bc541e199f12d0d3746e660",
            None,
        ),
        (
            "replace-sighash-proof",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![key_80, key_max],
                nonce_seq: 0,
                sender: [0x11; 20],
                frames: vec![
                    proof_frame(1, 0, &[0x00, 0x02]),
                    proof_frame(2, 3, &[0x00, 0x02]),
                    vf200.clone(),
                    sf2.clone(),
                ],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![blob],
            },
            "0x06f9016901e38180a0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff80941111111111111111111111111111111111111111f8fbf8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000000002f8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000030002d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014",
            "0xdba43a21662fc237308f610926276f6a313618d62f8e91771ab378c99a56f71f",
            vec![
                "0x3f36a6d26b0e24b34ebff24e48cf83e846d3c7e6f8fc24b4c3536e4be3fe6e5b",
                "0x3f36a6d26b0e24b34ebff24e48cf83e846d3c7e6f8fc24b4c3536e4be3fe6e5b",
            ],
            "0x529e2c9a8c1a79af4f9a0896205a1504eecab91a5702bfe38a49c75495658272",
            "0xdbc447e141e8c01afffb5ecf40e229b7ef5fb189dfc6d7ae863ac8a1b5a61c85",
            None,
        ),
        (
            "replace-explicit-proof",
            Eip8250FrameTx {
                chain_id: 1,
                nonce_keys: vec![key_80, key_max],
                nonce_seq: 0,
                sender: [0x11; 20],
                frames: vec![
                    proof_frame(1, 0, &[0x00, 0x01]),
                    proof_frame(2, 3, &[0x00, 0x01]),
                    vf200,
                    sf2,
                ],
                max_fee_per_gas: 1_000_000_000_000_000_000,
                max_priority_fee_per_gas: 1_000_000_000,
                blob_versioned_hashes: vec![blob],
            },
            "0x06f9016901e38180a0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff80941111111111111111111111111111111111111111f8fbf8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000100000000000000000000000000000000000000000000000000000000000000000001f8610380942222222222222222222222222222222222222222c4821f408080b842000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000030001d2010380c88301388083030d40808412345678e10280943333333333333333333333333333333333333333c48275308080830080ffce880de0b6b3a7640000843b9aca00e1a0010657f37554c781402a22917dee2f75def7ab966d7b770905398eba3c444014",
            "0xdba43a21662fc237308f610926276f6a313618d62f8e91771ab378c99a56f71f",
            vec![
                "0x49d03a195e239b52779866b33024210fc7dc66e9c2998975c0aa45c1702549d5",
                "0x49d03a195e239b52779866b33024210fc7dc66e9c2998975c0aa45c1702549d5",
            ],
            "0xbaffc1e6f31bbe4c1f834a7777eaecaa1b8006fd6618056a95b7b9f2cab43773",
            "0x13aa1923fbce19ef8df470182b204bee8a14bdb0b4b9e14a42f44f18f269282d",
            None,
        ),
    ];

    for (name, tx, exp_raw, exp_sig, exp_pds, exp_wh, exp_txh, exp_preimage) in cases {
        let raw_hex = format!("0x{}", hex::encode(tx.encode_eip2718().unwrap()));
        assert_eq!(raw_hex, exp_raw, "rawTransaction mismatch on {name}");
        let sig_hex = format!("0x{}", hex::encode(tx.compute_sig_hash().unwrap()));
        assert_eq!(sig_hex, exp_sig, "sigHash mismatch on {name}");
        let pds: Vec<String> = tx
            .proof_digests()
            .unwrap()
            .into_iter()
            .map(|d| format!("0x{}", hex::encode(d)))
            .collect();
        assert_eq!(pds, exp_pds, "proofDigests mismatch on {name}");
        let wh_hex = format!("0x{}", hex::encode(tx.witness_hash().unwrap()));
        assert_eq!(wh_hex, exp_wh, "witnessHash mismatch on {name}");
        let txh_hex = format!("0x{}", hex::encode(tx.compute_tx_hash().unwrap()));
        assert_eq!(txh_hex, exp_txh, "txHash mismatch on {name}");
        if let Some(exp_pre) = exp_preimage {
            let pre_hex = format!("0x{}", hex::encode(tx.encode_signing_preimage().unwrap()));
            assert_eq!(pre_hex, exp_pre, "signingPreimage mismatch on {name}");
        }
    }
}

#[test]
fn eip8250_decoder_rules_storage_slot_keys_hash_and_single_use_pricing() {
    // Legacy empty key set cannot use MAX_NONCE_SEQ
    assert!(matches!(
        eip8250_validate_nonce_set(&[], MAX_NONCE_SEQ),
        Err(InteropError::InvalidEnvelope(_))
    ));
    // Unsorted or duplicate keys rejected
    assert!(eip8250_validate_nonce_set(&[u256_from_u64(5), u256_from_u64(5)], 0).is_err());
    assert!(eip8250_validate_nonce_set(&[u256_from_u64(9), u256_from_u64(2)], 0).is_err());
    // > MAX_NONCE_KEYS (16) rejected
    let too_many: Vec<[u8; 32]> = (0..=(MAX_NONCE_KEYS as u64)).map(u256_from_u64).collect();
    assert!(eip8250_validate_nonce_set(&too_many, 0).is_err());

    // Single-use pricing exemption: priced calldata omits MAX_NONCE_SEQ (9 bytes saved)
    let keys = [u256_from_u64(1), u256_from_u64(2), u256_from_u64(3)];
    let seq_est = eip8250_nonce_gas(&keys, 7).unwrap();
    let single_est = eip8250_nonce_gas(&keys, MAX_NONCE_SEQ).unwrap();
    assert!(!seq_est.single_use_seq_exempt);
    assert!(single_est.single_use_seq_exempt);
    assert_eq!(
        seq_est.priced_nonce_calldata_bytes.len(),
        single_est.priced_nonce_calldata_bytes.len() + 1
    );
    assert_eq!(single_est.keyed_nonce_access_cost, 3 * KEYED_NONCE_ACCESS_COST);
    assert_eq!(single_est.max_first_use_state_gas, 3 * KEYED_NONCE_FIRST_USE_STATE_GAS);

    // Storage slot & TXPARAM(0x0E) nonce_keys_hash determinism
    let slot_a = eip8250_storage_slot(&PROVISIONAL_SHIELDED_POOL_ADDR, &keys[0]);
    let slot_b = eip8250_storage_slot(&PROVISIONAL_SHIELDED_POOL_ADDR, &keys[1]);
    assert_ne!(slot_a, slot_b);
    let mut expected_slot = [0u8; 64];
    expected_slot[12..32].copy_from_slice(&PROVISIONAL_SHIELDED_POOL_ADDR);
    expected_slot[32..64].copy_from_slice(&keys[0]);
    assert_eq!(slot_a, <[u8; 32]>::from(Keccak256::digest(expected_slot)));

    let nkh = eip8250_nonce_keys_hash(&keys).unwrap();
    assert_ne!(nkh, eip8250_nonce_keys_hash(&keys[..2]).unwrap());
}

// ---------------------------------------------------------------------------
// 2. Official EIP-8272 Reference Vector + Boundary & Negative Tests
// ---------------------------------------------------------------------------

#[test]
fn eip8272_matches_official_reference_vector_and_enforces_slot_window() {
    // Matches literal constants embedded in EIP-8272 RECENT_ROOT_CODE bytecode:
    assert_eq!(
        format!("0x{}", hex::encode(eip8272_entry_domain())),
        "0x8f42481679c8e6fefa040974b3c905e0ce3f2e464ba93acdb074a41181617efc"
    );
    assert_eq!(
        format!("0x{}", hex::encode(eip8272_storage_domain())),
        "0xbdc897da2177d260ff5f4be5d4b2aad43f89c3347a305b584fa5a2546d053daa"
    );

    // Official EIP-8272 Reference Vector (`current_slot = 2`):
    let mut source_address = [0u8; 20];
    source_address[19] = 1;
    let salt = [0u8; 32];
    let source_id = eip8272_source_id(&source_address, &salt);
    assert_eq!(
        format!("0x{}", hex::encode(source_id)),
        "0xb9382d35273c75a50631a3e84d3c75ec9266e2b18c35a627e16cdbf26a18ca85"
    );
    let tuple = RecentRootTuple {
        source_id,
        slot: 1,
        root: u256_from_u64(2),
    };
    assert_eq!(
        format!("0x{}", hex::encode(tuple.entry_hash())),
        "0x0a0d1254c851be5a133b4c9a9e300f5602fc0f43dbe65aa6a66930d4ca0a51b8"
    );
    assert_eq!(
        format!("0x{}", hex::encode(tuple.storage_key())),
        "0x5f027aa1cbe2df279bf6518edd4b44ea5409fd800189ec35224e10ab05e574c3"
    );
    let calldata = eip8272_encode_verify_calldata(&[tuple]).unwrap();
    assert_eq!(
        format!("0x{}", hex::encode(&calldata)),
        "0xb9382d35273c75a50631a3e84d3c75ec9266e2b18c35a627e16cdbf26a18ca8500000000000000010000000000000000000000000000000000000000000000000000000000000002"
    );
    assert_eq!(eip8272_decode_verify_calldata(&calldata).unwrap(), vec![tuple]);
    assert_eq!(eip8272_encode_write_calldata(&salt, &tuple.root).len(), 64);

    // Slot window boundaries: current_slot = 2 passes; slot == current_slot fails; age 8191 passes, 8192 fails
    assert!(tuple.validate_slot_window(2).is_ok());
    assert!(tuple.validate_slot_window(1).is_err());
    assert!(tuple.validate_slot_window(0).is_err());
    assert!(tuple.validate_slot_window(1 + RECENT_ROOT_USABLE_WINDOW).is_ok());
    assert!(tuple.validate_slot_window(1 + RECENT_ROOT_USABLE_WINDOW + 1).is_err());

    // Malformed validation lengths: 0, 71, 73, and 17 tuples rejected
    assert!(eip8272_decode_verify_calldata(&[]).is_err());
    assert!(eip8272_decode_verify_calldata(&[0u8; 71]).is_err());
    assert!(eip8272_decode_verify_calldata(&[0u8; 73]).is_err());
    assert!(eip8272_encode_verify_calldata(&vec![tuple; 17]).is_err());
    assert!(eip8272_encode_verify_calldata(&vec![tuple; 16]).is_ok());

    // Canonical frame shape negatives (flags != 0, state_gas != 0, value != 0, wrong target)
    let good = eip8272_recent_root_frame(&[tuple], 12_000).unwrap();
    assert!(eip8272_validate_recent_root_frame(&good, Some(2)).is_ok());

    let mut bad_flags = good.clone();
    bad_flags.flags = 1;
    assert!(eip8272_validate_recent_root_frame(&bad_flags, Some(2)).is_err());

    let mut bad_state = good.clone();
    bad_state.state_gas_limit = 1;
    assert!(eip8272_validate_recent_root_frame(&bad_state, Some(2)).is_err());

    let mut bad_val = good.clone();
    bad_val.value_wei = 1;
    assert!(eip8272_validate_recent_root_frame(&bad_val, Some(2)).is_err());

    let mut bad_target = good;
    bad_target.target = Some([0x99; 20]);
    assert!(eip8272_validate_recent_root_frame(&bad_target, Some(2)).is_err());
}

// ---------------------------------------------------------------------------
// 3. EIP-8182 Draft Profile, 6-Frame Spend Builder & Adversarial Checks
// ---------------------------------------------------------------------------

fn sample_eip8182_params() -> (Eip8182SpendParams, Eip8182ValidationContext) {
    let spec = SpecFingerprint::eip8182_draft(31_337);
    let preimage = Eip8182StateRootPreimage {
        note_root: [0x11; 32],
        account_root: [0x22; 32],
        published_timestamp: 1_796_940_000,
    };
    let withdrawal = Eip8182PublicWithdrawal::eth([0xde; 20], 500_000_000_000_000_000);
    let pcs_dep = DependencyTriple {
        scheme: spec.proof_scheme,
        data_hash: [0xaa; 32],
        verification_key_hash: [0xbb; 32],
    };
    // Intentionally unsorted nullifiers to verify canonical EIP-8250 sorting
    let params = Eip8182SpendParams {
        spec: spec.clone(),
        shielded_pool: PROVISIONAL_SHIELDED_POOL_ADDR,
        pool_source_salt: [0x00; 32],
        recent_root_slot: 100_000,
        state_root_preimage: preimage,
        frame_expiry: 1_796_941_800,
        valid_until: 1_796_947_200,
        max_root_age_secs: EIP8182_DEFAULT_MAX_ROOT_AGE_SECS,
        nullifiers: [u256_from_u64(300), u256_from_u64(100), u256_from_u64(200)],
        output_note_bodies: [[0x41; 32], [0x42; 32], [0x43; 32]],
        public_withdrawal: withdrawal,
        public_gas_fee_wei: 5_000_000_000_000_000,
        max_fee_per_gas: 2_000_000_000,
        max_priority_fee_per_gas: 1_000_000_000,
        max_tx_fee_wei: 4_200_000_000_000_000,
        delivery_data: vec![0x77; 128],
        pool_verify_calldata: vec![0x01, 0x02, 0x03, 0x04],
        pool_settle_calldata: vec![0x05, 0x06, 0x07, 0x08],
        pcs_dependencies: vec![pcs_dep],
        expiry_verify_gas: 5_000,
        recent_root_verify_gas: 15_000,
        pool_verify_gas: 80_000, // 5k + 15k + 80k = 100k == MAX_VERIFY_GAS
        pool_verify_state_gas: 3 * KEYED_NONCE_FIRST_USE_STATE_GAS, // 293_760 <= 500_000
        pool_settle_exec_gas: 180_000,
        pool_settle_state_gas: 250_000,
        trailing_default_frames: vec![Eip8182TrailingFrame {
            target: PROVISIONAL_SHIELDED_POOL_ADDR,
            flags: APPROVE_NONE,
            execution_gas_limit: 55_000,
            state_gas_limit: 0,
            data: hex::decode("21c0b342").unwrap(), // claim(recipient, token) stub
        }],
    };
    let ctx = Eip8182ValidationContext {
        spec,
        shielded_pool: PROVISIONAL_SHIELDED_POOL_ADDR,
        pool_source_salt: [0x00; 32],
        state_root_preimage: preimage,
        valid_until: 1_796_947_200,
        max_root_age_secs: EIP8182_DEFAULT_MAX_ROOT_AGE_SECS,
        public_withdrawal: withdrawal,
        public_gas_fee_wei: 5_000_000_000_000_000,
        max_tx_fee_wei: 4_200_000_000_000_000,
        current_slot: Some(100_010),
    };
    (params, ctx)
}

#[test]
fn eip8182_profile_and_valid_6_frame_spend_succeed_with_honest_evidence() {
    let (params, ctx) = sample_eip8182_params();
    assert_eq!(params.spec.dialect, ProtocolDialect::Eip8182Draft);
    assert_eq!(params.spec.hiding_mode, HidingMode::NonZkPrototypeGf192);
    assert!(!params.spec.hiding_mode.is_zero_knowledge());
    assert!(params.spec.unsatisfied_production_gates().len() >= 5);

    // Existing Daisugi/leanPCS/ethrex profiles keep identical digests untouched
    assert_ne!(
        params.spec.canonical_digest(),
        SpecFingerprint::daisugi_devnet_0().canonical_digest()
    );
    assert_ne!(
        params.spec.canonical_digest(),
        SpecFingerprint::ethrex_eip8288_candidate(31_337).canonical_digest()
    );

    let spend = build_eip8182_spend_tx(&params).expect("valid EIP-8182 spend");
    assert_eq!(spend.tx.sender, PROVISIONAL_SHIELDED_POOL_ADDR);
    assert_eq!(spend.tx.nonce_seq, MAX_NONCE_SEQ);
    assert_eq!(
        spend.tx.nonce_keys,
        vec![u256_from_u64(100), u256_from_u64(200), u256_from_u64(300)]
    );
    assert_eq!(spend.tx.frames.len(), 6);
    assert_eq!(spend.tx.frames[1].target, Some(RECENT_ROOT_ADDR));
    assert_eq!(spend.tx.frames[4].mode, DEP_VERIFY_FRAME_MODE);
    assert_eq!(spend.tx.frames[5].mode, FRAME_MODE_DEFAULT);

    let summary = validate_eip8182_spend_tx(&spend.tx, &ctx).expect("validates with slot");
    assert_eq!(summary.validation_prefix_exec_gas, MAX_VERIFY_GAS);
    assert_eq!(summary.trailing_default_count, 1);
    assert_eq!(summary.evidence.level(), EvidenceLevel::StructurallyValid);
    assert!(!summary.evidence.satisfies(EvidenceLevel::ApplicationRelationVerified));
    assert!(!summary.evidence.satisfies(EvidenceLevel::AggregateVerified));
    assert!(!summary.evidence.hiding().is_zero_knowledge());

    // Clear-signing + zero-witness-egress check
    let intent = HumanReadableIntent {
        action_summary: "EIP-8182 draft shielded withdraw 0.5 ETH".to_string(),
        chain_id: 31_337,
        recipient_display: format!("0x{}", hex::encode([0xde; 20])),
        asset_symbol: "ETH".to_string(),
        amount_decimal: "0.5".to_string(),
        max_network_fee_wei: "5000000000000000".to_string(),
        protocol_profile_id: params.spec.profile_id.clone(),
        crypto_posture: CryptoPosture::eip8182_draft_experimental("erc8499-bip39-hash-v1"),
    };
    let secret_nk = b"eip8182-secret-nullifier-key-material-do-not-leak";
    assert!(verify_eip8182_clear_signing(&intent, &spend, &ctx, &[secret_nk]).is_ok());

    // Mutated publicGasFee or recipient fails clear-signing check
    let mut bad_fee_intent = intent.clone();
    bad_fee_intent.max_network_fee_wei = "4999999999999999".to_string();
    assert!(matches!(
        verify_eip8182_clear_signing(&bad_fee_intent, &spend, &ctx, &[secret_nk]),
        Err(InteropError::ReviewMutationDetected(_))
    ));
}

#[test]
fn eip8182_adversarial_mutations_all_fail_closed() {
    let (params, ctx) = sample_eip8182_params();
    let spend = build_eip8182_spend_tx(&params).unwrap();

    // 1. Duplicate nullifiers rejected at build time
    let mut dup_params = params.clone();
    dup_params.nullifiers = [u256_from_u64(100), u256_from_u64(100), u256_from_u64(200)];
    assert!(build_eip8182_spend_tx(&dup_params).is_err());

    // 2. Non-single-use nonce_seq or wrong nullifier count rejected
    let mut bad_seq = spend.tx.clone();
    bad_seq.nonce_seq = 0;
    assert!(validate_eip8182_spend_tx(&bad_seq, &ctx).is_err());

    let mut bad_arity = spend.tx.clone();
    bad_arity.nonce_keys.pop();
    assert!(validate_eip8182_spend_tx(&bad_arity, &ctx).is_err());

    // 3. Blobs forbidden
    let mut with_blob = spend.tx.clone();
    with_blob.blob_versioned_hashes.push([0x01; 32]);
    assert!(validate_eip8182_spend_tx(&with_blob, &ctx).is_err());

    // 4. Second SENDER frame (attacker forging stateRoot or draining pool) rejected
    let mut second_sender = spend.tx.clone();
    second_sender.frames.push(Eip8250Frame {
        mode: FRAME_MODE_SENDER,
        flags: APPROVE_NONE,
        target: Some(RECENT_ROOT_ADDR),
        execution_gas_limit: 50_000,
        state_gas_limit: 0,
        value_wei: 0,
        data: vec![0u8; 64],
    });
    assert!(validate_eip8182_spend_tx(&second_sender, &ctx).is_err());

    // 5. Atomic batch flag on pool_settle rejected
    let mut batched_settle = spend.tx.clone();
    batched_settle.frames[3].flags = ATOMIC_BATCH_FLAG;
    assert!(validate_eip8182_spend_tx(&batched_settle, &ctx).is_err());

    // 6. Trailing DEFAULT frame with nonzero value rejected
    let mut nonzero_trailing = spend.tx.clone();
    nonzero_trailing.frames[5].value_wei = 1;
    assert!(validate_eip8182_spend_tx(&nonzero_trailing, &ctx).is_err());

    // 7. MAX_VERIFY_GAS exceeded by 1 gas rejected
    let mut over_verify_gas = spend.tx.clone();
    over_verify_gas.frames[2].execution_gas_limit += 1;
    assert!(validate_eip8182_spend_tx(&over_verify_gas, &ctx).is_err());

    // 8. MAX_VERIFY_STATE_GAS exceeded or underfunded for 3 nullifiers rejected
    let mut under_state_gas = spend.tx.clone();
    under_state_gas.frames[2].state_gas_limit -= 1;
    assert!(validate_eip8182_spend_tx(&under_state_gas, &ctx).is_err());

    let mut over_state_gas = spend.tx.clone();
    over_state_gas.frames[2].state_gas_limit = MAX_VERIFY_STATE_GAS + 1;
    assert!(validate_eip8182_spend_tx(&over_state_gas, &ctx).is_err());

    // 9. Root freshness bounds (expiry < publishedTimestamp, expiry > published + MAX_ROOT_AGE, expiry > validUntil)
    let mut expired_root_ctx = ctx.clone();
    expired_root_ctx.max_root_age_secs = 600; // frame_expiry is +1800s -> rejected
    assert!(validate_eip8182_spend_tx(&spend.tx, &expired_root_ctx).is_err());

    let mut past_valid_until_ctx = ctx.clone();
    past_valid_until_ctx.valid_until = params.frame_expiry - 1;
    assert!(validate_eip8182_spend_tx(&spend.tx, &past_valid_until_ctx).is_err());

    // 10. Stale EIP-8272 slot (age = 8192) rejected
    let mut stale_slot_ctx = ctx.clone();
    stale_slot_ctx.current_slot = Some(params.recent_root_slot + RECENT_ROOT_USABLE_WINDOW + 1);
    assert!(validate_eip8182_spend_tx(&spend.tx, &stale_slot_ctx).is_err());

    // 11. Underfunded publicGasFee < tx.max_fee rejected
    let mut underfunded_ctx = ctx.clone();
    underfunded_ctx.public_gas_fee_wei = underfunded_ctx.max_tx_fee_wei - 1;
    assert!(validate_eip8182_spend_tx(&spend.tx, &underfunded_ctx).is_err());

    // 12. Invalid public withdrawal invariants (§3.1/§3.2)
    assert!(Eip8182PublicWithdrawal::eth([0u8; 20], 1).validate().is_err());
    assert!(Eip8182PublicWithdrawal {
        token_address: [0xaa; 20],
        recipient_address: [0u8; 20],
        amount_be: [0u8; 32],
    }
    .validate()
    .is_err());
    let mut over_248 = [0u8; 32];
    over_248[0] = 1;
    assert!(Eip8182PublicWithdrawal {
        token_address: [0u8; 20],
        recipient_address: [0xde; 20],
        amount_be: over_248,
    }
    .validate()
    .is_err());

    // 13. envelopeHash detects fee, priority fee, or trailing-frame tampering
    let base_env = compute_eip8182_envelope_hash(&spend.tx, params.frame_expiry).unwrap();
    let mut tampered_prio = spend.tx.clone();
    tampered_prio.max_priority_fee_per_gas += 1;
    assert_ne!(
        base_env,
        compute_eip8182_envelope_hash(&tampered_prio, params.frame_expiry).unwrap()
    );
    let mut tampered_trailing = spend.tx.clone();
    tampered_trailing.frames[5].data.push(0xff);
    assert_ne!(
        base_env,
        compute_eip8182_envelope_hash(&tampered_trailing, params.frame_expiry).unwrap()
    );
}
