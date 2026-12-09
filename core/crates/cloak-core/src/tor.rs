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

const EMBEDDED_COVER_JSON: &str = include_str!("../../../../reference/cover.json");
pub const DEFAULT_BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(90);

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
    pub stop_reason: Option<Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorBootstrapProgress {
    pub percent: u8,
    pub tag: String,
    pub summary: String,
}

pub fn parse_tor_bootstrap_line(line: &str) -> Option<TorBootstrapProgress> {
    let rest = line.split_once("[notice] Bootstrapped ")?.1;
    let (pct_str, after) = rest.split_once('%')?;
    let percent: u8 = pct_str.trim().parse().ok().filter(|&p| p <= 100)?;
    let after_pct = after.trim();
    let (tag, summary) = match after_pct.strip_prefix('(').and_then(|s| s.split_once(')')) {
        Some((t, tail)) => {
            let clean = tail.trim().trim_start_matches(':').trim();
            (t.trim().to_string(), if clean.is_empty() { after_pct.into() } else { clean.into() })
        }
        None => (String::new(), after_pct.to_string()),
    };
    Some(TorBootstrapProgress { percent, tag, summary })
}

pub fn locate_tor_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_TOR_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() { return Some(p); }
    }
    let bin = if cfg!(windows) { "tor.exe" } else { "tor" };

    if let Ok(exe) = std::env::current_exe() && let Some(parent) = exe.parent() {
        #[cfg(target_os = "linux")]
        let prefixes = [
            "", "tor", "binaries",
            "../lib/Regents Cloak/binaries", "../lib/Regents Cloak/tor", "../lib/Regents Cloak",
            "../lib/regents-cloak/binaries", "../lib/regents-cloak/tor", "../lib/regents-cloak",
        ];
        #[cfg(not(target_os = "linux"))]
        let prefixes = ["", "tor", "binaries"];
        for rel in prefixes {
            let p = if rel.is_empty() { parent.join(bin) } else { parent.join(rel).join(bin) };
            if p.is_file() { return Some(p); }
        }
    }

    if let Ok(mut dir) = std::env::current_dir() {
        for _ in 0..6 {
            for rel in ["host/.build/tor", "windows/src-tauri/target/cloud-binaries", "windows/src-tauri/binaries"] {
                let p = dir.join(rel).join(bin);
                if p.is_file() { return Some(p); }
            }
            if !dir.pop() { break; }
        }
    }

    #[cfg(target_os = "linux")]
    for std_path in [
        "/usr/lib/Regents Cloak/binaries/tor", "/usr/lib/Regents Cloak/tor",
        "/usr/lib/regents-cloak/binaries/tor", "/usr/lib/regents-cloak/tor",
        "/usr/bin/tor", "/usr/sbin/tor",
    ] {
        let p = PathBuf::from(std_path);
        if p.is_file() { return Some(p); }
    }

    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .map(|entry| entry.join(bin))
        .find(|p| p.is_file())
}

fn build_tor_args_with_ports(data_dir: &Path, socks_specs: &[String], owner_pid: u32) -> Vec<String> {
    let absent = data_dir.join("torrc").to_string_lossy().into_owned();
    let mut args = vec![
        "--defaults-torrc".into(), absent.clone(),
        "--ignore-missing-torrc".into(),
        "-f".into(), absent,
    ];
    for spec in socks_specs {
        args.push("--SocksPort".into());
        args.push(spec.clone());
    }
    args.extend([
        "--CircuitBuildTimeout".into(), "20".into(),
        "--SocksTimeout".into(), "30".into(),
        "--DataDirectory".into(), data_dir.to_string_lossy().into_owned(),
        "--Log".into(), "notice stdout".into(),
        "--__OwningControllerProcess".into(), owner_pid.to_string(),
    ]);
    args
}

pub fn build_tor_args(data_dir: &Path, socks_port: u16, owner_pid: u32) -> Vec<String> {
    build_tor_args_with_ports(data_dir, &[format!("127.0.0.1:{socks_port} IsolateSOCKSAuth")], owner_pid)
}

#[cfg(unix)]
pub fn default_tor_unix_socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("tor-socks.sock")
}

#[cfg(unix)]
pub fn build_tor_args_with_unix_socket(
    data_dir: &Path,
    unix_socket: &Path,
    loopback_port: Option<u16>,
    owner_pid: u32,
) -> Vec<String> {
    let sock_str = unix_socket.to_string_lossy();
    let unix_spec = if sock_str.chars().any(char::is_whitespace) {
        format!("unix:\"{}\" IsolateSOCKSAuth", sock_str.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("unix:{sock_str} IsolateSOCKSAuth")
    };
    let mut specs = vec![unix_spec];
    if let Some(port) = loopback_port {
        specs.push(format!("127.0.0.1:{port} IsolateSOCKSAuth"));
    }
    build_tor_args_with_ports(data_dir, &specs, owner_pid)
}

#[derive(Default)]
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
    failure: Reason,
    command: Option<Vec<String>>,
}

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
        let discovered = locate_tor_binary();
        let initial_state = if discovered.is_some() { TorState::Stopped } else { TorState::Unavailable };
        Self {
            data_dir: data_dir.into(),
            #[cfg(unix)]
            unix_socket_dir: None,
            binary_override: None,
            bootstrap_timeout: DEFAULT_BOOTSTRAP_TIMEOUT,
            inner: Mutex::new(ManagedTorInner {
                state: initial_state, child: None, job: None, socks_addr: None, unix_socks_path: None,
                binary_path: discovered,
                bootstrap: Arc::new((Mutex::new(SharedBootstrapState::default()), Condvar::new())),
                last_error: None, failure: Reason::TorUnavailable, command: None,
            }),
        }
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, ManagedTorInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(unix)]
    pub fn with_unix_socket_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.unix_socket_dir = Some(dir.into());
        self
    }

    pub fn with_binary_override(mut self, path: Option<PathBuf>) -> Self {
        self.binary_override = path.clone();
        if let Ok(mut g) = self.inner.lock() {
            let resolved = path.or_else(locate_tor_binary);
            if g.child.is_none() {
                g.state = if resolved.is_some() { TorState::Stopped } else { TorState::Unavailable };
            }
            g.binary_path = resolved;
        }
        self
    }

    pub fn with_bootstrap_timeout(mut self, timeout: Duration) -> Self {
        self.bootstrap_timeout = timeout;
        self
    }

    pub fn resolve_binary(&self) -> Option<PathBuf> {
        self.binary_override.clone().filter(|p| p.is_file()).or_else(locate_tor_binary)
    }

    pub fn start(&self, check: impl FnOnce(&Path) -> Result<(), (Reason, String)>) -> Result<TorStatus, TorError> {
        let current = self.status();
        if current.state == TorState::Bootstrapped {
            return Ok(current);
        }
        let _ = self.reset();
        let binary = self.resolve_binary().ok_or(TorError::BinaryNotFound)?;
        if let Err((reason, detail)) = check(&binary) {
            let mut g = self.lock_inner();
            g.state = TorState::Failed;
            g.last_error = Some(detail.clone());
            g.failure = reason;
            return Err(TorError::Refused(reason, detail));
        }
        self.launch(binary).inspect_err(|err| {
            self.terminate_child_locked();
            let mut g = self.lock_inner();
            g.state = TorState::Failed;
            g.socks_addr = None;
            g.last_error = Some(format!("{err:?}"));
            g.failure = Reason::TorUnavailable;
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
            if let Some(ref sock_dir) = self.unix_socket_dir {
                make_owner_only_dir(sock_dir).map_err(|e| TorError::DataDir(e.to_string()))?;
                let sock_path = default_tor_unix_socket_path(sock_dir);
                let _ = fs::remove_file(&sock_path);
                let built = build_tor_args_with_unix_socket(&tor_data_dir, &sock_path, Some(socks_port), std::process::id());
                unix_socks_path = Some(sock_path);
                built
            } else {
                unix_socks_path = None;
                build_tor_args(&tor_data_dir, socks_port, std::process::id())
            }
            #[cfg(not(unix))]
            {
                unix_socks_path = None;
                build_tor_args(&tor_data_dir, socks_port, std::process::id())
            }
        };

        let mut cmd = Command::new(&binary);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        #[cfg(target_os = "linux")]
        if let Some(ld) = build_tor_ld_library_path(&binary, std::env::var_os("LD_LIBRARY_PATH").as_deref()) {
            cmd.env("LD_LIBRARY_PATH", ld);
        }
        configure_child_death_signal(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| TorError::SpawnFailed(e.to_string()))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let stdout = child.stdout.take().ok_or_else(|| TorError::SpawnFailed("Tor stdout pipe unavailable".into()))?;
        let bootstrap = Arc::new((Mutex::new(SharedBootstrapState::default()), Condvar::new()));

        {
            let mut g = self.lock_inner();
            g.state = TorState::Starting;
            g.child = Some(child);
            g.job = job;
            g.socks_addr = Some(socks_addr);
            g.unix_socks_path = unix_socks_path;
            g.binary_path = Some(binary);
            g.bootstrap = Arc::clone(&bootstrap);
            g.last_error = None;
            g.command = Some(command_line(&cmd));
        }

        let reader_state = Arc::clone(&bootstrap);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let (lock, cv) = &*reader_state;
                        lock.lock().unwrap_or_else(|e| e.into_inner()).eof = true;
                        cv.notify_all();
                        break;
                    }
                    Ok(_) => {
                        if let Some(p) = parse_tor_bootstrap_line(line.trim()) {
                            let (lock, cv) = &*reader_state;
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            st.percent = p.percent;
                            st.last_notice = Some(format!(
                                "Bootstrapped {}% ({})",
                                p.percent,
                                if p.tag.is_empty() { p.summary.as_str() } else { p.tag.as_str() }
                            ));
                            if p.percent >= 100 {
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
        while !st.bootstrapped && !st.eof && Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let (next_st, timeout_res) = cv.wait_timeout(st, rem).unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if timeout_res.timed_out() { break; }
        }
        let (succeeded, eof, last_notice) = (st.bootstrapped, st.eof, st.last_notice.clone());
        drop(st);

        if succeeded {
            let mut g = self.lock_inner();
            g.state = TorState::Bootstrapped;
            g.last_error = None;
            drop(g);
            return Ok(self.status());
        }
        let err = if eof {
            TorError::ExitedEarly(last_notice.unwrap_or_else(|| "process exited without reaching 100%".into()))
        } else {
            TorError::BootstrapTimeout(self.bootstrap_timeout.as_secs())
        };
        let mut g = self.lock_inner();
        g.state = TorState::Failed;
        g.socks_addr = None;
        g.unix_socks_path = None;
        g.last_error = Some(err.to_string());
        Err(err)
    }

    pub fn stop(&self) -> TorStatus {
        let status = self.status();
        if status.state == TorState::Failed { status } else { self.reset() }
    }

    fn reset(&self) -> TorStatus {
        self.terminate_child_locked();
        {
            let mut g = self.lock_inner();
            let resolved = self.resolve_binary();
            g.state = if resolved.is_some() { TorState::Stopped } else { TorState::Unavailable };
            g.binary_path = resolved;
            g.socks_addr = None;
            g.unix_socks_path = None;
            g.last_error = None;
            let mut st = g.bootstrap.0.lock().unwrap_or_else(|e| e.into_inner());
            st.percent = 0;
            st.bootstrapped = false;
        }
        self.status()
    }

    pub fn command(&self) -> Option<Vec<String>> { self.lock_inner().command.clone() }
    pub fn pid(&self) -> Option<u32> { self.lock_inner().child.as_ref().map(Child::id) }

    pub fn socks_addr(&self) -> Option<SocketAddr> {
        let status = self.status();
        (status.state == TorState::Bootstrapped).then(|| status.socks_addr?.parse().ok()).flatten()
    }

    pub fn wait_for_exit(&self) -> TorStatus {
        let bootstrap = {
            let g = self.lock_inner();
            if g.child.is_none() { drop(g); return self.status(); }
            Arc::clone(&g.bootstrap)
        };
        {
            let (lock, cv) = &*bootstrap;
            drop(cv.wait_while(lock.lock().unwrap_or_else(|e| e.into_inner()), |st| !st.eof));
        }
        {
            let mut g = self.lock_inner();
            if Arc::ptr_eq(&g.bootstrap, &bootstrap) && let Some(child) = g.child.as_mut() {
                let _ = child.kill();
                if let Ok(exit) = child.wait() { Self::ended(&mut g, exit); }
            }
        }
        self.status()
    }

    fn ended(g: &mut ManagedTorInner, exit: ExitStatus) {
        g.child = None;
        if let Some(j) = g.job.take() { j.disarm(); }
        g.socks_addr = None;
        g.unix_socks_path = None;
        g.failure = if g.state == TorState::Bootstrapped { Reason::TorStopped } else { Reason::TorUnavailable };
        g.state = TorState::Failed;
        g.last_error = Some(format!("Tor daemon exited unexpectedly ({exit})"));
    }

    #[cfg(unix)]
    pub fn unix_socks_path(&self) -> Option<PathBuf> {
        let status = self.status();
        (status.state == TorState::Bootstrapped).then(|| status.unix_socks_path.map(PathBuf::from)).flatten()
    }

    pub fn status(&self) -> TorStatus {
        let mut g = self.lock_inner();
        if let Some(child) = g.child.as_mut() && let Ok(Some(exit)) = child.try_wait() {
            Self::ended(&mut g, exit);
        }
        let percent = g.bootstrap.0.lock().unwrap_or_else(|e| e.into_inner()).percent;
        let summary = match g.state {
            TorState::Bootstrapped => "Connected to Tor.".into(),
            TorState::Starting => format!("Connecting to Tor, {percent}% done."),
            TorState::Stopped => "Tor is stopped.".into(),
            TorState::Failed if !g.failure.starts_again() => g.failure.to_string(),
            TorState::Failed => "Tor couldn't connect. Press Start Tor to try again.".into(),
            TorState::Unavailable => "Tor isn't on this PC. Reinstall Cloak to add it.".into(),
        };
        let ready = g.state == TorState::Bootstrapped;
        TorStatus {
            state: g.state,
            bootstrap_percent: if ready { 100 } else { percent },
            socks_addr: ready.then(|| g.socks_addr.map(|a| a.to_string())).flatten(),
            unix_socks_path: ready.then(|| g.unix_socks_path.as_ref().map(|p| p.to_string_lossy().into_owned())).flatten(),
            binary_path: g.binary_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            summary,
            last_error: g.last_error.clone(),
            stop_reason: match g.state {
                TorState::Failed => Some(g.failure),
                TorState::Unavailable => Some(Reason::PartMissing),
                TorState::Stopped | TorState::Starting | TorState::Bootstrapped => None,
            },
        }
    }

    fn terminate_child_locked(&self) {
        let mut g = self.lock_inner();
        g.job = None;
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(sock) = g.unix_socks_path.take() {
            let _ = fs::remove_file(sock);
        }
    }
}

impl Drop for TorManager {
    fn drop(&mut self) { self.terminate_child_locked(); }
}

#[cfg(any(target_os = "linux", test))]
pub fn build_tor_ld_library_path(binary: &Path, existing: Option<&OsStr>) -> Option<OsString> {
    let mut dirs = Vec::new();
    if let Some(parent) = binary.parent().filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(parent.to_path_buf());
    }
    if let Some(prev) = existing {
        for entry in std::env::split_paths(prev) {
            if !entry.as_os_str().is_empty() && !dirs.contains(&entry) {
                dirs.push(entry);
            }
        }
    }
    (!dirs.is_empty()).then(|| std::env::join_paths(dirs).ok()).flatten()
}

fn allocate_loopback_port() -> Result<u16, TorError> {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .and_then(|l| l.local_addr().map(|a| a.port()))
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

fn default_cover_rate() -> f64 { 0.05 }
fn default_cover_concurrency() -> usize { 2 }

#[derive(Debug, Clone)]
pub struct CoverTrafficPolicy {
    config: CoverConfig,
}

impl CoverTrafficPolicy {
    pub const MIN_INTERVAL_MS: u64 = 1_000;
    pub const MAX_INTERVAL_MS: u64 = 120_000;

    pub fn embedded() -> Self {
        Self { config: serde_json::from_str(EMBEDDED_COVER_JSON).expect("embedded reference/cover.json must remain valid JSON") }
    }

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

    pub const fn locked_on_for_zkapi(&self) -> bool { true }

    pub const fn effective_enabled_for_route(&self, route: DoorRoute, user_enabled: bool) -> bool {
        match route {
            DoorRoute::Zkapi => true,
            DoorRoute::Local => false,
            DoorRoute::Near | DoorRoute::Venice | DoorRoute::Tempo | DoorRoute::Surplus
            | DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy
            | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes => user_enabled,
        }
    }

    pub fn target_count(&self) -> usize { self.config.urls.len() }
    pub fn urls(&self) -> &[String] { &self.config.urls }
    pub fn rate_per_second(&self) -> f64 {
        if self.config.rate.is_finite() && self.config.rate > 0.0 { self.config.rate } else { default_cover_rate() }
    }
    pub fn concurrency(&self) -> usize { self.config.concurrency.max(1) }

    pub fn next_interval_ms(&self, unit_random: f64) -> u64 {
        let u = if unit_random.is_finite() { unit_random.clamp(1e-6, 1.0 - 1e-6) } else { 0.5 };
        let ms = (-(1.0 - u).ln() / self.rate_per_second() * 1_000.0).round();
        if !ms.is_finite() { return Self::MAX_INTERVAL_MS; }
        (ms as u64).clamp(Self::MIN_INTERVAL_MS, Self::MAX_INTERVAL_MS)
    }

    pub fn pick_target(&self, index_random: usize) -> Option<&str> {
        (!self.config.urls.is_empty()).then(|| self.config.urls[index_random % self.config.urls.len()].as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write_mock_tor(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        fs::write(&script, body).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        script
    }

    #[test]
    fn parses_tor_bootstrap_progress_lines() {
        for (line, pct, tag) in [
            ("Dec 02 10:00:00.000 [notice] Bootstrapped 0% (starting): Starting", 0, "starting"),
            ("Dec 02 10:00:02.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors", 45, "requesting_descriptors"),
            ("Dec 02 10:00:05.000 [notice] Bootstrapped 100% (done): Done", 100, "done"),
        ] {
            let p = parse_tor_bootstrap_line(line).unwrap();
            assert_eq!((p.percent, p.tag.as_str()), (pct, tag));
        }
        assert!(parse_tor_bootstrap_line("[warn] unrelated log line").is_none());
        assert!(parse_tor_bootstrap_line("[notice] Bootstrapped 150% (invalid)").is_none());
    }

    #[test]
    fn builds_exact_hardened_tor_arguments() {
        let args = build_tor_args(Path::new("/tmp/cloak-tor-test"), 19050, 4242);
        for expected in ["--defaults-torrc", "--ignore-missing-torrc", "127.0.0.1:19050 IsolateSOCKSAuth", "--__OwningControllerProcess", "4242", "notice stdout"] {
            assert!(args.iter().any(|a| a == expected), "missing {expected}");
        }
    }

    #[test]
    fn cover_traffic_policy_embeds_reference_catalog_and_locks_on_for_zkapi() {
        let policy = CoverTrafficPolicy::embedded();
        assert!(policy.locked_on_for_zkapi() && policy.target_count() >= 50 && policy.urls().iter().all(|u| u.starts_with("https://")));
        assert!(policy.effective_enabled_for_route(DoorRoute::Zkapi, false) && policy.effective_enabled_for_route(DoorRoute::Zkapi, true));
        assert!(!policy.effective_enabled_for_route(DoorRoute::Local, true));
        for u in [0.0, 0.01, 0.5, 0.99, 1.0, f64::NAN, -5.0] {
            assert!((CoverTrafficPolicy::MIN_INTERVAL_MS..=CoverTrafficPolicy::MAX_INTERVAL_MS).contains(&policy.next_interval_ms(u)));
        }
        assert!(policy.pick_target(0).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn tor_manager_bootstraps_and_stops_mock_daemon_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let script = write_mock_tor(dir.path(), "mock-tor",
            "#!/bin/sh\n: > \"$(dirname \"$0\")/ran\"\necho 'Dec 02 10:00:00 [notice] Bootstrapped 25% (loading_status): Loading'\necho 'Dec 02 10:00:01 [notice] Bootstrapped 100% (done): Done'\nsleep 30\n");
        let mgr = TorManager::new(dir.path()).with_binary_override(Some(script.clone())).with_bootstrap_timeout(Duration::from_secs(5));

        let mut checked = None;
        let refused = mgr.start(|b| { checked = Some(b.to_path_buf()); Err((Reason::PartChanged, "tor: changed".into())) });
        assert!(matches!(refused, Err(TorError::Refused(Reason::PartChanged, _))));
        assert_eq!(checked, Some(script));
        assert!(!ran.exists() && mgr.pid().is_none());
        let st = mgr.status();
        assert_eq!((st.state, st.stop_reason, mgr.stop().stop_reason), (TorState::Failed, Some(Reason::PartChanged), Some(Reason::PartChanged)));

        let started = mgr.start(|_| Ok(())).expect("mock tor bootstraps");
        assert!(ran.exists() && started.state == TorState::Bootstrapped && started.bootstrap_percent == 100 && mgr.socks_addr().is_some());
        assert!(mgr.stop().state == TorState::Stopped && mgr.socks_addr().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn builds_unix_domain_socket_tor_args_with_isolate_socks_auth() {
        let dir = Path::new("/tmp/cloak-tor-data");
        let sock = default_tor_unix_socket_path(Path::new("/run/user/1000/regents-cloak"));
        assert_eq!(sock, PathBuf::from("/run/user/1000/regents-cloak/tor-socks.sock"));
        let unix_only = build_tor_args_with_unix_socket(dir, &sock, None, 9999);
        assert!(unix_only.contains(&"unix:/run/user/1000/regents-cloak/tor-socks.sock IsolateSOCKSAuth".into()));
        assert!(!unix_only.iter().any(|a| a.contains("127.0.0.1:")) && unix_only.contains(&"--__OwningControllerProcess".into()));
        let dual = build_tor_args_with_unix_socket(dir, Path::new("/tmp/cloak dir/tor-socks.sock"), Some(19051), 9999);
        assert!(dual.contains(&"unix:\"/tmp/cloak dir/tor-socks.sock\" IsolateSOCKSAuth".into()) && dual.contains(&"127.0.0.1:19051 IsolateSOCKSAuth".into()));
    }

    #[cfg(unix)]
    #[test]
    fn tor_manager_with_unix_socket_dir_creates_owner_only_dir_and_tracks_socket() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (sock_dir, args_dump) = (dir.path().join("runtime-sock"), dir.path().join("args.txt"));
        let script = write_mock_tor(dir.path(), "mock-tor-unix",
            &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho 'Dec 02 10:00:01 [notice] Bootstrapped 100% (done): Done'\nsleep 30\n", args_dump.display()));
        let mgr = TorManager::new(dir.path()).with_unix_socket_dir(&sock_dir).with_binary_override(Some(script)).with_bootstrap_timeout(Duration::from_secs(5));
        let started = mgr.start(|_| Ok(())).expect("mock tor with unix socket bootstraps");
        let expected_sock = sock_dir.join("tor-socks.sock");
        assert_eq!(started.state, TorState::Bootstrapped);
        assert_eq!(started.unix_socks_path.as_deref(), Some(expected_sock.to_string_lossy().as_ref()));
        assert_eq!(mgr.unix_socks_path(), Some(expected_sock));
        assert_eq!(fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777, 0o700);
        let recorded = fs::read_to_string(&args_dump).unwrap();
        assert!(recorded.contains("tor-socks.sock") && recorded.contains("IsolateSOCKSAuth"));
        assert!(mgr.stop().state == TorState::Stopped && mgr.unix_socks_path().is_none());
    }

    #[test]
    fn builds_linux_tor_ld_library_path_without_duplicates() {
        let bin = Path::new("/usr/lib/Regents Cloak/binaries/tor");
        let existing = std::env::join_paths([Path::new("/usr/local/lib"), Path::new("/usr/lib/Regents Cloak/binaries")]).unwrap();
        let parts: Vec<PathBuf> = std::env::split_paths(&build_tor_ld_library_path(bin, Some(&existing)).unwrap()).collect();
        assert_eq!(parts, vec![PathBuf::from("/usr/lib/Regents Cloak/binaries"), PathBuf::from("/usr/local/lib")]);
    }
}
