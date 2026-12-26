//! Headless Yukon cache/ops storage helpers, fetch engine, chart math, timing parsers,
//! phase labels, and `/break-ui` preview payloads for `cloak-pack-work-markets`.

use cloak_core::PrivacyShieldPolicy;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use cloak_core::yukon::{
    self as yk, YukonError, YukonLeaderboard, YukonLedgerEntry, YukonReceipt, YukonReply,
    YukonRequest, YukonTrack, decode_history_bytes,
};
use cloak_core::yukon_ops::{self as yko, YukonOpPhase, YukonSubmissionOp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const YUKON_CACHE_VERSION: u32 = 1;
pub const YUKON_CACHE_FILENAME: &str = "workbench-cache.json";
pub const YUKON_CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const YUKON_CACHE_MAX_TRACKS: usize = 64;

pub const YUKON_LENSES: &[(u8, &str)] = &[
    (0, "Profiler"),
    (1, "Transfer"),
    (2, "Systems"),
    (3, "Contrarian"),
];
pub const YUKON_LENS_WIRE: [&str; 4] = ["profiler", "transfer", "systems", "contrarian"];
pub const YUKON_DEF_POLICY: &str = "{\"traceCapture\": false, \"telemetry\": false}";
pub const YUKON_INPUT_SPECS: [(&str, &str, usize); 13] = [
    ("Filter Yukon tracks by title, ID, or rule...", "", 256),
    ("Choose a local Yukon checkout directory…", "", 4_096),
    (
        "Optional comma-separated editablePaths (blank = labinius.fast pinned scope)",
        "",
        2_048,
    ),
    (
        "Hypothesis (e.g. Unroll inner GF(2^128) loop with NEON pmull)",
        "",
        1_024,
    ),
    ("Target file (e.g. solution-arm/src/lib.rs)", "", 512),
    ("Baseline ms (unverified local estimate)", "", 64),
    (
        "Optional comma-separated local trial ms (e.g. 1.91, 1.88, 1.85)",
        "",
        512,
    ),
    ("Model attribution (e.g. claude-opus-4-6)", "", 128),
    ("Harness attribution (e.g. cloak-agent-v1)", "", 128),
    (
        "Public submission note (scanned by Privacy Shield before staging)",
        "",
        4_096,
    ),
    ("Yukon CLI version (e.g. yukon 0.4.2)", "yukon 0.4.2", 128),
    (YUKON_DEF_POLICY, YUKON_DEF_POLICY, 16_384),
    ("Find an agent, experiment or result…", "", 256),
];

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
    #[serde(default, serialize_with = "serialize_receipts")]
    pub submissions: Vec<YukonReceipt>,
    pub leaderboard: Option<YukonLeaderboard>,
}

// Core omits the raw status from its public projection. Preserve it across restarts
// so a saved receipt can be compared with the next history response.
#[derive(Serialize)]
struct CachedReceipt<'a> {
    #[serde(flatten)]
    receipt: &'a YukonReceipt,
    status: &'a Option<String>,
}

fn cached_receipt(receipt: &YukonReceipt) -> CachedReceipt<'_> {
    CachedReceipt {
        receipt,
        status: &receipt.status,
    }
}

fn serialize_receipts<S: serde::Serializer>(
    rows: &[YukonReceipt],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(rows.iter().map(cached_receipt))
}

fn serialize_receipt<S: serde::Serializer>(
    receipt: &YukonReceipt,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    cached_receipt(receipt).serialize(serializer)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonPinnedReceipt {
    pub track_id: Uuid,
    pub pinned_at: String,
    pub last_seen_at: String,
    #[serde(default)]
    pub missing_since: Option<String>,
    #[serde(default)]
    pub upstream_edited: bool,
    #[serde(serialize_with = "serialize_receipt")]
    pub receipt: YukonReceipt,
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
    #[serde(default)]
    pub pinned_receipts: BTreeMap<String, YukonPinnedReceipt>,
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
            pinned_receipts: BTreeMap::new(),
        }
    }
}

impl YukonOfflineCache {
    pub fn track_history(&self, track_id: Uuid) -> Option<&YukonTrackCache> {
        self.histories.get(&track_id.hyphenated().to_string())
    }

    pub fn pinned_receipt(&self, track_id: Uuid) -> Option<&YukonPinnedReceipt> {
        self.pinned_receipts.get(&track_id.to_string())
    }
}

pub fn pin_receipt_into_cache(
    cache: &mut YukonOfflineCache,
    track_id: Uuid,
    receipt: YukonReceipt,
    now: String,
) {
    let last_seen_at = cache
        .track_history(track_id)
        .and_then(|history| history.fetched_at.clone())
        .unwrap_or_else(|| now.clone());
    cache.pinned_receipts.insert(
        track_id.to_string(),
        YukonPinnedReceipt {
            track_id,
            pinned_at: now,
            last_seen_at,
            missing_since: None,
            upstream_edited: false,
            receipt,
        },
    );
}

pub fn unpin_receipt_from_cache(cache: &mut YukonOfflineCache, track_id: Uuid) -> bool {
    cache
        .pinned_receipts
        .remove(&track_id.to_string())
        .is_some()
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

pub fn yerr(code: &'static str, msg: impl Into<String>) -> YukonError {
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

pub fn load_cache_readonly(dir: &Path) -> Result<YukonOfflineCache, YukonError> {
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

pub fn list_shared_ledger_readonly(
    dir: &Path,
    track_id: Option<&str>,
) -> Result<Vec<YukonLedgerEntry>, YukonError> {
    list_readonly_guarded(
        dir,
        "ledger.json",
        "yukon_ledger_error",
        "shared ledger",
        || yk::list_shared_ledger(dir, track_id),
    )
}

pub fn list_ops_readonly(
    dir: &Path,
    track_id: Option<Uuid>,
) -> Result<Vec<YukonSubmissionOp>, YukonError> {
    list_readonly_guarded(dir, "ops.json", "yukon_ops_storage", "ops journal", || {
        yko::list_ops(dir, track_id)
    })
}

pub fn load_offline_state_readonly(
    dir: &Path,
    selected_track_id: Option<Uuid>,
) -> YukonOfflineState {
    fn take<T: Default>(res: Result<T, YukonError>, err: &mut Option<String>) -> T {
        res.unwrap_or_else(|e| {
            err.get_or_insert(e.message);
            T::default()
        })
    }
    let mut error = None;
    let cache = take(load_cache_readonly(dir), &mut error);
    let ledger = take(list_shared_ledger_readonly(dir, None), &mut error);
    let ops = take(list_ops_readonly(dir, None), &mut error);
    let load_state = classify_yukon_load_state(&cache, selected_track_id, error.as_deref(), None);
    YukonOfflineState {
        cache,
        ledger,
        ops,
        load_state,
        error,
    }
}

pub fn save_offline_cache_in(dir: &Path, cache: &YukonOfflineCache) -> Result<(), YukonError> {
    make_owner_only_dir(&dir.join("yukon"))
        .map_err(|e| yerr("yukon_cache_io", format!("Could not create yukon dir: {e}")))?;
    let path = yukon_path(dir, YUKON_CACHE_FILENAME);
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
}

pub fn clear_offline_data_in(dir: &Path, clear_ledger: bool) -> Result<usize, YukonError> {
    let p = yukon_path(dir, YUKON_CACHE_FILENAME);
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
            &yukon_path(dir, "ledger.json"),
            "yukon_ledger_error",
            "shared ledger",
        )?
    {
        yk::clear_shared_ledger(dir)?;
    }
    if regular_file_present(
        &yukon_path(dir, "ops.json"),
        "yukon_ops_storage",
        "ops journal",
    )? {
        yko::clear_local_ops(dir)
    } else {
        Ok(0)
    }
}

pub fn extend_private_terms_from_dirs(
    dirs: impl IntoIterator<Item = PathBuf>,
    terms: &mut Vec<String>,
) {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PartialWords {
        #[serde(default)]
        private_words: String,
    }
    for dir in dirs {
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

pub fn validate_fetch_posture(
    profile: SecurityProfile,
    offline: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<(), YukonError> {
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
    if via_tor && tor_socks_proxy.is_none_or(|s| s.trim().is_empty()) {
        return Err(yerr(
            "yukon_needs_tor",
            "Start managed Tor to read public Yukon data over Tor, or switch Yukon reads to direct HTTPS.",
        ));
    }
    Ok(())
}

pub fn build_yukon_request(generation: u64, kind: YukonFetchKind) -> (String, YukonRequest) {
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
    (id, req)
}

pub async fn execute_yukon_fetch(
    generation: u64,
    profile: SecurityProfile,
    offline: bool,
    via_tor: bool,
    tor_socks_proxy: Option<String>,
    req: YukonRequest,
) -> YukonFetchEvent {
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
    match res {
        Ok(r) => YukonFetchEvent::Completed {
            generation,
            reply: Box::new(r),
        },
        Err(e) => YukonFetchEvent::Failed {
            generation,
            code: e.code,
            message: e.message,
        },
    }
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
    let key = track_id.hyphenated().to_string();
    if let Some(pinned) = cache.pinned_receipts.get_mut(&key) {
        let saved = &pinned.receipt;
        if let Some(fresh) = submissions.iter().find(|r| r.id == saved.id) {
            pinned.last_seen_at = fetched_at.clone();
            pinned.missing_since = None;
            pinned.upstream_edited = fresh.score != saved.score
                || fresh.status != saved.status
                || fresh.decision != saved.decision
                || fresh.promotion_status != saved.promotion_status
                || fresh.evaluated_rev != saved.evaluated_rev
                || fresh.promoted_rev != saved.promoted_rev;
        } else {
            pinned
                .missing_since
                .get_or_insert_with(|| fetched_at.clone());
        }
    }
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

pub const fn op_phase_lbl(p: YukonOpPhase) -> &'static str {
    match p {
        YukonOpPhase::Staged => "Staged",
        YukonOpPhase::PendingOwnerApproval => "Pending owner approval",
        YukonOpPhase::Approved => "Approved",
        YukonOpPhase::Dispatched => "Dispatched",
        YukonOpPhase::CheckingSubmission => "Checking submission",
        YukonOpPhase::NeedsAttention => "Needs attention",
        YukonOpPhase::Accepted => "Accepted",
        YukonOpPhase::Rejected => "Rejected",
        YukonOpPhase::Promoted => "Promoted",
        YukonOpPhase::Cancelled => "Cancelled",
        YukonOpPhase::Withdrawn => "Withdrawn",
    }
}

pub fn chart_range(vals: impl Iterator<Item = f64>) -> (f64, f64) {
    vals.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    })
}

pub fn norm_axis(v: f64, (lo, hi): (f64, f64)) -> f64 {
    let s = hi - lo;
    if !s.is_finite() || s.abs() < 1e-12 {
        0.5
    } else {
        let n = (v - lo) / s;
        if n.is_finite() { n.clamp(0., 1.) } else { 0.5 }
    }
}

pub fn parse_pos_ms(s: &str) -> Result<f64, String> {
    let t = s.trim();
    t.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
        .ok_or_else(|| t.into())
}

pub fn parse_opt_ms(s: &str) -> Result<Option<f64>, String> {
    let t = s.trim();
    if t.is_empty() {
        Ok(None)
    } else {
        parse_pos_ms(t).map(Some)
    }
}

pub fn parse_trial_ms(s: &str) -> Result<Vec<f64>, String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(parse_pos_ms)
        .collect()
}

pub fn downsample_indices(
    meta: &[(Uuid, bool, bool)],
    max: usize,
    sel: Option<Uuid>,
) -> Vec<usize> {
    if meta.len() <= max || max == 0 {
        return (0..meta.len()).collect();
    }
    let sel_i = sel.and_then(|rid| meta.iter().position(|(id, _, _)| *id == rid));
    if max == 1 {
        return sel_i
            .or_else(|| meta.iter().rposition(|(_, _, rec)| *rec))
            .or_else(|| meta.len().checked_sub(1))
            .into_iter()
            .collect();
    }
    let (last, mut keep) = (meta.len() - 1, BTreeSet::new());
    let push = |keep: &mut BTreeSet<usize>, i: usize| {
        if keep.len() < max {
            keep.insert(i);
        }
    };
    for i in [
        sel_i,
        Some(last),
        meta.iter().rposition(|(_, _, rec)| *rec),
        Some(0),
    ]
    .into_iter()
    .flatten()
    {
        push(&mut keep, i);
    }
    for i in (0..meta.len()).rev().filter(|&i| meta[i].1 || meta[i].2) {
        push(&mut keep, i);
    }
    if keep.len() < max {
        let slots = max - keep.len();
        for s in 1..=slots {
            push(&mut keep, (s * last) / (slots + 1));
        }
        for i in (0..meta.len()).rev() {
            push(&mut keep, i);
        }
    }
    keep.into_iter().collect()
}

pub fn preview_cache_payloads(worst: bool) -> (String, Vec<(Uuid, String, &'static str)>, String) {
    const ARM: &str = "7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6";
    const AEV: &str = "11111111-1111-1111-1111-111111111111";
    const PAR: &str = "22222222-2222-2222-2222-222222222222";
    const PEV: &str = "33333333-3333-3333-3333-333333333333";
    const HA: &str = concat!(
        r#"{"submissions":[{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1","solverUsername":"preview-alice","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","officialScoreExact":"2.45"},"#,
        r#"{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb2","solverUsername":"preview-bob","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","promotionStatus":"promoted","#,
        r#""officialScoreExact":"1.82"}]}"#
    );
    const HP: &str = concat!(
        r#"{"submissions":[{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc1","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd1","solverUsername":"pareto-fast","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","promotionStatus":"promoted","#,
        r#""objectiveScores":[1.4,92.5]},{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc2","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd2","solverUsername":"pareto-accurate","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","objectiveScores":[2.8,97.1]},"#,
        r#"{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc3","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd3","solverUsername":"pareto-dominated","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:03:00Z","objectiveScores":[3.5,90.0]}]}"#
    );
    let nm = if worst {
        "labinius-fast-arm-preview-with-very-long-unbreakable-benchmark-identifier"
    } else {
        "labinius-fast-arm"
    };
    let cat = format!(
        concat!(
            r#"{{"benchmarks":[{{"id":"{0}","name":"{1}","status":"open","hidden":false,"activeEvaluationId":"{2}","#,
            r#""mode":"scalar","direction":"-","currentBestScoreExact":"1.82","editablePaths":["solution-arm"]}},"#,
            r#"{{"id":"{3}","name":"kv-cache-pareto-preview","status":"open","hidden":false,"activeEvaluationId":"{4}","#,
            r#""mode":"pareto","objectives":[{{"name":"Latency (ms)","direction":"-"}},"#,
            r#"{{"name":"Accuracy (%)","direction":"+"}}],"editablePaths":["solution"]}}]}}"#
        ),
        ARM, nm, AEV, PAR, PEV
    );
    let histories = vec![
        (
            Uuid::parse_str(ARM).expect("uuid"),
            format!("{AEV}:scalar:-"),
            HA,
        ),
        (
            Uuid::parse_str(PAR).expect("uuid"),
            format!("{PEV}:pareto:-+"),
            HP,
        ),
    ];
    (cat, histories, "2026-01-01T00:00:00Z".into())
}

pub fn build_preview_cache(worst: bool) -> YukonOfflineCache {
    let (cat, histories, ts) = preview_cache_payloads(worst);
    let mut c = YukonOfflineCache::default();
    let _ = decode_and_ingest_catalog_bytes(&mut c, cat.as_bytes(), ts.clone());
    for (tid, ek, raw) in histories {
        let _ = decode_and_ingest_history_bytes(&mut c, tid, &ek, raw.as_bytes(), ts.clone());
    }
    c
}

pub fn build_yukon_chat_prompt(tid: &str, title: &str, measure: &str, reqs: &str) -> String {
    format!(
        "Isolated Yukon research brief (personal AI Profile & Memory excluded):\n\
         Track: {title} ({tid})\nMeasure: {measure}\nHardware notes: {reqs}\n\
         Help design a falsifiable optimization hypothesis and local 5-trial test plan."
    )
}
