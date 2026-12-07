//! Reusable Linux worker sandboxing helpers (Landlock LSM + `bubblewrap` network isolation).
//! Aligns with `formal/policies/cloak-guest-boundary.yaml`.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::storage::configure_child_death_signal;

/// Standard read-only system paths aligned with `formal/policies/cloak-guest-boundary.yaml`.
pub const STANDARD_READ_ONLY_SYSTEM_PATHS: &[&str] = &[
    "/usr", "/lib", "/lib64", "/etc/ssl", "/etc/ca-certificates", "/etc/ld.so.cache", "/dev/urandom",
];

#[derive(Debug, Error)]
pub enum LinuxSandboxError {
    #[error("invalid Linux sandbox policy: {0}")]
    InvalidPolicy(String),
    #[error("Linux sandbox enforcement is not supported on this operating system")]
    UnsupportedPlatform,
    #[error("Landlock LSM is unavailable on this kernel: {0}")]
    LandlockUnavailable(String),
    #[error("failed to apply Landlock ruleset: {0}")]
    LandlockFailed(String),
    #[error("bubblewrap (`bwrap`) binary was not found. Install `bubblewrap` or set CLOAK_BWRAP_BIN.")]
    BwrapNotFound,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxNetworkPolicy {
    UnshareNet,
    LoopbackOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LandlockEnforcement {
    FullyEnforced,
    PartiallyEnforced,
    NotEnforced,
    UnsupportedPlatform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxSandboxCapabilities {
    pub supported_os: bool,
    pub landlock_abi: Option<u32>,
    pub bwrap_path: Option<String>,
    pub unprivileged_userns_allowed: Option<bool>,
    pub apparmor_restricts_userns: bool,
    pub summary: String,
}

impl LinuxSandboxCapabilities {
    pub fn has_full_worker_sandbox(&self) -> bool {
        self.supported_os
            && self.landlock_abi.is_some()
            && self.bwrap_path.is_some()
            && self.unprivileged_userns_allowed != Some(false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxSandboxPolicy {
    pub executable_paths: Vec<PathBuf>,
    pub read_only_paths: Vec<PathBuf>,
    pub read_write_paths: Vec<PathBuf>,
    pub network: SandboxNetworkPolicy,
    pub require_landlock: bool,
    pub new_session: bool,
    pub die_with_parent: bool,
    pub include_system_runtime_ro: bool,
}

impl LinuxSandboxPolicy {
    pub fn zero_egress_worker(
        executable: impl Into<PathBuf>,
        read_only_paths: Vec<PathBuf>,
        scratch_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            executable_paths: vec![executable.into()],
            read_only_paths,
            read_write_paths: vec![scratch_dir.into()],
            network: SandboxNetworkPolicy::UnshareNet,
            require_landlock: true,
            new_session: true,
            die_with_parent: true,
            include_system_runtime_ro: true,
        }
    }

    pub fn local_inference_worker(
        runtime_dir: impl Into<PathBuf>,
        model_dir: impl Into<PathBuf>,
        scratch_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            executable_paths: vec![runtime_dir.into()],
            read_only_paths: vec![model_dir.into()],
            read_write_paths: scratch_dir.into_iter().collect(),
            network: SandboxNetworkPolicy::LoopbackOnly,
            require_landlock: false,
            new_session: true,
            die_with_parent: true,
            include_system_runtime_ro: true,
        }
    }

    pub fn validate(&self) -> Result<(), LinuxSandboxError> {
        for p in self.executable_paths.iter().chain(&self.read_only_paths).chain(&self.read_write_paths) {
            validate_policy_path(p, false)?;
        }
        for rw in &self.read_write_paths {
            validate_policy_path(rw, true)?;
        }
        Ok(())
    }

    pub fn effective_read_only_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if self.include_system_runtime_ro {
            out.extend(STANDARD_READ_ONLY_SYSTEM_PATHS.iter().map(PathBuf::from));
            out.push(PathBuf::from("/proc"));
        }
        for p in self.executable_paths.iter().chain(&self.read_only_paths) {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        out
    }

    pub fn effective_read_write_paths(&self) -> Vec<PathBuf> {
        let mut out = self.read_write_paths.clone();
        let dev_null = PathBuf::from("/dev/null");
        if !out.contains(&dev_null) {
            out.push(dev_null);
        }
        out
    }
}

fn is_linux_absolute_path(path: &Path) -> bool {
    #[cfg(unix)]
    { path.is_absolute() }
    #[cfg(not(unix))]
    { path.to_str().is_some_and(|s| s.starts_with('/')) }
}

fn validate_policy_path(path: &Path, is_read_write: bool) -> Result<(), LinuxSandboxError> {
    if path.as_os_str().is_empty() {
        return Err(LinuxSandboxError::InvalidPolicy("policy path must not be empty".into()));
    }
    if !is_linux_absolute_path(path) {
        return Err(LinuxSandboxError::InvalidPolicy(format!("policy path '{}' must be absolute", path.display())));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(LinuxSandboxError::InvalidPolicy(format!("policy path '{}' must not contain '..' traversal", path.display())));
    }
    if is_read_write {
        let trimmed = path.to_string_lossy();
        let trimmed = trimmed.trim_end_matches('/');
        if trimmed.is_empty()
            || matches!(trimmed, "/etc" | "/usr" | "/lib" | "/lib64" | "/bin" | "/sbin" | "/boot" | "/proc" | "/sys")
        {
            return Err(LinuxSandboxError::InvalidPolicy(format!("refusing overly broad read-write sandbox path '{}'", path.display())));
        }
    }
    Ok(())
}

/// Locates `bubblewrap` (`bwrap`) via `CLOAK_BWRAP_BIN`, standard Linux paths, or `PATH`.
pub fn locate_bwrap_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_BWRAP_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() { return Some(p); }
    }
    for standard in ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"] {
        let p = PathBuf::from(standard);
        if p.is_file() { return Some(p); }
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .map(|d| d.join("bwrap"))
        .find(|p| p.is_file())
}

/// Probes the host's live Linux sandbox capabilities (Landlock ABI, `bwrap`, userns/AppArmor sysctls).
pub fn probe_linux_sandbox_capabilities() -> LinuxSandboxCapabilities {
    #[cfg(not(target_os = "linux"))]
    {
        LinuxSandboxCapabilities {
            supported_os: false,
            landlock_abi: None,
            bwrap_path: None,
            unprivileged_userns_allowed: None,
            apparmor_restricts_userns: false,
            summary: "Linux Landlock/bubblewrap sandbox is only active on Linux hosts.".into(),
        }
    }

    #[cfg(target_os = "linux")]
    {
        let landlock_abi = probe_landlock_abi();
        let bwrap = locate_bwrap_binary();
        let unpriv_clone = read_sysctl_flag("/proc/sys/kernel/unprivileged_userns_clone");
        let apparmor_restricts = read_sysctl_flag("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") == Some(true);
        let unprivileged_userns_allowed = Some(unpriv_clone != Some(false) && !apparmor_restricts);

        let summary = match (landlock_abi, &bwrap, apparmor_restricts, unprivileged_userns_allowed) {
            (Some(abi), Some(_), false, Some(false)) => format!("Landlock ABI v{abi} active; kernel restricts unprivileged userns (bubblewrap --unshare-net unavailable)."),
            (Some(abi), Some(_), false, _) => format!("Landlock ABI v{abi} + bubblewrap (--unshare-net) available."),
            (Some(abi), Some(_), true, _) => format!("Landlock ABI v{abi} active; Ubuntu AppArmor restricts unprivileged userns (install /etc/apparmor.d/regents-cloak for bubblewrap)."),
            (Some(abi), None, _, _) => format!("Landlock ABI v{abi} active; bubblewrap (`bwrap`) not installed for --unshare-net workers."),
            (None, Some(_), _, _) => "bubblewrap installed, but kernel does not expose Landlock LSM (requires Linux >= 5.13).".into(),
            (None, None, _, _) => "Neither Landlock LSM nor bubblewrap is available on this kernel/host.".into(),
        };
        LinuxSandboxCapabilities {
            supported_os: true,
            landlock_abi,
            bwrap_path: bwrap.map(|p| p.to_string_lossy().into_owned()),
            unprivileged_userns_allowed,
            apparmor_restricts_userns: apparmor_restricts,
            summary,
        }
    }
}

#[cfg(target_os = "linux")]
fn probe_landlock_abi() -> Option<u32> {
    let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<libc::c_void>(), 0usize, 1u32) };
    (abi > 0).then(|| u32::try_from(abi).ok()).flatten()
}

#[cfg(target_os = "linux")]
fn read_sysctl_flag(path: &str) -> Option<bool> {
    match std::fs::read_to_string(path).ok()?.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn push_bind(args: &mut Vec<String>, flag: &str, path: &str) {
    args.push(flag.into());
    args.push(path.into());
    args.push(path.into());
}

/// Builds hardened `bubblewrap` (`bwrap`) CLI arguments enforcing `policy` around `program`.
pub fn build_bwrap_args(
    policy: &LinuxSandboxPolicy,
    program: &Path,
    program_args: &[String],
) -> Result<Vec<String>, LinuxSandboxError> {
    policy.validate()?;
    if program.as_os_str().is_empty() {
        return Err(LinuxSandboxError::InvalidPolicy("sandboxed program path must not be empty".into()));
    }
    let mut args: Vec<String> = vec!["--unshare-ipc".into(), "--unshare-uts".into()];
    if policy.network == SandboxNetworkPolicy::UnshareNet { args.push("--unshare-net".into()); }
    if policy.die_with_parent { args.push("--die-with-parent".into()); }
    if policy.new_session { args.push("--new-session".into()); }
    args.extend(["--proc", "/proc", "--dev", "/dev"].into_iter().map(str::to_string));
    if !policy.read_write_paths.iter().any(|p| p == Path::new("/tmp")) {
        args.extend(["--tmpfs".into(), "/tmp".into()]);
    }
    if policy.include_system_runtime_ro {
        for p in STANDARD_READ_ONLY_SYSTEM_PATHS.iter().copied().filter(|&p| p != "/dev/urandom") {
            push_bind(&mut args, "--ro-bind-try", p);
        }
    }
    for ro in policy.executable_paths.iter().chain(&policy.read_only_paths) {
        push_bind(&mut args, "--ro-bind", &ro.to_string_lossy());
    }
    for rw in &policy.read_write_paths {
        push_bind(&mut args, "--bind", &rw.to_string_lossy());
    }
    args.push("--".into());
    args.push(program.to_string_lossy().into_owned());
    args.extend(program_args.iter().cloned());
    Ok(args)
}

pub fn wrap_command_with_bwrap(
    policy: &LinuxSandboxPolicy,
    program: &Path,
    program_args: &[String],
) -> Result<Command, LinuxSandboxError> {
    let bwrap = locate_bwrap_binary().ok_or(LinuxSandboxError::BwrapNotFound)?;
    let mut cmd = Command::new(bwrap);
    cmd.args(build_bwrap_args(policy, program, program_args)?);
    configure_child_death_signal(&mut cmd);
    Ok(cmd)
}

pub fn apply_landlock_to_current_process(policy: &LinuxSandboxPolicy) -> Result<LandlockEnforcement, LinuxSandboxError> {
    policy.validate()?;
    #[cfg(not(target_os = "linux"))]
    {
        if policy.require_landlock { Err(LinuxSandboxError::UnsupportedPlatform) } else { Ok(LandlockEnforcement::UnsupportedPlatform) }
    }
    #[cfg(target_os = "linux")]
    {
        use landlock::{ABI, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, path_beneath_rules};
        let (access_all, access_ro) = (AccessFs::from_all(ABI::V5), AccessFs::from_read(ABI::V5));
        let map_err = |e: landlock::RulesetError| LinuxSandboxError::LandlockFailed(e.to_string());
        let status = Ruleset::default()
            .handle_access(access_all).map_err(map_err)?
            .create().map_err(map_err)?
            .add_rules(path_beneath_rules(&policy.effective_read_only_paths(), access_ro)).map_err(map_err)?
            .add_rules(path_beneath_rules(&policy.effective_read_write_paths(), access_all)).map_err(map_err)?
            .restrict_self().map_err(map_err)?;
        match status.ruleset {
            RulesetStatus::FullyEnforced => Ok(LandlockEnforcement::FullyEnforced),
            RulesetStatus::PartiallyEnforced => Ok(LandlockEnforcement::PartiallyEnforced),
            RulesetStatus::NotEnforced if policy.require_landlock => Err(LinuxSandboxError::LandlockUnavailable("kernel did not enforce the Landlock ruleset".into())),
            RulesetStatus::NotEnforced => Ok(LandlockEnforcement::NotEnforced),
        }
    }
}

pub fn configure_command_landlock(cmd: &mut Command, policy: &LinuxSandboxPolicy) -> Result<(), LinuxSandboxError> {
    policy.validate()?;
    configure_child_death_signal(cmd);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::{AsRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;
        use landlock::{ABI, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, path_beneath_rules};

        // Pre-build the kernel Landlock ruleset fd in the parent process BEFORE fork()
        // so the child's `pre_exec` closure performs strictly async-signal-safe syscalls
        // with zero heap allocations, locks, or string formatting.
        let (access_all, access_ro) = (AccessFs::from_all(ABI::V5), AccessFs::from_read(ABI::V5));
        let map_err = |e: landlock::RulesetError| LinuxSandboxError::LandlockFailed(e.to_string());
        let created = Ruleset::default()
            .handle_access(access_all).map_err(map_err)?
            .create().map_err(map_err)?
            .add_rules(path_beneath_rules(&policy.effective_read_only_paths(), access_ro)).map_err(map_err)?
            .add_rules(path_beneath_rules(&policy.effective_read_write_paths(), access_all)).map_err(map_err)?;
        let ruleset_fd: Option<OwnedFd> = created.into();
        match ruleset_fd {
            Some(fd) => {
                // SAFETY: Closure executes only async-signal-safe libc syscalls (`prctl`,
                // `SYS_landlock_restrict_self`) and `io::Error::last_os_error()` (no heap
                // allocation). `fd` is `O_CLOEXEC` and closed automatically on `execve`.
                unsafe {
                    cmd.pre_exec(move || {
                        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                            return Err(io::Error::last_os_error());
                        }
                        if libc::syscall(libc::SYS_landlock_restrict_self, fd.as_raw_fd(), 0u32) != 0 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            None if policy.require_landlock => {
                return Err(LinuxSandboxError::LandlockUnavailable(
                    "kernel did not enforce the Landlock ruleset".into(),
                ));
            }
            None => {}
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_validation_rejects_relative_traversal_and_broad_rw_paths() {
        let mut policy = LinuxSandboxPolicy::zero_egress_worker("/usr/local/bin/worker", vec![PathBuf::from("/var/lib/cloak/models")], "/tmp/cloak-scratch");
        assert!(policy.validate().is_ok());
        for bad in ["/", "/etc", "/tmp/cloak/../escape", "relative/scratch"] {
            policy.read_write_paths = vec![PathBuf::from(bad)];
            assert!(matches!(policy.validate(), Err(LinuxSandboxError::InvalidPolicy(_))), "expected reject for {bad}");
        }
    }

    #[test]
    fn builds_hardened_bwrap_args_for_zero_egress_and_loopback_workers() {
        let zero = LinuxSandboxPolicy::zero_egress_worker("/opt/cloak/bin/media-worker", vec![PathBuf::from("/home/user/photos")], "/tmp/cloak-media-scratch");
        let args = build_bwrap_args(&zero, Path::new("/opt/cloak/bin/media-worker"), &["--index".into()]).unwrap();
        for needle in ["--unshare-net", "--die-with-parent", "--new-session", "--ro-bind", "--bind", "/home/user/photos", "/tmp/cloak-media-scratch"] {
            assert!(args.iter().any(|a| a == needle), "missing {needle}");
        }
        let sep = args.iter().position(|a| a == "--").unwrap();
        assert_eq!((args[sep + 1].as_str(), args[sep + 2].as_str()), ("/opt/cloak/bin/media-worker", "--index"));

        let llama = LinuxSandboxPolicy::local_inference_worker("/opt/cloak/llama-runtime", "/var/lib/cloak/models", None);
        let llama_args = build_bwrap_args(&llama, Path::new("/opt/cloak/llama-runtime/llama-server"), &["--host".into(), "127.0.0.1".into()]).unwrap();
        assert!(!llama_args.iter().any(|a| a == "--unshare-net") && llama_args.iter().any(|a| a == "--die-with-parent"));
    }

    #[test]
    fn probe_reports_honest_capabilities_on_current_platform() {
        let caps = probe_linux_sandbox_capabilities();
        assert!(!caps.summary.is_empty());
        #[cfg(not(target_os = "linux"))]
        {
            assert!(!caps.supported_os && caps.landlock_abi.is_none() && !caps.has_full_worker_sandbox());
            let mut soft = LinuxSandboxPolicy::local_inference_worker("/opt/cloak/runtime", "/opt/cloak/models", None);
            assert_eq!(apply_landlock_to_current_process(&soft).unwrap(), LandlockEnforcement::UnsupportedPlatform);
            soft.require_landlock = true;
            assert!(matches!(apply_landlock_to_current_process(&soft), Err(LinuxSandboxError::UnsupportedPlatform)));
        }
        #[cfg(target_os = "linux")]
        assert!(caps.supported_os);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_landlock_blocks_writes_outside_scratch_directory() {
        if probe_linux_sandbox_capabilities().landlock_abi.is_none() { return; }
        let (scratch, forbidden) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (sp, fp) = (scratch.path().canonicalize().unwrap(), forbidden.path().canonicalize().unwrap());
        let policy = LinuxSandboxPolicy {
            executable_paths: vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")],
            read_only_paths: vec![fp.clone()], read_write_paths: vec![sp.clone()],
            network: SandboxNetworkPolicy::LoopbackOnly, require_landlock: false,
            new_session: true, die_with_parent: true, include_system_runtime_ro: true,
        };
        let (ok_file, no_file) = (sp.join("ok.txt"), fp.join("denied.txt"));
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &format!("echo ok > '{}' && ! (echo nope > '{}' 2>/dev/null)", ok_file.display(), no_file.display())]);
        configure_command_landlock(&mut cmd, &policy).unwrap();
        assert!(cmd.status().expect("run landlock-confined shell").success());
        assert!(ok_file.exists() && !no_file.exists());
    }
}
