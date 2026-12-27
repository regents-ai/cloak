//! Cloak Secrets & SSH Broker Tauri host controller for Windows & Linux.
//! Built on `nearai/op-broker` (MIT License): https://github.com/nearai/op-broker.
use std::{fs, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex, OnceLock, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use cloak_core::{
    secrets_broker::{
        self, AGENT_INSTRUCTIONS_SNIPPET, GIT_SSH_SIGN_SCRIPT, OP_REMOTE_SCRIPT, SecretsBroker,
        SecretsBrokerPolicy,
    },
    storage::write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::watch;
use crate::{AppError, CloakRuntime, platform_io};

const SSH_SAFE_OPTS: &[&str] = &["-T", "-a", "-x", "-o", "BatchMode=yes", "-o", "ForwardAgent=no", "-o", "ForwardX11=no", "-o", "ControlMaster=no", "-o", "ControlPath=none", "-o", "ControlPersist=no", "-o", "PermitLocalCommand=no", "-o", "ConnectTimeout=15"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct TunnelStateDto { pub state: String, #[serde(skip_serializing_if = "Option::is_none")] pub host: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] pub id: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] pub detail: Option<String> }
impl TunnelStateDto {
    fn stopped() -> Self { Self { state: "stopped".into(), host: None, id: None, detail: None } }
}

pub struct SecretsBrokerManager {
    pub broker: Arc<SecretsBroker>, home_dir: PathBuf, state_path: PathBuf, app_handle: Arc<OnceLock<AppHandle>>,
    remote_host: Mutex<String>,
    // Only the current attempt has a receiver. Replacing or dropping it cancels the old task.
    tunnel: Mutex<Option<watch::Receiver<TunnelStateDto>>>,
    // Monotonic generation ID preventing exiting old tunnel tasks from clobbering a restarted tunnel's job.
    tunnel_job_gen: Arc<AtomicU64>,
    // Tracks the active ssh child PID so quit/stop/crash never orphans reverse tunnels on Windows or Linux.
    tunnel_job: Arc<Mutex<Option<(u64, cloak_core::ProcessJobObject)>>>,
}
impl SecretsBrokerManager {
    pub fn new(data_dir: &Path, home_dir: &Path) -> Self {
        let app_handle: Arc<OnceLock<AppHandle>> = Arc::new(OnceLock::new()); let app_auth = Arc::clone(&app_handle);
        let approver: secrets_broker::ApproverFn = Arc::new(move |reason, secs| {
            let Some(app) = app_auth.get().cloned() else { return (false, "app unavailable".into()); };
            match tauri::async_runtime::block_on(tokio::time::timeout(Duration::from_secs(secs.max(5) as u64), crate::funds::confirm_owner_for(&app, reason))) {
                Ok(Ok(true)) => (true, "approved".into()), Ok(Ok(false)) => (false, "denied".into()), Ok(Err(e)) => (false, e.to_string()), Err(_) => (false, "timeout".into()),
            }
        });
        let state_path = data_dir.join("secrets-broker.json");
        let saved = platform_io::read_json::<Value>(&state_path).and_then(|v| v.get("remoteHost").and_then(Value::as_str).map(String::from)).unwrap_or_default();
        Self { broker: Arc::new(SecretsBroker::new(home_dir, approver, None)), home_dir: home_dir.into(), state_path, app_handle, remote_host: Mutex::new(saved), tunnel: Mutex::new(None), tunnel_job_gen: Arc::new(AtomicU64::new(0)), tunnel_job: Arc::new(Mutex::new(None)) }
    }
    pub fn attach_app_handle(&self, app: AppHandle) { let _ = self.app_handle.set(app); }
    fn remote_host(&self) -> String { self.remote_host.lock().map(|g| g.clone()).unwrap_or_default() }
    fn set_remote_host(&self, host: &str) {
        let t = host.trim().to_string(); if let Ok(mut g) = self.remote_host.lock() { *g = t.clone(); }
        let _ = platform_io::write_json(&self.state_path, &json!({ "remoteHost": t }));
    }
    pub fn on_profile_changed(&self, allows_cloud: bool) { if !allows_cloud { self.stop_tunnel(); self.broker.revoke_all_approvals(); } }
    pub fn shutdown(&self) { self.stop_tunnel(); self.broker.stop(); }
    pub fn stop_tunnel(&self) {
        self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut tunnel) = self.tunnel.lock() { *tunnel = None; }
        if let Ok(mut job) = self.tunnel_job.lock() && let Some((_, j)) = job.take() { j.terminate_all(); }
    }
    fn local_bin_dir(&self) -> PathBuf { self.home_dir.join(".local").join("bin") }
    fn local_cli_installed(&self) -> bool { let b = self.local_bin_dir(); if cfg!(windows) { b.join("op-remote.cmd").is_file() && b.join("git-ssh-sign.cmd").is_file() } else { b.join("op-remote").is_file() && b.join("git-ssh-sign").is_file() } }
    fn auth_label(&self) -> &'static str {
        #[cfg(windows)] { "Windows Hello" }
        #[cfg(target_os = "linux")] {
            if find_in_path("pkcheck").is_none() { "Unavailable" }
            else if Path::new("/usr/share/polkit-1/actions/sh.regents.cloak.policy").is_file() { "Linux Polkit" }
            else { "Polkit policy missing" }
        }
        #[cfg(not(any(windows, target_os = "linux")))] { "Owner Auth" }
    }
    pub fn snapshot(&self) -> Value {
        let rh = self.remote_host();
        let policy = if self.broker.policy_path().exists() { self.broker.load_policy() } else { SecretsBrokerPolicy::starter(if rh.is_empty() { "devbox" } else { &rh }) };
        let ts = self.tunnel.lock().ok().and_then(|t| t.as_ref().map(|rx| rx.borrow().clone())).unwrap_or_else(TunnelStateDto::stopped);
        json!({ "isRunning": self.broker.is_running(), "policy": policy, "knownHosts": self.broker.list_known_hosts(), "activeApprovals": self.broker.active_timed_approvals(), "recentAudit": self.broker.recent_audit_entries(16), "opCliPath": secrets_broker::resolve_op_path(&policy.op_path), "onePasswordAgentAvailable": Path::new(&self.broker.upstream_agent_path).exists(), "biometricsLabel": self.auth_label(), "localCliInstalled": self.local_cli_installed(), "remoteHost": rh, "tunnelState": ts, "secretsSocketPath": self.broker.secrets_socket_path().to_string_lossy(), "agentSocketPath": self.broker.agent_socket_path().to_string_lossy(), "baseDir": self.broker.base_dir.to_string_lossy(), "upstreamAgentPath": self.broker.upstream_agent_path, "agentInstructionsSnippet": AGENT_INSTRUCTIONS_SNIPPET })
    }
    fn link_local_compat(&self) {
        #[cfg(unix)] {
            let dir = self.home_dir.join(".op-broker"); let _ = cloak_core::storage::make_owner_only_dir(&dir);
            for (n, tgt) in [
                ("secrets.sock", self.broker.secrets_socket_path()),
                ("ssh-agent.sock", self.broker.agent_socket_path()),
            ] {
                let l = dir.join(n);
                let _ = fs::remove_file(&l);
                let _ = std::os::unix::fs::symlink(tgt, l);
            }
        }
    }
    fn install_local_cli(&self) -> Result<String, AppError> {
        let bin = self.local_bin_dir();
        fs::create_dir_all(&bin).map_err(|e| AppError::Storage(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for (n, b) in [
                ("op-remote", OP_REMOTE_SCRIPT),
                ("git-ssh-sign", GIT_SSH_SIGN_SCRIPT),
            ] {
                let p = bin.join(n);
                write_owner_only_atomically(&p, b.as_bytes())
                    .map_err(|e| AppError::Storage(e.to_string()))?;
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
            }
            self.link_local_compat();
            Ok("Installed op-remote & git-ssh-sign into ~/.local/bin and linked ~/.op-broker sockets for local agents.".into())
        }
        #[cfg(windows)]
        {
            let base = self.broker.base_dir.to_string_lossy().into_owned();
            write_owner_only_atomically(&bin.join("op-remote.py"), OP_REMOTE_SCRIPT.as_bytes())
                .map_err(|e| AppError::Storage(e.to_string()))?;
            write_owner_only_atomically(
                &bin.join("op-remote.cmd"),
                format!(
                    "@echo off\r\n\
                     set \"OP_BROKER_DIR={base}\"\r\n\
                     set \"OP_REMOTE_AGENT_SOCK={base}\\agent.sock\"\r\n\
                     python \"%~dp0op-remote.py\" %*\r\n"
                )
                .as_bytes(),
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;
            write_owner_only_atomically(
                &bin.join("git-ssh-sign.cmd"),
                format!(
                    "@echo off\r\nset \"SSH_AUTH_SOCK={base}\\agent.sock\"\r\nssh-keygen %*\r\n"
                )
                .as_bytes(),
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;
            Ok(format!(
                "Installed op-remote.cmd & git-ssh-sign.cmd into {}.",
                bin.display()
            ))
        }
    }
    fn start_tunnel(&self, rt: &CloakRuntime) -> Result<(), AppError> {
        require_remote_allowed(&rt.door_state.config(), "Remote SSH tunnels")?;
        let host = self.remote_host();
        if host.is_empty() || host.starts_with('-') || host.chars().any(char::is_whitespace) {
            return Err(AppError::InvalidInput("Enter a valid SSH host alias from ~/.ssh/config first.".into()));
        }
        if !self.broker.is_running() { self.broker.start(&host).map_err(AppError::Runtime)?; self.link_local_compat(); }
        self.stop_tunnel();
        let (tx, rx) = watch::channel(TunnelStateDto { state: "connecting".into(), host: Some(host.clone()), id: None, detail: None });
        *self.tunnel.lock().map_err(|_| AppError::Runtime("Tunnel status unavailable.".into()))? = Some(rx);
        let (s_sock, a_sock, up) = (self.broker.secrets_socket_path().to_string_lossy().into_owned(), self.broker.agent_socket_path().to_string_lossy().into_owned(), self.broker.upstream_agent_path.clone());
        let my_gen = self.tunnel_job_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let (tunnel_job, tunnel_job_gen) = (Arc::clone(&self.tunnel_job), Arc::clone(&self.tunnel_job_gen));
        tauri::async_runtime::spawn(async move {
            let (mut backoff, mut rdir) = (5u64, None::<String>);
            while !tx.is_closed() {
                if rdir.is_none() {
                    let mut cmd = ssh_cmd(&up); cmd.args(SSH_SAFE_OPTS).arg(&host).arg(r#"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#);
                    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
                    let output = match cmd.spawn() {
                        Ok(mut child) => {
                            if !attach_tunnel_job(&tunnel_job, &tunnel_job_gen, my_gen, child.id()) || tx.is_closed() {
                                let _ = child.kill().await;
                                clear_tunnel_job(&tunnel_job, my_gen);
                                break;
                            }
                            let mut out_pipe = child.stdout.take();
                            let waited = tokio::select! {
                                _ = tx.closed() => { let _ = child.kill().await; None }
                                r = tokio::time::timeout(Duration::from_secs(25), child.wait()) => Some(r),
                            };
                            if matches!(waited, Some(Err(_))) { let _ = child.kill().await; }
                            clear_tunnel_job(&tunnel_job, my_gen);
                            match waited {
                                Some(Ok(Ok(st))) if st.success() => {
                                    let mut buf = Vec::new();
                                    if let Some(mut p) = out_pipe.take() {
                                        let _ = tokio::io::AsyncReadExt::read_to_end(&mut p, &mut buf).await;
                                    }
                                    Some(buf)
                                }
                                Some(_) => None,
                                None => break,
                            }
                        }
                        Err(_) => None,
                    };
                    if tx.is_closed() { break; }
                    if let Some(stdout) = output {
                        let d = String::from_utf8_lossy(&stdout).trim().to_string();
                        if d.starts_with('/') && !d.contains(':') && !d.chars().any(char::is_whitespace) {
                            rdir = Some(d);
                        }
                    }
                    if rdir.is_none() {
                        tx.send_replace(TunnelStateDto { state: "retrying".into(), host: Some(host.clone()), id: None, detail: Some(format!("Cannot reach {host}; retrying in {backoff}s")) });
                        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}, _ = tx.closed() => break }
                        backoff = (backoff * 2).min(300); continue;
                    }
                }
                let Some(ref dir) = rdir else { break };
                let id = format!("{}-{}", chrono::Utc::now().timestamp(), std::process::id());
                let qdir = format!("'{}'", dir.replace('\'', "'\\''"));
                let rcmd = format!("cd -- {qdir} && ln -sfn 'secrets-{id}.sock' secrets.sock && ln -sfn 'agent-{id}.sock' ssh-agent.sock && find . -maxdepth 1 -type s ! -name '*-{id}.sock' -delete && {{ exec sleep infinity 2>/dev/null || while :; do sleep 3600; done; }}");
                let mut cmd = ssh_cmd(&up);
                cmd.args(SSH_SAFE_OPTS).args(["-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "-R", &format!("{dir}/secrets-{id}.sock:{s_sock}"), "-R", &format!("{dir}/agent-{id}.sock:{a_sock}"), &host, &rcmd]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
                let started = Instant::now();
                match cmd.spawn() {
                    Ok(mut child) => {
                        if !attach_tunnel_job(&tunnel_job, &tunnel_job_gen, my_gen, child.id()) || tx.is_closed() {
                            let _ = child.kill().await;
                            clear_tunnel_job(&tunnel_job, my_gen);
                            break;
                        }
                        let mut err_pipe = child.stderr.take();
                        tx.send_replace(TunnelStateDto { state: "running".into(), host: Some(host.clone()), id: Some(id), detail: None });
                        let waited = tokio::select! { st = child.wait() => Some(st), _ = tx.closed() => { let _ = child.kill().await; None } };
                        clear_tunnel_job(&tunnel_job, my_gen);
                        let Some(res) = waited else { break }; if tx.is_closed() { break; }
                        backoff = if started.elapsed() > Duration::from_secs(120) { 5 } else { (backoff * 2).min(300) };
                        let mut err_buf = Vec::new(); if let Some(mut p) = err_pipe.take() { let _ = tokio::io::AsyncReadExt::read_to_end(&mut p, &mut err_buf).await; }
                        let short = String::from_utf8_lossy(&err_buf).lines().rev().find(|l| !l.trim().is_empty()).map(str::trim).map(String::from).unwrap_or_else(|| res.ok().map_or_else(|| "disconnected".into(), |s| format!("exit {:?}", s.code())));
                        tx.send_replace(TunnelStateDto { state: "retrying".into(), host: Some(host.clone()), id: None, detail: Some(format!("{short} · retry in {backoff}s")) });
                        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}, _ = tx.closed() => break }
                    }
                    Err(e) => { tx.send_replace(TunnelStateDto { state: "error".into(), host: Some(host.clone()), id: None, detail: Some(format!("Failed to launch ssh: {e}")) }); break; }
                }
            }
            terminate_tunnel_job(&tunnel_job, my_gen);
        }); Ok(())
    }
}
fn attach_tunnel_job(
    slot: &Mutex<Option<(u64, cloak_core::ProcessJobObject)>>,
    active_gen: &AtomicU64,
    my_gen: u64,
    pid: Option<u32>,
) -> bool {
    let job = pid.and_then(|p| cloak_core::ProcessJobObject::attach_pid(p).ok());
    if let Ok(mut g) = slot.lock() {
        if active_gen.load(Ordering::SeqCst) != my_gen {
            if let Some(j) = job { j.terminate_all(); }
            return false;
        }
        if let Some((prev_gen, prev)) = g.take() {
            if prev_gen <= my_gen {
                prev.terminate_all();
            } else {
                *g = Some((prev_gen, prev));
                if let Some(j) = job { j.terminate_all(); }
                return false;
            }
        }
        *g = job.map(|j| (my_gen, j));
        true
    } else {
        if let Some(j) = job { j.terminate_all(); }
        false
    }
}
fn clear_tunnel_job(slot: &Mutex<Option<(u64, cloak_core::ProcessJobObject)>>, my_gen: u64) {
    if let Ok(mut g) = slot.lock() && g.as_ref().is_some_and(|(job_gen, _)| *job_gen == my_gen) && let Some((_, j)) = g.take() {
        j.disarm();
    }
}
fn terminate_tunnel_job(slot: &Mutex<Option<(u64, cloak_core::ProcessJobObject)>>, my_gen: u64) {
    if let Ok(mut g) = slot.lock() && g.as_ref().is_some_and(|(job_gen, _)| *job_gen == my_gen) && let Some((_, j)) = g.take() {
        j.terminate_all();
    }
}

fn require_remote_allowed(cfg: &cloak_core::CloakConfig, action: &str) -> Result<(), AppError> {
    if cfg.offline_session_enforced {
        return Err(AppError::SecurityProfileBlocked(format!("{action} is disabled while Offline Session is enabled.")));
    }
    if !cfg.effective_security_profile().allows_cloud_integrations() {
        return Err(AppError::SecurityProfileBlocked(format!("{action} requires Cloud allowed in Settings → General.")));
    }
    Ok(())
}

fn ssh_cmd(up: &str) -> tokio::process::Command { let mut c = tokio::process::Command::new(if cfg!(windows) { "ssh.exe" } else { "ssh" }); if !up.is_empty() && Path::new(up).exists() { c.env("SSH_AUTH_SOCK", up); } platform_io::configure_hidden_tokio(&mut c); c }
#[cfg(target_os = "linux")] fn find_in_path(bin: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let is_exec = |p: &PathBuf| fs::metadata(p).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0);
    ["/usr/bin", "/bin", "/usr/local/bin"].into_iter().map(|d| PathBuf::from(d).join(bin)).find(is_exec)
        .or_else(|| std::env::var_os("PATH").into_iter().flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>()).map(|d| d.join(bin)).find(is_exec))
}

#[tauri::command]
pub async fn secrets_broker_action(action: String, params: Value, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, mgr: State<'_, Arc<SecretsBrokerManager>>) -> Result<Value, AppError> {
    let sp = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string(); let mut msg = None;
    match action.as_str() {
        "status" => {}
        "start_broker" => { let rh = mgr.remote_host(); mgr.broker.start(if rh.is_empty() { "devbox" } else { &rh }).map_err(AppError::Runtime)?; mgr.link_local_compat(); msg = Some("Broker listening on secrets.sock & agent.sock.".into()); }
        "stop_broker" => { mgr.shutdown(); msg = Some("Broker stopped and all in-memory approvals cleared.".into()); }
        "save_policy" => { let p: SecretsBrokerPolicy = serde_json::from_value(params.get("policy").cloned().unwrap_or(Value::Null)).map_err(|e| AppError::InvalidInput(format!("Invalid policy: {e}")))?; mgr.broker.save_policy(&p).map_err(|e| AppError::Storage(e.to_string()))?; }
        "set_remote_host" => mgr.set_remote_host(&sp("host")),
        "revoke_all_approvals" => { mgr.broker.revoke_all_approvals(); msg = Some("Revoked all active approvals.".into()); }
        "revoke_approval" => { let _ = mgr.broker.revoke_approval(&sp("id")); }
        "install_local_cli" => msg = Some(mgr.install_local_cli()?),
        "install_remote_cli" => {
            require_remote_allowed(&runtime.door_state.config(), "Remote host install")?;
            let host = sp("host");
            if host.is_empty() || host.starts_with('-') || host.chars().any(char::is_whitespace) {
                return Err(AppError::InvalidInput("Enter a valid SSH host alias from ~/.ssh/config.".into()));
            }
            mgr.set_remote_host(&host);
            let script = format!(
                "set -eu\n\
                 mkdir -p \"$HOME/.local/bin\" \"$HOME/.op-broker\"\n\
                 chmod 700 \"$HOME/.op-broker\"\n\
                 printf '%s' '{}' | base64 -d > \"$HOME/.local/bin/op-remote\"\n\
                 printf '%s' '{}' | base64 -d > \"$HOME/.local/bin/git-ssh-sign\"\n\
                 chmod 755 \"$HOME/.local/bin/op-remote\" \"$HOME/.local/bin/git-ssh-sign\"\n\
                 if [ ! -e \"$HOME/.local/bin/op\" ] || [ -L \"$HOME/.local/bin/op\" ]; then \
                 ln -sfn op-remote \"$HOME/.local/bin/op\"; fi\n\
                 echo \"Installed op-remote & git-ssh-sign in $HOME/.local/bin\"\n",
                B64.encode(OP_REMOTE_SCRIPT),
                B64.encode(GIT_SSH_SIGN_SCRIPT)
            );
            let mut cmd = ssh_cmd(&mgr.broker.upstream_agent_path); cmd.args(SSH_SAFE_OPTS).arg(&host).arg(script);
            let out = tokio::time::timeout(Duration::from_secs(45), cmd.output()).await
                .map_err(|_| AppError::Runtime(format!("Remote install on {host} timed out after 45s.")))?
                .map_err(|e| AppError::Runtime(format!("Failed to run ssh: {e}")))?;
            if !out.status.success() { let err = String::from_utf8_lossy(&out.stderr).trim().to_string(); return Err(AppError::Runtime(format!("Remote install on {host} failed: {}", if err.is_empty() { format!("ssh exit {:?}", out.status.code()) } else { err }))); }
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string(); msg = Some(if stdout.is_empty() { format!("Installed op-remote & git-ssh-sign on {host}.") } else { stdout });
        }
        "start_tunnel" => { let h = sp("host"); if !h.is_empty() { mgr.set_remote_host(&h); } mgr.start_tunnel(&runtime)?; }
        "stop_tunnel" => mgr.stop_tunnel(),
        "add_known_host" => {
            let (alias, addr, port, replace) = (sp("alias"), sp("address"), sp("port"), params.get("replace").and_then(Value::as_bool).unwrap_or(false));
            if addr != "127.0.0.1" && addr != "localhost" {
                require_remote_allowed(&runtime.door_state.config(), "Scanning remote SSH host keys")?;
            }
            if alias.is_empty()
                || !alias.bytes().enumerate().all(|(i, b)| {
                    b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-'))
                })
                || addr.is_empty()
                || addr.starts_with('-')
                || addr.chars().any(char::is_whitespace)
            {
                return Err(AppError::InvalidInput("Enter a valid host alias (letters/digits/._-) and address.".into()));
            }
            let parsed_port = if port.is_empty() {
                None
            } else {
                let p = port.parse::<u16>().ok().filter(|&p| p >= 1)
                    .ok_or_else(|| AppError::InvalidInput("Enter a valid TCP port between 1 and 65535.".into()))?;
                Some(p)
            };
            if !replace && mgr.broker.list_known_hosts().iter().any(|h| h.all_names.contains(&alias)) { return Err(AppError::InvalidInput(format!("'{alias}' is already pinned. Delete it first or enable Replace."))); }
            let mut cmd = tokio::process::Command::new(if cfg!(windows) { "ssh-keyscan.exe" } else { "ssh-keyscan" });
            cmd.args(["-T", "10", "-t", "ed25519"]);
            if let Some(p) = parsed_port { cmd.args(["-p", &p.to_string()]); }
            cmd.arg(&addr); platform_io::configure_hidden_tokio(&mut cmd);
            let out = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await
                .map_err(|_| AppError::Runtime(format!("Timed out scanning SSH host key from {addr}.")))?
                .map_err(|e| AppError::Runtime(format!("Failed to run ssh-keyscan: {e}")))?;
            let Some((line, fp)) = String::from_utf8_lossy(&out.stdout).lines().find_map(|r| {
                let p: Vec<&str> = r.split_whitespace().collect();
                if p.len() < 3 || p[0].starts_with('#') {
                    return None;
                }
                Some((
                    format!("{alias} {} {}", p[1], p[2..].join(" ")),
                    secrets_broker::fingerprint(&B64.decode(p[2]).ok()?),
                ))
            }) else {
                return Err(AppError::Runtime(format!(
                    "Could not fetch an ssh-ed25519 host key from {addr}."
                )));
            };
            mgr.broker.add_known_host_line(&alias, &line, replace).map_err(|e| AppError::Storage(e.to_string()))?; msg = Some(format!("Pinned {alias} ({fp}). Verify this fingerprint against the host."));
        }
        "remove_known_host" => mgr.broker.remove_known_host(&sp("alias")).map_err(|e| AppError::Storage(e.to_string()))?,
        "open_policy" | "open_audit" => {
            let rh = mgr.remote_host();
            mgr.broker.ensure_state_files(if rh.is_empty() { "devbox" } else { &rh }).map_err(|e| AppError::Storage(e.to_string()))?;
            let path = if action == "open_policy" { mgr.broker.policy_path() } else { mgr.broker.audit_path() };
            app.opener().open_path(path.to_string_lossy().into_owned(), None::<&str>).map_err(|e| AppError::Runtime(e.to_string()))?;
        }
        _ => return Err(AppError::InvalidInput(format!("Unknown secrets_broker_action: {action}"))),
    }
    let mgr_snap = Arc::clone(&mgr);
    let mut snap = tokio::task::spawn_blocking(move || mgr_snap.snapshot())
        .await
        .map_err(|e| AppError::Runtime(format!("secrets broker snapshot join error: {e}")))?;
    if let Some(m) = msg { snap["statusMessage"] = json!(m); }
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_job_generation_prevents_old_task_from_disarming_or_killing_restarted_tunnel() {
        let slot: Mutex<Option<(u64, cloak_core::ProcessJobObject)>> = Mutex::new(None);
        let active_gen = AtomicU64::new(2);
        let job2 = cloak_core::ProcessJobObject::new_kill_on_close().unwrap();
        *slot.lock().unwrap() = Some((2, job2));

        // Stale gen 1 cannot clear, terminate, or overwrite gen 2's job object.
        clear_tunnel_job(&slot, 1);
        assert_eq!(slot.lock().unwrap().as_ref().map(|(g, _)| *g), Some(2));
        terminate_tunnel_job(&slot, 1);
        assert_eq!(slot.lock().unwrap().as_ref().map(|(g, _)| *g), Some(2));
        assert!(!attach_tunnel_job(&slot, &active_gen, 1, None));
        assert_eq!(slot.lock().unwrap().as_ref().map(|(g, _)| *g), Some(2));

        // Matching gen 2 clears cleanly.
        clear_tunnel_job(&slot, 2);
        assert!(slot.lock().unwrap().is_none());
    }
}
