//! Dory 2.0 virtual-layer graph, per-turn loop conditioning, and recurrence.

use crate::kernels::{self, LayerState};
use crate::weights::Weights;
use crate::{Cancel, DoryLoops, Error, Result, check};
use std::sync::Arc;
use zeroize::Zeroize;

struct Buffer(Vec<f32>);

impl Buffer {
    fn zeros(len: usize) -> Result<Self> {
        let mut values = Vec::new();
        values.try_reserve_exact(len).map_err(|_| Error::Capacity)?;
        values.resize(len, 0.0);
        Ok(Self(values))
    }

    fn into_inner(mut self) -> Vec<f32> {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Eq, PartialEq)]
struct Topology {
    hidden: usize,
    input: usize,
    shared: usize,
    output: usize,
    physical: usize,
    rank: usize,
    mixing: bool,
}

impl Topology {
    fn from_weights(w: &Weights) -> Result<Self> {
        let cfg = &w.cfg;
        if cfg.hidden == 0 || cfg.vocab == 0 || cfg.shared == 0 || cfg.max_loops == 0 {
            return Err(Error::Format("graph dimensions"));
        }
        if cfg.cond == 0
            || !cfg.cond.is_multiple_of(2)
            || cfg.cond > cfg.hidden
            || cfg.rank > cfg.hidden
        {
            return Err(Error::Format("conditioning dimensions"));
        }
        if !cfg.eps.is_finite() || cfg.eps <= 0.0 {
            return Err(Error::Format("norm epsilon"));
        }
        let physical = cfg
            .input
            .checked_add(cfg.shared)
            .and_then(|n| n.checked_add(cfg.output))
            .ok_or(Error::Format("layer count"))?;
        if cfg.pattern.len() != physical
            || !cfg.pattern.iter().all(|&b| matches!(b, b'M' | b'*' | b'-'))
        {
            return Err(Error::Format("layer pattern"));
        }
        Ok(Self {
            hidden: cfg.hidden,
            input: cfg.input,
            shared: cfg.shared,
            output: cfg.output,
            physical,
            rank: cfg.rank,
            mixing: cfg.mixing,
        })
    }
}

struct EntryCond {
    scale: Vec<f32>,
    beta: Vec<f32>,
    input_mix: Option<Vec<f32>>,
}

struct PassCond {
    entry: Option<EntryCond>,
    exit_gate: Vec<f32>,
}

struct LayerCond {
    scale: Vec<f32>,
    beta: Vec<f32>,
    gate: Vec<f32>,
    adapter_gate: Option<Vec<f32>>,
}

struct LayerPlan {
    block: usize,
    norm: Arc<[f32]>,
    cond: Option<LayerCond>,
}

impl LayerPlan {
    fn apply(
        &self,
        w: &Weights,
        state: &mut LayerState,
        cur: &mut [f32],
        normed: &mut [f32],
        stop: Cancel<'_>,
    ) -> Result<()> {
        check(stop)?;
        normed.copy_from_slice(cur);
        kernels::rms(normed, &self.norm, w.cfg.eps);
        if let Some(cond) = &self.cond {
            for ((x, &scale), &beta) in normed.iter_mut().zip(&cond.scale).zip(&cond.beta) {
                *x = *x * scale + beta;
            }
            if let Some(adapter_gate) = &cond.adapter_gate {
                let down = format!("blk.{}.loop_adapter_down.weight", self.block);
                let mut adapter = Buffer(w.project(&down, normed, stop)?);
                if adapter.0.len() != adapter_gate.len() {
                    return Err(Error::Format("adapter width"));
                }
                for (a, &g) in adapter.0.iter_mut().zip(adapter_gate) {
                    *a *= g;
                }
                let up_name = format!("blk.{}.loop_adapter_up.weight", self.block);
                let up = Buffer(w.project(&up_name, &adapter.0, stop)?);
                if up.0.len() != normed.len() {
                    return Err(Error::Format("adapter output width"));
                }
                for (x, &u) in normed.iter_mut().zip(&up.0) {
                    *x += u;
                }
            }
        }
        check_finite(normed)?;

        let mixed = Buffer(kernels::mix(w, self.block, normed, state, stop)?);
        if mixed.0.len() != cur.len() {
            return Err(Error::Format("layer output width"));
        }
        if let Some(cond) = &self.cond {
            for ((r, &m), &gate) in cur.iter_mut().zip(&mixed.0).zip(&cond.gate) {
                *r += m * gate;
            }
        } else {
            for (r, &m) in cur.iter_mut().zip(&mixed.0) {
                *r += m;
            }
        }
        check_finite(cur)
    }
}

pub(crate) struct Graph {
    visits: usize,
    topo: Topology,
    output_weight: &'static str,
    entry_norm: Vec<f32>,
    output_norm: Vec<f32>,
    state_alpha: Vec<f32>,
    passes: Vec<PassCond>,
    layers: Vec<LayerPlan>,
    states: Vec<LayerState>,
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.states.clear();
    }
}

impl Graph {
    pub(crate) fn new(w: &Weights, loops: DoryLoops, stop: Cancel<'_>) -> Result<Self> {
        check(stop)?;
        let topo = Topology::from_weights(w)?;
        let cfg = &w.cfg;
        let n_loops = usize::from(loops.get());
        let visits = topo
            .shared
            .checked_mul(n_loops)
            .and_then(|n| topo.input.checked_add(n))
            .and_then(|n| n.checked_add(topo.output))
            .ok_or(Error::Format("virtual layers"))?;

        check_tensor_shape(w, "token_embd.weight", &[topo.hidden, cfg.vocab])?;
        let output_weight = if w.tensors.contains_key("output.weight") {
            "output.weight"
        } else {
            "token_embd.weight"
        };
        check_tensor_shape(w, output_weight, &[topo.hidden, cfg.vocab])?;
        check_linear_shape(w, "state_update", topo.hidden, topo.hidden)?;
        check_linear_shape(w, "loop_entry_gamma", cfg.cond, topo.hidden)?;
        check_linear_shape(w, "loop_entry_beta", cfg.cond, topo.hidden)?;
        if topo.mixing {
            check_linear_shape(w, "loop_input_mix", cfg.cond, topo.hidden)?;
        }

        let entry_norm = load_vector(w, "loop_entry_norm.weight", topo.hidden)?;
        let output_norm = load_vector(w, "output_norm.weight", topo.hidden)?;
        let mut state_alpha = load_vector(w, "state_alpha.weight", topo.hidden)?;
        for v in &mut state_alpha {
            *v = kernels::softplus(*v);
        }
        check_finite(&state_alpha)?;

        let mut attn_norms = Vec::with_capacity(topo.physical);
        for block in 0..topo.physical {
            check(stop)?;
            let norm = load_vector(w, &format!("blk.{block}.attn_norm.weight"), topo.hidden)?;
            attn_norms.push(Arc::<[f32]>::from(norm));
            if block >= topo.input && topo.rank > 0 {
                let down = format!("blk.{block}.loop_adapter_down.weight");
                let up = format!("blk.{block}.loop_adapter_up.weight");
                check_tensor_shape(w, &down, &[topo.hidden, topo.rank])?;
                check_tensor_shape(w, &up, &[topo.rank, topo.hidden])?;
            }
        }

        let budget = (n_loops.min(cfg.max_loops) as f64) / (cfg.max_loops as f64);
        let mut conditions = Vec::with_capacity(n_loops);
        for k in 0..n_loops {
            let progress = ((k + 1) as f64) / (n_loops as f64);
            conditions.push(build_condition(w, progress, budget, stop)?);
        }

        let mut passes = Vec::with_capacity(n_loops);
        for (k, cond) in conditions.iter().enumerate() {
            check(stop)?;
            let entry = if k > 0 {
                let scale = linear_shifted(w, "loop_entry_gamma", cond, topo.hidden, 1.0, stop)?;
                let beta = linear_shifted(w, "loop_entry_beta", cond, topo.hidden, 0.0, stop)?;
                let input_mix = if topo.mixing {
                    Some(linear_shifted(
                        w,
                        "loop_input_mix",
                        cond,
                        topo.hidden,
                        0.0,
                        stop,
                    )?)
                } else {
                    None
                };
                Some(EntryCond {
                    scale,
                    beta,
                    input_mix,
                })
            } else {
                None
            };
            let exit_offset = if k == 0 { 1.0 } else { 0.0 };
            let exit_gate =
                linear_shifted(w, "loop_exit_gate", cond, topo.hidden, exit_offset, stop)?;
            passes.push(PassCond { entry, exit_gate });
        }

        let mut layers = Vec::with_capacity(visits);
        for (block, norm) in attn_norms.iter().enumerate().take(topo.input) {
            layers.push(LayerPlan {
                block,
                norm: Arc::clone(norm),
                cond: None,
            });
        }
        for cond in &conditions {
            for i in 0..topo.shared {
                let block = topo.input + i;
                layers.push(LayerPlan {
                    block,
                    norm: Arc::clone(&attn_norms[block]),
                    cond: Some(build_layer_cond(w, block, cond, stop)?),
                });
            }
        }
        let last_cond = conditions.last().ok_or(Error::Format("loop count"))?;
        for i in 0..topo.output {
            let block = topo.input + topo.shared + i;
            layers.push(LayerPlan {
                block,
                norm: Arc::clone(&attn_norms[block]),
                cond: Some(build_layer_cond(w, block, last_cond, stop)?),
            });
        }

        let mut states = Vec::new();
        states
            .try_reserve_exact(visits)
            .map_err(|_| Error::Capacity)?;
        states.resize_with(visits, LayerState::default);

        Ok(Self {
            topo,
            output_weight,
            entry_norm,
            output_norm,
            state_alpha,
            passes,
            layers,
            states,
            visits: 0,
        })
    }

    pub(crate) fn state_bytes(&self) -> u64 {
        self.states.iter().map(LayerState::allocated_bytes).sum()
    }

    pub(crate) fn visits(&self) -> usize {
        self.visits
    }

    pub(crate) fn step(
        &mut self,
        w: &Weights,
        id: u32,
        logits: bool,
        stop: Cancel<'_>,
    ) -> Result<Vec<f32>> {
        check(stop)?;
        if Topology::from_weights(w)? != self.topo {
            return Err(Error::Format("graph config mismatch"));
        }

        let token = usize::try_from(id).map_err(|_| Error::Input("Invalid token."))?;
        if token >= w.cfg.vocab {
            return Err(Error::Input("Invalid token."));
        }
        let mut cur = Buffer(w.row("token_embd.weight", token)?);
        if cur.0.len() != self.topo.hidden {
            return Err(Error::Format("embedding width"));
        }
        check_finite(&cur.0)?;

        let mut normed = Buffer::zeros(self.topo.hidden)?;
        let mut layers = self.layers.iter().zip(self.states.iter_mut());

        for (layer, state) in layers.by_ref().take(self.topo.input) {
            layer.apply(w, state, &mut cur.0, &mut normed.0, stop)?;
            self.visits += 1;
        }

        let input_h = Buffer(cur.0.clone());
        let mut state = cur;
        let mut loop_input = Buffer::zeros(self.topo.hidden)?;
        let mut pass_cur = Buffer::zeros(self.topo.hidden)?;

        for pass in &self.passes {
            check(stop)?;
            for ((dst, &s), &h) in loop_input.0.iter_mut().zip(&state.0).zip(&input_h.0) {
                *dst = s + h;
            }
            pass_cur.0.copy_from_slice(&loop_input.0);

            if let Some(entry) = &pass.entry {
                kernels::rms(&mut pass_cur.0, &self.entry_norm, w.cfg.eps);
                for ((x, &scale), &beta) in pass_cur.0.iter_mut().zip(&entry.scale).zip(&entry.beta)
                {
                    *x = *x * scale + beta;
                }
                if let Some(input_mix) = &entry.input_mix {
                    for ((x, &h), &mix) in pass_cur.0.iter_mut().zip(&input_h.0).zip(input_mix) {
                        *x += h * mix;
                    }
                }
                check_finite(&pass_cur.0)?;
            }

            for (layer, layer_state) in layers.by_ref().take(self.topo.shared) {
                layer.apply(w, layer_state, &mut pass_cur.0, &mut normed.0, stop)?;
                self.visits += 1;
            }

            check(stop)?;
            let raw_update = Buffer(w.linear("state_update", &loop_input.0, stop)?);
            if raw_update.0.len() != self.topo.hidden {
                return Err(Error::Format("state update width"));
            }
            for ((((s, &y), &u), &alpha), &gate) in state
                .0
                .iter_mut()
                .zip(&pass_cur.0)
                .zip(&raw_update.0)
                .zip(&self.state_alpha)
                .zip(&pass.exit_gate)
            {
                let beta = kernels::sigmoid(u) * alpha;
                let new_state = *s + beta * (y - *s);
                *s += (new_state - *s) * gate;
            }
            check_finite(&state.0)?;
        }

        let mut cur = state;
        for (layer, layer_state) in layers.by_ref().take(self.topo.output) {
            layer.apply(w, layer_state, &mut cur.0, &mut normed.0, stop)?;
            self.visits += 1;
        }
        if layers.next().is_some() {
            return Err(Error::Format("virtual layer count"));
        }

        check(stop)?;
        check_finite(&cur.0)?;
        if !logits {
            return Ok(Vec::new());
        }

        kernels::rms(&mut cur.0, &self.output_norm, w.cfg.eps);
        check_finite(&cur.0)?;
        let out = Buffer(w.project(self.output_weight, &cur.0, stop)?);
        if out.0.len() != w.cfg.vocab {
            return Err(Error::Format("output logits width"));
        }
        check_finite(&out.0)?;
        Ok(out.into_inner())
    }
}

fn check_finite(values: &[f32]) -> Result<()> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(Error::NonFinite)
    }
}

fn check_tensor_shape(w: &Weights, name: &str, expected: &[usize]) -> Result<()> {
    let tensor = w.tensors.get(name).ok_or(Error::Format("missing weight"))?;
    if tensor.shape.as_slice() != expected {
        return Err(Error::Format("weight shape"));
    }
    Ok(())
}

fn check_linear_shape(w: &Weights, stem: &str, cols: usize, rows: usize) -> Result<()> {
    check_tensor_shape(w, &format!("{stem}.weight"), &[cols, rows])?;
    check_tensor_shape(w, &format!("{stem}.bias"), &[rows])
}

fn load_vector(w: &Weights, name: &str, expected: usize) -> Result<Vec<f32>> {
    let values = w.vector(name)?;
    if values.len() != expected {
        return Err(Error::Format("vector width"));
    }
    check_finite(&values)?;
    Ok(values)
}

fn linear_shifted(
    w: &Weights,
    stem: &str,
    x: &[f32],
    expected: usize,
    offset: f32,
    stop: Cancel<'_>,
) -> Result<Vec<f32>> {
    let mut values = w.linear(stem, x, stop)?;
    if values.len() != expected {
        return Err(Error::Format("linear width"));
    }
    if offset != 0.0 {
        for v in &mut values {
            *v += offset;
        }
    }
    check_finite(&values)?;
    Ok(values)
}

fn embed_scalar(value: f64, half: usize, out: &mut Vec<f32>) {
    let step = -(100.0_f64.ln()) / (half as f64);
    let scaled = 100.0_f64 * value;
    for i in 0..half {
        let arg = ((i as f64) * step).exp() * scaled;
        out.push(arg.cos() as f32);
    }
    for i in 0..half {
        let arg = ((i as f64) * step).exp() * scaled;
        out.push(arg.sin() as f32);
    }
}

fn build_condition(w: &Weights, progress: f64, budget: f64, stop: Cancel<'_>) -> Result<Vec<f32>> {
    check(stop)?;
    let cond = w.cfg.cond;
    let half = cond / 2;
    let mut features = Vec::with_capacity(cond * 2);
    embed_scalar(progress, half, &mut features);
    embed_scalar(budget, half, &mut features);
    let mut hidden = linear_shifted(w, "loop_cond_up", &features, cond, 0.0, stop)?;
    for v in &mut hidden {
        *v = kernels::silu(*v);
    }
    check_finite(&hidden)?;
    linear_shifted(w, "loop_cond_down", &hidden, cond, 0.0, stop)
}

fn build_layer_cond(
    w: &Weights,
    block: usize,
    condition: &[f32],
    stop: Cancel<'_>,
) -> Result<LayerCond> {
    check(stop)?;
    let hidden = w.cfg.hidden;
    let p = format!("blk.{block}");
    let scale = linear_shifted(w, &format!("{p}.loop_gamma"), condition, hidden, 1.0, stop)?;
    let beta = linear_shifted(w, &format!("{p}.loop_beta"), condition, hidden, 0.0, stop)?;
    let gate = linear_shifted(w, &format!("{p}.loop_gate"), condition, hidden, 1.0, stop)?;
    let adapter_gate = if w.cfg.rank > 0 {
        let stem = format!("{p}.loop_adapter_gate");
        Some(linear_shifted(w, &stem, condition, w.cfg.rank, 0.0, stop)?)
    } else {
        None
    };
    Ok(LayerCond {
        scale,
        beta,
        gate,
        adapter_gate,
    })
}
