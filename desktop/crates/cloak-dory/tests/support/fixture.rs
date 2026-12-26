//! Independent deterministic GGUF v3 fixture serializer for Dory 2.0 Fixture v1.

use super::{
    ADAPTER_RANK, ALIGNMENT, COND_DIM, CONV_DIM, CONV_KERNEL, CTX_LEN, FFN, GDP_INNER, GDP_K_DIM,
    GDP_K_HEADS, GDP_V_HEADS, HEAD_DIM, HIDDEN, INPUT_LAYERS, KV_HEADS, MAX_LOOPS, OUTPUT_LAYERS,
    PATTERN, PHYSICAL_LAYERS, Q_HEADS, RECURRENT_LAYERS, RMS_EPS, SUBSTEPS, TensorKind, VOCAB,
    tensor_bf16, tensor_f32,
};

const GGUF_VERSION: u32 = 3;
const GGUF_UINT32: u32 = 4;
const GGUF_INT32: u32 = 5;
const GGUF_FLOAT32: u32 = 6;
const GGUF_BOOL: u32 = 7;
const GGUF_STRING: u32 = 8;
const GGUF_ARRAY: u32 = 9;
const GGML_TYPE_F32: u32 = 0;
const GGML_TYPE_BF16: u32 = 30;

const TOKENS: [&str; VOCAB] = [
    "<unk>",
    "<s>",
    "</s>",
    "a",
    "b",
    "c",
    "d",
    "ab",
    "cd",
    "abcd",
    "<|im_start|>",
    "<|im_end|>",
    "<think>",
    "</think>",
    "e",
    "f",
];
const TOKEN_TYPES: [i32; VOCAB] = [2, 3, 3, 1, 1, 1, 1, 1, 1, 1, 3, 3, 4, 4, 1, 1];
const MERGES: [&str; 3] = ["a b", "c d", "ab cd"];
const CHAT_TEMPLATE: &str = concat!(
    "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n",
    "{% endfor %}<|im_start|>assistant\n<think></think>",
);

enum KvVal<'a> {
    U32(u32),
    F32(f32),
    Bool(bool),
    Str(&'a str),
    StrArr(&'a [&'a str]),
    I32Arr(&'a [i32]),
}

struct TensorSpec {
    name: String,
    dims: Vec<u64>,
    kind: TensorKind,
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn pad_align(buf: &mut Vec<u8>) {
    let rem = buf.len() % ALIGNMENT;
    if rem != 0 {
        buf.resize(buf.len() + ALIGNMENT - rem, 0);
    }
}

fn write_kv(buf: &mut Vec<u8>, key: &str, val: &KvVal<'_>) {
    push_str(buf, key);
    match val {
        KvVal::U32(v) => {
            buf.extend_from_slice(&GGUF_UINT32.to_le_bytes());
            buf.extend_from_slice(&v.to_le_bytes());
        }
        KvVal::F32(v) => {
            buf.extend_from_slice(&GGUF_FLOAT32.to_le_bytes());
            buf.extend_from_slice(&v.to_le_bytes());
        }
        KvVal::Bool(v) => {
            buf.extend_from_slice(&GGUF_BOOL.to_le_bytes());
            buf.push(u8::from(*v));
        }
        KvVal::Str(s) => {
            buf.extend_from_slice(&GGUF_STRING.to_le_bytes());
            push_str(buf, s);
        }
        KvVal::StrArr(items) => {
            buf.extend_from_slice(&GGUF_ARRAY.to_le_bytes());
            buf.extend_from_slice(&GGUF_STRING.to_le_bytes());
            buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
            for item in *items {
                push_str(buf, item);
            }
        }
        KvVal::I32Arr(items) => {
            buf.extend_from_slice(&GGUF_ARRAY.to_le_bytes());
            buf.extend_from_slice(&GGUF_INT32.to_le_bytes());
            buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
            for item in *items {
                buf.extend_from_slice(&item.to_le_bytes());
            }
        }
    }
}

fn push_linear(specs: &mut Vec<TensorSpec>, prefix: &str, n_in: usize, n_out: usize) {
    specs.push(TensorSpec {
        name: format!("{prefix}.weight"),
        dims: vec![n_in as u64, n_out as u64],
        kind: TensorKind::Bf16,
    });
    specs.push(TensorSpec {
        name: format!("{prefix}.bias"),
        dims: vec![n_out as u64],
        kind: TensorKind::F32Bias,
    });
}

fn push_t(specs: &mut Vec<TensorSpec>, name: impl Into<String>, dims: &[usize], kind: TensorKind) {
    specs.push(TensorSpec {
        name: name.into(),
        dims: dims.iter().map(|&d| d as u64).collect(),
        kind,
    });
}

fn tensor_specs() -> Vec<TensorSpec> {
    let mut s = Vec::with_capacity(94);
    push_t(
        &mut s,
        "token_embd.weight",
        &[HIDDEN, VOCAB],
        TensorKind::Bf16,
    );
    push_t(&mut s, "output_norm.weight", &[HIDDEN], TensorKind::F32Norm);
    push_t(&mut s, "output.weight", &[HIDDEN, VOCAB], TensorKind::Bf16);
    push_linear(&mut s, "loop_cond_up", 2 * COND_DIM, COND_DIM);
    push_linear(&mut s, "loop_cond_down", COND_DIM, COND_DIM);
    push_t(
        &mut s,
        "loop_entry_norm.weight",
        &[HIDDEN],
        TensorKind::F32Norm,
    );
    push_linear(&mut s, "loop_entry_gamma", COND_DIM, HIDDEN);
    push_linear(&mut s, "loop_entry_beta", COND_DIM, HIDDEN);
    push_linear(&mut s, "loop_exit_gate", COND_DIM, HIDDEN);
    push_linear(&mut s, "loop_input_mix", COND_DIM, HIDDEN);
    push_linear(&mut s, "state_update", HIDDEN, HIDDEN);
    push_t(
        &mut s,
        "state_alpha.weight",
        &[HIDDEN],
        TensorKind::F32StateAlpha,
    );

    let kd = GDP_K_HEADS * GDP_K_DIM;
    let vd = GDP_INNER;
    for (p, kind_ch) in PATTERN.bytes().enumerate() {
        push_t(
            &mut s,
            format!("blk.{p}.attn_norm.weight"),
            &[HIDDEN],
            TensorKind::F32Norm,
        );
        if p >= INPUT_LAYERS {
            push_linear(&mut s, &format!("blk.{p}.loop_gamma"), COND_DIM, HIDDEN);
            push_linear(&mut s, &format!("blk.{p}.loop_beta"), COND_DIM, HIDDEN);
            push_linear(&mut s, &format!("blk.{p}.loop_gate"), COND_DIM, HIDDEN);
            push_linear(
                &mut s,
                &format!("blk.{p}.loop_adapter_gate"),
                COND_DIM,
                ADAPTER_RANK,
            );
            push_t(
                &mut s,
                format!("blk.{p}.loop_adapter_down.weight"),
                &[HIDDEN, ADAPTER_RANK],
                TensorKind::Bf16,
            );
            push_t(
                &mut s,
                format!("blk.{p}.loop_adapter_up.weight"),
                &[ADAPTER_RANK, HIDDEN],
                TensorKind::Bf16,
            );
        }
        match kind_ch {
            b'M' => {
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_q.weight"),
                    &[HIDDEN, kd],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_k.weight"),
                    &[HIDDEN, SUBSTEPS * kd],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_v.weight"),
                    &[HIDDEN, SUBSTEPS * vd],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_gate.weight"),
                    &[HIDDEN, vd],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_alpha.weight"),
                    &[HIDDEN, GDP_V_HEADS],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_beta.weight"),
                    &[HIDDEN, SUBSTEPS * GDP_V_HEADS],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_a"),
                    &[GDP_V_HEADS],
                    TensorKind::F32NegA,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_dt.bias"),
                    &[GDP_V_HEADS],
                    TensorKind::F32Bias,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_conv1d.weight"),
                    &[CONV_KERNEL, CONV_DIM],
                    TensorKind::F32Conv,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_norm.weight"),
                    &[vd],
                    TensorKind::F32Norm,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ssm_out.weight"),
                    &[vd, HIDDEN],
                    TensorKind::Bf16,
                );
            }
            b'*' => {
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_q.weight"),
                    &[HIDDEN, Q_HEADS * HEAD_DIM],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_k.weight"),
                    &[HIDDEN, KV_HEADS * HEAD_DIM],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_v.weight"),
                    &[HIDDEN, KV_HEADS * HEAD_DIM],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.attn_output.weight"),
                    &[Q_HEADS * HEAD_DIM, HIDDEN],
                    TensorKind::Bf16,
                );
            }
            _ => {
                push_t(
                    &mut s,
                    format!("blk.{p}.ffn_up.weight"),
                    &[HIDDEN, FFN],
                    TensorKind::Bf16,
                );
                push_t(
                    &mut s,
                    format!("blk.{p}.ffn_down.weight"),
                    &[FFN, HIDDEN],
                    TensorKind::Bf16,
                );
            }
        }
    }
    s
}

/// Builds the complete deterministic Dory 2.0 Fixture v1 GGUF v3 byte buffer.
pub fn fixture() -> Vec<u8> {
    let kvs: [(&str, KvVal<'_>); 49] = [
        ("general.architecture", KvVal::Str("dory2")),
        ("general.type", KvVal::Str("model")),
        ("general.name", KvVal::Str("Dory2.0-Tiny-Fixture-v1")),
        ("general.version", KvVal::Str("2.0")),
        ("general.basename", KvVal::Str("Dory2.0")),
        ("general.size_label", KvVal::Str("tiny")),
        ("general.file_type", KvVal::U32(32)),
        ("general.quantization_version", KvVal::U32(2)),
        ("general.alignment", KvVal::U32(ALIGNMENT as u32)),
        ("general.sampling.top_p", KvVal::F32(0.95)),
        ("general.sampling.temp", KvVal::F32(1.0)),
        ("dory2.block_count", KvVal::U32(PHYSICAL_LAYERS as u32)),
        ("dory2.context_length", KvVal::U32(CTX_LEN as u32)),
        ("dory2.embedding_length", KvVal::U32(HIDDEN as u32)),
        ("dory2.feed_forward_length", KvVal::U32(FFN as u32)),
        ("dory2.attention.head_count", KvVal::U32(Q_HEADS as u32)),
        ("dory2.attention.head_count_kv", KvVal::U32(KV_HEADS as u32)),
        (
            "dory2.attention.layer_norm_rms_epsilon",
            KvVal::F32(RMS_EPS as f32),
        ),
        ("dory2.attention.key_length", KvVal::U32(HEAD_DIM as u32)),
        ("dory2.attention.value_length", KvVal::U32(HEAD_DIM as u32)),
        ("dory2.input_layer_count", KvVal::U32(INPUT_LAYERS as u32)),
        (
            "dory2.recurrent_layer_count",
            KvVal::U32(RECURRENT_LAYERS as u32),
        ),
        ("dory2.output_layer_count", KvVal::U32(OUTPUT_LAYERS as u32)),
        ("dory2.num_loops", KvVal::U32(MAX_LOOPS as u32)),
        ("dory2.layer_pattern", KvVal::Str(PATTERN)),
        ("dory2.recurrent_kv_cache_mode", KvVal::Str("per_loop")),
        (
            "dory2.loop_conditioning.hidden_size",
            KvVal::U32(COND_DIM as u32),
        ),
        (
            "dory2.loop_conditioning.max_loops",
            KvVal::U32(MAX_LOOPS as u32),
        ),
        ("dory2.loop_adapter_rank", KvVal::U32(ADAPTER_RANK as u32)),
        ("dory2.loop_input_mixing", KvVal::Bool(true)),
        ("dory2.ssm.conv_kernel", KvVal::U32(CONV_KERNEL as u32)),
        ("dory2.ssm.inner_size", KvVal::U32(GDP_INNER as u32)),
        ("dory2.ssm.state_size", KvVal::U32(GDP_K_DIM as u32)),
        ("dory2.ssm.time_step_rank", KvVal::U32(GDP_V_HEADS as u32)),
        ("dory2.ssm.group_count", KvVal::U32(GDP_K_HEADS as u32)),
        ("dory2.ssm.householder_count", KvVal::U32(SUBSTEPS as u32)),
        ("tokenizer.ggml.model", KvVal::Str("gpt2")),
        ("tokenizer.ggml.pre", KvVal::Str("pixtral")),
        ("tokenizer.ggml.tokens", KvVal::StrArr(&TOKENS)),
        ("tokenizer.ggml.token_type", KvVal::I32Arr(&TOKEN_TYPES)),
        ("tokenizer.ggml.merges", KvVal::StrArr(&MERGES)),
        ("tokenizer.ggml.bos_token_id", KvVal::U32(1)),
        ("tokenizer.ggml.eos_token_id", KvVal::U32(11)),
        ("tokenizer.ggml.unknown_token_id", KvVal::U32(0)),
        ("tokenizer.ggml.padding_token_id", KvVal::U32(11)),
        ("tokenizer.ggml.add_bos_token", KvVal::Bool(false)),
        ("tokenizer.ggml.add_eos_token", KvVal::Bool(false)),
        ("tokenizer.ggml.clean_spaces", KvVal::Bool(false)),
        ("tokenizer.chat_template", KvVal::Str(CHAT_TEMPLATE)),
    ];

    let specs = tensor_specs();
    let mut buf = Vec::with_capacity(14_080);
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&GGUF_VERSION.to_le_bytes());
    buf.extend_from_slice(&(specs.len() as u64).to_le_bytes());
    buf.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
    for (key, val) in &kvs {
        write_kv(&mut buf, key, val);
    }

    let mut payload = Vec::new();
    for spec in &specs {
        let len: usize = spec.dims.iter().map(|&d| d as usize).product();
        let offset = payload.len() as u64;
        push_str(&mut buf, &spec.name);
        buf.extend_from_slice(&(spec.dims.len() as u32).to_le_bytes());
        for &d in &spec.dims {
            buf.extend_from_slice(&d.to_le_bytes());
        }
        let dtype = match spec.kind {
            TensorKind::Bf16 => GGML_TYPE_BF16,
            _ => GGML_TYPE_F32,
        };
        buf.extend_from_slice(&dtype.to_le_bytes());
        buf.extend_from_slice(&offset.to_le_bytes());
        match spec.kind {
            TensorKind::Bf16 => {
                for bits in tensor_bf16(&spec.name, len) {
                    payload.extend_from_slice(&bits.to_le_bytes());
                }
            }
            kind => {
                for val in tensor_f32(&spec.name, len, kind) {
                    payload.extend_from_slice(&val.to_le_bytes());
                }
            }
        }
        pad_align(&mut payload);
    }

    pad_align(&mut buf);
    buf.extend_from_slice(&payload);
    buf
}
