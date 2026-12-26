//! Partition, multi-step rollout, isolation, cancellation, and corruption E2E checks
//! against the frozen Dory 2.0 Fixture v1 independent F64 oracle.
#![cfg(feature = "fixture-pilot")]

mod support;

use cloak_dory::{CONTEXT, DoryLoops, Error, Message, Model, Options, Role};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

const LONG_IDS: [u32; 10] = [7, 4, 9, 14, 0, 15, 2, 11, 6, 3];
const INTERLEAVED_IDS: [u32; 8] = [12, 3, 8, 1, 15, 7, 4, 10];

fn assert_logits_close(actual: &[f32], expected: &[f64], label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: length mismatch");
    for (j, (&y, &gold)) in actual.iter().zip(expected).enumerate() {
        assert!(y.is_finite(), "{label} logit {j} non-finite: {y}");
        let tol = 2e-5 + 2e-4 * gold.abs();
        let err = (f64::from(y) - gold).abs();
        assert!(
            err <= tol,
            "{label} logit {j}: actual={y} expected={gold} err={err} tol={tol}"
        );
    }
}

fn argmax_f32(values: &[f32]) -> u32 {
    let mut best_i = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in values.iter().enumerate() {
        if v > best_v {
            best_i = i;
            best_v = v;
        }
    }
    best_i as u32
}

fn top_two_margin_f64(values: &[f64]) -> (f64, f64) {
    let mut top1 = f64::NEG_INFINITY;
    let mut top2 = f64::NEG_INFINITY;
    for &v in values {
        if v > top1 {
            top2 = top1;
            top1 = v;
        } else if v > top2 {
            top2 = v;
        }
    }
    (top1, top1 - top2)
}

fn bits_of(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}

fn run_sequence(model: &Model, k: u8, ids: &[u32]) -> (Vec<Vec<f32>>, usize) {
    let loops = DoryLoops::try_from(k).unwrap();
    let mut session = model.session(loops, 64).unwrap();
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        out.push(session.step(id, &|| false).unwrap());
    }
    (out, session.visits())
}

#[test]
fn dory_long_sequence_and_partition_invariance() {
    let bytes = support::fixture();
    assert_eq!(bytes.len(), support::FIXTURE_BYTES);
    assert_eq!(hex::encode(Sha256::digest(&bytes)), support::FIXTURE_SHA256);
    let model = Model::fixture(bytes).unwrap();

    // Cross-check frozen golden calibration table and oracle trace fields.
    for reference in &support::GOLDEN {
        let trace = support::oracle_trace(reference.k, &support::FIXTURE_TOKEN_IDS);
        assert_eq!(trace.virtual_layers, reference.virtual_layers);
        assert_eq!(trace.greedy_ids, reference.greedy_ids);
        for (&v, &g) in trace.hidden[2]
            .iter()
            .zip(&reference.hidden_last)
            .chain(trace.logits[2].iter().zip(&reference.logits_last))
        {
            assert!((v - g).abs() < 1e-9, "golden K={}", reference.k);
        }
    }

    // Exercise length > CONV_KERNEL (10 > 3) to force conv-history eviction across all K.
    let mut pos0_by_k: Vec<Vec<f32>> = Vec::with_capacity(4);
    for k in 1_u8..=4 {
        let ku = usize::from(k);
        let trace = support::oracle_trace(ku, &LONG_IDS);
        let expected = support::oracle(ku, &LONG_IDS);
        assert_eq!(trace.virtual_layers, 2 + 3 * ku);
        assert_eq!(trace.logits.len(), LONG_IDS.len());
        assert_eq!(expected.len(), LONG_IDS.len());

        let (full_out, full_visits) = run_sequence(&model, k, &LONG_IDS);
        assert_eq!(full_visits, LONG_IDS.len() * (2 + 3 * ku));
        for (pos, (actual, gold)) in full_out.iter().zip(&expected).enumerate() {
            assert_logits_close(actual, gold, &format!("K={k} long pos={pos}"));
            let (top1, margin) = top_two_margin_f64(gold);
            let guard = 2.0 * (2e-5 + 2e-4 * top1.abs());
            if margin > guard {
                assert_eq!(
                    argmax_f32(actual),
                    trace.greedy_ids[pos],
                    "K={k} long greedy pos={pos}"
                );
            }
        }
        pos0_by_k.push(full_out[0].clone());

        // Strict prefix causality: shorter prefixes must match full run bit-for-bit.
        for split in [1usize, 3, 6] {
            let (prefix_out, prefix_visits) = run_sequence(&model, k, &LONG_IDS[..split]);
            assert_eq!(prefix_visits, split * (2 + 3 * ku));
            for pos in 0..split {
                assert_eq!(
                    bits_of(&prefix_out[pos]),
                    bits_of(&full_out[pos]),
                    "K={k} prefix split={split} pos={pos} drifted"
                );
            }
        }
    }

    // Budget and pass-0 progress conditioning must make every K pair distinct at position 0.
    for (a, lhs) in pos0_by_k.iter().enumerate() {
        for (offset, rhs) in pos0_by_k[a + 1..].iter().enumerate() {
            let b = a + 1 + offset;
            let max_diff = lhs
                .iter()
                .zip(rhs)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                max_diff > 1e-3,
                "K={} and K={} collapsed at pos 0 (max_diff={max_diff})",
                a + 1,
                b + 1
            );
        }
    }
}

#[test]
fn dory_interleaved_sessions_threads_and_autoregressive_rollout() {
    let model = Model::fixture(support::fixture()).unwrap();

    // Interleave four simultaneously live sessions (K=1..=4) on one shared Model.
    let baselines: Vec<Vec<Vec<f32>>> = (1_u8..=4)
        .map(|k| run_sequence(&model, k, &INTERLEAVED_IDS).0)
        .collect();
    let mut sessions: Vec<_> = (1_u8..=4)
        .map(|k| model.session(DoryLoops::try_from(k).unwrap(), 32).unwrap())
        .collect();
    for (pos, &id) in INTERLEAVED_IDS.iter().enumerate() {
        for (idx, session) in sessions.iter_mut().enumerate() {
            let actual = session.step(id, &|| false).unwrap();
            assert_eq!(
                bits_of(&actual),
                bits_of(&baselines[idx][pos]),
                "interleaved K={} pos={pos}",
                idx + 1
            );
        }
    }
    for (idx, session) in sessions.iter().enumerate() {
        let ku = idx + 1;
        assert_eq!(session.visits(), INTERLEAVED_IDS.len() * (2 + 3 * ku));
    }

    // Sequential K=4 -> K=1 -> K=4 must show zero cross-run contamination.
    let (k4_a, _) = run_sequence(&model, 4, &INTERLEAVED_IDS);
    let _ = run_sequence(&model, 1, &LONG_IDS);
    let (k4_b, _) = run_sequence(&model, 4, &INTERLEAVED_IDS);
    for (pos, (a, b)) in k4_a.iter().zip(&k4_b).enumerate() {
        assert_eq!(bits_of(a), bits_of(b), "K=4 contamination at pos={pos}");
    }

    // Concurrent multi-thread sessions sharing &Model must match single-thread baselines bit-exact.
    let model_ref = &model;
    let (t2, t3, t4) = std::thread::scope(|scope| {
        let h2 = scope.spawn(|| run_sequence(model_ref, 2, &INTERLEAVED_IDS).0);
        let h3 = scope.spawn(|| run_sequence(model_ref, 3, &INTERLEAVED_IDS).0);
        let h4 = scope.spawn(|| run_sequence(model_ref, 4, &INTERLEAVED_IDS).0);
        (h2.join().unwrap(), h3.join().unwrap(), h4.join().unwrap())
    });
    for (idx, actual) in [(1usize, t2), (2, t3), (3, t4)] {
        for (pos, (got, want)) in actual.iter().zip(&baselines[idx]).enumerate() {
            assert_eq!(
                bits_of(got),
                bits_of(want),
                "threaded K={} pos={pos}",
                idx + 1
            );
        }
    }

    // Autoregressive rollout from seed must match teacher-forced replay and F64 oracle.
    for k in 1_u8..=4 {
        let ku = usize::from(k);
        let loops = DoryLoops::try_from(k).unwrap();
        let mut session = model.session(loops, 32).unwrap();
        let mut fed = support::FIXTURE_TOKEN_IDS.to_vec();
        let mut rollout_logits = Vec::new();
        for &id in &support::FIXTURE_TOKEN_IDS {
            rollout_logits.push(session.step(id, &|| false).unwrap());
        }
        for _ in 0..5 {
            let next = argmax_f32(rollout_logits.last().unwrap());
            fed.push(next);
            rollout_logits.push(session.step(next, &|| false).unwrap());
        }
        assert_eq!(session.visits(), fed.len() * (2 + 3 * ku));
        let (replayed, _) = run_sequence(&model, k, &fed);
        let oracle_logits = support::oracle(ku, &fed);
        for pos in 0..fed.len() {
            assert_eq!(
                bits_of(&rollout_logits[pos]),
                bits_of(&replayed[pos]),
                "rollout vs replay K={k} pos={pos}"
            );
            assert_logits_close(
                &rollout_logits[pos],
                &oracle_logits[pos],
                &format!("rollout K={k} pos={pos}"),
            );
        }
    }
}

#[test]
fn dory_context_cancel_and_poison_boundaries() {
    assert_eq!(DoryLoops::default().get(), 2);
    let mems: Vec<_> = (1_u8..=4)
        .map(|k| DoryLoops::try_from(k).unwrap().memory())
        .collect();
    for (idx, &m) in mems.iter().enumerate() {
        let k = (idx + 1) as u64;
        let attn_layers = 3 + 3 * k;
        let gdp_layers = 12 + 11 * k;
        assert_eq!(m.kv, attn_layers * CONTEXT as u64 * 2 * 8 * 128 * 4);
        assert_eq!(m.recurrent, gdp_layers * (96 * 64 * 32 + 3 * 11264) * 4);
    }
    assert_eq!(mems[3].kv * 2, mems[0].kv * 5);
    for w in mems.windows(2) {
        assert!(w[0].required_bytes() < w[1].required_bytes());
    }

    let model = Model::fixture(support::fixture()).unwrap();
    let k2 = DoryLoops::default();

    // Fixture has no tokenizer; chat formatting and generation must reject cleanly.
    let msg = [Message::new(Role::User, "hi")];
    assert!(matches!(
        model.prompt_ids(&msg, false, &|| false),
        Err(Error::Unsupported("missing tokenizer"))
    ));
    assert!(matches!(
        model.generate(&msg, &Options::default(), &|| false, |_| true),
        Err(Error::Unsupported("missing tokenizer"))
    ));

    // Context bounds: 0 and CONTEXT+1 rejected; exact cap stops on token cap+1.
    assert!(matches!(model.session(k2, 0), Err(Error::Input(_))));
    assert!(matches!(
        model.session(k2, CONTEXT + 1),
        Err(Error::Input(_))
    ));
    let mut capped = model.session(k2, 3).unwrap();
    for &id in &support::FIXTURE_TOKEN_IDS {
        capped.step(id, &|| false).unwrap();
    }
    assert!(matches!(capped.step(0, &|| false), Err(Error::Input(_))));

    // Invalid token ID must fail and poison the session against resumption.
    for bad_id in [support::VOCAB as u32, u32::MAX] {
        let mut bad_sess = model.session(k2, 8).unwrap();
        bad_sess.step(1, &|| false).unwrap();
        assert!(matches!(
            bad_sess.step(bad_id, &|| false),
            Err(Error::Input(_))
        ));
        assert!(matches!(bad_sess.step(1, &|| false), Err(Error::Input(_))));
    }

    // Sample Stop early, mid-step and in the last layer for each loop count.
    let ids = &support::FIXTURE_TOKEN_IDS;
    for k in 1_u8..=4 {
        let loops = DoryLoops::try_from(k).unwrap();
        let primed = || {
            let mut session = model.session(loops, 16).unwrap();
            session.step(ids[0], &|| false).unwrap();
            session
        };
        let polls = AtomicUsize::new(0);
        let clean = primed()
            .step(ids[1], &|| {
                polls.fetch_add(1, Ordering::Relaxed);
                false
            })
            .unwrap();
        let n = polls.into_inner();
        assert!(n > 5);
        for trigger in [1, 5, n / 4, n / 2, 3 * n / 4, n] {
            let mut session = primed();
            let polls = AtomicUsize::new(0);
            let stop = || polls.fetch_add(1, Ordering::Relaxed) + 1 >= trigger;
            assert!(
                matches!(session.step(ids[1], &stop), Err(Error::Cancelled)),
                "K={k} trigger={trigger} expected Cancelled"
            );
            // Partially updated state is unusable.
            assert!(matches!(session.step(0, &|| false), Err(Error::Input(_))));
        }
        let retry = primed().step(ids[1], &|| false).unwrap();
        assert_eq!(bits_of(&clean), bits_of(&retry));
    }
}

struct GgufIndex {
    kv_val_pos: HashMap<String, usize>,
    tensor_dtype_pos: HashMap<String, usize>,
    tensor_offset_pos: HashMap<String, usize>,
    tensor_data_pos: HashMap<String, usize>,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        slice
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }

    fn u64_usize(&mut self) -> usize {
        usize::try_from(u64::from_le_bytes(self.take(8).try_into().unwrap())).unwrap()
    }

    fn string(&mut self) -> String {
        let n = self.u64_usize();
        std::str::from_utf8(self.take(n)).unwrap().to_owned()
    }
}

fn index_fixture_gguf(bytes: &[u8]) -> GgufIndex {
    let mut cur = Cursor { bytes, pos: 0 };

    assert_eq!(cur.take(4), b"GGUF");
    assert_eq!(cur.u32(), 3);
    let tensor_count = cur.u64_usize();
    let kv_count = cur.u64_usize();

    let mut kv_val_pos = HashMap::new();
    for _ in 0..kv_count {
        let key = cur.string();
        let ty = cur.u32();
        kv_val_pos.insert(key, cur.pos);
        match ty {
            4..=6 => cur.pos += 4,
            7 => cur.pos += 1,
            8 => {
                let n = cur.u64_usize();
                cur.pos += n;
            }
            9 => {
                let elem_ty = cur.u32();
                let len = cur.u64_usize();
                match elem_ty {
                    5 => cur.pos += len * 4,
                    8 => {
                        for _ in 0..len {
                            let n = cur.u64_usize();
                            cur.pos += n;
                        }
                    }
                    other => panic!("unexpected array element type {other}"),
                }
            }
            other => panic!("unexpected kv type {other}"),
        }
    }

    let mut tensor_dtype_pos = HashMap::new();
    let mut tensor_offset_pos = HashMap::new();
    let mut rel_offsets = Vec::with_capacity(tensor_count);
    for _ in 0..tensor_count {
        let name = cur.string();
        let ndims = cur.u32() as usize;
        cur.pos += ndims * 8;
        let dtype_pos = cur.pos;
        let _dtype = cur.u32();
        let offset_pos = cur.pos;
        let rel = cur.u64_usize();
        tensor_dtype_pos.insert(name.clone(), dtype_pos);
        tensor_offset_pos.insert(name.clone(), offset_pos);
        rel_offsets.push((name, rel));
    }
    let data_base = cur.pos.next_multiple_of(support::ALIGNMENT);
    let mut tensor_data_pos = HashMap::new();
    for (name, rel) in rel_offsets {
        tensor_data_pos.insert(name, data_base + rel);
    }
    GgufIndex {
        kv_val_pos,
        tensor_dtype_pos,
        tensor_offset_pos,
        tensor_data_pos,
    }
}

#[test]
fn dory_rejects_corrupted_weights_and_header_invariants() {
    let base = support::fixture();
    let idx = index_fixture_gguf(&base);

    // Non-finite BF16 weights (NaN and +Inf) must fail with Error::NonFinite.
    for (tensor, bits) in [
        ("blk.3.ffn_up.weight", 0x7fc0_u16),
        ("blk.1.ssm_out.weight", 0x7f80_u16),
    ] {
        let mut bad = base.clone();
        let at = idx.tensor_data_pos[tensor];
        bad[at..at + 2].copy_from_slice(&bits.to_le_bytes());
        assert!(
            matches!(Model::fixture(bad), Err(Error::NonFinite)),
            "expected NonFinite for BF16 {tensor} bits=0x{bits:04x}"
        );
    }

    // Non-finite F32 weights (NaN and -Inf) must fail with Error::NonFinite.
    for (tensor, val) in [
        ("blk.0.attn_norm.weight", f32::NAN),
        ("blk.1.ssm_a", f32::NEG_INFINITY),
    ] {
        let mut bad = base.clone();
        let at = idx.tensor_data_pos[tensor];
        bad[at..at + 4].copy_from_slice(&val.to_le_bytes());
        assert!(
            matches!(Model::fixture(bad), Err(Error::NonFinite)),
            "expected NonFinite for F32 {tensor}"
        );
    }

    // Wrong GGUF version (2 instead of 3).
    {
        let mut bad = base.clone();
        bad[4..8].copy_from_slice(&2_u32.to_le_bytes());
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }

    // Unsupported cache mode string (same 8-byte length as "per_loop").
    {
        let mut bad = base.clone();
        let at = idx.kv_val_pos["dory2.recurrent_kv_cache_mode"] + 8;
        assert_eq!(&bad[at..at + 8], b"per_loop");
        bad[at..at + 8].copy_from_slice(b"bad_mode");
        assert!(matches!(Model::fixture(bad), Err(Error::Unsupported(_))));
    }

    // Corrupted layer pattern strings (same 5-byte length as "MM*--").
    for replacement in [b"MM---", b"MM*X-"] {
        let mut bad = base.clone();
        let at = idx.kv_val_pos["dory2.layer_pattern"] + 8;
        assert_eq!(&bad[at..at + 5], support::PATTERN.as_bytes());
        bad[at..at + 5].copy_from_slice(replacement);
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }

    // Disabled loop_input_mixing.
    {
        let mut bad = base.clone();
        let at = idx.kv_val_pos["dory2.loop_input_mixing"];
        assert_eq!(bad[at], 1);
        bad[at] = 0;
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }

    // Corrupted RMS epsilon (0.0 and NaN).
    for eps in [0.0_f32, f32::NAN] {
        let mut bad = base.clone();
        let at = idx.kv_val_pos["dory2.attention.layer_norm_rms_epsilon"];
        bad[at..at + 4].copy_from_slice(&eps.to_le_bytes());
        let result = Model::fixture(bad);
        if eps.is_nan() {
            assert!(matches!(result, Err(Error::NonFinite)));
        } else {
            assert!(matches!(result, Err(Error::Format(_))));
        }
    }

    // Invalid num_loops (0 and 5) and non-32 general.alignment.
    for (key, bad_val) in [
        ("dory2.num_loops", 0_u32),
        ("dory2.num_loops", 5_u32),
        ("general.alignment", 64_u32),
    ] {
        let mut bad = base.clone();
        let at = idx.kv_val_pos[key];
        bad[at..at + 4].copy_from_slice(&bad_val.to_le_bytes());
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }

    // Unsupported tensor dtype (F16 = 1 on BF16 tensor).
    {
        let mut bad = base.clone();
        let at = idx.tensor_dtype_pos["token_embd.weight"];
        bad[at..at + 4].copy_from_slice(&1_u32.to_le_bytes());
        assert!(matches!(Model::fixture(bad), Err(Error::Unsupported(_))));
    }

    // Unaligned tensor offset.
    {
        let mut bad = base.clone();
        let at = idx.tensor_offset_pos["token_embd.weight"];
        bad[at..at + 8].copy_from_slice(&1_u64.to_le_bytes());
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }

    // Overlapping tensor spans (point output_norm.weight at offset 0).
    {
        let mut bad = base.clone();
        let at = idx.tensor_offset_pos["output_norm.weight"];
        bad[at..at + 8].copy_from_slice(&0_u64.to_le_bytes());
        assert!(matches!(Model::fixture(bad), Err(Error::Format(_))));
    }
}
