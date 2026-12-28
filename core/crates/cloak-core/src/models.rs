use std::collections::{BTreeSet, HashMap, HashSet}; use std::ffi::OsStr; use std::fs::{self, File, OpenOptions}; use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf}; use std::sync::{Arc, Mutex, OnceLock}; use std::sync::atomic::{AtomicBool, AtomicU64, Ordering}; use std::time::{Duration, Instant};
use serde::{Deserialize, Serialize}; use sha2::{Digest, Sha256}; use thiserror::Error; use crate::security_profile::SecurityProfile;
use crate::storage::{ make_owner_only_dir, set_owner_only_file_permissions, user_home_dir, write_owner_only_atomically };
const EMBEDDED_MODELS_JSON: &str = include_str!("../../../../reference/models.json"); const WINDOWS_MODELS_JSON: &str = include_str!("../../../../reference/windows-models.json");
pub const TESTED_LOCAL_MODELS_JSON: &str = include_str!("../../../../reference/tested-local-models.json");
pub const OFFLINE_DATASETS_JSON: &str = include_str!("../../../../reference/offline-datasets.json"); pub const DEFAULT_HUGGINGFACE_BASE_URL: &str = "https://huggingface.co";
pub const PARALLEL_DOWNLOAD_THRESHOLD_BYTES: u64 = 32 * 1024 * 1024; pub const PARALLEL_DOWNLOAD_STREAMS: usize = 8;
#[derive(Debug, Error)] pub enum ModelError { #[error("Cloak's model list couldn't be read. Reinstall Cloak.")] Manifest(String), #[error("That model isn't in Cloak's list.")]
    NotFound(String), #[error("That model name isn't allowed.")] UnsafePath(String), #[error("The download stopped. Check your connection, then try again.")]
    Download { path: String, detail: String }, #[error("The downloaded file didn't match. Delete the model and download it again.")]
    ChecksumMismatch { path: String, expected: String, actual: String }, #[error("Model file '{0}' failed verification. Delete the model and download it again.")]
    ModifiedModel(String), #[error("Network model update checks are blocked by SecurityProfile: {0}")] ProfileBlocked(String), #[error("Model download was cancelled.")] Cancelled,
    #[error("Cloak couldn't read or save the model. Check free space, then try again.")] Io(#[from] io::Error), }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum ModelRole { Everyday, FastSmall, CodingTools, MoreModels }
impl ModelRole {
    pub const fn title(self) -> &'static str { match self { Self::Everyday => "Everyday", Self::FastSmall => "Fast & small", Self::CodingTools => "Coding & tools",
            Self::MoreModels => "More models", } } }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatalogCategory {
    FastDecisions,
    #[default]
    EverydayAgentic,
    SmarterSlower,
    Scientific,
    UncensoredAbliterated,
}
impl CatalogCategory {
    pub const fn title(self) -> &'static str {
        match self {
            Self::FastDecisions => "Fast Decisions",
            Self::EverydayAgentic => "Everyday, Agentic",
            Self::SmarterSlower => "Smarter, Slower",
            Self::Scientific => "Scientific",
            Self::UncensoredAbliterated => "Uncensored / Abliterated",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum GpuBackend { Cuda, Vulkan, Rocm, Metal, CpuAvx2, CpuArm64 }
impl GpuBackend {
    pub const fn label(self) -> &'static str { match self { Self::Cuda => "CUDA", Self::Vulkan => "Vulkan", Self::Rocm => "ROCm", Self::Metal => "Metal", Self::CpuAvx2 => "CPU",
            Self::CpuArm64 => "CPU (ARM64)", } }
    pub const fn is_gpu_accelerated(self) -> bool { !matches!(self, Self::CpuAvx2 | Self::CpuArm64) } }
pub const fn default_cpu_backend() -> GpuBackend {
    #[cfg(target_arch = "aarch64")] { GpuBackend::CpuArm64 }
    #[cfg(not(target_arch = "aarch64"))] { GpuBackend::CpuAvx2 } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ModelFileSpec { pub path: String, pub remote_path: String,
    pub source_repo: String, pub source_revision: String, pub size: u64, pub sha256: String, }
impl ModelFileSpec {
    pub fn download_url(&self, base_url: &str) -> String { format!("{}/{}/resolve/{}/{}", base_url.trim_end_matches('/'), self.source_repo, self.source_revision, self.remote_path)
    }
    pub fn is_mmproj(&self) -> bool { let lower = self.path.to_ascii_lowercase(); lower.contains("mmproj") && lower.ends_with(".gguf") }
    pub fn is_weights_gguf(&self) -> bool { let lower = self.path.to_ascii_lowercase();
        lower.ends_with(".gguf") && !lower.contains("mmproj") && !lower.contains("lora") && !lower.contains("draft") }
    pub fn is_draft_gguf(&self) -> bool { let lower = self.path.to_ascii_lowercase(); lower.ends_with(".gguf") && lower.contains("draft") } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrafterSpec {
    pub id: String,
    pub path: String,
    pub repo: String,
    pub revision: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default, alias = "spec_type")]
    pub spec_type: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelSpec {
    pub id: String,
    pub manifest_name: String,
    pub display_name: String,
    pub role: ModelRole,
    pub role_title: String,
    #[serde(default)]
    pub catalog_category: CatalogCategory,
    pub summary: String,
    pub repo: String,
    pub revision: String,
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub declared_license: Option<String>, pub engine: String,
    pub is_gguf: bool, pub has_mmproj: bool, pub total_bytes: u64, pub memory_gib: f64, pub context_tokens: u32, pub files: Vec<ModelFileSpec>,
    pub unfiltered_lora: Option<AdapterSpec>, #[serde(default, skip_serializing_if = "Option::is_none")] pub min_engine_build: Option<u32>, #[serde(default)]
    pub drafters: Vec<DrafterSpec>, }
impl CatalogModelSpec {
    pub fn requires_engram_ssd_streaming(&self) -> bool { self.manifest_name.starts_with("deepseek-v41-flash-") }
    pub fn is_external_decision_runtime(&self) -> bool { !self.is_gguf && self.engine.eq_ignore_ascii_case("vllm/sglang") }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct VerifiedFileRecord { pub path: String, pub size_bytes: u64, pub sha256: String }
/// Authoritative proof that every required file in an installation passed complete size + SHA-256
/// verification on disk. Non-deserializable and sealed so callers/workers cannot fabricate receipts.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub struct VerifiedInstallReceipt { pub receipt_id: String, pub target_id: String, pub target_dir: PathBuf, pub files: Vec<VerifiedFileRecord>,
    pub total_bytes: u64, pub verified_at: chrono::DateTime<chrono::Utc>, pub verifier_version: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DownloadResumeToken { pub target_id: String, pub retained_bytes: u64 }
#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(tag = "outcome", rename_all = "camelCase")]
pub enum DownloadOutcome { CompletedVerified(VerifiedInstallReceipt), Paused(DownloadResumeToken), Cancelled, Failed { code: String, message: String } }
fn raw_declared_license(raw: Option<&str>) -> Option<String> { raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterSpec {
    pub id: String,
    pub repo: String,
    pub file: ModelFileSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AdapterStatus { pub spec: AdapterSpec, pub installed: bool, pub downloaded_bytes: u64 }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct InstalledModelStatus { pub spec: CatalogModelSpec, pub installed: bool,
    pub installed_bytes: u64, pub partial_bytes: u64, #[serde(default)] pub has_partials: bool, pub weights_path: Option<PathBuf>, pub mmproj_path: Option<PathBuf>, pub unfiltered: Option<AdapterStatus>, }
impl InstalledModelStatus {
    /// An empty checkpoint alone cannot resume a transfer.
    pub fn can_resume(&self) -> bool {
        !self.installed && (self.partial_bytes > 0 || self.installed_bytes > 0)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelDownloadPhase {
    WaitingForLock,
    ReusingCache,
    HashingPartial,
    #[default]
    Downloading,
    Verifying,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgress {
    pub model_id: String,
    pub file_path: String,
    pub file_index: usize,
    pub total_files: usize,
    pub file_bytes_downloaded: u64,
    pub file_total_bytes: u64,
    pub overall_bytes_downloaded: u64,
    pub overall_total_bytes: u64,
    pub reused: bool,
    #[serde(default)]
    pub phase: ModelDownloadPhase,
}

#[derive(Debug, Deserialize)] struct RawManifest { models: Vec<RawManifestModel> }
#[derive(Debug, Deserialize)] struct RawManifestModel { name: String, #[serde(default)] role: String, repo: String, revision: String, #[serde(default)] license: Option<String>,
    #[serde(default)] engine: Option<String>, #[serde(default)] total_bytes: u64, #[serde(default)] answers: Option<RawAnswers>, #[serde(default)] files: Vec<RawManifestFile>,
    #[serde(default)]
    unfiltered_lora: Option<String>,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    min_engine_build: Option<u32>,
    #[serde(default)]
    drafters: Vec<DrafterSpec>,
    #[serde(default)] chat_template_context: serde_json::Map<String, serde_json::Value>, #[serde(default)] grammar: Option<RawGrammar>, }
#[derive(Debug, Deserialize)] struct RawGrammar { file: String, sha256: String }
#[derive(Debug, Deserialize)] struct RawAnswers { #[serde(default)] label: Option<String>, #[serde(default)] memory_gib: Option<f64>, #[serde(default)] context_tokens: Option<u32>,
}
#[derive(Debug, Deserialize)] struct RawManifestFile { path: String, #[serde(default)] remote_path: Option<String>, #[serde(default)] size: u64, #[serde(default)] sha256: String,
    #[serde(default)] from: Option<String>, } struct CuratedMapping { id: &'static str, manifest_name: &'static str, display_name: &'static str, role: ModelRole,
    catalog_category: CatalogCategory, summary: &'static str, default_memory_gib: f64, default_context: u32, }
const fn curated(
    id: &'static str,
    manifest_name: &'static str,
    display_name: &'static str,
    group: (ModelRole, CatalogCategory),
    summary: &'static str,
    default_memory_gib: f64,
    default_context: u32,
) -> CuratedMapping {
    CuratedMapping {
        id,
        manifest_name,
        display_name,
        role: group.0,
        catalog_category: group.1,
        summary,
        default_memory_gib,
        default_context,
    }
}
pub const MUSE_GLIMMER_15: &str = "muse-glimmer-1.5-30b";
pub const MUSE_GLIMMER_15_COMPACT: &str = "muse-glimmer-1.5-30b-iq2-xxs";
pub const MUSE_GLIMMER_15_ORA_3_1BPW: &str = "muse-glimmer-1.5-30b-ora-3.1bpw";
pub const MUSE_GLIMMER_15_ORA_2_5BPW: &str = "muse-glimmer-1.5-30b-ora-2.5bpw";
pub const MUSE_GLIMMER_15_Q4_XL: &str = "muse-glimmer-1.5-30b-ud-q4-k-xl";
pub const MUSE_GLIMMER_15_UNCENSORED_IQ4_XS: &str = "muse-glimmer-1.5-30b-uncensored-iq4-xs";
pub const MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2: &str = "muse-glimmer-1.5-30b-uncensored-rco-iq2-xxs-rl";
pub const MISTRAL_5_NEMOCHONK_MXFP4: &str = "mistral-5-nemochonk-nano-95b-mxfp4";
pub const MISTRAL_5_NEMOCHONK_UD_Q4: &str = "mistral-5-nemochonk-nano-95b-ud-q4";
pub const NEMOTRON_CASCADE_3_Q5_0: &str = "nemotron-cascade-3-30b-q5-0";
pub const NEMOTRON_CASCADE_3_IQ4_NL: &str = "nemotron-cascade-3-30b-iq4-nl";
pub const NEMOTRON_CASCADE_3_Q5_0_XL: &str = "nemotron-cascade-3-30b-q5-0-xl";
pub const NEMOTRON_CASCADE_3_MLX_4BIT: &str = "nemotron-cascade-3-30b-mlx-4bit";
pub const QWEN35_2B_GGUF: &str = "qwen35-2b-gguf";
pub const GEMMA_4_E2B_GGUF: &str = "gemma-4-e2b-gguf";
pub const GEMMA_4_E4B_GGUF: &str = "gemma-4-e4b-gguf";
pub const LFM3_1_7B_DFLASH2: &str = "lfm3-1.7b-dflash2";
pub const LFM3_VL_2B_DFLASH2: &str = "lfm3-vl-2b-dflash2";
pub const QWEN35_9B_GGUF: &str = "qwen35-9b-gguf";
pub const INKLING_MINI_UD_Q2_K_XL: &str = "inkling-mini-ud-q2-k-xl";
pub const QWEN4_35B_UD_IQ2_M: &str = "qwen4-35b-a3b-ud-iq2-m";
pub const QWEN4_35B_ORA_2_6BPW: &str = "qwen4-35b-a3b-ora-2.6bpw";
pub const QWEN4_35B_ORA_3_5BPW: &str = "qwen4-35b-a3b-ora-3.5bpw";
pub const QWEN38_27B_UD_Q4_K_M: &str = "qwen38-27b-ud-q4-k-m";
pub const MISTRAL_5_NEMOCHONK_DMIX_Q3: &str = "mistral-5-nemochonk-nano-95b-dmix-q3";
pub const INKLING_2_SMALL_IQ2_XXS: &str = "inkling-2-small-iq2-xxs";
pub const MISTRAL_5_NEMOCHONK_FLASH_Q2_K: &str = "mistral-5-nemochonk-flash-422b-q2-k";
pub const MISTRAL_5_NEMOCHONK_FLASH_MXFP4: &str = "mistral-5-nemochonk-flash-422b-mxfp4";
pub const QWEN4_35B_BASEQUANT_V1: &str = "qwen4-35b-a3b-basequant-v1";
pub const GLIMMER_Q4_MIN_RAM_GIB: u32 = 32;
pub const NEMOCHONK_DMIX_MIN_RAM_GIB: u32 = 48;
pub const QWEN4_BASEQUANT_MIN_RAM_GIB: u32 = 48;
pub const NEMOCHONK_MIN_RAM_GIB: u32 = 64;
pub const NEMOTRON_CASCADE_3_MIN_RAM_GIB: u32 = 24;
pub const NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB: u32 = 32;
pub const NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB: u32 = 48;
pub const QWEN4_IQ2_MIN_RAM_GIB: u32 = 24;
pub const QWEN4_Q3_MIN_RAM_GIB: u32 = 32;
pub const INKLING_2_SMALL_MIN_RAM_GIB: u32 = 192;
pub const NEMOCHONK_FLASH_MIN_RAM_GIB: u32 = 256;
pub const NEMOCHONK_FLASH_MXFP4_MIN_RAM_GIB: u32 = 384;
pub const MIN_FRONTIER_LLAMA_BUILD: u32 = 13_468;
const CURATED_WINDOWS_CATALOG: &[CuratedMapping] = &[
    curated(
        "inkling-2-mini-2.6",
        "inkling-mini-ora-2.6bpw",
        "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "9.1 GB mixed-sensitivity GGUF + BF16 vision projector for everyday chat & local docs (16 GB+ RAM).",
        9.5,
        19_456,
    ),
    curated(
        "inkling-2-mini-2.4",
        "inkling-mini-ora-2.4bpw",
        "Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "8.4 GB ultra-compact vision GGUF + BF16 projector keeping maximum RAM headroom on 16 GB PCs.",
        8.9,
        19_456,
    ),
    curated(
        "qwen4-35b-a3b-ud-q3",
        "qwen4-35b-a3b-ud-q3",
        "Qwen4 35B-A3B (Vision · MoE)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "35B sparse MoE / 3B active + SSD-streamed Engram table + vision projector (32 GB+ RAM / 24 GB+ VRAM).",
        21.5,
        32_768,
    ),
    curated(
        QWEN4_35B_BASEQUANT_V1,
        QWEN4_35B_BASEQUANT_V1,
        "Qwen4 35B-A3B (High-Precision BaseQuant V1 · Vision · DFlash 2)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "BaseQuant V1 Medium GGUF (Q5_K routed experts + Q8_0 Engram + BF16 embeddings/MTP + vision projector, 48 GB+ RAM).",
        26.5,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15_Q4_XL,
        MUSE_GLIMMER_15_Q4_XL,
        "Muse Glimmer 1.5 30B (1M Context · Vision · DFlash 2)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "Unsloth Dynamic UD-Q4_K_XL + perception vision projector and DFlash 2 drafter (1M native context, 32 GB+ RAM).",
        20.5,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15,
        MUSE_GLIMMER_15,
        "Muse Glimmer 1.5 30B (Meta INT4 · Vision · DFlash 2)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "Meta's official QAD INT4-Q4_K weights + INT4 vision projector and DFlash 2 drafter (1M native context, 24 GB+ RAM).",
        19.5,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15_COMPACT,
        MUSE_GLIMMER_15_COMPACT,
        "Muse Glimmer 1.5 30B Compact (Text · IQ2_XXS)",
        (ModelRole::MoreModels, CatalogCategory::EverydayAgentic),
        "Bartowski's compact 8.9 GB text-only option for 16 GB devices (optional alternative alongside Inkling 2 Mini).",
        12.0,
        16_384,
    ),
    curated(
        MUSE_GLIMMER_15_ORA_3_1BPW,
        MUSE_GLIMMER_15_ORA_3_1BPW,
        "Muse Glimmer 1.5 30B (16 GB GPU · Ora 3.1bpw · DFlash 2)",
        (ModelRole::MoreModels, CatalogCategory::EverydayAgentic),
        "Ora Computing 3.1bpw (10.74 GB, BF16 average accuracy, 51 tok/s on 16 GB GPU / 109 tok/s on 24 GB GPU with DFlash 2).",
        14.2,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15_ORA_2_5BPW,
        MUSE_GLIMMER_15_ORA_2_5BPW,
        "Muse Glimmer 1.5 30B (12 GB GPU · Ora 2.5bpw · DFlash 2)",
        (ModelRole::MoreModels, CatalogCategory::EverydayAgentic),
        "Ora Computing 2.5bpw (8.88 GB, 98.9% accuracy; runs on 12 GB GPUs without drafter or 16 GB+ with DFlash 2 at 50-119 tok/s).",
        10.0,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
        MUSE_GLIMMER_15_UNCENSORED_IQ4_XS,
        "Muse Glimmer 1.5 30B Uncensored (IQ4_XS · DFlash 2)",
        (ModelRole::MoreModels, CatalogCategory::UncensoredAbliterated),
        "Opt-in AtomicChat uncensored IQ4_XS GGUF (15.22 GB, rank-1 strength-1.1 refusal edit, 94.91% top-1, 0.0236 KL, >=24 GB RAM).",
        18.0,
        32_768,
    ),
    curated(
        MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
        MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
        "Muse Glimmer 1.5 30B Uncensored Compact (16 GB · Text-Only · RCO IQ2_XXS_RL)",
        (ModelRole::MoreModels, CatalogCategory::UncensoredAbliterated),
        "Opt-in 9.80 GB text-only RCO uncensored GGUF for 16 GB devices (KL/top-1 evaluated only; no vision or refusal/MMLU sweep).",
        12.5,
        16_384,
    ),
    curated(
        MISTRAL_5_NEMOCHONK_MXFP4,
        MISTRAL_5_NEMOCHONK_MXFP4,
        "Mistral 5 NemoChonk-Nano 95B-A7B (MXFP4 · Vision · 1M)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "Frontier 95.2B MoE / 6.7B active native MXFP4 + Q8_0 vision projector + MTP drafter (1M context, 64-128 GB+ RAM).",
        60.0,
        32_768,
    ),
    curated(
        MISTRAL_5_NEMOCHONK_UD_Q4,
        MISTRAL_5_NEMOCHONK_UD_Q4,
        "Mistral 5 NemoChonk-Nano 95B-A7B (Unsloth UD-Q4_K_XL · Vision)",
        (ModelRole::MoreModels, CatalogCategory::SmarterSlower),
        "Unsloth Dynamic v3.1 UD-Q4_K_XL two-shard GGUF + F16 vision projector + Q8_0 MTP drafter (64-128 GB+ RAM).",
        61.5,
        32_768,
    ),
    curated(
        NEMOTRON_CASCADE_3_Q5_0,
        NEMOTRON_CASCADE_3_Q5_0,
        "Nemotron Cascade 3 30B-A3B (Coding · Q5_0 · 1M)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "31.5B hybrid Mamba-2 + MoE (3B active, 1M context, 85.3 TB2.1, 75.7 SWE-bench) \
         FiskQ Q5_0 GGUF (32 GB+ RAM / 24 GB+ VRAM).",
        23.5,
        32_768,
    ),
    curated(
        NEMOTRON_CASCADE_3_IQ4_NL,
        NEMOTRON_CASCADE_3_IQ4_NL,
        "Nemotron Cascade 3 30B-A3B (24 GB · IQ4_NL · 1M)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Compact 18.5 GB FiskQ IQ4_NL GGUF of Nemotron Cascade 3 30B-A3B \
         (3B active, 1M context, 85.3 TB2.1) for 24 GB Macs and 20-24 GB GPUs.",
        20.5,
        32_768,
    ),
    curated(
        NEMOTRON_CASCADE_3_Q5_0_XL,
        NEMOTRON_CASCADE_3_Q5_0_XL,
        "Nemotron Cascade 3 30B-A3B (Max Fidelity · Q5_0_XL · 1M)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "High-fidelity 24.4 GB FiskQ Q5_0_XL GGUF (0.020 KL, 97.86% Chat top-1, \
         85.3 TB2.1) for 48 GB+ RAM / 32 GB+ VRAM workstations.",
        27.0,
        32_768,
    ),
    curated(
        NEMOTRON_CASCADE_3_MLX_4BIT,
        NEMOTRON_CASCADE_3_MLX_4BIT,
        "Nemotron Cascade 3 30B-A3B (Apple Silicon · MLX 4-bit)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Fast 17.8 GB native MLX 4-bit (3B active, 1M context, 85.3 TB2.1) \
         for 24 GB+ Apple Silicon Macs via cloak-worker-vmlx.",
        18.5,
        32_768,
    ),
    curated(
        "nvidia-nemotron-3.5-decision-8b-nvfp4",
        "nvidia-nemotron-3.5-decision-8b-nvfp4",
        "NVIDIA Nemotron-3.5-Decision-8B (NVFP4)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Single-pass 8B decision model (NVFP4 safetensors) serving /v1/systemone on NVIDIA Blackwell GPUs via vLLM or SGLang.",
        9.0,
        32_768,
    ),
    curated(
        "smollm2-360m-instruct",
        "smollm2-360m-instruct",
        "SmolLM2 360M Instruct",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "A small model for short offline chats. Choose Qwen3 4B for Library questions.",
        1.0,
        4_096,
    ),
    curated(
        "qwen3-4b",
        "qwen3-4b",
        "Qwen3 4B",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Ask questions about your Library or chat offline after downloading the model.",
        4.0,
        4_096,
    ),
    curated(
        "qwen35-4b",
        "qwen35-4b",
        "Qwen 3.5 4B (Fast + Vision)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Compact 3.4 GB multimodal GGUF model for quick replies, summaries, and tight-memory systems (8 GB+ RAM).",
        4.2,
        32_768,
    ),
    curated(
        QWEN35_2B_GGUF,
        QWEN35_2B_GGUF,
        "Qwen 3.5 2B (Ultra-Fast · 8 GB)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Ultra-light 1.28 GB fast chat companion (~2.9 GB peak RAM) for 8-12 GB Macs and entry-level PCs.",
        2.9,
        32_768,
    ),
    curated(
        LFM3_1_7B_DFLASH2,
        LFM3_1_7B_DFLASH2,
        "Liquid LFM3 1.7B (Ultra-Fast · DFlash 2)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Ultra-fast 1.10 GB LiquidAI LFM3 edge model + 206 MB block-16 DFlash 2 drafter (~1.68 GB RAM).",
        1.8,
        32_768,
    ),
    curated(
        LFM3_VL_2B_DFLASH2,
        LFM3_VL_2B_DFLASH2,
        "Liquid LFM3-VL 2B (Fast Vision · DFlash 2)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Ultra-fast 1.30 GB multimodal LiquidAI LFM3-VL + block-16 DFlash 2 drafter for 8 GB Macs, iGPUs, and 4-6 GB GPUs.",
        2.4,
        32_768,
    ),
    curated(
        GEMMA_4_E2B_GGUF,
        GEMMA_4_E2B_GGUF,
        "Gemma 4 E2B (Fast + Vision · 8 GB)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Compact 3.40 GB multimodal GGUF + Q8_0 vision projector and optional MTP drafter for 8-12 GB systems.",
        3.8,
        32_768,
    ),
    curated(
        GEMMA_4_E4B_GGUF,
        GEMMA_4_E4B_GGUF,
        "Gemma 4 E4B (iGPU & 6 GB GPU · Vision)",
        (ModelRole::FastSmall, CatalogCategory::FastDecisions),
        "Compact 5.15 GB multimodal GGUF + Q8_0 vision projector + MTP drafter for Ryzen iGPUs and 6-8 GB GPUs.",
        6.0,
        32_768,
    ),
    curated(
        QWEN35_9B_GGUF,
        QWEN35_9B_GGUF,
        "Qwen 3.5 9B (8 GB GPU · Vision · UD-Q4_K_XL)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "Dedicated multimodal UD-Q4_K_XL chat & tools profile (6.88 GB) fitting 8 GB VRAM GPUs cleanly.",
        7.8,
        32_768,
    ),
    curated(
        INKLING_MINI_UD_Q2_K_XL,
        INKLING_MINI_UD_Q2_K_XL,
        "Inkling 2 Mini (16 GB · Vision · UD-Q2_K_XL)",
        (ModelRole::Everyday, CatalogCategory::EverydayAgentic),
        "Accelerated 9.78 GB Unsloth Dynamic UD-Q2_K_XL GGUF + BF16 vision projector and DSpark drafter (16 GB+ RAM).",
        11.2,
        19_456,
    ),
    curated(
        QWEN4_35B_UD_IQ2_M,
        QWEN4_35B_UD_IQ2_M,
        "Qwen4 35B-A3B (24 GB Coding · Vision · UD-IQ2_M)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Dedicated 24 GB coding MoE (35B / 3B active, ~17.5 GB resident RAM + SSD Engram shard + vision + DFlash 2).",
        17.5,
        32_768,
    ),
    curated(
        QWEN4_35B_ORA_2_6BPW,
        QWEN4_35B_ORA_2_6BPW,
        "Qwen4 35B-A3B (16 GB GPU Coding · Ora 2.6bpw)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Standout 16 GB GPU coding MoE: 11.87 GB GPU core + 11.52 GB SSD Engram (97.9% retention, strong tool calling).",
        13.0,
        32_768,
    ),
    curated(
        QWEN4_35B_ORA_3_5BPW,
        QWEN4_35B_ORA_3_5BPW,
        "Qwen4 35B-A3B (24 GB GPU Coding · Ora 3.5bpw)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Near-lossless 20-24 GB GPU coding MoE: 15.49 GB GPU core + 11.52 GB SSD Engram (99.7% retention).",
        16.5,
        32_768,
    ),
    curated(
        QWEN38_27B_UD_Q4_K_M,
        QWEN38_27B_UD_Q4_K_M,
        "Qwen 3.8 27B (24-32 GB GPU · Vision · UD-Q4_K_M)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Cross-OS dense 27B coding + vision GGUF (17.49 GB) bringing Qwen 3.8 27B to 24-32 GB Windows/Linux GPUs.",
        19.5,
        32_768,
    ),
    curated(
        MISTRAL_5_NEMOCHONK_DMIX_Q3,
        MISTRAL_5_NEMOCHONK_DMIX_Q3,
        "Mistral 5 NemoChonk-Nano 95B (48 GB GPU · DMix-Q3_K_S)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "41.1 GB single-file DMix-Q3_K_S NemoChonk-Nano 95B (~39.1 GiB at 32K) for 48 GB GPUs and 48-64 GB Macs.",
        42.5,
        32_768,
    ),
    curated(
        INKLING_2_SMALL_IQ2_XXS,
        INKLING_2_SMALL_IQ2_XXS,
        "Inkling 2 Small 594B (192 GB+ · Vision · IQ2_XXS-mix)",
        (ModelRole::MoreModels, CatalogCategory::SmarterSlower),
        "Opt-in first-class managed 594B MoE / 17B active (4 GGUF shards + F16 vision projector; 192 GB+ RAM).",
        164.0,
        32_768,
    ),
    curated(
        MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
        MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
        "Mistral 5 NemoChonk-Flash 422B-A24B (256 GB+ · Q2_K · Vision)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "Opt-in 256-512 GB Studio flagship (422.1B MoE / 24.1B active, 3-shard Q2_K + vision projector + MTP drafter).",
        208.0,
        32_768,
    ),
    curated(
        MISTRAL_5_NEMOCHONK_FLASH_MXFP4,
        MISTRAL_5_NEMOCHONK_FLASH_MXFP4,
        "Mistral 5 NemoChonk-Flash 422B-A24B (512 GB · Native MXFP4 · Vision)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "Opt-in 512 GB Studio native MXFP4 flagship (422.1B MoE / 24.1B active + vision projector + MTP drafter).",
        252.0,
        32_768,
    ),
    curated(
        "qwen38-27b",
        "qwen38-27b-vmlx",
        "Qwen 3.8 27B (Coding + Vision)",
        (ModelRole::CodingTools, CatalogCategory::EverydayAgentic),
        "Flagship 27B coding, tool-calling, and vision checkpoint for high-memory workstations (32 GB+ RAM).",
        26.0,
        32_768,
    ),
    curated(
        "deepseek-v41-flash-1214-iq1m",
        "deepseek-v41-flash-1214-iq1m",
        "DeepSeek V4.1 Flash 1214 (64 GB+ · 1-bit)",
        (ModelRole::CodingTools, CatalogCategory::SmarterSlower),
        "Opt-in Unsloth Dynamic 3.0 1-bit UD-IQ1_M (250.4 GB across 5 shards, 110.6 GB SSD-streamed Engram table; 64 GB+ RAM).",
        48.0,
        32_768,
    ),
    curated(
        "inkling-mini-cyber-iq4",
        "inkling-mini-cyber-iq4",
        "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
        (ModelRole::MoreModels, CatalogCategory::EverydayAgentic),
        "Opt-in cybersecurity & CVE triage GGUF specialist + F16 mmproj vision projector (24 GB+ VRAM / 32 GB RAM).",
        19.0,
        19_456,
    ),
    curated(
        "inkling-mini-cyber-q6k",
        "inkling-mini-cyber-q6k",
        "Inkling 2 Mini Cyber (High Precision · Q6_K)",
        (ModelRole::MoreModels, CatalogCategory::EverydayAgentic),
        "Higher-precision Q6_K cybersecurity GGUF specialist + F16 mmproj vision projector (32 GB+ VRAM / 36 GB+ RAM).",
        26.0,
        19_456,
    ),
    curated(
        "deepseek-v41-flash-1214-iq1s",
        "deepseek-v41-flash-1214-iq1s",
        "DeepSeek V4.1 Flash 1214 Compact (64 GB+ · 1-bit)",
        (ModelRole::MoreModels, CatalogCategory::SmarterSlower),
        "Opt-in compact Unsloth Dynamic 3.0 1-bit UD-IQ1_S (233.0 GB across 5 shards, 110.6 GB SSD-streamed Engram table; 64 GB+ RAM).",
        46.0,
        32_768,
    ),
];
pub fn load_curated_catalog(override_path: Option<&Path>) -> Result<Vec<CatalogModelSpec>, ModelError> { let raw_str = match override_path {
        Some(path) if path.is_file() => fs::read_to_string(path)?, _ => EMBEDDED_MODELS_JSON.to_string(), }; parse_curated_catalog_json(&raw_str) }
pub fn parse_curated_catalog_json(json_str: &str) -> Result<Vec<CatalogModelSpec>, ModelError> { let mut manifest: RawManifest =
        serde_json::from_str(json_str).map_err(|e| ModelError::Manifest(e.to_string()))?; let windows: RawManifest =
        serde_json::from_str(WINDOWS_MODELS_JSON).map_err(|e| ModelError::Manifest(e.to_string()))?; manifest.models.extend(windows.models);
    let by_name: HashMap<&str, &RawManifestModel> = manifest.models.iter().map(|m| (m.name.as_str(), m)).collect(); CURATED_WINDOWS_CATALOG.iter().map(|curated| {
            let entry = by_name.get(curated.manifest_name).ok_or_else(|| { ModelError::Manifest(format!("missing curated manifest entry '{}'", curated.manifest_name)) })?;
            let files = resolve_manifest_files(entry, &by_name)?; let is_gguf = files.iter().any(ModelFileSpec::is_weights_gguf);
            let has_mmproj = files.iter().any(ModelFileSpec::is_mmproj);
            let total_bytes = if entry.total_bytes > 0 { entry.total_bytes } else { files.iter().map(|f| f.size).sum() }; let answers = entry.answers.as_ref();
            let unfiltered_lora = entry.unfiltered_lora.as_deref().map(|name| resolve_adapter(name, &by_name)).transpose()?;
            let declared_license = raw_declared_license(entry.license.as_deref());
            Ok(CatalogModelSpec {
                id: curated.id.into(),
                manifest_name: entry.name.clone(),
                display_name: answers
                    .and_then(|a| a.label.clone())
                    .unwrap_or_else(|| curated.display_name.into()),
                role: curated.role,
                role_title: curated.role.title().into(),
                catalog_category: curated.catalog_category,
                summary: if curated.summary.is_empty() {
                    entry.role.clone()
                } else {
                    curated.summary.into()
                },
                repo: entry.repo.clone(),
                revision: entry.revision.clone(), license: declared_license.clone().unwrap_or_else(|| "unspecified".into()), declared_license,
                engine: entry.engine.clone().unwrap_or_else(|| if is_gguf { "llama.cpp" } else { "mlx" }.into()), is_gguf, has_mmproj, total_bytes,
                memory_gib: answers.and_then(|a| a.memory_gib).unwrap_or(curated.default_memory_gib),
                context_tokens: answers.and_then(|a| a.context_tokens).unwrap_or(curated.default_context), files, unfiltered_lora, min_engine_build: entry.min_engine_build,
                drafters: entry.drafters.clone(), }) }).collect() }
/// Lowercase SHA-256 of every `.gguf` file in both embedded model lists: weights, adapters, projectors and drafters.
/// A file taken `from` another entry is counted with that entry.
pub fn pinned_gguf_fingerprints() -> Result<BTreeSet<String>, ModelError> { let mut models = Vec::new();
    for raw in [EMBEDDED_MODELS_JSON, WINDOWS_MODELS_JSON] { models.extend(serde_json::from_str::<RawManifest>(raw).map_err(|e| ModelError::Manifest(e.to_string()))?.models); }
    let gguf = |p: &str| p.to_ascii_lowercase().ends_with(".gguf");
    Ok(models.iter().flat_map(|m| m.files.iter().filter(|f| f.from.is_none() && gguf(&f.path)).map(|f| f.sha256.as_str())
        .chain(m.drafters.iter().filter(|d| gguf(&d.path)).map(|d| d.sha256.as_str()))).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase).collect()) }
fn resolve_adapter(
    name: &str,
    by_name: &HashMap<&str, &RawManifestModel>,
) -> Result<AdapterSpec, ModelError> {
    let entry = by_name
        .get(name)
        .ok_or_else(|| ModelError::Manifest(format!("unknown adapter '{name}'")))?;
    let file = resolve_manifest_files(entry, by_name)?
        .into_iter()
        .next()
        .ok_or_else(|| ModelError::Manifest(format!("adapter '{name}' has no file")))?;
    Ok(AdapterSpec {
        id: entry.name.clone(),
        repo: entry.repo.clone(),
        file,
        scale: entry.scale,
    })
}
fn spec_from_manifest_entry(
    entry: &RawManifestModel,
    by_name: &HashMap<&str, &RawManifestModel>,
) -> Result<CatalogModelSpec, ModelError> {
    let files = resolve_manifest_files(entry, by_name)?;
    let is_gguf = files.iter().any(ModelFileSpec::is_weights_gguf);
    let has_mmproj = files.iter().any(ModelFileSpec::is_mmproj);
    let total_bytes = if entry.total_bytes > 0 {
        entry.total_bytes
    } else {
        files.iter().map(|f| f.size).sum()
    };
    let answers = entry.answers.as_ref();
    let declared_license = raw_declared_license(entry.license.as_deref());
    let engine = entry
        .engine
        .clone()
        .unwrap_or_else(|| if is_gguf { "llama.cpp" } else { "mlx" }.into());
    Ok(CatalogModelSpec {
        id: entry.name.clone(),
        manifest_name: entry.name.clone(),
        display_name: answers
            .and_then(|a| a.label.clone())
            .unwrap_or_else(|| entry.name.clone()),
        role: ModelRole::Everyday,
        role_title: "Everyday".into(),
        catalog_category: CatalogCategory::EverydayAgentic,
        summary: entry.role.clone(),
        repo: entry.repo.clone(),
        revision: entry.revision.clone(),
        license: declared_license.clone().unwrap_or_else(|| "unspecified".into()),
        declared_license,
        engine,
        is_gguf,
        has_mmproj,
        total_bytes,
        memory_gib: answers.and_then(|a| a.memory_gib).unwrap_or(10.0),
        context_tokens: answers.and_then(|a| a.context_tokens).unwrap_or(19_456),
        files,
        unfiltered_lora: None,
        min_engine_build: entry.min_engine_build,
        drafters: entry.drafters.clone(),
    })
}

pub fn find_curated_model(
    id_or_manifest_name: &str,
    override_path: Option<&Path>,
) -> Result<CatalogModelSpec, ModelError> {
    let needle = id_or_manifest_name.trim();
    if let Some(found) = load_curated_catalog(override_path)?
        .into_iter()
        .find(|m| m.id == needle || m.manifest_name == needle)
    {
        return Ok(found);
    }
    let raw = match override_path {
        Some(path) if path.is_file() => fs::read_to_string(path)?,
        _ => EMBEDDED_MODELS_JSON.to_string(),
    };
    let mut manifest: RawManifest =
        serde_json::from_str(&raw).map_err(|e| ModelError::Manifest(e.to_string()))?;
    let windows: RawManifest =
        serde_json::from_str(WINDOWS_MODELS_JSON).map_err(|e| ModelError::Manifest(e.to_string()))?;
    manifest.models.extend(windows.models);
    let by_name: HashMap<&str, &RawManifestModel> =
        manifest.models.iter().map(|m| (m.name.as_str(), m)).collect();
    if let Some(entry) = by_name.get(needle).copied().filter(|m| m.answers.is_some()) {
        return spec_from_manifest_entry(entry, &by_name);
    }
    Err(ModelError::NotFound(needle.into()))
}
fn resolve_manifest_files(entry: &RawManifestModel, by_name: &HashMap<&str, &RawManifestModel>,) -> Result<Vec<ModelFileSpec>, ModelError> { entry.files.iter().map(|f| {
            validate_relative_model_path(&f.path)?; let src = match f.from.as_deref() { Some(from_name) => *by_name.get(from_name).ok_or_else(|| {
                    ModelError::Manifest(format!("file '{}' references unknown source model '{from_name}'", f.path)) })?, None => entry, }; Ok(ModelFileSpec { path: f.path.clone(),
                remote_path: f.remote_path.clone().unwrap_or_else(|| f.path.clone()), source_repo: src.repo.clone(), source_revision: src.revision.clone(), size: f.size,
                sha256: f.sha256.to_ascii_lowercase(), }) }).collect() }
pub fn is_safe_model_id(model_id: &str) -> bool { !model_id.is_empty() && model_id.len() <= 96 && !model_id.starts_with('.')
        && !model_id.contains("..") && model_id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) }
fn validate_relative_model_path(rel: &str) -> Result<(), ModelError> { let path = Path::new(rel); if rel.trim().is_empty() || rel.starts_with(['/', '\\']) || rel.contains('\\')
        || path.is_absolute() || !path.components().all(|c| matches!(c, Component::Normal(_))) { return Err(ModelError::UnsafePath(rel.into())); } Ok(()) }
pub fn default_models_dir(data_dir: &Path) -> PathBuf { data_dir.join("models") }
pub fn scan_installed_models(models_dir: &Path, override_manifest: Option<&Path>) -> Result<Vec<InstalledModelStatus>, ModelError> {
    Ok(load_curated_catalog(override_manifest)?.into_iter().map(|spec| inspect_model_on_disk(models_dir, spec)).collect()) }
pub fn scan_all_installed_models(models_dir: &Path, override_manifest: Option<&Path>) -> Result<Vec<InstalledModelStatus>, ModelError> {
    let mut out = scan_installed_models(models_dir, override_manifest)?;
    let seen: HashSet<String> = out.iter().map(|s| s.spec.manifest_name.clone()).collect();
    let raw = match override_manifest { Some(p) if p.is_file() => fs::read_to_string(p)?, _ => EMBEDDED_MODELS_JSON.to_string() };
    if let Ok(manifest) = serde_json::from_str::<RawManifest>(&raw) {
        let by_name: HashMap<&str, &RawManifestModel> = manifest.models.iter().map(|m| (m.name.as_str(), m)).collect();
        for e in manifest.models.iter().filter(|m| m.answers.is_some() && !seen.contains(&m.name) && models_dir.join(&m.name).is_dir()) {
            if let Ok(spec) = spec_from_manifest_entry(e, &by_name) {
                out.push(inspect_model_on_disk(models_dir, spec));
            }
        }
    }
    Ok(out)
}
pub fn installed_model_dir(models_dir: &Path, spec: &CatalogModelSpec) -> PathBuf { let primary = models_dir.join(&spec.id); let fallback = models_dir.join(&spec.manifest_name);
    if !primary.is_dir() && fallback.is_dir() { fallback } else { primary } }
fn verify_all_files(dir: &Path, files: &[ModelFileSpec]) -> Result<(), ModelError> { for file in files { if !verify_file_sha256(&dir.join(&file.path), &file.sha256, file.size)? {
            return Err(ModelError::ModifiedModel(file.path.clone())); } } Ok(()) }
/// Verifies every required file (rejecting empty lists, unsafe paths, symlinks, size mismatches,
/// and SHA-256 mismatches) and mints an authoritative `VerifiedInstallReceipt`.
pub fn verify_and_mint_install_receipt(
    target_id: &str,
    target_dir: &Path,
    files: &[ModelFileSpec],
) -> Result<VerifiedInstallReceipt, ModelError> {
    verify_and_mint_receipt_inner(target_id, target_dir, files, None)
}
fn verify_and_mint_receipt_inner(
    target_id: &str,
    target_dir: &Path,
    files: &[ModelFileSpec],
    cancel: Option<&AtomicBool>,
) -> Result<VerifiedInstallReceipt, ModelError> {
    if !is_safe_model_id(target_id) {
        return Err(ModelError::UnsafePath(target_id.into()));
    }
    if files.is_empty() {
        return Err(ModelError::Manifest(format!("no required files for '{target_id}'")));
    }
    let (mut verified_files, mut total_bytes) = (Vec::with_capacity(files.len()), 0u64);
    for file in files {
        validate_relative_model_path(&file.path)?;
        let full = target_dir.join(&file.path);
        let sym = fs::symlink_metadata(&full).map_err(|_| ModelError::ModifiedModel(file.path.clone()))?;
        if !sym.file_type().is_file() {
            return Err(ModelError::UnsafePath(file.path.clone()));
        }
        let (actual_size, expected) = (sym.len(), file.sha256.trim().to_ascii_lowercase());
        if (file.size > 0 && actual_size != file.size)
            || expected.len() != 64
            || hex::encode(hash_stream_cancellable(&full, None, false, cancel)?.1.finalize()) != expected
        {
            return Err(ModelError::ModifiedModel(file.path.clone()));
        }
        total_bytes = total_bytes
            .checked_add(actual_size)
            .ok_or_else(|| ModelError::Manifest("verified byte count overflow".into()))?;
        verified_files.push(VerifiedFileRecord {
            path: file.path.clone(),
            size_bytes: actual_size,
            sha256: expected,
        });
    }
    Ok(VerifiedInstallReceipt {
        receipt_id: format!("rcpt-{}", uuid::Uuid::new_v4()),
        target_id: target_id.into(),
        target_dir: target_dir.to_path_buf(),
        files: verified_files,
        total_bytes,
        verified_at: chrono::Utc::now(),
        verifier_version: "cloak-core-v1".into(),
    })
}

pub fn verify_installed_model(models_dir: &Path, spec: &CatalogModelSpec) -> Result<(), ModelError> { verify_all_files(&installed_model_dir(models_dir, spec), &spec.files) }
fn adapter_path(models_dir: &Path, spec: &AdapterSpec) -> PathBuf { models_dir.join(&spec.id).join(&spec.file.path) }
pub fn inspect_adapter_on_disk(models_dir: &Path, spec: AdapterSpec) -> AdapterStatus { let path = adapter_path(models_dir, &spec);
    let partial = fs::metadata(part_file_path(&path)).map_or(0, |m| m.len()); let whole = fs::metadata(&path).ok().filter(|m| m.is_file()).map_or(0, |m| m.len());
    AdapterStatus { installed: whole == spec.file.size, downloaded_bytes: whole.saturating_add(partial), spec } }
pub fn verify_adapter(models_dir: &Path, spec: &AdapterSpec) -> Result<PathBuf, ModelError> { let path = adapter_path(models_dir, spec);
    if verify_file_sha256(&path, &spec.file.sha256, spec.file.size)? { Ok(path) } else { Err(ModelError::ModifiedModel(spec.file.path.clone())) } }
#[derive(Debug, Clone, PartialEq, Serialize)] #[serde(rename_all = "camelCase")] pub struct RewordingModelSpec { pub name: String, pub label: String, pub total_bytes: u64,
    pub cloak_memory_gib: u64, pub context_tokens: u32, pub files: Vec<ModelFileSpec>, pub chat_template_kwargs: String, weights: String, grammar: (String, String), }
impl RewordingModelSpec {
    pub fn dir(&self, models_dir: &Path) -> PathBuf { models_dir.join(&self.name) }
    pub fn pins_grammar(&self, file: &str, grammar: &str) -> bool { self.grammar.0 == file && hex::encode(Sha256::digest(grammar.as_bytes())) == self.grammar.1 } }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct RewordingModelStatus { pub installed: bool, pub downloaded_bytes: u64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum RewordingTier { Standard, Compact }
impl RewordingTier {
    pub const fn recommended(system_ram_gib: Option<u64>, prefer_compact: bool) -> Self { match (prefer_compact, system_ram_gib) { (true, _) => Self::Compact,
            (false, Some(ram)) if ram <= 16 => Self::Compact, _ => Self::Standard, } } }
pub fn rewording_model_for_tier(tier: RewordingTier) -> Result<RewordingModelSpec, ModelError> {
    #[derive(Deserialize)] struct Release { model: String, cloak_memory_gib: u64 } let release: Release = serde_json::from_str(include_str!("../../../../app/release.json"))
        .map_err(|e| ModelError::Manifest(e.to_string()))?; let (target_name, fallback_label, fallback_ctx, memory_gib) = match tier {
        RewordingTier::Standard => (release.model.as_str(), None, None, release.cloak_memory_gib),
        RewordingTier::Compact => ("standin-gguf-grammar", Some("Qwen 3.5 Compact Rewriter (2B Q4)".into()), Some(8192u32), 4u64), }; let manifest: RawManifest =
        serde_json::from_str(EMBEDDED_MODELS_JSON).map_err(|e| ModelError::Manifest(e.to_string()))?; let by_name: HashMap<&str, &RawManifestModel> =
        manifest.models.iter().map(|m| (m.name.as_str(), m)).collect(); let incomplete = || ModelError::Manifest(format!("rewording model '{target_name}' is incomplete"));
    let entry = by_name.get(target_name).ok_or_else(|| ModelError::NotFound(target_name.into()))?; let grammar = entry.grammar.as_ref().ok_or_else(incomplete)?;
    let answers = entry.answers.as_ref(); let label = answers.and_then(|a| a.label.clone()).or(fallback_label).ok_or_else(incomplete)?;
    let context_tokens = answers.and_then(|a| a.context_tokens).or(fallback_ctx).ok_or_else(incomplete)?; let files = resolve_manifest_files(entry, &by_name)?;
    let weights = files.iter().find(|f| f.is_weights_gguf()).ok_or_else(incomplete)?.path.clone(); Ok(RewordingModelSpec { name: entry.name.clone(), label,
        total_bytes: files.iter().map(|f| f.size).sum(), cloak_memory_gib: memory_gib, context_tokens,
        chat_template_kwargs: serde_json::Value::Object(entry.chat_template_context.clone()).to_string(), weights,
        grammar: (grammar.file.clone(), grammar.sha256.to_ascii_lowercase()), files, }) }
pub fn rewording_model() -> Result<RewordingModelSpec, ModelError> { rewording_model_for_tier(RewordingTier::Standard) }
fn saved_checkpoint(path: &Path, size: u64, sha256: Option<&str>) -> Option<ParallelCheckpoint> {
    let saved: ParallelCheckpoint = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (saved.total_bytes == size
        && sha256.is_none_or(|digest| saved.sha256.eq_ignore_ascii_case(digest))
        && is_valid_checkpoint_bounds(&saved))
    .then_some(saved)
}

pub fn partial_downloaded_bytes(part_path: &Path, max_size: u64) -> u64 {
    resumable_bytes(part_path, max_size, None)
}

fn resumable_bytes(part_path: &Path, size: u64, sha256: Option<&str>) -> u64 {
    let Ok(meta) = fs::metadata(part_path) else { return 0 };
    if !meta.is_file() || meta.len() > size {
        return 0;
    }
    let checkpoint = checkpoint_file_path(part_path);
    if !checkpoint.exists() {
        return meta.len();
    }
    if meta.len() != size {
        return 0;
    }
    saved_checkpoint(&checkpoint, size, sha256)
        .map_or(0, |saved| saved.segments.iter().map(|s| s.completed).sum())
}
pub fn inspect_rewording_model(models_dir: &Path, spec: &RewordingModelSpec) -> RewordingModelStatus { let dir = spec.dir(models_dir);
    let mut status = RewordingModelStatus { installed: true, downloaded_bytes: 0 }; for file in &spec.files { let path = dir.join(&file.path);
        let done = if fs::metadata(&path).ok().filter(|m| m.is_file()).is_some_and(|m| m.len() == file.size) { file.size
        } else { status.installed = false; partial_downloaded_bytes(&part_file_path(&path), file.size) }; status.downloaded_bytes = status.downloaded_bytes.saturating_add(done); }
    status }
pub fn verify_rewording_model(models_dir: &Path, spec: &RewordingModelSpec) -> Result<PathBuf, ModelError> { let dir = spec.dir(models_dir); verify_all_files(&dir, &spec.files)?;
    Ok(dir.join(&spec.weights)) }
pub fn inspect_model_on_disk(models_dir: &Path, spec: CatalogModelSpec) -> InstalledModelStatus {
    let unfiltered = spec.unfiltered_lora.clone().map(|a| inspect_adapter_on_disk(models_dir, a)); let model_dir = installed_model_dir(models_dir, &spec);
    let (mut installed_bytes, mut partial_bytes, mut has_partials) = (0u64, 0u64, false); let mut all_present = !spec.files.is_empty(); let (mut weights_path, mut mmproj_path) = (None, None);
    for file in &spec.files { let candidate = model_dir.join(&file.path); let part = part_file_path(&candidate); let ckpt = checkpoint_file_path(&part);
        if part.is_file() || ckpt.is_file() {
            has_partials = true;
            partial_bytes = partial_bytes.saturating_add(resumable_bytes(&part, file.size, Some(&file.sha256)));
        }
        match fs::metadata(&candidate) {
            Ok(meta) if meta.is_file() => {
                if file.size > 0 && meta.len() != file.size {
                    has_partials = true;
                    all_present = false;
                    continue;
                }
                installed_bytes = installed_bytes.saturating_add(meta.len());
                if file.is_weights_gguf() && weights_path.is_none() { weights_path = Some(candidate);
                } else if file.is_mmproj() && mmproj_path.is_none() { mmproj_path = Some(candidate); } } _ => all_present = false, } } InstalledModelStatus { spec,
        installed: all_present, installed_bytes, partial_bytes, has_partials: !all_present && has_partials, weights_path: all_present.then_some(weights_path).flatten(),
        mmproj_path: all_present.then_some(mmproj_path).flatten(), unfiltered, } }
pub async fn download_model_files<F: FnMut(ModelDownloadProgress)>(models_dir: &Path, spec: &CatalogModelSpec, progress_cb: F,) -> Result<InstalledModelStatus, ModelError> {
    download_model_files_from_base(models_dir, spec, DEFAULT_HUGGINGFACE_BASE_URL, &local_weight_search_roots(models_dir), progress_cb).await }
pub async fn download_model_files_from_base<F: FnMut(ModelDownloadProgress)>(models_dir: &Path, spec: &CatalogModelSpec, base_url: &str, reuse_roots: &[PathBuf], progress_cb: F,
) -> Result<InstalledModelStatus, ModelError> { download_files_from_base(models_dir, &spec.id, &spec.files, base_url, reuse_roots, progress_cb).await?;
    Ok(inspect_model_on_disk(models_dir, spec.clone())) }
pub async fn download_files<F: FnMut(ModelDownloadProgress)>(models_dir: &Path, id: &str, files: &[ModelFileSpec], progress_cb: F,) -> Result<(), ModelError> {
    download_files_from_base(models_dir, id, files, DEFAULT_HUGGINGFACE_BASE_URL, &local_weight_search_roots(models_dir), progress_cb).await }
fn model_download_lock(target_dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(g.entry(key).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))))
}
fn model_progress(
    id: &str,
    path: &str,
    idx: (usize, usize),
    f: (u64, u64),
    ov: (u64, u64),
    phase: ModelDownloadPhase,
) -> ModelDownloadProgress {
    ModelDownloadProgress {
        model_id: id.into(),
        file_path: path.into(),
        file_index: idx.0,
        total_files: idx.1,
        file_bytes_downloaded: f.0,
        file_total_bytes: if f.1 > 0 { f.1.max(f.0) } else { 0 },
        overall_bytes_downloaded: ov.0,
        overall_total_bytes: if ov.1 > 0 { ov.1.max(ov.0) } else { 0 },
        reused: phase == ModelDownloadPhase::ReusingCache && f.1 > 0 && f.0 == f.1,
        phase,
    }
}
async fn await_cancellable<T>(
    cancel: Option<&AtomicBool>,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, ModelError> {
    let Some(flag) = cancel else {
        return Ok(fut.await);
    };
    tokio::pin!(fut);
    loop {
        if flag.load(Ordering::SeqCst) {
            return Err(ModelError::Cancelled);
        }
        tokio::select! { biased; val = &mut fut => return Ok(val), _ = tokio::time::sleep(Duration::from_millis(50)) => {} }
    }
}
async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ModelError> + Send + 'static,
) -> Result<T, ModelError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| ModelError::Download { path: "worker".into(), detail: e.to_string() })?
}
fn hash_stream_cancellable(
    path: &Path,
    max_len: Option<u64>,
    sync_first: bool,
    cancel: Option<&AtomicBool>,
) -> Result<(u64, Sha256), ModelError> {
    if is_cancelled(cancel) {
        return Err(ModelError::Cancelled);
    }
    if sync_first {
        OpenOptions::new().read(true).write(true).open(path)?.sync_all()?;
    }
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if max_len.is_some() && e.kind() == io::ErrorKind::NotFound => return Ok((0, Sha256::new())),
        Err(e) => return Err(e.into()),
    };
    let len = file.metadata()?.len();
    if max_len.is_some_and(|m| m == 0 || len == 0 || len > m) {
        return Ok((0, Sha256::new()));
    }
    let (mut hasher, mut buf, mut total) = (Sha256::new(), vec![0u8; 1 << 20], 0u64);
    loop {
        if is_cancelled(cancel) {
            return Err(ModelError::Cancelled);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hasher))
}
/// Downloads pinned model files using up to 8 parallel HTTP Range streams when a file meets
/// `parallel_threshold` (default 32 MiB) and the server confirms `Accept-Ranges: bytes`.
#[allow(clippy::too_many_arguments)]
pub async fn download_files_with_cancel<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    base_url: &str,
    reuse_roots: &[PathBuf],
    parallel_threshold: u64,
    cancel: Option<Arc<AtomicBool>>,
    mut progress_cb: F,
) -> Result<(), ModelError> {
    if !is_safe_model_id(id) {
        return Err(ModelError::UnsafePath(id.into()));
    }
    let target_dir = models_dir.join(id);
    make_owner_only_dir(&target_dir)?;
    let (total_files, overall_total_bytes) = (files.len(), files.iter().map(|f| f.size).sum::<u64>());
    let lock = model_download_lock(&target_dir);
    let owner = Arc::new(match Arc::clone(&lock).try_lock_owned() {
        Ok(g) => g,
        Err(_) => {
            if let Some(f0) = files.first() {
                let (ov, phase) = ((0, overall_total_bytes), ModelDownloadPhase::WaitingForLock);
                progress_cb(model_progress(id, &f0.path, (0, total_files), (0, f0.size), ov, phase));
            }
            await_cancellable(cancel.as_deref(), lock.lock_owned()).await?
        }
    });
    let client = crate::build_https_download_client(Duration::from_secs(30), None, Some("curl/8.7.1"), None)
        .map_err(|e| ModelError::Download { path: id.into(), detail: e.to_string() })?;
    let mut completed_bytes: u64 = 0;
    for (idx, file) in files.iter().enumerate() {
        if is_cancelled(cancel.as_deref()) {
            return Err(ModelError::Cancelled);
        }
        validate_relative_model_path(&file.path)?;
        let dest = target_dir.join(&file.path);
        if let Some(parent) = dest.parent() {
            make_owner_only_dir(parent)?;
        }
        let expected_sha = file.sha256.trim().to_ascii_lowercase();
        let in_place = if expected_sha.len() == 64
            && fs::symlink_metadata(&dest)
                .ok()
                .is_some_and(|m| m.file_type().is_file() && (file.size == 0 || m.len() == file.size))
        {
            let ov = (completed_bytes, overall_total_bytes);
            progress_cb(model_progress(
                id,
                &file.path,
                (idx, total_files),
                (0, file.size),
                ov,
                ModelDownloadPhase::Verifying,
            ));
            let (p_bg, c_bg) = (dest.clone(), cancel.clone());
            match run_blocking(move || hash_stream_cancellable(&p_bg, None, false, c_bg.as_deref())).await {
                Ok((_, h)) => hex::encode(h.finalize()) == expected_sha,
                Err(ModelError::Cancelled) => return Err(ModelError::Cancelled),
                Err(_) => false,
            }
        } else {
            false
        };
        let initial = model_progress(
            id,
            &file.path,
            (idx, total_files),
            (0, file.size),
            (completed_bytes, overall_total_bytes),
            ModelDownloadPhase::Downloading,
        );
        let reused = !in_place
            && reuse_local_copy_cancellable(
                file,
                &dest,
                reuse_roots,
                &initial,
                cancel.clone(),
                &mut progress_cb,
                owner.clone(),
            )
            .await?;
        let part_path = part_file_path(&dest);
        let ckpt_path = checkpoint_file_path(&part_path);
        if in_place || reused {
            if reused {
                let _ = fs::remove_file(&part_path);
                let _ = fs::remove_file(&ckpt_path);
            }
            completed_bytes = completed_bytes.saturating_add(file.size);
            let phase = if reused { ModelDownloadPhase::ReusingCache } else { ModelDownloadPhase::Verifying };
            let ov = (completed_bytes, overall_total_bytes);
            progress_cb(model_progress(id, &file.path, (idx, total_files), (file.size, file.size), ov, phase));
            continue;
        }
        let url = file.download_url(base_url);
        let has_ckpt = ckpt_path.is_file();
        let legacy_part = part_path.is_file() && !has_ckpt;
        let use_parallel = if !legacy_part && file.size >= parallel_threshold {
            // Show the network wait even when the server stalls on the range probe.
            let saved = if has_ckpt { resumable_bytes(&part_path, file.size, Some(&file.sha256)) } else { 0 };
            progress_cb(ModelDownloadProgress {
                file_bytes_downloaded: saved,
                overall_bytes_downloaded: completed_bytes.saturating_add(saved),
                ..initial.clone()
            });
            match probe_range_support(&client, &url, file.size, has_ckpt, cancel.as_deref()).await {
                RangeProbe::Supported => true,
                RangeProbe::Unsupported => false,
                RangeProbe::Retryable(detail) => {
                    if is_cancelled(cancel.as_deref()) {
                        return Err(ModelError::Cancelled);
                    }
                    return Err(ModelError::Download { path: file.path.clone(), detail });
                }
            }
        } else {
            false
        };
        let downloaded = if use_parallel {
            download_parallel_ranges(
                &url,
                &part_path,
                &ckpt_path,
                file,
                id,
                idx,
                total_files,
                completed_bytes,
                overall_total_bytes,
                cancel.clone(),
                &mut progress_cb,
            )
            .await?
        } else {
            if is_cancelled(cancel.as_deref()) {
                return Err(ModelError::Cancelled);
            }
            stream_verified_file(&client, &url, &part_path, file, initial, cancel.clone(), &mut progress_cb)
                .await?
        };
        set_owner_only_file_permissions(&part_path)?;
        #[cfg(windows)]
        if dest.exists() {
            let _ = fs::remove_file(&dest);
        }
        fs::rename(&part_path, &dest)?;
        let _ = fs::remove_file(&ckpt_path);
        completed_bytes = completed_bytes.saturating_add(downloaded);
    }
    Ok(())
}
/// Downloads pinned model files and mints a trusted `VerifiedInstallReceipt` only after every file
/// is finalized and verified on disk.
#[allow(clippy::too_many_arguments)]
pub async fn download_files_verified_with_cancel<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    base_url: &str,
    reuse_roots: &[PathBuf],
    parallel_threshold: u64,
    cancel: Option<Arc<AtomicBool>>,
    mut progress_cb: F,
) -> Result<VerifiedInstallReceipt, ModelError> {
    if !is_safe_model_id(id) {
        return Err(ModelError::UnsafePath(id.into()));
    }
    let Some(last) = files.last() else {
        return Err(ModelError::Manifest(format!("no required files for '{id}'")));
    };
    download_files_with_cancel(
        models_dir,
        id,
        files,
        base_url,
        reuse_roots,
        parallel_threshold,
        cancel.clone(),
        &mut progress_cb,
    )
    .await?;
    let (id_bg, dir_bg, files_bg) = (id.to_owned(), models_dir.join(id), files.to_vec());
    let overall: u64 = files.iter().map(|f| f.size).sum();
    let idx = (files.len().saturating_sub(1), files.len());
    progress_cb(model_progress(
        id,
        &last.path,
        idx,
        (last.size, last.size),
        (overall, overall),
        ModelDownloadPhase::Verifying,
    ));
    run_blocking(move || verify_and_mint_receipt_inner(&id_bg, &dir_bg, &files_bg, cancel.as_deref())).await
}

async fn download_files_from_base<F: FnMut(ModelDownloadProgress)>(models_dir: &Path, id: &str, files: &[ModelFileSpec], base_url: &str, reuse_roots: &[PathBuf], progress_cb: F,
) -> Result<(), ModelError> { download_files_with_cancel(models_dir, id, files, base_url, reuse_roots, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, None, progress_cb,).await }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] struct SegmentCheckpoint { start: u64, end: u64, completed: u64 }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] struct ParallelCheckpoint { total_bytes: u64, sha256: String, segments: Vec<SegmentCheckpoint> }
fn checkpoint_file_path(part_path: &Path) -> PathBuf { let mut name = part_path.as_os_str().to_os_string(); name.push(".json"); PathBuf::from(name) }
enum RangeProbe {
    Supported,
    Unsupported,
    Retryable(String),
}
async fn probe_range_support(
    client: &reqwest::Client, url: &str, expected_size: u64, has_ckpt: bool, cancel: Option<&AtomicBool>,
) -> RangeProbe {
    if is_cancelled(cancel) { return RangeProbe::Retryable("cancelled".into()); }
    let r = match await_cancellable(cancel, client.head(url).send()).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return RangeProbe::Retryable(e.to_string()),
        Err(_) => return RangeProbe::Retryable("cancelled".into()),
    };
    let status = r.status();
    if status.is_success() {
        let accepts = r.headers().get(reqwest::header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
        let len_ok = r.headers().get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()) == Some(expected_size);
        return if accepts && len_ok { RangeProbe::Supported } else { RangeProbe::Unsupported };
    }
    if status == reqwest::StatusCode::METHOD_NOT_ALLOWED || status == reqwest::StatusCode::NOT_IMPLEMENTED {
        return RangeProbe::Unsupported;
    }
    if status == reqwest::StatusCode::REQUEST_TIMEOUT || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error() || has_ckpt
    {
        return RangeProbe::Retryable(format!("HTTP {status} probing byte ranges"));
    }
    RangeProbe::Unsupported
}
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::SeqCst))
}
fn parse_content_range(header: &str) -> Option<(u64, u64, u64)> { let (range, total) = header.trim().strip_prefix("bytes ")?.split_once('/')?; let (s, e) = range.split_once('-')?;
    Some((s.parse().ok()?, e.parse().ok()?, total.parse().ok()?)) }
fn is_valid_checkpoint_bounds(ckpt: &ParallelCheckpoint) -> bool {
    if ckpt.total_bytes == 0 || ckpt.segments.is_empty() { return false; }
    let mut expected_pos = 0u64;
    for s in &ckpt.segments {
        if s.start != expected_pos || s.start > s.end || s.end >= ckpt.total_bytes || s.completed > (s.end - s.start + 1) { return false; }
        let Some(next) = s.end.checked_add(1) else { return false };
        expected_pos = next;
    }
    expected_pos == ckpt.total_bytes
}
fn load_or_init_checkpoint(part_path: &Path, ckpt_path: &Path, file: &ModelFileSpec) -> io::Result<ParallelCheckpoint> {
    if part_path.is_file() && fs::metadata(part_path).is_ok_and(|m| m.len() == file.size)
        && let Some(saved) = saved_checkpoint(ckpt_path, file.size, Some(&file.sha256))
    {
        return Ok(saved);
    }
    File::create(part_path)?.set_len(file.size)?; let n = PARALLEL_DOWNLOAD_STREAMS.min(file.size.max(1) as usize).max(1); let step = file.size.div_ceil(n as u64);
    let (mut segments, mut pos) = (Vec::with_capacity(n), 0u64); while pos < file.size { let end = (pos.saturating_add(step) - 1).min(file.size - 1);
        segments.push(SegmentCheckpoint { start: pos, end, completed: 0 }); pos = end.saturating_add(1); }
    let ckpt = ParallelCheckpoint { total_bytes: file.size, sha256: file.sha256.to_ascii_lowercase(), segments };
    write_owner_only_atomically(ckpt_path, &serde_json::to_vec(&ckpt).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?)?; Ok(ckpt) }
#[allow(clippy::too_many_arguments)] async fn download_parallel_ranges<F: FnMut(ModelDownloadProgress)>(
    url: &str, part_path: &Path, ckpt_path: &Path, file: &ModelFileSpec, model_id: &str, file_index: usize, total_files: usize, completed_before: u64, overall_total_bytes: u64,
    cancel: Option<Arc<AtomicBool>>, progress_cb: &mut F,) -> Result<u64, ModelError> { let ckpt = load_or_init_checkpoint(part_path, ckpt_path, file)?;
    let total_counter = Arc::new(AtomicU64::new(ckpt.segments.iter().map(|s| s.completed).sum()));
    let seg_progress: Vec<Arc<AtomicU64>> = ckpt.segments.iter().map(|s| Arc::new(AtomicU64::new(s.completed))).collect();
    let emit = |cb: &mut F, done: u64| {
        cb(model_progress(
            model_id, &file.path, (file_index, total_files), (done, file.size),
            (completed_before.saturating_add(done), overall_total_bytes), ModelDownloadPhase::Downloading,
        ));
    };
    let mut handles = Vec::with_capacity(ckpt.segments.len());
    for (i, seg) in ckpt.segments.iter().enumerate() { if seg.completed > seg.end - seg.start { continue; } let (url_s, part_p, fp, total, req_start, seg_end) = (
            url.to_string(), part_path.to_path_buf(), file.path.clone(), file.size, seg.start + seg.completed, seg.end,);
        let (sa, ga, cf) = (Arc::clone(&seg_progress[i]), Arc::clone(&total_counter), cancel.clone());
        handles.push(tokio::spawn(async move {
            let dl_err = |d: String| ModelError::Download { path: fp.clone(), detail: d };
            let map_transport = |e: reqwest::Error| {
                if is_cancelled(cf.as_deref()) { ModelError::Cancelled } else { dl_err(e.to_string()) }
            };
            if is_cancelled(cf.as_deref()) { return Err(ModelError::Cancelled); }
            let client = crate::build_https_download_client(
                Duration::from_secs(30), None, Some("curl/8.7.1"), Some(1),
            ).map_err(|e| dl_err(e.to_string()))?;
            let mut resp = client
                .get(&url_s)
                .header(reqwest::header::RANGE, format!("bytes={req_start}-{seg_end}"))
                .send()
                .await
                .map_err(map_transport)?;
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                let code = resp.status();
                return Err(dl_err(format!("expected HTTP 206 for {req_start}-{seg_end}, got {code}")));
            }
            let got_range = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);
            if got_range != Some((req_start, seg_end, total)) {
                return Err(dl_err(format!("mismatched Content-Range for {req_start}-{seg_end}/{total}")));
            }
            let mut out = OpenOptions::new().write(true).open(&part_p)?;
            out.seek(SeekFrom::Start(req_start))?;
            let (mut written, expected_rem) = (0u64, seg_end - req_start + 1);
            while let Some(chunk) = resp.chunk().await.map_err(map_transport)? {
                if is_cancelled(cf.as_deref()) {
                    out.flush()?;
                    return Err(ModelError::Cancelled);
                }
                if written.saturating_add(chunk.len() as u64) > expected_rem {
                    return Err(dl_err("segment overflow".into()));
                }
                out.write_all(&chunk)?;
                let n = chunk.len() as u64;
                written += n;
                sa.fetch_add(n, Ordering::Release);
                ga.fetch_add(n, Ordering::Release);
            }
            out.flush()?;
            if written != expected_rem {
                return Err(dl_err(format!("truncated segment: {written}/{expected_rem}")));
            }
            Ok::<(), ModelError>(())
        }));
    }
    struct AbortOnDrop(Vec<tokio::task::JoinHandle<Result<(), ModelError>>>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            for h in &self.0 { h.abort(); }
        }
    }
    let mut handles_guard = AbortOnDrop(handles);
    let mut last_ckpt = Instant::now();
    let save_ckpt = |base: &ParallelCheckpoint, counters: &[Arc<AtomicU64>]| -> Result<(), ModelError> {
        let segments = base
            .segments
            .iter()
            .zip(counters)
            .map(|(s, c)| SegmentCheckpoint {
                start: s.start,
                end: s.end,
                completed: c.load(Ordering::Acquire),
            })
            .collect();
        let updated = ParallelCheckpoint { total_bytes: base.total_bytes, sha256: base.sha256.clone(), segments };
        let b = serde_json::to_vec(&updated).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        write_owner_only_atomically(ckpt_path, &b)?;
        Ok(())
    };
    let mut saved_nonzero_ckpt = ckpt.segments.iter().any(|s| s.completed > 0);
    let mut early_err: Option<ModelError> = None;
    let mut was_cancelled = false;
    while handles_guard.0.iter().any(|h| !h.is_finished()) {
        if is_cancelled(cancel.as_deref()) {
            was_cancelled = true;
            break;
        }
        let done = total_counter.load(Ordering::Acquire).min(file.size);
        if done > 0 { emit(progress_cb, done); }
        let due = last_ckpt.elapsed() >= Duration::from_secs(1)
            || (!saved_nonzero_ckpt && done > 0 && last_ckpt.elapsed() >= Duration::from_millis(250));
        if due {
            if let Err(err) = save_ckpt(&ckpt, &seg_progress) {
                early_err = Some(err);
                break;
            }
            if done > 0 { saved_nonzero_ckpt = true; }
            last_ckpt = Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Abort only unfinished handles, then drain/join EVERY writer before saving the checkpoint
    // so no worker writes past the recorded offset or retains a file handle on resume.
    if was_cancelled || early_err.is_some() {
        for h in &handles_guard.0 {
            if !h.is_finished() { h.abort(); }
        }
    }
    let mut first_non_cancel_err: Option<ModelError> = None;
    let mut saw_cancelled_worker = false;
    for h in std::mem::take(&mut handles_guard.0) {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(ModelError::Cancelled)) => { saw_cancelled_worker = true; }
            Ok(Err(e)) => { first_non_cancel_err.get_or_insert(e); }
            Err(e) if e.is_cancelled() && (was_cancelled || early_err.is_some()) => {
                saw_cancelled_worker = true;
            }
            Err(e) => {
                first_non_cancel_err.get_or_insert(ModelError::Download {
                    path: file.path.clone(),
                    detail: e.to_string(),
                });
            }
        }
    }
    if let Err(err) = save_ckpt(&ckpt, &seg_progress) {
        if !ckpt_path.is_file() {
            let _ = fs::remove_file(part_path);
        }
        return Err(early_err.unwrap_or(err));
    }
    if let Some(err) = early_err.or(first_non_cancel_err) {
        return Err(err);
    }
    if was_cancelled || saw_cancelled_worker {
        return Err(ModelError::Cancelled);
    }
    let overall_done = completed_before.saturating_add(file.size);
    progress_cb(model_progress(
        model_id, &file.path, (file_index, total_files), (file.size, file.size),
        (overall_done, overall_total_bytes), ModelDownloadPhase::Verifying,
    ));
    let p_bg = part_path.to_path_buf();
    let actual = hex::encode(run_blocking(move || hash_stream_cancellable(&p_bg, None, true, cancel.as_deref())).await?.1.finalize());
    let expected = file.sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || actual != expected { let _ = fs::remove_file(part_path); let _ = fs::remove_file(ckpt_path);
        return Err(ModelError::ChecksumMismatch { path: file.path.clone(), expected, actual }); } Ok(file.size) }
async fn stream_verified_file<F: FnMut(ModelDownloadProgress)>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    file: &ModelFileSpec,
    initial: ModelDownloadProgress,
    cancel: Option<Arc<AtomicBool>>,
    progress_cb: &mut F,
) -> Result<u64, ModelError> {
    let progress = |done: u64, phase| ModelDownloadProgress {
        phase,
        file_bytes_downloaded: done,
        overall_bytes_downloaded: initial.overall_bytes_downloaded.saturating_add(done),
        ..initial.clone()
    };
    let ckpt_path = checkpoint_file_path(part_path);
    let replace_sparse_ckpt = ckpt_path.is_file();
    let has_partial = !replace_sparse_ckpt
        && file.size > 0
        && fs::metadata(part_path).ok().is_some_and(|m| m.is_file() && m.len() > 0 && m.len() <= file.size);
    let (mut downloaded, mut hasher) = if has_partial {
        progress_cb(progress(0, ModelDownloadPhase::HashingPartial));
        let (p_bg, c_flag, expected) = (part_path.to_path_buf(), cancel.clone(), file.size);
        run_blocking(move || hash_stream_cancellable(&p_bg, Some(expected), false, c_flag.as_deref())).await?
    } else {
        (0, Sha256::new())
    };
    if file.size == 0 || downloaded < file.size {
        progress_cb(progress(downloaded, ModelDownloadPhase::Downloading));
        let mut req = client.get(url);
        if downloaded > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={downloaded}-"));
        }
        let cancel_ref = cancel.as_deref();
        let map_stream_err = |e: reqwest::Error| {
            if is_cancelled(cancel_ref) {
                ModelError::Cancelled
            } else {
                ModelError::Download { path: file.path.clone(), detail: e.to_string() }
            }
        };
        let mut resp = await_cancellable(cancel_ref, req.send()).await?.map_err(map_stream_err)?;
        if !resp.status().is_success() {
            return Err(ModelError::Download {
                path: file.path.clone(),
                detail: format!("HTTP {}", resp.status()),
            });
        }
        if replace_sparse_ckpt && resp.status() != reqwest::StatusCode::OK {
            return Err(ModelError::Download {
                path: file.path.clone(),
                detail: format!("expected HTTP 200 for fallback download, got {}", resp.status()),
            });
        }
        if is_cancelled(cancel_ref) {
            return Err(ModelError::Cancelled);
        }
        let mut out = if downloaded > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            fs::OpenOptions::new().append(true).open(part_path)?
        } else {
            if replace_sparse_ckpt {
                let _ = fs::remove_file(&ckpt_path);
            }
            hasher = Sha256::new();
            let restarted = downloaded > 0;
            downloaded = 0;
            let file = File::create(part_path)?;
            if restarted {
                progress_cb(progress(0, ModelDownloadPhase::Downloading));
            }
            file
        };
        loop {
            let chunk = match await_cancellable(cancel_ref, resp.chunk()).await {
                Ok(res) => res.map_err(map_stream_err)?,
                Err(ModelError::Cancelled) => {
                    let _ = out.flush();
                    return Err(ModelError::Cancelled);
                }
                Err(e) => return Err(e),
            };
            let Some(chunk) = chunk else { break };
            if is_cancelled(cancel_ref) {
                out.flush()?;
                return Err(ModelError::Cancelled);
            }
            out.write_all(&chunk)?;
            hasher.update(&chunk);
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            progress_cb(progress(downloaded, ModelDownloadPhase::Downloading));
        }
        progress_cb(progress(downloaded, ModelDownloadPhase::Verifying));
        out.flush()?;
        out.sync_all()?;
    }
    let digest_hex = hex::encode(hasher.finalize());
    let expected = file.sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || digest_hex != expected {
        let _ = fs::remove_file(part_path);
        return Err(ModelError::ChecksumMismatch { path: file.path.clone(), expected, actual: digest_hex });
    }
    if file.size > 0 && downloaded != file.size {
        let _ = fs::remove_file(part_path);
        return Err(ModelError::Download {
            path: file.path.clone(),
            detail: format!("downloaded byte count mismatch: expected {}, got {downloaded}", file.size),
        });
    }
    Ok(downloaded)
}

pub fn local_weight_search_roots(models_dir: &Path) -> Vec<PathBuf> { let mut roots = Vec::new(); if let Some(h) = user_home_dir() {
        roots.extend([h.join(".cache/huggingface/hub"), h.join(".lmstudio/models"), h.join(".ollama/models/blobs")]);
        #[cfg(target_os = "macos")] roots.push(h.join("Library/Caches/llama.cpp"));
        #[cfg(target_os = "linux")] { if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) { roots.push(PathBuf::from(xdg).join("llama.cpp")); }
            roots.push(h.join(".cache/llama.cpp")); } }
    #[cfg(windows)] if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) { roots.push(PathBuf::from(local).join("llama.cpp")); }
    roots.push(models_dir.to_path_buf()); roots } const REUSE_WALK_LIMIT: usize = 4_000;
async fn reuse_local_copy_cancellable<F: FnMut(ModelDownloadProgress)>(
    file: &ModelFileSpec,
    dest: &Path,
    roots: &[PathBuf],
    initial: &ModelDownloadProgress,
    cancel: Option<Arc<AtomicBool>>,
    progress_cb: &mut F,
    owner: Arc<tokio::sync::OwnedMutexGuard<()>>,
) -> Result<bool, ModelError> {
    if file.size == 0 || roots.is_empty() {
        return Ok(false);
    }
    if is_cancelled(cancel.as_deref()) {
        return Err(ModelError::Cancelled);
    }
    let (f, d, r) = (file.clone(), dest.to_path_buf(), roots.to_vec());
    let candidates =
        tokio::task::spawn_blocking(move || find_reuse_candidates(&f, &r, &d)).await.unwrap_or_default();
    if is_cancelled(cancel.as_deref()) {
        return Err(ModelError::Cancelled);
    }
    if candidates.is_empty() {
        return Ok(false);
    }
    progress_cb(ModelDownloadProgress { phase: ModelDownloadPhase::ReusingCache, ..initial.clone() });
    let (f, d) = (file.clone(), dest.to_path_buf());
    run_blocking(move || {
        // A cancelled task cannot stop a running copy. Keep its destination reserved until cleanup.
        let _owner = owner;
        copy_verified_candidates(&candidates, &f, &d, cancel.as_deref())
    })
    .await
}
/// Public synchronous helper reusing a verified local cached weight file via isolated CoW clone
/// (`clonefile` / `FICLONE`) or full copy, followed by destination SHA-256 verification.
/// Never hard-links from external writable caches so external mutations cannot tamper with Cloak's copy.
pub fn reuse_cached_model_file(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    copy_verified_local_file(file, dest, roots)
}
fn clone_or_copy_isolated(src: &Path, dst: &Path, cancel: Option<&AtomicBool>) -> Result<(), ModelError> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn clonefile(src: *const libc::c_char, dst: *const libc::c_char, flags: u32) -> libc::c_int;
        }
        if let (Ok(cs), Ok(cd)) =
            (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes()))
            && unsafe { clonefile(cs.as_ptr(), cd.as_ptr(), 0) } == 0
        {
            return Ok(());
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        const FICLONE: libc::c_ulong = 0x4004_9409;
        if let (Ok(sf), Ok(df)) = (File::open(src), OpenOptions::new().write(true).create_new(true).open(dst)) {
            if unsafe { libc::ioctl(df.as_raw_fd(), FICLONE as _, sf.as_raw_fd()) } == 0 {
                return Ok(());
            }
            let _ = fs::remove_file(dst);
        }
    }
    let (mut inp, mut out, mut buf) = (File::open(src)?, File::create(dst)?, vec![0u8; 1 << 20]);
    loop {
        if is_cancelled(cancel) {
            drop(out);
            let _ = fs::remove_file(dst);
            return Err(ModelError::Cancelled);
        }
        let n = inp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    Ok(())
}
fn copy_verified_candidates(
    candidates: &[PathBuf],
    file: &ModelFileSpec,
    dest: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<bool, ModelError> {
    let expected = file.sha256.trim().to_ascii_lowercase();
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
        return Ok(false);
    };
    if file.size == 0 || expected.len() != 64 {
        return Ok(false);
    }
    let _ = make_owner_only_dir(parent);
    let sha_ok = |p: &Path| match hash_stream_cancellable(p, None, false, cancel) {
        Ok((_, h)) => Ok(hex::encode(h.finalize()) == expected),
        Err(ModelError::Cancelled) => Err(ModelError::Cancelled),
        Err(_) => Ok(false),
    };
    for candidate in candidates {
        if !sha_ok(candidate)? {
            continue;
        }
        let temp = parent.join(format!(".{}.{}.clone", name.to_string_lossy(), uuid::Uuid::new_v4()));
        // Always isolate into a distinct inode (CoW clone or copy) and verify SHA-256 on the destination.
        let res = clone_or_copy_isolated(candidate, &temp, cancel).and_then(|()| {
            let ok = set_owner_only_file_permissions(&temp).is_ok()
                && sha_ok(&temp)?
                && fs::metadata(&temp).is_ok_and(|m| m.is_file() && m.len() == file.size)
                && fs::rename(&temp, dest).is_ok();
            Ok(ok)
        });
        match res {
            Ok(true) => return Ok(true),
            Err(ModelError::Cancelled) => {
                let _ = fs::remove_file(&temp);
                return Err(ModelError::Cancelled);
            }
            _ => {
                let _ = fs::remove_file(&temp);
            }
        }
    }
    Ok(false)
}
fn copy_verified_local_file(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    if file.size == 0 {
        return false;
    }
    copy_verified_candidates(&find_reuse_candidates(file, roots, dest), file, dest, None).unwrap_or(false)
}

fn find_reuse_candidates(file: &ModelFileSpec, roots: &[PathBuf], dest: &Path) -> Vec<PathBuf> { let hash_name = file.sha256.trim().to_ascii_lowercase();
    let blob_name = format!("sha256-{hash_name}"); let own_name = Path::new(&file.path).file_name(); let is_candidate = |p: &Path| {
        p != dest && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file() && m.len() == file.size) }; let mut found = Vec::new(); for root in roots {
        for direct in [root.join(&blob_name), root.join(&hash_name)] { if is_candidate(&direct) && !found.contains(&direct) { found.push(direct); } }
        let (mut visited, mut pending) = (0usize, vec![root.clone()]); 'walk: while let Some(dir) = pending.pop() { let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() { visited += 1; if visited > REUSE_WALK_LIMIT { break 'walk; } let path = entry.path();
                let Ok(kind) = entry.file_type() else { continue }; if kind.is_dir() { pending.push(path);
                } else if kind.is_file() && is_candidate(&path) && !found.contains(&path) { let name = path.file_name();
                    if name == Some(OsStr::new(&blob_name)) || name == Some(OsStr::new(&hash_name)) || name == own_name { found.insert(0, path); } else { found.push(path); } } } }
    } found }
fn part_file_path(dest: &Path) -> PathBuf { let mut name = dest.as_os_str().to_os_string(); name.push(".part"); PathBuf::from(name) }
fn verify_file_sha256(path: &Path, expected_hex: &str, expected_size: u64) -> io::Result<bool> { let meta = fs::metadata(path)?;
    let expected = expected_hex.trim().to_ascii_lowercase(); if !meta.is_file() || (expected_size > 0 && meta.len() != expected_size) || expected.len() != 64 { return Ok(false); }
    Ok(crate::trust_bundle::sha256_file_hex(path)? == expected) }
pub fn delete_model_files(models_dir: &Path, model_id: &str) -> Result<bool, ModelError> { if !is_safe_model_id(model_id) { return Err(ModelError::UnsafePath(model_id.into())); }
    let dir = models_dir.join(model_id); if !dir.exists() { return Ok(false); } fs::remove_dir_all(&dir)?; Ok(true) }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DeleteModelOutcome { pub removed_files: Vec<String>, pub preserved_sidecars: Vec<String>, pub removed_dir: bool }
pub fn delete_model_preserving_shared_sidecars(models_dir: &Path, model_id: &str, catalog: &[CatalogModelSpec],) -> Result<DeleteModelOutcome, ModelError> {
    if !is_safe_model_id(model_id) { return Err(ModelError::UnsafePath(model_id.into())); }
    let target_spec = catalog.iter().find(|m| m.id == model_id || m.manifest_name == model_id);
    let target_dir = target_spec.map(|s| installed_model_dir(models_dir, s)).unwrap_or_else(|| models_dir.join(model_id)); if !target_dir.exists() {
        return Ok(DeleteModelOutcome { removed_files: Vec::new(), preserved_sidecars: Vec::new(), removed_dir: false }); }
    let (mut shared_shas, mut shared_names) = (HashSet::new(), HashSet::new()); for other in catalog.iter().filter(|o| o.id != model_id && o.manifest_name != model_id) {
        let odir = installed_model_dir(models_dir, other); if !odir.is_dir() { continue; }
        for f in other.files.iter().filter(|f| (f.is_mmproj() || f.is_draft_gguf()) && odir.join(&f.path).is_file()) { shared_shas.insert(f.sha256.to_ascii_lowercase());
            shared_names.insert(f.path.clone()); } for d in &other.drafters { shared_shas.insert(d.sha256.to_ascii_lowercase()); shared_names.insert(d.path.clone()); } }
    let (mut removed_files, mut preserved_sidecars) = (Vec::new(), Vec::new()); for entry in fs::read_dir(&target_dir)? { let entry = entry?;
        let (path, rel) = (entry.path(), entry.file_name().to_string_lossy().into_owned()); if path.is_dir() { fs::remove_dir_all(&path)?; removed_files.push(rel); continue; }
        let low = rel.to_ascii_lowercase(); let is_sidecar = low.ends_with(".gguf") && (low.contains("mmproj") || low.contains("draft"));
        let keep = is_sidecar && (shared_names.contains(&rel) || target_spec.is_some_and(|s| {
            s.files.iter().any(|f| f.path == rel && shared_shas.contains(&f.sha256.to_ascii_lowercase()))
                || s.drafters.iter().any(|d| d.path == rel && shared_shas.contains(&d.sha256.to_ascii_lowercase())) }));
        if keep { preserved_sidecars.push(rel); } else { fs::remove_file(&path)?; removed_files.push(rel); } }
    let removed_dir = preserved_sidecars.is_empty() && fs::remove_dir_all(&target_dir).is_ok(); Ok(DeleteModelOutcome { removed_files, preserved_sidecars, removed_dir }) }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ModelUpdateInfo {
    pub model_id: String, pub repo: String, pub file_path: String, pub installed_sha256: String, pub upstream_sha256: String, pub update_available: bool, pub delta_bytes: u64, }
pub async fn check_model_updates(profile: SecurityProfile, installed: &[InstalledModelStatus], base_url: &str,) -> Result<Vec<ModelUpdateInfo>, ModelError> {
    if !matches!(profile, SecurityProfile::PrivateCloud) { return Err(ModelError::ProfileBlocked(format!("{profile:?} profile forbids clearnet HF model update checks."))); }
    let client = crate::build_https_download_client(Duration::from_secs(15), Some(Duration::from_secs(30)), Some("regents-cloak/0.10"), None)
        .map_err(|e| ModelError::Download { path: "updates".into(), detail: e.to_string() })?;
    #[derive(Deserialize)] struct HfResp { #[serde(default)] sha: Option<String>, #[serde(default)] siblings: Vec<HfSib> }
    #[derive(Deserialize)] struct HfSib { rfilename: String, #[serde(default)] size: Option<u64>, #[serde(default)] lfs: Option<HfLfs> }
    #[derive(Deserialize)] struct HfLfs { sha256: Option<String>, #[serde(default)] size: Option<u64> }
    let (mut cache, mut updates) = (HashMap::<String, (Option<String>, Vec<HfSib>)>::new(), Vec::new());
    for st in installed.iter().filter(|m| m.installed) { let before = updates.len();
        for file in &st.spec.files { if !cache.contains_key(&file.source_repo) {
                let url = format!("{}/api/models/{}?blobs=true", base_url.trim_end_matches('/'), file.source_repo);
                let resp = client.get(&url).send().await.map_err(|e| ModelError::Download { path: file.source_repo.clone(), detail: e.to_string() })?;
                if !resp.status().is_success() { return Err(ModelError::Download { path: file.source_repo.clone(), detail: format!("HTTP {}", resp.status()) }); }
                let parsed: HfResp = resp.json().await.map_err(|e| ModelError::Download { path: file.source_repo.clone(), detail: e.to_string() })?;
                cache.insert(file.source_repo.clone(), (parsed.sha, parsed.siblings)); }
            let sibling = cache[&file.source_repo].1.iter().find(|x| x.rfilename == file.remote_path);
            let lfs = sibling.and_then(|s| s.lfs.as_ref());
            let inst = file.sha256.to_ascii_lowercase();
            // Keep missing comparisons visible to clients, distinct from an empty install list.
            let up = lfs.and_then(|f| f.sha256.as_deref()).map(str::trim)
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or_default().to_ascii_lowercase();
            let avail = !up.is_empty() && up != inst;
            let size = lfs.and_then(|f| f.size).or_else(|| sibling.and_then(|s| s.size)).unwrap_or(file.size);
            updates.push(ModelUpdateInfo { model_id: st.spec.id.clone(), repo: file.source_repo.clone(), file_path: file.path.clone(),
                installed_sha256: inst, upstream_sha256: up, update_available: avail, delta_bytes: if avail { size } else { 0 } });
        }
        if updates[before..].iter().all(|u| u.upstream_sha256.is_empty())
            && let Some((Some(up_sha), _)) = cache.get(&st.spec.repo)
            && up_sha.trim().len() == 40 && up_sha.trim().bytes().all(|b| b.is_ascii_hexdigit()) {
            let (inst, up) = (st.spec.revision.to_ascii_lowercase(), up_sha.trim().to_ascii_lowercase()); let avail = up != inst;
            updates.truncate(before);
            updates.push(ModelUpdateInfo { model_id: st.spec.id.clone(), repo: st.spec.repo.clone(), file_path: "revision".into(),
                installed_sha256: inst, upstream_sha256: up, update_available: avail, delta_bytes: 0 }); } }
    Ok(updates) }
fn model_family_key(id: &str) -> String {
    let low = id.to_ascii_lowercase();
    if low.starts_with("inkling-mini-cyber") {
        return "inkling-mini-cyber".into();
    }
    if low.starts_with("inkling-2-mini") || low.starts_with("inkling-mini") {
        return "inkling-2-mini".into();
    }
    [
        "inkling-2-small",
        "muse-glimmer",
        "mistral-5-nemochonk-flash",
        "mistral-5-nemochonk-nano",
        "mistral-5-nemochonk",
        "nemotron-cascade-3",
        "gemma-4",
        "lfm3",
        "qwen4",
        "qwen38",
        "qwen35",
        "qwen3",
        "smollm2",
    ]
    .iter()
    .find(|p| low.starts_with(**p))
    .map(|p| (*p).into())
    .unwrap_or_else(|| low.split('-').take(2).collect::<Vec<_>>().join("-"))
}
pub fn recommended_for_hardware(
    catalog: &[CatalogModelSpec],
    ram_bytes: u64,
    engine_build: u32,
) -> Vec<CatalogModelSpec> {
    let ram_gib = ram_bytes >> 30;
    let budget_gib = (ram_bytes as f64 / (1024.0 * 1024.0 * 1024.0)) * 0.75;
    let compat: Vec<&CatalogModelSpec> = catalog
        .iter()
        .filter(|m| {
            !m.is_external_decision_runtime()
                && m.catalog_category != CatalogCategory::UncensoredAbliterated
                && m.min_engine_build.is_none_or(|min| engine_build >= min)
                && (m.id != MUSE_GLIMMER_15_Q4_XL || ram_gib >= u64::from(GLIMMER_Q4_MIN_RAM_GIB))
                && (m.id != QWEN4_35B_UD_IQ2_M || ram_gib >= u64::from(QWEN4_IQ2_MIN_RAM_GIB))
                && (m.id != QWEN4_35B_ORA_2_6BPW || ram_gib >= u64::from(QWEN4_IQ2_MIN_RAM_GIB))
                && (m.id != QWEN4_35B_ORA_3_5BPW || ram_gib >= u64::from(QWEN4_IQ2_MIN_RAM_GIB))
                && (m.id != "qwen4-35b-a3b-ud-q3" || ram_gib >= u64::from(QWEN4_Q3_MIN_RAM_GIB))
                && (m.id != INKLING_2_SMALL_IQ2_XXS
                    || ram_gib >= u64::from(INKLING_2_SMALL_MIN_RAM_GIB))
                && (m.id != MISTRAL_5_NEMOCHONK_FLASH_Q2_K
                    || ram_gib >= u64::from(NEMOCHONK_FLASH_MIN_RAM_GIB))
                && (m.id != MISTRAL_5_NEMOCHONK_FLASH_MXFP4
                    || ram_gib >= u64::from(NEMOCHONK_FLASH_MXFP4_MIN_RAM_GIB))
                && (m.id != MISTRAL_5_NEMOCHONK_DMIX_Q3
                    || ram_gib >= u64::from(NEMOCHONK_DMIX_MIN_RAM_GIB))
                && (m.id != QWEN4_35B_BASEQUANT_V1
                    || ram_gib >= u64::from(QWEN4_BASEQUANT_MIN_RAM_GIB))
                && (!m.id.starts_with("mistral-5-nemochonk")
                    || m.id == MISTRAL_5_NEMOCHONK_DMIX_Q3
                    || ram_gib >= u64::from(NEMOCHONK_MIN_RAM_GIB))
                && (m.id != NEMOTRON_CASCADE_3_Q5_0
                    || ram_gib >= u64::from(NEMOTRON_CASCADE_3_Q5_MIN_RAM_GIB))
                && (m.id != NEMOTRON_CASCADE_3_Q5_0_XL
                    || ram_gib >= u64::from(NEMOTRON_CASCADE_3_XL_MIN_RAM_GIB))
                && (m.id != NEMOTRON_CASCADE_3_IQ4_NL
                    || ram_gib >= u64::from(NEMOTRON_CASCADE_3_MIN_RAM_GIB))
                && (m.id != NEMOTRON_CASCADE_3_MLX_4BIT
                    || (cfg!(all(target_os = "macos", target_arch = "aarch64"))
                        && ram_gib >= u64::from(NEMOTRON_CASCADE_3_MIN_RAM_GIB)))
                && (cfg!(all(target_os = "macos", target_arch = "aarch64"))
                    || (!m.engine.eq_ignore_ascii_case("vmlx")
                        && !m.engine.eq_ignore_ascii_case("mlx")))
        })
        .collect();
    let rank = |r: ModelRole| match r {
        ModelRole::Everyday => 0u8,
        ModelRole::CodingTools => 1,
        ModelRole::FastSmall => 2,
        ModelRole::MoreModels => 3,
    };
    let mut best: HashMap<String, &CatalogModelSpec> = HashMap::new();
    for m in compat.iter().copied().filter(|m| m.memory_gib <= budget_gib) {
        best.entry(model_family_key(&m.id))
            .and_modify(|c| {
                let better_role = rank(m.role) < rank(c.role);
                let same_role = rank(m.role) == rank(c.role);
                if better_role
                    || (same_role
                        && (m.memory_gib > c.memory_gib
                            || (m.memory_gib == c.memory_gib && m.total_bytes > c.total_bytes)))
                {
                    *c = m;
                }
            })
            .or_insert(m);
    }
    // Prefer Unsloth UD-Q4_K_XL within the Muse Glimmer family once >=32 GiB is available.
    if let Some(q4) = compat
        .iter()
        .copied()
        .find(|m| m.id == MUSE_GLIMMER_15_Q4_XL && m.memory_gib <= budget_gib)
    {
        best.insert(model_family_key(&q4.id), q4);
    }
    if best.is_empty()
        && let Some(sm) = compat.iter().copied().min_by(|a, b| {
            a.memory_gib
                .partial_cmp(&b.memory_gib)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    {
        best.insert(model_family_key(&sm.id), sm);
    }
    let mut all_picks: Vec<CatalogModelSpec> = best.into_values().cloned().collect();
    all_picks.sort_by(|a, b| {
        rank(a.role)
            .cmp(&rank(b.role))
            .then_with(|| {
                b.memory_gib
                    .partial_cmp(&a.memory_gib)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    // Reserve up to 3 Everyday + 2 CodingTools picks so frontier coding models are never crowded out.
    let mut picks: Vec<CatalogModelSpec> = Vec::with_capacity(5);
    let mut used: Vec<bool> = vec![false; all_picks.len()];
    for (role, cap) in [(ModelRole::Everyday, 3usize), (ModelRole::CodingTools, 2usize)] {
        let mut taken = 0usize;
        for (i, m) in all_picks.iter().enumerate() {
            if !used[i] && m.role == role && taken < cap && picks.len() < 5 {
                used[i] = true;
                picks.push(m.clone());
                taken += 1;
            }
        }
    }
    for (i, m) in all_picks.into_iter().enumerate() {
        if picks.len() >= 5 {
            break;
        }
        if !used[i] {
            picks.push(m);
        }
    }
    picks
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub struct UserModelOverride {
    pub id: String, pub display_name: Option<String>, pub gguf_path: Option<PathBuf>, pub ctx_size: Option<u32>, pub temp: Option<f32>, pub cache_type_k: Option<String>,
    pub cache_type_v: Option<String>, pub spec_draft_model: Option<PathBuf>, pub moe_resident_ratio: Option<f32>, pub pinned: bool, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct UserOverrideDiagnostic { pub line: usize, pub key: String, pub severity: String, pub message: String }
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct UserModelOverridesReport {
    pub path: Option<String>, pub overrides: Vec<UserModelOverride>, pub diagnostics: Vec<UserOverrideDiagnostic>, }
pub fn default_user_overrides_path() -> PathBuf { user_home_dir().map(|h| h.join(".config/regents-cloak/models.user.toml")).unwrap_or_else(|| PathBuf::from("models.user.toml")) }
pub fn load_user_model_overrides(path: &Path) -> UserModelOverridesReport { let mut rep = match fs::read_to_string(path) { Ok(raw) => parse_user_model_overrides_toml(&raw),
        Err(e) if e.kind() == io::ErrorKind::NotFound => UserModelOverridesReport::default(), Err(e) => UserModelOverridesReport { path: None, overrides: Vec::new(),
            diagnostics: vec![UserOverrideDiagnostic { line: 0, key: "file".into(), severity: "error".into(), message: e.to_string() }], }, };
    rep.path = Some(path.to_string_lossy().into_owned()); rep }
pub fn parse_user_model_overrides_toml(raw: &str) -> UserModelOverridesReport { const VALID_KV: &[&str] = &["f16", "bf16", "q8_0", "q5_0", "q5_1", "q4_0", "q4_1"];
    let (mut overrides, mut diagnostics, mut cur): (Vec<UserModelOverride>, Vec<UserOverrideDiagnostic>, Option<UserModelOverride>) = (Vec::new(), Vec::new(), None);
    let mut diag = |line: usize, key: &str, sev: &str, msg: String| diagnostics.push(UserOverrideDiagnostic { line, key: key.into(), severity: sev.into(), message: msg });
    for (i, line) in raw.lines().enumerate() { let ln = i + 1; let t = line.split('#').next().unwrap_or("").trim(); if t.is_empty() { continue; }
        if let Some(sec) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) { if let Some(prev) = cur.take() { overrides.push(prev); }
            let id = sec.trim().strip_prefix("models.").unwrap_or(sec.trim()).trim_matches(['"', '\'']);
            if is_safe_model_id(id) { cur = Some(UserModelOverride { id: id.into(), ..Default::default() }); }
            else { diag(ln, "section", "error", format!("invalid model override section id '{id}'")); } continue; }
        let Some((kr, vr)) = t.split_once('=') else { diag(ln, "syntax", "error", "expected 'key = value'".into()); continue; };
        let Some(e) = cur.as_mut() else { diag(ln, kr.trim(), "error", "assignment before [models.<id>]".into()); continue; };
        let (k, v) = (kr.trim(), vr.trim().trim_matches(['"', '\'']).trim()); match k { "display_name" => e.display_name = Some(v.into()),
            "path" | "gguf_path" => e.gguf_path = Some(PathBuf::from(v)), "spec_draft_model" => e.spec_draft_model = Some(PathBuf::from(v)),
            "pinned" => match v { "true" => e.pinned = true, "false" => e.pinned = false, _ => diag(ln, k, "error", "expected true/false".into()) },
            "ctx_size" => match v.parse::<u32>() { Ok(n) if n >= 512 => e.ctx_size = Some(n), _ => diag(ln, k, "error", "ctx_size must be >= 512".into()) },
            "temp" => match v.parse::<f32>() { Ok(f) if (0.0..=2.0).contains(&f) => e.temp = Some(f), _ => diag(ln, k, "error", "temp must be in [0.0, 2.0]".into()) },
            "moe_resident_ratio" => match v.parse::<f32>() { Ok(r) if r > 0.0 && r <= 1.0 => e.moe_resident_ratio = Some(r), _ => diag(ln, k, "error", "moe_resident_ratio must be in (0.0, 1.0]".into()) },
            "cache_type_k" | "cache_type_v" => { let low = v.to_ascii_lowercase();
                if VALID_KV.contains(&low.as_str()) { if k == "cache_type_k" { e.cache_type_k = Some(low); } else { e.cache_type_v = Some(low); } }
                else { diag(ln, k, "error", format!("unsupported KV cache type '{v}'")); } } unk => diag(ln, unk, "warning", format!("unknown override key '{unk}' ignored")), } }
    if let Some(last) = cur { overrides.push(last); } UserModelOverridesReport { path: None, overrides, diagnostics } }
pub fn detect_gpu_backend() -> GpuBackend {
    #[cfg(target_os = "macos")] { if cfg!(target_arch = "aarch64") { GpuBackend::Metal } else { GpuBackend::CpuAvx2 } }
    #[cfg(windows)] { if probe_windows_dll("nvcuda.dll") { GpuBackend::Cuda } else if probe_windows_dll("vulkan-1.dll") { GpuBackend::Vulkan } else { default_cpu_backend() } }
    #[cfg(target_os = "linux")] { detect_linux_gpu_from_paths(Path::new("/dev/nvidiactl"), Path::new("/dev/kfd"), Path::new("/dev/dri"),
            &[Path::new("/usr/share/vulkan/icd.d"), Path::new("/etc/vulkan/icd.d"), Path::new("/usr/local/share/vulkan/icd.d")], default_cpu_backend(),) }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))] { default_cpu_backend() } }
pub fn detect_linux_gpu_from_paths(nvidia_ctl: &Path, rocm_kfd: &Path, dri_dir: &Path, vulkan_icd_dirs: &[&Path], cpu_fallback: GpuBackend,) -> GpuBackend {
    if nvidia_ctl.exists() { return GpuBackend::Cuda; }
    if rocm_kfd.exists() { return GpuBackend::Rocm; } let has_render = fs::read_dir(dri_dir)
        .ok().is_some_and(|e| e.flatten().any(|f| f.file_name().to_str().is_some_and(|n| n.starts_with("renderD")))); let has_hw_icd = vulkan_icd_dirs.iter().any(|dir| {
        fs::read_dir(dir).ok().is_some_and(|entries| { entries.flatten().any(|e| { e.file_name().to_str().map(str::to_ascii_lowercase).is_some_and(|n| {
                    n.ends_with(".json") && !["lvp", "lavapipe", "llvmpipe", "swiftshader"].iter().any(|sw| n.contains(sw)) }) }) }) });
    if has_render && has_hw_icd { GpuBackend::Vulkan } else { cpu_fallback } }
/// Parses `nvidia-smi --query-gpu=memory.total --format=csv,noheader,nounits` output into total
/// bytes across detected discrete NVIDIA GPUs (supporting both single-GPU and multi-GPU hosts).
pub fn parse_nvidia_smi_vram_bytes(stdout: &str) -> Option<u64> {
    let total_mib: u64 = stdout
        .lines()
        .filter_map(|line| line.trim().parse::<u64>().ok())
        .filter(|&mib| mib > 0)
        .sum();
    (total_mib > 0).then(|| total_mib.saturating_mul(1024 * 1024))
}

#[cfg(any(windows, target_os = "linux"))]
fn detect_nvidia_smi_vram_bytes() -> Option<u64> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| parse_nvidia_smi_vram_bytes(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

#[cfg(windows)]
fn detect_windows_dxgi_vram_bytes() -> Option<u64> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid: [u32; 2],
        flags: u32,
    }
    const IID_IDXGIFACTORY1: Guid = Guid(
        0x770a_ae78,
        0xf26f,
        0x4dba,
        [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    );
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const MS_BASIC_RENDER_VENDOR: u32 = 0x1414;

    let wide: Vec<u16> = OsStr::new("dxgi.dll").encode_wide().chain([0]).collect();
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let proc = unsafe { GetProcAddress(module, c"CreateDXGIFactory1".as_ptr().cast()) };
    let Some(proc) = proc else {
        unsafe { FreeLibrary(module) };
        return None;
    };
    type CreateFactoryFn = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
    let create_factory: CreateFactoryFn = unsafe { std::mem::transmute(proc) };
    let mut factory: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { create_factory(&IID_IDXGIFACTORY1, &mut factory) };
    if hr < 0 || factory.is_null() {
        unsafe { FreeLibrary(module) };
        return None;
    }
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type EnumAdapters1Fn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type GetDesc1Fn = unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> i32;

    let factory_vtbl = unsafe { *(factory as *const *const *const c_void) };
    let enum_adapters1: EnumAdapters1Fn = unsafe { std::mem::transmute(*factory_vtbl.add(12)) };
    let release_factory: ReleaseFn = unsafe { std::mem::transmute(*factory_vtbl.add(2)) };

    let mut discrete_sum: u64 = 0;
    let mut max_any: u64 = 0;
    for idx in 0u32..16 {
        let mut adapter: *mut c_void = std::ptr::null_mut();
        if unsafe { enum_adapters1(factory, idx, &mut adapter) } < 0 || adapter.is_null() {
            break;
        }
        let adapter_vtbl = unsafe { *(adapter as *const *const *const c_void) };
        let get_desc1: GetDesc1Fn = unsafe { std::mem::transmute(*adapter_vtbl.add(10)) };
        let release_adapter: ReleaseFn = unsafe { std::mem::transmute(*adapter_vtbl.add(2)) };
        let mut desc: DxgiAdapterDesc1 = unsafe { std::mem::zeroed() };
        if unsafe { get_desc1(adapter, &mut desc) } >= 0 {
            let is_sw = (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0
                || desc.vendor_id == MS_BASIC_RENDER_VENDOR;
            let bytes = desc.dedicated_video_memory as u64;
            if !is_sw && bytes > 0 {
                max_any = max_any.max(bytes);
                if bytes >= 1024 * 1024 * 1024 {
                    discrete_sum = discrete_sum.saturating_add(bytes);
                }
            }
        }
        unsafe { release_adapter(adapter) };
    }
    unsafe {
        release_factory(factory);
        FreeLibrary(module);
    }
    let best = if discrete_sum > 0 { discrete_sum } else { max_any };
    (best > 0).then_some(best)
}

/// Detects dedicated GPU VRAM across Windows (DXGI + `nvidia-smi` fallback) and Linux
/// (`/sys/class/drm` + `nvidia-smi` fallback for proprietary NVIDIA drivers).
/// Returns `None` on macOS unified memory (resolved via system RAM).
pub fn detect_gpu_vram_bytes() -> Option<u64> {
    #[cfg(windows)]
    {
        detect_windows_dxgi_vram_bytes().or_else(detect_nvidia_smi_vram_bytes)
    }
    #[cfg(target_os = "linux")]
    {
        detect_linux_vram_bytes_in(Path::new("/sys/class/drm"))
            .or_else(detect_nvidia_smi_vram_bytes)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

pub fn detect_linux_vram_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        detect_linux_vram_bytes_in(Path::new("/sys/class/drm"))
            .or_else(detect_nvidia_smi_vram_bytes)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
pub fn detect_linux_vram_bytes_in(drm_sysfs_dir: &Path) -> Option<u64> { fs::read_dir(drm_sysfs_dir).ok()?.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("card") && !n.contains('-')))
        .filter_map(|e| fs::read_to_string(e.path().join("device/mem_info_vram_total")).ok()?.trim().parse::<u64>().ok()).filter(|&b| b > 0).max() }
pub fn detect_system_memory_gib() -> Option<u64> {
    #[cfg(windows)] { use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory; let mut kib = 0u64;
        (unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0).then_some(kib / (1024 * 1024)) }
    #[cfg(target_os = "linux")] { let content = fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = content.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?; Some(kb / (1024 * 1024)) }
    #[cfg(target_os = "macos")] { let out = std::process::Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok()).flatten().map(|b| b / (1024 * 1024 * 1024)) } }
#[cfg(windows)]
fn probe_windows_dll(name: &str) -> bool { use std::os::windows::ffi::OsStrExt; use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW; let wide: Vec<u16> = OsStr::new(name).encode_wide().chain([0]).collect();
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() { return false; }
    unsafe { FreeLibrary(handle); }
    true }
/// Workload owners that may share a verified cloned/reflinked model directory on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelOwnerKind { LocalChat, Darkbloom, Antseed, Malibu, P2pSeeding }

/// Tracks active runtime owners per model ID so eviction/deletion respects cross-workload leases.
#[derive(Debug, Default)]
pub struct ModelEvictionOwnershipRegistry { owners: Mutex<HashMap<String, BTreeSet<ModelOwnerKind>>> }
impl ModelEvictionOwnershipRegistry {
    pub fn claim(&self, model_id: &str, owner: ModelOwnerKind) {
        if let Ok(mut g) = self.owners.lock() { g.entry(model_id.to_string()).or_default().insert(owner); }
    }
    pub fn release(&self, model_id: &str, owner: ModelOwnerKind) {
        if let Ok(mut g) = self.owners.lock()
            && let Some(set) = g.get_mut(model_id)
        {
            set.remove(&owner);
            if set.is_empty() { g.remove(model_id); }
        }
    }
    pub fn active_owners(&self, model_id: &str) -> Vec<ModelOwnerKind> {
        self.owners.lock().ok().and_then(|g| g.get(model_id).map(|s| s.iter().copied().collect())).unwrap_or_default()
    }
    pub fn can_evict(&self, model_id: &str) -> bool { self.active_owners(model_id).is_empty() }
}

#[cfg(test)]
mod tests { use super::*; use tokio::io::{AsyncReadExt, AsyncWriteExt}; use tokio::net::TcpListener;
    #[test]
    fn model_eviction_ownership_blocks_eviction_until_all_owners_release() {
        let reg = ModelEvictionOwnershipRegistry::default();
        assert!(reg.can_evict("qwen38-27b"));
        reg.claim("qwen38-27b", ModelOwnerKind::LocalChat);
        reg.claim("qwen38-27b", ModelOwnerKind::Malibu);
        assert!(!reg.can_evict("qwen38-27b"));
        assert_eq!(reg.active_owners("qwen38-27b"), vec![ModelOwnerKind::LocalChat, ModelOwnerKind::Malibu]);
        reg.release("qwen38-27b", ModelOwnerKind::LocalChat);
        assert!(!reg.can_evict("qwen38-27b"));
        reg.release("qwen38-27b", ModelOwnerKind::Malibu);
        assert!(reg.can_evict("qwen38-27b"));
    }
    #[test]
    fn embedded_manifest_exposes_curated_models_with_pinned_digests() {
        let catalog = load_curated_catalog(None).expect("embedded manifest must parse");
        let ids: Vec<&str> = catalog.iter().map(|m| m.id.as_str()).collect();
        for expected in [
            "inkling-2-mini-2.6",
            "inkling-2-mini-2.4",
            "qwen4-35b-a3b-ud-q3",
            MUSE_GLIMMER_15_Q4_XL,
            MUSE_GLIMMER_15,
            MUSE_GLIMMER_15_COMPACT,
            MISTRAL_5_NEMOCHONK_MXFP4,
            MISTRAL_5_NEMOCHONK_UD_Q4,
            "nvidia-nemotron-3.5-decision-8b-nvfp4",
            "smollm2-360m-instruct",
            "qwen3-4b",
            "qwen35-4b",
            "qwen38-27b",
            "deepseek-v41-flash-1214-iq1m",
            "inkling-mini-cyber-iq4",
            "inkling-mini-cyber-q6k",
            "deepseek-v41-flash-1214-iq1s",
        ] {
            assert!(ids.contains(&expected), "missing curated model {expected}");
        }
        let inkling26 = catalog.iter().find(|m| m.id == "inkling-2-mini-2.6").expect("inkling-2-mini-2.6");
        assert!(inkling26.role == ModelRole::Everyday && inkling26.catalog_category == CatalogCategory::EverydayAgentic && inkling26.is_gguf && inkling26.has_mmproj && inkling26.revision.len() == 40);
        let template = inkling26.files.iter().find(|f| f.path == "chat_template.jinja").expect("chat_template.jinja");
        assert_eq!((template.source_repo.as_str(), template.sha256.len()), ("thinkingmachines/Inkling-2-Mini", 64));
        let cyber_iq4 = find_curated_model("inkling-mini-cyber-iq4", None).unwrap(); assert!(cyber_iq4.role == ModelRole::MoreModels && cyber_iq4.catalog_category == CatalogCategory::EverydayAgentic && cyber_iq4.is_gguf && cyber_iq4.has_mmproj && !cyber_iq4.requires_engram_ssd_streaming());
        assert_eq!(find_curated_model("inkling-mini-ora-2.6bpw", None).unwrap().id, "inkling-2-mini-2.6");
        let nemotron = find_curated_model("nvidia-nemotron-3.5-decision-8b-nvfp4", None).unwrap();
        assert_eq!((nemotron.role, nemotron.catalog_category, nemotron.engine.as_str(), nemotron.license.as_str(), nemotron.revision.as_str()),
            (ModelRole::FastSmall, CatalogCategory::FastDecisions, "vllm/sglang", "openmdw-1.1", "ef1a265d1bb1cf78685ef48cf249a9e3e0b28535"));
        assert!(!nemotron.is_gguf && nemotron.is_external_decision_runtime() && nemotron.files.len() == 10 && nemotron.total_bytes == 7_107_401_161);
        assert_eq!(nemotron.files.iter().map(|f| f.size).sum::<u64>(), 7_107_401_161);
        assert_eq!(nemotron.files[0].sha256, "a2da22b9a29275b583ada99ddbf7022c9d8c142c37a917c53ad1d7fb4db2c443");
        assert_eq!(nemotron.files[1].sha256, "623c34567aebb18582765289fbe23d901c62704d6518d71866e0e58db892b5b7");
        assert_eq!(CatalogCategory::UncensoredAbliterated.title(), "Uncensored / Abliterated");
        assert_eq!(serde_json::to_string(&CatalogCategory::UncensoredAbliterated).unwrap(), "\"uncensoredAbliterated\"");
        assert!(recommended_for_hardware(&catalog, 32 << 30, u32::MAX).iter().all(|m| m.id != "nvidia-nemotron-3.5-decision-8b-nvfp4"));
    }
    #[test]
    fn frontier_glimmer_nemochonk_and_dflash2_pins_respect_hardware_and_engine() {
        let catalog = load_curated_catalog(None).expect("catalog");
        let glimmer_xl = find_curated_model(MUSE_GLIMMER_15_Q4_XL, None).unwrap();
        assert!(glimmer_xl.is_gguf && glimmer_xl.has_mmproj);
        assert_eq!(glimmer_xl.min_engine_build, Some(MIN_FRONTIER_LLAMA_BUILD));
        assert_eq!(
            glimmer_xl.files.iter().map(|f| f.size).sum::<u64>(),
            glimmer_xl.total_bytes
        );
        assert_eq!(
            glimmer_xl.drafters[0].spec_type.as_deref(),
            Some("draft-dflash2")
        );
        let qwen4 = find_curated_model("qwen4-35b-a3b-ud-q3", None).unwrap();
        assert_eq!(qwen4.drafters[0].spec_type.as_deref(), Some("draft-dflash2"));
        assert_eq!(qwen4.drafters[0].sha256.len(), 64);

        let nemochonk = find_curated_model(MISTRAL_5_NEMOCHONK_MXFP4, None).unwrap();
        assert!(nemochonk.is_gguf && nemochonk.has_mmproj);
        assert_eq!(nemochonk.min_engine_build, Some(MIN_FRONTIER_LLAMA_BUILD));
        assert_eq!(
            nemochonk.files.iter().map(|f| f.size).sum::<u64>(),
            nemochonk.total_bytes
        );
        assert_eq!(nemochonk.drafters[0].spec_type.as_deref(), Some("draft-mtp"));
        let nemochonk_ud = find_curated_model(MISTRAL_5_NEMOCHONK_UD_Q4, None).unwrap();
        assert_eq!(
            nemochonk_ud.files.iter().filter(|f| f.is_weights_gguf()).count(),
            2
        );
        assert!(nemochonk_ud.has_mmproj);

        // Engine build gate (< b13468) excludes Glimmer 1.5 and NemoChonk.
        let old_engine = recommended_for_hardware(&catalog, 96 << 30, 13_467);
        assert!(old_engine.iter().all(|m| !m.id.starts_with("muse-glimmer-")));
        assert!(old_engine.iter().all(|m| !m.id.starts_with("mistral-5-nemochonk")));

        // 16 GiB keeps a tool+vision Everyday Inkling 2 Mini as #1, never displaced by text-only compact Glimmer.
        let rec16 = recommended_for_hardware(&catalog, 16 << 30, MIN_FRONTIER_LLAMA_BUILD);
        assert!(rec16[0].id.starts_with("inkling-") && rec16[0].role == ModelRole::Everyday && rec16[0].has_mmproj);

        // 32 GiB exposes Unsloth Glimmer 1.5 UD-Q4_K_XL (single family pick) alongside Qwen4-35B.
        let rec32 = recommended_for_hardware(&catalog, 32 << 30, MIN_FRONTIER_LLAMA_BUILD);
        assert!(rec32.iter().any(|m| m.id == MUSE_GLIMMER_15_Q4_XL));
        assert_eq!(
            rec32.iter().filter(|m| m.id.starts_with("muse-glimmer-")).count(),
            1
        );
        assert!(rec32.iter().all(|m| !m.id.starts_with("mistral-5-nemochonk")));

        // 96 GiB unlocks NemoChonk-Nano-95B MXFP4 (60 GiB working RAM <= 72 GiB budget).
        let rec96 = recommended_for_hardware(&catalog, 96 << 30, MIN_FRONTIER_LLAMA_BUILD);
        assert!(rec96.iter().any(|m| m.id == MISTRAL_5_NEMOCHONK_MXFP4));
    }
    #[test]
    fn deepseek_v41_flash_five_shard_engram_manifest_and_weights_resolution() {
        for (id, role, quant_dir, total_bytes, shard1_sha) in [
            ("deepseek-v41-flash-1214-iq1m", ModelRole::CodingTools, "UD-IQ1_M", 250_404_372_498u64, "0043c09c0d63783321477d5fafd0193f005630fb1c57e949b491e33548cbb183"),
            ("deepseek-v41-flash-1214-iq1s", ModelRole::MoreModels, "UD-IQ1_S", 232_979_630_002u64, "db57d7c49eae10aeb69c8b15ebfe103716b22e8bebe247de19456f3396f8c6e8"),
        ] {
            let spec = find_curated_model(id, None).unwrap();
            assert_eq!((spec.role, spec.engine.as_str(), spec.license.as_str(), spec.context_tokens, spec.total_bytes), (role, "llama.cpp", "mit", 32_768, total_bytes));
            assert!(spec.is_gguf && !spec.has_mmproj && spec.requires_engram_ssd_streaming() && spec.files.len() == 6);
            assert_eq!(spec.files.iter().map(|f| f.size).sum::<u64>(), total_bytes);
            assert_eq!(spec.files.iter().filter(|f| f.is_weights_gguf()).count(), 5);
            for (idx, f) in spec.files.iter().take(5).enumerate() {
                let expected_name = format!("DeepSeek-V4.1-Flash-1214-{quant_dir}-{:05}-of-00005.gguf", idx + 1);
                assert_eq!(f.path, expected_name);
                assert_eq!(f.remote_path, format!("{quant_dir}/{expected_name}"));
                assert_eq!(f.download_url(DEFAULT_HUGGINGFACE_BASE_URL), format!("https://huggingface.co/unsloth/DeepSeek-V4.1-Flash-1214-GGUF/resolve/d84dcdef7b153330554f89c54070152486b12b8f/{quant_dir}/{expected_name}"));
            }
            assert_eq!(spec.files[0].sha256, shard1_sha);
            let tpl = &spec.files[5];
            assert_eq!((tpl.path.as_str(), tpl.source_repo.as_str(), tpl.size), ("chat_template.jinja", "deepseek-ai/DeepSeek-V4.1-Flash-1214", 17_077));
            assert_eq!(tpl.download_url(DEFAULT_HUGGINGFACE_BASE_URL), "https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214/resolve/1589ebaad349c28fa53ee02584ff0b48c1728522/chat_template.jinja");
            let dir = tempfile::tempdir().unwrap();
            let mut synthetic = spec.clone();
            let mdir = dir.path().join(&synthetic.id); fs::create_dir_all(&mdir).unwrap();
            for f in &mut synthetic.files { f.size = 4; fs::write(mdir.join(&f.path), b"gguf").unwrap(); }
            let st = inspect_model_on_disk(dir.path(), synthetic);
            assert!(st.installed && st.mmproj_path.is_none());
            assert_eq!(st.weights_path.unwrap().file_name().unwrap(), format!("DeepSeek-V4.1-Flash-1214-{quant_dir}-00001-of-00005.gguf").as_str());
        }
    }
    async fn spawn_mock_file_server(payload: Vec<u8>) -> String { let listener = TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { while let Ok((mut sock, _)) = listener.accept().await { let body = payload.clone(); tokio::spawn(async move {
                    let _ = sock.read(&mut [0u8; 1024]).await; let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = sock.write_all(hdr.as_bytes()).await; let _ = sock.write_all(&body).await; let _ = sock.shutdown().await; }); } }); format!("http://{addr}") }
    #[tokio::test]
    async fn download_verifies_sha256_atomically_and_fails_closed_on_mismatch() { let payload = b"cloak-gguf-test-weights-payload-v0.6.4".to_vec();
        let expected_sha = hex::encode(Sha256::digest(&payload)); let base_url = spawn_mock_file_server(payload.clone()).await; let spec = CatalogModelSpec {
            id: "test-model-gguf".into(), manifest_name: "test-model-gguf".into(), display_name: "Test Model".into(),
            role: ModelRole::Everyday, role_title: "Everyday".into(), catalog_category: CatalogCategory::EverydayAgentic, summary: "test".into(), repo: "regent/test".into(), revision: "deadbeef".into(), license: "apache-2.0".into(), declared_license: Some("apache-2.0".into()),
            engine: "llama.cpp".into(), is_gguf: true, has_mmproj: false, total_bytes: payload.len() as u64,
            memory_gib: 1.0, context_tokens: 4096, unfiltered_lora: None, min_engine_build: None, drafters: Vec::new(), files: vec![ModelFileSpec {
                path: "weights.gguf".into(), remote_path: "weights.gguf".into(), source_repo: "regent/test".into(), source_revision: "deadbeef".into(),
                size: payload.len() as u64, sha256: expected_sha, }], }; let dir = tempfile::tempdir().unwrap(); let mut updates = Vec::new();
        let status = download_model_files_from_base(dir.path(), &spec, &base_url, &[], |p| updates.push(p)).await.unwrap();
        assert!(status.installed && status.installed_bytes == payload.len() as u64 && status.weights_path.is_some() && !updates.is_empty());
        assert!(!dir.path().join("test-model-gguf/weights.gguf.part").exists()); let mut bad = spec.clone(); bad.id = "tampered-model".into(); bad.files[0].sha256 = "0".repeat(64);
        assert!(matches!(download_model_files_from_base(dir.path(), &bad, &base_url, &[], |_| {}).await, Err(ModelError::ChecksumMismatch { .. })));
        assert!(!dir.path().join("tampered-model/weights.gguf").exists() && !dir.path().join("tampered-model/weights.gguf.part").exists());
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap(); let no_network = format!("http://{}", closed.local_addr().unwrap()); drop(closed);
        let cache = tempfile::tempdir().unwrap(); let roots = [cache.path().to_path_buf()]; let mut other = payload.clone(); other[0] ^= 1;
        fs::write(cache.path().join("weights.gguf"), &other).unwrap(); let mut copied = CatalogModelSpec { id: "not-copied".into(), ..spec.clone() };
        assert!(matches!(download_model_files_from_base(dir.path(), &copied, &no_network, &roots, |_| {}).await, Err(ModelError::Download { .. })));
        assert!(!dir.path().join("not-copied/weights.gguf").exists()); let blobs = cache.path().join("blobs"); fs::create_dir(&blobs).unwrap();
        fs::write(blobs.join(&spec.files[0].sha256), &payload).unwrap(); copied.id = "copied".into(); let mut copied_updates = Vec::new();
        let status = download_model_files_from_base(dir.path(), &copied, &no_network, &roots, |p| copied_updates.push(p)).await.unwrap();
        assert!(status.installed && copied_updates.iter().all(|p| p.phase == ModelDownloadPhase::ReusingCache) && copied_updates.last().is_some_and(|p| p.reused)); assert_eq!(fs::read(dir.path().join("copied/weights.gguf")).unwrap(), payload);
        assert!(delete_model_files(dir.path(), "test-model-gguf").unwrap()); assert!(!dir.path().join("test-model-gguf").exists());
        assert!(matches!(delete_model_files(dir.path(), "../escape"), Err(ModelError::UnsafePath(_)))); }
    #[test]
    fn linux_gpu_and_vram_detection_handles_cuda_rocm_vulkan_and_arm64_cpu() { assert!(!GpuBackend::CpuArm64.is_gpu_accelerated() && GpuBackend::CpuArm64.label() == "CPU (ARM64)");
        assert!(GpuBackend::Rocm.is_gpu_accelerated() && GpuBackend::Rocm.label() == "ROCm"); let root = tempfile::tempdir().unwrap();
        let (nvidia, kfd, dri, icd) = (root.path().join("nvidiactl"), root.path().join("kfd"), root.path().join("dri"), root.path().join("icd.d"));
        fs::create_dir_all(&dri).unwrap(); fs::create_dir_all(&icd).unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuArm64), GpuBackend::CpuArm64); fs::write(dri.join("renderD128"), b"").unwrap();
        fs::write(icd.join("lvp_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::CpuAvx2);
        fs::write(icd.join("radeon_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Vulkan); fs::write(&kfd, b"").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Rocm); fs::write(&nvidia, b"").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Cuda); let drm = root.path().join("drm");
        for (card, bytes) in [("card0/device", "8589934592\n"), ("card1/device", "25769803776\n")] { fs::create_dir_all(drm.join(card)).unwrap();
            fs::write(drm.join(card).join("mem_info_vram_total"), bytes).unwrap(); } assert_eq!(detect_linux_vram_bytes_in(&drm), Some(25_769_803_776)); }
    async fn read_async_http_headers(sock: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        while buf.len() < 16_384 {
            match sock.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
                }
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }
    async fn spawn_range_server(payload: Vec<u8>, force_200_on_range: bool) -> String {
        spawn_range_server_opts(payload, force_200_on_range, None, None).await
    }
    async fn spawn_range_server_opts(
        payload: Vec<u8>,
        force_200_on_range: bool,
        chunk_delay: Option<Duration>,
        fail_zero_signal: Option<Arc<AtomicBool>>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (body, sig) = (payload.clone(), fail_zero_signal.clone());
                tokio::spawn(async move {
                    let req = read_async_http_headers(&mut sock).await;
                    if req.starts_with("HEAD ") {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                    } else if !force_200_on_range
                        && let Some(rline) = req.lines().find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                        && let Some((s, e)) = rline.split_once('=').and_then(|(_, v)| v.trim().split_once('-'))
                        && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                    {
                        if start == 0 && let Some(flag) = sig {
                            let resp_500 = concat!(
                                "HTTP/1.1 500 Internal Server Error\r\n",
                                "Content-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.write_all(resp_500.as_bytes()).await;
                            let _ = sock.shutdown().await;
                            flag.store(true, Ordering::SeqCst);
                            return;
                        }
                        let end = end.min(body.len() - 1);
                        let slice = &body[start..=end];
                        let total_len = body.len();
                        let slice_len = slice.len();
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total_len}\r\n\
                             Content-Length: {slice_len}\r\nConnection: close\r\n\r\n"
                        );
                        if sock.write_all(hdr.as_bytes()).await.is_ok() {
                            if let Some(d) = chunk_delay {
                                for piece in slice.chunks(512) {
                                    if sock.write_all(piece).await.is_err() { break; }
                                    tokio::time::sleep(d).await;
                                }
                            } else {
                                let _ = sock.write_all(slice).await;
                            }
                        }
                    } else {
                        let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }
    #[tokio::test]
    async fn parallel_8way_range_download_reassembles_fails_closed_on_200_and_checks_updates_and_overrides() {
        let payload: Vec<u8> = (0..131_072u32).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect(); let sha = hex::encode(Sha256::digest(&payload)); let file = ModelFileSpec {
            path: "weights.gguf".into(), remote_path: "weights.gguf".into(), source_repo: "regent/test".into(), source_revision: "abc".into(),
            size: payload.len() as u64, sha256: sha.clone(), }; let ok_base = spawn_range_server(payload.clone(), false).await; let dir = tempfile::tempdir().unwrap();
        download_files_with_cancel(dir.path(), "par-ok", std::slice::from_ref(&file), &ok_base, &[], 4096, None, |_| {}).await.unwrap();
        assert_eq!(fs::read(dir.path().join("par-ok/weights.gguf")).unwrap(), payload); assert!(!dir.path().join("par-ok/weights.gguf.part.json").exists());
        // Proxy stripping Range (returning HTTP 200 instead of 206) MUST fail closed.
        let bad_200 = spawn_range_server(payload.clone(), true).await;
        let err = download_files_with_cancel(dir.path(), "par-200", std::slice::from_ref(&file), &bad_200, &[], 4096, None, |_| {}).await.unwrap_err();
        assert!(matches!(err, ModelError::Download { .. }));
        // LocalOnly MUST hard-refuse HF blob-SHA update checks.
        let catalog = load_curated_catalog(None).unwrap(); let rec = recommended_for_hardware(&catalog, 24 * 1024 * 1024 * 1024, 13_000);
        assert!(!rec.is_empty() && rec.len() <= 5);
        assert!(matches!(check_model_updates(SecurityProfile::LocalOnly, &[], &ok_base).await, Err(ModelError::ProfileBlocked(_))));
        assert!(matches!(check_model_updates(SecurityProfile::AnonCloud, &[], &ok_base).await, Err(ModelError::ProfileBlocked(_))));
        // Corrupt checkpoint segment bounds must be rejected (returning 0, never preallocated full length) and reinitialized cleanly.
        let bad_part = dir.path().join("bad-ckpt.part"); let bad_ckpt = checkpoint_file_path(&bad_part);
        File::create(&bad_part).unwrap().set_len(file.size).unwrap();
        let corrupt = ParallelCheckpoint { total_bytes: file.size, sha256: sha.clone(), segments: vec![SegmentCheckpoint { start: 10, end: 5, completed: 999 }] };
        fs::write(&bad_ckpt, serde_json::to_vec(&corrupt).unwrap()).unwrap();
        assert_eq!(partial_downloaded_bytes(&bad_part, file.size), 0);
        let rebuilt = load_or_init_checkpoint(&bad_part, &bad_ckpt, &file).unwrap();
        assert!(is_valid_checkpoint_bounds(&rebuilt) && rebuilt.segments[0].start == 0);
        // Paused preallocated parallel .part reads .part.json segment sum (incl. 0 with has_partials), sequential falls back to file len.
        let pspec = CatalogModelSpec { id: "paused-par".into(), manifest_name: "paused-par".into(), display_name: "Paused".into(), role: ModelRole::Everyday, role_title: "Everyday".into(), catalog_category: CatalogCategory::EverydayAgentic, summary: "".into(), repo: "r/t".into(), revision: "1".into(), license: "mit".into(), declared_license: Some("mit".into()), engine: "llama.cpp".into(), is_gguf: true, has_mmproj: false, total_bytes: file.size, memory_gib: 1.0, context_tokens: 4096, unfiltered_lora: None, min_engine_build: None, drafters: Vec::new(), files: vec![file.clone()] };
        let pdir = dir.path().join("paused-par"); fs::create_dir_all(&pdir).unwrap();
        let ppart = pdir.join("weights.gguf.part"); let pckpt = checkpoint_file_path(&ppart);
        File::create(&ppart).unwrap().set_len(file.size).unwrap();
        fs::write(&pckpt, serde_json::to_vec(&ParallelCheckpoint { total_bytes: file.size, sha256: sha.clone(), segments: vec![SegmentCheckpoint { start: 0, end: 65_535, completed: 12_000 }, SegmentCheckpoint { start: 65_536, end: file.size - 1, completed: 8_000 }] }).unwrap()).unwrap();
        let st1 = inspect_model_on_disk(dir.path(), pspec.clone()); assert_eq!((st1.partial_bytes, st1.has_partials), (20_000, true));
        fs::write(&pckpt, serde_json::to_vec(&ParallelCheckpoint { total_bytes: file.size, sha256: sha.clone(), segments: vec![SegmentCheckpoint { start: 0, end: file.size - 1, completed: 0 }] }).unwrap()).unwrap();
        let st0 = inspect_model_on_disk(dir.path(), pspec.clone()); assert_eq!((st0.partial_bytes, st0.has_partials), (0, true));
        fs::remove_file(&pckpt).unwrap(); File::create(&ppart).unwrap().set_len(40_000).unwrap();
        let st_seq = inspect_model_on_disk(dir.path(), pspec); assert_eq!((st_seq.partial_bytes, st_seq.has_partials), (40_000, true));
        // Ref-counted delete preserves mmproj still referenced by another installed model.
        let shared_mmproj = ModelFileSpec { path: "mmproj-f16.gguf".into(), remote_path: "mmproj-f16.gguf".into(), source_repo: "regent/test".into(), source_revision: "abc".into(),
            size: 4, sha256: "a".repeat(64), }; let make_spec = |id: &str| CatalogModelSpec {
            id: id.into(), manifest_name: id.into(), display_name: id.into(), role: ModelRole::Everyday,
            role_title: "Everyday".into(), catalog_category: CatalogCategory::EverydayAgentic, summary: "".into(), repo: "r/t".into(), revision: "1".into(),
            license: "mit".into(), declared_license: Some("mit".into()), engine: "llama.cpp".into(), is_gguf: true, has_mmproj: true, total_bytes: 8, memory_gib: 1.0, context_tokens: 4096, unfiltered_lora: None,
            min_engine_build: None, drafters: Vec::new(), files: vec![file.clone(), shared_mmproj.clone()], }; let cat = vec![make_spec("quant-a"), make_spec("quant-b")];
        for id in ["quant-a", "quant-b"] { fs::create_dir_all(dir.path().join(id)).unwrap(); fs::write(dir.path().join(id).join("weights.gguf"), b"w").unwrap();
            fs::write(dir.path().join(id).join("mmproj-f16.gguf"), b"m").unwrap(); } let outcome = delete_model_preserving_shared_sidecars(dir.path(), "quant-a", &cat).unwrap();
        assert_eq!(outcome.preserved_sidecars, vec!["mmproj-f16.gguf"]); assert!(dir.path().join("quant-a/mmproj-f16.gguf").is_file());
        assert!(!dir.path().join("quant-a/weights.gguf").exists());
        // models.user.toml parser + diagnostics.
        let rep = parse_user_model_overrides_toml(
            "[models.redcat-artex]\ngguf_path = \"/models/RedCat-ARTEX.gguf\"\nctx_size = 16384\ntemp = 0.6\ncache_type_k = \"q8_0\"\nmoe_resident_ratio = 0.75\npinned = true\nbogus_key = 123\n"
        ); assert_eq!(rep.overrides.len(), 1); assert_eq!(rep.overrides[0].ctx_size, Some(16384)); assert!(rep.overrides[0].pinned); assert_eq!(rep.diagnostics.len(), 1); }
    #[test]
    fn missing_license_is_never_defaulted_and_cache_reuse_isolates_external_mutations_and_mints_receipt() {
        assert_eq!(raw_declared_license(None), None);
        assert_eq!(raw_declared_license(Some("  ")), None);
        assert_eq!(raw_declared_license(Some("apache-2.0")), Some("apache-2.0".into()));
        // External cache reuse must NOT share a mutable inode with the external cache.
        let tmp = tempfile::tempdir().unwrap();
        let ext_cache = tmp.path().join("ext-cache"); let models_dir = tmp.path().join("models");
        fs::create_dir_all(&ext_cache).unwrap(); fs::create_dir_all(models_dir.join("demo")).unwrap();
        let payload = b"isolated-weight-payload-0123456789abcdef".to_vec();
        let sha = hex::encode(Sha256::digest(&payload));
        let ext_file = ext_cache.join(&sha); fs::write(&ext_file, &payload).unwrap();
        let spec = ModelFileSpec { path: "w.gguf".into(), remote_path: "w.gguf".into(), source_repo: "r/t".into(), source_revision: "1".into(), size: payload.len() as u64, sha256: sha.clone() };
        let dest = models_dir.join("demo/w.gguf");
        assert!(reuse_cached_model_file(&spec, &dest, std::slice::from_ref(&ext_cache)));
        // Mutating the external cache file MUST NOT alter Cloak's committed destination file.
        fs::write(&ext_file, vec![0xFFu8; payload.len()]).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), payload);
        let rcpt = verify_and_mint_install_receipt("demo", &models_dir.join("demo"), std::slice::from_ref(&spec)).unwrap();
        assert_eq!(rcpt.files.len(), 1); assert_eq!(rcpt.total_bytes, payload.len() as u64);
        assert!(verify_and_mint_install_receipt("demo", &models_dir.join("demo"), &[]).is_err());
        #[cfg(unix)]
        {
            let link_dir = models_dir.join("sym-test"); fs::create_dir_all(&link_dir).unwrap();
            std::os::unix::fs::symlink(&dest, link_dir.join("w.gguf")).unwrap();
            assert!(matches!(verify_and_mint_install_receipt("sym-test", &link_dir, std::slice::from_ref(&spec)), Err(ModelError::UnsafePath(_))));
        }
    }

    #[tokio::test]
    async fn parallel_range_cancel_reports_failed_checkpoint_and_resumes_immediately() {
        let payload: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(17) & 0xff) as u8).collect();
        let sha = hex::encode(Sha256::digest(&payload));
        let file = ModelFileSpec {
            path: "w.gguf".into(), remote_path: "w.gguf".into(),
            source_repo: "r/t".into(), source_revision: "1".into(),
            size: payload.len() as u64, sha256: sha,
        };
        let slow = spawn_range_server_opts(payload.clone(), false, Some(Duration::from_millis(20)), None).await;
        let dir = tempfile::tempdir().unwrap();
        let ckpt = dir.path().join("ckpt-fail/w.gguf.part.json");
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_cb = Arc::clone(&cancel);
        let ckpt_cb = ckpt.clone();
        let mut blocked = false;
        let err = download_files_with_cancel(
            dir.path(), "ckpt-fail", std::slice::from_ref(&file), &slow, &[], 4096, Some(cancel),
            move |p| {
                if !blocked && p.overall_bytes_downloaded > 0 && ckpt_cb.is_file() {
                    let _ = fs::remove_file(&ckpt_cb);
                    let _ = fs::create_dir_all(&ckpt_cb);
                    let _ = fs::write(ckpt_cb.join("blocker"), b"x");
                    blocked = true;
                    cancel_cb.store(true, Ordering::SeqCst);
                }
            },
        ).await.unwrap_err();
        assert!(matches!(err, ModelError::Io(_)), "expected Io on failed checkpoint, got {err:?}");
        fs::remove_dir_all(&ckpt).unwrap();

        let fast = spawn_range_server(payload.clone(), false).await;
        download_files_with_cancel(dir.path(), "ckpt-fail", std::slice::from_ref(&file), &fast, &[], 4096, None, |_| {})
            .await.unwrap();
        assert_eq!(fs::read(dir.path().join("ckpt-fail/w.gguf")).unwrap(), payload);

        // Normal cooperative cancel drains workers, preserves valid checkpoint, and resumes cleanly.
        let cancel2 = Arc::new(AtomicBool::new(false));
        let cancel2_cb = Arc::clone(&cancel2);
        let err2 = download_files_with_cancel(
            dir.path(), "ckpt-ok", std::slice::from_ref(&file), &slow, &[], 4096, Some(cancel2),
            move |p| {
                if p.overall_bytes_downloaded > 0 {
                    cancel2_cb.store(true, Ordering::SeqCst);
                }
            },
        ).await.unwrap_err();
        assert!(matches!(err2, ModelError::Cancelled), "expected Cancelled, got {err2:?}");
        assert!(dir.path().join("ckpt-ok/w.gguf.part.json").is_file());
        download_files_with_cancel(dir.path(), "ckpt-ok", std::slice::from_ref(&file), &fast, &[], 4096, None, |_| {})
            .await.unwrap();
        assert_eq!(fs::read(dir.path().join("ckpt-ok/w.gguf")).unwrap(), payload);
    }

    #[tokio::test]
    async fn parallel_range_failure_before_cancel_preserves_download_error() {
        let payload: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(23) & 0xff) as u8).collect();
        let sha = hex::encode(Sha256::digest(&payload));
        let file = ModelFileSpec {
            path: "w.gguf".into(), remote_path: "w.gguf".into(),
            source_repo: "r/t".into(), source_revision: "1".into(),
            size: payload.len() as u64, sha256: sha,
        };
        let failed_zero = Arc::new(AtomicBool::new(false));
        let srv = spawn_range_server_opts(
            payload, false, Some(Duration::from_millis(80)), Some(Arc::clone(&failed_zero)),
        ).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let dir = tempfile::tempdir().unwrap();
        let watcher = tokio::spawn(async move {
            while !failed_zero.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_bg.store(true, Ordering::SeqCst);
        });
        let err = download_files_with_cancel(
            dir.path(), "fail-before-cancel", std::slice::from_ref(&file), &srv, &[], 4096, Some(cancel), |_| {},
        ).await.unwrap_err();
        let _ = watcher.await;
        assert!(matches!(err, ModelError::Download { .. }), "expected Download before cancel, got {err:?}");
    }

    #[tokio::test]
    async fn transient_head_failure_and_failed_fallback_preserve_parallel_checkpoint() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let payload: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(29) & 0xff) as u8).collect();
        let sha = hex::encode(Sha256::digest(&payload));
        let file = ModelFileSpec {
            path: "w.gguf".into(), remote_path: "w.gguf".into(),
            source_repo: "r/t".into(), source_revision: "1".into(),
            size: payload.len() as u64, sha256: sha.clone(),
        };
        let dir = tempfile::tempdir().unwrap();
        let mdir = dir.path().join("keep-ckpt");
        fs::create_dir_all(&mdir).unwrap();
        let part = mdir.join("w.gguf.part");
        let ckpt = checkpoint_file_path(&part);
        let mut sparse = vec![0u8; payload.len()];
        sparse[..32_768].copy_from_slice(&payload[..32_768]);
        fs::write(&part, &sparse).unwrap();
        let saved = ParallelCheckpoint {
            total_bytes: payload.len() as u64, sha256: sha,
            segments: vec![
                SegmentCheckpoint { start: 0, end: 32_767, completed: 32_768 },
                SegmentCheckpoint { start: 32_768, end: payload.len() as u64 - 1, completed: 0 },
            ],
        };
        let ckpt_bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(&ckpt, &ckpt_bytes).unwrap();

        // 0 = HEAD 503, 1 = HEAD 403, 2 = HEAD 405 + GET 503, 3 = HEAD 200 + GET 206.
        let mode = Arc::new(AtomicU64::new(0));
        let seen_ranges = Arc::new(Mutex::new(Vec::<String>::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body_arc = Arc::new(payload.clone());
        let mode_bg = Arc::clone(&mode);
        let ranges_bg = Arc::clone(&seen_ranges);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (b, m, rg) = (Arc::clone(&body_arc), mode_bg.load(Ordering::SeqCst), Arc::clone(&ranges_bg));
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 1024];
                    while let Ok(n) = sock.read(&mut tmp).await {
                        if n == 0 { break; }
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16_384 { break; }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let is_head = req.starts_with("HEAD ");
                    if is_head {
                        let resp = match m {
                            0 => "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_string(),
                            1 => "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".to_string(),
                            2 => "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n".to_string(),
                            _ => format!("HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\n\r\n", b.len()),
                        };
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if m == 2 {
                        assert!(!req.to_ascii_lowercase().contains("range:"), "fallback GET must not send Range");
                        let _ = sock.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").await;
                    } else {
                        let line = req.lines().find(|l| l.to_ascii_lowercase().starts_with("range:")).unwrap();
                        rg.lock().unwrap().push(line.to_owned());
                        let spec = line.split_once("bytes=").unwrap().1.trim();
                        let (s, e) = spec.split_once('-').unwrap();
                        let (s, e): (usize, usize) = (s.parse().unwrap(), e.parse().unwrap());
                        let slice = &b[s..=e];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {s}-{e}/{}\r\nContent-Length: {}\r\n\r\n",
                            b.len(), slice.len(),
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(slice).await;
                    }
                });
            }
        });
        let base = format!("http://{addr}");
        for m in 0..=2 {
            mode.store(m, Ordering::SeqCst);
            let err = download_files_with_cancel(
                dir.path(), "keep-ckpt", std::slice::from_ref(&file), &base, &[], 4096, None, |_| {},
            ).await.unwrap_err();
            assert!(matches!(err, ModelError::Download { .. }), "mode {m}: got {err:?}");
            assert!(part.is_file(), "mode {m} must preserve .part");
            assert_eq!(fs::read(&ckpt).unwrap(), ckpt_bytes, "mode {m} must preserve .part.json");
        }
        mode.store(3, Ordering::SeqCst);
        download_files_with_cancel(
            dir.path(), "keep-ckpt", std::slice::from_ref(&file), &base, &[], 4096, None, |_| {},
        ).await.unwrap();
        assert_eq!(fs::read(mdir.join("w.gguf")).unwrap(), payload);
        let ranges = seen_ranges.lock().unwrap().clone();
        assert_eq!(ranges.len(), 1, "only missing range should be requested, got {ranges:?}");
        assert!(ranges[0].contains("32768-65535"), "unexpected range: {ranges:?}");
    }
}
