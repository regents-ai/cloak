//! 3-OS Work -> Yukon Research Workbench service wrapper (`cloak_core::yukon` + `yukon_ops`).
//!
//! Guarantees:
//! - Strictly side-effect-free reads on blank profiles (zero files or folders created).
//! - Five strictly distinct load states (`NotLoaded`, `OfflineCached`, `Partial`, `Empty`, `Failed`).
//! - Generation-token guarded async fetches with RAII `cancel_request` + Tokio abort on drop or
//!   privacy-posture downgrade (`LocalOnly` / `OfflineSession`).
//! - Offline `O_NOFOLLOW` checkout inspection, `PrivacyShield` preflight scanning, owner-only
//!   shared research ledger, trace-policy verification, and `ApprovalBindingV3` owner confirmation.

pub use cloak_core::yukon::{
    CHECKOUT_MAX_ENTRIES, DEFAULT_API_BASE, DEFAULT_GUIDANCE_URL, PREFLIGHT_MAX_BYTES,
    YUKON_MCP_PROPOSE_TOOLS, YUKON_MCP_READ_TOOLS, YukonCheckoutEntry, YukonCheckoutInspectReply,
    YukonCheckoutInspectRequest, YukonDetailLine, YukonError, YukonFrontierPoint, YukonLeaderboard,
    YukonLedgerEntry, YukonObjective, YukonParetoPoint, YukonPreflightFile, YukonPreflightFinding,
    YukonPreflightReply, YukonPreflightRequest, YukonReceipt, YukonReply, YukonRequest, YukonTrack,
    cancel_request, decode_catalog_bytes, decode_history_bytes, inspect_checkout, preflight_scan,
    rank_leaderboard, valid_external_url,
};
pub use cloak_core::yukon_ops::{
    YukonOpPhase, YukonProposeSubmissionInput, YukonStageCandidateInput, YukonSubmissionOp,
    YukonTracePolicyVerdict, dispatch_yukon_ops_action, parse_yukon_cli_version,
    parse_yukon_dry_run_manifest, parse_yukon_submit_receipt_id, parse_yukon_trace_policy,
    policy_snapshot_from_posture, yukon_submit_destination,
};

use chrono::Utc;
use cloak_core::PrivacyShieldPolicy;
use cloak_core::agent_home::PolicySnapshot;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use cloak_core::yukon::{
    clear_shared_ledger, delete_shared_ledger, list_shared_ledger, run_with_base,
    upsert_shared_ledger,
};
use cloak_core::yukon_ops::{
    approve_proposal, begin_single_dispatch, clear_local_ops, list_ops, propose_submission,
    reconcile_submission, resolve_needs_attention, stage_candidate, withdraw_proposal,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::runtime_bridge::RuntimeBridge;
use crate::service::{DesktopService, wire_to_profile};

const YUKON_CACHE_VERSION: u32 = 1;
const YUKON_CACHE_FILENAME: &str = "workbench-cache.json";
const YUKON_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const YUKON_CACHE_MAX_TRACKS: usize = 64;

/// Strictly distinct load states for Yukon discovery & offline cache reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YukonLoadState {
    NotLoaded,
    OfflineCached,
    Partial,
    Empty,
    Failed { reason: String },
}

impl YukonLoadState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::NotLoaded => "Not loaded",
            Self::OfflineCached => "Offline cached",
            Self::Partial => "Partial",
            Self::Empty => "Empty",
            Self::Failed { .. } => "Failed",
        }
    }
}

/// Persisted offline history & leaderboard snapshot for a single Yukon track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonTrackCache {
    pub track_id: Uuid,
    pub fetched_at: Option<String>,
    #[serde(default)]
    pub submissions: Vec<YukonReceipt>,
    pub leaderboard: Option<YukonLeaderboard>,
}

/// Owner-only offline cache written explicitly on sync (never created during read-only views).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonOfflineCache {
    #[serde(default = "default_cache_version")]
    pub version: u32,
    pub catalog_fetched_at: Option<String>,
    #[serde(default)]
    pub tracks: Vec<YukonTrack>,
    #[serde(default)]
    pub histories: BTreeMap<String, YukonTrackCache>,
}

fn default_cache_version() -> u32 {
    YUKON_CACHE_VERSION
}

impl Default for YukonOfflineCache {
    fn default() -> Self {
        Self {
            version: YUKON_CACHE_VERSION,
            catalog_fetched_at: None,
            tracks: Vec::new(),
            histories: BTreeMap::new(),
        }
    }
}

impl YukonOfflineCache {
    pub fn track_history(&self, track_id: Uuid) -> Option<&YukonTrackCache> {
        self.histories.get(&track_id.hyphenated().to_string())
    }
}

/// Snapshot returned by side-effect-free offline disk inspection.
#[derive(Debug, Clone)]
pub struct YukonOfflineState {
    pub cache: YukonOfflineCache,
    pub ledger: Vec<YukonLedgerEntry>,
    pub ops: Vec<YukonSubmissionOp>,
    pub load_state: YukonLoadState,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YukonFetchKind {
    Catalog,
    History { track_id: Uuid, eval_key: String },
    Guidance,
}

#[derive(Debug, Clone)]
pub enum YukonFetchEvent {
    Completed {
        generation: u64,
        reply: Box<YukonReply>,
    },
    Failed {
        generation: u64,
        code: &'static str,
        message: String,
    },
}

/// RAII handle for an active Yukon HTTP fetch.
/// Cancels the in-flight `cloak_core::yukon` request token AND aborts the Tokio task on drop.
pub struct ActiveYukonFetch {
    pub generation: u64,
    pub request_id: String,
    abort: Option<tokio::task::AbortHandle>,
}

impl ActiveYukonFetch {
    pub fn cancel(&mut self) {
        cancel_request(&self.request_id);
        if let Some(handle) = self.abort.take() {
            handle.abort();
        }
    }

    pub fn mark_finished(&mut self) {
        self.abort = None;
    }
}

impl Drop for ActiveYukonFetch {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Deterministic classifier mapping cache contents, selected track history presence, and errors
/// into the 5 strictly distinct `YukonLoadState` variants.
pub fn classify_yukon_load_state(
    cache: &YukonOfflineCache,
    selected_track_id: Option<Uuid>,
    last_error: Option<&str>,
    partial_warning: Option<&str>,
) -> YukonLoadState {
    let err_clean = last_error.map(str::trim).filter(|s| !s.is_empty());
    let warn_clean = partial_warning.map(str::trim).filter(|s| !s.is_empty());
    if cache.tracks.is_empty() {
        if let Some(reason) = err_clean {
            return YukonLoadState::Failed {
                reason: reason.to_owned(),
            };
        }
        if cache.catalog_fetched_at.is_some() {
            return YukonLoadState::Empty;
        }
        return YukonLoadState::NotLoaded;
    }
    let selected_missing_history = selected_track_id.is_some_and(|id| {
        cache
            .track_history(id)
            .is_none_or(|h| h.fetched_at.is_none() && h.submissions.is_empty())
    });
    if err_clean.is_some() || warn_clean.is_some() || selected_missing_history {
        YukonLoadState::Partial
    } else {
        YukonLoadState::OfflineCached
    }
}

fn yukon_dir_path(data_dir: &Path) -> PathBuf {
    data_dir.join("yukon")
}

fn cache_file_path(data_dir: &Path) -> PathBuf {
    yukon_dir_path(data_dir).join(YUKON_CACHE_FILENAME)
}

fn ledger_present(data_dir: &Path) -> Result<bool, YukonError> {
    let path = yukon_dir_path(data_dir).join("ledger.json");
    regular_file_present(&path, "yukon_ledger_error", "shared ledger")
}

fn ops_present(data_dir: &Path) -> Result<bool, YukonError> {
    let path = yukon_dir_path(data_dir).join("ops.json");
    regular_file_present(&path, "yukon_ops_storage", "ops journal")
}

fn regular_file_present(path: &Path, code: &'static str, label: &str) -> Result<bool, YukonError> {
    let check = |target: &Path, expect_dir: bool, item: &str| -> Result<bool, YukonError> {
        let kind = match fs::symlink_metadata(target) {
            Ok(meta) => meta.file_type(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => {
                return Err(YukonError::new(
                    code,
                    format!("Could not inspect Yukon {item}: {e}"),
                ));
            }
        };
        let valid = if expect_dir {
            kind.is_dir()
        } else {
            kind.is_file()
        };
        if kind.is_symlink() || !valid || reject_symlink_path(target).is_err() {
            return Err(YukonError::new(
                code,
                format!("Yukon {item} must not be or contain a symlink."),
            ));
        }
        Ok(true)
    };
    if let Some(parent) = path.parent()
        && !check(parent, true, &format!("directory for {label}"))?
    {
        return Ok(false);
    }
    check(path, false, label)
}

fn load_cache_readonly(data_dir: &Path) -> Result<YukonOfflineCache, YukonError> {
    let path = cache_file_path(data_dir);
    if !regular_file_present(&path, "yukon_cache_symlink", "offline cache")? {
        return Ok(YukonOfflineCache::default());
    }
    let Some(bytes) =
        read_bounded_regular_file_if_present(&path, YUKON_CACHE_MAX_BYTES, "yukon offline cache")
            .map_err(|e| {
            let lower = e.to_string().to_ascii_lowercase();
            let code = if lower.contains("exceed") {
                "yukon_cache_oversized"
            } else if lower.contains("symlink") {
                "yukon_cache_symlink"
            } else {
                "yukon_cache_io"
            };
            YukonError::new(code, format!("Could not read Yukon offline cache: {e}"))
        })?
    else {
        return Ok(YukonOfflineCache::default());
    };
    serde_json::from_slice(&bytes).map_err(|_| {
        YukonError::new(
            "yukon_cache_corrupt",
            "Saved Yukon offline cache is unreadable. Refresh or clear cached data.",
        )
    })
}

/// Strictly side-effect-free read of local Yukon offline cache, shared ledger, and ops journal.
/// Guaranteed to create ZERO files and ZERO directories on blank profiles.
pub fn load_offline_state_in(
    data_dir: &Path,
    selected_track_id: Option<Uuid>,
) -> YukonOfflineState {
    let mut error = None;
    let cache = offline_section(load_cache_readonly(data_dir), &mut error);
    let ledger = offline_section(list_shared_ledger_readonly_in(data_dir, None), &mut error);
    let ops = offline_section(list_ops_readonly_in(data_dir, None), &mut error);
    let load_state = classify_yukon_load_state(&cache, selected_track_id, error.as_deref(), None);
    YukonOfflineState {
        cache,
        ledger,
        ops,
        load_state,
        error,
    }
}

// Read every section even after an error, keeping the first failure for the load state.
fn offline_section<T: Default>(result: Result<T, YukonError>, error: &mut Option<String>) -> T {
    result.unwrap_or_else(|e| {
        error.get_or_insert(e.message);
        T::default()
    })
}

/// Strictly side-effect-free shared ledger read (never creates `yukon/` on blank profiles).
pub fn list_shared_ledger_readonly_in(
    data_dir: &Path,
    track_id: Option<&str>,
) -> Result<Vec<YukonLedgerEntry>, YukonError> {
    if !ledger_present(data_dir)? {
        return Ok(Vec::new());
    }
    list_shared_ledger(data_dir, track_id)
}

/// Strictly side-effect-free ops journal read (never creates `yukon/` on blank profiles).
pub fn list_ops_readonly_in(
    data_dir: &Path,
    track_id: Option<Uuid>,
) -> Result<Vec<YukonSubmissionOp>, YukonError> {
    if !ops_present(data_dir)? {
        return Ok(Vec::new());
    }
    list_ops(data_dir, track_id)
}

/// Persists the offline Yukon catalog/history cache atomically under owner-only permissions.
pub fn save_offline_cache_in(data_dir: &Path, cache: &YukonOfflineCache) -> Result<(), YukonError> {
    let dir = yukon_dir_path(data_dir);
    make_owner_only_dir(&dir).map_err(|e| {
        YukonError::new("yukon_cache_io", format!("Could not create yukon dir: {e}"))
    })?;
    let path = cache_file_path(data_dir);
    reject_symlink_path(&path).map_err(|_| {
        YukonError::new(
            "yukon_cache_symlink",
            "Yukon offline cache path cannot be a symlink.",
        )
    })?;
    let bytes = serde_json::to_vec_pretty(cache)
        .map_err(|e| YukonError::new("yukon_cache_io", format!("Could not encode cache: {e}")))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| YukonError::new("yukon_cache_io", format!("Could not save cache: {e}")))
}

/// Clears saved offline Yukon catalog/history cache, shared ledger, and non-dispatched local ops
/// while preserving any dispatched/reconciling recovery locks.
pub fn clear_offline_data_in(data_dir: &Path, clear_ledger: bool) -> Result<usize, YukonError> {
    let path = cache_file_path(data_dir);
    if regular_file_present(&path, "yukon_cache_symlink", "offline cache")?
        && let Err(e) = fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(YukonError::new(
            "yukon_cache_io",
            format!("Could not clear cache: {e}"),
        ));
    }
    if clear_ledger && ledger_present(data_dir)? {
        clear_shared_ledger(data_dir)?;
    }
    if ops_present(data_dir)? {
        clear_local_ops(data_dir)
    } else {
        Ok(0)
    }
}

/// Ingests decoded catalog tracks into `cache`, preserving existing cached track histories.
pub fn ingest_catalog_into_cache(
    cache: &mut YukonOfflineCache,
    tracks: Vec<YukonTrack>,
    fetched_at: String,
) {
    cache.version = YUKON_CACHE_VERSION;
    cache.catalog_fetched_at = Some(fetched_at);
    cache.tracks = tracks;
}

/// Ingests decoded track history & computed leaderboard into `cache` (bounded to 64 tracks).
pub fn ingest_history_into_cache(
    cache: &mut YukonOfflineCache,
    track_id: Uuid,
    submissions: Vec<YukonReceipt>,
    leaderboard: YukonLeaderboard,
    fetched_at: String,
) {
    let key = track_id.hyphenated().to_string();
    cache.histories.insert(
        key,
        YukonTrackCache {
            track_id,
            fetched_at: Some(fetched_at),
            submissions,
            leaderboard: Some(leaderboard),
        },
    );
    while cache.histories.len() > YUKON_CACHE_MAX_TRACKS {
        cache.histories.pop_first();
    }
}

/// Decodes raw catalog JSON bytes through `cloak_core::yukon::decode_catalog_bytes` and updates `cache`.
pub fn decode_and_ingest_catalog_bytes(
    cache: &mut YukonOfflineCache,
    bytes: &[u8],
    fetched_at: String,
) -> Result<usize, YukonError> {
    let tracks = decode_catalog_bytes(bytes)?;
    let count = tracks.len();
    ingest_catalog_into_cache(cache, tracks, fetched_at);
    Ok(count)
}

/// Decodes raw history JSON bytes through `decode_history_bytes` + `rank_leaderboard` and updates `cache`.
pub fn decode_and_ingest_history_bytes(
    cache: &mut YukonOfflineCache,
    track_id: Uuid,
    eval_key: &str,
    bytes: &[u8],
    fetched_at: String,
) -> Result<YukonLeaderboard, YukonError> {
    let submissions = decode_history_bytes(bytes, track_id)?;
    let leaderboard = rank_leaderboard(track_id, eval_key, &submissions);
    ingest_history_into_cache(
        cache,
        track_id,
        submissions,
        leaderboard.clone(),
        fetched_at,
    );
    Ok(leaderboard)
}

#[derive(Debug, Clone)]
pub struct YukonFetchConfig {
    pub api_base: String,
    pub guidance_url: String,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub via_tor: bool,
    pub tor_socks_proxy: Option<String>,
}

/// Spawns a policy-gated, generation-tagged, cancellable Yukon read (`Catalog`, `History`, or
/// `Guidance`) on `RuntimeBridge`. Refuses immediately when Offline Session is active, profile is
/// not `PrivateCloud`, or `via_tor` is requested without a live Tor SOCKS5 endpoint.
pub fn start_yukon_fetch_with_base_in(
    bridge: &RuntimeBridge,
    cfg: YukonFetchConfig,
    generation: u64,
    kind: YukonFetchKind,
) -> Result<(ActiveYukonFetch, smol::channel::Receiver<YukonFetchEvent>), YukonError> {
    if cfg.offline {
        return Err(YukonError::new(
            "yukon_policy_blocked",
            "Offline Session is on. Live Yukon reads are paused; saved offline cache remains readable.",
        ));
    }
    if cfg.profile != SecurityProfile::PrivateCloud {
        return Err(YukonError::new(
            "yukon_policy_blocked",
            "Public Yukon reads require Cloud allowed (PrivateCloud) in Settings.",
        ));
    }
    if cfg.via_tor
        && cfg
            .tor_socks_proxy
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(YukonError::new(
            "yukon_needs_tor",
            "Start managed Tor to read public Yukon data over Tor, or switch Yukon reads to direct HTTPS.",
        ));
    }
    let id = format!("yukon-desktop-{generation}-{}", Uuid::new_v4().simple());
    let request_id = Some(id.clone());
    let req = match kind {
        YukonFetchKind::Catalog => YukonRequest::Catalog { request_id },
        YukonFetchKind::History { track_id, eval_key } => YukonRequest::History {
            track_id,
            eval_key,
            request_id,
        },
        YukonFetchKind::Guidance => YukonRequest::Guidance { request_id },
    };
    let (tx, rx) = smol::channel::bounded(1);
    let join = bridge.spawn(async move {
        let ev = match run_with_base(
            &cfg.api_base,
            &cfg.guidance_url,
            cfg.profile,
            cfg.offline,
            cfg.via_tor,
            cfg.tor_socks_proxy.as_deref(),
            req,
        )
        .await
        {
            Ok(reply) => YukonFetchEvent::Completed {
                generation,
                reply: Box::new(reply),
            },
            Err(err) => YukonFetchEvent::Failed {
                generation,
                code: err.code,
                message: err.message,
            },
        };
        let _ = tx.send(ev).await;
    });
    Ok((
        ActiveYukonFetch {
            generation,
            request_id: id,
            abort: Some(join.abort_handle()),
        },
        rx,
    ))
}

impl DesktopService {
    fn with_yukon_unlocked<T>(
        &self,
        action: &str,
        f: impl FnOnce(&Path) -> Result<T, YukonError>,
    ) -> Result<T, YukonError> {
        self.yukon_posture(Some(action))?;
        f(&self.data_dir())
    }

    // Capture lock, profile, offline state and epoch under the same service lock.
    fn yukon_posture(
        &self,
        require_unlock_for: Option<&str>,
    ) -> Result<(SecurityProfile, bool, u64), YukonError> {
        self.with_inner(|g| {
            if g.meta.locked
                && let Some(action) = require_unlock_for
            {
                return Err(YukonError::new(
                    "yukon_locked",
                    format!("Unlock Cloak before {action}."),
                ));
            }
            Ok((
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
                g.meta.policy_epoch,
            ))
        })
    }

    fn yukon_submission_policy(&self, action: &str) -> Result<PolicySnapshot, YukonError> {
        let (profile, offline, epoch) = self.yukon_posture(Some(action))?;
        policy_snapshot_from_posture(profile, offline, epoch, Utc::now())
    }

    pub fn yukon_load_offline_state(&self, selected_track_id: Option<Uuid>) -> YukonOfflineState {
        load_offline_state_in(&self.data_dir(), selected_track_id)
    }

    pub fn yukon_save_offline_cache(&self, cache: &YukonOfflineCache) -> Result<(), YukonError> {
        self.with_yukon_unlocked("saving Yukon offline cache", |d| {
            save_offline_cache_in(d, cache)
        })
    }

    pub fn yukon_clear_offline_data(&self, clear_ledger: bool) -> Result<usize, YukonError> {
        self.with_yukon_unlocked("clearing Yukon offline data", |d| {
            clear_offline_data_in(d, clear_ledger)
        })
    }

    pub fn yukon_start_fetch(
        &self,
        generation: u64,
        kind: YukonFetchKind,
        via_tor: bool,
        tor_socks_proxy: Option<String>,
    ) -> Result<(ActiveYukonFetch, smol::channel::Receiver<YukonFetchEvent>), YukonError> {
        self.yukon_start_fetch_with_base(
            generation,
            DEFAULT_API_BASE.into(),
            DEFAULT_GUIDANCE_URL.into(),
            kind,
            via_tor,
            tor_socks_proxy,
        )
    }

    pub fn yukon_start_fetch_with_base(
        &self,
        generation: u64,
        api_base: String,
        guidance_url: String,
        kind: YukonFetchKind,
        via_tor: bool,
        tor_socks_proxy: Option<String>,
    ) -> Result<(ActiveYukonFetch, smol::channel::Receiver<YukonFetchEvent>), YukonError> {
        let (profile, offline, _) = self.yukon_posture(Some("fetching live Yukon data"))?;
        let cfg = YukonFetchConfig {
            api_base,
            guidance_url,
            profile,
            offline,
            via_tor,
            tor_socks_proxy,
        };
        start_yukon_fetch_with_base_in(self.runtime_bridge(), cfg, generation, kind)
    }

    pub fn yukon_inspect_checkout(
        &self,
        req: YukonCheckoutInspectRequest,
    ) -> Result<YukonCheckoutInspectReply, YukonError> {
        self.with_yukon_unlocked("inspecting a Yukon checkout", |_| inspect_checkout(req))
    }

    fn extend_yukon_private_terms(&self, terms: &mut Vec<String>) {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PartialPrivateWordsConfig {
            #[serde(default)]
            private_words: String,
        }
        let data_dir = self.data_dir();
        let ro_dir = self.with_inner(|g| g.readonly_host_dir.clone());
        for dir in std::iter::once(data_dir).chain(ro_dir) {
            let Ok(Some(bytes)) = read_bounded_regular_file_if_present(
                &dir.join("config.json"),
                2 * 1024 * 1024,
                "config.json",
            ) else {
                continue;
            };
            let Ok(cfg) = serde_json::from_slice::<PartialPrivateWordsConfig>(&bytes) else {
                continue;
            };
            for term in PrivacyShieldPolicy::parse_private_terms(&cfg.private_words) {
                if !terms.iter().any(|t| t.eq_ignore_ascii_case(&term)) {
                    terms.push(term);
                }
            }
        }
    }

    pub fn yukon_preflight_scan(
        &self,
        mut req: YukonPreflightRequest,
    ) -> Result<YukonPreflightReply, YukonError> {
        self.with_yukon_unlocked("running a Yukon preflight scan", |_| {
            self.extend_yukon_private_terms(&mut req.private_terms);
            preflight_scan(req)
        })
    }

    pub fn yukon_list_shared_ledger(
        &self,
        track_id: Option<&str>,
    ) -> Result<Vec<YukonLedgerEntry>, YukonError> {
        list_shared_ledger_readonly_in(&self.data_dir(), track_id)
    }

    pub fn yukon_upsert_shared_ledger(
        &self,
        entry: YukonLedgerEntry,
    ) -> Result<YukonLedgerEntry, YukonError> {
        self.with_yukon_unlocked("updating the Yukon ledger", |d| {
            upsert_shared_ledger(d, entry)
        })
    }

    pub fn yukon_delete_shared_ledger(&self, entry_id: Uuid) -> Result<bool, YukonError> {
        self.with_yukon_unlocked("deleting a Yukon ledger entry", |d| {
            delete_shared_ledger(d, entry_id)
        })
    }

    pub fn yukon_list_ops(
        &self,
        track_id: Option<Uuid>,
    ) -> Result<Vec<YukonSubmissionOp>, YukonError> {
        list_ops_readonly_in(&self.data_dir(), track_id)
    }

    pub fn yukon_stage_candidate(
        &self,
        req: YukonStageCandidateInput,
        proposed_by: Option<String>,
    ) -> Result<YukonSubmissionOp, YukonError> {
        self.with_yukon_unlocked("staging a Yukon candidate", |d| {
            stage_candidate(d, req, proposed_by)
        })
    }

    pub fn yukon_propose_submission(
        &self,
        req: YukonProposeSubmissionInput,
        private_terms: &[String],
        proposed_by: Option<String>,
    ) -> Result<YukonSubmissionOp, YukonError> {
        self.with_yukon_unlocked("proposing a Yukon submission", |d| {
            let mut merged = private_terms.to_vec();
            self.extend_yukon_private_terms(&mut merged);
            propose_submission(d, req, &merged, &[], proposed_by)
        })
    }

    pub fn yukon_approve_proposal(
        &self,
        op_id: Uuid,
        approving_principal_id: Uuid,
        approving_device_id: &str,
        ttl_secs: i64,
    ) -> Result<YukonSubmissionOp, YukonError> {
        let policy = self.yukon_submission_policy("approving a Yukon submission proposal")?;
        approve_proposal(
            &self.data_dir(),
            op_id,
            &policy,
            approving_principal_id,
            approving_device_id,
            ttl_secs,
            policy.captured_at,
        )
    }

    pub fn yukon_begin_single_dispatch(
        &self,
        op_id: Uuid,
        live_candidate_sha256: &str,
        trace_policy: Option<&YukonTracePolicyVerdict>,
    ) -> Result<YukonSubmissionOp, YukonError> {
        let policy = self.yukon_submission_policy("dispatching a Yukon submission")?;
        begin_single_dispatch(
            &self.data_dir(),
            op_id,
            &policy,
            live_candidate_sha256,
            trace_policy,
            policy.captured_at,
        )
    }

    pub fn yukon_reconcile_submission(
        &self,
        op_id: Uuid,
        receipts: &[YukonReceipt],
        solver_account_id: Option<Uuid>,
    ) -> Result<YukonSubmissionOp, YukonError> {
        self.with_yukon_unlocked("reconciling a Yukon submission", |d| {
            reconcile_submission(d, op_id, receipts, solver_account_id)
        })
    }

    pub fn yukon_withdraw_proposal(&self, op_id: Uuid) -> Result<YukonSubmissionOp, YukonError> {
        self.with_yukon_unlocked("withdrawing a Yukon proposal", |d| {
            withdraw_proposal(d, op_id)
        })
    }

    pub fn yukon_resolve_needs_attention(
        &self,
        op_id: Uuid,
        remote_submission_id: Option<Uuid>,
        resolution_note: &str,
    ) -> Result<YukonSubmissionOp, YukonError> {
        self.with_yukon_unlocked("resolving a Yukon submission", |d| {
            resolve_needs_attention(d, op_id, remote_submission_id, resolution_note)
        })
    }

    pub fn yukon_verify_trace_policy(
        &self,
        cli_version: &str,
        policy_json: &str,
    ) -> Result<YukonTracePolicyVerdict, YukonError> {
        parse_yukon_trace_policy(cli_version, policy_json)
    }

    pub fn yukon_dispatch_ops(
        &self,
        action: &str,
        params: Value,
        private_terms: &[String],
    ) -> Result<Value, YukonError> {
        let listing = action.trim().eq_ignore_ascii_case("list");
        let (profile, offline, policy_epoch) = self.yukon_posture(
            (!listing).then_some("modifying or approving Yukon submission operations"),
        )?;
        let mut merged = private_terms.to_vec();
        self.extend_yukon_private_terms(&mut merged);
        dispatch_yukon_ops_action(
            &self.data_dir(),
            action,
            params,
            profile,
            offline,
            policy_epoch,
            &merged,
        )
    }
}
