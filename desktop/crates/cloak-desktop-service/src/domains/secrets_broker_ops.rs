//! Cross-platform Secrets & SSH Broker host operations for GPUI `DesktopService`.
//!
//! Owns local CLI script installation (`~/.local/bin/{op-remote,git-ssh-sign}`),
//! Unix `~/.op-broker` compatibility socket symlinks, bounded remote SSH CLI
//! installation, supervised reverse SSH `-R` tunnels tracked via `ProcessJobObject`,
//! and hostbound `ssh-keyscan -t ed25519` pinning.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloak_core::ProcessJobObject;
use cloak_core::secrets_broker::{
    GIT_SSH_SIGN_SCRIPT, OP_REMOTE_SCRIPT, SecretsBroker, parse_ed25519_keyscan_line,
    remote_install_shell_script,
};
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt as _;
use tokio::runtime::Handle;
use tokio::sync::watch;

const SSH_SAFE_OPTS: &[&str] = &[
    "-T",
    "-a",
    "-x",
    "-o",
    "BatchMode=yes",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "ControlPersist=no",
    "-o",
    "PermitLocalCommand=no",
    "-o",
    "ConnectTimeout=15",
];

const BROKER_STATE_FILE: &str = "secrets-broker.json";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// User-submitted policy update from the GPUI Secrets & SSH Broker editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsBrokerPolicyUpdate {
    pub host_label: String,
    pub allowed_vaults: Vec<String>,
    pub ssh_keys: Vec<String>,
    pub git_signing_only: bool,
    pub approval_cache_seconds: u64,
    pub ssh_approval_max_minutes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrokerTunnelState {
    pub state: String,
    pub host: Option<String>,
    pub detail: Option<String>,
}

impl BrokerTunnelState {
    pub(crate) fn stopped() -> Self {
        Self {
            state: "stopped".into(),
            host: None,
            detail: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrokerUiStateFile {
    #[serde(default)]
    remote_host: String,
}

pub(crate) struct BrokerTunnelHandle {
    state_path: PathBuf,
    remote_host: Mutex<String>,
    tunnel: Mutex<Option<watch::Receiver<BrokerTunnelState>>>,
    tunnel_job_gen: Arc<AtomicU64>,
    tunnel_job: Arc<Mutex<Option<(u64, ProcessJobObject)>>>,
}

struct TunnelSpec {
    host: String,
    secrets_sock: String,
    agent_sock: String,
    upstream_agent: String,
}

impl BrokerTunnelHandle {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let state_path = data_dir.join(BROKER_STATE_FILE);
        let saved = load_remote_host_readonly(&state_path);
        Self {
            state_path,
            remote_host: Mutex::new(saved),
            tunnel: Mutex::new(None),
            tunnel_job_gen: Arc::new(AtomicU64::new(0)),
            tunnel_job: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn remote_host(&self) -> String {
        self.remote_host
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn set_remote_host(&self, host: &str) {
        let trimmed = host.trim().to_owned();
        *self.remote_host.lock().unwrap_or_else(|e| e.into_inner()) = trimmed.clone();
        if reject_symlink_path(&self.state_path).is_err() {
            return;
        }
        let payload = BrokerUiStateFile {
            remote_host: trimmed,
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
            let _ = write_owner_only_atomically(&self.state_path, &bytes);
        }
    }

    pub(crate) fn snapshot_state(&self) -> BrokerTunnelState {
        self.tunnel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .unwrap_or_else(BrokerTunnelState::stopped)
    }

    pub(crate) fn is_active(&self) -> bool {
        self.tunnel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn stop(&self) -> bool {
        self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst);
        let had = self
            .tunnel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some();
        if let Some((_, job)) = self
            .tunnel_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            job.terminate_all();
        }
        had
    }

    pub(crate) fn start(
        &self,
        handle: &Handle,
        host: String,
        secrets_sock: String,
        agent_sock: String,
        upstream_agent: String,
    ) {
        self.stop();
        let (tx, rx) = watch::channel(BrokerTunnelState {
            state: "connecting".into(),
            host: Some(host.clone()),
            detail: None,
        });
        *self.tunnel.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
        let my_gen = self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let tunnel_job = Arc::clone(&self.tunnel_job);
        let tunnel_job_gen = Arc::clone(&self.tunnel_job_gen);
        let spec = TunnelSpec {
            host,
            secrets_sock,
            agent_sock,
            upstream_agent,
        };
        handle.spawn(async move {
            run_tunnel_loop(tx, spec, my_gen, tunnel_job, tunnel_job_gen).await;
        });
    }
}

impl Drop for BrokerTunnelHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn load_remote_host_readonly(state_path: &Path) -> String {
    if reject_symlink_path(state_path).is_err() {
        return String::new();
    }
    read_bounded_regular_file_if_present(state_path, 4 * 1024, "secrets broker state")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_slice::<BrokerUiStateFile>(&raw).ok())
        .map(|st| st.remote_host.trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn local_bin_dir(home_dir: &Path) -> PathBuf {
    home_dir.join(".local").join("bin")
}

pub(crate) fn local_cli_installed(home_dir: &Path) -> bool {
    let bin = local_bin_dir(home_dir);
    #[cfg(windows)]
    {
        bin.join("op-remote.cmd").is_file() && bin.join("git-ssh-sign.cmd").is_file()
    }
    #[cfg(not(windows))]
    {
        bin.join("op-remote").is_file() && bin.join("git-ssh-sign").is_file()
    }
}

pub(crate) fn link_local_compat(home_dir: &Path, broker: &SecretsBroker) {
    #[cfg(unix)]
    {
        let dir = home_dir.join(".op-broker");
        if reject_symlink_path(&dir).is_err() || make_owner_only_dir(&dir).is_err() {
            return;
        }
        for (name, target) in [
            ("secrets.sock", broker.secrets_socket_path()),
            ("ssh-agent.sock", broker.agent_socket_path()),
        ] {
            let link = dir.join(name);
            let _ = fs::remove_file(&link);
            let _ = std::os::unix::fs::symlink(target, link);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (home_dir, broker);
    }
}

pub(crate) fn install_local_cli(home_dir: &Path, broker: &SecretsBroker) -> Result<String, String> {
    let bin = local_bin_dir(home_dir);
    reject_symlink_path(&bin).map_err(|e| format!("Refusing symlinked ~/.local/bin: {e}"))?;
    fs::create_dir_all(&bin).map_err(|e| format!("Could not create {}: {e}", bin.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for (name, body) in [
            ("op-remote", OP_REMOTE_SCRIPT),
            ("git-ssh-sign", GIT_SSH_SIGN_SCRIPT),
        ] {
            let path = bin.join(name);
            reject_symlink_path(&path).map_err(|e| format!("Refusing symlinked {name}: {e}"))?;
            write_owner_only_atomically(&path, body.as_bytes())
                .map_err(|e| format!("Could not write {name}: {e}"))?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Could not chmod {name}: {e}"))?;
        }
        link_local_compat(home_dir, broker);
        Ok(
            "Installed op-remote & git-ssh-sign into ~/.local/bin and linked ~/.op-broker sockets."
                .into(),
        )
    }
    #[cfg(windows)]
    {
        let base = broker.base_dir.to_string_lossy().into_owned();
        let py = bin.join("op-remote.py");
        let cmd = bin.join("op-remote.cmd");
        let sign = bin.join("git-ssh-sign.cmd");
        for path in [&py, &cmd, &sign] {
            reject_symlink_path(path)
                .map_err(|e| format!("Refusing unsafe CLI target {}: {e}", path.display()))?;
        }
        write_owner_only_atomically(&py, OP_REMOTE_SCRIPT.as_bytes())
            .map_err(|e| format!("Could not write op-remote.py: {e}"))?;
        write_owner_only_atomically(
            &cmd,
            format!(
                "@echo off\r\nset \"OP_BROKER_DIR={base}\"\r\n\
                 set \"OP_REMOTE_AGENT_SOCK={base}\\agent.sock\"\r\n\
                 python \"%~dp0op-remote.py\" %*\r\n"
            )
            .as_bytes(),
        )
        .map_err(|e| format!("Could not write op-remote.cmd: {e}"))?;
        write_owner_only_atomically(
            &sign,
            format!("@echo off\r\nset \"SSH_AUTH_SOCK={base}\\agent.sock\"\r\nssh-keygen %*\r\n")
                .as_bytes(),
        )
        .map_err(|e| format!("Could not write git-ssh-sign.cmd: {e}"))?;
        Ok(format!(
            "Installed op-remote.cmd & git-ssh-sign.cmd into {}.",
            bin.display()
        ))
    }
}

pub(crate) fn validate_ssh_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty()
        || host.starts_with('-')
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("Enter a valid SSH host alias from ~/.ssh/config.".into());
    }
    Ok(host.to_owned())
}

pub(crate) fn validate_known_host_alias(raw: &str) -> Result<String, String> {
    let alias = raw.trim();
    let ok = !alias.is_empty()
        && alias
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')));
    if !ok {
        return Err("Enter a valid host alias using letters, digits, '.', '_', or '-'.".into());
    }
    Ok(alias.to_owned())
}

pub(crate) fn validate_known_host_address(raw: &str) -> Result<String, String> {
    let addr = raw.trim();
    if addr.is_empty()
        || addr.starts_with('-')
        || addr.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("Enter a valid hostname or IP address to scan.".into());
    }
    Ok(addr.to_owned())
}

pub(crate) fn is_loopback_address(addr: &str) -> bool {
    matches!(
        addr.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

pub(crate) async fn run_remote_cli_install(
    host: String,
    upstream_agent: String,
) -> Result<String, String> {
    let script = remote_install_shell_script();
    let mut cmd = ssh_command(&upstream_agent);
    cmd.args(SSH_SAFE_OPTS)
        .arg(&host)
        .arg(script)
        .stdin(Stdio::null());
    let out = tokio::time::timeout(Duration::from_secs(45), cmd.output())
        .await
        .map_err(|_| format!("Remote install on {host} timed out after 45s."))?
        .map_err(|e| format!("Failed to run ssh: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let detail = if err.is_empty() {
            format!("ssh exit {:?}", out.status.code())
        } else {
            err
        };
        return Err(format!("Remote install on {host} failed: {detail}"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok(if stdout.is_empty() {
        format!("Installed op-remote & git-ssh-sign on {host}.")
    } else {
        stdout
    })
}

pub(crate) async fn run_ssh_keyscan_ed25519(
    alias: String,
    addr: String,
    port: Option<u16>,
) -> Result<(String, String), String> {
    let bin = if cfg!(windows) {
        "ssh-keyscan.exe"
    } else {
        "ssh-keyscan"
    };
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["-T", "10", "-t", "ed25519"]);
    if let Some(p) = port {
        cmd.args(["-p", &p.to_string()]);
    }
    cmd.arg(&addr).stdin(Stdio::null());
    configure_hidden_tokio(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| format!("Timed out scanning SSH host key from {addr}."))?
        .map_err(|e| format!("Failed to run ssh-keyscan: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_ed25519_keyscan_line(&alias, &stdout)
        .ok_or_else(|| format!("Could not fetch an ssh-ed25519 host key from {addr}."))
}

fn ssh_command(upstream_agent: &str) -> tokio::process::Command {
    let bin = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    let mut cmd = tokio::process::Command::new(bin);
    if !upstream_agent.is_empty() && Path::new(upstream_agent).exists() {
        cmd.env("SSH_AUTH_SOCK", upstream_agent);
    }
    configure_hidden_tokio(&mut cmd);
    cmd
}

fn configure_hidden_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

async fn run_tunnel_loop(
    tx: watch::Sender<BrokerTunnelState>,
    spec: TunnelSpec,
    my_gen: u64,
    tunnel_job: Arc<Mutex<Option<(u64, ProcessJobObject)>>>,
    tunnel_job_gen: Arc<AtomicU64>,
) {
    let TunnelSpec {
        host,
        secrets_sock,
        agent_sock,
        upstream_agent,
    } = spec;
    let mut backoff = 5u64;
    let mut remote_dir: Option<String> = None;
    while !tx.is_closed() {
        if remote_dir.is_none() {
            remote_dir = probe_remote_broker_dir(
                &tx,
                &host,
                &upstream_agent,
                my_gen,
                &tunnel_job,
                &tunnel_job_gen,
            )
            .await;
            if tx.is_closed() {
                break;
            }
            if remote_dir.is_none() {
                tx.send_replace(BrokerTunnelState {
                    state: "retrying".into(),
                    host: Some(host.clone()),
                    detail: Some(format!("Cannot reach {host}; retrying in {backoff}s")),
                });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                    _ = tx.closed() => break,
                }
                backoff = (backoff * 2).min(300);
                continue;
            }
        }
        let Some(ref dir) = remote_dir else {
            break;
        };
        let id = format!("{}-{}", chrono::Utc::now().timestamp(), std::process::id());
        let qdir = format!("'{}'", dir.replace('\'', "'\\''"));
        let rcmd = format!(
            "cd -- {qdir} && ln -sfn 'secrets-{id}.sock' secrets.sock \
             && ln -sfn 'agent-{id}.sock' ssh-agent.sock \
             && find . -maxdepth 1 -type s ! -name '*-{id}.sock' -delete \
             && {{ exec sleep infinity 2>/dev/null || while :; do sleep 3600; done; }}"
        );
        let mut cmd = ssh_command(&upstream_agent);
        cmd.args(SSH_SAFE_OPTS)
            .args([
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-R",
                &format!("{dir}/secrets-{id}.sock:{secrets_sock}"),
                "-R",
                &format!("{dir}/agent-{id}.sock:{agent_sock}"),
                &host,
                &rcmd,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let started = Instant::now();
        match cmd.spawn() {
            Ok(mut child) => {
                if !attach_tunnel_job(&tunnel_job, &tunnel_job_gen, my_gen, child.id())
                    || tx.is_closed()
                {
                    let _ = child.kill().await;
                    clear_tunnel_job(&tunnel_job, my_gen);
                    break;
                }
                let mut err_pipe = child.stderr.take();
                tx.send_replace(BrokerTunnelState {
                    state: "running".into(),
                    host: Some(host.clone()),
                    detail: None,
                });
                let waited = tokio::select! {
                    st = child.wait() => Some(st),
                    _ = tx.closed() => {
                        let _ = child.kill().await;
                        None
                    }
                };
                clear_tunnel_job(&tunnel_job, my_gen);
                let Some(res) = waited else {
                    break;
                };
                if tx.is_closed() {
                    break;
                }
                backoff = if started.elapsed() > Duration::from_secs(120) {
                    5
                } else {
                    (backoff * 2).min(300)
                };
                let mut err_buf = Vec::new();
                if let Some(mut pipe) = err_pipe.take() {
                    let _ = pipe.read_to_end(&mut err_buf).await;
                }
                let short = String::from_utf8_lossy(&err_buf)
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| l.trim().to_owned())
                    .unwrap_or_else(|| {
                        res.ok().map_or_else(
                            || "disconnected".into(),
                            |s| format!("exit {:?}", s.code()),
                        )
                    });
                tx.send_replace(BrokerTunnelState {
                    state: "retrying".into(),
                    host: Some(host.clone()),
                    detail: Some(format!("{short} · retry in {backoff}s")),
                });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                    _ = tx.closed() => break,
                }
            }
            Err(err) => {
                tx.send_replace(BrokerTunnelState {
                    state: "error".into(),
                    host: Some(host.clone()),
                    detail: Some(format!("Failed to launch ssh: {err}")),
                });
                break;
            }
        }
    }
    terminate_tunnel_job(&tunnel_job, my_gen);
}

async fn probe_remote_broker_dir(
    tx: &watch::Sender<BrokerTunnelState>,
    host: &str,
    upstream_agent: &str,
    my_gen: u64,
    tunnel_job: &Mutex<Option<(u64, ProcessJobObject)>>,
    tunnel_job_gen: &AtomicU64,
) -> Option<String> {
    let mut cmd = ssh_command(upstream_agent);
    cmd.args(SSH_SAFE_OPTS)
        .arg(host)
        .arg(
            r#"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    if !attach_tunnel_job(tunnel_job, tunnel_job_gen, my_gen, child.id()) || tx.is_closed() {
        let _ = child.kill().await;
        clear_tunnel_job(tunnel_job, my_gen);
        return None;
    }
    let mut out_pipe = child.stdout.take();
    let waited = tokio::select! {
        _ = tx.closed() => {
            let _ = child.kill().await;
            None
        }
        r = tokio::time::timeout(Duration::from_secs(25), child.wait()) => Some(r),
    };
    if matches!(waited, Some(Err(_))) {
        let _ = child.kill().await;
    }
    clear_tunnel_job(tunnel_job, my_gen);
    let Some(Ok(Ok(status))) = waited else {
        return None;
    };
    if !status.success() {
        return None;
    }
    let mut buf = Vec::new();
    if let Some(mut pipe) = out_pipe.take() {
        let _ = pipe.read_to_end(&mut buf).await;
    }
    let dir = String::from_utf8_lossy(&buf).trim().to_owned();
    (dir.starts_with('/') && !dir.contains(':') && !dir.chars().any(char::is_whitespace))
        .then_some(dir)
}

fn attach_tunnel_job(
    slot: &Mutex<Option<(u64, ProcessJobObject)>>,
    active_gen: &AtomicU64,
    my_gen: u64,
    pid: Option<u32>,
) -> bool {
    let job = pid.and_then(|p| ProcessJobObject::attach_pid(p).ok());
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    if active_gen.load(Ordering::SeqCst) != my_gen {
        if let Some(j) = job {
            j.terminate_all();
        }
        return false;
    }
    if let Some((prev_gen, prev)) = g.take() {
        if prev_gen <= my_gen {
            prev.terminate_all();
        } else {
            *g = Some((prev_gen, prev));
            if let Some(j) = job {
                j.terminate_all();
            }
            return false;
        }
    }
    *g = job.map(|j| (my_gen, j));
    true
}

fn clear_tunnel_job(slot: &Mutex<Option<(u64, ProcessJobObject)>>, my_gen: u64) {
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|(job_gen, _)| *job_gen == my_gen)
        && let Some((_, j)) = g.take()
    {
        j.disarm();
    }
}

fn terminate_tunnel_job(slot: &Mutex<Option<(u64, ProcessJobObject)>>, my_gen: u64) {
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|(job_gen, _)| *job_gen == my_gen)
        && let Some((_, j)) = g.take()
    {
        j.terminate_all();
    }
}
