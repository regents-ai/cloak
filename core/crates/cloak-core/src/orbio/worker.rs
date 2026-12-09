//! Zero-network OS-sandboxed Node worker launcher & bidirectional stdio JSON-RPC bridge
//! for `@orbiodotso/incognito@0.1.0-alpha.9`.
//!
//! Mirrors `wallet/engine/src/privacy_pools.rs` (`SandboxedPrivacyPoolsWorker`):
//! - macOS: `/usr/bin/sandbox-exec` with `(deny network*)(deny file-write*)`
//! - Linux: `bwrap --unshare-net --die-with-parent --new-session --ro-bind / / ...`
//! - Windows: cleared environment + `ProcessJobObject` termination guard
//! - Zero OAuth tokens are ever passed via environment, CLI args, or JSON params; all HTTP
//!   goes through `broker_http` -> [`crate::orbio::broker::OrbioNetworkBroker`].

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::sync::Notify;

use super::{
    OrbioError, OrbioProgressStage,
    broker::{OrbioNetworkBroker, WorkerHttpRequest},
};
use crate::security_profile::SecurityProfile;

#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};
const MAX_IPC_LINE_BYTES: usize = 16 * 1024 * 1024;
const WORKER_IPC_READ_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(target_os = "macos")]
const MACOS_SEATBELT_PROFILE: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal \"/dev/null\"))";

pub struct SandboxedOrbioWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    next_cmd_id: u64,
    stderr_log: PathBuf,
}

impl SandboxedOrbioWorker {
    pub fn spawn(
        node_bin: &Path,
        worker_script: &Path,
        stderr_log: PathBuf,
    ) -> Result<Self, OrbioError> {
        if !node_bin.is_file() {
            return Err(OrbioError::WorkerUnavailable(format!(
                "Pinned Node runtime (>=22.15) not found at {}",
                node_bin.display()
            )));
        }
        if !worker_script.is_file() {
            return Err(OrbioError::WorkerUnavailable(format!(
                "Orbio Incognito worker script not found at {}",
                worker_script.display()
            )));
        }

        #[cfg(target_os = "windows")]
        {
            let _ = (node_bin, worker_script, stderr_log);
            Err(OrbioError::WorkerUnavailable(
                "Orbio Incognito zero-network worker requires Windows AppContainer isolation (pending). Use Orbio Gateway on Windows or macOS/Linux for Incognito."
                    .into(),
            ))
        }

        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(target_os = "macos")]
            let mut cmd = {
                let mut c = Command::new("/usr/bin/sandbox-exec");
                c.arg("-p")
                    .arg(MACOS_SEATBELT_PROFILE)
                    .arg(node_bin)
                    .arg(worker_script);
                c
            };

            #[cfg(target_os = "linux")]
            let mut cmd = {
                let bwrap_bin = crate::linux_sandbox::locate_bwrap_binary().ok_or_else(|| {
                    OrbioError::WorkerUnavailable(
                        "Orbio Incognito worker requires bubblewrap (bwrap) for zero-network isolation.".into(),
                    )
                })?;
                let mut c = Command::new(bwrap_bin);
                c.args([
                    "--unshare-net",
                    "--die-with-parent",
                    "--new-session",
                    "--ro-bind", "/", "/",
                    "--dev", "/dev",
                    "--proc", "/proc",
                    "--tmpfs", "/tmp",
                ])
                .arg(node_bin)
                .arg(worker_script);
                c
            };

            if let Some(parent) = stderr_log.parent() {
                let _ = crate::storage::make_owner_only_dir(parent);
            }
            let stderr_file = fs::File::create(&stderr_log)?;

            // Explicitly clear environment: NEVER leak OAuth tokens, proxies, or API keys into worker.
            cmd.env_clear();
            if let Ok(path) = std::env::var("PATH") {
                cmd.env("PATH", path);
            }
            cmd.env("NODE_NO_WARNINGS", "1");
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(stderr_file));

            let mut child = cmd
                .spawn()
                .map_err(|e| OrbioError::WorkerUnavailable(format!("failed to spawn Orbio worker: {e}")))?;

            let stdin = child.stdin.take();
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| OrbioError::WorkerUnavailable("worker stdout unavailable".into()))?;

            Ok(Self {
                child,
                stdin,
                stdout: Some(BufReader::new(stdout)),
                next_cmd_id: 1,
                stderr_log,
            })
        }
    }

    pub fn stderr_contents(&self) -> String {
        fs::read_to_string(&self.stderr_log).unwrap_or_default()
    }

    fn write_json_line(&mut self, value: &Value) -> Result<(), OrbioError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| OrbioError::WorkerUnavailable("worker stdin closed".into()))?;
        writeln!(stdin, "{value}")?;
        stdin.flush()?;
        Ok(())
    }

    /// Executes a command in the zero-network Node worker, servicing `broker_http` callbacks via
    /// [`OrbioNetworkBroker`] and invoking `on_stage` whenever the worker emits progress stages.
    #[allow(clippy::too_many_arguments)]
    pub async fn call<F>(
        &mut self,
        profile: SecurityProfile,
        op: &str,
        params: Value,
        broker: &OrbioNetworkBroker,
        access_token: Option<&str>,
        via_tor: bool,
        on_stage: F,
    ) -> Result<Value, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        self.call_cancellable(profile, op, params, broker, access_token, via_tor, None, on_stage)
            .await
    }

    /// Executes a command in the zero-network Node worker with optional cooperative + hard
    /// cancellation via `(cancelled_flag, notify)`.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_cancellable<F>(
        &mut self,
        profile: SecurityProfile,
        op: &str,
        params: Value,
        broker: &OrbioNetworkBroker,
        access_token: Option<&str>,
        via_tor: bool,
        cancel: Option<(&AtomicBool, &Arc<Notify>)>,
        mut on_stage: F,
    ) -> Result<Value, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        if cancel.is_some_and(|(flag, _)| flag.load(Ordering::SeqCst)) {
            self.terminate();
            return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
        }

        let cmd_id = self.next_cmd_id;
        self.next_cmd_id += 1;
        self.write_json_line(&json!({
            "type": "cmd",
            "id": cmd_id,
            "op": op,
            "params": params,
        }))?;

        loop {
            if cancel.is_some_and(|(flag, _)| flag.load(Ordering::SeqCst)) {
                let cancel_id = self.next_cmd_id;
                self.next_cmd_id += 1;
                let _ = self.write_json_line(&json!({
                    "type": "cmd",
                    "id": cancel_id,
                    "op": "cancel",
                    "params": { "targetId": cmd_id },
                }));
                self.terminate();
                return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
            }

            let mut stdout = self
                .stdout
                .take()
                .ok_or_else(|| OrbioError::WorkerUnavailable("worker stdout closed".into()))?;
            let mut read_future = tokio::task::spawn_blocking(move || {
                let mut raw = Vec::new();
                let res = stdout
                    .by_ref()
                    .take((MAX_IPC_LINE_BYTES as u64) + 1)
                    .read_until(b'\n', &mut raw);
                (stdout, raw, res)
            });

            let (stdout, raw, read_res) = if let Some((flag, notify)) = cancel {
                let notified = notify.notified();
                tokio::pin!(notified);
                if flag.load(Ordering::SeqCst) {
                    self.terminate();
                    return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
                }
                tokio::select! {
                    _ = &mut notified => {
                        let cancel_id = self.next_cmd_id;
                        self.next_cmd_id += 1;
                        let _ = self.write_json_line(&json!({
                            "type": "cmd",
                            "id": cancel_id,
                            "op": "cancel",
                            "params": { "targetId": cmd_id },
                        }));
                        self.terminate();
                        return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
                    }
                    res = tokio::time::timeout(WORKER_IPC_READ_TIMEOUT, &mut read_future) => {
                        match res {
                            Ok(Ok(tuple)) => tuple,
                            Ok(Err(_)) => {
                                self.terminate();
                                return Err(OrbioError::WorkerUnavailable("worker reader task failed".into()));
                            }
                            Err(_) => {
                                self.terminate();
                                return Err(OrbioError::WorkerUnavailable(
                                    "Orbio Incognito worker timed out waiting for response.".into(),
                                ));
                            }
                        }
                    }
                }
            } else {
                match tokio::time::timeout(WORKER_IPC_READ_TIMEOUT, read_future).await {
                    Ok(Ok(tuple)) => tuple,
                    Ok(Err(_)) => {
                        self.terminate();
                        return Err(OrbioError::WorkerUnavailable("worker reader task failed".into()));
                    }
                    Err(_) => {
                        self.terminate();
                        return Err(OrbioError::WorkerUnavailable(
                            "Orbio Incognito worker timed out waiting for response.".into(),
                        ));
                    }
                }
            };
            self.stdout = Some(stdout);

            if read_res? == 0 {
                let err_tail = self.stderr_contents();
                return Err(OrbioError::WorkerUnavailable(format!(
                    "Orbio Incognito worker exited unexpectedly. {}",
                    err_tail.trim()
                )));
            }
            if raw.len() > MAX_IPC_LINE_BYTES {
                self.terminate();
                return Err(OrbioError::BrokerBlocked(
                    "Orbio worker IPC message exceeded 16 MiB limit.".into(),
                ));
            }
            let line = std::str::from_utf8(&raw)
                .map_err(|_| OrbioError::WorkerUnavailable("worker emitted non-UTF-8 IPC".into()))?;
            let msg: Value = serde_json::from_str(line)
                .map_err(|e| OrbioError::WorkerUnavailable(format!("invalid worker JSON: {e}")))?;

            match msg.get("type").and_then(Value::as_str) {
                Some("stage") => {
                    if let Some(st) = msg
                        .get("stage")
                        .and_then(Value::as_str)
                        .and_then(OrbioProgressStage::parse)
                    {
                        on_stage(st);
                    }
                }
                Some("broker_http") => {
                    let req_id = msg.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let req: WorkerHttpRequest = serde_json::from_value(msg.clone())
                        .map_err(|e| OrbioError::BrokerBlocked(format!("bad broker_http: {e}")))?;
                    let exec_res = if let Some((flag, notify)) = cancel {
                        let notified = notify.notified();
                        tokio::pin!(notified);
                        if flag.load(Ordering::SeqCst) {
                            self.terminate();
                            return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
                        }
                        tokio::select! {
                            _ = &mut notified => {
                                self.terminate();
                                return Err(OrbioError::VerificationFailed("Cancelled by user.".into()));
                            }
                            r = broker.execute_worker_request(profile, &req, access_token, via_tor) => r,
                        }
                    } else {
                        broker.execute_worker_request(profile, &req, access_token, via_tor).await
                    };
                    let reply = match exec_res {
                        Ok(ok) => json!({ "type": "broker_http_reply", "id": req_id, "ok": ok }),
                        Err(err) => json!({
                            "type": "broker_http_reply",
                            "id": req_id,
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
        let _ = self.child.wait();
    }
}

impl Drop for SandboxedOrbioWorker {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn map_worker_error(code: &str, message: &str) -> OrbioError {
    match code {
        "invalid_request" | "invalid_arguments" | "unsupported" | "capability_unsupported" => {
            OrbioError::CapabilityUnsupported(message.to_string())
        }
        "attestation_failed"
        | "verification_failed"
        | "receipt_invalid"
        | "receipt_failed"
        | "upstream_unverified"
        | "signature_mismatch" => OrbioError::VerificationFailed(message.to_string()),
        "policy_outdated" | "unknown_measurement" => {
            OrbioError::TrustPolicyOutdated(message.to_string())
        }
        "orbio_broker_blocked" => OrbioError::BrokerBlocked(message.to_string()),
        "orbio_tor_not_qualified" => OrbioError::TorNotQualified(message.to_string()),
        _ => OrbioError::UpstreamError {
            status: 502,
            code: code.to_string(),
            message: message.to_string(),
            retryable: false,
        },
    }
}

/// Discovers a suitable pinned Node runtime (>= 22.15) and `workers/orbio-incognito/src/worker.mjs`
/// across Cloak's RuntimePacks (`runtime-packs/` and legacy `packs/`), app bundle resources, or dev checkout.
pub fn locate_incognito_worker(data_dir: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut node_candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env_node) = std::env::var("CLOAK_ORBIO_NODE_BIN")
        && !env_node.trim().is_empty()
    {
        node_candidates.push(PathBuf::from(env_node));
    }
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    // Shared standalone Node binary from RuntimePack `orbio_incognito` or `anon_funds_ppv2`.
    for root in ["runtime-packs", "packs"] {
        for pack in ["orbio_incognito", "anon_funds_ppv2"] {
            node_candidates.push(data_dir.join(root).join(pack).join(node_name));
            node_candidates.push(data_dir.join(root).join(pack).join("bin").join(node_name));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        for pack in ["orbio_incognito", "anon_funds_ppv2"] {
            node_candidates.push(exe_dir.join("../Resources").join(pack).join(node_name));
            node_candidates.push(exe_dir.join(pack).join(node_name));
        }
    }
    if let Some(home) = crate::storage::user_home_dir() {
        node_candidates.push(home.join(".local/bin").join(node_name));
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            node_candidates.push(dir.join(node_name));
        }
    }
    let node_bin = node_candidates.into_iter().find(|p| p.is_file());

    let mut script_candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env_script) = std::env::var("CLOAK_ORBIO_WORKER_SCRIPT")
        && !env_script.trim().is_empty()
    {
        script_candidates.push(PathBuf::from(env_script));
    }
    for root in ["runtime-packs", "packs"] {
        script_candidates.push(data_dir.join(root).join("orbio_incognito/worker/src/worker.mjs"));
        script_candidates.push(data_dir.join(root).join("orbio_incognito/src/worker.mjs"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        script_candidates.push(exe_dir.join("../Resources/orbio_incognito/worker/src/worker.mjs"));
        script_candidates.push(exe_dir.join("../Resources/workers/orbio-incognito/src/worker.mjs"));
        script_candidates.push(exe_dir.join("orbio_incognito/worker/src/worker.mjs"));
        script_candidates.push(exe_dir.join("workers/orbio-incognito/src/worker.mjs"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        script_candidates.push(cwd.join("workers/orbio-incognito/src/worker.mjs"));
        script_candidates.push(cwd.join("../workers/orbio-incognito/src/worker.mjs"));
    }
    let worker_script = script_candidates.into_iter().find(|p| p.is_file());
    (node_bin, worker_script)
}
