//! Cloak Secrets & SSH Broker Tauri host controller for Windows & Linux.
//! Built on `nearai/op-broker` (MIT License): https://github.com/nearai/op-broker.
use std::{fs, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use cloak_core::{secrets_broker::{self, SecretsBroker, SecretsBrokerPolicy}, storage::write_owner_only_atomically};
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
    fn is_active(&self) -> bool { matches!(self.state.as_str(), "connecting" | "running" | "retrying") }
}

pub struct SecretsBrokerManager {
    pub broker: Arc<SecretsBroker>, home_dir: PathBuf, state_path: PathBuf, app_handle: Arc<OnceLock<AppHandle>>,
    remote_host: Mutex<String>, tunnel_state: Mutex<TunnelStateDto>, tunnel_stop: Mutex<Option<watch::Sender<bool>>>,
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
        Self { broker: Arc::new(SecretsBroker::new(home_dir, approver, None)), home_dir: home_dir.into(), state_path, app_handle, remote_host: Mutex::new(saved), tunnel_state: Mutex::new(TunnelStateDto::stopped()), tunnel_stop: Mutex::new(None) }
    }
    pub fn attach_app_handle(&self, app: AppHandle) { let _ = self.app_handle.set(app); }
    fn remote_host(&self) -> String { self.remote_host.lock().map(|g| g.clone()).unwrap_or_default() }
    fn set_remote_host(&self, host: &str) {
        let t = host.trim().to_string(); if let Ok(mut g) = self.remote_host.lock() { *g = t.clone(); }
        let _ = platform_io::write_json(&self.state_path, &json!({ "remoteHost": t }));
    }
    fn set_tunnel_state(&self, next: TunnelStateDto) { if let Ok(mut g) = self.tunnel_state.lock() { *g = next; } }
    pub fn on_profile_changed(&self, allows_cloud: bool) { if !allows_cloud && self.tunnel_state.lock().is_ok_and(|g| g.is_active()) { self.stop_tunnel(); } }
    pub fn shutdown(&self) { self.stop_tunnel(); self.broker.stop(); }
    pub fn stop_tunnel(&self) { if let Ok(mut g) = self.tunnel_stop.lock() && let Some(tx) = g.take() { let _ = tx.send(true); } self.set_tunnel_state(TunnelStateDto::stopped()); }
    fn local_bin_dir(&self) -> PathBuf { self.home_dir.join(".local").join("bin") }
    fn local_cli_installed(&self) -> bool { let b = self.local_bin_dir(); if cfg!(windows) { b.join("op-remote.cmd").is_file() && b.join("git-ssh-sign.cmd").is_file() } else { b.join("op-remote").is_file() && b.join("git-ssh-sign").is_file() } }
    fn auth_label(&self) -> &'static str {
        #[cfg(windows)] { "Windows Hello" }
        #[cfg(target_os = "linux")] { if find_in_path("pkcheck").is_some() { "Linux Polkit" } else { "Unavailable" } }
        #[cfg(not(any(windows, target_os = "linux")))] { "Owner Auth" }
    }
    pub fn snapshot(&self) -> Value {
        let rh = self.remote_host();
        let policy = if self.broker.policy_path().exists() { self.broker.load_policy() } else { SecretsBrokerPolicy::starter(if rh.is_empty() { "devbox" } else { &rh }) };
        let ts = self.tunnel_state.lock().map(|g| g.clone()).unwrap_or_else(|_| TunnelStateDto::stopped());
        json!({ "isRunning": self.broker.is_running(), "policy": policy, "knownHosts": self.broker.list_known_hosts(), "activeApprovals": self.broker.active_timed_approvals(), "recentAudit": self.broker.recent_audit_entries(16), "opCliPath": secrets_broker::resolve_op_path(&policy.op_path), "onePasswordAgentAvailable": Path::new(&self.broker.upstream_agent_path).exists(), "biometricsLabel": self.auth_label(), "localCliInstalled": self.local_cli_installed(), "remoteHost": rh, "tunnelState": ts, "secretsSocketPath": self.broker.secrets_socket_path().to_string_lossy(), "agentSocketPath": self.broker.agent_socket_path().to_string_lossy(), "baseDir": self.broker.base_dir.to_string_lossy(), "upstreamAgentPath": self.broker.upstream_agent_path, "agentInstructionsSnippet": AGENT_INSTRUCTIONS_SNIPPET })
    }
    fn link_local_compat(&self) {
        #[cfg(unix)] {
            let dir = self.home_dir.join(".op-broker"); let _ = cloak_core::storage::make_owner_only_dir(&dir);
            for (n, tgt) in [("secrets.sock", self.broker.secrets_socket_path()), ("ssh-agent.sock", self.broker.agent_socket_path())] { let l = dir.join(n); let _ = fs::remove_file(&l); let _ = std::os::unix::fs::symlink(tgt, l); }
        }
    }
    fn install_local_cli(&self) -> Result<String, AppError> {
        let bin = self.local_bin_dir(); fs::create_dir_all(&bin).map_err(|e| AppError::Storage(e.to_string()))?;
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            for (n, b) in [("op-remote", OP_REMOTE_SCRIPT), ("git-ssh-sign", GIT_SSH_SIGN_SCRIPT)] { let p = bin.join(n); write_owner_only_atomically(&p, b.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?; let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755)); }
            self.link_local_compat(); Ok("Installed op-remote & git-ssh-sign into ~/.local/bin and linked ~/.op-broker sockets for local agents.".into())
        }
        #[cfg(windows)] {
            let base = self.broker.base_dir.to_string_lossy().into_owned();
            write_owner_only_atomically(&bin.join("op-remote.py"), OP_REMOTE_SCRIPT.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
            write_owner_only_atomically(&bin.join("op-remote.cmd"), format!("@echo off\r\nset \"OP_BROKER_DIR={base}\"\r\nset \"OP_REMOTE_AGENT_SOCK={base}\\agent.sock\"\r\npython \"%~dp0op-remote.py\" %*\r\n").as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
            write_owner_only_atomically(&bin.join("git-ssh-sign.cmd"), format!("@echo off\r\nset \"SSH_AUTH_SOCK={base}\\agent.sock\"\r\nssh-keygen %*\r\n").as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
            Ok(format!("Installed op-remote.cmd & git-ssh-sign.cmd into {}.", bin.display()))
        }
    }
    fn start_tunnel(self: &Arc<Self>, rt: &CloakRuntime) -> Result<(), AppError> {
        if !rt.door_state.config().security_profile().allows_any_cloud() { return Err(AppError::SecurityProfileBlocked("Remote SSH tunnels are disabled in Local-only mode.".into())); }
        let host = self.remote_host(); if host.is_empty() || host.starts_with('-') { return Err(AppError::InvalidInput("Enter a valid SSH host alias from ~/.ssh/config first.".into())); }
        if !self.broker.is_running() { self.broker.start(&host).map_err(AppError::Runtime)?; self.link_local_compat(); }
        self.stop_tunnel(); let (tx, mut rx) = watch::channel(false); if let Ok(mut g) = self.tunnel_stop.lock() { *g = Some(tx); }
        self.set_tunnel_state(TunnelStateDto { state: "connecting".into(), host: Some(host.clone()), id: None, detail: None });
        let (mgr, s_sock, a_sock, up) = (Arc::clone(self), self.broker.secrets_socket_path().to_string_lossy().into_owned(), self.broker.agent_socket_path().to_string_lossy().into_owned(), self.broker.upstream_agent_path.clone());
        tauri::async_runtime::spawn(async move {
            let (mut backoff, mut rdir) = (5u64, None::<String>);
            while !*rx.borrow() {
                if rdir.is_none() {
                    let mut cmd = ssh_cmd(&up); cmd.args(SSH_SAFE_OPTS).arg(&host).arg(r#"mkdir -p "$HOME/.op-broker" && chmod 700 "$HOME/.op-broker" && printf "%s/.op-broker\n" "$HOME""#);
                    if let Ok(o) = cmd.output().await && o.status.success() { let d = String::from_utf8_lossy(&o.stdout).trim().to_string(); if d.starts_with('/') { rdir = Some(d); } }
                    if rdir.is_none() {
                        mgr.set_tunnel_state(TunnelStateDto { state: "retrying".into(), host: Some(host.clone()), id: None, detail: Some(format!("Cannot reach {host}; retrying in {backoff}s")) });
                        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}, _ = rx.changed() => break }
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
                        let mut err_pipe = child.stderr.take();
                        mgr.set_tunnel_state(TunnelStateDto { state: "running".into(), host: Some(host.clone()), id: Some(id), detail: None });
                        let waited = tokio::select! { st = child.wait() => Some(st), _ = rx.changed() => { let _ = child.kill().await; None } };
                        let Some(res) = waited else { break }; if *rx.borrow() { break; }
                        backoff = if started.elapsed() > Duration::from_secs(120) { 5 } else { (backoff * 2).min(300) };
                        let mut err_buf = Vec::new(); if let Some(mut p) = err_pipe.take() { let _ = tokio::io::AsyncReadExt::read_to_end(&mut p, &mut err_buf).await; }
                        let short = String::from_utf8_lossy(&err_buf).lines().rev().find(|l| !l.trim().is_empty()).map(str::trim).map(String::from).unwrap_or_else(|| res.ok().map_or_else(|| "disconnected".into(), |s| format!("exit {:?}", s.code())));
                        mgr.set_tunnel_state(TunnelStateDto { state: "retrying".into(), host: Some(host.clone()), id: None, detail: Some(format!("{short} · retry in {backoff}s")) });
                        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}, _ = rx.changed() => break }
                    }
                    Err(e) => { mgr.set_tunnel_state(TunnelStateDto { state: "error".into(), host: Some(host.clone()), id: None, detail: Some(format!("Failed to launch ssh: {e}")) }); break; }
                }
            }
            if *rx.borrow() { mgr.set_tunnel_state(TunnelStateDto::stopped()); }
        }); Ok(())
    }
}
fn ssh_cmd(up: &str) -> tokio::process::Command { let mut c = tokio::process::Command::new(if cfg!(windows) { "ssh.exe" } else { "ssh" }); if !up.is_empty() && Path::new(up).exists() { c.env("SSH_AUTH_SOCK", up); } platform_io::configure_hidden_tokio(&mut c); c }
#[cfg(target_os = "linux")] fn find_in_path(bin: &str) -> Option<PathBuf> { std::env::var("PATH").unwrap_or_default().split(':').map(|d| PathBuf::from(d).join(bin)).find(|p| p.is_file()) }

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
            if !runtime.door_state.config().security_profile().allows_any_cloud() { return Err(AppError::SecurityProfileBlocked("Remote host install is disabled in Local-only mode.".into())); }
            let host = sp("host"); if host.is_empty() || host.starts_with('-') { return Err(AppError::InvalidInput("Enter a valid SSH host alias from ~/.ssh/config.".into())); }
            mgr.set_remote_host(&host);
            let script = format!("set -eu\nmkdir -p \"$HOME/.local/bin\" \"$HOME/.op-broker\"\nchmod 700 \"$HOME/.op-broker\"\nprintf '%s' '{}' | base64 -d > \"$HOME/.local/bin/op-remote\"\nprintf '%s' '{}' | base64 -d > \"$HOME/.local/bin/git-ssh-sign\"\nchmod 755 \"$HOME/.local/bin/op-remote\" \"$HOME/.local/bin/git-ssh-sign\"\nif [ ! -e \"$HOME/.local/bin/op\" ] || [ -L \"$HOME/.local/bin/op\" ]; then ln -sfn op-remote \"$HOME/.local/bin/op\"; fi\necho \"Installed op-remote & git-ssh-sign in $HOME/.local/bin\"\n", B64.encode(OP_REMOTE_SCRIPT), B64.encode(GIT_SSH_SIGN_SCRIPT));
            let mut cmd = ssh_cmd(&mgr.broker.upstream_agent_path); cmd.args(SSH_SAFE_OPTS).arg(&host).arg(script);
            let out = cmd.output().await.map_err(|e| AppError::Runtime(format!("Failed to run ssh: {e}")))?;
            if !out.status.success() { let err = String::from_utf8_lossy(&out.stderr).trim().to_string(); return Err(AppError::Runtime(format!("Remote install on {host} failed: {}", if err.is_empty() { format!("ssh exit {:?}", out.status.code()) } else { err }))); }
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string(); msg = Some(if stdout.is_empty() { format!("Installed op-remote & git-ssh-sign on {host}.") } else { stdout });
        }
        "start_tunnel" => { let h = sp("host"); if !h.is_empty() { mgr.set_remote_host(&h); } mgr.start_tunnel(&runtime)?; }
        "stop_tunnel" => mgr.stop_tunnel(),
        "add_known_host" => {
            let (alias, addr, port, replace) = (sp("alias"), sp("address"), sp("port"), params.get("replace").and_then(Value::as_bool).unwrap_or(false));
            if !runtime.door_state.config().security_profile().allows_any_cloud() && addr != "127.0.0.1" && addr != "localhost" { return Err(AppError::SecurityProfileBlocked("Scanning remote SSH host keys is disabled in Local-only mode.".into())); }
            if alias.is_empty() || !alias.bytes().enumerate().all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-'))) || addr.is_empty() || addr.starts_with('-') { return Err(AppError::InvalidInput("Enter a valid host alias (letters/digits/._-) and address.".into())); }
            if !replace && mgr.broker.list_known_hosts().iter().any(|h| h.all_names.contains(&alias)) { return Err(AppError::InvalidInput(format!("'{alias}' is already pinned. Delete it first or enable Replace."))); }
            let mut cmd = tokio::process::Command::new(if cfg!(windows) { "ssh-keyscan.exe" } else { "ssh-keyscan" });
            cmd.args(["-t", "ed25519"]); if let Ok(p) = port.parse::<u16>() && p >= 1 { cmd.args(["-p", &p.to_string()]); } cmd.arg(&addr); platform_io::configure_hidden_tokio(&mut cmd);
            let out = cmd.output().await.map_err(|e| AppError::Runtime(format!("Failed to run ssh-keyscan: {e}")))?;
            let Some((line, fp)) = String::from_utf8_lossy(&out.stdout).lines().find_map(|r| { let p: Vec<&str> = r.split_whitespace().collect(); if p.len() < 3 || p[0].starts_with('#') { return None; } Some((format!("{alias} {} {}", p[1], p[2..].join(" ")), secrets_broker::fingerprint(&B64.decode(p[2]).ok()?))) }) else { return Err(AppError::Runtime(format!("Could not fetch an ssh-ed25519 host key from {addr}."))); };
            mgr.broker.add_known_host_line(&alias, &line, replace).map_err(|e| AppError::Storage(e.to_string()))?; msg = Some(format!("Pinned {alias} ({fp}). Verify this fingerprint against the host."));
        }
        "remove_known_host" => mgr.broker.remove_known_host(&sp("alias")).map_err(|e| AppError::Storage(e.to_string()))?,
        "open_policy" | "open_audit" => {
            let rh = mgr.remote_host(); let _ = mgr.broker.ensure_state_files(if rh.is_empty() { "devbox" } else { &rh });
            let path = if action == "open_policy" { mgr.broker.policy_path() } else { mgr.broker.audit_path() };
            app.opener().open_path(path.to_string_lossy().into_owned(), None::<&str>).map_err(|e| AppError::Runtime(e.to_string()))?;
        }
        _ => return Err(AppError::InvalidInput(format!("Unknown secrets_broker_action: {action}"))),
    }
    let mut snap = mgr.snapshot(); if let Some(m) = msg { snap["statusMessage"] = json!(m); } Ok(snap)
}

const AGENT_INSTRUCTIONS_SNIPPET: &str = "<!-- op-broker:begin -->\n## Credentials and SSH via Cloak Secrets Broker (op-broker)\n\nThis environment does not store 1Password sessions or private SSH keys on disk. Secrets and SSH operations are brokered through Cloak via `op-remote` (or `op` on remote hosts) and `~/.op-broker/ssh-agent.sock`, and require owner approval in Cloak.\n\n- Use `op-remote read --reason \"<short reason>\" \"op://Vault/Item/field\"` (or `op read` remotely).\n- Prefer `op-remote run --env-file .env --reason \"<short reason>\" -- <command>` or `op-remote inject`.\n- For multi-command SSH/SCP/rsync, request one timed approval upfront:\n  `op-remote ssh-request --reason \"<short reason>\" --minutes 15 [user@]<host>`\n  and revoke early when done: `op-remote ssh-done <id>`.\n- Check connectivity without prompting: `op-remote status`.\n- If a prompt is denied, times out, or the broker is unreachable, stop and inform the user.\n<!-- op-broker:end -->";
const GIT_SSH_SIGN_SCRIPT: &str = "#!/bin/sh\n# Wrapper for Git gpg.ssh.program using Cloak Secrets Broker (adapted from nearai/op-broker, MIT).\nset -eu\nBROKER_DIR=\"${OP_BROKER_DIR:-$HOME/.op-broker}\"\nexport SSH_AUTH_SOCK=\"${OP_REMOTE_AGENT_SOCK:-$BROKER_DIR/ssh-agent.sock}\"\nexec ssh-keygen \"$@\"\n";
const OP_REMOTE_SCRIPT: &str = r##"#!/usr/bin/env python3
"""op-remote: 1Password secrets & SSH broker client (adapted from nearai/op-broker, MIT License)."""
import getpass, json, os, re, socket, subprocess, sys
BDIR = os.path.expanduser(os.environ.get("OP_BROKER_DIR", "~/.op-broker"))
SOCK, ASOCK, PH = os.environ.get("OP_REMOTE_SOCK", os.path.join(BDIR, "secrets.sock")), os.environ.get("OP_REMOTE_AGENT_SOCK", os.path.join(BDIR, "ssh-agent.sock")), re.compile(r"\{\{\s*(op://[^}]+?)\s*\}\}")
def die(m, c=1): sys.stderr.write(f"op-remote: {m}\n"); sys.exit(c)
def who():
    h, c, cmd = os.path.expanduser("~"), os.getcwd(), ""
    if c == h or c.startswith(h + os.sep): c = "~" + c[len(h):]
    try: cmd = open(f"/proc/{os.getppid()}/cmdline", "rb").read().replace(b"\0", b" ").decode(errors="replace").strip()[:120]
    except OSError: pass
    i = {"pid": os.getpid(), "cwd": c, "cmd": cmd}
    if os.environ.get("OP_REMOTE_AGENT"): i["agent"] = os.environ["OP_REMOTE_AGENT"]
    return i
def req(p, timeout=180):
    s, buf = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM), b""; s.settimeout(timeout)
    try: s.connect(SOCK)
    except OSError: die("can't reach Cloak broker (broker stopped, tunnel down, or host asleep)")
    try:
        with s:
            s.sendall((json.dumps(p) + "\n").encode())
            while not buf.endswith(b"\n"):
                c = s.recv(65536)
                if not c: break
                buf += c
    except socket.timeout: die("timed out waiting for owner approval in Cloak")
    if not buf: die("broker closed connection without answering")
    return json.loads(buf)
def resolve(refs, why):
    bs, cur, ch, vals, caller = [], [], 0, {}, who()
    for r in refs:
        add = len(r) + (2 if cur else 0)
        if cur and (len(cur) >= 20 or ch + add > 300): bs.append(cur); cur, ch = [r], len(r)
        else: cur.append(r); ch += add
    if cur: bs.append(cur)
    for b in bs:
        r = req({"v": 1, "action": "read", "refs": b, "who": caller, "why": why})
        if not r.get("ok"): die(r.get("error", "request failed"))
        vals.update(r["values"])
    return vals
def parse(args, val, flg):
    opts, pos, rest, i = {}, [], None, 0
    while i < len(args):
        a = args[i]
        if a == "--": rest = args[i + 1:]; break
        k, eq, v = a.partition("=")
        if k in val:
            if not eq:
                if i + 1 >= len(args): die(f"{a} needs a value", 2)
                i += 1; v = args[i]
            opts.setdefault(k, []).append(v)
        elif a in flg: opts[a] = True
        elif a.startswith("-") and a != "-": die(f"unknown option {a}", 2)
        else: pos.append(a)
        i += 1
    return opts, pos, rest
def wpriv(path, data):
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600), "w") as f: f.write(data)
def why_of(o): return (o.get("--reason") or [None])[-1] or os.environ.get("OP_REMOTE_REASON")
def ssh_u(h):
    try:
        for l in subprocess.run(["ssh", "-G", "--", h], capture_output=True, text=True, timeout=5).stdout.splitlines():
            if l.startswith("user "): return l.split(None, 1)[1].strip()
    except OSError: pass
    return getpass.getuser()
def cmd_read(a):
    o, p, _ = parse(a, {"--reason", "-o", "--out-file"}, {"-n", "--no-newline"})
    if len(p) != 1: die("usage: op read [-n] [-o FILE] [--reason TEXT] op://Vault/Item/field", 2)
    v, out = resolve([p[0]], why_of(o))[p[0]], (o.get("-o") or o.get("--out-file") or [None])[-1]
    if out: wpriv(out, v)
    else: sys.stdout.write(v if ("-n" in o or "--no-newline" in o) else v + "\n")
def cmd_run(a):
    o, _, cmd = parse(a, {"--reason", "--env-file"}, {"--no-masking"})
    if not cmd: die("usage: op run [--env-file FILE]... [--reason TEXT] -- COMMAND [ARGS...]", 2)
    env = dict(os.environ)
    for fp in o.get("--env-file", []):
        for l in open(fp):
            s = l.strip()
            if not s or s.startswith("#") or "=" not in s: continue
            k, _, v = (s[7:] if s.startswith("export ") else s).partition("="); v = v.strip()
            if len(v) >= 2 and v[0] == v[-1] and v[0] in ("'", '"'): v = v[1:-1]
            env[k.strip()] = v
    refs = sorted({v for v in env.values() if v.startswith("op://")})
    if refs: vals = resolve(refs, why_of(o)); env = {k: vals.get(v, v) for k, v in env.items()}
    if os.name == "nt": sys.exit(subprocess.call(cmd, env=env))
    os.execvpe(cmd[0], cmd, env)
def cmd_inject(a):
    o, _, _ = parse(a, {"--reason", "-i", "--in-file", "-o", "--out-file"}, set())
    src = (o.get("-i") or o.get("--in-file") or [None])[-1]; tpl = open(src).read() if src else sys.stdin.read()
    refs = sorted(set(PH.findall(tpl))); vals = resolve(refs, why_of(o)) if refs else {}
    res, out = PH.sub(lambda m: vals[m.group(1)], tpl), (o.get("-o") or o.get("--out-file") or [None])[-1]
    if out: wpriv(out, res)
    else: sys.stdout.write(res)
def cmd_ssh_req(a):
    o, hs, _ = parse(a, {"--reason", "--minutes", "--user", "--key"}, set())
    w, m, du = why_of(o), (o.get("--minutes") or ["15"])[-1], (o.get("--user") or [None])[-1]
    if not hs or not w or not re.fullmatch("[0-9]{1,4}", m): die("usage: op ssh-request --reason TEXT [--minutes N] [--user USER] [--key KEY]... [USER@]HOST...", 2)
    p = {"v": 1, "action": "ssh-request", "hosts": [h if "@" in h else f"{du or ssh_u(h)}@{h}" for h in hs], "minutes": int(m), "who": who(), "why": w}
    if o.get("--key"): p["keys"] = o["--key"]
    r = req(p)
    if not r.get("ok"): die(r.get("error", "request failed"))
    print(f"Approved for {r['minutes']} min (key: {', '.join(r.get('keys', []))}): {', '.join(r['hosts'])}\nRevoke early: op ssh-done {r['id']}")
def cmd_ssh_done(a):
    if len(a) != 1 or a[0].startswith("-"): die("usage: op ssh-done ID", 2)
    r = req({"v": 1, "action": "ssh-done", "id": a[0]}, timeout=10)
    if not r.get("ok"): die(r.get("error", "request failed"))
    print(f"Ended SSH approval {a[0]}")
def cmd_status(_):
    r = req({"v": 1, "action": "ping"}, timeout=10)
    print(f"secrets: OK, Cloak broker reachable (host label: {r.get('host_label')})")
    if r.get("policy_error"): print(f"policy: WARNING ({r['policy_error']})")
    for a in r.get("approvals") or []: print(f"ssh approval {a['id']}: {', '.join(a['hosts'])}; up to {(a['seconds_left']+59)//60} min left; {a['why']}")
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try: s.connect(ASOCK); print(f"ssh agent: OK ({ASOCK})")
    except OSError as e: print(f"ssh agent: unreachable ({e})")
    finally: s.close()
CMDS = {"read": cmd_read, "run": cmd_run, "inject": cmd_inject, "ssh-request": cmd_ssh_req, "ssh-done": cmd_ssh_done, "status": cmd_status}
if len(sys.argv) < 2 or sys.argv[1] not in CMDS: die("supported commands: read, run, inject, ssh-request, ssh-done, status", 2)
CMDS[sys.argv[1]](sys.argv[2:])
"##;
