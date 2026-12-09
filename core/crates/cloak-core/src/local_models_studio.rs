//! Local AI Model Studio (Milestone 1A): bounded remote GGUF Range inspection,
//! local GGUF import, basic HF GGUF search, canonical ModelArtifact/ExecutionProfile/EvaluationRun
//! records with side-by-side pinning, honest resource range estimates, and short loopback smoke checks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_RANGE, ETAG, RANGE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::gguf::{GgufError, GgufMetadata, parse_gguf_header_path, parse_gguf_header_reader};
use crate::models::{DEFAULT_HUGGINGFACE_BASE_URL, ModelFileSpec, detect_gpu_backend, detect_system_memory_gib};
use crate::security_profile::{SecurityProfile, check_provisioning_allowed};
use crate::storage;

pub const INITIAL_RANGE_BYTES: u64 = 64 * 1024;
pub const FOLLOWUP_RANGE_BYTES: u64 = 256 * 1024;
pub const MAX_REMOTE_RANGE_REQUESTS: usize = 8;
pub const MAX_REMOTE_INSPECT_BYTES: u64 = 2 * 1024 * 1024;
pub const REMOTE_INSPECT_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_SMOKE_TIMEOUT_SECS: u64 = 30;
pub const PINNED_VERIFIED_BADGE: &str = "Pinned model version · Files verified · Installed for offline use";
pub const HF_PRIVACY_NOTICE: &str = "Direct HTTPS lookup to huggingface.co. Chat prompts are never sent.";
pub const HF_GATED_NOTICE: &str = "This repository is gated on Hugging Face. Review and accept its terms in your browser. Authenticated Hugging Face downloads remain linked to your Hugging Face account even over Tor.";

const SUPPORTED_GGUF_ARCHITECTURES: &[&str] = &[
    "llama", "qwen2", "qwen3", "qwen3moe", "gemma", "gemma2", "gemma3", "mistral", "mistral3",
    "phi3", "deepseek2", "gpt-oss", "gptoss", "command-r", "internlm2", "starcoder2", "granite",
    "olmo2", "smollm3", "nomic-bert", "bert", "jina-bert-v2",
];
const EXPERIMENTAL_GGUF_ARCHITECTURES: &[&str] = &[
    "mamba", "rwkv6", "rwkv7", "jamba", "lfm2", "bamba", "qwen2vl", "qwen2_5_vl", "qwen3vl",
    "llava", "glm4", "minicpm3", "baichuan", "cohere2", "exaone",
];
const SUPPORTED_MLX_MODEL_TYPES: &[&str] = &[
    "llama", "qwen2", "qwen2_5_vl", "qwen3", "qwen3_moe", "qwen3_vl", "qwen4_exp",
    "gemma", "gemma2", "gemma3", "mistral", "mistral3", "phi3", "deepseek_v2", "deepseek_v3",
    "cohere", "internlm2", "starcoder2", "smollm3", "gpt_oss", "olmo2", "granite",
];
const EXPERIMENTAL_MLX_MODEL_TYPES: &[&str] = &[
    "mamba", "jamba", "lfm2", "minicpm", "glm4", "llava", "paligemma", "pixtral", "idefics3",
];
const MAX_MLX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_MLX_INDEX_BYTES: usize = 2 * 1024 * 1024;

pub const fn is_apple_silicon_host() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

#[derive(Debug, Error)]
pub enum StudioError {
    #[error("{0}")]
    PolicyBlocked(String),
    #[error("Invalid model reference: {0}")]
    InvalidRef(String),
    #[error("Local file error: {0}")]
    Io(#[from] io::Error),
    #[error("GGUF parse error: {0}")]
    Gguf(#[from] GgufError),
    #[error("Remote metadata inspection error: {0}")]
    RemoteRange(#[from] RemoteRangeError),
    #[error("Network request failed: {0}")]
    Network(String),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Loopback-only endpoint required for smoke check: {0}")]
    NonLoopbackUrl(String),
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RemoteRangeError {
    #[error("Server returned 200 OK instead of 206 Partial Content (ignored HTTP Range); aborted to avoid downloading the full file.")]
    RangeIgnoredStatus200,
    #[error("Unexpected HTTP status {0} during bounded Range inspection.")]
    UnexpectedStatus(u16),
    #[error("Invalid or mismatched Content-Range header: {0}")]
    InvalidContentRange(String),
    #[error("Remote file identity (ETag) changed during inspection (expected {expected}, got {actual}).")]
    IdentityChanged { expected: String, actual: String },
    #[error("Bounded inspection budget exhausted ({requests} requests, {bytes} bytes).")]
    BudgetExceeded { requests: usize, bytes: u64 },
    #[error("Remote Range fetch failed: {0}")]
    Transport(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_range_start: Option<u64>,
    pub content_range_end: Option<u64>,
    pub total_size: Option<u64>,
    pub etag: Option<String>,
}

pub trait RangeFetcher {
    fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeInspectStats {
    pub requests_used: usize,
    pub bytes_fetched: u64,
    pub total_file_size: Option<u64>,
}

pub fn parse_content_range_header(raw: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = raw.trim().strip_prefix("bytes ")?.trim();
    let (span, total_str) = rest.split_once('/')?;
    let (s_str, e_str) = span.split_once('-')?;
    let start = s_str.trim().parse::<u64>().ok()?;
    let end = e_str.trim().parse::<u64>().ok()?;
    if end < start { return None; }
    let total = if total_str.trim() == "*" { None } else { Some(total_str.trim().parse::<u64>().ok()?) };
    if let Some(t) = total && end >= t { return None; }
    Some((start, end, total))
}

/// Bounded HTTP `Range`-backed `Read + Seek` adapter for `parse_gguf_header_reader`.
/// Starts with a small initial window and fetches bounded follow-up ranges on demand,
/// failing closed on `200 OK` (range ignored), ETag drift, mismatched Content-Range, or budget exhaustion.
pub struct BoundedRemoteRangeReader<F: RangeFetcher> {
    fetcher: F,
    pos: u64,
    cached_start: u64,
    cached: Vec<u8>,
    total_size: Option<u64>,
    etag: Option<String>,
    requests_used: usize,
    bytes_fetched: u64,
    max_requests: usize,
    max_bytes: u64,
    initial_chunk: u64,
    followup_chunk: u64,
    last_error: Option<RemoteRangeError>,
}

impl<F: RangeFetcher> BoundedRemoteRangeReader<F> {
    pub fn new(fetcher: F) -> Self {
        Self::with_limits(fetcher, MAX_REMOTE_RANGE_REQUESTS, MAX_REMOTE_INSPECT_BYTES, INITIAL_RANGE_BYTES, FOLLOWUP_RANGE_BYTES)
    }

    pub fn with_limits(fetcher: F, max_requests: usize, max_bytes: u64, initial_chunk: u64, followup_chunk: u64) -> Self {
        Self {
            fetcher, pos: 0, cached_start: 0, cached: Vec::new(), total_size: None, etag: None,
            requests_used: 0, bytes_fetched: 0, max_requests: max_requests.max(1),
            max_bytes: max_bytes.max(1024), initial_chunk: initial_chunk.max(1024), followup_chunk: followup_chunk.max(1024),
            last_error: None,
        }
    }

    pub fn stats(&self) -> RangeInspectStats {
        RangeInspectStats { requests_used: self.requests_used, bytes_fetched: self.bytes_fetched, total_file_size: self.total_size }
    }

    pub fn last_range_error(&self) -> Option<&RemoteRangeError> { self.last_error.as_ref() }

    fn fail(&mut self, err: RemoteRangeError) -> io::Error {
        let msg = err.to_string();
        self.last_error = Some(err);
        io::Error::other(msg)
    }

    fn ensure_window(&mut self) -> io::Result<()> {
        let cached_end = self.cached_start.saturating_add(self.cached.len() as u64);
        if !self.cached.is_empty() && self.pos >= self.cached_start && self.pos < cached_end {
            return Ok(());
        }
        if let Some(total) = self.total_size && self.pos >= total {
            self.cached_start = self.pos;
            self.cached.clear();
            return Ok(());
        }
        if self.requests_used >= self.max_requests || self.bytes_fetched >= self.max_bytes {
            return Err(self.fail(RemoteRangeError::BudgetExceeded { requests: self.requests_used, bytes: self.bytes_fetched }));
        }
        let remaining_budget = self.max_bytes.saturating_sub(self.bytes_fetched);
        let desired = if self.requests_used == 0 { self.initial_chunk } else { self.followup_chunk }.min(remaining_budget);
        if desired == 0 {
            return Err(self.fail(RemoteRangeError::BudgetExceeded { requests: self.requests_used, bytes: self.bytes_fetched }));
        }
        let mut end = self.pos.saturating_add(desired).saturating_sub(1);
        if let Some(total) = self.total_size && total > 0 { end = end.min(total - 1); }
        let max_body = (end.saturating_sub(self.pos).saturating_add(1)).min(usize::MAX as u64) as usize;
        let resp = match self.fetcher.fetch_range(self.pos, end, max_body) {
            Ok(r) => r,
            Err(e) => return Err(self.fail(e)),
        };
        if resp.status == 200 { return Err(self.fail(RemoteRangeError::RangeIgnoredStatus200)); }
        if resp.status != 206 { return Err(self.fail(RemoteRangeError::UnexpectedStatus(resp.status))); }
        let (cr_start, cr_end) = match (resp.content_range_start, resp.content_range_end) {
            (Some(s), Some(e)) if s == self.pos && e >= s => (s, e),
            _ => return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("expected range starting at {}", self.pos)))),
        };
        let expected_len = cr_end.saturating_sub(cr_start).saturating_add(1);
        if resp.body.len() as u64 != expected_len || resp.body.len() > max_body {
            return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("body length {} != range length {expected_len}", resp.body.len()))));
        }
        if let Some(total) = resp.total_size {
            if let Some(prev) = self.total_size && prev != total {
                return Err(self.fail(RemoteRangeError::InvalidContentRange(format!("total size changed from {prev} to {total}"))));
            }
            self.total_size = Some(total);
        }
        if let Some(etag) = resp.etag.filter(|e| !e.trim().is_empty()) {
            if let Some(prev) = &self.etag && prev != &etag {
                return Err(self.fail(RemoteRangeError::IdentityChanged { expected: prev.clone(), actual: etag }));
            }
            if self.etag.is_none() { self.etag = Some(etag); }
        }
        self.requests_used += 1;
        self.bytes_fetched = self.bytes_fetched.saturating_add(resp.body.len() as u64);
        self.cached_start = cr_start;
        self.cached = resp.body;
        Ok(())
    }
}

impl<F: RangeFetcher> Read for BoundedRemoteRangeReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        self.ensure_window()?;
        if self.cached.is_empty() { return Ok(0); }
        let offset = (self.pos - self.cached_start) as usize;
        if offset >= self.cached.len() { return Ok(0); }
        let avail = &self.cached[offset..];
        let n = avail.len().min(buf.len());
        buf[..n].copy_from_slice(&avail[..n]);
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl<F: RangeFetcher> Seek for BoundedRemoteRangeReader<F> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next = match style {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.total_size.and_then(|t| t.checked_add_signed(d)),
        }.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek offset"))?;
        self.pos = next;
        Ok(self.pos)
    }
}

struct HttpRangeFetcher {
    handle: tokio::runtime::Handle,
    client: reqwest::Client,
    url: String,
    bearer_token: Option<String>,
}

impl RangeFetcher for HttpRangeFetcher {
    fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError> {
        let client = self.client.clone();
        let url = self.url.clone();
        let token = self.bearer_token.clone();
        self.handle.block_on(async move {
            let mut req = client.get(&url).header(RANGE, format!("bytes={start}-{end_inclusive}"));
            if let Some(t) = token.as_deref().filter(|s| !s.trim().is_empty()) {
                req = req.header(AUTHORIZATION, format!("Bearer {}", t.trim()));
            }
            let mut resp = req.send().await.map_err(|e| RemoteRangeError::Transport(e.to_string()))?;
            let status = resp.status().as_u16();
            if status == 200 { return Err(RemoteRangeError::RangeIgnoredStatus200); }
            if status != 206 { return Err(RemoteRangeError::UnexpectedStatus(status)); }
            let cr_raw = resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
            let (cr_start, cr_end, total_size) = parse_content_range_header(cr_raw)
                .ok_or_else(|| RemoteRangeError::InvalidContentRange(cr_raw.to_string()))?;
            let etag = resp.headers().get(ETAG).and_then(|v| v.to_str().ok()).map(str::to_string);
            let mut body = Vec::with_capacity(max_body_bytes.min(64 * 1024));
            while let Some(chunk) = resp.chunk().await.map_err(|e| RemoteRangeError::Transport(e.to_string()))? {
                if body.len().saturating_add(chunk.len()) > max_body_bytes {
                    return Err(RemoteRangeError::InvalidContentRange(format!("response exceeded bounded cap {max_body_bytes} bytes")));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(RangeResponse { status, body, content_range_start: Some(cr_start), content_range_end: Some(cr_end), total_size, etag })
        })
    }
}

pub fn inspect_remote_gguf_with_fetcher<F: RangeFetcher>(
    fetcher: F,
) -> (Result<GgufMetadata, CompatibilityVerdict>, RangeInspectStats) {
    let mut reader = BoundedRemoteRangeReader::new(fetcher);
    let parsed = parse_gguf_header_reader(&mut reader);
    let stats = reader.stats();
    match parsed {
        Ok(meta) => (Ok(meta), stats),
        Err(err) => {
            let verdict = match reader.last_range_error() {
                Some(RemoteRangeError::BudgetExceeded { requests, bytes }) => CompatibilityVerdict::MetadataIncomplete {
                    reason: format!("GGUF metadata exceeded bounded inspection budget ({requests} requests, {} KiB). Inspect locally after download or choose a smaller header.", bytes / 1024),
                },
                Some(RemoteRangeError::RangeIgnoredStatus200) => CompatibilityVerdict::MetadataIncomplete {
                    reason: "Server ignored HTTP Range requests (returned 200 OK); aborted to avoid downloading the full file.".into(),
                },
                Some(other) => CompatibilityVerdict::MetadataIncomplete { reason: other.to_string() },
                None => CompatibilityVerdict::Unsupported { reason: format!("Not a supported GGUF header: {err}") },
            };
            (Err(verdict), stats)
        }
    }
}

// ---- Canonical Data Records ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactFormat { Gguf, MlxSnapshot }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ArtifactProvenance {
    LocalFile { path: String },
    HuggingFace { repo_id: String, revision: String, gated: bool, browser_url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CompatibilityVerdict {
    Supported,
    Experimental { reason: String },
    Unsupported { reason: String },
    MetadataIncomplete { reason: String },
}

impl CompatibilityVerdict {
    pub fn is_installable(&self) -> bool {
        matches!(self, Self::Supported | Self::Experimental { .. } | Self::MetadataIncomplete { .. })
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Supported => "Supported",
            Self::Experimental { .. } => "Experimental",
            Self::Unsupported { .. } => "Unsupported",
            Self::MetadataIncomplete { .. } => "Metadata incomplete",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFileEntry {
    pub path: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimatedMemoryRange {
    pub download_bytes_known: Option<u64>,
    pub has_missing_file_sizes: bool,
    pub min_ram_bytes: u64,
    pub max_ram_bytes: u64,
    pub assumed_context_tokens: u32,
    pub assumed_kv_quant: String,
    pub assumed_backend: String,
    pub assumed_concurrency: u32,
    pub host_ram_bytes: u64,
    pub host_free_disk_bytes: Option<u64>,
    pub fits_ram_conservatively: bool,
    pub fits_disk: Option<bool>,
    pub fit_summary: String,
    pub performance_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MlxSnapshotMetadata {
    pub model_type: Option<String>,
    #[serde(default)] pub architectures: Vec<String>,
    pub max_position_embeddings: Option<u32>,
    pub hidden_size: Option<u32>,
    pub num_hidden_layers: Option<u32>,
    pub num_key_value_heads: Option<u32>,
    pub quantization_bits: Option<u32>,
    pub quantization_group_size: Option<u32>,
    pub shard_count: u32,
    pub has_tokenizer: bool,
    pub has_chat_template: bool,
    pub has_vision_config: bool,
    pub has_vision_processor: bool,
    pub requires_vlm_factory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelArtifact {
    pub artifact_id: String,
    pub display_name: String,
    pub format: ArtifactFormat,
    pub provenance: ArtifactProvenance,
    pub files: Vec<ArtifactFileEntry>,
    pub gguf_metadata: Option<GgufMetadata>,
    #[serde(default)] pub mlx_metadata: Option<MlxSnapshotMetadata>,
    pub split_shard_count: u32,
    pub has_mmproj_sibling: bool,
    pub compatibility: CompatibilityVerdict,
    pub resource_estimate: EstimatedMemoryRange,
    pub local_dir: Option<String>,
    pub files_verified: bool,
    pub installed_at: Option<DateTime<Utc>>,
    pub badge_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionProfile {
    pub profile_id: String,
    pub artifact_id: String,
    pub engine_name: String,
    pub engine_build: String,
    pub backend: String,
    pub context_length: u32,
    pub kv_cache_type_k: String,
    pub kv_cache_type_v: String,
    pub gpu_offload_layers: Option<i32>,
    pub parallel_slots: u32,
    #[serde(default)] pub adapter_paths: Vec<String>,
    pub speculative_draft_id: Option<String>,
    pub chat_template_hash: Option<String>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub seed: Option<u64>,
    pub fingerprint: String,
}

impl ExecutionProfile {
    pub fn default_for_artifact(artifact: &ModelArtifact, engine_build: impl Into<String>, backend: impl Into<String>) -> Self {
        let is_mlx = artifact.format == ArtifactFormat::MlxSnapshot;
        let ctx = artifact.gguf_metadata.as_ref().and_then(|m| m.context_length)
            .or_else(|| artifact.mlx_metadata.as_ref().and_then(|m| m.max_position_embeddings))
            .unwrap_or(8_192).clamp(2_048, 32_768);
        let mut profile = Self {
            profile_id: format!("prof-{}", &artifact.artifact_id[..artifact.artifact_id.len().min(20)]),
            artifact_id: artifact.artifact_id.clone(),
            engine_name: if is_mlx { "vmlx-swift".into() } else { "llama.cpp".into() },
            engine_build: engine_build.into(),
            backend: if is_mlx { "metal".into() } else { backend.into() },
            context_length: ctx,
            kv_cache_type_k: if is_mlx { "ram_paged".into() } else { "q8_0".into() },
            kv_cache_type_v: if is_mlx { "ram_paged".into() } else { "q8_0".into() },
            gpu_offload_layers: Some(-1),
            parallel_slots: 1,
            adapter_paths: Vec::new(),
            speculative_draft_id: None,
            chat_template_hash: None,
            temperature: Some(0.7),
            top_p: Some(0.95),
            seed: None,
            fingerprint: String::new(),
        };
        profile.fingerprint = profile.compute_fingerprint();
        profile
    }

    /// Deterministic hash over every behavior-affecting field; any change invalidates/re-scopes prior evaluation evidence.
    pub fn compute_fingerprint(&self) -> String {
        let mut h = Sha256::new();
        for part in [
            self.artifact_id.as_str(), &self.engine_name, &self.engine_build, &self.backend,
            &self.context_length.to_string(), &self.kv_cache_type_k, &self.kv_cache_type_v,
            &self.gpu_offload_layers.map(|n| n.to_string()).unwrap_or_default(),
            &self.parallel_slots.to_string(), &self.adapter_paths.join(","),
            self.speculative_draft_id.as_deref().unwrap_or(""),
            self.chat_template_hash.as_deref().unwrap_or(""),
            &self.temperature.map(|f| f.to_bits().to_string()).unwrap_or_default(),
            &self.top_p.map(|f| f.to_bits().to_string()).unwrap_or_default(),
            &self.seed.map(|n| n.to_string()).unwrap_or_default(),
        ] {
            h.update(part.as_bytes());
            h.update(b"\x1f");
        }
        hex::encode(h.finalize())[..24].to_string()
    }

    pub fn refresh_fingerprint(&mut self) { self.fingerprint = self.compute_fingerprint(); }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOutcome { Passed, Failed, Skipped, Inconclusive }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationCheckResult {
    pub id: String,
    pub title: String,
    pub outcome: CheckOutcome,
    pub duration_ms: u64,
    pub detail: String,
    pub capability_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationRun {
    pub run_id: String,
    pub artifact_id: String,
    pub profile_id: String,
    pub profile_fingerprint: String,
    pub suite_version: String,
    pub hardware_summary: String,
    pub cold_load: bool,
    pub recorded_at: DateTime<Utc>,
    pub load_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    pub tok_per_sec: Option<f64>,
    pub checks: Vec<EvaluationCheckResult>,
}

impl EvaluationRun {
    pub fn passed_capabilities(&self) -> Vec<String> {
        let mut caps = BTreeSet::new();
        for c in &self.checks {
            if c.outcome == CheckOutcome::Passed && let Some(tag) = &c.capability_tag {
                caps.insert(tag.clone());
            }
        }
        caps.into_iter().collect()
    }
}

/// Accurate per-model capability & limit export consumed by Connected Apps (Prime Agent, Pi, fx) and CloakDoor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedAppModelSpec {
    pub model_id: String,
    pub display_name: String,
    pub artifact_id: String,
    pub source_revision: Option<String>,
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub input_modalities: Vec<String>,
    pub supports_tool_use: bool,
    pub supports_json_schema: bool,
    pub verified_checks: Vec<String>,
    pub evidence_note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedArtifactStoreData {
    #[serde(default)] pub artifacts: Vec<ModelArtifact>,
    #[serde(default)] pub profiles: Vec<ExecutionProfile>,
    #[serde(default)] pub evaluations: Vec<EvaluationRun>,
    #[serde(default)] pub active_artifact_id: Option<String>,
}

pub struct PinnedArtifactStore {
    path: PathBuf,
    pub data: PinnedArtifactStoreData,
}

impl PinnedArtifactStore {
    pub fn default_path(data_dir: &Path) -> PathBuf { data_dir.join("local-model-pins.json") }

    pub fn open(data_dir: &Path) -> Self {
        let path = Self::default_path(data_dir);
        let data = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, data }
    }

    pub fn save(&self) -> Result<(), StudioError> {
        let bytes = serde_json::to_vec_pretty(&self.data)?;
        storage::write_owner_only_atomically(&self.path, &bytes)?;
        Ok(())
    }

    /// Pins a model side-by-side without silently overwriting a different pinned revision or quant.
    pub fn pin_side_by_side(&mut self, artifact: ModelArtifact, mut profile: ExecutionProfile) -> Result<bool, StudioError> {
        profile.artifact_id = artifact.artifact_id.clone();
        profile.refresh_fingerprint();
        let replaced_same = if let Some(slot) = self.data.artifacts.iter_mut().find(|a| a.artifact_id == artifact.artifact_id) {
            *slot = artifact.clone();
            true
        } else {
            self.data.artifacts.push(artifact.clone());
            false
        };
        if let Some(pslot) = self.data.profiles.iter_mut().find(|p| p.profile_id == profile.profile_id) {
            *pslot = profile;
        } else {
            self.data.profiles.push(profile);
        }
        if self.data.active_artifact_id.is_none() {
            self.data.active_artifact_id = Some(artifact.artifact_id);
        }
        self.save()?;
        Ok(!replaced_same)
    }

    pub fn remove_artifact(&mut self, artifact_id: &str) -> Result<bool, StudioError> {
        let before = self.data.artifacts.len();
        self.data.artifacts.retain(|a| a.artifact_id != artifact_id);
        self.data.profiles.retain(|p| p.artifact_id != artifact_id);
        self.data.evaluations.retain(|e| e.artifact_id != artifact_id);
        if self.data.active_artifact_id.as_deref() == Some(artifact_id) {
            self.data.active_artifact_id = self.data.artifacts.first().map(|a| a.artifact_id.clone());
        }
        let removed = self.data.artifacts.len() < before;
        if removed { self.save()?; }
        Ok(removed)
    }

    pub fn set_active(&mut self, artifact_id: Option<String>) -> Result<(), StudioError> {
        if let Some(id) = &artifact_id && !self.data.artifacts.iter().any(|a| &a.artifact_id == id) {
            return Err(StudioError::InvalidRef(format!("pinned artifact '{id}' not found")));
        }
        self.data.active_artifact_id = artifact_id;
        self.save()
    }

    pub fn record_evaluation(&mut self, run: EvaluationRun) -> Result<(), StudioError> {
        self.data.evaluations.push(run);
        if self.data.evaluations.len() > 200 {
            let drain = self.data.evaluations.len() - 200;
            self.data.evaluations.drain(..drain);
        }
        self.save()
    }

    /// Returns only evaluations whose recorded `profile_fingerprint` still matches the given profile.
    pub fn valid_evaluations_for<'a>(&'a self, profile: &ExecutionProfile) -> Vec<&'a EvaluationRun> {
        let fp = profile.compute_fingerprint();
        self.data.evaluations.iter().filter(|e| e.artifact_id == profile.artifact_id && e.profile_fingerprint == fp).collect()
    }

    pub fn export_connected_app_spec(&self, artifact_id: &str) -> Option<ConnectedAppModelSpec> {
        let art = self.data.artifacts.iter().find(|a| a.artifact_id == artifact_id)?;
        let prof = self.data.profiles.iter().find(|p| p.artifact_id == artifact_id);
        let ctx = prof.map(|p| p.context_length)
            .or_else(|| art.gguf_metadata.as_ref().and_then(|m| m.context_length))
            .or_else(|| art.mlx_metadata.as_ref().and_then(|m| m.max_position_embeddings))
            .unwrap_or(8_192);
        let max_out = (ctx / 4).clamp(1_024, 16_384);
        let mut modalities = vec!["text".to_string()];
        let has_vision = art.has_mmproj_sibling
            || art.gguf_metadata.as_ref().is_some_and(|m| m.has_vision_projector)
            || art.mlx_metadata.as_ref().is_some_and(|m| m.has_vision_config && m.has_vision_processor);
        let has_audio = art.gguf_metadata.as_ref().is_some_and(|m| m.has_audio_projector);
        if has_vision { modalities.push("image".into()); }
        if has_audio { modalities.push("audio".into()); }
        let valid_runs = prof.map(|p| self.valid_evaluations_for(p)).unwrap_or_default();
        let mut verified = BTreeSet::new();
        for r in &valid_runs {
            for c in &r.checks {
                if c.outcome == CheckOutcome::Passed { verified.insert(c.id.clone()); }
            }
        }
        let supports_json_schema = valid_runs.iter().any(|r| r.passed_capabilities().iter().any(|c| c == "json_schema"));
        let supports_tool_use = valid_runs.iter().any(|r| r.passed_capabilities().iter().any(|c| c == "tools"));
        let source_revision = match &art.provenance {
            ArtifactProvenance::HuggingFace { revision, .. } => Some(revision.clone()),
            ArtifactProvenance::LocalFile { .. } => art.files.first().and_then(|f| f.sha256.clone()),
        };
        let evidence_note = if verified.is_empty() {
            format!("Declared context {} tokens; run Quick Smoke Check to record device verification.", ctx)
        } else {
            format!("Declared context {} tokens; passed checks under current profile: {}.", ctx, verified.iter().cloned().collect::<Vec<_>>().join(", "))
        };
        Some(ConnectedAppModelSpec {
            model_id: "cloak".into(),
            display_name: art.display_name.clone(),
            artifact_id: art.artifact_id.clone(),
            source_revision,
            context_window: ctx,
            max_output_tokens: max_out,
            input_modalities: modalities,
            supports_tool_use,
            supports_json_schema,
            verified_checks: verified.into_iter().collect(),
            evidence_note,
        })
    }
}

// ---- Compatibility, Split-GGUF, & Honest Resource Estimation ----

pub fn classify_gguf_compatibility(meta: &GgufMetadata) -> CompatibilityVerdict {
    let Some(raw_arch) = meta.architecture.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return CompatibilityVerdict::MetadataIncomplete {
            reason: "GGUF header did not declare `general.architecture`.".into(),
        };
    };
    let arch = raw_arch.to_ascii_lowercase();
    if SUPPORTED_GGUF_ARCHITECTURES.contains(&arch.as_str()) {
        CompatibilityVerdict::Supported
    } else if EXPERIMENTAL_GGUF_ARCHITECTURES.contains(&arch.as_str()) {
        CompatibilityVerdict::Experimental {
            reason: format!("Architecture `{raw_arch}` is marked experimental in Cloak's GGUF runner; verify with a Quick Smoke Check."),
        }
    } else {
        CompatibilityVerdict::Unsupported {
            reason: format!("Architecture `{raw_arch}` is not in Cloak's supported GGUF engine profile."),
        }
    }
}

/// Detects split GGUF shard filenames such as `model-Q4_K_M-00001-of-00003.gguf`.
pub fn detect_split_gguf_shard(filename: &str) -> Option<(String, u32, u32)> {
    let lower = filename.to_ascii_lowercase();
    if !lower.ends_with(".gguf") { return None; }
    let stem = &filename[..filename.len() - 5];
    let of_pos = stem.rfind("-of-")?;
    let total_str = &stem[of_pos + 4..];
    if total_str.len() != 5 || !total_str.chars().all(|c| c.is_ascii_digit()) { return None; }
    let before_of = &stem[..of_pos];
    let dash = before_of.rfind('-')?;
    let idx_str = &before_of[dash + 1..];
    if idx_str.len() != 5 || !idx_str.chars().all(|c| c.is_ascii_digit()) { return None; }
    let idx: u32 = idx_str.parse().ok()?;
    let total: u32 = total_str.parse().ok()?;
    if total < 2 || idx == 0 || idx > total { return None; }
    Some((before_of[..dash].to_string(), idx, total))
}

#[allow(clippy::too_many_arguments)]
pub fn estimate_gguf_memory_range(
    files: &[ArtifactFileEntry],
    meta: Option<&GgufMetadata>,
    context_tokens: u32,
    kv_quant: &str,
    backend: &str,
    concurrency: u32,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
) -> EstimatedMemoryRange {
    let has_missing_file_sizes = files.iter().any(|f| f.size_bytes.is_none());
    let known_sum: u64 = files.iter().filter_map(|f| f.size_bytes).sum();
    let download_bytes_known = (known_sum > 0 || files.is_empty()).then_some(known_sum);
    let weights_bytes = known_sum;
    let ctx = context_tokens.max(512);
    let conc = concurrency.max(1);
    let kv_per_tok = meta.map(|m| m.estimated_kv_bytes_per_token(kv_quant)).unwrap_or(131_072);
    let kv_bytes = kv_per_tok.saturating_mul(u64::from(ctx)).saturating_mul(u64::from(conc));
    let base_overhead: u64 = 512 * 1024 * 1024;
    let (min_mult_pct, max_mult_pct) = if meta.is_some() { (104u64, 122u64) } else { (108u64, 138u64) };
    let nominal = weights_bytes.saturating_add(kv_bytes).saturating_add(base_overhead);
    let min_ram_bytes = nominal.saturating_mul(min_mult_pct) / 100;
    let max_ram_bytes = nominal.saturating_mul(max_mult_pct) / 100;
    let conservative_cap = host_ram_bytes.saturating_mul(80) / 100;
    let fits_ram_conservatively = host_ram_bytes > 0 && max_ram_bytes <= conservative_cap;
    let fits_disk = host_free_disk_bytes.map(|free| free >= known_sum.saturating_add(256 * 1024 * 1024));
    let fmt_gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
    let fit_summary = format!(
        "Estimated {}–{} working memory at {} ctx ({} KV, {}, {} stream{})",
        fmt_gb(min_ram_bytes), fmt_gb(max_ram_bytes), ctx, kv_quant, backend, conc, if conc == 1 { "" } else { "s" }
    );
    EstimatedMemoryRange {
        download_bytes_known, has_missing_file_sizes, min_ram_bytes, max_ram_bytes,
        assumed_context_tokens: ctx, assumed_kv_quant: kv_quant.into(), assumed_backend: backend.into(),
        assumed_concurrency: conc, host_ram_bytes, host_free_disk_bytes, fits_ram_conservatively, fits_disk,
        fit_summary, performance_status: "Not measured on this device".into(),
    }
}

// ---- Local GGUF Import (100% Offline) ----

fn sha256_file_streaming(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn inspect_local_gguf_file(
    path: &Path,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
) -> Result<ModelArtifact, StudioError> {
    if !path.is_file() {
        return Err(StudioError::InvalidRef(format!("file not found: {}", path.display())));
    }
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !fname.to_ascii_lowercase().ends_with(".gguf") {
        return Err(StudioError::InvalidRef("only .gguf files are supported for local GGUF import".into()));
    }
    let meta = parse_gguf_header_path(path)?;
    let compatibility = classify_gguf_compatibility(&meta);
    let file_size = fs::metadata(path)?.len();
    let digest = sha256_file_streaming(path)?;
    let parent = path.parent();
    let mut files = Vec::new();
    let mut split_shard_count = 1u32;
    if let Some((prefix, _idx, total)) = detect_split_gguf_shard(fname) {
        split_shard_count = total;
        if let Some(dir) = parent {
            for shard_i in 1..=total {
                let shard_name = format!("{prefix}-{shard_i:05}-of-{total:05}.gguf");
                let shard_path = dir.join(&shard_name);
                let sz = fs::metadata(&shard_path).ok().map(|m| m.len());
                let sha = if shard_name == fname { Some(digest.clone()) } else { None };
                files.push(ArtifactFileEntry { path: shard_name, size_bytes: sz, sha256: sha, role: "shard".into() });
            }
        }
    } else {
        files.push(ArtifactFileEntry { path: fname.into(), size_bytes: Some(file_size), sha256: Some(digest.clone()), role: "weights".into() });
    }
    let mut has_mmproj_sibling = false;
    if let Some(dir) = parent && let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.to_ascii_lowercase().contains("mmproj") && n.to_ascii_lowercase().ends_with(".gguf") {
                has_mmproj_sibling = true;
                files.push(ArtifactFileEntry { path: n, size_bytes: e.metadata().ok().map(|m| m.len()), sha256: None, role: "mmproj".into() });
                break;
            }
        }
    }
    let default_ctx = meta.context_length.unwrap_or(8_192).clamp(2_048, 32_768);
    let backend = format!("{:?}", detect_gpu_backend()).to_ascii_lowercase();
    let resource_estimate = estimate_gguf_memory_range(
        &files, Some(&meta), default_ctx, "q8_0", &backend, 1, host_ram_bytes, host_free_disk_bytes,
    );
    let display_name = meta.name.clone().filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fname.trim_end_matches(".gguf").trim_end_matches(".GGUF").to_string());
    let artifact_id = format!("local-gguf-{}", &digest[..16]);
    Ok(ModelArtifact {
        artifact_id,
        display_name,
        format: ArtifactFormat::Gguf,
        provenance: ArtifactProvenance::LocalFile { path: path.to_string_lossy().into_owned() },
        files,
        gguf_metadata: Some(meta),
        mlx_metadata: None,
        split_shard_count,
        has_mmproj_sibling,
        compatibility,
        resource_estimate,
        local_dir: parent.map(|p| p.to_string_lossy().into_owned()),
        files_verified: true,
        installed_at: Some(Utc::now()),
        badge_text: PINNED_VERIFIED_BADGE.into(),
    })
}

// ---- Hugging Face Repo Reference Normalization, Inspection, & Basic Search ----

pub fn normalize_hf_repo_id(input: &str) -> Result<String, StudioError> {
    let trimmed = input.trim();
    if trimmed.is_empty() { return Err(StudioError::InvalidRef("repository reference is empty".into())); }
    let stripped = if let Some(rest) = trimmed.strip_prefix("https://huggingface.co/")
        .or_else(|| trimmed.strip_prefix("http://huggingface.co/"))
        .or_else(|| trimmed.strip_prefix("https://www.huggingface.co/"))
        .or_else(|| trimmed.strip_prefix("huggingface.co/"))
    {
        rest
    } else if trimmed.contains("://") {
        return Err(StudioError::InvalidRef("only huggingface.co repository URLs or `org/repo` references are supported".into()));
    } else {
        trimmed
    };
    let clean = stripped.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    let parts: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return Err(StudioError::InvalidRef("expected `org/repo` or `https://huggingface.co/org/repo`".into()));
    }
    let (org, repo) = (parts[0], parts[1]);
    let valid_seg = |s: &str| !s.is_empty() && s != "." && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !valid_seg(org) || !valid_seg(repo) {
        return Err(StudioError::InvalidRef(format!("unsafe Hugging Face repository id `{org}/{repo}`")));
    }
    Ok(format!("{org}/{repo}"))
}

#[derive(Debug, Clone)]
pub struct HfInspectConfig {
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub base_url: String,
    pub bearer_token: Option<String>,
    pub host_ram_bytes: u64,
    pub host_free_disk_bytes: Option<u64>,
    pub is_apple_silicon: bool,
}

impl Default for HfInspectConfig {
    fn default() -> Self {
        Self {
            security_profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false,
            base_url: DEFAULT_HUGGINGFACE_BASE_URL.into(),
            bearer_token: None,
            host_ram_bytes: detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824),
            host_free_disk_bytes: None,
            is_apple_silicon: is_apple_silicon_host(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfGgufCandidate {
    pub id: String,
    pub filename: String,
    pub quant_label: String,
    pub files: Vec<ArtifactFileEntry>,
    pub total_bytes_known: Option<u64>,
    pub has_missing_sizes: bool,
    pub split_shard_count: u32,
    pub has_mmproj_sibling: bool,
    pub download_specs: Vec<ModelFileSpec>,
}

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfSearchHit {
    pub repo_id: String,
    pub author: String,
    pub downloads: u64,
    pub likes: u64,
    pub gated: bool,
    pub last_modified: Option<String>,
    pub tags: Vec<String>,
    pub browser_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfSearchResponse {
    pub query: String,
    pub hits: Vec<HfSearchHit>,
    pub privacy_notice: String,
}

#[derive(Debug, Deserialize)]
struct HfApiModelResponse {
    #[serde(default)] sha: Option<String>,
    #[serde(default)] gated: serde_json::Value,
    #[serde(default)] tags: Vec<String>,
    #[serde(default, rename = "cardData")] card_data: Option<serde_json::Value>,
    #[serde(default)] siblings: Vec<HfApiSibling>,
}

#[derive(Debug, Deserialize)]
struct HfApiSibling {
    rfilename: String,
    #[serde(default)] size: Option<u64>,
    #[serde(default)] lfs: Option<HfApiLfs>,
}

#[derive(Debug, Deserialize)]
struct HfApiLfs {
    #[serde(default)] oid: Option<String>,
    #[serde(default)] size: Option<u64>,
}

fn infer_quant_label(filename: &str) -> String {
    let upper = filename.to_ascii_uppercase();
    for tag in ["Q4_K_M", "Q4_K_S", "Q5_K_M", "Q5_K_S", "Q6_K", "Q8_0", "IQ4_XS", "IQ4_NL", "Q3_K_M", "Q2_K", "F16", "BF16"] {
        if upper.contains(tag) { return tag.into(); }
    }
    "GGUF".into()
}

fn build_hf_client() -> Result<reqwest::Client, StudioError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(REMOTE_INSPECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REMOTE_INSPECT_TIMEOUT_SECS))
        .user_agent("RegentsCloak/0.9")
        .build()
        .map_err(|e| StudioError::Network(e.to_string()))
}

pub async fn inspect_hf_gguf_repo(
    repo_ref: &str,
    preferred_file: Option<&str>,
    config: &HfInspectConfig,
) -> Result<HfRepoInspection, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, "Hugging Face repository inspection")
        .map_err(StudioError::PolicyBlocked)?;
    let repo_id = normalize_hf_repo_id(repo_ref)?;
    let base = config.base_url.trim_end_matches('/');
    let browser_url = format!("https://huggingface.co/{repo_id}");
    let client = build_hf_client()?;
    let meta_url = format!("{base}/api/models/{repo_id}?blobs=true");
    let mut req = client.get(&meta_url).header(ACCEPT, "application/json");
    if let Some(tok) = config.bearer_token.as_deref().filter(|s| !s.trim().is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim()));
    }
    let resp = req.send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Ok(HfRepoInspection {
            repo_id, commit_sha: String::new(), browser_url, gated: true,
            gated_notice: Some(HF_GATED_NOTICE.into()), license: None,
            candidates: Vec::new(), selected_candidate_id: None, selected_artifact: None, inspect_stats: None,
            compatibility: CompatibilityVerdict::Unsupported { reason: "Gated or private repository requires Hugging Face approval/authentication.".into() },
            privacy_notice: HF_PRIVACY_NOTICE.into(),
        });
    }
    if status != 200 {
        return Err(StudioError::Network(format!("Hugging Face API returned HTTP {status} for {repo_id}")));
    }
    let api: HfApiModelResponse = resp.json().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let commit_sha = api.sha.unwrap_or_default().trim().to_string();
    if commit_sha.is_empty() {
        return Err(StudioError::Network("Hugging Face API response omitted immutable commit SHA".into()));
    }
    let gated = match &api.gated {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"),
        _ => false,
    };
    let license = api.card_data.as_ref().and_then(|c| c.get("license")).and_then(|v| v.as_str()).map(str::to_string)
        .or_else(|| api.tags.iter().find_map(|t| t.strip_prefix("license:").map(str::to_string)));

    let mmproj_entry: Option<(ArtifactFileEntry, Option<ModelFileSpec>)> = api.siblings.iter().find(|s| {
        let l = s.rfilename.to_ascii_lowercase();
        l.ends_with(".gguf") && l.contains("mmproj")
    }).map(|s| {
        let sz = s.lfs.as_ref().and_then(|l| l.size).or(s.size);
        let sha = s.lfs.as_ref().and_then(|l| l.oid.clone());
        let entry = ArtifactFileEntry { path: s.rfilename.clone(), size_bytes: sz, sha256: sha.clone(), role: "mmproj".into() };
        let spec = sz.zip(sha).map(|(size, sha256)| ModelFileSpec {
            path: s.rfilename.clone(), remote_path: s.rfilename.clone(),
            source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256,
        });
        (entry, spec)
    });

    // Group weights GGUFs (single files + split-shard sets)
    let mut split_groups: BTreeMap<String, Vec<&HfApiSibling>> = BTreeMap::new();
    let mut singles: Vec<&HfApiSibling> = Vec::new();
    for s in &api.siblings {
        let lower = s.rfilename.to_ascii_lowercase();
        if !lower.ends_with(".gguf") || lower.contains("mmproj") || lower.contains("lora") { continue; }
        if let Some((prefix, _, _)) = detect_split_gguf_shard(&s.rfilename) {
            split_groups.entry(prefix).or_default().push(s);
        } else {
            singles.push(s);
        }
    }

    let mut candidates: Vec<HfGgufCandidate> = Vec::new();
    let push_candidate = |list: &mut Vec<HfGgufCandidate>, primary_name: String, members: &[&HfApiSibling], shard_count: u32| {
        let mut files = Vec::new();
        let mut specs = Vec::new();
        for m in members {
            let sz = m.lfs.as_ref().and_then(|l| l.size).or(m.size);
            let sha = m.lfs.as_ref().and_then(|l| l.oid.clone());
            files.push(ArtifactFileEntry {
                path: m.rfilename.clone(), size_bytes: sz, sha256: sha.clone(),
                role: if shard_count > 1 { "shard".into() } else { "weights".into() },
            });
            if let (Some(size), Some(sha256)) = (sz, sha) {
                specs.push(ModelFileSpec {
                    path: m.rfilename.clone(), remote_path: m.rfilename.clone(),
                    source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256,
                });
            }
        }
        if let Some((mm_entry, mm_spec)) = &mmproj_entry {
            files.push(mm_entry.clone());
            if let Some(sp) = mm_spec { specs.push(sp.clone()); }
        }
        let has_missing_sizes = files.iter().any(|f| f.size_bytes.is_none());
        let sum: u64 = files.iter().filter_map(|f| f.size_bytes).sum();
        list.push(HfGgufCandidate {
            id: primary_name.clone(),
            quant_label: infer_quant_label(&primary_name),
            filename: primary_name,
            files,
            total_bytes_known: (sum > 0).then_some(sum),
            has_missing_sizes,
            split_shard_count: shard_count,
            has_mmproj_sibling: mmproj_entry.is_some(),
            download_specs: specs,
        });
    };

    for s in singles { push_candidate(&mut candidates, s.rfilename.clone(), &[s], 1); }
    for (_prefix, mut shards) in split_groups {
        shards.sort_by(|a, b| a.rfilename.cmp(&b.rfilename));
        if let Some(first) = shards.first() {
            let count = shards.len() as u32;
            push_candidate(&mut candidates, first.rfilename.clone(), &shards, count);
        }
    }

    if candidates.is_empty() {
        let looks_mlx = api.tags.iter().any(|t| t.eq_ignore_ascii_case("mlx"))
            || api.siblings.iter().any(|s| s.rfilename.ends_with(".safetensors"));
        let reason = if looks_mlx {
            "Repository contains no GGUF weights (looks like Safetensors/MLX; switch format to MLX Snapshot on Apple Silicon Mac).".into()
        } else {
            "Repository contains no supported GGUF files.".into()
        };
        return Ok(HfRepoInspection {
            repo_id, commit_sha, browser_url, gated,
            gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
            candidates, selected_candidate_id: None, selected_artifact: None, inspect_stats: None,
            compatibility: CompatibilityVerdict::Unsupported { reason },
            privacy_notice: HF_PRIVACY_NOTICE.into(),
        });
    }

    // Prefer requested file, then Q4_K_M, then Q8_0, then first candidate.
    let selected = preferred_file
        .and_then(|pf| candidates.iter().find(|c| c.filename == pf || c.id == pf))
        .or_else(|| candidates.iter().find(|c| c.quant_label == "Q4_K_M"))
        .or_else(|| candidates.iter().find(|c| c.quant_label == "Q8_0"))
        .unwrap_or(&candidates[0])
        .clone();

    let inspect_url = format!("{base}/{repo_id}/resolve/{commit_sha}/{}", selected.filename);
    let handle = tokio::runtime::Handle::current();
    let token = config.bearer_token.clone();
    let range_client = client.clone();
    let (parsed_res, stats) = tokio::task::spawn_blocking(move || {
        let fetcher = HttpRangeFetcher { handle, client: range_client, url: inspect_url, bearer_token: token };
        inspect_remote_gguf_with_fetcher(fetcher)
    }).await.map_err(|e| StudioError::Network(format!("range inspection task failed: {e}")))?;

    let (gguf_meta, compatibility) = match parsed_res {
        Ok(m) => { let v = classify_gguf_compatibility(&m); (Some(m), v) }
        Err(v) => (None, v),
    };
    let default_ctx = gguf_meta.as_ref().and_then(|m| m.context_length).unwrap_or(8_192).clamp(2_048, 32_768);
    let backend = format!("{:?}", detect_gpu_backend()).to_ascii_lowercase();
    let resource_estimate = estimate_gguf_memory_range(
        &selected.files, gguf_meta.as_ref(), default_ctx, "q8_0", &backend, 1,
        config.host_ram_bytes, config.host_free_disk_bytes,
    );
    let mut id_hasher = Sha256::new();
    id_hasher.update(format!("{repo_id}@{commit_sha}/{}", selected.filename).as_bytes());
    let short_id = hex::encode(id_hasher.finalize())[..12].to_string();
    let slug: String = repo_id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let artifact_id = format!("hf-{}-{}", slug.trim_matches('-').chars().take(28).collect::<String>(), short_id);
    let display_name = gguf_meta.as_ref().and_then(|m| m.name.clone()).filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{} ({})", repo_id.split('/').next_back().unwrap_or(&repo_id), selected.quant_label));

    let artifact = ModelArtifact {
        artifact_id,
        display_name,
        format: ArtifactFormat::Gguf,
        provenance: ArtifactProvenance::HuggingFace {
            repo_id: repo_id.clone(), revision: commit_sha.clone(), gated, browser_url: browser_url.clone(),
        },
        files: selected.files.clone(),
        gguf_metadata: gguf_meta,
        mlx_metadata: None,
        split_shard_count: selected.split_shard_count,
        has_mmproj_sibling: selected.has_mmproj_sibling,
        compatibility: compatibility.clone(),
        resource_estimate,
        local_dir: None,
        files_verified: false,
        installed_at: None,
        badge_text: format!("Pinned commit {} · Not yet installed", &commit_sha[..commit_sha.len().min(10)]),
    };

    Ok(HfRepoInspection {
        repo_id, commit_sha, browser_url, gated,
        gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
        candidates, selected_candidate_id: Some(selected.id), selected_artifact: Some(artifact),
        inspect_stats: Some(stats), compatibility, privacy_notice: HF_PRIVACY_NOTICE.into(),
    })
}

#[derive(Debug, Deserialize)]
struct HfApiSearchRow {
    id: String,
    #[serde(default)] author: Option<String>,
    #[serde(default)] downloads: u64,
    #[serde(default)] likes: u64,
    #[serde(default)] gated: serde_json::Value,
    #[serde(default, rename = "lastModified")] last_modified: Option<String>,
    #[serde(default)] tags: Vec<String>,
}

pub async fn search_hf_gguf_repos(
    query: &str,
    limit: usize,
    config: &HfInspectConfig,
) -> Result<HfSearchResponse, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, "Hugging Face model search")
        .map_err(StudioError::PolicyBlocked)?;
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(HfSearchResponse { query: String::new(), hits: Vec::new(), privacy_notice: HF_PRIVACY_NOTICE.into() });
    }
    let capped = limit.clamp(1, 20);
    let client = build_hf_client()?;
    let url = format!("{}/api/models", config.base_url.trim_end_matches('/'));
    let resp = client.get(&url)
        .query(&[("search", trimmed), ("filter", "gguf"), ("sort", "downloads"), ("direction", "-1"), ("limit", &capped.to_string())])
        .header(ACCEPT, "application/json")
        .send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(StudioError::Network(format!("Hugging Face search returned HTTP {}", resp.status().as_u16())));
    }
    let rows: Vec<HfApiSearchRow> = resp.json().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let hits = rows.into_iter().map(|r| {
        let gated = match &r.gated {
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"),
            _ => false,
        };
        let author = r.author.unwrap_or_else(|| r.id.split('/').next().unwrap_or("").to_string());
        let browser_url = format!("https://huggingface.co/{}", r.id);
        HfSearchHit { repo_id: r.id, author, downloads: r.downloads, likes: r.likes, gated, last_modified: r.last_modified, tags: r.tags.into_iter().take(6).collect(), browser_url }
    }).collect();
    Ok(HfSearchResponse { query: trimmed.to_string(), hits, privacy_notice: HF_PRIVACY_NOTICE.into() })
}

// ---- Short Loopback Smoke Check (Per-Check Evidence; Timeout is Never a Pass) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmokeCheckRequest {
    pub base_url: String,
    pub model_id: String,
    pub artifact_id: String,
    pub profile: ExecutionProfile,
    pub hardware_summary: String,
    #[serde(default)] pub cold_load: bool,
    #[serde(default)] pub timeout_secs: Option<u64>,
    #[serde(default)] pub run_json_fixture: bool,
}

pub fn is_strict_loopback_endpoint(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("http://").or_else(|| trimmed.strip_prefix("https://")) else { return false; };
    let host_port = rest.split('/').next().unwrap_or("");
    if host_port.starts_with("[::1]") { return true; }
    let host = host_port.split(':').next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost")
}

pub async fn run_loopback_smoke_check(req: SmokeCheckRequest) -> Result<EvaluationRun, StudioError> {
    if !is_strict_loopback_endpoint(&req.base_url) {
        return Err(StudioError::NonLoopbackUrl(req.base_url));
    }
    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(DEFAULT_SMOKE_TIMEOUT_SECS).clamp(5, 60));
    let client = reqwest::Client::builder().timeout(timeout).no_proxy().build()
        .map_err(|e| StudioError::Network(e.to_string()))?;
    let base = req.base_url.trim_end_matches('/');
    let mut checks = Vec::new();
    let mut load_ms = None;
    let mut ttft_ms = None;
    let mut tok_per_sec = None;

    // 1. Endpoint availability (/v1/models)
    let t0 = Instant::now();
    let models_res = client.get(format!("{base}/v1/models")).send().await;
    let m_ms = t0.elapsed().as_millis() as u64;
    let endpoint_ok = match models_res {
        Ok(r) if r.status().is_success() => {
            load_ms = Some(m_ms);
            checks.push(EvaluationCheckResult {
                id: "endpoint_ready".into(), title: "Local endpoint responds".into(),
                outcome: CheckOutcome::Passed, duration_ms: m_ms,
                detail: format!("GET /v1/models returned 200 in {m_ms} ms."), capability_tag: None,
            });
            true
        }
        Ok(r) => {
            checks.push(EvaluationCheckResult {
                id: "endpoint_ready".into(), title: "Local endpoint responds".into(),
                outcome: CheckOutcome::Failed, duration_ms: m_ms,
                detail: format!("GET /v1/models returned HTTP {}.", r.status().as_u16()), capability_tag: None,
            });
            false
        }
        Err(e) => {
            let outcome = if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed };
            checks.push(EvaluationCheckResult {
                id: "endpoint_ready".into(), title: "Local endpoint responds".into(),
                outcome, duration_ms: m_ms,
                detail: format!("Could not reach loopback endpoint: {e}"), capability_tag: None,
            });
            false
        }
    };

    // 2. Short completion smoke test
    if !endpoint_ok {
        checks.push(EvaluationCheckResult {
            id: "basic_response".into(), title: "Short text response".into(),
            outcome: CheckOutcome::Skipped, duration_ms: 0, detail: "Skipped because endpoint was unavailable.".into(), capability_tag: None,
        });
    } else {
        let t1 = Instant::now();
        let body = serde_json::json!({
            "model": req.model_id,
            "messages": [{"role": "user", "content": "Reply with the single word: OK"}],
            "max_tokens": 24,
            "temperature": 0.0
        });
        let chat_res = client.post(format!("{base}/v1/chat/completions")).json(&body).send().await;
        let dur_ms = t1.elapsed().as_millis() as u64;
        match chat_res {
            Ok(r) if r.status().is_success() => {
                let parsed = r.json::<serde_json::Value>().await.ok();
                let text = parsed.as_ref()
                    .and_then(|v| v.pointer("/choices/0/message/content")).and_then(|v| v.as_str()).unwrap_or("").trim();
                let completion_tokens = parsed.as_ref()
                    .and_then(|v| v.pointer("/usage/completion_tokens")).and_then(|v| v.as_u64());
                if !text.is_empty() {
                    ttft_ms = Some(dur_ms);
                    if let Some(toks) = completion_tokens && dur_ms > 0 {
                        tok_per_sec = Some((toks as f64) / (dur_ms as f64 / 1000.0));
                    }
                    checks.push(EvaluationCheckResult {
                        id: "basic_response".into(), title: "Short text response".into(),
                        outcome: CheckOutcome::Passed, duration_ms: dur_ms,
                        detail: format!("Received non-empty reply in {dur_ms} ms under this execution profile."),
                        capability_tag: Some("text".into()),
                    });
                } else {
                    checks.push(EvaluationCheckResult {
                        id: "basic_response".into(), title: "Short text response".into(),
                        outcome: CheckOutcome::Failed, duration_ms: dur_ms,
                        detail: "Model returned an empty response.".into(), capability_tag: None,
                    });
                }
            }
            Ok(r) => checks.push(EvaluationCheckResult {
                id: "basic_response".into(), title: "Short text response".into(),
                outcome: CheckOutcome::Failed, duration_ms: dur_ms,
                detail: format!("POST /v1/chat/completions returned HTTP {}.", r.status().as_u16()), capability_tag: None,
            }),
            Err(e) => checks.push(EvaluationCheckResult {
                id: "basic_response".into(), title: "Short text response".into(),
                outcome: if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed },
                duration_ms: dur_ms,
                detail: if e.is_timeout() { format!("Timed out after {}s (never counted as pass).", timeout.as_secs()) } else { e.to_string() },
                capability_tag: None,
            }),
        }
    }

    // 3. Optional short strict JSON fixture (only grants `json_schema` on actual parse pass)
    if req.run_json_fixture {
        if !endpoint_ok {
            checks.push(EvaluationCheckResult {
                id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                outcome: CheckOutcome::Skipped, duration_ms: 0, detail: "Skipped because endpoint was unavailable.".into(), capability_tag: None,
            });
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
                        .and_then(|v| v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(str::to_string))
                        .unwrap_or_default();
                    let valid_obj = serde_json::from_str::<serde_json::Value>(content.trim()).ok()
                        .is_some_and(|v| v.as_object().is_some_and(|o| o.get("status").and_then(|s| s.as_str()) == Some("ok")));
                    checks.push(EvaluationCheckResult {
                        id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                        outcome: if valid_obj { CheckOutcome::Passed } else { CheckOutcome::Failed },
                        duration_ms: dur_ms,
                        detail: if valid_obj { "Returned valid JSON matching fixture schema.".into() } else { "Output did not match required JSON fixture.".into() },
                        capability_tag: valid_obj.then(|| "json_schema".into()),
                    });
                }
                Ok(r) => checks.push(EvaluationCheckResult {
                    id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                    outcome: CheckOutcome::Failed, duration_ms: dur_ms,
                    detail: format!("JSON fixture returned HTTP {}.", r.status().as_u16()), capability_tag: None,
                }),
                Err(e) => checks.push(EvaluationCheckResult {
                    id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                    outcome: if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed },
                    duration_ms: dur_ms,
                    detail: if e.is_timeout() { "JSON fixture timed out (inconclusive).".into() } else { e.to_string() },
                    capability_tag: None,
                }),
            }
        }
    }

    let fp = req.profile.compute_fingerprint();
    Ok(EvaluationRun {
        run_id: Uuid::new_v4().to_string(),
        artifact_id: req.artifact_id,
        profile_id: req.profile.profile_id,
        profile_fingerprint: fp,
        suite_version: "smoke-v1".into(),
        hardware_summary: req.hardware_summary,
        cold_load: req.cold_load,
        recorded_at: Utc::now(),
        load_ms,
        ttft_ms,
        tok_per_sec,
        checks,
    })
}

// ---- Milestone 1B: Dedicated Apple Silicon MLX Snapshot Profile ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfMlxInspection {
    pub repo_id: String,
    pub commit_sha: String,
    pub browser_url: String,
    pub gated: bool,
    pub gated_notice: Option<String>,
    pub license: Option<String>,
    pub mlx_metadata: Option<MlxSnapshotMetadata>,
    pub artifact: Option<ModelArtifact>,
    pub download_specs: Vec<ModelFileSpec>,
    pub missing_indexed_shards: Vec<String>,
    pub compatibility: CompatibilityVerdict,
    pub privacy_notice: String,
}

fn parse_mlx_config_json(raw: &[u8]) -> Result<MlxSnapshotMetadata, StudioError> {
    let v: serde_json::Value = serde_json::from_slice(raw)?;
    let model_type = v.get("model_type").and_then(|s| s.as_str()).map(str::to_string)
        .or_else(|| v.pointer("/text_config/model_type").and_then(|s| s.as_str()).map(str::to_string));
    let architectures = v.get("architectures").and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let pick_u32 = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).or_else(|| v.get("text_config").and_then(|t| t.get(*k))).and_then(|n| n.as_u64()).map(|n| n.min(u64::from(u32::MAX)) as u32));
    let quant = v.get("quantization").or_else(|| v.get("quantization_config"));
    let quantization_bits = quant.and_then(|q| q.get("bits")).and_then(|n| n.as_u64()).map(|n| n as u32);
    let quantization_group_size = quant.and_then(|q| q.get("group_size")).and_then(|n| n.as_u64()).map(|n| n as u32);
    let requires_vlm_factory = model_type.as_deref() == Some("qwen4_exp");
    let has_vision_config = requires_vlm_factory || v.get("vision_config").is_some() || v.get("visual").is_some();
    Ok(MlxSnapshotMetadata {
        model_type, architectures,
        max_position_embeddings: pick_u32(&["max_position_embeddings", "max_seq_len"]),
        hidden_size: pick_u32(&["hidden_size", "n_embd"]),
        num_hidden_layers: pick_u32(&["num_hidden_layers", "n_layer"]),
        num_key_value_heads: pick_u32(&["num_key_value_heads", "num_attention_heads"]),
        quantization_bits, quantization_group_size,
        shard_count: 0, has_tokenizer: false, has_chat_template: false,
        has_vision_config, has_vision_processor: false, requires_vlm_factory,
    })
}

pub fn classify_mlx_compatibility(
    meta: &MlxSnapshotMetadata,
    is_apple_silicon: bool,
    missing_shards: &[String],
) -> CompatibilityVerdict {
    if !is_apple_silicon {
        return CompatibilityVerdict::Unsupported {
            reason: "Apple Silicon macOS is required to run MLX snapshots locally (use a GGUF artifact on this device, or run MLX on a paired Apple Silicon Mac).".into(),
        };
    }
    if meta.shard_count == 0 {
        return CompatibilityVerdict::Unsupported { reason: "Snapshot contains no .safetensors weight shards.".into() };
    }
    if !missing_shards.is_empty() {
        return CompatibilityVerdict::Unsupported {
            reason: format!("Incomplete MLX snapshot: missing {} shard(s) referenced by model.safetensors.index.json ({}).", missing_shards.len(), missing_shards.iter().take(3).cloned().collect::<Vec<_>>().join(", ")),
        };
    }
    if !meta.has_tokenizer {
        return CompatibilityVerdict::MetadataIncomplete { reason: "Snapshot is missing tokenizer.json / tokenizer_config.json.".into() };
    }
    let Some(raw_ty) = meta.model_type.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return CompatibilityVerdict::MetadataIncomplete { reason: "config.json did not declare `model_type`.".into() };
    };
    let ty = raw_ty.to_ascii_lowercase();
    if SUPPORTED_MLX_MODEL_TYPES.contains(&ty.as_str()) {
        CompatibilityVerdict::Supported
    } else if EXPERIMENTAL_MLX_MODEL_TYPES.contains(&ty.as_str()) {
        CompatibilityVerdict::Experimental {
            reason: format!("MLX model_type `{raw_ty}` is marked experimental in Cloak's vmlx-swift runner; verify with a Quick Smoke Check."),
        }
    } else {
        CompatibilityVerdict::Unsupported {
            reason: format!("MLX model_type `{raw_ty}` is not in Cloak's supported vmlx-swift profile."),
        }
    }
}

pub fn estimate_mlx_memory_range(
    files: &[ArtifactFileEntry],
    meta: Option<&MlxSnapshotMetadata>,
    context_tokens: u32,
    concurrency: u32,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
) -> EstimatedMemoryRange {
    let synth_gguf = meta.map(|m| GgufMetadata {
        context_length: m.max_position_embeddings,
        block_count: m.num_hidden_layers,
        embedding_length: m.hidden_size,
        head_count_kv: m.num_key_value_heads,
        ..Default::default()
    });
    estimate_gguf_memory_range(files, synth_gguf.as_ref(), context_tokens, "f16", "metal-mlx", concurrency, host_ram_bytes, host_free_disk_bytes)
}

fn parse_safetensors_index_shards(raw: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw) else { return Vec::new(); };
    let Some(map) = v.get("weight_map").and_then(|w| w.as_object()) else { return Vec::new(); };
    let mut set = BTreeSet::new();
    for val in map.values() {
        if let Some(s) = val.as_str() { set.insert(s.to_string()); }
    }
    set.into_iter().collect()
}

fn is_mlx_support_file(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if lower == "config.json" || lower == "generation_config.json" || lower == "model.safetensors.index.json" { return Some("config"); }
    if lower == "tokenizer.json" || lower == "tokenizer_config.json" || lower == "tokenizer.model" || lower == "special_tokens_map.json" || lower == "vocab.json" || lower == "merges.txt" || lower == "chat_template.jinja" || lower == "chat_template.json" { return Some("tokenizer"); }
    if lower == "preprocessor_config.json" || lower == "processor_config.json" || lower == "video_preprocessor_config.json" { return Some("processor"); }
    if lower.ends_with(".safetensors") { return Some("weights"); }
    None
}

/// 100% offline inspection of a local Apple Silicon MLX snapshot directory.
pub fn inspect_local_mlx_dir(
    dir: &Path,
    is_apple_silicon: bool,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
) -> Result<ModelArtifact, StudioError> {
    if !dir.is_dir() {
        return Err(StudioError::InvalidRef(format!("directory not found: {}", dir.display())));
    }
    let config_path = dir.join("config.json");
    if !config_path.is_file() {
        return Err(StudioError::InvalidRef("directory does not contain config.json (not an MLX snapshot)".into()));
    }
    let cfg_bytes = fs::read(&config_path)?;
    if cfg_bytes.len() > MAX_MLX_CONFIG_BYTES {
        return Err(StudioError::InvalidRef("config.json exceeds bounded inspection limit (256 KiB)".into()));
    }
    let mut meta = parse_mlx_config_json(&cfg_bytes)?;
    let cfg_sha = hex::encode(Sha256::digest(&cfg_bytes));

    let mut present_names = BTreeSet::new();
    let mut files = Vec::new();
    let mut shard_count = 0u32;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.path().is_file() { continue; }
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(role) = is_mlx_support_file(&name) {
            present_names.insert(name.clone());
            if role == "weights" { shard_count += 1; }
            let sz = entry.metadata().ok().map(|m| m.len());
            let sha = if name == "config.json" { Some(cfg_sha.clone()) } else { None };
            files.push(ArtifactFileEntry { path: name, size_bytes: sz, sha256: sha, role: role.into() });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    meta.shard_count = shard_count;
    meta.has_tokenizer = present_names.contains("tokenizer.json") || present_names.contains("tokenizer_config.json");
    meta.has_chat_template = present_names.contains("chat_template.jinja") || present_names.contains("chat_template.json") || present_names.contains("tokenizer_config.json");
    meta.has_vision_processor = present_names.contains("preprocessor_config.json") || present_names.contains("processor_config.json");

    let mut missing_shards = Vec::new();
    let index_path = dir.join("model.safetensors.index.json");
    if index_path.is_file() && let Ok(idx_bytes) = fs::read(&index_path) && idx_bytes.len() <= MAX_MLX_INDEX_BYTES {
        for req_shard in parse_safetensors_index_shards(&idx_bytes) {
            if !present_names.contains(&req_shard) { missing_shards.push(req_shard); }
        }
    }
    let compatibility = classify_mlx_compatibility(&meta, is_apple_silicon, &missing_shards);
    let ctx = meta.max_position_embeddings.unwrap_or(8_192).clamp(2_048, 32_768);
    let resource_estimate = estimate_mlx_memory_range(&files, Some(&meta), ctx, 1, host_ram_bytes, host_free_disk_bytes);
    let folder_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("mlx-snapshot").to_string();
    let mut id_h = Sha256::new();
    id_h.update(format!("{}|{}|{}", dir.display(), cfg_sha, shard_count).as_bytes());
    let artifact_id = format!("local-mlx-{}", &hex::encode(id_h.finalize())[..16]);
    Ok(ModelArtifact {
        artifact_id,
        display_name: folder_name,
        format: ArtifactFormat::MlxSnapshot,
        provenance: ArtifactProvenance::LocalFile { path: dir.to_string_lossy().into_owned() },
        files,
        gguf_metadata: None,
        mlx_metadata: Some(meta),
        split_shard_count: shard_count.max(1),
        has_mmproj_sibling: false,
        compatibility,
        resource_estimate,
        local_dir: Some(dir.to_string_lossy().into_owned()),
        files_verified: missing_shards.is_empty() && shard_count > 0,
        installed_at: Some(Utc::now()),
        badge_text: PINNED_VERIFIED_BADGE.into(),
    })
}

async fn fetch_bounded_small_file(
    client: &reqwest::Client,
    url: &str,
    bearer_token: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, StudioError> {
    let mut req = client.get(url);
    if let Some(tok) = bearer_token.filter(|s| !s.trim().is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim()));
    }
    let mut resp = req.send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(StudioError::Network(format!("HTTP {} fetching {}", resp.status().as_u16(), url)));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| StudioError::Network(e.to_string()))? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(StudioError::Network(format!("file exceeded bounded metadata limit ({max_bytes} bytes)")));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Inspects an Apple Silicon MLX snapshot repository on Hugging Face (e.g. `mlx-community/...`),
/// fetching ONLY bounded JSON metadata (`config.json` and optional `model.safetensors.index.json`),
/// never downloading safetensors weights during inspection.
pub async fn inspect_hf_mlx_repo(
    repo_ref: &str,
    config: &HfInspectConfig,
) -> Result<HfMlxInspection, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, "Hugging Face MLX repository inspection")
        .map_err(StudioError::PolicyBlocked)?;
    let repo_id = normalize_hf_repo_id(repo_ref)?;
    let base = config.base_url.trim_end_matches('/');
    let browser_url = format!("https://huggingface.co/{repo_id}");
    let client = build_hf_client()?;
    let meta_url = format!("{base}/api/models/{repo_id}?blobs=true");
    let mut req = client.get(&meta_url).header(ACCEPT, "application/json");
    if let Some(tok) = config.bearer_token.as_deref().filter(|s| !s.trim().is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok.trim()));
    }
    let resp = req.send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Ok(HfMlxInspection {
            repo_id, commit_sha: String::new(), browser_url, gated: true,
            gated_notice: Some(HF_GATED_NOTICE.into()), license: None, mlx_metadata: None, artifact: None,
            download_specs: Vec::new(), missing_indexed_shards: Vec::new(),
            compatibility: CompatibilityVerdict::Unsupported { reason: "Gated or private MLX repository requires Hugging Face approval/authentication.".into() },
            privacy_notice: HF_PRIVACY_NOTICE.into(),
        });
    }
    if status != 200 {
        return Err(StudioError::Network(format!("Hugging Face API returned HTTP {status} for {repo_id}")));
    }
    let api: HfApiModelResponse = resp.json().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let commit_sha = api.sha.unwrap_or_default().trim().to_string();
    if commit_sha.is_empty() {
        return Err(StudioError::Network("Hugging Face API response omitted immutable commit SHA".into()));
    }
    let gated = match &api.gated {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"),
        _ => false,
    };
    let license = api.card_data.as_ref().and_then(|c| c.get("license")).and_then(|v| v.as_str()).map(str::to_string)
        .or_else(|| api.tags.iter().find_map(|t| t.strip_prefix("license:").map(str::to_string)));

    let mut files = Vec::new();
    let mut download_specs = Vec::new();
    let mut present_names = BTreeSet::new();
    let mut shard_count = 0u32;
    for s in &api.siblings {
        let Some(role) = is_mlx_support_file(&s.rfilename) else { continue; };
        present_names.insert(s.rfilename.clone());
        if role == "weights" { shard_count += 1; }
        let sz = s.lfs.as_ref().and_then(|l| l.size).or(s.size);
        let sha = s.lfs.as_ref().and_then(|l| l.oid.clone());
        files.push(ArtifactFileEntry { path: s.rfilename.clone(), size_bytes: sz, sha256: sha.clone(), role: role.into() });
        if let (Some(size), Some(sha256)) = (sz, sha) {
            download_specs.push(ModelFileSpec {
                path: s.rfilename.clone(), remote_path: s.rfilename.clone(),
                source_repo: repo_id.clone(), source_revision: commit_sha.clone(), size, sha256,
            });
        }
    }
    if !present_names.contains("config.json") || shard_count == 0 {
        let has_gguf = api.siblings.iter().any(|s| s.rfilename.to_ascii_lowercase().ends_with(".gguf"));
        let reason = if has_gguf {
            "Repository contains GGUF weights rather than an MLX safetensors snapshot; use the GGUF inspector.".into()
        } else {
            "Repository is missing config.json or .safetensors weight shards required for an MLX snapshot.".into()
        };
        return Ok(HfMlxInspection {
            repo_id, commit_sha, browser_url, gated, gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
            mlx_metadata: None, artifact: None, download_specs: Vec::new(), missing_indexed_shards: Vec::new(),
            compatibility: CompatibilityVerdict::Unsupported { reason }, privacy_notice: HF_PRIVACY_NOTICE.into(),
        });
    }

    let cfg_url = format!("{base}/{repo_id}/resolve/{commit_sha}/config.json");
    let cfg_bytes = fetch_bounded_small_file(&client, &cfg_url, config.bearer_token.as_deref(), MAX_MLX_CONFIG_BYTES).await?;
    let mut meta = parse_mlx_config_json(&cfg_bytes)?;
    meta.shard_count = shard_count;
    meta.has_tokenizer = present_names.contains("tokenizer.json") || present_names.contains("tokenizer_config.json");
    meta.has_chat_template = present_names.contains("chat_template.jinja") || present_names.contains("chat_template.json") || present_names.contains("tokenizer_config.json");
    meta.has_vision_processor = present_names.contains("preprocessor_config.json") || present_names.contains("processor_config.json");

    let mut missing_indexed_shards = Vec::new();
    if present_names.contains("model.safetensors.index.json") {
        let idx_url = format!("{base}/{repo_id}/resolve/{commit_sha}/model.safetensors.index.json");
        if let Ok(idx_bytes) = fetch_bounded_small_file(&client, &idx_url, config.bearer_token.as_deref(), MAX_MLX_INDEX_BYTES).await {
            for shard in parse_safetensors_index_shards(&idx_bytes) {
                if !present_names.contains(&shard) { missing_indexed_shards.push(shard); }
            }
        }
    }

    let compatibility = classify_mlx_compatibility(&meta, config.is_apple_silicon, &missing_indexed_shards);
    let ctx = meta.max_position_embeddings.unwrap_or(8_192).clamp(2_048, 32_768);
    let resource_estimate = estimate_mlx_memory_range(&files, Some(&meta), ctx, 1, config.host_ram_bytes, config.host_free_disk_bytes);
    let mut id_h = Sha256::new();
    id_h.update(format!("mlx:{repo_id}@{commit_sha}").as_bytes());
    let short_id = hex::encode(id_h.finalize())[..12].to_string();
    let slug: String = repo_id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let artifact_id = format!("mlx-{}-{}", slug.trim_matches('-').chars().take(28).collect::<String>(), short_id);
    let quant_note = meta.quantization_bits.map(|b| format!(" ({b}-bit MLX)")).unwrap_or_else(|| " (MLX)".into());
    let display_name = format!("{}{}", repo_id.split('/').next_back().unwrap_or(&repo_id), quant_note);

    let artifact = ModelArtifact {
        artifact_id, display_name, format: ArtifactFormat::MlxSnapshot,
        provenance: ArtifactProvenance::HuggingFace { repo_id: repo_id.clone(), revision: commit_sha.clone(), gated, browser_url: browser_url.clone() },
        files, gguf_metadata: None, mlx_metadata: Some(meta.clone()),
        split_shard_count: shard_count, has_mmproj_sibling: false,
        compatibility: compatibility.clone(), resource_estimate,
        local_dir: None, files_verified: false, installed_at: None,
        badge_text: format!("Pinned MLX commit {} · Not yet installed", &commit_sha[..commit_sha.len().min(10)]),
    };

    Ok(HfMlxInspection {
        repo_id, commit_sha, browser_url, gated, gated_notice: gated.then(|| HF_GATED_NOTICE.into()), license,
        mlx_metadata: Some(meta), artifact: Some(artifact), download_specs, missing_indexed_shards,
        compatibility, privacy_notice: HF_PRIVACY_NOTICE.into(),
    })
}

pub async fn search_hf_mlx_repos(
    query: &str,
    limit: usize,
    config: &HfInspectConfig,
) -> Result<HfSearchResponse, StudioError> {
    check_provisioning_allowed(config.security_profile, config.offline_session_enforced, "Hugging Face MLX model search")
        .map_err(StudioError::PolicyBlocked)?;
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(HfSearchResponse { query: String::new(), hits: Vec::new(), privacy_notice: HF_PRIVACY_NOTICE.into() });
    }
    let capped = limit.clamp(1, 20);
    let client = build_hf_client()?;
    let url = format!("{}/api/models", config.base_url.trim_end_matches('/'));
    let resp = client.get(&url)
        .query(&[("search", trimmed), ("filter", "mlx"), ("sort", "downloads"), ("direction", "-1"), ("limit", &capped.to_string())])
        .header(ACCEPT, "application/json")
        .send().await.map_err(|e| StudioError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(StudioError::Network(format!("Hugging Face MLX search returned HTTP {}", resp.status().as_u16())));
    }
    let rows: Vec<HfApiSearchRow> = resp.json().await.map_err(|e| StudioError::Network(e.to_string()))?;
    let hits = rows.into_iter().map(|r| {
        let gated = match &r.gated {
            serde_json::Value::Bool(b) => *b,
            serde_json::Value::String(s) => !s.trim().is_empty() && !s.eq_ignore_ascii_case("false"),
            _ => false,
        };
        let author = r.author.unwrap_or_else(|| r.id.split('/').next().unwrap_or("").to_string());
        let browser_url = format!("https://huggingface.co/{}", r.id);
        HfSearchHit { repo_id: r.id, author, downloads: r.downloads, likes: r.likes, gated, last_modified: r.last_modified, tags: r.tags.into_iter().take(6).collect(), browser_url }
    }).collect();
    Ok(HfSearchResponse { query: trimmed.to_string(), hits, privacy_notice: HF_PRIVACY_NOTICE.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::{HeaderMap, StatusCode, Uri}, routing::{get, post}};

    fn ps(b: &mut Vec<u8>, s: &str) { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); }
    fn kv_s(b: &mut Vec<u8>, k: &str, v: &str) { ps(b, k); b.extend_from_slice(&8u32.to_le_bytes()); ps(b, v); }
    fn kv_u(b: &mut Vec<u8>, k: &str, v: u32) { ps(b, k); b.extend_from_slice(&4u32.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes()); }

    fn build_test_gguf(arch: &str, pad_scores_count: usize) -> Vec<u8> {
        let kv_count = if pad_scores_count > 0 { 5u64 } else { 4u64 };
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &64u64.to_le_bytes(), &kv_count.to_le_bytes()].concat();
        kv_s(&mut raw, "general.architecture", arch);
        kv_s(&mut raw, "general.name", "Test-Qwen3-4B");
        if pad_scores_count > 0 {
            ps(&mut raw, "tokenizer.ggml.scores");
            raw.extend_from_slice(&[9u32.to_le_bytes(), 6u32.to_le_bytes()].concat());
            raw.extend_from_slice(&(pad_scores_count as u64).to_le_bytes());
            raw.resize(raw.len() + pad_scores_count * 4, 0);
        }
        kv_u(&mut raw, &format!("{arch}.context_length"), 32_768);
        kv_u(&mut raw, &format!("{arch}.block_count"), 36);
        raw.resize(raw.len() + 1024, 0);
        raw
    }

    struct MemRangeFetcher {
        bytes: Vec<u8>,
        ignore_range_200: bool,
        mutate_etag_after: Option<usize>,
        calls: usize,
    }
    impl RangeFetcher for MemRangeFetcher {
        fn fetch_range(&mut self, start: u64, end_inclusive: u64, max_body_bytes: usize) -> Result<RangeResponse, RemoteRangeError> {
            self.calls += 1;
            if self.ignore_range_200 {
                return Ok(RangeResponse { status: 200, body: Vec::new(), content_range_start: None, content_range_end: None, total_size: None, etag: Some("\"v1\"".into()) });
            }
            let total = self.bytes.len() as u64;
            let s = start as usize;
            let e = (end_inclusive.min(total - 1)) as usize;
            let slice = self.bytes[s..=e].to_vec();
            assert!(slice.len() <= max_body_bytes);
            let etag = if self.mutate_etag_after.is_some_and(|n| self.calls > n) { "\"v2\"" } else { "\"v1\"" };
            Ok(RangeResponse {
                status: 206, body: slice, content_range_start: Some(start), content_range_end: Some(e as u64),
                total_size: Some(total), etag: Some(etag.into()),
            })
        }
    }

    #[test]
    fn bounded_remote_range_reader_handles_small_followup_200_etag_drift_and_budget() {
        // 1. Small header completes in 1 range request
        let small = build_test_gguf("qwen3", 0);
        let (res, stats) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: small, ignore_range_200: false, mutate_etag_after: None, calls: 0 });
        let meta = res.expect("small header should parse");
        assert_eq!(meta.architecture.as_deref(), Some("qwen3"));
        assert_eq!(meta.context_length, Some(32_768));
        assert_eq!(stats.requests_used, 1);

        // 2. Large skipped array forces follow-up Range fetch (> 64 KiB) and succeeds cleanly
        let multi = build_test_gguf("qwen3", 40_000); // 160 KiB skipped array
        let (res2, stats2) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: false, mutate_etag_after: None, calls: 0 });
        assert_eq!(res2.expect("multi-range header should parse").context_length, Some(32_768));
        assert_eq!(stats2.requests_used, 2);

        // 3. Server ignores Range (returns 200 OK) -> fail closed immediately!
        let (res3, stats3) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: true, mutate_etag_after: None, calls: 0 });
        assert!(matches!(res3, Err(CompatibilityVerdict::MetadataIncomplete { ref reason }) if reason.contains("200 OK")));
        assert_eq!(stats3.bytes_fetched, 0);

        // 4. ETag changes between initial and follow-up range -> aborts fail closed
        let (res4, _) = inspect_remote_gguf_with_fetcher(MemRangeFetcher { bytes: multi.clone(), ignore_range_200: false, mutate_etag_after: Some(1), calls: 0 });
        assert!(matches!(res4, Err(CompatibilityVerdict::MetadataIncomplete { ref reason }) if reason.contains("ETag")));

        // 5. Budget exhaustion (tiny max_requests = 1 on multi-range file) -> MetadataIncomplete
        let mut r = BoundedRemoteRangeReader::with_limits(
            MemRangeFetcher { bytes: multi, ignore_range_200: false, mutate_etag_after: None, calls: 0 },
            1, 64 * 1024, 64 * 1024, 64 * 1024,
        );
        assert!(parse_gguf_header_reader(&mut r).is_err());
        assert!(matches!(r.last_range_error(), Some(RemoteRangeError::BudgetExceeded { .. })));
    }

    #[test]
    fn local_import_split_detection_side_by_side_pinning_and_profile_invalidation() {
        assert_eq!(detect_split_gguf_shard("Qwen3-32B-Q4_K_M-00001-of-00003.gguf"), Some(("Qwen3-32B-Q4_K_M".into(), 1, 3)));
        assert_eq!(detect_split_gguf_shard("single-Q4_K_M.gguf"), None);
        assert_eq!(normalize_hf_repo_id("https://huggingface.co/Qwen/Qwen3-8B-GGUF/tree/main").unwrap(), "Qwen/Qwen3-8B-GGUF");
        assert!(normalize_hf_repo_id("https://evil.example/Qwen/Qwen3").is_err());
        assert!(normalize_hf_repo_id("../etc/passwd").is_err());

        let tmp = tempfile::tempdir().unwrap();
        let gguf_path = tmp.path().join("demo-q4_k_m.gguf");
        fs::write(&gguf_path, build_test_gguf("qwen3", 0)).unwrap();
        fs::write(tmp.path().join("mmproj-demo-f16.gguf"), b"fake-mmproj").unwrap();

        let art1 = inspect_local_gguf_file(&gguf_path, 32 * 1_073_741_824, Some(100 * 1_073_741_824)).unwrap();
        assert_eq!(art1.compatibility, CompatibilityVerdict::Supported);
        assert!(art1.files_verified && art1.has_mmproj_sibling);
        assert_eq!(art1.badge_text, PINNED_VERIFIED_BADGE);
        assert_eq!(art1.resource_estimate.performance_status, "Not measured on this device");
        assert!(art1.resource_estimate.min_ram_bytes < art1.resource_estimate.max_ram_bytes);

        // Pin two distinct artifacts side-by-side without overwriting
        let mut store = PinnedArtifactStore::open(tmp.path());
        let p1 = ExecutionProfile::default_for_artifact(&art1, "b5200", "metal");
        assert!(store.pin_side_by_side(art1.clone(), p1.clone()).unwrap());
        let mut art2 = art1.clone();
        art2.artifact_id = "local-gguf-second".into();
        let p2 = ExecutionProfile::default_for_artifact(&art2, "b5200", "metal");
        assert!(store.pin_side_by_side(art2, p2).unwrap());
        assert_eq!(store.data.artifacts.len(), 2);

        // EvaluationRun bound to profile fingerprint is invalidated when profile settings change
        let run = EvaluationRun {
            run_id: "run-1".into(), artifact_id: art1.artifact_id.clone(), profile_id: p1.profile_id.clone(),
            profile_fingerprint: p1.fingerprint.clone(), suite_version: "smoke-v1".into(), hardware_summary: "M4 Max".into(),
            cold_load: true, recorded_at: Utc::now(), load_ms: Some(120), ttft_ms: Some(45), tok_per_sec: Some(65.0),
            checks: vec![EvaluationCheckResult { id: "json_fixture".into(), title: "JSON".into(), outcome: CheckOutcome::Passed, duration_ms: 40, detail: "ok".into(), capability_tag: Some("json_schema".into()) }],
        };
        store.record_evaluation(run).unwrap();
        assert_eq!(store.valid_evaluations_for(&p1).len(), 1);
        let spec = store.export_connected_app_spec(&art1.artifact_id).unwrap();
        assert!(spec.supports_json_schema && spec.input_modalities.contains(&"image".to_string()));
        assert_eq!(spec.context_window, 32_768);

        let mut mutated_p1 = p1.clone();
        mutated_p1.kv_cache_type_k = "q4_0".into();
        mutated_p1.refresh_fingerprint();
        assert_ne!(mutated_p1.fingerprint, p1.fingerprint);
        assert!(store.valid_evaluations_for(&mutated_p1).is_empty(), "mutated execution profile must not inherit prior evaluation evidence");
    }

    #[tokio::test]
    async fn hf_inspect_search_offline_enforcement_and_loopback_smoke_check() {
        let gguf = build_test_gguf("llama", 20_000); // > 64 KiB to exercise multi-range HTTP
        let gguf_clone = gguf.clone();
        let app = Router::new()
            .route("/api/models/org/demo-gguf", get(|| async {
                axum::Json(serde_json::json!({
                    "sha": "abc123def4567890",
                    "gated": false,
                    "tags": ["gguf", "license:apache-2.0"],
                    "siblings": [
                        { "rfilename": "demo-Q4_K_M.gguf", "size": 90000, "lfs": { "oid": "1111111111111111111111111111111111111111111111111111111111111111", "size": 90000 } }
                    ]
                }))
            }))
            .route("/api/models", get(|uri: Uri| async move {
                let term = uri.query().unwrap_or("").split('&')
                    .find_map(|kv| kv.strip_prefix("search=")).unwrap_or("");
                axum::Json(serde_json::json!([{ "id": format!("org/{term}-gguf"), "author": "org", "downloads": 4200, "likes": 99, "gated": false, "tags": ["gguf"] }]))
            }))
            .route("/org/demo-gguf/resolve/abc123def4567890/demo-Q4_K_M.gguf", get(move |headers: HeaderMap| {
                let data = gguf_clone.clone();
                async move {
                    let range = headers.get(RANGE).and_then(|v| v.to_str().ok()).unwrap_or("");
                    let span = range.strip_prefix("bytes=").unwrap_or("0-0");
                    let (s, e) = span.split_once('-').unwrap();
                    let start: usize = s.parse().unwrap();
                    let end: usize = e.parse::<usize>().unwrap().min(data.len() - 1);
                    let mut out_headers = HeaderMap::new();
                    out_headers.insert(CONTENT_RANGE, format!("bytes {start}-{end}/{}", data.len()).parse().unwrap());
                    out_headers.insert(ETAG, "\"etag-demo\"".parse().unwrap());
                    (StatusCode::PARTIAL_CONTENT, out_headers, data[start..=end].to_vec())
                }
            }))
            .route("/v1/models", get(|| async { axum::Json(serde_json::json!({ "data": [{ "id": "demo" }] })) }))
            .route("/v1/chat/completions", post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                let want_json = body.get("response_format").is_some();
                let reply = if want_json { "{\"status\":\"ok\"}" } else { "OK" };
                axum::Json(serde_json::json!({ "choices": [{ "message": { "content": reply } }], "usage": { "completion_tokens": 4 } }))
            }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let base = format!("http://{addr}");

        // Offline session blocks HF inspect and search cleanly
        let offline_cfg = HfInspectConfig { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: true, base_url: base.clone(), ..Default::default() };
        assert!(matches!(inspect_hf_gguf_repo("org/demo-gguf", None, &offline_cfg).await, Err(StudioError::PolicyBlocked(_))));
        assert!(matches!(search_hf_gguf_repos("qwen", 5, &offline_cfg).await, Err(StudioError::PolicyBlocked(_))));

        // LocalOnly online explicit provisioning succeeds with immutable commit SHA + bounded multi-range inspection
        let online_cfg = HfInspectConfig { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false, base_url: base.clone(), ..Default::default() };
        let insp = inspect_hf_gguf_repo("org/demo-gguf", None, &online_cfg).await.unwrap();
        assert_eq!(insp.commit_sha, "abc123def4567890");
        assert_eq!(insp.compatibility, CompatibilityVerdict::Supported);
        assert!(insp.inspect_stats.unwrap().requests_used >= 2);
        assert_eq!(insp.candidates[0].download_specs[0].source_revision, "abc123def4567890");

        let hits = search_hf_gguf_repos("qwen", 5, &online_cfg).await.unwrap();
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].repo_id, "org/qwen-gguf");

        // Smoke check enforces loopback-only URL and records per-check results
        let art = insp.selected_artifact.unwrap();
        let prof = ExecutionProfile::default_for_artifact(&art, "b5200", "metal");
        assert!(matches!(
            run_loopback_smoke_check(SmokeCheckRequest {
                base_url: "https://example.com".into(), model_id: "demo".into(), artifact_id: art.artifact_id.clone(),
                profile: prof.clone(), hardware_summary: "test".into(), cold_load: false, timeout_secs: Some(5), run_json_fixture: true,
            }).await,
            Err(StudioError::NonLoopbackUrl(_))
        ));
        let run = run_loopback_smoke_check(SmokeCheckRequest {
            base_url: base, model_id: "demo".into(), artifact_id: art.artifact_id.clone(),
            profile: prof, hardware_summary: "test".into(), cold_load: false, timeout_secs: Some(5), run_json_fixture: true,
        }).await.unwrap();
        assert_eq!(run.checks.len(), 3);
        assert!(run.checks.iter().all(|c| c.outcome == CheckOutcome::Passed));
        assert!(run.passed_capabilities().contains(&"json_schema".to_string()));
    }
}
