//! Independent Dory 2.0 numerical calibration oracle and tiny GGUF v3 fixture (Contract v1).
//!
//! # Reference provenance (read-only calibration inputs)
//! - Official checkpoint: `nvidia/NVIDIA-Nemotron-Labs-Dory2.0-4B-GGUF`
//!   (`NVIDIA-Nemotron-Labs-Dory2.0-4B-BF16.gguf`, rev `a08b6fd522cfca5b2a5d63cb075073da944125c9`,
//!   8,243,634,912 B, 774 tensors = 468 BF16 + 306 F32, OpenMDW-1.1, publisher LFS SHA-256
//!   `9cbc59e3100d768affe4372fb0cc5cbc2ed28c3e19529171aadd254f344ccd17`).
//! - Graph & KV schema: `shan18/llama.cpp@c7a2009584dce855eb7dece379010e89f1ceb521`
//!   (`src/models/dory2.cpp`, `src/llama-arch.cpp`, `conversion/dory2.py`).
//! - Cache & loop tests: `shan18/llama.cpp@957aeb2e512bf105175ef5992d61d4e1842c9755`
//!   (`tests/test-llama-archs.cpp`) and `shan18/vllm@46aa641c55ba7f2462039409f367bfa9d524805c`
//!   (`tests/models/test_dory2.py`).
//!
//! Frozen before evaluating the production graph. The F32 path must match
//! each expected logit to 2e-5 absolute plus 2e-4 relative tolerance.

pub mod fixture;
pub mod oracle;

pub use fixture::fixture;
pub use oracle::{GOLDEN, oracle, oracle_trace};

pub const HIDDEN: usize = 8;
pub const FFN: usize = 12;
pub const HEAD_DIM: usize = 4;
pub const Q_HEADS: usize = 2;
pub const KV_HEADS: usize = 1;
pub const GDP_V_HEADS: usize = 2;
pub const GDP_V_DIM: usize = 2;
pub const GDP_INNER: usize = 4;
pub const GDP_K_HEADS: usize = 1;
pub const GDP_K_DIM: usize = 4;
pub const SUBSTEPS: usize = 2;
pub const CONV_KERNEL: usize = 3;
pub const CONV_DIM: usize = SUBSTEPS * GDP_INNER + (SUBSTEPS + 1) * GDP_K_HEADS * GDP_K_DIM;
pub const COND_DIM: usize = 4;
pub const MAX_LOOPS: usize = 4;
pub const ADAPTER_RANK: usize = 2;
pub const INPUT_LAYERS: usize = 1;
pub const RECURRENT_LAYERS: usize = 3;
pub const OUTPUT_LAYERS: usize = 1;
pub const PHYSICAL_LAYERS: usize = INPUT_LAYERS + RECURRENT_LAYERS + OUTPUT_LAYERS;
pub const PATTERN: &str = "MM*--";
pub const VOCAB: usize = 16;
pub const CTX_LEN: usize = 64;
pub const ALIGNMENT: usize = 32;
pub const RMS_EPS: f64 = 1e-5;
pub const GDN_L2_EPS: f64 = 1e-6;

pub const FIXTURE_TOKEN_IDS: [u32; 3] = [7, 4, 9];
pub const FIXTURE_BYTES: usize = 14_080;
pub const FIXTURE_SHA256: &str = "f38ae9fc20a81e7a5f358b938c4b3eec36df04442a74df514942dc38dc1d8032";

#[derive(Clone, Copy)]
pub(crate) enum TensorKind {
    Bf16,
    F32Bias,
    F32Norm,
    F32NegA,
    F32Conv,
    F32StateAlpha,
}

fn seed_for(name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in name.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^ 0xd027_2026_a201_0001
}

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn f32_to_bf16(v: f32) -> u16 {
    let bits = v.to_bits();
    let lsb = (bits >> 16) & 1;
    ((bits.wrapping_add(0x7fff + lsb)) >> 16) as u16
}

fn bf16_to_f64(bits: u16) -> f64 {
    f64::from(f32::from_bits(u32::from(bits) << 16))
}

pub(crate) fn tensor_bf16(name: &str, len: usize) -> Vec<u16> {
    let mut state = seed_for(name);
    (0..len)
        .map(|_| {
            let r = next_u64(&mut state);
            let u = ((r >> 11) & 0xffff) as f32 / 65_536.0;
            let sign = if (r & 1) == 0 { 1.0_f32 } else { -1.0_f32 };
            f32_to_bf16(sign * (0.125 + 0.375 * u))
        })
        .collect()
}

pub(crate) fn tensor_f32(name: &str, len: usize, kind: TensorKind) -> Vec<f32> {
    let mut state = seed_for(name);
    (0..len)
        .map(|_| {
            let r = next_u64(&mut state);
            let u = ((r >> 11) & 0xffff) as f32 / 65_536.0;
            let sign = if (r & 1) == 0 { 1.0_f32 } else { -1.0_f32 };
            match kind {
                TensorKind::Bf16 => {
                    f32::from_bits(u32::from(f32_to_bf16(sign * (0.125 + 0.375 * u))) << 16)
                }
                TensorKind::F32Bias => sign * (0.0625 + 0.1875 * u),
                TensorKind::F32Norm => 0.75 + 0.5 * u,
                TensorKind::F32NegA => -(0.375 + 1.125 * u),
                TensorKind::F32Conv => sign * (0.125 + 0.375 * u),
                TensorKind::F32StateAlpha => sign * (0.25 + 0.5 * u),
            }
        })
        .collect()
}

pub(crate) fn tensor_f64(name: &str, len: usize, kind: TensorKind) -> Vec<f64> {
    match kind {
        TensorKind::Bf16 => tensor_bf16(name, len)
            .into_iter()
            .map(bf16_to_f64)
            .collect(),
        _ => tensor_f32(name, len, kind)
            .into_iter()
            .map(f64::from)
            .collect(),
    }
}
