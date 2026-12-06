#[cfg(any(target_os = "linux", test))]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::control::Reason;
use crate::security_profile::DoorRoute;
use crate::storage::{
    ProcessJobObject, command_line, configure_child_death_signal, make_owner_only_dir,
};

/// Embedded cover traffic target list (`reference/cover.json`) shared with macOS.
const EMBEDDED_COVER_JSON: &str = include_str!("../../../../reference/cover.json");

/// Default maximum time Tor has to bootstrap to 100%, matching `CloakHost/Tor.swift`.
pub const DEFAULT_BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(90);

/// Why Tor didn't start, in the words of its stop reason. The detail shows in `{:?}`.
#[derive(Debug, Error)]
pub enum TorError {
    #[error("{}", Reason::PartMissing)]
    BinaryNotFound,
    #[error("{}", Reason::TorUnavailable)]
    DataDir(String),
    #[error("{}", Reason::TorUnavailable)]
    PortAllocation(String),
    #[error("{}", Reason::TorUnavailable)]
    SpawnFailed(String),
    #[error("{}", Reason::TorUnavailable)]
    ExitedEarly(String),
    #[error("{}", Reason::TorUnavailable)]
    BootstrapTimeout(u64),
    /// The check before the start refused the program found.
    #[error("{0}")]
    Refused(Reason, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TorState {
    Stopped,
    Starting,
    Bootstrapped,
    Failed,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorStatus {
    pub state: TorState,
    pub bootstrap_percent: u8,
    pub socks_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_socks_path: Option<String>,
    pub binary_path: Option<String>,
    pub summary: String,
    pub last_error: Option<String>,
    /// Why Tor is stopped, while it is `Failed` or `Unavailable`.
    pub stop_reason: Option<Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorBootstrapProgress {
    pub percent: u8,
    pub tag: String,
    pub summary: String,
}

/// Parses a Tor stdout notice line such as:
/// `Dec 02 10:00:00.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors`
/// or `[notice] Bootstrapped 100% (done): Done`.
pub fn parse_tor_bootstrap_line(line: &str) -> Option<TorBootstrapProgress> {
    let marker = "[notice] Bootstrapped ";
    let idx = line.find(marker)?;
    let rest = &line[idx + marker.len()..];
    let pct_end = rest.find('%')?;
    let percent: u8 = rest[..pct_end].trim().parse().ok()?;
    if percent > 100 {
        return None;
    }
    let after_pct = rest[pct_end + 1..].trim();
    let (tag, summary) = if let Some(after_open) = after_pct.strip_prefix('(') {
        if let Some(close_idx) = after_open.find(')') {
            let tag = after_open[..close_idx].trim().to_string();
            let tail = after_open[close_idx + 1..]
                .trim()
                .trim_start_matches(':')
                .trim()
                .to_string();
            (tag, if tail.is_empty() { after_pct.to_string() } else { tail })
        } else {
            (String::new(), after_pct.to_string())
        }
    } else {
        (String::new(), after_pct.to_string())
    };
    Some(TorBootstrapProgress {
        percent,
        tag,
        summary,
    })
}

/// Locates a bundled or installed Tor Expert Bundle executable (`tor.exe` on Windows, `tor` on Unix).
pub fn locate_tor_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_TOR_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let bin_name = if cfg!(windows) { "tor.exe" } else { "tor" };

    // Sibling of executable or nested `tor/` bundle directory.
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut rels = vec![
            PathBuf::from(bin_name),
            PathBuf::from("tor").join(bin_name),
            PathBuf::from("binaries").join(bin_name),
        ];
        #[cfg(target_os = "linux")]
        {
            rels.push(PathBuf::from("../lib/Regents Cloak/binaries").join(bin_name));
            rels.push(PathBuf::from("../lib/Regents Cloak/tor").join(bin_name));
            rels.push(PathBuf::from("../lib/Regents Cloak").join(bin_name));
            rels.push(PathBuf::from("../lib/regents-cloak/binaries").join(bin_name));
            rels.push(PathBuf::from("../lib/regents-cloak/tor").join(bin_name));
            rels.push(PathBuf::from("../lib/regents-cloak").join(bin_name));
        }
        for rel in rels {
            let candidate = parent.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Repo development fallback (`host/.build/tor/tor` or `windows/src-tauri/binaries/tor*`).
    if let Ok(mut dir) = std::env::current_dir() {
        for _ in 0..6 {
            let dev_host = dir.join("host").join(".build").join("tor").join(bin_name);
            if dev_host.is_file() {
                return Some(dev_host);
            }
            let dev_staged = dir
                .join("windows")
                .join("src-tauri")
                .join("target")
                .join("cloud-binaries")
                .join(bin_name);
            if dev_staged.is_file() {
                return Some(dev_staged);
            }
            let dev_win = dir
                .join("windows")
                .join("src-tauri")
                .join("binaries")
                .join(bin_name);
            if dev_win.is_file() {
                return Some(dev_win);
            }
            if !dir.pop() {
                break;
            }
        }
    }

    // Standard Linux package / system install locations.
    #[cfg(target_os = "linux")]
    {
        for standard in [
            "/usr/lib/Regents Cloak/binaries/tor",
            "/usr/lib/Regents Cloak/tor",
            "/usr/lib/regents-cloak/binaries/tor",
            "/usr/lib/regents-cloak/tor",
            "/usr/bin/tor",
            "/usr/sbin/tor",
        ] {
            let candidate = PathBuf::from(standard);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // System PATH fallback.
    if let Some(path_var) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&path_var) {
            let candidate = entry.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Builds the exact hardened Tor command-line arguments mirroring `CloakHost/Tor.swift`:
/// - Never reads any system or user `torrc` (`--defaults-torrc <absent> --ignore-missing-torrc -f <absent>`)
/// - Binds strictly to `127.0.0.1:<port>` with `IsolateSOCKSAuth`
/// - Sets `--CircuitBuildTimeout 20`, `--SocksTimeout 30`, owner-only `--DataDirectory`,
///   `--Log notice stdout`, and `--__OwningControllerProcess <pid>`.
pub fn build_tor_args(data_dir: &Path, socks_port: u16, owner_pid: u32) -> Vec<String> {
    let absent_torrc = data_dir.join("torrc");
    let absent_str = absent_torrc.to_string_lossy().into_owned();
    let data_str = data_dir.to_string_lossy().into_owned();
    vec![
        "--defaults-torrc".to_string(),
        absent_str.clone(),
        "--ignore-missing-torrc".to_string(),
        "-f".to_string(),
        absent_str,
        "--SocksPort".to_string(),
        format!("127.0.0.1:{socks_port} IsolateSOCKSAuth"),
        "--CircuitBuildTimeout".to_string(),
        "20".to_string(),
        "--SocksTimeout".to_string(),
        "30".to_string(),
        "--DataDirectory".to_string(),
        data_str,
        "--Log".to_string(),
        "notice stdout".to_string(),
        "--__OwningControllerProcess".to_string(),
        owner_pid.to_string(),
    ]
}

/// Default owner-only (`0o700` dir) Unix domain socket path for Tor SOCKS5 (`tor-socks.sock`).
#[cfg(unix)]
pub fn default_tor_unix_socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("tor-socks.sock")
}

/// Builds hardened Tor arguments binding an owner-only Unix domain socket `SocksPort`
/// (`unix:<0o700-dir>/tor-socks.sock IsolateSOCKSAuth`), with an optional loopback TCP port
/// fallback for clients that require `127.0.0.1:<port>`.
#[cfg(unix)]
pub fn build_tor_args_with_unix_socket(
    data_dir: &Path,
    unix_socket: &Path,
    loopback_port: Option<u16>,
    owner_pid: u32,
) -> Vec<String> {
    let absent_torrc = data_dir.join("torrc");
    let absent_str = absent_torrc.to_string_lossy().into_owned();
    let data_str = data_dir.to_string_lossy().into_owned();
    let sock_str = unix_socket.to_string_lossy();
    let unix_spec = if sock_str.chars().any(char::is_whitespace) {
        let escaped = sock_str.replace('\\', "\\\\").replace('"', "\\\"");
        format!("unix:\"{escaped}\" IsolateSOCKSAuth")
    } else {
        format!("unix:{sock_str} IsolateSOCKSAuth")
    };

    let mut args = vec![
        "--defaults-torrc".to_string(),
        absent_str.clone(),
        "--ignore-missing-torrc".to_string(),
        "-f".to_string(),
        absent_str,
        "--SocksPort".to_string(),
        unix_spec,
    ];
    if let Some(port) = loopback_port {
        args.push("--SocksPort".to_string());
        args.push(format!("127.0.0.1:{port} IsolateSOCKSAuth"));
    }
    args.extend([
        "--CircuitBuildTimeout".to_string(),
        "20".to_string(),
        "--SocksTimeout".to_string(),
        "30".to_string(),
        "--DataDirectory".to_string(),
        data_str,
        "--Log".to_string(),
        "notice stdout".to_string(),
        "--__OwningControllerProcess".to_string(),
        owner_pid.to_string(),
    ]);
    args
}

struct SharedBootstrapState {
    percent: u8,
    bootstrapped: bool,
    eof: bool,
    last_notice: Option<String>,
}

struct ManagedTorInner {
    state: TorState,
    child: Option<Child>,
    #[allow(dead_code)]
    job: Option<ProcessJobObject>,
    socks_addr: Option<SocketAddr>,
    unix_socks_path: Option<PathBuf>,
    binary_path: Option<PathBuf>,
    bootstrap: Arc<(Mutex<SharedBootstrapState>, Condvar)>,
    last_error: Option<String>,
    /// Why Tor failed: it didn't connect when it started, or quit after it had.
    failure: Reason,
    /// The program and arguments of the last start, kept after Tor stops.
    command: Option<Vec<String>>,
}

/// Supervised Tor Expert Bundle (`tor.exe` / `tor`) lifecycle manager.
///
/// Guarantees:
/// - Loopback-only SOCKS5 listener (`127.0.0.1:<ephemeral>` with `IsolateSOCKSAuth`) and optional
///   owner-only (`0o700`) Unix domain socket on Unix (`unix:<dir>/tor-socks.sock IsolateSOCKSAuth`)
/// - Zero external `torrc` influence (`--defaults-torrc <absent> --ignore-missing-torrc -f <absent>`)
/// - Owner-only persistent `--DataDirectory` (reuses entry guards across launches)
/// - Windows Job Object (`KILL_ON_JOB_CLOSE`) / Linux `PR_SET_PDEATHSIG(SIGKILL)` +
///   `--__OwningControllerProcess` so Tor never orphans
/// - Fail-closed on timeout (90s) or early exit before `Bootstrapped 100%`
pub struct TorManager {
    data_dir: PathBuf,
    #[cfg(unix)]
    unix_socket_dir: Option<PathBuf>,
    binary_override: Option<PathBuf>,
    bootstrap_timeout: Duration,
    inner: Mutex<ManagedTorInner>,
}

impl TorManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let discovered = locate_tor_binary();
        let initial_state = if discovered.is_some() {
            TorState::Stopped
        } else {
            TorState::Unavailable
        };
        let bootstrap = Arc::new((
            Mutex::new(SharedBootstrapState {
                percent: 0,
                bootstrapped: false,
                eof: false,
                last_notice: None,
            }),
            Condvar::new(),
        ));
        Self {
            data_dir,
            #[cfg(unix)]
            unix_socket_dir: None,
            binary_override: None,
            bootstrap_timeout: DEFAULT_BOOTSTRAP_TIMEOUT,
            inner: Mutex::new(ManagedTorInner {
                state: initial_state,
                child: None,
                job: None,
                socks_addr: None,
                unix_socks_path: None,
                binary_path: discovered,
                bootstrap,
                last_error: None,
                failure: Reason::TorUnavailable,
                command: None,
            }),
        }
    }

    /// Configures an owner-only (`0o700`) directory where Tor binds a Unix domain socket
    /// (`tor-socks.sock`) with `IsolateSOCKSAuth` alongside the loopback TCP listener.
    #[cfg(unix)]
    pub fn with_unix_socket_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.unix_socket_dir = Some(dir.into());
        self
    }

    pub fn with_binary_override(mut self, path: Option<PathBuf>) -> Self {
        self.binary_override = path.clone();
        if let Ok(mut guard) = self.inner.lock() {
            let resolved = path.or_else(locate_tor_binary);
            if guard.child.is_none() {
                guard.state = if resolved.is_some() {
                    TorState::Stopped
                } else {
                    TorState::Unavailable
                };
            }
            guard.binary_path = resolved;
        }
        self
    }

    pub fn with_bootstrap_timeout(mut self, timeout: Duration) -> Self {
        self.bootstrap_timeout = timeout;
        self
    }

    /// The Tor program a start runs: the override, or the one `locate_tor_binary` finds.
    pub fn resolve_binary(&self) -> Option<PathBuf> {
        self.binary_override
            .clone()
            .filter(|p| p.is_file())
            .or_else(locate_tor_binary)
    }

    /// Starts the managed Tor daemon and waits up to `bootstrap_timeout` (default 90s) for
    /// `[notice] Bootstrapped 100%`. Fails closed and stops the child on timeout or early exit.
    /// `check` sees the program found before it runs; a program it refuses never runs, and
    /// Tor keeps why until it starts again.
    pub fn start(
        &self,
        check: impl FnOnce(&Path) -> Result<(), (Reason, String)>,
    ) -> Result<TorStatus, TorError> {
        let current = self.status();
        if current.state == TorState::Bootstrapped {
            return Ok(current);
        }
        // Clean up any previous stopped/failed handle first.
        let _ = self.reset();

        let binary = self.resolve_binary().ok_or(TorError::BinaryNotFound)?;
        if let Err((reason, detail)) = check(&binary) {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = TorState::Failed;
            guard.last_error = Some(detail.clone());
            guard.failure = reason;
            return Err(TorError::Refused(reason, detail));
        }
        // Every start that ends short of 100% is the Mac's `torUnavailable`.
        self.launch(binary).inspect_err(|err| {
            self.terminate_child_locked();
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = TorState::Failed;
            guard.socks_addr = None;
            guard.last_error = Some(format!("{err:?}"));
            guard.failure = Reason::TorUnavailable;
        })
    }

    fn launch(&self, binary: PathBuf) -> Result<TorStatus, TorError> {
        let tor_data_dir = self.data_dir.join("tor");
        make_owner_only_dir(&tor_data_dir).map_err(|e| TorError::DataDir(e.to_string()))?;

        let socks_port = allocate_loopback_port()?;
        let socks_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, socks_port));
        let unix_socks_path: Option<PathBuf>;
        let args = {
            #[cfg(unix)]
            {
                if let Some(ref sock_dir) = self.unix_socket_dir {
                    make_owner_only_dir(sock_dir)
                        .map_err(|e| TorError::DataDir(e.to_string()))?;
                    let sock_path = default_tor_unix_socket_path(sock_dir);
                    let _ = fs::remove_file(&sock_path);
                    let built = build_tor_args_with_unix_socket(
                        &tor_data_dir,
                        &sock_path,
                        Some(socks_port),
                        std::process::id(),
                    );
                    unix_socks_path = Some(sock_path);
                    built
                } else {
                    unix_socks_path = None;
                    build_tor_args(&tor_data_dir, socks_port, std::process::id())
                }
            }
            #[cfg(not(unix))]
            {
                unix_socks_path = None;
                build_tor_args(&tor_data_dir, socks_port, std::process::id())
            }
        };

        let mut cmd = Command::new(&binary);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        #[cfg(target_os = "linux")]
        {
            let existing = std::env::var_os("LD_LIBRARY_PATH");
            if let Some(ld_path) = build_tor_ld_library_path(&binary, existing.as_deref()) {
                cmd.env("LD_LIBRARY_PATH", ld_path);
            }
        }
        configure_child_death_signal(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| TorError::SpawnFailed(e.to_string()))?;

        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| TorError::SpawnFailed("Tor stdout pipe unavailable".to_string()))?;

        let bootstrap = Arc::new((
            Mutex::new(SharedBootstrapState {
                percent: 0,
                bootstrapped: false,
                eof: false,
                last_notice: None,
            }),
            Condvar::new(),
        ));

        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = TorState::Starting;
            guard.child = Some(child);
            guard.job = job;
            guard.socks_addr = Some(socks_addr);
            guard.unix_socks_path = unix_socks_path;
            guard.binary_path = Some(binary.clone());
            guard.bootstrap = Arc::clone(&bootstrap);
            guard.last_error = None;
            guard.command = Some(command_line(&cmd));
        }

        // Dedicated reader thread mirroring CloakHost/Tor.swift: drains stdout until process exit
        // so the pipe never stalls Tor after bootstrap completes.
        let reader_state = Arc::clone(&bootstrap);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let (lock, cv) = &*reader_state;
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        st.eof = true;
                        cv.notify_all();
                        break;
                    }
                    Ok(_) => {
                        let trimmed = line.trim();
                        if let Some(progress) = parse_tor_bootstrap_line(trimmed) {
                            let (lock, cv) = &*reader_state;
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            st.percent = progress.percent;
                            st.last_notice = Some(format!(
                                "Bootstrapped {}% ({})",
                                progress.percent,
                                if progress.tag.is_empty() {
                                    progress.summary.as_str()
                                } else {
                                    progress.tag.as_str()
                                }
                            ));
                            if progress.percent >= 100 {
                                st.bootstrapped = true;
                                cv.notify_all();
                            }
                        }
                    }
                }
            }
        });

        let deadline = Instant::now() + self.bootstrap_timeout;
        let (lock, cv) = &*bootstrap;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !st.bootstrapped && !st.eof {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next_st, timeout_res) = cv
                .wait_timeout(st, remaining)
                .unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if timeout_res.timed_out() {
                break;
            }
        }
        let succeeded = st.bootstrapped;
        let eof = st.eof;
        let last_notice = st.last_notice.clone();
        drop(st);

        if succeeded {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = TorState::Bootstrapped;
            guard.last_error = None;
            drop(guard);
            return Ok(self.status());
        }

        // Fail closed: `start` terminates Tor at once so no partially bootstrapped process lingers.
        let err = if eof {
            TorError::ExitedEarly(
                last_notice.unwrap_or_else(|| "process exited without reaching 100%".to_string()),
            )
        } else {
            TorError::BootstrapTimeout(self.bootstrap_timeout.as_secs())
        };
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = TorState::Failed;
            guard.socks_addr = None;
            guard.unix_socks_path = None;
            guard.last_error = Some(err.to_string());
        }
        Err(err)
    }

    /// Stops the managed Tor daemon cleanly if running. Tor that stopped by itself keeps why
    /// until it starts again.
    pub fn stop(&self) -> TorStatus {
        let status = self.status();
        if status.state == TorState::Failed {
            return status;
        }
        self.reset()
    }

    /// Ends Tor if it runs and clears what its last run left.
    fn reset(&self) -> TorStatus {
        self.terminate_child_locked();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let resolved = self.resolve_binary();
        guard.binary_path = resolved.clone();
        guard.state = if resolved.is_some() {
            TorState::Stopped
        } else {
            TorState::Unavailable
        };
        guard.socks_addr = None;
        guard.unix_socks_path = None;
        guard.last_error = None;
        {
            let (lock, _) = &*guard.bootstrap;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.percent = 0;
            st.bootstrapped = false;
        }
        drop(guard);
        self.status()
    }

    /// The program and arguments Tor was last started with, if it was started since Cloak opened.
    pub fn command(&self) -> Option<Vec<String>> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .command
            .clone()
    }

    /// The process id of the Tor Cloak started, while it has one.
    pub fn pid(&self) -> Option<u32> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .child
            .as_ref()
            .map(Child::id)
    }

    /// Returns the active loopback SOCKS5 address ONLY when Tor is bootstrapped and alive.
    pub fn socks_addr(&self) -> Option<SocketAddr> {
        let status = self.status();
        if status.state == TorState::Bootstrapped {
            status.socks_addr.and_then(|s| s.parse().ok())
        } else {
            None
        }
    }

    /// Waits, blocking, until the Tor that runs now ends, then returns its status, which says
    /// why when it ended by itself. Its output closes as it exits; one whose output can no longer
    /// be read is ended here. Returns at once when none runs, and quietly once Cloak stops it.
    pub fn wait_for_exit(&self) -> TorStatus {
        let bootstrap = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.child.is_none() {
                drop(guard);
                return self.status();
            }
            Arc::clone(&guard.bootstrap)
        };
        {
            let (lock, cv) = &*bootstrap;
            let st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ended = cv.wait_while(st, |st| !st.eof);
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if Arc::ptr_eq(&guard.bootstrap, &bootstrap)
            && let Some(child) = guard.child.as_mut()
        {
            let _ = child.kill();
            if let Ok(exit) = child.wait() {
                Self::ended(&mut guard, exit);
            }
        }
        drop(guard);
        self.status()
    }

    /// Records that Tor ended by itself.
    fn ended(guard: &mut ManagedTorInner, exit: ExitStatus) {
        guard.child = None;
        guard.job = None;
        guard.socks_addr = None;
        guard.unix_socks_path = None;
        // Quitting after it connected is the Mac's `torStopped`; before, `start` says why.
        guard.failure = if guard.state == TorState::Bootstrapped {
            Reason::TorStopped
        } else {
            Reason::TorUnavailable
        };
        guard.state = TorState::Failed;
        guard.last_error = Some(format!("Tor daemon exited unexpectedly ({exit})"));
    }

    /// Returns the active owner-only Unix domain socket SOCKS5 path when configured & bootstrapped.
    #[cfg(unix)]
    pub fn unix_socks_path(&self) -> Option<PathBuf> {
        let status = self.status();
        if status.state == TorState::Bootstrapped {
            status.unix_socks_path.map(PathBuf::from)
        } else {
            None
        }
    }

    /// Inspects live Tor process liveness and returns the current status snapshot.
    pub fn status(&self) -> TorStatus {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(child) = guard.child.as_mut()
            && let Ok(Some(exit)) = child.try_wait()
        {
            Self::ended(&mut guard, exit);
        }

        let percent = {
            let (lock, _) = &*guard.bootstrap;
            lock.lock().unwrap_or_else(|e| e.into_inner()).percent
        };

        let summary = match guard.state {
            TorState::Bootstrapped => "Connected to Tor.".to_string(),
            TorState::Starting => format!("Connecting to Tor, {percent}% done."),
            TorState::Stopped => "Tor is stopped.".to_string(),
            // A program the check refused: starting again won't get past it.
            TorState::Failed if !guard.failure.starts_again() => guard.failure.to_string(),
            TorState::Failed => "Tor couldn't connect. Press Start Tor to try again.".to_string(),
            TorState::Unavailable => "Tor isn't on this PC. Reinstall Cloak to add it.".to_string(),
        };

        TorStatus {
            state: guard.state,
            bootstrap_percent: if guard.state == TorState::Bootstrapped {
                100
            } else {
                percent
            },
            socks_addr: if guard.state == TorState::Bootstrapped {
                guard.socks_addr.map(|a| a.to_string())
            } else {
                None
            },
            unix_socks_path: if guard.state == TorState::Bootstrapped {
                guard
                    .unix_socks_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
            } else {
                None
            },
            binary_path: guard
                .binary_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            summary,
            last_error: guard.last_error.clone(),
            stop_reason: match guard.state {
                TorState::Failed => Some(guard.failure),
                // No Tor program was found to start.
                TorState::Unavailable => Some(Reason::PartMissing),
                TorState::Stopped | TorState::Starting | TorState::Bootstrapped => None,
            },
        }
    }

    fn terminate_child_locked(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = guard.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        guard.job = None;
        if let Some(sock_path) = guard.unix_socks_path.take() {
            let _ = fs::remove_file(sock_path);
        }
    }
}

impl Drop for TorManager {
    fn drop(&mut self) {
        self.terminate_child_locked();
    }
}

/// Composes a clean `LD_LIBRARY_PATH` prepending `binary`'s parent directory ahead of any
/// existing entries so the standalone Tor Expert Bundle's `.so*` libraries always resolve
/// cleanly regardless of the host Linux distribution's OpenSSL/libevent versions.
#[cfg(any(target_os = "linux", test))]
pub fn build_tor_ld_library_path(binary: &Path, existing: Option<&OsStr>) -> Option<OsString> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = binary.parent().filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(parent.to_path_buf());
    }
    if let Some(prev) = existing {
        for entry in std::env::split_paths(prev) {
            if !entry.as_os_str().is_empty() && !dirs.iter().any(|d| d == &entry) {
                dirs.push(entry);
            }
        }
    }
    if dirs.is_empty() {
        return None;
    }
    std::env::join_paths(dirs).ok()
}

fn allocate_loopback_port() -> Result<u16, TorError> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|e| TorError::PortAllocation(e.to_string()))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| TorError::PortAllocation(e.to_string()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverConfig {
    pub urls: Vec<String>,
    #[serde(default = "default_cover_rate")]
    pub rate: f64,
    #[serde(default = "default_cover_concurrency")]
    pub concurrency: usize,
}

fn default_cover_rate() -> f64 {
    0.05
}

fn default_cover_concurrency() -> usize {
    2
}

/// Cover traffic policy enforcing Cloak's invariant that cover traffic is ALWAYS
/// locked ON for `zkAPI` (unlinkable anonymous inference) using `reference/cover.json`.
#[derive(Debug, Clone)]
pub struct CoverTrafficPolicy {
    config: CoverConfig,
}

impl CoverTrafficPolicy {
    pub const MIN_INTERVAL_MS: u64 = 1_000;
    pub const MAX_INTERVAL_MS: u64 = 120_000;

    /// Loads the compile-time embedded `reference/cover.json` target catalog.
    pub fn embedded() -> Self {
        let config = serde_json::from_str::<CoverConfig>(EMBEDDED_COVER_JSON)
            .expect("embedded reference/cover.json must remain valid JSON");
        Self { config }
    }

    /// Loads cover configuration from an optional path, falling back to `embedded()`.
    pub fn load_from_path_or_embedded(path: Option<&Path>) -> Self {
        if let Some(p) = path
            && let Ok(text) = fs::read_to_string(p)
            && let Ok(cfg) = serde_json::from_str::<CoverConfig>(&text)
            && !cfg.urls.is_empty()
        {
            return Self { config: cfg };
        }
        Self::embedded()
    }

    /// Structural security invariant: cover traffic is ALWAYS locked ON for `zkAPI`
    /// and cannot be disabled by user preferences or configuration drift.
    pub const fn locked_on_for_zkapi(&self) -> bool {
        true
    }

    /// Resolves whether cover traffic must run for a given `DoorRoute`.
    /// For `DoorRoute::Zkapi`, returns `true` unconditionally regardless of `user_enabled`.
    pub const fn effective_enabled_for_route(&self, route: DoorRoute, user_enabled: bool) -> bool {
        match route {
            DoorRoute::Zkapi => true,
            DoorRoute::Local => false,
            DoorRoute::Near | DoorRoute::Venice | DoorRoute::Tempo | DoorRoute::Surplus => {
                user_enabled
            }
        }
    }

    pub fn target_count(&self) -> usize {
        self.config.urls.len()
    }

    pub fn urls(&self) -> &[String] {
        &self.config.urls
    }

    pub fn rate_per_second(&self) -> f64 {
        if self.config.rate.is_finite() && self.config.rate > 0.0 {
            self.config.rate
        } else {
            default_cover_rate()
        }
    }

    pub fn concurrency(&self) -> usize {
        self.config.concurrency.max(1)
    }

    /// Computes a Poisson-like jittered inter-arrival interval in milliseconds from a
    /// uniform random input `u` in `(0, 1)`, clamped safely to `[1_000 ms, 120_000 ms]`.
    pub fn next_interval_ms(&self, unit_random: f64) -> u64 {
        let u = if unit_random.is_finite() {
            unit_random.clamp(1e-6, 1.0 - 1e-6)
        } else {
            0.5
        };
        let lambda = self.rate_per_second();
        let secs = -(1.0 - u).ln() / lambda;
        let ms = (secs * 1_000.0).round();
        if !ms.is_finite() {
            return Self::MAX_INTERVAL_MS;
        }
        (ms as u64).clamp(Self::MIN_INTERVAL_MS, Self::MAX_INTERVAL_MS)
    }

    pub fn pick_target(&self, index_random: usize) -> Option<&str> {
        if self.config.urls.is_empty() {
            return None;
        }
        Some(self.config.urls[index_random % self.config.urls.len()].as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tor_bootstrap_progress_lines() {
        let p0 = parse_tor_bootstrap_line(
            "Dec 02 10:00:00.000 [notice] Bootstrapped 0% (starting): Starting",
        )
        .unwrap();
        assert_eq!(p0.percent, 0);
        assert_eq!(p0.tag, "starting");

        let p45 = parse_tor_bootstrap_line(
            "Dec 02 10:00:02.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors",
        )
        .unwrap();
        assert_eq!(p45.percent, 45);
        assert_eq!(p45.tag, "requesting_descriptors");

        let p100 = parse_tor_bootstrap_line(
            "Dec 02 10:00:05.000 [notice] Bootstrapped 100% (done): Done",
        )
        .unwrap();
        assert_eq!(p100.percent, 100);
        assert_eq!(p100.tag, "done");

        assert!(parse_tor_bootstrap_line("[warn] unrelated log line").is_none());
        assert!(parse_tor_bootstrap_line("[notice] Bootstrapped 150% (invalid)").is_none());
    }

    #[test]
    fn builds_exact_hardened_tor_arguments() {
        let dir = Path::new("/tmp/cloak-tor-test");
        let args = build_tor_args(dir, 19050, 4242);
        assert!(args.contains(&"--defaults-torrc".to_string()));
        assert!(args.contains(&"--ignore-missing-torrc".to_string()));
        assert!(args.contains(&"127.0.0.1:19050 IsolateSOCKSAuth".to_string()));
        assert!(args.contains(&"--__OwningControllerProcess".to_string()));
        assert!(args.contains(&"4242".to_string()));
        assert!(args.contains(&"notice stdout".to_string()));
    }

    #[test]
    fn cover_traffic_policy_embeds_reference_catalog_and_locks_on_for_zkapi() {
        let policy = CoverTrafficPolicy::embedded();
        assert!(policy.locked_on_for_zkapi());
        assert!(policy.target_count() >= 50);
        assert!(policy.urls().iter().all(|u| u.starts_with("https://")));
        // Cannot be turned off for zkAPI regardless of user toggle.
        assert!(policy.effective_enabled_for_route(DoorRoute::Zkapi, false));
        assert!(policy.effective_enabled_for_route(DoorRoute::Zkapi, true));
        // Local never sends cover traffic.
        assert!(!policy.effective_enabled_for_route(DoorRoute::Local, true));

        // Jittered intervals always remain bounded even on extreme inputs.
        for u in [0.0, 0.01, 0.5, 0.99, 1.0, f64::NAN, -5.0] {
            let ms = policy.next_interval_ms(u);
            assert!((CoverTrafficPolicy::MIN_INTERVAL_MS..=CoverTrafficPolicy::MAX_INTERVAL_MS).contains(&ms));
        }
        assert!(policy.pick_target(0).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn tor_manager_bootstraps_and_stops_mock_daemon_cleanly() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock-tor");
        let ran = dir.path().join("ran");
        fs::write(
            &script,
            "#!/bin/sh\n\
             : > \"$(dirname \"$0\")/ran\"\n\
             echo 'Dec 02 10:00:00 [notice] Bootstrapped 25% (loading_status): Loading'\n\
             echo 'Dec 02 10:00:01 [notice] Bootstrapped 100% (done): Done'\n\
             sleep 30\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        let mgr = TorManager::new(dir.path())
            .with_binary_override(Some(script.clone()))
            .with_bootstrap_timeout(Duration::from_secs(5));

        // A program the check refuses never runs, and Tor says why until it starts again.
        let mut checked = None;
        let refused = mgr.start(|binary| {
            checked = Some(binary.to_path_buf());
            Err((Reason::PartChanged, "tor: changed".to_string()))
        });
        assert!(matches!(refused, Err(TorError::Refused(Reason::PartChanged, _))));
        assert_eq!(checked, Some(script));
        assert!(!ran.exists());
        assert_eq!(mgr.pid(), None);
        let status = mgr.status();
        assert_eq!(status.state, TorState::Failed);
        assert_eq!(status.stop_reason, Some(Reason::PartChanged));
        assert_eq!(mgr.stop().stop_reason, Some(Reason::PartChanged));

        let started = mgr.start(|_| Ok(())).expect("mock tor should bootstrap");
        assert!(ran.exists());
        assert_eq!(started.state, TorState::Bootstrapped);
        assert_eq!(started.bootstrap_percent, 100);
        assert!(mgr.socks_addr().is_some());

        let stopped = mgr.stop();
        assert_eq!(stopped.state, TorState::Stopped);
        assert!(mgr.socks_addr().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn builds_unix_domain_socket_tor_args_with_isolate_socks_auth() {
        let dir = Path::new("/tmp/cloak-tor-data");
        let sock = default_tor_unix_socket_path(Path::new("/run/user/1000/regents-cloak"));
        assert_eq!(sock, PathBuf::from("/run/user/1000/regents-cloak/tor-socks.sock"));

        // Unix-only SocksPort (no TCP loopback listener).
        let unix_only = build_tor_args_with_unix_socket(dir, &sock, None, 9999);
        assert!(unix_only.contains(&"unix:/run/user/1000/regents-cloak/tor-socks.sock IsolateSOCKSAuth".to_string()));
        assert!(!unix_only.iter().any(|a| a.contains("127.0.0.1:")));
        assert!(unix_only.contains(&"--__OwningControllerProcess".to_string()));

        // Dual Unix + loopback SocksPort, plus whitespace quoting.
        let spaced = Path::new("/tmp/cloak dir/tor-socks.sock");
        let dual = build_tor_args_with_unix_socket(dir, spaced, Some(19051), 9999);
        assert!(dual.contains(&"unix:\"/tmp/cloak dir/tor-socks.sock\" IsolateSOCKSAuth".to_string()));
        assert!(dual.contains(&"127.0.0.1:19051 IsolateSOCKSAuth".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn tor_manager_with_unix_socket_dir_creates_owner_only_dir_and_tracks_socket() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let sock_dir = dir.path().join("runtime-sock");
        let args_dump = dir.path().join("args.txt");
        let script = dir.path().join("mock-tor-unix");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 printf '%s\\n' \"$@\" > '{}'\n\
                 echo 'Dec 02 10:00:01 [notice] Bootstrapped 100% (done): Done'\n\
                 sleep 30\n",
                args_dump.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        let mgr = TorManager::new(dir.path())
            .with_unix_socket_dir(&sock_dir)
            .with_binary_override(Some(script))
            .with_bootstrap_timeout(Duration::from_secs(5));
        let started = mgr
            .start(|_| Ok(()))
            .expect("mock tor with unix socket should bootstrap");
        assert_eq!(started.state, TorState::Bootstrapped);
        assert_eq!(
            started.unix_socks_path.as_deref(),
            Some(sock_dir.join("tor-socks.sock").to_string_lossy().as_ref())
        );
        assert_eq!(
            mgr.unix_socks_path(),
            Some(sock_dir.join("tor-socks.sock"))
        );

        let dir_mode = fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        let recorded_args = fs::read_to_string(&args_dump).unwrap();
        assert!(recorded_args.contains("tor-socks.sock"));
        assert!(recorded_args.contains("IsolateSOCKSAuth"));

        let stopped = mgr.stop();
        assert_eq!(stopped.state, TorState::Stopped);
        assert!(mgr.unix_socks_path().is_none());
    }

    #[test]
    fn builds_linux_tor_ld_library_path_without_duplicates() {
        let bin = Path::new("/usr/lib/Regents Cloak/binaries/tor");
        let existing = std::env::join_paths([
            Path::new("/usr/local/lib"),
            Path::new("/usr/lib/Regents Cloak/binaries"),
        ])
        .unwrap();
        let combined = build_tor_ld_library_path(bin, Some(&existing)).unwrap();
        let parts: Vec<PathBuf> = std::env::split_paths(&combined).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/usr/lib/Regents Cloak/binaries"),
                PathBuf::from("/usr/local/lib"),
            ]
        );
    }
}
