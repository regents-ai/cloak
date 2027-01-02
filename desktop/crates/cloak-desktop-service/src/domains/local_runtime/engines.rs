//! Loopback inference server discovery, `local-engines.json` atomic persistence,
//! and Unsloth / MLX LoRA toolchain probing, dataset inspection, recipe export, and execution.
//!
//! Reuses `cloak_door::local_server` as the single source of truth for model capability
//! classification, provider metadata enrichment, and locality caveats.

pub use cloak_door::local_server::nanocode;
use cloak_door::local_server::probe::{MAX_META_BODY_BYTES, MAX_MODELS_BODY_BYTES, response_json};

use super::{
    LoopbackProbe, MAX_HEALTH_BODY_BYTES, canonicalize_loopback_to_numeric, parse_numeric_loopback,
    server_base, terminate_child_async,
};
use crate::LocalSpeculativeStrategy;
use crate::domains::frontier_local_models::dflash2_draft_for_model;
use crate::domains::host_fs_ops::{reject_windows_reparse_points, truncate_end};
use cloak_core::app_platform::read_bounded_json;
use cloak_core::local_ai_power::render_mlx_lora_config_yaml;
use cloak_core::local_ai_wave2::{
    LoraJobStore, LoraMetricsPoint, LoraTrainingJob, LoraTrainingJobSpec, build_mlx_lora_argv,
    lora_job_config_path, parse_mlx_lora_metric_line, validate_speculative_pair,
};
use cloak_core::local_models_studio::{
    ArtifactFormat, ArtifactProvenance, PinnedArtifactStore, is_apple_silicon_host,
};
use cloak_core::memory_governor::physical_usable_budget_bytes;
use cloak_core::models::{
    default_models_dir, default_user_overrides_path, detect_gpu_backend, detect_system_memory_gib,
    find_curated_model, installed_model_dir, load_user_model_overrides,
};
use cloak_core::sidecar_integrity::{
    locate_bundled_manifest, resolve_sidecar_path, verify_sidecar_against_manifest,
    verify_sidecar_before_spawn,
};
use cloak_core::state::constant_time_eq;
use cloak_core::storage::{
    ProcessJobObject, make_owner_only_dir, open_regular_file_no_follow,
    read_bounded_regular_file_if_present, reject_symlink_path, spawn_managed_child, user_home_dir,
    with_file_lock, write_owner_only_atomically,
};
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_door::ManagedLlamaConfig;
pub use cloak_door::local_server::EvidenceSource;
use cloak_door::local_server::{
    HealthProbeInfo, TargetEvidence, apply_llama_server_props_metadata,
    apply_lm_studio_v0_metadata, apply_ollama_show_metadata, apply_static_provider_evidence,
    early_health_status, external_loopback_locality_note, identify_from_health,
    parse_target_evidence_from_models_list, qualify_server_caveats,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const GENERIC_SERVER: &str = "Local server";
pub const NANOCODE_CACHE_NOTE: &str =
    "Shared with Terminal. Nanocode can cache parts of prompts on disk.";
const ENGINES_CONFIG_FILE: &str = "local-engines.json";
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_LORA_JOBS_BYTES: u64 = 512 * 1024;
pub const MAX_CUSTOM_ENDPOINTS: usize = 8;
const MAX_DARKBLOOM_JSON_BYTES: u64 = 16 * 1024;
pub const AUTO_SCAN_MIN_INTERVAL: Duration = Duration::from_secs(10);
const MAX_DATASET_INSPECT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DATASET_PEEK_BYTES: u64 = 1024 * 1024;
const MAX_DATASET_PREVIEW_LINES: usize = 3;
const MAX_DATASET_SCAN_LINES: usize = 50_000;
const MAX_PROBE_STDOUT_BYTES: u64 = 8 * 1024;
const TOOLCHAIN_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const TOOLCHAIN_PROBE_TOTAL_BUDGET: Duration = Duration::from_secs(6);
const MAX_PYTHON_PROBE_CANDIDATES: usize = 8;
pub const MAX_LOG_TAIL_LINES: usize = 60;
const MAX_LOG_LINE_BYTES: usize = 2048;

const OFFLINE_PY_ENVS: &[(&str, &str)] = &[
    ("PYTHONDONTWRITEBYTECODE", "1"),
    ("PYTHONSAFEPATH", "1"),
    ("HF_HUB_OFFLINE", "1"),
    ("TRANSFORMERS_OFFLINE", "1"),
    ("HF_DATASETS_OFFLINE", "1"),
];

pub use cloak_door::local_server::WELL_KNOWN_LOCAL_SERVERS;

pub fn evidence_source_label(source: EvidenceSource) -> &'static str {
    match source {
        EvidenceSource::Qualified => "qualified",
        EvidenceSource::ProviderDeclared => "provider-declared",
        EvidenceSource::NameInferred => "name-inferred",
        EvidenceSource::Unknown => "unknown",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredLocalServer {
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
pub struct LocalEnginesConfig {
    #[serde(default)]
    pub custom_endpoints: Vec<String>,
    #[serde(default)]
    pub approved_server_url: Option<String>,
    #[serde(default)]
    pub approved_server_kind: Option<String>,
    #[serde(default)]
    pub routing_enabled: bool,
}

impl LocalEnginesConfig {
    pub fn forget_approval(&mut self, url: &str) -> bool {
        if self.approved_server_url.as_deref() != Some(url) {
            return false;
        }
        self.approved_server_url = None;
        self.approved_server_kind = None;
        self.routing_enabled = false;
        true
    }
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
                apply_lm_studio_v0_metadata(evidence, &v);
            }
        }
        "llama-server" | "Basalt CUDA" => {
            if let Some(p) = props {
                apply_llama_server_props_metadata(evidence, &p);
            }
        }
        "Ollama" => {
            let target_len = evidence.len().min(12);
            std::thread::scope(|s| {
                for ev in &mut evidence[..target_len] {
                    s.spawn(move || {
                        if probe.cancel.load(Ordering::Acquire) || Instant::now() >= probe.deadline
                        {
                            return;
                        }
                        if let Ok(body) = serde_json::to_vec(&json!({ "name": ev.exact_model_id }))
                            && let Some(v) = probe
                                .request("/api/show", Some(&body), MAX_META_BODY_BYTES)
                                .as_ref()
                                .and_then(response_json)
                        {
                            apply_ollama_show_metadata(ev, &v);
                        }
                    });
                }
            });
            if probe.cancel.load(Ordering::Acquire) {
                return None;
            }
        }
        _ => apply_static_provider_evidence(kind, evidence, root, health.version.as_deref()),
    }
    Some(())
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

pub fn server_snapshot(
    kind: &str,
    base_url: String,
    health_status: Option<String>,
    (server_version, caveat_badges): (Option<String>, Vec<String>),
    evidence: Vec<TargetEvidence>,
) -> DiscoveredLocalServer {
    let cap_set: BTreeSet<_> = evidence
        .iter()
        .flat_map(|m| m.advertised_capabilities.iter().cloned())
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

fn probe_single_server(
    hint: &'static str,
    addr: SocketAddr,
    base: String,
    cancel: &AtomicBool,
) -> Option<DiscoveredLocalServer> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let probe = LoopbackProbe::discovery(addr, cancel);
    if hint == nanocode::KIND {
        let root = nanocode::ready_model(&probe)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        let evidence = parse_target_evidence_from_models_list(hint, &base, &root, now, 0);
        return Some(server_snapshot(
            hint,
            base,
            Some("ready".into()),
            (None, vec![]),
            evidence,
        ));
    }
    let resp = probe.request("/v1/models", None, MAX_MODELS_BODY_BYTES)?;
    let Some(root) = response_json(&resp).filter(|v| v["data"].is_array()) else {
        if !(matches!(hint, "mlx-serve" | GENERIC_SERVER)
            || (hint == "Splash" && resp.status == 503))
        {
            return None;
        }
        let mut health = probe.health();
        let tagged = identify_from_health(&health);
        health.status = early_health_status(resp.status, &resp.body, &health);
        let early = matches!(
            health.status.as_deref(),
            Some("loading" | "warming" | "failed")
        );
        return (tagged.is_some() || (hint == "mlx-serve" && early)).then(|| {
            let k = tagged.unwrap_or(hint);
            let details = qualify_server_caveats(k, &json!({ "data": [] }), &health);
            server_snapshot(k, base, health.status, details, Vec::new())
        });
    };

    let (mut kind, props) = probe.identify(hint, &root);
    let mut health = if cloak_door::local_server::probes_health(kind) {
        probe.health()
    } else {
        HealthProbeInfo {
            status: Some("ready".into()),
            ..HealthProbeInfo::default()
        }
    };
    if kind == "oMLX"
        && (health.version.is_none() || health.body_json.is_none())
        && let Some(st) = probe.json("/api/status", MAX_HEALTH_BODY_BYTES)
    {
        if health.version.is_none() {
            health.version = st.get("version").and_then(Value::as_str).map(str::to_owned);
        }
        health.body_json.get_or_insert(st);
    }
    if kind == GENERIC_SERVER
        && let Some(from_h) = identify_from_health(&health)
    {
        kind = from_h;
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut evidence = parse_target_evidence_from_models_list(kind, &base, &root, now_unix, 0);
    evidence.truncate(256);
    enrich_provider_evidence(kind, &probe, &root, props, &health, &mut evidence)?;
    if evidence.is_empty() && matches!(health.status.as_deref(), None | Some("ready")) {
        health.status = Some("no_models".into());
    }
    let details = qualify_server_caveats(kind, &root, &health);
    let status = health.status.or_else(|| Some("ready".into()));
    Some(server_snapshot(kind, base, status, details, evidence))
}

pub fn discover_local_servers_blocking(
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
    if let Some(target) = nanocode::discover() {
        add(nanocode::KIND, target);
    }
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
    let mut results = vec![None; targets.len()];
    std::thread::scope(|s| {
        for ((hint, addr, url), slot) in targets.into_iter().zip(&mut results) {
            s.spawn(move || *slot = probe_single_server(hint, addr, url, cancel));
        }
    });
    let probed = results.len();
    (results.into_iter().flatten().collect(), probed)
}

// ============================================================================
// Atomic, Symlink-Checked Persistence & Child-Process Handles
// ============================================================================

pub(crate) trait ErrCtx<T> {
    fn ctx(self, msg: impl std::fmt::Display) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> ErrCtx<T> for Result<T, E> {
    fn ctx(self, msg: impl std::fmt::Display) -> Result<T, String> {
        self.map_err(|e| format!("{msg}: {e}"))
    }
}

fn check_engine_path(path: &Path, label: &str) -> Result<(), String> {
    reject_symlink_path(path).map_err(|_| format!("Refused symlink {label}."))?;
    reject_windows_reparse_points(path, &format!("Refused reparse point {label}."))
}

fn regular_non_symlink(path: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| !m.file_type().is_symlink() && m.is_file())
}

fn read_checked_json<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    label: &str,
    max_bytes: u64,
) -> Result<T, String> {
    check_engine_path(path, label)?;
    read_bounded_json::<T>(path, max_bytes)
        .ctx(format_args!("Could not read {label} (kept intact)"))
        .map(Option::unwrap_or_default)
}

fn write_checked_bytes(path: &Path, label: &str, bytes: &[u8]) -> Result<(), String> {
    check_engine_path(path, label)?;
    write_owner_only_atomically(path, bytes).ctx(format_args!("Could not write {label}"))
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
        make_owner_only_dir(data_dir).ctx("Could not prepare data directory")?;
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

pub(crate) fn read_engines_config(data_dir: &Path) -> Result<LocalEnginesConfig, String> {
    read_checked_json(
        &data_dir.join(ENGINES_CONFIG_FILE),
        ENGINES_CONFIG_FILE,
        MAX_CONFIG_BYTES,
    )
}

pub fn load_engines_config_readonly(data_dir: &Path) -> Result<LocalEnginesConfig, String> {
    read_engines_config(data_dir).map(sanitize_engines_config)
}

pub fn mutate_engines_config_locked(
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
        make_owner_only_dir(data_dir).ctx("Could not prepare data directory")?;
        let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
        write_checked_bytes(&path, ENGINES_CONFIG_FILE, &bytes)?;
        Ok((clean, note))
    })
}

pub struct ActiveScanHandle(pub Arc<AtomicBool>);

impl Drop for ActiveScanHandle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct WakeCounter(Mutex<u64>, Condvar);

impl WakeCounter {
    fn new() -> Self {
        Self(Mutex::new(0), Condvar::new())
    }

    fn is_triggered(&self) -> bool {
        *lock_unpoison(&self.0) > 0
    }

    fn notify(&self) {
        let mut seq = lock_unpoison(&self.0);
        *seq = seq.wrapping_add(1).max(1);
        self.1.notify_all();
    }

    fn wait_step(&self, step: Duration, seen: &mut u64) -> bool {
        let g = lock_unpoison(&self.0);
        let g = if *g != *seen {
            g
        } else {
            self.1
                .wait_timeout(g, step)
                .unwrap_or_else(|e| e.into_inner())
                .0
        };
        let woke = *g != *seen;
        *seen = *g;
        woke
    }
}

struct LoraStreamSignals {
    cancel: Arc<AtomicBool>,
    suppress: Arc<AtomicBool>,
    wake: Arc<WakeCounter>,
}

/// Opaque owning handle for an active LoRA training child process.
pub struct ActiveLoraRunHandle {
    data_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    suppress_disk_persist: Arc<AtomicBool>,
    wake: Arc<WakeCounter>,
    child: Arc<Mutex<Option<Child>>>,
    _job: Option<ProcessJobObject>,
}

impl ActiveLoraRunHandle {
    pub fn pending(data_dir: PathBuf) -> (Self, Arc<AtomicBool>, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let suppress = Arc::new(AtomicBool::new(false));
        let handle = Self {
            data_dir,
            cancel: Arc::clone(&cancel),
            suppress_disk_persist: Arc::clone(&suppress),
            wake: Arc::new(WakeCounter::new()),
            child: Arc::new(Mutex::new(None)),
            _job: None,
        };
        (handle, cancel, suppress)
    }

    pub fn cancel_before_break_ui(&self, job_id: Option<&str>) {
        if let Some(id) = job_id
            && update_lora_job_status(&self.data_dir, id, "cancelled", None, true)
        {
            self.suppress_disk_persist.store(true, Ordering::Release);
        }
    }

    /// Attaches a spawned LoRA process and returns the live stdout/stderr/exit event stream.
    pub fn attach_and_stream(
        &mut self,
        mut spawned: SpawnedLoraRun,
        total_iters: u32,
    ) -> smol::channel::Receiver<LoraRunEvent> {
        let (stdout, stderr) = (spawned.stdout.take(), spawned.stderr.take());
        let job_id = spawned.job.job_id.clone();
        *lock_unpoison(&self.child) = spawned.child.take();
        self._job = spawned.job_obj.take();
        spawn_lora_streams(
            (stdout, stderr),
            Arc::clone(&self.child),
            total_iters,
            self.data_dir.clone(),
            job_id,
            LoraStreamSignals {
                cancel: Arc::clone(&self.cancel),
                suppress: Arc::clone(&self.suppress_disk_persist),
                wake: Arc::clone(&self.wake),
            },
        )
    }
}

impl Drop for ActiveLoraRunHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.wake.notify();
        terminate_child_async(&self.child, None);
    }
}

/// Newly spawned LoRA training process awaiting attachment to `ActiveLoraRunHandle`.
/// Dropping without attaching automatically kills the child.
pub struct SpawnedLoraRun {
    pub job: LoraTrainingJob,
    child: Option<Child>,
    stdout: Option<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
    job_obj: Option<ProcessJobObject>,
}

impl Drop for SpawnedLoraRun {
    fn drop(&mut self) {
        let slot = Arc::new(Mutex::new(self.child.take()));
        terminate_child_async(&slot, None);
    }
}

// ============================================================================
// Unsloth / MLX LoRA Studio — Toolchain Probe, Dataset Preview, Validation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoraRunnerKind {
    Sidecar,
    Unsloth,
    MlxLm,
}

impl LoraRunnerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sidecar => "cloak-lora-runner",
            Self::Unsloth => "Unsloth",
            Self::MlxLm => "mlx_lm.lora",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoraToolchainReport {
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
pub struct LoraDatasetPreview {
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
pub struct LoraFormValues {
    pub rank: u32,
    pub alpha: u32,
    pub epochs: u32,
    pub learning_rate: f64,
    pub computed_iters: u32,
}

#[derive(Debug, Clone)]
pub struct ValidatedLoraForm {
    pub base_model: String,
    pub is_local_model: bool,
    pub dataset_path: PathBuf,
    pub output_dir_rel_or_abs: String,
    pub values: LoraFormValues,
}

#[derive(Debug, Clone, Default)]
pub struct LoraRunView {
    pub running: bool,
    pub job_id: Option<String>,
    pub runner_label: Option<&'static str>,
    pub total_iters: u32,
    pub latest_metric: Option<LoraMetricsPoint>,
    pub log_tail: VecDeque<String>,
    pub status_line: Option<String>,
}

pub enum LoraRunEvent {
    Line(String),
    Metric(LoraMetricsPoint),
    Exited {
        code: Option<i32>,
        status: &'static str,
    },
}

fn reject_secret_path(label: &str, path: &Path) -> Result<(), String> {
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        let l = n.to_ascii_lowercase();
        l == ".env"
            || l.starts_with(".env.")
            || l == ".envrc"
            || l.ends_with(".pem")
            || l.ends_with(".key")
    }) {
        return Err(format!(
            "{label} cannot point to a secret file (.env, .envrc, .pem, .key)."
        ));
    }
    Ok(())
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = user_home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

pub fn looks_like_local_path(raw: &str) -> bool {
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
    stop: &WakeCounter,
    overall: Instant,
) -> Option<LoraToolchainReport> {
    if cancel.load(Ordering::Acquire) || stop.is_triggered() || Instant::now() >= overall {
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
    let mut step = Duration::from_millis(2);
    let mut seen = 0u64;
    let ok = loop {
        if cancel.load(Ordering::Acquire) || stop.is_triggered() || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        if let Ok(Some(st)) = child.try_wait() {
            break st.success();
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if !rem.is_zero() {
            stop.wait_step(step.min(rem), &mut seen);
            step = (step * 2).min(Duration::from_millis(40));
        }
    };
    if !ok {
        return None;
    }
    let bytes = reader?.join().ok()?;
    let v = serde_json::from_slice::<Value>(&bytes).ok()?;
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
            .ctx("cloak-lora-runner integrity check failed")?;
        verify_sidecar_before_spawn(bin).ctx("cloak-lora-runner signature check failed")?;
        return Ok(());
    }
    #[cfg(not(debug_assertions))]
    return Err("Bundled manifest.json is missing; refusing unverified cloak-lora-runner.".into());
    #[cfg(debug_assertions)]
    Ok(())
}

pub(crate) fn host_ram_gib() -> u64 {
    static RAM: OnceLock<u64> = OnceLock::new();
    *RAM.get_or_init(|| detect_system_memory_gib().unwrap_or(16))
}

fn scale_ram_headroom(bytes: u64) -> u64 {
    ((u128::from(bytes) * 118).div_ceil(100)).min(u128::from(u64::MAX)) as u64
}

pub(crate) fn estimate_model_ram_bytes(path: &Path, extra_bytes: u64, fallback_bytes: u64) -> u64 {
    let found = match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_file() => m.len(),
        Ok(m) if !m.file_type().is_symlink() && m.is_dir() => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .take(256)
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                let weight = n.ends_with(".safetensors")
                    || n.ends_with(".gguf")
                    || n.ends_with(".bin")
                    || n.ends_with(".npz");
                let m = weight
                    .then(|| fs::symlink_metadata(e.path()).ok())
                    .flatten()?;
                (!m.file_type().is_symlink() && m.is_file()).then_some(m.len())
            })
            .fold(0u64, u64::saturating_add),
        _ => 0,
    };
    let base = if found > 0 { found } else { fallback_bytes };
    scale_ram_headroom(base.saturating_add(extra_bytes))
}

pub fn probe_lora_toolchain_blocking(data_dir: &Path, cancel: &AtomicBool) -> LoraToolchainReport {
    let ram_gib = host_ram_gib().min(u32::MAX as u64) as u32;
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
        r.sidecar_path
            .as_ref()
            .map(|_| LoraRunnerKind::Sidecar)
            .or_else(|| r.unsloth_ready.then_some(LoraRunnerKind::Unsloth))
            .or_else(|| (is_apple_silicon_host() && r.has_mlx_lm).then_some(LoraRunnerKind::MlxLm))
    };
    let rank = |r: &LoraToolchainReport| {
        if r.unsloth_ready {
            4
        } else if is_apple_silicon_host() && r.has_mlx_lm {
            3
        } else if r.has_unsloth {
            2
        } else {
            1
        }
    };
    if !cancel.load(Ordering::Acquire) {
        let candidates = locate_python_interpreters(data_dir);
        if !candidates.is_empty() {
            let deadline = Instant::now() + TOOLCHAIN_PROBE_TOTAL_BUDGET;
            let stop = WakeCounter::new();
            let mut results: Vec<Option<LoraToolchainReport>> = vec![None; candidates.len()];
            std::thread::scope(|s| {
                for (py, slot) in candidates.iter().zip(&mut results) {
                    let stop_ref = &stop;
                    s.spawn(move || {
                        if let Some(c) = probe_single_python(py, cancel, stop_ref, deadline) {
                            let done = c.unsloth_ready;
                            *slot = Some(c);
                            if done {
                                stop_ref.notify();
                            }
                        }
                    });
                }
            });
            for c in results.into_iter().flatten() {
                if rep.python_path.is_none() || rank(&c) > rank(&rep) {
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
    }
    rep.active_runner = select_runner(&rep);
    rep.summary = match rep.active_runner {
        Some(r) => format!(
            "Ready via {} · Python {} · {gpu} · {ram_gib} GB RAM",
            r.label(),
            rep.python_version.as_deref().unwrap_or("sidecar")
        ),
        None => if rep.has_unsloth {
            "Unsloth detected, but torch/trl/datasets are incomplete. \
             Install full Unsloth toolchain to run local fine-tuning."
        } else if rep.python_path.is_some() && is_apple_silicon_host() {
            "Install Unsloth toolchain to run local fine-tuning \
             (or install `mlx-lm` in Python for Apple Silicon MLX LoRA)."
        } else if rep.python_path.is_some() {
            "Install Unsloth toolchain to run local fine-tuning (`unsloth`, `torch`, `trl`, `datasets`)."
        } else {
            "Install Unsloth toolchain to run local fine-tuning (no Python 3 runtime found)."
        }
        .into(),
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
    if meta.is_dir() {
        let (train, valid) = (raw_path.join("train.jsonl"), raw_path.join("valid.jsonl"));
        check_engine_path(&train, "train.jsonl")?;
        check_engine_path(&valid, "valid.jsonl")?;
        Ok((train, true, regular_non_symlink(&valid).is_some()))
    } else {
        let has_v = raw_path
            .parent()
            .map(|p| p.join("valid.jsonl"))
            .is_some_and(|v| {
                check_engine_path(&v, "").is_ok() && regular_non_symlink(&v).is_some()
            });
        Ok((raw_path.to_path_buf(), false, has_v))
    }
}

pub fn scan_lora_dataset(raw_path: &Path, peek_only: bool) -> Result<LoraDatasetPreview, String> {
    let (inspected, is_dir, has_valid) = resolve_safe_dataset_file(raw_path)?;
    let (file, fmeta) = open_regular_file_no_follow(&inspected, "dataset JSONL")
        .ctx("Could not open dataset")?
        .ok_or_else(|| {
            if is_dir {
                "Dataset folder must contain a non-symlink `train.jsonl` file."
            } else {
                "Selected dataset file was not found."
            }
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
    let (mut rows, mut bad, mut read_b, mut capped) = (0usize, 0usize, 0u64, hit_cap);
    let (mut schema, mut excerpts, mut buf) = ("Empty JSONL", Vec::new(), Vec::new());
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
                    excerpts.push(truncate_end(t, 200));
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

pub fn schema_incompatibility_reason(runner: LoraRunnerKind, schema: &str) -> Option<&'static str> {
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

pub fn validate_path_token(label: &str, raw: &str) -> Result<String, String> {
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

pub fn parse_lora_form_values(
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

pub fn load_lora_jobs_readonly(data_dir: &Path) -> Result<Vec<LoraTrainingJob>, String> {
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
        if regular_non_symlink(&train_file).is_none() {
            return Err("Dataset folder must contain a non-symlink `train.jsonl`.".into());
        }
        if has_valid {
            return Ok(dataset_path.to_path_buf());
        }
    }
    let bytes =
        read_bounded_regular_file_if_present(&train_file, MAX_DATASET_INSPECT_BYTES, "dataset")
            .ctx("Could not read dataset JSONL")?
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
    make_owner_only_dir(&staged).ctx("Could not create dataset staging dir")?;
    let split = if lines.len() >= 2 {
        lines.len() - (lines.len() / 10).max(1)
    } else {
        0
    };
    let (train, valid) = if split > 0 {
        (&lines[..split], &lines[split..])
    } else {
        (&lines[..], &lines[..])
    };
    for (name, slice) in [("train.jsonl", train), ("valid.jsonl", valid)] {
        let body = format!("{}\n", slice.join("\n"));
        write_checked_bytes(
            &staged.join(name),
            &format!("staged {name}"),
            body.as_bytes(),
        )?;
    }
    Ok(staged)
}

impl ValidatedLoraForm {
    pub fn job_spec(&self, dataset_dir: String, adapter_out_dir: String) -> LoraTrainingJobSpec {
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

pub fn save_lora_job_config(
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

pub fn update_lora_job_status(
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

pub fn format_reproducible_lora_cli(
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
            let data = if form
                .dataset_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                out_dir.join("dataset")
            } else {
                form.dataset_path.clone()
            };
            let spec = form.job_spec(
                data.to_string_lossy().into_owned(),
                out_dir.to_string_lossy().into_owned(),
            );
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

pub fn prepare_and_spawn_lora_run(
    data_dir: &Path,
    form: &ValidatedLoraForm,
    runner: LoraRunnerKind,
    toolchain: &LoraToolchainReport,
    offline_env: bool,
    cancel: &AtomicBool,
) -> Result<SpawnedLoraRun, String> {
    let check_cancel = || {
        (!cancel.load(Ordering::Acquire))
            .then_some(())
            .ok_or_else(|| "Cancelled before launch.".to_owned())
    };
    check_cancel()?;
    if form.is_local_model {
        let t = form.base_model.trim();
        let p = expand_tilde(t);
        if !looks_like_local_path(t)
            || reject_symlink_path(&p).is_err()
            || !fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            return Err("Local base model path must be an existing non-symlink directory.".into());
        }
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
        for k in
            "HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy".split_whitespace()
        {
            cmd.env_remove(k);
        }
    }
    check_cancel()?;
    let mut child = spawn_managed_child(cmd)
        .map_err(|e| format!("Could not launch {}: {e}", runner.label()))?;
    let job_obj = ProcessJobObject::attach_pid(child.id()).ok();
    if cancel.load(Ordering::Acquire) {
        if let Some(j) = &job_obj {
            j.terminate_all();
        }
        let _ = child.kill();
        let _ = child.wait();
        update_lora_job_status(data_dir, &job.job_id, "cancelled", None, false);
        return Err("Cancelled before launch.".into());
    }
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    update_lora_job_status(data_dir, &job.job_id, "running", None, false);
    Ok(SpawnedLoraRun {
        job,
        child: Some(child),
        stdout,
        stderr,
        job_obj,
    })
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
    signals: LoraStreamSignals,
) -> smol::channel::Receiver<LoraRunEvent> {
    let LoraStreamSignals {
        cancel,
        suppress,
        wake,
    } = signals;
    let (tx, rx) = smol::channel::bounded::<LoraRunEvent>(256);
    let last_metric: Arc<Mutex<Option<LoraMetricsPoint>>> = Arc::new(Mutex::new(None));
    let spawn_pipe = |stream: Box<dyn Read + Send>, prefix: &'static str| {
        let (tx, cancel, metric, wake) = (
            tx.clone(),
            Arc::clone(&cancel),
            Arc::clone(&last_metric),
            Arc::clone(&wake),
        );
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
                    *lock_unpoison(&metric) = Some(pt.clone());
                    let _ = tx.try_send(LoraRunEvent::Metric(pt));
                }
                let _ = tx.try_send(LoraRunEvent::Line(format!("{prefix}{line}")));
            }
            wake.notify();
        });
    };
    if let Some(o) = stdout {
        spawn_pipe(Box::new(o), "");
    }
    if let Some(e) = stderr {
        spawn_pipe(Box::new(e), "[err] ");
    }
    std::thread::spawn(move || {
        let mut seen = 0u64;
        let mut poll_step = Duration::from_millis(4);
        let (code, cancelled) = loop {
            if cancel.load(Ordering::Acquire) {
                terminate_child_async(&child_slot, None);
                break (None, true);
            }
            let mut g = lock_unpoison(&child_slot);
            let Some(ch) = g.as_mut() else {
                break (None, true);
            };
            if let Ok(Some(ex)) = ch.try_wait() {
                *g = None;
                drop(g);
                break (ex.code(), cancel.load(Ordering::Acquire));
            }
            drop(g);
            poll_step = if wake.wait_step(poll_step, &mut seen) {
                Duration::from_millis(2)
            } else {
                (poll_step * 2).min(Duration::from_millis(50))
            };
        };
        let status = if cancelled {
            "cancelled"
        } else if code == Some(0) {
            "completed"
        } else {
            "failed"
        };
        if !suppress.load(Ordering::Acquire) {
            let m = lock_unpoison(&last_metric).clone();
            update_lora_job_status(&data_dir, &job_id, status, m.as_ref(), true);
        }
        let _ = tx.send_blocking(LoraRunEvent::Exited { code, status });
    });
    rx
}

// ============================================================================
// Managed llama-server Speculative Decoding & Prefix-Reuse Configuration
// ============================================================================

const DEFAULT_LLAMA_CACHE_REUSE_TOKENS: u32 = 256;
const MAX_VERIFIED_DRAFTER_CACHE_ENTRIES: usize = 32;

type VerifiedDrafterEntry = (u64, Option<SystemTime>, String);

fn verified_drafter_cache() -> &'static Mutex<BTreeMap<PathBuf, VerifiedDrafterEntry>> {
    static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, VerifiedDrafterEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedLlamaSpeculation {
    pub draft_model_path: Option<PathBuf>,
    pub draft_max: Option<u32>,
    pub draft_min: Option<u32>,
    pub spec_type: Option<String>,
}

fn canonical_regular_engine_file(path: &Path, label: &str) -> Option<(PathBuf, fs::Metadata)> {
    check_engine_path(path, label).ok()?;
    regular_non_symlink(path)?;
    let canon = fs::canonicalize(path).ok()?;
    check_engine_path(&canon, label).ok()?;
    Some((canon.clone(), regular_non_symlink(&canon)?))
}

fn verify_curated_drafter_file(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Option<PathBuf> {
    let expected_hex = expected_sha256.trim().to_ascii_lowercase();
    if expected_hex.len() != 64 || !expected_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (canon, canon_meta) = canonical_regular_engine_file(path, "speculative draft model")?;
    if expected_size > 0 && canon_meta.len() != expected_size {
        return None;
    }
    let mtime = canon_meta.modified().ok();
    if let Some((sz, mt, hex)) = lock_unpoison(verified_drafter_cache()).get(&canon)
        && *sz == canon_meta.len()
        && *mt == mtime
        && constant_time_eq(hex.as_bytes(), expected_hex.as_bytes())
    {
        return Some(canon);
    }
    let actual = sha256_file_hex(&canon).ok()?.trim().to_ascii_lowercase();
    if !constant_time_eq(actual.as_bytes(), expected_hex.as_bytes()) {
        return None;
    }
    let mut cache = lock_unpoison(verified_drafter_cache());
    if cache.len() >= MAX_VERIFIED_DRAFTER_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(canon.clone(), (canon_meta.len(), mtime, expected_hex));
    Some(canon)
}

fn resolve_curated_dflash_or_mtp(
    data_dir: &Path,
    model_id: &str,
    weights_path: &Path,
    usable_ram: u64,
) -> Option<ResolvedLlamaSpeculation> {
    let spec = find_curated_model(model_id, None).ok()?;
    let models_dir = default_models_dir(data_dir);
    let model_dir = installed_model_dir(&models_dir, &spec);
    let target_bytes = fs::metadata(weights_path).map(|m| m.len()).unwrap_or(0);
    for drafter in &spec.drafters {
        let candidates = [
            model_dir.join(&drafter.path),
            models_dir.join(&drafter.id).join(&drafter.path),
        ];
        let Some(canon) = candidates
            .iter()
            .find_map(|c| verify_curated_drafter_file(c, drafter.size, &drafter.sha256))
        else {
            continue;
        };
        let draft_bytes = fs::metadata(&canon)
            .map(|m| m.len())
            .unwrap_or(drafter.size);
        let combined = scale_ram_headroom(target_bytes.saturating_add(draft_bytes));
        if usable_ram == 0 || combined > usable_ram {
            continue;
        }
        let n_max = dflash2_draft_for_model(model_id).map_or(
            if drafter.spec_type.as_deref() == Some("draft-mtp") {
                4
            } else {
                8
            },
            |p| u32::from(p.recommended_draft_n_max),
        );
        return Some(ResolvedLlamaSpeculation {
            draft_model_path: Some(canon),
            draft_max: Some(n_max),
            draft_min: Some(1),
            spec_type: drafter.spec_type.clone(),
        });
    }
    None
}

fn resolve_pinned_artifact_gguf(
    artifact: &cloak_core::local_models_studio::ModelArtifact,
) -> Option<PathBuf> {
    if artifact.format != ArtifactFormat::Gguf {
        return None;
    }
    match &artifact.provenance {
        ArtifactProvenance::LocalFile { path } => Some(PathBuf::from(path)),
        ArtifactProvenance::HuggingFace { .. } => artifact.local_dir.as_deref().and_then(|dir| {
            artifact
                .files
                .iter()
                .find(|f| matches!(f.role.as_str(), "weights" | "shard"))
                .map(|f| Path::new(dir).join(&f.path))
        }),
    }
}

fn resolve_external_draft(
    data_dir: &Path,
    model_id: &str,
    weights_path: &Path,
    host_ram_bytes: u64,
    usable_ram: u64,
) -> Option<ResolvedLlamaSpeculation> {
    let ov_path = default_user_overrides_path();
    let candidate = check_engine_path(&ov_path, "user model overrides")
        .ok()
        .and_then(|()| {
            load_user_model_overrides(&ov_path)
                .overrides
                .into_iter()
                .find(|o| o.id == model_id)
                .and_then(|o| o.spec_draft_model.map(|p| (p, None)))
        })
        .or_else(|| {
            check_engine_path(
                &PinnedArtifactStore::default_path(data_dir),
                "pinned models",
            )
            .ok()?;
            let store = PinnedArtifactStore::open(data_dir);
            let canon_w = fs::canonicalize(weights_path).ok();
            let art_by_id = |id: &str| store.data.artifacts.iter().find(|a| a.artifact_id == id);
            let prof = store.data.profiles.iter().find(|p| {
                p.artifact_id == model_id
                    || canon_w.as_ref().is_some_and(|w| {
                        art_by_id(&p.artifact_id)
                            .and_then(resolve_pinned_artifact_gguf)
                            .and_then(|p| fs::canonicalize(p).ok())
                            .as_ref()
                            == Some(w)
                    })
            })?;
            let draft_id = (!prof.native_speculation_active)
                .then_some(prof.speculative_draft_id.as_deref())
                .flatten()?;
            let path = resolve_pinned_artifact_gguf(art_by_id(draft_id)?)?;
            Some((path, prof.speculative_depth))
        });
    let (raw_path, depth) = candidate?;
    let (canon, _) = canonical_regular_engine_file(&raw_path, "external draft model")?;
    let validation = validate_speculative_pair(weights_path, &canon, host_ram_bytes);
    if !validation.compatible || usable_ram == 0 || validation.combined_ram_bytes > usable_ram {
        return None;
    }
    Some(ResolvedLlamaSpeculation {
        draft_model_path: Some(canon),
        draft_max: Some(depth.unwrap_or(8).clamp(1, 16)),
        draft_min: Some(1),
        spec_type: None,
    })
}

/// Resolves validated local speculative decoding flags for `ManagedLlamaConfig`.
pub fn resolve_managed_llama_speculation(
    data_dir: &Path,
    model_id: &str,
    weights_path: &Path,
    strategy: LocalSpeculativeStrategy,
    memory_budget_bytes: Option<u64>,
) -> ResolvedLlamaSpeculation {
    let host_ram_bytes = host_ram_gib().saturating_mul(1_073_741_824);
    let usable_ram =
        memory_budget_bytes.unwrap_or_else(|| physical_usable_budget_bytes(host_ram_bytes, None));
    match strategy {
        LocalSpeculativeStrategy::Off => ResolvedLlamaSpeculation {
            draft_model_path: None,
            draft_max: Some(0),
            draft_min: None,
            spec_type: Some("none".into()),
        },
        LocalSpeculativeStrategy::DflashMtp => {
            resolve_curated_dflash_or_mtp(data_dir, model_id, weights_path, usable_ram)
                .unwrap_or_default()
        }
        LocalSpeculativeStrategy::ExternalDraft => {
            resolve_external_draft(data_dir, model_id, weights_path, host_ram_bytes, usable_ram)
                .unwrap_or_default()
        }
    }
}

/// Applies speculative decoding, RAM-aware slot sizing, `--slot-save-path`, and `--cache-reuse`
/// onto a `ManagedLlamaConfig` prior to launching `llama-server`.
pub fn configure_managed_llama_perf(
    cfg: &mut ManagedLlamaConfig,
    data_dir: &Path,
    strategy: LocalSpeculativeStrategy,
    slot_save_path: Option<PathBuf>,
    memory_budget_bytes: Option<u64>,
) {
    let ram_gib = host_ram_gib();
    cfg.parallel_slots = match ram_gib {
        24.. => 4,
        16.. => 2,
        _ => 1,
    };
    if cfg.fit_target_mib.is_none() {
        cfg.fit_target_mib = Some(if ram_gib >= 24 { 2048 } else { 1024 });
    }
    let spec = resolve_managed_llama_speculation(
        data_dir,
        &cfg.model_id,
        &cfg.weights_path,
        strategy,
        memory_budget_bytes,
    );
    cfg.draft_model_path = spec.draft_model_path;
    cfg.draft_max = spec.draft_max;
    cfg.draft_min = spec.draft_min;
    cfg.spec_type = spec.spec_type;
    cfg.slot_save_path = slot_save_path;
    if cfg.cache_reuse.is_none() && !cfg.engram_ssd_streaming {
        cfg.cache_reuse = Some(DEFAULT_LLAMA_CACHE_REUSE_TOKENS);
    }
}
