//! Shared Windows AppContainer process sandbox for Regents Cloak workers.
//!
//! Single fail-closed Win32 confinement seam shared across Privacy Pools v2, Orbio Incognito,
//! Offline Media, `cloak-share-worker`, and Stage 4 Aztec.

#[cfg(windows)]
mod win;
#[cfg(not(windows))]
mod win {
    use std::time::Duration;
    use crate::{AppContainerProbe, AppContainerSpawnSpec, ConfinedWinChild, NetworkCapabilityPolicy, SandboxError};
    pub(crate) struct WinChildInner;
    fn unsupported<T>() -> Result<T, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Windows AppContainer requires Windows".into()))
    }
    impl WinChildInner {
        pub(crate) fn wait_timeout(&mut self, _: Duration) -> Result<Option<u32>, SandboxError> { unsupported() }
        pub(crate) fn wait_infinite(&mut self) -> Result<u32, SandboxError> { unsupported() }
        pub(crate) fn kill(&mut self) -> Result<(), SandboxError> { unsupported() }
    }
    pub(crate) fn spawn(_: &AppContainerSpawnSpec) -> Result<ConfinedWinChild, SandboxError> { unsupported() }
    pub(crate) fn assert_self_confined(_: NetworkCapabilityPolicy) -> Result<(), SandboxError> { unsupported() }
    pub(crate) fn probe_support() -> AppContainerProbe {
        AppContainerProbe { supported: false, detail: "Windows AppContainer is only available on Windows hosts.".into() }
    }
}

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SYSTEM_ROOT_DEFAULTS: [&str; 3] = [r"c:\windows", r"c:\program files", r"c:\program files (x86)"];
const SYSTEM_ROOT_VARS: [&str; 4] = ["SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)"];
const SAFE_HOST_ENV_ALLOWLIST: [&str; 10] = [
    "SystemRoot",
    "WINDIR",
    "SystemDrive",
    "COMSPEC",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "USERPROFILE",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
];

/// Strictly isolated per-feature AppContainer profile identity (distinct derived SID per class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppContainerProfileId {
    DesktopAgent,
    DesktopGuest,
    PrivacyPoolsV2,
    OrbioIncognito,
    OfflineMedia,
    ModelShareDownload,
    ModelShareSeed,
    AztecHelper,
    CloakAgentWorker,
    CloakPassageSelector,
}

impl AppContainerProfileId {
    const fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::DesktopAgent => ("Regents.Cloak.DesktopAgent.v1", "Cloak Desktop Project Assistant"),
            Self::DesktopGuest => ("Regents.Cloak.DesktopGuest.v1", "Cloak Desktop Linux Guest"),
            Self::PrivacyPoolsV2 => ("Regents.Cloak.PrivacyPoolsV2.v1", "Cloak Privacy Pools v2 Worker"),
            Self::OrbioIncognito => ("Regents.Cloak.OrbioIncognito.v1", "Cloak Orbio Incognito Worker"),
            Self::OfflineMedia => ("Regents.Cloak.OfflineMedia.v1", "Cloak Offline Media Worker"),
            Self::ModelShareDownload => ("Regents.Cloak.ModelShareDownload.v1", "Cloak Model Share Download Worker"),
            Self::ModelShareSeed => ("Regents.Cloak.ModelShareSeed.v1", "Cloak Model Share Seed Worker"),
            Self::AztecHelper => ("Regents.Cloak.AztecHelper.v1", "Cloak Aztec Helper Worker"),
            Self::CloakAgentWorker => ("Regents.Cloak.AgentWorker.v1", "Cloak Project Agent Worker"),
            Self::CloakPassageSelector => ("Regents.Cloak.PassageSelector.v1", "Cloak Passage Selector Worker"),
        }
    }
    pub const fn name(self) -> &'static str { self.meta().0 }
    pub const fn display_name(self) -> &'static str { self.meta().1 }
}

/// Network capability grant enforced by Windows Filtering Platform on the AppContainer token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkCapabilityPolicy {
    /// `CapabilityCount = 0`: zero internet, zero LAN, zero loopback.
    ZeroNetwork,
    /// `WinCapabilityInternetClientSid`: outbound P2P download only, no inbound listener or loopback.
    P2pOutboundOnly,
    /// `WinCapabilityInternetClientSid` + `WinCapabilityInternetClientServerSid`: read-only P2P seed.
    P2pClientAndServer,
}

/// Standard I/O handle whitelist passed through `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdioPolicy {
    PipedStdioNullStderr,
    PipedAll,
    AllNull,
}

/// Launch specification for a Windows AppContainer-confined worker process.
#[derive(Debug, Clone)]
pub struct AppContainerSpawnSpec {
    pub profile: AppContainerProfileId,
    pub network: NetworkCapabilityPolicy,
    pub stdio: StdioPolicy,
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub working_dir: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub readonly_dirs: Vec<PathBuf>,
    pub readwrite_dirs: Vec<PathBuf>,
    pub max_active_processes: Option<u32>,
    pub max_job_memory_bytes: Option<usize>,
    pub allow_dynamic_code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContainerProbe {
    pub supported: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    InvalidSpec(String),
    UnsupportedPlatform(String),
    OsError { step: &'static str, code: i32, detail: String },
    VerificationFailed(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSpec(m) => write!(f, "invalid AppContainer sandbox spec: {m}"),
            Self::UnsupportedPlatform(m) => write!(f, "AppContainer sandbox unavailable: {m}"),
            Self::OsError { step, code, detail } => write!(f, "AppContainer {step} failed ({code}): {detail}"),
            Self::VerificationFailed(m) => write!(f, "AppContainer verification failed: {m}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// RAII handle for an active Windows AppContainer worker bound to a non-breakaway Job Object.
pub struct ConfinedWinChild {
    pid: u32,
    stdin: Option<File>,
    stdout: Option<File>,
    stderr_buf: Option<Arc<Mutex<Vec<u8>>>>,
    inner: win::WinChildInner,
}

impl ConfinedWinChild {
    pub fn pid(&self) -> u32 { self.pid }
    pub fn take_stdin(&mut self) -> Option<File> { self.stdin.take() }
    pub fn take_stdout(&mut self) -> Option<File> { self.stdout.take() }
    /// Returns up to 8 KiB of captured stderr when spawned with [`StdioPolicy::PipedAll`].
    pub fn stderr_tail(&self) -> String {
        self.stderr_buf
            .as_ref()
            .map(|b| String::from_utf8_lossy(&b.lock().unwrap_or_else(|e| e.into_inner())).into_owned())
            .unwrap_or_default()
    }
    pub fn try_wait(&mut self) -> Result<Option<u32>, SandboxError> { self.inner.wait_timeout(Duration::ZERO) }
    pub fn wait_timeout(&mut self, timeout: Duration) -> Result<Option<u32>, SandboxError> { self.inner.wait_timeout(timeout) }
    pub fn wait(&mut self) -> Result<u32, SandboxError> { self.inner.wait_infinite() }

    /// Waits up to `timeout` while polling `cancelled`; kills the Job Object on cancel or timeout.
    pub fn wait_cancellable(&mut self, timeout: Duration, mut cancelled: impl FnMut() -> bool) -> Result<Option<u32>, SandboxError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if cancelled() {
                let _ = self.kill();
                return Ok(None);
            }
            if let Some(code) = self.wait_timeout(Duration::from_millis(100))? {
                return Ok(Some(code));
            }
            if std::time::Instant::now() >= deadline {
                let _ = self.kill();
                return Err(SandboxError::OsError { step: "wait_cancellable", code: 258, detail: "timed out".into() });
            }
        }
    }

    pub fn kill(&mut self) -> Result<(), SandboxError> {
        drop(self.stdin.take());
        self.inner.kill()
    }
}

/// Spawns a child process inside the requested Windows AppContainer profile, verifies its kernel
/// token before resuming the main thread, and binds it to a non-breakaway kill-on-close Job Object.
pub fn spawn_in_appcontainer(spec: &AppContainerSpawnSpec) -> Result<ConfinedWinChild, SandboxError> {
    win::spawn(spec)
}

/// Shared launcher for zero-network Node.js stdio JSON-RPC workers (Privacy Pools v2, Orbio Incognito).
pub fn spawn_zero_network_node_worker(
    profile: AppContainerProfileId,
    node_bin: &Path,
    worker_script: &Path,
) -> Result<ConfinedWinChild, SandboxError> {
    let canon = std::fs::canonicalize(worker_script)
        .map_err(|e| SandboxError::InvalidSpec(format!("cannot canonicalize worker script: {e}")))?;
    let clean_script = strip_verbatim_and_reject_unc(&canon)?;
    let worker_root = if clean_script.parent().and_then(Path::file_name).is_some_and(|n| n == "src") {
        clean_script.parent().and_then(Path::parent)
    } else {
        clean_script.parent()
    }
    .ok_or_else(|| SandboxError::InvalidSpec("worker script has no parent directory".into()))?
    .to_path_buf();
    spawn_in_appcontainer(&AppContainerSpawnSpec {
        profile,
        network: NetworkCapabilityPolicy::ZeroNetwork,
        stdio: StdioPolicy::PipedAll,
        executable: node_bin.to_path_buf(),
        // `worker_script` is already canonicalized and verified non-reparse above; skipping
        // Node's JS `realpathSync` ancestor walk avoids `EPERM` on restricted drive/parent dirs.
        args: vec![
            OsString::from("--preserve-symlinks"),
            OsString::from("--preserve-symlinks-main"),
            clean_script.into_os_string(),
        ],
        working_dir: worker_root.clone(),
        env: vec![(OsString::from("NODE_NO_WARNINGS"), OsString::from("1"))],
        readonly_dirs: vec![worker_root],
        readwrite_dirs: Vec::new(),
        max_active_processes: Some(1),
        max_job_memory_bytes: None,
        allow_dynamic_code: true,
    })
}

/// Queries the Windows kernel token directly to confirm AppContainer confinement (never trusts env vars).
pub fn assert_current_process_in_appcontainer(expected_net: NetworkCapabilityPolicy) -> Result<(), SandboxError> {
    win::assert_self_confined(expected_net)
}

/// Probes whether this Windows host can derive and enforce AppContainer profiles.
pub fn probe_appcontainer_support() -> AppContainerProbe { win::probe_support() }

/// Strips the Windows `\\?\` verbatim drive prefix while refusing UNC/remote network paths.
pub fn strip_verbatim_and_reject_unc(path: &Path) -> Result<PathBuf, SandboxError> {
    let raw = path.to_string_lossy();
    if raw.contains('\0') {
        return Err(SandboxError::InvalidSpec("path contains NUL byte".into()));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return Ok(PathBuf::from(rest));
        }
        return Err(SandboxError::InvalidSpec(format!("refusing verbatim non-drive path: {raw}")));
    }
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err(SandboxError::InvalidSpec(format!("refusing UNC/network path: {raw}")));
    }
    Ok(path.to_path_buf())
}

fn normalize_win_key(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', r"\");
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_owned();
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_ascii_lowercase()
}

fn env_roots(vars: &[&str]) -> Vec<String> {
    vars.iter()
        .filter_map(std::env::var_os)
        .map(|val| normalize_win_key(Path::new(&val)))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Rejects broad system or user-profile roots from receiving AppContainer NTFS ACL grants.
pub fn is_forbidden_broad_root(path: &Path) -> bool {
    let norm = normalize_win_key(path);
    let b = norm.as_bytes();
    let is_drive = (b.len() == 2 || (b.len() == 3 && b[2] == b'\\')) && b[0].is_ascii_alphabetic() && b[1] == b':';
    if norm.is_empty() || norm == r"\" || is_drive || SYSTEM_ROOT_DEFAULTS.contains(&norm.as_str()) {
        return true;
    }
    if matches!(norm.as_str(), r"c:\users" | r"c:\windows\system32") {
        return true;
    }
    let vars = ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)"];
    env_roots(&vars).contains(&norm)
        || env_roots(&["LOCALAPPDATA", "APPDATA"]).iter().any(|r| norm == format!(r"{r}\regents\cloak"))
        || env_roots(&["USERPROFILE"]).iter().any(|r| norm == format!(r"{r}\.cloak"))
}

/// Returns true when `path` lies inside a Windows system/Program Files tree already readable by AppContainer.
pub fn is_system_readonly_dir(path: &Path) -> bool {
    let norm = normalize_win_key(path);
    SYSTEM_ROOT_DEFAULTS
        .iter()
        .map(|s| (*s).to_string())
        .chain(env_roots(&SYSTEM_ROOT_VARS))
        .any(|r| norm == r || norm.strip_prefix(&r).is_some_and(|rest| rest.starts_with('\\')))
}

fn os_to_utf16(s: &OsStr) -> Result<Vec<u16>, SandboxError> {
    #[cfg(windows)]
    let units: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(s).collect();
    #[cfg(not(windows))]
    let units: Vec<u16> = s.to_string_lossy().encode_utf16().collect();
    if units.contains(&0) {
        return Err(SandboxError::InvalidSpec("argument or env contains NUL character".into()));
    }
    Ok(units)
}

/// Encodes one argument using standard Windows CRT (`CommandLineToArgvW`) quoting rules.
pub fn quote_windows_arg_utf16(arg: &OsStr) -> Result<Vec<u16>, SandboxError> {
    let units = os_to_utf16(arg)?;
    if !units.is_empty() && !units.iter().any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16) {
        return Ok(units);
    }
    let mut out = Vec::with_capacity(units.len() + 4);
    out.push(b'"' as u16);
    let mut slashes = 0usize;
    for u in units {
        if u == b'\\' as u16 {
            slashes += 1;
        } else if u == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
            out.push(b'"' as u16);
            slashes = 0;
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
            slashes = 0;
            out.push(u);
        }
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    Ok(out)
}

/// Builds a NUL-terminated UTF-16 `lpCommandLine` buffer for `CreateProcessW`.
pub fn build_windows_command_line(exe: &Path, args: &[OsString]) -> Result<Vec<u16>, SandboxError> {
    let mut cmd = quote_windows_arg_utf16(exe.as_os_str())?;
    for arg in args {
        cmd.push(b' ' as u16);
        cmd.extend(quote_windows_arg_utf16(arg)?);
    }
    cmd.push(0);
    Ok(cmd)
}

/// Builds the minimal sanitized base environment for AppContainer children.
///
/// Copies only the non-secret Windows OS/profile allowlist required by `CreateProcessW`'s
/// AppContainer environment setup (`BasepAppContainerEnvironmentExtension` fails with
/// `ERROR_ENVVAR_NOT_FOUND` (203) if `LOCALAPPDATA`/`USERPROFILE`/`TEMP`/`TMP` are missing),
/// locks `PATH` to `<SystemRoot>\System32`, and redirects `TEMP`/`TMP` to `readwrite_dirs[0]`.
pub fn default_minimal_env(readwrite_dirs: &[PathBuf]) -> Vec<(OsString, OsString)> {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| sys_root.clone());
    let sys_drive = std::env::var_os("SystemDrive").unwrap_or_else(|| OsString::from("C:"));
    let mut env = vec![
        (OsString::from("SystemRoot"), sys_root.clone()),
        (OsString::from("WINDIR"), windir),
        (OsString::from("SystemDrive"), sys_drive),
        (OsString::from("PATH"), PathBuf::from(&sys_root).join("System32").into_os_string()),
    ];
    let (mut has_temp, mut has_tmp) = (false, false);
    for key in SAFE_HOST_ENV_ALLOWLIST {
        if matches!(key, "SystemRoot" | "WINDIR" | "SystemDrive") {
            continue;
        }
        if let Some(val) = std::env::var_os(key) {
            has_temp |= key == "TEMP";
            has_tmp |= key == "TMP";
            env.push((OsString::from(key), val));
        }
    }
    if let Some(scratch) = readwrite_dirs.first() {
        let val = scratch.as_os_str().to_os_string();
        env.extend([(OsString::from("TEMP"), val.clone()), (OsString::from("TMP"), val)]);
    } else {
        let fallback = PathBuf::from(&sys_root).join("Temp").into_os_string();
        if !has_temp {
            env.push((OsString::from("TEMP"), fallback.clone()));
        }
        if !has_tmp {
            env.push((OsString::from("TMP"), fallback));
        }
    }
    env
}

/// Builds a case-insensitively sorted, double-NUL-terminated `CREATE_UNICODE_ENVIRONMENT` block.
pub fn build_unicode_env_block(
    base: &[(OsString, OsString)],
    extra: &[(OsString, OsString)],
) -> Result<Vec<u16>, SandboxError> {
    let mut merged: BTreeMap<String, (Vec<u16>, Vec<u16>)> = BTreeMap::new();
    for (k, v) in base.iter().chain(extra.iter()) {
        let (ku, vu) = (os_to_utf16(k)?, os_to_utf16(v)?);
        if ku.is_empty() || ku.contains(&(b'=' as u16)) {
            return Err(SandboxError::InvalidSpec("invalid environment variable name".into()));
        }
        merged.insert(k.to_string_lossy().to_ascii_uppercase(), (ku, vu));
    }
    let mut block = Vec::new();
    for (k, v) in merged.into_values() {
        block.extend(k);
        block.push(b'=' as u16);
        block.extend(v);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_arg_quoting_handles_spaces_quotes_and_trailing_backslashes() {
        let decode = |u: Vec<u16>| String::from_utf16(&u).unwrap();
        assert_eq!(decode(quote_windows_arg_utf16(OsStr::new("plain")).unwrap()), "plain");
        assert_eq!(decode(quote_windows_arg_utf16(OsStr::new("")).unwrap()), "\"\"");
        assert_eq!(decode(quote_windows_arg_utf16(OsStr::new(r"C:\My Dir\")).unwrap()), r#""C:\My Dir\\""#);
        assert_eq!(decode(quote_windows_arg_utf16(OsStr::new(r#"a\"b"#)).unwrap()), r#""a\\\"b""#);
        assert!(quote_windows_arg_utf16(OsStr::new("bad\0arg")).is_err());
    }

    #[test]
    fn path_validation_strips_verbatim_drive_and_rejects_unc_and_broad_roots() {
        assert_eq!(
            strip_verbatim_and_reject_unc(Path::new(r"\\?\C:\Cloak\pack")).unwrap(),
            PathBuf::from(r"C:\Cloak\pack")
        );
        assert!(strip_verbatim_and_reject_unc(Path::new(r"\\?\UNC\evil\share")).is_err());
        assert!(strip_verbatim_and_reject_unc(Path::new(r"\\evil\share")).is_err());
        for bad in [r"C:\", r"C:\Users", r"C:\Windows", r"C:\Program Files"] {
            assert!(is_forbidden_broad_root(Path::new(bad)), "{bad} must be rejected");
        }
        for (var, suffix) in [("LOCALAPPDATA", r"Regents\Cloak"), ("APPDATA", r"Regents\Cloak"), ("USERPROFILE", ".cloak")] {
            if let Some(root) = std::env::var_os(var) {
                let p = PathBuf::from(root).join(suffix);
                assert!(is_forbidden_broad_root(&p), "{} must be rejected", p.display());
            }
        }
        assert!(!is_forbidden_broad_root(Path::new(r"C:\CloakWorkers\staging\job-1")));
        assert!(is_system_readonly_dir(Path::new(r"C:\Program Files\nodejs")));
        assert!(!is_system_readonly_dir(Path::new(r"D:\a\cloak\workers\orbio")));
    }

    #[test]
    fn unicode_env_block_is_sorted_overrides_case_insensitively_and_rejects_bad_keys() {
        let base = vec![
            (OsString::from("SystemRoot"), OsString::from(r"C:\Windows")),
            (OsString::from("PATH"), OsString::from(r"C:\Windows\System32")),
        ];
        let extra = vec![
            (OsString::from("path"), OsString::from(r"C:\Custom")),
            (OsString::from("NODE_NO_WARNINGS"), OsString::from("1")),
        ];
        let block = build_unicode_env_block(&base, &extra).unwrap();
        assert!(block.ends_with(&[0, 0]));
        let text = String::from_utf16(&block[..block.len() - 2]).unwrap();
        let entries: Vec<&str> = text.split('\0').collect();
        assert_eq!(entries, vec!["NODE_NO_WARNINGS=1", r"path=C:\Custom", r"SystemRoot=C:\Windows"]);
        assert!(build_unicode_env_block(&[], &[(OsString::from("BAD=KEY"), OsString::from("1"))]).is_err());
    }

    #[test]
    fn default_minimal_env_locks_path_redirects_temp_and_excludes_secrets() {
        let scratch = PathBuf::from(r"C:\CloakWorkers\scratch\job-1");
        let block = build_unicode_env_block(&default_minimal_env(&[scratch]), &[]).unwrap();
        let text = String::from_utf16(&block[..block.len() - 2]).unwrap();
        let entries: Vec<&str> = text.split('\0').collect();
        assert!(entries.iter().any(|e| e.starts_with("SystemRoot=")));
        assert!(entries.iter().any(|e| e.starts_with("PATH=") && e.ends_with("System32")));
        assert!(entries.contains(&r"TEMP=C:\CloakWorkers\scratch\job-1"));
        assert!(entries.contains(&r"TMP=C:\CloakWorkers\scratch\job-1"));
        assert!(!entries.iter().any(|e| e.starts_with("CLOAK_") || e.starts_with("GITHUB_")));
    }
}
