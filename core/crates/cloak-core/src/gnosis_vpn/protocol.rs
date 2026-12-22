//! Typed `gnosis_vpn-ctl -o json` protocol v10 parser and verified command runner.
//!
//! Aligns directly with upstream `gnosis/gnosis_vpn-client` (`gnosis_vpn-ipc` + `gnosis_vpn-ctl`):
//! - Sysexits codes: `NOPERM` (77) for `InUseByOtherUser`, `UNAVAILABLE` (69) for `WorkerOffline`
//!   or unreachable socket, `TEMPFAIL` (75) for `WorkerRestarting`, `USAGE` (64) for
//!   `RootCannotOwnWorker`, `PROTOCOL` (76) for `ProtocolMismatch`.
//! - Never executes via shell and never escalates privileges (`sudo`).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gnosis_vpn::verify::{GNOSIS_VPN_CHAIN_ID, validate_socket_path};

pub const EX_USAGE: i32 = 64;
pub const EX_UNAVAILABLE: i32 = 69;
pub const EX_TEMPFAIL: i32 = 75;
pub const EX_PROTOCOL: i32 = 76;
pub const EX_NOPERM: i32 = 77;
pub const DEFAULT_KEEP_ALIVE: &str = "15m";
const CTL_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_CTL_OUTPUT_BYTES: usize = 512 * 1024;
const WEI_DECIMALS: usize = 18;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CtlExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub trait GnosisVpnCtlRunner: Send + Sync {
    fn run_ctl(
        &self,
        ctl_path: &Path,
        socket_path: Option<&Path>,
        args: &[&str],
    ) -> Result<CtlExecOutput, String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct VerifiedProcessCtlRunner;

fn read_capped_and_drain<R: Read>(mut reader: R) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = reader
        .by_ref()
        .take(MAX_CTL_OUTPUT_BYTES as u64)
        .read_to_end(&mut buf);
    let _ = std::io::copy(&mut reader, &mut std::io::sink());
    buf
}

impl GnosisVpnCtlRunner for VerifiedProcessCtlRunner {
    fn run_ctl(
        &self,
        ctl_path: &Path,
        socket_path: Option<&Path>,
        args: &[&str],
    ) -> Result<CtlExecOutput, String> {
        let mut cmd = Command::new(ctl_path);
        cmd.arg("-o").arg("json");
        if let Some(sock) = socket_path
            && !sock.as_os_str().is_empty()
        {
            validate_socket_path(sock)?;
            cmd.arg("--socket-path").arg(sock);
        }
        cmd.args(args);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        // Strip inherited proxy/elevation env vars; keep minimal user home for worker paths.
        cmd.env_clear();
        for key in [
            "HOME",
            "USER",
            "LOGNAME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
        ] {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start verified gnosis_vpn-ctl: {e}"))?;
        let stdout_handle = child
            .stdout
            .take()
            .map(|out| std::thread::spawn(move || read_capped_and_drain(out)));
        let stderr_handle = child
            .stderr
            .take()
            .map(|err| std::thread::spawn(move || read_capped_and_drain(err)));

        let deadline = Instant::now() + CTL_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("gnosis_vpn-ctl timed out waiting for daemon reply.".into());
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Failed waiting on gnosis_vpn-ctl: {e}"));
                }
            }
        };

        let stdout_buf = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr_buf = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        Ok(CtlExecOutput {
            exit_code: status.code().unwrap_or(EX_UNAVAILABLE),
            stdout: String::from_utf8_lossy(&stdout_buf).into_owned(),
            stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnReachability {
    NotInstalled,
    UnverifiedBinary,
    DaemonStopped,
    WorkerOffline,
    WorkerRestarting,
    Ready,
    InUseByOtherUser,
    RootCannotOwnWorker,
    ProtocolMismatch,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnConnectionPhase {
    Disconnected,
    Connecting,
    Reconnecting,
    Connected,
    Disconnecting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnConnectionSummary {
    pub phase: GnosisVpnConnectionPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_ping_rtt_ms: Option<u64>,
    #[serde(default)]
    pub stalled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

impl Default for GnosisVpnConnectionSummary {
    fn default() -> Self {
        Self {
            phase: GnosisVpnConnectionPhase::Disconnected,
            destination_id: None,
            since_unix_ms: None,
            step_label: None,
            tunnel_ping_rtt_ms: None,
            stalled: false,
            pix_phase: None,
            issue: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnDestination {
    pub id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    pub address: String,
    pub hops: u8,
    pub source: String,
    pub health_state: String,
    pub ready_to_connect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent_of_best: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_probe_rtt_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots_available: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub is_recent: bool,
    #[serde(default)]
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnFundingReadiness {
    Ready,
    NeedsFunding,
    DeployingSafe,
    WarmingUp,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnFundingSummary {
    pub readiness: GnosisVpnFundingReadiness,
    pub chain_id: u64,
    pub chain_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_xdai_wei: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_xdai_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_wxhopr_wei: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_wxhopr_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_pool_wxhopr_display: Option<String>,
    #[serde(default)]
    pub channels_out_count: usize,
    #[serde(default)]
    pub needs_safe_funding: bool,
    #[serde(default)]
    pub needs_node_gas: bool,
    pub summary: String,
}

impl Default for GnosisVpnFundingSummary {
    fn default() -> Self {
        Self {
            readiness: GnosisVpnFundingReadiness::Unavailable,
            chain_id: GNOSIS_VPN_CHAIN_ID,
            chain_name: "Gnosis Chain".into(),
            node_address: None,
            safe_address: None,
            node_xdai_wei: None,
            node_xdai_display: None,
            safe_wxhopr_wei: None,
            safe_wxhopr_display: None,
            pix_pool_wxhopr_display: None,
            channels_out_count: 0,
            needs_safe_funding: false,
            needs_node_gas: false,
            summary: "Start the Gnosis VPN worker to inspect Safe and HOPR balances.".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnDaemonInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_log_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnDaemonSnapshot {
    pub reachability: GnosisVpnReachability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_info: Option<GnosisVpnDaemonInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hopr_status: Option<String>,
    pub mode: String,
    pub connection: GnosisVpnConnectionSummary,
    pub destinations: Vec<GnosisVpnDestination>,
    pub other_vpns: Vec<String>,
    pub funding: GnosisVpnFundingSummary,
}

impl Default for GnosisVpnDaemonSnapshot {
    fn default() -> Self {
        Self {
            reachability: GnosisVpnReachability::DaemonStopped,
            service_error_code: None,
            message: None,
            daemon_info: None,
            run_mode: None,
            hopr_status: None,
            mode: "normal".into(),
            connection: GnosisVpnConnectionSummary::default(),
            destinations: Vec::new(),
            other_vpns: Vec::new(),
            funding: GnosisVpnFundingSummary::default(),
        }
    }
}

/// Formats an 18-decimal wei string into a clean human-readable amount without float precision loss.
pub fn is_zero_balance(raw: &str) -> bool {
    let token = raw.split_whitespace().next().unwrap_or("");
    let num = token.strip_prefix('+').unwrap_or(token);
    if num.is_empty() {
        return true;
    }
    if let Ok(wei) = num.parse::<u128>() {
        return wei == 0;
    }
    let mut saw_dot = false;
    let mut saw_digit = false;
    for b in num.bytes() {
        if b == b'.' && !saw_dot {
            saw_dot = true;
        } else if b.is_ascii_digit() {
            saw_digit = true;
            if b != b'0' {
                return false;
            }
        } else {
            return false;
        }
    }
    saw_digit
}

pub fn format_wei_18(raw: &str, symbol: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return format!("0 {symbol}");
    }
    // Upstream `Balance<C>` serializes as a decimal wei string (or occasionally `"1.23 wxHOPR"`).
    if trimmed.contains(' ') {
        return trimmed.to_string();
    }
    let Ok(wei) = trimmed.parse::<u128>() else {
        return format!("{trimmed} {symbol}");
    };
    if wei == 0 {
        return format!("0 {symbol}");
    }
    let scale: u128 = 10u128.pow(WEI_DECIMALS as u32);
    let whole = wei / scale;
    let frac = wei % scale;
    if frac == 0 {
        return format!("{whole} {symbol}");
    }
    let frac_str = format!("{frac:018}");
    let trimmed_frac = frac_str[..4].trim_end_matches('0');
    if trimmed_frac.is_empty() {
        if whole == 0 {
            format!("<0.0001 {symbol}")
        } else {
            format!("{whole} {symbol}")
        }
    } else {
        format!("{whole}.{trimmed_frac} {symbol}")
    }
}

fn parse_service_error(output: &CtlExecOutput) -> Option<(GnosisVpnReachability, String, String)> {
    let parsed = serde_json::from_str::<Value>(output.stdout.trim()).ok();
    let err_type = parsed
        .as_ref()
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");

    match (err_type, output.exit_code) {
        ("in_use_by_other_user", _) | (_, EX_NOPERM) => Some((
            GnosisVpnReachability::InUseByOtherUser,
            "in_use_by_other_user".into(),
            concat!(
                "Another local OS user owns the active Gnosis VPN worker. ",
                "Only one machine-wide worker may run at a time; wait until they stop it."
            )
            .into(),
        )),
        ("root_cannot_own_worker", _) | (_, EX_USAGE) => Some((
            GnosisVpnReachability::RootCannotOwnWorker,
            "root_cannot_own_worker".into(),
            "Run Gnosis VPN as your normal user account; root cannot own the per-user worker."
                .into(),
        )),
        ("worker_offline", _) => Some((
            GnosisVpnReachability::WorkerOffline,
            "worker_offline".into(),
            "Gnosis VPN system service is running; start your per-user worker to browse exits and connect."
                .into(),
        )),
        ("worker_restarting", _) | (_, EX_TEMPFAIL) => Some((
            GnosisVpnReachability::WorkerRestarting,
            "worker_restarting".into(),
            "Gnosis VPN worker is restarting. Refresh in a few seconds.".into(),
        )),
        ("protocol_mismatch", _) | (_, EX_PROTOCOL) => {
            let svc_ver = parsed
                .as_ref()
                .and_then(|v| v.get("service"))
                .and_then(Value::as_u64)
                .map(|v| format!(" (service protocol v{v})"))
                .unwrap_or_default();
            Some((
                GnosisVpnReachability::ProtocolMismatch,
                "protocol_mismatch".into(),
                format!(
                    "gnosis_vpn-ctl does not match the running gnosis_vpn-root service{svc_ver}. Update both together."
                ),
            ))
        }
        ("invalid_request", _) => {
            let reason = parsed
                .as_ref()
                .and_then(|v| v.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("invalid request");
            Some((
                GnosisVpnReachability::Error,
                "invalid_request".into(),
                format!("Gnosis VPN service rejected request: {reason}"),
            ))
        }
        _ => None,
    }
}

pub fn parse_info_json(raw: &str) -> Option<GnosisVpnDaemonInfo> {
    let root: Value = serde_json::from_str(raw.trim()).ok()?;
    let data = if root.get("type").and_then(Value::as_str) == Some("info") {
        root.get("data")?
    } else {
        &root
    };
    Some(GnosisVpnDaemonInfo {
        service_version: data
            .get("version")
            .and_then(Value::as_str)
            .map(String::from),
        package_version: data
            .get("package_version")
            .and_then(Value::as_str)
            .map(String::from),
        log_file: data
            .get("log_file")
            .and_then(Value::as_str)
            .map(String::from),
        worker_log_dir: data
            .get("worker_log_dir")
            .and_then(Value::as_str)
            .map(String::from),
    })
}

fn parse_connection(status_data: &Value) -> GnosisVpnConnectionSummary {
    let conn = status_data.get("connection").unwrap_or(&Value::Null);
    let disconnecting = status_data
        .get("disconnecting")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());

    match conn
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("disconnected")
    {
        "connected" => {
            let stall = conn.get("stall").is_some_and(|v| !v.is_null());
            let pix_phase = conn
                .get("pix")
                .and_then(|p| p.get("phase"))
                .and_then(|p| p.get("type"))
                .and_then(Value::as_str)
                .map(String::from);
            GnosisVpnConnectionSummary {
                phase: GnosisVpnConnectionPhase::Connected,
                destination_id: conn
                    .get("destination")
                    .and_then(Value::as_str)
                    .map(String::from),
                since_unix_ms: conn.get("since").and_then(Value::as_u64),
                step_label: Some(if stall { "Stalled" } else { "Connected" }.into()),
                tunnel_ping_rtt_ms: conn.get("tunnel_ping_rtt").and_then(Value::as_u64),
                stalled: stall,
                pix_phase,
                issue: None,
            }
        }
        "connecting" => {
            let step = conn
                .get("step")
                .and_then(|s| s.get("type"))
                .and_then(Value::as_str)
                .map(human_connect_step);
            let issue = conn
                .get("issue")
                .filter(|v| !v.is_null())
                .and_then(summarize_issue);
            GnosisVpnConnectionSummary {
                phase: GnosisVpnConnectionPhase::Connecting,
                destination_id: conn
                    .get("destination")
                    .and_then(Value::as_str)
                    .map(String::from),
                since_unix_ms: conn.get("since").and_then(Value::as_u64),
                step_label: step,
                tunnel_ping_rtt_ms: None,
                stalled: false,
                pix_phase: None,
                issue,
            }
        }
        "reconnecting" => GnosisVpnConnectionSummary {
            phase: GnosisVpnConnectionPhase::Reconnecting,
            destination_id: conn
                .get("destination")
                .and_then(Value::as_str)
                .map(String::from),
            since_unix_ms: conn.get("since").and_then(Value::as_u64),
            step_label: Some("Reconnecting".into()),
            tunnel_ping_rtt_ms: None,
            stalled: false,
            pix_phase: None,
            issue: conn
                .get("issue")
                .filter(|v| !v.is_null())
                .and_then(summarize_issue),
        },
        _ if disconnecting.is_some() => GnosisVpnConnectionSummary {
            phase: GnosisVpnConnectionPhase::Disconnecting,
            destination_id: disconnecting
                .and_then(|d| d.get("destination"))
                .and_then(Value::as_str)
                .map(String::from),
            since_unix_ms: disconnecting
                .and_then(|d| d.get("since"))
                .and_then(Value::as_u64),
            step_label: Some("Disconnecting".into()),
            tunnel_ping_rtt_ms: None,
            stalled: false,
            pix_phase: None,
            issue: None,
        },
        _ => GnosisVpnConnectionSummary::default(),
    }
}

fn human_connect_step(step: &str) -> String {
    match step {
        "checking_exit" => "Checking exit node".into(),
        "securing" => "Securing local routing".into(),
        "opening_tunnel" => "Opening WireGuard + HOPR tunnel".into(),
        "paying" => "Settling PIX mixnet deposit".into(),
        "verifying" => "Verifying tunnel connectivity".into(),
        other => other.replace('_', " "),
    }
}

fn summarize_issue(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return Some(s.to_string());
    }
    val.get("message")
        .or_else(|| val.get("error"))
        .or_else(|| val.get("type"))
        .and_then(Value::as_str)
        .map(|s| s.replace('_', " "))
}

fn parse_destinations(status_data: &Value, active_dest: Option<&str>) -> Vec<GnosisVpnDestination> {
    let recent: Vec<&str> = status_data
        .get("recent")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let Some(items) = status_data.get("destinations").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let dest = item.get("destination").unwrap_or(item);
        let Some(id) = dest.get("id").and_then(Value::as_str) else {
            continue;
        };
        let meta = dest.get("meta").unwrap_or(&Value::Null);
        let display_name = meta
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id)
            .to_string();
        let description = meta
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(String::from);
        let country = dest
            .get("geo")
            .and_then(|g| g.get("country"))
            .and_then(Value::as_str)
            .map(String::from);
        let address = dest
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let hops = dest.get("hops").and_then(Value::as_u64).unwrap_or(1) as u8;
        let source = dest
            .get("source")
            .and_then(|s| s.get("type").or(Some(s)))
            .and_then(Value::as_str)
            .unwrap_or("discovered")
            .to_string();

        let rh = item.get("route_health");
        let health_state = rh
            .and_then(|r| r.get("state"))
            .and_then(|s| s.get("type").or(Some(s)))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let ready_to_connect = matches!(health_state.as_str(), "ready" | "routable");
        let percent_of_best = rh
            .and_then(|r| r.get("percent_of_best"))
            .and_then(Value::as_u64)
            .map(|v| v.min(100) as u8);
        let last_error = rh
            .and_then(|r| r.get("last_error"))
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| {
                rh.and_then(|r| r.get("state"))
                    .and_then(|s| s.get("error"))
                    .and_then(Value::as_str)
                    .map(String::from)
            });

        let qp = rh.and_then(|r| r.get("quick_probe"));
        let qp_checked = qp
            .filter(|q| q.get("type").and_then(Value::as_str) == Some("checked"))
            .and_then(|q| q.get("data").or(Some(q)));
        let quick_probe_rtt_ms = qp_checked
            .and_then(|q| q.get("status_rtt"))
            .and_then(Value::as_u64);
        let slots = qp_checked
            .and_then(|q| q.get("load"))
            .and_then(|l| l.get("slots"));
        let slots_available = slots
            .and_then(|s| s.get("available"))
            .and_then(Value::as_u64)
            .map(|v| v as u32);
        let slots_total = slots
            .and_then(|s| s.get("total"))
            .and_then(Value::as_u64)
            .map(|v| v as u32);
        let server_version = qp_checked
            .and_then(|q| q.get("versions"))
            .and_then(|v| v.get("server"))
            .and_then(Value::as_str)
            .map(String::from);

        out.push(GnosisVpnDestination {
            id: id.to_string(),
            display_name,
            description,
            country,
            address,
            hops,
            source,
            health_state,
            ready_to_connect,
            percent_of_best,
            quick_probe_rtt_ms,
            slots_available,
            slots_total,
            server_version,
            last_error,
            is_recent: recent.contains(&id),
            is_active: active_dest == Some(id),
        });
    }

    out.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| b.ready_to_connect.cmp(&a.ready_to_connect))
            .then_with(|| {
                b.percent_of_best
                    .unwrap_or(0)
                    .cmp(&a.percent_of_best.unwrap_or(0))
            })
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
    });
    out
}

pub fn parse_funding_from_status_and_balance(
    status_data: Option<&Value>,
    balance_raw: Option<&str>,
) -> GnosisVpnFundingSummary {
    let mut funding = GnosisVpnFundingSummary::default();

    if let Some(st) = status_data
        && let Some(rm) = st.get("run_mode")
    {
        match rm.get("type").and_then(Value::as_str).unwrap_or("") {
            "preparing_safe" => {
                funding.readiness = GnosisVpnFundingReadiness::NeedsFunding;
                funding.node_address = rm
                    .get("node_address")
                    .and_then(Value::as_str)
                    .map(String::from);
                if let Some(xdai) = rm.get("node_xdai").and_then(Value::as_str) {
                    funding.node_xdai_wei = Some(xdai.to_string());
                    funding.node_xdai_display = Some(format_wei_18(xdai, "xDai"));
                    funding.needs_node_gas = is_zero_balance(xdai);
                }
                if let Some(hopr) = rm.get("node_wxhopr").and_then(Value::as_str) {
                    funding.safe_wxhopr_wei = Some(hopr.to_string());
                    funding.safe_wxhopr_display = Some(format_wei_18(hopr, "wxHOPR"));
                    funding.needs_safe_funding = is_zero_balance(hopr);
                }
                funding.summary = concat!(
                    "Gnosis VPN is preparing your Gnosis Chain Safe. ",
                    "Fund the node with xDai and Safe with wxHOPR, or open Cloak Safe Vault."
                )
                .into();
            }
            "deploying_safe" => {
                funding.readiness = GnosisVpnFundingReadiness::DeployingSafe;
                funding.node_address = rm
                    .get("node_address")
                    .and_then(Value::as_str)
                    .map(String::from);
                funding.summary =
                    "Deploying your HOPR Safe contract on Gnosis Chain (chainId 100).".into();
            }
            "warmup" | "init" => {
                funding.readiness = GnosisVpnFundingReadiness::WarmingUp;
                funding.summary =
                    "HOPR edge node is warming up and syncing Gnosis Chain state.".into();
            }
            "running" => {
                funding.readiness = GnosisVpnFundingReadiness::Ready;
                funding.summary = "HOPR node and Gnosis Safe are active.".into();
            }
            _ => {}
        }
    }

    let Some(raw) = balance_raw else {
        return funding;
    };
    let Ok(root) = serde_json::from_str::<Value>(raw.trim()) else {
        return funding;
    };
    let payload = if root.get("type").and_then(Value::as_str) == Some("balance") {
        root.get("data").unwrap_or(&Value::Null)
    } else {
        &root
    };
    if payload.get("type").and_then(Value::as_str) == Some("unavailable") {
        if let Some(reason) = payload.get("reason").and_then(Value::as_str) {
            funding.summary = format!("Balance unavailable: {reason}");
        }
        return funding;
    }
    let bal = payload.get("data").unwrap_or(payload);
    if let Some(info) = bal.get("info") {
        if let Some(na) = info.get("node_address").and_then(Value::as_str) {
            funding.node_address = Some(na.to_string());
        }
        if let Some(sa) = info.get("safe_address").and_then(Value::as_str) {
            funding.safe_address = Some(sa.to_string());
        }
    }
    if let Some(xdai) = bal.get("node").and_then(Value::as_str) {
        funding.node_xdai_wei = Some(xdai.to_string());
        funding.node_xdai_display = Some(format_wei_18(xdai, "xDai"));
        funding.needs_node_gas = is_zero_balance(xdai);
    }
    if let Some(safe) = bal.get("safe").and_then(Value::as_str) {
        funding.safe_wxhopr_wei = Some(safe.to_string());
        funding.safe_wxhopr_display = Some(format_wei_18(safe, "wxHOPR"));
        funding.needs_safe_funding = is_zero_balance(safe);
    }
    if let Some(pix) = bal.get("pix_pool").and_then(Value::as_str) {
        funding.pix_pool_wxhopr_display = Some(format_wei_18(pix, "wxHOPR"));
    }
    if let Some(channels) = bal.get("channels_out").and_then(Value::as_array) {
        funding.channels_out_count = channels.len();
    }

    if funding.needs_safe_funding || funding.needs_node_gas {
        funding.readiness = GnosisVpnFundingReadiness::NeedsFunding;
        funding.summary = match (funding.needs_node_gas, funding.needs_safe_funding) {
            (true, true) => "Needs xDai gas on node address and wxHOPR in your Gnosis Safe.".into(),
            (true, false) => "Needs xDai on the node address for Gnosis Chain gas.".into(),
            (false, true) => {
                "Needs wxHOPR in your Gnosis Safe to open HOPR mixnet channels.".into()
            }
            (false, false) => funding.summary,
        };
    } else if funding.safe_address.is_some() {
        funding.readiness = GnosisVpnFundingReadiness::Ready;
        funding.summary = format!(
            "Safe funded on Gnosis Chain ({} outbound HOPR channels).",
            funding.channels_out_count
        );
    }

    funding
}

pub fn query_daemon_snapshot(
    runner: &dyn GnosisVpnCtlRunner,
    ctl_path: &Path,
    socket_path: Option<&Path>,
) -> GnosisVpnDaemonSnapshot {
    query_daemon_snapshot_with_options(runner, ctl_path, socket_path, true)
}

pub fn query_daemon_snapshot_with_options(
    runner: &dyn GnosisVpnCtlRunner,
    ctl_path: &Path,
    socket_path: Option<&Path>,
    include_balance: bool,
) -> GnosisVpnDaemonSnapshot {
    let mut snap = GnosisVpnDaemonSnapshot::default();

    // 1. `info` works for all users (even when InUseByOtherUser or WorkerOffline).
    if let Ok(info_out) = runner.run_ctl(ctl_path, socket_path, &["info"])
        && info_out.exit_code == 0
    {
        snap.daemon_info = parse_info_json(&info_out.stdout);
    }

    // 2. `status` reveals ownership conflicts, worker state, exits, and tunnel health.
    let status_out = match runner.run_ctl(ctl_path, socket_path, &["status"]) {
        Ok(out) => out,
        Err(err) => {
            snap.reachability = GnosisVpnReachability::Error;
            snap.message = Some(err);
            return snap;
        }
    };

    if status_out.exit_code != 0 {
        if let Some((reach, code, msg)) = parse_service_error(&status_out) {
            snap.reachability = reach;
            snap.service_error_code = Some(code);
            snap.message = Some(msg);
            return snap;
        }
        let combined = format!("{} {}", status_out.stdout, status_out.stderr);
        if combined.to_ascii_lowercase().contains("not running")
            || status_out.exit_code == EX_UNAVAILABLE
        {
            snap.reachability = GnosisVpnReachability::DaemonStopped;
            snap.message = Some(
                "Gnosis VPN system service (gnosis_vpn-root) is not running on this machine."
                    .into(),
            );
            return snap;
        }
        snap.reachability = GnosisVpnReachability::Error;
        snap.message = Some(combined.trim().to_string());
        return snap;
    }

    let root: Value = match serde_json::from_str(status_out.stdout.trim()) {
        Ok(v) => v,
        Err(e) => {
            snap.reachability = GnosisVpnReachability::Error;
            snap.message = Some(format!("Could not parse gnosis_vpn-ctl status JSON: {e}"));
            return snap;
        }
    };
    let status_data = if root.get("type").and_then(Value::as_str) == Some("status") {
        root.get("data").unwrap_or(&Value::Null)
    } else {
        &root
    };

    snap.reachability = GnosisVpnReachability::Ready;
    snap.run_mode = status_data
        .get("run_mode")
        .and_then(|r| r.get("type"))
        .and_then(Value::as_str)
        .map(String::from);
    snap.hopr_status = status_data
        .get("run_mode")
        .and_then(|r| r.get("hopr_status"))
        .and_then(|h| h.get("type"))
        .and_then(Value::as_str)
        .map(String::from);
    snap.mode = status_data
        .get("mode")
        .and_then(|m| m.get("type").or(Some(m)))
        .and_then(Value::as_str)
        .unwrap_or("normal")
        .to_string();
    snap.other_vpns = status_data
        .get("other_vpns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    snap.connection = parse_connection(status_data);
    snap.destinations = parse_destinations(status_data, snap.connection.destination_id.as_deref());

    // 3. Best-effort `balance` read when worker is ready and posture allows it (read-only).
    let balance_raw = if include_balance {
        runner
            .run_ctl(ctl_path, socket_path, &["balance"])
            .ok()
            .filter(|o| o.exit_code == 0)
            .map(|o| o.stdout)
    } else {
        None
    };
    snap.funding = parse_funding_from_status_and_balance(Some(status_data), balance_raw.as_deref());
    snap
}

pub fn parse_action_reply(
    output: &CtlExecOutput,
    action_label: &str,
) -> Result<String, (&'static str, String)> {
    if output.exit_code != 0 {
        if let Some((_, code, msg)) = parse_service_error(output) {
            let static_code = match code.as_str() {
                "in_use_by_other_user" => "gnosis_vpn_in_use_by_other_user",
                "worker_offline" => "gnosis_vpn_worker_offline",
                "worker_restarting" => "gnosis_vpn_worker_restarting",
                "root_cannot_own_worker" => "gnosis_vpn_root_cannot_own_worker",
                "protocol_mismatch" => "gnosis_vpn_protocol_mismatch",
                _ => "gnosis_vpn_service_error",
            };
            return Err((static_code, msg));
        }
        let msg = if !output.stderr.trim().is_empty() {
            output.stderr.trim().to_string()
        } else if !output.stdout.trim().is_empty() {
            output.stdout.trim().to_string()
        } else {
            format!(
                "gnosis_vpn-ctl {action_label} exited with code {}",
                output.exit_code
            )
        };
        return Err(("gnosis_vpn_ctl_failed", msg));
    }

    let Ok(val) = serde_json::from_str::<Value>(output.stdout.trim()) else {
        return Ok(format!("{action_label} completed."));
    };
    let inner = val.get("data").unwrap_or(&val);
    let kind = inner
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or(action_label);
    match kind {
        "spawn_failed" => {
            let reason = inner
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("worker spawn failed");
            Err((
                "gnosis_vpn_spawn_failed",
                format!("Could not start Gnosis VPN worker: {reason}"),
            ))
        }
        "unable_to_connect" => Err((
            "gnosis_vpn_unable_to_connect",
            "Exit node is not currently routable through the HOPR mixnet.".into(),
        )),
        "destination_not_found" => Err((
            "gnosis_vpn_destination_not_found",
            "Requested exit destination was not found.".into(),
        )),
        "destination_ambiguous" => Err((
            "gnosis_vpn_destination_ambiguous",
            "Destination matches multiple exits; pick the full exit ID.".into(),
        )),
        other => Ok(format!("{action_label}: {}", other.replace('_', " "))),
    }
}

/// Deterministic fixture-backed `gnosis_vpn-ctl` runner for zero-privilege tests.
#[derive(Debug, Default, Clone)]
pub struct FixtureCtlRunner {
    pub responses: BTreeMap<String, CtlExecOutput>,
}

impl FixtureCtlRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_response(mut self, key: impl Into<String>, output: CtlExecOutput) -> Self {
        self.responses.insert(key.into(), output);
        self
    }
}

impl GnosisVpnCtlRunner for FixtureCtlRunner {
    fn run_ctl(
        &self,
        _ctl_path: &Path,
        _socket_path: Option<&Path>,
        args: &[&str],
    ) -> Result<CtlExecOutput, String> {
        let joined = args.join(" ");
        if let Some(resp) = self.responses.get(&joined) {
            return Ok(resp.clone());
        }
        if let Some(first) = args.first().and_then(|k| self.responses.get(*k)) {
            return Ok(first.clone());
        }
        Ok(CtlExecOutput {
            exit_code: EX_UNAVAILABLE,
            stdout: String::new(),
            stderr: format!("no fixture registered for '{joined}'"),
        })
    }
}
