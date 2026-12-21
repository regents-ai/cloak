//! Authoritative runtime owner for:
//! - Encrypted KV prefix cache (`XChaCha20-Poly1305`), requested vs. active mode, and honest shred
//! - Single-source `LocalInferencePolicy` (thinking budget, repetition guard, speculative preference)
//! - Persistent ordinary user-imported local model pins (`<data_dir>/imported-local-models.json`)
//! - Real owner-only `SecretsBroker` socket lifecycle with Lock / `LocalOnly` / `OfflineSession` teardown
//! - `0.11.5` Document-Recipe shelf (`<data_dir>/recipes.sqlite3`), clause matching, comparison,
//!   offline readiness, local/cloud brief drafting, and atomic owner-only report export.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use chrono::Utc;
use cloak_core::app_platform::OwnerOnlyJournal;
use cloak_core::encrypted_kv_cache::{
    DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode, ShredReport,
};
use cloak_core::local_ai_wave2::{
    RepetitionGuardResult, apply_thinking_budget_to_request, detect_and_trim_repetition_loop,
    guard_completion_json_loops,
};
use cloak_core::local_models_studio::{
    ArtifactFormat, ArtifactProvenance, CompatibilityVerdict, ExecutionProfile, ModelArtifact,
    PinnedArtifactStore, PinnedArtifactStoreData, inspect_local_gguf_file, inspect_local_mlx_dir,
    is_apple_silicon_host,
};
use cloak_core::models::detect_system_memory_gib;
use cloak_core::privacy_shield::PrivacyShield;
use cloak_core::rag::{LocalFolderRagIndex, RagError};
use cloak_core::secrets_broker::{
    AGENT_INSTRUCTIONS_SNIPPET, ApproverFn, KeySetting, SecretsBroker,
    SecretsBrokerApprovalSnapshot, SecretsBrokerAuditEntry, SecretsBrokerKnownHost,
    SecretsBrokerPolicy, resolve_op_path,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    FileAccess, SecretStore, make_owner_only_dir, open_verified_regular_file,
    read_bounded_regular_file_if_present, reject_symlink_path, remove_verified_file,
    set_owner_only_file_permissions, write_owner_only_atomically,
};
use cloak_core::{CloakConfig, DoorRoute, RedactionMap};
use cloak_platform::OwnerPresenceAuth;
use rand::RngCore;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::domains::model_share::{
    AdoptedLocalModelEntry, AdoptedSwarmModel, CommittedInstallRecord, available_volume_bytes,
    compute_imported_model_key, load_valid_adopted_local_models_readonly,
};
use crate::domains::secrets_broker_ops::{
    self, BrokerTunnelHandle, BrokerTunnelState, SecretsBrokerPolicyUpdate,
};
use crate::domains::workspace_agent::catalog::LocalPickerModel;
use crate::domains::workspace_agent::runtime::{imported_model_labels, inspect_imported_model};
use crate::domains::workspace_agent::sha256_hex;
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update, wire_to_profile};

const KV_MODE_FILE: &str = "kv-cache-mode.txt";
const KV_SEALED_KEY_FILE: &str = "kv-cache.key.sealed";
const MAX_SEALED_KEY_BYTES: u64 = 16 * 1024;
const KV_SEALED_KEY_AAD: &[u8] = b"regents-cloak/kv-cache-key/v1";
const INFERENCE_POLICY_FILE: &str = "local-inference-policy.json";
const IMPORTED_MODELS_FILE: &str = "imported-local-models.json";
const MAX_IMPORTED_MODELS_BYTES: u64 = 16 * 1024 * 1024;
const RECIPES_DB_FILE: &str = "recipes.sqlite3";

// ============================================================================
// Per-DesktopService isolated runtime registry (zero edits to `service.rs`)
// ============================================================================

struct KvCacheOwnerState {
    data_dir: PathBuf,
    requested_sealed_persist: bool,
    active_mode: KvCacheMode,
    cache: Option<Arc<EncryptedKvCache>>,
    session_key_generation: u64,
    last_error: Option<String>,
}

struct SecretsBrokerSlot {
    broker: Arc<SecretsBroker>,
    tunnel: Arc<BrokerTunnelHandle>,
    last_error: Option<String>,
}

impl Drop for SecretsBrokerSlot {
    fn drop(&mut self) {
        self.tunnel.stop();
        self.broker.stop();
    }
}

struct ServiceKvSlot {
    // Serialize mode changes and shreds with kv_op_lock, recheck the session, then take kv.
    // Release kv before shredding blobs or accessing the OS key store.
    kv: Mutex<KvCacheOwnerState>,
    kv_op_lock: Mutex<()>,
    shred_in_flight: AtomicBool,
    inference_policy_lock: Mutex<()>,
    inference_policy: Mutex<Option<LocalInferencePolicy>>,
    import_lock: Mutex<()>,
    recipe_review: Mutex<Option<RecipeReview>>,
    secrets_broker: Mutex<Option<SecretsBrokerSlot>>,
}

fn lock_slot<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|err| err.into_inner())
}

static SERVICE_KV_SLOTS: crate::service::ServiceSlotMap<Arc<ServiceKvSlot>> =
    crate::service::ServiceSlotMap::new();

fn kv_slot_for_service(svc: &DesktopService) -> Arc<ServiceKvSlot> {
    if let Some(slot) = SERVICE_KV_SLOTS.get(svc) {
        return slot;
    }
    // Do disk I/O before taking the registry lock shared with other profiles.
    let requested = read_requested_kv_sealed_readonly(&svc.data_dir());
    SERVICE_KV_SLOTS.get_or_init(svc, |data_dir| {
        Arc::new(ServiceKvSlot {
            kv: Mutex::new(KvCacheOwnerState {
                data_dir: data_dir.to_path_buf(),
                requested_sealed_persist: requested,
                active_mode: KvCacheMode::Ephemeral,
                cache: None,
                session_key_generation: 1,
                last_error: None,
            }),
            kv_op_lock: Mutex::new(()),
            shred_in_flight: AtomicBool::new(false),
            inference_policy_lock: Mutex::new(()),
            inference_policy: Mutex::new(None),
            import_lock: Mutex::new(()),
            recipe_review: Mutex::new(None),
            secrets_broker: Mutex::new(None),
        })
    })
}

// ============================================================================
// 1. Encrypted KV Cache Runtime Owner
// ============================================================================

/// Actual live encryption key mode of the KV cache runtime owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KvCacheMode {
    Ephemeral,
    Sealed,
}

impl KvCacheMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ephemeral => "ephemeral",
            Self::Sealed => "sealed",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ephemeral => "Ephemeral session key",
            Self::Sealed => "Sealed (persists across restarts)",
        }
    }
}

/// Authoritative snapshot of the encrypted KV cache runtime owner.
/// Keeps `requested_sealed_persist` strictly distinct from `active_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvCacheRuntimeSnapshot {
    pub directory: String,
    pub requested_sealed_persist: bool,
    pub active_mode: KvCacheMode,
    pub entry_count: usize,
    pub used_bytes: u64,
    pub max_bytes: u64,
    pub session_key_generation: u64,
    pub shred_in_flight: bool,
    pub last_error: Option<String>,
}

/// Complete outcome returned by an off-UI-thread KV cache shred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvCacheShredOutcome {
    pub report: ShredReport,
    pub snapshot: KvCacheRuntimeSnapshot,
}

fn read_requested_kv_sealed_readonly(data_dir: &Path) -> bool {
    let mode_path = data_dir.join(KV_MODE_FILE);
    if reject_symlink_path(&mode_path).is_err() {
        return false;
    }
    read_bounded_regular_file_if_present(&mode_path, 64, "KV cache mode")
        .ok()
        .flatten()
        .and_then(|raw| String::from_utf8(raw).ok())
        .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("sealed"))
}

fn scan_kv_dir_readonly(kv_dir: &Path) -> (usize, u64) {
    if reject_symlink_path(kv_dir).is_err() {
        return (0, 0);
    }
    let Ok(rd) = fs::read_dir(kv_dir) else {
        return (0, 0);
    };
    let (mut count, mut bytes) = (0usize, 0u64);
    for ent in rd.flatten().take(4_096) {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("ekv")
            && let Ok(meta) = fs::symlink_metadata(&p)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            count += 1;
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (count, bytes)
}

fn load_or_create_sealed_kv_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let key_path = data_dir.join(KV_SEALED_KEY_FILE);
    reject_symlink_path(&key_path).map_err(|e| format!("Refusing unsafe KV key path: {e}"))?;
    let store = SecretStore::new(data_dir);
    if let Some(raw) =
        read_bounded_regular_file_if_present(&key_path, MAX_SEALED_KEY_BYTES, "sealed KV key")
            .map_err(|e| format!("Could not read the sealed cache key: {e}"))?
    {
        let plain = store
            .unprotect(&raw, KV_SEALED_KEY_AAD)
            .map_err(|e| format!("Could not unseal KV cache key: {e}"))?;
        if plain.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&plain);
            return Ok(key);
        }
        return Err("Sealed KV cache key has invalid length; shred to re-initialize.".into());
    }
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    let sealed = store
        .protect(&key, KV_SEALED_KEY_AAD)
        .map_err(|e| format!("Could not seal KV cache key with OS secret store: {e}"))?;
    write_owner_only_atomically(&key_path, &sealed)
        .map_err(|e| format!("Could not save sealed KV key: {e}"))?;
    Ok(key)
}

fn open_kv_cache(kv_dir: &Path, mode: KvCacheKeyMode) -> Result<Arc<EncryptedKvCache>, String> {
    EncryptedKvCache::open(kv_dir, DEFAULT_KV_CACHE_MAX_BYTES, mode)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

fn open_sealed_cache(
    data_dir: &Path,
    kv_dir: &Path,
    previous: Option<Arc<EncryptedKvCache>>,
) -> Result<Arc<EncryptedKvCache>, String> {
    let key = load_or_create_sealed_kv_key(data_dir)?;
    // Shred orphaned ephemeral-key blobs before opening sealed mode so undecryptable
    // blobs from the previous ephemeral key do not remain counted under sealed mode.
    if let Some(previous) = previous {
        let report = previous.shred_all_detailed();
        if report.failed > 0 {
            return Err(report.first_error.unwrap_or_else(|| {
                format!(
                    "Could not clear {} ephemeral KV cache blob(s) before sealing.",
                    report.failed
                )
            }));
        }
    }
    open_kv_cache(kv_dir, KvCacheKeyMode::Sealed(key))
        .map_err(|e| format!("Could not open sealed KV cache: {e}"))
}

fn remove_sealed_kv_key(data_dir: &Path) -> Result<(), String> {
    let key_path = data_dir.join(KV_SEALED_KEY_FILE);
    let Some(mut file) =
        open_verified_regular_file(&key_path, FileAccess::WriteForRemoval, "sealed cache key")
            .map_err(|e| format!("Could not open the sealed cache key for removal: {e}"))?
    else {
        return Ok(());
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("Could not inspect the sealed cache key: {e}"))?;
    let len = meta.len().min(MAX_SEALED_KEY_BYTES) as usize;
    file.write_all(&vec![0; len])
        .map_err(|e| format!("Could not clear the sealed cache key: {e}"))?;
    remove_verified_file(&key_path, file)
        .map_err(|e| format!("Could not remove the sealed cache key: {e}"))
}

fn snapshot_from_kv_state(st: &KvCacheOwnerState, shred_in_flight: bool) -> KvCacheRuntimeSnapshot {
    let snapshot =
        |directory, active_mode, entry_count, used_bytes, max_bytes| KvCacheRuntimeSnapshot {
            directory,
            requested_sealed_persist: st.requested_sealed_persist,
            active_mode,
            entry_count,
            used_bytes,
            max_bytes,
            session_key_generation: st.session_key_generation,
            shred_in_flight,
            last_error: st.last_error.clone(),
        };
    if let Some(cache) = &st.cache {
        let live = cache.status();
        let mode = if live.mode == "sealed" {
            KvCacheMode::Sealed
        } else {
            KvCacheMode::Ephemeral
        };
        return snapshot(
            live.directory,
            mode,
            live.entry_count,
            live.used_bytes,
            live.max_bytes,
        );
    }
    let dir = EncryptedKvCache::default_dir(&st.data_dir);
    let (count, bytes) = scan_kv_dir_readonly(&dir);
    snapshot(
        dir.to_string_lossy().into_owned(),
        st.active_mode,
        count,
        bytes,
        DEFAULT_KV_CACHE_MAX_BYTES,
    )
}

// ============================================================================
// 2. Local Inference Policy (`thinking_budget`, `repetition_guard`, `speculative`)
// ============================================================================

/// Stored speculative decoding preference (backend-dependent; applied at next server load).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalSpeculativeStrategy {
    #[default]
    DflashMtp,
    ExternalDraft,
    Off,
}

impl LocalSpeculativeStrategy {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DflashMtp => "DFlash 2 / MTP",
            Self::ExternalDraft => "External Draft",
            Self::Off => "Off",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label.trim() {
            "External Draft" => Self::ExternalDraft,
            "Off" => Self::Off,
            _ => Self::DflashMtp,
        }
    }
}

/// Single authoritative local inference policy stored on `DesktopService` and persisted to
/// `<data_dir>/local-inference-policy.json` (`0600` atomic) so `cloak-door` and local chat
/// read the exact same settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInferencePolicy {
    /// Request-level cap injected via `apply_thinking_budget_to_request` (`0` = disabled).
    pub thinking_budget_tokens: u32,
    /// Post-response guard enforced via `detect_and_trim_repetition_loop`.
    pub repetition_guard_enabled: bool,
    /// Backend-dependent preference (requires compatible draft head on next engine load).
    pub speculative_mode: LocalSpeculativeStrategy,
    /// Backend-dependent preference (requires pinned adapter on next engine load).
    pub lora_unfiltered_enabled: bool,
    /// Backend-dependent preference (requires Nemotron-3.5-Decision-8B installed on disk).
    pub staged_decision_enabled: bool,
}

impl Default for LocalInferencePolicy {
    fn default() -> Self {
        Self {
            thinking_budget_tokens: 2048,
            repetition_guard_enabled: true,
            speculative_mode: LocalSpeculativeStrategy::DflashMtp,
            lora_unfiltered_enabled: false,
            staged_decision_enabled: false,
        }
    }
}

fn load_inference_policy_readonly(data_dir: &Path) -> Result<LocalInferencePolicy, String> {
    let path = data_dir.join(INFERENCE_POLICY_FILE);
    // The bounded reader returns None only for a missing file.
    let Some(raw) =
        read_bounded_regular_file_if_present(&path, 64 * 1024, "local inference settings")
            .map_err(|e| format!("Could not read local inference settings: {e}"))?
    else {
        return Ok(LocalInferencePolicy::default());
    };
    serde_json::from_slice(&raw).map_err(|e| format!("Invalid local inference settings: {e}"))
}

fn save_inference_policy(data_dir: &Path, policy: &LocalInferencePolicy) -> Result<(), String> {
    let path = data_dir.join(INFERENCE_POLICY_FILE);
    reject_symlink_path(&path).map_err(|e| format!("Refusing unsafe policy path: {e}"))?;
    let bytes = serde_json::to_vec_pretty(policy)
        .map_err(|e| format!("Could not serialize local inference policy: {e}"))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not save local inference policy: {e}"))
}

// ============================================================================
// 3. Persistent Ordinary User-Imported Local Model Pins
// ============================================================================

/// Persisted ordinary user-imported local model entry stored in
/// `<data_dir>/imported-local-models.json` (`0600` atomic) so it survives restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedImportedModel {
    pub model_id: String,
    #[serde(default)]
    pub artifact_id: Option<String>,
    pub display_name: String,
    pub path: String,
    pub format: String,
    #[serde(default)]
    pub architecture: Option<String>,
    #[serde(default)]
    pub quant_label: Option<String>,
    #[serde(default)]
    pub context_length: Option<u32>,
    pub total_bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    pub compatibility: String,
    pub imported_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedImportedModelsFile {
    #[serde(default = "default_import_schema_v1")]
    version: u32,
    models: Vec<PersistedImportedModel>,
}

fn default_import_schema_v1() -> u32 {
    1
}

/// Strictly side-effect-free loader for `<data_dir>/imported-local-models.json`.
/// Never creates files or directories on blank profiles and refuses symlinks.
pub fn load_persisted_imported_models_readonly(data_dir: &Path) -> Vec<PersistedImportedModel> {
    load_persisted_imported_models_checked(data_dir).unwrap_or_default()
}

fn load_persisted_imported_models_checked(
    data_dir: &Path,
) -> Result<Vec<PersistedImportedModel>, String> {
    let path = data_dir.join(IMPORTED_MODELS_FILE);
    reject_symlink_path(&path)
        .map_err(|e| format!("Could not access the imported model list: {e}"))?;
    let Some(bytes) = read_bounded_regular_file_if_present(
        &path,
        MAX_IMPORTED_MODELS_BYTES,
        "imported model list",
    )
    .map_err(|e| format!("Could not read the imported model list: {e}"))?
    else {
        return Ok(Vec::new());
    };
    let invalid = |_: serde_json::Error| {
        "The imported model list is damaged or incomplete. Cloak left the file unchanged."
            .to_owned()
    };
    if bytes.trim_ascii_start().starts_with(b"[") {
        return serde_json::from_slice(&bytes).map_err(invalid);
    }
    let file: PersistedImportedModelsFile = serde_json::from_slice(&bytes).map_err(invalid)?;
    if file.version != 1 {
        return Err(format!(
            "Imported model list version {} is unsupported. The file was left unchanged.",
            file.version
        ));
    }
    Ok(file.models)
}

fn save_persisted_imported_models(
    data_dir: &Path,
    models: &[PersistedImportedModel],
) -> Result<(), String> {
    let path = data_dir.join(IMPORTED_MODELS_FILE);
    reject_symlink_path(&path).map_err(|e| format!("Refusing unsafe imported models path: {e}"))?;
    let payload = PersistedImportedModelsFile {
        version: 1,
        models: models.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|e| format!("Could not serialize imported local models: {e}"))?;
    if bytes.len() as u64 > MAX_IMPORTED_MODELS_BYTES {
        return Err(
            "The imported model list would exceed 16 MiB. The file was left unchanged.".into(),
        );
    }
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not persist imported local models: {e}"))
}

/// Strictly read-only validator used by `model_share::load_valid_adopted_local_models_readonly`
/// so ordinary user-imported local models hydrate cleanly on cold relaunch.
pub(crate) fn load_valid_persisted_imported_entries_readonly(
    data_dir: &Path,
    assigned: &mut BTreeMap<String, PathBuf>,
) -> Vec<AdoptedLocalModelEntry> {
    let mut entries = Vec::new();
    for item in load_persisted_imported_models_readonly(data_dir) {
        if !fs::symlink_metadata(&item.path).is_ok_and(|m| !m.file_type().is_symlink()) {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&item.path) else {
            continue;
        };
        if assigned.values().any(|p| p == &canon) {
            continue;
        }
        let insp = inspect_imported_model(&canon);
        if !insp.installed {
            continue;
        }
        let model_id = if item.model_id.trim().is_empty() || assigned.contains_key(&item.model_id) {
            compute_imported_model_key(assigned, &canon)
        } else {
            item.model_id
        };
        assigned.insert(model_id.clone(), canon.clone());
        let display_name = if item.display_name.trim().is_empty() {
            imported_model_labels(&model_id, &canon).1
        } else {
            item.display_name
        };
        entries.push(AdoptedLocalModelEntry {
            model_id,
            display_name,
            file_path: canon,
            size_bytes: import_size(item.total_bytes, insp.total_bytes),
            sha256: item.sha256,
        });
    }
    entries
}

fn import_size(known: u64, inspected: u64) -> u64 {
    if known > 0 { known } else { inspected }
}

fn read_pinned_artifacts_readonly(data_dir: &Path) -> PinnedArtifactStoreData {
    let path = PinnedArtifactStore::default_path(data_dir);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return PinnedArtifactStoreData::default();
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return PinnedArtifactStoreData::default();
    }
    PinnedArtifactStore::open(data_dir).data
}

fn open_pin_store(data_dir: &Path) -> Result<PinnedArtifactStore, String> {
    reject_symlink_path(&PinnedArtifactStore::default_path(data_dir))
        .map_err(|e| format!("Could not access pinned models: {e}"))?;
    Ok(PinnedArtifactStore::open(data_dir))
}

fn remove_pin(data_dir: &Path, artifact_id: &str) -> Result<bool, String> {
    open_pin_store(data_dir)?
        .remove_artifact(artifact_id)
        .map_err(|e| e.to_string())
}

fn pin_artifact(
    store: &mut PinnedArtifactStore,
    art: ModelArtifact,
    source: &str,
) -> Result<bool, String> {
    let backend = format!("{:?}", cloak_core::models::detect_gpu_backend()).to_ascii_lowercase();
    let profile = ExecutionProfile::default_for_artifact(&art, source, backend);
    store
        .pin_side_by_side(art, profile)
        .map_err(|e| e.to_string())
}

fn host_memory_bytes() -> u64 {
    detect_system_memory_gib()
        .unwrap_or(16)
        .saturating_mul(1_073_741_824)
}

// ============================================================================
// 4. Real Secrets & SSH Broker Runtime Snapshot
// ============================================================================

/// Honest live status snapshot for the real `cloak_core::secrets_broker::SecretsBroker`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsBrokerRuntimeSnapshot {
    pub is_running: bool,
    pub pid: Option<u32>,
    pub base_dir: String,
    pub secrets_socket_path: String,
    pub agent_socket_path: String,
    pub op_cli_path: Option<String>,
    pub upstream_agent_path: String,
    pub upstream_agent_available: bool,
    pub known_hosts_path: String,
    pub known_hosts_count: usize,
    pub configured_ssh_keys_count: usize,
    pub policy_present: bool,
    pub policy_error: Option<String>,
    pub git_signing_only: bool,
    pub active_approvals: Vec<SecretsBrokerApprovalSnapshot>,
    pub recent_audit: Vec<SecretsBrokerAuditEntry>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub host_label: String,
    #[serde(default)]
    pub allowed_vaults: Vec<String>,
    #[serde(default)]
    pub ssh_keys: Vec<String>,
    #[serde(default)]
    pub approval_cache_seconds: u64,
    #[serde(default)]
    pub ssh_approval_max_minutes: usize,
    #[serde(default)]
    pub local_cli_installed: bool,
    #[serde(default)]
    pub remote_host: String,
    #[serde(default)]
    pub tunnel_state: String,
    #[serde(default)]
    pub tunnel_host: Option<String>,
    #[serde(default)]
    pub tunnel_detail: Option<String>,
    #[serde(default)]
    pub known_hosts: Vec<SecretsBrokerKnownHost>,
    #[serde(default)]
    pub agent_instructions_snippet: String,
}

fn broker_base_dir_for_data_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("op-broker")
}

fn broker_socket_dir_for_data_dir(data_dir: &Path) -> Option<PathBuf> {
    let preferred = broker_base_dir_for_data_dir(data_dir);
    // Keep persistent policy/known_hosts/audit in `data_dir/op-broker`; shorten only the socket
    // directory when `sun_path` (~104-108 bytes) would overflow.
    if preferred.join("secrets.sock.tmp.9999999").as_os_str().len() < 96 {
        return None;
    }
    let tag = &sha256_hex(data_dir.to_string_lossy().as_bytes())[..12];
    #[cfg(unix)]
    let suffix = {
        use std::os::unix::fs::MetadataExt as _;
        let uid = std::fs::metadata(data_dir)
            .or_else(|_| std::fs::metadata(std::env::temp_dir()))
            .map(|m| m.uid())
            .unwrap_or(0);
        format!("ckb-{uid}-{tag}")
    };
    #[cfg(not(unix))]
    let suffix = format!("ckb-{tag}");
    let temp_cand = std::env::temp_dir().join(&suffix);
    #[cfg(unix)]
    if temp_cand.join("secrets.sock.tmp.9999999").as_os_str().len() >= 96 {
        return Some(PathBuf::from("/tmp").join(suffix));
    }
    Some(temp_cand)
}

fn user_home_dir() -> PathBuf {
    cloak_core::storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn policy_has_git_signing_only(policy: &SecretsBrokerPolicy) -> bool {
    if policy.ssh_keys.is_empty() {
        return false;
    }
    policy.ssh_keys.iter().all(|k| {
        policy
            .key_settings
            .get(k)
            .is_some_and(|ks| ks.git_signing_only)
    })
}

fn dedup_clean_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

struct WeakAuthFlagGuard {
    svc_weak: Weak<Mutex<ServiceInner>>,
    armed: bool,
}

impl Drop for WeakAuthFlagGuard {
    fn drop(&mut self) {
        if self.armed
            && let Some(arc) = self.svc_weak.upgrade()
            && let Ok(mut g) = arc.lock()
        {
            g.os_auth_in_progress = false;
        }
    }
}

fn verify_broker_owner_presence(
    svc_weak: &Weak<Mutex<ServiceInner>>,
    owner_presence_auth: &Arc<dyn OwnerPresenceAuth>,
    owner_principal_id: Uuid,
    device_id: &str,
    reason: &str,
) -> (bool, String) {
    let Some(arc) = svc_weak.upgrade() else {
        return (false, "Cloak desktop service stopped.".into());
    };
    let (live_gen, start_lock_epoch) = {
        let mut g = arc.lock().unwrap_or_else(|e| e.into_inner());
        if g.meta.locked {
            return (false, "Cloak session is locked.".into());
        }
        if g.fixture_mode {
            return (
                false,
                "Fixture mode blocks live 1Password/SSH secret approvals.".into(),
            );
        }
        if g.meta.offline_session_enforced {
            return (false, "Offline Session blocks broker approvals.".into());
        }
        if wire_to_profile(&g.meta.security_profile) == SecurityProfile::LocalOnly {
            return (false, "Local only blocks broker approvals.".into());
        }
        if g.os_auth_in_progress {
            return (false, "Owner authentication is already in progress.".into());
        }
        g.os_auth_in_progress = true;
        (g.meta.service_generation, g.presence_lock_epoch)
    };
    let mut guard = WeakAuthFlagGuard {
        svc_weak: Weak::clone(svc_weak),
        armed: true,
    };
    let nonce = Uuid::new_v4().to_string();
    let principal = owner_principal_id.to_string();
    let auth_res = owner_presence_auth
        .verify_presence_evidence(&principal, device_id, reason, live_gen, &nonce);
    guard.armed = false;
    let Some(arc_after) = svc_weak.upgrade() else {
        return (false, "Cloak desktop service stopped.".into());
    };
    let mut g = arc_after.lock().unwrap_or_else(|e| e.into_inner());
    g.os_auth_in_progress = false;
    if !broker_allowed(&g.meta) {
        return (
            false,
            "Cloak posture locked or tightened during approval.".into(),
        );
    }
    match auth_res {
        Ok(payload)
            if payload.verified
                && payload.auth_generation == g.meta.service_generation
                && g.presence_lock_epoch == start_lock_epoch
                && payload.nonce == nonce =>
        {
            (true, "approved".into())
        }
        Ok(_) => (
            false,
            "Owner presence evidence was stale or invalid.".into(),
        ),
        Err(err) => (false, err.to_string()),
    }
}

fn build_secrets_broker(svc: &DesktopService, data_dir: &Path) -> Arc<SecretsBroker> {
    // Capture ONLY Weak<Mutex<ServiceInner>> (NEVER strong DesktopService!) to avoid Arc cycles
    // that would leak ServiceInner and live Unix sockets past DesktopService drop.
    let svc_weak = Arc::downgrade(&svc.inner);
    let owner_presence_auth = Arc::clone(&svc.owner_presence_auth);
    let owner_principal_id = svc.owner_principal_id;
    let device_id = svc.device_id.clone();
    let approver: ApproverFn = Arc::new(move |reason, _timeout_secs| {
        verify_broker_owner_presence(
            &svc_weak,
            &owner_presence_auth,
            owner_principal_id,
            &device_id,
            reason,
        )
    });
    Arc::new(broker_for_data_dir(data_dir, approver))
}

fn broker_for_data_dir(data_dir: &Path, approver: ApproverFn) -> SecretsBroker {
    let mut broker = SecretsBroker::new(&user_home_dir(), approver, None);
    broker.base_dir = broker_base_dir_for_data_dir(data_dir);
    broker.socket_dir = broker_socket_dir_for_data_dir(data_dir);
    broker
}

fn broker_allowed(meta: &crate::ledger::ServiceMeta) -> bool {
    !meta.locked
        && !meta.offline_session_enforced
        && wire_to_profile(&meta.security_profile) != SecurityProfile::LocalOnly
}

fn remote_tunnel_allowed(meta: &crate::ledger::ServiceMeta) -> bool {
    !meta.locked
        && !meta.offline_session_enforced
        && wire_to_profile(&meta.security_profile).allows_cloud_integrations()
}

fn spawn_broker_lifecycle_watchdog(
    svc_weak: Weak<Mutex<ServiceInner>>,
    broker_weak: Weak<SecretsBroker>,
    tunnel_weak: Weak<BrokerTunnelHandle>,
) {
    let _ = std::thread::Builder::new()
        .name("cloak-broker-watchdog".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let broker = broker_weak.upgrade();
                let tunnel = tunnel_weak.upgrade();
                let broker_running = broker.as_ref().is_some_and(|b| b.is_running());
                let tunnel_active = tunnel.as_ref().is_some_and(|t| t.is_active());
                if !broker_running && !tunnel_active {
                    break;
                }
                let (allow_broker, allow_remote) = svc_weak
                    .upgrade()
                    .map(|arc| {
                        let g = arc.lock().unwrap_or_else(|e| e.into_inner());
                        (broker_allowed(&g.meta), remote_tunnel_allowed(&g.meta))
                    })
                    .unwrap_or((false, false));
                if !allow_remote
                    && let Some(t) = tunnel.as_ref()
                    && t.is_active()
                {
                    t.stop();
                }
                if !allow_broker {
                    if let Some(t) = tunnel.as_ref() {
                        t.stop();
                    }
                    if let Some(b) = broker.as_ref() {
                        b.stop();
                    }
                    if svc_weak.strong_count() == 0 {
                        SERVICE_KV_SLOTS.prune();
                    }
                    break;
                }
            }
        });
}

fn broker_policy(broker: &SecretsBroker) -> (SecretsBrokerPolicy, bool) {
    if broker.policy_path().is_file() {
        (broker.load_policy(), true)
    } else {
        (SecretsBrokerPolicy::starter("local-desktop"), false)
    }
}

fn snapshot_from_broker(
    broker: &SecretsBroker,
    remote_host: String,
    tunnel_state: BrokerTunnelState,
    last_error: Option<String>,
) -> SecretsBrokerRuntimeSnapshot {
    let running = broker.is_running();
    let (policy, policy_present) = broker_policy(broker);
    let known_hosts = if broker.known_hosts_path().is_file() {
        broker.list_known_hosts()
    } else {
        Vec::new()
    };
    let known_hosts_count = known_hosts.len();
    let active_approvals = if running {
        broker.active_timed_approvals()
    } else {
        Vec::new()
    };
    let recent_audit = if broker.audit_path().is_file() {
        broker.recent_audit_entries(12)
    } else {
        Vec::new()
    };
    let op_cli_path = resolve_op_path(&policy.op_path);
    let upstream_agent_available = Path::new(&broker.upstream_agent_path).exists();
    let home_dir = user_home_dir();
    SecretsBrokerRuntimeSnapshot {
        is_running: running,
        pid: running.then(std::process::id),
        base_dir: broker.base_dir.to_string_lossy().into_owned(),
        secrets_socket_path: broker.secrets_socket_path().to_string_lossy().into_owned(),
        agent_socket_path: broker.agent_socket_path().to_string_lossy().into_owned(),
        op_cli_path,
        upstream_agent_path: broker.upstream_agent_path.clone(),
        upstream_agent_available,
        known_hosts_path: broker.known_hosts_path().to_string_lossy().into_owned(),
        known_hosts_count,
        configured_ssh_keys_count: policy.ssh_keys.len(),
        policy_present,
        policy_error: policy.error.clone(),
        git_signing_only: policy_has_git_signing_only(&policy),
        active_approvals,
        recent_audit,
        last_error,
        host_label: policy.host_label,
        allowed_vaults: policy.allowed_vaults,
        ssh_keys: policy.ssh_keys,
        approval_cache_seconds: policy.approval_cache_seconds.max(0.0).round() as u64,
        ssh_approval_max_minutes: policy.ssh_approval_max_minutes,
        local_cli_installed: secrets_broker_ops::local_cli_installed(&home_dir),
        remote_host,
        tunnel_state: tunnel_state.state,
        tunnel_host: tunnel_state.host,
        tunnel_detail: tunnel_state.detail,
        known_hosts,
        agent_instructions_snippet: AGENT_INSTRUCTIONS_SNIPPET.into(),
    }
}

// ============================================================================
// 5. 0.11.5 Document-Recipe Shelf (`recipes.sqlite3`), Matcher & Reports
// ============================================================================

pub const BUILTIN_RENEWAL_RECIPE_ID: &str = "renewal review";

/// Sample fictional briefs matching `RenewalRecipe.swift:19-23`.
pub const SAMPLE_RECIPE_BRIEFS: &[(&str, &str)] = &[
    (
        "Renewal deadlines",
        "Find auto-renewal clauses, renewal notice windows, and cancellation deadlines across \
         sample residential leases and policies.",
    ),
    (
        "Fees & deductibles",
        "Find monthly rent, late fee terms, deductible amounts, and price increase clauses in \
         fictional service agreements.",
    ),
    (
        "Termination & liability",
        "Find early termination penalties, indemnification, and liability caps across sample \
         vendor contracts.",
    ),
];

/// Saved `0.11.5` document-review recipe persisted in `<data_dir>/recipes.sqlite3`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRecipe {
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub phrases: Vec<String>,
    #[serde(default)]
    pub built_in: bool,
}

/// Wire-compatible SQLite JSON record matching `windows/src-tauri/src/recipes.rs`
/// (`#[serde(deny_unknown_fields)] struct Recipe { title, phrases }`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRecipeWire {
    title: String,
    phrases: Vec<String>,
}

struct RecipeReview {
    id: Uuid,
    brief: String,
    policy: (u64, u64, String),
    wire: Vec<u8>,
    aliases: RedactionMap,
}

impl DocumentRecipe {
    pub fn built_in_renewal_review() -> Self {
        Self {
            id: BUILTIN_RENEWAL_RECIPE_ID.into(),
            title: "Renewal Review".into(),
            phrases: vec![
                "renew".into(),
                "notice of nonrenewal".into(),
                "roll over".into(),
                "rolls over".into(),
                "extends automatically".into(),
                "automatically extends".into(),
                "successive terms".into(),
                "notice of cancellation".into(),
            ],
            built_in: true,
        }
    }

    pub fn canonical_id(title: &str) -> String {
        fold_match_text(title.trim())
    }

    pub fn validate(title: &str, phrases: Vec<String>) -> Result<Self, String> {
        let clean_title = title.trim();
        let valid_text = |s: &str, max_chars: usize| {
            !s.is_empty() && s.chars().count() <= max_chars && !s.chars().any(char::is_control)
        };
        if !valid_text(clean_title, 80) {
            return Err("Use a recipe title (1–80 characters, no control characters).".into());
        }
        let mut seen = BTreeSet::new();
        let mut clean_phrases = Vec::new();
        for raw in phrases {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !valid_text(trimmed, 100) {
                return Err(
                    "Each search phrase must be 1–100 characters with no control characters."
                        .into(),
                );
            }
            let key = fold_match_text(trimmed);
            if seen.insert(key) {
                clean_phrases.push(trimmed.to_owned());
            }
        }
        if !(1..=12).contains(&clean_phrases.len()) {
            return Err("Use 1–12 non-empty search phrases.".into());
        }
        let id = Self::canonical_id(clean_title);
        Ok(Self {
            built_in: id == BUILTIN_RENEWAL_RECIPE_ID,
            id,
            title: clean_title.to_owned(),
            phrases: clean_phrases,
        })
    }

    pub fn drafting_prompt(brief: &str) -> String {
        format!(
            "Draft a local document-review recipe for this brief.\n{brief}\n\n\
             Fictional example: \"This sample agreement renews annually. Written notice of \
             nonrenewal is due 30 days before expiry.\"\n\
             Return one JSON object containing exactly \"title\" (a short name) and \"phrases\" \
             (1–12 short literal search phrases for relevant clauses). Supply no executable \
             code, file paths, URLs, or other fields."
        )
    }
}

/// Normalizes text case-insensitively and diacritic-insensitively (NFKD + strip combining marks).
fn fold_match_text(input: &str) -> String {
    input
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeClauseHit {
    pub relative_path: String,
    pub citation: String,
    pub passage: String,
    pub matched_phrases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeDocumentMatch {
    pub relative_path: String,
    pub had_text: bool,
    pub hits: Vec<RecipeClauseHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRunResult {
    pub folder_root: PathBuf,
    pub folder_name: String,
    pub recipe_id: String,
    pub recipe_title: String,
    pub phrases: Vec<String>,
    pub total_docs: usize,
    pub matched_docs: usize,
    pub total_hits: usize,
    pub sources: Vec<RecipeDocumentMatch>,
    pub ran_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeComparisonEntry {
    pub citation_index: usize,
    pub relative_path: String,
    pub citation: String,
    pub passage: String,
    pub matched_phrases: Vec<String>,
    pub extracted_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipePhraseCoverage {
    pub phrase: String,
    pub matched_documents: Vec<String>,
    pub missing_documents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeComparisonReport {
    pub recipe_title: String,
    pub folder_name: String,
    pub summary: String,
    pub coverage: Vec<RecipePhraseCoverage>,
    pub missing_clause_docs: Vec<String>,
    pub grounded_findings: Vec<RecipeComparisonEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRecipeBriefPreview {
    pub source_brief: String,
    pub destination: String,
    pub privacy_profile: String,
    pub scrubbed_brief: String,
    pub secrets_scrubbed: usize,
    pub request_prompt: String,
    pub wire_preview_json: String,
    pub zero_library_attached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeReadinessCheckItem {
    pub id: &'static str,
    pub label: &'static str,
    pub ready: bool,
    pub detail: String,
}

#[cfg(windows)]
fn reject_reparse_points_in_service(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt as _;
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp.as_os_str());
        if matches!(comp, std::path::Component::Normal(_))
            && fs::symlink_metadata(&acc).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
        {
            return Err("Approved folder contains a Windows reparse point and was skipped.".into());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn reject_reparse_points_in_service(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn open_recipes_db_readonly(data_dir: &Path) -> Result<Option<Connection>, String> {
    let db_path = data_dir.join(RECIPES_DB_FILE);
    if !db_path.exists() {
        return Ok(None);
    }
    reject_symlink_path(&db_path).map_err(|e| format!("Refusing unsafe recipes database: {e}"))?;
    let db = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Could not open recipes.sqlite3: {e}"))?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| format!("Could not configure recipes.sqlite3 timeout: {e}"))?;
    let has_table: bool = db
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='recipes'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(|e| format!("Could not inspect recipes.sqlite3 schema: {e}"))?
        .unwrap_or(false);
    Ok(has_table.then_some(db))
}

fn open_recipes_db_for_write(data_dir: &Path) -> Result<Connection, String> {
    make_owner_only_dir(data_dir).map_err(|e| format!("Could not create data dir: {e}"))?;
    let db_path = data_dir.join(RECIPES_DB_FILE);
    reject_symlink_path(&db_path).map_err(|e| format!("Refusing unsafe recipes database: {e}"))?;
    let db = Connection::open(&db_path)
        .map_err(|e| format!("Could not open recipes.sqlite3 for writing: {e}"))?;
    let _ = set_owner_only_file_permissions(&db_path);
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| format!("Could not configure recipes.sqlite3 timeout: {e}"))?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS recipes (
             name TEXT PRIMARY KEY,
             document TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("Could not initialize recipes.sqlite3 schema: {e}"))?;
    Ok(db)
}

fn find_matching_recipe_db_keys(
    tx: &rusqlite::Transaction<'_>,
    canonical_id: &str,
) -> Result<Vec<(String, Option<DocumentRecipe>)>, String> {
    let mut stmt = tx
        .prepare("SELECT name, document FROM recipes")
        .map_err(|e| format!("Could not inspect saved recipes: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("Could not read saved recipes: {e}"))?;
    let mut matches = Vec::new();
    for row in rows {
        let (db_key, doc) = row.map_err(|e| format!("Could not read recipe row: {e}"))?;
        let parsed = parse_recipe_row(&doc).ok();
        let key_folded = fold_match_text(db_key.trim());
        let matches_id = db_key == canonical_id
            || key_folded == canonical_id
            || parsed.as_ref().is_some_and(|rec| rec.id == canonical_id);
        if matches_id {
            matches.push((db_key, parsed));
        }
    }
    Ok(matches)
}

fn parse_recipe_row(doc: &str) -> Result<DocumentRecipe, String> {
    let rec: DocumentRecipe =
        serde_json::from_str(doc).map_err(|e| format!("Invalid saved recipe record: {e}"))?;
    DocumentRecipe::validate(&rec.title, rec.phrases)
}

/// Strictly side-effect-free reader for `<data_dir>/recipes.sqlite3`.
/// Always returns the built-in **Renewal Review** recipe first, followed by saved custom recipes.
pub fn list_document_recipes_readonly(data_dir: &Path) -> Result<Vec<DocumentRecipe>, String> {
    let mut recipes = vec![DocumentRecipe::built_in_renewal_review()];
    let Some(db) = open_recipes_db_readonly(data_dir)? else {
        return Ok(recipes);
    };
    let mut stmt = db
        .prepare("SELECT document FROM recipes ORDER BY name ASC")
        .map_err(|e| format!("Could not query recipes.sqlite3: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Could not read recipes.sqlite3 rows: {e}"))?;
    for row in rows {
        let raw = row.map_err(|e| format!("Could not read recipe row: {e}"))?;
        if let Ok(rec) = parse_recipe_row(&raw)
            && rec.id != BUILTIN_RENEWAL_RECIPE_ID
        {
            recipes.push(rec);
        }
    }
    Ok(recipes)
}

/// Creates or updates a validated custom recipe in `<data_dir>/recipes.sqlite3`.
pub fn save_document_recipe(
    data_dir: &Path,
    title: &str,
    phrases: Vec<String>,
    replacing_id: Option<&str>,
) -> Result<DocumentRecipe, String> {
    let recipe = DocumentRecipe::validate(title, phrases)?;
    if recipe.id == BUILTIN_RENEWAL_RECIPE_ID {
        return Err("Choose a name different from the built-in Renewal Review recipe.".into());
    }
    let replacing_folded = replacing_id.map(DocumentRecipe::canonical_id);
    if replacing_folded.as_deref() == Some(BUILTIN_RENEWAL_RECIPE_ID) {
        return Err("The built-in Renewal Review recipe cannot be modified.".into());
    }
    let mut db = open_recipes_db_for_write(data_dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("Could not begin recipe save transaction: {e}"))?;

    let existing_same = find_matching_recipe_db_keys(&tx, &recipe.id)?;
    let is_replacing_same = replacing_folded.as_deref() == Some(recipe.id.as_str());
    if !is_replacing_same
        && existing_same
            .iter()
            .any(|(_, prev)| prev.as_ref() != Some(&recipe))
    {
        return Err("A different saved recipe already uses that name.".into());
    }

    if let Some(old_id) = replacing_folded.as_deref() {
        for (db_key, _) in find_matching_recipe_db_keys(&tx, old_id)? {
            tx.execute("DELETE FROM recipes WHERE name = ?1", params![db_key])
                .map_err(|e| format!("Could not replace prior recipe entry: {e}"))?;
        }
    }
    for (db_key, _) in existing_same {
        if db_key != recipe.id {
            tx.execute("DELETE FROM recipes WHERE name = ?1", params![db_key])
                .map_err(|e| format!("Could not normalize existing recipe key: {e}"))?;
        }
    }

    let wire = StoredRecipeWire {
        title: recipe.title.clone(),
        phrases: recipe.phrases.clone(),
    };
    let doc = serde_json::to_string(&wire)
        .map_err(|e| format!("Could not serialize recipe JSON: {e}"))?;
    tx.execute(
        "INSERT INTO recipes(name, document) VALUES(?1, ?2) \
         ON CONFLICT(name) DO UPDATE SET document = excluded.document",
        params![&recipe.id, &doc],
    )
    .map_err(|e| format!("Could not save recipe to recipes.sqlite3: {e}"))?;
    tx.commit()
        .map_err(|e| format!("Could not commit recipe save transaction: {e}"))?;
    Ok(recipe)
}

/// Deletes a custom recipe from `<data_dir>/recipes.sqlite3`.
pub fn delete_document_recipe(data_dir: &Path, id: &str) -> Result<bool, String> {
    let target = DocumentRecipe::canonical_id(id);
    if target.is_empty() {
        return Ok(false);
    }
    if target == BUILTIN_RENEWAL_RECIPE_ID {
        return Err("The built-in Renewal Review recipe cannot be deleted.".into());
    }
    let mut db = open_recipes_db_for_write(data_dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("Could not begin recipe delete transaction: {e}"))?;
    let matching_keys = find_matching_recipe_db_keys(&tx, &target)?;
    let mut deleted = 0usize;
    for (db_key, _) in matching_keys {
        deleted += tx
            .execute("DELETE FROM recipes WHERE name = ?1", params![db_key])
            .map_err(|e| format!("Could not delete recipe: {e}"))?;
    }
    tx.commit()
        .map_err(|e| format!("Could not commit recipe delete transaction: {e}"))?;
    Ok(deleted > 0)
}

/// Runs a `DocumentRecipe` across an approved collection folder using `LocalFolderRagIndex`.
pub fn run_document_recipe_on_folder(
    folder_root: &Path,
    recipe: &DocumentRecipe,
) -> Result<RecipeRunResult, String> {
    if !folder_root.is_absolute() {
        return Err("Approved collection path must be an absolute directory path.".into());
    }
    reject_symlink_path(folder_root)
        .map_err(|_| "Approved folder contains a symbolic link or parent traversal.".to_owned())?;
    reject_reparse_points_in_service(folder_root)?;
    let meta = fs::symlink_metadata(folder_root).map_err(|_| {
        format!(
            "Approved folder is unavailable ({}).",
            folder_root.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("Approved folder is a symbolic link or not a regular directory.".into());
    }
    let canon = fs::canonicalize(folder_root).map_err(|_| {
        format!(
            "Could not resolve approved folder ({}).",
            folder_root.display()
        )
    })?;
    let mut index = LocalFolderRagIndex::in_memory()
        .map_err(|e: RagError| format!("Could not open local document index: {e}"))?;
    let summary = index
        .add_and_index_folder(&canon)
        .map_err(|e| format!("Could not index approved collection: {e}"))?;
    let docs = index
        .library_documents(&summary.id)
        .map_err(|e| format!("Could not read indexed collection passages: {e}"))?;

    let folded_phrases: Vec<(String, String)> = recipe
        .phrases
        .iter()
        .map(|p| (p.clone(), fold_match_text(p)))
        .collect();
    let mut sources = Vec::with_capacity(docs.len());
    let (mut matched_docs, mut total_hits) = (0usize, 0usize);
    for doc in docs {
        let had_text = !doc.passages.is_empty();
        let mut hits = Vec::new();
        for p in doc.passages {
            let folded_body = fold_match_text(&p.text);
            let matched_phrases: Vec<String> = folded_phrases
                .iter()
                .filter(|(_, fp)| !fp.is_empty() && folded_body.contains(fp.as_str()))
                .map(|(orig, _)| orig.clone())
                .collect();
            if !matched_phrases.is_empty() {
                hits.push(RecipeClauseHit {
                    relative_path: doc.relative_path.clone(),
                    citation: p.citation,
                    passage: p.text,
                    matched_phrases,
                });
            }
        }
        if !hits.is_empty() {
            matched_docs += 1;
            total_hits = total_hits.saturating_add(hits.len());
        }
        sources.push(RecipeDocumentMatch {
            relative_path: doc.relative_path,
            had_text,
            hits,
        });
    }
    let total_docs = sources.len();
    Ok(RecipeRunResult {
        folder_root: canon,
        folder_name: summary.name,
        recipe_id: recipe.id.clone(),
        recipe_title: recipe.title.clone(),
        phrases: recipe.phrases.clone(),
        total_docs,
        matched_docs,
        total_hits,
        sources,
        ran_at: Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
    })
}

fn extract_key_terms_from_passage(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    for (idx, w) in words.iter().enumerate() {
        let cleaned = w.trim_matches([',', '.', ';', ':', '(', ')']);
        if (cleaned.starts_with('$') || cleaned.ends_with('%'))
            && cleaned.chars().any(|c| c.is_ascii_digit())
            && seen.insert(cleaned.to_ascii_lowercase())
        {
            terms.push(cleaned.to_owned());
        } else if cleaned.chars().all(|c| c.is_ascii_digit())
            && !cleaned.is_empty()
            && let Some(next) = words.get(idx + 1)
        {
            let unit = next
                .trim_matches([',', '.', ';', ':', '(', ')'])
                .to_ascii_lowercase();
            if matches!(
                unit.as_str(),
                "day" | "days" | "month" | "months" | "year" | "years" | "week" | "weeks" | "usd"
            ) {
                let phrase = format!("{cleaned} {unit}");
                if seen.insert(phrase.clone()) {
                    terms.push(phrase);
                }
            }
        }
        if terms.len() >= 6 {
            break;
        }
    }
    terms
}

/// Builds a deterministic, grounded cross-document comparison over a `RecipeRunResult`.
pub fn build_recipe_comparison(run: &RecipeRunResult) -> RecipeComparisonReport {
    let mut coverage = Vec::with_capacity(run.phrases.len());
    for phrase in &run.phrases {
        let mut matched_documents = Vec::new();
        let mut missing_documents = Vec::new();
        for src in &run.sources {
            let has_phrase = src.hits.iter().any(|h| h.matched_phrases.contains(phrase));
            if has_phrase {
                matched_documents.push(src.relative_path.clone());
            } else {
                missing_documents.push(src.relative_path.clone());
            }
        }
        coverage.push(RecipePhraseCoverage {
            phrase: phrase.clone(),
            matched_documents,
            missing_documents,
        });
    }
    let missing_clause_docs: Vec<String> = run
        .sources
        .iter()
        .filter(|s| s.hits.is_empty())
        .map(|s| s.relative_path.clone())
        .collect();

    let mut grounded_findings = Vec::new();
    for src in &run.sources {
        for hit in &src.hits {
            grounded_findings.push(RecipeComparisonEntry {
                citation_index: grounded_findings.len() + 1,
                relative_path: hit.relative_path.clone(),
                citation: hit.citation.clone(),
                passage: hit.passage.clone(),
                matched_phrases: hit.matched_phrases.clone(),
                extracted_terms: extract_key_terms_from_passage(&hit.passage),
            });
        }
    }

    let summary = if run.sources.is_empty() {
        format!(
            "No supported documents were indexed in '{}'.",
            run.folder_name
        )
    } else if grounded_findings.is_empty() {
        format!(
            "Checked {} document(s) in '{}' for '{}': 0 matching clauses found.",
            run.total_docs, run.folder_name, run.recipe_title
        )
    } else {
        format!(
            "Compared {} document(s) in '{}' for '{}': {} matching clause(s) across {} \
             document(s); {} document(s) had no matching clause.",
            run.total_docs,
            run.folder_name,
            run.recipe_title,
            run.total_hits,
            run.matched_docs,
            missing_clause_docs.len()
        )
    };

    RecipeComparisonReport {
        recipe_title: run.recipe_title.clone(),
        folder_name: run.folder_name.clone(),
        summary,
        coverage,
        missing_clause_docs,
        grounded_findings,
    }
}

/// Formats a `RecipeRunResult` + optional cross-document comparison as Markdown.
pub fn format_recipe_report_markdown(
    run: &RecipeRunResult,
    comparison: Option<&RecipeComparisonReport>,
) -> String {
    let mut out = format!(
        "# {} — Cloak Local Recipe Report\n\n\
         - **Collection:** {}\n\
         - **Ran at:** {}\n\
         - **Search phrases:** {}\n\
         - **Documents matched:** {} / {} ({} matching clauses)\n\n",
        run.recipe_title,
        run.folder_name,
        run.ran_at,
        run.phrases.join(" · "),
        run.matched_docs,
        run.total_docs,
        run.total_hits
    );
    if let Some(cmp) = comparison {
        out.push_str("## Cross-Document Comparison\n\n");
        out.push_str(&cmp.summary);
        out.push_str("\n\n");
        if !cmp.missing_clause_docs.is_empty() {
            out.push_str("### Documents Missing Matching Clauses\n");
            for doc in &cmp.missing_clause_docs {
                out.push_str(&format!("- `{doc}`\n"));
            }
            out.push('\n');
        }
        if !cmp.grounded_findings.is_empty() {
            out.push_str("### Cited Findings\n");
            for f in &cmp.grounded_findings {
                let terms = if f.extracted_terms.is_empty() {
                    String::new()
                } else {
                    format!(" · Terms: {}", f.extracted_terms.join(", "))
                };
                out.push_str(&format!(
                    "- **[{}]** `{}` (`{}`) — matched: {}{terms}\n",
                    f.citation_index,
                    f.relative_path,
                    f.citation,
                    f.matched_phrases.join(", ")
                ));
            }
            out.push('\n');
        }
    }
    out.push_str("## Matching Passages by Document\n\n");
    for src in &run.sources {
        out.push_str(&format!("### {}\n\n", src.relative_path));
        if src.hits.is_empty() {
            let note = if src.had_text {
                "No matching clause found in indexed passages. Review the original."
            } else {
                "No readable passages. Review the original."
            };
            out.push_str(&format!("_{note}_\n\n"));
        } else {
            for hit in &src.hits {
                out.push_str(&format!(
                    "**{}** (matched: {})\n\n> {}\n\n",
                    hit.citation,
                    hit.matched_phrases.join(", "),
                    hit.passage.replace('\n', "\n> ")
                ));
            }
        }
    }
    out
}

/// Formats a `RecipeRunResult` + optional cross-document comparison as pretty JSON.
pub fn format_recipe_report_json(
    run: &RecipeRunResult,
    comparison: Option<&RecipeComparisonReport>,
) -> Result<String, String> {
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "run": run,
        "comparison": comparison,
    });
    serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("Could not serialize recipe report JSON: {e}"))
}

/// Atomically writes a recipe report with owner-only (`0600`) permissions, refusing symlinks.
pub fn export_recipe_report_atomic(path: &Path, bytes: &[u8]) -> Result<u64, String> {
    reject_symlink_path(path).map_err(|e| format!("Refusing unsafe export path: {e}"))?;
    write_owner_only_atomically(path, bytes)
        .map_err(|e| format!("Could not write recipe report: {e}"))?;
    Ok(bytes.len() as u64)
}

/// Deterministic 100% offline brief -> validated `DocumentRecipe` drafter (zero network egress).
pub fn draft_recipe_locally_from_brief(brief: &str) -> Result<DocumentRecipe, String> {
    let trimmed = brief.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 2_000 {
        return Err("Describe what clauses to find in 1–2,000 characters first.".into());
    }
    let lower = fold_match_text(trimmed);
    let mut phrases: Vec<String> = Vec::new();
    let domain_rules: &[(&[&str], &[&str])] = &[
        (
            &["renew", "evergreen", "roll over", "auto-renew"],
            &[
                "renew",
                "auto-renew",
                "notice of nonrenewal",
                "roll over",
                "extends automatically",
            ],
        ),
        (
            &["notice", "cancel", "deadline", "window"],
            &["written notice", "notice of cancellation", "days prior"],
        ),
        (
            &["rent", "fee", "late fee", "price", "increase"],
            &["monthly rent", "late fee", "price increase", "fee"],
        ),
        (
            &["deductible", "premium", "coverage", "policy"],
            &["deductible", "premium", "coverage limit"],
        ),
        (
            &["terminat", "penalty", "early termination"],
            &["early termination", "termination fee", "terminate"],
        ),
        (
            &["indemnif", "liability", "cap", "damages"],
            &[
                "indemnify",
                "indemnification",
                "limitation of liability",
                "liability cap",
            ],
        ),
        (
            &["confidential", "nda", "non-disclosure", "secret"],
            &["confidential", "non-disclosure", "proprietary information"],
        ),
        (
            &["arbitrat", "governing law", "jurisdiction", "venue"],
            &["arbitration", "governing law", "jurisdiction"],
        ),
    ];
    for (triggers, candidates) in domain_rules {
        if triggers.iter().any(|t| lower.contains(t)) {
            for cand in *candidates {
                if !phrases.iter().any(|p| p.eq_ignore_ascii_case(cand)) {
                    phrases.push((*cand).to_owned());
                }
            }
        }
    }
    if phrases.is_empty() {
        const STOP_WORDS: &str = "find check review search sample fictional across about with that this from into their your \
            clauses clause document documents terms agreement agreements contract contracts policies policy leases lease";
        for seg in trimmed.split([',', ';', '\n']) {
            let candidate = seg
                .split_whitespace()
                .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-'))
                .filter(|w| {
                    w.len() >= 3
                        && !STOP_WORDS
                            .split_ascii_whitespace()
                            .any(|word| w.eq_ignore_ascii_case(word))
                })
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            if !candidate.is_empty() && !phrases.iter().any(|p| p.eq_ignore_ascii_case(&candidate))
            {
                phrases.push(candidate);
            }
            if phrases.len() >= 6 {
                break;
            }
        }
    }
    phrases.truncate(12);
    if phrases.is_empty() {
        return Err(
            "Could not extract search phrases from this brief; add concrete clause terms.".into(),
        );
    }
    let raw_title = trimmed
        .split(['.', '\n', ','])
        .next()
        .unwrap_or("Custom Recipe")
        .trim();
    let short_title: String = raw_title
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect();
    let title = if short_title.is_empty()
        || DocumentRecipe::canonical_id(&short_title) == BUILTIN_RENEWAL_RECIPE_ID
    {
        "Custom Clause Review".into()
    } else {
        short_title
    };
    DocumentRecipe::validate(&title, phrases)
}

/// Preview only a brief that the selected profile permits sending to NEAR.
pub fn prepare_cloud_recipe_brief_preview(
    brief: &str,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<CloudRecipeBriefPreview, String> {
    if offline_session_enforced || !profile.allows_near() {
        return Err("Your privacy settings block NEAR. You can still draft locally.".into());
    }
    let trimmed = brief.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 2_000 {
        return Err("Describe the recipe brief in 1–2,000 characters.".into());
    }
    let kinds: Vec<_> = PrivacyShield::detect_secrets(trimmed)
        .into_iter()
        .map(|hit| hit.kind)
        .collect();
    if !kinds.is_empty() {
        return Err(PrivacyShield::secret_blocked_message(&kinds));
    }
    let (scrubbed_brief, secrets_scrubbed) = PrivacyShield::scrub_secrets(trimmed);
    let request_prompt = DocumentRecipe::drafting_prompt(&scrubbed_brief);
    let wire_payload = serde_json::json!({
        "route": "near",
        "messages": [{ "role": "user", "content": request_prompt }],
        "stream": false,
        "attachments": [],
    });
    Ok(CloudRecipeBriefPreview {
        source_brief: trimmed.to_owned(),
        destination: "NEAR Cloud (reviewed brief only — zero Library files attached)".into(),
        privacy_profile: profile.title().into(),
        scrubbed_brief,
        secrets_scrubbed,
        request_prompt,
        wire_preview_json: format!("{wire_payload:#}"),
        zero_library_attached: true,
    })
}

// ============================================================================
// DesktopService Domain Methods
// ============================================================================

impl DesktopService {
    fn unlocked_generation_for(&self, action: &str) -> Result<u64, String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(format!("Unlock Cloak before {action}."));
        }
        Ok(g.meta.service_generation)
    }

    fn require_unlocked_same_gen(&self, expected: u64) -> Result<(), String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked || g.meta.service_generation != expected {
            return Err(
                "Cloak locked or changed sessions. Try again in an unlocked window.".into(),
            );
        }
        Ok(())
    }

    // --- Encrypted KV Cache Runtime Owner ---

    /// Strictly side-effect-free snapshot of the single KV cache runtime owner.
    pub fn kv_cache_snapshot(&self) -> KvCacheRuntimeSnapshot {
        let slot = kv_slot_for_service(self);
        let in_flight = slot.shred_in_flight.load(Ordering::Acquire);
        let st = lock_slot(&slot.kv);
        snapshot_from_kv_state(&st, in_flight)
    }

    /// Switches requested KV cache persistence (`Sealed` vs. `Ephemeral`) on the single runtime
    /// owner. Never claims `active_mode == Sealed` unless the OS-sealed key actually initialized.
    pub fn kv_cache_set_sealed_persist(
        &self,
        persist: bool,
    ) -> Result<KvCacheRuntimeSnapshot, String> {
        let expected_gen = self.unlocked_generation_for("changing KV cache persistence")?;
        let slot = kv_slot_for_service(self);
        let _op_guard = lock_slot(&slot.kv_op_lock);
        self.require_unlocked_same_gen(expected_gen)?;
        let data_dir = self.data_dir();
        let kv_dir = EncryptedKvCache::default_dir(&data_dir);
        let mode_path = data_dir.join(KV_MODE_FILE);
        reject_symlink_path(&mode_path)
            .map_err(|e| format!("Refusing unsafe KV cache mode path: {e}"))?;
        reject_symlink_path(&kv_dir)
            .map_err(|e| format!("Refusing unsafe KV cache directory: {e}"))?;

        let mode = if persist {
            KvCacheMode::Sealed
        } else {
            KvCacheMode::Ephemeral
        };
        write_owner_only_atomically(&mode_path, mode.as_str().as_bytes())
            .map_err(|e| format!("Could not save KV cache preference: {e}"))?;

        let (next_cache, error) = if persist {
            let previous = {
                let mut st = lock_slot(&slot.kv);
                st.requested_sealed_persist = true;
                st.cache
                    .as_ref()
                    .filter(|_| st.active_mode == KvCacheMode::Ephemeral)
                    .cloned()
            };
            let cache = open_sealed_cache(&data_dir, &kv_dir, previous).inspect_err(|err| {
                let mut st = lock_slot(&slot.kv);
                st.active_mode = KvCacheMode::Ephemeral;
                st.last_error = Some(err.clone());
            })?;
            (Some(cache), None)
        } else {
            let mut cache = lock_slot(&slot.kv).cache.clone();
            let mut error = remove_sealed_kv_key(&data_dir).err();
            let cached = cache.is_some();
            if !cached && kv_dir.is_dir() {
                match open_kv_cache(&kv_dir, KvCacheKeyMode::Ephemeral) {
                    Ok(opened) => cache = Some(opened),
                    Err(err) => {
                        error.get_or_insert(err);
                    }
                }
            }
            if let Some(cache) = &cache {
                let report = cache.shred_all_detailed();
                if report.failed > 0 && error.is_none() {
                    let failed = report.failed;
                    error = report.first_error.or_else(|| {
                        cached.then(|| format!("{failed} KV cache file(s) could not be removed."))
                    });
                }
            }
            (cache, error)
        };
        let mut st = lock_slot(&slot.kv);
        st.requested_sealed_persist = persist;
        st.active_mode = mode;
        st.cache = next_cache;
        st.session_key_generation = st.session_key_generation.saturating_add(1);
        st.last_error = error.clone();
        if let Some(err) = error {
            return Err(err);
        }
        Ok(snapshot_from_kv_state(
            &st,
            slot.shred_in_flight.load(Ordering::Acquire),
        ))
    }

    /// Shreds all encrypted KV cache blobs through the single runtime owner (never a throwaway
    /// `Ephemeral` handle), records honest partial failures, rotates the live session key, and
    /// re-reads real remaining disk entries/bytes.
    pub fn kv_cache_shred_all(&self) -> Result<KvCacheShredOutcome, String> {
        let expected_gen = self.unlocked_generation_for("shredding the encrypted KV cache")?;
        let slot = kv_slot_for_service(self);
        if slot
            .shred_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("Encrypted KV cache shred is already in progress.".into());
        }
        let _in_flight_guard = crate::service::AtomicFlagResetGuard(&slot.shred_in_flight);
        let _op_guard = lock_slot(&slot.kv_op_lock);
        self.require_unlocked_same_gen(expected_gen)?;
        let data_dir = self.data_dir();
        let kv_dir = EncryptedKvCache::default_dir(&data_dir);

        let dir_error = reject_symlink_path(&kv_dir)
            .err()
            .map(|err| format!("kv-cache directory: {err}"));
        let handle = if dir_error.is_some() {
            None
        } else {
            let mut st = lock_slot(&slot.kv);
            if st.cache.is_none()
                && fs::symlink_metadata(&kv_dir)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
            {
                let opened = open_kv_cache(&kv_dir, KvCacheKeyMode::Ephemeral)
                    .map_err(|e| format!("Could not open KV cache directory for shred: {e}"))?;
                st.cache = Some(opened);
            }
            st.cache.clone()
        };

        let mut report = handle.as_ref().map_or_else(
            || ShredReport {
                removed: 0,
                failed: usize::from(dir_error.is_some()),
                remaining_entries: 0,
                remaining_bytes: 0,
                first_error: dir_error,
            },
            |cache| cache.shred_all_detailed(),
        );

        let mut record_failure = |err: String| {
            report.failed = report.failed.saturating_add(1);
            report.first_error.get_or_insert(err);
        };
        if let Err(err) = remove_sealed_kv_key(&data_dir) {
            record_failure(err);
        }
        let mode_path = data_dir.join(KV_MODE_FILE);
        let mode_result = match fs::symlink_metadata(&mode_path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                Err(std::io::Error::other("refusing symlinked preference file."))
            }
            Ok(_) => reject_symlink_path(&mode_path)
                .and_then(|()| write_owner_only_atomically(&mode_path, b"ephemeral")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
        if let Err(err) = mode_result {
            record_failure(format!("kv-cache-mode.txt: {err}"));
        }

        let actual_requested_sealed = read_requested_kv_sealed_readonly(&data_dir);
        let snapshot = {
            let mut st = lock_slot(&slot.kv);
            st.requested_sealed_persist = actual_requested_sealed;
            st.active_mode = KvCacheMode::Ephemeral;
            st.session_key_generation = st.session_key_generation.saturating_add(1);
            st.last_error = report.first_error.clone();
            snapshot_from_kv_state(&st, false)
        };
        Ok(KvCacheShredOutcome { report, snapshot })
    }

    fn local_model_pins(&self) -> OwnerOnlyJournal<Vec<String>> {
        OwnerOnlyJournal::new(self.data_dir().join("pinned-models.json"))
    }

    pub fn pinned_local_model_ids(&self) -> Result<Vec<String>, String> {
        self.unlocked_generation_for("viewing pinned models")?;
        self.local_model_pins()
            .load_read_only()
            .map_err(|e| e.to_string())
    }

    pub fn toggle_pin_local_model(&self, model_id: &str) -> Result<Vec<String>, String> {
        let id = model_id.trim();
        if !cloak_core::models::is_safe_model_id(id) {
            return Err("Invalid model ID.".into());
        }
        self.unlocked_generation_for("pinning a local model")?;
        self.local_model_pins()
            .mutate(|ids| {
                if let Some(index) = ids.iter().position(|pin| pin == id) {
                    ids.remove(index);
                } else {
                    ids.push(id.to_owned());
                }
                Ok(ids.clone())
            })
            .map_err(|e| e.to_string())
    }

    // --- Local Inference Policy ---

    /// Strictly read-only snapshot of the single `LocalInferencePolicy`.
    pub fn local_inference_policy(&self) -> LocalInferencePolicy {
        let slot = kv_slot_for_service(self);
        let mut cached = lock_slot(&slot.inference_policy);
        if let Some(policy) = cached.as_ref() {
            return policy.clone();
        }
        let Ok(policy) = load_inference_policy_readonly(&self.data_dir()) else {
            return LocalInferencePolicy::default();
        };
        *cached = Some(policy.clone());
        policy
    }

    /// Serialized, field-scoped update of `LocalInferencePolicy` (Invariant #3: concurrent
    /// control changes never clobber each other).
    pub fn update_local_inference_policy(
        &self,
        mutate: impl FnOnce(&mut LocalInferencePolicy),
    ) -> Result<LocalInferencePolicy, String> {
        let expected_gen = self.unlocked_generation_for("updating local inference settings")?;
        let slot = kv_slot_for_service(self);
        let _lock = lock_slot(&slot.inference_policy_lock);
        self.require_unlocked_same_gen(expected_gen)?;
        let data_dir = self.data_dir();
        let mut next = load_inference_policy_readonly(&data_dir)?;
        mutate(&mut next);
        self.require_unlocked_same_gen(expected_gen)?;
        save_inference_policy(&data_dir, &next)?;
        *lock_slot(&slot.inference_policy) = Some(next.clone());
        Ok(next)
    }

    /// Applies the active `thinking_budget_tokens` policy onto an OpenAI/Anthropic local payload.
    pub fn apply_local_inference_request_policy(&self, request_json: &[u8]) -> (Vec<u8>, bool) {
        let policy = self.local_inference_policy();
        apply_thinking_budget_to_request(request_json, Some(policy.thinking_budget_tokens))
    }

    /// Applies the active `repetition_guard_enabled` policy onto a local completion reply string.
    pub fn guard_local_completion_text(&self, text: &str) -> RepetitionGuardResult {
        let policy = self.local_inference_policy();
        if policy.repetition_guard_enabled {
            detect_and_trim_repetition_loop(text)
        } else {
            RepetitionGuardResult {
                loop_detected: false,
                cleaned_text: text.to_owned(),
                trimmed_tokens: 0,
                reason: None,
                suggested_presence_penalty: None,
            }
        }
    }

    /// Applies the active `repetition_guard_enabled` policy onto a local JSON completion response.
    pub fn guard_local_completion_json(&self, response_json: &[u8]) -> (Vec<u8>, usize) {
        let policy = self.local_inference_policy();
        if policy.repetition_guard_enabled {
            guard_completion_json_loops(response_json)
        } else {
            (response_json.to_vec(), 0)
        }
    }

    // --- Model Studio Inspector & Persistent Local Imports ---

    /// Strictly offline inspection of a local GGUF file or MLX snapshot directory.
    /// Completely independent of the active Chat conversation.
    pub fn studio_inspect_local_model(
        &self,
        path: &Path,
        is_mlx: bool,
    ) -> Result<ModelArtifact, String> {
        let data_dir = self.data_dir();
        let ram_bytes = host_memory_bytes();
        let free_disk = available_volume_bytes(&data_dir);
        if is_mlx {
            inspect_local_mlx_dir(path, is_apple_silicon_host(), ram_bytes, free_disk)
                .map_err(|e| e.to_string())
        } else {
            inspect_local_gguf_file(path, ram_bytes, free_disk).map_err(|e| e.to_string())
        }
    }

    /// Read the Swarm inventory without opening the coordinator or recovering interrupted jobs.
    pub fn studio_swarm_inventory_readonly(
        &self,
    ) -> Result<(BTreeMap<String, CommittedInstallRecord>, bool), String> {
        let journal =
            cloak_model_share::ModelDistributionCoordinator::read_journal(&self.data_dir())
                .map_err(|e| format!("Could not read installed Swarm models: {e}"))?;
        let worker = cloak_model_share::worker_ipc::resolve_share_worker_binary(
            std::env::current_exe().ok().as_deref(),
        );
        Ok((journal.installs, worker.is_some()))
    }

    /// Refresh the picker without auto-selecting a default in an unrelated empty chat.
    pub fn studio_adopt_swarm_model(&self, install_id: &str) -> Result<AdoptedSwarmModel, String> {
        let session = self.unlocked_generation_for("adopting a Swarm model")?;
        let adopted = self
            .model_share_service()
            .adopt_install_for_local_chat(install_id, false)?;
        let path = Path::new(&adopted.runtime_path);
        reject_symlink_path(path).map_err(|e| e.to_string())?;
        let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
        let info = inspect_imported_model(&path);
        if !info.installed {
            return Err("The adopted model is no longer available on disk.".into());
        }

        // Merge just this row. A full workspace refresh also fills the current empty chat.
        let mut g = lock_slot(&self.inner);
        if g.meta.locked || g.meta.service_generation != session {
            return Err("Model imported. The session changed before selection.".into());
        }
        let wa = &mut g.workspace_agent;
        let model_id = compute_imported_model_key(&wa.imported_local_models, &path);
        let (filename, picker_display_name) = imported_model_labels(&model_id, &path);
        let mut models = wa.cached_local_models.to_vec();
        let running = models.iter().any(|m| m.model_id == model_id && m.running);
        models.retain(|m| m.model_id != model_id);
        let index = models
            .partition_point(|m| m.running || (!running && m.installed && m.runnable_on_host));
        models.insert(
            index,
            LocalPickerModel {
                model_id: model_id.clone(),
                manifest_name: filename.clone(),
                display_name: picker_display_name.clone(),
                engine: info.engine.into(),
                total_bytes: info.total_bytes,
                context_tokens: 0,
                installed: true,
                runnable_on_host: info.runnable_on_host,
                running,
                imported: true,
            },
        );
        wa.imported_local_models.insert(model_id.clone(), path);
        wa.cached_local_models = models.into();
        if info.runnable_on_host || running {
            wa.cached_missing_local_model = false;
        }
        wa.missing_local_model_override = None;
        wa.local_models_refresh_gen = wa.local_models_refresh_gen.saturating_add(1);
        broadcast_workspace_update(&mut g, None);
        Ok(AdoptedSwarmModel {
            install_id: adopted.install_id,
            artifact_id: adopted.artifact.artifact_id,
            model_id,
            filename,
            display_name: adopted.artifact.display_name,
            picker_display_name,
            format: adopted.format,
            runtime_path: adopted.runtime_path,
            total_bytes: info.total_bytes,
            activated: adopted.activated,
        })
    }

    /// Strictly read-only listing of ordinary persisted local model imports.
    pub fn studio_list_imported_models(&self) -> Vec<PersistedImportedModel> {
        load_persisted_imported_models_readonly(&self.data_dir())
    }

    /// Strictly read-only listing of `PinnedArtifactStore` entries (`local-model-pins.json`).
    pub fn studio_list_pinned_artifacts(&self) -> PinnedArtifactStoreData {
        read_pinned_artifacts_readonly(&self.data_dir())
    }

    /// Shared persist-before-insert import helper backing both Model Studio
    /// (`studio_import_local_artifact`) and Chat (`workspace_import_local_model`).
    ///
    /// Enforces `meta.locked`, rejects symlinks (`fs::symlink_metadata` + `reject_symlink_path`),
    /// serializes on `import_lock`, computes the single-source `compute_imported_model_key`,
    /// deduplicates duplicate paths, persists `<data_dir>/imported-local-models.json` atomically
    /// BEFORE inserting into `WorkspaceAgentState::imported_local_models`, and pins in
    /// `PinnedArtifactStore` when artifact metadata is available.
    pub(crate) fn persist_and_register_local_model_import(
        &self,
        raw_path: &Path,
        explicit_artifact: Option<&ModelArtifact>,
        pin_source: &str,
        expected_service_gen: Option<u64>,
    ) -> Result<(PersistedImportedModel, PathBuf), String> {
        let ensure_unlocked_gen =
            |meta: &crate::ledger::ServiceMeta, expected| -> Result<(), String> {
                if meta.locked {
                    return Err("Unlock Cloak before importing a local model.".into());
                }
                if meta.service_generation != expected {
                    return Err("Session changed before local model import completed.".into());
                }
                Ok(())
            };
        let pinned_gen = {
            let g = lock_slot(&self.inner);
            let generation = expected_service_gen.unwrap_or(g.meta.service_generation);
            ensure_unlocked_gen(&g.meta, generation)?;
            generation
        };
        let display = raw_path.display();
        let raw_meta = fs::symlink_metadata(raw_path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("path '{display}' does not exist on disk.")
            } else {
                format!("Local model path '{display}' is unavailable: {e}")
            }
        })?;
        if raw_meta.file_type().is_symlink() || reject_symlink_path(raw_path).is_err() {
            return Err(format!(
                "Refusing symlinked model path '{display}'. Select the real file or directory."
            ));
        }
        let canon = fs::canonicalize(raw_path)
            .map_err(|e| format!("Could not resolve local model path '{display}': {e}"))?;
        let insp = inspect_imported_model(&canon);
        if !insp.installed {
            return Err(format!(
                "'{}' is not a runnable standalone GGUF weights file or MLX snapshot directory.",
                canon.display()
            ));
        }
        let inspected_artifact = if explicit_artifact.is_some() {
            None
        } else if !canon.is_dir() || insp.engine == "llama.cpp" {
            let target = insp.weights_path.as_deref().unwrap_or(&canon);
            Some(self.studio_inspect_local_model(target, false)?)
        } else {
            self.studio_inspect_local_model(&canon, true).ok()
        };
        let artifact = explicit_artifact.or(inspected_artifact.as_ref());

        let slot = kv_slot_for_service(self);
        let _import_guard = lock_slot(&slot.import_lock);
        let (data_dir, ro_dir) = {
            let g = self.inner.lock().expect("service lock");
            ensure_unlocked_gen(&g.meta, pinned_gen)?;
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
            (dir, g.readonly_host_dir.clone())
        };
        let mut persisted = load_persisted_imported_models_checked(&data_dir)?;
        // Resolve persisted & read-only host entries strictly off-lock so disk I/O never
        // blocks `ServiceInner` and new imports never shadow same-named `readonly_host_dir` keys.
        let mut disk_known: Vec<(String, PathBuf)> = persisted
            .iter()
            .filter(|item| !item.model_id.trim().is_empty())
            .map(|item| {
                let p = fs::canonicalize(&item.path).unwrap_or_else(|_| PathBuf::from(&item.path));
                (item.model_id.clone(), p)
            })
            .collect();
        if let Some(ro) = ro_dir.as_deref().filter(|ro| *ro != data_dir.as_path()) {
            for item in load_valid_adopted_local_models_readonly(ro) {
                if !item.model_id.trim().is_empty() {
                    disk_known.push((item.model_id, item.file_path));
                }
            }
        }
        let model_id = {
            let g = self.inner.lock().expect("service lock");
            ensure_unlocked_gen(&g.meta, pinned_gen)?;
            let mut known = g.workspace_agent.imported_local_models.clone();
            for (id, p) in disk_known {
                known.entry(id).or_insert(p);
            }
            compute_imported_model_key(&known, &canon)
        };

        let files = artifact.map(|art| art.files.as_slice()).unwrap_or_default();
        let summed: u64 = files.iter().filter_map(|f| f.size_bytes).sum();
        let gguf = artifact.and_then(|art| art.gguf_metadata.as_ref());
        let mlx = artifact.and_then(|art| art.mlx_metadata.as_ref());
        let entry = PersistedImportedModel {
            model_id: model_id.clone(),
            artifact_id: artifact.map(|art| art.artifact_id.clone()),
            display_name: artifact
                .map(|art| art.display_name.clone())
                .unwrap_or_else(|| imported_model_labels(&model_id, &canon).1),
            path: canon.to_string_lossy().into_owned(),
            format: match artifact.map(|art| &art.format) {
                Some(ArtifactFormat::Gguf) => "gguf",
                Some(ArtifactFormat::MlxSnapshot) => "mlx",
                None if canon.is_dir() => "mlx",
                None => "gguf",
            }
            .into(),
            architecture: gguf
                .and_then(|m| m.architecture.clone())
                .or_else(|| mlx.and_then(|m| m.model_type.clone())),
            quant_label: artifact
                .and_then(|art| art.tensor_encoding.as_ref())
                .map(|e| e.canonical_tag()),
            context_length: gguf
                .and_then(|m| m.context_length)
                .or_else(|| mlx.and_then(|m| m.max_position_embeddings)),
            total_bytes: import_size(summed, insp.total_bytes),
            sha256: files
                .iter()
                .find(|f| f.role == "weights" || f.role == "shard")
                .and_then(|f| f.sha256.clone())
                .or_else(|| files.iter().find_map(|f| f.sha256.clone())),
            compatibility: artifact
                .map_or_else(|| "Imported".into(), |art| art.compatibility.label().into()),
            imported_at: Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
        };

        // Persist to disk FIRST so a disk/symlink failure never pollutes live in-memory state.
        // Deduplicate paths before re-checking lock/generation so canonicalization I/O does not
        // widen the window right before `save_persisted_imported_models`.
        persisted.retain(|m| {
            m.model_id != model_id
                && Path::new(&m.path) != canon
                && fs::canonicalize(&m.path).ok().as_deref() != Some(canon.as_path())
        });
        persisted.push(entry.clone());
        {
            let g = lock_slot(&self.inner);
            ensure_unlocked_gen(&g.meta, pinned_gen)?;
        }
        save_persisted_imported_models(&data_dir, &persisted)?;

        {
            let mut g = self.inner.lock().expect("service lock");
            let agent = &mut g.workspace_agent;
            agent.imported_local_models.insert(model_id, canon.clone());
            agent.missing_local_model_override = None;
            agent.local_models_refresh_gen = agent.local_models_refresh_gen.saturating_add(1);
        }
        if let Some(art) = artifact
            && let Err(err) = open_pin_store(&data_dir)
                .and_then(|mut store| pin_artifact(&mut store, art.clone(), pin_source))
        {
            self.refresh_local_models_off_lock();
            return Err(format!(
                "Imported the model, but could not pin its metadata: {err}"
            ));
        }
        Ok((entry, canon))
    }

    /// Explicitly imports and pins an inspected local GGUF/MLX artifact into:
    /// 1. `<data_dir>/imported-local-models.json` (`0600` atomic, survives restart)
    /// 2. `<data_dir>/local-model-pins.json` (`PinnedArtifactStore`)
    /// 3. Live `WorkspaceAgentState::imported_local_models` + off-lock picker cache
    ///
    /// Strictly independent of the active Chat conversation (never modifies `active_thread`).
    pub fn studio_import_local_artifact(
        &self,
        artifact: &ModelArtifact,
    ) -> Result<PersistedImportedModel, String> {
        if let CompatibilityVerdict::Unsupported { reason } = &artifact.compatibility {
            return Err(format!("Cannot import incompatible model: {reason}"));
        }
        let raw_path = match &artifact.provenance {
            ArtifactProvenance::LocalFile { path } => PathBuf::from(path),
            ArtifactProvenance::HuggingFace { .. } => {
                return Err(
                    "Remote Hugging Face metadata has no local weights on disk; pin metadata \
                     only or download first."
                        .into(),
                );
            }
        };
        let (entry, _) = self.persist_and_register_local_model_import(
            &raw_path,
            Some(artifact),
            "studio-import",
            None,
        )?;
        let _ = self.workspace_refresh_local_models();
        Ok(entry)
    }

    /// Pins remote Hugging Face metadata into `PinnedArtifactStore` without claiming local files
    /// are installed or verified on disk.
    pub fn studio_pin_remote_artifact(
        &self,
        mut artifact: ModelArtifact,
    ) -> Result<PinnedArtifactStoreData, String> {
        self.unlocked_generation_for("pinning Hugging Face metadata")?;
        if let CompatibilityVerdict::Unsupported { reason } = &artifact.compatibility {
            return Err(format!("Cannot pin unsupported repository: {reason}"));
        }
        let slot = kv_slot_for_service(self);
        let _import_guard = lock_slot(&slot.import_lock);
        artifact.files_verified = false;
        artifact.local_dir = None;
        let data_dir = self.data_dir();
        let mut store = open_pin_store(&data_dir)?;
        pin_artifact(&mut store, artifact, "hf-metadata-pin")?;
        Ok(store.data)
    }

    /// Removes an ordinary imported local model pin from `<data_dir>/imported-local-models.json`,
    /// `PinnedArtifactStore`, and live `WorkspaceAgentState` (original files stay untouched).
    pub fn studio_remove_imported_model(&self, model_id: &str) -> Result<bool, String> {
        self.unlocked_generation_for("removing an imported model pin")?;
        let slot = kv_slot_for_service(self);
        let _import_guard = lock_slot(&slot.import_lock);
        let persisted = load_persisted_imported_models_checked(&self.data_dir())?;
        self.studio_remove_imported_model_locked(model_id, persisted)
    }

    fn studio_remove_imported_model_locked(
        &self,
        model_id: &str,
        mut persisted: Vec<PersistedImportedModel>,
    ) -> Result<bool, String> {
        let data_dir = self.data_dir();
        let existing = persisted.iter().find(|m| m.model_id == model_id);
        let artifact_id = existing.and_then(|entry| entry.artifact_id.clone());
        let removed_from_file = existing.is_some();
        if removed_from_file {
            persisted.retain(|m| m.model_id != model_id);
            save_persisted_imported_models(&data_dir, &persisted)?;
        }
        let removed_from_mem = {
            let mut g = self.inner.lock().expect("service lock");
            let agent = &mut g.workspace_agent;
            let had = agent.imported_local_models.remove(model_id).is_some();
            if had {
                agent.local_models_refresh_gen = agent.local_models_refresh_gen.saturating_add(1);
            }
            had
        };
        if removed_from_file || removed_from_mem {
            let _ = self.workspace_refresh_local_models();
        }
        if let Some(id) = artifact_id {
            remove_pin(&data_dir, &id).map_err(|err| {
                format!(
                    "Removed the imported model, but could not remove its pinned metadata: {err}"
                )
            })?;
        }
        Ok(removed_from_file || removed_from_mem)
    }

    /// Removes a metadata-only or local pin from `PinnedArtifactStore`.
    pub fn studio_remove_pinned_artifact(&self, artifact_id: &str) -> Result<bool, String> {
        self.unlocked_generation_for("removing a pinned artifact")?;
        let slot = kv_slot_for_service(self);
        let _import_guard = lock_slot(&slot.import_lock);
        let data_dir = self.data_dir();
        let persisted = load_persisted_imported_models_checked(&data_dir)?;
        if let Some(id) = persisted
            .iter()
            .find(|m| m.artifact_id.as_deref() == Some(artifact_id))
            .map(|m| m.model_id.clone())
        {
            return self.studio_remove_imported_model_locked(&id, persisted);
        }
        remove_pin(&data_dir, artifact_id)
    }

    // --- Real Secrets & SSH Broker Lifecycle ---

    fn broker_snapshot_after(
        &self,
        action: impl FnOnce(&mut SecretsBrokerSlot),
    ) -> SecretsBrokerRuntimeSnapshot {
        let slot = kv_slot_for_service(self);
        let mut guard = lock_slot(&slot.secrets_broker);
        if let Some(live) = guard.as_mut() {
            action(live);
            return snapshot_from_broker(
                &live.broker,
                live.tunnel.remote_host(),
                live.tunnel.snapshot_state(),
                live.last_error.clone(),
            );
        }
        let data_dir = self.data_dir();
        let stopped = broker_for_data_dir(&data_dir, Arc::new(|_, _| (false, "stopped".into())));
        let remote_host =
            secrets_broker_ops::load_remote_host_readonly(&data_dir.join("secrets-broker.json"));
        snapshot_from_broker(&stopped, remote_host, BrokerTunnelState::stopped(), None)
    }

    fn update_broker(
        &self,
        expected_gen: u64,
        action: impl FnOnce(&mut SecretsBrokerSlot) -> Result<(), String>,
    ) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let slot = kv_slot_for_service(self);
        let mut guard = lock_slot(&slot.secrets_broker);
        self.require_unlocked_same_gen(expected_gen)?;
        let data_dir = self.data_dir();
        let base_dir = broker_base_dir_for_data_dir(&data_dir);
        if guard.as_ref().is_none_or(|s| s.broker.base_dir != base_dir) {
            *guard = Some(SecretsBrokerSlot {
                broker: build_secrets_broker(self, &data_dir),
                tunnel: Arc::new(BrokerTunnelHandle::new(&data_dir)),
                last_error: None,
            });
        }
        let live = guard.as_mut().expect("broker initialized");
        action(live)?;
        live.last_error = None;
        Ok(snapshot_from_broker(
            &live.broker,
            live.tunnel.remote_host(),
            live.tunnel.snapshot_state(),
            None,
        ))
    }

    fn require_remote_broker_posture(&self, action: &str) -> Result<u64, String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(format!("Unlock Cloak before {action}."));
        }
        if g.meta.offline_session_enforced {
            return Err(format!(
                "{action} is disabled while Offline Session is enabled."
            ));
        }
        if !wire_to_profile(&g.meta.security_profile).allows_cloud_integrations() {
            return Err(format!(
                "{action} requires Private cloud in Settings -> General."
            ));
        }
        Ok(g.meta.service_generation)
    }

    /// Strictly read-only status snapshot of the real `SecretsBroker` instance.
    pub fn secrets_broker_snapshot(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|_| {})
    }

    /// Starts the real owner-only `SecretsBroker` on `secrets.sock` and `agent.sock`.
    /// Refuses while locked, in `LocalOnly`, or in `OfflineSession`.
    pub fn secrets_broker_start(&self) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let expected_gen = {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked {
                return Err("Unlock Cloak before starting the Secrets & SSH Broker.".into());
            }
            if g.meta.offline_session_enforced {
                return Err(
                    "Offline Session is enforced: Secrets & SSH Broker sockets remain stopped."
                        .into(),
                );
            }
            if wire_to_profile(&g.meta.security_profile) == SecurityProfile::LocalOnly {
                return Err(
                    "Local only keeps Secrets & SSH Broker sockets stopped. Switch to Anonymous \
                     cloud or Private cloud to start owner-only broker sockets."
                        .into(),
                );
            }
            g.meta.service_generation
        };

        self.update_broker(expected_gen, |live| {
            let rh = live.tunnel.remote_host();
            let host_label = if rh.is_empty() {
                "local-desktop"
            } else {
                rh.as_str()
            };
            if let Err(err) = live.broker.start(host_label) {
                live.last_error = Some(err.clone());
                return Err(format!("Could not bind Secrets & SSH Broker sockets: {err}"));
            }
            secrets_broker_ops::link_local_compat(&user_home_dir(), &live.broker);
            // Re-check live posture AFTER bind to close TOCTOU races with concurrent Lock /
            // LocalOnly / OfflineSession teardown.
            let allowed = {
                let g = self.inner.lock().expect("service lock");
                g.meta.service_generation == expected_gen && broker_allowed(&g.meta)
            };
            if !allowed {
                live.tunnel.stop();
                live.broker.stop();
                return Err(
                    "Cloak stopped the Secrets & SSH Broker because the session or privacy settings changed."
                        .into(),
                );
            }
            spawn_broker_lifecycle_watchdog(
                Arc::downgrade(&self.inner),
                Arc::downgrade(&live.broker),
                Arc::downgrade(&live.tunnel),
            );
            Ok(())
        })
    }

    /// Stops the real `SecretsBroker`, active reverse SSH tunnel, and timed approvals.
    pub fn secrets_broker_stop(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|live| {
            live.tunnel.stop();
            live.broker.stop();
            live.last_error = None;
        })
    }

    /// Revokes all active timed SSH and 1Password approvals immediately on the live broker.
    pub fn secrets_broker_revoke_all(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|live| {
            live.broker.revoke_all_approvals();
        })
    }

    /// Revokes a single timed SSH approval by ID.
    pub fn secrets_broker_revoke_approval(&self, id: &str) -> SecretsBrokerRuntimeSnapshot {
        let trimmed = id.trim().to_owned();
        self.broker_snapshot_after(|live| {
            let _ = live.broker.revoke_approval(&trimmed);
        })
    }

    /// Saves policy fields (`host_label`, `allowed_vaults`, `ssh_keys`, `git_signing_only`,
    /// `approval_cache_seconds`, `ssh_approval_max_minutes`) and revokes active approvals.
    pub fn secrets_broker_save_policy(
        &self,
        update: SecretsBrokerPolicyUpdate,
    ) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let expected_gen = self.unlocked_generation_for("saving Secrets & SSH Broker policy")?;
        self.update_broker(expected_gen, |live| {
            let (existing, _) = broker_policy(&live.broker);
            let mut policy = if existing.error.is_some() {
                SecretsBrokerPolicy::starter("local-desktop")
            } else {
                existing
            };
            let label = update.host_label.trim();
            policy.host_label = if label.is_empty() {
                "local-desktop".into()
            } else {
                label.chars().take(40).collect()
            };
            policy.allowed_vaults = dedup_clean_list(&update.allowed_vaults);
            policy.ssh_keys = dedup_clean_list(&update.ssh_keys);
            policy
                .key_settings
                .retain(|k, _| policy.ssh_keys.contains(k));
            for key in &policy.ssh_keys {
                policy
                    .key_settings
                    .entry(key.clone())
                    .or_insert_with(KeySetting::default)
                    .git_signing_only = update.git_signing_only;
            }
            policy.approval_cache_seconds = update.approval_cache_seconds.min(86_400) as f64;
            policy.ssh_approval_max_minutes = update.ssh_approval_max_minutes.min(480);
            policy.error = None;
            live.broker
                .save_policy(&policy)
                .map_err(|e| format!("Could not save broker policy.json: {e}"))?;
            Ok(())
        })
    }

    /// Updates `git_signing_only` across every configured SSH key in `policy.json` via
    /// `SecretsBroker::save_policy` (which automatically revokes active timed approvals).
    /// Refuses while locked or when `policy.ssh_keys` has no configured keys (never writes a
    /// phantom `"default"` key that `SecretsBroker` ignores).
    pub fn secrets_broker_set_git_signing_only(
        &self,
        enabled: bool,
    ) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let expected_gen = self.unlocked_generation_for("updating Secrets & SSH Broker policy")?;
        self.update_broker(expected_gen, |live| {
            let (mut policy, _) = broker_policy(&live.broker);
            if let Some(err) = policy.error.as_ref() {
                return Err(format!("Cannot update malformed policy.json: {err}"));
            }
            if policy.ssh_keys.is_empty() {
                return Err(
                    "No SSH keys are configured in broker policy.json (all SSH keys are blocked by \
                     default). Add SSH key names below before toggling Git Signing Only."
                        .into(),
                );
            }
            for key in &policy.ssh_keys {
                policy
                    .key_settings
                    .entry(key.clone())
                    .or_default()
                    .git_signing_only = enabled;
            }
            live.broker
                .save_policy(&policy)
                .map_err(|e| format!("Could not save broker policy.json: {e}"))?;
            Ok(())
        })
    }

    /// Installs `op-remote` and `git-ssh-sign` into `~/.local/bin` and links `~/.op-broker`
    /// sockets on Unix.
    pub fn secrets_broker_install_local_cli(
        &self,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.unlocked_generation_for("installing local broker CLI scripts")?;
        let mut message = String::new();
        let snap = self.update_broker(expected_gen, |live| {
            message = secrets_broker_ops::install_local_cli(&user_home_dir(), &live.broker)?;
            Ok(())
        })?;
        Ok((snap, message))
    }

    /// Installs `op-remote`, `git-ssh-sign`, and the `op` symlink on a remote SSH host alias.
    pub fn secrets_broker_install_remote_cli(
        &self,
        host: &str,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.require_remote_broker_posture("Remote host CLI install")?;
        let host = secrets_broker_ops::validate_ssh_host(host)?;
        let upstream = self.secrets_broker_snapshot().upstream_agent_path;
        let msg = self
            .runtime_bridge()
            .block_on(secrets_broker_ops::run_remote_cli_install(
                host.clone(),
                upstream,
            ))?;
        let live_gen = self.require_remote_broker_posture("Remote host CLI install")?;
        if live_gen != expected_gen {
            return Err("Session changed during remote host CLI install.".into());
        }
        let snap = self.update_broker(expected_gen, |live| {
            live.tunnel.set_remote_host(&host);
            Ok(())
        })?;
        Ok((snap, msg))
    }

    /// Starts a supervised reverse SSH `-R` tunnel forwarding `secrets.sock` and `agent.sock`
    /// to `<host>:~/.op-broker/`. Requires `PrivateCloud` and starts the local broker if stopped.
    pub fn secrets_broker_start_tunnel(
        &self,
        host: &str,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.require_remote_broker_posture("Remote SSH tunnels")?;
        let host = secrets_broker_ops::validate_ssh_host(host)?;
        let handle = self.runtime_bridge().handle();
        let snap = self.update_broker(expected_gen, |live| {
            live.tunnel.set_remote_host(&host);
            if !live.broker.is_running() {
                if let Err(err) = live.broker.start(&host) {
                    live.last_error = Some(err.clone());
                    return Err(format!("Could not bind Secrets & SSH Broker sockets: {err}"));
                }
                secrets_broker_ops::link_local_compat(&user_home_dir(), &live.broker);
            }
            live.tunnel.start(
                &handle,
                host.clone(),
                live.broker.secrets_socket_path().to_string_lossy().into_owned(),
                live.broker.agent_socket_path().to_string_lossy().into_owned(),
                live.broker.upstream_agent_path.clone(),
            );
            let allowed = {
                let g = self.inner.lock().expect("service lock");
                g.meta.service_generation == expected_gen && remote_tunnel_allowed(&g.meta)
            };
            if !allowed {
                live.tunnel.stop();
                return Err(
                    "Cloak stopped the remote SSH tunnel because session or privacy settings changed."
                        .into(),
                );
            }
            spawn_broker_lifecycle_watchdog(
                Arc::downgrade(&self.inner),
                Arc::downgrade(&live.broker),
                Arc::downgrade(&live.tunnel),
            );
            Ok(())
        })?;
        Ok((snap, format!("Connecting reverse SSH tunnel to {host}…")))
    }

    /// Stops any active reverse SSH `-R` tunnel while leaving local broker sockets intact.
    pub fn secrets_broker_stop_tunnel(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|live| {
            live.tunnel.stop();
        })
    }

    /// Scans an `ssh-ed25519` host key via `ssh-keyscan` and pins it into broker `known_hosts`.
    pub fn secrets_broker_add_known_host(
        &self,
        alias: &str,
        address: &str,
        port: Option<u16>,
        replace: bool,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let alias = secrets_broker_ops::validate_known_host_alias(alias)?;
        let address = secrets_broker_ops::validate_known_host_address(address)?;
        let expected_gen = if secrets_broker_ops::is_loopback_address(&address) {
            self.unlocked_generation_for("pinning loopback SSH host key")?
        } else {
            self.require_remote_broker_posture("Scanning remote SSH host keys")?
        };
        if let Some(p) = port
            && p == 0
        {
            return Err("Enter a valid TCP port between 1 and 65535.".into());
        }
        let existing = self.secrets_broker_snapshot().known_hosts;
        if !replace && existing.iter().any(|h| h.all_names.contains(&alias)) {
            return Err(format!(
                "'{alias}' is already pinned. Remove it first to re-pin."
            ));
        }
        let (line, fingerprint) =
            self.runtime_bridge()
                .block_on(secrets_broker_ops::run_ssh_keyscan_ed25519(
                    alias.clone(),
                    address,
                    port,
                ))?;
        let snap = self.update_broker(expected_gen, |live| {
            live.broker
                .add_known_host_line(&alias, &line, replace)
                .map_err(|e| format!("Could not update known_hosts: {e}"))?;
            Ok(())
        })?;
        Ok((
            snap,
            format!("Pinned {alias} ({fingerprint}). Verify this fingerprint against the host."),
        ))
    }

    /// Removes a pinned alias from the broker's `known_hosts`.
    pub fn secrets_broker_remove_known_host(
        &self,
        alias: &str,
    ) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let expected_gen = self.unlocked_generation_for("removing a pinned SSH host")?;
        let alias = alias.trim().to_owned();
        if alias.is_empty() {
            return Err("Missing host alias to remove.".into());
        }
        self.update_broker(expected_gen, |live| {
            live.broker
                .remove_known_host(&alias)
                .map_err(|e| format!("Could not update known_hosts: {e}"))?;
            Ok(())
        })
    }

    /// Unconditionally stops remote SSH tunnels on Lock / `OfflineSession` / non-`PrivateCloud`,
    /// and stops local broker sockets on Lock / `LocalOnly` / `OfflineSession`.
    /// Returns `true` if a live broker stopped.
    pub fn secrets_broker_enforce_policy_or_lock(
        &self,
        locked: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> bool {
        let stop_tunnel =
            locked || offline_session_enforced || !profile.allows_cloud_integrations();
        let stop_broker =
            locked || offline_session_enforced || profile == SecurityProfile::LocalOnly;
        if !stop_tunnel && !stop_broker {
            return false;
        }
        let slot = kv_slot_for_service(self);
        let mut guard = lock_slot(&slot.secrets_broker);
        let Some(live) = guard.as_mut() else {
            return false;
        };
        if stop_tunnel {
            live.tunnel.stop();
        }
        if !stop_broker {
            return false;
        }
        let was_running = live.broker.is_running();
        live.broker.stop();
        was_running
    }

    // --- 0.11.5 Document-Recipe Shelf (`recipes.sqlite3`) ---

    fn recipe_policy(&self) -> Result<((u64, u64, String), CloakConfig), String> {
        let cfg = self
            .door_spend_sink()
            .ok_or("Gateway unavailable.")?
            .config();
        let g = self.lock_inner();
        if g.meta.locked
            || g.meta.apps_paused
            || g.meta.offline_session_enforced
            || !wire_to_profile(&g.meta.security_profile).allows_near()
            || !cfg.effective_security_profile().allows_near()
            || cfg.door_paused
            || cfg.default_route != DoorRoute::Near
        {
            return Err("Resume Cloak and select NEAR before reviewing a cloud brief.".into());
        }
        let (generation, epoch) = (g.meta.service_generation, g.meta.policy_epoch);
        drop(g);
        let stamp = sha256_hex(&serde_json::to_vec(&cfg).map_err(|e| e.to_string())?);
        Ok(((generation, epoch, stamp), cfg))
    }

    pub fn recipes_review(&self, brief: &str) -> Result<(Uuid, Vec<u8>), String> {
        let (policy, cfg) = self.recipe_policy()?;
        let preview = prepare_cloud_recipe_brief_preview(
            brief,
            cfg.security_profile(),
            cfg.offline_session_enforced,
        )?;
        let model = cfg
            .chat_models
            .get(&DoorRoute::Near)
            .map_or(cloak_door::DEFAULT_NEAR_MODEL, String::as_str);
        let body = serde_json::json!({
            "model": model,
            "messages": [{"role": "user", "content": preview.request_prompt}],
            "stream": false,
        });
        let mut aliases = RedactionMap::new();
        let protected = PrivacyShield::protect_request_json(
            body.to_string().as_bytes(),
            &mut aliases,
            &cfg.privacy_shield_policy(),
        )
        .map_err(|e| e.to_string())?;
        let id = Uuid::new_v4();
        *lock_slot(&kv_slot_for_service(self).recipe_review) = Some(RecipeReview {
            id,
            brief: preview.source_brief,
            policy,
            wire: protected.data.clone(),
            aliases,
        });
        Ok((id, protected.data))
    }

    pub async fn recipes_send(
        &self,
        id: Uuid,
        brief: &str,
        upstream: &dyn cloak_door::UpstreamAdapter,
    ) -> Result<DocumentRecipe, String> {
        let review = lock_slot(&kv_slot_for_service(self).recipe_review)
            .take_if(|r| r.id == id)
            .ok_or("Review the current brief first.")?;
        if review.brief != brief.trim() || review.policy != self.recipe_policy()?.0 {
            return Err("The brief or settings changed. Review again.".into());
        }
        let reply = upstream
            .complete(DoorRoute::Near, review.wire, "recipe")
            .await
            .map_err(|e| e.message)?;
        if review.policy != self.recipe_policy()?.0 {
            return Err("Settings changed while drafting.".into());
        }
        let (reply, _) = PrivacyShield::restore_completion_json(&reply, &review.aliases);
        let value: serde_json::Value =
            serde_json::from_slice(&reply).map_err(|_| "Invalid reply.")?;
        let draft = value["choices"][0]["message"]["content"]
            .as_str()
            .map(str::trim);
        let text = draft
            .filter(|s| s.len() <= 12_000)
            .ok_or("Missing or oversized draft.")?;
        let recipe: StoredRecipeWire = serde_json::from_str(text).map_err(|_| "Invalid recipe.")?;
        DocumentRecipe::validate(&recipe.title, recipe.phrases)
    }

    pub fn recipes_list(&self) -> Result<Vec<DocumentRecipe>, String> {
        list_document_recipes_readonly(&self.data_dir())
    }

    pub fn recipes_save(
        &self,
        title: &str,
        phrases: Vec<String>,
        replacing_id: Option<&str>,
    ) -> Result<DocumentRecipe, String> {
        self.unlocked_generation_for("saving a recipe")?;
        save_document_recipe(&self.data_dir(), title, phrases, replacing_id)
    }

    pub fn recipes_delete(&self, id: &str) -> Result<bool, String> {
        self.unlocked_generation_for("deleting a recipe")?;
        delete_document_recipe(&self.data_dir(), id)
    }
}
