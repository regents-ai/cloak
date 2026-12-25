//! OS-confined spawning and sidecar integrity verification for `cloak-agent`.
//!
//! Denies independent network access, process launch, project directory access,
//! and writable filesystem locations on every desktop OS.

use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::Duration;

use agent_protocol::WorkerProfile;
use cloak_core::sidecar_integrity::{locate_installed_sidecar, verify_sidecar_before_spawn};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::AgentClientError;

/// Locates the verified `cloak-agent` binary adjacent to the host executable
/// (or via `CLOAK_AGENT_WORKER_BIN` in debug builds only).
pub fn locate_agent_worker_binary() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["cloak-agent.exe"]
    } else {
        &["cloak-agent"]
    };
    locate_installed_sidecar(
        "CLOAK_AGENT_WORKER_BIN",
        names,
        &["../Helpers", "Helpers", "agent-worker", "binaries", ""],
        &["agent-worker", "binaries", "helpers", ""],
        &["agent-worker/target/release", "agent-worker/target/debug"],
        false,
    )
}

/// Builds the strict macOS Seatbelt profile for `cloak-agent`:
/// - Zero network access (no internet, no LAN, no loopback).
/// - Zero writable paths other than `/dev/null` (prevents disk spill / temp files).
/// - Process exec restricted strictly to the verified `cloak-agent` binary.
pub fn macos_seatbelt_profile() -> &'static str {
    concat!(
        "(version 1)\n",
        "(deny default)\n",
        "(import \"dyld-support.sb\")\n",
        "(allow syscall*)\n",
        "(allow process-exec (literal (param \"HELPER\")))\n",
        "(allow signal (target self))\n",
        "(allow sysctl-read)\n",
        "(allow file-read-metadata file-test-existence\n",
        "    (path-ancestors (param \"HELPER\"))\n",
        "    (path-ancestors \"/usr/share\") (path-ancestors \"/System/Library\")\n",
        "    (literal \"/var\") (literal \"/tmp\") (literal \"/dev\") (literal \"/etc\"))\n",
        "(allow file-read* file-map-executable\n",
        "    (subpath \"/System/Library\") (subpath \"/usr/lib\") (subpath \"/usr/share\")\n",
        "    (subpath \"/Library/Apple/System\") (subpath \"/private/var/db/dyld\")\n",
        "    (literal \"/dev/random\") (literal \"/dev/urandom\") (literal \"/dev/null\")\n",
        "    (literal (param \"PARENT\")) (literal (param \"HELPER\")))\n",
        "(allow file-write* (literal \"/dev/null\"))\n",
    )
}

/// Async handle to a running confined `cloak-agent` worker process.
pub struct ConfinedWorkerProcess {
    pub stdin: Box<dyn AsyncWrite + Unpin + Send>,
    pub stdout: Box<dyn AsyncRead + Unpin + Send>,
    killer: WorkerKiller,
}

enum WorkerKiller {
    #[cfg(not(windows))]
    Tokio(tokio::process::Child),
    #[cfg(windows)]
    WinAppContainer(cloak_win_sandbox::ConfinedWinChild),
}

impl ConfinedWorkerProcess {
    pub async fn wait_with_timeout(&mut self, timeout: Duration) -> Result<bool, AgentClientError> {
        match &mut self.killer {
            #[cfg(not(windows))]
            WorkerKiller::Tokio(child) => match tokio::time::timeout(timeout, child.wait()).await {
                Ok(Ok(_)) => Ok(true),
                Ok(Err(e)) => Err(AgentClientError::WorkerFailed(e.to_string())),
                Err(_) => Ok(false),
            },
            #[cfg(windows)]
            WorkerKiller::WinAppContainer(child) => child
                .wait_timeout(timeout)
                .map(|opt| opt.is_some())
                .map_err(|e| AgentClientError::WorkerFailed(e.to_string())),
        }
    }

    pub async fn force_kill(&mut self) -> Result<(), AgentClientError> {
        match &mut self.killer {
            #[cfg(not(windows))]
            WorkerKiller::Tokio(child) => {
                let _ = child.start_kill();
            }
            #[cfg(windows)]
            WorkerKiller::WinAppContainer(child) => {
                // The sandbox already waits up to two seconds after requesting termination.
                let _ = child.kill();
            }
        }
        // A kill request can race a natural exit. Only an observed exit settles either case.
        let grace = if cfg!(windows) {
            Duration::ZERO
        } else {
            Duration::from_secs(2)
        };
        match self.wait_with_timeout(grace).await {
            Ok(true) => Ok(()),
            _ => Err(AgentClientError::StopUnconfirmed),
        }
    }
}

/// Spawns `binary` under mandatory OS confinement with inherited stdio pipes only
/// and an empty environment (aside from minimal platform runtime locale).
pub fn spawn_confined_worker(
    binary: &Path,
    profile: WorkerProfile,
) -> Result<ConfinedWorkerProcess, AgentClientError> {
    let meta = std::fs::symlink_metadata(binary).map_err(|e| {
        AgentClientError::ConfinementFailed(format!("Cannot inspect worker binary: {e}"))
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(AgentClientError::ConfinementFailed(
            "Worker binary must be a regular executable file, not a symlink.".into(),
        ));
    }
    let canonical = std::fs::canonicalize(binary).map_err(|e| {
        AgentClientError::ConfinementFailed(format!("Cannot resolve worker binary: {e}"))
    })?;
    verify_sidecar_before_spawn(&canonical).map_err(|e| {
        AgentClientError::ConfinementFailed(format!(
            "Worker integrity verification refused startup: {e}"
        ))
    })?;

    #[cfg(target_os = "macos")]
    {
        let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
        if !sandbox_exec.is_file() {
            return Err(AgentClientError::ConfinementFailed(
                "Required macOS sandbox-exec confinement binary is unavailable.".into(),
            ));
        }
        let parent = canonical.parent().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker binary has no parent directory.".into())
        })?;
        let mut cmd = tokio::process::Command::new(sandbox_exec);
        cmd.args([
            "-D",
            &format!("HELPER={}", canonical.display()),
            "-D",
            &format!("PARENT={}", parent.display()),
            "-p",
            macos_seatbelt_profile(),
            canonical.to_string_lossy().as_ref(),
            "--profile",
            profile.as_str(),
        ]);
        // SAFETY: `geteuid()` is a thread-safe POSIX syscall returning the process's effective UID.
        let euid = unsafe { libc::geteuid() };
        cmd.current_dir(parent)
            .env_clear()
            .env("LANG", "en_US.UTF-8")
            // Bypass CoreFoundation's `__CFInitialize -> getpwuid_r -> notifyd` XPC lookup
            // under our strict `(deny default)` Seatbelt profile (pure UTF-8 locale constant).
            .env(
                "__CF_USER_TEXT_ENCODING",
                format!("{euid:#x}:0x08000100:0x0"),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            AgentClientError::ConfinementFailed(format!(
                "Failed spawning confined macOS worker: {e}"
            ))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdin pipe unavailable.".into())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdout pipe unavailable.".into())
        })?;
        Ok(ConfinedWorkerProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            killer: WorkerKiller::Tokio(child),
        })
    }

    #[cfg(target_os = "linux")]
    {
        let parent = canonical
            .parent()
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf();
        let caps = cloak_core::probe_linux_sandbox_capabilities();
        let policy = cloak_core::LinuxSandboxPolicy {
            executable_paths: vec![parent.clone()],
            read_only_paths: Vec::new(),
            read_write_paths: Vec::new(),
            network: cloak_core::SandboxNetworkPolicy::UnshareNet,
            require_landlock: true,
            new_session: true,
            die_with_parent: true,
            include_system_runtime_ro: true,
        };
        let args = vec!["--profile".to_owned(), profile.as_str().to_owned()];
        if caps.bwrap_path.is_none() || caps.unprivileged_userns_allowed == Some(false) {
            let reason = match (&caps.bwrap_path, caps.landlock_abi) {
                (_, None) => {
                    "This Linux environment lacks Landlock. Local chat is still available."
                }
                (None, _) => "Install bubblewrap to run local agents.",
                _ if caps.apparmor_restricts_userns => {
                    "AppArmor is blocking isolated processes for Cloak."
                }
                _ => {
                    "This Linux environment blocks isolated processes. Local chat is still available."
                }
            };
            return Err(AgentClientError::ConfinementFailed(reason.to_owned()));
        }
        let std_cmd =
            cloak_core::wrap_command_with_bwrap(&policy, &canonical, &args).map_err(|e| {
                AgentClientError::ConfinementFailed(format!(
                    "Linux bubblewrap zero-network confinement refused startup: {e}"
                ))
            })?;
        let mut cmd = tokio::process::Command::from(std_cmd);
        cmd.current_dir(&parent)
            .env_clear()
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // SAFETY: async-signal-safe `prctl(PR_SET_DUMPABLE, 0)` prevents core dumps / memory inspection.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::prctl(libc::PR_SET_DUMPABLE, 0);
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| {
            AgentClientError::ConfinementFailed(format!(
                "Failed spawning confined Linux worker: {e}"
            ))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdin pipe unavailable.".into())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdout pipe unavailable.".into())
        })?;
        Ok(ConfinedWorkerProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            killer: WorkerKiller::Tokio(child),
        })
    }

    #[cfg(windows)]
    {
        use cloak_win_sandbox::{
            AppContainerProfileId, AppContainerSpawnSpec, NetworkCapabilityPolicy, StdioPolicy,
            spawn_in_appcontainer,
        };
        let parent = canonical.parent().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker binary has no parent directory.".into())
        })?;
        let ac_profile = match profile {
            WorkerProfile::ProjectAgent
            | WorkerProfile::Workspace
            | WorkerProfile::Assistant
            | WorkerProfile::Consult => AppContainerProfileId::CloakAgentWorker,
            WorkerProfile::SelectPassages => AppContainerProfileId::CloakPassageSelector,
        };
        let spec = AppContainerSpawnSpec {
            profile: ac_profile,
            network: NetworkCapabilityPolicy::ZeroNetwork,
            stdio: StdioPolicy::PipedStdioNullStderr,
            executable: canonical.clone(),
            args: vec!["--profile".into(), profile.as_str().into()],
            working_dir: parent.to_path_buf(),
            env: Vec::new(),
            readonly_dirs: vec![parent.to_path_buf()],
            readwrite_dirs: Vec::new(),
            max_active_processes: Some(1),
            max_job_memory_bytes: Some(512 * 1024 * 1024),
            allow_dynamic_code: false,
        };
        let mut child = spawn_in_appcontainer(&spec).map_err(|e| {
            AgentClientError::ConfinementFailed(format!(
                "Windows AppContainer confinement refused startup: {e}"
            ))
        })?;
        let stdin = child.take_stdin().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdin pipe unavailable.".into())
        })?;
        let stdout = child.take_stdout().ok_or_else(|| {
            AgentClientError::ConfinementFailed("Worker stdout pipe unavailable.".into())
        })?;
        Ok(ConfinedWorkerProcess {
            stdin: Box::new(tokio::fs::File::from_std(stdin)),
            stdout: Box::new(tokio::fs::File::from_std(stdout)),
            killer: WorkerKiller::WinAppContainer(child),
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (canonical, profile);
        Err(AgentClientError::ConfinementFailed(
            "Unsupported platform for confined agent worker.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_seatbelt_profile_denies_network_and_all_file_writes_except_dev_null() {
        let sb = macos_seatbelt_profile();
        assert!(sb.contains("(deny default)"));
        assert!(!sb.contains("network-outbound"));
        assert!(!sb.contains("network-inbound"));
        assert!(!sb.contains("SCRATCH"));
        assert!(sb.contains("(allow file-write* (literal \"/dev/null\"))"));
    }
}
