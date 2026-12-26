//! Independent F64 numerical reference for Dory 2.0 Fixture v1 (`per_loop`, `K = 1..=4`).

use super::{
    ADAPTER_RANK, COND_DIM, CONV_DIM, CONV_KERNEL, FFN, GDN_L2_EPS, GDP_INNER, GDP_K_DIM,
    GDP_K_HEADS, GDP_V_DIM, GDP_V_HEADS, HEAD_DIM, HIDDEN, INPUT_LAYERS, KV_HEADS, MAX_LOOPS,
    OUTPUT_LAYERS, PATTERN, Q_HEADS, RECURRENT_LAYERS, RMS_EPS, SUBSTEPS, TensorKind, VOCAB,
    tensor_f64,
};

#[derive(Debug, Clone)]
pub struct OracleTrace {
    pub virtual_layers: usize,
    pub hidden: Vec<Vec<f64>>,
    pub logits: Vec<Vec<f64>>,
    pub greedy_ids: Vec<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct GoldenCase {
    pub k: usize,
    pub virtual_layers: usize,
    pub greedy_ids: [u32; 3],
    pub hidden_last: [f64; HIDDEN],
    pub logits_last: [f64; VOCAB],
}

/// Frozen F64 golden outputs on `FIXTURE_TOKEN_IDS = [7, 4, 9]` for `K = 1, 2, 3, 4`.
pub const GOLDEN: [GoldenCase; MAX_LOOPS] = [
    GoldenCase {
        k: 1,
        virtual_layers: 5,
        greedy_ids: [1, 6, 13],
        hidden_last: [
            -0.454079182198,
            -0.721617742506,
            1.427521864903,
            -0.705397034783,
            -1.161246553192,
            0.710376196059,
            -0.004560690449,
            1.734261583871,
        ],
        logits_last: [
            -1.186301715992,
            0.832332032932,
            0.011307706911,
            0.532330405188,
            0.730182734241,
            0.081926621864,
            -0.059761414782,
            -0.786260453650,
            0.627054348020,
            0.731850332002,
            -0.893571346051,
            -0.012192553119,
            0.499925966567,
            1.076375614622,
            0.617332428195,
            -0.605938117928,
        ],
    },
    GoldenCase {
        k: 2,
        virtual_layers: 8,
        greedy_ids: [2, 10, 9],
        hidden_last: [
            0.024262430261,
            -0.991848058382,
            1.630507516141,
            -0.674676042933,
            -0.613540886635,
            0.641129197727,
            -0.535547940449,
            1.904982257588,
        ],
        logits_last: [
            -1.182348584106,
            0.714445917101,
            -0.621320423920,
            0.891490866438,
            0.360856904063,
            -0.215851209377,
            -0.308128897182,
            -1.489859650537,
            0.479698619713,
            1.355151144863,
            -0.475442642425,
            -0.073674912709,
            0.589755782991,
            1.215581049619,
            0.954448295261,
            -0.545983765732,
        ],
    },
    GoldenCase {
        k: 3,
        virtual_layers: 11,
        greedy_ids: [1, 11, 3],
        hidden_last: [
            -1.483761819662,
            0.448452779931,
            -1.578796486660,
            -0.738801153039,
            0.436945185546,
            -0.432159887889,
            -1.087958047387,
            0.278437262480,
        ],
        logits_last: [
            -0.376066410061,
            -0.961175589043,
            -0.253682520906,
            1.642652359151,
            -0.480424283135,
            0.071038120818,
            0.483076199013,
            0.591605344467,
            -1.023915128493,
            -0.027861270068,
            0.726799427916,
            0.926944197352,
            -2.048415350555,
            -1.516980135767,
            1.314051646390,
            -0.988122781925,
        ],
    },
    GoldenCase {
        k: 4,
        virtual_layers: 14,
        greedy_ids: [1, 11, 1],
        hidden_last: [
            0.433721718510,
            -0.437611695127,
            1.130534416227,
            -0.664065171173,
            -1.696948643613,
            0.839980423083,
            -1.206123008402,
            0.096048027586,
        ],
        logits_last: [
            -0.265883366284,
            1.480564036651,
            0.283495854433,
            -0.141656795288,
            0.574987260826,
            -0.556891208453,
            -0.502351520887,
            -1.349280275519,
            0.535133871450,
            0.416141342941,
            -0.056553153486,
            1.108413506323,
            1.053521786250,
            0.663063717765,
            0.068448156658,
            0.334548732488,
        ],
    },
];

fn sigmoid(x: f64) -> f64 {
    if x >= 0.0 {
        1.0 / (1.0 + (-x).exp())
    } else {
        let e = x.exp();
        e / (1.0 + e)
    }
}

fn silu(x: f64) -> f64 {
    x * sigmoid(x)
}

fn softplus(x: f64) -> f64 {
    if x > 0.0 {
        x + (-x).exp().ln_1p()
    } else {
        x.exp().ln_1p()
    }
}

fn matvec(w: &[f64], x: &[f64], n_in: usize) -> Vec<f64> {
    w.chunks_exact(n_in)
        .map(|row| row.iter().zip(x).map(|(a, b)| a * b).sum())
        .collect()
}

fn linear(prefix: &str, x: &[f64], n_in: usize, n_out: usize) -> Vec<f64> {
    let w = tensor_f64(&format!("{prefix}.weight"), n_in * n_out, TensorKind::Bf16);
    let b = tensor_f64(&format!("{prefix}.bias"), n_out, TensorKind::F32Bias);
    matvec(&w, x, n_in)
        .into_iter()
        .zip(b)
        .map(|(y, bv)| y + bv)
        .collect()
}

fn rms_norm(x: &[f64], w: &[f64], eps: f64) -> Vec<f64> {
    let mean_sq = x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64;
    let inv = 1.0 / (mean_sq + eps).sqrt();
    x.iter().zip(w).map(|(xv, wv)| xv * inv * wv).collect()
}

fn l2_norm_scaled(x: &[f64], scale: f64) -> Vec<f64> {
    let inv = scale / (x.iter().map(|v| v * v).sum::<f64>() + GDN_L2_EPS).sqrt();
    x.iter().map(|v| v * inv).collect()
}

fn build_condition(pass: usize, k_loops: usize) -> Vec<f64> {
    let progress = (pass + 1) as f64 / k_loops as f64;
    let budget = k_loops.min(MAX_LOOPS) as f64 / MAX_LOOPS as f64;
    let half = COND_DIM / 2;
    let freqs: Vec<f64> = (0..half)
        .map(|i| (i as f64 * (-100.0_f64.ln() / half as f64)).exp())
        .collect();
    let embed = |val: f64| -> Vec<f64> {
        let mut out = Vec::with_capacity(COND_DIM);
        out.extend(freqs.iter().map(|&f| (100.0 * val * f).cos()));
        out.extend(freqs.iter().map(|&f| (100.0 * val * f).sin()));
        out
    };
    let mut feat = embed(progress);
    feat.extend(embed(budget));
    let h: Vec<f64> = linear("loop_cond_up", &feat, 2 * COND_DIM, COND_DIM)
        .into_iter()
        .map(silu)
        .collect();
    linear("loop_cond_down", &h, COND_DIM, COND_DIM)
}

fn run_attn(h: &[Vec<f64>], p: usize) -> Vec<Vec<f64>> {
    let q_dim = Q_HEADS * HEAD_DIM;
    let kv_dim = KV_HEADS * HEAD_DIM;
    let wq = tensor_f64(
        &format!("blk.{p}.attn_q.weight"),
        HIDDEN * q_dim,
        TensorKind::Bf16,
    );
    let wk = tensor_f64(
        &format!("blk.{p}.attn_k.weight"),
        HIDDEN * kv_dim,
        TensorKind::Bf16,
    );
    let wv = tensor_f64(
        &format!("blk.{p}.attn_v.weight"),
        HIDDEN * kv_dim,
        TensorKind::Bf16,
    );
    let wo = tensor_f64(
        &format!("blk.{p}.attn_output.weight"),
        q_dim * HIDDEN,
        TensorKind::Bf16,
    );
    let qs: Vec<Vec<f64>> = h.iter().map(|r| matvec(&wq, r, HIDDEN)).collect();
    let ks: Vec<Vec<f64>> = h.iter().map(|r| matvec(&wk, r, HIDDEN)).collect();
    let vs: Vec<Vec<f64>> = h.iter().map(|r| matvec(&wv, r, HIDDEN)).collect();
    let inv_scale = 1.0 / (HEAD_DIM as f64).sqrt();
    let group = Q_HEADS / KV_HEADS;
    (0..h.len())
        .map(|t| {
            let mut ctx = vec![0.0; q_dim];
            for qh in 0..Q_HEADS {
                let kh = qh / group;
                let q_sl = &qs[t][qh * HEAD_DIM..(qh + 1) * HEAD_DIM];
                let scores: Vec<f64> = (0..=t)
                    .map(|s| {
                        let k_sl = &ks[s][kh * HEAD_DIM..(kh + 1) * HEAD_DIM];
                        q_sl.iter().zip(k_sl).map(|(a, b)| a * b).sum::<f64>() * inv_scale
                    })
                    .collect();
                let max_s = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let exps: Vec<f64> = scores.iter().map(|&sc| (sc - max_s).exp()).collect();
                let denom: f64 = exps.iter().sum();
                for (d, dst) in ctx[qh * HEAD_DIM..(qh + 1) * HEAD_DIM]
                    .iter_mut()
                    .enumerate()
                {
                    *dst = exps
                        .iter()
                        .enumerate()
                        .map(|(s, &e)| (e / denom) * vs[s][kh * HEAD_DIM + d])
                        .sum();
                }
            }
            matvec(&wo, &ctx, q_dim)
        })
        .collect()
}

fn run_gdp(h: &[Vec<f64>], p: usize) -> Vec<Vec<f64>> {
    let kd = GDP_K_HEADS * GDP_K_DIM;
    let vd = GDP_INNER;
    let wq = tensor_f64(
        &format!("blk.{p}.attn_q.weight"),
        HIDDEN * kd,
        TensorKind::Bf16,
    );
    let wk = tensor_f64(
        &format!("blk.{p}.attn_k.weight"),
        HIDDEN * SUBSTEPS * kd,
        TensorKind::Bf16,
    );
    let wv = tensor_f64(
        &format!("blk.{p}.attn_v.weight"),
        HIDDEN * SUBSTEPS * vd,
        TensorKind::Bf16,
    );
    let wz = tensor_f64(
        &format!("blk.{p}.attn_gate.weight"),
        HIDDEN * vd,
        TensorKind::Bf16,
    );
    let wa = tensor_f64(
        &format!("blk.{p}.ssm_alpha.weight"),
        HIDDEN * GDP_V_HEADS,
        TensorKind::Bf16,
    );
    let wb = tensor_f64(
        &format!("blk.{p}.ssm_beta.weight"),
        HIDDEN * SUBSTEPS * GDP_V_HEADS,
        TensorKind::Bf16,
    );
    let ssm_a = tensor_f64(&format!("blk.{p}.ssm_a"), GDP_V_HEADS, TensorKind::F32NegA);
    let ssm_dt = tensor_f64(
        &format!("blk.{p}.ssm_dt.bias"),
        GDP_V_HEADS,
        TensorKind::F32Bias,
    );
    let w_conv = tensor_f64(
        &format!("blk.{p}.ssm_conv1d.weight"),
        CONV_KERNEL * CONV_DIM,
        TensorKind::F32Conv,
    );
    let ssm_norm = tensor_f64(&format!("blk.{p}.ssm_norm.weight"), vd, TensorKind::F32Norm);
    let w_out = tensor_f64(
        &format!("blk.{p}.ssm_out.weight"),
        vd * HIDDEN,
        TensorKind::Bf16,
    );

    let mut win = vec![vec![0.0; CONV_DIM]; CONV_KERNEL - 1];
    let mut zs = Vec::with_capacity(h.len());
    for row in h {
        let mut pack = Vec::with_capacity(CONV_DIM);
        pack.extend(matvec(&wv, row, HIDDEN));
        pack.extend(matvec(&wk, row, HIDDEN));
        pack.extend(matvec(&wq, row, HIDDEN));
        win.push(pack);
        zs.push(matvec(&wz, row, HIDDEN));
    }

    let conv_out: Vec<Vec<f64>> = (0..h.len())
        .map(|t| {
            (0..CONV_DIM)
                .map(|c| {
                    let acc: f64 = (0..CONV_KERNEL)
                        .map(|j| win[t + j][c] * w_conv[c * CONV_KERNEL + j])
                        .sum();
                    silu(acc)
                })
                .collect()
        })
        .collect();

    let mut state = vec![vec![vec![0.0; GDP_V_DIM]; GDP_K_DIM]; GDP_V_HEADS];
    let q_scale = 1.0 / (GDP_K_DIM as f64).sqrt();
    let v_per_k = GDP_V_HEADS / GDP_K_HEADS;
    let g_size = vd / GDP_K_HEADS;
    let mut out = Vec::with_capacity(h.len());

    for (t, row) in h.iter().enumerate() {
        let a_lin = matvec(&wa, row, HIDDEN);
        let g_tok: Vec<f64> = a_lin
            .iter()
            .zip(&ssm_dt)
            .zip(&ssm_a)
            .map(|((&al, &dt), &sa)| softplus(al + dt) * sa)
            .collect();
        let b_sig: Vec<f64> = matvec(&wb, row, HIDDEN).into_iter().map(sigmoid).collect();
        let q_tok: Vec<Vec<f64>> = (0..GDP_K_HEADS)
            .map(|hk| {
                let off = SUBSTEPS * (vd + kd) + hk * GDP_K_DIM;
                l2_norm_scaled(&conv_out[t][off..off + GDP_K_DIM], q_scale)
            })
            .collect();

        let mut readout = vec![0.0; vd];
        for r in 0..SUBSTEPS {
            let k_r: Vec<Vec<f64>> = (0..GDP_K_HEADS)
                .map(|hk| {
                    let off = SUBSTEPS * vd + r * kd + hk * GDP_K_DIM;
                    l2_norm_scaled(&conv_out[t][off..off + GDP_K_DIM], 1.0)
                })
                .collect();
            for (hv, st) in state.iter_mut().enumerate() {
                let hk = hv / v_per_k;
                let kv = &k_r[hk];
                let v_off = r * vd + hv * GDP_V_DIM;
                let vv = &conv_out[t][v_off..v_off + GDP_V_DIM];
                let decay = if r == 0 { g_tok[hv].exp() } else { 1.0 };
                let beta = b_sig[r * GDP_V_HEADS + hv];
                for s_row in st.iter_mut() {
                    for cell in s_row.iter_mut() {
                        *cell *= decay;
                    }
                }
                let mut kv_mem = [0.0; GDP_V_DIM];
                for (s_row, &ki) in st.iter().zip(kv) {
                    for (acc, &cell) in kv_mem.iter_mut().zip(s_row) {
                        *acc += cell * ki;
                    }
                }
                let mut delta = [0.0; GDP_V_DIM];
                for ((d_out, &vj), &km) in delta.iter_mut().zip(vv).zip(&kv_mem) {
                    *d_out = (vj - km) * beta;
                }
                for (s_row, &ki) in st.iter_mut().zip(kv) {
                    for (cell, &dj) in s_row.iter_mut().zip(&delta) {
                        *cell += ki * dj;
                    }
                }
                if r == SUBSTEPS - 1 {
                    let qv = &q_tok[hk];
                    for (j, dst) in readout[hv * GDP_V_DIM..(hv + 1) * GDP_V_DIM]
                        .iter_mut()
                        .enumerate()
                    {
                        *dst = st.iter().zip(qv).map(|(s_row, &qi)| s_row[j] * qi).sum();
                    }
                }
            }
        }

        let gated: Vec<f64> = readout
            .iter()
            .zip(&zs[t])
            .map(|(&o, &z)| o * silu(z))
            .collect();
        let mut normed = Vec::with_capacity(vd);
        for grp in 0..GDP_K_HEADS {
            let range = grp * g_size..(grp + 1) * g_size;
            normed.extend(rms_norm(&gated[range.clone()], &ssm_norm[range], RMS_EPS));
        }
        out.push(matvec(&w_out, &normed, vd));
    }
    out
}

fn run_layer(xs: &[Vec<f64>], cond: Option<&[f64]>, p: usize) -> Vec<Vec<f64>> {
    let attn_norm = tensor_f64(
        &format!("blk.{p}.attn_norm.weight"),
        HIDDEN,
        TensorKind::F32Norm,
    );
    let mut h: Vec<Vec<f64>> = xs
        .iter()
        .map(|r| rms_norm(r, &attn_norm, RMS_EPS))
        .collect();
    let gate = cond.map(|c| {
        let scale: Vec<f64> = linear(&format!("blk.{p}.loop_gamma"), c, COND_DIM, HIDDEN)
            .into_iter()
            .map(|v| 1.0 + v)
            .collect();
        let beta = linear(&format!("blk.{p}.loop_beta"), c, COND_DIM, HIDDEN);
        let g: Vec<f64> = linear(&format!("blk.{p}.loop_gate"), c, COND_DIM, HIDDEN)
            .into_iter()
            .map(|v| 1.0 + v)
            .collect();
        let agate = linear(
            &format!("blk.{p}.loop_adapter_gate"),
            c,
            COND_DIM,
            ADAPTER_RANK,
        );
        let adown = tensor_f64(
            &format!("blk.{p}.loop_adapter_down.weight"),
            HIDDEN * ADAPTER_RANK,
            TensorKind::Bf16,
        );
        let aup = tensor_f64(
            &format!("blk.{p}.loop_adapter_up.weight"),
            ADAPTER_RANK * HIDDEN,
            TensorKind::Bf16,
        );
        for row in &mut h {
            for ((cell, &sc), &bt) in row.iter_mut().zip(&scale).zip(&beta) {
                *cell = *cell * sc + bt;
            }
            let ad: Vec<f64> = matvec(&adown, row, HIDDEN)
                .into_iter()
                .zip(&agate)
                .map(|(v, &ag)| v * ag)
                .collect();
            for (cell, up) in row.iter_mut().zip(matvec(&aup, &ad, ADAPTER_RANK)) {
                *cell += up;
            }
        }
        g
    });

    let sub = match PATTERN.as_bytes()[p] {
        b'-' => {
            let w_up = tensor_f64(
                &format!("blk.{p}.ffn_up.weight"),
                HIDDEN * FFN,
                TensorKind::Bf16,
            );
            let w_dn = tensor_f64(
                &format!("blk.{p}.ffn_down.weight"),
                FFN * HIDDEN,
                TensorKind::Bf16,
            );
            h.iter()
                .map(|r| {
                    let act: Vec<f64> = matvec(&w_up, r, HIDDEN)
                        .into_iter()
                        .map(|v| v.max(0.0).powi(2))
                        .collect();
                    matvec(&w_dn, &act, FFN)
                })
                .collect()
        }
        b'*' => run_attn(&h, p),
        _ => run_gdp(&h, p),
    };

    xs.iter()
        .zip(sub)
        .map(|(res, s)| {
            res.iter()
                .zip(s)
                .enumerate()
                .map(|(d, (&r, sv))| r + gate.as_ref().map_or(sv, |g| sv * g[d]))
                .collect()
        })
        .collect()
}

/// Computes full F64 teacher-forced hidden states, logits, greedy IDs, and virtual layer count.
pub fn oracle_trace(k: usize, ids: &[u32]) -> OracleTrace {
    assert!(
        (1..=MAX_LOOPS).contains(&k),
        "Dory2 oracle requires K in 1..=4, got {k}"
    );
    assert!(
        ids.iter().all(|&id| (id as usize) < VOCAB),
        "token id exceeds fixture vocab"
    );

    let tok_embd = tensor_f64("token_embd.weight", HIDDEN * VOCAB, TensorKind::Bf16);
    let out_norm = tensor_f64("output_norm.weight", HIDDEN, TensorKind::F32Norm);
    let out_w = tensor_f64("output.weight", HIDDEN * VOCAB, TensorKind::Bf16);
    let entry_norm = tensor_f64("loop_entry_norm.weight", HIDDEN, TensorKind::F32Norm);
    let alpha: Vec<f64> = tensor_f64("state_alpha.weight", HIDDEN, TensorKind::F32StateAlpha)
        .into_iter()
        .map(softplus)
        .collect();
    let conds: Vec<Vec<f64>> = (0..k).map(|pass| build_condition(pass, k)).collect();

    let mut cur: Vec<Vec<f64>> = ids
        .iter()
        .map(|&id| {
            let off = id as usize * HIDDEN;
            tok_embd[off..off + HIDDEN].to_vec()
        })
        .collect();
    for p in 0..INPUT_LAYERS {
        cur = run_layer(&cur, None, p);
    }

    let input_h = cur.clone();
    let mut state = cur;
    for (pass, c) in conds.iter().enumerate() {
        let loop_input: Vec<Vec<f64>> = state
            .iter()
            .zip(&input_h)
            .map(|(s, h)| s.iter().zip(h).map(|(a, b)| a + b).collect())
            .collect();
        let mut h = loop_input.clone();
        if pass > 0 {
            let eg: Vec<f64> = linear("loop_entry_gamma", c, COND_DIM, HIDDEN)
                .into_iter()
                .map(|v| 1.0 + v)
                .collect();
            let eb = linear("loop_entry_beta", c, COND_DIM, HIDDEN);
            let im = linear("loop_input_mix", c, COND_DIM, HIDDEN);
            for (row, ih) in h.iter_mut().zip(&input_h) {
                let nrm = rms_norm(row, &entry_norm, RMS_EPS);
                for d in 0..HIDDEN {
                    row[d] = nrm[d] * eg[d] + eb[d] + ih[d] * im[d];
                }
            }
        }
        for i in 0..RECURRENT_LAYERS {
            h = run_layer(&h, Some(c), INPUT_LAYERS + i);
        }
        let ex_off = if pass == 0 { 1.0 } else { 0.0 };
        let ex_gate: Vec<f64> = linear("loop_exit_gate", c, COND_DIM, HIDDEN)
            .into_iter()
            .map(|v| v + ex_off)
            .collect();
        for ((st, li), cur_row) in state.iter_mut().zip(&loop_input).zip(&h) {
            let su = linear("state_update", li, HIDDEN, HIDDEN);
            for d in 0..HIDDEN {
                let beta = sigmoid(su[d]) * alpha[d];
                let new_s = st[d] + beta * (cur_row[d] - st[d]);
                st[d] += (new_s - st[d]) * ex_gate[d];
            }
        }
    }

    let mut cur = state;
    for i in 0..OUTPUT_LAYERS {
        cur = run_layer(
            &cur,
            Some(&conds[k - 1]),
            INPUT_LAYERS + RECURRENT_LAYERS + i,
        );
    }
    let hidden: Vec<Vec<f64>> = cur
        .iter()
        .map(|r| rms_norm(r, &out_norm, RMS_EPS))
        .collect();
    let logits: Vec<Vec<f64>> = hidden.iter().map(|r| matvec(&out_w, r, HIDDEN)).collect();
    let greedy_ids: Vec<u32> = logits
        .iter()
        .map(|row| {
            let (mut best_i, mut best_v) = (0usize, f64::NEG_INFINITY);
            for (i, &v) in row.iter().enumerate() {
                if v > best_v {
                    best_i = i;
                    best_v = v;
                }
            }
            best_i as u32
        })
        .collect();
    OracleTrace {
        virtual_layers: INPUT_LAYERS + k * RECURRENT_LAYERS + OUTPUT_LAYERS,
        hidden,
        logits,
        greedy_ids,
    }
}

/// Returns independent F64 teacher-forced logits `[ids.len()][VOCAB]` for `k in 1..=4`.
pub fn oracle(k: usize, ids: &[u32]) -> Vec<Vec<f64>> {
    oracle_trace(k, ids).logits
}
