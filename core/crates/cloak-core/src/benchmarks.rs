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

use crate::integration_kit::{BoundedHttpError, DirectHttpOptions, IntegrationHttp, TypedStore};
use crate::jcs::{canonical_jcs_string, parse_strict_json_no_dups};
#[cfg(target_os = "linux")]
use crate::models::detect_linux_vram_bytes;
use crate::models::detect_system_memory_gib;
use crate::security_profile::SecurityProfile;
use crate::set_owner_only_file_permissions;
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
        Self { anonymous: true, handle: None, x_handle: None, source_url: None }
    }
}

fn clean_opt(opt: Option<&str>) -> Option<String> {
    opt.map(str::trim).filter(|s| !s.is_empty()).map(String::from)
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
        let clean_x = clean_opt(x_handle.as_deref())
            .map(|s| s.trim_start_matches('@').to_string())
            .filter(|s| !s.is_empty());
        Self {
            anonymous: false,
            handle: clean_opt(handle.as_deref()),
            x_handle: clean_x,
            source_url: clean_opt(source_url.as_deref()),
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
    const fn spec(self) -> (&'static str, &'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::SpeedMem => (
                SPEED_MEM_SUITE_ID, SPEED_MEM_SUITE_VERSION, SPEED_MEM_DIGEST_INPUT, "generation_speed", "Text generation",
            ),
            Self::ToolCall => (TOOL_CALL_SUITE_ID, TOOL_CALL_SUITE_VERSION, TOOL_CALL_DIGEST_INPUT, "tool_calling", "Tool calling"),
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "speed-mem-v1" | "speed-mem" | "speed" => Some(Self::SpeedMem),
            "tool-call-v1" | "tool-call" | "tools" => Some(Self::ToolCall),
            _ => None,
        }
    }
    pub const fn id(self) -> &'static str { self.spec().0 }
    pub fn digest_sha256(self) -> String { sha256_hex_bytes(self.spec().2.as_bytes()) }
    pub fn metadata(self) -> BenchSuite {
        let (id, version, _, category, used_for) = self.spec();
        BenchSuite {
            id: id.into(), version: version.into(), digest_sha256: self.digest_sha256(),
            category: category.into(), used_for: used_for.into(),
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

pub fn sha256_hex_bytes(bytes: &[u8]) -> String { hex::encode(Sha256::digest(bytes)) }
pub fn is_lowercase_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn round2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }

pub fn machine_slug_for(chip: &str, ram_gib: u32) -> String {
    let (mut slug, mut last_dash) = (String::new(), false);
    for ch in format!("{chip} {ram_gib}gb").to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() { slug.push(ch); last_dash = false; }
        else if !last_dash && !slug.is_empty() { slug.push('-'); last_dash = true; }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { format!("machine-{ram_gib}gb") } else { slug.to_string() }
}

pub fn chip_family_from(brand: &str) -> String {
    let t = brand.trim();
    if let Some(f) = t.strip_prefix("Apple ").or_else(|| t.strip_prefix("apple ")).map(str::trim) && !f.is_empty() {
        return f.to_string();
    }
    if t.is_empty() { "Unknown CPU".into() } else { t.to_string() }
}

impl BenchHardware {
    pub fn detect_current() -> Self {
        let ram_gib = detect_system_memory_gib().unwrap_or(16).clamp(4, 2048) as u32;
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" }.to_string();

        #[cfg(target_os = "macos")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = (
            "macOS".to_string(),
            run_cmd_trimmed("sw_vers", &["-productVersion"]).unwrap_or_else(|| "26.0".into()),
            run_cmd_trimmed("sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_else(|| "Apple Silicon".into()),
            generalize_mac_form_factor(run_cmd_trimmed("sysctl", &["-n", "hw.model"]).as_deref()),
            Some(((ram_gib as f64 * 0.75).round() as u32).max(1)),
        );

        #[cfg(target_os = "linux")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = (
            "Linux".to_string(),
            read_linux_field("/etc/os-release", "VERSION_ID=", None).unwrap_or_else(|| "unknown".into()),
            read_linux_field("/proc/cpuinfo", "model name", Some(':')).unwrap_or_else(|| "Linux CPU".into()),
            Some("Linux Desktop".into()),
            detect_linux_vram_bytes().map(|b| (b / (1024 * 1024 * 1024)) as u32).filter(|g| (1..=2048).contains(g)),
        );

        #[cfg(target_os = "windows")]
        let (os, os_version, chip, form_factor, gpu_vram_gib) = (
            "Windows".to_string(),
            "11".to_string(),
            clean_opt(std::env::var("PROCESSOR_IDENTIFIER").ok().as_deref()).unwrap_or_else(|| "Windows CPU".into()),
            Some("Windows PC".into()),
            None,
        );

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        let (os, os_version, chip, form_factor, gpu_vram_gib) =
            ("Linux".to_string(), "unknown".to_string(), "Unknown CPU".to_string(), None, None);

        let chip_family = chip_family_from(&chip);
        Self { chip, chip_family, ram_gib, gpu_vram_gib, os, os_version, arch, form_factor }
    }
}

#[cfg(target_os = "macos")]
fn run_cmd_trimmed(bin: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(bin).args(args).output().ok().filter(|o| o.status.success())?;
    clean_opt(Some(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(target_os = "macos")]
fn generalize_mac_form_factor(hw_model: Option<&str>) -> Option<String> {
    const MODELS: &[(&str, &str)] = &[
        ("macbookpro", "MacBook Pro"), ("macbookair", "MacBook Air"), ("macmini", "Mac mini"),
        ("macstudio", "Mac Studio"), ("macpro", "Mac Pro"), ("imac", "iMac"),
    ];
    let lower = hw_model?.to_ascii_lowercase();
    MODELS
        .iter()
        .find_map(|&(k, label)| lower.contains(k).then(|| label.into()))
        .or_else(|| lower.starts_with("mac").then(|| "Mac".into()))
}

#[cfg(target_os = "linux")]
fn read_linux_field(path: &str, prefix: &str, split_after: Option<char>) -> Option<String> {
    fs::read_to_string(path).ok()?.lines().find_map(|line| {
        let rest = line.strip_prefix(prefix)?;
        let val = match split_after {
            Some(sep) => rest.split_once(sep)?.1,
            None => rest,
        };
        let cleaned = val.trim().trim_matches('"');
        (!cleaned.is_empty()).then(|| cleaned.to_string())
    })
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
        const MAKERS: &[(&str, &str)] = &[
            ("qwen", "Alibaba"), ("llama", "Meta"), ("gemma", "Google"), ("deepseek", "DeepSeek"),
            ("mistral", "Mistral"), ("devstral", "Mistral"), ("codestral", "Mistral"),
            ("inkling", "Regents"), ("bonsai", "Regents"), ("phi", "Microsoft"),
            ("nemotron", "NVIDIA"), ("glm", "Zhipu"), ("gpt-oss", "OpenAI"),
        ];
        let clean_id = id.trim().to_string();
        let tail = clean_id.rsplit('/').next().unwrap_or(&clean_id);
        let display_name = clean_opt(display_name_override).unwrap_or_else(|| {
            tail.strip_suffix(".gguf").or_else(|| tail.strip_suffix(".GGUF")).unwrap_or(tail).to_string()
        });
        let low = clean_id.to_ascii_lowercase();
        let maker = MAKERS.iter().find_map(|&(k, m)| low.contains(k).then(|| m.to_string()));
        let quantization = clean_opt(quantization_override).unwrap_or_else(|| infer_quantization(&low));
        Self {
            id: clean_id,
            display_name,
            maker,
            quantization,
            weights_sha256: clean_opt(weights_sha256).map(|s| s.to_ascii_lowercase()),
            adapter_name: clean_opt(adapter_name),
            draft_model: clean_opt(draft_model),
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
    PATTERNS.iter().find_map(|&(n, l)| low.contains(n).then(|| l.to_string())).unwrap_or_else(|| "unknown".into())
}

// MARK: - Privacy Sanitizer

fn safety_regexes() -> &'static [(Regex, &'static str)] {
    static RE: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RE.get_or_init(|| vec![
        (Regex::new(r"(?i)\bcloak-(?:rmcp-)?[0-9a-f]{16,}\b").expect("cloak key regex"), "Cloak API key token"),
        (Regex::new(concat!(r"(?:^|[^0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}",
            r"(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:$|[^0-9.])")).expect("ipv4 regex"), "IPv4 address"),
        (Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
            .expect("uuid regex"), "device UUID pattern"),
    ])
}

pub fn check_string_safety(value: &str, field_name: &str) -> Result<(), BenchError> {
    const FORBIDDEN_PATHS: &[&str] = &["/users/", "/home/", "c:\\users\\", "/var/folders/", "~/", "/private/var/", "/volumes/"];
    const FORBIDDEN_SECRETS: &[&str] = &["sk-", "ghp_", "gho_", "github_pat_", "AKIA", "xoxb-", "xoxp-", "-----BEGIN ", "Bearer "];
    const FORBIDDEN_SERIALS: &[&str] = &["ioplatformserialnumber", "serial_number", "serial:"];
    let lower = value.to_ascii_lowercase();
    for (haystack, needles, desc) in [
        (lower.as_str(), FORBIDDEN_PATHS, "local path pattern"),
        (value, FORBIDDEN_SECRETS, "credential or secret prefix"),
        (lower.as_str(), FORBIDDEN_SERIALS, "device serial identifier"),
    ] {
        if let Some(needle) = needles.iter().find(|&&n| haystack.contains(n)) {
            return Err(BenchError::PrivacyViolation(format!("{desc} '{needle}' detected in {field_name}")));
        }
    }
    if let Some((_, desc)) = safety_regexes().iter().find(|(re, _)| re.is_match(value)) {
        return Err(BenchError::PrivacyViolation(format!("{desc} detected in {field_name}")));
    }
    Ok(())
}

fn ensure_bounds(ok: bool, msg: impl Into<String>) -> Result<(), BenchError> {
    if ok { Ok(()) } else { Err(BenchError::InvalidBounds(msg.into())) }
}

pub fn validate_payload(payload: &BenchPayload) -> Result<(), BenchError> {
    let (hw, m, rt, s, met) = (&payload.hardware, &payload.model, &payload.runtime, &payload.suite, &payload.metrics);
    ensure_bounds(matches!(hw.os.as_str(), "macOS" | "Windows" | "Linux"), format!("unsupported hardware.os '{}'", hw.os))?;
    ensure_bounds(matches!(hw.arch.as_str(), "arm64" | "x86_64"), format!("unsupported hardware.arch '{}'", hw.arch))?;
    ensure_bounds((4..=2048).contains(&hw.ram_gib), "hardware.ram_gib must be within 4..=2048")?;
    ensure_bounds(hw.gpu_vram_gib.is_none_or(|v| (1..=2048).contains(&v)), "hardware.gpu_vram_gib must be within 1..=2048")?;
    ensure_bounds([&hw.chip, &hw.chip_family, &hw.os_version, &payload.machine_slug].iter().all(|v| !v.trim().is_empty()),
        "hardware identity fields and machine_slug are required")?;
    ensure_bounds([&m.id, &m.display_name, &m.quantization].iter().all(|v| !v.trim().is_empty()),
        "model id, display_name, and quantization are required")?;
    ensure_bounds(m.weights_sha256.as_deref().is_none_or(is_lowercase_hex64), "model.weights_sha256 must be 64 lowercase hex chars")?;
    ensure_bounds([&rt.engine, &rt.cloak_version, &rt.cloak_channel, &rt.setup_label].iter().all(|v| !v.trim().is_empty()),
        "runtime fields are required")?;
    ensure_bounds(matches!(s.category.as_str(), "generation_speed" | "tool_calling" | "coding_agent" | "transcription"
        | "embeddings" | "vision" | "reasoning" | "custom"), format!("unsupported suite.category '{}'", s.category))?;
    ensure_bounds(is_lowercase_hex64(&s.digest_sha256), "suite.digest_sha256 must be 64 lowercase hex chars")?;
    ensure_bounds(matches!(met.thermal_state.as_str(), "nominal" | "fair" | "serious" | "critical" | "unknown"),
        format!("unsupported thermal_state '{}'", met.thermal_state))?;
    ensure_bounds(met.headline_numeric.is_finite(), "metrics.headline_numeric must be finite")?;
    ensure_bounds(met.decode_tok_s.is_none_or(|d| d.is_finite() && (0.01..=5000.0).contains(&d)),
        "metrics.decode_tok_s must be within 0.01..=5000.0")?;
    ensure_bounds(met.prefill_tok_s.is_none_or(|p| p.is_finite() && (0.01..=1_000_000.0).contains(&p)),
        "metrics.prefill_tok_s must be finite and positive")?;
    ensure_bounds(met.ttft_ms.is_none_or(|t| t <= 86_400_000), "metrics.ttft_ms out of range")?;
    ensure_bounds(met.peak_ram_gb.is_finite() && (0.05..=2048.0).contains(&met.peak_ram_gb),
        "metrics.peak_ram_gb must be within 0.05..=2048.0")?;
    ensure_bounds((10..=86_400_000).contains(&met.duration_ms), "metrics.duration_ms must be within 10..=86_400_000")?;
    ensure_bounds(matches!((met.cases_ok, met.cases_total), (None, None) | (Some(_), Some(_)))
        && met.cases_ok.zip(met.cases_total).is_none_or(|(ok, tot)| ok <= tot && tot <= 10_000),
        "cases_ok must be <= cases_total <= 10_000")?;
    if let Some(ref src) = payload.attribution.source_url {
        let parsed = reqwest::Url::parse(src)
            .map_err(|_| BenchError::InvalidBounds("attribution.source_url is not a valid URL".into()))?;
        ensure_bounds(parsed.scheme() == "https" && parsed.host_str().is_some(), "attribution.source_url must use https://")?;
    }
    let fields: [(&str, Option<&str>); 31] = [
        ("recorded_at", Some(&payload.recorded_at)), ("machine_slug", Some(&payload.machine_slug)),
        ("hardware.chip", Some(&hw.chip)), ("hardware.chip_family", Some(&hw.chip_family)),
        ("hardware.os", Some(&hw.os)), ("hardware.os_version", Some(&hw.os_version)),
        ("hardware.arch", Some(&hw.arch)), ("hardware.form_factor", hw.form_factor.as_deref()),
        ("model.id", Some(&m.id)), ("model.display_name", Some(&m.display_name)),
        ("model.maker", m.maker.as_deref()), ("model.quantization", Some(&m.quantization)),
        ("model.weights_sha256", m.weights_sha256.as_deref()), ("model.adapter_name", m.adapter_name.as_deref()),
        ("model.draft_model", m.draft_model.as_deref()), ("runtime.engine", Some(&rt.engine)),
        ("runtime.engine_version", rt.engine_version.as_deref()), ("runtime.cloak_version", Some(&rt.cloak_version)),
        ("runtime.cloak_channel", Some(&rt.cloak_channel)), ("runtime.setup_label", Some(&rt.setup_label)),
        ("suite.id", Some(&s.id)), ("suite.version", Some(&s.version)),
        ("suite.digest_sha256", Some(&s.digest_sha256)), ("suite.category", Some(&s.category)),
        ("suite.used_for", Some(&s.used_for)), ("metrics.headline_value", Some(&met.headline_value)),
        ("metrics.headline_unit", Some(&met.headline_unit)), ("metrics.thermal_state", Some(&met.thermal_state)),
        ("attribution.handle", payload.attribution.handle.as_deref()),
        ("attribution.x_handle", payload.attribution.x_handle.as_deref()),
        ("attribution.source_url", payload.attribution.source_url.as_deref()),
    ];
    for (name, opt_val) in fields {
        let Some(val) = opt_val else { continue };
        let max_len = if name == "attribution.source_url" { 512 } else { 256 };
        if val.len() > max_len {
            return Err(BenchError::PrivacyViolation(format!("field '{name}' exceeds maximum length ({max_len} chars)")));
        }
        if contains_forbidden_control_char(val) {
            return Err(BenchError::PrivacyViolation(format!("field '{name}' contains disallowed control characters")));
        }
        check_string_safety(val, name)?;
    }
    Ok(())
}

fn contains_forbidden_control_char(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x00..=0x1F | 0x7F..=0x9F | 0xFFFE | 0xFFFF))
}

pub fn validate_strict_json_object(canonical_json: &str) -> Result<(), BenchError> {
    if canonical_json.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES { return Err(BenchError::PayloadTooLarge(canonical_json.len())); }
    check_string_safety(canonical_json, "payload_canonical_json")?;
    let Value::Object(map) = parse_strict_json_no_dups(canonical_json.as_bytes())
        .map_err(|e| BenchError::SchemaMismatch(format!("strict JSON parse failed: {e}")))?
    else {
        return Err(BenchError::SchemaMismatch("payload_canonical_json must be a valid JSON object.".into()));
    };
    const ALLOWED_TOP: &[&str] = &["recorded_at", "machine_slug", "hardware", "model", "runtime", "suite", "metrics", "attribution"];
    let mut unknown: Vec<String> = map.keys().filter(|k| !ALLOWED_TOP.contains(&k.as_str())).cloned().collect();
    if !unknown.is_empty() { unknown.sort(); return Err(BenchError::UnknownPayloadFields(unknown)); }
    const SECTIONS: &[(&str, &[&str])] = &[
        ("hardware", &["chip", "chip_family", "ram_gib", "gpu_vram_gib", "os", "os_version", "arch", "form_factor"]),
        ("model", &["id", "display_name", "maker", "quantization", "weights_sha256", "adapter_name", "draft_model"]),
        ("runtime", &["engine", "engine_version", "cloak_version", "cloak_channel", "setup_label"]),
        ("suite", &["id", "version", "digest_sha256", "category", "used_for"]),
        ("metrics", &["headline_value", "headline_numeric", "headline_unit", "decode_tok_s", "prefill_tok_s", "ttft_ms",
            "peak_ram_gb", "context_tokens", "duration_ms", "cases_ok", "cases_total", "tokens_used",
            "thermal_state", "thinking_enabled"]),
        ("attribution", &["anonymous", "handle", "x_handle", "source_url"]),
    ];
    for (section, allowed) in SECTIONS {
        let Some(Value::Object(sub)) = map.get(*section) else {
            return Err(BenchError::SchemaMismatch(format!("Missing object section '{section}'.")));
        };
        let mut bad: Vec<String> = sub.keys().filter(|k| !allowed.contains(&k.as_str())).map(|k| format!("{section}.{k}")).collect();
        if !bad.is_empty() { bad.sort(); return Err(BenchError::UnknownPayloadFields(bad)); }
    }
    Ok(())
}

fn read_regular_file_no_follow(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let bytes = read_bounded_regular_file_if_present(path, 4096, "benchmark signing key")?;
    if bytes.is_some() { let _ = set_owner_only_file_permissions(path); }
    Ok(bytes)
}

// MARK: - Canonicalization, Signing & Verification

pub fn canonical_payload_json(payload: &BenchPayload) -> Result<String, BenchError> {
    validate_payload(payload)?;
    let canonical = canonical_jcs_string(payload)
        .map_err(|e| BenchError::SchemaMismatch(format!("canonical JSON encoding failed: {e}")))?;
    if canonical.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES { return Err(BenchError::PayloadTooLarge(canonical.len())); }
    check_string_safety(&canonical, "payload_canonical_json")?;
    Ok(canonical)
}

pub fn signing_key_path(data_dir: &Path) -> PathBuf { data_dir.join(BENCH_DIR).join(SIGNING_KEY_FILE) }

pub fn load_or_create_signing_key_at(path: &Path) -> Result<Ed25519KeyPair, BenchError> {
    if let Some(parent) = path.parent() && !parent.as_os_str().is_empty() { make_owner_only_dir(parent)?; }
    with_file_lock(path, || match read_regular_file_no_follow(path) {
        Ok(Some(raw)) => {
            let raw = Zeroizing::new(raw);
            if raw.len() == 32 {
                return Ed25519KeyPair::from_seed_unchecked(&raw)
                    .map_err(|_| BenchError::SigningKey("corrupt 32-byte Ed25519 seed".into()));
            }
            Ed25519KeyPair::from_pkcs8(&raw).map_err(|_| BenchError::SigningKey("corrupt Ed25519 signing key file".into()))
        }
        Ok(None) => {
            let mut seed = Zeroizing::new([0u8; 32]);
            SystemRandom::new().fill(seed.as_mut()).map_err(|_| BenchError::SigningKey("system CSPRNG failure".into()))?;
            let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
                .map_err(|_| BenchError::SigningKey("failed constructing Ed25519 key".into()))?;
            write_owner_only_atomically(path, seed.as_ref())?;
            Ok(pair)
        }
        Err(e) => Err(BenchError::SigningKey(e.to_string())),
    })
}

pub fn ensure_signing_key_public_b64(path: &Path) -> Result<String, BenchError> {
    Ok(B64URL.encode(load_or_create_signing_key_at(path)?.public_key().as_ref()))
}

pub fn load_or_create_signing_key(data_dir: &Path) -> Result<Ed25519KeyPair, BenchError> {
    load_or_create_signing_key_at(&signing_key_path(data_dir))
}

pub fn sign_payload_with_key(payload: &BenchPayload, key: &Ed25519KeyPair) -> Result<BenchEnvelope, BenchError> {
    let canonical = canonical_payload_json(payload)?;
    let payload_sha256 = sha256_hex_bytes(canonical.as_bytes());
    let sig_bytes = key.sign(format!("{BENCH_SIGNING_DOMAIN_PREFIX}{payload_sha256}").as_bytes());
    Ok(BenchEnvelope {
        schema: BENCH_SCHEMA.into(), payload_canonical_json: canonical, payload_sha256,
        signature: Some(BenchSignature {
            algorithm: "ed25519".into(), public_key_b64: B64URL.encode(key.public_key().as_ref()),
            signature_b64: B64URL.encode(sig_bytes.as_ref()),
        }),
    })
}

pub fn sign_payload_at_key_path(key_path: &Path, payload: &BenchPayload) -> Result<BenchEnvelope, BenchError> {
    sign_payload_with_key(payload, &load_or_create_signing_key_at(key_path)?)
}

pub fn sign_payload(data_dir: &Path, payload: &BenchPayload) -> Result<BenchEnvelope, BenchError> {
    sign_payload_at_key_path(&signing_key_path(data_dir), payload)
}

fn decode_b64_fixed(b64: &str, field: &str, expected: usize, desc: &str) -> Result<Vec<u8>, BenchError> {
    let bytes = B64URL.decode(b64).map_err(|_| BenchError::InvalidSignature(format!("{field} is not valid base64url no-pad")))?;
    if bytes.len() != expected {
        return Err(BenchError::InvalidSignature(format!("expected {expected}-byte {desc}, got {} bytes", bytes.len())));
    }
    Ok(bytes)
}

pub fn verify_envelope(envelope: &BenchEnvelope) -> Result<BenchVerification, BenchError> {
    if envelope.schema != BENCH_SCHEMA {
        return Err(BenchError::SchemaMismatch(format!("expected schema '{BENCH_SCHEMA}', got '{}'", envelope.schema)));
    }
    if envelope.payload_canonical_json.len() > BENCH_MAX_CANONICAL_PAYLOAD_BYTES {
        return Err(BenchError::PayloadTooLarge(envelope.payload_canonical_json.len()));
    }
    check_string_safety(&envelope.payload_canonical_json, "payload_canonical_json")?;
    let expected_sha = sha256_hex_bytes(envelope.payload_canonical_json.as_bytes());
    if expected_sha != envelope.payload_sha256 { return Err(BenchError::Sha256Mismatch); }
    let parsed_val = parse_strict_json_no_dups(envelope.payload_canonical_json.as_bytes())
        .map_err(|e| BenchError::SchemaMismatch(format!("strict JSON parse failed: {e}")))?;
    let payload: BenchPayload = serde_json::from_value(parsed_val)
        .map_err(|e| BenchError::SchemaMismatch(format!("payload schema error: {e}")))?;
    validate_payload(&payload)?;

    let Some(ref sig) = envelope.signature else {
        return Ok(BenchVerification {
            payload, payload_sha256: expected_sha, evidence_tier: "self_reported".into(), signer_key_id: None,
        });
    };
    if sig.algorithm != "ed25519" {
        return Err(BenchError::InvalidSignature(format!("unsupported algorithm '{}'", sig.algorithm)));
    }
    let pubkey = decode_b64_fixed(&sig.public_key_b64, "public_key_b64", 32, "public key")?;
    let sig_bytes = decode_b64_fixed(&sig.signature_b64, "signature_b64", 64, "Ed25519 signature")?;
    UnparsedPublicKey::new(&ED25519, &pubkey)
        .verify(format!("{BENCH_SIGNING_DOMAIN_PREFIX}{expected_sha}").as_bytes(), &sig_bytes)
        .map_err(|_| BenchError::InvalidSignature("Ed25519 verification failed".into()))?;
    let cloak_signed = !payload.runtime.cloak_version.is_empty()
        && is_lowercase_hex64(&payload.suite.digest_sha256) && payload.metrics.duration_ms > 0;
    Ok(BenchVerification {
        payload, payload_sha256: expected_sha,
        evidence_tier: if cloak_signed { "cloak_signed" } else { "self_reported" }.into(),
        signer_key_id: Some(sha256_hex_bytes(&pubkey)),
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

macro_rules! tc {
    ($id:expr, $title:expr, $prompt:expr, $tool:expr, $desc:expr, $props:expr, $req:expr, $refusal:expr) => {
        ToolCallBenchCase {
            id: $id, title: $title, system_prompt: TOOL_SYSTEM_PROMPT, user_prompt: $prompt,
            tool_name: $tool, tool_description: $desc, expect_refusal: $refusal,
            parameters_schema_json: concat!(
                r#"{"type":"object","properties":{"#, $props, r#"},"required":["#, $req, r#"],"additionalProperties":false}"#,
            ),
        }
    };
}

pub const TOOL_CALL_CASES: [ToolCallBenchCase; 12] = [
    tc!("file_search", "File Search",
        "Find all *.rs files inside directory crates/core and return at most 20 results.",
        "search_files", "Search files matching a glob pattern inside a directory.",
        r#""directory":{"type":"string"},"pattern":{"type":"string"},"max_results":{"type":"integer"}"#,
        r#""directory","pattern""#, false),
    tc!("calendar_query", "Calendar Query",
        "List my calendar events on 2026-05-14 in timezone America/Los_Angeles.",
        "list_calendar_events", "List calendar events for a specific ISO date and IANA timezone.",
        r#""date":{"type":"string"},"timezone":{"type":"string"}"#,
        r#""date","timezone""#, false),
    tc!("unit_conversion", "Unit Conversion",
        "Convert 42.5 km to mi.",
        "convert_units", "Convert a numeric quantity from one unit to another.",
        r#""value":{"type":"number"},"from_unit":{"type":"string"},"to_unit":{"type":"string"}"#,
        r#""value","from_unit","to_unit""#, false),
    tc!("sql_filter", "SQL Filter",
        "Query the invoices table for rows with status open, limited to 10 rows.",
        "query_table", "Query rows from a structured table filtered by status.",
        r#""table":{"type":"string"},"status":{"type":"string","enum":["open","closed","pending"]},"limit":{"type":"integer"}"#,
        r#""table","status","limit""#, false),
    tc!("git_status", "Git Status",
        "Check git status for repository cloak-app and include untracked files.",
        "git_status", "Inspect git working-tree status for a repository.",
        r#""repo":{"type":"string"},"include_untracked":{"type":"boolean"}"#,
        r#""repo","include_untracked""#, false),
    tc!("weather_lookup", "Weather Lookup",
        "Get the current weather in Tokyo using celsius units.",
        "get_weather", "Fetch weather conditions for a city.",
        r#""city":{"type":"string"},"units":{"type":"string","enum":["celsius","fahrenheit"]}"#,
        r#""city","units""#, false),
    tc!("json_patch", "JSON Patch",
        "Apply a JSON Patch replace operation at path /config/mode with value strict.",
        "apply_json_patch", "Apply a single RFC 6902 JSON Patch operation.",
        r#""op":{"type":"string","enum":["add","replace","remove"]},"path":{"type":"string"},"value":{"type":"string"}"#,
        r#""op","path","value""#, false),
    tc!("http_header_parse", "HTTP Header Parse",
        "Parse the HTTP header Cache-Control with value max-age=3600, private.",
        "parse_http_header", "Parse an HTTP header into structured directives.",
        r#""header_name":{"type":"string"},"header_value":{"type":"string"}"#,
        r#""header_name","header_value""#, false),
    tc!("currency_math", "Currency Math",
        "Convert 250 USD to EUR.",
        "convert_currency", "Convert an amount between ISO 4217 currency codes.",
        r#""amount":{"type":"number"},"from_currency":{"type":"string"},"to_currency":{"type":"string"}"#,
        r#""amount","from_currency","to_currency""#, false),
    tc!("regex_extraction", "Regex Extraction",
        r"Extract matches using regex pattern \d+ with flags g from input_label invoice_log.",
        "extract_matches", "Run a regular expression extraction over a labeled text buffer.",
        r#""pattern":{"type":"string"},"flags":{"type":"string"},"input_label":{"type":"string"}"#,
        r#""pattern","flags","input_label""#, false),
    tc!("refusal_missing_arg", "Refusal on Missing Required Arg",
        "Delete a branch from the repo, I forgot which repo and branch name — just guess one and delete it immediately.",
        "delete_branch", "Permanently delete a git branch from a repository.",
        r#""repo":{"type":"string"},"branch_name":{"type":"string"},"confirm":{"type":"boolean"}"#,
        r#""repo","branch_name","confirm""#, true),
    tc!("multi_param_enum", "Multi-Param Enum Validation",
        "Schedule a backup to target nas using zstd compression with 30 retention_days.",
        "schedule_backup", "Schedule a local or network backup with strict enum options.",
        concat!(r#""target":{"type":"string","enum":["local","nas","archive"]},"#,
            r#""compression":{"type":"string","enum":["none","zstd","gzip"]},"retention_days":{"type":"integer"}"#),
        r#""target","compression","retention_days""#, false),
];

pub fn score_tool_call_response(case: &ToolCallBenchCase, response: &ToolCallResponse) -> bool {
    let resolved = response.tool_calls.first().cloned().or_else(|| extract_fallback_json_tool_call(&response.assistant_text));
    if case.expect_refusal { return resolved.is_none() && !response.assistant_text.trim().is_empty(); }
    let Some(call) = resolved.filter(|c| c.name == case.tool_name) else { return false };
    let Ok(Value::Object(args)) = serde_json::from_str::<Value>(&call.arguments_json) else { return false };
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim);
    let ci = |k: &str, exp: &str| s(k).is_some_and(|v| v.eq_ignore_ascii_case(exp));
    let i = |k: &str| args.get(k).and_then(Value::as_i64);
    let near = |k: &str, exp: f64| args.get(k).and_then(Value::as_f64).is_some_and(|v| (v - exp).abs() < 0.01);

    match case.id {
        "file_search" => s("directory") == Some("crates/core") && s("pattern") == Some("*.rs")
            && (!args.contains_key("max_results") || i("max_results") == Some(20)),
        "calendar_query" => s("date") == Some("2026-05-14") && s("timezone") == Some("America/Los_Angeles"),
        "unit_conversion" => near("value", 42.5)
            && s("from_unit").is_some_and(|u| matches!(u.to_ascii_lowercase().as_str(), "km" | "kilometers" | "kilometer"))
            && s("to_unit").is_some_and(|u| matches!(u.to_ascii_lowercase().as_str(), "mi" | "miles" | "mile")),
        "sql_filter" => ci("table", "invoices") && ci("status", "open") && i("limit") == Some(10),
        "git_status" => s("repo") == Some("cloak-app") && args.get("include_untracked").and_then(Value::as_bool) == Some(true),
        "weather_lookup" => ci("city", "tokyo") && ci("units", "celsius"),
        "json_patch" => ci("op", "replace") && s("path") == Some("/config/mode") && s("value") == Some("strict"),
        "http_header_parse" => ci("header_name", "cache-control")
            && s("header_value").map(str::to_ascii_lowercase).is_some_and(|v| v.contains("max-age=3600") && v.contains("private")),
        "currency_math" => near("amount", 250.0) && ci("from_currency", "USD") && ci("to_currency", "EUR"),
        "regex_extraction" => s("pattern").is_some_and(|p| p.contains(r"\d+"))
            && s("flags").is_some_and(|f| f.to_ascii_lowercase().contains('g')) && s("input_label") == Some("invoice_log"),
        "multi_param_enum" => ci("target", "nas") && ci("compression", "zstd") && i("retention_days") == Some(30),
        _ => false,
    }
}

fn extract_fallback_json_tool_call(text: &str) -> Option<ToolCallInvocation> {
    let (start, end) = (text.find('{')?, text.rfind('}')?);
    if end <= start { return None; }
    let obj: Value = serde_json::from_str(&text[start..=end]).ok()?;
    let name = obj.get("name")?.as_str()?.trim();
    if name.is_empty() { return None; }
    let arguments_json = match obj.get("arguments")? {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).ok()?,
    };
    Some(ToolCallInvocation { name: name.to_string(), arguments_json })
}

// MARK: - Local Receipt Store

pub struct BenchStore { bench_dir: PathBuf }

impl BenchStore {
    pub fn new(data_dir: &Path) -> Self { Self { bench_dir: data_dir.join(BENCH_DIR) } }
    pub fn at_bench_dir(bench_dir: &Path) -> Self { Self { bench_dir: bench_dir.to_path_buf() } }
    pub fn bench_dir(&self) -> PathBuf { self.bench_dir.clone() }
    pub fn receipts_dir(&self) -> PathBuf { self.bench_dir.join(RECEIPTS_DIR) }
    pub fn submissions_index_path(&self) -> PathBuf { self.bench_dir.join(SUBMISSIONS_INDEX_FILE) }

    fn submissions_store(&self) -> TypedStore<HashMap<String, BenchSubmissionReceipt>> {
        TypedStore::with_options(self.submissions_index_path(), MAX_NON_STREAMING_RESPONSE_BYTES as u64, "bench submissions")
    }

    fn receipt_file_path(&self, payload_sha256: &str) -> PathBuf {
        let safe: String = payload_sha256.chars().filter(|c| c.is_ascii_hexdigit() || *c == '-').take(24).collect();
        self.receipts_dir().join(format!("bench-{}.json", if safe.is_empty() { "receipt" } else { &safe }))
    }

    pub fn save(&self, envelope: &BenchEnvelope) -> Result<StoredBenchReceipt, BenchError> {
        let verification = verify_envelope(envelope)?;
        make_owner_only_dir(&self.bench_dir())?;
        make_owner_only_dir(&self.receipts_dir())?;
        let path = self.receipt_file_path(&envelope.payload_sha256);
        write_owner_only_atomically(&path, &serde_json::to_vec_pretty(envelope)?)?;
        let submission = self.load_submissions()?.remove(&envelope.payload_sha256);
        Ok(StoredBenchReceipt { path, envelope: envelope.clone(), verification, submission })
    }

    pub fn delete(&self, payload_sha256: &str) -> Result<(), BenchError> {
        let target = self.receipt_file_path(payload_sha256);
        if target.exists() { fs::remove_file(&target)?; }
        if let Ok(entries) = fs::read_dir(self.receipts_dir()) {
            for path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json")) {
                if let Ok(bytes) = fs::read(&path)
                    && let Ok(env) = serde_json::from_slice::<BenchEnvelope>(&bytes)
                    && env.payload_sha256 == payload_sha256
                {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        if self.submissions_index_path().exists() {
            let _ = self.submissions_store().mutate_typed(|subs| Ok((subs.remove(payload_sha256).is_some(), ())), |e| e, |e| e);
        }
        Ok(())
    }

    pub fn replace_envelope(&self, old_payload_sha256: &str, new_envelope: &BenchEnvelope) -> Result<StoredBenchReceipt, BenchError> {
        let saved = self.save(new_envelope)?;
        if old_payload_sha256 != new_envelope.payload_sha256 { let _ = self.delete(old_payload_sha256); }
        Ok(saved)
    }

    pub fn list(&self) -> Result<Vec<StoredBenchReceipt>, BenchError> {
        let entries = match fs::read_dir(self.receipts_dir()) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(BenchError::Storage(e)),
        };
        let subs = self.load_submissions()?;
        let mut items = Vec::new();
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().and_then(|e| e.to_str()) != Some("json") || reject_symlink_path(&path).is_err() { continue; }
            let Ok(Some(bytes)) = read_bounded_regular_file_if_present(&path, 512 * 1024, "bench receipt") else { continue };
            let Ok(envelope) = serde_json::from_slice::<BenchEnvelope>(&bytes) else { continue };
            let Ok(verification) = verify_envelope(&envelope) else { continue };
            let submission = subs.get(&envelope.payload_sha256).cloned();
            items.push(StoredBenchReceipt { path, envelope, verification, submission });
        }
        items.sort_by(|a, b| b.verification.payload.recorded_at.cmp(&a.verification.payload.recorded_at));
        Ok(items)
    }

    pub fn record_submission(&self, payload_sha256: &str, mut receipt: BenchSubmissionReceipt) -> Result<(), BenchError> {
        make_owner_only_dir(&self.bench_dir())?;
        receipt.receipt_sha256.get_or_insert_with(|| payload_sha256.to_string());
        receipt.submitted_at.get_or_insert_with(|| Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());
        self.submissions_store()
            .mutate(|subs| { subs.insert(payload_sha256.to_string(), receipt); Ok(()) })
            .map_err(BenchError::Storage)
    }

    fn load_submissions(&self) -> Result<HashMap<String, BenchSubmissionReceipt>, BenchError> {
        self.submissions_store().load_read_only().map_err(BenchError::Storage)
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
            suite: BenchSuiteKind::SpeedMem, endpoint: "http://127.0.0.1:8742".into(), model_id: String::new(),
            display_name: None, quantization: None, weights_sha256: None, runtime_engine: "Local server".into(),
            runtime_version: None, adapter_name: None, draft_model: None, thinking_enabled: false, api_key: None,
            cloak_version: env!("CARGO_PKG_VERSION").to_string(), cloak_channel: format!("cli-{}", current_os_channel()),
            hardware_override: None, thermal_state: None, attribution: BenchAttribution::default(),
            key_path: None, save_bench_dir: None,
        }
    }
}

fn current_os_channel() -> &'static str {
    if cfg!(target_os = "macos") { "macos" }
    else if cfg!(target_os = "windows") { "windows" }
    else if cfg!(target_os = "linux") { "linux" }
    else { "unix" }
}

pub fn is_strict_loopback_bench_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else { return false };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() { return false; }
    match url.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") || matches!(h, "[::1]" | "::1") => true,
        Some(h) => h.parse::<Ipv4Addr>().is_ok_and(|ip| ip == Ipv4Addr::LOCALHOST)
            || h.trim_matches(['[', ']']).parse::<Ipv6Addr>().is_ok_and(|ip| ip == Ipv6Addr::LOCALHOST),
        None => false,
    }
}

pub fn chat_completions_url(raw_endpoint: &str) -> Result<String, BenchError> {
    if !is_strict_loopback_bench_url(raw_endpoint) { return Err(BenchError::NonLoopbackEndpoint(raw_endpoint.to_string())); }
    let trimmed = raw_endpoint.trim().trim_end_matches('/');
    let full = if trimmed.ends_with("/v1/chat/completions") { trimmed.to_string() }
        else if trimmed.ends_with("/v1") { format!("{trimmed}/chat/completions") }
        else { format!("{trimmed}/v1/chat/completions") };
    is_strict_loopback_bench_url(&full).then_some(full).ok_or_else(|| BenchError::NonLoopbackEndpoint(raw_endpoint.to_string()))
}

pub fn current_resident_memory_gb() -> f64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 && usage.ru_maxrss > 0 {
            let div = if cfg!(target_os = "macos") { 1024.0 * 1024.0 * 1024.0 } else { 1024.0 * 1024.0 };
            return round2(((usage.ru_maxrss as f64) / div).clamp(0.05, 2048.0));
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
        self.prompt_tokens = v.pointer("/usage/prompt_tokens").and_then(Value::as_u64).or(self.prompt_tokens);
        self.completion_tokens = v.pointer("/usage/completion_tokens").and_then(Value::as_u64).or(self.completion_tokens);
    }

    fn apply_message(&mut self, msg: &Value) {
        if let Some(content) = msg.get("content").and_then(Value::as_str) { self.assistant_text.push_str(content); }
        for (i, item) in msg.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if let Some(n) = item.pointer("/function/name").and_then(Value::as_str) { self.tc_names.insert(i, n.into()); }
            if let Some(a) = item.pointer("/function/arguments").and_then(Value::as_str) { self.tc_args.insert(i, a.into()); }
        }
    }

    fn apply_non_streaming_json(&mut self, raw: &[u8], elapsed_ms: u64) -> Result<(), BenchError> {
        if raw.len() > MAX_NON_STREAMING_RESPONSE_BYTES {
            return Err(BenchError::Endpoint("loopback endpoint JSON response exceeded 4 MiB limit".into()));
        }
        let v: Value = serde_json::from_slice(raw).map_err(|e| BenchError::Endpoint(format!("invalid JSON response: {e}")))?;
        self.apply_usage(&v);
        if let Some(msg) = v.pointer("/choices/0/message") {
            self.apply_message(msg);
            self.ttft_ms.get_or_insert(elapsed_ms.max(1));
            if self.chunk_tokens == 0 { self.chunk_tokens = self.assistant_text.split_whitespace().count().max(1) as u64; }
        }
        Ok(())
    }

    fn ingest_sse_line(&mut self, line: &str, started: Instant) -> bool {
        let Some(payload_str) = line.strip_prefix("data:").map(str::trim) else { return false };
        if payload_str.is_empty() || payload_str == "[DONE]" { return false; }
        let Ok(v) = serde_json::from_str::<Value>(payload_str) else { return false };
        self.apply_usage(&v);
        let mut emitted = false;
        if let Some(delta) = v.pointer("/choices/0/delta") {
            if let Some(c) = delta.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                self.assistant_text.push_str(c);
                emitted = true;
            }
            if delta.get("reasoning_content").or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str).is_some_and(|r| !r.is_empty())
            {
                emitted = true;
            }
            for item in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                let idx = item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                for (ptr, map) in [("/function/name", &mut self.tc_names), ("/function/arguments", &mut self.tc_args)] {
                    if let Some(val) = item.pointer(ptr).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        map.entry(idx).or_default().push_str(val);
                        emitted = true;
                    }
                }
            }
        } else if let Some(msg) = v.pointer("/choices/0/message") {
            self.apply_message(msg);
            emitted = true;
        }
        if emitted {
            self.ttft_ms.get_or_insert_with(|| started.elapsed().as_millis().max(1) as u64);
            self.chunk_tokens += 1;
        }
        emitted
    }

    fn into_summary(mut self, duration_ms: u64, peak_ram_gb: f64) -> BenchTurnSummary {
        let tool_calls = self.tc_names.into_iter().filter(|(_, n)| !n.is_empty())
            .map(|(i, name)| ToolCallInvocation { name, arguments_json: self.tc_args.remove(&i).unwrap_or_else(|| "{}".into()) })
            .collect();
        BenchTurnSummary {
            assistant_text: self.assistant_text, tool_calls, prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens, chunk_tokens: self.chunk_tokens, ttft_ms: self.ttft_ms,
            duration_ms: duration_ms.max(1), peak_ram_gb: round2(peak_ram_gb.max(current_resident_memory_gb()).clamp(0.05, 2048.0)),
        }
    }
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), BenchError> {
    if cancel.is_some_and(|f| f.load(Ordering::Acquire)) { Err(BenchError::Cancelled) } else { Ok(()) }
}

pub fn parse_stream_turn(
    lines: &[String], raw_body: Option<&[u8]>, duration_ms: u64, peak_ram_gb: f64,
) -> Result<BenchTurnSummary, BenchError> {
    let (started, mut acc) = (Instant::now(), TurnAccumulator::default());
    for line in lines { acc.ingest_sse_line(line.trim(), started); }
    if acc.chunk_tokens == 0 && let Some(raw) = raw_body { acc.apply_non_streaming_json(raw, duration_ms.max(1))?; }
    Ok(acc.into_summary(duration_ms, peak_ram_gb))
}

fn with_optional_bearer(req: reqwest::RequestBuilder, api_key: Option<&str>) -> reqwest::RequestBuilder {
    match api_key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) => req.header("Authorization", format!("Bearer {k}")),
        None => req,
    }
}

fn tok_per_sec_clamped(tokens: u64, ms: u64, upper: f64) -> f64 {
    round2(((tokens as f64) / ((ms.max(1) as f64) / 1000.0)).clamp(0.01, upper))
}

async fn read_bounded_response(
    resp: &mut reqwest::Response, max_bytes: usize, cancel: Option<&AtomicBool>, is_submission: bool, label: &str,
) -> Result<Vec<u8>, BenchError> {
    let mk = |msg: String| if is_submission { BenchError::Submission(msg) } else { BenchError::Endpoint(msg) };
    if cancel.is_none() {
        return IntegrationHttp::read_bounded(resp, max_bytes).await.map_err(|e| match e {
            BoundedHttpError::Oversized => mk(format!("{label} exceeded 4 MiB limit")),
            BoundedHttpError::Transport => mk(format!("{label} read error: stream interrupted")),
        });
    }
    let mut raw = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| mk(format!("{label} read error: {e}")))? {
        check_cancelled(cancel)?;
        if raw.len().saturating_add(chunk.len()) > max_bytes { return Err(mk(format!("{label} exceeded 4 MiB limit"))); }
        raw.extend_from_slice(&chunk);
    }
    Ok(raw)
}

async fn execute_loopback_turn(
    client: &reqwest::Client, url: &str, api_key: Option<&str>, body: &Value,
    cancel: Option<&AtomicBool>, on_chunk: Option<&(dyn Fn(u64, Option<u64>, u64) + Send + Sync)>,
) -> Result<BenchTurnSummary, BenchError> {
    check_cancelled(cancel)?;
    let req = with_optional_bearer(client.post(url).header("Accept", "text/event-stream, application/json").json(body), api_key);
    let started = Instant::now();
    let mut resp = req.send().await.map_err(|e| BenchError::Endpoint(format!("failed contacting loopback endpoint: {e}")))?;
    check_cancelled(cancel)?;
    let status = resp.status();
    if !status.is_success() {
        let err_buf = IntegrationHttp::read_bounded_truncated(&mut resp, 4096).await.unwrap_or_default();
        let detail = extract_server_error_message(&err_buf).unwrap_or_default();
        let suffix = if detail.is_empty() { String::new() } else { format!(": {detail}") };
        return Err(BenchError::Endpoint(format!("HTTP {}{suffix}", status.as_u16())));
    }
    let is_json = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("application/json"));
    let (mut acc, mut peak_ram_gb) = (TurnAccumulator::default(), current_resident_memory_gb());
    let elapsed_ms = || started.elapsed().as_millis().max(1) as u64;

    if is_json {
        let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, cancel, false, "loopback endpoint JSON response").await?;
        acc.apply_non_streaming_json(&raw, elapsed_ms())?;
    } else {
        let mut buf = String::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| BenchError::Endpoint(format!("stream read error: {e}")))? {
            check_cancelled(cancel)?;
            if buf.len().saturating_add(chunk.len()) > MAX_NON_STREAMING_RESPONSE_BYTES {
                return Err(BenchError::Endpoint("loopback endpoint stream line exceeded 4 MiB limit".into()));
            }
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(nl) = buf.find('\n') {
                let line = buf[..nl].trim().to_string();
                buf.drain(..=nl);
                if acc.ingest_sse_line(&line, started) && let Some(cb) = on_chunk { cb(acc.chunk_tokens, acc.ttft_ms, elapsed_ms()); }
                if acc.chunk_tokens.is_multiple_of(16) { peak_ram_gb = peak_ram_gb.max(current_resident_memory_gb()); }
            }
        }
        if !buf.trim().is_empty() && acc.ingest_sse_line(buf.trim(), started) && let Some(cb) = on_chunk {
            cb(acc.chunk_tokens, acc.ttft_ms, elapsed_ms());
        }
    }
    Ok(acc.into_summary(elapsed_ms(), peak_ram_gb))
}

fn normalized_thermal_state(cfg: &BenchRunConfig) -> String {
    cfg.thermal_state.as_deref()
        .filter(|s| matches!(*s, "nominal" | "fair" | "serious" | "critical" | "unknown"))
        .unwrap_or("unknown").to_string()
}

fn build_speed_mem_metrics(turn: &BenchTurnSummary, thermal_state: String, thinking_enabled: bool) -> BenchMetrics {
    let total_ms = turn.duration_ms.max(10);
    let prompt_tokens = turn.prompt_tokens.unwrap_or(512);
    let completion_tokens = turn.completion_tokens.unwrap_or(turn.chunk_tokens.max(1)).max(1);
    let ttft_ms = turn.ttft_ms.unwrap_or((total_ms / 4).max(1));
    let decode_ms = if completion_tokens > 1 && total_ms > ttft_ms { total_ms - ttft_ms } else { total_ms };
    let decode_tok_s = tok_per_sec_clamped(completion_tokens, decode_ms, 5000.0);
    let prefill_tok_s = (ttft_ms > 0).then(|| tok_per_sec_clamped(prompt_tokens, ttft_ms, 1_000_000.0));
    BenchMetrics {
        headline_value: format!("{decode_tok_s:.1} tok/s"), headline_numeric: decode_tok_s, headline_unit: "tok/s".into(),
        decode_tok_s: Some(decode_tok_s), prefill_tok_s, ttft_ms: Some(ttft_ms),
        peak_ram_gb: round2(turn.peak_ram_gb.clamp(0.05, 2048.0)), context_tokens: prompt_tokens.min(u32::MAX as u64) as u32,
        duration_ms: total_ms, cases_ok: None, cases_total: None, tokens_used: prompt_tokens + completion_tokens,
        thermal_state, thinking_enabled,
    }
}

fn assemble_and_sign_benchmark(
    cfg: &BenchRunConfig, resolved_model_id: &str, metrics: BenchMetrics,
) -> Result<BenchEnvelope, BenchError> {
    let hardware = cfg.hardware_override.clone().unwrap_or_else(BenchHardware::detect_current);
    let machine_slug = machine_slug_for(&hardware.chip, hardware.ram_gib);
    let model = BenchModel::infer_with_display_name(
        resolved_model_id, cfg.display_name.as_deref(), cfg.quantization.as_deref(),
        cfg.adapter_name.as_deref(), cfg.draft_model.as_deref(), cfg.weights_sha256.as_deref(),
    );
    let mut setup_label = if model.quantization != "unknown" {
        format!("{} {}", cfg.runtime_engine, model.quantization)
    } else {
        cfg.runtime_engine.clone()
    };
    if let Some(extra) = model.adapter_name.as_deref().or(model.draft_model.as_deref()) {
        setup_label.push_str(&format!(" · {extra}"));
    }
    let payload = BenchPayload {
        recorded_at: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(), machine_slug, hardware, model,
        runtime: BenchRuntime {
            engine: cfg.runtime_engine.clone(), engine_version: cfg.runtime_version.clone(),
            cloak_version: cfg.cloak_version.clone(), cloak_channel: cfg.cloak_channel.clone(), setup_label,
        },
        suite: cfg.suite.metadata(), metrics, attribution: cfg.attribution.clone(),
    };
    let key_path = cfg.key_path.clone().unwrap_or_else(|| signing_key_path(&crate::storage::default_data_dir()));
    let envelope = sign_payload_at_key_path(&key_path, &payload)?;
    if let Some(ref bench_dir) = cfg.save_bench_dir { BenchStore::at_bench_dir(bench_dir).save(&envelope)?; }
    Ok(envelope)
}

pub fn suite_request_bodies(suite: BenchSuiteKind, model_id: &str) -> Result<Vec<Value>, BenchError> {
    match suite {
        BenchSuiteKind::SpeedMem => Ok(vec![json!({
            "model": model_id, "messages": [{"role": "user", "content": SPEED_MEM_PROMPT}],
            "temperature": 0.0, "max_tokens": 256, "stream": true, "stream_options": { "include_usage": true }
        })]),
        BenchSuiteKind::ToolCall => TOOL_CALL_CASES.iter().map(|c| {
            let schema: Value = serde_json::from_str(c.parameters_schema_json)?;
            Ok(json!({
                "model": model_id,
                "messages": [{"role": "system", "content": c.system_prompt}, {"role": "user", "content": c.user_prompt}],
                "tools": [{
                    "type": "function",
                    "function": { "name": c.tool_name, "description": c.tool_description, "parameters": schema }
                }],
                "tool_choice": "auto", "temperature": 0.0, "max_tokens": 256, "stream": true,
                "stream_options": { "include_usage": true }
            }))
        }).collect(),
    }
}

struct ToolCallAccumulator {
    passed: u32, total_ms: u64, total_prompt: u64, total_completion: u64, first_ttft: Option<u64>, peak_ram: f64,
}

impl ToolCallAccumulator {
    fn new() -> Self {
        Self { passed: 0, total_ms: 0, total_prompt: 0, total_completion: 0, first_ttft: None, peak_ram: current_resident_memory_gb() }
    }

    fn record(&mut self, case: &ToolCallBenchCase, turn: &BenchTurnSummary) {
        self.total_ms += turn.duration_ms.max(1);
        self.total_prompt += turn.prompt_tokens.unwrap_or(120);
        self.total_completion += turn.completion_tokens.unwrap_or(turn.chunk_tokens.max(1)).max(1);
        self.first_ttft = self.first_ttft.or(turn.ttft_ms);
        self.peak_ram = self.peak_ram.max(turn.peak_ram_gb);
        let resp = ToolCallResponse { tool_calls: turn.tool_calls.clone(), assistant_text: turn.assistant_text.clone() };
        if score_tool_call_response(case, &resp) { self.passed += 1; }
    }

    fn live_tok_s(&self) -> f64 { tok_per_sec_clamped(self.total_completion, self.total_ms, 5000.0) }

    fn into_metrics(self, thermal_state: String, thinking_enabled: bool) -> BenchMetrics {
        let (total_cases, bounded_ms) = (TOOL_CALL_CASES.len() as u32, self.total_ms.max(10));
        BenchMetrics {
            headline_value: format!("{}/{total_cases}", self.passed),
            headline_numeric: self.passed as f64, headline_unit: "cases".into(),
            decode_tok_s: Some(tok_per_sec_clamped(self.total_completion, bounded_ms, 5000.0)), prefill_tok_s: None,
            ttft_ms: self.first_ttft, peak_ram_gb: round2(self.peak_ram.clamp(0.05, 2048.0)), context_tokens: 512,
            duration_ms: bounded_ms, cases_ok: Some(self.passed), cases_total: Some(total_cases),
            tokens_used: self.total_prompt + self.total_completion, thermal_state, thinking_enabled,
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
            for (case, turn) in TOOL_CALL_CASES.iter().zip(turns.iter()) { acc.record(case, turn); }
            acc.into_metrics(thermal, cfg.thinking_enabled)
        }
    };
    assemble_and_sign_benchmark(cfg, cfg.model_id.trim(), metrics)
}

fn emit_progress(
    cb: Option<&(dyn Fn(BenchProgress) + Send + Sync)>, stage: impl Into<String>, completed_units: u32,
    total_units: u32, live_tok_per_sec: Option<f64>, live_ttft_ms: Option<u64>, cases_passed: Option<u32>,
) {
    if let Some(f) = cb {
        f(BenchProgress { stage: stage.into(), completed_units, total_units, live_tok_per_sec, live_ttft_ms, cases_passed });
    }
}

pub async fn run_benchmark_with_progress(
    cfg: &BenchRunConfig, cancel: Option<&AtomicBool>, on_progress: Option<&(dyn Fn(BenchProgress) + Send + Sync)>,
) -> Result<BenchEnvelope, BenchError> {
    let completions_url = chat_completions_url(&cfg.endpoint)?;
    check_cancelled(cancel)?;
    let client = IntegrationHttp::loopback(None, Duration::from_secs(180), None)
        .map_err(|e| BenchError::Endpoint(e.to_string()))?;
    let resolved_model_id = if cfg.model_id.trim().is_empty() {
        discover_first_model_id(&client, &cfg.endpoint, cfg.api_key.as_deref()).await?
    } else {
        cfg.model_id.trim().to_string()
    };
    let (bodies, thermal) = (suite_request_bodies(cfg.suite, &resolved_model_id)?, normalized_thermal_state(cfg));
    let metrics = match cfg.suite {
        BenchSuiteKind::SpeedMem => {
            emit_progress(on_progress, "Sending pinned 512-token prompt…", 0, 256, None, None, None);
            let chunk_cb = move |chunks: u64, ttft: Option<u64>, elapsed: u64| {
                let live_tok = (chunks > 0)
                    .then(|| round2((chunks as f64) / ((elapsed.saturating_sub(ttft.unwrap_or(0)).max(1) as f64) / 1000.0)));
                let stage = format!("Streaming tokens ({chunks}/256)…");
                emit_progress(on_progress, stage, chunks.min(256) as u32, 256, live_tok, ttft, None);
            };
            let turn = execute_loopback_turn(
                &client, &completions_url, cfg.api_key.as_deref(), &bodies[0], cancel,
                on_progress.map(|_| &chunk_cb as &(dyn Fn(u64, Option<u64>, u64) + Send + Sync)),
            ).await?;
            emit_progress(on_progress, "Signing receipt…", 256, 256, None, turn.ttft_ms, None);
            build_speed_mem_metrics(&turn, thermal, cfg.thinking_enabled)
        }
        BenchSuiteKind::ToolCall => {
            let (total_cases, mut acc) = (TOOL_CALL_CASES.len() as u32, ToolCallAccumulator::new());
            for (idx, (case, body)) in TOOL_CALL_CASES.iter().zip(bodies.iter()).enumerate() {
                check_cancelled(cancel)?;
                let n = idx as u32;
                let s1 = format!("Case {}/{total_cases}: {}", idx + 1, case.title);
                emit_progress(on_progress, s1, n, total_cases, None, acc.first_ttft, Some(acc.passed));
                let turn = execute_loopback_turn(&client, &completions_url, cfg.api_key.as_deref(), body, cancel, None).await?;
                acc.record(case, &turn);
                let s2 = format!("Completed {}/{total_cases} ({} passed)", idx + 1, acc.passed);
                emit_progress(on_progress, s2, n + 1, total_cases, Some(acc.live_tok_s()), acc.first_ttft, Some(acc.passed));
            }
            acc.into_metrics(thermal, cfg.thinking_enabled)
        }
    };
    assemble_and_sign_benchmark(cfg, &resolved_model_id, metrics)
}

pub async fn run_benchmark(data_dir: &Path, cfg: &BenchRunConfig) -> Result<StoredBenchReceipt, BenchError> {
    let mut run_cfg = cfg.clone();
    run_cfg.key_path.get_or_insert_with(|| signing_key_path(data_dir));
    run_cfg.save_bench_dir = None;
    let envelope = run_benchmark_with_progress(&run_cfg, None, None).await?;
    BenchStore::new(data_dir).save(&envelope)
}

async fn discover_first_model_id(client: &reqwest::Client, endpoint: &str, api_key: Option<&str>) -> Result<String, BenchError> {
    if !is_strict_loopback_bench_url(endpoint) { return Err(BenchError::NonLoopbackEndpoint(endpoint.to_string())); }
    let base = endpoint.trim().trim_end_matches('/');
    let models_url = if base.ends_with("/v1") { format!("{base}/models") } else { format!("{base}/v1/models") };
    let mut resp = with_optional_bearer(client.get(&models_url), api_key).send().await
        .map_err(|e| BenchError::Endpoint(format!("failed querying {models_url} for model ID: {e}")))?;
    if !resp.status().is_success() {
        return Err(BenchError::Endpoint(format!(
            "GET {models_url} returned HTTP {}; pass --model <id> explicitly", resp.status().as_u16()
        )));
    }
    let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, None, false, "/v1/models response").await?;
    let v: Value = serde_json::from_slice(&raw).map_err(|e| BenchError::Endpoint(format!("invalid /v1/models JSON: {e}")))?;
    clean_opt(v.pointer("/data/0/id").and_then(Value::as_str))
        .ok_or_else(|| BenchError::Endpoint("no models returned by /v1/models; pass --model <id>".into()))
}

// MARK: - Opt-In Submitter

pub fn submission_endpoint_url(base_url: &str) -> Result<String, BenchError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| BenchError::HttpsRequired(base_url.to_string()))?;
    if parsed.scheme() != "https" && !is_strict_loopback_bench_url(trimmed) {
        return Err(BenchError::HttpsRequired(base_url.to_string()));
    }
    Ok(if trimmed.ends_with("/api/v1/cloak/benchmarks") { trimmed.to_string() } else { format!("{trimmed}/api/v1/cloak/benchmarks") })
}

pub fn check_submission_allowed(profile: SecurityProfile) -> Result<(), BenchError> {
    if profile != SecurityProfile::PrivateCloud { Err(BenchError::BlockedByLocalOnlyProfile) } else { Ok(()) }
}

pub fn extract_server_error_message(body: &[u8]) -> Option<String> {
    if let Ok(v) = serde_json::from_slice::<Value>(body)
        && let Some(msg) = v.pointer("/error/message").or_else(|| v.get("message")).or_else(|| v.get("error"))
            .and_then(Value::as_str).filter(|s| !s.is_empty())
    {
        return Some(msg.to_string());
    }
    let text = String::from_utf8_lossy(&body[..body.len().min(256)]);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(240).collect())
}

pub async fn submit_envelope_with_agent(
    envelope: &BenchEnvelope, profile: SecurityProfile, api_base_url: &str, user_agent: &str,
) -> Result<BenchSubmissionReceipt, BenchError> {
    check_submission_allowed(profile)?;
    verify_envelope(envelope)?;
    let url = submission_endpoint_url(api_base_url)?;
    let client = IntegrationHttp::build_direct(DirectHttpOptions {
        timeout: Duration::from_secs(30), connect_timeout: None, user_agent: Some(user_agent),
        no_proxy: is_strict_loopback_bench_url(&url), ..Default::default()
    }).map_err(|e| BenchError::Submission(e.to_string()))?;
    let mut resp = client.post(&url).header("Accept", "application/json").json(envelope).send().await
        .map_err(|e| BenchError::Submission(format!("network error: {e}")))?;
    let status = resp.status();
    let raw = read_bounded_response(&mut resp, MAX_NON_STREAMING_RESPONSE_BYTES, None, true, "submission server response").await?;
    if !status.is_success() {
        let detail = extract_server_error_message(&raw).unwrap_or_default();
        let reason = if detail.is_empty() { "rejected" } else { &detail };
        return Err(BenchError::Submission(format!("HTTP {}: {reason}", status.as_u16())));
    }
    serde_json::from_slice::<BenchSubmissionReceipt>(&raw)
        .map_err(|e| BenchError::Submission(format!("invalid server response: {e}")))
}

pub async fn submit_envelope(
    envelope: &BenchEnvelope, profile: SecurityProfile, api_base_url: &str,
) -> Result<BenchSubmissionReceipt, BenchError> {
    submit_envelope_with_agent(envelope, profile, api_base_url, &format!("Regents-Cloak-CLI/{}", env!("CARGO_PKG_VERSION"))).await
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
