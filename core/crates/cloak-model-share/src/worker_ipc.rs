//! Owner-authenticated local IPC and confined launcher for `cloak-share-worker` (`D06`, `NET-02`, PRD §5.1–§5.2).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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
    /// Diagnostic confinement test: attempts to read `path` or write `write_probe_path` inside the confined worker.
    ProbeConfinement { nonce: String, job_id: String, read_probe_path: Option<PathBuf>, write_probe_path: Option<PathBuf> },
    /// Diagnostic unresponsiveness test: freezes IPC handling to prove external coordinator kill <= 2s.
    #[cfg(debug_assertions)]
    SimulateHang { nonce: String, job_id: String },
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
        read_blocked: bool,
        read_error: Option<String>,
        write_blocked: bool,
        write_error: Option<String>,
    },
    Error { code: String, message: String },
}

#[derive(Debug, Clone)]
pub struct WorkerLaunchConfig {
    pub worker_bin: PathBuf,
    pub job_id: String,
    pub runtime_dir: PathBuf,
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
    stream: tokio::net::UnixStream,
    socket_path: PathBuf,
    sbpl_profile_path: Option<PathBuf>,
}

/// Checks Unix peer credentials (`LOCAL_PEERCRED` on macOS, `SO_PEERCRED` on Linux) against our own UID.
#[cfg(unix)]
pub fn verify_unix_peer_uid(stream: &tokio::net::UnixStream) -> Result<(), WorkerIpcError> {
    let cred = stream.peer_cred().map_err(|e| WorkerIpcError::AuthFailed(format!("peer_cred failed: {e}")))?;
    let my_uid = unsafe { libc::geteuid() };
    if cred.uid() != my_uid {
        return Err(WorkerIpcError::AuthFailed(format!("peer UID {} != owner UID {my_uid}", cred.uid())));
    }
    Ok(())
}

/// Returns a short, owner-only `0700` IPC socket directory guaranteed to stay well under
/// macOS's 104-byte `sockaddr_un.sun_path` limit (`SM-11`), rejecting symlinks and foreign owners.
pub fn owner_only_ipc_runtime_dir() -> Result<PathBuf, WorkerIpcError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        let candidate = std::env::temp_dir().join(format!("cloak-sh-{uid}"));
        let dir = if candidate.to_string_lossy().len() <= 72 {
            candidate
        } else {
            PathBuf::from(format!("/tmp/cloak-sh-{uid}"))
        };
        if let Ok(meta) = std::fs::symlink_metadata(&dir) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(WorkerIpcError::Launch(format!("refusing unsafe IPC runtime dir '{}'", dir.display())));
            }
            if meta.uid() != uid {
                return Err(WorkerIpcError::AuthFailed(format!("IPC runtime dir '{}' owned by UID {} != {uid}", dir.display(), meta.uid())));
            }
        }
        cloak_core::storage::make_owner_only_dir(&dir).map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
        Ok(dir)
    }
    #[cfg(not(unix))]
    {
        Err(WorkerIpcError::SandboxUnavailable("Windows AppContainer worker IPC pending qualification".into()))
    }
}

/// Launches `cloak-share-worker` under OS confinement and completes the authenticated IPC handshake.
/// Fails closed if OS confinement is unavailable (ZERO unsandboxed fallback, PRD §5.2).
pub async fn launch_confined_worker(cfg: WorkerLaunchConfig) -> Result<WorkerClientHandle, WorkerIpcError> {
    let posture = probe_worker_sandbox_posture();
    if !posture.p2p_allowed() {
        return Err(WorkerIpcError::SandboxUnavailable(posture.detail));
    }
    let worker_bin = std::fs::canonicalize(&cfg.worker_bin).unwrap_or_else(|_| cfg.worker_bin.clone());
    // Ensure Unix domain socket path stays strictly below macOS 104-byte `SUN_LEN` (`SM-11`).
    let runtime_dir = if cfg.runtime_dir.to_string_lossy().len() + 24 > 96 {
        owner_only_ipc_runtime_dir()?
    } else {
        cloak_core::storage::make_owner_only_dir(&cfg.runtime_dir)
            .map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
        cfg.runtime_dir.clone()
    };

    let nonce = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let sock_name = format!("s-{}.sock", &nonce[..10]);
    let socket_path = runtime_dir.join(sock_name);
    let _ = std::fs::remove_file(&socket_path);

    let sandbox_cfg = SandboxConfig {
        writable_staging_dir: cfg.writable_staging_dir.clone(),
        readonly_seed_dir: cfg.readonly_seed_dir.clone(),
        ipc_socket_path: socket_path.clone(),
        worker_exe_path: worker_bin.clone(),
    };

    let (mut cmd, sbpl_profile_path) = {
        #[cfg(target_os = "macos")]
        {
            let profile = crate::sandbox::build_macos_seatbelt_profile(&sandbox_cfg);
            let ppath = runtime_dir.join(format!("s-{}.sb", &nonce[..10]));
            cloak_core::storage::write_owner_only_atomically(&ppath, profile.as_bytes())
                .map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.arg("-f").arg(&ppath).arg(&worker_bin);
            (c, Some(ppath))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = &sandbox_cfg;
            (Command::new(&worker_bin), None::<PathBuf>)
        }
    };

    cmd.arg("--ipc-socket").arg(&socket_path)
        .arg("--job-id").arg(&cfg.job_id)
        .env_clear()
        .env("CLOAK_WORKER_NONCE", &nonce)
        .stdin(Stdio::piped()) // Closing coordinator handle triggers EOF parent-death supervision.
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(st) = &cfg.writable_staging_dir { cmd.arg("--staging-dir").arg(st); }
    if let Some(sd) = &cfg.readonly_seed_dir { cmd.arg("--seed-dir").arg(sd); }

    let mut child = cmd.spawn().map_err(|e| WorkerIpcError::Launch(format!("spawn failed: {e}")))?;

    #[cfg(unix)]
    let stream = {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut connected = None;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(WorkerIpcError::Launch(format!("worker exited early: {status}")));
            }
            if socket_path.exists() && let Ok(s) = tokio::net::UnixStream::connect(&socket_path).await {
                connected = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let s = connected.ok_or_else(|| WorkerIpcError::Launch("timed out waiting for worker IPC socket".into()))?;
        verify_unix_peer_uid(&s)?;
        s
    };

    #[cfg(not(unix))]
    {
        let _ = (child.kill().await, sbpl_profile_path);
        Err(WorkerIpcError::SandboxUnavailable("Windows AppContainer worker IPC pending qualification".into()))
    }

    #[cfg(unix)]
    {
        let mut handle = WorkerClientHandle {
            worker_pid: child.id().unwrap_or(0),
            child,
            nonce: nonce.clone(),
            job_id: cfg.job_id.clone(),
            capabilities: crate::transport::RqbitTransport::capabilities(),
            sandbox: posture,
            stream,
            socket_path,
            sbpl_profile_path,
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
        self.stream.write_all(&line).await.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        let mut reader = BufReader::new(&mut self.stream);
        let mut resp_line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut resp_line))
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
        self.cleanup_files();
        if exited { Ok(t0.elapsed()) } else { Err(WorkerIpcError::StopTimeout) }
    }

    pub async fn force_stop(&mut self) -> Duration {
        let t0 = Instant::now();
        let _ = self.child.kill().await;
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        self.cleanup_files();
        t0.elapsed()
    }

    fn cleanup_files(&self) {
        let _ = std::fs::remove_file(&self.socket_path);
        if let Some(p) = &self.sbpl_profile_path { let _ = std::fs::remove_file(p); }
    }
}

impl Drop for WorkerClientHandle {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        self.cleanup_files();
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
