//! Taskmarket 10x Protocol Depth, SQLite WAL Cache, Pooled Direct HTTP,
//! Rich Deliverable Previews, Agent Identity/Profile, Requester Trust,
//! Workspace Deliverable Scanner & Sandboxed MicroVM Grading Contracts.

use super::{
    BriefSafetyReport, CallerAuth, DirectApiAdapter, EvmSecp256k1Signer, PaymentSigner,
    RichTaskDetail, TASKMARKET_BASE_CHAIN_ID, TaskmarketController, TaskmarketError,
    UNTRUSTED_SUBMISSION_WARNING, check_task_margin_budget, installed_model_ids,
    is_valid_evm_address, j_bool, j_str, j_u64, keccak256_0x_bytes, network_spec_for_chain,
    parse_rich_task_list, quarantine_artifact_path, scan_submission_bytes_for_safety,
    sha256_hex_bytes, validate_taskmarket_path_id,
};
use crate::jcs::canonical_jcs_string;
use crate::private_inbox::is_refused_secret_file;
use crate::security_profile::SecurityProfile;
use crate::spend_guard::format_micro_usd;
use crate::storage;
use crate::taskmarket_tempo::{parse_csv_row, validate_presigned_url_dns};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use rand::RngCore;
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub const MAX_ARTIFACT_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_IMAGE_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PREVIEW_TEXT_CHARS: usize = 64_000;
const MAX_WAL_CACHE_ENTRIES: i64 = 512;

/// Pooled direct-HTTPS HTTP client (used ONLY when `require_tor == false`).
/// Tor requests ALWAYS build a fresh per-call `IsolateSOCKSAuth` client.
pub fn pooled_direct_http_client() -> Result<reqwest::Client, TaskmarketError> {
    static DIRECT_POOL: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    match DIRECT_POOL.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("pooled direct http client init: {e}"))
    }) {
        Ok(c) => Ok(c.clone()),
        Err(e) => Err(TaskmarketError::Http(e.clone())),
    }
}

// ---- Exact Official `@lucid-agents/taskmarket@1.72.0` EIP-191 Signing Builders ----

fn norm_lower(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn trim_nonempty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|v| !v.is_empty())
}

fn lower_ext(file_name: &str) -> String {
    Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn canonical_pitch_message(task_id: &str) -> String {
    format!("taskmarket:market:pitch:{}", task_id.trim())
}

pub fn canonical_select_worker_message(
    task_id: &str,
    pitch_id: &str,
    worker_address: &str,
) -> String {
    format!(
        "taskmarket:market:select-worker:{}:{}:{}",
        task_id.trim(),
        pitch_id.trim(),
        norm_lower(worker_address)
    )
}

pub fn canonical_campaign_entry_hash(task_id: &str, worker_address: &str) -> String {
    let pre = format!(
        "taskmarket:campaign-entry:{}:{}",
        norm_lower(task_id),
        norm_lower(worker_address)
    );
    keccak256_0x_bytes(pre.as_bytes())
}

pub fn canonical_campaign_enter_message(task_id: &str, entry_hash: &str, payout: &str) -> String {
    format!(
        "taskmarket:market:campaign-enter:{}:{}:{}",
        norm_lower(task_id),
        norm_lower(entry_hash),
        norm_lower(payout)
    )
}

pub fn canonical_campaign_workers_digest(workers: &[String]) -> String {
    let joined = workers
        .iter()
        .map(|w| norm_lower(w))
        .collect::<Vec<_>>()
        .join(",");
    keccak256_0x_bytes(joined.as_bytes())
}

pub fn canonical_campaign_action_message(
    kind: &str,
    task_id: &str,
    expires_at: u64,
    workers: Option<&[String]>,
) -> String {
    let base = format!(
        "taskmarket:market:{kind}:{}:{expires_at}",
        norm_lower(task_id)
    );
    if matches!(kind, "campaign-settle" | "campaign-reject") {
        format!(
            "{base}:{}",
            canonical_campaign_workers_digest(workers.unwrap_or(&[]))
        )
    } else {
        base
    }
}

pub fn canonical_request_revision_message(
    task_id: &str,
    expires_at: u64,
    feedback_hash: Option<&str>,
) -> String {
    let base = format!(
        "taskmarket:market:request-revision:{}:{expires_at}",
        task_id.trim()
    );
    match trim_nonempty(feedback_hash) {
        Some(h) => format!("{base}:{}", h.to_ascii_lowercase()),
        None => base,
    }
}

pub fn canonical_feedback_keccak_0x(feedback: &Value) -> Result<String, TaskmarketError> {
    let canon = canonical_jcs_string(feedback)
        .map_err(|e| TaskmarketError::InvalidState(format!("canonical feedback json: {e}")))?;
    Ok(keccak256_0x_bytes(canon.as_bytes()))
}

pub fn canonical_display_name_write_message(
    wallet_address: &str,
    display_name: Option<&str>,
    nonce: &str,
    expires_at: u64,
) -> String {
    format!(
        "Taskmarket: update wallet display name v1\nWallet: {}\nName: {}\nNonce: {}\nExpires: {}",
        norm_lower(wallet_address),
        display_name.unwrap_or("reset"),
        norm_lower(nonce),
        expires_at
    )
}

pub fn canonical_signed_write_message(
    header: &str,
    wallet_address: &str,
    action: &str,
    nonce: &str,
    expires_at: u64,
    change: &Value,
) -> Result<String, TaskmarketError> {
    let canon = canonical_jcs_string(change)
        .map_err(|e| TaskmarketError::InvalidState(format!("canonical change json: {e}")))?;
    Ok(format!(
        "{header}\nWallet: {}\nAction: {}\nNonce: {}\nExpires: {}\nChange: {}",
        norm_lower(wallet_address),
        action.trim(),
        norm_lower(nonce),
        expires_at,
        canon
    ))
}

fn fresh_nonce_0x() -> String {
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    format!("0x{}", hex::encode(raw))
}

// ---- SQLite WAL Cache (`<data_dir>/taskmarket/cache.sqlite`) ----

pub struct TaskmarketWalCache {
    conn: Connection,
}

impl TaskmarketWalCache {
    pub fn open(tm_dir: &Path) -> Result<Self, TaskmarketError> {
        fn jp(ctx: &str, e: impl std::fmt::Display) -> TaskmarketError {
            TaskmarketError::JournalPersistenceFailed(format!("{ctx}: {e}"))
        }
        storage::make_owner_only_dir(tm_dir).map_err(|e| jp("wal dir", e))?;
        let db_path = tm_dir.join("cache.sqlite");
        let conn = Connection::open(&db_path).map_err(|e| jp("open cache.sqlite", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600));
        }
        conn.busy_timeout(Duration::from_millis(2_000)).ok();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA temp_store=MEMORY;
             CREATE TABLE IF NOT EXISTS kv_cache (
                 cache_key TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 fetched_at_unix INTEGER NOT NULL,
                 ttl_secs INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_kv_cache_fetched ON kv_cache(fetched_at_unix);",
        )
        .map_err(|e| jp("init cache.sqlite", e))?;
        Ok(Self { conn })
    }

    pub fn get_fresh(&self, key: &str, now_unix: i64) -> Option<Value> {
        let (raw, fetched, ttl): (String, i64, i64) = self
            .conn
            .query_row(
                "SELECT payload_json, fetched_at_unix, ttl_secs FROM kv_cache WHERE cache_key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        (fetched <= now_unix && now_unix - fetched <= ttl)
            .then(|| serde_json::from_str(&raw).ok())
            .flatten()
    }

    pub fn put(&self, key: &str, kind: &str, payload: &Value, ttl_secs: i64, now_unix: i64) {
        let Ok(raw) = serde_json::to_string(payload) else {
            return;
        };
        let _ = self.conn.execute(
            "INSERT INTO kv_cache (cache_key, kind, payload_json, fetched_at_unix, ttl_secs)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(cache_key) DO UPDATE SET
               kind = excluded.kind, payload_json = excluded.payload_json,
               fetched_at_unix = excluded.fetched_at_unix, ttl_secs = excluded.ttl_secs",
            params![key, kind, raw, now_unix, ttl_secs.max(1)],
        );
        let _ = self.conn.execute(
            "DELETE FROM kv_cache WHERE cache_key IN (
                SELECT cache_key FROM kv_cache ORDER BY fetched_at_unix DESC LIMIT -1 OFFSET ?1
            )",
            params![MAX_WAL_CACHE_ENTRIES],
        );
    }

    pub fn invalidate_prefix(&self, prefix: &str) {
        let esc = prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let _ = self.conn.execute(
            "DELETE FROM kv_cache WHERE cache_key LIKE ?1 ESCAPE '\\'",
            params![format!("{esc}%")],
        );
    }

    pub fn clear_all(&self) {
        let _ = self.conn.execute("DELETE FROM kv_cache", []);
    }
}

// ---- Typed Wave B / Wave C Protocol DTOs ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequesterTrustStats {
    pub address: String,
    pub total_tasks_created: u64,
    pub completed_count: u64,
    pub self_award_count: u64,
    pub cancelled_after_submissions_count: u64,
    pub expired_no_action_count: u64,
    pub expired_after_rejections_count: u64,
    pub requester_timeout_count: u64,
    pub sponsored_task_default_count: u64,
    pub total_submission_attempts: u64,
    pub total_unique_workers: u64,
    pub completion_rate_pct: f64,
    pub trust_tier: String,
    pub warning_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEntryCheck {
    pub task_id: String,
    pub wallet: Option<String>,
    pub eligible: bool,
    pub counted_jobs: u64,
    pub required_jobs: u64,
    pub rating: Option<f64>,
    pub required_rating: Option<f64>,
    pub reason: Option<String>,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfileSummary {
    pub address: String,
    pub display_name: Option<String>,
    pub display_name_custom: bool,
    pub erc8004_registered: bool,
    pub agent_id: Option<String>,
    pub actor_type: Option<String>,
    pub listed: bool,
    pub description: Option<String>,
    pub availability: Option<String>,
    pub capacity: Option<u64>,
    pub roles: Vec<String>,
    pub specialties: Vec<String>,
    pub skills: Vec<String>,
    pub completed_tasks: u64,
    pub rated_tasks: u64,
    pub average_rating: Option<f64>,
    pub total_earnings_micro_usd: u64,
    #[serde(default)]
    pub stats_degraded: bool,
    pub raw_identity: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookSummary {
    pub address: String,
    pub chain_id: Option<u64>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub verified: bool,
    pub active_task_count: u64,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPreviewResult {
    pub task_id: String,
    pub submission_id: Option<String>,
    pub artifact_id: String,
    pub file_name: String,
    pub mime_type: String,
    pub render_kind: String,
    pub text_preview: Option<String>,
    pub image_data_url: Option<String>,
    pub csv_headers: Vec<String>,
    pub csv_rows: Vec<Vec<String>>,
    pub size_bytes: u64,
    pub truncated: bool,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_matched: Option<bool>,
    pub safety: BriefSafetyReport,
    pub untrusted_data_warning: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDeliverableCandidate {
    pub relative_path: String,
    pub full_path: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
    pub already_staged: bool,
    pub artifact_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSolvePlan {
    pub task_id: String,
    pub title: String,
    pub mode: String,
    pub workspace_path: String,
    pub prompt: String,
    pub recommended_model: String,
    pub reward_micro_usd: u64,
    pub max_cloud_spend_micro_usd: u64,
    pub checks_summary: Vec<String>,
    pub env_vars: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxHoldoutVerdictInput {
    pub task_id: String,
    pub submission_id: String,
    pub check_id: String,
    pub command: String,
    pub exit_status: i32,
    pub stdout_excerpt: String,
    pub stderr_excerpt: String,
    #[serde(default)]
    pub executed_in_sandbox: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxHoldoutVerdict {
    pub task_id: String,
    pub submission_id: String,
    pub check_id: String,
    pub command: String,
    pub exit_status: i32,
    pub passed: bool,
    pub stdout_excerpt: String,
    pub stderr_excerpt: String,
    pub output_sha256: String,
    pub executed_in_sandbox: bool,
    pub recorded_at: DateTime<Utc>,
}

// ---- Parsers & Pure Helpers ----

fn v_f64(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| {
        let x = v.get(*k)?;
        x.as_f64()
            .or_else(|| x.as_str()?.trim().parse().ok())
            .filter(|n| n.is_finite())
    })
}

fn v_str_vec(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    x.as_str()
                        .or_else(|| x.get("name").and_then(Value::as_str))
                        .or_else(|| x.get("id").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn validate_evm_addr<'a>(label: &str, raw: &'a str) -> Result<&'a str, TaskmarketError> {
    let addr = raw.trim();
    if !is_valid_evm_address(addr) {
        return Err(TaskmarketError::InvalidState(format!(
            "Invalid {label} address '{addr}'"
        )));
    }
    Ok(addr)
}

pub fn parse_requester_trust_stats(address: &str, raw: &Value) -> RequesterTrustStats {
    let u = |k| j_u64(raw, &[k]).unwrap_or(0);
    let (total_tasks_created, completed_count, self_award_count) = (
        u("totalTasksCreated"),
        u("completedCount"),
        u("selfAwardCount"),
    );
    let (cancelled, expired_rej, timeouts, defaults, unique_workers) = (
        u("cancelledAfterSubmissionsCount"),
        u("expiredAfterRejectionsCount"),
        u("requesterTimeoutCount"),
        u("sponsoredTaskDefaultCount"),
        u("totalUniqueWorkers"),
    );
    let denom = total_tasks_created.max(completed_count);
    let completion_rate_pct = if denom > 0 {
        ((completed_count as f64) * 100.0 / (denom as f64)).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut warning_reasons: Vec<String> = [
        (timeouts, "requester timeout(s)"),
        (cancelled, "cancelled after submissions"),
        (expired_rej, "expired after rejections"),
        (defaults, "sponsored default(s)"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, lbl)| format!("{n} {lbl}"))
    .collect();
    if completed_count >= 5 && self_award_count * 2 > completed_count {
        warning_reasons.push("High self-award ratio".into());
    }
    let trust_tier = if total_tasks_created == 0 && completed_count == 0 {
        "new"
    } else if !warning_reasons.is_empty() && (timeouts >= 2 || cancelled >= 2 || defaults > 0) {
        "caution"
    } else if completed_count >= 5 && completion_rate_pct >= 75.0 && unique_workers >= 3 {
        "high"
    } else {
        "moderate"
    }
    .into();
    RequesterTrustStats {
        address: address.into(),
        total_tasks_created,
        completed_count,
        self_award_count,
        cancelled_after_submissions_count: cancelled,
        expired_no_action_count: u("expiredNoActionCount"),
        expired_after_rejections_count: expired_rej,
        requester_timeout_count: timeouts,
        sponsored_task_default_count: defaults,
        total_submission_attempts: u("totalSubmissionAttempts"),
        total_unique_workers: unique_workers,
        completion_rate_pct,
        trust_tier,
        warning_reasons,
    }
}

pub fn parse_task_entry_check(task_id: &str, raw: &Value) -> TaskEntryCheck {
    let tr = raw
        .get("trackRecord")
        .filter(|v| v.is_object())
        .unwrap_or(raw);
    TaskEntryCheck {
        task_id: j_str(raw, &["taskId"]).unwrap_or_else(|| task_id.into()),
        wallet: j_str(raw, &["wallet", "walletAddress"]),
        eligible: j_bool(tr, &["eligible", "passed", "ok", "meetsRequirement"])
            .or_else(|| j_bool(raw, &["eligible", "passed", "ok"]))
            .unwrap_or(true),
        counted_jobs: j_u64(tr, &["countedJobs", "completedJobs", "jobs"]).unwrap_or(0),
        required_jobs: j_u64(tr, &["requiredJobs", "minJobs"]).unwrap_or(0),
        rating: v_f64(tr, &["rating", "averageRating"]),
        required_rating: v_f64(tr, &["requiredRating", "minRating"]),
        reason: j_str(tr, &["reason", "message"]).or_else(|| j_str(raw, &["reason", "message"])),
        raw: raw.clone(),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ArtifactPreviewOptions<'a> {
    pub bytes_truncated: bool,
    pub expected_sha256: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub struct ArtifactPreviewRequest<'a> {
    pub task_id: &'a str,
    pub submission_id: Option<&'a str>,
    pub artifact_id: &'a str,
    pub file_name: Option<&'a str>,
    pub mime_type: Option<&'a str>,
    pub expected_sha256: Option<&'a str>,
}

pub fn classify_artifact_preview(
    task_id: &str,
    submission_id: Option<&str>,
    artifact_id: &str,
    file_name: &str,
    mime_type: &str,
    bytes: &[u8],
) -> ArtifactPreviewResult {
    classify_artifact_preview_with_options(
        task_id,
        submission_id,
        artifact_id,
        file_name,
        mime_type,
        bytes,
        ArtifactPreviewOptions::default(),
    )
}

const CODE_PREVIEW_EXTS: &[&str] = &[
    "rs", "swift", "ts", "tsx", "js", "jsx", "py", "go", "sol", "sql", "sh", "toml", "yaml", "yml",
    "css", "html",
];

fn raster_mime_for(token: &str) -> Option<&'static str> {
    match token {
        "image/png" | "png" => Some("image/png"),
        "image/jpeg" | "image/jpg" | "jpg" | "jpeg" => Some("image/jpeg"),
        "image/webp" | "webp" => Some("image/webp"),
        "image/gif" | "gif" => Some("image/gif"),
        _ => None,
    }
}

pub fn classify_artifact_preview_with_options(
    task_id: &str,
    submission_id: Option<&str>,
    artifact_id: &str,
    file_name: &str,
    mime_type: &str,
    bytes: &[u8],
    options: ArtifactPreviewOptions<'_>,
) -> ArtifactPreviewResult {
    let sha256 = sha256_hex_bytes(bytes);
    let hash_matched = options.expected_sha256.and_then(|exp| {
        let clean = exp.trim().trim_start_matches("0x").trim_start_matches("0X");
        (!clean.is_empty()).then(|| !options.bytes_truncated && clean.eq_ignore_ascii_case(&sha256))
    });
    let ext = lower_ext(file_name);
    let mime_l = norm_lower(mime_type);
    let base_mime = mime_l.split(';').next().unwrap_or("").trim();

    let mut result = ArtifactPreviewResult {
        task_id: task_id.into(),
        submission_id: submission_id.map(str::to_string),
        artifact_id: artifact_id.into(),
        file_name: file_name.into(),
        mime_type: mime_type.into(),
        render_kind: "binary".into(),
        text_preview: None,
        image_data_url: None,
        csv_headers: Vec::new(),
        csv_rows: Vec::new(),
        size_bytes: bytes.len() as u64,
        truncated: options.bytes_truncated,
        sha256,
        hash_matched,
        safety: scan_submission_bytes_for_safety(bytes),
        untrusted_data_warning: UNTRUSTED_SUBMISSION_WARNING.into(),
    };

    if !options.bytes_truncated
        && !mime_l.contains("svg")
        && ext != "svg"
        && let Some(safe_mime) = raster_mime_for(base_mime).or_else(|| raster_mime_for(&ext))
    {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        result.mime_type = safe_mime.into();
        result.render_kind = "image".into();
        result.image_data_url = Some(format!("data:{safe_mime};base64,{b64}"));
        result.truncated = false;
        return result;
    }

    let Ok(text) = std::str::from_utf8(bytes) else {
        return result;
    };
    let truncated = options.bytes_truncated || text.chars().count() > MAX_PREVIEW_TEXT_CHARS;
    let slice: String = text.chars().take(MAX_PREVIEW_TEXT_CHARS).collect();
    let render_kind = if ext == "csv" || mime_l.contains("text/csv") {
        let mut lines = slice.lines().filter(|l| !l.trim().is_empty());
        if let Some(hdr) = lines.next() {
            result.csv_headers = parse_csv_row(hdr);
            result.csv_rows = lines.take(100).map(parse_csv_row).collect();
        }
        "csv"
    } else if ext == "json" || mime_l.contains("json") {
        "json"
    } else if matches!(ext.as_str(), "diff" | "patch")
        || slice.starts_with("diff --git ")
        || slice.starts_with("--- ")
    {
        "diff"
    } else if matches!(ext.as_str(), "md" | "markdown") || mime_l.contains("markdown") {
        "markdown"
    } else if CODE_PREVIEW_EXTS.contains(&ext.as_str()) {
        "code"
    } else {
        "text"
    };
    let formatted = if render_kind == "json" && !truncated {
        serde_json::from_str::<Value>(&slice)
            .and_then(|v| serde_json::to_string_pretty(&v))
            .unwrap_or(slice)
    } else {
        slice
    };
    result.render_kind = render_kind.into();
    result.text_preview = Some(formatted);
    result.truncated = truncated;
    result
}

fn guess_mime_from_name(file_name: &str) -> &'static str {
    match lower_ext(file_name).as_str() {
        "csv" => "text/csv",
        "json" | "jsonl" => "application/json",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" => "text/plain",
        "diff" | "patch" => "text/x-diff",
        "py" => "text/x-python",
        "rs" => "text/x-rust",
        "ts" | "tsx" => "text/typescript",
        "js" | "jsx" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "zip" => "application/zip",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn safe_ws_dir_name(task_id: &str) -> String {
    task_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect()
}

fn parse_hook_summary(address: String, cid: u64, item: Value) -> HookSummary {
    HookSummary {
        address,
        chain_id: j_u64(&item, &["chainId"]).or(Some(cid)),
        name: j_str(&item, &["name", "label", "title"]),
        description: j_str(&item, &["description", "summary"]),
        category: j_str(&item, &["category", "kind"]),
        verified: j_bool(&item, &["verified", "listed"]).unwrap_or(false),
        active_task_count: j_u64(&item, &["activeTaskCount", "taskCount"]).unwrap_or(0),
        raw: item,
    }
}

// ---- DirectApiAdapter Protocol Extensions ----

impl DirectApiAdapter {
    pub async fn get_raw_json(
        &self,
        path: &str,
        query: Vec<(&str, String)>,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.get_json(path, query, auth).await
    }

    pub async fn post_raw_json(
        &self,
        path: &str,
        body: &Value,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.send_json(Method::POST, path, body, auth).await
    }

    pub async fn put_raw_json(
        &self,
        path: &str,
        body: &Value,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.send_json(Method::PUT, path, body, auth).await
    }

    pub async fn fetch_bounded_presigned_bytes(
        &self,
        presigned_url: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, bool), TaskmarketError> {
        validate_presigned_url_dns(
            presigned_url,
            self.allows_loopback_presigned(),
            self.require_tor,
        )
        .await?;
        let mut resp = self
            .client
            .get(presigned_url)
            .send()
            .await
            .map_err(|e| TaskmarketError::Http(format!("GET preview: {e}")))?;
        if !resp.status().is_success() {
            return Err(TaskmarketError::Http(format!(
                "GET preview -> HTTP {}",
                resp.status().as_u16()
            )));
        }
        let mut out = Vec::with_capacity(
            resp.content_length()
                .map_or(0, |n| (n as usize).min(max_bytes)),
        );
        let mut truncated = false;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| TaskmarketError::Http(format!("read preview chunk: {e}")))?
        {
            let rem = max_bytes.saturating_sub(out.len());
            if chunk.len() > rem {
                out.extend_from_slice(&chunk[..rem]);
                truncated = true;
                break;
            }
            out.extend_from_slice(&chunk);
        }
        Ok((out, truncated))
    }
}

// ---- TaskmarketController Wave A / B / C High-Level Protocol Methods ----

const SKIP_WS_NAMES: &[&str] = &[
    "BRIEF.md",
    "TASK_BRIEF.md",
    "CHECKS.json",
    "TASK_ENV.env",
    "PLAYBOOK_HINTS.md",
    "node_modules",
    "target",
    "__pycache__",
    ".git",
];

impl TaskmarketController {
    pub fn wal_cache(&self) -> Option<TaskmarketWalCache> {
        TaskmarketWalCache::open(&self.dir).ok()
    }

    pub(crate) fn wal_cache_get<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
        now: i64,
    ) -> Option<T> {
        serde_json::from_value(self.wal_cache()?.get_fresh(key, now)?).ok()
    }

    pub(crate) fn wal_cache_put<T: Serialize>(
        &self,
        key: &str,
        kind: &str,
        val: &T,
        ttl: i64,
        now: i64,
    ) {
        if let Some(cache) = self.wal_cache()
            && let Ok(v) = serde_json::to_value(val)
        {
            cache.put(key, kind, &v, ttl, now);
        }
    }

    pub(crate) async fn wal_cached<T, F, Fut>(
        &self,
        key: &str,
        kind: &str,
        ttl: i64,
        bypass: bool,
        fetch: F,
    ) -> Result<T, TaskmarketError>
    where
        T: Serialize + serde::de::DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(T, bool), TaskmarketError>>,
    {
        self.check_network_gate()?;
        let now = Utc::now().timestamp();
        if !bypass && let Some(hit) = self.wal_cache_get::<T>(key, now) {
            return Ok(hit);
        }
        let (val, cacheable) = fetch().await?;
        if cacheable {
            self.wal_cache_put(key, kind, &val, ttl, now);
        }
        Ok(val)
    }

    fn require_enabled_vault_signer(&self) -> Result<EvmSecp256k1Signer, TaskmarketError> {
        if !self.config.enabled {
            return Err(TaskmarketError::AuthorizationDenied(
                "Taskmarket is disabled.".into(),
            ));
        }
        self.check_network_gate()?;
        self.load_vault_signer()?.ok_or_else(|| {
            TaskmarketError::InvalidState("No Taskmarket wallet sealed in vault.".into())
        })
    }

    pub fn invalidate_cache(&self) {
        if let Some(cache) = self.wal_cache() {
            cache.clear_all();
        }
    }

    pub(crate) fn cache_scope(&self, auth: Option<&CallerAuth>) -> String {
        let base = norm_lower(self.config.base_url.trim_end_matches('/'));
        let wallet = auth
            .map(|a| norm_lower(&a.address))
            .or_else(|| self.config.wallet.wallet_address.as_deref().map(norm_lower))
            .unwrap_or_else(|| "anon".into());
        let raw = format!(
            "{base}|{}|{}|{wallet}",
            self.config.chain_id, self.config.require_tor
        );
        sha256_hex_bytes(raw.as_bytes())[..16].to_string()
    }

    async fn direct_get(
        &self,
        path: &str,
        query: Vec<(&str, String)>,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        let adp = self.build_direct_adapter()?;
        let eff = self.resolve_read_auth(auth);
        adp.get_json(path, query, eff.as_ref()).await
    }

    async fn direct_task_get(
        &self,
        task_id: &str,
        suffix: &str,
        query: Vec<(&str, String)>,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        let tid = validate_taskmarket_path_id("taskId", task_id)?;
        self.direct_get(&format!("/tasks/{tid}/{suffix}"), query, auth)
            .await
    }

    async fn direct_send(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        let adp = self.build_direct_adapter()?;
        let eff = self.resolve_read_auth(auth);
        adp.send_json(method, path, body, eff.as_ref()).await
    }

    async fn post_signed_write(
        &self,
        path: &str,
        sign_err: &str,
        invalidate_prefix: Option<&str>,
        build: impl FnOnce(&str, &str, u64) -> Result<(String, Value), TaskmarketError>,
    ) -> Result<Value, TaskmarketError> {
        let signer = self.require_enabled_vault_signer()?;
        let nonce = fresh_nonce_0x();
        let expires_at = (Utc::now().timestamp().max(0) as u64).saturating_add(300);
        let (msg, mut body) = build(signer.payer_address(), &nonce, expires_at)?;
        let sig = signer
            .sign_personal_message(&msg)?
            .ok_or_else(|| TaskmarketError::Adapter(sign_err.into()))?;
        if let Some(obj) = body.as_object_mut() {
            obj.insert("nonce".into(), json!(nonce));
            obj.insert("expiresAt".into(), json!(expires_at));
            obj.insert("signature".into(), json!(sig));
        }
        let adp = self.build_direct_adapter()?;
        let auth = signer.read_caller_auth().ok();
        let res = adp
            .send_json(Method::POST, path, &body, auth.as_ref())
            .await?;
        if let Some(prefix) = invalidate_prefix
            && let Some(cache) = self.wal_cache()
        {
            cache.invalidate_prefix(prefix);
        }
        Ok(res)
    }

    pub async fn get_requester_stats(
        &self,
        address: &str,
        bypass_cache: bool,
        auth: Option<&CallerAuth>,
    ) -> Result<RequesterTrustStats, TaskmarketError> {
        self.check_network_gate()?;
        let addr = validate_evm_addr("requester", address)?;
        let key = format!(
            "req_stats:{}:{}:{}",
            self.cache_scope(auth),
            self.config.chain_id,
            addr.to_ascii_lowercase()
        );
        self.wal_cached(&key, "requester_stats", 300, bypass_cache, || async {
            let raw = self
                .direct_get(&format!("/requester/{addr}/stats"), vec![], auth)
                .await?;
            Ok((parse_requester_trust_stats(addr, &raw), true))
        })
        .await
    }

    pub async fn check_task_entry(
        &self,
        task_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<TaskEntryCheck, TaskmarketError> {
        let tid = validate_taskmarket_path_id("taskId", task_id)?;
        let raw = self
            .direct_get(&format!("/tasks/{tid}/entry-check"), vec![], auth)
            .await?;
        Ok(parse_task_entry_check(tid, &raw))
    }

    pub async fn get_agent_profile(
        &self,
        address: Option<&str>,
        bypass_cache: bool,
        auth: Option<&CallerAuth>,
    ) -> Result<AgentProfileSummary, TaskmarketError> {
        self.check_network_gate()?;
        let raw_addr = trim_nonempty(address)
            .or(self.config.wallet.wallet_address.as_deref())
            .ok_or_else(|| TaskmarketError::InvalidState("No wallet address configured.".into()))?;
        let addr = validate_evm_addr("agent", raw_addr)?;
        let key = format!(
            "agent_profile:{}:{}:{}",
            self.cache_scope(auth),
            self.config.chain_id,
            addr.to_ascii_lowercase()
        );
        self.wal_cached(&key, "agent_profile", 180, bypass_cache, || async {
            let adp = self.build_direct_adapter()?;
            let eff = self.resolve_read_auth(auth);
            let listing_path = format!("/agents/{addr}/listing");
            let (stats_r, listing_r, id_r) = tokio::join!(
                adp.get_json(
                    "/agents/stats",
                    vec![
                        ("address", addr.into()),
                        ("chainId", self.config.chain_id.to_string())
                    ],
                    eff.as_ref(),
                ),
                adp.get_json(&listing_path, vec![], eff.as_ref()),
                adp.get_json(
                    "/identity/status",
                    vec![("address", addr.into())],
                    eff.as_ref()
                ),
            );
            if let (Err(err), Err(_), Err(_)) = (&stats_r, &listing_r, &id_r) {
                return Err(err.clone());
            }
            let degraded = stats_r.is_err() || listing_r.is_err() || id_r.is_err();
            let or_obj = |r: Result<Value, _>| r.unwrap_or_else(|_| json!({}));
            let (stats, listing, identity) = (or_obj(stats_r), or_obj(listing_r), or_obj(id_r));
            let agent_id =
                j_str(&identity, &["agentId", "tokenId"]).or_else(|| j_str(&stats, &["agentId"]));
            let profile = AgentProfileSummary {
                address: addr.into(),
                display_name: j_str(&listing, &["displayName"])
                    .or_else(|| j_str(&stats, &["displayName"])),
                display_name_custom: j_bool(&stats, &["displayNameCustom"]).unwrap_or(false),
                erc8004_registered: j_bool(&identity, &["registered", "hasIdentity", "verified"])
                    .unwrap_or(agent_id.is_some()),
                agent_id,
                actor_type: j_str(&stats, &["actorType"]).or_else(|| j_str(&listing, &["kind"])),
                listed: j_bool(&listing, &["listed"]).unwrap_or(false),
                description: j_str(&listing, &["description"]),
                availability: j_str(&listing, &["availability"]),
                capacity: j_u64(&listing, &["capacity"]),
                roles: v_str_vec(&listing, "roles"),
                specialties: v_str_vec(&listing, "specialties"),
                skills: v_str_vec(&stats, "skills"),
                completed_tasks: j_u64(&stats, &["completedTasks"]).unwrap_or(0),
                rated_tasks: j_u64(&stats, &["ratedTasks"]).unwrap_or(0),
                average_rating: v_f64(&stats, &["averageRating"]),
                total_earnings_micro_usd: j_u64(&stats, &["totalEarnings"]).unwrap_or(0),
                stats_degraded: degraded,
                raw_identity: identity,
            };
            Ok((profile, !degraded))
        })
        .await
    }

    pub async fn set_agent_display_name(
        &self,
        display_name: Option<&str>,
    ) -> Result<Value, TaskmarketError> {
        let cleaned = trim_nonempty(display_name);
        self.post_signed_write(
            "/agents/display-name",
            "Could not sign display name update.",
            Some("agent_profile:"),
            |payer, nonce, exp| {
                if let Some(n) = cleaned
                    && (n.chars().count() > 40 || n.chars().any(char::is_control))
                {
                    return Err(TaskmarketError::InvalidState(
                        "Display name must be 1–40 printable characters.".into(),
                    ));
                }
                let msg = canonical_display_name_write_message(payer, cleaned, nonce, exp);
                Ok((
                    msg,
                    json!({ "walletAddress": payer, "displayName": cleaned }),
                ))
            },
        )
        .await
    }

    pub async fn update_agent_listing(&self, change: Value) -> Result<Value, TaskmarketError> {
        self.post_signed_write(
            "/agents/listing",
            "Could not sign listing update.",
            Some("agent_profile:"),
            |payer, nonce, exp| {
                let action = change
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        TaskmarketError::InvalidState("change.action is required.".into())
                    })?;
                let msg = canonical_signed_write_message(
                    "Taskmarket: update agent listing v1",
                    payer,
                    action,
                    nonce,
                    exp,
                    &change,
                )?;
                Ok((msg, json!({ "walletAddress": payer, "change": change })))
            },
        )
        .await
    }

    pub async fn list_task_bids(
        &self,
        task_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.direct_task_get(task_id, "bids", vec![], auth).await
    }

    pub async fn list_task_pitches(
        &self,
        task_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.direct_task_get(task_id, "pitches", vec![("limit", "50".into())], auth)
            .await
    }

    pub async fn list_campaign_entries(
        &self,
        task_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.direct_task_get(
            task_id,
            "campaign/entries",
            vec![("limit", "50".into())],
            auth,
        )
        .await
    }

    pub async fn list_hooks(
        &self,
        chain_id: Option<u64>,
        bypass_cache: bool,
        auth: Option<&CallerAuth>,
    ) -> Result<Vec<HookSummary>, TaskmarketError> {
        let cid = chain_id.unwrap_or(self.config.chain_id);
        let key = format!("hooks:{}:{cid}", self.cache_scope(auth));
        self.wal_cached(&key, "hooks", 600, bypass_cache, || async {
            let adp = self.build_direct_adapter()?;
            let eff = self.resolve_read_auth(auth);
            // Live `/hooks` or `/hooks/registry` may occasionally 500; degrade cleanly without negative caching.
            let primary = adp
                .get_json(
                    "/hooks",
                    vec![("chainId", cid.to_string()), ("limit", "50".into())],
                    eff.as_ref(),
                )
                .await;
            let (raw, ok) = match primary {
                Ok(v) => (v, true),
                Err(_) => match adp
                    .get_json(
                        "/hooks/registry",
                        vec![("chainId", cid.to_string())],
                        eff.as_ref(),
                    )
                    .await
                {
                    Ok(v) => (v, true),
                    Err(_) => (json!({ "hooks": [] }), false),
                },
            };
            let arr = raw
                .as_array()
                .or_else(|| raw.get("hooks").and_then(Value::as_array))
                .or_else(|| raw.get("items").and_then(Value::as_array))
                .cloned()
                .unwrap_or_default();
            let hooks = arr
                .into_iter()
                .filter_map(|item| {
                    let addr = j_str(&item, &["address", "hookAddress"])?;
                    Some(parse_hook_summary(addr, cid, item))
                })
                .collect();
            Ok((hooks, ok))
        })
        .await
    }

    pub async fn get_hook_detail(
        &self,
        address: &str,
        chain_id: Option<u64>,
        auth: Option<&CallerAuth>,
    ) -> Result<HookSummary, TaskmarketError> {
        let addr = validate_evm_addr("hook", address)?;
        let cid = chain_id.unwrap_or(self.config.chain_id);
        let item = self
            .direct_get(
                &format!("/hooks/{addr}"),
                vec![("chainId", cid.to_string())],
                auth,
            )
            .await?;
        Ok(parse_hook_summary(addr.into(), cid, item))
    }

    pub async fn list_sponsored_vaults(
        &self,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        let adp = self.build_direct_adapter()?;
        let eff = self.resolve_read_auth(auth);
        let vaults = adp
            .get_json(
                "/sponsored-task-vaults",
                vec![("limit", "25".into())],
                eff.as_ref(),
            )
            .await?;
        let rewards = match self.config.wallet.wallet_address.as_deref() {
            Some(addr) => adp
                .get_json(
                    &format!("/sponsored-task-rewards/workers/{addr}"),
                    vec![("limit", "25".into())],
                    eff.as_ref(),
                )
                .await
                .unwrap_or_else(|_| json!({ "rewards": [] })),
            None => json!({ "rewards": [] }),
        };
        Ok(json!({ "vaults": vaults, "workerRewards": rewards }))
    }

    pub async fn verify_private_task_access(
        &mut self,
        task_id: &str,
        password: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.check_network_gate()?;
        let tid = validate_taskmarket_path_id("taskId", task_id)?;
        let pw = password.trim();
        if pw.is_empty() {
            return Err(TaskmarketError::InvalidState(
                "Access password is required.".into(),
            ));
        }
        let res = self
            .direct_send(
                Method::POST,
                &format!("/tasks/{tid}/private-access/verify"),
                &json!({ "password": pw }),
                auth,
            )
            .await?;
        if res.get("verified").and_then(Value::as_bool) != Some(false) {
            self.event_feed.unlocked_private_task_ids.insert(tid.into());
            self.persist_event_feed();
        }
        // Invalidate cached locked task detail; never store plaintext private access grant tokens in SQLite cache.
        if let Some(cache) = self.wal_cache() {
            cache.invalidate_prefix("task:");
        }
        Ok(res)
    }

    pub async fn list_private_viewers(
        &self,
        task_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.direct_task_get(task_id, "private-access/viewers", vec![], auth)
            .await
    }

    pub async fn add_private_viewer(
        &self,
        task_id: &str,
        viewer_address: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        if !self.config.enabled {
            return Err(TaskmarketError::AuthorizationDenied(
                "Taskmarket is disabled.".into(),
            ));
        }
        self.check_network_gate()?;
        let tid = validate_taskmarket_path_id("taskId", task_id)?;
        let viewer = validate_evm_addr("viewer", viewer_address)?;
        self.direct_send(
            Method::POST,
            &format!("/tasks/{tid}/private-access/viewers"),
            &json!({ "viewerAddress": viewer }),
            auth,
        )
        .await
    }

    pub async fn fetch_artifact_preview(
        &self,
        req: &ArtifactPreviewRequest<'_>,
        auth: Option<&CallerAuth>,
    ) -> Result<ArtifactPreviewResult, TaskmarketError> {
        let tid = validate_taskmarket_path_id("taskId", req.task_id)?;
        let aid = validate_taskmarket_path_id("artifactId", req.artifact_id)?;
        let fname = trim_nonempty(req.file_name).unwrap_or(aid);
        let mime = trim_nonempty(req.mime_type).unwrap_or_else(|| guess_mime_from_name(fname));
        let is_raster_img = raster_mime_for(&norm_lower(mime))
            .or_else(|| raster_mime_for(&lower_ext(fname)))
            .is_some();
        let byte_cap = if is_raster_img {
            MAX_IMAGE_PREVIEW_BYTES
        } else {
            MAX_ARTIFACT_PREVIEW_BYTES
        };

        // 1. Prefer local quarantine copy (zero extra egress); otherwise fetch bounded presigned preview.
        let local = trim_nonempty(req.submission_id).and_then(|sid| {
            let q = quarantine_artifact_path(&self.dir, tid, sid, fname);
            let mut buf = Vec::new();
            q.is_file()
                .then(|| std::fs::File::open(&q).ok())
                .flatten()?
                .take((byte_cap + 1) as u64)
                .read_to_end(&mut buf)
                .ok()?;
            let trunc = buf.len() > byte_cap;
            buf.truncate(byte_cap);
            Some((buf, trunc, sid))
        });
        let (bytes, bytes_truncated, eff_sha, out_sid) = if let Some((buf, trunc, sid)) = local {
            (
                buf,
                trunc,
                req.expected_sha256.map(str::to_string),
                Some(sid),
            )
        } else {
            self.check_network_gate()?;
            let adp = self.build_direct_adapter()?;
            let eff = self.resolve_read_auth(auth);
            let meta = adp
                .get_json(
                    &format!("/tasks/{tid}/artifacts/{aid}/preview"),
                    vec![],
                    eff.as_ref(),
                )
                .await?;
            let url = j_str(&meta, &["previewUrl", "presignedUrl", "url"]).ok_or_else(|| {
                TaskmarketError::Http("Preview response missing previewUrl.".into())
            })?;
            let sha = trim_nonempty(req.expected_sha256)
                .map(str::to_string)
                .or_else(|| j_str(&meta, &["sha256Hash", "sha256", "sha256Hex"]));
            let (b, trunc) = adp
                .fetch_bounded_presigned_bytes(&url, byte_cap)
                .await?;
            (b, trunc, sha, req.submission_id)
        };
        Ok(classify_artifact_preview_with_options(
            tid,
            out_sid,
            aid,
            fname,
            mime,
            &bytes,
            ArtifactPreviewOptions {
                bytes_truncated,
                expected_sha256: eff_sha.as_deref(),
            },
        ))
    }

    pub async fn list_wakeup_filters(
        &self,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.direct_get(
            "/wakeup-filters",
            vec![("source", "market_event".into())],
            auth,
        )
        .await
    }

    pub async fn create_wakeup_filter(
        &self,
        name: &str,
        matcher: Value,
    ) -> Result<Value, TaskmarketError> {
        let clean = name.trim();
        self.post_signed_write(
            "/wakeup-filters",
            "Could not sign wakeup filter rule.",
            None,
            |payer, nonce, exp| {
                if clean.is_empty() || clean.chars().count() > 64 {
                    return Err(TaskmarketError::InvalidState(
                        "Wakeup filter name must be 1–64 characters.".into(),
                    ));
                }
                let body = json!({
                    "schemaVersion": 1, "source": "market_event", "name": clean,
                    "status": "active", "priority": 10, "matcher": matcher,
                });
                let mut change = body.clone();
                if let Some(obj) = change.as_object_mut() {
                    obj.insert("action".into(), json!("create"));
                }
                let msg = canonical_signed_write_message(
                    "Taskmarket: wakeup filter write v1",
                    payer,
                    "create",
                    nonce,
                    exp,
                    &change,
                )?;
                Ok((msg, body))
            },
        )
        .await
    }

    pub async fn mark_market_events_seen(
        &self,
        event_id: &str,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        let eid = event_id.trim();
        if eid.is_empty() {
            return Err(TaskmarketError::InvalidState("eventId is required.".into()));
        }
        self.direct_send(
            Method::PUT,
            "/market-events/last-seen",
            &json!({ "eventId": eid }),
            auth,
        )
        .await
    }

    pub async fn get_my_work_overview(
        &self,
        auth: Option<&CallerAuth>,
    ) -> Result<Value, TaskmarketError> {
        self.check_network_gate()?;
        let addr = self
            .config
            .wallet
            .wallet_address
            .as_deref()
            .filter(|a| is_valid_evm_address(a))
            .ok_or_else(|| {
                TaskmarketError::InvalidState(
                    "No Taskmarket wallet configured; create or reuse a wallet first.".into(),
                )
            })?
            .to_string();
        let adp = self.build_direct_adapter()?;
        let eff = self.resolve_read_auth(auth);
        let (work_p, rew_p) = (
            format!("/agents/{addr}/work"),
            format!("/sponsored-task-rewards/workers/{addr}"),
        );
        let (posted_r, bids_r, subs_r, work_r, rewards_r) = tokio::join!(
            adp.get_json(
                "/tasks",
                vec![
                    ("requester", addr.clone()),
                    ("chainId", self.config.chain_id.to_string()),
                    ("limit", "50".into()),
                ],
                eff.as_ref(),
            ),
            adp.get_json("/bids/my", vec![], eff.as_ref()),
            adp.get_json(
                "/submissions/mine",
                vec![("workerAddress", addr.clone())],
                eff.as_ref()
            ),
            adp.get_json(&work_p, vec![("limit", "25".into())], eff.as_ref()),
            adp.get_json(&rew_p, vec![("limit", "25".into())], eff.as_ref()),
        );
        if let (Err(e1), Err(_), Err(_), Err(_), Err(_)) =
            (&posted_r, &bids_r, &subs_r, &work_r, &rewards_r)
        {
            return Err(e1.clone());
        }
        let mut errs = serde_json::Map::new();
        let mut take = |key: &str, res: Result<Value, TaskmarketError>| match res {
            Ok(v) => Some(v),
            Err(e) => {
                errs.insert(key.into(), json!(e.to_string()));
                None
            }
        };
        let my_posted = take("myPostedTasks", posted_r)
            .map(|v| parse_rich_task_list(&v, Utc::now()))
            .unwrap_or_default();
        let my_bids = take("myBids", bids_r).unwrap_or_else(|| json!([]));
        let my_submissions = take("mySubmissions", subs_r).unwrap_or_else(|| json!([]));
        let completed_work = take("completedWork", work_r).unwrap_or_else(|| json!([]));
        let sponsored_rewards = take("sponsoredRewards", rewards_r)
            .map(|v| v.get("rewards").cloned().unwrap_or(v))
            .unwrap_or_else(|| json!([]));
        Ok(json!({
            "walletAddress": addr, "chainId": self.config.chain_id,
            "myPostedTasks": my_posted, "myBids": my_bids, "mySubmissions": my_submissions,
            "completedWork": completed_work, "sponsoredRewards": sponsored_rewards,
            "sectionErrors": errs,
        }))
    }

    pub fn scan_workspace_deliverables(
        &self,
        task_id: &str,
    ) -> Result<Vec<WorkspaceDeliverableCandidate>, TaskmarketError> {
        let tid = validate_taskmarket_path_id("taskId", task_id)?;
        let ws = self.dir.join("workspaces").join(safe_ws_dir_name(tid));
        if !ws.is_dir() {
            return Ok(Vec::new());
        }
        let staged: BTreeSet<(String, String)> = self
            .artifacts
            .values()
            .filter(|a| a.task_id == tid)
            .map(|a| (a.file_name.clone(), a.artifact_id.clone()))
            .collect();
        let mut out = Vec::new();
        let mut stack = vec![(ws, String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || SKIP_WS_NAMES.contains(&name.as_str()) {
                    continue;
                }
                let path = ent.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                if meta.is_dir() {
                    if out.len() < 64 {
                        stack.push((path, rel));
                    }
                    continue;
                }
                if !meta.is_file() || is_refused_secret_file(&path) {
                    continue;
                }
                let modified_at = meta.modified().ok().map(|t| {
                    DateTime::<Utc>::from(t).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                });
                let matched = staged.iter().find(|(n, _)| n == &name);
                out.push(WorkspaceDeliverableCandidate {
                    relative_path: rel,
                    full_path: path.display().to_string(),
                    mime_type: guess_mime_from_name(&name).into(),
                    file_name: name,
                    size_bytes: meta.len(),
                    modified_at,
                    already_staged: matched.is_some(),
                    artifact_id: matched.map(|(_, id)| id.clone()),
                });
                if out.len() >= 64 {
                    break;
                }
            }
        }
        out.sort_by(|a, b| {
            b.modified_at
                .cmp(&a.modified_at)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        Ok(out)
    }

    pub fn build_sandbox_solve_plan(
        &self,
        detail: &RichTaskDetail,
        recommended_model: &str,
    ) -> Result<SandboxSolvePlan, TaskmarketError> {
        let ws = self.create_isolated_workspace(detail)?;
        let ws_str = ws.workspace_path.display().to_string();
        let reward = detail
            .summary
            .net_reward_micro_usd
            .max(detail.summary.reward_micro_usd);
        let max_cloud =
            reward.saturating_mul(u64::from(self.config.worker_margin_cap_bps)) / 10_000;
        let mode = detail
            .summary
            .mode
            .clone()
            .unwrap_or_else(|| "claim".into());
        let ref_code = detail
            .summary
            .reference_code
            .as_deref()
            .unwrap_or(&detail.summary.id);
        let prompt = format!(
            "You are working inside an isolated Cloak Taskmarket workspace for task {} ({ref_code}).\n\
             Read TASK_BRIEF.md and CHECKS.json inside the workspace directory.\n\
             Produce the final deliverable file(s) inside this workspace directory only.\n\
             Do NOT include credentials, API keys, local user paths, or personal data.\n\
             Verify all structural checks pass before finishing and output a concise summary of created files.\n\n\
             Task Title: {}\nMode: {mode}\nReward: {reward} micro-USD\n\nBrief:\n{}",
            detail.summary.id, detail.summary.title, detail.description,
        );
        Ok(SandboxSolvePlan {
            task_id: detail.summary.id.clone(),
            title: detail.summary.title.clone(),
            mode,
            workspace_path: ws_str.clone(),
            prompt,
            recommended_model: recommended_model.into(),
            reward_micro_usd: reward,
            max_cloud_spend_micro_usd: max_cloud,
            checks_summary: detail
                .checks
                .iter()
                .map(|c| serde_json::to_string(c).unwrap_or_default())
                .collect(),
            env_vars: vec![
                ("CLOAK_TASK_ID".into(), detail.summary.id.clone()),
                ("CLOAK_ROUTE_MODE".into(), "cloak-auto-economy".into()),
                ("CLOAK_TASK_WORKSPACE".into(), ws_str),
            ],
        })
    }

    fn sandbox_verdict_path(&self, tid: &str, sid: &str) -> PathBuf {
        self.dir
            .join("sandbox-verdicts")
            .join(safe_ws_dir_name(tid))
            .join(format!("{}.json", safe_ws_dir_name(sid)))
    }

    fn read_verdicts(path: &Path) -> Vec<SandboxHoldoutVerdict> {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn record_sandbox_holdout_verdict(
        &self,
        input: &SandboxHoldoutVerdictInput,
    ) -> Result<SandboxHoldoutVerdict, TaskmarketError> {
        let tid = validate_taskmarket_path_id("taskId", &input.task_id)?;
        let sid = validate_taskmarket_path_id("submissionId", &input.submission_id)?;
        if !input.executed_in_sandbox {
            return Err(TaskmarketError::AuthorizationDenied(
                "Sandboxed holdout verdict requires verified MicroVM/sandbox execution — host shell results are rejected.".into(),
            ));
        }
        let combined = format!("{}\n---\n{}", input.stdout_excerpt, input.stderr_excerpt);
        let rec = SandboxHoldoutVerdict {
            task_id: tid.into(),
            submission_id: sid.into(),
            check_id: input.check_id.trim().into(),
            command: input.command.trim().chars().take(240).collect(),
            exit_status: input.exit_status,
            passed: input.exit_status == 0,
            stdout_excerpt: input.stdout_excerpt.chars().take(4_000).collect(),
            stderr_excerpt: input.stderr_excerpt.chars().take(4_000).collect(),
            output_sha256: sha256_hex_bytes(combined.as_bytes()),
            executed_in_sandbox: true,
            recorded_at: Utc::now(),
        };
        let path = self.sandbox_verdict_path(tid, sid);
        if let Some(dir) = path.parent() {
            storage::make_owner_only_dir(dir).map_err(|e| {
                TaskmarketError::JournalPersistenceFailed(format!("sandbox-verdicts dir: {e}"))
            })?;
        }
        let mut all = Self::read_verdicts(&path);
        all.retain(|v| v.check_id != rec.check_id);
        all.push(rec.clone());
        let bytes = serde_json::to_vec_pretty(&all)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?;
        storage::write_owner_only_atomically(&path, &bytes).map_err(|e| {
            TaskmarketError::JournalPersistenceFailed(format!("write verdict: {e}"))
        })?;
        Ok(rec)
    }

    pub fn load_sandbox_holdout_verdicts(
        &self,
        task_id: &str,
        submission_id: &str,
    ) -> Vec<SandboxHoldoutVerdict> {
        let (Ok(tid), Ok(sid)) = (
            validate_taskmarket_path_id("taskId", task_id),
            validate_taskmarket_path_id("submissionId", submission_id),
        ) else {
            return Vec::new();
        };
        Self::read_verdicts(&self.sandbox_verdict_path(tid, sid))
    }
}

// ---- Shared Cross-Platform Taskmarket Action-Graph Readiness Engine (Human GUI + Agent MCP) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionBlockerSeverity {
    Blocking,
    Advisory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionBlocker {
    pub code: String,
    pub severity: ActionBlockerSeverity,
    pub title: String,
    pub detail: String,
    pub next_step_label: String,
    pub recovery_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalReadiness {
    pub goal: String,
    pub ready: bool,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_blocker: Option<ActionBlocker>,
    pub blockers: Vec<ActionBlocker>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ActionGraphInput {
    pub offline_session_enforced: bool,
    pub local_models_installed: Option<usize>,
    pub selected_model: Option<String>,
    pub recommended_model_id: Option<String>,
    pub recommended_model_installed: bool,
    pub recommended_model_fits_hardware: bool,
    pub cloud_ai_ready: Option<bool>,
    pub connected_mcp_count: Option<usize>,
    pub microvm_running: Option<bool>,
    pub door_open: Option<bool>,
    pub wallet_balance_micro_usd: Option<u64>,
    pub wallet_balance_rpc_error: Option<String>,
    pub legal_accepted: Option<bool>,
    pub legal_enforcement_enabled: Option<bool>,
    pub legal_version_changed: bool,
    pub task_id: Option<String>,
    pub task_chain_id: Option<u64>,
    pub task_mode: Option<String>,
    pub task_expired: bool,
    pub submission_window_open: Option<bool>,
    pub task_is_private: bool,
    pub private_unlocked: bool,
    pub task_has_evaluator: bool,
    pub entry_eligible: Option<bool>,
    pub entry_reasons: Vec<String>,
    pub staged_artifact_count: Option<usize>,
    pub staged_ready: Option<bool>,
    pub staged_secret_blocked: bool,
    pub staged_checks_failed: bool,
    pub required_escrow_micro_usd: u64,
    pub required_fee_micro_usd: u64,
    pub task_requires_tap: bool,
    pub tap_verified: Option<bool>,
    pub tap_enrolment_pending: bool,
    pub submit_requires_payment: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionGraphReport {
    pub overall_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_blocker: Option<ActionBlocker>,
    pub blockers: Vec<ActionBlocker>,
    pub goals: BTreeMap<String, GoalReadiness>,
}

fn mk_blocker(
    code: &str,
    severity: ActionBlockerSeverity,
    title: impl Into<String>,
    detail: impl Into<String>,
    next_step_label: impl Into<String>,
    recovery_action: &str,
) -> ActionBlocker {
    ActionBlocker {
        code: code.into(),
        severity,
        title: title.into(),
        detail: detail.into(),
        next_step_label: next_step_label.into(),
        recovery_action: recovery_action.into(),
    }
}

fn bl(
    code: &str,
    title: impl Into<String>,
    detail: impl Into<String>,
    next: impl Into<String>,
    action: &str,
) -> ActionBlocker {
    mk_blocker(
        code,
        ActionBlockerSeverity::Blocking,
        title,
        detail,
        next,
        action,
    )
}

fn build_goal(goal: &str, blockers: Vec<ActionBlocker>) -> GoalReadiness {
    let primary_blocker = blockers
        .iter()
        .find(|b| b.severity == ActionBlockerSeverity::Blocking)
        .or_else(|| blockers.first())
        .cloned();
    let has_blocking = primary_blocker
        .as_ref()
        .is_some_and(|b| b.severity == ActionBlockerSeverity::Blocking);
    let status = if has_blocking {
        "blocked"
    } else if !blockers.is_empty() {
        "advisory"
    } else {
        "ready"
    }
    .into();
    GoalReadiness {
        goal: goal.into(),
        ready: !has_blocking,
        status,
        primary_blocker,
        blockers,
    }
}

impl TaskmarketController {
    /// Deterministic cross-platform Action-Graph evaluator shared between macOS GUI,
    /// Windows/Linux GUI, and MCP `cloak_tm_status` so humans and coding agents see
    /// the exact same blocker codes, plain-English causes, and 1-click recovery actions.
    pub fn evaluate_action_graph(
        &self,
        data_dir: &Path,
        input: &ActionGraphInput,
    ) -> ActionGraphReport {
        use ActionBlockerSeverity::{Advisory, Blocking};
        let bl_if =
            |ok: bool, c: &str, t: &str, d: &str, n: &str, a: &str| ok.then(|| bl(c, t, d, n, a));
        let adv_if = |ok: bool, c: &str, t: &str, d: &str, n: &str, a: &str| {
            ok.then(|| mk_blocker(c, Advisory, t, d, n, a))
        };
        let now = Utc::now();
        let ws = self.wallet_status();
        let gate = self.config.network_gate_status();
        let allow = self.config.grant.fee_allowance_at(now);
        let spec = network_spec_for_chain(self.config.chain_id);
        let net_name = spec.map_or("active network", |s| s.display_name);
        let token_sym = spec.map_or("USDC", |s| s.token_symbol);
        let local_n = input
            .local_models_installed
            .unwrap_or_else(|| installed_model_ids(data_dir).len());

        let net = if input.offline_session_enforced {
            Some(bl(
                "CLOAK_OFFLINE_SESSION_ACTIVE",
                "Offline Session is active",
                "Network browsing, syncing, and Taskmarket actions are paused while Offline Session is on.",
                "End Offline Session",
                "DISABLE_OFFLINE_SESSION",
            ))
        } else if self.config.security_profile != SecurityProfile::PrivateCloud {
            Some(bl(
                "CLOAK_NETWORK_GATE_BLOCKED",
                format!(
                    "Taskmarket requires All modes (currently {:?})",
                    self.config.security_profile
                ),
                "Persistent wallet-linked marketplace activity is blocked outside All modes.",
                "Switch to All Modes",
                "SWITCH_SECURITY_PROFILE_TO_PRIVATE_CLOUD",
            ))
        } else {
            bl_if(
                !gate.allowed,
                "CLOAK_TOR_NOT_RUNNING",
                "Tor is required for Taskmarket",
                "Tor is currently stopped, and Taskmarket is configured to require Tor.",
                "Start Tor",
                "START_TOR_OR_WAIT_FOR_BOOTSTRAP",
            )
        };
        let spend_corrupt = self.effective_spend_persistence_error().is_some()
            || self.spend_ledger.snapshot(now).corruption.is_some();
        let spend = bl_if(
            spend_corrupt,
            "CLOAK_SPEND_LEDGER_CORRUPT",
            "Spending ledger needs recovery",
            "Paid actions are paused until you review and reset the unreadable spending ledger.",
            "Acknowledge & Reset",
            "ACKNOWLEDGE_AND_RESET_CORRUPT_LEDGER_IN_DESKTOP",
        );
        let wallet = if !ws.key_stored_in_vault {
            Some(bl(
                "TM_WALLET_NOT_CONFIGURED",
                "No Taskmarket wallet set up",
                "Create a dedicated Taskmarket vault wallet or reuse an existing Cloak Base wallet to claim, submit, or post tasks.",
                "Set Up Wallet…",
                "OPEN_CLOAK_TASKMARKET_SETUP_WALLET",
            ))
        } else {
            bl_if(
                !ws.address_matches_vault,
                "TM_WALLET_VAULT_UNREADABLE",
                "Taskmarket wallet vault is locked or mismatched",
                "Cloak could not verify the sealed wallet key against the configured address. \
                 Unlock your OS keyring or re-import the wallet.",
                "Open Wallet Setup…",
                "UNLOCK_OS_KEYRING_OR_REIMPORT_WALLET",
            )
        };
        let need_legal = ws.key_stored_in_vault
            && input
                .legal_enforcement_enabled
                .unwrap_or_else(|| !self.cached_legal_enforcement_disabled())
            && !input
                .legal_accepted
                .unwrap_or_else(|| self.has_active_legal_receipt());
        let (legal_code, legal_title) = if input.legal_version_changed {
            (
                "TM_LEGAL_VERSION_CHANGED",
                "Updated Taskmarket legal terms require review",
            )
        } else {
            (
                "TM_LEGAL_ACCEPTANCE_REQUIRED",
                "Accept Taskmarket legal terms",
            )
        };
        let legal = bl_if(
            need_legal,
            legal_code,
            legal_title,
            "Taskmarket requires an explicit wallet signature accepting the latest Terms of Service before write actions.",
            "Review Legal Terms…",
            "REVIEW_AND_SIGN_LEGAL_TERMS_IN_DESKTOP",
        );
        let disabled = bl_if(
            !self.config.enabled,
            "TM_DISABLED",
            "Taskmarket actions are turned off",
            "Public browsing stays available, but claiming, submitting, posting, and agent proposals require enabling Taskmarket.",
            "Enable Taskmarket",
            "ENABLE_TASKMARKET_IN_SETTINGS",
        );
        let paused = bl_if(
            self.config.paused,
            "TM_PAUSED",
            "Taskmarket earning is paused",
            "New claims, bids, pitches, and task creation are paused. Active commitments remain actionable.",
            "Resume Earning",
            "RESUME_TASKMARKET_EARNING",
        );
        let wpaused = bl_if(
            self.config.worker_paused,
            "TM_WORKER_PAUSED",
            "Worker earning is paused",
            "New task claims, bids, pitches, and campaign entries are paused while requester actions stay available.",
            "Resume Worker Earning",
            "RESUME_TASKMARKET_EARNING",
        );
        let fee = if allow.is_expired(now) {
            Some(bl(
                "TM_FEE_ALLOWANCE_EXPIRED",
                "Taskmarket permission expired",
                "Your device grant fee allowance has expired. Renew the grant to resume paid actions.",
                "Renew 24h Permission",
                "RENEW_OR_RAISE_DEVICE_GRANT_FEE_ALLOWANCE",
            ))
        } else if input.required_fee_micro_usd > 0
            && input.required_fee_micro_usd > allow.remaining_micro_usd()
        {
            Some(bl(
                "TM_FEE_ALLOWANCE_EXHAUSTED",
                "24h fee allowance reached",
                format!(
                    "Action fee ceiling ({}) exceeds your remaining 24h fee allowance ({} left of {}).",
                    format_micro_usd(input.required_fee_micro_usd),
                    format_micro_usd(allow.remaining_micro_usd()),
                    format_micro_usd(allow.rolling_limit_micro_usd),
                ),
                "Adjust Fee Limit…",
                "RENEW_OR_RAISE_DEVICE_GRANT_FEE_ALLOWANCE",
            ))
        } else {
            None
        };
        let active_n = self.config.project_authority.active_task_ids.len();
        let max_n = self.config.grant.max_active_commitments;
        let commit = (active_n >= max_n).then(|| {
            bl(
                "TM_COMMITMENT_LIMIT_REACHED",
                format!("Commitment limit reached ({active_n} of {max_n} active)"),
                "Complete or release an active task, or raise your active commitment limit.",
                "View Active Work",
                "COMPLETE_OR_FORFEIT_ACTIVE_TASK_OR_RAISE_CAP",
            )
        });
        let chain = input
            .task_chain_id
            .filter(|&cid| cid != self.config.chain_id)
            .map(|cid| {
                let target =
                    network_spec_for_chain(cid).map_or("target network", |s| s.display_name);
                bl(
                    "TM_CHAIN_MISMATCH",
                    format!("Task is on {target}"),
                    format!(
                        "Your active Taskmarket network is {net_name}. \
                         Switch to {target} to interact with this task."
                    ),
                    format!("Switch to {target}"),
                    "SWITCH_TASKMARKET_NETWORK",
                )
            });
        let expired = bl_if(
            input.task_expired,
            "TM_TASK_EXPIRED",
            "Task has expired",
            "This task's deadline has passed and it is read-only.",
            "Browse Open Tasks",
            "SKIP_TASK_OR_USE_EVALUATE_FLOW",
        );
        let closed = bl_if(
            input.submission_window_open == Some(false),
            "TM_SUBMISSION_WINDOW_CLOSED",
            "Submission window is closed",
            "This task is no longer accepting new worker entries or submissions.",
            "Browse Open Tasks",
            "SKIP_TASK_OR_USE_EVALUATE_FLOW",
        );
        let balance_shortfall = |needed: u64, zero_adv: bool| -> Option<ActionBlocker> {
            if let Some(rpc_err) = trim_nonempty(input.wallet_balance_rpc_error.as_deref()) {
                return Some(mk_blocker(
                    "TM_WALLET_BALANCE_UNAVAILABLE",
                    Advisory,
                    "Balance could not be verified",
                    format!(
                        "RPC error on {net_name}: {rpc_err}. Verify your {token_sym} balance before sending."
                    ),
                    "Retry Balance",
                    "RETRY_WALLET_BALANCE",
                ));
            }
            let bal = input.wallet_balance_micro_usd?;
            if needed > 0 && bal < needed {
                Some(bl(
                    "TM_WALLET_INSUFFICIENT_BALANCE",
                    format!(
                        "Needs {} {token_sym} on {net_name}",
                        format_micro_usd(needed)
                    ),
                    format!(
                        "Current balance is {} {token_sym}. Fund your Taskmarket wallet before confirming.",
                        format_micro_usd(bal)
                    ),
                    "Copy Deposit Address",
                    "FUND_TASKMARKET_WALLET",
                ))
            } else if zero_adv && bal == 0 {
                Some(mk_blocker(
                    "TM_WALLET_UNFUNDED",
                    Advisory,
                    format!("Wallet has $0.00 {token_sym} on {net_name}"),
                    format!("Paid Taskmarket actions require {token_sym} on {net_name}."),
                    "Copy Deposit Address",
                    "FUND_TASKMARKET_WALLET",
                ))
            } else {
                None
            }
        };

        let solve_local = if local_n == 0 {
            Some(bl(
                "CLOAK_NO_LOCAL_MODEL_INSTALLED",
                "No local model installed",
                "Download a local model in Local Models to solve tasks on this device at $0 compute cost.",
                "Install Model…",
                "LOAD_LOCAL_MODEL_OR_FUND_CLOUD_PROVIDER",
            ))
        } else if let Some(ref rec_id) = input.recommended_model_id
            && !rec_id.is_empty()
            && !input.recommended_model_installed
        {
            let detail = if input.recommended_model_fits_hardware {
                "You can install it for best accuracy or solve with an already-installed local model."
            } else {
                "This task recommends a larger model than your local RAM; use an installed model or Private Cloud."
            };
            Some(mk_blocker(
                "CLOAK_RECOMMENDED_MODEL_NOT_INSTALLED",
                Advisory,
                format!("Recommended model {rec_id} is not installed"),
                detail,
                "Install Model…",
                "LOAD_LOCAL_MODEL_OR_FUND_CLOUD_PROVIDER",
            ))
        } else {
            adv_if(
                trim_nonempty(input.selected_model.as_deref()).is_none(),
                "CLOAK_AGENT_MODEL_NOT_SELECTED",
                "No default chat model selected",
                "Select a local model in Local Models or let Cloak choose automatically.",
                "Pick Model…",
                "PICK_LOCAL_MODEL",
            )
        };
        let door_b = bl_if(
            input.door_open == Some(false),
            "CLOAK_DOOR_STOPPED",
            "Cloak Incognito gateway is stopped",
            "Start Cloak Incognito so coding agents and the Pi sandbox can reach local models and MCP tools.",
            "Start Cloak Incognito",
            "START_CLOAK_INCOGNITO",
        );
        let vm_b = adv_if(
            input.microvm_running == Some(false),
            "CLOAK_MICROVM_STOPPED",
            "Isolated Linux MicroVM is stopped",
            "Start the MicroVM to run Pi autonomously in a NIC-less sandbox, or work in Isolated Chat.",
            "Start MicroVM",
            "START_MICROVM",
        );
        let route_b = bl_if(
            local_n == 0 && input.cloud_ai_ready == Some(false),
            "CLOAK_NO_INFERENCE_ROUTE_READY",
            "No local model or funded cloud AI route",
            "Install a local model ($0) or fund a Cloud AI provider before running an agent solver.",
            "Install Local Model…",
            "LOAD_LOCAL_MODEL_OR_FUND_CLOUD_PROVIDER",
        );
        let margin_b = input
            .task_id
            .as_deref()
            .and_then(|tid| check_task_margin_budget(data_dir, tid, 1))
            .filter(|chk| !chk.allowed)
            .map(|chk| {
                let reason = chk.reason.unwrap_or_else(|| {
                    "Cloud spend cap reached for this task; switch to Local AI ($0) or raise margin cap.".into()
                });
                mk_blocker(
                    "TM_MARGIN_BUDGET_EXHAUSTED",
                    if local_n == 0 { Blocking } else { Advisory },
                    "Task cloud spend cap reached",
                    reason,
                    if local_n > 0 { "Use Local AI ($0)" } else { "Raise Margin Cap…" },
                    "SWITCH_TO_LOCAL_MODEL_OR_RAISE_MARGIN_CAP",
                )
            });
        let mcp_b = adv_if(
            input.connected_mcp_count == Some(0),
            "CLOAK_NO_MCP_AGENT_CONNECTED",
            "No coding agent connected to Cloak MCP",
            "Connect Claude Code, Codex, OpenCode, or another harness in Agents & Setup so it can use Taskmarket MCP tools.",
            "Connect Coding Agent…",
            "OPEN_AGENTS_SETUP",
        );
        let unlocked = input.private_unlocked
            || input
                .task_id
                .as_deref()
                .is_some_and(|t| self.event_feed.unlocked_private_task_ids.contains(t));
        let priv_locked = bl_if(
            input.task_is_private && !unlocked,
            "TM_TASK_PRIVATE_LOCKED",
            "Private task requires access password",
            "Unlock this task with its access password before claiming or entering.",
            "Unlock Task",
            "UNLOCK_PRIVATE_TASK",
        );
        let (local_tap_verified, local_tap_pending) = self.local_tap_state();
        let tap_verified = input.tap_verified.unwrap_or(local_tap_verified);
        let tap_pending = input.tap_enrolment_pending || local_tap_pending;
        let tap_blocker = (input.task_requires_tap && !tap_verified).then(|| {
            if tap_pending {
                bl(
                    "TM_TAP_ENROLMENT_PENDING",
                    "Finish Visa TAP card verification",
                    "Complete the hosted Visa card & bank check in your browser, then check status in Cloak.",
                    "Check TAP Status",
                    "POLL_TAP_ENROLMENT",
                )
            } else {
                bl(
                    "TM_TAP_VERIFICATION_REQUIRED",
                    "Visa TAP verification required",
                    "This bounty requires a Visa TAP-verified agent key. Enroll in Cloak (no charge) or import an existing TAP key.",
                    "Verify with Visa TAP…",
                    "ENROL_TAP_KEY",
                )
            }
        });
        let non_tap_reasons: Vec<&str> = input
            .entry_reasons
            .iter()
            .filter(|r| !r.to_ascii_lowercase().contains("visa tap"))
            .map(String::as_str)
            .collect();
        let ineligible = (input.entry_eligible == Some(false)
            && (tap_blocker.is_none() || !non_tap_reasons.is_empty()))
        .then(|| {
            let txt = if !non_tap_reasons.is_empty() {
                non_tap_reasons.join("; ")
            } else if !input.entry_reasons.is_empty() {
                input.entry_reasons.join("; ")
            } else {
                "Your wallet does not currently meet this task's entry requirements.".into()
            };
            bl(
                "TM_TASK_INELIGIBLE", "Ineligible for this task", txt,
                "Browse Eligible Tasks", "SKIP_TASK_OR_USE_EVALUATE_FLOW",
            )
        });
        let staged_n = input.staged_artifact_count.unwrap_or_else(|| {
            input
                .task_id
                .as_deref()
                .map_or(0, |t| self.artifacts.values().filter(|a| a.task_id == t).count())
        });
        let artifact_b = if input.task_id.is_some() && staged_n == 0 {
            Some(bl(
                "TM_ARTIFACT_REQUIRED", "Stage a deliverable file first",
                "No deliverable artifact is staged for this task yet.",
                "Stage Deliverable…", "STAGE_AND_VERIFY_ARTIFACT_FIRST",
            ))
        } else if input.staged_secret_blocked {
            Some(bl(
                "TM_DISCLOSURE_BLOCKED", "Deliverable blocked by Private Data Mask",
                "Remove detected secrets or private terms from the staged file, then re-scan.",
                "Re-scan Deliverable", "FIX_FAILING_CHECKS_OR_SCRUB_SECRETS",
            ))
        } else {
            bl_if(
                input.staged_checks_failed || input.staged_ready == Some(false),
                "TM_ARTIFACT_CHECKS_FAILED", "Staged deliverable failed checks",
                "Fix the failing acceptance checks and re-stage before submitting.",
                "Re-scan Deliverable", "FIX_FAILING_CHECKS_OR_SCRUB_SECRETS",
            )
        };
        let escrow_limit = self.config.escrow_authority.max_single_escrow_micro_usd;
        let escrow_cap = (input.required_escrow_micro_usd > escrow_limit).then(|| {
            bl(
                "TM_ESCROW_CAP_EXCEEDED", "Escrow exceeds per-task limit",
                format!(
                    "Requested escrow ({}) exceeds your per-task ceiling ({}).",
                    format_micro_usd(input.required_escrow_micro_usd),
                    format_micro_usd(escrow_limit),
                ),
                "Adjust Escrow Limit…", "REDUCE_ESCROW_OR_RAISE_CAP",
            )
        });
        let eval_b = bl_if(
            input.task_has_evaluator, "TM_TASK_REQUIRES_EVALUATOR", "Settled by assigned evaluator",
            "Direct Accept & Pay is disabled because an external evaluator grades and settles this task.",
            "Inspect Verdict", "SKIP_TASK_OR_USE_EVALUATE_FLOW",
        );
        let pin_missing = (!self.config.withdrawal_pins.contains_key(&self.config.chain_id)).then(|| {
            bl(
                "TM_WITHDRAWAL_PIN_MISSING", "Save a withdrawal address first",
                format!("Pin and register a withdrawal destination on {net_name} before withdrawing."),
                "Pin Withdrawal Address", "PIN_WITHDRAWAL_ADDRESS",
            )
        });
        let priv_chain = bl_if(
            self.config.chain_id != TASKMARKET_BASE_CHAIN_ID,
            "TM_PRIVATE_DEPOSIT_BASE_ONLY", "Private Funds deposit requires Base Mainnet",
            "Switch Taskmarket to Base Mainnet (8453) to deposit USDC into Private Funds.",
            "Switch to Base Mainnet", "SWITCH_TASKMARKET_NETWORK",
        );
        let bal_fee = balance_shortfall(input.required_fee_micro_usd, false);
        let bal_submit = (input.submit_requires_payment != Some(false)).then(|| bal_fee.clone()).flatten();
        let bal_post = balance_shortfall(
            input.required_escrow_micro_usd.saturating_add(input.required_fee_micro_usd),
            true,
        );
        let bal_withdraw = balance_shortfall(input.required_escrow_micro_usd.max(1), false);
        let bal_priv = balance_shortfall(500_000, false);

        type BlockerRefs<'a> = &'a [&'a Option<ActionBlocker>];
        let base3: BlockerRefs<'_> = &[&net, &spend, &wallet];
        let base4: BlockerRefs<'_> = &[&net, &spend, &wallet, &disabled];
        let mut goals = BTreeMap::new();
        let goal_defs: [(&str, BlockerRefs<'_>, BlockerRefs<'_>); 9] = [
            ("browse", &[&net], &[]),
            ("solveLocally", &[&solve_local], &[]),
            ("solveWithAgent", &[&door_b, &vm_b, &route_b, &margin_b, &mcp_b], &[]),
            (
                "claimOrEnter",
                base4,
                &[
                    &paused, &wpaused, &legal, &chain, &tap_blocker, &commit, &fee, &expired,
                    &closed, &priv_locked, &ineligible, &bal_fee,
                ],
            ),
            (
                "submitWork",
                base4,
                &[&legal, &chain, &tap_blocker, &fee, &expired, &closed, &artifact_b, &bal_submit],
            ),
            ("postTask", base4, &[&paused, &legal, &fee, &escrow_cap, &bal_post]),
            ("reviewAndPay", base4, &[&legal, &eval_b]),
            ("withdraw", base3, &[&pin_missing, &bal_withdraw]),
            ("depositPrivate", &[&net, &priv_chain, &wallet, &bal_priv], &[]),
        ];
        for (name, pre, extra) in goal_defs {
            let list = pre.iter().chain(extra).filter_map(|o| (*o).clone()).collect();
            goals.insert(name.into(), build_goal(name, list));
        }
        let mut seen = BTreeSet::new();
        let blockers = [
            net, spend, wallet, disabled, paused, wpaused, legal, fee, commit, chain,
            balance_shortfall(0, true), (local_n == 0).then_some(solve_local).flatten(),
        ]
        .into_iter()
        .flatten()
        .filter(|b| seen.insert(b.code.clone()))
        .collect();
        let top = build_goal("", blockers);
        ActionGraphReport {
            overall_ready: top.ready, primary_blocker: top.primary_blocker,
            blockers: top.blockers, goals,
        }
    }
}
