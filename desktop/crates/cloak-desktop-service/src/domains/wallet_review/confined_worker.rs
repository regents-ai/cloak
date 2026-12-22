//! Shared 3-OS zero-network confined stdio worker and sealed-secret helpers for
//! Private Funds sidecars (`zama`, `aztec`, `zcash`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use cloak_core::sidecar_integrity::verify_sidecar_before_spawn;
#[cfg(not(debug_assertions))]
use cloak_core::sidecar_integrity::{locate_bundled_manifest, verify_sidecar_against_manifest};
use cloak_core::storage::{
    ProcessJobObject, SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, spawn_managed_child, write_owner_only_atomically,
};
use rand::RngCore;
use serde_json::Value;

use crate::domains::types::ServiceError;

pub(crate) enum ConfinedStdioChild {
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
    pub(crate) fn write_line(&mut self, line: &[u8], label: &str) -> Result<(), String> {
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

    pub(crate) fn read_line_bounded(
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

    pub(crate) fn terminate(&mut self) {
        match self {
            #[cfg(unix)]
            Self::Unix { child, .. } => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            Self::Windows { child, .. } => {
                let _ = child.terminate();
            }
        }
    }
}

impl Drop for ConfinedStdioChild {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub(crate) struct ConfinedWorkerSpec<'a> {
    pub label: &'a str,
    pub pack_name: &'a str,
    pub executable: &'a Path,
    pub extra_verified_files: &'a [&'a Path],
    pub args: Vec<String>,
    pub env: &'a [(&'a str, &'a str)],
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

pub(crate) fn spawn_confined_zero_net_worker(
    spec: &ConfinedWorkerSpec<'_>,
) -> Result<ConfinedStdioChild, String> {
    let _ = (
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
        cmd.arg("-p").arg(profile).arg(&canonical_exe);
        for arg in &spec.args {
            cmd.arg(arg);
        }
        for &(k, v) in spec.env {
            cmd.env(k, v);
        }
        attach_unix_child(cmd, label)
    }

    #[cfg(target_os = "linux")]
    {
        use cloak_core::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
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
            args: spec.args.clone(),
            working_dir: parent.to_path_buf(),
            env: Vec::new(),
            readonly_dirs: vec![parent.to_path_buf()],
            readwrite_dirs: canonical_rw.into_iter().collect(),
            max_active_processes: Some(spec.win_max_processes),
            max_job_memory_bytes: Some(spec.win_max_memory_bytes),
            allow_dynamic_code: spec.win_allow_dynamic_code,
        };
        let mut child = spawn_in_appcontainer(&win_spec)
            .map_err(|e| format!("Windows AppContainer {label} failed: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            let _ = child.terminate();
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

pub(crate) fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
}

pub(crate) fn load_sealed_secret_string(
    data_dir: &Path,
    rel_path: &str,
    aad: &[u8],
    label: &str,
) -> Result<Option<String>, ServiceError> {
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, label)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read {label}: {e}")))?
    else {
        return Ok(None);
    };
    let mut plain = SecretStore::new(data_dir)
        .unprotect(&sealed, aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not unseal {label}: {e}")))?;
    let text = String::from_utf8(plain.clone())
        .map_err(|_| ServiceError::ExecutionBlocked(format!("Corrupt UTF-8 in {label}.")))?;
    plain.fill(0);
    Ok(Some(text))
}

pub(crate) fn seal_secret_string(
    data_dir: &Path,
    dir_name: &str,
    rel_path: &str,
    aad: &[u8],
    secret: &str,
    label: &str,
) -> Result<(), ServiceError> {
    make_owner_only_dir(&data_dir.join(dir_name)).map_err(|e| {
        ServiceError::ExecutionBlocked(format!("Could not prepare {dir_name} dir: {e}"))
    })?;
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let sealed = SecretStore::new(data_dir)
        .protect(secret.as_bytes(), aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal {label}: {e}")))?;
    write_owner_only_atomically(&path, &sealed)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not save {label}: {e}")))
}

pub(crate) fn load_or_create_sealed_32b_hex(
    data_dir: &Path,
    dir_name: &str,
    rel_path: &str,
    aad: &[u8],
    label: &str,
) -> Result<String, ServiceError> {
    make_owner_only_dir(&data_dir.join(dir_name)).map_err(|e| {
        ServiceError::ExecutionBlocked(format!("Could not prepare {dir_name} dir: {e}"))
    })?;
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let store = SecretStore::new(data_dir);
    if let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, label)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read {label}: {e}")))?
    {
        let mut plain = store.unprotect(&sealed, aad).map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Could not unseal {label}: {e}"))
        })?;
        if plain.len() != 32 {
            plain.fill(0);
            return Err(ServiceError::Worker(format!(
                "Sealed {label} has invalid length."
            )));
        }
        let hex_key = hex::encode(&plain);
        plain.fill(0);
        return Ok(hex_key);
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let sealed = store
        .protect(&raw, aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal {label}: {e}")))?;
    let hex_key = hex::encode(raw);
    raw.fill(0);
    write_owner_only_atomically(&path, &sealed)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not persist {label}: {e}")))?;
    Ok(hex_key)
}

pub(crate) fn parse_broker_headers(frame: &Value) -> BTreeMap<String, String> {
    frame
        .get("headers")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}
