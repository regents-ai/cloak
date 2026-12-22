//! Cross-platform Secrets & SSH Broker host operations for GPUI `DesktopService`.
//!
//! Owns local CLI script installation, Unix `~/.op-broker` compatibility symlinks, bounded remote
//! SSH CLI install, supervised reverse SSH `-R` tunnels via `ProcessJobObject`, and keyscan pinning.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cloak_core::ProcessJobObject;
#[cfg(unix)]
use cloak_core::secrets_broker::GIT_SSH_SIGN_SCRIPT;
use cloak_core::secrets_broker::{
    OP_REMOTE_SCRIPT, SecretsBroker, parse_ed25519_keyscan_line, remote_install_shell_script,
};
#[cfg(unix)]
use cloak_core::storage::make_owner_only_dir;
use cloak_core::storage::{
    read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt as _;
use tokio::runtime::Handle;
use tokio::sync::watch;

const BROKER_STATE_FILE: &str = "secrets-broker.json";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
        Self::new("stopped", None, None)
    }
    fn new(state: &str, host: Option<String>, detail: Option<String>) -> Self {
        Self {
            state: state.into(),
            host,
            detail,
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

struct TunnelCtx {
    tx: watch::Sender<BrokerTunnelState>,
    host: String,
    my_gen: u64,
    job: Arc<Mutex<Option<(u64, ProcessJobObject)>>>,
    job_gen: Arc<AtomicU64>,
}

fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl BrokerTunnelHandle {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let state_path = data_dir.join(BROKER_STATE_FILE);
        Self {
            remote_host: Mutex::new(load_remote_host_readonly(&state_path)),
            state_path,
            tunnel: Mutex::new(None),
            tunnel_job_gen: Arc::new(AtomicU64::new(0)),
            tunnel_job: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn remote_host(&self) -> String {
        lock_or_recover(&self.remote_host).clone()
    }

    pub(crate) fn set_remote_host(&self, host: &str) {
        let trimmed = host.trim().to_owned();
        *lock_or_recover(&self.remote_host) = trimmed.clone();
        if reject_symlink_path(&self.state_path).is_ok()
            && let Ok(bytes) = serde_json::to_vec_pretty(&BrokerUiStateFile {
                remote_host: trimmed,
            })
        {
            let _ = write_owner_only_atomically(&self.state_path, &bytes);
        }
    }

    pub(crate) fn snapshot_state(&self) -> BrokerTunnelState {
        lock_or_recover(&self.tunnel)
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .unwrap_or_else(BrokerTunnelState::stopped)
    }

    pub(crate) fn is_active(&self) -> bool {
        lock_or_recover(&self.tunnel).is_some()
    }

    pub(crate) fn stop(&self) -> bool {
        self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst);
        let had = lock_or_recover(&self.tunnel).take().is_some();
        if let Some((_, job)) = lock_or_recover(&self.tunnel_job).take() {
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
        let (tx, rx) = watch::channel(BrokerTunnelState::new(
            "connecting",
            Some(host.clone()),
            None,
        ));
        *lock_or_recover(&self.tunnel) = Some(rx);
        let ctx = TunnelCtx {
            tx,
            host,
            my_gen: self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst) + 1,
            job: Arc::clone(&self.tunnel_job),
            job_gen: Arc::clone(&self.tunnel_job_gen),
        };
        handle.spawn(run_tunnel_loop(
            ctx,
            secrets_sock,
            agent_sock,
            upstream_agent,
        ));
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

pub(crate) fn local_cli_installed(home_dir: &Path) -> bool {
    let bin = home_dir.join(".local/bin");
    let (a, b) = if cfg!(windows) {
        ("op-remote.cmd", "git-ssh-sign.cmd")
    } else {
        ("op-remote", "git-ssh-sign")
    };
    bin.join(a).is_file() && bin.join(b).is_file()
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
    let _ = (home_dir, broker);
}

pub(crate) fn install_local_cli(home_dir: &Path, broker: &SecretsBroker) -> Result<String, String> {
    let bin = home_dir.join(".local/bin");
    reject_symlink_path(&bin).map_err(|e| format!("Refusing symlinked ~/.local/bin: {e}"))?;
    fs::create_dir_all(&bin).map_err(|e| format!("Could not create {}: {e}", bin.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for (name, body) in [
            ("op-remote", OP_REMOTE_SCRIPT),
            ("git-ssh-sign", GIT_SSH_SIGN_SCRIPT),
        ] {
            let p = bin.join(name);
            reject_symlink_path(&p).map_err(|e| format!("Refusing symlinked {name}: {e}"))?;
            write_owner_only_atomically(&p, body.as_bytes())
                .map_err(|e| format!("Could not write {name}: {e}"))?;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755))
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
        let files = [
            ("op-remote.py", OP_REMOTE_SCRIPT.to_owned()),
            (
                "op-remote.cmd",
                format!(
                    "@echo off\r\nset \"OP_BROKER_DIR={base}\"\r\n\
                     set \"OP_REMOTE_AGENT_SOCK={base}\\agent.sock\"\r\npython \"%~dp0op-remote.py\" %*\r\n"
                ),
            ),
            (
                "git-ssh-sign.cmd",
                format!(
                    "@echo off\r\nset \"SSH_AUTH_SOCK={base}\\agent.sock\"\r\nssh-keygen %*\r\n"
                ),
            ),
        ];
        for (name, _) in &files {
            let p = bin.join(name);
            reject_symlink_path(&p)
                .map_err(|e| format!("Refusing unsafe CLI target {}: {e}", p.display()))?;
        }
        for (name, body) in &files {
            write_owner_only_atomically(&bin.join(name), body.as_bytes())
                .map_err(|e| format!("Could not write {name}: {e}"))?;
        }
        Ok(format!(
            "Installed op-remote.cmd & git-ssh-sign.cmd into {}.",
            bin.display()
        ))
    }
}

fn validate_non_flag_token(raw: &str, err: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() || t.starts_with('-') || t.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(err.into());
    }
    Ok(t.to_owned())
}

pub(crate) fn validate_ssh_host(raw: &str) -> Result<String, String> {
    validate_non_flag_token(raw, "Enter a valid SSH host alias from ~/.ssh/config.")
}

pub(crate) fn validate_known_host_alias(raw: &str) -> Result<String, String> {
    let a = raw.trim();
    let ok = !a.is_empty()
        && a.bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')));
    ok.then(|| a.to_owned())
        .ok_or_else(|| "Enter a valid host alias using letters, digits, '.', '_', or '-'.".into())
}

pub(crate) fn validate_known_host_address(raw: &str) -> Result<String, String> {
    validate_non_flag_token(raw, "Enter a valid hostname or IP address to scan.")
}

pub(crate) fn is_loopback_address(addr: &str) -> bool {
    matches!(
        addr.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

async fn run_cmd_timeout(
    cmd: &mut tokio::process::Command,
    secs: u64,
    timeout_msg: String,
    bin: &str,
) -> Result<Output, String> {
    tokio::time::timeout(Duration::from_secs(secs), cmd.output())
        .await
        .map_err(|_| timeout_msg)?
        .map_err(|e| format!("Failed to run {bin}: {e}"))
}

pub(crate) async fn run_remote_cli_install(
    host: String,
    upstream_agent: String,
) -> Result<String, String> {
    let mut cmd = ssh_command(&upstream_agent);
    cmd.arg(&host)
        .arg(remote_install_shell_script())
        .stdin(Stdio::null());
    let out = run_cmd_timeout(
        &mut cmd,
        45,
        format!("Remote install on {host} timed out after 45s."),
        "ssh",
    )
    .await?;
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
    let mut cmd = tokio::process::Command::new(if cfg!(windows) {
        "ssh-keyscan.exe"
    } else {
        "ssh-keyscan"
    });
    cmd.args(["-T", "10", "-t", "ed25519"]);
    if let Some(p) = port {
        cmd.args(["-p", &p.to_string()]);
    }
    cmd.arg(&addr).stdin(Stdio::null());
    configure_hidden_tokio(&mut cmd);
    let out = run_cmd_timeout(
        &mut cmd,
        15,
        format!("Timed out scanning SSH host key from {addr}."),
        "ssh-keyscan",
    )
    .await?;
    parse_ed25519_keyscan_line(&alias, &String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("Could not fetch an ssh-ed25519 host key from {addr}."))
}

fn ssh_command(upstream_agent: &str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(if cfg!(windows) { "ssh.exe" } else { "ssh" });
    if !upstream_agent.is_empty() && Path::new(upstream_agent).exists() {
        cmd.env("SSH_AUTH_SOCK", upstream_agent);
    }
    configure_hidden_tokio(&mut cmd);
    cmd.args(["-T", "-a", "-x"]);
    for opt in [
        "BatchMode=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ControlMaster=no",
        "ControlPath=none",
        "ControlPersist=no",
        "PermitLocalCommand=no",
        "ConnectTimeout=15",
    ] {
        cmd.args(["-o", opt]);
    }
    cmd
}

fn configure_hidden_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(not(windows))]
    let _ = cmd;
}

impl TunnelCtx {
    fn set(&self, state: &str, detail: Option<String>) {
        self.tx.send_replace(BrokerTunnelState::new(
            state,
            Some(self.host.clone()),
            detail,
        ));
    }

    async fn sleep(&self, secs: u64) -> bool {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(secs)) => false,
            _ = self.tx.closed() => true,
        }
    }

    fn attach(&self, pid: Option<u32>) -> bool {
        let job = pid.and_then(|p| ProcessJobObject::attach_pid(p).ok());
        let mut g = lock_or_recover(&self.job);
        if self.job_gen.load(Ordering::SeqCst) != self.my_gen {
            if let Some(j) = job {
                j.terminate_all();
            }
            return false;
        }
        if let Some((prev_gen, prev)) = g.take() {
            if prev_gen <= self.my_gen {
                prev.terminate_all();
            } else {
                *g = Some((prev_gen, prev));
                if let Some(j) = job {
                    j.terminate_all();
                }
                return false;
            }
        }
        *g = job.map(|j| (self.my_gen, j));
        true
    }

    fn finish(&self, terminate: bool) {
        let mut g = lock_or_recover(&self.job);
        if g.as_ref().is_some_and(|(jg, _)| *jg == self.my_gen)
            && let Some((_, j)) = g.take()
        {
            if terminate {
                j.terminate_all();
            } else {
                j.disarm();
            }
        }
    }

    async fn run_ssh(
        &self,
        mut cmd: tokio::process::Command,
        capture_stdout: bool,
        timeout: Option<Duration>,
        mark_running: bool,
    ) -> Result<Option<(Option<ExitStatus>, Vec<u8>)>, std::io::Error> {
        cmd.stdin(Stdio::null())
            .stdout(if capture_stdout {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(if capture_stdout {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .kill_on_drop(true);
        let mut child = cmd.spawn()?;
        if !self.attach(child.id()) || self.tx.is_closed() {
            let _ = child.kill().await;
            self.finish(false);
            return Ok(None);
        }
        let out_pipe = capture_stdout.then(|| child.stdout.take()).flatten();
        let err_pipe = (!capture_stdout).then(|| child.stderr.take()).flatten();
        if mark_running {
            self.set("running", None);
        }
        let waited = match timeout {
            Some(lim) => tokio::select! {
                _ = self.tx.closed() => { let _ = child.kill().await; None }
                r = tokio::time::timeout(lim, child.wait()) => match r {
                    Ok(st) => Some(st.ok()),
                    Err(_) => { let _ = child.kill().await; Some(None) }
                }
            },
            None => tokio::select! {
                _ = self.tx.closed() => { let _ = child.kill().await; None }
                st = child.wait() => Some(st.ok()),
            },
        };
        self.finish(false);
        let Some(status) = waited else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        if let Some(mut p) = out_pipe {
            let _ = p.read_to_end(&mut bytes).await;
        } else if let Some(mut p) = err_pipe {
            let _ = p.read_to_end(&mut bytes).await;
        }
        Ok(Some((status, bytes)))
    }
}

async fn run_tunnel_loop(
    ctx: TunnelCtx,
    secrets_sock: String,
    agent_sock: String,
    upstream_agent: String,
) {
    let mut backoff = 5u64;
    let mut remote_dir: Option<String> = None;
    while !ctx.tx.is_closed() {
        if remote_dir.is_none() {
            let mut probe = ssh_command(&upstream_agent);
            probe.arg(&ctx.host).arg(
                r#"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#,
            );
            remote_dir = ctx
                .run_ssh(probe, true, Some(Duration::from_secs(25)), false)
                .await
                .ok()
                .flatten()
                .and_then(|(st, b)| {
                    st.is_some_and(|s| s.success())
                        .then(|| String::from_utf8_lossy(&b).trim().to_owned())
                })
                .filter(|d| {
                    d.starts_with('/') && !d.contains(':') && !d.chars().any(char::is_whitespace)
                });
            if ctx.tx.is_closed() {
                break;
            }
            if remote_dir.is_none() {
                ctx.set(
                    "retrying",
                    Some(format!("Cannot reach {}; retrying in {backoff}s", ctx.host)),
                );
                if ctx.sleep(backoff).await {
                    break;
                }
                backoff = (backoff * 2).min(300);
                continue;
            }
        }
        let Some(ref dir) = remote_dir else { break };
        let id = format!("{}-{}", chrono::Utc::now().timestamp(), std::process::id());
        let qdir = format!("'{}'", dir.replace('\'', "'\\''"));
        let rcmd = format!(
            "cd -- {qdir} && ln -sfn 'secrets-{id}.sock' secrets.sock \
             && ln -sfn 'agent-{id}.sock' ssh-agent.sock \
             && find . -maxdepth 1 -type s ! -name '*-{id}.sock' -delete \
             && {{ exec sleep infinity 2>/dev/null || while :; do sleep 3600; done; }}"
        );
        let mut cmd = ssh_command(&upstream_agent);
        cmd.args([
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
            &ctx.host,
            &rcmd,
        ]);
        let started = Instant::now();
        match ctx.run_ssh(cmd, false, None, true).await {
            Ok(Some((st, bytes))) if !ctx.tx.is_closed() => {
                backoff = if started.elapsed() > Duration::from_secs(120) {
                    5
                } else {
                    (backoff * 2).min(300)
                };
                let short = String::from_utf8_lossy(&bytes)
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| l.trim().to_owned())
                    .unwrap_or_else(|| {
                        st.map_or_else(|| "disconnected".into(), |s| format!("exit {:?}", s.code()))
                    });
                ctx.set("retrying", Some(format!("{short} · retry in {backoff}s")));
                if ctx.sleep(backoff).await {
                    break;
                }
            }
            Ok(_) => break,
            Err(err) => {
                ctx.set("error", Some(format!("Failed to launch ssh: {err}")));
                break;
            }
        }
    }
    ctx.finish(true);
}
