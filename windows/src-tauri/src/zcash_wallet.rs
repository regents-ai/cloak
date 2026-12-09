//! Isolated Tauri v2 host broker for `cloak-zcash-wallet`: SHA-256 pin verification, OS process confinement
//! (`PR_SET_PDEATHSIG` + `env_clear()` on Linux, `ProcessJobObject` + `CREATE_NO_WINDOW` on Windows),
//! explicit `(host, port)` loopback tunnel (`:443`, `:9067`, custom TLS port), Tor-default transport parity,
//! honest Linux SecretBacking, immutable `reviewId` map, and Polkit / Windows Hello owner re-auth.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, atomic::{AtomicI64, AtomicU32, Ordering}};
use std::time::{Duration, Instant};
use cloak_core::{ProcessJobObject, SecretStore, constant_time_eq, sha256_file_hex, write_owner_only_atomically};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, State};
use zeroize::Zeroizing;
use crate::clipboard_guard::{AutoClearClipboard, ClipboardGuardState, SystemClipboardBacking};
use crate::shielded_wallet::{ShieldedWalletTunnel, TransportModeDto, TunnelEndpoint, TunnelUpstream, WalletNetworkPolicy, force_kill_pid, is_valid_domain_host, resolve_zcash_network_policy};
use crate::zcash_vault::{StrictSecretStoreProtector, ZcashNetwork, ZcashRecoveryMetadata, ZcashSecretBackingDto, ZcashSeedRecord, ZcashVaultError, ZcashWalletVault};
use crate::{AppError, CloakRuntime};
const ZCASH_SCHEMA_VERSION: u32 = 1;
const CLIPBOARD_CLEAR_DELAY: Duration = Duration::from_secs(30);
const REVIEW_TTL: Duration = Duration::from_secs(300);
const MAX_PENDING_REVIEWS: usize = 16;
pub fn parse_zatoshi_str(raw: &str) -> Option<u64> {
    let s = raw.trim(); if s.is_empty() || s.starts_with('-') || s.starts_with('+') { return None; }
    let (w, f) = s.split_once('.').unwrap_or((s, ""));
    if (w.is_empty() && f.is_empty()) || f.len() > 8 || !w.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit()) { return None; }
    let whole: u64 = if w.is_empty() { 0 } else { w.parse().ok()? };
    let mut frac = f.to_string(); while frac.len() < 8 { frac.push('0'); }
    whole.checked_mul(100_000_000)?.checked_add(frac.parse::<u64>().ok()?)
}
pub fn parse_zcash_endpoint(raw: &str) -> Option<TunnelEndpoint> {
    let c = raw.trim().strip_prefix("https://").or_else(|| raw.trim().strip_prefix("http://")).unwrap_or(raw.trim());
    let (host, port_s) = c.rsplit_once(':')?; let ep = TunnelEndpoint::new(host, port_s.parse().ok()?);
    (is_valid_domain_host(&ep.host) && TunnelEndpoint::is_valid_tls_port(ep.port)).then_some(ep)
}
pub fn default_zcash_endpoint(network: ZcashNetwork) -> TunnelEndpoint { TunnelEndpoint::new(if network == ZcashNetwork::Testnet { "testnet.zec.rocks" } else { "zec.rocks" }, 443) }
pub fn locate_zcash_sidecar() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CLOAK_ZCASH_WALLET_BIN") { let p = PathBuf::from(custom.trim()); if p.is_file() { return Some(p); } }
    let bin = if cfg!(windows) { "cloak-zcash-wallet.exe" } else { "cloak-zcash-wallet" };
    if let Ok(exe) = std::env::current_exe() && let Some(dir) = exe.parent() {
        #[allow(unused_mut)] let mut dirs = vec![dir.to_path_buf(), dir.join("binaries"), dir.join("../Resources/binaries")];
        #[cfg(target_os = "linux")] dirs.extend(["../lib/Regents Cloak/binaries", "../lib/regents-cloak/binaries"].into_iter().map(|r| dir.join(r)));
        for d in dirs { let c = d.join(bin); if c.is_file() { return Some(c); } }
    }
    #[cfg(target_os = "linux")] for base in ["/usr/lib/Regents Cloak/binaries", "/usr/lib/regents-cloak/binaries"] { let c = Path::new(base).join(bin); if c.is_file() { return Some(c); } }
    if let Ok(mut cwd) = std::env::current_dir() {
        for _ in 0..6 {
            let s = cwd.join("windows/src-tauri/target/cloud-binaries").join(bin);
            if s.is_file() { return Some(s); }
            if !cwd.pop() { break; }
        }
    }
    None
}
fn is_hex64(s: &str) -> bool { s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) }
pub fn verify_zcash_sidecar_pin(path: &Path, expected_hex: Option<&str>) -> Result<String, AppError> {
    let meta = fs::symlink_metadata(path).map_err(|_| AppError::Runtime("cloak-zcash-wallet sidecar binary was not found on disk.".into()))?;
    if meta.file_type().is_symlink() || !meta.is_file() { return Err(AppError::Runtime("Refusing to launch cloak-zcash-wallet: path is not a regular file.".into())); }
    let expected = expected_hex.map(str::trim).filter(|h| is_hex64(h)).ok_or_else(|| AppError::Runtime("Refusing to launch cloak-zcash-wallet: missing SHA-256 pin.".into()))?.to_ascii_lowercase();
    let actual = sha256_file_hex(path).map_err(|_| AppError::Runtime("Could not hash cloak-zcash-wallet binary.".into()))?;
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) { return Err(AppError::Runtime("Refusing to launch cloak-zcash-wallet: SHA-256 pin mismatch.".into())); }
    Ok(actual)
}
fn expected_zcash_pin() -> Option<String> {
    crate::pins::expected_sha256(crate::pins::PINS, crate::pins::ZCASH_WALLET).filter(|h| is_hex64(h)).map(str::to_ascii_lowercase)
        .or_else(|| option_env!("CLOAK_ZCASH_WALLET_SHA256").map(str::trim).filter(|h| is_hex64(h)).map(str::to_ascii_lowercase))
        .or_else(|| cfg!(debug_assertions).then(|| std::env::var("CLOAK_ZCASH_WALLET_SHA256").ok()).flatten().map(|e| e.trim().to_ascii_lowercase()).filter(|h| is_hex64(h)))
}
pub trait ZcashWorkerTransport: Send { fn send_line(&mut self, line: Zeroizing<Vec<u8>>) -> Result<Zeroizing<Vec<u8>>, AppError>; fn is_alive(&mut self) -> bool; fn stop(&mut self); fn child_pid(&self) -> Option<u32> { None } }
pub struct ChildZcashTransport { child: Child, stdin: Option<ChildStdin>, stdout: BufReader<ChildStdout>, _job: ProcessJobObject, tunnel: Option<ShieldedWalletTunnel> }
impl ChildZcashTransport {
    pub fn spawn(binary: &Path, tunnel: Option<ShieldedWalletTunnel>, data_dir: &Path) -> Result<Self, AppError> {
        let mut cmd = Command::new(binary);
        cmd.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).env("CLOAK_ZCASH_DATA_DIR", data_dir);
        cloak_core::configure_child_death_signal(&mut cmd);
        if let Some(t) = tunnel.as_ref() { cmd.env("HTTPS_PROXY", format!("http://127.0.0.1:{}", t.port())); } else { cmd.env("HTTPS_PROXY", "http://127.0.0.1:9").env("HTTP_PROXY", "http://127.0.0.1:9"); }
        #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); if let Ok(s) = std::env::var("SYSTEMROOT") { cmd.env("SYSTEMROOT", s); } }
        let mut child = cmd.spawn().map_err(|_| AppError::Runtime("cloak-zcash-wallet worker couldn’t start.".into()))?;
        let job = ProcessJobObject::attach_pid(child.id()).map_err(|_| { let _ = child.kill(); let _ = child.wait(); AppError::Runtime("Could not isolate cloak-zcash-wallet process.".into()) })?;
        let stdin = child.stdin.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime("Missing worker stdin.".into()) })?;
        let stdout = child.stdout.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime("Missing worker stdout.".into()) })?;
        Ok(Self { child, stdin: Some(stdin), stdout: BufReader::new(stdout), _job: job, tunnel })
    }
}
impl ZcashWorkerTransport for ChildZcashTransport {
    fn send_line(&mut self, line: Zeroizing<Vec<u8>>) -> Result<Zeroizing<Vec<u8>>, AppError> {
        let Some(stdin) = self.stdin.as_mut() else { return Err(AppError::Runtime("Zcash worker stopped.".into())); };
        if stdin.write_all(&line).is_err() || stdin.write_all(b"\n").is_err() || stdin.flush().is_err() { self.stop(); return Err(AppError::Runtime("Zcash worker stopped unexpectedly.".into())); }
        drop(line); let mut buf = Zeroizing::new(Vec::new());
        match self.stdout.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => { self.stop(); Err(AppError::Runtime("Zcash worker closed stdout.".into())) }
            Ok(_) => { while matches!(buf.last(), Some(b'\n' | b'\r')) { buf.pop(); } Ok(buf) }
        }
    }
    fn is_alive(&mut self) -> bool { matches!(self.child.try_wait(), Ok(None)) }
    fn stop(&mut self) {
        self.stdin.take();
        if let Some(t) = self.tunnel.take() { t.stop(); }
        if matches!(self.child.try_wait(), Ok(None)) { self._job.terminate_all(); let _ = self.child.kill(); let _ = self.child.wait(); }
        self._job.disarm();
    }
    fn child_pid(&self) -> Option<u32> { Some(self.child.id()) }
}
impl Drop for ChildZcashTransport { fn drop(&mut self) { self.stop(); } }
pub struct ZcashEngineClient { transport: Box<dyn ZcashWorkerTransport>, pub wallet_id: String, pub network: ZcashNetwork, pub session_generation: u64 }
impl ZcashEngineClient {
    pub fn new(transport: Box<dyn ZcashWorkerTransport>, network: ZcashNetwork, wallet_id: impl Into<String>, session_generation: u64) -> Self { Self { transport, wallet_id: wallet_id.into(), network, session_generation } }
    pub fn is_alive(&mut self) -> bool { self.transport.is_alive() }
    pub fn stop(&mut self) { self.transport.stop(); }
    pub fn child_pid(&self) -> Option<u32> { self.transport.child_pid() }
    pub fn call(&mut self, op: &str, params: Value) -> Result<Value, AppError> {
        let op_id = uuid::Uuid::new_v4().to_string();
        let req = json!({ "schemaVersion": ZCASH_SCHEMA_VERSION, "opId": op_id, "walletId": self.wallet_id, "network": self.network.as_str(), "sessionGeneration": self.session_generation, "op": op, "params": params });
        let raw_reply = self.transport.send_line(Zeroizing::new(serde_json::to_vec(&req).map_err(|_| AppError::Runtime("Could not serialize Zcash RPC.".into()))?))?;
        let resp: Value = serde_json::from_slice(&raw_reply).map_err(|_| AppError::Runtime("Zcash worker returned invalid JSON.".into()))?;
        if resp.get("schemaVersion").and_then(Value::as_u64) != Some(u64::from(ZCASH_SCHEMA_VERSION)) || resp.get("opId").and_then(Value::as_str) != Some(op_id.as_str()) { return Err(AppError::Runtime("Zcash worker returned mismatched IPC envelope.".into())); }
        if resp.get("ok").and_then(Value::as_bool) == Some(true) { return Ok(resp.get("result").cloned().unwrap_or(Value::Null)); }
        Err(AppError::Runtime(resp.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("Zcash operation failed.").to_string()))
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
struct ZcashPersistedConfig { #[serde(default)] zcash_allow_direct_without_tor: bool, #[serde(default)] custom_testnet_endpoint: Option<String>, #[serde(default)] custom_mainnet_endpoint: Option<String> }
#[derive(Debug, Clone)] struct PendingZcashReview { review_id: String, session_generation: u64, route_epoch: String, network: ZcashNetwork, amount_zatoshis: u64, fee_zatoshis: u64, total_zatoshis: u64, created_at: Instant }
struct LiveZcashSession { client: ZcashEngineClient, network: ZcashNetwork, transport_mode: TransportModeDto, opened: Value, balances: Option<Value>, sync_state: Option<Value>, receive_address: Option<Value>, history: Vec<Value>, pending_txids: Vec<String>, route_epoch: String }
camel_struct!(@plain pub struct ZcashWalletStatusDto {
    pub network: ZcashNetwork, pub mainnet_enabled: bool, pub has_wallet: bool, pub is_open: bool, pub state: String,
    pub transport_mode: TransportModeDto, pub zcash_allow_direct_without_tor: bool, pub endpoint: String, pub secret_backing: ZcashSecretBackingDto,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub opened: Option<Value>, pub balances: Option<Value>, pub sync_state: Option<Value>, pub receive_address: Option<Value>, pub history: Vec<Value>, pub pending_txids: Vec<String>,
});
pub struct ZcashWalletManager {
    data_dir: PathBuf, network: Mutex<ZcashNetwork>, config: Mutex<ZcashPersistedConfig>, session_gen: Mutex<u64>,
    route_epoch: Mutex<String>, reviews: Mutex<HashMap<String, PendingZcashReview>>, session: tokio::sync::Mutex<Option<LiveZcashSession>>,
    clipboard: Mutex<Option<Arc<AutoClearClipboard>>>, active_child_pid: Arc<AtomicU32>, last_activity_unix: AtomicI64,
}
impl ZcashWalletManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into(); let cfg = fs::read(dir.join("Zcash Wallet/config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { data_dir: dir, network: Mutex::new(ZcashNetwork::Testnet), config: Mutex::new(cfg), session_gen: Mutex::new(0), route_epoch: Mutex::new(uuid::Uuid::new_v4().to_string()), reviews: Mutex::new(HashMap::new()), session: tokio::sync::Mutex::new(None), clipboard: Mutex::new(None), active_child_pid: Arc::new(AtomicU32::new(0)), last_activity_unix: AtomicI64::new(chrono::Utc::now().timestamp()) }
    }
    pub fn touch_activity(&self) { self.last_activity_unix.store(chrono::Utc::now().timestamp(), Ordering::Relaxed); }
    fn terminate_active_child(&self) { let pid = self.active_child_pid.swap(0, Ordering::SeqCst); if pid != 0 { force_kill_pid(pid); } }
    pub fn spawn_idle_and_sleep_lock_watcher(wallet: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            let period = Duration::from_secs(30);
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut last_wall = chrono::Utc::now().timestamp();
            loop {
                tick.tick().await;
                let now = chrono::Utc::now().timestamp();
                let jumped = now.saturating_sub(last_wall) >= 120;
                last_wall = now;
                let active = wallet.active_child_pid.load(Ordering::Relaxed) != 0 || wallet.session.try_lock().map_or(true, |g| g.is_some());
                if !active { continue; }
                if jumped || now.saturating_sub(wallet.last_activity_unix.load(Ordering::Relaxed)) >= 3_600 { wallet.stop_session().await; }
            }
        });
    }
    pub fn attach_clipboard(&self, app: AppHandle, guard_state: Arc<ClipboardGuardState>) {
        if let Ok(mut g) = self.clipboard.lock() { *g = Some(Arc::new(AutoClearClipboard::new(Arc::new(SystemClipboardBacking::with_guard(app, guard_state)), CLIPBOARD_CLEAR_DELAY))); }
    }
    pub fn clear_clipboard_if_owned(&self) -> bool { self.clipboard.lock().ok().and_then(|g| g.clone()).is_some_and(|c| c.clear_now_if_owned()) }
    pub fn current_network(&self) -> ZcashNetwork { self.network.lock().map(|g| *g).unwrap_or(ZcashNetwork::Testnet) }
    pub fn allow_direct_without_tor(&self) -> bool { self.config.lock().map(|g| g.zcash_allow_direct_without_tor).unwrap_or(false) }
    pub fn active_endpoint(&self, network: ZcashNetwork) -> TunnelEndpoint {
        self.config.lock().ok().and_then(|c| if network == ZcashNetwork::Testnet { c.custom_testnet_endpoint.clone() } else { c.custom_mainnet_endpoint.clone() })
            .as_deref().and_then(parse_zcash_endpoint).unwrap_or_else(|| default_zcash_endpoint(network))
    }
    fn persist_config(&self) { if let Ok(cfg) = self.config.lock() && let Ok(b) = serde_json::to_vec_pretty(&*cfg) { let _ = write_owner_only_atomically(&self.data_dir.join("Zcash Wallet/config.json"), &b); } }
    fn invalidate_reviews(&self) {
        if let Ok(mut r) = self.reviews.lock() { r.clear(); }
        if let Ok(mut e) = self.route_epoch.lock() { *e = uuid::Uuid::new_v4().to_string(); }
    }
    fn bump_session_gen(&self) { if let Ok(mut g) = self.session_gen.lock() { *g += 1; } }
    pub async fn stop_session(&self) {
        self.bump_session_gen();
        self.invalidate_reviews();
        self.terminate_active_child();
        if let Some(mut l) = self.session.lock().await.take() { l.client.stop(); }
        self.terminate_active_child();
        self.clear_clipboard_if_owned();
    }
    pub fn stop_session_blocking(&self) {
        self.bump_session_gen();
        self.invalidate_reviews();
        self.terminate_active_child();
        if let Ok(mut g) = self.session.try_lock() && let Some(mut l) = g.take() { l.client.stop(); }
        self.clear_clipboard_if_owned();
    }
    fn sidecar_probe(&self) -> (bool, bool, Option<String>) {
        let Some(p) = locate_zcash_sidecar() else { return (false, false, Some("cloak-zcash-wallet binary is not installed in this build.".into())); };
        match verify_zcash_sidecar_pin(&p, expected_zcash_pin().as_deref()) { Ok(_) => (true, true, None), Err(e) => (true, false, Some(e.to_string())) }
    }
    fn transport_mode(&self, rt: &CloakRuntime) -> TransportModeDto {
        resolve_zcash_network_policy(rt.door_state.config().security_profile(), self.allow_direct_without_tor(), rt.tor_manager.socks_addr()).map_or(TransportModeDto::TorRequiredUnavailable, WalletNetworkPolicy::transport_mode)
    }
    fn require_online_mode(&self, rt: &CloakRuntime) -> Result<TransportModeDto, AppError> {
        match self.transport_mode(rt) {
            TransportModeDto::Offline => Err(AppError::SecurityProfileBlocked("Local only blocks Zcash network access. Saved balances remain readable offline.".into())),
            TransportModeDto::TorRequiredUnavailable => Err(AppError::SecurityProfileBlocked("Tor is required for Zcash network access. Start Tor or allow direct connections in settings.".into())),
            mode => Ok(mode),
        }
    }
    async fn open_session_with(&self, rt: &CloakRuntime, net: ZcashNetwork, rpc_op: &'static str, mut params: Value) -> Result<(), AppError> {
        self.touch_activity();
        let mut guard = self.session.lock().await;
        if let Some(mut old) = guard.take() { old.client.stop(); }
        self.terminate_active_child();
        self.invalidate_reviews();
        let online = !matches!(self.transport_mode(rt), TransportModeDto::Offline | TransportModeDto::TorRequiredUnavailable);
        let ep = self.active_endpoint(net);
        params["endpoint"] = json!(online.then(|| format!("https://{}:{}", ep.host, ep.port)));
        let (mut client, mode, route_epoch) = self.spawn_client(rt, net, online).await?;
        self.active_child_pid.store(client.child_pid().unwrap_or(0), Ordering::SeqCst);
        let opened_res = tokio::task::spawn_blocking(move || -> Result<_, AppError> {
            let opened = client.call(rpc_op, params)?;
            if let Some(id) = opened.get("walletId").and_then(Value::as_str) { client.wallet_id = id.to_string(); }
            let (b, r, h, s) = (client.call("GetBalances", json!({})).ok(), client.call("NewReceiveAddress", json!({})).ok(), client.call("GetHistory", json!({ "limit": 50 })).ok().and_then(|v| v.get("items").and_then(Value::as_array).cloned()).unwrap_or_default(), client.call("GetSyncState", json!({})).ok());
            Ok((client, opened, b, r, h, s))
        }).await?;
        let (client, opened, balances, receive_address, history, sync_state) = match opened_res {
            Ok(v) => v,
            Err(e) => { self.terminate_active_child(); return Err(e); }
        };
        let pending_txids = opened.get("pendingTxids").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        *guard = Some(LiveZcashSession { client, network: net, transport_mode: mode, opened, balances, sync_state, receive_address, history, pending_txids, route_epoch });
        Ok(())
    }
    async fn with_live<T: Send + 'static>(&self, expected_mode: Option<TransportModeDto>, f: impl FnOnce(&mut LiveZcashSession) -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
        self.touch_activity();
        let mut guard = self.session.lock().await;
        let mut live = guard.take().ok_or_else(|| AppError::Runtime("Unlock the Zcash wallet first.".into()))?;
        if let Some(cur) = expected_mode && live.transport_mode != cur {
            live.client.stop();
            self.active_child_pid.store(0, Ordering::SeqCst);
            self.invalidate_reviews();
            return Err(AppError::SecurityProfileBlocked("Zcash network posture changed. Unlock again to apply the current policy.".into()));
        }
        let (mut live, res) = tokio::task::spawn_blocking(move || { let r = f(&mut live); (live, r) }).await?;
        if live.client.is_alive() { *guard = Some(live); } else { self.active_child_pid.store(0, Ordering::SeqCst); }
        res
    }
    pub async fn status(&self, rt: &CloakRuntime) -> Result<ZcashWalletStatusDto, AppError> {
        let ((net, mode), (ep, (sidecar_present, sidecar_verified, sidecar_message)), has_wallet) = ((self.current_network(), self.transport_mode(rt)), (self.active_endpoint(self.current_network()), self.sidecar_probe()), ZcashWalletVault::new(&self.data_dir, self.current_network()).exists().unwrap_or(false));
        let mut guard = self.session.lock().await;
        if let Some(live) = guard.as_ref() && live.transport_mode != TransportModeDto::Offline && mode == TransportModeDto::Offline {
            if let Some(mut dead) = guard.take() { dead.client.stop(); }
            self.active_child_pid.store(0, Ordering::SeqCst);
            self.invalidate_reviews();
        }
        let (is_open, state, opened, balances, sync_state, receive_address, history, pending_txids) = match guard.as_ref() {
            Some(l) => (true, if !l.pending_txids.is_empty() { "outcomeUnknown" } else if mode == TransportModeDto::Offline { "offline" } else { "ready" }.into(), Some(l.opened.clone()), l.balances.clone(), l.sync_state.clone(), l.receive_address.clone(), l.history.clone(), l.pending_txids.clone()),
            None => (false, "locked".into(), None, None, None, None, Vec::new(), Vec::new()),
        };
        Ok(ZcashWalletStatusDto { network: net, mainnet_enabled: ZcashNetwork::is_mainnet_enabled(), has_wallet, is_open, state, transport_mode: mode, zcash_allow_direct_without_tor: self.allow_direct_without_tor(), endpoint: format!("{}:{}", ep.host, ep.port), secret_backing: ZcashWalletVault::probe_secret_backing(SecretStore::is_secret_service_available()), sidecar_present, sidecar_verified, sidecar_message, opened, balances, sync_state, receive_address, history, pending_txids })
    }
    async fn spawn_client(&self, rt: &CloakRuntime, net: ZcashNetwork, online: bool) -> Result<(ZcashEngineClient, TransportModeDto, String), AppError> {
        let bin = locate_zcash_sidecar().ok_or_else(|| AppError::Runtime("cloak-zcash-wallet sidecar binary is not installed.".into()))?;
        let _ = verify_zcash_sidecar_pin(&bin, expected_zcash_pin().as_deref())?;
        let net_dir = ZcashWalletVault::new(&self.data_dir, net).prepare_dir().map_err(zcash_vault_err)?; let ep = self.active_endpoint(net);
        let (tunnel, mode) = if !online { (None, TransportModeDto::Offline) } else {
            match resolve_zcash_network_policy(rt.door_state.config().security_profile(), self.allow_direct_without_tor(), rt.tor_manager.socks_addr())? {
                WalletNetworkPolicy::Offline => return Err(AppError::SecurityProfileBlocked("Local only blocks Zcash network access. Saved balances remain readable offline.".into())),
                WalletNetworkPolicy::TorSocks5(addr) => (Some(ShieldedWalletTunnel::start_endpoints(HashSet::from([ep]), TunnelUpstream::TorSocks5(addr)).await?), TransportModeDto::Tor),
                WalletNetworkPolicy::DirectDegraded => (Some(ShieldedWalletTunnel::start_endpoints(HashSet::from([ep]), TunnelUpstream::Direct).await?), TransportModeDto::DirectDegraded),
            }
        };
        let sgen = { let mut g = self.session_gen.lock().map_err(|_| AppError::StateLock)?; *g += 1; *g };
        let route_epoch = self.route_epoch.lock().map(|g| g.clone()).unwrap_or_default();
        Ok((ZcashEngineClient::new(Box::new(ChildZcashTransport::spawn(&bin, tunnel, &net_dir)?), net, "default", sgen), mode, route_epoch))
    }
}
fn zcash_vault_err(e: ZcashVaultError) -> AppError {
    match e {
        ZcashVaultError::MainnetDisabled | ZcashVaultError::LocalKeyFileForbidden => AppError::SecurityProfileBlocked(e.to_string()),
        ZcashVaultError::AlreadySaved | ZcashVaultError::NotFound | ZcashVaultError::Requires24WordSeed | ZcashVaultError::UnsupportedPassphrase | ZcashVaultError::PassphraseRequired => AppError::InvalidInput(e.to_string()),
        _ => AppError::Storage(e.to_string()),
    }
}
#[tauri::command]
pub async fn zcash_wallet_call(op: String, payload: Option<Value>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ZcashWalletManager>>) -> Result<Value, AppError> {
    let (rt, w, p) = (&*runtime, &*wallet, payload.unwrap_or(Value::Null));
    let to_v = |v: ZcashWalletStatusDto| serde_json::to_value(v).map_err(|e| AppError::Runtime(e.to_string()));
    let require_terms = || if rt.door_state.config().anon_funds_terms_accepted() { Ok(()) } else { Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into())) };
    let make_prot = |pass: Option<&str>| StrictSecretStoreProtector::new_strict(&w.data_dir, pass, SecretStore::is_secret_service_available()).map_err(zcash_vault_err);
    match op.as_str() {
        "status" => to_v(w.status(rt).await?),
        "setNetwork" => {
            let next = ZcashNetwork::from_str_strict(p.get("network").and_then(Value::as_str).unwrap_or("")).ok_or_else(|| AppError::InvalidInput("Unknown Zcash network.".into()))?;
            if next == ZcashNetwork::Mainnet && !ZcashNetwork::is_mainnet_enabled() { return Err(zcash_vault_err(ZcashVaultError::MainnetDisabled)); }
            { let mut g = w.session.lock().await; if let Some(mut l) = g.take() { l.client.stop(); } w.terminate_active_child(); w.bump_session_gen(); w.invalidate_reviews(); if let Ok(mut n) = w.network.lock() { *n = next; } }
            to_v(w.status(rt).await?)
        }
        "setTransportPolicy" => {
            { let mut g = w.session.lock().await; if let Some(mut l) = g.take() { l.client.stop(); } w.terminate_active_child(); w.bump_session_gen(); w.invalidate_reviews(); if let Ok(mut c) = w.config.lock() { c.zcash_allow_direct_without_tor = p.get("zcashAllowDirectWithoutTor").and_then(Value::as_bool).unwrap_or(false); } w.persist_config(); }
            to_v(w.status(rt).await?)
        }
        "setEndpoint" => {
            let raw = p.get("endpoint").and_then(Value::as_str).unwrap_or("").trim().to_string();
            if !raw.is_empty() && parse_zcash_endpoint(&raw).is_none() { return Err(AppError::InvalidInput("Endpoint must be a valid TLS host:port (:443, :9067, or custom port ≥1024).".into())); }
            { let mut g = w.session.lock().await; if let Some(mut l) = g.take() { l.client.stop(); } w.terminate_active_child(); w.bump_session_gen(); w.invalidate_reviews(); let net = w.current_network(); if let Ok(mut c) = w.config.lock() { *(if net == ZcashNetwork::Testnet { &mut c.custom_testnet_endpoint } else { &mut c.custom_mainnet_endpoint }) = (!raw.is_empty()).then_some(raw); } w.persist_config(); }
            to_v(w.status(rt).await?)
        }
        "create" => {
            require_terms()?; let net = w.current_network(); let prot = make_prot(p.get("unlockPassphrase").and_then(Value::as_str))?;
            let vault = ZcashWalletVault::new(&w.data_dir, net); if vault.exists().map_err(zcash_vault_err)? { return Err(zcash_vault_err(ZcashVaultError::AlreadySaved)); }
            w.stop_session().await;
            let mut db_key = Zeroizing::new([0u8; 32]); rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut *db_key); let db_key_hex = Zeroizing::new(hex::encode(*db_key));
            let (mut client, _, _) = w.spawn_client(rt, net, false).await?;
            let created = tokio::task::spawn_blocking(move || { let r = client.call("CreateWallet", json!({ "dbKeyHex": &*db_key_hex, "endpoint": null })); client.stop(); r }).await??;
            let mnemonic = created.get("mnemonic24").and_then(Value::as_str).ok_or_else(|| AppError::Runtime("Worker did not return 24-word seed.".into()))?;
            let (bday, use_qsk) = (created.get("birthdayHeight").and_then(Value::as_u64).unwrap_or(0), created.get("useQsk").and_then(Value::as_bool).unwrap_or(true));
            let rec = ZcashSeedRecord::normalized(mnemonic, ZcashRecoveryMetadata { network: net, use_qsk, birthday_height: bday, birthday_anchor: None, derivation_scheme: "zip32-nu7-ironwood".into(), account_index: 0 }, None).map_err(zcash_vault_err)?;
            if let Err(err) = vault.save_new_wallet_with_db_key(&rec, &db_key, &prot) { let _ = vault.forget_all(); return Err(zcash_vault_err(err)); }
            Ok(json!({ "mnemonic24": rec.mnemonic24, "birthdayHeight": bday, "useQsk": use_qsk, "status": w.status(rt).await? }))
        }
        "restore" => {
            require_terms()?; let net = w.current_network(); let prot = make_prot(p.get("unlockPassphrase").and_then(Value::as_str))?; let bday = p.get("birthdayHeight").and_then(Value::as_u64);
            let rec = ZcashSeedRecord::normalized(p.get("mnemonic24").and_then(Value::as_str).unwrap_or(""), ZcashRecoveryMetadata { network: net, use_qsk: true, birthday_height: bday.unwrap_or(0), birthday_anchor: None, derivation_scheme: "zip32-nu7-ironwood".into(), account_index: 0 }, p.get("bip39Passphrase").and_then(Value::as_str)).map_err(zcash_vault_err)?;
            let vault = ZcashWalletVault::new(&w.data_dir, net); vault.save_new_wallet(&rec, &prot).map_err(zcash_vault_err)?;
            let db_key = vault.read_db_key_hex(&prot).map_err(zcash_vault_err)?.ok_or_else(|| zcash_vault_err(ZcashVaultError::CorruptVault))?;
            if let Err(e) = w.open_session_with(rt, net, "RestoreWallet", json!({ "mnemonic24": &rec.mnemonic24, "dbKeyHex": &*db_key, "birthdayHeight": bday, "useQsk": null })).await { let _ = vault.forget_all(); return Err(e); }
            to_v(w.status(rt).await?)
        }
        "unlock" => {
            require_terms()?; let net = w.current_network(); let prot = make_prot(p.get("unlockPassphrase").and_then(Value::as_str))?;
            let db_key = ZcashWalletVault::new(&w.data_dir, net).read_db_key_hex(&prot).map_err(zcash_vault_err)?.ok_or_else(|| zcash_vault_err(ZcashVaultError::NotFound))?;
            w.open_session_with(rt, net, "OpenWallet", json!({ "dbKeyHex": &*db_key })).await?;
            to_v(w.status(rt).await?)
        }
        "lock" => { w.stop_session().await; to_v(w.status(rt).await?) }
        "sync" | "pauseSync" => {
            require_terms()?;
            let cur_mode = w.require_online_mode(rt)?;
            let rpc = if op == "sync" { "StartSync" } else { "PauseSync" };
            w.with_live(Some(cur_mode), move |live| {
                let s = live.client.call(rpc, json!({}))?;
                live.sync_state = Some(s);
                if let Ok(b) = live.client.call("GetBalances", json!({})) { live.balances = Some(b); }
                if let Ok(h) = live.client.call("GetHistory", json!({ "limit": 50 })) && let Some(a) = h.get("items").and_then(Value::as_array) { live.history = a.clone(); }
                Ok(())
            }).await?;
            to_v(w.status(rt).await?)
        }
        "preparePayment" => {
            require_terms()?; let cur_mode = w.require_online_mode(rt)?;
            let recipient = p.get("recipient").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let amount_zats = p.get("amountZatoshis").and_then(Value::as_u64).or_else(|| p.get("amountZec").and_then(Value::as_str).and_then(parse_zatoshi_str)).filter(|&v| v > 0).ok_or_else(|| AppError::InvalidInput("Enter a valid positive ZEC amount (integer zatoshis).".into()))?;
            let memo = p.get("memo").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let (sgen, epoch, net, prepared) = w.with_live(Some(cur_mode), move |live| {
                let r = live.client.call("PreparePayment", json!({ "recipient": recipient, "amountZatoshis": amount_zats, "memo": memo, "routeEpoch": live.route_epoch }))?;
                Ok((live.client.session_generation, live.route_epoch.clone(), live.network, r))
            }).await?;
            let review_id = prepared.get("reviewId").and_then(Value::as_str).ok_or_else(|| AppError::Runtime("Missing reviewId.".into()))?.to_string();
            let (fee_zats, total_zats) = (prepared.get("feeZatoshis").and_then(Value::as_u64).unwrap_or(0), prepared.get("totalZatoshis").and_then(Value::as_u64).unwrap_or(0));
            if amount_zats.checked_add(fee_zats) != Some(total_zats) { return Err(AppError::Runtime("Worker payment review total mismatch.".into())); }
            if let Ok(mut map) = w.reviews.lock() {
                map.retain(|_, r| r.created_at.elapsed() < REVIEW_TTL);
                while map.len() >= MAX_PENDING_REVIEWS {
                    let Some(oldest) = map.iter().min_by_key(|(_, r)| r.created_at).map(|(k, _)| k.clone()) else { break; };
                    map.remove(&oldest);
                }
                map.insert(review_id.clone(), PendingZcashReview { review_id, session_generation: sgen, route_epoch: epoch, network: net, amount_zatoshis: amount_zats, fee_zatoshis: fee_zats, total_zatoshis: total_zats, created_at: Instant::now() });
            }
            Ok(prepared)
        }
        "authorizeAndSend" => {
            require_terms()?; let review_id = p.get("reviewId").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("Missing reviewId.".into()))?.to_string();
            if !crate::funds::confirm_owner_for(&app, "Confirm it's you to sign and broadcast this Zcash shielded transaction.").await? { return Err(AppError::Vault("Owner verification was canceled, so the Zcash transaction was not sent.".into())); }
            let review = w.reviews.lock().map_err(|_| AppError::StateLock)?.remove(&review_id).filter(|r| r.created_at.elapsed() < REVIEW_TTL).ok_or_else(|| AppError::InvalidInput("Payment review expired or already consumed. Review again.".into()))?;
            let cur_mode = w.require_online_mode(rt)?;
            w.with_live(Some(cur_mode), move |live| {
                if live.client.session_generation != review.session_generation || live.route_epoch != review.route_epoch || live.network != review.network || live.transport_mode != cur_mode || review.amount_zatoshis.checked_add(review.fee_zatoshis) != Some(review.total_zatoshis) {
                    return Err(AppError::InvalidInput("Route, transport, network, or session changed after review. Review again.".into()));
                }
                let _ = live.client.call("AuthorizePayment", json!({ "reviewId": review.review_id, "approvalToken": format!("os-owner-{}", review.review_id) }))?;
                let signed = live.client.call("SignAndPersist", json!({ "reviewId": review.review_id }))?;
                if signed.get("durablyPersisted").and_then(Value::as_bool) != Some(true) { return Err(AppError::Runtime("Pre-broadcast durable journal commit failed; broadcast aborted.".into())); }
                let txids: Vec<String> = signed.get("transactionIds").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let merge_pending = |dst: &mut Vec<String>, ids: Vec<String>| { for id in ids { if !dst.iter().any(|x| x == &id) { dst.push(id); } } };
                match live.client.call("Broadcast", json!({ "transactionIds": &txids })) {
                    Ok(bc) => {
                        if let Some(u) = bc.get("outcomeUnknown").and_then(Value::as_array) { merge_pending(&mut live.pending_txids, u.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()); }
                        Ok(bc)
                    }
                    Err(err) => { merge_pending(&mut live.pending_txids, txids); Err(err) }
                }
            }).await
        }
        "reconcile" => {
            require_terms()?; let cur_mode = w.require_online_mode(rt)?;
            w.with_live(Some(cur_mode), |live| {
                let v = live.client.call("Reconcile", json!({ "transactionIds": live.pending_txids.clone() }))?;
                if let Some(u) = v.get("outcomeUnknown").and_then(Value::as_array) { live.pending_txids = u.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(); }
                Ok(v)
            }).await
        }
        "revealSeed" => {
            if !crate::funds::confirm_owner_for(&app, "Confirm it's you to reveal your isolated 24-word Zcash recovery seed.").await? { return Err(AppError::Vault("Owner verification was canceled; Zcash seed stays hidden.".into())); }
            let rec = ZcashWalletVault::new(&w.data_dir, w.current_network()).read_seed(&make_prot(p.get("unlockPassphrase").and_then(Value::as_str))?).map_err(zcash_vault_err)?.ok_or_else(|| zcash_vault_err(ZcashVaultError::NotFound))?;
            Ok(json!({ "mnemonic24": rec.mnemonic24, "metadata": rec.metadata }))
        }
        "copySecret" => {
            let guard = w.clipboard.lock().ok().and_then(|g| g.clone()).ok_or_else(|| AppError::Runtime("Clipboard guard unavailable.".into()))?;
            serde_json::to_value(guard.copy_with_auto_clear(p.get("text").and_then(Value::as_str).unwrap_or_default(), p.get("sensitive").and_then(Value::as_bool).unwrap_or(true))?).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "forget" => { w.stop_session().await; ZcashWalletVault::new(&w.data_dir, w.current_network()).forget_all().map_err(zcash_vault_err)?; to_v(w.status(rt).await?) }
        other => Err(AppError::InvalidInput(format!("Unknown Zcash wallet op '{other}'."))),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    struct MockZcashTransport { handler: Box<dyn Fn(&Value) -> Value + Send> }
    impl ZcashWorkerTransport for MockZcashTransport {
        fn send_line(&mut self, line: Zeroizing<Vec<u8>>) -> Result<Zeroizing<Vec<u8>>, AppError> { Ok(Zeroizing::new(serde_json::to_vec(&(self.handler)(&serde_json::from_slice(&line).unwrap())).unwrap())) }
        fn is_alive(&mut self) -> bool { true }
        fn stop(&mut self) {}
    }
    #[test]
    fn canonical_zcash_ipc_client_correlates_op_id_and_verifies_pin() {
        let mut client = ZcashEngineClient::new(Box::new(MockZcashTransport {
            handler: Box::new(|req| {
                assert_eq!((&req["schemaVersion"], &req["network"], &req["sessionGeneration"]), (&json!(1), &json!("testnet"), &json!(2)));
                let op_id = req["opId"].as_str().unwrap();
                match req["op"].as_str().unwrap() {
                    "WalletCapabilities" => json!({ "schemaVersion": 1, "opId": op_id, "ok": true, "result": { "sqlcipherEnforced": true } }),
                    "GetBalances" => json!({ "schemaVersion": 1, "opId": op_id, "ok": true, "result": { "availableZatoshis": 150_000_000u64 } }),
                    _ => json!({ "schemaVersion": 1, "opId": "wrong-id", "ok": true, "result": {} }),
                }
            }),
        }), ZcashNetwork::Testnet, "w-test", 2);
        assert_eq!(client.call("WalletCapabilities", json!({})).unwrap()["sqlcipherEnforced"], true);
        assert_eq!(client.call("GetBalances", json!({})).unwrap()["availableZatoshis"], 150_000_000u64);
        assert!(client.call("StartSync", json!({})).is_err());
        assert_eq!((parse_zatoshi_str("1.25"), parse_zatoshi_str("0.000000001")), (Some(125_000_000), None));
        assert_eq!((parse_zcash_endpoint("lightwalletd.testnet.electriccoin.co:9067"), parse_zcash_endpoint("lightwalletd.testnet.electriccoin.co:80")), (Some(TunnelEndpoint::new("lightwalletd.testnet.electriccoin.co", 9067)), None));
        let dir = tempfile::tempdir().unwrap(); let bin = dir.path().join("cloak-zcash-wallet"); fs::write(&bin, b"zcash-worker-bin").unwrap();
        let pin = hex::encode(Sha256::digest(b"zcash-worker-bin"));
        assert!(verify_zcash_sidecar_pin(&bin, None).is_err() && verify_zcash_sidecar_pin(&bin, Some(&"0".repeat(64))).is_err() && verify_zcash_sidecar_pin(&bin, Some(&pin)).unwrap() == pin);
    }
    #[tokio::test]
    async fn zcash_local_only_locks_and_blocks_online_ops() {
        let dir = crate::TempDirGuard::new("zcash-local");
        let rt = CloakRuntime::open_in_dir(dir.path().join("data"), dir.path().join("home"));
        rt.door_state.update_config(|c| c.set_security_profile(cloak_core::SecurityProfile::LocalOnly));
        let mgr = ZcashWalletManager::new(&rt.data_dir);
        assert!(matches!(mgr.require_online_mode(&rt), Err(AppError::SecurityProfileBlocked(_))));
        let st = mgr.status(&rt).await.unwrap();
        assert_eq!((st.state.as_str(), st.transport_mode, st.is_open), ("locked", TransportModeDto::Offline, false));
        let mock = ZcashEngineClient::new(Box::new(MockZcashTransport { handler: Box::new(|_| json!({})) }), ZcashNetwork::Testnet, "w", 1);
        *mgr.session.lock().await = Some(LiveZcashSession { client: mock, network: ZcashNetwork::Testnet, transport_mode: TransportModeDto::Tor, opened: json!({}), balances: None, sync_state: None, receive_address: None, history: Vec::new(), pending_txids: Vec::new(), route_epoch: "e1".into() });
        let after = mgr.status(&rt).await.unwrap();
        assert_eq!((after.is_open, after.state.as_str()), (false, "locked"));
    }
    #[test]
    fn live_real_binary_child_transport_and_engine_client_testnet_qa() {
        const PIN: &str = "0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07";
        let Some(bin) = locate_zcash_sidecar() else { assert!(std::env::var("CLOAK_ZCASH_WALLET_BIN").is_err(), "CLOAK_ZCASH_WALLET_BIN set but missing"); return; };
        let expected = expected_zcash_pin().unwrap_or_else(|| PIN.to_string());
        if let Some(build_pin) = crate::pins::expected_sha256(crate::pins::PINS, crate::pins::ZCASH_WALLET) { assert_eq!(build_pin, PIN); }
        assert_eq!(verify_zcash_sidecar_pin(&bin, Some(&expected)).unwrap(), expected);
        assert!(verify_zcash_sidecar_pin(&bin, Some(&"0".repeat(64))).is_err());
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)] {
            let sym = dir.path().join("cloak-zcash-wallet-link");
            std::os::unix::fs::symlink(&bin, &sym).unwrap();
            assert!(verify_zcash_sidecar_pin(&sym, Some(&expected)).is_err());
        }
        let (db_key, wrong_key) = ("b7".repeat(32), "7b".repeat(32));
        let mut client = ZcashEngineClient::new(Box::new(ChildZcashTransport::spawn(&bin, None, dir.path()).unwrap()), ZcashNetwork::Testnet, "default", 1);
        let caps = client.call("WalletCapabilities", json!({})).unwrap();
        assert_eq!((caps["sqlcipherEnforced"].as_bool(), caps["supportsSaplingSpends"].as_bool(), caps["networks"].clone()), (Some(true), Some(false), json!(["testnet"])));
        let created = client.call("CreateWallet", json!({ "dbKeyHex": db_key, "endpoint": null })).unwrap();
        let (m24, ua) = (created["mnemonic24"].as_str().unwrap().to_string(), created["unifiedAddress"].as_str().unwrap().to_string());
        assert!(m24.split_whitespace().count() == 24 && ua.starts_with("utest1") && created["useQsk"] == json!(true));
        let bal = client.call("GetBalances", json!({})).unwrap();
        assert_eq!((bal["totalZatoshis"].as_u64(), bal["availableZatoshis"].as_u64()), (Some(0), Some(0)));
        let recv = client.call("NewReceiveAddress", json!({})).unwrap();
        let recv_ua = recv["unifiedAddress"].as_str().unwrap().to_string();
        assert!(recv_ua.starts_with("utest1") && recv["shieldedOnly"] == json!(true));
        let exp = client.call("ExportRecovery", json!({ "passphrase": "correct-horse-battery-staple-2026" })).unwrap();
        assert!(exp["format"] == json!("regents-cloak-zcash-recovery") && exp["version"] == json!(1) && !exp["envelopeBase64"].as_str().unwrap_or("").is_empty());
        assert_eq!(client.call("LockWallet", json!({})).unwrap()["locked"], json!(true));
        assert_eq!(client.call("Disconnect", json!({})).unwrap()["disconnected"], json!(true));
        client.stop();
        let sqlite_files: Vec<PathBuf> = fs::read_dir(dir.path()).unwrap().filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().and_then(|s| s.to_str()) == Some("sqlite")).collect();
        assert!(!sqlite_files.is_empty());
        for db in sqlite_files {
            let raw = fs::read(&db).unwrap();
            assert!(!raw.windows(15).any(|w| w == b"SQLite format 3") && !raw.windows(ua.len()).any(|w| w == ua.as_bytes()) && !raw.windows(recv_ua.len()).any(|w| w == recv_ua.as_bytes()));
        }
        let mut client2 = ZcashEngineClient::new(Box::new(ChildZcashTransport::spawn(&bin, None, dir.path()).unwrap()), ZcashNetwork::Testnet, "default", 2);
        assert!(client2.call("OpenWallet", json!({ "dbKeyHex": wrong_key, "endpoint": null })).is_err());
        let reopened = client2.call("OpenWallet", json!({ "dbKeyHex": db_key, "endpoint": null })).unwrap();
        assert_eq!((reopened["unifiedAddress"].as_str(), reopened["useQsk"].as_bool()), (Some(ua.as_str()), Some(true)));
        assert_eq!(client2.call("Disconnect", json!({})).unwrap()["disconnected"], json!(true));
        client2.stop();
    }
}
