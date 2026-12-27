//! Stage 2: Governed local CLI subagent lifecycle (`agy`), owner-verified spawn
//! proposals, Privacy-Shield prompt screening, ephemeral `0600` `--settings`
//! scoping, live NDJSON `stream-json` progress parsing, concurrency caps, and
//! unconditional process-group teardown.

use cloak_core::external_mcp::build_scrubbed_stdio_env;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use cloak_core::trust_bundle::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub type WorkerUpdate = Arc<dyn Fn(&str) + Send + Sync>;

use crate::channel::{ChannelStore, DeliveryStatus, PeerMessageRecord, canonical_project_key};
use crate::cli_usage::{
    CLI_AGY_ID, CliUsageReport, TaskTier, is_safe_model_id, locate_cli_binary,
    recommend_gemini_tiers,
};
use crate::ocs_adapter::{deliver_via_ocs, locate_ocs_binary};
use crate::shield::{sanitize_inbound_preview, sanitize_outbound_message};
use crate::worktree::{
    IsolatedWorktree, WorktreeReviewState, apply_worktree_patch, collect_worktree_diff,
    create_isolated_worktree, remove_worktree,
};

pub const MAX_CONCURRENT_CLI_WORKERS: usize = 6;
const MAX_RETAINED_WORKERS: usize = 24;
const MAX_SPAWN_PROPOSALS_RETAINED: usize = 100;
const MAX_SPAWN_PROPOSALS_FILE_BYTES: u64 = 1024 * 1024;
const MAX_WORKER_STDOUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_WORKER_STDERR_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_PREVIEW_CHARS: usize = 8_000;
const MAX_JSON_SCHEMA_BYTES: usize = 16 * 1024;
const DEFAULT_PRINT_TIMEOUT_SECS: u64 = 600;
const MIN_PRINT_TIMEOUT_SECS: u64 = 30;
const MAX_PRINT_TIMEOUT_SECS: u64 = 1800;

const SCOPED_EDIT_TOOLS: &[&str] = &[
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "write_file",
    "edit_file",
];
const RESERVED_DENIED_TOOLS: &[&str] = &[
    "run_command",
    "run_shell_command",
    "Bash",
    "manage_task",
    "search_web",
    "read_url_content",
    "WebSearch",
    "WebFetch",
    "ask_question",
    "call_mcp_tool",
    "list_resources",
    "read_resource",
    "invoke_subagent",
    "define_subagent",
    "manage_subagents",
    "send_message",
    "swarm",
    "run_workflow",
    "schedule",
    "mcp_*",
    "mcp__*",
    "cloak_peer_*",
    "cloak_delegate",
    "cloak_assign",
];

static SPAWN_PROPOSAL_WRITES: Mutex<()> = Mutex::new(());

pub const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 60;
pub const MAX_WAIT_TIMEOUT_SECS: u64 = 300;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitForMode {
    Any,
    All,
}

impl WaitForMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).unwrap_or("any") {
            "" | "any" | "first" => Ok(Self::Any),
            "all" => Ok(Self::All),
            other => Err(format!(
                "Unsupported waitFor '{other}'. Use 'any' or 'all'."
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitWorkersOutcome {
    #[serde(default)]
    pub satisfied: bool,
    pub timed_out: bool,
    pub wait_for: WaitForMode,
    pub remaining_active: usize,
    #[serde(default)]
    pub missing_worker_ids: Vec<Uuid>,
    pub workers: Vec<CliWorkerSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerAccessMode {
    ReadOnly,
    ScopedEdits,
}

impl WorkerAccessMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).unwrap_or("read_only") {
            "" | "read_only" | "read-only" | "plan" => Ok(Self::ReadOnly),
            "scoped_edits" | "scoped-edits" | "accept_edits" | "accept-edits" | "edit" => {
                Ok(Self::ScopedEdits)
            }
            other => Err(format!(
                "Unsupported accessMode '{other}'. Use 'read_only' or 'scoped_edits'."
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read-only",
            Self::ScopedEdits => "Scoped edits",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliWorkerState {
    Running,
    Stopping,
    NeedsReview,
    Completed,
    Discarded,
    Refused,
    Empty,
    Interrupted,
    Stopped,
    QuotaExhausted,
    TimedOut,
    Failed,
}

impl CliWorkerState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Stopping => "Stopping",
            Self::NeedsReview => "Needs review",
            Self::Completed => "Completed",
            Self::Discarded => "Discarded",
            Self::Refused => "Refused",
            Self::Empty => "No result",
            Self::Interrupted => "Interrupted",
            Self::Stopped => "Stopped",
            Self::QuotaExhausted => "Quota full",
            Self::TimedOut => "Timed out",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnProposalStatus {
    Pending,
    Approved,
    Spawned,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSpawnProposal {
    pub proposal_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub project_root: String,
    pub project_slug: String,
    pub workdir: String,
    pub caller_label: String,
    pub runtime: String,
    pub title: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub access_mode: WorkerAccessMode,
    #[serde(default)]
    pub isolate_worktree: bool,
    #[serde(default = "default_true")]
    pub auto_post_to_bus: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_caller_peer: Option<String>,
    pub timeout_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<String>,
    pub masked_prompt: String,
    pub masked_count: usize,
    pub payload_sha256: String,
    pub policy_epoch: u64,
    pub status: SpawnProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnProposalsState {
    #[serde(default)]
    proposals: Vec<PeerSpawnProposal>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliWorkerUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliWorkerSnapshot {
    pub worker_id: Uuid,
    pub runtime: String,
    pub title: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub access_mode: WorkerAccessMode,
    pub project_slug: String,
    pub project_name: String,
    pub caller_label: String,
    pub state: CliWorkerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_step: Option<String>,
    pub step_count: u32,
    pub masked_count: usize,
    pub usage: CliWorkerUsage,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    pub elapsed_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    #[serde(default)]
    pub isolated_worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_base_commit: Option<String>,
    #[serde(default)]
    pub worktree_changed_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_diff_stat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_patch_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_status: Option<WorktreeReviewState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_seq: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ValidatedSpawnSpec {
    pub project_root: PathBuf,
    pub canonical_root: String,
    pub project_slug: String,
    pub workdir: PathBuf,
    pub caller_label: String,
    pub runtime: String,
    pub title: String,
    pub model: String,
    pub effort: Option<String>,
    pub access_mode: WorkerAccessMode,
    pub isolate_worktree: bool,
    pub auto_post_to_bus: bool,
    pub notify_caller_peer: Option<String>,
    pub timeout_seconds: u64,
    pub resume_conversation_id: Option<String>,
    pub json_schema: Option<String>,
    pub masked_prompt: String,
    pub masked_count: usize,
}

impl ValidatedSpawnSpec {
    pub fn digest(&self) -> String {
        let input = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.project_slug,
            self.workdir.to_string_lossy(),
            self.runtime,
            self.model,
            self.effort.as_deref().unwrap_or(""),
            self.access_mode.label(),
            self.isolate_worktree,
            self.auto_post_to_bus,
            self.notify_caller_peer.as_deref().unwrap_or(""),
            self.timeout_seconds,
            self.resume_conversation_id.as_deref().unwrap_or(""),
            self.json_schema.as_deref().unwrap_or(""),
            self.masked_prompt,
        );
        sha256_hex(input.as_bytes())
    }
}

pub fn spawn_proposal_digest(p: &PeerSpawnProposal) -> String {
    let input = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        p.project_slug,
        p.workdir,
        p.runtime,
        p.model,
        p.effort.as_deref().unwrap_or(""),
        p.access_mode.label(),
        p.isolate_worktree,
        p.auto_post_to_bus,
        p.notify_caller_peer.as_deref().unwrap_or(""),
        p.timeout_seconds,
        p.resume_conversation_id.as_deref().unwrap_or(""),
        p.json_schema.as_deref().unwrap_or(""),
        p.masked_prompt,
    );
    sha256_hex(input.as_bytes())
}

fn clean_short_text(raw: &str, max: usize, fallback: &str) -> String {
    let s: String = raw
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect();
    if s.trim().is_empty() {
        fallback.to_owned()
    } else {
        s.trim().to_owned()
    }
}

fn validate_effort(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "none" | "low" | "medium" | "high" | "xhigh" | "max"
    ) {
        Ok(Some(lower))
    } else {
        Err(format!(
            "Unsupported effort '{s}'. Use none, low, medium, high, xhigh, or max."
        ))
    }
}

fn validate_resume_id(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = Uuid::parse_str(s)
        .map_err(|_| "resumeConversationId must be a valid conversation UUID.".to_owned())?;
    Ok(Some(parsed.to_string()))
}

fn validate_json_schema(raw: Option<&Value>) -> Result<Option<String>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let text = match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("jsonSchema string must be valid JSON: {e}"))?;
            if !parsed.is_object() {
                return Err("jsonSchema must be a JSON object.".into());
            }
            serde_json::to_string(&parsed).map_err(|e| format!("Invalid jsonSchema: {e}"))?
        }
        Value::Object(_) => {
            serde_json::to_string(val).map_err(|e| format!("Invalid jsonSchema: {e}"))?
        }
        _ => return Err("jsonSchema must be a JSON object or JSON schema string.".into()),
    };
    if text.len() > MAX_JSON_SCHEMA_BYTES {
        return Err(format!(
            "jsonSchema exceeds {MAX_JSON_SCHEMA_BYTES} byte limit."
        ));
    }
    Ok(Some(text))
}

fn resolve_scoped_workdir(project_root: &Path, subdir: Option<&str>) -> Result<PathBuf, String> {
    let canon_root = std::fs::canonicalize(project_root)
        .map_err(|e| format!("Approved project folder is unavailable: {e}"))?;
    let Some(sub) = subdir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(canon_root);
    };
    let candidate = Path::new(sub);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canon_root.join(candidate)
    };
    let canon_sub = std::fs::canonicalize(&joined)
        .map_err(|e| format!("Requested workdir/subdir does not exist: {e}"))?;
    if !canon_sub.is_dir() {
        return Err("Requested workdir/subdir is not a directory.".into());
    }
    if !canon_sub.starts_with(&canon_root) {
        return Err("Requested workdir/subdir escapes the approved Cloak project folder.".into());
    }
    Ok(canon_sub)
}

/// Validates and Privacy-Shield-screens a `cloak_peer_spawn` MCP request.
pub fn validate_spawn_request(
    project_root: &Path,
    args: &Value,
    caller_label: &str,
    private_terms: &[String],
    cached_usage: Option<&CliUsageReport>,
) -> Result<ValidatedSpawnSpec, String> {
    let runtime = args
        .get("runtime")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(CLI_AGY_ID);
    if !runtime.eq_ignore_ascii_case(CLI_AGY_ID) {
        return Err(format!(
            "Unsupported managed CLI runtime '{runtime}'. Currently supported: 'agy'."
        ));
    }
    let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
    let sanitized = sanitize_outbound_message(prompt, private_terms).map_err(|e| e.to_string())?;
    let access_mode = WorkerAccessMode::parse(
        args.get("accessMode")
            .or_else(|| args.get("access_mode"))
            .and_then(Value::as_str),
    )?;
    let isolate_worktree = args
        .get("isolateWorktree")
        .or_else(|| args.get("isolate_worktree"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if isolate_worktree && access_mode != WorkerAccessMode::ScopedEdits {
        return Err("isolateWorktree: true requires accessMode: \"scoped_edits\".".into());
    }
    let auto_post_to_bus = args
        .get("autoPostToBus")
        .or_else(|| args.get("auto_post_to_bus"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let notify_caller_peer = match args
        .get("notifyCallerPeer")
        .or_else(|| args.get("notify_caller_peer"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let valid = raw.len() <= 96
                && !raw.starts_with('-')
                && !raw.contains('@')
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
            if !valid {
                return Err(format!("Invalid notifyCallerPeer target '{raw}'."));
            }
            Some(raw.to_owned())
        }
        None => None,
    };
    let timeout_seconds = args
        .get("timeoutSeconds")
        .or_else(|| args.get("timeout_seconds"))
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PRINT_TIMEOUT_SECS)
        .clamp(MIN_PRINT_TIMEOUT_SECS, MAX_PRINT_TIMEOUT_SECS);
    let effort = validate_effort(args.get("effort").and_then(Value::as_str))?;
    let resume_conversation_id = validate_resume_id(
        args.get("resumeConversationId")
            .or_else(|| args.get("resume_conversation_id"))
            .and_then(Value::as_str),
    )?;
    let json_schema =
        validate_json_schema(args.get("jsonSchema").or_else(|| args.get("json_schema")))?;
    let subdir = args
        .get("subdir")
        .or_else(|| args.get("workdir"))
        .and_then(Value::as_str);
    let workdir = resolve_scoped_workdir(project_root, subdir)?;

    let model = if let Some(explicit) = args
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_safe_model_id(explicit) {
            return Err(format!("Invalid model identifier '{explicit}'."));
        }
        explicit.to_owned()
    } else {
        let tier = args
            .get("tier")
            .and_then(Value::as_str)
            .and_then(TaskTier::parse)
            .unwrap_or(TaskTier::Standard);
        let rec = cached_usage
            .map(|r| r.recommended_tiers.clone())
            .unwrap_or_else(|| recommend_gemini_tiers(None, None, &[]));
        match tier {
            TaskTier::Deep => rec.deep,
            TaskTier::Standard => rec.standard,
            TaskTier::Fast => rec.fast,
        }
    };

    let (canonical_root, project_slug) = canonical_project_key(project_root);
    let fallback_title = format!("{} task", model);
    let raw_title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&fallback_title);
    let title = clean_short_text(raw_title, 72, &fallback_title);

    Ok(ValidatedSpawnSpec {
        project_root: project_root.to_path_buf(),
        canonical_root,
        project_slug,
        workdir,
        caller_label: clean_short_text(caller_label, 32, "external-mcp"),
        runtime: CLI_AGY_ID.to_owned(),
        title,
        model,
        effort,
        access_mode,
        isolate_worktree,
        auto_post_to_bus,
        notify_caller_peer,
        timeout_seconds,
        resume_conversation_id,
        json_schema,
        masked_prompt: sanitized.masked_text,
        masked_count: sanitized.masked_count,
    })
}

/// Owner-only disk store for staged CLI spawn proposals (`peer-bridge/spawn-proposals.json`).
#[derive(Debug, Clone)]
pub struct SpawnProposalStore {
    root: PathBuf,
}

impl SpawnProposalStore {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join("peer-bridge"),
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join("spawn-proposals.json")
    }

    fn read_all(&self) -> Result<SpawnProposalsState, String> {
        let p = self.path();
        reject_symlink_path(&p).map_err(|e| format!("Blocked symlink spawn proposals: {e}"))?;
        let Some(bytes) = read_bounded_regular_file_if_present(
            &p,
            MAX_SPAWN_PROPOSALS_FILE_BYTES,
            "spawn proposals",
        )
        .map_err(|e| format!("Failed reading spawn proposals: {e}"))?
        else {
            return Ok(SpawnProposalsState::default());
        };
        serde_json::from_slice(&bytes).map_err(|e| format!("Corrupt spawn proposals: {e}"))
    }

    fn write_all(&self, state: &SpawnProposalsState) -> Result<(), String> {
        reject_symlink_path(&self.root)
            .map_err(|e| format!("Blocked symlink peer-bridge dir: {e}"))?;
        make_owner_only_dir(&self.root)
            .map_err(|e| format!("Failed creating peer-bridge dir: {e}"))?;
        let p = self.path();
        reject_symlink_path(&p).map_err(|e| format!("Blocked symlink spawn proposals: {e}"))?;
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| format!("Failed encoding spawn proposals: {e}"))?;
        if bytes.len() as u64 > MAX_SPAWN_PROPOSALS_FILE_BYTES {
            return Err("Spawn proposal storage limit reached.".into());
        }
        write_owner_only_atomically(&p, &bytes)
            .map_err(|e| format!("Failed writing spawn proposals: {e}"))
    }

    /// Side-effect-free list of all spawn proposals.
    pub fn list(&self) -> Result<Vec<PeerSpawnProposal>, String> {
        Ok(self.read_all()?.proposals)
    }

    pub fn stage(&self, proposal: PeerSpawnProposal) -> Result<PeerSpawnProposal, String> {
        let _w = SPAWN_PROPOSAL_WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = self.read_all()?;
        state.proposals.push(proposal.clone());
        if state.proposals.len() > MAX_SPAWN_PROPOSALS_RETAINED {
            let terminal = state
                .proposals
                .iter()
                .position(|p| {
                    matches!(
                        p.status,
                        SpawnProposalStatus::Spawned
                            | SpawnProposalStatus::Rejected
                            | SpawnProposalStatus::Failed
                    )
                })
                .ok_or("Review outstanding CLI worker proposals before adding more.")?;
            state.proposals.remove(terminal);
        }
        self.write_all(&state)?;
        Ok(proposal)
    }

    pub fn update<F>(&self, proposal_id: Uuid, mutate: F) -> Result<PeerSpawnProposal, String>
    where
        F: FnOnce(&mut PeerSpawnProposal) -> Result<(), String>,
    {
        let _w = SPAWN_PROPOSAL_WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = self.read_all()?;
        let Some(entry) = state
            .proposals
            .iter_mut()
            .find(|p| p.proposal_id == proposal_id)
        else {
            return Err(format!("Spawn proposal '{proposal_id}' not found."));
        };
        mutate(entry)?;
        let out = entry.clone();
        self.write_all(&state)?;
        Ok(out)
    }
}

/// Ephemeral `0600` `--settings` JSON file automatically deleted when the worker exits.
struct EphemeralSettingsFile {
    path: PathBuf,
}

impl EphemeralSettingsFile {
    fn write_payload(data_dir: &Path, worker_id: Uuid, payload: &Value) -> Result<Self, String> {
        let dir = data_dir.join("peer-bridge").join("run-settings");
        reject_symlink_path(&dir).map_err(|e| format!("Blocked symlink run-settings dir: {e}"))?;
        make_owner_only_dir(&dir).map_err(|e| format!("Failed creating run-settings dir: {e}"))?;
        let path = dir.join(format!("{worker_id}.json"));
        reject_symlink_path(&path).map_err(|e| format!("Blocked symlink settings file: {e}"))?;
        let bytes = serde_json::to_vec(payload)
            .map_err(|e| format!("Failed encoding ephemeral worker settings: {e}"))?;
        write_owner_only_atomically(&path, &bytes)
            .map_err(|e| format!("Failed writing ephemeral worker settings: {e}"))?;
        Ok(Self { path })
    }

    fn create_scoped_edits(data_dir: &Path, worker_id: Uuid) -> Result<Self, String> {
        // Scoped edit-only allowlist (never auto-approves arbitrary shell commands,
        // never passes --dangerously-skip-permissions, never mutates ~/.gemini/settings.json).
        let payload = json!({
            "permissions": {
                "allow": SCOPED_EDIT_TOOLS
            }
        });
        Self::write_payload(data_dir, worker_id, &payload)
    }

    fn create_reserved(
        data_dir: &Path,
        worker_id: Uuid,
        access_mode: WorkerAccessMode,
    ) -> Result<Self, String> {
        let mut deny: Vec<&str> = RESERVED_DENIED_TOOLS.to_vec();
        let allow: &[&str] = match access_mode {
            WorkerAccessMode::ReadOnly => {
                deny.extend_from_slice(SCOPED_EDIT_TOOLS);
                &[]
            }
            WorkerAccessMode::ScopedEdits => SCOPED_EDIT_TOOLS,
        };
        let payload = json!({
            "permissions": {
                "allow": allow,
                "deny": deny
            }
        });
        Self::write_payload(data_dir, worker_id, &payload)
    }
}

impl Drop for EphemeralSettingsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn build_reserved_worker_env() -> Result<Vec<(String, String)>, String> {
    let mut env = build_scrubbed_stdio_env(&[], &BTreeMap::new())
        .map_err(|e| format!("Could not prepare worker environment: {e}"))?;
    #[cfg(unix)]
    if let Ok(lc) = std::env::var("LC_CTYPE")
        && !lc.is_empty()
    {
        env.push(("LC_CTYPE".into(), lc));
    }
    env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    env.push(("NO_COLOR".into(), "1".into()));
    Ok(env)
}

fn kill_process_tree(pid: u32) {
    #[cfg(unix)]
    {
        let pgid = format!("-{pid}");
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &pgid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        std::thread::sleep(Duration::from_millis(80));
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &pgid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Stop and expiry share the same child. Never signal a saved PID after it has been reaped.
struct WorkerProcess(Mutex<Option<Child>>);

impl WorkerProcess {
    fn stop(&self) -> bool {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(child) = slot.as_mut() else {
            return true;
        };
        kill_process_tree(child.id());
        let _ = child.kill();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    *slot = None;
                    return true;
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => return false,
            }
        }
    }

    fn wait(
        &self,
        deadline: Instant,
        drained: std::sync::mpsc::Receiver<()>,
    ) -> (Option<i32>, bool, bool) {
        // Some CLI versions ignore --print-timeout during startup. Bound both a blocked
        // pipe and a process that closes its output but keeps running.
        let left = deadline.saturating_duration_since(Instant::now());
        let mut expired = matches!(
            drained.recv_timeout(left),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        while !expired {
            let mut slot = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(child) = slot.as_mut() else {
                return (None, false, true);
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    *slot = None;
                    return (status.code(), false, true);
                }
                Err(_) => break,
                Ok(None) => {}
            }
            drop(slot);
            let remaining = deadline.saturating_duration_since(Instant::now());
            expired = remaining.is_zero();
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
        (None, expired, self.stop())
    }
}

struct LiveWorkerEntry {
    snap: CliWorkerSnapshot,
    started_monotonic: Instant,
    process: Option<Arc<WorkerProcess>>,
    stop_requested: bool,
    worktree_busy: bool,
}

impl LiveWorkerEntry {
    fn request_stop(&mut self, reason: &str) -> Option<Arc<WorkerProcess>> {
        self.stop_requested = true;
        self.snap.state = CliWorkerState::Stopping;
        self.snap.active_step = Some("Stopping".into());
        self.snap.error_summary = Some(reason.to_owned());
        self.process.clone()
    }
}

#[derive(Default)]
struct ManagerInner {
    workers: VecDeque<LiveWorkerEntry>,
    cached_usage: Option<CliUsageReport>,
}

mod history;
pub use history::OPERATION as PEER_WORKER_OP_ID;

/// Single-owner in-process manager for live governed CLI subagent workers (`agy`).
pub struct PeerWorkerManager {
    data_dir: PathBuf,
    inner: Mutex<ManagerInner>,
    status_changed: Condvar,
}

impl PeerWorkerManager {
    pub fn open(data_dir: &Path) -> Arc<Self> {
        let inner = ManagerInner {
            workers: history::load(data_dir),
            cached_usage: None,
        };
        Arc::new(Self {
            data_dir: data_dir.to_owned(),
            inner: Mutex::new(inner),
            status_changed: Condvar::new(),
        })
    }

    /// Side-effect-free read of the cached `agy usage` report (populated only on explicit refresh).
    pub fn cached_usage(&self) -> Option<CliUsageReport> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_usage
            .clone()
    }

    pub fn store_usage(&self, report: CliUsageReport) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_usage = Some(report);
    }

    /// Keep active work and unresolved reviews visible ahead of routine history.
    pub fn list_workers(&self, project_slug: Option<&str>) -> Vec<CliWorkerSnapshot> {
        let g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut snapshots: Vec<_> = g
            .workers
            .iter()
            .rev()
            .filter(|w| project_slug.is_none_or(|slug| w.snap.project_slug == slug))
            .map(|w| {
                let mut snap = w.snap.clone();
                if snap.state.is_active() {
                    snap.elapsed_secs = w.started_monotonic.elapsed().as_secs();
                }
                snap
            })
            .collect();
        snapshots.sort_by_key(|w| (!w.state.is_active(), !w.reviewable()));
        snapshots
    }

    pub fn get_worker(&self, worker_id: Uuid) -> Option<CliWorkerSnapshot> {
        let g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.workers
            .iter()
            .find(|w| w.snap.worker_id == worker_id)
            .map(|w| {
                let mut snap = w.snap.clone();
                if snap.state.is_active() {
                    snap.elapsed_secs = w.started_monotonic.elapsed().as_secs();
                }
                snap
            })
    }

    pub fn active_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .workers
            .iter()
            .filter(|w| w.snap.state.is_active())
            .count()
    }

    /// Zero-token blocking wait until `any` or `all` matching workers reach a terminal state.
    pub fn wait_for_workers(
        &self,
        project_slug: &str,
        worker_ids: Option<&[Uuid]>,
        wait_for: WaitForMode,
        timeout: Duration,
    ) -> WaitWorkersOutcome {
        let clamped = timeout.clamp(
            Duration::from_secs(1),
            Duration::from_secs(MAX_WAIT_TIMEOUT_SECS),
        );
        let deadline = Instant::now() + clamped;
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut tracked_ids: Vec<Uuid> = match worker_ids {
            Some(ids) if !ids.is_empty() => ids.to_vec(),
            _ => g
                .workers
                .iter()
                .filter(|w| w.snap.project_slug == project_slug && w.snap.state.is_active())
                .map(|w| w.snap.worker_id)
                .collect(),
        };

        tracked_ids.sort_unstable();
        tracked_ids.dedup();
        loop {
            let mut missing_worker_ids = Vec::new();
            let mut workers = Vec::new();
            for id in &tracked_ids {
                match g
                    .workers
                    .iter()
                    .find(|e| e.snap.worker_id == *id && e.snap.project_slug == project_slug)
                {
                    Some(entry) => {
                        let mut snap = entry.snap.clone();
                        if snap.state.is_active() {
                            snap.elapsed_secs = entry.started_monotonic.elapsed().as_secs();
                        }
                        workers.push(snap);
                    }
                    None if !missing_worker_ids.contains(id) => missing_worker_ids.push(*id),
                    None => (),
                }
            }
            let remaining_active = workers.iter().filter(|w| w.state.is_active()).count();
            let satisfied = !workers.is_empty()
                && match wait_for {
                    WaitForMode::Any => remaining_active < workers.len(),
                    WaitForMode::All => missing_worker_ids.is_empty() && remaining_active == 0,
                };
            let left = deadline.saturating_duration_since(Instant::now());
            let impossible = workers.is_empty()
                || (wait_for == WaitForMode::All && !missing_worker_ids.is_empty());
            if satisfied || impossible || left.is_zero() {
                return WaitWorkersOutcome {
                    satisfied,
                    timed_out: !satisfied && !impossible,
                    wait_for,
                    remaining_active,
                    missing_worker_ids,
                    workers,
                };
            }
            (g, _) = self
                .status_changed
                .wait_timeout(g, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Launches a validated, Privacy-Shield-screened, sandboxed `agy` worker subprocess.
    pub fn spawn_worker(
        self: &Arc<Self>,
        data_dir: &Path,
        spec: ValidatedSpawnSpec,
        on_update: WorkerUpdate,
    ) -> Result<CliWorkerSnapshot, String> {
        self.launch(data_dir, spec, None, on_update)
    }

    pub(super) fn spawn_reserved_worker(
        self: &Arc<Self>,
        data_dir: &Path,
        mut spec: ValidatedSpawnSpec,
        id: Uuid,
        on_update: WorkerUpdate,
    ) -> Result<CliWorkerSnapshot, String> {
        if spec.access_mode == WorkerAccessMode::ScopedEdits && !spec.isolate_worktree {
            return Err("Delegated edits require a separate worktree.".into());
        }
        spec.auto_post_to_bus = false;
        spec.notify_caller_peer = None;
        self.launch(data_dir, spec, Some(id), on_update)
    }

    fn launch(
        self: &Arc<Self>,
        data_dir: &Path,
        spec: ValidatedSpawnSpec,
        reserved: Option<Uuid>,
        on_update: WorkerUpdate,
    ) -> Result<CliWorkerSnapshot, String> {
        let bin = locate_cli_binary(&spec.runtime).ok_or_else(|| {
            format!(
                "CLI runtime '{}' is not installed on this device.",
                spec.runtime
            )
        })?;
        let worker_id = reserved.unwrap_or_else(Uuid::new_v4);
        let environment = if reserved.is_some() {
            Some(build_reserved_worker_env()?)
        } else {
            None
        };
        let isolated_wt = if spec.isolate_worktree {
            Some(create_isolated_worktree(
                data_dir,
                &spec.project_root,
                &spec.workdir,
                &spec.project_slug,
                worker_id,
            )?)
        } else {
            None
        };
        let ephemeral_settings =
            if reserved.is_some() || spec.access_mode == WorkerAccessMode::ScopedEdits {
                let settings = if reserved.is_some() {
                    EphemeralSettingsFile::create_reserved(data_dir, worker_id, spec.access_mode)
                } else {
                    EphemeralSettingsFile::create_scoped_edits(data_dir, worker_id)
                };
                match settings {
                    Ok(f) => Some(f),
                    Err(e) => {
                        if let Some(ref wt) = isolated_wt {
                            let _ = remove_worktree(wt);
                        }
                        return Err(e);
                    }
                }
            } else {
                None
            };

        let effective_cwd = isolated_wt
            .as_ref()
            .map_or(spec.workdir.as_path(), |wt| wt.worker_cwd.as_path());

        let mut cmd = Command::new(&bin);
        if let Some(env) = environment {
            cmd.env_clear().envs(env);
        }
        cmd.current_dir(effective_cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .arg("-p")
            .arg(&spec.masked_prompt)
            .arg("--model")
            .arg(&spec.model)
            .arg("--sandbox")
            .arg("--output-format")
            .arg("stream-json")
            .arg("--disable-slash-commands")
            .arg("--print-timeout")
            .arg(format!("{}s", spec.timeout_seconds));

        match spec.access_mode {
            WorkerAccessMode::ReadOnly => {
                cmd.arg("--mode").arg("plan");
            }
            WorkerAccessMode::ScopedEdits => {
                cmd.arg("--mode").arg("accept-edits");
            }
        }
        if let Some(ref f) = ephemeral_settings {
            cmd.arg("--settings").arg(&f.path);
        }
        if let Some(ref eff) = spec.effort {
            cmd.arg("--effort").arg(eff);
        }
        if let Some(ref conv) = spec.resume_conversation_id {
            cmd.arg("--resume").arg(conv);
        }
        if let Some(ref schema) = spec.json_schema {
            cmd.arg("--json-schema").arg(schema);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        // Reserve concurrency slot atomically before spawning child.
        let project_name = clean_short_text(
            spec.project_root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(""),
            32,
            "project",
        );
        let initial_snap = CliWorkerSnapshot {
            worker_id,
            runtime: spec.runtime.clone(),
            title: spec.title.clone(),
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            access_mode: spec.access_mode,
            project_slug: spec.project_slug.clone(),
            project_name,
            caller_label: spec.caller_label.clone(),
            state: CliWorkerState::Running,
            conversation_id: spec.resume_conversation_id.clone(),
            active_step: Some("Starting".into()),
            step_count: 0,
            masked_count: spec.masked_count,
            usage: CliWorkerUsage::default(),
            started_at: Utc::now(),
            finished_at: None,
            elapsed_secs: 0,
            exit_code: None,
            response_preview: None,
            error_summary: None,
            isolated_worktree: isolated_wt.is_some(),
            worktree_base_commit: isolated_wt.as_ref().map(|wt| wt.base_commit.clone()),
            worktree_changed_files: 0,
            worktree_diff_stat: None,
            worktree_patch_preview: None,
            worktree_status: isolated_wt.as_ref().map(|_| WorktreeReviewState::Active),
            bus_seq: None,
        };

        {
            let mut g = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let active = g
                .workers
                .iter()
                .filter(|w| w.snap.state.is_active())
                .count();
            if active >= MAX_CONCURRENT_CLI_WORKERS {
                drop(g);
                if let Some(ref wt) = isolated_wt {
                    let _ = remove_worktree(wt);
                }
                return Err(format!(
                    "Concurrency limit reached ({active}/{MAX_CONCURRENT_CLI_WORKERS} active \
                     CLI subagents). Wait or stop a running worker first."
                ));
            }
            evict_oldest_terminal(&mut g.workers);
            if g.workers.len() >= MAX_RETAINED_WORKERS {
                drop(g);
                if let Some(wt) = &isolated_wt {
                    let _ = remove_worktree(wt);
                }
                return Err(
                    "Review a pending change in Agent Home before starting another worker.".into(),
                );
            }
            g.workers.push_back(LiveWorkerEntry {
                snap: initial_snap.clone(),
                started_monotonic: Instant::now(),
                process: None,
                stop_requested: false,
                worktree_busy: false,
            });
        }

        if let Err(error) = history::start(data_dir, &initial_snap, reserved.is_some()) {
            self.inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .workers
                .retain(|w| w.snap.worker_id != worker_id);
            if let Some(wt) = &isolated_wt {
                let _ = remove_worktree(wt);
            }
            self.status_changed.notify_all();
            return Err(error);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                let mut g = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                g.workers.retain(|w| w.snap.worker_id != worker_id);
                drop(g);
                if let Some(ref wt) = isolated_wt {
                    let _ = remove_worktree(wt);
                }
                let mut failed = initial_snap;
                failed.state = CliWorkerState::Failed;
                failed.finished_at = Some(Utc::now());
                failed.worktree_status = None;
                let _ = history::save(data_dir, &failed);
                self.status_changed.notify_all();
                return Err(format!("Could not spawn '{}': {err}", spec.runtime));
            }
        };
        let deadline = Instant::now() + Duration::from_secs(spec.timeout_seconds);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let process = Arc::new(WorkerProcess(Mutex::new(Some(child))));
        let stop = {
            let mut g = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == worker_id) {
                entry.process = Some(process.clone());
                entry.stop_requested
            } else {
                true
            }
        };
        if stop {
            process.stop();
        }

        on_update(&format!("Started Gemini subagent ({}).", spec.model));

        let manager = Arc::clone(self);
        let notify = Arc::clone(&on_update);
        let completion_ctx = WorkerCompletionContext {
            deadline,
            stdout,
            stderr,
            process: process.clone(),
            data_dir: data_dir.to_path_buf(),
            project_root: spec.project_root,
            canonical_root: spec.canonical_root,
            auto_post_to_bus: spec.auto_post_to_bus,
            notify_caller_peer: spec.notify_caller_peer,
            worktree: isolated_wt,
        };
        std::thread::Builder::new()
            .name(format!("cloak-peer-worker-{}", &worker_id.to_string()[..8]))
            .spawn(move || {
                drive_worker_process(
                    manager,
                    worker_id,
                    ephemeral_settings,
                    completion_ctx,
                    notify,
                );
            })
            .map_err(|e| {
                let stopped = process.stop();
                let mut failed = initial_snap.clone();
                failed.state = if stopped {
                    CliWorkerState::Failed
                } else {
                    CliWorkerState::Interrupted
                };
                failed.finished_at = Some(Utc::now());
                failed.worktree_status = failed
                    .isolated_worktree
                    .then_some(WorktreeReviewState::ReadyForReview);
                let _ = history::save(data_dir, &failed);
                if let Some(entry) = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .workers
                    .iter_mut()
                    .find(|w| w.snap.worker_id == worker_id)
                {
                    entry.process = None;
                    entry.snap = failed;
                }
                self.status_changed.notify_all();
                format!("Failed starting worker monitor thread: {e}")
            })?;

        Ok(initial_snap)
    }

    // Serialize only actions on this worker. No process or file I/O under the manager lock.
    fn with_review<T>(
        &self,
        id: Uuid,
        roots: &[PathBuf],
        action: impl FnOnce(&IsolatedWorktree, &mut CliWorkerSnapshot) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut snap = {
            let mut g = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = g
                .workers
                .iter_mut()
                .find(|w| w.snap.worker_id == id)
                .ok_or("Worker not found.")?;
            if !entry.snap.reviewable() || entry.worktree_busy {
                return Err("These changes are unavailable or already being reviewed.".into());
            }
            entry.worktree_busy = true;
            entry.snap.clone()
        };
        let original = snap.worktree_status;
        let result = IsolatedWorktree::reopen(
            &self.data_dir,
            roots,
            &snap.project_slug,
            id,
            snap.worktree_base_commit.as_deref().unwrap_or_default(),
        )
        .and_then(|wt| action(&wt, &mut snap));
        if snap.worktree_status != original && history::save(&self.data_dir, &snap).is_err() {
            snap.error_summary =
                Some("History could not be saved. Check the project before retrying.".into());
        }
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == id) {
            entry.snap = snap;
            entry.worktree_busy = false;
        }
        result
    }

    pub fn review_worker_worktree(
        &self,
        id: Uuid,
        roots: &[PathBuf],
    ) -> Result<(String, String, String), String> {
        self.with_review(id, roots, |wt, snap| {
            let (patch, digest) = wt.review()?;
            Ok((patch, digest, snap.title.clone()))
        })
    }

    pub fn apply_worker_worktree(
        &self,
        id: Uuid,
        roots: &[PathBuf],
        expected: &str,
    ) -> Result<usize, String> {
        self.with_review(id, roots, |wt, snap| {
            let changed = apply_worktree_patch(wt, expected)?;
            snap.worktree_status = Some(WorktreeReviewState::Applied);
            if snap.state == CliWorkerState::NeedsReview {
                snap.state = CliWorkerState::Completed;
            }
            snap.worktree_patch_preview = None;
            snap.worktree_diff_stat = None;
            if wt.review().is_ok_and(|(_, hash)| hash == expected) {
                if crate::worktree::remove_reviewed_worktree(wt).is_err() {
                    snap.error_summary =
                        Some("Changes applied. The isolated copy was kept.".into());
                }
            } else {
                snap.worktree_status = Some(WorktreeReviewState::ReadyForReview);
                snap.state = CliWorkerState::NeedsReview;
                snap.error_summary =
                    Some("Applied the reviewed changes. The isolated copy changed again.".into());
            }
            Ok(changed)
        })
    }

    pub fn discard_worker_worktree(
        &self,
        id: Uuid,
        roots: &[PathBuf],
    ) -> Result<CliWorkerSnapshot, String> {
        self.with_review(id, roots, |wt, snap| {
            crate::worktree::remove_reviewed_worktree(wt)?;
            snap.worktree_status = Some(WorktreeReviewState::Discarded);
            snap.state = CliWorkerState::Discarded;
            snap.worktree_changed_files = 0;
            snap.worktree_diff_stat = None;
            snap.worktree_patch_preview = None;
            Ok(snap.clone())
        })
    }

    pub fn stop_worker(&self, worker_id: Uuid, reason: &str) -> Result<CliWorkerSnapshot, String> {
        let (process, snap) = {
            let mut g = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == worker_id) else {
                return Err(format!("CLI worker '{worker_id}' not found."));
            };
            if !entry.snap.state.is_active() {
                return Ok(entry.snap.clone());
            }
            (entry.request_stop(reason), entry.snap.clone())
        };
        if let Some(process) = process {
            process.stop();
        }
        Ok(snap)
    }

    pub fn stop_project_workers(&self, project_slug: &str, reason: &str) -> usize {
        self.stop_matching(Some(project_slug), reason)
    }

    pub fn stop_all(&self, reason: &str) -> usize {
        self.stop_matching(None, reason)
    }

    fn stop_matching(&self, project: Option<&str>, reason: &str) -> usize {
        let processes: Vec<_> = {
            let mut g = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            g.workers
                .iter_mut()
                .filter(|entry| {
                    entry.snap.state.is_active()
                        && project.is_none_or(|s| entry.snap.project_slug == s)
                })
                .filter_map(|entry| entry.request_stop(reason))
                .collect()
        };
        for process in &processes {
            process.stop();
        }
        processes.len()
    }
}

impl Drop for PeerWorkerManager {
    fn drop(&mut self) {
        let _ = self.stop_all("Cloak shut down.");
    }
}

impl CliWorkerSnapshot {
    pub fn reviewable(&self) -> bool {
        !self.state.is_active()
            && matches!(
                self.worktree_status,
                Some(WorktreeReviewState::ReadyForReview | WorktreeReviewState::ApplyFailed)
            )
    }
}

fn evict_oldest_terminal(workers: &mut VecDeque<LiveWorkerEntry>) {
    while workers.len() >= MAX_RETAINED_WORKERS {
        let Some(pos) = workers
            .iter()
            .position(|w| !w.snap.state.is_active() && !w.snap.reviewable() && !w.worktree_busy)
        else {
            break;
        };
        workers.remove(pos);
    }
}

fn looks_like_quota_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("resource_exhausted")
        || lower.contains("429")
        || lower.contains("quota exceeded")
        || lower.contains("quota exhausted")
        || lower.contains("rate limit")
}

fn looks_like_timeout(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("timed out")
        || lower.contains("print-timeout")
        || lower.contains("deadline exceeded")
}

fn parse_usage_obj(val: &Value) -> Option<CliWorkerUsage> {
    let u = val.as_object()?;
    Some(CliWorkerUsage {
        input_tokens: u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0),
        output_tokens: u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0),
        thinking_tokens: u
            .get("thinking_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: u
            .get("cache_read_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: u.get("total_tokens").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn bounded_preview(text: &str) -> String {
    let cleaned = sanitize_inbound_preview(text);
    let mut chars = cleaned.chars();
    let head: String = chars.by_ref().take(MAX_RESPONSE_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}… [truncated]")
    } else {
        head
    }
}

struct WorkerCompletionContext {
    deadline: Instant,
    process: Arc<WorkerProcess>,
    stdout: Option<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
    data_dir: PathBuf,
    project_root: PathBuf,
    canonical_root: String,
    auto_post_to_bus: bool,
    notify_caller_peer: Option<String>,
    worktree: Option<IsolatedWorktree>,
}

fn drive_worker_process(
    manager: Arc<PeerWorkerManager>,
    worker_id: Uuid,
    _ephemeral_settings: Option<EphemeralSettingsFile>,
    mut ctx: WorkerCompletionContext,
    on_update: WorkerUpdate,
) {
    let stdout_pipe = ctx.stdout.take();
    let stderr_pipe = ctx.stderr.take();
    // Dropping both senders wakes the monitor without polling during inference.
    let (out_done, drained) = std::sync::mpsc::channel::<()>();
    let err_done = out_done.clone();
    let stderr_handle = std::thread::spawn(move || {
        let _done = err_done;
        let mut buf = Vec::new();
        if let Some(mut err) = stderr_pipe {
            let _ = err
                .by_ref()
                .take(MAX_WORKER_STDERR_BYTES as u64)
                .read_to_end(&mut buf);
            let _ = std::io::copy(&mut err, &mut std::io::sink());
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let stdout_handle = std::thread::spawn({
        let manager = Arc::clone(&manager);
        let on_update = Arc::clone(&on_update);
        move || {
            let _done = out_done;
            let mut result_status: Option<String> = None;
            let mut result_error: Option<String> = None;
            let mut streamed_text = String::new();
            let mut last_notify = Instant::now();

            if let Some(mut out) = stdout_pipe {
                // Bound a single unterminated line as well as the sum of all events.
                let stream = out.by_ref().take(MAX_WORKER_STDOUT_BYTES as u64 + 1);
                let mut remaining = MAX_WORKER_STDOUT_BYTES;
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let Some(left) = remaining.checked_sub(line.len()) else {
                        break;
                    };
                    remaining = left.saturating_sub(1);
                    let Ok(ev) = serde_json::from_str::<Value>(line.trim()) else {
                        continue;
                    };
                    apply_stream_event(
                        &manager,
                        worker_id,
                        &ev,
                        &mut streamed_text,
                        &mut result_status,
                        &mut result_error,
                    );
                    if last_notify.elapsed() >= Duration::from_secs(1) {
                        last_notify = Instant::now();
                        on_update("Updated Gemini subagent progress.");
                    }
                }
                let _ = std::io::copy(&mut out, &mut std::io::sink());
            }
            (streamed_text, result_status, result_error)
        }
    });
    let (exit_code, expired, reaped) = ctx.process.wait(ctx.deadline, drained);
    let (streamed_text, result_status, result_error) = if reaped {
        stdout_handle.join().unwrap_or_default()
    } else {
        Default::default()
    };
    let stderr = if reaped {
        stderr_handle.join().unwrap_or_default()
    } else {
        String::new()
    };

    let wt_outcome =
        ctx.worktree
            .as_ref()
            .filter(|_| reaped)
            .map(|wt| match collect_worktree_diff(wt) {
                Ok(diff) if diff.changed_files == 0 && remove_worktree(wt).is_ok() => {
                    (WorktreeReviewState::Clean, 0, None)
                }
                Ok(diff) => (
                    WorktreeReviewState::ReadyForReview,
                    diff.changed_files,
                    Some(diff.diff_stat),
                ),
                Err(err) => (
                    WorktreeReviewState::ApplyFailed,
                    0,
                    Some(clean_short_text(&err, 220, "Diff unavailable.")),
                ),
            });

    let finalized_snap = {
        let mut g = manager
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == worker_id) {
            entry.process = None;
            entry.snap.finished_at = Some(Utc::now());
            entry.snap.elapsed_secs = entry.started_monotonic.elapsed().as_secs();
            entry.snap.exit_code = exit_code;
            entry.snap.active_step = None;

            if entry.snap.response_preview.is_none() && !streamed_text.trim().is_empty() {
                entry.snap.response_preview = Some(bounded_preview(&streamed_text));
            }

            if let Some((wt_state, changed, stat)) = wt_outcome {
                entry.snap.worktree_status = Some(wt_state);
                entry.snap.worktree_changed_files = changed;
                entry.snap.worktree_diff_stat = stat;
            }

            let combined_err = format!(
                "{} {}",
                result_error.as_deref().unwrap_or(""),
                stderr.trim()
            );
            let final_state = if !reaped {
                entry.snap.error_summary = Some("Worker exit could not be confirmed.".into());
                CliWorkerState::Interrupted
            } else if entry.stop_requested {
                CliWorkerState::Stopped
            } else if expired {
                entry.snap.error_summary = Some(
                    "Time limit reached. Check any pending changes before trying again.".into(),
                );
                CliWorkerState::TimedOut
            } else if looks_like_quota_error(&combined_err) {
                CliWorkerState::QuotaExhausted
            } else if looks_like_timeout(&combined_err) {
                CliWorkerState::TimedOut
            } else if result_status.as_deref().is_some_and(|s| {
                ["blocked", "refused", "denied"]
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(s))
            }) {
                CliWorkerState::Refused
            } else if exit_code != Some(0)
                || result_error
                    .as_deref()
                    .is_some_and(|e| !e.trim().is_empty())
                || result_status
                    .as_deref()
                    .is_some_and(|s| !s.eq_ignore_ascii_case("success"))
            {
                CliWorkerState::Failed
            } else if matches!(
                entry.snap.worktree_status,
                Some(WorktreeReviewState::ReadyForReview)
            ) {
                CliWorkerState::NeedsReview
            } else if matches!(
                entry.snap.worktree_status,
                Some(WorktreeReviewState::ApplyFailed)
            ) {
                CliWorkerState::Failed
            } else if entry
                .snap
                .response_preview
                .as_ref()
                .is_none_or(|r| r.trim().is_empty())
            {
                CliWorkerState::Empty
            } else {
                CliWorkerState::Completed
            };

            entry.snap.state = final_state;
            if !matches!(
                final_state,
                CliWorkerState::Completed | CliWorkerState::NeedsReview
            ) && entry.snap.error_summary.is_none()
                && !combined_err.trim().is_empty()
            {
                entry.snap.error_summary = Some(clean_short_text(
                    &sanitize_inbound_preview(&combined_err),
                    240,
                    "Worker exited with an error.",
                ));
            }
            entry.worktree_busy = true;
            Some(entry.snap.clone())
        } else {
            None
        }
    };

    if let Some(mut snap) = finalized_snap {
        let short = snap.worker_id.simple().to_string();
        let short_id = &short[..8];
        let mut summary_parts = vec![format!(
            "[{} {} · {} · {}s]",
            snap.runtime,
            snap.model,
            snap.state.label(),
            snap.elapsed_secs
        )];
        if snap.worktree_changed_files > 0 {
            summary_parts.push(format!(
                "Isolated worktree diff ready ({} file(s) changed; review in Cloak Agent Home).",
                snap.worktree_changed_files
            ));
        }
        if let Some(ref preview) = snap.response_preview {
            summary_parts.push(sanitize_inbound_preview(preview));
        } else if let Some(ref err) = snap.error_summary {
            summary_parts.push(sanitize_inbound_preview(err));
        }
        let bus_body = summary_parts.join("\n");

        if ctx.auto_post_to_bus {
            let store = ChannelStore::open(&ctx.data_dir);
            let rec = PeerMessageRecord {
                sender_id: None,
                proposal_id: None,
                seq: 0,
                created_at: Utc::now(),
                project_root: ctx.canonical_root,
                project_slug: snap.project_slug.clone(),
                from_peer: format!("cli:{}:{short_id}", snap.runtime),
                to_peer: snap.caller_label.clone(),
                body_masked: bus_body.clone(),
                masked_count: snap.masked_count,
                delivery_status: DeliveryStatus::Stored,
                delivery_detail: Some(
                    "Auto-posted redacted CLI subagent summary to local Peer Bus.".into(),
                ),
                ocs_channel: None,
                ocs_seq: None,
                reply_to: None,
                notify_when_idle: false,
            };
            if let Ok(saved) = store.append_message(rec) {
                snap.bus_seq = Some(saved.seq);
            }
        }
        if history::save(&ctx.data_dir, &snap).is_err() {
            snap.error_summary =
                Some("Couldn’t save worker history. Review before quitting.".into());
        }
        {
            let mut g = manager
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == worker_id) {
                entry.worktree_busy = false;
                entry.snap = snap.clone();
            }
        }
        manager.status_changed.notify_all();

        if let Some(ref peer_target) = ctx.notify_caller_peer
            && locate_ocs_binary().is_some()
        {
            let ping = clean_short_text(&bus_body, 600, "CLI subagent finished.");
            let _ = deliver_via_ocs(&ctx.project_root, peer_target, &ping, false);
        }

        on_update(&format!(
            "Gemini subagent ({}) {}.",
            snap.model,
            snap.state.label().to_ascii_lowercase()
        ));
    } else {
        manager.status_changed.notify_all();
    }
}

fn apply_stream_event(
    manager: &PeerWorkerManager,
    worker_id: Uuid,
    ev: &Value,
    streamed_text: &mut String,
    result_status: &mut Option<String>,
    result_error: &mut Option<String>,
) {
    let kind = ev.get("event").and_then(Value::as_str).unwrap_or("");
    let mut g = manager
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(entry) = g.workers.iter_mut().find(|w| w.snap.worker_id == worker_id) else {
        return;
    };
    entry.snap.elapsed_secs = entry.started_monotonic.elapsed().as_secs();

    match kind {
        "init" => {
            if let Some(cid) = ev.get("conversation_id").and_then(Value::as_str) {
                entry.snap.conversation_id = Some(cid.to_owned());
            }
            if let Some(m) = ev
                .get("init")
                .and_then(|i| i.get("model"))
                .and_then(Value::as_str)
                .filter(|m| is_safe_model_id(m))
            {
                entry.snap.model = m.to_owned();
            }
            entry.snap.active_step = Some("Initialized".into());
        }
        "step_update" => {
            let Some(su) = ev.get("step_update") else {
                return;
            };
            if let Some(cid) = su.get("conversation_id").and_then(Value::as_str) {
                entry.snap.conversation_id = Some(cid.to_owned());
            }
            if let Some(idx) = su.get("step_index").and_then(Value::as_u64) {
                let step = idx.saturating_add(1).min(u64::from(u32::MAX)) as u32;
                if step > entry.snap.step_count {
                    entry.snap.step_count = step;
                }
            }
            let step_type = su.get("step_type").and_then(Value::as_str).unwrap_or("");
            let tool_name = su.get("tool_name").and_then(Value::as_str);
            entry.snap.active_step = Some(match (step_type, tool_name) {
                ("tool", Some(t)) => format!("Tool: {}", clean_short_text(t, 32, "tool")),
                ("agent_response", _) => "Responding".into(),
                ("user_input", _) => "Prompting".into(),
                (other, _) if !other.is_empty() => clean_short_text(other, 32, "Working"),
                _ => "Working".into(),
            });
            if step_type == "agent_response"
                && let Some(delta) = su.get("text_delta").and_then(Value::as_str)
                && streamed_text.len() < MAX_RESPONSE_PREVIEW_CHARS * 2
            {
                streamed_text.push_str(delta);
            }
            if let Some(u) = su.get("usage").and_then(parse_usage_obj) {
                entry.snap.usage.input_tokens =
                    entry.snap.usage.input_tokens.saturating_add(u.input_tokens);
                entry.snap.usage.output_tokens = entry
                    .snap
                    .usage
                    .output_tokens
                    .saturating_add(u.output_tokens);
                entry.snap.usage.thinking_tokens = entry
                    .snap
                    .usage
                    .thinking_tokens
                    .saturating_add(u.thinking_tokens);
                entry.snap.usage.cache_read_tokens = entry
                    .snap
                    .usage
                    .cache_read_tokens
                    .saturating_add(u.cache_read_tokens);
                entry.snap.usage.total_tokens =
                    entry.snap.usage.total_tokens.saturating_add(u.total_tokens);
            }
        }
        "result" => {
            let Some(res) = ev.get("result") else {
                return;
            };
            if let Some(cid) = res.get("conversation_id").and_then(Value::as_str) {
                entry.snap.conversation_id = Some(cid.to_owned());
            }
            if res.get("refusal").is_some_and(|v| {
                v.as_bool() == Some(true) || v.as_str().is_some_and(|s| !s.trim().is_empty())
            }) {
                *result_status = Some("refused".into());
            } else if let Some(st) = res.get("status").and_then(Value::as_str) {
                *result_status = Some(st.to_owned());
            }
            if let Some(err) = res
                .get("error")
                .filter(|e| !e.is_null() && e.as_str() != Some("") && e.as_bool() != Some(false))
            {
                *result_error = Some(
                    err.as_str()
                        .unwrap_or("Worker reported an error.")
                        .to_owned(),
                );
            }
            if let Some(resp) = res.get("response").and_then(Value::as_str) {
                entry.snap.response_preview = Some(bounded_preview(resp));
            }
            // Authoritative aggregate usage from `result` replaces incremental sums.
            if let Some(u) = res.get("usage").and_then(parse_usage_obj) {
                entry.snap.usage = u;
            }
        }
        "error" => {
            let msg = ev
                .get("error")
                .and_then(|e| {
                    e.as_str()
                        .or_else(|| e.get("message").and_then(Value::as_str))
                })
                .unwrap_or("Worker reported an error.");
            *result_error = Some(msg.to_owned());
        }
        _ => {}
    }
}
