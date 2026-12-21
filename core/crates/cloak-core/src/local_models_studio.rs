//! Local AI Model Studio (Milestone 1A): bounded remote GGUF Range inspection,
//! local GGUF import, basic HF GGUF search, canonical ModelArtifact/ExecutionProfile/EvaluationRun
//! records with side-by-side pinning, honest resource range estimates, and short loopback smoke checks.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use chrono::{DateTime, Utc};
use regex::Regex;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_RANGE, ETAG, RANGE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256}; use thiserror::Error; use uuid::Uuid; use crate::gguf::{GgufError, GgufMetadata, parse_gguf_header_path, parse_gguf_header_reader};
use crate::models::{DEFAULT_HUGGINGFACE_BASE_URL, ModelFileSpec, VerifiedInstallReceipt, detect_gpu_backend, detect_system_memory_gib};
use crate::security_profile::{SecurityProfile, check_provisioning_allowed}; use crate::storage; pub const INITIAL_RANGE_BYTES: u64 = 64 * 1024;
pub const FOLLOWUP_RANGE_BYTES: u64 = 256 * 1024; pub const MAX_REMOTE_RANGE_REQUESTS: usize = 8; pub const MAX_REMOTE_INSPECT_BYTES: u64 = 2 * 1024 * 1024;
pub const REMOTE_INSPECT_TIMEOUT_SECS: u64 = 10; pub const DEFAULT_SMOKE_TIMEOUT_SECS: u64 = 30;
pub const PINNED_VERIFIED_BADGE: &str = "Pinned model version · Files verified · Installed for offline use";
pub const HF_PRIVACY_NOTICE: &str = "Direct HTTPS lookup to huggingface.co. Chat prompts are never sent.";
pub const HF_GATED_NOTICE: &str = "This repository is gated on Hugging Face. Review and accept its terms in your browser. Authenticated Hugging Face downloads remain linked to your Hugging Face account even over Tor.";
const SUPPORTED_GGUF_ARCHITECTURES: &[&str] = &[
    "llama",
    "qwen2",
    "qwen3",
    "qwen3moe",
    "qwen35",
    "qwen35moe",
    "qwen4exp",
    "muse-glimmer",
    "nemochonk",
    "nemotron_h",
    "nemotron_h_moe",
    "dflash",
    "gemma",
    "gemma2",
    "gemma3",
    "mistral",
    "mistral3",
    "phi3",
    "deepseek2",
    "gpt-oss",
    "gptoss",
    "command-r",
    "internlm2",
    "starcoder2",
    "granite",
    "olmo2",
    "smollm3",
    "nomic-bert",
    "bert",
    "jina-bert-v2",
];
const EXPERIMENTAL_GGUF_ARCHITECTURES: &[&str] = &[
    "mamba",
    "rwkv6",
    "rwkv7",
    "jamba",
    "lfm2",
    "bamba",
    "qwen2vl",
    "qwen2_5_vl",
    "qwen3vl",
    "llava",
    "glm4",
    "minicpm3",
    "baichuan",
    "cohere2",
    "exaone",
];
const SUPPORTED_MLX_MODEL_TYPES: &[&str] = &[
    "llama",
    "qwen2",
    "qwen2_5_vl",
    "qwen3",
    "qwen3_moe",
    "qwen3_vl",
    "qwen35",
    "qwen35_moe",
    "qwen4_exp",
    "muse_glimmer",
    "mistral_large5",
    "nemotron_h",
    "gemma",
    "gemma2",
    "gemma3",
    "mistral",
    "mistral3",
    "phi3",
    "deepseek_v2",
    "deepseek_v3",
    "cohere",
    "internlm2",
    "starcoder2",
    "smollm3",
    "gpt_oss",
    "olmo2",
    "granite",
]; const EXPERIMENTAL_MLX_MODEL_TYPES: &[&str] = &[
    "mamba", "jamba", "lfm2", "minicpm", "glm4", "llava", "paligemma", "pixtral", "idefics3",]; const MAX_MLX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_MLX_INDEX_BYTES: usize = 2 * 1024 * 1024;
const MAX_SPLIT_GGUF_SHARDS: u32 = 512;
const MAX_HF_API_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_MLX_DIR_ENTRIES: usize = 8_192;
const MAX_OVERLAY_BYTES: u64 = 64 * 1024 * 1024;
pub const fn is_apple_silicon_host() -> bool { cfg!(all(target_os = "macos", target_arch = "aarch64")) }
#[derive(Debug, Error)] pub enum StudioError { #[error("{0}")] PolicyBlocked(String), #[error("Invalid model reference: {0}")] InvalidRef(String), #[error("Local file error: {0}")]
    Io(#[from] io::Error), #[error("GGUF parse error: {0}")] Gguf(#[from] GgufError), #[error("Remote metadata inspection error: {0}")] RemoteRange(#[from] RemoteRangeError),
    #[error("Network request failed: {0}")] Network(String), #[error("Serialization error: {0}")] Json(#[from] serde_json::Error),
    #[error("Loopback-only endpoint required for smoke check: {0}")] NonLoopbackUrl(String), }
#[derive(Debug, Error, Clone, PartialEq, Eq)] pub enum RemoteRangeError {
    #[error("Server returned 200 OK instead of 206 Partial Content (ignored HTTP Range); aborted to avoid downloading the full file.")] RangeIgnoredStatus200,
    #[error("Unexpected HTTP status {0} during bounded Range inspection.")] UnexpectedStatus(u16), #[error("Invalid or mismatched Content-Range header: {0}")]
    InvalidContentRange(String), #[error("Remote file identity (ETag) changed during inspection (expected {expected}, got {actual}).")]
    IdentityChanged { expected: String, actual: String }, #[error("Bounded inspection budget exhausted ({requests} requests, {bytes} bytes).")]
    BudgetExceeded { requests: usize, bytes: u64 }, #[error("Remote Range fetch failed: {0}")] Transport(String), }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct RangeResponse { pub status: u16, pub body: Vec<u8>, pub content_range_start: Option<u64>, pub content_range_end: Option<u64>,
    pub total_size: Option<u64>, pub etag: Option<String>, }
pub trait RangeFetcher {
    fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError>; }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RangeInspectStats { pub requests_used: usize,
    pub bytes_fetched: u64, pub total_file_size: Option<u64>, }
pub fn parse_content_range_header(raw: &str) -> Option<(u64, u64, Option<u64>)> { let rest = raw.trim().strip_prefix("bytes ")?.trim();
    let (span, total_str) = rest.split_once('/')?; let (s_str, e_str) = span.split_once('-')?; let start = s_str.trim().parse::<u64>().ok()?;
    let end = e_str.trim().parse::<u64>().ok()?; if end < start { return None; }
    let total = if total_str.trim() == "*" { None } else { Some(total_str.trim().parse::<u64>().ok()?) }; if let Some(t) = total && end >= t { return None; }
    Some((start, end, total)) }
/// Bounded HTTP `Range`-backed `Read + Seek` adapter for `parse_gguf_header_reader`.
/// Starts with a small initial window and fetches bounded follow-up ranges on demand,
/// failing closed on `200 OK` (range ignored), ETag drift, mismatched Content-Range, or budget exhaustion.
pub struct BoundedRemoteRangeReader<F: RangeFetcher> { fetcher: F, pos: u64, cached_start: u64, cached: Vec<u8>, total_size: Option<u64>, etag: Option<String>,
    requests_used: usize, bytes_fetched: u64, max_requests: usize, max_bytes: u64, initial_chunk: u64, followup_chunk: u64, last_error: Option<RemoteRangeError>, }
impl<F: RangeFetcher> BoundedRemoteRangeReader<F> {
    pub fn new(fetcher: F) -> Self { Self::with_limits(fetcher, MAX_REMOTE_RANGE_REQUESTS, MAX_REMOTE_INSPECT_BYTES, INITIAL_RANGE_BYTES, FOLLOWUP_RANGE_BYTES) }
    pub fn with_limits(fetcher: F, max_requests: usize, max_bytes: u64, initial_chunk: u64, followup_chunk: u64) -> Self { Self {
            fetcher, pos: 0, cached_start: 0, cached: Vec::new(), total_size: None, etag: None, requests_used: 0, bytes_fetched: 0, max_requests: max_requests.max(1),
            max_bytes: max_bytes.max(1024), initial_chunk: initial_chunk.max(1024), followup_chunk: followup_chunk.max(1024), last_error: None, } }
    pub fn stats(&self) -> RangeInspectStats { RangeInspectStats { requests_used: self.requests_used, bytes_fetched: self.bytes_fetched, total_file_size: self.total_size } }
    pub fn last_range_error(&self) -> Option<&RemoteRangeError> { self.last_error.as_ref() }
    fn fail(&mut self, err: RemoteRangeError) -> io::Error { let msg = err.to_string(); self.last_error = Some(err); io::Error::other(msg) }
    fn ensure_window(&mut self) -> io::Result<()> { let cached_end = self.cached_start.saturating_add(self.cached.len() as u64);
        if !self.cached.is_empty() && self.pos >= self.cached_start && self.pos < cached_end { return Ok(()); }
        if let Some(total) = self.total_size && self.pos >= total { self.cached_start = self.pos; self.cached.clear(); return Ok(()); }
        if self.requests_used >= self.max_requests || self.bytes_fetched >= self.max_bytes {
            return Err(self.fail(RemoteRangeError::BudgetExceeded { requests: self.requests_used, bytes: self.bytes_fetched })); }
        let remaining_budget = self.max_bytes.saturating_sub(self.bytes_fetched);
        let desired = if self.requests_used == 0 { self.initial_chunk } else { self.followup_chunk }.min(remaining_budget); if desired == 0 {
            return Err(self.fail(RemoteRangeError::BudgetExceeded { requests: self.requests_used, bytes: self.bytes_fetched })); }
        let mut end = self.pos.saturating_add(desired).saturating_sub(1); if let Some(total) = self.total_size && total > 0 { end = end.min(total - 1); }
        let max_body = (end.saturating_sub(self.pos).saturating_add(1)).min(usize::MAX as u64) as usize; let resp = match self.fetcher.fetch_range(self.pos, end, max_body) {
            Ok(r) => r, Err(e) => return Err(self.fail(e)), }; if resp.status == 200 { return Err(self.fail(RemoteRangeError::RangeIgnoredStatus200)); }
        if resp.status != 206 { return Err(self.fail(RemoteRangeError::UnexpectedStatus(resp.status))); }
        let (cr_start, cr_end) = match (resp.content_range_start, resp.content_range_end) { (Some(s), Some(e)) if s == self.pos && e >= s => (s, e),
            _ => return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("expected range starting at {}", self.pos)))), };
        let expected_len = cr_end.saturating_sub(cr_start).saturating_add(1); if resp.body.len() as u64 != expected_len || resp.body.len() > max_body {
            return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("body length {} != range length {expected_len}", resp.body.len())))); }
        if let Some(total) = resp.total_size { if let Some(prev) = self.total_size && prev != total {
                return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("total size changed from {prev} to {total}")))); } self.total_size = Some(total); }
        if let Some(etag) = resp.etag.filter(|e| !e.trim().is_empty()) { if let Some(prev) = &self.etag && prev != &etag {
                return Err(self.fail(RemoteRangeError::IdentityChanged { expected: prev.clone(), actual: etag })); }
            if self.etag.is_none() { self.etag = Some(etag); } } self.requests_used += 1; self.bytes_fetched = self.bytes_fetched.saturating_add(resp.body.len() as u64);
        self.cached_start = cr_start; self.cached = resp.body; Ok(()) } }
impl<F: RangeFetcher> Read for BoundedRemoteRangeReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { if buf.is_empty() { return Ok(0); } self.ensure_window()?; if self.cached.is_empty() { return Ok(0); }
        let offset = (self.pos - self.cached_start) as usize; if offset >= self.cached.len() { return Ok(0); } let avail = &self.cached[offset..];
        let n = avail.len().min(buf.len()); buf[..n].copy_from_slice(&avail[..n]); self.pos = self.pos.saturating_add(n as u64); Ok(n) } }
impl<F: RangeFetcher> Seek for BoundedRemoteRangeReader<F> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> { let next = match style { SeekFrom::Start(n) => Some(n), SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.total_size.and_then(|t| t.checked_add_signed(d)), }.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek offset"))?;
        self.pos = next; Ok(self.pos) } } struct HttpRangeFetcher { handle: tokio::runtime::Handle, client: reqwest::Client, url: String, bearer_token: Option<String>, }
impl RangeFetcher for HttpRangeFetcher {
    fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError> { let client = self.client.clone();
        let url = self.url.clone(); let token = self.bearer_token.clone(); self.handle.block_on(async move {
            let mut req = client.get(&url).header(RANGE, format!("bytes={start}-{end_inclusive}")); if let Some(t) = token.as_deref().filter(|s| !s.trim().is_empty()) {
                req = req.header(AUTHORIZATION, format!("Bearer {}", t.trim())); } let mut resp = req.send().await.map_err(|e| RemoteRangeError::Transport(e.to_string()))?;
            let status = resp.status().as_u16(); if status == 200 { return Err(RemoteRangeError::RangeIgnoredStatus200); }
            if status != 206 { return Err(RemoteRangeError::UnexpectedStatus(status)); } let cr_raw = resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
            let (cr_start, cr_end, total_size) = parse_content_range_header(cr_raw).ok_or_else(|| RemoteRangeError::InvalidContentRange(cr_raw.to_string()))?;
            let etag = resp.headers().get(ETAG).and_then(|v| v.to_str().ok()).map(str::to_string); let mut body = Vec::with_capacity(max_body_bytes.min(64 * 1024));
            while let Some(chunk) = resp.chunk().await.map_err(|e| RemoteRangeError::Transport(e.to_string()))? { if body.len().saturating_add(chunk.len()) > max_body_bytes {
                    return Err(RemoteRangeError::InvalidContentRange(format!("response exceeded bounded cap {max_body_bytes} bytes"))); } body.extend_from_slice(&chunk); }
            Ok(RangeResponse { status, body, content_range_start: Some(cr_start), content_range_end: Some(cr_end), total_size, etag }) }) } }
pub fn inspect_remote_gguf_with_fetcher<F: RangeFetcher>(fetcher: F,) -> (Result<GgufMetadata, CompatibilityVerdict>, RangeInspectStats) {
    let mut reader = BoundedRemoteRangeReader::new(fetcher); let parsed = parse_gguf_header_reader(&mut reader); let stats = reader.stats(); match parsed {
        Ok(meta) => (Ok(meta), stats), Err(err) => { let verdict = match reader.last_range_error() {
                Some(RemoteRangeError::BudgetExceeded { requests, bytes }) => CompatibilityVerdict::MetadataIncomplete {
                    reason: format!("GGUF metadata exceeded bounded inspection budget ({requests} requests, {} KiB). Inspect locally after download or choose a smaller header.", bytes / 1024),
                }, Some(RemoteRangeError::RangeIgnoredStatus200) => CompatibilityVerdict::MetadataIncomplete {
                    reason: "Server ignored HTTP Range requests (returned 200 OK); aborted to avoid downloading the full file.".into(), },
                Some(other) => CompatibilityVerdict::MetadataIncomplete { reason: other.to_string() },
                None => CompatibilityVerdict::Unsupported { reason: format!("Not a supported GGUF header: {err}") }, }; (Err(verdict), stats) } } }
// ---- Canonical Data Records ----
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum ArtifactFormat { Gguf, MlxSnapshot }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerFormat {
    #[default]
    Gguf,
    SafetensorsDirectory,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TensorEncoding {
    GgufQuant { quant_label: String },
    MlxAffine { bits: u32, group_size: u32 },
    OqhHadamardV1 { avg_bits_x100: Option<u32>, hadamard_block: Option<u32> },
    OqhTrellisV2 { variant: String, trellis_bits: Option<u32> },
    Exl3 { avg_bpw_x100: Option<u32> },
    Exl3MlxQ6Overlay { avg_bpw_x100: Option<u32>, overlay_sha256: String, overlay_tensor_count: u32, total_tensor_count: u32 },
    Bf16OrFp16,
    #[default]
    Unknown,
}
impl TensorEncoding {
    pub fn canonical_tag(&self) -> String {
        match self {
            Self::GgufQuant { quant_label } => format!("gguf:{quant_label}"),
            Self::MlxAffine { bits, group_size } => format!("mlx-affine:{bits}b-g{group_size}"),
            Self::OqhHadamardV1 { avg_bits_x100, hadamard_block } => format!("oqh-v1:{:?}:{:?}", avg_bits_x100, hadamard_block),
            Self::OqhTrellisV2 { variant, trellis_bits } => format!("oqh-v2:{variant}:{:?}", trellis_bits),
            Self::Exl3 { avg_bpw_x100 } => format!("exl3:{:?}", avg_bpw_x100),
            Self::Exl3MlxQ6Overlay { avg_bpw_x100, overlay_sha256, overlay_tensor_count, total_tensor_count } => {
                format!("exl3-v2-q6:{:?}:{overlay_sha256}:{overlay_tensor_count}/{total_tensor_count}", avg_bpw_x100)
            }
            Self::Bf16OrFp16 => "bf16-fp16".into(),
            Self::Unknown => "unknown".into(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeculativeMode {
    #[default]
    None,
    NativeServer,
    Mtp,
    DFlash,
    ExternalDraft,
    NgramSelfDraft,
}

/// Canonical single-precedence speculative capability descriptor (Contract 5).
/// Enforces strict mutual exclusion: `NativeServer > Mtp / DFlash > ExternalDraft > NgramSelfDraft > None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeculativeCapability {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocab_fingerprint: Option<u64>,
    #[serde(default)]
    pub strategy: SpeculativeMode,
    #[serde(default)]
    pub native_speculation_active: bool,
    #[serde(default)]
    pub native_prefix_cache: bool,
    #[serde(default)]
    pub adaptive_max_k: u8,
}

/// Input signals for `SpeculativeCapability::resolve_precedence`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpeculativePrecedenceInput {
    pub native_speculation_active: bool,
    pub native_prefix_cache: bool,
    pub vocab_fingerprint: Option<u64>,
    pub preferred_local: SpeculativeMode,
    pub has_external_draft: bool,
    pub allow_ngram_self_draft: bool,
    pub parity_rolled_back: bool,
}

impl SpeculativeCapability {
    pub const MAX_NGRAM_K: u8 = 4;

    /// Resolves the single active speculative strategy without ever stacking two drafters.
    pub fn resolve_precedence(input: SpeculativePrecedenceInput) -> Self {
        if input.native_speculation_active {
            return Self {
                vocab_fingerprint: input.vocab_fingerprint,
                strategy: SpeculativeMode::NativeServer,
                native_speculation_active: true,
                native_prefix_cache: input.native_prefix_cache,
                adaptive_max_k: 0,
            };
        }
        if input.parity_rolled_back {
            return Self {
                vocab_fingerprint: input.vocab_fingerprint,
                strategy: SpeculativeMode::None,
                native_speculation_active: false,
                native_prefix_cache: input.native_prefix_cache,
                adaptive_max_k: 0,
            };
        }
        let (strategy, adaptive_max_k) = match input.preferred_local {
            SpeculativeMode::Mtp => (SpeculativeMode::Mtp, 0),
            SpeculativeMode::DFlash => (SpeculativeMode::DFlash, 0),
            SpeculativeMode::ExternalDraft if input.has_external_draft => {
                (SpeculativeMode::ExternalDraft, 0)
            }
            _ if input.has_external_draft => (SpeculativeMode::ExternalDraft, 0),
            _ if input.allow_ngram_self_draft => {
                (SpeculativeMode::NgramSelfDraft, Self::MAX_NGRAM_K)
            }
            _ => (SpeculativeMode::None, 0),
        };
        Self {
            vocab_fingerprint: input.vocab_fingerprint,
            strategy,
            native_speculation_active: false,
            native_prefix_cache: input.native_prefix_cache,
            adaptive_max_k,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrefixCacheMode {
    #[default]
    Disabled,
    RamOnly,
    UnverifiedExternal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerifierPolicy {
    #[default]
    NotApplicable,
    ExactLogits,
    CertifiedBound,
    GreedyUnverifiedExternal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeasurementValidity {
    #[default]
    LegacyWallClockNonStreaming,
    MonotonicStreamingV2,
}
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseTimestampSummary {
    pub first_gen_token_ms: Option<u64>,
    pub first_visible_token_ms: Option<u64>,
    pub prefill_ms: Option<u64>,
    pub decode_ms_excl_prefill: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    #[serde(default)]
    pub usage_estimated_from_chunks: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(tag = "kind", rename_all = "camelCase")] pub enum ArtifactProvenance { LocalFile { path: String },
    HuggingFace { repo_id: String, revision: String, gated: bool, browser_url: String }, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(tag = "status", rename_all = "camelCase")] pub enum CompatibilityVerdict { Supported,
    Experimental { reason: String }, Unsupported { reason: String }, MetadataIncomplete { reason: String }, }
impl CompatibilityVerdict {
    pub fn is_installable(&self) -> bool { matches!(self, Self::Supported | Self::Experimental { .. } | Self::MetadataIncomplete { .. }) }
    pub fn label(&self) -> &'static str { match self { Self::Supported => "Supported", Self::Experimental { .. } => "Experimental", Self::Unsupported { .. } => "Unsupported",
            Self::MetadataIncomplete { .. } => "Metadata incomplete", } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ArtifactFileEntry { pub path: String, pub size_bytes: Option<u64>,
    pub sha256: Option<String>, pub role: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct EstimatedMemoryRange { pub download_bytes_known: Option<u64>,
    pub has_missing_file_sizes: bool, pub min_ram_bytes: u64, pub max_ram_bytes: u64, pub assumed_context_tokens: u32, pub assumed_kv_quant: String, pub assumed_backend: String,
    pub assumed_concurrency: u32, pub host_ram_bytes: u64, pub host_free_disk_bytes: Option<u64>, pub fits_ram_conservatively: bool, pub fits_disk: Option<bool>,
    pub fit_summary: String, pub performance_status: String, }
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MlxSnapshotMetadata { pub model_type: Option<String>,
    #[serde(default)] pub architectures: Vec<String>, pub max_position_embeddings: Option<u32>, pub hidden_size: Option<u32>, pub num_hidden_layers: Option<u32>,
    pub num_key_value_heads: Option<u32>, pub quantization_bits: Option<u32>, pub quantization_group_size: Option<u32>, pub shard_count: u32, pub has_tokenizer: bool,
    pub has_chat_template: bool, pub has_vision_config: bool, pub has_vision_processor: bool, pub requires_vlm_factory: bool, }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum DistributionTrustStatus { #[default] LocalUnverifiedImport, CuratedVerified, UnknownExternalInspectOnly }
pub fn all_required_files_hashed(files: &[ArtifactFileEntry]) -> bool {
    !files.is_empty() && files.iter().all(|f| f.size_bytes.is_some()
        && f.sha256.as_deref().is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())))
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ModelArtifact { pub artifact_id: String, pub display_name: String,
    pub format: ArtifactFormat, #[serde(default)] pub container_format: Option<ContainerFormat>, #[serde(default)] pub tensor_encoding: Option<TensorEncoding>,
    pub provenance: ArtifactProvenance, pub files: Vec<ArtifactFileEntry>, pub gguf_metadata: Option<GgufMetadata>,
    #[serde(default)] pub mlx_metadata: Option<MlxSnapshotMetadata>, pub split_shard_count: u32, pub has_mmproj_sibling: bool, pub compatibility: CompatibilityVerdict,
    pub resource_estimate: EstimatedMemoryRange, pub local_dir: Option<String>, pub files_verified: bool, #[serde(default)] pub distribution_trust: DistributionTrustStatus,
    pub installed_at: Option<DateTime<Utc>>, pub badge_text: String, }
impl ModelArtifact {
    pub fn effective_container_format(&self) -> ContainerFormat {
        self.container_format.unwrap_or(match self.format {
            ArtifactFormat::Gguf => ContainerFormat::Gguf,
            ArtifactFormat::MlxSnapshot => ContainerFormat::SafetensorsDirectory,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ExecutionProfile { pub profile_id: String, pub artifact_id: String,
    pub engine_name: String, pub engine_build: String, pub backend: String, pub context_length: u32, pub kv_cache_type_k: String, pub kv_cache_type_v: String,
    pub gpu_offload_layers: Option<i32>, pub parallel_slots: u32, #[serde(default)] pub adapter_paths: Vec<String>, pub speculative_draft_id: Option<String>,
    #[serde(default)] pub speculative_mode: SpeculativeMode, #[serde(default)] pub speculative_depth: Option<u32>,
    #[serde(default)] pub native_speculation_active: bool,
    #[serde(default)] pub native_prefix_cache: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub vocab_fingerprint: Option<u64>,
    #[serde(default)] pub prefix_cache_mode: PrefixCacheMode, #[serde(default)] pub prefill_chunk_size: Option<u32>,
    #[serde(default)] pub verifier_policy: VerifierPolicy, #[serde(default)] pub container_format: Option<ContainerFormat>,
    #[serde(default)] pub tensor_encoding: Option<TensorEncoding>, #[serde(default)] pub resident_policy: Option<String>,
    pub chat_template_hash: Option<String>, pub temperature: Option<f32>, pub top_p: Option<f32>, pub seed: Option<u64>, pub fingerprint: String, }
impl Default for ExecutionProfile {
    fn default() -> Self {
        Self {
            profile_id: String::new(), artifact_id: String::new(), engine_name: "llama.cpp".into(), engine_build: "built-in".into(),
            backend: "cpu".into(), context_length: 8_192, kv_cache_type_k: "q8_0".into(), kv_cache_type_v: "q8_0".into(),
            gpu_offload_layers: Some(-1), parallel_slots: 1, adapter_paths: Vec::new(), speculative_draft_id: None,
            speculative_mode: SpeculativeMode::None, speculative_depth: None,
            native_speculation_active: false, native_prefix_cache: false, vocab_fingerprint: None,
            prefix_cache_mode: PrefixCacheMode::Disabled,
            prefill_chunk_size: None, verifier_policy: VerifierPolicy::NotApplicable, container_format: None,
            tensor_encoding: None, resident_policy: None, chat_template_hash: None, temperature: Some(0.7), top_p: Some(0.95),
            seed: None, fingerprint: String::new(),
        }
    }
}
impl ExecutionProfile {
    pub fn default_for_artifact(artifact: &ModelArtifact, engine_build: impl Into<String>, backend: impl Into<String>) -> Self {
        let context = artifact.gguf_metadata.as_ref().and_then(|m| m.context_length)
            .or_else(|| artifact.mlx_metadata.as_ref().and_then(|m| m.max_position_embeddings));
        let mut p = Self::defaults(&artifact.artifact_id, artifact.format, context, engine_build, backend);
        p.container_format = Some(artifact.effective_container_format());
        p.tensor_encoding = artifact.tensor_encoding.clone();
        p.refresh_fingerprint();
        p
    }

    fn defaults(
        artifact_id: &str, format: ArtifactFormat, context: Option<u32>,
        engine_build: impl Into<String>, backend: impl Into<String>,
    ) -> Self {
        let (engine, backend, cache, prefix_cache, container) = match format {
            ArtifactFormat::Gguf => ("llama.cpp", backend.into(), "q8_0", PrefixCacheMode::RamOnly, ContainerFormat::Gguf),
            ArtifactFormat::MlxSnapshot => ("vmlx-swift", "metal".into(), "ram_paged", PrefixCacheMode::RamOnly, ContainerFormat::SafetensorsDirectory),
        };
        let mut end = artifact_id.len().min(20);
        while !artifact_id.is_char_boundary(end) {
            end -= 1;
        }
        let mut profile = Self {
            profile_id: format!("prof-{}", &artifact_id[..end]), artifact_id: artifact_id.to_owned(),
            engine_name: engine.into(), engine_build: engine_build.into(), backend,
            context_length: context.unwrap_or(8_192).clamp(2_048, 32_768),
            kv_cache_type_k: cache.into(), kv_cache_type_v: cache.into(), gpu_offload_layers: Some(-1),
            parallel_slots: 1, adapter_paths: Vec::new(), speculative_draft_id: None,
            speculative_mode: SpeculativeMode::None, speculative_depth: None,
            native_speculation_active: false, native_prefix_cache: false, vocab_fingerprint: None,
            prefix_cache_mode: prefix_cache,
            prefill_chunk_size: None, verifier_policy: VerifierPolicy::NotApplicable, container_format: Some(container),
            tensor_encoding: None, resident_policy: None, chat_template_hash: None, temperature: Some(0.7), top_p: Some(0.95),
            seed: None, fingerprint: String::new(),
        };
        profile.refresh_fingerprint();
        profile
    }
    /// Rejects incompatible execution combinations before dispatch (e.g., external native
    /// speculation + Cloak drafter, MTP + DFlash, or adaptive-loop + speculation).
    pub fn validate(&self) -> Result<(), StudioError> {
        let draft_low = self.speculative_draft_id.as_deref().unwrap_or("").to_ascii_lowercase();
        if self.native_speculation_active
            && (!matches!(self.speculative_mode, SpeculativeMode::None | SpeculativeMode::NativeServer)
                || self.speculative_draft_id.is_some())
        {
            return Err(StudioError::InvalidRef(
                "External server already runs native speculation; disable Cloak-side drafting to avoid stacking drafters.".into(),
            ));
        }
        if self.speculative_mode == SpeculativeMode::Mtp && draft_low.contains("dflash") {
            return Err(StudioError::InvalidRef("MTP and DFlash speculative modes are mutually exclusive; pick one.".into()));
        }
        if self.speculative_mode == SpeculativeMode::DFlash && draft_low.contains("mtp") {
            return Err(StudioError::InvalidRef("DFlash and MTP speculative modes are mutually exclusive; pick one.".into()));
        }
        if self.speculative_mode == SpeculativeMode::NgramSelfDraft && self.speculative_draft_id.is_some() {
            return Err(StudioError::InvalidRef(
                "N-gram self-drafting cannot be combined with a separate draft model.".into(),
            ));
        }
        if self.resident_policy.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("adaptive_loop")) {
            if self.speculative_mode != SpeculativeMode::None || self.speculative_draft_id.is_some() {
                return Err(StudioError::InvalidRef("Adaptive recurrent loop profiles cannot combine with speculative decoding.".into()));
            }
            if self.prefix_cache_mode != PrefixCacheMode::Disabled {
                return Err(StudioError::InvalidRef("Adaptive recurrent loop profiles require prefix_cache_mode = disabled.".into()));
            }
        }
        Ok(())
    }
    /// Deterministic `fp-v2:` hash over every behavior-affecting field; any change invalidates/re-scopes prior evaluation evidence.
    pub fn compute_fingerprint(&self) -> String {
        let mut h = Sha256::new();
        let mut sorted_adapters = self.adapter_paths.clone();
        sorted_adapters.sort();
        let encoding_tag = self.tensor_encoding.as_ref().map(TensorEncoding::canonical_tag).unwrap_or_default();
        let parts = [
            "fp-v2".to_string(), self.artifact_id.clone(), self.engine_name.clone(), self.engine_build.clone(), self.backend.clone(),
            self.context_length.to_string(), self.kv_cache_type_k.clone(), self.kv_cache_type_v.clone(),
            self.gpu_offload_layers.map(|n| n.to_string()).unwrap_or_default(), self.parallel_slots.to_string(),
            sorted_adapters.join(","), self.speculative_draft_id.clone().unwrap_or_default(),
            format!("{:?}", self.speculative_mode), self.speculative_depth.map(|n| n.to_string()).unwrap_or_default(),
            self.native_speculation_active.to_string(),
            self.native_prefix_cache.to_string(),
            self.vocab_fingerprint.map(|v| format!("0x{v:016x}")).unwrap_or_default(),
            format!("{:?}", self.prefix_cache_mode), self.prefill_chunk_size.map(|n| n.to_string()).unwrap_or_default(),
            format!("{:?}", self.verifier_policy), self.container_format.map(|c| format!("{c:?}")).unwrap_or_default(),
            encoding_tag, self.resident_policy.clone().unwrap_or_default(), self.chat_template_hash.clone().unwrap_or_default(),
            self.temperature.map(|f| f.to_bits().to_string()).unwrap_or_default(),
            self.top_p.map(|f| f.to_bits().to_string()).unwrap_or_default(),
            self.seed.map(|n| n.to_string()).unwrap_or_default(),
        ];
        for part in &parts {
            h.update(part.as_bytes());
            h.update(b"\x1f");
        }
        format!("fp-v2:{}", &hex::encode(h.finalize())[..24])
    }
    pub fn refresh_fingerprint(&mut self) { self.fingerprint = self.compute_fingerprint(); } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum CheckOutcome { Passed, Failed, Skipped, Inconclusive }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct EvaluationCheckResult { pub id: String, pub title: String,
    pub outcome: CheckOutcome, pub duration_ms: u64, pub detail: String, pub capability_tag: Option<String>, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct EvaluationRun { pub run_id: String, pub artifact_id: String,
    pub profile_id: String, pub profile_fingerprint: String, pub suite_version: String, pub hardware_summary: String, pub cold_load: bool, pub recorded_at: DateTime<Utc>,
    pub load_ms: Option<u64>, pub ttft_ms: Option<u64>, pub tok_per_sec: Option<f64>,
    #[serde(default)] pub measurement_version: Option<MeasurementValidity>,
    #[serde(default)] pub first_gen_token_ms: Option<u64>,
    #[serde(default)] pub first_visible_token_ms: Option<u64>,
    #[serde(default)] pub decode_ms_excl_prefill: Option<u64>,
    #[serde(default)] pub prompt_tokens: Option<u64>,
    #[serde(default)] pub completion_tokens: Option<u64>,
    #[serde(default)] pub phase_trace: Option<PhaseTimestampSummary>,
    pub checks: Vec<EvaluationCheckResult>, }
impl EvaluationRun {
    pub fn effective_measurement_validity(&self) -> MeasurementValidity {
        self.measurement_version.unwrap_or_else(|| {
            if self.suite_version.ends_with("-v1") { MeasurementValidity::LegacyWallClockNonStreaming } else { MeasurementValidity::MonotonicStreamingV2 }
        })
    }
    pub fn passed_capabilities(&self) -> Vec<String> { let mut caps = BTreeSet::new(); for c in &self.checks {
            if c.outcome == CheckOutcome::Passed && let Some(tag) = &c.capability_tag { caps.insert(tag.clone()); } } caps.into_iter().collect() } }
/// Accurate per-model capability & limit export consumed by Connected Apps (Prime Agent, Pi, fx) and Cloak Incognito.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ConnectedAppModelSpec { pub model_id: String, pub display_name: String,
    pub artifact_id: String, pub source_revision: Option<String>, pub context_window: u32, pub max_output_tokens: u32, pub input_modalities: Vec<String>,
    pub supports_tool_use: bool, pub supports_json_schema: bool, pub verified_checks: Vec<String>, pub evidence_note: String, }
#[derive(Debug, Clone, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct PinnedArtifactStoreData {
    #[serde(default)] pub artifacts: Vec<ModelArtifact>, #[serde(default)] pub profiles: Vec<ExecutionProfile>, #[serde(default)] pub evaluations: Vec<EvaluationRun>,
    #[serde(default)] pub active_artifact_id: Option<String>, }
pub struct PinnedArtifactStore { path: PathBuf, pub data: PinnedArtifactStoreData, }
impl PinnedArtifactStore {
    pub fn default_path(data_dir: &Path) -> PathBuf { data_dir.join("local-model-pins.json") }
    fn read(path: &Path) -> Result<PinnedArtifactStoreData, StudioError> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn open(data_dir: &Path) -> Self {
        let path = Self::default_path(data_dir);
        Self { data: Self::read(&path).unwrap_or_default(), path }
    }
    pub fn evaluation_profile(&self, artifact_id: &str) -> ExecutionProfile {
        if let Some(profile) = self.data.profiles.iter().find(|p| p.artifact_id == artifact_id) {
            return profile.clone();
        }
        let backend = format!("{:?}", detect_gpu_backend()).to_ascii_lowercase();
        ExecutionProfile::defaults(artifact_id, ArtifactFormat::Gguf, None, "built-in", backend)
    }
    // Keep inference outside the lock. Only the final edit may write the latest on-disk state.
    fn with_latest<T>(&mut self, edit: impl FnOnce(&mut Self) -> Result<T, StudioError>) -> Result<T, StudioError> {
        storage::with_file_lock(&self.path, || {
            let mut latest = Self { path: self.path.clone(), data: Self::read(&self.path)? };
            let result = edit(&mut latest)?;
            self.data = latest.data;
            Ok(result)
        })
    }
    pub fn save(&self) -> Result<(), StudioError> { let bytes = serde_json::to_vec_pretty(&self.data)?; storage::write_owner_only_atomically(&self.path, &bytes)?; Ok(()) }
    /// Pins a model side-by-side without silently overwriting a different pinned revision or quant.
    pub fn pin_side_by_side(&mut self, artifact: ModelArtifact, profile: ExecutionProfile) -> Result<bool, StudioError> {
        self.pin_artifact(artifact, Some(profile), None, None)
    }
    pub fn pin_artifact(
        &mut self, mut artifact: ModelArtifact, profile: Option<ExecutionProfile>,
        engine_build: Option<String>, backend: Option<String>,
    ) -> Result<bool, StudioError> {
        artifact.display_name = artifact.display_name.trim().chars().take(180).collect();
        let plain_import = profile.is_none() && engine_build.is_none() && backend.is_none();
        let profile = if let Some(mut profile) = profile {
            profile.artifact_id = artifact.artifact_id.clone();
            profile.refresh_fingerprint();
            profile
        } else {
            ExecutionProfile::default_for_artifact(
                &artifact,
                engine_build.unwrap_or_else(|| "built-in".into()),
                backend.unwrap_or_else(|| format!("{:?}", detect_gpu_backend()).to_ascii_lowercase()),
            )
        };
        self.with_latest(|store| {
            let data = &mut store.data;
            let added = if let Some(slot) = data.artifacts.iter_mut().find(|a| a.artifact_id == artifact.artifact_id) {
                if plain_import && artifact.files_verified && all_required_files_hashed(&artifact.files)
                    && data.profiles.iter().any(|p| p.artifact_id == artifact.artifact_id)
                {
                    // Reinspection refreshes the timestamp and host estimates even for identical files.
                    let mut previous = slot.clone();
                    previous.installed_at = artifact.installed_at;
                    previous.resource_estimate = artifact.resource_estimate.clone();
                    if previous == artifact {
                        return Ok(false);
                    }
                }
                *slot = artifact; false
            } else {
                if data.artifacts.len() >= 200 { return Err(StudioError::InvalidRef("maximum of 200 pinned models reached".into())); }
                data.artifacts.push(artifact); true
            };
            if data.active_artifact_id.is_none() { data.active_artifact_id = Some(profile.artifact_id.clone()); }
            if let Some(slot) = data.profiles.iter_mut().find(|p| {
                p.artifact_id == profile.artifact_id && p.profile_id == profile.profile_id
            }) {
                *slot = profile;
            } else {
                data.profiles.push(profile);
            }
            store.save()?;
            Ok(added)
        })
    }
    /// Commits a downloaded artifact ONLY with a trusted `VerifiedInstallReceipt` minted by `cloak-core`.
    pub fn pin_verified_download(&mut self, mut artifact: ModelArtifact, profile: ExecutionProfile, receipt: &VerifiedInstallReceipt) -> Result<bool, StudioError> {
        if receipt.target_id != artifact.artifact_id || receipt.files.is_empty() || receipt.files.len() != artifact.files.len() {
            return Err(StudioError::InvalidRef("install receipt does not match artifact".into()));
        }
        let mut verified = BTreeMap::new();
        for vf in &receipt.files {
            let path = vf.path.as_str();
            if path.contains(['\\', ':', '\0']) || path.split('/').any(|part| matches!(part.trim(), "" | "." | ".."))
                || verified.insert(path, vf).is_some()
            {
                return Err(StudioError::InvalidRef("unsafe or duplicate install receipt path".into()));
            }
        }
        for entry in &mut artifact.files {
            let Some(vf) = verified.remove(entry.path.as_str()) else {
                return Err(StudioError::InvalidRef("install receipt does not cover every artifact file".into()));
            };
            if entry.size_bytes.is_some_and(|size| size != vf.size_bytes)
                || entry.sha256.as_deref().is_some_and(|sha| !sha.eq_ignore_ascii_case(&vf.sha256))
            {
                return Err(StudioError::InvalidRef("install receipt conflicts with a pinned file".into()));
            }
            entry.size_bytes = Some(vf.size_bytes);
            entry.sha256 = Some(vf.sha256.clone());
        }
        if !all_required_files_hashed(&artifact.files) {
            return Err(StudioError::InvalidRef("invalid install receipt digest".into()));
        }
        artifact.local_dir = Some(receipt.target_dir.to_string_lossy().into_owned());
        artifact.files_verified = true;
        artifact.installed_at = Some(receipt.verified_at);
        artifact.badge_text = PINNED_VERIFIED_BADGE.into();
        self.pin_side_by_side(artifact, profile)
    }
    pub fn remove_artifact(&mut self, artifact_id: &str) -> Result<bool, StudioError> {
        self.with_latest(|store| {
            let data = &mut store.data;
            let before = data.artifacts.len();
            data.artifacts.retain(|a| a.artifact_id != artifact_id);
            if data.artifacts.len() == before { return Ok(false); }
            data.profiles.retain(|p| p.artifact_id != artifact_id);
            data.evaluations.retain(|e| e.artifact_id != artifact_id);
            if data.active_artifact_id.as_deref() == Some(artifact_id) {
                data.active_artifact_id = data.artifacts.first().map(|a| a.artifact_id.clone());
            }
            store.save()?;
            Ok(true)
        })
    }
    pub fn set_active(&mut self, artifact_id: Option<String>) -> Result<(), StudioError> {
        self.with_latest(|store| {
            if let Some(id) = &artifact_id && !store.data.artifacts.iter().any(|a| &a.artifact_id == id) {
                return Err(StudioError::InvalidRef(format!("pinned artifact '{id}' not found")));
            }
            store.data.active_artifact_id = artifact_id;
            store.save()
        })
    }
    pub fn record_evaluation(&mut self, run: EvaluationRun) -> Result<(), StudioError> {
        let pinned = |data: &PinnedArtifactStoreData, run: &EvaluationRun| data.artifacts.iter().any(|a| a.artifact_id == run.artifact_id);
        let matches_profile = |data: &PinnedArtifactStoreData, run: &EvaluationRun| data.profiles.iter().any(|p|
            p.artifact_id == run.artifact_id && p.compute_fingerprint() == run.profile_fingerprint);
        let was_pinned = pinned(&self.data, &run);
        let was_current = matches_profile(&self.data, &run);
        self.with_latest(|store| {
            // Unpinned and custom checks are valid. Discard only bindings lost during the check.
            if (was_pinned && !pinned(&store.data, &run)) || (was_current && !matches_profile(&store.data, &run)) { return Ok(()); }
            let runs = &mut store.data.evaluations;
            runs.push(run);
            if runs.len() > 200 { runs.drain(..runs.len() - 200); }
            store.save()
        })
    }
    /// Returns only evaluations whose recorded `profile_fingerprint` still matches the given profile.
    pub fn valid_evaluations_for<'a>(&'a self, profile: &ExecutionProfile) -> Vec<&'a EvaluationRun> { let fp = profile.compute_fingerprint();
        self.data.evaluations.iter().filter(|e| e.artifact_id == profile.artifact_id && e.profile_fingerprint == fp).collect() }
    pub fn export_connected_app_spec(&self, artifact_id: &str) -> Option<ConnectedAppModelSpec> { let art = self.data.artifacts.iter().find(|a| a.artifact_id == artifact_id)?;
        let prof = self.data.profiles.iter().find(|p| p.artifact_id == artifact_id); let ctx = prof.map(|p| p.context_length)
            .or_else(|| art.gguf_metadata.as_ref().and_then(|m| m.context_length)).or_else(|| art.mlx_metadata.as_ref().and_then(|m| m.max_position_embeddings)).unwrap_or(8_192);
        let max_out = (ctx / 4).clamp(1_024, 16_384); let mut modalities = vec!["text".to_string()]; let has_vision = art.has_mmproj_sibling
            || art.gguf_metadata.as_ref().is_some_and(|m| m.has_vision_projector) || art.mlx_metadata.as_ref().is_some_and(|m| m.has_vision_config && m.has_vision_processor);
        let has_audio = art.gguf_metadata.as_ref().is_some_and(|m| m.has_audio_projector); if has_vision { modalities.push("image".into()); }
        if has_audio { modalities.push("audio".into()); } let valid_runs = prof.map(|p| self.valid_evaluations_for(p)).unwrap_or_default(); let mut verified = BTreeSet::new();
        for r in &valid_runs { for c in &r.checks { if c.outcome == CheckOutcome::Passed { verified.insert(c.id.clone()); } } }
        let supports_json_schema = valid_runs.iter().any(|r| r.passed_capabilities().iter().any(|c| c == "json_schema"));
        let supports_tool_use = valid_runs.iter().any(|r| r.passed_capabilities().iter().any(|c| c == "tools")); let source_revision = match &art.provenance {
            ArtifactProvenance::HuggingFace { revision, .. } => Some(revision.clone()), ArtifactProvenance::LocalFile { .. } => art.files.first().and_then(|f| f.sha256.clone()), };
        let evidence_note = if verified.is_empty() { format!("Declared context {} tokens; run Quick Smoke Check to record device verification.", ctx) } else {
            format!("Declared context {} tokens; passed checks under current profile: {}.", ctx, verified.iter().cloned().collect::<Vec<_>>().join(", ")) };
        Some(ConnectedAppModelSpec { model_id: "cloak".into(), display_name: art.display_name.clone(), artifact_id: art.artifact_id.clone(), source_revision, context_window: ctx,
            max_output_tokens: max_out, input_modalities: modalities, supports_tool_use, supports_json_schema, verified_checks: verified.into_iter().collect(), evidence_note, }) }
}
// ---- Compatibility, Split-GGUF, & Honest Resource Estimation ----
pub fn classify_gguf_compatibility(meta: &GgufMetadata) -> CompatibilityVerdict { let Some(raw_arch) = meta.architecture.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return CompatibilityVerdict::MetadataIncomplete { reason: "GGUF header did not declare `general.architecture`.".into(), }; }; let arch = raw_arch.to_ascii_lowercase();
    if SUPPORTED_GGUF_ARCHITECTURES.contains(&arch.as_str()) { CompatibilityVerdict::Supported } else if EXPERIMENTAL_GGUF_ARCHITECTURES.contains(&arch.as_str()) {
        CompatibilityVerdict::Experimental { reason: format!("Architecture `{raw_arch}` is marked experimental in Cloak's GGUF runner; verify with a Quick Smoke Check."), }
    } else { CompatibilityVerdict::Unsupported { reason: format!("Architecture `{raw_arch}` is not in Cloak's supported GGUF engine profile."), } } }
/// Detects split GGUF shard filenames such as `model-Q4_K_M-00001-of-00003.gguf`.
pub fn detect_split_gguf_shard(filename: &str) -> Option<(String, u32, u32)> { let lower = filename.to_ascii_lowercase(); if !lower.ends_with(".gguf") { return None; }
    let stem = &filename[..filename.len() - 5]; let of_pos = stem.rfind("-of-")?; let total_str = &stem[of_pos + 4..];
    if total_str.len() != 5 || !total_str.chars().all(|c| c.is_ascii_digit()) { return None; } let before_of = &stem[..of_pos]; let dash = before_of.rfind('-')?;
    let idx_str = &before_of[dash + 1..]; if idx_str.len() != 5 || !idx_str.chars().all(|c| c.is_ascii_digit()) { return None; } let idx: u32 = idx_str.parse().ok()?;
    let total: u32 = total_str.parse().ok()?; if !(2..=MAX_SPLIT_GGUF_SHARDS).contains(&total) || idx == 0 || idx > total { return None; } Some((before_of[..dash].to_string(), idx, total)) }
#[allow(clippy::too_many_arguments)] pub fn estimate_gguf_memory_range(files: &[ArtifactFileEntry], meta: Option<&GgufMetadata>, context_tokens: u32, kv_quant: &str, backend: &str,
    concurrency: u32, host_ram_bytes: u64, host_free_disk_bytes: Option<u64>,) -> EstimatedMemoryRange { let has_missing_file_sizes = files.iter().any(|f| f.size_bytes.is_none());
    let known_sum: u64 = files.iter().filter_map(|f| f.size_bytes).sum(); let download_bytes_known = (known_sum > 0 || files.is_empty()).then_some(known_sum);
    let weights_bytes = known_sum; let ctx = context_tokens.max(512); let conc = concurrency.max(1);
    let kv_per_tok = meta.map(|m| m.estimated_kv_bytes_per_token(kv_quant)).unwrap_or(131_072);
    let kv_bytes = kv_per_tok.saturating_mul(u64::from(ctx)).saturating_mul(u64::from(conc)); let base_overhead: u64 = 512 * 1024 * 1024;
    let (min_mult_pct, max_mult_pct) = if meta.is_some() { (104u64, 122u64) } else { (108u64, 138u64) };
    let nominal = weights_bytes.saturating_add(kv_bytes).saturating_add(base_overhead); let min_ram_bytes = nominal.saturating_mul(min_mult_pct) / 100;
    let max_ram_bytes = nominal.saturating_mul(max_mult_pct) / 100; let conservative_cap = host_ram_bytes.saturating_mul(80) / 100;
    let fits_ram_conservatively = host_ram_bytes > 0 && max_ram_bytes <= conservative_cap;
    let fits_disk = host_free_disk_bytes.map(|free| free >= known_sum.saturating_add(256 * 1024 * 1024)); let fmt_gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
    let fit_summary = format!("Estimated {}–{} working memory at {} ctx ({} KV, {}, {} stream{})",
        fmt_gb(min_ram_bytes), fmt_gb(max_ram_bytes), ctx, kv_quant, backend, conc, if conc == 1 { "" } else { "s" }); EstimatedMemoryRange {
        download_bytes_known, has_missing_file_sizes, min_ram_bytes, max_ram_bytes, assumed_context_tokens: ctx, assumed_kv_quant: kv_quant.into(), assumed_backend: backend.into(),
        assumed_concurrency: conc, host_ram_bytes, host_free_disk_bytes, fits_ram_conservatively, fits_disk, fit_summary, performance_status: "Not measured on this device".into(),
    } }
// ---- Local GGUF Import (100% Offline) ----
fn sha256_file_streaming(path: &Path) -> io::Result<String> { let mut f = File::open(path)?; let mut hasher = Sha256::new(); let mut buf = [0u8; 64 * 1024]; loop {
        let n = f.read(&mut buf)?; if n == 0 { break; } hasher.update(&buf[..n]); } Ok(hex::encode(hasher.finalize())) }
pub(crate) fn has_gguf_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else { return false };
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).is_ok() && &magic == b"GGUF"
}
pub(crate) fn is_verified_ollama_gguf_blob(path: &Path) -> bool {
    let Some(fname) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(hex_part) = fname.strip_prefix("sha256-") else { return false };
    if hex_part.len() < 32 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) { return false; }
    let in_ollama_blobs = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("blobs")
        && path.parent().and_then(|p| p.parent()).and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("models");
    in_ollama_blobs && fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink()) && has_gguf_magic(path)
}
pub(crate) fn hf_cache_repo_root(dir: &Path) -> Option<PathBuf> {
    for anc in dir.ancestors() {
        if anc.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("snapshots") {
            let repo_root = anc.parent()?.parent()?;
            if repo_root.join("blobs").is_dir() { return fs::canonicalize(repo_root).ok(); }
        }
    }
    None
}
pub(crate) fn resolve_cache_entry_file(path: &Path, allowed_symlink_root: Option<&Path>) -> Option<(PathBuf, fs::Metadata)> {
    let sym = fs::symlink_metadata(path).ok()?;
    if !sym.file_type().is_symlink() {
        return sym.file_type().is_file().then(|| (path.to_path_buf(), sym));
    }
    let root = allowed_symlink_root?;
    let canon = fs::canonicalize(path).ok()?;
    if !canon.starts_with(root) { return None; }
    let meta = fs::metadata(&canon).ok()?;
    meta.is_file().then_some((canon, meta))
}
pub fn inspect_local_gguf_file(path: &Path, host_ram_bytes: u64, host_free_disk_bytes: Option<u64>,) -> Result<ModelArtifact, StudioError> {
    let sym = fs::symlink_metadata(path).map_err(|_| StudioError::InvalidRef(format!("file not found: {}", path.display())))?;
    let hf_root = path.parent().and_then(hf_cache_repo_root);
    if sym.file_type().is_symlink() {
        if resolve_cache_entry_file(path, hf_root.as_deref()).is_none() {
            return Err(StudioError::InvalidRef("symlinks outside the Hugging Face cache root are not supported".into()));
        }
    } else if !sym.file_type().is_file() {
        return Err(StudioError::InvalidRef(format!("file not found: {}", path.display())));
    }
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !fname.to_ascii_lowercase().ends_with(".gguf") && !is_verified_ollama_gguf_blob(path) {
        return Err(StudioError::InvalidRef("only .gguf files or verified Ollama GGUF blobs are supported for local GGUF import".into()));
    }
    let meta = parse_gguf_header_path(path)?; let compatibility = classify_gguf_compatibility(&meta); let file_size = fs::metadata(path)?.len();
    let digest = sha256_file_streaming(path)?; let parent = path.parent(); let mut files = Vec::new(); let mut split_shard_count = 1u32;
    if let Some((prefix, _idx, total)) = detect_split_gguf_shard(fname) { split_shard_count = total; if let Some(dir) = parent { for shard_i in 1..=total {
                let shard_name = format!("{prefix}-{shard_i:05}-of-{total:05}.gguf"); let shard_path = dir.join(&shard_name);
                let resolved = resolve_cache_entry_file(&shard_path, hf_root.as_deref());
                let sz = resolved.as_ref().map(|(_, m)| m.len());
                let sha = if shard_name == fname { Some(digest.clone()) } else { resolved.as_ref().and_then(|(p, _)| sha256_file_streaming(p).ok()) };
                files.push(ArtifactFileEntry { path: shard_name, size_bytes: sz, sha256: sha, role: "shard".into() }); } } } else {
        files.push(ArtifactFileEntry { path: fname.into(), size_bytes: Some(file_size), sha256: Some(digest.clone()), role: "weights".into() }); }
    let mut has_mmproj_sibling = false; if let Some(dir) = parent && let Ok(entries) = fs::read_dir(dir) { for e in entries.take(4_096).flatten() {
            let n = e.file_name().to_string_lossy().to_string(); if n.to_ascii_lowercase().contains("mmproj") && n.to_ascii_lowercase().ends_with(".gguf") {
                if let Some((ep, meta_mm)) = resolve_cache_entry_file(&e.path(), hf_root.as_deref()) {
                    has_mmproj_sibling = true;
                    files.push(ArtifactFileEntry { path: n, size_bytes: Some(meta_mm.len()), sha256: sha256_file_streaming(&ep).ok(), role: "mmproj".into() });
                    break;
                } }
        } } let default_ctx = meta.context_length.unwrap_or(8_192).clamp(2_048, 32_768); let backend = format!("{:?}", detect_gpu_backend()).to_ascii_lowercase();
    let resource_estimate = estimate_gguf_memory_range(&files, Some(&meta), default_ctx, "q8_0", &backend, 1, host_ram_bytes, host_free_disk_bytes,);
    let display_name = meta.name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| fname.trim_end_matches(".gguf").trim_end_matches(".GGUF").to_string());
    let complete_verified = all_required_files_hashed(&files) && files.iter().filter(|f| f.role == "shard" || f.role == "weights").count() == split_shard_count as usize;
    let badge_text = if complete_verified { PINNED_VERIFIED_BADGE.into() } else { "Incomplete local GGUF — missing or unverified sibling file(s)".into() };
    let artifact_id = format!("local-gguf-{}", &digest[..16]);
    let gguf_encoding = TensorEncoding::GgufQuant { quant_label: infer_quant_label(fname) };
    Ok(ModelArtifact { artifact_id, display_name, format: ArtifactFormat::Gguf,
        container_format: Some(ContainerFormat::Gguf), tensor_encoding: Some(gguf_encoding),
        provenance: ArtifactProvenance::LocalFile { path: path.to_string_lossy().into_owned() }, files, gguf_metadata: Some(meta), mlx_metadata: None, split_shard_count,
        has_mmproj_sibling, compatibility, resource_estimate, local_dir: parent.map(|p| p.to_string_lossy().into_owned()), files_verified: complete_verified,
        distribution_trust: DistributionTrustStatus::LocalUnverifiedImport, installed_at: Some(Utc::now()), badge_text, }) }
// ---- Hugging Face Repo Reference Normalization, Inspection, & Basic Search ----
pub fn normalize_hf_repo_id(input: &str) -> Result<String, StudioError> { let trimmed = input.trim();
    if trimmed.is_empty() { return Err(StudioError::InvalidRef("repository reference is empty".into())); }
    let stripped = if let Some(rest) = trimmed.strip_prefix("https://huggingface.co/").or_else(|| trimmed.strip_prefix("http://huggingface.co/"))
        .or_else(|| trimmed.strip_prefix("https://www.huggingface.co/")).or_else(|| trimmed.strip_prefix("huggingface.co/")) { rest } else if trimmed.contains("://") {
        return Err(StudioError::InvalidRef("only huggingface.co repository URLs or `org/repo` references are supported".into())); } else { trimmed };
    let clean = stripped.split(['?', '#']).next().unwrap_or("").trim_matches('/'); let parts: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect(); if parts.len() < 2 {
        return Err(StudioError::InvalidRef("expected `org/repo` or `https://huggingface.co/org/repo`".into())); } let (org, repo) = (parts[0], parts[1]);
    let valid_seg = |s: &str| !s.is_empty() && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !valid_seg(org) || !valid_seg(repo) { return Err(StudioError::InvalidRef(format!("unsafe Hugging Face repository id `{org}/{repo}`"))); } Ok(format!("{org}/{repo}")) }
#[derive(Debug, Clone)] pub struct HfInspectConfig { pub security_profile: SecurityProfile, pub offline_session_enforced: bool, pub base_url: String,
    pub bearer_token: Option<String>, pub host_ram_bytes: u64, pub host_free_disk_bytes: Option<u64>, pub is_apple_silicon: bool, }
impl Default for HfInspectConfig {
    fn default() -> Self { Self { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false, base_url: DEFAULT_HUGGINGFACE_BASE_URL.into(), bearer_token: None,
            host_ram_bytes: detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824), host_free_disk_bytes: None, is_apple_silicon: is_apple_silicon_host(), } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct HfGgufCandidate { pub id: String, pub filename: String,
    pub quant_label: String, pub files: Vec<ArtifactFileEntry>, pub total_bytes_known: Option<u64>, pub has_missing_sizes: bool, pub split_shard_count: u32,
    pub has_mmproj_sibling: bool, pub download_specs: Vec<ModelFileSpec>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfRepoInspection {
    pub repo_id: String,
    pub commit_sha: String,
    pub browser_url: String,
    pub gated: bool,
    pub gated_notice: Option<String>,
    pub license: Option<String>,
    pub candidates: Vec<HfGgufCandidate>,
    pub selected_candidate_id: Option<String>,
    pub selected_artifact: Option<ModelArtifact>,
    pub inspect_stats: Option<RangeInspectStats>,
    pub compatibility: CompatibilityVerdict,
    pub privacy_notice: String,
    #[serde(default)]
    pub filtered_auxiliary_gguf_count: usize,
}

/// Returns true when a manifest or repo file path is a GGUF multimodal vision projector (`*mmproj*.gguf`).
pub fn is_mmproj_gguf_path(path: &str) -> bool {
    let norm = path.trim().replace('\\', "/").to_ascii_lowercase();
    if !norm.ends_with(".gguf") {
        return false;
    }
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    base.contains("mmproj")
}

fn has_imatrix_model_quant_token(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            concat!(
                r"(?:^|[-_./ ()])(",
                r"IQ[1-4]_[A-Z0-9]+|",
                r"Q[2-8]_[A-Z0-9_]+|",
                r"TQ[1-2]_[A-Z0-9]+|",
                r"UD-[A-Z0-9_]+|",
                r"MXFP4(?:_MOE)?|",
                r"NVFP4",
                r")(?:$|[-_./ ()])",
            ),
        )
        .expect("valid imatrix quant regex")
    });
    re.is_match(&stem.to_ascii_uppercase())
}

fn strip_split_gguf_shard_suffix(stem: &str) -> &str {
    let Some((left, total_str)) = stem.rsplit_once("-of-") else {
        return stem;
    };
    if total_str.is_empty()
        || total_str.len() > 6
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return stem;
    }
    let Some((prefix, idx_str)) = left.rsplit_once('-') else {
        return stem;
    };
    if idx_str.is_empty()
        || idx_str.len() > 6
        || !idx_str.bytes().all(|b| b.is_ascii_digit())
    {
        return stem;
    }
    prefix
}

/// Returns true when a GGUF file path is a non-standalone auxiliary sidecar (OpenFace `v0.4.6`
/// `hwfit.IsAuxiliaryGGUFPath`: calibration `*-imatrix.gguf` / `*-BF16-imatrix.gguf` /
/// `imatrix*.gguf`, MTP/dflash speculative heads, draft adapters, control vectors, or vocab-only
/// helpers) that must be excluded from runnable base-model weight selection while preserving
/// actual quantized imatrix models (`*-Q4_K_M-imatrix.gguf`, `*-IQ3_XXS-imatrix.gguf`, etc.).
pub fn is_auxiliary_gguf_path(path: &str) -> bool {
    let norm = path.trim().replace('\\', "/").to_ascii_lowercase();
    if !norm.ends_with(".gguf") {
        return false;
    }
    let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    let Some((&base, dirs)) = parts.split_last() else {
        return false;
    };
    for &seg in dirs {
        if matches!(
            seg,
            "mtp"
                | "draft"
                | "imatrix"
                | "control_vector"
                | "control-vector"
                | "control_vectors"
                | "control-vectors"
        ) {
            return true;
        }
    }
    const AUX_PREFIXES: &[&str] = &[
        "imatrix",
        "mtp-",
        "mtp_",
        "dflash-",
        "dflash_",
        "draft-",
        "draft_",
        "control-vector",
        "control_vector",
        "vocab-",
        "vocab_",
    ];
    if AUX_PREFIXES.iter().any(|pref| base.starts_with(pref)) {
        return true;
    }
    let stem = base.strip_suffix(".gguf").unwrap_or(base);
    if stem.contains("-control-vector")
        || stem.contains("_control_vector")
        || stem.contains("-control_vector")
        || stem.contains("_control-vector")
        || stem.contains("vocab-only")
        || stem.contains("vocab_only")
        || stem.ends_with("-vocab")
        || stem.ends_with("_vocab")
    {
        return true;
    }
    let logical_stem = strip_split_gguf_shard_suffix(stem);
    let has_imatrix_suffix = logical_stem.ends_with("-imatrix")
        || logical_stem.ends_with("_imatrix")
        || logical_stem.ends_with(".imatrix");
    has_imatrix_suffix && !has_imatrix_model_quant_token(logical_stem)
}

/// Returns true when `path` is a standalone runnable GGUF model weight (excludes `mmproj`
/// vision projectors and auxiliary `-imatrix.gguf`/MTP/draft/control-vector/vocab sidecars).
pub fn is_runnable_gguf_weight_path(path: &str) -> bool {
    let norm = path.trim().replace('\\', "/").to_ascii_lowercase();
    norm.ends_with(".gguf") && !is_mmproj_gguf_path(&norm) && !is_auxiliary_gguf_path(&norm)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct HfSearchHit { pub repo_id: String, pub author: String,
    pub downloads: u64, pub likes: u64, pub gated: bool, pub last_modified: Option<String>, pub tags: Vec<String>, pub browser_url: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct HfSearchResponse { pub query: String, pub hits: Vec<HfSearchHit>,
    pub privacy_notice: String, }
#[derive(Debug, Deserialize)] struct HfApiModelResponse { #[serde(default)] sha: Option<String>, #[serde(default)] gated: serde_json::Value, #[serde(default)] tags: Vec<String>,
    #[serde(default, rename = "cardData")] card_data: Option<serde_json::Value>, #[serde(default)] siblings: Vec<HfApiSibling>, }
#[derive(Debug, Deserialize)] struct HfApiSibling { rfilename: String, #[serde(default)] size: Option<u64>, #[serde(default)] lfs: Option<HfApiLfs>, }
#[derive(Debug, Deserialize)] struct HfApiLfs { #[serde(default)] oid: Option<String>, #[serde(default)] size: Option<u64>, }
fn infer_quant_label(filename: &str) -> String { let upper = filename.to_ascii_uppercase();
    for tag in ["Q4_K_M", "Q4_K_S", "Q5_K_M", "Q5_K_S", "Q6_K", "Q8_0", "IQ4_XS", "IQ4_NL", "Q3_K_M", "Q2_K", "F16", "BF16"] { if upper.contains(tag) { return tag.into(); } }
    "GGUF".into() }
fn build_hf_client() -> Result<reqwest::Client, StudioError> {
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() == "https" {
            attempt.follow()
        } else {
            attempt.error("refusing non-HTTPS redirect during Hugging Face inspection")
        }
    });
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(REMOTE_INSPECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REMOTE_INSPECT_TIMEOUT_SECS))
        .no_proxy()
        .redirect(redirect_policy)
        .user_agent("RegentsCloak/0.9")
        .build()
        .map_err(|e| StudioError::Network(e.to_string()))
}
struct HfRepoMeta { repo_id: String, base: String, browser_url: String, client: reqwest::Client, api: HfApiModelResponse, commit_sha: String, gated: bool, license: Option<String> }
enum HfMetaFetch { Ready(Box<HfRepoMeta>), Gated { repo_id: String, browser_url: String } }
async fn fetch_hf_model_metadata(repo_ref: &str, config: &HfInspectConfig, label: &str) -> Result<HfMetaFetch, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, label).map_err(StudioError::PolicyBlocked)?;
    let repo_id = normalize_hf_repo_id(repo_ref)?; let base = config.base_url.trim_end_matches('/').to_string(); let browser_url = format!("https://huggingface.co/{repo_id}");
    let client = build_hf_client()?; let mut req = client.get(format!("{base}/api/models/{repo_id}?blobs=true")).header(ACCEPT, "application/json");
    if let Some(tok) = config.bearer_token.as_deref().filter(|s| !s.trim().is_empty()) { req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim())); }
    let resp = req.send().await.map_err(|e| StudioError::Network(e.to_string()))?; let status = resp.status().as_u16();
    if status == 401 || status == 403 { return Ok(HfMetaFetch::Gated { repo_id, browser_url }); }
    if status != 200 { return Err(StudioError::Network(format!("Hugging Face API returned HTTP {status} for {repo_id}"))); }
    let body = read_bounded_bytes_strict(resp, MAX_HF_API_JSON_BYTES).await.map_err(StudioError::Network)?;
    let api: HfApiModelResponse = serde_json::from_slice(&body)?;
    let commit_sha = api.sha.clone().unwrap_or_default().trim().to_string();
    if commit_sha.is_empty() { return Err(StudioError::Network("Hugging Face API response omitted immutable commit SHA".into())); }
    let gated = match &api.gated { serde_json::Value::Bool(b) => *b, serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"), _ => false };
    let license = api.card_data.as_ref().and_then(|c| c.get("license")).and_then(|v| v.as_str()).map(str::to_string)
        .or_else(|| api.tags.iter().find_map(|t| t.strip_prefix("license:").map(str::to_string)));
    Ok(HfMetaFetch::Ready(Box::new(HfRepoMeta { repo_id, base, browser_url, client, api, commit_sha, gated, license })))
}
pub async fn inspect_hf_gguf_repo(repo_ref: &str, preferred_file: Option<&str>, config: &HfInspectConfig,) -> Result<HfRepoInspection, StudioError> {
    let HfRepoMeta { repo_id, base, browser_url, client, api, commit_sha, gated, license } = match fetch_hf_model_metadata(repo_ref, config, "Hugging Face repository inspection").await? {
        HfMetaFetch::Ready(m) => *m,
        HfMetaFetch::Gated { repo_id, browser_url } => {
            return Ok(HfRepoInspection {
                repo_id,
                commit_sha: String::new(),
                browser_url,
                gated: true,
                gated_notice: Some(HF_GATED_NOTICE.into()),
                license: None,
                candidates: Vec::new(),
                selected_candidate_id: None,
                selected_artifact: None,
                inspect_stats: None,
                compatibility: CompatibilityVerdict::Unsupported {
                    reason: "Gated or private repository requires Hugging Face approval/authentication."
                        .into(),
                },
                privacy_notice: HF_PRIVACY_NOTICE.into(),
                filtered_auxiliary_gguf_count: 0,
            });
        }
    };
    let mmproj_entry: Option<(ArtifactFileEntry, Option<ModelFileSpec>)> = api.siblings.iter().find(|s| {
        is_mmproj_gguf_path(&s.rfilename)
    }).map(|s| { let sz = s.lfs.as_ref().and_then(|l| l.size).or(s.size); let sha = s.lfs.as_ref().and_then(|l| l.oid.clone());
        let entry = ArtifactFileEntry { path: s.rfilename.clone(), size_bytes: sz, sha256: sha.clone(), role: "mmproj".into() };
        let spec = sz.zip(sha).map(|(size, sha256)| ModelFileSpec { path: s.rfilename.clone(), remote_path: s.rfilename.clone(),
            source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256, }); (entry, spec) });
    // Group runnable weight GGUFs (single files + split-shard sets), excluding mmproj, LoRA,
    // and auxiliary calibration/sidecar GGUFs (`*-imatrix.gguf`, MTP, draft, vocab, control-vector).
    let mut split_groups: BTreeMap<String, Vec<&HfApiSibling>> = BTreeMap::new();
    let mut singles: Vec<&HfApiSibling> = Vec::new();
    let mut filtered_auxiliary_gguf_count = 0usize;
    for s in &api.siblings {
        let lower = s.rfilename.to_ascii_lowercase();
        if !lower.ends_with(".gguf") || is_mmproj_gguf_path(&s.rfilename) || lower.contains("lora") {
            continue;
        }
        if is_auxiliary_gguf_path(&s.rfilename) {
            filtered_auxiliary_gguf_count = filtered_auxiliary_gguf_count.saturating_add(1);
            continue;
        }
        if let Some((prefix, _, _)) = detect_split_gguf_shard(&s.rfilename) {
            split_groups.entry(prefix).or_default().push(s);
        } else {
            singles.push(s);
        }
    }
    let mut candidates: Vec<HfGgufCandidate> = Vec::new();
    let push_candidate = |list: &mut Vec<HfGgufCandidate>, primary_name: String, members: &[&HfApiSibling], shard_count: u32| { let mut files = Vec::new();
        let mut specs = Vec::new(); for m in members { let sz = m.lfs.as_ref().and_then(|l| l.size).or(m.size); let sha = m.lfs.as_ref().and_then(|l| l.oid.clone());
            files.push(ArtifactFileEntry { path: m.rfilename.clone(), size_bytes: sz, sha256: sha.clone(), role: if shard_count > 1 { "shard".into() } else { "weights".into() },
            }); if let (Some(size), Some(sha256)) = (sz, sha) { specs.push(ModelFileSpec { path: m.rfilename.clone(), remote_path: m.rfilename.clone(),
                    source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256, }); } }
        if let Some((mm_entry, mm_spec)) = &mmproj_entry { files.push(mm_entry.clone()); if let Some(sp) = mm_spec { specs.push(sp.clone()); } }
        let has_missing_sizes = files.iter().any(|f| f.size_bytes.is_none()); let sum: u64 = files.iter().filter_map(|f| f.size_bytes).sum(); list.push(HfGgufCandidate {
            id: primary_name.clone(), quant_label: infer_quant_label(&primary_name), filename: primary_name, files, total_bytes_known: (sum > 0).then_some(sum), has_missing_sizes,
            split_shard_count: shard_count, has_mmproj_sibling: mmproj_entry.is_some(), download_specs: specs, }); };
    for s in singles { push_candidate(&mut candidates, s.rfilename.clone(), &[s], 1); } for (_prefix, mut shards) in split_groups {
        shards.sort_by(|a, b| a.rfilename.cmp(&b.rfilename)); if let Some(first) = shards.first() { let count = shards.len() as u32;
            push_candidate(&mut candidates, first.rfilename.clone(), &shards, count); } }
    if candidates.is_empty() {
        let looks_mlx = api.tags.iter().any(|t| t.eq_ignore_ascii_case("mlx"))
            || api
                .siblings
                .iter()
                .any(|s| s.rfilename.ends_with(".safetensors"));
        let reason = if looks_mlx {
            "Repository contains no GGUF weights (looks like Safetensors/MLX; switch format to MLX Snapshot on Apple Silicon Mac)."
                .into()
        } else if filtered_auxiliary_gguf_count > 0 {
            format!(
                concat!(
                    "Repository only contains {} auxiliary GGUF calibration/sidecar file(s) ",
                    "and no standalone runnable GGUF weights."
                ),
                filtered_auxiliary_gguf_count
            )
        } else {
            "Repository contains no supported GGUF files.".into()
        };
        return Ok(HfRepoInspection {
            repo_id,
            commit_sha,
            browser_url,
            gated,
            gated_notice: gated.then(|| HF_GATED_NOTICE.into()),
            license,
            candidates,
            selected_candidate_id: None,
            selected_artifact: None,
            inspect_stats: None,
            compatibility: CompatibilityVerdict::Unsupported { reason },
            privacy_notice: HF_PRIVACY_NOTICE.into(),
            filtered_auxiliary_gguf_count,
        });
    }
    // Prefer requested file, then Q4_K_M, then Q8_0, then first candidate.
    let selected = preferred_file.and_then(|pf| candidates.iter().find(|c| c.filename == pf || c.id == pf)).or_else(|| candidates.iter().find(|c| c.quant_label == "Q4_K_M"))
        .or_else(|| candidates.iter().find(|c| c.quant_label == "Q8_0")).unwrap_or(&candidates[0]).clone();
    let inspect_url = format!("{base}/{repo_id}/resolve/{commit_sha}/{}", selected.filename); let handle = tokio::runtime::Handle::current();
    let token = config.bearer_token.clone(); let range_client = client.clone(); let (parsed_res, stats) = tokio::task::spawn_blocking(move || {
        let fetcher = HttpRangeFetcher { handle, client: range_client, url: inspect_url, bearer_token: token }; inspect_remote_gguf_with_fetcher(fetcher)
    }).await.map_err(|e| StudioError::Network(format!("range inspection task failed: {e}")))?; let (gguf_meta, compatibility) = match parsed_res {
        Ok(m) => { let v = classify_gguf_compatibility(&m); (Some(m), v) } Err(v) => (None, v), };
    let default_ctx = gguf_meta.as_ref().and_then(|m| m.context_length).unwrap_or(8_192).clamp(2_048, 32_768);
    let backend = format!("{:?}", detect_gpu_backend()).to_ascii_lowercase(); let resource_estimate = estimate_gguf_memory_range(
        &selected.files, gguf_meta.as_ref(), default_ctx, "q8_0", &backend, 1, config.host_ram_bytes, config.host_free_disk_bytes,);
    let artifact_id = make_hf_artifact_id("hf", &repo_id, &format!("{repo_id}@{commit_sha}/{}", selected.filename));
    let display_name = gguf_meta.as_ref().and_then(|m| m.name.clone()).filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{} ({})", repo_id.split('/').next_back().unwrap_or(&repo_id), selected.quant_label)); let artifact = ModelArtifact { artifact_id, display_name,
        format: ArtifactFormat::Gguf, container_format: Some(ContainerFormat::Gguf),
        tensor_encoding: Some(TensorEncoding::GgufQuant { quant_label: selected.quant_label.clone() }),
        provenance: ArtifactProvenance::HuggingFace { repo_id: repo_id.clone(), revision: commit_sha.clone(), gated, browser_url: browser_url.clone(),
        }, files: selected.files.clone(), gguf_metadata: gguf_meta, mlx_metadata: None, split_shard_count: selected.split_shard_count,
        has_mmproj_sibling: selected.has_mmproj_sibling, compatibility: compatibility.clone(), resource_estimate, local_dir: None, files_verified: false,
        distribution_trust: DistributionTrustStatus::LocalUnverifiedImport, installed_at: None,
        badge_text: format!(
            "Pinned commit {} · Not yet installed",
            &commit_sha[..commit_sha.len().min(10)]
        ),
    };
    Ok(HfRepoInspection {
        repo_id,
        commit_sha,
        browser_url,
        gated,
        gated_notice: gated.then(|| HF_GATED_NOTICE.into()),
        license,
        candidates,
        selected_candidate_id: Some(selected.id),
        selected_artifact: Some(artifact),
        inspect_stats: Some(stats),
        compatibility,
        privacy_notice: HF_PRIVACY_NOTICE.into(),
        filtered_auxiliary_gguf_count,
    })
}
#[derive(Debug, Deserialize)] struct HfApiSearchRow { id: String, #[serde(default)] author: Option<String>, #[serde(default)] downloads: u64, #[serde(default)] likes: u64,
    #[serde(default)] gated: serde_json::Value, #[serde(default, rename = "lastModified")] last_modified: Option<String>, #[serde(default)] tags: Vec<String>, }
fn make_hf_artifact_id(prefix: &str, repo_id: &str, hash_input: &str) -> String {
    let short_id = &hex::encode(Sha256::digest(hash_input.as_bytes()))[..12];
    let slug: String = repo_id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("{prefix}-{}-{short_id}", slug.trim_matches('-').chars().take(28).collect::<String>())
}
fn smoke_check_item(id: &str, title: &str, outcome: CheckOutcome, duration_ms: u64, detail: impl Into<String>, capability_tag: Option<&str>) -> EvaluationCheckResult {
    EvaluationCheckResult { id: id.into(), title: title.into(), outcome, duration_ms, detail: detail.into(), capability_tag: capability_tag.map(str::to_string) }
}
async fn search_hf_repos(query: &str, limit: usize, config: &HfInspectConfig, filter: &str, action_label: &str, err_label: &str) -> Result<HfSearchResponse, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, action_label).map_err(StudioError::PolicyBlocked)?;
    let trimmed = query.trim();
    if trimmed.is_empty() { return Ok(HfSearchResponse { query: String::new(), hits: Vec::new(), privacy_notice: HF_PRIVACY_NOTICE.into() }); }
    let capped = limit.clamp(1, 20);
    let client = build_hf_client()?;
    let url = format!("{}/api/models", config.base_url.trim_end_matches('/'));
    let resp = client.get(&url)
        .query(&[("search", trimmed), ("filter", filter), ("sort", "downloads"), ("direction", "-1"), ("limit", &capped.to_string())])
        .header(ACCEPT, "application/json").send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    if !resp.status().is_success() { return Err(StudioError::Network(format!("{err_label} returned HTTP {}", resp.status().as_u16()))); }
    let body = read_bounded_bytes_strict(resp, MAX_HF_API_JSON_BYTES).await.map_err(StudioError::Network)?;
    let rows: Vec<HfApiSearchRow> = serde_json::from_slice(&body)?;
    let hits = rows.into_iter().map(|r| {
        let gated = match &r.gated { serde_json::Value::Bool(b) => *b, serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"), _ => false };
        let author = r.author.unwrap_or_else(|| r.id.split('/').next().unwrap_or("").to_string());
        let browser_url = format!("https://huggingface.co/{}", r.id);
        HfSearchHit { repo_id: r.id, author, downloads: r.downloads, likes: r.likes, gated, last_modified: r.last_modified, tags: r.tags.into_iter().take(6).collect(), browser_url }
    }).collect();
    Ok(HfSearchResponse { query: trimmed.to_string(), hits, privacy_notice: HF_PRIVACY_NOTICE.into() })
}
struct MlxHostCaps {
    is_apple_silicon: bool,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
}

fn finalize_mlx_inspection(
    meta: &mut MlxSnapshotMetadata,
    present_names: &BTreeSet<String>,
    shard_count: u32,
    index_bytes: Option<&[u8]>,
    files: &[ArtifactFileEntry],
    host: MlxHostCaps,
) -> (Vec<String>, CompatibilityVerdict, EstimatedMemoryRange) {
    meta.shard_count = shard_count;
    meta.has_tokenizer = present_names.contains("tokenizer.json") || present_names.contains("tokenizer_config.json");
    meta.has_chat_template = present_names.contains("chat_template.jinja") || present_names.contains("chat_template.json") || present_names.contains("tokenizer_config.json");
    meta.has_vision_processor = present_names.contains("preprocessor_config.json") || present_names.contains("processor_config.json");
    let missing_shards: Vec<String> = index_bytes.map(|b| parse_safetensors_index_shards(b).into_iter().filter(|s| !present_names.contains(s)).collect()).unwrap_or_default();
    let compatibility = classify_mlx_compatibility(meta, host.is_apple_silicon, &missing_shards);
    let ctx = meta.max_position_embeddings.unwrap_or(8_192).clamp(2_048, 32_768);
    let resource_estimate = estimate_mlx_memory_range(files, Some(meta), ctx, 1, host.host_ram_bytes, host.host_free_disk_bytes);
    (missing_shards, compatibility, resource_estimate)
}
pub async fn search_hf_gguf_repos(query: &str, limit: usize, config: &HfInspectConfig,) -> Result<HfSearchResponse, StudioError> {
    search_hf_repos(query, limit, config, "gguf", "Hugging Face model search", "Hugging Face search").await
}
// ---- Short Loopback Smoke Check (Per-Check Evidence; Timeout is Never a Pass) ----
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SmokeCheckRequest { pub base_url: String, pub model_id: String,
    pub artifact_id: String, pub profile: ExecutionProfile, pub hardware_summary: String, #[serde(default)] pub cold_load: bool, #[serde(default)] pub timeout_secs: Option<u64>,
    #[serde(default)] pub run_json_fixture: bool, }
pub fn is_strict_loopback_endpoint(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else { return false };
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    let bare = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
    matches!(bare.parse::<std::net::IpAddr>(), Ok(ip) if ip == std::net::Ipv4Addr::LOCALHOST || ip == std::net::Ipv6Addr::LOCALHOST)
}
pub(crate) fn build_loopback_http_client(timeout: Duration) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder().timeout(timeout).no_proxy().redirect(reqwest::redirect::Policy::none()).build()
}

const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
const MAX_STREAM_PROBE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointHealthState {
    Ready,
    Warming(String),
    NotSupported,
    Unavailable(String),
}

async fn read_bounded_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        let take = max_bytes.saturating_sub(out.len()).min(chunk.len());
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= max_bytes { break; }
    }
    Ok(out)
}

async fn read_bounded_bytes_strict(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, String> {
    crate::work_http::read_bounded_bytes(&mut resp, max_bytes)
        .await
        .map_err(|e| match e {
            crate::work_http::BoundedReadError::Oversized => {
                format!("response exceeded bounded metadata limit ({max_bytes} bytes)")
            }
            crate::work_http::BoundedReadError::Transport => "HTTP response stream failed".into(),
        })
}

fn read_file_bounded(path: &Path, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
    let f = File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() { return Ok(None); }
    if meta.len() > max_bytes as u64 { return Ok(None); }
    let mut out = Vec::new();
    f.take(max_bytes as u64 + 1).read_to_end(&mut out)?;
    if out.len() > max_bytes { return Ok(None); }
    Ok(Some(out))
}

/// Bounded `<= 64 KiB` loopback `/health` probe distinguishing `mlx-serve` `503 warming`/`loading`
/// from unreachable or ready endpoints (Watchdog P2-1).
pub(crate) async fn probe_loopback_health(client: &reqwest::Client, base: &str) -> EndpointHealthState {
    let Ok(resp) = client.get(format!("{base}/health")).send().await else { return EndpointHealthState::NotSupported; };
    let status = resp.status().as_u16();
    let body = read_bounded_bytes(resp, MAX_HEALTH_BODY_BYTES).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&body);
    let low = text.to_ascii_lowercase();
    if status == 200 {
        EndpointHealthState::Ready
    } else if status == 503 && (low.contains("warming") || low.contains("loading")) {
        let state = if low.contains("loading") { "loading" } else { "warming" };
        EndpointHealthState::Warming(format!("GET /health returned 503 ({state}); wait for 200 before benchmarking."))
    } else if status == 404 || status == 405 {
        EndpointHealthState::NotSupported
    } else {
        EndpointHealthState::Unavailable(format!("GET /health returned HTTP {status}."))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StreamingProbeResult {
    pub validity: MeasurementValidity,
    pub content: String,
    pub wall_ms: u64,
    pub first_gen_token_ms: Option<u64>,
    pub first_visible_token_ms: Option<u64>,
    pub decode_ms_excl_prefill: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub decode_tok_per_sec: Option<f64>,
    pub usage_estimated_from_chunks: bool,
}

struct SseProbeAccumulator {
    started: Instant,
    first_gen_at: Option<Instant>,
    first_vis_at: Option<Instant>,
    last_delta_at: Option<Instant>,
    chunk_deltas: u64,
    content: String,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

impl SseProbeAccumulator {
    fn new(started: Instant) -> Self {
        Self {
            started, first_gen_at: None, first_vis_at: None, last_delta_at: None, chunk_deltas: 0,
            content: String::new(), prompt_tokens: None, completion_tokens: None,
        }
    }

    fn push_data(&mut self, data: &str) {
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" { return; }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else { return; };
        if let Some(u) = v.get("usage") {
            if let Some(pt) = u.get("prompt_tokens").and_then(|n| n.as_u64()) { self.prompt_tokens = Some(pt); }
            if let Some(ct) = u.get("completion_tokens").and_then(|n| n.as_u64()) { self.completion_tokens = Some(ct); }
        }
        if let Some(delta) = v.pointer("/choices/0/delta") {
            let now = Instant::now().max(self.started);
            let rc = delta.get("reasoning_content").or_else(|| delta.get("reasoning")).and_then(|s| s.as_str()).unwrap_or("");
            let ct = delta.get("content").and_then(|s| s.as_str()).unwrap_or("");
            let has_tools = delta.get("tool_calls").and_then(|a| a.as_array()).is_some_and(|a| !a.is_empty());
            if !ct.is_empty() { self.content.push_str(ct); }
            if !rc.is_empty() || !ct.is_empty() || has_tools {
                if self.first_gen_at.is_none() { self.first_gen_at = Some(now); }
                if (!ct.is_empty() || has_tools) && self.first_vis_at.is_none() { self.first_vis_at = Some(now); }
                self.last_delta_at = Some(now);
                self.chunk_deltas = self.chunk_deltas.saturating_add(1);
            }
        }
    }
}

/// Shared monotonic SSE chat probe used by `smoke-v2`, `extended-v2`, and speculative qualification.
/// Records real streaming phase timestamps when the server returns `text/event-stream`, and cleanly
/// classifies non-streaming JSON responses as `LegacyWallClockNonStreaming` without mislabeling wall clock as TTFT.
pub(crate) async fn execute_streaming_chat_probe(
    client: &reqwest::Client,
    base: &str,
    mut body: serde_json::Value,
) -> Result<StreamingProbeResult, (bool, String)> {
    if let Some(obj) = body.as_object_mut() {
        obj.insert("stream".into(), serde_json::Value::Bool(true));
        obj.entry("stream_options").or_insert_with(|| serde_json::json!({ "include_usage": true }));
    }
    let started = Instant::now();
    let mut resp = client.post(format!("{base}/v1/chat/completions")).json(&body).send().await
        .map_err(|e| (e.is_timeout(), e.to_string()))?;
    if !resp.status().is_success() {
        return Err((false, format!("POST /v1/chat/completions returned HTTP {}.", resp.status().as_u16())));
    }
    let is_sse = resp.headers().get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/event-stream"));
    if !is_sse {
        let bytes = read_bounded_bytes(resp, MAX_STREAM_PROBE_BYTES).await.map_err(|e| (false, e))?;
        let wall_ms = started.elapsed().as_millis() as u64;
        let parsed: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
        let content = parsed.as_ref().and_then(|v| v.pointer("/choices/0/message/content")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let prompt_tokens = parsed.as_ref().and_then(|v| v.pointer("/usage/prompt_tokens")).and_then(|v| v.as_u64());
        let completion_tokens = parsed.as_ref().and_then(|v| v.pointer("/usage/completion_tokens")).and_then(|v| v.as_u64());
        return Ok(StreamingProbeResult {
            validity: MeasurementValidity::LegacyWallClockNonStreaming, content, wall_ms,
            first_gen_token_ms: None, first_visible_token_ms: None, decode_ms_excl_prefill: None,
            prompt_tokens, completion_tokens, decode_tok_per_sec: None, usage_estimated_from_chunks: false,
        });
    }
    let (mut buf, mut total_read) = (Vec::<u8>::new(), 0usize);
    let mut acc = SseProbeAccumulator::new(started);
    while let Some(chunk) = resp.chunk().await.map_err(|e| (e.is_timeout(), e.to_string()))? {
        total_read = total_read.saturating_add(chunk.len());
        if total_read > MAX_STREAM_PROBE_BYTES {
            return Err((false, "SSE stream exceeded 4 MiB probe limit.".into()));
        }
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n' || b == b'\r') {
            let line = String::from_utf8_lossy(&buf[..pos]).into_owned();
            let drain_to = if buf[pos] == b'\r' && buf.get(pos + 1) == Some(&b'\n') { pos + 2 } else { pos + 1 };
            buf.drain(..drain_to);
            if let Some(payload) = line.strip_prefix("data:") { acc.push_data(payload); }
        }
    }
    if !buf.is_empty() {
        let tail = String::from_utf8_lossy(&buf).into_owned();
        if let Some(payload) = tail.strip_prefix("data:") { acc.push_data(payload); }
    }
    let wall_ms = started.elapsed().as_millis() as u64;
    let first_gen_token_ms = acc.first_gen_at.map(|t| t.saturating_duration_since(started).as_millis() as u64);
    let first_visible_token_ms = acc.first_vis_at.map(|t| t.saturating_duration_since(started).as_millis() as u64);
    let decode_dur = acc.first_gen_at.zip(acc.last_delta_at).map(|(a, b)| b.saturating_duration_since(a));
    let decode_ms_excl_prefill = decode_dur.map(|d| d.as_millis() as u64);
    let usage_estimated_from_chunks = acc.completion_tokens.is_none() && acc.chunk_deltas > 0;
    let effective_toks = acc.completion_tokens.or((acc.chunk_deltas > 0).then_some(acc.chunk_deltas));
    let decode_tok_per_sec = match (effective_toks, decode_dur) {
        (Some(toks), Some(dur)) if toks > 1 && dur.as_secs_f64() > 0.0 => Some(((toks - 1) as f64) / dur.as_secs_f64()),
        _ => None,
    };
    Ok(StreamingProbeResult {
        validity: MeasurementValidity::MonotonicStreamingV2, content: acc.content, wall_ms,
        first_gen_token_ms, first_visible_token_ms, decode_ms_excl_prefill,
        prompt_tokens: acc.prompt_tokens, completion_tokens: effective_toks, decode_tok_per_sec, usage_estimated_from_chunks,
    })
}

pub async fn run_loopback_smoke_check(req: SmokeCheckRequest) -> Result<EvaluationRun, StudioError> {
    if !is_strict_loopback_endpoint(&req.base_url) {
        return Err(StudioError::NonLoopbackUrl(req.base_url));
    }
    req.profile.validate()?;
    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(DEFAULT_SMOKE_TIMEOUT_SECS).clamp(5, 60));
    let client = build_loopback_http_client(timeout).map_err(|e| StudioError::Network(e.to_string()))?;
    let base = req.base_url.trim_end_matches('/');
    let mut checks = Vec::new();
    let (mut ttft_ms, mut tok_per_sec, mut first_gen_token_ms, mut first_visible_token_ms, mut decode_ms_excl_prefill) = (None, None, None, None, None);
    let (mut prompt_tokens, mut completion_tokens, mut measurement_version, mut phase_trace) = (None, None, None, None);
    // 1. Optional bounded /health warming check (`mlx-serve` 503 warming/loading -> Inconclusive)
    let warming_reason = match probe_loopback_health(&client, base).await {
        EndpointHealthState::Warming(msg) => Some(msg),
        _ => None,
    };
    // 2. Endpoint availability (/v1/models — NEVER written into model `load_ms`)
    let t0 = Instant::now();
    let models_res = client.get(format!("{base}/v1/models")).send().await;
    let m_ms = t0.elapsed().as_millis() as u64;
    let endpoint_ok = if let Some(warm_msg) = warming_reason {
        checks.push(smoke_check_item("endpoint_ready", "Local endpoint responds", CheckOutcome::Inconclusive, m_ms, warm_msg, None));
        false
    } else {
        match models_res {
            Ok(r) if r.status().is_success() => {
                checks.push(smoke_check_item("endpoint_ready", "Local endpoint responds", CheckOutcome::Passed, m_ms, format!("GET /v1/models returned 200 in {m_ms} ms."), None));
                true
            }
            Ok(r) => {
                checks.push(smoke_check_item("endpoint_ready", "Local endpoint responds", CheckOutcome::Failed, m_ms, format!("GET /v1/models returned HTTP {}.", r.status().as_u16()), None));
                false
            }
            Err(e) => {
                checks.push(smoke_check_item("endpoint_ready", "Local endpoint responds", if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed }, m_ms, format!("Could not reach loopback endpoint: {e}"), None));
                false
            }
        }
    };
    // 3. Monotonic streaming smoke probe (`smoke-v2`)
    if !endpoint_ok {
        checks.push(smoke_check_item("basic_response", "Short text response", CheckOutcome::Skipped, 0, "Skipped because endpoint was unavailable or warming.", None));
    } else {
        let body = serde_json::json!({
            "model": req.model_id,
            "messages": [{"role": "user", "content": "Reply with the single word: OK"}],
            "max_tokens": 24,
            "temperature": 0.0
        });
        match execute_streaming_chat_probe(&client, base, body).await {
            Ok(probe) => {
                measurement_version = Some(probe.validity);
                if !probe.content.trim().is_empty() {
                    first_gen_token_ms = probe.first_gen_token_ms;
                    first_visible_token_ms = probe.first_visible_token_ms;
                    ttft_ms = probe.first_visible_token_ms.or(probe.first_gen_token_ms);
                    decode_ms_excl_prefill = probe.decode_ms_excl_prefill;
                    prompt_tokens = probe.prompt_tokens;
                    completion_tokens = probe.completion_tokens;
                    tok_per_sec = probe.decode_tok_per_sec;
                    phase_trace = Some(PhaseTimestampSummary {
                        first_gen_token_ms, first_visible_token_ms, prefill_ms: first_gen_token_ms,
                        decode_ms_excl_prefill, prompt_tokens, completion_tokens,
                        usage_estimated_from_chunks: probe.usage_estimated_from_chunks,
                    });
                    let detail = match probe.validity {
                        MeasurementValidity::MonotonicStreamingV2 => format!(
                            "Streamed reply in {} ms (TTFT {} ms).",
                            probe.wall_ms,
                            ttft_ms.map(|v| v.to_string()).unwrap_or_else(|| "n/a".into())
                        ),
                        MeasurementValidity::LegacyWallClockNonStreaming => format!(
                            "Server returned non-streaming JSON in {} ms (TTFT not measured without SSE).",
                            probe.wall_ms
                        ),
                    };
                    checks.push(smoke_check_item("basic_response", "Short text response", CheckOutcome::Passed, probe.wall_ms, detail, Some("text")));
                } else {
                    checks.push(smoke_check_item("basic_response", "Short text response", CheckOutcome::Failed, probe.wall_ms, "Model returned an empty response.", None));
                }
            }
            Err((timed_out, msg)) => checks.push(smoke_check_item(
                "basic_response",
                "Short text response",
                if timed_out { CheckOutcome::Inconclusive } else { CheckOutcome::Failed },
                0,
                if timed_out { format!("Timed out after {}s (never counted as pass).", timeout.as_secs()) } else { msg },
                None,
            )),
        }
    }
    // 4. Optional short strict JSON fixture (only grants `json_schema` on actual parse pass)
    if req.run_json_fixture {
        if !endpoint_ok {
            checks.push(smoke_check_item("json_fixture", "Strict JSON fixture", CheckOutcome::Skipped, 0, "Skipped because endpoint was unavailable or warming.", None));
        } else {
            let t2 = Instant::now();
            let body = serde_json::json!({
                "model": req.model_id,
                "messages": [{"role": "user", "content": "Return only valid JSON: {\"status\":\"ok\"}"}],
                "response_format": {"type": "json_object"},
                "max_tokens": 32,
                "temperature": 0.0
            });
            let json_res = client.post(format!("{base}/v1/chat/completions")).json(&body).send().await;
            let dur_ms = t2.elapsed().as_millis() as u64;
            match json_res {
                Ok(r) if r.status().is_success() => {
                    let content = r.json::<serde_json::Value>().await.ok()
                        .and_then(|v| v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(str::to_string)).unwrap_or_default();
                    let valid_obj = serde_json::from_str::<serde_json::Value>(content.trim()).ok()
                        .is_some_and(|v| v.as_object().is_some_and(|o| o.get("status").and_then(|s| s.as_str()) == Some("ok")));
                    checks.push(smoke_check_item("json_fixture", "Strict JSON fixture", if valid_obj { CheckOutcome::Passed } else { CheckOutcome::Failed }, dur_ms, if valid_obj { "Returned valid JSON matching fixture schema." } else { "Output did not match required JSON fixture." }, valid_obj.then_some("json_schema")));
                }
                Ok(r) => checks.push(smoke_check_item("json_fixture", "Strict JSON fixture", CheckOutcome::Failed, dur_ms, format!("JSON fixture returned HTTP {}.", r.status().as_u16()), None)),
                Err(e) => checks.push(smoke_check_item("json_fixture", "Strict JSON fixture", if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed }, dur_ms, if e.is_timeout() { "JSON fixture timed out (inconclusive).".into() } else { e.to_string() }, None)),
            }
        }
    }
    let fp = req.profile.compute_fingerprint();
    Ok(EvaluationRun {
        run_id: Uuid::new_v4().to_string(),
        artifact_id: req.artifact_id,
        profile_id: req.profile.profile_id,
        profile_fingerprint: fp,
        suite_version: "smoke-v2".into(),
        hardware_summary: req.hardware_summary,
        cold_load: req.cold_load,
        recorded_at: Utc::now(),
        load_ms: None,
        ttft_ms,
        tok_per_sec,
        measurement_version,
        first_gen_token_ms,
        first_visible_token_ms,
        decode_ms_excl_prefill,
        prompt_tokens,
        completion_tokens,
        phase_trace,
        checks,
    })
}
// ---- Milestone 1B: Dedicated Apple Silicon MLX Snapshot Profile ----
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct HfMlxInspection { pub repo_id: String, pub commit_sha: String,
    pub browser_url: String, pub gated: bool, pub gated_notice: Option<String>, pub license: Option<String>, pub mlx_metadata: Option<MlxSnapshotMetadata>,
    pub artifact: Option<ModelArtifact>, pub download_specs: Vec<ModelFileSpec>, pub missing_indexed_shards: Vec<String>, pub compatibility: CompatibilityVerdict,
    pub privacy_notice: String, }
fn parse_mlx_config_json(raw: &[u8]) -> Result<MlxSnapshotMetadata, StudioError> { let v: serde_json::Value = serde_json::from_slice(raw)?;
    let model_type = v.get("model_type").and_then(|s| s.as_str()).map(str::to_string).or_else(|| v.pointer("/text_config/model_type").and_then(|s| s.as_str()).map(str::to_string));
    let architectures = v.get("architectures").and_then(|a| a.as_array()).map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let pick_u32 = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).or_else(|| v.get("text_config").and_then(|t| t.get(*k))).and_then(|n| n.as_u64()).map(|n| n.min(u64::from(u32::MAX)) as u32));
    let quant = v.get("quantization").or_else(|| v.get("quantization_config"));
    let quantization_bits = quant.and_then(|q| q.get("bits")).and_then(|n| n.as_u64()).map(|n| n as u32);
    let quantization_group_size = quant.and_then(|q| q.get("group_size")).and_then(|n| n.as_u64()).map(|n| n as u32);
    let requires_vlm_factory = model_type.as_deref() == Some("qwen4_exp");
    let has_vision_config = requires_vlm_factory || v.get("vision_config").is_some() || v.get("visual").is_some(); Ok(MlxSnapshotMetadata { model_type, architectures,
        max_position_embeddings: pick_u32(&["max_position_embeddings", "max_seq_len"]), hidden_size: pick_u32(&["hidden_size", "n_embd"]),
        num_hidden_layers: pick_u32(&["num_hidden_layers", "n_layer"]), num_key_value_heads: pick_u32(&["num_key_value_heads", "num_attention_heads"]),
        quantization_bits, quantization_group_size, shard_count: 0, has_tokenizer: false, has_chat_template: false,
        has_vision_config, has_vision_processor: false, requires_vlm_factory, }) }
pub fn classify_mlx_compatibility(meta: &MlxSnapshotMetadata, is_apple_silicon: bool, missing_shards: &[String],) -> CompatibilityVerdict { if !is_apple_silicon {
        return CompatibilityVerdict::Unsupported {
            reason: "Apple Silicon macOS is required to run MLX snapshots locally (use a GGUF artifact on this device, or run MLX on a paired Apple Silicon Mac).".into(), }; }
    if meta.shard_count == 0 { return CompatibilityVerdict::Unsupported { reason: "Snapshot contains no .safetensors weight shards.".into() }; }
    if !missing_shards.is_empty() { return CompatibilityVerdict::Unsupported {
            reason: format!("Incomplete MLX snapshot: missing {} shard(s) referenced by model.safetensors.index.json ({}).", missing_shards.len(), missing_shards.iter().take(3).cloned().collect::<Vec<_>>().join(", ")),
        }; }
    if !meta.has_tokenizer { return CompatibilityVerdict::MetadataIncomplete { reason: "Snapshot is missing tokenizer.json / tokenizer_config.json.".into() }; }
    let Some(raw_ty) = meta.model_type.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return CompatibilityVerdict::MetadataIncomplete { reason: "config.json did not declare `model_type`.".into() }; }; let ty = raw_ty.to_ascii_lowercase();
    if SUPPORTED_MLX_MODEL_TYPES.contains(&ty.as_str()) { CompatibilityVerdict::Supported } else if EXPERIMENTAL_MLX_MODEL_TYPES.contains(&ty.as_str()) {
        CompatibilityVerdict::Experimental { reason: format!("MLX model_type `{raw_ty}` is marked experimental in Cloak's vmlx-swift runner; verify with a Quick Smoke Check."), }
    } else { CompatibilityVerdict::Unsupported { reason: format!("MLX model_type `{raw_ty}` is not in Cloak's supported vmlx-swift profile."), } } }
pub fn estimate_mlx_memory_range(files: &[ArtifactFileEntry], meta: Option<&MlxSnapshotMetadata>, context_tokens: u32, concurrency: u32, host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,) -> EstimatedMemoryRange { let synth_gguf = meta.map(|m| GgufMetadata { context_length: m.max_position_embeddings,
        block_count: m.num_hidden_layers, embedding_length: m.hidden_size, head_count_kv: m.num_key_value_heads,..Default::default() });
    estimate_gguf_memory_range(files, synth_gguf.as_ref(), context_tokens, "f16", "metal-mlx", concurrency, host_ram_bytes, host_free_disk_bytes) }
fn parse_safetensors_index_shards(raw: &[u8]) -> Vec<String> { let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw) else { return Vec::new(); };
    let Some(map) = v.get("weight_map").and_then(|w| w.as_object()) else { return Vec::new(); }; let mut set = BTreeSet::new(); for val in map.values() {
        if let Some(s) = val.as_str() { set.insert(s.to_string()); } } set.into_iter().collect() }
fn detect_mlx_tensor_encoding(
    cfg_raw: &[u8],
    meta: &MlxSnapshotMetadata,
    present_names: &BTreeSet<String>,
    local_dir: Option<&Path>,
    allowed_root: Option<&Path>,
) -> TensorEncoding {
    let v = serde_json::from_slice::<serde_json::Value>(cfg_raw).ok();
    let oqh_block = v.as_ref().and_then(|root| {
        root.get("omlx_oqh").or_else(|| {
            root.get("quantization")
                .or_else(|| root.get("quantization_config"))
                .filter(|q| q.get("mode").and_then(|m| m.as_str()).is_some_and(|m| m.eq_ignore_ascii_case("omlx_oqh")))
        })
    });
    if let Some(oqh) = oqh_block {
        let variant_str = oqh.get("variant").or_else(|| oqh.get("code_type")).and_then(|s| s.as_str()).unwrap_or("");
        let ver = oqh.get("version").and_then(|n| n.as_u64()).unwrap_or_else(|| {
            if variant_str.to_ascii_lowercase().contains("v2") || variant_str.to_ascii_lowercase().contains("trellis") { 2 } else { 1 }
        });
        let avg_x100 = oqh.get("avg_bits").or_else(|| oqh.get("bpw")).and_then(|n| n.as_f64()).map(|f| (f * 100.0).round() as u32);
        if ver >= 2 {
            let variant = if variant_str.is_empty() { "trellis-v2".to_string() } else { variant_str.to_string() };
            let bits = oqh.get("trellis_bits").or_else(|| oqh.get("bits")).and_then(|n| n.as_u64()).map(|n| n as u32);
            return TensorEncoding::OqhTrellisV2 { variant, trellis_bits: bits };
        }
        let had = oqh.get("hadamard_block").or_else(|| oqh.get("block_size")).and_then(|n| n.as_u64()).map(|n| n as u32);
        return TensorEncoding::OqhHadamardV1 { avg_bits_x100: avg_x100, hadamard_block: had };
    }
    if local_dir.is_some_and(|d| resolve_cache_entry_file(&d.join("packed/experts/codebook.safetensors"), allowed_root).is_some()) {
        return TensorEncoding::OqhTrellisV2 { variant: "inkling_packed_v1".into(), trellis_bits: Some(2) };
    }
    if present_names.contains("jang_config.json") {
        let jang = local_dir
            .and_then(|d| resolve_cache_entry_file(&d.join("jang_config.json"), allowed_root))
            .and_then(|(p, _)| read_file_bounded(&p, MAX_MLX_CONFIG_BYTES).ok().flatten())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let avg_x100 = jang.as_ref().and_then(|j| j.get("avg_bits").or_else(|| j.get("bpw"))).and_then(|n| n.as_f64()).map(|f| (f * 100.0).round() as u32);
        let had = jang.as_ref().and_then(|j| j.get("hadamard_block").or_else(|| j.get("block_size"))).and_then(|n| n.as_u64()).map(|n| n as u32);
        return TensorEncoding::OqhHadamardV1 { avg_bits_x100: avg_x100, hadamard_block: had };
    }
    let has_exl3_v2 = present_names.contains("mlx-exl3-v2.json") || present_names.contains("q6_overlay.safetensors");
    if has_exl3_v2 {
        let manifest = local_dir
            .and_then(|d| resolve_cache_entry_file(&d.join("mlx-exl3-v2.json"), allowed_root))
            .and_then(|(p, _)| read_file_bounded(&p, MAX_MLX_CONFIG_BYTES).ok().flatten())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let avg_bpw_x100 = manifest.as_ref().and_then(|m| m.get("avg_bpw").or_else(|| m.get("bpw"))).and_then(|n| n.as_f64()).map(|f| (f * 100.0).round() as u32);
        let mut overlay_sha256 = manifest.as_ref().and_then(|m| m.get("overlay_sha256")).and_then(|s| s.as_str()).unwrap_or("").to_string();
        if overlay_sha256.is_empty()
            && let Some((overlay_path, meta_ov)) = local_dir.and_then(|d| resolve_cache_entry_file(&d.join("q6_overlay.safetensors"), allowed_root))
            && meta_ov.len() <= MAX_OVERLAY_BYTES
            && let Ok(digest) = sha256_file_streaming(&overlay_path)
        {
            overlay_sha256 = digest;
        }
        let overlay_tensor_count = manifest.as_ref().and_then(|m| m.get("overlay_tensor_count")).and_then(|n| n.as_u64()).unwrap_or(160) as u32;
        let total_tensor_count = manifest.as_ref().and_then(|m| m.get("total_tensor_count")).and_then(|n| n.as_u64()).unwrap_or(480) as u32;
        return TensorEncoding::Exl3MlxQ6Overlay { avg_bpw_x100, overlay_sha256, overlay_tensor_count, total_tensor_count };
    }
    let quant_method = v.as_ref()
        .and_then(|root| root.get("quantization_config").or_else(|| root.get("quantization")))
        .and_then(|q| q.get("quant_method"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    if quant_method.eq_ignore_ascii_case("exl3") || present_names.contains("exl3_config.json") {
        let bpw = v.as_ref().and_then(|r| r.pointer("/quantization_config/bpw")).and_then(|n| n.as_f64()).map(|f| (f * 100.0).round() as u32);
        return TensorEncoding::Exl3 { avg_bpw_x100: bpw };
    }
    if let Some(bits) = meta.quantization_bits {
        return TensorEncoding::MlxAffine { bits, group_size: meta.quantization_group_size.unwrap_or(64) };
    }
    TensorEncoding::Bf16OrFp16
}
fn is_mlx_support_file(name: &str) -> Option<&'static str> { let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "config.json" | "generation_config.json" | "model.safetensors.index.json" | "jang_config.json" | "exl3_config.json" | "mlx-exl3-v2.json") { return Some("config"); }
    if lower == "tokenizer.json" || lower == "tokenizer_config.json" || lower == "tokenizer.model" || lower == "special_tokens_map.json" || lower == "vocab.json" || lower == "merges.txt" || lower == "chat_template.jinja" || lower == "chat_template.json" { return Some("tokenizer"); }
    if lower == "preprocessor_config.json" || lower == "processor_config.json" || lower == "video_preprocessor_config.json" { return Some("processor"); }
    if lower.ends_with(".safetensors") { return Some("weights"); } None }
/// 100% offline inspection of a local Apple Silicon MLX snapshot directory.
pub fn inspect_local_mlx_dir(dir: &Path, is_apple_silicon: bool, host_ram_bytes: u64, host_free_disk_bytes: Option<u64>,) -> Result<ModelArtifact, StudioError> {
    if !dir.is_dir() { return Err(StudioError::InvalidRef(format!("directory not found: {}", dir.display()))); }
    let allowed_root = hf_cache_repo_root(dir);
    let Some((cfg_resolved, _)) = resolve_cache_entry_file(&dir.join("config.json"), allowed_root.as_deref()) else {
        return Err(StudioError::InvalidRef("directory does not contain config.json (not an MLX snapshot)".into()));
    };
    let Some(cfg_bytes) = read_file_bounded(&cfg_resolved, MAX_MLX_CONFIG_BYTES)? else {
        return Err(StudioError::InvalidRef("config.json exceeds bounded inspection limit (256 KiB)".into()));
    };
    let mut meta = parse_mlx_config_json(&cfg_bytes)?; let cfg_sha = hex::encode(Sha256::digest(&cfg_bytes)); let mut present_names = BTreeSet::new(); let mut files = Vec::new();
    let mut shard_count = 0u32;
    for entry in fs::read_dir(dir)?.take(MAX_MLX_DIR_ENTRIES) {
        let entry = entry?;
        let Some((_, meta_f)) = resolve_cache_entry_file(&entry.path(), allowed_root.as_deref()) else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(role) = is_mlx_support_file(&name) {
            present_names.insert(name.clone());
            if role == "weights" { shard_count += 1; }
            let sha = if name == "config.json" { Some(cfg_sha.clone()) } else { None };
            files.push(ArtifactFileEntry { path: name, size_bytes: Some(meta_f.len()), sha256: sha, role: role.into() });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let idx_bytes = resolve_cache_entry_file(&dir.join("model.safetensors.index.json"), allowed_root.as_deref())
        .and_then(|(p, _)| read_file_bounded(&p, MAX_MLX_INDEX_BYTES).ok().flatten());
    let (missing_shards, compatibility, resource_estimate) = finalize_mlx_inspection(
        &mut meta,
        &present_names,
        shard_count,
        idx_bytes.as_deref(),
        &files,
        MlxHostCaps { is_apple_silicon, host_ram_bytes, host_free_disk_bytes },
    );
    let folder_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("mlx-snapshot").to_string(); let mut id_h = Sha256::new();
    id_h.update(format!("{}|{}|{}", dir.display(), cfg_sha, shard_count).as_bytes()); let artifact_id = format!("local-mlx-{}", &hex::encode(id_h.finalize())[..16]);
    // Local MLX inspection hashes config.json only; do NOT claim files_verified until every shard is hashed.
    let files_verified = missing_shards.is_empty() && shard_count > 0 && all_required_files_hashed(&files);
    let badge_text = if files_verified { PINNED_VERIFIED_BADGE.into() } else if !missing_shards.is_empty() {
        format!("Incomplete local MLX snapshot — {} missing shard(s)", missing_shards.len())
    } else { "Local MLX snapshot inspected · Full shard SHA-256 not yet verified".into() };
    let tensor_encoding = detect_mlx_tensor_encoding(&cfg_bytes, &meta, &present_names, Some(dir), allowed_root.as_deref());
    Ok(ModelArtifact { artifact_id, display_name: folder_name, format: ArtifactFormat::MlxSnapshot,
        container_format: Some(ContainerFormat::SafetensorsDirectory), tensor_encoding: Some(tensor_encoding),
        provenance: ArtifactProvenance::LocalFile { path: dir.to_string_lossy().into_owned() }, files, gguf_metadata: None, mlx_metadata: Some(meta),
        split_shard_count: shard_count.max(1), has_mmproj_sibling: false, compatibility, resource_estimate, local_dir: Some(dir.to_string_lossy().into_owned()),
        files_verified, distribution_trust: DistributionTrustStatus::LocalUnverifiedImport, installed_at: Some(Utc::now()), badge_text, }) }
async fn fetch_bounded_small_file(client: &reqwest::Client, url: &str, bearer_token: Option<&str>, max_bytes: usize,) -> Result<Vec<u8>, StudioError> {
    let mut req = client.get(url); if let Some(tok) = bearer_token.filter(|s| !s.trim().is_empty()) { req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim())); }
    let mut resp = req.send().await.map_err(|e| StudioError::Network(e.to_string()))?; if !resp.status().is_success() {
        return Err(StudioError::Network(format!("HTTP {} fetching {}", resp.status().as_u16(), url))); } let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| StudioError::Network(e.to_string()))? { if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(StudioError::Network(format!("file exceeded bounded metadata limit ({max_bytes} bytes)"))); } out.extend_from_slice(&chunk); } Ok(out) }
/// Inspects an Apple Silicon MLX snapshot repository on Hugging Face (e.g. `mlx-community/...`),
/// fetching ONLY bounded JSON metadata (`config.json` and optional `model.safetensors.index.json`),
/// never downloading safetensors weights during inspection.
pub async fn inspect_hf_mlx_repo(repo_ref: &str, config: &HfInspectConfig,) -> Result<HfMlxInspection, StudioError> {
    let HfRepoMeta { repo_id, base, browser_url, client, api, commit_sha, gated, license } = match fetch_hf_model_metadata(repo_ref, config, "Hugging Face MLX repository inspection").await? {
        HfMetaFetch::Ready(m) => *m,
        HfMetaFetch::Gated { repo_id, browser_url } => return Ok(HfMlxInspection {
            repo_id, commit_sha: String::new(), browser_url, gated: true, gated_notice: Some(HF_GATED_NOTICE.into()), license: None,
            mlx_metadata: None, artifact: None, download_specs: Vec::new(), missing_indexed_shards: Vec::new(),
            compatibility: CompatibilityVerdict::Unsupported { reason: "Gated or private MLX repository requires Hugging Face approval/authentication.".into() },
            privacy_notice: HF_PRIVACY_NOTICE.into(),
        }),
    };
    let mut files = Vec::new(); let mut download_specs = Vec::new();
    let mut present_names = BTreeSet::new(); let mut shard_count = 0u32; for s in &api.siblings { let Some(role) = is_mlx_support_file(&s.rfilename) else { continue; };
        present_names.insert(s.rfilename.clone()); if role == "weights" { shard_count += 1; } let sz = s.lfs.as_ref().and_then(|l| l.size).or(s.size);
        let sha = s.lfs.as_ref().and_then(|l| l.oid.clone()); files.push(ArtifactFileEntry { path: s.rfilename.clone(), size_bytes: sz, sha256: sha.clone(), role: role.into() });
        if let (Some(size), Some(sha256)) = (sz, sha) { download_specs.push(ModelFileSpec { path: s.rfilename.clone(), remote_path: s.rfilename.clone(),
                source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256, }); } }
    if !present_names.contains("config.json") || shard_count == 0 { let has_gguf = api.siblings.iter().any(|s| s.rfilename.to_ascii_lowercase().ends_with(".gguf"));
        let reason = if has_gguf { "Repository contains GGUF weights rather than an MLX safetensors snapshot; use the GGUF inspector.".into() } else {
            "Repository is missing config.json or .safetensors weight shards required for an MLX snapshot.".into() }; return Ok(HfMlxInspection {
            repo_id, commit_sha, browser_url, gated, gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
            mlx_metadata: None, artifact: None, download_specs: Vec::new(), missing_indexed_shards: Vec::new(),
            compatibility: CompatibilityVerdict::Unsupported { reason }, privacy_notice: HF_PRIVACY_NOTICE.into(), }); }
    let cfg_url = format!("{base}/{repo_id}/resolve/{commit_sha}/config.json");
    let cfg_bytes = fetch_bounded_small_file(&client, &cfg_url, config.bearer_token.as_deref(), MAX_MLX_CONFIG_BYTES).await?; let mut meta = parse_mlx_config_json(&cfg_bytes)?;
    let idx_bytes = if present_names.contains("model.safetensors.index.json") {
        let idx_url = format!("{base}/{repo_id}/resolve/{commit_sha}/model.safetensors.index.json");
        fetch_bounded_small_file(&client, &idx_url, config.bearer_token.as_deref(), MAX_MLX_INDEX_BYTES).await.ok()
    } else { None };
    let (missing_indexed_shards, compatibility, resource_estimate) = finalize_mlx_inspection(
        &mut meta,
        &present_names,
        shard_count,
        idx_bytes.as_deref(),
        &files,
        MlxHostCaps {
            is_apple_silicon: config.is_apple_silicon,
            host_ram_bytes: config.host_ram_bytes,
            host_free_disk_bytes: config.host_free_disk_bytes,
        },
    );
    let artifact_id = make_hf_artifact_id("mlx", &repo_id, &format!("mlx:{repo_id}@{commit_sha}"));
    let quant_note = meta.quantization_bits.map(|b| format!(" ({b}-bit MLX)")).unwrap_or_else(|| " (MLX)".into());
    let tensor_encoding = detect_mlx_tensor_encoding(&cfg_bytes, &meta, &present_names, None, None);
    let display_name = format!("{}{}", repo_id.split('/').next_back().unwrap_or(&repo_id), quant_note); let artifact = ModelArtifact {
        artifact_id, display_name, format: ArtifactFormat::MlxSnapshot,
        container_format: Some(ContainerFormat::SafetensorsDirectory), tensor_encoding: Some(tensor_encoding),
        provenance: ArtifactProvenance::HuggingFace { repo_id: repo_id.clone(), revision: commit_sha.clone(), gated, browser_url: browser_url.clone() },
        files, gguf_metadata: None, mlx_metadata: Some(meta.clone()), split_shard_count: shard_count, has_mmproj_sibling: false,
        compatibility: compatibility.clone(), resource_estimate, local_dir: None, files_verified: false,
        distribution_trust: DistributionTrustStatus::LocalUnverifiedImport, installed_at: None,
        badge_text: format!("Pinned MLX commit {} · Not yet installed", &commit_sha[..commit_sha.len().min(10)]), }; Ok(HfMlxInspection {
        repo_id, commit_sha, browser_url, gated, gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
        mlx_metadata: Some(meta), artifact: Some(artifact), download_specs, missing_indexed_shards, compatibility, privacy_notice: HF_PRIVACY_NOTICE.into(), }) }
pub async fn search_hf_mlx_repos(query: &str, limit: usize, config: &HfInspectConfig,) -> Result<HfSearchResponse, StudioError> {
    search_hf_repos(query, limit, config, "mlx", "Hugging Face MLX model search", "Hugging Face MLX search").await
}
#[cfg(test)]
mod tests { use super::*; use axum::{Router, http::{HeaderMap, StatusCode, Uri}, routing::{get, post}};
    fn ps(b: &mut Vec<u8>, s: &str) { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); }
    fn kv_s(b: &mut Vec<u8>, k: &str, v: &str) { ps(b, k); b.extend_from_slice(&8u32.to_le_bytes()); ps(b, v); }
    fn kv_u(b: &mut Vec<u8>, k: &str, v: u32) { ps(b, k); b.extend_from_slice(&4u32.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes()); }
    fn build_test_gguf(arch: &str, pad_scores_count: usize) -> Vec<u8> { let kv_count = if pad_scores_count > 0 { 5u64 } else { 4u64 };
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &64u64.to_le_bytes(), &kv_count.to_le_bytes()].concat(); kv_s(&mut raw, "general.architecture", arch);
        kv_s(&mut raw, "general.name", "Test-Qwen3-4B"); if pad_scores_count > 0 { ps(&mut raw, "tokenizer.ggml.scores");
            raw.extend_from_slice(&[9u32.to_le_bytes(), 6u32.to_le_bytes()].concat()); raw.extend_from_slice(&(pad_scores_count as u64).to_le_bytes());
            raw.resize(raw.len() + pad_scores_count * 4, 0); } kv_u(&mut raw, &format!("{arch}.context_length"), 32_768); kv_u(&mut raw, &format!("{arch}.block_count"), 36);
        raw.resize(raw.len() + 1024, 0); raw } struct MemRangeFetcher { bytes: Vec<u8>, ignore_range_200: bool, mutate_etag_after: Option<usize>, calls: usize, }
    impl RangeFetcher for MemRangeFetcher {
        fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError> { self.calls += 1; if self.ignore_range_200 {
                return Ok(RangeResponse { status: 200, body: Vec::new(), content_range_start: None, content_range_end: None, total_size: None, etag: Some("\"v1\"".into()) }); }
            let total = self.bytes.len() as u64; let s = start as usize; let e = (end_inclusive.min(total - 1)) as usize; let slice = self.bytes[s..=e].to_vec();
            assert!(slice.len() <= max_body_bytes); let etag = if self.mutate_etag_after.is_some_and(|n| self.calls > n) { "\"v2\"" } else { "\"v1\"" }; Ok(RangeResponse {
                status: 206, body: slice, content_range_start: Some(start), content_range_end: Some(e as u64), total_size: Some(total), etag: Some(etag.into()), }) } }
    #[test]
    fn bounded_remote_range_reader_handles_small_followup_200_etag_drift_and_budget() {
        // 1. Small header completes in 1 range request
        let small = build_test_gguf("qwen3", 0);
        let (res, stats) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: small, ignore_range_200: false, mutate_etag_after: None, calls: 0 });
        let meta = res.expect("small header should parse"); assert_eq!(meta.architecture.as_deref(), Some("qwen3")); assert_eq!(meta.context_length, Some(32_768));
        assert_eq!(stats.requests_used, 1);
        // 2. Large skipped array forces follow-up Range fetch (> 64 KiB) and succeeds cleanly
        let multi = build_test_gguf("qwen3", 40_000); // 160 KiB skipped array
        let (res2, stats2) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: false, mutate_etag_after: None, calls: 0 });
        assert_eq!(res2.expect("multi-range header should parse").context_length, Some(32_768)); assert_eq!(stats2.requests_used, 2);
        // 3. Server ignores Range (returns 200 OK) -> fail closed immediately!
        let (res3, stats3) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: true, mutate_etag_after: None, calls: 0 });
        assert!(matches!(res3, Err(CompatibilityVerdict::MetadataIncomplete { ref reason }) if reason.contains("200 OK"))); assert_eq!(stats3.bytes_fetched, 0);
        // 4. ETag changes between initial and follow-up range -> aborts fail closed
        let (res4, _) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: false, mutate_etag_after: Some(1), calls: 0 });
        assert!(matches!(res4, Err(CompatibilityVerdict::MetadataIncomplete { ref reason }) if reason.contains("ETag")));
        // 5. Budget exhaustion (tiny max_requests = 1 on multi-range file) -> MetadataIncomplete
        let mut r = BoundedRemoteRangeReader::with_limits(MemRangeFetcher { bytes: multi, ignore_range_200: false, mutate_etag_after: None, calls: 0 },
            1, 64 * 1024, 64 * 1024, 64 * 1024,); assert!(parse_gguf_header_reader(&mut r).is_err());
        assert!(matches!(r.last_range_error(), Some(RemoteRangeError::BudgetExceeded { .. }))); }
    #[test]
    fn verified_download_requires_every_pinned_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let weights = dir.join("demo.gguf");
        fs::write(&weights, build_test_gguf("qwen3", 0)).unwrap();
        fs::write(dir.join("mmproj-demo.gguf"), b"projection").unwrap();
        let mut art = inspect_local_gguf_file(&weights, 32 << 30, None).unwrap();
        let specs: Vec<_> = art.files.iter().map(|f| ModelFileSpec {
            path: f.path.clone(), remote_path: f.path.clone(), source_repo: "org/demo".into(), source_revision: "a".repeat(40),
            size: f.size_bytes.unwrap(), sha256: f.sha256.clone().unwrap(),
        }).collect();
        assert_eq!(specs.len(), 2);
        art.files_verified = false;
        art.badge_text.clear();
        let profile = ExecutionProfile::default_for_artifact(&art, "built-in", "cpu");
        let mut store = PinnedArtifactStore::open(dir);
        let partial = crate::models::verify_and_mint_install_receipt(&art.artifact_id, dir, &specs[..1]).unwrap();
        assert!(matches!(store.pin_verified_download(art.clone(), profile.clone(), &partial), Err(StudioError::InvalidRef(_))));
        let receipt = crate::models::verify_and_mint_install_receipt(&art.artifact_id, dir, &specs).unwrap();
        let mut mismatched = art.clone();
        mismatched.files[0].sha256 = Some("0".repeat(64));
        assert!(matches!(store.pin_verified_download(mismatched, profile.clone(), &receipt), Err(StudioError::InvalidRef(_))));
        assert!(store.data.artifacts.is_empty() && store.data.profiles.is_empty());
        assert!(store.data.active_artifact_id.is_none() && !store.path.exists());
        art.files[0].sha256 = Some(specs[0].sha256.to_ascii_uppercase());
        art.files[1].sha256 = None;
        assert!(store.pin_verified_download(art, profile, &receipt).unwrap());
        let pinned = &store.data.artifacts[0];
        assert!(pinned.files_verified && all_required_files_hashed(&pinned.files));
        assert_eq!(pinned.badge_text, PINNED_VERIFIED_BADGE);
    }
    #[test]
    fn local_import_split_detection_side_by_side_pinning_and_profile_invalidation() {
        assert_eq!(detect_split_gguf_shard("Qwen3-32B-Q4_K_M-00001-of-00003.gguf"), Some(("Qwen3-32B-Q4_K_M".into(), 1, 3)));
        assert_eq!(detect_split_gguf_shard("evil-00001-of-99999.gguf"), None);
        assert_eq!(detect_split_gguf_shard("single-Q4_K_M.gguf"), None);
        assert_eq!(normalize_hf_repo_id("https://huggingface.co/Qwen/Qwen3-8B-GGUF/tree/main").unwrap(), "Qwen/Qwen3-8B-GGUF");
        assert!(normalize_hf_repo_id("https://evil.example/Qwen/Qwen3").is_err()); assert!(normalize_hf_repo_id("../etc/passwd").is_err()); let tmp = tempfile::tempdir().unwrap();
        let gguf_path = tmp.path().join("demo-q4_k_m.gguf"); fs::write(&gguf_path, build_test_gguf("qwen3", 0)).unwrap();
        fs::write(tmp.path().join("mmproj-demo-f16.gguf"), b"fake-mmproj").unwrap();
        let art1 = inspect_local_gguf_file(&gguf_path, 32 * 1_073_741_824, Some(100 * 1_073_741_824)).unwrap(); assert_eq!(art1.compatibility, CompatibilityVerdict::Supported);
        assert!(art1.files_verified && art1.has_mmproj_sibling && all_required_files_hashed(&art1.files)); assert_eq!(art1.badge_text, PINNED_VERIFIED_BADGE);
        assert_eq!(art1.distribution_trust, DistributionTrustStatus::LocalUnverifiedImport);
        // Incomplete split GGUF (shard 2 missing) MUST NOT mark files_verified = true!
        let split_dir = tmp.path().join("split"); fs::create_dir_all(&split_dir).unwrap();
        let s1 = split_dir.join("demo-Q4_K_M-00001-of-00002.gguf"); fs::write(&s1, build_test_gguf("qwen3", 0)).unwrap();
        let partial_split = inspect_local_gguf_file(&s1, 32 * 1_073_741_824, None).unwrap();
        assert!(!partial_split.files_verified, "missing sibling shard must not set files_verified = true");
        assert_eq!(art1.resource_estimate.performance_status, "Not measured on this device"); assert!(art1.resource_estimate.min_ram_bytes < art1.resource_estimate.max_ram_bytes);
        // Pin two distinct artifacts side-by-side without overwriting
        let mut store = PinnedArtifactStore::open(tmp.path()); let p1 = ExecutionProfile::default_for_artifact(&art1, "b5200", "metal");
        assert!(store.pin_side_by_side(art1.clone(), p1.clone()).unwrap()); let mut art2 = art1.clone(); art2.artifact_id = "local-gguf-second".into();
        let p2 = ExecutionProfile::default_for_artifact(&art2, "b5200", "metal"); assert!(store.pin_side_by_side(art2, p2).unwrap()); assert_eq!(store.data.artifacts.len(), 2);
        // EvaluationRun bound to profile fingerprint is invalidated when profile settings change
        let run = EvaluationRun { run_id: "run-1".into(), artifact_id: art1.artifact_id.clone(), profile_id: p1.profile_id.clone(),
            profile_fingerprint: p1.fingerprint.clone(), suite_version: "smoke-v1".into(), hardware_summary: "M4 Max".into(),
            cold_load: true, recorded_at: Utc::now(), load_ms: Some(120), ttft_ms: Some(45), tok_per_sec: Some(65.0),
            measurement_version: None, first_gen_token_ms: None, first_visible_token_ms: None, decode_ms_excl_prefill: None,
            prompt_tokens: None, completion_tokens: None, phase_trace: None,
            checks: vec![EvaluationCheckResult { id: "json_fixture".into(), title: "JSON".into(), outcome: CheckOutcome::Passed, duration_ms: 40, detail: "ok".into(), capability_tag: Some("json_schema".into()) }],
        }; store.record_evaluation(run).unwrap(); assert_eq!(store.valid_evaluations_for(&p1).len(), 1); let spec = store.export_connected_app_spec(&art1.artifact_id).unwrap();
        assert!(spec.supports_json_schema && spec.input_modalities.contains(&"image".to_string())); assert_eq!(spec.context_window, 32_768); let mut mutated_p1 = p1.clone();
        mutated_p1.kv_cache_type_k = "q4_0".into(); mutated_p1.refresh_fingerprint(); assert_ne!(mutated_p1.fingerprint, p1.fingerprint);
        assert!(store.valid_evaluations_for(&mutated_p1).is_empty(), "mutated execution profile must not inherit prior evaluation evidence"); }
    #[tokio::test]
    async fn hf_inspect_search_offline_enforcement_and_loopback_smoke_check() { let gguf = build_test_gguf("llama", 20_000); // > 64 KiB to exercise multi-range HTTP
        let gguf_clone = gguf.clone(); let app = Router::new().route("/api/models/org/demo-gguf", get(|| async { axum::Json(serde_json::json!({ "sha": "abc123def4567890",
                    "gated": false, "tags": ["gguf", "license:apache-2.0"], "siblings": [
                        { "rfilename": "demo-Q4_K_M.gguf", "size": 90000, "lfs": { "oid": "1111111111111111111111111111111111111111111111111111111111111111", "size": 90000 } }] }))
            })).route("/api/models", get(|uri: Uri| async move { let term = uri.query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("search=")).unwrap_or("");
                axum::Json(serde_json::json!([{ "id": format!("org/{term}-gguf"), "author": "org", "downloads": 4200, "likes": 99, "gated": false, "tags": ["gguf"] }])) }))
            .route("/org/demo-gguf/resolve/abc123def4567890/demo-Q4_K_M.gguf", get(move |headers: HeaderMap| { let data = gguf_clone.clone(); async move {
                    let range = headers.get(RANGE).and_then(|v| v.to_str().ok()).unwrap_or(""); let span = range.strip_prefix("bytes=").unwrap_or("0-0");
                    let (s, e) = span.split_once('-').unwrap(); let start: usize = s.parse().unwrap(); let end: usize = e.parse::<usize>().unwrap().min(data.len() - 1);
                    let mut out_headers = HeaderMap::new(); out_headers.insert(CONTENT_RANGE, format!("bytes {start}-{end}/{}", data.len()).parse().unwrap());
                    out_headers.insert(ETAG, "\"etag-demo\"".parse().unwrap()); (StatusCode::PARTIAL_CONTENT, out_headers, data[start..=end].to_vec()) } }))
            .route("/v1/models", get(|| async { axum::Json(serde_json::json!({ "data": [{ "id": "demo" }] })) }))
            .route("/v1/chat/completions", post(|axum::Json(body): axum::Json<serde_json::Value>| async move { let want_json = body.get("response_format").is_some();
                let reply = if want_json { "{\"status\":\"ok\"}" } else { "OK" };
                axum::Json(serde_json::json!({ "choices": [{ "message": { "content": reply } }], "usage": { "completion_tokens": 4 } })) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); }); let base = format!("http://{addr}");
        // Offline session and LocalOnly both block HF inspect and search fail-closed
        let offline_cfg = HfInspectConfig { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: true, base_url: base.clone(), ..Default::default() };
        assert!(matches!(inspect_hf_gguf_repo("org/demo-gguf", None, &offline_cfg).await, Err(StudioError::PolicyBlocked(_))));
        assert!(matches!(search_hf_gguf_repos("qwen", 5, &offline_cfg).await, Err(StudioError::PolicyBlocked(_))));
        let local_only_cfg = HfInspectConfig { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false, base_url: base.clone(), ..Default::default() };
        assert!(matches!(inspect_hf_gguf_repo("org/demo-gguf", None, &local_only_cfg).await, Err(StudioError::PolicyBlocked(_))));
        assert!(matches!(search_hf_gguf_repos("qwen", 5, &local_only_cfg).await, Err(StudioError::PolicyBlocked(_))));
        // PrivateCloud (All modes) online explicit provisioning succeeds with immutable commit SHA + bounded multi-range inspection
        let online_cfg = HfInspectConfig { security_profile: SecurityProfile::PrivateCloud, offline_session_enforced: false, base_url: base.clone(), ..Default::default() };
        let insp = inspect_hf_gguf_repo("org/demo-gguf", None, &online_cfg).await.unwrap(); assert_eq!(insp.commit_sha, "abc123def4567890");
        assert_eq!(insp.compatibility, CompatibilityVerdict::Supported); assert!(insp.inspect_stats.unwrap().requests_used >= 2);
        assert_eq!(insp.candidates[0].download_specs[0].source_revision, "abc123def4567890"); let hits = search_hf_gguf_repos("qwen", 5, &online_cfg).await.unwrap();
        assert_eq!(hits.hits.len(), 1); assert_eq!(hits.hits[0].repo_id, "org/qwen-gguf");
        // Smoke check enforces loopback-only URL and records per-check results
        let art = insp.selected_artifact.unwrap(); let prof = ExecutionProfile::default_for_artifact(&art, "b5200", "metal"); assert!(matches!(
            run_loopback_smoke_check(SmokeCheckRequest { base_url: "https://example.com".into(), model_id: "demo".into(), artifact_id: art.artifact_id.clone(),
                profile: prof.clone(), hardware_summary: "test".into(), cold_load: false, timeout_secs: Some(5), run_json_fixture: true, }).await,
            Err(StudioError::NonLoopbackUrl(_)))); let run = run_loopback_smoke_check(SmokeCheckRequest {
            base_url: base, model_id: "demo".into(), artifact_id: art.artifact_id.clone(),
            profile: prof, hardware_summary: "test".into(), cold_load: false, timeout_secs: Some(5), run_json_fixture: true, }).await.unwrap(); assert_eq!(run.checks.len(), 3);
        assert!(run.checks.iter().all(|c| c.outcome == CheckOutcome::Passed));
        assert!(run.passed_capabilities().contains(&"json_schema".to_string()));
    }
    #[test]
    fn frontier_gguf_and_mlx_architectures_and_dflash2_profiles_validate_cleanly() {
        for arch in ["qwen35", "qwen35moe", "qwen4exp", "muse-glimmer", "nemochonk", "dflash"] {
            let tmp = tempfile::tempdir().unwrap();
            let gguf = tmp.path().join(format!("{arch}.gguf"));
            fs::write(&gguf, build_test_gguf(arch, 0)).unwrap();
            let art = inspect_local_gguf_file(&gguf, 64 * 1_073_741_824, None).unwrap();
            assert_eq!(art.compatibility, CompatibilityVerdict::Supported, "{arch}");
        }
        for ty in ["qwen35", "qwen35_moe", "qwen4_exp", "muse_glimmer", "mistral_large5"] {
            let meta = MlxSnapshotMetadata {
                model_type: Some(ty.into()),
                shard_count: 1,
                has_tokenizer: true,
                ..Default::default()
            };
            assert_eq!(
                classify_mlx_compatibility(&meta, true, &[]),
                CompatibilityVerdict::Supported,
                "{ty}"
            );
        }
        let mut prof = ExecutionProfile {
            speculative_mode: SpeculativeMode::DFlash,
            speculative_draft_id: Some("qwen4-35b-a3b-dflash2-gguf".into()),
            speculative_depth: Some(4),
            vocab_fingerprint: Some(0x0123_4567_89ab_cdef),
            ..Default::default()
        };
        assert!(prof.validate().is_ok());
        prof.speculative_mode = SpeculativeMode::Mtp;
        assert!(prof.validate().is_err());

        // External server native speculation strictly blocks Cloak-side drafting.
        let mut stacked = ExecutionProfile {
            native_speculation_active: true,
            native_prefix_cache: true,
            speculative_mode: SpeculativeMode::DFlash,
            speculative_draft_id: Some("qwen4-35b-a3b-dflash2-gguf".into()),
            ..Default::default()
        };
        assert!(stacked.validate().is_err());
        stacked.speculative_mode = SpeculativeMode::NativeServer;
        stacked.speculative_draft_id = None;
        assert!(stacked.validate().is_ok());

        // Precedence: NativeServer > Mtp / DFlash > ExternalDraft > NgramSelfDraft > None.
        let c1 = SpeculativeCapability::resolve_precedence(SpeculativePrecedenceInput {
            native_speculation_active: true,
            native_prefix_cache: true,
            vocab_fingerprint: Some(42),
            preferred_local: SpeculativeMode::DFlash,
            has_external_draft: true,
            allow_ngram_self_draft: true,
            parity_rolled_back: false,
        });
        assert_eq!(c1.strategy, SpeculativeMode::NativeServer);
        assert_eq!(c1.adaptive_max_k, 0);
        let c2 = SpeculativeCapability::resolve_precedence(SpeculativePrecedenceInput {
            vocab_fingerprint: Some(42),
            preferred_local: SpeculativeMode::DFlash,
            has_external_draft: true,
            allow_ngram_self_draft: true,
            ..Default::default()
        });
        assert_eq!(c2.strategy, SpeculativeMode::DFlash);
        let c3 = SpeculativeCapability::resolve_precedence(SpeculativePrecedenceInput {
            vocab_fingerprint: Some(42),
            allow_ngram_self_draft: true,
            ..Default::default()
        });
        assert_eq!(c3.strategy, SpeculativeMode::NgramSelfDraft);
        assert_eq!(c3.adaptive_max_k, SpeculativeCapability::MAX_NGRAM_K);
        let c_rb = SpeculativeCapability::resolve_precedence(SpeculativePrecedenceInput {
            vocab_fingerprint: Some(42),
            preferred_local: SpeculativeMode::DFlash,
            has_external_draft: true,
            allow_ngram_self_draft: true,
            parity_rolled_back: true,
            ..Default::default()
        });
        assert_eq!(c_rb.strategy, SpeculativeMode::None);
    }

    #[test]
    fn auxiliary_gguf_filter_matches_openface_v046_imatrix_rules() {
        for aux in [
            "Qwen4-35B-A3B-imatrix.gguf",
            "Qwen4-35B-A3B-BF16-imatrix.gguf",
            "Qwen4-35B-A3B-F16-imatrix.gguf",
            "Qwen4-35B-A3B-FP8-imatrix.gguf",
            "Model.imatrix.gguf",
            "sub/Model_imatrix.gguf",
            "imatrix.gguf",
            "imatrix/calibration.gguf",
            "imatrix-00001-of-00002.gguf",
            "MTP/dflash-Qwen4-35B-A3B-Q4_K_M.gguf",
            "MTP/mtp-head.gguf",
            "draft-qwen-Q4_K_M.gguf",
            "Qwen4-control-vector.gguf",
            "Qwen4_control_vector.gguf",
            "Qwen4-vocab.gguf",
            "Qwen4-vocab-only.gguf",
        ] {
            assert!(is_auxiliary_gguf_path(aux), "expected auxiliary: {aux}");
            assert!(
                !is_runnable_gguf_weight_path(aux),
                "auxiliary must not be runnable: {aux}"
            );
        }
        assert!(is_mmproj_gguf_path("mmproj-F16.gguf"));
        assert!(!is_runnable_gguf_weight_path("mmproj-F16.gguf"));

        for runnable in [
            "Qwen4-35B-A3B-Q4_K_M.gguf",
            "Llama-3-8B-Q4_K_M-imatrix.gguf",
            "Qwen4-35B-A3B-IQ3_XXS-imatrix.gguf",
            "Model-IQ4_KS-imatrix.gguf",
            "Model-TQ2_0-imatrix.gguf",
            "Model-UD-Q4_K_XL-imatrix.gguf",
            "Model-MXFP4_MOE-imatrix.gguf",
            "Model-NVFP4-imatrix.gguf",
            "Model-Q4_K_M-imatrix-00001-of-00002.gguf",
        ] {
            assert!(!is_auxiliary_gguf_path(runnable), "must keep runnable: {runnable}");
            assert!(is_runnable_gguf_weight_path(runnable), "expected runnable: {runnable}");
        }
    }
}
