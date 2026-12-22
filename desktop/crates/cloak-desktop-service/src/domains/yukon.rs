//! 3-OS Work -> Yukon Research Workbench service wrapper (`cloak_core::yukon` + `yukon_ops`).
//!
//! Guarantees side-effect-free reads on blank profiles, five distinct `YukonLoadState` variants,
//! generation-guarded cancellable fetches, and owner-only atomic cache persistence.

pub use cloak_core::yukon::{
    YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonError, YukonFrontierPoint,
    YukonLeaderboard, YukonLedgerEntry, YukonPreflightReply, YukonPreflightRequest, YukonReceipt,
    YukonReply, YukonTrack, cancel_request, decode_history_bytes, valid_external_url,
};
pub use cloak_core::yukon_ops::{
    YukonOpPhase, YukonProposeSubmissionInput, YukonStageCandidateInput, YukonSubmissionOp,
    YukonTracePolicyVerdict,
};

use chrono::Utc;
use cloak_core::PrivacyShieldPolicy;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use cloak_core::{yukon as yk, yukon_ops as yko};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::service::{DesktopService, wire_to_profile};

const YUKON_CACHE_VERSION: u32 = 1;
const YUKON_CACHE_FILENAME: &str = "workbench-cache.json";
const YUKON_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const YUKON_CACHE_MAX_TRACKS: usize = 64;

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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonTrackCache {
    pub track_id: Uuid,
    pub fetched_at: Option<String>,
    #[serde(default)]
    pub submissions: Vec<YukonReceipt>,
    pub leaderboard: Option<YukonLeaderboard>,
}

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

pub struct ActiveYukonFetch {
    pub generation: u64,
    pub request_id: String,
    abort: Option<tokio::task::AbortHandle>,
}

impl ActiveYukonFetch {
    pub fn cancel(&mut self) {
        cancel_request(&self.request_id);
        if let Some(h) = self.abort.take() {
            h.abort();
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

fn yerr(code: &'static str, msg: impl Into<String>) -> YukonError {
    YukonError::new(code, msg)
}

pub fn classify_yukon_load_state(
    cache: &YukonOfflineCache,
    selected_track_id: Option<Uuid>,
    last_error: Option<&str>,
    partial_warning: Option<&str>,
) -> YukonLoadState {
    let err = last_error.map(str::trim).filter(|s| !s.is_empty());
    let warn = partial_warning.map(str::trim).filter(|s| !s.is_empty());
    if cache.tracks.is_empty() {
        return match (err, cache.catalog_fetched_at.is_some()) {
            (Some(r), _) => YukonLoadState::Failed {
                reason: r.to_owned(),
            },
            (None, true) => YukonLoadState::Empty,
            (None, false) => YukonLoadState::NotLoaded,
        };
    }
    let missing = selected_track_id.is_some_and(|id| {
        cache
            .track_history(id)
            .is_none_or(|h| h.fetched_at.is_none() && h.submissions.is_empty())
    });
    if err.is_some() || warn.is_some() || missing {
        YukonLoadState::Partial
    } else {
        YukonLoadState::OfflineCached
    }
}

fn yukon_path(dir: &Path, name: &str) -> PathBuf {
    dir.join("yukon").join(name)
}

fn regular_file_present(path: &Path, code: &'static str, label: &str) -> Result<bool, YukonError> {
    let check = |t: &Path, dir: bool, item: &str| -> Result<bool, YukonError> {
        let kind = match fs::symlink_metadata(t) {
            Ok(m) => m.file_type(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(yerr(code, format!("Could not inspect Yukon {item}: {e}"))),
        };
        let wrong = if dir { !kind.is_dir() } else { !kind.is_file() };
        if kind.is_symlink() || wrong || reject_symlink_path(t).is_err() {
            return Err(yerr(
                code,
                format!("Yukon {item} must not be or contain a symlink."),
            ));
        }
        Ok(true)
    };
    if let Some(p) = path.parent()
        && !check(p, true, &format!("directory for {label}"))?
    {
        return Ok(false);
    }
    check(path, false, label)
}

fn load_cache_readonly(dir: &Path) -> Result<YukonOfflineCache, YukonError> {
    let path = yukon_path(dir, YUKON_CACHE_FILENAME);
    if !regular_file_present(&path, "yukon_cache_symlink", "offline cache")? {
        return Ok(YukonOfflineCache::default());
    }
    let Some(bytes) =
        read_bounded_regular_file_if_present(&path, YUKON_CACHE_MAX_BYTES, "yukon offline cache")
            .map_err(|e| {
            let low = e.to_string().to_ascii_lowercase();
            let code = if low.contains("exceed") {
                "yukon_cache_oversized"
            } else if low.contains("symlink") {
                "yukon_cache_symlink"
            } else {
                "yukon_cache_io"
            };
            yerr(code, format!("Could not read Yukon offline cache: {e}"))
        })?
    else {
        return Ok(YukonOfflineCache::default());
    };
    serde_json::from_slice(&bytes).map_err(|_| {
        yerr(
            "yukon_cache_corrupt",
            "Saved Yukon offline cache is unreadable. Refresh or clear cached data.",
        )
    })
}

fn list_readonly_guarded<T>(
    dir: &Path,
    file: &str,
    code: &'static str,
    label: &str,
    read: impl FnOnce() -> Result<Vec<T>, YukonError>,
) -> Result<Vec<T>, YukonError> {
    if !regular_file_present(&yukon_path(dir, file), code, label)? {
        return Ok(Vec::new());
    }
    read()
}

pub fn ingest_catalog_into_cache(
    cache: &mut YukonOfflineCache,
    tracks: Vec<YukonTrack>,
    fetched_at: String,
) {
    (cache.version, cache.catalog_fetched_at, cache.tracks) =
        (YUKON_CACHE_VERSION, Some(fetched_at), tracks);
}

pub fn ingest_history_into_cache(
    cache: &mut YukonOfflineCache,
    track_id: Uuid,
    submissions: Vec<YukonReceipt>,
    leaderboard: YukonLeaderboard,
    fetched_at: String,
) {
    cache.histories.insert(
        track_id.hyphenated().to_string(),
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

pub fn decode_and_ingest_catalog_bytes(
    cache: &mut YukonOfflineCache,
    bytes: &[u8],
    fetched_at: String,
) -> Result<usize, YukonError> {
    let tracks = yk::decode_catalog_bytes(bytes)?;
    let n = tracks.len();
    ingest_catalog_into_cache(cache, tracks, fetched_at);
    Ok(n)
}

pub fn decode_and_ingest_history_bytes(
    cache: &mut YukonOfflineCache,
    track_id: Uuid,
    eval_key: &str,
    bytes: &[u8],
    fetched_at: String,
) -> Result<YukonLeaderboard, YukonError> {
    let subs = decode_history_bytes(bytes, track_id)?;
    let lb = yk::rank_leaderboard(track_id, eval_key, &subs);
    ingest_history_into_cache(cache, track_id, subs, lb.clone(), fetched_at);
    Ok(lb)
}

macro_rules! yukon_unlocked_ops {
    ($(
        pub fn $name:ident(&$this:ident $(, $arg:ident: $ty:ty)*)
            -> Result<$ret:ty, YukonError> [$act:literal] |$d:ident| $body:expr;
    )+) => {
        $(
            pub fn $name(&$this $(, $arg: $ty)*) -> Result<$ret, YukonError> {
                $this.with_yukon_unlocked($act, |$d| $body)
            }
        )+
    };
}

impl DesktopService {
    fn yukon_posture(&self, action: &str) -> Result<(SecurityProfile, bool, u64), YukonError> {
        self.with_inner(|g| {
            if g.meta.locked {
                return Err(yerr(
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

    fn with_yukon_unlocked<T>(
        &self,
        action: &str,
        f: impl FnOnce(&Path) -> Result<T, YukonError>,
    ) -> Result<T, YukonError> {
        self.yukon_posture(action)?;
        f(&self.data_dir())
    }

    fn extend_yukon_private_terms(&self, terms: &mut Vec<String>) {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PartialWords {
            #[serde(default)]
            private_words: String,
        }
        let ro = self.with_inner(|g| g.readonly_host_dir.clone());
        for dir in std::iter::once(self.data_dir()).chain(ro) {
            let Ok(Some(b)) = read_bounded_regular_file_if_present(
                &dir.join("config.json"),
                2 * 1024 * 1024,
                "config.json",
            ) else {
                continue;
            };
            if let Ok(cfg) = serde_json::from_slice::<PartialWords>(&b) {
                for t in PrivacyShieldPolicy::parse_private_terms(&cfg.private_words) {
                    if !terms.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                        terms.push(t);
                    }
                }
            }
        }
    }

    pub fn yukon_load_offline_state(&self, selected_track_id: Option<Uuid>) -> YukonOfflineState {
        fn take<T: Default>(res: Result<T, YukonError>, err: &mut Option<String>) -> T {
            res.unwrap_or_else(|e| {
                err.get_or_insert(e.message);
                T::default()
            })
        }
        let mut error = None;
        let cache = take(load_cache_readonly(&self.data_dir()), &mut error);
        let ledger = take(self.yukon_list_shared_ledger(None), &mut error);
        let ops = take(self.yukon_list_ops(None), &mut error);
        let load_state =
            classify_yukon_load_state(&cache, selected_track_id, error.as_deref(), None);
        YukonOfflineState {
            cache,
            ledger,
            ops,
            load_state,
            error,
        }
    }

    pub fn yukon_save_offline_cache(&self, cache: &YukonOfflineCache) -> Result<(), YukonError> {
        self.with_yukon_unlocked("saving Yukon offline cache", |d| {
            make_owner_only_dir(&d.join("yukon"))
                .map_err(|e| yerr("yukon_cache_io", format!("Could not create yukon dir: {e}")))?;
            let path = yukon_path(d, YUKON_CACHE_FILENAME);
            reject_symlink_path(&path).map_err(|_| {
                yerr(
                    "yukon_cache_symlink",
                    "Yukon offline cache path cannot be a symlink.",
                )
            })?;
            let bytes = serde_json::to_vec_pretty(cache)
                .map_err(|e| yerr("yukon_cache_io", format!("Could not encode cache: {e}")))?;
            write_owner_only_atomically(&path, &bytes)
                .map_err(|e| yerr("yukon_cache_io", format!("Could not save cache: {e}")))
        })
    }

    pub fn yukon_clear_offline_data(&self, clear_ledger: bool) -> Result<usize, YukonError> {
        self.with_yukon_unlocked("clearing Yukon offline data", |d| {
            let p = yukon_path(d, YUKON_CACHE_FILENAME);
            if regular_file_present(&p, "yukon_cache_symlink", "offline cache")?
                && let Err(e) = fs::remove_file(&p)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(yerr(
                    "yukon_cache_io",
                    format!("Could not clear cache: {e}"),
                ));
            }
            if clear_ledger
                && regular_file_present(
                    &yukon_path(d, "ledger.json"),
                    "yukon_ledger_error",
                    "shared ledger",
                )?
            {
                yk::clear_shared_ledger(d)?;
            }
            if regular_file_present(
                &yukon_path(d, "ops.json"),
                "yukon_ops_storage",
                "ops journal",
            )? {
                yko::clear_local_ops(d)
            } else {
                Ok(0)
            }
        })
    }

    pub fn yukon_start_fetch(
        &self,
        generation: u64,
        kind: YukonFetchKind,
        via_tor: bool,
        tor_socks_proxy: Option<String>,
    ) -> Result<(ActiveYukonFetch, smol::channel::Receiver<YukonFetchEvent>), YukonError> {
        let (profile, offline, _) = self.yukon_posture("fetching live Yukon data")?;
        if offline {
            return Err(yerr(
                "yukon_policy_blocked",
                "Offline Session is on. Live Yukon reads are paused; saved offline cache remains readable.",
            ));
        }
        if profile != SecurityProfile::PrivateCloud {
            return Err(yerr(
                "yukon_policy_blocked",
                "Public Yukon reads require Cloud allowed (PrivateCloud) in Settings.",
            ));
        }
        if via_tor
            && tor_socks_proxy
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(yerr(
                "yukon_needs_tor",
                "Start managed Tor to read public Yukon data over Tor, or switch Yukon reads to direct HTTPS.",
            ));
        }
        let id = format!("yukon-desktop-{generation}-{}", Uuid::new_v4().simple());
        let request_id = Some(id.clone());
        let req = match kind {
            YukonFetchKind::Catalog => yk::YukonRequest::Catalog { request_id },
            YukonFetchKind::History { track_id, eval_key } => yk::YukonRequest::History {
                track_id,
                eval_key,
                request_id,
            },
            YukonFetchKind::Guidance => yk::YukonRequest::Guidance { request_id },
        };
        let (tx, rx) = smol::channel::bounded(1);
        let join = self.runtime_bridge().spawn(async move {
            let res = yk::run_with_base(
                yk::DEFAULT_API_BASE,
                yk::DEFAULT_GUIDANCE_URL,
                profile,
                offline,
                via_tor,
                tor_socks_proxy.as_deref(),
                req,
            )
            .await;
            let ev = match res {
                Ok(r) => YukonFetchEvent::Completed {
                    generation,
                    reply: Box::new(r),
                },
                Err(e) => YukonFetchEvent::Failed {
                    generation,
                    code: e.code,
                    message: e.message,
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

    pub fn yukon_list_shared_ledger(
        &self,
        track_id: Option<&str>,
    ) -> Result<Vec<YukonLedgerEntry>, YukonError> {
        let dir = self.data_dir();
        list_readonly_guarded(
            &dir,
            "ledger.json",
            "yukon_ledger_error",
            "shared ledger",
            || yk::list_shared_ledger(&dir, track_id),
        )
    }

    pub fn yukon_list_ops(
        &self,
        track_id: Option<Uuid>,
    ) -> Result<Vec<YukonSubmissionOp>, YukonError> {
        let dir = self.data_dir();
        list_readonly_guarded(&dir, "ops.json", "yukon_ops_storage", "ops journal", || {
            yko::list_ops(&dir, track_id)
        })
    }

    yukon_unlocked_ops! {
        pub fn yukon_inspect_checkout(&self, req: YukonCheckoutInspectRequest)
            -> Result<YukonCheckoutInspectReply, YukonError>
            ["inspecting a Yukon checkout"] |_d| yk::inspect_checkout(req);
        pub fn yukon_upsert_shared_ledger(&self, entry: YukonLedgerEntry)
            -> Result<YukonLedgerEntry, YukonError>
            ["updating the Yukon ledger"] |d| yk::upsert_shared_ledger(d, entry);
        pub fn yukon_delete_shared_ledger(&self, entry_id: Uuid) -> Result<bool, YukonError>
            ["deleting a Yukon ledger entry"] |d| yk::delete_shared_ledger(d, entry_id);
        pub fn yukon_stage_candidate(&self, req: YukonStageCandidateInput, by: Option<String>)
            -> Result<YukonSubmissionOp, YukonError>
            ["staging a Yukon candidate"] |d| yko::stage_candidate(d, req, by);
        pub fn yukon_reconcile_submission(&self, op_id: Uuid, r: &[YukonReceipt], sid: Option<Uuid>)
            -> Result<YukonSubmissionOp, YukonError>
            ["reconciling a Yukon submission"] |d| yko::reconcile_submission(d, op_id, r, sid);
        pub fn yukon_withdraw_proposal(&self, op_id: Uuid) -> Result<YukonSubmissionOp, YukonError>
            ["withdrawing a Yukon proposal"] |d| yko::withdraw_proposal(d, op_id);
        pub fn yukon_resolve_needs_attention(&self, op_id: Uuid, rsid: Option<Uuid>, note: &str)
            -> Result<YukonSubmissionOp, YukonError>
            ["resolving a Yukon submission"] |d| yko::resolve_needs_attention(d, op_id, rsid, note);
        pub fn yukon_preflight_scan(&self, req: YukonPreflightRequest)
            -> Result<YukonPreflightReply, YukonError>
            ["running a Yukon preflight scan"] |_d| {
                let mut req = req;
                self.extend_yukon_private_terms(&mut req.private_terms);
                yk::preflight_scan(req)
            };
        pub fn yukon_propose_submission(&self, req: YukonProposeSubmissionInput, terms: &[String], by: Option<String>)
            -> Result<YukonSubmissionOp, YukonError>
            ["proposing a Yukon submission"] |d| {
                let mut merged = terms.to_vec();
                self.extend_yukon_private_terms(&mut merged);
                yko::propose_submission(d, req, &merged, &[], by)
            };
    }

    pub fn yukon_approve_proposal(
        &self,
        op_id: Uuid,
        approving_principal_id: Uuid,
        approving_device_id: &str,
        ttl_secs: i64,
    ) -> Result<YukonSubmissionOp, YukonError> {
        let (profile, offline, epoch) =
            self.yukon_posture("approving a Yukon submission proposal")?;
        let policy = yko::policy_snapshot_from_posture(profile, offline, epoch, Utc::now())?;
        yko::approve_proposal(
            &self.data_dir(),
            op_id,
            &policy,
            approving_principal_id,
            approving_device_id,
            ttl_secs,
            policy.captured_at,
        )
    }

    pub fn yukon_verify_trace_policy(
        &self,
        cli_version: &str,
        policy_json: &str,
    ) -> Result<YukonTracePolicyVerdict, YukonError> {
        yko::parse_yukon_trace_policy(cli_version, policy_json)
    }
}
