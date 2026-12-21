//! Pipe-based local IPC and confined launcher for `cloak-share-worker` (`D06`, `NET-02`, PRD §5.1–§5.2).
//!
//! Requests are JSON lines written to the worker's stdin; responses are JSON lines read from its
//! stdout. Each request carries the 256-bit launch nonce and the job ID. Closing stdin ends the worker.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use thiserror::Error;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[cfg(unix)]
use crate::sandbox::SandboxConfig;
use crate::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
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
    #[error("Timed out waiting for BitTorrent metadata.")]
    MagnetTimeout,
    #[error("worker stop timed out")]
    StopTimeout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum WorkerIpcRequest {
    Handshake { nonce: String, job_id: String },
    StartSession { nonce: String, job_id: String, spec: TransferSessionSpec },
    ResolveMagnetMetadata {
        nonce: String,
        job_id: String,
        magnet_uri: String,
        trackers: Vec<String>,
        allow_dht: bool,
        timeout_secs: u64,
    },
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
    MagnetMetadata { torrent_bytes_b64: String, infohash_v1: String },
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
    #[cfg(unix)]
    child: Child,
    #[cfg(windows)]
    child: Option<cloak_win_sandbox::ConfinedWinChild>,
    nonce: String,
    job_id: String,
    pub worker_pid: u32,
    pub capabilities: TransportCapabilities,
    pub sandbox: WorkerSandboxPosture,
    #[cfg(unix)]
    stdin: ChildStdin,
    #[cfg(unix)]
    stdout: BufReader<ChildStdout>,
    #[cfg(windows)]
    stdin: Option<std::fs::File>,
    #[cfg(windows)]
    stdout: Option<std::io::BufReader<std::fs::File>>,
    ipc_poisoned: bool,
}

#[cfg(any(unix, windows))]
async fn complete_worker_handshake(
    mut handle: WorkerClientHandle,
    nonce: String,
    job_id: String,
) -> Result<WorkerClientHandle, WorkerIpcError> {
    let ack = match handle.send_request(&WorkerIpcRequest::Handshake { nonce: nonce.clone(), job_id }).await {
        Ok(ack) => ack,
        Err(e) => {
            let _ = handle.force_stop().await;
            return Err(e);
        }
    };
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

/// Launches `cloak-share-worker` under OS confinement and completes the authenticated IPC handshake.
/// Fails closed if OS confinement is unavailable (ZERO unsandboxed fallback, PRD §5.2).
pub async fn launch_confined_worker(cfg: WorkerLaunchConfig) -> Result<WorkerClientHandle, WorkerIpcError> {
    let posture = probe_worker_sandbox_posture();
    if !posture.p2p_allowed() {
        return Err(WorkerIpcError::SandboxUnavailable(posture.detail));
    }
    cloak_core::storage::reject_symlink_path(&cfg.worker_bin)
        .map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
    cloak_core::verify_sidecar_before_spawn(&cfg.worker_bin)
        .map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cfg;
        Err(WorkerIpcError::SandboxUnavailable("OS worker confinement is not implemented on this platform".into()))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use cloak_win_sandbox::{
            AppContainerProfileId, AppContainerSpawnSpec, NetworkCapabilityPolicy, StdioPolicy,
            spawn_in_appcontainer, strip_verbatim_and_reject_unc,
        };
        if cfg.writable_staging_dir.is_some() && cfg.readonly_seed_dir.is_some() {
            return Err(WorkerIpcError::Launch("worker cannot mount staging and seed dirs together".into()));
        }
        let seed_mode = cfg.readonly_seed_dir.is_some();
        let nonce = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let clean_dir = |p: &Path| -> Result<PathBuf, WorkerIpcError> {
            let canon = std::fs::canonicalize(p).map_err(|e| WorkerIpcError::Launch(e.to_string()))?;
            strip_verbatim_and_reject_unc(&canon).map_err(|e| WorkerIpcError::Launch(e.to_string()))
        };
        let mut args = vec![OsString::from("--job-id"), OsString::from(&cfg.job_id)];
        let (mut ro_dirs, mut rw_dirs) = (Vec::new(), Vec::new());
        if let Some(st) = &cfg.writable_staging_dir {
            let clean = clean_dir(st)?;
            args.extend([OsString::from("--staging-dir"), clean.as_os_str().to_os_string()]);
            rw_dirs.push(clean);
        }
        if let Some(sd) = &cfg.readonly_seed_dir {
            let clean = clean_dir(sd)?;
            args.extend([OsString::from("--seed-dir"), clean.as_os_str().to_os_string()]);
            ro_dirs.push(clean);
        }
        let working_dir = rw_dirs.first().or_else(|| ro_dirs.first()).cloned()
            .or_else(|| cfg.worker_bin.parent().map(Path::to_path_buf))
            .ok_or_else(|| WorkerIpcError::Launch("worker working directory unavailable".into()))?;
        let mut child = spawn_in_appcontainer(&AppContainerSpawnSpec {
            profile: if seed_mode { AppContainerProfileId::ModelShareSeed } else { AppContainerProfileId::ModelShareDownload },
            network: if seed_mode { NetworkCapabilityPolicy::P2pClientAndServer } else { NetworkCapabilityPolicy::P2pOutboundOnly },
            stdio: StdioPolicy::PipedStdioNullStderr,
            executable: cfg.worker_bin,
            args,
            working_dir,
            env: vec![(OsString::from("CLOAK_WORKER_NONCE"), OsString::from(&nonce))],
            readonly_dirs: ro_dirs,
            readwrite_dirs: rw_dirs,
            max_active_processes: Some(1),
            max_job_memory_bytes: None,
            allow_dynamic_code: false,
        }).map_err(|e| WorkerIpcError::Launch(format!("AppContainer spawn failed: {e}")))?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            let _ = child.kill();
            return Err(WorkerIpcError::Launch("worker pipes unavailable".into()));
        };
        let handle = WorkerClientHandle {
            worker_pid: child.pid(), child: Some(child), nonce: nonce.clone(), job_id: cfg.job_id.clone(),
            capabilities: crate::transport::RqbitTransport::capabilities(), sandbox: posture,
            stdin: Some(stdin), stdout: Some(std::io::BufReader::new(stdout)), ipc_poisoned: false,
        };
        complete_worker_handshake(handle, nonce, cfg.job_id).await
    }
    #[cfg(unix)]
    {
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
                let _ = (&sandbox_cfg, &worker_bin, &nonce);
                return Err(WorkerIpcError::SandboxUnavailable("OS worker confinement is not implemented on this Unix target".into()));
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
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill().await;
            return Err(WorkerIpcError::Launch("worker pipes unavailable".into()));
        };
        let handle = WorkerClientHandle {
            worker_pid: child.id().unwrap_or(0),
            child,
            nonce: nonce.clone(),
            job_id: cfg.job_id.clone(),
            capabilities: crate::transport::RqbitTransport::capabilities(),
            sandbox: posture,
            stdin,
            stdout: BufReader::new(stdout),
            ipc_poisoned: false,
        };
        complete_worker_handshake(handle, nonce, cfg.job_id).await
    }
}

pub type ConfinedWorkerClient = WorkerClientHandle;

impl WorkerClientHandle {
    pub async fn resolve_magnet_metadata(
        &mut self,
        magnet_uri: String,
        trackers: Vec<String>,
        allow_dht: bool,
        timeout_secs: u64,
    ) -> Result<(Vec<u8>, String), WorkerIpcError> {
        let request = WorkerIpcRequest::ResolveMagnetMetadata {
            nonce: self.nonce.clone(),
            job_id: self.job_id.clone(),
            magnet_uri,
            trackers,
            allow_dht,
            timeout_secs: timeout_secs.clamp(5, 60),
        };
        match self.send_request(&request).await? {
            WorkerIpcResponse::MagnetMetadata { torrent_bytes_b64, infohash_v1 } => {
                let bytes = STANDARD.decode(torrent_bytes_b64).map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
                if bytes.is_empty() || bytes.len() > crate::transport::MAX_MAGNET_BYTES {
                    return Err(WorkerIpcError::Protocol("Invalid BitTorrent metadata size.".into()));
                }
                Ok((bytes, infohash_v1))
            }
            WorkerIpcResponse::Error { code, .. } if code == "magnet_timeout" => Err(WorkerIpcError::MagnetTimeout),
            WorkerIpcResponse::Error { message, .. } => Err(WorkerIpcError::Protocol(message)),
            _ => Err(WorkerIpcError::Protocol("Unexpected BitTorrent metadata reply.".into())),
        }
    }

    pub fn nonce(&self) -> &str { &self.nonce }
    pub fn job_id(&self) -> &str { &self.job_id }

    #[cfg(any(unix, windows))]
    pub async fn send_request(&mut self, req: &WorkerIpcRequest) -> Result<WorkerIpcResponse, WorkerIpcError> {
        if self.ipc_poisoned {
            return Err(WorkerIpcError::Protocol("worker IPC stream poisoned after previous timeout".into()));
        }
        let mut line = serde_json::to_vec(req).map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
        line.push(b'\n');
        // `StartSession` opens/allocates files on slow external HFS+/exFAT/SMB volumes; allow 30s
        // while `unless_stopped` still abandons immediately on Stop or SecurityProfile revocation.
        let timeout_dur = match req {
            WorkerIpcRequest::StartSession { .. } => Duration::from_secs(30),
            WorkerIpcRequest::ResolveMagnetMetadata { timeout_secs, .. } => Duration::from_secs((*timeout_secs).clamp(5, 60) + 10),
            _ => Duration::from_secs(10),
        };
        // One base64-encoded metadata response plus its JSON envelope.
        const RESPONSE_LIMIT: u64 = (crate::transport::MAX_MAGNET_BYTES.div_ceil(3) * 4 + 1024) as u64;
        #[cfg(unix)]
        let (n, resp_line) = {
            self.stdin.write_all(&line).await.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
            self.stdin.flush().await.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
            let mut resp_line = String::new();
            let mut reader = (&mut self.stdout).take(RESPONSE_LIMIT);
            let n = match tokio::time::timeout(timeout_dur, reader.read_line(&mut resp_line)).await {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    self.ipc_poisoned = true;
                    return Err(WorkerIpcError::Protocol(e.to_string()));
                }
                Err(_) => {
                    // Prevent stale/partial response framing desync on subsequent calls (matches Windows).
                    self.ipc_poisoned = true;
                    self.force_stop().await;
                    return Err(WorkerIpcError::Protocol("IPC response timeout".into()));
                }
            };
            (n, resp_line)
        };
        #[cfg(windows)]
        let (n, resp_line) = {
            use std::io::{BufRead as _, Read as _, Write as _};
            let stdin = self.stdin.as_mut().ok_or_else(|| WorkerIpcError::Protocol("worker stdin closed".into()))?;
            stdin.write_all(&line).and_then(|()| stdin.flush()).map_err(|e| WorkerIpcError::Protocol(e.to_string()))?;
            let mut stdout = self.stdout.take().ok_or_else(|| WorkerIpcError::Protocol("worker stdout closed".into()))?;
            let read_task = tokio::task::spawn_blocking(move || {
                let mut resp_line = String::new();
                let res = (&mut stdout).take(RESPONSE_LIMIT).read_line(&mut resp_line);
                (stdout, resp_line, res)
            });
            let (stdout, resp_line, read_res) = match tokio::time::timeout(timeout_dur, read_task).await {
                Ok(Ok(tuple)) => tuple,
                Ok(Err(_)) => {
                    self.ipc_poisoned = true;
                    self.force_stop().await;
                    return Err(WorkerIpcError::Protocol("worker IPC reader failed".into()));
                }
                Err(_) => {
                    self.ipc_poisoned = true;
                    self.force_stop().await;
                    return Err(WorkerIpcError::Protocol("IPC response timeout".into()));
                }
            };
            self.stdout = Some(stdout);
            (read_res.map_err(|e| WorkerIpcError::Protocol(e.to_string()))?, resp_line)
        };
        if n == 0 || !resp_line.ends_with('\n') {
            self.ipc_poisoned = true;
            return Err(WorkerIpcError::Protocol("Incomplete or oversized worker response.".into()));
        }
        serde_json::from_str(&resp_line).map_err(|e| WorkerIpcError::Protocol(e.to_string()))
    }

    #[cfg(not(any(unix, windows)))]
    pub async fn send_request(&mut self, _req: &WorkerIpcRequest) -> Result<WorkerIpcResponse, WorkerIpcError> {
        Err(WorkerIpcError::SandboxUnavailable("OS worker IPC not supported on this platform".into()))
    }

    /// Graceful stop with a hard external kill, bounded to about 2.25 s even if the worker hangs (`NET-02`).
    /// Errs with `StopTimeout` when the worker could not be confirmed exited after the kill.
    pub async fn stop_bounded(mut self) -> Result<Duration, WorkerIpcError> {
        let t0 = Instant::now();
        if !self.ipc_poisoned {
            let _ = tokio::time::timeout(
                Duration::from_millis(750),
                self.send_request(&WorkerIpcRequest::Stop { nonce: self.nonce.clone(), job_id: self.job_id.clone() }),
            ).await;
        }
        // Close stdin so the worker's dedicated EOF supervisor thread exits immediately if the async loop is blocked.
        #[cfg(unix)]
        let exited = {
            let _ = self.stdin.shutdown().await;
            match tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await {
                Ok(Ok(_)) => true,
                _ => matches!(tokio::time::timeout(Duration::from_millis(1000), self.child.kill()).await, Ok(Ok(()))),
            }
        };
        #[cfg(windows)]
        let exited = {
            drop(self.stdin.take());
            if let Some(mut child) = self.child.take() {
                matches!(
                    tokio::time::timeout(
                        Duration::from_millis(1400),
                        tokio::task::spawn_blocking(move || {
                            if matches!(child.wait_timeout(Duration::from_millis(500)), Ok(Some(_))) {
                                return true;
                            }
                            let _ = child.kill();
                            matches!(child.try_wait(), Ok(Some(_)))
                        }),
                    ).await,
                    Ok(Ok(true))
                )
            } else {
                true
            }
        };
        #[cfg(not(any(unix, windows)))]
        let exited = true;
        if exited { Ok(t0.elapsed()) } else { Err(WorkerIpcError::StopTimeout) }
    }

    pub async fn force_stop(&mut self) -> Duration {
        let t0 = Instant::now();
        #[cfg(unix)]
        {
            let _ = self.child.kill().await;
            let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        }
        #[cfg(windows)]
        {
            drop(self.stdin.take());
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
            }
        }
        t0.elapsed()
    }
}

impl Drop for WorkerClientHandle {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = self.child.start_kill();
        #[cfg(windows)]
        {
            drop(self.stdin.take());
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// Relative install directories searched beside `current_exe()` for `cloak-share-worker`.
pub fn share_worker_install_dirs(target_os: &str) -> &'static [&'static str] {
    match target_os {
        "macos" => &["../Helpers", "."],
        "windows" => &["binaries", ".", "helpers"],
        _ => &[".", "helpers", "../lib/regents-cloak", "../lib/Regents Cloak"],
    }
}

/// Locates `cloak-share-worker` using Cloak's signed sidecar integrity resolver (`P0-4`).
pub fn resolve_share_worker_binary(exe_path: Option<&Path>) -> Option<PathBuf> {
    let bin_names: &[&str] = if cfg!(windows) { &["cloak-share-worker.exe"] } else { &["cloak-share-worker"] };
    let install_dirs = share_worker_install_dirs(std::env::consts::OS);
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
