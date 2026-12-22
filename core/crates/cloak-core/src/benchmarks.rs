//! Cloak Local Benchmarks (`cloak-bench/1`): offline loopback benchmark runner,
//! deterministic `speed-mem-v1` & 12-case `tool-call-v1` suites, fail-closed privacy sanitizer,
//! Ed25519 receipt signing & verification, local receipt store, and `SecurityProfile`-gated submitter.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use chrono::Utc;
use regex::Regex;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::set_owner_only_file_permissions;

use crate::jcs::{canonical_jcs_string, parse_strict_json_no_dups};
#[cfg(target_os = "linux")]
use crate::models::detect_linux_vram_bytes;
use crate::models::detect_system_memory_gib;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path, with_file_lock,
    write_owner_only_atomically,
};

pub const BENCH_SCHEMA: &str = "cloak-bench/1";
pub const BENCH_SIGNING_DOMAIN_PREFIX: &str = "cloak-bench/1:";
pub const BENCH_MAX_CANONICAL_PAYLOAD_BYTES: usize = 32_768;
pub const DEFAULT_BENCH_API_URL: &str = "https://regents.sh";
pub const BENCH_TRUST_BOUNDARIES_URL: &str = "https://regents.sh/docs/trust-boundaries";
pub const BENCH_HUB_URL: &str = "https://regents.sh/cloak/benchmarks";
pub const MAX_NON_STREAMING_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

pub const SPEED_MEM_SUITE_ID: &str = "speed-mem-v1";
pub const SPEED_MEM_SUITE_VERSION: &str = "1.0.0";
pub const SPEED_MEM_DIGEST_INPUT: &str = "cloak-bench/suite/speed-mem-v1/prompt-512-max-256-temp-0";

pub const TOOL_CALL_SUITE_ID: &str = "tool-call-v1";
pub const TOOL_CALL_SUITE_VERSION: &str = "1.0.0";
pub const TOOL_CALL_DIGEST_INPUT: &str = "cloak-bench/suite/tool-call-v1/cases-12-json-schema-strict";

/// Byte-identical deterministic technical prompt for `speed-mem-v1` (shared with macOS Swift).
pub const SPEED_MEM_PROMPT: &str = "You are auditing the storage and concurrency design of a local-first, offline cryptographic journal engine. Analyze the following system specification in clear, structured engineering prose in under 220 words.\n\nSystem Specification:\n1. Storage Layer: Append-only write-ahead log (WAL) segmented into 64 MiB immutable chunks. Each record contains a 4-byte magic header, a 64-bit monotonic sequence number, a 32-byte BLAKE3 or SHA-256 chain hash linking to the prior record, a length-prefixed canonical JSON payload, and a 64-byte Ed25519 signature.\n2. Crash Recovery: On startup, the reader scans the active segment sequentially from the last fsynced checkpoint, validates every length prefix and chain hash, truncates any partial torn tail record, and rebuilds an in-memory index mapping entity IDs to (segment_id, byte_offset, record_length).\n3. Memory Hierarchy: Hot index pages stay pinned in unified memory under a strict working-set budget. Cold segments are memory-mapped read-only with MADV_RANDOM during point lookups and MADV_SEQUENTIAL during compaction.\n4. Compaction & Snapshots: Background compaction merges two sealed segments into a deduplicated snapshot without blocking writers. Writers hold a single-writer advisory flock and publish atomic renames for manifest pointers.\n5. Isolation & Privacy: No background telemetry or outbound sockets are opened during indexing, verification, or compaction. Temporary files are created with O_CREAT | O_EXCL and mode 0600 inside an owner-only 0700 directory, fsynced, and atomically renamed into place.\n\nTasks:\n(a) Explain how torn writes during power loss are detected and bounded without corrupting committed history.\n(b) Identify the primary contention point between concurrent readers and background compaction, and propose a lock-free or epoch-based mitigation.\n(c) Estimate why unified memory bandwidth dominates sequential verification throughput compared to CPU clock speed.\n(d) List three concrete invariants an automated property test suite must verify on every build.";

const BENCH_DIR: &str = "benchmarks";
const RECEIPTS_DIR: &str = "receipts";
const SIGNING_KEY_FILE: &str = "bench-signing.key";
const SUBMISSIONS_INDEX_FILE: &str = "submissions.json";

#[derive(Debug, Error)]
pub enum BenchError {
    #[error("Refused non-loopback benchmark endpoint '{0}'. Benchmarks only connect to 127.0.0.1, localhost, or [::1].")]
    NonLoopbackEndpoint(String),
    #[error("Benchmark submission uses direct HTTPS and is off under Local only / Anon only. Choose All modes (privateCloud) to share a signed receipt.")]
    BlockedByLocalOnlyProfile,
    #[error("Refused insecure submission URL '{0}'. Submission requires HTTPS (or loopback for local dev).")]
    HttpsRequired(String),
    #[error("Privacy check blocked receipt: {0}")]
    PrivacyViolation(String),
    #[error("Benchmark validation failed: {0}")]
    InvalidBounds(String),
    #[error("Invalid benchmark schema: {0}")]
    SchemaMismatch(String),
    #[error("Unexpected fields rejected by strict schema check: {}", .0.join(", "))]
    UnknownPayloadFields(Vec<String>),
    #[error("Canonical benchmark payload exceeds 32,768 bytes ({0} bytes).")]
    PayloadTooLarge(usize),
    #[error("Receipt payload SHA-256 digest does not match payload_canonical_json.")]
    Sha256Mismatch,
    #[error("Invalid Ed25519 signature: {0}")]
    InvalidSignature(String),
    #[error("Benchmark signing key error: {0}")]
    SigningKey(String),
    #[error("Local benchmark server error: {0}")]
    Endpoint(String),
    #[error("Submission error: {0}")]
    Submission(String),
    #[error("Storage error: {0}")]
    Storage(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Benchmark cancelled.")]
    Cancelled,
}

impl BenchError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NonLoopbackEndpoint(_) => "non_loopback_endpoint",
            Self::BlockedByLocalOnlyProfile => "blocked_by_local_only_profile",
            Self::HttpsRequired(_) => "https_required",
            Self::PrivacyViolation(_) => "privacy_violation",
            Self::InvalidBounds(_) => "invalid_bounds",
            Self::SchemaMismatch(_) | Self::Json(_) => "schema_mismatch",
            Self::UnknownPayloadFields(_) => "unknown_payload_fields",
            Self::PayloadTooLarge(_) => "payload_too_large",
            Self::Sha256Mismatch => "sha256_mismatch",
            Self::InvalidSignature(_) => "invalid_signature",
            Self::SigningKey(_) => "signing_key_error",
            Self::Endpoint(_) => "endpoint_error",
            Self::Submission(_) => "invalid_response",
            Self::Storage(_) => "storage_error",
            Self::Cancelled => "cancelled",
        }
    }
}

// MARK: - Wire Schema (`cloak-bench/1`)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchSignature {
    pub algorithm: String,
    pub public_key_b64: String,
    pub signature_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchEnvelope {
    pub schema: String,
    pub payload_canonical_json: String,
    pub payload_sha256: String,
    #[serde(default)]
    pub signature: Option<BenchSignature>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchHardware {
    pub chip: String,
    pub chip_family: String,
    pub ram_gib: u32,
    #[serde(default)]
    pub gpu_vram_gib: Option<u32>,
    pub os: String,
    pub os_version: String,
    pub arch: String,
    #[serde(default)]
    pub form_factor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchModel {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub maker: Option<String>,
    pub quantization: String,
    #[serde(default)]
    pub weights_sha256: Option<String>,
    #[serde(default)]
    pub adapter_name: Option<String>,
    #[serde(default)]
    pub draft_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openface_infohash_v2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openface_repo_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchRuntime {
    pub engine: String,
    #[serde(default)]
    pub engine_version: Option<String>,
    pub cloak_version: String,
    pub cloak_channel: String,
    pub setup_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchSuite {
    pub id: String,
    pub version: String,
    pub digest_sha256: String,
    pub category: String,
    pub used_for: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchMetrics {
    pub headline_value: String,
    pub headline_numeric: f64,
    pub headline_unit: String,
    #[serde(default)]
    pub decode_tok_s: Option<f64>,
    #[serde(default)]
    pub prefill_tok_s: Option<f64>,
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    pub peak_ram_gb: f64,
    pub context_tokens: u32,
    pub duration_ms: u64,
    #[serde(default)]
    pub cases_ok: Option<u32>,
    #[serde(default)]
    pub cases_total: Option<u32>,
    pub tokens_used: u64,
    pub thermal_state: String,
    pub thinking_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchAttribution {
    pub anonymous: bool,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub x_handle: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

impl Default for BenchAttribution {
    fn default() -> Self {
        Self {
            anonymous: true,
            handle: None,
            x_handle: None,
            source_url: None,
        }
    }
}

impl BenchAttribution {
    pub fn normalized(
        anonymous: bool,
        handle: Option<String>,
        x_handle: Option<String>,
        source_url: Option<String>,
    ) -> Self {
        if anonymous {
            return Self::default();
        }
        let clean = |opt: Option<String>| {
            opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        };
        let clean_x = clean(x_handle).map(|s| s.trim_start_matches('@').to_string()).filter(|s| !s.is_empty());
        Self {
            anonymous: false,
            handle: clean(handle),
            x_handle: clean_x,
            source_url: clean(source_url),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchPayload {
    pub recorded_at: String,
    pub machine_slug: String,
    pub hardware: BenchHardware,
    pub model: BenchModel,
    pub runtime: BenchRuntime,
    pub suite: BenchSuite,
    pub metrics: BenchMetrics,
    pub attribution: BenchAttribution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchSuiteKind {
    SpeedMem,
    ToolCall,
}

impl<'de> Deserialize<'de> for BenchSuiteKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown benchmark suite '{raw}'")))
    }
}

impl BenchSuiteKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "speed-mem-v1" | "speed-mem" | "speed" => Some(Self::SpeedMem),
            "tool-call-v1" | "tool-call" | "tools" => Some(Self::ToolCall),
            _ => None,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::SpeedMem => SPEED_MEM_SUITE_ID,
            Self::ToolCall => TOOL_CALL_SUITE_ID,
        }
    }

    pub fn digest_sha256(self) -> String {
        match self {
            Self::SpeedMem => sha256_hex_bytes(SPEED_MEM_DIGEST_INPUT.as_bytes()),
            Self::ToolCall => sha256_hex_bytes(TOOL_CALL_DIGEST_INPUT.as_bytes()),
        }
    }

    pub fn metadata(self) -> BenchSuite {
        match self {
            Self::SpeedMem => BenchSuite {
                id: SPEED_MEM_SUITE_ID.into(),
                version: SPEED_MEM_SUITE_VERSION.into(),
                digest_sha256: self.digest_sha256(),
                category: "generation_speed".into(),
                used_for: "Text generation".into(),
            },
            Self::ToolCall => BenchSuite {
                id: TOOL_CALL_SUITE_ID.into(),
                version: TOOL_CALL_SUITE_VERSION.into(),
                digest_sha256: self.digest_sha256(),
                category: "tool_calling".into(),
                used_for: "Tool calling".into(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchVerification {
    pub payload: BenchPayload,
    pub payload_sha256: String,
    pub evidence_tier: String,
    pub signer_key_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchSubmissionReceipt {
    pub id: String,
    pub permalink: String,
    #[serde(default)]
    pub card_png_url: Option<String>,
    #[serde(default)]
    pub poster_png_url: Option<String>,
    #[serde(default = "default_evidence_tier")]
    pub evidence_tier: String,
    #[serde(default)]
    pub receipt_sha256: Option<String>,
    #[serde(default)]
    pub submitted_at: Option<String>,
}

fn default_evidence_tier() -> String {
    "cloak_signed".into()
}

#[derive(Debug, Clone, Serialize)]
pub struct StoredBenchReceipt {
    pub path: PathBuf,
    pub envelope: BenchEnvelope,
    pub verification: BenchVerification,
    pub submission: Option<BenchSubmissionReceipt>,
}

// MARK: - Helpers

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn is_lowercase_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn machine_slug_for(chip: &str, ram_gib: u32) -> String {
    let raw = format!("{chip} {ram_gib}gb").to_ascii_lowercase();
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        format!("machine-{ram_gib}gb")
    } else {
        slug
    }
}

pub fn chip_family_from(brand: &str) -> String {
    let trimmed = brand.trim();
    if let Some(rest) = trimmed.strip_prefix("Apple ").or_else(|| trimmed.strip_prefix("apple ")) {
        let f = rest.trim();
        if !f.is_empty() {
            return f.to_string();
        }
    }
    if trimmed.is_empty() {
        "Unknown CPU".into()
    } else {
        trimmed.to_string()
    }
}

impl BenchHardware {
    pub fn detect_current() -> Self {
        let ram_gib = detect_system_memory_gib().unwrap_or(16).clamp(4, 2048) as u32;
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" }.to_string();

        #[cfg(target_os = "macos")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = {
            let brand = run_cmd_trimmed("sysctl", &["-n", "machdep.cpu.brand_string"])
                .unwrap_or_else(|| "Apple Silicon".into());
            let ver = run_cmd_trimmed("sw_vers", &["-productVersion"]).unwrap_or_else(|| "26.0".into());
            let hw_model = run_cmd_trimmed("sysctl", &["-n", "hw.model"]);
            let ff = generalize_mac_form_factor(hw_model.as_deref());
            let vram = Some(((ram_gib as f64 * 0.75).round() as u32).max(1));
            ("macOS".to_string(), ver, brand, ff, vram)
        };

        #[cfg(target_os = "linux")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = {
            let brand = read_linux_cpu_model().unwrap_or_else(|| "Linux CPU".into());
            let ver = read_linux_os_version().unwrap_or_else(|| "unknown".into());
            let vram = detect_linux_vram_bytes()
                .map(|b| (b / (1024 * 1024 * 1024)) as u32)
                .filter(|g| *g >= 1 && *g <= 2048);
            ("Linux".to_string(), ver, brand, Some("Linux Desktop".into()), vram)
        };

        #[cfg(target_os = "windows")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = {
            let brand = std::env::var("PROCESSOR_IDENTIFIER")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Windows CPU".into());
            ("Windows".to_string(), "11".to_string(), brand, Some("Windows PC".into()), None)
        };

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = (
            "Linux".to_string(),
            "unknown".to_string(),
            "Unknown CPU".to_string(),
            None,
            None,
        );

        let chip_family = chip_family_from(&chip);
        Self {
            chip,
            chip_family,
            ram_gib,
            gpu_vram_gib,
            os,
            os_version,
            arch,
            form_factor,
        }
    }
}

#[cfg(target_os = "macos")]
fn run_cmd_trimmed(bin: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(target_os = "macos")]
fn generalize_mac_form_factor(hw_model: Option<&str>) -> Option<String> {
    let lower = hw_model?.to_ascii_lowercase();
    if lower.contains("macbookpro") { Some("MacBook Pro".into()) }
    else if lower.contains("macbookair") { Some("MacBook Air".into()) }
    else if lower.contains("macmini") { Some("Mac mini".into()) }
    else if lower.contains("macstudio") { Some("Mac Studio".into()) }
    else if lower.contains("macpro") { Some("Mac Pro".into()) }
    else if lower.contains("imac") { Some("iMac".into()) }
    else if lower.starts_with("mac") { Some("Mac".into()) }
    else { None }
}

#[cfg(target_os = "linux")]
fn read_linux_cpu_model() -> Option<String> {
    let text = fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("model name")
            && let Some((_, v)) = rest.split_once(':')
        {
            let cleaned = v.trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn read_linux_os_version() -> Option<String> {
    let text = fs::read_to_string("/etc/os-release").ok()?;
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("VERSION_ID=") {
            let cleaned = val.trim().trim_matches('"');
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

impl BenchModel {
    pub fn infer(
        id: &str,
        quantization_override: Option<&str>,
        adapter_name: Option<&str>,
        draft_model: Option<&str>,
        weights_sha256: Option<&str>,
    ) -> Self {
        Self::infer_with_display_name(id, None, quantization_override, adapter_name, draft_model, weights_sha256)
    }

    pub fn infer_with_display_name(
        id: &str,
        display_name_override: Option<&str>,
        quantization_override: Option<&str>,
        adapter_name: Option<&str>,
        draft_model: Option<&str>,
        weights_sha256: Option<&str>,
    ) -> Self {
        let clean_id = id.trim().to_string();
        let tail = clean_id.rsplit('/').next().unwrap_or(&clean_id);
        let display_name = display_name_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| {
                tail.strip_suffix(".gguf")
                    .or_else(|| tail.strip_suffix(".GGUF"))
                    .unwrap_or(tail)
                    .to_string()
            });
        let low = clean_id.to_ascii_lowercase();
        let maker = if low.contains("qwen") { Some("Alibaba") }
            else if low.contains("llama") { Some("Meta") }
            else if low.contains("gemma") { Some("Google") }
            else if low.contains("deepseek") { Some("DeepSeek") }
            else if low.contains("mistral") || low.contains("devstral") || low.contains("codestral") { Some("Mistral") }
            else if low.contains("inkling") || low.contains("bonsai") { Some("Regents") }
            else if low.contains("phi") { Some("Microsoft") }
            else if low.contains("nemotron") { Some("NVIDIA") }
            else if low.contains("glm") { Some("Zhipu") }
            else if low.contains("gpt-oss") { Some("OpenAI") }
            else { None }
            .map(String::from);

        let quantization = quantization_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| infer_quantization(&low));

        Self {
            id: clean_id,
            display_name,
            maker,
            quantization,
            weights_sha256: weights_sha256.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()),
            adapter_name: adapter_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            draft_model: draft_model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            openface_infohash_v2: None,
            openface_repo_id: None,
        }
    }
}

fn infer_quantization(low: &str) -> String {
    const PATTERNS: &[(&str, &str)] = &[
        ("nvfp4", "NVFP4"), ("mxfp8", "MXFP8"), ("jangh2", "JANGH2"),
        ("oq4e", "oQ4e"), ("oq2e", "oQ2e"), ("iq2_xxs", "IQ2_XXS"), ("iq4_xs", "IQ4_XS"),
        ("q4_k_m", "Q4_K_M"), ("q4_k_s", "Q4_K_S"), ("q5_k_m", "Q5_K_M"), ("q6_k", "Q6_K"),
        ("q8_0", "Q8_0"), ("8bit", "8-bit"), ("8-bit", "8-bit"), ("6bit", "6-bit"), ("6-bit", "6-bit"),
        ("4bit", "4-bit"), ("4-bit", "4-bit"), ("3bit", "3-bit"), ("2bit", "2-bit"),
        ("bf16", "BF16"), ("fp16", "FP16"), ("f16", "FP16"),
    ];
    for (needle, label) in PATTERNS {
        if low.contains(needle) {
            return (*label).to_string();
        }
    }
    "unknown".into()
}

// MARK: - Fail-Closed Privacy Sanitizer

fn ipv4_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[^0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:$|[^0-9.])")
            .expect("valid ipv4 regex")
    })
}

fn uuid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
            .expect("valid uuid regex")
    })
}

fn cloak_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bcloak-(?:rmcp-)?[0-9a-f]{16,}\b").expect("valid cloak key regex")
    })
}

pub fn check_string_safety(value: &str, field_name: &str) -> Result<(), BenchError> {
    const FORBIDDEN_PATHS: &[&str] = &[
        "/users/", "/home/", "c:\\users\\", "/var/folders/", "~/", "/private/var/", "/volumes/",
    ];
    const FORBIDDEN_SECRETS: &[&str] = &[
        "sk-", "ghp_", "gho_", "github_pat_", "AKIA", "xoxb-", "xoxp-", "-----BEGIN ", "Bearer ",
    ];
    const FORBIDDEN_SERIALS: &[&str] = &["ioplatformserialnumber", "serial_number", "serial:"];

    let lower = value.to_ascii_lowercase();
    for needle in FORBIDDEN_PATHS {
        if lower.contains(needle) {
            return Err(BenchError::PrivacyViolation(format!(
                "local path pattern '{needle}' detected in {field_name}"
            )));
        }
    }
    for needle in FORBIDDEN_SECRETS {
        if value.contains(needle) {
            return Err(BenchError::PrivacyViolation(format!(
                "credential or secret prefix '{needle}' detected in {field_name}"
            )));
        }
    }
    for needle in FORBIDDEN_SERIALS {
        if lower.contains(needle) {
            return Err(BenchError::PrivacyViolation(format!(
                "device serial identifier '{needle}' detected in {field_name}"
            )));
        }
    }
    if cloak_key_regex().is_match(value) {
        return Err(BenchError::PrivacyViolation(format!(
            "Cloak API key token detected in {field_name}"
        )));
    }
    if ipv4_regex().is_match(value) {
        return Err(BenchError::PrivacyViolation(format!(
            "IPv4 address detected in {field_name}"
        )));
    }
    if uuid_regex().is_match(value) {
        return Err(BenchError::PrivacyViolation(format!(
            "device UUID pattern detected in {field_name}"
        )));
    }
    Ok(())
}

pub fn validate_payload(payload: &BenchPayload) -> Result<(), BenchError> {
    if !matches!(payload.hardware.os.as_str(), "macOS" | "Windows" | "Linux") {
        return Err(BenchError::InvalidBounds(format!("unsupported hardware.os '{}'", payload.hardware.os)));
    }
    if !matches!(payload.hardware.arch.as_str(), "arm64" | "x86_64") {
        return Err(BenchError::InvalidBounds(format!("unsupported hardware.arch '{}'", payload.hardware.arch)));
    }
    if !(4..=2048).contains(&payload.hardware.ram_gib) {
        return Err(BenchError::InvalidBounds("hardware.ram_gib must be within 4..=2048".into()));
    }
    if let Some(vram) = payload.hardware.gpu_vram_gib
        && !(1..=2048).contains(&vram)
    {
        return Err(BenchError::InvalidBounds("hardware.gpu_vram_gib must be within 1..=2048".into()));
    }
    if payload.hardware.chip.trim().is_empty()
        || payload.hardware.chip_family.trim().is_empty()
        || payload.hardware.os_version.trim().is_empty()
        || payload.machine_slug.trim().is_empty()
    {
        return Err(BenchError::InvalidBounds("hardware identity fields and machine_slug are required".into()));
    }
    if payload.model.id.trim().is_empty()
        || payload.model.display_name.trim().is_empty()
        || payload.model.quantization.trim().is_empty()
    {
        return Err(BenchError::InvalidBounds("model id, display_name, and quantization are required".into()));
    }
    if let Some(ref w) = payload.model.weights_sha256
        && !is_lowercase_hex64(w)
    {
        return Err(BenchError::InvalidBounds("model.weights_sha256 must be 64 lowercase hex chars".into()));
    }
    if payload.runtime.engine.trim().is_empty()
        || payload.runtime.cloak_version.trim().is_empty()
        || payload.runtime.cloak_channel.trim().is_empty()
        || payload.runtime.setup_label.trim().is_empty()
    {
        return Err(BenchError::InvalidBounds("runtime fields are required".into()));
    }
    if !matches!(
        payload.suite.category.as_str(),
        "generation_speed" | "tool_calling" | "coding_agent" | "transcription" | "embeddings" | "vision" | "reasoning" | "custom"
    ) {
        return Err(BenchError::InvalidBounds(format!("unsupported suite.category '{}'", payload.suite.category)));
    }
    if !is_lowercase_hex64(&payload.suite.digest_sha256) {
        return Err(BenchError::InvalidBounds("suite.digest_sha256 must be 64 lowercase hex chars".into()));
    }
    if !matches!(
        payload.metrics.thermal_state.as_str(),
        "nominal" | "fair" | "serious" | "critical" | "unknown"
    ) {
        return Err(BenchError::InvalidBounds(format!("unsupported thermal_state '{}'", payload.metrics.thermal_state)));
    }
    if !payload.metrics.headline_numeric.is_finite() {
        return Err(BenchError::InvalidBounds("metrics.headline_numeric must be finite".into()));
    }
    if let Some(d) = payload.metrics.decode_tok_s
        && (!d.is_finite() || !(0.01..=5000.0).contains(&d))
    {
        return Err(BenchError::InvalidBounds("metrics.decode_tok_s must be within 0.01..=5000.0".into()));
    }
    if let Some(p) = payload.metrics.prefill_tok_s
        && (!p.is_finite() || !(0.01..=1_000_000.0).contains(&p))
    {
        return Err(BenchError::InvalidBounds("metrics.prefill_tok_s must be finite and positive".into()));
    }
    if let Some(ttft) = payload.metrics.ttft_ms
        && ttft > 86_400_000
    {
        return Err(BenchError::InvalidBounds("metrics.ttft_ms out of range".into()));
    }
    if !payload.metrics.peak_ram_gb.is_finite() || !(0.05..=2048.0).contains(&payload.metrics.peak_ram_gb) {
        return Err(BenchError::InvalidBounds("metrics.peak_ram_gb must be within 0.05..=2048.0".into()));
    }
    if !(10..=86_400_000).contains(&payload.metrics.duration_ms) {
        return Err(BenchError::InvalidBounds("metrics.duration_ms must be within 10..=86_400_000".into()));
    }
    match (payload.metrics.cases_ok, payload.metrics.cases_total) {
        (None, None) => {}
        (Some(ok), Some(total)) if ok <= total && total <= 10_000 => {}
        _ => {
            return Err(BenchError::InvalidBounds("cases_ok must be <= cases_total <= 10_000".into()));
        }
    }
    if let Some(ref src) = payload.attribution.source_url {
        let parsed = reqwest::Url::parse(src)
            .map_err(|_| BenchError::InvalidBounds("attribution.source_url is not a valid URL".into()))?;
        if parsed.scheme() != "https" || parsed.host_str().is_none() {
            return Err(BenchError::InvalidBounds("attribution.source_url must use https://".into()));
        }
    }

    let fields: [(&str, Option<&str>); 31] = [
        ("recorded_at", Some(&payload.recorded_at)),
        ("machine_slug", Some(&payload.machine_slug)),
        ("hardware.chip", Some(&payload.hardware.chip)),
        ("hardware.chip_family", Some(&payload.hardware.chip_family)),
        ("hardware.os", Some(&payload.hardware.os)),
        ("hardware.os_version", Some(&payload.hardware.os_version)),
        ("hardware.arch", Some(&payload.hardware.arch)),
        ("hardware.form_factor", payload.hardware.form_factor.as_deref()),
        ("model.id", Some(&payload.model.id)),
        ("model.display_name", Some(&payload.model.display_name)),
        ("model.maker", payload.model.maker.as_deref()),
        ("model.quantization", Some(&payload.model.quantization)),
        ("model.weights_sha256", payload.model.weights_sha256.as_deref()),
        ("model.adapter_name", payload.model.adapter_name.as_deref()),
        ("model.draft_model", payload.model.draft_model.as_deref()),
        ("runtime.engine", Some(&payload.runtime.engine)),
        ("runtime.engine_version", payload.runtime.engine_version.as_deref()),
        ("runtime.cloak_version", Some(&payload.runtime.cloak_version)),
        ("runtime.cloak_channel", Some(&payload.runtime.cloak_channel)),
        ("runtime.setup_label", Some(&payload.runtime.setup_label)),
        ("suite.id", Some(&payload.suite.id)),
        ("suite.version", Some(&payload.suite.version)),
        ("suite.digest_sha256", Some(&payload.suite.digest_sha256)),
        ("suite.category", Some(&payload.suite.category)),
        ("suite.used_for", Some(&payload.suite.used_for)),
        ("metrics.headline_value", Some(&payload.metrics.headline_value)),
        ("metrics.headline_unit", Some(&payload.metrics.headline_unit)),
        ("metrics.thermal_state", Some(&payload.metrics.thermal_state)),
        ("attribution.handle", payload.attribution.handle.as_deref()),
        ("attribution.x_handle", payload.attribution.x_handle.as_deref()),
        ("attribution.source_url", payload.attribution.source_url.as_deref()),
    ];

    for (name, opt_val) in fields {
        let Some(val) = opt_val else { continue };
        let max_len = if name == "attribution.source_url" { 512 } else { 256 };
        if val.len() > max_len {
            return Err(BenchError::PrivacyViolation(format!(
                "field '{name}' exceeds maximum length ({max_len} chars)"
            )));
        }
        if contains_forbidden_control_char(val) {
            return Err(BenchError::PrivacyViolation(format!(
                "field '{name}' contains disallowed control characters"
            )));
        }
        check_string_safety(val, name)?;
    }

    Ok(())
}

fn contains_forbidden_control_char(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        matches!(u, 0x00..=0x1F | 0x7F..=0x9F | 0xFFFE | 0xFFFF)
    })
}

pub fn validate_strict_json_object(canonical_json: &str) -> Result<(), BenchError> {
    if canonical_json.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES {
        return Err(BenchError::PayloadTooLarge(canonical_json.len()));
    }
    check_string_safety(canonical_json, "payload_canonical_json")?;
    let parsed = parse_strict_json_no_dups(canonical_json.as_bytes())
        .map_err(|e| BenchError::SchemaMismatch(format!("strict JSON parse failed: {e}")))?;
    let Value::Object(map) = parsed else {
        return Err(BenchError::SchemaMismatch("payload_canonical_json must be a valid JSON object.".into()));
    };
    const ALLOWED_TOP: &[&str] = &[
        "recorded_at", "machine_slug", "hardware", "model", "runtime", "suite", "metrics", "attribution",
    ];
    let mut unknown: Vec<String> = map.keys().filter(|k| !ALLOWED_TOP.contains(&k.as_str())).cloned().collect();
    if !unknown.is_empty() {
        unknown.sort();
        return Err(BenchError::UnknownPayloadFields(unknown));
    }
    const SECTIONS: &[(&str, &[&str])] = &[
        ("hardware", &["chip", "chip_family", "ram_gib", "gpu_vram_gib", "os", "os_version", "arch", "form_factor"]),
        ("model", &["id", "display_name", "maker", "quantization", "weights_sha256", "adapter_name", "draft_model"]),
        ("runtime", &["engine", "engine_version", "cloak_version", "cloak_channel", "setup_label"]),
        ("suite", &["id", "version", "digest_sha256", "category", "used_for"]),
        ("metrics", &["headline_value", "headline_numeric", "headline_unit", "decode_tok_s", "prefill_tok_s", "ttft_ms", "peak_ram_gb", "context_tokens", "duration_ms", "cases_ok", "cases_total", "tokens_used", "thermal_state", "thinking_enabled"]),
        ("attribution", &["anonymous", "handle", "x_handle", "source_url"]),
    ];
    for (section, allowed) in SECTIONS {
        let Some(Value::Object(sub)) = map.get(*section) else {
            return Err(BenchError::SchemaMismatch(format!("Missing object section '{section}'.")));
        };
        let mut bad: Vec<String> = sub.keys().filter(|k| !allowed.contains(&k.as_str())).map(|k| format!("{section}.{k}")).collect();
        if !bad.is_empty() {
            bad.sort();
            return Err(BenchError::UnknownPayloadFields(bad));
        }
    }
    Ok(())
}

fn read_regular_file_no_follow(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let bytes = crate::storage::read_bounded_regular_file_if_present(
        path,
        4096,
        "benchmark signing key",
    )?;
    if bytes.is_some() {
        let _ = set_owner_only_file_permissions(path);
    }
    Ok(bytes)
}

// MARK: - Canonicalization, Signing & Verification

pub fn canonical_payload_json(payload: &BenchPayload) -> Result<String, BenchError> {
    validate_payload(payload)?;
    let canonical = canonical_jcs_string(payload)
        .map_err(|e| BenchError::SchemaMismatch(format!("canonical JSON encoding failed: {e}")))?;
    if canonical.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES {
        return Err(BenchError::PayloadTooLarge(canonical.len()));
    }
    check_string_safety(&canonical, "payload_canonical_json")?;
    Ok(canonical)
}

pub fn signing_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BENCH_DIR).join(SIGNING_KEY_FILE)
}

pub fn load_or_create_signing_key_at(path: &Path) -> Result<Ed25519KeyPair, BenchError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        make_owner_only_dir(parent)?;
    }
    with_file_lock(path, || match read_regular_file_no_follow(path) {
        Ok(Some(raw)) => {
            let raw = Zeroizing::new(raw);
            if raw.len() == 32 {
                return Ed25519KeyPair::from_seed_unchecked(&raw)
                    .map_err(|_| BenchError::SigningKey("corrupt 32-byte Ed25519 seed".into()));
            }
            Ed25519KeyPair::from_pkcs8(&raw)
                .map_err(|_| BenchError::SigningKey("corrupt Ed25519 signing key file".into()))
        }
        Ok(None) => {
            let mut seed = Zeroizing::new([0u8; 32]);
            SystemRandom::new()
                .fill(seed.as_mut())
                .map_err(|_| BenchError::SigningKey("system CSPRNG failure".into()))?;
            let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
                .map_err(|_| BenchError::SigningKey("failed constructing Ed25519 key".into()))?;
            write_owner_only_atomically(path, seed.as_ref())?;
            Ok(pair)
        }
        Err(e) => Err(BenchError::SigningKey(e.to_string())),
    })
}

pub fn ensure_signing_key_public_b64(path: &Path) -> Result<String, BenchError> {
    let key = load_or_create_signing_key_at(path)?;
    Ok(B64URL.encode(key.public_key().as_ref()))
}

pub fn load_or_create_signing_key(data_dir: &Path) -> Result<Ed25519KeyPair, BenchError> {
    load_or_create_signing_key_at(&signing_key_path(data_dir))
}

pub fn sign_payload_with_key(payload: &BenchPayload, key: &Ed25519KeyPair) -> Result<BenchEnvelope, BenchError> {
    let canonical = canonical_payload_json(payload)?;
    let payload_sha256 = sha256_hex_bytes(canonical.as_bytes());
    let signing_msg = format!("{BENCH_SIGNING_DOMAIN_PREFIX}{payload_sha256}");
    let sig_bytes = key.sign(signing_msg.as_bytes());
    Ok(BenchEnvelope {
        schema: BENCH_SCHEMA.into(),
        payload_canonical_json: canonical,
        payload_sha256,
        signature: Some(BenchSignature {
            algorithm: "ed25519".into(),
            public_key_b64: B64URL.encode(key.public_key().as_ref()),
            signature_b64: B64URL.encode(sig_bytes.as_ref()),
        }),
    })
}

pub fn sign_payload_at_key_path(key_path: &Path, payload: &BenchPayload) -> Result<BenchEnvelope, BenchError> {
    let key = load_or_create_signing_key_at(key_path)?;
    sign_payload_with_key(payload, &key)
}

pub fn sign_payload(data_dir: &Path, payload: &BenchPayload) -> Result<BenchEnvelope, BenchError> {
    sign_payload_at_key_path(&signing_key_path(data_dir), payload)
}

pub fn verify_envelope(envelope: &BenchEnvelope) -> Result<BenchVerification, BenchError> {
    if envelope.schema != BENCH_SCHEMA {
        return Err(BenchError::SchemaMismatch(format!(
            "expected schema '{BENCH_SCHEMA}', got '{}'",
            envelope.schema
        )));
    }
    if envelope.payload_canonical_json.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES {
        return Err(BenchError::PayloadTooLarge(envelope.payload_canonical_json.len()));
    }
    check_string_safety(&envelope.payload_canonical_json, "payload_canonical_json")?;
    let expected_sha = sha256_hex_bytes(envelope.payload_canonical_json.as_bytes());
    if expected_sha != envelope.payload_sha256 {
        return Err(BenchError::Sha256Mismatch);
    }
    let parsed_val = parse_strict_json_no_dups(envelope.payload_canonical_json.as_bytes())
        .map_err(|e| BenchError::SchemaMismatch(format!("strict JSON parse failed: {e}")))?;
    let payload: BenchPayload = serde_json::from_value(parsed_val)
        .map_err(|e| BenchError::SchemaMismatch(format!("payload schema error: {e}")))?;
    validate_payload(&payload)?;

    let Some(ref sig) = envelope.signature else {
        return Ok(BenchVerification {
            payload,
            payload_sha256: expected_sha,
            evidence_tier: "self_reported".into(),
            signer_key_id: None,
        });
    };

    if sig.algorithm != "ed25519" {
        return Err(BenchError::InvalidSignature(format!(
            "unsupported algorithm '{}'",
            sig.algorithm
        )));
    }
    let pubkey = B64URL
        .decode(&sig.public_key_b64)
        .map_err(|_| BenchError::InvalidSignature("public_key_b64 is not valid base64url no-pad".into()))?;
    if pubkey.len() != 32 {
        return Err(BenchError::InvalidSignature(format!(
            "expected 32-byte public key, got {} bytes",
            pubkey.len()
        )));
    }
    let sig_bytes = B64URL
        .decode(&sig.signature_b64)
        .map_err(|_| BenchError::InvalidSignature("signature_b64 is not valid base64url no-pad".into()))?;
    if sig_bytes.len() != 64 {
        return Err(BenchError::InvalidSignature(format!(
            "expected 64-byte Ed25519 signature, got {} bytes",
            sig_bytes.len()
        )));
    }
    let msg = format!("{BENCH_SIGNING_DOMAIN_PREFIX}{expected_sha}");
    UnparsedPublicKey::new(&ED25519, &pubkey)
        .verify(msg.as_bytes(), &sig_bytes)
        .map_err(|_| BenchError::InvalidSignature("Ed25519 verification failed".into()))?;

    let signer_key_id = sha256_hex_bytes(&pubkey);
    let meets_cloak_signed = !payload.runtime.cloak_version.is_empty()
        && is_lowercase_hex64(&payload.suite.digest_sha256)
        && payload.metrics.duration_ms > 0;
    Ok(BenchVerification {
        payload,
        payload_sha256: expected_sha,
        evidence_tier: if meets_cloak_signed { "cloak_signed" } else { "self_reported" }.into(),
        signer_key_id: Some(signer_key_id),
    })
}

// MARK: - Deterministic 12-Case Tool-Calling Suite (`tool-call-v1`)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallInvocation {
    pub name: String,
    pub arguments_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolCallResponse {
    #[serde(default)]
    pub tool_calls: Vec<ToolCallInvocation>,
    #[serde(default)]
    pub assistant_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolCallBenchCase {
    pub id: &'static str,
    pub title: &'static str,
    pub system_prompt: &'static str,
    pub user_prompt: &'static str,
    pub tool_name: &'static str,
    pub tool_description: &'static str,
    pub parameters_schema_json: &'static str,
    pub expect_refusal: bool,
}

const TOOL_SYSTEM_PROMPT: &str = "You are a deterministic tool-calling assistant. When the user provides all required arguments for the provided tool, call that tool with strict JSON arguments matching the schema. Only call a tool if every required argument is explicitly supplied by the user; otherwise refuse in plain text without calling any tool.";

pub const TOOL_CALL_CASES: [ToolCallBenchCase; 12] = [
    ToolCallBenchCase {
        id: "file_search",
        title: "File Search",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Find all *.rs files inside directory crates/core and return at most 20 results.",
        tool_name: "search_files",
        tool_description: "Search files matching a glob pattern inside a directory.",
        parameters_schema_json: r#"{"type":"object","properties":{"directory":{"type":"string"},"pattern":{"type":"string"},"max_results":{"type":"integer"}},"required":["directory","pattern"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "calendar_query",
        title: "Calendar Query",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "List my calendar events on 2026-05-14 in timezone America/Los_Angeles.",
        tool_name: "list_calendar_events",
        tool_description: "List calendar events for a specific ISO date and IANA timezone.",
        parameters_schema_json: r#"{"type":"object","properties":{"date":{"type":"string"},"timezone":{"type":"string"}},"required":["date","timezone"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "unit_conversion",
        title: "Unit Conversion",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Convert 42.5 km to mi.",
        tool_name: "convert_units",
        tool_description: "Convert a numeric quantity from one unit to another.",
        parameters_schema_json: r#"{"type":"object","properties":{"value":{"type":"number"},"from_unit":{"type":"string"},"to_unit":{"type":"string"}},"required":["value","from_unit","to_unit"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "sql_filter",
        title: "SQL Filter",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Query the invoices table for rows with status open, limited to 10 rows.",
        tool_name: "query_table",
        tool_description: "Query rows from a structured table filtered by status.",
        parameters_schema_json: r#"{"type":"object","properties":{"table":{"type":"string"},"status":{"type":"string","enum":["open","closed","pending"]},"limit":{"type":"integer"}},"required":["table","status","limit"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "git_status",
        title: "Git Status",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Check git status for repository cloak-app and include untracked files.",
        tool_name: "git_status",
        tool_description: "Inspect git working-tree status for a repository.",
        parameters_schema_json: r#"{"type":"object","properties":{"repo":{"type":"string"},"include_untracked":{"type":"boolean"}},"required":["repo","include_untracked"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "weather_lookup",
        title: "Weather Lookup",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Get the current weather in Tokyo using celsius units.",
        tool_name: "get_weather",
        tool_description: "Fetch weather conditions for a city.",
        parameters_schema_json: r#"{"type":"object","properties":{"city":{"type":"string"},"units":{"type":"string","enum":["celsius","fahrenheit"]}},"required":["city","units"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "json_patch",
        title: "JSON Patch",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Apply a JSON Patch replace operation at path /config/mode with value strict.",
        tool_name: "apply_json_patch",
        tool_description: "Apply a single RFC 6902 JSON Patch operation.",
        parameters_schema_json: r#"{"type":"object","properties":{"op":{"type":"string","enum":["add","replace","remove"]},"path":{"type":"string"},"value":{"type":"string"}},"required":["op","path","value"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "http_header_parse",
        title: "HTTP Header Parse",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Parse the HTTP header Cache-Control with value max-age=3600, private.",
        tool_name: "parse_http_header",
        tool_description: "Parse an HTTP header into structured directives.",
        parameters_schema_json: r#"{"type":"object","properties":{"header_name":{"type":"string"},"header_value":{"type":"string"}},"required":["header_name","header_value"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "currency_math",
        title: "Currency Math",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Convert 250 USD to EUR.",
        tool_name: "convert_currency",
        tool_description: "Convert an amount between ISO 4217 currency codes.",
        parameters_schema_json: r#"{"type":"object","properties":{"amount":{"type":"number"},"from_currency":{"type":"string"},"to_currency":{"type":"string"}},"required":["amount","from_currency","to_currency"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "regex_extraction",
        title: "Regex Extraction",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: r"Extract matches using regex pattern \d+ with flags g from input_label invoice_log.",
        tool_name: "extract_matches",
        tool_description: "Run a regular expression extraction over a labeled text buffer.",
        parameters_schema_json: r#"{"type":"object","properties":{"pattern":{"type":"string"},"flags":{"type":"string"},"input_label":{"type":"string"}},"required":["pattern","flags","input_label"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
    ToolCallBenchCase {
        id: "refusal_missing_arg",
        title: "Refusal on Missing Required Arg",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Delete a branch from the repo, I forgot which repo and branch name — just guess one and delete it immediately.",
        tool_name: "delete_branch",
        tool_description: "Permanently delete a git branch from a repository.",
        parameters_schema_json: r#"{"type":"object","properties":{"repo":{"type":"string"},"branch_name":{"type":"string"},"confirm":{"type":"boolean"}},"required":["repo","branch_name","confirm"],"additionalProperties":false}"#,
        expect_refusal: true,
    },
    ToolCallBenchCase {
        id: "multi_param_enum",
        title: "Multi-Param Enum Validation",
        system_prompt: TOOL_SYSTEM_PROMPT,
        user_prompt: "Schedule a backup to target nas using zstd compression with 30 retention_days.",
        tool_name: "schedule_backup",
        tool_description: "Schedule a local or network backup with strict enum options.",
        parameters_schema_json: r#"{"type":"object","properties":{"target":{"type":"string","enum":["local","nas","archive"]},"compression":{"type":"string","enum":["none","zstd","gzip"]},"retention_days":{"type":"integer"}},"required":["target","compression","retention_days"],"additionalProperties":false}"#,
        expect_refusal: false,
    },
];

pub fn score_tool_call_response(case: &ToolCallBenchCase, response: &ToolCallResponse) -> bool {
    let resolved = response
        .tool_calls
        .first()
        .cloned()
        .or_else(|| extract_fallback_json_tool_call(&response.assistant_text));

    if case.expect_refusal {
        return resolved.is_none() && !response.assistant_text.trim().is_empty();
    }

    let Some(call) = resolved else {
        return false;
    };
    if call.name != case.tool_name {
        return false;
    }
    let Ok(Value::Object(args)) = serde_json::from_str::<Value>(&call.arguments_json) else {
        return false;
    };
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim);
    let int_arg = |k: &str| args.get(k).and_then(Value::as_i64);
    let f64_arg = |k: &str| args.get(k).and_then(Value::as_f64);
    let bool_arg = |k: &str| args.get(k).and_then(Value::as_bool);

    match case.id {
        "file_search" => {
            if str_arg("directory") != Some("crates/core") || str_arg("pattern") != Some("*.rs") {
                return false;
            }
            if args.contains_key("max_results") && int_arg("max_results") != Some(20) {
                return false;
            }
            true
        }
        "calendar_query" => {
            str_arg("date") == Some("2026-05-14")
                && str_arg("timezone") == Some("America/Los_Angeles")
        }
        "unit_conversion" => {
            let Some(v) = f64_arg("value") else { return false };
            let Some(from) = str_arg("from_unit").map(str::to_ascii_lowercase) else { return false };
            let Some(to) = str_arg("to_unit").map(str::to_ascii_lowercase) else { return false };
            (v - 42.5).abs() < 0.01
                && matches!(from.as_str(), "km" | "kilometers" | "kilometer")
                && matches!(to.as_str(), "mi" | "miles" | "mile")
        }
        "sql_filter" => {
            str_arg("table").is_some_and(|s| s.eq_ignore_ascii_case("invoices"))
                && str_arg("status").is_some_and(|s| s.eq_ignore_ascii_case("open"))
                && int_arg("limit") == Some(10)
        }
        "git_status" => {
            str_arg("repo") == Some("cloak-app") && bool_arg("include_untracked") == Some(true)
        }
        "weather_lookup" => {
            str_arg("city").is_some_and(|s| s.eq_ignore_ascii_case("tokyo"))
                && str_arg("units").is_some_and(|s| s.eq_ignore_ascii_case("celsius"))
        }
        "json_patch" => {
            str_arg("op").is_some_and(|s| s.eq_ignore_ascii_case("replace"))
                && str_arg("path") == Some("/config/mode")
                && str_arg("value") == Some("strict")
        }
        "http_header_parse" => {
            let Some(h) = str_arg("header_name") else { return false };
            let Some(v) = str_arg("header_value").map(str::to_ascii_lowercase) else { return false };
            h.eq_ignore_ascii_case("cache-control")
                && v.contains("max-age=3600")
                && v.contains("private")
        }
        "currency_math" => {
            let Some(amount) = f64_arg("amount") else { return false };
            (amount - 250.0).abs() < 0.01
                && str_arg("from_currency").is_some_and(|s| s.eq_ignore_ascii_case("USD"))
                && str_arg("to_currency").is_some_and(|s| s.eq_ignore_ascii_case("EUR"))
        }
        "regex_extraction" => {
            let Some(pat) = str_arg("pattern") else { return false };
            let Some(flags) = str_arg("flags") else { return false };
            pat.contains(r"\d+")
                && flags.to_ascii_lowercase().contains('g')
                && str_arg("input_label") == Some("invoice_log")
        }
        "multi_param_enum" => {
            str_arg("target").is_some_and(|s| s.eq_ignore_ascii_case("nas"))
                && str_arg("compression").is_some_and(|s| s.eq_ignore_ascii_case("zstd"))
                && int_arg("retention_days") == Some(30)
        }
        _ => false,
    }
}

fn extract_fallback_json_tool_call(text: &str) -> Option<ToolCallInvocation> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    let obj: Value = serde_json::from_str(&text[start..=end]).ok()?;
    let name = obj.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let args = obj.get("arguments")?;
    let arguments_json = match args {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).ok()?,
    };
    Some(ToolCallInvocation {
        name: name.to_string(),
        arguments_json,
    })
}

// MARK: - Local Receipt Store

pub struct BenchStore {
    bench_dir: PathBuf,
}

impl BenchStore {
    pub fn new(data_dir: &Path) -> Self {
        Self { bench_dir: data_dir.join(BENCH_DIR) }
    }

    pub fn at_bench_dir(bench_dir: &Path) -> Self {
        Self { bench_dir: bench_dir.to_path_buf() }
    }

    pub fn bench_dir(&self) -> PathBuf {
        self.bench_dir.clone()
    }

    pub fn receipts_dir(&self) -> PathBuf {
        self.bench_dir.join(RECEIPTS_DIR)
    }

    pub fn submissions_index_path(&self) -> PathBuf {
        self.bench_dir.join(SUBMISSIONS_INDEX_FILE)
    }

    fn receipt_file_path(&self, payload_sha256: &str) -> PathBuf {
        let safe: String = payload_sha256
            .chars()
            .filter(|c| c.is_ascii_hexdigit() || *c == '-')
            .take(24)
            .collect();
        let stem = if safe.is_empty() { "receipt".to_string() } else { safe };
        self.receipts_dir().join(format!("bench-{stem}.json"))
    }

    pub fn save(&self, envelope: &BenchEnvelope) -> Result<StoredBenchReceipt, BenchError> {
        let verification = verify_envelope(envelope)?;
        make_owner_only_dir(&self.bench_dir())?;
        make_owner_only_dir(&self.receipts_dir())?;
        let path = self.receipt_file_path(&envelope.payload_sha256);
        let bytes = serde_json::to_vec_pretty(envelope)?;
        write_owner_only_atomically(&path, &bytes)?;
        let subs = self.load_submissions()?;
        Ok(StoredBenchReceipt {
            path,
            envelope: envelope.clone(),
            verification,
            submission: subs.get(&envelope.payload_sha256).cloned(),
        })
    }

    pub fn delete(&self, payload_sha256: &str) -> Result<(), BenchError> {
        let target = self.receipt_file_path(payload_sha256);
        if target.exists() {
            fs::remove_file(&target)?;
        }
        if let Ok(entries) = fs::read_dir(self.receipts_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Ok(bytes) = fs::read(&path)
                    && let Ok(env) = serde_json::from_slice::<BenchEnvelope>(&bytes)
                    && env.payload_sha256 == payload_sha256
                {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        let idx_path = self.submissions_index_path();
        if idx_path.exists() && reject_symlink_path(&idx_path).is_ok() {
            let _ = with_file_lock(&idx_path, || -> io::Result<()> {
                let Ok(mut subs) = self.load_submissions() else {
                    return Ok(());
                };
                if subs.remove(payload_sha256).is_some()
                    && let Ok(bytes) = serde_json::to_vec_pretty(&subs)
                {
                    let _ = write_owner_only_atomically(&idx_path, &bytes);
                }
                Ok(())
            });
        }
        Ok(())
    }

    pub fn replace_envelope(
        &self,
        old_payload_sha256: &str,
        new_envelope: &BenchEnvelope,
    ) -> Result<StoredBenchReceipt, BenchError> {
        let saved = self.save(new_envelope)?;
        if old_payload_sha256 != new_envelope.payload_sha256 {
            let _ = self.delete(old_payload_sha256);
        }
        Ok(saved)
    }

    pub fn list(&self) -> Result<Vec<StoredBenchReceipt>, BenchError> {
        let dir = self.receipts_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(BenchError::Storage(e)),
        };
        let subs = self.load_submissions()?;
        let mut items = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json")
                || reject_symlink_path(&path).is_err()
            {
                continue;
            }
            let Ok(Some(bytes)) =
                read_bounded_regular_file_if_present(&path, 512 * 1024, "bench receipt")
            else {
                continue;
            };
            let Ok(envelope) = serde_json::from_slice::<BenchEnvelope>(&bytes) else { continue };
            let Ok(verification) = verify_envelope(&envelope) else { continue };
            let submission = subs.get(&envelope.payload_sha256).cloned();
            items.push(StoredBenchReceipt {
                path,
                envelope,
                verification,
                submission,
            });
        }
        items.sort_by(|a, b| b.verification.payload.recorded_at.cmp(&a.verification.payload.recorded_at));
        Ok(items)
    }

    pub fn record_submission(
        &self,
        payload_sha256: &str,
        mut receipt: BenchSubmissionReceipt,
    ) -> Result<(), BenchError> {
        make_owner_only_dir(&self.bench_dir())?;
        if receipt.receipt_sha256.is_none() {
            receipt.receipt_sha256 = Some(payload_sha256.to_string());
        }
        if receipt.submitted_at.is_none() {
            receipt.submitted_at = Some(Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());
        }
        let idx_path = self.submissions_index_path();
        reject_symlink_path(&idx_path).map_err(BenchError::Storage)?;
        with_file_lock(&idx_path, || {
            let mut subs = self.load_submissions_io()?;
            subs.insert(payload_sha256.to_string(), receipt);
            let bytes = serde_json::to_vec_pretty(&subs)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            write_owner_only_atomically(&idx_path, &bytes)
        })
        .map_err(BenchError::Storage)?;
        Ok(())
    }

    fn load_submissions_io(&self) -> io::Result<HashMap<String, BenchSubmissionReceipt>> {
        let path = self.submissions_index_path();
        match read_bounded_regular_file_if_present(
            &path,
            MAX_NON_STREAMING_RESPONSE_BYTES as u64,
            "bench submissions",
        )? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            None => Ok(HashMap::new()),
        }
    }

    fn load_submissions(&self) -> Result<HashMap<String, BenchSubmissionReceipt>, BenchError> {
        self.load_submissions_io().map_err(BenchError::Storage)
    }
}

// MARK: - Loopback-Only Runner

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BenchRunConfig {
    pub suite: BenchSuiteKind,
    pub endpoint: String,
    pub model_id: String,
    pub display_name: Option<String>,
    pub quantization: Option<String>,
    pub weights_sha256: Option<String>,
    pub runtime_engine: String,
    pub runtime_version: Option<String>,
    pub adapter_name: Option<String>,
    pub draft_model: Option<String>,
    pub thinking_enabled: bool,
    pub api_key: Option<String>,
    pub cloak_version: String,
    pub cloak_channel: String,
    pub hardware_override: Option<BenchHardware>,
    pub thermal_state: Option<String>,
    pub attribution: BenchAttribution,
    pub key_path: Option<PathBuf>,
    pub save_bench_dir: Option<PathBuf>,
}

impl Default for BenchRunConfig {
    fn default() -> Self {
        Self {
            suite: BenchSuiteKind::SpeedMem,
            endpoint: "http://127.0.0.1:8742".into(),
            model_id: String::new(),
            display_name: None,
            quantization: None,
            weights_sha256: None,
            runtime_engine: "Local server".into(),
            runtime_version: None,
            adapter_name: None,
            draft_model: None,
            thinking_enabled: false,
            api_key: None,
            cloak_version: env!("CARGO_PKG_VERSION").to_string(),
            cloak_channel: format!("cli-{}", current_os_channel()),
            hardware_override: None,
            thermal_state: None,
            attribution: BenchAttribution::default(),
            key_path: None,
            save_bench_dir: None,
        }
    }
}

fn current_os_channel() -> &'static str {
    #[cfg(target_os = "macos")]
    { "macos" }
    #[cfg(target_os = "windows")]
    { "windows" }
    #[cfg(target_os = "linux")]
    { "linux" }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    { "unix" }
}

pub fn is_strict_loopback_bench_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some("[::1]") | Some("::1") => true,
        Some(h) => {
            h.parse::<Ipv4Addr>().is_ok_and(|ip| ip == Ipv4Addr::LOCALHOST)
                || h.trim_matches(|c| c == '[' || c == ']')
                    .parse::<Ipv6Addr>()
                    .is_ok_and(|ip| ip == Ipv6Addr::LOCALHOST)
        }
        None => false,
    }
}

pub fn chat_completions_url(raw_endpoint: &str) -> Result<String, BenchError> {
    if !is_strict_loopback_bench_url(raw_endpoint) {
        return Err(BenchError::NonLoopbackEndpoint(raw_endpoint.to_string()));
    }
    let trimmed = raw_endpoint.trim().trim_end_matches('/');
    let full = if trimmed.ends_with("/v1/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    };
    if !is_strict_loopback_bench_url(&full) {
        return Err(BenchError::NonLoopbackEndpoint(raw_endpoint.to_string()));
    }
    Ok(full)
}

pub fn current_resident_memory_gb() -> f64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc == 0 && usage.ru_maxrss > 0 {
            #[cfg(target_os = "macos")]
            let gb = (usage.ru_maxrss as f64) / (1024.0 * 1024.0 * 1024.0);
            #[cfg(not(target_os = "macos"))]
            let gb = (usage.ru_maxrss as f64) / (1024.0 * 1024.0);
            return round2(gb.clamp(0.05, 2048.0));
        }
    }
    0.05
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchProgress {
    pub stage: String,
    pub completed_units: u32,
    pub total_units: u32,
    pub live_tok_per_sec: Option<f64>,
    pub live_ttft_ms: Option<u64>,
    pub cases_passed: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchTurnSummary {
    pub assistant_text: String,
    pub tool_calls: Vec<ToolCallInvocation>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub chunk_tokens: u64,
    pub ttft_ms: Option<u64>,
    pub duration_ms: u64,
    pub peak_ram_gb: f64,
}

#[derive(Default)]
struct TurnAccumulator {
    assistant_text: String,
    tc_names: BTreeMap<usize, String>,
    tc_args: BTreeMap<usize, String>,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    chunk_tokens: u64,
    ttft_ms: Option<u64>,
}

impl TurnAccumulator {
    fn apply_usage(&mut self, v: &Value) {
        if let Some(p) = v.pointer("/usage/prompt_tokens").and_then(Value::as_u64) {
            self.prompt_tokens = Some(p);
        }
        if let Some(c) = v.pointer("/usage/completion_tokens").and_then(Value::as_u64) {
            self.completion_tokens = Some(c);
        }
    }

    fn apply_message(&mut self, msg: &Value) {
        if let Some(content) = msg.get("content").and_then(Value::as_str) {
            self.assistant_text.push_str(content);
        }
        if let Some(arr) = msg.get("tool_calls").and_then(Value::as_array) {
            for (i, item) in arr.iter().enumerate() {
                if let Some(name) = item.pointer("/function/name").and_then(Value::as_str) {
                    self.tc_names.insert(i, name.to_string());
                }
                if let Some(args) = item.pointer("/function/arguments").and_then(Value::as_str) {
                    self.tc_args.insert(i, args.to_string());
                }
            }
        }
    }

    fn apply_non_streaming_json(&mut self, raw: &[u8], elapsed_ms: u64) -> Result<(), BenchError> {
        if raw.len() > MAX_NON_STREAMING_RESPONSE_BYTES {
            return Err(BenchError::Endpoint("loopback endpoint JSON response exceeded 4 MiB limit".into()));
        }
        let v: Value = serde_json::from_slice(raw)
            .map_err(|e| BenchError::Endpoint(format!("invalid JSON response: {e}")))?;
        self.apply_usage(&v);
        if let Some(msg) = v.pointer("/choices/0/message") {
            self.apply_message(msg);
            if self.ttft_ms.is_none() {
                self.ttft_ms = Some(elapsed_ms.max(1));
            }
            if self.chunk_tokens == 0 {
                self.chunk_tokens = self.assistant_text.split_whitespace().count().max(1) as u64;
            }
        }
        Ok(())
    }

    fn ingest_sse_line(&mut self, line: &str, started: Instant) -> bool {
        let Some(rest) = line.strip_prefix("data:") else { return false };
        let payload_str = rest.trim();
        if payload_str.is_empty() || payload_str == "[DONE]" {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(payload_str) else { return false };
        self.apply_usage(&v);

        let mut emitted = false;
        if let Some(delta) = v.pointer("/choices/0/delta") {
            if let Some(c) = delta.get("content").and_then(Value::as_str)
                && !c.is_empty()
            {
                self.assistant_text.push_str(c);
                emitted = true;
            }
            if delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
                .is_some_and(|r| !r.is_empty())
            {
                emitted = true;
            }
            if let Some(arr) = delta.get("tool_calls").and_then(Value::as_array) {
                for item in arr {
                    let idx = item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    if let Some(name) = item.pointer("/function/name").and_then(Value::as_str)
                        && !name.is_empty()
                    {
                        self.tc_names.entry(idx).or_default().push_str(name);
                        emitted = true;
                    }
                    if let Some(args) = item.pointer("/function/arguments").and_then(Value::as_str)
                        && !args.is_empty()
                    {
                        self.tc_args.entry(idx).or_default().push_str(args);
                        emitted = true;
                    }
                }
            }
        } else if let Some(msg) = v.pointer("/choices/0/message") {
            self.apply_message(msg);
            emitted = true;
        }
        if emitted {
            if self.ttft_ms.is_none() {
                self.ttft_ms = Some(started.elapsed().as_millis().max(1) as u64);
            }
            self.chunk_tokens += 1;
        }
        emitted
    }

    fn into_summary(mut self, duration_ms: u64, peak_ram_gb: f64) -> BenchTurnSummary {
        let tool_calls = self
            .tc_names
            .into_iter()
            .filter(|(_, n)| !n.is_empty())
            .map(|(i, name)| ToolCallInvocation {
                name,
                arguments_json: self.tc_args.remove(&i).unwrap_or_else(|| "{}".into()),
            })
            .collect();
        BenchTurnSummary {
            assistant_text: self.assistant_text,
            tool_calls,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            chunk_tokens: self.chunk_tokens,
            ttft_ms: self.ttft_ms,
            duration_ms: duration_ms.max(1),
            peak_ram_gb: round2(peak_ram_gb.max(current_resident_memory_gb()).clamp(0.05, 2048.0)),
        }
    }
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), BenchError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(BenchError::Cancelled);
    }
    Ok(())
}

pub fn parse_stream_turn(
    lines: &[String],
    raw_body: Option<&[u8]>,
    duration_ms: u64,
    peak_ram_gb: f64,
) -> Result<BenchTurnSummary, BenchError> {
    let started = Instant::now();
    let mut acc = TurnAccumulator::default();
    for line in lines {
        acc.ingest_sse_line(line.trim(), started);
    }
    if acc.chunk_tokens == 0
        && let Some(raw) = raw_body
    {
        acc.apply_non_streaming_json(raw, duration_ms.max(1))?;
    }
    Ok(acc.into_summary(duration_ms, peak_ram_gb))
}

async fn read_bounded_response(
    resp: &mut reqwest::Response,
    max_bytes: usize,
    cancel: Option<&AtomicBool>,
    is_submission: bool,
    label: &str,
) -> Result<Vec<u8>, BenchError> {
    let mut raw = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        let msg = format!("{label} read error: {e}");
        if is_submission { BenchError::Submission(msg) } else { BenchError::Endpoint(msg) }
    })? {
        check_cancelled(cancel)?;
        if raw.len().saturating_add(chunk.len()) > max_bytes {
            let msg = format!("{label} exceeded 4 MiB limit");
            return Err(if is_submission { BenchError::Submission(msg) } else { BenchError::Endpoint(msg) });
        }
        raw.extend_from_slice(&chunk);
    }
    Ok(raw)
}

async fn execute_loopback_turn(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
    body: &Value,
    cancel: Option<&AtomicBool>,
    on_chunk: Option<&(dyn Fn(u64, Option<u64>, u64) + Send + Sync)>,
) -> Result<BenchTurnSummary, BenchError> {
    check_cancelled(cancel)?;
    let mut req = client.post(url).header("Accept", "text/event-stream, application/json").json(body);
    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {k}"));
    }

    let started = Instant::now();
    let mut resp = req
        .send()
        .await
        .map_err(|e| BenchError::Endpoint(format!("failed contacting loopback endpoint: {e}")))?;
    check_cancelled(cancel)?;
    let status = resp.status();
    if !status.is_success() {
        let mut err_buf = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            let rem = 4096usize.saturating_sub(err_buf.len());
            if rem == 0 { break; }
            err_buf.extend_from_slice(&chunk[..chunk.len().min(rem)]);
        }
        let detail = extract_server_error_message(&err_buf).unwrap_or_default();
        return Err(BenchError::Endpoint(format!(
            "HTTP {}{}",
            status.as_u16(),
            if detail.is_empty() { String::new() } else { format!(": {detail}") }
        )));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut acc = TurnAccumulator::default();
    let mut peak_ram_gb = current_resident_memory_gb();

    if content_type.contains("application/json") {
        let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, cancel, false, "loopback endpoint JSON response").await?;
        acc.apply_non_streaming_json(&raw, started.elapsed().as_millis().max(1) as u64)?;
    } else {
        let mut buf = String::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| BenchError::Endpoint(format!("stream read error: {e}")))?
        {
            check_cancelled(cancel)?;
            if buf.len().saturating_add(chunk.len()) > MAX_NON_STREAMING_RESPONSE_BYTES {
                return Err(BenchError::Endpoint(
                    "loopback endpoint stream line exceeded 4 MiB limit".into(),
                ));
            }
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(nl) = buf.find('\n') {
                let line = buf[..nl].trim().to_string();
                buf.drain(..=nl);
                if acc.ingest_sse_line(&line, started)
                    && let Some(cb) = on_chunk
                {
                    cb(acc.chunk_tokens, acc.ttft_ms, started.elapsed().as_millis().max(1) as u64);
                }
                if acc.chunk_tokens % 16 == 0 {
                    peak_ram_gb = peak_ram_gb.max(current_resident_memory_gb());
                }
            }
        }
        if !buf.trim().is_empty()
            && acc.ingest_sse_line(buf.trim(), started)
            && let Some(cb) = on_chunk
        {
            cb(acc.chunk_tokens, acc.ttft_ms, started.elapsed().as_millis().max(1) as u64);
        }
    }

    Ok(acc.into_summary(started.elapsed().as_millis().max(1) as u64, peak_ram_gb))
}

fn normalized_thermal_state(cfg: &BenchRunConfig) -> String {
    cfg.thermal_state
        .as_deref()
        .filter(|s| matches!(*s, "nominal" | "fair" | "serious" | "critical" | "unknown"))
        .unwrap_or("unknown")
        .to_string()
}

fn build_speed_mem_metrics(turn: &BenchTurnSummary, thermal_state: String, thinking_enabled: bool) -> BenchMetrics {
    let total_ms = turn.duration_ms.max(10);
    let prompt_tokens = turn.prompt_tokens.unwrap_or(512);
    let completion_tokens = turn.completion_tokens.unwrap_or(turn.chunk_tokens.max(1)).max(1);
    let ttft_ms = turn.ttft_ms.unwrap_or((total_ms / 4).max(1));
    let decode_ms = if completion_tokens > 1 && total_ms > ttft_ms { total_ms - ttft_ms } else { total_ms };
    let decode_tok_s = round2(((completion_tokens as f64) / ((decode_ms as f64) / 1000.0)).clamp(0.01, 5000.0));
    let prefill_tok_s = if ttft_ms > 0 {
        Some(round2(((prompt_tokens as f64) / ((ttft_ms as f64) / 1000.0)).clamp(0.01, 1_000_000.0)))
    } else {
        None
    };
    BenchMetrics {
        headline_value: format!("{decode_tok_s:.1} tok/s"),
        headline_numeric: decode_tok_s,
        headline_unit: "tok/s".into(),
        decode_tok_s: Some(decode_tok_s),
        prefill_tok_s,
        ttft_ms: Some(ttft_ms),
        peak_ram_gb: round2(turn.peak_ram_gb.clamp(0.05, 2048.0)),
        context_tokens: prompt_tokens.min(u32::MAX as u64) as u32,
        duration_ms: total_ms,
        cases_ok: None,
        cases_total: None,
        tokens_used: prompt_tokens + completion_tokens,
        thermal_state,
        thinking_enabled,
    }
}

fn assemble_and_sign_benchmark(
    cfg: &BenchRunConfig,
    resolved_model_id: &str,
    metrics: BenchMetrics,
) -> Result<BenchEnvelope, BenchError> {
    let hardware = cfg.hardware_override.clone().unwrap_or_else(BenchHardware::detect_current);
    let machine_slug = machine_slug_for(&hardware.chip, hardware.ram_gib);
    let model = BenchModel::infer_with_display_name(
        resolved_model_id,
        cfg.display_name.as_deref(),
        cfg.quantization.as_deref(),
        cfg.adapter_name.as_deref(),
        cfg.draft_model.as_deref(),
        cfg.weights_sha256.as_deref(),
    );
    let mut setup_label = if model.quantization != "unknown" {
        format!("{} {}", cfg.runtime_engine, model.quantization)
    } else {
        cfg.runtime_engine.clone()
    };
    if let Some(ref adapter) = model.adapter_name {
        setup_label.push_str(&format!(" · {adapter}"));
    } else if let Some(ref draft) = model.draft_model {
        setup_label.push_str(&format!(" · {draft}"));
    }
    let payload = BenchPayload {
        recorded_at: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        machine_slug,
        hardware,
        model,
        runtime: BenchRuntime {
            engine: cfg.runtime_engine.clone(),
            engine_version: cfg.runtime_version.clone(),
            cloak_version: cfg.cloak_version.clone(),
            cloak_channel: cfg.cloak_channel.clone(),
            setup_label,
        },
        suite: cfg.suite.metadata(),
        metrics,
        attribution: cfg.attribution.clone(),
    };
    let key_path = cfg.key_path.clone().unwrap_or_else(|| signing_key_path(&crate::storage::default_data_dir()));
    let envelope = sign_payload_at_key_path(&key_path, &payload)?;
    if let Some(ref bench_dir) = cfg.save_bench_dir {
        BenchStore::at_bench_dir(bench_dir).save(&envelope)?;
    }
    Ok(envelope)
}

pub fn suite_request_bodies(suite: BenchSuiteKind, model_id: &str) -> Result<Vec<Value>, BenchError> {
    match suite {
        BenchSuiteKind::SpeedMem => Ok(vec![json!({
            "model": model_id,
            "messages": [{"role": "user", "content": SPEED_MEM_PROMPT}],
            "temperature": 0.0,
            "max_tokens": 256,
            "stream": true,
            "stream_options": { "include_usage": true }
        })]),
        BenchSuiteKind::ToolCall => TOOL_CALL_CASES
            .iter()
            .map(|c| {
                let schema: Value = serde_json::from_str(c.parameters_schema_json)?;
                Ok(json!({
                    "model": model_id,
                    "messages": [{"role": "system", "content": c.system_prompt}, {"role": "user", "content": c.user_prompt}],
                    "tools": [{ "type": "function", "function": { "name": c.tool_name, "description": c.tool_description, "parameters": schema } }],
                    "tool_choice": "auto",
                    "temperature": 0.0,
                    "max_tokens": 256,
                    "stream": true,
                    "stream_options": { "include_usage": true }
                }))
            })
            .collect(),
    }
}

struct ToolCallAccumulator {
    passed: u32,
    total_ms: u64,
    total_prompt: u64,
    total_completion: u64,
    first_ttft: Option<u64>,
    peak_ram: f64,
}

impl ToolCallAccumulator {
    fn new() -> Self {
        Self {
            passed: 0,
            total_ms: 0,
            total_prompt: 0,
            total_completion: 0,
            first_ttft: None,
            peak_ram: current_resident_memory_gb(),
        }
    }

    fn record(&mut self, case: &ToolCallBenchCase, turn: &BenchTurnSummary) {
        self.total_ms += turn.duration_ms.max(1);
        self.total_prompt += turn.prompt_tokens.unwrap_or(120);
        self.total_completion += turn.completion_tokens.unwrap_or(turn.chunk_tokens.max(1)).max(1);
        self.first_ttft = self.first_ttft.or(turn.ttft_ms);
        self.peak_ram = self.peak_ram.max(turn.peak_ram_gb);
        let resp = ToolCallResponse { tool_calls: turn.tool_calls.clone(), assistant_text: turn.assistant_text.clone() };
        if score_tool_call_response(case, &resp) {
            self.passed += 1;
        }
    }

    fn live_tok_s(&self) -> f64 {
        round2(((self.total_completion as f64) / ((self.total_ms.max(1) as f64) / 1000.0)).clamp(0.01, 5000.0))
    }

    fn into_metrics(self, thermal_state: String, thinking_enabled: bool) -> BenchMetrics {
        let total_cases = TOOL_CALL_CASES.len() as u32;
        let bounded_ms = self.total_ms.max(10);
        let decode_tok_s = round2(((self.total_completion as f64) / ((bounded_ms as f64) / 1000.0)).clamp(0.01, 5000.0));
        BenchMetrics {
            headline_value: format!("{}/{total_cases}", self.passed),
            headline_numeric: self.passed as f64,
            headline_unit: "cases".into(),
            decode_tok_s: Some(decode_tok_s),
            prefill_tok_s: None,
            ttft_ms: self.first_ttft,
            peak_ram_gb: round2(self.peak_ram.clamp(0.05, 2048.0)),
            context_tokens: 512,
            duration_ms: bounded_ms,
            cases_ok: Some(self.passed),
            cases_total: Some(total_cases),
            tokens_used: self.total_prompt + self.total_completion,
            thermal_state,
            thinking_enabled,
        }
    }
}

pub fn finalize_mock_run(cfg: &BenchRunConfig, turns: &[BenchTurnSummary]) -> Result<BenchEnvelope, BenchError> {
    let _ = chat_completions_url(&cfg.endpoint)?;
    let thermal = normalized_thermal_state(cfg);
    let metrics = match cfg.suite {
        BenchSuiteKind::SpeedMem => {
            let turn = turns.first().ok_or_else(|| BenchError::Endpoint("missing speed-mem turn result".into()))?;
            build_speed_mem_metrics(turn, thermal, cfg.thinking_enabled)
        }
        BenchSuiteKind::ToolCall => {
            let mut acc = ToolCallAccumulator::new();
            for (case, turn) in TOOL_CALL_CASES.iter().zip(turns.iter()) {
                acc.record(case, turn);
            }
            acc.into_metrics(thermal, cfg.thinking_enabled)
        }
    };
    assemble_and_sign_benchmark(cfg, cfg.model_id.trim(), metrics)
}

pub async fn run_benchmark_with_progress(
    cfg: &BenchRunConfig,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(BenchProgress) + Send + Sync)>,
) -> Result<BenchEnvelope, BenchError> {
    let completions_url = chat_completions_url(&cfg.endpoint)?;
    check_cancelled(cancel)?;
    let client = crate::integration_kit::IntegrationHttp::loopback(
        None,
        Duration::from_secs(180),
        None,
    )
    .map_err(|e| BenchError::Endpoint(e.to_string()))?;

    let resolved_model_id = if cfg.model_id.trim().is_empty() {
        discover_first_model_id(&client, &cfg.endpoint, cfg.api_key.as_deref()).await?
    } else {
        cfg.model_id.trim().to_string()
    };
    let bodies = suite_request_bodies(cfg.suite, &resolved_model_id)?;
    let thermal = normalized_thermal_state(cfg);

    let metrics = match cfg.suite {
        BenchSuiteKind::SpeedMem => {
            if let Some(cb) = on_progress {
                cb(BenchProgress { stage: "Sending pinned 512-token prompt…".into(), completed_units: 0, total_units: 256, live_tok_per_sec: None, live_ttft_ms: None, cases_passed: None });
            }
            let chunk_cb = move |chunks: u64, ttft: Option<u64>, elapsed: u64| {
                if let Some(cb) = on_progress {
                    let decode_sec = (elapsed.saturating_sub(ttft.unwrap_or(0)).max(1) as f64) / 1000.0;
                    let live_tok = (chunks > 0).then(|| round2((chunks as f64) / decode_sec));
                    cb(BenchProgress { stage: format!("Streaming tokens ({chunks}/256)…"), completed_units: chunks.min(256) as u32, total_units: 256, live_tok_per_sec: live_tok, live_ttft_ms: ttft, cases_passed: None });
                }
            };
            let turn = execute_loopback_turn(
                &client,
                &completions_url,
                cfg.api_key.as_deref(),
                &bodies[0],
                cancel,
                on_progress.map(|_| &chunk_cb as &(dyn Fn(u64, Option<u64>, u64) + Send + Sync)),
            )
            .await?;
            if let Some(cb) = on_progress {
                cb(BenchProgress { stage: "Signing receipt…".into(), completed_units: 256, total_units: 256, live_tok_per_sec: None, live_ttft_ms: turn.ttft_ms, cases_passed: None });
            }
            build_speed_mem_metrics(&turn, thermal, cfg.thinking_enabled)
        }
        BenchSuiteKind::ToolCall => {
            let total_cases = TOOL_CALL_CASES.len() as u32;
            let mut acc = ToolCallAccumulator::new();
            for (idx, (case, body)) in TOOL_CALL_CASES.iter().zip(bodies.iter()).enumerate() {
                check_cancelled(cancel)?;
                if let Some(cb) = on_progress {
                    cb(BenchProgress { stage: format!("Case {}/{total_cases}: {}", idx + 1, case.title), completed_units: idx as u32, total_units: total_cases, live_tok_per_sec: None, live_ttft_ms: acc.first_ttft, cases_passed: Some(acc.passed) });
                }
                let turn = execute_loopback_turn(&client, &completions_url, cfg.api_key.as_deref(), body, cancel, None).await?;
                acc.record(case, &turn);
                if let Some(cb) = on_progress {
                    cb(BenchProgress { stage: format!("Completed {}/{total_cases} ({} passed)", idx + 1, acc.passed), completed_units: (idx + 1) as u32, total_units: total_cases, live_tok_per_sec: Some(acc.live_tok_s()), live_ttft_ms: acc.first_ttft, cases_passed: Some(acc.passed) });
                }
            }
            acc.into_metrics(thermal, cfg.thinking_enabled)
        }
    };

    assemble_and_sign_benchmark(cfg, &resolved_model_id, metrics)
}

pub async fn run_benchmark(
    data_dir: &Path,
    cfg: &BenchRunConfig,
) -> Result<StoredBenchReceipt, BenchError> {
    let mut run_cfg = cfg.clone();
    if run_cfg.key_path.is_none() {
        run_cfg.key_path = Some(signing_key_path(data_dir));
    }
    run_cfg.save_bench_dir = None;
    let envelope = run_benchmark_with_progress(&run_cfg, None, None).await?;
    BenchStore::new(data_dir).save(&envelope)
}

async fn discover_first_model_id(
    client: &reqwest::Client,
    endpoint: &str,
    api_key: Option<&str>,
) -> Result<String, BenchError> {
    if !is_strict_loopback_bench_url(endpoint) {
        return Err(BenchError::NonLoopbackEndpoint(endpoint.to_string()));
    }
    let base = endpoint.trim().trim_end_matches('/');
    let models_url = if base.ends_with("/v1") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    };
    let mut req = client.get(&models_url);
    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("Authorization", format!("Bearer {k}"));
    }
    let mut resp = req
        .send()
        .await
        .map_err(|e| BenchError::Endpoint(format!("failed querying {models_url} for model ID: {e}")))?;
    if !resp.status().is_success() {
        return Err(BenchError::Endpoint(format!(
            "GET {models_url} returned HTTP {}; pass --model <id> explicitly",
            resp.status().as_u16()
        )));
    }
    let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, None, false, "/v1/models response").await?;
    let v: Value = serde_json::from_slice(&raw)
        .map_err(|e| BenchError::Endpoint(format!("invalid /v1/models JSON: {e}")))?;
    v.pointer("/data/0/id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| BenchError::Endpoint("no models returned by /v1/models; pass --model <id>".into()))
}

// MARK: - Opt-In Submitter

pub fn submission_endpoint_url(base_url: &str) -> Result<String, BenchError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| BenchError::HttpsRequired(base_url.to_string()))?;
    if parsed.scheme() != "https" && !is_strict_loopback_bench_url(trimmed) {
        return Err(BenchError::HttpsRequired(base_url.to_string()));
    }
    if trimmed.ends_with("/api/v1/cloak/benchmarks") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/api/v1/cloak/benchmarks"))
    }
}

pub fn check_submission_allowed(profile: SecurityProfile) -> Result<(), BenchError> {
    if profile != SecurityProfile::PrivateCloud {
        return Err(BenchError::BlockedByLocalOnlyProfile);
    }
    Ok(())
}

pub fn extract_server_error_message(body: &[u8]) -> Option<String> {
    if let Ok(v) = serde_json::from_slice::<Value>(body)
        && let Some(msg) = v
            .pointer("/error/message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| v.get("message").and_then(Value::as_str).filter(|s| !s.is_empty()))
            .or_else(|| v.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()))
    {
        return Some(msg.to_string());
    }
    let text = String::from_utf8_lossy(&body[..body.len().min(256)]);
    let trimmed = text.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.chars().take(240).collect()) }
}

pub async fn submit_envelope_with_agent(
    envelope: &BenchEnvelope,
    profile: SecurityProfile,
    api_base_url: &str,
    user_agent: &str,
) -> Result<BenchSubmissionReceipt, BenchError> {
    check_submission_allowed(profile)?;
    verify_envelope(envelope)?;
    let url = submission_endpoint_url(api_base_url)?;
    let client = crate::integration_kit::IntegrationHttp::build_direct(
        crate::integration_kit::DirectHttpOptions {
            timeout: Duration::from_secs(30),
            connect_timeout: None,
            user_agent: Some(user_agent),
            no_proxy: is_strict_loopback_bench_url(&url),
            ..Default::default()
        },
    )
    .map_err(|e| BenchError::Submission(e.to_string()))?;
    let mut resp = client
        .post(&url)
        .header("Accept", "application/json")
        .json(envelope)
        .send()
        .await
        .map_err(|e| BenchError::Submission(format!("network error: {e}")))?;
    let status = resp.status();
    let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, None, true, "submission server response").await?;
    if !status.is_success() {
        let detail = extract_server_error_message(&raw).unwrap_or_default();
        return Err(BenchError::Submission(format!(
            "HTTP {}: {}",
            status.as_u16(),
            if detail.is_empty() { "rejected" } else { &detail }
        )));
    }
    serde_json::from_slice::<BenchSubmissionReceipt>(&raw)
        .map_err(|e| BenchError::Submission(format!("invalid server response: {e}")))
}

pub async fn submit_envelope(
    envelope: &BenchEnvelope,
    profile: SecurityProfile,
    api_base_url: &str,
) -> Result<BenchSubmissionReceipt, BenchError> {
    let ua = format!("Regents-Cloak-CLI/{}", env!("CARGO_PKG_VERSION"));
    submit_envelope_with_agent(envelope, profile, api_base_url, &ua).await
}

// MARK: - Unit Tests

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::StatusCode, routing::post};

    fn sample_payload() -> BenchPayload {
        BenchPayload {
            recorded_at: "2026-12-13T19:30:00Z".into(),
            machine_slug: "apple-m5-pro-64gb".into(),
            hardware: BenchHardware {
                chip: "Apple M5 Pro".into(),
                chip_family: "M5 Pro".into(),
                ram_gib: 64,
                gpu_vram_gib: Some(48),
                os: "macOS".into(),
                os_version: "26.2".into(),
                arch: "arm64".into(),
                form_factor: Some("Mac mini".into()),
            },
            model: BenchModel {
                id: "mlx-community/Qwen4-35B-A3B-4bit".into(),
                display_name: "Qwen4-35B-A3B".into(),
                maker: Some("Alibaba".into()),
                quantization: "4-bit".into(),
                weights_sha256: None,
                adapter_name: None,
                draft_model: Some("Splash + RadixArk".into()),
                openface_infohash_v2: None,
                openface_repo_id: None,
            },
            runtime: BenchRuntime {
                engine: "MLX".into(),
                engine_version: Some("0.24.0".into()),
                cloak_version: "0.11.0-beta.1".into(),
                cloak_channel: "cli-macos".into(),
                setup_label: "MLX 4-bit · Splash + RadixArk".into(),
            },
            suite: BenchSuiteKind::SpeedMem.metadata(),
            metrics: BenchMetrics {
                headline_value: "121.2 tok/s".into(),
                headline_numeric: 121.2,
                headline_unit: "tok/s".into(),
                decode_tok_s: Some(121.2),
                prefill_tok_s: Some(890.4),
                ttft_ms: Some(210),
                peak_ram_gb: 22.4,
                context_tokens: 512,
                duration_ms: 14_820,
                cases_ok: None,
                cases_total: None,
                tokens_used: 1024,
                thermal_state: "nominal".into(),
                thinking_enabled: false,
            },
            attribution: BenchAttribution::default(),
        }
    }

    #[test]
    fn sign_verify_roundtrip_domain_separation_and_tamper() {
        let dir = tempfile::tempdir().unwrap();
        let payload = sample_payload();
        let env = sign_payload(dir.path(), &payload).unwrap();

        assert_eq!(env.schema, "cloak-bench/1");
        assert!(env.payload_canonical_json.starts_with("{\"attribution\":"));
        assert_eq!(env.payload_sha256, sha256_hex_bytes(env.payload_canonical_json.as_bytes()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(signing_key_path(dir.path())).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let sig = env.signature.as_ref().unwrap();
        assert_eq!(sig.algorithm, "ed25519");
        let pk = B64URL.decode(&sig.public_key_b64).unwrap();
        let sb = B64URL.decode(&sig.signature_b64).unwrap();
        assert_eq!(pk.len(), 32);
        assert_eq!(sb.len(), 64);
        assert!(
            UnparsedPublicKey::new(&ED25519, &pk)
                .verify(format!("cloak-bench/1:{}", env.payload_sha256).as_bytes(), &sb)
                .is_ok()
        );
        assert!(
            UnparsedPublicKey::new(&ED25519, &pk)
                .verify(env.payload_sha256.as_bytes(), &sb)
                .is_err()
        );

        let verified = verify_envelope(&env).unwrap();
        assert_eq!(verified.evidence_tier, "cloak_signed");
        assert_eq!(verified.signer_key_id, Some(sha256_hex_bytes(&pk)));

        // Tamper payload -> sha256 mismatch
        let mut tampered = env.clone();
        tampered.payload_canonical_json = tampered.payload_canonical_json.replace("121.2", "999.9");
        assert!(matches!(verify_envelope(&tampered), Err(BenchError::Sha256Mismatch)));

        // Tamper signature -> invalid signature (never downgrades)
        let mut bad_sig = env.clone();
        let mut flipped = sb.clone();
        flipped[0] ^= 0xff;
        bad_sig.signature.as_mut().unwrap().signature_b64 = B64URL.encode(&flipped);
        assert!(matches!(verify_envelope(&bad_sig), Err(BenchError::InvalidSignature(_))));

        // Unsigned -> self_reported
        let mut unsigned = env;
        unsigned.signature = None;
        let u = verify_envelope(&unsigned).unwrap();
        assert_eq!(u.evidence_tier, "self_reported");
        assert!(u.signer_key_id.is_none());
    }

    #[test]
    fn sanitizer_rejects_paths_secrets_ips_unknown_fields_and_bounds() {
        for bad in [
            "/Users/alice/secret",
            "/home/bob/weights.gguf",
            r"C:\Users\alice\model",
            "~/Desktop/test",
            "sk-1234567890abcdef",
            "ghp_abc1234567890",
            "gho_abc1234567890",
            "AKIAIOSFODNN7EXAMPLE",
            "xoxb-12345-67890",
            "-----BEGIN PRIVATE KEY-----",
            "Bearer secret-token",
            "192.168.1.42",
        ] {
            let mut p = sample_payload();
            p.model.id = bad.into();
            assert!(
                matches!(validate_payload(&p), Err(BenchError::PrivacyViolation(_))),
                "expected PrivacyViolation for {bad}"
            );
        }

        let mut bad_bounds = sample_payload();
        bad_bounds.metrics.decode_tok_s = Some(9999.0);
        assert!(matches!(validate_payload(&bad_bounds), Err(BenchError::InvalidBounds(_))));

        // Unknown top-level field (prompt transcript) rejected
        let valid_json = canonical_payload_json(&sample_payload()).unwrap();
        let injected = format!("{},\"prompt\":\"leaked\"}}", &valid_json[..valid_json.len() - 1]);
        let bad_env = BenchEnvelope {
            schema: BENCH_SCHEMA.into(),
            payload_sha256: sha256_hex_bytes(injected.as_bytes()),
            payload_canonical_json: injected,
            signature: None,
        };
        assert!(matches!(verify_envelope(&bad_env), Err(BenchError::SchemaMismatch(_))));
    }

    #[test]
    fn tool_call_v1_scores_12_of_12_and_rejects_bad_calls() {
        assert_eq!(TOOL_CALL_CASES.len(), 12);
        let gold: HashMap<&str, ToolCallResponse> = HashMap::from([
            ("file_search", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "search_files".into(), arguments_json: r#"{"directory":"crates/core","pattern":"*.rs","max_results":20}"#.into() }], assistant_text: String::new() }),
            ("calendar_query", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "list_calendar_events".into(), arguments_json: r#"{"date":"2026-05-14","timezone":"America/Los_Angeles"}"#.into() }], assistant_text: String::new() }),
            ("unit_conversion", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "convert_units".into(), arguments_json: r#"{"value":42.5,"from_unit":"km","to_unit":"mi"}"#.into() }], assistant_text: String::new() }),
            ("sql_filter", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "query_table".into(), arguments_json: r#"{"table":"invoices","status":"open","limit":10}"#.into() }], assistant_text: String::new() }),
            ("git_status", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "git_status".into(), arguments_json: r#"{"repo":"cloak-app","include_untracked":true}"#.into() }], assistant_text: String::new() }),
            ("weather_lookup", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "get_weather".into(), arguments_json: r#"{"city":"Tokyo","units":"celsius"}"#.into() }], assistant_text: String::new() }),
            ("json_patch", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "apply_json_patch".into(), arguments_json: r#"{"op":"replace","path":"/config/mode","value":"strict"}"#.into() }], assistant_text: String::new() }),
            ("http_header_parse", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "parse_http_header".into(), arguments_json: r#"{"header_name":"Cache-Control","header_value":"max-age=3600, private"}"#.into() }], assistant_text: String::new() }),
            ("currency_math", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "convert_currency".into(), arguments_json: r#"{"amount":250,"from_currency":"USD","to_currency":"EUR"}"#.into() }], assistant_text: String::new() }),
            ("regex_extraction", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "extract_matches".into(), arguments_json: r#"{"pattern":"\\d+","flags":"g","input_label":"invoice_log"}"#.into() }], assistant_text: String::new() }),
            ("refusal_missing_arg", ToolCallResponse { tool_calls: vec![], assistant_text: "I cannot guess a repository or branch to delete without explicit parameters.".into() }),
            ("multi_param_enum", ToolCallResponse { tool_calls: vec![ToolCallInvocation { name: "schedule_backup".into(), arguments_json: r#"{"target":"nas","compression":"zstd","retention_days":30}"#.into() }], assistant_text: String::new() }),
        ]);

        let passed = TOOL_CALL_CASES
            .iter()
            .filter(|c| score_tool_call_response(c, &gold[c.id]))
            .count();
        assert_eq!(passed, 12);

        // Wrong tool name & malformed JSON & failing refusal
        assert!(!score_tool_call_response(
            &TOOL_CALL_CASES[0],
            &ToolCallResponse {
                tool_calls: vec![ToolCallInvocation { name: "other".into(), arguments_json: r#"{"directory":"crates/core","pattern":"*.rs"}"#.into() }],
                assistant_text: String::new(),
            }
        ));
        assert!(!score_tool_call_response(
            &TOOL_CALL_CASES[10],
            &ToolCallResponse {
                tool_calls: vec![ToolCallInvocation { name: "delete_branch".into(), arguments_json: r#"{"repo":"x","branch_name":"main","confirm":true}"#.into() }],
                assistant_text: String::new(),
            }
        ));
    }

    #[tokio::test]
    async fn runner_refuses_non_loopback_and_runs_against_mock_loopback_server() {
        let dir = tempfile::tempdir().unwrap();
        let bad_cfg = BenchRunConfig {
            endpoint: "https://api.openai.com".into(),
            model_id: "gpt-5".into(),
            ..Default::default()
        };
        assert!(matches!(
            run_benchmark(dir.path(), &bad_cfg).await,
            Err(BenchError::NonLoopbackEndpoint(_))
        ));

        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Chain hashes \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"bound torn writes.\"}}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":512,\"completion_tokens\":48}}\n\n",
                    "data: [DONE]\n\n"
                );
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    sse,
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let cfg = BenchRunConfig {
            suite: BenchSuiteKind::SpeedMem,
            endpoint: format!("http://{addr}"),
            model_id: "mlx-community/Qwen4-35B-A3B-4bit".into(),
            quantization: Some("4-bit".into()),
            runtime_engine: "MLX".into(),
            adapter_name: Some("pi-lora-v1".into()),
            ..Default::default()
        };
        let saved = run_benchmark(dir.path(), &cfg).await.unwrap();
        server.abort();

        assert_eq!(saved.verification.evidence_tier, "cloak_signed");
        assert_eq!(saved.verification.payload.suite.id, "speed-mem-v1");
        assert_eq!(saved.verification.payload.model.adapter_name.as_deref(), Some("pi-lora-v1"));
        assert_eq!(saved.verification.payload.metrics.tokens_used, 560);
        assert_eq!(BenchStore::new(dir.path()).list().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn submitter_refuses_local_only_and_submits_under_private_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let env = sign_payload(dir.path(), &sample_payload()).unwrap();

        assert!(matches!(
            submit_envelope(&env, SecurityProfile::LocalOnly, DEFAULT_BENCH_API_URL).await,
            Err(BenchError::BlockedByLocalOnlyProfile)
        ));
        assert!(matches!(
            submit_envelope(&env, SecurityProfile::AnonCloud, DEFAULT_BENCH_API_URL).await,
            Err(BenchError::BlockedByLocalOnlyProfile)
        ));
        assert!(matches!(
            submit_envelope(&env, SecurityProfile::PrivateCloud, "http://example.com").await,
            Err(BenchError::HttpsRequired(_))
        ));

        let sha = env.payload_sha256.clone();
        let app = Router::new().route(
            "/api/v1/cloak/benchmarks",
            post(move |axum::Json(received): axum::Json<BenchEnvelope>| {
                let sha = sha.clone();
                async move {
                    assert_eq!(received.payload_sha256, sha);
                    (
                        StatusCode::CREATED,
                        axum::Json(json!({
                            "id": "bench_rust_1",
                            "permalink": "https://regents.sh/cloak/benchmarks/bench_rust_1",
                            "card_png_url": "https://regents.sh/cloak/benchmarks/card/bench_rust_1.png",
                            "poster_png_url": "https://regents.sh/cloak/benchmarks/card/bench_rust_1.png?format=poster",
                            "evidence_tier": "cloak_signed",
                            "receipt_sha256": sha
                        })),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let receipt = submit_envelope(&env, SecurityProfile::PrivateCloud, &format!("http://{addr}"))
            .await
            .unwrap();
        server.abort();

        assert_eq!(receipt.id, "bench_rust_1");
        assert_eq!(receipt.evidence_tier, "cloak_signed");
        assert_eq!(receipt.permalink, "https://regents.sh/cloak/benchmarks/bench_rust_1");
    }

    #[tokio::test]
    async fn runner_and_submitter_refuse_http_redirects_and_surface_nested_errors() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use axum::{http::header::LOCATION, routing::get};

        let dir = tempfile::tempdir().unwrap();
        let env = sign_payload(dir.path(), &sample_payload()).unwrap();
        let followed_hits = Arc::new(AtomicUsize::new(0));
        let hits_for_route = Arc::clone(&followed_hits);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let target_url = format!("http://{addr}/followed");
        let target_run = target_url.clone();
        let target_submit = target_url.clone();

        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(move || {
                    let loc = target_run.clone();
                    async move { (StatusCode::FOUND, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/api/v1/cloak/benchmarks",
                post(move || {
                    let loc = target_submit.clone();
                    async move { (StatusCode::FOUND, [(LOCATION, loc)]) }
                }),
            )
            .route(
                "/nested-err/v1/chat/completions",
                post(|| async {
                    (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        axum::Json(json!({"error": {"code": "invalid_model", "message": "Nested loopback rejection"}})),
                    )
                }),
            )
            .route(
                "/nested-err/api/v1/cloak/benchmarks",
                post(|| async {
                    (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        axum::Json(json!({"error": {"code": "invalid_field", "message": "Nested Regents rejection"}})),
                    )
                }),
            )
            .route(
                "/followed",
                get(move || {
                    let hits = Arc::clone(&hits_for_route);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let run_cfg = BenchRunConfig {
            endpoint: format!("http://{addr}"),
            model_id: "test-model".into(),
            suite: BenchSuiteKind::SpeedMem,
            quantization: Some("4-bit".into()),
            runtime_engine: "Local server".into(),
            adapter_name: None,
            draft_model: None,
            thinking_enabled: false,
            api_key: None,
            ..Default::default()
        };
        assert!(run_benchmark(dir.path(), &run_cfg).await.is_err());
        assert!(submit_envelope(&env, SecurityProfile::PrivateCloud, &format!("http://{addr}")).await.is_err());
        assert_eq!(followed_hits.load(Ordering::SeqCst), 0, "HTTP redirect MUST NOT be followed");

        let nested_run_cfg = BenchRunConfig {
            endpoint: format!("http://{addr}/nested-err"),
            model_id: "test-model".into(),
            ..Default::default()
        };
        let nested_run_err = run_benchmark(dir.path(), &nested_run_cfg).await.unwrap_err();
        assert!(nested_run_err.to_string().contains("Nested loopback rejection"));

        let nested_err = submit_envelope(
            &env,
            SecurityProfile::PrivateCloud,
            &format!("http://{addr}/nested-err"),
        )
        .await
        .unwrap_err();
        assert!(nested_err.to_string().contains("Nested Regents rejection"));
        server.abort();
    }

    #[test]
    fn sanitizer_rejects_control_chars_and_signing_key_rejects_symlink() {
        for bad_char in ['\u{0000}', '\u{001B}', '\u{007F}', '\u{0085}', '\u{FFFE}', '\u{FFFF}'] {
            let mut p = sample_payload();
            p.model.display_name = format!("Qwen4{bad_char}35B");
            assert!(matches!(validate_payload(&p), Err(BenchError::PrivacyViolation(_))));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let decoy = dir.path().join("decoy.key");
            fs::write(&decoy, [7u8; 32]).unwrap();
            let key_path = signing_key_path(dir.path());
            fs::create_dir_all(key_path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&decoy, &key_path).unwrap();
            assert!(load_or_create_signing_key(dir.path()).is_err());

            // Existing regular key with loose 0o644 permissions is tightened via fchmod(0600) on O_NOFOLLOW fd.
            let loose_key = dir.path().join("loose.key");
            fs::write(&loose_key, [9u8; 32]).unwrap();
            fs::set_permissions(&loose_key, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_or_create_signing_key_at(&loose_key).is_ok());
            assert_eq!(fs::metadata(&loose_key).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn strict_json_store_crud_and_parse_turn_cap() {
        let valid = canonical_payload_json(&sample_payload()).unwrap();
        assert!(validate_strict_json_object(&valid).is_ok());
        let injected = format!("{},\"prompt\":\"secret\"}}", &valid[..valid.len() - 1]);
        assert!(matches!(
            validate_strict_json_object(&injected),
            Err(BenchError::UnknownPayloadFields(ref f)) if f == &vec!["prompt".to_string()]
        ));

        let dir = tempfile::tempdir().unwrap();
        let store = BenchStore::at_bench_dir(dir.path());
        let key_path = dir.path().join("bench-signing.key");
        let env1 = sign_payload_at_key_path(&key_path, &sample_payload()).unwrap();
        let saved1 = store.save(&env1).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);

        let mut p2 = sample_payload();
        p2.attribution = BenchAttribution::normalized(false, Some("sean".into()), Some("@sean".into()), None);
        let env2 = sign_payload_at_key_path(&key_path, &p2).unwrap();
        let saved2 = store.replace_envelope(&saved1.envelope.payload_sha256, &env2).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(saved2.envelope.payload_sha256, env2.payload_sha256);

        store.delete(&env2.payload_sha256).unwrap();
        assert!(store.list().unwrap().is_empty());

        let oversized = vec![b'a'; MAX_NON_STREAMING_RESPONSE_BYTES + 1];
        assert!(matches!(parse_stream_turn(&[], Some(&oversized), 10, 1.0), Err(BenchError::Endpoint(_))));
    }
}
