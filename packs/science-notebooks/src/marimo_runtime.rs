//! Managed loopback `marimo` runtime discovery, port reservation, `/health` probing,
//! isolated venv installer, token-redacting log pipes, symlink-safe `.ipynb`/`.py` importer,
//! and supervised child-process teardown for the `science-notebooks` pack.
//!
//! Zero GPUI or `cloak-desktop-service` dependencies — the desktop Notebooks page stays a
//! pure presentation and window-lifecycle view.

use cloak_core::darkbloom_mcp::{LoopbackHttpError, LoopbackHttpLimits, loopback_http_request_raw};
use cloak_core::notebooks::{
    MarimoExportFormat, MarimoServerLaunchSpec, NotebookDocument, NotebookLibrarySnapshot,
    NotebookNetworkPolicy, NotebookRuntimeKind, NotebookService, NotebookTemplateKind,
    NotebookTrustLevel, PINNED_MARIMO_VERSION, PINNED_PYTHON_VERSION, trust_allows_runtime,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path, user_home_dir,
};
use cloak_core::{ProcessJobObject, TorSocksResolver, spawn_managed_child};
use cloak_pack_sdk::path_safety::{
    end_truncate, is_regular_non_symlink, middle_truncate, reject_windows_reparse_points,
    wipe_secret_string,
};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub const MAX_NOTEBOOK_IMPORT_BYTES: u64 = 4 * 1024 * 1024;
pub const DEFAULT_MARIMO_LOOPBACK_PORT: u16 = 2718;
pub const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(180);
pub const MARIMO_START_TIMEOUT: Duration = Duration::from_secs(20);
pub const MARIMO_POLL_INTERVAL: Duration = Duration::from_millis(160);
pub const MARIMO_MONITOR_INTERVAL: Duration = Duration::from_millis(260);
pub const MAX_SESSION_LOG_LINES: usize = 120;
pub const MAX_LOG_LINE_BYTES: usize = 4_096;
pub const INSTALL_OFFLINE: &str =
    "Switch out of Local Only or Offline mode in Settings to install marimo.";
pub const INSTALL_TOR: &str =
    "Start Tor in Settings before installing marimo in Anonymous Cloud mode.";
pub const INLINE_EXEC_HONESTY_NOTE: &str = "Interactive Python cell execution runs in the local \
    loopback marimo session opened in your default browser (GPUI is a pure-GPU native interface \
    with no embedded webview engine). Source inspection, inline cell edits, diff review, and \
    template creation work directly here.";

const PROXY_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

pub type ChildProc = (Option<Child>, Option<ProcessJobObject>);
pub type NotebookMutation = Result<(NotebookLibrarySnapshot, Option<String>, String), String>;

fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_utc_hms() -> String {
    chrono::Utc::now().format("%H:%M:%S UTC").to_string()
}

fn venv_bin_dir() -> &'static str {
    if cfg!(windows) { "Scripts" } else { "bin" }
}

fn executable_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_owned()
    }
}

/// Session authentication token kept strictly in memory; never formatted or persisted.
pub struct EphemeralSessionToken(String);

impl EphemeralSessionToken {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn clone_token(&self) -> Self {
        Self(self.0.clone())
    }
}

impl fmt::Debug for EphemeralSessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for EphemeralSessionToken {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[derive(Default, Clone, Debug)]
pub struct RuntimeProbeSnapshot {
    pub marimo_bin: Option<PathBuf>,
    pub python_bin: Option<PathBuf>,
    pub uv_bin: Option<PathBuf>,
    pub configured_port: u16,
    pub external_port_ready: bool,
    pub checked_at_utc: String,
}

impl RuntimeProbeSnapshot {
    pub fn with_default_port() -> Self {
        Self {
            configured_port: DEFAULT_MARIMO_LOOPBACK_PORT,
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub struct MarimoSpawnSlots {
    pub cancel: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
    job: Mutex<Option<ProcessJobObject>>,
}

impl MarimoSpawnSlots {
    pub fn take_for_shutdown(&self) -> ChildProc {
        self.cancel.store(true, Ordering::SeqCst);
        (
            lock_unpoison(&self.child).take(),
            lock_unpoison(&self.job).take(),
        )
    }

    pub fn poll_child_exit(&self) -> Option<ExitStatus> {
        let mut g = lock_unpoison(&self.child);
        let status = g.as_mut().and_then(|c| c.try_wait().ok().flatten());
        if status.is_some() {
            *g = None;
        }
        status
    }
}

pub struct ManagedMarimoHandle(Arc<MarimoSpawnSlots>);

impl ManagedMarimoHandle {
    pub fn new(slots: Arc<MarimoSpawnSlots>) -> Self {
        Self(slots)
    }

    pub fn take_for_shutdown(&self) -> ChildProc {
        self.0.take_for_shutdown()
    }
}

impl Drop for ManagedMarimoHandle {
    fn drop(&mut self) {
        let (child, job) = self.0.take_for_shutdown();
        terminate_child(child, job, false);
    }
}

pub fn kill_child_now(child: &mut Option<Child>, job: Option<&ProcessJobObject>) {
    if let Some(j) = job {
        j.terminate_all();
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if job.is_none()
        && let Some(c) = child.as_ref()
    {
        let pid = c.id();
        if pid > 1 && pid <= i32::MAX as u32 && pid != std::process::id() {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: managed child owns its process group on macOS/Linux; `pid` is validated.
            unsafe {
                let _ = kill(-(pid as i32), 9);
            }
        }
    }
    if let Some(c) = child.as_mut() {
        let _ = c.kill();
    }
}

pub fn terminate_child(mut child: Option<Child>, job: Option<ProcessJobObject>, blocking: bool) {
    kill_child_now(&mut child, job.as_ref());
    let Some(mut c) = child else { return };
    if blocking {
        let _ = c.wait();
    } else if c.try_wait().ok().flatten().is_none() {
        let _ = std::thread::Builder::new()
            .name("cloak-marimo-reap".into())
            .spawn(move || {
                let _ = c.wait();
            });
    }
}

pub fn runtime_kind_label(kind: NotebookRuntimeKind) -> &'static str {
    match kind {
        NotebookRuntimeKind::LocalPython => "Local Python",
        NotebookRuntimeKind::SealedVm => "Sealed VM",
        NotebookRuntimeKind::Wasm => "WASM",
    }
}

pub fn notebook_network_label(policy: &NotebookNetworkPolicy) -> String {
    match policy {
        NotebookNetworkPolicy::Off => "Off. Local Python sets loopback proxy environment variables \
            and HF_HUB_OFFLINE=1. These settings are advisory and provide no OS-level network sandbox."
            .into(),
        NotebookNetworkPolicy::ApprovedDomains(d) => format!("Approved domains ({})", d.len()),
        NotebookNetworkPolicy::UserApproved => "User-approved outbound access".into(),
    }
}

pub fn notebook_trust_label(trust: NotebookTrustLevel) -> &'static str {
    match trust {
        NotebookTrustLevel::SourceOnly => "Source only",
        NotebookTrustLevel::Wasm => "WebAssembly",
        NotebookTrustLevel::Sealed => "Sealed VM",
        NotebookTrustLevel::LocalTrusted => "Local trusted",
    }
}

pub fn open_checked_notebook(
    data_dir: &Path,
    doc_id: &str,
    expected_rev: u64,
    verb: &str,
) -> Result<NotebookService, String> {
    let svc = NotebookService::open_live(data_dir).map_err(|e| e.to_string())?;
    let cur = svc.get(doc_id).map_err(|e| e.to_string())?;
    if cur.local_document_revision != expected_rev {
        return Err(format!(
            "Notebook changed to revision {} {verb}; reload first.",
            cur.local_document_revision
        ));
    }
    Ok(svc)
}

pub fn next_new_cell_id(doc: &NotebookDocument) -> String {
    (doc.cells.len() + 1..)
        .map(|n| format!("cell-{n}"))
        .find(|cand| !doc.cells.iter().any(|c| &c.cell_id == cand))
        .unwrap_or_else(|| "cell-1".into())
}

pub fn persist_inline_cell_edit(
    data_dir: &Path,
    key: &(String, String),
    code: &str,
    expected_rev: u64,
    commit_now: bool,
    running_here: bool,
) -> NotebookMutation {
    let (doc_id, cell_id) = key;
    let mut svc = open_checked_notebook(data_dir, doc_id, expected_rev, "before saving cell edit")?;
    let rationale = if commit_now {
        "Saved inline edit from Cloak Notebooks"
    } else {
        "Staged inline edit from Cloak Notebooks"
    };
    let prop = svc
        .propose_cell_edit(doc_id, cell_id, code, rationale, "user", false)
        .map_err(|e| format!("Could not stage cell edit: {e}"))?;
    let msg = if commit_now {
        let doc = svc
            .commit_cell_edits(doc_id, &prop.proposal_id, false)
            .map_err(|e| format!("Could not commit cell edit: {e}"))?;
        let hint = if running_here {
            " Reload the browser tab or restart the session to pick up disk edits."
        } else {
            ""
        };
        format!(
            "Saved cell '{cell_id}' to '{}' (rev {}).{hint}",
            doc.title, doc.local_document_revision
        )
    } else {
        let doc = svc.get(doc_id).map_err(|e| e.to_string())?;
        format!(
            "Staged cell '{cell_id}' edit in the diff gutter for '{}'. Review and click Commit Edit to save.",
            doc.title
        )
    };
    Ok((svc.snapshot(), None, msg))
}

pub fn import_local_notebook_file(
    data_dir: &Path,
    path: &Path,
) -> Result<(NotebookLibrarySnapshot, NotebookDocument), String> {
    if !path.is_absolute() {
        return Err("Enter an absolute local path to a .ipynb or .py file.".into());
    }
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    if ext != "ipynb" && ext != "py" {
        return Err("Only .ipynb and .py files can be imported as local notebooks.".into());
    }
    reject_windows_reparse_points(path, "Reparse points are refused for notebook import.")?;
    let bytes =
        read_bounded_regular_file_if_present(path, MAX_NOTEBOOK_IMPORT_BYTES, "notebook import")
            .map_err(|e| {
                if e.kind() != std::io::ErrorKind::PermissionDenied {
                    return format!("Could not read notebook file: {e}");
                }
                let msg = e.to_string();
                if msg.contains("symlink") || msg.contains("parent traversal") {
                    "Symbolic links and parent traversal paths are refused for notebook import."
                        .to_owned()
                } else {
                    "Permission denied while reading notebook file.".to_owned()
                }
            })?
            .ok_or_else(|| format!("File not found ({}).", path.display()))?;
    if bytes.is_empty() {
        return Err("Notebook import file must be non-empty and under 4 MB.".into());
    }
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported Notebook");
    let mut svc = NotebookService::open_live(data_dir).map_err(|e| e.to_string())?;
    let doc = if ext == "ipynb" {
        svc.import_ipynb(title, &bytes)
    } else {
        svc.import_python_script(title, &bytes)
    }
    .map_err(|e| e.to_string())?;
    Ok((svc.snapshot(), doc))
}

fn is_executable_file(path: &Path, strict_no_symlink: bool) -> bool {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let (m, canon_parent) = if strict_no_symlink {
        if reject_symlink_path(path).is_err()
            || reject_windows_reparse_points(path, "reparse").is_err()
        {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        (meta, None)
    } else {
        let Ok(canon) = fs::canonicalize(path) else {
            return false;
        };
        let Ok(meta) = fs::metadata(&canon) else {
            return false;
        };
        (meta, canon.parent().map(Path::to_path_buf))
    };
    let is_regular = !(strict_no_symlink && m.file_type().is_symlink()) && m.is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = m.permissions().mode();
        is_regular
            && (mode & 0o111) != 0
            && (mode & 0o002) == 0
            && !canon_parent.is_some_and(|parent| {
                fs::metadata(&parent).is_ok_and(|pm| (pm.permissions().mode() & 0o002) != 0)
            })
    }
    #[cfg(not(unix))]
    {
        let _ = canon_parent;
        is_regular
    }
}

#[derive(Clone, Copy)]
enum LocalBin {
    Marimo,
    Python,
    Uv,
}

fn find_local_bin(bin: LocalBin, data_dir: &Path) -> Option<PathBuf> {
    let names: &[&str] = match (bin, cfg!(windows)) {
        (LocalBin::Marimo, true) => &["marimo.exe", "marimo.cmd"],
        (LocalBin::Marimo, false) => &["marimo"],
        (LocalBin::Python, true) => &["python.exe", "python3.exe"],
        (LocalBin::Python, false) => &["python3", "python"],
        (LocalBin::Uv, true) => &["uv.exe"],
        (LocalBin::Uv, false) => &["uv"],
    };
    find_local_executable(names, data_dir)
}

pub fn marimo_install_command(has_uv: bool, has_python: bool) -> String {
    let installer = if has_uv || !has_python {
        "uv tool"
    } else {
        "python3 -m pip"
    };
    format!("{installer} install marimo=={PINNED_MARIMO_VERSION}")
}

fn find_local_executable(bin_names: &[&str], data_dir: &Path) -> Option<PathBuf> {
    const PACK_DIRS: &[&str] = &[
        "packs/notebooks/bin",
        "packs/notebooks/Scripts",
        "packs/notebooks/.venv/bin",
        "packs/notebooks/.venv/Scripts",
        "packs/notebooks",
        "runtime/notebooks/bin",
        "runtime/notebooks/Scripts",
        "runtime/notebooks/.venv/bin",
        "runtime/notebooks/.venv/Scripts",
    ];
    let find_in = |dir: &Path, strict| {
        bin_names
            .iter()
            .map(|n| dir.join(n))
            .find(|p| is_executable_file(p, strict))
    };
    if let Some(f) = PACK_DIRS
        .iter()
        .find_map(|rel| find_in(&data_dir.join(rel), true))
    {
        return Some(f);
    }
    let sub = venv_bin_dir();
    let abs_env = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
    };
    let mut dirs = Vec::new();
    if let Some(r) = abs_env("VIRTUAL_ENV") {
        dirs.push(r.join(sub));
    }
    if cfg!(windows)
        && let Some(r) = abs_env("APPDATA")
    {
        dirs.push(r.join("uv").join("tools").join("marimo").join("Scripts"));
    }
    if let Some(home) = user_home_dir() {
        dirs.extend([
            home.join(".local/share/uv/tools/marimo").join(sub),
            home.join(".local/bin"),
        ]);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var).filter(|d| d.is_absolute()));
    }
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs.iter().find_map(|dir| find_in(dir, false))
}

fn configured_marimo_env_port() -> Option<u16> {
    std::env::var("CLOAK_MARIMO_LOOPBACK_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
}

pub fn configured_marimo_loopback_port() -> u16 {
    configured_marimo_env_port().unwrap_or(DEFAULT_MARIMO_LOOPBACK_PORT)
}

fn choose_managed_loopback_port() -> Result<u16, String> {
    if let Some(port) = configured_marimo_env_port() {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map(|_| port)
            .map_err(|_| {
                format!(
                    "Configured CLOAK_MARIMO_LOOPBACK_PORT ({port}) is already in use on 127.0.0.1."
                )
            });
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("Could not reserve an ephemeral 127.0.0.1 port: {e}"))?
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("Could not inspect reserved 127.0.0.1 port: {e}"))
}

fn probe_loopback_http_path(port: u16, path: &str, timeout: Duration) -> Option<bool> {
    let limits = LoopbackHttpLimits {
        max_header_bytes: 16 * 1024,
        max_body_bytes: 64 * 1024,
        connect_timeout: timeout,
        read_slice: timeout,
        reject_redirects: false,
        deadline: Instant::now() + timeout,
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    match loopback_http_request_raw(addr, "GET", path, &[], &[], limits, None) {
        Ok(resp) if (200..400).contains(&resp.status) => Some(true),
        Err(LoopbackHttpError::Unreachable) => None,
        _ => Some(false),
    }
}

pub fn probe_loopback_marimo_ready(port: u16) -> bool {
    port > 0
        && match probe_loopback_http_path(port, "/health", PROBE_IO_TIMEOUT) {
            Some(ready) => {
                ready || probe_loopback_http_path(port, "/", PROBE_IO_TIMEOUT) == Some(true)
            }
            None => false,
        }
}

pub fn run_runtime_probe_blocking(
    data_dir: &Path,
    skip_port: Option<u16>,
    cancel: &AtomicBool,
) -> RuntimeProbeSnapshot {
    let mut probe = RuntimeProbeSnapshot {
        configured_port: configured_marimo_loopback_port(),
        ..RuntimeProbeSnapshot::default()
    };
    if cancel.load(Ordering::Acquire) {
        return probe;
    }
    probe.marimo_bin = find_local_bin(LocalBin::Marimo, data_dir);
    probe.python_bin = find_local_bin(LocalBin::Python, data_dir);
    probe.uv_bin = find_local_bin(LocalBin::Uv, data_dir);
    if !cancel.load(Ordering::Acquire) {
        probe.external_port_ready = skip_port != Some(probe.configured_port)
            && probe_loopback_marimo_ready(probe.configured_port);
        probe.checked_at_utc = now_utc_hms();
    }
    probe
}

fn has_non_symlink_pack(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && reject_windows_reparse_points(path, "reparse").is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink())
}

fn build_clean_child_path(bin: &Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = bin.parent().map(Path::to_path_buf).into_iter().collect();
    if cfg!(windows) {
        let root = std::env::var_os("SYSTEMROOT")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        dirs.extend([root.join("System32"), root]);
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn apply_windows_child_env(cmd: &mut Command, profile: &Path, tmp: &Path, extra_keys: &[&str]) {
    if !cfg!(windows) {
        return;
    }
    for key in extra_keys {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.envs([
        ("USERPROFILE", profile.as_os_str()),
        ("TEMP", tmp.as_os_str()),
        ("TMP", tmp.as_os_str()),
    ]);
}

fn validate_loopback_host_args(spec: &MarimoServerLaunchSpec) -> bool {
    if spec.host != "127.0.0.1" {
        return false;
    }
    let (mut saw_host, mut args) = (false, spec.args.iter().map(String::as_str));
    while let Some(arg) = args.next() {
        match arg {
            "0.0.0.0" | "::" | "[::]" | "0:0:0:0:0:0:0:0" => return false,
            "--host" if args.next() != Some("127.0.0.1") => return false,
            "--host" | "--host=127.0.0.1" => saw_host = true,
            _ if arg.starts_with("--host=") => return false,
            _ => {}
        }
    }
    saw_host
}

fn build_marimo_command(
    marimo_bin: &Path,
    spec: &MarimoServerLaunchSpec,
    network_policy: &NotebookNetworkPolicy,
) -> Result<Command, String> {
    if !validate_loopback_host_args(spec) {
        return Err("Refused launch: marimo must bind strictly to 127.0.0.1.".into());
    }
    if spec.has_forbidden_secret_env() {
        return Err("Refused launch: forbidden secret environment key detected.".into());
    }
    let mut cmd = Command::new(marimo_bin);
    cmd.args(&spec.args)
        .current_dir(&spec.workspace_dir)
        .env_clear();
    for (k, v) in &spec.env {
        if !matches!(
            k.to_ascii_uppercase().as_str(),
            "PATH" | "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY"
        ) {
            cmd.env(k, v);
        }
    }
    for key in PROXY_ENV_KEYS {
        cmd.env_remove(key);
    }
    cmd.env("PATH", build_clean_child_path(marimo_bin));
    let tmp = spec.workspace_dir.join("tmp");
    apply_windows_child_env(
        &mut cmd,
        &spec.workspace_dir,
        &tmp,
        &["SYSTEMROOT", "SystemDrive", "COMSPEC", "PATHEXT", "WINDIR"],
    );
    if let Some(venv_root) = marimo_bin.parent().and_then(Path::parent)
        && venv_root.join("pyvenv.cfg").is_file()
    {
        cmd.env("VIRTUAL_ENV", venv_root);
    }
    cmd.envs([
        ("PYTHONUNBUFFERED", "1"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PYTHONUTF8", "1"),
        ("MARIMO_SKIP_UPDATE_CHECK", "1"),
        ("DO_NOT_TRACK", "1"),
    ]);
    if *network_policy == NotebookNetworkPolicy::Off {
        // `env_clear()` already stripped host proxies; preserve loopback blackhole & bypass.
        let blackhole = |k: &str, fb: &str| {
            spec.env
                .get(k)
                .map(String::as_str)
                .filter(|v| matches!(*v, "http://127.0.0.1:0" | "http://127.0.0.1:9"))
                .unwrap_or(fb)
                .to_owned()
        };
        let http_p = blackhole("HTTP_PROXY", "http://127.0.0.1:0");
        let https_p = blackhole("HTTPS_PROXY", &http_p);
        let no_proxy = spec
            .env
            .get("NO_PROXY")
            .map(String::as_str)
            .filter(|v| {
                let hosts: Vec<_> = v.split(',').map(str::trim).collect();
                hosts.contains(&"127.0.0.1")
                    && hosts.iter().any(|h| h.eq_ignore_ascii_case("localhost"))
                    && hosts.iter().all(|h| {
                        matches!(*h, "127.0.0.1" | "::1") || h.eq_ignore_ascii_case("localhost")
                    })
            })
            .unwrap_or("127.0.0.1,localhost");
        cmd.envs([
            ("HF_HUB_OFFLINE", "1"),
            ("HTTP_PROXY", &http_p),
            ("HTTPS_PROXY", &https_p),
            ("http_proxy", &http_p),
            ("https_proxy", &https_p),
            ("NO_PROXY", no_proxy),
            ("no_proxy", no_proxy),
        ]);
    }
    Ok(cmd)
}

fn configure_marimo_stdio(cmd: &mut Command) {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
}

fn secret_value_end(value: &str, delimiter: u8) -> Option<usize> {
    if delimiter == 0 {
        value.find(|c: char| {
            c.is_whitespace() || matches!(c, '&' | '#' | '"' | '\'' | ')' | ']' | ',' | ';')
        })
    } else {
        value.find(delimiter as char)
    }
}

fn redact_query_secret(input: &str, key: &str, require_delim_before: bool) -> (String, Option<u8>) {
    const MARKER: &str = "[REDACTED]";
    let (key_low, input_low) = (key.to_ascii_lowercase(), input.to_ascii_lowercase());
    let (mut out, mut rest, mut unterminated) = (String::with_capacity(input.len()), input, None);
    // ASCII case folding preserves byte offsets, so only the original slice needs advancing.
    while let Some(pos) = input_low[input.len() - rest.len()..].find(&key_low) {
        out.push_str(&rest[..pos]);
        let before = out.as_bytes().last().copied();
        out.push_str(&rest[pos..pos + key.len()]);
        let after = &rest[pos + key.len()..];
        let boundary_ok = !require_delim_before
            || before.is_none_or(|b| {
                b.is_ascii_whitespace() || matches!(b, b'?' | b'&' | b';' | b'(' | b'[' | b',')
            });
        if !boundary_ok {
            rest = after;
            continue;
        }
        let quote = after.bytes().next().filter(|&b| b == b'"' || b == b'\'');
        let val = quote.map_or(after, |q| {
            out.push(q as char);
            &after[1..]
        });
        if let Some(tail) = val.strip_prefix(MARKER) {
            out.push_str(MARKER);
            rest = tail;
            continue;
        }
        if quote.is_none() && val.is_empty() {
            // Defer empty trailing `key=` so the next chunk's overlap captures even a quoted value.
            rest = "";
            break;
        }
        let delim = quote.unwrap_or(0);
        let end = secret_value_end(val, delim).unwrap_or(val.len());
        out.push_str(MARKER);
        unterminated = (end == val.len()).then_some(delim);
        rest = &val[end..];
    }
    out.push_str(rest);
    (out, unterminated)
}

fn replace_ascii_case_insensitive(input: String, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input;
    }
    let (input_low, needle_low) = (input.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let (mut out, mut last) = (String::with_capacity(input.len()), 0);
    for (offset, _) in input_low.match_indices(&needle_low) {
        out.push_str(&input[last..offset]);
        out.push_str(replacement);
        last = offset + needle.len();
    }
    out.push_str(&input[last..]);
    out
}

fn redact_session_log_raw(raw: &str, token: &str) -> (String, Option<u8>) {
    const KEYS: &[(&str, bool)] = &[
        ("access_token=", false),
        ("token_password=", false),
        ("token-password=", false),
        ("token-password ", false),
        ("token_password ", false),
        ("token=", true),
        ("bearer ", true),
    ];
    let (mut cleaned, mut unterminated) = (raw.to_owned(), None);
    for &(key, delim) in KEYS {
        let (next, open_quote) = redact_query_secret(&cleaned, key, delim);
        cleaned = next;
        unterminated = open_quote.or(unterminated);
    }
    let safe = replace_ascii_case_insensitive(cleaned, token, "[REDACTED]")
        .chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect();
    (safe, unterminated)
}

fn spawn_log_reader(
    stream: Box<dyn std::io::Read + Send>,
    prefix: &'static str,
    token: EphemeralSessionToken,
    cancel: Arc<AtomicBool>,
    tx: smol::channel::Sender<String>,
) {
    let _ = std::thread::Builder::new()
        .name("cloak-marimo-log".into())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let (mut buf, mut carry, mut unterm) = (Vec::new(), String::new(), None);
            let overlap = token
                .as_str()
                .len()
                .saturating_add(1)
                .clamp(128, MAX_LOG_LINE_BYTES / 2);
            let emit = |raw: &str| {
                let chunk = end_truncate(raw.trim_end(), 480);
                if !chunk.is_empty() {
                    let msg = if prefix.is_empty() {
                        chunk
                    } else {
                        format!("{prefix}{chunk}")
                    };
                    let _ = tx.try_send(msg);
                }
            };
            while !cancel.load(Ordering::Acquire) {
                buf.fill(0);
                buf.clear();
                let n = reader
                    .by_ref()
                    .take(MAX_LOG_LINE_BYTES as u64)
                    .read_until(b'\n', &mut buf)
                    .unwrap_or(0);
                if n == 0 {
                    if !carry.is_empty() {
                        let (mut redacted, _) = redact_session_log_raw(&carry, token.as_str());
                        emit(&redacted);
                        wipe_secret_string(&mut redacted);
                        wipe_secret_string(&mut carry);
                    }
                    break;
                }
                let ended_nl = buf.last() == Some(&b'\n');
                let mut chunk = String::from_utf8_lossy(&buf).into_owned();
                let mut slice: &str = &chunk;
                if let Some(delim) = unterm {
                    if let Some(pos) = secret_value_end(slice, delim) {
                        slice = &slice[pos..];
                        unterm = None;
                    } else {
                        slice = "";
                        if ended_nl {
                            unterm = None;
                        }
                    }
                }
                let mut combined = String::with_capacity(carry.len() + slice.len());
                combined.push_str(&carry);
                combined.push_str(slice);
                wipe_secret_string(&mut chunk);
                wipe_secret_string(&mut carry);
                let (mut redacted, new_unterm) = redact_session_log_raw(&combined, token.as_str());
                wipe_secret_string(&mut combined);
                if ended_nl {
                    unterm = None;
                    emit(&redacted);
                } else {
                    unterm = new_unterm.or(unterm);
                    let split =
                        redacted.floor_char_boundary(redacted.len().saturating_sub(overlap));
                    if split > 0 {
                        emit(&redacted[..split]);
                    }
                    carry.push_str(&redacted[split..]);
                }
                wipe_secret_string(&mut redacted);
            }
            buf.fill(0);
            wipe_secret_string(&mut carry);
            drop(token);
        });
}

pub fn spawn_marimo_log_pipes(
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    token: Option<&EphemeralSessionToken>,
    cancel: &Arc<AtomicBool>,
    tx: smol::channel::Sender<String>,
) {
    let mk_tok =
        || EphemeralSessionToken::new(token.map_or_else(String::new, |t| t.as_str().to_owned()));
    if let Some(out) = stdout {
        spawn_log_reader(Box::new(out), "", mk_tok(), Arc::clone(cancel), tx.clone());
    }
    if let Some(err) = stderr {
        spawn_log_reader(Box::new(err), "[err] ", mk_tok(), Arc::clone(cancel), tx);
    }
}

pub fn check_notebook_source(path: &Path) -> Result<(), String> {
    if is_regular_non_symlink(path) {
        return Ok(());
    }
    Err(format!(
        "Notebook source file is missing or not a regular file ({}).",
        path.display()
    ))
}

pub fn export_checked_notebook(
    svc: &NotebookService,
    doc_id: &str,
    format: MarimoExportFormat,
) -> Result<String, String> {
    let doc = svc.get(doc_id).map_err(|e| e.to_string())?;
    reject_windows_reparse_points(&doc.source_path, "Cannot export a linked notebook.")?;
    check_notebook_source(&doc.source_path)?;
    let outcome = svc.export(doc_id, format).map_err(|e| e.to_string())?;
    Ok(format!(
        "Exported notebook to {}",
        outcome.output_path.display()
    ))
}

fn validate_notebook_launch(
    data_dir: &Path,
    reviewed: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
    require_local_python: bool,
) -> Result<(NotebookService, NotebookDocument), String> {
    if reviewed.trust_state == NotebookTrustLevel::SourceOnly {
        return Err(format!(
            "'{}' is in SourceOnly read-only preview. Approve a runtime ({}) first.",
            reviewed.title,
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    if !trust_allows_runtime(reviewed.trust_state, reviewed.runtime_kind) {
        return Err(format!(
            "Notebook trust level ({}) does not allow runtime {}.",
            notebook_trust_label(reviewed.trust_state),
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    if require_local_python && reviewed.runtime_kind != NotebookRuntimeKind::LocalPython {
        return Err(format!(
            "Managed loopback sessions launch the Local Python runtime; '{}' is configured for {}. \
             Switch runtime to Local Python to start a local marimo server.",
            reviewed.title,
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    reviewed
        .network_policy
        .validate_for_profile(profile, offline)
        .map_err(|e| e.to_string())?;
    let svc = NotebookService::open_live(data_dir)
        .map_err(|e| format!("Could not verify saved notebook library on disk: {e}"))?;
    let live = svc.get(&reviewed.document_id).map_err(|_| {
        format!(
            "Saved notebook '{}' no longer exists on disk. Reload the notebook library.",
            reviewed.title
        )
    })?;
    if live.local_document_revision != reviewed.local_document_revision
        || live.trust_state != reviewed.trust_state
        || live.runtime_kind != reviewed.runtime_kind
        || live.network_policy != reviewed.network_policy
    {
        return Err(
            "The notebook or its settings changed. Reload and review before launching.".into(),
        );
    }
    let live = live.clone();
    reject_windows_reparse_points(
        &live.source_path,
        "Refused launch: notebook source path contains a reparse point.",
    )?;
    check_notebook_source(&live.source_path)?;
    Ok((svc, live))
}

/// HTTP 2xx/3xx indicates a response on loopback, without authenticating the server.
pub fn check_notebook_external_launch_readiness(
    data_dir: &Path,
    doc: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
) -> Result<String, String> {
    validate_notebook_launch(data_dir, doc, profile, offline, false)?;
    let port = configured_marimo_loopback_port();
    let local_bin = match doc.runtime_kind {
        NotebookRuntimeKind::SealedVm | NotebookRuntimeKind::Wasm => {
            let (rel, name) = if doc.runtime_kind == NotebookRuntimeKind::SealedVm {
                ("packs/notebooks/sealed-vm", "Sealed VM notebook runtime")
            } else {
                ("packs/notebooks/wasm", "Offline marimo WASM viewer")
            };
            if !has_non_symlink_pack(&data_dir.join(rel)) {
                return Err(format!(
                    "{name} pack is not installed on disk. Install it before opening in an external browser."
                ));
            }
            None
        }
        NotebookRuntimeKind::LocalPython => {
            let Some(bin) = find_local_bin(LocalBin::Marimo, data_dir) else {
                let has_py = find_local_bin(LocalBin::Python, data_dir).is_some()
                    || find_local_bin(LocalBin::Uv, data_dir).is_some();
                let note = if has_py {
                    "Local Python/uv is present, but marimo is not installed"
                } else {
                    "Neither Python 3.12 nor marimo 0.26.1 runtime pack is installed"
                };
                return Err(format!(
                    "External browser not opened: {note}. Install marimo {PINNED_MARIMO_VERSION} \
                     (e.g. `uv tool install marimo=={PINNED_MARIMO_VERSION}`) and start a managed \
                     loopback session."
                ));
            };
            Some(bin.display().to_string())
        }
    };
    if probe_loopback_marimo_ready(port) {
        return Ok(format!("http://127.0.0.1:{port}/"));
    }
    Err(match local_bin {
        Some(bin) => format!(
            "Found local marimo ({bin}), but no healthy loopback session is listening on \
             http://127.0.0.1:{port} for '{}'. Click Start Session first.",
            doc.title
        ),
        None => format!(
            "No healthy loopback marimo session is listening on http://127.0.0.1:{port} for '{}'.",
            doc.title
        ),
    })
}

pub struct SpawnedMarimo {
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    pub port: u16,
    pub pid: u32,
    pub token: EphemeralSessionToken,
    pub network_policy: NotebookNetworkPolicy,
    pub binary_label: String,
    pub doc_title: String,
}

pub fn spawn_managed_marimo_blocking(
    data_dir: &Path,
    reviewed: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
    read_only: bool,
    slots: &MarimoSpawnSlots,
) -> Result<SpawnedMarimo, String> {
    if slots.cancel.load(Ordering::Acquire) {
        return Err("Session launch cancelled.".into());
    }
    let Some(marimo_bin) = find_local_bin(LocalBin::Marimo, data_dir) else {
        let (has_uv, has_py) = (
            find_local_bin(LocalBin::Uv, data_dir).is_some(),
            find_local_bin(LocalBin::Python, data_dir).is_some(),
        );
        let cmd_str = marimo_install_command(has_uv, has_py);
        let hint = if has_uv || has_py {
            cmd_str
        } else {
            format!("Install Python {PINNED_PYTHON_VERSION} or uv, then `{cmd_str}`")
        };
        return Err(format!(
            "marimo is not installed on this machine (checked Cloak packs, venv, and PATH). \
             Install it first: {hint}"
        ));
    };
    let (svc, live) = validate_notebook_launch(data_dir, reviewed, profile, offline, true)?;
    if slots.cancel.load(Ordering::Acquire) {
        return Err("Session launch cancelled.".into());
    }
    let port = choose_managed_loopback_port()?;
    let mut spec = svc
        .prepare_launch_spec(&live.document_id, profile, offline, port, read_only)
        .map_err(|e| format!("Could not prepare marimo launch spec: {e}"))?;
    let cmd_res = build_marimo_command(&marimo_bin, &spec, &live.network_policy);
    // Wrap immediately so any early return (including `spawn_managed_child` error) wipes the token.
    let token = EphemeralSessionToken::new(std::mem::take(&mut spec.ephemeral_token));
    wipe_secret_string(&mut spec.loopback_url);
    let mut wipe_next = false;
    for arg in &mut spec.args {
        if wipe_next {
            wipe_secret_string(arg);
            wipe_next = false;
        } else if arg == "--token-password" {
            wipe_next = true;
        } else if arg.starts_with("--token-password=") {
            wipe_secret_string(arg);
        }
    }
    let (pid, stdout, stderr) = spawn_marimo_child(cmd_res?, slots)?;
    Ok(SpawnedMarimo {
        stdout,
        stderr,
        port: spec.port,
        pid,
        token,
        network_policy: live.network_policy,
        binary_label: middle_truncate(&marimo_bin.display().to_string(), 64),
        doc_title: live.title,
    })
}

fn spawn_marimo_child(
    mut cmd: Command,
    slots: &MarimoSpawnSlots,
) -> Result<(u32, Option<ChildStdout>, Option<ChildStderr>), String> {
    configure_marimo_stdio(&mut cmd);
    let program = cmd.get_program().to_string_lossy().into_owned();
    if slots.cancel.load(Ordering::SeqCst) {
        return Err("Launch cancelled.".into());
    }
    let mut child =
        spawn_managed_child(cmd).map_err(|e| format!("Could not start {program}. {e}"))?;
    let (pid, stdout, stderr) = (child.id(), child.stdout.take(), child.stderr.take());
    #[cfg(any(windows, target_os = "linux"))]
    let job = match ProcessJobObject::attach_pid(pid) {
        Ok(job) => Some(job),
        Err(e) => {
            terminate_child(Some(child), None, true);
            return Err(format!(
                "Could not supervise the marimo process tree. Startup stopped. {e}"
            ));
        }
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let job = None;
    // Publish `child` and `job` atomically (same lock order as `take_for_shutdown`) and re-check
    // `cancel` so dropping either task mid-spawn cannot leave an orphan child process behind.
    {
        let (mut cg, mut jg) = (lock_unpoison(&slots.child), lock_unpoison(&slots.job));
        if !slots.cancel.load(Ordering::SeqCst) {
            *cg = Some(child);
            *jg = job;
            return Ok((pid, stdout, stderr));
        }
    }
    drop(stdout);
    drop(stderr);
    terminate_child(Some(child), job, true);
    Err("Launch cancelled.".into())
}

pub fn marimo_install_blocker(
    profile: SecurityProfile,
    offline: bool,
    tor_available: bool,
    probe: &RuntimeProbeSnapshot,
) -> Option<String> {
    if offline || profile == SecurityProfile::LocalOnly {
        Some(INSTALL_OFFLINE.into())
    } else if profile.enforces_tor_and_cover() && !tor_available {
        Some(INSTALL_TOR.into())
    } else if probe.uv_bin.is_none() && probe.python_bin.is_none() {
        Some(format!(
            "Install uv or Python {PINNED_PYTHON_VERSION}, then click Recheck Runtime."
        ))
    } else {
        None
    }
}

fn check_install_path(path: &Path) -> Result<(), String> {
    reject_symlink_path(path).map_err(|e| format!("Cannot use this runtime folder. {e}"))?;
    reject_windows_reparse_points(
        path,
        "Cloak cannot install marimo through a Windows folder link.",
    )
}

fn install_command(program: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(home)
        .env_clear()
        .env("PATH", build_clean_child_path(program))
        .envs([("HOME", home.as_os_str()), ("TMPDIR", home.as_os_str())])
        .envs([
            ("UV_NO_CONFIG", "1"),
            (
                "PIP_CONFIG_FILE",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            ),
        ]);
    apply_windows_child_env(&mut cmd, home, home, &["SYSTEMROOT"]);
    cmd
}

async fn run_install_command(
    cmd: Command,
    slots: &MarimoSpawnSlots,
    logs: &smol::channel::Sender<String>,
) -> Result<(), String> {
    let (_, stdout, stderr) = spawn_marimo_child(cmd, slots)?;
    spawn_marimo_log_pipes(stdout, stderr, None, &slots.cancel, logs.clone());
    loop {
        {
            let mut child = lock_unpoison(&slots.child);
            let proc = child.as_mut().ok_or("Installation cancelled.")?;
            if let Some(status) = proc
                .try_wait()
                .map_err(|e| format!("Could not check installation. {e}"))?
            {
                *child = None;
                if let Some(job) = lock_unpoison(&slots.job).take() {
                    job.disarm();
                }
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "Installation stopped ({status}). Check the log below and try again."
                    ))
                };
            }
        }
        smol::Timer::after(MARIMO_POLL_INTERVAL).await;
    }
}

/// Host session & Tor endpoint verifier invoked before every installer subprocess step.
pub struct MarimoInstallRequest<F>
where
    F: Fn() -> Result<Option<String>, String> + Send + Sync,
{
    pub data_dir: PathBuf,
    pub via_tor: bool,
    pub uv_bin: Option<PathBuf>,
    pub python_bin: Option<PathBuf>,
    pub slots: Arc<MarimoSpawnSlots>,
    pub stages: smol::channel::Sender<String>,
    pub logs: smol::channel::Sender<String>,
    pub tokio_handle: tokio::runtime::Handle,
    /// Re-verifies session posture/guard and returns the managed Tor endpoint when `via_tor`.
    pub verify_and_tor_endpoint: F,
}

pub async fn install_marimo_runtime<F>(req: MarimoInstallRequest<F>) -> Result<(), String>
where
    F: Fn() -> Result<Option<String>, String> + Send + Sync,
{
    let packs = req.data_dir.join("packs");
    let notebooks = packs.join("notebooks");
    let venv = notebooks.join(".venv");
    let bin = venv.join(venv_bin_dir());
    let (python, marimo) = (
        bin.join(executable_name("python")),
        bin.join(executable_name("marimo")),
    );
    for dir in [&packs, &notebooks, &venv] {
        check_install_path(dir)?;
        make_owner_only_dir(dir)
            .map_err(|e| format!("Could not prepare {}. {e}", dir.display()))?;
    }
    let home = tempfile::tempdir_in(&notebooks)
        .map_err(|e| format!("Could not prepare the installer folder. {e}"))?;
    let (mut create, mut install) = if let Some(uv) = req.uv_bin {
        let interpreters = notebooks.join(".uv-python");
        check_install_path(&interpreters)?;
        let (mut c, mut i) = (
            install_command(&uv, home.path()),
            install_command(&uv, home.path()),
        );
        c.env("UV_PYTHON_INSTALL_DIR", &interpreters).arg("venv");
        if fs::read_dir(&venv)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
        {
            c.arg("--allow-existing");
        }
        i.env("UV_PYTHON_INSTALL_DIR", &interpreters)
            .args(["pip", "install", "--python"])
            .arg(&python);
        (c, i)
    } else if let Some(exe) = req.python_bin {
        let (mut c, mut i) = (
            install_command(&exe, home.path()),
            install_command(&python, home.path()),
        );
        c.args(["-m", "venv"]);
        i.args(["-m", "pip", "install", "--disable-pip-version-check"]);
        (c, i)
    } else {
        return Err(format!(
            "Install uv or Python {PINNED_PYTHON_VERSION}, then click Recheck Runtime."
        ));
    };
    create.arg(&venv);
    install.arg(format!("marimo=={PINNED_MARIMO_VERSION}"));
    let config = venv.join("pyvenv.cfg");
    for (index, mut cmd) in [create, install].into_iter().enumerate() {
        check_install_path(&config)?;
        check_install_path(&marimo)?;
        let stage = if index == 0 {
            "Creating the isolated Python environment…".to_owned()
        } else {
            if !config.is_file() || !is_executable_file(&python, false) {
                return Err(
                    "Could not verify the isolated Python environment. Check the installation log."
                        .into(),
                );
            }
            format!("Installing marimo {PINNED_MARIMO_VERSION}…")
        };
        if req.slots.cancel.load(Ordering::Acquire) {
            return Err("Installation stopped because the session changed.".into());
        }
        let tor_ep = (req.verify_and_tor_endpoint)()?;
        // Keep the Unix socket relay alive for the full lifetime of this child.
        let _resolver = if req.via_tor {
            let r = TorSocksResolver::new(tor_ep);
            let proxy = {
                let _entered = req.tokio_handle.enter();
                r.resolve_proxy_url(INSTALL_TOR)?
            };
            for key in PROXY_ENV_KEYS {
                cmd.env(key, &proxy);
            }
            cmd.env("NO_PROXY", "127.0.0.1,localhost");
            Some(r)
        } else {
            None
        };
        let _ = req.stages.try_send(stage);
        run_install_command(cmd, &req.slots, &req.logs).await?;
    }
    if !is_executable_file(&marimo, true) {
        return Err(format!(
            "Could not verify {}. Try installing marimo again.",
            marimo.display()
        ));
    }
    Ok(())
}

// Hold the lock through each journal write so an older stop cannot race a newer start.
fn notebook_session_records() -> MutexGuard<'static, HashMap<String, u64>> {
    static RECORDS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    lock_unpoison(RECORDS.get_or_init(Mutex::default))
}

pub fn record_notebook_session_started(
    data_dir: &Path,
    doc_id: &str,
    profile: SecurityProfile,
    offline: bool,
    generation: u64,
    cancel: &AtomicBool,
) {
    let mut records = notebook_session_records();
    if !cancel.load(Ordering::Acquire)
        && records.get(doc_id).is_none_or(|&prev| prev < generation)
        && let Ok(mut svc) = NotebookService::open_live(data_dir)
        && svc
            .record_local_session_started(doc_id, profile, offline)
            .is_ok()
    {
        records.insert(doc_id.to_owned(), generation);
    }
}

pub fn interrupt_notebook_session(data_dir: &Path, doc_id: &str, generation: u64) {
    let records = notebook_session_records();
    if records.get(doc_id) == Some(&generation)
        && let Ok(mut svc) = NotebookService::open_live(data_dir)
    {
        let _ = svc.interrupt(doc_id);
    }
}

pub type NotebookSessionKey = (String, u64);

#[derive(Default)]
pub enum MarimoInstallPhase {
    #[default]
    Idle,
    Installing {
        stage: String,
    },
    Failed {
        reason: String,
    },
}

impl MarimoInstallPhase {
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Installing { .. })
    }
}

#[derive(Clone)]
pub struct SessionMeta {
    pub doc_id: String,
    pub doc_title: String,
    pub port: u16,
    pub read_only: bool,
    pub network_policy: NotebookNetworkPolicy,
}

impl SessionMeta {
    pub fn for_doc(doc: &NotebookDocument, port: u16, read_only: bool) -> Self {
        Self {
            doc_id: doc.document_id.clone(),
            doc_title: doc.title.clone(),
            port,
            read_only,
            network_policy: doc.network_policy.clone(),
        }
    }
}

#[derive(Default)]
pub enum MarimoSessionPhase {
    #[default]
    Idle,
    Starting {
        meta: SessionMeta,
        stage: String,
    },
    Running {
        meta: SessionMeta,
        pid: u32,
        started_at: String,
        binary_label: String,
    },
    Failed {
        reason: String,
    },
}

impl MarimoSessionPhase {
    pub fn active_session(&self) -> Option<&SessionMeta> {
        match self {
            Self::Starting { meta, .. } | Self::Running { meta, .. } => Some(meta),
            _ => None,
        }
    }

    pub fn running_port_for(&self, doc_id: &str) -> Option<u16> {
        match self {
            Self::Running { meta, .. } if meta.doc_id == doc_id => Some(meta.port),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

pub struct CellDraft {
    pub text: String,
    pub saved_code: String,
    pub base_revision: u64,
}

impl Drop for CellDraft {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.text);
        wipe_secret_string(&mut self.saved_code);
    }
}

#[derive(Default)]
pub struct SessionLogBuffer(VecDeque<String>);

impl SessionLogBuffer {
    pub fn push_line(&mut self, line: String) {
        if self.0.len() >= MAX_SESSION_LOG_LINES {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }

    pub fn drain_from(&mut self, rx: &smol::channel::Receiver<String>) -> bool {
        let mut any = false;
        while let Ok(line) = rx.try_recv() {
            self.push_line(line);
            any = true;
        }
        any
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn tail_text(&self) -> String {
        self.0
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn exit_failure(&self, when: &str, status: ExitStatus) -> MarimoSessionPhase {
        let reason = match self.0.back().filter(|l| !l.is_empty()) {
            Some(hint) => format!("marimo exited {when} ({status}): {hint}"),
            None => format!("marimo exited {when} ({status})."),
        };
        MarimoSessionPhase::Failed { reason }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct NotebookPostureTracker {
    pub last_service_gen: Option<u64>,
    pub last_security_profile: Option<SecurityProfile>,
    pub last_offline_enforced: bool,
    pub last_preview_mode_tag: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct NotebookPostureInput {
    pub locked: bool,
    pub service_generation: u64,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub tor_available: bool,
    pub preview_mode_tag: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotebookPostureAction {
    None,
    WipeAll,
    StopSessionPolicyChanged,
    CancelInstall,
}

impl NotebookPostureTracker {
    pub fn evaluate(
        &mut self,
        input: NotebookPostureInput,
        has_runtime_state: bool,
        active_policy: Option<&NotebookNetworkPolicy>,
        install_busy: bool,
    ) -> NotebookPostureAction {
        let gen_bumped = self
            .last_service_gen
            .is_some_and(|g| g != input.service_generation);
        let entered_restricted = (input.offline_session_enforced && !self.last_offline_enforced)
            || (input.security_profile == SecurityProfile::LocalOnly
                && self.last_security_profile != Some(SecurityProfile::LocalOnly));
        let entered_preview =
            input.preview_mode_tag != 0 && input.preview_mode_tag != self.last_preview_mode_tag;
        let profile_changed = self.last_security_profile != Some(input.security_profile);
        self.last_service_gen = Some(input.service_generation);
        self.last_security_profile = Some(input.security_profile);
        self.last_offline_enforced = input.offline_session_enforced;
        self.last_preview_mode_tag = input.preview_mode_tag;

        if input.locked || gen_bumped || input.preview_mode_tag != 0 {
            return if entered_preview || has_runtime_state {
                NotebookPostureAction::WipeAll
            } else {
                NotebookPostureAction::None
            };
        }
        if let Some(policy) = active_policy
            && (entered_restricted
                || policy
                    .validate_for_profile(input.security_profile, input.offline_session_enforced)
                    .is_err())
        {
            return NotebookPostureAction::StopSessionPolicyChanged;
        }
        if entered_restricted
            || profile_changed
            || (install_busy
                && input.security_profile.enforces_tor_and_cover()
                && !input.tor_available)
        {
            return NotebookPostureAction::CancelInstall;
        }
        NotebookPostureAction::None
    }
}

pub async fn wait_for_log_drain(
    rx: &smol::channel::Receiver<String>,
    cancel: Option<&AtomicBool>,
    attempts: usize,
) {
    for _ in 0..attempts {
        if rx.is_closed() || cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            break;
        }
        smol::Timer::after(Duration::from_millis(15)).await;
    }
}

pub struct ManagedMarimoSessionConfig {
    pub data_dir: PathBuf,
    pub doc: NotebookDocument,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub read_only: bool,
    pub generation: u64,
    pub session_gen_atomic: Arc<AtomicU64>,
    pub slots: Arc<MarimoSpawnSlots>,
    pub tokio_handle: tokio::runtime::Handle,
    pub logs: smol::channel::Sender<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BecomeRunningReply {
    Running,
    RejectedNeedsInterrupt,
    #[default]
    AlreadyCancelled,
}

pub enum MarimoLifecycleEvent {
    Spawned {
        meta: SessionMeta,
        token: EphemeralSessionToken,
        stage: String,
        ack: smol::channel::Sender<bool>,
    },
    VerifyBeforeRecord {
        network_policy: NotebookNetworkPolicy,
        ack: smol::channel::Sender<bool>,
    },
    BecomeRunning {
        meta: SessionMeta,
        pid: u32,
        started_at: String,
        binary_label: String,
        notice: String,
        ack: smol::channel::Sender<BecomeRunningReply>,
    },
    ExitedBeforeReady {
        status: ExitStatus,
    },
    Exited {
        doc_title: String,
        status: ExitStatus,
        ack: smol::channel::Sender<bool>,
    },
    Failed {
        reason: String,
    },
}

async fn await_lifecycle_gate<T: Default>(
    events: &smol::channel::Sender<MarimoLifecycleEvent>,
    make_event: impl FnOnce(smol::channel::Sender<T>) -> MarimoLifecycleEvent,
) -> T {
    let (ack_tx, ack_rx) = smol::channel::bounded(1);
    if events.send(make_event(ack_tx)).await.is_err() {
        return T::default();
    }
    ack_rx.recv().await.unwrap_or_default()
}

fn abort_spawned_slots(slots: &MarimoSpawnSlots) {
    let (child, job) = slots.take_for_shutdown();
    terminate_child(child, job, false);
}

async fn interrupt_if_current(
    handle: &tokio::runtime::Handle,
    data_dir: &Path,
    doc_id: &str,
    session_gen_atomic: &Arc<AtomicU64>,
    generation: u64,
) {
    if session_gen_atomic.load(Ordering::Acquire) != generation {
        return;
    }
    let (dir, id, atom) = (
        data_dir.to_path_buf(),
        doc_id.to_owned(),
        Arc::clone(session_gen_atomic),
    );
    let _ = handle
        .spawn_blocking(move || {
            if atom.load(Ordering::Acquire) == generation {
                interrupt_notebook_session(&dir, &id, generation);
            }
        })
        .await;
}

/// Pure non-GPUI managed `marimo` spawn, health-poll, journal-record, and exit-monitor loop.
///
/// The desktop shell confirms host posture & window state on each gated transition via `ack`.
pub async fn run_managed_marimo_engine(
    cfg: ManagedMarimoSessionConfig,
    events: smol::channel::Sender<MarimoLifecycleEvent>,
) {
    let mut meta = SessionMeta::for_doc(&cfg.doc, 0, cfg.read_only);
    let doc_id = cfg.doc.document_id.clone();
    let spawned = {
        let (dir, doc, slots, profile, offline, ro) = (
            cfg.data_dir.clone(),
            cfg.doc,
            Arc::clone(&cfg.slots),
            cfg.profile,
            cfg.offline,
            cfg.read_only,
        );
        cfg.tokio_handle
            .spawn_blocking(move || {
                spawn_managed_marimo_blocking(&dir, &doc, profile, offline, ro, &slots)
            })
            .await
            .map_err(|e| format!("marimo spawn task failed: {e}"))
            .and_then(|res| res)
    };
    let SpawnedMarimo {
        stdout,
        stderr,
        port,
        pid,
        doc_title,
        binary_label,
        network_policy,
        token,
    } = match spawned {
        Ok(s) => s,
        Err(reason) => {
            let _ = events.send(MarimoLifecycleEvent::Failed { reason }).await;
            return;
        }
    };
    meta.port = port;
    meta.doc_title = doc_title.clone();
    meta.network_policy = network_policy;
    let pipe_token = token.clone_token();
    let stage = format!("Waiting for http://127.0.0.1:{port}/health…");
    let approved = await_lifecycle_gate(&events, |ack| MarimoLifecycleEvent::Spawned {
        meta: meta.clone(),
        token,
        stage,
        ack,
    })
    .await;
    if !approved {
        drop(pipe_token);
        drop(stdout);
        drop(stderr);
        abort_spawned_slots(&cfg.slots);
        return;
    }
    spawn_marimo_log_pipes(
        stdout,
        stderr,
        Some(&pipe_token),
        &cfg.slots.cancel,
        cfg.logs,
    );
    drop(pipe_token);

    let deadline = Instant::now() + MARIMO_START_TIMEOUT;
    loop {
        if cfg.slots.cancel.load(Ordering::Acquire) {
            return;
        }
        if Instant::now() >= deadline {
            abort_spawned_slots(&cfg.slots);
            let reason = format!(
                "Timed out waiting for http://127.0.0.1:{port}/health after {} s.",
                MARIMO_START_TIMEOUT.as_secs()
            );
            let _ = events.send(MarimoLifecycleEvent::Failed { reason }).await;
            return;
        }
        let slots = Arc::clone(&cfg.slots);
        let Ok((exited, healthy)) = cfg
            .tokio_handle
            .spawn_blocking(move || {
                let exited = slots.poll_child_exit();
                (
                    exited,
                    exited.is_none() && probe_loopback_marimo_ready(port),
                )
            })
            .await
        else {
            return;
        };
        if cfg.slots.cancel.load(Ordering::Acquire) {
            return;
        }
        if let Some(status) = exited {
            let _ = events
                .send(MarimoLifecycleEvent::ExitedBeforeReady { status })
                .await;
            return;
        }
        if healthy {
            break;
        }
        smol::Timer::after(MARIMO_POLL_INTERVAL).await;
    }

    let ok_before_record =
        await_lifecycle_gate(&events, |ack| MarimoLifecycleEvent::VerifyBeforeRecord {
            network_policy: meta.network_policy.clone(),
            ack,
        })
        .await;
    if !ok_before_record {
        abort_spawned_slots(&cfg.slots);
        return;
    }

    {
        let (dir, id, cancel, profile, offline, gen_id) = (
            cfg.data_dir.clone(),
            doc_id.clone(),
            Arc::clone(&cfg.slots.cancel),
            cfg.profile,
            cfg.offline,
            cfg.generation,
        );
        let _ = cfg
            .tokio_handle
            .spawn_blocking(move || {
                record_notebook_session_started(&dir, &id, profile, offline, gen_id, &cancel);
            })
            .await;
    }
    if cfg.slots.cancel.load(Ordering::Acquire) {
        return;
    }

    let started_at = now_utc_hms();
    let notice = format!(
        "http://127.0.0.1:{port}/ responded to the HTTP readiness check. \
         The session token stays in memory."
    );
    let reply = await_lifecycle_gate(&events, |ack| MarimoLifecycleEvent::BecomeRunning {
        meta: meta.clone(),
        pid,
        started_at,
        binary_label,
        notice,
        ack,
    })
    .await;
    match reply {
        BecomeRunningReply::Running => {}
        BecomeRunningReply::RejectedNeedsInterrupt => {
            abort_spawned_slots(&cfg.slots);
            interrupt_if_current(
                &cfg.tokio_handle,
                &cfg.data_dir,
                &doc_id,
                &cfg.session_gen_atomic,
                cfg.generation,
            )
            .await;
            return;
        }
        BecomeRunningReply::AlreadyCancelled => {
            abort_spawned_slots(&cfg.slots);
            return;
        }
    }

    loop {
        smol::Timer::after(MARIMO_MONITOR_INTERVAL).await;
        if cfg.slots.cancel.load(Ordering::Acquire) {
            return;
        }
        let slots = Arc::clone(&cfg.slots);
        let Ok(exited) = cfg
            .tokio_handle
            .spawn_blocking(move || slots.poll_child_exit())
            .await
        else {
            return;
        };
        if cfg.slots.cancel.load(Ordering::Acquire) {
            return;
        }
        if let Some(status) = exited {
            let was_cancelled = cfg.slots.cancel.load(Ordering::Acquire);
            let should_interrupt =
                await_lifecycle_gate(&events, |ack| MarimoLifecycleEvent::Exited {
                    doc_title: doc_title.clone(),
                    status,
                    ack,
                })
                .await;
            if should_interrupt && !was_cancelled {
                interrupt_if_current(
                    &cfg.tokio_handle,
                    &cfg.data_dir,
                    &doc_id,
                    &cfg.session_gen_atomic,
                    cfg.generation,
                )
                .await;
            }
            return;
        }
    }
}

pub fn create_notebook_from_template_blocking(data_dir: &Path, slug: &str) -> NotebookMutation {
    let kind = NotebookTemplateKind::parse(slug).unwrap_or(NotebookTemplateKind::BioEmu2Mlx);
    let mut svc = NotebookService::open_live(data_dir).map_err(|e| e.to_string())?;
    let doc = svc
        .create_from_template(kind, None)
        .map_err(|e| format!("Could not create notebook from template: {e}"))?;
    let msg = format!(
        "Created saved marimo notebook '{}' ({} · rev {}).",
        doc.title, doc.document_id, doc.local_document_revision
    );
    Ok((svc.snapshot(), Some(doc.document_id), msg))
}

pub fn import_notebook_mutation(data_dir: &Path, path: &Path) -> NotebookMutation {
    let (snap, doc) = import_local_notebook_file(data_dir, path)?;
    let warn = if doc.conversion_warnings.is_empty() {
        String::new()
    } else {
        format!(" · {}", doc.conversion_warnings.join("; "))
    };
    let msg = format!(
        "Imported '{}' ({} · SourceOnly read-only preview){warn}.",
        doc.title, doc.document_id
    );
    Ok((snap, Some(doc.document_id), msg))
}

pub fn update_notebook_runtime_blocking(
    data_dir: &Path,
    doc_id: &str,
    expected_rev: u64,
    rk: NotebookRuntimeKind,
    trust: NotebookTrustLevel,
    profile: SecurityProfile,
    offline: bool,
) -> NotebookMutation {
    let mut svc = open_checked_notebook(data_dir, doc_id, expected_rev, "while updating")?;
    let doc = svc
        .set_trust_and_runtime(
            doc_id,
            trust,
            rk,
            NotebookNetworkPolicy::Off,
            profile,
            offline,
        )
        .map_err(|e| e.to_string())?;
    let msg = format!(
        "Updated '{}' runtime to {} ({}).",
        doc.title,
        runtime_kind_label(doc.runtime_kind),
        notebook_trust_label(doc.trust_state)
    );
    Ok((svc.snapshot(), Some(doc_id.to_owned()), msg))
}

pub fn resolve_notebook_proposal_blocking(
    data_dir: &Path,
    doc_id: &str,
    expected_rev: u64,
    prop_id: Option<&str>,
    commit: bool,
) -> NotebookMutation {
    let mut svc = open_checked_notebook(data_dir, doc_id, expected_rev, "before review completed")?;
    let doc = match (prop_id, commit) {
        (Some(pid), true) => svc.commit_cell_edits(doc_id, pid, false),
        (Some(pid), false) => svc.dismiss_cell_edit(doc_id, pid),
        (None, true) => svc.commit_all_cell_edits(doc_id),
        (None, false) => svc.dismiss_all_cell_edits(doc_id),
    }
    .map_err(|e| e.to_string())?;
    let verb = if commit { "Committed" } else { "Dismissed" };
    let noun = if prop_id.is_some() {
        "proposed cell edit"
    } else {
        "all pending cell edits"
    };
    let msg = format!(
        "{verb} {noun} on '{}' (rev {}).",
        doc.title, doc.local_document_revision
    );
    Ok((svc.snapshot(), Some(doc_id.to_owned()), msg))
}

pub fn export_notebook_mutation(
    data_dir: &Path,
    doc_id: &str,
    expected_rev: u64,
    format: MarimoExportFormat,
) -> NotebookMutation {
    let svc = open_checked_notebook(data_dir, doc_id, expected_rev, "before export")?;
    let msg = export_checked_notebook(&svc, doc_id, format)?;
    Ok((svc.snapshot(), Some(doc_id.to_owned()), msg))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatusTone {
    Neutral,
    InfoBlue,
    LiveGreen,
    ErrorRed,
}

pub fn format_runtime_probe_summary(
    fixture: bool,
    is_normal: bool,
    locked: bool,
    probe_busy: bool,
    probe_loaded: bool,
    probe: &RuntimeProbeSnapshot,
    blocked: Option<&str>,
) -> String {
    match (fixture, is_normal, locked, probe_busy, &probe.marimo_bin) {
        (true, ..) => "Offline fixture mode — live binary & loopback port probing disabled.".into(),
        (_, false, ..) => {
            "BreakUI preview mode — live binary & loopback port probing disabled.".into()
        }
        (_, _, true, ..) => "Locked — unlock Cloak to check local marimo runtime.".into(),
        (_, _, _, true, _) => "Checking Cloak packs, venv, and PATH off the UI thread…".into(),
        (_, _, _, false, Some(bin)) => {
            let ext = if probe.external_port_ready {
                format!(" · HTTP response from 127.0.0.1:{}", probe.configured_port)
            } else {
                String::new()
            };
            format!(
                "marimo found: {}{ext} (checked {})",
                middle_truncate(&bin.display().to_string(), 58),
                probe.checked_at_utc
            )
        }
        (_, _, _, false, None) if probe_loaded => blocked.map(str::to_owned).unwrap_or_else(|| {
            let tool = if probe.uv_bin.is_some() {
                "uv"
            } else {
                "Python"
            };
            format!("Cloak will use {tool} to install marimo in an isolated environment.")
        }),
        _ => "Runtime check queued…".into(),
    }
}

pub fn format_session_phase_summary(
    phase: &MarimoSessionPhase,
) -> (&'static str, SessionStatusTone, String) {
    match phase {
        MarimoSessionPhase::Idle => (
            "Stopped",
            SessionStatusTone::Neutral,
            "No managed loopback session running. Select a saved Local Python notebook and \
             click Start Session."
                .to_owned(),
        ),
        MarimoSessionPhase::Starting { meta, stage } => (
            "Starting…",
            SessionStatusTone::InfoBlue,
            format!(
                "'{}' ({}) · {stage}",
                meta.doc_title,
                if meta.read_only { "Run" } else { "Edit" }
            ),
        ),
        MarimoSessionPhase::Running {
            meta,
            pid,
            started_at,
            binary_label,
        } => (
            "Running",
            SessionStatusTone::LiveGreen,
            format!(
                "'{}' · {} · http://127.0.0.1:{}/ · PID {pid} · started {started_at} · {binary_label}",
                meta.doc_title,
                if meta.read_only {
                    "Run (read-only)"
                } else {
                    "Edit"
                },
                meta.port,
            ),
        ),
        MarimoSessionPhase::Failed { reason } => {
            ("Not Running", SessionStatusTone::ErrorRed, reason.clone())
        }
    }
}
