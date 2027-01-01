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

use crate::domains::boundless_sessions::{BoundlessRailKind, BoundlessReceiptEntry};
use crate::domains::door_gateway::{
    load_readonly_cloak_config as load_readonly_config, resolve_tor_socket_addr,
};
use crate::domains::external_mcp::{ExternalMcpAgentTool, LocalAskMcp};
use crate::domains::local_runtime::engines::{MAX_CUSTOM_ENDPOINTS, nanocode, read_engines_config};
use cloak_agent_client::{
    AgentService, AgentServiceConfig, AgentSessionSnapshot, DoorHttpTransport, HostModelTransport,
    SessionPhase, StagedProposal, locate_agent_worker_binary,
};
use cloak_core::agent_home::{JobState, PolicySnapshot};
use cloak_core::approval_contract::{
    ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use cloak_core::attachments::{
    MUSE_INFERENCE_MAX_MEDIA_BYTES, encode_image_data_uri, encode_mp4_data_uri,
};
use cloak_core::credentials::WalletSigningKey;
use cloak_core::models::{
    CatalogModelSpec, default_models_dir, find_curated_model, inspect_adapter_on_disk,
    scan_all_installed_models, verify_adapter,
};
use cloak_core::opengradient::{OpenGradientAuthKind, OpenGradientChatResult};
use cloak_core::orbio::oauth::OrbioOAuthManager;
use cloak_core::orbio::service::OrbioService;
use cloak_core::orbio::{OrbioConnectionState, OrbioError, OrbioPrivateTextRequest};
use cloak_core::pearl::{
    PearlConnectionProfile, PearlPersistedState, PearlReceiptInput, PearlReservationGuard,
    PearlResidency, PearlUsageReceipt, estimate_pearl_turn_micro_usd, load_pearl_state,
    validate_custom_base_url,
};
use cloak_core::provider_registry::{
    ProviderAuthType, ProviderDefinition, ProviderRegistry, TorSupportPolicy,
};
use cloak_core::security_profile::{DoorRoute, PlatformKind, SecurityProfile};
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    SecretStore, read_bounded_regular_file_if_present, with_file_lock, write_owner_only_atomically,
};
use cloak_core::task_grant::GrantCaller;
use cloak_core::vault::WalletKind;
use cloak_core::{
    EncryptedCredentialStore, NormalizedTokenUsage, PrivacyShield, RedactionMap, SpendLedger,
    StreamingUnscrubber, SurplusPaymentGuard, TorSocksResolver, VenicePays,
    is_strict_loopback_endpoint, jcs::parse_strict_tool_arguments_json,
};
use cloak_door::local_server::{
    LocalLoopbackClient, LocalServerError, TargetEvidence, discover_loopback_servers_with_custom,
    format_local_request_error, is_discovered_server_ready, is_omlx_native_video_model_type,
    omlx_supports_v088, parse_target_evidence_from_models_list,
};

const BOUNDLESS_DEFAULT_MODEL: &str = "deepseek/deepseek-v4-flash-0731";
use cloak_door::providers::boundless::{BoundlessAgentHooks, BoundlessAgentRequest};
use cloak_door::providers::{
    map_opengradient_error, parse_incognito_door_request, shared_opengradient_service,
    shared_opengradient_service_existing_tor,
};
use cloak_door::{
    BoxFuture, CloudRouteSettings, CompatTransport, DEFAULT_NEAR_MODEL, DEFAULT_PHALA_MODEL,
    DoorFailure, DoorServer, DoorState, LoopbackUpstreamAdapter, ManagedLlamaConfig,
    ManagedLlamaRuntime, NearAttestationProof, NearResponseSignature, NearRoute, NearSidecarClient,
    NearSigner, SenderSidecarClient, StreamEvent, SurplusClient, UpstreamAdapter, VeniceClient,
    canonicalize_loopback_to_numeric, compat_complete, compat_stream_preflighted,
    discover_loopback_servers, fresh_64_hex_identity, locate_llama_server, locate_near_sidecar,
    locate_sender_sidecar,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::catalog::{LocalPickerModel, RouteCatalogDef, curated_catalog, route_by_id};
use super::execution_guest::CheckRecipe;
use super::project_commit::ReviewState;
use super::saved_chat::{self, RunTerminalKind};
use super::{
    AgentRunState, ConversationThread, MessageCompletionStatus, ProjectGrant, ReasoningEffort,
    StagedFileEdit, StagedFileStatus, StagedPatch, TurnNearProof, TurnReceipt, UsageKind,
    WorkTraceStep, WorkTraceStepKind, WorkTraceSummary, WorkTraceVerdict, WorkspaceAgentState,
    WorkspaceMessage, build_unified_diff, restore_unsent_draft, sha256_hex, short_now,
};
use crate::ledger::{DurableOperationPatch, DurableOperationRecord, OperationLifecycleStage};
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
    tx: Arc<watch::Sender<bool>>,
}

impl ActiveRunCancel {
    pub(crate) fn new(thread_gen: u64, run_gen: u64) -> Self {
        let (tx, _rx) = watch::channel(false);
        Self {
            thread_gen,
            run_gen,
            cancelled: Arc::new(AtomicBool::new(false)),
            tx: Arc::new(tx),
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn request_stop(&self) {
        if !self.cancelled.swap(true, Ordering::AcqRel) {
            let _ = self.tx.send(true);
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<bool> {
        self.tx.subscribe()
    }

    pub(crate) async fn wait_cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow_and_update() || self.is_cancelled() {
            return;
        }
        let _ = rx.wait_for(|&c| c).await;
    }
}

/// The models folder can live on a different volume from the profile.
pub(crate) fn probe_available_disk_bytes(data_dir: &Path) -> Option<u64> {
    let models_dir = default_models_dir(data_dir);
    let dir = models_dir.ancestors().find(|p| p.exists())?;
    probe_disk_os(dir)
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
    let clean = trimmed_id.unwrap_or_else(|| {
        route_by_id(route_id)
            .models
            .iter()
            .find(|m| m.display_name == trimmed || m.id == trimmed)
            .map_or(
                trimmed
                    .trim_end_matches("(Local import)")
                    .trim_end_matches("(Local)")
                    .trim(),
                |m| m.id,
            )
    });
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

/// Live local engine, valid only for the lifetime of the process started in Local Servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedLoopbackEndpoint {
    pub base_url: String,
    pub kind_label: String,
    pub model_label: String,
    pub served_model_id: String,
    pub provenance_digest: Option<String>,
    pub client: Option<crate::domains::local_runtime::ManagedEngineClient>,
}

impl ManagedLoopbackEndpoint {
    /// A saved loopback port outlives the process that owned it.
    pub fn route_stopped(kind: Option<&str>, url: &str, active: Option<&Self>) -> bool {
        use crate::domains::local_runtime::{MANAGED_MLX_KIND, MANAGED_TENSORFOLD_KIND};
        let expected = match kind {
            Some(MANAGED_TENSORFOLD_KIND) => "TensorFold",
            Some(MANAGED_MLX_KIND) => "mlx-serve",
            _ => return false,
        };
        active.is_none_or(|ep| {
            ep.base_url != url || ep.kind_label != expected || ep.live_identity().is_none()
        })
    }

    pub(crate) fn live_identity(&self) -> Option<(&str, &str)> {
        if self
            .client
            .as_ref()
            .is_some_and(|c| c.0.strong_count() == 0)
        {
            return None;
        }
        let served = self.served_model_id.trim();
        (!is_placeholder_local_model(served)).then(|| {
            let label = self.model_label.trim();
            (served, if label.is_empty() { served } else { label })
        })
    }

    pub(crate) fn matches_model(
        &self,
        model_id: &str,
        manifest_name: &str,
        display_name: &str,
    ) -> bool {
        let Some((served, _)) = self.live_identity() else {
            return false;
        };
        models_match(display_name, model_id, served)
            || models_match(display_name, model_id, &self.model_label)
            || (!manifest_name.is_empty()
                && (models_match(display_name, manifest_name, served)
                    || models_match(display_name, manifest_name, &self.model_label)))
    }
}

/// Live local model catalog entry pairing UI-safe `LocalPickerModel` with host weight paths.
#[derive(Debug, Clone, Default)]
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

fn preserved(msg: impl std::fmt::Display) -> String {
    format!("{msg} Your draft was preserved.")
}

fn preserved_dash(msg: impl std::fmt::Display) -> String {
    format!("{msg} — your draft was preserved.")
}

/// Shared single-source validation & inspection result for an imported local file or directory.
#[derive(Debug, Clone, Default)]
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
        engine: "unknown",
        ..Default::default()
    };
    let lower_name = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let is_weights = |n: &str| {
        n.ends_with(".gguf") && !["mmproj", "lora", "draft"].iter().any(|&t| n.contains(t))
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
        return if is_weights(&lower_name(path)) {
            gguf(
                path.to_path_buf(),
                None,
                fs::metadata(path).map_or(0, |m| m.len()),
            )
        } else {
            invalid()
        };
    }
    let Ok(entries) = path.is_dir().then(|| fs::read_dir(path)).transpose() else {
        return invalid();
    };
    let Some(entries) = entries else {
        return invalid();
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    let (mut weights, mut mmproj, mut has_safetensors, mut total_bytes) = (None, None, false, 0u64);
    for p in paths {
        let Some(meta) = fs::metadata(&p).ok().filter(|m| m.is_file()) else {
            continue;
        };
        total_bytes = total_bytes.saturating_add(meta.len());
        let name = lower_name(&p);
        if is_weights(&name) {
            weights.get_or_insert(p);
        } else if name.ends_with(".gguf") && name.contains("mmproj") {
            mmproj.get_or_insert(p);
        } else if name.ends_with(".safetensors") {
            has_safetensors = true;
        }
    }
    if let Some(w) = weights {
        gguf(w, mmproj, total_bytes)
    } else if has_safetensors {
        ImportedModelInspection {
            installed: true,
            runnable_on_host: host_supports_mlx(),
            engine: "mlx",
            total_bytes,
            ..Default::default()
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
    managed_mlx: Option<&ManagedLoopbackEndpoint>,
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

    let add_spec = |spec: &CatalogModelSpec,
                    entries: &mut Vec<ResolvedLocalModel>,
                    key_to_idx: &mut BTreeMap<String, usize>| {
        let idx = entries.len();
        key_to_idx.insert(spec.id.clone(), idx);
        key_to_idx.insert(spec.manifest_name.clone(), idx);
        let managed = managed_mlx
            .filter(|mlx| mlx.matches_model(&spec.id, &spec.manifest_name, &spec.display_name));
        let running = running_matches_entry(
            running_id,
            running_name,
            &spec.id,
            &spec.manifest_name,
            &spec.display_name,
        ) || managed.is_some();
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: spec.id.clone(),
                manifest_name: spec.manifest_name.clone(),
                display_name: spec.display_name.clone(),
                engine: managed.map_or_else(|| spec.engine.clone(), |m| m.kind_label.clone()),
                total_bytes: spec.total_bytes,
                context_tokens: spec.context_tokens,
                runnable_on_host: spec_runnable_on_host(spec),
                running,
                ..Default::default()
            },
            engram_ssd_streaming: spec.requires_engram_ssd_streaming(),
            ..Default::default()
        });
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
            running_matches_entry(running_id, running_name, key, &manifest_name, &display_name)
                || (insp.weights_path.is_none()
                    && managed_mlx
                        .is_some_and(|mlx| mlx.matches_model(key, &manifest_name, &display_name)));
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: key.clone(),
                manifest_name,
                display_name,
                engine: insp.engine.to_owned(),
                total_bytes: insp.total_bytes,
                installed: true,
                runnable_on_host: insp.runnable_on_host,
                running,
                imported: true,
                ..Default::default()
            },
            weights_path: insp.weights_path,
            mmproj_path: insp.mmproj_path,
            engram_ssd_streaming: false,
        });
    }

    // If `managed_llama` is running a model not present in catalog/imports, expose it honestly.
    if st.running
        && !entries
            .iter()
            .any(|e| e.picker.running && is_gguf_engine(&e.picker.engine))
        && let Some(rid) = running_id.or(running_name)
    {
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: rid.to_owned(),
                manifest_name: rid.to_owned(),
                display_name: running_name.unwrap_or(rid).to_owned(),
                engine: "llama.cpp".into(),
                installed: true,
                runnable_on_host: true,
                running: true,
                ..Default::default()
            },
            ..Default::default()
        });
    }

    if let Some(mlx) = managed_mlx
        && let Some((served, disp)) = mlx.live_identity()
        && !entries.iter().any(|e| {
            !(e.picker.imported && e.weights_path.is_some())
                && mlx.matches_model(
                    &e.picker.model_id,
                    &e.picker.manifest_name,
                    &e.picker.display_name,
                )
        })
    {
        entries.push(ResolvedLocalModel {
            picker: LocalPickerModel {
                model_id: served.to_owned(),
                manifest_name: served.to_owned(),
                display_name: disp.to_owned(),
                engine: mlx.kind_label.clone(),
                installed: true,
                runnable_on_host: true,
                running: true,
                ..Default::default()
            },
            ..Default::default()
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

pub(super) fn is_placeholder_local_model(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("cloak-local")
}

fn external_loopback_target(
    workspace_root: &Path,
    cfg: CloakConfig,
) -> Option<(String, Option<String>)> {
    load_approved_local_engine(workspace_root).or_else(|| {
        cfg.local_server_url
            .or_else(debug_local_server_url)
            .and_then(|url| normalize_strict_loopback_origin(&url))
            .map(|url| (url, None))
    })
}

pub(super) fn debug_local_server_url() -> Option<String> {
    #[cfg(any(debug_assertions, test))]
    {
        std::env::var("CLOAK_LOCAL_SERVER_URL")
            .ok()
            .and_then(|url| normalize_strict_loopback_origin(&url))
    }
    #[cfg(not(any(debug_assertions, test)))]
    {
        None
    }
}

/// Normalizes a plain-HTTP loopback server origin (`http://127.0.0.1:<port>`,
/// `http://localhost:<port>`, or `http://[::1]:<port>`), stripping trailing `/` and an optional
/// single trailing `/v1` suffix while rejecting any other path, credentials, query, or fragment.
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

pub(super) fn load_approved_local_engine(data_dir: &Path) -> Option<(String, Option<String>)> {
    let pref = read_engines_config(data_dir).ok()?;
    if !pref.routing_enabled {
        return None;
    }
    let url = normalize_strict_loopback_origin(&pref.approved_server_url?)?;
    Some((url, pref.approved_server_kind))
}

fn load_custom_local_engine_urls(data_dir: &Path) -> Vec<String> {
    let Ok(pref) = read_engines_config(data_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let approved = pref
        .approved_server_url
        .iter()
        .filter(|_| pref.routing_enabled);
    for raw in approved.chain(pref.custom_endpoints.iter().take(MAX_CUSTOM_ENDPOINTS)) {
        if let Some(url) = normalize_strict_loopback_origin(raw)
            && !out.contains(&url)
        {
            out.push(url);
        }
    }
    out
}

const SURPLUS_GUARD_SIDECAR: &str = "surplus-payment-guard.json";
const SURPLUS_PAYMENT_UNCERTAIN: &str = concat!(
    "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base ",
    "USDC balance in Cloud & Credits and clear the alert before sending again. ",
    "Your draft was preserved."
);

pub(crate) fn read_surplus_payment_guard(data_dir: &Path) -> Option<SurplusPaymentGuard> {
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

pub(crate) fn persist_surplus_payment_guard(
    data_dir: &Path,
    guard: Option<SurplusPaymentGuard>,
    expected_clear: Option<&SurplusPaymentGuard>,
) -> Result<(), String> {
    let (cfg_path, sidecar) = (
        data_dir.join("config.json"),
        data_dir.join(SURPLUS_GUARD_SIDECAR),
    );
    let lock_target = if cfg_path.exists() {
        &cfg_path
    } else {
        &sidecar
    };
    fn io_err(e: impl std::fmt::Display) -> std::io::Error {
        std::io::Error::other(e.to_string())
    }
    with_file_lock::<(), std::io::Error>(lock_target, || {
        if cfg_path.exists() {
            let bytes = read_bounded_regular_file_if_present(&cfg_path, 2 << 20, "config.json")
                .map_err(io_err)?
                .ok_or_else(|| io_err("config.json vanished under lock"))?;
            let mut cfg: CloakConfig = serde_json::from_slice(&bytes)
                .map_err(|e| io_err(format!("parse config.json: {e}")))?;
            if guard.is_none()
                && expected_clear
                    .is_some_and(|exp| cfg.surplus_uncertain_payment.as_ref() != Some(exp))
            {
                return Ok(());
            }
            cfg.surplus_uncertain_payment = guard.clone();
            let out = serde_json::to_vec_pretty(&cfg)
                .map_err(|e| io_err(format!("encode config.json: {e}")))?;
            write_owner_only_atomically(&cfg_path, &out).map_err(io_err)?;
            if guard.is_none() {
                remove_file_if_present(&sidecar)
                    .map_err(|e| io_err(format!("remove surplus guard: {e}")))?;
            }
            return Ok(());
        }
        match guard {
            Some(g) => {
                let out = serde_json::to_vec_pretty(&g)
                    .map_err(|e| io_err(format!("encode guard: {e}")))?;
                write_owner_only_atomically(&sidecar, &out).map_err(io_err)?;
            }
            None => {
                let matches = expected_clear.is_none_or(|exp| {
                    read_bounded_regular_file_if_present(&sidecar, 64 * 1024, SURPLUS_GUARD_SIDECAR)
                        .ok()
                        .flatten()
                        .and_then(|b| serde_json::from_slice::<SurplusPaymentGuard>(&b).ok())
                        .as_ref()
                        == Some(exp)
                });
                if matches {
                    remove_file_if_present(&sidecar)
                        .map_err(|e| io_err(format!("remove surplus guard: {e}")))?;
                }
            }
        }
        Ok(())
    })
    .map_err(|e| format!("Could not persist Surplus payment guard: {e}"))
}

fn remove_file_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn record_payment_persist_audit(service: &DesktopService, event_kind: &str, message: &str) {
    let mut g = service.lock_inner();
    let epoch = g.meta.policy_epoch;
    if g.ledger
        .record_audit("payment-persistence", epoch, event_kind, message)
        .is_err()
    {
        eprintln!("cloak payment persistence audit error ({event_kind}): {message}");
    }
}

pub(super) fn with_readonly_credential_stores<T>(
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
pub(crate) fn load_provider_api_key_readonly(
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
pub(crate) fn load_provider_wallet_readonly(
    kind: WalletKind,
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
) -> Result<Option<(String, WalletSigningKey)>, String> {
    let Some((app, _, _)) = cloak_core::shared_wallet::PROVIDERS
        .iter()
        .find(|(_, k, _)| *k == kind)
    else {
        return Ok(None);
    };
    load_app_wallet_readonly(app, workspace_root, readonly_host_dir)
}

pub(crate) fn load_app_wallet_readonly(
    app: &str,
    workspace_root: &Path,
    readonly_host_dir: Option<&Path>,
) -> Result<Option<(String, WalletSigningKey)>, String> {
    // A local routing decision (including a disconnect or unreadable registry)
    // must never fall back to a different host's signer.
    let ro = if cloak_core::shared_wallet::has_routing_state(workspace_root) {
        None
    } else {
        readonly_host_dir
    };
    Ok(
        with_readonly_credential_stores(workspace_root, ro, |store| store.signer_for_app(app))?
            .map(|(v, _)| v),
    )
}

// Resolve the connected payer after queueing, never while holding the session lock.
fn live_cloud_wallet(
    service: &DesktopService,
    data_dir: &Path,
    kind: WalletKind,
) -> Option<(String, WalletSigningKey)> {
    let ro = {
        let g = service.lock_inner();
        if g.meta.locked
            || g.meta.offline_session_enforced
            || !wire_to_profile(&g.meta.security_profile).allows_token_inference()
        {
            return None;
        }
        g.readonly_host_dir.clone()
    };
    load_provider_wallet_readonly(kind, data_dir, ro.as_deref())
        .ok()
        .flatten()
}

fn blocked_by_posture(name: &str) -> String {
    preserved(format!(
        "{name} is blocked under the current privacy posture."
    ))
}

fn check_profile_allows_provider(
    provider: &ProviderDefinition,
    profile: SecurityProfile,
    offline: bool,
) -> Result<(), String> {
    if offline {
        return Err(preserved(format!(
            "{} is paused while Offline Session is active.",
            provider.display_name
        )));
    }
    let allowed = !matches!(
        (profile, provider.required_profile),
        (
            SecurityProfile::LocalOnly,
            SecurityProfile::AnonCloud | SecurityProfile::PrivateCloud
        ) | (SecurityProfile::AnonCloud, SecurityProfile::PrivateCloud)
    );
    if !allowed {
        return Err(blocked_by_posture(&provider.display_name));
    }
    if !provider
        .supported_platforms
        .supports(PlatformKind::current())
    {
        return Err(preserved_dash(format!(
            "{} is not supported on this platform. Choose another route in Cloud & Credits",
            provider.display_name
        )));
    }
    Ok(())
}

/// Use the dispatcher's transport choice for the route currently shown in Chat and the Mac widget.
pub fn chat_route_uses_tor(
    route_id: &str,
    profile: SecurityProfile,
    settings: &CloudRouteSettings,
) -> bool {
    let Some(provider) = super::catalog::provider_definition(route_id) else {
        return false;
    };
    let Some(route) = provider
        .door_route
        .or_else(|| map_route_to_door(&provider.id))
    else {
        return false;
    };
    route.is_cloud()
        && route_wants_tor(
            route,
            provider,
            route_by_id(&provider.id),
            profile,
            settings,
        )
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

fn route_allowed_for_posture(route_id: &str, profile: SecurityProfile, offline: bool) -> bool {
    let trimmed = route_id.trim();
    if trimmed.eq_ignore_ascii_case("external_local") {
        route_by_id("external_local").is_allowed(profile, offline)
    } else if let Some(def) = ProviderRegistry::bundled().get(trimmed) {
        if def.id == "local" {
            route_by_id("local").is_allowed(profile, offline)
        } else {
            check_profile_allows_provider(def, profile, offline).is_ok()
        }
    } else {
        false
    }
}

fn tor_unavailable_error(
    provider_name: &str,
    tor_required_by_provider: bool,
    tor_available: bool,
) -> String {
    let reason = if tor_available {
        "no live managed Tor SOCKS5 endpoint is active"
    } else {
        "managed Tor is not running"
    };
    let action = if tor_required_by_provider {
        format!(
            "{provider_name} always requires Tor routing, but {reason}. \
             Start managed Tor in Settings"
        )
    } else {
        format!(
            "{provider_name} requires Tor routing under your current privacy settings, \
             but {reason}. Start managed Tor or turn off Tor for {provider_name} in Settings"
        )
    };
    format!("{action} — nothing was sent and your draft was preserved.")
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

#[derive(Debug, Clone)]
pub(crate) struct LocalLoopbackDiscover {
    pub(crate) display_name: String,
    pub(crate) engine: String,
    pub(crate) managed_url: Option<String>,
    pub(crate) fallback_gguf_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ApprovedExternalTarget {
    pub(crate) url: String,
    pub(crate) kind: Option<String>,
    pub(crate) explicit_model: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum LocalEndpointPlan {
    DiscoverExternal,
    Running {
        url: String,
        observed_model: String,
    },
    AutoStart(AutoStartGguf),
    DiscoverLoopback(Box<LocalLoopbackDiscover>),
    #[cfg(any(debug_assertions, test))]
    EnvLoopback {
        url: String,
        model_id: String,
    },
    ApprovedExternal(ApprovedExternalTarget),
}

/// Shared local / external-loopback endpoint plan used identically by Ask and Agent dispatch.
#[derive(Debug, Clone)]
pub(crate) struct LocalEndpointSpec {
    plan: LocalEndpointPlan,
    managed: Option<Box<ManagedLoopbackEndpoint>>,
    model_id: String,
    model_label: String,
    custom_endpoints: Vec<String>,
}

impl LocalEndpointSpec {
    fn from_plan(
        plan: LocalEndpointPlan,
        running: Option<&ManagedLoopbackEndpoint>,
        model_id: String,
        model_label: String,
        data_dir: Option<&Path>,
    ) -> Self {
        let custom_endpoints = match plan {
            LocalEndpointPlan::DiscoverExternal | LocalEndpointPlan::DiscoverLoopback(_) => {
                data_dir
                    .map(load_custom_local_engine_urls)
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let managed = running
            .filter(|m| match &plan {
                LocalEndpointPlan::Running { url, .. } => url == &m.base_url,
                LocalEndpointPlan::ApprovedExternal(target) => target.url == m.base_url,
                _ => false,
            })
            .cloned()
            .map(Box::new);
        Self {
            plan,
            managed,
            model_id,
            model_label,
            custom_endpoints,
        }
    }

    fn external(
        target: Option<(String, Option<String>)>,
        running: Option<&ManagedLoopbackEndpoint>,
        data_dir: &Path,
        model_id: String,
        model_label: String,
    ) -> Self {
        let plan = match target {
            Some((url, kind)) => LocalEndpointPlan::ApprovedExternal(ApprovedExternalTarget {
                url,
                kind,
                explicit_model: (!is_placeholder_local_model(&model_id)).then(|| model_id.clone()),
            }),
            None => LocalEndpointPlan::DiscoverExternal,
        };
        Self::from_plan(plan, running, model_id, model_label, Some(data_dir))
    }

    async fn open_async(
        &self,
        service: &DesktopService,
        target: &StreamTarget,
        managed_llama: &ManagedLlamaRuntime,
        cancel: &ActiveRunCancel,
    ) -> Result<(String, String, LoopbackUpstreamAdapter), Result<&'static str, String>> {
        if let LocalEndpointPlan::ApprovedExternal(approved) = &self.plan
            && approved.kind.as_deref() == Some(nanocode::KIND)
        {
            if approved
                .explicit_model
                .as_deref()
                .is_some_and(|m| !matches!(m, nanocode::MODEL | nanocode::PICKER_ID))
            {
                return Err(Err(preserved("Select the offline model for Nanocode.")));
            }
            set_thread_activity(target, "Joining Nanocode Offline…", 1);
            let url = approved.url.clone();
            let stopped = cancel.cancelled.clone();
            let upstream = tokio::select! {
                biased;
                () = cancel.wait_cancelled() => return Err(Ok("Stopped before joining Nanocode.")),
                result = tokio::task::spawn_blocking(move || nanocode::join(&url, &stopped)) => result
                    .map_err(|_| Err(preserved("Couldn’t check Nanocode Offline.")))?
                    .map_err(|e| Err(preserved(e)))?,
            };
            return Ok((approved.url.clone(), nanocode::MODEL.into(), upstream));
        }
        if self.model_id == nanocode::PICKER_ID && self.is_external() {
            return Err(Err(preserved(
                "In Local → Models → Engines, choose Use in Chat for Nanocode Offline.",
            )));
        }
        let (url, model) = self
            .resolve_async(service, target, managed_llama, cancel)
            .await?;
        let upstream = if let Some(client) = self.managed.as_ref().and_then(|ep| ep.client.as_ref())
        {
            LoopbackUpstreamAdapter::for_managed(client.0.clone())
        } else if self.managed.is_none() && self.is_private_managed_local() {
            let client = cloak_door::LocalLoopbackClient::for_bundled_llama(&url)
                .map_err(|e| Err(preserved(e)))?;
            LoopbackUpstreamAdapter::from_resolver(move || Ok(client.clone()))
        } else {
            LoopbackUpstreamAdapter::new(Some(url.clone())).map_err(|e| Err(preserved(e)))?
        };
        Ok((url, model, upstream))
    }

    fn is_external(&self) -> bool {
        match self.plan {
            LocalEndpointPlan::ApprovedExternal(_) | LocalEndpointPlan::DiscoverExternal => true,
            #[cfg(any(debug_assertions, test))]
            LocalEndpointPlan::EnvLoopback { .. } => true,
            _ => false,
        }
    }

    /// True only for Cloak-managed private local runtimes (`managed_llama` / `managed_mlx` /
    /// bundled `llama-server` auto-start). External, custom-discovered, and env loopback servers
    /// can forward prompts remotely and must never receive Local Access context automatically.
    fn is_private_managed_local(&self) -> bool {
        matches!(
            self.plan,
            LocalEndpointPlan::Running { .. } | LocalEndpointPlan::AutoStart(_)
        )
    }

    async fn resolve_async(
        &self,
        service: &DesktopService,
        target: &StreamTarget,
        managed_llama: &ManagedLlamaRuntime,
        cancel: &ActiveRunCancel,
    ) -> Result<(String, String), Result<&'static str, String>> {
        if let Some(m) = self.managed.as_deref() {
            if service.managed_mlx_endpoint().as_ref() != Some(m) || m.live_identity().is_none() {
                return Err(Err(
                    "The local engine changed. Select the model again.".into()
                ));
            }
            if let LocalEndpointPlan::ApprovedExternal(target) = &self.plan
                && let Some(explicit) = &target.explicit_model
                && !m.matches_model(explicit, "", explicit)
            {
                return Err(Err(format!(
                    "This {} session is serving a different model.",
                    m.kind_label
                )));
            }
            return Ok((m.base_url.clone(), m.served_model_id.clone()));
        }
        let map_discover_err = |reason| {
            if cancel.is_cancelled() {
                Ok("Stopped during local server discovery.")
            } else {
                Err(reason)
            }
        };
        match &self.plan {
            LocalEndpointPlan::Running {
                url,
                observed_model,
            } => Ok((url.clone(), observed_model.clone())),
            #[cfg(any(debug_assertions, test))]
            LocalEndpointPlan::EnvLoopback { url, model_id } => Ok((url.clone(), model_id.clone())),
            LocalEndpointPlan::ApprovedExternal(approved) => {
                if ManagedLoopbackEndpoint::route_stopped(
                    approved.kind.as_deref(),
                    &approved.url,
                    None,
                ) {
                    return Err(Err(
                        "Start the engine in Local or select another local model.".into(),
                    ));
                }
                set_thread_activity(
                    target,
                    format!("Checking approved server at {}…", approved.url),
                    1,
                );
                resolve_approved_external_endpoint(approved, &self.model_label, cancel)
                    .await
                    .map_err(map_discover_err)
            }
            LocalEndpointPlan::AutoStart(auto) => {
                set_thread_activity(target, format!("Starting {}…", auto.display_name), 1);
                tokio::select! {
                    biased;
                    () = cancel.wait_cancelled() => Err(Ok("Local model startup stopped cleanly.")),
                    res = start_local_model(service, managed_llama, auto.clone(), cancel) => res.map_err(Err),
                }
            }
            LocalEndpointPlan::DiscoverLoopback(disc) => {
                set_thread_activity(
                    target,
                    format!("Checking {} for {}…", disc.engine, disc.display_name),
                    1,
                );
                discover_matching_builtin_loopback(
                    disc,
                    &self.model_id,
                    &self.custom_endpoints,
                    cancel,
                )
                .await
                .map_err(map_discover_err)
            }
            LocalEndpointPlan::DiscoverExternal => {
                set_thread_activity(target, "Checking local servers…", 1);
                discover_matching_external_loopback(
                    &self.model_label,
                    &self.model_id,
                    &self.custom_endpoints,
                    cancel,
                )
                .await
                .map_err(map_discover_err)
            }
        }
    }
}

pub(crate) fn resolve_builtin_local_endpoint(
    (selected_model_id, selected_model, wire_model): (Option<&str>, &str, &str),
    approved_external_dir: Option<&Path>,
    sleep_idle: Option<Duration>,
    live_models: &[ResolvedLocalModel],
    managed_llama: &ManagedLlamaRuntime,
    managed_mlx: Option<&ManagedLoopbackEndpoint>,
) -> Result<LocalEndpointPlan, String> {
    let req_id_clean = selected_model_id.map(str::trim).filter(|s| !s.is_empty());
    let req_disp_clean = selected_model.trim();
    let req_label = if !req_disp_clean.is_empty() {
        req_disp_clean
    } else {
        req_id_clean.unwrap_or("")
    };
    let approved_external = || approved_external_dir.and_then(load_approved_local_engine);
    let concrete_external_model = || -> Option<String> {
        let candidate = if !wire_model.trim().is_empty() {
            wire_model.trim()
        } else {
            req_id_clean.unwrap_or(req_disp_clean)
        };
        (!is_placeholder_local_model(candidate)).then(|| candidate.to_owned())
    };
    let no_concrete_local = req_id_clean.is_none_or(is_placeholder_local_model)
        && is_placeholder_local_model(req_disp_clean);
    #[cfg(any(debug_assertions, test))]
    if no_concrete_local
        && approved_external_dir.is_some()
        && !managed_llama.status().running
        && managed_mlx.is_none()
        && let Some(env_url) = debug_local_server_url()
    {
        return Ok(LocalEndpointPlan::EnvLoopback {
            url: env_url,
            model_id: concrete_external_model().unwrap_or_else(|| "local".into()),
        });
    }
    if no_concrete_local {
        if let Some((url, kind)) = approved_external() {
            return Ok(LocalEndpointPlan::ApprovedExternal(
                ApprovedExternalTarget {
                    url,
                    kind,
                    explicit_model: None,
                },
            ));
        }
        if let Some(mlx) = managed_mlx
            && let Some((served, _)) = mlx.live_identity()
        {
            return Ok(LocalEndpointPlan::Running {
                url: mlx.base_url.clone(),
                observed_model: served.to_owned(),
            });
        }
        return Err(preserved_dash(
            "No local model is installed or selected yet. \
             Download a curated model in Local Models or import a local GGUF file",
        ));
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
    let matched_entry = req_id_clean
        .and_then(|req| {
            live_models
                .iter()
                .find(|e| req.eq_ignore_ascii_case(&e.picker.model_id))
        })
        .or_else(|| live_models.iter().find(|e| matches_picker(e)));
    let file_selected_gguf = matched_entry
        .is_some_and(|e| e.picker.imported && e.weights_path.is_some())
        || (matched_entry.is_none() && req_id_clean.is_some_and(|r| r.starts_with("imported:")));
    if !file_selected_gguf
        && let Some(mlx) = managed_mlx
        && let Some((served, disp)) = mlx.live_identity()
        && (matches_model(served, served, disp)
            || matched_entry.is_some_and(|e| {
                mlx.matches_model(
                    &e.picker.model_id,
                    &e.picker.manifest_name,
                    &e.picker.display_name,
                )
            }))
    {
        return Ok(LocalEndpointPlan::Running {
            url: mlx.base_url.clone(),
            observed_model: served.to_owned(),
        });
    }
    if let Some(entry) = matched_entry
        && entry.picker.installed
    {
        if let Some(weights) = entry.weights_path.clone().filter(|w| w.is_file()) {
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
            return Err(preserved_dash(format!(
                "Local model '{}' is installed, but the built-in llama-server runtime is not \
                 installed on this device yet. Install the Local AI runtime in Local Models or use \
                 External Local Server",
                entry.picker.display_name
            )));
        }
        let fallback_gguf_names = live_models
            .iter()
            .filter(|e| {
                e.picker.installed
                    && e.picker.runnable_on_host
                    && e.weights_path.as_ref().is_some_and(|w| w.is_file())
            })
            .map(|e| e.picker.display_name.clone())
            .take(4)
            .collect();
        return Ok(LocalEndpointPlan::DiscoverLoopback(Box::new(
            LocalLoopbackDiscover {
                display_name: entry.picker.display_name.clone(),
                engine: entry.picker.engine.clone(),
                managed_url: managed_mlx
                    .filter(|m| m.client.is_none() && m.live_identity().is_some())
                    .map(|m| m.base_url.clone()),
                fallback_gguf_names,
            },
        )));
    }

    let st = managed_llama.status();
    if st.running
        && let Some(url) = st.base_url
    {
        let running_id = st.model_id.as_deref().unwrap_or("");
        let running_name = st.model_name.as_deref().unwrap_or(running_id);
        if matches_model(running_id, running_id, running_name) {
            return Ok(LocalEndpointPlan::Running {
                url,
                observed_model: if running_name.is_empty() {
                    wire_model
                } else {
                    running_name
                }
                .to_owned(),
            });
        }
    }

    if let Some((url, kind)) = approved_external() {
        return Ok(LocalEndpointPlan::ApprovedExternal(
            ApprovedExternalTarget {
                url,
                kind,
                explicit_model: concrete_external_model(),
            },
        ));
    }

    let avail: Vec<&str> = live_models
        .iter()
        .filter(|e| e.picker.installed && e.picker.runnable_on_host)
        .map(|e| e.picker.display_name.as_str())
        .collect();
    if !avail.is_empty() {
        return Err(preserved_dash(format!(
            "Requested local model '{req_label}' is not installed (installed: {}). \
             Select an installed model or install it in Local Models",
            avail.join(", ")
        )));
    }
    Err(preserved_dash(
        "No built-in local model is installed on this computer yet. \
         Download a curated model in Local Models or import a local GGUF file",
    ))
}

/// Validated local-only image or MP4 video attachment bytes for on-device multimodal decoding.
#[derive(Debug, Clone)]
pub(crate) enum LocalMediaKind {
    Image { ext: String },
    VideoMp4,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalMediaAttachment {
    pub filename: String,
    pub kind: LocalMediaKind,
    pub bytes: Vec<u8>,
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
        // Media is supplied separately as an image or video part.
        let Some(text) = att.text_content.as_deref() else {
            continue;
        };
        prefix.push_str(&format!(
            "Attached file: {} ({} bytes)\n{text}\n\n",
            att.filename, att.byte_len
        ));
    }
    prefix.push_str(prompt);
    prefix
}

fn build_openai_messages(
    voice: Option<&str>,
    included_prefs: &[String],
    compacted_summary: Option<&str>,
    history: &[WorkspaceMessage],
    prompt: &str,
    attachments: &[super::ChatAttachment],
) -> Vec<Value> {
    let mut msgs = Vec::with_capacity(history.len() + 2);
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
    if let Some(instructions) = voice {
        sys_blocks.push(instructions.to_owned());
    }
    if !sys_blocks.is_empty() {
        msgs.push(json!({ "role": "system", "content": sys_blocks.join("\n\n") }));
    }
    for m in history {
        if !m.content.trim().is_empty() {
            msgs.push(json!({ "role": m.role, "content": m.content }));
        }
    }
    msgs.push(json!({
        "role": "user",
        "content": format_user_prompt_with_attachments(prompt, attachments)
    }));
    msgs
}

/// Shared Local Access private managed runtime boundary for wire prompt assembly.
/// Injects Contacts/Calendar/Reminders and Quick Bar folder RAG excerpts ONLY into Cloak-managed
/// private local runtimes, keeping `user_msg.content` unmodified so a user's own prompt text is
/// never altered and excerpts cannot leak into external loopback servers or cloud drafts.
fn compose_private_local_prompt<'a>(
    input: &AskPrepareInput<'a>,
    endpoint: &LocalEndpointSpec,
) -> std::borrow::Cow<'a, str> {
    if !endpoint.is_private_managed_local() {
        return std::borrow::Cow::Borrowed(input.prompt);
    }
    let personal = input
        .local_personal_context
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let folder = input
        .local_folder_context
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (personal, folder) {
        (None, None) => std::borrow::Cow::Borrowed(input.prompt),
        (Some(p), None) => {
            std::borrow::Cow::Owned(format!("{p}\n\nUser message:\n{}", input.prompt))
        }
        (None, Some(f)) => std::borrow::Cow::Owned(format!(
            "[Local Folder Context (RAG)]\n{f}\n[/Local Folder Context]\n\n{}",
            input.prompt
        )),
        (Some(p), Some(f)) => std::borrow::Cow::Owned(format!(
            "{p}\n\n[Local Folder Context (RAG)]\n{f}\n[/Local Folder Context]\n\nUser message:\n{}",
            input.prompt
        )),
    }
}

/// Builds OpenAI messages for verified **local-only** endpoints, attaching `video_url` and
/// `image_url` data-URI parts BEFORE the text prompt (matching `muse-inference` & `oMLX 0.8.8+`).
fn build_local_openai_messages(
    input: &AskPrepareInput<'_>,
    endpoint: &LocalEndpointSpec,
    approved_kind: Option<&str>,
) -> Result<(Vec<Value>, bool, bool), String> {
    let has_video = input
        .local_media
        .iter()
        .any(|m| matches!(m.kind, LocalMediaKind::VideoMp4));
    let has_image = input
        .local_media
        .iter()
        .any(|m| matches!(m.kind, LocalMediaKind::Image { .. }));
    let has_any_media = !input.local_media.is_empty();
    let prompt_with_personal = compose_private_local_prompt(input, endpoint);
    let (local_prefs, voice) = if endpoint.is_private_managed_local() {
        (input.included_prefs, input.voice_instructions)
    } else {
        (&[][..], None)
    };
    if !has_any_media {
        return Ok((
            build_openai_messages(
                voice,
                local_prefs,
                input.compacted_summary,
                input.history,
                &prompt_with_personal,
                input.attachments,
            ),
            false,
            false,
        ));
    }
    let is_mlx_exl3 = approved_kind.is_some_and(|k| k.eq_ignore_ascii_case("mlx-exl3"));
    if is_mlx_exl3 {
        return Err(preserved_dash(
            "mlx-exl3 preview supports text-only inputs; remove image/video attachments or switch to a vision-capable local runtime",
        ));
    }
    let is_omlx = approved_kind.is_some_and(|k| k.eq_ignore_ascii_case("oMLX"));
    if has_video && !endpoint.is_external() {
        return Err(preserved_dash(
            "Local MP4 video decoding requires muse-inference (ExecuTorch) or oMLX 0.8.8+ on \
             127.0.0.1. Start or approve one in Local -> Local Servers, or remove the MP4 attachment",
        ));
    }
    if has_video && has_image && is_omlx {
        return Err(preserved_dash(
            "oMLX 0.8.8 does not support mixing MP4 video and images in the same request. \
             Remove the image or send them in separate turns",
        ));
    }
    let is_muse = approved_kind.is_some_and(|k| k.eq_ignore_ascii_case("muse-inference"));
    let builtin_supports_vision =
        matches!(&endpoint.plan, LocalEndpointPlan::AutoStart(m) if m.mmproj_path.is_some());
    let attach_multimodal = has_video || endpoint.is_external() || builtin_supports_vision;
    if !attach_multimodal {
        return Err(preserved_dash(
            "Choose a local model that can read images or remove the image before sending",
        ));
    }
    if (has_video && !is_omlx) || is_muse {
        let total_media_bytes: u64 = input.local_media.iter().map(|m| m.bytes.len() as u64).sum();
        if total_media_bytes > MUSE_INFERENCE_MAX_MEDIA_BYTES {
            return Err(preserved_dash(
                "Combined media attachments exceed muse-inference's 20 MiB local decoding cap. Trim or remove clips",
            ));
        }
    }

    let mut content_parts: Vec<Value> = Vec::with_capacity(input.local_media.len() + 1);
    for media in input.local_media {
        match &media.kind {
            LocalMediaKind::VideoMp4 => {
                let data_uri = encode_mp4_data_uri(&media.bytes).map_err(preserved)?;
                content_parts.push(json!({
                    "type": "video_url",
                    "video_url": { "url": data_uri },
                }));
            }
            LocalMediaKind::Image { ext } => {
                let (mime, data_uri) =
                    encode_image_data_uri(ext, &media.bytes).map_err(preserved)?;
                if ((has_video && !is_omlx) || is_muse)
                    && mime != "image/png"
                    && mime != "image/jpeg"
                {
                    return Err(preserved_dash(format!(
                        "'{}' is {mime}; muse-inference accepts PNG and JPEG images (not WebP) plus MP4 videos",
                        media.filename
                    )));
                }
                content_parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": data_uri },
                }));
            }
        }
    }

    let user_text = format_user_prompt_with_attachments(&prompt_with_personal, input.attachments);
    content_parts.push(json!({ "type": "text", "text": user_text }));

    let mut msgs = build_openai_messages(
        voice,
        local_prefs,
        input.compacted_summary,
        input.history,
        "",
        &[],
    );
    if let Some(last) = msgs.last_mut() {
        *last = json!({ "role": "user", "content": content_parts });
    }
    Ok((msgs, has_video, has_video && has_image))
}

/// Single route-aware `ReasoningEffort` payload translator designed to lift cleanly into
/// `cloak_core::harness_adapt::resolve_effort_for_route` across Chat, Nanocode, Skycloak, and
/// external harnesses without API churn.
pub fn resolve_effort_for_route(
    payload: &mut Value,
    effort: ReasoningEffort,
    door_route: DoorRoute,
    is_local: bool,
) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    if !is_local {
        if door_route != DoorRoute::OrbioIncognito {
            obj.insert("reasoning_effort".into(), json!(effort.wire_value()));
        }
        return;
    }
    let glimmer = obj
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(cloak_door::llama_runtime::is_muse_glimmer_model);
    let kwargs = obj
        .entry("chat_template_kwargs")
        .or_insert_with(|| json!({}));
    let disabled = kwargs.get("enable_thinking").and_then(Value::as_bool) == Some(false);
    let budget = effort.local_thinking_budget_tokens();
    if let Some(map) = kwargs.as_object_mut() {
        if glimmer {
            // The bundled Jinja template reads the effort from its own arguments.
            let strength = if disabled { "low" } else { effort.wire_value() };
            map.insert("reasoning_effort".into(), json!(strength));
        }
        if !disabled {
            map.insert("enable_thinking".into(), json!(true));
            map.insert("thinking_budget".into(), json!(budget));
        }
    }
    if disabled {
        return;
    }
    obj.insert("reasoning_effort".into(), json!(effort.wire_value()));
    obj.insert("reasoning_max_tokens".into(), json!(budget));
    if obj.contains_key("anthropic_version") || obj.contains_key("thinking") {
        obj.insert(
            "thinking".into(),
            json!({ "type": "enabled", "budget_tokens": budget.max(1_024) }),
        );
    }
}

/// Applies `resolve_effort_for_route` onto serialized local inference JSON bytes.
pub fn apply_local_reasoning_effort(request_json: &[u8], effort: ReasoningEffort) -> Vec<u8> {
    let Ok(mut root) = serde_json::from_slice::<Value>(request_json) else {
        return request_json.to_vec();
    };
    resolve_effort_for_route(&mut root, effort, DoorRoute::Local, true);
    serde_json::to_vec(&root).unwrap_or_else(|_| request_json.to_vec())
}

pub(crate) struct AskPrepareInput<'a> {
    pub route_id: &'a str,
    pub selected_model_id: Option<&'a str>,
    pub selected_model: &'a str,
    pub reasoning_effort: ReasoningEffort,
    pub direct_reply: bool,
    pub prompt: &'a str,
    pub attachments: &'a [super::ChatAttachment],
    pub local_media: &'a [LocalMediaAttachment],
    pub history: &'a [WorkspaceMessage],
    pub compacted_summary: Option<&'a str>,
    pub included_prefs: &'a [String],
    pub voice_instructions: Option<&'a str>,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub workspace_root: &'a Path,
    pub readonly_host_dir: Option<&'a Path>,
    pub live_token_tor: Option<bool>,
    pub live_tor_proxy: Option<String>,
    pub has_vm_sender: bool,
    pub has_zkapi_client: bool,
    pub managed_llama: &'a ManagedLlamaRuntime,
    pub managed_mlx: Option<&'a ManagedLoopbackEndpoint>,
    pub live_local_models: &'a [ResolvedLocalModel],
    pub local_personal_context: Option<&'a str>,
    pub local_folder_context: Option<&'a str>,
    pub apple_foundation_helper: Option<&'a Path>,
}

pub(crate) struct PendingCloudPayload {
    raw_body: Vec<u8>,
    model_id: String,
    settings: CloudRouteSettings,
}

struct ProtectedCloudPayload {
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
    Wallet(String),
}

pub(crate) enum OpenGradientAskAuth {
    Private {
        fallback_api_key: Option<String>,
    },
    Verified {
        wallet_address: String,
        wallet_key: WalletSigningKey,
    },
}

pub(crate) enum CloudAskProvider {
    Compat {
        door_route: DoorRoute,
        auth: CloudCompatAuth,
    },
    Venice {
        auth: VeniceAskAuth,
        sender_bin: Option<PathBuf>,
    },
    Attested {
        is_near: bool,
        api_key: String,
        sidecar_path: PathBuf,
    },
    Boundless,
    Surplus {
        api_key: Option<String>,
        wallet: Option<String>,
        sender_bin: Option<PathBuf>,
    },
    OrbioIncognito {
        profile: SecurityProfile,
    },
    OpenGradient {
        profile: SecurityProfile,
        auth: OpenGradientAskAuth,
    },
    BoundlessTempo {
        payer_address: String,
        sender_bin: Option<PathBuf>,
        transport: String,
    },
    Zkapi,
}

pub(crate) enum PreparedAskDispatch {
    LocalLoopback {
        endpoint: LocalEndpointSpec,
        messages: Vec<Value>,
        reasoning_effort: ReasoningEffort,
        direct_reply: bool,
        has_video_media: bool,
        has_mixed_video_and_image: bool,
        approved_server_kind: Option<String>,
    },
    AppleFoundation {
        helper_path: PathBuf,
        instructions: String,
        prompt: String,
        profile_count: usize,
    },
    Cloud {
        cloud: Box<PendingCloudPayload>,
        tor_proxy: Option<String>,
        provider: CloudAskProvider,
    },
}

impl PreparedAskDispatch {
    pub(crate) fn reconcile_profile_audit(&self, audit: &mut super::TurnPreferenceAudit) {
        let (included, reason) = match self {
            Self::AppleFoundation { profile_count, .. } => (
                *profile_count,
                "AI Profile trimmed to fit the on-device model",
            ),
            Self::LocalLoopback { endpoint, .. } if !endpoint.is_private_managed_local() => {
                (0, "AI Profile stays in Cloak when using an external server")
            }
            _ => return,
        };
        if included < audit.included_items.len() {
            audit.included_items.truncate(included);
            audit.truncated |= self.is_apple_foundation();
            audit.excluded_items.push(reason.to_owned());
        }
    }

    pub(super) fn receives_screen_controls(&self) -> bool {
        match self {
            Self::LocalLoopback { endpoint, .. } => endpoint.is_private_managed_local(),
            Self::AppleFoundation { .. } => true,
            Self::Cloud { .. } => false,
        }
    }

    pub(crate) const fn is_apple_foundation(&self) -> bool {
        matches!(self, Self::AppleFoundation { .. })
    }
}

fn prepare_cloud_provider(
    input: &AskPrepareInput<'_>,
    door_route: DoorRoute,
    canonical_id: &str,
    provider_def: &ProviderDefinition,
    wants_tor: bool,
    cloud: &PendingCloudPayload,
) -> Result<CloudAskProvider, String> {
    if door_route == DoorRoute::BoundlessX402 {
        return Ok(CloudAskProvider::Boundless);
    }
    let api_key = |id: &str| {
        load_provider_api_key_readonly(id, input.workspace_root, input.readonly_host_dir)
            .map(|key| key.map(|(value, _)| value))
    };
    let lookup_wallet =
        |kind| load_provider_wallet_readonly(kind, input.workspace_root, input.readonly_host_dir);
    let require_key = |id: &str, name: &str| -> Result<String, String> {
        api_key(id)?.ok_or_else(|| {
            preserved(format!(
                "Add your {name} API key in Cloud & Credits before sending."
            ))
        })
    };
    let ro_has_orbio_oauth = input
        .readonly_host_dir
        .filter(|ro| *ro != input.workspace_root)
        .is_some_and(|ro| ro.join("orbio-oauth.sealed").is_file());
    let resolve_sender_bin = |name: &str| -> Result<Option<PathBuf>, String> {
        if wants_tor && input.has_vm_sender {
            return Ok(None);
        }
        locate_sender_sidecar().map(Some).ok_or_else(|| {
            let extra = if wants_tor {
                " over Tor (or a running Sealed VM sender)"
            } else {
                ""
            };
            preserved(format!(
                "{name} requires the `cloak-sender` helper{extra}, which is not installed here."
            ))
        })
    };

    if matches!(
        door_route,
        DoorRoute::PrimeInference
            | DoorRoute::BoundlessKey
            | DoorRoute::OpenRouter
            | DoorRoute::Engy
            | DoorRoute::DeepInfra
            | DoorRoute::AkashMl
            | DoorRoute::Dolphin
            | DoorRoute::Fireworks
            | DoorRoute::Fluence
            | DoorRoute::OffRouter
            | DoorRoute::Lutheos
            | DoorRoute::Morph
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
                .map_err(preserved)?;
            api_key(canonical_id)?.map_or(CloudCompatAuth::None, CloudCompatAuth::ApiKey)
        } else if door_route == DoorRoute::OrbioGateway {
            const CONNECT_ORBIO: &str = "Connect your Orbio account or add an Orbio Gateway API \
                 key in Cloud & Credits before sending. Your draft was preserved.";
            let fallback_api_key = api_key("orbio_gateway")?;
            if input.workspace_root.join("orbio-oauth.sealed").is_file() {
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
                        let why = status
                            .uncertain_reason
                            .unwrap_or_else(|| "session revoked or refresh interrupted".into());
                        return Err(preserved_dash(format!(
                            "Orbio OAuth session needs reconnection ({why}). \
                             Reconnect in Cloud & Credits or add an Orbio API key"
                        )));
                    }
                    _ => CloudCompatAuth::ApiKey(fallback_api_key.ok_or(CONNECT_ORBIO)?),
                }
            } else if let Some(key) = fallback_api_key {
                CloudCompatAuth::ApiKey(key)
            } else if ro_has_orbio_oauth {
                return Err(preserved_dash(
                    "An Orbio OAuth session exists only in your read-only host profile and \
                     cannot rotate tokens there. Reconnect Orbio in Cloud & Credits or add an \
                     Orbio Gateway API key",
                ));
            } else {
                return Err(CONNECT_ORBIO.into());
            }
        } else {
            CloudCompatAuth::ApiKey(require_key(canonical_id, &provider_def.display_name)?)
        };
        return Ok(CloudAskProvider::Compat { door_route, auth });
    }

    match door_route {
        DoorRoute::OrbioIncognito => {
            if !input.workspace_root.join("orbio-oauth.sealed").is_file() {
                let msg = if ro_has_orbio_oauth {
                    "Orbio Incognito found an OAuth session only in your read-only host profile \
                     (rotating tokens cannot write there). Reconnect Orbio in Cloud & Credits \
                     before sending"
                } else {
                    "Orbio Incognito requires a connected Orbio OAuth account. \
                     Connect Orbio in Cloud & Credits before sending"
                };
                return Err(preserved_dash(msg));
            }
            let suite = OrbioService::shared(input.workspace_root.to_path_buf())
                .suite_status(input.profile);
            if suite.connection.state != OrbioConnectionState::Connected {
                return Err(preserved_dash(format!(
                    "Orbio Incognito account is not ready ({:?}). \
                     Reconnect Orbio in Cloud & Credits before sending",
                    suite.connection.state
                )));
            }
            if !suite.incognito_worker_ready {
                return Err(preserved(suite.incognito_worker_detail));
            }
            let _ =
                parse_incognito_door_request(&cloud.raw_body).map_err(|e| preserved(e.message))?;
            Ok(CloudAskProvider::OrbioIncognito {
                profile: input.profile,
            })
        }
        DoorRoute::OpenGradientPrivate => {
            let fallback_api_key = api_key("opengradient_private")?;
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
                    return Err(preserved_dash(
                        "OpenGradient Private session refresh was interrupted. \
                         Reconnect OpenGradient in Cloud & Credits",
                    ));
                }
                OpenGradientAuthKind::None if fallback_api_key.is_none() => {
                    return Err(preserved(
                        "Configure an OpenGradient Private API key or CLI-auth session \
                         in Cloud & Credits before sending.",
                    ));
                }
                _ => {}
            }
            Ok(CloudAskProvider::OpenGradient {
                profile: input.profile,
                auth: OpenGradientAskAuth::Private { fallback_api_key },
            })
        }
        DoorRoute::OpenGradientVerified => {
            let (wallet_address, wallet_key) = lookup_wallet(WalletKind::OpenGradient)?
                .ok_or_else(|| {
                    preserved(
                        "Create or fund an OpenGradient ($OPG) Base wallet in Cloud & Credits \
                         before sending.",
                    )
                })?;
            Ok(CloudAskProvider::OpenGradient {
                profile: input.profile,
                auth: OpenGradientAskAuth::Verified {
                    wallet_address,
                    wallet_key,
                },
            })
        }
        DoorRoute::Near | DoorRoute::Phala => {
            let api_key = require_key(canonical_id, &provider_def.display_name)?;
            let sidecar_path = locate_near_sidecar().ok_or_else(|| {
                preserved(format!(
                    "{} requires the hardware attestation helper (`cloak-near`), which is not \
                     installed here.",
                    provider_def.display_name
                ))
            })?;
            Ok(CloudAskProvider::Attested {
                is_near: door_route == DoorRoute::Near,
                api_key,
                sidecar_path,
            })
        }
        DoorRoute::Venice => {
            let sender_bin = resolve_sender_bin("Venice")?;
            let auth = match cloud.settings.venice_pays {
                VenicePays::Key => VeniceAskAuth::Key(require_key("venice", "Venice")?),
                VenicePays::Wallet => {
                    let (address, _) = lookup_wallet(WalletKind::Venice)?.ok_or_else(|| {
                        preserved(
                            "Create or fund a Venice wallet in Cloud & Credits (or switch Venice \
                             billing to API key) before sending.",
                        )
                    })?;
                    VeniceAskAuth::Wallet(address)
                }
            };
            Ok(CloudAskProvider::Venice { auth, sender_bin })
        }
        DoorRoute::Surplus => {
            let sender_bin = resolve_sender_bin("Surplus")?;
            if read_surplus_payment_guard(input.workspace_root).is_some() {
                return Err(SURPLUS_PAYMENT_UNCERTAIN.into());
            }
            let api_key = api_key("surplus")?;
            let wallet = if api_key.is_none() {
                lookup_wallet(WalletKind::Surplus)?.map(|(addr, _)| addr)
            } else {
                None
            };
            if api_key.is_none() && wallet.is_none() {
                return Err(preserved(
                    "Add a Surplus API key or create/fund a Surplus Base wallet in Cloud & \
                     Credits before sending.",
                ));
            }
            Ok(CloudAskProvider::Surplus {
                api_key,
                wallet,
                sender_bin,
            })
        }
        DoorRoute::Tempo => {
            let sender_bin = resolve_sender_bin("Boundless (Tempo)")?;
            let (payer_address, _) = lookup_wallet(WalletKind::Tempo)?.ok_or_else(|| {
                preserved_dash(
                    "Boundless (Tempo) requires a Tempo wallet with USDC.e. \
                         Set one up in Cloud → Boundless before sending",
                )
            })?;
            Ok(CloudAskProvider::BoundlessTempo {
                payer_address,
                sender_bin,
                transport: if wants_tor {
                    "tor".into()
                } else {
                    "direct".into()
                },
            })
        }
        DoorRoute::Zkapi => {
            if !input.has_zkapi_client {
                return Err(concat!(
                    "zkAPI Anon Inference requires a connected `cloak-pay` payment service over ",
                    "Tor. No zkAPI payment client is attached in this session — nothing was sent ",
                    "and your draft was preserved."
                )
                .into());
            }
            Ok(CloudAskProvider::Zkapi)
        }
        _ => Err(preserved_dash(format!(
            "Cloud route '{}' is not wired in this desktop session yet. \
             Configure it in Cloud & Credits or switch to a ready route",
            provider_def.display_name
        ))),
    }
}

fn resolve_cloud_tor_settings(
    cfg: &CloakConfig,
    door_route: DoorRoute,
    provider_def: &ProviderDefinition,
    canonical_id: &str,
    profile: SecurityProfile,
    resolved_tor_proxy: Option<String>,
    tor_available: bool,
) -> Result<(CloudRouteSettings, bool, Option<String>), String> {
    let mut settings = CloudRouteSettings::from_config(cfg);
    settings.security_profile = profile;
    let wants_tor = route_wants_tor(
        door_route,
        provider_def,
        route_by_id(canonical_id),
        profile,
        &settings,
    );
    let tor_proxy = if wants_tor {
        Some(
            resolved_tor_proxy
                .filter(|_| tor_available)
                .ok_or_else(|| {
                    tor_unavailable_error(
                        &provider_def.display_name,
                        provider_def.tor_support == TorSupportPolicy::Required,
                        tor_available,
                    )
                })?,
        )
    } else {
        None
    };
    Ok((settings, wants_tor, tor_proxy))
}

pub(crate) fn prepare_ask_dispatch(
    input: AskPrepareInput<'_>,
) -> Result<PreparedAskDispatch, String> {
    let mut cfg = load_readonly_config(input.workspace_root, input.readonly_host_dir);
    if let Some(tor) = input.live_token_tor {
        cfg.firewall_snapshot.token_tor = tor;
    }
    let raw_route = input.route_id.trim();
    let local_dispatch = |endpoint: LocalEndpointSpec| -> Result<PreparedAskDispatch, String> {
        let effective_kind = match &endpoint.plan {
            LocalEndpointPlan::ApprovedExternal(server) => server.kind.clone(),
            _ => None,
        };
        let (messages, has_video_media, has_mixed_video_and_image) =
            build_local_openai_messages(&input, &endpoint, effective_kind.as_deref())?;
        Ok(PreparedAskDispatch::LocalLoopback {
            endpoint,
            messages,
            reasoning_effort: input.reasoning_effort,
            direct_reply: input.direct_reply,
            has_video_media,
            has_mixed_video_and_image,
            approved_server_kind: effective_kind,
        })
    };
    let check_local = |id: &str| {
        let def = route_by_id(id);
        def.is_allowed(input.profile, input.offline)
            .then_some(())
            .ok_or_else(|| blocked_by_posture(def.display_name))
    };
    if raw_route.eq_ignore_ascii_case("external_local") {
        check_local("external_local")?;
        let model_id = wire_model_id(
            "external_local",
            input.selected_model_id,
            input.selected_model,
        );
        return local_dispatch(LocalEndpointSpec::external(
            external_loopback_target(input.workspace_root, cfg),
            input.managed_mlx,
            input.workspace_root,
            model_id,
            input.selected_model.to_owned(),
        ));
    }

    let provider_def = ProviderRegistry::bundled().get(raw_route).ok_or_else(|| {
        format!(
            "Provider '{raw_route}' is not registered in this Cloak build's bundled provider \
             registry. Choose a configured route in Cloud & Credits — nothing was sent and your \
             draft was preserved."
        )
    })?;
    let canonical_id = provider_def.id.as_str();
    let mut model_id = wire_model_id(canonical_id, input.selected_model_id, input.selected_model);

    if canonical_id == "local" {
        check_local("local")?;
        let allow_ext = route_by_id("external_local").is_allowed(input.profile, input.offline);
        let plan_res = resolve_builtin_local_endpoint(
            (input.selected_model_id, input.selected_model, &model_id),
            allow_ext.then_some(input.workspace_root),
            cfg.free_memory.after(),
            input.live_local_models,
            input.managed_llama,
            input.managed_mlx,
        );
        let prefers_apple_fm = input.local_media.is_empty()
            && input.apple_foundation_helper.is_some()
            && (input.selected_model_id == Some("apple-foundation")
                || (input.selected_model_id.is_none()
                    && matches!(
                        &plan_res,
                        Err(_) | Ok(LocalEndpointPlan::ApprovedExternal(_))
                    )));
        if prefers_apple_fm && let Some(helper_path) = input.apple_foundation_helper {
            let mut user_part =
                format_user_prompt_with_attachments(input.prompt, input.attachments);
            let personal = input
                .local_personal_context
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let folder = input
                .local_folder_context
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let cap = cloak_platform::APPLE_FOUNDATION_MAX_PROMPT_CHARS;
            // Keep whole preferences only, with the original Mac profile limit.
            // The message and explicit attachments always take priority.
            let start = "[Portable AI Profile (Local Only)]\n";
            let end = "[/Portable AI Profile]\n\n";
            let mut remaining = cap
                .saturating_sub(user_part.chars().count())
                .saturating_sub(start.len() + end.len())
                .min(1_800);
            let mut profile = String::new();
            let mut profile_count = 0;
            for text in input.included_prefs {
                let size = text.chars().count() + 3;
                if size > remaining {
                    break;
                }
                profile.push_str("- ");
                profile.push_str(text);
                profile.push('\n');
                remaining -= size;
                profile_count += 1;
            }
            if profile_count > 0 {
                user_part = format!("{start}{profile}{end}{user_part}");
            }
            let bounded = match (personal, folder) {
                (None, f) => cloak_platform::bound_apple_foundation_prompt(&user_part, f, cap),
                (Some(p_ctx), Some(f_ctx)) => {
                    let combined = format!("{p_ctx}\n\n{f_ctx}");
                    cloak_platform::bound_apple_foundation_prompt(&user_part, Some(&combined), cap)
                }
                (Some(p_ctx), None) => {
                    let sep = "\n\nUser message:\n";
                    let u = user_part.trim();
                    let avail = cap.saturating_sub(u.chars().count() + sep.chars().count());
                    if avail < 40 {
                        cloak_platform::bound_apple_foundation_prompt(u, None, cap)
                    } else if p_ctx.chars().count() <= avail {
                        format!("{p_ctx}{sep}{u}")
                    } else {
                        let cut = "\n… [truncated]";
                        let keep = avail.saturating_sub(cut.chars().count());
                        format!(
                            "{}{cut}{sep}{u}",
                            p_ctx.chars().take(keep).collect::<String>()
                        )
                    }
                }
            };
            let mut instructions = "Answer concisely, accurately, and directly on this Mac. \
                 If provided local context or file excerpts, use them faithfully and never \
                 invent missing facts."
                .to_owned();
            if let Some(voice) = input.voice_instructions {
                instructions.push('\n');
                instructions.push_str(voice);
            }
            return Ok(PreparedAskDispatch::AppleFoundation {
                helper_path: helper_path.to_path_buf(),
                instructions,
                prompt: bounded,
                profile_count,
            });
        }
        let plan = plan_res?;
        return local_dispatch(LocalEndpointSpec::from_plan(
            plan,
            input.managed_mlx,
            model_id,
            input.selected_model.to_owned(),
            allow_ext.then_some(input.workspace_root),
        ));
    }

    let door_route = provider_def
        .door_route
        .or_else(|| map_route_to_door(canonical_id))
        .ok_or_else(|| {
            preserved(format!(
                "Cloud route '{}' is not wired in this runtime.",
                provider_def.display_name
            ))
        })?;
    if !input.attachments.is_empty() {
        return Err(preserved(
            "File attachments stay local-only and are not sent to cloud routes.",
        ));
    }
    check_profile_allows_provider(provider_def, input.profile, input.offline)?;

    let (settings, wants_tor, tor_proxy) = resolve_cloud_tor_settings(
        &cfg,
        door_route,
        provider_def,
        canonical_id,
        input.profile,
        input.live_tor_proxy.clone(),
        input.tor_available,
    )?;

    if door_route == DoorRoute::Chutes && settings.chutes_e2ee_enabled {
        return Err(preserved_dash(
            "Chutes Attested E2EE requires an attested session; Cloak refuses to silently \
             downgrade to standard HTTPS. Turn off Chutes E2EE in Settings or pick another route",
        ));
    }
    if door_route == DoorRoute::Pearl
        && settings.pearl_residency == PearlResidency::EnterpriseCustom
        && !settings
            .pearl_custom_base_url
            .as_deref()
            .is_some_and(|u| validate_custom_base_url(u).is_ok())
    {
        return Err(preserved(
            "Pearl Enterprise Custom residency requires a valid HTTPS base URL in Cloud & Credits \
             before sending.",
        ));
    }
    if model_id.trim().is_empty() || model_id == "cloak-local" {
        match door_route {
            DoorRoute::Near => model_id = DEFAULT_NEAR_MODEL.to_owned(),
            DoorRoute::Phala => model_id = DEFAULT_PHALA_MODEL.to_owned(),
            DoorRoute::Tempo | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey => {
                model_id = BOUNDLESS_DEFAULT_MODEL.to_owned();
            }
            _ => {}
        }
    }

    let mut payload_val = json!({
        "model": model_id,
        "messages": build_openai_messages(None, &[], input.compacted_summary, input.history, input.prompt, &[]),
        "stream": !matches!(
            door_route,
            DoorRoute::OrbioIncognito | DoorRoute::OpenGradientVerified | DoorRoute::Zkapi
        ),
    });
    resolve_effort_for_route(&mut payload_val, input.reasoning_effort, door_route, false);
    if door_route == DoorRoute::BoundlessX402 {
        payload_val["max_tokens"] = json!(1024);
    }
    if door_route == DoorRoute::Venice
        && let Some(obj) = payload_val.as_object_mut()
    {
        obj.insert("stream_options".into(), json!({ "include_usage": true }));
        obj.insert(
            "venice_parameters".into(),
            json!({ "include_venice_system_prompt": false, "enable_web_search": "off" }),
        );
    }
    let raw_body =
        serde_json::to_vec(&payload_val).map_err(|e| format!("Could not encode request: {e}"))?;
    let cloud = Box::new(PendingCloudPayload {
        raw_body,
        model_id,
        settings,
    });
    if door_route == DoorRoute::Surplus && cfg.surplus_uncertain_payment.is_some() {
        return Err(SURPLUS_PAYMENT_UNCERTAIN.into());
    }
    let provider = prepare_cloud_provider(
        &input,
        door_route,
        canonical_id,
        provider_def,
        wants_tor,
        &cloud,
    )?;
    Ok(PreparedAskDispatch::Cloud {
        cloud,
        tor_proxy,
        provider,
    })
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
    pub acquired_route_lock: bool,
    pub promote_comparison_save: bool,
    pub voice: Option<cloak_core::voice::guide::VoicePrompt>,
    pub cancel: ActiveRunCancel,
    pub managed_llama: Arc<ManagedLlamaRuntime>,
}

struct UnsentTurnRestore {
    user_msg_id: u64,
    draft: String,
    attachments: Vec<super::ChatAttachment>,
    pending_agent_notes: Vec<String>,
    acquired_route_lock: bool,
}

#[derive(Clone)]
struct StreamTarget {
    inner: Weak<Mutex<ServiceInner>>,
    thread_id: String,
    run_gen: u64,
    policy_epoch: u64,
    asst_msg_id: u64,
}

struct CompletedTurnReply {
    text: String,
    citations: Vec<String>,
    work_trace: Option<WorkTraceSummary>,
}

impl StreamTarget {
    fn local_ask_mcp(&self, voice: bool) -> LocalAskMcp<'_> {
        LocalAskMcp {
            voice,
            mode: super::ChatMode::Ask,
            thread_id: &self.thread_id,
            run: Some((self.run_gen, self.policy_epoch, self.asst_msg_id)),
        }
    }

    fn complete_turn(
        &self,
        g: &mut ServiceInner,
        receipt: TurnReceipt,
        user_msg: WorkspaceMessage,
        reply: CompletedTurnReply,
        next_state: AgentRunState,
    ) {
        let Some(t) = self.current_thread(&mut g.workspace_agent) else {
            return;
        };
        if let Some(c) = receipt.cost_micros {
            t.estimated_cost_micros = t.estimated_cost_micros.saturating_add(c);
        }
        t.turn_receipts.push(receipt.clone());
        if let Some(trace) = reply.work_trace
            && trace.has_visible_work()
        {
            t.work_traces.insert(self.asst_msg_id, trace);
        }
        let final_asst = t.finish_streaming_message(self.asst_msg_id, reply.text, reply.citations);
        t.run_state = next_state;
        t.updated_at = short_now();
        self.persist_completed(g, user_msg, final_asst, receipt);
    }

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
        let notify = self
            .current_thread(&mut g.workspace_agent)
            .filter(|t| {
                !matches!(
                    t.run_state,
                    AgentRunState::Stopping | AgentRunState::Stopped
                )
            })
            .is_some_and(f);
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
    fn begin_commit(
        &self,
        g: &mut ServiceInner,
        stop: Option<Result<&str, String>>,
        unsent: Option<UnsentTurnRestore>,
    ) -> Result<(), JobState> {
        let ws = &mut g.workspace_agent;
        if ws
            .active_cancels
            .get(&self.thread_id)
            .is_none_or(|c| c.run_gen != self.run_gen)
        {
            return Err(JobState::StopUnconfirmed);
        }
        let cancel = ws.active_cancels.remove(&self.thread_id).unwrap();
        saved_chat::clear_active_run_if_matching(ws, &self.thread_id, self.run_gen);
        if ws.gate_store.is_tombstoned(&self.thread_id)
            || ws
                .thread_by_id(&self.thread_id)
                .is_none_or(|t| t.active_run_generation != self.run_gen)
        {
            return Err(JobState::StopUnconfirmed);
        }
        if cancel.is_cancelled() || stop.is_some() || g.meta.policy_epoch != self.policy_epoch {
            let reason = if cancel.is_cancelled() {
                "Active request stopped."
            } else {
                "Stopped because the security policy changed."
            };
            confirm_run_stopped(g, self, &cancel, stop.unwrap_or(Ok(reason)), unsent);
            return Err(
                if g.workspace_agent
                    .thread_by_id(&self.thread_id)
                    .is_some_and(|t| t.run_state == AgentRunState::Stopped)
                {
                    JobState::Stopped
                } else {
                    JobState::StopUnconfirmed
                },
            );
        }
        Ok(())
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
    near_proof: Option<TurnNearProof>,
    repetition_guard_note: Option<String>,
    masked_count: usize,
    is_local: bool,
}

impl AskCompletion {
    fn cloud(
        text: String,
        observed_model: Option<String>,
        observed_usage: Option<NormalizedTokenUsage>,
        served_host: impl Into<String>,
        verification_override: Option<String>,
    ) -> Self {
        Self {
            text,
            observed_model,
            observed_usage,
            observed_cost_micros: None,
            served_host: Some(served_host.into()),
            verification_override,
            near_proof: None,
            repetition_guard_note: None,
            masked_count: 0,
            is_local: false,
        }
    }
}

enum AskFailure {
    NotSent(String),
    StoppedBeforeSend(&'static str),
    StopUnconfirmed(String),
    MidStream { partial: String, reason: String },
}

impl AskFailure {
    fn preserved(reason: impl std::fmt::Display) -> Self {
        Self::NotSent(format!("{reason} Your draft was preserved."))
    }

    fn interrupted(reason: impl Into<String>) -> Self {
        Self::MidStream {
            partial: String::new(),
            reason: reason.into(),
        }
    }

    fn request(reason: String, sent: bool) -> Self {
        if sent {
            Self::interrupted(reason)
        } else {
            Self::preserved(reason)
        }
    }

    fn local_request(server: &str, error: DoorFailure) -> Self {
        if error.code == "local_unavailable" {
            return Self::NotSent("Local model unavailable. Your question was kept.".into());
        }
        let status = error.status.as_u16();
        let reason = format_local_request_error(server, status, &error.message);
        let pre_send_rejected = matches!(error.code, "non_loopback_rejected" | "route_unavailable")
            || matches!(status, 404 | 409 | 422 | 503);
        Self::request(reason, !pre_send_rejected)
    }

    fn stream(partial: String, reason: String) -> Self {
        Self::MidStream { partial, reason }
    }

    fn into_message(self) -> String {
        match self {
            Self::NotSent(m) | Self::StopUnconfirmed(m) | Self::MidStream { reason: m, .. } => m,
            Self::StoppedBeforeSend(m) => m.to_owned(),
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

    async fn until_stopped_before_send<T>(
        &self,
        request: impl Future<Output = T>,
    ) -> Result<T, AskFailure> {
        tokio::select! {
            biased;
            () = self.wait_cancelled() => Err(AskFailure::StoppedBeforeSend("Stopped before sending.")),
            result = request => Ok(result),
        }
    }
}

fn confirm_run_stopped(
    g: &mut ServiceInner,
    target: &StreamTarget,
    cancel: &ActiveRunCancel,
    outcome: Result<&str, String>,
    unsent: Option<UnsentTurnRestore>,
) {
    let msg_status = if outcome.is_ok() {
        MessageCompletionStatus::Stopped
    } else {
        MessageCompletionStatus::Interrupted
    };
    g.workspace_agent
        .finish_stop(&target.thread_id, target.run_gen, outcome);
    if let Some(t) = g.workspace_agent.thread_mut_by_id(&target.thread_id)
        && t.active_run_generation == target.run_gen
        && matches!(
            t.run_state,
            AgentRunState::Stopped | AgentRunState::Stopping | AgentRunState::NeedsReview { .. }
        )
    {
        t.clear_streaming_flags();
        let has_children = t.has_child_tasks(target.asst_msg_id);
        if !has_children
            && t.thread_generation == cancel.thread_gen
            && t.run_state == AgentRunState::Stopped
            && !t.save.has_tool_attempt(target.run_gen)
            && let Some(restore) = unsent
        {
            if restore_unsent_turn(t, restore) {
                t.log_event("stop", "Your unsent question is in Waiting.");
            }
            t.updated_at = short_now();
            target.finish(g, RunTerminalKind::NotSent);
            return;
        }
        if t.messages.last().is_some_and(|m| {
            m.id == target.asst_msg_id && m.role == "assistant" && m.content.is_empty()
        }) {
            if has_children {
                let label = if msg_status == MessageCompletionStatus::Stopped {
                    "Stopped"
                } else {
                    "Interrupted"
                };
                t.finish_streaming_message(target.asst_msg_id, label.into(), Vec::new());
            } else {
                t.remove_messages_from(target.asst_msg_id);
            }
        }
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

pub(crate) fn spawn_ask_turn(
    bridge: &RuntimeBridge,
    task: AskTurnTask,
    prepared: PreparedAskDispatch,
) {
    drop(bridge.spawn(async move {
        let target = StreamTarget {
            inner: task.inner.clone(),
            thread_id: task.thread_id.clone(),
            run_gen: task.run_gen,
            policy_epoch: task.policy_epoch,
            asst_msg_id: task.asst_msg_id,
        };
        let started = Instant::now();
        let res = if task.cancel.is_cancelled() {
            Err(AskFailure::StoppedBeforeSend("Stopped before sending."))
        } else {
            execute_ask_async(&task, &target, prepared).await
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if let Some((service, thread_id, run_gen)) =
            commit_ask_result(&target, task, elapsed_ms, res)
        {
            let _ = tokio::task::spawn_blocking(move || {
                service
                    .get()
                    .promote_comparison_thread_saved(&thread_id, run_gen);
            })
            .await;
        }
    }));
}

async fn spawn_sender_cancellable(
    bin: PathBuf,
    data_dir: PathBuf,
    tor_socks: Option<std::net::SocketAddr>,
    cancel: &ActiveRunCancel,
) -> Result<Arc<SenderSidecarClient>, AskFailure> {
    // Blocking startup cannot be aborted. Keep this run alive until the child is dropped and reaped.
    let cancelled = Arc::clone(&cancel.cancelled);
    tokio::task::spawn_blocking(move || {
        if cancelled.load(Ordering::Acquire) {
            return Err(AskFailure::NotSent("Stopped.".into()));
        }
        let client = match tor_socks {
            Some(addr) => SenderSidecarClient::spawn_with_tor(&bin, &data_dir, Some(addr)),
            None => SenderSidecarClient::spawn(&bin, &data_dir),
        }
        .map_err(|e| AskFailure::preserved(e.message))?;
        if cancelled.load(Ordering::Acquire) {
            return Err(AskFailure::NotSent("Stopped.".into()));
        }
        Ok(Arc::new(client))
    })
    .await
    .map_err(|_| {
        AskFailure::StopUnconfirmed("Cloak could not confirm that the Sender helper exited.".into())
    })?
}

async fn acquire_sender_cancellable(
    service: &DesktopService,
    bin: Option<PathBuf>,
    data_dir: PathBuf,
    tor_proxy: Option<String>,
    cancel: &ActiveRunCancel,
) -> Result<(Option<TorSocksResolver>, Arc<SenderSidecarClient>), AskFailure> {
    if let Some(proxy) = tor_proxy {
        if let Some(vm) = service.sync_and_get_vm_sender_client() {
            if cancel.is_cancelled() {
                return Err(AskFailure::NotSent("Stopped.".into()));
            }
            return Ok((None, vm));
        }
        let (resolver, tor_addr) =
            resolve_tor_socket_addr(&proxy, "Managed Tor").map_err(AskFailure::preserved)?;
        let bin = bin.ok_or_else(|| {
            AskFailure::preserved(
                "Tor transport requires a running Sealed VM sender or the `cloak-sender` helper.",
            )
        })?;
        let client = spawn_sender_cancellable(bin, data_dir, Some(tor_addr), cancel).await?;
        return Ok((Some(resolver), client));
    }
    let bin = bin.ok_or_else(|| {
        AskFailure::preserved("Direct transport requires the `cloak-sender` helper.")
    })?;
    let client = spawn_sender_cancellable(bin, data_dir, None, cancel).await?;
    Ok((None, client))
}

pub(crate) async fn start_local_model(
    service: &DesktopService,
    runtime: &ManagedLlamaRuntime,
    auto: AutoStartGguf,
    cancel: &ActiveRunCancel,
) -> Result<(String, String), String> {
    // Two chats can plan an auto-start before either has a ready endpoint.
    // Starting again would terminate the first chat's worker.
    let gateway = service.door_rt();
    let starting = gateway.local_model_start.lock().await;
    let active = runtime.status();
    if active.running
        && let Some(url) = active.base_url
    {
        if active.model_id.as_deref() == Some(auto.model_id.as_str()) {
            return Ok((url, active.model_name.unwrap_or(auto.display_name)));
        }
        // Reuse the current worker until all its consumers are finished.
        let busy = {
            let g = service.lock_inner();
            let ws = &g.workspace_agent;
            ws.active_cancels.iter().any(|(id, run)| {
                !Arc::ptr_eq(&run.cancelled, &cancel.cancelled)
                    && ws
                        .thread_by_id(id)
                        .is_some_and(|t| t.selected_route_id == "local")
            })
        };
        if busy {
            return Err(preserved_dash(
                "Finish the other local reply before switching models",
            ));
        }
        let door = service.door_gateway_snapshot();
        if door.running && !door.paused && !service.connected_app_rules().0.is_empty() {
            return Err(preserved_dash(
                "Pause Connected Apps before switching local models",
            ));
        }
        service
            .kv_cache_save_before_model_switch(runtime, &cancel.cancelled)
            .await;
    }
    let mut cfg = ManagedLlamaConfig::new(&auto.model_id, &auto.display_name, auto.weights_path);
    cfg.mmproj_path = auto.mmproj_path;
    if auto.context_tokens > 0 {
        cfg.ctx_size = auto.context_tokens;
    }
    let policy = service.local_inference_policy();
    if policy.lora_unfiltered_enabled
        && let Ok(spec) = find_curated_model(&auto.model_id, None)
        && let Some(adapter) = spec.unfiltered_lora
    {
        let models_dir = default_models_dir(&service.data_dir());
        let status = inspect_adapter_on_disk(&models_dir, adapter.clone());
        if status.installed {
            let verified = verify_adapter(&models_dir, &adapter).map_err(|e| {
                format!(
                    "Unfiltered LoRA '{}' failed integrity check ({e}). Reinstall it in Local \
                     Models -> LoRA & Speculative. Your draft was preserved.",
                    adapter.id
                )
            })?;
            cfg.lora_path = Some(verified);
            cfg.lora_scale = adapter.scale;
        }
    }
    cfg.engram_ssd_streaming = auto.engram_ssd_streaming;
    cfg.sleep_idle = auto.sleep_idle;
    let slot_staging = service.kv_slot_staging_dir_if_allowed();
    let mem_budget = service.lock_inner().governor.snapshot().memory_budget_bytes;
    let data_dir = service.data_dir();
    let cfg = tokio::task::spawn_blocking(move || {
        crate::domains::local_runtime::engines::configure_managed_llama_perf(
            &mut cfg,
            &data_dir,
            policy.speculative_mode,
            slot_staging,
            mem_budget,
        );
        cfg
    })
    .await
    .map_err(|_| "Local model configuration stopped. Your draft was preserved.".to_owned())?;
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
}

fn match_discovered_loopback(
    found: &[cloak_door::local_server::DiscoveredLocalServer],
    requested_display: &str,
    wire_model: &str,
) -> Option<(String, String)> {
    let is_ready = |srv: &cloak_door::local_server::DiscoveredLocalServer| {
        is_discovered_server_ready(&srv.models, srv.health_status.as_deref())
    };
    if let Some(pair) = found.iter().filter(|srv| is_ready(srv)).find_map(|srv| {
        srv.models
            .iter()
            .find(|m| models_match(requested_display, wire_model, m))
            .map(|m| (srv.base_url.clone(), m.clone()))
    }) {
        return Some(pair);
    }
    // oMLX 0.8.8+ resolves per-request LoRA suffixes (`base_model:adapter`) against one resident
    // base model without reloading weights; preserve the exact `:adapter` wire ID when matched.
    let (base_id, adapter) = wire_model.split_once(':')?;
    if base_id.trim().is_empty() || adapter.trim().is_empty() {
        return None;
    }
    found
        .iter()
        .filter(|srv| is_ready(srv))
        .find_map(|srv| {
            let is_omlx_088 = srv.kind.eq_ignore_ascii_case("oMLX")
                && omlx_supports_v088(srv.server_version.as_deref());
            (is_omlx_088 && srv.models.iter().any(|m| models_match(base_id, base_id, m)))
                .then(|| srv.base_url.clone())
        })
        .map(|url| (url, wire_model.to_owned()))
}

async fn discover_loopback_cancellable(
    custom: Option<&[String]>,
    cancel: &ActiveRunCancel,
) -> Result<Vec<cloak_door::local_server::DiscoveredLocalServer>, String> {
    let timeout = Duration::from_millis(800);
    tokio::select! {
        biased;
        () = cancel.wait_cancelled() => Err("Stopped.".into()),
        list = async {
            match custom {
                Some(urls) => discover_loopback_servers_with_custom(timeout, urls).await,
                None => discover_loopback_servers(timeout).await,
            }
        } => Ok(list),
    }
}

fn is_non_chat_only_target(ev: &TargetEvidence) -> bool {
    !ev.advertised_capabilities.is_empty()
        && ev.advertised_capabilities.iter().all(|cap| {
            matches!(
                cap.to_ascii_lowercase().as_str(),
                "embeddings" | "rerank" | "decision"
            )
        })
}

async fn resolve_approved_external_endpoint(
    target: &ApprovedExternalTarget,
    requested_label: &str,
    cancel: &ActiveRunCancel,
) -> Result<(String, String), String> {
    let url = normalize_strict_loopback_origin(&target.url).ok_or_else(|| {
        preserved(format!(
            "Refused non-loopback local server address '{}'.",
            target.url
        ))
    })?;
    let client = LocalLoopbackClient::new(&url)
        .map_err(|e| preserved(format!("Invalid approved local server '{url}': {e}")))?;
    let raw = tokio::select! {
        biased;
        () = cancel.wait_cancelled() => return Err("Stopped.".into()),
        res = tokio::time::timeout(Duration::from_secs(2), client.fetch_models()) => {
            match res {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(LocalServerError::InvalidStatus(503))) => {
                    return Err(preserved_dash(format!(
                        "Approved local server at {url} is still loading or unavailable \
                         (HTTP 503). Wait until the model finishes loading and retry"
                    )));
                }
                Ok(Err(e)) => {
                    return Err(preserved_dash(format!(
                        "Could not reach approved local server at {url} ({e}). \
                         Start it or update Local -> Models -> Local Servers"
                    )));
                }
                Err(_) => {
                    return Err(preserved_dash(format!(
                        "Timed out reading /v1/models from approved local server at {url}. \
                         Check the server in Local -> Models -> Local Servers"
                    )));
                }
            }
        }
    };
    if raw.len() > 2 * 1024 * 1024 {
        return Err(preserved_dash(format!(
            "Approved local server at {url} returned an oversized /v1/models response"
        )));
    }
    let root: Value = serde_json::from_slice(&raw).map_err(|_| {
        preserved_dash(format!(
            "Approved local server at {url} returned unreadable /v1/models JSON"
        ))
    })?;
    let kind = target.kind.as_deref().unwrap_or("Local server");
    let evidence = parse_target_evidence_from_models_list(kind, &url, &root, 0, 0);
    if evidence.is_empty() {
        return Err(preserved_dash(format!(
            "Approved local server at {url} reported no loaded models in /v1/models. \
             Load a model in {kind} and retry"
        )));
    }
    let models: Vec<String> = evidence.iter().map(|e| e.exact_model_id.clone()).collect();
    let format_listing = || {
        let head = models
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if models.len() > 6 {
            format!("{head} (+{} more)", models.len() - 6)
        } else {
            head
        }
    };
    if let Some(wire_model) = &target.explicit_model {
        if let Some(matched) = models.iter().find(|m| *m == wire_model) {
            return Ok((url, matched.clone()));
        }
        let mut matches = models
            .iter()
            .filter(|m| models_match(requested_label, wire_model, m));
        if let Some(matched) = matches.next() {
            if matches.next().is_some() {
                return Err(preserved_dash(
                    "Multiple models match. Select the exact model in Chat",
                ));
            }
            return Ok((url, matched.clone()));
        }
        if let Some((base_id, adapter)) = wire_model.split_once(':')
            && !base_id.trim().is_empty()
            && !adapter.trim().is_empty()
            && models.iter().any(|m| models_match(base_id, base_id, m))
        {
            let looks_omlx = target
                .kind
                .as_deref()
                .is_some_and(|k| k.eq_ignore_ascii_case("oMLX"))
                || root["data"].as_array().is_some_and(|rows| {
                    rows.iter().any(|r| {
                        r["owned_by"]
                            .as_str()
                            .is_some_and(|o| o.eq_ignore_ascii_case("omlx"))
                    })
                });
            if looks_omlx {
                let status = tokio::select! {
                    biased;
                    () = cancel.wait_cancelled() => return Err("Stopped.".into()),
                    st = client.fetch_omlx_status() => st,
                };
                let ver = status
                    .as_ref()
                    .and_then(|s| s.get("version").and_then(Value::as_str))
                    .or_else(|| {
                        root.get("server_version")
                            .or_else(|| root.get("version"))
                            .and_then(Value::as_str)
                    });
                if omlx_supports_v088(ver) {
                    return Ok((url, wire_model.clone()));
                }
            }
        }
        let shown = if requested_label.trim().is_empty() {
            wire_model.as_str()
        } else {
            requested_label.trim()
        };
        return Err(preserved_dash(format!(
            "Approved local server at {url} does not serve '{shown}' (loaded: {}). \
             Select a served model or update Local -> Models -> Local Servers",
            format_listing()
        )));
    }
    let chat_model = evidence
        .iter()
        .find(|ev| {
            ev.advertised_capabilities
                .iter()
                .any(|c| c.eq_ignore_ascii_case("chat"))
        })
        .or_else(|| evidence.iter().find(|ev| !is_non_chat_only_target(ev)));
    if let Some(ev) = chat_model {
        return Ok((url, ev.exact_model_id.clone()));
    }
    Err(preserved_dash(format!(
        "Approved local server at {url} has no chat-capable models loaded (found: {}). \
         Load a chat model in {kind} and retry",
        format_listing()
    )))
}

async fn discover_matching_builtin_loopback(
    disc: &LocalLoopbackDiscover,
    wire_model: &str,
    custom_endpoints: &[String],
    cancel: &ActiveRunCancel,
) -> Result<(String, String), String> {
    let mut custom: Vec<String> = disc.managed_url.iter().cloned().collect();
    for url in custom_endpoints {
        if !custom.contains(url) {
            custom.push(url.clone());
        }
    }
    let found = discover_loopback_cancellable(Some(&custom), cancel).await?;
    if let Some(pair) = match_discovered_loopback(&found, &disc.display_name, wire_model) {
        return Ok(pair);
    }
    let fallback_hint = if disc.fallback_gguf_names.is_empty() {
        String::new()
    } else {
        format!(
            ", or select an installed built-in GGUF model that auto-starts automatically ({})",
            disc.fallback_gguf_names.join(", ")
        )
    };
    Err(preserved_dash(format!(
        "Local model '{}' uses '{}' and is not running on 127.0.0.1 yet. \
         Start it in Local -> Models -> Local Servers (mlx-serve or oMLX){fallback_hint}",
        disc.display_name, disc.engine
    )))
}

async fn discover_matching_external_loopback(
    requested_display: &str,
    wire_model: &str,
    custom_endpoints: &[String],
    cancel: &ActiveRunCancel,
) -> Result<(String, String), String> {
    let custom = (!custom_endpoints.is_empty()).then_some(custom_endpoints);
    let found = discover_loopback_cancellable(custom, cancel).await?;
    if found.is_empty() {
        return Err(concat!(
            "No local OpenAI-compatible server found on 127.0.0.1 ",
            "(Ollama, llama-server, mlx-serve, muse-inference, or another configured local server). Your draft was preserved."
        )
        .into());
    }
    let ready: Vec<_> = found
        .iter()
        .filter(|s| is_discovered_server_ready(&s.models, s.health_status.as_deref()))
        .collect();
    if ready.is_empty() {
        let pending = found
            .iter()
            .map(|s| {
                let st = s.health_status.as_deref().unwrap_or("loading");
                format!("{} at {} ({st})", s.kind, s.base_url)
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(preserved_dash(format!(
            "Local server is not ready for dispatch yet ({pending}). \
             Wait until /v1/models lists a loaded model and retry"
        )));
    }
    let ready_listing = || {
        ready
            .iter()
            .map(|s| format!("{} [{}]", s.base_url, s.models.join(", ")))
            .collect::<Vec<_>>()
            .join("; ")
    };
    if is_placeholder_local_model(wire_model) {
        return Err(preserved_dash(format!(
            "No external server is approved for routing yet (found: {}). \
             Approve an endpoint in Local -> Models -> Local Servers or select a served model",
            ready_listing()
        )));
    }
    if let Some(pair) = match_discovered_loopback(&found, requested_display, wire_model) {
        return Ok(pair);
    }
    let listing = ready_listing();
    Err(preserved_dash(format!(
        "No external loopback server serves '{requested_display}' (found: {listing}). \
         Select a served model"
    )))
}

#[derive(Default)]
struct StreamDrainMeta {
    upstream_request_id: Option<String>,
    served_host: Option<String>,
    usage: Option<NormalizedTokenUsage>,
    had_reasoning: bool,
}

struct StreamDrainError {
    failure: AskFailure,
    error_code: Option<String>,
    cancelled: bool,
    partial: bool,
    meta: StreamDrainMeta,
}

async fn drain_stream_events(
    target: &StreamTarget,
    rx: mpsc::Receiver<StreamEvent>,
    cancel: &ActiveRunCancel,
    provider: &str,
    is_local: bool,
) -> Result<AskCompletion, AskFailure> {
    drain_stream_events_detailed(target, rx, cancel, provider, is_local)
        .await
        .map(|(done, _)| done)
        .map_err(|e| e.failure)
}

async fn drain_stream_events_detailed(
    target: &StreamTarget,
    mut rx: mpsc::Receiver<StreamEvent>,
    cancel: &ActiveRunCancel,
    provider: &str,
    is_local: bool,
) -> Result<(AskCompletion, StreamDrainMeta), Box<StreamDrainError>> {
    let mut meta = StreamDrainMeta::default();
    let (mut full, mut cost, mut obs_model, mut saw_completed) = (String::new(), None, None, false);
    loop {
        let next = if cancel.is_cancelled() {
            Err(AskFailure::NotSent("Stopped.".into()))
        } else {
            cancel.until_stopped(rx.recv()).await
        };
        let ev = match next {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(failure) => {
                return Err(Box::new(StreamDrainError {
                    partial: !full.is_empty() || meta.had_reasoning,
                    failure: if full.is_empty() {
                        failure
                    } else {
                        AskFailure::stream(full, "Stopped.".into())
                    },
                    error_code: None,
                    cancelled: true,
                    meta,
                }));
            }
        };
        match ev {
            StreamEvent::Started {
                upstream_request_id,
                served_host,
                model_version,
            } => {
                meta.upstream_request_id = upstream_request_id;
                if !served_host.is_empty() {
                    meta.served_host = Some(served_host);
                }
                obs_model = model_version.filter(|m| !m.trim().is_empty()).or(obs_model);
            }
            StreamEvent::TextDelta { text } => {
                full.push_str(&text);
                append_stream_delta(target, &text);
            }
            StreamEvent::ReasoningDelta { text } => {
                meta.had_reasoning |= !text.is_empty();
            }
            StreamEvent::UsageUpdate { usage: u, cost: c } => {
                meta.usage = Some(u);
                cost = c.and_then(|v| v.total_compute_micro_usd());
            }
            StreamEvent::Completed {
                usage: u, cost: c, ..
            } => {
                saw_completed = true;
                meta.usage = u.or(meta.usage);
                cost = c.and_then(|v| v.total_compute_micro_usd()).or(cost);
            }
            StreamEvent::Failed { code, message } => {
                return Err(Box::new(StreamDrainError {
                    partial: !full.is_empty() || meta.had_reasoning,
                    failure: AskFailure::stream(full, message),
                    error_code: Some(code),
                    cancelled: false,
                    meta,
                }));
            }
            _ => {}
        }
    }
    if !saw_completed {
        let partial = !full.is_empty() || meta.had_reasoning;
        return Err(Box::new(StreamDrainError {
            failure: AskFailure::stream(
                full,
                format!("{provider} ended the reply before finishing."),
            ),
            error_code: Some("stream_unfinished".into()),
            cancelled: false,
            partial,
            meta,
        }));
    }
    if full.trim().is_empty() {
        return Err(Box::new(StreamDrainError {
            failure: AskFailure::interrupted(format!("{provider} returned an empty reply.")),
            error_code: None,
            cancelled: false,
            partial: meta.had_reasoning,
            meta,
        }));
    }
    let done = AskCompletion {
        text: full,
        observed_model: obs_model,
        observed_usage: meta.usage.clone(),
        observed_cost_micros: if is_local { Some(0) } else { cost },
        served_host: meta.served_host.clone(),
        verification_override: None,
        near_proof: None,
        repetition_guard_note: None,
        masked_count: 0,
        is_local,
    };
    Ok((done, meta))
}

fn is_pearl_pre_charge_code(code: &str) -> bool {
    matches!(
        code,
        "pearl_not_configured"
            | "pearl_unauthorized"
            | "pearl_credit_exhausted"
            | "pearl_residency_mismatch"
            | "pearl_profile_blocked"
            | "pearl_model_not_found"
            | "pearl_bad_request"
            | "pearl_rate_limited"
            | "pearl_spend_cap_exceeded"
            | "pearl_concurrency_limit"
            | "pearl_tor_required"
            | "pearl_redirect_refused"
            | "pearl_schema_invalid"
            | "pearl_unsupported_control"
            | "network_gate_blocked"
    )
}

struct PearlChatTurn {
    guard: PearlReservationGuard,
    profile: PearlConnectionProfile,
    catalog_state: PearlPersistedState,
    model_id: String,
}

impl PearlChatTurn {
    fn reserve(
        data_dir: &Path,
        cloud: &ProtectedCloudPayload,
        via_tor: bool,
    ) -> Result<Self, AskFailure> {
        let catalog_state = load_pearl_state(data_dir);
        let profile = PearlConnectionProfile {
            residency: cloud.settings.pearl_residency,
            custom_base_url: cloud.settings.pearl_custom_base_url.clone(),
            via_tor,
            ..catalog_state.profile.clone()
        };
        let est_prompt = (cloud.masked_body.len() / 4).max(1) as u64;
        let estimated =
            estimate_pearl_turn_micro_usd(&catalog_state, &cloud.model_id, est_prompt, 1_024)
                .unwrap_or(50_000);
        let mut guard =
            PearlReservationGuard::reserve(data_dir, estimated).map_err(AskFailure::preserved)?;
        guard.set_privacy_masked_count(cloud.masked_count.min(u32::MAX as usize) as u32);
        Ok(Self {
            guard,
            profile,
            catalog_state,
            model_id: cloud.model_id.clone(),
        })
    }

    fn settle(
        mut self,
        meta: &StreamDrainMeta,
        status: &str,
        partial: bool,
        stopped: bool,
        summary: &str,
    ) -> Result<Option<u64>, String> {
        let estimated_micro_usd = meta.usage.as_ref().and_then(|u| {
            estimate_pearl_turn_micro_usd(
                &self.catalog_state,
                &self.model_id,
                u.prompt_tokens.unwrap_or(0),
                u.completion_tokens.unwrap_or(0),
            )
        });
        let host = meta
            .served_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut receipt = PearlUsageReceipt::new_redacted(
            &self.profile,
            PearlReceiptInput {
                endpoint_host: host.unwrap_or("inference.pearlresearch.ai"),
                model_id: &self.model_id,
                upstream_request_id: meta.upstream_request_id.as_deref(),
                usage: meta.usage.as_ref(),
                estimated_micro_usd,
                status,
                partial_stream: partial,
                client_stopped: stopped,
                raw_summary: summary,
                ..Default::default()
            },
        );
        if host.is_none()
            && let Some(h) =
                receipt.expected_residency_host(self.profile.custom_base_url.as_deref())
        {
            receipt.endpoint_host = h;
        }
        self.guard
            .settle_with_receipt(receipt)
            .map_err(|e| format!("Could not persist Pearl spending receipt: {e}"))?;
        Ok(estimated_micro_usd)
    }

    fn finish_error(
        self,
        meta: &StreamDrainMeta,
        code: Option<&str>,
        partial: bool,
        cancelled: bool,
        summary: &str,
    ) -> Result<(), String> {
        if !cancelled && !partial && code.is_some_and(is_pearl_pre_charge_code) {
            return self.release_pre_charge();
        }
        let status = if cancelled {
            "client_stopped"
        } else if partial {
            "partial_stream"
        } else {
            "failed"
        };
        self.settle(meta, status, partial, cancelled, summary)
            .map(|_| ())
    }

    fn release_pre_charge(mut self) -> Result<(), String> {
        self.guard
            .release_pre_charge()
            .map(|_| ())
            .map_err(|e| format!("Could not release Pearl spending reservation: {e}"))
    }
}

fn build_turn_near_proof(
    proof: &NearAttestationProof,
    sig: Option<&NearResponseSignature>,
) -> TurnNearProof {
    let mut out = TurnNearProof {
        passed_at: proof.passed_at,
        model_servers: proof.model_servers,
        gpus: proof.gpus,
        model_key: proof.model_key.clone(),
        gateway_tls_key_sha256: proof.gateway_tls_key_sha256.clone(),
        hybrid_pqc: proof.hybrid_pqc,
        signature_verified: false,
        signer_kind: None,
        signing_algo: None,
        signing_address: None,
        request_hash: None,
        response_hash: None,
        signature_detail: None,
    };
    match sig {
        Some(NearResponseSignature::Verified {
            kind,
            signing_algo,
            signing_address,
            request_hash,
            response_hash,
            ..
        }) => {
            out.signature_verified = true;
            out.signer_kind = Some(
                match kind {
                    NearSigner::ModelServer => "model_server",
                    NearSigner::Gateway => "gateway",
                }
                .to_owned(),
            );
            out.signing_algo = Some(signing_algo.clone());
            out.signing_address = Some(signing_address.clone());
            out.request_hash = Some(request_hash.clone());
            out.response_hash = Some(response_hash.clone());
        }
        Some(NearResponseSignature::Unavailable { detail, .. }) => {
            out.signature_detail = Some(detail.clone());
        }
        None => {}
    }
    out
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
            return Err(AskFailure::interrupted(format!(
                "{provider} returned an empty reply."
            )));
        }
        Ok(text)
    }

    fn chat_json_reply(
        self,
        provider: &str,
        host: &str,
        bytes: &[u8],
        summary: String,
        preserved_on_bad_json: bool,
    ) -> Result<AskCompletion, AskFailure> {
        let parsed: Value = serde_json::from_slice(bytes).map_err(|_| {
            let msg = format!("{provider} returned unreadable JSON.");
            if preserved_on_bad_json {
                AskFailure::preserved(msg)
            } else {
                AskFailure::interrupted(msg)
            }
        })?;
        let raw = parsed
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(AskCompletion::cloud(
            self.restored_text(provider, raw)?,
            reply_model(&parsed),
            parsed.get("usage").map(reply_usage),
            host,
            Some(summary),
        ))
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
        Ok(AskCompletion::cloud(
            self.restored_text(provider, &res.text)?,
            Some(res.receipt.model),
            res.body
                .get("usage")
                .filter(|u| u.is_object())
                .map(reply_usage),
            host,
            Some(format!(
                "OpenGradient {protocol} TEE verified ({}){tor_note}",
                res.receipt.tee_id
            )),
        ))
    }
}

async fn execute_ask_async(
    task: &AskTurnTask,
    target: &StreamTarget,
    prepared: PreparedAskDispatch,
) -> Result<AskCompletion, AskFailure> {
    use cloak_door::context_api::discovery::guide;
    let service = task.service.get();
    let data_dir = task.data_dir.as_path();
    let cancel = &task.cancel;
    let managed_llama = &task.managed_llama;
    let (question, choosing) = match &task.voice {
        Some(voice) if voice.menu.is_some() => (None, true),
        Some(_) => (Some(task.user_msg.content.as_str()), false),
        None => (None, false),
    };
    let activity = |message: String| set_thread_activity(target, message, 2);
    let spend_sink = || {
        service.door_spend_sink().ok_or_else(|| {
            AskFailure::preserved(
                "Spend ledger is unavailable; retry once Cloak finishes initializing.",
            )
        })
    };
    let (pending, tor_proxy, provider) = match prepared {
        PreparedAskDispatch::LocalLoopback {
            endpoint,
            mut messages,
            reasoning_effort,
            direct_reply,
            has_video_media,
            has_mixed_video_and_image,
            approved_server_kind,
        } => {
            let (resolved_url, model_id, upstream) = endpoint
                .open_async(service, target, managed_llama, cancel)
                .await
                .map_err(|e| match e {
                    Ok(stop_msg) => AskFailure::StoppedBeforeSend(stop_msg),
                    Err(msg) => AskFailure::NotSent(msg),
                })?;
            if has_video_media
                && !approved_server_kind
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case("muse-inference"))
            {
                let models_raw = cancel
                    .until_stopped_before_send(upstream.list_models(DoorRoute::Local))
                    .await?
                    .map_err(|e| {
                        AskFailure::preserved(format!(
                            "Could not verify local video support at {resolved_url} ({}).",
                            e.message
                        ))
                    })?;
                let rows = serde_json::from_slice::<Value>(&models_raw)
                    .ok()
                    .and_then(|v| v["data"].as_array().cloned())
                    .unwrap_or_default();
                let has_owner = |owner: &str| {
                    rows.iter().any(|row| {
                        row["owned_by"]
                            .as_str()
                            .is_some_and(|o| o.eq_ignore_ascii_case(owner))
                    })
                };
                if has_owner("omlx") {
                    if has_mixed_video_and_image {
                        return Err(AskFailure::preserved(
                            "oMLX 0.8.8 does not support mixing MP4 video with images in the \
                             same request. Remove the image or send them in separate turns.",
                        ));
                    }
                    if let Ok(loopback_client) = LocalLoopbackClient::new(&resolved_url)
                        && let Some(status) = cancel
                            .until_stopped_before_send(loopback_client.fetch_omlx_status())
                            .await?
                        && let Some(ver) = status.get("version").and_then(Value::as_str)
                        && !omlx_supports_v088(Some(ver))
                    {
                        return Err(AskFailure::preserved(format!(
                            "Connected oMLX at {resolved_url} is v{ver}; local MP4 video requires \
                             oMLX v0.8.8+ (or muse-inference). Upgrade oMLX before sending."
                        )));
                    }
                    let base_model = model_id.split(':').next().unwrap_or(&model_id);
                    if let Some(mt) = rows
                        .iter()
                        .find(|r| {
                            r["id"].as_str().is_some_and(|id| {
                                id.eq_ignore_ascii_case(&model_id)
                                    || id.eq_ignore_ascii_case(base_model)
                            })
                        })
                        .and_then(|r| r["model_type"].as_str())
                        .filter(|s| !s.trim().is_empty())
                        && !is_omlx_native_video_model_type(mt)
                    {
                        return Err(AskFailure::preserved(format!(
                            "Model '{model_id}' on oMLX reports model_type '{mt}', which does \
                             not support native inline video. Use Muse Glimmer 1.5, Qwen4, or \
                             Qwen3.5/3.6/3.8 on oMLX 0.8.8+."
                        )));
                    }
                } else if !has_owner("executorch") {
                    return Err(AskFailure::preserved(format!(
                        "Local MP4 video decoding requires muse-inference (ExecuTorch) or \
                         oMLX 0.8.8+ on 127.0.0.1, but {resolved_url} is serving another \
                         runtime. Start or approve one in Local -> Local Servers."
                    )));
                }
            }
            if cancel.is_cancelled() {
                return Err(AskFailure::StoppedBeforeSend("Stopped before sending."));
            }
            if !endpoint.is_external() {
                service
                    .kv_cache_prepare_managed_llama_slot(
                        managed_llama,
                        &resolved_url,
                        &target.thread_id,
                        &cancel.cancelled,
                    )
                    .await;
            }
            // A menu reply can only name a visible control. It never starts a tool round.
            let ask = target.local_ask_mcp(task.voice.is_some());
            let mut mcp_tools = if choosing {
                Vec::new()
            } else {
                service.workspace_mcp_tools(Some(ask)).tools
            };
            if endpoint.is_private_managed_local()
                && let Some(note) = question
                    .and_then(|q| guide::guidance(q, mcp_tools.iter().map(|t| t.definition())))
            {
                mcp_tools.clear();
                if let Some(msg) = messages.first_mut().filter(|m| m["role"] == "system") {
                    msg["content"] = json!(format!(
                        "{}{note}",
                        msg["content"].as_str().unwrap_or_default()
                    ));
                } else {
                    messages.insert(0, json!({"role":"system","content":note}));
                }
            }
            let msg_count = messages.len();
            if !mcp_tools.is_empty() {
                let done = run_local_external_mcp_tool_loop(
                    service,
                    target,
                    &upstream,
                    LocalMcpEndpoint {
                        ask,
                        resolved_url: &resolved_url,
                        model_id: &model_id,
                        is_local_builtin: !endpoint.is_external(),
                        direct_reply,
                        reasoning_effort,
                    },
                    messages,
                    mcp_tools,
                    cancel,
                )
                .await?;
                if !endpoint.is_external() {
                    let ctx_chars = done
                        .text
                        .len()
                        .saturating_add(msg_count.saturating_mul(256));
                    service.kv_cache_schedule_save_managed_llama_slot(
                        managed_llama,
                        &resolved_url,
                        &target.thread_id,
                        ctx_chars,
                        msg_count,
                    );
                }
                return Ok(done);
            }
            let mut request = json!({
                "model": model_id,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            if task.voice.is_some() && endpoint.is_private_managed_local() {
                request["temperature"] = json!(0.0);
            }
            let raw_body =
                serde_json::to_vec(&request).map_err(|e| AskFailure::NotSent(e.to_string()))?;
            let body = local_ask_body(
                service,
                &raw_body,
                direct_reply && !endpoint.is_external(),
                reasoning_effort,
            );
            activity(if has_video_media {
                format!("Decoding local MP4 video with {model_id}...")
            } else {
                format!("Streaming from {model_id}...")
            });
            let rx = cancel
                .until_stopped(upstream.complete_stream(DoorRoute::Local, body, "", None))
                .await?
                .map_err(|e| AskFailure::local_request(&resolved_url, e))?;
            let mut done = drain_stream_events(
                target,
                rx,
                cancel,
                "The local model",
                !endpoint.is_external(),
            )
            .await?;
            done.repetition_guard_note =
                guard_and_log_local_reply(service, target, &mut done.text, false);
            done.served_host = Some(local_served_host(&resolved_url, !endpoint.is_external()));
            if !endpoint.is_external() {
                let ctx_chars = raw_body.len().saturating_add(done.text.len());
                service.kv_cache_schedule_save_managed_llama_slot(
                    managed_llama,
                    &resolved_url,
                    &target.thread_id,
                    ctx_chars,
                    msg_count,
                );
            }
            return Ok(done);
        }
        PreparedAskDispatch::AppleFoundation {
            helper_path,
            mut instructions,
            prompt,
            ..
        } => {
            if let Some(note) = question.and_then(|q| guide::guidance(q, std::iter::empty())) {
                instructions.push_str(&note);
            }
            activity(format!(
                "Answering on this Mac with {}...",
                cloak_platform::APPLE_FOUNDATION_DISPLAY_LABEL
            ));
            let text = crate::domains::local_access::run_apple_foundation_answer(
                &helper_path,
                &instructions,
                &prompt,
                cancel,
                |delta| append_stream_delta(target, delta),
            )
            .await
            .map_err(|(emitted, reason)| {
                if cancel.is_cancelled() && !emitted {
                    AskFailure::StoppedBeforeSend("Stopped.")
                } else if emitted {
                    AskFailure::interrupted(reason)
                } else {
                    AskFailure::preserved(reason)
                }
            })?;
            return Ok(AskCompletion {
                text,
                observed_model: Some(cloak_platform::APPLE_FOUNDATION_DISPLAY_LABEL.to_owned()),
                observed_usage: None,
                observed_cost_micros: None,
                served_host: Some("This Mac (Apple Intelligence)".to_owned()),
                verification_override: None,
                near_proof: None,
                repetition_guard_note: None,
                masked_count: 0,
                is_local: true,
            });
        }
        PreparedAskDispatch::Cloud {
            cloud,
            tor_proxy,
            provider,
        } => (*cloud, tor_proxy, provider),
    };

    if cancel.is_cancelled() {
        return Err(AskFailure::StoppedBeforeSend("Stopped before sending."));
    }
    let (protected, redaction_map) = cancel
        .until_stopped_before_send(service.protect_cloud_body(pending.raw_body))
        .await?
        .map_err(|e| AskFailure::preserved(e.message))?;
    if let Some(reason) = protected.degraded_privacy_reason {
        target.with_live_thread(|t| {
            t.log_event(
                "privacy_shield",
                format!("Privacy Shield used regex-only masking: {reason}"),
            );
            false
        });
    }
    let masked_count = protected.masked_count;
    let cloud = ProtectedCloudPayload {
        masked_body: protected.data,
        redaction_map,
        masked_count,
        model_id: pending.model_id,
        settings: pending.settings,
    };

    let mask_label = match &provider {
        CloudAskProvider::Compat { .. } => "cloud send",
        CloudAskProvider::Venice { .. } => "Venice send",
        CloudAskProvider::Attested { is_near: true, .. } => "NEAR TEE send",
        CloudAskProvider::Attested { is_near: false, .. } => "Phala TEE send",
        CloudAskProvider::Surplus { .. } => "Surplus send",
        CloudAskProvider::OrbioIncognito { .. } => "Orbio Incognito send",
        CloudAskProvider::OpenGradient {
            auth: OpenGradientAskAuth::Private { .. },
            ..
        } => "OpenGradient Private send",
        CloudAskProvider::OpenGradient {
            auth: OpenGradientAskAuth::Verified { .. },
            ..
        } => "OpenGradient Verified send",
        CloudAskProvider::Boundless => "Boundless send",
        CloudAskProvider::BoundlessTempo { .. } => "Boundless Tempo send",
        CloudAskProvider::Zkapi => "zkAPI Anon Inference send",
    };
    log_mask_if_any(target, cloud.masked_count, mask_label);
    let via_tor = tor_proxy.is_some();
    let tor_tag = if via_tor { " · Tor" } else { "" };

    let mut completion = match provider {
        CloudAskProvider::Compat { door_route, auth } => {
            let api_key = match auth {
                CloudCompatAuth::None => String::new(),
                CloudCompatAuth::ApiKey(k) => k,
                CloudCompatAuth::OrbioOAuth {
                    profile,
                    fallback_api_key,
                } => {
                    let orbio = OrbioService::shared(data_dir.to_path_buf());
                    if let Some(proxy) = tor_proxy.clone() {
                        orbio.set_tor_socks_proxy(Some(proxy));
                    }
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
            let (_tor_guard, transport) =
                build_compat_transport(tor_proxy).map_err(|e| AskFailure::preserved(e.message))?;
            let route_note = if via_tor { " via Tor" } else { "" };
            activity(format!("Streaming from {}{route_note}...", cloud.model_id));
            let mut pearl_turn = if door_route == DoorRoute::Pearl {
                Some(PearlChatTurn::reserve(data_dir, &cloud, via_tor)?)
            } else {
                None
            };
            if let Some(p) = pearl_turn.as_mut() {
                p.guard.mark_sent();
            }
            let rx = match cancel
                .until_stopped(compat_stream_preflighted(
                    door_route,
                    Some(data_dir),
                    &cloud.settings,
                    &api_key,
                    cloud.masked_body,
                    Some(cloud.redaction_map),
                    transport,
                ))
                .await
            {
                Ok(Ok(rx)) => rx,
                Err(failure) => {
                    if let Some(p) = pearl_turn.take()
                        && let Err(persist_err) = p.finish_error(
                            &StreamDrainMeta::default(),
                            None,
                            false,
                            true,
                            "Chat stopped before stream start",
                        )
                    {
                        record_payment_persist_audit(service, "pearl_persist_failed", &persist_err);
                    }
                    return Err(failure);
                }
                Ok(Err(e)) => {
                    let mut message = e.message;
                    if let Some(p) = pearl_turn.take()
                        && let Err(persist_err) = p.finish_error(
                            &StreamDrainMeta::default(),
                            Some(e.code),
                            false,
                            false,
                            &format!("Chat failed: {message}"),
                        )
                    {
                        record_payment_persist_audit(service, "pearl_persist_failed", &persist_err);
                        message = format!("{message} ({persist_err})");
                    }
                    return Err(AskFailure::request(
                        message,
                        !is_pearl_pre_charge_code(e.code),
                    ));
                }
            };
            let (mut done, meta) =
                match drain_stream_events_detailed(target, rx, cancel, "Cloud provider", false)
                    .await
                {
                    Ok(result) => result,
                    Err(err) => {
                        if let Some(p) = pearl_turn.take()
                            && let Err(persist_err) = {
                                let summary = if err.cancelled {
                                    "Chat stream stopped"
                                } else {
                                    "Chat stream failed"
                                };
                                p.finish_error(
                                    &err.meta,
                                    err.error_code.as_deref(),
                                    err.partial,
                                    err.cancelled,
                                    summary,
                                )
                            }
                        {
                            record_payment_persist_audit(
                                service,
                                "pearl_persist_failed",
                                &persist_err,
                            );
                        }
                        return Err(err.failure);
                    }
                };
            if let Some(p) = pearl_turn.take() {
                let est = match p.settle(
                    &meta,
                    "completed",
                    false,
                    false,
                    &format!("Chat via Pearl {}", cloud.settings.pearl_residency.label()),
                ) {
                    Ok(est) => est,
                    Err(persist_err) => {
                        record_payment_persist_audit(service, "pearl_persist_failed", &persist_err);
                        return Err(AskFailure::MidStream {
                            partial: done.text,
                            reason: persist_err,
                        });
                    }
                };
                if done.observed_cost_micros.is_none() {
                    done.observed_cost_micros = est;
                }
            }
            if via_tor {
                let host = done
                    .served_host
                    .as_deref()
                    .unwrap_or(door_route.destination_host());
                done.verification_override = Some(format!("Routed via Tor to {host}"));
            }
            Ok(done)
        }
        CloudAskProvider::Venice { auth, sender_bin } => {
            let (_tor_guard, sender) = acquire_sender_cancellable(
                service,
                sender_bin,
                data_dir.to_path_buf(),
                tor_proxy,
                cancel,
            )
            .await?;
            let client = VeniceClient::new(Arc::clone(&sender), fresh_64_hex_identity(), via_tor);
            let key_opt = match &auth {
                VeniceAskAuth::Key(k) => Some(k.as_str()),
                VeniceAskAuth::Wallet(_) => None,
            };
            cancel
                .until_stopped(client.verify_chat_before_dispatch(
                    key_opt,
                    &cloud.model_id,
                    &cloud.settings,
                    cloud.masked_body.len(),
                ))
                .await?
                .map_err(|e| AskFailure::preserved(e.message))?;
            let unscrubber = Arc::new(Mutex::new(StreamingUnscrubber::new(cloud.redaction_map)));
            let streamed = Arc::new(Mutex::new(String::new()));
            let (s_cb, u_cb, t_cb, c_cb) = (
                Arc::clone(&streamed),
                Arc::clone(&unscrubber),
                target.clone(),
                Arc::clone(&cancel.cancelled),
            );
            let route_note = if via_tor { " via Tor" } else { "" };
            activity(format!(
                "Streaming from Venice ({}{route_note})...",
                cloud.model_id
            ));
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
                AskFailure::stream(
                    streamed.lock().map(|s| s.clone()).unwrap_or_default(),
                    message,
                )
            };
            let reply = match auth {
                VeniceAskAuth::Key(api_key) => cancel
                    .until_stopped(client.stream_chat_completions(
                        &api_key,
                        &cloud.model_id,
                        &cloud.masked_body,
                        on_chunk,
                    ))
                    .await?
                    .map_err(|e| match e.code {
                        "venice_unavailable"
                        | "venice_api_key_missing"
                        | "venice_unauthorized"
                        | "insufficient_funds"
                        | "model_not_found" => AskFailure::preserved(e.message),
                        _ => stream_error(e.message),
                    })?,
                VeniceAskAuth::Wallet(address) => {
                    let wallet = || {
                        live_cloud_wallet(service, data_dir, WalletKind::Venice)
                            .filter(|(addr, _)| addr.eq_ignore_ascii_case(&address))
                            .ok_or_else(|| {
                                AskFailure::preserved(
                                    "Venice wallet changed. Review the request again.",
                                )
                            })
                    };
                    let (_, key) = wallet()?;
                    let chat_url = client.chat_url();
                    let sign_in = cancel
                        .until_stopped(sender.venice_sign_in(&key, &address, &chat_url))
                        .await?
                        .map_err(|st| AskFailure::preserved(st.kind.words(via_tor)))?;
                    wallet()?;
                    cancel
                        .until_stopped(client.stream_wallet_chat_completions(
                            &sign_in,
                            &cloud.model_id,
                            &cloud.masked_body,
                            on_chunk,
                        ))
                        .await?
                        .map_err(|st| {
                            if st.sent {
                                stream_error(st.kind.words(via_tor).to_owned())
                            } else {
                                AskFailure::preserved(st.kind.words(via_tor))
                            }
                        })?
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
            let mut completion = AskCompletion::cloud(
                text,
                None,
                reply.normalized_usage.or_else(|| {
                    reply
                        .tokens
                        .and_then(|t| observed_tokens(Some(t.input), Some(t.output)))
                }),
                "api.venice.ai",
                via_tor.then(|| "Routed via Tor to api.venice.ai".into()),
            );
            completion.observed_cost_micros = reply.cost.and_then(|c| c.total_compute_micro_usd());
            Ok(completion)
        }
        CloudAskProvider::Attested {
            is_near,
            api_key,
            sidecar_path,
        } => {
            let (provider_name, host) = if is_near {
                ("NEAR", "cloud-api.near.ai")
            } else {
                ("Phala", "inference.phala.com")
            };
            let (_tor_guard, near_route, route_note) = attestation_route(tor_proxy)?;
            let client = NearSidecarClient::new(sidecar_path);
            let with_tags = |mut s: String, verified: Option<bool>| {
                if near_route.via_tor() {
                    s.push_str(" · Tor");
                }
                if let Some(ok) = verified {
                    s.push_str(if ok {
                        " · Signed"
                    } else {
                        " · Unverified sig"
                    });
                }
                s
            };
            if is_near && !cloud.settings.near_require_signature {
                activity(format!(
                    "Streaming NEAR E2EE v4 · Unverified until complete ({}{route_note})...",
                    cloud.model_id
                ));
                let handle = cancel
                    .until_stopped(client.ask_stream(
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
                    .map_err(|s| AskFailure::request(s.failure.message, s.sent))?;
                let mut done =
                    drain_stream_events(target, handle.rx, cancel, "NEAR", false).await?;
                match cancel.until_stopped(handle.outcome).await? {
                    Ok(Ok(meta)) => {
                        let tp = build_turn_near_proof(&meta.proof, Some(&meta.signature));
                        done.verification_override =
                            Some(with_tags(meta.proof.summary(), Some(tp.signature_verified)));
                        done.near_proof = Some(tp);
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
            } else {
                let wait_msg = if is_near {
                    format!(
                        "Verifying NEAR TEE & Ed25519 signature before display ({}{route_note})...",
                        cloud.model_id
                    )
                } else {
                    format!(
                        "Verifying {provider_name} TEE for {}{route_note}...",
                        cloud.model_id
                    )
                };
                activity(wait_msg);
                let (summary_raw, reply_bytes, near_proof) = if is_near {
                    let res = cancel
                        .until_stopped(client.ask(
                            &cloud.model_id,
                            &api_key,
                            &cloud.masked_body,
                            near_route,
                            cloud.settings.proof_age_secs,
                            cloud.settings.near_require_pq,
                            true,
                        ))
                        .await?
                        .map_err(|s| AskFailure::request(s.failure.message, s.sent))?;
                    let tp = build_turn_near_proof(&res.proof, Some(&res.signature));
                    (res.proof.summary(), res.reply_bytes, Some(tp))
                } else {
                    let res = cancel
                        .until_stopped(client.phala_ask(
                            &api_key,
                            &cloud.masked_body,
                            near_route,
                            cloud.settings.proof_age_secs,
                        ))
                        .await?
                        .map_err(|s| AskFailure::request(s.failure.message, s.sent))?;
                    (res.proof.summary(), res.reply_bytes, None)
                };
                let summary = with_tags(
                    summary_raw,
                    is_near.then(|| near_proof.as_ref().is_some_and(|p| p.signature_verified)),
                );
                let mut completion =
                    cloud.chat_json_reply(provider_name, host, &reply_bytes, summary, false)?;
                if !is_near {
                    // Omitted/null `usage.cost` on Phala (#957) stays `None` (unknown), never `$0`.
                    completion.observed_cost_micros = serde_json::from_slice::<Value>(&reply_bytes)
                        .ok()
                        .and_then(|v| cloak_core::cloud_usage::extract_reported_cost_micro_usd(&v));
                }
                completion.near_proof = near_proof;
                Ok(completion)
            }
        }
        CloudAskProvider::Boundless => {
            let sink = spend_sink()?;
            activity("Review Boundless request".into());
            let request = format!("{}:{}", target.thread_id, target.asst_msg_id);
            let rx = cancel
                .until_stopped(sink.boundless_chat(
                    &cloud.masked_body,
                    &cloud.model_id,
                    request,
                    cloud.redaction_map,
                ))
                .await?
                .map_err(|err| {
                    if err.code == "boundless_payment_pending" {
                        AskFailure::MidStream {
                            partial: String::new(),
                            reason: err.message,
                        }
                    } else {
                        AskFailure::preserved(err.message)
                    }
                })?;
            activity(format!("Boundless · {}", cloud.model_id));
            drain_stream_events(target, rx, cancel, "Boundless", false).await
        }
        CloudAskProvider::Surplus {
            api_key,
            wallet,
            sender_bin,
        } => {
            let _payment = if wallet.is_some() {
                Some(
                    cancel
                        .until_stopped_before_send(service.door_surplus_gate().lock_owned())
                        .await?,
                )
            } else {
                None
            };
            if read_surplus_payment_guard(data_dir).is_some() {
                return Err(AskFailure::NotSent(SURPLUS_PAYMENT_UNCERTAIN.into()));
            }
            let (_tor_guard, sender) = acquire_sender_cancellable(
                service,
                sender_bin,
                data_dir.to_path_buf(),
                tor_proxy,
                cancel,
            )
            .await?;
            let route_note = if via_tor { " via Tor" } else { "" };
            activity(format!(
                "Streaming from Surplus ({}{route_note})...",
                cloud.model_id
            ));
            let mut surplus_client = SurplusClient::new(sender, fresh_64_hex_identity(), via_tor);
            if let Some(address) = wallet {
                let svc = service.clone();
                let dir = data_dir.to_path_buf();
                surplus_client = surplus_client.with_connected_wallet(address, move || {
                    live_cloud_wallet(&svc, &dir, WalletKind::Surplus)
                });
            }
            let signed_guard: Arc<Mutex<Option<SurplusPaymentGuard>>> = Arc::new(Mutex::new(None));
            let signed_settle = Arc::clone(&signed_guard);
            let clear_guard_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let clear_guard_err_cb = Arc::clone(&clear_guard_err);
            let (dir_sign, dir_settle) = (data_dir.to_path_buf(), data_dir.to_path_buf());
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
                    None,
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
                        if ok
                            && let Some(exp) = signed_settle.lock().ok().and_then(|s| s.clone())
                            && let Err(err) =
                                persist_surplus_payment_guard(&dir_settle, None, Some(&exp))
                            && let Ok(mut slot) = clear_guard_err_cb.lock()
                        {
                            *slot = Some(err);
                        }
                    },
                ))
                .await?
                .map_err(|e| {
                    let mut msg = e.message;
                    if matches!(e.status.as_u16(), 400..=404 | 422)
                        && let Some(exp) = signed_guard.lock().ok().and_then(|s| s.clone())
                        && let Err(persist_err) =
                            persist_surplus_payment_guard(data_dir, None, Some(&exp))
                    {
                        record_payment_persist_audit(
                            service,
                            "surplus_guard_clear_failed",
                            &persist_err,
                        );
                        msg = format!("{msg} ({persist_err})");
                    }
                    AskFailure::interrupted(msg)
                })?;
            let mut done = drain_stream_events(target, handle.rx, cancel, "Surplus", false).await?;
            if let Some(persist_err) = clear_guard_err.lock().ok().and_then(|mut s| s.take()) {
                record_payment_persist_audit(service, "surplus_guard_clear_failed", &persist_err);
                return Err(AskFailure::MidStream {
                    partial: done.text,
                    reason: persist_err,
                });
            }
            if via_tor {
                let host = done
                    .served_host
                    .as_deref()
                    .unwrap_or(DoorRoute::Surplus.destination_host());
                done.verification_override = Some(format!("Routed via Tor to {host}"));
            }
            Ok(done)
        }
        CloudAskProvider::OrbioIncognito { profile } => {
            let (provider, model, prompt, max_tokens) =
                parse_incognito_door_request(&cloud.masked_body)
                    .map_err(|e| AskFailure::preserved(e.message))?;
            let orbio = OrbioService::shared(data_dir.to_path_buf());
            if let Some(proxy) = tor_proxy {
                orbio.set_tor_socks_proxy(Some(proxy));
            }
            let spend_sink = spend_sink()?;
            let op_id = Uuid::new_v4();
            let req = OrbioPrivateTextRequest {
                provider,
                model,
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
            .map_err(|e| AskFailure::interrupted(e.to_string()))?;
            Ok(AskCompletion::cloud(
                cloud.restored_text("Orbio Incognito", &res.text)?,
                Some(res.model),
                observed_tokens(res.receipt.prompt_tokens, res.receipt.completion_tokens),
                "api.orbio.so",
                Some(format!("{} verified{tor_tag}", res.receipt.protocol)),
            ))
        }
        CloudAskProvider::OpenGradient { profile, auth } => {
            let svc = match tor_proxy {
                Some(proxy) => shared_opengradient_service(data_dir.to_path_buf(), Some(proxy)),
                None => shared_opengradient_service_existing_tor(data_dir.to_path_buf()),
            };
            let spend_sink = spend_sink()?;
            let body_val: Value = serde_json::from_slice(&cloud.masked_body)
                .map_err(|e| AskFailure::NotSent(format!("Invalid request JSON: {e}")))?;
            let private = matches!(auth, OpenGradientAskAuth::Private { .. });
            let res = match auth {
                OpenGradientAskAuth::Private { fallback_api_key } => {
                    activity(format!(
                        "Sealing OpenGradient OHTTP request ({})...",
                        cloud.model_id
                    ));
                    cancel
                        .until_stopped(svc.run_private_ohttp_with_api_key(
                            profile,
                            &body_val,
                            via_tor,
                            &cloud.settings.spend_policy,
                            Some(&spend_sink),
                            fallback_api_key.as_deref(),
                        ))
                        .await?
                }
                OpenGradientAskAuth::Verified {
                    wallet_address,
                    wallet_key,
                } => {
                    activity(format!(
                        "Verifying OpenGradient x402 TEE ({})...",
                        cloud.model_id
                    ));
                    cancel
                        .until_stopped(svc.run_verified_x402(
                            profile,
                            &body_val,
                            &wallet_key,
                            &wallet_address,
                            None,
                            via_tor,
                            &cloud.settings.spend_policy,
                            Some(&spend_sink),
                        ))
                        .await?
                }
            }
            .map_err(|e| AskFailure::interrupted(map_opengradient_error(e).message))?;
            cloud.opengradient_reply(res, via_tor, private)
        }
        CloudAskProvider::BoundlessTempo {
            payer_address,
            sender_bin,
            transport,
        } => {
            let (session, cap) = service
                .check_boundless_ask_session(
                    BoundlessRailKind::Tempo,
                    &cloud.model_id,
                    &transport,
                    Some(&payer_address),
                    false,
                )
                .map_err(AskFailure::preserved)?;
            let route_note = if via_tor { " via Tor" } else { "" };
            activity(format!(
                "Checking Boundless Tempo ({}{route_note})…",
                cloud.model_id
            ));
            let (raw_bytes, cost) = run_boundless_tempo_turn(
                service,
                data_dir,
                sender_bin,
                tor_proxy,
                TempoTurn {
                    model: &cloud.model_id,
                    masked_body: &cloud.masked_body,
                    payer: &payer_address,
                    transport: &transport,
                    session,
                    cap,
                    agent_pass: None,
                },
                cancel,
            )
            .await
            .map_err(|e| AskFailure::request(e.message, e.code == "tempo_outcome_pending"))?;
            let mut completion = cloud.chat_json_reply(
                "Boundless (Tempo)",
                "api.inference.boundless.network",
                &raw_bytes,
                format!("Tempo MPP channel (USDC.e){tor_tag}"),
                false,
            )?;
            completion.observed_cost_micros = cost;
            Ok(completion)
        }
        CloudAskProvider::Zkapi => {
            if !via_tor {
                return Err(AskFailure::preserved(
                    "zkAPI Anon Inference unconditionally requires Tor routing. Nothing was sent.",
                ));
            }
            let zkapi = service.sync_and_get_zkapi_client().ok_or_else(|| {
                AskFailure::preserved(
                    "No zkAPI payment service (`cloak-pay`) is connected in this session. \
                     Nothing was sent.",
                )
            })?;
            activity(format!(
                "Sending reviewed prompt via zkAPI Anon Inference ({} via Tor)...",
                cloud.model_id
            ));
            let reply_bytes = zkapi
                .chat_completion(
                    &cloud.masked_body,
                    &fresh_64_hex_identity(),
                    cancel.wait_cancelled(),
                )
                .await
                .map_err(|err| {
                    let unsent = matches!(
                        err.code,
                        "funding_required"
                            | "withdrawal_pending"
                            | "busy"
                            | "invalid_model"
                            | "model_budget_unavailable"
                            | "tor_down"
                            | "invalid_request_error"
                            | "pay_frame_too_large"
                            | "pay_stream_closed"
                            | "zkapi_unreachable"
                    );
                    if unsent {
                        AskFailure::preserved(err.message)
                    } else {
                        AskFailure::interrupted(err.message)
                    }
                })?;
            cloud.chat_json_reply(
                "zkAPI Anon Inference",
                "zkapi",
                &reply_bytes,
                "Unlinkable ZK ticket · Tor".into(),
                false,
            )
        }
    }?;
    completion.masked_count = masked_count;
    Ok(completion)
}

// Local voice and other short replies use the same reasoning limit even
// when a local tool is available. User-configured servers keep their own policy.
fn local_ask_body(
    service: &DesktopService,
    raw: &[u8],
    direct: bool,
    effort: ReasoningEffort,
) -> Vec<u8> {
    let (body, _) = if direct {
        cloak_core::local_ai_wave2::apply_thinking_budget_to_request(raw, Some(0))
    } else {
        service.apply_local_inference_request_policy(raw)
    };
    apply_local_reasoning_effort(&body, effort)
}

struct LocalMcpEndpoint<'a> {
    ask: LocalAskMcp<'a>,
    direct_reply: bool,
    resolved_url: &'a str,
    model_id: &'a str,
    is_local_builtin: bool,
    reasoning_effort: ReasoningEffort,
}

async fn run_local_external_mcp_tool_loop(
    service: &DesktopService,
    target: &StreamTarget,
    upstream: &LoopbackUpstreamAdapter,
    ep: LocalMcpEndpoint<'_>,
    mut messages: Vec<Value>,
    mut mcp_tools: Vec<ExternalMcpAgentTool>,
    cancel: &ActiveRunCancel,
) -> Result<AskCompletion, AskFailure> {
    const MAX_ROUNDS: usize = 6;
    let LocalMcpEndpoint {
        ask,
        direct_reply,
        resolved_url,
        model_id,
        is_local_builtin,
        reasoning_effort,
    } = ep;
    let mut observed_model: Option<String> = None;
    let mut total_prompt: Option<u64> = None;
    let mut total_completion: Option<u64> = None;

    for round in 0..MAX_ROUNDS {
        if round > 0 {
            mcp_tools = service.workspace_mcp_tools(Some(ask)).tools;
        }
        let mut request = json!({
            "model": model_id,
            "messages": messages,
            "stream": false,
        });
        if !mcp_tools.is_empty() {
            request["tools"] = Value::Array(
                mcp_tools
                    .iter()
                    .map(ExternalMcpAgentTool::openai_schema)
                    .collect(),
            );
            request["tool_choice"] = json!("auto");
        }
        let raw_body =
            serde_json::to_vec(&request).map_err(|e| AskFailure::NotSent(e.to_string()))?;
        let body = local_ask_body(
            service,
            &raw_body,
            direct_reply && is_local_builtin,
            reasoning_effort,
        );
        set_thread_activity(
            target,
            format!(
                "Querying {model_id} with {} MCP tool(s)...",
                mcp_tools.len()
            ),
            (round as u8).saturating_add(2),
        );
        let resp_bytes = cancel
            .until_stopped(upstream.complete(DoorRoute::Local, body, ""))
            .await?
            .map_err(|e| AskFailure::local_request(resolved_url, e))?;
        let resp: Value = serde_json::from_slice(&resp_bytes)
            .map_err(|e| AskFailure::interrupted(format!("Invalid local model reply JSON: {e}")))?;
        if let Some(m) = reply_model(&resp) {
            observed_model = Some(m);
        }
        if let Some(u) = resp.get("usage") {
            let nu = reply_usage(u);
            if let Some(p) = nu.prompt_tokens {
                total_prompt = Some(total_prompt.unwrap_or(0).saturating_add(p));
            }
            if let Some(c) = nu.completion_tokens {
                total_completion = Some(total_completion.unwrap_or(0).saturating_add(c));
            }
        }
        let msg = resp
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("message"))
            .cloned()
            .unwrap_or_else(|| json!({ "role": "assistant", "content": "" }));
        let tool_calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if tool_calls.is_empty() {
            let mut text = msg
                .get("content")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| AskFailure::interrupted("The local model returned an empty reply."))?
                .to_owned();
            let repetition_guard_note = guard_and_log_local_reply(service, target, &mut text, true);
            if !text.is_empty() {
                append_stream_delta(target, &text);
            }
            let usage = observed_tokens(total_prompt, total_completion);
            return Ok(AskCompletion {
                text,
                observed_model,
                observed_usage: usage,
                observed_cost_micros: None,
                served_host: Some(local_served_host(resolved_url, is_local_builtin)),
                verification_override: None,
                near_proof: None,
                masked_count: 0,
                is_local: is_local_builtin,
                repetition_guard_note,
            });
        }

        if round + 1 == MAX_ROUNDS {
            break;
        }
        messages.push(msg);
        for tc in tool_calls {
            let call_id = tc
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| AskFailure::interrupted("The model omitted the tool call ID."))?;
            let func = tc.get("function").unwrap_or(&Value::Null);
            let fn_name = func
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !mcp_tools.iter().any(|tool| tool.namespaced_name == fn_name) {
                return Err(AskFailure::interrupted(LocalAskMcp::UNAVAILABLE));
            }
            let args: Value = match func.get("arguments") {
                Some(Value::String(s)) => parse_strict_tool_arguments_json(s).map_err(|_| {
                    AskFailure::interrupted("The model returned invalid tool arguments.")
                })?,
                Some(v) if v.is_object() => v.clone(),
                _ => {
                    return Err(AskFailure::interrupted(
                        "The model returned invalid tool arguments.",
                    ));
                }
            };
            service
                .checkpoint_chat_tool(&target.thread_id, target.run_gen, call_id, fn_name, None)
                .map_err(AskFailure::interrupted)?;
            set_thread_activity(
                target,
                format!("Running firewalled MCP tool {fn_name}..."),
                (round as u8).saturating_add(3),
            );
            // The shared MCP session rechecks the run immediately before sending. After send,
            // let this call finish so a cancelled request cannot leave a reply for the next caller.
            let tool_text = match service
                .execute_workspace_mcp_tool(Some(ask), None, fn_name, args, false)
                .await
            {
                Ok(res) => res.content_text,
                Err(crate::domains::types::ServiceError::ExecutionBlocked(reason)) => {
                    return Err(AskFailure::interrupted(reason));
                }
                Err(_) if cancel.is_cancelled() => {
                    return Err(AskFailure::StopUnconfirmed(format!(
                        "Cloak could not confirm whether {fn_name} finished."
                    )));
                }
                Err(_) => {
                    return Err(AskFailure::interrupted(format!(
                        "Cloak could not confirm whether {fn_name} finished. Review the action before trying again."
                    )));
                }
            };
            service
                .checkpoint_chat_tool(
                    &target.thread_id,
                    target.run_gen,
                    call_id,
                    fn_name,
                    Some(&tool_text),
                )
                .map_err(AskFailure::interrupted)?;
            if cancel.is_cancelled() {
                return Err(AskFailure::interrupted("Stopped."));
            }
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": tool_text,
            }));
        }
    }
    Err(AskFailure::interrupted(
        "External MCP tool loop reached maximum step limit.",
    ))
}

fn local_served_host(url: &str, is_builtin: bool) -> String {
    if is_builtin {
        format!("This device ({url})")
    } else {
        url.to_owned()
    }
}

fn guard_and_log_local_reply(
    service: &DesktopService,
    target: &StreamTarget,
    text: &mut String,
    prefer_reason: bool,
) -> Option<String> {
    let guarded = service.guard_local_completion_text(text);
    if !guarded.loop_detected {
        return None;
    }
    let note = if prefer_reason {
        guarded.reason.clone().unwrap_or_else(|| {
            format!(
                "Trimmed {} repeated trailing tokens.",
                guarded.trimmed_tokens
            )
        })
    } else {
        format!("Trimmed {} repeated token(s)", guarded.trimmed_tokens)
    };
    target.with_live_thread(|t| {
        *text = apply_guarded_repetition(
            t,
            &guarded.cleaned_text,
            guarded.trimmed_tokens,
            guarded.reason.as_deref(),
            text.clone(),
        );
        false
    });
    Some(note)
}

fn apply_guarded_repetition(
    t: &mut ConversationThread,
    cleaned_text: &str,
    trimmed_tokens: usize,
    reason: Option<&str>,
    raw_text: String,
) -> String {
    let detail = reason.map_or_else(
        || format!("Repetition guard trimmed {trimmed_tokens} repeated token(s)."),
        |r| format!("Repetition guard trimmed {trimmed_tokens} token(s) ({r})."),
    );
    t.log_event("repetition_guard", detail);
    if cleaned_text.trim().is_empty() {
        raw_text
    } else {
        cleaned_text.to_owned()
    }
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
    near_proof: Option<TurnNearProof>,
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
        near_proof: r.near_proof,
    }
}

fn trace_step(
    kind: WorkTraceStepKind,
    tool_name: impl Into<String>,
    summary: impl Into<String>,
    verdict: WorkTraceVerdict,
) -> WorkTraceStep {
    WorkTraceStep {
        kind,
        tool_name: tool_name.into(),
        summary: summary.into(),
        elapsed_ms: 0,
        verdict,
        redaction_count: 0,
    }
}

fn commit_ask_result(
    target: &StreamTarget,
    task: AskTurnTask,
    elapsed_ms: u64,
    result: Result<AskCompletion, AskFailure>,
) -> Option<(OffRuntimeServiceHandle, String, u64)> {
    let route_id = task.route_id.as_str();
    let requested_model = task.selected_model.as_str();
    let user_msg = task.user_msg;
    let original_draft = task.original_draft.as_str();
    let mut dispatched_attachments = Some(task.dispatched_attachments);
    let acquired_route_lock = task.acquired_route_lock;
    let promote_comparison_save = task.promote_comparison_save;
    let thread_id = task.thread_id;
    let run_gen = task.run_gen;
    let service = task.service;
    // Keep the original usage in the receipt. When answering a menu, the model picks
    // labels and Cloak supplies their names, without guessing where a control lives.
    let guidance = task
        .voice
        .and_then(|v| v.menu)
        .zip(result.as_ref().ok())
        .map(|(menu, done)| menu.selection(&done.text));
    let arc = target.inner.upgrade()?;
    let mut g = arc.lock().expect("service lock");
    let (stop, unsent) = match &result {
        Err(AskFailure::StopUnconfirmed(reason)) => (Some(Err(reason.clone())), None),
        Err(AskFailure::StoppedBeforeSend(msg)) => (
            Some(Ok(*msg)),
            Some(UnsentTurnRestore {
                user_msg_id: user_msg.id,
                draft: original_draft.to_owned(),
                attachments: dispatched_attachments.take().unwrap_or_default(),
                pending_agent_notes: Vec::new(),
                acquired_route_lock,
            }),
        ),
        _ => (None, None),
    };
    if target.begin_commit(&mut g, stop, unsent).is_err() {
        let keep_promoted = promote_comparison_save
            && !matches!(
                result,
                Err(AskFailure::NotSent(_) | AskFailure::StoppedBeforeSend(_))
            )
            && g.workspace_agent
                .thread_by_id(&target.thread_id)
                .is_some_and(|t| !t.messages.is_empty());
        return keep_promoted.then_some((service, thread_id, run_gen));
    }
    let t = target.current_thread(&mut g.workspace_agent)?;
    match result {
        Ok(done) => {
            let masked_count = done.masked_count;
            let mut steps = Vec::new();
            for filename in t.sent_attachment_names(user_msg.id) {
                steps.push(trace_step(
                    WorkTraceStepKind::Nanocode,
                    "read_attachment",
                    filename,
                    WorkTraceVerdict::Allowed,
                ));
            }
            if masked_count > 0 {
                let mut s = trace_step(
                    WorkTraceStepKind::Route,
                    "privacy_shield",
                    format!("Scrubbed {masked_count} sensitive item(s) before send"),
                    WorkTraceVerdict::Masked,
                );
                s.redaction_count = masked_count;
                steps.push(s);
            }
            if let Some(existing) = t.work_traces.get(&target.asst_msg_id) {
                steps.extend(existing.steps.iter().cloned());
            }
            if let Some(note) = &done.repetition_guard_note {
                steps.push(trace_step(
                    WorkTraceStepKind::Decode,
                    "repetition_guard",
                    note.clone(),
                    WorkTraceVerdict::Masked,
                ));
            }
            let work_trace = (!steps.is_empty()).then(|| {
                let mut model_step = trace_step(
                    WorkTraceStepKind::Decode,
                    if done.is_local {
                        "local_model"
                    } else {
                        "cloud_model"
                    },
                    done.observed_model
                        .clone()
                        .unwrap_or_else(|| requested_model.to_owned()),
                    WorkTraceVerdict::Allowed,
                );
                model_step.elapsed_ms = elapsed_ms;
                steps.push(model_step);
                WorkTraceSummary { elapsed_ms, steps }
            });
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
                near_proof: done.near_proof,
            });
            target.complete_turn(
                &mut g,
                receipt,
                user_msg,
                CompletedTurnReply {
                    text: guidance.unwrap_or(done.text),
                    citations: Vec::new(),
                    work_trace,
                },
                AgentRunState::Ready,
            );
            promote_comparison_save.then_some((service, thread_id, run_gen))
        }
        Err(AskFailure::NotSent(reason)) if !t.save.has_tool_attempt(target.run_gen) => {
            restore_failed_turn(
                t,
                UnsentTurnRestore {
                    user_msg_id: user_msg.id,
                    draft: original_draft.to_owned(),
                    attachments: dispatched_attachments.take().unwrap_or_default(),
                    pending_agent_notes: Vec::new(),
                    acquired_route_lock,
                },
                reason,
                None,
            );
            target.finish(&mut g, RunTerminalKind::NotSent);
            None
        }
        Err(failure) => {
            let reason = match failure {
                AskFailure::MidStream { partial, reason } => {
                    if !partial.is_empty() {
                        t.finish_streaming_message(target.asst_msg_id, partial, Vec::new());
                    }
                    reason
                }
                AskFailure::StopUnconfirmed(reason) => reason,
                AskFailure::StoppedBeforeSend(msg) => msg.to_owned(),
                AskFailure::NotSent(_) => "The reply was interrupted after a tool request. Review the action before continuing.".into(),
            };
            t.clear_streaming_flags();
            t.set_message_completion_status(
                target.asst_msg_id,
                MessageCompletionStatus::Interrupted,
            );
            t.mark_needs_review(reason, Some("stream_error"));
            target.finish(&mut g, RunTerminalKind::PreservePartial);
            promote_comparison_save.then_some((service, thread_id, run_gen))
        }
    }
}

fn restore_unsent_turn(t: &mut ConversationThread, restore: UnsentTurnRestore) -> bool {
    if !restore.pending_agent_notes.is_empty() {
        let mut restored = restore.pending_agent_notes;
        restored.append(&mut t.pending_agent_notes);
        if restored.len() > 8 {
            let drop_n = restored.len() - 8;
            restored.drain(..drop_n);
        }
        t.pending_agent_notes = restored;
    }
    t.remove_messages_from(restore.user_msg_id);
    if restore.acquired_route_lock && t.messages.is_empty() {
        t.locked_route = None;
    }
    // An accepted waiting item returns to its own slot in on_run_terminal_locked.
    // Keep an unsent direct question and its files separate from a newer draft.
    if t.save
        .pending_waiting_sends
        .contains_key(&t.active_run_generation)
    {
        false
    } else if t.draft.is_empty() && t.attachments.is_empty() {
        restore_unsent_draft(t, &restore.draft);
        t.attachments = restore.attachments;
        false
    } else if !restore.draft.trim().is_empty() || !restore.attachments.is_empty() {
        t.save.push_waiting(
            format!("wi-{}", Uuid::new_v4().simple()),
            restore.draft,
            &restore.attachments,
        );
        true
    } else {
        false
    }
}

fn restore_failed_turn(
    t: &mut ConversationThread,
    restore: UnsentTurnRestore,
    reason: String,
    retry_job: Option<(String, Uuid)>,
) {
    let reason = if restore_unsent_turn(t, restore) {
        format!("Your unsent question is in Waiting. {reason}")
    } else {
        reason
    };
    let event = if let Some(job) = retry_job {
        t.retry_agent_job = Some(job);
        "agent_error"
    } else {
        "runtime_unavailable"
    };
    t.mark_needs_review(reason, Some(event));
}

#[derive(Clone, Default)]
struct ObservedAgentMeta {
    request_started: bool,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    observed_model: Option<String>,
    cost_micros: Option<u64>,
    masked_total: usize,
    verification_override: Option<String>,
}

impl ObservedAgentMeta {
    fn record_json(&mut self, raw: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        if let Some(model) = reply_model(&v) {
            self.observed_model = Some(model);
        }
        if let Some(u) = v.get("usage").and_then(Value::as_object) {
            for (slot, k, alias) in [
                (&mut self.input_tokens, "prompt_tokens", "input_tokens"),
                (
                    &mut self.output_tokens,
                    "completion_tokens",
                    "output_tokens",
                ),
            ] {
                if let Some(n) = u.get(k).or_else(|| u.get(alias)).and_then(Value::as_u64) {
                    *slot = Some(slot.unwrap_or(0).saturating_add(n));
                }
            }
        }
    }
}

/// Wraps `LoopbackUpstreamAdapter` inside `DoorServer` so we observe the raw upstream model ID
/// and real usage BEFORE `ResponsesBridge` synthesizes zeros for omitted usage or echoes the
/// requested model ID.
struct ObservingLocalUpstream {
    inner: LoopbackUpstreamAdapter,
    service: OffRuntimeServiceHandle,
    reasoning_effort: ReasoningEffort,
    spoken: bool,
    meta: Mutex<ObservedAgentMeta>,
}

impl ObservingLocalUpstream {
    fn new(
        inner: LoopbackUpstreamAdapter,
        service: OffRuntimeServiceHandle,
        task: &AgentTurnTask,
    ) -> Self {
        Self {
            inner,
            service,
            reasoning_effort: task.reasoning_effort,
            spoken: task.voice_assignment && task.prepared.is_local_builtin,
            meta: Mutex::new(ObservedAgentMeta::default()),
        }
    }

    fn take_meta(&self) -> ObservedAgentMeta {
        self.meta.lock().map(|m| m.clone()).unwrap_or_default()
    }
    fn prepare_body(&self, openai_body: &[u8]) -> Vec<u8> {
        self.meta.lock().expect("agent metadata").request_started = true;
        // Keep the model's planning step for choosing a file or asking for its name.
        // After a tool result small models can finish with no words to speak.
        let mut direct = false;
        let spoken = if self.spoken
            && let Ok(mut request @ Value::Object(_)) = serde_json::from_slice(openai_body)
        {
            direct = request["messages"]
                .as_array()
                .and_then(|m| m.last())
                .is_some_and(|m| m["role"] == "tool");
            request["temperature"] = json!(0.0);
            serde_json::to_vec(&request).ok()
        } else {
            None
        };
        local_ask_body(
            self.service.get(),
            spoken.as_deref().unwrap_or(openai_body),
            direct,
            self.reasoning_effort,
        )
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
            let body = self.prepare_body(&openai_body);
            let bytes = self.inner.complete(route, body, identity).await?;
            if let Ok(mut m) = self.meta.lock() {
                m.record_json(&bytes);
            }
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
        let body = self.prepare_body(&openai_body);
        self.inner
            .complete_stream(route, body, identity, redaction_map)
    }
}

#[derive(Clone)]
pub(crate) struct CloudAgentPlan {
    pub(crate) per_request_cap: u64,
    pub(crate) route: DoorRoute,
    pub(crate) model_id: String,
    pub(crate) tor_proxy: Option<String>,
    pub(crate) settings: CloudRouteSettings,
    pub(crate) api_key: Option<String>,
    pub(crate) wallet: Option<(String, WalletSigningKey)>,
    pub(crate) sender_bin: Option<PathBuf>,
    pub(crate) data_dir: PathBuf,
    pub(crate) transport: String,
    pub(crate) policy_epoch: u64,
}

pub(crate) enum PreparedAgentUpstream {
    Local(Box<LocalEndpointSpec>),
    Cloud(Box<CloudAgentPlan>),
}

pub(crate) struct PreparedAgentDispatch {
    pub(crate) worker_bin: PathBuf,
    pub(crate) model_label: String,
    pub(crate) is_local_builtin: bool,
    pub(crate) upstream: PreparedAgentUpstream,
}

pub(crate) struct AgentPrepareInput<'a> {
    pub service: &'a DesktopService,
    pub route_id: &'a str,
    pub selected_model_id: Option<&'a str>,
    pub selected_model: &'a str,
    pub workspace_root: &'a Path,
    pub readonly_host_dir: Option<&'a Path>,
    pub data_dir: &'a Path,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub policy_epoch: u64,
    pub allow_approved_external: bool,
    pub managed_llama: &'a ManagedLlamaRuntime,
    pub managed_mlx: Option<&'a ManagedLoopbackEndpoint>,
    pub live_local_models: &'a [ResolvedLocalModel],
}

macro_rules! tor_http_client {
    ($proxy:expr) => {{
        let resolver = TorSocksResolver::new(Some($proxy));
        let client = resolver.build_http_client(
            true,
            Duration::from_secs(180),
            None,
            "Managed Tor SOCKS5 proxy is not active.",
            DoorFailure::security_profile_blocked,
            |m| DoorFailure::invalid(format!("Tor HTTP client error: {m}")),
        )?;
        (resolver, client)
    }};
}

fn build_compat_transport(
    tor_proxy: Option<String>,
) -> Result<(Option<TorSocksResolver>, CompatTransport), DoorFailure> {
    match tor_proxy {
        Some(proxy) => {
            let (resolver, client) = tor_http_client!(proxy);
            Ok((
                Some(resolver),
                CompatTransport::Direct {
                    client,
                    allow_test_loopback: false,
                },
            ))
        }
        None => Ok((None, CompatTransport::direct()?)),
    }
}

/// Use the gateway's normalized list, including protocol pricing and tool support.
/// A successful public listing is not a credential check.
pub async fn discover_chat_models(
    route: DoorRoute,
    tor_proxy: Option<String>,
    key: Option<&str>,
) -> Result<Vec<super::catalog::LiveProviderModel>, String> {
    let (_tor, transport) = build_compat_transport(tor_proxy).map_err(|e| e.message)?;
    // Fluence can restrict a key's catalog. OffRouter's catalog is public.
    let key = key.filter(|_| route == DoorRoute::Fluence);
    let raw = cloak_door::compat_list_models(route, &CloudRouteSettings::default(), key, transport)
        .await
        .map_err(|e| e.message)?;
    let list: Value = serde_json::from_slice(&raw).map_err(|_| "Could not read the model list.")?;
    let rows = list["data"].as_array().ok_or("Missing model list.")?;
    let price = |v: &Value| {
        let n = v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok())?;
        (n.is_finite() && n >= 0.0).then(|| {
            if n < 0.0001 {
                n.to_string()
            } else {
                format!("{n:.4}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            }
        })
    };
    let mut models: Vec<_> = rows
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let note = if m["pricing_tiers"]
                .as_array()
                .is_some_and(|tiers| !tiers.is_empty())
            {
                Some("Long prompts may cost more".into())
            } else {
                m["min_output_tokens"]
                    .as_u64()
                    .filter(|v| *v > 1)
                    .map(|n| format!("Reserve for at least {n} output tokens"))
            };
            Some(super::catalog::LiveProviderModel {
                id: id.into(),
                display_name: m["name"].as_str().unwrap_or(id).into(),
                context_window: m["context_length"].as_u64(),
                input_usd_per_mtok: price(&m["pricing"]["input"]),
                output_usd_per_mtok: price(&m["pricing"]["output"]),
                tools: m["supports_tools"].as_bool(),
                note,
            })
        })
        .collect();
    // Keep the starter choices familiar after a refresh, without adding missing models back.
    let starters = route_by_id(route.as_str()).models;
    models.sort_by_key(|m| {
        starters
            .iter()
            .position(|s| s.id.split_once(':').is_some_and(|(_, id)| id == m.id))
            .unwrap_or(starters.len())
    });
    Ok(models)
}

fn record_boundless_turn(
    service: &DesktopService,
    rail: BoundlessRailKind,
    caller: &str,
    model: String,
    status: &str,
    settlement: Option<(u64, u64, Option<String>, Option<String>)>,
) {
    let (gross_micro_usd, refund_micro_usd, payment_tx, refund_tx) =
        settlement.unwrap_or((0, 0, None, None));
    service.record_boundless_receipt(BoundlessReceiptEntry {
        id: Uuid::new_v4(),
        timestamp_unix: chrono::Utc::now().timestamp(),
        rail,
        caller: caller.into(),
        model,
        gross_micro_usd,
        refund_micro_usd,
        net_micro_usd: gross_micro_usd.saturating_sub(refund_micro_usd),
        payment_tx,
        refund_tx,
        status: status.into(),
    });
}

struct TempoTurn<'a> {
    model: &'a str,
    masked_body: &'a [u8],
    payer: &'a str,
    transport: &'a str,
    session: Option<Uuid>,
    cap: u64,
    agent_pass: Option<Uuid>,
}

async fn run_boundless_tempo_turn(
    service: &DesktopService,
    data_dir: &Path,
    sender_bin: Option<PathBuf>,
    tor_proxy: Option<String>,
    turn: TempoTurn<'_>,
    cancel: &ActiveRunCancel,
) -> Result<(Vec<u8>, Option<u64>), DoorFailure> {
    let door = service.door_spend_sink().ok_or_else(|| {
        DoorFailure::unavailable("spend_unavailable", "Spending history is unavailable.")
    })?;
    let via_tor = tor_proxy.is_some();
    let mut body = force_non_stream_json(turn.masked_body, turn.model, turn.agent_pass.is_some())
        .map_err(DoorFailure::invalid)?;
    let tempo_gate = service.door_tempo_gate();
    let _tempo_lock = cancel
        .until_stopped_before_send(tempo_gate.lock())
        .await
        .map_err(|_| DoorFailure::cancelled("Stopped before sending."))?;
    let deposit_path = data_dir.join("tempo-deposit.json");
    let deposit = load_tempo_deposit_file(&deposit_path).map_err(DoorFailure::invalid)?;
    let origin = if turn.agent_pass.is_some() {
        "Nanocode"
    } else {
        "Chat"
    };
    let (hold, amount) = cancel
        .until_stopped_before_send(door.reserve_native_inference(
            DoorRoute::Tempo,
            origin,
            turn.model,
            &mut body,
            Some(turn.cap),
        ))
        .await
        .map_err(|_| DoorFailure::cancelled("Stopped before sending."))??;

    let (_tor_guard, sender) = match acquire_sender_cancellable(
        service,
        sender_bin,
        data_dir.to_path_buf(),
        tor_proxy,
        cancel,
    )
    .await
    {
        Ok(sender) => sender,
        Err(error) => {
            hold.release_before_dispatch();
            return Err(DoorFailure::invalid(error.into_message()));
        }
    };
    // Queueing and starting the helper can outlive the original session.
    let authorize = || -> Result<WalletSigningKey, String> {
        let cfg = door.config();
        if cancel.is_cancelled()
            || cfg.firewall_snapshot.token_tor != via_tor
            || !cfg.effective_security_profile().allows_token_inference()
        {
            return Err("The request or its Cloud route changed. Review it before sending.".into());
        }
        let (session, cap) = match turn.agent_pass {
            Some(pass) => (
                turn.session,
                service.revalidate_cloud_agent_pass(pass, true)?,
            ),
            None => service.check_boundless_ask_session(
                BoundlessRailKind::Tempo,
                turn.model,
                turn.transport,
                Some(turn.payer),
                true,
            )?,
        };
        if session != turn.session || amount > cap {
            return Err("The Tempo request exceeds the current session or spending limit.".into());
        }
        let (_, key) = live_cloud_wallet(service, data_dir, WalletKind::Tempo)
            .filter(|(addr, _)| addr.eq_ignore_ascii_case(turn.payer))
            .ok_or("Boundless wallet changed. Review the request again.")?;
        service.consume_boundless_session_budget(session, amount)?;
        Ok(key)
    };
    let key = match authorize() {
        Ok(key) => key,
        Err(reason) => {
            hold.release_before_dispatch();
            return Err(DoorFailure::payment_required(
                "tempo_session_changed",
                reason,
            ));
        }
    };
    let result = cancel
        .until_stopped(sender.boundless_chat_completion(
            &key,
            deposit,
            &body,
            &fresh_64_hex_identity(),
            false,
            move |new_state| {
                write_owner_only_atomically(&deposit_path, new_state).map_err(|e| e.to_string())
            },
        ))
        .await
        .map_err(|_| DoorFailure::cancelled("Stopped."))
        .and_then(|r| r);
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(err) => {
            if hold.finish_native_error(&err) {
                service.release_unused_tempo_reservation(turn.session, amount);
                return Err(err);
            }
            record_boundless_turn(
                service,
                BoundlessRailKind::Tempo,
                origin,
                turn.model.to_owned(),
                "Tempo payment unconfirmed",
                None,
            );
            return Err(DoorFailure::unavailable(
                "tempo_outcome_pending",
                "Tempo payment unconfirmed. Check Cloud activity before retrying.",
            ));
        }
    };
    let cost = hold.finish_native_reply(DoorRoute::Tempo, &bytes);
    record_boundless_turn(
        service,
        BoundlessRailKind::Tempo,
        origin,
        turn.model.to_owned(),
        if cost.is_some() {
            "Tempo usage estimate"
        } else {
            "Tempo cost pending"
        },
        cost.map(|value| (value, 0, None, None)),
    );
    Ok((bytes, cost))
}

fn load_tempo_deposit_file(path: &Path) -> Result<Option<Value>, String> {
    match read_bounded_regular_file_if_present(path, 256 * 1024, "tempo-deposit.json") {
        Ok(Some(bytes)) if !bytes.is_empty() => serde_json::from_slice::<Value>(&bytes)
            .map(Some)
            .map_err(|_| "Saved Tempo channel deposit file is corrupted.".into()),
        Ok(_) => Ok(None),
        Err(e) => Err(format!("Could not read Tempo channel deposit: {e}")),
    }
}

fn force_non_stream_json(
    raw: &[u8],
    model: &str,
    fit_output_to_budget: bool,
) -> Result<Vec<u8>, String> {
    let mut val: Value =
        serde_json::from_slice(raw).map_err(|e| format!("Invalid request JSON: {e}"))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("model".into(), json!(model));
        if fit_output_to_budget {
            // Let the rail fit Nanocode's default to the budget. Preserve smaller
            // limits supplied by the worker.
            for key in ["max_tokens", "max_completion_tokens"] {
                if obj.get(key).and_then(Value::as_u64) == Some(32_000) {
                    obj.remove(key);
                }
            }
        }
        obj.insert("stream".into(), Value::Bool(false));
        obj.remove("stream_options");
    }
    serde_json::to_vec(&val).map_err(|e| format!("Could not encode request JSON: {e}"))
}

struct PassRevokeGuard {
    service: OffRuntimeServiceHandle,
    pass_id: Uuid,
}

impl Drop for PassRevokeGuard {
    fn drop(&mut self) {
        self.service.get().revoke_cloud_agent_pass(self.pass_id);
    }
}

struct CloudAgentUpstream {
    plan: CloudAgentPlan,
    service: OffRuntimeServiceHandle,
    pass_id: Uuid,
    session_id: Option<Uuid>,
    task_id: String,
    cancel: ActiveRunCancel,
    meta: Mutex<ObservedAgentMeta>,
}

impl CloudAgentUpstream {
    fn new(
        plan: CloudAgentPlan,
        service: OffRuntimeServiceHandle,
        pass_id: Uuid,
        session_id: Option<Uuid>,
        task_id: String,
        cancel: ActiveRunCancel,
    ) -> Self {
        Self {
            plan,
            service,
            pass_id,
            session_id,
            task_id,
            cancel,
            meta: Mutex::new(ObservedAgentMeta::default()),
        }
    }

    fn record_turn(
        &self,
        raw_reply: &[u8],
        masked_count: usize,
        net_cost_micros: Option<u64>,
        verification: String,
    ) {
        let Ok(mut m) = self.meta.lock() else { return };
        m.masked_total = m.masked_total.saturating_add(masked_count);
        if let Some(c) = net_cost_micros {
            m.cost_micros = Some(m.cost_micros.unwrap_or(0).saturating_add(c));
        }
        m.verification_override = Some(verification);
        m.record_json(raw_reply);
    }

    fn take_meta(&self) -> ObservedAgentMeta {
        self.meta.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

impl UpstreamAdapter for CloudAgentUpstream {
    fn list_models<'a>(&'a self, _route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        let model = self.plan.model_id.clone();
        Box::pin(async move {
            serde_json::to_vec(&json!({
                "object": "list",
                "data": [{ "id": model, "object": "model", "owned_by": self.plan.route.as_str() }]
            }))
            .map_err(|_| DoorFailure::invalid_upstream())
        })
    }

    fn complete<'a>(
        &'a self,
        _route: DoorRoute,
        openai_body: Vec<u8>,
        _identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            if self.cancel.is_cancelled() {
                return Err(DoorFailure::cancelled("Nanocode run was stopped."));
            }
            let (protected, redaction_map) = tokio::select! {
                biased;
                () = self.cancel.wait_cancelled() => {
                    return Err(DoorFailure::cancelled(
                        "Nanocode run was stopped.",
                    ));
                }
                res = self.service.get().protect_cloud_body(openai_body) => res?,
            };

            let live_cap = self
                .service
                .get()
                .revalidate_cloud_agent_pass(self.pass_id, false)
                .map_err(|msg| DoorFailure::payment_required("cloud_pass_revoked", msg))?
                .min(self.plan.per_request_cap);

            let via_tor = self.plan.tor_proxy.is_some();
            let tor_tag = if via_tor { " · Tor" } else { "" };

            let (raw_reply, net_cost, verification) = match self.plan.route {
                DoorRoute::BoundlessKey | DoorRoute::Fluence | DoorRoute::OffRouter => {
                    let route = self.plan.route;
                    let api_key = self.plan.api_key.as_deref().ok_or_else(|| {
                        DoorFailure::payment_required(
                            "api_key_missing",
                            format!("Add your {} API key in Cloud.", route.provider_name()),
                        )
                    })?;
                    let (_tor_guard, transport) =
                        build_compat_transport(self.plan.tor_proxy.clone())?;
                    let body = force_non_stream_json(&protected.data, &self.plan.model_id, false)
                        .map_err(DoorFailure::invalid)?;
                    let bytes = tokio::select! {
                        biased;
                        () = self.cancel.wait_cancelled() => {
                            return Err(DoorFailure::cancelled("Nanocode run was stopped."));
                        }
                        result = compat_complete(route, &self.plan.settings, api_key, &body, transport) => result?,
                    };
                    if route == DoorRoute::BoundlessKey {
                        record_boundless_turn(
                            self.service.get(),
                            BoundlessRailKind::ApiKey,
                            "Nanocode",
                            self.plan.model_id.clone(),
                            "API key turn",
                            None,
                        );
                    }
                    self.service
                        .get()
                        .revalidate_cloud_agent_pass(self.pass_id, false)
                        .map_err(|msg| DoorFailure::payment_required("cloud_pass_revoked", msg))?;
                    (
                        bytes,
                        None,
                        format!("{} API key (Nanocode){tor_tag}", route.provider_name()),
                    )
                }
                DoorRoute::BoundlessX402 => {
                    let (payer, _) = self.plan.wallet.as_ref().ok_or_else(|| {
                        DoorFailure::payment_required(
                            "boundless_wallet_missing",
                            "Boundless Base wallet is missing.",
                        )
                    })?;
                    let door = self.service.get().door_spend_sink().ok_or_else(|| {
                        DoorFailure::payment_required(
                            "boundless_unavailable",
                            "Boundless Base x402 requires the live CloakDoor payment ledger. \
                             No payment was sent.",
                        )
                    })?;
                    sync_host_boundless_operations(self.service.get(), &door)?;

                    let (live_policy, principal_id, device_id) = {
                        let svc = self.service.get();
                        let g = svc.lock_inner();
                        let policy = build_policy_snapshot(&g.meta).map_err(|e| {
                            DoorFailure::invalid(format!("Policy snapshot error: {e}"))
                        })?;
                        (policy, svc.owner_principal_id, svc.device_id.clone())
                    };
                    if live_policy.policy_epoch != self.plan.policy_epoch {
                        return Err(DoorFailure::payment_required(
                            "boundless_policy_changed",
                            "Security posture changed since this Nanocode run started. \
                             Start a new session.",
                        ));
                    }
                    let req = BoundlessAgentRequest {
                        raw_body: force_non_stream_json(&protected.data, &self.plan.model_id, true)
                            .map_err(DoorFailure::invalid)?,
                        model: self.plan.model_id.clone(),
                        attempt_id: Uuid::new_v4().to_string(),
                        task_id: self.task_id.clone(),
                        expected_payer: payer.clone(),
                        transport: self.plan.transport.clone(),
                        cap_micro_usd: live_cap,
                        policy_epoch: live_policy.policy_epoch,
                        posture_hash: live_policy.posture_hash,
                        approving_principal_id: principal_id,
                        approving_device_id: device_id,
                    };
                    let hooks = NanocodeBoundlessHooks {
                        service: self.service.clone(),
                        pass_id: self.pass_id,
                        session_id: self.session_id,
                        task_id: self.task_id.clone(),
                        cancel: self.cancel.clone(),
                    };
                    let outcome = door
                        .boundless_agent_complete(req, self.cancel.subscribe(), &hooks)
                        .await?;
                    let status_label = if outcome.debit_finalized {
                        "Verified"
                    } else {
                        "Pending verification"
                    };
                    let payment_tx = outcome
                        .verified_debit_tx
                        .clone()
                        .or_else(|| outcome.reported_debit_tx.clone());
                    record_boundless_turn(
                        self.service.get(),
                        BoundlessRailKind::BaseX402,
                        "Nanocode",
                        self.plan.model_id.clone(),
                        status_label,
                        Some((outcome.gross_micro_usd, 0, payment_tx, None)),
                    );
                    (
                        outcome.body,
                        outcome.debit_finalized.then_some(outcome.gross_micro_usd),
                        format!("Boundless Base x402 (Nanocode · 1h session){tor_tag}"),
                    )
                }
                DoorRoute::Tempo => {
                    let (payer, _) = self.plan.wallet.as_ref().ok_or_else(|| {
                        DoorFailure::payment_required(
                            "tempo_wallet_missing",
                            "Boundless Tempo wallet is missing.",
                        )
                    })?;
                    let (bytes, cost) = run_boundless_tempo_turn(
                        self.service.get(),
                        &self.plan.data_dir,
                        self.plan.sender_bin.clone(),
                        self.plan.tor_proxy.clone(),
                        TempoTurn {
                            model: &self.plan.model_id,
                            masked_body: &protected.data,
                            payer,
                            transport: &self.plan.transport,
                            session: self.session_id,
                            cap: live_cap,
                            agent_pass: Some(self.pass_id),
                        },
                        &self.cancel,
                    )
                    .await?;
                    (
                        bytes,
                        cost,
                        format!("Boundless Tempo MPP (Nanocode · 1h session){tor_tag}"),
                    )
                }
                _ => {
                    return Err(DoorFailure::invalid(
                        "This route does not support Nanocode.",
                    ));
                }
            };

            self.record_turn(&raw_reply, protected.masked_count, net_cost, verification);
            if !redaction_map.is_empty() {
                let (restored, _) =
                    PrivacyShield::restore_completion_json(&raw_reply, &redaction_map);
                return Ok(restored);
            }
            Ok(raw_reply)
        })
    }

    fn complete_stream<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
        redaction_map: Option<RedactionMap>,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            let bytes = self.complete(route, openai_body, identity).await?;
            cloak_door::provider_stream::completion_stream(
                bytes,
                self.plan.route.destination_host(),
                Some(self.plan.model_id.clone()),
                redaction_map,
            )
        })
    }
}

/// Syncs finalized `SpendLedger` payment/refund/expiry proofs into matching SQLite `HostLedger`
/// `paid_operations` rows before admitting a new Nanocode Base x402 turn, and rejects retries
/// while an interrupted/unreconciled Nanocode operation remains open.
fn sync_host_boundless_operations(
    service: &DesktopService,
    door: &DoorState,
) -> Result<(), DoorFailure> {
    let receipts = door.all_spend_receipts();
    let mut g = service.lock_inner();
    if let Some(error) = &g.boundless.startup_error {
        return Err(error.clone());
    }
    let ops = g
        .ledger
        .list_operations()
        .map_err(|e| DoorFailure::payment_required("host_ledger_read_failed", e.to_string()))?;
    for op in ops {
        if op.rail != "boundless_x402" || op.caller_id != "nanocode" || op.stage.is_terminal() {
            continue;
        }
        let Some(receipt) = receipts
            .iter()
            .find(|r| r.id.to_string() == op.operation_id)
        else {
            continue;
        };
        if let Some(p) = &receipt.boundless {
            if let Some(debit) = p.debit.as_ref().filter(|d| d.finalized) {
                let refund_verified = p.refund.as_ref().is_some_and(|rf| rf.finalized);
                let refund_micro = refund_verified
                    .then(|| p.reported_refund.as_ref().map(|r| r.amount_micro_usd))
                    .flatten();
                let net = receipt
                    .actual_charge_micro_usd
                    .unwrap_or(receipt.authorized_max_micro_usd);
                g.ledger
                    .transition_operation_stage(
                        &op.operation_id,
                        &[
                            OperationLifecycleStage::Reserved,
                            OperationLifecycleStage::PossiblySent,
                            OperationLifecycleStage::NeedsReconciliation,
                        ],
                        OperationLifecycleStage::Verified,
                        DurableOperationPatch {
                            settled_micro_usd: Some(net),
                            refunded_micro_usd: refund_micro,
                            inference_succeeded: Some(p.answered),
                            payment_tx_hash: Some(debit.transaction.clone()),
                            payment_verified: Some(true),
                            refund_tx_hash: p.refund.as_ref().map(|rf| rf.transaction.clone()),
                            refund_verified: Some(refund_verified),
                            last_error: Some(None),
                        },
                        "paid_operation_verified",
                        &format!("Synced finalized Base x402 debit for {}.", op.operation_id),
                    )
                    .map_err(|e| {
                        DoorFailure::payment_required("host_ledger_persist_failed", e.to_string())
                    })?;
            } else if matches!(
                receipt.status,
                cloak_core::SpendReceiptStatus::Failed | cloak_core::SpendReceiptStatus::Released
            ) {
                g.ledger
                    .transition_operation_stage(
                        &op.operation_id,
                        &[
                            OperationLifecycleStage::Reserved,
                            OperationLifecycleStage::PossiblySent,
                            OperationLifecycleStage::NeedsReconciliation,
                        ],
                        OperationLifecycleStage::Cancelled,
                        DurableOperationPatch {
                            last_error: Some(Some("Unused after expiry or cancelled.".into())),
                            ..Default::default()
                        },
                        "paid_operation_cancelled",
                        &format!("Synced cancelled/expired Base x402 op {}.", op.operation_id),
                    )
                    .map_err(|e| {
                        DoorFailure::payment_required("host_ledger_persist_failed", e.to_string())
                    })?;
            } else if p.lifecycle_stage == Some(OperationLifecycleStage::NeedsReconciliation)
                && op.stage != OperationLifecycleStage::NeedsReconciliation
            {
                g.ledger
                    .transition_operation_stage(
                        &op.operation_id,
                        &[
                            OperationLifecycleStage::Reserved,
                            OperationLifecycleStage::PossiblySent,
                        ],
                        OperationLifecycleStage::NeedsReconciliation,
                        DurableOperationPatch {
                            last_error: Some(Some(
                                "Boundless payment requires reconciliation before retrying.".into(),
                            )),
                            ..Default::default()
                        },
                        "paid_operation_needs_reconciliation",
                        &format!(
                            "Synced NeedsReconciliation state for Base x402 op {}.",
                            op.operation_id
                        ),
                    )
                    .map_err(|e| {
                        DoorFailure::payment_required("host_ledger_persist_failed", e.to_string())
                    })?;
            }
        }
    }
    let remaining = g
        .ledger
        .list_operations()
        .map_err(|e| DoorFailure::payment_required("host_ledger_read_failed", e.to_string()))?;
    let blocked = remaining.iter().any(|op| {
        op.rail == "boundless_x402"
            && op.caller_id == "nanocode"
            && (matches!(
                op.stage,
                OperationLifecycleStage::Reserved | OperationLifecycleStage::NeedsReconciliation
            ) || (op.stage == OperationLifecycleStage::PossiblySent && !op.inference_succeeded))
    });
    if blocked {
        return Err(DoorFailure::payment_required(
            "boundless_payment_pending",
            "Previous Nanocode Base x402 payment requires verification before retrying. \
             See Boundless activity.",
        ));
    }
    Ok(())
}

struct NanocodeBoundlessHooks {
    service: OffRuntimeServiceHandle,
    pass_id: Uuid,
    session_id: Option<Uuid>,
    task_id: String,
    cancel: ActiveRunCancel,
}

impl NanocodeBoundlessHooks {
    fn revalidate_live(
        &self,
        binding: &ApprovalBindingV3,
        amount_micro_usd: u64,
        reserved: bool,
    ) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            return Err("Nanocode run was stopped.".into());
        }
        let svc = self.service.get();
        let live_cap = svc.revalidate_cloud_agent_pass(self.pass_id, reserved)?;
        if amount_micro_usd > live_cap {
            return Err(format!(
                "Quote ({}) exceeds remaining live Boundless limit ({}).",
                cloak_core::spend_guard::format_micro_usd(amount_micro_usd),
                cloak_core::spend_guard::format_micro_usd(live_cap),
            ));
        }
        let live_policy = {
            let g = svc.lock_inner();
            build_policy_snapshot(&g.meta).map_err(|e| format!("Policy snapshot error: {e}"))?
        };
        verify_approval_binding_for_execution(
            binding,
            &ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: "boundless.base_x402.agent_turn",
                expected_stage: ApprovalStage::ClaimOrFund,
                expected_destination: &binding.destination,
                live_artifact_or_args_sha256: &binding.artifact_or_args_sha256,
                actual_cost_micro_usd: amount_micro_usd,
                expected_currency: "USDC",
                now: chrono::Utc::now(),
            },
        )
        .map_err(|e| format!("Approval no longer matches live policy: {e}"))?;
        Ok(())
    }
}

impl BoundlessAgentHooks for NanocodeBoundlessHooks {
    fn revalidate_before_quote(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            return Err("Nanocode run was stopped.".into());
        }
        self.service
            .get()
            .revalidate_cloud_agent_pass(self.pass_id, false)
            .map(|_| ())
    }

    fn revalidate_before_reserve(
        &self,
        binding: &ApprovalBindingV3,
        amount_micro_usd: u64,
    ) -> Result<(), String> {
        self.revalidate_live(binding, amount_micro_usd, false)
    }

    fn on_reserved(
        &self,
        reservation_id: Uuid,
        binding: &ApprovalBindingV3,
        request_hash: &str,
        amount_micro_usd: u64,
    ) -> Result<(), String> {
        let binding_json = serde_json::to_string(binding)
            .map_err(|e| format!("Serialize approval binding: {e}"))?;
        let approval_digest = binding
            .canonical_sha256()
            .map_err(|e| format!("Hash approval binding: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut g = self.service.get().lock_inner();
        let rec = DurableOperationRecord {
            operation_id: reservation_id.to_string(),
            rail: "boundless_x402".into(),
            caller_id: "nanocode".into(),
            task_id: Some(self.task_id.clone()),
            service_generation: g.meta.service_generation,
            stage: OperationLifecycleStage::Reserved,
            request_digest: request_hash.to_owned(),
            approval_binding_json: Some(binding_json),
            approval_digest: Some(approval_digest),
            policy_epoch: binding.policy_epoch,
            posture_hash: binding.posture_hash.clone(),
            spend_reservation_id: Some(reservation_id.to_string()),
            reserved_micro_usd: amount_micro_usd,
            settled_micro_usd: None,
            refunded_micro_usd: None,
            inference_succeeded: false,
            payment_tx_hash: None,
            payment_verified: false,
            refund_tx_hash: None,
            refund_verified: false,
            last_error: None,
            created_at: now.clone(),
            updated_at: now,
        };
        g.ledger
            .commit_operation_reserved(&rec)
            .map(|_| ())
            .map_err(|e| format!("Could not persist Boundless reservation: {e}"))
    }

    fn revalidate_before_sign(
        &self,
        binding: &ApprovalBindingV3,
        amount_micro_usd: u64,
    ) -> Result<(), String> {
        self.revalidate_live(binding, amount_micro_usd, true)
    }

    fn on_possibly_sent(&self, reservation_id: Uuid) -> Result<(), String> {
        let id = reservation_id.to_string();
        let svc = self.service.get();
        let reserved_micro_usd = {
            let mut g = svc.lock_inner();
            g.ledger
                .transition_operation_stage(
                    &id,
                    &[OperationLifecycleStage::Reserved],
                    OperationLifecycleStage::PossiblySent,
                    DurableOperationPatch::default(),
                    "paid_operation_possibly_sent",
                    &format!("Marked Boundless Base x402 op {id} PossiblySent before signing."),
                )
                .map(|rec| rec.reserved_micro_usd)
                .map_err(|e| format!("Could not persist pre-dispatch state: {e}"))?
        };
        svc.consume_boundless_session_budget(self.session_id, reserved_micro_usd)
    }

    fn on_cancelled(&self, reservation_id: Uuid, reason: &str) -> Result<(), String> {
        let id = reservation_id.to_string();
        let mut g = self.service.get().lock_inner();
        g.ledger
            .transition_operation_stage(
                &id,
                &[
                    OperationLifecycleStage::Reserved,
                    OperationLifecycleStage::PossiblySent,
                ],
                OperationLifecycleStage::Cancelled,
                DurableOperationPatch {
                    last_error: Some(Some(reason.to_owned())),
                    ..Default::default()
                },
                "paid_operation_cancelled",
                &format!("Cancelled Boundless Base x402 op {id} before wire send."),
            )
            .map(|_| ())
            .map_err(|e| format!("Could not persist cancellation: {e}"))
    }

    fn on_needs_reconciliation(&self, reservation_id: Uuid, reason: &str) -> Result<(), String> {
        let id = reservation_id.to_string();
        let mut g = self.service.get().lock_inner();
        g.ledger
            .transition_operation_stage(
                &id,
                &[
                    OperationLifecycleStage::Reserved,
                    OperationLifecycleStage::PossiblySent,
                    OperationLifecycleStage::NeedsReconciliation,
                ],
                OperationLifecycleStage::NeedsReconciliation,
                DurableOperationPatch {
                    last_error: Some(Some(reason.to_owned())),
                    ..Default::default()
                },
                "paid_operation_needs_reconciliation",
                &format!("Marked Boundless Base x402 op {id} NeedsReconciliation."),
            )
            .map(|_| ())
            .map_err(|e| format!("Could not persist reconciliation marker: {e}"))
    }

    fn on_answered(
        &self,
        reservation_id: Uuid,
        reported_debit_tx: Option<&str>,
    ) -> Result<(), String> {
        let id = reservation_id.to_string();
        let mut g = self.service.get().lock_inner();
        g.ledger
            .transition_operation_stage(
                &id,
                &[OperationLifecycleStage::PossiblySent],
                OperationLifecycleStage::PossiblySent,
                DurableOperationPatch {
                    inference_succeeded: Some(true),
                    payment_tx_hash: reported_debit_tx.map(str::to_owned),
                    ..Default::default()
                },
                "paid_operation_answered",
                &format!("Recorded Boundless inference completion for {id} (payment pending verification)."),
            )
            .map(|_| ())
            .map_err(|e| format!("Could not persist inference completion: {e}"))
    }

    fn on_verified_debit(
        &self,
        reservation_id: Uuid,
        tx_hash: &str,
        amount_micro_usd: u64,
    ) -> Result<(), String> {
        let id = reservation_id.to_string();
        let mut g = self.service.get().lock_inner();
        g.ledger
            .transition_operation_stage(
                &id,
                &[
                    OperationLifecycleStage::PossiblySent,
                    OperationLifecycleStage::NeedsReconciliation,
                ],
                OperationLifecycleStage::Verified,
                DurableOperationPatch {
                    settled_micro_usd: Some(amount_micro_usd),
                    payment_tx_hash: Some(tx_hash.to_owned()),
                    payment_verified: Some(true),
                    last_error: Some(None),
                    ..Default::default()
                },
                "paid_operation_verified",
                &format!("Verified finalized Base x402 debit for {id}."),
            )
            .map(|_| ())
            .map_err(|e| format!("Could not persist verified debit: {e}"))
    }
}

pub(crate) fn nanocode_cloud_route(route_id: &str) -> Option<DoorRoute> {
    match route_id {
        "fluence" => Some(DoorRoute::Fluence),
        "offrouter" => Some(DoorRoute::OffRouter),
        _ => BoundlessRailKind::from_route_id(route_id).map(BoundlessRailKind::door_route),
    }
}

pub(crate) fn prepare_agent_dispatch(
    input: AgentPrepareInput<'_>,
) -> Result<PreparedAgentDispatch, String> {
    let worker_bin = locate_agent_worker_binary().ok_or_else(|| {
        preserved_dash(
            "Cloak Agent worker binary (`cloak-agent`) is not installed yet. \
             Install or build `cloak-agent` to run confined folder tasks",
        )
    })?;
    let wire_model = wire_model_id(
        input.route_id,
        input.selected_model_id,
        input.selected_model,
    );
    let mut cfg = load_readonly_config(input.workspace_root, input.readonly_host_dir);
    if let Some(tor) = input.service.live_token_tor() {
        cfg.firewall_snapshot.token_tor = tor;
    }
    if input.route_id == "local" || input.route_id == "external_local" {
        let endpoint = if input.route_id == "external_local" {
            if !input.allow_approved_external {
                return Err(blocked_by_posture(
                    route_by_id("external_local").display_name,
                ));
            }
            LocalEndpointSpec::external(
                external_loopback_target(input.workspace_root, cfg),
                input.managed_mlx,
                input.workspace_root,
                wire_model,
                input.selected_model.to_owned(),
            )
        } else {
            let plan = resolve_builtin_local_endpoint(
                (input.selected_model_id, input.selected_model, &wire_model),
                input
                    .allow_approved_external
                    .then_some(input.workspace_root),
                cfg.free_memory.after(),
                input.live_local_models,
                input.managed_llama,
                input.managed_mlx,
            )?;
            LocalEndpointSpec::from_plan(
                plan,
                input.managed_mlx,
                wire_model,
                input.selected_model.to_owned(),
                input
                    .allow_approved_external
                    .then_some(input.workspace_root),
            )
        };
        let is_local_builtin = !endpoint.is_external();
        let model_label = endpoint.model_label.clone();
        return Ok(PreparedAgentDispatch {
            worker_bin,
            model_label,
            is_local_builtin,
            upstream: PreparedAgentUpstream::Local(Box::new(endpoint)),
        });
    }

    let Some(route) = nanocode_cloud_route(input.route_id) else {
        return Err(preserved_dash(format!(
            "Use a local model, Boundless, Fluence or OffRouter for Nanocode, or use Ask for {}",
            route_by_id(input.route_id).display_name
        )));
    };

    let canonical_id = route.as_str();
    let provider_def = ProviderRegistry::bundled()
        .get(canonical_id)
        .ok_or_else(|| {
            preserved(format!(
                "Cloud route '{canonical_id}' is not registered in this build."
            ))
        })?;
    check_profile_allows_provider(provider_def, input.profile, input.offline)?;

    let (settings, wants_tor, tor_proxy) = resolve_cloud_tor_settings(
        &cfg,
        route,
        provider_def,
        canonical_id,
        input.profile,
        input
            .service
            .discover_managed_tor_endpoint(input.tor_available),
        input.tor_available,
    )?;

    let model_id = if wire_model.trim().is_empty() || wire_model == "cloak-local" {
        if matches!(route, DoorRoute::Fluence | DoorRoute::OffRouter) {
            return Err(preserved(format!(
                "Choose a {} model first.",
                route.provider_name()
            )));
        }
        BOUNDLESS_DEFAULT_MODEL.to_owned()
    } else {
        wire_model
    };
    let model_label = if input.selected_model.trim().is_empty() {
        model_id.clone()
    } else {
        input.selected_model.to_owned()
    };
    let transport = if wants_tor {
        "tor".to_owned()
    } else {
        "direct".to_owned()
    };

    let (api_key, wallet, sender_bin) = match route {
        DoorRoute::BoundlessKey | DoorRoute::Fluence | DoorRoute::OffRouter => {
            let key = load_provider_api_key_readonly(
                canonical_id,
                input.workspace_root,
                input.readonly_host_dir,
            )?
            .map(|(k, _)| k)
            .ok_or_else(|| {
                preserved(format!(
                    "Add your {} API key in Cloud.",
                    route.provider_name()
                ))
            })?;
            (Some(key), None, None)
        }
        DoorRoute::BoundlessX402 | DoorRoute::Tempo => {
            let bin = if route == DoorRoute::Tempo {
                let has_vm_sender = input.service.sync_and_get_vm_sender_client().is_some();
                if wants_tor && has_vm_sender {
                    None
                } else {
                    let extra = if wants_tor {
                        " over Tor (or a running Sealed VM sender)"
                    } else {
                        ""
                    };
                    Some(locate_sender_sidecar().ok_or_else(|| {
                        preserved(format!(
                            "Boundless (Tempo) requires the `cloak-sender` helper{extra}, which is not installed here."
                        ))
                    })?)
                }
            } else {
                None
            };
            let label = if route == DoorRoute::Tempo {
                "Tempo"
            } else {
                "Base"
            };
            let w = load_provider_wallet_readonly(
                WalletKind::Tempo,
                input.workspace_root,
                input.readonly_host_dir,
            )?
            .ok_or_else(|| {
                preserved(format!(
                    "Create or fund your Boundless {label} wallet in Cloud → Boundless before running Nanocode."
                ))
            })?;
            (None, Some(w), bin)
        }
        _ => return Err(preserved("This route does not support Nanocode.")),
    };
    let payer_ref = wallet.as_ref().map(|(addr, _)| addr.as_str());
    let per_request_cap = input
        .service
        .precheck_cloud_agent_session(route, &model_id, &transport, payer_ref)
        .map_err(preserved)?;

    Ok(PreparedAgentDispatch {
        worker_bin,
        model_label,
        is_local_builtin: false,
        upstream: PreparedAgentUpstream::Cloud(Box::new(CloudAgentPlan {
            per_request_cap,
            route,
            model_id,
            tor_proxy,
            settings,
            api_key,
            wallet,
            sender_bin,
            data_dir: input.data_dir.to_path_buf(),
            transport,
            policy_epoch: input.policy_epoch,
        })),
    })
}

pub(crate) struct AgentTurnTask {
    pub voice_assignment: bool,
    pub job_id: Uuid,
    pub retry_key: String,
    pub service: OffRuntimeServiceHandle,
    pub inner: Weak<Mutex<ServiceInner>>,
    pub thread_id: String,
    pub run_gen: u64,
    pub policy_epoch: u64,
    pub route_id: String,
    pub reasoning_effort: ReasoningEffort,
    pub grant: ProjectGrant,
    pub prompt: String,
    pub prior_history_notes: Vec<String>,
    pub pending_agent_notes: Vec<String>,
    pub dispatched_attachments: Vec<super::ChatAttachment>,
    pub acquired_route_lock: bool,
    pub user_msg: WorkspaceMessage,
    pub asst_msg_id: u64,
    pub pref_rev: u64,
    pub prepared: PreparedAgentDispatch,
    pub cancel: ActiveRunCancel,
    pub managed_llama: Arc<ManagedLlamaRuntime>,
}

enum AgentExecOutcome {
    Completed(
        Box<AgentSessionSnapshot>,
        usize,
        ObservedAgentMeta,
        String,
        u64,
    ),
    StoppedBeforeSend(&'static str),
    Stopped(Result<&'static str, String>),
    Failed(String),
    Interrupted(String),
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
    service: &OffRuntimeServiceHandle,
) -> AgentExecOutcome {
    let started = Instant::now();
    if task.cancel.is_cancelled() {
        return AgentExecOutcome::StoppedBeforeSend("Confined agent turn stopped before launch.");
    }

    enum ActiveAgentUpstream {
        Local(Arc<ObservingLocalUpstream>),
        Cloud(Arc<CloudAgentUpstream>),
    }
    impl ActiveAgentUpstream {
        fn take_meta(&self) -> ObservedAgentMeta {
            match self {
                Self::Local(obs) => obs.take_meta(),
                Self::Cloud(up) => up.take_meta(),
            }
        }
    }

    let (upstream_url, pinned_model, active_upstream, door_upstream, _pass_guard): (
        String,
        String,
        ActiveAgentUpstream,
        Arc<dyn UpstreamAdapter>,
        Option<PassRevokeGuard>,
    ) = match &task.prepared.upstream {
        PreparedAgentUpstream::Local(endpoint) => {
            let (url, model, loopback) = match endpoint
                .open_async(service.get(), target, &task.managed_llama, &task.cancel)
                .await
            {
                Ok(pair) => pair,
                Err(Ok(stop_msg)) => return AgentExecOutcome::StoppedBeforeSend(stop_msg),
                Err(Err(reason)) => return AgentExecOutcome::Failed(reason),
            };
            if task.cancel.is_cancelled() {
                return AgentExecOutcome::StoppedBeforeSend(
                    "Confined agent turn stopped before launch.",
                );
            }
            let obs = Arc::new(ObservingLocalUpstream::new(loopback, service.clone(), task));
            let dyn_up = Arc::clone(&obs) as Arc<dyn UpstreamAdapter>;
            (url, model, ActiveAgentUpstream::Local(obs), dyn_up, None)
        }
        PreparedAgentUpstream::Cloud(plan) => {
            let payer = plan.wallet.as_ref().map(|(a, _)| a.as_str());
            let (pass_id, session_id, _) = match service.get().begin_cloud_agent_pass(
                &task.thread_id,
                &task.grant.id,
                plan.route,
                &plan.model_id,
                &plan.transport,
                payer,
            ) {
                Ok(triple) => triple,
                Err(msg) => return AgentExecOutcome::Failed(preserved(msg)),
            };
            let guard = PassRevokeGuard {
                service: service.clone(),
                pass_id,
            };
            let url = format!(
                "{} · {}",
                plan.route.short_title(),
                plan.route.destination_host()
            );
            let model = plan.model_id.clone();
            let up = Arc::new(CloudAgentUpstream::new(
                (**plan).clone(),
                service.clone(),
                pass_id,
                session_id,
                format!("{}:{}", task.thread_id, task.job_id),
                task.cancel.clone(),
            ));
            let dyn_up = Arc::clone(&up) as Arc<dyn UpstreamAdapter>;
            (
                url,
                model,
                ActiveAgentUpstream::Cloud(up),
                dyn_up,
                Some(guard),
            )
        }
    };

    let door_state = DoorState::new(
        CloakConfig {
            default_route: DoorRoute::Local,
            ..CloakConfig::default()
        },
        SpendLedger::in_memory(),
        door_upstream,
    );
    let token = door_state.register_internal_project_agent_token();
    let door_srv = match tokio::select! {
        biased;
        () = task.cancel.wait_cancelled() => {
            return AgentExecOutcome::StoppedBeforeSend(
                "Confined agent turn stopped before bridge bind.",
            );
        }
        r = DoorServer::bind(door_state, 0) => r,
    } {
        Ok(s) => s,
        Err(e) => {
            return AgentExecOutcome::Failed(preserved(format!(
                "Could not start local CloakDoor bridge: {e}."
            )));
        }
    };
    let http_transport = match DoorHttpTransport::new(door_srv.base_url(), token) {
        Ok(t) => t,
        Err(e) => {
            door_srv.shutdown().await;
            return AgentExecOutcome::Failed(preserved(e));
        }
    };
    let transport: Arc<dyn HostModelTransport> = Arc::new(http_transport);

    // Reuse the thread's live confined `AgentService` across follow-up turns when grant, model,
    // and opt-in Peer Handoffs toggle match, preserving Nanocode Pi multi-turn context in memory.
    let (peer_data_dir, peer_enabled_now, peer_private_terms) = target
        .inner
        .upgrade()
        .map(|arc| {
            let data_dir = {
                let g = arc.lock().expect("service lock");
                super::active_data_dir(&g)
            };
            // Legacy peer tools disclose project-local identifiers. Only opaque actions may reach a cloud parent.
            let local = {
                let g = arc.lock().expect("service lock");
                g.workspace_agent
                    .thread_by_id(&task.thread_id)
                    .is_some_and(|t| {
                        t.allows_local_tools(
                            super::ChatMode::Agent,
                            wire_to_profile(&g.meta.security_profile),
                            g.meta.offline_session_enforced,
                        )
                    })
                    && !g.workspace_agent.paranoid_mode
            };
            let enabled = local
                && !task.voice_assignment
                && crate::domains::peer_bridge::is_project_handoffs_enabled(
                    &data_dir,
                    &task.grant.root_path,
                );
            let terms = if enabled {
                crate::domains::peer_bridge::private_terms(&data_dir)
            } else {
                Vec::new()
            };
            (Some(data_dir), enabled, terms)
        })
        .unwrap_or((None, false, Vec::new()));
    let reusable = target.inner.upgrade().and_then(|arc| {
        let g = arc.lock().expect("service lock");
        g.workspace_agent
            .agent_sessions
            .get(&task.thread_id)
            .and_then(|s| {
                let same_scope = s.grant_id == task.grant.id
                    && s.grant_generation == task.grant.generation
                    && s.preference_revision == task.pref_rev
                    && g.preferences.revision_counter == task.pref_rev
                    && s.pinned_model == pinned_model
                    && s.service.has_peer_tool_handler() == peer_enabled_now;
                if !same_scope {
                    return None;
                }
                matches!(
                    s.service.observe().phase,
                    SessionPhase::Ready | SessionPhase::Applied | SessionPhase::Review
                )
                .then(|| Arc::clone(&s.service))
            })
    });
    let agent_service = if let Some(svc) = reusable {
        if svc.observe().phase == SessionPhase::Review {
            svc.resolve_external_review(None);
        }
        if !task.pending_agent_notes.is_empty() {
            svc.push_context_notes(task.pending_agent_notes.clone());
        }
        svc
    } else {
        let svc = Arc::new(AgentService::workspace(AgentServiceConfig::default()));
        svc.set_worker_binary(task.prepared.worker_bin.clone());
        if peer_enabled_now && let Some(data_dir) = peer_data_dir {
            svc.set_peer_tool_handler(Some(Arc::new(
                crate::domains::peer_bridge::DesktopPeerToolHandler::new(
                    data_dir,
                    peer_private_terms,
                    target.inner.clone(),
                ),
            )));
        }
        if let Err(e) = svc.choose_project(
            &task.grant.root_path,
            &pinned_model,
            &task.prepared.model_label,
        ) {
            door_srv.shutdown().await;
            return AgentExecOutcome::Failed(preserved(format!(
                "Could not bind folder grant: {e}."
            )));
        }
        let mut init_notes = task.prior_history_notes.clone();
        init_notes.extend(task.pending_agent_notes.iter().cloned());
        if !init_notes.is_empty() {
            svc.push_context_notes(init_notes);
        }
        let registered = target.inner.upgrade().map(|arc| {
            let mut g = arc.lock().expect("service lock");
            let live_ok = !g.meta.locked
                && !task.cancel.is_cancelled()
                && g.preferences.revision_counter == task.pref_rev
                && !g.workspace_agent.gate_store.is_tombstoned(&task.thread_id)
                && g.workspace_agent
                    .thread_by_id(&task.thread_id)
                    .is_some_and(|t| t.active_run_generation == target.run_gen);
            if !live_ok {
                return Err(());
            }
            let prev = g.workspace_agent.agent_sessions.insert(
                task.thread_id.clone(),
                super::ThreadAgentSession {
                    grant_id: task.grant.id.clone(),
                    grant_generation: task.grant.generation,
                    preference_revision: task.pref_rev,
                    pinned_model: pinned_model.clone(),
                    service: Arc::clone(&svc),
                },
            );
            Ok(prev.map(|p| p.service))
        });
        match registered {
            Some(Ok(Some(prev_svc))) => {
                prev_svc.revoke_project_grant();
                let _ = prev_svc.clear().await;
            }
            Some(Ok(None)) => {}
            _ => {
                let cleanup = svc.clear().await;
                door_srv.shutdown().await;
                if cleanup.phase == SessionPhase::StopUnconfirmed {
                    return AgentExecOutcome::Stopped(Err(cleanup.last_error.unwrap_or_else(
                        || "Cloak could not confirm that the Agent worker exited.".into(),
                    )));
                }
                return AgentExecOutcome::StoppedBeforeSend(
                    "Confined agent turn stopped before worker startup.",
                );
            }
        }
        svc
    };
    let pacing_gate = service.get().skycloak_register_pacing_gate(
        &task.thread_id,
        task.run_gen,
        (task.prepared.is_local_builtin && task.route_id == "local")
            .then_some((task.policy_epoch, task.asst_msg_id)),
    );
    agent_service.set_pacing_gate(Some(pacing_gate.clone()));
    #[cfg(feature = "pack-peer-bridge")]
    if let Some(note) = crate::domains::nanocode::delegation::continuation(service.get(), task) {
        agent_service.push_context_notes(vec![note]);
    }
    let task_tools = crate::domains::nanocode::Task::workspace(
        service.get(),
        task,
        &pinned_model,
        pacing_gate,
        transport.clone(),
    );
    let prior_msg_count = agent_service.observe().messages.len();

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
                if let Some(stage) = snap.progress_stage {
                    use cloak_agent_client::ProgressStage;
                    let detail = snap.progress_detail.unwrap_or_else(|| {
                        match stage {
                            ProgressStage::StartingModel => "Starting model…",
                            ProgressStage::WaitingForModel => "Thinking…",
                            ProgressStage::ReadingFile => "Reading file…",
                            ProgressStage::ProposingPatch => "Preparing changes…",
                            ProgressStage::BridgingPeer => "Connecting to peer…",
                            ProgressStage::SelectingPassages => "Finding relevant passages…",
                            ProgressStage::Answering => "Writing reply…",
                        }
                        .into()
                    });
                    step = step.saturating_add(1).min(99);
                    set_thread_activity(&t_obs, detail, step);
                }
            }
        }
    });

    let checkpoint = |call_id: &str, name: &str, result: Option<&str>| {
        service
            .get()
            .checkpoint_chat_tool(&task.thread_id, task.run_gen, call_id, name, result)?;
        // A result belongs to the original attempt even if Stop arrived while it ran.
        if result.is_none() {
            let g = service.get().lock_inner();
            if task.cancel.is_cancelled()
                || g.meta.locked
                || g.meta.policy_epoch != task.policy_epoch
                || g.workspace_agent
                    .current_grant(&task.grant.id, task.grant.generation)
                    .is_none()
            {
                return Err("Agent access changed before the tool could run.".to_owned());
            }
        }
        Ok(())
    };
    // Keep the spoken request unchanged in the transcript and any recovered draft.
    let prompt = if task.voice_assignment {
        format!(
            "You are Nanocode. The local project is already open. Read named files with read_file. \
             If you need a filename, ask for it instead of guessing. No peers are available. \
             Quill handles second opinions after your answer. Report only your own findings in one sentence.\n\n{}",
            task.prompt
        )
    } else {
        task.prompt.clone()
    };
    let mut outcome = if task.cancel.is_cancelled() {
        AgentExecOutcome::StoppedBeforeSend("Confined agent turn stopped before worker launch.")
    } else {
        tokio::select! {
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
            r = agent_service.run_turn(
                prompt, transport, Some(policy_fn), Some(&task_tools), checkpoint,
            ) => match r {
                Ok(snap) => AgentExecOutcome::Completed(
                    Box::new(snap),
                    prior_msg_count,
                    active_upstream.take_meta(),
                    upstream_url,
                    started.elapsed().as_millis() as u64,
                ),
                Err(e) if active_upstream.take_meta().request_started => {
                    AgentExecOutcome::Interrupted(format!("Agent turn interrupted. {e}"))
                }
                Err(e) => AgentExecOutcome::Failed(format!("Agent turn failed: {e}. Your draft was preserved.")),
            },
        }
    };
    if task.voice_assignment
        && let AgentExecOutcome::Completed(snap, ..) = &mut outcome
    {
        task_tools.review_voice_answer(snap, prior_msg_count).await;
    }
    progress_task.abort();
    let _ = progress_task.await;
    service
        .get()
        .skycloak_unregister_pacing_gate(&task.thread_id, task.run_gen);
    let uncertain_calls = agent_service.observe().uncertain_calls;
    if !uncertain_calls.is_empty() {
        service
            .get()
            .skycloak_record_uncertain_calls(uncertain_calls);
    }
    // Keep the confined worker alive across completed turns for follow-up continuity; tear it down
    // immediately on failure, Stop, or if lock/revoke/delete already evicted it from the map.
    let keep_session = matches!(outcome, AgentExecOutcome::Completed(..))
        && !task.cancel.is_cancelled()
        && target.inner.upgrade().is_some_and(|arc| {
            let g = arc.lock().expect("service lock");
            g.preferences.revision_counter == task.pref_rev
                && g.workspace_agent
                    .agent_sessions
                    .get(&task.thread_id)
                    .is_some_and(|s| Arc::ptr_eq(&s.service, &agent_service))
        });
    if !keep_session {
        if let Some(arc) = target.inner.upgrade() {
            let mut g = arc.lock().expect("service lock");
            if g.workspace_agent
                .agent_sessions
                .get(&task.thread_id)
                .is_some_and(|s| Arc::ptr_eq(&s.service, &agent_service))
            {
                g.workspace_agent.agent_sessions.remove(&task.thread_id);
            }
        }
        if !matches!(outcome, AgentExecOutcome::Stopped(Err(_))) {
            let cleanup = agent_service.clear().await;
            if cleanup.phase == SessionPhase::StopUnconfirmed {
                if let AgentExecOutcome::Completed(snap, ..) = &mut outcome {
                    snap.phase = cleanup.phase;
                    snap.last_error = cleanup.last_error;
                } else {
                    outcome =
                        AgentExecOutcome::Stopped(Err(cleanup.last_error.unwrap_or_else(|| {
                            "Cloak could not confirm that the Agent worker exited.".into()
                        })));
                }
            }
        }
    }
    door_srv.shutdown().await;
    drop(active_upstream);
    drop(_pass_guard);
    outcome
}

pub(crate) fn spawn_agent_turn(bridge: &RuntimeBridge, task: AgentTurnTask) {
    drop(bridge.spawn(async move {
        let target = StreamTarget {
            inner: task.inner.clone(),
            thread_id: task.thread_id.clone(),
            run_gen: task.run_gen,
            policy_epoch: task.policy_epoch,
            asst_msg_id: task.asst_msg_id,
        };
        let outcome = execute_agent_inner(&target, &task, &task.service).await;
        let service = task.service.clone();
        let job_id = task.job_id;
        let run_gen = task.run_gen;
        let state = match outcome {
            AgentExecOutcome::StoppedBeforeSend(msg) => target
                .inner
                .upgrade()
                .and_then(|arc| {
                    let unsent = UnsentTurnRestore {
                        user_msg_id: task.user_msg.id,
                        draft: task.user_msg.content,
                        attachments: task.dispatched_attachments,
                        pending_agent_notes: task.pending_agent_notes,
                        acquired_route_lock: task.acquired_route_lock,
                    };
                    target
                        .begin_commit(
                            &mut arc.lock().expect("service lock"),
                            Some(Ok(msg)),
                            Some(unsent),
                        )
                        .err()
                })
                .unwrap_or(JobState::StopUnconfirmed),
            AgentExecOutcome::Stopped(stop_res) => target
                .inner
                .upgrade()
                .and_then(|arc| {
                    target
                        .begin_commit(&mut arc.lock().expect("service lock"), Some(stop_res), None)
                        .err()
                })
                .unwrap_or(JobState::StopUnconfirmed),
            AgentExecOutcome::Completed(snap, prior_msg_count, obs, upstream_url, elapsed_ms) => {
                commit_agent_success(
                    &target,
                    &task,
                    *snap,
                    prior_msg_count,
                    obs,
                    upstream_url,
                    elapsed_ms,
                )
            }
            AgentExecOutcome::Failed(reason) => commit_agent_failure(&target, task, reason, false),
            AgentExecOutcome::Interrupted(reason) => {
                commit_agent_failure(&target, task, reason, true)
            }
        };
        let saved = tokio::task::spawn_blocking(move || {
            #[cfg(feature = "pack-peer-bridge")]
            if state != JobState::Completed {
                crate::domains::nanocode::delegation::stop_matching(
                    service.get(),
                    Some(job_id),
                    None,
                );
            }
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

fn commit_agent_failure(
    target: &StreamTarget,
    task: AgentTurnTask,
    reason: String,
    sent: bool,
) -> JobState {
    let Some(arc) = target.inner.upgrade() else {
        return JobState::StopUnconfirmed;
    };
    let mut g = arc.lock().expect("service lock");
    if let Err(state) = target.begin_commit(&mut g, None, None) {
        return state;
    }
    if let Some(t) = target.current_thread(&mut g.workspace_agent) {
        if sent || t.save.has_tool_attempt(task.run_gen) {
            t.clear_streaming_flags();
            t.mark_needs_review(reason, Some("agent_error"));
            target.finish(&mut g, RunTerminalKind::PreservePartial);
            return JobState::Failed;
        }
        restore_failed_turn(
            t,
            UnsentTurnRestore {
                user_msg_id: task.user_msg.id,
                draft: task.user_msg.content,
                attachments: task.dispatched_attachments,
                pending_agent_notes: task.pending_agent_notes,
                acquired_route_lock: task.acquired_route_lock,
            },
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
    policy_snap: &PolicySnapshot,
) -> StagedPatch {
    let original_text = prop.original_text.clone();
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
    StagedPatch::new(
        format!("patch-{}", &Uuid::new_v4().simple().to_string()[..8]),
        grant,
        pref_rev,
        format!("{} · staged edit", prop.relative_path),
        citations,
        edits,
        Some(policy_snap),
    )
}

fn commit_agent_success(
    target: &StreamTarget,
    task: &AgentTurnTask,
    snap: AgentSessionSnapshot,
    prior_msg_count: usize,
    obs: ObservedAgentMeta,
    upstream_url: String,
    wall_elapsed_ms: u64,
) -> JobState {
    let turn_msgs = snap.messages.get(prior_msg_count..).unwrap_or(&[]);
    let turn_assistant = turn_msgs.iter().rev().find(|m| m.role == "assistant");
    let raw_reply_text = turn_assistant
        .map(|m| m.text.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if snap.pending_request.is_some() {
                "Requested approval.".into()
            } else if let Some(prop) = &snap.staged_proposal {
                format!("Review the change to {}.", prop.relative_path)
            } else {
                format!("Inspected {}. No changes proposed.", task.grant.name)
            }
        });
    let turn_sources_read = turn_assistant
        .map(|m| m.sources_read.clone())
        .unwrap_or_default();
    // Guard completion text BEFORE locking `self.inner` (guard reads service `data_dir()`).
    let guarded = matches!(task.route_id.as_str(), "local" | "external_local").then(|| {
        task.service
            .get()
            .guard_local_completion_text(&raw_reply_text)
    });
    let Some(arc) = task.inner.upgrade() else {
        return JobState::StopUnconfirmed;
    };
    let mut g = arc.lock().expect("service lock");
    let cleanup_issue = (snap.phase == SessionPhase::StopUnconfirmed).then(|| {
        snap.last_error
            .clone()
            .unwrap_or_else(|| "Cloak could not confirm that the Agent worker exited.".into())
    });
    let stopping = task.cancel.is_cancelled() || g.meta.policy_epoch != target.policy_epoch;
    let stop = cleanup_issue
        .as_ref()
        .filter(|_| stopping)
        .map(|reason| Err(reason.clone()));
    if let Err(state) = target.begin_commit(&mut g, stop, None) {
        return state;
    }
    let policy_snap = agent_policy(&g);
    let Some(t) = target.current_thread(&mut g.workspace_agent) else {
        return JobState::StopUnconfirmed;
    };
    let mut trace_steps: Vec<WorkTraceStep> = turn_sources_read
        .iter()
        .map(|path| {
            trace_step(
                WorkTraceStepKind::Nanocode,
                "read_file",
                path.clone(),
                WorkTraceVerdict::Allowed,
            )
        })
        .collect();
    if let Some(timings) = &snap.last_timings
        && (timings.model_calls > 0 || timings.tool_calls > 0)
    {
        let mut s = trace_step(
            WorkTraceStepKind::Nanocode,
            "local_agent_loop",
            format!(
                "{} model call(s) · {} tool call(s)",
                timings.model_calls, timings.tool_calls
            ),
            WorkTraceVerdict::Allowed,
        );
        s.elapsed_ms = timings.total_ms;
        trace_steps.push(s);
    }
    let reply_text = match guarded {
        Some(rep) if rep.loop_detected => {
            trace_steps.push(trace_step(
                WorkTraceStepKind::Decode,
                "repetition_guard",
                format!("Trimmed {} repeated token(s)", rep.trimmed_tokens),
                WorkTraceVerdict::Masked,
            ));
            apply_guarded_repetition(
                t,
                &rep.cleaned_text,
                rep.trimmed_tokens,
                rep.reason.as_deref(),
                raw_reply_text,
            )
        }
        _ => raw_reply_text,
    };
    let citations = if !turn_sources_read.is_empty() {
        turn_sources_read.clone()
    } else if let Some(prop) = &snap.staged_proposal {
        vec![prop.relative_path.clone()]
    } else {
        Vec::new()
    };
    if !turn_sources_read.is_empty() {
        t.log_event(
            "read",
            format!("Confined worker read: {}", turn_sources_read.join(", ")),
        );
    }
    let next_state = if let Some(prop) = &snap.staged_proposal {
        trace_steps.push(trace_step(
            WorkTraceStepKind::Nanocode,
            "propose_patch",
            format!(
                "{} (+{} / -{})",
                prop.relative_path, prop.added_lines, prop.removed_lines
            ),
            WorkTraceVerdict::Staged,
        ));
        t.clear_staged_review();
        t.check_recipe = CheckRecipe::default_for_paths(std::slice::from_ref(&prop.relative_path));
        t.review_state = Some(ReviewState::Proposed);
        t.staged_patch = Some(proposal_to_staged_patch(
            prop,
            &task.grant,
            task.pref_rev,
            citations.clone(),
            &policy_snap,
        ));
        t.log_event(
            "stage",
            format!(
                "Staged verified diff for {} with ApprovalBindingV3 (0 bytes written).",
                prop.relative_path
            ),
        );
        AgentRunState::ReviewReady
    } else {
        AgentRunState::Ready
    };
    if snap.pending_request.is_none()
        && let Some(assessment) = &snap.completion_assessment
    {
        use cloak_core::skycloak::CompletionVerdict;
        let verdict = match assessment.verdict {
            CompletionVerdict::VerifiedComplete => WorkTraceVerdict::Approved,
            CompletionVerdict::IncompleteNeedsEvidence => WorkTraceVerdict::Staged,
            CompletionVerdict::BlockedByUncertainCall => WorkTraceVerdict::Blocked,
        };
        trace_steps.push(trace_step(
            WorkTraceStepKind::Skycloak,
            "completion_assessor",
            assessment.summary.clone(),
            verdict,
        ));
    }
    for uc in &snap.uncertain_calls {
        trace_steps.push(trace_step(
            WorkTraceStepKind::Skycloak,
            format!("uncertain_call:{}", uc.tool_name),
            format!("{} ({})", uc.interrupted_reason, uc.uncertain_call_id),
            WorkTraceVerdict::Blocked,
        ));
    }
    let elapsed_ms = snap
        .last_timings
        .as_ref()
        .map(|tm| tm.total_ms)
        .filter(|&ms| ms > 0)
        .unwrap_or(wall_elapsed_ms);
    if obs.masked_total > 0 {
        let mut s = trace_step(
            WorkTraceStepKind::Route,
            "privacy_shield",
            format!(
                "Masked {} sensitive item(s) before cloud dispatch",
                obs.masked_total
            ),
            WorkTraceVerdict::Masked,
        );
        s.redaction_count = obs.masked_total;
        trace_steps.push(s);
    }
    if let Some(earlier) = t.work_traces.get(&target.asst_msg_id) {
        trace_steps.splice(..0, earlier.steps.iter().cloned());
    }
    let work_trace = (!trace_steps.is_empty()).then_some(WorkTraceSummary {
        elapsed_ms,
        steps: trace_steps,
    });
    let receipt = build_honest_receipt(ReceiptBuildInput {
        turn_id: format!("turn-{}", target.asst_msg_id),
        route_id: &task.route_id,
        requested_model: &task.prepared.model_label,
        observed_model: obs.observed_model,
        served_host: Some(format!("Cloak Agent worker ({upstream_url})")),
        obs_usage: observed_tokens(obs.input_tokens, obs.output_tokens),
        obs_cost: obs.cost_micros,
        is_local: task.prepared.is_local_builtin,
        text_lens: (task.user_msg.content.len(), reply_text.len()),
        verification_override: obs.verification_override,
        near_proof: None,
    });
    let (next_state, job_state) = match cleanup_issue {
        Some(reason) => (
            AgentRunState::NeedsReview { reason },
            JobState::StopUnconfirmed,
        ),
        None => {
            g.skycloak.last_completion_assessment = snap.completion_assessment;
            // The child owns the pending approval. The parent turn finished without applying any edits.
            (next_state, JobState::Completed)
        }
    };
    target.complete_turn(
        &mut g,
        receipt,
        task.user_msg.clone(),
        CompletedTurnReply {
            text: reply_text,
            citations,
            work_trace,
        },
        next_state,
    );
    job_state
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
    if let Some(t) = g.workspace_agent.thread_mut_by_id(&target.thread_id)
        && t.active_run_generation == target.run_gen
        && matches!(
            t.run_state,
            AgentRunState::Preparing | AgentRunState::Running { .. }
        )
        && route_allowed_for_posture(t.effective_route_id(), profile, offline)
    {
        t.append_streaming_delta(target.asst_msg_id, delta);
        let notify = t.save.take_stream_update();
        // Join an existing chat writer or own this checkpoint. In both cases disk
        // I/O runs outside the service lock, including during Stop or a draft save.
        let drain = t.save.stream_checkpoint_due()
            && !g
                .workspace_agent
                .chat_writes
                .contains_key(&target.thread_id);
        if drain {
            g.workspace_agent
                .chat_writes
                .insert(target.thread_id.clone(), Default::default());
        }
        saved_chat::on_stream_delta_locked(
            &mut g,
            &target.thread_id,
            target.run_gen,
            target.asst_msg_id,
        );
        if notify {
            broadcast_workspace_update(&mut g, Some(target.thread_id.clone()));
        }
        if drain {
            drop(DesktopService::drain_chat_writes(
                &arc,
                g,
                &target.thread_id,
            ));
        }
    }
}

impl DesktopService {
    /// Runs full Stage 1 Intel TDX + NVIDIA GPU TEE appraisal via the bundled `cloak-near`
    /// sidecar without downgrading Tor requirements.
    pub async fn verify_near_attestation_live(
        &self,
        model: String,
        via_tor: bool,
        tor_proxy: Option<String>,
        proof_age_secs: u64,
        require_pq: bool,
    ) -> Result<(String, TurnNearProof), String> {
        let sidecar = locate_near_sidecar().ok_or_else(|| {
            "NEAR AI hardware appraisal requires the bundled `cloak-near` helper, \
             which is not installed here."
                .to_owned()
        })?;
        let (_tor_guard, near_route, route_note) = if via_tor {
            let proxy = tor_proxy.ok_or_else(|| {
                "Tor routing is required for NEAR AI, but no live managed Tor proxy is available."
                    .to_owned()
            })?;
            attestation_route(Some(proxy)).map_err(AskFailure::into_message)?
        } else {
            (None, NearRoute::Direct, "")
        };
        let target_model = if model.trim().is_empty() {
            DEFAULT_NEAR_MODEL.to_owned()
        } else {
            model
        };
        let client = NearSidecarClient::new(sidecar);
        let proof = client
            .check(&target_model, near_route, proof_age_secs, require_pq)
            .await
            .map_err(|e| e.message)?;
        let summary = format!("{}{route_note}", proof.summary());
        let turn_proof = build_turn_near_proof(&proof, None);
        Ok((summary, turn_proof))
    }
}

#[cfg(test)]
mod runtime_regression_tests {
    use super::*;
    use crate::ChatMode;
    use crate::domains::types::LifecycleEvent;
    use crate::domains::workspace_agent::RouteLock;

    #[test]
    fn append_stream_delta_checks_effective_locked_route_not_selected_route() {
        let dir = tempfile::TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::LocalOnly,
        ))
        .unwrap();
        let (tid, run_gen, policy_epoch, asst_id) = {
            let mut g = svc.lock_inner();
            let tid = g.workspace_agent.active_thread_id.clone();
            let (_, asst_id) = g.workspace_agent.allocate_turn("hi", ChatMode::Ask);
            let t = g.workspace_agent.thread_mut_by_id(&tid).unwrap();
            t.selected_route_id = "local".into();
            t.locked_route = Some(RouteLock {
                route_id: "venice".into(),
                model_id: Some("llama-3.3-70b".into()),
                model_name: "Llama 3.3 70B".into(),
                privacy_label: "Zero-retention cloud".into(),
                is_cloud: true,
            });
            t.push_message(WorkspaceMessage::new(
                asst_id,
                "assistant",
                String::new(),
                ChatMode::Ask,
                Vec::new(),
                true,
            ));
            (tid, t.active_run_generation, g.meta.policy_epoch, asst_id)
        };
        let target = StreamTarget {
            inner: Arc::downgrade(&svc.inner),
            thread_id: tid.clone(),
            run_gen,
            policy_epoch,
            asst_msg_id: asst_id,
        };
        // Under LocalOnly, streaming into a thread whose locked_route is cloud ("venice")
        // MUST be dropped even when selected_route_id says "local".
        append_stream_delta(&target, "leaked cloud chunk");
        let thread = svc.workspace_thread_by_id(&tid).unwrap();
        let asst = thread.messages.iter().find(|m| m.id == asst_id).unwrap();
        assert!(
            asst.content.is_empty(),
            "cloud-locked stream delta leaked under LocalOnly: {:?}",
            asst.content
        );
    }

    #[test]
    fn reasoning_effort_maps_cleanly_to_local_and_cloud_wire_payloads() {
        // Local wire mapping across all 4 effort tiers.
        let base_local = serde_json::to_vec(&json!({
            "model": "qwen3-4b",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true
        }))
        .unwrap();
        for (effort, wire, budget) in [
            (ReasoningEffort::Low, "low", 512),
            (ReasoningEffort::Medium, "medium", 2_048),
            (ReasoningEffort::High, "high", 6_144),
            (ReasoningEffort::Max, "max", 16_384),
        ] {
            let out = apply_local_reasoning_effort(&base_local, effort);
            let v: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(v["reasoning_effort"], json!(wire));
            assert_eq!(v["reasoning_max_tokens"], json!(budget));
            assert_eq!(v["chat_template_kwargs"]["enable_thinking"], json!(true));
            assert_eq!(v["chat_template_kwargs"]["thinking_budget"], json!(budget));
        }

        // Explicit global disable (`enable_thinking: false`) is respected.
        let disabled = serde_json::to_vec(&json!({
            "model": "qwen3-4b",
            "reasoning_effort": "none",
            "chat_template_kwargs": { "enable_thinking": false }
        }))
        .unwrap();
        let kept = apply_local_reasoning_effort(&disabled, ReasoningEffort::Max);
        let kept_val: Value = serde_json::from_slice(&kept).unwrap();
        assert_eq!(kept_val["reasoning_effort"], json!("none"));
        assert_eq!(
            kept_val["chat_template_kwargs"]["enable_thinking"],
            json!(false)
        );

        // Cloud wire mapping attaches `reasoning_effort` on standard routes and skips Incognito.
        let mut cloud_venice = json!({ "model": "llama-3.3-70b", "messages": [] });
        resolve_effort_for_route(
            &mut cloud_venice,
            ReasoningEffort::High,
            DoorRoute::Venice,
            false,
        );
        assert_eq!(cloud_venice["reasoning_effort"], json!("high"));

        let mut cloud_incognito = json!({ "model": "deepseek", "messages": [] });
        resolve_effort_for_route(
            &mut cloud_incognito,
            ReasoningEffort::Max,
            DoorRoute::OrbioIncognito,
            false,
        );
        assert!(cloud_incognito.get("reasoning_effort").is_none());
    }
}
