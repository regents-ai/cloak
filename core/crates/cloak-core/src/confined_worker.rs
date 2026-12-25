//! Zero-network subprocess confinement for private protocol helpers and batch provers.
//! Callers can select a fixed environment profile, never arbitrary environment variables.
use crate::sidecar_integrity::verify_sidecar_before_spawn;
#[cfg(not(debug_assertions))]
use crate::sidecar_integrity::{locate_bundled_manifest, verify_sidecar_against_manifest};
use crate::storage::{make_owner_only_dir, reject_symlink_path};
#[cfg(unix)]
use crate::storage::{ProcessJobObject, spawn_managed_child};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
#[cfg(unix)]
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub enum ConfinedStdioChild {
    #[cfg(unix)]
    Unix {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
        _job: Option<ProcessJobObject>,
    },
    #[cfg(windows)]
    Windows {
        child: cloak_win_sandbox::ConfinedWinChild,
        stdin: std::fs::File,
        stdout: BufReader<std::fs::File>,
    },
}

impl ConfinedStdioChild {
    pub fn write_line(&mut self, line: &[u8], label: &str) -> Result<(), String> {
        let write = |s: &mut dyn Write| {
            s.write_all(line)
                .and_then(|_| s.write_all(b"\n"))
                .and_then(|_| s.flush())
                .map_err(|e| format!("{label} stdin failed: {e}"))
        };
        match self {
            #[cfg(unix)]
            Self::Unix { stdin, .. } => write(stdin),
            #[cfg(windows)]
            Self::Windows { stdin, .. } => write(stdin),
        }
    }

    pub fn read_line_bounded(
        &mut self,
        max_bytes: usize,
        label: &str,
    ) -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        let res = match self {
            #[cfg(unix)]
            Self::Unix { stdout, .. } => stdout
                .take(max_bytes as u64 + 1)
                .read_until(b'\n', &mut buf),
            #[cfg(windows)]
            Self::Windows { stdout, .. } => stdout
                .take(max_bytes as u64 + 1)
                .read_until(b'\n', &mut buf),
        };
        res.map_err(|e| format!("{label} stdout failed: {e}"))?;
        if buf.is_empty() || buf.len() > max_bytes {
            return Err(format!(
                "{label} exited or exceeded {} MiB frame limit.",
                max_bytes / (1024 * 1024)
            ));
        }
        Ok(buf)
    }

    pub fn terminate(&mut self) {
        match self {
            #[cfg(unix)]
            Self::Unix { child, .. } => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            Self::Windows { child, .. } => {
                let _ = child.kill();
            }
        }
    }
}

impl Drop for ConfinedStdioChild {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub struct ConfinedWorkerSpec<'a> {
    pub label: &'a str,
    pub pack_name: &'a str,
    pub executable: &'a Path,
    pub extra_verified_files: &'a [&'a Path],
    pub args: Vec<String>,
    pub writable_dir: Option<&'a Path>,
    pub allow_macos_fork: bool,
    pub linux_empty_scratch_name: Option<&'a str>,
    pub win_max_processes: u32,
    pub win_max_memory_bytes: u64,
    pub win_allow_dynamic_code: bool,
}

#[cfg(unix)]
fn attach_unix_child(mut cmd: Command, label: &str) -> Result<ConfinedStdioChild, String> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child =
        spawn_managed_child(cmd).map_err(|e| format!("Could not spawn sandboxed {label}: {e}"))?;
    let job = ProcessJobObject::attach_pid(child.id()).ok();
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err(format!("{label} stdio pipes unavailable."));
    };
    Ok(ConfinedStdioChild::Unix {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        _job: job,
    })
}

pub fn spawn_confined_zero_net_worker(
    spec: &ConfinedWorkerSpec<'_>,
) -> Result<ConfinedStdioChild, String> {
    spawn_worker(spec, &[])
}

/// Start a batch prover without inheriting credentials or SDK backend overrides.
pub fn spawn_confined_prover(
    spec: &ConfinedWorkerSpec<'_>,
) -> Result<ConfinedStdioChild, String> {
    // Same settings as Tacit's docs/REPRODUCE-BETA.md, step 4.
    spawn_worker(
        spec,
        &[
            ("RUST_MIN_STACK", "67108864"),
            ("RECURSION_SHARD_BATCH_SIZE", "6"),
        ],
    )
}

fn spawn_worker(
    spec: &ConfinedWorkerSpec<'_>,
    fixed_env: &[(&str, &str)],
) -> Result<ConfinedStdioChild, String> {
    let _ = (
        fixed_env,
        spec.pack_name,
        spec.allow_macos_fork,
        spec.linux_empty_scratch_name,
        spec.win_max_processes,
        spec.win_max_memory_bytes,
        spec.win_allow_dynamic_code,
    );
    let label = spec.label;
    reject_symlink_path(spec.executable).map_err(|e| format!("Unsafe {label} path: {e}"))?;
    for extra in spec.extra_verified_files {
        reject_symlink_path(extra).map_err(|e| format!("Unsafe {label} script path: {e}"))?;
    }
    #[cfg(not(debug_assertions))]
    {
        let manifest = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| {
                format!(
                    "Bundled manifest.json is required to verify {}.",
                    spec.pack_name
                )
            })?;
        verify_sidecar_against_manifest(spec.executable, &manifest)
            .map_err(|e| format!("{label} SHA-256 verification failed: {e}"))?;
        for extra in spec.extra_verified_files {
            verify_sidecar_against_manifest(extra, &manifest)
                .map_err(|e| format!("{label} SHA-256 verification failed: {e}"))?;
        }
    }
    verify_sidecar_before_spawn(spec.executable)
        .map_err(|e| format!("{label} binary integrity check failed: {e}"))?;
    let canonical_exe =
        fs::canonicalize(spec.executable).map_err(|e| format!("canonicalize {label}: {e}"))?;
    let canonical_rw = match spec.writable_dir {
        Some(dir) => {
            make_owner_only_dir(dir)
                .map_err(|e| format!("Could not prepare owner-only dir for {label}: {e}"))?;
            Some(fs::canonicalize(dir).map_err(|e| format!("canonicalize {label} dir: {e}"))?)
        }
        None => None,
    };

    #[cfg(target_os = "macos")]
    {
        let fork_rule = if spec.allow_macos_fork {
            "(allow process-fork)\n"
        } else {
            ""
        };
        let rw_clause = match &canonical_rw {
            Some(dir) => {
                let p = dir.to_string_lossy();
                if p.bytes()
                    .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'))
                {
                    return Err(format!("Unsafe characters in {label} data path."));
                }
                format!(" (subpath \"{p}\")")
            }
            None => String::new(),
        };
        let profile = format!(
            "(version 1)\n(deny default)\n(deny network*)\n(allow process-exec)\n\
             {fork_rule}(allow signal (target self))\n(allow sysctl-read)\n(allow file-read*)\n\
             (allow file-write* (literal \"/dev/null\"){rw_clause})\n"
        );
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        if !fixed_env.is_empty() {
            cmd.env_clear().envs(fixed_env.iter().copied());
        }
        cmd.arg("-p").arg(profile).arg(&canonical_exe);
        cmd.args(&spec.args).env_remove("NODE_OPTIONS");
        attach_unix_child(cmd, label)
    }

    #[cfg(target_os = "linux")]
    {
        use crate::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
        let parent = canonical_exe
            .parent()
            .ok_or_else(|| format!("{label} missing parent dir."))?;
        let scratch = match canonical_rw {
            Some(dir) => dir,
            None => {
                let s = std::env::temp_dir().join(
                    spec.linux_empty_scratch_name
                        .unwrap_or("cloak-worker-empty"),
                );
                let _ = make_owner_only_dir(&s);
                s
            }
        };
        let policy = LinuxSandboxPolicy::zero_egress_worker(
            &canonical_exe,
            vec![parent.to_path_buf()],
            &scratch,
        );
        let cmd = wrap_command_with_bwrap(&policy, &canonical_exe, &spec.args)
            .map_err(|e| format!("Linux bwrap confinement for {label} failed: {e}"))?;
        if !fixed_env.is_empty() {
            // bwrap clears the environment. Apply only the batch settings inside
            // the sandbox and exclude library overrides inherited by the wrapper.
            let mut batch = Command::new(cmd.get_program());
            let mut args = cmd.get_args();
            batch.env_clear();
            while let Some(arg) = args.next() {
                if arg == "--" {
                    batch.args(["--unsetenv", "LD_LIBRARY_PATH"]);
                    for &(key, value) in fixed_env {
                        batch.args(["--setenv", key, value]);
                    }
                    batch.arg(arg).args(args);
                    return attach_unix_child(batch, label);
                }
                batch.arg(arg);
            }
            return Err("Missing sandbox command separator.".into());
        }
        attach_unix_child(cmd, label)
    }

    #[cfg(windows)]
    {
        use cloak_win_sandbox::{
            AppContainerProfileId, AppContainerSpawnSpec, NetworkCapabilityPolicy, StdioPolicy,
            spawn_in_appcontainer,
        };
        let parent = canonical_exe
            .parent()
            .ok_or_else(|| format!("{label} missing parent dir."))?;
        let win_spec = AppContainerSpawnSpec {
            profile: AppContainerProfileId::CloakAgentWorker,
            network: NetworkCapabilityPolicy::ZeroNetwork,
            stdio: StdioPolicy::PipedStdioNullStderr,
            executable: canonical_exe.clone(),
            args: spec.args.iter().map(Into::into).collect(),
            working_dir: parent.to_path_buf(),
            env: fixed_env
                .iter()
                .map(|&(k, v)| (k.into(), v.into()))
                .collect(),
            readonly_dirs: vec![parent.to_path_buf()],
            readwrite_dirs: canonical_rw.into_iter().collect(),
            max_active_processes: Some(spec.win_max_processes),
            max_job_memory_bytes: Some(
                usize::try_from(spec.win_max_memory_bytes)
                    .map_err(|_| format!("{label} memory limit exceeds the host address space."))?,
            ),
            allow_dynamic_code: spec.win_allow_dynamic_code,
        };
        let mut child = spawn_in_appcontainer(&win_spec)
            .map_err(|e| format!("Windows AppContainer {label} failed: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            let _ = child.kill();
            return Err(format!("{label} stdio pipes unavailable."));
        };
        Ok(ConfinedStdioChild::Windows {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (canonical_exe, canonical_rw);
        Err(format!(
            "Zero-network confinement for {label} is unsupported on this OS."
        ))
    }
}
