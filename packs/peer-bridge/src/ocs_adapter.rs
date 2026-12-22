//! Thin, non-shell, strictly bounded adapter over an installed MIT-licensed `ocs` CLI
//! for external harness discovery (`who`), read-only `peek`, active wake (`dm`), and
//! one-shot `notify-when-idle`.
//!
//! Security boundaries:
//! - Never invokes a shell (`sh -c`).
//! - Never invokes `ocs lan` or `ocs spawn`.
//! - Always verifies the target peer belongs to the active project before `peek`, `dm`, or idle watch.
//! - Enforces hard wall-clock timeouts and bounded output sizes.
//! - Never retries exit 2 (`Held`) or exit 3 (`Unknown`) deliveries.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::channel::DeliveryStatus;
use crate::shield::sanitize_inbound_preview;

const MAX_OCS_OUTPUT_BYTES: usize = 256 * 1024;
const OCS_READ_TIMEOUT: Duration = Duration::from_secs(6);
const OCS_DELIVER_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCapabilities {
    #[serde(default)]
    pub wake: String,
    #[serde(default)]
    pub no_wake: bool,
    #[serde(default)]
    pub busy_delivery: String,
    #[serde(default)]
    pub delivery_receipt: String,
    #[serde(default)]
    pub completion_receipt: bool,
    #[serde(default)]
    pub batch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSession {
    pub kind: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub cwd: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_app: Option<String>,
    #[serde(default)]
    pub capabilities: PeerCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerTurnEntry {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerPeekResult {
    pub target: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub waiting_for_human: bool,
    pub turns: Vec<PeerTurnEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcsDeliveryReceipt {
    pub status: DeliveryStatus,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocs_channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocs_seq: Option<u64>,
    pub exit_code: i32,
}

/// Resolves an installed `ocs` binary without invoking a shell.
pub fn locate_ocs_binary() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = cloak_core::user_home_dir() {
        candidates.push(home.join(".local/bin/ocs"));
        candidates.push(home.join(".local/bin/ocs.exe"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/ocs"));
    candidates.push(PathBuf::from("/usr/local/bin/ocs"));
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join("ocs"));
            #[cfg(windows)]
            candidates.push(dir.join("ocs.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn is_safe_peer_target(target: &str) -> bool {
    let t = target.trim();
    !t.is_empty()
        && t.len() <= 96
        && !t.starts_with('-')
        && !t.contains('@')
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_OCS_OUTPUT_BYTES {
            break;
        }
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(MAX_OCS_OUTPUT_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
    buf
}

fn run_ocs_bounded(
    ocs_bin: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(i32, String, String), String> {
    let mut child = Command::new(ocs_bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not launch ocs adapter: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || stdout_pipe.map(read_bounded).unwrap_or_default());
    let err_handle = std::thread::spawn(move || stderr_pipe.map(read_bounded).unwrap_or_default());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "ocs command timed out after {}s.",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for ocs command: {e}"));
            }
        }
    };

    let stdout = String::from_utf8_lossy(&out_handle.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap_or_default()).into_owned();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

fn extract_json_object(stdout: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
        return Some(v);
    }
    // `ocs` may prepend an upgrade notice line before the JSON payload.
    let start = stdout.find('{')?;
    serde_json::from_str::<Value>(&stdout[start..]).ok()
}

fn git_repo_name(path: &Path) -> Option<String> {
    let mut cur = Some(path);
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return dir.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        }
        if dot_git.is_file()
            && let Ok(text) = std::fs::read_to_string(&dot_git)
            && let Some(gitdir_raw) = text.trim().strip_prefix("gitdir:")
        {
            let gitdir = PathBuf::from(gitdir_raw.trim());
            let resolved = if gitdir.is_absolute() {
                gitdir
            } else {
                dir.join(gitdir)
            };
            if let Ok(commondir) = std::fs::read_to_string(resolved.join("commondir")) {
                let common = resolved.join(commondir.trim());
                if let Ok(canon) = std::fs::canonicalize(&common)
                    && let Some(repo_root) = canon.parent()
                {
                    return repo_root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_owned);
                }
            }
            return dir.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        }
        cur = dir.parent();
    }
    None
}

fn peer_matches_project(peer_cwd: &str, peer_project: &str, project_root: &Path) -> bool {
    let canon_root =
        std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let peer_path = Path::new(peer_cwd);
    if !peer_cwd.trim().is_empty() {
        let canon_peer =
            std::fs::canonicalize(peer_path).unwrap_or_else(|_| peer_path.to_path_buf());
        if canon_peer == canon_root
            || canon_peer.starts_with(&canon_root)
            || canon_root.starts_with(&canon_peer)
        {
            return true;
        }
        if let (Some(a), Some(b)) = (git_repo_name(&canon_root), git_repo_name(&canon_peer))
            && a.eq_ignore_ascii_case(&b)
        {
            return true;
        }
    }
    let root_name = canon_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let repo_name = git_repo_name(&canon_root);
    if !peer_project.trim().is_empty() {
        if !root_name.is_empty() && peer_project.eq_ignore_ascii_case(root_name) {
            return true;
        }
        if repo_name
            .as_deref()
            .is_some_and(|r| !r.is_empty() && peer_project.eq_ignore_ascii_case(r))
        {
            return true;
        }
    }
    false
}

/// Discovers live local peer harnesses strictly scoped to `project_root`.
pub fn list_project_peers(project_root: &Path) -> Result<(bool, Vec<PeerSession>), String> {
    let Some(ocs_bin) = locate_ocs_binary() else {
        return Ok((false, Vec::new()));
    };
    let args = vec!["who".to_owned(), "--json".to_owned()];
    let (code, stdout, stderr) = run_ocs_bounded(&ocs_bin, &args, OCS_READ_TIMEOUT)?;
    let Some(val) = extract_json_object(&stdout) else {
        if code != 0 {
            return Err(format!(
                "ocs who failed (exit {code}): {}",
                sanitize_inbound_preview(&stderr)
            ));
        }
        return Ok((true, Vec::new()));
    };
    let entries = val
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut matched = Vec::new();
    for entry in entries {
        if entry.get("self").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let target = entry
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if !is_safe_peer_target(&target) {
            continue;
        }
        let cwd = entry
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let project = entry
            .get("project")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !peer_matches_project(&cwd, &project, project_root) {
            continue;
        }
        let caps = entry
            .get("capabilities")
            .and_then(|c| serde_json::from_value::<PeerCapabilities>(c.clone()).ok())
            .unwrap_or_default();
        matched.push(PeerSession {
            kind: entry
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            target,
            thread_id: entry
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            summary: entry
                .get("summary")
                .and_then(Value::as_str)
                .map(sanitize_inbound_preview),
            cwd,
            project,
            host_app: entry
                .get("hostApp")
                .and_then(Value::as_str)
                .map(str::to_owned),
            capabilities: caps,
        });
    }
    Ok((true, matched))
}

fn require_project_peer(
    project_root: &Path,
    target: &str,
) -> Result<(PathBuf, PeerSession), String> {
    if !is_safe_peer_target(target) {
        return Err(format!("Invalid local peer target '{target}'."));
    }
    let Some(ocs_bin) = locate_ocs_binary() else {
        return Err(
            "External harness wake adapter (`ocs`) is not installed on this device.".into(),
        );
    };
    let (_, peers) = list_project_peers(project_root)?;
    let Some(peer) = peers.into_iter().find(|p| p.target == target) else {
        return Err(format!(
            "Peer '{target}' is not an active local session in the approved project folder."
        ));
    };
    Ok((ocs_bin, peer))
}

/// Read-only peek of the last `turns` (`1..=10`) of a project-matched peer session.
pub fn peek_project_peer(
    project_root: &Path,
    target: &str,
    turns: u8,
) -> Result<PeerPeekResult, String> {
    let (ocs_bin, peer) = require_project_peer(project_root, target)?;
    let clamped = turns.clamp(1, 10);
    let args = vec![
        "peek".to_owned(),
        peer.target.clone(),
        "--turns".to_owned(),
        clamped.to_string(),
        "--json".to_owned(),
    ];
    let (code, stdout, stderr) = run_ocs_bounded(&ocs_bin, &args, OCS_READ_TIMEOUT)?;
    let Some(val) = extract_json_object(&stdout) else {
        return Err(format!(
            "Could not peek peer '{}' (exit {code}): {}",
            peer.target,
            sanitize_inbound_preview(&stderr)
        ));
    };
    let entries = val
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let parsed_turns = entries
        .into_iter()
        .map(|item| PeerTurnEntry {
            role: item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            text: sanitize_inbound_preview(item.get("text").and_then(Value::as_str).unwrap_or("")),
        })
        .collect();
    Ok(PeerPeekResult {
        target: peer.target,
        kind: val
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or(&peer.kind)
            .to_owned(),
        status: val.get("status").and_then(Value::as_str).map(str::to_owned),
        waiting_for_human: val.get("waiting").and_then(Value::as_bool).unwrap_or(false),
        turns: parsed_turns,
    })
}

/// Delivers a Privacy-Shield-masked message via `ocs dm` with strict project scoping and honest receipts.
pub fn deliver_via_ocs(
    project_root: &Path,
    target: &str,
    masked_body: &str,
    notify_when_idle: bool,
) -> Result<OcsDeliveryReceipt, String> {
    let (ocs_bin, peer) = require_project_peer(project_root, target)?;
    let mut args = vec![
        "dm".to_owned(),
        peer.target.clone(),
        masked_body.to_owned(),
        "--as".to_owned(),
        "cloak-nanocode".to_owned(),
        "--json".to_owned(),
    ];
    if !peer.project.trim().is_empty() {
        args.push("--project".to_owned());
        args.push(peer.project.clone());
    }
    if notify_when_idle {
        args.push("--notify-when-idle".to_owned());
    }
    let (code, stdout, stderr) = run_ocs_bounded(&ocs_bin, &args, OCS_DELIVER_TIMEOUT)?;
    let parsed = extract_json_object(&stdout);
    let ocs_channel = parsed
        .as_ref()
        .and_then(|v| v.get("channel"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let ocs_seq = parsed
        .as_ref()
        .and_then(|v| v.get("seq"))
        .and_then(Value::as_u64);
    let wake_str = parsed
        .as_ref()
        .and_then(|v| v.get("wake"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let stored = parsed
        .as_ref()
        .and_then(|v| v.get("stored"))
        .and_then(Value::as_bool)
        .unwrap_or(code == 0 || code == 2 || code == 3);

    let (status, detail) = match code {
        0 => {
            let st = if wake_str.eq_ignore_ascii_case("skipped") {
                DeliveryStatus::Stored
            } else {
                DeliveryStatus::Woken
            };
            (st, format!("Delivered via ocs ({wake_str})."))
        }
        2 => (
            DeliveryStatus::Held,
            "Stored in ocs channel, but peer wake was held or deferred. Do not resend; inspect channel receipt."
                .to_owned(),
        ),
        3 => (
            DeliveryStatus::Unknown,
            "Stored in ocs channel with unknown wake outcome. Do not resend; inspect channel receipt."
                .to_owned(),
        ),
        _ if stored => (
            DeliveryStatus::Unknown,
            format!(
                "ocs exited {code} after storing: {}",
                sanitize_inbound_preview(&stderr)
            ),
        ),
        _ => {
            return Err(format!(
                "ocs delivery rejected (exit {code}): {}",
                sanitize_inbound_preview(if stderr.trim().is_empty() {
                    &stdout
                } else {
                    &stderr
                })
            ));
        }
    };

    Ok(OcsDeliveryReceipt {
        status,
        detail,
        ocs_channel,
        ocs_seq,
        exit_code: code,
    })
}

/// Subscribes to a one-shot idle notification for a project-matched peer (zero polling).
pub fn subscribe_notify_when_idle(project_root: &Path, target: &str) -> Result<String, String> {
    let (ocs_bin, peer) = require_project_peer(project_root, target)?;
    let args = vec!["notify-when-idle".to_owned(), peer.target.clone()];
    let (code, stdout, stderr) = run_ocs_bounded(&ocs_bin, &args, OCS_READ_TIMEOUT)?;
    if code != 0 {
        return Err(format!(
            "Could not subscribe to idle notice (exit {code}): {}",
            sanitize_inbound_preview(&stderr)
        ));
    }
    Ok(sanitize_inbound_preview(&stdout))
}
