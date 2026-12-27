//! Native Rust adapter, posture boundary, and durable owner-approval journal for
//! `@coinbase/coinbase-cli` ("Coinbase for Agents" Device Login & x402 / Spot trading).
//!
//! Security boundaries:
//! - Never invokes a shell (`sh -c`).
//! - Never reads, copies, proxies, or stores Coinbase OAuth tokens or CDP API keys;
//!   Device Login keeps credentials in the OS Keychain managed by `coinbase`.
//! - Respects `coinbase env <env> --login`'s interactive-TTY check (never spoofs a PTY).
//! - Live network queries and writes require Normal Web (`PrivateCloud`) + online.
//! - Every mutating action (`SpotOrder`, `X402Pay`) stages a `PolicyEpoch`-pinned
//!   proposal in owner-only `data_dir/coinbase/journal.json` (`0600`, symlink-rejected)
//!   and requires OS owner presence before execution.
//! - Ambiguous/timed-out executions transition to `OutcomeUnknown` and are never
//!   automatically retried.

pub mod mcp;
pub mod prediction;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_home::PolicyEpochStore;
use crate::app_platform::{PendingProposalItem, PendingProposalStatus, compute_posture_hash};
use crate::diagnostics::redact_diagnostic_text;
use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use crate::trust_bundle::sha256_hex;

pub use mcp::{
    COINBASE_MCP_PROPOSE_TOOLS, COINBASE_MCP_READ_TOOLS, coinbase_mcp_tool_definitions,
    dispatch_coinbase_mcp_tool,
};

pub const COINBASE_CLI_PACKAGE: &str = "@coinbase/coinbase-cli";
pub const COINBASE_INSTALL_CMD: &str = "npm install -g @coinbase/coinbase-cli";
pub const COINBASE_DEFAULT_ENV: &str = "live";
pub const COINBASE_DOCS_URL: &str = "https://docs.cdp.coinbase.com";
pub const COINBASE_CONNECTIONS_URL: &str = "https://www.coinbase.com/settings/connections";

const COINBASE_DIR: &str = "coinbase";
const JOURNAL_FILE: &str = "journal.json";
const MAX_JOURNAL_BYTES: u64 = 1024 * 1024;
const MAX_PROPOSALS_RETAINED: usize = 100;
const MAX_CLI_OUTPUT_BYTES: usize = 512 * 1024;
const LOCAL_CLI_TIMEOUT: Duration = Duration::from_secs(6);
const NETWORK_CLI_TIMEOUT: Duration = Duration::from_secs(18);
const MAX_PREVIEW_CHARS: usize = 2_400;

static JOURNAL_WRITES: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoinbasePosture {
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
}

impl CoinbasePosture {
    pub fn network_allowed(self) -> bool {
        !self.offline_session_enforced && self.profile == SecurityProfile::PrivateCloud
    }

    pub fn block_reason(self) -> Option<&'static str> {
        if self.offline_session_enforced {
            Some("Turn off Offline Session to connect to Coinbase.")
        } else if self.profile != SecurityProfile::PrivateCloud {
            Some("Switch to Normal Web (cloud) to connect to Coinbase.")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoinbaseAuthState {
    NotInstalled,
    NotSignedIn,
    DeviceLoginActive {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        granted_scope: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    DeviceLoginInterrupted {
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery: Option<String>,
    },
    CdpKeyActive {
        key_id_masked: String,
    },
    Error {
        message: String,
    },
}

impl CoinbaseAuthState {
    pub fn is_authenticated(&self) -> bool {
        matches!(
            self,
            Self::DeviceLoginActive { .. } | Self::CdpKeyActive { .. }
        )
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Self::NotInstalled => "Not installed",
            Self::NotSignedIn => "Not signed in",
            Self::DeviceLoginActive { .. } => "Signed in (Device Login)",
            Self::DeviceLoginInterrupted { .. } => "Session needs sign-in",
            Self::CdpKeyActive { .. } => "Signed in (API key)",
            Self::Error { .. } => "Status error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseBalanceRow {
    pub currency: String,
    pub name: String,
    pub available: String,
    pub hold: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseSpendLimitRow {
    pub flow: String,
    pub owner_kind: String,
    pub window_kind: String,
    pub max_value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_value: Option<String>,
    pub currency: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseAgentControls {
    #[serde(default)]
    pub pause_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_message: Option<String>,
    #[serde(default)]
    pub limits: Vec<CoinbaseSpendLimitRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseOrderPreview {
    pub product_id: String,
    pub side: String,
    pub order_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_total: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commission_total: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_average_filled_price: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slippage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoinbaseActionKind {
    SpotOrder {
        product_id: String,
        side: String,
        order_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote_size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit_price: Option<String>,
    },
    X402Pay {
        resource_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount_usdc: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        portfolio_id: Option<String>,
        idempotency_key: String,
    },
}

impl CoinbaseActionKind {
    pub fn title(&self) -> String {
        match self {
            Self::SpotOrder {
                product_id,
                side,
                order_type,
                quote_size,
                base_size,
                ..
            } => {
                let sz = quote_size
                    .as_deref()
                    .map(|q| format!("{q} quote"))
                    .or_else(|| base_size.as_deref().map(|b| format!("{b} base")))
                    .unwrap_or_else(|| "order".into());
                format!("Coinbase {side} {product_id} ({order_type}, {sz})")
            }
            Self::X402Pay {
                resource_url,
                amount_usdc,
                ..
            } => {
                let amt = amount_usdc
                    .as_deref()
                    .map(|a| format!(" ({a} USDC)"))
                    .unwrap_or_default();
                let host = resource_url
                    .trim_start_matches("https://")
                    .split('/')
                    .next()
                    .unwrap_or("resource");
                format!("Coinbase x402 pay · {host}{amt}")
            }
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::SpotOrder {
                product_id,
                side,
                order_type,
                quote_size,
                base_size,
                limit_price,
            } => {
                let mut parts = vec![format!("{side} {product_id} ({order_type})")];
                if let Some(q) = quote_size {
                    parts.push(format!("quote_size={q}"));
                }
                if let Some(b) = base_size {
                    parts.push(format!("base_size={b}"));
                }
                if let Some(p) = limit_price {
                    parts.push(format!("limit_price={p}"));
                }
                parts.join(" · ")
            }
            Self::X402Pay {
                resource_url,
                amount_usdc,
                idempotency_key,
                ..
            } => {
                let mut parts = vec![format!("x402 pay {resource_url}")];
                if let Some(a) = amount_usdc {
                    parts.push(format!("amount={a} USDC"));
                }
                parts.push(format!(
                    "key={}",
                    &idempotency_key[..8.min(idempotency_key.len())]
                ));
                parts.join(" · ")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoinbaseProposalStatus {
    PendingOwnerApproval,
    Executing,
    Executed,
    OutcomeUnknown,
    Failed,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseProposal {
    pub proposal_id: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub env_name: String,
    pub action: CoinbaseActionKind,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_summary: Option<String>,
    pub proposed_by: String,
    pub payload_sha256: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub status: CoinbaseProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseJournal {
    #[serde(default = "default_env_name")]
    pub active_env: String,
    #[serde(default)]
    pub proposals: Vec<CoinbaseProposal>,
}

fn default_env_name() -> String {
    COINBASE_DEFAULT_ENV.to_owned()
}

impl Default for CoinbaseJournal {
    fn default() -> Self {
        Self {
            active_env: default_env_name(),
            proposals: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoinbaseWorkspaceSnapshot {
    pub cli_installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    pub env_name: String,
    pub login_command: String,
    pub auth_state: CoinbaseAuthState,
    pub network_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture_block_reason: Option<String>,
    pub live_fetched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portfolio_id: Option<String>,
    #[serde(default)]
    pub balances: Vec<CoinbaseBalanceRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_controls: Option<CoinbaseAgentControls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_error: Option<String>,
    #[serde(default)]
    pub proposals: Vec<CoinbaseProposal>,
    pub policy_epoch: u64,
    pub checked_at: DateTime<Utc>,
}

/// Validates a Coinbase CLI environment name (`live` or `live-<suffix>`).
pub fn validate_env_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed == "live" {
        return Ok("live".into());
    }
    if let Some(suffix) = trimmed.strip_prefix("live-")
        && !suffix.is_empty()
        && suffix.len() <= 32
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Ok(trimmed.to_owned());
    }
    Err(
        "Environment name must be 'live' or 'live-<label>' (letters, digits, '.', '_', '-')."
            .into(),
    )
}

pub fn device_login_command(env_name: &str) -> String {
    format!("coinbase env {env_name} --login")
}

/// Locates an installed `coinbase` CLI binary without invoking a shell.
pub fn locate_coinbase_binary() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = crate::user_home_dir() {
        candidates.push(home.join(".local/bin/coinbase"));
        #[cfg(windows)]
        {
            candidates.push(home.join(".local/bin/coinbase.cmd"));
            candidates.push(home.join(".local/bin/coinbase.exe"));
        }
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/coinbase"));
    candidates.push(PathBuf::from("/usr/local/bin/coinbase"));
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join("coinbase"));
            #[cfg(windows)]
            {
                candidates.push(dir.join("coinbase.cmd"));
                candidates.push(dir.join("coinbase.exe"));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_CLI_OUTPUT_BYTES {
            break;
        }
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(MAX_CLI_OUTPUT_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
    buf
}

fn clean_preview(raw: &str, max_chars: usize) -> String {
    let redacted = redact_diagnostic_text(raw);
    let mut chars = redacted.trim().chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}… [truncated]")
    } else {
        head
    }
}

fn run_coinbase_bounded(
    bin: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(i32, String, String), (bool, String)> {
    run_child(Command::new(bin), args, timeout)
}

// Finder omits npm's node directories from PATH. Only adjust the read-only
// child process. Never change the environment of the app or a wallet action.
fn run_coinbase_read(
    bin: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(i32, String, String), (bool, String)> {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new(bin);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .chain(bin.parent().map(Path::to_owned))
            .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        if let Ok(path) = std::env::join_paths(dirs) {
            command.env("PATH", path);
        }
        run_child(command, args, timeout)
    }
    #[cfg(not(target_os = "macos"))]
    run_coinbase_bounded(bin, args, timeout)
}

fn run_child(
    mut command: Command,
    args: &[String],
    timeout: Duration,
) -> Result<(i32, String, String), (bool, String)> {
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| (false, format!("Could not launch coinbase CLI: {e}")))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_h = std::thread::spawn(move || stdout_pipe.map(read_bounded).unwrap_or_default());
    let err_h = std::thread::spawn(move || stderr_pipe.map(read_bounded).unwrap_or_default());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err((
                        true,
                        format!("coinbase CLI timed out after {}s.", timeout.as_secs()),
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                return Err((true, format!("Failed waiting for coinbase CLI: {e}")));
            }
        }
    };

    let stdout = String::from_utf8_lossy(&out_h.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default()).into_owned();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

fn parse_cli_version(bin: &Path) -> Option<String> {
    let (code, stdout, _) =
        run_coinbase_read(bin, &["--version".into()], LOCAL_CLI_TIMEOUT).ok()?;
    if code != 0 {
        return None;
    }
    let line = stdout.lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(clean_preview(line, 48))
    }
}

fn parse_env_status_output(code: i32, stdout: &str, stderr: &str) -> CoinbaseAuthState {
    let trimmed = stdout.trim();
    if trimmed.starts_with('{')
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.get("auth").and_then(Value::as_str) == Some("oauth")
    {
        let state = v
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        if state == "active" {
            let expires_at = v.get("expires_at").and_then(|raw| {
                raw.as_str().map(|s| clean_preview(s, 48)).or_else(|| {
                    raw.as_i64()
                        .and_then(DateTime::<Utc>::from_timestamp_millis)
                        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
                })
            });
            return CoinbaseAuthState::DeviceLoginActive {
                expires_at,
                granted_scope: v
                    .get("granted_scope")
                    .and_then(Value::as_str)
                    .map(|s| clean_preview(s, 180)),
                account: v
                    .get("account")
                    .and_then(Value::as_str)
                    .map(|s| clean_preview(s, 64)),
            };
        }
        if state == "logged_out" {
            return CoinbaseAuthState::NotSignedIn;
        }
        return CoinbaseAuthState::DeviceLoginInterrupted {
            state,
            recovery: v
                .get("recovery")
                .and_then(Value::as_str)
                .map(|s| clean_preview(s, 180)),
        };
    }

    if code == 0 && trimmed.contains("auth: cdp_key") {
        let key_id = trimmed
            .lines()
            .find_map(|l| l.strip_prefix("key_id:").map(str::trim))
            .unwrap_or("configured");
        return CoinbaseAuthState::CdpKeyActive {
            key_id_masked: clean_preview(key_id, 48),
        };
    }

    let combined = format!("{stdout}\n{stderr}");
    if combined.contains("has no stored credentials") || combined.contains("not configured") {
        return CoinbaseAuthState::NotSignedIn;
    }
    CoinbaseAuthState::Error {
        message: clean_preview(
            if stderr.trim().is_empty() {
                stdout
            } else {
                stderr
            },
            180,
        ),
    }
}

fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join(COINBASE_DIR).join(JOURNAL_FILE)
}

/// Strictly side-effect-free journal read (`data_dir/coinbase/journal.json`).
pub fn load_coinbase_journal_read_only(data_dir: &Path) -> Result<CoinbaseJournal, String> {
    let p = journal_path(data_dir);
    reject_symlink_path(&p).map_err(|e| format!("Blocked symlink coinbase journal: {e}"))?;
    let Some(bytes) =
        read_bounded_regular_file_if_present(&p, MAX_JOURNAL_BYTES, "coinbase journal")
            .map_err(|e| format!("Failed reading coinbase journal: {e}"))?
    else {
        return Ok(CoinbaseJournal::default());
    };
    serde_json::from_slice(&bytes).map_err(|e| format!("Corrupt coinbase journal: {e}"))
}

fn write_journal(data_dir: &Path, journal: &CoinbaseJournal) -> Result<(), String> {
    let dir = data_dir.join(COINBASE_DIR);
    reject_symlink_path(&dir).map_err(|e| format!("Blocked symlink coinbase dir: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Failed creating coinbase dir: {e}"))?;
    let p = journal_path(data_dir);
    reject_symlink_path(&p).map_err(|e| format!("Blocked symlink coinbase journal: {e}"))?;
    let bytes = serde_json::to_vec_pretty(journal)
        .map_err(|e| format!("Failed encoding coinbase journal: {e}"))?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err("Coinbase proposal storage limit reached.".into());
    }
    write_owner_only_atomically(&p, &bytes)
        .map_err(|e| format!("Failed saving coinbase journal: {e}"))
}

pub fn set_coinbase_active_env(data_dir: &Path, env_name: &str) -> Result<String, String> {
    let valid = validate_env_name(env_name)?;
    let _w = JOURNAL_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut j = load_coinbase_journal_read_only(data_dir)?;
    j.active_env = valid.clone();
    write_journal(data_dir, &j)?;
    Ok(valid)
}

pub fn proposal_payload_digest(env_name: &str, action: &CoinbaseActionKind) -> String {
    let raw = serde_json::to_string(&json!({
        "env": env_name,
        "action": action,
    }))
    .unwrap_or_default();
    sha256_hex(raw.as_bytes())
}

fn current_policy_epoch(data_dir: &Path, now: DateTime<Utc>) -> u64 {
    PolicyEpochStore::open(data_dir)
        .current(now)
        .ok()
        .flatten()
        .map_or(0, |s| s.policy_epoch)
}

fn extract_json(stdout: &str) -> Option<Value> {
    let t = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    let idx = t.find('{')?;
    serde_json::from_str::<Value>(&t[idx..]).ok()
}

/// Fixed, read-only catalogue. Never accept chat text, topic filters or CLI fields here.
pub fn open_prediction_events(data_dir: &Path, posture: CoinbasePosture) -> Result<Value, String> {
    prediction::connection(data_dir, posture)?.read(data_dir, posture, prediction::Read::Events)
}

fn parse_balances_json(val: &Value) -> (Option<String>, Vec<CoinbaseBalanceRow>) {
    let portfolio_id = val
        .get("portfolio_id")
        .and_then(Value::as_str)
        .map(|s| clean_preview(s, 64));
    let mut rows = Vec::new();
    if let Some(arr) = val.get("accounts").and_then(Value::as_array) {
        for acc in arr.iter().take(40) {
            let currency = acc
                .get("currency")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if currency.is_empty() {
                continue;
            }
            let avail = acc
                .pointer("/available_balance/value")
                .and_then(Value::as_str)
                .unwrap_or("0");
            let hold = acc
                .pointer("/hold/value")
                .and_then(Value::as_str)
                .unwrap_or("0");
            let staked = acc
                .get("staked")
                .and_then(|s| {
                    s.as_str()
                        .or_else(|| s.get("value").and_then(Value::as_str))
                })
                .filter(|s| !s.is_empty() && *s != "0")
                .map(|s| clean_preview(s, 32));
            let name = acc.get("name").and_then(Value::as_str).unwrap_or(currency);
            rows.push(CoinbaseBalanceRow {
                currency: clean_preview(currency, 16),
                name: clean_preview(name, 48),
                available: clean_preview(avail, 32),
                hold: clean_preview(hold, 32),
                staked,
            });
        }
    }
    (portfolio_id, rows)
}

fn parse_agent_controls_json(val: &Value) -> CoinbaseAgentControls {
    let pause_status = val
        .get("pause_status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let pause_message = val
        .get("pause_message")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| clean_preview(s, 180));
    let mut limits = Vec::new();
    if let Some(arr) = val.get("limits").and_then(Value::as_array) {
        for item in arr.iter().take(16) {
            let flow = item
                .get("flow")
                .and_then(Value::as_str)
                .unwrap_or("order")
                .to_owned();
            let owner_kind = item
                .get("owner_kind")
                .and_then(Value::as_str)
                .unwrap_or("user")
                .to_owned();
            let base_window = item
                .pointer("/window/kind")
                .and_then(Value::as_str)
                .unwrap_or("window");
            let window_kind = match item
                .pointer("/window/duration_seconds")
                .and_then(Value::as_u64)
            {
                Some(secs) if secs > 0 && secs.is_multiple_of(86_400) => {
                    format!("{base_window} ({}d)", secs / 86_400)
                }
                Some(secs) if secs > 0 && secs.is_multiple_of(3_600) => {
                    format!("{base_window} ({}h)", secs / 3_600)
                }
                Some(secs) if secs > 0 => format!("{base_window} ({secs}s)"),
                _ => base_window.to_owned(),
            };
            let max_value = item
                .pointer("/max/value")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_owned();
            let currency = item
                .pointer("/max/currency")
                .and_then(Value::as_str)
                .unwrap_or("USD")
                .to_owned();
            let used_value = item
                .pointer("/used/value")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let remaining_value = item
                .pointer("/remaining/value")
                .and_then(Value::as_str)
                .map(str::to_owned);
            limits.push(CoinbaseSpendLimitRow {
                flow: clean_preview(&flow, 32),
                owner_kind: clean_preview(&owner_kind, 24),
                window_kind: clean_preview(&window_kind, 24),
                max_value: clean_preview(&max_value, 32),
                used_value: used_value.map(|s| clean_preview(&s, 32)),
                remaining_value: remaining_value.map(|s| clean_preview(&s, 32)),
                currency: clean_preview(&currency, 12),
            });
        }
    }
    CoinbaseAgentControls {
        pause_status: clean_preview(&pause_status, 24),
        pause_message,
        limits,
    }
}

/// Strictly side-effect-free inspection of local Coinbase CLI status + saved proposals.
/// When `fetch_live` is true and posture is `PrivateCloud` + online and signed in, also
/// fetches live balances and `agent-controls` spend guardrails.
pub fn inspect_coinbase_workspace(
    data_dir: &Path,
    env_override: Option<&str>,
    posture: CoinbasePosture,
    fetch_live: bool,
    now: DateTime<Utc>,
) -> Result<CoinbaseWorkspaceSnapshot, String> {
    let journal = load_coinbase_journal_read_only(data_dir)?;
    let env_name = match env_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_env_name(raw)?,
        None => validate_env_name(&journal.active_env).unwrap_or_else(|_| default_env_name()),
    };
    let policy_epoch = current_policy_epoch(data_dir, now);
    let bin = locate_coinbase_binary();
    let (cli_installed, cli_version, auth_state) = match bin.as_deref() {
        None => (false, None, CoinbaseAuthState::NotInstalled),
        Some(path) => {
            let ver = parse_cli_version(path);
            let args = vec!["env".into(), env_name.clone(), "--status".into()];
            let st = match run_coinbase_read(path, &args, LOCAL_CLI_TIMEOUT) {
                Ok((code, stdout, stderr)) => parse_env_status_output(code, &stdout, &stderr),
                Err((_, msg)) => CoinbaseAuthState::Error { message: msg },
            };
            (true, ver, st)
        }
    };

    let mut snap = CoinbaseWorkspaceSnapshot {
        cli_installed,
        cli_version,
        env_name: env_name.clone(),
        login_command: device_login_command(&env_name),
        auth_state,
        network_allowed: posture.network_allowed(),
        posture_block_reason: posture.block_reason().map(str::to_owned),
        live_fetched: false,
        portfolio_id: None,
        balances: Vec::new(),
        agent_controls: None,
        live_error: None,
        proposals: journal.proposals,
        policy_epoch,
        checked_at: now,
    };

    if fetch_live
        && posture.network_allowed()
        && snap.auth_state.is_authenticated()
        && let Some(path) = bin.as_deref()
    {
        let mut errs = Vec::new();
        let bal_args = vec!["balance".into(), "-e".into(), env_name.clone()];
        match run_coinbase_bounded(path, &bal_args, NETWORK_CLI_TIMEOUT) {
            Ok((0, stdout, _)) => {
                if let Some(val) = extract_json(&stdout) {
                    let (pid, rows) = parse_balances_json(&val);
                    snap.portfolio_id = pid;
                    snap.balances = rows;
                    snap.live_fetched = true;
                } else {
                    errs.push("Could not parse balance JSON from coinbase CLI.".to_owned());
                }
            }
            Ok((code, stdout, stderr)) => {
                let d = if stderr.trim().is_empty() {
                    stdout
                } else {
                    stderr
                };
                errs.push(format!(
                    "Balance check exited {code}: {}",
                    clean_preview(&d, 160)
                ));
            }
            Err((_, msg)) => errs.push(msg),
        }

        let ctrl_args = vec!["agent-controls".into(), "-e".into(), env_name];
        if let Ok((0, stdout, _)) = run_coinbase_bounded(path, &ctrl_args, NETWORK_CLI_TIMEOUT)
            && let Some(val) = extract_json(&stdout)
        {
            snap.agent_controls = Some(parse_agent_controls_json(&val));
        }

        if !errs.is_empty() {
            snap.live_error = Some(errs.join(" · "));
        }
    }

    Ok(snap)
}

fn validate_product_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_uppercase();
    if s.len() >= 3
        && s.len() <= 24
        && s.contains('-')
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(s)
    } else {
        Err("productId must be a valid pair like BTC-USDC or ETH-USD.".into())
    }
}

fn validate_positive_decimal(label: &str, raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 32
        || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || s.matches('.').count() > 1
    {
        return Err(format!("{label} must be a positive decimal number."));
    }
    let Ok(v) = s.parse::<f64>() else {
        return Err(format!("{label} is not a valid number."));
    };
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("{label} must be greater than zero."));
    }
    Ok(s.to_owned())
}

pub fn validate_spot_order(
    product_id: &str,
    side: &str,
    order_type: &str,
    quote_size: Option<&str>,
    base_size: Option<&str>,
    limit_price: Option<&str>,
) -> Result<CoinbaseActionKind, String> {
    let pid = validate_product_id(product_id)?;
    let side_up = side.trim().to_ascii_uppercase();
    if !matches!(side_up.as_str(), "BUY" | "SELL") {
        return Err("side must be BUY or SELL.".into());
    }
    let ot = order_type.trim().to_ascii_lowercase();
    if !matches!(ot.as_str(), "market" | "limit") {
        return Err("orderType must be 'market' or 'limit'.".into());
    }
    let q = quote_size
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_positive_decimal("quoteSize", s))
        .transpose()?;
    let b = base_size
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_positive_decimal("baseSize", s))
        .transpose()?;
    if q.is_none() && b.is_none() {
        return Err("Provide quoteSize or baseSize for a spot order.".into());
    }
    let lp = limit_price
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_positive_decimal("limitPrice", s))
        .transpose()?;
    if ot == "limit" && lp.is_none() {
        return Err("limitPrice is required for limit orders.".into());
    }
    Ok(CoinbaseActionKind::SpotOrder {
        product_id: pid,
        side: side_up,
        order_type: ot,
        quote_size: q,
        base_size: b,
        limit_price: lp,
    })
}

pub fn validate_x402_pay(
    resource_url: &str,
    amount_usdc: Option<&str>,
    portfolio_id: Option<&str>,
) -> Result<CoinbaseActionKind, String> {
    let url = resource_url.trim();
    if !url.starts_with("https://")
        || url.len() > 512
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("resourceUrl must be a valid https:// URL.".into());
    }
    let amt = amount_usdc
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_positive_decimal("amountUsdc", s))
        .transpose()?;
    let pid = match portfolio_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            Uuid::parse_str(raw).map_err(|_| "portfolioId must be a valid UUID.".to_owned())?;
            Some(raw.to_owned())
        }
        None => None,
    };
    Ok(CoinbaseActionKind::X402Pay {
        resource_url: url.to_owned(),
        amount_usdc: amt,
        portfolio_id: pid,
        idempotency_key: Uuid::new_v4().to_string(),
    })
}

fn spot_order_cli_fields(action: &CoinbaseActionKind) -> Vec<String> {
    let mut fields = Vec::new();
    if let CoinbaseActionKind::SpotOrder {
        product_id,
        side,
        order_type,
        quote_size,
        base_size,
        limit_price,
    } = action
    {
        fields.push(format!("product_id={product_id}"));
        fields.push(format!("side={side}"));
        fields.push(format!("type={order_type}"));
        fields.push("product_type=SPOT".into());
        if let Some(q) = quote_size {
            fields.push(format!("quote_size={q}"));
        }
        if let Some(b) = base_size {
            fields.push(format!("base_size={b}"));
        }
        if let Some(p) = limit_price {
            fields.push(format!("limit_price={p}"));
            fields.push("time_in_force=GTC".into());
        }
    }
    fields
}

/// Non-executing order preview via `coinbase orders preview`.
pub fn preview_coinbase_order(
    env_name: &str,
    posture: CoinbasePosture,
    action: &CoinbaseActionKind,
) -> Result<CoinbaseOrderPreview, String> {
    if let Some(reason) = posture.block_reason() {
        return Err(reason.to_owned());
    }
    let valid_env = validate_env_name(env_name)?;
    let bin = locate_coinbase_binary()
        .ok_or_else(|| "Coinbase CLI is not installed on this device.".to_owned())?;
    let CoinbaseActionKind::SpotOrder {
        product_id,
        side,
        order_type,
        ..
    } = action
    else {
        return Err("Order preview applies to SpotOrder actions only.".into());
    };
    let mut args = vec!["orders".into(), "preview".into(), "-e".into(), valid_env];
    args.extend(spot_order_cli_fields(action));
    let (code, stdout, stderr) =
        run_coinbase_bounded(&bin, &args, NETWORK_CLI_TIMEOUT).map_err(|(_, m)| m)?;
    if code != 0 {
        let d = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        return Err(format!(
            "Coinbase order preview rejected (exit {code}): {}",
            clean_preview(&d, 220)
        ));
    }
    let val = extract_json(&stdout)
        .ok_or_else(|| "Could not parse order preview JSON from coinbase CLI.".to_owned())?;
    let get_str = |ptr: &str| {
        val.pointer(ptr)
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_f64().map(|n| n.to_string()))
            })
            .filter(|s| !s.trim().is_empty())
            .map(|s| clean_preview(&s, 80))
    };
    Ok(CoinbaseOrderPreview {
        product_id: product_id.clone(),
        side: side.clone(),
        order_type: order_type.clone(),
        order_total: get_str("/order_total"),
        commission_total: get_str("/commission_total"),
        est_average_filled_price: get_str("/est_average_filled_price"),
        slippage: get_str("/slippage"),
        spend_limit_status: get_str("/spend_limit/status"),
        spend_limit_message: get_str("/spend_limit/message"),
        warning: get_str("/warning"),
    })
}

/// Stages an owner-reviewed Coinbase action proposal (never executes silently).
#[allow(clippy::too_many_arguments)]
pub fn stage_coinbase_proposal(
    data_dir: &Path,
    env_override: Option<&str>,
    posture: CoinbasePosture,
    action: CoinbaseActionKind,
    rationale: &str,
    preview_summary: Option<String>,
    proposed_by: &str,
    ttl_seconds: u64,
    now: DateTime<Utc>,
) -> Result<CoinbaseProposal, String> {
    if let Some(reason) = posture.block_reason() {
        return Err(reason.to_owned());
    }
    let clean_rationale = rationale.trim();
    if clean_rationale.is_empty() || clean_rationale.chars().count() > 240 {
        return Err("rationale must be 1..=240 characters.".into());
    }
    if !PrivacyShield::detect_secrets(clean_rationale).is_empty() {
        return Err("Blocked Coinbase proposal rationale containing detected secrets.".into());
    }
    let _w = JOURNAL_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load_coinbase_journal_read_only(data_dir)?;
    let env_name = match env_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_env_name(raw)?,
        None => validate_env_name(&journal.active_env).unwrap_or_else(|_| default_env_name()),
    };
    let policy_epoch = current_policy_epoch(data_dir, now);
    let posture_hash = compute_posture_hash(
        posture.profile,
        posture.offline_session_enforced,
        policy_epoch,
    );
    let ttl = ttl_seconds.clamp(60, 3600) as i64;
    let digest = proposal_payload_digest(&env_name, &action);
    let prop = CoinbaseProposal {
        proposal_id: Uuid::new_v4().to_string(),
        created_at: now,
        expires_at: now + ChronoDuration::seconds(ttl),
        env_name,
        action,
        rationale: clean_preview(clean_rationale, 240),
        preview_summary: preview_summary.map(|s| clean_preview(&s, 280)),
        proposed_by: clean_preview(proposed_by, 48),
        payload_sha256: digest,
        policy_epoch,
        posture_hash,
        status: CoinbaseProposalStatus::PendingOwnerApproval,
        resolution_note: None,
        result_preview: None,
    };
    journal.proposals.push(prop.clone());
    if journal.proposals.len() > MAX_PROPOSALS_RETAINED {
        let pos = journal
            .proposals
            .iter()
            .position(|p| p.status != CoinbaseProposalStatus::PendingOwnerApproval)
            .ok_or("Review outstanding Coinbase proposals before adding more.")?;
        journal.proposals.remove(pos);
    }
    write_journal(data_dir, &journal)?;
    Ok(prop)
}

/// Durably claims and executes an owner-approved Coinbase proposal with full revalidation.
/// Transitions to `OutcomeUnknown` on ambiguous/timed-out execution (never auto-retries).
pub fn execute_coinbase_proposal(
    data_dir: &Path,
    posture: CoinbasePosture,
    proposal_id: &str,
    expected_sha256: &str,
    live_policy_epoch: u64,
    now: DateTime<Utc>,
) -> Result<CoinbaseProposal, String> {
    if let Some(reason) = posture.block_reason() {
        return Err(reason.to_owned());
    }
    if live_policy_epoch == 0 {
        return Err("A live PolicyEpoch is required before executing Coinbase actions.".into());
    }
    let bin = locate_coinbase_binary()
        .ok_or_else(|| "Coinbase CLI is not installed on this device.".to_owned())?;
    let live_hash = compute_posture_hash(
        posture.profile,
        posture.offline_session_enforced,
        live_policy_epoch,
    );

    // Phase 1: Durable claim before spawning subprocess (prevents double execution).
    let claimed = {
        let _w = JOURNAL_WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut journal = load_coinbase_journal_read_only(data_dir)?;
        let Some(p) = journal
            .proposals
            .iter_mut()
            .find(|p| p.proposal_id == proposal_id)
        else {
            return Err("Coinbase proposal not found.".into());
        };
        if p.status != CoinbaseProposalStatus::PendingOwnerApproval {
            return Err("This Coinbase proposal has already been processed.".into());
        }
        if p.expires_at <= now {
            return Err(
                "Coinbase proposal expired. Prepare a fresh preview before approving.".into(),
            );
        }
        if p.payload_sha256 != expected_sha256
            || proposal_payload_digest(&p.env_name, &p.action) != expected_sha256
        {
            return Err("Proposal payload changed. Review again before approving.".into());
        }
        if p.policy_epoch > 0 && p.policy_epoch != live_policy_epoch {
            return Err(
                "Security posture changed after rehearsal. Re-prepare before approving.".into(),
            );
        }
        if !p.posture_hash.is_empty() && p.posture_hash != live_hash {
            return Err("Security posture hash drifted. Re-prepare before approving.".into());
        }
        p.status = CoinbaseProposalStatus::Executing;
        let cloned = p.clone();
        write_journal(data_dir, &journal)?;
        cloned
    };

    // Phase 2: Execute outside journal lock.
    let args = match &claimed.action {
        CoinbaseActionKind::SpotOrder { .. } => {
            let mut a = vec![
                "orders".into(),
                "create".into(),
                "-e".into(),
                claimed.env_name.clone(),
            ];
            a.extend(spot_order_cli_fields(&claimed.action));
            a
        }
        CoinbaseActionKind::X402Pay {
            resource_url,
            amount_usdc,
            portfolio_id,
            idempotency_key,
        } => {
            let mut a = vec![
                "x402".into(),
                "pay".into(),
                "-e".into(),
                claimed.env_name.clone(),
                format!("url={resource_url}"),
                format!("idempotency_key={idempotency_key}"),
            ];
            if let Some(amt) = amount_usdc {
                a.push(format!("amount={amt}"));
            }
            if let Some(pid) = portfolio_id {
                a.push(format!("portfolio_id={pid}"));
            }
            a
        }
    };

    let exec_res = run_coinbase_bounded(&bin, &args, NETWORK_CLI_TIMEOUT);
    let (new_status, note, preview) = match exec_res {
        Ok((0, stdout, _)) => (
            CoinbaseProposalStatus::Executed,
            "Executed via Coinbase CLI.".to_owned(),
            Some(clean_preview(&stdout, MAX_PREVIEW_CHARS)),
        ),
        Ok((code, stdout, stderr)) => {
            let combined = if stderr.trim().is_empty() {
                stdout
            } else {
                stderr
            };
            let detail = clean_preview(&combined, 240);
            let lower = detail.to_ascii_lowercase();
            let ambiguous = lower.contains("timeout")
                || lower.contains("network")
                || lower.contains("502")
                || lower.contains("503")
                || lower.contains("504")
                || lower.contains("unknown");
            if ambiguous {
                (
                    CoinbaseProposalStatus::OutcomeUnknown,
                    format!(
                        "Outcome unknown (exit {code}). Check Coinbase balances before retrying: {detail}"
                    ),
                    None,
                )
            } else {
                (
                    CoinbaseProposalStatus::Failed,
                    format!("Coinbase CLI rejected (exit {code}): {detail}"),
                    None,
                )
            }
        }
        Err((ambiguous, msg)) => (
            if ambiguous {
                CoinbaseProposalStatus::OutcomeUnknown
            } else {
                CoinbaseProposalStatus::Failed
            },
            if ambiguous {
                format!("Outcome unknown — check Coinbase balances before retrying: {msg}")
            } else {
                msg
            },
            None,
        ),
    };

    // Phase 3: Persist terminal outcome durably.
    let _w = JOURNAL_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load_coinbase_journal_read_only(data_dir)?;
    if let Some(p) = journal
        .proposals
        .iter_mut()
        .find(|p| p.proposal_id == proposal_id)
    {
        p.status = new_status;
        p.resolution_note = Some(note.clone());
        p.result_preview = preview;
        let out = p.clone();
        write_journal(data_dir, &journal)?;
        if new_status == CoinbaseProposalStatus::Executed {
            Ok(out)
        } else {
            Err(note)
        }
    } else {
        Err("Coinbase proposal disappeared during execution.".into())
    }
}

pub fn dismiss_coinbase_proposal(
    data_dir: &Path,
    proposal_id: &str,
    reason: Option<&str>,
) -> Result<(), String> {
    let _w = JOURNAL_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut journal = load_coinbase_journal_read_only(data_dir)?;
    let Some(p) = journal
        .proposals
        .iter_mut()
        .find(|p| p.proposal_id == proposal_id)
    else {
        return Err("Coinbase proposal not found.".into());
    };
    if p.status != CoinbaseProposalStatus::PendingOwnerApproval {
        return Err("Coinbase proposal is no longer pending.".into());
    }
    p.status = CoinbaseProposalStatus::Denied;
    p.resolution_note = Some(reason.unwrap_or("Declined by owner.").to_owned());
    write_journal(data_dir, &journal)
}

/// Logs out of a Coinbase CLI Device Login session (`--logout` or `--forget-local`).
pub fn logout_coinbase_env(env_name: &str, forget_local: bool) -> Result<String, String> {
    let valid_env = validate_env_name(env_name)?;
    let bin = locate_coinbase_binary()
        .ok_or_else(|| "Coinbase CLI is not installed on this device.".to_owned())?;
    let flag = if forget_local {
        "--forget-local"
    } else {
        "--logout"
    };
    let args = vec!["env".into(), valid_env.clone(), flag.into()];
    let (code, stdout, stderr) =
        run_coinbase_bounded(&bin, &args, NETWORK_CLI_TIMEOUT).map_err(|(_, m)| m)?;
    let detail = clean_preview(
        if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        },
        200,
    );
    if code == 0 {
        if forget_local {
            Ok(format!(
                "Cleared local credentials for '{valid_env}'. Disconnect the grant in Coinbase Security settings if needed."
            ))
        } else {
            Ok(format!(
                "Signed out of Coinbase CLI environment '{valid_env}'."
            ))
        }
    } else {
        Err(format!("Coinbase sign-out returned exit {code}: {detail}"))
    }
}

/// Collects pending Coinbase proposals for Agent Home's unified cross-sphere Proposals Inbox.
pub fn collect_coinbase_pending_proposals(
    data_dir: &Path,
    private_cloud_blocked: bool,
    policy_epoch: u64,
    now: DateTime<Utc>,
) -> Vec<PendingProposalItem> {
    let Ok(journal) = load_coinbase_journal_read_only(data_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in journal
        .proposals
        .into_iter()
        .filter(|p| p.status == CoinbaseProposalStatus::PendingOwnerApproval)
    {
        let stale = if p.expires_at <= now {
            Some("Coinbase proposal expired — ask the agent to prepare a fresh preview.".into())
        } else if private_cloud_blocked {
            Some("Coinbase requires Normal Web (cloud) with Offline Session off.".into())
        } else if policy_epoch > 0 && p.policy_epoch > 0 && p.policy_epoch != policy_epoch {
            Some("Security posture changed after rehearsal — re-prepare before approving.".into())
        } else {
            None
        };
        let status = if stale.is_some() {
            PendingProposalStatus::Stale
        } else {
            PendingProposalStatus::Pending
        };
        let mut effect = p.action.summary();
        if let Some(ref prev) = p.preview_summary {
            effect = format!("{effect} · {prev}");
        }
        out.push(PendingProposalItem {
            id: p.proposal_id.clone(),
            domain_id: "coinbase".into(),
            domain_title: "Coinbase CLI".into(),
            sphere: "privateFunds".into(),
            tab_id: "coinbase".into(),
            target_id: Some(p.proposal_id),
            title: p.action.title(),
            exact_effect: effect,
            proposed_by: p.proposed_by,
            status,
            created_at: p.created_at.to_rfc3339(),
            cost_micro_usd: None,
            stale_reason: stale,
        });
    }
    out
}
