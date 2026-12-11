//! OS process confinement probes and enforcement for `cloak-share-worker` (`D06`, PRD §5.2).
//!
//! Security contract:
//! - Unsupported confinement disables P2P fail-closed (no in-process or unsandboxed fallback).
//! - The launcher talks to the worker only over the worker's stdin/stdout pipes; the worker opens no
//!   control socket of its own. Closing stdin ends the worker (parent-death supervision).
//! - macOS uses a strict Seatbelt SBPL profile, passed inline to `sandbox-exec -p`, confining writes
//!   exclusively to the job staging directory (or zero writes in read-only seed mode) and denying
//!   unrelated home/user reads.
//! - Linux confinement is applied by the launcher between `fork` and `exec` (`linux_confine`): Landlock
//!   ABI v4 limits the filesystem to the worker binary, the ELF loader, read-only system libraries,
//!   resolver files and CA bundle, and the job folder, and allows TCP bind only to a kernel-assigned
//!   port in seed mode; a seccomp filter refuses UNIX and other non-IP sockets, socket pairs other
//!   than stream pairs, `listen`/`accept` in download mode, process creation, signals to other
//!   processes, SysV/POSIX IPC, keyrings, memory-only files, io_uring, and permission, owner, extended
//!   attribute and timestamp changes. Before starting any thread the worker also refuses `execve` and
//!   checks that it is confined, so a worker started outside the launcher does not serve. A kernel
//!   without Landlock ABI v4 (Linux 6.7) reports P2P off and the launcher refuses to start the worker.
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
    /// Canonical path of the worker executable itself (the only program the sandbox may execute).
    pub worker_exe_path: PathBuf,
}

fn sbpl_escape(path: &Path) -> String {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

/// Generates a minimal fail-closed macOS Seatbelt (SBPL) profile for `cloak-share-worker`.
/// Denies arbitrary filesystem reads/writes, process forks/execs, and unrelated user data.
pub fn build_macos_seatbelt_profile(cfg: &SandboxConfig) -> String {
    let exe_esc = sbpl_escape(&cfg.worker_exe_path);

    let mut rules = String::from("(version 1)\n(deny default)\n(import \"system.sb\")\n");
    rules.push_str(&format!("(allow process-exec (literal \"{exe_esc}\"))\n"));
    rules.push_str("(allow file-read-metadata)\n");
    rules.push_str(&format!("(allow file-read* (literal \"{exe_esc}\"))\n"));
    if let Some(stage) = &cfg.writable_staging_dir {
        let s = sbpl_escape(stage);
        rules.push_str(&format!("(allow file-read* file-write* (subpath \"{s}\"))\n"));
    }
    if let Some(seed) = &cfg.readonly_seed_dir {
        let s = sbpl_escape(seed);
        rules.push_str(&format!("(allow file-read* (subpath \"{s}\"))\n"));
    }
    // Network sockets (TCP/UDP for P2P).
    rules.push_str("(allow network-outbound)\n(allow network-inbound)\n(allow network-bind)\n(allow system-socket)\n");
    rules
}

/// Maps the running kernel's Landlock ABI to the Linux worker posture: the launcher's ruleset needs
/// ABI v4 (filesystem rights through `Truncate` plus TCP bind rules), first shipped in Linux 6.7.
pub fn linux_posture_for_landlock_abi(abi: Option<i32>) -> WorkerSandboxPosture {
    match abi {
        Some(v) if v >= 4 => WorkerSandboxPosture {
            platform: "linux".into(),
            sandbox_mode: "linux-landlock-seccomp".into(),
            sandbox_enforced: true,
            parent_death_wired: true,
            detail: "Peer-to-peer sharing runs in a separate helper that can change files only in its own model folder and cannot start other programs.".into(),
        },
        _ => WorkerSandboxPosture {
            platform: "linux".into(),
            sandbox_mode: "unavailable".into(),
            sandbox_enforced: false,
            parent_death_wired: true,
            detail: "Peer-to-peer sharing is off: it needs Linux 6.7 or newer with Landlock enabled. Models still download over HTTPS.".into(),
        },
    }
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
        linux_posture_for_landlock_abi(crate::linux_confine::landlock_abi())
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

#[cfg(test)]
mod tests {
    use super::linux_posture_for_landlock_abi;

    #[test]
    fn linux_posture_needs_landlock_abi_4() {
        for abi in [None, Some(1), Some(3)] {
            assert!(!linux_posture_for_landlock_abi(abi).p2p_allowed(), "ABI {abi:?} must keep sharing off");
        }
        for abi in [Some(4), Some(8)] {
            assert!(linux_posture_for_landlock_abi(abi).p2p_allowed(), "ABI {abi:?} must allow sharing");
        }
    }
}
