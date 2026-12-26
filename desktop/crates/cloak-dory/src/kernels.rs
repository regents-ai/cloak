//! Portable CPU kernels for NVIDIA Dory 2.0 layer mixers.
//!
//! Covers the three physical layer types selected by `Config::pattern[block]`:
//! - `b'-'`: squared-ReLU feed-forward network
//! - `b'*'`: causal grouped-query attention without rotary embeddings
//! - `b'M'`: Gated DeltaProduct (GDP) with causal depthwise convolution,
//!   rectangular per-head state, single per-token decay, ordered Householder
//!   substeps, SiLU output gating, and grouped RMS normalization.

use crate::{Cancel, Config, Error, Result, Weights, check};
use rayon::prelude::*;
use zeroize::Zeroize;

const QK_NORM_EPS: f32 = 1e-6;
const STACK_HEAD_DIM: usize = 256;

/// Persistent per-logical-layer state owned by one generation session.
///
/// Each virtual layer receives its own `LayerState` so weights can be shared
/// across recurrent passes without sharing KV, convolution, or GDP state.
#[derive(Default)]
pub(crate) struct LayerState {
    k_cache: Vec<Vec<f32>>,
    v_cache: Vec<Vec<f32>>,
    attn_out: Vec<f32>,
    conv_hist: Vec<f32>,
    gdp_state: Vec<f32>,
}

impl LayerState {
    pub(super) fn allocated_bytes(&self) -> u64 {
        let kv: usize = self
            .k_cache
            .iter()
            .chain(&self.v_cache)
            .map(Vec::capacity)
            .sum();
        let recurrent = self.conv_hist.capacity() + self.gdp_state.capacity();
        (kv + recurrent) as u64 * size_of::<f32>() as u64
    }
}

impl Drop for LayerState {
    fn drop(&mut self) {
        for head in &mut self.k_cache {
            head.zeroize();
        }
        for head in &mut self.v_cache {
            head.zeroize();
        }
        self.attn_out.zeroize();
        self.conv_hist.zeroize();
        self.gdp_state.zeroize();
    }
}

/// Stable RMS normalization in place using `f64` sum-of-squares accumulation.
pub(crate) fn rms(x: &mut [f32], scale: &[f32], eps: f32) {
    assert_eq!(x.len(), scale.len(), "rms scale length mismatch");
    if x.is_empty() {
        return;
    }
    let mut sum = 0.0f64;
    for &v in x.iter() {
        let d = f64::from(v);
        sum += d * d;
    }
    let inv = 1.0 / (sum / x.len() as f64 + f64::from(eps)).sqrt();
    for (v, &w) in x.iter_mut().zip(scale.iter()) {
        *v = (f64::from(*v) * inv * f64::from(w)) as f32;
    }
}

#[inline]
pub(crate) fn sigmoid(x: f32) -> f32 {
    if x >= 0.0 {
        1.0 / (1.0 + (-x).exp())
    } else {
        let e = x.exp();
        e / (1.0 + e)
    }
}

#[inline]
pub(crate) fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

#[inline]
pub(crate) fn softplus(x: f32) -> f32 {
    if x > 0.0 {
        x + (-x).exp().ln_1p()
    } else {
        x.exp().ln_1p()
    }
}

/// Execute the physical mixer branch (`-`, `*`, or `M`) for `block`.
///
/// Callers apply pre-norm, loop conditioning, and loop adapters before `mix`,
/// and apply any residual gate and residual addition after `mix`.
pub(crate) fn mix(
    w: &Weights,
    block: usize,
    x: &[f32],
    state: &mut LayerState,
    stop: Cancel<'_>,
) -> Result<Vec<f32>> {
    check(stop)?;
    let cfg = &w.cfg;
    let Some(&kind) = cfg.pattern.get(block) else {
        return Err(Error::Format("layer pattern"));
    };
    if cfg.hidden == 0 || x.len() != cfg.hidden {
        return Err(Error::Format("hidden width"));
    }
    if !x.iter().all(|v| v.is_finite()) {
        return Err(Error::NonFinite);
    }
    let out = match kind {
        b'-' => mlp(w, block, x, stop)?,
        b'*' => attention(w, block, x, state, stop)?,
        b'M' => gdp(w, block, x, state, stop)?,
        _ => return Err(Error::Format("layer kind")),
    };
    if out.len() != cfg.hidden {
        return Err(Error::Format("layer output"));
    }
    if !out.iter().all(|v| v.is_finite()) {
        return Err(Error::NonFinite);
    }
    Ok(out)
}

fn mlp(w: &Weights, block: usize, x: &[f32], stop: Cancel<'_>) -> Result<Vec<f32>> {
    let cfg = &w.cfg;
    if cfg.ffn == 0 {
        return Err(Error::Format("ffn width"));
    }
    let mut hidden = w.project(&format!("blk.{block}.ffn_up.weight"), x, stop)?;
    if hidden.len() != cfg.ffn {
        return Err(Error::Format("ffn width"));
    }
    for v in &mut hidden {
        if *v > 0.0 {
            *v *= *v;
        } else if *v <= 0.0 {
            *v = 0.0;
        }
    }
    let out = w.project(&format!("blk.{block}.ffn_down.weight"), &hidden, stop)?;
    if out.len() != cfg.hidden {
        return Err(Error::Format("ffn output"));
    }
    Ok(out)
}

fn attention(
    w: &Weights,
    block: usize,
    x: &[f32],
    state: &mut LayerState,
    stop: Cancel<'_>,
) -> Result<Vec<f32>> {
    let cfg = &w.cfg;
    let (heads, kv_heads, head_dim) = (cfg.heads, cfg.kv_heads, cfg.head_dim);
    if heads == 0 || kv_heads == 0 || head_dim == 0 || !heads.is_multiple_of(kv_heads) {
        return Err(Error::Format("attention shape"));
    }
    let q_dim = heads
        .checked_mul(head_dim)
        .ok_or(Error::Format("attention shape"))?;
    let kv_dim = kv_heads
        .checked_mul(head_dim)
        .ok_or(Error::Format("attention shape"))?;

    let q = w.project(&format!("blk.{block}.attn_q.weight"), x, stop)?;
    let k = w.project(&format!("blk.{block}.attn_k.weight"), x, stop)?;
    let v = w.project(&format!("blk.{block}.attn_v.weight"), x, stop)?;
    if q.len() != q_dim || k.len() != kv_dim || v.len() != kv_dim {
        return Err(Error::Format("attention projection"));
    }
    if !q.iter().all(|v| v.is_finite())
        || !k.iter().all(|v| v.is_finite())
        || !v.iter().all(|v| v.is_finite())
    {
        return Err(Error::NonFinite);
    }

    check(stop)?;
    if state.k_cache.is_empty() && state.v_cache.is_empty() {
        state.k_cache = vec![Vec::new(); kv_heads];
        state.v_cache = vec![Vec::new(); kv_heads];
    } else if state.k_cache.len() != kv_heads || state.v_cache.len() != kv_heads {
        return Err(Error::Format("kv state"));
    }
    let prev_len = state.k_cache[0].len();
    if !prev_len.is_multiple_of(head_dim)
        || state.k_cache.iter().any(|h| h.len() != prev_len)
        || state.v_cache.iter().any(|h| h.len() != prev_len)
    {
        return Err(Error::Format("kv state"));
    }
    for (kh, (kc, vc)) in state
        .k_cache
        .iter_mut()
        .zip(state.v_cache.iter_mut())
        .enumerate()
    {
        let start = kh * head_dim;
        let end = start + head_dim;
        kc.try_reserve(head_dim).map_err(|_| Error::Capacity)?;
        vc.try_reserve(head_dim).map_err(|_| Error::Capacity)?;
        kc.extend_from_slice(&k[start..end]);
        vc.extend_from_slice(&v[start..end]);
    }

    let seq_len = state.k_cache[0].len() / head_dim;
    state.attn_out.resize(q_dim, 0.0);
    let group = heads / kv_heads;
    let k_cache: &[Vec<f32>] = &state.k_cache;
    let v_cache: &[Vec<f32>] = &state.v_cache;
    let attn_out: &mut [f32] = &mut state.attn_out;

    if seq_len >= 64 && heads >= 4 {
        attn_out
            .par_chunks_exact_mut(head_dim)
            .enumerate()
            .try_for_each(|(head, out_head)| {
                check(stop)?;
                let kv_head = head / group;
                let q_head = &q[head * head_dim..(head + 1) * head_dim];
                attend_head(q_head, &k_cache[kv_head], &v_cache[kv_head], out_head, stop)
            })?;
    } else {
        attn_out
            .chunks_exact_mut(head_dim)
            .enumerate()
            .try_for_each(|(head, out_head)| {
                check(stop)?;
                let kv_head = head / group;
                let q_head = &q[head * head_dim..(head + 1) * head_dim];
                attend_head(q_head, &k_cache[kv_head], &v_cache[kv_head], out_head, stop)
            })?;
    }

    let out = w.project(&format!("blk.{block}.attn_output.weight"), attn_out, stop)?;
    if out.len() != cfg.hidden {
        return Err(Error::Format("attention output"));
    }
    Ok(out)
}

fn attend_head(
    q: &[f32],
    k_hist: &[f32],
    v_hist: &[f32],
    out: &mut [f32],
    stop: Cancel<'_>,
) -> Result<()> {
    let head_dim = q.len();
    debug_assert_eq!(out.len(), head_dim);
    let mut stack_acc = [0.0f64; STACK_HEAD_DIM];
    let mut heap_acc = Vec::new();
    let acc: &mut [f64] = if head_dim <= STACK_HEAD_DIM {
        &mut stack_acc[..head_dim]
    } else {
        heap_acc.resize(head_dim, 0.0);
        &mut heap_acc[..]
    };
    let res = attend_head_inner(q, k_hist, v_hist, acc, out, stop);
    acc.zeroize();
    res
}

fn attend_head_inner(
    q: &[f32],
    k_hist: &[f32],
    v_hist: &[f32],
    acc: &mut [f64],
    out: &mut [f32],
    stop: Cancel<'_>,
) -> Result<()> {
    let head_dim = q.len();
    let scale = 1.0 / (head_dim as f64).sqrt();
    let mut max_s = f64::NEG_INFINITY;
    let mut sum = 0.0f64;
    let mut seen = false;
    for (step, (kt, vt)) in k_hist
        .chunks_exact(head_dim)
        .zip(v_hist.chunks_exact(head_dim))
        .enumerate()
    {
        if step.is_multiple_of(256) {
            check(stop)?;
        }
        let s = dot_f64(q, kt) * scale;
        if !s.is_finite() {
            return Err(Error::NonFinite);
        }
        if !seen {
            seen = true;
            max_s = s;
            sum = 1.0;
            for (a, &v) in acc.iter_mut().zip(vt) {
                *a = f64::from(v);
            }
        } else if s > max_s {
            let rescale = (max_s - s).exp();
            sum = sum * rescale + 1.0;
            for (a, &v) in acc.iter_mut().zip(vt) {
                *a = *a * rescale + f64::from(v);
            }
            max_s = s;
        } else {
            let weight = (s - max_s).exp();
            sum += weight;
            for (a, &v) in acc.iter_mut().zip(vt) {
                *a += weight * f64::from(v);
            }
        }
    }
    if !seen || !sum.is_finite() || sum <= 0.0 {
        return Err(Error::NonFinite);
    }
    let inv = 1.0 / sum;
    for (o, &a) in out.iter_mut().zip(acc.iter()) {
        *o = (a * inv) as f32;
    }
    Ok(())
}

struct GdpDims {
    sk: usize,
    hk: usize,
    hv: usize,
    sv: usize,
    m: usize,
    d_conv: usize,
    kd: usize,
    vd: usize,
    m_vd: usize,
    m_kd: usize,
    m_hv: usize,
    conv_w_len: usize,
    conv_hist_len: usize,
    head_state: usize,
    gdp_state_len: usize,
    eps: f32,
}

fn gdp_dims(cfg: &Config) -> Result<GdpDims> {
    let (sk, hk, hv, sv, m, d_conv, eps) = (
        cfg.key_dim,
        cfg.key_heads,
        cfg.value_heads,
        cfg.value_dim,
        cfg.steps,
        cfg.kernel,
        cfg.eps,
    );
    if sk == 0
        || hk == 0
        || hv == 0
        || sv == 0
        || m == 0
        || d_conv == 0
        || !hv.is_multiple_of(hk)
        || !eps.is_finite()
        || eps <= 0.0
    {
        return Err(Error::Format("gdp shape"));
    }
    let kd = sk.checked_mul(hk).ok_or(Error::Format("gdp shape"))?;
    let vd = sv.checked_mul(hv).ok_or(Error::Format("gdp shape"))?;
    let m_vd = m.checked_mul(vd).ok_or(Error::Format("gdp shape"))?;
    let m_kd = m.checked_mul(kd).ok_or(Error::Format("gdp shape"))?;
    let cd = m_vd
        .checked_add(m_kd)
        .and_then(|n| n.checked_add(kd))
        .ok_or(Error::Format("gdp shape"))?;
    let m_hv = m.checked_mul(hv).ok_or(Error::Format("gdp shape"))?;
    let conv_w_len = d_conv.checked_mul(cd).ok_or(Error::Format("gdp shape"))?;
    let conv_hist_len = cd
        .checked_mul(d_conv - 1)
        .ok_or(Error::Format("gdp shape"))?;
    let head_state = sv.checked_mul(sk).ok_or(Error::Format("gdp shape"))?;
    let gdp_state_len = hv
        .checked_mul(head_state)
        .ok_or(Error::Format("gdp shape"))?;
    Ok(GdpDims {
        sk,
        hk,
        hv,
        sv,
        m,
        d_conv,
        kd,
        vd,
        m_vd,
        m_kd,
        m_hv,
        conv_w_len,
        conv_hist_len,
        head_state,
        gdp_state_len,
        eps,
    })
}

fn gdp(
    w: &Weights,
    block: usize,
    x: &[f32],
    state: &mut LayerState,
    stop: Cancel<'_>,
) -> Result<Vec<f32>> {
    let d = gdp_dims(&w.cfg)?;

    let mut v = w.project(&format!("blk.{block}.attn_v.weight"), x, stop)?;
    let mut k = w.project(&format!("blk.{block}.attn_k.weight"), x, stop)?;
    let mut q = w.project(&format!("blk.{block}.attn_q.weight"), x, stop)?;
    let mut z = w.project(&format!("blk.{block}.attn_gate.weight"), x, stop)?;
    let alpha = w.project(&format!("blk.{block}.ssm_alpha.weight"), x, stop)?;
    let beta = w.project(&format!("blk.{block}.ssm_beta.weight"), x, stop)?;
    let conv_w = w.vector(&format!("blk.{block}.ssm_conv1d.weight"))?;
    let dt_bias = w.vector(&format!("blk.{block}.ssm_dt.bias"))?;
    let ssm_a = w.vector(&format!("blk.{block}.ssm_a"))?;
    let ssm_norm = w.vector(&format!("blk.{block}.ssm_norm.weight"))?;

    if v.len() != d.m_vd
        || k.len() != d.m_kd
        || q.len() != d.kd
        || z.len() != d.vd
        || alpha.len() != d.hv
        || beta.len() != d.m_hv
        || conv_w.len() != d.conv_w_len
        || dt_bias.len() != d.hv
        || ssm_a.len() != d.hv
        || ssm_norm.len() != d.vd
    {
        return Err(Error::Format("gdp projection"));
    }

    check(stop)?;
    if state.conv_hist.is_empty() && d.conv_hist_len > 0 {
        state
            .conv_hist
            .try_reserve_exact(d.conv_hist_len)
            .map_err(|_| Error::Capacity)?;
        state.conv_hist.resize(d.conv_hist_len, 0.0);
    } else if state.conv_hist.len() != d.conv_hist_len {
        return Err(Error::Format("conv state"));
    }
    if state.gdp_state.is_empty() {
        state
            .gdp_state
            .try_reserve_exact(d.gdp_state_len)
            .map_err(|_| Error::Capacity)?;
        state.gdp_state.resize(d.gdp_state_len, 0.0);
    } else if state.gdp_state.len() != d.gdp_state_len {
        return Err(Error::Format("gdp state"));
    }

    apply_conv_silu(&mut v, &conv_w, &mut state.conv_hist, 0, d.d_conv);
    apply_conv_silu(&mut k, &conv_w, &mut state.conv_hist, d.m_vd, d.d_conv);
    apply_conv_silu(
        &mut q,
        &conv_w,
        &mut state.conv_hist,
        d.m_vd + d.m_kd,
        d.d_conv,
    );

    for chunk in k.chunks_exact_mut(d.sk) {
        l2_norm(chunk, QK_NORM_EPS);
    }
    for chunk in q.chunks_exact_mut(d.sk) {
        l2_norm(chunk, QK_NORM_EPS);
    }

    let inputs = GdpInputs {
        dims: &d,
        group: d.hv / d.hk,
        q_scale: 1.0 / (d.sk as f64).sqrt(),
        v: &v,
        k: &k,
        q: &q,
        alpha: &alpha,
        dt_bias: &dt_bias,
        ssm_a: &ssm_a,
        beta: &beta,
    };

    if d.hv >= 16 && d.head_state >= 512 {
        state
            .gdp_state
            .par_chunks_exact_mut(d.head_state)
            .zip(z.par_chunks_exact_mut(d.sv))
            .enumerate()
            .try_for_each(|(head, (state_h, z_h))| gdp_head(&inputs, head, state_h, z_h, stop))?;
    } else {
        state
            .gdp_state
            .chunks_exact_mut(d.head_state)
            .zip(z.chunks_exact_mut(d.sv))
            .enumerate()
            .try_for_each(|(head, (state_h, z_h))| gdp_head(&inputs, head, state_h, z_h, stop))?;
    }

    let group_dim = d.vd / d.hk;
    for (chunk, scale) in z
        .chunks_exact_mut(group_dim)
        .zip(ssm_norm.chunks_exact(group_dim))
    {
        rms(chunk, scale, d.eps);
    }

    let out = w.project(&format!("blk.{block}.ssm_out.weight"), &z, stop)?;
    if out.len() != w.cfg.hidden {
        return Err(Error::Format("gdp output"));
    }
    Ok(out)
}

struct GdpInputs<'a> {
    dims: &'a GdpDims,
    group: usize,
    q_scale: f64,
    v: &'a [f32],
    k: &'a [f32],
    q: &'a [f32],
    alpha: &'a [f32],
    dt_bias: &'a [f32],
    ssm_a: &'a [f32],
    beta: &'a [f32],
}

fn gdp_head(
    inp: &GdpInputs<'_>,
    head: usize,
    state_h: &mut [f32],
    z_h: &mut [f32],
    stop: Cancel<'_>,
) -> Result<()> {
    check(stop)?;
    let d = inp.dims;
    let kv_head = head / inp.group;
    let decay = (softplus(inp.alpha[head] + inp.dt_bias[head]) * inp.ssm_a[head]).exp();
    if !decay.is_finite() {
        return Err(Error::NonFinite);
    }
    for slot in state_h.iter_mut() {
        *slot *= decay;
    }
    for step in 0..d.m {
        let k_start = step * d.kd + kv_head * d.sk;
        let k_s = &inp.k[k_start..k_start + d.sk];
        let v_start = step * d.vd + head * d.sv;
        let v_s = &inp.v[v_start..v_start + d.sv];
        let beta_s = f64::from(sigmoid(inp.beta[step * d.hv + head]));
        for (row, &vj) in state_h.chunks_exact_mut(d.sk).zip(v_s.iter()) {
            let pred = dot_f64(row, k_s);
            let delta = (f64::from(vj) - pred) * beta_s;
            for (slot, &ki) in row.iter_mut().zip(k_s) {
                *slot = (f64::from(*slot) + delta * f64::from(ki)) as f32;
            }
        }
    }
    let q_h = &inp.q[kv_head * d.sk..(kv_head + 1) * d.sk];
    for (row, zg) in state_h.chunks_exact(d.sk).zip(z_h.iter_mut()) {
        let readout = (dot_f64(row, q_h) * inp.q_scale) as f32;
        *zg = readout * silu(*zg);
    }
    Ok(())
}

fn apply_conv_silu(
    samples: &mut [f32],
    conv_w: &[f32],
    conv_hist: &mut [f32],
    ch_offset: usize,
    d_conv: usize,
) {
    let hist_len = d_conv - 1;
    for (i, sample) in samples.iter_mut().enumerate() {
        let ch = ch_offset + i;
        let x_cur = *sample;
        let w_c = &conv_w[ch * d_conv..(ch + 1) * d_conv];
        let mut sum = 0.0f64;
        if hist_len > 0 {
            let h_c = &mut conv_hist[ch * hist_len..(ch + 1) * hist_len];
            for (&h, &w) in h_c.iter().zip(&w_c[..hist_len]) {
                sum += f64::from(h) * f64::from(w);
            }
            sum += f64::from(x_cur) * f64::from(w_c[hist_len]);
            h_c.copy_within(1..hist_len, 0);
            h_c[hist_len - 1] = x_cur;
        } else {
            sum = f64::from(x_cur) * f64::from(w_c[0]);
        }
        *sample = silu(sum as f32);
    }
}

fn l2_norm(x: &mut [f32], eps: f32) {
    if x.is_empty() {
        return;
    }
    let mut sum = 0.0f64;
    for &v in x.iter() {
        let d = f64::from(v);
        sum += d * d;
    }
    let inv = 1.0 / (sum + f64::from(eps)).sqrt();
    for v in x.iter_mut() {
        *v = (f64::from(*v) * inv) as f32;
    }
}

#[inline]
fn dot_f64(a: &[f32], b: &[f32]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    const LANES: usize = 8;
    let (a_chunks, a_tail) = a.as_chunks::<LANES>();
    let (b_chunks, b_tail) = b.as_chunks::<LANES>();
    let mut acc = [0.0f64; LANES];
    for (x, y) in a_chunks.iter().zip(b_chunks) {
        for ((slot, &xv), &yv) in acc.iter_mut().zip(x).zip(y) {
            *slot += f64::from(xv) * f64::from(yv);
        }
    }
    let mut sum = acc.into_iter().sum::<f64>();
    for (&x, &y) in a_tail.iter().zip(b_tail) {
        sum += f64::from(x) * f64::from(y);
    }
    sum
}
