//! Reusable Linux worker sandboxing helpers (Landlock LSM + `bubblewrap` network isolation).
//!
//! Aligns with Cloak's operator-owned read-only boundary (`formal/policies/cloak-guest-boundary.yaml`):
//! - Read-only system runtime trees (`/usr`, `/lib`, `/lib64`, `/etc/ssl`, `/etc/ca-certificates`,
//!   `/dev/urandom`, `/proc`) plus explicitly approved executable and data/model directories.
//! - Zero filesystem writes outside explicitly declared scratch paths and `/dev/null`.
//! - Optional zero-network isolation (`bwrap --unshare-net --die-with-parent --new-session`) for
//!   untrusted local workers (media indexing, offline voice, Wasm workspace helpers).
//! - Honest capability probing (`LinuxSandboxCapabilities`) so Trust & Proofs and CLI diagnostics
//!   never claim enforcement that the running kernel or host OS does not provide.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::storage::configure_child_death_signal;

/// Standard read-only system paths aligned with `formal/policies/cloak-guest-boundary.yaml`.
pub const STANDARD_READ_ONLY_SYSTEM_PATHS: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/ld.so.cache",
    "/dev/urandom",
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

/// Network boundary for a sandboxed local Linux worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxNetworkPolicy {
    /// Complete network namespace isolation (`bwrap --unshare-net`): zero outbound or loopback access.
    UnshareNet,
    /// Shares host loopback (used for local HTTP inference servers bound strictly to `127.0.0.1`).
    LoopbackOnly,
}

/// Outcome of attempting to enforce a Landlock ruleset on the current process/thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LandlockEnforcement {
    /// All requested Landlock access restrictions are actively enforced by the kernel.
    FullyEnforced,
    /// Kernel enforced a best-effort subset of requested Landlock ABI rights.
    PartiallyEnforced,
    /// Kernel does not support Landlock (only returned when `require_landlock == false`).
    NotEnforced,
    /// Running on a non-Linux operating system.
    UnsupportedPlatform,
}

/// Honest runtime probe of Linux worker sandboxing primitives on this host.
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
    /// True when both Landlock LSM and `bwrap` are available for zero-egress worker isolation.
    pub fn has_full_worker_sandbox(&self) -> bool {
        self.supported_os
            && self.landlock_abi.is_some()
            && self.bwrap_path.is_some()
            && self.unprivileged_userns_allowed != Some(false)
    }
}

/// Declarative filesystem and namespace policy for a local Linux child worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxSandboxPolicy {
    /// Directories or files allowed for read-only + execute (binaries & shared libraries).
    pub executable_paths: Vec<PathBuf>,
    /// Directories or files allowed strictly read-only (models, staged media, read-only assets).
    pub read_only_paths: Vec<PathBuf>,
    /// Explicit scratch directories allowed for read/write (never `/`).
    pub read_write_paths: Vec<PathBuf>,
    /// Network namespace posture (`UnshareNet` for zero-egress workers, `LoopbackOnly` for `llama-server`).
    pub network: SandboxNetworkPolicy,
    /// When `true`, Landlock fails closed if the running kernel lacks Landlock support.
    pub require_landlock: bool,
    /// When `true`, `bwrap` creates a new session (`--new-session`) to block TIOCSTI escape.
    pub new_session: bool,
    /// When `true`, `bwrap` sets `--die-with-parent` alongside `PR_SET_PDEATHSIG(SIGKILL)`.
    pub die_with_parent: bool,
    /// Whether standard system runtime trees (`/usr`, `/lib`, `/etc/ssl`, etc.) are included read-only.
    pub include_system_runtime_ro: bool,
}

impl LinuxSandboxPolicy {
    /// Zero-egress local worker policy (media indexing, offline voice, Wasm helper):
    /// `--unshare-net`, read-only executable & inputs, writes strictly restricted to `scratch_dir`.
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

    /// Local loopback inference server policy (`llama-server`):
    /// read-only access to the runtime binary/libraries and model directory, optional scratch dir,
    /// and loopback networking preserved so `127.0.0.1` HTTP inference works.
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

    /// Validates that all policy paths are clean absolute paths and never grant root write access.
    pub fn validate(&self) -> Result<(), LinuxSandboxError> {
        for path in self
            .executable_paths
            .iter()
            .chain(self.read_only_paths.iter())
            .chain(self.read_write_paths.iter())
        {
            validate_policy_path(path, false)?;
        }
        for rw in &self.read_write_paths {
            validate_policy_path(rw, true)?;
        }
        Ok(())
    }

    /// Collects all effective read-only paths (system runtime trees + configured read-only + executable paths).
    pub fn effective_read_only_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if self.include_system_runtime_ro {
            for p in STANDARD_READ_ONLY_SYSTEM_PATHS {
                out.push(PathBuf::from(p));
            }
            out.push(PathBuf::from("/proc"));
        }
        for p in &self.executable_paths {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        for p in &self.read_only_paths {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        out
    }

    /// Collects all effective read-write paths (explicit scratch dirs + `/dev/null`).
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
    {
        path.is_absolute()
    }
    #[cfg(not(unix))]
    {
        path.to_str().is_some_and(|s| s.starts_with('/'))
    }
}

fn validate_policy_path(path: &Path, is_read_write: bool) -> Result<(), LinuxSandboxError> {
    if path.as_os_str().is_empty() {
        return Err(LinuxSandboxError::InvalidPolicy(
            "policy path must not be empty".to_string(),
        ));
    }
    if !is_linux_absolute_path(path) {
        return Err(LinuxSandboxError::InvalidPolicy(format!(
            "policy path '{}' must be absolute",
            path.display()
        )));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(LinuxSandboxError::InvalidPolicy(format!(
                "policy path '{}' must not contain '..' traversal",
                path.display()
            )));
        }
    }
    if is_read_write {
        let normalized = path.to_string_lossy();
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty()
            || matches!(
                trimmed,
                "/etc" | "/usr" | "/lib" | "/lib64" | "/bin" | "/sbin" | "/boot" | "/proc" | "/sys"
            )
        {
            return Err(LinuxSandboxError::InvalidPolicy(format!(
                "refusing overly broad read-write sandbox path '{}'",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Locates the `bubblewrap` (`bwrap`) executable via `CLOAK_BWRAP_BIN`, standard Linux paths, or `PATH`.
pub fn locate_bwrap_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_BWRAP_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    for standard in ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"] {
        let p = PathBuf::from(standard);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("bwrap");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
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
            summary: "Linux Landlock/bubblewrap sandbox is only active on Linux hosts.".to_string(),
        }
    }

    #[cfg(target_os = "linux")]
    {
        let landlock_abi = probe_landlock_abi();
        let bwrap = locate_bwrap_binary();
        let unpriv_clone = read_sysctl_flag("/proc/sys/kernel/unprivileged_userns_clone");
        let apparmor_restricts =
            read_sysctl_flag("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") == Some(true);
        let unprivileged_userns_allowed = match (unpriv_clone, apparmor_restricts) {
            (Some(false), _) => Some(false),
            (_, true) => Some(false),
            (Some(true), false) => Some(true),
            (None, false) => Some(true),
        };

        let summary = match (
            landlock_abi,
            &bwrap,
            apparmor_restricts,
            unprivileged_userns_allowed,
        ) {
            (Some(abi), Some(_), false, Some(false)) => {
                format!(
                    "Landlock ABI v{abi} active; kernel restricts unprivileged userns (bubblewrap --unshare-net unavailable)."
                )
            }
            (Some(abi), Some(_), false, _) => {
                format!("Landlock ABI v{abi} + bubblewrap (--unshare-net) available.")
            }
            (Some(abi), Some(_), true, _) => {
                format!(
                    "Landlock ABI v{abi} active; Ubuntu AppArmor restricts unprivileged userns (install /etc/apparmor.d/regents-cloak for bubblewrap)."
                )
            }
            (Some(abi), None, _, _) => {
                format!(
                    "Landlock ABI v{abi} active; bubblewrap (`bwrap`) not installed for --unshare-net workers."
                )
            }
            (None, Some(_), _, _) => {
                "bubblewrap installed, but kernel does not expose Landlock LSM (requires Linux >= 5.13)."
                    .to_string()
            }
            (None, None, _, _) => {
                "Neither Landlock LSM nor bubblewrap is available on this kernel/host.".to_string()
            }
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
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    // SAFETY: Querying LANDLOCK_CREATE_RULESET_VERSION with NULL attr and size 0 is a read-only
    // kernel probe that returns the highest supported Landlock ABI (>= 1) or -1 on error.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if abi > 0 {
        u32::try_from(abi).ok()
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_sysctl_flag(path: &str) -> Option<bool> {
    let raw = std::fs::read_to_string(path).ok()?;
    match raw.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Builds hardened `bubblewrap` (`bwrap`) CLI arguments enforcing `policy` around `program`.
pub fn build_bwrap_args(
    policy: &LinuxSandboxPolicy,
    program: &Path,
    program_args: &[String],
) -> Result<Vec<String>, LinuxSandboxError> {
    policy.validate()?;
    if program.as_os_str().is_empty() {
        return Err(LinuxSandboxError::InvalidPolicy(
            "sandboxed program path must not be empty".to_string(),
        ));
    }

    let mut args = Vec::new();
    args.push("--unshare-ipc".to_string());
    args.push("--unshare-uts".to_string());
    if policy.network == SandboxNetworkPolicy::UnshareNet {
        args.push("--unshare-net".to_string());
    }
    if policy.die_with_parent {
        args.push("--die-with-parent".to_string());
    }
    if policy.new_session {
        args.push("--new-session".to_string());
    }

    args.push("--proc".to_string());
    args.push("/proc".to_string());
    args.push("--dev".to_string());
    args.push("/dev".to_string());

    let has_tmp_rw = policy
        .read_write_paths
        .iter()
        .any(|p| p == Path::new("/tmp"));
    if !has_tmp_rw {
        args.push("--tmpfs".to_string());
        args.push("/tmp".to_string());
    }

    if policy.include_system_runtime_ro {
        for sys_path in STANDARD_READ_ONLY_SYSTEM_PATHS {
            if *sys_path == "/dev/urandom" {
                continue; // Already exposed inside `--dev /dev`.
            }
            args.push("--ro-bind-try".to_string());
            args.push((*sys_path).to_string());
            args.push((*sys_path).to_string());
        }
    }

    for ro in policy
        .executable_paths
        .iter()
        .chain(policy.read_only_paths.iter())
    {
        let s = ro.to_string_lossy().into_owned();
        args.push("--ro-bind".to_string());
        args.push(s.clone());
        args.push(s);
    }

    for rw in &policy.read_write_paths {
        let s = rw.to_string_lossy().into_owned();
        args.push("--bind".to_string());
        args.push(s.clone());
        args.push(s);
    }

    args.push("--".to_string());
    args.push(program.to_string_lossy().into_owned());
    args.extend(program_args.iter().cloned());
    Ok(args)
}

/// Wraps `program` in a `bubblewrap` (`bwrap`) `Command` with `PR_SET_PDEATHSIG(SIGKILL)`
/// and the isolation flags defined in `policy`.
pub fn wrap_command_with_bwrap(
    policy: &LinuxSandboxPolicy,
    program: &Path,
    program_args: &[String],
) -> Result<Command, LinuxSandboxError> {
    let bwrap = locate_bwrap_binary().ok_or(LinuxSandboxError::BwrapNotFound)?;
    let args = build_bwrap_args(policy, program, program_args)?;
    let mut cmd = Command::new(bwrap);
    cmd.args(args);
    configure_child_death_signal(&mut cmd);
    Ok(cmd)
}

/// Applies the Landlock LSM filesystem boundary defined in `policy` to the current thread/process.
///
/// Matches `formal/policies/cloak-guest-boundary.yaml`: grants read-only access to system runtime
/// trees, executables, and explicitly approved input directories, and read-write access strictly
/// to explicit scratch directories and `/dev/null`. Fails closed when `policy.require_landlock`
/// is `true` and the kernel does not enforce the ruleset.
pub fn apply_landlock_to_current_process(
    policy: &LinuxSandboxPolicy,
) -> Result<LandlockEnforcement, LinuxSandboxError> {
    policy.validate()?;

    #[cfg(not(target_os = "linux"))]
    {
        if policy.require_landlock {
            Err(LinuxSandboxError::UnsupportedPlatform)
        } else {
            Ok(LandlockEnforcement::UnsupportedPlatform)
        }
    }

    #[cfg(target_os = "linux")]
    {
        use landlock::{
            ABI, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
            path_beneath_rules,
        };

        let abi = ABI::V5;
        let access_all = AccessFs::from_all(abi);
        let access_ro = AccessFs::from_read(abi);

        let ro_paths = policy.effective_read_only_paths();
        let rw_paths = policy.effective_read_write_paths();

        // Use best-effort ABI negotiation so Linux 5.13–6.10+ kernels enforce all supported
        // filesystem access rights, while still failing closed below if Landlock is NotEnforced.
        let ruleset = Ruleset::default()
            .handle_access(access_all)
            .map_err(|e| LinuxSandboxError::LandlockFailed(e.to_string()))?
            .create()
            .map_err(|e| LinuxSandboxError::LandlockFailed(e.to_string()))?
            .add_rules(path_beneath_rules(&ro_paths, access_ro))
            .map_err(|e| LinuxSandboxError::LandlockFailed(e.to_string()))?
            .add_rules(path_beneath_rules(&rw_paths, access_all))
            .map_err(|e| LinuxSandboxError::LandlockFailed(e.to_string()))?;

        let status = ruleset
            .restrict_self()
            .map_err(|e| LinuxSandboxError::LandlockFailed(e.to_string()))?;

        match status.ruleset {
            RulesetStatus::FullyEnforced => Ok(LandlockEnforcement::FullyEnforced),
            RulesetStatus::PartiallyEnforced => Ok(LandlockEnforcement::PartiallyEnforced),
            RulesetStatus::NotEnforced => {
                if policy.require_landlock {
                    Err(LinuxSandboxError::LandlockUnavailable(
                        "kernel did not enforce the Landlock ruleset".to_string(),
                    ))
                } else {
                    Ok(LandlockEnforcement::NotEnforced)
                }
            }
        }
    }
}

/// Attaches a Linux `pre_exec` hook applying Landlock (`policy`) and `PR_SET_PDEATHSIG(SIGKILL)`
/// to `cmd` prior to `execve`. Validates `policy` eagerly on all platforms.
pub fn configure_command_landlock(
    cmd: &mut Command,
    policy: &LinuxSandboxPolicy,
) -> Result<(), LinuxSandboxError> {
    policy.validate()?;
    configure_child_death_signal(cmd);

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;

        let cloned = policy.clone();
        // SAFETY: Applied strictly in the forked child before execve; fails closed by returning
        // an `io::Error` (aborting spawn) if Landlock setup fails when required.
        unsafe {
            cmd.pre_exec(move || {
                apply_landlock_to_current_process(&cloned).map_err(|e| {
                    io::Error::new(io::ErrorKind::PermissionDenied, e.to_string())
                })?;
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_validation_rejects_relative_traversal_and_broad_rw_paths() {
        let mut policy = LinuxSandboxPolicy::zero_egress_worker(
            "/usr/local/bin/worker",
            vec![PathBuf::from("/var/lib/cloak/models")],
            "/tmp/cloak-scratch",
        );
        assert!(policy.validate().is_ok());

        // Reject root read-write.
        policy.read_write_paths = vec![PathBuf::from("/")];
        assert!(matches!(
            policy.validate(),
            Err(LinuxSandboxError::InvalidPolicy(_))
        ));

        // Reject /etc read-write.
        policy.read_write_paths = vec![PathBuf::from("/etc")];
        assert!(matches!(
            policy.validate(),
            Err(LinuxSandboxError::InvalidPolicy(_))
        ));

        // Reject parent traversal.
        policy.read_write_paths = vec![PathBuf::from("/tmp/cloak/../escape")];
        assert!(matches!(
            policy.validate(),
            Err(LinuxSandboxError::InvalidPolicy(_))
        ));

        // Reject relative paths.
        policy.read_write_paths = vec![PathBuf::from("relative/scratch")];
        assert!(matches!(
            policy.validate(),
            Err(LinuxSandboxError::InvalidPolicy(_))
        ));
    }

    #[test]
    fn builds_hardened_bwrap_args_for_zero_egress_and_loopback_workers() {
        let zero_net = LinuxSandboxPolicy::zero_egress_worker(
            "/opt/cloak/bin/media-worker",
            vec![PathBuf::from("/home/user/photos")],
            "/tmp/cloak-media-scratch",
        );
        let args = build_bwrap_args(
            &zero_net,
            Path::new("/opt/cloak/bin/media-worker"),
            &["--index".to_string()],
        )
        .unwrap();

        assert!(args.contains(&"--unshare-net".to_string()));
        assert!(args.contains(&"--die-with-parent".to_string()));
        assert!(args.contains(&"--new-session".to_string()));
        assert!(args.contains(&"--ro-bind".to_string()));
        assert!(args.contains(&"--bind".to_string()));
        assert!(args.contains(&"/home/user/photos".to_string()));
        assert!(args.contains(&"/tmp/cloak-media-scratch".to_string()));
        let sep_idx = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[sep_idx + 1], "/opt/cloak/bin/media-worker");
        assert_eq!(args[sep_idx + 2], "--index");

        // Loopback inference worker preserves loopback (no `--unshare-net`).
        let llama = LinuxSandboxPolicy::local_inference_worker(
            "/opt/cloak/llama-runtime",
            "/var/lib/cloak/models",
            None,
        );
        let llama_args = build_bwrap_args(
            &llama,
            Path::new("/opt/cloak/llama-runtime/llama-server"),
            &["--host".to_string(), "127.0.0.1".to_string()],
        )
        .unwrap();
        assert!(!llama_args.contains(&"--unshare-net".to_string()));
        assert!(llama_args.contains(&"--die-with-parent".to_string()));
    }

    #[test]
    fn probe_reports_honest_capabilities_on_current_platform() {
        let caps = probe_linux_sandbox_capabilities();
        assert!(!caps.summary.is_empty());
        #[cfg(not(target_os = "linux"))]
        {
            assert!(!caps.supported_os);
            assert!(caps.landlock_abi.is_none());
            assert!(!caps.has_full_worker_sandbox());

            // Non-required Landlock returns UnsupportedPlatform; required fails closed.
            let mut soft = LinuxSandboxPolicy::local_inference_worker(
                "/opt/cloak/runtime",
                "/opt/cloak/models",
                None,
            );
            assert_eq!(
                apply_landlock_to_current_process(&soft).unwrap(),
                LandlockEnforcement::UnsupportedPlatform
            );
            soft.require_landlock = true;
            assert!(matches!(
                apply_landlock_to_current_process(&soft),
                Err(LinuxSandboxError::UnsupportedPlatform)
            ));
        }
        #[cfg(target_os = "linux")]
        {
            assert!(caps.supported_os);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_landlock_blocks_writes_outside_scratch_directory() {
        let caps = probe_linux_sandbox_capabilities();
        if caps.landlock_abi.is_none() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let forbidden = tempfile::tempdir().unwrap();
        let scratch_path = scratch.path().canonicalize().unwrap();
        let forbidden_path = forbidden.path().canonicalize().unwrap();

        let policy = LinuxSandboxPolicy {
            executable_paths: vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")],
            read_only_paths: vec![forbidden_path.clone()],
            read_write_paths: vec![scratch_path.clone()],
            network: SandboxNetworkPolicy::LoopbackOnly,
            require_landlock: false,
            new_session: true,
            die_with_parent: true,
            include_system_runtime_ro: true,
        };

        // Allowed write inside scratch dir succeeds; write inside read-only dir fails with EACCES.
        let allowed_file = scratch_path.join("ok.txt");
        let denied_file = forbidden_path.join("denied.txt");
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            &format!(
                "echo ok > '{}' && ! (echo nope > '{}' 2>/dev/null)",
                allowed_file.display(),
                denied_file.display()
            ),
        ]);
        configure_command_landlock(&mut cmd, &policy).unwrap();
        let status = cmd.status().expect("run landlock-confined shell");
        assert!(status.success(), "Landlock should allow scratch write and reject RO write");
        assert!(allowed_file.exists());
        assert!(!denied_file.exists());
    }
}
