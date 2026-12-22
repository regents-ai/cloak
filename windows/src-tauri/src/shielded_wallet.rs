//! Dev-gated Tauri v2 integration for Cloak's shared `cloak-wallet` Rust engine:
//! SHA-256 fail-closed sidecar verification, sandboxed child + Job Object,
//! loopback HTTP `CONNECT :443` host-allowlist tunnel over Tor SOCKS5 (`IsolateSOCKSAuth` + `ATYP=0x03`),
//! JSON-RPC protocol framing, 30s guarded clipboard auto-clear, and unified Phase 2-4 IPC dispatch.

use std::{
    collections::{HashMap, HashSet}, fs, future::Future, io::{self, BufRead, BufReader, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr}, path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, OnceLock, atomic::{AtomicU32, Ordering}}, time::Duration,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
pub use cloak_core::csv_formula_safe as csv_safe_cell;
use cloak_core::{ProcessJobObject, SecurityProfile as CoreSecurityProfile, constant_time_eq, sha256_file_hex, write_owner_only_atomically};
use rand::RngCore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::watch};
use zeroize::Zeroizing;

use crate::clipboard_guard::{AutoClearClipboard, SystemClipboardBacking};
use crate::shielded_hw::*;
use crate::shielded_phase3::*;
use crate::wallet_vault::{ShieldedSecret, ShieldedWalletVault, WalletVaultError};
use crate::{AppError, CloakRuntime};

pub const EVENT_SHIELDED_WALLET_PROGRESS: &str = "cloak://shielded-wallet-progress";
const TUNNEL_HEAD_LIMIT: usize = 8192;
const CLIPBOARD_CLEAR_DELAY: Duration = Duration::from_secs(30);
const POOL_DISCLAIMER: &str = "Event counts reflect shielded pool activity in each amount bucket, not distinct depositors. One participant or relayer can produce multiple events.";
const BAD_WALLET_REPLY: &str = "The wallet sent an answer Cloak couldn’t read.";
const WALLET_STOPPED: &str = "The wallet stopped unexpectedly. Try again.";
const COMMON_ALLOWED_SERVICES: &[&str] = &[
    "rail-squid.squids.live", "ppoi.fdi.network", "raw.githubusercontent.com", "api.cow.fi", "app.across.to",
    "iris-api.circle.com", "api-v2.0xbow.io", "api-dev.0xbow.io", "ethereum-rpc.publicnode.com",
    "relayer-v2-prod-149184580131.us-east1.run.app", "relayer-v2-staging-149184580131.us-east1.run.app", "gateway.pinata.cloud",
];
const TERMS_OPS: &[&str] = &[
    "newPhrase", "create", "import", "open", "unlock", "sync", "quote", "send", "faucet",
    "exportViewingKey", "privateSwapQuote", "privateSwapExecute", "fundAiQuote", "fundAiExecute",
    "hardwareDerive", "hardwareSignTx", "sweepEphemeral", "prewarmArtifacts",
    "allowanceScan", "allowanceRevokeBroadcast", "eip1559SignAndBroadcast", "safeState", "safeTxExecute", "defiReadState",
    "privacyPoolsPrewarm", "privacyPoolsSync", "privacyPoolsPrepare", "privacyPoolsExecute", "privacyPoolsReconcile",
];

// --- Network Config, Dev Gate, SecurityProfile Policy & Sidecar SHA-256 Verifier ---
#[derive(Debug, Clone)]
pub struct ShieldedWalletNetworkConfig { pub network_json: Value, pub allowed_hosts: HashSet<String>, pub test_chain_port: Option<u16>, pub state_suffix: String }

fn build_network_config(net: ShieldedWalletNetwork, test_chain_file: &Path) -> Result<ShieldedWalletNetworkConfig, AppError> {
    if let Some(host) = net.rpc_host() {
        let cid = net.raw_id();
        let mut hosts: HashSet<String> = COMMON_ALLOWED_SERVICES.iter().map(|&h| h.into()).collect();
        hosts.insert(host.into());
        return Ok(ShieldedWalletNetworkConfig { network_json: json!({ "chainID": cid, "rpc": format!("https://{host}") }), allowed_hosts: hosts, test_chain_port: None, state_suffix: format!("-{cid}") });
    }
    let bad = || AppError::Storage("Cloak couldn’t read the test chain’s details.".into());
    let raw = fs::read(test_chain_file).map_err(|e| if e.kind() == io::ErrorKind::NotFound { AppError::InvalidInput("Start the test chain first.".into()) } else { bad() })?;
    let parsed: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
    let chain_id = parsed.get("chainID").and_then(Value::as_u64).filter(|&id| id == 31_337).ok_or_else(bad)?;
    let rpc = parsed.get("rpc").and_then(Value::as_str).ok_or_else(bad)?;
    let instance = parsed.get("instance").and_then(Value::as_str).filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(bad)?;
    let port = rpc.strip_prefix("http://127.0.0.1:").and_then(|s| s.split('/').next()?.parse().ok()).ok_or_else(bad)?;
    Ok(ShieldedWalletNetworkConfig { network_json: json!({ "chainID": chain_id, "rpc": rpc, "testChain": parsed }), allowed_hosts: HashSet::from(["raw.githubusercontent.com".into()]), test_chain_port: Some(port), state_suffix: format!("-{chain_id}-{instance}") })
}

camel_enum!(pub enum TransportModeDto { Offline, Tor, TorRequiredUnavailable, DirectDegraded });
camel_struct!(pub struct ShieldedWalletDevStatusDto {
    pub enabled: bool, pub dev_toggle_available: bool, pub gate_source: String,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>,
});

fn env_truthy(val: &str) -> bool { matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on") }
/// Compile-time-only dev gate (never reads runtime `std::env::var` in release builds).
pub fn compile_or_env_dev_flag() -> Option<&'static str> {
    if option_env!("CLOAK_SHIELDED_WALLET_DEV").is_some_and(env_truthy) { Some("compile-flag") } else { None }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalletNetworkPolicy { Offline, TorSocks5(SocketAddr), DirectDegraded }
impl WalletNetworkPolicy {
    pub fn transport_mode(self) -> TransportModeDto { match self { Self::Offline => TransportModeDto::Offline, Self::TorSocks5(_) => TransportModeDto::Tor, Self::DirectDegraded => TransportModeDto::DirectDegraded } }
}
pub(crate) fn effective_wallet_profile(cfg: &cloak_core::CloakConfig) -> CoreSecurityProfile {
    cfg.effective_security_profile()
}
pub fn resolve_network_policy(profile: CoreSecurityProfile, token_tor: bool, tor_socks: Option<SocketAddr>) -> Result<WalletNetworkPolicy, AppError> {
    match profile {
        CoreSecurityProfile::LocalOnly => Ok(WalletNetworkPolicy::Offline),
        CoreSecurityProfile::AnonCloud => tor_socks.map(WalletNetworkPolicy::TorSocks5).ok_or_else(|| AppError::SecurityProfileBlocked("Anon Private Cloud requires Tor to be running before Cloak Private Funds can connect.".into())),
        CoreSecurityProfile::PrivateCloud => match tor_socks {
            Some(addr) => Ok(WalletNetworkPolicy::TorSocks5(addr)),
            None if token_tor => Err(AppError::SecurityProfileBlocked("Tor routing is required by your Firewall settings, but Tor is not running. Start Tor in Private Cloud first.".into())),
            None => Ok(WalletNetworkPolicy::DirectDegraded),
        },
    }
}
/// Zcash funds transport parity with macOS `ShieldedWalletTransportPolicy`:
/// `PrivateCloud` defaults to Tor-required (`zcash_allow_direct_without_tor == false`) and NEVER silently degrades to Direct.
pub fn resolve_zcash_network_policy(profile: CoreSecurityProfile, zcash_allow_direct_without_tor: bool, tor_socks: Option<SocketAddr>) -> Result<WalletNetworkPolicy, AppError> {
    match profile {
        CoreSecurityProfile::LocalOnly => Ok(WalletNetworkPolicy::Offline),
        CoreSecurityProfile::AnonCloud => tor_socks.map(WalletNetworkPolicy::TorSocks5).ok_or_else(|| AppError::SecurityProfileBlocked("Anon only requires Tor to be running before Cloak Zcash Private Funds can connect.".into())),
        CoreSecurityProfile::PrivateCloud if zcash_allow_direct_without_tor => Ok(WalletNetworkPolicy::DirectDegraded),
        CoreSecurityProfile::PrivateCloud => tor_socks.map(WalletNetworkPolicy::TorSocks5).ok_or_else(|| AppError::SecurityProfileBlocked("Tor is required by default for Zcash Private Funds. Start Tor first, or explicitly opt into Direct mode.".into())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSidecar { pub path: PathBuf, pub sha256_hex: String }

pub(crate) fn locate_bundled_sidecar(env_var: &str, names: &[String], dev_bin: &str) -> Option<PathBuf> {
    if let Ok(custom) = std::env::var(env_var) { let p = PathBuf::from(custom.trim()); if p.is_file() { return Some(p); } }
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() && let Some(d) = exe.parent() {
        dirs.extend([d.to_path_buf(), d.join("binaries"), d.join("..").join("Resources").join("binaries")]);
        #[cfg(target_os = "linux")]
        dirs.extend(["../lib/Regents Cloak/binaries", "../lib/regents-cloak/binaries", "../lib/Regents Cloak", "../lib/regents-cloak"].map(|r| d.join(r)));
    }
    #[cfg(target_os = "linux")]
    dirs.extend(["/usr/lib/Regents Cloak/binaries", "/usr/lib/regents-cloak/binaries"].map(PathBuf::from));
    if let Some(found) = dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file()) { return Some(found); }
    for mut dir in [std::env::current_dir().ok(), std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))].into_iter().flatten() {
        for _ in 0..6 {
            let s = dir.join("windows/src-tauri/target/cloud-binaries").join(dev_bin);
            if s.is_file() { return Some(s); }
            if !dir.pop() { break; }
        }
    }
    None
}
pub fn locate_wallet_sidecar() -> Option<PathBuf> {
    let triple = if cfg!(all(target_os = "windows", target_arch = "x86_64")) { "x86_64-pc-windows-msvc" }
        else if cfg!(all(target_os = "windows", target_arch = "aarch64")) { "aarch64-pc-windows-msvc" }
        else if cfg!(all(target_os = "macos", target_arch = "aarch64")) { "aarch64-apple-darwin" }
        else if cfg!(all(target_os = "macos", target_arch = "x86_64")) { "x86_64-apple-darwin" }
        else if cfg!(all(target_os = "linux", target_arch = "aarch64")) { "aarch64-unknown-linux-gnu" }
        else { "x86_64-unknown-linux-gnu" };
    let bin = if cfg!(windows) { "cloak-wallet.exe" } else { "cloak-wallet" };
    let names = [if cfg!(windows) { format!("cloak-wallet-{triple}.exe") } else { format!("cloak-wallet-{triple}") }, bin.into()];
    locate_bundled_sidecar("CLOAK_WALLET_BIN", &names, bin)
}

pub(crate) fn valid_sha256(raw: &str) -> Option<String> { let s = raw.trim(); (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase()) }
fn parse_checksum_manifest(contents: &str, file_name: &str) -> Option<String> {
    contents.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = valid_sha256(parts.next()?)?;
        match parts.next() {
            None => Some(hash),
            Some(entry) => {
                let c = entry.trim_start_matches('*');
                let base = Path::new(c).file_name().and_then(|n| n.to_str()).unwrap_or(c);
                (base.eq_ignore_ascii_case(file_name) || base.eq_ignore_ascii_case("cloak-wallet.exe") || base.eq_ignore_ascii_case("cloak-wallet")).then_some(hash)
            }
        }
    })
}
fn expected_sha256_for_sidecar(path: &Path, allow_env: bool) -> Option<String> {
    crate::pins::expected_sha256(crate::pins::PINS, crate::pins::WALLET).and_then(valid_sha256)
        .or_else(|| option_env!("CLOAK_WALLET_SHA256").and_then(valid_sha256))
        .or_else(|| allow_env.then(|| std::env::var("CLOAK_SHIELDED_WALLET_SHA256").ok().and_then(|e| valid_sha256(&e))).flatten())
        .or_else(|| {
            let (name, parent) = (path.file_name()?.to_str()?, path.parent()?);
            ["cloak-wallet.sha256", "sidecar-checksums.sha256"].into_iter().find_map(|m| {
                let mp = parent.join(m);
                fs::symlink_metadata(&mp).is_ok_and(|md| !md.file_type().is_symlink() && md.is_file()).then(|| fs::read_to_string(&mp).ok().and_then(|c| parse_checksum_manifest(&c, name))).flatten()
            })
        })
}
pub(crate) fn verify_pinned_sidecar_binary(path: &Path, expected_hex: Option<&str>, name: &str) -> Result<String, AppError> {
    let meta = fs::symlink_metadata(path).map_err(|_| AppError::Runtime(format!("{name} sidecar binary was not found on disk.")))?;
    if meta.file_type().is_symlink() || !meta.is_file() { return Err(AppError::Runtime(format!("Refusing to launch {name}: binary path is not a regular file."))); }
    let expected = expected_hex.and_then(valid_sha256).ok_or_else(|| AppError::Runtime(format!("Refusing to launch {name}: missing SHA-256 verification digest.")))?;
    let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let key = (path.to_path_buf(), meta.len(), mtime_ns);
    type HashCache = Mutex<HashMap<(PathBuf, u64, u128), String>>;
    static HASH_CACHE: OnceLock<HashCache> = OnceLock::new();
    let cache = HASH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let actual = if let Some(hit) = cache.lock().ok().and_then(|g| g.get(&key).cloned()) { hit } else {
        let h = sha256_file_hex(path).map_err(|_| AppError::Runtime(format!("Could not read {name} binary for integrity check.")))?;
        if let Ok(mut g) = cache.lock() { if g.len() > 8 { g.clear(); } g.insert(key, h.clone()); }
        h
    };
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) { return Err(AppError::Runtime(format!("Refusing to launch {name}: SHA-256 integrity verification failed."))); }
    Ok(actual)
}
pub fn verify_sidecar_sha256(path: &Path, expected_hex: Option<&str>) -> Result<VerifiedSidecar, AppError> {
    Ok(VerifiedSidecar { path: path.to_path_buf(), sha256_hex: verify_pinned_sidecar_binary(path, expected_hex, "cloak-wallet")? })
}

// --- Loopback Host-Allowlist Tunnel (HTTP CONNECT -> Tor SOCKS5 / Direct) ---
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelUpstream { TorSocks5(SocketAddr), Direct }
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TunnelEndpoint { pub host: String, pub port: u16 }
impl TunnelEndpoint {
    pub fn new(host: impl Into<String>, port: u16) -> Self { Self { host: host.into().trim().to_ascii_lowercase(), port } }
    pub fn is_valid_tls_port(port: u16) -> bool { port == 443 || port == 9067 || port >= 1024 }
}
pub struct ShieldedWalletTunnel { port: u16, shutdown_tx: watch::Sender<bool> }
impl ShieldedWalletTunnel {
    pub async fn start(allowed_hosts: HashSet<String>, upstream: TunnelUpstream) -> Result<Self, AppError> {
        Self::start_endpoints(allowed_hosts.into_iter().map(|h| TunnelEndpoint::new(h, 443)).collect(), upstream).await
    }
    pub async fn start_endpoints(allowed_endpoints: HashSet<TunnelEndpoint>, upstream: TunnelUpstream) -> Result<Self, AppError> {
        let normalized: Arc<HashSet<TunnelEndpoint>> = Arc::new(
            allowed_endpoints.into_iter().map(|e| TunnelEndpoint::new(e.host, e.port))
                .filter(|e| is_valid_domain_host(&e.host) && TunnelEndpoint::is_valid_tls_port(e.port)).collect(),
        );
        let allowed_ports: Arc<HashSet<u16>> = Arc::new(normalized.iter().map(|e| e.port).collect());
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await.map_err(|_| AppError::Runtime("Cloak couldn’t open a loopback connection for the wallet. Try again.".into()))?;
        let port = listener.local_addr().map_err(|_| AppError::Runtime("Could not read wallet tunnel port.".into()))?.port();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => if *shutdown_rx.borrow() { break; },
                    accepted = listener.accept() => match accepted {
                        Ok((client, peer)) if peer.ip().is_loopback() => { let (eps, ports) = (Arc::clone(&normalized), Arc::clone(&allowed_ports)); tokio::spawn(async move { handle_tunnel_client(client, eps, ports, upstream).await; }); }
                        Ok((client, _)) => drop(client),
                        Err(_) => break,
                    }
                }
            }
        });
        Ok(Self { port, shutdown_tx })
    }
    pub fn port(&self) -> u16 { self.port }
    pub fn shutdown_handle(&self) -> watch::Sender<bool> { self.shutdown_tx.clone() }
    pub fn stop(&self) { let _ = self.shutdown_tx.send(true); }
}
impl Drop for ShieldedWalletTunnel { fn drop(&mut self) { self.stop(); } }

fn sanitize_tag(raw: &str, max: usize) -> String { raw.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(max).collect() }
fn io_err(kind: io::ErrorKind, msg: impl Into<String>) -> io::Error { io::Error::new(kind, msg.into()) }
async fn with_timeout<T>(secs: u64, msg: &str, fut: impl Future<Output = io::Result<T>>) -> io::Result<T> { tokio::time::timeout(Duration::from_secs(secs), fut).await.map_err(|_| io_err(io::ErrorKind::TimedOut, msg))? }
async fn read_exact_to(s: &mut TcpStream, buf: &mut [u8], secs: u64, msg: &str) -> io::Result<()> { with_timeout(secs, msg, async { s.read_exact(buf).await.map(|_| ()) }).await }
async fn socks_exchange(s: &mut TcpStream, send: &[u8], recv: &mut [u8], secs: u64, msg: &str) -> io::Result<()> { s.write_all(send).await?; read_exact_to(s, recv, secs, msg).await }
pub(crate) fn is_valid_domain_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && host.parse::<IpAddr>().is_err()
        && host.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest { pub host: String, pub port: u16, pub circuit_tag: Option<String> }
#[cfg(test)]
pub fn parse_connect_request(head: &[u8]) -> Option<ConnectRequest> { parse_connect_request_with_ports(head, &HashSet::from([443])) }
pub fn parse_connect_request_with_ports(head: &[u8], allowed_ports: &HashSet<u16>) -> Option<ConnectRequest> {
    let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, authority, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || method != "CONNECT" || version != "HTTP/1.1" { return None; }
    let (host_raw, port_raw) = authority.rsplit_once(':')?;
    let port: u16 = port_raw.parse().ok()?;
    let host = host_raw.to_ascii_lowercase();
    if port == 0 || !allowed_ports.contains(&port) || !is_valid_domain_host(&host) { return None; }
    let circuit_tag = lines.find_map(|line| {
        let (name, val) = line.split_once(':')?;
        let t = name.trim().eq_ignore_ascii_case("proxy-authorization").then(|| val.trim())?;
        let rest = t.get(..6).filter(|p| p.eq_ignore_ascii_case("basic ")).map(|_| t[6..].trim())?;
        let decoded = BASE64.decode(rest).ok()?;
        let creds = std::str::from_utf8(&decoded).ok()?;
        let s = sanitize_tag(creds.split_once(':').map_or(creds, |(u, _)| u), 96);
        (!s.is_empty()).then_some(s)
    });
    Some(ConnectRequest { host, port, circuit_tag })
}
fn isolation_credentials(circuit_tag: Option<&str>) -> (String, String) {
    let mut nonce = [0u8; 16]; rand::rngs::OsRng.fill_bytes(&mut nonce);
    let hex_nonce = hex::encode(nonce);
    let san = sanitize_tag(circuit_tag.unwrap_or("cloak"), 40);
    (format!("sw-{}-{}", if san.is_empty() { "cloak" } else { &san }, &hex_nonce[..16]), hex_nonce[16..].into())
}
async fn handle_tunnel_client(mut client: TcpStream, allowed_endpoints: Arc<HashSet<TunnelEndpoint>>, allowed_ports: Arc<HashSet<u16>>, upstream_mode: TunnelUpstream) {
    let (mut buf, mut chunk) = (Vec::with_capacity(1024), [0u8; 1024]);
    let head_end = loop {
        if buf.len() >= TUNNEL_HEAD_LIMIT { let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await; return; }
        match tokio::time::timeout(Duration::from_secs(10), client.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => { buf.extend_from_slice(&chunk[..n.min(TUNNEL_HEAD_LIMIT - buf.len())]); if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos; } }
            _ => return,
        }
    };
    let Some(req) = parse_connect_request_with_ports(&buf[..head_end], &allowed_ports)
        .filter(|r| allowed_endpoints.contains(&TunnelEndpoint { host: r.host.clone(), port: r.port })) else {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await; return;
    };
    let upstream_res = match upstream_mode {
        TunnelUpstream::TorSocks5(socks) => dial_socks5_domain(socks, &req.host, req.port, req.circuit_tag.as_deref()).await,
        TunnelUpstream::Direct => with_timeout(20, "upstream dial timeout", TcpStream::connect((req.host.as_str(), req.port))).await,
    };
    let Ok(mut upstream) = upstream_res else { let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await; return; };
    if client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.is_err() { return; }
    let early = &buf[(head_end + 4)..];
    if !early.is_empty() && upstream.write_all(early).await.is_err() { return; }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}
async fn dial_socks5_domain(socks_addr: SocketAddr, host: &str, port: u16, circuit_tag: Option<&str>) -> io::Result<TcpStream> {
    let hb = host.as_bytes();
    if hb.is_empty() || hb.len() > 255 { return Err(io_err(io::ErrorKind::InvalidInput, "invalid SOCKS5 hostname length")); }
    let mut s = with_timeout(15, "Tor SOCKS5 connect timeout", TcpStream::connect(socks_addr)).await?;
    let mut resp = [0u8; 2];
    socks_exchange(&mut s, &[0x05, 0x01, 0x02], &mut resp, 15, "Tor SOCKS5 greeting timeout").await?;
    if resp != [0x05, 0x02] { return Err(io_err(io::ErrorKind::PermissionDenied, "Tor SOCKS5 proxy rejected IsolateSOCKSAuth authentication method")); }
    let (user, pass) = isolation_credentials(circuit_tag);
    socks_exchange(&mut s, &[&[0x01, user.len() as u8], user.as_bytes(), &[pass.len() as u8], pass.as_bytes()].concat(), &mut resp, 15, "Tor SOCKS5 auth timeout").await?;
    if resp != [0x01, 0x00] { return Err(io_err(io::ErrorKind::PermissionDenied, "Tor SOCKS5 proxy rejected isolation credentials")); }
    let mut hdr = [0u8; 4];
    socks_exchange(&mut s, &[&[0x05, 0x01, 0x00, 0x03, hb.len() as u8], hb, &port.to_be_bytes()].concat(), &mut hdr, 30, "Tor SOCKS5 connect reply timeout").await?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 { return Err(io_err(io::ErrorKind::ConnectionRefused, format!("Tor SOCKS5 connect failed (code 0x{:02x})", hdr[1]))); }
    let drain_len = match hdr[3] {
        0x01 => 6, 0x04 => 18,
        0x03 => { let mut len = [0u8; 1]; read_exact_to(&mut s, &mut len, 15, "Tor SOCKS5 bound domain length timeout").await?; (len[0] as usize) + 2 }
        _ => return Err(io_err(io::ErrorKind::InvalidData, "invalid SOCKS5 bound address type")),
    };
    read_exact_to(&mut s, &mut vec![0u8; drain_len], 15, "Tor SOCKS5 bound address timeout").await?;
    Ok(s)
}

// --- Core Protocol Types & Direct Phase 2 Value Normalizers ---
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ShieldedAction { Deposit { token: Option<String>, amount: String }, Send { token: Option<String>, amount: String, to: String }, Withdraw { token: Option<String>, amount: String, to: String } }
impl ShieldedAction {
    fn parts(&self) -> (u8, Option<&str>, &str, Option<&str>) {
        match self { Self::Deposit { token, amount } => (0, token.as_deref(), amount, None), Self::Send { token, amount, to } => (1, token.as_deref(), amount, Some(to)), Self::Withdraw { token, amount, to } => (2, token.as_deref(), amount, Some(to)) }
    }
    pub fn matches(&self, other: &Self) -> bool {
        let eq = |a: Option<&str>, b: Option<&str>| match (a, b) { (None, None) => true, (Some(x), Some(y)) => x.eq_ignore_ascii_case(y), _ => false };
        let ((k1, t1, a1, to1), (k2, t2, a2, to2)) = (self.parts(), other.parts());
        k1 == k2 && a1 == a2 && eq(t1, t2) && eq(to1, to2)
    }
}
camel_struct!(pub struct ShieldedOpenedDto {
    #[serde(rename = "walletID", alias = "walletId")] pub wallet_id: String, pub private_address: String, pub public_address: Option<String>,
    pub can_send: bool, pub snapshot: Option<Value>, #[serde(default, alias = "syncedBlock", alias = "synced_block")] pub synced_checkpoint_block: Option<u64>,
    #[serde(default)] pub poi_posture: Option<String>, #[serde(default)] pub artifacts: Option<Value>,
});
camel_struct!(pub struct ShieldedWalletStatusDto {
    pub dev_enabled: bool, pub has_wallet: bool, #[serde(with = "network_name_serde")] pub network: ShieldedWalletNetwork,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>, pub is_open: bool, pub opened: Option<ShieldedOpenedDto>,
    pub snapshot: Option<Value>, pub saved_at: Option<String>, pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub locked: bool, pub lock_reason: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub secret_backing: Option<crate::contract::SecretBackingDto>,
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShieldedProgressEventDto { Block { block: u64, target: u64 }, Step { step: String }, Artifact { circuit: String, done: u32, total: u32 }, Locked { reason: String } }
camel_struct!(pub struct ShieldedQuoteHandleDto { pub quote_id: String, pub quote: Value });
camel_struct!(pub struct ShieldedActivityEntryDto {
    pub id: String, pub timestamp: String, pub kind: String, #[serde(default)] pub token: Option<String>, pub symbol: String, pub decimals: u8,
    pub amount_units: String, #[serde(default)] pub fee_units: Option<String>, #[serde(default)] pub counterparty: Option<String>,
    #[serde(default)] pub tx_hash: Option<String>, #[serde(default)] pub block_number: Option<u64>, pub status: String, #[serde(default)] pub memo: Option<String>,
});

fn v_get<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> { keys.iter().find_map(|k| v.get(*k)).filter(|x| !x.is_null()) }
fn v_str(v: &Value, keys: &[&str]) -> Option<String> { v_get(v, keys).and_then(Value::as_str).map(str::to_string).filter(|s| !s.trim().is_empty()) }
fn v_u64(v: &Value, keys: &[&str]) -> Option<u64> { v_get(v, keys).and_then(|x| x.as_u64().or_else(|| x.as_i64().and_then(|n| u64::try_from(n).ok()))) }
fn v_i64(v: &Value, keys: &[&str]) -> Option<i64> { v_get(v, keys).and_then(Value::as_i64) }
fn v_units(v: &Value, ukeys: &[&str], dkeys: &[&str], dec: u8) -> Option<String> { v_str(v, ukeys).or_else(|| v_str(v, dkeys).map(|d| decimal_to_units(&d, dec))) }
fn arr_items<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> { v.get(k).and_then(Value::as_array).into_iter().flatten() }
fn list_status(empty: bool) -> &'static str { if empty { "empty" } else { "available" } }
fn unix_to_rfc3339(ts: i64) -> Option<String> { (ts > 0).then(|| chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())).flatten() }
fn decimal_to_units(decimal: &str, decimals: u8) -> String {
    let t = decimal.trim().trim_start_matches('+');
    if t.is_empty() || t.starts_with('-') { return "0".into(); }
    let (w, f) = t.split_once('.').unwrap_or((t, ""));
    let whole: String = w.chars().filter(char::is_ascii_digit).collect();
    let frac: String = f.chars().filter(char::is_ascii_digit).chain(std::iter::repeat('0')).take(usize::from(decimals)).collect();
    let combined = format!("{}{frac}", if whole.is_empty() { "0" } else { &whole });
    let s = combined.trim_start_matches('0');
    if s.is_empty() { "0".into() } else { s.into() }
}
fn resolve_sym_dec(v: &Value) -> (String, u8) {
    let sym = v_str(v, &["symbol", "tokenSymbol", "token_symbol"]).unwrap_or_else(|| "ETH".into());
    let dec = v_u64(v, &["decimals"]).and_then(|d| u8::try_from(d).ok()).unwrap_or_else(|| match sym.trim().to_ascii_uppercase().as_str() { "USDC" | "USDT" | "USDC.E" => 6, "WBTC" => 8, _ => 18 });
    (sym, dec)
}
fn empty_pool_stats(net: ShieldedWalletNetwork) -> Value {
    json!({ "network": net.network_name(), "asOfBlock": null, "updatedAt": null, "isStale": false, "staleReason": null, "buckets": [], "totalShieldedEvents": 0, "disclaimer": POOL_DISCLAIMER })
}

fn normalize_pool_stats(p: &Value, network: ShieldedWalletNetwork) -> Value {
    let buckets: Vec<Value> = arr_items(p, "buckets").map(|b| {
        let (symbol, decimals) = resolve_sym_dec(b);
        let disp = v_str(b, &["bucketAmountDecimal", "bucket_amount_decimal"]).unwrap_or_else(|| "0".into());
        json!({ "token": v_str(b, &["token"]), "symbol": symbol, "label": v_str(b, &["label"]).unwrap_or_else(|| format!("{disp} {symbol}")), "amountUnits": v_str(b, &["amountUnits", "amount_units"]).unwrap_or_else(|| decimal_to_units(&disp, decimals)), "decimals": decimals, "depositCount": v_u64(b, &["depositCount", "deposit_count"]).unwrap_or(0), "withdrawCount": v_u64(b, &["withdrawCount", "withdraw_count", "exitCount", "exit_count"]).unwrap_or(0), "recent24hCount": v_u64(b, &["recent24hCount", "recent_24h_count"]).unwrap_or(0) })
    }).collect();
    let as_of_unix = v_i64(p, &["asOfUnix", "as_of_unix"]);
    let is_stale = v_get(p, &["isStale", "is_stale"]).and_then(Value::as_bool).unwrap_or_else(|| matches!((as_of_unix, v_i64(p, &["staleAfterSeconds", "stale_after_seconds"])), (Some(a), Some(s)) if s > 0 && chrono::Utc::now().timestamp().saturating_sub(a) > s));
    let total = v_u64(p, &["totalShieldedEvents", "total_shielded_events"]).unwrap_or_else(|| buckets.iter().map(|b| b["depositCount"].as_u64().unwrap_or(0).saturating_add(b["withdrawCount"].as_u64().unwrap_or(0))).sum());
    let token_stats = v_get(p, &["tokenStats", "token_stats", "tokens"]).cloned();
    let has_tokens = token_stats.as_ref().and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    json!({
        "status": list_status(buckets.is_empty() && !has_tokens), "reason": null, "network": network.network_name(), "asOfBlock": v_u64(p, &["asOfBlock", "as_of_block"]),
        "updatedAt": v_str(p, &["updatedAt", "updated_at"]).or_else(|| as_of_unix.and_then(unix_to_rfc3339)), "isStale": is_stale,
        "staleReason": v_str(p, &["staleReason", "stale_reason"]), "buckets": buckets, "totalShieldedEvents": total,
        "disclaimer": v_str(p, &["disclaimer"]).unwrap_or_else(|| POOL_DISCLAIMER.into()), "protocol": v_str(p, &["protocol"]),
        "tokenStats": token_stats, "aspApprovedLeafCount": v_u64(p, &["aspApprovedLeafCount", "asp_approved_leaf_count"]),
    })
}

fn normalize_notes(p: &Value) -> Value {
    let notes: Vec<Value> = arr_items(p, "notes").filter_map(|n| {
        let id = v_str(n, &["id"])?;
        let (symbol, decimals) = resolve_sym_dec(n);
        let (mut unlocks_at, mut tx_hash) = (v_str(n, &["unlocksAt", "unlocks_at"]), v_str(n, &["txHash", "tx_hash"]));
        let legacy = || match v_str(n, &["lockState", "lock_state"]).as_deref() { Some("poiStandby" | "poi_standby") => "poiStandby", Some("inFlightBroadcast" | "in_flight_broadcast") => "inFlightBroadcast", Some("unconfirmedBlock" | "unconfirmed_block") => "unconfirmedBlock", _ => "spendable" };
        let (lock_state, lock_reason) = match v_get(n, &["lockReason", "lock_reason"]) {
            Some(lr) if lr.is_object() => match lr.get("kind").and_then(Value::as_str).unwrap_or("") {
                "spent" => return None,
                "spendable" => ("spendable", "Cleared Private Proof of Innocence standby and ready to spend.".into()),
                "poiStandby" => {
                    if unlocks_at.is_none() { unlocks_at = v_i64(lr, &["standbyEndsAtUnix", "standby_ends_at_unix"]).and_then(unix_to_rfc3339); }
                    ("poiStandby", format!("Waiting for Private Proof of Innocence standby window ({} min remaining).", (v_i64(lr, &["remainingSeconds", "remaining_seconds"]).unwrap_or(0).max(0) + 59) / 60))
                }
                "inFlightBroadcast" => { if tx_hash.is_none() { tx_hash = v_str(lr, &["txRef", "tx_ref"]); } ("inFlightBroadcast", "Broadcast in flight; awaiting inclusion on-chain.".into()) }
                "unconfirmedBlock" => ("unconfirmedBlock", format!("Awaiting block confirmations ({}/{}).", v_i64(lr, &["confirmations"]).unwrap_or(0), v_i64(lr, &["required"]).unwrap_or(0))),
                _ => (legacy(), "Spendable".into()),
            },
            Some(Value::String(text)) => (legacy(), text.clone()),
            _ => (legacy(), "Spendable".into()),
        };
        Some(json!({ "id": id, "token": v_str(n, &["token"]).unwrap_or_else(|| symbol.clone()), "symbol": symbol, "decimals": decimals, "amountUnits": v_units(n, &["amountUnits", "amount_units"], &["amountDecimal", "amount_decimal"], decimals).unwrap_or_else(|| "0".into()), "lockState": lock_state, "lockReason": lock_reason, "unlocksAt": unlocks_at, "blockNumber": v_u64(n, &["blockNumber", "block_number"]), "commitmentShort": v_str(n, &["commitmentShort", "commitment_short", "commitmentPrefix", "commitment_prefix"]), "txHash": tx_hash }))
    }).collect();
    json!({ "status": list_status(notes.is_empty()), "reason": null, "asOfBlock": v_u64(p, &["asOfBlock", "as_of_block"]), "notes": notes })
}

fn normalize_activity(p: &Value) -> Value {
    let entries: Vec<Value> = arr_items(p, "entries").filter_map(|e| {
        let (id, raw_kind, status) = (v_str(e, &["id"])?, v_str(e, &["kind"])?, v_str(e, &["status"])?);
        let kind = match raw_kind.as_str() { "shield" => "deposit".into(), "privateTransfer" | "private_transfer" => "send".into(), "unshield" => "withdraw".into(), _ => raw_kind };
        let (symbol, decimals) = resolve_sym_dec(e);
        Some(json!({ "id": id, "timestamp": v_str(e, &["timestamp"]).or_else(|| v_i64(e, &["timestampUnix", "timestamp_unix"]).and_then(unix_to_rfc3339)).unwrap_or_default(), "kind": kind, "token": v_str(e, &["token"]), "symbol": symbol, "decimals": decimals, "amountUnits": v_units(e, &["amountUnits", "amount_units"], &["amountDecimal", "amount_decimal"], decimals).unwrap_or_else(|| "0".into()), "feeUnits": v_units(e, &["feeUnits", "fee_units"], &["feeDecimal", "fee_decimal"], decimals), "counterparty": v_str(e, &["counterparty", "counterpartyLabel", "counterparty_label"]), "txHash": v_str(e, &["txHash", "tx_hash"]), "blockNumber": v_u64(e, &["blockNumber", "block_number"]), "status": status, "memo": v_str(e, &["memo"]).or_else(|| v_str(e, &["broadcastMode", "broadcast_mode"]).map(|m| format!("Broadcast: {m}"))) }))
    }).collect();
    json!({ "status": list_status(entries.is_empty()), "reason": null, "entries": entries })
}

// --- Engine Transport Seam & Deep JSON-RPC Client ---
#[derive(Debug, Clone)]
pub struct EngineFailure { pub code: String, pub message: String }
impl std::fmt::Display for EngineFailure { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{} ({})", self.message, self.code) } }
pub enum EngineCallError { Failure(EngineFailure), Transport(String) }
impl From<EngineCallError> for AppError { fn from(v: EngineCallError) -> Self { match v { EngineCallError::Failure(f) => AppError::Runtime(f.message), EngineCallError::Transport(m) => AppError::Runtime(m) } } }
pub type ProgressSink = dyn Fn(ShieldedProgressEventDto) + Send + Sync;
pub trait WalletEngineTransport: Send {
    fn request(&mut self, request_line: Zeroizing<Vec<u8>>, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError>;
    fn is_alive(&mut self) -> bool;
    fn stop(&mut self);
    fn child_pid(&self) -> Option<u32> { None }
    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { None }
}

fn build_sidecar_proxy_env(tunnel_port: Option<u16>, test_chain_port: Option<u16>, artifact_port: u16, tor_active: bool) -> Vec<(&'static str, String)> {
    let mut bypass = Vec::with_capacity(4);
    if let Some(p) = test_chain_port { bypass.extend([format!("127.0.0.1:{p}"), format!("localhost:{p}")]); }
    bypass.extend([format!("127.0.0.1:{artifact_port}"), format!("localhost:{artifact_port}")]);
    let no_proxy = bypass.join(",");
    let mut env = vec![
        ("CLOAK_WALLET_ARTIFACT_PORT", artifact_port.to_string()),
        ("CLOAK_WALLET_NO_PROXY", no_proxy.clone()),
        ("NO_PROXY", no_proxy),
        ("CLOAK_WALLET_TOR_ACTIVE", if tor_active { "1" } else { "0" }.into()),
    ];
    if let Some(p) = tunnel_port { env.push(("HTTPS_PROXY", format!("http://127.0.0.1:{p}"))); }
    else { env.extend([("HTTPS_PROXY", "http://127.0.0.1:9".into()), ("HTTP_PROXY", "http://127.0.0.1:9".into())]); }
    env
}

pub(crate) fn spawn_managed_sidecar(#[allow(unused_mut)] mut cmd: Command, label: &str) -> Result<(Child, ChildStdin, BufReader<ChildStdout>, ProcessJobObject), AppError> {
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); if let Ok(s) = std::env::var("SYSTEMROOT") { cmd.env("SYSTEMROOT", s); } }
    let mut child = cloak_core::spawn_managed_child(cmd).map_err(|_| AppError::Runtime(format!("{label} couldn’t start.")))?;
    let job = ProcessJobObject::attach_pid(child.id()).map_err(|_| { let _ = child.kill(); let _ = child.wait(); AppError::Runtime(format!("Could not isolate {label} process.")) })?;
    let stdin = child.stdin.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime(format!("{label} couldn’t open stdin.")) })?;
    let stdout = child.stdout.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime(format!("{label} couldn’t open stdout.")) })?;
    Ok((child, stdin, BufReader::new(stdout), job))
}
pub(crate) fn stop_managed_sidecar(child: &mut Child, stdin: &mut Option<ChildStdin>, job: &mut ProcessJobObject, tunnel: &mut Option<ShieldedWalletTunnel>) {
    stdin.take();
    if let Some(t) = tunnel.take() { t.stop(); }
    if matches!(child.try_wait(), Ok(None)) { job.terminate_all(); let _ = child.kill(); let _ = child.wait(); }
    job.disarm();
}
pub(crate) fn spawn_sleep_idle_loop<F, Fut>(mut on_tick: F)
where F: FnMut(i64, bool) -> Fut + Send + 'static, Fut: Future<Output = ()> + Send + 'static {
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
            on_tick(now, jumped).await;
        }
    });
}

pub(crate) struct ManagedJsonLineChild { child: Child, stdin: Option<ChildStdin>, stdout: BufReader<ChildStdout>, _job: ProcessJobObject, tunnel: Option<ShieldedWalletTunnel> }
impl ManagedJsonLineChild {
    pub(crate) fn spawn(cmd: Command, label: &str, tunnel: Option<ShieldedWalletTunnel>) -> Result<Self, AppError> {
        let (child, stdin, stdout, _job) = spawn_managed_sidecar(cmd, label)?;
        Ok(Self { child, stdin: Some(stdin), stdout, _job, tunnel })
    }
    pub(crate) fn write_line(&mut self, line: Zeroizing<Vec<u8>>) -> bool {
        let ok = self.stdin.as_mut().is_some_and(|s| s.write_all(&line).is_ok() && s.write_all(b"\n").is_ok() && s.flush().is_ok());
        drop(line);
        if !ok { self.stop(); }
        ok
    }
    pub(crate) fn read_line_into(&mut self, buf: &mut Vec<u8>) -> bool {
        buf.clear();
        if matches!(self.stdout.read_until(b'\n', buf), Ok(0) | Err(_)) { self.stop(); return false; }
        while matches!(buf.last(), Some(b'\n' | b'\r')) { buf.pop(); }
        true
    }
    pub(crate) fn is_alive(&mut self) -> bool { matches!(self.child.try_wait(), Ok(None)) }
    pub(crate) fn stop(&mut self) { stop_managed_sidecar(&mut self.child, &mut self.stdin, &mut self._job, &mut self.tunnel); }
    pub(crate) fn child_pid(&self) -> Option<u32> { Some(self.child.id()) }
    pub(crate) fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { self.tunnel.as_ref().map(|t| t.shutdown_handle()) }
}
impl Drop for ManagedJsonLineChild { fn drop(&mut self) { self.stop(); } }

pub struct ChildWalletTransport(ManagedJsonLineChild);
impl ChildWalletTransport {
    pub fn spawn(verified: &VerifiedSidecar, tunnel: Option<ShieldedWalletTunnel>, test_chain_port: Option<u16>, data_dir: &Path, tor_active: bool) -> Result<Self, AppError> {
        let artifact_port = std::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|_| AppError::Runtime("Cloak couldn’t reserve a loopback artifact port for the wallet.".into()))?;
        let mut cmd = Command::new(&verified.path);
        cmd.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).env("CLOAK_APP_SUPPORT_DIR", data_dir);
        #[cfg(unix)] if let Ok(path) = std::env::var("PATH") { cmd.env("PATH", path); }
        for (k, v) in build_sidecar_proxy_env(tunnel.as_ref().map(|t| t.port()), test_chain_port, artifact_port, tor_active) { cmd.env(k, v); }
        Ok(Self(ManagedJsonLineChild::spawn(cmd, "The wallet engine", tunnel)?))
    }
}
impl WalletEngineTransport for ChildWalletTransport {
    fn request(&mut self, request_line: Zeroizing<Vec<u8>>, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError> {
        if !self.0.write_line(request_line) { return Err(EngineCallError::Transport(WALLET_STOPPED.into())); }
        let mut buf = Zeroizing::new(Vec::new());
        loop {
            if !self.0.read_line_into(&mut buf) { return Err(EngineCallError::Transport(WALLET_STOPPED.into())); }
            let parsed = parse_engine_line(&buf);
            buf.clear();
            match parsed {
                Ok(EngineLine::Progress(p)) => if let Some(sink) = on_progress { sink(p); },
                Ok(EngineLine::Ok(val)) => return Ok(val),
                Ok(EngineLine::Error(f)) => return Err(EngineCallError::Failure(f)),
                Err(msg) => { self.stop(); return Err(EngineCallError::Transport(msg)); }
            }
        }
    }
    fn is_alive(&mut self) -> bool { self.0.is_alive() }
    fn stop(&mut self) { self.0.stop(); }
    fn child_pid(&self) -> Option<u32> { self.0.child_pid() }
    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { self.0.tunnel_shutdown() }
}

enum EngineLine { Progress(ShieldedProgressEventDto), Ok(Value), Error(EngineFailure) }
fn parse_engine_line(bytes: &[u8]) -> Result<EngineLine, String> {
    let bad = || BAD_WALLET_REPLY.to_string();
    let val: Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let (key, body) = val.as_object().filter(|m| m.len() == 1).and_then(|m| m.iter().next()).ok_or_else(bad)?;
    match key.as_str() {
        "progress" => {
            if let (Some(block), Some(target)) = (body.get("block").and_then(Value::as_u64), body.get("target").and_then(Value::as_u64)) { Ok(EngineLine::Progress(ShieldedProgressEventDto::Block { block, target })) }
            else if let Some(step) = body.get("step").and_then(Value::as_str) { Ok(EngineLine::Progress(ShieldedProgressEventDto::Step { step: step.into() })) }
            else if let (Some(circuit), Some(done), Some(total)) = (body.get("circuit").and_then(Value::as_str), body.get("done").and_then(Value::as_u64), body.get("total").and_then(Value::as_u64)) { Ok(EngineLine::Progress(ShieldedProgressEventDto::Artifact { circuit: circuit.into(), done: done as u32, total: total as u32 })) }
            else { Err(bad()) }
        }
        "ok" => Ok(EngineLine::Ok(body.clone())),
        "error" => Ok(EngineLine::Error(EngineFailure { code: body.get("code").and_then(Value::as_str).ok_or_else(bad)?.into(), message: body.get("message").and_then(Value::as_str).ok_or_else(bad)?.into() })),
        _ => Err(bad()),
    }
}

pub struct ShieldedEngineClient { transport: Box<dyn WalletEngineTransport> }
impl ShieldedEngineClient {
    pub fn new(transport: Box<dyn WalletEngineTransport>) -> Self { Self { transport } }
    pub fn is_alive(&mut self) -> bool { self.transport.is_alive() }
    pub fn stop(&mut self) { self.transport.stop(); }
    pub fn child_pid(&self) -> Option<u32> { self.transport.child_pid() }
    pub fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { self.transport.tunnel_shutdown() }
    fn decode_reply<T: DeserializeOwned>(val: Value, msg: &str) -> Result<T, AppError> { serde_json::from_value(val).map_err(|_| AppError::Runtime(msg.into())) }
    fn unavailable_obj(reason: &str, extra: Value) -> Value {
        let mut map = match extra { Value::Object(m) => m, _ => serde_json::Map::new() };
        map.insert("status".into(), Value::String("unavailable".into())); map.insert("reason".into(), Value::String(reason.into()));
        Value::Object(map)
    }
    fn call_op(&mut self, op: &str, params: &Value, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError> {
        let mut body = params.as_object().cloned().unwrap_or_default();
        body.insert("op".into(), Value::String(op.into()));
        let raw = Zeroizing::new(serde_json::to_vec(&Value::Object(body)).map_err(|e| EngineCallError::Transport(e.to_string()))?);
        self.transport.request(raw, on_progress)
    }
    fn call_method<Req: Serialize, Resp: DeserializeOwned>(&mut self, ops: &[&str], req: &Req, inner: Option<&str>, err_msg: &str) -> Result<Option<Resp>, AppError> {
        let params = serde_json::to_value(req).map_err(|e| AppError::Runtime(e.to_string()))?;
        for &op in ops {
            match self.call_op(op, &params, None) {
                Ok(val) => return Ok(Some(Self::decode_reply(inner.and_then(|k| val.get(k).cloned()).unwrap_or(val), err_msg)?)),
                Err(EngineCallError::Failure(f)) if f.code == "unknown-op" || (f.code == "invalid-request" && f.message.to_ascii_lowercase().contains("unknown")) => continue,
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }
    #[allow(clippy::too_many_arguments)]
    fn call_or_unavail<Resp: DeserializeOwned>(&mut self, ops: &[&str], params: &Value, inner: Option<&str>, err: &str, unavail: &str, extra: Value, map: impl FnOnce(Resp) -> Value) -> Result<Value, AppError> {
        Ok(self.call_method(ops, params, inner, err)?.map_or_else(|| Self::unavailable_obj(unavail, extra), map))
    }

    pub fn phrase(&mut self) -> Result<Zeroizing<String>, AppError> { self.call_op("phrase", &json!({}), None)?.get("phrase").and_then(Value::as_str).map(|s| Zeroizing::new(s.into())).ok_or_else(|| AppError::Runtime(BAD_WALLET_REPLY.into())) }
    pub fn export_viewing_key(&mut self) -> Result<Zeroizing<String>, AppError> {
        let reply = self.call_op("exportViewingKey", &json!({}), None)?;
        reply.get("viewingKey").or_else(|| reply.get("viewing_key")).and_then(Value::as_str)
            .map(|s| Zeroizing::new(s.into()))
            .ok_or_else(|| AppError::Runtime(BAD_WALLET_REPLY.into()))
    }
    pub fn open(&mut self, secret_json_bytes: &[u8], network_json: &Value, state_directory: &Path) -> Result<ShieldedOpenedDto, AppError> {
        let (net_s, dir_s) = (serde_json::to_string(network_json).map_err(|_| AppError::Runtime("Could not serialize network config.".into()))?, serde_json::to_string(&state_directory.to_string_lossy().as_ref()).map_err(|_| AppError::Runtime("Could not serialize state directory.".into()))?);
        let req = Zeroizing::new([br#"{"op":"open","secret":"#.as_slice(), secret_json_bytes, br#","network":"#, net_s.as_bytes(), br#","stateDirectory":"#, dir_s.as_bytes(), b"}"].concat());
        Self::decode_reply(self.transport.request(req, None)?, BAD_WALLET_REPLY)
    }
    pub fn sync(&mut self, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> { Ok(self.call_op("sync", &json!({}), on_progress)?) }
    pub fn faucet(&mut self) -> Result<Value, AppError> { Ok(self.call_op("faucet", &json!({}), None)?) }
    pub fn quote(&mut self, action: &ShieldedAction, broadcast: Option<&Value>) -> Result<Value, AppError> {
        let body = match broadcast { Some(b) if !b.is_null() => json!({ "action": action, "broadcast": b }), _ => json!({ "action": action }) };
        let raw = self.call_op("quote", &body, None)?;
        if !Self::decode_reply::<ShieldedAction>(raw.get("action").cloned().unwrap_or(Value::Null), BAD_WALLET_REPLY)?.matches(action) { return Err(AppError::Runtime("The quote didn’t match your request. Review again.".into())); }
        Ok(raw)
    }
    pub fn send(&mut self, raw_quote: &Value, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> { Ok(self.call_op("send", &json!({ "quote": raw_quote }), on_progress)?) }
    #[cfg(test)]
    pub fn pool_stats(&mut self, net: ShieldedWalletNetwork) -> Result<Value, AppError> { self.pool_stats_with_protocol(net, None) }
    pub fn pool_stats_with_protocol(&mut self, net: ShieldedWalletNetwork, protocol: Option<&str>) -> Result<Value, AppError> {
        self.call_or_unavail::<Value>(&["poolStats", "pool_stats"], &protocol.filter(|p| !p.is_empty()).map_or_else(|| json!({}), |p| json!({ "protocol": p })), None, "The wallet returned unreadable pool stats.", "This cloak-wallet build does not expose pool_stats yet. Pool anonymity buckets will appear automatically once the Phase 2 engine RPC lands.", empty_pool_stats(net), |p| normalize_pool_stats(&p, net))
    }
    pub fn notes_and_utxos(&mut self) -> Result<Value, AppError> { self.call_or_unavail::<Value>(&["notesAndUtxos", "notes_and_utxos"], &json!({}), None, "The wallet returned unreadable notes data.", "This cloak-wallet build does not expose notes_and_utxos yet. Per-note POI lock windows will appear once the Phase 2 engine RPC lands.", json!({ "asOfBlock": null, "notes": [] }), |p| normalize_notes(&p)) }
    pub fn activity_history(&mut self) -> Result<Value, AppError> { self.call_or_unavail::<Value>(&["activityHistory", "activity_history"], &json!({}), None, "The wallet returned unreadable activity history.", "This cloak-wallet build does not expose activity_history yet. Shielded timeline entries will appear once the Phase 2 engine RPC lands.", json!({ "entries": [] }), |p| normalize_activity(&p)) }
    pub fn supported_chains(&mut self) -> Result<Value, AppError> { self.call_or_unavail::<Vec<Value>>(&["supportedChains", "supported_chains"], &json!({}), Some("chains"), "The wallet returned an unreadable supported_chains payload.", "This cloak-wallet build does not expose supported_chains yet. Showing Cloak's canonical multi-chain capability table.", json!({ "chains": fallback_supported_chains(), "isFallbackCatalog": true }), |c| json!({ "status": list_status(c.is_empty()), "reason": null, "chains": c, "isFallbackCatalog": false })) }
    pub fn ephemeral_vaults(&mut self) -> Result<Value, AppError> { self.call_or_unavail::<Vec<Value>>(&["ephemeralVaults", "ephemeral_vaults"], &json!({}), Some("vaults"), "The wallet returned an unreadable ephemeralVaults payload.", "This cloak-wallet build does not expose ephemeralVaults yet. Ephemeral funding vault inspection and 0zk-only sweeping will appear once the Phase 4B engine binary is staged.", json!({ "vaults": [] }), |v| json!({ "status": list_status(v.is_empty()), "reason": null, "vaults": v })) }
    pub fn privacy_audit(&mut self) -> Result<Value, AppError> { self.call_or_unavail::<Value>(&["privacyAudit", "privacy_audit"], &json!({}), Some("report"), "The wallet returned an unreadable privacyAudit report.", "This cloak-wallet build does not expose privacyAudit yet. Live cryptographic self-audit diagnostics will appear once the Phase 4B engine binary is staged.", json!({ "report": null }), |r| json!({ "status": "available", "reason": null, "report": r })) }
    pub fn private_ai_fund_quote(&mut self, req: &PrivateAiFundQuoteRequestDto) -> Result<Option<PrivateAiFundQuoteDto>, AppError> { self.call_method(&["privateAiFundQuote", "private_ai_fund_quote", "fundPrivateAiQuote", "fund_private_ai_quote"], req, Some("quote"), "The wallet returned an unreadable Private AI funding quote.") }
    pub fn hardware_derive_wallet(&mut self, req: &HardwareDeriveRequestDto) -> Result<Option<EngineHardwareDeriveReply>, AppError> { self.call_method(&["hardwareDeriveWallet", "hardware_derive_wallet", "hardwareDeriveSeed", "hardware_derive_seed"], req, None, "The wallet returned an unreadable hardwareDeriveWallet reply.") }
    pub fn sweep_ephemeral(&mut self, address_index: u32) -> Result<Option<Value>, AppError> { self.call_method(&["sweepEphemeral", "sweep_ephemeral"], &json!({ "addressIndex": address_index }), None, "The wallet returned an unreadable sweepEphemeral receipt.") }
    pub fn hardware_devices(&mut self, idx: u32) -> Result<Option<HardwareDevicesResponseDto>, AppError> {
        Ok(self.call_method::<_, HardwareDevicesResponseDto>(&["hardwareDevices", "hardware_devices"], &json!({ "accountIndex": idx }), None, "The wallet returned an unreadable hardwareDevices payload.")?.map(|mut d| { d.finalize_engine_defaults(idx); d }))
    }
}

// --- Redacted-by-Default Activity Export (CSV & Receipt JSON) ---
fn redact_opt(field: &Option<String>, unredacted: bool) -> Option<String> { if unredacted { field.clone() } else { field.as_ref().map(|_| "[REDACTED]".into()) } }
pub fn format_activity_csv(entries: &[ShieldedActivityEntryDto], include_unredacted: bool) -> String {
    let mut lines = Vec::with_capacity(entries.len() + 1);
    lines.push("timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo".into());
    for e in entries {
        let (cp, tx, memo) = (redact_opt(&e.counterparty, include_unredacted), redact_opt(&e.tx_hash, include_unredacted), redact_opt(&e.memo, include_unredacted));
        let (dec, blk) = (e.decimals.to_string(), e.block_number.map(|b| b.to_string()).unwrap_or_default());
        lines.push([e.timestamp.as_str(), &e.kind, &e.symbol, &e.amount_units, &dec, e.fee_units.as_deref().unwrap_or(""), &e.status, &blk, cp.as_deref().unwrap_or(""), tx.as_deref().unwrap_or(""), memo.as_deref().unwrap_or("")].into_iter().map(csv_safe_cell).collect::<Vec<_>>().join(","));
    }
    lines.join("\n") + "\n"
}
pub fn format_activity_receipt_json(entries: &[ShieldedActivityEntryDto], include_unredacted: bool) -> Result<String, AppError> {
    let sanitized: Vec<_> = entries.iter().map(|e| { let mut c = e.clone(); (c.counterparty, c.tx_hash, c.memo) = (redact_opt(&c.counterparty, include_unredacted), redact_opt(&c.tx_hash, include_unredacted), redact_opt(&c.memo, include_unredacted)); c }).collect();
    serde_json::to_string_pretty(&json!({ "schema": "regents-cloak.shielded-wallet-receipt.v1", "redacted": !include_unredacted, "exportedAt": chrono::Utc::now().to_rfc3339(), "entries": sanitized })).map_err(|e| AppError::Storage(e.to_string()))
}

// --- Managed Application State (`ShieldedWalletManager`) ---
struct LiveSession {
    client: ShieldedEngineClient, network: ShieldedWalletNetwork, transport_mode: TransportModeDto,
    opened: ShieldedOpenedDto, snapshot: Option<Value>, state_file_v2: PathBuf, state_file: PathBuf, pending_quote: Option<(String, Value)>,
    allowed_extra_hosts: HashSet<String>,
}

pub(crate) fn force_kill_pid(pid: u32) {
    if pid == 0 { return; }
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess}};
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() { let _ = TerminateProcess(h, 1); let _ = CloseHandle(h); }
    }
    #[cfg(unix)] if let Ok(p) = i32::try_from(pid) && p > 0 { unsafe { let _ = libc::kill(p, libc::SIGKILL); } }
}

pub struct ShieldedWalletManager {
    data_dir: PathBuf, vault: ShieldedWalletVault, network: Mutex<ShieldedWalletNetwork>, session: tokio::sync::Mutex<Option<LiveSession>>,
    active_child_pid: Arc<AtomicU32>, active_tunnel_shutdown: Mutex<Option<watch::Sender<bool>>>,
    clipboard: Mutex<Option<Arc<AutoClearClipboard>>>, phase3_ledger: Phase3ExecutionLedger,
    session_generation: std::sync::atomic::AtomicU64, locked_reason: Mutex<Option<String>>, last_activity_unix: std::sync::atomic::AtomicI64,
    extra_allowed_hosts: Mutex<HashSet<String>>,
}
impl ShieldedWalletManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        let saved_net = fs::read_to_string(dir.join("Shielded Wallet").join("network.txt")).ok().and_then(|s| ShieldedChainId::from_str_loose(&s)).unwrap_or(ShieldedChainId::Ethereum);
        Self { vault: ShieldedWalletVault::new(dir.clone()), phase3_ledger: Phase3ExecutionLedger::open(&dir), data_dir: dir, network: Mutex::new(saved_net), session: tokio::sync::Mutex::new(None), active_child_pid: Arc::new(AtomicU32::new(0)), active_tunnel_shutdown: Mutex::new(None), clipboard: Mutex::new(None), session_generation: std::sync::atomic::AtomicU64::new(0), locked_reason: Mutex::new(None), last_activity_unix: std::sync::atomic::AtomicI64::new(chrono::Utc::now().timestamp()), extra_allowed_hosts: Mutex::new(HashSet::new()) }
    }
    pub fn touch_activity(&self) { self.last_activity_unix.store(chrono::Utc::now().timestamp(), Ordering::Relaxed); }
    pub fn session_generation(&self) -> u64 { self.session_generation.load(Ordering::SeqCst) }
    pub fn lock_reason(&self) -> Option<String> { self.locked_reason.lock().ok().and_then(|g| g.clone()) }
    pub fn clear_lock(&self) { if let Ok(mut g) = self.locked_reason.lock() { *g = None; } self.touch_activity(); }
    pub async fn lock_session(&self, app: Option<&AppHandle>, reason: impl Into<String>) {
        let reason = reason.into();
        let has_wallet_or_live = self.active_child_pid.load(Ordering::SeqCst) != 0
            || self.session.try_lock().map_or(true, |g| g.is_some())
            || self.vault.exists().unwrap_or(false);
        if !has_wallet_or_live { return; }
        if let Ok(mut g) = self.locked_reason.lock() { *g = Some(reason.clone()); }
        // Kill hung sidecar handles BEFORE awaiting session.lock() so sleep/idle lock never deadlocks.
        self.terminate_active_handles();
        self.stop_session().await;
        if let Some(a) = app { let _ = a.emit(EVENT_SHIELDED_WALLET_PROGRESS, ShieldedProgressEventDto::Locked { reason }); }
    }
    pub fn spawn_idle_and_sleep_lock_watcher(app: AppHandle, wallet: Arc<Self>) {
        spawn_sleep_idle_loop(move |now, jumped| {
            let (app, wallet) = (app.clone(), Arc::clone(&wallet));
            async move {
                if wallet.lock_reason().is_some() || !wallet.vault.exists().unwrap_or(false) { return; }
                if jumped { wallet.lock_session(Some(&app), "Locked when this device went to sleep").await; }
                else if wallet.active_child_pid.load(Ordering::Relaxed) != 0
                    && now.saturating_sub(wallet.last_activity_unix.load(Ordering::Relaxed)) >= 3_600
                {
                    wallet
                        .lock_session(Some(&app), "Locked after 60 minutes of inactivity")
                        .await;
                }
            }
        });
    }
    fn record_active_handles(&self, client: &ShieldedEngineClient) {
        self.active_child_pid.store(client.child_pid().unwrap_or(0), Ordering::SeqCst);
        if let Ok(mut s) = self.active_tunnel_shutdown.lock() { *s = client.tunnel_shutdown(); }
    }
    fn terminate_active_handles(&self) {
        if let Ok(mut s) = self.active_tunnel_shutdown.lock() && let Some(tx) = s.take() { let _ = tx.send(true); }
        let pid = self.active_child_pid.swap(0, Ordering::SeqCst);
        if pid != 0 { force_kill_pid(pid); }
    }
    pub fn attach_clipboard(&self, app: AppHandle, guard_state: Arc<crate::clipboard_guard::ClipboardGuardState>) {
        if let Ok(mut s) = self.clipboard.lock() { *s = Some(Arc::new(AutoClearClipboard::new(Arc::new(SystemClipboardBacking::with_guard(app, guard_state)), CLIPBOARD_CLEAR_DELAY))); }
    }
    fn clipboard_guard(&self) -> Result<Arc<AutoClearClipboard>, AppError> { self.clipboard.lock().ok().and_then(|g| g.clone()).ok_or_else(|| AppError::Runtime("Clipboard guard is not initialized.".into())) }
    pub fn clear_clipboard_if_owned(&self) -> bool { self.clipboard.lock().ok().and_then(|g| g.clone()).is_some_and(|c| c.clear_now_if_owned()) }
    pub fn dev_toggle_available(&self) -> bool { false }
    pub fn is_dev_enabled(&self) -> (bool, String) { (true, "public-beta".into()) }
    pub fn current_network(&self) -> ShieldedWalletNetwork { self.network.lock().map(|g| *g).unwrap_or(ShieldedChainId::Ethereum) }
    async fn teardown_session(&self, after: impl FnOnce()) {
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        self.terminate_active_handles();
        let mut guard = self.session.lock().await;
        if let Some(mut live) = guard.take() { live.client.stop(); }
        self.terminate_active_handles();
        self.phase3_ledger.clear_pending();
        self.clear_clipboard_if_owned();
        after();
    }
    pub async fn switch_network(&self, next: ShieldedWalletNetwork) {
        self.teardown_session(|| {
            if let Ok(mut g) = self.network.lock() { *g = next; }
            if let Ok(mut h) = self.extra_allowed_hosts.lock() { h.clear(); }
            let _ = write_owner_only_atomically(&self.data_dir.join("Shielded Wallet").join("network.txt"), next.network_name().as_bytes());
        }).await;
    }
    fn probe_sidecar() -> (bool, Result<VerifiedSidecar, String>) {
        let Some(path) = locate_wallet_sidecar() else { return (false, Err(format!("{} sidecar binary is not installed in this build.", if cfg!(windows) { "cloak-wallet.exe" } else { "cloak-wallet" }))); };
        (true, verify_sidecar_sha256(&path, expected_sha256_for_sidecar(&path, compile_or_env_dev_flag().is_some() || cfg!(debug_assertions)).as_deref()).map_err(|e| e.to_string()))
    }
    fn sidecar_probe(&self) -> (bool, bool, Option<String>) { match Self::probe_sidecar() { (p, Ok(_)) => (p, true, None), (p, Err(m)) => (p, false, Some(m)) } }
    fn compute_transport_status(&self, rt: &CloakRuntime) -> (TransportModeDto, Option<SocketAddr>) {
        let (cfg, tor) = (rt.door_state.config(), rt.tor_manager.socks_addr());
        match resolve_network_policy(effective_wallet_profile(&cfg), cfg.firewall_snapshot.token_tor, tor) { Ok(p) => (p.transport_mode(), tor), Err(_) => (TransportModeDto::TorRequiredUnavailable, None) }
    }
    pub fn is_tor_active(&self, runtime: &CloakRuntime) -> bool {
        self.session.try_lock().map(|g| g.is_some()).unwrap_or_else(|_| self.active_child_pid.load(Ordering::Relaxed) != 0) && self.compute_transport_status(runtime).0 == TransportModeDto::Tor
    }
    pub fn dev_status(&self, rt: &CloakRuntime) -> ShieldedWalletDevStatusDto {
        let ((enabled, gate_source), (sidecar_present, sidecar_verified, sidecar_message), (transport_mode, tor)) = (self.is_dev_enabled(), self.sidecar_probe(), self.compute_transport_status(rt));
        ShieldedWalletDevStatusDto { enabled, dev_toggle_available: self.dev_toggle_available(), gate_source, sidecar_present, sidecar_verified, sidecar_message, transport_mode, tor_socks_addr: tor.map(|a| a.to_string()) }
    }
    pub async fn status(&self, rt: &CloakRuntime) -> Result<ShieldedWalletStatusDto, AppError> {
        let ((dev_enabled, _), (transport_mode, tor), (sidecar_present, sidecar_verified, sidecar_message)) = (self.is_dev_enabled(), self.compute_transport_status(rt), self.sidecar_probe());
        let guard = self.session.lock().await;
        let (is_open, opened, snapshot, saved_at) = match guard.as_ref() {
            Some(live) => {
                let mtime = fs::metadata(&live.state_file_v2).or_else(|_| fs::metadata(&live.state_file)).ok().and_then(|m| m.modified().ok()).or_else(|| {
                    live.state_file_v2.parent().and_then(|d| fs::read_dir(d).ok()).and_then(|rd| rd.flatten().filter(|e| matches!(e.path().extension().and_then(|s| s.to_str()), Some("state2" | "state"))).filter_map(|e| e.metadata().ok()?.modified().ok()).max())
                });
                (true, Some(live.opened.clone()), live.snapshot.clone(), mtime.map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339()))
            }
            None => (false, None, None, None),
        };
        let lock_reason = self.lock_reason();
        Ok(ShieldedWalletStatusDto { dev_enabled, has_wallet: self.vault.exists().unwrap_or(false), network: self.current_network(), transport_mode, tor_socks_addr: tor.map(|a| a.to_string()), is_open, opened, snapshot, saved_at, sidecar_present, sidecar_verified, sidecar_message, locked: lock_reason.is_some(), lock_reason, secret_backing: Some(self.vault.secret_backing_status().into()) })
    }
    pub async fn stop_session(&self) { self.teardown_session(|| {}).await; }
    pub fn stop_session_blocking(&self) {
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        self.terminate_active_handles();
        if let Ok(mut g) = self.session.try_lock() && let Some(mut live) = g.take() { live.client.stop(); }
        self.phase3_ledger.clear_pending();
        self.clear_clipboard_if_owned();
    }
    async fn spawn_engine_for_network(&self, rt: &CloakRuntime, config: Option<&ShieldedWalletNetworkConfig>, require_online: bool) -> Result<(ShieldedEngineClient, TransportModeDto), AppError> {
        let verified = Self::probe_sidecar().1.map_err(AppError::Runtime)?;
        let cfg = rt.door_state.config();
        let (tunnel, test_port, mode) = match config {
            None => (None, None, TransportModeDto::Offline),
            Some(nc) => match resolve_network_policy(effective_wallet_profile(&cfg), cfg.firewall_snapshot.token_tor, rt.tor_manager.socks_addr())? {
                WalletNetworkPolicy::Offline if require_online => return Err(AppError::SecurityProfileBlocked("Choose zkAPI only (with Tor) or Cloud allowed in Settings to sync. Saved results stay available offline.".into())),
                WalletNetworkPolicy::Offline => (None, None, TransportModeDto::Offline),
                WalletNetworkPolicy::TorSocks5(addr) => (Some(ShieldedWalletTunnel::start(nc.allowed_hosts.clone(), TunnelUpstream::TorSocks5(addr)).await?), nc.test_chain_port, TransportModeDto::Tor),
                WalletNetworkPolicy::DirectDegraded => (Some(ShieldedWalletTunnel::start(nc.allowed_hosts.clone(), TunnelUpstream::Direct).await?), nc.test_chain_port, TransportModeDto::DirectDegraded),
            },
        };
        Ok((ShieldedEngineClient::new(Box::new(ChildWalletTransport::spawn(&verified, tunnel, test_port, &self.data_dir, mode == TransportModeDto::Tor)?)), mode))
    }
    fn register_broadcast_https_hosts(&self, broadcast: Option<&Value>) {
        let Some(obj) = broadcast.and_then(Value::as_object) else { return };
        let mut urls = Vec::new();
        if let Some(b) = obj.get("broadcaster").and_then(Value::as_object) {
            if let Some(u) = b.get("url").and_then(Value::as_str) { urls.push(u); }
            if let Some(fbs) = b.get("fallbackBroadcasters").and_then(Value::as_array) {
                for fb in fbs { if let Some(u) = fb.get("url").and_then(Value::as_str) { urls.push(u); } }
            }
        }
        if let Some(r) = obj.get("relayAdapt7702").and_then(Value::as_object)
            && let Some(u) = r.get("builderRpc").and_then(Value::as_str)
        { urls.push(u); }
        let mut hosts = self.extra_allowed_hosts.lock().unwrap_or_else(|e| e.into_inner());
        for raw in urls {
            if let Ok(parsed) = reqwest::Url::parse(raw.trim())
                && parsed.scheme() == "https"
                && let Some(host) = parsed.host_str()
                && !host.is_empty()
                && host.parse::<IpAddr>().is_err()
                && !host.eq_ignore_ascii_case("localhost")
            {
                hosts.insert(host.to_ascii_lowercase());
            }
        }
    }
    async fn ensure_open_session(&self, rt: &CloakRuntime, require_online: bool) -> Result<(), AppError> {
        if let Some(reason) = self.lock_reason() { return Err(AppError::InvalidInput(format!("Private Funds is locked ({reason}). Unlock with system authentication to continue."))); }
        self.touch_activity();
        let extra_hosts = self.extra_allowed_hosts.lock().map(|g| g.clone()).unwrap_or_default();
        let (network, (desired_mode, _)) = (self.current_network(), self.compute_transport_status(rt));
        let mut guard = self.session.lock().await;
        let session_gen = self.session_generation();
        if let Some(live) = guard.as_mut() {
            if live.client.is_alive() && live.network == network && live.transport_mode == desired_mode && extra_hosts.is_subset(&live.allowed_extra_hosts) {
                return if require_online && live.transport_mode == TransportModeDto::Offline { Err(AppError::SecurityProfileBlocked("Allowed connections is set to Local PC only. Saved balances remain available offline.".into())) } else { Ok(()) };
            }
            live.client.stop(); self.terminate_active_handles(); *guard = None;
        }
        let secret_bytes = self.vault.read_secret_bytes().map_err(vault_err)?.ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".into()))?;
        let folder = self.vault.prepare_folder().map_err(vault_err)?;
        let mut net_cfg = build_network_config(network, &folder.join("test-chain.json"))?;
        net_cfg.allowed_hosts.extend(extra_hosts.iter().cloned());
        let (mut client, mode) = self.spawn_engine_for_network(rt, Some(&net_cfg), require_online).await?;
        self.record_active_handles(&client);
        let (mut client, opened_res, folder, suffix) = run_blocking("Wallet open", move || { let o = client.open(&secret_bytes, &net_cfg.network_json, &folder); (client, o, folder, net_cfg.state_suffix) }).await?;
        if self.session_generation() != session_gen || self.lock_reason().is_some() {
            client.stop(); self.terminate_active_handles();
            return Err(AppError::Runtime("Wallet session was interrupted. Try again.".into()));
        }
        let opened = match opened_res { Ok(o) => o, Err(err) => { client.stop(); self.terminate_active_handles(); return Err(err); } };
        let (state_file_v2, state_file) = (folder.join(format!("{}{suffix}.state2", opened.wallet_id)), folder.join(format!("{}{suffix}.state", opened.wallet_id)));
        let snapshot = opened.snapshot.clone();
        *guard = Some(LiveSession { client, network, transport_mode: mode, opened, snapshot, state_file_v2, state_file, pending_quote: None, allowed_extra_hosts: extra_hosts });
        Ok(())
    }
    async fn with_live_session<T: Send + 'static>(&self, label: &str, f: impl FnOnce(&mut LiveSession) -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
        let mut guard = self.session.lock().await;
        let session_gen = self.session_generation();
        let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
        let (mut live, res) = run_blocking(label, move || { let out = f(&mut live); (live, out) }).await?;
        if self.session_generation() == session_gen && self.lock_reason().is_none() && live.client.is_alive() {
            *guard = Some(live);
        } else {
            live.client.stop();
            if self.session_generation() == session_gen {
                self.active_child_pid.store(0, Ordering::SeqCst);
                if let Ok(mut s) = self.active_tunnel_shutdown.lock() { *s = None; }
            }
        }
        res
    }
    async fn run_live_op<T: Send + 'static>(&self, rt: &CloakRuntime, label: &str, require_online: bool, f: impl FnOnce(&mut LiveSession) -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
        self.ensure_open_session(rt, require_online).await?;
        self.with_live_session(label, f).await
    }
    async fn live_or_unavail(&self, rt: &CloakRuntime, label: &str, fallback: Value, f: impl FnOnce(&mut LiveSession) -> Result<Value, AppError> + Send + 'static) -> Result<Value, AppError> {
        if let Err(e) = self.ensure_open_session(rt, false).await { return Ok(ShieldedEngineClient::unavailable_obj(&e.to_string(), fallback)); }
        match self.with_live_session(label, f).await { Ok(v) => Ok(v), Err(AppError::Runtime(m)) if m == "Wallet session is not open." => Ok(ShieldedEngineClient::unavailable_obj(&m, fallback)), Err(e) => Err(e) }
    }
    async fn require_owner_stable(&self, rt: &CloakRuntime, app: &AppHandle, prompt: &str, cancel: &str, changed_msg: &str, require_terms: bool) -> Result<(), AppError> {
        let pre_cfg = rt.door_state.config();
        let (pre_gen, pre_net, pre_profile, pre_tor) = (self.session_generation(), self.current_network(), effective_wallet_profile(&pre_cfg), pre_cfg.firewall_snapshot.token_tor);
        crate::funds::require_owner(app, prompt, cancel).await?;
        let post_cfg = rt.door_state.config();
        if require_terms && !post_cfg.anon_funds_terms_accepted() {
            return Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into()));
        }
        if self.lock_reason().is_some() {
            return Err(AppError::InvalidInput("Private Funds locked during verification. Unlock and review again.".into()));
        }
        if self.session_generation() != pre_gen || self.current_network() != pre_net || effective_wallet_profile(&post_cfg) != pre_profile || post_cfg.firewall_snapshot.token_tor != pre_tor {
            return Err(AppError::InvalidInput(changed_msg.into()));
        }
        Ok(())
    }
    async fn run_offline_engine<T: Send + 'static>(&self, rt: &CloakRuntime, label: &str, f: impl FnOnce(&mut ShieldedEngineClient) -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
        let (mut client, _) = self.spawn_engine_for_network(rt, None, false).await?;
        run_blocking(label, move || { let r = f(&mut client); client.stop(); r }).await?
    }
    pub(crate) async fn active_public_address(&self, rt: &CloakRuntime) -> Option<String> {
        if let Some(addr) = self.session.lock().await.as_ref().and_then(|l| l.opened.public_address.clone()) {
            return Some(addr);
        }
        if !self.vault.exists().unwrap_or(false) {
            return None;
        }
        static OFFLINE_ADDR_CACHE: std::sync::Mutex<Option<(PathBuf, u64, String)>> = std::sync::Mutex::new(None);
        let sgen = self.session_generation();
        if let Ok(g) = OFFLINE_ADDR_CACHE.lock()
            && let Some((dir, g0, addr)) = g.as_ref()
            && *dir == self.data_dir && *g0 == sgen
        {
            return Some(addr.clone());
        }
        let secret_bytes = self.vault.read_secret_bytes().ok().flatten()?;
        let folder = self.vault.prepare_folder().ok()?;
        let net_json = json!({ "chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com" });
        let addr = self
            .run_offline_engine(rt, "Wallet public address", move |c| {
                Ok(c.open(&secret_bytes, &net_json, &folder)?.public_address)
            })
            .await
            .ok()
            .flatten()?;
        if let Ok(mut g) = OFFLINE_ADDR_CACHE.lock() {
            *g = Some((self.data_dir.clone(), sgen, addr.clone()));
        }
        Some(addr)
    }
    pub(crate) async fn personal_sign_message(
        &self,
        rt: &CloakRuntime,
        message: String,
        expected_address: Option<String>,
        purpose: &str,
    ) -> Result<String, AppError> {
        let secret_bytes = self
            .vault
            .read_secret_bytes()
            .map_err(vault_err)?
            .ok_or_else(|| AppError::InvalidInput("No Cloak wallet is saved on this PC.".into()))?;
        let folder = self.vault.prepare_folder().map_err(vault_err)?;
        let net_json = json!({ "chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com" });
        let body = json!({ "message": message, "expectedAddress": expected_address, "purpose": purpose });
        let val = self
            .run_offline_engine(rt, "Monerium offline personal sign", move |c| {
                let _ = c.open(&secret_bytes, &net_json, &folder)?;
                Ok(c.call_op("personalSignMessage", &body, None)?)
            })
            .await?;
        val.get("signatureHex")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| AppError::Runtime("Wallet sidecar returned no signatureHex.".into()))
    }
}

async fn run_blocking<T: Send + 'static>(label: &str, f: impl FnOnce() -> T + Send + 'static) -> Result<T, AppError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))
}

use crate::funds::require_owner;
fn progress_sink(app: AppHandle) -> impl Fn(ShieldedProgressEventDto) + Send + Sync + 'static { move |evt| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); } }
fn vault_err(err: WalletVaultError) -> AppError { match err { WalletVaultError::AlreadySaved | WalletVaultError::InvalidSecret | WalletVaultError::NotFound => AppError::InvalidInput(err.to_string()), _ => AppError::Storage(err.to_string()) } }
fn hw_err(err: HardwareCustodyError) -> AppError {
    match err {
        HardwareCustodyError::TransportBlocked(_) | HardwareCustodyError::ModelBlocked(_) | HardwareCustodyError::VersionBlocked(_) | HardwareCustodyError::SweepDestinationRefused(_) => AppError::SecurityProfileBlocked(err.to_string()),
        HardwareCustodyError::DisclosureRequired(_) | HardwareCustodyError::InvalidInput(_) => AppError::InvalidInput(err.to_string()),
        HardwareCustodyError::Vault(_) => AppError::Storage(err.to_string()),
    }
}
fn collect_known_public_eoas(rt: &CloakRuntime, shielded_pub: Option<&str>) -> HashSet<String> {
    let mut known = HashSet::new();
    if let Some(norm) = shielded_pub.and_then(|a| normalize_eip55_address(a, false)) { known.insert(norm); }
    if let Ok(g) = rt.credentials.lock() { for w in g.list_wallets() { if let Some(norm) = normalize_eip55_address(&w.address, false) { known.insert(norm); } } }
    known
}
fn enforce_device_policy(mut d: HardwareDeviceDto) -> HardwareDeviceDto {
    let vendor = HardwareVendor::from_str_strict(&d.vendor);
    d.version_verified = vendor.is_some_and(|v| has_reported_versions(v, d.firmware_version.as_deref(), d.app_version.as_deref()));
    let err = vendor.map_or_else(
        || Some(format!("Unsupported hardware vendor '{}'. Only Ledger and Trezor over USB are supported.", d.vendor)),
        |v| policy_block_reason(v, &d.model, HardwareTransport::parse_loose(&d.transport), d.firmware_version.as_deref(), d.app_version.as_deref()),
    );
    if !d.version_verified || err.is_some() { d.version_allowed = false; if let Some(r) = err { d.block_reason.get_or_insert(r); } }
    d
}
fn parse_payload<T: DeserializeOwned>(payload: Option<Value>) -> Result<T, AppError> { serde_json::from_value(payload.unwrap_or(Value::Null)).map_err(|e| AppError::InvalidInput(format!("Invalid Shielded Wallet request: {e}"))) }
use crate::platform_io::to_json_value as to_val;
fn is_mainnet_railgun_locked(chain: ShieldedChainId) -> bool {
    !chain.is_testnet() && !option_env!("CLOAK_RAILGUN_MAINNET_AUDITED").is_some_and(env_truthy)
}

fn ensure_railgun_execution_allowed(chain: ShieldedChainId) -> Result<(), AppError> {
    if is_mainnet_railgun_locked(chain) {
        return Err(AppError::SecurityProfileBlocked(
            "Mainnet RAILGUN execution is locked pending independent security audit. Use Local test chain or Sepolia for testing, or Privacy Pools v2 Relayed Withdraw.".into(),
        ));
    }
    Ok(())
}

fn ensure_phase3_execution_chains_allowed(
    active_net: ShieldedChainId,
    src: ShieldedChainId,
    dst: ShieldedChainId,
) -> Result<(), AppError> {
    if src.is_testnet() != dst.is_testnet() {
        return Err(AppError::SecurityProfileBlocked(
            "Refusing Phase 3 execution mixing mainnet and testnet chains.".into(),
        ));
    }
    if active_net.is_testnet() != src.is_testnet() {
        return Err(AppError::SecurityProfileBlocked(
            "Active wallet network does not match the quote's mainnet/testnet environment.".into(),
        ));
    }
    ensure_railgun_execution_allowed(src)
}

fn check_phase3_ok(ok: bool, prefix: &str, reasons: &[Phase3RejectionItemDto]) -> Result<(), AppError> {
    if ok { Ok(()) } else { Err(AppError::SecurityProfileBlocked(format!("{prefix}: {}", reasons.iter().map(|r| r.message.as_str()).collect::<Vec<_>>().join(" ")))) }
}
fn unavail_phase3(reason: impl Into<String>) -> Value { json!({ "status": Phase2DataStatus::Unavailable, "reason": reason.into(), "quote": null, "verification": null }) }

async fn handle_phase3_quote(w: &ShieldedWalletManager, rt: &CloakRuntime, is_ai: bool, p: Value) -> Result<Value, AppError> {
    if let Some(err) = w.phase3_ledger.corruption_error() { return Err(AppError::Storage(err)); }
    let (cfg, now) = (rt.door_state.config(), chrono::Utc::now().timestamp());
    let (profile, tor) = (effective_wallet_profile(&cfg), cfg.firewall_snapshot.token_tor);
    if !is_ai {
        let req: PrivateSwapQuoteRequestDto = parse_payload(Some(p))?;
        if !profile.allows_any_cloud() { return Err(AppError::SecurityProfileBlocked("Private swaps are blocked under 'Local PC only'. Switch Allowed connections in General.".into())); }
        if let Err(e) = w.ensure_open_session(rt, true).await { return Ok(unavail_phase3(e.to_string())); }
        let rc = req.clone();
        let (tor_active, quote_opt) = w.with_live_session("Private swap quote", move |l| Ok((l.transport_mode == TransportModeDto::Tor, l.client.call_method::<_, PrivateSwapQuoteDto>(&["privateSwapQuote", "private_swap_quote"], &rc, Some("quote"), "The wallet returned an unreadable private swap quote.")?))).await?;
        let Some(quote) = quote_opt else { return Ok(unavail_phase3("This cloak-wallet build does not expose private_swap_quote yet. Verified CoW/Across quotes will activate once the Phase 3 engine RPC lands.")); };
        let v = verify_private_swap_quote(&quote, &req, profile, tor, tor_active, &w.phase3_ledger.consumed_quote_hashes(), now, SwapVerificationPolicy::default());
        if v.approved { w.phase3_ledger.cache_pending(quote.quote_id.clone(), PendingPhase3Quote::Swap(req, quote.clone())); }
        return to_val(PrivateSwapQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(v) });
    }
    let req: PrivateAiFundQuoteRequestDto = parse_payload(Some(p))?;
    if !req.target.is_allowed(profile) { return Err(AppError::SecurityProfileBlocked("This Private AI funding rail is blocked by your current Allowed connections profile.".into())); }
    if let Err(e) = w.ensure_open_session(rt, true).await { return Ok(unavail_phase3(e.to_string())); }
    let rc = req.clone();
    let (pub_addr, tor_active, Some(quote)) = w.with_live_session("Private AI fund quote", move |l| Ok((l.opened.public_address.clone(), l.transport_mode == TransportModeDto::Tor, l.client.private_ai_fund_quote(&rc)?))).await?
    else { return Ok(unavail_phase3("This cloak-wallet build does not expose private_ai_fund_quote yet. 1-click Private AI funding will activate once the Phase 3 engine RPC lands.")); };
    let v = verify_private_ai_fund_quote(&quote, &req, profile, tor, tor_active, &w.phase3_ledger.used_ephemeral_addresses(), &collect_known_public_eoas(rt, pub_addr.as_deref()), &w.phase3_ledger.consumed_quote_hashes(), now, AiFundVerificationPolicy::default());
    if v.approved { w.phase3_ledger.cache_pending(quote.quote_id.clone(), PendingPhase3Quote::AiFund(req, quote.clone())); }
    to_val(PrivateAiFundQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(v) })
}

async fn handle_phase3_execute(w: &ShieldedWalletManager, rt: &CloakRuntime, app: &AppHandle, is_ai: bool, p: Value) -> Result<Value, AppError> {
    if let Some(err) = w.phase3_ledger.corruption_error() { return Err(AppError::Storage(err)); }
    ensure_railgun_execution_allowed(w.current_network())?;
    let (prompt, cancel, label) = if is_ai { ("Confirm it's you to fund Private AI from your Cloak Private Funds.", "Owner verification was canceled, so Private AI funding was not executed.", "Private AI fund execute") }
        else { ("Confirm it's you to execute this verified Private Swap.", "Owner verification was canceled, so the Private Swap was not executed.", "Private swap execute") };
    let (qid_in, hash_in, eph_in) = if is_ai { let r: PrivateAiFundExecuteRequestDto = parse_payload(Some(p))?; (r.quote_id, r.exact_quote_sha256, Some(r.fresh_ephemeral_address)) }
        else { let r: PrivateSwapExecuteRequestDto = parse_payload(Some(p))?; (r.quote_id, r.exact_quote_sha256, None) };
    w.require_owner_stable(rt, app, prompt, cancel, "Network, security posture, or wallet session changed during verification. Request a fresh quote.", true).await?;
    ensure_railgun_execution_allowed(w.current_network())?;
    w.ensure_open_session(rt, true).await?;
    let (pub_addr, tor_active) = { let g = w.session.lock().await; (g.as_ref().and_then(|l| l.opened.public_address.clone()), g.as_ref().is_some_and(|l| l.transport_mode == TransportModeDto::Tor)) };
    let (cfg, now) = (rt.door_state.config(), chrono::Utc::now().timestamp());
    let (profile, tor) = (effective_wallet_profile(&cfg), cfg.firewall_snapshot.token_tor);
    let active_net = w.current_network();
    let (quote_id, hash, ephemeral, ops, err, unavail, body): (_, _, _, &'static [&'static str], &'static str, &'static str, Value) = match (is_ai, w.phase3_ledger.take_pending(&qid_in)) {
        (false, Some(PendingPhase3Quote::Swap(creq, cq))) => {
            ensure_phase3_execution_chains_allowed(active_net, cq.source_chain_id, cq.destination_chain_id)?;
            if !cq.exact_quote_sha256.eq_ignore_ascii_case(hash_in.trim()) { return Err(AppError::InvalidInput("Submitted swap quote hash does not match the verified quote.".into())); }
            let v = verify_private_swap_quote(&cq, &creq, profile, tor, tor_active, &w.phase3_ledger.consumed_quote_hashes(), now, SwapVerificationPolicy::default());
            check_phase3_ok(v.approved, "Swap safety verifier refused execution", &v.reasons)?;
            let hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified swap digest missing.".into()))?;
            let body = to_val(PrivateSwapExecuteRequestDto { quote_id: cq.quote_id.clone(), exact_quote_sha256: hash.clone(), isolated_tor_circuit_id: cq.isolated_tor_circuit_id.clone() })?;
            (cq.quote_id, hash, None, &["privateSwapExecute", "private_swap_execute"], "The wallet returned an unreadable swap execution result.", "This cloak-wallet build does not expose private_swap_execute yet.", body)
        }
        (true, Some(PendingPhase3Quote::AiFund(creq, cq))) => {
            ensure_phase3_execution_chains_allowed(active_net, cq.source_chain_id, cq.destination_chain_id)?;
            if !cq.exact_quote_sha256.eq_ignore_ascii_case(hash_in.trim()) { return Err(AppError::InvalidInput("Submitted AI funding quote hash does not match the verified quote.".into())); }
            if !cq.fresh_ephemeral_address.eq_ignore_ascii_case(eph_in.as_deref().unwrap_or("").trim()) { return Err(AppError::InvalidInput("Submitted ephemeral deposit address does not match the verified quote.".into())); }
            let v = verify_private_ai_fund_quote(&cq, &creq, profile, tor, tor_active, &w.phase3_ledger.used_ephemeral_addresses(), &collect_known_public_eoas(rt, pub_addr.as_deref()), &w.phase3_ledger.consumed_quote_hashes(), now, AiFundVerificationPolicy::default());
            check_phase3_ok(v.approved, "Private AI funding verifier refused execution", &v.reasons)?;
            let hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified funding digest missing.".into()))?;
            let eph = v.normalized_ephemeral_address.ok_or_else(|| AppError::SecurityProfileBlocked("Verified ephemeral address missing.".into()))?;
            let body = to_val(PrivateAiFundExecuteRequestDto { quote_id: cq.quote_id.clone(), exact_quote_sha256: hash.clone(), fresh_ephemeral_address: cq.fresh_ephemeral_address.clone(), isolated_tor_circuit_id: cq.isolated_tor_circuit_id.clone() })?;
            (cq.quote_id, hash, Some(eph), &["privateAiFundExecute", "private_ai_fund_execute", "fundPrivateAiExecute", "fund_private_ai_execute"], "The wallet returned an unreadable Private AI funding receipt.", "This cloak-wallet build does not expose private_ai_fund_execute yet.", body)
        }
        (is_ai, _) => return Err(AppError::InvalidInput(format!("This {} quote is missing, unverified, or already used. Request a fresh quote.", if is_ai { "Private AI funding" } else { "swap" }))),
    };
    w.phase3_ledger.try_mark_consumed(&quote_id, &hash, ephemeral.as_deref()).map_err(AppError::Storage)?;
    let receipt = w.with_live_session(label, move |l| l.client.call_method(ops, &body, None, err)?.ok_or_else(|| AppError::Runtime(unavail.into()))).await?;
    Ok(receipt)
}

// --- Strictly-Scoped Tauri v2 Commands (2 dev-gate + 1 unified dispatch) ---
#[tauri::command]
pub async fn shielded_wallet_dev_status(runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<ShieldedWalletDevStatusDto, AppError> { Ok(wallet.dev_status(&runtime)) }

#[tauri::command]
pub async fn shielded_wallet_set_dev_enabled(enabled: bool, runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<ShieldedWalletDevStatusDto, AppError> {
    if !enabled { wallet.stop_session().await; }
    Ok(wallet.dev_status(&runtime))
}

#[tauri::command]
pub async fn shielded_wallet_call(op: String, payload: Option<Value>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<Value, AppError> {
    let (rt, w, p) = (&*runtime, &*wallet, payload.unwrap_or(Value::Null));
    if TERMS_OPS.contains(&op.as_str()) && !rt.door_state.config().anon_funds_terms_accepted() {
        return Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into()));
    }
    match op.as_str() {
        "status" | "setNetwork" | "create" | "import" | "open" | "unlock" | "close" | "sync" | "faucet" | "forget" => {
            match op.as_str() {
                "status" => {}
                "setNetwork" => {
                    let s = p.get("network").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("Missing network.".into()))?;
                    let net = ShieldedChainId::from_str_loose(s).ok_or_else(|| AppError::InvalidInput(format!("Unknown network '{s}'.")))?;
                    w.switch_network(net).await;
                }
                "create" | "import" => {
                    let secret = if op == "create" { ShieldedSecret::normalized_phrase(p.get("phrase").and_then(Value::as_str).unwrap_or_default()).map_err(vault_err)? } else {
                        let (kind, val) = (p.get("kind").and_then(Value::as_str).unwrap_or(""), p.get("secretValue").and_then(Value::as_str).unwrap_or(""));
                        let s = match kind { "phrase" => ShieldedSecret::normalized_phrase(val), "viewingKey" => ShieldedSecret::normalized_viewing_key(val), _ => return Err(AppError::InvalidInput("Secret kind must be 'phrase' or 'viewingKey'.".into())) }.map_err(vault_err)?;
                        let folder = w.vault.prepare_folder().map_err(vault_err)?;
                        let net_cfg = build_network_config(w.current_network(), &folder.join("test-chain.json"))?;
                        let bytes = s.to_zeroizing_json().map_err(vault_err)?;
                        let _ = w.run_offline_engine(rt, "Wallet import", move |c| c.open(&bytes, &net_cfg.network_json, &folder)).await?;
                        s
                    };
                    w.vault.add_unique(&secret).map_err(vault_err)?;
                    w.clear_lock();
            w.stop_session().await; let _ = w.ensure_open_session(rt, false).await;
                }
                "open" => w.ensure_open_session(rt, false).await?,
                "unlock" => {
                    require_owner(&app, "Confirm it's you to unlock Cloak Private Funds.", "Unlock was canceled.").await?;
                    if !rt.door_state.config().anon_funds_terms_accepted() {
                        return Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into()));
                    }
                    w.clear_lock();
                    w.ensure_open_session(rt, false).await?;
                }
                "close" => w.stop_session().await,
                "sync" => w.run_live_op(rt, "Wallet sync", true, move |l| { let s = progress_sink(app); l.snapshot = Some(l.client.sync(Some(&s))?); Ok(()) }).await?,
                "faucet" => w.run_live_op(rt, "Wallet faucet", true, |l| { l.snapshot = Some(l.client.faucet()?); Ok(()) }).await?,
                _ => { w.stop_session().await; w.clear_lock(); w.vault.forget_all().map_err(vault_err)?; w.phase3_ledger.reset(); clear_custody_metadata(&w.data_dir); }
            }
            to_val(w.status(rt).await?)
        }
        "newPhrase" => to_val((*w.run_offline_engine(rt, "Wallet phrase", |c| c.phrase()).await?).clone()),
        "quote" => {
            let action: ShieldedAction = parse_payload(p.get("action").cloned())?;
            let broadcast = p.get("broadcast").cloned();
            w.register_broadcast_https_hosts(broadcast.as_ref());
            to_val(w.run_live_op(rt, "Wallet quote", true, move |l| { let (quote, quote_id) = (l.client.quote(&action, broadcast.as_ref())?, uuid::Uuid::new_v4().to_string()); l.pending_quote = Some((quote_id.clone(), quote.clone())); Ok(ShieldedQuoteHandleDto { quote_id, quote }) }).await?)
        }
        "send" => {
            let quote_id = p.get("quoteId").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("Missing quoteId.".into()))?.to_string();
            ensure_railgun_execution_allowed(w.current_network())?;
            w.require_owner_stable(
                rt,
                &app,
                "Confirm it's you to sign and broadcast this Cloak Private Funds transaction.",
                "Owner verification was canceled, so the transaction was not sent.",
                "Network, security posture, or wallet session changed during verification. Request a fresh quote.",
                true,
            )
            .await?;
            ensure_railgun_execution_allowed(w.current_network())?;
            w.run_live_op(rt, "Wallet send", true, move |l| {
                ensure_railgun_execution_allowed(l.network)?;
                let raw = match l.pending_quote.take() { Some((id, q)) if id == quote_id => q, other => { l.pending_quote = other; return Err(AppError::InvalidInput("This quote expired or was already sent. Review again.".into())); } };
                let s = progress_sink(app);
                let sent = l.client.send(&raw, Some(&s))?;
                if let Some(snap) = sent.get("snapshot").cloned() { l.snapshot = Some(snap); }
                Ok(sent)
            }).await
        }
        "revealPhrase" => {
            w.require_owner_stable(rt, &app, "Confirm it's you to show your Cloak Private Funds recovery phrase.", "Owner verification was canceled, so the recovery phrase stays hidden.", "Security posture or wallet session changed during verification. Try again.", false).await?;
            let mgr = Arc::clone(&wallet);
            let secret = run_blocking("Vault read", move || mgr.vault.read_secret()).await?.map_err(vault_err)?
                .ok_or_else(|| AppError::InvalidInput("No wallet is saved on this device.".into()))?;
            match secret {
                ShieldedSecret::Phrase(ref phrase) => to_val(phrase),
                ShieldedSecret::ViewingKey(_) => Err(AppError::InvalidInput("This wallet was added with a viewing key, so it has no recovery phrase.".into())),
            }
        }
        "exportViewingKey" => {
            w.require_owner_stable(rt, &app, "Confirm it's you to export your Cloak Private Funds read-only viewing key.", "Owner verification was canceled, so the viewing key stays hidden.", "Security posture or wallet session changed during verification. Try again.", true).await?;
            let vk = w.run_live_op(rt, "Export viewing key", false, |l| l.client.export_viewing_key()).await?;
            Ok(json!({ "viewingKey": &*vk }))
        }
        "poolStats" => { let (net, proto) = (w.current_network(), p.get("protocol").and_then(Value::as_str).map(str::to_string)); w.live_or_unavail(rt, "Pool stats", empty_pool_stats(net), move |l| l.client.pool_stats_with_protocol(net, proto.as_deref())).await }
        "notesAndUtxos" => w.live_or_unavail(rt, "Notes", json!({ "asOfBlock": null, "notes": [] }), |l| l.client.notes_and_utxos()).await,
        "activityHistory" => w.live_or_unavail(rt, "Activity", json!({ "entries": [] }), |l| l.client.activity_history()).await,
        "supportedChains" => w.live_or_unavail(rt, "Supported chains", json!({ "chains": fallback_supported_chains(), "isFallbackCatalog": true }), |l| l.client.supported_chains()).await,
        "ephemeralVaults" => w.live_or_unavail(rt, "Ephemeral vaults", json!({ "vaults": [] }), |l| l.client.ephemeral_vaults()).await,
        "privacyAudit" => w.live_or_unavail(rt, "Privacy audit", json!({ "report": null }), |l| l.client.privacy_audit()).await,
        "leanPcsProveWhir" => {
            let req: LeanPcsWhirRequestDto = parse_payload(Some(p))?;
            let params = json!({ "numVariables": req.num_variables, "syntheticSeedTag": req.synthetic_seed_tag.unwrap_or(42), "witnessClassification": req.witness_classification.as_deref().unwrap_or("synthetic_test_fixture") });
            w.live_or_unavail(rt, "leanPCS WHIR", json!({ "result": null }), move |l| l.client.call_or_unavail::<Value>(&["leanPcsProveWhirClaim", "lean_pcs_prove_whir_claim"], &params, None, "The wallet returned an unreadable leanPcsProveWhirClaim payload.", "This cloak-wallet build was compiled without --features lean-pcs-experimental.", json!({ "result": null }), |r| json!({ "status": "available", "reason": null, "result": r }))).await
        }
        "stealthAddress" | "bn254Advisory" | "privacyPoolsState" => {
            let (label, ops, err, fb, unavail): (&str, &'static [&'static str], &'static str, Value, Value) = match op.as_str() {
                "stealthAddress" => ("Stealth address", &["stealthAddress", "stealth_address"], "The wallet returned an unreadable stealth address.", json!({ "stealthMetaAddressUri": null }), json!({ "status": "unavailable" })),
                "bn254Advisory" => ("BN254 advisory", &["bn254Advisory", "bn254_advisory"], "The wallet returned an unreadable BN254 advisory.", json!({ "advisory": null }), json!({ "status": "unavailable" })),
                _ => ("Privacy Pools state", &["privacyPoolsState", "privacy_pools_state"], "The wallet returned unreadable Privacy Pools state.", json!({ "supportedOnChain": false }), json!({ "status": "unavailable", "supportedOnChain": false })),
            };
            w.live_or_unavail(rt, label, fb, move |l| Ok(l.client.call_method::<_, Value>(ops, &json!({}), None, err)?.unwrap_or(unavail))).await
        }
        "copySecret" => to_val(w.clipboard_guard()?.copy_with_auto_clear(p.get("text").and_then(Value::as_str).unwrap_or_default(), p.get("sensitive").and_then(Value::as_bool).unwrap_or(true))?),
        "clearClipboard" => to_val(w.clear_clipboard_if_owned()),
        "exportActivity" => {
            camel_struct!(@de struct ExportReq { path: String, format: String, include_unredacted: bool, entries: Vec<ShieldedActivityEntryDto> });
            let req: ExportReq = parse_payload(Some(p))?;
            let target = PathBuf::from(req.path.trim());
            if target.as_os_str().is_empty() { return Err(AppError::InvalidInput("Choose a destination file first.".into())); }
            let body = match req.format.as_str() { "csv" => format_activity_csv(&req.entries, req.include_unredacted), "json" => format_activity_receipt_json(&req.entries, req.include_unredacted)?, _ => return Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".into())) };
            crate::platform_io::write_export_atomically(&target, body.as_bytes()).map_err(|e| AppError::Storage(format!("Could not save export: {e}")))?;
            to_val(target.to_string_lossy().to_string())
        }
        "privateSwapQuote" | "fundAiQuote" => handle_phase3_quote(w, rt, op == "fundAiQuote", p).await,
        "privateSwapExecute" | "fundAiExecute" => handle_phase3_execute(w, rt, &app, op == "fundAiExecute", p).await,
        "hardwareDevices" => {
            let idx = p.get("accountIndex").and_then(Value::as_u64).unwrap_or(0) as u32;
            let data_dir = w.data_dir.clone();
            let (active, local_scan) = run_blocking("Hardware scan", move || {
                let active = load_custody_metadata(&data_dir);
                let scan = scan_local_hardware_devices(&WindowsUsbHidEnumerator, idx, false, None, active.clone());
                (active, scan)
            }).await?;
            match w.run_offline_engine(rt, "Hardware device scan", move |c| c.hardware_devices(idx)).await {
                Ok(Some(mut resp)) => {
                    let mut merged: Vec<_> = resp.devices.into_iter().map(enforce_device_policy).collect();
                    if merged.is_empty() {
                        merged = local_scan.devices;
                    }
                    (resp.status, resp.devices, resp.usb_only, resp.bluetooth_blocked, resp.engine_supported, resp.active_custody) = (list_status(merged.is_empty()).into(), merged, true, true, true, active);
                    to_val(resp)
                }
                res => {
                    let reason = match res { Err(e) => e.to_string(), _ => "This cloak-wallet build does not expose hardwareDevices yet. Hardware-derived USB custody will activate automatically once the Phase 4B engine binary is staged.".into() };
                    to_val(HardwareDevicesResponseDto { status: "unavailable".into(), reason: Some(reason), engine_supported: false, ..local_scan })
                }
            }
        }
        "hardwareDerive" => {
            let req: HardwareDeriveRequestDto = parse_payload(Some(p))?;
            validate_hardware_derive_request(&req).map_err(hw_err)?;
            let mgr_check = Arc::clone(&wallet);
            if run_blocking("Vault check", move || mgr_check.vault.exists()).await?.map_err(vault_err)? {
                return Err(AppError::InvalidInput("A Cloak Private Funds wallet is already saved on this device. Forget it first before deriving a hardware-backed wallet.".into()));
            }
            let rc = req.clone();
            let reply = w.run_offline_engine(rt, "Hardware derive", move |c| c.hardware_derive_wallet(&rc)).await?.ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose hardwareDeriveWallet yet. Stage the Phase 4B engine binary first.".into()))?;
            let meta = HardwareCustodyMetadataDto {
                custody_model: reply.custody_model.clone().unwrap_or_else(|| HW_CUSTODY_MODEL.into()), vendor: req.vendor.trim().to_ascii_lowercase(), model: req.model.trim().to_ascii_lowercase(),
                transport: HardwareTransport::UsbHid.as_str().into(), firmware_version: req.firmware_version.trim().into(), app_version: req.app_version.clone(), account_index: req.account_index,
                derivation_path: reply.derivation_path.clone().unwrap_or_else(|| hardware_derivation_path(req.account_index)), device_address: req.device_address.trim().into(),
                derived_at_unix: chrono::Utc::now().timestamp(), disclosure_summary: reply.disclosure_summary.clone().unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.into()),
            };
            let (mgr_wrap, phrase_z, meta_wrap) = (Arc::clone(&wallet), Zeroizing::new(reply.phrase.clone()), meta.clone());
            run_blocking("Vault write", move || wrap_hardware_derived_seed_in_vault(&mgr_wrap.vault, &mgr_wrap.data_dir, phrase_z, &meta_wrap)).await?.map_err(hw_err)?;
            w.clear_lock();
            w.stop_session().await; let _ = w.ensure_open_session(rt, false).await;
            to_val(HardwareDeriveResultDto { wallet_id: reply.wallet_id.clone(), private_address: reply.private_address.clone(), public_address: reply.public_address.clone(), custody: meta })
        }
        "sweepEphemeral" => {
            let req: SweepEphemeralRequestDto = parse_payload(Some(p))?;
            if w.current_network() != ShieldedChainId::Base {
                ensure_railgun_execution_allowed(w.current_network())?;
            }
            w.require_owner_stable(rt, &app, "Confirm it's you to sweep ephemeral funds back to your shielded 0zk address.", "Owner verification was canceled, so the ephemeral sweep was not sent.", "Network, security posture, or wallet session changed during verification. Review the ephemeral vault again.", true).await?;
            let (own_0zk, res_opt) = w.run_live_op(rt, "Sweep ephemeral", true, move |l| {
                let own_0zk = l.opened.private_address.clone();
                if let Some(ref dest) = req.destination_private_address { validate_sweep_destination_is_0zk(dest, &own_0zk).map_err(hw_err)?; }
                Ok((own_0zk, l.client.sweep_ephemeral(req.address_index)?))
            }).await?;
            let receipt = res_opt.ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose sweepEphemeral yet. Stage the Phase 4B engine binary first.".into()))?;
            validate_sweep_destination_is_0zk(&v_str(&receipt, &["destinationPrivateAddress", "destination_private_address"]).unwrap_or_default(), &own_0zk).map_err(hw_err)?;
            Ok(receipt)
        }
        "prewarmArtifacts" | "privacyPoolsPrewarm" | "privacyPoolsSync" | "privacyPoolsPrepare" | "privacyPoolsExecute" | "privacyPoolsReconcile" | "allocateEphemeralRecipient" | "privacyPoolsPhase2Plan" | "resolveEns" => {
            if op == "privacyPoolsExecute" {
                w.require_owner_stable(rt, &app, "Confirm it's you to authorize this Privacy Pools v2 operation.", "Owner verification was canceled, so the Privacy Pools operation was not executed.", "Network, security posture, or wallet session changed during verification. Prepare the Privacy Pools operation again.", true).await?;
            }
            let (engine_op, with_prog, params) = match op.as_str() {
                "prewarmArtifacts" => ("prewarm", true, json!({})),
                "privacyPoolsPrewarm" => ("privacyPoolsPrewarm", true, p.get("circuits").and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok()).map_or_else(|| json!({}), |c| json!({ "circuits": c }))),
                "privacyPoolsSync" => {
                    let rescan = p.get("rescanNotes").and_then(Value::as_bool) == Some(true);
                    let args = if rescan { json!({ "rescanNotes": true }) } else { json!({}) };
                    ("privacyPoolsSync", false, args)
                }
                "privacyPoolsPrepare" => ("privacyPoolsPrepare", false, p),
                "privacyPoolsExecute" => { let mut m = match p { Value::Object(m) => m, _ => serde_json::Map::new() }; m.insert("ownerAuthenticated".into(), Value::Bool(true)); ("privacyPoolsExecute", true, Value::Object(m)) }
                "allocateEphemeralRecipient" => ("allocateEphemeralRecipient", false, p),
                "privacyPoolsPhase2Plan" => ("privacyPoolsPhase2Plan", false, p),
                "resolveEns" => ("resolveEns", false, json!({ "name": p.get("name").and_then(Value::as_str).unwrap_or_default() })),
                _ => ("privacyPoolsReconcile", false, p.get("opId").and_then(Value::as_str).map_or_else(|| json!({}), |id| json!({ "opId": id }))),
            };
            let need_online = !matches!(op.as_str(), "allocateEphemeralRecipient" | "privacyPoolsPhase2Plan");
            let is_prewarm = op == "prewarmArtifacts";
            w.run_live_op(rt, engine_op, need_online, move |l| {
                let s = progress_sink(app);
                let val = l.client.call_op(engine_op, &params, with_prog.then_some(&s as &ProgressSink))?;
                if is_prewarm && let Ok(art) = serde_json::from_value(val.clone()) { l.opened.artifacts = Some(art); }
                Ok(val)
            }).await
        }
        "clearSignPreview" | "allowanceScan" | "allowanceRevokeBuild" | "allowanceRevokeBroadcast" | "eip1559SignAndBroadcast" | "safeTxPreview" | "safeState" | "safeTxExecute" | "hardwareSignTx" | "defiReadState" | "defiBuildPlan" => {
            if op == "hardwareSignTx" {
                validate_hardware_tx_policy(&p).map_err(hw_err)?;
            }
            let is_broadcast = matches!(op.as_str(), "allowanceRevokeBroadcast" | "eip1559SignAndBroadcast" | "safeTxExecute");
            if is_broadcast {
                w.require_owner_stable(
                    rt,
                    &app,
                    "Confirm it's you to sign and broadcast this clear-signed transaction.",
                    "Owner verification was canceled, so nothing was broadcast.",
                    "Network, security posture, or wallet session changed during verification. Review the transaction again.",
                    true,
                ).await?;
            }
            let cfg = rt.door_state.config();
            let effective_profile = effective_wallet_profile(&cfg);
            let (body, wants_live) = prepare_signer_op_params(op.as_str(), p, effective_profile, cfg.anon_funds_terms_accepted())?;
            let op_name = op.clone();
            if wants_live {
                w.run_live_op(rt, "Wallet signer op", true, move |l| Ok(l.client.call_op(&op_name, &body, None)?)).await
            } else {
                w.run_offline_engine(rt, "Wallet signer preview", move |c| Ok(c.call_op(&op_name, &body, None)?)).await
            }
        }
        "agentWalletProposals" => {
            let dir = w.data_dir.clone();
            let list = run_blocking("List wallet proposals", move || cloak_core::list_wallet_agent_proposals(&dir)).await?;
            Ok(json!({ "proposals": list }))
        }
        "agentWalletProposalUpdate" => {
            let dir = w.data_dir.clone();
            let pid = p.get("proposalId").and_then(Value::as_str).unwrap_or("").to_owned();
            let status = p.get("status").and_then(Value::as_str).unwrap_or("").to_owned();
            let updated = run_blocking("Update wallet proposal", move || {
                cloak_core::update_wallet_agent_proposal_status(&dir, &pid, &status)
            })
            .await?
            .map_err(AppError::InvalidInput)?;
            Ok(json!({ "updated": updated }))
        }
        other => Err(AppError::InvalidInput(format!("Unknown Cloak Private Funds op '{other}'."))),
    }
}

fn prepare_signer_op_params(op: &str, p: Value, profile: CoreSecurityProfile, terms_accepted: bool) -> Result<(Value, bool), AppError> {
    let mut params = match p { Value::Object(m) => m, _ => serde_json::Map::new() };
    params.remove("secondaryRpcUrl");
    params.remove("secondary_rpc_url");
    params.remove("security_profile");
    let profile_str = match profile {
        CoreSecurityProfile::LocalOnly => "localOnly",
        CoreSecurityProfile::AnonCloud => "anonCloud",
        CoreSecurityProfile::PrivateCloud => "privateCloud",
    };
    params.insert("securityProfile".into(), Value::String(profile_str.into()));
    let wants_live = matches!(op, "allowanceRevokeBroadcast" | "eip1559SignAndBroadcast" | "safeTxExecute" | "allowanceScan" | "safeState" | "defiReadState")
        || params.get("simulate").and_then(Value::as_bool).unwrap_or(false)
        || params.get("populateLiveParams").and_then(Value::as_bool).unwrap_or(false)
        || params.get("populate_live_params").and_then(Value::as_bool).unwrap_or(false);
    if wants_live && !terms_accepted {
        return Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into()));
    }
    Ok((Value::Object(params), wants_live))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_guard::ClipboardBacking;
    use sha2::{Digest, Sha256};
    use std::{collections::VecDeque, sync::atomic::AtomicU64};

    const INV: &str = r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#;
    const UNK: &str = r#"{"error":{"code":"unknown-op","message":"unknown op"}}"#;
    const EPH: &str = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e";
    const OWN_0ZK: &str = "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd";

    struct MockTx { res: VecDeque<Vec<String>>, alive: bool }
    impl WalletEngineTransport for MockTx {
        fn request(&mut self, _: Zeroizing<Vec<u8>>, on_prog: Option<&ProgressSink>) -> Result<Value, EngineCallError> {
            for line in self.res.pop_front().ok_or_else(|| EngineCallError::Transport("unexpected".into()))? {
                match parse_engine_line(line.as_bytes()).map_err(EngineCallError::Transport)? {
                    EngineLine::Progress(e) => if let Some(s) = on_prog { s(e); },
                    EngineLine::Ok(v) => return Ok(v),
                    EngineLine::Error(f) => return Err(EngineCallError::Failure(f)),
                }
            }
            Err(EngineCallError::Transport("missing final line".into()))
        }
        fn is_alive(&mut self) -> bool { self.alive }
        fn stop(&mut self) { self.alive = false; }
    }
    fn mock(batches: &[&[&str]]) -> ShieldedEngineClient { ShieldedEngineClient::new(Box::new(MockTx { res: batches.iter().map(|b| b.iter().map(|&s| s.to_string()).collect()).collect(), alive: true })) }

    #[test]
    fn sidecar_policy_connect_proxy_and_phase2_to_4_invariants() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("cloak-wallet.exe");
        fs::write(&bin, b"signed-cloak-wallet-payload").unwrap();
        let good = hex::encode(Sha256::digest(b"signed-cloak-wallet-payload"));
        for bad in [None, Some("not-hex"), Some("0".repeat(64).as_str())] { assert!(verify_sidecar_sha256(&bin, bad).is_err()); }
        assert_eq!(verify_sidecar_sha256(&bin, Some(&good)).unwrap().sha256_hex, good);
        assert_eq!(parse_checksum_manifest(&format!("{good}  cloak-wallet-x86_64-pc-windows-msvc.exe\n"), "cloak-wallet-x86_64-pc-windows-msvc.exe").as_deref(), Some(good.as_str()));

        let tor = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9050);
        for (p, flag, s, exp) in [
            (CoreSecurityProfile::LocalOnly, true, Some(tor), Some(WalletNetworkPolicy::Offline)), (CoreSecurityProfile::AnonCloud, true, None, None),
            (CoreSecurityProfile::AnonCloud, true, Some(tor), Some(WalletNetworkPolicy::TorSocks5(tor))), (CoreSecurityProfile::PrivateCloud, false, Some(tor), Some(WalletNetworkPolicy::TorSocks5(tor))),
            (CoreSecurityProfile::PrivateCloud, true, None, None), (CoreSecurityProfile::PrivateCloud, false, None, Some(WalletNetworkPolicy::DirectDegraded)),
        ] { assert_eq!(resolve_network_policy(p, flag, s).ok(), exp); }
        for (p, direct, s, exp) in [
            (CoreSecurityProfile::LocalOnly, false, Some(tor), Some(WalletNetworkPolicy::Offline)), (CoreSecurityProfile::LocalOnly, true, Some(tor), Some(WalletNetworkPolicy::Offline)),
            (CoreSecurityProfile::AnonCloud, false, None, None), (CoreSecurityProfile::AnonCloud, true, None, None),
            (CoreSecurityProfile::AnonCloud, true, Some(tor), Some(WalletNetworkPolicy::TorSocks5(tor))), (CoreSecurityProfile::PrivateCloud, false, None, None),
            (CoreSecurityProfile::PrivateCloud, false, Some(tor), Some(WalletNetworkPolicy::TorSocks5(tor))), (CoreSecurityProfile::PrivateCloud, true, None, Some(WalletNetworkPolicy::DirectDegraded)),
        ] { assert_eq!(resolve_zcash_network_policy(p, direct, s).ok(), exp); }
        for (raw, exp) in [(&b"CONNECT Ethereum-RPC.PublicNode.com:443 HTTP/1.1\r\nHost: x"[..], Some("ethereum-rpc.publicnode.com")), (b"CONNECT ethereum-rpc.publicnode.com:80 HTTP/1.1", None), (b"GET https://ethereum-rpc.publicnode.com HTTP/1.1", None), (b"CONNECT 127.0.0.1:443 HTTP/1.1", None)] { assert_eq!(parse_connect_request(raw).map(|r| r.host).as_deref(), exp); }

        let has = |env: &[(&str, String)], k: &str, v: &str| env.iter().any(|(ek, ev)| *ek == k && ev == v);
        let (online, direct, offline, np) = (
            build_sidecar_proxy_env(Some(41_000), Some(8545), 52_000, true),
            build_sidecar_proxy_env(Some(41_000), None, 52_000, false),
            build_sidecar_proxy_env(None, None, 53_000, false),
            "127.0.0.1:8545,localhost:8545,127.0.0.1:52000,localhost:52000",
        );
        for profile in [CoreSecurityProfile::PrivateCloud, CoreSecurityProfile::AnonCloud, CoreSecurityProfile::LocalOnly] {
            let mut cfg = cloak_core::CloakConfig::default();
            cfg.set_security_profile(profile);
            cfg.offline_session_enforced = false;
            assert_eq!(effective_wallet_profile(&cfg), profile);
            cfg.offline_session_enforced = true;
            assert_eq!(effective_wallet_profile(&cfg), CoreSecurityProfile::LocalOnly);
        }
        assert!(has(&online, "HTTPS_PROXY", "http://127.0.0.1:41000") && has(&online, "CLOAK_WALLET_TOR_ACTIVE", "1") && !online.iter().any(|(k, _)| *k == "ALL_PROXY") && has(&online, "CLOAK_WALLET_ARTIFACT_PORT", "52000") && has(&online, "CLOAK_WALLET_NO_PROXY", np) && has(&online, "NO_PROXY", np));
        assert!(has(&direct, "CLOAK_WALLET_TOR_ACTIVE", "0"));
        assert!(has(&offline, "HTTPS_PROXY", "http://127.0.0.1:9") && has(&offline, "HTTP_PROXY", "http://127.0.0.1:9") && has(&offline, "CLOAK_WALLET_TOR_ACTIVE", "0") && !offline.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(COMMON_ALLOWED_SERVICES.contains(&"ethereum-rpc.publicnode.com"));
        for op in ["allowanceScan", "allowanceRevokeBroadcast", "eip1559SignAndBroadcast", "safeState", "safeTxExecute", "hardwareSignTx", "defiReadState"] {
            assert!(TERMS_OPS.contains(&op), "TERMS_OPS must gate {op}");
        }
        // Watchdog P1-3 & P1-5: WebView secondaryRpcUrl stripped; live simulate/populateLiveParams require terms!
        let (san, live) = prepare_signer_op_params(
            "eip1559SignAndBroadcast",
            json!({ "secondaryRpcUrl": "http://127.0.0.1:8545", "secondary_rpc_url": "http://localhost:9999", "securityProfile": "privateCloud" }),
            CoreSecurityProfile::LocalOnly,
            true,
        ).unwrap();
        assert!(live && san.get("secondaryRpcUrl").is_none() && san.get("secondary_rpc_url").is_none() && san["securityProfile"] == "localOnly");
        assert!(prepare_signer_op_params("allowanceRevokeBuild", json!({ "simulate": true }), CoreSecurityProfile::AnonCloud, false).is_err());
        assert!(prepare_signer_op_params("defiBuildPlan", json!({ "populateLiveParams": true }), CoreSecurityProfile::AnonCloud, false).is_err());
        let (_, offline_live) = prepare_signer_op_params("clearSignPreview", json!({ "simulate": false }), CoreSecurityProfile::LocalOnly, false).unwrap();
        assert!(!offline_live);
        assert!(validate_hardware_tx_policy(&json!({
            "vendor": "ledger", "model": "nano_x", "transport": "usb_hid",
            "firmwareVersion": "2.2.4", "appVersion": "1.12.0",
            "deviceAddress": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        })).is_ok());
        assert!(validate_hardware_tx_policy(&json!({
            "vendor": "ledger", "model": "nano_x", "transport": "bluetooth",
            "firmwareVersion": "2.2.4", "appVersion": "1.12.0",
            "deviceAddress": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        })).is_err());
        assert!(validate_hardware_tx_policy(&json!({
            "vendor": "ledger", "model": "nano_s", "transport": "usb_hid",
            "firmwareVersion": "2.1.0", "appVersion": "1.12.0",
            "deviceAddress": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        })).is_err());
        assert!(validate_hardware_tx_policy(&json!({
            "vendor": "ledger", "model": "nano_x", "transport": "usb_hid",
            "firmwareVersion": "2.2.4", "appVersion": "1.12.0",
            "deviceAddress": "0x0000000000000000000000000000000000000000"
        })).is_err());

        let pool_j = json!({"ok":{"chainId":1,"asOfUnix":1_765_000_000i64,"staleAfterSeconds":900,"buckets":[{"tokenSymbol":"USDC","bucketAmountDecimal":"100","depositCount":14,"exitCount":9,"windowDays":30}],"isDistinctDepositorEstimate":false,"disclaimer":"Engine pool disclaimer"}}).to_string();
        let notes_j = json!({"ok":{"chainId":1,"asOfBlock":21_500_000u64,"asOfUnix":1_765_000_000i64,"notes":[{"id":"note-poi","tokenSymbol":"ETH","amountDecimal":"0.1","chainId":1,"lockReason":{"kind":"poiStandby","remainingSeconds":1800,"standbyEndsAtUnix":1_765_001_800i64},"receivedAtUnix":1_764_998_200i64,"commitmentPrefix":"0xabcd1234"},{"id":"note-spent","tokenSymbol":"ETH","amountDecimal":"0.5","chainId":1,"lockReason":{"kind":"spent"},"receivedAtUnix":1_764_900_000i64,"commitmentPrefix":"0xdeadbeef"}]}}).to_string();
        let act_j = json!({"ok":{"chainId":1,"asOfUnix":1_765_000_000i64,"isEncryptedAtRest":true,"entries":[{"id":"act-1","kind":"transfer","tokenSymbol":"USDC","amountDecimal":"25.5","feeDecimal":"0.15","status":"confirmed","timestampUnix":1_765_000_000i64,"txHash":"0xfeedface","counterpartyLabel":"0zk1...9999","broadcastMode":"broadcaster"}]}}).to_string();
        let mut c = mock(&[&[&pool_j], &[&notes_j], &[&act_j]]);
        let pool = c.pool_stats(ShieldedChainId::Ethereum).unwrap();
        assert_eq!((pool["status"].as_str(), pool["buckets"].as_array().unwrap().len(), pool["totalShieldedEvents"].as_u64(), pool["disclaimer"].as_str(), pool["buckets"][0]["symbol"].as_str(), pool["buckets"][0]["amountUnits"].as_str(), pool["buckets"][0]["depositCount"].as_u64(), pool["buckets"][0]["withdrawCount"].as_u64()), (Some("available"), 1, Some(23), Some("Engine pool disclaimer"), Some("USDC"), Some("100000000"), Some(14), Some(9)));
        let notes = c.notes_and_utxos().unwrap();
        assert_eq!((notes["status"].as_str(), notes["asOfBlock"].as_u64(), notes["notes"].as_array().unwrap().len(), notes["notes"][0]["symbol"].as_str(), notes["notes"][0]["amountUnits"].as_str(), notes["notes"][0]["lockState"].as_str(), notes["notes"][0]["commitmentShort"].as_str(), notes["notes"][0]["unlocksAt"].is_string()), (Some("available"), Some(21_500_000), 1, Some("ETH"), Some("100000000000000000"), Some("poiStandby"), Some("0xabcd1234"), true));
        let act = c.activity_history().unwrap();
        assert_eq!((act["status"].as_str(), act["entries"].as_array().unwrap().len(), act["entries"][0]["symbol"].as_str(), act["entries"][0]["amountUnits"].as_str(), act["entries"][0]["feeUnits"].as_str(), act["entries"][0]["counterparty"].as_str(), act["entries"][0]["txHash"].as_str()), (Some("available"), 1, Some("USDC"), Some("25500000"), Some("150000"), Some("0zk1...9999"), Some("0xfeedface")));
        assert!(act["entries"][0]["timestamp"].as_str().unwrap_or("").starts_with("2025-"));

        let quote_ok = r#"{"ok":{"action":{"kind":"deposit","token":null,"amount":"100000000000000000"},"protocolFee":"250000000000000","arrives":"99750000000000000","networkFee":"2100000000000000","transactions":[{"gasLimit":"210000","maxFeePerGas":"10000000000","maxPriorityFeePerGas":"1000000000"}]}}"#;
        let sent_ok = r#"{"ok":{"transactions":["0xabc123"],"snapshot":{"block":42,"private":[],"public":[]}}}"#;
        let note_ok = r#"{"ok":{"asOfBlock":42,"notes":[{"id":"n1","token":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","symbol":"USDC","decimals":6,"amountUnits":"100000000","lockState":"poiStandby","lockReason":"Waiting for 1-hour Private Proof of Innocence standby window."}]}}"#;
        let mut c2 = mock(&[&[r#"{"ok":{"phrase":"word1 word2"}}"#], &[r#"{"progress":{"block":10,"target":42}}"#, r#"{"ok":{"block":42,"private":[],"public":[]}}"#], &[quote_ok], &[r#"{"progress":{"step":"proving"}}"#, sent_ok], &[INV], &[INV], &[note_ok]]);
        assert_eq!(*c2.phrase().unwrap(), "word1 word2");
        let seen = Arc::new(Mutex::new(Vec::<ShieldedProgressEventDto>::new()));
        let seen_r = Arc::clone(&seen);
        let sink = move |evt: ShieldedProgressEventDto| seen_r.lock().unwrap().push(evt);
        assert_eq!(c2.sync(Some(&sink)).unwrap()["block"], 42);
        let q = c2.quote(&ShieldedAction::Deposit { token: None, amount: "100000000000000000".into() }, None).unwrap();
        assert_eq!((q["arrives"].as_str(), c2.send(&q, Some(&sink)).unwrap()["transactions"].clone(), seen.lock().unwrap().len()), (Some("99750000000000000"), json!(["0xabc123"]), 2));
        assert!(c2.pool_stats(ShieldedChainId::Ethereum).unwrap()["status"] == "unavailable" && c2.is_alive());
        let n2 = c2.notes_and_utxos().unwrap();
        assert_eq!((n2["status"].as_str(), n2["notes"].as_array().unwrap().len(), n2["notes"][0]["lockState"].as_str()), (Some("available"), 1, Some("poiStandby")));

        for (raw, exp) in [("=HYPERLINK(\"http://evil\")", "\"'=HYPERLINK(\"\"http://evil\"\")\""), ("+1+1", "'+1+1"), ("-CMD|'/C calc'!A0", "'-CMD|'/C calc'!A0"), ("@SUM(A1:A2)", "'@SUM(A1:A2)"), ("  =1+1", "'  =1+1"), ("USDC", "USDC")] { assert_eq!(csv_safe_cell(raw), exp); }
        let entries = vec![ShieldedActivityEntryDto { id: "a1".into(), timestamp: "2026-12-06T03:00:00Z".into(), kind: "withdraw".into(), token: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".into()), symbol: "USDC".into(), decimals: 6, amount_units: "100000000".into(), fee_units: Some("250000".into()), counterparty: Some("0x1111222233334444555566667777888899990000".into()), tx_hash: Some("0xdeadbeef".into()), block_number: Some(26_559_011), status: "confirmed".into(), memo: Some("=SUM(A1:A9)".into()) }];
        let (red, unred) = (format_activity_csv(&entries, false), format_activity_csv(&entries, true));
        assert!(red.contains("[REDACTED]") && !red.contains("0x11112222") && !red.contains("0xdeadbeef") && !red.contains("SUM") && unred.contains("0x1111222233334444555566667777888899990000") && unred.contains("'=SUM(A1:A9)"));

        let dummy = dir.path().join("test-chain.json");
        for (chain, id, hosts) in [(ShieldedChainId::Arbitrum, 42_161u64, &["arbitrum-one-rpc.publicnode.com", "api.cow.fi", "app.across.to"][..]), (ShieldedChainId::Base, 8_453, &["base-rpc.publicnode.com", "iris-api.circle.com"]), (ShieldedChainId::Arc, 5_042, &["rpc.arc.network"])] {
            let cfg = build_network_config(chain, &dummy).unwrap();
            assert!(cfg.network_json["chainID"] == json!(id) && hosts.iter().all(|h| cfg.allowed_hosts.contains(*h)));
        }

        let ai_ok = json!({"ok":{"quote":{"quoteId":"ai-alias-1","target":"zkapi_eth","sourceChainId":1,"destinationChainId":1,"sourceTokenSymbol":"ETH","sourceAmountDecimal":"0.025","destinationTokenSymbol":"ETH","freshEphemeralAddress":EPH,"addressIndex":1,"isolatedTorCircuitId":"tor-circ-12345678","routeSummary":"Ethereum Shielded ETH -> zkAPI Ephemeral ETH","estimatedAiCreditsUsd":"62.50","minReceivedDecimal":"0.0245","feeDecimal":"0.0005","chainlinkReferenceRateDecimal":"1.0","chainlinkOracle":{"feedAddress":"0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419","pairLabel":"ETH / ETH","referenceRateDecimal":"1.0","updatedAtUnix":1780000000,"heartbeatSeconds":3600},"expiresAtUnix":1780000300,"exactQuoteSha256":"deadbeef"}}}).to_string();
        let mut p3 = mock(&[&[INV], &[UNK], &[INV], &[UNK], &[INV], &[&ai_ok]]);
        let chains = p3.supported_chains().unwrap();
        assert!(chains["status"] == "unavailable" && chains["isFallbackCatalog"] == true && chains["chains"].as_array().unwrap().iter().any(|c| c["chainId"] == 8_453) && chains["chains"].as_array().unwrap().iter().any(|c| c["chainId"] == 5_042));
        let q3 = p3.private_ai_fund_quote(&PrivateAiFundQuoteRequestDto { target: PrivateAiFundingTarget::ZkapiEth, source_chain_id: ShieldedChainId::Ethereum, source_token_symbol: "ETH".into(), source_token_address: None, source_amount_decimal: "0.025".into(), max_slippage_bps: 50, require_isolated_tor_circuit: true, destination_deposit_address: None }).unwrap().expect("alias quote parsed");
        assert_eq!((q3.quote_id.as_str(), q3.target), ("ai-alias-1", PrivateAiFundingTarget::ZkapiEth));

        let hw_dev = json!({"ok":{"usbOnly":true,"bluetoothBlocked":true,"custodyModel":"hardware_derived_software","challengeMessage":hardware_challenge_message(0),"derivationPath":"m/44'/60'/0'/0/0","minimumVersions":hardware_minimum_versions_json(),"devices":[{"deviceId":"usb-ledger-1","vendor":"ledger","model":"nano_x","transport":"usb_hid","firmwareVersion":"2.2.4","appVersion":"1.12.0","versionAllowed":true,"blockReason":null}],"disclosureSummary":HW_DISCLOSURE_SUMMARY}}).to_string();
        let hw_der = json!({"ok":{"phrase":"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","walletID":"hw-wlt-01","privateAddress":OWN_0ZK,"publicAddress":EPH,"custodyModel":"hardware_derived_software"}}).to_string();
        let vaults = json!({"ok":{"vaults":[{"addressIndex":1,"ephemeralAddress":EPH,"target":"veniceBaseUsdc","destinationChainId":8453,"tokenSymbol":"USDC","fundedAmountDecimal":"25.00","liveUsdcDecimal":"12.40","liveEthDecimal":"0.0005","fundingTxHash":"0xaa11","createdAtUnix":1780000100,"status":"funded"}]}}).to_string();
        let sweep = json!({"ok":{"addressIndex":1,"ephemeralAddress":EPH,"sweptTokenSymbol":"USDC","sweptAmountDecimal":"12.40","destinationPrivateAddress":OWN_0ZK,"txHash":"0xbb22","status":"swept"}}).to_string();
        let audit = json!({"ok":{"chainId":1,"auditedAtUnix":1780000200,"stateFileEncryptedV2":true,"statePermissionsOctal":"0600","opaqueStateFilename":true,"artifactsVerifiedCount":6,"artifactsTotalPinned":6,"tamperedArtifactPaths":[],"rpcQuorumCount":3,"rpcQuorumAgreed":true,"chainlinkLive":true,"ethUsdPrice":"2500.10","usdcUsdPrice":"1.0001","oracleAgeSeconds":42,"poiPosture":"enforced","tlsResumptionDisabled":true,"ephemeralVaultCount":1,"ephemeralReuseCount":0,"mainEoaCollisionCount":0,"consumedQuoteCount":1}}).to_string();
        let vk_ok = json!({"ok":{"viewingKey":"0zk-view-key-example"}}).to_string();
        let mut p4 = mock(&[&[INV], &[&hw_dev], &[&hw_der], &[&vaults], &[&sweep], &[&audit], &[INV], &[INV], &[&vk_ok]]);
        let hw = p4.hardware_devices(0).unwrap().expect("hw devices");
        assert!(hw.usb_only && hw.bluetooth_blocked && hw.devices.len() == 1 && hw.devices[0].model == "nano_x");
        let der = p4.hardware_derive_wallet(&HardwareDeriveRequestDto { vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(), firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()), account_index: 0, device_address: EPH.into(), signature_hex: format!("0x{}", "cd".repeat(65)), disclosure_acknowledged: true }).unwrap().expect("derived wallet");
        assert!(der.wallet_id == "hw-wlt-01" && der.private_address.starts_with("0zk"));
        let ev = p4.ephemeral_vaults().unwrap();
        assert_eq!((ev["status"].as_str(), ev["vaults"].as_array().unwrap().len(), ev["vaults"][0]["addressIndex"].as_u64()), (Some("available"), 1, Some(1)));
        let sw = p4.sweep_ephemeral(1).unwrap().expect("swept");
        assert!(sw["status"] == "swept" && validate_sweep_destination_is_0zk(sw["destinationPrivateAddress"].as_str().unwrap(), &der.private_address).is_ok());
        let rep = &p4.privacy_audit().unwrap()["report"];
        assert!(rep["stateFileEncryptedV2"] == true && rep["tlsResumptionDisabled"] == true && rep["ephemeralReuseCount"] == 0 && rep["mainEoaCollisionCount"] == 0);
        let un = p4.privacy_audit().unwrap();
        assert!(un["status"] == "unavailable" && un["report"].is_null());
        assert_eq!(p4.export_viewing_key().unwrap().as_str(), "0zk-view-key-example");
        assert!(TERMS_OPS.contains(&"exportViewingKey"));

        let state = ShieldedWalletManager::new(dir.path().to_path_buf());
        assert!(!state.dev_toggle_available() && state.is_dev_enabled() == (true, "public-beta".into()));
        assert!(["api-v2.0xbow.io", "relayer-v2-prod-149184580131.us-east1.run.app", "gateway.pinata.cloud"].iter().all(|h| COMMON_ALLOWED_SERVICES.contains(h)));
        assert!(matches!(parse_engine_line(br#"{"progress":{"circuit":"deposit","done":1,"total":3}}"#).unwrap(), EngineLine::Progress(ShieldedProgressEventDto::Artifact { circuit, done: 1, total: 3 }) if circuit == "deposit"));
        let norm = normalize_pool_stats(&json!({"protocol":"privacy_pools_v2","asOfBlock":27_100_000u64,"aspApprovedLeafCount":4_200u64,"buckets":[{"tokenSymbol":"ETH","bucketAmountDecimal":"0.1","depositCount":42,"exitCount":19,"windowDays":30}],"tokenStats":[{"tokenSymbol":"ETH","poolBalanceDecimal":"22.5","deposits24h":4,"deposits30d":120,"exits24h":2,"exits30d":61,"totalDeposits":420,"totalExits":210,"trees":[],"sizeRanges":[],"exactAmounts":[]}]}), ShieldedChainId::Base);
        assert_eq!((norm["protocol"].as_str(), norm["aspApprovedLeafCount"].as_u64(), norm["tokenStats"].as_array().map(Vec::len)), (Some("privacy_pools_v2"), Some(4_200), Some(1)));
        assert_eq!(serde_json::from_value::<ShieldedOpenedDto>(json!({"walletID":"w1","privateAddress":"0zk1abc","canSend":true,"syncedBlock":12345u64})).unwrap().synced_checkpoint_block, Some(12345));
        let norm2 = normalize_pool_stats(&json!({"asOfBlock":100u64,"buckets":[],"tokens":[{"tokenSymbol":"USDC","poolBalanceDecimal":"10","deposits24h":1,"deposits30d":1,"exits24h":0,"exits30d":0,"totalDeposits":1,"totalExits":0,"trees":[],"sizeRanges":[],"exactAmounts":[]}]}), ShieldedChainId::Ethereum);
        assert_eq!((norm2["status"].as_str(), norm2["tokenStats"].as_array().map(Vec::len)), (Some("available"), Some(1)));
        let act2 = normalize_activity(&json!({"entries":[{"id":"1","kind":"shield","status":"confirmed","symbol":"ETH","amountUnits":"1"},{"id":"2","kind":"privateTransfer","status":"confirmed","symbol":"ETH","amountUnits":"1"},{"id":"3","kind":"unshield","status":"confirmed","symbol":"ETH","amountUnits":"1"},{"id":"4","kind":"privateAiFund","status":"confirmed","symbol":"ETH","amountUnits":"1"}]}));
        assert_eq!(act2["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect::<Vec<_>>(), vec!["deposit", "send", "withdraw", "privateAiFund"]);
        // Mainnet RAILGUN backend lock & Phase 3 host-side mainnet/testnet gating
        for locked in [ShieldedChainId::Ethereum, ShieldedChainId::Arbitrum, ShieldedChainId::Polygon, ShieldedChainId::Base, ShieldedChainId::Arc, ShieldedChainId::Tempo] {
            assert!(is_mainnet_railgun_locked(locked) && ensure_railgun_execution_allowed(locked).is_err());
        }
        for test_net in [ShieldedChainId::Sepolia, ShieldedChainId::LocalTestchain] {
            assert!(!is_mainnet_railgun_locked(test_net) && ensure_railgun_execution_allowed(test_net).is_ok());
            assert!(ensure_phase3_execution_chains_allowed(test_net, test_net, test_net).is_ok());
        }
        assert!(ensure_phase3_execution_chains_allowed(ShieldedChainId::Sepolia, ShieldedChainId::Sepolia, ShieldedChainId::Base).is_err());
        assert!(ensure_phase3_execution_chains_allowed(ShieldedChainId::Sepolia, ShieldedChainId::Ethereum, ShieldedChainId::Base).is_err());
        assert!(ensure_phase3_execution_chains_allowed(ShieldedChainId::Ethereum, ShieldedChainId::Ethereum, ShieldedChainId::Base).is_err());
    }

    #[tokio::test]
    async fn tunnel_socks5_and_clipboard_auto_clear_invariants() {
        async fn rx<const N: usize>(s: &mut TcpStream) -> [u8; N] { let mut b = [0u8; N]; s.read_exact(&mut b).await.unwrap(); b }
        async fn read_lp(s: &mut TcpStream) -> String { let mut b = vec![0u8; rx::<1>(s).await[0] as usize]; s.read_exact(&mut b).await.unwrap(); String::from_utf8(b).unwrap() }
        async fn connect_req(port: u16, req: &str) -> (TcpStream, String) {
            let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap(); c.write_all(req.as_bytes()).await.unwrap();
            let mut resp = [0u8; 64]; let n = c.read(&mut resp).await.unwrap(); (c, String::from_utf8_lossy(&resp[..n]).into_owned())
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socks_addr, seen) = (listener.local_addr().unwrap(), Arc::new(Mutex::new(Vec::<(String, String, String)>::new())));
        let seen_c = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut s, _)) = listener.accept().await {
                    assert_eq!(rx::<3>(&mut s).await, [0x05, 0x01, 0x02]); s.write_all(&[0x05, 0x02]).await.unwrap();
                    assert_eq!(rx::<1>(&mut s).await[0], 0x01); let (u, p) = (read_lp(&mut s).await, read_lp(&mut s).await); s.write_all(&[0x01, 0x00]).await.unwrap();
                    assert_eq!(rx::<4>(&mut s).await, [0x05, 0x01, 0x00, 0x03]); let d = read_lp(&mut s).await; assert_eq!(u16::from_be_bytes(rx::<2>(&mut s).await), 443);
                    seen_c.lock().unwrap().push((u, p, d)); s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await.unwrap();
                    let payload = rx::<4>(&mut s).await; s.write_all(&payload).await.unwrap();
                }
            }
        });
        let tunnel = ShieldedWalletTunnel::start(HashSet::from(["ppoi.fdi.network".into()]), TunnelUpstream::TorSocks5(socks_addr)).await.unwrap();
        assert!(connect_req(tunnel.port(), "CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n").await.1.starts_with("HTTP/1.1 403"));
        for (hdr, msg) in [(String::new(), b"PING"), (format!("Proxy-Authorization: Basic {}\r\n", BASE64.encode("swap-circuit-7:x")), b"PONG")] {
            let (mut c, r) = connect_req(tunnel.port(), &format!("CONNECT ppoi.fdi.network:443 HTTP/1.1\r\nHost: ppoi.fdi.network:443\r\n{hdr}\r\n")).await;
            assert!(r.starts_with("HTTP/1.1 200")); c.write_all(msg).await.unwrap(); assert_eq!(&rx::<4>(&mut c).await, msg);
        }
        task.await.unwrap();
        {
            let rec = seen.lock().unwrap();
            assert!(rec.len() == 2 && rec[0].0.starts_with("sw-cloak-") && rec[1].0.starts_with("sw-swap-circuit-7-") && rec[0].0 != rec[1].0 && rec[0].1 != rec[1].1 && (rec[0].2.as_str(), rec[1].2.as_str()) == ("ppoi.fdi.network", "ppoi.fdi.network"));
        }
        tunnel.stop();

        let ep_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (ep_socks, ep_seen) = (ep_listener.local_addr().unwrap(), Arc::new(Mutex::new(Vec::<(String, u16)>::new())));
        let ep_seen_c = Arc::clone(&ep_seen);
        let ep_task = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut s, _)) = ep_listener.accept().await {
                    let _ = rx::<3>(&mut s).await; s.write_all(&[0x05, 0x02]).await.unwrap();
                    let _ = rx::<1>(&mut s).await; let _ = (read_lp(&mut s).await, read_lp(&mut s).await); s.write_all(&[0x01, 0x00]).await.unwrap();
                    let _ = rx::<4>(&mut s).await; let d = read_lp(&mut s).await; let port = u16::from_be_bytes(rx::<2>(&mut s).await);
                    ep_seen_c.lock().unwrap().push((d, port)); s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await.unwrap();
                }
            }
        });
        let ep_tunnel = ShieldedWalletTunnel::start_endpoints(
            HashSet::from([TunnelEndpoint::new("testnet.zec.rocks", 443), TunnelEndpoint::new("lwd.testnet.example", 9067)]),
            TunnelUpstream::TorSocks5(ep_socks),
        ).await.unwrap();
        for bad in ["CONNECT testnet.zec.rocks:9067 HTTP/1.1\r\n\r\n", "CONNECT lwd.testnet.example:443 HTTP/1.1\r\n\r\n", "CONNECT evil.example:9067 HTTP/1.1\r\n\r\n", "CONNECT testnet.zec.rocks:80 HTTP/1.1\r\n\r\n"] {
            assert!(connect_req(ep_tunnel.port(), bad).await.1.starts_with("HTTP/1.1 403"), "expected 403 for {bad}");
        }
        for ok in ["CONNECT testnet.zec.rocks:443 HTTP/1.1\r\n\r\n", "CONNECT lwd.testnet.example:9067 HTTP/1.1\r\n\r\n"] {
            assert!(connect_req(ep_tunnel.port(), ok).await.1.starts_with("HTTP/1.1 200"), "expected 200 for {ok}");
        }
        ep_task.await.unwrap();
        assert_eq!(*ep_seen.lock().unwrap(), vec![("testnet.zec.rocks".into(), 443), ("lwd.testnet.example".into(), 9067)]);
        ep_tunnel.stop();

        struct MockClip { seq: AtomicU64, contents: Mutex<Option<String>> }
        impl ClipboardBacking for MockClip {
            fn write_secret(&self, text: &str, _: bool) -> Result<u64, String> { *self.contents.lock().unwrap() = Some(text.into()); Ok(self.seq.fetch_add(1, Ordering::SeqCst) + 1) }
            fn current_marker(&self) -> u64 { self.seq.load(Ordering::SeqCst) }
            fn clear(&self) -> Result<(), String> { *self.contents.lock().unwrap() = None; self.seq.fetch_add(1, Ordering::SeqCst); Ok(()) }
        }
        let backing = Arc::new(MockClip { seq: AtomicU64::new(1), contents: Mutex::new(None) });
        let guard = Arc::new(AutoClearClipboard::new(backing.clone(), Duration::from_millis(25)));
        guard.copy_with_auto_clear("secret-phrase", true).unwrap(); assert_eq!(backing.contents.lock().unwrap().as_deref(), Some("secret-phrase"));
        tokio::time::sleep(Duration::from_millis(60)).await; assert_eq!(*backing.contents.lock().unwrap(), None);
        guard.copy_with_auto_clear("secret-phrase-2", true).unwrap();
        *backing.contents.lock().unwrap() = Some("user-unrelated-text".into()); backing.seq.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(60)).await; assert_eq!(backing.contents.lock().unwrap().as_deref(), Some("user-unrelated-text"));
        guard.copy_with_auto_clear("0zk1234", false).unwrap(); assert!(guard.clear_now_if_owned() && backing.contents.lock().unwrap().is_none());
    }
}
