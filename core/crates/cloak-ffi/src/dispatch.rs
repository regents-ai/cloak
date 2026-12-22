//! Stateless domain dispatchers for `cloak_ffi_invoke`.

mod boundless;
mod monerium;
mod nostrface;
mod visa;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::benchmarks::{
    self as bench, BenchEnvelope, BenchError, BenchPayload, BenchProgress, BenchRunConfig,
    BenchStore, BenchSubmissionReceipt, BenchSuiteKind, ToolCallResponse,
};
use cloak_core::bridge::{BridgeAsset, CrossRailBridgePolicy};
use cloak_core::cloud_usage::csv_formula_safe;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::encrypted_kv_cache::{DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode};
use cloak_core::firewall::{FirewallLevel, FirewallPreset, FirewallSettingsSnapshot};
use cloak_core::firewall_demo::run_secret_firewall_demo;
use cloak_core::gguf::parse_gguf_header_path;
use cloak_core::job_record::{self, JobRecord};
use cloak_core::library_archive::{open_raw_envelope, seal_raw_envelope};
use cloak_core::local_models_studio::{ConnectedAppModelSpec, ExecutionProfile, HfInspectConfig, ModelArtifact, PinnedArtifactStore, SmokeCheckRequest, inspect_hf_gguf_repo, inspect_hf_mlx_repo, inspect_local_gguf_file, inspect_local_mlx_dir, is_apple_silicon_host, run_loopback_smoke_check, search_hf_gguf_repos, search_hf_mlx_repos};
use cloak_core::local_models_workflows::{CompareProfilesRequest, EscalationBuildRequest, ExtendedEvalRequest, OfflineReadinessInput, check_offline_readiness, compare_two_profiles, detect_platform_isolation_posture, export_model_recipe_bundle, export_pinned_models_for_mobile_companion, import_model_recipe_bundle, prepare_cloud_escalation_bundle, run_extended_evaluation};
use cloak_core::mcp_firewall::{MCPFirewallEngine, MCPFirewallPolicy};
use cloak_core::models::{DEFAULT_HUGGINGFACE_BASE_URL, ModelDownloadProgress, ModelFileSpec, OFFLINE_DATASETS_JSON, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, RewordingTier, TESTED_LOCAL_MODELS_JSON, check_model_updates, default_user_overrides_path, delete_model_preserving_shared_sidecars, detect_gpu_backend, detect_system_memory_gib, find_curated_model, is_safe_model_id, load_curated_catalog, load_user_model_overrides, local_weight_search_roots, recommended_for_hardware, reuse_cached_model_file, rewording_model_for_tier, scan_all_installed_models};
use cloak_core::neural_pii::{NeuralPiiManager, NeuralSpanDetector};
use cloak_core::opengradient::{OpenGradientError, service::{OpenGradientDispatchCtx, OpenGradientService}};
use cloak_core::orbio::{policy::validate_incognito_openai_compat_request, service::{OrbioDispatchCtx, OrbioService}};
use cloak_core::prime::{PRIME_LOCAL_SPEND_CAP_DISCLAIMER, parse_prime_models};
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy};
use cloak_core::provider_catalog::{CatalogStore, SignedCatalog};
use cloak_core::provider_registry::{ProviderRegistry, RuntimePrivacyContext};
use cloak_core::private_inbox::{is_refused_secret_file, safe_library_slug};
use cloak_core::rag::{MarkdownNoteMetadata, extract_safe_query_terms, is_allowed_rag_file};
use cloak_core::regents_account::{canonical_link_poll_message, compute_pkce_s256_challenge, generate_pkce_pair, verify_link_poll_signature};
use cloak_core::scrub_engine::ScrubEngine;
use cloak_core::secrets_broker as sb;
use cloak_core::security_profile::{DoorRoute, SecurityProfile, evaluate_network_policy_verdict};
use cloak_core::spend_guard::SpendPolicy;
use cloak_core::state::{DEFAULT_DOOR_PORT, SmartPrivatePreset};
use cloak_core::storage::default_data_dir;
use cloak_core::surplus::{SurplusPaymentResponse, SurplusX402Terms};
use cloak_core::taskmarket::{CallerAuth, DeviceGrantPatch, EvmSecp256k1Signer, TaskmarketConfigPatch, TaskmarketController, TaskmarketDispatchCtx, TaskmarketDispatchError, dispatch_taskmarket_action, is_shared_taskmarket_action, taskmarket_agent_config_snippet, taskmarket_mcp_tool_definitions};
use cloak_core::trust_bundle::formal_verification_catalog;
use cloak_core::vault::{VaultEntry, WalletRecoveryVault, derive_evm_address_from_key};
use cloak_core::{AgentAutoWirer, DetectedCodingTool, LocalToolDetector, PrimeModelProfile, TargetShell};
use cloak_door::anthropic::AnthropicBridge;
use cloak_door::decisions::{DecisionEngine, DecisionRequest};
use cloak_door::failover::{ProviderHealth, classify_routing_outcome, select_auto_routes};
use cloak_door::local_server::{
    ExecutionRequirements, TargetEvidence, check_external_capability_guard,
    discover_loopback_servers_with_custom, evaluate_target_candidates, format_muse_inference_error,
    format_omlx_error, is_loopback_url, verify_strict_model_echo,
};
use cloak_door::responses::ResponsesBridge;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{FfiError, FfiResult, b64_decode, b64_encode, parse_params, parse_timestamp, val};

#[path = "dispatch/agent.rs"]
mod agent;
#[path = "dispatch/adaptive.rs"]
mod adaptive;
mod gnosis_vpn;

fn ffi_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(4, 8))
            .unwrap_or(4);
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
            .expect("cloak-ffi tokio runtime")
    })
}
const MAX_FINISHED_DOWNLOAD_TASKS: usize = 32;
const MAX_OPENROUTER_PKCE_SESSIONS: usize = 32;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadTaskSnapshot {
    task_id: String, model_id: String, status: String, progress: Option<ModelDownloadProgress>,
    error: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] receipt: Option<cloak_core::VerifiedInstallReceipt>,
}
struct AsyncTaskEntry<S> {
    cancel: Arc<AtomicBool>,
    finished_seq: AtomicU64,
    snapshot: Mutex<S>,
}

impl<S> AsyncTaskEntry<S> {
    fn new(snapshot: S) -> Arc<Self> {
        Arc::new(Self {
            cancel: Arc::new(AtomicBool::new(false)),
            finished_seq: AtomicU64::new(0),
            snapshot: Mutex::new(snapshot),
        })
    }
}

fn cancel_async_task<S>(tasks: &Mutex<HashMap<String, Arc<AsyncTaskEntry<S>>>>, task_id: &str) -> bool {
    tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(task_id)
        .is_some_and(|entry| {
            entry.cancel.store(true, Ordering::SeqCst);
            true
        })
}

fn finish_async_task<S>(
    tasks: &Mutex<HashMap<String, Arc<AsyncTaskEntry<S>>>>,
    entry: &AsyncTaskEntry<S>,
) {
    entry.finished_seq.store(next_download_finish_seq(), Ordering::Release);
    prune_finished_tasks(&mut tasks.lock().unwrap_or_else(|e| e.into_inner()));
}

#[derive(Debug, Clone)]
struct ActiveModelPolicyState { security_profile: SecurityProfile, offline_session_enforced: bool, policy_epoch: u64, synced: bool }
fn active_model_policy() -> &'static Mutex<ActiveModelPolicyState> {
    static P: OnceLock<Mutex<ActiveModelPolicyState>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(ActiveModelPolicyState { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: false, policy_epoch: 0, synced: false }))
}
fn synced_model_policy() -> ActiveModelPolicyState {
    active_model_policy().lock().unwrap_or_else(|e| e.into_inner()).clone()
}
fn resolve_control_plane_policy(
    synced: &ActiveModelPolicyState,
    caller_profile: Option<SecurityProfile>,
    caller_offline: bool,
    tor_routed: bool,
    label: &str,
    err_code: &str,
) -> Result<(SecurityProfile, bool), FfiError> {
    let eff_offline = caller_offline || (synced.synced && synced.offline_session_enforced);
    let eff_profile = if synced.synced { synced.security_profile } else { caller_profile.unwrap_or(synced.security_profile) };
    cloak_model_share::openface::check_control_plane_policy(eff_profile, eff_offline, tor_routed, label)
        .map_err(|e| FfiError::new(err_code, e.to_string()))?;
    Ok((eff_profile, eff_offline))
}
fn download_tasks() -> &'static Mutex<HashMap<String, Arc<AsyncTaskEntry<DownloadTaskSnapshot>>>> {
    static T: OnceLock<Mutex<HashMap<String, Arc<AsyncTaskEntry<DownloadTaskSnapshot>>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}
fn next_download_finish_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}
fn prune_finished_tasks<S>(map: &mut HashMap<String, Arc<AsyncTaskEntry<S>>>) {
    let mut finished: Vec<(u64, String)> = map
        .iter()
        .filter_map(|(k, v)| {
            let seq = v.finished_seq.load(Ordering::Acquire);
            (seq > 0).then(|| (seq, k.clone()))
        })
        .collect();
    if finished.len() <= MAX_FINISHED_DOWNLOAD_TASKS {
        return;
    }
    finished.sort_by_key(|(seq, _)| *seq);
    let drop_n = finished.len() - MAX_FINISHED_DOWNLOAD_TASKS;
    for (_, k) in finished.into_iter().take(drop_n) {
        map.remove(&k);
    }
}
fn shared_provider_health() -> &'static Mutex<ProviderHealth> {
    static H: OnceLock<Mutex<ProviderHealth>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(ProviderHealth::default()))
}
fn openrouter_pkce_sessions() -> &'static Mutex<HashMap<String, cloak_door::OpenRouterPkceSession>> {
    static S: OnceLock<Mutex<HashMap<String, cloak_door::OpenRouterPkceSession>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}
static NEURAL_PII_CACHE: cloak_core::PathKeyedCache<NeuralPiiManager> = cloak_core::PathKeyedCache::new();
fn get_or_open_kv_cache(dir: PathBuf, max_bytes: Option<u64>) -> Result<Arc<EncryptedKvCache>, FfiError> {
    static REG: OnceLock<Mutex<HashMap<PathBuf, Arc<EncryptedKvCache>>>> = OnceLock::new();
    let mut g = REG.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.get(&dir) { return Ok(Arc::clone(c)); }
    let cache = Arc::new(EncryptedKvCache::open(&dir, max_bytes.unwrap_or(DEFAULT_KV_CACHE_MAX_BYTES), KvCacheKeyMode::Ephemeral).map_err(|e| FfiError::failed("kv_cache_error", e))?);
    g.insert(dir, Arc::clone(&cache));
    Ok(cache)
}
fn get_or_open_orbio(data_dir: Option<PathBuf>) -> Arc<OrbioService> {
    OrbioService::shared(data_dir.unwrap_or_else(default_data_dir))
}

fn get_or_open_orbio_with_tor(data_dir: Option<PathBuf>, tor_socks_proxy: Option<String>) -> Arc<OrbioService> {
    let svc = get_or_open_orbio(data_dir);
    svc.set_tor_socks_proxy(tor_socks_proxy);
    svc
}

fn get_or_open_orbio_spend_ledger(dir: &std::path::Path) -> Arc<Mutex<cloak_core::SpendLedger>> {
    crate::handles::shared_spend_ledger(dir.join("wallet").join("spend-receipts.json"), 10_000)
}
fn orbio_err(e: cloak_core::OrbioError) -> FfiError { FfiError::new(e.code(), e.to_string()) }
fn opengradient_cli_auth_task() -> &'static Mutex<Option<tokio::task::JoinHandle<()>>> {
    static T: OnceLock<Mutex<Option<tokio::task::JoinHandle<()>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}
fn default_true() -> bool { true }
fn effective_regents_policy(profile: SecurityProfile, offline: bool) -> (SecurityProfile, bool) {
    let policy = synced_model_policy();
    let eff_offline = offline || (policy.synced && (policy.offline_session_enforced || policy.security_profile != SecurityProfile::PrivateCloud));
    let eff_profile = if policy.synced && policy.security_profile != SecurityProfile::PrivateCloud { policy.security_profile } else { profile };
    (eff_profile, eff_offline)
}
fn effective_science_policy(profile: SecurityProfile, offline: bool) -> (SecurityProfile, bool) {
    let policy = synced_model_policy();
    if !policy.synced { return (profile, offline); }
    let eff_profile = match (policy.security_profile, profile) {
        (SecurityProfile::LocalOnly, _) | (_, SecurityProfile::LocalOnly) => SecurityProfile::LocalOnly,
        (SecurityProfile::AnonCloud, _) | (_, SecurityProfile::AnonCloud) => SecurityProfile::AnonCloud,
        (SecurityProfile::PrivateCloud, SecurityProfile::PrivateCloud) => SecurityProfile::PrivateCloud,
    };
    (eff_profile, offline || policy.offline_session_enforced)
}
fn effective_science_policy_opt(profile: Option<SecurityProfile>, offline: bool) -> (Option<SecurityProfile>, bool) {
    let policy = synced_model_policy();
    if !policy.synced { return (profile, offline); }
    let eff_profile = match profile {
        Some(p) => effective_science_policy(p, offline).0,
        None => policy.security_profile,
    };
    (Some(eff_profile), offline || policy.offline_session_enforced)
}
fn default_host_ram_bytes(override_bytes: Option<u64>) -> u64 {
    override_bytes.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824))
}

fn resolve_dir(dir: Option<PathBuf>) -> PathBuf {
    dir.filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(default_data_dir)
}

fn parse_corpus_pairs(raw: Vec<[String; 2]>) -> Vec<(String, String)> {
    raw.into_iter().map(|[l, d]| (l, d)).collect()
}

fn persisted_policy_epoch(dir: &Path) -> u64 {
    cloak_core::PolicyEpochStore::open(dir)
        .current(Utc::now())
        .ok()
        .flatten()
        .map(|s| s.policy_epoch)
        .unwrap_or(0)
}

fn mcp_err((_, code, msg): (u16, &'static str, String)) -> FfiError {
    FfiError::new(code, msg)
}

fn async_val<T, E, Fut>(fut: Fut, map_err: impl FnOnce(E) -> FfiError) -> FfiResult
where
    T: Serialize,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    val(ffi_runtime().block_on(fut).map_err(map_err)?)
}

fn resolve_pinned_model_spec(
    model_spec: Option<ConnectedAppModelSpec>,
    data_dir: Option<PathBuf>,
) -> Option<ConnectedAppModelSpec> {
    model_spec.or_else(|| {
        let store = PinnedArtifactStore::open(&resolve_dir(data_dir));
        store.data.active_artifact_id.as_deref().and_then(|id| store.export_connected_app_spec(id))
    })
}

/// Read-only typed accessor over dynamic JSON FFI parameter maps.
struct JsonParams<'a>(&'a Value);

impl<'a> JsonParams<'a> {
    fn opt(&self, k: &str) -> Option<&'a str> {
        self.0.get(k).and_then(Value::as_str)
    }

    fn opt_trimmed(&self, k: &str) -> Option<&'a str> {
        self.opt(k).map(str::trim).filter(|s| !s.is_empty())
    }

    fn req(&self, k: &str) -> FfiResult<&'a str> {
        self.opt_trimmed(k)
            .ok_or_else(|| FfiError::invalid(format!("{k} is required")))
    }

    fn req_raw(&self, k: &str) -> FfiResult<&'a str> {
        self.opt(k).ok_or_else(|| FfiError::invalid(format!("{k} is required")))
    }

    fn req_u64(&self, k: &str) -> FfiResult<u64> {
        self.u64(k).ok_or_else(|| FfiError::invalid(format!("{k} is required")))
    }

    fn req_uuid(&self, k: &str) -> FfiResult<Uuid> {
        let s = self.req(k)?;
        Uuid::parse_str(s).map_err(|e| FfiError::invalid(format!("invalid {k}: {e}")))
    }

    fn field(&self, k: &str) -> FfiResult<Value> {
        self.0.get(k).cloned().ok_or_else(|| FfiError::invalid(format!("{k} is required")))
    }

    fn bool(&self, k: &str, default: bool) -> bool {
        self.0.get(k).and_then(Value::as_bool).unwrap_or(default)
    }

    fn u64(&self, k: &str) -> Option<u64> {
        self.0.get(k).and_then(Value::as_u64)
    }

    fn parse_opt<T: serde::de::DeserializeOwned>(&self, k: &str) -> Option<T> {
        self.0.get(k).and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    fn str_vec(&self, k: &str) -> Vec<String> {
        self.0
            .get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    }

    fn private_corpus(&self) -> Vec<(String, String)> {
        parse_corpus_pairs(self.parse_opt("privateCorpus").unwrap_or_default())
    }

    fn data_dir(&self) -> PathBuf {
        resolve_dir(self.opt("dataDir").map(PathBuf::from))
    }

    fn security_profile(&self, k: &str) -> SecurityProfile {
        self.parse_opt(k).unwrap_or(SecurityProfile::LocalOnly)
    }

    fn tor_socks_proxy(&self) -> Option<String> {
        self.opt("torSocksProxy").map(str::to_string)
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OpenFaceNetParams {
    data_dir: Option<PathBuf>,
    tor_socks_proxy: Option<String>,
    via_tor: bool,
    security_profile: Option<SecurityProfile>,
    offline_session_enforced: bool,
}

impl OpenFaceNetParams {
    fn dir(&self) -> PathBuf { resolve_dir(self.data_dir.clone()) }

    fn effective_policy(&self) -> (SecurityProfile, bool) {
        let synced = synced_model_policy();
        let prof = if synced.synced { synced.security_profile } else { self.security_profile.unwrap_or(synced.security_profile) };
        (prof, self.offline_session_enforced || (synced.synced && synced.offline_session_enforced))
    }

    fn raw_ctx(&self, mirror_url: Option<&str>) -> cloak_model_share::openface::ControlPlaneContext<'_> {
        let (profile, offline_session_enforced) = self.effective_policy();
        let via_tor = self.via_tor || cloak_model_share::openface::mirror_url_is_tor_onion(mirror_url);
        cloak_model_share::openface::ControlPlaneContext {
            tor_socks_proxy: self.tor_socks_proxy.as_deref(),
            via_tor,
            profile,
            offline_session_enforced,
        }
    }

    fn resolve_ctx(
        &self,
        mirror_url: Option<&str>,
        label: &str,
        err_code: &str,
    ) -> FfiResult<cloak_model_share::openface::ControlPlaneContext<'_>> {
        let synced = synced_model_policy();
        let tor_routed = self.via_tor || cloak_model_share::openface::mirror_url_is_tor_onion(mirror_url);
        let (profile, offline_session_enforced) = resolve_control_plane_policy(
            &synced, self.security_profile, self.offline_session_enforced, tor_routed, label, err_code,
        )?;
        Ok(cloak_model_share::openface::ControlPlaneContext {
            tor_socks_proxy: self.tor_socks_proxy.as_deref(),
            via_tor: tor_routed,
            profile,
            offline_session_enforced,
        })
    }
}

fn resolve_share_transfer_policy(
    dl: &ShareDownloadCommonParams,
    mirror_url: Option<&str>,
    dl_label: &str,
    cp_label: &str,
    err_code: &str,
) -> FfiResult<(SecurityProfile, bool, bool)> {
    use cloak_model_share::runtime::DownloadTransportMode;
    let synced = synced_model_policy();
    let eff_profile = if synced.synced { synced.security_profile } else { dl.security_profile };
    let eff_offline = dl.offline_session_enforced || (synced.synced && synced.offline_session_enforced);
    let wants_p2p = dl.use_p2p
        || matches!(dl.transport_mode, Some(DownloadTransportMode::P2pConfined | DownloadTransportMode::AutoHybrid));
    let src = if wants_p2p {
        cloak_core::ModelTransferSource::P2pDownload
    } else {
        cloak_core::ModelTransferSource::HttpsProvisioning
    };
    cloak_core::check_model_transfer_allowed(eff_profile, eff_offline, src, dl_label)
        .map_err(|e| FfiError::new(err_code, e))?;
    let tor_routed = dl.via_tor || cloak_model_share::openface::mirror_url_is_tor_onion(mirror_url);
    cloak_model_share::openface::check_control_plane_policy(eff_profile, eff_offline, tor_routed, cp_label)
        .map_err(|e| FfiError::new(err_code, e.to_string()))?;
    Ok((eff_profile, eff_offline, tor_routed))
}

fn map_openface_dl_err(prefix: &str, e: cloak_model_share::openface::OpenFaceError) -> FfiError {
    use cloak_model_share::openface::OpenFaceError;
    let suffix = match e {
        OpenFaceError::CatalogChanged => "catalog_changed",
        OpenFaceError::Stopped => "stopped",
        _ => "download_error",
    };
    FfiError::failed(format!("{prefix}_{suffix}"), e)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpCommonParams {
    name: String,
    #[serde(default)]
    arguments: Value,
    #[serde(default)]
    is_remote: bool,
    #[serde(default)]
    caller_label: Option<String>,
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    security_profile: Option<SecurityProfile>,
    #[serde(default)]
    offline_session_enforced: Option<bool>,
    #[serde(default)]
    tor_socks_port: Option<u16>,
    #[serde(default)]
    tor_socks_unix_path: Option<String>,
    #[serde(default)]
    private_terms: Vec<String>,
    #[serde(default)]
    private_corpus: Vec<[String; 2]>,
}

impl McpCommonParams {
    fn resolve_strict_policy(&self) -> FfiResult<(SecurityProfile, bool)> {
        let (profile, offline) = effective_science_policy(
            self.security_profile.unwrap_or(SecurityProfile::LocalOnly),
            self.offline_session_enforced.unwrap_or(false),
        );
        cloak_core::validate_remote_domain_mcp_call(&self.name, self.is_remote, Some(profile), offline)
            .map_err(mcp_err)?;
        Ok((profile, offline))
    }

    fn tor_proxy_url(&self) -> Option<String> {
        self.tor_socks_unix_path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.tor_socks_port.map(|port| format!("socks5h://127.0.0.1:{port}")))
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareDownloadCommonParams {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    include_patterns: Vec<String>,
    #[serde(default)]
    use_p2p: bool,
    #[serde(default)]
    transport_mode: Option<cloak_model_share::runtime::DownloadTransportMode>,
    #[serde(default)]
    allow_dht: bool,
    #[serde(default)]
    tor_socks_proxy: Option<String>,
    #[serde(default)]
    via_tor: bool,
    security_profile: SecurityProfile,
    #[serde(default)]
    offline_session_enforced: bool,
    #[serde(default)]
    explicit_p2p_consent: bool,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PoidhNetParams {
    #[serde(default)]
    security_profile: Option<SecurityProfile>,
    #[serde(default)]
    offline_session_enforced: bool,
    #[serde(default = "default_true")]
    prefer_tor: bool,
    #[serde(default)]
    tor_socks_proxy: Option<String>,
}

impl Default for PoidhNetParams {
    fn default() -> Self {
        Self {
            security_profile: None,
            offline_session_enforced: false,
            prefer_tor: true,
            tor_socks_proxy: None,
        }
    }
}

impl PoidhNetParams {
    fn effective(&self) -> (SecurityProfile, bool) {
        effective_science_policy(
            self.security_profile.unwrap_or(SecurityProfile::LocalOnly),
            self.offline_session_enforced,
        )
    }

    fn build_policy(self) -> cloak_core::poidh::PoidhRpcPolicy {
        let (profile, offline) = self.effective();
        cloak_core::poidh::PoidhRpcPolicy {
            profile,
            offline,
            prefer_tor: self.prefer_tor,
            tor_socks_proxy: self.tor_socks_proxy,
            rpc_url_override: None,
            allow_loopback_rpc_for_test: false,
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ZamaNetParams {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(flatten)]
    tor: PoidhNetParams,
    #[serde(default)]
    has_user_relayer_api_key: bool,
}

impl ZamaNetParams {
    fn resolve(&self) -> (PathBuf, SecurityProfile, bool) {
        let (profile, offline) = self.tor.effective();
        (resolve_dir(self.data_dir.clone()), profile, offline)
    }
}

pub fn dispatch(op: &str, params: Value) -> FfiResult {
    match op.split_once('.').map(|(ns, _)| ns).unwrap_or("") {
        "app_platform" => dispatch_app_platform(op, params),
        "adaptive" => adaptive::dispatch(op, params),
        "boundless" => boundless::dispatch(op, params),
        "privacy_shield" | "firewall" | "security_profile" | "scrub_engine" => dispatch_security(op, params),
        "vault" | "bridge" | "surplus" | "trust_bundle" | "job_record" | "cloud_usage" => dispatch_funds_and_cloud(op, params),
        "agents" | "mcp_firewall" | "chat" | "anthropic" | "responses" | "diagnostics" => dispatch_agents_and_bridges(op, params),
        "local_ai" => dispatch_local_ai(op, params),
        "models" | "gguf" => dispatch_models(op, params),
        "rag" | "library_archive" | "private_inbox" | "regents_account" | "secrets_broker" => dispatch_workspace_and_account(op, params),
        "local_server" | "failover" | "neural_pii" | "decisions" | "kv_cache" => dispatch_runtime(op, params),
        "providers" | "prime" | "catalog" | "openrouter" => dispatch_providers(op, params),
        "pearl" => dispatch_pearl(op, params),
        "blackthorn" => crate::blackthorn::dispatch(op, params, effective_science_policy),
        "gray" => crate::gray::dispatch(op, params, effective_science_policy, ffi_runtime()),
        "opengradient" => dispatch_opengradient(op, params),
        "taskmarket" => dispatch_taskmarket(op, params),
        "bio" | "molecule" | "science" => dispatch_science(op, params),
        "notebooks" => dispatch_notebooks(op, params),
        "agent_home" => dispatch_agent_home(op, params),
        "agent" => agent::dispatch_agent(op, params),
        "imd" => dispatch_imd(op, params),
        "visa" => visa::dispatch(op, params),
        "poidh" => dispatch_poidh(op, params),
        "zama" => dispatch_zama(op, params),
        "monerium" => monerium::dispatch(op, params, ffi_runtime, effective_science_policy),
        "gnosis_vpn" => gnosis_vpn::dispatch(op, params),
        "pqc" => crate::pqc::dispatch(op, params, effective_science_policy),
        "arkhai" => dispatch_arkhai(op, params),
        "benchmarks" => dispatch_benchmarks(op, params),
        "regents_agent" if op == "regents_agent.run" => {
            let p = ffi_params!(params; data_dir: PathBuf, security_profile: SecurityProfile, offline_session_enforced: bool, #[serde(default = "default_true")] via_tor: bool, tor_socks_proxy: Option<String>, request: cloak_core::regents_work::AgentRequest);
            let (profile, offline) = effective_regents_policy(p.security_profile, p.offline_session_enforced);
            val(ffi_runtime().block_on(cloak_core::regents_work::agent(profile, offline, p.via_tor, p.tor_socks_proxy.as_deref(), p.request, &p.data_dir)).map_err(|e| FfiError::failed("regents_agent", e))?)
        }
        "regents_work" if op == "regents_work.run" => {
            let p = ffi_params!(params; data_dir: PathBuf, security_profile: SecurityProfile, offline_session_enforced: bool, #[serde(default = "default_true")] via_tor: bool, tor_socks_proxy: Option<String>, request: cloak_core::regents_work::Request);
            if let Some(reply) = p.request.cancel_if_cancel() { return val(reply); }
            let (profile, offline) = effective_regents_policy(p.security_profile, p.offline_session_enforced);
            val(ffi_runtime().block_on(cloak_core::regents_work::run(profile, offline, p.via_tor, p.tor_socks_proxy.as_deref(), p.request, &p.data_dir)).map_err(|e| FfiError::failed("regents_work", e))?)
        }
        "yukon" if op == "yukon.preflight_scan" => {
            let req: cloak_core::yukon::YukonPreflightRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(e.to_string()))?;
            val(cloak_core::yukon::preflight_scan(req).map_err(|e| FfiError::new(e.code(), e.to_string()))?)
        }
        "yukon" if op == "yukon.inspect_checkout" => {
            let req: cloak_core::yukon::YukonCheckoutInspectRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(e.to_string()))?;
            val(cloak_core::yukon::inspect_checkout(req).map_err(|e| FfiError::new(e.code(), e.to_string()))?)
        }
        "yukon" if op == "yukon.ops" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, action: String, #[serde(default)] payload: Value, #[serde(default)] security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, #[serde(default)] policy_epoch: Option<u64>, #[serde(default)] private_terms: Vec<String>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let policy_state = active_model_policy().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (profile, offline) = effective_regents_policy(p.security_profile.unwrap_or(policy_state.security_profile), p.offline_session_enforced);
            let persisted_epoch = cloak_core::PolicyEpochStore::open(&dir)
                .current(Utc::now())
                .map_err(|e| FfiError::new("policy_epoch_corrupt", e.to_string()))?
                .map(|s| s.policy_epoch)
                .unwrap_or(0);
            let live_epoch = policy_state.policy_epoch.max(persisted_epoch);
            let epoch = match p.policy_epoch.filter(|&e| e > 0) {
                Some(req_epoch) if live_epoch > 0 && req_epoch != live_epoch => {
                    return Err(FfiError::new(
                        "policy_epoch_drift",
                        format!("policy_epoch_drift: expected epoch {req_epoch}, live epoch is {live_epoch}"),
                    ));
                }
                Some(req_epoch) => req_epoch,
                None => live_epoch,
            };
            cloak_core::yukon_ops::dispatch_yukon_ops_action(&dir, &p.action, p.payload, profile, offline, epoch, &p.private_terms)
                .map_err(|e| FfiError::new(e.code(), e.to_string()))
        }
        "yukon" if op == "yukon.cancel" => {
            let p = ffi_params!(params; request_id: String);
            cloak_core::yukon::cancel_request(&p.request_id);
            val(cloak_core::yukon::YukonReply::Cancelled)
        }
        "yukon" if op == "yukon.read" => {
            let p = ffi_params!(params; security_profile: SecurityProfile, offline_session_enforced: bool, #[serde(default = "default_true")] via_tor: bool, tor_socks_proxy: Option<String>, request: cloak_core::yukon::YukonRequest);
            if let cloak_core::yukon::YukonRequest::Cancel { ref request_id } = p.request {
                cloak_core::yukon::cancel_request(request_id);
                return val(cloak_core::yukon::YukonReply::Cancelled);
            }
            let (profile, offline) = effective_regents_policy(p.security_profile, p.offline_session_enforced);
            val(ffi_runtime().block_on(cloak_core::yukon::run(profile, offline, p.via_tor, p.tor_socks_proxy.as_deref(), p.request)).map_err(|e| FfiError::new(e.code(), e.to_string()))?)
        }
        "orbio" => dispatch_orbio(op, params),
        "paranoid" => cloak_core::dispatch_paranoid_action(op, params).map_err(|(c, m)| FfiError::new(c, m)),
        "colony_crypto" => dispatch_colony_crypto(op, params),
        "starfish" => dispatch_starfish(op, params),
        "seal" => dispatch_seal(op, params),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_security(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Privacy Shield ----
        "privacy_shield.strip_invisible" => Ok(json!({ "text": PrivacyShield::strip_invisible_smuggling_chars(&ffi_params!(params; text: String).text) })),
        "privacy_shield.detect_secrets" => val(PrivacyShield::detect_secrets(&ffi_params!(params; text: String).text)),
        "privacy_shield.scrub_secrets" => { let (t, c) = PrivacyShield::scrub_secrets(&ffi_params!(params; text: String).text); Ok(json!({ "text": t, "count": c })) }
        "privacy_shield.scan_request_json" => val(PrivacyShield::scan_request_json_for_secrets(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?)),
        "privacy_shield.scrub_request_json" => match PrivacyShield::scrub_secrets_in_request_json(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?) {
            Some((out, count)) => Ok(json!({ "bodyBase64": b64_encode(&out), "count": count })),
            None => Ok(Value::Null),
        },
        "privacy_shield.parse_private_terms" => val(PrivacyShieldPolicy::parse_private_terms(&ffi_params!(params; raw: String).raw)),
        "privacy_shield.run_demo" => val(run_secret_firewall_demo()),

        // ---- Firewall & Security Profile ----
        "firewall.detect_level" => val(FirewallLevel::detect(&ffi_params!(params; snapshot: FirewallSettingsSnapshot).snapshot)),
        "firewall.apply_preset" => { let p = ffi_params!(params; preset: FirewallPreset, current: FirewallSettingsSnapshot); val(FirewallLevel::applying(p.preset, &p.current)) }
        "firewall.custom_highlights" => val(FirewallLevel::custom_highlights(&ffi_params!(params; snapshot: FirewallSettingsSnapshot).snapshot)),
        "security_profile.evaluate_network_policy" => {
            let p = ffi_params!(params;
                profile: SecurityProfile,
                tor_state: String,
                tor_bps: u64,
                direct_bps: u64,
                has_external_socket: bool,
                has_direct_socket: bool,
                first_socket_label: Option<String>,
                first_direct_socket_label: Option<String>,
                #[serde(default)] provisioning_active: bool,
                #[serde(default)] offline_session_enforced: bool
            );
            let (verdict, msg) = evaluate_network_policy_verdict(
                p.profile, &p.tor_state, p.tor_bps, p.direct_bps, p.has_external_socket, p.has_direct_socket,
                p.first_socket_label.as_deref(), p.first_direct_socket_label.as_deref(),
                p.provisioning_active, p.offline_session_enforced,
            );
            Ok(json!({ "verdict": verdict, "isAnomaly": verdict.is_anomaly(), "anomalyMessage": msg }))
        }

        // ---- Scrub Engine ----
        "scrub_engine.scan_lines" => { let p = ffi_params!(params; text: String, filename: String); val(ScrubEngine::scan_lines(&p.text, &p.filename)) }
        "scrub_engine.scan_unified_diff" => val(ScrubEngine::scan_unified_diff(&ffi_params!(params; diff: String).diff)),
        "scrub_engine.scrub_text" => {
            let p = ffi_params!(params; text: String, mask_entities: bool, #[serde(default)] private_terms: Vec<String>);
            val(ScrubEngine::scrub_text(&p.text, p.mask_entities, &p.private_terms))
        }
        "scrub_engine.install_git_hook" => {
            let p = ffi_params!(params; repo_root: PathBuf, cloak_bin: Option<String>);
            val(ScrubEngine::install_git_pre_commit_hook(&p.repo_root, p.cloak_bin.as_deref().unwrap_or("cloak")).map_err(|e| FfiError::failed("scrub_error", e))?)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_funds_and_cloud(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Vault ----
        "vault.seal" => {
            let mut p = ffi_params!(params; entries: Vec<VaultEntry>, passphrase: String, rounds: Option<u32>, exported_at: Option<String>);
            let pass = Zeroizing::new(std::mem::take(&mut p.passphrase));
            let res = WalletRecoveryVault::seal(&p.entries, &pass, p.rounds.unwrap_or(WalletRecoveryVault::DEFAULT_ROUNDS), parse_timestamp(p.exported_at.as_deref())?);
            for e in &mut p.entries { e.private_key_hex.zeroize(); }
            let bytes = Zeroizing::new(res.map_err(|e| FfiError::failed("vault_error", e))?);
            Ok(json!({ "vaultBase64": b64_encode(&bytes) }))
        }
        "vault.open" => {
            let p = ffi_params!(params; vault_base64: String, passphrase: String);
            let (pass, bytes) = (Zeroizing::new(p.passphrase), Zeroizing::new(b64_decode(&p.vault_base64)?));
            let mut payload = WalletRecoveryVault::open(&bytes, &pass).map_err(|e| FfiError::failed("vault_error", e))?;
            let out = val(&payload);
            for e in &mut payload.entries { e.private_key_hex.zeroize(); }
            out
        }
        "vault.derive_evm_address" => {
            let key_hex = Zeroizing::new(ffi_params!(params; private_key_hex: String).private_key_hex);
            let raw = Zeroizing::new(hex::decode(key_hex.trim().trim_start_matches("0x")).map_err(|e| FfiError::invalid(format!("invalid hex: {e}")))?);
            let mut key: [u8; 32] = raw.as_slice().try_into().map_err(|_| FfiError::invalid("key must be 32 bytes"))?;
            let addr = derive_evm_address_from_key(&key).ok_or_else(|| FfiError::invalid("invalid secp256k1 private key"));
            key.zeroize();
            Ok(json!({ "address": addr? }))
        }

        // ---- Cross-Rail Bridge ----
        "bridge.parse_atomic_amount" => { let p = ffi_params!(params; asset: BridgeAsset, input: String); Ok(json!({ "atomic": p.asset.parse_atomic_amount(&p.input) })) }
        "bridge.parse_stablecoin_micros" => { let p = ffi_params!(params; asset: BridgeAsset, input: String); Ok(json!({ "micros": p.asset.parse_stablecoin_micros(&p.input) })) }
        "bridge.privacy_notice" => { let p = ffi_params!(params; origin: BridgeAsset, destination: BridgeAsset); Ok(json!({ "notice": CrossRailBridgePolicy::privacy_notice(p.origin, p.destination) })) }
        "bridge.circle_alternative_note" => { let p = ffi_params!(params; origin: BridgeAsset, destination: BridgeAsset); Ok(json!({ "note": CrossRailBridgePolicy::circle_alternative_note(p.origin, p.destination) })) }

        // ---- Surplus x402 ----
        "surplus.parse_challenge" => {
            let p = ffi_params!(params; headers: BTreeMap<String, String>, body_base64: Option<String>, prefer_upto: bool);
            let body = match p.body_base64.as_deref() { Some(b) => b64_decode(b)?, None => Vec::new() };
            val(SurplusX402Terms::parse_challenge(&p.headers, &body, p.prefer_upto).map_err(|e| FfiError::failed("surplus_error", e))?)
        }
        "surplus.parse_payment_response" => val(SurplusPaymentResponse::parse_headers(&ffi_params!(params; headers: BTreeMap<String, String>).headers)),

        // ---- Trust Bundle ----
        "trust_bundle.formal_catalog" => val(formal_verification_catalog()),

        // ---- Job Records ----
        "job_record.seal" => {
            let p = ffi_params!(params; data_dir: PathBuf, record: JobRecord);
            val(job_record::seal(&p.data_dir, &p.record).map_err(|e| FfiError::failed(e.kind(), e))?)
        }
        "job_record.check" => {
            let p = ffi_params!(params; path: PathBuf, manifest_path: Option<PathBuf>);
            let check = job_record::check_file(&p.path, p.manifest_path.as_deref()).map_err(|e| FfiError::invalid(e.to_string()))?;
            Ok(json!({ "strength": check.word(), "keyId": check.key_id(), "sentence": check.sentence() }))
        }
        "job_record.key_id" => {
            let p = ffi_params!(params; data_dir: PathBuf);
            Ok(json!({ "keyId": job_record::record_key_id(&p.data_dir).map_err(|e| FfiError::failed(e.kind(), e))? }))
        }

        // ---- Cloud Usage & Analytics ----
        "cloud_usage.csv_formula_safe" => Ok(json!({ "safe": csv_formula_safe(&ffi_params!(params; raw: String).raw) })),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_agents_and_bridges(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Coding Agents & MCP Stateless ----
        "agents.detect_installed" => {
            let p = ffi_params!(params; home: PathBuf, base_url: String, openai_base_url: String, search_dirs: Option<Vec<PathBuf>>, #[serde(default = "default_true")] check_app_bundles: bool);
            val(LocalToolDetector::detect_installed(&p.home, &p.base_url, &p.openai_base_url, p.search_dirs.as_deref(), p.check_app_bundles))
        }
        "agents.is_wired" => {
            let p = ffi_params!(params; tool_id: String, base_url: String, openai_base_url: String, home: PathBuf);
            Ok(json!({ "wired": AgentAutoWirer::is_wired(&p.tool_id, &p.base_url, &p.openai_base_url, &p.home) }))
        }
        "agents.wired_api_key" => { let p = ffi_params!(params; tool_id: String, home: PathBuf); Ok(json!({ "apiKey": AgentAutoWirer::wired_api_key(&p.tool_id, &p.home) })) }
        "agents.wire" => {
            let p = ffi_params!(params; tool: DetectedCodingTool, api_key: String, base_url: String, openai_base_url: String, home: PathBuf, backup_dir: Option<PathBuf>, shell: Option<TargetShell>, data_dir: Option<PathBuf>, model_spec: Option<ConnectedAppModelSpec>, prime_model: Option<PrimeModelProfile>);
            let resolved_spec = resolve_pinned_model_spec(p.model_spec, p.data_dir);
            let res = AgentAutoWirer::wire_with_all_options(
                &p.tool, &p.base_url, &p.openai_base_url, &p.api_key, &p.home,
                p.backup_dir.as_deref(), p.shell.unwrap_or_else(TargetShell::current),
                resolved_spec.as_ref(), p.prime_model.as_ref(),
            );
            val(res.map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.sync_prime_profile" => {
            let p = ffi_params!(params; openai_base_url: String, prime_model: PrimeModelProfile, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::sync_prime_agent_profile(&p.openai_base_url, &p.prime_model, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.unwire" => {
            let p = ffi_params!(params; tool_id: String, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::unwire(&p.tool_id, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.supports_native_context_mcp" => Ok(json!({ "supported": AgentAutoWirer::supports_native_context_mcp(&ffi_params!(params; tool_id: String).tool_id) })),
        "agents.is_context_mcp_wired" => {
            let p = ffi_params!(params; tool_id: String, context_mcp_url: String, home: PathBuf);
            Ok(json!({ "wired": AgentAutoWirer::is_context_mcp_wired(&p.tool_id, &p.context_mcp_url, &p.home) }))
        }
        "agents.wire_context_mcp" => {
            let p = ffi_params!(params; tool_id: String, tool_name: String, context_mcp_url: String, api_key: String, home: PathBuf, backup_dir: Option<PathBuf>);
            let key = Zeroizing::new(p.api_key);
            val(AgentAutoWirer::wire_context_mcp(&p.tool_id, &p.tool_name, &p.context_mcp_url, &key, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.unwire_context_mcp" => {
            let p = ffi_params!(params; tool_id: String, home: PathBuf, backup_dir: Option<PathBuf>);
            Ok(json!({ "changed": AgentAutoWirer::unwire_context_mcp(&p.tool_id, &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? }))
        }
        "agents.read_subagent_delegation" => {
            let p = ffi_params!(params; home: PathBuf, backup_dir: Option<PathBuf>);
            val(AgentAutoWirer::read_subagent_delegation(&p.home, p.backup_dir.as_deref()))
        }
        "agents.write_subagent_delegation" => {
            let p = ffi_params!(params; config: cloak_core::SubagentDelegationConfig, home: PathBuf, backup_dir: Option<PathBuf>);
            let res = AgentAutoWirer::write_subagent_delegation(&p.config, &p.home, p.backup_dir.as_deref())
                .map_err(|e| FfiError::failed("agent_error", e))?;
            val(res)
        }
        "agents.restore_subagent_delegation" => {
            let p = ffi_params!(params; home: PathBuf, backup_dir: Option<PathBuf>);
            let res = AgentAutoWirer::restore_subagent_delegation(&p.home, p.backup_dir.as_deref())
                .map_err(|e| FfiError::failed("agent_error", e))?;
            val(res)
        }
        "agents.hermes_status" => { let p = ffi_params!(params; home: PathBuf, openai_base_url: String, context_mcp_url: String, search_dirs: Option<Vec<PathBuf>>, #[serde(default = "default_true")] check_app_bundles: bool); val(cloak_core::detect_hermes_installation(&p.home, &p.openai_base_url, &p.context_mcp_url, p.search_dirs.as_deref(), p.check_app_bundles)) }
        "agents.wire_hermes" => {
            let p = ffi_params!(params; options: Option<cloak_core::HermesWireOptions>, api_key: String, base_url: String, openai_base_url: String, context_mcp_url: String, home: PathBuf, backup_dir: Option<PathBuf>, shell: Option<TargetShell>, data_dir: Option<PathBuf>, model_spec: Option<ConnectedAppModelSpec>);
            let key = Zeroizing::new(p.api_key);
            let resolved_spec = resolve_pinned_model_spec(p.model_spec, p.data_dir);
            val(cloak_core::wire_hermes(&p.options.unwrap_or_default(), &p.base_url, &p.openai_base_url, &p.context_mcp_url, &key, &p.home, p.backup_dir.as_deref(), p.shell.unwrap_or_else(TargetShell::current), resolved_spec.as_ref()).map_err(|e| FfiError::failed("agent_error", e))?)
        }
        "agents.unwire_hermes" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf, backup_dir: Option<PathBuf>); Ok(json!({ "changed": cloak_core::unwire_hermes(p.profile_name.as_deref(), &p.home, p.backup_dir.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? })) }
        "agents.audit_hermes_cloud_migration" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf); val(cloak_core::audit_hermes_profile_for_cloud(p.profile_name.as_deref(), &p.home)) }
        "agents.export_hermes_cloud_bundle" => { let p = ffi_params!(params; profile_name: Option<String>, home: PathBuf, output_dir: PathBuf, #[serde(default = "default_true")] mask_pii: bool, #[serde(default)] private_words: Vec<String>); val(cloak_core::export_hermes_cloud_migration_bundle(p.profile_name.as_deref(), &p.home, &p.output_dir, p.mask_pii, &p.private_words).map_err(|e| FfiError::failed("agent_error", e))?) }
        "agents.hermes_remote_mcp_status" | "agents.remote_mcp_status" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); val(cloak_core::remote_mcp_status(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.offline_session_enforced)) }
        "agents.hermes_remote_mcp_create" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, door_port: u16, label: String, ttl_minutes: u32, #[serde(default)] allow_memory: bool, #[serde(default)] allow_write_draft: bool, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); val(cloak_core::create_hermes_remote_mcp_lease(&p.data_dir.unwrap_or_else(default_data_dir), p.door_port, &p.label, p.ttl_minutes, p.allow_memory, p.allow_write_draft, p.security_profile, p.offline_session_enforced).map_err(|e| FfiError::failed("agent_error", e))?) }
        "agents.remote_mcp_create" => {
            let p = ffi_params!(
                params;
                data_dir: Option<PathBuf>,
                door_port: u16,
                #[serde(flatten)]
                opts: cloak_core::RemoteMcpLeaseOptions,
                security_profile: SecurityProfile,
                #[serde(default)]
                offline_session_enforced: bool
            );
            let dir = resolve_dir(p.data_dir);
            let lease = cloak_core::create_remote_mcp_lease(
                &dir,
                p.door_port,
                &p.opts,
                p.security_profile,
                p.offline_session_enforced,
            )
            .map_err(|e| FfiError::failed("agent_error", e))?;
            val(lease)
        }
        "agents.hermes_remote_mcp_revoke" | "agents.remote_mcp_revoke" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, lease_id: Option<String>); Ok(json!({ "revoked": cloak_core::revoke_remote_mcp_lease(&p.data_dir.unwrap_or_else(default_data_dir), p.lease_id.as_deref()).map_err(|e| FfiError::failed("agent_error", e))? })) }
        "agents.hermes_remote_mcp_validate" | "agents.remote_mcp_validate" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, token: String, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool); let token = Zeroizing::new(p.token); val(cloak_core::validate_remote_mcp_token(&p.data_dir.unwrap_or_else(default_data_dir), &token, p.security_profile, p.offline_session_enforced)) }
        "agents.hermes_remote_mcp_scrub_and_record" | "agents.remote_mcp_scrub_and_record" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, lease_id: Uuid, json_utf8: String); let (clean, n) = cloak_core::redact_remote_mcp_json_secrets(p.json_utf8.as_bytes()); cloak_core::record_remote_mcp_call(&p.data_dir.unwrap_or_else(default_data_dir), p.lease_id, n); Ok(json!({ "jsonUtf8": String::from_utf8_lossy(&clean), "secretsRedacted": n })) }
        "agents.build_harness_launch_plan" => { let p = ffi_params!(params; tool: DetectedCodingTool, workspace_path: PathBuf, prompt_seed: String, task_id: String, #[serde(default)] door_port: Option<u16>, custom_template: Option<String>); val(cloak_core::build_harness_launch_plan(&p.tool, &p.workspace_path, &p.prompt_seed, &p.task_id, p.door_port.unwrap_or(DEFAULT_DOOR_PORT), p.custom_template.as_deref())) }
        "mcp_firewall.tokenize_tool_name" => val(MCPFirewallPolicy::tokenize_tool_name(&ffi_params!(params; name: String).name)),
        "mcp_firewall.is_likely_mutating_tool" => Ok(json!({ "mutating": MCPFirewallPolicy::is_likely_mutating_tool(&ffi_params!(params; name: String).name) })),
        "mcp_firewall.config_snippet" => {
            let p = ffi_params!(params; cloak_path: String, server_name: String, upstream_command: Vec<String>, #[serde(default)] policy_flags: Vec<String>);
            Ok(json!({ "snippet": MCPFirewallEngine::config_snippet(&p.cloak_path, &p.server_name, &p.upstream_command, &p.policy_flags) }))
        }

        // ---- Anthropic & Responses API Bridges ----
        "anthropic.translate_request" => {
            let out = AnthropicBridge::translate_request(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("anthropic_error", e.message))?;
            Ok(json!({ "openaiBase64": b64_encode(&out.openai_bytes), "requestedModel": out.requested_model, "streaming": out.streaming }))
        }
        "anthropic.count_tokens" => Ok(json!({ "inputTokens": AnthropicBridge::count_tokens(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("anthropic_error", e.message))? })),
        "responses.translate_request" => {
            let out = ResponsesBridge::translate_request(&b64_decode(&ffi_params!(params; body_base64: String).body_base64)?).map_err(|e| FfiError::new("responses_error", e.message))?;
            Ok(json!({ "openaiBase64": b64_encode(&out.openai_bytes), "requestedModel": out.requested_model, "streaming": out.streaming }))
        }
        "chat.translate_response" | "anthropic.translate_response" | "responses.translate_response" => {
            let p = ffi_params!(params; completion_base64: String, requested_model: String, streaming: bool);
            let bytes = b64_decode(&p.completion_base64)?;
            let (ct, body) = match op {
                "chat.translate_response" => cloak_door::chat_completion_answer(bytes, p.streaming),
                "anthropic.translate_response" => AnthropicBridge::translate_response(&bytes, &p.requested_model, p.streaming),
                _ => ResponsesBridge::translate_response(&bytes, &p.requested_model, p.streaming),
            }.map_err(|e| FfiError::new(match op {
                "anthropic.translate_response" => "anthropic_error",
                "responses.translate_response" => "responses_error",
                _ => "invalid_upstream_response",
            }, e.message))?;
            Ok(json!({ "contentType": ct, "bodyBase64": b64_encode(&body) }))
        }

        // ---- Diagnostics ----
        "diagnostics.redact_text" => Ok(json!({ "redacted": redact_diagnostic_text(&ffi_params!(params; raw: String).raw) })),
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_local_ai(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Local AI Power Features ----
        "local_ai.list_skills" => { let p = ffi_params!(params; home_dir: PathBuf, data_dir: Option<PathBuf>); val(cloak_core::discover_skill_catalog(&p.home_dir, &p.data_dir.unwrap_or_else(default_data_dir))) }
        "local_ai.resolve_grounding" => { let mut req: cloak_core::LocalGroundingRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(format!("invalid grounding params: {e}")))?; if req.data_dir.as_os_str().is_empty() { req.data_dir = default_data_dir(); } val(cloak_core::resolve_local_grounding(&req)) }
        "local_ai.context_budget" => val(cloak_core::estimate_local_context_budget(&serde_json::from_value::<cloak_core::ContextBudgetRequest>(params).map_err(|e| FfiError::invalid(format!("invalid context budget params: {e}")))?)),
        "local_ai.compaction_prompt" => { let p = ffi_params!(params; turns: Vec<cloak_core::CompactionTurnInput>, prior_summary: Option<String>); Ok(json!({ "prompt": cloak_core::build_compaction_prompt(&p.turns, p.prior_summary.as_deref()) })) }
        "local_ai.fallback_compact" => { let p = ffi_params!(params; turns: Vec<cloak_core::CompactionTurnInput>, prior_summary: Option<String>, max_chars: Option<usize>); Ok(json!({ "summary": cloak_core::fallback_extractive_compaction(&p.turns, p.prior_summary.as_deref(), p.max_chars.unwrap_or(1800)) })) }
        "local_ai.heal_tool_calls" => { let p = ffi_params!(params; completion_json: String, #[serde(default)] declared_tools: Vec<String>, #[serde(default = "default_true")] scan_secrets: bool); val(cloak_core::heal_local_completion_tool_calls(p.completion_json.as_bytes(), &p.declared_tools, p.scan_secrets)) }
        "local_ai.strip_tool_markup" => { let (cleaned, stripped_count) = cloak_core::strip_leaked_tool_markup(&ffi_params!(params; text: String).text); Ok(json!({ "cleaned": cleaned, "strippedCount": stripped_count })) }
        "local_ai.prune_lean_local" => { let p = ffi_params!(params; request_json: String, #[serde(default)] extra_allowed: Vec<String>); val(cloak_core::prune_request_for_lean_local(p.request_json.as_bytes(), &p.extra_allowed)) }
        "local_ai.build_data_recipe" => { let mut req: cloak_core::DataRecipeRequest = serde_json::from_value(params).map_err(|e| FfiError::invalid(format!("invalid data recipe params: {e}")))?; if req.data_dir.is_none() { req.data_dir = Some(default_data_dir()); } val(cloak_core::build_training_dataset(&req).map_err(|e| FfiError::failed("data_recipe_error", e))?) }
        "local_ai.rank_gguf_pareto" => { let p = ffi_params!(params; candidates: Vec<cloak_core::HfGgufCandidate>, host_ram_bytes: u64, host_free_disk_bytes: Option<u64>); val(cloak_core::rank_gguf_candidates_pareto(&p.candidates, p.host_ram_bytes, p.host_free_disk_bytes)) }
        "local_ai.estimate_lora_plan" => { let p = ffi_params!(params; model_weight_bytes: u64, context_length: u32, host_ram_bytes: u64, #[serde(default)] resident_chat_bytes: u64, #[serde(default = "default_lora_rank")] lora_rank: u32, #[serde(default = "default_one_u32")] batch_size: u32, #[serde(default = "default_quant_bits")] quant_bits: u8); val(cloak_core::estimate_apple_silicon_lora_plan(p.model_weight_bytes, p.context_length, p.host_ram_bytes, p.resident_chat_bytes, p.lora_rank, p.batch_size, p.quant_bits)) }
        "local_ai.resolve_model_matrix" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, #[serde(default)] chip_tier: u8, free_disk_gib: Option<u32>);
            let (allowed, recommended) = cloak_core::ModelMatrixStore::new(&p.data_dir.unwrap_or_else(default_data_dir)).load_verified();
            let q = matrix_query(p.platform, p.ram_gib, p.vram_gib, p.backend, p.chip_tier, p.free_disk_gib);
            val(cloak_core::resolve_machine_model_matrix(&allowed, &recommended, &q))
        }
        "local_ai.refresh_model_matrix" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, profile: Option<SecurityProfile>, #[serde(default)] offline_session: bool, platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, #[serde(default)] chip_tier: u8, free_disk_gib: Option<u32>, #[serde(default)] known_model_ids: Vec<String>, base_url: Option<String>);
            let store = cloak_core::ModelMatrixStore::new(&p.data_dir.unwrap_or_else(default_data_dir));
            let q = matrix_query(p.platform, p.ram_gib, p.vram_gib, p.backend, p.chip_tier, p.free_disk_gib);
            val(ffi_runtime().block_on(cloak_core::refresh_model_matrix_ota(&store, p.profile.unwrap_or(SecurityProfile::LocalOnly), p.offline_session, &q, &p.known_model_ids, p.base_url.as_deref())))
        }
        "local_ai.apply_thinking_budget" => { let p = ffi_params!(params; request_json: String, budget_tokens: Option<u32>); let (out, applied) = cloak_core::apply_thinking_budget_to_request(p.request_json.as_bytes(), p.budget_tokens); Ok(json!({ "dataUtf8": String::from_utf8_lossy(&out), "applied": applied })) }
        "local_ai.cut_thought_continuation" => Ok(json!({ "continuation": cloak_core::build_cut_thought_continuation(&ffi_params!(params; partial: String).partial) })),
        "local_ai.guard_repetition_loop" => val(cloak_core::detect_and_trim_repetition_loop(&ffi_params!(params; text: String).text)),
        "local_ai.guard_completion_loops" => { let (out, saved) = cloak_core::guard_completion_json_loops(ffi_params!(params; completion_json: String).completion_json.as_bytes()); Ok(json!({ "dataUtf8": String::from_utf8_lossy(&out), "trimmedTokens": saved })) }
        "local_ai.scan_adoptable_weights" => { let p = ffi_params!(params; home_dir: PathBuf, data_dir: Option<PathBuf>, host_ram_bytes: u64); val(cloak_core::scan_adoptable_local_weights(&p.home_dir, &p.data_dir.unwrap_or_else(default_data_dir), p.host_ram_bytes)) }
        "local_ai.adopt_weight_zero_copy" => { let p = ffi_params!(params; source_path: PathBuf, data_dir: Option<PathBuf>, host_ram_bytes: u64, free_disk_bytes: Option<u64>); val(cloak_core::adopt_local_weight_zero_copy(&p.source_path, &p.data_dir.unwrap_or_else(default_data_dir), p.host_ram_bytes, p.free_disk_bytes).map_err(|e| FfiError::failed("adopt_error", e))?) }
        "local_ai.import_agent_sessions" => { let p = ffi_params!(params; home_dir: PathBuf, #[serde(default)] sources: Vec<String>, #[serde(default = "default_true")] scrub_secrets: bool, #[serde(default = "default_true")] mask_pii: bool, #[serde(default)] private_words: Vec<String>, max_sessions: Option<usize>); val(cloak_core::import_external_agent_sessions(&p.home_dir, &p.sources, p.scrub_secrets, p.mask_pii, &p.private_words, p.max_sessions.unwrap_or(15))) }
        "local_ai.lora_parse_metric" => { let p = ffi_params!(params; line: String, total_iters: u32, step1_started_ms: Option<u64>, now_ms: u64); val(cloak_core::parse_mlx_lora_metric_line(&p.line, p.total_iters, p.step1_started_ms, p.now_ms)) }
        "local_ai.speculative_qualify" => { let p = ffi_params!(params; base_url: String, target_model: String, draft_model: String); val(ffi_runtime().block_on(cloak_core::qualify_speculative_loopback(&p.base_url, &p.target_model, &p.draft_model)).map_err(|e| FfiError::failed("speculative_error", e))?) }
        "local_ai.mcp_tool_defs" => val(cloak_core::local_ai_mcp_tool_definitions()),
        "local_ai.valid_routine_schedule" => val(cloak_core::local_ai_wave2::is_valid_cron_5field(&ffi_params!(params; schedule: String).schedule)),
        "local_ai.mcp_dispatch" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, home_dir: Option<PathBuf>, name: String, #[serde(default)] arguments: Value, profile: Option<SecurityProfile>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let home = p.home_dir.or_else(cloak_core::user_home_dir).unwrap_or_else(|| dir.clone());
            cloak_core::dispatch_local_ai_mcp_tool(&dir, &home, &p.name, &p.arguments, p.profile.unwrap_or(SecurityProfile::LocalOnly)).map_err(|e| FfiError::failed("local_ai_mcp_error", e))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn matrix_query(platform: Option<String>, ram_gib: Option<u32>, vram_gib: Option<u32>, backend: Option<String>, chip_tier: u8, free_disk_gib: Option<u32>) -> cloak_core::MachineSpecQuery {
    let mut q = cloak_core::detect_host_machine_spec(free_disk_gib.map(|g| u64::from(g) * 1_000_000_000), chip_tier);
    if let Some(pl) = platform { q.platform = pl; }
    if let Some(r) = ram_gib { q.ram_gib = r; }
    if vram_gib.is_some() { q.vram_gib = vram_gib; }
    if backend.is_some() { q.backend = backend; }
    q
}

#[inline(never)]
fn dispatch_models(op: &str, params: Value) -> FfiResult {
    use cloak_model_share::{openface, pirateface, runtime, snapshot, storage_interop};
    let model_err = |e: cloak_core::ModelError| FfiError::failed("model_error", e);
    fn studio_err(e: impl std::fmt::Display) -> FfiError {
        FfiError::failed("studio_error", e)
    }
    let open_pinned = |d: Option<PathBuf>| PinnedArtifactStore::open(&resolve_dir(d));
    let jp = JsonParams(&params);
    let share_rt = runtime::global_share_runtime;
    match op {
        // ---- Models & GGUF ----
        "models.tested_local_catalog" => serde_json::from_str(TESTED_LOCAL_MODELS_JSON).map_err(|e| FfiError::failed("model_error", e)),
        "models.offline_datasets" => serde_json::from_str(OFFLINE_DATASETS_JSON).map_err(|e| FfiError::failed("model_error", e)),
        "models.load_catalog" => val(load_curated_catalog(jp.opt("overridePath").map(Path::new)).map_err(model_err)?),
        "models.rewording_model" => {
            let tier = jp.parse_opt("tier").unwrap_or(RewordingTier::Standard);
            val(rewording_model_for_tier(tier).map_err(model_err)?)
        }
        "models.detect_gpu_backend" => val(detect_gpu_backend()),
        "models.detect_system_memory_gib" => Ok(json!({ "gib": detect_system_memory_gib() })),
        "gguf.inspect" => val(parse_gguf_header_path(Path::new(jp.req_raw("path")?)).map_err(|e| FfiError::failed("gguf_error", e))?),
        "models.recommended" => {
            let p = ffi_params!(params; ram_bytes: u64, engine_build: Option<u32>, override_path: Option<PathBuf>);
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(model_err)?;
            val(recommended_for_hardware(&cat, p.ram_bytes, p.engine_build.unwrap_or(u32::MAX)))
        }
        "models.user_overrides" => {
            let path = jp.opt("path").map(PathBuf::from).unwrap_or_else(default_user_overrides_path);
            val(load_user_model_overrides(&path))
        }
        "models.cache_reuse" => {
            let p = ffi_params!(params; file: ModelFileSpec, dest: PathBuf, roots: Option<Vec<PathBuf>>, models_dir: Option<PathBuf>);
            let roots = p.roots.unwrap_or_else(|| local_weight_search_roots(p.models_dir.as_deref().unwrap_or_else(|| Path::new("."))));
            Ok(json!({ "reused": reuse_cached_model_file(&p.file, &p.dest, &roots) }))
        }
        "models.check_updates" => {
            let p = ffi_params!(params; profile: SecurityProfile, models_dir: PathBuf, base_url: Option<String>, override_path: Option<PathBuf>);
            let inst = scan_all_installed_models(&p.models_dir, p.override_path.as_deref()).map_err(model_err)?;
            let base = p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into());
            async_val(check_model_updates(p.profile, &inst, &base), |e| FfiError::failed("model_update_error", e))
        }
        "models.delete_preserving_shared" => {
            let p = ffi_params!(params; models_dir: PathBuf, model_id: String, override_path: Option<PathBuf>);
            let cat = load_curated_catalog(p.override_path.as_deref()).map_err(model_err)?;
            val(delete_model_preserving_shared_sidecars(&p.models_dir, &p.model_id, &cat).map_err(model_err)?)
        }
        "models.inspect_curated_status" => {
            let p = ffi_params!(params;
                models_dir: PathBuf, model_id: String,
                #[serde(default)] verify_sha256: bool, override_path: Option<PathBuf>,
            );
            let spec = find_curated_model(&p.model_id, p.override_path.as_deref()).map_err(model_err)?;
            let inspected = cloak_core::inspect_model_on_disk(&p.models_dir, spec.clone());
            let (verified, mismatch) = if inspected.installed && p.verify_sha256 {
                match cloak_core::models::verify_installed_model(&p.models_dir, &spec) { Ok(()) => (true, false), Err(_) => (false, true) }
            } else { (false, false) };
            let active = download_tasks().lock().unwrap_or_else(|e| e.into_inner()).values().find_map(|entry| {
                if entry.cancel.load(Ordering::Acquire) { return None; }
                let snap = entry.snapshot.lock().ok()?;
                (snap.model_id == spec.id && snap.status == "running").then(|| snap.clone())
            });
            Ok(json!({
                "modelId": spec.id, "installed": inspected.installed, "verified": verified, "mismatch": mismatch,
                "installedBytes": inspected.installed_bytes, "partialBytes": inspected.partial_bytes,
                "totalBytes": spec.total_bytes, "hasPartials": inspected.has_partials, "activeTask": active,
            }))
        }
        "models.sync_policy" => {
            let p = ffi_params!(params; security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool);
            let epoch = {
                let mut st = active_model_policy().lock().unwrap_or_else(|e| e.into_inner());
                st.security_profile = p.security_profile;
                st.offline_session_enforced = p.offline_session_enforced;
                st.policy_epoch = st.policy_epoch.saturating_add(1);
                st.synced = true;
                st.policy_epoch
            };
            if p.offline_session_enforced || p.security_profile != SecurityProfile::PrivateCloud {
                cloak_core::visa::stop();
            }
            let mut revoked_tasks = 0usize;
            if p.offline_session_enforced || matches!(p.security_profile, SecurityProfile::LocalOnly | SecurityProfile::AnonCloud) {
                for entry in download_tasks().lock().unwrap_or_else(|e| e.into_inner()).values() {
                    if !entry.cancel.swap(true, Ordering::SeqCst) { revoked_tasks += 1; }
                }
            }
            if p.offline_session_enforced || matches!(p.security_profile, SecurityProfile::LocalOnly) {
                revoked_tasks += cloak_core::seal_exec::cancel_active_executions(true);
            }
            Ok(json!({
                "policyEpoch": epoch, "securityProfile": p.security_profile,
                "offlineSessionEnforced": p.offline_session_enforced, "revokedTasks": revoked_tasks,
            }))
        }
        "models.share_status" => val(share_rt().snapshot(&jp.data_dir()).map_err(|e| FfiError::new("share_status_error", e))?),
        "models.share_telemetry_flags" => {
            let (https, p2p_dl, p2p_seed) = share_rt().telemetry_flags();
            Ok(json!({ "httpsActive": https, "p2pDownloadActive": p2p_dl, "p2pSeedActive": p2p_seed }))
        }
        "models.share_sync_policy" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, #[serde(default)] offline_session_enforced: bool);
            let dir = resolve_dir(p.data_dir);
            let o = ffi_runtime().block_on(share_rt().sync_policy(&dir, p.security_profile, p.offline_session_enforced))
                .map_err(|e| FfiError::new("share_sync_error", e))?;
            Ok(json!({
                "policyEpoch": o.policy_epoch, "revokedJobs": o.revoked_jobs,
                "revokedShares": o.revoked_shares, "stoppedLive": o.stopped_live,
            }))
        }
        "models.openface_browse" => {
            let p = ffi_params!(default params;
                #[serde(flatten)] net: OpenFaceNetParams,
                #[serde(flatten)] query: openface::OpenFaceBrowseQuery,
                #[serde(default)] offline_snapshot_only: bool,
            );
            let err = |e: openface::OpenFaceError| FfiError::failed("openface_browse_error", e);
            if p.offline_snapshot_only {
                return val(snapshot::search_local_snapshot(&p.net.dir(), &p.query).map_err(err)?);
            }
            let ctx = p.net.resolve_ctx(
                p.query.mirror_url.as_deref(), "OpenFace catalog & package access", "openface_browse_error",
            )?;
            async_val(
                openface::fetch_openface_browse_with_options(
                    &p.query, ctx.profile, ctx.offline_session_enforced, ctx.tor_socks_proxy, ctx.via_tor,
                ),
                err,
            )
        }
        "models.openface_snapshot_sync" => {
            let p = ffi_params!(default params;
                #[serde(flatten)] net: OpenFaceNetParams, mirror_url: Option<String>,
                #[serde(default)] force_refresh: bool, #[serde(default)] offline_only: bool,
            );
            let ctx = if p.offline_only {
                p.net.raw_ctx(p.mirror_url.as_deref())
            } else {
                p.net.resolve_ctx(
                    p.mirror_url.as_deref(), "OpenFace catalog snapshot sync", "openface_snapshot_error",
                )?
            };
            let dir = p.net.dir();
            async_val(
                snapshot::sync_openface_snapshot(&dir, p.mirror_url.as_deref(), p.force_refresh, p.offline_only, ctx),
                |e| FfiError::failed("openface_snapshot_error", e),
            )
        }
        "models.openface_find_sha256" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: OpenFaceNetParams, sha256: String,
                #[serde(default)] include_pirateface: bool, pirateface_api_base: Option<String>,
            );
            let dir = p.net.dir();
            let err = |e: openface::OpenFaceError| FfiError::failed("openface_find_error", e);
            if !p.include_pirateface {
                let ctx = openface::ControlPlaneContext {
                    tor_socks_proxy: None, via_tor: false,
                    profile: SecurityProfile::LocalOnly, offline_session_enforced: true,
                };
                return async_val(pirateface::find_sha256_provenance(&dir, &p.sha256, false, None, ctx), err);
            }
            match p.net.resolve_ctx(None, "Pirate Face SHA-256 lookup", "openface_find_error") {
                Ok(ctx) => async_val(
                    pirateface::find_sha256_provenance(&dir, &p.sha256, true, p.pirateface_api_base.as_deref(), ctx),
                    err,
                ),
                Err(policy_err) => val(pirateface::Sha256ProvenanceResponse {
                    openface_hits: snapshot::find_in_local_snapshot_by_sha256(&dir, &p.sha256).map_err(err)?,
                    pirateface_hits: Vec::new(),
                    pirateface_status: pirateface::RemoteLookupStatus::PolicyDenied,
                    pirateface_error: Some(policy_err.message),
                }),
            }
        }
        "models.pirateface_home" => {
            let p = ffi_params!(default params; #[serde(flatten)] net: OpenFaceNetParams, api_base: Option<String>);
            let dir = p.net.dir();
            let ctx = p.net.resolve_ctx(None, "Pirate Face Spotlight feed", "pirateface_home_error")?;
            async_val(
                pirateface::fetch_pirateface_home(Some(&dir), p.api_base.as_deref(), ctx),
                |e| FfiError::failed("pirateface_home_error", e),
            )
        }
        "models.pirateface_lookup" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: OpenFaceNetParams, api_base: Option<String>,
                repo_id: String, quant: Option<String>,
            );
            let dir = p.net.dir();
            let ctx = p.net.resolve_ctx(None, "Pirate Face repo lookup", "pirateface_lookup_error")?;
            async_val(
                pirateface::lookup_pirateface_repo(Some(&dir), p.api_base.as_deref(), &p.repo_id, p.quant.as_deref(), ctx),
                |e| FfiError::failed("pirateface_lookup_error", e),
            )
        }
        "models.pirateface_download" => {
            let p = ffi_params!(params;
                #[serde(flatten)] dl: ShareDownloadCommonParams, api_base: Option<String>, repo_id: String,
                quant: Option<String>, license_hint: Option<String>, expected_revision: Option<String>,
                expected_infohash: Option<String>, expected_manifest_fingerprint: Option<String>,
            );
            let (profile, offline_session_enforced, _) = resolve_share_transfer_policy(
                &p.dl, None, "Pirate Face model download", "Pirate Face repo lookup", "pirateface_download_error",
            )?;
            async_val(
                share_rt().start_pirateface_download(runtime::PirateFaceDownloadRequest {
                    data_dir: resolve_dir(p.dl.data_dir), api_base: p.api_base, repo_id: p.repo_id, quant: p.quant,
                    include_patterns: p.dl.include_patterns, license_hint: p.license_hint, expected_revision: p.expected_revision,
                    expected_infohash: p.expected_infohash, expected_manifest_fingerprint: p.expected_manifest_fingerprint,
                    use_p2p: p.dl.use_p2p, transport_mode: p.dl.transport_mode, allow_dht: p.dl.allow_dht,
                    tor_socks_proxy: p.dl.tor_socks_proxy, via_tor: p.dl.via_tor, profile,
                    offline_session_enforced, explicit_p2p_consent: p.dl.explicit_p2p_consent,
                }),
                |e| map_openface_dl_err("pirateface", e),
            )
        }
        "models.nostrface_cached_catalog"
        | "models.nostrface_catalog"
        | "models.nostrface_relay_browse"
        | "models.nostrface_find_sha256"
        | "models.nostrface_download" => nostrface::dispatch(op, params),
        "models.openface_download" => {
            let p = ffi_params!(params; #[serde(flatten)] dl: ShareDownloadCommonParams, selection: openface::OpenFaceSelection);
            let (profile, offline_session_enforced, via_tor) = resolve_share_transfer_policy(
                &p.dl, Some(&p.selection.mirror_url), "OpenFace model download",
                "OpenFace catalog & package access", "openface_download_error",
            )?;
            async_val(
                share_rt().start_openface_download_with_options(runtime::OpenFaceDownloadRequest {
                    data_dir: resolve_dir(p.dl.data_dir), selection: p.selection, include_patterns: p.dl.include_patterns,
                    use_p2p: p.dl.use_p2p, transport_mode: p.dl.transport_mode, allow_dht: p.dl.allow_dht,
                    tor_socks_proxy: p.dl.tor_socks_proxy, via_tor, profile,
                    offline_session_enforced, explicit_p2p_consent: p.dl.explicit_p2p_consent,
                }),
                |e| map_openface_dl_err("openface", e),
            )
        }
        "models.share_start_seed" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, install_id: String, upload_cap_bps: Option<u64>,
                #[serde(default)] allow_dht: bool, security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool, #[serde(default)] explicit_seed_consent: bool,
            );
            let synced = synced_model_policy();
            let eff_profile = if synced.synced { synced.security_profile } else { p.security_profile };
            let eff_offline = p.offline_session_enforced || (synced.synced && synced.offline_session_enforced);
            cloak_core::check_model_transfer_allowed(
                eff_profile, eff_offline, cloak_core::ModelTransferSource::P2pSeeding,
                "OpenFace/ModelTorrent swarm seeding",
            ).map_err(|e| FfiError::new("share_seed_error", e))?;
            async_val(
                share_rt().start_seed_for_install(
                    resolve_dir(p.data_dir), p.install_id, p.upload_cap_bps, p.allow_dht,
                    eff_profile, eff_offline, p.explicit_seed_consent,
                ),
                |e| FfiError::new("share_seed_error", e),
            )
        }
        "models.share_pack_local_dir" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, source_dir: PathBuf, repo_id: String,
                revision_sha: String, license_spdx: String,
            );
            val(share_rt()
                .pack_local_dir_for_sharing(&resolve_dir(p.data_dir), &p.source_dir, &p.repo_id, &p.revision_sha, &p.license_spdx)
                .map_err(|e| FfiError::new("share_pack_error", e))?)
        }
        "models.share_export_hf_cache" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, install_id: String,
                hub_dir: Option<PathBuf>, #[serde(default)] preserve_existing_ref: bool,
            );
            let dir = resolve_dir(p.data_dir);
            val(storage_interop::export_install_to_hf_cache(&dir, &p.install_id, p.hub_dir.as_deref(), p.preserve_existing_ref)
                .map_err(|e| FfiError::failed("hf_cache_export_error", e))?)
        }
        "models.openface_preview_file" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: OpenFaceNetParams, mirror_url: Option<String>, repo_type: Option<String>,
                repo_id: String, revision: String, subset: Option<String>, path: String, expected_sha256: String,
            );
            let (dir, ctx) = (p.net.dir(), p.net.raw_ctx(p.mirror_url.as_deref()));
            let req = openface::OpenFacePreviewRequest {
                data_dir: Some(&dir), mirror_url: p.mirror_url.as_deref(), repo_type: p.repo_type.as_deref().unwrap_or("model"),
                repo_id: &p.repo_id, revision: &p.revision, subset: p.subset.as_deref().unwrap_or(""),
                rel_path: &p.path, expected_sha256: &p.expected_sha256,
            };
            async_val(openface::fetch_verified_file_preview(req, ctx), |e| FfiError::failed("openface_preview_error", e))
        }
        "models.openface_endangered_slim" => {
            let p = ffi_params!(default params;
                #[serde(flatten)] net: OpenFaceNetParams, mirror_url: Option<String>, limit: Option<u32>,
            );
            let ctx = p.net.resolve_ctx(
                p.mirror_url.as_deref(), "OpenFace endangered swarm feed", "openface_endangered_error",
            )?;
            async_val(
                openface::fetch_openface_endangered_slim(p.mirror_url.as_deref(), p.limit, ctx),
                |e| FfiError::failed("openface_endangered_error", e),
            )
        }
        "models.openface_verify_serverless" => {
            let p = ffi_params!(params;
                payload_json: String, expected_repo_type: Option<String>,
                expected_repo_id: Option<String>, expected_subset: Option<String>,
            );
            let expected = p.expected_repo_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .map(|id| (p.expected_repo_type.as_deref().unwrap_or("model"), id, p.expected_subset.as_deref().unwrap_or("")));
            val(cloak_model_share::serverless::verify_serverless_pointer_json(&p.payload_json, expected)
                .map_err(|e| FfiError::failed("openface_serverless_error", e))?)
        }
        "models.share_adopt_for_chat" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, install_id: String, host_ram_bytes: Option<u64>,
                host_free_disk_bytes: Option<u64>, #[serde(default = "default_true")] set_active: bool,
            );
            let dir = resolve_dir(p.data_dir);
            let ram = default_host_ram_bytes(p.host_ram_bytes);
            val(runtime::adopt_install_for_local_chat(&dir, &p.install_id, ram, p.host_free_disk_bytes, p.set_active)
                .map_err(|e| FfiError::new("share_adopt_error", e))?)
        }
        "models.share_seeding_policy" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, policy: Option<runtime::SeedingPolicyConfig>);
            let dir = resolve_dir(p.data_dir);
            match p.policy {
                Some(cfg) => val(runtime::save_seeding_policy(&dir, cfg).map_err(|e| FfiError::new("share_policy_error", e))?),
                None => val(runtime::load_seeding_policy(&dir)),
            }
        }
        "models.share_dedupe_weights" => {
            let p = ffi_params!(default params;
                data_dir: Option<PathBuf>, #[serde(default)] dirs: Vec<PathBuf>, #[serde(default)] apply_cow: bool,
            );
            val(storage_interop::scan_and_dedupe_local_weights(&resolve_dir(p.data_dir), &p.dirs, p.apply_cow)
                .map_err(|e| FfiError::failed("share_dedupe_error", e))?)
        }
        "models.share_export_ollama" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, install_id: String,
                model_name: Option<String>, #[serde(default)] invoke_cli: bool,
            );
            val(storage_interop::export_install_to_ollama(&resolve_dir(p.data_dir), &p.install_id, p.model_name.as_deref(), p.invoke_cli)
                .map_err(|e| FfiError::failed("ollama_export_error", e))?)
        }
        "models.share_resolve_proposal" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, proposal_id: String, status: String);
            let updated = cloak_model_share::mcp::resolve_swarm_proposal(&resolve_dir(p.data_dir), &p.proposal_id, &p.status)
                .map_err(|e| FfiError::new("share_proposal_error", e))?;
            Ok(json!({ "updated": updated }))
        }
        "models.cross_seed_roots" => val(storage_interop::discover_default_model_dirs()),
        "models.cross_seed_scan" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, dirs: Vec<PathBuf>, min_anchor_bytes: Option<u64>);
            val(storage_interop::scan_local_dirs_for_cross_seed(&resolve_dir(p.data_dir), &p.dirs, p.min_anchor_bytes)
                .map_err(|e| FfiError::failed("cross_seed_scan_error", e))?)
        }
        "models.cross_seed_ingest" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, infohash_v2: String,
                matched_files: Vec<storage_interop::CrossSeedMatchedFile>,
            );
            val(share_rt().ingest_cross_seed_repo(&resolve_dir(p.data_dir), &p.infohash_v2, &p.matched_files)
                .map_err(|e| FfiError::failed("cross_seed_ingest_error", e))?)
        }
        "models.share_stop" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, share_id: Option<String>, id: Option<String>);
            let (dir, target) = (resolve_dir(p.data_dir), p.id.or(p.share_id));
            let stopped = ffi_runtime().block_on(share_rt().stop_transfers(&dir, target.as_deref()))
                .map_err(|e| FfiError::new("share_stop_error", e))?;
            Ok(json!({ "stopped": stopped }))
        }
        "models.inspect_local_torrent" => {
            let trimmed = jp.req_raw("input")?.trim();
            if trimmed.starts_with("magnet:") {
                let magnet = cloak_model_share::inspect_magnet_uri(trimmed, &[])
                    .map_err(|e| FfiError::failed("inspect_error", e))?;
                Ok(json!({ "kind": "magnet", "magnet": magnet }))
            } else {
                let bytes = cloak_core::storage::read_bounded_regular_file_if_present(
                    Path::new(trimmed),
                    cloak_model_share::MAX_METAINFO_BYTES as u64,
                    "torrent metainfo",
                )
                .map_err(|e| FfiError::failed("io_error", e))?
                .ok_or_else(|| FfiError::failed("io_error", "Torrent file not found."))?;
                let torrent = cloak_model_share::inspect_local_torrent_bytes(&bytes, &[])
                    .map_err(|e| FfiError::failed("inspect_error", e))?;
                Ok(json!({ "kind": "torrent", "torrent": torrent }))
            }
        }
        "models.download_start" => {
            let p = ffi_params!(params;
                models_dir: PathBuf, model_id: String, files: Option<Vec<ModelFileSpec>>, base_url: Option<String>,
                reuse_roots: Option<Vec<PathBuf>>, parallel_threshold: Option<u64>, override_path: Option<PathBuf>,
                security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool,
            );
            if !is_safe_model_id(&p.model_id) { return Err(FfiError::invalid(format!("unsafe model_id '{}'", p.model_id))); }
            // Enforce provisioning policy using the strictest of synced host policy and caller-supplied fields.
            let synced = synced_model_policy();
            if synced.synced {
                cloak_core::check_provisioning_allowed(synced.security_profile, synced.offline_session_enforced, "Model download")
                    .map_err(|e| FfiError::new("policy_blocked", e))?;
            }
            let effective_profile = p.security_profile.unwrap_or(synced.security_profile);
            let effective_offline = p.offline_session_enforced || (synced.synced && synced.offline_session_enforced);
            cloak_core::check_provisioning_allowed(effective_profile, effective_offline, "Model download")
                .map_err(|e| FfiError::new("policy_blocked", e))?;
            let files = match p.files {
                Some(f) => f,
                None => find_curated_model(&p.model_id, p.override_path.as_deref()).map_err(model_err)?.files,
            };
            let (total_bytes, task_id) = (files.iter().map(|f| f.size).sum::<u64>(), Uuid::new_v4().to_string());
            let entry = AsyncTaskEntry::new(DownloadTaskSnapshot {
                task_id: task_id.clone(), model_id: p.model_id.clone(), status: "running".into(),
                progress: None, error: None, receipt: None,
            });
            let cancel = Arc::clone(&entry.cancel);
            {
                let mut tasks = download_tasks().lock().unwrap_or_else(|e| e.into_inner());
                prune_finished_tasks(&mut tasks);
                tasks.insert(task_id.clone(), Arc::clone(&entry));
            }
            let (base, roots, threshold, mid, mdir) = (
                p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()),
                p.reuse_roots.unwrap_or_else(|| local_weight_search_roots(&p.models_dir)),
                p.parallel_threshold.unwrap_or(PARALLEL_DOWNLOAD_THRESHOLD_BYTES),
                p.model_id.clone(), p.models_dir,
            );
            ffi_runtime().spawn(async move {
                let cb_entry = Arc::clone(&entry);
                let res = cloak_core::download_files_verified_with_cancel(&mdir, &mid, &files, &base, &roots, threshold, Some(cancel), move |prog| {
                    if let Ok(mut s) = cb_entry.snapshot.lock() { s.progress = Some(prog); }
                }).await;
                if let Ok(mut s) = entry.snapshot.lock() {
                    match res {
                        Ok(receipt) => { s.status = "completed".into(); s.receipt = Some(receipt); }
                        Err(cloak_core::ModelError::Cancelled) => s.status = "cancelled".into(),
                        Err(e) => { s.status = "failed".into(); s.error = Some(e.to_string()); }
                    }
                }
                finish_async_task(download_tasks(), &entry);
            });
            Ok(json!({ "taskId": task_id, "modelId": p.model_id, "totalBytes": total_bytes }))
        }
        "models.download_progress" => {
            let tid = jp.req_raw("taskId")?;
            let e = download_tasks().lock().unwrap_or_else(|e| e.into_inner()).get(tid).cloned()
                .ok_or_else(|| FfiError::new("not_found", format!("download task '{tid}' not found")))?;
            val(e.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone())
        }
        "models.download_cancel" => Ok(json!({ "cancelled": cancel_async_task(download_tasks(), jp.req_raw("taskId")?) })),
        "models.inspect_local_gguf" => {
            let p = ffi_params!(params; path: PathBuf, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>);
            val(inspect_local_gguf_file(&p.path, default_host_ram_bytes(p.host_ram_bytes), p.host_free_disk_bytes).map_err(studio_err)?)
        }
        "models.inspect_hf_repo" | "models.inspect_hf_mlx_repo" => {
            let p = ffi_params!(params;
                repo_ref: String, preferred_file: Option<String>, security_profile: Option<SecurityProfile>,
                #[serde(default)] offline_session_enforced: bool, base_url: Option<String>, bearer_token: Option<String>,
                is_apple_silicon: Option<bool>, host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>,
            );
            let cfg = HfInspectConfig {
                security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly),
                offline_session_enforced: p.offline_session_enforced,
                base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()),
                bearer_token: p.bearer_token,
                host_ram_bytes: default_host_ram_bytes(p.host_ram_bytes),
                host_free_disk_bytes: p.host_free_disk_bytes,
                is_apple_silicon: p.is_apple_silicon.unwrap_or_else(is_apple_silicon_host),
            };
            if op == "models.inspect_hf_repo" {
                async_val(inspect_hf_gguf_repo(&p.repo_ref, p.preferred_file.as_deref(), &cfg), studio_err)
            } else {
                async_val(inspect_hf_mlx_repo(&p.repo_ref, &cfg), studio_err)
            }
        }
        "models.search_hf_gguf" | "models.search_hf_mlx" => {
            let p = ffi_params!(params; query: String, limit: Option<usize>, security_profile: Option<SecurityProfile>, #[serde(default)] offline_session_enforced: bool, base_url: Option<String>);
            let cfg = HfInspectConfig {
                security_profile: p.security_profile.unwrap_or(SecurityProfile::LocalOnly),
                offline_session_enforced: p.offline_session_enforced,
                base_url: p.base_url.unwrap_or_else(|| DEFAULT_HUGGINGFACE_BASE_URL.into()),
                ..Default::default()
            };
            let lim = p.limit.unwrap_or(10);
            if op == "models.search_hf_gguf" {
                async_val(search_hf_gguf_repos(&p.query, lim, &cfg), studio_err)
            } else {
                async_val(search_hf_mlx_repos(&p.query, lim, &cfg), studio_err)
            }
        }
        "models.list_pinned_artifacts" => val(PinnedArtifactStore::open(&jp.data_dir()).data),
        "models.pin_artifact" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, artifact: ModelArtifact, profile: Option<ExecutionProfile>, engine_build: Option<String>, backend: Option<String>);
            let mut store = open_pinned(p.data_dir);
            let added = store.pin_artifact(p.artifact, p.profile, p.engine_build, p.backend).map_err(studio_err)?;
            Ok(json!({ "addedSideBySide": added, "store": store.data }))
        }
        "models.remove_pinned_artifact" => {
            let mut store = PinnedArtifactStore::open(&jp.data_dir());
            let removed = store.remove_artifact(jp.req_raw("artifactId")?).map_err(studio_err)?;
            Ok(json!({ "removed": removed, "store": store.data }))
        }
        "models.set_active_pinned_artifact" => {
            let mut store = PinnedArtifactStore::open(&jp.data_dir());
            store.set_active(jp.opt("artifactId").map(str::to_string)).map_err(studio_err)?;
            val(store.data)
        }
        "models.smoke_check_loopback" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, base_url: String, model_id: String, artifact_id: String,
                profile: Option<ExecutionProfile>, hardware_summary: Option<String>, #[serde(default)] cold_load: bool,
                timeout_secs: Option<u64>, #[serde(default)] run_json_fixture: bool, #[serde(default = "default_true")] persist: bool,
            );
            let mut store = open_pinned(p.data_dir);
            let profile = p.profile.unwrap_or_else(|| store.evaluation_profile(&p.artifact_id));
            let run = ffi_runtime().block_on(run_loopback_smoke_check(SmokeCheckRequest {
                base_url: p.base_url, model_id: p.model_id, artifact_id: p.artifact_id.clone(), profile,
                hardware_summary: p.hardware_summary.unwrap_or_else(|| "This device".into()),
                cold_load: p.cold_load, timeout_secs: p.timeout_secs, run_json_fixture: p.run_json_fixture,
            })).map_err(studio_err)?;
            if p.persist { store.record_evaluation(run.clone()).map_err(studio_err)?; }
            Ok(json!({ "run": run, "connectedAppSpec": store.export_connected_app_spec(&p.artifact_id) }))
        }
        "models.connected_app_spec" => {
            let store = PinnedArtifactStore::open(&jp.data_dir());
            let id = jp.opt("artifactId").map(str::to_string).or(store.data.active_artifact_id.clone());
            val(id.as_deref().and_then(|id| store.export_connected_app_spec(id)))
        }
        "models.inspect_local_mlx" => {
            let p = ffi_params!(params;
                dir: PathBuf, is_apple_silicon: Option<bool>,
                host_ram_bytes: Option<u64>, host_free_disk_bytes: Option<u64>,
            );
            let is_as = p.is_apple_silicon.unwrap_or_else(is_apple_silicon_host);
            let ram = default_host_ram_bytes(p.host_ram_bytes);
            val(inspect_local_mlx_dir(&p.dir, is_as, ram, p.host_free_disk_bytes).map_err(studio_err)?)
        }
        "models.extended_eval" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, #[serde(flatten)] req: ExtendedEvalRequest,
                #[serde(default = "default_true")] persist: bool,
            );
            let store = p.persist.then(|| open_pinned(p.data_dir));
            let summary = ffi_runtime().block_on(run_extended_evaluation(p.req)).map_err(studio_err)?;
            if let Some(mut store) = store { store.record_evaluation(summary.run.clone()).map_err(studio_err)?; }
            val(summary)
        }
        "models.compare_profiles" => async_val(compare_two_profiles(parse_params::<CompareProfilesRequest>(params)?), studio_err),
        "models.platform_isolation_posture" => val(detect_platform_isolation_posture()),
        "models.offline_readiness" => val(check_offline_readiness(&parse_params::<OfflineReadinessInput>(params)?)),
        "models.prepare_cloud_escalation" => {
            let req = parse_params::<EscalationBuildRequest>(params)?;
            val(prepare_cloud_escalation_bundle(&req).map_err(studio_err)?)
        }
        "models.export_mobile_mesh_models" => val(export_pinned_models_for_mobile_companion(&PinnedArtifactStore::open(&jp.data_dir()))),
        "models.export_recipe_bundle" => {
            let store = PinnedArtifactStore::open(&jp.data_dir());
            let label = jp.opt("sourceDeviceLabel").unwrap_or("This device");
            val(export_model_recipe_bundle(&store, jp.req_raw("artifactId")?, label).map_err(studio_err)?)
        }
        "models.import_recipe_bundle" => {
            let mut store = PinnedArtifactStore::open(&jp.data_dir());
            let art = import_model_recipe_bundle(&mut store, jp.req_raw("recipeJson")?).map_err(studio_err)?;
            Ok(json!({ "artifact": art, "store": store.data }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}


#[inline(never)]
fn dispatch_workspace_and_account(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- RAG, Archive, Inbox ----
        "rag.parse_markdown_metadata" => val(MarkdownNoteMetadata::parse(&ffi_params!(params; markdown: String).markdown)),
        "rag.is_allowed_file" => Ok(json!({ "allowed": is_allowed_rag_file(Path::new(&ffi_params!(params; path: String).path)) })),
        "rag.extract_safe_query_terms" => val(extract_safe_query_terms(&ffi_params!(params; query: String).query)),
        "library_archive.seal_envelope" => {
            let p = ffi_params!(params; version: u8, plaintext_base64: String, password: String);
            let (pass, plain) = (Zeroizing::new(p.password), Zeroizing::new(b64_decode(&p.plaintext_base64)?));
            let bytes = Zeroizing::new(seal_raw_envelope(p.version, &pass, &plain).map_err(|e| FfiError::new("archive_error", e))?);
            Ok(json!({ "archiveBase64": b64_encode(&bytes) }))
        }
        "library_archive.open_envelope" => {
            let p = ffi_params!(params; archive_base64: String, password: String);
            let (pass, bytes) = (Zeroizing::new(p.password), Zeroizing::new(b64_decode(&p.archive_base64)?));
            let (version, plain) = open_raw_envelope(&bytes, &pass).map_err(|e| FfiError::new("archive_error", e))?;
            Ok(json!({ "version": version, "plaintextBase64": b64_encode(&plain) }))
        }
        "secrets_broker.client_scripts" => Ok(json!({
            "agentInstructions": sb::AGENT_INSTRUCTIONS_SNIPPET,
            "gitSshSign": sb::GIT_SSH_SIGN_SCRIPT,
            "opRemote": sb::OP_REMOTE_SCRIPT,
        })),
        "secrets_broker.clean" => {
            let p = ffi_params!(params; text: String, limit: usize);
            Ok(json!({ "text": sb::clean(&p.text, p.limit) }))
        }
        "secrets_broker.fingerprint" => Ok(json!({ "fingerprint": sb::fingerprint(&b64_decode(&ffi_params!(params; blob_base64: String).blob_base64)?) })),
        "secrets_broker.resolve_op_path" => Ok(json!({ "path": sb::resolve_op_path(&ffi_params!(default params; configured: Option<String>).configured.unwrap_or_default()) })),
        "secrets_broker.parse_known_hosts" => val(sb::parse_known_hosts(Path::new(&ffi_params!(params; path: String).path))),
        "secrets_broker.sshsig_namespace" => Ok(json!({ "namespace": sb::sshsig_namespace(&b64_decode(&ffi_params!(params; sign_request_base64: String).sign_request_base64)?) })),
        "secrets_broker.login_target" => {
            let target = sb::login_target(&b64_decode(&ffi_params!(params; sign_request_base64: String).sign_request_base64)?);
            Ok(match target {
                Some((fp, user)) => json!({ "hostFingerprint": fp, "user": user }),
                None => Value::Null,
            })
        }
        "private_inbox.is_refused_secret_file" => Ok(json!({ "refused": is_refused_secret_file(Path::new(&ffi_params!(params; path: String).path)) })),
        "private_inbox.safe_library_slug" => Ok(json!({ "slug": safe_library_slug(&ffi_params!(params; title: String).title) })),

        // ---- Regents Account ----
        "regents_account.generate_pkce_pair" => {
            let (v, challenge) = generate_pkce_pair().map_err(|e| FfiError::failed("regents_error", e))?;
            Ok(json!({ "verifier": *v, "challenge": challenge }))
        }
        "regents_account.compute_pkce_s256_challenge" => Ok(json!({ "challenge": compute_pkce_s256_challenge(&ffi_params!(params; verifier: String).verifier) })),
        "regents_account.canonical_link_poll_message" => {
            let p = ffi_params!(params; link_id: String, pkce_verifier: String);
            Ok(json!({ "message": canonical_link_poll_message(&p.link_id, &p.pkce_verifier) }))
        }
        "regents_account.verify_link_poll_signature" => {
            let p = ffi_params!(params; public_key_b64: String, signature_b64: String, link_id: String, pkce_verifier: String);
            Ok(json!({ "valid": verify_link_poll_signature(&p.public_key_b64, &p.link_id, &p.pkce_verifier, &p.signature_b64) }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_runtime(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Local Server, Failover, Neural PII, Decisions & KV Cache ----
        "local_server.validate_completion" => {
            let p = ffi_params!(params; completion_base64: String, model: String, text_only: bool, #[serde(default)] strict_model_echo: bool);
            let raw = b64_decode(&p.completion_base64)?;
            if p.strict_model_echo {
                let echoed = serde_json::from_slice::<Value>(&raw)
                    .ok()
                    .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string));
                verify_strict_model_echo(&p.model, echoed.as_deref())
                    .map_err(|e| FfiError::new("model_mismatch", e.to_string()))?;
            }
            cloak_door::chat_stream::local_completion_text(&raw, &p.model, p.text_only)
                .map_err(|e| FfiError::failed(match &e {
                    cloak_door::ChatStreamError::ThinkingLimit => "local_thinking_limit",
                    cloak_door::ChatStreamError::EmptyReply => "local_empty_reply",
                    _ => "invalid_local_reply",
                }, e))?;
            Ok(Value::Null)
        }
        "local_server.is_loopback_url" => Ok(json!({ "loopback": is_loopback_url(&ffi_params!(params; url: String).url) })),
        "local_server.discover" => {
            let p = ffi_params!(default params; timeout_ms: Option<u64>, #[serde(default)] custom_endpoints: Vec<String>);
            let ms = p.timeout_ms.unwrap_or(600).clamp(100, 5000);
            val(ffi_runtime().block_on(discover_loopback_servers_with_custom(Duration::from_millis(ms), &p.custom_endpoints)))
        }
        "local_server.check_capability_guard" => {
            let p = ffi_params!(params; kind: String, body_base64: String);
            let body: Value = serde_json::from_slice(&b64_decode(&p.body_base64)?).map_err(|e| FfiError::invalid(e.to_string()))?;
            check_external_capability_guard(&p.kind, &body).map_err(|e| FfiError::new("unsupported_capability", e.to_string()))?;
            Ok(json!({ "allowed": true }))
        }
        "local_server.format_error" => {
            let p = ffi_params!(params; kind: String, raw: String);
            let message = match p.kind.trim().to_ascii_lowercase().as_str() {
                "muse-inference" => format_muse_inference_error(&p.raw),
                "omlx" => format_omlx_error(&p.raw),
                _ => None,
            };
            Ok(json!({ "message": message }))
        }
        "attachments.encode_mp4_data_uri" => {
            let p = ffi_params!(params; bytes_base64: String);
            let raw = b64_decode(&p.bytes_base64)?;
            let uri = cloak_core::encode_mp4_data_uri(&raw).map_err(FfiError::invalid)?;
            Ok(json!({ "dataUri": uri }))
        }
        "local_server.evaluate_targets" => {
            let p = ffi_params!(params; candidates: Vec<TargetEvidence>, requirements: ExecutionRequirements, now_unix: Option<u64>);
            let now = p.now_unix.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()));
            val(evaluate_target_candidates(&p.candidates, &p.requirements, now))
        }
        "failover.classify_outcome" => {
            let p = ffi_params!(params; route: DoorRoute, error_code: String, retry_after_secs: Option<u64>, #[serde(default)] accepted_paid_work: bool);
            val(classify_routing_outcome(p.route, &p.error_code, p.retry_after_secs, p.accepted_paid_work))
        }
        "failover.record_outcome" => {
            let p = ffi_params!(params; route: DoorRoute, model_id: Option<String>, failure: Option<String>, #[serde(default)] accepted_paid_work: bool);
            let mut h = shared_provider_health().lock().unwrap_or_else(|e| e.into_inner());
            h.record_for_model(p.route, p.model_id.as_deref(), p.failure.as_deref(), p.accepted_paid_work, Instant::now());
            Ok(json!({ "recorded": true }))
        }
        "failover.select_route" => {
            let p = ffi_params!(params; preset: SmartPrivatePreset, profile: SecurityProfile, prompt: Option<String>, #[serde(default)] local_ready: bool, ready_routes: Option<Vec<DoorRoute>>, decision_url: Option<String>);
            let health = shared_provider_health().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (engine, ready) = (DecisionEngine::new(p.decision_url), p.ready_routes);
            let (routes, decision) = ffi_runtime().block_on(select_auto_routes(&health, &engine, p.prompt.as_deref(), p.preset, p.profile, p.local_ready, |r| ready.as_ref().is_none_or(|l| l.contains(&r)), Instant::now()));
            Ok(json!({ "routes": routes, "decision": decision }))
        }
        "neural_pii.scan" => {
            let p = ffi_params!(params; text: String, model_dir: Option<PathBuf>, #[serde(default)] load_if_present: bool);
            let dir = p.model_dir.unwrap_or_else(|| default_data_dir().join("newmean-pii"));
            let mgr = NEURAL_PII_CACHE.get_or_init(&dir, || NeuralPiiManager::new(dir.clone()));
            if p.load_if_present { mgr.refresh_install_state(true); }
            let spans = mgr.detect_spans(&p.text).map_err(|e| FfiError::failed("neural_pii_error", e))?;
            let encoded: Vec<Value> = spans.into_iter().map(|s| json!({ "start": s.range.start, "end": s.range.end, "kind": s.kind, "text": p.text.get(s.range.clone()).unwrap_or("") })).collect();
            Ok(json!({ "spans": encoded, "status": mgr.snapshot() }))
        }
        "decisions.evaluate" => {
            let p = ffi_params!(params; #[serde(flatten)] request: DecisionRequest, local_url: Option<String>);
            val(ffi_runtime().block_on(DecisionEngine::new(p.local_url).evaluate(&p.request)))
        }
        "kv_cache.status" => {
            let p = ffi_params!(default params; dir: Option<PathBuf>, max_bytes: Option<u64>);
            val(get_or_open_kv_cache(p.dir.unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir())), p.max_bytes)?.status())
        }
        "kv_cache.put_slot" | "kv_cache.get_slot" => adaptive::dispatch_kv_slot(op, params),
        "kv_cache.shred_all" => {
            let dir = ffi_params!(default params; dir: Option<PathBuf>)
                .dir
                .unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir()));
            adaptive::wipe_kv_staging(&dir);
            let shredded = get_or_open_kv_cache(dir, None)?
                .shred_all()
                .map_err(|e| FfiError::failed("kv_cache_error", e))?;
            Ok(json!({ "shredded": shredded }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_providers(op: &str, params: Value) -> FfiResult {
    match op {
        // ---- Cloud Provider Registry, Signed Catalog, Prime, OpenRouter & Task Grants ----
        "providers.list_definitions" => val(ProviderRegistry::bundled().list()),
        "providers.integration_catalog" => {
            let sphere = if params.is_null() {
                None
            } else {
                ffi_params!(params; #[serde(default)] sphere: Option<cloak_core::IntegrationSphere>).sphere
            };
            val(ProviderRegistry::bundled().integration_catalog(sphere))
        }
        "providers.privacy_taxonomy" => val(ProviderRegistry::bundled().evaluate_taxonomy(&if params.is_null() { RuntimePrivacyContext::default() } else { parse_params(params)? })),
        "providers.privacy_matrix" => {
            let p = ffi_params!(params; provider_id: String, #[serde(default)] context: Option<RuntimePrivacyContext>);
            let reg = ProviderRegistry::bundled();
            let def = reg.get(&p.provider_id).ok_or_else(|| FfiError::invalid(format!("unknown provider '{}'", p.provider_id)))?;
            let modes = reg.evaluated_modes_for(&def.id, &p.context.unwrap_or_default());
            Ok(json!({ "providerId": def.id, "displayName": def.display_name, "privacyMatrix": def.privacy_matrix, "cancellationSemantics": def.cancellation_semantics, "supportedPlatforms": def.supported_platforms, "torSupport": def.tor_support, "modes": modes, "localSpendCapDisclaimer": (def.id == "prime_inference").then_some(PRIME_LOCAL_SPEND_CAP_DISCLAIMER) }))
        }
        "providers.compat_prepare_request" => {
            let p = ffi_params!(
                params;
                route: DoorRoute,
                suffix: String,
                method: String,
                body: Option<Value>,
                #[serde(flatten)] cfg: cloak_door::CloudRouteSettings
            );
            let req = cloak_door::compat_prepare_request(p.route, &p.cfg, &p.suffix, &p.method, p.body)
                .map_err(|e| FfiError::new(e.code, e.message))?;
            val(req)
        }
        "providers.compat_postprocess" => {
            let p = ffi_params!(
                params;
                route: DoorRoute,
                status: u16,
                #[serde(default)] is_models: bool,
                body_base64: String,
                #[serde(default)] headers: std::collections::BTreeMap<String, String>,
                #[serde(flatten)] cfg: cloak_door::CloudRouteSettings
            );
            let body_bytes = b64_decode(&p.body_base64)?;
            let (out, evidence) = cloak_door::compat_postprocess_with_evidence(
                p.route, &p.cfg, p.status, p.is_models, &p.headers, &body_bytes,
            )
            .map_err(|e| FfiError::new(e.code, e.message))?;
            Ok(json!({ "bodyBase64": b64_encode(&out), "evidenceStatus": evidence }))
        }
        "providers.validate_url" => {
            let p = ffi_params!(params; provider_id: String, url: String);
            match ProviderRegistry::bundled().validate_url(&p.provider_id, &p.url) {
                Ok(_) => Ok(json!({ "allowed": true })),
                Err(e) => Ok(json!({ "allowed": false, "reason": e.to_string() })),
            }
        }
        "prime.parse_models" => {
            let p = ffi_params!(params; body: Option<String>, body_base64: Option<String>);
            let raw = match (p.body, p.body_base64) {
                (Some(s), _) => s.into_bytes(),
                (None, Some(b64)) => b64_decode(&b64)?,
                (None, None) => return Err(FfiError::invalid("provide body or bodyBase64")),
            };
            let cat = SignedCatalog::bundled();
            val(parse_prime_models(&raw, Some(&cat)).map_err(|e| FfiError::failed("prime_models_error", e))?)
        }
        "catalog.load_verified" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let cat = p.data_dir.as_deref().map(CatalogStore::new).map(|s| s.load_verified()).unwrap_or_else(SignedCatalog::bundled);
            val(cat)
        }
        "openrouter.zdr_status" => {
            let p = ffi_params!(params; zdr_requested: bool, safety_retention_disabled: Option<bool>);
            let status = cloak_door::OpenRouterZdrStatus::evaluate(p.zdr_requested, p.safety_retention_disabled);
            Ok(json!({ "status": status, "badge": status.badge() }))
        }
        "openrouter.start_pkce" => {
            let p = ffi_params!(params; callback_port: u16);
            let now = Utc::now();
            let sess = cloak_door::OpenRouterPkceSession::start(p.callback_port, now).map_err(|e| FfiError::failed("pkce_error", e))?;
            {
                let mut sessions = openrouter_pkce_sessions().lock().unwrap_or_else(|e| e.into_inner());
                sessions.retain(|_, s| s.expires_at > now);
                while sessions.len() >= MAX_OPENROUTER_PKCE_SESSIONS {
                    let Some(oldest) = sessions.iter().min_by_key(|(_, s)| s.expires_at).map(|(k, _)| k.clone()) else { break };
                    sessions.remove(&oldest);
                }
                sessions.insert(sess.state.clone(), sess.clone());
            }
            Ok(json!({ "authUrl": sess.auth_url, "callbackUrl": sess.callback_url, "state": sess.state, "challenge": sess.challenge, "expiresAt": sess.expires_at.to_rfc3339() }))
        }
        "openrouter.consume_pkce" => {
            let p = ffi_params!(params; state: String, code: String);
            let now = Utc::now();
            let sess = {
                let mut sessions = openrouter_pkce_sessions().lock().unwrap_or_else(|e| e.into_inner());
                sessions.retain(|_, s| s.expires_at > now);
                sessions.remove(&p.state)
            }.ok_or_else(|| FfiError::new("pkce_not_found", "Unknown or expired OpenRouter PKCE state."))?;
            let verified_code = sess.verify_callback(&p.state, &p.code, now).map_err(|e| FfiError::new("pkce_invalid", e))?;
            Ok(json!({ "exchangeBody": sess.exchange_request_body(&verified_code), "callbackUrl": sess.callback_url }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

fn tm_err(e: cloak_core::taskmarket::TaskmarketError) -> FfiError { FfiError::failed("taskmarket_error", e) }
fn open_tm_offline_checked(
    data_dir: Option<PathBuf>,
    params: &Value,
    requested: Option<SecurityProfile>,
) -> Result<(TaskmarketController, SecurityProfile), FfiError> {
    let dir = data_dir.unwrap_or_else(default_data_dir);
    cloak_core::taskmarket::open_offline_checked(dir, params, requested).map_err(tm_err)
}
fn open_tm(d: Option<PathBuf>) -> Result<TaskmarketController, FfiError> { TaskmarketController::open(d.unwrap_or_else(default_data_dir)).map_err(tm_err) }
fn open_tm_with_ledger(d: Option<PathBuf>, lp: Option<PathBuf>) -> Result<TaskmarketController, FfiError> {
    let dir = d.unwrap_or_else(default_data_dir);
    match lp { Some(p) => TaskmarketController::open_with_spend_ledger(dir, p), None => TaskmarketController::open(dir) }.map_err(tm_err)
}
fn open_tm_readonly_with_ledger(
    d: Option<PathBuf>,
    lp: Option<PathBuf>,
) -> Result<TaskmarketController, FfiError> {
    let dir = d.unwrap_or_else(default_data_dir);
    match lp {
        Some(p) => TaskmarketController::open_readonly_with_spend_ledger(dir, p),
        None => TaskmarketController::open_readonly(dir),
    }
    .map_err(tm_err)
}
fn load_tm_signer(c: &TaskmarketController, key_hex: Option<String>, missing_msg: &str) -> Result<EvmSecp256k1Signer, FfiError> {
    match key_hex.filter(|k| !k.trim().is_empty()) {
        Some(raw) => EvmSecp256k1Signer::from_private_key_hex(Zeroizing::new(raw).to_string()).map_err(tm_err),
        None => c.load_vault_signer().map_err(tm_err)?.ok_or_else(|| FfiError::new("taskmarket_error", missing_msg)),
    }
}

#[inline(never)]
fn dispatch_taskmarket(op: &str, params: Value) -> FfiResult {
    let action = op.strip_prefix("taskmarket.").unwrap_or(op);
    if action == "evaluate_compute_arbitration" {
        return val(cloak_core::evaluate_compute_arbitration(&parse_params::<cloak_core::ComputeArbiterInput>(params)?));
    }
    if action == "recommend_model" {
        let p = ffi_params!(params; data_dir: Option<PathBuf>, task: Option<cloak_core::RichTaskDetail>, raw_task: Option<Value>, host_ram_gib: Option<u64>, installed_models: Option<Vec<String>>);
        let dir = p.data_dir.unwrap_or_else(default_data_dir);
        let detail = match (p.task, p.raw_task) { (Some(t), _) => t, (None, Some(r)) => cloak_core::parse_rich_task_detail(&r, Utc::now()), _ => return Err(FfiError::invalid("provide task or rawTask")) };
        let inst = p.installed_models.unwrap_or_else(|| cloak_core::models::scan_installed_models(&cloak_core::models::default_models_dir(&dir), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect());
        let pin_store = cloak_core::local_models_studio::PinnedArtifactStore::open(&dir);
        return val(cloak_core::recommend_model_for_task_with_flywheel(&detail, p.host_ram_gib.or_else(cloak_core::models::detect_system_memory_gib).unwrap_or(16), &inst, &pin_store, &dir.join("taskmarket")));
    }
    if action == "safe_staging_probe" {
        let p = ffi_params!(params; data_dir: Option<PathBuf>, source_path: PathBuf);
        let dir = p.data_dir.unwrap_or_else(default_data_dir);
        let (_, bytes) = cloak_core::taskmarket::read_safe_mcp_staging_bytes(&dir, &p.source_path, 8_000, true)
            .map_err(tm_err)?;
        let text = if bytes.contains(&0) { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() };
        return Ok(json!({ "text": text }));
    }
    if is_shared_taskmarket_action(action) {
        let dir = params.get("dataDir").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(PathBuf::from).unwrap_or_else(default_data_dir);
        if let Some(res) = cloak_core::taskmarket::dispatch_stateless_taskmarket_action(&dir, action, params.clone())
            .map_err(|e| match e { TaskmarketDispatchError::InvalidParams(m) => FfiError::invalid(m), TaskmarketDispatchError::Core(e) => tm_err(e) })?
        {
            return Ok(res);
        }
        let lp = params.get("spendLedgerPath").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(PathBuf::from);
        let mut c = open_tm_with_ledger(Some(dir.clone()), lp)?;
        cloak_core::taskmarket::enforce_offline_posture(&mut c, &dir, &params);
        let ctx = TaskmarketDispatchCtx {
            include_raw_in_highlighted: true,
            require_export_output_path: true,
            allow_param_spend_policy: true,
            allow_param_private_corpus: true,
            ..Default::default()
        };
        return ffi_runtime()
            .block_on(dispatch_taskmarket_action(&mut c, &dir, action, params, &ctx))
            .map_err(|e| match e { TaskmarketDispatchError::InvalidParams(m) => FfiError::invalid(m), TaskmarketDispatchError::Core(e) => tm_err(e) })?
            .ok_or_else(|| FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}")));
    }
    match action {
        "snapshot" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>);
            val(open_tm_readonly_with_ledger(p.data_dir, p.spend_ledger_path)?.snapshot())
        }
        "export_wallet_entry" => val(open_tm(ffi_params!(default params; data_dir: Option<PathBuf>).data_dir)?.export_wallet_vault_entry().map_err(tm_err)?),
        "update_config" => {
            let p = ffi_params!(params.clone(); data_dir: Option<PathBuf>, #[serde(flatten)] patch: TaskmarketConfigPatch);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let snap = cloak_core::taskmarket::update_config_offline_checked(dir, &params, p.patch)
                .map_err(tm_err)?;
            val(snap)
        }
        "update_grant" => { let p = ffi_params!(params; data_dir: Option<PathBuf>, #[serde(flatten)] patch: DeviceGrantPatch); let mut c = open_tm(p.data_dir)?; c.update_grant(p.patch).map_err(tm_err)?; val(c.snapshot()) }
        "approve_op" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, op_id: Uuid, artifact_id: Option<String>, #[serde(default)] biometric_verified: bool);
            val(
                open_tm(p.data_dir)?
                    .approve_or_refresh_op_with_biometric(
                        p.op_id,
                        p.artifact_id.as_deref(),
                        p.biometric_verified,
                    )
                    .map_err(tm_err)?,
            )
        }
        "base_transfer_tor" => {
            let p = ffi_params!(params.clone();
                data_dir: Option<PathBuf>, chain_id: Option<u64>, to: String, asset: String, amount_atomic: String,
                private_key_hex: Option<String>, gas_sponsor_private_key_hex: Option<String>,
                security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>,
                tor_socks_unix_path: Option<String>, rpc_url: Option<String>
            );
            let (c, eff) = open_tm_offline_checked(p.data_dir, &params, p.security_profile)?;
            let signer = load_tm_signer(&c, p.private_key_hex, "No Taskmarket wallet sealed in vault.")?;
            if p.gas_sponsor_private_key_hex.as_deref().is_some_and(|k| !k.trim().is_empty()) {
                return Err(FfiError::invalid("Cross-wallet gas sponsorship is disabled to prevent linking Work, Cloud, and Private Funds addresses on-chain. Use the gasless Tor permit bridge or fund this wallet directly."));
            }
            let (tor_port, tor_unix) =
                c.tor_socks(p.tor_socks_port, p.tor_socks_unix_path.as_deref());
            val(ffi_runtime()
                .block_on(cloak_core::send_base_transfer_over_tor_sponsored(
                    &signer,
                    None,
                    p.chain_id.unwrap_or(cloak_core::TASKMARKET_BASE_CHAIN_ID),
                    &p.to,
                    &p.asset,
                    &p.amount_atomic,
                    eff,
                    tor_port,
                    tor_unix,
                    p.rpc_url.as_deref(),
                ))
                .map_err(tm_err)?)
        }
        "relay_base_permit_tor" => {
            let p = ffi_params!(params.clone();
                data_dir: Option<PathBuf>, to: String, destination_asset: Option<String>, amount_micro_usd: u64,
                private_key_hex: Option<String>, security_profile: Option<SecurityProfile>,
                tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>
            );
            let (c, eff) = open_tm_offline_checked(p.data_dir, &params, p.security_profile)?;
            let signer = load_tm_signer(&c, p.private_key_hex, "No Taskmarket wallet sealed in vault.")?;
            let (tor_port, tor_unix) =
                c.tor_socks(p.tor_socks_port, p.tor_socks_unix_path.as_deref());
            val(ffi_runtime()
                .block_on(cloak_core::relay_base_usdc_permit_over_tor(
                    &signer,
                    &p.to,
                    p.destination_asset.as_deref().unwrap_or("ETH"),
                    p.amount_micro_usd,
                    eff,
                    tor_port,
                    tor_unix,
                    None,
                ))
                .map_err(tm_err)?)
        }
        "ack_notifications" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, #[serde(default)] ids: Vec<String>); let mut c = open_tm(p.data_dir)?; let cleared = c.acknowledge_notifications(&p.ids).map_err(tm_err)?; Ok(json!({ "cleared": cleared, "snapshot": c.snapshot() })) }
        "reset_corrupt_spend_ledger" => { let p = ffi_params!(default params; data_dir: Option<PathBuf>, spend_ledger_path: Option<PathBuf>, #[serde(default)] carry_forward_spent_today_micro_usd: u64); let mut c = open_tm_with_ledger(p.data_dir, p.spend_ledger_path)?; c.acknowledge_and_reset_corrupt_spend_ledger(p.carry_forward_spent_today_micro_usd).map_err(tm_err)?; val(c.snapshot()) }
        "poll_events" => {
            let p = ffi_params!(default params.clone();
                data_dir: Option<PathBuf>, #[serde(default)] tracked_task_ids: Vec<String>, caller_auth: Option<CallerAuth>
            );
            let (mut c, _) = open_tm_offline_checked(p.data_dir, &params, None)?;
            let adp = c.build_adapter(0).map_err(tm_err)?;
            let added = ffi_runtime().block_on(c.poll_events(adp.as_ref(), &p.tracked_task_ids, p.caller_auth.as_ref())).map_err(tm_err)?;
            Ok(json!({ "added": added, "snapshot": c.snapshot() }))
        }
        "mcp_tools" => Ok(json!({ "tools": taskmarket_mcp_tool_definitions() })),
        "agent_config" => Ok(taskmarket_agent_config_snippet(ffi_params!(default params; door_port: Option<u16>).door_port.unwrap_or(DEFAULT_DOOR_PORT))),
        "mcp_call" => dispatch_app_platform("app_platform.mcp_call", params),
        "check_margin_budget" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, estimated_micro_usd: u64);
            Ok(json!({ "check": cloak_core::check_task_margin_budget(&p.data_dir.unwrap_or_else(default_data_dir), &p.task_id, p.estimated_micro_usd) }))
        }
        "record_cloud_spend" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, task_id: String, spent_micro_usd: u64, harness_id: Option<String>);
            cloak_core::record_task_cloud_spend(&p.data_dir.unwrap_or_else(default_data_dir), &p.task_id, p.spent_micro_usd, p.harness_id.as_deref());
            Ok(json!({ "ok": true }))
        }
        "run_local_disclosure_review" => {
            let p = ffi_params!(params; base_url: String, model_id: String, draft_text: String, user_rule: String);
            val(ffi_runtime().block_on(cloak_core::run_local_disclosure_review(&p.base_url, &p.model_id, &p.draft_text, &p.user_rule)).map_err(tm_err)?)
        }
        "classify_economy_route" => {
            let p = ffi_params!(params; request_json: String, security_profile: SecurityProfile, #[serde(default)] offline_enforced: bool, #[serde(default)] app_local_only: bool, #[serde(default)] local_available: bool, #[serde(default)] cloud_available: bool, local_serving_context: Option<u32>, #[serde(default = "default_true")] local_supports_vision: bool, #[serde(default = "default_true")] local_supports_tools: bool, #[serde(default)] prior_local_failures: u32, #[serde(default = "default_true")] task_margin_allows_cloud: bool);
            let econ_in = cloak_core::extract_economy_route_input(
                p.request_json.as_bytes(), p.security_profile, p.offline_enforced, p.app_local_only,
                p.local_available, p.cloud_available, p.local_serving_context, p.local_supports_vision,
                p.local_supports_tools, p.prior_local_failures, p.task_margin_allows_cloud,
            );
            val(cloak_core::classify_economy_turn(&econ_in))
        }
        "prepare_companion_approval" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, op_id: Uuid);
            Ok(json!({ "approval": open_tm(p.data_dir)?.enqueue_companion_approval_for_op(p.op_id).map_err(tm_err)? }))
        }
        "companion_status" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, security_profile: Option<SecurityProfile>, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_status(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile.unwrap_or(SecurityProfile::LocalOnly), p.tor_socks_port, p.tor_socks_unix_path, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "companion_control" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, action: Option<String>, auto_accept: Option<bool>, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_control(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.tor_socks_port, p.tor_socks_unix_path, p.action.as_deref(), p.auto_accept, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "companion_task_action" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, security_profile: SecurityProfile, tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>, task_id: String, action: String, active_model: Option<String>, #[serde(default)] paused_by_qos: bool);
            val(cloak_core::companion_taskmarket_task_action(&p.data_dir.unwrap_or_else(default_data_dir), p.security_profile, p.tor_socks_port, p.tor_socks_unix_path, &p.task_id, &p.action, p.active_model.as_deref(), p.paused_by_qos).map_err(tm_err)?)
        }
        "companion_tasks" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>, limit: Option<usize>, cursor: Option<String>);
            val(open_tm(p.data_dir)?.companion_tasks_page(p.limit.unwrap_or(25), p.cursor.as_deref()))
        }
        "companion_resolve_approval" => {
            let p = ffi_params!(params.clone();
                data_dir: Option<PathBuf>, approval_id: String, decision: String, #[serde(default)] biometric_verified: bool,
                spend_policy: Option<SpendPolicy>, security_profile: Option<SecurityProfile>,
                tor_socks_port: Option<u16>, tor_socks_unix_path: Option<String>
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let pol = p.spend_policy.unwrap_or_default();
            let rt = (p.security_profile, p.tor_socks_port, p.tor_socks_unix_path);
            let resolved = ffi_runtime()
                .block_on(
                    cloak_core::taskmarket::companion_resolve_approval_offline_checked(
                        &dir,
                        &params,
                        &p.approval_id,
                        &p.decision,
                        p.biometric_verified,
                        &pol,
                        rt,
                    ),
                )
                .map_err(tm_err)?;
            Ok(json!({ "resolved": resolved }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}"))),
    }
}

fn default_lora_rank() -> u32 { 16 }
fn default_one_u32() -> u32 { 1 }
fn default_quant_bits() -> u8 { 4 }

#[inline(never)]
fn dispatch_orbio(op: &str, params: Value) -> FfiResult {
    let action = op.strip_prefix("orbio.").unwrap_or(op);
    let jp = JsonParams(&params);
    let data_dir = jp.data_dir();
    let tor = jp.tor_socks_proxy();
    let profile = jp.security_profile("profile");
    let via_tor = jp.bool("viaTor", false);

    match action {
        "status" => val(get_or_open_orbio_with_tor(Some(data_dir), tor).suite_status(profile)),
        "start_oauth" => {
            let p = ffi_params!(params; data_dir: Option<PathBuf>, profile: SecurityProfile, redirect_uri: String, #[serde(default)] extra_scopes: Vec<String>);
            async_val(get_or_open_orbio(p.data_dir).start_oauth(p.profile, &p.redirect_uri, &p.extra_scopes), orbio_err)
        }
        "validate_incognito_request" => {
            let (prompt, max_tokens) = validate_incognito_openai_compat_request(&ffi_params!(params; body: Value).body).map_err(orbio_err)?;
            Ok(json!({ "valid": true, "prompt": prompt, "maxTokens": max_tokens }))
        }
        "gateway_http" => {
            let p = ffi_params!(params; method: String, suffix: String, body_base64: Option<String>);
            let body_bytes = p.body_base64.as_deref().map(|b64| b64_decode(b64).map_err(|e| FfiError::new("invalid_body", e.message))).transpose()?;
            let svc = get_or_open_orbio_with_tor(Some(data_dir), tor);
            let bytes = ffi_runtime().block_on(svc.gateway_http(profile, &p.method, &p.suffix, body_bytes.as_deref(), via_tor)).map_err(orbio_err)?;
            Ok(json!({ "bodyBase64": b64_encode(&bytes) }))
        }
        other => {
            let svc = if matches!(other, "disconnect_local" | "cancel") {
                get_or_open_orbio(Some(data_dir.clone()))
            } else {
                get_or_open_orbio_with_tor(Some(data_dir.clone()), tor)
            };
            let ledger = (!jp.bool("skipInnerSpendLedger", false)
                && matches!(other, "run_private_text" | "call_tool" | "call_infra"))
            .then(|| get_or_open_orbio_spend_ledger(&data_dir));
            let sink: &dyn cloak_core::SpendSink = match ledger.as_deref() {
                Some(l) => l,
                None => &cloak_core::orbio::NoopOrbioSpendSink,
            };
            let default_pol = SpendPolicy::default();
            let ctx = OrbioDispatchCtx {
                profile,
                via_tor,
                spend_policy: &default_pol,
                spend_sink: sink,
                allow_param_via_tor: true,
                allow_param_spend_policy: true,
            };
            ffi_runtime()
                .block_on(svc.dispatch_shared_action(other, &params, &ctx))
                .map_err(orbio_err)?
                .ok_or_else(|| FfiError::new("unknown_op", format!("unsupported cloak-ffi op: {op}")))
        }
    }
}

#[inline(never)]
fn dispatch_opengradient(op: &str, params: Value) -> FfiResult {
    let action = op.strip_prefix("opengradient.").unwrap_or(op);
    let og_err = |e: OpenGradientError| FfiError::new(e.code(), e.to_string());
    let jp = JsonParams(&params);
    let data_dir = jp.data_dir();
    let tor = jp.tor_socks_proxy();
    // Fail-closed default: missing or malformed profile defaults strictly to LocalOnly.
    let profile = jp.security_profile("profile");
    let via_tor = jp.bool("viaTor", false);
    let updates_tor = matches!(
        action,
        "status" | "list_active_tees" | "opg_status" | "opg_approve_permit2"
            | "doctor" | "run_private_chat" | "run_verified_chat"
    );
    let svc = if updates_tor {
        cloak_door::providers::shared_opengradient_service(data_dir.clone(), tor)
    } else {
        cloak_door::providers::shared_opengradient_service_existing_tor(data_dir.clone())
    };

    match action {
        "set_api_key" => {
            svc.set_api_key(jp.opt("apiKey").map(str::to_string)).map_err(og_err)?;
            val(svc.suite_status(profile, None))
        }
        "disconnect" => {
            svc.disconnect().map_err(og_err)?;
            Ok(json!({ "disconnected": true }))
        }
        "start_cli_auth" => {
            if profile != SecurityProfile::PrivateCloud {
                return Err(FfiError::new("profile_blocked", profile.refusal_message("OpenGradient")));
            }
            let port = jp.u64("callbackPort").unwrap_or(17661) as u16;
            if let Some(prev) = opengradient_cli_auth_task().lock().unwrap_or_else(|e| e.into_inner()).take() {
                prev.abort();
            }
            let (bound_port, auth_url) = ffi_runtime().block_on(async {
                tokio::task::yield_now().await;
                let (listener, bound_port, auth_url) = OpenGradientService::bind_cli_auth_listener(port)
                    .await
                    .map_err(|e| FfiError::failed("cli_auth_bind", e))?;
                let svc_bg = Arc::clone(&svc);
                let handle = tokio::spawn(async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(120),
                        OpenGradientService::accept_cli_auth_loopback(listener, svc_bg),
                    )
                    .await;
                });
                *opengradient_cli_auth_task().lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
                Ok::<_, FfiError>((bound_port, auth_url))
            })?;
            Ok(json!({ "authUrl": auth_url, "callbackPort": bound_port }))
        }
        "ingest_cli_auth" => {
            svc.ingest_cli_auth_bundle(params.get("bundle").unwrap_or(&params)).map_err(og_err)?;
            val(svc.suite_status(profile, None))
        }
        other => {
            let ledger = (!jp.bool("skipInnerSpendLedger", false)
                && matches!(other, "run_private_chat" | "run_verified_chat"))
            .then(|| get_or_open_orbio_spend_ledger(&data_dir));
            let sink = ledger.as_deref().map(|l| l as &dyn cloak_core::SpendSink);
            let default_pol = SpendPolicy::default();
            let ctx = OpenGradientDispatchCtx {
                profile,
                via_tor,
                wallet_address: None,
                wallet_key: None,
                spend_policy: &default_pol,
                spend_sink: sink,
                allow_param_via_tor: true,
                allow_param_spend_policy: true,
                allow_param_wallet: true,
            };
            ffi_runtime()
                .block_on(svc.dispatch_shared_action(other, &params, &ctx))
                .map_err(og_err)?
                .ok_or_else(|| FfiError::new("unknown_op", format!("unsupported opengradient op: {op}")))
        }
    }
}

#[inline(never)]
fn dispatch_science(op: &str, params: Value) -> FfiResult {
    if op == "science.mcp_call" {
        return dispatch_app_platform("app_platform.mcp_call", params);
    }
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let req_sp = jp
        .parse_opt("securityProfile")
        .unwrap_or(SecurityProfile::LocalOnly);
    let req_off = jp.bool("offlineSessionEnforced", false);
    let (eff_sp, eff_off) = effective_science_policy(req_sp, req_off);
    let policy = cloak_core::ScienceActionPolicy {
        security_profile: eff_sp,
        offline_session_enforced: eff_off,
        require_tor: params.get("requireTor").and_then(Value::as_bool),
        allow_anon_public_reads: params.get("allowAnonPublicReads").and_then(Value::as_bool),
        tor_socks_port: jp.u64("torSocksPort").and_then(|v| u16::try_from(v).ok()),
        tor_socks_unix_path: jp.opt("torSocksUnixPath").map(str::to_string),
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
        allow_param_gate: true,
        allow_param_corpus: true,
        human_confirmed_override: None,
    };
    cloak_core::dispatch_science_action(&dir, op, &params, &policy)
        .map_err(|e| FfiError::new(e.code(), e.to_string()))
}

#[inline(never)]
fn dispatch_notebooks(op: &str, params: Value) -> FfiResult {
    if op == "notebooks.mcp_call" {
        return dispatch_app_platform("app_platform.mcp_call", params);
    }
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let (profile, offline) = effective_science_policy(
        jp.security_profile("securityProfile"),
        jp.bool("offlineSessionEnforced", false),
    );
    let policy = cloak_core::ScienceActionPolicy {
        security_profile: profile,
        offline_session_enforced: offline,
        require_tor: None,
        allow_anon_public_reads: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
        allow_param_gate: true,
        allow_param_corpus: true,
        human_confirmed_override: None,
    };
    cloak_core::dispatch_notebooks_action(&dir, op, &params, &policy)
        .map_err(|e| FfiError::new(e.code(), e.to_string()))
}

#[inline(never)]
fn dispatch_agent_home(op: &str, params: Value) -> FfiResult {
    let err = |e: cloak_core::AgentHomeError| FfiError::new(e.code(), e.to_string());
    let siwa_err = |e: cloak_core::SiwaError| FfiError::new("siwa_error", e.to_string());
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let now = Utc::now();
    let packs = || cloak_core::ProjectContextPackStore::open(&dir).map_err(err);
    let jobs = || cloak_core::JobJournal::open(&dir).map_err(err);
    let siwa = || cloak_core::SiwaIdentityManager::open(&dir, Default::default());
    match op {
        "agent_home.policy_snapshot" => {
            let dims: cloak_core::PolicyDimensions = jp.parse_opt("dimensions").unwrap_or_default();
            val(cloak_core::PolicyEpochStore::open(&dir).observe(dims, now).map_err(err)?)
        }
        "agent_home.evaluate_authority" => val(cloak_core::evaluate_authority(&parse_params(params)?, now)),
        "agent_home.pack_list" => val(packs()?.list_packs().map_err(err)?),
        "agent_home.pack_upsert" => {
            let pack: cloak_core::ProjectContextPack = parse_params(jp.field("pack")?)?;
            val(packs()?.upsert_pack(pack, now).map_err(err)?)
        }
        "agent_home.pack_get" => val(packs()?.get_pack(jp.req_uuid("projectId")?).map_err(err)?),
        "agent_home.pack_delete" => {
            Ok(json!({ "deleted": packs()?.delete_pack(jp.req_uuid("projectId")?).map_err(err)? }))
        }
        "agent_home.proposal_list" => val(packs()?.list_proposals().map_err(err)?),
        "agent_home.proposal_draft" => {
            val(packs()?.inspect_staged_handoff(jp.req_uuid("proposalId")?).map_err(err)?)
        }
        "agent_home.proposal_approve_handoff" => {
            let p = ffi_params!(params;
                proposal_id: Uuid, expected_proposal_hash: String,
                approver: cloak_core::Principal, live_policy: cloak_core::PolicySnapshot,
            );
            let out = packs()?
                .approve_staged_handoff_proposal(
                    p.proposal_id, &p.expected_proposal_hash, &p.approver, &p.live_policy, now,
                )
                .map_err(err)?;
            val(out)
        }
        "agent_home.proposal_deny" => {
            let p = ffi_params!(params;
                proposal_id: Uuid, approver: cloak_core::Principal, reason: Option<String>,
            );
            val(packs()?.deny_proposal(p.proposal_id, &p.approver, p.reason.as_deref()).map_err(err)?)
        }
        "agent_home.proposal_upgrade_legacy" => {
            let p = ffi_params!(params; proposal_id: Uuid, live_policy: cloak_core::PolicySnapshot);
            val(packs()?.upgrade_legacy_handoff_proposal(p.proposal_id, &p.live_policy, now).map_err(err)?)
        }
        "agent_home.receipt_list" => {
            let limit = jp.u64("limit").unwrap_or(50) as usize;
            val(cloak_core::ExecutionReceiptRecord::list_verified(&dir, limit).map_err(err)?)
        }
        "agent_home.siwa_grant_proposals" => {
            let agent_id = jp
                .opt("agentId")
                .map(|s| Uuid::parse_str(s).map_err(|e| FfiError::invalid(format!("invalid agentId: {e}"))))
                .transpose()?;
            val(siwa().list_grant_proposals(agent_id).map_err(siwa_err)?)
        }
        "agent_home.siwa_grant_approve" => {
            let p = ffi_params!(params;
                proposal_id: Uuid, expected_proposal_hash: String,
                live_policy_epoch: u64, expected_policy_epoch: Option<u64>,
            );
            let Some(expected) = p.expected_policy_epoch.filter(|&e| e > 0) else {
                return Err(FfiError::new(
                    "policy_epoch_drift",
                    format!(
                        "expectedPolicyEpoch must be a positive policy epoch (got {:?}, live epoch is {})",
                        p.expected_policy_epoch, p.live_policy_epoch
                    ),
                ));
            };
            if p.live_policy_epoch == 0 || p.live_policy_epoch != expected {
                return Err(FfiError::new(
                    "policy_epoch_drift",
                    format!("expected epoch {expected}, live epoch is {}", p.live_policy_epoch),
                ));
            }
            let (proposal, grant) = siwa()
                .approve_grant_proposal(p.proposal_id, &p.expected_proposal_hash, p.live_policy_epoch)
                .map_err(siwa_err)?;
            Ok(json!({ "proposal": proposal, "grant": grant }))
        }
        "agent_home.siwa_grant_deny" => {
            let out = siwa()
                .deny_grant_proposal(jp.req_uuid("proposalId")?, jp.opt("reason").map(str::to_string))
                .map_err(siwa_err)?;
            val(out)
        }
        "agent_home.handoff_rehearse" => {
            let p = ffi_params!(params;
                principal: cloak_core::Principal, policy: cloak_core::PolicySnapshot,
                project_id: Uuid, title: String, content: String,
            );
            let out = packs()?
                .rehearse_handoff(&p.principal, &p.policy, p.project_id, &p.title, &p.content, now)
                .map_err(err)?;
            val(out)
        }
        "agent_home.handoff_commit" => {
            let p = ffi_params!(params;
                proposal_id: Uuid, expected_proposal_hash: String,
                approver: cloak_core::Principal, proposer: cloak_core::Principal,
                live_policy: cloak_core::PolicySnapshot, title: String, content: String,
            );
            let out = packs()?
                .commit_handoff_from_approved_proposal(
                    p.proposal_id, &p.expected_proposal_hash, &p.approver, &p.proposer,
                    &p.live_policy, &p.title, &p.content, now,
                )
                .map_err(err)?;
            val(out)
        }
        "agent_home.handoff_recover" => {
            let p = ffi_params!(params;
                proposal_id: Uuid, approver: cloak_core::Principal, live_policy: cloak_core::PolicySnapshot,
            );
            let out = packs()?
                .recover_handoff_commit_authorized(p.proposal_id, &p.approver, &p.live_policy, now)
                .map_err(err)?;
            val(out)
        }
        "agent_home.handoff_read_verified" => {
            let out = packs()?
                .read_verified_handoff(jp.req_uuid("projectId")?, jp.req_uuid("artifactId")?)
                .map_err(err)?;
            val(out)
        }
        "agent_home.job_list" => val(jobs()?.list().map_err(err)?),
        "agent_home.job_reconcile_startup" => {
            let sid = jp.opt_trimmed("sessionId").unwrap_or(cloak_core::current_runtime_session_id());
            val(jobs()?.reconcile_abandoned_jobs(sid, now).map_err(err)?)
        }
        "agent_home.job_upsert" => {
            let job: cloak_core::DurableJob = parse_params(jp.field("job")?)?;
            val(jobs()?.upsert(job).map_err(err)?)
        }
        "agent_home.job_request_stop" => val(jobs()?.request_stop(jp.req_uuid("jobId")?, now).map_err(err)?),
        "agent_home.job_confirm_stop" => val(jobs()?.confirm_stop(jp.req_uuid("jobId")?, now).map_err(err)?),
        "agent_home.job_mark_stop_unconfirmed" => {
            let out = jobs()?
                .mark_stop_unconfirmed(jp.req_uuid("jobId")?, jp.req_raw("reason")?.to_string(), now)
                .map_err(err)?;
            val(out)
        }
        "agent_home.local_ai_descriptors" => val(cloak_core::local_ai_operation_descriptors()),
        "agent_home.mcp_tools" => Ok(json!({ "tools": cloak_core::agent_home_mcp_tool_definitions() })),
        "agent_home.mcp_call" => {
            let p = ffi_params!(params;
                data_dir: Option<PathBuf>, name: String,
                #[serde(default)] arguments: Value, #[serde(flatten)] ctx: cloak_core::AgentHomeMcpContext,
            );
            cloak_core::dispatch_agent_home_mcp_tool(&resolve_dir(p.data_dir), &p.name, &p.arguments, &p.ctx)
                .map_err(err)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported agent_home op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_starfish(op: &str, params: Value) -> FfiResult {
    use cloak_core::{starfish, starfish_journal, starfish_live};
    let live_err = |e: starfish_live::StarfishLiveError| FfiError::new(e.code, e.message);
    let j_err = |e: starfish_journal::StarfishJournalError| FfiError::new(e.code, e.message);
    let jp = JsonParams(&params);
    let data_dir = || resolve_dir(jp.opt("dataDir").map(PathBuf::from));
    match op {
        "starfish.registry" => val(starfish::registry_snapshot()),
        "starfish.verify_archive" => {
            val(starfish::verify_archive(&ffi_params!(params; raw_json: String).raw_json).map_err(FfiError::invalid)?)
        }
        "starfish.review_checklist" => {
            let (title, content) =
                starfish::review_checklist(&ffi_params!(params; path: String).path).map_err(FfiError::invalid)?;
            Ok(json!({ "title": title, "content": content }))
        }
        "starfish.live_status" | "starfish.pq_coverage" => {
            let p = ffi_params!(
                params;
                security_profile: SecurityProfile,
                offline_session_enforced: bool,
                tor_socks_proxy: Option<String>,
                request_id: Option<String>,
                #[serde(default)] account: Option<String>,
                #[serde(default)] data_dir: Option<PathBuf>,
            );
            let (profile, offline) = effective_science_policy(p.security_profile, p.offline_session_enforced);
            if op == "starfish.live_status" {
                let dir = resolve_dir(p.data_dir);
                async_val(
                    async move {
                        let snap = starfish_live::fetch_starfish_live_status(
                            profile, offline, p.tor_socks_proxy.as_deref(), p.request_id.as_deref(),
                        )
                        .await?;
                        let _ = starfish_journal::record_live_snapshot(&dir, snap.clone(), Utc::now());
                        Ok(snap)
                    },
                    live_err,
                )
            } else {
                let account = p.account.ok_or_else(|| FfiError::invalid("invalid params: missing field `account`"))?;
                async_val(
                    starfish_live::fetch_pq_coverage(
                        profile, offline, p.tor_socks_proxy.as_deref(), &account, p.request_id.as_deref(),
                    ),
                    live_err,
                )
            }
        }
        "starfish.mine_vanity_batch" => {
            let req: starfish_live::VanityMineRequest = parse_params(params)?;
            val(starfish_live::mine_vanity_batch(&req).map_err(FfiError::invalid)?)
        }
        "starfish.cancel" => {
            starfish_live::cancel_live_request(&ffi_params!(params; request_id: String).request_id);
            Ok(json!({ "canceled": true }))
        }
        op if op.starts_with("starfish.journal_") => {
            let prof = params
                .get("securityProfile")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(SecurityProfile::LocalOnly);
            let (profile, offline) = effective_science_policy(prof, jp.bool("offlineSessionEnforced", false));
            starfish_journal::dispatch_journal_action(
                &data_dir(),
                op.trim_start_matches("starfish."),
                &params,
                profile,
                offline,
                Utc::now(),
            )
            .map_err(j_err)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported starfish op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_seal(op: &str, params: Value) -> FfiResult {
    use cloak_core::seal;
    let map_err = |e: seal::SealError| FfiError::new(e.code, e.message);
    let jp = JsonParams(&params);
    match op {
        "seal.registry" => {
            let ram = default_host_ram_bytes(jp.u64("hostRamBytes"));
            val(seal::registry_snapshot_with_reserved(ram, jp.u64("activeGovernorBytes").unwrap_or(0)))
        }
        "seal.validate_address" => val(seal::validate_seal_address(jp.req_raw("address")?).map_err(map_err)?),
        "seal.validate_config" => {
            val(seal::validate_deployment_config(jp.req_raw("rawJson")?, jp.opt("relayerPinsJson")).map_err(map_err)?)
        }
        "seal.plan_command" => {
            let p = ffi_params!(params;
                action: seal::SealAction, security_profile: SecurityProfile, offline_session_enforced: bool,
                tor_socks_proxy: Option<String>, rpc_url: String, config_path: String, db_path: String,
                key_file: String, work_dir: String,
                #[serde(default)] touch_id_confirmed: bool, #[serde(default)] host_ram_bytes: Option<u64>,
            );
            let (profile, offline) = effective_science_policy(p.security_profile, p.offline_session_enforced);
            val(seal::build_cli_invocation(
                &p.action, profile, offline, p.tor_socks_proxy.as_deref(), &p.rpc_url, &p.config_path,
                &p.db_path, &p.key_file, &p.work_dir, p.touch_id_confirmed, default_host_ram_bytes(p.host_ram_bytes),
            ).map_err(map_err)?)
        }
        "seal.parse_envelope" => {
            let raw = jp.req_raw("rawStdout")?;
            if jp.bool("asBalances", false) { val(seal::parse_balance_envelope(raw).map_err(map_err)?) }
            else { seal::parse_cli_envelope(raw).map_err(map_err) }
        }
        "seal.write_backup" => {
            let bytes = b64_decode(jp.req_raw("payloadBase64")?)?;
            val(seal::write_encrypted_backup_atomic(jp.req_raw("destPath")?, &bytes).map_err(map_err)?)
        }
        "seal.verify_binary" => {
            let out = cloak_core::seal_exec::verify_pinned_binary(
                jp.req_raw("binaryPath")?, jp.req_raw("expectedSha256")?,
            ).map_err(map_err)?;
            val(out)
        }
        "seal.verify_backup" => val(cloak_core::seal_exec::verify_backup_file(jp.req_raw("backupPath")?).map_err(map_err)?),
        "seal.execute" => {
            let mut req: cloak_core::seal_exec::SealExecuteRequest = parse_params(params)?;
            let (profile, offline) = effective_science_policy(req.security_profile, req.offline_session_enforced);
            req.security_profile = profile;
            req.offline_session_enforced = offline;
            req.host_ram_bytes = Some(default_host_ram_bytes(req.host_ram_bytes));
            async_val(cloak_core::seal_exec::execute_confined(req), map_err)
        }
        "seal.cancel" => Ok(json!({ "cancelled": cloak_core::seal_exec::cancel_active_executions(jp.bool("networkOnly", false)) })),
        _ => Err(FfiError::new("unknown_op", format!("unsupported seal op: {op}"))),
    }
}

fn imd_err(e: cloak_core::imd::client::ImdClientError) -> FfiError {
    match &e {
        cloak_core::imd::client::ImdClientError::RateLimited { retry_after_rfc3339, .. } => {
            FfiError::new(format!("imd_rate_limited:{retry_after_rfc3339}"), e.to_string())
        }
        cloak_core::imd::client::ImdClientError::UnsupportedProtocol(v) => {
            FfiError::new(format!("imd_unsupported_protocol:{v}"), e.to_string())
        }
        _ => FfiError::new(e.code(), e.to_string()),
    }
}

fn imd_wallet_err(e: cloak_core::imd::wallet::ImdWalletError) -> FfiError {
    use cloak_core::imd::journal::ImdJournalError;
    use cloak_core::imd::wallet::ImdWalletError;
    let code = match &e {
        ImdWalletError::Blocked(_) => "imd_blocked",
        ImdWalletError::WalletAlreadyExists => "imd_wallet_exists",
        ImdWalletError::WalletNotConfigured => "imd_wallet_missing",
        ImdWalletError::Journal(ImdJournalError::Permit2ChangeBlockedWhileUncertain) => {
            "imd_permit2_locked"
        }
        ImdWalletError::Journal(ImdJournalError::MainnetOptInRequired) => "imd_mainnet_opt_in",
        _ => "imd_wallet_error",
    };
    FfiError::new(code, e.to_string())
}

fn imd_paid_err(e: cloak_core::imd::paid_flow::ImdPaidFlowError) -> FfiError {
    use cloak_core::imd::journal::ImdJournalError;
    use cloak_core::imd::paid_flow::ImdPaidFlowError;
    match &e {
        ImdPaidFlowError::RateLimited { retry_after_rfc3339, .. } => {
            FfiError::new(format!("imd_rate_limited:{retry_after_rfc3339}"), e.to_string())
        }
        ImdPaidFlowError::Blocked(_) => FfiError::new("imd_blocked", e.to_string()),
        ImdPaidFlowError::PolicyChanged => FfiError::new("imd_policy_changed", e.to_string()),
        ImdPaidFlowError::DisclosureBlocked { .. } => {
            FfiError::new("disclosure_blocked", e.to_string())
        }
        ImdPaidFlowError::QuoteExpired => FfiError::new("imd_quote_expired", e.to_string()),
        ImdPaidFlowError::ChallengeMismatch(_) => {
            FfiError::new("imd_challenge_mismatch", e.to_string())
        }
        ImdPaidFlowError::Journal(ImdJournalError::Permit2ChangeBlockedWhileUncertain) => {
            FfiError::new("imd_permit2_locked", e.to_string())
        }
        ImdPaidFlowError::Journal(ImdJournalError::MainnetOptInRequired) => {
            FfiError::new("imd_mainnet_opt_in", e.to_string())
        }
        _ => FfiError::new("imd_paid_error", e.to_string()),
    }
}

fn imd_live_policy(
    base: &ImdPolicyParams,
    policy: &cloak_core::imd::ImdPolicyInput,
) -> impl Fn() -> cloak_core::imd::client::ImdNetworkPolicy + Send + Sync + use<> {
    let tor_ready = policy.to_network_policy().tor_ready;
    let req_prof = base.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let (req_off, via_tor) = (base.offline_session_enforced, base.via_tor);
    move || {
        let (lp, lo) = effective_regents_policy(req_prof, req_off);
        cloak_core::imd::client::ImdNetworkPolicy {
            profile: lp,
            offline: lo,
            via_tor,
            tor_ready,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImdPolicyParams {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    security_profile: Option<SecurityProfile>,
    #[serde(default)]
    offline_session_enforced: bool,
    #[serde(default = "default_true")]
    via_tor: bool,
    #[serde(default)]
    tor_socks_proxy: Option<String>,
}

impl ImdPolicyParams {
    fn resolve(&self) -> (PathBuf, cloak_core::imd::ImdPolicyInput) {
        let (profile, offline) = effective_regents_policy(
            self.security_profile.unwrap_or(SecurityProfile::LocalOnly),
            self.offline_session_enforced,
        );
        let dir = resolve_dir(self.data_dir.clone());
        let policy = cloak_core::imd::ImdPolicyInput {
            security_profile: profile,
            offline_session_enforced: offline,
            via_tor: self.via_tor,
            tor_socks_proxy: self.tor_socks_proxy.clone(),
        };
        (dir, policy)
    }

    fn resolve_paid(
        &self,
    ) -> (
        PathBuf,
        cloak_core::imd::ImdPolicyInput,
        cloak_core::imd::client::ImdNetworkPolicy,
        impl Fn() -> cloak_core::imd::client::ImdNetworkPolicy + Send + Sync + use<>,
        cloak_core::storage::SecretStore,
    ) {
        let (dir, policy) = self.resolve();
        let net = policy.to_network_policy();
        let live = imd_live_policy(self, &policy);
        let store = cloak_core::storage::SecretStore::new(&dir);
        (dir, policy, net, live, store)
    }
}

fn imd_resolve_payer(
    dir: &Path,
    store: &cloak_core::storage::SecretStore,
    override_addr: Option<String>,
) -> FfiResult<String> {
    if let Some(addr) = override_addr.filter(|s| !s.trim().is_empty()) {
        return Ok(addr);
    }
    cloak_core::imd::wallet::ImdWalletCustody::wallet_status(dir, store)
        .map_err(imd_wallet_err)?
        .address
        .ok_or_else(|| FfiError::new("imd_wallet_missing", "Create a dedicated IMD wallet first."))
}

fn imd_load_signing_key(
    dir: &Path,
    store: &cloak_core::storage::SecretStore,
) -> FfiResult<(String, cloak_core::credentials::WalletSigningKey)> {
    cloak_core::imd::wallet::ImdWalletCustody::load_signing_key(dir, store)
        .map_err(imd_wallet_err)?
        .ok_or_else(|| FfiError::new("imd_wallet_missing", "Create a dedicated IMD wallet first."))
}

fn imd_paid_http(
    policy: &cloak_core::imd::ImdPolicyInput,
    net: &cloak_core::imd::client::ImdNetworkPolicy,
) -> FfiResult<cloak_core::imd::paid_flow::ReqwestImdPaidTransport> {
    cloak_core::imd::paid_flow::ReqwestImdPaidTransport::new(
        net.via_tor,
        policy.tor_socks_proxy.clone(),
    )
    .map_err(imd_paid_err)
}

fn imd_evm_rpc(
    chain_id: u64,
    rpc_url: Option<&str>,
    policy: &cloak_core::imd::ImdPolicyInput,
    net: &cloak_core::imd::client::ImdNetworkPolicy,
) -> FfiResult<cloak_core::imd::wallet::ReqwestImdEvmRpcTransport> {
    cloak_core::imd::wallet::ReqwestImdEvmRpcTransport::new(
        chain_id,
        rpc_url,
        net.via_tor,
        policy.tor_socks_proxy.clone(),
    )
    .map_err(imd_wallet_err)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImdBriefFields {
    output_kind: String,
    brief: String,
    #[serde(default)]
    public_source_url: Option<String>,
    #[serde(default)]
    requested_goal_steps: Option<u32>,
    #[serde(default)]
    allow_purchased_child_jobs: bool,
}

#[inline(never)]
fn dispatch_imd(op: &str, params: Value) -> FfiResult {
    use cloak_core::imd::{
        ImdController, ImdMcpContext, client::quarantine_deliverable_bytes,
        eip712::{IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN},
        journal::{ImdOperationJournal, ImdTokenCapRule, ImdTokenSpendPolicy, OrderPaymentTrack},
        models::{ImdRoute, parse_imd_lookup},
        paid_flow::{
            ApprovedSubmitContext, ApprovedSubmitParams, CreateImdProposalParams, ImdPaidController,
            ImdPreparedQuote, ImdProposalStore, PreflightCheckParams, QuoteRequestParams,
        },
        wallet::{
            ImdPermit2ApproveParams, ImdWalletCustody, fetch_mainnet_imd_status,
            send_bounded_imd_permit2_approve,
        },
    };
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let store = || cloak_core::storage::SecretStore::new(&dir);
    match op {
        "imd.state" => {
            let (dir, policy) = parse_params::<ImdPolicyParams>(params)?.resolve();
            val(ImdController::load_state(&dir, &policy))
        }
        "imd.inspect" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, route: ImdRoute,
                #[serde(default)] request_id: Option<String>,
            );
            let (dir, policy, _, live, _) = p.base.resolve_paid();
            async_val(ImdController::inspect_or_cached_live(&dir, &p.route, &policy, live, p.request_id.as_deref()), imd_err)
        }
        "imd.cancel" => { ImdController::cancel(jp.req_raw("requestId")?); Ok(json!({ "cancelled": true })) }
        "imd.watch_add" => val(ImdController::add_watch_target(&dir, jp.req_raw("input")?, jp.opt("label")).map_err(FfiError::invalid)?),
        "imd.watch_remove" => {
            let out = ImdController::remove_watch_target(&dir, jp.req_raw("kind")?, jp.req_raw("value")?)
                .map_err(FfiError::invalid)?;
            val(out)
        }
        "imd.parse_lookup" => Ok(json!({ "route": parse_imd_lookup(jp.req_raw("input")?) })),
        "imd.check_draft" => {
            let p = ffi_params!(params;
                output_kind: String, brief: String, #[serde(default)] public_source_url: Option<String>,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            val(ImdController::check_draft_disclosure(
                &p.output_kind, &p.brief, p.public_source_url.as_deref(), &p.private_terms, &p.private_corpus,
            ).map_err(FfiError::invalid)?)
        }
        "imd.quarantine_preview" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, job_id: Uuid, file_name: String,
                bytes_base64: String, #[serde(default)] expected_sha256: Option<String>,
            );
            let bytes = b64_decode(&p.bytes_base64)?;
            let dir = resolve_dir(p.data_dir);
            let out = quarantine_deliverable_bytes(&dir, p.job_id, &p.file_name, &bytes, p.expected_sha256.as_deref())
                .map_err(FfiError::invalid)?;
            val(out)
        }
        "imd.mcp_tools" => Ok(json!({ "tools": cloak_core::imd_mcp_tool_definitions() })),
        "imd.mcp_call" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, name: String, #[serde(default)] arguments: Value,
                #[serde(default)] is_remote: bool, #[serde(default)] private_terms: Vec<String>,
                #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            let (dir, policy) = p.base.resolve();
            let eff_sp = Some(if policy.offline_session_enforced { SecurityProfile::LocalOnly } else { policy.security_profile });
            cloak_core::validate_remote_domain_mcp_call(&p.name, p.is_remote, eff_sp, policy.offline_session_enforced).map_err(mcp_err)?;
            let ctx = ImdMcpContext {
                data_dir: &dir, security_profile: policy.security_profile, offline: policy.offline_session_enforced,
                via_tor: policy.via_tor, tor_proxy: policy.tor_socks_proxy.as_deref(),
                private_terms: &p.private_terms, private_corpus: &p.private_corpus,
            };
            ffi_runtime().block_on(cloak_core::dispatch_imd_mcp_tool(&p.name, &p.arguments, &ctx)).map_err(mcp_err)
        }
        "imd.wallet_status" => val(ImdWalletCustody::wallet_status(&dir, &store()).map_err(imd_wallet_err)?),
        "imd.wallet_create" => val(ImdWalletCustody::create_dedicated_wallet(&dir, &store()).map_err(imd_wallet_err)?),
        "imd.wallet_import" => val(ImdWalletCustody::import_dedicated_wallet(
            &dir, &store(), jp.req_raw("privateKeyHex")?, jp.bool("overwriteExisting", false),
        ).map_err(imd_wallet_err)?),
        "imd.export_wallet_entry" => val(ImdWalletCustody::export_wallet_entry_in(&dir).map_err(imd_wallet_err)?),
        "imd.onchain_status" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams,
                #[serde(default)] payer_address: Option<String>, #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let payer = imd_resolve_payer(&dir, &store, p.payer_address)?;
            let rpc = imd_evm_rpc(IMD_MAINNET_CHAIN_ID, p.rpc_url.as_deref(), &policy, &net)?;
            async_val(fetch_mainnet_imd_status(&rpc, &payer, &net, live), imd_wallet_err)
        }
        "imd.permit2_approve" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, amount_atomic: String, #[serde(default)] mainnet_opt_in: bool,
                #[serde(default)] chain_id: Option<u64>, #[serde(default)] token_address: Option<String>,
                #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let (payer, key) = imd_load_signing_key(&dir, &store)?;
            let chain_id = p.chain_id.unwrap_or(IMD_MAINNET_CHAIN_ID);
            let token_address = p.token_address.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| IMD_MAINNET_TOKEN.to_string());
            let rpc = imd_evm_rpc(chain_id, p.rpc_url.as_deref(), &policy, &net)?;
            let req = ImdPermit2ApproveParams {
                chain_id, token_address, expected_payer: payer,
                amount_atomic: p.amount_atomic, mainnet_opt_in: p.mainnet_opt_in,
            };
            async_val(send_bounded_imd_permit2_approve(&dir, &rpc, &key, &req, &net, live), imd_wallet_err)
        }
        "imd.policy_set" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, allowed_recipients: Vec<String>,
                per_request_cap_atomic: String, cumulative_cap_atomic: String,
                #[serde(default = "default_true")] mainnet_opt_in_required: bool,
            );
            let mut pol = ImdTokenSpendPolicy {
                allowed_chains: vec![IMD_MAINNET_CHAIN_ID], allowed_recipients: Vec::new(),
                mainnet_opt_in_required: p.mainnet_opt_in_required, rules: std::collections::BTreeMap::new(),
            };
            for r in &p.allowed_recipients {
                let t = r.trim();
                if !t.is_empty() {
                    let bytes = cloak_core::imd::eip712::parse_nonzero_address(t).map_err(|e| FfiError::invalid(e.to_string()))?;
                    pol.allowed_recipients.push(cloak_core::credentials::to_eip55_checksum(&bytes));
                }
            }
            if pol.allowed_recipients.is_empty() {
                return Err(FfiError::invalid(
                    "Enter at least one allowed payTo 0x recipient address.",
                ));
            }
            let rule = ImdTokenCapRule::new(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, &p.per_request_cap_atomic, &p.cumulative_cap_atomic)
                .map_err(|e| FfiError::invalid(e.to_string()))?;
            pol.rules.insert(ImdTokenCapRule::key(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN), rule);
            val(ImdOperationJournal::set_policy(&resolve_dir(p.data_dir), pol).map_err(|e| FfiError::invalid(e.to_string()))?.policy)
        }
        "imd.journal_state" => {
            let st = ImdOperationJournal::load_state(&dir).map_err(|e| FfiError::invalid(e.to_string()))?;
            let orders: Vec<_> = st.entries.iter().map(ImdPaidController::sanitized_order_summary).collect();
            let has_uncertain = st.entries.iter().any(|e| {
                matches!(e.payment_track, OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. })
            });
            let proposals = ImdProposalStore::load_all(&dir).map_err(imd_paid_err)?;
            Ok(json!({ "policy": st.policy, "orders": orders, "proposals": proposals, "hasUncertain": has_uncertain }))
        }
        "imd.proposals_list" => val(ImdProposalStore::load_all(&dir).map_err(imd_paid_err)?),
        "imd.proposal_create" => {
            let p = ffi_params!(params;
                #[serde(default)] data_dir: Option<PathBuf>, #[serde(flatten)] b: ImdBriefFields,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            val(ImdProposalStore::create_proposal(&resolve_dir(p.data_dir), &CreateImdProposalParams {
                output_kind: &p.b.output_kind, brief: &p.b.brief, public_source_url: p.b.public_source_url.as_deref(),
                requested_goal_steps: p.b.requested_goal_steps, allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                private_terms: &p.private_terms, private_corpus: &p.private_corpus,
            }).map_err(imd_paid_err)?)
        }
        "imd.proposal_dismiss" => {
            let out = ImdProposalStore::dismiss(&dir, jp.req_raw("proposalId")?, jp.opt("reason").unwrap_or(""))
                .map_err(imd_paid_err)?;
            val(out)
        }
        "imd.preflight" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, #[serde(flatten)] b: ImdBriefFields, draft_check_token: String,
                #[serde(default)] private_terms: Vec<String>, #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            let (_, policy, net, live, _) = p.base.resolve_paid();
            let http = imd_paid_http(&policy, &net)?;
            let req = PreflightCheckParams {
                output_kind: &p.b.output_kind, brief: &p.b.brief, public_source_url: p.b.public_source_url.as_deref(),
                draft_check_token: &p.draft_check_token, requested_goal_steps: p.b.requested_goal_steps,
                allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                private_terms: &p.private_terms, private_corpus: &p.private_corpus,
            };
            async_val(ImdPaidController::check_request_preflight(&http, &req, &net, live, Utc::now()), imd_paid_err)
        }
        "imd.quote" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, #[serde(flatten)] b: ImdBriefFields,
                normalized_input_hash: String, #[serde(default)] mainnet_opt_in: bool,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let payer = imd_resolve_payer(&dir, &store, None)?;
            let http = imd_paid_http(&policy, &net)?;
            let req = QuoteRequestParams {
                output_kind: &p.b.output_kind, brief: &p.b.brief, public_source_url: p.b.public_source_url.as_deref(),
                normalized_input_hash: &p.normalized_input_hash, payer_address: &payer,
                requested_goal_steps: p.b.requested_goal_steps, allow_purchased_child_jobs: p.b.allow_purchased_child_jobs,
                mainnet_opt_in: p.mainnet_opt_in,
            };
            async_val(ImdPaidController::request_quote(&dir, &store, &http, &req, &net, live, Utc::now()), imd_paid_err)
        }
        "imd.submit_approved" => {
            let p = ffi_params!(params;
                #[serde(flatten)] base: ImdPolicyParams, prepared: ImdPreparedQuote, expected_reviewed_payload_hash: String,
                #[serde(default)] mainnet_opt_in: bool, #[serde(default)] proposal_id: Option<String>,
                #[serde(default)] rpc_url: Option<String>,
            );
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
            if p.prepared.review.expires_at < cloak_core::imd::models::MIN_VALID_UNIX_SECS as u64
                || p.prepared.review.expires_at <= now_secs
            {
                return Err(imd_paid_err(
                    cloak_core::imd::paid_flow::ImdPaidFlowError::QuoteExpired,
                ));
            }
            let _ = ImdOperationJournal::expire_stale_quoted_entries(&dir, now_secs);
            let (payer, key) = imd_load_signing_key(&dir, &store)?;
            if !payer.eq_ignore_ascii_case(p.prepared.review.payer.trim()) {
                return Err(FfiError::new(
                    "imd_payer_mismatch",
                    "The IMD wallet does not match the reviewed payer.",
                ));
            }
            let http = imd_paid_http(&policy, &net)?;
            let rpc = imd_evm_rpc(p.prepared.review.chain_id, p.rpc_url.as_deref(), &policy, &net)?;
            let ctx = ApprovedSubmitContext {
                data_dir: &dir, secret_store: &store, http_transport: &http,
                rpc_transport: &rpc, wallet_key: &key, initial_policy: &net,
            };
            let req = ApprovedSubmitParams {
                prepared: &p.prepared, expected_reviewed_payload_hash: &p.expected_reviewed_payload_hash,
                mainnet_opt_in: p.mainnet_opt_in, proposal_id: p.proposal_id.as_deref(), now: Utc::now(),
            };
            let entry = ffi_runtime().block_on(ImdPaidController::submit_approved_quote(&ctx, &req, live))
                .map_err(imd_paid_err)?;
            val(ImdPaidController::sanitized_order_summary(&entry))
        }
        "imd.reconcile_order" => {
            let p = ffi_params!(params; #[serde(flatten)] base: ImdPolicyParams, operation_id: String);
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let http = imd_paid_http(&policy, &net)?;
            let entry = ffi_runtime().block_on(ImdPaidController::reconcile_operation_remote(
                &dir, &store, &http, &p.operation_id, &net, live, Utc::now(),
            )).map_err(imd_paid_err)?;
            val(ImdPaidController::sanitized_order_summary(&entry))
        }
        "imd.recover_paid_by" => {
            let p = ffi_params!(params; #[serde(flatten)] base: ImdPolicyParams, #[serde(default)] payer_address: Option<String>);
            let (dir, policy, net, live, store) = p.base.resolve_paid();
            let payer = imd_resolve_payer(&dir, &store, p.payer_address)?;
            let http = imd_paid_http(&policy, &net)?;
            let merged = ffi_runtime()
                .block_on(ImdPaidController::recover_orders_by_payer_remote(&dir, &http, &payer, &net, live, Utc::now()))
                .map_err(imd_paid_err)?;
            Ok(json!({ "merged": merged }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported imd op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_app_platform(op: &str, params: Value) -> FfiResult {
    match op {
        "app_platform.evaluate_egress" => {
            let p = ffi_params!(params;
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] prefer_tor: bool,
                #[serde(default)] has_tor_socket: bool,
                tor_socks_proxy: Option<String>,
                transport: cloak_core::EgressTransport
            );
            let (profile, offline) = effective_science_policy(p.security_profile, p.offline_session_enforced);
            if p.tor_socks_proxy.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                val(cloak_core::evaluate_egress_policy_with_proxy(profile, offline, p.prefer_tor, p.tor_socks_proxy.as_deref(), p.transport))
            } else {
                val(cloak_core::evaluate_egress_policy(profile, offline, p.prefer_tor, p.has_tor_socket, p.transport))
            }
        }
        "app_platform.guard_text" => {
            let p = ffi_params!(params;
                text: String,
                max_bytes: Option<usize>,
                #[serde(default)] private_terms: Vec<String>,
                #[serde(default)] private_corpus: Vec<[String; 2]>
            );
            let corpus: Vec<(String, String)> = p.private_corpus.into_iter().map(|[l, d]| (l, d)).collect();
            val(cloak_core::guard_untrusted_text(
                &p.text,
                p.max_bytes.unwrap_or(cloak_core::DEFAULT_GUARD_MAX_BYTES),
                &p.private_terms,
                &corpus,
            ))
        }
        "app_platform.domain_catalog" => Ok(cloak_core::domain_catalog_json()),
        "app_platform.mcp_tools" => Ok(json!({ "tools": cloak_core::all_domain_mcp_tool_definitions() })),
        "app_platform.mcp_call" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] common: McpCommonParams,
                home_dir: Option<PathBuf>,
                require_tor: Option<bool>,
            );
            let dir = resolve_dir(p.common.data_dir);
            let home = p.home_dir.or_else(cloak_core::user_home_dir).unwrap_or_else(|| dir.clone());
            let (eff_sp, eff_off) = effective_science_policy_opt(
                p.common.security_profile,
                p.common.offline_session_enforced.unwrap_or(false),
            );
            cloak_core::validate_remote_domain_mcp_call(&p.common.name, p.common.is_remote, eff_sp, eff_off)
                .map_err(mcp_err)?;
            let corpus = parse_corpus_pairs(p.common.private_corpus);
            if p.common.name.starts_with("cloak_tm_") {
                let runtime_sync = if eff_off {
                    Some((SecurityProfile::LocalOnly, None, None))
                } else {
                    eff_sp.map(|sp| (sp, p.common.tor_socks_port, p.common.tor_socks_unix_path))
                };
                let ctx = cloak_core::TaskmarketMcpContext {
                    caller_label: p.common.caller_label,
                    is_remote: p.common.is_remote,
                    runtime_sync,
                    private_corpus: corpus,
                };
                return ffi_runtime()
                    .block_on(cloak_core::dispatch_taskmarket_mcp_tool_with_context(
                        &dir, &p.common.name, &p.common.arguments, &ctx,
                    ))
                    .map_err(mcp_err);
            }
            let ctx = cloak_core::DomainMcpCallContext {
                caller_label: p.common.caller_label,
                is_remote: p.common.is_remote,
                security_profile: eff_sp,
                offline_session_enforced: eff_off,
                require_tor: p.require_tor,
                tor_socks_port: p.common.tor_socks_port,
                tor_socks_unix_path: p.common.tor_socks_unix_path,
                private_terms: p.common.private_terms,
                private_corpus: corpus,
            };
            if p.common.name.starts_with("cloak_swarm_") {
                return cloak_model_share::mcp::dispatch_swarm_mcp_tool(
                    &dir, &home, &p.common.name, &p.common.arguments, &ctx,
                )
                .map_err(mcp_err);
            }
            cloak_core::dispatch_domain_mcp_tool_sync(&dir, &home, &p.common.name, &p.common.arguments, &ctx)
                .map_err(mcp_err)
        }
        "app_platform.pending_proposals" => {
            let p = ffi_params!(default params;
                data_dir: Option<PathBuf>,
                security_profile: Option<SecurityProfile>,
                #[serde(default)] offline_session_enforced: bool,
                policy_epoch: Option<u64>
            );
            let dir = resolve_dir(p.data_dir);
            let policy_state = active_model_policy().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (profile, offline) = effective_science_policy(
                p.security_profile.unwrap_or(policy_state.security_profile),
                p.offline_session_enforced,
            );
            let epoch = p.policy_epoch.unwrap_or_else(|| policy_state.policy_epoch.max(persisted_policy_epoch(&dir)));
            val(cloak_core::collect_pending_proposals(&dir, profile, offline, epoch))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported app_platform op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_arkhai(op: &str, params: Value) -> FfiResult {
    if op == "arkhai.mcp_call" {
        let p: McpCommonParams = parse_params(params)?;
        let (eff_sp, eff_off) = effective_science_policy_opt(
            p.security_profile,
            p.offline_session_enforced.unwrap_or(false),
        );
        let ctx = cloak_core::ArkhaiMcpContext {
            caller_label: p.caller_label,
            is_remote: p.is_remote,
            security_profile: eff_sp,
            offline_session_enforced: Some(eff_off),
            has_tor_socket: p.tor_socks_port.is_some()
                || p.tor_socks_unix_path.as_deref().is_some_and(|s| !s.trim().is_empty()),
            private_terms: p.private_terms,
            private_corpus: parse_corpus_pairs(p.private_corpus),
        };
        return cloak_core::dispatch_arkhai_mcp_tool_with_context(&resolve_dir(p.data_dir), &p.name, &p.arguments, &ctx)
            .map_err(mcp_err);
    }
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let (profile, offline) = effective_science_policy(
        jp.security_profile("securityProfile"),
        jp.bool("offlineSessionEnforced", false),
    );
    let has_tor = params.get("hasTorSocket").and_then(Value::as_bool).unwrap_or_else(|| {
        jp.opt("torSocksUnixPath").is_some_and(|s| !s.trim().is_empty()) || jp.u64("torSocksPort").is_some()
    });
    ffi_runtime()
        .block_on(cloak_core::dispatch_arkhai_action_async(&dir, op, params, profile, offline, has_tor, Utc::now()))
        .map_err(|e| FfiError::new(e.code(), e.to_string()))
}

#[inline(never)]
fn dispatch_pearl(op: &str, params: Value) -> FfiResult {
    let pearl_err = |e: cloak_core::PearlError| FfiError::new(e.code(), e.to_string());
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let now = Utc::now();
    match op {
        "pearl.load_state" => val(cloak_core::load_pearl_state(&dir)),
        "pearl.spend_summary" => val(cloak_core::pearl_active_spend_summary(&dir, now)),
        "pearl.reset_session_spend" => val(cloak_core::pearl_reset_session_spend(&dir, now)),
        "pearl.preview_egress" => {
            let st = cloak_core::load_pearl_state(&dir);
            let private_terms = params.get("privateTerms").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let policy = cloak_core::PrivacyShieldPolicy {
                block_secrets: jp.bool("blockSecrets", true),
                mask_entities: jp.bool("maskEntities", true),
                private_terms,
                ..cloak_core::PrivacyShieldPolicy::default()
            };
            val(cloak_core::preview_pearl_egress(
                &st, jp.opt("modelId").or_else(|| jp.opt("model")),
                jp.opt("systemPrompt").unwrap_or(""),
                jp.opt("userPrompt").or_else(|| jp.opt("prompt")).unwrap_or(""), &policy,
            ))
        }
        "pearl.save_profile" => {
            let mut profile: cloak_core::PearlConnectionProfile =
                parse_params(params.get("profile").cloned().unwrap_or(params))?;
            profile.max_concurrency = profile.effective_concurrency();
            if profile.residency == cloak_core::PearlResidency::EnterpriseCustom {
                let _ = profile.resolved_base_url().map_err(pearl_err)?;
            }
            let st = cloak_core::mutate_pearl_state(&dir, |st| {
                if st.profile.residency != profile.residency
                    || st.profile.custom_base_url != profile.custom_base_url
                {
                    st.cached_catalog = None;
                }
                st.profile = profile;
                Ok(st.clone())
            })
            .map_err(pearl_err)?;
            val(st)
        }
        "pearl.parse_models" => {
            let p = ffi_params!(params;
                body_base64: String, residency: cloak_core::PearlResidency, endpoint_origin: String,
                #[serde(default)] key_fingerprint: String,
                #[serde(default)] expected_custom_base_url: Option<String>,
                #[serde(default)] current_key_fingerprint: Option<String>,
            );
            let raw = b64_decode(&p.body_base64)?;
            let snap = cloak_core::parse_models_response(
                &raw, p.residency, p.endpoint_origin, p.key_fingerprint.clone(), now,
            )
            .map_err(pearl_err)?;
            let committed = cloak_core::commit_pearl_catalog_if_matching(
                &dir, p.residency, p.expected_custom_base_url.as_deref(),
                &p.key_fingerprint, p.current_key_fingerprint.as_deref(), snap.clone(),
            )
            .map_err(pearl_err)?;
            if committed.stale {
                let reason = committed.reason.unwrap_or_else(|| "Discarded stale Pearl catalog refresh.".into());
                return Err(FfiError::new("pearl_stale_catalog", reason));
            }
            val(snap)
        }
        "pearl.validate_json" => {
            let schema = params.get("schema").ok_or_else(|| FfiError::invalid("missing schema"))?;
            let cand = match params.get("candidate").ok_or_else(|| FfiError::invalid("missing candidate"))? {
                Value::String(s) => serde_json::from_str::<Value>(s)
                    .map_err(|e| FfiError::new("pearl_schema_invalid", e.to_string()))?,
                other => other.clone(),
            };
            val(cloak_core::validate_json_against_schema(&cand, schema))
        }
        "pearl.gate_tool_call" => val(cloak_core::canonicalize_and_gate_tool_call(
            jp.req_raw("name")?, jp.opt("arguments").unwrap_or("{}"), params.get("schema"),
        )),
        "pearl.reserve_turn" => {
            val(cloak_core::pearl_reserve_turn(&dir, jp.req_u64("estimatedMicroUsd")?, now).map_err(pearl_err)?)
        }
        "pearl.settle_turn" => {
            let receipt = match params.get("receipt") {
                Some(v) if !v.is_null() => Some(parse_params::<cloak_core::PearlUsageReceipt>(v.clone())?),
                _ => None,
            };
            let out = cloak_core::pearl_settle_turn(
                &dir, jp.req_u64("reservationId")?, receipt, jp.bool("sentToUpstream", false), now,
            )
            .map_err(pearl_err)?;
            val(out)
        }
        "pearl.record_receipt" => {
            let fallback = jp.u64("conservativeFallbackMicroUsd").unwrap_or(0);
            let receipt: cloak_core::PearlUsageReceipt =
                parse_params(params.get("receipt").cloned().unwrap_or(params))?;
            let st = cloak_core::record_pearl_receipt_durable(&dir, receipt, fallback, now).map_err(pearl_err)?;
            Ok(json!({
                "recorded": true, "count": st.recent_receipts.len(),
                "spentTodayMicroUsd": st.settled_today_micro_usd(now), "dailySpend": st.daily_spend,
            }))
        }
        "pearl.clear_catalog" => val(cloak_core::clear_pearl_cached_catalog(&dir).map_err(pearl_err)?),
        "pearl.set_via_tor" => {
            let via_tor = ffi_params!(params; via_tor: bool).via_tor;
            let st = cloak_core::mutate_pearl_state(&dir, |st| {
                st.profile.via_tor = via_tor;
                Ok(st.clone())
            })
            .map_err(pearl_err)?;
            val(st)
        }
        "pearl.clear_receipts" => {
            let (removed, st) = cloak_core::clear_pearl_receipts_preserving_spend(&dir, now).map_err(pearl_err)?;
            Ok(json!({
                "cleared": true, "removedCount": removed,
                "spentTodayMicroUsd": st.settled_today_micro_usd(now), "dailySpend": st.daily_spend,
            }))
        }
        "pearl.mcp_tools" => Ok(json!({ "tools": cloak_core::pearl_mcp_tool_definitions() })),
        "pearl.mcp_dispatch" => {
            let name = jp.req_raw("name")?;
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let profile: SecurityProfile = params
                .get("profile")
                .cloned()
                .map(parse_params)
                .transpose()?
                .unwrap_or(SecurityProfile::LocalOnly);
            let (eff_profile, eff_offline) =
                effective_science_policy(profile, jp.bool("offlineSessionEnforced", false));
            let ctx = cloak_core::PearlMcpDispatchContext {
                data_dir: &dir,
                security_profile: if eff_offline { SecurityProfile::LocalOnly } else { eff_profile },
                has_api_key: jp.bool("hasApiKey", false),
                is_remote_lease: jp.bool("isRemoteLease", false),
                offline_session_enforced: eff_offline,
                tor_running: jp.bool("torRunning", false),
            };
            cloak_core::dispatch_pearl_mcp_tool(&ctx, name, &args).map_err(pearl_err)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported pearl op: {op}"))),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BenchmarkTaskSnapshot {
    task_id: String,
    status: String,
    progress: Option<BenchProgress>,
    envelope: Option<BenchEnvelope>,
    error_code: Option<String>,
    error_message: Option<String>,
}

fn benchmark_tasks() -> &'static Mutex<HashMap<String, Arc<AsyncTaskEntry<BenchmarkTaskSnapshot>>>> {
    static T: OnceLock<Mutex<HashMap<String, Arc<AsyncTaskEntry<BenchmarkTaskSnapshot>>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

fn bench_err(e: BenchError) -> FfiError {
    let msg = match &e {
        BenchError::UnknownPayloadFields(fields) => fields.join(","),
        BenchError::PayloadTooLarge(bytes) => bytes.to_string(),
        _ => e.to_string(),
    };
    FfiError::new(e.code(), msg)
}

#[inline(never)]
fn dispatch_benchmarks(op: &str, params: Value) -> FfiResult {
    let jp = JsonParams(&params);
    let bench_store = || Ok(BenchStore::at_bench_dir(Path::new(jp.req_raw("benchDir")?)));
    match op {
        "benchmarks.constants" => Ok(json!({
            "schema": bench::BENCH_SCHEMA,
            "defaultApiBaseUrl": bench::DEFAULT_BENCH_API_URL,
            "trustBoundariesUrl": bench::BENCH_TRUST_BOUNDARIES_URL,
            "benchmarksHubUrl": bench::BENCH_HUB_URL,
            "speedMemSuite": BenchSuiteKind::SpeedMem.metadata(),
            "toolCallSuite": BenchSuiteKind::ToolCall.metadata(),
            "toolCallCases": bench::TOOL_CALL_CASES,
        })),
        "benchmarks.is_loopback_url" => Ok(json!({ "loopback": bench::is_strict_loopback_bench_url(jp.req_raw("url")?) })),
        "benchmarks.validate_payload" => {
            bench::validate_payload(&parse_params::<BenchPayload>(jp.field("payload")?)?).map_err(bench_err)?;
            Ok(json!({ "valid": true }))
        }
        "benchmarks.validate_strict_json" => {
            bench::validate_strict_json_object(jp.req_raw("canonicalJson")?).map_err(bench_err)?;
            Ok(json!({ "valid": true }))
        }
        "benchmarks.canonical_json" => {
            let payload: BenchPayload = parse_params(jp.field("payload")?)?;
            Ok(json!({ "canonicalJson": bench::canonical_payload_json(&payload).map_err(bench_err)? }))
        }
        "benchmarks.ensure_signing_key" => {
            let pub_b64 = bench::ensure_signing_key_public_b64(Path::new(jp.req_raw("keyPath")?)).map_err(bench_err)?;
            Ok(json!({ "publicKeyB64": pub_b64 }))
        }
        "benchmarks.sign" => {
            let payload: BenchPayload = parse_params(jp.field("payload")?)?;
            val(bench::sign_payload_at_key_path(Path::new(jp.req_raw("keyPath")?), &payload).map_err(bench_err)?)
        }
        "benchmarks.verify" => val(bench::verify_envelope(&parse_params::<BenchEnvelope>(jp.field("envelope")?)?).map_err(bench_err)?),
        "benchmarks.pretty_envelope" => {
            let env: BenchEnvelope = parse_params(jp.field("envelope")?)?;
            Ok(json!({ "json": serde_json::to_string_pretty(&env).map_err(|e| FfiError::failed("serialize", e))? }))
        }
        "benchmarks.pretty_payload" => {
            let payload: BenchPayload = parse_params(jp.field("payload")?)?;
            bench::validate_payload(&payload).map_err(bench_err)?;
            Ok(json!({ "json": serde_json::to_string_pretty(&payload).map_err(|e| FfiError::failed("serialize", e))? }))
        }
        "benchmarks.score_tool_call" => {
            let (case_id, resp) = (jp.req_raw("caseId")?, parse_params::<ToolCallResponse>(jp.field("response")?)?);
            Ok(json!({ "passed": bench::TOOL_CALL_CASES.iter().find(|c| c.id == case_id).is_some_and(|c| bench::score_tool_call_response(c, &resp)) }))
        }
        "benchmarks.store_save" => val(bench_store()?.save(&parse_params::<BenchEnvelope>(jp.field("envelope")?)?).map_err(bench_err)?),
        "benchmarks.store_list" => val(bench_store()?.list().map_err(bench_err)?),
        "benchmarks.store_delete" => {
            bench_store()?.delete(jp.req_raw("payloadSha256")?).map_err(bench_err)?;
            Ok(json!({ "deleted": true }))
        }
        "benchmarks.store_replace" => {
            let new_env: BenchEnvelope = parse_params(jp.field("newEnvelope")?)?;
            val(bench_store()?.replace_envelope(jp.req_raw("oldPayloadSha256")?, &new_env).map_err(bench_err)?)
        }
        "benchmarks.store_record_submission" => {
            let receipt: BenchSubmissionReceipt = parse_params(jp.field("receipt")?)?;
            bench_store()?.record_submission(jp.req_raw("payloadSha256")?, receipt).map_err(bench_err)?;
            Ok(json!({ "recorded": true }))
        }
        "benchmarks.suite_requests" => {
            let suite = BenchSuiteKind::parse(jp.req_raw("suite")?).ok_or_else(|| FfiError::new("schema_mismatch", "unknown suite"))?;
            let url = bench::chat_completions_url(jp.req_raw("endpoint")?).map_err(bench_err)?;
            let bodies: Vec<String> = bench::suite_request_bodies(suite, jp.req_raw("modelId")?)
                .map_err(bench_err)?
                .into_iter()
                .map(|v| v.to_string())
                .collect();
            Ok(json!({ "url": url, "bodies": bodies }))
        }
        "benchmarks.finalize_mock_run" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct RawTurn { #[serde(default)] lines: Vec<String>, #[serde(default)] raw_body_base64: Option<String>, duration_ms: u64 }
            let p = ffi_params!(params; config: BenchRunConfig, turns: Vec<RawTurn>);
            let summaries = p.turns.into_iter().map(|t| {
                let raw = t.raw_body_base64.as_deref().map(b64_decode).transpose()?;
                bench::parse_stream_turn(&t.lines, raw.as_deref(), t.duration_ms, 0.05).map_err(bench_err)
            }).collect::<Result<Vec<_>, _>>()?;
            val(bench::finalize_mock_run(&p.config, &summaries).map_err(bench_err)?)
        }
        "benchmarks.run_start" => {
            let cfg: BenchRunConfig = parse_params(params)?;
            let _ = bench::chat_completions_url(&cfg.endpoint).map_err(bench_err)?;
            let task_id = Uuid::new_v4().to_string();
            let entry = AsyncTaskEntry::new(BenchmarkTaskSnapshot {
                task_id: task_id.clone(), status: "running".into(), progress: None,
                envelope: None, error_code: None, error_message: None,
            });
            benchmark_tasks().lock().unwrap_or_else(|e| e.into_inner()).insert(task_id.clone(), Arc::clone(&entry));
            ffi_runtime().spawn(async move {
                let cancel = Arc::clone(&entry.cancel);
                let progress_entry = Arc::clone(&entry);
                let progress_cb = move |p: BenchProgress| {
                    progress_entry.snapshot.lock().unwrap_or_else(|e| e.into_inner()).progress = Some(p);
                };
                let progress_ref: &(dyn Fn(BenchProgress) + Send + Sync) = &progress_cb;
                let result = bench::run_benchmark_with_progress(&cfg, Some(cancel.as_ref()), Some(progress_ref)).await;
                {
                    let mut snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    match result {
                        Ok(env) => { snap.status = "completed".into(); snap.envelope = Some(env); }
                        Err(err) => {
                            let fe = bench_err(err);
                            snap.status = if fe.code == "cancelled" { "cancelled" } else { "failed" }.into();
                            snap.error_code = Some(fe.code);
                            snap.error_message = Some(fe.message);
                        }
                    }
                }
                finish_async_task(benchmark_tasks(), &entry);
            });
            Ok(json!({ "taskId": task_id }))
        }
        "benchmarks.run_poll" => {
            let task_id = jp.req_raw("taskId")?;
            let mut map = benchmark_tasks().lock().unwrap_or_else(|e| e.into_inner());
            let entry = map.get(task_id).cloned().ok_or_else(|| FfiError::new("invalid_response", "Unknown benchmark task ID."))?;
            let snap = entry.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if snap.status != "running" { map.remove(task_id); }
            val(snap)
        }
        "benchmarks.run_cancel" => Ok(json!({ "cancelled": cancel_async_task(benchmark_tasks(), jp.req_raw("taskId")?) })),
        "benchmarks.prepare_submit" | "benchmarks.submit" => {
            let p = ffi_params!(params;
                envelope: BenchEnvelope, security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] base_url: Option<String>, #[serde(default)] cloak_version: Option<String>,
            );
            let (eff_profile, eff_offline) = effective_science_policy(p.security_profile, p.offline_session_enforced);
            let effective = if eff_offline { SecurityProfile::LocalOnly } else { eff_profile };
            let base = p.base_url.as_deref().unwrap_or(bench::DEFAULT_BENCH_API_URL);
            let ua = format!("Regents-Cloak/{}", p.cloak_version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION")));
            if op == "benchmarks.prepare_submit" {
                bench::check_submission_allowed(effective).map_err(bench_err)?;
                let _ = bench::verify_envelope(&p.envelope).map_err(bench_err)?;
                let url = bench::submission_endpoint_url(base).map_err(bench_err)?;
                let body_utf8 = serde_json::to_string(&p.envelope).map_err(|e| FfiError::failed("serialize", e))?;
                Ok(json!({ "url": url, "bodyUtf8": body_utf8, "userAgent": ua }))
            } else {
                async_val(bench::submit_envelope_with_agent(&p.envelope, effective, base, &ua), bench_err)
            }
        }
        "benchmarks.extract_server_error" => {
            let raw = b64_decode(jp.req_raw("bodyBase64")?)?;
            Ok(json!({ "detail": bench::extract_server_error_message(&raw) }))
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported benchmarks op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_poidh(op: &str, params: Value) -> FfiResult {
    use cloak_core::poidh::{
        PoidhCanonicalId, PoidhError, PoidhExecuteTxRequest, PoidhExpectedSnapshot,
        PoidhFeedFilter, PoidhFeedSort, PoidhMcpContext, PoidhNetwork, PoidhPinProofRequest,
        PoidhPinningProvider, PoidhPrepareTxRequest, PoidhTxAction, clear_poidh_pinning_config,
        create_poidh_wallet, delete_poidh_draft, dismiss_prepared_poidh_op,
        dispatch_poidh_mcp_tool, evaluate_poidh_egress, execute_prepared_poidh_tx,
        export_poidh_wallet_entry, fetch_poidh_account, fetch_poidh_bounties_feed,
        fetch_poidh_bounty_detail, fetch_poidh_claim_media, import_poidh_wallet,
        list_poidh_drafts, list_poidh_ops, pin_scrubbed_proof_for_claim, poidh_pinning_status,
        poidh_v3_contract_registry, poidh_wallet_status, preflight_proof_file_with_review,
        prepare_poidh_tx, query_bounty_claims_on_chain, query_eth_usd_price,
        query_pending_withdrawals, query_poidh_wallet_balance, reconcile_poidh_op,
        save_poidh_draft, save_poidh_pinning_config, shield_step1_transfer_base_eth_tor,
        validate_proof_url, verify_bounty_on_chain,
    };
    let map_err = |e: PoidhError| FfiError::new(e.code(), e.to_string());
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let net_policy = || -> FfiResult<cloak_core::poidh::PoidhRpcPolicy> {
        Ok(parse_params::<PoidhNetParams>(params.clone())?.build_policy())
    };
    match op {
        "poidh.status" => {
            let pol = net_policy()?;
            Ok(json!({
                "readOnly": true, "canSign": false, "canSubmit": false,
                "egress": evaluate_poidh_egress(pol.profile, pol.offline, pol.prefer_tor, pol.tor_socks_proxy.as_deref()),
                "contracts": poidh_v3_contract_registry(),
            }))
        }
        "poidh.wallet_status" => val(poidh_wallet_status(&dir)),
        "poidh.wallet_create" => val(create_poidh_wallet(&dir).map_err(map_err)?),
        "poidh.wallet_import" => val(import_poidh_wallet(&dir, jp.req_raw("privateKeyHex")?).map_err(map_err)?),
        "poidh.wallet_export_entry" => val(export_poidh_wallet_entry(&dir).map_err(map_err)?),
        "poidh.wallet_balance" => {
            let network = PoidhNetwork::parse_slug(jp.req_raw("network")?).map_err(map_err)?;
            let address = jp
                .opt_trimmed("address")
                .map(str::to_string)
                .or_else(|| poidh_wallet_status(&dir).wallet_address)
                .ok_or_else(|| FfiError::new("poidh_wallet", "Create a POIDH Work Wallet first."))?;
            let policy = net_policy()?;
            async_val(query_poidh_wallet_balance(network, &address, &policy), map_err)
        }
        "poidh.prepare_tx" => {
            let p = ffi_params!(params;
                action: PoidhTxAction, #[serde(flatten)] net: PoidhNetParams,
                #[serde(default)] private_terms: Vec<String>,
                #[serde(default)] private_corpus: Vec<[String; 2]>,
            );
            let policy = p.net.build_policy();
            let corpus = parse_corpus_pairs(p.private_corpus);
            let req = PoidhPrepareTxRequest {
                data_dir: &dir, action: p.action, policy: &policy,
                private_terms: &p.private_terms, private_corpus: &corpus,
            };
            async_val(prepare_poidh_tx(&req), map_err)
        }
        "poidh.execute_tx" => {
            let policy = net_policy()?;
            let req = PoidhExecuteTxRequest {
                data_dir: &dir, op_id: jp.req_raw("opId")?,
                reviewed_intent_hash: jp.req_raw("reviewedIntentHash")?,
                human_approved: jp.bool("humanApproved", false), policy: &policy,
            };
            async_val(execute_prepared_poidh_tx(&req), map_err)
        }
        "poidh.list_ops" => val(list_poidh_ops(&dir).map_err(map_err)?),
        "poidh.reconcile_op" => {
            let policy = net_policy()?;
            async_val(reconcile_poidh_op(&dir, jp.req_raw("opId")?, &policy), map_err)
        }
        "poidh.bounty_claims" => {
            let id = PoidhCanonicalId::parse_link(jp.req_raw("url")?).map_err(map_err)?;
            let policy = net_policy()?;
            async_val(query_bounty_claims_on_chain(&id, jp.u64("offset").unwrap_or(0), &policy), map_err)
        }
        "poidh.list_drafts" => val(list_poidh_drafts(&dir).map_err(map_err)?),
        "poidh.save_draft" => {
            let p = ffi_params!(params;
                draft_id: Option<String>, network: PoidhNetwork, is_open: bool,
                name: String, description: String, amount_wei: String,
            );
            let out = save_poidh_draft(
                &dir, p.draft_id.as_deref(), p.network, p.is_open, &p.name, &p.description, &p.amount_wei,
            )
            .map_err(map_err)?;
            val(out)
        }
        "poidh.delete_draft" => val(delete_poidh_draft(&dir, jp.req_raw("draftId")?).map_err(map_err)?),
        "poidh.verify_bounty" => {
            let id = PoidhCanonicalId::parse_link(jp.req_raw("url")?).map_err(map_err)?;
            let expected = PoidhExpectedSnapshot {
                issuer: jp.opt("expectedIssuer").map(str::to_string),
                amount_wei: jp.opt("expectedAmountWei").map(str::to_string),
                stage: jp.opt("expectedStage").map(str::to_string),
            };
            let has_exp = expected.issuer.is_some() || expected.amount_wei.is_some() || expected.stage.is_some();
            let policy = net_policy()?;
            async_val(verify_bounty_on_chain(&id, has_exp.then_some(&expected), &policy), map_err)
        }
        "poidh.pending_withdrawals" => {
            let network = PoidhNetwork::parse_slug(jp.req_raw("network")?).map_err(map_err)?;
            let policy = net_policy()?;
            async_val(query_pending_withdrawals(network, jp.req_raw("address")?, &policy), map_err)
        }
        "poidh.preflight_proof" => {
            let url_report = jp
                .opt_trimmed("proofUrl")
                .map(|u| validate_proof_url(u).map_err(map_err))
                .transpose()?;
            let file_path = jp.opt("filePath").map(PathBuf::from);
            let export_path = jp.opt("exportPath").map(PathBuf::from);
            let reviewed = jp.opt("reviewedSha256");
            if export_path.is_some() && (file_path.is_none() || reviewed.is_none()) {
                return Err(FfiError::invalid("Check the file before saving a proof copy."));
            }
            let terms = jp.str_vec("privateTerms");
            let corpus = jp.private_corpus();
            let file_report = file_path
                .as_deref()
                .map(|fp| {
                    preflight_proof_file_with_review(&dir, fp, &terms, &corpus, export_path.as_deref(), reviewed)
                        .map_err(map_err)
                })
                .transpose()?;
            if url_report.is_none() && file_report.is_none() {
                return Err(FfiError::invalid("Provide filePath and/or proofUrl."));
            }
            Ok(json!({ "urlReport": url_report, "fileReport": file_report, "uploaded": false }))
        }
        "poidh.fetch_feed" => {
            let network = jp
                .opt_trimmed("network")
                .map(|slug| PoidhNetwork::parse_slug(slug).map_err(map_err))
                .transpose()?;
            let sort = match jp.opt("sort").unwrap_or("newest") {
                "highestReward" => PoidhFeedSort::HighestReward,
                "zeroClaimsFirst" => PoidhFeedSort::ZeroClaimsFirst,
                _ => PoidhFeedSort::Newest,
            };
            let filter = PoidhFeedFilter {
                query: jp.opt("query").map(str::to_string), network,
                solo_only: jp.bool("soloOnly", false), open_only: jp.bool("openOnly", false),
                zero_claims_only: jp.bool("zeroClaimsOnly", false), sort,
                limit: jp.u64("limit").map(|n| n as usize), cursor: jp.opt("cursor").map(str::to_string),
                base_url_override: None,
            };
            let policy = net_policy()?;
            async_val(fetch_poidh_bounties_feed(&filter, &policy), map_err)
        }
        "poidh.fetch_detail" => {
            let id = PoidhCanonicalId::parse_link(jp.req_raw("url")?).map_err(map_err)?;
            let policy = net_policy()?;
            let (detail, via_tor) =
                ffi_runtime().block_on(fetch_poidh_bounty_detail(&id, None, &policy)).map_err(map_err)?;
            Ok(json!({ "detail": detail, "verifiedViaTor": via_tor }))
        }
        "poidh.fetch_account" => {
            let policy = net_policy()?;
            let (account, via_tor) =
                ffi_runtime().block_on(fetch_poidh_account(jp.req_raw("address")?, None, &policy)).map_err(map_err)?;
            Ok(json!({ "account": account, "verifiedViaTor": via_tor }))
        }
        "poidh.fetch_media" => {
            let policy = net_policy()?;
            async_val(fetch_poidh_claim_media(jp.req_raw("uri")?, &policy), map_err)
        }
        "poidh.eth_usd_price" => {
            let net_slug = jp
                .opt_trimmed("network")
                .map(|slug| PoidhNetwork::parse_slug(slug).map_err(map_err))
                .transpose()?
                .unwrap_or(PoidhNetwork::Base);
            let policy = net_policy()?;
            async_val(query_eth_usd_price(net_slug, &policy), map_err)
        }
        "poidh.pinning_status" => val(poidh_pinning_status(&dir)),
        "poidh.pinning_save" => {
            let provider: PoidhPinningProvider = parse_params(jp.field("provider")?)?;
            val(save_poidh_pinning_config(&dir, provider, jp.opt("jwt"), jp.opt("kuboUrl")).map_err(map_err)?)
        }
        "poidh.pinning_clear" => val(clear_poidh_pinning_config(&dir).map_err(map_err)?),
        "poidh.pin_proof" => {
            let policy = net_policy()?;
            let file_path = PathBuf::from(jp.req_raw("filePath")?);
            let terms = jp.str_vec("privateTerms");
            let corpus = jp.private_corpus();
            let req = PoidhPinProofRequest {
                data_dir: &dir, file_path: &file_path, reviewed_sha256: jp.req_raw("reviewedSha256")?,
                claim_name: jp.req_raw("claimName")?, claim_description: jp.req_raw("claimDescription")?,
                policy: &policy, private_terms: &terms, private_corpus: &corpus,
            };
            async_val(pin_scrubbed_proof_for_claim(&req), map_err)
        }
        "poidh.dismiss_op" => val(dismiss_prepared_poidh_op(&dir, jp.req_raw("opId")?).map_err(map_err)?),
        "poidh.shield_step1_transfer_tor" => {
            let mut net = parse_params::<PoidhNetParams>(params.clone())?;
            net.prefer_tor = true;
            let policy = net.build_policy();
            async_val(
                shield_step1_transfer_base_eth_tor(&dir, jp.req_raw("to")?, jp.req_raw("amountWei")?, &policy),
                map_err,
            )
        }
        "poidh.mcp_call" => {
            let p = ffi_params!(params;
                #[serde(flatten)] common: McpCommonParams,
                #[serde(default = "default_true", alias = "requireTor")] prefer_tor: bool,
            );
            let (profile, offline) = p.common.resolve_strict_policy()?;
            let (dir, tor_proxy) = (resolve_dir(p.common.data_dir.clone()), p.common.tor_proxy_url());
            let corpus = parse_corpus_pairs(p.common.private_corpus);
            let ctx = PoidhMcpContext {
                data_dir: &dir, is_remote: p.common.is_remote, security_profile: profile, offline,
                prefer_tor: p.prefer_tor, tor_socks_proxy: tor_proxy.as_deref(),
                private_terms: &p.common.private_terms, private_corpus: &corpus,
                app_name: p.common.caller_label.as_deref(), policy_epoch: persisted_policy_epoch(&dir),
            };
            ffi_runtime().block_on(dispatch_poidh_mcp_tool(&p.common.name, &p.common.arguments, &ctx)).map_err(mcp_err)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported poidh op: {op}"))),
    }
}

fn dispatch_zama(op: &str, params: Value) -> FfiResult {
    use cloak_core::app_platform::{DomainMcpCallContext, OwnerOnlyJournal};
    use cloak_core::zama::{
        ZamaAccessGrantRequest, ZamaApprovalIntent, ZamaExecuteRequest, ZamaJournal, ZamaNetwork,
        ZamaProposalStatus, ZamaTokenObserverPolicy, advance_unwrap_to_ready_to_finish,
        complete_unwrap_finalization, default_zama_journal_path, dispatch_zama_mcp_tool,
        evaluate_zama_egress, execute_verified_zama_action, load_zama_journal_read_only,
        manage_zama_access_grant, mark_interrupted_ops_for_reconcile, persist_verified_wrapper,
        prepare_zama_approval_review, reviewed_zama_deployment, update_zama_proposal_status,
    };

    let map_err = |e: cloak_core::zama::ZamaError| FfiError::new(e.code(), e.to_string());
    let jp = JsonParams(&params);
    let dir = jp.data_dir();
    let now = Utc::now();
    match op {
        "zama.status" => {
            let net: ZamaNetParams = parse_params(params.clone())?;
            let (dir, profile, offline) = net.resolve();
            let network = jp
                .opt("network")
                .map(ZamaNetwork::parse)
                .transpose()
                .map_err(map_err)?
                .unwrap_or(ZamaNetwork::Sepolia);
            let egress = evaluate_zama_egress(
                profile, offline, net.tor.prefer_tor, net.tor.tor_socks_proxy.as_deref(),
                network, net.has_user_relayer_api_key,
            );
            Ok(json!({
                "egress": egress, "deployment": reviewed_zama_deployment(network),
                "journal": load_zama_journal_read_only(&dir).map_err(map_err)?,
                "mainnetAudited": cloak_core::zama::ZAMA_MAINNET_AUDITED,
            }))
        }
        "zama.verify_wrapper_result" => {
            let p = ffi_params!(params;
                network: String, underlying_token: String, registry_is_valid: bool,
                returned_wrapper: Option<String>, observer_policy: Option<ZamaTokenObserverPolicy>,
            );
            let network = ZamaNetwork::parse(&p.network).map_err(map_err)?;
            let (status, wrapper, observer, checked_at) = persist_verified_wrapper(
                &dir, network, &p.underlying_token, p.registry_is_valid,
                p.returned_wrapper.as_deref(), p.observer_policy, now,
            )
            .map_err(map_err)?;
            Ok(json!({
                "verificationStatus": status, "wrapperAddress": wrapper,
                "observerPolicy": observer, "checkedAt": checked_at,
            }))
        }
        "zama.mark_interrupted_reconcile" => {
            let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(&dir));
            let marked = journal
                .mutate(|j| Ok(mark_interrupted_ops_for_reconcile(j, now)))
                .map_err(|e| FfiError::new("zama_journal_error", e.to_string()))?;
            Ok(json!({ "markedCount": marked }))
        }
        "zama.advance_unwrap_ready" => {
            let out = advance_unwrap_to_ready_to_finish(
                &dir, jp.req_raw("opId")?, jp.req_raw("burntAmountHandle")?, now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.complete_unwrap" => {
            let out = complete_unwrap_finalization(
                &dir, jp.req_raw("opId")?, jp.opt("finalizeTxHash"),
                jp.bool("alreadyFinalizedOnchain", false), None, now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.prepare_approval_review" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams, intent: ZamaApprovalIntent,
                source_proposal_id: Option<String>, approving_principal_id: Uuid,
                approving_device_id: String, ttl_seconds: Option<i64>,
            );
            let (dir, profile, offline) = p.net.resolve();
            let out = prepare_zama_approval_review(
                &dir, profile, offline, p.net.tor.prefer_tor, p.net.tor.tor_socks_proxy.as_deref(),
                p.net.has_user_relayer_api_key, &p.intent, p.source_proposal_id.as_deref(),
                p.approving_principal_id, &p.approving_device_id, p.ttl_seconds.unwrap_or(300), now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.execute_verified_action" => {
            let p = ffi_params!(params;
                #[serde(flatten)] net: ZamaNetParams, #[serde(flatten)] req: ZamaExecuteRequest,
            );
            let (dir, profile, offline) = p.net.resolve();
            let out = execute_verified_zama_action(
                &dir, profile, offline, p.net.tor.prefer_tor, p.net.tor.tor_socks_proxy.as_deref(),
                p.net.has_user_relayer_api_key, p.req, now,
            )
            .map_err(map_err)?;
            val(out)
        }
        "zama.update_proposal_status" => {
            let status: ZamaProposalStatus = parse_params(jp.field("status")?)?;
            val(update_zama_proposal_status(&dir, jp.req_raw("proposalId")?, status).map_err(map_err)?)
        }
        "zama.manage_access_grant" => {
            let req: ZamaAccessGrantRequest = parse_params(params)?;
            manage_zama_access_grant(&dir, req, now).map_err(map_err)
        }
        "zama.mcp_call" => {
            let p: McpCommonParams = parse_params(params)?;
            let (profile, offline) = p.resolve_strict_policy()?;
            let dir = resolve_dir(p.data_dir);
            let ctx = DomainMcpCallContext {
                caller_label: p.caller_label, is_remote: p.is_remote, security_profile: Some(profile),
                offline_session_enforced: offline, require_tor: None, tor_socks_port: p.tor_socks_port,
                tor_socks_unix_path: p.tor_socks_unix_path, private_terms: Vec::new(),
                private_corpus: parse_corpus_pairs(p.private_corpus),
            };
            dispatch_zama_mcp_tool(&dir, &p.name, &p.arguments, &ctx).map_err(mcp_err)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported zama op: {op}"))),
    }
}

#[inline(never)]
fn dispatch_colony_crypto(op: &str, params: Value) -> FfiResult {
    use cloak_core::colony_crypto as cc;
    let map_err = |e: cc::ColonyCryptoError| FfiError::new(e.code(), e.to_string());
    match op {
        "colony_crypto.generate_key" => val(cc::generate_worker_key()),
        "colony_crypto.address_from_key" => {
            let p = ffi_params!(params; private_key_hex: String);
            Ok(json!({ "address": cc::address_from_private_key(&p.private_key_hex).map_err(map_err)? }))
        }
        "colony_crypto.keccak256" => {
            let p = ffi_params!(params; data_base64: String);
            let bytes = b64_decode(&p.data_base64)?;
            Ok(json!({ "hashHex": cc::keccak256_hex(&bytes) }))
        }
        "colony_crypto.personal_sign" => {
            let p = ffi_params!(params; private_key_hex: String, message: Option<String>, digest_hex: Option<String>);
            let sig = match (p.message, p.digest_hex) {
                (Some(msg), None) => cc::personal_sign_utf8(&p.private_key_hex, &msg).map_err(map_err)?,
                (None, Some(dig)) => cc::personal_sign_digest_hex(&p.private_key_hex, &dig).map_err(map_err)?,
                _ => return Err(FfiError::invalid("provide exactly one of message or digestHex")),
            };
            Ok(json!({ "signatureHex": sig }))
        }
        "colony_crypto.verify_buyer_binding" => {
            let p = ffi_params!(params;
                workers: Vec<String>, channel_hex: String, exp: u64,
                ciphertext_base64: String, sig_hex: String, claimed_buyer: String
            );
            let ct = b64_decode(&p.ciphertext_base64)?;
            val(cc::verify_buyer_binding(&p.workers, &p.channel_hex, p.exp, &ct, &p.sig_hex, &p.claimed_buyer))
        }
        "colony_crypto.verify_spending_auth" => {
            let req: cc::SpendingAuthVerifyRequest = serde_json::from_value(params)
                .map_err(|e| FfiError::invalid(e.to_string()))?;
            val(cc::verify_spending_auth(&req).map_err(map_err)?)
        }
        "colony_crypto.sign_payout_auth" => {
            let req: cc::PayoutAuthSignRequest = serde_json::from_value(params)
                .map_err(|e| FfiError::invalid(e.to_string()))?;
            val(cc::sign_payout_authorization(&req).map_err(map_err)?)
        }
        _ => Err(FfiError::new("unknown_op", format!("unsupported colony_crypto op: {op}"))),
    }
}
