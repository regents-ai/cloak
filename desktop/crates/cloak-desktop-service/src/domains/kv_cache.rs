//! Authoritative runtime owner for encrypted KV prefix cache, `LocalInferencePolicy`, persistent
//! user-imported local model pins, owner-only `SecretsBroker` socket lifecycle, and the `0.11.5`
//! Document-Recipe shelf (`recipes.sqlite3`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::darkbloom_mcp::{LoopbackHttpLimits, loopback_http_request_raw};
use cloak_core::encrypted_kv_cache::{
    DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode, ShredReport,
};
use cloak_core::integration_kit::TypedStore;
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
    AGENT_INSTRUCTIONS_SNIPPET, ApproverFn, SecretsBroker, SecretsBrokerApprovalSnapshot,
    SecretsBrokerAuditEntry, SecretsBrokerKnownHost, SecretsBrokerPolicy, StateChangeFn,
    resolve_op_path,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    FileAccess, SecretStore, make_owner_only_dir, open_verified_regular_file,
    read_bounded_regular_file_if_present, reject_symlink_path, remove_verified_file,
    write_owner_only_atomically,
};
use cloak_door::ManagedLlamaRuntime;
use cloak_platform::OwnerPresenceAuth;
use rand::RngCore;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::domains::host_fs_ops::{
    inspect_approved_folder_safe, inspect_kv_cache_readonly, open_owner_sqlite, with_immediate_tx,
};
use crate::domains::local_runtime::parse_numeric_loopback;
use crate::domains::model_share::{
    AdoptedLocalModelEntry, AdoptedSwarmModel, CommittedInstallRecord, available_volume_bytes,
    compute_imported_model_key, load_valid_adopted_local_models_readonly,
};
use crate::domains::secrets_broker_ops::{
    self, BrokerTunnelHandle, BrokerTunnelState, SecretsBrokerPolicyUpdate,
};
use crate::domains::types::{DrainOutcome, ServiceEventKind};
use crate::domains::workspace_agent::catalog::LocalPickerModel;
use crate::domains::workspace_agent::runtime::{
    ImportedModelInspection, imported_model_labels, inspect_imported_model,
};
use crate::domains::workspace_agent::sha256_hex;
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update, wire_to_profile};

const KV_MODE_FILE: &str = "kv-cache-mode.txt";
const KV_SEALED_KEY_FILE: &str = "kv-cache.key.sealed";
const KV_SLOT_STAGE_DIR: &str = "kv-cache-stage";
const MAX_SEALED_KEY_BYTES: u64 = 16 * 1024;
const MAX_KV_SLOT_BLOB_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SLOT_HTTP_BODY_BYTES: usize = 64 * 1024;
const SLOT_HTTP_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
const SLOT_HTTP_IO_TIMEOUT: Duration = Duration::from_secs(8);
const SLOT_HTTP_READ_SLICE: Duration = Duration::from_millis(250);
const KV_SLOT_MIN_SAVE_CHARS: usize = 1_500;
const KV_SEALED_KEY_AAD: &[u8] = b"regents-cloak/kv-cache-key/v1";
const INFERENCE_POLICY_FILE: &str = "local-inference-policy.json";
const IMPORTED_MODELS_FILE: &str = "imported-local-models.json";
const MAX_IMPORTED_MODELS_BYTES: u64 = 16 * 1024 * 1024;
const RECIPES_DB_FILE: &str = "recipes.sqlite3";

// Per-DesktopService isolated runtime registry

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveLlamaSlot {
    base_url: String,
    thread_id: String,
    model_id: String,
}

struct KvCacheOwnerState {
    data_dir: PathBuf,
    requested_sealed_persist: bool,
    active_mode: KvCacheMode,
    cache: Option<Arc<EncryptedKvCache>>,
    session_key_generation: u64,
    active_llama_slot: Option<ActiveLlamaSlot>,
    last_error: Option<String>,
}

struct SecretsBrokerSlot {
    broker: Arc<SecretsBroker>,
    tunnel: Arc<BrokerTunnelHandle>,
    last_error: Option<String>,
}

impl SecretsBrokerSlot {
    fn snapshot(&self) -> SecretsBrokerRuntimeSnapshot {
        snapshot_from_broker(
            &self.broker,
            self.tunnel.remote_host(),
            self.tunnel.snapshot_state(),
            self.last_error.clone(),
        )
    }
}

impl Drop for SecretsBrokerSlot {
    fn drop(&mut self) {
        self.tunnel.stop();
        self.broker.stop();
    }
}

struct ServiceKvSlot {
    // Lock order: slot_io_lock -> kv_op_lock -> kv (release kv before disk/HTTP/OS keystore).
    kv: Mutex<KvCacheOwnerState>,
    kv_op_lock: Mutex<()>,
    slot_io_lock: Mutex<()>,
    shred_in_flight: AtomicBool,
    inference_policy_lock: Mutex<()>,
    inference_policy: Mutex<Option<LocalInferencePolicy>>,
    import_lock: Mutex<()>,
    secrets_broker: Mutex<Option<SecretsBrokerSlot>>,
    broker_watchdog_active: AtomicBool,
    broker_watchdog_notify: Arc<Notify>,
}

impl Drop for ServiceKvSlot {
    fn drop(&mut self) {
        let data_dir = lock_slot(&self.kv).data_dir.clone();
        shred_kv_staging_dir(&data_dir);
    }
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
    let requested = read_requested_kv_sealed_readonly(&svc.data_dir());
    SERVICE_KV_SLOTS.get_or_init(svc, |data_dir| {
        Arc::new(ServiceKvSlot {
            kv: Mutex::new(KvCacheOwnerState {
                data_dir: data_dir.to_path_buf(),
                requested_sealed_persist: requested,
                active_mode: KvCacheMode::Ephemeral,
                cache: None,
                session_key_generation: 1,
                active_llama_slot: None,
                last_error: None,
            }),
            kv_op_lock: Mutex::new(()),
            slot_io_lock: Mutex::new(()),
            shred_in_flight: AtomicBool::new(false),
            inference_policy_lock: Mutex::new(()),
            inference_policy: Mutex::new(None),
            import_lock: Mutex::new(()),
            secrets_broker: Mutex::new(None),
            broker_watchdog_active: AtomicBool::new(false),
            broker_watchdog_notify: Arc::new(Notify::new()),
        })
    })
}

// 1. Encrypted KV Cache Runtime Owner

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvCacheShredOutcome {
    pub report: ShredReport,
    pub snapshot: KvCacheRuntimeSnapshot,
}

fn read_requested_kv_sealed_readonly(data_dir: &Path) -> bool {
    let mode_path = data_dir.join(KV_MODE_FILE);
    reject_symlink_path(&mode_path).is_ok()
        && read_bounded_regular_file_if_present(&mode_path, 64, "KV cache mode")
            .ok()
            .flatten()
            .and_then(|raw| String::from_utf8(raw).ok())
            .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("sealed"))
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
        return plain
            .try_into()
            .map_err(|_| "Sealed KV cache key has invalid length; shred to re-initialize.".into());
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

fn remove_sealed_kv_key(data_dir: &Path) -> Result<(), String> {
    let key_path = data_dir.join(KV_SEALED_KEY_FILE);
    let Some(mut file) =
        open_verified_regular_file(&key_path, FileAccess::WriteForRemoval, "sealed cache key")
            .map_err(|e| format!("Could not open the sealed cache key for removal: {e}"))?
    else {
        return Ok(());
    };
    let len = file
        .metadata()
        .map_err(|e| format!("Could not inspect the sealed cache key: {e}"))?
        .len()
        .min(MAX_SEALED_KEY_BYTES) as usize;
    file.write_all(&vec![0; len])
        .map_err(|e| format!("Could not clear the sealed cache key: {e}"))?;
    remove_verified_file(&key_path, file)
        .map_err(|e| format!("Could not remove the sealed cache key: {e}"))
}

/// Private owner-only (`0700`) staging directory used transiently with `llama-server --slot-save-path`.
pub fn kv_slot_staging_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(KV_SLOT_STAGE_DIR)
}

fn shred_verified_staging_file(path: &Path) {
    let Ok(Some(mut file)) =
        open_verified_regular_file(path, FileAccess::WriteForRemoval, "KV slot staging file")
    else {
        return;
    };
    if let Ok(meta) = file.metadata() {
        let zeros = vec![0u8; 64 * 1024];
        let mut remaining = meta.len().min(MAX_KV_SLOT_BLOB_BYTES);
        while remaining > 0 {
            let chunk = (remaining as usize).min(zeros.len());
            if file.write_all(&zeros[..chunk]).is_err() {
                break;
            }
            remaining -= chunk as u64;
        }
        let _ = file.flush();
    }
    let _ = remove_verified_file(path, file);
}

fn shred_kv_staging_dir(data_dir: &Path) {
    let dir = kv_slot_staging_dir(data_dir);
    if reject_symlink_path(&dir).is_err() {
        return;
    }
    let Ok(rd) = fs::read_dir(&dir) else { return };
    for entry in rd.flatten().take(256) {
        shred_verified_staging_file(&entry.path());
    }
}

struct StagingFileShredGuard(PathBuf);

impl Drop for StagingFileShredGuard {
    fn drop(&mut self) {
        shred_verified_staging_file(&self.0);
    }
}

#[derive(Clone, Copy)]
enum SlotHttpAction {
    Save,
    Restore,
}

impl SlotHttpAction {
    const fn path(self) -> &'static str {
        match self {
            Self::Save => "/slots/0?action=save",
            Self::Restore => "/slots/0?action=restore",
        }
    }
}

#[derive(Clone, Copy)]
enum SlotLockMode {
    Blocking,
    TryNonBlocking,
}

struct LlamaSlotTarget<'a> {
    base_url: &'a str,
    staging_dir: &'a Path,
    thread_id: &'a str,
    model_id: &'a str,
}

fn is_safe_slot_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 96
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !name.contains("..")
}

fn llama_slot_http_post(
    base_url: &str,
    action: SlotHttpAction,
    filename: &str,
    cancel: Option<&AtomicBool>,
) -> Result<bool, String> {
    if !is_safe_slot_filename(filename) {
        return Err("Refusing unsafe KV slot staging filename.".into());
    }
    let (addr, _) = parse_numeric_loopback(base_url)
        .ok_or_else(|| "Refusing non-loopback KV slot endpoint.".to_owned())?;
    let body = serde_json::to_vec(&serde_json::json!({ "filename": filename }))
        .map_err(|e| format!("Could not encode KV slot request: {e}"))?;
    let limits = LoopbackHttpLimits {
        max_header_bytes: 16 * 1024,
        max_body_bytes: MAX_SLOT_HTTP_BODY_BYTES,
        connect_timeout: SLOT_HTTP_CONNECT_TIMEOUT,
        read_slice: SLOT_HTTP_READ_SLICE,
        reject_redirects: true,
        deadline: Instant::now() + SLOT_HTTP_IO_TIMEOUT,
    };
    let resp = loopback_http_request_raw(
        addr,
        "POST",
        action.path(),
        &[("Accept", "application/json")],
        &body,
        limits,
        cancel,
    )
    .map_err(|e| format!("Loopback KV slot request failed: {e:?}"))?;
    Ok((200..300).contains(&resp.status))
}

fn check_kv_slot_allowed_weak(
    inner: &Weak<Mutex<ServiceInner>>,
    expected_gen: Option<u64>,
) -> Result<u64, String> {
    let arc = inner
        .upgrade()
        .ok_or_else(|| "Cloak desktop service stopped.".to_owned())?;
    let g = lock_slot(&arc);
    if g.meta.locked {
        return Err("Unlock Cloak before accessing the encrypted KV cache.".into());
    }
    if g.fixture_mode || g.workspace_agent.paranoid_mode {
        return Err("Encrypted KV slot swap is disabled in this mode.".into());
    }
    if let Some(exp) = expected_gen
        && g.meta.service_generation != exp
    {
        return Err("Cloak session changed during KV slot operation.".into());
    }
    Ok(g.meta.service_generation)
}

fn verify_staging_dir_matches(data_dir: &Path, staging_dir: &Path) -> Result<PathBuf, String> {
    let expected = kv_slot_staging_dir(data_dir);
    reject_symlink_path(&expected)
        .map_err(|e| format!("Refusing symlink KV staging directory: {e}"))?;
    reject_symlink_path(staging_dir)
        .map_err(|e| format!("Refusing symlink KV staging directory: {e}"))?;
    make_owner_only_dir(&expected)
        .map_err(|e| format!("Could not prepare KV staging directory: {e}"))?;
    let canon_expected = fs::canonicalize(&expected)
        .map_err(|e| format!("Could not resolve KV staging directory: {e}"))?;
    let canon_provided = fs::canonicalize(staging_dir)
        .map_err(|e| format!("Could not resolve provided KV staging directory: {e}"))?;
    if canon_expected != canon_provided {
        return Err("Provided KV slot staging path does not match Cloak's staging dir.".into());
    }
    Ok(canon_expected)
}

fn ensure_open_kv_cache_in_slot(
    inner: &Weak<Mutex<ServiceInner>>,
    slot: &ServiceKvSlot,
    data_dir: &Path,
    expected_gen: u64,
) -> Result<(Arc<EncryptedKvCache>, u64), String> {
    if slot.shred_in_flight.load(Ordering::Acquire) {
        return Err("Encrypted KV cache shred is in progress.".into());
    }
    let _op_guard = lock_slot(&slot.kv_op_lock);
    check_kv_slot_allowed_weak(inner, Some(expected_gen))?;
    if slot.shred_in_flight.load(Ordering::Acquire) {
        return Err("Encrypted KV cache shred is in progress.".into());
    }
    let requested_sealed = {
        let st = lock_slot(&slot.kv);
        if let Some(cache) = &st.cache {
            return Ok((Arc::clone(cache), st.session_key_generation));
        }
        st.requested_sealed_persist
    };
    let kv_dir = EncryptedKvCache::default_dir(data_dir);
    reject_symlink_path(&kv_dir).map_err(|e| format!("Refusing symlink KV cache dir: {e}"))?;
    let (opened, mode) = if requested_sealed {
        let key = load_or_create_sealed_kv_key(data_dir)?;
        let cache = open_kv_cache(&kv_dir, KvCacheKeyMode::Sealed(key))?;
        (cache, KvCacheMode::Sealed)
    } else {
        let cache = open_kv_cache(&kv_dir, KvCacheKeyMode::Ephemeral)?;
        (cache, KvCacheMode::Ephemeral)
    };
    let mut st = lock_slot(&slot.kv);
    st.cache = Some(Arc::clone(&opened));
    st.active_mode = mode;
    st.last_error = None;
    Ok((opened, st.session_key_generation))
}

fn save_llama_slot_inner(
    inner: &Weak<Mutex<ServiceInner>>,
    slot: &ServiceKvSlot,
    data_dir: &Path,
    target: &LlamaSlotTarget<'_>,
    cancel: Option<&AtomicBool>,
    lock_mode: SlotLockMode,
) -> Result<bool, String> {
    if target.thread_id.trim().is_empty() || target.model_id.trim().is_empty() {
        return Ok(false);
    }
    let expected_gen = check_kv_slot_allowed_weak(inner, None)?;
    let canon_stage = verify_staging_dir_matches(data_dir, target.staging_dir)?;
    let _io_guard = match lock_mode {
        SlotLockMode::Blocking => lock_slot(&slot.slot_io_lock),
        SlotLockMode::TryNonBlocking => match slot.slot_io_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Ok(false),
        },
    };
    let (cache, key_gen) = ensure_open_kv_cache_in_slot(inner, slot, data_dir, expected_gen)?;
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Ok(false);
    }
    let file_name = format!("slot-{}.bin", Uuid::new_v4().simple());
    let guard = StagingFileShredGuard(canon_stage.join(&file_name));
    if !llama_slot_http_post(target.base_url, SlotHttpAction::Save, &file_name, cancel)? {
        return Ok(false);
    }
    let raw_opt = read_bounded_regular_file_if_present(
        &guard.0,
        MAX_KV_SLOT_BLOB_BYTES,
        "KV slot staging file",
    )
    .map_err(|e| format!("Could not read staged KV slot: {e}"))?;
    drop(guard);
    let Some(raw) = raw_opt.filter(|b| !b.is_empty()) else {
        return Ok(false);
    };
    let plaintext = Zeroizing::new(raw);
    check_kv_slot_allowed_weak(inner, Some(expected_gen))?;
    if slot.shred_in_flight.load(Ordering::Acquire)
        || lock_slot(&slot.kv).session_key_generation != key_gen
    {
        return Ok(false);
    }
    let ns = format!("llama-slot-v1:{}", target.model_id);
    cache
        .put(&ns, target.thread_id.as_bytes(), &plaintext)
        .map_err(|e| e.to_string())?;
    lock_slot(&slot.kv).active_llama_slot = Some(ActiveLlamaSlot {
        base_url: target.base_url.to_owned(),
        thread_id: target.thread_id.to_owned(),
        model_id: target.model_id.to_owned(),
    });
    Ok(true)
}

fn is_active_llama_slot(
    slot: &ServiceKvSlot,
    base_url: &str,
    thread_id: &str,
    model_id: &str,
) -> bool {
    lock_slot(&slot.kv)
        .active_llama_slot
        .as_ref()
        .is_some_and(|a| {
            a.base_url == base_url && a.thread_id == thread_id && a.model_id == model_id
        })
}

fn restore_llama_slot_inner(
    inner: &Weak<Mutex<ServiceInner>>,
    slot: &ServiceKvSlot,
    data_dir: &Path,
    target: &LlamaSlotTarget<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, String> {
    if target.thread_id.trim().is_empty() || target.model_id.trim().is_empty() {
        return Ok(false);
    }
    let expected_gen = check_kv_slot_allowed_weak(inner, None)?;
    if is_active_llama_slot(slot, target.base_url, target.thread_id, target.model_id) {
        return Ok(false);
    }
    let canon_stage = verify_staging_dir_matches(data_dir, target.staging_dir)?;
    let _io_guard = lock_slot(&slot.slot_io_lock);
    if is_active_llama_slot(slot, target.base_url, target.thread_id, target.model_id) {
        return Ok(false);
    }
    let (cache, key_gen) = ensure_open_kv_cache_in_slot(inner, slot, data_dir, expected_gen)?;
    let ns = format!("llama-slot-v1:{}", target.model_id);
    let Some(raw) = cache
        .get(&ns, target.thread_id.as_bytes())
        .map_err(|e| e.to_string())?
    else {
        return Ok(false);
    };
    let plaintext = Zeroizing::new(raw);
    if plaintext.is_empty() || (plaintext.len() as u64) > MAX_KV_SLOT_BLOB_BYTES {
        return Ok(false);
    }
    check_kv_slot_allowed_weak(inner, Some(expected_gen))?;
    if slot.shred_in_flight.load(Ordering::Acquire)
        || lock_slot(&slot.kv).session_key_generation != key_gen
        || cancel.is_some_and(|c| c.load(Ordering::Acquire))
    {
        return Ok(false);
    }
    let file_name = format!("slot-{}.bin", Uuid::new_v4().simple());
    let guard = StagingFileShredGuard(canon_stage.join(&file_name));
    write_owner_only_atomically(&guard.0, &plaintext)
        .map_err(|e| format!("Could not stage decrypted KV slot: {e}"))?;
    drop(plaintext);
    let restored =
        llama_slot_http_post(target.base_url, SlotHttpAction::Restore, &file_name, cancel)?;
    drop(guard);
    if restored {
        lock_slot(&slot.kv).active_llama_slot = Some(ActiveLlamaSlot {
            base_url: target.base_url.to_owned(),
            thread_id: target.thread_id.to_owned(),
            model_id: target.model_id.to_owned(),
        });
    }
    Ok(restored)
}

fn snapshot_from_kv_state(st: &KvCacheOwnerState, shred_in_flight: bool) -> KvCacheRuntimeSnapshot {
    let (directory, active_mode, entry_count, used_bytes, max_bytes) =
        if let Some(cache) = &st.cache {
            let live = cache.status();
            let mode = if live.mode == "sealed" {
                KvCacheMode::Sealed
            } else {
                KvCacheMode::Ephemeral
            };
            (
                live.directory,
                mode,
                live.entry_count,
                live.used_bytes,
                live.max_bytes,
            )
        } else {
            let dir = EncryptedKvCache::default_dir(&st.data_dir);
            let (count, bytes) = if reject_symlink_path(&dir).is_ok() {
                inspect_kv_cache_readonly(&st.data_dir)
            } else {
                (0, 0)
            };
            (
                dir.to_string_lossy().into_owned(),
                st.active_mode,
                count,
                bytes,
                DEFAULT_KV_CACHE_MAX_BYTES,
            )
        };
    KvCacheRuntimeSnapshot {
        directory,
        requested_sealed_persist: st.requested_sealed_persist,
        active_mode,
        entry_count,
        used_bytes,
        max_bytes,
        session_key_generation: st.session_key_generation,
        shred_in_flight,
        last_error: st.last_error.clone(),
    }
}

// 2. Local Inference Policy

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInferencePolicy {
    pub thinking_budget_tokens: u32,
    pub repetition_guard_enabled: bool,
    pub speculative_mode: LocalSpeculativeStrategy,
    pub lora_unfiltered_enabled: bool,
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

fn inference_policy_store(data_dir: &Path) -> TypedStore<LocalInferencePolicy> {
    TypedStore::with_max_bytes(data_dir.join(INFERENCE_POLICY_FILE), 64 * 1024)
}

// 3. Persistent Ordinary User-Imported Local Model Pins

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

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedImportedModelsFile {
    #[serde(default = "schema_v1")]
    version: u32,
    models: Vec<PersistedImportedModel>,
}

const fn schema_v1() -> u32 {
    1
}

/// Strictly side-effect-free loader for `<data_dir>/imported-local-models.json`.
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
    let payload = PersistedImportedModelsFile {
        version: 1,
        models: models.to_vec(),
    };
    TypedStore::with_max_bytes(
        data_dir.join(IMPORTED_MODELS_FILE),
        MAX_IMPORTED_MODELS_BYTES,
    )
    .save_atomic(&payload)
    .map_err(|e| format!("Could not save imported model list: {e}"))
}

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
            size_bytes: if item.total_bytes > 0 {
                item.total_bytes
            } else {
                insp.total_bytes
            },
            sha256: item.sha256,
        });
    }
    entries
}

fn open_pin_store(data_dir: &Path) -> Result<PinnedArtifactStore, String> {
    reject_symlink_path(&PinnedArtifactStore::default_path(data_dir))
        .map_err(|e| format!("Could not access pinned models: {e}"))?;
    Ok(PinnedArtifactStore::open(data_dir))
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

fn validate_local_model_path(
    raw_path: &Path,
) -> Result<(PathBuf, ImportedModelInspection), String> {
    let display = raw_path.display();
    let meta = fs::symlink_metadata(raw_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("path '{display}' does not exist on disk.")
        } else {
            format!("Local model path '{display}' is unavailable: {e}")
        }
    })?;
    if meta.file_type().is_symlink() || reject_symlink_path(raw_path).is_err() {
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
    Ok((canon, insp))
}

// 4. Real Secrets & SSH Broker Runtime Snapshot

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

fn user_home_dir() -> PathBuf {
    cloak_core::storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn broker_socket_dir_for_data_dir(data_dir: &Path) -> Option<PathBuf> {
    let preferred = data_dir.join("op-broker");
    if preferred.join("secrets.sock.tmp.9999999").as_os_str().len() < 96 {
        return None;
    }
    let tag = &sha256_hex(data_dir.to_string_lossy().as_bytes())[..12];
    #[cfg(unix)]
    let suffix = {
        use std::os::unix::fs::MetadataExt as _;
        let uid = fs::metadata(data_dir)
            .or_else(|_| fs::metadata(std::env::temp_dir()))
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

fn dedup_clean_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if !out.iter().any(|existing| existing == item) {
            out.push(item.to_owned());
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
        let mut g = lock_slot(&arc);
        let denied = if g.meta.locked {
            Some("Cloak session is locked.")
        } else if g.fixture_mode {
            Some("Fixture mode blocks live 1Password/SSH secret approvals.")
        } else if g.meta.offline_session_enforced {
            Some("Offline Session blocks broker approvals.")
        } else if wire_to_profile(&g.meta.security_profile) == SecurityProfile::LocalOnly {
            Some("Local only blocks broker approvals.")
        } else if g.os_auth_in_progress {
            Some("Owner authentication is already in progress.")
        } else {
            None
        };
        if let Some(msg) = denied {
            return (false, msg.into());
        }
        g.os_auth_in_progress = true;
        (g.meta.service_generation, g.presence_lock_epoch)
    };
    let mut guard = WeakAuthFlagGuard {
        svc_weak: Weak::clone(svc_weak),
        armed: true,
    };
    let nonce = Uuid::new_v4().to_string();
    let auth_res = owner_presence_auth.verify_presence_evidence(
        &owner_principal_id.to_string(),
        device_id,
        reason,
        live_gen,
        &nonce,
    );
    guard.armed = false;
    let Some(arc_after) = svc_weak.upgrade() else {
        return (false, "Cloak desktop service stopped.".into());
    };
    let mut g = lock_slot(&arc_after);
    g.os_auth_in_progress = false;
    if !broker_allowed(&g.meta, false) {
        return (
            false,
            "Cloak posture locked or tightened during approval.".into(),
        );
    }
    match auth_res {
        Ok(p)
            if p.verified
                && p.auth_generation == g.meta.service_generation
                && g.presence_lock_epoch == start_lock_epoch
                && p.nonce == nonce =>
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

fn broker_for_data_dir(
    data_dir: &Path,
    approver: ApproverFn,
    on_state_change: Option<StateChangeFn>,
) -> SecretsBroker {
    let mut broker = SecretsBroker::new(&user_home_dir(), approver, on_state_change);
    broker.base_dir = data_dir.join("op-broker");
    broker.socket_dir = broker_socket_dir_for_data_dir(data_dir);
    broker
}

fn broker_posture_allowed(
    locked: bool,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    require_remote: bool,
) -> bool {
    !locked
        && !offline_session_enforced
        && if require_remote {
            profile.allows_cloud_integrations()
        } else {
            profile != SecurityProfile::LocalOnly
        }
}

fn broker_allowed(meta: &crate::ledger::ServiceMeta, require_remote: bool) -> bool {
    broker_posture_allowed(
        meta.locked,
        wire_to_profile(&meta.security_profile),
        meta.offline_session_enforced,
        require_remote,
    )
}

struct BrokerWatchdogGuard {
    svc_weak: Weak<Mutex<ServiceInner>>,
    slot_weak: Weak<ServiceKvSlot>,
    armed: bool,
}

impl Drop for BrokerWatchdogGuard {
    fn drop(&mut self) {
        let Some(slot) = self.slot_weak.upgrade() else {
            return;
        };
        if self.armed {
            slot.broker_watchdog_active.store(false, Ordering::Release);
        }
        if self.svc_weak.strong_count() == 0 {
            if let Some((b, t)) = broker_handles(&slot) {
                t.stop();
                b.stop();
            }
            SERVICE_KV_SLOTS.prune();
        }
    }
}

fn broker_handles(slot: &ServiceKvSlot) -> Option<(Arc<SecretsBroker>, Arc<BrokerTunnelHandle>)> {
    lock_slot(&slot.secrets_broker)
        .as_ref()
        .map(|live| (Arc::clone(&live.broker), Arc::clone(&live.tunnel)))
}

fn ensure_broker_lifecycle_watchdog(svc: &DesktopService, slot: &Arc<ServiceKvSlot>) {
    let claim = |s: &ServiceKvSlot| {
        s.broker_watchdog_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    };
    if !claim(slot) {
        slot.broker_watchdog_notify.notify_one();
        return;
    }
    let sub = svc.subscribe(8);
    let wakeup_rx = lock_slot(&sub).wakeup_receiver();
    let (svc_weak, slot_weak) = (Arc::downgrade(&svc.inner), Arc::downgrade(slot));
    let notify = Arc::clone(&slot.broker_watchdog_notify);
    svc.runtime_bridge().handle().spawn(async move {
        let mut guard = BrokerWatchdogGuard {
            svc_weak: Weak::clone(&svc_weak),
            slot_weak: Weak::clone(&slot_weak),
            armed: true,
        };
        let mut check_posture = true;
        while let Some(slot) = slot_weak.upgrade() {
            let handles = broker_handles(&slot);
            if !handles
                .as_ref()
                .is_some_and(|(b, t)| b.is_running() || t.is_active())
            {
                slot.broker_watchdog_active.store(false, Ordering::Release);
                if broker_handles(&slot).is_some_and(|(b, t)| b.is_running() || t.is_active())
                    && claim(&slot)
                {
                    check_posture = true;
                    continue;
                }
                guard.armed = false;
                break;
            }
            if check_posture && let Some((ref broker, ref tunnel)) = handles {
                let (allow_broker, allow_remote) = svc_weak
                    .upgrade()
                    .map(|arc| {
                        let g = lock_slot(&arc);
                        let ok = !g.door_gateway.is_hard_suspended();
                        (
                            ok && broker_allowed(&g.meta, false),
                            ok && broker_allowed(&g.meta, true),
                        )
                    })
                    .unwrap_or((false, false));
                if !allow_remote && tunnel.is_active() {
                    tunnel.stop();
                }
                if !allow_broker {
                    tunnel.stop();
                    broker.stop();
                    break;
                }
            }
            drop(handles);
            drop(slot);
            check_posture = tokio::select! {
                res = wakeup_rx.recv() => res.is_err() || {
                    while wakeup_rx.try_recv().is_ok() {}
                    let mut s = lock_slot(&sub);
                    match s.drain_events() {
                        DrainOutcome::Events(evs) => evs.iter().any(|e| matches!(
                            e.kind,
                            ServiceEventKind::LifecycleChanged { .. }
                                | ServiceEventKind::SnapshotResync { .. }
                        )),
                        DrainOutcome::ResyncNeeded { .. } => {
                            s.apply_snapshot_resync(u64::MAX);
                            let _ = s.drain_events();
                            true
                        }
                    }
                },
                _ = notify.notified() => true,
            };
        }
        drop(wakeup_rx);
        drop(sub);
        if let Some(arc) = svc_weak.upgrade() {
            lock_slot(&arc)
                .subscribers
                .retain(|s| Arc::strong_count(s) > 1);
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

fn apply_git_signing_and_save(
    broker: &SecretsBroker,
    policy: &mut SecretsBrokerPolicy,
    enabled: bool,
) -> Result<(), String> {
    for key in &policy.ssh_keys {
        policy
            .key_settings
            .entry(key.clone())
            .or_default()
            .git_signing_only = enabled;
    }
    broker
        .save_policy(policy)
        .map_err(|e| format!("Could not save broker policy.json: {e}"))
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
    let git_signing_only = !policy.ssh_keys.is_empty()
        && policy.ssh_keys.iter().all(|k| {
            policy
                .key_settings
                .get(k)
                .is_some_and(|ks| ks.git_signing_only)
        });
    SecretsBrokerRuntimeSnapshot {
        is_running: running,
        pid: running.then(std::process::id),
        base_dir: broker.base_dir.to_string_lossy().into_owned(),
        secrets_socket_path: broker.secrets_socket_path().to_string_lossy().into_owned(),
        agent_socket_path: broker.agent_socket_path().to_string_lossy().into_owned(),
        op_cli_path: resolve_op_path(&policy.op_path),
        upstream_agent_available: Path::new(&broker.upstream_agent_path).exists(),
        upstream_agent_path: broker.upstream_agent_path.clone(),
        known_hosts_path: broker.known_hosts_path().to_string_lossy().into_owned(),
        known_hosts_count: known_hosts.len(),
        configured_ssh_keys_count: policy.ssh_keys.len(),
        policy_present,
        policy_error: policy.error.clone(),
        git_signing_only,
        active_approvals: if running && policy_present {
            broker.active_timed_approvals_for_policy(&policy)
        } else {
            Vec::new()
        },
        recent_audit: if broker.audit_path().is_file() {
            broker.recent_audit_entries(12)
        } else {
            Vec::new()
        },
        last_error,
        host_label: policy.host_label,
        allowed_vaults: policy.allowed_vaults,
        ssh_keys: policy.ssh_keys,
        approval_cache_seconds: policy.approval_cache_seconds.max(0.0).round() as u64,
        ssh_approval_max_minutes: policy.ssh_approval_max_minutes,
        local_cli_installed: secrets_broker_ops::local_cli_installed(&user_home_dir()),
        remote_host,
        tunnel_state: tunnel_state.state,
        tunnel_host: tunnel_state.host,
        tunnel_detail: tunnel_state.detail,
        known_hosts,
        agent_instructions_snippet: AGENT_INSTRUCTIONS_SNIPPET.into(),
    }
}

// 5. 0.11.5 Document-Recipe Shelf (`recipes.sqlite3`), Matcher & Reports

pub const BUILTIN_RENEWAL_RECIPE_ID: &str = "renewal review";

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

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRecipeWire {
    title: String,
    phrases: Vec<String>,
}

impl DocumentRecipe {
    pub fn built_in_renewal_review() -> Self {
        Self {
            id: BUILTIN_RENEWAL_RECIPE_ID.into(),
            title: "Renewal Review".into(),
            phrases: [
                "renew",
                "notice of nonrenewal",
                "roll over",
                "rolls over",
                "extends automatically",
                "automatically extends",
                "successive terms",
                "notice of cancellation",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            built_in: true,
        }
    }

    pub fn canonical_id(title: &str) -> String {
        fold_match_text(title.trim())
    }

    pub fn validate(title: &str, phrases: Vec<String>) -> Result<Self, String> {
        let valid_text = |s: &str, max: usize| {
            !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
        };
        let clean_title = title.trim();
        if !valid_text(clean_title, 80) {
            return Err("Use a recipe title (1–80 characters, no control characters).".into());
        }
        let (mut seen, mut clean_phrases) = (BTreeSet::new(), Vec::new());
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
            if seen.insert(fold_match_text(trimmed)) {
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

fn fold_match_text(input: &str) -> String {
    input
        .nfkd()
        .filter(|&ch| {
            !matches!(
                ch as u32,
                0x0300..=0x036F
                    | 0x1AB0..=0x1AFF
                    | 0x1DC0..=0x1DFF
                    | 0x20D0..=0x20FF
                    | 0xFE20..=0xFE2F
            )
        })
        .flat_map(char::to_lowercase)
        .collect()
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

const RECIPES_INIT_SQL: &str = "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; \
     PRAGMA secure_delete = ON; \
     CREATE TABLE IF NOT EXISTS recipes (name TEXT PRIMARY KEY, document TEXT NOT NULL);";

fn with_recipes_tx<T>(
    data_dir: &Path,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    with_immediate_tx(&data_dir.join(RECIPES_DB_FILE), RECIPES_INIT_SQL, |e| e, f)
}

fn query_all_recipes(db: &Connection) -> Result<Vec<(String, String)>, String> {
    let mut stmt = db
        .prepare("SELECT name, document FROM recipes ORDER BY name ASC")
        .map_err(|e| format!("Could not query recipes.sqlite3: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("Could not read recipes.sqlite3 rows: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("Could not read recipe row: {e}"))
}

fn find_matching_recipe_db_keys(
    tx: &rusqlite::Transaction<'_>,
    canonical_id: &str,
) -> Result<Vec<(String, Option<DocumentRecipe>)>, String> {
    Ok(query_all_recipes(tx)?
        .into_iter()
        .filter_map(|(db_key, doc)| {
            let parsed = parse_recipe_row(&doc).ok();
            (db_key == canonical_id
                || fold_match_text(db_key.trim()) == canonical_id
                || parsed.as_ref().is_some_and(|rec| rec.id == canonical_id))
            .then_some((db_key, parsed))
        })
        .collect())
}

fn delete_recipe_keys(
    tx: &rusqlite::Transaction<'_>,
    keys: impl IntoIterator<Item = String>,
    err_prefix: &str,
) -> Result<usize, String> {
    let mut deleted = 0usize;
    for db_key in keys {
        deleted += tx
            .execute("DELETE FROM recipes WHERE name = ?1", params![db_key])
            .map_err(|e| format!("{err_prefix}: {e}"))?;
    }
    Ok(deleted)
}

fn parse_recipe_row(doc: &str) -> Result<DocumentRecipe, String> {
    let rec: DocumentRecipe =
        serde_json::from_str(doc).map_err(|e| format!("Invalid saved recipe record: {e}"))?;
    DocumentRecipe::validate(&rec.title, rec.phrases)
}

pub fn list_document_recipes_readonly(data_dir: &Path) -> Result<Vec<DocumentRecipe>, String> {
    let mut recipes = vec![DocumentRecipe::built_in_renewal_review()];
    let Some(db) = open_owner_sqlite(
        &data_dir.join(RECIPES_DB_FILE),
        false,
        RECIPES_INIT_SQL,
        "recipes",
    )?
    else {
        return Ok(recipes);
    };
    for (_, raw) in query_all_recipes(&db)? {
        if let Ok(rec) = parse_recipe_row(&raw)
            && rec.id != BUILTIN_RENEWAL_RECIPE_ID
        {
            recipes.push(rec);
        }
    }
    Ok(recipes)
}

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
    with_recipes_tx(data_dir, |tx| {
        let existing_same = find_matching_recipe_db_keys(tx, &recipe.id)?;
        if replacing_folded.as_deref() != Some(recipe.id.as_str())
            && existing_same
                .iter()
                .any(|(_, prev)| prev.as_ref() != Some(&recipe))
        {
            return Err("A different saved recipe already uses that name.".into());
        }
        let mut to_delete: Vec<String> = existing_same
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| k != &recipe.id)
            .collect();
        if let Some(old_id) = replacing_folded.as_deref() {
            to_delete.extend(
                find_matching_recipe_db_keys(tx, old_id)?
                    .into_iter()
                    .map(|(k, _)| k),
            );
        }
        delete_recipe_keys(tx, to_delete, "Could not replace prior recipe entry")?;
        let doc = serde_json::to_string(&StoredRecipeWire {
            title: recipe.title.clone(),
            phrases: recipe.phrases.clone(),
        })
        .map_err(|e| format!("Could not serialize recipe JSON: {e}"))?;
        tx.execute(
            "INSERT INTO recipes(name, document) VALUES(?1, ?2) \
             ON CONFLICT(name) DO UPDATE SET document = excluded.document",
            params![&recipe.id, &doc],
        )
        .map_err(|e| format!("Could not save recipe to recipes.sqlite3: {e}"))?;
        Ok(recipe)
    })
}

pub fn delete_document_recipe(data_dir: &Path, id: &str) -> Result<bool, String> {
    let target = DocumentRecipe::canonical_id(id);
    if target.is_empty() {
        return Ok(false);
    }
    if target == BUILTIN_RENEWAL_RECIPE_ID {
        return Err("The built-in Renewal Review recipe cannot be deleted.".into());
    }
    with_recipes_tx(data_dir, |tx| {
        let keys = find_matching_recipe_db_keys(tx, &target)?
            .into_iter()
            .map(|(k, _)| k);
        Ok(delete_recipe_keys(tx, keys, "Could not delete recipe")? > 0)
    })
}

pub fn replace_all_document_recipes(
    data_dir: &Path,
    recipes: Vec<DocumentRecipe>,
) -> Result<usize, String> {
    let (mut seen, mut validated) = (BTreeSet::new(), Vec::new());
    for raw in recipes {
        let rec = DocumentRecipe::validate(&raw.title, raw.phrases)?;
        if rec.id == BUILTIN_RENEWAL_RECIPE_ID || !seen.insert(rec.id.clone()) {
            continue;
        }
        validated.push(rec);
    }
    with_recipes_tx(data_dir, |tx| {
        tx.execute("DELETE FROM recipes", [])
            .map_err(|e| format!("Could not clear saved recipes before restore: {e}"))?;
        for rec in &validated {
            let doc = serde_json::to_string(&StoredRecipeWire {
                title: rec.title.clone(),
                phrases: rec.phrases.clone(),
            })
            .map_err(|e| format!("Could not serialize recipe JSON: {e}"))?;
            tx.execute(
                "INSERT INTO recipes(name, document) VALUES(?1, ?2)",
                params![&rec.id, &doc],
            )
            .map_err(|e| format!("Could not restore recipe to recipes.sqlite3: {e}"))?;
        }
        Ok(validated.len())
    })
}

pub fn run_document_recipe_on_folder(
    folder_root: &Path,
    recipe: &DocumentRecipe,
) -> Result<RecipeRunResult, String> {
    let canon = inspect_approved_folder_safe(folder_root)?;
    let mut index = LocalFolderRagIndex::in_memory()
        .map_err(|e: RagError| format!("Could not open local document index: {e}"))?;
    let summary = index
        .add_and_index_folder(&canon)
        .map_err(|e| format!("Could not index approved collection: {e}"))?;
    let docs = index
        .library_documents(&summary.id)
        .map_err(|e| format!("Could not read indexed collection passages: {e}"))?;

    let folded_phrases: Vec<(&str, String)> = recipe
        .phrases
        .iter()
        .map(|p| (p.as_str(), fold_match_text(p)))
        .collect();
    let (mut sources, mut matched_docs, mut total_hits) =
        (Vec::with_capacity(docs.len()), 0usize, 0usize);
    for doc in docs {
        let had_text = !doc.passages.is_empty();
        let hits: Vec<RecipeClauseHit> = doc
            .passages
            .into_iter()
            .filter_map(|p| {
                let folded_body = fold_match_text(&p.text);
                let matched_phrases: Vec<String> = folded_phrases
                    .iter()
                    .filter(|(_, fp)| !fp.is_empty() && folded_body.contains(fp.as_str()))
                    .map(|(orig, _)| (*orig).to_owned())
                    .collect();
                (!matched_phrases.is_empty()).then(|| RecipeClauseHit {
                    relative_path: doc.relative_path.clone(),
                    citation: p.citation,
                    passage: p.text,
                    matched_phrases,
                })
            })
            .collect();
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
    Ok(RecipeRunResult {
        folder_root: canon,
        folder_name: summary.name,
        recipe_id: recipe.id.clone(),
        recipe_title: recipe.title.clone(),
        phrases: recipe.phrases.clone(),
        total_docs: sources.len(),
        matched_docs,
        total_hits,
        sources,
        ran_at: Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
    })
}

fn extract_key_terms_from_passage(text: &str) -> Vec<String> {
    const UNITS: [&str; 9] = [
        "day", "days", "month", "months", "year", "years", "week", "weeks", "usd",
    ];
    fn trim_punct(s: &str) -> &str {
        s.trim_matches([',', '.', ';', ':', '(', ')'])
    }
    let (mut terms, mut seen) = (Vec::new(), BTreeSet::new());
    let words: Vec<&str> = text.split_whitespace().collect();
    for (idx, w) in words.iter().enumerate() {
        let cleaned = trim_punct(w);
        if (cleaned.starts_with('$') || cleaned.ends_with('%'))
            && cleaned.chars().any(|c| c.is_ascii_digit())
            && seen.insert(cleaned.to_ascii_lowercase())
        {
            terms.push(cleaned.to_owned());
        } else if !cleaned.is_empty()
            && cleaned.chars().all(|c| c.is_ascii_digit())
            && let Some(next) = words.get(idx + 1)
        {
            let unit = trim_punct(next).to_ascii_lowercase();
            if UNITS.contains(&unit.as_str()) {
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

pub fn build_recipe_comparison(run: &RecipeRunResult) -> RecipeComparisonReport {
    let coverage = run
        .phrases
        .iter()
        .map(|phrase| {
            let (mut matched_documents, mut missing_documents) = (Vec::new(), Vec::new());
            for src in &run.sources {
                let dst = if src.hits.iter().any(|h| h.matched_phrases.contains(phrase)) {
                    &mut matched_documents
                } else {
                    &mut missing_documents
                };
                dst.push(src.relative_path.clone());
            }
            RecipePhraseCoverage {
                phrase: phrase.clone(),
                matched_documents,
                missing_documents,
            }
        })
        .collect();
    let missing_clause_docs: Vec<String> = run
        .sources
        .iter()
        .filter(|s| s.hits.is_empty())
        .map(|s| s.relative_path.clone())
        .collect();
    let grounded_findings: Vec<RecipeComparisonEntry> = run
        .sources
        .iter()
        .flat_map(|s| &s.hits)
        .enumerate()
        .map(|(i, hit)| RecipeComparisonEntry {
            citation_index: i + 1,
            relative_path: hit.relative_path.clone(),
            citation: hit.citation.clone(),
            passage: hit.passage.clone(),
            matched_phrases: hit.matched_phrases.clone(),
            extracted_terms: extract_key_terms_from_passage(&hit.passage),
        })
        .collect();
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
        let _ = write!(out, "## Cross-Document Comparison\n\n{}\n\n", cmp.summary);
        if !cmp.missing_clause_docs.is_empty() {
            out.push_str("### Documents Missing Matching Clauses\n");
            for doc in &cmp.missing_clause_docs {
                let _ = writeln!(out, "- `{doc}`");
            }
            out.push('\n');
        }
        if !cmp.grounded_findings.is_empty() {
            out.push_str("### Cited Findings\n");
            for f in &cmp.grounded_findings {
                let _ = write!(
                    out,
                    "- **[{}]** `{}` (`{}`) — matched: {}",
                    f.citation_index,
                    f.relative_path,
                    f.citation,
                    f.matched_phrases.join(", ")
                );
                if !f.extracted_terms.is_empty() {
                    let _ = write!(out, " · Terms: {}", f.extracted_terms.join(", "));
                }
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out.push_str("## Matching Passages by Document\n\n");
    for src in &run.sources {
        let _ = write!(out, "### {}\n\n", src.relative_path);
        if src.hits.is_empty() {
            let note = if src.had_text {
                "No matching clause found in indexed passages. Review the original."
            } else {
                "No readable passages. Review the original."
            };
            let _ = write!(out, "_{note}_\n\n");
        } else {
            for hit in &src.hits {
                let _ = write!(
                    out,
                    "**{}** (matched: {})\n\n> {}\n\n",
                    hit.citation,
                    hit.matched_phrases.join(", "),
                    hit.passage.replace('\n', "\n> ")
                );
            }
        }
    }
    out
}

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

pub fn export_recipe_report_atomic(path: &Path, bytes: &[u8]) -> Result<u64, String> {
    reject_symlink_path(path).map_err(|e| format!("Refusing unsafe export path: {e}"))?;
    write_owner_only_atomically(path, bytes)
        .map_err(|e| format!("Could not write recipe report: {e}"))?;
    Ok(bytes.len() as u64)
}

const RECIPE_DOMAIN_RULES: &[(&[&str], &[&str])] = &[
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

pub fn draft_recipe_locally_from_brief(brief: &str) -> Result<DocumentRecipe, String> {
    fn push_unique(phrases: &mut Vec<String>, cand: &str) {
        if !cand.is_empty() && !phrases.iter().any(|p| p.eq_ignore_ascii_case(cand)) {
            phrases.push(cand.to_owned());
        }
    }
    let trimmed = brief.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 2_000 {
        return Err("Describe what clauses to find in 1–2,000 characters first.".into());
    }
    let lower = fold_match_text(trimmed);
    let mut phrases = Vec::new();
    for &(triggers, candidates) in RECIPE_DOMAIN_RULES {
        if triggers.iter().any(|t| lower.contains(t)) {
            candidates.iter().for_each(|c| push_unique(&mut phrases, c));
        }
    }
    if phrases.is_empty() {
        const STOP_WORDS: &str = "find check review search sample fictional across about with that \
            this from into their your clauses clause document documents terms agreement agreements \
            contract contracts policies policy leases lease";
        for seg in trimmed.split([',', ';', '\n']) {
            let cand = seg
                .split_whitespace()
                .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-'))
                .filter(|w| {
                    w.len() >= 3
                        && !STOP_WORDS
                            .split_ascii_whitespace()
                            .any(|sw| w.eq_ignore_ascii_case(sw))
                })
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            push_unique(&mut phrases, &cand);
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
    let short_title: String = trimmed
        .split(['.', '\n', ','])
        .next()
        .unwrap_or("Custom Recipe")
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
        "Custom Clause Review"
    } else {
        &short_title
    };
    DocumentRecipe::validate(title, phrases)
}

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

// DesktopService Domain Methods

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

    pub fn kv_cache_snapshot(&self) -> KvCacheRuntimeSnapshot {
        let slot = kv_slot_for_service(self);
        let in_flight = slot.shred_in_flight.load(Ordering::Acquire);
        snapshot_from_kv_state(&lock_slot(&slot.kv), in_flight)
    }

    fn commit_kv_state(
        st: &mut KvCacheOwnerState,
        persist: bool,
        mode: KvCacheMode,
        error: Option<String>,
        in_flight: bool,
    ) -> KvCacheRuntimeSnapshot {
        st.requested_sealed_persist = persist;
        st.active_mode = mode;
        st.session_key_generation = st.session_key_generation.saturating_add(1);
        st.last_error = error;
        snapshot_from_kv_state(st, in_flight)
    }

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
            let opened = (|| -> Result<Arc<EncryptedKvCache>, String> {
                let key = load_or_create_sealed_kv_key(&data_dir)?;
                if let Some(prev) = previous {
                    let report = prev.shred_all_detailed();
                    if report.failed > 0 {
                        return Err(report.first_error.unwrap_or_else(|| {
                            format!(
                                "Could not clear {} ephemeral KV cache blob(s) before sealing.",
                                report.failed
                            )
                        }));
                    }
                }
                open_kv_cache(&kv_dir, KvCacheKeyMode::Sealed(key))
                    .map_err(|e| format!("Could not open sealed KV cache: {e}"))
            })()
            .inspect_err(|err| {
                let mut st = lock_slot(&slot.kv);
                st.active_mode = KvCacheMode::Ephemeral;
                st.last_error = Some(err.clone());
            })?;
            (Some(opened), None)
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
            if let Some(c) = &cache {
                let report = c.shred_all_detailed();
                if report.failed > 0 && error.is_none() {
                    error = report.first_error.or_else(|| {
                        cached.then(|| {
                            format!("{} KV cache file(s) could not be removed.", report.failed)
                        })
                    });
                }
            }
            (cache, error)
        };
        shred_kv_staging_dir(&data_dir);
        let mut st = lock_slot(&slot.kv);
        st.cache = next_cache;
        st.active_llama_slot = None;
        let snap = Self::commit_kv_state(
            &mut st,
            persist,
            mode,
            error.clone(),
            slot.shred_in_flight.load(Ordering::Acquire),
        );
        match error {
            Some(err) => Err(err),
            None => Ok(snap),
        }
    }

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
            .map(|e| format!("kv-cache directory: {e}"));
        let handle = if dir_error.is_some() {
            None
        } else {
            let mut st = lock_slot(&slot.kv);
            if st.cache.is_none()
                && fs::symlink_metadata(&kv_dir)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
            {
                st.cache = Some(
                    open_kv_cache(&kv_dir, KvCacheKeyMode::Ephemeral)
                        .map_err(|e| format!("Could not open KV cache directory for shred: {e}"))?,
                );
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
        let mode_res = match fs::symlink_metadata(&mode_path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                Err(std::io::Error::other("refusing symlinked preference file."))
            }
            Ok(_) => reject_symlink_path(&mode_path)
                .and_then(|()| write_owner_only_atomically(&mode_path, b"ephemeral")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(err) = mode_res {
            record_failure(format!("kv-cache-mode.txt: {err}"));
        }
        shred_kv_staging_dir(&data_dir);
        let snapshot = {
            let mut st = lock_slot(&slot.kv);
            st.active_llama_slot = None;
            Self::commit_kv_state(
                &mut st,
                read_requested_kv_sealed_readonly(&data_dir),
                KvCacheMode::Ephemeral,
                report.first_error.clone(),
                false,
            )
        };
        Ok(KvCacheShredOutcome { report, snapshot })
    }

    /// Returns the owner-only (`0700`) staging dir for `llama-server --slot-save-path` when unlocked
    /// and not in paranoid/fixture mode.
    pub(crate) fn kv_slot_staging_dir_if_allowed(&self) -> Option<PathBuf> {
        let g = lock_slot(&self.inner);
        if g.meta.locked || g.fixture_mode || g.workspace_agent.paranoid_mode {
            return None;
        }
        drop(g);
        Some(kv_slot_staging_dir(&self.data_dir()))
    }

    /// Shreds any transient plaintext KV slot staging files and forgets the active slot marker.
    pub(crate) fn kv_cache_cleanup_staging(&self) {
        let slot = kv_slot_for_service(self);
        lock_slot(&slot.kv).active_llama_slot = None;
        shred_kv_staging_dir(&self.data_dir());
    }

    /// Saves `llama-server` slot 0 via loopback staging directly into `EncryptedKvCache`,
    /// immediately shredding the staging file on disk.
    pub fn kv_cache_save_llama_slot(
        &self,
        base_url: &str,
        staging_dir: &Path,
        thread_id: &str,
        model_id: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        let slot = kv_slot_for_service(self);
        let target = LlamaSlotTarget {
            base_url,
            staging_dir,
            thread_id,
            model_id,
        };
        save_llama_slot_inner(
            &Arc::downgrade(&self.inner),
            &slot,
            &self.data_dir(),
            &target,
            cancel,
            SlotLockMode::Blocking,
        )
    }

    /// Decrypts a cached `(thread_id, model_id)` slot from `EncryptedKvCache`, restores it into
    /// `llama-server` slot 0 over loopback, and immediately shreds the staging file.
    pub fn kv_cache_restore_llama_slot(
        &self,
        base_url: &str,
        staging_dir: &Path,
        thread_id: &str,
        model_id: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        let slot = kv_slot_for_service(self);
        let target = LlamaSlotTarget {
            base_url,
            staging_dir,
            thread_id,
            model_id,
        };
        restore_llama_slot_inner(
            &Arc::downgrade(&self.inner),
            &slot,
            &self.data_dir(),
            &target,
            cancel,
        )
    }

    /// Best-effort async restore before local `llama-server` inference when returning to a cached
    /// `(thread_id, model_id)` after switching threads or restarting in Sealed mode.
    pub(crate) async fn kv_cache_prepare_managed_llama_slot(
        &self,
        runtime: &ManagedLlamaRuntime,
        resolved_url: &str,
        thread_id: &str,
        cancel: &Arc<AtomicBool>,
    ) {
        let status = runtime.status();
        if !status.running || status.base_url.as_deref() != Some(resolved_url) {
            return;
        }
        let (Some(model_id), Some(staging_dir)) = (status.model_id, runtime.slot_save_path())
        else {
            return;
        };
        let inner_weak = Arc::downgrade(&self.inner);
        if check_kv_slot_allowed_weak(&inner_weak, None).is_err() {
            return;
        }
        let slot = kv_slot_for_service(self);
        if is_active_llama_slot(&slot, resolved_url, thread_id, &model_id) {
            return;
        }
        let data_dir = self.data_dir();
        let url = resolved_url.to_owned();
        let tid = thread_id.to_owned();
        let cancel_bg = Arc::clone(cancel);
        let slot_bg = Arc::clone(&slot);
        let restored = tokio::task::spawn_blocking(move || {
            let target = LlamaSlotTarget {
                base_url: &url,
                staging_dir: &staging_dir,
                thread_id: &tid,
                model_id: &model_id,
            };
            restore_llama_slot_inner(&inner_weak, &slot_bg, &data_dir, &target, Some(&cancel_bg))
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false);
        if !restored {
            let mut st = lock_slot(&slot.kv);
            if st
                .active_llama_slot
                .as_ref()
                .is_some_and(|a| a.base_url == resolved_url && a.thread_id != thread_id)
            {
                st.active_llama_slot = None;
            }
        }
    }

    /// Non-blocking best-effort KV slot save after a long or multi-turn local completion.
    pub(crate) fn kv_cache_schedule_save_managed_llama_slot(
        &self,
        runtime: &ManagedLlamaRuntime,
        resolved_url: &str,
        thread_id: &str,
        context_chars: usize,
        message_count: usize,
    ) {
        let status = runtime.status();
        if !status.running || status.base_url.as_deref() != Some(resolved_url) {
            return;
        }
        let (Some(model_id), Some(staging_dir)) = (status.model_id, runtime.slot_save_path())
        else {
            return;
        };
        let slot = kv_slot_for_service(self);
        lock_slot(&slot.kv).active_llama_slot = Some(ActiveLlamaSlot {
            base_url: resolved_url.to_owned(),
            thread_id: thread_id.to_owned(),
            model_id: model_id.clone(),
        });
        if context_chars < KV_SLOT_MIN_SAVE_CHARS && message_count < 3 {
            return;
        }
        let inner_weak = Arc::downgrade(&self.inner);
        if check_kv_slot_allowed_weak(&inner_weak, None).is_err() {
            return;
        }
        let data_dir = self.data_dir();
        let url = resolved_url.to_owned();
        let tid = thread_id.to_owned();
        drop(self.runtime_bridge().handle().spawn_blocking(move || {
            let target = LlamaSlotTarget {
                base_url: &url,
                staging_dir: &staging_dir,
                thread_id: &tid,
                model_id: &model_id,
            };
            let _ = save_llama_slot_inner(
                &inner_weak,
                &slot,
                &data_dir,
                &target,
                None,
                SlotLockMode::TryNonBlocking,
            );
        }));
    }

    /// Best-effort KV slot save for the active thread before tearing down `llama-server` on model switch.
    pub(crate) async fn kv_cache_save_before_model_switch(
        &self,
        runtime: &ManagedLlamaRuntime,
        cancel: &Arc<AtomicBool>,
    ) {
        let status = runtime.status();
        let (Some(base_url), Some(staging_dir)) = (
            status.running.then_some(status.base_url).flatten(),
            runtime.slot_save_path(),
        ) else {
            return;
        };
        let slot = kv_slot_for_service(self);
        let prev = {
            let mut st = lock_slot(&slot.kv);
            let matched = st
                .active_llama_slot
                .as_ref()
                .filter(|a| a.base_url == base_url)
                .cloned();
            st.active_llama_slot = None;
            matched
        };
        let Some(prev) = prev else { return };
        let inner_weak = Arc::downgrade(&self.inner);
        if check_kv_slot_allowed_weak(&inner_weak, None).is_err() {
            return;
        }
        let data_dir = self.data_dir();
        let cancel_bg = Arc::clone(cancel);
        let slot_bg = Arc::clone(&slot);
        let _ = tokio::task::spawn_blocking(move || {
            let target = LlamaSlotTarget {
                base_url: &prev.base_url,
                staging_dir: &staging_dir,
                thread_id: &prev.thread_id,
                model_id: &prev.model_id,
            };
            let _ = save_llama_slot_inner(
                &inner_weak,
                &slot_bg,
                &data_dir,
                &target,
                Some(&cancel_bg),
                SlotLockMode::TryNonBlocking,
            );
            lock_slot(&slot_bg.kv).active_llama_slot = None;
        })
        .await;
    }

    // --- Local Inference Policy ---

    pub fn local_inference_policy(&self) -> LocalInferencePolicy {
        let slot = kv_slot_for_service(self);
        let mut cached = lock_slot(&slot.inference_policy);
        if let Some(policy) = cached.as_ref() {
            return policy.clone();
        }
        let Ok(policy) = inference_policy_store(&self.data_dir()).load_read_only() else {
            return LocalInferencePolicy::default();
        };
        *cached = Some(policy.clone());
        policy
    }

    pub fn update_local_inference_policy(
        &self,
        mutate: impl FnOnce(&mut LocalInferencePolicy),
    ) -> Result<LocalInferencePolicy, String> {
        let expected_gen = self.unlocked_generation_for("updating local inference settings")?;
        let slot = kv_slot_for_service(self);
        let _lock = lock_slot(&slot.inference_policy_lock);
        self.require_unlocked_same_gen(expected_gen)?;
        let store = inference_policy_store(&self.data_dir());
        let mut next = store
            .load_read_only()
            .map_err(|e| format!("Could not read local inference settings: {e}"))?;
        mutate(&mut next);
        self.require_unlocked_same_gen(expected_gen)?;
        store
            .save_atomic(&next)
            .map_err(|e| format!("Could not save local inference policy: {e}"))?;
        *lock_slot(&slot.inference_policy) = Some(next.clone());
        Ok(next)
    }

    pub fn apply_local_inference_request_policy(&self, request_json: &[u8]) -> (Vec<u8>, bool) {
        apply_thinking_budget_to_request(
            request_json,
            Some(self.local_inference_policy().thinking_budget_tokens),
        )
    }

    pub fn guard_local_completion_text(&self, text: &str) -> RepetitionGuardResult {
        if self.local_inference_policy().repetition_guard_enabled {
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

    pub fn guard_local_completion_json(&self, response_json: &[u8]) -> (Vec<u8>, usize) {
        if self.local_inference_policy().repetition_guard_enabled {
            guard_completion_json_loops(response_json)
        } else {
            (response_json.to_vec(), 0)
        }
    }

    // --- Model Studio Inspector & Persistent Local Imports ---

    pub fn studio_inspect_local_model(
        &self,
        path: &Path,
        is_mlx: bool,
    ) -> Result<ModelArtifact, String> {
        let ram = detect_system_memory_gib()
            .unwrap_or(16)
            .saturating_mul(1_073_741_824);
        let free = available_volume_bytes(&self.data_dir());
        if is_mlx {
            inspect_local_mlx_dir(path, is_apple_silicon_host(), ram, free)
        } else {
            inspect_local_gguf_file(path, ram, free)
        }
        .map_err(|e| e.to_string())
    }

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

    pub fn studio_adopt_swarm_model(&self, install_id: &str) -> Result<AdoptedSwarmModel, String> {
        let session = self.unlocked_generation_for("adopting a Swarm model")?;
        let adopted = self
            .model_share_service()
            .adopt_install_for_local_chat(install_id, false)?;
        let (path, info) = validate_local_model_path(Path::new(&adopted.runtime_path))?;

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

    pub fn studio_list_imported_models(&self) -> Vec<PersistedImportedModel> {
        load_persisted_imported_models_readonly(&self.data_dir())
    }

    pub fn studio_list_pinned_artifacts(&self) -> PinnedArtifactStoreData {
        let data_dir = self.data_dir();
        let path = PinnedArtifactStore::default_path(&data_dir);
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file()) {
            PinnedArtifactStore::open(&data_dir).data
        } else {
            PinnedArtifactStoreData::default()
        }
    }

    pub(crate) fn persist_and_register_local_model_import(
        &self,
        raw_path: &Path,
        explicit_artifact: Option<&ModelArtifact>,
        pin_source: &str,
        expected_service_gen: Option<u64>,
    ) -> Result<(PersistedImportedModel, PathBuf), String> {
        let check_gen = |meta: &crate::ledger::ServiceMeta, expected| -> Result<(), String> {
            if meta.locked {
                Err("Unlock Cloak before importing a local model.".into())
            } else if meta.service_generation != expected {
                Err("Session changed before local model import completed.".into())
            } else {
                Ok(())
            }
        };
        let pinned_gen = {
            let g = lock_slot(&self.inner);
            let generation = expected_service_gen.unwrap_or(g.meta.service_generation);
            check_gen(&g.meta, generation)?;
            generation
        };
        let (canon, insp) = validate_local_model_path(raw_path)?;
        let inspected_artifact = if explicit_artifact.is_some() {
            None
        } else if !canon.is_dir() || insp.engine == "llama.cpp" {
            Some(self.studio_inspect_local_model(
                insp.weights_path.as_deref().unwrap_or(&canon),
                false,
            )?)
        } else {
            self.studio_inspect_local_model(&canon, true).ok()
        };
        let artifact = explicit_artifact.or(inspected_artifact.as_ref());

        let slot = kv_slot_for_service(self);
        let _import_guard = lock_slot(&slot.import_lock);
        let (data_dir, ro_dir) = {
            let g = lock_slot(&self.inner);
            check_gen(&g.meta, pinned_gen)?;
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
            (dir, g.readonly_host_dir.clone())
        };
        let mut persisted = load_persisted_imported_models_checked(&data_dir)?;
        let mut disk_known: Vec<(String, PathBuf)> = persisted
            .iter()
            .filter(|i| !i.model_id.trim().is_empty())
            .map(|i| {
                let p = fs::canonicalize(&i.path).unwrap_or_else(|_| PathBuf::from(&i.path));
                (i.model_id.clone(), p)
            })
            .collect();
        if let Some(ro) = ro_dir.as_deref().filter(|ro| *ro != data_dir.as_path()) {
            disk_known.extend(
                load_valid_adopted_local_models_readonly(ro)
                    .into_iter()
                    .filter(|i| !i.model_id.trim().is_empty())
                    .map(|i| (i.model_id, i.file_path)),
            );
        }
        let model_id = {
            let g = lock_slot(&self.inner);
            check_gen(&g.meta, pinned_gen)?;
            let mut known = g.workspace_agent.imported_local_models.clone();
            for (id, p) in disk_known {
                known.entry(id).or_insert(p);
            }
            compute_imported_model_key(&known, &canon)
        };

        let files = artifact.map_or(&[][..], |a| a.files.as_slice());
        let summed: u64 = files.iter().filter_map(|f| f.size_bytes).sum();
        let gguf = artifact.and_then(|a| a.gguf_metadata.as_ref());
        let mlx = artifact.and_then(|a| a.mlx_metadata.as_ref());
        let entry = PersistedImportedModel {
            model_id: model_id.clone(),
            artifact_id: artifact.map(|a| a.artifact_id.clone()),
            display_name: artifact
                .map(|a| a.display_name.clone())
                .unwrap_or_else(|| imported_model_labels(&model_id, &canon).1),
            path: canon.to_string_lossy().into_owned(),
            format: match artifact.map(|a| &a.format) {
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
                .and_then(|a| a.tensor_encoding.as_ref())
                .map(|e| e.canonical_tag()),
            context_length: gguf
                .and_then(|m| m.context_length)
                .or_else(|| mlx.and_then(|m| m.max_position_embeddings)),
            total_bytes: if summed > 0 { summed } else { insp.total_bytes },
            sha256: files
                .iter()
                .find(|f| f.role == "weights" || f.role == "shard")
                .and_then(|f| f.sha256.clone())
                .or_else(|| files.iter().find_map(|f| f.sha256.clone())),
            compatibility: artifact
                .map_or_else(|| "Imported".into(), |a| a.compatibility.label().into()),
            imported_at: Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
        };

        persisted.retain(|m| {
            m.model_id != model_id
                && Path::new(&m.path) != canon
                && fs::canonicalize(&m.path).ok().as_deref() != Some(canon.as_path())
        });
        persisted.push(entry.clone());
        check_gen(&lock_slot(&self.inner).meta, pinned_gen)?;
        save_persisted_imported_models(&data_dir, &persisted)?;
        {
            let mut g = lock_slot(&self.inner);
            let wa = &mut g.workspace_agent;
            wa.imported_local_models.insert(model_id, canon.clone());
            wa.missing_local_model_override = None;
            wa.local_models_refresh_gen = wa.local_models_refresh_gen.saturating_add(1);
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

    pub fn studio_import_local_artifact(
        &self,
        artifact: &ModelArtifact,
    ) -> Result<PersistedImportedModel, String> {
        if let CompatibilityVerdict::Unsupported { reason } = &artifact.compatibility {
            return Err(format!("Cannot import incompatible model: {reason}"));
        }
        let ArtifactProvenance::LocalFile { path } = &artifact.provenance else {
            return Err(
                "Remote Hugging Face metadata has no local weights on disk; pin metadata \
                 only or download first."
                    .into(),
            );
        };
        let (entry, _) = self.persist_and_register_local_model_import(
            Path::new(path),
            Some(artifact),
            "studio-import",
            None,
        )?;
        let _ = self.workspace_refresh_local_models();
        Ok(entry)
    }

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
        let mut store = open_pin_store(&self.data_dir())?;
        pin_artifact(&mut store, artifact, "hf-metadata-pin")?;
        Ok(store.data)
    }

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
        let artifact_id = existing.and_then(|e| e.artifact_id.clone());
        let removed_from_file = existing.is_some();
        if removed_from_file {
            persisted.retain(|m| m.model_id != model_id);
            save_persisted_imported_models(&data_dir, &persisted)?;
        }
        let removed_from_mem = {
            let mut g = lock_slot(&self.inner);
            let had = g
                .workspace_agent
                .imported_local_models
                .remove(model_id)
                .is_some();
            if had {
                g.workspace_agent.local_models_refresh_gen =
                    g.workspace_agent.local_models_refresh_gen.saturating_add(1);
            }
            had
        };
        if removed_from_file || removed_from_mem {
            let _ = self.workspace_refresh_local_models();
        }
        if let Some(id) = artifact_id {
            open_pin_store(&data_dir)?
                .remove_artifact(&id)
                .map_err(|err| {
                    format!(
                        "Removed the imported model, but could not remove its pinned metadata: {err}"
                    )
                })?;
        }
        Ok(removed_from_file || removed_from_mem)
    }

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
        open_pin_store(&data_dir)?
            .remove_artifact(artifact_id)
            .map_err(|e| e.to_string())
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
            return live.snapshot();
        }
        let data_dir = self.data_dir();
        let stopped =
            broker_for_data_dir(&data_dir, Arc::new(|_, _| (false, "stopped".into())), None);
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
        if guard
            .as_ref()
            .is_none_or(|s| s.broker.base_dir != data_dir.join("op-broker"))
        {
            let svc_weak = Arc::downgrade(&self.inner);
            let auth = Arc::clone(&self.owner_presence_auth);
            let principal = self.owner_principal_id;
            let device_id = self.device_id.clone();
            let approver: ApproverFn = Arc::new(move |reason, _| {
                verify_broker_owner_presence(&svc_weak, &auth, principal, &device_id, reason)
            });
            let state_notify = Arc::clone(&slot.broker_watchdog_notify);
            let on_state_change: StateChangeFn = Arc::new(move || state_notify.notify_one());
            *guard = Some(SecretsBrokerSlot {
                broker: Arc::new(broker_for_data_dir(
                    &data_dir,
                    approver,
                    Some(on_state_change),
                )),
                tunnel: Arc::new(BrokerTunnelHandle::new(&data_dir)),
                last_error: None,
            });
        }
        let live = guard.as_mut().expect("broker initialized");
        action(live)?;
        live.last_error = None;
        Ok(live.snapshot())
    }

    fn check_broker_posture(&self, require_remote: bool, action: &str) -> Result<u64, String> {
        let g = self.inner.lock().expect("service lock");
        let profile = wire_to_profile(&g.meta.security_profile);
        if g.meta.locked {
            Err(format!("Unlock Cloak before {action}."))
        } else if g.meta.offline_session_enforced {
            Err(if require_remote {
                format!("{action} is disabled while Offline Session is enabled.")
            } else {
                "Offline Session is enforced: Secrets & SSH Broker sockets remain stopped.".into()
            })
        } else if require_remote && !profile.allows_cloud_integrations() {
            Err(format!(
                "{action} requires Private cloud in Settings -> General."
            ))
        } else if !require_remote && profile == SecurityProfile::LocalOnly {
            Err(
                "Local only keeps Secrets & SSH Broker sockets stopped. Switch to Anonymous \
                 cloud or Private cloud to start owner-only broker sockets."
                    .into(),
            )
        } else {
            Ok(g.meta.service_generation)
        }
    }

    fn start_broker_sockets(live: &mut SecretsBrokerSlot, host_label: &str) -> Result<(), String> {
        if let Err(err) = live.broker.start(host_label) {
            live.last_error = Some(err.clone());
            return Err(format!(
                "Could not bind Secrets & SSH Broker sockets: {err}"
            ));
        }
        secrets_broker_ops::link_local_compat(&user_home_dir(), &live.broker);
        Ok(())
    }

    fn finish_broker_start(
        &self,
        live: &mut SecretsBrokerSlot,
        expected_gen: u64,
        require_remote: bool,
        stop_msg: &str,
    ) -> Result<(), String> {
        let allowed = {
            let g = self.inner.lock().expect("service lock");
            g.meta.service_generation == expected_gen && broker_allowed(&g.meta, require_remote)
        };
        if !allowed {
            live.tunnel.stop();
            if !require_remote {
                live.broker.stop();
            }
            return Err(stop_msg.into());
        }
        let slot = kv_slot_for_service(self);
        ensure_broker_lifecycle_watchdog(self, &slot);
        Ok(())
    }

    pub fn secrets_broker_snapshot(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|_| {})
    }

    pub fn secrets_broker_start(&self) -> Result<SecretsBrokerRuntimeSnapshot, String> {
        let expected_gen = self.check_broker_posture(false, "starting the Secrets & SSH Broker")?;
        self.update_broker(expected_gen, |live| {
            let rh = live.tunnel.remote_host();
            let host_label = if rh.is_empty() { "local-desktop" } else { &rh };
            Self::start_broker_sockets(live, host_label)?;
            self.finish_broker_start(
                live,
                expected_gen,
                false,
                "Cloak stopped the Secrets & SSH Broker because the session or privacy settings changed.",
            )
        })
    }

    pub fn secrets_broker_stop(&self) -> SecretsBrokerRuntimeSnapshot {
        let snap = self.broker_snapshot_after(|live| {
            live.tunnel.stop();
            live.broker.stop();
            live.last_error = None;
        });
        kv_slot_for_service(self)
            .broker_watchdog_notify
            .notify_one();
        snap
    }

    pub fn secrets_broker_revoke_all(&self) -> SecretsBrokerRuntimeSnapshot {
        self.broker_snapshot_after(|live| live.broker.revoke_all_approvals())
    }

    pub fn secrets_broker_revoke_approval(&self, id: &str) -> SecretsBrokerRuntimeSnapshot {
        let trimmed = id.trim().to_owned();
        self.broker_snapshot_after(|live| {
            let _ = live.broker.revoke_approval(&trimmed);
        })
    }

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
            policy.approval_cache_seconds = update.approval_cache_seconds.min(86_400) as f64;
            policy.ssh_approval_max_minutes = update.ssh_approval_max_minutes.min(480);
            policy.error = None;
            apply_git_signing_and_save(&live.broker, &mut policy, update.git_signing_only)
        })
    }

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
            apply_git_signing_and_save(&live.broker, &mut policy, enabled)
        })
    }

    pub fn secrets_broker_install_local_cli(
        &self,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.unlocked_generation_for("installing local broker CLI scripts")?;
        let mut msg = String::new();
        let snap = self.update_broker(expected_gen, |live| {
            msg = secrets_broker_ops::install_local_cli(&user_home_dir(), &live.broker)?;
            Ok(())
        })?;
        Ok((snap, msg))
    }

    pub fn secrets_broker_install_remote_cli(
        &self,
        host: &str,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.check_broker_posture(true, "Remote host CLI install")?;
        let host = secrets_broker_ops::validate_ssh_host(host)?;
        let upstream = self.secrets_broker_snapshot().upstream_agent_path;
        let msg = self
            .runtime_bridge()
            .block_on(secrets_broker_ops::run_remote_cli_install(
                host.clone(),
                upstream,
            ))?;
        if self.check_broker_posture(true, "Remote host CLI install")? != expected_gen {
            return Err("Session changed during remote host CLI install.".into());
        }
        let snap = self.update_broker(expected_gen, |live| {
            live.tunnel.set_remote_host(&host);
            Ok(())
        })?;
        Ok((snap, msg))
    }

    pub fn secrets_broker_start_tunnel(
        &self,
        host: &str,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, String), String> {
        let expected_gen = self.check_broker_posture(true, "Remote SSH tunnels")?;
        let host = secrets_broker_ops::validate_ssh_host(host)?;
        let handle = self.runtime_bridge().handle();
        let snap = self.update_broker(expected_gen, |live| {
            live.tunnel.set_remote_host(&host);
            if !live.broker.is_running() {
                Self::start_broker_sockets(live, &host)?;
            }
            live.tunnel.start(
                &handle,
                host.clone(),
                live.broker
                    .secrets_socket_path()
                    .to_string_lossy()
                    .into_owned(),
                live.broker
                    .agent_socket_path()
                    .to_string_lossy()
                    .into_owned(),
                live.broker.upstream_agent_path.clone(),
            );
            self.finish_broker_start(
                live,
                expected_gen,
                true,
                "Cloak stopped the remote SSH tunnel because session or privacy settings changed.",
            )
        })?;
        Ok((snap, format!("Connecting reverse SSH tunnel to {host}…")))
    }

    pub fn secrets_broker_stop_tunnel(&self) -> SecretsBrokerRuntimeSnapshot {
        let snap = self.broker_snapshot_after(|live| {
            live.tunnel.stop();
        });
        kv_slot_for_service(self)
            .broker_watchdog_notify
            .notify_one();
        snap
    }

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
            self.check_broker_posture(true, "Scanning remote SSH host keys")?
        };
        if port == Some(0) {
            return Err("Enter a valid TCP port between 1 and 65535.".into());
        }
        if !replace
            && self
                .secrets_broker_snapshot()
                .known_hosts
                .iter()
                .any(|h| h.all_names.contains(&alias))
        {
            return Err(format!(
                "'{alias}' is already pinned. Remove it first to re-pin."
            ));
        }
        let (line, fp) =
            self.runtime_bridge()
                .block_on(secrets_broker_ops::run_ssh_keyscan_ed25519(
                    alias.clone(),
                    address,
                    port,
                ))?;
        let snap = self.update_broker(expected_gen, |live| {
            live.broker
                .add_known_host_line(&alias, &line, replace)
                .map_err(|e| format!("Could not update known_hosts: {e}"))
        })?;
        Ok((
            snap,
            format!("Pinned {alias} ({fp}). Verify this fingerprint against the host."),
        ))
    }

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
                .map_err(|e| format!("Could not update known_hosts: {e}"))
        })
    }

    pub fn secrets_broker_enforce_policy_or_lock(
        &self,
        locked: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> bool {
        if locked {
            self.kv_cache_cleanup_staging();
        }
        let stop_tunnel = !broker_posture_allowed(locked, profile, offline_session_enforced, true);
        let stop_broker = !broker_posture_allowed(locked, profile, offline_session_enforced, false);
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

    pub fn recipes_replace_all(&self, recipes: Vec<DocumentRecipe>) -> Result<usize, String> {
        self.unlocked_generation_for("restoring recipes")?;
        replace_all_document_recipes(&self.data_dir(), recipes)
    }
}
