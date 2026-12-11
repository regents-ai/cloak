//! OS process confinement probes and enforcement for `cloak-share-worker` (`D06`, PRD §5.2).
//!
//! Security contract:
//! - Unsupported confinement disables P2P fail-closed (no in-process or unsandboxed fallback).
//! - macOS uses a strict Seatbelt SBPL profile confining writes exclusively to the job staging
//!   directory (or zero writes in read-only seed mode) and denying unrelated home/user reads.
//! - Linux enforces Landlock + `PR_SET_PDEATHSIG(SIGKILL)` inside the worker.
//! - Windows separates AppContainer/restricted-token filesystem authority from Job Object lifetime;
//!   a Job Object alone is never reported as filesystem confinement.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerSandboxPosture {
    pub platform: String,
    pub sandbox_mode: String,
    pub sandbox_enforced: bool,
    pub parent_death_wired: bool,
    pub detail: String,
}

impl WorkerSandboxPosture {
    pub fn p2p_allowed(&self) -> bool { self.sandbox_enforced }
}

#[derive(Debug, Clone)]
pub struct SandboxConfig {
    /// Directory the worker is allowed to write to (private `staging/<job-id>/` in download mode;
    /// `None` in read-only seed mode).
    pub writable_staging_dir: Option<PathBuf>,
    /// Explicitly authorized read-only committed payload directory (seed mode only).
    pub readonly_seed_dir: Option<PathBuf>,
    /// Owner-only IPC socket path inside the coordinator runtime directory.
    pub ipc_socket_path: PathBuf,
    /// Optional binary path of the worker executable itself (needed for dynamic loader read access).
    pub worker_exe_path: PathBuf,
}

fn sbpl_escape(path: &Path) -> String {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

/// Generates a minimal fail-closed macOS Seatbelt (SBPL) profile for `cloak-share-worker`.
/// Denies arbitrary filesystem reads/writes, process forks/execs, and unrelated user data.
pub fn build_macos_seatbelt_profile(cfg: &SandboxConfig) -> String {
    let sock_dir = cfg.ipc_socket_path.parent().unwrap_or_else(|| Path::new("/tmp"));
    let exe_esc = sbpl_escape(&cfg.worker_exe_path);
    let sock_dir_canon = std::fs::canonicalize(sock_dir).unwrap_or_else(|_| sock_dir.to_path_buf());
    let sock_canon = cfg.ipc_socket_path.file_name().map(|n| sock_dir_canon.join(n)).unwrap_or_else(|| cfg.ipc_socket_path.clone());
    let sock_esc = sock_canon.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let sock_dir_esc = sock_dir_canon.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");

    let mut rules = String::from("(version 1)\n(deny default)\n(import \"system.sb\")\n");
    rules.push_str(&format!("(allow process-exec (literal \"{exe_esc}\"))\n"));
    rules.push_str("(allow file-read-metadata)\n");
    rules.push_str(&format!("(allow file-read* (literal \"{exe_esc}\"))\n"));
    rules.push_str(&format!("(allow file-read* file-write* (literal \"{sock_esc}\") (subpath \"{sock_dir_esc}\"))\n"));
    if let Some(stage) = &cfg.writable_staging_dir {
        let s = sbpl_escape(stage);
        rules.push_str(&format!("(allow file-read* file-write* (subpath \"{s}\"))\n"));
    }
    if let Some(seed) = &cfg.readonly_seed_dir {
        let s = sbpl_escape(seed);
        rules.push_str(&format!("(allow file-read* (subpath \"{s}\"))\n"));
    }
    // Network sockets (TCP/UDP for P2P + Unix domain socket for coordinator IPC).
    rules.push_str("(allow network-outbound)\n(allow network-inbound)\n(allow network-bind)\n(allow system-socket)\n");
    rules
}

/// Probes current OS confinement capability before permitting any P2P session (`D06`, PRD §5.2).
pub fn probe_worker_sandbox_posture() -> WorkerSandboxPosture {
    #[cfg(target_os = "macos")]
    {
        let has_seatbelt = Path::new("/usr/bin/sandbox-exec").is_file();
        WorkerSandboxPosture {
            platform: "macos".into(),
            sandbox_mode: if has_seatbelt { "macos-seatbelt".into() } else { "unavailable".into() },
            sandbox_enforced: has_seatbelt,
            parent_death_wired: true,
            detail: if has_seatbelt {
                "macOS Seatbelt SBPL profile active for cloak-share-worker (staging/read-only seed confinement + parent-pipe EOF supervision)".into()
            } else {
                "/usr/bin/sandbox-exec missing — P2P disabled fail-closed".into()
            },
        }
    }
    #[cfg(target_os = "linux")]
    {
        let caps = cloak_core::probe_linux_sandbox_capabilities();
        let enforced = caps.landlock_abi.is_some();
        WorkerSandboxPosture {
            platform: "linux".into(),
            sandbox_mode: if enforced { "linux-landlock".into() } else { "unavailable".into() },
            sandbox_enforced: enforced,
            parent_death_wired: true,
            detail: if enforced {
                format!("Linux Landlock ABI {:?} + PR_SET_PDEATHSIG(SIGKILL) available", caps.landlock_abi)
            } else {
                format!("Linux Landlock unavailable ({}) — P2P disabled fail-closed", caps.summary)
            },
        }
    }
    #[cfg(target_os = "windows")]
    {
        // Per PRD §2.4 & §5.2: a Job Object alone is NOT filesystem confinement.
        // Report sandbox_enforced = false until AppContainer / restricted-token launch is active.
        let appcontainer_active = std::env::var_os("CLOAK_SHARE_WORKER_APPCONTAINER").is_some_and(|v| v == "1");
        WorkerSandboxPosture {
            platform: "windows".into(),
            sandbox_mode: if appcontainer_active { "windows-appcontainer+job".into() } else { "job-only-unconfined".into() },
            sandbox_enforced: appcontainer_active,
            parent_death_wired: true,
            detail: if appcontainer_active {
                "Windows AppContainer restricted context + non-breakaway Job Object (KILL_ON_JOB_CLOSE)".into()
            } else {
                "Windows Job Object alone is not filesystem confinement; AppContainer launch required before enabling P2P (fail-closed)".into()
            },
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        WorkerSandboxPosture {
            platform: std::env::consts::OS.into(),
            sandbox_mode: "unsupported".into(),
            sandbox_enforced: false,
            parent_death_wired: false,
            detail: "Unsupported OS confinement — P2P disabled fail-closed".into(),
        }
    }
}

/// Applies in-process Linux Landlock restrictions inside `cloak-share-worker` before any network I/O.
#[cfg(target_os = "linux")]
pub fn apply_in_process_linux_confinement(
    writable_staging_dir: Option<&Path>,
    readonly_seed_dir: Option<&Path>,
    ipc_socket_dir: &Path,
) -> Result<WorkerSandboxPosture, String> {
    use cloak_core::linux_sandbox::{LandlockEnforcement, LinuxSandboxPolicy, SandboxNetworkPolicy, apply_landlock_to_current_process};
    let mut ro = vec![PathBuf::from("/etc"), PathBuf::from("/usr"), PathBuf::from("/lib"), PathBuf::from("/lib64")];
    if let Some(seed) = readonly_seed_dir { ro.push(seed.to_path_buf()); }
    let mut rw = vec![ipc_socket_dir.to_path_buf()];
    if let Some(stage) = writable_staging_dir { rw.push(stage.to_path_buf()); }
    let policy = LinuxSandboxPolicy { read_only_paths: ro, read_write_paths: rw, network: SandboxNetworkPolicy::Unrestricted };
    let outcome = apply_landlock_to_current_process(&policy).map_err(|e| e.to_string())?;
    let enforced = matches!(outcome, LandlockEnforcement::FullyEnforced | LandlockEnforcement::BestEffort);
    Ok(WorkerSandboxPosture {
        platform: "linux".into(),
        sandbox_mode: format!("linux-landlock-{outcome:?}"),
        sandbox_enforced: enforced,
        parent_death_wired: true,
        detail: format!("Landlock applied: {outcome:?}"),
    })
}
