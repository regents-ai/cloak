//! Decode only the metadata and tensor representations used by the BF16
//! release. An accepted fingerprint precedes this parser in production.
use crate::{Cancel, Config, Error, Model, Result, Tensor, Weights, check, tokenizer::Tokenizer};
use std::collections::HashMap;

const BAD: Error = Error::Format("GGUF metadata");
const ALIGN: usize = 32;
const MAX_VOCAB: usize = 131_072;
const MAX_MERGES: usize = 269_443;
const MAX_ARRAY_BYTES: usize = 16 * 1024 * 1024;

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).ok_or(BAD)?;
        self.0 = rest;
        Ok(part)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| BAD)?,
        ))
    }

    fn size(&mut self, max: usize) -> Result<usize> {
        let n = u64::from_le_bytes(self.take(8)?.try_into().map_err(|_| BAD)?);
        usize::try_from(n).ok().filter(|&n| n <= max).ok_or(BAD)
    }

    fn string(&mut self, max: usize) -> Result<&'a str> {
        let n = self.size(max)?;
        std::str::from_utf8(self.take(n)?).map_err(|_| BAD)
    }
}

enum Field<'a> {
    Text(&'a str),
    Int(usize),
    Float(f32),
    Bool(bool),
    Array,
}

#[derive(Default)]
struct Header<'a> {
    fields: HashMap<&'a str, Field<'a>>,
    tokens: Vec<String>,
    types: Vec<i32>,
    merges: Vec<String>,
}

impl<'a> Header<'a> {
    fn read(&mut self, src: &mut Input<'a>, count: usize, stop: Cancel<'_>) -> Result<()> {
        let mut array_bytes = 0usize;
        for _ in 0..count {
            check(stop)?;
            let key = src.string(256)?;
            if key.is_empty() || self.fields.contains_key(key) {
                return Err(BAD);
            }
            let value = match src.u32()? {
                4 => Field::Int(src.u32()? as usize),
                6 => {
                    let v = f32::from_bits(src.u32()?);
                    if !v.is_finite() {
                        return Err(Error::NonFinite);
                    }
                    Field::Float(v)
                }
                7 => Field::Bool(match src.take(1)? {
                    [0] => false,
                    [1] => true,
                    _ => return Err(BAD),
                }),
                8 => Field::Text(src.string(64 * 1024)?),
                9 => {
                    let element = src.u32()?;
                    match (key, element) {
                        ("tokenizer.ggml.tokens" | "tokenizer.ggml.merges", 8) => {
                            let (max_len, dst) = if key.ends_with("tokens") {
                                (MAX_VOCAB, &mut self.tokens)
                            } else {
                                (MAX_MERGES, &mut self.merges)
                            };
                            let len = src.size(max_len)?;
                            if len.checked_mul(8).is_none_or(|min| min > src.0.len()) {
                                return Err(BAD);
                            }
                            dst.try_reserve_exact(len).map_err(|_| Error::Capacity)?;
                            for i in 0..len {
                                if i.is_multiple_of(4096) {
                                    check(stop)?;
                                }
                                let s = src.string(4096)?;
                                array_bytes = array_bytes
                                    .checked_add(s.len())
                                    .filter(|&n| n <= MAX_ARRAY_BYTES)
                                    .ok_or(BAD)?;
                                dst.push(s.to_owned());
                            }
                        }
                        ("tokenizer.ggml.token_type", 5) => {
                            let len = src.size(MAX_VOCAB)?;
                            if len.checked_mul(4).is_none_or(|min| min > src.0.len()) {
                                return Err(BAD);
                            }
                            self.types
                                .try_reserve_exact(len)
                                .map_err(|_| Error::Capacity)?;
                            for i in 0..len {
                                if i.is_multiple_of(4096) {
                                    check(stop)?;
                                }
                                self.types.push(src.u32()? as i32);
                            }
                        }
                        _ => return Err(BAD),
                    }
                    Field::Array
                }
                _ => return Err(BAD),
            };
            self.fields.insert(key, value);
        }
        Ok(())
    }

    fn text(&self, key: &str) -> Result<&'a str> {
        match self.fields.get(key) {
            Some(Field::Text(s)) => Ok(s),
            _ => Err(BAD),
        }
    }

    fn int(&self, key: &str) -> Result<usize> {
        match self.fields.get(key) {
            Some(Field::Int(n)) => Ok(*n),
            _ => Err(BAD),
        }
    }

    fn flag(&self, key: &str) -> Result<bool> {
        match self.fields.get(key) {
            Some(Field::Bool(b)) => Ok(*b),
            _ => Err(BAD),
        }
    }

    fn config(&self, vocab: usize, fixture: bool) -> Result<Config> {
        let n = |k: &str| self.int(&format!("dory2.{k}"));
        if self.text("general.architecture")? != "dory2"
            || self.text("dory2.recurrent_kv_cache_mode")? != "per_loop"
        {
            return Err(Error::Unsupported("architecture or cache mode"));
        }
        if self.text("general.type")? != "model" {
            return Err(Error::Unsupported("artifact type"));
        }
        if self.int("general.file_type")? != 32 {
            return Err(Error::Unsupported("precision"));
        }
        let value_heads = n("ssm.time_step_rank")?;
        let inner = n("ssm.inner_size")?;
        let Some(Field::Float(eps)) = self.fields.get("dory2.attention.layer_norm_rms_epsilon")
        else {
            return Err(BAD);
        };
        let mixing = self.flag("dory2.loop_input_mixing")?;
        if value_heads == 0 || !inner.is_multiple_of(value_heads) {
            return Err(BAD);
        }
        let c = Config {
            hidden: n("embedding_length")?,
            ffn: n("feed_forward_length")?,
            heads: n("attention.head_count")?,
            kv_heads: n("attention.head_count_kv")?,
            head_dim: n("attention.key_length")?,
            input: n("input_layer_count")?,
            shared: n("recurrent_layer_count")?,
            output: n("output_layer_count")?,
            cond: n("loop_conditioning.hidden_size")?,
            max_loops: n("loop_conditioning.max_loops")?,
            rank: n("loop_adapter_rank")?,
            kernel: n("ssm.conv_kernel")?,
            key_dim: n("ssm.state_size")?,
            key_heads: n("ssm.group_count")?,
            value_heads,
            value_dim: inner / value_heads,
            steps: n("ssm.householder_count")?,
            vocab,
            pattern: self.text("dory2.layer_pattern")?.as_bytes().to_vec(),
            eps: *eps,
            mixing,
        };
        let dims = [
            c.hidden,
            c.ffn,
            c.heads,
            c.kv_heads,
            c.head_dim,
            c.input,
            c.shared,
            c.output,
            c.cond,
            c.max_loops,
            c.rank,
            c.kernel,
            c.key_dim,
            c.key_heads,
            c.value_heads,
            c.value_dim,
            c.steps,
            c.vocab,
        ];
        let (expected, pattern) = if fixture {
            (
                [8, 12, 2, 1, 4, 1, 3, 1, 4, 4, 2, 3, 4, 1, 2, 2, 2, 16],
                b"MM*--".as_slice(),
            )
        } else {
            (
                [
                    3072, 12288, 24, 8, 128, 14, 24, 14, 256, 4, 256, 4, 64, 8, 96, 32, 3, 131072,
                ],
                crate::PATTERN,
            )
        };
        let ctx = n("context_length")?;
        if dims != expected
            || c.pattern != pattern
            || c.eps != 1e-5
            || !c.mixing
            || n("block_count")? != pattern.len()
            || n("attention.value_length")? != c.head_dim
            || !(1..=4).contains(&n("num_loops")?)
            || if fixture { ctx == 0 } else { ctx != 262_144 }
        {
            return Err(Error::Format("Dory dimensions"));
        }
        Ok(c)
    }

    fn tokenizer(self, stop: Cancel<'_>) -> Result<Tokenizer> {
        if self.text("tokenizer.ggml.model")? != "gpt2"
            || self.text("tokenizer.ggml.pre")? != "pixtral"
            || self.int("tokenizer.ggml.bos_token_id")? != 1
            || self.int("tokenizer.ggml.eos_token_id")? != 11
            || self.int("tokenizer.ggml.unknown_token_id")? != 0
            || self.int("tokenizer.ggml.padding_token_id")? != 11
            || self.flag("tokenizer.ggml.add_bos_token")?
            || self.flag("tokenizer.ggml.add_eos_token")?
            || self.flag("tokenizer.ggml.clean_spaces")?
        {
            return Err(Error::Unsupported("tokenizer"));
        }
        let template = self.text("tokenizer.chat_template")?;
        Tokenizer::new(self.tokens, self.types, self.merges, template, stop)
    }
}

pub(crate) fn parse(bytes: Vec<u8>, fixture: bool, stop: Cancel<'_>) -> Result<Model> {
    check(stop)?;
    let mut src = Input(&bytes);
    if src.take(4)? != b"GGUF" || src.u32()? != 3 {
        return Err(BAD);
    }
    let count = src.size(774)?;
    let mut header = Header::default();
    let kv = src.size(128)?;
    header.read(&mut src, kv, stop)?;
    if header.fields.contains_key("general.alignment") && header.int("general.alignment")? != ALIGN
    {
        return Err(BAD);
    }
    let mut tensors = HashMap::new();
    tensors.try_reserve(count).map_err(|_| Error::Capacity)?;
    let mut spans = Vec::new();
    spans
        .try_reserve_exact(count)
        .map_err(|_| Error::Capacity)?;
    for _ in 0..count {
        check(stop)?;
        let name = src.string(256)?;
        if name.is_empty() {
            return Err(BAD);
        }
        let name = name.to_owned();
        let dims = src.u32()?;
        if !(1..=2).contains(&dims) {
            return Err(BAD);
        }
        let shape = (0..dims)
            .map(|_| src.size(MAX_VOCAB))
            .collect::<Result<Vec<_>>>()?;
        if shape.contains(&0) {
            return Err(BAD);
        }
        let bf16 = match src.u32()? {
            0 => false,
            30 => true,
            _ => return Err(Error::Unsupported("precision")),
        };
        let offset = src.size(bytes.len())?;
        if !offset.is_multiple_of(ALIGN) {
            return Err(BAD);
        }
        let len = shape
            .iter()
            .try_fold(if bf16 { 2usize } else { 4 }, |a, &b| a.checked_mul(b))
            .ok_or(BAD)?;
        spans.push((offset, offset.checked_add(len).ok_or(BAD)?));
        if tensors
            .insert(
                name,
                Tensor {
                    offset,
                    shape,
                    bf16,
                },
            )
            .is_some()
        {
            return Err(BAD);
        }
    }
    let base = (bytes.len() - src.0.len())
        .checked_next_multiple_of(ALIGN)
        .ok_or(Error::Format("weight ranges"))?;
    let data_len = bytes
        .len()
        .checked_sub(base)
        .ok_or(Error::Format("weight ranges"))?;
    spans.sort_unstable();
    let end = spans
        .last()
        .map(|s| s.1)
        .ok_or(Error::Format("weight ranges"))?;
    let max_end = end
        .checked_next_multiple_of(ALIGN)
        .ok_or(Error::Format("weight ranges"))?;
    if spans.windows(2).any(|s| s[0].1 > s[1].0) || end > data_len || data_len > max_end {
        return Err(Error::Format("weight ranges"));
    }
    for t in tensors.values_mut() {
        t.offset = t
            .offset
            .checked_add(base)
            .ok_or(Error::Format("weight ranges"))?;
    }
    let vocab = tensors
        .get("token_embd.weight")
        .and_then(|t| t.shape.get(1))
        .copied()
        .ok_or(BAD)?;
    let cfg = header.config(vocab, fixture)?;
    let tokenizer = if fixture {
        None
    } else {
        Some(header.tokenizer(stop)?)
    };
    let w = Weights {
        cfg,
        tensors,
        bytes,
    };
    validate(&w, stop)?;
    Ok(Model { w, tokenizer })
}

fn validate(w: &Weights, stop: Cancel<'_>) -> Result<()> {
    check(stop)?;
    let c = &w.cfg;
    let (h, d, rank) = (c.hidden, c.cond, c.rank);
    let mut required = HashMap::new();
    required
        .try_reserve(w.tensors.len())
        .map_err(|_| Error::Capacity)?;
    let mut add = |name: &str, shape: &[usize]| {
        required.insert(name.to_owned(), shape.to_vec());
    };
    for key in ["token_embd.weight", "output.weight"] {
        add(key, &[h, c.vocab]);
    }
    for key in [
        "output_norm.weight",
        "loop_entry_norm.weight",
        "state_alpha.weight",
    ] {
        add(key, &[h]);
    }
    for (stem, input, output) in [
        ("loop_cond_up", 2 * d, d),
        ("loop_cond_down", d, d),
        ("loop_entry_gamma", d, h),
        ("loop_entry_beta", d, h),
        ("loop_input_mix", d, h),
        ("loop_exit_gate", d, h),
        ("state_update", h, h),
    ] {
        add(&format!("{stem}.weight"), &[input, output]);
        add(&format!("{stem}.bias"), &[output]);
    }
    for (i, &kind) in c.pattern.iter().enumerate() {
        let mut tensor = |name: &str, shape: &[usize]| add(&format!("blk.{i}.{name}"), shape);
        tensor("attn_norm.weight", &[h]);
        if i >= c.input {
            for (stem, n) in [
                ("loop_gamma", h),
                ("loop_beta", h),
                ("loop_gate", h),
                ("loop_adapter_gate", rank),
            ] {
                tensor(&format!("{stem}.weight"), &[d, n]);
                tensor(&format!("{stem}.bias"), &[n]);
            }
            tensor("loop_adapter_down.weight", &[h, rank]);
            tensor("loop_adapter_up.weight", &[rank, h]);
        }
        match kind {
            b'-' => {
                tensor("ffn_up.weight", &[h, c.ffn]);
                tensor("ffn_down.weight", &[c.ffn, h]);
            }
            b'*' => {
                tensor("attn_q.weight", &[h, c.heads * c.head_dim]);
                tensor("attn_k.weight", &[h, c.kv_heads * c.head_dim]);
                tensor("attn_v.weight", &[h, c.kv_heads * c.head_dim]);
                tensor("attn_output.weight", &[c.heads * c.head_dim, h]);
            }
            b'M' => {
                let (k, v, m) = (
                    c.key_heads * c.key_dim,
                    c.value_heads * c.value_dim,
                    c.steps,
                );
                tensor("attn_q.weight", &[h, k]);
                tensor("attn_k.weight", &[h, k * m]);
                tensor("attn_v.weight", &[h, v * m]);
                tensor("attn_gate.weight", &[h, v]);
                tensor("ssm_alpha.weight", &[h, c.value_heads]);
                tensor("ssm_beta.weight", &[h, c.value_heads * m]);
                tensor("ssm_a", &[c.value_heads]);
                tensor("ssm_dt.bias", &[c.value_heads]);
                tensor("ssm_conv1d.weight", &[c.kernel, v * m + k * (m + 1)]);
                tensor("ssm_norm.weight", &[v]);
                tensor("ssm_out.weight", &[v, h]);
            }
            _ => return Err(BAD),
        }
    }
    if w.tensors.len() != required.len() {
        return Err(Error::Format("tensor count"));
    }
    for (name, shape) in required {
        let Some(t) = w.tensors.get(&name) else {
            return Err(Error::Format("missing tensor"));
        };
        if t.shape != shape || t.bf16 != (shape.len() == 2 && !name.ends_with("ssm_conv1d.weight"))
        {
            return Err(Error::Format("tensor shape or precision"));
        }
    }
    // Validate in physical order to avoid faulting pages randomly on a busy host.
    let mut tensors: Vec<_> = w.tensors.values().collect();
    tensors.sort_unstable_by_key(|t| t.offset);
    for t in tensors {
        for bytes in w.data(t)?.chunks(1024 * 1024) {
            check(stop)?;
            let bad = if t.bf16 {
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|&v| u16::from_le_bytes(v) & 0x7f80 == 0x7f80)
            } else {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|&v| !f32::from_le_bytes(v).is_finite())
            };
            if bad {
                return Err(Error::NonFinite);
            }
        }
    }
    Ok(())
}
