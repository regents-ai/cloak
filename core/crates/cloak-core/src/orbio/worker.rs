//! Zero-network OS-sandboxed Node worker launcher & bidirectional stdio JSON-RPC bridge
//! for `@orbiodotso/incognito@0.1.0-alpha.9`.
//!
//! Mirrors `wallet/engine/src/privacy_pools.rs` (`SandboxedPrivacyPoolsWorker`):
//! - macOS: `/usr/bin/sandbox-exec` with `(deny network*)(deny file-write*)`
//! - Linux: `bwrap --unshare-net --die-with-parent --new-session --ro-bind / / ...`
//! - Windows: `cloak-win-sandbox` zero-network AppContainer (`CapabilityCount = 0`) + Job Object
//! - Zero OAuth tokens are ever passed via environment, CLI args, or JSON params; all HTTP
//!   goes through `broker_http` -> [`crate::orbio::broker::OrbioNetworkBroker`].

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
#[cfg(not(target_os = "windows"))]
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};
use tokio::sync::Notify;

use super::{
    OrbioError, OrbioProgressStage,
    broker::{OrbioNetworkBroker, WorkerHttpRequest},
};
use crate::security_profile::SecurityProfile;

const MAX_IPC_LINE_BYTES: usize = 16 * 1024 * 1024;
const WORKER_IPC_READ_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(target_os = "macos")]
const MACOS_SEATBELT_PROFILE: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal \"/dev/null\"))";

pub struct SandboxedOrbioWorker {
    #[cfg(not(target_os = "windows"))]
    child: Child,
    #[cfg(not(target_os = "windows"))]
    stdin: Option<ChildStdin>,
    #[cfg(not(target_os = "windows"))]
    stdout: Option<BufReader<ChildStdout>>,
    #[cfg(target_os = "windows")]
    child: cloak_win_sandbox::ConfinedWinChild,
    #[cfg(target_os = "windows")]
    stdin: Option<fs::File>,
    #[cfg(target_os = "windows")]
    stdout: Option<BufReader<fs::File>>,
    next_cmd_id: u64,
    #[cfg(not(target_os = "windows"))]
    stderr_log: PathBuf,
}

impl SandboxedOrbioWorker {
    pub fn spawn(node_bin: &Path, worker_script: &Path, stderr_log: PathBuf) -> Result<Self, OrbioError> {
        if !node_bin.is_file() {
            return Err(OrbioError::WorkerUnavailable(format!("Pinned Node runtime (>=22.15) not found at {}", node_bin.display())));
        }
        if !worker_script.is_file() {
            return Err(OrbioError::WorkerUnavailable(format!("Orbio Incognito worker script not found at {}", worker_script.display())));
        }
        #[cfg(target_os = "windows")]
        {
            let _ = stderr_log;
            let mut child = cloak_win_sandbox::spawn_zero_network_node_worker(
                cloak_win_sandbox::AppContainerProfileId::OrbioIncognito, node_bin, worker_script,
            ).map_err(|e| OrbioError::WorkerUnavailable(format!("failed to spawn Orbio AppContainer worker: {e}")))?;
            let stdin = child.take_stdin();
            let stdout = child.take_stdout().ok_or_else(|| OrbioError::WorkerUnavailable("worker stdout unavailable".into()))?;
            Ok(Self { child, stdin, stdout: Some(BufReader::new(stdout)), next_cmd_id: 1 })
        }
        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(target_os = "macos")]
            let mut cmd = {
                let mut c = Command::new("/usr/bin/sandbox-exec");
                c.arg("-p").arg(MACOS_SEATBELT_PROFILE).arg(node_bin).arg(worker_script);
                c
            };
            #[cfg(target_os = "linux")]
            let mut cmd = {
                let bwrap = crate::linux_sandbox::locate_bwrap_binary().ok_or_else(|| OrbioError::WorkerUnavailable(
                    "Orbio Incognito worker requires bubblewrap (bwrap) for zero-network isolation.".into(),
                ))?;
                let mut c = Command::new(bwrap);
                c.args(build_orbio_linux_bwrap_args(node_bin, worker_script));
                c
            };
            if let Some(parent) = stderr_log.parent() { let _ = crate::storage::make_owner_only_dir(parent); }
            let stderr_file = {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&stderr_log)?
            };
            cmd.env_clear();
            if let Ok(path) = std::env::var("PATH") { cmd.env("PATH", path); }
            cmd.env("NODE_NO_WARNINGS", "1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(stderr_file));
            let mut child = crate::storage::spawn_managed_child(cmd)
                .map_err(|e| OrbioError::WorkerUnavailable(format!("failed to spawn Orbio worker: {e}")))?;
            let stdin = child.stdin.take();
            let stdout = child.stdout.take().ok_or_else(|| OrbioError::WorkerUnavailable("worker stdout unavailable".into()))?;
            Ok(Self { child, stdin, stdout: Some(BufReader::new(stdout)), next_cmd_id: 1, stderr_log })
        }
    }

    pub fn stderr_contents(&self) -> String {
        #[cfg(target_os = "windows")]
        { self.child.stderr_tail() }
        #[cfg(not(target_os = "windows"))]
        { fs::read_to_string(&self.stderr_log).unwrap_or_default() }
    }

    fn write_json_line(&mut self, value: &Value) -> Result<(), OrbioError> {
        let stdin = self.stdin.as_mut().ok_or_else(|| OrbioError::WorkerUnavailable("worker stdin closed".into()))?;
        writeln!(stdin, "{value}")?;
        stdin.flush()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn call<F>(
        &mut self, profile: SecurityProfile, op: &str, params: Value, broker: &OrbioNetworkBroker,
        access_token: Option<&str>, via_tor: bool, on_stage: F,
    ) -> Result<Value, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        self.call_cancellable(profile, op, params, broker, access_token, via_tor, None, on_stage).await
    }

    fn cancel_and_terminate(&mut self, target_id: Option<u64>) -> OrbioError {
        if let Some(target) = target_id {
            let cancel_id = self.next_cmd_id;
            self.next_cmd_id += 1;
            let _ = self.write_json_line(&json!({ "type": "cmd", "id": cancel_id, "op": "cancel", "params": { "targetId": target } }));
        }
        self.terminate();
        OrbioError::VerificationFailed("Cancelled by user.".into())
    }

    fn unwrap_read_timeout<T>(
        &mut self, res: Result<Result<T, tokio::task::JoinError>, tokio::time::error::Elapsed>,
    ) -> Result<T, OrbioError> {
        match res {
            Ok(Ok(tuple)) => Ok(tuple),
            Ok(Err(_)) => { self.terminate(); Err(OrbioError::WorkerUnavailable("worker reader task failed".into())) }
            Err(_) => {
                self.terminate();
                Err(OrbioError::WorkerUnavailable("Orbio Incognito worker timed out waiting for response.".into()))
            }
        }
    }

    async fn race_cancel<T, Fut>(
        &mut self, cancel: Option<(&AtomicBool, &Arc<Notify>)>, target_cmd_id: Option<u64>, fut: Fut,
    ) -> Result<T, OrbioError>
    where
        Fut: std::future::Future<Output = T>,
    {
        let Some((flag, notify)) = cancel else { return Ok(fut.await); };
        let notified = notify.notified();
        tokio::pin!(notified);
        if flag.load(Ordering::SeqCst) { return Err(self.cancel_and_terminate(None)); }
        tokio::select! {
            _ = &mut notified => Err(self.cancel_and_terminate(target_cmd_id)),
            res = fut => Ok(res),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn call_cancellable<F>(
        &mut self, profile: SecurityProfile, op: &str, params: Value, broker: &OrbioNetworkBroker,
        access_token: Option<&str>, via_tor: bool, cancel: Option<(&AtomicBool, &Arc<Notify>)>, mut on_stage: F,
    ) -> Result<Value, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        if cancel.is_some_and(|(flag, _)| flag.load(Ordering::SeqCst)) { return Err(self.cancel_and_terminate(None)); }
        let cmd_id = self.next_cmd_id;
        self.next_cmd_id += 1;
        self.write_json_line(&json!({ "type": "cmd", "id": cmd_id, "op": op, "params": params }))?;

        loop {
            if cancel.is_some_and(|(flag, _)| flag.load(Ordering::SeqCst)) { return Err(self.cancel_and_terminate(Some(cmd_id))); }
            let mut stdout = self.stdout.take().ok_or_else(|| OrbioError::WorkerUnavailable("worker stdout closed".into()))?;
            let read_future = tokio::task::spawn_blocking(move || {
                let mut raw = Vec::new();
                let res = stdout.by_ref().take((MAX_IPC_LINE_BYTES as u64) + 1).read_until(b'\n', &mut raw);
                (stdout, raw, res)
            });
            let read_res_outer = self.race_cancel(cancel, Some(cmd_id), tokio::time::timeout(WORKER_IPC_READ_TIMEOUT, read_future)).await?;
            let (stdout, raw, read_res) = self.unwrap_read_timeout(read_res_outer)?;
            self.stdout = Some(stdout);
            if read_res? == 0 {
                #[cfg(target_os = "windows")]
                let exit_detail = match self.child.wait_timeout(Duration::from_millis(200)) {
                    Ok(Some(code)) => format!(" (exit 0x{code:08x})"),
                    _ => String::new(),
                };
                #[cfg(not(target_os = "windows"))]
                let exit_detail = "";
                let err_tail = self.stderr_contents();
                return Err(OrbioError::WorkerUnavailable(format!(
                    "Orbio Incognito worker exited unexpectedly.{exit_detail} {}", err_tail.trim(),
                )));
            }
            if raw.len() > MAX_IPC_LINE_BYTES {
                self.terminate();
                return Err(OrbioError::BrokerBlocked("Orbio worker IPC message exceeded 16 MiB limit.".into()));
            }
            let line = std::str::from_utf8(&raw).map_err(|_| OrbioError::WorkerUnavailable("worker emitted non-UTF-8 IPC".into()))?;
            let msg: Value = serde_json::from_str(line)
                .map_err(|e| OrbioError::WorkerUnavailable(format!("invalid worker JSON: {e}")))?;
            match msg.get("type").and_then(Value::as_str) {
                Some("stage") => {
                    if let Some(st) = msg.get("stage").and_then(Value::as_str).and_then(OrbioProgressStage::parse) { on_stage(st); }
                }
                Some("broker_http") => {
                    let req_id = msg.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let req: WorkerHttpRequest = serde_json::from_value(msg.clone())
                        .map_err(|e| OrbioError::BrokerBlocked(format!("bad broker_http: {e}")))?;
                    let exec_res = self
                        .race_cancel(cancel, None, broker.execute_worker_request(profile, &req, access_token, via_tor))
                        .await?;
                    let reply = match exec_res {
                        Ok(ok) => json!({ "type": "broker_http_reply", "id": req_id, "ok": ok }),
                        Err(err) => json!({
                            "type": "broker_http_reply", "id": req_id,
                            "error": { "code": err.code(), "message": err.to_string() },
                        }),
                    };
                    self.write_json_line(&reply)?;
                }
                Some("result") if msg.get("id").and_then(Value::as_u64) == Some(cmd_id) => {
                    if let Some(err) = msg.get("error") {
                        let code = err.get("code").and_then(Value::as_str).unwrap_or("worker_error");
                        let message = err.get("message").and_then(Value::as_str).unwrap_or("Orbio worker failed");
                        return Err(map_worker_error(code, message));
                    }
                    return Ok(msg.get("ok").cloned().unwrap_or(Value::Null));
                }
                _ => {}
            }
        }
    }

    pub fn terminate(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        #[cfg(not(target_os = "windows"))]
        let _ = self.child.wait();
    }
}

impl Drop for SandboxedOrbioWorker { fn drop(&mut self) { self.terminate(); } }

fn map_worker_error(code: &str, message: &str) -> OrbioError {
    let m = message.to_string();
    match code {
        "invalid_request" | "invalid_arguments" | "unsupported" | "capability_unsupported" => OrbioError::CapabilityUnsupported(m),
        "attestation_failed" | "verification_failed" | "receipt_invalid" | "receipt_failed"
            | "upstream_unverified" | "signature_mismatch" => OrbioError::VerificationFailed(m),
        "policy_outdated" | "unknown_measurement" => OrbioError::TrustPolicyOutdated(m),
        "orbio_broker_blocked" => OrbioError::BrokerBlocked(m),
        "orbio_tor_not_qualified" => OrbioError::TorNotQualified(m),
        _ => OrbioError::UpstreamError { status: 502, code: code.to_string(), message: m, retryable: false },
    }
}

/// Discovers a suitable pinned Node runtime (>= 22.15) and `workers/orbio-incognito/src/worker.mjs`.
pub fn locate_incognito_worker(data_dir: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let push_env = |list: &mut Vec<PathBuf>, var: &str| {
        if let Ok(v) = std::env::var(var) && !v.trim().is_empty() { list.push(PathBuf::from(v)); }
    };
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    let mut node_cands = Vec::new();
    push_env(&mut node_cands, "CLOAK_ORBIO_NODE_BIN");
    for pack in ["orbio_incognito", "anon_funds_ppv2"] {
        for root in ["runtime-packs", "packs"] {
            node_cands.push(data_dir.join(root).join(pack).join(node_name));
            node_cands.push(data_dir.join(root).join(pack).join("bin").join(node_name));
        }
        if let Some(ref d) = exe_dir {
            node_cands.push(d.join("../Resources").join(pack).join(node_name));
            node_cands.push(d.join(pack).join(node_name));
        }
    }
    if let Some(home) = crate::storage::user_home_dir() { node_cands.push(home.join(".local/bin").join(node_name)); }
    if let Ok(path_env) = std::env::var("PATH") {
        node_cands.extend(std::env::split_paths(&path_env).map(|d| d.join(node_name)));
    }
    let mut script_cands = Vec::new();
    push_env(&mut script_cands, "CLOAK_ORBIO_WORKER_SCRIPT");
    for root in ["runtime-packs", "packs"] {
        for rel in ["orbio_incognito/worker/src/worker.mjs", "orbio_incognito/src/worker.mjs"] {
            script_cands.push(data_dir.join(root).join(rel));
        }
    }
    if let Some(ref d) = exe_dir {
        for rel in [
            "../Resources/orbio_incognito/worker/src/worker.mjs", "../Resources/workers/orbio-incognito/src/worker.mjs",
            "orbio_incognito/worker/src/worker.mjs", "workers/orbio-incognito/src/worker.mjs",
        ] { script_cands.push(d.join(rel)); }
    }
    if let Ok(cwd) = std::env::current_dir() {
        script_cands.push(cwd.join("workers/orbio-incognito/src/worker.mjs"));
        script_cands.push(cwd.join("../workers/orbio-incognito/src/worker.mjs"));
    }
    (node_cands.into_iter().find(|p| p.is_file()), script_cands.into_iter().find(|p| p.is_file()))
}

#[cfg(any(target_os = "linux", test))]
fn build_orbio_linux_bwrap_args(node_bin: &Path, worker_script: &Path) -> Vec<String> {
    let mut args: Vec<String> = [
        "--unshare-net", "--unshare-pid", "--unshare-ipc", "--unshare-uts",
        "--die-with-parent", "--new-session", "--clearenv",
        "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin",
        "--setenv", "HOME", "/tmp", "--setenv", "TMPDIR", "/tmp", "--setenv", "NODE_NO_WARNINGS", "1",
        "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--chdir", "/tmp",
    ].into_iter().map(str::to_string).collect();
    for p in ["/usr", "/bin", "/lib", "/lib64", "/etc/ld.so.cache", "/etc/alternatives", "/etc/ssl", "/etc/ca-certificates"] {
        args.extend(["--ro-bind-try".into(), p.into(), p.into()]);
    }
    let mut extra_ro: Vec<PathBuf> = Vec::new();
    for src in [node_bin, worker_script] {
        // Bind the immediate directory (and worker root when `.../src/worker.mjs`) read-only, never host `/`.
        let mount_dir = if src == worker_script && src.parent().and_then(Path::file_name).is_some_and(|n| n == "src") {
            src.parent().and_then(Path::parent)
        } else {
            src.parent()
        };
        if let Some(dir) = mount_dir.filter(|d| !d.starts_with("/usr") && !d.starts_with("/bin") && *d != Path::new("/"))
            && !extra_ro.iter().any(|e| e == dir)
        {
            extra_ro.push(dir.to_path_buf());
        }
    }
    for dir in extra_ro {
        let s = dir.to_string_lossy().into_owned();
        args.extend(["--ro-bind".into(), s.clone(), s]);
    }
    args.extend(["--".into(), node_bin.to_string_lossy().into_owned(), worker_script.to_string_lossy().into_owned()]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orbio_linux_bwrap_never_exposes_host_root_and_isolates_namespaces() {
        let args = build_orbio_linux_bwrap_args(Path::new("/opt/cloak/node/bin/node"), Path::new("/opt/cloak/orbio/src/worker.mjs"));
        assert!(!args.windows(3).any(|w| w[0] == "--ro-bind" && w[1] == "/" && w[2] == "/"), "must never bind host /");
        for flag in ["--unshare-net", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--clearenv", "--die-with-parent", "--chdir", "--"] {
            assert!(args.iter().any(|a| a == flag), "missing {flag}");
        }
        assert!(args.windows(3).any(|w| w[0] == "--ro-bind" && w[1] == "/opt/cloak/orbio"));
        let sep = args.iter().position(|a| a == "--").unwrap();
        assert_eq!((args[sep + 1].as_str(), args[sep + 2].as_str()), ("/opt/cloak/node/bin/node", "/opt/cloak/orbio/src/worker.mjs"));
    }
}
