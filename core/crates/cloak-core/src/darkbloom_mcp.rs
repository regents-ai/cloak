//! Local-only MCP tools for Regents Cloak's Darkbloom integration (`cloak_darkbloom_*`).
//!
//! Talks strictly to Darkbloom's loopback control API (`127.0.0.1:<port>/control/v1/...`) after
//! validating owner-only (`0600`, owner UID, non-symlink, live PID)
//! `~/.darkbloom/desktop/connection.json`.
//! Clearnet-triggering endpoints (`/cloud`, `/network`, `/insights-*`, `autopilot_resume`,
//! `autopilot_models`) are strictly blocked unless Security Profile is `PrivateCloud` and
//! `offline_session_enforced` is `false`.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{
    DomainMcpCallContext, EgressTransport, evaluate_egress_policy, mcp_tool_def,
};
use crate::security_profile::SecurityProfile;

pub const DARKBLOOM_MCP_READ_TOOLS: &[&str] = &[
    "cloak_darkbloom_status",
    "cloak_darkbloom_models",
    "cloak_darkbloom_hardware",
    "cloak_darkbloom_earnings",
];

pub const DARKBLOOM_MCP_PROPOSE_TOOLS: &[&str] = &[
    "cloak_darkbloom_switch_model",
    "cloak_darkbloom_autopilot",
];

const MAX_CONNECTION_JSON_BYTES: u64 = 4096;
const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Matches Darkbloom's real `~/.darkbloom/desktop/connection.json` schema
/// (and `DarkbloomControl.discover()` in Swift):
/// `{"version": 1, "port": <u16>, "token": "<>=32 chars>", "pid": <u32>, "instance": "<opt>"}`.
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionFile {
    pub version: u32,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    #[serde(default)]
    pub instance: Option<String>,
}

pub fn darkbloom_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_darkbloom_status",
            concat!(
                "Read local Darkbloom serving status, active models, Autopilot state, ",
                "Cloak security posture, and a structured actionGraph of blockers, ",
                "available/blocked actions, and next steps (loopback-only; never exposes auth tokens)."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_darkbloom_models",
            "List Darkbloom models on this Mac with RAM fit, download state, and optional per-chip daily earnings (network earnings require All modes with Offline Session off).",
            json!({
                "onlyDownloaded": { "type": "boolean", "description": "When true, return only models downloaded on this Mac." },
                "includeNetworkEarnings": { "type": "boolean", "description": "Include per-chip 24h median earnings when network serving is allowed (default true)." }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_darkbloom_hardware",
            "Read live local Apple Silicon GPU, power, clock, DRAM bandwidth, CPU/ANE, thermal, and fan telemetry from Darkbloom's loopback API.",
            json!({
                "includeCooling": { "type": "boolean", "description": "Also query local fan RPM and temperature sensors (default true)." }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_darkbloom_earnings",
            "Read Darkbloom payout balance, settled earnings, multi-Mac fleet summary, 7d/30d insights, and optional local request history (requires All modes with Offline Session off).",
            json!({
                "window": { "type": "string", "enum": ["7d", "30d"], "description": "Insights aggregation window (default 7d)." },
                "includeHistory": { "type": "boolean", "description": "Also include recent local request metadata (default false)." }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_darkbloom_switch_model",
            "Hot-swap the active downloaded Darkbloom model over the local loopback control API without restarting the daemon.",
            json!({
                "model": { "type": "string", "description": "Exact Darkbloom model ID to serve (must be downloaded on this Mac)." },
                "dryRun": { "type": "boolean", "description": "Validate inputs and report planned action without mutating Darkbloom." }
            }),
            &["model"],
            true,
        ),
        mcp_tool_def(
            "cloak_darkbloom_autopilot",
            "Control Darkbloom Model Autopilot (pause, resume, disable, sync pool, pin, or unpin models). Network-triggering resume/sync actions require All modes with Offline Session off.",
            json!({
                "action": { "type": "string", "enum": ["pause", "resume", "disable", "sync", "pin", "unpin"], "description": "Autopilot action to perform." },
                "models": { "type": "array", "items": { "type": "string" }, "description": "Model IDs required for pin/unpin actions." }
            }),
            &["action"],
            true,
        ),
    ]
}

fn connection_file_path(home_dir: &Path) -> PathBuf {
    home_dir.join(".darkbloom").join("desktop").join("connection.json")
}

fn is_darkbloom_installed(home_dir: &Path) -> bool {
    let cli = home_dir.join(".darkbloom/bin/darkbloom");
    let app_bin = home_dir.join(".darkbloom/Darkbloom.app/Contents/MacOS/darkbloom");
    std::fs::metadata(&cli).is_ok_and(|m| m.is_file())
        || std::fs::metadata(&app_bin).is_ok_and(|m| m.is_file())
}

fn blocker(code: &str, title: &str, detail: &str) -> Value {
    json!({ "code": code, "title": title, "detail": detail })
}

fn blocked_act(action: &str, code: &str, reason: &str) -> Value {
    json!({ "action": action, "code": code, "reason": reason })
}

fn next_step(action: &str, ui_path: &str, detail: &str) -> Value {
    json!({ "action": action, "uiPath": ui_path, "detail": detail })
}

fn push_issue(
    blockers: &mut Vec<Value>,
    steps: &mut Vec<Value>,
    info: (&str, &str, &str),
    step: (&str, &str),
) {
    blockers.push(blocker(info.0, info.1, info.2));
    steps.push(next_step(step.0, step.1, info.2));
}

fn offline_status_payload(
    installed: bool,
    profile: SecurityProfile,
    offline: bool,
    egress: &crate::app_platform::EgressDecision,
) -> Value {
    json!({
        "domain": "darkbloom",
        "installed": installed,
        "daemonRunning": false,
        "securityProfile": profile.as_str(),
        "offlineSessionEnforced": offline,
        "networkServingAllowed": egress.allowed,
        "egress": egress,
        "daemon": Value::Null,
        "actionGraph": build_action_graph(installed, None, profile, offline, egress.allowed),
    })
}

fn build_action_graph(
    installed: bool,
    state: Option<&Value>,
    profile: SecurityProfile,
    offline: bool,
    net_ok: bool,
) -> Value {
    let policy_reason = if offline {
        concat!(
            "Offline Session blocks Darkbloom network requests from Cloak. ",
            "Review Offline Session in Cloak -> Settings -> General."
        )
        .to_string()
    } else {
        format!(
            "Cloak's '{}' Security Profile blocks Darkbloom network requests. \
             Review Cloud allowed in Cloak -> Settings -> General.",
            profile.as_str()
        )
    };
    let funding_note = concat!(
        "No wallet funding or deposit is required to earn on Darkbloom. ",
        "Payout balance starts at $0.00 and grows automatically as verified jobs settle."
    );
    let Some(st) = state else {
        let (stage, code, title, detail, act, ui) = if installed {
            (
                "not_connected",
                "not_connected",
                "Darkbloom desktop control service is not running",
                "Click Start & Connect Darkbloom in Cloak (or run `darkbloom desktop ensure`), then refresh.",
                "connect_service",
                "Cloak -> Work -> Darkbloom -> Start & Connect Darkbloom",
            )
        } else {
            (
                "not_installed",
                "not_installed",
                "Darkbloom runtime is not installed",
                "Click Install Verified Darkbloom in Cloak (downloads & verifies Apple Developer ID Team SLDQ2GJ6TL).",
                if net_ok { "install_runtime" } else { "open_security_settings" },
                if net_ok {
                    "Cloak -> Work -> Darkbloom -> Install Verified Darkbloom"
                } else {
                    "Cloak -> Settings -> General"
                },
            )
        };
        let mut blockers = vec![blocker(code, title, detail)];
        if !net_ok {
            blockers.push(blocker(
                "policy_blocked",
                "Cloak blocks Darkbloom network requests",
                &policy_reason,
            ));
        }
        let earnings_code = if net_ok { code } else { "policy_blocked" };
        let earnings_detail = if net_ok { detail } else { &policy_reason };
        return json!({
            "stage": stage,
            "fundingRequired": false,
            "fundingNote": funding_note,
            "blockers": blockers,
            "availableActions": ["cloak_darkbloom_status"],
            "blockedActions": [
                blocked_act("cloak_darkbloom_models", code, detail),
                blocked_act("cloak_darkbloom_hardware", code, detail),
                blocked_act("cloak_darkbloom_earnings", earnings_code, earnings_detail),
                blocked_act("cloak_darkbloom_switch_model", code, detail),
                blocked_act("cloak_darkbloom_autopilot", code, detail),
            ],
            "nextSteps": [next_step(act, ui, detail)],
        });
    };

    let daemon_state = st.get("state").and_then(Value::as_str).unwrap_or("unknown");
    let linked = st.get("linked").and_then(Value::as_bool).unwrap_or(false);
    let provider_status = st
        .get("providerStatus")
        .or_else(|| st.get("provider_status"))
        .and_then(Value::as_str);
    let readiness = st
        .get("readiness")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let catalog_err = st
        .get("catalogError")
        .or_else(|| st.get("catalog_error"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let has_pair = st.get("pair").is_some_and(|v| !v.is_null());
    let ap_on = st
        .get("autopilot")
        .and_then(|a| a.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ap_paused = st
        .get("autopilot")
        .and_then(|a| a.get("paused"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let signed_in = st
        .get("account")
        .and_then(|a| a.get("signedIn").or_else(|| a.get("signed_in")))
        .and_then(Value::as_bool);
    let linking = st
        .get("operations")
        .and_then(Value::as_array)
        .is_some_and(|ops| {
            ops.iter().any(|op| {
                op.get("state").and_then(Value::as_str) == Some("running")
                    && matches!(
                        op.get("action").and_then(Value::as_str),
                        Some("link" | "account-signin")
                    )
            })
        });
    let models = st.get("models").and_then(Value::as_array);
    let downloaded = models
        .map(|arr| {
            arr.iter()
                .filter(|m| m.get("downloaded").and_then(Value::as_bool) == Some(true))
                .count()
        })
        .unwrap_or(0);
    let eligible = models
        .map(|arr| {
            arr.iter()
                .filter(|m| {
                    m.get("network").and_then(Value::as_bool).unwrap_or(true)
                        && m.get("eligible").and_then(Value::as_bool).unwrap_or(true)
                })
                .count()
        })
        .unwrap_or(0);
    let serving = models
        .map(|arr| {
            arr.iter()
                .filter(|m| m.get("serving").and_then(Value::as_bool) == Some(true))
                .count()
        })
        .unwrap_or(0);
    let unverified = provider_status == Some("untrusted");
    let running = matches!(daemon_state, "running" | "starting");

    let mut blockers = Vec::new();
    let mut steps = Vec::new();
    let mut blocked = Vec::new();
    let mut avail = vec![
        "cloak_darkbloom_status",
        "cloak_darkbloom_models",
        "cloak_darkbloom_hardware",
    ];

    if !net_ok {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "policy_blocked",
                "Cloak blocks Darkbloom network requests",
                &policy_reason,
            ),
            ("open_security_settings", "Cloak -> Settings -> General"),
        );
    }
    if let Some(err) = catalog_err {
        blockers.push(blocker("catalog_unavailable", "Model catalog unavailable", err));
    } else if models.is_some() && eligible == 0 {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "no_fitting_model",
                "No eligible model fits Darkbloom's memory budget",
                "Review model sizes in Darkbloom, then refresh in Cloak.",
            ),
            (
                "open_hardware_limits",
                "Darkbloom app",
            ),
        );
    } else if downloaded == 0 {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "needs_model",
                "No Darkbloom model is downloaded on this Mac",
                "Click Download on an eligible model in Cloak -> Work -> Darkbloom -> Models.",
            ),
            ("download_model", "Cloak -> Work -> Darkbloom -> Models"),
        );
    }

    if linking {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "linking_in_progress",
                "Browser sign-in is in progress",
                "Finish signing in through the verification link in Cloak -> Work -> Darkbloom.",
            ),
            (
                "continue_browser_sign_in",
                "Cloak -> Work -> Darkbloom",
            ),
        );
    } else if !linked {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "account_not_linked",
                "Darkbloom account not linked",
                "Click Link Darkbloom Account in Cloak -> Work -> Darkbloom. No deposit is required.",
            ),
            (
                "link_account",
                "Cloak -> Work -> Darkbloom -> Link Account",
            ),
        );
    } else if unverified {
        let default_note = "Check verification in Darkbloom, then refresh in Cloak.";
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "identity_unverified",
                "Waiting for Darkbloom to verify this Mac",
                readiness.unwrap_or(default_note),
            ),
            (
                "run_verification_checks",
                "Darkbloom app",
            ),
        );
    }

    if linked && signed_in == Some(false) {
        push_issue(
            &mut blockers,
            &mut steps,
            (
                "dashboard_sign_in_needed",
                "Dashboard session sign-in needed",
                "Click Sign In to Dashboard in Cloak -> Work -> Darkbloom to check your balance.",
            ),
            (
                "sign_in_dashboard",
                "Cloak -> Work -> Darkbloom -> Sign In to Dashboard",
            ),
        );
    }
    if has_pair {
        blockers.push(blocker(
            "cluster_pair_active",
            "Two-Mac cluster mode disables Model Autopilot",
            "Model Autopilot actions are unavailable while cluster pairing is active.",
        ));
    } else if ap_on && ap_paused {
        blockers.push(blocker(
            "autopilot_paused",
            "Model Autopilot is paused",
            "Resume via cloak_darkbloom_autopilot(action='resume') or the Models tab.",
        ));
    }

    if !net_ok {
        blocked.push(blocked_act(
            "cloak_darkbloom_earnings",
            "policy_blocked",
            &policy_reason,
        ));
    } else if !linked {
        blocked.push(blocked_act(
            "cloak_darkbloom_earnings",
            "account_not_linked",
            "Link a Darkbloom account first (no funding required).",
        ));
    } else {
        avail.push("cloak_darkbloom_earnings");
    }

    if downloaded > 0 {
        avail.push("cloak_darkbloom_switch_model");
    } else {
        blocked.push(blocked_act(
            "cloak_darkbloom_switch_model",
            "needs_model",
            "Download at least one model before hot-switching.",
        ));
    }

    if has_pair {
        blocked.push(blocked_act(
            "cloak_darkbloom_autopilot",
            "cluster_pair_active",
            "Model Autopilot is unavailable in cluster mode.",
        ));
    } else if !linked {
        blocked.push(blocked_act(
            "cloak_darkbloom_autopilot",
            "account_not_linked",
            "Link a Darkbloom account first before managing Autopilot.",
        ));
    } else {
        avail.push("cloak_darkbloom_autopilot");
    }

    let network_earning = (ap_on && !ap_paused)
        || (serving > 0 && provider_status == Some("online"));
    let stage = if linking {
        "linking_in_progress"
    } else if catalog_err.is_some() || (models.is_some() && eligible == 0) {
        "no_fitting_model"
    } else if downloaded == 0 {
        "needs_model"
    } else if !net_ok {
        if running { "serving_local" } else { "blocked_by_policy" }
    } else if !linked {
        "needs_account_link"
    } else if unverified {
        "identity_unverified"
    } else if running && network_earning {
        "earning"
    } else if running {
        "serving_local"
    } else {
        "ready_to_serve"
    };

    json!({
        "stage": stage,
        "fundingRequired": false,
        "fundingNote": funding_note,
        "downloadedModelCount": downloaded,
        "eligibleModelCount": eligible,
        "blockers": blockers,
        "availableActions": avail,
        "blockedActions": blocked,
        "nextSteps": steps,
    })
}

pub fn load_connection(home_dir: &Path) -> Result<ConnectionFile, (u16, &'static str, String)> {
    let path = connection_file_path(home_dir);
    let Some((file, meta)) = crate::storage::open_regular_file_no_follow(
        &path,
        "Darkbloom connection file",
    )
    .map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput => (
            403,
            "darkbloom_connection_unsafe",
            format!("Refusing Darkbloom connection file: {e}"),
        ),
        _ => (
            500,
            "darkbloom_connection_read_failed",
            format!("Could not open Darkbloom connection file: {e}"),
        ),
    })?
    else {
        return Err((
            503,
            "darkbloom_not_running",
            concat!(
                "Darkbloom desktop control service is not running on this Mac. ",
                "Open Darkbloom or run `darkbloom desktop ensure`, ",
                "or call cloak_darkbloom_status for the full actionGraph."
            )
            .into(),
        ));
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return Err((403, "darkbloom_connection_unsafe", "Darkbloom connection file is not owned by the current user.".into()));
        }
        if (meta.mode() & 0o077) != 0 {
            return Err((403, "darkbloom_connection_unsafe", "Darkbloom connection file permissions are too open (must be 0600).".into()));
        }
    }
    if meta.len() > MAX_CONNECTION_JSON_BYTES {
        return Err((403, "darkbloom_connection_unsafe", "Darkbloom connection file exceeds 4 KiB cap.".into()));
    }

    let mut bytes = Vec::new();
    file.take(MAX_CONNECTION_JSON_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| (500, "darkbloom_connection_read_failed", format!("Could not read Darkbloom connection file: {e}")))?;
    if bytes.len() as u64 > MAX_CONNECTION_JSON_BYTES {
        return Err((403, "darkbloom_connection_unsafe", "Darkbloom connection file exceeded size limit.".into()));
    }

    let conn: ConnectionFile = serde_json::from_slice(&bytes).map_err(|_| {
        (502, "darkbloom_connection_invalid", "Darkbloom connection metadata is malformed.".into())
    })?;
    if conn.version != 1 || conn.port == 0 || conn.pid == 0 {
        return Err((502, "darkbloom_connection_invalid", "Unsupported Darkbloom desktop protocol version, port, or PID.".into()));
    }
    if conn.token.len() < 32
        || conn.token.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
    {
        return Err((502, "darkbloom_connection_invalid", "Invalid Darkbloom control token metadata.".into()));
    }
    #[cfg(unix)]
    {
        let pid_t = libc::pid_t::try_from(conn.pid).map_err(|_| {
            (502, "darkbloom_connection_invalid", "Invalid Darkbloom PID.".into())
        })?;
        if unsafe { libc::kill(pid_t, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return Err((
                503,
                "darkbloom_not_running",
                concat!(
                    "Darkbloom desktop control service is not running on this Mac. ",
                    "Open Darkbloom or run `darkbloom desktop ensure`, ",
                    "or call cloak_darkbloom_status for the full actionGraph."
                )
                .into(),
            ));
        }
    }
    Ok(conn)
}

pub fn validate_model_id(raw: &str) -> Result<String, (u16, &'static str, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err((400, "invalid_model_id", "Model ID must be 1..=128 characters.".into()));
    }
    if trimmed.starts_with('-') || trimmed.contains("..") {
        return Err((400, "invalid_model_id", "Model ID contains a disallowed prefix or path segment.".into()));
    }
    if !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-')) {
        return Err((400, "invalid_model_id", "Model ID contains disallowed characters.".into()));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    decode_chunked_body_bounded(raw, MAX_HTTP_RESPONSE_BYTES)
}

pub fn decode_chunked_body_bounded(raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut saw_terminator = false;
    while i < raw.len() {
        let Some(rel_end) = raw[i..].windows(2).position(|w| w == b"\r\n") else {
            return Err("Truncated chunk header".into());
        };
        let line = std::str::from_utf8(&raw[i..i + rel_end]).map_err(|_| "Invalid UTF-8 chunk size")?;
        let hex_part = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex_part, 16).map_err(|_| "Invalid hex chunk size")?;
        i += rel_end + 2;
        if size == 0 {
            let tail = &raw[i..];
            if !tail.starts_with(b"\r\n") && !tail.windows(4).any(|w| w == b"\r\n\r\n") {
                return Err("Missing terminating chunk CRLF".into());
            }
            saw_terminator = true;
            break;
        }
        if i.saturating_add(size) > raw.len() || out.len().saturating_add(size) > max_bytes {
            return Err("Chunk exceeds response bounds".into());
        }
        out.extend_from_slice(&raw[i..i + size]);
        i += size;
        if i + 2 > raw.len() || &raw[i..i + 2] != b"\r\n" {
            return Err("Missing chunk CRLF terminator".into());
        }
        i += 2;
    }
    if !saw_terminator {
        return Err("Missing terminating zero-length chunk".into());
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy)]
pub struct LoopbackHttpLimits {
    pub max_header_bytes: usize,
    pub max_body_bytes: usize,
    pub connect_timeout: Duration,
    pub read_slice: Duration,
    pub reject_redirects: bool,
    pub deadline: Instant,
}

#[derive(Debug)]
pub struct LoopbackHttpResponse {
    pub status: u16,
    pub server_header: Option<String>,
    pub mlx_version_header: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum LoopbackHttpError {
    InvalidPath,
    Cancelled,
    Unreachable,
    Io,
    Timeout,
    TooLarge,
    Malformed(&'static str),
    Redirect,
    Chunked(String),
}

pub fn loopback_http_request_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    limits: LoopbackHttpLimits,
    cancel: Option<&AtomicBool>,
) -> Result<LoopbackHttpResponse, LoopbackHttpError> {
    loopback_http_request_checked(addr, method, path, extra_headers, body, (limits, cancel), || true)
}

pub fn loopback_http_request_checked(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    (limits, cancel): (LoopbackHttpLimits, Option<&AtomicBool>),
    can_send: impl FnOnce() -> bool,
) -> Result<LoopbackHttpResponse, LoopbackHttpError> {
    let deadline = limits.deadline;
    let now = Instant::now();
    if !addr.ip().is_loopback()
        || !path.starts_with('/')
        || path.bytes().any(|b| matches!(b, b'\r' | b'\n' | b' ' | 0))
    {
        return Err(LoopbackHttpError::InvalidPath);
    }
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(LoopbackHttpError::Cancelled);
    }
    if now >= deadline {
        return Err(LoopbackHttpError::Timeout);
    }
    let rem = deadline.saturating_duration_since(now);
    let mut stream = TcpStream::connect_timeout(&addr, limits.connect_timeout.min(rem))
        .map_err(|_| LoopbackHttpError::Unreachable)?;
    let _ = stream.set_read_timeout(Some(limits.read_slice.min(rem)));
    let _ = stream.set_write_timeout(Some(rem));
    let host = match addr.ip() {
        IpAddr::V4(v4) => format!("{v4}:{}", addr.port()),
        IpAddr::V6(v6) => format!("[{v6}]:{}", addr.port()),
    };
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) || !can_send() {
        return Err(LoopbackHttpError::Cancelled);
    }
    stream
        .write_all(req.as_bytes())
        .and_then(|_| if body.is_empty() { Ok(()) } else { stream.write_all(body) })
        .and_then(|_| stream.flush())
        .map_err(|_| LoopbackHttpError::Io)?;
    let max_total = limits.max_body_bytes.saturating_add(limits.max_header_bytes);
    let mut raw = Vec::new();
    let mut hdr = None;
    let mut buf = [0u8; 8192];
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err(LoopbackHttpError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(LoopbackHttpError::Timeout);
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > max_total {
                    return Err(LoopbackHttpError::TooLarge);
                }
                raw.extend_from_slice(&buf[..n]);
                if hdr.is_none()
                    && let Some(he) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    if he > limits.max_header_bytes {
                        return Err(LoopbackHttpError::TooLarge);
                    }
                    let txt = String::from_utf8_lossy(&raw[..he]);
                    let mut lines = txt.lines();
                    let mut sp = lines.next().unwrap_or("").split_whitespace();
                    if !sp.next().is_some_and(|p| p.starts_with("HTTP/1.")) {
                        return Err(LoopbackHttpError::Malformed("Malformed HTTP status line."));
                    }
                    let status: u16 = sp
                        .next()
                        .and_then(|c| c.parse().ok())
                        .ok_or(LoopbackHttpError::Malformed("Malformed HTTP status code."))?;
                    if limits.reject_redirects && (300..400).contains(&status) {
                        return Err(LoopbackHttpError::Redirect);
                    }
                    let (mut chunked, mut cl, mut srv, mut mlx) = (false, None, None, None);
                    for l in lines {
                        let Some((k, v)) = l.split_once(':') else { continue };
                        let val = v.trim();
                        if k.eq_ignore_ascii_case("transfer-encoding")
                            && val.to_ascii_lowercase().contains("chunked")
                        {
                            chunked = true;
                        } else if k.eq_ignore_ascii_case("content-length") {
                            let parsed: usize = val
                                .parse()
                                .map_err(|_| LoopbackHttpError::Malformed("Invalid Content-Length header."))?;
                            if parsed > limits.max_body_bytes {
                                return Err(LoopbackHttpError::TooLarge);
                            }
                            if cl.is_some_and(|prev| prev != parsed) {
                                return Err(LoopbackHttpError::Malformed("Conflicting Content-Length headers."));
                            }
                            cl = Some(parsed);
                        } else if k.eq_ignore_ascii_case("server") {
                            srv = Some(val.to_string());
                        } else if k.eq_ignore_ascii_case("x-mlx-serve-version") {
                            mlx = Some(val.to_string());
                        }
                    }
                    if chunked && cl.is_some() {
                        return Err(LoopbackHttpError::Malformed("Both Transfer-Encoding and Content-Length set."));
                    }
                    hdr = Some((he, status, chunked, cl, srv, mlx));
                } else if hdr.is_none() && raw.len() >= limits.max_header_bytes {
                    return Err(LoopbackHttpError::TooLarge);
                }
                if let Some((he, _, chunked, cl, _, _)) = &hdr {
                    let body_len = raw.len().saturating_sub(he + 4);
                    if !chunked && cl.is_some_and(|need| body_len >= need) {
                        break;
                    }
                    if *chunked
                        && raw.ends_with(b"\r\n\r\n")
                        && decode_chunked_body_bounded(&raw[he + 4..], limits.max_body_bytes).is_ok()
                    {
                        break;
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(_) => return Err(LoopbackHttpError::Io),
        }
    }
    let (he, status, chunked, cl, server_header, mlx_version_header) =
        hdr.ok_or(LoopbackHttpError::Malformed("Malformed HTTP response."))?;
    let slice = &raw[he + 4..];
    let out = if chunked {
        decode_chunked_body_bounded(slice, limits.max_body_bytes).map_err(LoopbackHttpError::Chunked)?
    } else if let Some(need) = cl {
        slice.get(..need).ok_or(LoopbackHttpError::Malformed("Truncated HTTP response."))?.to_vec()
    } else if slice.len() > limits.max_body_bytes {
        return Err(LoopbackHttpError::TooLarge);
    } else {
        slice.to_vec()
    };
    Ok(LoopbackHttpResponse { status, server_header, mlx_version_header, body: out })
}

pub fn map_darkbloom_http_error(err: LoopbackHttpError) -> (u16, &'static str, String) {
    match err {
        LoopbackHttpError::InvalidPath => (400, "invalid_control_path", "Invalid Darkbloom control API path.".into()),
        LoopbackHttpError::Cancelled => (499, "darkbloom_cancelled", "Request cancelled.".into()),
        LoopbackHttpError::Unreachable => {
            (503, "darkbloom_unreachable", "Could not connect to Darkbloom local control API on 127.0.0.1.".into())
        }
        LoopbackHttpError::Io => {
            (503, "darkbloom_io_error", "Failed communicating with local Darkbloom control API.".into())
        }
        LoopbackHttpError::Timeout => {
            (504, "darkbloom_timeout", "Timed out waiting for local Darkbloom control API.".into())
        }
        LoopbackHttpError::TooLarge => {
            (502, "darkbloom_response_too_large", "Darkbloom response exceeded 2 MiB limit.".into())
        }
        LoopbackHttpError::Chunked(msg) => (502, "darkbloom_bad_response", format!("Invalid chunked response: {msg}")),
        LoopbackHttpError::Malformed(msg) => (502, "darkbloom_bad_response", msg.into()),
        LoopbackHttpError::Redirect => (502, "darkbloom_bad_response", "Unexpected redirect.".into()),
    }
}

fn optional_loopback_get(
    conn: &ConnectionFile,
    path: &str,
    can_send: impl FnOnce() -> bool,
) -> Result<Option<Value>, (u16, &'static str, String)> {
    match loopback_json_request_checked(conn, "GET", path, None, can_send) {
        Err(err @ (_, "darkbloom_cancelled", _)) => Err(err),
        result => Ok(result.ok()),
    }
}

fn scrub_control_message(message: &str, conn: &ConnectionFile) -> String {
    crate::diagnostics::redact_and_truncate_line(&message.trim().replace(&conn.token, "[redacted]"), 240)
}

fn check_action_ack(ack: &Value, conn: &ConnectionFile) -> Result<(), (u16, &'static str, String)> {
    let state = ack["state"].as_str().unwrap_or_default().trim().to_ascii_lowercase();
    if matches!(state.as_str(), "failed" | "rejected" | "error" | "interrupted" | "cancelled" | "canceled") {
        let message = ["message", "error"]
            .iter()
            .filter_map(|key| ack[*key].as_str())
            .find(|s| !s.trim().is_empty())
            .map(|s| scrub_control_message(s, conn))
            .unwrap_or_else(|| format!("Darkbloom action {state}."));
        return Err((502, "darkbloom_action_failed", message));
    }
    Ok(())
}

fn loopback_json_request_checked(
    conn: &ConnectionFile,
    method: &str,
    path: &str,
    body: Option<&Value>,
    can_send: impl FnOnce() -> bool,
) -> Result<Value, (u16, &'static str, String)> {
    debug_assert!(path.starts_with("/control/v1/"));
    if !path.starts_with("/control/v1/") {
        return Err((400, "invalid_control_path", "Invalid Darkbloom control API path.".into()));
    }
    let payload = match body {
        Some(v) => serde_json::to_vec(v).map_err(|e| (400, "invalid_request", e.to_string()))?,
        None => Vec::new(),
    };
    let auth = format!("Bearer {}", conn.token);
    let limits = LoopbackHttpLimits {
        max_header_bytes: 65_536,
        max_body_bytes: MAX_HTTP_RESPONSE_BYTES,
        connect_timeout: CONNECT_TIMEOUT,
        read_slice: Duration::from_millis(200),
        reject_redirects: false,
        deadline: Instant::now() + IO_TIMEOUT,
    };
    let resp = loopback_http_request_checked(
        SocketAddr::from(([127, 0, 0, 1], conn.port)),
        method,
        path,
        &[("Authorization", auth.as_str()), ("Accept", "application/json")],
        &payload,
        (limits, None),
        can_send,
    )
    .map_err(map_darkbloom_http_error)?;
    let (status, body_bytes) = (resp.status, resp.body);

    if !(200..300).contains(&status) {
        let parsed = serde_json::from_slice::<Value>(&body_bytes).ok();
        let detail = parsed
            .as_ref()
            .and_then(|p| p.get("error").or_else(|| p.get("message")))
            .and_then(Value::as_str)
            .map(|s| scrub_control_message(s, conn))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Darkbloom control API returned HTTP {status}."));
        return Err((status, "darkbloom_api_error", detail));
    }

    serde_json::from_slice::<Value>(&body_bytes).map_err(|_| {
        (502, "darkbloom_bad_response", "Darkbloom control API returned malformed JSON.".into())
    })
}

fn require_network_serving(
    ctx: &DomainMcpCallContext,
    feature: &str,
) -> Result<(), (u16, &'static str, String)> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let egress = evaluate_egress_policy(
        eff_profile,
        ctx.offline_session_enforced,
        false,
        false,
        EgressTransport::DirectPrivateCloudOnly,
    );
    if !egress.allowed {
        return Err((
            403,
            "network_gate_blocked",
            format!(
                "{feature} requires All modes (PrivateCloud) with Offline Session off ({}).",
                egress.reason.unwrap_or(egress.code)
            ),
        ));
    }
    Ok(())
}

fn is_model_downloaded(state: &Value, model_id: &str) -> bool {
    state
        .get("models")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|m| {
                m.get("id").and_then(Value::as_str) == Some(model_id)
                    && m.get("downloaded").and_then(Value::as_bool) == Some(true)
            })
        })
}

pub fn dispatch_darkbloom_mcp_tool(
    _data_dir: &Path,
    home_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    dispatch_darkbloom_mcp_tool_with_action_check(home_dir, name, args, ctx, || true)
}

/// Recheck the caller's session after connecting and before sending each request.
pub fn dispatch_darkbloom_mcp_tool_with_action_check(
    home_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
    mut can_send: impl FnMut() -> bool,
) -> Result<Value, (u16, &'static str, String)> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let egress = evaluate_egress_policy(
        eff_profile,
        ctx.offline_session_enforced,
        false,
        false,
        EgressTransport::DirectPrivateCloudOnly,
    );

    // Enforce clearnet policy BEFORE probing ~/.darkbloom/desktop/connection.json so
    // LocalOnly / AnonCloud / Offline Session always receive 403 network_gate_blocked.
    match name {
        "cloak_darkbloom_earnings" => {
            require_network_serving(ctx, "Darkbloom cloud earnings & insights")?;
        }
        "cloak_darkbloom_autopilot" => {
            if let Some(act) = args.get("action").and_then(Value::as_str) {
                match act {
                    "resume" => require_network_serving(ctx, "Resuming Darkbloom Autopilot")?,
                    "sync" => require_network_serving(ctx, "Syncing Darkbloom Autopilot pool")?,
                    _ => {}
                }
            }
        }
        _ => {}
    }

    if name == "cloak_darkbloom_status" {
        let installed = is_darkbloom_installed(home_dir);
        let conn = match load_connection(home_dir) {
            Ok(c) => c,
            Err((503, "darkbloom_not_running", _)) => {
                return Ok(offline_status_payload(installed, eff_profile, ctx.offline_session_enforced, &egress));
            }
            Err(err) => return Err(err),
        };
        let state = match loopback_json_request_checked(&conn, "GET", "/control/v1/state", None, &mut can_send) {
            Ok(st) => st,
            Err((503, "darkbloom_unreachable", _)) => {
                return Ok(offline_status_payload(installed, eff_profile, ctx.offline_session_enforced, &egress));
            }
            Err(err) => return Err(err),
        };
        let active_models: Vec<Value> = state
            .get("models")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter(|m| {
                        m.get("serving").and_then(Value::as_bool) == Some(true)
                            || m.get("loaded").and_then(Value::as_bool) == Some(true)
                    })
                    .map(|m| json!({
                        "id": m.get("id").and_then(Value::as_str).unwrap_or(""),
                        "displayName": m.get("displayName").or_else(|| m.get("name")).and_then(Value::as_str).unwrap_or(""),
                        "serving": m.get("serving").and_then(Value::as_bool).unwrap_or(false),
                        "loaded": m.get("loaded").and_then(Value::as_bool).unwrap_or(false),
                        "registration": m.get("registration"),
                    }))
                    .collect()
            })
            .unwrap_or_default();
        let action_graph = build_action_graph(
            true,
            Some(&state),
            eff_profile,
            ctx.offline_session_enforced,
            egress.allowed,
        );
        return Ok(json!({
            "domain": "darkbloom",
            "installed": true,
            "daemonRunning": true,
            "securityProfile": eff_profile.as_str(),
            "offlineSessionEnforced": ctx.offline_session_enforced,
            "networkServingAllowed": egress.allowed,
            "egress": egress,
            "daemon": {
                "pid": conn.pid,
                "instance": conn.instance,
                "version": state.get("version").and_then(Value::as_str),
                "state": state.get("state"),
                "linked": state.get("linked"),
                "providerStatus": state.get("providerStatus"),
                "providerName": state.get("providerName"),
                "readiness": state.get("readiness"),
                "pair": state.get("pair"),
                "machine": state.get("machine"),
                "memory": state.get("memory"),
                "autopilot": state.get("autopilot"),
                "endpointBaseUrl": state.get("endpoint").and_then(|e| e.get("baseUrl")),
                "activeModels": active_models,
                "activity": state.get("activity"),
                "metrics": state.get("metrics"),
            },
            "actionGraph": action_graph,
        }));
    }

    let conn = load_connection(home_dir)?;

    match name {
        "cloak_darkbloom_models" => {
            let only_downloaded = args.get("onlyDownloaded").and_then(Value::as_bool).unwrap_or(false);
            let want_net = args.get("includeNetworkEarnings").and_then(Value::as_bool).unwrap_or(true);
            let state = loopback_json_request_checked(&conn, "GET", "/control/v1/state", None, &mut can_send)?;
            let network = if want_net && egress.allowed {
                optional_loopback_get(&conn, "/control/v1/network", &mut can_send)?
            } else {
                None
            };
            let models: Vec<Value> = state
                .get("models")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter(|m| !only_downloaded || m.get("downloaded").and_then(Value::as_bool) == Some(true))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({
                "domain": "darkbloom",
                "networkServingAllowed": egress.allowed,
                "pinBudgetGb": state.get("memory").and_then(|m| m.get("pinBudgetGb")),
                "chip": state.get("machine").and_then(|m| m.get("chip")),
                "count": models.len(),
                "models": models,
                "networkEarnings": network.as_ref().and_then(|n| n.get("model_earnings").or_else(|| n.get("modelEarnings"))),
            }))
        }
        "cloak_darkbloom_hardware" => {
            let include_cooling = args.get("includeCooling").and_then(Value::as_bool).unwrap_or(true);
            let hardware = loopback_json_request_checked(&conn, "GET", "/control/v1/hardware", None, &mut can_send)?;
            let cooling = if include_cooling {
                optional_loopback_get(&conn, "/control/v1/cooling", &mut can_send)?
            } else {
                None
            };
            Ok(json!({
                "domain": "darkbloom",
                "hardware": hardware,
                "cooling": cooling,
            }))
        }
        "cloak_darkbloom_earnings" => {
            let window = match args.get("window").and_then(Value::as_str).unwrap_or("7d") {
                "30d" => "insights-month",
                "7d" => "insights-week",
                other => {
                    return Err((400, "invalid_window", format!("Unsupported insights window '{other}' (expected '7d' or '30d').")));
                }
            };
            let include_history = args.get("includeHistory").and_then(Value::as_bool).unwrap_or(false);
            let cloud = loopback_json_request_checked(&conn, "GET", "/control/v1/cloud", None, &mut can_send)?;
            let insights = optional_loopback_get(&conn, &format!("/control/v1/{window}"), &mut can_send)?;
            let history = if include_history {
                optional_loopback_get(&conn, "/control/v1/request-history", &mut can_send)?
            } else {
                None
            };
            Ok(json!({
                "domain": "darkbloom",
                "window": if window == "insights-month" { "30d" } else { "7d" },
                "cloud": cloud,
                "insights": insights,
                "requestHistory": history,
            }))
        }
        "cloak_darkbloom_switch_model" => {
            let model_raw = args
                .get("model")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "missing_model", "Field 'model' is required.".into()))?;
            let model = validate_model_id(model_raw)?;
            let state = loopback_json_request_checked(&conn, "GET", "/control/v1/state", None, &mut can_send)?;
            let downloaded = is_model_downloaded(&state, &model);
            let dry_run = args.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                return Ok(json!({
                    "domain": "darkbloom",
                    "dryRun": true,
                    "action": "switch",
                    "models": [model],
                    "downloaded": downloaded,
                }));
            }
            if !downloaded {
                let code = if egress.allowed { "model_not_downloaded" } else { "network_gate_blocked" };
                let status = if egress.allowed { 400 } else { 403 };
                return Err((
                    status,
                    code,
                    format!("Model '{model}' is not downloaded on this Mac and cannot be hot-switched."),
                ));
            }
            let action_id = Uuid::new_v4().to_string();
            let ack = loopback_json_request_checked(
                &conn,
                "POST",
                "/control/v1/actions",
                Some(&json!({ "id": action_id, "action": "switch", "models": [model] })),
                &mut can_send,
            )?;
            check_action_ack(&ack, &conn)?;
            Ok(json!({
                "domain": "darkbloom",
                "action": "switch",
                "actionId": action_id,
                "model": model,
                "ack": ack,
            }))
        }
        "cloak_darkbloom_autopilot" => {
            let action_raw = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| (400, "missing_action", "Field 'action' is required.".into()))?;
            let action_id = Uuid::new_v4().to_string();
            let payload = match action_raw {
                "pause" => json!({ "id": action_id, "action": "autopilot_pause" }),
                "disable" => json!({ "id": action_id, "action": "autopilot_disable" }),
                "resume" => {
                    require_network_serving(ctx, "Resuming Darkbloom Autopilot")?;
                    json!({ "id": action_id, "action": "autopilot_resume" })
                }
                "sync" => {
                    require_network_serving(ctx, "Syncing Darkbloom Autopilot pool")?;
                    json!({ "id": action_id, "action": "autopilot_models" })
                }
                "pin" | "unpin" => {
                    let raw_list = args
                        .get("models")
                        .and_then(Value::as_array)
                        .ok_or_else(|| (400, "missing_models", "Field 'models' (non-empty array) is required for pin/unpin.".into()))?;
                    if raw_list.is_empty() || raw_list.len() > 16 {
                        return Err((400, "invalid_models", "Field 'models' must contain 1..=16 model IDs.".into()));
                    }
                    let mut validated = Vec::with_capacity(raw_list.len());
                    for item in raw_list {
                        let s = item.as_str().ok_or_else(|| (400, "invalid_models", "All model IDs must be strings.".into()))?;
                        validated.push(validate_model_id(s)?);
                    }
                    if action_raw == "pin" && !egress.allowed {
                        let state = loopback_json_request_checked(&conn, "GET", "/control/v1/state", None, &mut can_send)?;
                        if let Some(missing) = validated.iter().find(|m| !is_model_downloaded(&state, m)) {
                            return Err((
                                403,
                                "network_gate_blocked",
                                format!("Pinning undownloaded model '{missing}' requires All modes (PrivateCloud) with Offline Session off."),
                            ));
                        }
                    }
                    json!({
                        "id": action_id,
                        "action": if action_raw == "pin" { "autopilot_pin" } else { "autopilot_unpin" },
                        "models": validated,
                    })
                }
                other => {
                    return Err((400, "invalid_action", format!("Unsupported Autopilot action '{other}'.")));
                }
            };
            let ack = loopback_json_request_checked(&conn, "POST", "/control/v1/actions", Some(&payload), &mut can_send)?;
            check_action_ack(&ack, &conn)?;
            Ok(json!({
                "domain": "darkbloom",
                "action": action_raw,
                "actionId": action_id,
                "ack": ack,
            }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Darkbloom MCP tool '{name}'."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    const TEST_TOKEN: &str = "super-secret-bearer-token-999-0123456789abcdef";

    fn write_conn_file(
        home: &Path,
        port: u16,
        token: &str,
        pid: u32,
        #[cfg_attr(not(unix), allow(unused_variables))] mode: u32,
    ) {
        let dir = home.join(".darkbloom").join("desktop");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("connection.json");
        let content = json!({
            "version": 1,
            "port": port,
            "token": token,
            "pid": pid,
            "instance": "inst-test-1"
        });
        std::fs::write(&path, serde_json::to_vec(&content).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    type MockControlResponse = (&'static str, u16, String, Option<fn(&Value) -> bool>);

    fn spawn_mock_control(
        expected_token: &'static str,
        responses: Vec<MockControlResponse>,
    ) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for (expected_prefix, status, raw_body, validator) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap() == 0 {
                    return; // Cancelled after connect, before writing the request.
                }
                let mut auth_ok = false;
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    let n = reader.read_line(&mut h).unwrap();
                    if n == 0 || h == "\r\n" {
                        break;
                    }
                    if h.to_ascii_lowercase().starts_with("authorization:")
                        && h.contains(&format!("Bearer {expected_token}"))
                    {
                        auth_ok = true;
                    }
                    if let Some(rest) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_len = rest.trim().parse().unwrap_or(0);
                    }
                }
                let mut req_body_bytes = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut req_body_bytes);
                }
                let body_ok = match validator {
                    Some(check) => serde_json::from_slice::<Value>(&req_body_bytes)
                        .map(|v| check(&v))
                        .unwrap_or(false),
                    None => true,
                };
                let (st, encoded) = if !auth_ok {
                    (401, serde_json::to_vec(&json!({"error": "unauthorized"})).unwrap())
                } else if !req_line.contains(expected_prefix) {
                    (404, serde_json::to_vec(&json!({"error": format!("unexpected {req_line}")})).unwrap())
                } else if !body_ok {
                    (400, serde_json::to_vec(&json!({"error": "request body failed validator"})).unwrap())
                } else {
                    (status, raw_body.into_bytes())
                };
                let resp = format!(
                    "HTTP/1.1 {st} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    encoded.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.write_all(&encoded).unwrap();
            }
        });
        port
    }

    fn make_ctx(profile: SecurityProfile, offline: bool, remote: bool) -> DomainMcpCallContext {
        DomainMcpCallContext {
            caller_label: Some("TestAgent".into()),
            is_remote: remote,
            security_profile: Some(profile),
            offline_session_enforced: offline,
            require_tor: None,
            tor_socks_port: None,
            tor_socks_unix_path: None,
            private_terms: Vec::new(),
            private_corpus: Vec::new(),
        }
    }

    #[test]
    fn model_id_validation_rejects_traversal_and_flags() {
        assert!(validate_model_id("qwen/qwen3-8b-mlx").is_ok());
        assert!(validate_model_id("mlx-community/Qwen3.6-27B-4bit:latest").is_ok());
        assert!(validate_model_id("").is_err());
        assert!(validate_model_id("-rf").is_err());
        assert!(validate_model_id("foo/../bar").is_err());
        assert!(validate_model_id("bad model; rm -rf /").is_err());
    }

    #[test]
    fn chunked_decoder_requires_zero_terminator() {
        assert_eq!(decode_chunked_body(b"5\r\nhello\r\n0\r\n\r\n").unwrap(), b"hello");
        assert!(decode_chunked_body(b"5\r\nhello\r\n").is_err());
        assert!(decode_chunked_body(b"").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_world_readable_and_stale_pid_connection_file() {
        let tmp = tempfile::tempdir().unwrap();
        write_conn_file(tmp.path(), 41234, TEST_TOKEN, std::process::id(), 0o644);
        let ctx = make_ctx(SecurityProfile::PrivateCloud, false, false);
        let err = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap_err();
        assert_eq!(err.0, 403);
        assert_eq!(err.1, "darkbloom_connection_unsafe");
        assert!(!err.2.contains(TEST_TOKEN));

        // Dead PID returns 503 darkbloom_not_running on operational tools, while
        // cloak_darkbloom_status returns a structured not_installed/not_connected actionGraph.
        write_conn_file(tmp.path(), 41234, TEST_TOKEN, 999_999, 0o600);
        let stale_models = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_models", &json!({}), &ctx).unwrap_err();
        assert_eq!(stale_models.0, 503);
        assert_eq!(stale_models.1, "darkbloom_not_running");

        let status_not_installed = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(status_not_installed["installed"], false);
        assert_eq!(status_not_installed["daemonRunning"], false);
        assert_eq!(status_not_installed["actionGraph"]["stage"], "not_installed");
        assert_eq!(status_not_installed["actionGraph"]["fundingRequired"], false);

        // Once binary exists on disk (even while daemon PID is dead), stage becomes not_connected.
        let bin_dir = tmp.path().join(".darkbloom").join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(bin_dir.join("darkbloom"), b"stub").unwrap();
        let status_not_connected = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(status_not_connected["installed"], true);
        assert_eq!(status_not_connected["daemonRunning"], false);
        assert_eq!(status_not_connected["actionGraph"]["stage"], "not_connected");
    }

    #[test]
    fn action_graph_maps_unlinked_unverified_needs_model_and_cluster_pair_states() {
        let tmp = tempfile::tempdir().unwrap();
        let unlinked_state = json!({
            "protocol": 1, "version": "0.10.26", "state": "stopped", "linked": false,
            "providerStatus": "offline",
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "downloaded": true, "eligible": true, "network": true }
            ]
        })
        .to_string();
        let unverified_pair_state = json!({
            "protocol": 1, "version": "0.10.26", "state": "running", "linked": true,
            "providerStatus": "untrusted", "readiness": "Awaiting attestation check",
            "pair": { "model": "glm-5.3-flash", "state": "serving", "leads": true },
            "account": { "signedIn": false },
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "downloaded": true, "eligible": true, "network": true, "serving": true }
            ]
        })
        .to_string();
        let no_model_state = json!({
            "protocol": 1, "version": "0.10.26", "state": "stopped", "linked": false,
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "downloaded": false, "eligible": true, "network": true }
            ]
        })
        .to_string();
        let local_only_linked_state = json!({
            "protocol": 1, "version": "0.10.26", "state": "running", "linked": true,
            "providerStatus": "offline",
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "downloaded": true, "eligible": true, "network": true, "serving": true }
            ]
        })
        .to_string();
        let online_earning_state = json!({
            "protocol": 1, "version": "0.10.26", "state": "running", "linked": true,
            "providerStatus": "online",
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "downloaded": true, "eligible": true, "network": true, "serving": true }
            ]
        })
        .to_string();
        let port = spawn_mock_control(
            TEST_TOKEN,
            vec![
                ("GET /control/v1/state", 200, unlinked_state, None),
                ("GET /control/v1/state", 200, unverified_pair_state, None),
                ("GET /control/v1/state", 200, no_model_state, None),
                ("GET /control/v1/state", 200, local_only_linked_state, None),
                ("GET /control/v1/state", 200, online_earning_state, None),
            ],
        );
        write_conn_file(tmp.path(), port, TEST_TOKEN, std::process::id(), 0o600);
        let ctx = make_ctx(SecurityProfile::PrivateCloud, false, false);

        let s1 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(s1["actionGraph"]["stage"], "needs_account_link");
        assert_eq!(s1["actionGraph"]["fundingRequired"], false);
        assert!(s1["actionGraph"]["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "account_not_linked"));
        assert!(s1["actionGraph"]["blockedActions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["action"] == "cloak_darkbloom_earnings" && b["code"] == "account_not_linked"));

        let s2 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(s2["actionGraph"]["stage"], "identity_unverified");
        let blockers2 = s2["actionGraph"]["blockers"].as_array().unwrap();
        assert!(blockers2.iter().any(|b| b["code"] == "identity_unverified"));
        assert!(blockers2.iter().any(|b| b["code"] == "dashboard_sign_in_needed"));
        assert!(blockers2.iter().any(|b| b["code"] == "cluster_pair_active"));
        assert!(s2["actionGraph"]["blockedActions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["action"] == "cloak_darkbloom_autopilot" && b["code"] == "cluster_pair_active"));

        let s3 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(s3["actionGraph"]["stage"], "needs_model");
        assert!(s3["actionGraph"]["blockedActions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["action"] == "cloak_darkbloom_switch_model" && b["code"] == "needs_model"));

        let s4 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(s4["actionGraph"]["stage"], "serving_local");

        let s5 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        assert_eq!(s5["actionGraph"]["stage"], "earning");
    }

    #[test]
    fn blocks_earnings_and_autopilot_resume_even_without_connection_file() {
        let tmp = tempfile::tempdir().unwrap();
        // Deliberately NO connection.json on disk: clearnet gate must fire FIRST with 403.
        for ctx in [
            make_ctx(SecurityProfile::LocalOnly, false, false),
            make_ctx(SecurityProfile::AnonCloud, false, false),
            make_ctx(SecurityProfile::PrivateCloud, true, false),
        ] {
            let e1 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_earnings", &json!({}), &ctx).unwrap_err();
            assert_eq!(e1.0, 403);
            assert_eq!(e1.1, "network_gate_blocked");
            let e2 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_autopilot", &json!({"action": "resume"}), &ctx).unwrap_err();
            assert_eq!(e2.0, 403);
            assert_eq!(e2.1, "network_gate_blocked");
            let e3 = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_autopilot", &json!({"action": "sync"}), &ctx).unwrap_err();
            assert_eq!(e3.0, 403);
            assert_eq!(e3.1, "network_gate_blocked");
        }
    }

    #[test]
    fn earnings_stops_before_insights_when_session_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let port = spawn_mock_control(
            TEST_TOKEN,
            vec![
                ("GET /control/v1/cloud", 200, "{}".into(), None),
                ("GET /control/v1/insights-week", 200, "{}".into(), None),
            ],
        );
        write_conn_file(tmp.path(), port, TEST_TOKEN, std::process::id(), 0o600);
        let ctx = make_ctx(SecurityProfile::PrivateCloud, false, false);
        let mut checks = 0;
        let err = dispatch_darkbloom_mcp_tool_with_action_check(
            tmp.path(),
            "cloak_darkbloom_earnings",
            &json!({"includeHistory": true}),
            &ctx,
            || {
                checks += 1;
                checks == 1
            },
        )
        .unwrap_err();
        assert_eq!(checks, 2);
        assert_eq!((err.0, err.1), (499, "darkbloom_cancelled"));
    }

    #[test]
    fn autopilot_rejects_failed_ack_and_scrubs_token() {
        let tmp = tempfile::tempdir().unwrap();
        let ack = json!({"state": "failed", "message": format!("Could not pause {TEST_TOKEN}")});
        let port = spawn_mock_control(
            TEST_TOKEN,
            vec![("POST /control/v1/actions", 202, ack.to_string(), None)],
        );
        write_conn_file(tmp.path(), port, TEST_TOKEN, std::process::id(), 0o600);
        let ctx = make_ctx(SecurityProfile::PrivateCloud, false, false);
        let err = dispatch_darkbloom_mcp_tool(
            tmp.path(), tmp.path(), "cloak_darkbloom_autopilot", &json!({"action": "pause"}), &ctx,
        )
        .unwrap_err();
        assert_eq!((err.0, err.1), (502, "darkbloom_action_failed"));
        assert!(err.2.contains("Could not pause"));
        assert!(!err.2.contains(TEST_TOKEN));
    }

    #[test]
    fn live_loopback_status_hardware_actions_and_malformed_json_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let state_json = json!({
            "protocol": 1, "version": "0.10.25", "state": "running", "linked": true,
            "providerStatus": "online",
            "endpoint": { "baseUrl": "http://127.0.0.1:41234/v1", "authenticated": true },
            "models": [
                { "id": "qwen3-8b", "displayName": "Qwen3 8B", "serving": true, "loaded": true, "downloaded": true },
                { "id": "qwen3-30b", "displayName": "Qwen3 30B", "serving": false, "loaded": false, "downloaded": false }
            ]
        })
        .to_string();

        fn check_switch_body(v: &Value) -> bool {
            let id_ok = v.get("id").and_then(Value::as_str).is_some_and(|s| Uuid::parse_str(s).is_ok());
            id_ok && v["action"] == "switch" && v["models"] == json!(["qwen3-8b"])
        }
        fn check_pin_body(v: &Value) -> bool {
            let id_ok = v.get("id").and_then(Value::as_str).is_some_and(|s| Uuid::parse_str(s).is_ok());
            id_ok && v["action"] == "autopilot_pin" && v["models"] == json!(["qwen3-8b"])
        }

        let port = spawn_mock_control(
            TEST_TOKEN,
            vec![
                ("GET /control/v1/state", 200, state_json.clone(), None),
                ("GET /control/v1/hardware", 200, json!({
                    "topology": { "chip": "Apple M4 Max", "memory": { "total_gb": 128 } },
                    "sample": { "gpu": { "utilization": 0.42 }, "thermal": { "state": "nominal" } }
                }).to_string(), None),
                ("GET /control/v1/cooling", 200, json!({ "supported": true, "mode": "auto", "temperature": 54.0, "fans": [] }).to_string(), None),
                // Switch downloaded model: GET /state then POST /actions
                ("GET /control/v1/state", 200, state_json.clone(), None),
                ("POST /control/v1/actions", 202, json!({ "id": "op-sw-1", "action": "switch", "state": "running" }).to_string(), Some(check_switch_body)),
                // Switch undownloaded model under LocalOnly: GET /state only -> blocked
                ("GET /control/v1/state", 200, state_json.clone(), None),
                // Pin undownloaded model under LocalOnly: GET /state only -> blocked
                ("GET /control/v1/state", 200, state_json.clone(), None),
                // Pin downloaded model under LocalOnly: GET /state then POST /actions
                ("GET /control/v1/state", 200, state_json.clone(), None),
                ("POST /control/v1/actions", 202, json!({ "id": "op-pin-1", "action": "autopilot_pin", "state": "running" }).to_string(), Some(check_pin_body)),
                // Malformed JSON on 200 OK must return 502 darkbloom_bad_response
                ("GET /control/v1/state", 200, "not-valid-json{{{".to_string(), None),
            ],
        );
        write_conn_file(tmp.path(), port, TEST_TOKEN, std::process::id(), 0o600);
        let ctx = make_ctx(SecurityProfile::LocalOnly, false, false);

        let status = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap();
        let status_str = serde_json::to_string(&status).unwrap();
        assert!(!status_str.contains(TEST_TOKEN));
        assert_eq!(status["daemon"]["state"], "running");
        assert_eq!(status["daemon"]["version"], "0.10.25");
        assert_eq!(status["daemon"]["instance"], "inst-test-1");
        assert_eq!(status["networkServingAllowed"], false);

        let hw = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_hardware", &json!({}), &ctx).unwrap();
        assert_eq!(hw["hardware"]["topology"]["chip"], "Apple M4 Max");
        assert_eq!(hw["cooling"]["temperature"], 54.0);

        let sw = dispatch_darkbloom_mcp_tool(
            tmp.path(),
            tmp.path(),
            "cloak_darkbloom_switch_model",
            &json!({ "model": "qwen3-8b" }),
            &ctx,
        )
        .unwrap();
        assert_eq!(sw["ack"]["id"], "op-sw-1");
        assert!(Uuid::parse_str(sw["actionId"].as_str().unwrap()).is_ok());

        let sw_blocked = dispatch_darkbloom_mcp_tool(
            tmp.path(),
            tmp.path(),
            "cloak_darkbloom_switch_model",
            &json!({ "model": "qwen3-30b" }),
            &ctx,
        )
        .unwrap_err();
        assert_eq!(sw_blocked.0, 403);
        assert_eq!(sw_blocked.1, "network_gate_blocked");

        let pin_blocked = dispatch_darkbloom_mcp_tool(
            tmp.path(),
            tmp.path(),
            "cloak_darkbloom_autopilot",
            &json!({ "action": "pin", "models": ["qwen3-30b"] }),
            &ctx,
        )
        .unwrap_err();
        assert_eq!(pin_blocked.0, 403);
        assert_eq!(pin_blocked.1, "network_gate_blocked");

        let pin_ok = dispatch_darkbloom_mcp_tool(
            tmp.path(),
            tmp.path(),
            "cloak_darkbloom_autopilot",
            &json!({ "action": "pin", "models": ["qwen3-8b"] }),
            &ctx,
        )
        .unwrap();
        assert_eq!(pin_ok["ack"]["id"], "op-pin-1");

        let bad_json = dispatch_darkbloom_mcp_tool(tmp.path(), tmp.path(), "cloak_darkbloom_status", &json!({}), &ctx).unwrap_err();
        assert_eq!(bad_json.0, 502);
        assert_eq!(bad_json.1, "darkbloom_bad_response");
    }

    #[test]
    fn registry_blocks_remote_access_to_darkbloom_tools() {
        let desc = crate::app_platform::domain_mcp_registry()
            .iter()
            .find(|d| d.domain_id == "darkbloom")
            .expect("darkbloom domain registered");
        assert!(!desc.remote_safe);
        assert!(!desc.remote_propose_safe);
        let defs = crate::app_platform::all_domain_mcp_tool_definitions();
        for tool in DARKBLOOM_MCP_READ_TOOLS.iter().chain(DARKBLOOM_MCP_PROPOSE_TOOLS.iter()) {
            assert!(defs.iter().any(|d| d["name"] == *tool), "missing tool def {tool}");
        }
        let tmp = tempfile::tempdir().unwrap();
        let remote_ctx = make_ctx(SecurityProfile::PrivateCloud, false, true);
        let err = crate::app_platform::dispatch_domain_mcp_tool_sync(
            tmp.path(),
            tmp.path(),
            "cloak_darkbloom_status",
            &json!({}),
            &remote_ctx,
        )
        .unwrap_err();
        assert_eq!(err.0, 403);
        assert_eq!(err.1, "remote_mcp_tool_forbidden");
    }
}
