//! Real Chat Ask (`cloak-door`) and Project Agent (`cloak-agent-client`) execution runtime
//! plus cross-OS free disk probe (`statvfs` / `GetDiskFreeSpaceExW`).
//!
//! Honesty & Security Invariants:
//! - Never silently substitutes a different model/server when an explicit model is requested.
//! - Carries real `requested_model`, `observed_model` (ONLY `Some` when actually echoed on the
//!   wire), `served_host`, `UsageKind`, optional token counts, and optional billing (`None` when
//!   cloud omits cost — never fake `$0.00` or `"Observed 0 in / 0 out"`).
//! - Cloud requests pass `SecurityProfile`, `OfflineSession`, per-route Tor policy, and
//!   `PrivacyShield` BEFORE dispatch; never routes Tor-required calls over clearnet host helpers.
//! - Antseed and Blackthorn use direct loopback. Blackthorn can use the bridge's own login.
//! - Level-triggered `watch` cancellation (`ActiveRunCancel`) eliminates lost wakeups across
//!   pre-connect, discovery, sidecar startup, streaming, and worker teardown.

use crate::domains::door_gateway::{
    load_readonly_cloak_config as load_readonly_config, resolve_tor_socket_addr,
};
use cloak_agent_client::{
    AgentService, AgentServiceConfig, AgentSessionSnapshot, DoorHttpTransport, HostModelTransport,
    SessionPhase, SourceExcerpt, StagedProposal, locate_agent_worker_binary,
};
use cloak_core::agent_home::{JobState, PolicySnapshot};
use cloak_core::credentials::WalletSigningKey;
use cloak_core::models::{CatalogModelSpec, scan_all_installed_models};
use cloak_core::opengradient::{OpenGradientAuthKind, OpenGradientChatResult};
use cloak_core::orbio::oauth::OrbioOAuthManager;
use cloak_core::orbio::service::OrbioService;
use cloak_core::orbio::{
    OrbioConnectionState, OrbioError, OrbioPrivateTextRequest, OrbioServingProvider,
};
use cloak_core::pearl::{PearlResidency, validate_custom_base_url};
use cloak_core::provider_registry::{
    ProviderAuthType, ProviderDefinition, ProviderRegistry, TorSupportPolicy,
};
use cloak_core::security_profile::{DoorRoute, PlatformKind, SecurityProfile};
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    SecretStore, read_bounded_regular_file_if_present, reject_symlink_path, with_file_lock,
    write_owner_only_atomically,
};
use cloak_core::task_grant::GrantCaller;
use cloak_core::vault::WalletKind;
use cloak_core::{
    EncryptedCredentialStore, NormalizedTokenUsage, PrivacyShield, RedactionMap, SpendLedger,
    StreamingUnscrubber, SurplusPaymentGuard, TorSocksResolver, VenicePays,
    is_strict_loopback_endpoint,
};
use cloak_door::providers::{
    map_opengradient_error, parse_incognito_door_request, shared_opengradient_service,
    shared_opengradient_service_existing_tor,
};
use cloak_door::{
    BoxFuture, CloudRouteSettings, CompatTransport, DEFAULT_NEAR_MODEL, DEFAULT_PHALA_MODEL,
    DoorFailure, DoorServer, DoorState, LoopbackUpstreamAdapter, ManagedLlamaConfig,
    ManagedLlamaRuntime, NearRoute, NearSidecarClient, SenderSidecarClient, StreamEvent,
    SurplusClient, UpstreamAdapter, VeniceClient, canonicalize_loopback_to_numeric, compat_stream,
    discover_loopback_servers, fresh_64_hex_identity, locate_llama_server, locate_near_sidecar,
    locate_sender_sidecar,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::catalog::{LocalPickerModel, RouteCatalogDef, curated_catalog, route_by_id};
use super::saved_chat::{self, RunTerminalKind};
use super::{
    AgentRunState, ConversationThread, GuestCheckState, MessageCompletionStatus, OnefoldDelivery,
    ProjectGrant, StagedFileEdit, StagedFileStatus, StagedPatch, TurnReceipt, UsageKind,
    WorkspaceAgentState, WorkspaceMessage, build_unified_diff, build_workspace_approval_binding,
    compute_candidate_digest, restore_unsent_draft, sha256_hex, short_now,
};
use crate::runtime_bridge::RuntimeBridge;
use crate::service::{
    DesktopService, ServiceInner, broadcast_workspace_update, build_policy_snapshot,
    wire_to_profile,
};

/// Level-triggered per-thread cooperative cancellation fence scoped strictly to
/// `(thread_id, run_gen)`. Uses `tokio::sync::watch` so pre-poll signals are NEVER lost.
#[derive(Clone)]
pub(crate) struct ActiveRunCancel {
    thread_gen: u64,
    pub(crate) run_gen: u64,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) stop_ack_gen: Arc<AtomicU64>,
    tx: Arc<watch::Sender<bool>>,
}

impl ActiveRunCancel {
    pub(crate) fn new(thread_gen: u64, run_gen: u64) -> Self {
        let (tx, _rx) = watch::channel(false);
        Self {
            thread_gen,
            run_gen,
            cancelled: Arc::new(AtomicBool::new(false)),
            stop_ack_gen: Arc::new(AtomicU64::new(0)),
            tx: Arc::new(tx),
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn request_stop(&self, stop_ack_gen: u64) {
        if stop_ack_gen != 0 {
            self.stop_ack_gen.store(stop_ack_gen, Ordering::Release);
        }
        self.cancelled.store(true, Ordering::Release);
        let _ = self.tx.send(true);
    }

    pub(crate) async fn wait_cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow_and_update() || self.is_cancelled() {
            return;
        }
        let _ = rx.wait_for(|&c| c).await;
    }
}

/// Real cross-OS free disk space probe (zero hardcoded constants).
pub(crate) fn probe_available_disk_bytes(path: &Path) -> u64 {
    let dir = path
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(Path::new("."));
    probe_disk_os(dir).unwrap_or(0)
}

#[cfg(unix)]
fn probe_disk_os(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let blk = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    Some((stat.f_bavail as u64).saturating_mul(blk))
}

#[cfg(windows)]
fn probe_disk_os(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory_name: *const u16,
            free_bytes_available_to_caller: *mut u64,
            total_number_of_bytes: *mut u64,
            total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

#[cfg(not(any(unix, windows)))]
fn probe_disk_os(_path: &Path) -> Option<u64> {
    None
}

pub(crate) fn map_route_to_door(route_id: &str) -> Option<DoorRoute> {
    if route_id == "external_local" {
        return Some(DoorRoute::Local);
    }
    DoorRoute::ALL
        .into_iter()
        .find(|route| route.as_str() == route_id)
}

/// Resolves a catalog display name, stable model ID, or raw model string to the exact upstream
/// wire model ID WITHOUT corrupting colon-tagged models like `qwen3:8b`, `claude-sonnet-4.5:zdr`,
/// or `:free`.
fn wire_model_id(route_id: &str, selected_model_id: Option<&str>, selected_model: &str) -> String {
    let trimmed_id = selected_model_id.map(str::trim).filter(|s| !s.is_empty());
    let trimmed = selected_model.trim();
    if route_id == "local"
        && let Some(id) = trimmed_id
    {
        return id.to_owned();
    }
    let entry = route_by_id(route_id).models.iter().find(|m| {
        trimmed_id.is_some_and(|id| m.id == id) || m.display_name == trimmed || m.id == trimmed
    });
    let clean = match entry {
        Some(model) => model.id,
        None => trimmed_id
            .unwrap_or(trimmed)
            .trim_end_matches("(Local import)")
            .trim_end_matches("(Local)")
            .trim(),
    };
    let pfx = format!("{route_id}:");
    clean
        .strip_prefix(&pfx)
        .or_else(|| {
            (route_id == "external_local")
                .then(|| clean.strip_prefix("ollama:"))
                .flatten()
        })
        .unwrap_or(clean)
        .to_owned()
}

fn normalize_model_key(raw: &str) -> String {
    raw.trim()
        .trim_end_matches("(Local)")
        .trim_end_matches("(Local import)")
        .trim()
        .to_ascii_lowercase()
}

fn models_match(requested_display: &str, requested_wire: &str, candidate: &str) -> bool {
    let cand = normalize_model_key(candidate);
    if cand.is_empty() {
        return false;
    }
    let disp = normalize_model_key(requested_display);
    let wire = normalize_model_key(requested_wire);
    cand == disp
        || (!wire.is_empty()
            && (cand == wire
                || cand.ends_with(&format!("/{wire}"))
                || cand.ends_with(&format!(":{wire}"))))
}

pub(crate) fn is_gguf_engine(engine: &str) -> bool {
    engine.eq_ignore_ascii_case("llama.cpp") || engine.eq_ignore_ascii_case("gguf")
}

fn is_mlx_engine(engine: &str) -> bool {
    engine.eq_ignore_ascii_case("mlx") || engine.eq_ignore_ascii_case("vmlx")
}

fn host_supports_mlx() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

fn spec_runnable_on_host(spec: &CatalogModelSpec) -> bool {
    !spec.is_external_decision_runtime()
        && (spec.is_gguf
            || is_gguf_engine(&spec.engine)
            || (is_mlx_engine(&spec.engine) && host_supports_mlx()))
}

/// Live local model catalog entry pairing UI-safe `LocalPickerModel` with host weight paths.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedLocalModel {
    pub(crate) picker: LocalPickerModel,
    pub(crate) weights_path: Option<PathBuf>,
    pub(crate) mmproj_path: Option<PathBuf>,
    pub(crate) engram_ssd_streaming: bool,
}

/// Default local model choice returned by `resolve_default_local_model_choice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalModelChoice {
    pub(crate) model_id: Option<String>,
    pub(crate) display_name: String,
}

impl LocalModelChoice {
    pub(crate) fn unselected() -> Self {
        Self {
            model_id: None,
            display_name: String::new(),
        }
    }
}

/// Shared single-source validation & inspection result for an imported local file or directory.
#[derive(Debug, Clone)]
pub(crate) struct ImportedModelInspection {
    pub(crate) installed: bool,
    pub(crate) runnable_on_host: bool,
    pub(crate) engine: &'static str,
    pub(crate) total_bytes: u64,
    pub(crate) weights_path: Option<PathBuf>,
    pub(crate) mmproj_path: Option<PathBuf>,
}

/// Computes stable, collision-free `(manifest_name, display_name)` for an imported model key.
/// Hash-disambiguated keys (`imported:model.gguf#<tag>`) keep their `#<tag>` in both
/// `manifest_name` and `display_name` so distinct imported files can NEVER collide.
pub(crate) fn imported_model_labels(key: &str, path: &Path) -> (String, String) {
    let raw_id = key.strip_prefix("imported:").unwrap_or(key);
    let base_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| raw_id.to_owned());
    if let Some((_, tag)) = raw_id.rsplit_once('#')
        && !tag.is_empty()
    {
        return (
            raw_id.to_owned(),
            format!("{base_name} (#{tag} · Local import)"),
        );
    }
    (base_name.clone(), format!("{base_name} (Local import)"))
}

pub(crate) fn inspect_imported_model(path: &Path) -> ImportedModelInspection {
    let invalid = || ImportedModelInspection {
        installed: false,
        runnable_on_host: false,
        engine: "unknown",
        total_bytes: 0,
        weights_path: None,
        mmproj_path: None,
    };
    let file_name = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let is_weights = |name: &str| {
        name.ends_with(".gguf")
            && !["mmproj", "lora", "draft"]
                .iter()
                .any(|&tag| name.contains(tag))
    };
    let gguf = |weights, mmproj_path, total_bytes| ImportedModelInspection {
        installed: true,
        runnable_on_host: true,
        engine: "llama.cpp",
        total_bytes,
        weights_path: Some(weights),
        mmproj_path,
    };
    if path.is_file() {
        return if is_weights(&file_name(path)) {
            gguf(
                path.to_path_buf(),
                None,
                fs::metadata(path).map_or(0, |m| m.len()),
            )
        } else {
            invalid()
        };
    }
    if !path.is_dir() {
        return invalid();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return invalid();
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    let mut weights = None;
    let mut mmproj = None;
    let mut has_safetensors = false;
    let mut total_bytes = 0u64;
    for p in paths {
        let Ok(meta) = fs::metadata(&p) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        total_bytes = total_bytes.saturating_add(meta.len());
        let name = file_name(&p);
        if is_weights(&name) {
            weights.get_or_insert(p);
        } else if name.ends_with(".gguf") && name.contains("mmproj") {
            mmproj.get_or_insert(p);
        } else if name.ends_with(".safetensors") {
            has_safetensors = true;
        }
    }
    if let Some(weights) = weights {
        gguf(weights, mmproj, total_bytes)
    } else if has_safetensors {
        ImportedModelInspection {
            installed: true,
            runnable_on_host: host_supports_mlx(),
            engine: "mlx",
            total_bytes,
            weights_path: None,
            mmproj_path: None,
        }
    } else {
        invalid()
    }
}

fn running_matches_entry(
    running_id: Option<&str>,
    running_name: Option<&str>,
    model_id: &str,
    manifest_name: &str,
    display_name: &str,
) -> bool {
    let matches_id = |id: &str| {
        id.eq_ignore_ascii_case(model_id)
            || (!manifest_name.is_empty() && id.eq_ignore_ascii_case(manifest_name))
    };
    if let Some(rid) = running_id {
        if matches_id(rid)
            || model_id
                .strip_prefix("imported:")
                .is_some_and(|id| !id.is_empty() && rid.eq_ignore_ascii_case(id))
        {
            return true;
        }
        // When both sides carry distinct stable IDs, NEVER cross-match via display_name.
        if !model_id.is_empty() {
            return false;
        }
    }
    running_name.is_some_and(|name| name.eq_ignore_ascii_case(display_name) || matches_id(name))
}

/// Builds the single authoritative live local model list from:
/// 1. Cached `cloak_core::models::load_curated_catalog(None)`
/// 2. `cloak_core::models::scan_all_installed_models(&models_dir, None)` across
///    `workspace_root/models` and optional `readonly_host_dir/models` (strictly read-only)
/// 3. `imported_local_models`
/// 4. Live `ManagedLlamaRuntime::status()`
pub(crate) fn collect_live_local_models(
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
    managed_llama: &ManagedLlamaRuntime,
    imported_local_models: &BTreeMap<String, PathBuf>,
) -> Vec<ResolvedLocalModel> {
    let st = managed_llama.status();
    let running_id = st
        .running
        .then(|| st.model_id.as_deref().unwrap_or("").trim())
        .filter(|s| !s.is_empty());
    let running_name = st
        .running
        .then(|| st.model_name.as_deref().unwrap_or("").trim())
        .filter(|s| !s.is_empty());

    let mut entries: Vec<ResolvedLocalModel> = Vec::new();
    let mut key_to_idx: BTreeMap<String, usize> = BTreeMap::new();

    let catalog_entry = |spec: &CatalogModelSpec| ResolvedLocalModel {
        picker: LocalPickerModel {
            model_id: spec.id.clone(),
            manifest_name: spec.manifest_name.clone(),
            display_name: spec.display_name.clone(),
            engine: spec.engine.clone(),
            total_bytes: spec.total_bytes,
            context_tokens: spec.context_tokens,
            installed: false,
            runnable_on_host: spec_runnable_on_host(spec),
            running: running_matches_entry(
                running_id,
                running_name,
                &spec.id,
                &spec.manifest_name,
                &spec.display_name,
            ),
            imported: false,
        },
        weights_path: None,
        mmproj_path: None,
        engram_ssd_streaming: spec.requires_engram_ssd_streaming(),
    };
    let add_spec = |spec: &CatalogModelSpec,
                    entries: &mut Vec<ResolvedLocalModel>,
                    key_to_idx: &mut BTreeMap<String, usize>| {
        let idx = entries.len();
        key_to_idx.insert(spec.id.clone(), idx);
        key_to_idx.insert(spec.manifest_name.clone(), idx);
        entries.push(catalog_entry(spec));
        idx
    };
    for spec in curated_catalog() {
        add_spec(spec, &mut entries, &mut key_to_idx);
    }

    let ro_dedup = readonly_host_dir.filter(|ro| *ro != workspace_root);
    for dir in [Some(workspace_root), ro_dedup].into_iter().flatten() {
        let mdir = dir.join("models");
        if !mdir.is_dir() {
            continue;
        }
        let Ok(scanned) = scan_all_installed_models(&mdir, None) else {
            continue;
        };
        for item in scanned.into_iter().filter(|item| item.installed) {
            let idx = key_to_idx
                .get(&item.spec.id)
                .or_else(|| key_to_idx.get(&item.spec.manifest_name))
                .copied()
                .unwrap_or_else(|| add_spec(&item.spec, &mut entries, &mut key_to_idx));
            let entry = &mut entries[idx];
            if !entry.picker.installed {
                entry.picker.installed = true;
                entry.weights_path = item.weights_path;
                entry.mmproj_path = item.mmproj_path;
            }
        }
    }

    for (key, path) in imported_local_models {
        if key_to_idx.contains_key(key) {
            continue;
        }
        let insp = inspect_imported_model(path);
        if !insp.installed {
            continue;
        }
        let (manifest_name, display_name) = imported_model_labels(key, path);
        let running =
            running_matches_entry(running_id, running_name, key, &manifest_name, &display_name);
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: key.clone(),
                manifest_name,
                display_name,
                engine: insp.engine.to_owned(),
                total_bytes: insp.total_bytes,
                context_tokens: 0,
                installed: true,
                runnable_on_host: insp.runnable_on_host,
                running,
                imported: true,
            },
            weights_path: insp.weights_path,
            mmproj_path: insp.mmproj_path,
            engram_ssd_streaming: false,
        });
    }

    // If `managed_llama` is running a model not present in catalog/imports, expose it honestly.
    if st.running
        && !entries.iter().any(|e| e.picker.running)
        && let Some(rid) = running_id.or(running_name)
    {
        let rname = running_name.unwrap_or(rid);
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: rid.to_owned(),
                manifest_name: rid.to_owned(),
                display_name: rname.to_owned(),
                engine: "llama.cpp".into(),
                total_bytes: 0,
                context_tokens: 0,
                installed: true,
                runnable_on_host: true,
                running: true,
                imported: false,
            },
            weights_path: None,
            mmproj_path: None,
            engram_ssd_streaming: false,
        });
    }

    // Stable rank sort: Running -> Installed curated runnable -> Imported runnable ->
    // Installed non-host -> Downloadable host-runnable -> Downloadable external-runtime.
    entries.sort_by_key(|e| {
        let p = &e.picker;
        match (p.running, p.installed, p.runnable_on_host, p.imported) {
            (true, ..) => 0,
            (_, true, true, false) => 1,
            (_, true, true, true) => 2,
            (_, true, false, _) => 3,
            (_, false, true, _) => 4,
            _ => 5,
        }
    });
    entries
}

/// Resolves the default local model for new Local threads and isolated Work handoffs:
/// 1. Already running built-in local model (`running == true`).
/// 2. Genuinely runnable installed local model (preferring curated GGUF, then imported GGUF,
///    then any other host-runnable installed model).
/// 3. Honest unselected state (`None` / `""`) when zero runnable local models are installed.
pub(crate) fn resolve_default_local_model_choice(models: &[LocalPickerModel]) -> LocalModelChoice {
    models
        .iter()
        .filter(|m| m.running || (m.installed && m.runnable_on_host))
        .min_by_key(|m| {
            if m.running {
                0
            } else if is_gguf_engine(&m.engine) {
                if m.imported { 2 } else { 1 }
            } else {
                3
            }
        })
        .map_or_else(LocalModelChoice::unselected, |m| LocalModelChoice {
            model_id: Some(m.model_id.clone()),
            display_name: m.display_name.clone(),
        })
}

/// Exact-first model matcher preferring stable `model_id` and `manifest_name` aliases before
/// falling back to normalized display-string matching for legacy threads without `model_id`.
pub(crate) fn local_model_matches(
    requested_id: Option<&str>,
    requested_display: &str,
    requested_wire: &str,
    candidate_id: &str,
    candidate_manifest: &str,
    candidate_display: &str,
) -> bool {
    if let Some(req_id) = requested_id.map(str::trim).filter(|s| !s.is_empty()) {
        if req_id.starts_with("imported:") && candidate_id.starts_with("imported:") {
            return req_id.eq_ignore_ascii_case(candidate_id);
        }
        let matches_id = |id: &str| {
            id.eq_ignore_ascii_case(candidate_id)
                || (!candidate_manifest.is_empty() && id.eq_ignore_ascii_case(candidate_manifest))
        };
        if matches_id(req_id)
            || req_id
                .strip_prefix("imported:")
                .is_some_and(|id| !id.is_empty() && matches_id(id))
            || candidate_id
                .strip_prefix("imported:")
                .is_some_and(|id| req_id.eq_ignore_ascii_case(id))
        {
            return true;
        }
        // When both sides carry distinct stable IDs, never let fuzzy display matching cross-match.
        if !candidate_id.is_empty() {
            return false;
        }
    }
    [candidate_id, candidate_manifest, candidate_display]
        .into_iter()
        .any(|candidate| models_match(requested_display, requested_wire, candidate))
}

fn external_loopback_url(workspace_root: &Path, cfg: CloakConfig) -> Option<String> {
    load_approved_local_engine_url(workspace_root).or_else(|| {
        cfg.local_server_url
            .or_else(|| std::env::var("CLOAK_LOCAL_SERVER_URL").ok())
            .and_then(|url| normalize_strict_loopback_origin(&url))
    })
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApprovedLocalEnginePref {
    #[serde(default)]
    approved_server_url: Option<String>,
    #[serde(default)]
    routing_enabled: bool,
}

/// Normalizes a plain-HTTP loopback server origin (`http://127.0.0.1:<port>`,
/// `http://localhost:<port>`, or `http://[::1]:<port>`), stripping trailing `/` and an optional
/// single trailing `/v1` suffix while rejecting any other path, credentials, query, or fragment.
/// Returns a concise host:port label when `CLOAK_LOCAL_SERVER_URL` points to a valid loopback origin.
pub fn configured_env_local_server_label() -> Option<String> {
    let origin = std::env::var("CLOAK_LOCAL_SERVER_URL")
        .ok()
        .and_then(|u| normalize_strict_loopback_origin(&u))?;
    let host = origin.strip_prefix("http://").unwrap_or(&origin);
    Some(format!("Local server ({host})"))
}

pub(super) fn normalize_strict_loopback_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().any(char::is_control) || trimmed.contains('\\') {
        return None;
    }
    let stripped = trimmed.trim_end_matches('/');
    let normalized = match stripped.strip_suffix("/v1") {
        Some(base) if !base.ends_with('/') => base,
        Some(_) => return None,
        None => stripped,
    };
    let raw_authority = normalized
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &normalized[7..])?;
    if raw_authority.is_empty() || raw_authority.contains(['/', '?', '#', '@']) {
        return None;
    }
    let canon = canonicalize_loopback_to_numeric(normalized)?;
    if !is_strict_loopback_endpoint(&canon) {
        return None;
    }
    let after_scheme = canon.strip_prefix("http://")?;
    if after_scheme.contains('/') {
        return None;
    }
    let (_, port_str) = after_scheme.rsplit_once(':')?;
    port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .map(|_| canon)
}

fn load_approved_local_engine_url(data_dir: &Path) -> Option<String> {
    let path = data_dir.join("local-engines.json");
    if reject_symlink_path(&path).is_err() {
        return None;
    }
    let bytes =
        read_bounded_regular_file_if_present(&path, 64 * 1024, "local-engines.json").ok()??;
    let pref: ApprovedLocalEnginePref = serde_json::from_slice(&bytes).ok()?;
    if !pref.routing_enabled {
        return None;
    }
    normalize_strict_loopback_origin(&pref.approved_server_url?)
}

const SURPLUS_GUARD_SIDECAR: &str = "surplus-payment-guard.json";
const SURPLUS_PAYMENT_UNCERTAIN: &str = concat!(
    "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base ",
    "USDC balance in Cloud & Credits and clear the alert before sending again. ",
    "Your draft was preserved."
);

fn read_surplus_payment_guard(data_dir: &Path) -> Option<SurplusPaymentGuard> {
    let sidecar = data_dir.join(SURPLUS_GUARD_SIDECAR);
    if let Ok(Some(bytes)) =
        read_bounded_regular_file_if_present(&sidecar, 64 * 1024, SURPLUS_GUARD_SIDECAR)
        && let Ok(g) = serde_json::from_slice::<SurplusPaymentGuard>(&bytes)
    {
        return Some(g);
    }
    let cfg_path = data_dir.join("config.json");
    if let Ok(Some(bytes)) =
        read_bounded_regular_file_if_present(&cfg_path, 2 * 1024 * 1024, "config.json")
        && let Ok(cfg) = serde_json::from_slice::<CloakConfig>(&bytes)
    {
        return cfg.surplus_uncertain_payment;
    }
    None
}

fn persist_surplus_payment_guard(
    data_dir: &Path,
    guard: Option<SurplusPaymentGuard>,
    expected_clear: Option<&SurplusPaymentGuard>,
) -> Result<(), String> {
    let cfg_path = data_dir.join("config.json");
    let sidecar = data_dir.join(SURPLUS_GUARD_SIDECAR);
    let lock_target = if cfg_path.exists() {
        &cfg_path
    } else {
        &sidecar
    };
    with_file_lock::<(), std::io::Error>(lock_target, || {
        if cfg_path.exists() {
            let Some(bytes) =
                read_bounded_regular_file_if_present(&cfg_path, 2 * 1024 * 1024, "config.json")
                    .map_err(|e| std::io::Error::other(e.to_string()))?
            else {
                return Err(std::io::Error::other("config.json vanished under lock"));
            };
            let mut cfg = serde_json::from_slice::<CloakConfig>(&bytes)
                .map_err(|e| std::io::Error::other(format!("parse config.json: {e}")))?;
            if guard.is_none()
                && let Some(exp) = expected_clear
                && cfg.surplus_uncertain_payment.as_ref() != Some(exp)
            {
                return Ok(());
            }
            cfg.surplus_uncertain_payment = guard.clone();
            let out = serde_json::to_vec_pretty(&cfg)
                .map_err(|e| std::io::Error::other(format!("encode config.json: {e}")))?;
            write_owner_only_atomically(&cfg_path, &out)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            if guard.is_none() {
                let _ = fs::remove_file(&sidecar);
            }
            return Ok(());
        }
        match guard {
            Some(g) => {
                let out = serde_json::to_vec_pretty(&g)
                    .map_err(|e| std::io::Error::other(format!("encode guard: {e}")))?;
                write_owner_only_atomically(&sidecar, &out)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            None => {
                if let Some(exp) = expected_clear
                    && let Ok(Some(bytes)) = read_bounded_regular_file_if_present(
                        &sidecar,
                        64 * 1024,
                        SURPLUS_GUARD_SIDECAR,
                    )
                    && serde_json::from_slice::<SurplusPaymentGuard>(&bytes)
                        .ok()
                        .as_ref()
                        != Some(exp)
                {
                    return Ok(());
                }
                let _ = fs::remove_file(&sidecar);
            }
        }
        Ok(())
    })
    .map_err(|e| format!("Could not persist Surplus payment guard: {e}"))
}

fn with_readonly_credential_stores<T>(
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
    mut f: impl FnMut(&EncryptedCredentialStore) -> Option<T>,
) -> Result<Option<(T, bool)>, String> {
    let mut dirs: Vec<(&Path, bool)> = vec![(workspace_root, false)];
    if let Some(ro) = readonly_host_dir
        && ro != workspace_root
    {
        dirs.push((ro, true));
    }
    let mut primary_err: Option<String> = None;
    for (dir, is_ro) in dirs {
        let cred_path = dir.join("credentials.enc");
        let opened = match EncryptedCredentialStore::read_sealed_if_present(&cred_path) {
            // Legacy keyfile migration must never write to an external read-only directory.
            Ok(Some(bytes)) if is_ro && bytes.starts_with(b"CLKSEC01") => continue,
            Ok(Some(bytes)) => {
                EncryptedCredentialStore::open_from_bytes(&cred_path, SecretStore::new(dir), &bytes)
                    .map_err(|e| e.to_string())
            }
            Ok(None) => continue,
            Err(e) => Err(cloak_core::diagnostics::redact_diagnostic_text(
                &e.to_string(),
            )),
        };
        let store = match opened {
            Ok(s) => s,
            Err(e) => {
                if !is_ro {
                    primary_err = Some(format!(
                        concat!(
                            "Could not read Cloak credentials vault ({}). ",
                            "Check your vault unlock or credentials.enc — your draft was preserved."
                        ),
                        e
                    ));
                }
                continue;
            }
        };
        if store.is_locked() {
            if !is_ro {
                primary_err = Some(
                    concat!(
                        "Cloak credentials vault is locked. Unlock Cloak first before sending ",
                        "— your draft was preserved."
                    )
                    .into(),
                );
            }
            continue;
        }
        if let Some(found) = f(&store) {
            return Ok(Some((found, is_ro)));
        }
    }
    if let Some(err) = primary_err {
        return Err(err);
    }
    Ok(None)
}

/// Reads an optional provider API key without ever mutating an external `readonly_host_dir`.
/// Returns `(key, sourced_from_readonly_host_dir)`.
fn load_provider_api_key_readonly(
    route_id: &str,
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
) -> Result<Option<(String, bool)>, String> {
    with_readonly_credential_stores(workspace_root, readonly_host_dir, |store| {
        let key = match route_id {
            "venice" => store.venice_api_key(),
            "near" => store.near_api_key(),
            "surplus" => store.surplus_api_key(),
            other => store.provider_api_key(other),
        };
        key.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

/// Reads an optional self-custodial provider wallet without mutating an external RO dir.
fn load_provider_wallet_readonly(
    kind: WalletKind,
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
) -> Result<Option<(String, WalletSigningKey)>, String> {
    Ok(
        with_readonly_credential_stores(workspace_root, readonly_host_dir, |store| {
            let addr = store.wallet_address_for_kind(kind)?.trim().to_owned();
            if addr.is_empty() {
                return None;
            }
            let key = store.wallet_signing_key_for_kind(kind)?;
            Some((addr, key))
        })?
        .map(|(v, _)| v),
    )
}

fn blocked_by_posture(name: &str) -> String {
    format!("{name} is blocked under the current privacy posture. Your draft was preserved.")
}

fn check_profile_allows_provider(
    provider: &ProviderDefinition,
    profile: SecurityProfile,
    offline: bool,
) -> Result<(), String> {
    if offline {
        return Err(format!(
            "{} is paused while Offline Session is active. Your draft was preserved.",
            provider.display_name
        ));
    }
    let allowed = match (profile, provider.required_profile) {
        (SecurityProfile::LocalOnly, SecurityProfile::LocalOnly) => true,
        (SecurityProfile::LocalOnly, _) => false,
        (SecurityProfile::AnonCloud, SecurityProfile::PrivateCloud) => false,
        _ => true,
    };
    if !allowed {
        return Err(blocked_by_posture(&provider.display_name));
    }
    if !provider
        .supported_platforms
        .supports(PlatformKind::current())
    {
        return Err(format!(
            "{} is not supported on this platform. Choose another route in Cloud & Credits — your draft was preserved.",
            provider.display_name
        ));
    }
    Ok(())
}

/// Blackthorn's Tor preference applies only to remote policy checks.
fn route_wants_tor(
    door_route: DoorRoute,
    provider: &ProviderDefinition,
    def: &RouteCatalogDef,
    profile: SecurityProfile,
    settings: &CloudRouteSettings,
) -> bool {
    if provider.tor_support == TorSupportPolicy::BlockedByProvider
        || def.blocks_tor()
        || matches!(door_route, DoorRoute::Antseed | DoorRoute::Blackthorn)
    {
        return false;
    }
    if provider.tor_support == TorSupportPolicy::Required
        || def.requires_tor
        || profile == SecurityProfile::AnonCloud
    {
        return true;
    }
    match door_route {
        DoorRoute::PrimeInference => settings.prime_tor,
        DoorRoute::Pearl => settings.pearl_tor,
        DoorRoute::Gray => settings.gray_via_tor,
        DoorRoute::OrbioGateway | DoorRoute::OrbioIncognito => settings.orbio_tor,
        DoorRoute::Near => settings.near_tor,
        _ => settings.token_tor,
    }
}

fn tor_unavailable_error(
    provider_name: &str,
    tor_required_by_provider: bool,
    tor_available: bool,
) -> String {
    let reason = if !tor_available {
        "managed Tor is not running"
    } else {
        "no live managed Tor SOCKS5 endpoint is active"
    };
    if tor_required_by_provider {
        format!(
            concat!(
                "{} always requires Tor routing, but {}. ",
                "Start managed Tor in Settings — nothing was sent and your draft was preserved."
            ),
            provider_name, reason
        )
    } else {
        format!(
            concat!(
                "{} requires Tor routing under your current privacy settings, ",
                "but {}. Start managed Tor or turn off Tor for {} in Settings ",
                "— nothing was sent and your draft was preserved."
            ),
            provider_name, reason, provider_name
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AutoStartGguf {
    pub(crate) sleep_idle: Option<Duration>,
    pub(crate) model_id: String,
    pub(crate) display_name: String,
    pub(crate) weights_path: PathBuf,
    pub(crate) mmproj_path: Option<PathBuf>,
    pub(crate) context_tokens: u32,
    pub(crate) engram_ssd_streaming: bool,
}

pub(crate) enum LocalEndpointPlan {
    Running {
        url: String,
        observed_model: String,
    },
    AutoStart(AutoStartGguf),
    #[cfg(any(debug_assertions, test))]
    EnvLoopback {
        url: String,
        model_id: String,
    },
    ApprovedExternal {
        url: String,
        model_id: String,
    },
}

impl LocalEndpointPlan {
    fn into_dispatch(
        self,
        wire_model: String,
    ) -> (Option<String>, Option<AutoStartGguf>, String, bool) {
        match self {
            Self::Running {
                url,
                observed_model,
            } => (Some(url), None, observed_model, false),
            #[cfg(any(debug_assertions, test))]
            Self::EnvLoopback { url, model_id } => (Some(url), None, model_id, true),
            Self::ApprovedExternal { url, model_id } => (Some(url), None, model_id, true),
            Self::AutoStart(auto) => (None, Some(auto), wire_model, false),
        }
    }
}

pub(crate) fn resolve_builtin_local_endpoint(
    selected_model_id: Option<&str>,
    selected_model: &str,
    wire_model: &str,
    approved_external_dir: Option<&Path>,
    sleep_idle: Option<Duration>,
    live_models: &[ResolvedLocalModel],
    managed_llama: &ManagedLlamaRuntime,
) -> Result<LocalEndpointPlan, String> {
    let req_id_clean = selected_model_id.map(str::trim).filter(|s| !s.is_empty());
    let req_disp_clean = selected_model.trim();
    let req_label = if !req_disp_clean.is_empty() {
        req_disp_clean
    } else {
        req_id_clean.unwrap_or("")
    };

    let external_model = || {
        if wire_model.trim().is_empty() {
            req_id_clean.unwrap_or("local").to_owned()
        } else {
            wire_model.to_owned()
        }
    };
    #[cfg(any(debug_assertions, test))]
    if approved_external_dir.is_some()
        && !managed_llama.status().running
        && let Some(env_url) = std::env::var("CLOAK_LOCAL_SERVER_URL")
            .ok()
            .and_then(|u| normalize_strict_loopback_origin(&u))
    {
        return Ok(LocalEndpointPlan::EnvLoopback {
            url: env_url,
            model_id: external_model(),
        });
    }

    if let Some(url) = approved_external_dir.and_then(load_approved_local_engine_url) {
        return Ok(LocalEndpointPlan::ApprovedExternal {
            url,
            model_id: external_model(),
        });
    }

    if req_id_clean.is_none() && req_disp_clean.is_empty() {
        return Err(concat!(
            "No local model is installed or selected yet. ",
            "Download a curated model in Local Models or import a local GGUF file ",
            "— your draft was preserved."
        )
        .into());
    }

    let matches_model = |id: &str, manifest: &str, display: &str| {
        local_model_matches(
            req_id_clean,
            req_disp_clean,
            wire_model,
            id,
            manifest,
            display,
        )
    };
    let matches_picker = |entry: &ResolvedLocalModel| {
        let p = &entry.picker;
        matches_model(&p.model_id, &p.manifest_name, &p.display_name)
    };
    let st = managed_llama.status();
    if st.running
        && let Some(url) = st.base_url
    {
        let running_id = st.model_id.as_deref().unwrap_or("");
        let running_name = st.model_name.as_deref().unwrap_or(running_id);
        let running_entry = live_models.iter().find(|e| e.picker.running);
        let matches = running_entry.is_some_and(matches_picker)
            || matches_model(running_id, running_id, running_name);
        let display_name = (!running_name.is_empty()).then_some(running_name);
        if !matches {
            let shown_running = display_name.unwrap_or("another local model");
            return Err(format!(
                concat!(
                    "Built-in local engine is running '{}', not '{}'. ",
                    "Switch models in Local Models or select '{}' — your draft was preserved."
                ),
                shown_running, req_label, shown_running
            ));
        }
        return Ok(LocalEndpointPlan::Running {
            url,
            observed_model: display_name.unwrap_or(wire_model).to_owned(),
        });
    }

    if let Some(entry) = live_models.iter().find(|e| matches_picker(e))
        && entry.picker.installed
    {
        if let Some(weights) = entry.weights_path.clone()
            && weights.is_file()
        {
            if locate_llama_server().is_some() {
                return Ok(LocalEndpointPlan::AutoStart(AutoStartGguf {
                    model_id: entry.picker.model_id.clone(),
                    display_name: entry.picker.display_name.clone(),
                    weights_path: weights,
                    mmproj_path: entry.mmproj_path.clone(),
                    context_tokens: entry.picker.context_tokens,
                    engram_ssd_streaming: entry.engram_ssd_streaming,
                    sleep_idle,
                }));
            }
            return Err(format!(
                concat!(
                    "Local model '{}' is installed, but the built-in llama-server runtime ",
                    "is not installed on this device yet. Install the Local AI runtime in ",
                    "Local Models or use External Local Server — your draft was preserved."
                ),
                entry.picker.display_name
            ));
        }
        return Err(format!(
            concat!(
                "Local model '{}' uses '{}' and cannot auto-start in built-in llama-server. ",
                "Start its loopback server and select External Local Server — your draft was preserved."
            ),
            entry.picker.display_name, entry.picker.engine
        ));
    }

    let avail: Vec<&str> = live_models
        .iter()
        .filter(|e| e.picker.installed && e.picker.runnable_on_host)
        .map(|e| e.picker.display_name.as_str())
        .collect();
    if !avail.is_empty() {
        return Err(format!(
            concat!(
                "Requested local model '{}' is not installed (installed: {}). ",
                "Select an installed model or install it in Local Models — your draft was preserved."
            ),
            req_label,
            avail.join(", ")
        ));
    }
    Err(concat!(
        "No built-in local model is installed on this computer yet. ",
        "Download a curated model in Local Models or import a local GGUF file ",
        "— your draft was preserved."
    )
    .into())
}

fn format_user_prompt_with_attachments(
    prompt: &str,
    attachments: &[super::ChatAttachment],
) -> String {
    if attachments.is_empty() {
        return prompt.to_owned();
    }
    let mut prefix = String::new();
    for att in attachments {
        let text = att
            .text_content
            .as_deref()
            .unwrap_or("[No extracted text — pixel content not supplied to text-only model.]");
        prefix.push_str(&format!(
            "Attached file: {} ({} bytes)\n{text}\n\n",
            att.filename, att.byte_len
        ));
    }
    prefix.push_str(prompt);
    prefix
}

fn build_openai_messages(
    included_prefs: &[String],
    thread: &ConversationThread,
    prompt: &str,
    attachments: &[super::ChatAttachment],
) -> Vec<Value> {
    let start = thread.context_window_start_msg_id;
    let compacted_summary = start.and(thread.compacted_summary.as_deref());
    let mut history = thread
        .messages
        .iter()
        .filter(|m| {
            !m.streaming && start.is_none_or(|id| m.id >= id) && !m.content.trim().is_empty()
        })
        .peekable();
    let mut msgs = Vec::new();
    let mut sys_blocks: Vec<String> = Vec::new();
    if !included_prefs.is_empty() {
        sys_blocks.push(format!(
            "Follow these user preferences when answering:\n- {}",
            included_prefs.join("\n- ")
        ));
    }
    if let Some(summary) = compacted_summary.map(str::trim).filter(|s| !s.is_empty()) {
        sys_blocks.push(format!("Earlier conversation context summary:\n{summary}"));
    }
    if !sys_blocks.is_empty() {
        msgs.push(json!({ "role": "system", "content": sys_blocks.join("\n\n") }));
    }
    // Stop before the first token leaves an unanswered question in the transcript.
    // Don't send it again as another request alongside the new one.
    while let Some(m) = history.next() {
        if m.role != "user"
            || history
                .peek()
                .is_some_and(|reply| reply.role == "assistant")
        {
            msgs.push(json!({ "role": m.role, "content": m.content }));
        }
    }
    msgs.push(json!({
        "role": "user",
        "content": format_user_prompt_with_attachments(prompt, attachments)
    }));
    msgs
}

pub(crate) struct AskPrepareInput<'a> {
    pub route_id: &'a str,
    pub selected_model_id: Option<&'a str>,
    pub selected_model: &'a str,
    pub prompt: &'a str,
    pub attachments: &'a [super::ChatAttachment],
    pub thread: &'a ConversationThread,
    pub included_prefs: &'a [String],
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub workspace_root: &'a Path,
    pub readonly_host_dir: Option<&'a Path>,
    pub managed_llama: &'a ManagedLlamaRuntime,
    pub live_local_models: &'a [ResolvedLocalModel],
}

pub(crate) struct ProtectedCloudPayload {
    masked_body: Vec<u8>,
    redaction_map: RedactionMap,
    masked_count: usize,
    model_id: String,
    settings: CloudRouteSettings,
}

pub(crate) enum CloudCompatAuth {
    None,
    ApiKey(String),
    OrbioOAuth {
        profile: SecurityProfile,
        fallback_api_key: Option<String>,
    },
}

pub(crate) enum VeniceAskAuth {
    Key(String),
    Wallet {
        address: String,
        key: WalletSigningKey,
    },
}

pub(crate) enum PreparedAskDispatch {
    LocalLoopback {
        base_url: Option<String>,
        auto_start_model: Option<AutoStartGguf>,
        external_discover: bool,
        model_id: String,
        requested_display: String,
        messages: Vec<Value>,
        is_external: bool,
    },
    CloudCompat {
        door_route: DoorRoute,
        auth: CloudCompatAuth,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudVenice {
        auth: VeniceAskAuth,
        sender_bin: PathBuf,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudNear {
        api_key: String,
        sidecar_path: PathBuf,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudPhala {
        api_key: String,
        sidecar_path: PathBuf,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudSurplus {
        api_key: Option<String>,
        wallet: Option<(String, WalletSigningKey)>,
        sender_bin: PathBuf,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudOrbioIncognito {
        profile: SecurityProfile,
        provider: OrbioServingProvider,
        model: String,
        prompt: String,
        max_tokens: Option<u32>,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudOpenGradientPrivate {
        profile: SecurityProfile,
        fallback_api_key: Option<(String, bool)>,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
    CloudOpenGradientVerified {
        profile: SecurityProfile,
        wallet_address: String,
        wallet_key: WalletSigningKey,
        tor_proxy: Option<String>,
        cloud: Box<ProtectedCloudPayload>,
    },
}

pub(crate) fn prepare_ask_dispatch(
    input: AskPrepareInput<'_>,
) -> Result<PreparedAskDispatch, String> {
    let cfg = load_readonly_config(input.workspace_root, input.readonly_host_dir);
    let raw_route = input.route_id.trim();

    let local_dispatch =
        |base_url: Option<String>, auto_start_model, model_id, is_external: bool| {
            PreparedAskDispatch::LocalLoopback {
                external_discover: is_external && base_url.is_none(),
                base_url,
                auto_start_model,
                model_id,
                requested_display: input.selected_model.to_owned(),
                messages: build_openai_messages(
                    input.included_prefs,
                    input.thread,
                    input.prompt,
                    input.attachments,
                ),
                is_external,
            }
        };
    let check_local = |id: &str| {
        let def = route_by_id(id);
        if def.is_allowed(input.profile, input.offline) {
            Ok(())
        } else {
            Err(blocked_by_posture(def.display_name))
        }
    };
    if raw_route.eq_ignore_ascii_case("external_local") {
        check_local("external_local")?;
        let model_id = wire_model_id(
            "external_local",
            input.selected_model_id,
            input.selected_model,
        );
        return Ok(local_dispatch(
            external_loopback_url(input.workspace_root, cfg),
            None,
            model_id,
            true,
        ));
    }

    let Some(provider_def) = ProviderRegistry::bundled().get(raw_route) else {
        return Err(format!(
            concat!(
                "Provider '{}' is not registered in this Cloak build's bundled provider registry. ",
                "Choose a configured route in Cloud & Credits — nothing was sent and your draft was preserved."
            ),
            raw_route
        ));
    };
    let canonical_id = provider_def.id.as_str();
    let mut model_id = wire_model_id(canonical_id, input.selected_model_id, input.selected_model);

    if canonical_id == "local" {
        check_local("local")?;
        let allow_external = route_by_id("external_local").is_allowed(input.profile, input.offline);
        let plan = resolve_builtin_local_endpoint(
            input.selected_model_id,
            input.selected_model,
            &model_id,
            allow_external.then_some(input.workspace_root),
            cfg.free_memory.after(),
            input.live_local_models,
            input.managed_llama,
        )?;
        let (base_url, auto_start_model, resolved_model, is_external) =
            plan.into_dispatch(model_id);
        return Ok(local_dispatch(
            base_url,
            auto_start_model,
            resolved_model,
            is_external,
        ));
    }

    let Some(door_route) = provider_def
        .door_route
        .or_else(|| map_route_to_door(canonical_id))
    else {
        return Err(format!(
            "Cloud route '{}' is not wired in this runtime. Your draft was preserved.",
            provider_def.display_name
        ));
    };
    if !input.attachments.is_empty() {
        return Err(
            "File attachments stay local-only and are not sent to cloud routes. Your draft was preserved."
                .into(),
        );
    }
    let def = route_by_id(canonical_id);
    check_profile_allows_provider(provider_def, input.profile, input.offline)?;

    let mut settings = CloudRouteSettings::from_config(&cfg);
    settings.security_profile = input.profile;
    let wants_tor = route_wants_tor(door_route, provider_def, def, input.profile, &settings);
    let tor_required = provider_def.tor_support == TorSupportPolicy::Required;
    let tor_proxy = if wants_tor {
        let Some(proxy) = crate::domains::door_gateway::discover_live_tor_proxy(
            input.workspace_root,
            input.readonly_host_dir,
            input.tor_available,
        ) else {
            return Err(tor_unavailable_error(
                &provider_def.display_name,
                tor_required,
                input.tor_available,
            ));
        };
        Some(proxy)
    } else {
        None
    };

    if door_route == DoorRoute::Chutes && settings.chutes_e2ee_enabled {
        return Err(concat!(
            "Chutes Attested E2EE requires an attested session; Cloak refuses to silently ",
            "downgrade to standard HTTPS. Turn off Chutes E2EE in Settings or pick another route ",
            "— your draft was preserved."
        )
        .into());
    }
    if door_route == DoorRoute::Pearl
        && settings.pearl_residency == PearlResidency::EnterpriseCustom
    {
        let valid = settings
            .pearl_custom_base_url
            .as_deref()
            .is_some_and(|u| validate_custom_base_url(u).is_ok());
        if !valid {
            return Err(concat!(
                "Pearl Enterprise Custom residency requires a valid HTTPS base URL ",
                "in Cloud & Credits before sending. Your draft was preserved."
            )
            .into());
        }
    }

    if door_route == DoorRoute::Near && (model_id.trim().is_empty() || model_id == "cloak-local") {
        model_id = DEFAULT_NEAR_MODEL.to_owned();
    } else if door_route == DoorRoute::Phala
        && (model_id.trim().is_empty() || model_id == "cloak-local")
    {
        model_id = DEFAULT_PHALA_MODEL.to_owned();
    }

    let stream_flag = !matches!(
        door_route,
        DoorRoute::OrbioIncognito | DoorRoute::OpenGradientVerified
    );
    let mut payload_val = json!({
        "model": model_id,
        "messages": build_openai_messages(
            &[],
            input.thread,
            input.prompt,
            &[],
        ),
        "stream": stream_flag,
    });
    if door_route == DoorRoute::Venice
        && let Some(obj) = payload_val.as_object_mut()
    {
        obj.insert(
            "venice_parameters".into(),
            json!({
                "include_venice_system_prompt": false,
                "enable_web_search": "off",
            }),
        );
    }
    let raw_body =
        serde_json::to_vec(&payload_val).map_err(|e| format!("Could not encode request: {e}"))?;
    let shield_policy = cfg.privacy_shield_policy();
    let mut redaction_map = RedactionMap::new();
    let protected = PrivacyShield::protect_request_json_with_neural(
        &raw_body,
        &mut redaction_map,
        &shield_policy,
        None,
    )
    .map_err(|e| format!("{e} Your draft was preserved."))?;
    let cloud = Box::new(ProtectedCloudPayload {
        masked_body: protected.data,
        redaction_map,
        masked_count: protected.masked_count,
        model_id,
        settings,
    });
    let lookup_key = |id: &str| {
        load_provider_api_key_readonly(id, input.workspace_root, input.readonly_host_dir)
    };
    let api_key = |id: &str| lookup_key(id).map(|key| key.map(|(value, _)| value));
    let lookup_wallet =
        |kind| load_provider_wallet_readonly(kind, input.workspace_root, input.readonly_host_dir);
    let require_key = |id: &str, name: &str| -> Result<String, String> {
        api_key(id)?
            .ok_or_else(|| {
                format!(
                    "Add your {name} API key in Cloud & Credits before sending. Your draft was preserved."
                )
            })
    };
    let ro_has_orbio_oauth = input
        .readonly_host_dir
        .filter(|ro| *ro != input.workspace_root)
        .is_some_and(|ro| ro.join("orbio-oauth.sealed").is_file());

    if matches!(
        door_route,
        DoorRoute::PrimeInference
            | DoorRoute::OpenRouter
            | DoorRoute::Engy
            | DoorRoute::DeepInfra
            | DoorRoute::AkashMl
            | DoorRoute::Malibu
            | DoorRoute::Antseed
            | DoorRoute::Chutes
            | DoorRoute::OrbioGateway
            | DoorRoute::Pearl
            | DoorRoute::Blackthorn
            | DoorRoute::Gray
    ) {
        let auth = if provider_def.auth_type == ProviderAuthType::None {
            CloudCompatAuth::None
        } else if door_route == DoorRoute::Blackthorn {
            cloak_core::validate_blackthorn_port(cloud.settings.blackthorn_port)
                .map_err(|e| format!("{e} Your draft was preserved."))?;
            api_key(canonical_id)?.map_or(CloudCompatAuth::None, CloudCompatAuth::ApiKey)
        } else if door_route == DoorRoute::OrbioGateway {
            const CONNECT_ORBIO: &str = concat!(
                "Connect your Orbio account or add an Orbio Gateway API key ",
                "in Cloud & Credits before sending. Your draft was preserved."
            );
            let fallback_api_key = api_key("orbio_gateway")?;
            let oauth_path = input.workspace_root.join("orbio-oauth.sealed");
            if oauth_path.is_file() {
                let status = OrbioOAuthManager::new(input.workspace_root.to_path_buf())
                    .status(input.profile);
                match status.state {
                    OrbioConnectionState::Connected => CloudCompatAuth::OrbioOAuth {
                        profile: input.profile,
                        fallback_api_key,
                    },
                    OrbioConnectionState::RefreshUncertain | OrbioConnectionState::Revoked
                        if fallback_api_key.is_none() =>
                    {
                        return Err(format!(
                            concat!(
                                "Orbio OAuth session needs reconnection ({}). ",
                                "Reconnect in Cloud & Credits or add an Orbio API key — your draft was preserved."
                            ),
                            status
                                .uncertain_reason
                                .unwrap_or_else(|| "session revoked or refresh interrupted".into())
                        ));
                    }
                    _ => CloudCompatAuth::ApiKey(fallback_api_key.ok_or(CONNECT_ORBIO)?),
                }
            } else if let Some(key) = fallback_api_key {
                CloudCompatAuth::ApiKey(key)
            } else if ro_has_orbio_oauth {
                return Err(concat!(
                    "An Orbio OAuth session exists only in your read-only host profile and ",
                    "cannot rotate tokens there. Reconnect Orbio in Cloud & Credits or add an ",
                    "Orbio Gateway API key — your draft was preserved."
                )
                .into());
            } else {
                return Err(CONNECT_ORBIO.into());
            }
        } else {
            CloudCompatAuth::ApiKey(require_key(canonical_id, &provider_def.display_name)?)
        };
        return Ok(PreparedAskDispatch::CloudCompat {
            door_route,
            auth,
            tor_proxy,
            cloud,
        });
    }
    if door_route == DoorRoute::OrbioIncognito {
        let oauth_path = input.workspace_root.join("orbio-oauth.sealed");
        if !oauth_path.is_file() {
            let msg = if ro_has_orbio_oauth {
                concat!(
                    "Orbio Incognito found an OAuth session only in your read-only host profile ",
                    "(rotating tokens cannot write there). Reconnect Orbio in Cloud & Credits ",
                    "before sending — your draft was preserved."
                )
            } else {
                concat!(
                    "Orbio Incognito requires a connected Orbio OAuth account. ",
                    "Connect Orbio in Cloud & Credits before sending — your draft was preserved."
                )
            };
            return Err(msg.into());
        }
        let orbio = OrbioService::shared(input.workspace_root.to_path_buf());
        let suite = orbio.suite_status(input.profile);
        if suite.connection.state != OrbioConnectionState::Connected {
            return Err(format!(
                concat!(
                    "Orbio Incognito account is not ready ({:?}). ",
                    "Reconnect Orbio in Cloud & Credits before sending — your draft was preserved."
                ),
                suite.connection.state
            ));
        }
        if !suite.incognito_worker_ready {
            return Err(format!(
                "{} Your draft was preserved.",
                suite.incognito_worker_detail
            ));
        }
        let (provider, model, prompt, max_tokens) =
            parse_incognito_door_request(&cloud.masked_body)
                .map_err(|e| format!("{} Your draft was preserved.", e.message))?;
        return Ok(PreparedAskDispatch::CloudOrbioIncognito {
            profile: input.profile,
            provider,
            model,
            prompt,
            max_tokens,
            tor_proxy,
            cloud,
        });
    }
    if door_route == DoorRoute::OpenGradientPrivate {
        let fallback_api_key = lookup_key("opengradient_private")?;
        let auth_kind = if input
            .workspace_root
            .join("opengradient-auth.sealed")
            .is_file()
        {
            shared_opengradient_service(input.workspace_root.to_path_buf(), None)
                .suite_status(input.profile, None)
                .auth_kind
        } else {
            OpenGradientAuthKind::None
        };
        match auth_kind {
            OpenGradientAuthKind::RefreshUncertain => {
                return Err(concat!(
                    "OpenGradient Private session refresh was interrupted. ",
                    "Reconnect OpenGradient in Cloud & Credits — your draft was preserved."
                )
                .into());
            }
            OpenGradientAuthKind::None if fallback_api_key.is_none() => {
                return Err(concat!(
                    "Configure an OpenGradient Private API key or CLI-auth session ",
                    "in Cloud & Credits before sending. Your draft was preserved."
                )
                .into());
            }
            OpenGradientAuthKind::DeveloperApiKey
            | OpenGradientAuthKind::ChatSession
            | OpenGradientAuthKind::None => {}
        }
        return Ok(PreparedAskDispatch::CloudOpenGradientPrivate {
            profile: input.profile,
            fallback_api_key,
            tor_proxy,
            cloud,
        });
    }
    if door_route == DoorRoute::OpenGradientVerified {
        let Some((wallet_address, wallet_key)) = lookup_wallet(WalletKind::OpenGradient)? else {
            return Err(
                "Create or fund an OpenGradient ($OPG) Base wallet in Cloud & Credits before sending. Your draft was preserved."
                    .into(),
            );
        };
        return Ok(PreparedAskDispatch::CloudOpenGradientVerified {
            profile: input.profile,
            wallet_address,
            wallet_key,
            tor_proxy,
            cloud,
        });
    }
    if matches!(door_route, DoorRoute::Near | DoorRoute::Phala) {
        let api_key = require_key(canonical_id, &provider_def.display_name)?;
        let sidecar_path = locate_near_sidecar().ok_or_else(|| {
            format!(
                "{} requires the hardware attestation helper (`cloak-near`), which is not installed here. Your draft was preserved.",
                provider_def.display_name
            )
        })?;
        return Ok(if door_route == DoorRoute::Near {
            PreparedAskDispatch::CloudNear {
                api_key,
                sidecar_path,
                tor_proxy,
                cloud,
            }
        } else {
            PreparedAskDispatch::CloudPhala {
                api_key,
                sidecar_path,
                tor_proxy,
                cloud,
            }
        });
    }
    // The host sender uses clearnet. Never downgrade a Tor-required request.
    if wants_tor && matches!(door_route, DoorRoute::Venice | DoorRoute::Surplus) {
        let name = if door_route == DoorRoute::Venice {
            "Venice"
        } else {
            "Surplus"
        };
        return Err(format!(
            "{name} requires Tor routing under your current privacy settings, which needs \
             the Sealed VM sender transport. Start the Sealed VM or turn off Tor for cloud \
             providers in Settings — nothing was sent and your draft was preserved."
        ));
    }
    let sender_bin = |name: &str| {
        locate_sender_sidecar().ok_or_else(|| {
            format!(
                "{name} requires the `cloak-sender` helper, which is not installed here. \
                 Your draft was preserved."
            )
        })
    };
    if door_route == DoorRoute::Venice {
        let auth = match cloud.settings.venice_pays {
            VenicePays::Key => VeniceAskAuth::Key(require_key("venice", "Venice")?),
            VenicePays::Wallet => {
                let (address, key) = lookup_wallet(WalletKind::Venice)?.ok_or_else(|| {
                    concat!(
                        "Create or fund a Venice wallet in Cloud & Credits ",
                        "(or switch Venice billing to API key) before sending. ",
                        "Your draft was preserved."
                    )
                    .to_owned()
                })?;
                VeniceAskAuth::Wallet { address, key }
            }
        };
        return Ok(PreparedAskDispatch::CloudVenice {
            auth,
            sender_bin: sender_bin("Venice")?,
            cloud,
        });
    }
    if door_route == DoorRoute::Surplus {
        if cfg.surplus_uncertain_payment.is_some()
            || read_surplus_payment_guard(input.workspace_root).is_some()
        {
            return Err(SURPLUS_PAYMENT_UNCERTAIN.into());
        }
        let api_key = api_key("surplus")?;
        let wallet = lookup_wallet(WalletKind::Surplus)?;
        if api_key.is_none() && wallet.is_none() {
            return Err(
                "Add a Surplus API key or create/fund a Surplus Base wallet in Cloud & Credits before sending. Your draft was preserved."
                    .into(),
            );
        }
        return Ok(PreparedAskDispatch::CloudSurplus {
            api_key,
            wallet,
            sender_bin: sender_bin("Surplus")?,
            cloud,
        });
    }
    if door_route == DoorRoute::Tempo {
        let has_wallet = lookup_wallet(WalletKind::Tempo)?.is_some();
        if !has_wallet {
            return Err(concat!(
                "Boundless (Tempo) requires a Tempo wallet with USDC.e. ",
                "Set one up in Cloud & Credits before sending — your draft was preserved."
            )
            .into());
        }
        return Err(concat!(
            "Boundless (Tempo) requires the Sealed VM sender transport to manage its paid ",
            "channel over Tor. Start the Sealed VM in Settings or choose another ready route ",
            "— nothing was sent and your draft was preserved."
        )
        .into());
    }
    if door_route == DoorRoute::Zkapi {
        return Err(concat!(
            "zkAPI Anon Inference requires the Sealed VM `cloak-pay` helper with Tor and ",
            "unlinkable zk tickets. Start the Sealed VM in Private Cloud or switch to another ",
            "ready route — nothing was sent and your draft was preserved."
        )
        .into());
    }
    Err(format!(
        concat!(
            "Cloud route '{}' is not wired in this desktop session yet. ",
            "Configure it in Cloud & Credits or switch to a ready route — your draft was preserved."
        ),
        provider_def.display_name
    ))
}

/// Holds a `DesktopService` inside spawned Tokio tasks without risking a Tokio panic if the
/// last external `DesktopService` (owning `Arc<tokio::runtime::Runtime>`) is dropped mid-turn.
/// Dropping the handle inside a Tokio context hands the drop to a plain OS thread with no TOCTOU.
#[derive(Clone)]
pub(crate) struct OffRuntimeServiceHandle(Option<DesktopService>);

impl OffRuntimeServiceHandle {
    pub(crate) fn new(service: DesktopService) -> Self {
        Self(Some(service))
    }

    pub(crate) fn get(&self) -> &DesktopService {
        self.0.as_ref().expect("service handle active")
    }
}

impl Drop for OffRuntimeServiceHandle {
    fn drop(&mut self) {
        if let Some(svc) = self.0.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            let _ = std::thread::Builder::new()
                .name("cloak-svc-drop".into())
                .spawn(move || drop(svc));
        }
    }
}

pub(crate) struct AskTurnTask {
    pub service: OffRuntimeServiceHandle,
    pub inner: Weak<Mutex<ServiceInner>>,
    pub data_dir: PathBuf,
    pub thread_id: String,
    pub run_gen: u64,
    pub policy_epoch: u64,
    pub route_id: String,
    pub selected_model: String,
    pub user_msg: WorkspaceMessage,
    pub asst_msg_id: u64,
    pub original_draft: String,
    pub dispatched_attachments: Vec<super::ChatAttachment>,
    pub prepared: PreparedAskDispatch,
    pub cancel: ActiveRunCancel,
    pub managed_llama: Arc<ManagedLlamaRuntime>,
}

#[derive(Clone)]
struct StreamTarget {
    inner: Weak<Mutex<ServiceInner>>,
    thread_id: String,
    run_gen: u64,
    policy_epoch: u64,
    asst_msg_id: u64,
}

impl StreamTarget {
    /// Upgrades `inner`, enforces matching `policy_epoch`, non-tombstoned thread, and matching
    /// `active_run_generation`, then invokes `f`. Returning `true` broadcasts a workspace update.
    fn with_live_thread(&self, f: impl FnOnce(&mut super::ConversationThread) -> bool) {
        let Some(arc) = self.inner.upgrade() else {
            return;
        };
        let mut g = arc.lock().expect("service lock");
        if g.meta.policy_epoch != self.policy_epoch
            || g.workspace_agent.gate_store.is_tombstoned(&self.thread_id)
        {
            return;
        }
        let notify = self.current_thread(&mut g.workspace_agent).is_some_and(f);
        if notify {
            broadcast_workspace_update(&mut g, Some(self.thread_id.clone()));
        }
    }

    fn current_thread<'a>(
        &self,
        ws: &'a mut WorkspaceAgentState,
    ) -> Option<&'a mut ConversationThread> {
        ws.thread_mut_by_id(&self.thread_id)
            .filter(|t| t.active_run_generation == self.run_gen)
    }

    // Stop and completion compete for the same run under the service lock.
    fn begin_commit(&self, g: &mut ServiceInner, stop: Option<Result<&str, String>>) -> bool {
        let ws = &mut g.workspace_agent;
        if ws
            .active_cancels
            .get(&self.thread_id)
            .is_none_or(|c| c.run_gen != self.run_gen)
        {
            return false;
        }
        let cancel = ws.active_cancels.remove(&self.thread_id).unwrap();
        saved_chat::clear_active_run_if_matching(ws, &self.thread_id, self.run_gen);
        if ws.gate_store.is_tombstoned(&self.thread_id) {
            return false;
        }
        if cancel.is_cancelled() || stop.is_some() || g.meta.policy_epoch != self.policy_epoch {
            let reason = if cancel.is_cancelled() {
                "Active request stopped."
            } else {
                "Stopped because the security policy changed."
            };
            confirm_run_stopped(g, self, &cancel, stop.unwrap_or(Ok(reason)));
            return false;
        }
        true
    }

    fn finish(&self, g: &mut ServiceInner, kind: RunTerminalKind) {
        let message_id = (kind != RunTerminalKind::NotSent).then_some(self.asst_msg_id);
        saved_chat::on_run_terminal_locked(g, &self.thread_id, self.run_gen, message_id, kind);
        broadcast_workspace_update(g, Some(self.thread_id.clone()));
    }

    fn persist_completed(
        &self,
        g: &mut ServiceInner,
        user: WorkspaceMessage,
        assistant: WorkspaceMessage,
        receipt: TurnReceipt,
    ) {
        let ws = &mut g.workspace_agent;
        ws.completed_assistant_replies = ws.completed_assistant_replies.saturating_add(1);
        ws.last_completed_reply_thread_id = Some(self.thread_id.clone());
        ws.persist_completed_turn(&self.thread_id, user, assistant, Some(receipt));
        let transcript_persisted_ok = !ws.paranoid_mode
            && ws.gate_store.loaded_session(&self.thread_id).is_some()
            && ws
                .thread_by_id(&self.thread_id)
                .is_some_and(|t| t.saved && t.persistence_error.is_none());
        self.finish(
            g,
            RunTerminalKind::Completed {
                transcript_persisted_ok,
            },
        );
    }
}

struct AskCompletion {
    text: String,
    observed_model: Option<String>,
    observed_usage: Option<NormalizedTokenUsage>,
    observed_cost_micros: Option<u64>,
    served_host: Option<String>,
    verification_override: Option<String>,
    is_local: bool,
}

enum AskFailure {
    NotSent(String),
    MidStream { partial: String, reason: String },
}

impl AskFailure {
    fn preserved(reason: impl std::fmt::Display) -> Self {
        Self::NotSent(format!("{reason} Your draft was preserved."))
    }

    fn stream(partial: String, reason: String) -> Self {
        if partial.is_empty() {
            Self::preserved(reason)
        } else {
            Self::MidStream { partial, reason }
        }
    }
}

impl ActiveRunCancel {
    async fn until_stopped<T>(&self, request: impl Future<Output = T>) -> Result<T, AskFailure> {
        tokio::select! {
            biased;
            () = self.wait_cancelled() => Err(AskFailure::NotSent("Stopped.".into())),
            result = request => Ok(result),
        }
    }
}

fn confirm_run_stopped(
    g: &mut ServiceInner,
    target: &StreamTarget,
    cancel: &ActiveRunCancel,
    outcome: Result<&str, String>,
) {
    let stop_gen = cancel
        .stop_ack_gen
        .load(Ordering::Acquire)
        .max(target.run_gen);
    if let Some(t) = g.workspace_agent.thread_mut_by_id(&target.thread_id)
        && t.active_run_generation == stop_gen
        && t.run_state.is_active()
    {
        t.clear_streaming_flags();
        if t.messages.last().is_some_and(|m| {
            m.id == target.asst_msg_id && m.role == "assistant" && m.content.is_empty()
        }) {
            t.remove_messages_from(target.asst_msg_id);
        }
        let msg_status = match outcome {
            Ok(detail) => {
                t.run_state = AgentRunState::Stopped;
                t.log_event("stop", detail);
                MessageCompletionStatus::Stopped
            }
            Err(err) => {
                let reason = format!(
                    "Stop was not confirmed cleanly: {err}. Verify no worker remains before retrying."
                );
                t.run_state = AgentRunState::NeedsReview {
                    reason: reason.clone(),
                };
                t.log_event("stop_unconfirmed", reason);
                MessageCompletionStatus::Interrupted
            }
        };
        t.set_message_completion_status(target.asst_msg_id, msg_status);
        t.updated_at = short_now();
        if t.thread_generation == cancel.thread_gen {
            target.finish(g, RunTerminalKind::PreservePartial);
        } else {
            // The editor switched histories. A late Stop must not checkpoint the restored chat.
            broadcast_workspace_update(g, Some(target.thread_id.clone()));
        }
    }
}

pub(crate) fn spawn_ask_turn(bridge: &RuntimeBridge, task: AskTurnTask) {
    drop(bridge.spawn(async move {
        let target = StreamTarget {
            inner: task.inner.clone(),
            thread_id: task.thread_id.clone(),
            run_gen: task.run_gen,
            policy_epoch: task.policy_epoch,
            asst_msg_id: task.asst_msg_id,
        };
        let res = if task.cancel.is_cancelled() {
            Err(AskFailure::NotSent("Stopped.".into()))
        } else {
            execute_ask_async(
                task.service.get(),
                &target,
                &task.data_dir,
                task.prepared,
                &task.cancel,
                &task.managed_llama,
            )
            .await
        };
        commit_ask_result(
            &target,
            &task.route_id,
            &task.selected_model,
            task.user_msg,
            &task.original_draft,
            task.dispatched_attachments,
            res,
        );
    }));
}

async fn spawn_sender_cancellable(
    bin: PathBuf,
    data_dir: PathBuf,
    cancel: &ActiveRunCancel,
) -> Result<Arc<SenderSidecarClient>, AskFailure> {
    if cancel.is_cancelled() {
        return Err(AskFailure::NotSent("Stopped.".into()));
    }
    let mut handle =
        tokio::task::spawn_blocking(move || SenderSidecarClient::spawn(&bin, &data_dir));
    tokio::select! {
        biased;
        () = cancel.wait_cancelled() => {
            // Ensure spawned child is dropped/reaped if `spawn_blocking` finishes later.
            tokio::spawn(async move {
                let _ = handle.await;
            });
            Err(AskFailure::NotSent("Stopped.".into()))
        }
        res = &mut handle => match res {
            Ok(Ok(client)) => Ok(Arc::new(client)),
            Ok(Err(e)) => Err(AskFailure::preserved(e.message)),
            Err(e) => Err(AskFailure::NotSent(format!("Sender helper startup failed ({e}). Your draft was preserved."))),
        }
    }
}

async fn start_local_model(
    service: &DesktopService,
    runtime: &ManagedLlamaRuntime,
    auto: AutoStartGguf,
) -> Result<(String, String), String> {
    // Two chats can plan an auto-start before either has a ready endpoint.
    // Starting again would terminate the first chat's worker.
    let gateway = service.door_rt();
    let start = async {
        let starting = gateway.local_model_start.lock().await;
        let active = runtime.status();
        if active.running
            && let Some(url) = active.base_url
        {
            if active.model_id.as_deref() != Some(auto.model_id.as_str()) {
                return Err(
                    "A different model started. Switch in Local Models. Your draft was preserved."
                        .into(),
                );
            }
            return Ok((url, active.model_name.unwrap_or(auto.display_name)));
        }
        let mut cfg =
            ManagedLlamaConfig::new(&auto.model_id, &auto.display_name, auto.weights_path);
        cfg.mmproj_path = auto.mmproj_path;
        if auto.context_tokens > 0 {
            cfg.ctx_size = auto.context_tokens;
        }
        cfg.engram_ssd_streaming = auto.engram_ssd_streaming;
        cfg.sleep_idle = auto.sleep_idle;
        let st = runtime
            .start(cfg)
            .await
            .map_err(|e| format!("{e} Your draft was preserved."))?;
        drop(starting);
        let _ = service.refresh_local_models_off_lock();
        let url = st
            .base_url
            .ok_or("Local engine started without a loopback URL. Your draft was preserved.")?;
        Ok((url, st.model_name.unwrap_or(auto.display_name)))
    };
    // Unload applies to queued starts too. A later request can load the model again.
    tokio::select! {
        biased;
        _ = gateway.local_model_unload.notified() => Err("Local models unloaded. Your draft was preserved.".into()),
        result = start => result,
    }
}

async fn discover_matching_external_loopback(
    requested_display: &str,
    wire_model: &str,
    cancel: &ActiveRunCancel,
) -> Result<(String, String), String> {
    let found = tokio::select! {
        biased;
        () = cancel.wait_cancelled() => return Err("Stopped.".into()),
        list = discover_loopback_servers(Duration::from_millis(800)) => list,
    };
    if found.is_empty() {
        return Err(concat!(
            "No local OpenAI-compatible server found on 127.0.0.1 ",
            "(Ollama, LM Studio, llama-server, mlx-serve). Your draft was preserved."
        )
        .into());
    }
    if let Some(pair) = found.iter().find_map(|srv| {
        srv.models
            .iter()
            .find(|m| models_match(requested_display, wire_model, m))
            .map(|m| (srv.base_url.clone(), m.clone()))
    }) {
        return Ok(pair);
    }
    let listing = found
        .iter()
        .map(|s| format!("{} [{}]", s.base_url, s.models.join(", ")))
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!(
        concat!(
            "No external loopback server serves '{}' (found: {}). ",
            "Select a served model — your draft was preserved."
        ),
        requested_display, listing
    ))
}

async fn drain_stream_events(
    target: &StreamTarget,
    mut rx: mpsc::Receiver<StreamEvent>,
    cancel: &ActiveRunCancel,
    provider: &str,
    is_local: bool,
) -> Result<AskCompletion, AskFailure> {
    let (mut full, mut usage, mut cost, mut host, mut obs_model) =
        (String::new(), None, None, None, None);
    loop {
        if cancel.is_cancelled() {
            return Err(AskFailure::NotSent("Stopped.".into()));
        }
        let Some(ev) = cancel.until_stopped(rx.recv()).await? else {
            break;
        };
        match ev {
            StreamEvent::Started {
                served_host,
                model_version,
                ..
            } => {
                if !served_host.is_empty() {
                    host = Some(served_host);
                }
                obs_model = model_version.filter(|m| !m.trim().is_empty()).or(obs_model);
            }
            StreamEvent::TextDelta { text } => {
                full.push_str(&text);
                append_stream_delta(target, &text);
            }
            StreamEvent::UsageUpdate { usage: u, cost: c } => {
                usage = Some(u);
                cost = c.and_then(|v| v.total_compute_micro_usd());
            }
            StreamEvent::Completed {
                usage: u, cost: c, ..
            } => {
                usage = u.or(usage);
                cost = c.and_then(|v| v.total_compute_micro_usd()).or(cost);
            }
            StreamEvent::Failed { message, .. } => {
                return Err(AskFailure::stream(full, message));
            }
            _ => {}
        }
    }
    if full.trim().is_empty() {
        return Err(AskFailure::preserved(format!(
            "{provider} returned an empty reply."
        )));
    }
    Ok(AskCompletion {
        text: full,
        observed_model: obs_model,
        observed_usage: usage,
        observed_cost_micros: if is_local { Some(0) } else { cost },
        served_host: host,
        verification_override: None,
        is_local,
    })
}

fn attestation_route(
    proxy: Option<String>,
) -> Result<(Option<TorSocksResolver>, NearRoute, &'static str), AskFailure> {
    let Some(proxy) = proxy else {
        return Ok((None, NearRoute::Direct, ""));
    };
    let (resolver, addr) =
        resolve_tor_socket_addr(&proxy, "Managed Tor").map_err(AskFailure::preserved)?;
    Ok((Some(resolver), NearRoute::Tor(addr), " via Tor"))
}

fn observed_tokens(
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
) -> Option<NormalizedTokenUsage> {
    (prompt_tokens.is_some() || completion_tokens.is_some()).then(|| NormalizedTokenUsage {
        prompt_tokens,
        completion_tokens,
        total_tokens: prompt_tokens
            .zip(completion_tokens)
            .map(|(i, o)| i.saturating_add(o)),
        ..Default::default()
    })
}

fn reply_model(reply: &Value) -> Option<String> {
    reply
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn reply_usage(usage: &Value) -> NormalizedTokenUsage {
    NormalizedTokenUsage {
        prompt_tokens: usage.get("prompt_tokens").and_then(Value::as_u64),
        completion_tokens: usage.get("completion_tokens").and_then(Value::as_u64),
        total_tokens: usage.get("total_tokens").and_then(Value::as_u64),
        ..Default::default()
    }
}

impl ProtectedCloudPayload {
    fn restored_text(self, provider: &str, raw: &str) -> Result<String, AskFailure> {
        let mut unscrubber = StreamingUnscrubber::new(self.redaction_map);
        let mut text = unscrubber.push(raw);
        text.push_str(&unscrubber.finish());
        if text.trim().is_empty() {
            return Err(AskFailure::preserved(format!(
                "{provider} returned an empty reply."
            )));
        }
        Ok(text)
    }

    fn attested_reply(
        self,
        provider: &str,
        host: &str,
        bytes: &[u8],
        summary: String,
    ) -> Result<AskCompletion, AskFailure> {
        let parsed: Value = serde_json::from_slice(bytes)
            .map_err(|_| AskFailure::preserved(format!("{provider} returned unreadable JSON.")))?;
        let raw = parsed
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(AskCompletion {
            text: self.restored_text(provider, raw)?,
            observed_model: reply_model(&parsed),
            observed_usage: parsed.get("usage").map(reply_usage),
            observed_cost_micros: None,
            served_host: Some(host.into()),
            verification_override: Some(summary),
            is_local: false,
        })
    }

    fn opengradient_reply(
        self,
        res: OpenGradientChatResult,
        via_tor: bool,
        private: bool,
    ) -> Result<AskCompletion, AskFailure> {
        let (provider, protocol, host) = if private {
            (
                "OpenGradient Private",
                "OHTTP",
                "chat-api.opengradient.ai".into(),
            )
        } else {
            ("OpenGradient Verified", "x402", res.receipt.tee_endpoint)
        };
        let tor_note = if via_tor { " · Tor" } else { "" };
        Ok(AskCompletion {
            text: self.restored_text(provider, &res.text)?,
            observed_model: Some(res.receipt.model),
            observed_usage: res
                .body
                .get("usage")
                .filter(|u| u.is_object())
                .map(reply_usage),
            observed_cost_micros: None,
            served_host: Some(host),
            verification_override: Some(format!(
                "OpenGradient {protocol} TEE verified ({}){tor_note}",
                res.receipt.tee_id
            )),
            is_local: false,
        })
    }
}

async fn execute_ask_async(
    service: &DesktopService,
    target: &StreamTarget,
    data_dir: &Path,
    prepared: PreparedAskDispatch,
    cancel: &ActiveRunCancel,
    managed_llama: &Arc<ManagedLlamaRuntime>,
) -> Result<AskCompletion, AskFailure> {
    let activity = |message: String| set_thread_activity(target, message, 2);
    let spend_sink = || {
        service.door_spend_sink().ok_or_else(|| {
            AskFailure::preserved(
                "Spend ledger is unavailable; retry once Cloak finishes initializing.",
            )
        })
    };
    let opengradient_request = |tor_proxy: Option<String>, body: &[u8]| {
        let via_tor = tor_proxy.is_some();
        let svc = match tor_proxy {
            Some(proxy) => shared_opengradient_service(data_dir.to_path_buf(), Some(proxy)),
            None => shared_opengradient_service_existing_tor(data_dir.to_path_buf()),
        };
        let sink = spend_sink()?;
        let body: Value = serde_json::from_slice(body)
            .map_err(|e| AskFailure::NotSent(format!("Invalid request JSON: {e}")))?;
        Ok::<_, AskFailure>((svc, via_tor, sink, body))
    };
    match prepared {
        PreparedAskDispatch::LocalLoopback {
            base_url,
            auto_start_model,
            external_discover,
            model_id,
            requested_display,
            messages,
            is_external,
        } => {
            let (resolved_url, model_id) = if let Some(url) = base_url {
                (url, model_id)
            } else if let Some(auto) = auto_start_model {
                set_thread_activity(target, format!("Starting {}...", auto.display_name), 1);
                cancel
                    .until_stopped(start_local_model(service, managed_llama, auto))
                    .await?
                    .map_err(AskFailure::NotSent)?
            } else if external_discover {
                set_thread_activity(target, "Checking 127.0.0.1 local servers...", 1);
                discover_matching_external_loopback(&requested_display, &model_id, cancel)
                    .await
                    .map_err(AskFailure::NotSent)?
            } else {
                return Err(AskFailure::NotSent(
                    "No local model endpoint is available. Your draft was preserved.".into(),
                ));
            };

            let upstream = LoopbackUpstreamAdapter::new(Some(resolved_url.clone()))
                .map_err(AskFailure::preserved)?;
            let raw_body = serde_json::to_vec(&json!({
                "model": model_id,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            }))
            .map_err(|e| AskFailure::NotSent(e.to_string()))?;
            let (body, _) = service.apply_local_inference_request_policy(&raw_body);

            set_thread_activity(target, format!("Streaming from {model_id}..."), 2);
            let request = upstream.complete_stream(DoorRoute::Local, body, "", None);
            let rx = cancel.until_stopped(request).await?.map_err(|e| {
                AskFailure::preserved(format!(
                    "Local server at {resolved_url} could not answer ({}).",
                    e.message
                ))
            })?;
            let mut done =
                drain_stream_events(target, rx, cancel, "The local model", !is_external).await?;
            let guarded = service.guard_local_completion_text(&done.text);
            if guarded.loop_detected {
                if !guarded.cleaned_text.trim().is_empty() {
                    done.text = guarded.cleaned_text;
                }
                target.with_live_thread(|t| {
                    record_repetition(t, guarded.trimmed_tokens, guarded.reason.as_deref());
                    false
                });
            }
            done.served_host = Some(if is_external {
                resolved_url
            } else {
                format!("This device ({resolved_url})")
            });
            Ok(done)
        }
        PreparedAskDispatch::CloudCompat {
            door_route,
            auth,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "cloud send");
            let via_tor = tor_proxy.is_some();
            let api_key = match auth {
                CloudCompatAuth::None => String::new(),
                CloudCompatAuth::ApiKey(k) => k,
                CloudCompatAuth::OrbioOAuth {
                    profile,
                    fallback_api_key,
                } => {
                    let orbio = OrbioService::shared(data_dir.to_path_buf());
                    orbio.set_tor_socks_proxy(tor_proxy.clone());
                    let tok_res = cancel
                        .until_stopped(orbio.oauth().access_token(
                            profile,
                            via_tor,
                            chrono::Utc::now(),
                        ))
                        .await?;
                    match tok_res {
                        Ok(tok) => tok.to_string(),
                        Err(
                            e @ (OrbioError::TorNotQualified(_) | OrbioError::ProfileBlocked(_)),
                        ) => {
                            return Err(AskFailure::preserved(e));
                        }
                        Err(e) => fallback_api_key.ok_or_else(|| AskFailure::preserved(e))?,
                    }
                }
            };
            // Keep `TorSocksResolver` (and any `UnixTorBridge`) alive until streaming completes.
            let (_tor_guard, transport) = if let Some(proxy) = tor_proxy {
                let resolver = TorSocksResolver::new(Some(proxy));
                let client = resolver.build_http_client(
                    true,
                    Duration::from_secs(180),
                    None,
                    "Managed Tor SOCKS5 proxy is not active.",
                    AskFailure::preserved,
                    |m| AskFailure::preserved(format!("Tor HTTP client error: {m}")),
                )?;
                (
                    Some(resolver),
                    CompatTransport::Direct {
                        client,
                        allow_test_loopback: false,
                    },
                )
            } else {
                (
                    None,
                    CompatTransport::direct().map_err(|e| AskFailure::NotSent(e.message))?,
                )
            };
            let route_note = if via_tor { " via Tor" } else { "" };
            activity(format!("Streaming from {}{route_note}...", cloud.model_id));
            let rx = cancel
                .until_stopped(compat_stream(
                    door_route,
                    &cloud.settings,
                    &api_key,
                    cloud.masked_body,
                    Some(cloud.redaction_map),
                    transport,
                ))
                .await?
                .map_err(|e| AskFailure::preserved(e.message))?;
            let mut done = drain_stream_events(target, rx, cancel, "Cloud provider", false).await?;
            if via_tor {
                let host = done
                    .served_host
                    .as_deref()
                    .unwrap_or(door_route.destination_host());
                done.verification_override = Some(format!("Routed via Tor to {host}"));
            }
            Ok(done)
        }
        PreparedAskDispatch::CloudVenice {
            auth,
            sender_bin,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "Venice send");
            let sender =
                spawn_sender_cancellable(sender_bin, data_dir.to_path_buf(), cancel).await?;
            let client = VeniceClient::new(Arc::clone(&sender), fresh_64_hex_identity(), false);
            let unscrubber = Arc::new(Mutex::new(StreamingUnscrubber::new(cloud.redaction_map)));
            let streamed = Arc::new(Mutex::new(String::new()));
            let (s_cb, u_cb, t_cb, c_cb) = (
                Arc::clone(&streamed),
                Arc::clone(&unscrubber),
                target.clone(),
                Arc::clone(&cancel.cancelled),
            );
            activity(format!("Streaming from Venice ({})...", cloud.model_id));
            let on_chunk = move |d: &str| {
                if c_cb.load(Ordering::Acquire) {
                    return;
                }
                let clean = u_cb
                    .lock()
                    .map(|mut u| u.push(d))
                    .unwrap_or_else(|_| d.to_owned());
                if !clean.is_empty() {
                    if let Ok(mut buf) = s_cb.lock() {
                        buf.push_str(&clean);
                    }
                    append_stream_delta(&t_cb, &clean);
                }
            };
            let stream_error = |message| {
                let partial = streamed.lock().map(|s| s.clone()).unwrap_or_default();
                AskFailure::stream(partial, message)
            };
            let reply = match auth {
                VeniceAskAuth::Key(api_key) => {
                    let fut = client.stream_chat_completions(
                        &api_key,
                        &cloud.model_id,
                        &cloud.masked_body,
                        on_chunk,
                    );
                    cancel
                        .until_stopped(fut)
                        .await?
                        .map_err(|e| stream_error(e.message))?
                }
                VeniceAskAuth::Wallet { address, key } => {
                    let chat_url = client.chat_url();
                    let sign_in = cancel
                        .until_stopped(sender.venice_sign_in(&key, &address, &chat_url))
                        .await?
                        .map_err(|st| AskFailure::preserved(st.kind.words(false)))?;
                    let fut = client.stream_wallet_chat_completions(
                        &sign_in,
                        &cloud.model_id,
                        &cloud.masked_body,
                        on_chunk,
                    );
                    cancel
                        .until_stopped(fut)
                        .await?
                        .map_err(|st| stream_error(st.kind.words(false).to_owned()))?
                }
            };
            let tail = unscrubber
                .lock()
                .map(|mut u| u.finish())
                .unwrap_or_default();
            if !tail.is_empty() {
                append_stream_delta(target, &tail);
            }
            let mut text = streamed.lock().map(|s| s.clone()).unwrap_or(reply.text);
            text.push_str(&tail);
            Ok(AskCompletion {
                text,
                // `VeniceClient` rejects mismatched echoed models, but does not expose raw echoed ID.
                observed_model: None,
                observed_usage: reply.normalized_usage.or_else(|| {
                    reply
                        .tokens
                        .and_then(|t| observed_tokens(Some(t.input), Some(t.output)))
                }),
                observed_cost_micros: reply.cost.and_then(|c| c.total_compute_micro_usd()),
                served_host: Some("api.venice.ai".into()),
                verification_override: None,
                is_local: false,
            })
        }
        PreparedAskDispatch::CloudNear {
            api_key,
            sidecar_path,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "NEAR TEE send");
            let (_tor_guard, near_route, route_note) = attestation_route(tor_proxy)?;
            activity(format!(
                "Verifying NEAR TEE & streaming {}{route_note}...",
                cloud.model_id
            ));
            let near_client = NearSidecarClient::new(sidecar_path);
            if cloud.settings.near_require_signature {
                // Withhold unverified tokens until `/v1/signature/{id}` succeeds (`cloak-door` parity).
                let res = cancel
                    .until_stopped(near_client.ask(
                        &cloud.model_id,
                        &api_key,
                        &cloud.masked_body,
                        near_route,
                        cloud.settings.proof_age_secs,
                        cloud.settings.near_require_pq,
                        true,
                    ))
                    .await?
                    .map_err(|s| AskFailure::preserved(s.failure.message))?;
                let mut summary = res.proof.summary();
                if near_route.via_tor() {
                    summary.push_str(" · Tor");
                }
                summary.push_str(" · Signed");
                return cloud.attested_reply(
                    "NEAR",
                    "cloud-api.near.ai",
                    &res.reply_bytes,
                    summary,
                );
            }
            let handle = cancel
                .until_stopped(near_client.ask_stream(
                    &cloud.model_id,
                    &api_key,
                    &cloud.masked_body,
                    near_route,
                    cloud.settings.proof_age_secs,
                    cloud.settings.near_require_pq,
                    false,
                    Some(cloud.redaction_map),
                ))
                .await?
                .map_err(|s| AskFailure::preserved(s.failure.message))?;
            let mut done = drain_stream_events(target, handle.rx, cancel, "NEAR", false).await?;
            match handle.outcome.await {
                Ok(Ok(meta)) => {
                    let mut summary = meta.proof.summary();
                    if near_route.via_tor() {
                        summary.push_str(" · Tor");
                    }
                    done.verification_override = Some(summary);
                }
                Ok(Err(stop)) => {
                    return Err(AskFailure::MidStream {
                        partial: done.text,
                        reason: stop.failure.message,
                    });
                }
                Err(_) => {}
            }
            Ok(done)
        }
        PreparedAskDispatch::CloudPhala {
            api_key,
            sidecar_path,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "Phala TEE send");
            let (_tor_guard, near_route, route_note) = attestation_route(tor_proxy)?;
            activity(format!(
                "Verifying Phala TEE for {}{route_note}...",
                cloud.model_id
            ));
            let client = NearSidecarClient::new(sidecar_path);
            let fut = client.phala_ask(
                &api_key,
                &cloud.masked_body,
                near_route,
                cloud.settings.proof_age_secs,
            );
            let res = cancel
                .until_stopped(fut)
                .await?
                .map_err(|s| AskFailure::preserved(s.failure.message))?;
            let mut proof_summary = res.proof.summary();
            if near_route.via_tor() {
                proof_summary.push_str(" · Tor");
            }
            cloud.attested_reply(
                "Phala",
                "inference.phala.com",
                &res.reply_bytes,
                proof_summary,
            )
        }
        PreparedAskDispatch::CloudSurplus {
            api_key,
            wallet,
            sender_bin,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "Surplus send");
            let surplus_gate = service.door_surplus_gate();
            let _surplus_lock = surplus_gate.lock().await;
            if read_surplus_payment_guard(data_dir).is_some() {
                return Err(AskFailure::NotSent(SURPLUS_PAYMENT_UNCERTAIN.into()));
            }
            let sender =
                spawn_sender_cancellable(sender_bin, data_dir.to_path_buf(), cancel).await?;
            activity(format!("Streaming from Surplus ({})...", cloud.model_id));
            let surplus_client = SurplusClient::new(sender, fresh_64_hex_identity(), false);
            let wallet_ref = wallet.as_ref().map(|(a, k)| (a.as_str(), k));
            let signed_guard: Arc<Mutex<Option<SurplusPaymentGuard>>> = Arc::new(Mutex::new(None));
            let signed_settle = Arc::clone(&signed_guard);
            let dir_sign = data_dir.to_path_buf();
            let dir_settle = data_dir.to_path_buf();
            let handle = cancel
                .until_stopped(surplus_client.chat_completions_stream(
                    &cloud.masked_body,
                    Some(&cloud.model_id),
                    cloud.settings.surplus_require_zdr,
                    cloud.settings.surplus_privacy_level,
                    cloud.settings.surplus_route_objective,
                    cloud.settings.surplus_min_discount_pct,
                    cloud.settings.surplus_provider_pin.as_deref(),
                    api_key.as_deref(),
                    wallet_ref,
                    cloud.settings.surplus_max_turn_micro_usd,
                    cloud.settings.surplus_prefer_permit2_upto,
                    Some(&cloud.settings.spend_policy),
                    Some(cloud.redaction_map),
                    |guard| {
                        persist_surplus_payment_guard(&dir_sign, Some(guard.clone()), None)?;
                        if let Ok(mut slot) = signed_guard.lock() {
                            *slot = Some(guard);
                        }
                        Ok(())
                    },
                    move |ok| {
                        if ok && let Some(exp) = signed_settle.lock().ok().and_then(|s| s.clone()) {
                            let _ = persist_surplus_payment_guard(&dir_settle, None, Some(&exp));
                        }
                    },
                ))
                .await?
                .map_err(|e| {
                    if matches!(e.status.as_u16(), 400..=404 | 422 | 429)
                        && let Some(exp) = signed_guard.lock().ok().and_then(|s| s.clone())
                    {
                        let _ = persist_surplus_payment_guard(data_dir, None, Some(&exp));
                    }
                    AskFailure::preserved(e.message)
                })?;
            drain_stream_events(target, handle.rx, cancel, "Surplus", false).await
        }
        PreparedAskDispatch::CloudOrbioIncognito {
            profile,
            provider,
            model,
            prompt,
            max_tokens,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "Orbio Incognito send");
            let via_tor = tor_proxy.is_some();
            let orbio = OrbioService::shared(data_dir.to_path_buf());
            if let Some(proxy) = tor_proxy {
                orbio.set_tor_socks_proxy(Some(proxy));
            }
            let spend_sink = spend_sink()?;
            let op_id = Uuid::new_v4();
            let req = OrbioPrivateTextRequest {
                provider,
                model: model.clone(),
                prompt,
                max_tokens,
                via_tor,
                estimated_cost_micro_usd: None,
                operation_id: Some(op_id),
                grant_id: None,
                caller: GrantCaller::NativeChat,
            };
            activity(format!(
                "Verifying Orbio Incognito ({})...",
                provider.display_name()
            ));
            let target_stage = target.clone();
            let fut = orbio.run_private_text_with_sink(
                profile,
                &req,
                &cloud.settings.spend_policy,
                &spend_sink,
                move |stage| {
                    set_thread_activity(
                        &target_stage,
                        format!("Orbio Incognito · {stage:?}..."),
                        2,
                    );
                },
            );
            let res = tokio::select! {
                biased;
                () = cancel.wait_cancelled() => {
                    orbio.cancel_operation(op_id);
                    return Err(AskFailure::NotSent("Stopped.".into()));
                }
                r = fut => r,
            }
            .map_err(AskFailure::preserved)?;
            let text = cloud.restored_text("Orbio Incognito", &res.text)?;
            let usage = observed_tokens(res.receipt.prompt_tokens, res.receipt.completion_tokens);
            let tor_note = if via_tor { " · Tor" } else { "" };
            Ok(AskCompletion {
                text,
                observed_model: Some(res.model),
                observed_usage: usage,
                observed_cost_micros: None,
                served_host: Some("api.orbio.so".into()),
                verification_override: Some(format!("{} verified{tor_note}", res.receipt.protocol)),
                is_local: false,
            })
        }
        PreparedAskDispatch::CloudOpenGradientPrivate {
            profile,
            fallback_api_key,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "OpenGradient Private send");
            let (svc, via_tor, spend_sink, body_val) =
                opengradient_request(tor_proxy, &cloud.masked_body)?;
            activity(format!(
                "Sealing OpenGradient OHTTP request ({})...",
                cloud.model_id
            ));
            let request = svc.run_private_ohttp_with_api_key(
                profile,
                &body_val,
                via_tor,
                &cloud.settings.spend_policy,
                Some(&spend_sink),
                fallback_api_key.as_ref().map(|(key, _)| key.as_str()),
            );
            let res = cancel
                .until_stopped(request)
                .await?
                .map_err(|e| AskFailure::preserved(map_opengradient_error(e).message))?;
            cloud.opengradient_reply(res, via_tor, true)
        }
        PreparedAskDispatch::CloudOpenGradientVerified {
            profile,
            wallet_address,
            wallet_key,
            tor_proxy,
            cloud,
        } => {
            let cloud = *cloud;
            log_mask_if_any(target, cloud.masked_count, "OpenGradient Verified send");
            let (svc, via_tor, spend_sink, body_val) =
                opengradient_request(tor_proxy, &cloud.masked_body)?;
            activity(format!(
                "Verifying OpenGradient x402 TEE ({})...",
                cloud.model_id
            ));
            let request = svc.run_verified_x402(
                profile,
                &body_val,
                &wallet_key,
                &wallet_address,
                None,
                via_tor,
                &cloud.settings.spend_policy,
                Some(&spend_sink),
            );
            let res = cancel
                .until_stopped(request)
                .await?
                .map_err(|e| AskFailure::preserved(map_opengradient_error(e).message))?;
            cloud.opengradient_reply(res, via_tor, false)
        }
    }
}

fn record_repetition(t: &mut ConversationThread, trimmed_tokens: usize, reason: Option<&str>) {
    let detail = reason.map_or_else(
        || format!("Repetition guard trimmed {trimmed_tokens} repeated token(s)."),
        |r| format!("Repetition guard trimmed {trimmed_tokens} token(s) ({r})."),
    );
    t.log_event("repetition_guard", detail);
}

fn log_mask_if_any(target: &StreamTarget, masked_count: usize, label: &str) {
    if masked_count == 0 {
        return;
    }
    target.with_live_thread(|t| {
        t.log_event(
            "privacy_shield",
            format!("Privacy Shield masked {masked_count} sensitive item(s) before {label}."),
        );
        false
    });
}

struct ReceiptBuildInput<'a> {
    turn_id: String,
    route_id: &'a str,
    requested_model: &'a str,
    observed_model: Option<String>,
    served_host: Option<String>,
    obs_usage: Option<NormalizedTokenUsage>,
    obs_cost: Option<u64>,
    is_local: bool,
    text_lens: (usize, usize),
    verification_override: Option<String>,
}

fn build_honest_receipt(r: ReceiptBuildInput<'_>) -> TurnReceipt {
    let route_id = if r.route_id == "local" && !r.is_local {
        "external_local"
    } else {
        r.route_id
    };
    let def = route_by_id(route_id);
    let host = r
        .served_host
        .clone()
        .unwrap_or_else(|| def.destination_host.to_owned());
    let (usage_kind, input_tokens, output_tokens, default_status) = match r.obs_usage {
        Some(u) if u.prompt_tokens.is_some() || u.completion_tokens.is_some() => (
            UsageKind::Observed,
            u.prompt_tokens,
            u.completion_tokens,
            format!("Observed via {host}"),
        ),
        None if r.is_local => (
            UsageKind::Estimated,
            Some((r.text_lens.0 as u64).div_ceil(4).max(1)),
            Some((r.text_lens.1 as u64).div_ceil(4).max(1)),
            format!("Estimated via {host} (backend omitted usage)"),
        ),
        _ => (
            UsageKind::Unavailable,
            None,
            None,
            format!("Usage omitted by {host}"),
        ),
    };
    let answering_model = r
        .observed_model
        .clone()
        .unwrap_or_else(|| r.requested_model.to_owned());
    TurnReceipt {
        turn_id: r.turn_id,
        timestamp: short_now(),
        route_id: route_id.to_owned(),
        answering_model,
        requested_model: Some(r.requested_model.to_owned()),
        observed_model: r.observed_model,
        served_host: Some(host),
        privacy_label: def.privacy_label.to_owned(),
        usage_kind,
        input_tokens,
        output_tokens,
        cost_micros: match route_id {
            "external_local" => None,
            _ if r.is_local => Some(0),
            _ => r.obs_cost,
        },
        verification_status: r.verification_override.unwrap_or(default_status),
        onefold: None,
    }
}

fn commit_ask_result(
    target: &StreamTarget,
    route_id: &str,
    requested_model: &str,
    user_msg: WorkspaceMessage,
    original_draft: &str,
    dispatched_attachments: Vec<super::ChatAttachment>,
    result: Result<AskCompletion, AskFailure>,
) {
    let Some(arc) = target.inner.upgrade() else {
        return;
    };
    let mut g = arc.lock().expect("service lock");
    if !target.begin_commit(&mut g, None) {
        return;
    }
    let Some(t) = target.current_thread(&mut g.workspace_agent) else {
        return;
    };
    match result {
        Ok(done) => {
            let receipt = build_honest_receipt(ReceiptBuildInput {
                turn_id: format!("turn-{}", target.asst_msg_id),
                route_id,
                requested_model,
                observed_model: done.observed_model,
                served_host: done.served_host,
                obs_usage: done.observed_usage,
                obs_cost: done.observed_cost_micros,
                is_local: done.is_local,
                text_lens: (user_msg.content.len(), done.text.len()),
                verification_override: done.verification_override,
            });
            if let Some(c) = receipt.cost_micros {
                t.estimated_cost_micros = t.estimated_cost_micros.saturating_add(c);
            }
            t.turn_receipts.push(receipt.clone());
            let final_asst = t.finish_streaming_message(target.asst_msg_id, done.text, Vec::new());
            t.run_state = AgentRunState::Ready;
            t.updated_at = short_now();
            target.persist_completed(&mut g, user_msg, final_asst, receipt);
        }
        Err(AskFailure::NotSent(reason)) => {
            restore_failed_turn(
                t,
                user_msg.id,
                original_draft,
                dispatched_attachments,
                reason,
                None,
            );
            target.finish(&mut g, RunTerminalKind::NotSent);
        }
        Err(AskFailure::MidStream { partial, reason }) => {
            if partial.is_empty() {
                t.remove_messages_from(target.asst_msg_id);
            } else {
                let _ = t.finish_streaming_message(
                    target.asst_msg_id,
                    format!("{partial}\n\n_(Stream interrupted: {reason})_"),
                    Vec::new(),
                );
                t.set_message_completion_status(
                    target.asst_msg_id,
                    MessageCompletionStatus::Interrupted,
                );
            }
            mark_needs_review(t, "stream_error", reason);
            target.finish(&mut g, RunTerminalKind::PreservePartial);
        }
    }
}

fn mark_needs_review(t: &mut ConversationThread, event: &str, reason: String) {
    t.run_state = AgentRunState::NeedsReview {
        reason: reason.clone(),
    };
    t.log_event(event, reason);
    t.updated_at = short_now();
}

fn restore_failed_turn(
    t: &mut ConversationThread,
    user_msg_id: u64,
    draft: &str,
    attachments: Vec<super::ChatAttachment>,
    reason: String,
    retry_job: Option<(String, Uuid)>,
) {
    t.remove_messages_from(user_msg_id);
    restore_unsent_draft(t, draft);
    let event = if let Some(job) = retry_job {
        t.retry_agent_job = Some(job);
        "agent_error"
    } else {
        "runtime_unavailable"
    };
    for att in attachments {
        t.push_unique_attachment(att);
    }
    mark_needs_review(t, event, reason);
}

#[derive(Clone, Default)]
struct ObservedAgentMeta {
    expected_prompt: Option<String>,
    preferences_sent: bool,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    observed_model: Option<String>,
}

/// Wraps `LoopbackUpstreamAdapter` inside `DoorServer` so we observe the raw upstream model ID
/// and real usage BEFORE `ResponsesBridge` synthesizes zeros for omitted usage or echoes the
/// requested model ID.
struct ObservingLocalUpstream {
    inner: LoopbackUpstreamAdapter,
    service: OffRuntimeServiceHandle,
    meta: Mutex<ObservedAgentMeta>,
}

impl ObservingLocalUpstream {
    fn new(
        inner: LoopbackUpstreamAdapter,
        service: OffRuntimeServiceHandle,
        expected_prompt: Option<String>,
    ) -> Self {
        Self {
            inner,
            service,
            meta: Mutex::new(ObservedAgentMeta {
                expected_prompt,
                ..Default::default()
            }),
        }
    }

    fn record_completion_json(&self, raw: &[u8], preferences_sent: bool) {
        let Ok(v) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        let Ok(mut m) = self.meta.lock() else { return };
        m.preferences_sent |= preferences_sent;
        if let Some(model) = reply_model(&v) {
            m.observed_model = Some(model);
        }
        if let Some(u) = v.get("usage").and_then(Value::as_object) {
            let accumulate = |count: &mut Option<u64>, key: &str, alias: &str| {
                if let Some(n) = u.get(key).or_else(|| u.get(alias)).and_then(Value::as_u64) {
                    *count = Some(count.unwrap_or(0).saturating_add(n));
                }
            };
            accumulate(&mut m.input_tokens, "prompt_tokens", "input_tokens");
            accumulate(&mut m.output_tokens, "completion_tokens", "output_tokens");
        }
    }

    fn take_meta(&self) -> ObservedAgentMeta {
        self.meta.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

impl UpstreamAdapter for ObservingLocalUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.inner.list_models(route)
    }

    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            let (body, _) = self
                .service
                .get()
                .apply_local_inference_request_policy(&openai_body);
            // Inspect only the first request, after policy has shaped it. Later tool
            // calls may repeat the original message as history or quote it in output.
            let expected = self
                .meta
                .lock()
                .ok()
                .and_then(|mut m| m.expected_prompt.take());
            let sent = expected.is_some_and(|digest| {
                let Ok(request) = serde_json::from_slice::<Value>(&body) else {
                    return false;
                };
                request["messages"].as_array().is_some_and(|messages| {
                    messages
                        .iter()
                        .filter(|m| m["role"] == "user")
                        .filter_map(|m| m["content"].as_str())
                        .filter(|text| sha256_hex(text.as_bytes()) == digest)
                        .count()
                        == 1
                })
            });
            let bytes = self.inner.complete(route, body, identity).await?;
            self.record_completion_json(&bytes, sent);
            Ok(bytes)
        })
    }

    fn complete_stream<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
        redaction_map: Option<RedactionMap>,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        let (body, _) = self
            .service
            .get()
            .apply_local_inference_request_policy(&openai_body);
        self.inner
            .complete_stream(route, body, identity, redaction_map)
    }
}

pub(crate) struct PreparedAgentDispatch {
    pub(crate) worker_bin: PathBuf,
    pub(crate) upstream_url: Option<String>,
    pub(crate) auto_start_model: Option<AutoStartGguf>,
    pub(crate) external_discover: bool,
    pub(super) is_external: bool,
    pub(crate) pinned_model: String,
    pub(crate) model_label: String,
}

pub(crate) fn prepare_agent_dispatch(
    route_id: &str,
    selected_model_id: Option<&str>,
    selected_model: &str,
    roots: (&Path, Option<&Path>),
    allow_approved_external: bool,
    managed_llama: &ManagedLlamaRuntime,
    live_local_models: &[ResolvedLocalModel],
) -> Result<PreparedAgentDispatch, String> {
    let (workspace_root, readonly_host_dir) = roots;
    if route_id != "local" && route_id != "external_local" {
        return Err(format!(
            concat!(
                "Cloak Agent folder tool loops run on a verified local model through CloakDoor. ",
                "Switch to Local or use Ask mode for {} — your draft was preserved."
            ),
            route_by_id(route_id).display_name
        ));
    }
    let Some(worker_bin) = locate_agent_worker_binary() else {
        return Err(concat!(
            "Cloak Agent worker binary (`cloak-agent`) is not installed yet. ",
            "Install or build `cloak-agent` to run confined folder tasks — your draft was preserved."
        )
        .into());
    };
    let wire_model = wire_model_id(route_id, selected_model_id, selected_model);
    let cfg = load_readonly_config(workspace_root, readonly_host_dir);
    if route_id == "external_local" {
        if !allow_approved_external {
            return Err(blocked_by_posture(
                route_by_id("external_local").display_name,
            ));
        }
        let configured = external_loopback_url(workspace_root, cfg);
        return Ok(PreparedAgentDispatch {
            worker_bin,
            upstream_url: configured.clone(),
            auto_start_model: None,
            external_discover: configured.is_none(),
            is_external: true,
            pinned_model: wire_model,
            model_label: selected_model.to_owned(),
        });
    }
    let plan = resolve_builtin_local_endpoint(
        selected_model_id,
        selected_model,
        &wire_model,
        allow_approved_external.then_some(workspace_root),
        cfg.free_memory.after(),
        live_local_models,
        managed_llama,
    )?;
    let (upstream_url, auto_start_model, pinned_model, is_external) =
        plan.into_dispatch(wire_model);
    Ok(PreparedAgentDispatch {
        worker_bin,
        upstream_url,
        auto_start_model,
        external_discover: false,
        is_external,
        pinned_model,
        model_label: selected_model.to_owned(),
    })
}

pub(crate) struct AgentTurnTask {
    pub job_id: Uuid,
    pub retry_key: String,
    pub service: OffRuntimeServiceHandle,
    pub inner: Weak<Mutex<ServiceInner>>,
    pub thread_id: String,
    pub run_gen: u64,
    pub policy_epoch: u64,
    pub route_id: String,
    pub grant: ProjectGrant,
    pub dispatched_attachments: Vec<super::ChatAttachment>,
    pub user_msg: WorkspaceMessage,
    pub asst_msg_id: u64,
    pub pref_rev: u64,
    pub onefold: Option<OnefoldDelivery>,
    pub prepared: PreparedAgentDispatch,
    pub cancel: ActiveRunCancel,
    pub managed_llama: Arc<ManagedLlamaRuntime>,
}

enum AgentExecOutcome {
    Completed(Box<AgentSessionSnapshot>, ObservedAgentMeta, String),
    Stopped(Result<&'static str, String>),
    Failed(String),
}

fn empty_policy(policy_epoch: u64) -> PolicySnapshot {
    PolicySnapshot {
        policy_epoch,
        posture_hash: String::new(),
        dimensions: Default::default(),
        hard_blocked_scopes: Vec::new(),
        captured_at: chrono::Utc::now(),
    }
}

fn agent_policy(g: &ServiceInner) -> PolicySnapshot {
    build_policy_snapshot(&g.meta).unwrap_or_else(|_| empty_policy(g.meta.policy_epoch))
}

async fn execute_agent_inner(
    target: &StreamTarget,
    task: &AgentTurnTask,
    prompt: String,
) -> AgentExecOutcome {
    let service = &task.service;
    if task.cancel.is_cancelled() {
        return AgentExecOutcome::Stopped(Ok("Confined agent turn stopped before launch."));
    }
    let (upstream_url, pinned_model) = if let Some(url) = task.prepared.upstream_url.clone() {
        (url, task.prepared.pinned_model.clone())
    } else if let Some(auto) = task.prepared.auto_start_model.clone() {
        set_thread_activity(target, format!("Starting {}...", auto.display_name), 1);
        match tokio::select! {
            biased;
            () = task.cancel.wait_cancelled() => {
                return AgentExecOutcome::Stopped(Ok("Local model startup stopped cleanly."));
            }
            result = start_local_model(service.get(), &task.managed_llama, auto) => result,
        } {
            Ok(endpoint) => endpoint,
            Err(e) => return AgentExecOutcome::Failed(e),
        }
    } else if task.prepared.external_discover {
        set_thread_activity(target, "Checking 127.0.0.1 local servers...", 1);
        match discover_matching_external_loopback(
            &task.prepared.model_label,
            &task.prepared.pinned_model,
            &task.cancel,
        )
        .await
        {
            Ok(endpoint) => endpoint,
            Err(_) if task.cancel.is_cancelled() => {
                return AgentExecOutcome::Stopped(Ok("Stopped during local server discovery."));
            }
            Err(reason) => return AgentExecOutcome::Failed(reason),
        }
    } else {
        return AgentExecOutcome::Failed(
            "No local model runtime is available. Your draft was preserved.".into(),
        );
    };

    if task.cancel.is_cancelled() {
        return AgentExecOutcome::Stopped(Ok("Confined agent turn stopped before launch."));
    }

    let loopback = match LoopbackUpstreamAdapter::new(Some(upstream_url.clone())) {
        Ok(u) => u,
        Err(e) => {
            return AgentExecOutcome::Failed(format!(
                "Invalid local model endpoint: {e}. Your draft was preserved."
            ));
        }
    };
    let expected_prompt = task.onefold.map(|_| sha256_hex(prompt.as_bytes()));
    let observing_upstream = Arc::new(ObservingLocalUpstream::new(
        loopback,
        service.clone(),
        expected_prompt,
    ));
    let door_cfg = CloakConfig {
        default_route: DoorRoute::Local,
        ..CloakConfig::default()
    };
    let door_state = DoorState::new(
        door_cfg,
        SpendLedger::in_memory(),
        Arc::clone(&observing_upstream) as Arc<dyn UpstreamAdapter>,
    );
    let token = door_state.register_internal_project_agent_token();
    let door_srv = match tokio::select! {
        biased;
        () = task.cancel.wait_cancelled() => {
            return AgentExecOutcome::Stopped(Ok("Confined agent turn stopped before bridge bind."));
        }
        r = DoorServer::bind(door_state, 0) => r,
    } {
        Ok(s) => s,
        Err(e) => {
            return AgentExecOutcome::Failed(format!(
                "Could not start local CloakDoor bridge: {e}. Your draft was preserved."
            ));
        }
    };
    let http_transport = match DoorHttpTransport::new(door_srv.base_url(), token) {
        Ok(t) => t,
        Err(e) => {
            door_srv.shutdown().await;
            return AgentExecOutcome::Failed(format!("{e} Your draft was preserved."));
        }
    };
    let transport: Arc<dyn HostModelTransport> = Arc::new(http_transport);

    // Dedicated `AgentService` strictly owned by `(thread_id, run_gen)` — zero cross-thread wipe!
    let agent_service = Arc::new(AgentService::new(AgentServiceConfig::default()));
    agent_service.set_worker_binary(task.prepared.worker_bin.clone());
    if let Err(e) = agent_service.choose_project(
        &task.grant.root_path,
        &pinned_model,
        &task.prepared.model_label,
    ) {
        door_srv.shutdown().await;
        return AgentExecOutcome::Failed(format!(
            "Could not bind folder grant: {e}. Your draft was preserved."
        ));
    }

    let inner_pol = task.inner.clone();
    let policy_fn: Arc<dyn Fn() -> PolicySnapshot + Send + Sync> = Arc::new(move || {
        inner_pol.upgrade().map_or_else(
            || empty_policy(0),
            |arc| agent_policy(&arc.lock().expect("service lock")),
        )
    });

    let (t_obs, ag_obs, c_obs) = (
        target.clone(),
        Arc::clone(&agent_service),
        Arc::clone(&task.cancel.cancelled),
    );
    let progress_task = tokio::spawn(async move {
        let (mut last_rev, mut step) = (0u64, 1u8);
        while !c_obs.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let snap = ag_obs.observe();
            if snap.revision != last_rev {
                last_rev = snap.revision;
                if let Some(detail) = snap.progress_label() {
                    step = step.saturating_add(1).min(99);
                    set_thread_activity(&t_obs, detail, step);
                }
            }
        }
    });

    let outcome = tokio::select! {
        biased;
        () = task.cancel.wait_cancelled() => {
            let stop_res = match agent_service.stop().await {
                Ok(snap) if snap.phase == SessionPhase::StopUnconfirmed => Err(
                    snap.last_error
                        .unwrap_or_else(|| "Agent worker did not confirm stop.".into()),
                ),
                Ok(snap) if snap.last_error_code.as_deref() == Some("worker_killed_on_stop") => {
                    Ok("Confined agent worker did not acknowledge stop in time and was terminated.")
                }
                Ok(_) => Ok("Confined agent worker and local CloakDoor bridge stopped cleanly."),
                Err(e) => Err(e.to_string()),
            };
            AgentExecOutcome::Stopped(stop_res)
        }
        r = agent_service.start_turn(prompt, transport, policy_fn) => match r {
            Ok(snap) => AgentExecOutcome::Completed(
                Box::new(snap),
                observing_upstream.take_meta(),
                upstream_url,
            ),
            Err(e) => AgentExecOutcome::Failed(format!("Agent turn failed: {e}. Your draft was preserved.")),
        },
    };
    progress_task.abort();
    // Always close the per-turn worker process cleanly before tearing down CloakDoor.
    if !matches!(outcome, AgentExecOutcome::Stopped(Err(_))) {
        let _ = agent_service.clear().await;
    }
    door_srv.shutdown().await;
    outcome
}

pub(crate) fn spawn_agent_turn(bridge: &RuntimeBridge, prompt: String, task: AgentTurnTask) {
    drop(bridge.spawn(async move {
        let target = StreamTarget {
            inner: task.inner.clone(),
            thread_id: task.thread_id.clone(),
            run_gen: task.run_gen,
            policy_epoch: task.policy_epoch,
            asst_msg_id: task.asst_msg_id,
        };
        let outcome = execute_agent_inner(&target, &task, prompt).await;
        let service = task.service.clone();
        let job_id = task.job_id;
        let run_gen = task.run_gen;
        let state = match outcome {
            AgentExecOutcome::Stopped(stop_res) => {
                let confirmed = stop_res.is_ok();
                if let Some(arc) = target.inner.upgrade() {
                    target.begin_commit(&mut arc.lock().expect("service lock"), Some(stop_res));
                }
                if confirmed {
                    JobState::Stopped
                } else {
                    JobState::StopUnconfirmed
                }
            }
            AgentExecOutcome::Completed(snap, obs, upstream_url) => {
                commit_agent_success(&target, &task, *snap, obs, upstream_url)
            }
            AgentExecOutcome::Failed(reason) => commit_agent_failure(&target, task, reason),
        };
        let saved = tokio::task::spawn_blocking(move || {
            service.get().finish_agent_job(job_id, run_gen, state)
        })
        .await;
        if !matches!(saved, Ok(Ok(()))) {
            target.with_live_thread(|t| {
                t.log_event(
                    "agent_job_error",
                    "Could not save the final Agent job status.",
                );
                true
            });
        }
    }));
}

fn commit_agent_failure(target: &StreamTarget, task: AgentTurnTask, reason: String) -> JobState {
    let Some(arc) = target.inner.upgrade() else {
        return JobState::Stopped;
    };
    let mut g = arc.lock().expect("service lock");
    if !target.begin_commit(&mut g, None) {
        return JobState::Stopped;
    }
    if let Some(t) = target.current_thread(&mut g.workspace_agent) {
        restore_failed_turn(
            t,
            task.user_msg.id,
            &task.user_msg.content,
            task.dispatched_attachments,
            reason,
            Some((task.retry_key, task.job_id)),
        );
        target.finish(&mut g, RunTerminalKind::NotSent);
    }
    JobState::Failed
}

fn proposal_to_staged_patch(
    prop: &StagedProposal,
    grant: &ProjectGrant,
    pref_rev: u64,
    citations: Vec<String>,
    excerpts: &[SourceExcerpt],
    policy_snap: &PolicySnapshot,
) -> StagedPatch {
    let original_text = excerpts
        .iter()
        .find(|e| e.relative_path == prop.relative_path)
        .map(|e| e.content.clone())
        .or_else(|| fs::read_to_string(grant.root_path.join(&prop.relative_path)).ok())
        .unwrap_or_default();
    let proposed_text = String::from_utf8_lossy(&prop.result_bytes).into_owned();
    let unified_diff = if prop.preview_diff.trim().is_empty() {
        build_unified_diff(&prop.relative_path, &original_text, &proposed_text)
    } else {
        prop.preview_diff.clone()
    };
    let base_sha256 = prop
        .base_sha256
        .strip_prefix("sha256:")
        .unwrap_or(&prop.base_sha256)
        .to_owned();
    let edits = vec![StagedFileEdit {
        rel_path: prop.relative_path.clone(),
        summary: format!(
            "{} · +{} / -{} lines",
            prop.file_name, prop.added_lines, prop.removed_lines
        ),
        base_sha256,
        proposed_sha256: sha256_hex(proposed_text.as_bytes()),
        original_text,
        proposed_text,
        unified_diff,
        selected: true,
        status: StagedFileStatus::Pending,
    }];
    let candidate_digest = compute_candidate_digest(&edits);
    let binding = build_workspace_approval_binding(
        "cloak_project_apply_changes",
        &grant.root_path.display().to_string(),
        &candidate_digest,
        0,
        policy_snap,
    );
    StagedPatch {
        patch_id: format!("patch-{}", &Uuid::new_v4().simple().to_string()[..8]),
        grant_id: grant.id.clone(),
        grant_generation: grant.generation,
        preference_revision: pref_rev,
        headline: format!("{} · staged edit", prop.relative_path),
        citations,
        edits,
        candidate_digest,
        guest_check: GuestCheckState::NotRun,
        undo_records: Vec::new(),
        applied_operation_id: None,
        approval_binding: Some(binding),
    }
}

fn commit_agent_success(
    target: &StreamTarget,
    task: &AgentTurnTask,
    snap: AgentSessionSnapshot,
    obs: ObservedAgentMeta,
    upstream_url: String,
) -> JobState {
    let raw_reply_text = snap
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .map(|m| m.text.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if snap.staged_proposal.is_some() {
                "Prepared a staged diff for your review. Original files remain untouched until you click Apply changes."
                    .into()
            } else {
                format!("Inspected {}. No file changes were proposed.", task.grant.name)
            }
        });
    // Guard completion text BEFORE locking `self.inner` (guard reads service `data_dir()`).
    let guarded = matches!(task.route_id.as_str(), "local" | "external_local").then(|| {
        task.service
            .get()
            .guard_local_completion_text(&raw_reply_text)
    });
    let Some(arc) = task.inner.upgrade() else {
        return JobState::Stopped;
    };
    let mut g = arc.lock().expect("service lock");
    if !target.begin_commit(&mut g, None) {
        return JobState::Stopped;
    }
    let policy_snap = agent_policy(&g);
    let Some(t) = target.current_thread(&mut g.workspace_agent) else {
        return JobState::Stopped;
    };
    let reply_text = match guarded {
        Some(rep) if rep.loop_detected => {
            record_repetition(t, rep.trimmed_tokens, rep.reason.as_deref());
            if rep.cleaned_text.trim().is_empty() {
                raw_reply_text
            } else {
                rep.cleaned_text
            }
        }
        _ => raw_reply_text,
    };
    let citations = snap.sources_read.clone();
    let mut receipt = build_honest_receipt(ReceiptBuildInput {
        turn_id: format!("turn-{}", target.asst_msg_id),
        route_id: &task.route_id,
        requested_model: &task.prepared.model_label,
        observed_model: obs.observed_model,
        served_host: Some(format!("Cloak Agent worker ({upstream_url})")),
        obs_usage: observed_tokens(obs.input_tokens, obs.output_tokens),
        obs_cost: None,
        is_local: !task.prepared.is_external,
        text_lens: (task.user_msg.content.len(), reply_text.len()),
        verification_override: None,
    });
    if obs.preferences_sent {
        receipt.onefold = task.onefold;
    }
    t.turn_receipts.push(receipt.clone());
    if !citations.is_empty() {
        t.log_event(
            "read",
            format!("Confined worker read: {}", citations.join(", ")),
        );
    }
    if let Some(prop) = &snap.staged_proposal {
        t.staged_patch = Some(proposal_to_staged_patch(
            prop,
            &task.grant,
            task.pref_rev,
            citations.clone(),
            &snap.source_excerpts,
            &policy_snap,
        ));
        t.run_state = AgentRunState::ReviewReady;
        t.log_event(
            "stage",
            format!(
                "Staged verified diff for {} with ApprovalBindingV3 (0 bytes written).",
                prop.relative_path
            ),
        );
    } else {
        t.run_state = AgentRunState::Ready;
    }
    let asst_msg = t.finish_streaming_message(target.asst_msg_id, reply_text, citations);
    t.updated_at = short_now();
    target.persist_completed(&mut g, task.user_msg.clone(), asst_msg, receipt);
    JobState::Completed
}

fn set_thread_activity(target: &StreamTarget, activity: impl Into<String>, step: u8) {
    target.with_live_thread(|t| {
        if !matches!(
            t.run_state,
            AgentRunState::Preparing | AgentRunState::Running { .. }
        ) {
            return false;
        }
        t.run_state = AgentRunState::Running {
            activity: activity.into(),
            step,
        };
        t.updated_at = short_now();
        true
    });
}

fn append_stream_delta(target: &StreamTarget, delta: &str) {
    let Some(arc) = target.inner.upgrade() else {
        return;
    };
    let mut g = arc.lock().expect("service lock");
    if g.meta.policy_epoch != target.policy_epoch
        || g.workspace_agent
            .gate_store
            .is_tombstoned(&target.thread_id)
    {
        return;
    }
    let (profile, offline) = (
        wire_to_profile(&g.meta.security_profile),
        g.meta.offline_session_enforced,
    );
    let Some(t) = g.workspace_agent.thread_mut_by_id(&target.thread_id) else {
        return;
    };
    let route_ok = if t.selected_route_id.eq_ignore_ascii_case("external_local") {
        route_by_id("external_local").is_allowed(profile, offline)
    } else if let Some(def) = ProviderRegistry::bundled().get(t.selected_route_id.trim()) {
        if def.id == "local" {
            route_by_id("local").is_allowed(profile, offline)
        } else {
            check_profile_allows_provider(def, profile, offline).is_ok()
        }
    } else {
        false
    };
    if t.active_run_generation != target.run_gen || !route_ok {
        return;
    }
    t.append_streaming_delta(target.asst_msg_id, delta);
    saved_chat::on_stream_delta_locked(
        &mut g,
        &target.thread_id,
        target.run_gen,
        target.asst_msg_id,
    );
    broadcast_workspace_update(&mut g, Some(target.thread_id.clone()));
}
