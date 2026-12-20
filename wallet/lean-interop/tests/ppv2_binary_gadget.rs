//! Conformance & adversarial soundness tests for the GF(2) binary-field 1x2
//! `ValueConservation` carry-witness gadget against `ppv2-1x2-eth-vectors.json`.

use std::path::Path;

use cloak_lean_interop::{
    InteropError,
    ppv2_binary_gadget::{
        AMOUNT_BITS, BOUNDARY_CARRY_CONSTRAINTS, BinaryCarryWitness1x2, CARRY_BITS,
        GF2_FULL_ADDER_CONSTRAINTS, pack_carry_witness_words, synthesize_1x2_carry_witness,
        u128_to_le_bits, verify_1x2_carry_witness,
    },
};
use serde_json::Value;

#[test]
fn all_positive_ppv2_1x2_vectors_satisfy_gf2_carry_constraints() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join("fixtures/ppv2-1x2-eth-vectors.json");
    let raw = std::fs::read_to_string(&path).expect("read fixtures/ppv2-1x2-eth-vectors.json");
    let monorepo_copy =
        manifest_dir.join("../../docs/0xbow-compatibility-study/vectors/ppv2-1x2-eth-vectors.json");
    if monorepo_copy.exists() {
        let doc_raw = std::fs::read_to_string(&monorepo_copy)
            .expect("read monorepo ppv2-1x2-eth-vectors.json");
        assert_eq!(
            raw, doc_raw,
            "wallet/lean-interop/fixtures/ppv2-1x2-eth-vectors.json drifted from docs copy"
        );
    }
    let doc: Value = serde_json::from_str(&raw).expect("parse vectors JSON");
    let positives = doc["positiveVectors"]
        .as_array()
        .expect("positiveVectors array");
    assert!(positives.len() >= 2);

    for vec_obj in positives {
        let in_val: u128 = vec_obj["input"]["value"].as_str().unwrap().parse().unwrap();
        let in_label = vec_obj["input"]["label"].as_str().unwrap();
        let outputs = vec_obj["outputs"].as_array().unwrap();
        assert_eq!(outputs.len(), 2);
        let out0: u128 = outputs[0]["value"].as_str().unwrap().parse().unwrap();
        let out0_label = outputs[0]["label"].as_str().unwrap();
        let out1: u128 = outputs[1]["value"].as_str().unwrap().parse().unwrap();
        let out1_label = outputs[1]["label"].as_str().unwrap();
        let amount_out: u128 = vec_obj["amountOut"].as_str().unwrap().parse().unwrap();

        let witness = synthesize_1x2_carry_witness(
            in_val, out0, out1, amount_out, in_label, out0_label, out1_label,
        )
        .expect("positive PPv2 1x2 vector must satisfy GF(2) carry constraints");

        let audit = verify_1x2_carry_witness(&witness).expect("verify positive witness");
        assert_eq!(audit.in_val, in_val);
        assert_eq!(audit.out_val0, out0);
        assert_eq!(audit.out_val1, out1);
        assert_eq!(audit.amount_out, amount_out);
        assert_eq!(audit.partial_sum, out0 + out1);
        assert_eq!(
            audit.gf2_full_adder_constraints_checked,
            GF2_FULL_ADDER_CONSTRAINTS
        );
        assert_eq!(
            audit.boundary_carry_constraints_checked,
            BOUNDARY_CARRY_CONSTRAINTS
        );
        assert_eq!(
            audit.boolean_wires_checked,
            AMOUNT_BITS * 5 + CARRY_BITS * 2
        );

        let words = pack_carry_witness_words(&witness).expect("pack witness words");
        assert_eq!(words.len(), 20);
    }
}

#[test]
fn exhaustive_single_bit_carry_and_booleanity_tampering_rejected() {
    let base = synthesize_1x2_carry_witness(
        1_000_000_000_000_000_000,
        400_000_000_000_000_000,
        599_999_999_999_979_000,
        21_000,
        "1311768467463790320",
        "1311768467463790320",
        "1311768467463790320",
    )
    .expect("valid witness");

    for i in 0..CARRY_BITS {
        let mut t1 = base.clone();
        t1.carry1_bits[i] ^= 1;
        assert!(
            verify_1x2_carry_witness(&t1).is_err(),
            "carry1[{i}] flip must fail"
        );

        let mut t2 = base.clone();
        t2.carry2_bits[i] ^= 1;
        assert!(
            verify_1x2_carry_witness(&t2).is_err(),
            "carry2[{i}] flip must fail"
        );
    }

    for i in 0..AMOUNT_BITS {
        let mut tp = base.clone();
        tp.partial_sum_bits[i] ^= 1;
        assert!(
            verify_1x2_carry_witness(&tp).is_err(),
            "partial_sum[{i}] flip must fail"
        );
    }

    // Non-Boolean wire value (w = 2) violates GF(2) Booleanity w*(w+1)=0.
    let mut non_bool = base.clone();
    non_bool.out_val0_bits[3] = 2;
    assert!(matches!(
        verify_1x2_carry_witness(&non_bool),
        Err(InteropError::VerifierPrecheckFailed(msg)) if msg.contains("non-Boolean")
    ));
}

#[test]
fn overflow_value_inflation_and_zero_value_label_forgery_fail_closed() {
    // 1. 128-bit overflow wraparound (u128::MAX + 1 wraps to 0 mod 2^128) rejected by c[128] == 0.
    let overflow = synthesize_1x2_carry_witness(0, u128::MAX, 1, 0, "7", "7", "7");
    assert!(overflow.is_err(), "128-bit wraparound must fail closed");

    // 2. Value inflation (1 ETH in -> 1.1 ETH out) rejected.
    let inflated = synthesize_1x2_carry_witness(100, 60, 50, 0, "7", "7", "7");
    assert!(inflated.is_err(), "value creation must fail closed");

    // 3. AW-L-01 negative case: zero-value output carrying an unauthorized label rejected.
    let bad_zero_label = synthesize_1x2_carry_witness(100, 100, 0, 0, "7", "7", "999");
    assert!(matches!(
        bad_zero_label,
        Err(InteropError::VerifierPrecheckFailed(msg)) if msg.contains("AW-L-01")
    ));

    // 4. Constructive GF(2) XOR-without-carry forgery (1 + 1 = 0, carry=0) rejected.
    let forged_xor = BinaryCarryWitness1x2 {
        in_val_bits: u128_to_le_bits(0),
        out_val0_bits: u128_to_le_bits(1),
        out_val1_bits: u128_to_le_bits(1),
        amount_out_bits: u128_to_le_bits(0),
        partial_sum_bits: u128_to_le_bits(0),
        carry1_bits: vec![0u8; CARRY_BITS],
        carry2_bits: vec![0u8; CARRY_BITS],
        in_label: "7".into(),
        out_label0: "7".into(),
        out_label1: "7".into(),
    };
    assert!(verify_1x2_carry_witness(&forged_xor).is_err());
}

#[cfg(feature = "leanpcs-whir")]
#[test]
fn packed_carry_witness_whir_opening_is_honestly_pcs_opening_only_and_blocks_real_notes() {
    use cloak_lean_interop::{
        EvidenceLevel, ppv2_binary_gadget::prove_1x2_carry_witness_whir_opening,
        spec_profile::SpecFingerprint, traits::WitnessClassification,
    };

    let spec = SpecFingerprint::leanpcs_draft_pr15(31_337);
    let witness = synthesize_1x2_carry_witness(
        1_000_000_000_000_000_000,
        400_000_000_000_000_000,
        600_000_000_000_000_000,
        0,
        "1311768467463790320",
        "1311768467463790320",
        "1311768467463790320",
    )
    .expect("valid witness");

    assert!(matches!(
        prove_1x2_carry_witness_whir_opening(
            &spec,
            WitnessClassification::RealWalletNote,
            &witness,
            15
        ),
        Err(InteropError::NonZkPrototypeGuard(_))
    ));

    let opening = prove_1x2_carry_witness_whir_opening(
        &spec,
        WitnessClassification::SyntheticTestFixture,
        &witness,
        15,
    )
    .expect("synthetic WHIR opening over packed carry witness");
    assert_eq!(
        opening.whir.evidence.level(),
        EvidenceLevel::PcsOpeningVerified
    );
    assert!(
        opening
            .whir
            .evidence
            .satisfies(EvidenceLevel::PcsOpeningVerified)
    );
    assert!(
        !opening
            .whir
            .evidence
            .satisfies(EvidenceLevel::ApplicationRelationVerified)
    );
    assert!(!opening.whir.evidence.hiding().is_zero_knowledge());
}
