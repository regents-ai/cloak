//! Local Inference Engine Parity (Gap #30):
//! 1. Live numeric-loopback (`127.0.0.1` / `[::1]`) server auto-discovery with bounded HTTP/1.1
//!    probes, Ollama/LM Studio/`llama-server`/oMLX/muse-inference enrichment, Darkbloom Local,
//!    and atomic symlink-checked endpoint approval persistence (`<data_dir>/local-engines.json`).
//! 2. Managed Apple Silicon MLX (`mlx_backend.rs`) and 3-OS `muse-inference` (`muse_backend.rs`).
//! 3. Unsloth / MLX LoRA Fine-Tuning Studio: toolchain & hardware-fit probe, bounded JSONL
//!    dataset inspection, hyperparameter validation, recipe export, and live training runner.

#[path = "mlx_backend.rs"]
mod mlx_backend;
#[path = "muse_backend.rs"]
mod muse_backend;

use crate::spheres::local::content_tools::{
    bordered_alert_card, read_input_trimmed, reject_windows_reparse_points,
};
use crate::spheres::local::registry::{LocalPage, direct_downloads_allowed};
use crate::spheres::local::state::{
    LocalUiState, LocalWorkspaceGlobal, StudioToolTab, local_ui_entity,
};
use crate::state::CloakSphere;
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
    ActionBar, BreakUiMode, Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, InputCap,
    NoticeTone, ProgressRow, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{button::Button, input::InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};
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
// 1. Well-Known Local Server Registry, Loopback Validation & Metadata
// ============================================================================

const OFFLINE_PY_ENVS: &[(&str, &str)] = &[
    ("PYTHONDONTWRITEBYTECODE", "1"),
    ("PYTHONSAFEPATH", "1"),
    ("HF_HUB_OFFLINE", "1"),
    ("TRANSFORMERS_OFFLINE", "1"),
    ("HF_DATASETS_OFFLINE", "1"),
];

const WELL_KNOWN_LOCAL_SERVERS: &[(&str, u16, &str)] = &[
    ("Ollama", 11434, "Ollama OpenAI + /api/show"),
    ("LM Studio", 1234, "LM Studio OpenAI + /api/v0/models"),
    ("mlx-serve", 11234, "mlx-serve OpenAI + /health"),
    ("Splash", 8000, "Splash / vLLM / oMLX / muse-inference"),
    (GENERIC_SERVER, 8080, "llama-server / TensorFold / Basalt"),
    ("Jan", 1337, "Jan local API"),
    ("SGLang", 30000, "SGLang local API"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EvidenceSource {
    NameInferred,
    ProviderDeclared,
}

impl EvidenceSource {
    fn label(self) -> &'static str {
        match self {
            Self::ProviderDeclared => "provider-declared",
            Self::NameInferred => "name-inferred",
        }
    }
}

struct TargetEvidence {
    exact_model_id: String,
    caps: BTreeSet<String>,
    serving_context_limit: Option<u32>,
    source: EvidenceSource,
}

impl TargetEvidence {
    fn apply_provider_metadata(
        &mut self,
        mut caps: BTreeSet<String>,
        declared: bool,
        ctx: Option<u64>,
    ) {
        if let Some(limit) = ctx.filter(|&n| n > 0) {
            self.serving_context_limit = Some(limit.min(u32::MAX as u64) as u32);
        } else if !declared {
            return;
        }
        if caps.is_empty() {
            caps.insert("chat".into());
        }
        self.caps = caps;
        self.source = self.source.max(EvidenceSource::ProviderDeclared);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredLocalServer {
    pub kind: String,
    pub base_url: String,
    pub models: Vec<String>,
    pub capability_badges: Vec<String>,
    pub best_evidence: Option<EvidenceSource>,
    pub max_context_limit: Option<u32>,
    pub locality_note: String,
    pub health_status: Option<String>,
    pub server_version: Option<String>,
    pub caveat_badges: Vec<String>,
}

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

/// Parses plain HTTP loopback (`127.0.0.1`, `localhost`, `[::1]`) with explicit port and zero
/// userinfo/query/fragment/subpath into `(SocketAddr, canonical_numeric_url)` without DNS.
fn parse_numeric_loopback(raw_url: &str) -> Option<(SocketAddr, String)> {
    let t = raw_url.trim();
    if t.is_empty()
        || t.bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'@' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    let (scheme, rest) = t.split_at_checked(7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let auth = match rest.split_once('/') {
        Some((a, "")) => a,
        Some(_) => return None,
        None => rest,
    };
    let (ip, port_s) = if let Some(v6) = auth.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        let ip: Ipv6Addr = h.parse().ok()?;
        (ip == Ipv6Addr::LOCALHOST).then_some((IpAddr::V6(ip), after.strip_prefix(':')?))?
    } else {
        let (h, p) = auth.split_once(':')?;
        if h.eq_ignore_ascii_case("localhost") {
            (IpAddr::V4(Ipv4Addr::LOCALHOST), p)
        } else {
            let ip: Ipv4Addr = h.parse().ok()?;
            (ip == Ipv4Addr::LOCALHOST).then_some((IpAddr::V4(ip), p))?
        }
    };
    if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let addr = SocketAddr::new(ip, port_s.parse::<u16>().ok().filter(|&p| p > 0)?);
    let canonical = format!("http://{addr}");
    is_strict_loopback_endpoint(&canonical).then_some((addr, canonical))
}

fn canonicalize_loopback_to_numeric(raw_url: &str) -> Option<String> {
    parse_numeric_loopback(raw_url).map(|(_, canon)| canon)
}

fn external_loopback_locality_note(kind: &str) -> String {
    Format::pick(
        kind.eq_ignore_ascii_case("LM Studio"),
        "External loopback API — execution location is not verified by Cloak \
         (LM Link or remote MCP tools may forward requests off-device).",
        "External loopback API — execution location is not verified by Cloak \
         (remote plugins or proxies configured in this server may leave this device).",
    )
    .into()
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
        | "supports_structured_output"
        | "json_schema"
        | "response_schema"
        | "supportsresponseschema"
        | "supports_response_schema" => "structured_output".into(),
        "embedding" | "embeddings" => "embeddings".into(),
        "decision" | "decisions" | "systemone" => "decision".into(),
        other => other.into(),
    }
}

fn classify_discovered_model_capabilities(model_id: &str) -> BTreeSet<String> {
    const RULES: &[(&str, &[&str])] = &[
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
    let low = model_id.to_ascii_lowercase();
    let mut caps: BTreeSet<String> = RULES
        .iter()
        .filter(|(_, terms)| terms.iter().any(|t| low.contains(t)))
        .map(|(cap, _)| (*cap).to_owned())
        .collect();
    if caps.is_empty() || (caps.len() == 1 && caps.contains("vision")) {
        caps.insert("chat".into());
    }
    caps
}

fn declared_caps(values: &Value) -> BTreeSet<String> {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(normalize_cap_token)
        .collect()
}

fn model_id(item: &Value) -> Option<&str> {
    item.get("id")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn find_model_mut<'a>(
    evs: &'a mut [TargetEvidence],
    item: &Value,
) -> Option<&'a mut TargetEvidence> {
    let id = model_id(item)?;
    evs.iter_mut().find(|t| t.exact_model_id == id)
}

fn parse_target_evidence_from_models_list(root: &Value) -> Vec<TargetEvidence> {
    const FLAGS: &[&str] = &[
        "supports_vision",
        "supportsVision",
        "vision",
        "supports_audio",
        "supportsAudio",
        "supports_tools",
        "supports_function_calling",
        "supportsFunctionCalling",
        "supports_structured_output",
        "supportsResponseSchema",
        "supports_response_schema",
    ];
    const CTX: &[&str] = &[
        "serving_context_limit",
        "context_length",
        "max_model_len",
        "max_context_length",
        "availableContextTokens",
        "n_ctx",
    ];
    root["data"]
        .as_array()
        .into_iter()
        .flatten()
        .take(256)
        .filter_map(|item| {
            let id = model_id(item)?;
            let spec = item.get("model_spec").unwrap_or(item);
            let field = |k: &str| item.get(k).or_else(|| spec.get(k));
            let caps_v = spec
                .get("capabilities")
                .or_else(|| item.get("capabilities"));
            let mut declared = BTreeSet::new();
            let mut has = false;
            if let Some(map) = caps_v.and_then(Value::as_object) {
                has = true;
                declared.extend(
                    map.iter()
                        .filter(|(_, v)| v.as_bool() == Some(true))
                        .map(|(k, _)| normalize_cap_token(k)),
                );
            }
            for v in [caps_v, field("modalities"), field("input_modalities")]
                .into_iter()
                .flatten()
                .filter(|v| v.is_array())
            {
                has = true;
                declared.extend(declared_caps(v));
            }
            for &flag in FLAGS {
                if let Some(b) = field(flag).and_then(Value::as_bool) {
                    has = true;
                    if b {
                        declared.insert(normalize_cap_token(flag));
                    }
                }
            }
            if field("architectures")
                .and_then(Value::as_array)
                .is_some_and(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .any(|s| s.to_ascii_lowercase().contains("decision"))
                })
            {
                has = true;
                declared.insert("decision".into());
            }
            let serving_context_limit = CTX
                .iter()
                .find_map(|k| field(k).and_then(Value::as_u64))
                .filter(|&n| n > 0)
                .map(|n| n.min(u32::MAX as u64) as u32);
            let (caps, source) = if has {
                if declared.is_empty() {
                    declared = classify_discovered_model_capabilities(id);
                }
                (declared, EvidenceSource::ProviderDeclared)
            } else {
                (
                    classify_discovered_model_capabilities(id),
                    EvidenceSource::NameInferred,
                )
            };
            Some(TargetEvidence {
                exact_model_id: id.into(),
                caps,
                serving_context_limit,
                source,
            })
        })
        .collect()
}

fn enrich_provider_evidence(
    kind: &str,
    probe: &LoopbackProbe<'_>,
    root: &Value,
    props: Option<Value>,
    health: &HealthProbeInfo,
    evidence: &mut [TargetEvidence],
) -> Option<()> {
    match kind {
        "LM Studio" => {
            if let Some(v) = probe.json("/api/v0/models", MAX_META_BODY_BYTES) {
                for item in v["data"].as_array().into_iter().flatten() {
                    let Some(ev) = find_model_mut(evidence, item) else {
                        continue;
                    };
                    let mut caps = declared_caps(&item["capabilities"]);
                    let ty = item["type"].as_str();
                    if let Some(k) = ty {
                        if k.eq_ignore_ascii_case("vlm") {
                            caps.insert("vision".into());
                        }
                        caps.insert(
                            Format::pick(
                                k.eq_ignore_ascii_case("embeddings"),
                                "embeddings",
                                "chat",
                            )
                            .into(),
                        );
                    }
                    let ctx = item
                        .get("loaded_context_length")
                        .or_else(|| item.get("max_context_length"))
                        .and_then(Value::as_u64);
                    ev.apply_provider_metadata(
                        caps,
                        ty.is_some() || item["capabilities"].is_array(),
                        ctx,
                    );
                }
            }
        }
        "llama-server" | "Basalt CUDA" => {
            if let Some(p) = props {
                let n_ctx = p["default_generation_settings"]
                    .get("n_ctx")
                    .or_else(|| p.get("n_ctx"))
                    .and_then(Value::as_u64)
                    .filter(|&n| n > 0);
                let (mods, tmpl) = (
                    p["modalities"].as_object(),
                    p["chat_template_caps"].as_object(),
                );
                if n_ctx.is_some() || mods.is_some() || tmpl.is_some() {
                    let mut caps = BTreeSet::from(["chat".into()]);
                    for (m, k, cap) in [
                        (mods, "vision", "vision"),
                        (mods, "audio", "audio"),
                        (tmpl, "supports_tools", "tools"),
                        (tmpl, "supports_structured_output", "structured_output"),
                    ] {
                        if m.and_then(|o| o.get(k)).and_then(Value::as_bool) == Some(true) {
                            caps.insert(cap.into());
                        }
                    }
                    for ev in evidence {
                        ev.apply_provider_metadata(caps.clone(), true, n_ctx);
                    }
                }
            }
        }
        "Ollama" => {
            for ev in evidence.iter_mut().take(12) {
                if probe.cancel.load(Ordering::Acquire) {
                    return None;
                }
                if Instant::now() >= probe.deadline {
                    break;
                }
                if let Ok(body) = serde_json::to_vec(&json!({ "name": ev.exact_model_id }))
                    && let Some(v) = probe
                        .request("/api/show", Some(&body), MAX_META_BODY_BYTES)
                        .as_ref()
                        .and_then(response_json)
                {
                    let mut caps = declared_caps(&v["capabilities"]);
                    if caps.remove("completion") {
                        caps.insert("chat".into());
                    }
                    let proj = v["projector_info"].is_object();
                    if proj {
                        caps.extend(["vision".into(), "chat".into()]);
                    }
                    let p_ctx = v["parameters"].as_str().and_then(|s| {
                        s.lines().find_map(|l| {
                            let mut it = l.split_whitespace();
                            (it.next() == Some("num_ctx"))
                                .then(|| it.next()?.parse::<u64>().ok())?
                        })
                    });
                    let i_ctx = v["model_info"].as_object().and_then(|m| {
                        m.iter().find_map(|(k, v)| {
                            k.ends_with(".context_length").then(|| v.as_u64()).flatten()
                        })
                    });
                    ev.apply_provider_metadata(
                        caps,
                        v["capabilities"].is_array() || proj,
                        p_ctx.or(i_ctx),
                    );
                }
            }
        }
        "mlx-exl3" => {
            for ev in evidence {
                ev.caps = BTreeSet::from(["chat".into()]);
                ev.source = ev.source.max(EvidenceSource::ProviderDeclared);
            }
        }
        "oMLX" => {
            let is_088 = omlx_supports_v088(health.version.as_deref());
            for item in root["data"].as_array().into_iter().flatten() {
                let Some(ev) = find_model_mut(evidence, item) else {
                    continue;
                };
                if is_088 && ev.exact_model_id.contains(':') && !ev.exact_model_id.ends_with(':') {
                    ev.caps.insert("lora_profile".into());
                }
                if let Some(mt) = item["model_type"].as_str() {
                    let low = mt.trim().to_ascii_lowercase();
                    if is_088 && is_omlx_native_video_model_type(&low) {
                        ev.caps
                            .extend(["chat", "vision", "video"].map(str::to_owned));
                    } else if matches!(
                        low.as_str(),
                        "decision" | "hindsight" | "clef" | "openjev" | "d1" | "systemone"
                    ) {
                        ev.caps.insert("decision".into());
                    }
                    let caps = std::mem::take(&mut ev.caps);
                    ev.apply_provider_metadata(caps, true, item["max_model_len"].as_u64());
                }
            }
        }
        "muse-inference" => {
            for ev in evidence {
                ev.caps
                    .extend(["chat", "vision", "video", "tools"].map(str::to_owned));
            }
        }
        _ => {}
    }
    Some(())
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
        max_body: usize,
    ) -> Option<LoopbackHttpResponse> {
        let limits = LoopbackHttpLimits {
            max_header_bytes: MAX_HTTP_HEADER_BYTES,
            max_body_bytes: max_body,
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
        let hdr_ver = resp.mlx_version_header.or(resp.server_header);
        let body_json = serde_json::from_slice::<Value>(&resp.body).ok();
        let low = String::from_utf8_lossy(&resp.body).to_ascii_lowercase();
        let status = match resp.status {
            200 => Some("ready"),
            503 if low.contains("loading") => Some("loading"),
            503 if low.contains("warming") => Some("warming"),
            503 => Some("unavailable"),
            _ => None,
        }
        .map(str::to_owned);
        let version = body_json
            .as_ref()
            .and_then(|v| v.get("version").or_else(|| v.get("server_version")))
            .and_then(Value::as_str)
            .or_else(|| hdr_ver.as_deref()?.split('/').nth(1))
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
            .map(|r| r["owned_by"].as_str().unwrap_or_default());
        let owner = owners.next().unwrap_or_default().to_ascii_lowercase();
        if owners.any(|other| !other.eq_ignore_ascii_case(&owner)) {
            return (hint, None);
        }
        match owner.as_str() {
            "basalt" => {
                let props = self.json("/props", MAX_META_BODY_BYTES);
                if props.as_ref().is_some_and(|p| {
                    p["basalt"]["capabilities"].is_array()
                        && p["model_alias"].is_string()
                        && p["is_sleeping"].is_boolean()
                }) {
                    return ("Basalt CUDA", props);
                }
                if let Some(r) = self.json("/health/ready", MAX_HEALTH_BODY_BYTES)
                    && r["status"] == "ready"
                    && r["waiting"].is_array()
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

fn response_json(resp: &LoopbackHttpResponse) -> Option<Value> {
    (200..300)
        .contains(&resp.status)
        .then(|| serde_json::from_slice(&resp.body).ok())
        .flatten()
}

fn server_base(url: &str) -> &str {
    let t = url.trim_end_matches('/');
    t.strip_suffix("/v1").unwrap_or(t)
}

fn read_darkbloom_local_base_url() -> Option<(SocketAddr, String)> {
    let path = user_home_dir()?.join(".darkbloom").join("local.json");
    reject_windows_reparse_points(&path, "").ok()?;
    let raw = read_bounded_json::<Value>(&path, MAX_DARKBLOOM_JSON_BYTES)
        .ok()
        .flatten()?;
    let host = raw.get("host").and_then(Value::as_str)?.trim();
    if host.is_empty() {
        return None;
    }
    let has_scheme = ["http://", "https://"].iter().any(|s| {
        host.get(..s.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(s))
    });
    let url = if has_scheme {
        host.to_owned()
    } else {
        format!("http://{host}")
    };
    parse_numeric_loopback(server_base(&url))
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
    let probe = LoopbackProbe {
        addr,
        cancel,
        deadline: Instant::now() + SERVER_PROBE_BUDGET,
    };
    let resp = probe.request("/v1/models", None, MAX_MODELS_BODY_BYTES)?;
    let Some(root) = response_json(&resp).filter(|v| v["data"].is_array()) else {
        if !(matches!(hint, "mlx-serve" | GENERIC_SERVER)
            || (hint == "Splash" && resp.status == 503))
        {
            return None;
        }
        let health = probe.health();
        let tagged = identify_from_health(&health);
        let warming =
            hint == "mlx-serve" && matches!(health.status.as_deref(), Some("warming" | "loading"));
        return (tagged.is_some() || warming).then(|| {
            let k = tagged.unwrap_or(hint);
            let details = qualify_server_caveats(k, &json!({ "data": [] }), &health);
            server_snapshot(k, base, health.status, details, Vec::new())
        });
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
        && let Some(st) = probe.json("/api/status", MAX_HEALTH_BODY_BYTES)
    {
        health.version = st.get("version").and_then(Value::as_str).map(str::to_owned);
    }
    if kind == GENERIC_SERVER
        && let Some(from_h) = identify_from_health(&health)
    {
        kind = from_h;
    }
    let mut evidence = parse_target_evidence_from_models_list(&root);
    enrich_provider_evidence(kind, &probe, &root, props, &health, &mut evidence)?;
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
        .flat_map(|m| m.caps.iter().cloned())
        .collect();
    let best_evidence = evidence.iter().map(|m| m.source).max();
    let max_context_limit = evidence
        .iter()
        .filter_map(|m| m.serving_context_limit)
        .max();
    DiscoveredLocalServer {
        kind: kind.into(),
        base_url,
        models: evidence.into_iter().map(|t| t.exact_model_id).collect(),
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
    for &(kind, port, _) in WELL_KNOWN_LOCAL_SERVERS {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        add(kind, (addr, format!("http://{addr}")));
    }
    if include_darkbloom && let Some(target) = read_darkbloom_local_base_url() {
        add("Darkbloom Local", target);
    }
    for raw in custom_endpoints.iter().take(MAX_CUSTOM_ENDPOINTS) {
        if let Some(target) = parse_numeric_loopback(raw) {
            add(GENERIC_SERVER, target);
        }
    }
    let probed = targets.len();
    let mut results = vec![None; probed];
    std::thread::scope(|s| {
        for ((hint, addr, url), slot) in targets.into_iter().zip(&mut results) {
            s.spawn(move || *slot = probe_single_server(hint, addr, url, cancel));
        }
    });
    (results.into_iter().flatten().collect(), probed)
}

// ============================================================================
// 3. Atomic, Symlink-Checked Persistence & Child-Process Handles
// ============================================================================

fn check_engine_path(path: &Path, label: &str) -> Result<(), String> {
    reject_symlink_path(path).map_err(|_| format!("Refused symlink {label}."))?;
    reject_windows_reparse_points(path, &format!("Refused reparse point {label}."))
}

fn read_checked_json<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    label: &str,
    max_bytes: u64,
) -> Result<T, String> {
    check_engine_path(path, label)?;
    read_bounded_json::<T>(path, max_bytes)
        .map_err(|e| format!("Could not read {label} (kept intact): {e}"))
        .map(Option::unwrap_or_default)
}

fn write_checked_bytes(path: &Path, label: &str, bytes: &[u8]) -> Result<(), String> {
    check_engine_path(path, label)?;
    write_owner_only_atomically(path, bytes).map_err(|e| format!("Could not write {label}: {e}"))
}

fn with_io_lock<T>(path: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    with_file_lock::<T, std::io::Error>(path, || f().map_err(std::io::Error::other))
        .map_err(|e| e.to_string())
}

fn with_lora_jobs_lock<T>(
    data_dir: &Path,
    create_dir: bool,
    f: impl FnOnce(&LoraJobStore) -> Result<T, String>,
) -> Result<T, String> {
    check_engine_path(data_dir, "data directory")?;
    if create_dir {
        make_owner_only_dir(data_dir)
            .map_err(|e| format!("Could not prepare data directory: {e}"))?;
    }
    let canon = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let path = canon.join("lora-jobs.json");
    check_engine_path(&path, "lora-jobs.json")?;
    with_io_lock(&path, || {
        check_engine_path(&path, "lora-jobs.json")?;
        f(&LoraJobStore::new(&canon))
    })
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

fn load_engines_config_readonly(data_dir: &Path) -> Result<LocalEnginesConfig, String> {
    read_checked_json(
        &data_dir.join(ENGINES_CONFIG_FILE),
        ENGINES_CONFIG_FILE,
        MAX_CONFIG_BYTES,
    )
    .map(sanitize_engines_config)
}

fn mutate_engines_config_locked(
    data_dir: &Path,
    mutate: impl FnOnce(&mut LocalEnginesConfig) -> Result<String, String>,
) -> Result<(LocalEnginesConfig, String), String> {
    check_engine_path(data_dir, "data directory")?;
    let path = data_dir.join(ENGINES_CONFIG_FILE);
    check_engine_path(&path, ENGINES_CONFIG_FILE)?;
    with_io_lock(&path, || {
        let mut cfg = load_engines_config_readonly(data_dir)?;
        let note = mutate(&mut cfg)?;
        let clean = sanitize_engines_config(cfg);
        make_owner_only_dir(data_dir)
            .map_err(|e| format!("Could not prepare data directory: {e}"))?;
        let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
        write_checked_bytes(&path, ENGINES_CONFIG_FILE, &bytes)?;
        Ok((clean, note))
    })
}

pub(crate) struct ActiveScanHandle(Arc<AtomicBool>);

impl Drop for ActiveScanHandle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn terminate_child_async(child_slot: &Arc<Mutex<Option<Child>>>, cleanup_dir: Option<PathBuf>) {
    let mut child = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(c) = child.as_mut() {
        let _ = c.kill();
    }
    if child.is_some() || cleanup_dir.is_some() {
        let _ = std::thread::Builder::new()
            .name("cloak-child-reap".into())
            .spawn(move || {
                if let Some(mut c) = child {
                    let _ = c.wait();
                }
                if let Some(dir) = cleanup_dir
                    && reject_symlink_path(&dir).is_ok()
                {
                    let _ = fs::remove_dir_all(&dir);
                }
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
// 4. Unsloth / MLX LoRA Studio — Toolchain Probe, Dataset Preview, Validation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub unsloth_ready: bool,
    pub has_torch: bool,
    pub has_mlx_lm: bool,
    pub ram_gib: u32,
    pub active_runner: Option<LoraRunnerKind>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoraDatasetPreview {
    pub selected_path: PathBuf,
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
    let b = t.as_bytes();
    t.starts_with('/')
        || t.starts_with("~/")
        || t.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

fn is_local_model_dir(raw: &str) -> bool {
    let t = raw.trim();
    if !looks_like_local_path(t) {
        return false;
    }
    let p = expand_tilde(t);
    reject_symlink_path(&p).is_ok()
        && fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn is_usable_python_exe(path: &Path) -> bool {
    let Ok(meta) = fs::canonicalize(path).and_then(fs::metadata) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = meta.permissions().mode();
        meta.is_file() && m & 0o111 != 0 && m & 0o002 == 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

fn locate_python_interpreters(data_dir: &Path) -> Vec<PathBuf> {
    let caps = cloak_platform::PlatformCapabilities::current();
    let names: &[&str] = if caps.is_windows() {
        &["python.exe", "python3.exe"]
    } else {
        &["python3", "python"]
    };
    let venv_bin = caps.venv_bin_dir();
    let mut raw: Vec<PathBuf> = ["runtime-packs/unsloth", "runtime-packs/mlx", "venv"]
        .into_iter()
        .flat_map(|r| {
            names
                .iter()
                .map(move |n| data_dir.join(r).join(venv_bin).join(n))
        })
        .collect();
    if let Some(pv) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&pv).take(48) {
            raw.extend(names.iter().map(|n| dir.join(n)));
        }
    }
    let skip_stub = caps.is_macos()
        && !Path::new("/Library/Developer/CommandLineTools").exists()
        && !Path::new("/Applications/Xcode.app").exists();
    let mut seen = BTreeSet::new();
    raw.into_iter()
        .filter(|p| seen.insert(p.clone()) && !(skip_stub && p == Path::new("/usr/bin/python3")))
        .filter(|p| is_usable_python_exe(p))
        .take(MAX_PYTHON_PROBE_CANDIDATES)
        .collect()
}

fn probe_single_python(
    py: &Path,
    cancel: &AtomicBool,
    overall: Instant,
) -> Option<LoraToolchainReport> {
    if cancel.load(Ordering::Acquire) || Instant::now() >= overall {
        return None;
    }
    const SCRIPT: &str = "import importlib.util as u,json,sys;\
        sys.path=[p for p in sys.path if p not in ('','.')];\
        f=lambda m:u.find_spec(m) is not None;\
        print(json.dumps({'v':sys.version.split()[0],'u':f('unsloth'),\
        't':f('trl'),'d':f('datasets'),'tc':f('torch'),'m':f('mlx_lm')}))";
    let mut cmd = Command::new(py);
    cmd.args(["-c", SCRIPT])
        .envs(OFFLINE_PY_ENVS.iter().copied())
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
    let deadline = overall.min(Instant::now() + TOOLCHAIN_PROBE_TIMEOUT);
    let ok = loop {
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
    let v = ok
        .then(|| serde_json::from_slice::<Value>(&bytes).ok())
        .flatten()?;
    let has = |k: &str| v[k].as_bool().unwrap_or(false);
    let (has_unsloth, has_torch, has_mlx_lm) = (has("u"), has("tc"), has("m"));
    Some(LoraToolchainReport {
        python_path: Some(py.to_path_buf()),
        python_version: v["v"].as_str().map(str::to_owned),
        has_unsloth,
        unsloth_ready: has_unsloth && has("t") && has("d") && has_torch,
        has_torch,
        has_mlx_lm,
        ..LoraToolchainReport::default()
    })
}

fn verify_lora_sidecar(bin: &Path) -> Result<(), String> {
    check_engine_path(bin, "cloak-lora-runner sidecar")?;
    if let Some(mp) = locate_bundled_manifest(std::env::current_exe().ok().as_deref()) {
        verify_sidecar_against_manifest(bin, &mp)
            .map_err(|e| format!("cloak-lora-runner integrity check failed: {e}"))?;
        verify_sidecar_before_spawn(bin)
            .map_err(|e| format!("cloak-lora-runner signature check failed: {e}"))?;
        return Ok(());
    }
    #[cfg(not(debug_assertions))]
    return Err("Bundled manifest.json is missing; refusing unverified cloak-lora-runner.".into());
    #[cfg(debug_assertions)]
    Ok(())
}

fn probe_lora_toolchain_blocking(data_dir: &Path, cancel: &AtomicBool) -> LoraToolchainReport {
    let ram_gib = detect_system_memory_gib()
        .unwrap_or(16)
        .min(u32::MAX as u64) as u32;
    let gpu = detect_gpu_backend().label();
    let name = cloak_platform::PlatformCapabilities::current().executable_name("cloak-lora-runner");
    let sidecar_path = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            resolve_sidecar_path(
                Some(&exe),
                None,
                None,
                None,
                &[name.as_str()],
                &[".", "../Helpers", "binaries", "../lib/regents-cloak"],
                &[],
                false,
                !cfg!(debug_assertions),
            )
        })
        .filter(|bin| verify_lora_sidecar(bin).is_ok());
    let mut rep = LoraToolchainReport {
        probed: true,
        ram_gib,
        sidecar_path,
        ..Default::default()
    };
    let select_runner = |r: &LoraToolchainReport| {
        if r.sidecar_path.is_some() {
            Some(LoraRunnerKind::Sidecar)
        } else if r.unsloth_ready {
            Some(LoraRunnerKind::Unsloth)
        } else if is_apple_silicon_host() && r.has_mlx_lm {
            Some(LoraRunnerKind::MlxLm)
        } else {
            None
        }
    };
    let rank = |r: &LoraToolchainReport| match select_runner(r) {
        Some(LoraRunnerKind::Unsloth) => 4,
        Some(LoraRunnerKind::MlxLm) => 3,
        _ if r.has_unsloth => 2,
        _ => 1,
    };
    if !cancel.load(Ordering::Acquire) {
        let deadline = Instant::now() + TOOLCHAIN_PROBE_TOTAL_BUDGET;
        for py in locate_python_interpreters(data_dir) {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                break;
            }
            if let Some(c) = probe_single_python(&py, cancel, deadline)
                && (rep.python_path.is_none() || rank(&c) > rank(&rep))
            {
                rep = LoraToolchainReport {
                    probed: true,
                    ram_gib,
                    sidecar_path: rep.sidecar_path,
                    ..c
                };
                if rep.unsloth_ready {
                    break;
                }
            }
        }
    }
    rep.active_runner = select_runner(&rep);
    rep.summary = match rep.active_runner {
        Some(r) => format!(
            "Ready via {} · Python {} · {gpu} · {ram_gib} GB RAM",
            r.label(),
            rep.python_version.as_deref().unwrap_or("sidecar")
        ),
        None if rep.has_unsloth => "Unsloth detected, but torch/trl/datasets are incomplete. \
             Install full Unsloth toolchain to run local fine-tuning."
            .into(),
        None if rep.python_path.is_some() => Format::pick(
            is_apple_silicon_host(),
            "Install Unsloth toolchain to run local fine-tuning \
             (or install `mlx-lm` in Python for Apple Silicon MLX LoRA).",
            "Install Unsloth toolchain to run local fine-tuning (`unsloth`, `torch`, `trl`, `datasets`).",
        )
        .into(),
        None => "Install Unsloth toolchain to run local fine-tuning (no Python 3 runtime found).".into(),
    };
    rep
}

fn classify_jsonl_record(v: &Value) -> &'static str {
    let has = |k: &str| v.get(k).is_some();
    if v.get("messages").is_some_and(Value::is_array) {
        "ChatML JSONL"
    } else if v.get("conversations").is_some_and(Value::is_array) {
        "ShareGPT JSONL"
    } else if has("prompt") && has("chosen") && has("rejected") {
        "DPO JSONL"
    } else if has("prompt") && has("reference_answer") {
        "GRPO JSONL"
    } else if (has("prompt") || has("instruction")) && (has("completion") || has("output")) {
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
    let is_reg = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
    if meta.is_dir() {
        let (train, valid) = (raw_path.join("train.jsonl"), raw_path.join("valid.jsonl"));
        check_engine_path(&train, "train.jsonl")?;
        check_engine_path(&valid, "valid.jsonl")?;
        Ok((train, true, is_reg(&valid)))
    } else {
        let has_v = raw_path
            .parent()
            .map(|p| p.join("valid.jsonl"))
            .is_some_and(|v| check_engine_path(&v, "").is_ok() && is_reg(&v));
        Ok((raw_path.to_path_buf(), false, has_v))
    }
}

fn scan_lora_dataset(raw_path: &Path, peek_only: bool) -> Result<LoraDatasetPreview, String> {
    let (inspected, is_dir, has_valid) = resolve_safe_dataset_file(raw_path)?;
    let (file, fmeta) = open_regular_file_no_follow(&inspected, "dataset JSONL")
        .map_err(|e| format!("Could not open dataset: {e}"))?
        .ok_or_else(|| {
            Format::pick(
                is_dir,
                "Dataset folder must contain a non-symlink `train.jsonl` file.",
                "Selected dataset file was not found.",
            )
            .to_owned()
        })?;
    let file_bytes = fmeta.len();
    let (max_bytes, max_lines) = if peek_only {
        (MAX_DATASET_PEEK_BYTES, 1_000)
    } else {
        (MAX_DATASET_INSPECT_BYTES, MAX_DATASET_SCAN_LINES)
    };
    let hit_cap = file_bytes > max_bytes;
    let mut reader = BufReader::new(file.take(max_bytes));
    let (mut rows, mut bad, mut read_b) = (0usize, 0usize, 0u64);
    let mut capped = hit_cap;
    let mut schema = "Empty JSONL";
    let mut excerpts = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                bad += 1;
                break;
            }
        };
        read_b = read_b.saturating_add(n as u64);
        if hit_cap && read_b >= max_bytes && buf.last() != Some(&b'\n') {
            capped = true;
            break;
        }
        let Ok(s) = std::str::from_utf8(&buf) else {
            bad += 1;
            continue;
        };
        let t = s.trim();
        if t.is_empty() {
            continue;
        }
        if rows + bad >= max_lines {
            capped = true;
            break;
        }
        match serde_json::from_str::<Value>(t) {
            Ok(v) if v.is_object() => {
                if rows == 0 {
                    schema = classify_jsonl_record(&v);
                    if peek_only {
                        break;
                    }
                }
                if excerpts.len() < MAX_DATASET_PREVIEW_LINES {
                    excerpts.push(Format::end_truncate(t, 200));
                }
                rows += 1;
            }
            _ => bad += 1,
        }
    }
    Ok(LoraDatasetPreview {
        selected_path: raw_path.to_path_buf(),
        is_directory: is_dir,
        has_valid_split: has_valid,
        schema_label: schema,
        row_count: rows,
        row_count_capped: capped,
        invalid_lines: bad,
        file_bytes,
        excerpt_lines: excerpts,
    })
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
    Ok(t.into())
}

fn parse_lora_form_values(
    rank_s: &str,
    alpha_s: &str,
    epochs_s: &str,
    lr_s: &str,
    dataset_rows: Option<usize>,
    errors: &mut Vec<String>,
) -> LoraFormValues {
    let mut int = |raw: &str, label: &str, min, max, def| match raw.trim().parse::<u32>() {
        Ok(v) if (min..=max).contains(&v) => v,
        _ => {
            errors.push(format!(
                "{label} must be an integer between {min} and {max}."
            ));
            def
        }
    };
    let (rank, alpha, epochs) = (
        int(rank_s, "Rank (r)", 4, 128, 16),
        int(alpha_s, "Alpha", 1, 512, 32),
        int(epochs_s, "Epochs", 1, 20, 3),
    );
    let learning_rate = match lr_s.trim().parse::<f64>() {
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
        learning_rate,
        computed_iters,
    }
}

fn load_lora_jobs_readonly(data_dir: &Path) -> Result<Vec<LoraTrainingJob>, String> {
    read_checked_json(
        &data_dir.join("lora-jobs.json"),
        "lora-jobs.json",
        MAX_LORA_JOBS_BYTES,
    )
}

fn prepare_lora_dataset_dir_for_mlx(
    dataset_path: &Path,
    out_dir: &Path,
) -> Result<PathBuf, String> {
    let (train_file, is_dir, has_valid) = resolve_safe_dataset_file(dataset_path)?;
    if is_dir {
        if !fs::symlink_metadata(&train_file).is_ok_and(|m| m.file_type().is_file()) {
            return Err("Dataset folder must contain a non-symlink `train.jsonl`.".into());
        }
        if has_valid {
            return Ok(dataset_path.to_path_buf());
        }
    }
    let bytes =
        read_bounded_regular_file_if_present(&train_file, MAX_DATASET_INSPECT_BYTES, "dataset")
            .map_err(|e| format!("Could not read dataset JSONL: {e}"))?
            .ok_or("Dataset JSONL file was not found.")?;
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
    let staged = out_dir.join("dataset");
    check_engine_path(&staged, "dataset staging dir")?;
    make_owner_only_dir(&staged)
        .map_err(|e| format!("Could not create dataset staging dir: {e}"))?;
    let (train, valid) = if lines.len() >= 2 {
        let v = (lines.len() / 10).max(1);
        (&lines[..lines.len() - v], &lines[lines.len() - v..])
    } else {
        (&lines[..], &lines[..])
    };
    let join = |s: &[&str]| format!("{}\n", s.join("\n"));
    write_checked_bytes(
        &staged.join("train.jsonl"),
        "staged train.jsonl",
        join(train).as_bytes(),
    )?;
    write_checked_bytes(
        &staged.join("valid.jsonl"),
        "staged valid.jsonl",
        join(valid).as_bytes(),
    )?;
    Ok(staged)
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
    stage_mlx: bool,
) -> Result<(LoraTrainingJob, PathBuf, PathBuf), String> {
    let (_, is_dir, _) = resolve_safe_dataset_file(&form.dataset_path)?;
    let ds_dir = if is_dir {
        form.dataset_path.as_path()
    } else {
        form.dataset_path.parent().unwrap_or(&form.dataset_path)
    };
    let spec = form.job_spec(
        ds_dir.to_string_lossy().into_owned(),
        form.output_dir_rel_or_abs.clone(),
    );
    with_lora_jobs_lock(data_dir, true, |store| {
        let mut job = store.propose_job(spec)?;
        let out_dir = PathBuf::from(&job.spec.adapter_out_dir);
        let cfg_path = lora_job_config_path(&job.spec);
        let cfg_yaml = if form.values.alpha == form.values.rank.saturating_mul(2) {
            render_mlx_lora_config_yaml(form.values.rank, None)
        } else {
            format!(
                "lora_parameters:\n  rank: {}\n  scale: {}.0\n  dropout: 0.0\n",
                form.values.rank, form.values.alpha
            )
        };
        write_checked_bytes(&cfg_path, "lora_config.yaml", cfg_yaml.as_bytes())?;
        if stage_mlx {
            let staged = prepare_lora_dataset_dir_for_mlx(&form.dataset_path, &out_dir)?
                .to_string_lossy()
                .into_owned();
            if staged != job.spec.dataset_dir {
                job.spec.dataset_dir = staged;
                job.argv = build_mlx_lora_argv(&job.spec);
                let mut all = store.load()?;
                if let Some(e) = all.iter_mut().find(|j| j.job_id == job.job_id) {
                    *e = job.clone();
                }
                store.save(&all)?;
            }
        }
        let recipe_path = out_dir.join("unsloth_recipe.json");
        let recipe = json!({
            "schemaVersion": 1, "jobId": job.job_id, "createdAt": job.created_at,
            "runner": runner_label, "baseModel": form.base_model,
            "datasetPath": form.dataset_path.to_string_lossy(), "datasetDir": job.spec.dataset_dir,
            "datasetSchema": schema_label, "adapterOutDir": job.spec.adapter_out_dir,
            "loraRank": form.values.rank, "loraAlpha": form.values.alpha,
            "epochs": form.values.epochs, "iters": form.values.computed_iters,
            "learningRate": form.values.learning_rate, "batchSize": job.spec.batch_size,
            "maxSeqLength": job.spec.max_seq_length, "mlxConfigYaml": cfg_path.to_string_lossy(),
            "mlxArgv": job.argv,
        });
        let bytes = serde_json::to_vec_pretty(&recipe).map_err(|e| e.to_string())?;
        write_checked_bytes(&recipe_path, "unsloth_recipe.json", &bytes)?;
        if runner_label == LoraRunnerKind::Unsloth.label() {
            write_checked_bytes(
                &out_dir.join("train_unsloth.py"),
                "train_unsloth.py",
                UNSLOTH_RUNNER_SCRIPT.as_bytes(),
            )?;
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
    with_lora_jobs_lock(data_dir, false, |store| {
        let mut jobs = store.load()?;
        let Some(entry) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Ok(());
        };
        if only_if_running && entry.status != "running" {
            return Ok(());
        }
        entry.status = status.into();
        entry.updated_at = chrono::Utc::now().to_rfc3339();
        if let Some(pt) = latest_metric {
            entry.metrics.push(pt.clone());
            if entry.metrics.len() > 200 {
                entry.metrics.drain(..entry.metrics.len() - 200);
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
    let qfile = |n: &str| shell_quote(&out_dir.join(n).to_string_lossy());
    let recipe = qfile("unsloth_recipe.json");
    match runner {
        Some(LoraRunnerKind::Sidecar) => format!("cloak-lora-runner --config {recipe}"),
        Some(LoraRunnerKind::Unsloth) => match schema {
            Some(s @ ("DPO JSONL" | "GRPO JSONL")) => {
                format!("# {s} requires TRL DPOTrainer/GRPOTrainer (saved recipe: {recipe}).")
            }
            _ => format!("python3 -u {} --config {recipe}", qfile("train_unsloth.py")),
        },
        Some(LoraRunnerKind::MlxLm) | None => {
            if let Some(s @ ("ShareGPT JSONL" | "DPO JSONL" | "GRPO JSONL")) = schema {
                return format!(
                    "# {s} is not trained directly by mlx_lm.lora SFT; use Unsloth/TRL with {recipe}."
                );
            }
            let is_jsonl = form
                .dataset_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
            let data = if is_jsonl {
                out_dir.join("dataset").to_string_lossy().into_owned()
            } else {
                form.dataset_path.to_string_lossy().into_owned()
            };
            let spec = form.job_spec(data, out_dir.to_string_lossy().into_owned());
            let args: Vec<_> = build_mlx_lora_argv(&spec)
                .into_iter()
                .map(|a| shell_quote(&a))
                .collect();
            format!("python3 {}", args.join(" "))
        }
    }
}

const UNSLOTH_RUNNER_SCRIPT: &str = r#"import argparse, inspect, json, pathlib, sys
def _to_messages(row):
    if isinstance(row.get("messages"), list):
        return row
    if isinstance(row.get("conversations"), list):
        rm = {"human": "user", "gpt": "assistant", "system": "system"}
        return {"messages": [
            {"role": rm.get(m.get("from", "user"), m.get("from", "user")),
             "content": str(m.get("value", ""))}
            for m in row["conversations"] if isinstance(m, dict)
        ]}
    p, a = row.get("prompt", row.get("instruction")), row.get("completion", row.get("output"))
    if p is not None and a is not None:
        return {"messages": [{"role": "user", "content": str(p)}, {"role": "assistant", "content": str(a)}]}
    return row
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", required=True)
    cfg = json.loads(pathlib.Path(ap.parse_args().config).read_text(encoding="utf-8"))
    from unsloth import FastLanguageModel
    from datasets import load_dataset
    from transformers import TrainerCallback
    from trl import SFTConfig, SFTTrainer
    dp = pathlib.Path(cfg["datasetPath"])
    ds = load_dataset("json", data_files=str(dp / "train.jsonl") if dp.is_dir() else str(dp), split="train")
    cols = set(ds.column_names)
    if {"chosen", "rejected"}.issubset(cols) or "reference_answer" in cols:
        sys.stderr.write("DPO/GRPO datasets require a preference or RL trainer.\n")
        sys.exit(2)
    has_pa = ("prompt" in cols or "instruction" in cols) and ("completion" in cols or "output" in cols)
    if "messages" not in cols and ("conversations" in cols or has_pa):
        ds = ds.map(_to_messages, remove_columns=list(cols))
    model, tok = FastLanguageModel.from_pretrained(
        model_name=cfg["baseModel"], max_seq_length=int(cfg["maxSeqLength"]), load_in_4bit=True,
    )
    model = FastLanguageModel.get_peft_model(
        model, r=int(cfg["loraRank"]), lora_alpha=int(cfg["loraAlpha"]), lora_dropout=0,
        target_modules=["q_proj","k_proj","v_proj","o_proj","gate_proj","up_proj","down_proj"],
        use_gradient_checkpointing="unsloth",
    )
    class _ProgressCb(TrainerCallback):
        def on_log(self, _args, state, _control, logs=None, **_kw):
            if logs and "loss" in logs:
                print(f"Iter {state.global_step}: Train loss {float(logs['loss']):.4f}", flush=True)
    kw = dict(model=model, train_dataset=ds, callbacks=[_ProgressCb()], args=SFTConfig(
        output_dir=cfg["adapterOutDir"], num_train_epochs=int(cfg["epochs"]),
        learning_rate=float(cfg["learningRate"]), per_device_train_batch_size=int(cfg["batchSize"]),
        logging_steps=1, report_to="none",
    ))
    k = "processing_class" if "processing_class" in inspect.signature(SFTTrainer.__init__).parameters else "tokenizer"
    kw[k] = tok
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

fn prepare_and_spawn_lora_child(
    data_dir: &Path,
    form: &ValidatedLoraForm,
    runner: LoraRunnerKind,
    toolchain: &LoraToolchainReport,
    offline_env: bool,
    cancel: &AtomicBool,
) -> Result<(LoraTrainingJob, Child), String> {
    let check_cancel = || {
        (!cancel.load(Ordering::Acquire))
            .then_some(())
            .ok_or_else(|| "Cancelled before launch.".to_owned())
    };
    check_cancel()?;
    if form.is_local_model && !is_local_model_dir(&form.base_model) {
        return Err("Local base model path must be an existing non-symlink directory.".into());
    }
    let schema = scan_lora_dataset(&form.dataset_path, true)?.schema_label;
    if let Some(reason) = schema_incompatibility_reason(runner, schema) {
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
    check_cancel()?;
    let (job, recipe, out_dir) = save_lora_job_config(
        data_dir,
        form,
        schema,
        runner.label(),
        runner == LoraRunnerKind::MlxLm,
    )?;
    let mut cmd = if let Some(mut c) = sidecar {
        c.arg("--config").arg(&recipe);
        c
    } else {
        let py = toolchain
            .python_path
            .as_ref()
            .ok_or("Python 3 interpreter missing.")?;
        let mut c = Command::new(py);
        c.arg("-u");
        if runner == LoraRunnerKind::MlxLm {
            c.args(&job.argv);
        } else {
            c.arg(out_dir.join("train_unsloth.py"))
                .arg("--config")
                .arg(&recipe);
        }
        c
    };
    cmd.envs([("PYTHONUNBUFFERED", "1")])
        .envs(OFFLINE_PY_ENVS[..2].iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if offline_env {
        cmd.envs(OFFLINE_PY_ENVS[2..].iter().copied()).envs([
            ("HF_HUB_DISABLE_TELEMETRY", "1"),
            ("WANDB_MODE", "disabled"),
            ("DO_NOT_TRACK", "1"),
            ("TOKENIZERS_PARALLELISM", "false"),
            ("NO_PROXY", "127.0.0.1,::1"),
            ("no_proxy", "127.0.0.1,::1"),
        ]);
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(k);
        }
    }
    check_cancel()?;
    let child = spawn_managed_child(cmd)
        .map_err(|e| format!("Could not launch {}: {e}", runner.label()))?;
    update_lora_job_status(data_dir, &job.job_id, "running", None, false);
    Ok((job, child))
}

fn spawn_lora_streams(
    (stdout, stderr): (
        Option<std::process::ChildStdout>,
        Option<std::process::ChildStderr>,
    ),
    child_slot: Arc<Mutex<Option<Child>>>,
    total_iters: u32,
    data_dir: PathBuf,
    job_id: String,
    cancel: Arc<AtomicBool>,
    suppress: Arc<AtomicBool>,
) -> smol::channel::Receiver<LoraRunEvent> {
    let (tx, rx) = smol::channel::bounded::<LoraRunEvent>(256);
    let last_metric: Arc<Mutex<Option<LoraMetricsPoint>>> = Arc::new(Mutex::new(None));
    let spawn_pipe = |stream: Box<dyn Read + Send>, prefix: &'static str| {
        let (tx, cancel, metric) = (tx.clone(), Arc::clone(&cancel), Arc::clone(&last_metric));
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut step1_ms = None;
            let mut raw = Vec::new();
            while !cancel.load(Ordering::Acquire) {
                raw.clear();
                let r = reader
                    .by_ref()
                    .take(MAX_LOG_LINE_BYTES as u64)
                    .read_until(b'\n', &mut raw);
                if matches!(r, Ok(0) | Err(_)) {
                    break;
                }
                let line = String::from_utf8_lossy(&raw).trim_end().to_string();
                if line.is_empty() {
                    continue;
                }
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                if let Some(pt) = parse_mlx_lora_metric_line(&line, total_iters, step1_ms, now_ms) {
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
    if let Some(o) = stdout {
        spawn_pipe(Box::new(o), "");
    }
    if let Some(e) = stderr {
        spawn_pipe(Box::new(e), "[err] ");
    }
    std::thread::spawn(move || {
        let (code, cancelled) = loop {
            if cancel.load(Ordering::Acquire) {
                terminate_child_async(&child_slot, None);
                break (None, true);
            }
            let mut g = child_slot.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ch) = g.as_mut() else {
                break (None, true);
            };
            if let Ok(Some(ex)) = ch.try_wait() {
                *g = None;
                drop(g);
                break (ex.code(), cancel.load(Ordering::Acquire));
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(80));
        };
        let status = if cancelled {
            "cancelled"
        } else {
            Format::pick(code == Some(0), "completed", "failed")
        };
        if !suppress.load(Ordering::Acquire) {
            let m = last_metric
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            update_lora_job_status(&data_dir, &job_id, status, m.as_ref(), true);
        }
        let _ = tx.send_blocking(LoraRunEvent::Exited { code, status });
    });
    rx
}

// ============================================================================
// 5. Per-Window State Embedded in `LocalUiState` & BreakUI Preview Fixtures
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
        let mut inp = |ph: &'static str, init: &'static str, max: usize| {
            Some(cx.new(|cx| {
                let mut st = InputCap::capped_input(window, cx, ph, max);
                if !init.is_empty() {
                    st.set_value(init.to_owned(), window, cx);
                }
                st
            }))
        };
        Self {
            custom_endpoint: inp(
                "Custom loopback URL (e.g. http://127.0.0.1:8800 for oMLX)",
                "",
                512,
            ),
            mlx_model_path,
            muse_model_path,
            lora_base_model: inp(
                "Local model folder or HF repo ID (e.g. mlx-community/Qwen3-4B-4bit)",
                "",
                4_096,
            ),
            lora_dataset_path: inp(
                "Path to scrubbed .jsonl file or folder containing train.jsonl...",
                "",
                4_096,
            ),
            lora_output_dir: inp(
                "Adapter output folder inside Cloak data dir",
                "adapters/lora-run-1",
                4_096,
            ),
            lora_rank: inp("4–128", "16", 32),
            lora_alpha: inp("1–512", "32", 32),
            lora_epochs: inp("1–20", "3", 32),
            lora_lr: inp("1e-6–1e-2", "2e-4", 32),
        }
    }
}

#[derive(Default)]
pub(crate) struct LocalEnginesState {
    pub inputs: LocalEnginesInputs,
    pub last_service_generation: u64,
    pub _workspace_sphere_sub: Option<Subscription>,
    pub scan_gen: u64,
    pub config_gen: u64,
    pub lora_probe_gen: u64,
    pub lora_dataset_gen: u64,
    pub lora_jobs_gen: u64,
    pub lora_run_gen: u64,
    pub scanning_servers: bool,
    pub active_scan: Option<ActiveScanHandle>,
    pub discovered_servers: Vec<DiscoveredLocalServer>,
    pub last_scan_label: Option<String>,
    pub last_scan_at: Option<Instant>,
    pub config_loaded: bool,
    pub config: LocalEnginesConfig,
    pub config_error: Option<String>,
    pub config_notice: Option<String>,
    pub mlx: mlx_backend::MlxBackendState,
    pub muse: muse_backend::MuseBackendState,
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

    pub(crate) fn matching_dataset_preview(&self, raw: &str) -> Option<&LoraDatasetPreview> {
        let t = raw.trim();
        (!t.is_empty()).then(|| expand_tilde(t)).and_then(|p| {
            self.lora_dataset_preview
                .as_ref()
                .filter(|d| d.selected_path == p)
        })
    }

    fn selected_lora_dataset(&self, cx: &App) -> Option<&LoraDatasetPreview> {
        self.matching_dataset_preview(&read_input_trimmed(&self.inputs.lora_dataset_path, cx))
    }

    fn read_validated_lora_form(
        &self,
        cx: &App,
    ) -> (LoraFormValues, Result<ValidatedLoraForm, Vec<String>>) {
        let i = &self.inputs;
        let ds_raw = read_input_trimmed(&i.lora_dataset_path, cx);
        let mut errors = Vec::new();
        let values = parse_lora_form_values(
            &read_input_trimmed(&i.lora_rank, cx),
            &read_input_trimmed(&i.lora_alpha, cx),
            &read_input_trimmed(&i.lora_epochs, cx),
            &read_input_trimmed(&i.lora_lr, cx),
            self.matching_dataset_preview(&ds_raw).map(|p| p.row_count),
            &mut errors,
        );
        let mut tok = |lbl, raw: &str| {
            validate_path_token(lbl, raw).unwrap_or_else(|e| {
                errors.push(e);
                String::new()
            })
        };
        let base = tok("Base model", &read_input_trimmed(&i.lora_base_model, cx));
        let dataset = tok("Dataset path", &ds_raw);
        let out_dir = tok(
            "Output directory",
            &read_input_trimmed(&i.lora_output_dir, cx),
        );
        if !errors.is_empty() {
            return (values, Err(errors));
        }
        let is_local = looks_like_local_path(&base);
        let base_model = if is_local {
            expand_tilde(&base).to_string_lossy().into_owned()
        } else {
            base
        };
        (
            values,
            Ok(ValidatedLoraForm {
                base_model,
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
            self.lora_run.status_line = Some(reason.into());
        }
    }

    pub(crate) fn on_enter_break_ui(&mut self) {
        if let Some(h) = &self.lora_run_handle {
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

fn break_ui_servers(mode: BreakUiMode) -> Vec<DiscoveredLocalServer> {
    let preview = |kind: &str, port, ctx: Option<u32>| {
        let mut s = server_snapshot(
            kind,
            format!("http://127.0.0.1:{port}"),
            Some("ready".into()),
            (None, vec!["External · Unverified".into()]),
            Vec::new(),
        );
        if ctx.is_some() {
            s.best_evidence = Some(EvidenceSource::ProviderDeclared);
            s.max_context_limit = ctx;
            s.capability_badges = vec!["chat".into(), "tools".into()];
        }
        s
    };
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => {
            let mut s = preview("Ollama", 11434, Some(32_768));
            s.models.push("qwen3:8b".into());
            vec![s]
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
                "Warming model (HTTP 503)".into(),
                "Upgrade v26.11.0 to v26.12.4+".into(),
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
// 6. WorkspaceWindow Lifecycle, Triggers & Wave 1 UI Renderers
// ============================================================================

impl DiscoveredLocalServer {
    fn model_summary(&self) -> String {
        let n = self.models.len();
        let mut s = Format::plural(n, "model", "models");
        if n == 0 {
            s.push_str(" loaded");
        }
        for (ix, m) in self.models.iter().take(3).enumerate() {
            s.push_str(Format::pick(ix == 0, ": ", ", "));
            s.push_str(&Format::middle_truncate(m, 44));
        }
        if n > 3 {
            s.push_str(&format!(" (+{} more)", n - 3));
        }
        if let Some(src) = self.best_evidence {
            s.push_str(&format!(" · {}", src.label()));
        }
        if let Some(limit) = self.max_context_limit {
            s.push_str(&format!(" · max ctx {limit}"));
        }
        s
    }

    fn badges(&self, cx: &App) -> Option<Div> {
        if self.capability_badges.is_empty() && self.caveat_badges.is_empty() {
            return None;
        }
        let caps = self
            .capability_badges
            .iter()
            .map(|c| StatusPill::label(c.clone(), NoticeTone::InfoBlue, cx));
        let caveats = self.caveat_badges.iter().map(|c| {
            let tone = if c.contains("RAM-Only") {
                NoticeTone::LiveGreen
            } else {
                NoticeTone::SecurityOrange
            };
            StatusPill::label(c.clone(), tone, cx)
        });
        Some(UiSurface::bar().gap_1().children(caps).children(caveats))
    }
}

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
        self.try_update(cx, |e| {
            apply(e);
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
            .read_with(cx, |t, cx| t.engine_session_current(service_generation, cx))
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

fn engine_notices(
    items: impl IntoIterator<Item = (&'static str, NoticeTone, &'static str, Option<String>)>,
    cx: &App,
) -> Vec<AnyElement> {
    items
        .into_iter()
        .filter_map(|(id, tone, title, body)| engine_notice(id, tone, title, body, cx))
        .collect()
}

fn render_lora_dataset_preview(p: &LoraDatasetPreview, cx: &App) -> Stateful<Div> {
    let cap = Format::pick(p.row_count_capped, "+", "");
    let bad = if p.invalid_lines > 0 {
        format!(" · {} invalid lines skipped", p.invalid_lines)
    } else {
        String::new()
    };
    let split = Format::pick(p.has_valid_split, " · valid.jsonl present", "");
    let excerpt = if p.excerpt_lines.is_empty() {
        "(no valid JSON object rows)".into()
    } else {
        p.excerpt_lines.join("\n")
    };
    let src = format!(
        "Source: {} ({})",
        Format::middle_truncate(&p.selected_path.display().to_string(), 64),
        Format::pick(
            p.is_directory,
            "directory → train.jsonl",
            "single JSONL file"
        )
    );
    UiSurface::titled_card(
        "lora-ds-preview-card",
        format!(
            "{} · {}{cap} {} · {}{split}{bad}",
            p.schema_label,
            p.row_count,
            Format::pick(p.row_count == 1, "row", "rows"),
            Format::bytes(p.file_bytes)
        ),
        Some(src.into()),
        None,
        cx,
    )
    .child(UiSurface::selectable_mono("lora-ds-excerpt", excerpt, cx))
}

fn render_lora_live_run(run: &LoraRunView, cx: &App) -> Stateful<Div> {
    let title = format!(
        "{} — {}",
        run.runner_label.unwrap_or("LoRA Runner"),
        run.status_line.as_deref().unwrap_or("Active")
    );
    let metric_line = run.latest_metric.as_ref().map(|m| {
        let mut p = vec![format!("Iter {}/{}", m.iter, run.total_iters)];
        for (v, lbl) in [(m.train_loss, "train loss"), (m.val_loss, "val loss")] {
            if let Some(x) = v.filter(|x| x.is_finite()) {
                p.push(format!("{lbl} {x:.4}"));
            }
        }
        if let Some(v) = m.tokens_per_sec.filter(|v| v.is_finite()) {
            p.push(format!("{v:.1} tok/s"));
        }
        if let Some(eta) = m.eta_seconds {
            p.push(format!("ETA {eta}s"));
        }
        p.join(" · ")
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
    card.when(!logs.is_empty(), |c| {
        c.child(UiSurface::inset_text(logs, false, cx))
    })
}

fn render_lora_job_rows(jobs: &[LoraTrainingJob], run: &LoraRunView, cx: &App) -> Vec<AnyElement> {
    if jobs.is_empty() {
        return Vec::new();
    }
    let head = UiSurface::quiet(
        format!(
            "Saved LoRA Jobs (lora-jobs.json · {})",
            Format::plural(jobs.len(), "record", "records")
        ),
        cx,
    )
    .into_any_element();
    std::iter::once(head)
        .chain(jobs.iter().take(10).enumerate().map(|(ix, job)| {
            let live = run.running && run.job_id.as_deref() == Some(job.job_id.as_str());
            let st = if job.status == "running" && !live {
                "running (prior session)"
            } else {
                job.status.as_str()
            };
            let short_id: String = job.job_id.chars().take(8).collect();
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
                    st.to_owned(),
                    cx,
                ))
                .into_any_element()
        }))
        .collect()
}

impl WorkspaceWindow {
    fn is_local_servers_visible(&self, cx: &App) -> bool {
        self.active_sphere == CloakSphere::Local
            && cx
                .try_global::<LocalWorkspaceGlobal>()
                .and_then(|g| g.windows.get(&self.window_id))
                .is_some_and(|e| {
                    let s = e.read(cx);
                    s.active_page == LocalPage::Models
                        && s.studio_tab == StudioToolTab::LocalServers
                })
    }

    fn clear_approved_route_if_matching(
        &self,
        url: Option<String>,
        msg: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(url) = url else {
            return;
        };
        let matches = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .engines
            .config
            .approved_server_url
            .as_deref()
            == Some(url.as_str());
        if matches {
            self.mutate_engines_config_async(
                move |cfg| {
                    if cfg.approved_server_url.as_deref() == Some(url.as_str()) {
                        cfg.approved_server_url = None;
                        cfg.approved_server_kind = None;
                        cfg.routing_enabled = false;
                    }
                    Ok(msg.into())
                },
                cx,
            );
        }
    }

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
        let (need_mlx, need_muse) = (ui.engines.mlx.needs_probe(), ui.engines.muse.needs_probe());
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
            |dir| load_engines_config_readonly(&dir),
            |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok(cfg) => s.engines.config = cfg,
                    Err(e) => s.engines.config_error = Some(e),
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
            move |dir| mutate_engines_config_locked(&dir, mutate),
            |s, res, _| {
                s.engines.config_loaded = true;
                match res {
                    Ok((cfg, note)) => {
                        s.engines.config = cfg;
                        s.engines.config_notice = Some(note);
                    }
                    Err(e) => s.engines.config_error = Some(e),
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
            if cancel.load(Ordering::Acquire)
                || !weak
                    .read_with(cx, |t, cx| t.engine_session_current(service_gen, cx))
                    .unwrap_or(false)
            {
                return;
            }
            run.update(cx, |e| apply(e, result));
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn trigger_loopback_server_scan(&self, manual: bool, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            if manual {
                self.update_local_ui(cx, |s| {
                    s.engines.last_scan_label =
                        Some("Live port scanning is disabled in offline fixture mode.".into());
                });
            }
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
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
        let (run, eps, cfg_loaded) = ent.update(cx, |s, cx| {
            s.engines.scan_gen = s.engines.scan_gen.saturating_add(1);
            s.engines.active_scan = Some(ActiveScanHandle(Arc::clone(&cancel)));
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
            move |dir, cancel| {
                let eps = if cfg_loaded {
                    eps
                } else {
                    load_engines_config_readonly(dir)
                        .map(|c| c.custom_endpoints)
                        .unwrap_or(eps)
                };
                let db = cloak_core::darkbloom_host::read_darkbloom_local_handoff_enabled(dir);
                discover_local_servers_blocking(&eps, db, cancel)
            },
            |e, (results, probed)| {
                e.scanning_servers = false;
                e.active_scan = None;
                let n = results.len();
                e.discovered_servers = results;
                let ts = chrono::Utc::now().format("%H:%M:%S UTC");
                e.last_scan_label = Some(format!(
                    "Checked {probed} loopback endpoints at {ts} ({n} responding)."
                ));
            },
            cx,
        );
    }

    pub(crate) fn maybe_probe_lora_studio(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let (need_jobs, need_probe) = {
            let e = &local_ui_entity(&self.window_id, cx).read(cx).engines;
            (
                !e.lora_jobs_loaded,
                !e.lora_toolchain.probed && !e.lora_probing,
            )
        };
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
            |dir| load_lora_jobs_readonly(&dir),
            |s, res, _| {
                s.engines.lora_jobs_loaded = true;
                match res {
                    Ok(jobs) => s.engines.lora_jobs = jobs,
                    Err(e) => s.engines.lora_jobs_error = Some(e),
                }
            },
            cx,
        );
    }

    fn trigger_lora_toolchain_probe(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if self.service.is_fixture_mode() {
            return self.update_local_ui(cx, |s| {
                s.engines.lora_action_notice =
                    Some("Host Python/Unsloth probing is disabled in offline fixture mode.".into());
            });
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let cancel = Arc::new(AtomicBool::new(false));
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_probe_gen = s.engines.lora_probe_gen.saturating_add(1);
            s.engines.lora_probe_handle = Some(ActiveScanHandle(Arc::clone(&cancel)));
            s.engines.lora_probing = true;
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_probe_gen)
        });
        self.spawn_engine_probe(
            sess.service_generation,
            cancel,
            run,
            probe_lora_toolchain_blocking,
            |e, rep| {
                e.lora_probing = false;
                e.lora_probe_handle = None;
                e.lora_toolchain = rep;
            },
            cx,
        );
    }

    fn pick_engine_path(&self, target: EnginePath, window: &mut Window, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let svc_gen = sess.service_generation;
        let ent = local_ui_entity(&self.window_id, cx);
        let e = &ent.read(cx).engines;
        let (title, dirs, run, input) = match target {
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
            EnginePath::Dataset(dirs) => (
                Format::pick(
                    dirs,
                    "Choose Dataset Folder (train.jsonl)",
                    "Choose Scrubbed JSONL Dataset File",
                ),
                dirs,
                e.capture_run(&ent, |e| e.lora_run_gen),
                e.inputs.lora_dataset_path.clone(),
            ),
        };
        let win_h = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !dirs,
            directories: dirs,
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
            let ok = weak
                .read_with(cx, |t, cx| t.engine_session_current(svc_gen, cx))
                .unwrap_or(false)
                && run.active(cx, |e| match target {
                    EnginePath::Mlx => !e.mlx.is_busy(),
                    EnginePath::Muse => !e.muse.is_busy(),
                    EnginePath::Dataset(_) => !e.lora_run.running,
                });
            if !ok {
                return;
            }
            let display = path.to_string_lossy().into_owned();
            let _ = win_h.update(cx, |_, w, cx| {
                if let Some(s) = input.as_ref() {
                    s.update(cx, |st, cx| st.set_value(display, w, cx));
                }
            });
            let _ = weak.update(cx, |t, cx| match target {
                EnginePath::Mlx | EnginePath::Muse => cx.notify(),
                EnginePath::Dataset(_) => t.inspect_lora_dataset_path(path, cx),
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
            move |_| scan_lora_dataset(&path, false),
            |s, res, _| {
                s.engines.lora_dataset_loading = false;
                match res {
                    Ok(prev) => s.engines.lora_dataset_preview = Some(prev),
                    Err(e) => {
                        s.engines.lora_dataset_preview = None;
                        s.engines.lora_dataset_error = Some(e);
                    }
                }
            },
            cx,
        );
    }

    fn lora_action_form(&self, cx: &mut Context<Self>) -> Option<ValidatedLoraForm> {
        match local_ui_entity(&self.window_id, cx)
            .read(cx)
            .engines
            .read_validated_lora_form(cx)
            .1
        {
            Ok(f) => Some(f),
            Err(errs) => {
                self.update_local_ui(cx, |s| s.engines.lora_action_error = Some(errs.join(" ")));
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
        let e = &local_ui_entity(&self.window_id, cx).read(cx).engines;
        let schema = e
            .selected_lora_dataset(cx)
            .map_or("Uninspected JSONL", |p| p.schema_label);
        let runner = e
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
            move |dir| {
                let (_, recipe, _) = save_lora_job_config(&dir, &form, schema, runner, false)?;
                Ok::<_, String>((recipe, load_lora_jobs_readonly(&dir)?))
            },
            |s, res, _| match res {
                Ok((recipe, jobs)) => {
                    s.engines.lora_jobs = jobs;
                    s.engines.lora_jobs_loaded = true;
                    s.engines.lora_action_notice = Some(format!(
                        "Saved reproducible config & job record (not started): {}",
                        recipe.display()
                    ));
                }
                Err(e) => s.engines.lora_action_error = Some(e),
            },
            cx,
        );
    }

    fn start_lora_training_run(&self, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        if sess.locked || self.service.is_fixture_mode() || self.is_any_break_ui_active(cx) {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let (running, toolchain, schema) = {
            let e = &ent.read(cx).engines;
            (
                e.lora_run.running,
                e.lora_toolchain.clone(),
                e.selected_lora_dataset(cx).map(|p| p.schema_label),
            )
        };
        if running {
            return;
        }
        let set_err = |msg: &str, cx: &mut Context<Self>| {
            self.update_local_ui(cx, |s| s.engines.lora_action_error = Some(msg.into()));
        };
        let Some(runner) = toolchain.active_runner else {
            return set_err("Install Unsloth toolchain to run local fine-tuning.", cx);
        };
        let Some(form) = self.lora_action_form(cx) else {
            return;
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        if !form.is_local_model && !online_ok {
            return set_err(
                "Downloading a Hugging Face base model requires Private cloud \
                 (with Offline Session off). Select a local non-symlink model folder.",
                cx,
            );
        }
        if let Some(reason) = schema.and_then(|s| schema_incompatibility_reason(runner, s)) {
            return set_err(reason, cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let suppress = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let total_iters = form.values.computed_iters;
        let data_dir = self.service.data_dir();
        let run = ent.update(cx, |s, cx| {
            s.engines.lora_run_gen = s.engines.lora_run_gen.saturating_add(1);
            s.engines.lora_action_error = None;
            s.engines.lora_action_notice = None;
            s.engines.lora_run_uses_remote_ref = !form.is_local_model;
            s.engines.lora_run = LoraRunView {
                running: true,
                runner_label: Some(runner.label()),
                total_iters,
                status_line: Some(format!("Starting {}…", runner.label())),
                ..LoraRunView::default()
            };
            s.engines.lora_run_handle = Some(ActiveLoraRunHandle {
                data_dir: data_dir.clone(),
                cancel: Arc::clone(&cancel),
                suppress_disk_persist: Arc::clone(&suppress),
                child: Arc::clone(&child_slot),
                _job: None,
            });
            cx.notify();
            s.engines.capture_run(&ent, |e| e.lora_run_gen)
        });
        let data_dir_done = data_dir.clone();
        let svc_gen = sess.service_generation;
        let offline_env = !online_ok || form.is_local_model;
        let cancel_bg = Arc::clone(&cancel);
        cx.spawn(async move |weak, cx| {
            let prep = cx
                .background_executor()
                .spawn(async move {
                    prepare_and_spawn_lora_child(
                        &data_dir,
                        &form,
                        runner,
                        &toolchain,
                        offline_env,
                        &cancel_bg,
                    )
                })
                .await;
            let (job, mut child) = match prep {
                Ok(p) => p,
                Err(err) => {
                    run.update(cx, |e| {
                        e.finish_lora_run("Failed to start.".into());
                        e.lora_action_error = Some(err);
                    });
                    let _ = weak.update(cx, |_, cx| cx.notify());
                    return;
                }
            };
            let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
            let job_obj = ProcessJobObject::attach_pid(child.id()).ok();
            let (job_id, out_dir_str) = (job.job_id.clone(), job.spec.adapter_out_dir.clone());
            *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
            let accepted = run.install(&weak, svc_gen, &cancel, cx, |e| {
                e.lora_run_handle.as_mut()?._job = job_obj;
                e.lora_run.job_id = Some(job_id.clone());
                e.lora_run.status_line =
                    Some(format!("Running {} → {out_dir_str}", runner.label()));
                Some(())
            });
            if !accepted {
                terminate_child_async(&child_slot, None);
                if !suppress.load(Ordering::Acquire) {
                    cx.background_executor()
                        .spawn(async move {
                            update_lora_job_status(&data_dir_done, &job_id, "cancelled", None, true)
                        })
                        .await;
                }
                return;
            }
            let _ = weak.update(cx, |t, cx| t.load_lora_jobs_async(cx));
            let rx = spawn_lora_streams(
                (stdout, stderr),
                child_slot,
                total_iters,
                data_dir_done,
                job_id,
                cancel,
                Arc::clone(&suppress),
            );
            loop {
                let (mut lines, mut metric, mut done) = (Vec::new(), None, None);
                for _ in 0..64 {
                    match rx.try_recv() {
                        Ok(LoraRunEvent::Line(l)) => lines.push(l),
                        Ok(LoraRunEvent::Metric(pt)) => metric = Some(pt),
                        Ok(LoraRunEvent::Exited { code, status }) => {
                            done = Some(Some((code, status)));
                            break;
                        }
                        Err(smol::channel::TryRecvError::Closed) => {
                            done = Some(None);
                            break;
                        }
                        Err(smol::channel::TryRecvError::Empty) => break,
                    }
                }
                if !lines.is_empty() || metric.is_some() {
                    run.update(cx, |e| {
                        e.lora_run.log_tail.extend(lines);
                        let over = e.lora_run.log_tail.len().saturating_sub(MAX_LOG_TAIL_LINES);
                        e.lora_run.log_tail.drain(..over);
                        if let Some(pt) = metric {
                            e.lora_run.latest_metric = Some(pt);
                        }
                    });
                }
                if let Some(exit) = done {
                    if let Some((code, status)) = exit {
                        let summary = match status {
                            "completed" => format!("Training completed → {out_dir_str}"),
                            "cancelled" => "Training cancelled.".into(),
                            _ => format!(
                                "Training exited with code {}.",
                                code.map_or_else(|| "unknown".into(), |c| c.to_string())
                            ),
                        };
                        run.update(cx, |e| e.finish_lora_run(summary));
                        let _ = weak.update(cx, |t, cx| {
                            if !t.session.read(cx).locked && !suppress.load(Ordering::Acquire) {
                                t.load_lora_jobs_async(cx);
                            }
                            cx.notify();
                        });
                    } else {
                        run.try_update(cx, |e| {
                            e.lora_run
                                .running
                                .then(|| e.finish_lora_run("Training stream closed.".into()))
                        });
                    }
                    break;
                }
                if !run.active(cx, |e| e.lora_run.running) {
                    break;
                }
                let _ = weak.update(cx, |_, cx| cx.notify());
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }
        })
        .detach();
    }

    fn stop_lora_training_run(&self, cx: &mut Context<Self>) {
        let active_id = local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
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
                move |dir| {
                    update_lora_job_status(&dir, &jid, "cancelled", None, true);
                    load_lora_jobs_readonly(&dir)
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
            cx.listener(move |t, _, _, cx| t.mutate_engines_config_async(edit.clone(), cx)),
        )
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
            cx.listener(move |t, _, w, cx| t.pick_engine_path(target, w, cx)),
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
            UiSurface::bar()
                .gap_1()
                .children(picks.into_iter().enumerate().map(|(ix, (name, path, _))| {
                    let slot = input.clone();
                    Btn::of(
                        format!("{prefix}-{ix}"),
                        Format::middle_truncate(&name, width),
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |_, _, w, cx| {
                            if let Some(s) = slot.as_ref() {
                                s.update(cx, |st, cx| st.set_value(path.clone(), w, cx));
                            }
                        }),
                    )
                }))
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
                        Some((
                            a.display_name.clone(),
                            p,
                            a.resource_estimate.download_bytes_known.unwrap_or(0),
                        ))
                    }),
            )
            .filter(|(_, p, _)| !p.is_empty() && seen.insert(p.clone()))
            .take(6)
            .collect()
    }

    fn render_server_card(
        ix: usize,
        srv: &DiscoveredLocalServer,
        cfg: &LocalEnginesConfig,
        disabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let approved = cfg.approved_server_url.as_deref() == Some(srv.base_url.as_str())
            && cfg.approved_server_kind.as_deref() == Some(srv.kind.as_str());
        let (tone, status) = match srv.health_status.as_deref() {
            Some("warming") => (NoticeTone::SecurityOrange, "Warming"),
            Some("loading") => (NoticeTone::SecurityOrange, "Loading"),
            Some("unavailable") => (NoticeTone::ErrorRed, "Unavailable"),
            _ => (NoticeTone::LiveGreen, "Verified loopback"),
        };
        let mut title = format!("{} · {}", srv.kind, srv.base_url);
        if let Some(v) = &srv.server_version {
            title.push_str(&format!(" · {v}"));
        }
        let (url, kind) = (srv.base_url.clone(), srv.kind.clone());
        let approve = Self::config_button(
            format!("loopback-srv-approve-{ix}"),
            Format::pick(approved, "Approved", "Approve Endpoint"),
            choice_kind(!approved),
            approved || disabled,
            move |c| {
                let canon =
                    canonicalize_loopback_to_numeric(&url).ok_or("Refused non-loopback URL.")?;
                c.routing_enabled = false;
                c.approved_server_url = Some(canon.clone());
                c.approved_server_kind = Some(kind.clone());
                Ok(format!(
                    "Approved {kind} ({canon}). Enable routing above when ready."
                ))
            },
            cx,
        );
        let right = UiSurface::row_wrap()
            .child(StatusPill::label(status, tone, cx))
            .child(approve)
            .into_any_element();
        UiSurface::titled_card(
            format!("loopback-srv-card-{ix}"),
            title,
            Some(srv.model_summary().into()),
            Some(right),
            cx,
        )
        .children(srv.badges(cx))
        .child(UiSurface::quiet(srv.locality_note.clone(), cx))
        .into_any_element()
    }

    fn add_custom_endpoint(&self, input: &Option<Entity<InputState>>, cx: &mut Context<Self>) {
        let raw = read_input_trimmed(input, cx);
        let Some(canon) = canonicalize_loopback_to_numeric(server_base(&raw)) else {
            return self.update_local_ui(cx, |s| {
                s.engines.config_notice = None;
                s.engines.config_error = Some(
                    "Refused non-loopback URL. Use plain http://127.0.0.1:<port> or http://[::1]:<port>."
                        .into(),
                );
            });
        };
        self.mutate_engines_config_async(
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
                    "Saved custom loopback endpoint {canon}. Click Refresh Servers to probe it."
                ))
            },
            cx,
        );
    }

    pub(crate) fn render_local_engines_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let mode = self.break_ui_mode(cx);
        let live = (mode == BreakUiMode::Normal).then_some(&ui.engines);
        let has_live = live.is_some();
        let disabled = sess.locked || !has_live;
        let scanning = live.is_some_and(|s| s.scanning_servers);
        let (servers, last_scan) = match live {
            Some(s) => (
                s.discovered_servers.clone(),
                s.last_scan_label
                    .as_deref()
                    .unwrap_or("Click Refresh Servers to probe listening loopback APIs.")
                    .to_owned(),
            ),
            None => (
                break_ui_servers(mode),
                format!("Preview mode ({}) — live ports not probed.", mode.label()),
            ),
        };
        let cfg = live.map(|s| s.config.clone()).unwrap_or_default();
        let cfg_err = live.and_then(|s| s.config_error.clone());
        let cfg_notice = live.and_then(|s| s.config_notice.clone());
        let custom_inp = ui.engines.inputs.custom_endpoint.clone();
        let profile_note = Format::pick(
            sess.offline_session_enforced || sess.security_profile == SecurityProfile::LocalOnly,
            "Numeric loopback only (127.0.0.1 / [::1]) — safe offline.",
            "Numeric loopback only (127.0.0.1 / [::1]) — zero external egress.",
        );
        let ports_hint = WELL_KNOWN_LOCAL_SERVERS
            .iter()
            .map(|(k, p, n)| format!("{k} :{p} ({n})"))
            .collect::<Vec<_>>()
            .join(" · ");
        let server_items: Vec<AnyElement> = if servers.is_empty() && !scanning {
            vec![
                EmptyState::new(
                    "local-servers-empty",
                    "No local inference servers detected",
                    "Start Ollama, LM Studio, mlx-serve, oMLX, llama-server, TensorFold, Splash, \
                     or Darkbloom Local on 127.0.0.1, then click Refresh Servers.",
                )
                .render(cx)
                .into_any_element(),
            ]
        } else {
            servers
                .iter()
                .enumerate()
                .map(|(ix, srv)| Self::render_server_card(ix, srv, &cfg, disabled, cx))
                .collect()
        };
        let custom_c = custom_inp.clone();
        let custom_row = UiSurface::col()
            .child(UiSurface::input_bar(
                "local-engines-custom-input",
                custom_inp.as_ref(),
                Btn::view(
                    "local-engines-custom-add",
                    "Add Endpoint",
                    Btn::Ghost,
                    disabled,
                    move |t, cx| t.add_custom_endpoint(&custom_c, cx),
                    cx,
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
                            move |c| {
                                c.custom_endpoints.retain(|u| u != &target);
                                Ok(format!("Removed {target}."))
                            },
                            cx,
                        )
                    }),
                ))
            });

        let notices = engine_notices(
            [
                (
                    "local-engines-cfg-err",
                    NoticeTone::ErrorRed,
                    "Engine Config Issue",
                    cfg_err,
                ),
                (
                    "local-engines-cfg-notice",
                    NoticeTone::Neutral,
                    "Engine Config",
                    cfg_notice,
                ),
            ],
            cx,
        );
        FormPageBuilder::new("studio-local-engines-root")
            .gap(8.0)
            .bare_section("studio-local-servers-group", cx)
            .view_action(
                "Local Inference Servers",
                format!("{profile_note} {ports_hint}. {last_scan}"),
                (
                    "local-servers-scan-btn",
                    Format::pick(scanning, "Scanning…", "Refresh Servers"),
                    Btn::Primary,
                    scanning || disabled,
                ),
                |t, cx| t.trigger_loopback_server_scan(true, cx),
                cx,
            )
            .rows(notices)
            .when(fixture && has_live, |f| {
                f.row(UiSurface::quiet("Offline fixture mode active — live host port probing is skipped.", cx))
            })
            .when_some(cfg.approved_server_url.clone(), |f, approved| {
                let on = cfg.routing_enabled;
                let kind_lbl = cfg.approved_server_kind.as_deref().unwrap_or(GENERIC_SERVER);
                f.sub(
                    format!("Approved External Endpoint · {kind_lbl}"),
                    format!(
                        "{approved} · Saved in local-engines.json (routing {} — when enabled with \
                         Offline Session off, local and External Local chat dispatch prefer this \
                         numeric loopback endpoint).",
                        Format::pick(on, "enabled", "paused")
                    ),
                    Btn::pair(
                        Self::config_button(
                            "local-engines-routing-toggle",
                            Format::pick(on, "Pause Routing Pref", "Enable Routing Pref"),
                            choice_kind(on),
                            disabled,
                            move |c| {
                                c.routing_enabled = !on;
                                Ok(Format::pick(
                                    c.routing_enabled,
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
                            |c| {
                                c.approved_server_url = None;
                                c.approved_server_kind = None;
                                c.routing_enabled = false;
                                Ok("Cleared approved external loopback endpoint.".into())
                            },
                            cx,
                        ),
                    ),
                    cx,
                )
            })
            .rows(server_items)
            .row(custom_row)
            .standalone(self.render_managed_mlx_section(sess.locked, fixture, mode, cx), cx)
            .standalone(self.render_managed_muse_section(sess.locked, fixture, mode, cx), cx)
            .finish(cx)
            .into_any_element()
    }

    pub(crate) fn render_lora_studio_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let fixture = self.service.is_fixture_mode();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let mode = self.break_ui_mode(cx);
        let live = (mode == BreakUiMode::Normal).then_some(&ui.engines);
        let disabled = sess.locked || live.is_none();
        let probing = live.is_some_and(|s| s.lora_probing);
        let toolchain = live.map_or_else(
            || LoraToolchainReport {
                probed: true,
                ram_gib: 32,
                summary: format!(
                    "Preview mode ({}) — host toolchain probing and disk access disabled.",
                    mode.label()
                ),
                ..Default::default()
            },
            |s| s.lora_toolchain.clone(),
        );
        let ds_loading = live.is_some_and(|s| s.lora_dataset_loading);
        let ds_preview = live.and_then(|s| s.selected_lora_dataset(cx)).cloned();
        let ds_err_msg = live.and_then(|s| s.lora_dataset_error.clone());
        let jobs = live.map_or_else(Vec::new, |s| s.lora_jobs.clone());
        let jobs_err_msg = live.and_then(|s| s.lora_jobs_error.clone());
        let action_err = live.and_then(|s| s.lora_action_error.clone());
        let action_notice = live.and_then(|s| s.lora_action_notice.clone());
        let run = live.map(|s| s.lora_run.clone()).unwrap_or_default();
        let inp = &ui.engines.inputs;
        let (base_inp, ds_inp, out_inp) = (
            inp.lora_base_model.clone(),
            inp.lora_dataset_path.clone(),
            inp.lora_output_dir.clone(),
        );
        let fields = [
            ("lora-rank-in", "Rank (4–128)", inp.lora_rank.clone()),
            ("lora-alpha-in", "Alpha (1–512)", inp.lora_alpha.clone()),
            ("lora-epochs-in", "Epochs (1–20)", inp.lora_epochs.clone()),
            ("lora-lr-in", "LR (1e-6–1e-2)", inp.lora_lr.clone()),
        ];
        let local_picks = Self::collect_mlx_model_picks(ui, mode);
        let (vals, form_res) = ui.engines.read_validated_lora_form(cx);
        let form_errors = form_res.as_ref().err().cloned().unwrap_or_default();
        let sel_base = read_input_trimmed(&base_inp, cx);
        let sel_bytes = local_picks
            .iter()
            .find(|(_, p, _)| p == &sel_base)
            .map(|(_, _, b)| *b)
            .filter(|&b| b > 0);
        let ram = if toolchain.ram_gib > 0 {
            toolchain.ram_gib
        } else {
            detect_system_memory_gib()
                .unwrap_or(16)
                .min(u32::MAX as u64) as u32
        };
        let fit: AppleSiliconLoraPlan = estimate_apple_silicon_lora_plan(
            sel_bytes.unwrap_or(4 * GIB),
            4096,
            (ram as u64).saturating_mul(GIB),
            0,
            vals.rank,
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
        let schema_incompat = toolchain.active_runner.and_then(|r| {
            ds_preview
                .as_ref()
                .and_then(|p| schema_incompatibility_reason(r, p.schema_label))
        });
        let in_dis = run.running || disabled;
        let can_save = form_res.is_ok() && !in_dis;
        let can_start = can_save
            && !fixture
            && toolchain.active_runner.is_some()
            && !remote_blocked
            && schema_incompat.is_none();
        let data_dir = self.service.data_dir();
        let cli_cmd = form_res
            .as_ref()
            .map(|f| {
                format_reproducible_lora_cli(
                    &data_dir,
                    f,
                    toolchain.active_runner,
                    ds_preview.as_ref().map(|p| p.schema_label),
                )
            })
            .unwrap_or_default();
        let ds_c = ds_inp.clone();
        let num_fields: Vec<_> = fields
            .iter()
            .filter_map(|(id, lbl, s)| {
                s.as_ref().map(|i| {
                    UiSurface::labeled_input(*id, *lbl, i, in_dis, cx)
                        .w(px(110.))
                        .min_w(px(90.))
                })
            })
            .collect();
        let presets: Vec<_> = [
            ("r=8 / α=16", ["8", "16", "2", "1e-4"]),
            ("r=16 / α=32", ["16", "32", "3", "2e-4"]),
            ("r=32 / α=64", ["32", "64", "3", "1e-4"]),
        ]
        .into_iter()
        .enumerate()
        .map(|(ix, (lbl, vs))| {
            let slots = fields.clone().map(|(_, _, s)| s);
            Btn::of(
                format!("lora-preset-{ix}"),
                lbl,
                Btn::Ghost,
                in_dis,
                cx.listener(move |_, _, w, cx| {
                    for (slot, v) in slots.iter().zip(vs) {
                        if let Some(i) = slot {
                            i.update(cx, |st, cx| st.set_value(v.to_owned(), w, cx));
                        }
                    }
                }),
            )
        })
        .collect();
        let start_lbl = toolchain.active_runner.map_or_else(
            || "Start Training".into(),
            |r| format!("Start Training ({})", r.label()),
        );
        let run_bar = ActionBar::new("lora-plan-actions")
            .secondary(Btn::view(
                "lora-save-config-btn",
                "Save Config / Recipe",
                Btn::Ghost,
                !can_save,
                |t, cx| t.save_lora_config_only(cx),
                cx,
            ))
            .secondary(CopySecretButton::view_plain(
                "lora-copy-cli-btn",
                "Copy CLI",
                cli_cmd,
                form_res.is_err() || disabled,
                |t, cx| {
                    t.update_local_ui(cx, |s| {
                        s.engines.lora_action_notice =
                            Some("Copied reproducible LoRA CLI command.".into())
                    })
                },
                cx,
            ))
            .when(!run.running, |b| {
                b.primary(Btn::v_primary(
                    "lora-start-train-btn",
                    start_lbl,
                    !can_start,
                    |t, cx| t.start_lora_training_run(cx),
                    cx,
                ))
            })
            .when(run.running, |b| {
                b.danger(Btn::view(
                    "lora-stop-train-btn",
                    "Stop Training",
                    Btn::Danger,
                    false,
                    |t, cx| t.stop_lora_training_run(cx),
                    cx,
                ))
            })
            .render(cx);
        let warn_notices = engine_notices(
            [
                (
                    "lora-validation-err",
                    NoticeTone::SecurityOrange,
                    "Check Training Configuration",
                    (!form_errors.is_empty()).then(|| form_errors.join("\n")),
                ),
                (
                    "lora-remote-blocked",
                    NoticeTone::SecurityOrange,
                    "Remote Base Model Blocked",
                    remote_blocked.then(|| {
                        "Switch to Private cloud (with Offline Session off) or pick a local \
                         non-symlink model folder before starting training."
                            .into()
                    }),
                ),
                (
                    "lora-schema-warn",
                    NoticeTone::SecurityOrange,
                    "Dataset Schema Notice",
                    schema_incompat.map(str::to_owned),
                ),
            ],
            cx,
        );
        let action_notices = engine_notices(
            [
                (
                    "lora-action-err",
                    NoticeTone::ErrorRed,
                    "LoRA Action Error",
                    action_err,
                ),
                (
                    "lora-action-notice",
                    NoticeTone::Neutral,
                    "LoRA Studio",
                    action_notice,
                ),
            ],
            cx,
        );
        let live_card = (run.running || run.status_line.is_some() || !run.log_tail.is_empty())
            .then(|| render_lora_live_run(&run, cx));
        let job_rows = render_lora_job_rows(&jobs, &run, cx);

        let base_row = UiSurface::col()
            .when_some(base_inp.as_ref(), |el, i| {
                el.child(UiSurface::labeled_input(
                    "lora-base-model-input",
                    "Base Model (local folder or HF repo ID)",
                    i,
                    in_dis,
                    cx,
                ))
            })
            .children(Self::model_quick_picks(
                "lora-base-pick",
                28,
                local_picks,
                &base_inp,
                in_dis,
                cx,
            ));
        let ds_btns = UiSurface::row_wrap()
            .children(
                [
                    ("lora-pick-jsonl-btn", "Choose JSONL…", false),
                    ("lora-pick-dir-btn", "Choose Folder…", true),
                ]
                .map(|(id, lbl, d)| Self::path_button(id, lbl, EnginePath::Dataset(d), in_dis, cx)),
            )
            .child(Btn::view(
                "lora-inspect-ds-btn",
                Format::pick(ds_loading, "Inspecting…", "Preview"),
                Btn::Ghost,
                ds_loading || in_dis,
                move |t, cx| {
                    let raw = read_input_trimmed(&ds_c, cx);
                    if !raw.is_empty() {
                        t.inspect_lora_dataset_path(expand_tilde(&raw), cx);
                    }
                },
                cx,
            ));
        let ds_row = UiSurface::col()
            .child(UiSurface::quiet(
                "Dataset JSONL (ChatML / ShareGPT / DPO / GRPO)",
                cx,
            ))
            .child(UiSurface::input_bar(
                "lora-dataset-path-input",
                ds_inp.as_ref(),
                ds_btns,
            ));
        let hyper_row = UiSurface::col()
            .child(UiSurface::bar().gap_2().children(num_fields))
            .child(
                UiSurface::bar()
                    .gap_1()
                    .child(UiSurface::quiet(
                        format!("Derived mlx_lm iters: {}", vals.computed_iters),
                        cx,
                    ))
                    .children(presets),
            )
            .when_some(out_inp.as_ref(), |el, i| {
                el.child(UiSurface::labeled_input(
                    "lora-output-dir-input",
                    "Adapter Output Dir (inside Cloak data dir)",
                    i,
                    in_dis,
                    cx,
                ))
            });
        let ds_err = engine_notice(
            "lora-ds-err",
            NoticeTone::ErrorRed,
            "Dataset Error",
            ds_err_msg,
            cx,
        );
        let jobs_err = engine_notice(
            "lora-jobs-err",
            NoticeTone::ErrorRed,
            "Saved LoRA Jobs Issue",
            jobs_err_msg,
            cx,
        );

        FormPageBuilder::new("studio-lora-finetune-root")
            .bare_section("studio-lora-finetune-group", cx)
            .row(UiSurface::section_header(
                "Unsloth & MLX LoRA Fine-Tuning Studio",
                Some(
                    "Validate local datasets from Local → Recipes, estimate memory fit, export \
                     reproducible configs, or train locally when an optional toolchain is installed."
                        .into(),
                ),
                cx,
            ))
            .sub(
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
                    .child(Btn::view(
                        "lora-probe-toolchain-btn",
                        Format::pick(probing, "Checking…", "Check Toolchain"),
                        Btn::Ghost,
                        probing || disabled,
                        |t, cx| t.trigger_lora_toolchain_probe(cx),
                        cx,
                    )),
                cx,
            )
            .kv(
                format!(
                    "Memory Fit Estimate ({})",
                    sel_bytes.map_or_else(
                        || "4 GB default estimate".into(),
                        |b| format!("{} weights", Format::bytes(b)),
                    )
                ),
                format!(
                    "{} · Weights {} · LoRA {} · AdamW {} · Activations {}",
                    fit.summary,
                    Format::bytes(fit.base_weights_bytes),
                    Format::bytes(fit.lora_adapters_bytes),
                    Format::bytes(fit.optimizer_states_bytes),
                    Format::bytes(fit.activations_kv_bytes),
                ),
                Format::pick(fit.fits, "Fits", "Tight"),
                cx,
            )
            .row(base_row)
            .row(ds_row)
            .rows(ds_err)
            .when_some(ds_preview.as_ref(), |f, p| f.row(render_lora_dataset_preview(p, cx)))
            .row(hyper_row)
            .when(vals.alpha < vals.rank && form_errors.is_empty(), |f| {
                f.row(UiSurface::quiet(
                    "Note: alpha is smaller than rank (standard default is alpha = 2 × rank).",
                    cx,
                ))
            })
            .rows(warn_notices)
            .sub(
                "Run or Export Training Plan",
                Format::pick(
                    toolchain.active_runner.is_none(),
                    "Install Unsloth toolchain to run local fine-tuning. Save Config writes \
                     lora_config.yaml, unsloth_recipe.json, and a durable job record without simulating progress.",
                    "Saves lora_config.yaml + unsloth_recipe.json, appends a durable record to \
                     lora-jobs.json, and streams live stdout/stderr.",
                ),
                run_bar,
                cx,
            )
            .rows(action_notices)
            .when_some(live_card, |f, c| f.row(c))
            .rows(jobs_err)
            .rows(job_rows)
            .finish(cx)
            .into_any_element()
    }
}
