//! Frontier local model profiles, hardware-tier recommendation rules, and DFlash 2
//! speculative-draft pairings for `Muse Glimmer 1.5 30B`, `Mistral 5 NemoChonk-Nano-95B-A7B`,
//! and `Qwen4 35B-A3B` on unified `llama.cpp b13595`, `vmlx-worker`, and `nano-worker`.
//!
//! Designed as a standalone service-layer module that `spheres/local/catalog.rs` can wire
//! directly without duplicating hardware-tier or tool-safety invariants.

use cloak_core::local_models_studio::{
    SpeculativeCapability, SpeculativeMode, SpeculativePrecedenceInput,
};
use cloak_core::models::{
    GEMMA_4_E2B_GGUF, GEMMA_4_E4B_GGUF, GLIMMER_Q4_MIN_RAM_GIB, INKLING_2_SMALL_IQ2_XXS,
    INKLING_2_SMALL_MIN_RAM_GIB, INKLING_MINI_UD_Q2_K_XL, LFM3_1_7B_DFLASH2, LFM3_VL_2B_DFLASH2,
    MIN_FRONTIER_LLAMA_BUILD, MISTRAL_5_NEMOCHONK_DMIX_Q3, MISTRAL_5_NEMOCHONK_FLASH_MXFP4,
    MISTRAL_5_NEMOCHONK_FLASH_Q2_K, MISTRAL_5_NEMOCHONK_MXFP4, MISTRAL_5_NEMOCHONK_UD_Q4,
    MUSE_GLIMMER_15, MUSE_GLIMMER_15_COMPACT, MUSE_GLIMMER_15_ORA_2_5BPW,
    MUSE_GLIMMER_15_ORA_3_1BPW, MUSE_GLIMMER_15_Q4_XL, MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
    MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2, NEMOCHONK_DMIX_MIN_RAM_GIB, NEMOCHONK_FLASH_MIN_RAM_GIB,
    NEMOCHONK_MIN_RAM_GIB, NEMOTRON_CASCADE_3_IQ4_NL, NEMOTRON_CASCADE_3_MIN_RAM_GIB,
    NEMOTRON_CASCADE_3_MLX_4BIT, NEMOTRON_CASCADE_3_Q5_0, NEMOTRON_CASCADE_3_Q5_0_XL,
    NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB, NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB, QWEN4_35B_BASEQUANT_V1,
    QWEN4_35B_ORA_2_6BPW, QWEN4_35B_ORA_3_5BPW, QWEN4_35B_UD_IQ2_M, QWEN4_BASEQUANT_MIN_RAM_GIB,
    QWEN4_IQ2_MIN_RAM_GIB, QWEN35_2B_GGUF, QWEN35_9B_GGUF, QWEN38_27B_UD_Q4_K_M,
};
use serde::{Deserialize, Serialize};

pub const CONTEXT_WINDOW_1M_TOKENS: u32 = 1_048_576;
/// Minimum `llama.cpp` build carrying PR `#35283` (`common/parsers/muse.cpp` token-aware Muse
/// parser) required for Muse Glimmer 1.5 30B structured tool calling in Nanocode.
pub const MIN_MUSE_TOOL_CALL_LLAMA_BUILD: u32 = 13_580;
/// Unified pinned `llama.cpp` release build (`b13595`, commit `3f463db4`).
pub const PINNED_LLAMA_BUILD: u32 = 13_595;
pub const INKLING_ORA_26_ID: &str = "inkling-mini-ora-2.6bpw";
pub const INKLING_MINI_OQ25E_MTP_ID: &str = "inkling-mini-oq2.5e-mtp";
pub const INKLING_MINI_JANGHT42_ID: &str = "inkling-mini-janght4.2";
pub const QWEN4_35B_BASEQUANT_V1_ID: &str = QWEN4_35B_BASEQUANT_V1;
pub const QWEN4_35B_UD_Q3_ID: &str = "qwen4-35b-a3b-ud-q3";
pub const QWEN4_35B_LAYERFIT_MLX_ID: &str = "qwen4-35b-a3b-layerfit-mlx-2.5bit";
pub const QWEN35_4B_VMLX_ID: &str = "qwen35-4b-vmlx";
pub const QWEN35_4B_GGUF_ID: &str = "qwen35-4b";
pub const QWEN38_FLASH_NEXT_2L_ID: &str = "qwen38-flash-next-jang2l";
pub const QWEN38_FLASH_NEXT_4M_ID: &str = "qwen38-flash-next-jang4m";
pub const MISTRAL_5_NEMOCHONK_NANO_OQ3E_ID: &str = "mistral-5-nemochonk-nano-95b-oq3e-mtp";
pub const MISTRAL_5_NEMOCHONK_FLASH_OQ4E_ID: &str = "mistral-5-nemochonk-flash-422b-oq4e-mtp";
pub const INKLING_2_SMALL_OQ2E_MLX_ID: &str = "inkling-2-small-oq2e-mlx";
pub const INKLING_2_SMALL_OQ4E_MLX_ID: &str = "inkling-2-small-oq4e-mlx";
pub const DEEPSEEK_V41_FLASH_MLX_LOSSLESS_ID: &str = "deepseek-v41-flash-1214-mlx-lossless";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReasoningEffortLevel {
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ReasoningEffortLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeculativeDraftKind {
    None,
    DFlash2,
    NativeMtp,
    DSpark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DFlash2DraftPairing {
    pub target_model_id: &'static str,
    pub draft_id: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    pub file_path: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub spec_type: &'static str,
    pub block_size: u8,
    pub recommended_draft_n_max: u8,
    pub runtime_engine: &'static str,
    pub min_engine_build: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontierModelProfile {
    pub id: &'static str,
    pub manifest_name: &'static str,
    pub display_name: &'static str,
    pub family: &'static str,
    pub min_ram_gib: u32,
    pub recommended_ram_gib: u32,
    pub working_memory_gib: f64,
    pub download_gb: f64,
    pub context_window_tokens: u32,
    pub default_local_context_tokens: u32,
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub supports_reasoning_effort: bool,
    pub reasoning_effort_levels: &'static [ReasoningEffortLevel],
    pub default_reasoning_effort: Option<ReasoningEffortLevel>,
    pub dflash2_draft_id: Option<&'static str>,
    pub speculative_kind: SpeculativeDraftKind,
    pub engine_label: &'static str,
    pub min_engine_build: Option<u32>,
    pub apple_silicon_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareTierRecommendation {
    pub ram_gib: u32,
    pub is_apple_silicon: bool,
    pub default_chat_model_id: &'static str,
    pub default_agent_model_id: &'static str,
    pub featured_frontier_ids: &'static [&'static str],
    pub rationale: &'static str,
}

const EFFORT_GLIMMER: &[ReasoningEffortLevel] = &[
    ReasoningEffortLevel::Low,
    ReasoningEffortLevel::Medium,
    ReasoningEffortLevel::High,
    ReasoningEffortLevel::XHigh,
];
const EFFORT_NEMOCHONK: &[ReasoningEffortLevel] = &[
    ReasoningEffortLevel::Low,
    ReasoningEffortLevel::High,
    ReasoningEffortLevel::Max,
];
const EFFORT_STANDARD: &[ReasoningEffortLevel] = &[
    ReasoningEffortLevel::None,
    ReasoningEffortLevel::Low,
    ReasoningEffortLevel::Medium,
    ReasoningEffortLevel::High,
];

const fn base_profile(
    id: &'static str,
    display_name: &'static str,
    family: &'static str,
    ram: (u32, u32),
    mem: (f64, f64),
    engine_label: &'static str,
) -> FrontierModelProfile {
    FrontierModelProfile {
        id,
        manifest_name: id,
        display_name,
        family,
        min_ram_gib: ram.0,
        recommended_ram_gib: ram.1,
        working_memory_gib: mem.0,
        download_gb: mem.1,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label,
        min_engine_build: None,
        apple_silicon_only: false,
    }
}

macro_rules! frontier_profiles {
    ($(
        $id:expr => $name:literal | $fam:literal | ($min_r:expr, $rec_r:expr)
            | ($work_g:expr, $dl_g:expr) | $eng:literal
            $(| { $($f:ident: $v:expr),* $(,)? })?;
    )*) => {
        const FRONTIER_PROFILES: &[FrontierModelProfile] = &[$(
            FrontierModelProfile {
                $($($f: $v,)*)?
                ..base_profile($id, $name, $fam, ($min_r, $rec_r), ($work_g, $dl_g), $eng)
            },
        )*];
    };
}

macro_rules! dflash2_pairings {
    ($(
        $target:expr => $draft:literal | $repo:literal | $rev:literal | $file:literal
            | $sz:literal | $sha:literal | ($blk:expr, $nmax:expr) | $eng:literal | $minb:expr;
    )*) => {
        const DFLASH2_PAIRINGS: &[DFlash2DraftPairing] = &[$(
            DFlash2DraftPairing {
                target_model_id: $target,
                draft_id: $draft,
                repo: $repo,
                revision: $rev,
                file_path: $file,
                size_bytes: $sz,
                sha256: $sha,
                spec_type: "draft-dflash2",
                block_size: $blk,
                recommended_draft_n_max: $nmax,
                runtime_engine: $eng,
                min_engine_build: $minb,
            },
        )*];
    };
}

frontier_profiles! {
    // Muse Glimmer 1.5 tool calling is enabled on llama.cpp >= b13580 (bundled b13595 PR #35283
    // unified Muse parser + bundled hardened coding template).
    MUSE_GLIMMER_15_Q4_XL => "Muse Glimmer 1.5 30B (1M Context · Vision · DFlash 2)" | "muse-glimmer-1.5"
        | (GLIMMER_Q4_MIN_RAM_GIB, 32) | (20.5, 17.35) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2-q4"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15 => "Muse Glimmer 1.5 30B (Meta INT4 · Vision · DFlash 2)" | "muse-glimmer-1.5"
        | (24, 32) | (19.5, 17.35) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15_COMPACT => "Muse Glimmer 1.5 30B Compact (Text · IQ2_XXS)" | "muse-glimmer-1.5"
        | (16, 16) | (12.0, 8.92) | "llama.cpp (b13595 + DFlash 2)"
        | { default_local_context_tokens: 16_384, reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2-q4-0"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15_ORA_3_1BPW => "Muse Glimmer 1.5 30B (16 GB GPU · Ora 3.1bpw · DFlash 2)" | "muse-glimmer-1.5"
        | (16, 24) | (14.2, 10.74) | "llama.cpp (b13595 + DFlash 2)"
        | { reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-ora-dflash2"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15_ORA_2_5BPW => "Muse Glimmer 1.5 30B (12 GB GPU · Ora 2.5bpw · DFlash 2)" | "muse-glimmer-1.5"
        | (16, 16) | (10.0, 8.88) | "llama.cpp (b13595 + DFlash 2)"
        | { reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-ora-dflash2"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15_UNCENSORED_IQ4_XS => "Muse Glimmer 1.5 30B Uncensored (IQ4_XS · DFlash 2)" | "muse-glimmer-1.5"
        | (24, 24) | (18.0, 15.22) | "llama.cpp (b13595 + DFlash 2)"
        | { reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2 => "Muse Glimmer 1.5 30B Uncensored Compact (16 GB · Text-Only · RCO IQ2_XXS_RL)"
        | "muse-glimmer-1.5" | (16, 16) | (12.5, 9.80) | "llama.cpp (b13595 + DFlash 2)"
        | { default_local_context_tokens: 16_384, reasoning_effort_levels: EFFORT_GLIMMER,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MISTRAL_5_NEMOCHONK_MXFP4 => "Mistral 5 NemoChonk-Nano 95B-A7B (MXFP4 · Vision · 1M)" | "mistral-5-nemochonk"
        | (NEMOCHONK_MIN_RAM_GIB, 96) | (60.0, 55.21) | "llama.cpp (b13595 + libmtmd + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            dflash2_draft_id: Some("nemochonk-nano-95b-dflash2"),
            speculative_kind: SpeculativeDraftKind::NativeMtp, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MISTRAL_5_NEMOCHONK_UD_Q4 => "Mistral 5 NemoChonk-Nano 95B-A7B (Unsloth UD-Q4_K_XL · Vision)"
        | "mistral-5-nemochonk" | (NEMOCHONK_MIN_RAM_GIB, 96) | (61.5, 56.72) | "llama.cpp (b13595 + libmtmd + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            dflash2_draft_id: Some("nemochonk-nano-95b-dflash2"),
            speculative_kind: SpeculativeDraftKind::NativeMtp, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    NEMOTRON_CASCADE_3_Q5_0 => "Nemotron Cascade 3 30B-A3B (Coding · Q5_0 · 1M)" | "nemotron-cascade-3"
        | (NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB, 32) | (23.5, 21.82) | "llama.cpp (b13595 · nemotron_h_moe)"
        | { min_engine_build: Some(12_858) };
    NEMOTRON_CASCADE_3_IQ4_NL => "Nemotron Cascade 3 30B-A3B (24 GB · IQ4_NL · 1M)" | "nemotron-cascade-3"
        | (NEMOTRON_CASCADE_3_MIN_RAM_GIB, 24) | (20.5, 18.53) | "llama.cpp (b13595 · nemotron_h_moe)"
        | { min_engine_build: Some(12_858) };
    NEMOTRON_CASCADE_3_Q5_0_XL => "Nemotron Cascade 3 30B-A3B (Max Fidelity · Q5_0_XL · 1M)" | "nemotron-cascade-3"
        | (NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB, 48) | (27.0, 24.41) | "llama.cpp (b13595 · nemotron_h_moe)"
        | { default_reasoning_effort: Some(ReasoningEffortLevel::High), min_engine_build: Some(12_858) };
    NEMOTRON_CASCADE_3_MLX_4BIT => "Nemotron Cascade 3 30B-A3B (Apple Silicon · MLX 4-bit)" | "nemotron-cascade-3"
        | (NEMOTRON_CASCADE_3_MIN_RAM_GIB, 24) | (18.5, 17.79) | "vmlx-swift (nemotron_h)"
        | { apple_silicon_only: true };
    QWEN4_35B_UD_Q3_ID => "Qwen4 35B-A3B (Vision · MoE · DFlash 2)" | "qwen4"
        | (32, 32) | (21.5, 31.78) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { supports_vision: true, dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    QWEN4_35B_BASEQUANT_V1_ID => "Qwen4 35B-A3B (High-Precision BaseQuant V1 · Vision · DFlash 2)" | "qwen4"
        | (QWEN4_BASEQUANT_MIN_RAM_GIB, QWEN4_BASEQUANT_MIN_RAM_GIB) | (26.5, 49.88) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { supports_vision: true, dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    INKLING_ORA_26_ID => "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)" | "inkling-2-mini"
        | (16, 16) | (10.2, 9.09) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 19_456, default_local_context_tokens: 19_456, supports_vision: true };
    QWEN35_4B_VMLX_ID => "Qwen 3.5 4B (Fast + Vision)" | "qwen35"
        | (8, 8) | (5.0, 3.1) | "vmlx-swift (MLXVLM)"
        | { context_window_tokens: 32_768, supports_vision: true,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low), apple_silicon_only: true };
    QWEN35_4B_GGUF_ID => "Qwen 3.5 4B (Fast + Vision)" | "qwen35"
        | (8, 8) | (4.2, 3.41) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 32_768, supports_vision: true,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low) };
    QWEN38_FLASH_NEXT_2L_ID => "Qwen 3.8 Flash Next (64 GB+)" | "qwen38-flash-next"
        | (64, 64) | (48.0, 70.5) | "vmlx-swift (MLXVLM + MTP)"
        | { context_window_tokens: 32_768, supports_vision: true,
            speculative_kind: SpeculativeDraftKind::NativeMtp, apple_silicon_only: true };
    QWEN38_FLASH_NEXT_4M_ID => "Qwen 3.8 Flash Next 4M (128 GB+)" | "qwen38-flash-next"
        | (128, 128) | (73.0, 103.5) | "vmlx-swift (MLXVLM + MTP)"
        | { context_window_tokens: 32_768, supports_vision: true,
            speculative_kind: SpeculativeDraftKind::NativeMtp, apple_silicon_only: true };
    QWEN35_2B_GGUF => "Qwen 3.5 2B (Ultra-Fast · 8 GB)" | "qwen35"
        | (8, 8) | (2.9, 1.28) | "llama.cpp (b13595)"
        | { context_window_tokens: 32_768, default_reasoning_effort: Some(ReasoningEffortLevel::Low) };
    GEMMA_4_E2B_GGUF => "Gemma 4 E2B (Fast + Vision · 8 GB)" | "gemma4"
        | (8, 8) | (3.8, 3.40) | "llama.cpp (b13595 + libmtmd + MTP)"
        | { context_window_tokens: 32_768, supports_vision: true, supports_reasoning_effort: false,
            default_reasoning_effort: None, speculative_kind: SpeculativeDraftKind::NativeMtp };
    INKLING_MINI_UD_Q2_K_XL => "Inkling 2 Mini (16 GB · Vision · UD-Q2_K_XL)" | "inkling-2-mini"
        | (16, 16) | (11.2, 9.78) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 19_456, default_local_context_tokens: 19_456, supports_vision: true,
            speculative_kind: SpeculativeDraftKind::DSpark };
    INKLING_MINI_OQ25E_MTP_ID => "Inkling 2 Mini (16 GB · Vision · oQ2.5e MTP)" | "inkling-2-mini"
        | (16, 16) | (13.0, 11.57) | "oMLX / MLX (MTP)"
        | { context_window_tokens: 19_456, default_local_context_tokens: 19_456, supports_vision: true,
            speculative_kind: SpeculativeDraftKind::NativeMtp, apple_silicon_only: true };
    QWEN4_35B_UD_IQ2_M => "Qwen4 35B-A3B (24 GB Coding · Vision · UD-IQ2_M)" | "qwen4"
        | (QWEN4_IQ2_MIN_RAM_GIB, 24) | (17.5, 27.51) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { supports_vision: true, dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    QWEN4_35B_LAYERFIT_MLX_ID => "Qwen4 35B-A3B (24 GB Coding · LayerFit MLX 2.5-bit)" | "qwen4"
        | (24, 24) | (15.4, 27.85) | "oMLX / MLX (LayerFit)"
        | { supports_vision: true, apple_silicon_only: true };
    INKLING_MINI_JANGHT42_ID => "Inkling 2 Mini (24 GB+ · Vision · JANGHT4.2)" | "inkling-2-mini"
        | (24, 32) | (16.5, 14.68) | "oMLX / vmlx-swift (JANGHT · DFlash 2)"
        | { context_window_tokens: 19_456, default_local_context_tokens: 19_456, supports_vision: true,
            speculative_kind: SpeculativeDraftKind::DFlash2, apple_silicon_only: true };
    MISTRAL_5_NEMOCHONK_NANO_OQ3E_ID => "Mistral 5 NemoChonk-Nano 95B-A7B (64 GB MLX · oQ3e MTP)"
        | "mistral-5-nemochonk" | (64, 64) | (54.0, 50.02) | "oMLX 0.8.8+ (MLX + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            speculative_kind: SpeculativeDraftKind::NativeMtp, apple_silicon_only: true };
    INKLING_2_SMALL_IQ2_XXS => "Inkling 2 Small 594B (192 GB+ · Vision · IQ2_XXS-mix)" | "inkling-2-small"
        | (INKLING_2_SMALL_MIN_RAM_GIB, 192) | (164.0, 150.67) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 131_072, supports_vision: true, min_engine_build: Some(12_858) };
    INKLING_2_SMALL_OQ2E_MLX_ID => "Inkling 2 Small 594B (256 GB+ · oQ2e MLX + MTP)" | "inkling-2-small"
        | (256, 256) | (208.0, 194.74) | "oMLX (MLX + DSpark MTP)"
        | { context_window_tokens: 131_072, speculative_kind: SpeculativeDraftKind::DSpark,
            apple_silicon_only: true };
    INKLING_2_SMALL_OQ4E_MLX_ID => "Inkling 2 Small 594B (512 GB · oQ4e MLX + MTP)" | "inkling-2-small"
        | (512, 512) | (368.0, 341.51) | "oMLX (MLX + DSpark MTP)"
        | { context_window_tokens: 131_072, speculative_kind: SpeculativeDraftKind::DSpark,
            apple_silicon_only: true };
    MISTRAL_5_NEMOCHONK_FLASH_Q2_K => "Mistral 5 NemoChonk-Flash 422B-A24B (256 GB+ · Q2_K · Vision)"
        | "mistral-5-nemochonk-flash" | (NEMOCHONK_FLASH_MIN_RAM_GIB, 256) | (208.0, 193.98)
        | "llama.cpp (b13595 + libmtmd + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            speculative_kind: SpeculativeDraftKind::NativeMtp, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MISTRAL_5_NEMOCHONK_FLASH_MXFP4 => "Mistral 5 NemoChonk-Flash 422B-A24B (512 GB · Native MXFP4 · Vision)"
        | "mistral-5-nemochonk-flash" | (NEMOCHONK_FLASH_MIN_RAM_GIB, 512) | (252.0, 235.20)
        | "llama.cpp (b13595 + libmtmd + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            speculative_kind: SpeculativeDraftKind::NativeMtp, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    MISTRAL_5_NEMOCHONK_FLASH_OQ4E_ID => "Mistral 5 NemoChonk-Flash 422B-A24B (256-512 GB MLX · oQ4e MTP)"
        | "mistral-5-nemochonk-flash" | (256, 256) | (197.0, 242.92) | "oMLX 0.8.8+ (MLX + MTP)"
        | { supports_vision: true, reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            speculative_kind: SpeculativeDraftKind::NativeMtp, apple_silicon_only: true };
    DEEPSEEK_V41_FLASH_MLX_LOSSLESS_ID => "DeepSeek V4.1 Flash 1214 Lossless (512 GB Mac · MLX)"
        | "deepseek-v41-flash" | (512, 512) | (320.0, 512.23) | "oMLX / mlx-vlm (deepseek_v41)"
        | { context_window_tokens: 131_072, supports_vision: true, apple_silicon_only: true };
    LFM3_1_7B_DFLASH2 => "Liquid LFM3 1.7B (Ultra-Fast · DFlash 2)" | "lfm3"
        | (8, 8) | (1.8, 1.10) | "llama.cpp (b13595 + DFlash 2)"
        | { context_window_tokens: 32_768, default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("lfm3-1.7b-dflash2-q4-k-m"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    LFM3_VL_2B_DFLASH2 => "Liquid LFM3-VL 2B (Fast Vision · DFlash 2)" | "lfm3"
        | (8, 8) | (2.4, 1.30) | "llama.cpp (b13595 + libmtmd + DFlash 2)"
        | { context_window_tokens: 32_768, supports_vision: true,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low),
            dflash2_draft_id: Some("lfm3-vl-2b-dflash2-q4-k-m"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    GEMMA_4_E4B_GGUF => "Gemma 4 E4B (iGPU & 6 GB GPU · Vision)" | "gemma4"
        | (12, 16) | (6.0, 5.15) | "llama.cpp (b13595 + libmtmd + MTP)"
        | { context_window_tokens: 32_768, supports_vision: true, supports_reasoning_effort: false,
            default_reasoning_effort: None, speculative_kind: SpeculativeDraftKind::NativeMtp };
    QWEN35_9B_GGUF => "Qwen 3.5 9B (8 GB GPU · Vision · UD-Q4_K_XL)" | "qwen35"
        | (12, 16) | (7.8, 6.88) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 32_768, supports_vision: true,
            default_reasoning_effort: Some(ReasoningEffortLevel::Low) };
    QWEN4_35B_ORA_2_6BPW => "Qwen4 35B-A3B (16 GB GPU Coding · Ora 2.6bpw)" | "qwen4"
        | (24, 24) | (13.0, 23.39) | "llama.cpp (b13595 + DFlash 2)"
        | { dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    QWEN4_35B_ORA_3_5BPW => "Qwen4 35B-A3B (24 GB GPU Coding · Ora 3.5bpw)" | "qwen4"
        | (24, 32) | (16.5, 27.01) | "llama.cpp (b13595 + DFlash 2)"
        | { dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
            speculative_kind: SpeculativeDraftKind::DFlash2, min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
    QWEN38_27B_UD_Q4_K_M => "Qwen 3.8 27B (24-32 GB GPU · Vision · UD-Q4_K_M)" | "qwen38"
        | (32, 32) | (19.5, 17.49) | "llama.cpp (b13595 + libmtmd)"
        | { context_window_tokens: 32_768, supports_vision: true };
    MISTRAL_5_NEMOCHONK_DMIX_Q3 => "Mistral 5 NemoChonk-Nano 95B (48 GB GPU · DMix-Q3_K_S)"
        | "mistral-5-nemochonk" | (NEMOCHONK_DMIX_MIN_RAM_GIB, 48) | (42.5, 41.08) | "llama.cpp (b13595)"
        | { reasoning_effort_levels: EFFORT_NEMOCHONK,
            default_reasoning_effort: Some(ReasoningEffortLevel::High),
            min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD) };
}

dflash2_pairings! {
    // LiquidAI LFM3 block-16 DFlash 2 drafters (predict 15 next tokens per verify step).
    LFM3_1_7B_DFLASH2 => "lfm3-1.7b-dflash2-q4-k-m" | "LiquidAI/LFM3-1.7B-DFlash2-GGUF"
        | "d061c25fbbc1c516a1e0ff077e0195bf860d2277" | "LFM3-1.7B-DFlash2-Q4_K_M.gguf"
        | 206_208_736 | "1cc8d1243dbf03d7c3e11e29293f809db664dc3f54724a3561e2c30373569204"
        | (16, 15) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    LFM3_VL_2B_DFLASH2 => "lfm3-vl-2b-dflash2-q4-k-m" | "LiquidAI/LFM3-VL-2B-DFlash2-GGUF"
        | "029d22bdaef815fd6ec44e9a6b01521b947a1729" | "LFM3-VL-2B-DFlash2-Q4_K_M.gguf"
        | 206_208_800 | "da5ad8f9a458a5efafe19354751ce9f98f58d01cc369c49ff43a3276311a0ec4"
        | (16, 15) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    // 256-expert top-8 MoE peaks at n_max=3..4 before routed expert fanout increases verify cost.
    QWEN4_35B_UD_Q3_ID => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
        | "66d7eb473e4a26ce6331e7cf78a2551b439e341a" | "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf"
        | 240_356_608 | "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    QWEN4_35B_BASEQUANT_V1_ID => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
        | "66d7eb473e4a26ce6331e7cf78a2551b439e341a" | "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf"
        | 240_356_608 | "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    QWEN4_35B_UD_IQ2_M => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
        | "66d7eb473e4a26ce6331e7cf78a2551b439e341a" | "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf"
        | 240_356_608 | "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    QWEN4_35B_ORA_2_6BPW => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
        | "66d7eb473e4a26ce6331e7cf78a2551b439e341a" | "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf"
        | 240_356_608 | "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    QWEN4_35B_ORA_3_5BPW => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
        | "66d7eb473e4a26ce6331e7cf78a2551b439e341a" | "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf"
        | 240_356_608 | "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    QWEN4_35B_UD_Q3_ID => "qwen4-35b-a3b-dflash2" | "incoai/Qwen4-35B-A3B-DFlash2"
        | "c5a9152602aa9af9165e518f1df3aa09688217fe" | "model.safetensors"
        | 790_326_328 | "9b707b7f542bedc150929ccaa303f1d9a86214d9ea8dabdb24f09189373881a1"
        | (8, 4) | "vmlx-swift / nano" | None;
    MUSE_GLIMMER_15_Q4_XL => "muse-glimmer-1.5-30b-dflash2-q4" | "unsloth/Muse-Glimmer-1.5-30B-GGUF"
        | "ed6648bec6218743a833b54606b4ab8a6fce0d87" | "dflash-Muse-Glimmer-1.5-30B-Q4_K_M.gguf"
        | 1_883_987_232 | "06617fd223cfaaa9ced6eb06d926a63e28b91f3ddfe9601de39933203f0e4be9"
        | (8, 7) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MUSE_GLIMMER_15 => "muse-glimmer-1.5-30b-dflash2" | "meta-models/Muse-Glimmer-1.5-30B-GGUF"
        | "916bf4e6737f6e99751310a7d4c569f21da516aa" | "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"
        | 1_883_980_192 | "f60ab6dee1087d830cea161e8b9aa0190fe4e1dd857a78caa892aa2664f461d2"
        | (8, 7) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MUSE_GLIMMER_15_COMPACT => "muse-glimmer-1.5-30b-dflash2-q4-0" | "bartowski/Muse-Glimmer-1.5-30B-GGUF"
        | "3c3ccdaf7ac7a143554f67852ad2979e7ceb3733" | "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf"
        | 1_587_678_304 | "5cf6f2d53bdd1eace90a5d783cf4d597b702c6ed36b175543420a13d5a2f9935"
        | (8, 7) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    // Ora Computing benchmarked --spec-draft-n-max 4 as fastest for both 3.1bpw and 2.5bpw
    // using Meta's unmodified DFlash-2 drafter bundled in the same repo (disable drafter on 12 GB GPUs).
    MUSE_GLIMMER_15_ORA_3_1BPW => "muse-glimmer-1.5-30b-ora-dflash2" | "oracomputing/Muse-Glimmer-1.5-30B-Ora-GGUF"
        | "58f7004c2a7fec4c466aa8ea4522209f01e1b626" | "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"
        | 1_883_980_192 | "f60ab6dee1087d830cea161e8b9aa0190fe4e1dd857a78caa892aa2664f461d2"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MUSE_GLIMMER_15_ORA_2_5BPW => "muse-glimmer-1.5-30b-ora-dflash2" | "oracomputing/Muse-Glimmer-1.5-30B-Ora-GGUF"
        | "58f7004c2a7fec4c466aa8ea4522209f01e1b626" | "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"
        | 1_883_980_192 | "f60ab6dee1087d830cea161e8b9aa0190fe4e1dd857a78caa892aa2664f461d2"
        | (8, 4) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MUSE_GLIMMER_15_UNCENSORED_IQ4_XS => "muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"
        | "AtomicChat/Muse-Glimmer-1.5-30B-Uncensored-GGUF"
        | "f20fac75066605b274f66f86defa22bc4533fe5f" | "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf"
        | 1_573_620_736 | "ade49be1cfe1eb9c697431ebd0c86533529207ce19bebc8b98d1ecabe755611a"
        | (8, 7) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2 => "muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"
        | "AtomicChat/Muse-Glimmer-1.5-30B-Uncensored-GGUF"
        | "f20fac75066605b274f66f86defa22bc4533fe5f" | "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf"
        | 1_573_620_736 | "ade49be1cfe1eb9c697431ebd0c86533529207ce19bebc8b98d1ecabe755611a"
        | (8, 7) | "llama.cpp" | Some(MIN_FRONTIER_LLAMA_BUILD);
    MISTRAL_5_NEMOCHONK_MXFP4 => "nemochonk-nano-95b-dflash2" | "TensorFold/NemoChonk-Nano-95B-A7B-DFlash2"
        | "58774b4a72a121a0ed1dfdb33de1504649b11a3f" | "model.safetensors"
        | 1_843_449_008 | "7c0a4ac72bc969c3dcef2f78ad68e23997580f71423c361c5f7cb50af8c071e1"
        | (16, 6) | "vmlx-swift / nano" | None;
}

pub fn frontier_model_catalog() -> &'static [FrontierModelProfile] {
    FRONTIER_PROFILES
}

pub fn frontier_model_by_id(id: &str) -> Option<&'static FrontierModelProfile> {
    FRONTIER_PROFILES
        .iter()
        .find(|m| m.id == id || m.manifest_name == id)
}

pub fn dflash2_draft_pairings() -> &'static [DFlash2DraftPairing] {
    DFLASH2_PAIRINGS
}

pub fn dflash2_draft_for_model(model_id: &str) -> Option<&'static DFlash2DraftPairing> {
    DFLASH2_PAIRINGS
        .iter()
        .find(|p| p.target_model_id == model_id || p.draft_id == model_id)
}

pub fn dflash2_drafts_for_model(model_id: &str) -> Vec<&'static DFlash2DraftPairing> {
    DFLASH2_PAIRINGS
        .iter()
        .filter(|p| p.target_model_id == model_id)
        .collect()
}

/// Unified hardware-tier recommendation policy shared by Local Models, the Model Picker badge,
/// and thread auto-selection, aligned 1:1 with `reference/model-matrix-recommended.v1.json`.
///
/// Key invariants:
/// - `8..16 GB` offers Smart 4B (`qwen35-4b-vmlx` / `qwen35-4b`) alongside Fast 2B (`qwen35-2b-gguf`)
///   and `gemma-4-e2b-gguf`.
/// - `16..24 GB` keeps tool+vision `inkling-mini-ora-2.6bpw` as default alongside `UD-Q2_K_XL` and
///   Apple Silicon `oQ2.5e-mtp`.
/// - `24..32 GB` is a distinct coding tier pairing `inkling-mini-ora-2.6bpw` everyday with
///   `qwen4-35b-a3b-ud-iq2-m` (35B MoE coding + vision) and Apple Silicon LayerFit MLX / JANGHT4.2.
/// - `32..64 GB` uses `Muse Glimmer 1.5 30B (UD-Q4_K_XL)` for chat and `Qwen4 35B` for agents (BaseQuant from 48 GB).
/// - `64..96 GB` unlocks `Qwen 3.8 Flash Next 2L` + `NemoChonk Nano oQ3e MTP` (~50 GB MLX headroom).
/// - `96..192 GB` promotes `Mistral 5 NemoChonk-Nano 95B MXFP4` (128 GB+ adds `Flash Next 4M`).
/// - `192 GB`, `256 GB`, and `512 GB` unlock opt-in Mac Studio / workstation flagships
///   (`Inkling 2 Small`, `NemoChonk-Flash 422B Q2_K / MXFP4 / oQ4e`, `DeepSeek V4.1 Flash Lossless`)
///   while keeping everyday defaults fast and predictable.
/// - `default_agent_model_id` ALWAYS resolves to a model with `supports_tools == true`.
pub fn recommend_for_hardware_tier(
    ram_gib: u32,
    is_apple_silicon: bool,
) -> HardwareTierRecommendation {
    let (default_chat_model_id, default_agent_model_id, featured_frontier_ids, rationale): (
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static str,
    ) = match ram_gib {
        512.. => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_4M_ID
            } else {
                MISTRAL_5_NEMOCHONK_MXFP4
            },
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_4M_ID,
                    MISTRAL_5_NEMOCHONK_FLASH_MXFP4,
                    MISTRAL_5_NEMOCHONK_FLASH_OQ4E_ID,
                    DEEPSEEK_V41_FLASH_MLX_LOSSLESS_ID,
                    INKLING_2_SMALL_OQ4E_MLX_ID,
                    INKLING_2_SMALL_IQ2_XXS,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    MISTRAL_5_NEMOCHONK_FLASH_MXFP4,
                    MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
                    INKLING_2_SMALL_IQ2_XXS,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                ]
            },
            "512 GB Studio unlocks opt-in native MXFP4 NemoChonk-Flash 422B, Lossless DeepSeek \
             V4.1 Flash 1214 MLX, and Inkling 2 Small oQ4e alongside everyday NemoChonk-Nano 95B.",
        ),
        256..512 => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_4M_ID
            } else {
                MISTRAL_5_NEMOCHONK_MXFP4
            },
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_4M_ID,
                    MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
                    MISTRAL_5_NEMOCHONK_FLASH_OQ4E_ID,
                    INKLING_2_SMALL_OQ2E_MLX_ID,
                    INKLING_2_SMALL_IQ2_XXS,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
                    INKLING_2_SMALL_IQ2_XXS,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                ]
            },
            "256 GB Studio unlocks opt-in Mistral 5 NemoChonk-Flash 422B (Q2_K GGUF & oQ4e MTP \
             ~197 GiB on oMLX 0.8.8) and Inkling 2 Small alongside everyday NemoChonk-Nano 95B.",
        ),
        192..256 => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_4M_ID
            } else {
                MISTRAL_5_NEMOCHONK_MXFP4
            },
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_4M_ID,
                    INKLING_2_SMALL_IQ2_XXS,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    INKLING_2_SMALL_IQ2_XXS,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                ]
            },
            "192 GB Studio unlocks first-class opt-in Inkling 2 Small (594B MoE GGUF + vision) \
             alongside NemoChonk-Nano 95B MXFP4 and Qwen 3.8 Flash Next 4M.",
        ),
        128..192 => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_4M_ID
            } else {
                MISTRAL_5_NEMOCHONK_MXFP4
            },
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_4M_ID,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    MISTRAL_5_NEMOCHONK_UD_Q4,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                ]
            },
            "128 GB unlocks Mistral 5 NemoChonk-Nano 95B MXFP4 everyday and Qwen 3.8 Flash Next \
             4M (94.4% top-1) for flagship local coding alongside Nemotron Cascade 3 and Qwen4.",
        ),
        96..128 => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_2L_ID,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    MISTRAL_5_NEMOCHONK_UD_Q4,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                ]
            },
            "96 GB unlocks Mistral 5 NemoChonk-Nano 95B-A7B MXFP4 (1M context, vision, tools, \
             MTP) alongside Qwen 3.8 Flash Next 2L, Nemotron Cascade 3, Muse Glimmer 1.5, and Qwen4.",
        ),
        64..96 => (
            MUSE_GLIMMER_15_Q4_XL,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_2L_ID
            } else {
                QWEN4_35B_BASEQUANT_V1_ID
            },
            if is_apple_silicon {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN38_FLASH_NEXT_2L_ID,
                    MISTRAL_5_NEMOCHONK_NANO_OQ3E_ID,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    QWEN4_35B_BASEQUANT_V1_ID,
                    QWEN4_35B_UD_Q3_ID,
                    MISTRAL_5_NEMOCHONK_MXFP4,
                ]
            } else {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    QWEN4_35B_BASEQUANT_V1_ID,
                    QWEN4_35B_UD_Q3_ID,
                    MISTRAL_5_NEMOCHONK_MXFP4,
                ]
            },
            "64 GB runs Muse Glimmer 1.5 UD-Q4_K_XL and Qwen 3.8 Flash Next 2L comfortably and \
             adds NemoChonk-Nano oQ3e MTP (~50 GB MLX) with better headroom than the 60 GB GGUF.",
        ),
        32..64 => (
            MUSE_GLIMMER_15_Q4_XL,
            if ram_gib >= QWEN4_BASEQUANT_MIN_RAM_GIB {
                QWEN4_35B_BASEQUANT_V1_ID
            } else {
                QWEN4_35B_UD_Q3_ID
            },
            if is_apple_silicon {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                    NEMOTRON_CASCADE_3_Q5_0,
                    NEMOTRON_CASCADE_3_MLX_4BIT,
                    INKLING_MINI_JANGHT42_ID,
                    MUSE_GLIMMER_15,
                ]
            } else {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                    QWEN4_35B_ORA_3_5BPW,
                    QWEN38_27B_UD_Q4_K_M,
                    NEMOTRON_CASCADE_3_Q5_0,
                    MISTRAL_5_NEMOCHONK_DMIX_Q3,
                    MUSE_GLIMMER_15,
                ]
            },
            "Muse Glimmer 1.5 30B handles vision chat. Qwen4 35B uses UD-Q3 below 48 GB and \
             BaseQuant V1 from 48 GB for coding and agent threads.",
        ),
        24..32 => (
            INKLING_ORA_26_ID,
            QWEN4_35B_UD_IQ2_M,
            if is_apple_silicon {
                &[
                    INKLING_ORA_26_ID,
                    QWEN4_35B_UD_IQ2_M,
                    QWEN4_35B_LAYERFIT_MLX_ID,
                    INKLING_MINI_JANGHT42_ID,
                    NEMOTRON_CASCADE_3_MLX_4BIT,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15,
                ]
            } else {
                &[
                    INKLING_ORA_26_ID,
                    QWEN4_35B_UD_IQ2_M,
                    QWEN4_35B_ORA_2_6BPW,
                    QWEN4_35B_ORA_3_5BPW,
                    MUSE_GLIMMER_15_ORA_3_1BPW,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15,
                ]
            },
            "24 GB dedicated coding tier pairs everyday vision+tools Inkling 2 Mini Ora 2.6bpw \
             with Qwen4 35B-A3B UD-IQ2_M, LayerFit MLX 2.5-bit, JANGHT4.2, and Nemotron Cascade 3.",
        ),
        16..24 => (
            INKLING_ORA_26_ID,
            INKLING_ORA_26_ID,
            if is_apple_silicon {
                &[
                    INKLING_ORA_26_ID,
                    INKLING_MINI_UD_Q2_K_XL,
                    INKLING_MINI_OQ25E_MTP_ID,
                    MUSE_GLIMMER_15_ORA_3_1BPW,
                    MUSE_GLIMMER_15_ORA_2_5BPW,
                    MUSE_GLIMMER_15_COMPACT,
                    QWEN35_4B_VMLX_ID,
                ]
            } else {
                &[
                    INKLING_ORA_26_ID,
                    INKLING_MINI_UD_Q2_K_XL,
                    MUSE_GLIMMER_15_ORA_3_1BPW,
                    MUSE_GLIMMER_15_ORA_2_5BPW,
                    MUSE_GLIMMER_15_COMPACT,
                    QWEN35_4B_GGUF_ID,
                ]
            },
            "16-18 GB keeps tool+vision Inkling 2 Mini Ora 2.6bpw as unified default alongside \
             UD-Q2_K_XL, oQ2.5e MTP (MLX), compact Glimmer, and low-latency Qwen 3.5 4B fallback.",
        ),
        _ => {
            let featured: &'static [&'static str] = if is_apple_silicon {
                &[
                    QWEN35_4B_GGUF_ID,
                    QWEN35_4B_VMLX_ID,
                    QWEN35_2B_GGUF,
                    LFM3_1_7B_DFLASH2,
                    LFM3_VL_2B_DFLASH2,
                    GEMMA_4_E2B_GGUF,
                ]
            } else {
                &[
                    QWEN35_4B_GGUF_ID,
                    QWEN35_2B_GGUF,
                    LFM3_1_7B_DFLASH2,
                    LFM3_VL_2B_DFLASH2,
                    GEMMA_4_E2B_GGUF,
                ]
            };
            (
                QWEN35_4B_GGUF_ID,
                QWEN35_4B_GGUF_ID,
                featured,
                "8-12 GB pairs built-in Smart 4B (Qwen 3.5 4B GGUF vision+tools) with Fast 2B \
                 (Qwen 3.5 2B GGUF, 1.28 GB), LFM3 DFlash2, and Gemma 4 E2B for entry-level Macs \
                 and PCs.",
            )
        }
    };
    HardwareTierRecommendation {
        ram_gib,
        is_apple_silicon,
        default_chat_model_id,
        default_agent_model_id,
        featured_frontier_ids,
        rationale,
    }
}

/// Single authoritative host-runnability check shared by Local Models catalog filtering and
/// hardware recommendations.
///
/// Hides Apple-Silicon-only MLX / vMLX / oMLX entries on Windows, Linux, and Intel macOS until a
/// qualified GGUF variant exists.
pub fn is_model_runnable_on_host(id: &str, engine: &str, is_apple_silicon: bool) -> bool {
    if is_apple_silicon {
        return true;
    }
    if frontier_model_by_id(id).is_some_and(|p| p.apple_silicon_only) {
        return false;
    }
    let lower_id = id.to_ascii_lowercase();
    if matches!(
        lower_id.as_str(),
        "qwen35-4b-vmlx" | "qwen38-27b" | "qwen38-27b-vmlx"
    ) || lower_id.ends_with("-mlx")
        || lower_id.ends_with("-vmlx")
        || lower_id.contains("-mlx-")
        || lower_id.contains("jang")
        || lower_id.contains("-oq")
        || lower_id.contains("layerfit")
    {
        return false;
    }
    let lower_engine = engine.to_ascii_lowercase();
    let mlx_only_engine = (lower_engine.contains("vmlx") || lower_engine.contains("mlx"))
        && !lower_engine.contains("llama.cpp")
        && !lower_engine.contains("gguf");
    !mlx_only_engine
}

/// Single authoritative priority list for selecting the default `recommended_for_host` catalog
/// model, derived directly from [`recommend_for_hardware_tier`] so the model matrix, hardware
/// policy, and GPUI model picker badge agree 1:1 across every RAM tier (`8 GB`..`512 GB`).
pub fn catalog_recommendation_priority(ram_gib: u32, is_apple_silicon: bool) -> Vec<&'static str> {
    let tier = recommend_for_hardware_tier(ram_gib, is_apple_silicon);
    let mut order = Vec::with_capacity(12);
    let mut push_unique = |id: &'static str| {
        if !order.contains(&id)
            && is_model_runnable_on_host(id, "", is_apple_silicon)
            && frontier_model_by_id(id).is_none_or(|p| {
                (!p.apple_silicon_only || is_apple_silicon) && p.min_ram_gib <= ram_gib
            })
        {
            order.push(id);
        }
    };
    push_unique(tier.default_chat_model_id);
    push_unique(tier.default_agent_model_id);
    for &id in tier.featured_frontier_ids {
        push_unique(id);
    }
    if ram_gib >= QWEN4_BASEQUANT_MIN_RAM_GIB {
        push_unique(QWEN4_35B_BASEQUANT_V1_ID);
    }
    if ram_gib >= 32 {
        push_unique(QWEN4_35B_UD_Q3_ID);
    }
    if ram_gib >= 24 {
        push_unique(QWEN4_35B_UD_IQ2_M);
    }
    if ram_gib >= 16 {
        push_unique(INKLING_ORA_26_ID);
    }
    push_unique(QWEN35_4B_GGUF_ID);
    if is_apple_silicon {
        push_unique(QWEN35_4B_VMLX_ID);
    }
    push_unique(QWEN35_2B_GGUF);
    push_unique("qwen3-4b");
    order
}

/// Returns whether `model_id` supports structured tool calling (e.g., for Nanocode) on a
/// `llama.cpp` build (`None` assumes Cloak's bundled [`PINNED_LLAMA_BUILD`] `b13595`).
///
/// Muse Glimmer 1.5 30B requires `>= b13580` (PR `#35283` unified Muse parser + hardened coding
/// template, satisfied by bundled `b13595`).
pub fn supports_tool_calling(model_id: &str, llama_build: Option<u32>) -> bool {
    let Some(profile) = frontier_model_by_id(model_id) else {
        return true;
    };
    if !profile.supports_tools {
        return false;
    }
    if profile.family == "muse-glimmer-1.5" {
        return llama_build.unwrap_or(PINNED_LLAMA_BUILD) >= MIN_MUSE_TOOL_CALL_LLAMA_BUILD;
    }
    true
}

/// Resolves the best tool-capable model for Agent / Nanocode threads on `llama_build` (`None`
/// assumes Cloak's bundled `b13595`), guaranteeing that models lacking tool support on the
/// active runtime build are never auto-selected.
pub fn select_agent_safe_model_for_build(
    preferred_candidates: &[&str],
    ram_gib: u32,
    is_apple_silicon: bool,
    llama_build: Option<u32>,
) -> Option<&'static FrontierModelProfile> {
    for &id in preferred_candidates {
        if let Some(profile) = frontier_model_by_id(id)
            && supports_tool_calling(profile.id, llama_build)
            && profile.min_ram_gib <= ram_gib
            && (!profile.apple_silicon_only || is_apple_silicon)
        {
            return Some(profile);
        }
    }
    let tier = recommend_for_hardware_tier(ram_gib, is_apple_silicon);
    frontier_model_by_id(tier.default_agent_model_id)
        .filter(|p| supports_tool_calling(p.id, llama_build))
}

/// Resolves the best tool-capable model for Agent / Nanocode threads on Cloak's bundled `b13595`.
pub fn select_agent_safe_model(
    preferred_candidates: &[&str],
    ram_gib: u32,
    is_apple_silicon: bool,
) -> Option<&'static FrontierModelProfile> {
    select_agent_safe_model_for_build(preferred_candidates, ram_gib, is_apple_silicon, None)
}

/// Resolves Contract 5 single-precedence speculative capability for a frontier model profile,
/// respecting external native speculation, parity launch-cache rollback, and `vocab_fingerprint`.
pub fn resolve_frontier_speculative_capability(
    profile: &FrontierModelProfile,
    native_speculation_active: bool,
    native_prefix_cache: bool,
    vocab_fingerprint: Option<u64>,
    has_draft_installed: bool,
    allow_ngram_self_draft: bool,
    parity_rolled_back: bool,
) -> SpeculativeCapability {
    let preferred = match profile.speculative_kind {
        SpeculativeDraftKind::DFlash2 if has_draft_installed => SpeculativeMode::DFlash,
        SpeculativeDraftKind::NativeMtp | SpeculativeDraftKind::DSpark if has_draft_installed => {
            SpeculativeMode::Mtp
        }
        _ => SpeculativeMode::None,
    };
    SpeculativeCapability::resolve_precedence(SpeculativePrecedenceInput {
        native_speculation_active,
        native_prefix_cache,
        vocab_fingerprint,
        preferred_local: preferred,
        has_external_draft: false,
        allow_ngram_self_draft,
        parity_rolled_back,
    })
}

/// Estimates combined unified RAM footprint (GiB) across a frontier model, optional DFlash 2
/// draft weights, and companion workloads (e.g., Nanocode Linux guest or local ASR/OCR) for
/// `MemoryGovernor` admission budgeting.
pub fn estimated_unified_memory_gib(
    profile: &FrontierModelProfile,
    include_dflash2_draft: bool,
    companion_workload_gib: f64,
) -> f64 {
    let draft_gib = if include_dflash2_draft {
        dflash2_draft_for_model(profile.id).map_or(0.0, |p| (p.size_bytes as f64) / 1_073_741_824.0)
    } else {
        0.0
    };
    let companion = if companion_workload_gib.is_finite() && companion_workload_gib > 0.0 {
        companion_workload_gib
    } else {
        0.0
    };
    profile.working_memory_gib + draft_gib + companion
}

/// Physical KV-cache tensor layout for external `vLLM` v1 paged-attention planning (`vllm#76050`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum VllmKvCacheLayout {
    /// Layer- and block-compact (`LBNHC`) — eligible for padded attention block scaling.
    Lbnhc,
    /// Layer- and block-compact (`LBHNC`) — eligible for padded attention block scaling.
    Lbhnc,
    /// Non-compact layouts (`BLNHC`, etc.) — must fall back to `ratio = 1`.
    Other,
}

impl VllmKvCacheLayout {
    pub const fn is_layer_and_block_compact(self) -> bool {
        matches!(self, Self::Lbnhc | Self::Lbhnc)
    }
}

/// Alignment constraint on physical block strides (`vllm#76050` `MultipleOf` vs fixed integer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockStrideAlignment {
    MultipleOf(u64),
    Fixed(u64),
}

/// Input parameters matching `vllm/v1/core/kv_cache_planning.py::_largest_padded_block_scale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaddedAttentionPageInput {
    pub block_size: u64,
    pub unpadded_page_size_bytes: u64,
    pub max_page_size_bytes: u64,
    pub dtype_size_bytes: u64,
    pub block_stride_alignment: BlockStrideAlignment,
    pub layout: VllmKvCacheLayout,
    pub tokens_per_state: u64,
    pub has_layer_views: bool,
    pub circular_or_sink_manager: bool,
    pub kv_transfer_enabled: bool,
    pub kv_offloading_enabled: bool,
    pub prefix_match_unit_set: bool,
    pub prefix_cache_retention_interval: u64,
    pub lcm_cap: Option<u64>,
    pub dcp_world_size: u64,
    pub dcp_sharded: bool,
}

/// Resolved padded attention page scaling plan (`vllm#76050`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaddedAttentionPagePlan {
    pub scale_ratio: u64,
    pub scaled_block_size: u64,
    pub padded_page_size_bytes: u64,
    pub baseline_bytes_per_token: f64,
    pub scaled_bytes_per_token: f64,
    pub baseline_padding_waste_ratio: f64,
    pub scaled_padding_waste_ratio: f64,
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

const fn lcm_u64(a: u64, b: u64) -> u64 {
    if a == 0 || b == 0 {
        0
    } else {
        (a / gcd_u64(a, b)).saturating_mul(b)
    }
}

/// Faithful Rust port of `vllm#76050` (`_largest_padded_block_scale`): returns the largest
/// power-of-2 `block_size` multiplier fitting in `max_page_size_bytes` while preserving dtype,
/// stride alignment, compact layout, and prefix-cache LCM invariants.
pub fn largest_padded_block_scale(input: &PaddedAttentionPageInput) -> u64 {
    let eligible = input.layout.is_layer_and_block_compact()
        && !input.kv_transfer_enabled
        && !input.kv_offloading_enabled
        && !input.prefix_match_unit_set
        && input.prefix_cache_retention_interval == 0
        && input.tokens_per_state == 1
        && input.has_layer_views
        && !input.circular_or_sink_manager
        && input.block_size > 0
        && input.unpadded_page_size_bytes > 0
        && input.dtype_size_bytes > 0
        && input.max_page_size_bytes >= input.unpadded_page_size_bytes;
    if !eligible {
        return 1;
    }
    let max_ratio = input.max_page_size_bytes / input.unpadded_page_size_bytes;
    if max_ratio < 2 {
        return 1;
    }
    let eff_scale = if input.dcp_sharded {
        input.dcp_world_size.max(1)
    } else {
        1
    };
    let (sub_page_align, stride_align) = match input.block_stride_alignment {
        BlockStrideAlignment::Fixed(a) if a > 0 => (lcm_u64(a, input.dtype_size_bytes), a),
        BlockStrideAlignment::MultipleOf(a) if a > 0 => (input.dtype_size_bytes, a),
        _ => (input.dtype_size_bytes, 1),
    };
    let mut ratio = 1u64 << (63 - max_ratio.leading_zeros());
    while ratio > 1 {
        let Some(new_block_size) = input.block_size.checked_mul(ratio) else {
            ratio >>= 1;
            continue;
        };
        let eff_block = new_block_size.saturating_mul(eff_scale);
        let lcm_ok = input
            .lcm_cap
            .is_none_or(|cap| cap > 0 && eff_block > 0 && cap.is_multiple_of(eff_block));
        let sub_align_div = new_block_size.saturating_mul(sub_page_align);
        let sub_align_ok =
            sub_align_div > 0 && input.max_page_size_bytes.is_multiple_of(sub_align_div);
        let stride_ok = stride_align > 0 && input.max_page_size_bytes.is_multiple_of(stride_align);
        if lcm_ok && sub_align_ok && stride_ok {
            return ratio;
        }
        ratio >>= 1;
    }
    1
}

/// Computes the scaled block size and per-token KV-cache savings for a non-divisible padded
/// attention layer unified against a larger drafter page (e.g., `Muse-Glimmer-1.5-30B-NVFP4`
/// 18 KiB full-attention pages paired with 128 KiB FP8 DFlash-2 drafter pages).
pub fn plan_padded_attention_page_scaling(
    input: &PaddedAttentionPageInput,
) -> PaddedAttentionPagePlan {
    let ratio = largest_padded_block_scale(input);
    let base_block = input.block_size.max(1);
    let scaled_block = base_block.saturating_mul(ratio);
    let page = input
        .max_page_size_bytes
        .max(input.unpadded_page_size_bytes) as f64;
    let unpadded = input.unpadded_page_size_bytes as f64;
    let scaled_used = (unpadded * (ratio as f64)).min(page);
    PaddedAttentionPagePlan {
        scale_ratio: ratio,
        scaled_block_size: scaled_block,
        padded_page_size_bytes: input.max_page_size_bytes,
        baseline_bytes_per_token: page / (base_block as f64),
        scaled_bytes_per_token: page / (scaled_block as f64),
        baseline_padding_waste_ratio: if page > 0.0 {
            ((page - unpadded) / page).clamp(0.0, 1.0)
        } else {
            0.0
        },
        scaled_padding_waste_ratio: if page > 0.0 {
            ((page - scaled_used) / page).clamp(0.0, 1.0)
        } else {
            0.0
        },
    }
}

/// Builds a `vllm serve` command configured for `vllm#76050` padded-block-scaling compatibility
/// (`--kv-cache-layout LBNHC --enable-prefix-caching`, plus `--kv-cache-dtype nvfp4_swa_fp8` on
/// hybrid NVFP4 + DFlash-2 checkpoints such as `Muse-Glimmer-1.5-30B-NVFP4`).
pub fn build_vllm_serve_command(model_id: &str, tp_size: u32, nvfp4_swa_fp8: bool) -> String {
    let mut cmd = format!(
        "vllm serve {model_id} --host 127.0.0.1 --port 8000 --tensor-parallel-size {} \
         --enable-prefix-caching",
        tp_size.max(1)
    );
    if nvfp4_swa_fp8 {
        cmd.push_str(" --kv-cache-dtype nvfp4_swa_fp8 --kv-cache-layout LBNHC");
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::models::load_curated_catalog;

    #[test]
    fn sixteen_to_thirty_one_gb_keeps_inkling_chat_and_uses_qwen_for_coding_at_twenty_four() {
        for ram in [16, 20, 24, 31] {
            for mac in [true, false] {
                let rec = recommend_for_hardware_tier(ram, mac);
                assert_eq!(rec.default_chat_model_id, INKLING_ORA_26_ID);
                let coding = if ram >= QWEN4_IQ2_MIN_RAM_GIB {
                    QWEN4_35B_UD_IQ2_M
                } else {
                    INKLING_ORA_26_ID
                };
                assert_eq!(rec.default_agent_model_id, coding);
                let pick = frontier_model_by_id(rec.default_chat_model_id).unwrap();
                assert!(pick.supports_tools && pick.supports_vision);
            }
        }
    }

    #[test]
    fn thirty_two_gb_and_above_recommendations_respect_tiers_and_tool_safety() {
        for ram in [8, 12, 16, 24, 32, 48, 64, 96, 128] {
            for mac in [true, false] {
                let rec = recommend_for_hardware_tier(ram, mac);
                let agent = frontier_model_by_id(rec.default_agent_model_id).unwrap();
                assert!(
                    agent.supports_tools,
                    "agent pick {} for {} GB (mac={}) must support tools",
                    agent.id, ram, mac
                );
                assert!(
                    agent.min_ram_gib <= ram,
                    "agent pick {} requires {} GB > {} GB",
                    agent.id,
                    agent.min_ram_gib,
                    ram
                );
            }
        }
        let rec32 = recommend_for_hardware_tier(32, true);
        assert_eq!(rec32.default_chat_model_id, MUSE_GLIMMER_15_Q4_XL);
        assert_eq!(rec32.default_agent_model_id, QWEN4_35B_UD_Q3_ID);

        let rec64_mac = recommend_for_hardware_tier(64, true);
        assert_eq!(rec64_mac.default_chat_model_id, MUSE_GLIMMER_15_Q4_XL);
        assert_eq!(rec64_mac.default_agent_model_id, QWEN38_FLASH_NEXT_2L_ID);
        assert!(
            rec64_mac
                .featured_frontier_ids
                .contains(&MISTRAL_5_NEMOCHONK_MXFP4)
        );

        let rec96 = recommend_for_hardware_tier(96, true);
        assert_eq!(rec96.default_chat_model_id, MISTRAL_5_NEMOCHONK_MXFP4);
        assert_eq!(rec96.default_agent_model_id, MISTRAL_5_NEMOCHONK_MXFP4);
    }

    #[test]
    fn agent_safe_selector_rejects_non_tool_models_and_falls_back_cleanly() {
        let older_build = Some(MIN_MUSE_TOOL_CALL_LLAMA_BUILD - 1);
        let picked = select_agent_safe_model_for_build(
            &[MUSE_GLIMMER_15_Q4_XL, MUSE_GLIMMER_15_COMPACT],
            32,
            true,
            older_build,
        )
        .expect("agent fallback");
        assert!(picked.supports_tools);
        assert_eq!(picked.id, QWEN4_35B_UD_Q3_ID);

        let picked16 =
            select_agent_safe_model_for_build(&[MUSE_GLIMMER_15_COMPACT], 16, false, older_build)
                .expect("16 GB agent fallback");
        assert!(picked16.supports_tools);
        assert_eq!(picked16.id, INKLING_ORA_26_ID);
    }

    #[test]
    fn frontier_context_reasoning_and_dflash2_hashes_match_curated_manifest() {
        let curated = load_curated_catalog(None).expect("curated catalog");
        for id in [
            MUSE_GLIMMER_15_Q4_XL,
            MUSE_GLIMMER_15,
            MISTRAL_5_NEMOCHONK_MXFP4,
            MISTRAL_5_NEMOCHONK_UD_Q4,
            QWEN4_35B_UD_Q3_ID,
        ] {
            let profile = frontier_model_by_id(id).expect(id);
            assert_eq!(profile.context_window_tokens, CONTEXT_WINDOW_1M_TOKENS);
            assert!(profile.supports_vision && profile.supports_reasoning_effort);
            assert!(!profile.reasoning_effort_levels.is_empty());
            assert_eq!(profile.min_engine_build, Some(MIN_FRONTIER_LLAMA_BUILD));
            assert!(
                curated.iter().any(|c| c.id == id),
                "{id} missing from cloak-core curated catalog"
            );
        }

        // Cross-check every GGUF DFlash 2 pairing SHA-256 against the embedded curated manifest.
        for pairing in dflash2_draft_pairings() {
            assert_eq!(pairing.sha256.len(), 64, "{}", pairing.draft_id);
            assert_eq!(pairing.revision.len(), 40, "{}", pairing.draft_id);
            assert!(pairing.size_bytes > 0);
            if pairing.runtime_engine == "llama.cpp" {
                let spec = curated
                    .iter()
                    .find(|c| c.id == pairing.target_model_id)
                    .expect(pairing.target_model_id);
                let drafter = spec
                    .drafters
                    .iter()
                    .find(|d| d.id == pairing.draft_id)
                    .expect(pairing.draft_id);
                assert_eq!(drafter.sha256, pairing.sha256);
                assert_eq!(drafter.size, pairing.size_bytes);
                assert_eq!(drafter.spec_type.as_deref(), Some(pairing.spec_type));
            }
        }
        assert_eq!(dflash2_drafts_for_model(QWEN4_35B_UD_Q3_ID).len(), 2);
        assert_eq!(
            dflash2_draft_for_model(MUSE_GLIMMER_15_Q4_XL)
                .unwrap()
                .recommended_draft_n_max,
            7
        );

        // Contract 5: single mutually-exclusive speculative precedence + unified RAM accounting.
        let glimmer = frontier_model_by_id(MUSE_GLIMMER_15_Q4_XL).unwrap();
        let cap_native = resolve_frontier_speculative_capability(
            glimmer,
            true,
            true,
            Some(0xfeed_face),
            true,
            true,
            false,
        );
        assert_eq!(cap_native.strategy, SpeculativeMode::NativeServer);
        assert!(cap_native.native_speculation_active && cap_native.native_prefix_cache);
        let cap_dflash = resolve_frontier_speculative_capability(
            glimmer,
            false,
            false,
            Some(0xfeed_face),
            true,
            true,
            false,
        );
        assert_eq!(cap_dflash.strategy, SpeculativeMode::DFlash);
        let cap_rb = resolve_frontier_speculative_capability(
            glimmer,
            false,
            false,
            Some(0xfeed_face),
            true,
            true,
            true,
        );
        assert_eq!(cap_rb.strategy, SpeculativeMode::None);
        let mem = estimated_unified_memory_gib(glimmer, true, 4.0);
        assert!(mem > 25.0 && mem < 27.0);
        assert_eq!(
            estimated_unified_memory_gib(glimmer, false, f64::NAN),
            glimmer.working_memory_gib
        );
    }
}
