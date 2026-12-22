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
    GLIMMER_Q4_MIN_RAM_GIB, MIN_FRONTIER_LLAMA_BUILD, MISTRAL_5_NEMOCHONK_MXFP4,
    MISTRAL_5_NEMOCHONK_UD_Q4, MUSE_GLIMMER_15, MUSE_GLIMMER_15_COMPACT, MUSE_GLIMMER_15_Q4_XL,
    MUSE_GLIMMER_15_UNCENSORED_IQ4_XS, MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2, NEMOCHONK_MIN_RAM_GIB,
    NEMOTRON_CASCADE_3_IQ4_NL, NEMOTRON_CASCADE_3_MIN_RAM_GIB, NEMOTRON_CASCADE_3_MLX_4BIT,
    NEMOTRON_CASCADE_3_Q5_0, NEMOTRON_CASCADE_3_Q5_0_XL, NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB,
    NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB,
};
use serde::{Deserialize, Serialize};

pub const CONTEXT_WINDOW_1M_TOKENS: u32 = 1_048_576;
/// Minimum `llama.cpp` build carrying PR `#35283` (`common/parsers/muse.cpp` token-aware Muse
/// parser) required for Muse Glimmer 1.5 30B structured tool calling in Nanocode.
pub const MIN_MUSE_TOOL_CALL_LLAMA_BUILD: u32 = 13_580;
/// Unified pinned `llama.cpp` release build (`b13595`, commit `3f463db4`).
pub const PINNED_LLAMA_BUILD: u32 = 13_595;
pub const INKLING_ORA_26_ID: &str = "inkling-mini-ora-2.6bpw";
pub const QWEN4_35B_UD_Q3_ID: &str = "qwen4-35b-a3b-ud-q3";
pub const QWEN35_4B_VMLX_ID: &str = "qwen35-4b-vmlx";
pub const QWEN35_4B_GGUF_ID: &str = "qwen35-4b";
pub const QWEN38_FLASH_NEXT_2L_ID: &str = "qwen38-flash-next-jang2l";
pub const QWEN38_FLASH_NEXT_4M_ID: &str = "qwen38-flash-next-jang4m";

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
}

dflash2_pairings! {
    // 256-expert top-8 MoE peaks at n_max=3..4 before routed expert fanout increases verify cost.
    QWEN4_35B_UD_Q3_ID => "qwen4-35b-a3b-dflash2-gguf" | "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF"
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

/// Hardware-tier recommendation policy used by Local Models and thread auto-selection.
///
/// Key invariants:
/// - `16..32 GB` keeps tool+vision `inkling-mini-ora-2.6bpw` as default (never displaced by
///   compact text-only `muse-glimmer-1.5-30b-iq2-xxs`).
/// - `Muse Glimmer 1.5 30B (UD-Q4_K_XL)` is scoped cleanly to `>= 32 GB`.
/// - `Mistral 5 NemoChonk-Nano-95B-A7B` unlocks at `>= 64 GB` (opt-in) and promotes to primary
///   workstation frontier at `>= 96 GB`.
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
        96.. => (
            MISTRAL_5_NEMOCHONK_MXFP4,
            MISTRAL_5_NEMOCHONK_MXFP4,
            if is_apple_silicon {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                    QWEN38_FLASH_NEXT_4M_ID,
                ]
            } else {
                &[
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    MISTRAL_5_NEMOCHONK_UD_Q4,
                    MUSE_GLIMMER_15_Q4_XL,
                    QWEN4_35B_UD_Q3_ID,
                ]
            },
            "96 GB+ unlocks Mistral 5 NemoChonk-Nano 95B-A7B MXFP4 (1M context, vision, tools, \
             MTP) alongside Nemotron Cascade 3 30B-A3B Q5_0_XL, Muse Glimmer 1.5, and Qwen4.",
        ),
        64..96 => (
            MUSE_GLIMMER_15_Q4_XL,
            if is_apple_silicon {
                QWEN38_FLASH_NEXT_2L_ID
            } else {
                QWEN4_35B_UD_Q3_ID
            },
            if is_apple_silicon {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    QWEN4_35B_UD_Q3_ID,
                    MISTRAL_5_NEMOCHONK_MXFP4,
                    QWEN38_FLASH_NEXT_2L_ID,
                ]
            } else {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    NEMOTRON_CASCADE_3_Q5_0_XL,
                    QWEN4_35B_UD_Q3_ID,
                    MISTRAL_5_NEMOCHONK_MXFP4,
                ]
            },
            "64 GB runs Muse Glimmer 1.5 UD-Q4_K_XL, Nemotron Cascade 3 30B-A3B Q5_0_XL \
             (85.3 TB2.1), and Qwen4-35B comfortably and unlocks opt-in Mistral 5 NemoChonk-Nano 95B MXFP4.",
        ),
        32..64 => (
            MUSE_GLIMMER_15_Q4_XL,
            QWEN4_35B_UD_Q3_ID,
            if is_apple_silicon {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    NEMOTRON_CASCADE_3_Q5_0,
                    NEMOTRON_CASCADE_3_MLX_4BIT,
                    QWEN4_35B_UD_Q3_ID,
                    MUSE_GLIMMER_15,
                ]
            } else {
                &[
                    MUSE_GLIMMER_15_Q4_XL,
                    NEMOTRON_CASCADE_3_Q5_0,
                    QWEN4_35B_UD_Q3_ID,
                    MUSE_GLIMMER_15,
                ]
            },
            "32-48 GB recommends Muse Glimmer 1.5 30B (UD-Q4_K_XL) for vision chat and features \
             Nemotron Cascade 3 30B-A3B (85.3 TB2.1, 3B active, 1M) alongside Qwen4 35B for coding and tool-calling threads.",
        ),
        16..32 => (
            INKLING_ORA_26_ID,
            INKLING_ORA_26_ID,
            match (ram_gib >= 24, is_apple_silicon) {
                (true, true) => &[
                    INKLING_ORA_26_ID,
                    NEMOTRON_CASCADE_3_MLX_4BIT,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15_COMPACT,
                ],
                (true, false) => &[
                    INKLING_ORA_26_ID,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15_COMPACT,
                ],
                (false, _) => &[INKLING_ORA_26_ID, MUSE_GLIMMER_15_COMPACT],
            },
            "16-24 GB preserves tool+vision Inkling 2 Mini Ora 2.6bpw as default; \
             24 GB systems also unlock Nemotron Cascade 3 30B-A3B (IQ4_NL / MLX).",
        ),
        _ => {
            let featured: &'static [&'static str] = if is_apple_silicon {
                &[QWEN35_4B_GGUF_ID, QWEN35_4B_VMLX_ID]
            } else {
                &[QWEN35_4B_GGUF_ID]
            };
            (
                QWEN35_4B_GGUF_ID,
                QWEN35_4B_GGUF_ID,
                featured,
                "Under 16 GB uses compact tool+vision Qwen 3.5 4B (GGUF) for built-in llama.cpp \
                 support and memory headroom.",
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
/// Hides Apple-Silicon-only MLX / vMLX entries (including `qwen35-4b-vmlx`, `qwen38-27b-vmlx`,
/// `qwen38-27b`, `qwen38-flash-next-*`, `nemotron-cascade-3-30b-mlx-4bit`, and MLX abliterated
/// checkpoints) on Windows, Linux, and Intel macOS until a qualified GGUF variant exists.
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
/// model, derived directly from [`recommend_for_hardware_tier`] so UI catalog badges and service
/// thread selection never disagree.
///
/// Prefers non-opt-in (`min_ram_gib < 64`), tool-capable, host-runnable models from the active
/// tier before falling back to lower tiers.
pub fn catalog_recommendation_priority(ram_gib: u32, is_apple_silicon: bool) -> Vec<&'static str> {
    let tier = recommend_for_hardware_tier(ram_gib, is_apple_silicon);
    let mut order = Vec::with_capacity(8);
    let mut push_unique = |id: &'static str| {
        if !order.contains(&id)
            && is_model_runnable_on_host(id, "", is_apple_silicon)
            && frontier_model_by_id(id).is_none_or(|p| !p.apple_silicon_only || is_apple_silicon)
        {
            order.push(id);
        }
    };
    let is_everyday_default = |id: &str| {
        frontier_model_by_id(id).is_some_and(|p| {
            p.supports_tools && p.supports_vision && p.min_ram_gib < 64 && p.min_ram_gib <= ram_gib
        })
    };
    if is_everyday_default(tier.default_agent_model_id) {
        push_unique(tier.default_agent_model_id);
    }
    if ram_gib >= 32 {
        push_unique(QWEN4_35B_UD_Q3_ID);
    }
    for &id in tier.featured_frontier_ids {
        if is_everyday_default(id) {
            push_unique(id);
        }
    }
    if ram_gib >= 16 {
        push_unique(INKLING_ORA_26_ID);
    }
    push_unique(QWEN35_4B_GGUF_ID);
    if is_apple_silicon {
        push_unique(QWEN35_4B_VMLX_ID);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::models::load_curated_catalog;

    #[test]
    fn sixteen_to_twenty_four_gb_keeps_inkling_default_over_compact_glimmer() {
        for ram in [16, 20, 24, 31] {
            for mac in [true, false] {
                let rec = recommend_for_hardware_tier(ram, mac);
                assert_eq!(rec.default_chat_model_id, INKLING_ORA_26_ID);
                assert_eq!(rec.default_agent_model_id, INKLING_ORA_26_ID);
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
        let picked =
            select_agent_safe_model(&[MUSE_GLIMMER_15_Q4_XL, MUSE_GLIMMER_15_COMPACT], 32, true)
                .expect("agent fallback");
        assert!(picked.supports_tools);
        assert_eq!(picked.id, QWEN4_35B_UD_Q3_ID);

        let picked16 = select_agent_safe_model(&[MUSE_GLIMMER_15_COMPACT], 16, false)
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
