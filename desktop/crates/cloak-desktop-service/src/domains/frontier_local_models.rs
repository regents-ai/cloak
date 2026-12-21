//! Frontier local model profiles, hardware-tier recommendation rules, and DFlash 2
//! speculative-draft pairings for `Muse Glimmer 1.5 30B`, `Mistral 5 NemoChonk-Nano-95B-A7B`,
//! and `Qwen4 35B-A3B` on unified `llama.cpp b13468`, `vmlx-worker`, and `nano-worker`.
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

const FRONTIER_PROFILES: &[FrontierModelProfile] = &[
    FrontierModelProfile {
        id: MUSE_GLIMMER_15_Q4_XL,
        manifest_name: MUSE_GLIMMER_15_Q4_XL,
        display_name: "Muse Glimmer 1.5 30B (1M Context · Vision · DFlash 2)",
        family: "muse-glimmer-1.5",
        min_ram_gib: GLIMMER_Q4_MIN_RAM_GIB,
        recommended_ram_gib: 32,
        working_memory_gib: 20.5,
        download_gb: 17.35,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        // Kept false until Cloak's local tool-call harness verifies Muse recipient tool rounds.
        supports_tools: false,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_GLIMMER,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2-q4"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + libmtmd + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MUSE_GLIMMER_15,
        manifest_name: MUSE_GLIMMER_15,
        display_name: "Muse Glimmer 1.5 30B (Meta INT4 · Vision · DFlash 2)",
        family: "muse-glimmer-1.5",
        min_ram_gib: 24,
        recommended_ram_gib: 32,
        working_memory_gib: 19.5,
        download_gb: 17.35,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: false,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_GLIMMER,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + libmtmd + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MUSE_GLIMMER_15_COMPACT,
        manifest_name: MUSE_GLIMMER_15_COMPACT,
        display_name: "Muse Glimmer 1.5 30B Compact (Text · IQ2_XXS)",
        family: "muse-glimmer-1.5",
        min_ram_gib: 16,
        recommended_ram_gib: 16,
        working_memory_gib: 12.0,
        download_gb: 8.92,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 16_384,
        supports_tools: false,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_GLIMMER,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: Some("muse-glimmer-1.5-30b-dflash2-q4-0"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
        manifest_name: MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
        display_name: "Muse Glimmer 1.5 30B Uncensored (IQ4_XS · DFlash 2)",
        family: "muse-glimmer-1.5",
        min_ram_gib: 24,
        recommended_ram_gib: 24,
        working_memory_gib: 18.0,
        download_gb: 15.22,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: false,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_GLIMMER,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: Some("muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
        manifest_name: MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
        display_name: "Muse Glimmer 1.5 30B Uncensored Compact (16 GB · Text-Only · RCO IQ2_XXS_RL)",
        family: "muse-glimmer-1.5",
        min_ram_gib: 16,
        recommended_ram_gib: 16,
        working_memory_gib: 12.5,
        download_gb: 9.80,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 16_384,
        supports_tools: false,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_GLIMMER,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: Some("muse-glimmer-1.5-30b-uncensored-dflash2-q4-0"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MISTRAL_5_NEMOCHONK_MXFP4,
        manifest_name: MISTRAL_5_NEMOCHONK_MXFP4,
        display_name: "Mistral 5 NemoChonk-Nano 95B-A7B (MXFP4 · Vision · 1M)",
        family: "mistral-5-nemochonk",
        min_ram_gib: NEMOCHONK_MIN_RAM_GIB,
        recommended_ram_gib: 96,
        working_memory_gib: 60.0,
        download_gb: 55.21,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_NEMOCHONK,
        default_reasoning_effort: Some(ReasoningEffortLevel::High),
        dflash2_draft_id: Some("nemochonk-nano-95b-dflash2"),
        speculative_kind: SpeculativeDraftKind::NativeMtp,
        engine_label: "llama.cpp (b13468 + libmtmd + MTP)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: MISTRAL_5_NEMOCHONK_UD_Q4,
        manifest_name: MISTRAL_5_NEMOCHONK_UD_Q4,
        display_name: "Mistral 5 NemoChonk-Nano 95B-A7B (Unsloth UD-Q4_K_XL · Vision)",
        family: "mistral-5-nemochonk",
        min_ram_gib: NEMOCHONK_MIN_RAM_GIB,
        recommended_ram_gib: 96,
        working_memory_gib: 61.5,
        download_gb: 56.72,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_NEMOCHONK,
        default_reasoning_effort: Some(ReasoningEffortLevel::High),
        dflash2_draft_id: Some("nemochonk-nano-95b-dflash2"),
        speculative_kind: SpeculativeDraftKind::NativeMtp,
        engine_label: "llama.cpp (b13468 + libmtmd + MTP)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: NEMOTRON_CASCADE_3_Q5_0,
        manifest_name: NEMOTRON_CASCADE_3_Q5_0,
        display_name: "Nemotron Cascade 3 30B-A3B (Coding · Q5_0 · 1M)",
        family: "nemotron-cascade-3",
        min_ram_gib: NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB,
        recommended_ram_gib: 32,
        working_memory_gib: 23.5,
        download_gb: 21.82,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "llama.cpp (b13468 · nemotron_h_moe)",
        min_engine_build: Some(12_858),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: NEMOTRON_CASCADE_3_IQ4_NL,
        manifest_name: NEMOTRON_CASCADE_3_IQ4_NL,
        display_name: "Nemotron Cascade 3 30B-A3B (24 GB · IQ4_NL · 1M)",
        family: "nemotron-cascade-3",
        min_ram_gib: NEMOTRON_CASCADE_3_MIN_RAM_GIB,
        recommended_ram_gib: 24,
        working_memory_gib: 20.5,
        download_gb: 18.53,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "llama.cpp (b13468 · nemotron_h_moe)",
        min_engine_build: Some(12_858),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: NEMOTRON_CASCADE_3_Q5_0_XL,
        manifest_name: NEMOTRON_CASCADE_3_Q5_0_XL,
        display_name: "Nemotron Cascade 3 30B-A3B (Max Fidelity · Q5_0_XL · 1M)",
        family: "nemotron-cascade-3",
        min_ram_gib: NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB,
        recommended_ram_gib: 48,
        working_memory_gib: 27.0,
        download_gb: 24.41,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::High),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "llama.cpp (b13468 · nemotron_h_moe)",
        min_engine_build: Some(12_858),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: NEMOTRON_CASCADE_3_MLX_4BIT,
        manifest_name: NEMOTRON_CASCADE_3_MLX_4BIT,
        display_name: "Nemotron Cascade 3 30B-A3B (Apple Silicon · MLX 4-bit)",
        family: "nemotron-cascade-3",
        min_ram_gib: NEMOTRON_CASCADE_3_MIN_RAM_GIB,
        recommended_ram_gib: 24,
        working_memory_gib: 18.5,
        download_gb: 17.79,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: false,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "vmlx-swift (nemotron_h)",
        min_engine_build: None,
        apple_silicon_only: true,
    },
    FrontierModelProfile {
        id: QWEN4_35B_UD_Q3_ID,
        manifest_name: QWEN4_35B_UD_Q3_ID,
        display_name: "Qwen4 35B-A3B (Vision · MoE · DFlash 2)",
        family: "qwen4",
        min_ram_gib: 32,
        recommended_ram_gib: 32,
        working_memory_gib: 21.5,
        download_gb: 31.78,
        context_window_tokens: CONTEXT_WINDOW_1M_TOKENS,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: Some("qwen4-35b-a3b-dflash2-gguf"),
        speculative_kind: SpeculativeDraftKind::DFlash2,
        engine_label: "llama.cpp (b13468 + libmtmd + DFlash 2)",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: INKLING_ORA_26_ID,
        manifest_name: INKLING_ORA_26_ID,
        display_name: "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)",
        family: "inkling-2-mini",
        min_ram_gib: 16,
        recommended_ram_gib: 16,
        working_memory_gib: 10.2,
        download_gb: 9.09,
        context_window_tokens: 19_456,
        default_local_context_tokens: 19_456,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "llama.cpp (b13468 + libmtmd)",
        min_engine_build: None,
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: QWEN35_4B_VMLX_ID,
        manifest_name: QWEN35_4B_VMLX_ID,
        display_name: "Qwen 3.5 4B (Fast + Vision)",
        family: "qwen35",
        min_ram_gib: 8,
        recommended_ram_gib: 8,
        working_memory_gib: 5.0,
        download_gb: 3.1,
        context_window_tokens: 32_768,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "vmlx-swift (MLXVLM)",
        min_engine_build: None,
        apple_silicon_only: true,
    },
    FrontierModelProfile {
        id: QWEN35_4B_GGUF_ID,
        manifest_name: QWEN35_4B_VMLX_ID,
        display_name: "Qwen 3.5 4B (Fast + Vision)",
        family: "qwen35",
        min_ram_gib: 8,
        recommended_ram_gib: 8,
        working_memory_gib: 4.2,
        download_gb: 3.1,
        context_window_tokens: 32_768,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Low),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::None,
        engine_label: "llama.cpp (b13468)",
        min_engine_build: None,
        apple_silicon_only: false,
    },
    FrontierModelProfile {
        id: QWEN38_FLASH_NEXT_2L_ID,
        manifest_name: QWEN38_FLASH_NEXT_2L_ID,
        display_name: "Qwen 3.8 Flash Next (64 GB+)",
        family: "qwen38-flash-next",
        min_ram_gib: 64,
        recommended_ram_gib: 64,
        working_memory_gib: 48.0,
        download_gb: 70.5,
        context_window_tokens: 32_768,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::NativeMtp,
        engine_label: "vmlx-swift (MLXVLM + MTP)",
        min_engine_build: None,
        apple_silicon_only: true,
    },
    FrontierModelProfile {
        id: QWEN38_FLASH_NEXT_4M_ID,
        manifest_name: QWEN38_FLASH_NEXT_4M_ID,
        display_name: "Qwen 3.8 Flash Next 4M (128 GB+)",
        family: "qwen38-flash-next",
        min_ram_gib: 128,
        recommended_ram_gib: 128,
        working_memory_gib: 73.0,
        download_gb: 103.5,
        context_window_tokens: 32_768,
        default_local_context_tokens: 32_768,
        supports_tools: true,
        supports_vision: true,
        supports_reasoning_effort: true,
        reasoning_effort_levels: EFFORT_STANDARD,
        default_reasoning_effort: Some(ReasoningEffortLevel::Medium),
        dflash2_draft_id: None,
        speculative_kind: SpeculativeDraftKind::NativeMtp,
        engine_label: "vmlx-swift (MLXVLM + MTP)",
        min_engine_build: None,
        apple_silicon_only: true,
    },
];

const DFLASH2_PAIRINGS: &[DFlash2DraftPairing] = &[
    DFlash2DraftPairing {
        target_model_id: QWEN4_35B_UD_Q3_ID,
        draft_id: "qwen4-35b-a3b-dflash2-gguf",
        repo: "gufo-org/Qwen4-35B-A3B-DFlash2-GGUF",
        revision: "66d7eb473e4a26ce6331e7cf78a2551b439e341a",
        file_path: "Qwen4-35B-A3B-DFlash2-Q4_K_M.gguf",
        size_bytes: 240_356_608,
        sha256: "a03cca1d7211e663fd032689fe8c128c7d7e8cb47f19632747875fa75cee0cac",
        spec_type: "draft-dflash2",
        block_size: 8,
        // 256-expert top-8 MoE peaks at n_max=3..4 before routed expert fanout increases verify cost.
        recommended_draft_n_max: 4,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: QWEN4_35B_UD_Q3_ID,
        draft_id: "qwen4-35b-a3b-dflash2",
        repo: "incoai/Qwen4-35B-A3B-DFlash2",
        revision: "c5a9152602aa9af9165e518f1df3aa09688217fe",
        file_path: "model.safetensors",
        size_bytes: 790_326_328,
        sha256: "9b707b7f542bedc150929ccaa303f1d9a86214d9ea8dabdb24f09189373881a1",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 4,
        runtime_engine: "vmlx-swift / nano",
        min_engine_build: None,
    },
    DFlash2DraftPairing {
        target_model_id: MUSE_GLIMMER_15_Q4_XL,
        draft_id: "muse-glimmer-1.5-30b-dflash2-q4",
        repo: "unsloth/Muse-Glimmer-1.5-30B-GGUF",
        revision: "ed6648bec6218743a833b54606b4ab8a6fce0d87",
        file_path: "dflash-Muse-Glimmer-1.5-30B-Q4_K_M.gguf",
        size_bytes: 1_883_987_232,
        sha256: "06617fd223cfaaa9ced6eb06d926a63e28b91f3ddfe9601de39933203f0e4be9",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 7,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: MUSE_GLIMMER_15,
        draft_id: "muse-glimmer-1.5-30b-dflash2",
        repo: "meta-models/Muse-Glimmer-1.5-30B-GGUF",
        revision: "916bf4e6737f6e99751310a7d4c569f21da516aa",
        file_path: "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf",
        size_bytes: 1_883_980_192,
        sha256: "f60ab6dee1087d830cea161e8b9aa0190fe4e1dd857a78caa892aa2664f461d2",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 7,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: MUSE_GLIMMER_15_COMPACT,
        draft_id: "muse-glimmer-1.5-30b-dflash2-q4-0",
        repo: "bartowski/Muse-Glimmer-1.5-30B-GGUF",
        revision: "3c3ccdaf7ac7a143554f67852ad2979e7ceb3733",
        file_path: "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf",
        size_bytes: 1_587_678_304,
        sha256: "5cf6f2d53bdd1eace90a5d783cf4d597b702c6ed36b175543420a13d5a2f9935",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 7,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
        draft_id: "muse-glimmer-1.5-30b-uncensored-dflash2-q4-0",
        repo: "AtomicChat/Muse-Glimmer-1.5-30B-Uncensored-GGUF",
        revision: "f20fac75066605b274f66f86defa22bc4533fe5f",
        file_path: "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf",
        size_bytes: 1_573_620_736,
        sha256: "ade49be1cfe1eb9c697431ebd0c86533529207ce19bebc8b98d1ecabe755611a",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 7,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
        draft_id: "muse-glimmer-1.5-30b-uncensored-dflash2-q4-0",
        repo: "AtomicChat/Muse-Glimmer-1.5-30B-Uncensored-GGUF",
        revision: "f20fac75066605b274f66f86defa22bc4533fe5f",
        file_path: "dflash-Muse-Glimmer-1.5-30B-Q4_0.gguf",
        size_bytes: 1_573_620_736,
        sha256: "ade49be1cfe1eb9c697431ebd0c86533529207ce19bebc8b98d1ecabe755611a",
        spec_type: "draft-dflash2",
        block_size: 8,
        recommended_draft_n_max: 7,
        runtime_engine: "llama.cpp",
        min_engine_build: Some(MIN_FRONTIER_LLAMA_BUILD),
    },
    DFlash2DraftPairing {
        target_model_id: MISTRAL_5_NEMOCHONK_MXFP4,
        draft_id: "nemochonk-nano-95b-dflash2",
        repo: "TensorFold/NemoChonk-Nano-95B-A7B-DFlash2",
        revision: "58774b4a72a121a0ed1dfdb33de1504649b11a3f",
        file_path: "model.safetensors",
        size_bytes: 1_843_449_008,
        sha256: "7c0a4ac72bc969c3dcef2f78ad68e23997580f71423c361c5f7cb50af8c071e1",
        spec_type: "draft-dflash2",
        block_size: 16,
        recommended_draft_n_max: 6,
        runtime_engine: "vmlx-swift / nano",
        min_engine_build: None,
    },
];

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
    match ram_gib {
        96.. => {
            let featured: &'static [&'static str] = if is_apple_silicon {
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
            };
            HardwareTierRecommendation {
                ram_gib,
                is_apple_silicon,
                default_chat_model_id: MISTRAL_5_NEMOCHONK_MXFP4,
                default_agent_model_id: MISTRAL_5_NEMOCHONK_MXFP4,
                featured_frontier_ids: featured,
                rationale: "96 GB+ unlocks Mistral 5 NemoChonk-Nano 95B-A7B MXFP4 (1M context, \
                            vision, tools, MTP) alongside Nemotron Cascade 3 30B-A3B Q5_0_XL, \
                            Muse Glimmer 1.5, and Qwen4.",
            }
        }
        64..96 => {
            let agent = if is_apple_silicon {
                QWEN38_FLASH_NEXT_2L_ID
            } else {
                QWEN4_35B_UD_Q3_ID
            };
            let featured: &'static [&'static str] = if is_apple_silicon {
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
            };
            HardwareTierRecommendation {
                ram_gib,
                is_apple_silicon,
                default_chat_model_id: MUSE_GLIMMER_15_Q4_XL,
                default_agent_model_id: agent,
                featured_frontier_ids: featured,
                rationale: "64 GB runs Muse Glimmer 1.5 UD-Q4_K_XL, Nemotron Cascade 3 30B-A3B \
                            Q5_0_XL (85.3 TB2.1), and Qwen4-35B comfortably and unlocks opt-in \
                            Mistral 5 NemoChonk-Nano 95B MXFP4.",
            }
        }
        32..64 => {
            let featured: &'static [&'static str] = if is_apple_silicon {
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
            };
            HardwareTierRecommendation {
                ram_gib,
                is_apple_silicon,
                default_chat_model_id: MUSE_GLIMMER_15_Q4_XL,
                default_agent_model_id: QWEN4_35B_UD_Q3_ID,
                featured_frontier_ids: featured,
                rationale: "32-48 GB recommends Muse Glimmer 1.5 30B (UD-Q4_K_XL) for vision chat \
                            and features Nemotron Cascade 3 30B-A3B (85.3 TB2.1, 3B active, 1M) \
                            alongside Qwen4 35B for coding and tool-calling threads.",
            }
        }
        16..32 => {
            let featured: &'static [&'static str] = if ram_gib >= 24 && is_apple_silicon {
                &[
                    INKLING_ORA_26_ID,
                    NEMOTRON_CASCADE_3_MLX_4BIT,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15_COMPACT,
                ]
            } else if ram_gib >= 24 {
                &[
                    INKLING_ORA_26_ID,
                    NEMOTRON_CASCADE_3_IQ4_NL,
                    MUSE_GLIMMER_15_COMPACT,
                ]
            } else {
                &[INKLING_ORA_26_ID, MUSE_GLIMMER_15_COMPACT]
            };
            HardwareTierRecommendation {
                ram_gib,
                is_apple_silicon,
                default_chat_model_id: INKLING_ORA_26_ID,
                default_agent_model_id: INKLING_ORA_26_ID,
                featured_frontier_ids: featured,
                rationale: "16-24 GB preserves tool+vision Inkling 2 Mini Ora 2.6bpw as default; \
                            24 GB systems also unlock Nemotron Cascade 3 30B-A3B (IQ4_NL / MLX).",
            }
        }
        _ => {
            let pick = if is_apple_silicon {
                QWEN35_4B_VMLX_ID
            } else {
                QWEN35_4B_GGUF_ID
            };
            HardwareTierRecommendation {
                ram_gib,
                is_apple_silicon,
                default_chat_model_id: pick,
                default_agent_model_id: pick,
                featured_frontier_ids: if is_apple_silicon {
                    &[QWEN35_4B_VMLX_ID]
                } else {
                    &[QWEN35_4B_GGUF_ID]
                },
                rationale: "Under 16 GB uses compact tool+vision Qwen 3.5 4B to protect memory headroom.",
            }
        }
    }
}

/// Resolves the best tool-capable model for Agent / Nanocode threads, guaranteeing that
/// models lacking verified tool support (such as `muse-glimmer-1.5-30b-iq2-xxs`) are never
/// auto-selected.
pub fn select_agent_safe_model(
    preferred_candidates: &[&str],
    ram_gib: u32,
    is_apple_silicon: bool,
) -> Option<&'static FrontierModelProfile> {
    for &id in preferred_candidates {
        if let Some(profile) = frontier_model_by_id(id)
            && profile.supports_tools
            && profile.min_ram_gib <= ram_gib
            && (!profile.apple_silicon_only || is_apple_silicon)
        {
            return Some(profile);
        }
    }
    let tier = recommend_for_hardware_tier(ram_gib, is_apple_silicon);
    frontier_model_by_id(tier.default_agent_model_id).filter(|p| p.supports_tools)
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
