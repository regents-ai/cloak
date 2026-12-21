//! Local Inference Engine Parity (Gap #30):
//! 1. Live numeric-loopback (`127.0.0.1` / `[::1]`) server auto-discovery with bounded HTTP/1.1
//!    probes, Ollama `/api/show`, LM Studio `/api/v0/models`, and `llama-server` `/props`
//!    metadata enrichment, Darkbloom Local (`~/.darkbloom/local.json`), and atomic symlink-checked
//!    endpoint approval persistence (`<data_dir>/local-engines.json`).
//! 2. Apple Silicon (`macos && aarch64`) managed `mlx-serve` / `oMLX` binary detection and
//!    `127.0.0.1`-bound Start / Stop / Health lifecycle (honest platform notice elsewhere).
//! 3. Unsloth / MLX LoRA Fine-Tuning Studio: read-only toolchain & hardware-fit probe, bounded
//!    JSONL dataset inspection, inline-validated hyperparameter form, reproducible config/recipe
//!    export, and live training runner wired to `<data_dir>/lora-jobs.json`.
//!
//! Note: `cloak-door` is not a direct dependency of `cloak-desktop`, so the loopback discovery
//! parsers below mirror `cloak_door::local_server`'s exact contract while reusing
//! `cloak_core::local_models_studio::is_strict_loopback_endpoint` directly.

#[path = "mlx_backend.rs"]
mod mlx_backend;
#[path = "muse_backend.rs"]
mod muse_backend;

use crate::spheres::local::content_tools::{
    bordered_alert_card, read_input_trimmed, reject_windows_reparse_points,
};
use crate::spheres::local::registry::direct_downloads_allowed;
use crate::spheres::local::state::{LocalUiState, StudioToolTab, local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::app_platform::read_bounded_json;
use cloak_core::darkbloom_mcp::{
    LoopbackHttpLimits, LoopbackHttpResponse, loopback_http_request_raw,
};
use cloak_core::local_ai_power::{
    AppleSiliconLoraPlan, estimate_apple_silicon_lora_plan, render_mlx_lora_config_yaml,
};
use cloak_core::local_ai_wave2::{
    LoraJobStore, LoraMetricsPoint, LoraTrainingJob, LoraTrainingJobSpec, build_mlx_lora_argv,
    lora_job_config_path, parse_mlx_lora_metric_line,
};
use cloak_core::local_models_studio::{
    ArtifactFormat, ArtifactProvenance, is_apple_silicon_host, is_strict_loopback_endpoint,
};
use cloak_core::models::{detect_gpu_backend, detect_system_memory_gib};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::{
    locate_bundled_manifest, resolve_sidecar_path, verify_sidecar_against_manifest,
    verify_sidecar_before_spawn,
};
use cloak_core::storage::{
    ProcessJobObject, make_owner_only_dir, open_regular_file_no_follow,
    read_bounded_regular_file_if_present, reject_symlink_path, spawn_managed_child, user_home_dir,
    with_file_lock, write_owner_only_atomically,
};
use cloak_desktop_service::{
    HealthProbeInfo, classify_server_tag, identify_from_health, is_omlx_native_video_model_type,
    omlx_supports_v088, qualify_server_caveats,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, CopySecretButton, EmptyState, Format, NoticeTone, ProgressRow, Row,
    StatusPill, UiSurface,
};
use gpui_kit::component::{
    button::Button,
    input::{Input, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const GIB: u64 = 1_073_741_824;
const GENERIC_SERVER: &str = "Local server";
const ENGINES_CONFIG_FILE: &str = "local-engines.json";
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_LORA_JOBS_BYTES: u64 = 512 * 1024;
const MAX_CUSTOM_ENDPOINTS: usize = 8;
const MAX_DARKBLOOM_JSON_BYTES: u64 = 16 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
const MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_META_BODY_BYTES: usize = 512 * 1024;
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_millis(180);
const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(900);
const SERVER_PROBE_BUDGET: Duration = Duration::from_secs(2);
const PROBE_READ_SLICE: Duration = Duration::from_millis(120);
const AUTO_SCAN_MIN_INTERVAL: Duration = Duration::from_secs(10);
const MAX_DATASET_INSPECT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DATASET_PEEK_BYTES: u64 = 1024 * 1024;
const MAX_DATASET_PREVIEW_LINES: usize = 3;
const MAX_DATASET_SCAN_LINES: usize = 50_000;
const MAX_PROBE_STDOUT_BYTES: u64 = 8 * 1024;
const TOOLCHAIN_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const TOOLCHAIN_PROBE_TOTAL_BUDGET: Duration = Duration::from_secs(6);
const MAX_PYTHON_PROBE_CANDIDATES: usize = 8;
const MAX_LOG_TAIL_LINES: usize = 60;
const MAX_LOG_LINE_BYTES: usize = 2048;

// ============================================================================
// 1. Data-Driven Well-Known Local Server Registry & Loopback Validation
// ============================================================================

/// Single-line descriptor for a well-known local OpenAI-compatible inference server.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WellKnownServerSpec {
    pub kind: &'static str,
    pub port: u16,
    pub note: &'static str,
}

const fn server(kind: &'static str, port: u16, note: &'static str) -> WellKnownServerSpec {
    WellKnownServerSpec { kind, port, note }
}

/// Add future local OpenAI-compatible servers (e.g. Mach Studio) as one line here.
/// Matches `LocalServerDiscovery.swift` & `cloak_door::local_server::discover_loopback_servers`.
pub(crate) const WELL_KNOWN_LOCAL_SERVERS: &[WellKnownServerSpec] = &[
    server("Ollama", 11434, "Ollama OpenAI + /api/show"),
    server("LM Studio", 1234, "LM Studio OpenAI + /api/v0/models"),
    server("mlx-serve", 11234, "mlx-serve OpenAI + /health"),
    server("Splash", 8000, "Splash / vLLM / oMLX / muse-inference"),
    server(GENERIC_SERVER, 8080, "llama-server / TensorFold / Basalt"),
    server("Jan", 1337, "Jan local API"),
    server("SGLang", 30000, "SGLang local API"),
];

/// Provenance of a discovered model's capability/context evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EvidenceSource {
    Unknown,
    NameInferred,
    ProviderDeclared,
}

impl EvidenceSource {
    fn label(self) -> &'static str {
        match self {
            Self::ProviderDeclared => "provider-declared",
            Self::NameInferred => "name-inferred",
            Self::Unknown => "unverified",
        }
    }
}

/// Endpoint-specific capability and context observation (mirrors `cloak_door::local_server`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetEvidence {
    pub exact_model_id: String,
    #[serde(default)]
    pub revision_or_artifact_id: Option<String>,
    #[serde(default)]
    pub advertised_capabilities: Vec<String>,
    #[serde(default)]
    pub serving_context_limit: Option<u32>,
    pub observed_at_unix: u64,
    pub source: EvidenceSource,
}

/// Discovered local loopback inference server snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoveredLocalServer {
    pub kind: String,
    pub base_url: String,
    pub models: Vec<String>,
    #[serde(default)]
    pub model_capabilities: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub capability_badges: Vec<String>,
    #[serde(default)]
    pub best_evidence: Option<EvidenceSource>,
    #[serde(default)]
    pub max_context_limit: Option<u32>,
    pub locality_note: String,
    #[serde(default)]
    pub health_status: Option<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub caveat_badges: Vec<String>,
}

/// Persisted user-approved external loopback server preferences (`<data_dir>/local-engines.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEnginesConfig {
    #[serde(default)]
    pub custom_endpoints: Vec<String>,
    #[serde(default)]
    pub approved_server_url: Option<String>,
    #[serde(default)]
    pub approved_server_kind: Option<String>,
    #[serde(default)]
    pub routing_enabled: bool,
}

/// Parses a plain HTTP loopback URL (`127.0.0.1`, `localhost`, or `[::1]`) with an explicit port
/// and no credentials, query, fragment, or subpath into `(SocketAddr, canonical_numeric_url)`.
/// Never performs DNS lookups; cross-checks against `cloak_core::is_strict_loopback_endpoint`.
fn parse_numeric_loopback(raw_url: &str) -> Option<(SocketAddr, String)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'@' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    let (scheme, rest) = trimmed.split_at_checked(7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let authority = match rest.split_once('/') {
        Some((auth, "")) => auth,
        Some(_) => return None,
        None => rest,
    };
    if authority.is_empty() {
        return None;
    }
    let (ip, port_str): (IpAddr, &str) = if let Some(v6_rest) = authority.strip_prefix('[') {
        let (host, after) = v6_rest.split_once(']')?;
        let ip: Ipv6Addr = host.parse().ok()?;
        if ip != Ipv6Addr::LOCALHOST {
            return None;
        }
        let port_s = after.strip_prefix(':')?;
        (IpAddr::V6(ip), port_s)
    } else {
        let (host, port_s) = authority.split_once(':')?;
        if host.eq_ignore_ascii_case("localhost") {
            (IpAddr::V4(Ipv4Addr::LOCALHOST), port_s)
        } else {
            let ip: Ipv4Addr = host.parse().ok()?;
            if ip != Ipv4Addr::LOCALHOST {
                return None;
            }
            (IpAddr::V4(ip), port_s)
        }
    };
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    let addr = SocketAddr::new(ip, port);
    let canonical = format!("http://{addr}");
    if !is_strict_loopback_endpoint(&canonical) {
        return None;
    }
    Some((addr, canonical))
}

fn canonicalize_loopback_to_numeric(raw_url: &str) -> Option<String> {
    parse_numeric_loopback(raw_url).map(|(_, canon)| canon)
}

fn external_loopback_locality_note(kind: &str) -> String {
    if kind.eq_ignore_ascii_case("LM Studio") {
        "External loopback API — execution location is not verified by Cloak \
         (LM Link or remote MCP tools may forward requests off-device)."
            .into()
    } else {
        "External loopback API — execution location is not verified by Cloak \
         (remote plugins or proxies configured in this server may leave this device)."
            .into()
    }
}

fn normalize_cap_token(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image" | "images" | "vision" | "supportsvision" | "supports_vision" | "multimodal" => {
            "vision".into()
        }
        "video" | "videos" | "supportsvideo" | "supports_video" => "video".into(),
        "audio" | "supportsaudio" | "supports_audio" => "audio".into(),
        "tool"
        | "tools"
        | "tool_use"
        | "function_calling"
        | "supportsfunctioncalling"
        | "supports_function_calling"
        | "supports_tools" => "tools".into(),
        "structured_output"
        | "json_schema"
        | "response_schema"
        | "supportsresponseschema"
        | "supports_response_schema" => "structured_output".into(),
        "embedding" | "embeddings" => "embeddings".into(),
        "decision" | "decisions" | "systemone" => "decision".into(),
        other => other.to_string(),
    }
}

fn classify_discovered_model_capabilities(model_id: &str) -> Vec<String> {
    let low = model_id.to_ascii_lowercase();
    let rules: &[(&str, &[&str])] = &[
        ("embeddings", &["embed", "bge-", "nomic", "e5-"]),
        (
            "decision",
            &[
                "decision",
                "systemone",
                "jev",
                "hs-decide",
                "hindsight",
                "clef",
                "openjev",
            ],
        ),
        ("rerank", &["rerank"]),
        (
            "vision",
            &[
                "vl",
                "vision",
                "inkling",
                "glimmer_1_5",
                "glimmer-1.5",
                "muse-glimmer",
            ],
        ),
    ];
    let mut caps: Vec<String> = rules
        .iter()
        .filter(|(_, terms)| terms.iter().any(|term| low.contains(term)))
        .map(|(cap, _)| (*cap).to_owned())
        .collect();
    if caps.is_empty() || caps == ["vision"] {
        caps.push("chat".into());
    }
    caps
}

fn normalized_caps(values: &[Value]) -> impl Iterator<Item = String> + '_ {
    values
        .iter()
        .filter_map(Value::as_str)
        .map(normalize_cap_token)
}

fn model_id(item: &Value) -> Option<&str> {
    item.get("id")?
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

fn parse_target_evidence_from_models_list(root: &Value, now_unix: u64) -> Vec<TargetEvidence> {
    let Some(items) = root["data"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len().min(256));
    for item in items.iter().take(256) {
        let Some(id) = model_id(item) else {
            continue;
        };
        let mut declared = BTreeSet::new();
        let mut has_declared = false;
        let spec = item.get("model_spec").unwrap_or(item);
        let field = |key: &str| item.get(key).or_else(|| spec.get(key));
        // Only capabilities prefer the nested model_spec over the top-level field.
        let caps = spec
            .get("capabilities")
            .or_else(|| item.get("capabilities"));
        if let Some(map) = caps.and_then(Value::as_object) {
            has_declared = true;
            for (key, value) in map {
                if value.as_bool() == Some(true) {
                    declared.insert(normalize_cap_token(key));
                }
            }
        }
        for list in [caps, field("modalities"), field("input_modalities")] {
            if let Some(values) = list.and_then(Value::as_array) {
                has_declared = true;
                declared.extend(normalized_caps(values));
            }
        }
        for (flag, cap) in [
            ("supports_vision", "vision"),
            ("supportsVision", "vision"),
            ("vision", "vision"),
            ("supports_audio", "audio"),
            ("supportsAudio", "audio"),
            ("supports_tools", "tools"),
            ("supports_function_calling", "tools"),
            ("supportsFunctionCalling", "tools"),
            ("supports_structured_output", "structured_output"),
            ("supportsResponseSchema", "structured_output"),
            ("supports_response_schema", "structured_output"),
        ] {
            if let Some(b) = field(flag).and_then(Value::as_bool) {
                has_declared = true;
                if b {
                    declared.insert(cap.into());
                }
            }
        }
        if field("architectures")
            .and_then(Value::as_array)
            .is_some_and(|arches| {
                arches
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|arch| arch.to_ascii_lowercase().contains("decision"))
            })
        {
            has_declared = true;
            declared.insert("decision".into());
        }
        let serving_context_limit = [
            "serving_context_limit",
            "context_length",
            "max_model_len",
            "max_context_length",
            "availableContextTokens",
            "n_ctx",
        ]
        .into_iter()
        .find_map(|k| field(k).and_then(Value::as_u64))
        .filter(|&n| n > 0)
        .map(|n| n.min(u32::MAX as u64) as u32);
        let revision_or_artifact_id = ["digest", "sha256", "revision", "artifact_id"]
            .into_iter()
            .find_map(|k| item.get(k).and_then(Value::as_str))
            .map(str::to_string);
        // Inferred-only capabilities retain discovery order. A declared set is sorted,
        // including when the server declared no enabled capabilities.
        let (advertised_capabilities, source) = if has_declared {
            if declared.is_empty() {
                declared.extend(classify_discovered_model_capabilities(id));
            }
            (
                declared.into_iter().collect(),
                EvidenceSource::ProviderDeclared,
            )
        } else {
            let inferred = classify_discovered_model_capabilities(id);
            let src = if inferred.is_empty() {
                EvidenceSource::Unknown
            } else {
                EvidenceSource::NameInferred
            };
            (inferred, src)
        };
        out.push(TargetEvidence {
            exact_model_id: id.to_string(),
            revision_or_artifact_id,
            advertised_capabilities,
            serving_context_limit,
            observed_at_unix: now_unix,
            source,
        });
    }
    out
}

impl TargetEvidence {
    fn apply_provider_metadata(
        &mut self,
        mut caps: BTreeSet<String>,
        declared: bool,
        context: Option<u64>,
        revision: Option<&str>,
    ) {
        if self.revision_or_artifact_id.is_none() {
            self.revision_or_artifact_id = revision.map(str::to_owned);
        }
        if let Some(limit) = context.filter(|&limit| limit > 0) {
            self.serving_context_limit = Some(limit.min(u32::MAX as u64) as u32);
        } else if !declared {
            return;
        }
        if caps.is_empty() {
            caps.insert("chat".into());
        }
        self.advertised_capabilities = caps.into_iter().collect();
        self.source = self.source.max(EvidenceSource::ProviderDeclared);
    }
}

fn declared_caps(values: &Value) -> BTreeSet<String> {
    normalized_caps(values.as_array().map(Vec::as_slice).unwrap_or_default()).collect()
}

fn apply_lm_studio_v0_metadata(evidence: &mut [TargetEvidence], root: &Value) {
    let Some(items) = root["data"].as_array() else {
        return;
    };
    for item in items {
        let Some(id) = item["id"].as_str().map(str::trim) else {
            continue;
        };
        let Some(ev) = evidence.iter_mut().find(|t| t.exact_model_id == id) else {
            continue;
        };
        let capabilities = &item["capabilities"];
        let mut caps = declared_caps(capabilities);
        let kind = item["type"].as_str();
        if let Some(kind) = kind {
            if kind.eq_ignore_ascii_case("vlm") {
                caps.insert("vision".into());
            }
            let embeddings = kind.eq_ignore_ascii_case("embeddings");
            caps.insert(Format::pick(embeddings, "embeddings", "chat").into());
        }
        let context = item
            .get("loaded_context_length")
            .or_else(|| item.get("max_context_length"))
            .and_then(Value::as_u64);
        ev.apply_provider_metadata(
            caps,
            kind.is_some() || capabilities.is_array(),
            context,
            item["quantization"].as_str(),
        );
    }
}

fn apply_ollama_show_metadata(ev: &mut TargetEvidence, root: &Value) {
    let capabilities = &root["capabilities"];
    let mut caps = declared_caps(capabilities);
    if caps.remove("completion") {
        caps.insert("chat".into());
    }
    let projector = root["projector_info"].is_object();
    if projector {
        caps.insert("vision".into());
        caps.insert("chat".into());
    }
    let param_ctx = root["parameters"].as_str().and_then(|p| {
        p.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next() == Some("num_ctx")).then(|| parts.next()?.parse::<u64>().ok())?
        })
    });
    let info_ctx = root["model_info"].as_object().and_then(|map| {
        map.iter()
            .find_map(|(k, v)| k.ends_with(".context_length").then(|| v.as_u64()).flatten())
    });
    ev.apply_provider_metadata(
        caps,
        capabilities.is_array() || projector,
        param_ctx.or(info_ctx),
        root["details"]["quantization_level"].as_str(),
    );
}

fn apply_llama_server_props_metadata(evidence: &mut [TargetEvidence], root: &Value) {
    let n_ctx = root["default_generation_settings"]
        .get("n_ctx")
        .or_else(|| root.get("n_ctx"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let mods = root["modalities"].as_object();
    let tmpl = root["chat_template_caps"].as_object();
    if n_ctx.is_none() && mods.is_none() && tmpl.is_none() {
        return;
    }
    let mut caps = BTreeSet::from(["chat".into()]);
    for (fields, key, capability) in [
        (mods, "vision", "vision"),
        (mods, "audio", "audio"),
        (tmpl, "supports_tools", "tools"),
        (tmpl, "supports_structured_output", "structured_output"),
    ] {
        if fields.and_then(|map| map.get(key)).and_then(Value::as_bool) == Some(true) {
            caps.insert(capability.into());
        }
    }
    for ev in evidence {
        ev.apply_provider_metadata(caps.clone(), true, n_ctx, root["model_path"].as_str());
    }
}

// ============================================================================
// 2. Bounded, Cancellable, Zero-Redirect Loopback HTTP/1.1 Probe
// ============================================================================

struct LoopbackProbe<'a> {
    addr: SocketAddr,
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl LoopbackProbe<'_> {
    fn managed(addr: SocketAddr, cancel: &AtomicBool) -> LoopbackProbe<'_> {
        LoopbackProbe {
            addr,
            cancel,
            deadline: Instant::now() + PROBE_IO_TIMEOUT,
        }
    }

    fn request(
        &self,
        path: &str,
        body: Option<&[u8]>,
        max_body_bytes: usize,
    ) -> Option<LoopbackHttpResponse> {
        let limits = LoopbackHttpLimits {
            max_header_bytes: MAX_HTTP_HEADER_BYTES,
            max_body_bytes,
            connect_timeout: PROBE_CONNECT_TIMEOUT,
            read_slice: PROBE_READ_SLICE,
            reject_redirects: true,
            deadline: self.deadline.min(Instant::now() + PROBE_IO_TIMEOUT),
        };
        loopback_http_request_raw(
            self.addr,
            Format::pick(body.is_some(), "POST", "GET"),
            path,
            &[("Accept", "application/json")],
            body.unwrap_or(&[]),
            limits,
            Some(self.cancel),
        )
        .ok()
    }

    fn json(&self, path: &str, max_bytes: usize) -> Option<Value> {
        response_json(&self.request(path, None, max_bytes)?)
    }

    fn health(&self) -> HealthProbeInfo {
        let Some(resp) = self.request("/health", None, MAX_HEALTH_BODY_BYTES) else {
            return HealthProbeInfo::default();
        };
        let header_ver = resp.mlx_version_header.or(resp.server_header);
        let body_json = serde_json::from_slice::<Value>(&resp.body).ok();
        let text_low = String::from_utf8_lossy(&resp.body).to_ascii_lowercase();
        let status = match resp.status {
            200 => Some("ready"),
            503 if text_low.contains("loading") => Some("loading"),
            503 if text_low.contains("warming") => Some("warming"),
            503 => Some("unavailable"),
            _ => None,
        }
        .map(str::to_owned);
        let version = body_json
            .as_ref()
            .and_then(|v| v.get("version").or_else(|| v.get("server_version")))
            .and_then(Value::as_str)
            .or_else(|| header_ver.as_deref()?.split('/').nth(1))
            .map(str::to_owned);
        HealthProbeInfo {
            status,
            version,
            body_json,
        }
    }

    fn identify(&self, hint: &'static str, models: &Value) -> (&'static str, Option<Value>) {
        let Some(rows) = models["data"].as_array().filter(|r| !r.is_empty()) else {
            return (hint, None);
        };
        let mut owners = rows
            .iter()
            .map(|row| row["owned_by"].as_str().unwrap_or_default());
        let owner = owners.next().unwrap_or_default().to_ascii_lowercase();
        if owners.any(|other| !other.eq_ignore_ascii_case(&owner)) {
            return (hint, None);
        }
        match owner.as_str() {
            "basalt" => {
                let props = self.json("/props", MAX_META_BODY_BYTES);
                if props.as_ref().is_some_and(is_cuda_basalt) {
                    return ("Basalt CUDA", props);
                }
                if let Some(ready) = self.json("/health/ready", MAX_HEALTH_BODY_BYTES)
                    && ready["status"] == "ready"
                    && ready["waiting"].is_array()
                {
                    return ("Basalt Mac", None);
                }
                ("Basalt", None)
            }
            "llamacpp" | "llama.cpp" | "llama-server" => {
                ("llama-server", self.json("/props", MAX_META_BODY_BYTES))
            }
            other => (classify_server_tag(other).unwrap_or(hint), None),
        }
    }
}

fn response_json(response: &LoopbackHttpResponse) -> Option<Value> {
    if !(200..300).contains(&response.status) {
        return None;
    }
    serde_json::from_slice(&response.body).ok()
}

fn is_cuda_basalt(props: &Value) -> bool {
    props["basalt"]["capabilities"].is_array()
        && props["model_alias"].is_string()
        && props["is_sleeping"].is_boolean()
}

fn server_base(url: &str) -> &str {
    let trimmed = url.trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed)
}

fn read_darkbloom_local_base_url() -> Option<(SocketAddr, String)> {
    let path = user_home_dir()?.join(".darkbloom").join("local.json");
    if reject_windows_reparse_points(&path, "").is_err() {
        return None;
    }
    let raw = read_bounded_json::<Value>(&path, MAX_DARKBLOOM_JSON_BYTES)
        .ok()
        .flatten()?;
    let host = raw.get("host").and_then(Value::as_str)?.trim();
    if host.is_empty() {
        return None;
    }
    let has_scheme = ["http://", "https://"].iter().any(|scheme| {
        host.get(..scheme.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(scheme))
    });
    let with_scheme = if has_scheme {
        host.to_string()
    } else {
        format!("http://{host}")
    };
    parse_numeric_loopback(server_base(&with_scheme))
}

fn probe_single_server(
    hint: &'static str,
    addr: SocketAddr,
    base: String,
    cancel: &AtomicBool,
) -> Option<DiscoveredLocalServer> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let deadline = Instant::now() + SERVER_PROBE_BUDGET;
    let probe = LoopbackProbe {
        addr,
        cancel,
        deadline,
    };
    let models_resp = probe.request("/v1/models", None, MAX_MODELS_BODY_BYTES)?;
    let models_json = response_json(&models_resp).filter(|v| v["data"].is_array());
    let Some(root) = models_json else {
        if !(matches!(hint, "mlx-serve" | GENERIC_SERVER)
            || (hint == "Splash" && models_resp.status == 503))
        {
            return None;
        }
        let health = probe.health();
        let tagged = identify_from_health(&health);
        if tagged.is_some()
            || (hint == "mlx-serve"
                && matches!(health.status.as_deref(), Some("warming" | "loading")))
        {
            let k = tagged.unwrap_or(hint);
            let empty = json!({ "data": [] });
            let details = qualify_server_caveats(k, &empty, &health);
            return Some(server_snapshot(k, base, health.status, details, Vec::new()));
        }
        return None;
    };

    let (mut kind, props) = probe.identify(hint, &root);
    let mut health = if kind == GENERIC_SERVER
        || matches!(kind, "mlx-serve" | "oMLX" | "mlx-exl3" | "muse-inference")
    {
        probe.health()
    } else {
        HealthProbeInfo {
            status: Some("ready".into()),
            ..HealthProbeInfo::default()
        }
    };
    if kind == "oMLX"
        && health.version.is_none()
        && let Some(status) = probe.json("/api/status", MAX_HEALTH_BODY_BYTES)
    {
        health.version = status
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if kind == GENERIC_SERVER
        && let Some(from_health) = identify_from_health(&health)
    {
        kind = from_health;
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut evidence = parse_target_evidence_from_models_list(&root, now_unix);
    match kind {
        "LM Studio" => {
            if let Some(v) = probe.json("/api/v0/models", MAX_META_BODY_BYTES) {
                apply_lm_studio_v0_metadata(&mut evidence, &v);
            }
        }
        "llama-server" | "Basalt CUDA" => {
            if let Some(props) = props {
                apply_llama_server_props_metadata(&mut evidence, &props);
            }
        }
        "Ollama" => {
            for ev in evidence.iter_mut().take(12) {
                if cancel.load(Ordering::Acquire) {
                    return None;
                }
                if Instant::now() >= deadline {
                    break;
                }
                let Ok(req_body) = serde_json::to_vec(&json!({ "name": ev.exact_model_id })) else {
                    continue;
                };
                if let Some(v) = probe
                    .request("/api/show", Some(&req_body), MAX_META_BODY_BYTES)
                    .as_ref()
                    .and_then(response_json)
                {
                    apply_ollama_show_metadata(ev, &v);
                }
            }
        }
        "mlx-exl3" => {
            for ev in &mut evidence {
                ev.advertised_capabilities = vec!["chat".into()];
                ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
            }
        }
        "oMLX" => {
            let is_088 = omlx_supports_v088(health.version.as_deref());
            if let Some(items) = root["data"].as_array() {
                for item in items {
                    let Some(id) = model_id(item) else {
                        continue;
                    };
                    let Some(ev) = evidence.iter_mut().find(|t| t.exact_model_id == id) else {
                        continue;
                    };
                    let mut caps: BTreeSet<String> =
                        ev.advertised_capabilities.iter().cloned().collect();
                    let mut declared = false;
                    if let Some(mt) = item["model_type"].as_str() {
                        let low = mt.trim().to_ascii_lowercase();
                        declared = true;
                        if is_088 && is_omlx_native_video_model_type(&low) {
                            caps.insert("chat".into());
                            caps.insert("vision".into());
                            caps.insert("video".into());
                        } else if matches!(
                            low.as_str(),
                            "decision" | "hindsight" | "clef" | "openjev" | "d1" | "systemone"
                        ) {
                            caps.insert("decision".into());
                        }
                    }
                    if is_088 && id.contains(':') && !id.ends_with(':') {
                        caps.insert("lora_profile".into());
                    }
                    let ctx = item["max_model_len"].as_u64();
                    if declared {
                        ev.apply_provider_metadata(caps, true, ctx, None);
                    } else if !caps.is_empty() {
                        ev.advertised_capabilities = caps.into_iter().collect();
                    }
                }
            }
        }
        "muse-inference" => {
            for ev in &mut evidence {
                let mut caps: BTreeSet<String> =
                    ev.advertised_capabilities.iter().cloned().collect();
                caps.insert("chat".into());
                caps.insert("vision".into());
                caps.insert("video".into());
                caps.insert("tools".into());
                ev.advertised_capabilities = caps.into_iter().collect();
            }
        }
        _ => {}
    }
    let details = qualify_server_caveats(kind, &root, &health);
    let status = health.status.or_else(|| Some("ready".into()));
    Some(server_snapshot(kind, base, status, details, evidence))
}

fn server_snapshot(
    kind: &str,
    base_url: String,
    health_status: Option<String>,
    (server_version, caveat_badges): (Option<String>, Vec<String>),
    evidence: Vec<TargetEvidence>,
) -> DiscoveredLocalServer {
    let cap_set: BTreeSet<_> = evidence
        .iter()
        .flat_map(|model| model.advertised_capabilities.iter().cloned())
        .collect();
    let best_evidence = evidence.iter().map(|model| model.source).max();
    let max_context_limit = evidence
        .iter()
        .filter_map(|model| model.serving_context_limit)
        .max();
    let models = evidence.iter().map(|t| t.exact_model_id.clone()).collect();
    let model_capabilities = evidence
        .into_iter()
        .map(|t| (t.exact_model_id, t.advertised_capabilities))
        .collect();
    DiscoveredLocalServer {
        kind: kind.to_string(),
        base_url,
        models,
        model_capabilities,
        capability_badges: cap_set.into_iter().collect(),
        best_evidence,
        max_context_limit,
        locality_note: external_loopback_locality_note(kind),
        health_status,
        server_version,
        caveat_badges,
    }
}

fn discover_local_servers_blocking(
    custom_endpoints: &[String],
    include_darkbloom: bool,
    cancel: &AtomicBool,
) -> (Vec<DiscoveredLocalServer>, usize) {
    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |kind: &'static str, (addr, url): (SocketAddr, String)| {
        if seen.insert(addr) {
            targets.push((kind, addr, url));
        }
    };
    for spec in WELL_KNOWN_LOCAL_SERVERS {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, spec.port));
        add(spec.kind, (addr, format!("http://{addr}")));
    }
    if include_darkbloom && let Some(target) = read_darkbloom_local_base_url() {
        add("Darkbloom Local", target);
    }
    for raw in custom_endpoints.iter().take(MAX_CUSTOM_ENDPOINTS) {
        if let Some(target) = parse_numeric_loopback(raw) {
            add(GENERIC_SERVER, target);
        }
    }
    let probed_count = targets.len();
    let mut results = vec![None; probed_count];
    std::thread::scope(|scope| {
        for ((hint, addr, url), slot) in targets.into_iter().zip(&mut results) {
            scope.spawn(move || *slot = probe_single_server(hint, addr, url, cancel));
        }
    });
    (results.into_iter().flatten().collect(), probed_count)
}

// ============================================================================
// 3. Atomic, Symlink-Checked `<data_dir>/local-engines.json` Persistence
// ============================================================================

fn engines_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join(ENGINES_CONFIG_FILE)
}

fn sanitize_engines_config(mut cfg: LocalEnginesConfig) -> LocalEnginesConfig {
    let mut seen = BTreeSet::new();
    cfg.custom_endpoints = cfg
        .custom_endpoints
        .into_iter()
        .filter_map(|u| canonicalize_loopback_to_numeric(&u))
        .filter(|u| seen.insert(u.clone()))
        .take(MAX_CUSTOM_ENDPOINTS)
        .collect();
    cfg.approved_server_url = cfg
        .approved_server_url
        .as_deref()
        .and_then(canonicalize_loopback_to_numeric);
    if cfg.approved_server_url.is_none() {
        cfg.approved_server_kind = None;
        cfg.routing_enabled = false;
    }
    cfg
}

fn check_engine_path(path: &Path, label: &str) -> Result<(), String> {
    reject_symlink_path(path).map_err(|_| format!("Refused symlink {label}."))?;
    reject_windows_reparse_points(path, &format!("Refused reparse point {label}."))
}

fn load_engines_config_readonly(data_dir: &Path) -> Result<LocalEnginesConfig, String> {
    let path = engines_config_path(data_dir);
    check_engine_path(&path, "local-engines.json")?;
    let loaded = read_bounded_json::<LocalEnginesConfig>(&path, MAX_CONFIG_BYTES)
        .map_err(|e| format!("Could not read local-engines.json (kept intact): {e}"))?;
    Ok(sanitize_engines_config(loaded.unwrap_or_default()))
}

fn save_engines_config_atomic(data_dir: &Path, cfg: &LocalEnginesConfig) -> Result<(), String> {
    let clean = sanitize_engines_config(cfg.clone());
    check_engine_path(data_dir, "data directory")?;
    let path = engines_config_path(data_dir);
    check_engine_path(&path, "local-engines.json")?;
    make_owner_only_dir(data_dir).map_err(|e| format!("Could not prepare data directory: {e}"))?;
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not save local-engines.json: {e}"))
}

fn with_io_lock<T>(path: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    with_file_lock::<T, std::io::Error>(path, || f().map_err(std::io::Error::other))
        .map_err(|e| e.to_string())
}

fn mutate_engines_config_locked(
    data_dir: &Path,
    mutate: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String>,
) -> Result<(LocalEnginesConfig, String), String> {
    check_engine_path(data_dir, "data directory")?;
    let path = engines_config_path(data_dir);
    check_engine_path(&path, "local-engines.json")?;
    with_io_lock(&path, || {
        let mut cfg = load_engines_config_readonly(data_dir)?;
        let note = mutate(&mut cfg)?;
        let clean = sanitize_engines_config(cfg);
        save_engines_config_atomic(data_dir, &clean)?;
        Ok((clean, note))
    })
}

// ============================================================================
// 4. Child-Process Lifetime Handles (Zero-Block Drop Teardown)
// ============================================================================

pub(crate) struct ActiveScanHandle {
    cancel: Arc<AtomicBool>,
}

impl Drop for ActiveScanHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn terminate_child_async(child_slot: &Arc<Mutex<Option<Child>>>, cleanup_dir: Option<PathBuf>) {
    let child = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = std::thread::Builder::new()
            .name("cloak-child-reap".into())
            .spawn(move || {
                let _ = c.wait();
                if let Some(dir) = cleanup_dir
                    && reject_symlink_path(&dir).is_ok()
                {
                    let _ = fs::remove_dir_all(&dir);
                }
            });
    } else if let Some(dir) = cleanup_dir
        && reject_symlink_path(&dir).is_ok()
    {
        let _ = std::thread::Builder::new()
            .name("cloak-tmp-reap".into())
            .spawn(move || {
                let _ = fs::remove_dir_all(&dir);
            });
    }
}

pub(crate) struct ActiveLoraRunHandle {
    data_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    suppress_disk_persist: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    _job: Option<ProcessJobObject>,
}

impl Drop for ActiveLoraRunHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        terminate_child_async(&self.child, None);
    }
}

// ============================================================================
// 6. Unsloth / MLX LoRA Studio — Toolchain Probe, Dataset Preview, Validation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LoraRunnerKind {
    Sidecar,
    Unsloth,
    MlxLm,
}

impl LoraRunnerKind {
    fn label(self) -> &'static str {
        match self {
            Self::Sidecar => "cloak-lora-runner",
            Self::Unsloth => "Unsloth",
            Self::MlxLm => "mlx_lm.lora",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoraToolchainReport {
    pub probed: bool,
    pub python_path: Option<PathBuf>,
    pub python_version: Option<String>,
    pub sidecar_path: Option<PathBuf>,
    pub has_unsloth: bool,
    pub has_trl: bool,
    pub has_datasets: bool,
    pub has_torch: bool,
    pub has_mlx_lm: bool,
    pub gpu_backend: String,
    pub ram_gib: u32,
    pub active_runner: Option<LoraRunnerKind>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoraDatasetPreview {
    pub selected_path: PathBuf,
    pub inspected_file: PathBuf,
    pub is_directory: bool,
    pub has_valid_split: bool,
    pub schema_label: &'static str,
    pub row_count: usize,
    pub row_count_capped: bool,
    pub invalid_lines: usize,
    pub file_bytes: u64,
    pub excerpt_lines: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LoraFormValues {
    pub rank: u32,
    pub alpha: u32,
    pub epochs: u32,
    pub learning_rate: f64,
    pub computed_iters: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct ValidatedLoraForm {
    pub base_model: String,
    pub is_local_model: bool,
    pub dataset_path: PathBuf,
    pub output_dir_rel_or_abs: String,
    pub values: LoraFormValues,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LoraRunView {
    pub running: bool,
    pub job_id: Option<String>,
    pub runner_label: Option<&'static str>,
    pub output_dir: Option<String>,
    pub total_iters: u32,
    pub latest_metric: Option<LoraMetricsPoint>,
    pub log_tail: VecDeque<String>,
    pub status_line: Option<String>,
}

fn is_secret_filename(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l == ".env"
        || l.starts_with(".env.")
        || l == ".envrc"
        || l.ends_with(".pem")
        || l.ends_with(".key")
}

fn reject_secret_path(label: &str, path: &Path) -> Result<(), String> {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(is_secret_filename)
    {
        return Err(format!(
            "{label} cannot point to a secret file (.env, .envrc, .pem, .key)."
        ));
    }
    Ok(())
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = user_home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn looks_like_local_path(raw: &str) -> bool {
    let t = raw.trim();
    if t.starts_with('/') || t.starts_with("~/") || t.starts_with("\\\\") {
        return true;
    }
    let b = t.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn is_local_model_dir(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !looks_like_local_path(trimmed) {
        return false;
    }
    let path = expand_tilde(trimmed);
    reject_symlink_path(&path).is_ok()
        && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn is_usable_python_exe(path: &Path) -> bool {
    let Ok(resolved) = fs::canonicalize(path) else {
        return false;
    };
    let Ok(meta) = fs::metadata(&resolved) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        meta.is_file() && mode & 0o111 != 0 && mode & 0o002 == 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

fn locate_python_interpreters(data_dir: &Path) -> Vec<PathBuf> {
    let caps = cloak_platform::PlatformCapabilities::current();
    let names: &[&str] = if caps.is_windows() {
        &["python.exe", "python3.exe"]
    } else {
        &["python3", "python"]
    };
    let mut raw_candidates = Vec::new();
    let venv_bin = caps.venv_bin_dir();
    for name in names {
        for root in ["runtime-packs/unsloth", "runtime-packs/mlx", "venv"] {
            raw_candidates.push(data_dir.join(root).join(venv_bin).join(name));
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var).take(48) {
            for n in names {
                raw_candidates.push(dir.join(n));
            }
        }
    }
    // Deduplicate by raw path (not `canonicalize`) so distinct venv symlinks keep their
    // own `pyvenv.cfg` site-packages.
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for p in raw_candidates {
        if !seen.insert(p.clone()) {
            continue;
        }
        if caps.is_macos()
            && p == Path::new("/usr/bin/python3")
            && !Path::new("/Library/Developer/CommandLineTools").exists()
            && !Path::new("/Applications/Xcode.app").exists()
        {
            continue;
        }
        if is_usable_python_exe(&p) {
            out.push(p);
            if out.len() >= MAX_PYTHON_PROBE_CANDIDATES {
                break;
            }
        }
    }
    out
}

impl LoraToolchainReport {
    fn unsloth_ready(&self) -> bool {
        self.has_unsloth && self.has_trl && self.has_datasets && self.has_torch
    }

    fn rank(&self) -> u8 {
        if self.unsloth_ready() {
            4
        } else if is_apple_silicon_host() && self.has_mlx_lm {
            3
        } else if self.has_unsloth {
            2
        } else {
            1
        }
    }
}

fn probe_single_python(
    py: &Path,
    cancel: &AtomicBool,
    overall_deadline: Instant,
) -> Option<LoraToolchainReport> {
    if cancel.load(Ordering::Acquire) || Instant::now() >= overall_deadline {
        return None;
    }
    let script = "import importlib.util as u,json,sys;\
                  sys.path=[p for p in sys.path if p not in ('','.')];\
                  f=lambda m:u.find_spec(m) is not None;\
                  print(json.dumps({'v':sys.version.split()[0],'u':f('unsloth'),\
                  't':f('trl'),'d':f('datasets'),'tc':f('torch'),'m':f('mlx_lm')}))";
    let mut cmd = Command::new(py);
    cmd.arg("-c")
        .arg(script)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("HF_HUB_OFFLINE", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("HF_DATASETS_OFFLINE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_managed_child(cmd).ok()?;
    let _job = ProcessJobObject::attach_pid(child.id()).ok();
    let reader = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(MAX_PROBE_STDOUT_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let deadline = overall_deadline.min(Instant::now() + TOOLCHAIN_PROBE_TIMEOUT);
    let exited_ok = loop {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        if let Ok(Some(st)) = child.try_wait() {
            break st.success();
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let bytes = reader?.join().ok()?;
    if !exited_ok {
        return None;
    }
    let v = serde_json::from_slice::<Value>(&bytes).ok()?;
    let installed = |key: &str| v[key].as_bool().unwrap_or(false);
    Some(LoraToolchainReport {
        python_path: Some(py.to_path_buf()),
        python_version: v["v"].as_str().map(str::to_owned),
        has_unsloth: installed("u"),
        has_trl: installed("t"),
        has_datasets: installed("d"),
        has_torch: installed("tc"),
        has_mlx_lm: installed("m"),
        ..LoraToolchainReport::default()
    })
}

fn verify_lora_sidecar(bin: &Path) -> Result<(), String> {
    reject_symlink_path(bin)
        .map_err(|_| "Refusing symlink cloak-lora-runner sidecar.".to_string())?;
    reject_windows_reparse_points(bin, "Refusing reparse point cloak-lora-runner sidecar.")?;
    if let Some(mp) = locate_bundled_manifest(std::env::current_exe().ok().as_deref()) {
        verify_sidecar_against_manifest(bin, &mp)
            .map_err(|e| format!("cloak-lora-runner integrity check failed: {e}"))?;
        verify_sidecar_before_spawn(bin)
            .map_err(|e| format!("cloak-lora-runner signature check failed: {e}"))?;
        return Ok(());
    }
    #[cfg(not(debug_assertions))]
    {
        return Err(
            "Bundled manifest.json is missing; refusing unverified cloak-lora-runner.".into(),
        );
    }
    #[cfg(debug_assertions)]
    Ok(())
}

fn probe_lora_toolchain_blocking(data_dir: &Path, cancel: &AtomicBool) -> LoraToolchainReport {
    let ram_gib = detect_system_memory_gib()
        .unwrap_or(16)
        .min(u32::MAX as u64) as u32;
    let backend = detect_gpu_backend();
    let gpu_label = backend.label().to_owned();
    let mut rep = LoraToolchainReport {
        probed: true,
        gpu_backend: gpu_label.clone(),
        ram_gib,
        ..LoraToolchainReport::default()
    };
    let sidecar_name =
        cloak_platform::PlatformCapabilities::current().executable_name("cloak-lora-runner");
    rep.sidecar_path = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            resolve_sidecar_path(
                Some(&exe),
                None,
                None,
                None,
                &[sidecar_name.as_str()],
                &[".", "../Helpers", "binaries", "../lib/regents-cloak"],
                &[],
                false,
                !cfg!(debug_assertions),
            )
        })
        .filter(|bin| verify_lora_sidecar(bin).is_ok());
    if cancel.load(Ordering::Acquire) {
        return rep;
    }
    let overall_deadline = Instant::now() + TOOLCHAIN_PROBE_TOTAL_BUDGET;
    for py in locate_python_interpreters(data_dir) {
        if cancel.load(Ordering::Acquire) || Instant::now() >= overall_deadline {
            break;
        }
        if let Some(candidate) = probe_single_python(&py, cancel, overall_deadline)
            && (rep.python_path.is_none() || candidate.rank() > rep.rank())
        {
            rep = LoraToolchainReport {
                probed: true,
                gpu_backend: rep.gpu_backend,
                ram_gib,
                sidecar_path: rep.sidecar_path,
                ..candidate
            };
            if rep.unsloth_ready() {
                break;
            }
        }
    }
    rep.active_runner = if rep.sidecar_path.is_some() {
        Some(LoraRunnerKind::Sidecar)
    } else if rep.unsloth_ready() {
        Some(LoraRunnerKind::Unsloth)
    } else if is_apple_silicon_host() && rep.has_mlx_lm {
        Some(LoraRunnerKind::MlxLm)
    } else {
        None
    };
    rep.summary = match rep.active_runner {
        Some(r) => format!(
            "Ready via {} · Python {} · {gpu_label} · {ram_gib} GB RAM",
            r.label(),
            rep.python_version.as_deref().unwrap_or("sidecar")
        ),
        None if rep.has_unsloth => "Unsloth detected, but torch/trl/datasets are incomplete. \
             Install full Unsloth toolchain to run local fine-tuning."
            .into(),
        None if rep.python_path.is_some() => {
            if is_apple_silicon_host() {
                "Install Unsloth toolchain to run local fine-tuning \
                 (or install `mlx-lm` in Python for Apple Silicon MLX LoRA)."
                    .into()
            } else {
                "Install Unsloth toolchain to run local fine-tuning \
                 (`unsloth`, `torch`, `trl`, `datasets`)."
                    .into()
            }
        }
        None => {
            "Install Unsloth toolchain to run local fine-tuning (no Python 3 runtime found).".into()
        }
    };
    rep
}

fn classify_jsonl_record(val: &Value) -> &'static str {
    if val.get("messages").is_some_and(Value::is_array) {
        "ChatML JSONL"
    } else if val.get("conversations").is_some_and(Value::is_array) {
        "ShareGPT JSONL"
    } else if val.get("prompt").is_some()
        && val.get("chosen").is_some()
        && val.get("rejected").is_some()
    {
        "DPO JSONL"
    } else if val.get("prompt").is_some() && val.get("reference_answer").is_some() {
        "GRPO JSONL"
    } else if (val.get("prompt").is_some() || val.get("instruction").is_some())
        && (val.get("completion").is_some() || val.get("output").is_some())
    {
        "Prompt/Completion JSONL"
    } else {
        "Custom JSONL"
    }
}

fn resolve_safe_dataset_file(raw_path: &Path) -> Result<(PathBuf, bool, bool), String> {
    reject_secret_path("Dataset path", raw_path)?;
    check_engine_path(raw_path, "dataset path")?;
    let meta = fs::symlink_metadata(raw_path)
        .map_err(|_| "Dataset path does not exist or cannot be inspected.".to_string())?;
    if meta.is_dir() {
        let train = raw_path.join("train.jsonl");
        let valid = raw_path.join("valid.jsonl");
        check_engine_path(&train, "train.jsonl")?;
        if fs::symlink_metadata(&valid).is_ok_and(|m| m.file_type().is_symlink())
            || reject_symlink_path(&valid).is_err()
        {
            return Err("Refusing symlink `valid.jsonl` inside dataset folder.".into());
        }
        reject_windows_reparse_points(&valid, "Refused reparse point valid.jsonl.")?;
        let has_v = fs::symlink_metadata(&valid).is_ok_and(|m| m.file_type().is_file());
        Ok((train, true, has_v))
    } else {
        let has_v = raw_path
            .parent()
            .map(|p| p.join("valid.jsonl"))
            .is_some_and(|v| {
                reject_symlink_path(&v).is_ok()
                    && reject_windows_reparse_points(&v, "").is_ok()
                    && fs::symlink_metadata(&v).is_ok_and(|m| m.file_type().is_file())
            });
        Ok((raw_path.to_path_buf(), false, has_v))
    }
}

fn open_lora_dataset(path: &Path, is_directory: bool) -> Result<(fs::File, fs::Metadata), String> {
    open_regular_file_no_follow(path, "dataset JSONL")
        .map_err(|err| format!("Could not open dataset: {err}"))?
        .ok_or_else(|| {
            Format::pick(
                is_directory,
                "Dataset folder must contain a non-symlink `train.jsonl` file.",
                "Selected dataset file was not found.",
            )
            .into()
        })
}

fn inspect_lora_dataset_blocking(raw_path: &Path) -> Result<LoraDatasetPreview, String> {
    let (inspected_file, is_directory, has_valid_split) = resolve_safe_dataset_file(raw_path)?;
    let (file, fmeta) = open_lora_dataset(&inspected_file, is_directory)?;
    let file_bytes = fmeta.len();
    let hit_byte_cap = file_bytes > MAX_DATASET_INSPECT_BYTES;
    let mut reader = BufReader::new(file.take(MAX_DATASET_INSPECT_BYTES));
    let mut row_count = 0usize;
    let mut invalid_lines = 0usize;
    let mut row_count_capped = hit_byte_cap;
    let mut schema_label = "Empty JSONL";
    let mut excerpt_lines = Vec::new();
    let mut bytes_read = 0u64;
    let mut raw_line = Vec::new();
    loop {
        raw_line.clear();
        let n = match reader.read_until(b'\n', &mut raw_line) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                invalid_lines += 1;
                break;
            }
        };
        bytes_read = bytes_read.saturating_add(n as u64);
        // Ignore the final truncated partial record when reading stops at the byte cap.
        if hit_byte_cap
            && bytes_read >= MAX_DATASET_INSPECT_BYTES
            && raw_line.last() != Some(&b'\n')
        {
            row_count_capped = true;
            break;
        }
        let Ok(line) = std::str::from_utf8(&raw_line) else {
            invalid_lines += 1;
            continue;
        };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if row_count + invalid_lines >= MAX_DATASET_SCAN_LINES {
            row_count_capped = true;
            break;
        }
        match serde_json::from_str::<Value>(t) {
            Ok(v) if v.is_object() => {
                if row_count == 0 {
                    schema_label = classify_jsonl_record(&v);
                }
                if excerpt_lines.len() < MAX_DATASET_PREVIEW_LINES {
                    excerpt_lines.push(Format::end_truncate(t, 200));
                }
                row_count += 1;
            }
            _ => invalid_lines += 1,
        }
    }
    Ok(LoraDatasetPreview {
        selected_path: raw_path.to_path_buf(),
        inspected_file,
        is_directory,
        has_valid_split,
        schema_label,
        row_count,
        row_count_capped,
        invalid_lines,
        file_bytes,
        excerpt_lines,
    })
}

fn peek_dataset_schema_blocking(raw_path: &Path) -> Result<&'static str, String> {
    let (inspected_file, is_directory, _) = resolve_safe_dataset_file(raw_path)?;
    let (file, _) = open_lora_dataset(&inspected_file, is_directory)?;
    let mut reader = BufReader::new(file.take(MAX_DATASET_PEEK_BYTES));
    let mut raw_line = Vec::new();
    for _ in 0..1000 {
        raw_line.clear();
        match reader.read_until(b'\n', &mut raw_line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(line) = std::str::from_utf8(&raw_line)
                    && let Ok(v) = serde_json::from_str::<Value>(line.trim())
                    && v.is_object()
                {
                    return Ok(classify_jsonl_record(&v));
                }
            }
        }
    }
    Ok("Empty JSONL")
}

fn schema_incompatibility_reason(runner: LoraRunnerKind, schema: &str) -> Option<&'static str> {
    match runner {
        LoraRunnerKind::MlxLm
            if matches!(schema, "ShareGPT JSONL" | "DPO JSONL" | "GRPO JSONL") =>
        {
            Some(
                "mlx_lm.lora SFT expects ChatML JSONL (`messages`) or prompt/completion rows. \
                 Re-export as ChatML JSONL in Local → Recipes, or install Unsloth.",
            )
        }
        LoraRunnerKind::Unsloth if matches!(schema, "DPO JSONL" | "GRPO JSONL") => Some(
            "Cloak's Unsloth runner uses SFTTrainer (ChatML, ShareGPT, or prompt/completion). \
             DPO and GRPO require a preference or RL trainer.",
        ),
        _ => None,
    }
}

fn validate_path_token(label: &str, raw: &str) -> Result<String, String> {
    let t = raw.trim();
    let p = Path::new(t);
    if t.is_empty() {
        return Err(format!("{label} is required."));
    }
    if t.starts_with('-') || t.contains(['\0', '\n', '\r']) {
        return Err(format!(
            "{label} cannot start with '-' or contain control chars."
        ));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("{label} cannot contain '..' traversal segments."));
    }
    reject_secret_path(label, p)?;
    Ok(t.to_string())
}

fn parse_lora_form_values(
    rank_s: &str,
    alpha_s: &str,
    epochs_s: &str,
    lr_s: &str,
    dataset_rows: Option<usize>,
    errors: &mut Vec<String>,
) -> LoraFormValues {
    let mut integer = |raw: &str, label: &str, min, max, default| match raw.trim().parse::<u32>() {
        Ok(value) if (min..=max).contains(&value) => value,
        _ => {
            errors.push(format!(
                "{label} must be an integer between {min} and {max}."
            ));
            default
        }
    };
    let rank = integer(rank_s, "Rank (r)", 4, 128, 16);
    let alpha = integer(alpha_s, "Alpha", 1, 512, 32);
    let epochs = integer(epochs_s, "Epochs", 1, 20, 3);
    let lr = match lr_s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && (1e-6..=1e-2).contains(&v) => v,
        _ => {
            errors.push("Learning rate must be a finite value between 1e-6 and 1e-2.".into());
            2e-4
        }
    };
    let computed_iters = dataset_rows
        .filter(|&n| n > 0)
        .map(|n| n.saturating_mul(epochs as usize).clamp(20, 10_000) as u32)
        .unwrap_or_else(|| epochs.saturating_mul(100).clamp(20, 10_000));
    LoraFormValues {
        rank,
        alpha,
        epochs,
        learning_rate: lr,
        computed_iters,
    }
}

fn load_lora_jobs_readonly(data_dir: &Path) -> Result<Vec<LoraTrainingJob>, String> {
    let path = data_dir.join("lora-jobs.json");
    check_engine_path(&path, "lora-jobs.json")?;
    let loaded = read_bounded_json::<Vec<LoraTrainingJob>>(&path, MAX_LORA_JOBS_BYTES)
        .map_err(|e| format!("Could not read lora-jobs.json (kept intact): {e}"))?;
    Ok(loaded.unwrap_or_default())
}

fn canonical_data_root(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

fn stage_jsonl_split_for_mlx(
    source_file: &Path,
    adapter_out_dir: &Path,
) -> Result<PathBuf, String> {
    let Some(bytes) =
        read_bounded_regular_file_if_present(source_file, MAX_DATASET_INSPECT_BYTES, "dataset")
            .map_err(|e| format!("Could not read dataset JSONL: {e}"))?
    else {
        return Err("Dataset JSONL file was not found.".into());
    };
    let text =
        String::from_utf8(bytes).map_err(|_| "Dataset JSONL must be valid UTF-8.".to_string())?;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err("Dataset JSONL contains no rows.".into());
    }
    let staged = adapter_out_dir.join("dataset");
    check_engine_path(&staged, "dataset staging dir")?;
    make_owner_only_dir(&staged)
        .map_err(|e| format!("Could not create dataset staging dir: {e}"))?;
    let train_out = staged.join("train.jsonl");
    let valid_out = staged.join("valid.jsonl");
    reject_symlink_path(&train_out)
        .map_err(|_| "Refused symlink staged train.jsonl.".to_string())?;
    reject_symlink_path(&valid_out)
        .map_err(|_| "Refused symlink staged valid.jsonl.".to_string())?;
    reject_windows_reparse_points(&train_out, "Refused reparse point staged train.jsonl.")?;
    reject_windows_reparse_points(&valid_out, "Refused reparse point staged valid.jsonl.")?;
    let (train_rows, valid_rows) = if lines.len() >= 2 {
        let val_n = (lines.len() / 10).max(1);
        (&lines[..lines.len() - val_n], &lines[lines.len() - val_n..])
    } else {
        (&lines[..], &lines[..])
    };
    let join_nl = |s: &[&str]| format!("{}\n", s.join("\n"));
    write_owner_only_atomically(&train_out, join_nl(train_rows).as_bytes())
        .map_err(|e| format!("Could not stage train.jsonl: {e}"))?;
    write_owner_only_atomically(&valid_out, join_nl(valid_rows).as_bytes())
        .map_err(|e| format!("Could not stage valid.jsonl: {e}"))?;
    Ok(staged)
}

fn prepare_lora_dataset_dir_for_mlx(
    dataset_path: &Path,
    adapter_out_dir: &Path,
) -> Result<PathBuf, String> {
    let (train_file, is_dir, has_valid) = resolve_safe_dataset_file(dataset_path)?;
    if is_dir {
        if !fs::symlink_metadata(&train_file).is_ok_and(|m| m.file_type().is_file()) {
            return Err("Dataset folder must contain a non-symlink `train.jsonl`.".into());
        }
        if has_valid {
            return Ok(dataset_path.to_path_buf());
        }
        // `mlx_lm.lora` requires `valid.jsonl`; stage a split without mutating the source folder.
        return stage_jsonl_split_for_mlx(&train_file, adapter_out_dir);
    }
    stage_jsonl_split_for_mlx(&train_file, adapter_out_dir)
}

impl ValidatedLoraForm {
    fn job_spec(&self, dataset_dir: String, adapter_out_dir: String) -> LoraTrainingJobSpec {
        LoraTrainingJobSpec {
            model_repo_or_path: self.base_model.clone(),
            dataset_dir,
            adapter_out_dir,
            iters: self.values.computed_iters,
            lora_rank: self.values.rank,
            batch_size: 1,
            learning_rate: self.values.learning_rate,
            max_seq_length: 2048,
            resume_adapter_file: None,
            early_stop_patience: 3,
        }
    }
}

fn save_lora_job_config(
    data_dir: &Path,
    form: &ValidatedLoraForm,
    schema_label: &str,
    runner_label: &str,
    stage_mlx_dataset: bool,
) -> Result<(LoraTrainingJob, PathBuf, PathBuf), String> {
    check_engine_path(data_dir, "data directory")?;
    reject_secret_path("Dataset path", &form.dataset_path)?;
    if fs::symlink_metadata(&form.dataset_path).is_ok_and(|m| m.file_type().is_symlink())
        || reject_symlink_path(&form.dataset_path).is_err()
    {
        return Err("Refused symlink dataset path.".to_string());
    }
    reject_windows_reparse_points(&form.dataset_path, "Refused reparse point dataset path.")?;
    if fs::symlink_metadata(&form.dataset_path).is_ok_and(|m| m.file_type().is_dir()) {
        for name in ["train.jsonl", "valid.jsonl"] {
            check_engine_path(&form.dataset_path.join(name), name)?;
        }
    }
    make_owner_only_dir(data_dir).map_err(|e| format!("Could not prepare data directory: {e}"))?;
    let canon_root = canonical_data_root(data_dir);
    let jobs_path = canon_root.join("lora-jobs.json");
    check_engine_path(&jobs_path, "lora-jobs.json")?;
    let path = &form.dataset_path;
    let dataset_dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let dataset_dir_str = dataset_dir.to_string_lossy().into_owned();
    let spec = form.job_spec(dataset_dir_str, form.output_dir_rel_or_abs.clone());
    with_io_lock(&jobs_path, || {
        reject_symlink_path(&jobs_path)
            .map_err(|_| "Refused symlink lora-jobs.json.".to_string())?;
        let store = LoraJobStore::new(&canon_root);
        let mut job = store.propose_job(spec)?;
        let out_dir = PathBuf::from(&job.spec.adapter_out_dir);
        let cfg_path = lora_job_config_path(&job.spec);
        reject_symlink_path(&cfg_path)
            .map_err(|_| "Refused symlink lora_config.yaml.".to_string())?;
        let cfg_yaml = if form.values.alpha == form.values.rank.saturating_mul(2) {
            render_mlx_lora_config_yaml(form.values.rank, None)
        } else {
            format!(
                "lora_parameters:\n  rank: {}\n  scale: {}.0\n  dropout: 0.0\n",
                form.values.rank, form.values.alpha
            )
        };
        write_owner_only_atomically(&cfg_path, cfg_yaml.as_bytes())
            .map_err(|e| format!("Could not write lora_config.yaml: {e}"))?;
        if stage_mlx_dataset {
            let staged = prepare_lora_dataset_dir_for_mlx(&form.dataset_path, &out_dir)?;
            let staged_str = staged.to_string_lossy().into_owned();
            if staged_str != job.spec.dataset_dir {
                job.spec.dataset_dir = staged_str;
                job.argv = build_mlx_lora_argv(&job.spec);
                let mut all = store.load()?;
                if let Some(entry) = all.iter_mut().find(|j| j.job_id == job.job_id) {
                    *entry = job.clone();
                }
                store.save(&all)?;
            }
        }
        let recipe_path = out_dir.join("unsloth_recipe.json");
        reject_symlink_path(&recipe_path)
            .map_err(|_| "Refused symlink unsloth_recipe.json.".to_string())?;
        let recipe = json!({
            "schemaVersion": 1,
            "jobId": job.job_id,
            "createdAt": job.created_at,
            "runner": runner_label,
            "baseModel": form.base_model,
            "datasetPath": form.dataset_path.to_string_lossy(),
            "datasetDir": job.spec.dataset_dir,
            "datasetSchema": schema_label,
            "adapterOutDir": job.spec.adapter_out_dir,
            "loraRank": form.values.rank,
            "loraAlpha": form.values.alpha,
            "epochs": form.values.epochs,
            "iters": form.values.computed_iters,
            "learningRate": form.values.learning_rate,
            "batchSize": job.spec.batch_size,
            "maxSeqLength": job.spec.max_seq_length,
            "mlxConfigYaml": cfg_path.to_string_lossy(),
            "mlxArgv": job.argv,
        });
        let recipe_bytes = serde_json::to_vec_pretty(&recipe).map_err(|e| e.to_string())?;
        write_owner_only_atomically(&recipe_path, &recipe_bytes)
            .map_err(|e| format!("Could not write unsloth_recipe.json: {e}"))?;
        if runner_label == LoraRunnerKind::Unsloth.label() {
            let script_path = out_dir.join("train_unsloth.py");
            reject_symlink_path(&script_path)
                .map_err(|_| "Refused symlink train_unsloth.py.".to_string())?;
            write_owner_only_atomically(&script_path, UNSLOTH_RUNNER_SCRIPT.as_bytes())
                .map_err(|e| format!("Could not write train_unsloth.py: {e}"))?;
        }
        Ok((job, recipe_path, out_dir))
    })
}

fn update_lora_job_status(
    data_dir: &Path,
    job_id: &str,
    status: &str,
    latest_metric: Option<&LoraMetricsPoint>,
    only_if_running: bool,
) -> bool {
    if reject_symlink_path(data_dir).is_err() {
        return false;
    }
    let canon = canonical_data_root(data_dir);
    let jobs_path = canon.join("lora-jobs.json");
    if reject_symlink_path(&jobs_path).is_err()
        || reject_windows_reparse_points(&jobs_path, "").is_err()
    {
        return false;
    }
    with_io_lock(&jobs_path, || {
        let store = LoraJobStore::new(&canon);
        let mut jobs = store.load()?;
        let Some(entry) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Ok(());
        };
        if only_if_running && entry.status != "running" {
            return Ok(());
        }
        entry.status = status.to_string();
        entry.updated_at = chrono::Utc::now().to_rfc3339();
        if let Some(pt) = latest_metric {
            entry.metrics.push(pt.clone());
            if entry.metrics.len() > 200 {
                let drain = entry.metrics.len() - 200;
                entry.metrics.drain(..drain);
            }
        }
        store.save(&jobs)
    })
    .is_ok()
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn format_reproducible_lora_cli(
    data_dir: &Path,
    form: &ValidatedLoraForm,
    runner: Option<LoraRunnerKind>,
    schema: Option<&str>,
) -> String {
    let raw_out = Path::new(&form.output_dir_rel_or_abs);
    let out_dir = if raw_out.is_relative() {
        data_dir.join(raw_out)
    } else {
        raw_out.to_path_buf()
    };
    let quote_file = |name: &str| shell_quote(&out_dir.join(name).to_string_lossy());
    let recipe = quote_file("unsloth_recipe.json");
    match runner {
        Some(LoraRunnerKind::Sidecar) => format!("cloak-lora-runner --config {recipe}"),
        Some(LoraRunnerKind::Unsloth) => {
            if let Some(schema @ ("DPO JSONL" | "GRPO JSONL")) = schema {
                return format!(
                    "# {schema} requires TRL DPOTrainer/GRPOTrainer (saved recipe: {recipe})."
                );
            }
            let script = quote_file("train_unsloth.py");
            format!("python3 -u {script} --config {recipe}")
        }
        Some(LoraRunnerKind::MlxLm) | None => {
            if let Some(schema @ ("ShareGPT JSONL" | "DPO JSONL" | "GRPO JSONL")) = schema {
                return format!(
                    "# {schema} is not trained directly by mlx_lm.lora SFT; use Unsloth/TRL with {recipe}."
                );
            }
            let data_arg = if form
                .dataset_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                out_dir.join("dataset").to_string_lossy().into_owned()
            } else {
                form.dataset_path.to_string_lossy().into_owned()
            };
            let spec = form.job_spec(data_arg, out_dir.to_string_lossy().into_owned());
            let args: Vec<String> = build_mlx_lora_argv(&spec)
                .into_iter()
                .map(|a| shell_quote(&a))
                .collect();
            format!("python3 {}", args.join(" "))
        }
    }
}

const UNSLOTH_RUNNER_SCRIPT: &str = r#"import argparse, inspect, json, pathlib, sys
def _to_messages(row):
    if "messages" in row and isinstance(row["messages"], list):
        return row
    if "conversations" in row and isinstance(row["conversations"], list):
        role_map = {"human": "user", "gpt": "assistant", "system": "system"}
        return {"messages": [
            {"role": role_map.get(m.get("from", "user"), m.get("from", "user")),
             "content": str(m.get("value", ""))}
            for m in row["conversations"] if isinstance(m, dict)
        ]}
    prompt = row.get("prompt") if "prompt" in row else row.get("instruction")
    answer = row.get("completion") if "completion" in row else row.get("output")
    if prompt is not None and answer is not None:
        return {"messages": [
            {"role": "user", "content": str(prompt)},
            {"role": "assistant", "content": str(answer)},
        ]}
    return row
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", required=True)
    args = ap.parse_args()
    cfg = json.loads(pathlib.Path(args.config).read_text(encoding="utf-8"))
    from unsloth import FastLanguageModel
    from datasets import load_dataset
    from transformers import TrainerCallback
    from trl import SFTConfig, SFTTrainer
    dp = pathlib.Path(cfg["datasetPath"])
    data_file = str(dp / "train.jsonl") if dp.is_dir() else str(dp)
    ds = load_dataset("json", data_files=data_file, split="train")
    cols = set(ds.column_names)
    if {"chosen", "rejected"}.issubset(cols) or "reference_answer" in cols:
        sys.stderr.write("DPO/GRPO datasets require a preference or RL trainer.\n")
        sys.exit(2)
    if "messages" not in cols and (
        "conversations" in cols
        or (("prompt" in cols or "instruction" in cols)
            and ("completion" in cols or "output" in cols))
    ):
        ds = ds.map(_to_messages, remove_columns=list(cols))
    model, tok = FastLanguageModel.from_pretrained(
        model_name=cfg["baseModel"],
        max_seq_length=int(cfg["maxSeqLength"]),
        load_in_4bit=True,
    )
    model = FastLanguageModel.get_peft_model(
        model,
        r=int(cfg["loraRank"]),
        lora_alpha=int(cfg["loraAlpha"]),
        lora_dropout=0,
        target_modules=["q_proj","k_proj","v_proj","o_proj","gate_proj","up_proj","down_proj"],
        use_gradient_checkpointing="unsloth",
    )
    class _ProgressCb(TrainerCallback):
        def on_log(self, _args, state, _control, logs=None, **_kw):
            if logs and "loss" in logs:
                print(f"Iter {state.global_step}: Train loss {float(logs['loss']):.4f}", flush=True)
    kw = dict(
        model=model,
        train_dataset=ds,
        callbacks=[_ProgressCb()],
        args=SFTConfig(
            output_dir=cfg["adapterOutDir"],
            num_train_epochs=int(cfg["epochs"]),
            learning_rate=float(cfg["learningRate"]),
            per_device_train_batch_size=int(cfg["batchSize"]),
            logging_steps=1,
            report_to="none",
        ),
    )
    if "processing_class" in inspect.signature(SFTTrainer.__init__).parameters:
        kw["processing_class"] = tok
    else:
        kw["tokenizer"] = tok
    SFTTrainer(**kw).train()
    model.save_pretrained(cfg["adapterOutDir"])
    tok.save_pretrained(cfg["adapterOutDir"])
    print("CLOAK_UNSLOTH_DONE", flush=True)
if __name__ == "__main__":
    main()
"#;

enum LoraRunEvent {
    Line(String),
    Metric(LoraMetricsPoint),
    Exited {
        code: Option<i32>,
        status: &'static str,
    },
}

// ============================================================================
// 7. Per-Window State Embedded in `LocalUiState`
// ============================================================================

#[derive(Default)]
pub(crate) struct LocalEnginesInputs {
    pub custom_endpoint: Option<Entity<InputState>>,
    pub mlx_model_path: Option<Entity<InputState>>,
    pub muse_model_path: Option<Entity<InputState>>,
    pub lora_base_model: Option<Entity<InputState>>,
    pub lora_dataset_path: Option<Entity<InputState>>,
    pub lora_output_dir: Option<Entity<InputState>>,
    pub lora_rank: Option<Entity<InputState>>,
    pub lora_alpha: Option<Entity<InputState>>,
    pub lora_epochs: Option<Entity<InputState>>,
    pub lora_lr: Option<Entity<InputState>>,
}

#[derive(Clone, Copy)]
enum EnginePath {
    Mlx,
    Muse,
    Dataset(bool),
}

impl LocalEnginesInputs {
    pub(crate) fn init(window: &mut Window, cx: &mut App) -> Self {
        let mlx_model_path = mlx_backend::MlxBackendState::init_input(window, cx);
        let muse_model_path = muse_backend::MuseBackendState::init_input(window, cx);
        let mut input = |ph: &'static str, init: &'static str, max_len: usize| {
            Some(cx.new(|cx| {
                let mut st = cloak_ui_kit::InputCap::capped_input(window, cx, ph, max_len);
                if !init.is_empty() {
                    st.set_value(init.to_owned(), window, cx);
                }
                st
            }))
        };
        Self {
            custom_endpoint: input(
                "Custom loopback URL (e.g. http://127.0.0.1:8800 for oMLX)",
                "",
                512,
            ),
            mlx_model_path,
            muse_model_path,
            lora_base_model: input(
                "Local model folder or Hugging Face repo ID (e.g. mlx-community/Qwen3-4B-4bit)",
                "",
                4_096,
            ),
            lora_dataset_path: input(
                "Path to scrubbed .jsonl file or folder containing train.jsonl...",
                "",
                4_096,
            ),
            lora_output_dir: input(
                "Adapter output folder inside Cloak data dir (e.g. adapters/my-lora)",
                "adapters/lora-run-1",
                4_096,
            ),
            lora_rank: input("4–128", "16", 32),
            lora_alpha: input("1–512", "32", 32),
            lora_epochs: input("1–20", "3", 32),
            lora_lr: input("1e-6–1e-2", "2e-4", 32),
        }
    }
}

pub(crate) struct LocalEnginesState {
    pub inputs: LocalEnginesInputs,
    pub last_service_generation: u64,
    pub _workspace_sphere_sub: Option<Subscription>,

    // Monotonic generation tokens (Invariant #2)
    pub scan_gen: u64,
    pub config_gen: u64,
    pub lora_probe_gen: u64,
    pub lora_dataset_gen: u64,
    pub lora_jobs_gen: u64,
    pub lora_run_gen: u64,

    // Discovery & endpoint approval
    pub scanning_servers: bool,
    pub active_scan: Option<ActiveScanHandle>,
    pub discovered_servers: Vec<DiscoveredLocalServer>,
    pub last_scan_label: Option<String>,
    pub last_scan_at: Option<Instant>,
    pub config_loaded: bool,
    pub config: LocalEnginesConfig,
    pub config_error: Option<String>,
    pub config_notice: Option<String>,

    // Apple Silicon managed MLX runtime (cohesive hardware backend module)
    pub mlx: mlx_backend::MlxBackendState,
    // Managed ExecuTorch local video/vision/text runtime (macOS arm64 & Linux x86_64)
    pub muse: muse_backend::MuseBackendState,

    // Unsloth / MLX LoRA Studio
    pub lora_probing: bool,
    pub lora_probe_handle: Option<ActiveScanHandle>,
    pub lora_toolchain: LoraToolchainReport,
    pub lora_dataset_loading: bool,
    pub lora_dataset_preview: Option<LoraDatasetPreview>,
    pub lora_dataset_error: Option<String>,
    pub lora_jobs_loaded: bool,
    pub lora_jobs: Vec<LoraTrainingJob>,
    pub lora_jobs_error: Option<String>,
    pub lora_action_notice: Option<String>,
    pub lora_action_error: Option<String>,
    pub lora_run_handle: Option<ActiveLoraRunHandle>,
    pub lora_run: LoraRunView,
    pub lora_run_uses_remote_ref: bool,
}

impl Default for LocalEnginesState {
    fn default() -> Self {
        Self {
            inputs: LocalEnginesInputs::default(),
            last_service_generation: 0,
            _workspace_sphere_sub: None,
            scan_gen: 1,
            config_gen: 1,
            lora_probe_gen: 1,
            lora_dataset_gen: 1,
            lora_jobs_gen: 1,
            lora_run_gen: 1,
            scanning_servers: false,
            active_scan: None,
            discovered_servers: Vec::new(),
            last_scan_label: None,
            last_scan_at: None,
            config_loaded: false,
            config: LocalEnginesConfig::default(),
            config_error: None,
            config_notice: None,
            mlx: mlx_backend::MlxBackendState::default(),
            muse: muse_backend::MuseBackendState::default(),
            lora_probing: false,
            lora_probe_handle: None,
            lora_toolchain: LoraToolchainReport::default(),
            lora_dataset_loading: false,
            lora_dataset_preview: None,
            lora_dataset_error: None,
            lora_jobs_loaded: false,
            lora_jobs: Vec::new(),
            lora_jobs_error: None,
            lora_action_notice: None,
            lora_action_error: None,
            lora_run_handle: None,
            lora_run: LoraRunView::default(),
            lora_run_uses_remote_ref: false,
        }
    }
}

impl LocalEnginesState {
    fn capture_run(&self, ui: &Entity<LocalUiState>, generation: fn(&Self) -> u64) -> EngineRun {
        EngineRun {
            ui: ui.downgrade(),
            generation,
            expected: generation(self),
        }
    }

    pub(crate) fn cancel_server_scan(&mut self) {
        self.scan_gen = self.scan_gen.saturating_add(1);
        self.active_scan = None;
        self.scanning_servers = false;
    }

    pub(crate) fn has_active_online_lora(&self) -> bool {
        self.lora_run_uses_remote_ref && (self.lora_run.running || self.lora_run_handle.is_some())
    }

    pub(crate) fn matching_dataset_preview(
        &self,
        dataset_raw: &str,
    ) -> Option<&LoraDatasetPreview> {
        let trimmed = dataset_raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let target = expand_tilde(trimmed);
        self.lora_dataset_preview
            .as_ref()
            .filter(|p| p.selected_path == target)
    }

    fn selected_lora_dataset(&self, cx: &App) -> Option<&LoraDatasetPreview> {
        self.matching_dataset_preview(&read_input_trimmed(&self.inputs.lora_dataset_path, cx))
    }

    fn read_validated_lora_form(
        &self,
        cx: &App,
    ) -> (LoraFormValues, Result<ValidatedLoraForm, Vec<String>>) {
        let input = &self.inputs;
        let dataset_raw = read_input_trimmed(&input.lora_dataset_path, cx);
        let mut errors = Vec::new();
        let values = parse_lora_form_values(
            &read_input_trimmed(&input.lora_rank, cx),
            &read_input_trimmed(&input.lora_alpha, cx),
            &read_input_trimmed(&input.lora_epochs, cx),
            &read_input_trimmed(&input.lora_lr, cx),
            self.matching_dataset_preview(&dataset_raw)
                .map(|p| p.row_count),
            &mut errors,
        );
        let mut token = |label: &str, raw: &str| {
            validate_path_token(label, raw).unwrap_or_else(|error| {
                errors.push(error);
                String::new()
            })
        };
        let base = token(
            "Base model",
            &read_input_trimmed(&input.lora_base_model, cx),
        );
        let dataset = token("Dataset path", &dataset_raw);
        let out_dir = token(
            "Output directory",
            &read_input_trimmed(&input.lora_output_dir, cx),
        );
        if !errors.is_empty() {
            return (values, Err(errors));
        }
        let is_local = looks_like_local_path(&base);
        let resolved_base = if is_local {
            expand_tilde(&base).to_string_lossy().into_owned()
        } else {
            base
        };
        (
            values,
            Ok(ValidatedLoraForm {
                base_model: resolved_base,
                is_local_model: is_local,
                dataset_path: expand_tilde(&dataset),
                output_dir_rel_or_abs: out_dir,
                values,
            }),
        )
    }

    pub(crate) fn cancel_online_lora(&mut self) {
        if self.has_active_online_lora() {
            self.stop_lora_run("Stopped LoRA run because privacy mode disallowed remote pulls.");
        }
    }

    fn finish_lora_run(&mut self, summary: String) {
        self.lora_run_handle = None;
        self.lora_run_uses_remote_ref = false;
        self.lora_run.running = false;
        self.lora_run.status_line = Some(summary);
    }

    fn stop_lora_run(&mut self, reason: &str) {
        self.lora_run_gen = self.lora_run_gen.saturating_add(1);
        self.lora_run_handle = None;
        self.lora_run_uses_remote_ref = false;
        if self.lora_run.running {
            self.lora_run.running = false;
            self.lora_run.status_line = Some(reason.to_string());
        }
    }

    pub(crate) fn on_enter_break_ui(&mut self) {
        if let Some(h) = &self.lora_run_handle {
            // A launch still awaiting its job ID is finalized by the rejected-install path.
            if let Some(id) = &self.lora_run.job_id
                && update_lora_job_status(&h.data_dir, id, "cancelled", None, true)
            {
                h.suppress_disk_persist.store(true, Ordering::Release);
            }
            self.lora_jobs.clear();
            self.lora_jobs_loaded = false;
        }
        self.cancel_all(false);
    }

    pub(crate) fn cancel_all(&mut self, locked: bool) {
        self.cancel_server_scan();
        self.config_gen = self.config_gen.saturating_add(1);
        self.lora_probe_gen = self.lora_probe_gen.saturating_add(1);
        self.lora_probe_handle = None;
        self.lora_probing = false;
        self.lora_dataset_gen = self.lora_dataset_gen.saturating_add(1);
        self.lora_dataset_loading = false;
        self.lora_jobs_gen = self.lora_jobs_gen.saturating_add(1);
        self.stop_lora_run(Format::pick(
            locked,
            "Stopped on session lock / system sleep.",
            "Stopped.",
        ));
        self.mlx.cancel_all();
        self.muse.cancel_all();
    }
}

// ============================================================================
// 8. BreakUI Deterministic Preview Data (Zero Disk / Port / Subprocess I/O)
// ============================================================================

fn break_ui_servers(mode: BreakUiMode) -> Vec<DiscoveredLocalServer> {
    let preview = |kind: &str, port, context: Option<u32>| {
        let mut server = server_snapshot(
            kind,
            format!("http://127.0.0.1:{port}"),
            Some("ready".into()),
            (None, vec!["External · Unverified".into()]),
            Vec::new(),
        );
        if context.is_some() {
            server.best_evidence = Some(EvidenceSource::ProviderDeclared);
            server.max_context_limit = context;
            server.capability_badges = vec!["chat".into(), "tools".into()];
        }
        server
    };
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => {
            let mut server = preview("Ollama", 11434, Some(32_768));
            let model = "qwen3:8b".to_owned();
            server
                .model_capabilities
                .insert(model.clone(), server.capability_badges.clone());
            server.models.push(model);
            vec![server]
        }
        BreakUiMode::WorstCase => {
            let mut studio = preview("LM Studio", 1234, Some(131_072));
            studio.models = vec![
                "organization-with-very-long-name/qwen3-vl-235b-a22b-ud-q3-k-xl-preview".into(),
                "nomic-embed-text-v1.5".into(),
            ];
            studio.capability_badges =
                ["chat", "embeddings", "structured_output", "tools", "vision"]
                    .map(str::to_owned)
                    .into();
            studio.server_version = Some("0.3.99".into());
            let mut mlx = preview("mlx-serve", 11234, None);
            mlx.health_status = Some("warming".into());
            mlx.server_version = Some("v26.11.0".into());
            mlx.caveat_badges.extend([
                "Warming model (HTTP 503)".to_owned(),
                "Upgrade v26.11.0 to v26.12.4+".to_owned(),
            ]);
            vec![studio, mlx]
        }
        BreakUiMode::Huge => (0..12)
            .map(|i| DiscoveredLocalServer {
                models: (0..4).map(|m| format!("preview-model-{i}-{m}")).collect(),
                ..preview(
                    Format::pick(i % 2 == 0, "Ollama", "oMLX"),
                    18_000 + i,
                    Some(65_536),
                )
            })
            .collect(),
    }
}

// ============================================================================
// 9. WorkspaceWindow Lifecycle, Triggers & Renderers
// ============================================================================

impl DiscoveredLocalServer {
    fn model_summary(&self) -> String {
        let count = self.models.len();
        let mut summary = Format::plural(count, "model", "models");
        if count == 0 {
            summary.push_str(" loaded");
        }
        for (ix, model) in self.models.iter().take(3).enumerate() {
            summary.push_str(Format::pick(ix == 0, ": ", ", "));
            summary.push_str(&Format::middle_truncate(model, 44));
        }
        if count > 3 {
            summary.push_str(&format!(" (+{} more)", count - 3));
        }
        if let Some(source) = self.best_evidence {
            summary.push_str(" · ");
            summary.push_str(source.label());
        }
        if let Some(limit) = self.max_context_limit {
            summary.push_str(&format!(" · max ctx {limit}"));
        }
        summary
    }

    fn badges(&self, cx: &App) -> Option<Div> {
        if self.capability_badges.is_empty() && self.caveat_badges.is_empty() {
            return None;
        }
        let caps = self
            .capability_badges
            .iter()
            .map(|cap| StatusPill::label(cap.clone(), NoticeTone::InfoBlue, cx));
        let caveats = self.caveat_badges.iter().map(|cav| {
            let tone = if cav.contains("RAM-Only") {
                NoticeTone::LiveGreen
            } else {
                NoticeTone::SecurityOrange
            };
            StatusPill::label(cav.clone(), tone, cx)
        });
        Some(UiSurface::bar().gap_1().children(caps).children(caveats))
    }
}

/// A late background result may update only the run that started it.
struct EngineRun {
    ui: WeakEntity<LocalUiState>,
    generation: fn(&LocalEnginesState) -> u64,
    expected: u64,
}

impl EngineRun {
    fn active(&self, cx: &AsyncApp, active: impl FnOnce(&LocalEnginesState) -> bool) -> bool {
        self.ui
            .read_with(cx, |s, _| {
                (self.generation)(&s.engines) == self.expected && active(&s.engines)
            })
            .unwrap_or(false)
    }

    fn try_update(
        &self,
        cx: &mut AsyncApp,
        apply: impl FnOnce(&mut LocalEnginesState) -> Option<()>,
    ) -> bool {
        self.ui
            .update(cx, |s, cx| {
                if (self.generation)(&s.engines) != self.expected || apply(&mut s.engines).is_none()
                {
                    return false;
                }
                cx.notify();
                true
            })
            .unwrap_or(false)
    }

    fn update(&self, cx: &mut AsyncApp, apply: impl FnOnce(&mut LocalEnginesState)) {
        self.try_update(cx, |engines| {
            apply(engines);
            Some(())
        });
    }

    fn install(
        &self,
        window: &WeakEntity<WorkspaceWindow>,
        service_generation: u64,
        cancel: &AtomicBool,
        cx: &mut AsyncApp,
        attach: impl FnOnce(&mut LocalEnginesState) -> Option<()>,
    ) -> bool {
        window
            .read_with(cx, |this, cx| {
                this.engine_session_current(service_generation, cx)
            })
            .unwrap_or(false)
            && !cancel.load(Ordering::Acquire)
            && self.try_update(cx, attach)
    }
}

fn choice_kind(selected: bool) -> Btn {
    if selected { Btn::Primary } else { Btn::Ghost }
}

fn engine_notice(
    id: &'static str,
    tone: NoticeTone,
    title: &'static str,
    body: Option<String>,
    cx: &App,
) -> Option<AnyElement> {
    body.map(|msg| bordered_alert_card(Some(id), tone, title, format!("{id}-text"), msg, None, cx))
}

impl WorkspaceWindow {
    pub(crate) fn select_models_studio_tab(&mut self, tab: StudioToolTab, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let prev = local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            let prev = s.studio_tab;
            s.studio_tab = tab;
            if prev == StudioToolTab::LocalServers && tab != StudioToolTab::LocalServers {
                s.engines.cancel_server_scan();
            }
            cx.notify();
            prev
        });
        if prev != tab {
            match tab {
                StudioToolTab::LocalServers => self.maybe_auto_refresh_local_engines(cx),
                StudioToolTab::LoraSpeculative => self.maybe_probe_lora_studio(cx),
                _ => {}
            }
        }
        cx.notify();
    }

    pub(crate) fn maybe_auto_refresh_local_engines(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let need_cfg = !ui.engines.config_loaded;
        let scan_due = !ui.engines.scanning_servers
            && ui
                .engines
                .last_scan_at
                .is_none_or(|t| t.elapsed() >= AUTO_SCAN_MIN_INTERVAL);
        let need_mlx = ui.engines.mlx.needs_probe();
        let need_muse = ui.engines.muse.needs_probe();

        if need_cfg {
            self.load_engines_config_async(cx);
        }
        if !self.service.is_fixture_mode() {
            if scan_due {
                self.trigger_loopback_server_scan(false, cx);
            }
            if need_mlx {
                self.trigger_mlx_detection(cx);
            }
            if need_muse {
                self.trigger_muse_detection(cx);
            }
        }
    }

    fn load_engines_config_async(&self, cx: &mut Context<Self>) {
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.config_gen,
            |s| s.engines.config_error = None,
            |data_dir| load_engines_config_readonly(&data_dir),
            |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok(cfg) => s.engines.config = cfg,
                    Err(err) => s.engines.config_error = Some(err),
                }
            },
            cx,
        );
    }

    fn mutate_engines_config_async(
        &self,
        mutate: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.config_gen,
            |s| {
                s.engines.config_error = None;
                s.engines.config_notice = None;
            },
            move |data_dir| mutate_engines_config_locked(&data_dir, mutate),
            |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok((cfg, note)) => {
                        s.engines.config = cfg;
                        s.engines.config_notice = Some(note);
                    }
                    Err(err) => s.engines.config_error = Some(err),
                }
            },
            cx,
        );
    }

    fn engine_session_current(&self, generation: u64, cx: &App) -> bool {
        let live = self.session.read(cx);
        !live.locked && live.service_generation == generation && !self.is_any_break_ui_active(cx)
    }

    fn spawn_engine_probe<T: Send + 'static>(
        &self,
        service_gen: u64,
        cancel: Arc<AtomicBool>,
        run: EngineRun,
        work: impl FnOnce(&Path, &AtomicBool) -> T + Send + 'static,
        apply: impl FnOnce(&mut LocalEnginesState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let data_dir = self.service.data_dir();
        let cancel_bg = Arc::clone(&cancel);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(&data_dir, &cancel_bg) })
                .await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            if !weak
                .read_with(cx, |this, cx| this.engine_session_current(service_gen, cx))
                .unwrap_or(false)
            {
                return;
            }
            run.update(cx, |engines| apply(engines, result));
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn trigger_loopback_server_scan(&self, manual: bool, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        let ent = local_ui_entity(&self.window_id, cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            if manual {
                ent.update(cx, |s, cx| {
                    s.engines.last_scan_label =
                        Some("Live port scanning is disabled in offline fixture mode.".into());
                    cx.notify();
                });
                cx.notify();
            }
            return;
        }
        if !manual
            && ent
                .read(cx)
                .engines
                .last_scan_at
                .is_some_and(|t| t.elapsed() < AUTO_SCAN_MIN_INTERVAL)
        {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (run, custom_endpoints, cfg_loaded) = ent.update(cx, |s, cx| {
            s.engines.scan_gen = s.engines.scan_gen.saturating_add(1);
            s.engines.active_scan = Some(ActiveScanHandle {
                cancel: Arc::clone(&cancel),
            });
            s.engines.scanning_servers = true;
            s.engines.last_scan_at = Some(Instant::now());
            cx.notify();
            (
                s.engines.capture_run(&ent, |e| e.scan_gen),
                s.engines.config.custom_endpoints.clone(),
                s.engines.config_loaded,
            )
        });
        self.spawn_engine_probe(
            sess.service_generation,
            cancel,
            run,
            move |data_dir, cancel| {
                let eps = if cfg_loaded {
                    custom_endpoints
                } else {
                    load_engines_config_readonly(data_dir)
                        .map(|c| c.custom_endpoints)
                        .unwrap_or(custom_endpoints)
                };
                let include_darkbloom =
                    cloak_core::darkbloom_host::read_darkbloom_local_handoff_enabled(data_dir);
                discover_local_servers_blocking(&eps, include_darkbloom, cancel)
            },
            |engines, (results, probed_n)| {
                engines.scanning_servers = false;
                engines.active_scan = None;
                let n_found = results.len();
                engines.discovered_servers = results;
                let ts = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
                engines.last_scan_label = Some(format!(
                    "Checked {probed_n} loopback endpoints at {ts} ({n_found} responding)."
                ));
            },
            cx,
        );
    }

    // ---- LoRA Studio triggers ----

    pub(crate) fn maybe_probe_lora_studio(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let need_jobs = !ui.engines.lora_jobs_loaded;
        let need_probe = !ui.engines.lora_toolchain.probed && !ui.engines.lora_probing;
        if need_jobs {
            self.load_lora_jobs_async(cx);
        }
        if need_probe && !self.service.is_fixture_mode() {
            self.trigger_lora_toolchain_probe(cx);
        }
    }

    fn load_lora_jobs_async(&self, cx: &mut Context<Self>) {
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_jobs_gen,
            |s| s.engines.lora_jobs_error = None,
            |data_dir| load_lora_jobs_readonly(&data_dir),
            |s, res, _| {
                s.engines.lora_jobs_loaded = true;
                match res {
                    Ok(jobs) => s.engines.lora_jobs = jobs,
                    Err(err) => s.engines.lora_jobs_error = Some(err),
                }
            },
            cx,
        );
    }

    fn trigger_lora_toolchain_probe(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        let ent = local_ui_entity(&self.window_id, cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            ent.update(cx, |s, cx| {
                s.engines.lora_action_notice =
                    Some("Host Python/Unsloth probing is disabled in offline fixture mode.".into());
                cx.notify();
            });
            cx.notify();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_probe_gen = s.engines.lora_probe_gen.saturating_add(1);
            s.engines.lora_probe_handle = Some(ActiveScanHandle {
                cancel: Arc::clone(&cancel),
            });
            s.engines.lora_probing = true;
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_probe_gen)
        });
        self.spawn_engine_probe(
            sess.service_generation,
            cancel,
            run,
            probe_lora_toolchain_blocking,
            |engines, report| {
                engines.lora_probing = false;
                engines.lora_probe_handle = None;
                engines.lora_toolchain = report;
            },
            cx,
        );
    }

    fn pick_engine_path(&self, target: EnginePath, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let expected_svc_gen = sess.service_generation;
        let ent = local_ui_entity(&self.window_id, cx);
        let e = &ent.read(cx).engines;
        let (title, directories, run, input) = match target {
            EnginePath::Mlx => (
                "Choose Local MLX Model Folder",
                true,
                e.capture_run(&ent, |e| e.mlx.runtime_gen()),
                e.inputs.mlx_model_path.clone(),
            ),
            EnginePath::Muse => (
                "Choose ExecuTorch (.pte / .ptn) Export Folder",
                true,
                e.capture_run(&ent, |e| e.muse.runtime_gen()),
                e.inputs.muse_model_path.clone(),
            ),
            EnginePath::Dataset(directories) => (
                Format::pick(
                    directories,
                    "Choose Dataset Folder (train.jsonl)",
                    "Choose Scrubbed JSONL Dataset File",
                ),
                directories,
                e.capture_run(&ent, |e| e.lora_run_gen),
                e.inputs.lora_dataset_path.clone(),
            ),
        };
        let win_h = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let still_valid = weak
                .read_with(cx, |this, cx| {
                    this.engine_session_current(expected_svc_gen, cx)
                })
                .unwrap_or(false)
                && run.active(cx, |e| match target {
                    EnginePath::Mlx => !e.mlx.is_busy(),
                    EnginePath::Muse => !e.muse.is_busy(),
                    EnginePath::Dataset(_) => !e.lora_run.running,
                });
            if !still_valid {
                return;
            }
            let display = path.to_string_lossy().into_owned();
            let _ = win_h.update(cx, |_, w, cx| {
                if let Some(slot) = input.as_ref() {
                    slot.update(cx, |st, cx| st.set_value(display, w, cx));
                }
            });
            let _ = weak.update(cx, |this, cx| match target {
                EnginePath::Mlx | EnginePath::Muse => cx.notify(),
                EnginePath::Dataset(_) => this.inspect_lora_dataset_path(path, cx),
            });
        })
        .detach();
    }

    fn inspect_lora_dataset_path(&self, path: PathBuf, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_dataset_gen,
            |s| {
                s.engines.lora_dataset_loading = true;
                s.engines.lora_dataset_error = None;
            },
            move |_| inspect_lora_dataset_blocking(&path),
            |s, res, _| {
                s.engines.lora_dataset_loading = false;
                match res {
                    Ok(prev) => s.engines.lora_dataset_preview = Some(prev),
                    Err(err) => {
                        s.engines.lora_dataset_preview = None;
                        s.engines.lora_dataset_error = Some(err);
                    }
                }
            },
            cx,
        );
    }

    fn lora_action_form(&self, cx: &mut Context<Self>) -> Option<ValidatedLoraForm> {
        let engines = &local_ui_entity(&self.window_id, cx).read(cx).engines;
        match engines.read_validated_lora_form(cx).1 {
            Ok(form) => Some(form),
            Err(errors) => {
                self.update_local_ui(cx, |s| s.engines.lora_action_error = Some(errors.join(" ")));
                None
            }
        }
    }

    fn save_lora_config_only(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(form) = self.lora_action_form(cx) else {
            return;
        };
        let engines = &local_ui_entity(&self.window_id, cx).read(cx).engines;
        let schema = engines
            .selected_lora_dataset(cx)
            .map_or("Uninspected JSONL", |p| p.schema_label);
        let runner = engines
            .lora_toolchain
            .active_runner
            .map_or("config-only", LoraRunnerKind::label);
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.engines.lora_jobs_gen,
            |s| {
                s.engines.lora_action_error = None;
                s.engines.lora_action_notice = None;
            },
            move |data_dir| {
                let (_, recipe_path, _) =
                    save_lora_job_config(&data_dir, &form, schema, runner, false)?;
                let jobs = load_lora_jobs_readonly(&data_dir)?;
                Ok::<(PathBuf, Vec<LoraTrainingJob>), String>((recipe_path, jobs))
            },
            |s, res, _| match res {
                Ok((recipe_path, jobs)) => {
                    s.engines.lora_jobs = jobs;
                    s.engines.lora_jobs_loaded = true;
                    s.engines.lora_action_notice = Some(format!(
                        "Saved reproducible config & job record (not started): {}",
                        recipe_path.display()
                    ));
                }
                Err(err) => s.engines.lora_action_error = Some(err),
            },
            cx,
        );
    }

    fn start_lora_training_run(&self, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        if sess.locked || self.service.is_fixture_mode() {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let engines = &ent.read(cx).engines;
        if self.is_any_break_ui_active(cx) || engines.lora_run.running {
            return;
        }
        let toolchain = engines.lora_toolchain.clone();
        let schema = engines.selected_lora_dataset(cx).map(|p| p.schema_label);
        let report_error = |message: &str, cx: &mut Context<Self>| {
            ent.update(cx, |state, cx| {
                state.engines.lora_action_error = Some(message.into());
                cx.notify();
            });
        };
        let Some(runner) = toolchain.active_runner else {
            return report_error("Install Unsloth toolchain to run local fine-tuning.", cx);
        };
        let Some(form) = self.lora_action_form(cx) else {
            return;
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        if !form.is_local_model && !online_ok {
            return report_error(
                "Downloading a Hugging Face base model requires Private cloud \
                 (with Offline Session off). Select a local non-symlink model folder.",
                cx,
            );
        }
        if let Some(reason) =
            schema.and_then(|schema| schema_incompatibility_reason(runner, schema))
        {
            return report_error(reason, cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let suppress_persist = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let total_iters = form.values.computed_iters;
        let uses_remote = !form.is_local_model;
        let data_dir = self.service.data_dir();
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_run_gen = s.engines.lora_run_gen.saturating_add(1);
            s.engines.lora_action_error = None;
            s.engines.lora_action_notice = None;
            s.engines.lora_run_uses_remote_ref = uses_remote;
            s.engines.lora_run = LoraRunView {
                running: true,
                runner_label: Some(runner.label()),
                output_dir: Some(form.output_dir_rel_or_abs.clone()),
                total_iters,
                status_line: Some(format!("Starting {}…", runner.label())),
                ..LoraRunView::default()
            };
            s.engines.lora_run_handle = Some(ActiveLoraRunHandle {
                data_dir: data_dir.clone(),
                cancel: Arc::clone(&cancel),
                suppress_disk_persist: Arc::clone(&suppress_persist),
                child: Arc::clone(&child_slot),
                _job: None,
            });
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_run_gen)
        });
        let data_dir_done = data_dir.clone();
        let expected_svc_gen = sess.service_generation;
        let offline_env = !online_ok || form.is_local_model;
        let cancel_prep = Arc::clone(&cancel);
        cx.spawn(async move |weak_self, cx| {
            let prep = cx
                .background_executor()
                .spawn(async move {
                    if cancel_prep.load(Ordering::Acquire) {
                        return Err("Cancelled before launch.".into());
                    }
                    if form.is_local_model && !is_local_model_dir(&form.base_model) {
                        return Err(
                            "Local base model path must be an existing non-symlink directory."
                                .into(),
                        );
                    }
                    let detected_schema = peek_dataset_schema_blocking(&form.dataset_path)?;
                    if let Some(reason) = schema_incompatibility_reason(runner, detected_schema) {
                        return Err(reason.into());
                    }
                    let sidecar = if runner == LoraRunnerKind::Sidecar {
                        let bin = toolchain
                            .sidecar_path
                            .as_ref()
                            .ok_or("cloak-lora-runner missing.")?;
                        verify_lora_sidecar(bin)?;
                        Some(Command::new(bin))
                    } else {
                        None
                    };
                    if cancel_prep.load(Ordering::Acquire) {
                        return Err("Cancelled before launch.".into());
                    }
                    let (job, recipe_path, out_dir) = save_lora_job_config(
                        &data_dir,
                        &form,
                        detected_schema,
                        runner.label(),
                        runner == LoraRunnerKind::MlxLm,
                    )?;
                    let mut cmd = if let Some(mut command) = sidecar {
                        command.arg("--config").arg(&recipe_path);
                        command
                    } else {
                        let python = toolchain
                            .python_path
                            .ok_or("Python 3 interpreter missing.")?;
                        let mut command = Command::new(python);
                        command.arg("-u");
                        if runner == LoraRunnerKind::MlxLm {
                            command.args(&job.argv);
                        } else {
                            command
                                .arg(out_dir.join("train_unsloth.py"))
                                .arg("--config")
                                .arg(&recipe_path);
                        }
                        command
                    };
                    cmd.env("PYTHONUNBUFFERED", "1")
                        .env("PYTHONDONTWRITEBYTECODE", "1")
                        .env("PYTHONSAFEPATH", "1")
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped());
                    if offline_env {
                        cmd.env("HF_HUB_OFFLINE", "1")
                            .env("TRANSFORMERS_OFFLINE", "1")
                            .env("HF_DATASETS_OFFLINE", "1")
                            .env("HF_HUB_DISABLE_TELEMETRY", "1")
                            .env("WANDB_MODE", "disabled")
                            .env("DO_NOT_TRACK", "1")
                            .env("TOKENIZERS_PARALLELISM", "false")
                            .env("NO_PROXY", "127.0.0.1,::1")
                            .env("no_proxy", "127.0.0.1,::1")
                            .env_remove("HTTP_PROXY")
                            .env_remove("HTTPS_PROXY")
                            .env_remove("ALL_PROXY")
                            .env_remove("http_proxy")
                            .env_remove("https_proxy")
                            .env_remove("all_proxy");
                    }
                    if cancel_prep.load(Ordering::Acquire) {
                        return Err("Cancelled before launch.".into());
                    }
                    let child = spawn_managed_child(cmd)
                        .map_err(|e| format!("Could not launch {}: {e}", runner.label()))?;
                    update_lora_job_status(&data_dir, &job.job_id, "running", None, false);
                    Ok::<(LoraTrainingJob, Child), String>((job, child))
                })
                .await;
            let (job, mut child) = match prep {
                Ok(pair) => pair,
                Err(err) => {
                    run.update(cx, |engines| {
                        engines.lora_run_handle = None;
                        engines.lora_run.running = false;
                        engines.lora_run.status_line = Some("Failed to start.".into());
                        engines.lora_action_error = Some(err);
                    });
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    return;
                }
            };
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let job_obj = ProcessJobObject::attach_pid(child.id()).ok();
            let job_id = job.job_id.clone();
            let out_dir_str = job.spec.adapter_out_dir.clone();
            *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
            let accepted = run.install(&weak_self, expected_svc_gen, &cancel, cx, |engines| {
                let handle = engines.lora_run_handle.as_mut()?;
                handle._job = job_obj;
                engines.lora_run.job_id = Some(job_id.clone());
                engines.lora_run.output_dir = Some(out_dir_str.clone());
                engines.lora_run.status_line =
                    Some(format!("Running {} → {out_dir_str}", runner.label()));
                Some(())
            });
            if !accepted {
                terminate_child_async(&child_slot, None);
                if !suppress_persist.load(Ordering::Acquire) {
                    cx.background_executor()
                        .spawn(async move {
                            update_lora_job_status(&data_dir_done, &job_id, "cancelled", None, true)
                        })
                        .await;
                }
                return;
            }
            let _ = weak_self.update(cx, |this, cx| this.load_lora_jobs_async(cx));

            let (tx, rx) = smol::channel::bounded::<LoraRunEvent>(256);
            let last_metric_shared: Arc<Mutex<Option<LoraMetricsPoint>>> =
                Arc::new(Mutex::new(None));
            let spawn_pipe = |stream: Box<dyn Read + Send>, prefix: &'static str| {
                let tx = tx.clone();
                let cancel = Arc::clone(&cancel);
                let metric = Arc::clone(&last_metric_shared);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let mut step1_ms: Option<u64> = None;
                    let mut raw = Vec::new();
                    while !cancel.load(Ordering::Acquire) {
                        raw.clear();
                        let read = reader
                            .by_ref()
                            .take(MAX_LOG_LINE_BYTES as u64)
                            .read_until(b'\n', &mut raw);
                        if matches!(read, Ok(0) | Err(_)) {
                            break;
                        }
                        let line = String::from_utf8_lossy(&raw).trim_end().to_string();
                        if line.is_empty() {
                            continue;
                        }
                        let now_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as u64);
                        if let Some(pt) =
                            parse_mlx_lora_metric_line(&line, total_iters, step1_ms, now_ms)
                        {
                            if pt.iter == 1 && step1_ms.is_none() {
                                step1_ms = Some(now_ms);
                            }
                            *metric.lock().unwrap_or_else(|e| e.into_inner()) = Some(pt.clone());
                            let _ = tx.try_send(LoraRunEvent::Metric(pt));
                        }
                        let _ = tx.try_send(LoraRunEvent::Line(format!("{prefix}{line}")));
                    }
                });
            };
            if let Some(out) = stdout {
                spawn_pipe(Box::new(out), "");
            }
            if let Some(err) = stderr {
                spawn_pipe(Box::new(err), "[err] ");
            }
            let suppress_wait = Arc::clone(&suppress_persist);
            std::thread::spawn(move || {
                let (code, cancelled) = loop {
                    if cancel.load(Ordering::Acquire) {
                        terminate_child_async(&child_slot, None);
                        break (None, true);
                    }
                    let mut guard = child_slot.lock().unwrap_or_else(|err| err.into_inner());
                    let Some(child) = guard.as_mut() else {
                        break (None, true);
                    };
                    if let Ok(Some(exit)) = child.try_wait() {
                        *guard = None;
                        drop(guard);
                        break (exit.code(), cancel.load(Ordering::Acquire));
                    }
                    drop(guard);
                    std::thread::sleep(Duration::from_millis(80));
                };
                let status = if cancelled {
                    "cancelled"
                } else {
                    Format::pick(code == Some(0), "completed", "failed")
                };
                if !suppress_wait.load(Ordering::Acquire) {
                    let metric = last_metric_shared
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .clone();
                    update_lora_job_status(&data_dir_done, &job_id, status, metric.as_ref(), true);
                }
                let _ = tx.send_blocking(LoraRunEvent::Exited { code, status });
            });

            loop {
                let mut batch_lines = Vec::new();
                let mut batch_metric = None;
                let mut exited = None;
                let mut closed = false;
                for _ in 0..64 {
                    match rx.try_recv() {
                        Ok(LoraRunEvent::Line(line)) => batch_lines.push(line),
                        Ok(LoraRunEvent::Metric(pt)) => batch_metric = Some(pt),
                        Ok(LoraRunEvent::Exited { code, status }) => {
                            exited = Some((code, status));
                            break;
                        }
                        Err(smol::channel::TryRecvError::Closed) => {
                            closed = true;
                            break;
                        }
                        Err(smol::channel::TryRecvError::Empty) => break,
                    }
                }
                if !batch_lines.is_empty() || batch_metric.is_some() {
                    run.update(cx, |engines| {
                        let log = &mut engines.lora_run.log_tail;
                        log.extend(batch_lines);
                        while log.len() > MAX_LOG_TAIL_LINES {
                            log.pop_front();
                        }
                        if let Some(pt) = batch_metric {
                            engines.lora_run.latest_metric = Some(pt);
                        }
                    });
                }
                if let Some((code, final_status)) = exited {
                    let summary = match final_status {
                        "completed" => format!("Training completed → {out_dir_str}"),
                        "cancelled" => "Training cancelled.".into(),
                        _ => format!(
                            "Training exited with code {}.",
                            code.map_or_else(|| "unknown".into(), |c| c.to_string())
                        ),
                    };
                    run.update(cx, |e| e.finish_lora_run(summary));
                    let _ = weak_self.update(cx, |this, cx| {
                        if !this.session.read(cx).locked
                            && !suppress_persist.load(Ordering::Acquire)
                        {
                            this.load_lora_jobs_async(cx);
                        }
                        cx.notify();
                    });
                    break;
                }
                let still_current = run.active(cx, |e| e.lora_run.running);
                if closed {
                    run.try_update(cx, |e| {
                        e.lora_run
                            .running
                            .then(|| e.finish_lora_run("Training stream closed.".into()))
                    });
                    break;
                }
                if !still_current {
                    break;
                }
                let _ = weak_self.update(cx, |_, cx| cx.notify());
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }
        })
        .detach();
    }

    fn stop_lora_training_run(&self, cx: &mut Context<Self>) {
        let ent = local_ui_entity(&self.window_id, cx);
        let active_id = ent.update(cx, |s, cx| {
            let id = s.engines.lora_run.job_id.clone();
            s.engines.stop_lora_run("Training stopped by user.");
            cx.notify();
            id
        });
        if let Some(jid) = active_id
            && !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
        {
            self.bump_and_spawn_local_bg(
                true,
                |s| &mut s.engines.lora_jobs_gen,
                |_| {},
                move |data_dir| {
                    update_lora_job_status(&data_dir, &jid, "cancelled", None, true);
                    load_lora_jobs_readonly(&data_dir)
                },
                |s, res, _| {
                    if let Ok(jobs) = res {
                        s.engines.lora_jobs = jobs;
                    }
                },
                cx,
            );
        }
        cx.notify();
    }

    // ========================================================================
    // 10. UI Rendering: Local Inference Servers & Managed MLX Runtime
    // ========================================================================

    fn config_button(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        edit: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String> + Clone + Send + 'static,
        cx: &Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            label,
            kind,
            disabled,
            cx.listener(move |this, _, _, cx| this.mutate_engines_config_async(edit.clone(), cx)),
        )
    }

    pub(crate) fn render_local_engines_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let break_mode = self.break_ui_mode(cx);
        let live = (break_mode == BreakUiMode::Normal).then_some(&ui.engines);
        let disabled = sess.locked || live.is_none();
        let scanning = live.is_some_and(|state| state.scanning_servers);
        let previews;
        let (servers, last_scan) = match live {
            Some(state) => {
                let label = state
                    .last_scan_label
                    .as_deref()
                    .unwrap_or("Click Refresh Servers to probe listening loopback APIs.");
                (&state.discovered_servers, label.to_owned())
            }
            None => {
                previews = break_ui_servers(break_mode);
                let mode = break_mode.label();
                (
                    &previews,
                    format!("Preview mode ({mode}) — live ports not probed."),
                )
            }
        };
        let cfg = live.map(|state| state.config.clone()).unwrap_or_default();
        let custom_inp = ui.engines.inputs.custom_endpoint.clone();
        let profile_note = if sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly
        {
            "Numeric loopback only (127.0.0.1 / [::1]) — safe offline."
        } else {
            "Numeric loopback only (127.0.0.1 / [::1]) — zero external egress."
        };
        let ports_hint = WELL_KNOWN_LOCAL_SERVERS
            .iter()
            .map(|s| format!("{} :{} ({})", s.kind, s.port, s.note))
            .collect::<Vec<_>>()
            .join(" · ");

        let mut server_rows: Vec<AnyElement> = vec![Row::action(
            "Local Inference Servers",
            format!("{profile_note} {ports_hint}. {last_scan}"),
            (
                "local-servers-scan-btn",
                Format::pick(scanning, "Scanning…", "Refresh Servers"),
                Btn::Primary,
                scanning || disabled,
            ),
            cx.listener(|this, _, _, cx| this.trigger_loopback_server_scan(true, cx)),
            cx,
        )];
        server_rows.extend(engine_notice(
            "local-engines-cfg-err",
            NoticeTone::ErrorRed,
            "Engine Config Issue",
            live.and_then(|s| s.config_error.clone()),
            cx,
        ));
        server_rows.extend(engine_notice(
            "local-engines-cfg-notice",
            NoticeTone::Neutral,
            "Engine Config",
            live.and_then(|s| s.config_notice.clone()),
            cx,
        ));
        if fixture && live.is_some() {
            server_rows.push(
                UiSurface::quiet(
                    "Offline fixture mode active — live host port probing is skipped.",
                    cx,
                )
                .into_any_element(),
            );
        }
        if let Some(approved) = cfg.approved_server_url.as_deref() {
            let routing_on = cfg.routing_enabled;
            let kind_lbl = cfg
                .approved_server_kind
                .as_deref()
                .unwrap_or(GENERIC_SERVER);
            server_rows.push(Row::sub(
                format!("Approved External Endpoint · {kind_lbl}"),
                format!(
                    "{approved} · Saved in local-engines.json (routing {} — when enabled with \
                     Offline Session off, local and External Local chat dispatch prefer this \
                     numeric loopback endpoint).",
                    Format::pick(routing_on, "enabled", "paused")
                ),
                Btn::pair(
                    Self::config_button(
                        "local-engines-routing-toggle",
                        Format::pick(routing_on, "Pause Routing Pref", "Enable Routing Pref"),
                        if routing_on { Btn::Primary } else { Btn::Ghost },
                        disabled,
                        move |config| {
                            config.routing_enabled = !routing_on;
                            Ok(Format::pick(
                                config.routing_enabled,
                                "Enabled external loopback routing in local-engines.json. \
                                 Local and External Local chat dispatch now prefer this \
                                 approved numeric loopback endpoint whenever Offline Session is off.",
                                "Paused external loopback routing in local-engines.json. \
                                 Local chat dispatch uses built-in or configured endpoints.",
                            )
                            .into())
                        },
                        cx,
                    ),
                    Self::config_button(
                        "local-engines-clear-approved",
                        "Clear",
                        Btn::Ghost,
                        disabled,
                        |config| {
                            config.approved_server_url = None;
                            config.approved_server_kind = None;
                            config.routing_enabled = false;
                            Ok("Cleared approved external loopback endpoint.".into())
                        },
                        cx,
                    ),
                ),
                cx,
            ));
        }
        if servers.is_empty() && !scanning {
            server_rows.push(
                EmptyState::new(
                    "local-servers-empty",
                    "No local inference servers detected",
                    "Start Ollama, LM Studio, mlx-serve, oMLX, llama-server, TensorFold, Splash, \
                     or Darkbloom Local on 127.0.0.1, then click Refresh Servers.",
                )
                .render(cx)
                .into_any_element(),
            );
        } else {
            for (ix, srv) in servers.iter().enumerate() {
                let is_approved = cfg.approved_server_url.as_deref() == Some(srv.base_url.as_str())
                    && cfg.approved_server_kind.as_deref() == Some(srv.kind.as_str());
                let (dot_tone, status_label) = match srv.health_status.as_deref() {
                    Some("warming") => (NoticeTone::SecurityOrange, "Warming"),
                    Some("loading") => (NoticeTone::SecurityOrange, "Loading"),
                    Some("unavailable") => (NoticeTone::ErrorRed, "Unavailable"),
                    _ => (NoticeTone::LiveGreen, "Verified loopback"),
                };
                let mut title = format!("{} · {}", srv.kind, srv.base_url);
                if let Some(version) = &srv.server_version {
                    title.push_str(" · ");
                    title.push_str(version);
                }
                let (url, kind) = (srv.base_url.clone(), srv.kind.clone());
                let approve = Self::config_button(
                    format!("loopback-srv-approve-{ix}"),
                    Format::pick(is_approved, "Approved", "Approve Endpoint"),
                    if is_approved {
                        Btn::Ghost
                    } else {
                        Btn::Primary
                    },
                    is_approved || disabled,
                    move |config| {
                        let Some(canon) = canonicalize_loopback_to_numeric(&url) else {
                            return Err("Refused non-loopback URL.".into());
                        };
                        config.routing_enabled = false;
                        config.approved_server_url = Some(canon.clone());
                        config.approved_server_kind = Some(kind.clone());
                        Ok(format!(
                            "Approved {kind} ({canon}). Enable routing above when ready."
                        ))
                    },
                    cx,
                );
                let right = UiSurface::row_wrap()
                    .child(StatusPill::label(status_label, dot_tone, cx))
                    .child(approve)
                    .into_any_element();
                server_rows.push(
                    UiSurface::titled_card(
                        format!("loopback-srv-card-{ix}"),
                        title,
                        Some(srv.model_summary().into()),
                        Some(right),
                        cx,
                    )
                    .children(srv.badges(cx))
                    .child(UiSurface::quiet(srv.locality_note.clone(), cx))
                    .into_any_element(),
                );
            }
        }
        let custom_inp_c = custom_inp.clone();
        server_rows.push(
            UiSurface::col()
                .child(UiSurface::input_bar(
                    "local-engines-custom-input",
                    custom_inp.as_ref(),
                    Btn::of(
                        "local-engines-custom-add",
                        "Add Endpoint",
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |this, _, _, cx| {
                            let raw = read_input_trimmed(&custom_inp_c, cx);
                            let Some(canon) = canonicalize_loopback_to_numeric(server_base(&raw))
                            else {
                                this.update_local_ui(cx, |s| {
                                    s.engines.config_notice = None;
                                    s.engines.config_error = Some(
                                        "Refused non-loopback URL. Use plain \
                                         http://127.0.0.1:<port> or http://[::1]:<port>."
                                            .into(),
                                    );
                                });
                                return;
                            };
                            this.mutate_engines_config_async(
                                move |c| {
                                    if c.custom_endpoints.contains(&canon) {
                                        return Ok(format!("{canon} is already saved."));
                                    }
                                    if c.custom_endpoints.len() >= MAX_CUSTOM_ENDPOINTS {
                                        return Err(format!(
                                            "Maximum of {MAX_CUSTOM_ENDPOINTS} custom endpoints reached."
                                        ));
                                    }
                                    c.custom_endpoints.push(canon.clone());
                                    Ok(format!(
                                        "Saved custom loopback endpoint {canon}. Click Refresh \
                                         Servers to probe it."
                                    ))
                                },
                                cx,
                            );
                        }),
                    ),
                ))
                .when(!cfg.custom_endpoints.is_empty(), |el| {
                    el.child(UiSurface::bar().gap_1().children(
                        cfg.custom_endpoints.iter().enumerate().map(|(ix, ep)| {
                            let target = ep.clone();
                            Self::config_button(
                                format!("local-engines-custom-rm-{ix}"),
                                format!("{ep} ×"),
                                Btn::Ghost,
                                disabled,
                                move |config| {
                                    config.custom_endpoints.retain(|url| url != &target);
                                    Ok(format!("Removed {target}."))
                                },
                                cx,
                            )
                        }),
                    ))
                })
                .into_any_element(),
        );

        UiSurface::col()
            .child(UiSurface::group_rows(
                "studio-local-servers-group",
                server_rows,
                cx,
            ))
            .child(self.render_managed_mlx_section(sess.locked, fixture, break_mode, cx))
            .child(self.render_managed_muse_section(sess.locked, fixture, break_mode, cx))
            .into_any_element()
    }

    fn path_button(
        id: &'static str,
        label: &'static str,
        target: EnginePath,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            label,
            Btn::Ghost,
            disabled,
            cx.listener(move |this, _, window, cx| this.pick_engine_path(target, window, cx)),
        )
    }

    fn model_quick_picks(
        prefix: &'static str,
        width: usize,
        picks: Vec<(String, String, u64)>,
        input: &Option<Entity<InputState>>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        (!picks.is_empty()).then(|| {
            let buttons = picks.into_iter().enumerate().map(|(ix, (name, path, _))| {
                let slot = input.clone();
                Btn::of(
                    format!("{prefix}-{ix}"),
                    Format::middle_truncate(&name, width),
                    Btn::Ghost,
                    disabled,
                    cx.listener(move |_, _, window, cx| {
                        if let Some(s) = slot.as_ref() {
                            s.update(cx, |st, cx| st.set_value(path.clone(), window, cx));
                        }
                    }),
                )
            });
            UiSurface::bar().gap_1().children(buttons)
        })
    }

    fn collect_mlx_model_picks(ui: &LocalUiState, mode: BreakUiMode) -> Vec<(String, String, u64)> {
        if mode != BreakUiMode::Normal {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        ui.studio_imported_models
            .iter()
            .filter(|m| m.format.eq_ignore_ascii_case("mlx"))
            .map(|m| (m.display_name.clone(), m.path.clone(), m.total_bytes))
            .chain(
                ui.studio_pinned_store
                    .artifacts
                    .iter()
                    .filter(|a| a.format == ArtifactFormat::MlxSnapshot)
                    .filter_map(|a| {
                        let p = a.local_dir.clone().or_else(|| match &a.provenance {
                            ArtifactProvenance::LocalFile { path } => Some(path.clone()),
                            _ => None,
                        })?;
                        let bytes = a.resource_estimate.download_bytes_known.unwrap_or(0);
                        Some((a.display_name.clone(), p, bytes))
                    }),
            )
            .filter(|(_, path, _)| !path.is_empty() && seen.insert(path.clone()))
            .take(6)
            .collect()
    }

    // ========================================================================
    // 11. UI Rendering: Unsloth / MLX LoRA Fine-Tuning Studio
    // ========================================================================

    pub(crate) fn render_lora_studio_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let break_mode = self.break_ui_mode(cx);
        let live = (break_mode == BreakUiMode::Normal).then_some(&ui.engines);
        let disabled = sess.locked || live.is_none();
        let probing = live.is_some_and(|state| state.lora_probing);
        let toolchain = live.map_or_else(
            || LoraToolchainReport {
                probed: true,
                gpu_backend: "Preview GPU".to_owned(),
                ram_gib: 32,
                summary: format!(
                    "Preview mode ({}) — host toolchain probing and disk access disabled.",
                    break_mode.label()
                ),
                ..LoraToolchainReport::default()
            },
            |state| state.lora_toolchain.clone(),
        );
        let ds_loading = live.is_some_and(|state| state.lora_dataset_loading);
        let ds_preview = live.and_then(|state| state.selected_lora_dataset(cx));
        let jobs = live.map_or(&[][..], |state| state.lora_jobs.as_slice());
        let run = live.map(|state| state.lora_run.clone()).unwrap_or_default();
        let inputs = &ui.engines.inputs;
        let ds_inp = &inputs.lora_dataset_path;
        let base_inp = &inputs.lora_base_model;
        let fields = [
            ("lora-rank-in", "Rank (4–128)", inputs.lora_rank.clone()),
            ("lora-alpha-in", "Alpha (1–512)", inputs.lora_alpha.clone()),
            (
                "lora-epochs-in",
                "Epochs (1–20)",
                inputs.lora_epochs.clone(),
            ),
            ("lora-lr-in", "LR (1e-6–1e-2)", inputs.lora_lr.clone()),
        ];
        let local_model_picks = Self::collect_mlx_model_picks(ui, break_mode);
        let (form_vals, form_res) = ui.engines.read_validated_lora_form(cx);
        let form_errors = form_res.as_ref().err().cloned().unwrap_or_default();
        let selected_base = read_input_trimmed(base_inp, cx);
        let selected_bytes = local_model_picks
            .iter()
            .find(|(_, p, _)| p == &selected_base)
            .map(|(_, _, b)| *b)
            .filter(|&b| b > 0);
        let ram_gib = if toolchain.ram_gib > 0 {
            toolchain.ram_gib
        } else {
            detect_system_memory_gib()
                .unwrap_or(16)
                .min(u32::MAX as u64) as u32
        };
        let fit_plan: AppleSiliconLoraPlan = estimate_apple_silicon_lora_plan(
            selected_bytes.unwrap_or(4 * GIB),
            4096,
            (ram_gib as u64).saturating_mul(GIB),
            0,
            form_vals.rank,
            1,
            4,
        );
        let (tc_badge, tc_tone) = if toolchain.active_runner.is_some() {
            ("Toolchain ready", NoticeTone::LiveGreen)
        } else if toolchain.probed {
            ("Not installed", NoticeTone::SecurityOrange)
        } else {
            ("Not checked", NoticeTone::Neutral)
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let remote_blocked = form_res
            .as_ref()
            .is_ok_and(|f| !f.is_local_model && !online_ok);
        let schema_incompat_msg = toolchain.active_runner.and_then(|r| {
            ds_preview.and_then(|p| schema_incompatibility_reason(r, p.schema_label))
        });
        let inputs_disabled = run.running || disabled;
        let can_save = form_res.is_ok() && !inputs_disabled;
        let can_start = can_save
            && !fixture
            && toolchain.active_runner.is_some()
            && !remote_blocked
            && schema_incompat_msg.is_none();

        let ds_inp_c = ds_inp.clone();
        let data_dir = self.service.data_dir();
        let cli_cmd = form_res
            .as_ref()
            .map(|form| {
                format_reproducible_lora_cli(
                    &data_dir,
                    form,
                    toolchain.active_runner,
                    ds_preview.map(|preview| preview.schema_label),
                )
            })
            .unwrap_or_default();
        let mut rows: Vec<AnyElement> = vec![
            UiSurface::section_header(
                "Unsloth & MLX LoRA Fine-Tuning Studio",
                Some(
                    "Validate local datasets from Local → Recipes, estimate memory fit, export \
                     reproducible configs, or train locally when an optional toolchain is installed."
                        .into(),
                ),
                cx,
            )
            .into_any_element(),
            Row::sub(
                "Local Toolchain & Hardware Fit",
                format!(
                    "{} · Python: {} · unsloth: {} · mlx_lm: {} · torch: {}",
                    if toolchain.summary.is_empty() {
                        "Click Check Toolchain to inspect Python, Unsloth, and mlx_lm."
                    } else {
                        toolchain.summary.as_str()
                    },
                    toolchain.python_version.as_deref().unwrap_or("missing"),
                    Format::pick(toolchain.has_unsloth, "yes", "no"),
                    Format::pick(toolchain.has_mlx_lm, "yes", "no"),
                    Format::pick(toolchain.has_torch, "yes", "no"),
                ),
                UiSurface::row_wrap()
                    .child(StatusPill::label(tc_badge, tc_tone, cx))
                    .child(Btn::of(
                        "lora-probe-toolchain-btn",
                        Format::pick(probing, "Checking…", "Check Toolchain"),
                        Btn::Ghost,
                        probing || disabled,
                        cx.listener(|this, _, _, cx| this.trigger_lora_toolchain_probe(cx)),
                    )),
                cx,
            ),
            Row::kv_sub(
                format!(
                    "Memory Fit Estimate ({})",
                    selected_bytes.map_or_else(
                        || "4 GB default estimate".into(),
                        |b| format!("{} weights", Format::bytes(b))
                    )
                ),
                format!(
                    "{} · Weights {} · LoRA {} · AdamW {} · Activations {}",
                    fit_plan.summary,
                    Format::bytes(fit_plan.base_weights_bytes),
                    Format::bytes(fit_plan.lora_adapters_bytes),
                    Format::bytes(fit_plan.optimizer_states_bytes),
                    Format::bytes(fit_plan.activations_kv_bytes),
                ),
                Format::pick(fit_plan.fits, "Fits", "Tight"),
                cx,
            ),
            UiSurface::col()
                .child(UiSurface::quiet(
                    "Base Model (local folder or HF repo ID)",
                    cx,
                ))
                .when_some(base_inp.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id("lora-base-model-input").w_full())
                })
                .children(Self::model_quick_picks(
                    "lora-base-pick",
                    28,
                    local_model_picks,
                    base_inp,
                    inputs_disabled,
                    cx,
                ))
                .into_any_element(),
            UiSurface::col()
                .child(UiSurface::quiet(
                    "Dataset JSONL (ChatML / ShareGPT / DPO / GRPO)",
                    cx,
                ))
                .child(UiSurface::input_bar(
                    "lora-dataset-path-input",
                    ds_inp.as_ref(),
                    UiSurface::row_wrap()
                        .children(
                            [
                                ("lora-pick-jsonl-btn", "Choose JSONL…", false),
                                ("lora-pick-dir-btn", "Choose Folder…", true),
                            ]
                            .map(|(id, label, directories)| {
                                Self::path_button(
                                    id,
                                    label,
                                    EnginePath::Dataset(directories),
                                    inputs_disabled,
                                    cx,
                                )
                            }),
                        )
                        .child(Btn::of(
                            "lora-inspect-ds-btn",
                            Format::pick(ds_loading, "Inspecting…", "Preview"),
                            Btn::Ghost,
                            ds_loading || inputs_disabled,
                            cx.listener(move |this, _, _, cx| {
                                let raw = read_input_trimmed(&ds_inp_c, cx);
                                if !raw.is_empty() {
                                    this.inspect_lora_dataset_path(expand_tilde(&raw), cx);
                                }
                            }),
                        )),
                ))
                .into_any_element(),
        ];
        rows.extend(engine_notice(
            "lora-ds-err",
            NoticeTone::ErrorRed,
            "Dataset Error",
            live.and_then(|s| s.lora_dataset_error.clone()),
            cx,
        ));
        if let Some(prev) = ds_preview {
            let cap_note = Format::pick(prev.row_count_capped, "+", "");
            let bad_note = if prev.invalid_lines > 0 {
                format!(" · {} invalid lines skipped", prev.invalid_lines)
            } else {
                String::new()
            };
            let split_note = Format::pick(prev.has_valid_split, " · valid.jsonl present", "");
            let excerpt = if prev.excerpt_lines.is_empty() {
                "(no valid JSON object rows)".to_string()
            } else {
                prev.excerpt_lines.join("\n")
            };
            let src_sub = format!(
                "Source: {} ({})",
                Format::middle_truncate(&prev.selected_path.display().to_string(), 64),
                Format::pick(
                    prev.is_directory,
                    "directory → train.jsonl",
                    "single JSONL file"
                )
            );
            rows.push(
                UiSurface::titled_card(
                    "lora-ds-preview-card",
                    format!(
                        "{} · {}{cap_note} {} · {}{split_note}{bad_note}",
                        prev.schema_label,
                        prev.row_count,
                        Format::pick(prev.row_count == 1, "row", "rows"),
                        Format::bytes(prev.file_bytes)
                    ),
                    Some(src_sub.into()),
                    None,
                    cx,
                )
                .child(UiSurface::selectable_mono("lora-ds-excerpt", excerpt, cx))
                .into_any_element(),
            );
        }

        let numeric_fields = fields.iter().map(|(id, label, slot)| {
            UiSurface::col()
                .w(px(110.))
                .min_w(px(90.))
                .child(UiSurface::quiet(*label, cx))
                .when_some(slot.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id(*id).w_full())
                })
        });
        let preset_buttons = [
            ("r=8 / α=16", ["8", "16", "2", "1e-4"]),
            ("r=16 / α=32", ["16", "32", "3", "2e-4"]),
            ("r=32 / α=64", ["32", "64", "3", "1e-4"]),
        ]
        .into_iter()
        .enumerate()
        .map(|(ix, (label, values))| {
            let slots = fields.clone().map(|(_, _, slot)| slot);
            Btn::of(
                format!("lora-preset-{ix}"),
                label,
                Btn::Ghost,
                inputs_disabled,
                cx.listener(move |_, _, window, cx| {
                    for (slot, value) in slots.iter().zip(values) {
                        if let Some(inp) = slot {
                            inp.update(cx, |st, cx| st.set_value(value.to_owned(), window, cx));
                        }
                    }
                }),
            )
        });
        rows.push(
            UiSurface::col()
                .child(UiSurface::bar().gap_2().children(numeric_fields))
                .child(
                    UiSurface::bar()
                        .gap_1()
                        .child(UiSurface::quiet(
                            format!("Derived mlx_lm iters: {}", form_vals.computed_iters),
                            cx,
                        ))
                        .children(preset_buttons),
                )
                .child(UiSurface::quiet(
                    "Adapter Output Dir (inside Cloak data dir)",
                    cx,
                ))
                .when_some(inputs.lora_output_dir.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id("lora-output-dir-input").w_full())
                })
                .into_any_element(),
        );
        if form_vals.alpha < form_vals.rank && form_errors.is_empty() {
            rows.push(
                UiSurface::quiet(
                    "Note: alpha is smaller than rank (standard default is alpha = 2 × rank).",
                    cx,
                )
                .into_any_element(),
            );
        }
        rows.extend(engine_notice(
            "lora-validation-err",
            NoticeTone::SecurityOrange,
            "Check Training Configuration",
            (!form_errors.is_empty()).then(|| form_errors.join("\n")),
            cx,
        ));
        rows.extend(engine_notice(
            "lora-remote-blocked",
            NoticeTone::SecurityOrange,
            "Remote Base Model Blocked",
            remote_blocked.then(|| {
                "Switch to Private cloud (with Offline Session off) or pick a local \
                 non-symlink model folder before starting training."
                    .into()
            }),
            cx,
        ));
        rows.extend(engine_notice(
            "lora-schema-warn",
            NoticeTone::SecurityOrange,
            "Dataset Schema Notice",
            schema_incompat_msg.map(str::to_owned),
            cx,
        ));

        let start_label = match toolchain.active_runner {
            Some(r) => format!("Start Training ({})", r.label()),
            None => "Start Training".into(),
        };
        let setup_note = Format::pick(
            toolchain.active_runner.is_none(),
            "Install Unsloth toolchain to run local fine-tuning. Save Config writes \
             lora_config.yaml, unsloth_recipe.json, and a durable job record without simulating \
             progress.",
            "Saves lora_config.yaml + unsloth_recipe.json, appends a durable record to \
             lora-jobs.json, and streams live stdout/stderr.",
        );
        rows.push(Row::sub(
            "Run or Export Training Plan",
            setup_note,
            UiSurface::row_wrap()
                .child(Btn::of(
                    "lora-save-config-btn",
                    "Save Config / Recipe",
                    Btn::Ghost,
                    !can_save,
                    cx.listener(|this, _, _, cx| this.save_lora_config_only(cx)),
                ))
                .child(CopySecretButton::view_plain(
                    "lora-copy-cli-btn",
                    "Copy CLI",
                    cli_cmd,
                    form_res.is_err() || disabled,
                    |this, cx| {
                        this.update_local_ui(cx, |state| {
                            state.engines.lora_action_notice =
                                Some("Copied reproducible LoRA CLI command.".into());
                        });
                    },
                    cx,
                ))
                .when(!run.running, |bar| {
                    bar.child(Btn::of(
                        "lora-start-train-btn",
                        start_label,
                        Btn::Primary,
                        !can_start,
                        cx.listener(|this, _, _, cx| this.start_lora_training_run(cx)),
                    ))
                })
                .when(run.running, |bar| {
                    bar.child(Btn::act(
                        "lora-stop-train-btn",
                        "Stop Training",
                        Btn::Danger,
                        cx.listener(|this, _, _, cx| this.stop_lora_training_run(cx)),
                    ))
                }),
            cx,
        ));
        rows.extend(engine_notice(
            "lora-action-err",
            NoticeTone::ErrorRed,
            "LoRA Action Error",
            live.and_then(|s| s.lora_action_error.clone()),
            cx,
        ));
        rows.extend(engine_notice(
            "lora-action-notice",
            NoticeTone::Neutral,
            "LoRA Studio",
            live.and_then(|s| s.lora_action_notice.clone()),
            cx,
        ));

        if run.running || run.status_line.is_some() || !run.log_tail.is_empty() {
            let title = format!(
                "{} — {}",
                run.runner_label.unwrap_or("LoRA Runner"),
                run.status_line.as_deref().unwrap_or("Active")
            );
            let metric_line = run.latest_metric.as_ref().map(|m| {
                let mut parts = vec![format!("Iter {}/{}", m.iter, run.total_iters)];
                if let Some(tl) = m.train_loss.filter(|v| v.is_finite()) {
                    parts.push(format!("train loss {tl:.4}"));
                }
                if let Some(vl) = m.val_loss.filter(|v| v.is_finite()) {
                    parts.push(format!("val loss {vl:.4}"));
                }
                if let Some(tps) = m.tokens_per_sec.filter(|v| v.is_finite()) {
                    parts.push(format!("{tps:.1} tok/s"));
                }
                if let Some(eta) = m.eta_seconds {
                    parts.push(format!("ETA {eta}s"));
                }
                parts.join(" · ")
            });
            let logs = run.log_tail.iter().cloned().collect::<Vec<_>>().join("\n");
            let card = if let Some(m) = run.latest_metric.as_ref().filter(|_| run.total_iters > 0) {
                let frac = (m.iter as f32 / run.total_iters as f32).clamp(0.0, 1.0);
                let pr = ProgressRow::new(title, frac, format!("{}/{}", m.iter, run.total_iters));
                let pr = metric_line.into_iter().fold(pr, ProgressRow::subtitle);
                UiSurface::card("lora-live-run-card", cx).child(pr.render(cx))
            } else {
                UiSurface::titled_card(
                    "lora-live-run-card",
                    title,
                    metric_line.map(Into::into),
                    None,
                    cx,
                )
            };
            rows.push(
                card.when(!logs.is_empty(), |c| {
                    c.child(UiSurface::inset_text(logs, false, cx))
                })
                .into_any_element(),
            );
        }

        rows.extend(engine_notice(
            "lora-jobs-err",
            NoticeTone::ErrorRed,
            "Saved LoRA Jobs Issue",
            live.and_then(|s| s.lora_jobs_error.clone()),
            cx,
        ));
        if !jobs.is_empty() {
            rows.push(
                UiSurface::quiet(
                    format!(
                        "Saved LoRA Jobs (lora-jobs.json · {})",
                        Format::plural(jobs.len(), "record", "records")
                    ),
                    cx,
                )
                .into_any_element(),
            );
            for (ix, job) in jobs.iter().take(10).enumerate() {
                let is_live = run.running && run.job_id.as_deref() == Some(job.job_id.as_str());
                let display_status = if job.status == "running" && !is_live {
                    "running (prior session)"
                } else {
                    job.status.as_str()
                };
                let short_id: String = job.job_id.chars().take(8).collect();
                rows.push(
                    div()
                        .id(format!("lora-job-row-{ix}"))
                        .child(Row::kv_sub(
                            format!(
                                "{short_id} · {}",
                                Format::middle_truncate(&job.spec.model_repo_or_path, 48)
                            ),
                            format!(
                                "r={} · {} iters · lr {:.1e} · out {}",
                                job.spec.lora_rank,
                                job.spec.iters,
                                job.spec.learning_rate,
                                Format::middle_truncate(&job.spec.adapter_out_dir, 48)
                            ),
                            display_status.to_string(),
                            cx,
                        ))
                        .into_any_element(),
                );
            }
        }

        UiSurface::group_rows("studio-lora-finetune-group", rows, cx).into_any_element()
    }
}
