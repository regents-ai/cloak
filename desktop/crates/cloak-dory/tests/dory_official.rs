//! Select explicitly with the publisher's local BF16 file. Never fetch weights.
#![forbid(unsafe_code)]

use cloak_dory::{
    BACKEND, BYTES, CONTEXT, DoryLoops, Error, MODEL_ID, Message, Model, Options, Role, SHA256,
    Usage,
};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const PREFILL: [u32; 8] = [10, 25708, 1010, 11, 1010, 10, 3263, 1010];
const DECODE: usize = 4;
const Q1: &str = "What is two plus two? Only the number.";
const MARKERS: [&str; 4] = ["<think>", "</think>", "<|im_", "<tool_"];

fn clean(text: &str, u: &Usage) -> bool {
    let ok = !text.trim().is_empty() && u.input_tokens > 0 && u.output_tokens > 0;
    ok && !MARKERS.iter().any(|&t| text.contains(t))
}

fn greedy(loops: DoryLoops, thinking_tokens: usize, max_tokens: usize) -> Options {
    Options {
        loops,
        temperature: 0.0,
        thinking_tokens,
        max_tokens,
        ..Options::default()
    }
}

fn fixed_run(model: &Model, loops: DoryLoops, pass: &str, cancel: bool) -> (Vec<u32>, u128) {
    let k = loops.get();
    let mut s = model.session(loops, CONTEXT).unwrap();
    let mut t = Instant::now();
    let mut logits = Vec::new();
    for id in PREFILL {
        logits = s.step(id, &|| false).unwrap();
    }
    let pre_ms = t.elapsed().as_millis();
    let mut out = Vec::with_capacity(DECODE + 1);
    t = Instant::now();
    for step in 0..=DECODE {
        let best = (0..logits.len())
            .max_by(|&a, &b| logits[a].total_cmp(&logits[b]))
            .unwrap();
        out.push(best as u32);
        if step < DECODE {
            logits = s.step(best as u32, &|| false).unwrap();
        }
    }
    let (dec_ms, p, v) = (t.elapsed().as_millis(), PREFILL.len(), s.visits());
    assert_eq!(v, (p + DECODE) * (28 + 24 * usize::from(k)));
    eprintln!("fixed k={k} {pass} pre={p} pre_ms={pre_ms} dec={DECODE} dec_ms={dec_ms} visits={v}");
    let mut cancel_us = 0;
    if cancel {
        let (n, at) = (AtomicUsize::new(0), OnceLock::new());
        let stop = || {
            let hit = n.fetch_add(1, Ordering::Relaxed) >= 32;
            if hit {
                let _ = at.set(Instant::now());
            }
            hit
        };
        let err = s.step(PREFILL[0], &stop);
        cancel_us = at.get().unwrap().elapsed().as_micros();
        assert!(matches!(err, Err(Error::Cancelled)));
        let retry = s.step(PREFILL[0], &|| false);
        assert!(matches!(retry, Err(Error::Input(_))));
    }
    (out, cancel_us)
}

fn run_gen(model: &Model, prompt: &[Message], opts: &Options) -> (String, Usage, u128, u128) {
    let (mut text, start, mut first) = (String::new(), Instant::now(), None);
    let u = model
        .generate(prompt, opts, &|| false, |s| {
            first.get_or_insert_with(|| start.elapsed());
            text.push_str(s);
            true
        })
        .unwrap();
    let (f_ms, ms) = (first.unwrap().as_millis(), start.elapsed().as_millis());
    (text, u, f_ms, ms)
}

#[test]
#[ignore = "needs the official Dory BF16 GGUF and enough physical memory"]
fn dory_real_gguf() {
    let path = std::env::var_os("CLOAK_DORY_GGUF").expect("Set CLOAK_DORY_GGUF");
    let t0 = Instant::now();
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("Open GGUF: {:?}", e.kind()));
    let model =
        Model::load(file, DoryLoops::MAX, &|| false).unwrap_or_else(|e| panic!("Load GGUF: {e}"));
    let (load_ms, thr) = (t0.elapsed().as_millis(), rayon::current_num_threads());
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    eprintln!(
        "env os={os} arch={arch} cpus={cpus} threads={thr} model={MODEL_ID} backend={BACKEND} \
         bytes={BYTES} sha256={SHA256} context={CONTEXT} cache=per_loop load_ms={load_ms}"
    );
    for k in [2_u8, 1, 3, 4] {
        let loops = DoryLoops::try_from(k).unwrap();
        let (first_ids, step_us) = fixed_run(&model, loops, "first", true);
        assert!(first_ids == fixed_run(&model, loops, "warm", false).0);
        let opts = greedy(loops, 0, 16);
        let mut prompt = vec![Message::new(Role::User, Q1)];
        let (answer, res, f_ms, ms) = run_gen(&model, &prompt, &opts);
        assert!(clean(&answer, &res) && answer.contains('4'));
        prompt.push(Message::new(Role::Assistant, &answer));
        prompt.push(Message::new(Role::User, "Add one. Only the number."));
        let (mut parts, mut stop_t) = (0usize, None);
        let err = model.generate(&prompt, &opts, &|| false, |_| {
            parts += 1;
            stop_t = Some(Instant::now());
            false
        });
        let gen_us = stop_t.unwrap().elapsed().as_micros();
        assert!(matches!(err, Err(Error::Cancelled)) && parts == 1);
        let (fresh, fo, _, _) = run_gen(&model, &prompt[..1], &opts);
        let same_u = (fo.input_tokens, fo.output_tokens) == (res.input_tokens, res.output_tokens);
        assert!(fresh == answer && same_u);
        let (next, out, nf_ms, n_ms) = run_gen(&model, &prompt, &opts);
        assert!(clean(&next, &out) && out.input_tokens > res.input_tokens && next.contains('5'));
        let req = loops.memory().required_bytes();
        let (i1, o1) = (res.input_tokens, res.output_tokens);
        let (i2, o2) = (out.input_tokens, out.output_tokens);
        eprintln!(
            "K={k} req_bytes={req} first_ms={f_ms} elapsed_ms={ms} in={i1} out={o1} has_four=true \
             step_cancel_us={step_us} gen_cancel_us={gen_us} fresh_clean=true resumed=true \
             next_first_ms={nf_ms} next_ms={n_ms} next_in={i2} next_out={o2} has_five=true"
        );
    }
    let think = greedy(DoryLoops::default(), 12, 28);
    let (ans, u, f_ms, ms) = run_gen(&model, &[Message::new(Role::User, Q1)], &think);
    assert!(clean(&ans, &u));
    let (k, b, vis) = (think.loops.get(), think.thinking_tokens, ans.len());
    let (i, o, f) = (u.input_tokens, u.output_tokens, ans.contains('4'));
    eprintln!(
        "thinking k={k} budget={b} first_ms={f_ms} elapsed_ms={ms} in={i} out={o} \
         visible_bytes={vis} markers_hidden=true has_four={f}"
    );
}
