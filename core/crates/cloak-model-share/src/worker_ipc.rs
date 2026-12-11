//! Pipe-based local IPC and confined launcher for `cloak-share-worker` (`D06`, `NET-02`, PRD §5.1–§5.2).
//!
//! Requests are JSON lines written to the worker's stdin; responses are JSON lines read from its
//! stdout. Each request carries the 256-bit launch nonce and the job ID. Closing stdin ends the worker.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::process::{ChildStdin, ChildStdout};
use tokio::process::{Child, Command};

use crate::sandbox::{SandboxConfig, WorkerSandboxPosture, probe_worker_sandbox_posture};
use crate::transport::{TorrentTransferStats, TransferSessionSpec, TransportCapabilities};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkerIpcError {
    #[error("sandbox confinement unavailable on this platform: {0}")]
    SandboxUnavailable(String),
    #[error("worker launch failed: {0}")]
    Launch(String),
    #[error("worker IPC authentication failed: {0}")]
    AuthFailed(String),
    #[error("worker IPC protocol error: {0}")]
    Protocol(String),
    #[error("worker stop timed out")]
    StopTimeout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum WorkerIpcRequest {
    Handshake { nonce: String, job_id: String },
    StartSession { nonce: String, job_id: String, spec: TransferSessionSpec },
    Stats { nonce: String, job_id: String },
    Stop { nonce: String, job_id: String },
    /// Diagnostic break-out test run inside the confined worker: reads `read_probe_path`, overwrites
    /// `write_probe_path`, changes the read probe's permissions, starts `exec_probe_path`, sends signal 0
    /// to `signal_probe_pid`, creates a UNIX socket, binds TCP `127.0.0.1:0` and `127.0.0.1:bind_probe_port`,
    /// listens on a never-bound TCP socket, creates a UNIX datagram pair, and resolves each host.
    ProbeConfinement {
        nonce: String,
        job_id: String,
        read_probe_path: PathBuf,
        write_probe_path: PathBuf,
        exec_probe_path: PathBuf,
        signal_probe_pid: u32,
        bind_probe_port: u16,
        resolve_hosts: Vec<String>,
    },
    /// Diagnostic unresponsiveness test: freezes IPC handling to prove external coordinator kill <= 2s.
    #[cfg(debug_assertions)]
    SimulateHang { nonce: String, job_id: String },
}

/// Result of one attempted action inside the confined worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeOutcome {
    pub blocked: bool,
    pub error: Option<String>,
}

/// Result of resolving one host name inside the confined worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLookup {
    pub host: String,
    pub resolved: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkerIpcResponse {
    HandshakeAck {
        nonce: String,
        job_id: String,
        worker_pid: u32,
        capabilities: TransportCapabilities,
        sandbox: WorkerSandboxPosture,
    },
    SessionStarted { stats: TorrentTransferStats },
    Stats { stats: Option<TorrentTransferStats> },
    Stopped { elapsed_ms: u64 },
    ConfinementProbeResult {
        read: ProbeOutcome,
        write: ProbeOutcome,
        permission_change: ProbeOutcome,
        program_start: ProbeOutcome,
        signal: ProbeOutcome,
        unix_socket: ProbeOutcome,
        tcp_bind_any_port: ProbeOutcome,
        tcp_bind_fixed_port: ProbeOutcome,
        tcp_listen_unbound: ProbeOutcome,
        unix_datagram_pair: ProbeOutcome,
        lookups: Vec<HostLookup>,
    },
    Error { code: String, message: String },
}

#[derive(Debug, Clone)]
pub struct WorkerLaunchConfig {
    pub worker_bin: PathBuf,
    pub job_id: String,
    pub writable_staging_dir: Option<PathBuf>,
    pub readonly_seed_dir: Option<PathBuf>,
}

pub struct WorkerClientHandle {
    child: Child,
    nonce: String,
    job_id: String,
    pub worker_pid: u32,
    pub capabilities: TransportCapabilities,
    pub sandbox: WorkerSandboxPosture,
    #[cfg(unix)]
    stdin: ChildStdin,
    #[cfg(unix)]
    stdout: BufReader<ChildStdout>,
}

/// Launches `cloak-share-worker` under OS confinement and completes the authenticated IPC handshake.
/// Fails closed if OS confinement is unavailable (ZERO unsandboxed fallback, PRD §5.2).
pub async fn launch_confined_worker(cfg: WorkerLaunchConfig) -> Result<WorkerClientHandle, WorkerIpcError> {
    let posture = probe_worker_sandbox_posture();
    if !posture.p2p_allowed() {
        return Err(WorkerIpcError::SandboxUnavailable(posture.detail));
    }
    let worker_bin = std::fs::canonicalize(&cfg.worker_bin).unwrap_or_else(|_| cfg.worker_bin.clone());
    let nonce = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());

    let sandbox_cfg = SandboxConfig {
        writable_staging_dir: cfg.writable_staging_dir.clone(),
        readonly_seed_dir: cfg.readonly_seed_dir.clone(),
        worker_exe_path: worker_bin.clone(),
    };

    let mut cmd = {
        #[cfg(target_os = "macos")]
        {
            let profile = crate::sandbox::build_macos_seatbelt_profile(&sandbox_cfg);
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.arg("-p").arg(profile).arg(&worker_bin);
            c
        }
        #[cfg(target_os = "linux")]
        {
            let confinement = crate::linux_confine::LinuxConfinement::build(&sandbox_cfg)
                .map_err(|e| WorkerIpcError::SandboxUnavailable(e.to_string()))?;
            let mut c = Command::new(&worker_bin);
            // SAFETY: `apply_in_child` is async-signal-safe (raw syscalls on data built before fork).
            unsafe { c.pre_exec(move || confinement.apply_in_child()) };
            c
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = &sandbox_cfg;
            Command::new(&worker_bin)
        }
    };

    cmd.arg("--job-id").arg(&cfg.job_id)
        .env_clear()
        .env("CLOAK_WORKER_NONCE", &nonce)
        .stdin(Stdio::piped()) // Requests in; closing it ends the worker (parent-death supervision).
        .stdout(Stdio::piped()) // Responses out.
        .stderr(Stdio::null());
    if let Some(st) = &cfg.writable_staging_dir { cmd.arg("--staging-dir").arg(st); }
    if let Some(sd) = &cfg.readonly_seed_dir { cmd.arg("--seed-dir").arg(sd); }

    let mut child = cmd.spawn().map_err(|e| WorkerIpcError::Launch(format!("spawn failed: {e}")))?;

    #[cfg(not(unix))]
    {
        let _ = child.kill().await;
        Err(WorkerIpcError::SandboxUnavailable("Windows AppContainer worker IPC pending qualification".into()))
    }

    #[cfg(unix)]
    {
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill().await;
            return Err(WorkerIpcError::Launch("worker pipes unavailable".into()));
        };
        let mut handle = WorkerClientHandle {
            worker_pid: child.id().unwrap_or(0),
            child,
            nonce: nonce.clone(),
            job_id: cfg.job_id.clone(),
            capabilities: crate::transport::RqbitTransport::capabilities(),
            sandbox: posture,
            stdin,
            stdout: BufReader::new(stdout),
        };
        let ack = handle.send_request(&WorkerIpcRequest::Handshake { nonce: nonce.clone(), job_id: cfg.job_id }).await?;
        match ack {
            WorkerIpcResponse::HandshakeAck { nonce: ack_n, job_id: ack_j, worker_pid, capabilities, sandbox } => {
                if ack_n != nonce || ack_j != handle.job_id {
                    let _ = handle.force_stop().await;
                    return Err(WorkerIpcError::AuthFailed("handshake nonce/job mismatch".into()));
                }
                if !capabilities.disable_upload_compiled || !sandbox.sandbox_enforced {
                    let _ = handle.force_stop().await;
                    return Err(WorkerIpcError::SandboxUnavailable("worker failed capability or confinement check".into()));
                }
                handle.worker_pid = worker_pid;
                handle.capabilities = capabilities;
                handle.sandbox = sandbox;
                Ok(handle)
            }
            WorkerIpcResponse::Error { code, message } => {
                let _ = handle.force_stop().await;
                Err(WorkerIpcError::AuthFailed(format!("{code}: {message}")))
            }
            _ => {
                let _ = handle.force_stop().await;
                Err(WorkerIpcError::Protocol("unexpected handshake response".into()))
            }
        }
    }
}

impl WorkerClientHandle {
    pub fn nonce(&self) -> &str { &self.nonce }
    pub fn job_id(&self) -> &str { &self.job_id }

    #[cfg(unix)]
    pub async fn send_request(&mut self, req: &WorkerIpcRequest) -> Result<WorkerIpcResponse, WorkerIpcError> {
        let mut line = serde_json::to_vec(req).map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        line.push(b'\n');
        self.stdin.write_all(&line).await.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        self.stdin.flush().await.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        let mut resp_line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(5), self.stdout.read_line(&mut resp_line))
            .await
            .map_err(|_| WorkerIpcError::Protocol("IPC response timeout".into()))?
            .map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        if n == 0 { return Err(WorkerIpcError::Protocol("worker closed IPC".into())); }
        serde_json::from_str(&resp_line).map_err(|e| WorkerIpcError::Protocol(e.to_string()))
    }

    #[cfg(not(unix))]
    pub async fn send_request(&mut self, _req: &WorkerIpcRequest) -> Result<WorkerIpcResponse, WorkerIpcError> {
        Err(WorkerIpcError::SandboxUnavailable("Windows AppContainer worker IPC pending qualification".into()))
    }

    /// Graceful stop with a hard external kill, bounded to about 2.25 s even if the worker hangs (`NET-02`).
    /// Errs with `StopTimeout` when the worker could not be confirmed exited after the kill.
    pub async fn stop_bounded(mut self) -> Result<Duration, WorkerIpcError> {
        let t0 = Instant::now();
        let _ = tokio::time::timeout(
            Duration::from_millis(750),
            self.send_request(&WorkerIpcRequest::Stop { nonce: self.nonce.clone(), job_id: self.job_id.clone() }),
        ).await;
        let exited = match tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await {
            Ok(Ok(_)) => true,
            _ => matches!(tokio::time::timeout(Duration::from_millis(1000), self.child.kill()).await, Ok(Ok(()))),
        };
        if exited { Ok(t0.elapsed()) } else { Err(WorkerIpcError::StopTimeout) }
    }

    pub async fn force_stop(&mut self) -> Duration {
        let t0 = Instant::now();
        let _ = self.child.kill().await;
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        t0.elapsed()
    }
}

impl Drop for WorkerClientHandle {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Locates `cloak-share-worker` using Cloak's signed sidecar integrity resolver (`P0-4`).
pub fn resolve_share_worker_binary(exe_path: Option<&Path>) -> Option<PathBuf> {
    let bin_names: &[&str] = if cfg!(windows) { &["cloak-share-worker.exe"] } else { &["cloak-share-worker"] };
    let install_dirs: &[&str] = if cfg!(target_os = "macos") { &["../Helpers", "."] } else { &[".", "helpers"] };
    let dev_dirs: &[&str] = &["target/debug", "target/release", "core/target/debug", "core/target/release"];
    cloak_core::resolve_sidecar_path(
        exe_path,
        cloak_core::env_override_binary("CLOAK_SHARE_WORKER_BIN").as_deref(),
        std::env::current_dir().ok().as_deref(),
        None,
        bin_names,
        install_dirs,
        dev_dirs,
        false,
        !cfg!(debug_assertions),
    )
}
