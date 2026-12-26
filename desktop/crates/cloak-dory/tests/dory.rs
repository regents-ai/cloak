//! Offline end-to-end checks, independent of any installed weights or inference server.
#![cfg(feature = "fixture-pilot")]

mod support;
use cloak_dory::{DoryLoops, Model};

#[test]
fn dory_per_loop_state_matches_independent_reference() {
    use sha2::{Digest, Sha256};
    let bytes = support::fixture();
    assert_eq!(bytes.len(), support::FIXTURE_BYTES);
    assert_eq!(hex::encode(Sha256::digest(&bytes)), support::FIXTURE_SHA256);
    let model = Model::fixture(bytes).unwrap();
    for reference in &support::GOLDEN {
        let trace = support::oracle_trace(reference.k, &support::FIXTURE_TOKEN_IDS);
        assert_eq!(trace.virtual_layers, reference.virtual_layers);
        assert_eq!(trace.greedy_ids, reference.greedy_ids);
        for (&value, &gold) in trace.hidden[2]
            .iter()
            .zip(&reference.hidden_last)
            .chain(trace.logits[2].iter().zip(&reference.logits_last))
        {
            assert!((value - gold).abs() < 1e-9, "calibration K={}", reference.k);
        }
        let mut session = model
            .session(DoryLoops::try_from(reference.k as u8).unwrap(), 32)
            .unwrap();
        for (pos, id) in support::FIXTURE_TOKEN_IDS.into_iter().enumerate() {
            let actual = session.step(id, &|| false).unwrap();
            let best = actual
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            assert_eq!(best as u32, reference.greedy_ids[pos]);
            for (&y, &gold) in actual.iter().zip(&trace.logits[pos]) {
                assert!((f64::from(y) - gold).abs() <= 0.00002 + 0.0002 * gold.abs());
            }
        }
    }
    for k in [4, 1, 2, 3, 4] {
        let loops = DoryLoops::try_from(k as u8).unwrap();
        let ids = [1, 4, 3];
        let expected = support::oracle(k, &ids);
        assert_eq!(expected.len(), ids.len());
        let mut session = model.session(loops, 32).unwrap();
        for (i, &id) in ids.iter().enumerate() {
            let out = session.step(id, &|| false).unwrap();
            assert_eq!(out.len(), expected[i].len());
            for (j, (&y, &gold)) in out.iter().zip(&expected[i]).enumerate() {
                let error = (f64::from(y) - gold).abs();
                assert!(
                    error <= 0.00002 + 0.0002 * gold.abs(),
                    "K={k} pos={i} logit {j}: {y} vs {gold}"
                );
            }
        }
        assert_eq!(session.visits(), ids.len() * (2 + k * 3));
        assert!(session.step(0, &|| true).is_err());
    }
}

#[test]
fn dory_rejects_damaged_graph_and_unqualified_inputs() {
    for k in [0_u8, 5, u8::MAX] {
        assert!(DoryLoops::try_from(k).is_err());
    }
    let bytes = support::fixture();
    for n in [0, 4, 32, bytes.len() / 2, bytes.len() - 1] {
        assert!(Model::fixture(bytes[..n].to_vec()).is_err());
    }
    for key in [b"GGUF".as_slice(), b"dory2", b"attn_norm", b"loop_gate"] {
        let mut bad = bytes.clone();
        let at = bad.windows(key.len()).position(|w| w == key).unwrap();
        bad[at] = b'!';
        assert!(Model::fixture(bad).is_err());
    }
}

/// Run in a memory-limited container with a sparse, model-sized regular file.
#[test]
#[ignore = "requires a memory-limited process and CLOAK_DORY_SPARSE"]
fn dory_rejects_low_memory_before_reading_weights() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let path = std::env::var_os("CLOAK_DORY_SPARSE").expect("Set CLOAK_DORY_SPARSE");
    for k in 1..=4 {
        let loops = DoryLoops::try_from(k).unwrap();
        assert!(matches!(
            loops.memory().check_available(),
            Err(cloak_dory::Error::Capacity)
        ));
        let file = std::fs::File::open(&path).unwrap();
        assert_eq!(file.metadata().unwrap().len(), cloak_dory::BYTES);
        let polls = AtomicUsize::new(0);
        // Stop before the first chunk even if run on an unconstrained machine.
        let load = Model::load(file, loops, &|| polls.fetch_add(1, Ordering::Relaxed) > 0);
        assert!(matches!(load, Err(cloak_dory::Error::Capacity)), "K={k}");
        assert_eq!(polls.load(Ordering::Relaxed), 1);
    }
}
