//! Dev-gated Tauri v2 integration for Cloak's shared `cloak-wallet` Rust engine:
//! SHA-256 fail-closed sidecar verification, sandboxed child + Job Object,
//! loopback HTTP `CONNECT :443` host-allowlist tunnel over Tor SOCKS5 (`IsolateSOCKSAuth` + `ATYP=0x03`),
//! JSON-RPC protocol framing, 30s guarded clipboard auto-clear, and unified Phase 2-4 IPC dispatch.
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cloak_core::{
    ProcessJobObject, SecurityProfile as CoreSecurityProfile, constant_time_eq, sha256_file_hex,
    write_owner_only_atomically,
};
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use zeroize::Zeroizing;
use crate::clipboard_guard::{AutoClearClipboard, SystemClipboardBacking};
use crate::shielded_hw::{
    EngineHardwareDeriveReply, HW_CUSTODY_MODEL, HW_DISCLOSURE_SUMMARY, HardwareCustodyError,
    HardwareCustodyMetadataDto, HardwareDeriveRequestDto, HardwareDeriveResultDto,
    HardwareDeviceDto, HardwareDevicesResponseDto, HardwareTransport, HardwareVendor,
    LeanPcsWhirRequestDto, SweepEphemeralRequestDto, WindowsUsbHidEnumerator,
    clear_custody_metadata, evaluate_hardware_policy, hardware_challenge_message,
    hardware_derivation_path, hardware_minimum_versions_json, load_custody_metadata,
    scan_local_hardware_devices, validate_hardware_derive_request,
    validate_sweep_destination_is_0zk, wrap_hardware_derived_seed_in_vault,
};
use crate::shielded_phase3::{
    AiFundVerificationPolicy, PendingPhase3Quote, Phase2DataStatus, Phase3ExecutionLedger,
    PrivateAiFundExecuteRequestDto, PrivateAiFundQuoteDto, PrivateAiFundQuoteRequestDto,
    PrivateAiFundQuoteResponseDto, PrivateSwapExecuteRequestDto, PrivateSwapQuoteDto,
    PrivateSwapQuoteRequestDto, PrivateSwapQuoteResponseDto, ShieldedChainId,
    ShieldedWalletNetwork, SwapVerificationPolicy, fallback_supported_chains, network_name_serde,
    normalize_eip55_address, verify_private_ai_fund_quote, verify_private_swap_quote,
};
use crate::wallet_vault::{ShieldedSecret, ShieldedWalletVault, WalletVaultError};
use crate::{AppError, CloakRuntime};
pub const EVENT_SHIELDED_WALLET_PROGRESS: &str = "cloak://shielded-wallet-progress";
const TUNNEL_HEAD_LIMIT: usize = 8192;
const CLIPBOARD_CLEAR_DELAY: Duration = Duration::from_secs(30);
const POOL_DISCLAIMER: &str = "Event counts reflect shielded pool activity in each amount bucket, not distinct depositors. One participant or relayer can produce multiple events.";
const BAD_WALLET_REPLY: &str = "The wallet sent an answer Cloak couldn’t read.";
const WALLET_STOPPED: &str = "The wallet stopped unexpectedly. Try again.";
const COMMON_ALLOWED_SERVICES: &[&str] = &[
    "rail-squid.squids.live", "ppoi.fdi.network", "raw.githubusercontent.com",
    "api.cow.fi", "app.across.to", "iris-api.circle.com",
    "api-v2.0xbow.io", "api-dev.0xbow.io",
    "relayer-v2-prod-149184580131.us-east1.run.app", "relayer-v2-staging-149184580131.us-east1.run.app",
    "gateway.pinata.cloud",
];
// ---------------------------------------------------------------------------
// Network Config, Dev Gate, SecurityProfile Policy & Sidecar SHA-256 Verifier
// ---------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct ShieldedWalletNetworkConfig {
    pub network_json: Value, pub allowed_hosts: HashSet<String>, pub test_chain_port: Option<u16>, pub state_suffix: String,
}
fn build_network_config(net: ShieldedWalletNetwork, test_chain_file: &Path) -> Result<ShieldedWalletNetworkConfig, AppError> {
    let rpc_host = match net {
        ShieldedChainId::Ethereum => Some("ethereum-rpc.publicnode.com"),
        ShieldedChainId::Arbitrum => Some("arbitrum-one-rpc.publicnode.com"),
        ShieldedChainId::Polygon => Some("polygon-bor-rpc.publicnode.com"),
        ShieldedChainId::Base => Some("base-rpc.publicnode.com"),
        ShieldedChainId::Arc => Some("rpc.arc.network"),
        ShieldedChainId::Tempo => Some("rpc.tempo.xyz"),
        ShieldedChainId::Sepolia => Some("ethereum-sepolia-rpc.publicnode.com"),
        ShieldedChainId::LocalTestchain => None,
    };
    if let Some(host) = rpc_host {
        let cid = net.raw_id();
        let mut hosts: HashSet<String> = COMMON_ALLOWED_SERVICES.iter().map(|&h| h.into()).collect();
        hosts.insert(host.into());
        return Ok(ShieldedWalletNetworkConfig {
            network_json: json!({ "chainID": cid, "rpc": format!("https://{host}") }),
            allowed_hosts: hosts, test_chain_port: None, state_suffix: format!("-{cid}"),
        });
    }
    let bad = || AppError::Storage("Cloak couldn’t read the test chain’s details.".into());
    let raw = fs::read(test_chain_file).map_err(|e| if e.kind() == io::ErrorKind::NotFound { AppError::InvalidInput("Start the test chain first.".into()) } else { bad() })?;
    let parsed: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
    let chain_id = parsed.get("chainID").and_then(Value::as_u64).filter(|&id| id == 31_337).ok_or_else(bad)?;
    let rpc = parsed.get("rpc").and_then(Value::as_str).ok_or_else(bad)?;
    let instance = parsed.get("instance").and_then(Value::as_str).filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(bad)?;
    let port = rpc.strip_prefix("http://127.0.0.1:").and_then(|s| s.split('/').next()?.parse().ok()).ok_or_else(bad)?;
    Ok(ShieldedWalletNetworkConfig {
        network_json: json!({ "chainID": chain_id, "rpc": rpc, "testChain": parsed }),
        allowed_hosts: HashSet::from(["raw.githubusercontent.com".into()]),
        test_chain_port: Some(port), state_suffix: format!("-{chain_id}-{instance}"),
    })
}
camel_enum!(pub enum TransportModeDto { Offline, Tor, TorRequiredUnavailable, DirectDegraded });
camel_struct!(pub struct ShieldedWalletDevStatusDto {
    pub enabled: bool, pub dev_toggle_available: bool, pub gate_source: String,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>,
});
fn env_truthy(val: &str) -> bool { matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on") }
pub fn compile_or_env_dev_flag() -> Option<&'static str> {
    if option_env!("CLOAK_SHIELDED_WALLET_DEV").is_some_and(env_truthy) { Some("compile-flag") }
    else if std::env::var("CLOAK_SHIELDED_WALLET_DEV").ok().as_deref().is_some_and(env_truthy) { Some("env") }
    else { None }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalletNetworkPolicy { Offline, TorSocks5(SocketAddr), DirectDegraded }
impl WalletNetworkPolicy {
    pub fn transport_mode(self) -> TransportModeDto {
        match self { Self::Offline => TransportModeDto::Offline, Self::TorSocks5(_) => TransportModeDto::Tor, Self::DirectDegraded => TransportModeDto::DirectDegraded }
    }
}
pub fn resolve_network_policy(profile: CoreSecurityProfile, token_tor_enabled: bool, tor_socks: Option<SocketAddr>) -> Result<WalletNetworkPolicy, AppError> {
    match profile {
        CoreSecurityProfile::LocalOnly => Ok(WalletNetworkPolicy::Offline),
        CoreSecurityProfile::AnonCloud => tor_socks.map(WalletNetworkPolicy::TorSocks5).ok_or_else(|| AppError::SecurityProfileBlocked("Anon Private Cloud requires Tor to be running before Cloak Private Funds can connect.".into())),
        CoreSecurityProfile::PrivateCloud => match tor_socks {
            Some(addr) => Ok(WalletNetworkPolicy::TorSocks5(addr)),
            None if token_tor_enabled => Err(AppError::SecurityProfileBlocked("Tor routing is required by your Firewall settings, but Tor is not running. Start Tor in Private Cloud first.".into())),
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
pub fn locate_wallet_sidecar() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CLOAK_WALLET_BIN") {
        let p = PathBuf::from(custom.trim());
        if p.is_file() { return Some(p); }
    }
    let triple = if cfg!(all(target_os = "windows", target_arch = "x86_64")) { "x86_64-pc-windows-msvc" }
        else if cfg!(all(target_os = "windows", target_arch = "aarch64")) { "aarch64-pc-windows-msvc" }
        else if cfg!(all(target_os = "macos", target_arch = "aarch64")) { "aarch64-apple-darwin" }
        else if cfg!(all(target_os = "macos", target_arch = "x86_64")) { "x86_64-apple-darwin" }
        else if cfg!(all(target_os = "linux", target_arch = "aarch64")) { "aarch64-unknown-linux-gnu" }
        else { "x86_64-unknown-linux-gnu" };
    let names = if cfg!(windows) { [format!("cloak-wallet-{triple}.exe"), "cloak-wallet.exe".into()] } else { [format!("cloak-wallet-{triple}"), "cloak-wallet".into()] };
    if let Ok(exe) = std::env::current_exe() && let Some(exe_dir) = exe.parent() {
        #[allow(unused_mut)]
        let mut dirs = vec![exe_dir.to_path_buf(), exe_dir.join("binaries"), exe_dir.join("..").join("Resources").join("binaries")];
        #[cfg(target_os = "linux")]
        dirs.extend([
            "../lib/Regents Cloak/binaries", "../lib/regents-cloak/binaries",
            "../lib/Regents Cloak", "../lib/regents-cloak",
        ].into_iter().map(|r| exe_dir.join(r)));
        for dir in dirs {
            for name in &names { let c = dir.join(name); if c.is_file() { return Some(c); } }
        }
    }
    #[cfg(target_os = "linux")]
    for base in ["/usr/lib/Regents Cloak/binaries", "/usr/lib/regents-cloak/binaries"] {
        for name in &names { let c = Path::new(base).join(name); if c.is_file() { return Some(c); } }
    }
    let bin = if cfg!(windows) { "cloak-wallet.exe" } else { "cloak-wallet" };
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() { roots.push(cwd); }
    if let Ok(exe) = std::env::current_exe() && let Some(p) = exe.parent() { roots.push(p.to_path_buf()); }
    for mut dir in roots {
        for _ in 0..6 {
            let staged = dir.join("windows/src-tauri/target/cloud-binaries").join(bin);
            if staged.is_file() { return Some(staged); }
            if !dir.pop() { break; }
        }
    }
    None
}
fn is_valid_sha256_hex(raw: &str) -> bool { raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit()) }
fn parse_checksum_manifest(contents: &str, file_name: &str) -> Option<String> {
    for line in contents.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        if !is_valid_sha256_hex(hash) { continue; }
        match parts.next() {
            None => return Some(hash.to_ascii_lowercase()),
            Some(entry) => {
                let cleaned = entry.trim_start_matches('*');
                let base = Path::new(cleaned).file_name().and_then(|n| n.to_str()).unwrap_or(cleaned);
                if base.eq_ignore_ascii_case(file_name) || base.eq_ignore_ascii_case("cloak-wallet.exe") || base.eq_ignore_ascii_case("cloak-wallet") {
                    return Some(hash.to_ascii_lowercase());
                }
            }
        }
    }
    None
}
fn expected_sha256_for_sidecar(path: &Path, allow_env: bool) -> Option<String> {
    if let Some(pin) = crate::pins::expected_sha256(crate::pins::PINS, crate::pins::WALLET) {
        if is_valid_sha256_hex(pin) { return Some(pin.to_ascii_lowercase()); }
    }
    if let Some(p) = option_env!("CLOAK_WALLET_SHA256").map(str::trim).filter(|h| is_valid_sha256_hex(h)) { return Some(p.to_ascii_lowercase()); }
    if allow_env && let Ok(e) = std::env::var("CLOAK_SHIELDED_WALLET_SHA256") && is_valid_sha256_hex(e.trim()) { return Some(e.trim().to_ascii_lowercase()); }
    let (file_name, parent) = (path.file_name()?.to_str()?, path.parent()?);
    for m in ["cloak-wallet.sha256", "sidecar-checksums.sha256"] {
        let mp = parent.join(m);
        if fs::symlink_metadata(&mp).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
            && let Ok(c) = fs::read_to_string(&mp) && let Some(h) = parse_checksum_manifest(&c, file_name)
        { return Some(h); }
    }
    None
}
pub fn verify_sidecar_sha256(path: &Path, expected_hex: Option<&str>) -> Result<VerifiedSidecar, AppError> {
    let meta = fs::symlink_metadata(path).map_err(|_| AppError::Runtime("cloak-wallet sidecar binary was not found on disk.".into()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AppError::Runtime("Refusing to launch cloak-wallet: binary path is not a regular file.".into()));
    }
    let expected = expected_hex.map(str::trim).filter(|h| is_valid_sha256_hex(h)).ok_or_else(|| {
        AppError::Runtime("Refusing to launch cloak-wallet: missing SHA-256 verification digest.".into())
    })?.to_ascii_lowercase();
    let actual = sha256_file_hex(path).map_err(|_| AppError::Runtime("Could not read cloak-wallet binary for integrity check.".into()))?;
    if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
        return Err(AppError::Runtime("Refusing to launch cloak-wallet: SHA-256 integrity verification failed.".into()));
    }
    Ok(VerifiedSidecar { path: path.to_path_buf(), sha256_hex: actual })
}
// ---------------------------------------------------------------------------
// Loopback Host-Allowlist Tunnel (HTTP CONNECT :443 -> Tor SOCKS5 / Direct)
// ---------------------------------------------------------------------------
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
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await
            .map_err(|_| AppError::Runtime("Cloak couldn’t open a loopback connection for the wallet. Try again.".into()))?;
        let port = listener.local_addr().map_err(|_| AppError::Runtime("Could not read wallet tunnel port.".into()))?.port();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => if *shutdown_rx.borrow() { break; },
                    accepted = listener.accept() => match accepted {
                        Ok((client, peer)) if peer.ip().is_loopback() => {
                            let (eps, ports) = (Arc::clone(&normalized), Arc::clone(&allowed_ports));
                            tokio::spawn(async move { handle_tunnel_client(client, eps, ports, upstream).await; });
                        }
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
pub(crate) fn is_valid_domain_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && host.parse::<IpAddr>().is_err() && host.split('.').all(|l| {
        !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest { pub host: String, pub port: u16, pub circuit_tag: Option<String> }
pub fn parse_connect_request(head: &[u8]) -> Option<ConnectRequest> {
    parse_connect_request_with_ports(head, &HashSet::from([443]))
}
pub fn parse_connect_request_with_ports(head: &[u8], allowed_ports: &HashSet<u16>) -> Option<ConnectRequest> {
    let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, authority, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || method != "CONNECT" || version != "HTTP/1.1" { return None; }
    let (host_raw, port_raw) = authority.rsplit_once(':')?;
    let port: u16 = port_raw.parse().ok()?;
    let host = host_raw.to_ascii_lowercase();
    if port == 0 || !allowed_ports.contains(&port) || !is_valid_domain_host(&host) { return None; }
    let mut circuit_tag = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') && name.trim().eq_ignore_ascii_case("proxy-authorization") {
            let trimmed = val.trim();
            if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("basic ")
                && let Ok(decoded) = BASE64.decode(trimmed[6..].trim()) && let Ok(creds) = std::str::from_utf8(&decoded)
            {
                let raw_user = creds.split_once(':').map_or(creds, |(u, _)| u);
                let s: String = raw_user.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(96).collect();
                if !s.is_empty() { circuit_tag = Some(s); break; }
            }
        }
    }
    Some(ConnectRequest { host, port, circuit_tag })
}
fn isolation_credentials(circuit_tag: Option<&str>) -> (String, String) {
    let mut nonce = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let nonce_hex = hex::encode(nonce);
    let sanitized: String = circuit_tag.unwrap_or("cloak").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect();
    let tag = if sanitized.is_empty() { "cloak" } else { &sanitized };
    (format!("sw-{tag}-{}", &nonce_hex[..16]), nonce_hex[16..].into())
}
async fn handle_tunnel_client(mut client: TcpStream, allowed_endpoints: Arc<HashSet<TunnelEndpoint>>, allowed_ports: Arc<HashSet<u16>>, upstream_mode: TunnelUpstream) {
    let (mut buf, mut chunk) = (Vec::with_capacity(1024), [0u8; 1024]);
    let head_end = loop {
        if buf.len() >= TUNNEL_HEAD_LIMIT { let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await; return; }
        match tokio::time::timeout(Duration::from_secs(10), client.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => {
                buf.extend_from_slice(&chunk[..n.min(TUNNEL_HEAD_LIMIT - buf.len())]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos; }
            }
            _ => return,
        }
    };
    let Some(req) = parse_connect_request_with_ports(&buf[..head_end], &allowed_ports)
        .filter(|r| allowed_endpoints.contains(&TunnelEndpoint { host: r.host.clone(), port: r.port })) else {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        return;
    };
    let upstream_res = match upstream_mode {
        TunnelUpstream::TorSocks5(socks) => dial_socks5_domain(socks, &req.host, req.port, req.circuit_tag.as_deref()).await,
        TunnelUpstream::Direct => tokio::time::timeout(Duration::from_secs(20), TcpStream::connect((req.host.as_str(), req.port))).await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "upstream dial timeout")).and_then(|r| r),
    };
    let Ok(mut upstream) = upstream_res else { let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await; return; };
    if client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.is_err() { return; }
    let early = &buf[(head_end + 4)..];
    if !early.is_empty() && upstream.write_all(early).await.is_err() { return; }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}
async fn read_exact_to(stream: &mut TcpStream, buf: &mut [u8], secs: u64, msg: &str) -> io::Result<()> {
    tokio::time::timeout(Duration::from_secs(secs), stream.read_exact(buf)).await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, msg))?.map(|_| ())
}
async fn dial_socks5_domain(socks_addr: SocketAddr, host: &str, port: u16, circuit_tag: Option<&str>) -> io::Result<TcpStream> {
    let hb = host.as_bytes();
    if hb.is_empty() || hb.len() > 255 { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid SOCKS5 hostname length")); }
    let mut stream = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(socks_addr)).await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Tor SOCKS5 connect timeout"))??;
    stream.write_all(&[0x05, 0x01, 0x02]).await?;
    let mut resp = [0u8; 2];
    read_exact_to(&mut stream, &mut resp, 15, "Tor SOCKS5 greeting timeout").await?;
    if resp != [0x05, 0x02] { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Tor SOCKS5 proxy rejected IsolateSOCKSAuth authentication method")); }
    let (user, pass) = isolation_credentials(circuit_tag);
    let mut auth = Vec::with_capacity(3 + user.len() + pass.len());
    auth.extend_from_slice(&[0x01, user.len() as u8]); auth.extend_from_slice(user.as_bytes());
    auth.push(pass.len() as u8); auth.extend_from_slice(pass.as_bytes());
    stream.write_all(&auth).await?;
    read_exact_to(&mut stream, &mut resp, 15, "Tor SOCKS5 auth timeout").await?;
    if resp != [0x01, 0x00] { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Tor SOCKS5 proxy rejected isolation credentials")); }
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hb.len() as u8]);
    req.extend_from_slice(hb); req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;
    let mut hdr = [0u8; 4];
    read_exact_to(&mut stream, &mut hdr, 30, "Tor SOCKS5 connect reply timeout").await?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 { return Err(io::Error::new(io::ErrorKind::ConnectionRefused, format!("Tor SOCKS5 connect failed (code 0x{:02x})", hdr[1]))); }
    let drain_len = match hdr[3] {
        0x01 => 6, 0x04 => 18,
        0x03 => {
            let mut len = [0u8; 1];
            read_exact_to(&mut stream, &mut len, 15, "Tor SOCKS5 bound domain length timeout").await?;
            (len[0] as usize) + 2
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid SOCKS5 bound address type")),
    };
    let mut drain = vec![0u8; drain_len];
    read_exact_to(&mut stream, &mut drain, 15, "Tor SOCKS5 bound address timeout").await?;
    Ok(stream)
}
// ---------------------------------------------------------------------------
// Core Protocol Types & Direct Phase 2 Value Normalizers
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ShieldedAction {
    Deposit { token: Option<String>, amount: String },
    Send { token: Option<String>, amount: String, to: String },
    Withdraw { token: Option<String>, amount: String, to: String },
}
impl ShieldedAction {
    pub fn matches(&self, other: &Self) -> bool {
        let opt_eq = |a: Option<&str>, b: Option<&str>| match (a, b) { (None, None) => true, (Some(x), Some(y)) => x.eq_ignore_ascii_case(y), _ => false };
        match (self, other) {
            (Self::Deposit { token: t1, amount: a1 }, Self::Deposit { token: t2, amount: a2 }) => a1 == a2 && opt_eq(t1.as_deref(), t2.as_deref()),
            (Self::Send { token: t1, amount: a1, to: to1 }, Self::Send { token: t2, amount: a2, to: to2 })
            | (Self::Withdraw { token: t1, amount: a1, to: to1 }, Self::Withdraw { token: t2, amount: a2, to: to2 }) => {
                a1 == a2 && opt_eq(t1.as_deref(), t2.as_deref()) && to1.eq_ignore_ascii_case(to2)
            }
            _ => false,
        }
    }
}
camel_struct!(pub struct ShieldedOpenedDto {
    #[serde(rename = "walletID", alias = "walletId")] pub wallet_id: String,
    pub private_address: String, pub public_address: Option<String>, pub can_send: bool, pub snapshot: Option<Value>,
    #[serde(default, alias = "syncedBlock", alias = "synced_block")] pub synced_checkpoint_block: Option<u64>,
    #[serde(default)] pub poi_posture: Option<String>,
    #[serde(default)] pub artifacts: Option<Value>,
});
camel_struct!(pub struct ShieldedWalletStatusDto {
    pub dev_enabled: bool, pub has_wallet: bool,
    #[serde(with = "network_name_serde")] pub network: ShieldedWalletNetwork,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>, pub is_open: bool,
    pub opened: Option<ShieldedOpenedDto>, pub snapshot: Option<Value>, pub saved_at: Option<String>,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub locked: bool, pub lock_reason: Option<String>,
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShieldedProgressEventDto {
    Block { block: u64, target: u64 },
    Step { step: String },
    Artifact { circuit: String, done: u32, total: u32 },
    Locked { reason: String },
}
camel_struct!(pub struct ShieldedQuoteHandleDto { pub quote_id: String, pub quote: Value });
camel_struct!(pub struct ShieldedActivityEntryDto {
    pub id: String, pub timestamp: String, pub kind: String, #[serde(default)] pub token: Option<String>,
    pub symbol: String, pub decimals: u8, pub amount_units: String, #[serde(default)] pub fee_units: Option<String>,
    #[serde(default)] pub counterparty: Option<String>, #[serde(default)] pub tx_hash: Option<String>,
    #[serde(default)] pub block_number: Option<u64>, pub status: String, #[serde(default)] pub memo: Option<String>,
});
fn v_get<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> { keys.iter().find_map(|k| v.get(*k)).filter(|x| !x.is_null()) }
fn v_str(v: &Value, keys: &[&str]) -> Option<String> { v_get(v, keys).and_then(Value::as_str).map(str::to_string).filter(|s| !s.trim().is_empty()) }
fn v_u64(v: &Value, keys: &[&str]) -> Option<u64> { v_get(v, keys).and_then(|x| x.as_u64().or_else(|| x.as_i64().and_then(|n| u64::try_from(n).ok()))) }
fn v_i64(v: &Value, keys: &[&str]) -> Option<i64> { v_get(v, keys).and_then(Value::as_i64) }
fn default_decimals_for_symbol(symbol: &str) -> u8 {
    match symbol.trim().to_ascii_uppercase().as_str() { "USDC" | "USDT" | "USDC.E" => 6, "WBTC" => 8, _ => 18 }
}
fn decimal_to_units(decimal: &str, decimals: u8) -> String {
    let trimmed = decimal.trim().trim_start_matches('+');
    if trimmed.is_empty() || trimmed.starts_with('-') { return "0".into(); }
    let (w_raw, f_raw) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    let whole: String = w_raw.chars().filter(char::is_ascii_digit).collect();
    let frac: String = f_raw.chars().filter(char::is_ascii_digit).collect();
    let dec = usize::from(decimals);
    let mut padded: String = frac.chars().take(dec).collect();
    while padded.len() < dec { padded.push('0'); }
    let combined = format!("{}{padded}", if whole.is_empty() { "0" } else { &whole });
    let stripped = combined.trim_start_matches('0');
    if stripped.is_empty() { "0".into() } else { stripped.into() }
}
fn unix_to_rfc3339(ts: i64) -> Option<String> {
    (ts > 0).then(|| chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())).flatten()
}
fn resolve_sym_dec(v: &Value) -> (String, u8) {
    let sym = v_str(v, &["symbol", "tokenSymbol", "token_symbol"]).unwrap_or_else(|| "ETH".into());
    let dec = v_u64(v, &["decimals"]).and_then(|d| u8::try_from(d).ok()).unwrap_or_else(|| default_decimals_for_symbol(&sym));
    (sym, dec)
}
fn pool_stats_unavailable(net: ShieldedWalletNetwork, reason: String) -> Value {
    json!({ "status": "unavailable", "reason": reason, "network": net.network_name(), "asOfBlock": null, "updatedAt": null, "isStale": false, "staleReason": null, "buckets": [], "totalShieldedEvents": 0, "disclaimer": POOL_DISCLAIMER })
}
fn normalize_pool_stats(p: &Value, network: ShieldedWalletNetwork) -> Value {
    let buckets: Vec<Value> = p.get("buckets").and_then(Value::as_array).into_iter().flatten().map(|b| {
        let (symbol, decimals) = resolve_sym_dec(b);
        let disp = v_str(b, &["bucketAmountDecimal", "bucket_amount_decimal"]).unwrap_or_else(|| "0".into());
        let amount_units = v_str(b, &["amountUnits", "amount_units"]).unwrap_or_else(|| decimal_to_units(&disp, decimals));
        let label = v_str(b, &["label"]).unwrap_or_else(|| format!("{disp} {symbol}"));
        json!({
            "token": v_str(b, &["token"]), "symbol": symbol, "label": label, "amountUnits": amount_units, "decimals": decimals,
            "depositCount": v_u64(b, &["depositCount", "deposit_count"]).unwrap_or(0),
            "withdrawCount": v_u64(b, &["withdrawCount", "withdraw_count", "exitCount", "exit_count"]).unwrap_or(0),
            "recent24hCount": v_u64(b, &["recent24hCount", "recent_24h_count"]).unwrap_or(0),
        })
    }).collect();
    let as_of_unix = v_i64(p, &["asOfUnix", "as_of_unix"]);
    let updated_at = v_str(p, &["updatedAt", "updated_at"]).or_else(|| as_of_unix.and_then(unix_to_rfc3339));
    let is_stale = v_get(p, &["isStale", "is_stale"]).and_then(Value::as_bool).unwrap_or_else(|| {
        matches!((as_of_unix, v_i64(p, &["staleAfterSeconds", "stale_after_seconds"])), (Some(a), Some(s)) if s > 0 && chrono::Utc::now().timestamp().saturating_sub(a) > s)
    });
    let total = v_u64(p, &["totalShieldedEvents", "total_shielded_events"]).unwrap_or_else(|| {
        buckets.iter().map(|b| b["depositCount"].as_u64().unwrap_or(0).saturating_add(b["withdrawCount"].as_u64().unwrap_or(0))).sum()
    });
    let token_stats = v_get(p, &["tokenStats", "token_stats", "tokens"]).cloned();
    let has_tokens = token_stats.as_ref().and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    json!({
        "status": if buckets.is_empty() && !has_tokens { "empty" } else { "available" },
        "reason": null,
        "network": network.network_name(), "asOfBlock": v_u64(p, &["asOfBlock", "as_of_block"]),
        "updatedAt": updated_at, "isStale": is_stale, "staleReason": v_str(p, &["staleReason", "stale_reason"]),
        "buckets": buckets, "totalShieldedEvents": total, "disclaimer": v_str(p, &["disclaimer"]).unwrap_or_else(|| POOL_DISCLAIMER.into()),
        "protocol": v_str(p, &["protocol"]),
        "tokenStats": token_stats,
        "aspApprovedLeafCount": v_u64(p, &["aspApprovedLeafCount", "asp_approved_leaf_count"]),
    })
}
fn normalize_notes(p: &Value) -> Value {
    let notes: Vec<Value> = p.get("notes").and_then(Value::as_array).into_iter().flatten().filter_map(|n| {
        let id = v_str(n, &["id"])?;
        let (symbol, decimals) = resolve_sym_dec(n);
        let amount_units = v_str(n, &["amountUnits", "amount_units"]).unwrap_or_else(|| decimal_to_units(&v_str(n, &["amountDecimal", "amount_decimal"]).unwrap_or_else(|| "0".into()), decimals));
        let (mut unlocks_at, mut tx_hash) = (v_str(n, &["unlocksAt", "unlocks_at"]), v_str(n, &["txHash", "tx_hash"]));
        let legacy_state = || match v_str(n, &["lockState", "lock_state"]).as_deref() {
            Some("poiStandby" | "poi_standby") => "poiStandby",
            Some("inFlightBroadcast" | "in_flight_broadcast") => "inFlightBroadcast",
            Some("unconfirmedBlock" | "unconfirmed_block") => "unconfirmedBlock",
            _ => "spendable",
        };
        let (lock_state, lock_reason) = match v_get(n, &["lockReason", "lock_reason"]) {
            Some(Value::Object(obj)) => match obj.get("kind").and_then(Value::as_str).unwrap_or("") {
                "spent" => return None,
                "spendable" => ("spendable", "Cleared Private Proof of Innocence standby and ready to spend.".into()),
                "poiStandby" => {
                    if unlocks_at.is_none() { unlocks_at = v_i64(&Value::Object(obj.clone()), &["standbyEndsAtUnix", "standby_ends_at_unix"]).and_then(unix_to_rfc3339); }
                    let rem = v_i64(&Value::Object(obj.clone()), &["remainingSeconds", "remaining_seconds"]).unwrap_or(0).max(0);
                    ("poiStandby", format!("Waiting for Private Proof of Innocence standby window ({} min remaining).", (rem + 59) / 60))
                }
                "inFlightBroadcast" => {
                    if tx_hash.is_none() { tx_hash = v_str(&Value::Object(obj.clone()), &["txRef", "tx_ref"]); }
                    ("inFlightBroadcast", "Broadcast in flight; awaiting inclusion on-chain.".into())
                }
                "unconfirmedBlock" => (
                    "unconfirmedBlock",
                    format!("Awaiting block confirmations ({}/{}).", v_i64(&Value::Object(obj.clone()), &["confirmations"]).unwrap_or(0), v_i64(&Value::Object(obj.clone()), &["required"]).unwrap_or(0)),
                ),
                _ => (legacy_state(), "Spendable".into()),
            },
            Some(Value::String(text)) => (legacy_state(), text.clone()),
            _ => (legacy_state(), "Spendable".into()),
        };
        Some(json!({
            "id": id, "token": v_str(n, &["token"]).unwrap_or_else(|| symbol.clone()), "symbol": symbol,
            "decimals": decimals, "amountUnits": amount_units, "lockState": lock_state, "lockReason": lock_reason,
            "unlocksAt": unlocks_at, "blockNumber": v_u64(n, &["blockNumber", "block_number"]),
            "commitmentShort": v_str(n, &["commitmentShort", "commitment_short", "commitmentPrefix", "commitment_prefix"]),
            "txHash": tx_hash,
        }))
    }).collect();
    json!({ "status": if notes.is_empty() { "empty" } else { "available" }, "reason": null, "asOfBlock": v_u64(p, &["asOfBlock", "as_of_block"]), "notes": notes })
}
fn normalize_activity(p: &Value) -> Value {
    let entries: Vec<Value> = p.get("entries").and_then(Value::as_array).into_iter().flatten().filter_map(|e| {
        let (id, raw_kind, status) = (v_str(e, &["id"])?, v_str(e, &["kind"])?, v_str(e, &["status"])?);
        let kind = match raw_kind.as_str() {
            "shield" => "deposit".to_owned(),
            "privateTransfer" | "private_transfer" => "send".to_owned(),
            "unshield" => "withdraw".to_owned(),
            _ => raw_kind,
        };
        let (symbol, decimals) = resolve_sym_dec(e);
        let amount_units = v_str(e, &["amountUnits", "amount_units"]).unwrap_or_else(|| decimal_to_units(&v_str(e, &["amountDecimal", "amount_decimal"]).unwrap_or_else(|| "0".into()), decimals));
        let fee_units = v_str(e, &["feeUnits", "fee_units"]).or_else(|| v_str(e, &["feeDecimal", "fee_decimal"]).map(|d| decimal_to_units(&d, decimals)));
        let timestamp = v_str(e, &["timestamp"]).or_else(|| v_i64(e, &["timestampUnix", "timestamp_unix"]).and_then(unix_to_rfc3339)).unwrap_or_default();
        let memo = v_str(e, &["memo"]).or_else(|| v_str(e, &["broadcastMode", "broadcast_mode"]).map(|m| format!("Broadcast: {m}")));
        Some(json!({
            "id": id, "timestamp": timestamp, "kind": kind, "token": v_str(e, &["token"]), "symbol": symbol,
            "decimals": decimals, "amountUnits": amount_units, "feeUnits": fee_units,
            "counterparty": v_str(e, &["counterparty", "counterpartyLabel", "counterparty_label"]),
            "txHash": v_str(e, &["txHash", "tx_hash"]), "blockNumber": v_u64(e, &["blockNumber", "block_number"]),
            "status": status, "memo": memo,
        }))
    }).collect();
    json!({ "status": if entries.is_empty() { "empty" } else { "available" }, "reason": null, "entries": entries })
}
// ---------------------------------------------------------------------------
// Engine Transport Seam & JSON-RPC Client
// ---------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct EngineFailure { pub code: String, pub message: String }
impl std::fmt::Display for EngineFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{} ({})", self.message, self.code) }
}
pub enum EngineCallError { Failure(EngineFailure), Transport(String) }
impl From<EngineCallError> for AppError {
    fn from(v: EngineCallError) -> Self { match v { EngineCallError::Failure(f) => AppError::Runtime(f.message), EngineCallError::Transport(m) => AppError::Runtime(m) } }
}
pub type ProgressSink = dyn Fn(ShieldedProgressEventDto) + Send + Sync;
pub trait WalletEngineTransport: Send {
    fn request(&mut self, request_line: Zeroizing<Vec<u8>>, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError>;
    fn is_alive(&mut self) -> bool;
    fn stop(&mut self);
    fn child_pid(&self) -> Option<u32> { None }
    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { None }
}
fn build_sidecar_proxy_env(tunnel_port: Option<u16>, test_chain_port: Option<u16>, artifact_port: u16) -> Vec<(&'static str, String)> {
    let mut bypass = Vec::with_capacity(4);
    if let Some(p) = test_chain_port { bypass.extend([format!("127.0.0.1:{p}"), format!("localhost:{p}")]); }
    bypass.extend([format!("127.0.0.1:{artifact_port}"), format!("localhost:{artifact_port}")]);
    let no_proxy = bypass.join(",");
    let mut env = vec![("CLOAK_WALLET_ARTIFACT_PORT", artifact_port.to_string()), ("CLOAK_WALLET_NO_PROXY", no_proxy.clone()), ("NO_PROXY", no_proxy)];
    if let Some(p) = tunnel_port { env.push(("HTTPS_PROXY", format!("http://127.0.0.1:{p}"))); }
    else { env.extend([("HTTPS_PROXY", "http://127.0.0.1:9".into()), ("HTTP_PROXY", "http://127.0.0.1:9".into())]); }
    env
}
pub struct ChildWalletTransport {
    child: Child, stdin: Option<ChildStdin>, stdout: BufReader<ChildStdout>, _job: ProcessJobObject, tunnel: Option<ShieldedWalletTunnel>,
}
impl ChildWalletTransport {
    pub fn spawn(verified: &VerifiedSidecar, tunnel: Option<ShieldedWalletTunnel>, test_chain_port: Option<u16>, data_dir: &Path) -> Result<Self, AppError> {
        let artifact_port = std::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .and_then(|l| l.local_addr()).map(|a| a.port())
            .map_err(|_| AppError::Runtime("Cloak couldn’t reserve a loopback artifact port for the wallet.".into()))?;
        let mut cmd = Command::new(&verified.path);
        cmd.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        cmd.env("CLOAK_APP_SUPPORT_DIR", data_dir);
        cloak_core::configure_child_death_signal(&mut cmd);
        #[cfg(unix)]
        if let Ok(path) = std::env::var("PATH") { cmd.env("PATH", path); }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
            if let Ok(sysroot) = std::env::var("SYSTEMROOT") { cmd.env("SYSTEMROOT", sysroot); }
        }
        for (k, v) in build_sidecar_proxy_env(tunnel.as_ref().map(|t| t.port()), test_chain_port, artifact_port) { cmd.env(k, v); }
        let mut child = cmd.spawn().map_err(|_| AppError::Runtime("The wallet engine couldn’t start.".into()))?;
        let job = match ProcessJobObject::attach_pid(child.id()) {
            Ok(j) => j,
            Err(_) => { let _ = child.kill(); let _ = child.wait(); return Err(AppError::Runtime("Cloak couldn’t isolate the wallet engine process.".into())); }
        };
        let stdin = child.stdin.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime("The wallet engine couldn’t open stdin.".into()) })?;
        let stdout = child.stdout.take().ok_or_else(|| { let _ = child.kill(); AppError::Runtime("The wallet engine couldn’t open stdout.".into()) })?;
        Ok(Self { child, stdin: Some(stdin), stdout: BufReader::new(stdout), _job: job, tunnel })
    }
}
impl WalletEngineTransport for ChildWalletTransport {
    fn request(&mut self, request_line: Zeroizing<Vec<u8>>, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError> {
        let Some(stdin) = self.stdin.as_mut() else { return Err(EngineCallError::Transport(WALLET_STOPPED.into())); };
        if stdin.write_all(&request_line).is_err() || stdin.write_all(b"\n").is_err() || stdin.flush().is_err() {
            self.stop();
            return Err(EngineCallError::Transport(WALLET_STOPPED.into()));
        }
        drop(request_line);
        let mut line_buf = Zeroizing::new(Vec::new());
        loop {
            line_buf.clear();
            match self.stdout.read_until(b'\n', &mut line_buf) {
                Ok(0) | Err(_) => { self.stop(); return Err(EngineCallError::Transport(WALLET_STOPPED.into())); }
                Ok(_) => {
                    while matches!(line_buf.last(), Some(b'\n' | b'\r')) { line_buf.pop(); }
                    let parsed = parse_engine_line(&line_buf);
                    line_buf.clear();
                    match parsed {
                        Ok(EngineLine::Progress(p)) => if let Some(sink) = on_progress { sink(p); },
                        Ok(EngineLine::Ok(val)) => return Ok(val),
                        Ok(EngineLine::Error(f)) => return Err(EngineCallError::Failure(f)),
                        Err(msg) => { self.stop(); return Err(EngineCallError::Transport(msg)); }
                    }
                }
            }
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
    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { self.tunnel.as_ref().map(|t| t.shutdown_handle()) }
}
impl Drop for ChildWalletTransport { fn drop(&mut self) { self.stop(); } }
enum EngineLine { Progress(ShieldedProgressEventDto), Ok(Value), Error(EngineFailure) }
fn parse_engine_line(bytes: &[u8]) -> Result<EngineLine, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| BAD_WALLET_REPLY.to_string())?;
    let map = value.as_object().filter(|m| m.len() == 1).ok_or_else(|| BAD_WALLET_REPLY.to_string())?;
    if let Some(p) = map.get("progress") {
        if let (Some(block), Some(target)) = (p.get("block").and_then(Value::as_u64), p.get("target").and_then(Value::as_u64)) {
            return Ok(EngineLine::Progress(ShieldedProgressEventDto::Block { block, target }));
        }
        if let Some(step) = p.get("step").and_then(Value::as_str) {
            return Ok(EngineLine::Progress(ShieldedProgressEventDto::Step { step: step.into() }));
        }
        if let (Some(circuit), Some(done), Some(total)) = (
            p.get("circuit").and_then(Value::as_str),
            p.get("done").and_then(Value::as_u64),
            p.get("total").and_then(Value::as_u64),
        ) {
            return Ok(EngineLine::Progress(ShieldedProgressEventDto::Artifact { circuit: circuit.into(), done: done as u32, total: total as u32 }));
        }
        return Err(BAD_WALLET_REPLY.into());
    }
    if let Some(ok_val) = map.get("ok") { return Ok(EngineLine::Ok(ok_val.clone())); }
    if let Some(err_val) = map.get("error") {
        let code = err_val.get("code").and_then(Value::as_str).ok_or_else(|| BAD_WALLET_REPLY.to_string())?;
        let message = err_val.get("message").and_then(Value::as_str).ok_or_else(|| BAD_WALLET_REPLY.to_string())?;
        return Ok(EngineLine::Error(EngineFailure { code: code.into(), message: message.into() }));
    }
    Err(BAD_WALLET_REPLY.into())
}
pub struct ShieldedEngineClient { transport: Box<dyn WalletEngineTransport> }
impl ShieldedEngineClient {
    pub fn new(transport: Box<dyn WalletEngineTransport>) -> Self { Self { transport } }
    pub fn is_alive(&mut self) -> bool { self.transport.is_alive() }
    pub fn stop(&mut self) { self.transport.stop(); }
    pub fn child_pid(&self) -> Option<u32> { self.transport.child_pid() }
    pub fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> { self.transport.tunnel_shutdown() }
    fn decode_reply<T: DeserializeOwned>(val: Value, msg: &str) -> Result<T, AppError> {
        serde_json::from_value(val).map_err(|_| AppError::Runtime(msg.into()))
    }
    fn call_simple(&mut self, op: &str, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        Ok(self.transport.request(Zeroizing::new(format!(r#"{{"op":"{op}"}}"#).into_bytes()), on_progress)?)
    }
    fn call_method<Req: Serialize, Resp: DeserializeOwned>(&mut self, ops: &[&str], req: &Req, inner_key: Option<&str>, err_msg: &str) -> Result<Option<Resp>, AppError> {
        let params = serde_json::to_value(req).map_err(|e| AppError::Runtime(e.to_string()))?;
        for &op in ops {
            let mut body = match params.clone() { Value::Object(m) => m, _ => serde_json::Map::new() };
            body.insert("op".into(), Value::String(op.into()));
            let raw = Zeroizing::new(serde_json::to_vec(&Value::Object(body)).map_err(|e| AppError::Runtime(e.to_string()))?);
            match self.transport.request(raw, None) {
                Ok(val) => return Ok(Some(Self::decode_reply(inner_key.and_then(|k| val.get(k).cloned()).unwrap_or(val), err_msg)?)),
                Err(EngineCallError::Failure(f)) if f.code == "invalid-request" || f.code == "unknown-op" => continue,
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }
    pub fn phrase(&mut self) -> Result<Zeroizing<String>, AppError> {
        let ok = self.call_simple("phrase", None)?;
        ok.get("phrase").and_then(Value::as_str).map(|s| Zeroizing::new(s.into())).ok_or_else(|| AppError::Runtime(BAD_WALLET_REPLY.into()))
    }
    pub fn open(&mut self, secret_json_bytes: &[u8], network_json: &Value, state_directory: &Path) -> Result<ShieldedOpenedDto, AppError> {
        let net_s = serde_json::to_string(network_json).map_err(|_| AppError::Runtime("Could not serialize network config.".into()))?;
        let dir_s = serde_json::to_string(&state_directory.to_string_lossy().as_ref()).map_err(|_| AppError::Runtime("Could not serialize state directory.".into()))?;
        let mut req = Zeroizing::new(Vec::with_capacity(64 + secret_json_bytes.len() + net_s.len() + dir_s.len()));
        req.extend_from_slice(br#"{"op":"open","secret":"#); req.extend_from_slice(secret_json_bytes);
        req.extend_from_slice(br#","network":"#); req.extend_from_slice(net_s.as_bytes());
        req.extend_from_slice(br#","stateDirectory":"#); req.extend_from_slice(dir_s.as_bytes()); req.push(b'}');
        Self::decode_reply(self.transport.request(req, None)?, BAD_WALLET_REPLY)
    }
    pub fn sync(&mut self, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> { self.call_simple("sync", on_progress) }
    pub fn faucet(&mut self) -> Result<Value, AppError> { self.call_simple("faucet", None) }
    pub fn quote(&mut self, action: &ShieldedAction) -> Result<Value, AppError> {
        let req = serde_json::to_vec(&json!({ "op": "quote", "action": action })).map_err(|_| AppError::InvalidInput("Could not encode quote request.".into()))?;
        let raw_quote = self.transport.request(Zeroizing::new(req), None)?;
        let quoted_action: ShieldedAction = Self::decode_reply(raw_quote.get("action").cloned().unwrap_or(Value::Null), BAD_WALLET_REPLY)?;
        if !quoted_action.matches(action) { return Err(AppError::Runtime("The quote didn’t match your request. Review again.".into())); }
        Ok(raw_quote)
    }
    pub fn send(&mut self, raw_quote: &Value, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        let req = serde_json::to_vec(&json!({ "op": "send", "quote": raw_quote })).map_err(|_| AppError::InvalidInput("Could not encode send request.".into()))?;
        Ok(self.transport.request(Zeroizing::new(req), on_progress)?)
    }
    fn unavailable_obj(reason: &str, extra: Value) -> Value {
        let mut map = match extra { Value::Object(m) => m, _ => serde_json::Map::new() };
        map.insert("status".into(), Value::String("unavailable".into()));
        map.insert("reason".into(), Value::String(reason.into()));
        Value::Object(map)
    }
    #[cfg(test)]
    pub fn pool_stats(&mut self, net: ShieldedWalletNetwork) -> Result<Value, AppError> {
        self.pool_stats_with_protocol(net, None)
    }
    pub fn pool_stats_with_protocol(&mut self, net: ShieldedWalletNetwork, protocol: Option<&str>) -> Result<Value, AppError> {
        let params = match protocol { Some(p) if !p.is_empty() => json!({ "protocol": p }), _ => json!({}) };
        Ok(self.call_method::<_, Value>(&["poolStats", "pool_stats"], &params, None, "The wallet returned unreadable pool stats.")?
            .map_or_else(|| pool_stats_unavailable(net, "This cloak-wallet build does not expose pool_stats yet. Pool anonymity buckets will appear automatically once the Phase 2 engine RPC lands.".into()), |p| normalize_pool_stats(&p, net)))
    }
    fn call_with_progress(&mut self, op: &str, params: Value, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        let mut body = match params { Value::Object(m) => m, _ => serde_json::Map::new() };
        body.insert("op".into(), Value::String(op.into()));
        let raw = Zeroizing::new(serde_json::to_vec(&Value::Object(body)).map_err(|e| AppError::Runtime(e.to_string()))?);
        Ok(self.transport.request(raw, on_progress)?)
    }
    pub fn prewarm_artifacts(&mut self, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        self.call_with_progress("prewarm", json!({}), on_progress)
    }
    pub fn stealth_address(&mut self) -> Result<Option<Value>, AppError> {
        self.call_method(&["stealthAddress", "stealth_address"], &json!({}), None, "The wallet returned an unreadable stealth address.")
    }
    pub fn bn254_advisory(&mut self) -> Result<Option<Value>, AppError> {
        self.call_method(&["bn254Advisory", "bn254_advisory"], &json!({}), None, "The wallet returned an unreadable BN254 advisory.")
    }
    pub fn privacy_pools_state(&mut self) -> Result<Option<Value>, AppError> {
        self.call_method(&["privacyPoolsState", "privacy_pools_state"], &json!({}), None, "The wallet returned unreadable Privacy Pools state.")
    }
    pub fn privacy_pools_prewarm(&mut self, circuits: Option<Vec<String>>, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        let params = match circuits { Some(c) => json!({ "circuits": c }), None => json!({}) };
        self.call_with_progress("privacyPoolsPrewarm", params, on_progress)
    }
    pub fn privacy_pools_sync(&mut self) -> Result<Value, AppError> { self.call_simple("privacyPoolsSync", None) }
    pub fn privacy_pools_prepare(&mut self, req: Value) -> Result<Value, AppError> { self.call_with_progress("privacyPoolsPrepare", req, None) }
    pub fn privacy_pools_execute(&mut self, req: Value, on_progress: Option<&ProgressSink>) -> Result<Value, AppError> {
        self.call_with_progress("privacyPoolsExecute", req, on_progress)
    }
    pub fn privacy_pools_reconcile(&mut self, op_id: Option<String>) -> Result<Value, AppError> {
        self.call_with_progress("privacyPoolsReconcile", match op_id { Some(id) => json!({ "opId": id }), None => json!({}) }, None)
    }
    pub fn notes_and_utxos(&mut self) -> Result<Value, AppError> {
        Ok(self.call_method::<_, Value>(&["notesAndUtxos", "notes_and_utxos"], &json!({}), None, "The wallet returned unreadable notes data.")?
            .map_or_else(|| Self::unavailable_obj("This cloak-wallet build does not expose notes_and_utxos yet. Per-note POI lock windows will appear once the Phase 2 engine RPC lands.", json!({ "asOfBlock": null, "notes": [] })), |p| normalize_notes(&p)))
    }
    pub fn activity_history(&mut self) -> Result<Value, AppError> {
        Ok(self.call_method::<_, Value>(&["activityHistory", "activity_history"], &json!({}), None, "The wallet returned unreadable activity history.")?
            .map_or_else(|| Self::unavailable_obj("This cloak-wallet build does not expose activity_history yet. Shielded timeline entries will appear once the Phase 2 engine RPC lands.", json!({ "entries": [] })), |p| normalize_activity(&p)))
    }
    pub fn supported_chains(&mut self) -> Result<Value, AppError> {
        Ok(match self.call_method::<_, Vec<Value>>(&["supportedChains", "supported_chains"], &json!({}), Some("chains"), "The wallet returned an unreadable supported_chains payload.")? {
            Some(chains) => json!({ "status": if chains.is_empty() { "empty" } else { "available" }, "reason": null, "chains": chains, "isFallbackCatalog": false }),
            None => Self::unavailable_obj("This cloak-wallet build does not expose supported_chains yet. Showing Cloak's canonical multi-chain capability table.", json!({ "chains": fallback_supported_chains(), "isFallbackCatalog": true })),
        })
    }
    pub fn private_swap_quote(&mut self, req: &PrivateSwapQuoteRequestDto) -> Result<Option<PrivateSwapQuoteDto>, AppError> {
        self.call_method(&["privateSwapQuote", "private_swap_quote"], req, Some("quote"), "The wallet returned an unreadable private swap quote.")
    }
    pub fn private_swap_execute(&mut self, req: &PrivateSwapExecuteRequestDto) -> Result<Value, AppError> {
        self.call_method(&["privateSwapExecute", "private_swap_execute"], req, None, "The wallet returned an unreadable swap execution result.")?
            .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose private_swap_execute yet.".into()))
    }
    pub fn private_ai_fund_quote(&mut self, req: &PrivateAiFundQuoteRequestDto) -> Result<Option<PrivateAiFundQuoteDto>, AppError> {
        self.call_method(&["privateAiFundQuote", "private_ai_fund_quote", "fundPrivateAiQuote", "fund_private_ai_quote"], req, Some("quote"), "The wallet returned an unreadable Private AI funding quote.")
    }
    pub fn private_ai_fund_execute(&mut self, req: &PrivateAiFundExecuteRequestDto) -> Result<Value, AppError> {
        self.call_method(&["privateAiFundExecute", "private_ai_fund_execute", "fundPrivateAiExecute", "fund_private_ai_execute"], req, None, "The wallet returned an unreadable Private AI funding receipt.")?
            .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose private_ai_fund_execute yet.".into()))
    }
    pub fn hardware_devices(&mut self, account_index: u32) -> Result<Option<HardwareDevicesResponseDto>, AppError> {
        let Some(p): Option<Value> = self.call_method(&["hardwareDevices", "hardware_devices"], &json!({ "accountIndex": account_index }), None, "The wallet returned an unreadable hardwareDevices payload.")? else { return Ok(None); };
        let devices: Vec<HardwareDeviceDto> = p.get("devices").cloned().and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default();
        Ok(Some(HardwareDevicesResponseDto {
            status: if devices.is_empty() { "empty" } else { "available" }.into(), reason: None, engine_supported: true,
            usb_only: v_get(&p, &["usbOnly", "usb_only"]).and_then(Value::as_bool).unwrap_or(true),
            bluetooth_blocked: v_get(&p, &["bluetoothBlocked", "bluetooth_blocked"]).and_then(Value::as_bool).unwrap_or(true),
            custody_model: v_str(&p, &["custodyModel", "custody_model"]).unwrap_or_else(|| HW_CUSTODY_MODEL.into()),
            challenge_message: v_str(&p, &["challengeMessage", "challenge_message"]).unwrap_or_else(|| hardware_challenge_message(account_index)),
            derivation_path: v_str(&p, &["derivationPath", "derivation_path"]).unwrap_or_else(|| hardware_derivation_path(account_index)),
            minimum_versions: v_get(&p, &["minimumVersions", "minimum_versions"]).cloned().unwrap_or_else(hardware_minimum_versions_json),
            devices, disclosure_summary: v_str(&p, &["disclosureSummary", "disclosure_summary"]).unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.into()),
            active_custody: None,
        }))
    }
    pub fn hardware_derive_wallet(&mut self, req: &HardwareDeriveRequestDto) -> Result<Option<EngineHardwareDeriveReply>, AppError> {
        self.call_method(&["hardwareDeriveWallet", "hardware_derive_wallet", "hardwareDeriveSeed", "hardware_derive_seed"], req, None, "The wallet returned an unreadable hardwareDeriveWallet reply.")
    }
    pub fn ephemeral_vaults(&mut self) -> Result<Value, AppError> {
        Ok(match self.call_method::<_, Vec<Value>>(&["ephemeralVaults", "ephemeral_vaults"], &json!({}), Some("vaults"), "The wallet returned an unreadable ephemeralVaults payload.")? {
            Some(vaults) => json!({ "status": if vaults.is_empty() { "empty" } else { "available" }, "reason": null, "vaults": vaults }),
            None => Self::unavailable_obj("This cloak-wallet build does not expose ephemeralVaults yet. Ephemeral funding vault inspection and 0zk-only sweeping will appear once the Phase 4B engine binary is staged.", json!({ "vaults": [] })),
        })
    }
    pub fn sweep_ephemeral(&mut self, address_index: u32) -> Result<Option<Value>, AppError> {
        self.call_method(&["sweepEphemeral", "sweep_ephemeral"], &json!({ "addressIndex": address_index }), None, "The wallet returned an unreadable sweepEphemeral receipt.")
    }
    pub fn privacy_audit(&mut self) -> Result<Value, AppError> {
        Ok(match self.call_method::<_, Value>(&["privacyAudit", "privacy_audit"], &json!({}), Some("report"), "The wallet returned an unreadable privacyAudit report.")? {
            Some(report) => json!({ "status": "available", "reason": null, "report": report }),
            None => Self::unavailable_obj("This cloak-wallet build does not expose privacyAudit yet. Live cryptographic self-audit diagnostics will appear once the Phase 4B engine binary is staged.", json!({ "report": null })),
        })
    }
    pub fn lean_pcs_prove_whir(&mut self, req: &LeanPcsWhirRequestDto) -> Result<Value, AppError> {
        let params = json!({ "numVariables": req.num_variables, "syntheticSeedTag": req.synthetic_seed_tag.unwrap_or(42), "witnessClassification": req.witness_classification.as_deref().unwrap_or("synthetic_test_fixture") });
        Ok(match self.call_method::<_, Value>(&["leanPcsProveWhirClaim", "lean_pcs_prove_whir_claim"], &params, None, "The wallet returned an unreadable leanPcsProveWhirClaim payload.")? {
            Some(result) => json!({ "status": "available", "reason": null, "result": result }),
            None => Self::unavailable_obj("This cloak-wallet build was compiled without --features lean-pcs-experimental.", json!({ "result": null })),
        })
    }
}
// ---------------------------------------------------------------------------
// CSV Formula-Injection Neutralization & Redacted-by-Default Export
// ---------------------------------------------------------------------------
pub fn csv_safe_cell(raw: &str) -> String {
    let needs_prefix = raw.trim_start_matches(' ').chars().next().is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let neutralized = if needs_prefix { format!("'{raw}") } else { raw.to_string() };
    if neutralized.contains([',', '"', '\n', '\r']) { format!("\"{}\"", neutralized.replace('"', "\"\"")) } else { neutralized }
}
fn redact_opt(field: &Option<String>, unredacted: bool) -> Option<String> {
    if unredacted { field.clone() } else { field.as_ref().map(|_| "[REDACTED]".into()) }
}
pub fn format_activity_csv(entries: &[ShieldedActivityEntryDto], include_unredacted: bool) -> String {
    let mut lines = Vec::with_capacity(entries.len() + 1);
    lines.push("timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo".into());
    for e in entries {
        let (cp, tx, memo) = (redact_opt(&e.counterparty, include_unredacted), redact_opt(&e.tx_hash, include_unredacted), redact_opt(&e.memo, include_unredacted));
        lines.push([
            csv_safe_cell(&e.timestamp), csv_safe_cell(&e.kind), csv_safe_cell(&e.symbol), csv_safe_cell(&e.amount_units),
            csv_safe_cell(&e.decimals.to_string()), csv_safe_cell(e.fee_units.as_deref().unwrap_or("")), csv_safe_cell(&e.status),
            csv_safe_cell(&e.block_number.map(|b| b.to_string()).unwrap_or_default()),
            csv_safe_cell(cp.as_deref().unwrap_or("")), csv_safe_cell(tx.as_deref().unwrap_or("")), csv_safe_cell(memo.as_deref().unwrap_or("")),
        ].join(","));
    }
    lines.join("\n") + "\n"
}
pub fn format_activity_receipt_json(entries: &[ShieldedActivityEntryDto], include_unredacted: bool) -> Result<String, AppError> {
    let sanitized: Vec<ShieldedActivityEntryDto> = entries.iter().map(|e| {
        let mut c = e.clone();
        c.counterparty = redact_opt(&c.counterparty, include_unredacted);
        c.tx_hash = redact_opt(&c.tx_hash, include_unredacted);
        c.memo = redact_opt(&c.memo, include_unredacted);
        c
    }).collect();
    serde_json::to_string_pretty(&json!({ "schema": "regents-cloak.shielded-wallet-receipt.v1", "redacted": !include_unredacted, "exportedAt": chrono::Utc::now().to_rfc3339(), "entries": sanitized })).map_err(|e| AppError::Storage(e.to_string()))
}
// ---------------------------------------------------------------------------
// Managed Application State (`ShieldedWalletManager`)
// ---------------------------------------------------------------------------
struct LiveSession {
    client: ShieldedEngineClient, network: ShieldedWalletNetwork, transport_mode: TransportModeDto,
    opened: ShieldedOpenedDto, snapshot: Option<Value>, state_file_v2: PathBuf, state_file: PathBuf,
    pending_quote: Option<(String, Value)>,
}
fn force_kill_pid(pid: u32) {
    if pid == 0 { return; }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !handle.is_null() { let _ = TerminateProcess(handle, 1); let _ = CloseHandle(handle); }
    }
    #[cfg(unix)]
    {
        unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
        if let Ok(p) = i32::try_from(pid) && p > 0 { unsafe { let _ = kill(-p, 9); let _ = kill(p, 9); } }
    }
}
pub struct ShieldedWalletManager {
    data_dir: PathBuf, vault: ShieldedWalletVault, network: Mutex<ShieldedWalletNetwork>,
    dev_toggle_override: Mutex<Option<bool>>, session: tokio::sync::Mutex<Option<LiveSession>>,
    active_child_pid: Arc<AtomicU32>, active_tunnel_shutdown: Mutex<Option<watch::Sender<bool>>>,
    clipboard: Mutex<Option<Arc<AutoClearClipboard>>>, phase3_ledger: Phase3ExecutionLedger,
    session_generation: std::sync::atomic::AtomicU64,
    locked_reason: Mutex<Option<String>>,
    last_activity_unix: std::sync::atomic::AtomicI64,
}
impl ShieldedWalletManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        let sw_dir = dir.join("Shielded Wallet");
        let saved_net = fs::read_to_string(sw_dir.join("network.txt")).ok().and_then(|s| ShieldedChainId::from_str_loose(&s)).unwrap_or(ShieldedChainId::Ethereum);
        let saved_dev = fs::read_to_string(sw_dir.join("dev-enabled.txt")).ok().map(|s| env_truthy(&s));
        Self {
            vault: ShieldedWalletVault::new(dir.clone()), phase3_ledger: Phase3ExecutionLedger::open(&dir), data_dir: dir,
            network: Mutex::new(saved_net), dev_toggle_override: Mutex::new(saved_dev),
            session: tokio::sync::Mutex::new(None), active_child_pid: Arc::new(AtomicU32::new(0)),
            active_tunnel_shutdown: Mutex::new(None), clipboard: Mutex::new(None),
            session_generation: std::sync::atomic::AtomicU64::new(0),
            locked_reason: Mutex::new(None),
            last_activity_unix: std::sync::atomic::AtomicI64::new(chrono::Utc::now().timestamp()),
        }
    }
    pub fn touch_activity(&self) { self.last_activity_unix.store(chrono::Utc::now().timestamp(), Ordering::Relaxed); }
    pub fn session_generation(&self) -> u64 { self.session_generation.load(Ordering::SeqCst) }
    pub fn lock_reason(&self) -> Option<String> { self.locked_reason.lock().ok().and_then(|g| g.clone()) }
    pub fn clear_lock(&self) { if let Ok(mut g) = self.locked_reason.lock() { *g = None; } self.touch_activity(); }
    pub async fn lock_session(&self, app: Option<&AppHandle>, reason: impl Into<String>) {
        let reason = reason.into();
        let has_live = self.session.lock().await.is_some();
        if !has_live { return; }
        if let Ok(mut g) = self.locked_reason.lock() { *g = Some(reason.clone()); }
        self.stop_session().await;
        if let Some(a) = app { let _ = a.emit(EVENT_SHIELDED_WALLET_PROGRESS, ShieldedProgressEventDto::Locked { reason }); }
    }
    pub fn spawn_idle_and_sleep_lock_watcher(app: AppHandle, wallet: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut last_wall = chrono::Utc::now().timestamp();
            loop {
                tick.tick().await;
                let now = chrono::Utc::now().timestamp();
                let jumped = now.saturating_sub(last_wall) >= 120;
                last_wall = now;
                if wallet.active_child_pid.load(Ordering::Relaxed) == 0 { continue; }
                if jumped { wallet.lock_session(Some(&app), "Locked when this device went to sleep").await; }
                else if now.saturating_sub(wallet.last_activity_unix.load(Ordering::Relaxed)) >= 3_600 {
                    wallet.lock_session(Some(&app), "Locked after 60 minutes of inactivity").await;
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
    pub fn attach_clipboard(&self, app: AppHandle) {
        if let Ok(mut s) = self.clipboard.lock() { *s = Some(Arc::new(AutoClearClipboard::new(Arc::new(SystemClipboardBacking::new(app)), CLIPBOARD_CLEAR_DELAY))); }
    }
    fn clipboard_guard(&self) -> Result<Arc<AutoClearClipboard>, AppError> {
        self.clipboard.lock().ok().and_then(|g| g.clone()).ok_or_else(|| AppError::Runtime("Clipboard guard is not initialized.".into()))
    }
    pub fn clear_clipboard_if_owned(&self) -> bool { self.clipboard.lock().ok().and_then(|g| g.clone()).is_some_and(|c| c.clear_now_if_owned()) }
    pub fn dev_toggle_available(&self) -> bool { false }
    pub fn is_dev_enabled(&self) -> (bool, String) { (true, "public-beta".into()) }
    pub fn ensure_dev_enabled(&self) -> Result<(), AppError> { Ok(()) }
    pub fn set_dev_enabled(&self, enabled: bool) -> Result<(), AppError> {
        if let Ok(mut g) = self.dev_toggle_override.lock() { *g = Some(enabled); }
        Ok(())
    }
    pub fn current_network(&self) -> ShieldedWalletNetwork { self.network.lock().map(|g| *g).unwrap_or(ShieldedChainId::Ethereum) }
    pub fn set_network(&self, next: ShieldedWalletNetwork) {
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = self.network.lock() { *g = next; }
        let _ = write_owner_only_atomically(&self.data_dir.join("Shielded Wallet").join("network.txt"), next.network_name().as_bytes());
    }
    fn missing_sidecar_message() -> String {
        let bin = if cfg!(windows) { "cloak-wallet.exe" } else { "cloak-wallet" };
        format!("{bin} sidecar binary is not installed in this build.")
    }
    fn verify_and_locate_sidecar(&self) -> Result<VerifiedSidecar, AppError> {
        let path = locate_wallet_sidecar().ok_or_else(|| AppError::Runtime(Self::missing_sidecar_message()))?;
        let expected = expected_sha256_for_sidecar(&path, compile_or_env_dev_flag().is_some() || cfg!(debug_assertions));
        verify_sidecar_sha256(&path, expected.as_deref())
    }
    fn sidecar_probe(&self) -> (bool, bool, Option<String>) {
        let Some(path) = locate_wallet_sidecar() else { return (false, false, Some(Self::missing_sidecar_message())); };
        let expected = expected_sha256_for_sidecar(&path, compile_or_env_dev_flag().is_some() || cfg!(debug_assertions));
        match verify_sidecar_sha256(&path, expected.as_deref()) { Ok(_) => (true, true, None), Err(e) => (true, false, Some(e.to_string())) }
    }
    fn compute_transport_status(&self, runtime: &CloakRuntime) -> (TransportModeDto, Option<SocketAddr>) {
        let (cfg, tor) = (runtime.door_state.config(), runtime.tor_manager.socks_addr());
        match resolve_network_policy(cfg.security_profile(), cfg.firewall_snapshot.token_tor, tor) {
            Ok(p) => (p.transport_mode(), tor), Err(_) => (TransportModeDto::TorRequiredUnavailable, None),
        }
    }
    pub fn is_tor_active(&self, runtime: &CloakRuntime) -> bool {
        self.session.try_lock().map(|g| g.is_some()).unwrap_or_else(|_| self.active_child_pid.load(Ordering::Relaxed) != 0)
            && self.compute_transport_status(runtime).0 == TransportModeDto::Tor
    }
    pub fn dev_status(&self, runtime: &CloakRuntime) -> ShieldedWalletDevStatusDto {
        let ((enabled, gate_source), (sidecar_present, sidecar_verified, sidecar_message), (transport_mode, tor)) =
            (self.is_dev_enabled(), self.sidecar_probe(), self.compute_transport_status(runtime));
        ShieldedWalletDevStatusDto { enabled, dev_toggle_available: self.dev_toggle_available(), gate_source, sidecar_present, sidecar_verified, sidecar_message, transport_mode, tor_socks_addr: tor.map(|a| a.to_string()) }
    }
    pub async fn status(&self, runtime: &CloakRuntime) -> Result<ShieldedWalletStatusDto, AppError> {
        let ((dev_enabled, _), (transport_mode, tor), (sidecar_present, sidecar_verified, sidecar_message)) =
            (self.is_dev_enabled(), self.compute_transport_status(runtime), self.sidecar_probe());
        let guard = self.session.lock().await;
        let (is_open, opened, snapshot, saved_at) = match guard.as_ref() {
            Some(live) => {
                let saved_at = fs::metadata(&live.state_file_v2)
                    .or_else(|_| fs::metadata(&live.state_file))
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .or_else(|| {
                        live.state_file_v2.parent().and_then(|dir| fs::read_dir(dir).ok()).and_then(|rd| {
                            rd.flatten()
                                .filter(|e| matches!(e.path().extension().and_then(|s| s.to_str()), Some("state2" | "state")))
                                .filter_map(|e| e.metadata().ok()?.modified().ok())
                                .max()
                        })
                    })
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
                (true, Some(live.opened.clone()), live.snapshot.clone(), saved_at)
            }
            None => (false, None, None, None),
        };
        let lock_reason = self.lock_reason();
        Ok(ShieldedWalletStatusDto { dev_enabled, has_wallet: self.vault.exists().unwrap_or(false), network: self.current_network(), transport_mode, tor_socks_addr: tor.map(|a| a.to_string()), is_open, opened, snapshot, saved_at, sidecar_present, sidecar_verified, sidecar_message, locked: lock_reason.is_some(), lock_reason })
    }
    pub async fn stop_session(&self) {
        self.session_generation.fetch_add(1, Ordering::SeqCst);
        self.terminate_active_handles();
        if let Some(mut live) = self.session.lock().await.take() { live.client.stop(); }
        self.terminate_active_handles();
        self.phase3_ledger.clear_pending();
        self.clear_clipboard_if_owned();
    }
    pub fn stop_session_blocking(&self) {
        self.terminate_active_handles();
        if let Ok(mut g) = self.session.try_lock() && let Some(mut live) = g.take() { live.client.stop(); }
        self.clear_clipboard_if_owned();
    }
    async fn spawn_engine_for_network(&self, runtime: &CloakRuntime, config: Option<&ShieldedWalletNetworkConfig>, require_online: bool) -> Result<(ShieldedEngineClient, TransportModeDto), AppError> {
        let verified = self.verify_and_locate_sidecar()?;
        let cfg = runtime.door_state.config();
        let (tunnel, test_port, mode) = match config {
            None => (None, None, TransportModeDto::Offline),
            Some(nc) => match resolve_network_policy(cfg.security_profile(), cfg.firewall_snapshot.token_tor, runtime.tor_manager.socks_addr())? {
                WalletNetworkPolicy::Offline if require_online => return Err(AppError::SecurityProfileBlocked("Choose zkAPI only (with Tor) or Cloud allowed in Settings to sync. Saved results stay available offline.".into())),
                WalletNetworkPolicy::Offline => (None, None, TransportModeDto::Offline),
                WalletNetworkPolicy::TorSocks5(addr) => (Some(ShieldedWalletTunnel::start(nc.allowed_hosts.clone(), TunnelUpstream::TorSocks5(addr)).await?), nc.test_chain_port, TransportModeDto::Tor),
                WalletNetworkPolicy::DirectDegraded => (Some(ShieldedWalletTunnel::start(nc.allowed_hosts.clone(), TunnelUpstream::Direct).await?), nc.test_chain_port, TransportModeDto::DirectDegraded),
            },
        };
        Ok((ShieldedEngineClient::new(Box::new(ChildWalletTransport::spawn(&verified, tunnel, test_port, &self.data_dir)?)), mode))
    }
    async fn ensure_open_session(&self, runtime: &CloakRuntime, require_online: bool) -> Result<(), AppError> {
        if let Some(reason) = self.lock_reason() {
            return Err(AppError::InvalidInput(format!("Private Funds is locked ({reason}). Unlock with system authentication to continue.")));
        }
        self.touch_activity();
        let (network, (desired_mode, _)) = (self.current_network(), self.compute_transport_status(runtime));
        let mut guard = self.session.lock().await;
        if let Some(live) = guard.as_mut() {
            if live.client.is_alive() && live.network == network && live.transport_mode == desired_mode {
                if require_online && live.transport_mode == TransportModeDto::Offline {
                    return Err(AppError::SecurityProfileBlocked("Allowed connections is set to Local PC only. Saved balances remain available offline.".into()));
                }
                return Ok(());
            }
            live.client.stop(); self.terminate_active_handles(); *guard = None;
        }
        let secret_bytes = self.vault.read_secret_bytes().map_err(vault_err)?.ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".into()))?;
        let folder = self.vault.prepare_folder().map_err(vault_err)?;
        let net_cfg = build_network_config(network, &folder.join("test-chain.json"))?;
        let (mut client, mode) = self.spawn_engine_for_network(runtime, Some(&net_cfg), require_online).await?;
        self.record_active_handles(&client);
        let (mut client, opened_res, folder, suffix) = tokio::task::spawn_blocking(move || {
            let opened = client.open(&secret_bytes, &net_cfg.network_json, &folder);
            (client, opened, folder, net_cfg.state_suffix)
        }).await.map_err(|e| AppError::Runtime(format!("Wallet open worker failed: {e}")))?;
        let opened = match opened_res { Ok(o) => o, Err(err) => { client.stop(); self.terminate_active_handles(); return Err(err); } };
        let (state_file_v2, state_file) = (folder.join(format!("{}{suffix}.state2", opened.wallet_id)), folder.join(format!("{}{suffix}.state", opened.wallet_id)));
        let snapshot = opened.snapshot.clone();
        *guard = Some(LiveSession { client, network, transport_mode: mode, opened, snapshot, state_file_v2, state_file, pending_quote: None });
        Ok(())
    }
    async fn with_live_session<T: Send + 'static, F: FnOnce(&mut LiveSession) -> Result<T, AppError> + Send + 'static>(&self, label: &str, f: F) -> Result<T, AppError> {
        let mut guard = self.session.lock().await;
        let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
        let (mut live, res) = tokio::task::spawn_blocking(move || { let out = f(&mut live); (live, out) }).await.map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))?;
        if live.client.is_alive() { *guard = Some(live); }
        res
    }
    async fn live_or_unavail(
        &self, runtime: &CloakRuntime, label: &str, fallback: Value,
        f: impl FnOnce(&mut LiveSession) -> Result<Value, AppError> + Send + 'static,
    ) -> Result<Value, AppError> {
        if let Err(e) = self.ensure_open_session(runtime, false).await {
            return Ok(ShieldedEngineClient::unavailable_obj(&e.to_string(), fallback));
        }
        self.with_live_session(label, f).await
    }
    async fn run_offline_engine<T: Send + 'static, F: FnOnce(&mut ShieldedEngineClient) -> Result<T, AppError> + Send + 'static>(&self, runtime: &CloakRuntime, label: &str, f: F) -> Result<T, AppError> {
        let (mut client, _) = self.spawn_engine_for_network(runtime, None, false).await?;
        tokio::task::spawn_blocking(move || { let r = f(&mut client); client.stop(); r }).await.map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))?
    }
}
async fn require_owner(app: &AppHandle, prompt: &str, cancel_msg: &str) -> Result<(), AppError> {
    if !crate::funds::confirm_owner_for(app, prompt).await? { return Err(AppError::Vault(cancel_msg.into())); }
    Ok(())
}
fn vault_err(err: WalletVaultError) -> AppError {
    match err { WalletVaultError::AlreadySaved | WalletVaultError::InvalidSecret | WalletVaultError::NotFound => AppError::InvalidInput(err.to_string()), _ => AppError::Storage(err.to_string()) }
}
fn hw_err(err: HardwareCustodyError) -> AppError {
    match err {
        HardwareCustodyError::TransportBlocked(_) | HardwareCustodyError::ModelBlocked(_) | HardwareCustodyError::VersionBlocked(_) | HardwareCustodyError::SweepDestinationRefused(_) => AppError::SecurityProfileBlocked(err.to_string()),
        HardwareCustodyError::DisclosureRequired(_) | HardwareCustodyError::InvalidInput(_) => AppError::InvalidInput(err.to_string()),
        HardwareCustodyError::Vault(_) => AppError::Storage(err.to_string()),
    }
}
fn collect_known_public_eoas(runtime: &CloakRuntime, shielded_public_addr: Option<&str>) -> HashSet<String> {
    let mut known = HashSet::new();
    if let Some(norm) = shielded_public_addr.and_then(|a| normalize_eip55_address(a, false)) { known.insert(norm); }
    if let Ok(g) = runtime.credentials.lock() { for w in g.list_wallets() { if let Some(norm) = normalize_eip55_address(&w.address, false) { known.insert(norm); } } }
    known
}
fn enforce_device_policy(mut device: HardwareDeviceDto) -> HardwareDeviceDto {
    let transport = HardwareTransport::parse_loose(&device.transport);
    let local_err = match HardwareVendor::from_str_strict(&device.vendor) {
        Some(v) if transport == HardwareTransport::UsbHid && device.firmware_version.is_none() && device.app_version.is_none() => {
            evaluate_hardware_policy(v, &device.model, transport, Some("99.99.99"), (v == HardwareVendor::Ledger).then_some("99.99.99")).err().map(|e| e.to_string())
        }
        Some(v) => evaluate_hardware_policy(v, &device.model, transport, device.firmware_version.as_deref(), device.app_version.as_deref()).err().map(|e| e.to_string()),
        None => Some(format!("Unsupported hardware vendor '{}'. Only Ledger and Trezor over USB are supported.", device.vendor)),
    };
    if let Some(reason) = local_err { device.version_allowed = false; if device.block_reason.is_none() { device.block_reason = Some(reason); } }
    device
}
fn parse_payload<T: DeserializeOwned>(payload: Option<Value>) -> Result<T, AppError> {
    serde_json::from_value(payload.unwrap_or(Value::Null)).map_err(|e| AppError::InvalidInput(format!("Invalid Shielded Wallet request: {e}")))
}
fn to_val<T: Serialize>(v: T) -> Result<Value, AppError> {
    serde_json::to_value(v).map_err(|e| AppError::Runtime(e.to_string()))
}
async fn execute_verified_phase3(
    w: &ShieldedWalletManager, label: &str, quote_id: String, verified_hash: String, ephemeral: Option<String>,
    run: impl FnOnce(&mut ShieldedEngineClient) -> Result<Value, AppError> + Send + 'static,
) -> Result<Value, AppError> {
    let mut guard = w.session.lock().await;
    let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
    let (mut live, res) = tokio::task::spawn_blocking(move || { let r = run(&mut live.client); (live, r) }).await.map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))?;
    if live.client.is_alive() { *guard = Some(live); }
    let receipt = res?;
    w.phase3_ledger.mark_consumed(&quote_id, &verified_hash, ephemeral.as_deref());
    Ok(receipt)
}
// ---------------------------------------------------------------------------
// Strictly-Scoped Tauri v2 Commands (2 dev-gate + 1 unified dispatch)
// ---------------------------------------------------------------------------
#[tauri::command]
pub async fn shielded_wallet_dev_status(runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<ShieldedWalletDevStatusDto, AppError> {
    Ok(wallet.dev_status(&runtime))
}
#[tauri::command]
pub async fn shielded_wallet_set_dev_enabled(enabled: bool, runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<ShieldedWalletDevStatusDto, AppError> {
    wallet.set_dev_enabled(enabled)?;
    if !enabled { wallet.stop_session().await; }
    Ok(wallet.dev_status(&runtime))
}
#[tauri::command]
pub async fn shielded_wallet_call(
    op: String, payload: Option<Value>, app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<Value, AppError> {
    wallet.ensure_dev_enabled()?;
    let (rt, w) = (&*runtime, &*wallet);
    let p = payload.unwrap_or(Value::Null);
    let require_terms = || -> Result<(), AppError> {
        if rt.door_state.config().anon_funds_terms_accepted() { Ok(()) }
        else { Err(AppError::SecurityProfileBlocked("Review and sign Cloak Private Funds Beta Terms locally first.".into())) }
    };
    match op.as_str() {
        "status" => to_val(w.status(rt).await?),
        "setNetwork" => {
            let net_str = p.get("network").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("Missing network.".into()))?;
            let net = ShieldedChainId::from_str_loose(net_str).ok_or_else(|| AppError::InvalidInput(format!("Unknown network '{net_str}'.")))?;
            w.stop_session().await; w.set_network(net); to_val(w.status(rt).await?)
        }
        "newPhrase" => { require_terms()?; to_val((*w.run_offline_engine(rt, "Wallet phrase", |c| c.phrase()).await?).clone()) }
        "create" => {
            require_terms()?;
            let phrase = p.get("phrase").and_then(Value::as_str).unwrap_or_default();
            w.vault.add_unique(&ShieldedSecret::normalized_phrase(phrase).map_err(vault_err)?).map_err(vault_err)?;
            w.stop_session().await; let _ = w.ensure_open_session(rt, false).await; to_val(w.status(rt).await?)
        }
        "import" => {
            require_terms()?;
            let (kind, val) = (p.get("kind").and_then(Value::as_str).unwrap_or(""), p.get("secretValue").and_then(Value::as_str).unwrap_or(""));
            let secret = match kind {
                "phrase" => ShieldedSecret::normalized_phrase(val).map_err(vault_err)?,
                "viewingKey" => ShieldedSecret::normalized_viewing_key(val).map_err(vault_err)?,
                _ => return Err(AppError::InvalidInput("Secret kind must be 'phrase' or 'viewingKey'.".into())),
            };
            let folder = w.vault.prepare_folder().map_err(vault_err)?;
            let net_cfg = build_network_config(w.current_network(), &folder.join("test-chain.json"))?;
            let secret_bytes = secret.to_zeroizing_json().map_err(vault_err)?;
            let _ = w.run_offline_engine(rt, "Wallet import", move |c| c.open(&secret_bytes, &net_cfg.network_json, &folder)).await?;
            w.vault.add_unique(&secret).map_err(vault_err)?;
            w.stop_session().await; let _ = w.ensure_open_session(rt, false).await; to_val(w.status(rt).await?)
        }
        "open" => { require_terms()?; w.ensure_open_session(rt, false).await?; to_val(w.status(rt).await?) }
        "unlock" => {
            require_terms()?;
            require_owner(&app, "Confirm it's you to unlock Cloak Private Funds.", "Unlock was canceled.").await?;
            w.clear_lock();
            w.ensure_open_session(rt, false).await?;
            to_val(w.status(rt).await?)
        }
        "close" => { w.stop_session().await; to_val(w.status(rt).await?) }
        "sync" => {
            require_terms()?;
            w.ensure_open_session(rt, true).await?;
            w.with_live_session("Wallet sync", move |live| {
                let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
                live.snapshot = Some(live.client.sync(Some(&sink))?); Ok(())
            }).await?;
            to_val(w.status(rt).await?)
        }
        "quote" => {
            require_terms()?;
            let action: ShieldedAction = parse_payload(p.get("action").cloned())?;
            w.ensure_open_session(rt, true).await?;
            let handle = w.with_live_session("Wallet quote", move |live| {
                let quote = live.client.quote(&action)?;
                let quote_id = uuid::Uuid::new_v4().to_string();
                live.pending_quote = Some((quote_id.clone(), quote.clone()));
                Ok(ShieldedQuoteHandleDto { quote_id, quote })
            }).await?;
            to_val(handle)
        }
        "send" => {
            require_terms()?;
            let quote_id = p.get("quoteId").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("Missing quoteId.".into()))?.to_string();
            require_owner(&app, "Confirm it's you to sign and broadcast this Cloak Private Funds transaction.", "Owner verification was canceled, so the transaction was not sent.").await?;
            w.ensure_open_session(rt, true).await?;
            w.with_live_session("Wallet send", move |live| {
                let raw_quote = match live.pending_quote.take() {
                    Some((id, raw)) if id == quote_id => raw,
                    other => { live.pending_quote = other; return Err(AppError::InvalidInput("This quote expired or was already sent. Review again.".into())); }
                };
                let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
                let sent = live.client.send(&raw_quote, Some(&sink))?;
                if let Some(snap) = sent.get("snapshot").cloned() { live.snapshot = Some(snap); }
                Ok(sent)
            }).await
        }
        "faucet" => {
            require_terms()?;
            w.ensure_open_session(rt, true).await?;
            w.with_live_session("Wallet faucet", |live| { live.snapshot = Some(live.client.faucet()?); Ok(()) }).await?;
            to_val(w.status(rt).await?)
        }
        "revealPhrase" => {
            require_owner(&app, "Confirm it's you to show your Cloak Private Funds recovery phrase.", "Owner verification was canceled, so the recovery phrase stays hidden.").await?;
            let secret = w.vault.read_secret().map_err(vault_err)?.ok_or_else(|| AppError::InvalidInput("No wallet is saved on this device.".into()))?;
            match &secret {
                ShieldedSecret::Phrase(phrase) => to_val(phrase),
                ShieldedSecret::ViewingKey(_) => Err(AppError::InvalidInput("This wallet was added with a viewing key, so it has no recovery phrase.".into())),
            }
        }
        "forget" => { w.stop_session().await; w.clear_lock(); w.vault.forget_all().map_err(vault_err)?; w.phase3_ledger.reset(); clear_custody_metadata(&w.data_dir); to_val(w.status(rt).await?) }
        "poolStats" => {
            let net = w.current_network();
            let proto = p.get("protocol").and_then(Value::as_str).map(str::to_string);
            w.live_or_unavail(rt, "Pool stats", json!({ "network": net.network_name(), "asOfBlock": null, "updatedAt": null, "isStale": false, "staleReason": null, "buckets": [], "totalShieldedEvents": 0, "disclaimer": POOL_DISCLAIMER }), move |l| l.client.pool_stats_with_protocol(net, proto.as_deref())).await
        }
        "notesAndUtxos" => w.live_or_unavail(rt, "Notes", json!({ "asOfBlock": null, "notes": [] }), |l| l.client.notes_and_utxos()).await,
        "activityHistory" => w.live_or_unavail(rt, "Activity", json!({ "entries": [] }), |l| l.client.activity_history()).await,
        "copySecret" => {
            let text = p.get("text").and_then(Value::as_str).unwrap_or_default();
            let sensitive = p.get("sensitive").and_then(Value::as_bool).unwrap_or(true);
            to_val(w.clipboard_guard()?.copy_with_auto_clear(text, sensitive)?)
        }
        "clearClipboard" => to_val(w.clear_clipboard_if_owned()),
        "exportActivity" => {
            camel_struct!(@de struct ExportReq { path: String, format: String, include_unredacted: bool, entries: Vec<ShieldedActivityEntryDto> });
            let req: ExportReq = parse_payload(Some(p))?;
            let target = PathBuf::from(req.path.trim());
            if target.as_os_str().is_empty() { return Err(AppError::InvalidInput("Choose a destination file first.".into())); }
            let body = match req.format.as_str() {
                "csv" => format_activity_csv(&req.entries, req.include_unredacted),
                "json" => format_activity_receipt_json(&req.entries, req.include_unredacted)?,
                _ => return Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".into())),
            };
            write_owner_only_atomically(&target, body.as_bytes()).map_err(|e| AppError::Storage(format!("Could not save export: {e}")))?;
            to_val(target.to_string_lossy().to_string())
        }
        "supportedChains" => {
            let fb = |r: String| json!({ "status": "unavailable", "reason": r, "chains": fallback_supported_chains(), "isFallbackCatalog": true });
            if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(fb(e.to_string())); }
            match w.with_live_session("Supported chains", |live| live.client.supported_chains()).await {
                Ok(resp) => Ok(resp),
                Err(AppError::Runtime(ref m)) if m == "Wallet session is not open." => Ok(fb(m.clone())),
                Err(err) => Err(err),
            }
        }
        "privateSwapQuote" => {
            require_terms()?;
            let req: PrivateSwapQuoteRequestDto = parse_payload(Some(p))?;
            let cfg = rt.door_state.config();
            let (profile, token_tor) = (cfg.security_profile(), cfg.firewall_snapshot.token_tor);
            if !profile.allows_any_cloud() { return Err(AppError::SecurityProfileBlocked("Private swaps are blocked under 'Local PC only'. Switch Allowed connections in General.".into())); }
            let unavail = |r: String| to_val(PrivateSwapQuoteResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(r), quote: None, verification: None });
            if let Err(e) = w.ensure_open_session(rt, true).await { return unavail(e.to_string()); }
            let rc = req.clone();
            let Some(quote) = w.with_live_session("Private swap quote", move |live| live.client.private_swap_quote(&rc)).await? else {
                return unavail("This cloak-wallet build does not expose private_swap_quote yet. Verified CoW/Across quotes will activate once the Phase 3 engine RPC lands.".into());
            };
            let v = verify_private_swap_quote(&quote, &req, profile, token_tor, &w.phase3_ledger.consumed_quote_hashes(), chrono::Utc::now().timestamp(), SwapVerificationPolicy::default());
            if v.approved { w.phase3_ledger.cache_pending(quote.quote_id.clone(), PendingPhase3Quote::Swap(req, quote.clone())); }
            to_val(PrivateSwapQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(v) })
        }
        "privateSwapExecute" => {
            require_terms()?;
            let req: PrivateSwapExecuteRequestDto = parse_payload(Some(p))?;
            require_owner(&app, "Confirm it's you to execute this verified Private Swap.", "Owner verification was canceled, so the Private Swap was not executed.").await?;
            w.ensure_open_session(rt, true).await?;
            let Some(PendingPhase3Quote::Swap(cached_req, cached_q)) = w.phase3_ledger.get_pending(&req.quote_id) else {
                return Err(AppError::InvalidInput("This swap quote is missing, unverified, or already used. Request a fresh quote.".into()));
            };
            if !cached_q.exact_quote_sha256.eq_ignore_ascii_case(req.exact_quote_sha256.trim()) { return Err(AppError::InvalidInput("Submitted swap quote hash does not match the verified quote.".into())); }
            let cfg = rt.door_state.config();
            let v = verify_private_swap_quote(&cached_q, &cached_req, cfg.security_profile(), cfg.firewall_snapshot.token_tor, &w.phase3_ledger.consumed_quote_hashes(), chrono::Utc::now().timestamp(), SwapVerificationPolicy::default());
            if !v.approved { return Err(AppError::SecurityProfileBlocked(format!("Fail-closed swap verifier refused execution: {}", v.reasons.iter().map(|r| r.message.as_str()).collect::<Vec<_>>().join(" ")))); }
            let hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified swap digest missing.".into()))?;
            let exec = PrivateSwapExecuteRequestDto { quote_id: cached_q.quote_id.clone(), exact_quote_sha256: hash.clone(), isolated_tor_circuit_id: cached_q.isolated_tor_circuit_id.clone() };
            execute_verified_phase3(w, "Private swap execute", cached_q.quote_id, hash, None, move |c| c.private_swap_execute(&exec)).await
        }
        "fundAiQuote" => {
            require_terms()?;
            let req: PrivateAiFundQuoteRequestDto = parse_payload(Some(p))?;
            let cfg = rt.door_state.config();
            let (profile, token_tor) = (cfg.security_profile(), cfg.firewall_snapshot.token_tor);
            if !req.target.is_allowed(profile) { return Err(AppError::SecurityProfileBlocked("This Private AI funding rail is blocked by your current Allowed connections profile.".into())); }
            let unavail = |r: String| to_val(PrivateAiFundQuoteResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(r), quote: None, verification: None });
            if let Err(e) = w.ensure_open_session(rt, true).await { return unavail(e.to_string()); }
            let rc = req.clone();
            let (pub_addr, q_opt) = w.with_live_session("Private AI fund quote", move |live| Ok((live.opened.public_address.clone(), live.client.private_ai_fund_quote(&rc)?))).await?;
            let Some(quote) = q_opt else { return unavail("This cloak-wallet build does not expose private_ai_fund_quote yet. 1-click Private AI funding will activate once the Phase 3 engine RPC lands.".into()); };
            let v = verify_private_ai_fund_quote(&quote, &req, profile, token_tor, &w.phase3_ledger.used_ephemeral_addresses(), &collect_known_public_eoas(rt, pub_addr.as_deref()), &w.phase3_ledger.consumed_quote_hashes(), chrono::Utc::now().timestamp(), AiFundVerificationPolicy::default());
            if v.approved { w.phase3_ledger.cache_pending(quote.quote_id.clone(), PendingPhase3Quote::AiFund(req, quote.clone())); }
            to_val(PrivateAiFundQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(v) })
        }
        "fundAiExecute" => {
            require_terms()?;
            let req: PrivateAiFundExecuteRequestDto = parse_payload(Some(p))?;
            require_owner(&app, "Confirm it's you to fund Private AI from your Cloak Private Funds.", "Owner verification was canceled, so Private AI funding was not executed.").await?;
            w.ensure_open_session(rt, true).await?;
            let Some(PendingPhase3Quote::AiFund(cached_req, cached_q)) = w.phase3_ledger.get_pending(&req.quote_id) else {
                return Err(AppError::InvalidInput("This Private AI funding quote is missing, unverified, or already used. Request a fresh quote.".into()));
            };
            if !cached_q.exact_quote_sha256.eq_ignore_ascii_case(req.exact_quote_sha256.trim()) { return Err(AppError::InvalidInput("Submitted AI funding quote hash does not match the verified quote.".into())); }
            if !cached_q.fresh_ephemeral_address.eq_ignore_ascii_case(req.fresh_ephemeral_address.trim()) { return Err(AppError::InvalidInput("Submitted ephemeral deposit address does not match the verified quote.".into())); }
            let pub_addr = w.session.lock().await.as_ref().and_then(|l| l.opened.public_address.clone());
            let cfg = rt.door_state.config();
            let v = verify_private_ai_fund_quote(&cached_q, &cached_req, cfg.security_profile(), cfg.firewall_snapshot.token_tor, &w.phase3_ledger.used_ephemeral_addresses(), &collect_known_public_eoas(rt, pub_addr.as_deref()), &w.phase3_ledger.consumed_quote_hashes(), chrono::Utc::now().timestamp(), AiFundVerificationPolicy::default());
            if !v.approved { return Err(AppError::SecurityProfileBlocked(format!("Fail-closed Private AI funding verifier refused execution: {}", v.reasons.iter().map(|r| r.message.as_str()).collect::<Vec<_>>().join(" ")))); }
            let hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified funding digest missing.".into()))?;
            let eph = v.normalized_ephemeral_address.ok_or_else(|| AppError::SecurityProfileBlocked("Verified ephemeral address missing.".into()))?;
            let exec = PrivateAiFundExecuteRequestDto { quote_id: cached_q.quote_id.clone(), exact_quote_sha256: hash.clone(), fresh_ephemeral_address: cached_q.fresh_ephemeral_address.clone(), isolated_tor_circuit_id: cached_q.isolated_tor_circuit_id.clone() };
            execute_verified_phase3(w, "Private AI fund execute", cached_q.quote_id, hash, Some(eph), move |c| c.private_ai_fund_execute(&exec)).await
        }
        "hardwareDevices" => {
            let idx = p.get("accountIndex").and_then(Value::as_u64).unwrap_or(0) as u32;
            let active = load_custody_metadata(&w.data_dir);
            let local_scan = scan_local_hardware_devices(&WindowsUsbHidEnumerator, idx, false, None, active.clone());
            let engine_reply = match w.spawn_engine_for_network(rt, None, false).await {
                Ok((mut client, _)) => tokio::task::spawn_blocking(move || { let r = client.hardware_devices(idx); client.stop(); r }).await.map_err(|e| AppError::Runtime(format!("Hardware device scan worker failed: {e}")))?,
                Err(err) => return to_val(HardwareDevicesResponseDto { status: "unavailable".into(), reason: Some(err.to_string()), engine_supported: false, ..local_scan }),
            };
            match engine_reply? {
                None => to_val(HardwareDevicesResponseDto { status: "unavailable".into(), reason: Some("This cloak-wallet build does not expose hardwareDevices yet. Hardware-derived USB custody will activate automatically once the Phase 4B engine binary is staged.".into()), engine_supported: false, ..local_scan }),
                Some(mut resp) => {
                    let mut merged: Vec<HardwareDeviceDto> = resp.devices.into_iter().map(enforce_device_policy).collect();
                    let seen: HashSet<String> = merged.iter().map(|d| d.device_id.clone()).collect();
                    for dev in local_scan.devices { if !seen.contains(&dev.device_id) { merged.push(dev); } }
                    resp.status = if merged.is_empty() { "empty" } else { "available" }.into();
                    (resp.devices, resp.usb_only, resp.bluetooth_blocked, resp.engine_supported, resp.active_custody) = (merged, true, true, true, active);
                    to_val(resp)
                }
            }
        }
        "hardwareDerive" => {
            require_terms()?;
            let req: HardwareDeriveRequestDto = parse_payload(Some(p))?;
            validate_hardware_derive_request(&req).map_err(hw_err)?;
            if w.vault.exists().map_err(vault_err)? { return Err(AppError::InvalidInput("A Cloak Private Funds wallet is already saved on this device. Forget it first before deriving a hardware-backed wallet.".into())); }
            let rc = req.clone();
            let reply = w.run_offline_engine(rt, "Hardware derive", move |c| c.hardware_derive_wallet(&rc)).await?
                .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose hardwareDeriveWallet yet. Stage the Phase 4B engine binary first.".into()))?;
            let meta = HardwareCustodyMetadataDto {
                custody_model: reply.custody_model.clone().unwrap_or_else(|| HW_CUSTODY_MODEL.into()),
                vendor: req.vendor.trim().to_ascii_lowercase(), model: req.model.trim().to_ascii_lowercase(),
                transport: HardwareTransport::UsbHid.as_str().into(), firmware_version: req.firmware_version.trim().into(),
                app_version: req.app_version.clone(), account_index: req.account_index,
                derivation_path: reply.derivation_path.clone().unwrap_or_else(|| hardware_derivation_path(req.account_index)),
                device_address: req.device_address.trim().into(), derived_at_unix: chrono::Utc::now().timestamp(),
                disclosure_summary: reply.disclosure_summary.clone().unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.into()),
            };
            wrap_hardware_derived_seed_in_vault(&w.vault, &w.data_dir, Zeroizing::new(reply.phrase.clone()), &meta).map_err(hw_err)?;
            w.stop_session().await; let _ = w.ensure_open_session(rt, false).await;
            to_val(HardwareDeriveResultDto { wallet_id: reply.wallet_id.clone(), private_address: reply.private_address.clone(), public_address: reply.public_address.clone(), custody: meta })
        }
        "ephemeralVaults" => w.live_or_unavail(rt, "Ephemeral vaults", json!({ "vaults": [] }), |l| l.client.ephemeral_vaults()).await,
        "sweepEphemeral" => {
            require_terms()?;
            let req: SweepEphemeralRequestDto = parse_payload(Some(p))?;
            let (pre_gen, pre_net) = (w.session_generation(), w.current_network());
            require_owner(&app, "Confirm it's you to sweep ephemeral funds back to your shielded 0zk address.", "Owner verification was canceled, so the ephemeral sweep was not sent.").await?;
            if w.session_generation() != pre_gen || w.current_network() != pre_net {
                return Err(AppError::InvalidInput("Network or wallet session changed during verification. Review the ephemeral vault again.".into()));
            }
            w.ensure_open_session(rt, true).await?;
            let (own_0zk, res_opt) = w.with_live_session("Sweep ephemeral", move |live| {
                let own_0zk = live.opened.private_address.clone();
                if let Some(ref dest) = req.destination_private_address { validate_sweep_destination_is_0zk(dest, &own_0zk).map_err(hw_err)?; }
                Ok((own_0zk, live.client.sweep_ephemeral(req.address_index)?))
            }).await?;
            let receipt = res_opt.ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose sweepEphemeral yet. Stage the Phase 4B engine binary first.".into()))?;
            validate_sweep_destination_is_0zk(&v_str(&receipt, &["destinationPrivateAddress", "destination_private_address"]).unwrap_or_default(), &own_0zk).map_err(hw_err)?;
            Ok(receipt)
        }
        "privacyAudit" => w.live_or_unavail(rt, "Privacy audit", json!({ "report": null }), |l| l.client.privacy_audit()).await,
        "leanPcsProveWhir" => { let req: LeanPcsWhirRequestDto = parse_payload(Some(p))?; w.live_or_unavail(rt, "leanPCS WHIR", json!({ "result": null }), move |l| l.client.lean_pcs_prove_whir(&req)).await }
        "stealthAddress" => w.live_or_unavail(rt, "Stealth address", json!({ "stealthMetaAddressUri": null }), |l| Ok(l.client.stealth_address()?.unwrap_or_else(|| json!({ "status": "unavailable" })))).await,
        "bn254Advisory" => w.live_or_unavail(rt, "BN254 advisory", json!({ "advisory": null }), |l| Ok(l.client.bn254_advisory()?.unwrap_or_else(|| json!({ "status": "unavailable" })))).await,
        "prewarmArtifacts" => {
            require_terms()?; w.ensure_open_session(rt, true).await?;
            w.with_live_session("Prewarm artifacts", move |live| {
                let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
                live.client.prewarm_artifacts(Some(&sink))
            }).await
        }
        "privacyPoolsState" => w.live_or_unavail(rt, "Privacy Pools state", json!({ "supportedOnChain": false }), |l| Ok(l.client.privacy_pools_state()?.unwrap_or_else(|| json!({ "status": "unavailable", "supportedOnChain": false })))).await,
        "privacyPoolsPrewarm" => {
            require_terms()?; w.ensure_open_session(rt, true).await?;
            let circuits: Option<Vec<String>> = p.get("circuits").and_then(|v| serde_json::from_value(v.clone()).ok());
            w.with_live_session("Privacy Pools prewarm", move |live| {
                let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
                live.client.privacy_pools_prewarm(circuits, Some(&sink))
            }).await
        }
        "privacyPoolsSync" => {
            require_terms()?; w.ensure_open_session(rt, true).await?;
            w.with_live_session("Privacy Pools sync", |live| live.client.privacy_pools_sync()).await
        }
        "privacyPoolsPrepare" => {
            require_terms()?; w.ensure_open_session(rt, true).await?;
            w.with_live_session("Privacy Pools prepare", move |live| live.client.privacy_pools_prepare(p)).await
        }
        "privacyPoolsExecute" => {
            require_terms()?;
            require_owner(&app, "Confirm it's you to authorize this Privacy Pools v2 operation.", "Owner verification was canceled, so the Privacy Pools operation was not executed.").await?;
            w.ensure_open_session(rt, true).await?;
            let mut body = match p { Value::Object(m) => m, _ => serde_json::Map::new() };
            body.insert("ownerAuthenticated".into(), Value::Bool(true));
            w.with_live_session("Privacy Pools execute", move |live| {
                let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
                live.client.privacy_pools_execute(Value::Object(body), Some(&sink))
            }).await
        }
        "privacyPoolsReconcile" => {
            require_terms()?; w.ensure_open_session(rt, true).await?;
            let op_id = p.get("opId").and_then(Value::as_str).map(str::to_string);
            w.with_live_session("Privacy Pools reconcile", move |live| live.client.privacy_pools_reconcile(op_id)).await
        }
        other => Err(AppError::InvalidInput(format!("Unknown Cloak Private Funds op '{other}'."))),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_guard::ClipboardBacking;
    use sha2::{Digest, Sha256};
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicU64;
    #[test]
    fn sidecar_sha256_fails_closed_on_missing_or_mismatched_hash() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("cloak-wallet.exe");
        fs::write(&bin, b"signed-cloak-wallet-payload").unwrap();
        let good_hash = hex::encode(Sha256::digest(b"signed-cloak-wallet-payload"));
        assert!(verify_sidecar_sha256(&bin, None).is_err() && verify_sidecar_sha256(&bin, Some("not-hex")).is_err() && verify_sidecar_sha256(&bin, Some(&"0".repeat(64))).is_err());
        assert_eq!(verify_sidecar_sha256(&bin, Some(&good_hash)).unwrap().sha256_hex, good_hash);
        assert_eq!(parse_checksum_manifest(&format!("{good_hash}  cloak-wallet-x86_64-pc-windows-msvc.exe\n"), "cloak-wallet-x86_64-pc-windows-msvc.exe").as_deref(), Some(good_hash.as_str()));
    }
    #[test]
    fn security_profile_network_policy_is_fail_closed() {
        let tor = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9050);
        assert_eq!(resolve_network_policy(CoreSecurityProfile::LocalOnly, true, Some(tor)).unwrap(), WalletNetworkPolicy::Offline);
        assert!(resolve_network_policy(CoreSecurityProfile::AnonCloud, true, None).is_err());
        assert_eq!(resolve_network_policy(CoreSecurityProfile::AnonCloud, true, Some(tor)).unwrap(), WalletNetworkPolicy::TorSocks5(tor));
        assert_eq!(resolve_network_policy(CoreSecurityProfile::PrivateCloud, false, Some(tor)).unwrap(), WalletNetworkPolicy::TorSocks5(tor));
        assert!(resolve_network_policy(CoreSecurityProfile::PrivateCloud, true, None).is_err());
        assert_eq!(resolve_network_policy(CoreSecurityProfile::PrivateCloud, false, None).unwrap(), WalletNetworkPolicy::DirectDegraded);
        // Zcash funds transport parity: PrivateCloud defaults to Tor-required and NEVER silently degrades.
        assert_eq!(resolve_zcash_network_policy(CoreSecurityProfile::LocalOnly, false, Some(tor)).unwrap(), WalletNetworkPolicy::Offline);
        assert_eq!(resolve_zcash_network_policy(CoreSecurityProfile::LocalOnly, true, Some(tor)).unwrap(), WalletNetworkPolicy::Offline);
        assert!(resolve_zcash_network_policy(CoreSecurityProfile::AnonCloud, false, None).is_err());
        assert!(resolve_zcash_network_policy(CoreSecurityProfile::AnonCloud, true, None).is_err());
        assert_eq!(resolve_zcash_network_policy(CoreSecurityProfile::AnonCloud, true, Some(tor)).unwrap(), WalletNetworkPolicy::TorSocks5(tor));
        assert!(resolve_zcash_network_policy(CoreSecurityProfile::PrivateCloud, false, None).is_err());
        assert_eq!(resolve_zcash_network_policy(CoreSecurityProfile::PrivateCloud, false, Some(tor)).unwrap(), WalletNetworkPolicy::TorSocks5(tor));
        assert_eq!(resolve_zcash_network_policy(CoreSecurityProfile::PrivateCloud, true, None).unwrap(), WalletNetworkPolicy::DirectDegraded);
    }
    #[tokio::test]
    async fn tunnel_endpoints_allow_443_and_9067_and_block_unlisted_ports() {
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, u16)>::new()));
        let seen_clone = Arc::clone(&seen);
        let socks_task = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut s, _)) = socks_listener.accept().await {
                    let mut buf = [0u8; 3]; s.read_exact(&mut buf).await.unwrap(); s.write_all(&[0x05, 0x02]).await.unwrap();
                    let mut ah = [0u8; 2]; s.read_exact(&mut ah).await.unwrap();
                    let mut u = vec![0u8; ah[1] as usize]; s.read_exact(&mut u).await.unwrap();
                    let mut pl = [0u8; 1]; s.read_exact(&mut pl).await.unwrap();
                    let mut p = vec![0u8; pl[0] as usize]; s.read_exact(&mut p).await.unwrap();
                    s.write_all(&[0x01, 0x00]).await.unwrap();
                    let mut rh = [0u8; 5]; s.read_exact(&mut rh).await.unwrap();
                    let mut d = vec![0u8; rh[4] as usize]; s.read_exact(&mut d).await.unwrap();
                    let mut port_be = [0u8; 2]; s.read_exact(&mut port_be).await.unwrap();
                    seen_clone.lock().unwrap().push((String::from_utf8(d).unwrap(), u16::from_be_bytes(port_be)));
                    s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await.unwrap();
                }
            }
        });
        let tunnel = ShieldedWalletTunnel::start_endpoints(
            HashSet::from([TunnelEndpoint::new("testnet.zec.rocks", 443), TunnelEndpoint::new("lwd.testnet.example", 9067)]),
            TunnelUpstream::TorSocks5(socks_addr),
        ).await.unwrap();
        let mut resp = [0u8; 64];
        for bad in ["CONNECT testnet.zec.rocks:9067 HTTP/1.1\r\n\r\n", "CONNECT lwd.testnet.example:443 HTTP/1.1\r\n\r\n", "CONNECT evil.example:9067 HTTP/1.1\r\n\r\n", "CONNECT testnet.zec.rocks:80 HTTP/1.1\r\n\r\n"] {
            let mut c = TcpStream::connect(("127.0.0.1", tunnel.port())).await.unwrap();
            c.write_all(bad.as_bytes()).await.unwrap();
            let n = c.read(&mut resp).await.unwrap();
            assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 403"), "expected 403 for {bad}");
        }
        for ok in ["CONNECT testnet.zec.rocks:443 HTTP/1.1\r\n\r\n", "CONNECT lwd.testnet.example:9067 HTTP/1.1\r\n\r\n"] {
            let mut c = TcpStream::connect(("127.0.0.1", tunnel.port())).await.unwrap();
            c.write_all(ok.as_bytes()).await.unwrap();
            let n = c.read(&mut resp).await.unwrap();
            assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 200"), "expected 200 for {ok}");
        }
        socks_task.await.unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![("testnet.zec.rocks".into(), 443), ("lwd.testnet.example".into(), 9067)]);
        tunnel.stop();
    }
    #[test]
    fn parse_connect_host_enforces_443_and_valid_domain() {
        let host = |b: &[u8]| parse_connect_request(b).map(|r| r.host);
        assert_eq!(host(b"CONNECT Ethereum-RPC.PublicNode.com:443 HTTP/1.1\r\nHost: x"), Some("ethereum-rpc.publicnode.com".into()));
        assert_eq!(host(b"CONNECT ethereum-rpc.publicnode.com:80 HTTP/1.1"), None);
        assert_eq!(host(b"GET https://ethereum-rpc.publicnode.com HTTP/1.1"), None);
        assert_eq!(host(b"CONNECT 127.0.0.1:443 HTTP/1.1"), None);
    }
    #[tokio::test]
    async fn tunnel_enforces_host_allowlist_and_forwards_over_socks5_remote_dns() {
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
        let seen_clone = Arc::clone(&seen);
        let socks_task = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut s, _)) = socks_listener.accept().await {
                    let mut greet = [0u8; 3]; s.read_exact(&mut greet).await.unwrap(); assert_eq!(greet, [0x05, 0x01, 0x02]);
                    s.write_all(&[0x05, 0x02]).await.unwrap();
                    let mut ah = [0u8; 2]; s.read_exact(&mut ah).await.unwrap(); assert_eq!(ah[0], 0x01);
                    let mut user = vec![0u8; ah[1] as usize]; s.read_exact(&mut user).await.unwrap();
                    let mut plen = [0u8; 1]; s.read_exact(&mut plen).await.unwrap();
                    let mut pass = vec![0u8; plen[0] as usize]; s.read_exact(&mut pass).await.unwrap();
                    s.write_all(&[0x01, 0x00]).await.unwrap();
                    let mut rh = [0u8; 5]; s.read_exact(&mut rh).await.unwrap(); assert_eq!(&rh[..4], &[0x05, 0x01, 0x00, 0x03]);
                    let mut domain = vec![0u8; rh[4] as usize]; s.read_exact(&mut domain).await.unwrap();
                    let mut port_be = [0u8; 2]; s.read_exact(&mut port_be).await.unwrap(); assert_eq!(u16::from_be_bytes(port_be), 443);
                    seen_clone.lock().unwrap().push((String::from_utf8(user).unwrap(), String::from_utf8(pass).unwrap(), String::from_utf8(domain).unwrap()));
                    s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await.unwrap();
                    let mut payload = [0u8; 4]; s.read_exact(&mut payload).await.unwrap(); s.write_all(&payload).await.unwrap();
                }
            }
        });
        let tunnel = ShieldedWalletTunnel::start(HashSet::from(["ppoi.fdi.network".into()]), TunnelUpstream::TorSocks5(socks_addr)).await.unwrap();
        let mut resp = vec![0u8; 64];
        let mut denied = TcpStream::connect(("127.0.0.1", tunnel.port())).await.unwrap();
        denied.write_all(b"CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n").await.unwrap();
        let n = denied.read(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 403"));
        let mut c1 = TcpStream::connect(("127.0.0.1", tunnel.port())).await.unwrap();
        c1.write_all(b"CONNECT ppoi.fdi.network:443 HTTP/1.1\r\nHost: ppoi.fdi.network:443\r\n\r\n").await.unwrap();
        let n = c1.read(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 200"));
        c1.write_all(b"PING").await.unwrap();
        let mut echo = [0u8; 4]; c1.read_exact(&mut echo).await.unwrap(); assert_eq!(&echo, b"PING");
        let auth_hdr = BASE64.encode("swap-circuit-7:x");
        let mut c2 = TcpStream::connect(("127.0.0.1", tunnel.port())).await.unwrap();
        c2.write_all(format!("CONNECT ppoi.fdi.network:443 HTTP/1.1\r\nHost: ppoi.fdi.network:443\r\nProxy-Authorization: Basic {auth_hdr}\r\n\r\n").as_bytes()).await.unwrap();
        let n = c2.read(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 200"));
        c2.write_all(b"PONG").await.unwrap(); c2.read_exact(&mut echo).await.unwrap(); assert_eq!(&echo, b"PONG");
        socks_task.await.unwrap();
        let rec = seen.lock().unwrap();
        assert_eq!(rec.len(), 2);
        assert!(rec[0].0.starts_with("sw-cloak-") && rec[1].0.starts_with("sw-swap-circuit-7-") && rec[0].0 != rec[1].0 && rec[0].1 != rec[1].1);
        assert_eq!((rec[0].2.as_str(), rec[1].2.as_str()), ("ppoi.fdi.network", "ppoi.fdi.network"));
        tunnel.stop();
    }
    #[test]
    fn sidecar_proxy_env_omits_all_proxy_and_sets_artifact_and_no_proxy_ports() {
        let online = build_sidecar_proxy_env(Some(41_000), Some(8545), 52_000);
        let no_proxy = "127.0.0.1:8545,localhost:8545,127.0.0.1:52000,localhost:52000";
        assert!(online.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:41000") && !online.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(online.iter().any(|(k, v)| *k == "CLOAK_WALLET_ARTIFACT_PORT" && v == "52000") && online.iter().any(|(k, v)| *k == "CLOAK_WALLET_NO_PROXY" && v == no_proxy) && online.iter().any(|(k, v)| *k == "NO_PROXY" && v == no_proxy));
        let offline = build_sidecar_proxy_env(None, None, 53_000);
        assert!(offline.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:9") && offline.iter().any(|(k, v)| *k == "HTTP_PROXY" && v == "http://127.0.0.1:9") && !offline.iter().any(|(k, _)| *k == "ALL_PROXY"));
    }
    struct MockEngineTransport { sent_lines: Vec<String>, responses: VecDeque<Vec<String>>, alive: bool }
    impl MockEngineTransport {
        fn new(responses: Vec<Vec<&str>>) -> Self {
            Self { sent_lines: Vec::new(), responses: responses.into_iter().map(|b| b.into_iter().map(String::from).collect()).collect(), alive: true }
        }
    }
    impl WalletEngineTransport for MockEngineTransport {
        fn request(&mut self, request_line: Zeroizing<Vec<u8>>, on_progress: Option<&ProgressSink>) -> Result<Value, EngineCallError> {
            self.sent_lines.push(String::from_utf8_lossy(&request_line).into());
            let batch = self.responses.pop_front().ok_or_else(|| EngineCallError::Transport("unexpected request".into()))?;
            for line in batch {
                match parse_engine_line(line.as_bytes()).map_err(EngineCallError::Transport)? {
                    EngineLine::Progress(evt) => if let Some(s) = on_progress { s(evt); },
                    EngineLine::Ok(val) => return Ok(val),
                    EngineLine::Error(f) => return Err(EngineCallError::Failure(f)),
                }
            }
            Err(EngineCallError::Transport("missing final line".into()))
        }
        fn is_alive(&mut self) -> bool { self.alive }
        fn stop(&mut self) { self.alive = false; }
    }
    #[test]
    fn phase2_parsers_accept_verbatim_engine_protocol_rs_payloads() {
        let pool_json = json!({"ok":{"chainId":1,"asOfUnix":1_765_000_000i64,"staleAfterSeconds":900,"buckets":[{"tokenSymbol":"USDC","bucketAmountDecimal":"100","depositCount":14,"exitCount":9,"windowDays":30}],"isDistinctDepositorEstimate":false,"disclaimer":"Engine pool disclaimer"}}).to_string();
        let notes_json = json!({"ok":{"chainId":1,"asOfBlock":21_500_000u64,"asOfUnix":1_765_000_000i64,"notes":[{"id":"note-poi","tokenSymbol":"ETH","amountDecimal":"0.1","chainId":1,"lockReason":{"kind":"poiStandby","remainingSeconds":1800,"standbyEndsAtUnix":1_765_001_800i64},"receivedAtUnix":1_764_998_200i64,"commitmentPrefix":"0xabcd1234"},{"id":"note-spent","tokenSymbol":"ETH","amountDecimal":"0.5","chainId":1,"lockReason":{"kind":"spent"},"receivedAtUnix":1_764_900_000i64,"commitmentPrefix":"0xdeadbeef"}]}}).to_string();
        let activity_json = json!({"ok":{"chainId":1,"asOfUnix":1_765_000_000i64,"isEncryptedAtRest":true,"entries":[{"id":"act-1","kind":"transfer","tokenSymbol":"USDC","amountDecimal":"25.5","feeDecimal":"0.15","status":"confirmed","timestampUnix":1_765_000_000i64,"txHash":"0xfeedface","counterpartyLabel":"0zk1...9999","broadcastMode":"broadcaster"}]}}).to_string();
        let mut client = ShieldedEngineClient::new(Box::new(MockEngineTransport::new(vec![vec![&pool_json], vec![&notes_json], vec![&activity_json]])));
        let pool = client.pool_stats(ShieldedChainId::Ethereum).unwrap();
        assert_eq!((pool["status"].as_str(), pool["buckets"].as_array().unwrap().len(), pool["totalShieldedEvents"].as_u64()), (Some("available"), 1, Some(23)));
        assert_eq!((pool["buckets"][0]["symbol"].as_str(), pool["buckets"][0]["amountUnits"].as_str(), pool["buckets"][0]["depositCount"].as_u64(), pool["buckets"][0]["withdrawCount"].as_u64()), (Some("USDC"), Some("100000000"), Some(14), Some(9)));
        assert_eq!(pool["disclaimer"].as_str(), Some("Engine pool disclaimer"));
        let notes = client.notes_and_utxos().unwrap();
        assert_eq!((notes["status"].as_str(), notes["asOfBlock"].as_u64(), notes["notes"].as_array().unwrap().len()), (Some("available"), Some(21_500_000), 1));
        assert_eq!((notes["notes"][0]["symbol"].as_str(), notes["notes"][0]["amountUnits"].as_str(), notes["notes"][0]["lockState"].as_str()), (Some("ETH"), Some("100000000000000000"), Some("poiStandby")));
        assert!(notes["notes"][0]["unlocksAt"].is_string() && notes["notes"][0]["commitmentShort"].as_str() == Some("0xabcd1234"));
        let act = client.activity_history().unwrap();
        assert_eq!((act["status"].as_str(), act["entries"].as_array().unwrap().len()), (Some("available"), 1));
        assert_eq!((act["entries"][0]["symbol"].as_str(), act["entries"][0]["amountUnits"].as_str(), act["entries"][0]["feeUnits"].as_str()), (Some("USDC"), Some("25500000"), Some("150000")));
        assert_eq!((act["entries"][0]["counterparty"].as_str(), act["entries"][0]["txHash"].as_str()), (Some("0zk1...9999"), Some("0xfeedface")));
        assert!(act["entries"][0]["timestamp"].as_str().unwrap_or("").starts_with("2025-"));
    }
    #[test]
    fn engine_client_speaks_protocol_rs_and_handles_phase2_unavailable_gracefully() {
        let quote_ok = r#"{"ok":{"action":{"kind":"deposit","token":null,"amount":"100000000000000000"},"protocolFee":"250000000000000","arrives":"99750000000000000","networkFee":"2100000000000000","transactions":[{"gasLimit":"210000","maxFeePerGas":"10000000000","maxPriorityFeePerGas":"1000000000"}]}}"#;
        let sent_ok = r#"{"ok":{"transactions":["0xabc123"],"snapshot":{"block":42,"private":[],"public":[]}}}"#;
        let invalid_req = r#"{"error":{"code":"invalid-request","message":"The request could not be read."}}"#;
        let note_ok = r#"{"ok":{"asOfBlock":42,"notes":[{"id":"n1","token":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","symbol":"USDC","decimals":6,"amountUnits":"100000000","lockState":"poiStandby","lockReason":"Waiting for 1-hour Private Proof of Innocence standby window."}]}}"#;
        let mut client = ShieldedEngineClient::new(Box::new(MockEngineTransport::new(vec![
            vec![r#"{"ok":{"phrase":"word1 word2"}}"#],
            vec![r#"{"progress":{"block":10,"target":42}}"#, r#"{"ok":{"block":42,"private":[],"public":[]}}"#],
            vec![quote_ok], vec![r#"{"progress":{"step":"proving"}}"#, sent_ok],
            vec![invalid_req], vec![invalid_req], vec![note_ok],
        ])));
        assert_eq!(*client.phrase().unwrap(), "word1 word2");
        let progress_seen = Arc::new(Mutex::new(Vec::<ShieldedProgressEventDto>::new()));
        let sink_ref = Arc::clone(&progress_seen);
        let sink = move |evt: ShieldedProgressEventDto| sink_ref.lock().unwrap().push(evt);
        assert_eq!(client.sync(Some(&sink)).unwrap()["block"], 42);
        let quote = client.quote(&ShieldedAction::Deposit { token: None, amount: "100000000000000000".into() }).unwrap();
        assert_eq!(quote["arrives"], "99750000000000000");
        assert_eq!(client.send(&quote, Some(&sink)).unwrap()["transactions"], json!(["0xabc123"]));
        assert_eq!(progress_seen.lock().unwrap().len(), 2);
        assert_eq!(client.pool_stats(ShieldedChainId::Ethereum).unwrap()["status"], "unavailable");
        assert!(client.is_alive());
        let notes = client.notes_and_utxos().unwrap();
        assert_eq!((notes["status"].as_str(), notes["notes"].as_array().unwrap().len(), notes["notes"][0]["lockState"].as_str()), (Some("available"), 1, Some("poiStandby")));
    }
    struct MockClipboard { seq: AtomicU64, contents: Mutex<Option<String>> }
    impl MockClipboard {
        fn new() -> Self { Self { seq: AtomicU64::new(1), contents: Mutex::new(None) } }
        fn external_copy(&self, text: &str) { *self.contents.lock().unwrap() = Some(text.into()); self.seq.fetch_add(1, Ordering::SeqCst); }
        fn text(&self) -> Option<String> { self.contents.lock().unwrap().clone() }
    }
    impl ClipboardBacking for MockClipboard {
        fn write_secret(&self, text: &str, _sensitive: bool) -> Result<u64, String> { *self.contents.lock().unwrap() = Some(text.into()); Ok(self.seq.fetch_add(1, Ordering::SeqCst) + 1) }
        fn current_marker(&self) -> u64 { self.seq.load(Ordering::SeqCst) }
        fn clear(&self) -> Result<(), String> { *self.contents.lock().unwrap() = None; self.seq.fetch_add(1, Ordering::SeqCst); Ok(()) }
    }
    #[tokio::test]
    async fn clipboard_auto_clear_respects_sequence_number_discipline() {
        let backing = Arc::new(MockClipboard::new());
        let guard = Arc::new(AutoClearClipboard::new(backing.clone(), Duration::from_millis(25)));
        guard.copy_with_auto_clear("secret-phrase", true).unwrap();
        assert_eq!(backing.text().as_deref(), Some("secret-phrase"));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(backing.text(), None);
        guard.copy_with_auto_clear("secret-phrase-2", true).unwrap();
        backing.external_copy("user-unrelated-text");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(backing.text().as_deref(), Some("user-unrelated-text"));
        guard.copy_with_auto_clear("0zk1234", false).unwrap();
        assert!(guard.clear_now_if_owned() && backing.text().is_none());
    }
    #[test]
    fn csv_export_neutralizes_formula_injection_and_redacts_by_default() {
        assert_eq!(csv_safe_cell("=HYPERLINK(\"http://evil\")"), "\"'=HYPERLINK(\"\"http://evil\"\")\"");
        assert_eq!(csv_safe_cell("+1+1"), "'+1+1");
        assert_eq!(csv_safe_cell("-CMD|'/C calc'!A0"), "'-CMD|'/C calc'!A0");
        assert_eq!(csv_safe_cell("@SUM(A1:A2)"), "'@SUM(A1:A2)");
        assert_eq!(csv_safe_cell("  =1+1"), "'  =1+1");
        assert_eq!(csv_safe_cell("USDC"), "USDC");
        let entries = vec![ShieldedActivityEntryDto {
            id: "a1".into(), timestamp: "2026-12-06T03:00:00Z".into(), kind: "withdraw".into(),
            token: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".into()), symbol: "USDC".into(),
            decimals: 6, amount_units: "100000000".into(), fee_units: Some("250000".into()),
            counterparty: Some("0x1111222233334444555566667777888899990000".into()),
            tx_hash: Some("0xdeadbeef".into()), block_number: Some(26_559_011), status: "confirmed".into(), memo: Some("=SUM(A1:A9)".into()),
        }];
        let redacted = format_activity_csv(&entries, false);
        assert!(redacted.contains("[REDACTED]") && !redacted.contains("0x11112222") && !redacted.contains("0xdeadbeef") && !redacted.contains("SUM"));
        let unredacted = format_activity_csv(&entries, true);
        assert!(unredacted.contains("0x1111222233334444555566667777888899990000") && unredacted.contains("'=SUM(A1:A9)"));
    }
    #[test]
    fn phase3_multichain_configs_allowlist_canonical_rpc_and_bridge_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let dummy = dir.path().join("test-chain.json");
        let arb = build_network_config(ShieldedChainId::Arbitrum, &dummy).unwrap();
        assert_eq!(arb.network_json["chainID"], json!(42_161u64));
        assert!(arb.allowed_hosts.contains("arbitrum-one-rpc.publicnode.com") && arb.allowed_hosts.contains("api.cow.fi") && arb.allowed_hosts.contains("app.across.to"));
        let base = build_network_config(ShieldedChainId::Base, &dummy).unwrap();
        assert_eq!(base.network_json["chainID"], json!(8_453u64));
        assert!(base.allowed_hosts.contains("base-rpc.publicnode.com") && base.allowed_hosts.contains("iris-api.circle.com"));
        let arc = build_network_config(ShieldedChainId::Arc, &dummy).unwrap();
        assert_eq!(arc.network_json["chainID"], json!(5_042u64));
        assert!(arc.allowed_hosts.contains("rpc.arc.network"));
    }
    #[test]
    fn phase3_rpc_client_handles_graceful_fallback_and_alias_routing() {
        use crate::shielded_phase3::PrivateAiFundingTarget;
        let ai_ok = json!({"ok":{"quote":{"quoteId":"ai-alias-1","target":"zkapi_eth","sourceChainId":1,"destinationChainId":1,"sourceTokenSymbol":"ETH","sourceAmountDecimal":"0.025","destinationTokenSymbol":"ETH","freshEphemeralAddress":"0x742d35Cc6634C0532925a3b844Bc454e4438f44e","addressIndex":1,"isolatedTorCircuitId":"tor-circ-12345678","routeSummary":"Ethereum Shielded ETH -> zkAPI Ephemeral ETH","estimatedAiCreditsUsd":"62.50","minReceivedDecimal":"0.0245","feeDecimal":"0.0005","chainlinkReferenceRateDecimal":"1.0","chainlinkOracle":{"feedAddress":"0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419","pairLabel":"ETH / ETH","referenceRateDecimal":"1.0","updatedAtUnix":1780000000,"heartbeatSeconds":3600},"expiresAtUnix":1780000300,"exactQuoteSha256":"deadbeef"}}}).to_string();
        let inv = r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#;
        let unk = r#"{"error":{"code":"unknown-op","message":"unknown op"}}"#;
        let mut client = ShieldedEngineClient::new(Box::new(MockEngineTransport::new(vec![vec![inv], vec![unk], vec![inv], vec![unk], vec![inv], vec![&ai_ok]])));
        let chains = client.supported_chains().unwrap();
        assert_eq!((chains["status"].as_str(), chains["isFallbackCatalog"].as_bool()), (Some("unavailable"), Some(true)));
        let arr = chains["chains"].as_array().unwrap();
        assert!(arr.iter().any(|c| c["chainId"] == 8_453) && arr.iter().any(|c| c["chainId"] == 5_042));
        let ai_req = PrivateAiFundQuoteRequestDto {
            target: PrivateAiFundingTarget::ZkapiEth, source_chain_id: ShieldedChainId::Ethereum,
            source_token_symbol: "ETH".into(), source_token_address: None, source_amount_decimal: "0.025".into(),
            max_slippage_bps: 50, require_isolated_tor_circuit: true, destination_deposit_address: None,
        };
        let quote = client.private_ai_fund_quote(&ai_req).unwrap().expect("alias quote parsed");
        assert_eq!((quote.quote_id.as_str(), quote.target), ("ai-alias-1", PrivateAiFundingTarget::ZkapiEth));
    }
    #[test]
    fn phase4_rpc_client_handles_hardware_ephemeral_audit_and_graceful_fallbacks() {
        let inv = r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#;
        let hw_devices_ok = json!({"ok":{"usbOnly":true,"bluetoothBlocked":true,"custodyModel":"hardware_derived_software","challengeMessage":hardware_challenge_message(0),"derivationPath":"m/44'/60'/0'/0/0","minimumVersions":hardware_minimum_versions_json(),"devices":[{"deviceId":"usb-ledger-1","vendor":"ledger","model":"nano_x","transport":"usb_hid","firmwareVersion":"2.2.4","appVersion":"1.12.0","versionAllowed":true,"blockReason":null}],"disclosureSummary":HW_DISCLOSURE_SUMMARY}}).to_string();
        let hw_derive_ok = json!({"ok":{"phrase":"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","walletID":"hw-wlt-01","privateAddress":"0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd","publicAddress":"0x742d35Cc6634C0532925a3b844Bc454e4438f44e","custodyModel":"hardware_derived_software"}}).to_string();
        let vaults_ok = json!({"ok":{"vaults":[{"addressIndex":1,"ephemeralAddress":"0x742d35Cc6634C0532925a3b844Bc454e4438f44e","target":"veniceBaseUsdc","destinationChainId":8453,"tokenSymbol":"USDC","fundedAmountDecimal":"25.00","liveUsdcDecimal":"12.40","liveEthDecimal":"0.0005","fundingTxHash":"0xaa11","createdAtUnix":1780000100,"status":"funded"}]}}).to_string();
        let sweep_ok = json!({"ok":{"addressIndex":1,"ephemeralAddress":"0x742d35Cc6634C0532925a3b844Bc454e4438f44e","sweptTokenSymbol":"USDC","sweptAmountDecimal":"12.40","destinationPrivateAddress":"0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd","txHash":"0xbb22","status":"swept"}}).to_string();
        let audit_ok = json!({"ok":{"chainId":1,"auditedAtUnix":1780000200,"stateFileEncryptedV2":true,"statePermissionsOctal":"0600","opaqueStateFilename":true,"artifactsVerifiedCount":6,"artifactsTotalPinned":6,"tamperedArtifactPaths":[],"rpcQuorumCount":3,"rpcQuorumAgreed":true,"chainlinkLive":true,"ethUsdPrice":"2500.10","usdcUsdPrice":"1.0001","oracleAgeSeconds":42,"poiPosture":"enforced","tlsResumptionDisabled":true,"ephemeralVaultCount":1,"ephemeralReuseCount":0,"mainEoaCollisionCount":0,"consumedQuoteCount":1}}).to_string();
        let mut client = ShieldedEngineClient::new(Box::new(MockEngineTransport::new(vec![
            vec![inv], vec![&hw_devices_ok], vec![&hw_derive_ok], vec![&vaults_ok], vec![&sweep_ok], vec![&audit_ok], vec![inv], vec![inv],
        ])));
        let hw = client.hardware_devices(0).unwrap().expect("hw devices");
        assert!(hw.usb_only && hw.bluetooth_blocked && hw.devices.len() == 1 && hw.devices[0].model == "nano_x");
        let derive_req = HardwareDeriveRequestDto {
            vendor: "ledger".into(), model: "nano_x".into(), transport: "usb_hid".into(),
            firmware_version: "2.2.4".into(), app_version: Some("1.12.0".into()), account_index: 0,
            device_address: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into(),
            signature_hex: format!("0x{}", "cd".repeat(65)), disclosure_acknowledged: true,
        };
        let derived = client.hardware_derive_wallet(&derive_req).unwrap().expect("derived wallet");
        assert!(derived.wallet_id == "hw-wlt-01" && derived.private_address.starts_with("0zk"));
        let vaults = client.ephemeral_vaults().unwrap();
        assert_eq!((vaults["status"].as_str(), vaults["vaults"].as_array().unwrap().len(), vaults["vaults"][0]["addressIndex"].as_u64()), (Some("available"), 1, Some(1)));
        let swept = client.sweep_ephemeral(1).unwrap().expect("swept");
        assert_eq!(swept["status"].as_str(), Some("swept"));
        assert!(validate_sweep_destination_is_0zk(swept["destinationPrivateAddress"].as_str().unwrap(), &derived.private_address).is_ok());
        let rep = &client.privacy_audit().unwrap()["report"];
        assert!(rep["stateFileEncryptedV2"] == true && rep["tlsResumptionDisabled"] == true && rep["ephemeralReuseCount"] == 0 && rep["mainEoaCollisionCount"] == 0);
        let unavail = client.privacy_audit().unwrap();
        assert!(unavail["status"] == "unavailable" && unavail["report"].is_null());
    }
    #[test]
    fn v092_public_beta_gate_ppv2_hosts_artifact_progress_and_railoxide_pool_stats() {
        let dir = tempfile::tempdir().unwrap();
        let state = ShieldedWalletManager::new(dir.path().to_path_buf());
        assert!(!state.dev_toggle_available());
        assert_eq!(state.is_dev_enabled(), (true, "public-beta".to_string()));
        assert!(COMMON_ALLOWED_SERVICES.contains(&"api-v2.0xbow.io"));
        assert!(COMMON_ALLOWED_SERVICES.contains(&"relayer-v2-prod-149184580131.us-east1.run.app"));
        assert!(COMMON_ALLOWED_SERVICES.contains(&"gateway.pinata.cloud"));
        match parse_engine_line(br#"{"progress":{"circuit":"deposit","done":1,"total":3}}"#).unwrap() {
            EngineLine::Progress(ShieldedProgressEventDto::Artifact { circuit, done, total }) => {
                assert_eq!((circuit.as_str(), done, total), ("deposit", 1, 3));
            }
            _ => panic!("Expected Artifact progress event"),
        }
        let railoxide_pool = json!({
            "protocol": "privacy_pools_v2",
            "asOfBlock": 27_100_000u64,
            "aspApprovedLeafCount": 4_200u64,
            "buckets": [{"tokenSymbol": "ETH", "bucketAmountDecimal": "0.1", "depositCount": 42, "exitCount": 19, "windowDays": 30}],
            "tokenStats": [{"tokenSymbol": "ETH", "poolBalanceDecimal": "22.5", "deposits24h": 4, "deposits30d": 120, "exits24h": 2, "exits30d": 61, "totalDeposits": 420, "totalExits": 210, "trees": [], "sizeRanges": [], "exactAmounts": []}]
        });
        let norm = normalize_pool_stats(&railoxide_pool, ShieldedChainId::Base);
        assert_eq!(norm["protocol"].as_str(), Some("privacy_pools_v2"));
        assert_eq!(norm["aspApprovedLeafCount"].as_u64(), Some(4_200));
        assert_eq!(norm["tokenStats"].as_array().map(Vec::len), Some(1));
        // Verify engine wire parity aliases: syncedBlock, tokens -> tokenStats, shield/privateTransfer/unshield activity kinds.
        let opened: ShieldedOpenedDto = serde_json::from_value(json!({
            "walletID": "w1", "privateAddress": "0zk1abc", "canSend": true, "syncedBlock": 12345u64
        })).unwrap();
        assert_eq!(opened.synced_checkpoint_block, Some(12345));
        let engine_pool = json!({
            "asOfBlock": 100u64, "buckets": [],
            "tokens": [{"tokenSymbol": "USDC", "poolBalanceDecimal": "10", "deposits24h": 1, "deposits30d": 1, "exits24h": 0, "exits30d": 0, "totalDeposits": 1, "totalExits": 0, "trees": [], "sizeRanges": [], "exactAmounts": []}]
        });
        let norm_engine_pool = normalize_pool_stats(&engine_pool, ShieldedChainId::Ethereum);
        assert_eq!(norm_engine_pool["status"].as_str(), Some("available"));
        assert_eq!(norm_engine_pool["tokenStats"].as_array().map(Vec::len), Some(1));
        let act = normalize_activity(&json!({
            "entries": [
                {"id": "1", "kind": "shield", "status": "confirmed", "symbol": "ETH", "amountUnits": "1"},
                {"id": "2", "kind": "privateTransfer", "status": "confirmed", "symbol": "ETH", "amountUnits": "1"},
                {"id": "3", "kind": "unshield", "status": "confirmed", "symbol": "ETH", "amountUnits": "1"},
                {"id": "4", "kind": "privateAiFund", "status": "confirmed", "symbol": "ETH", "amountUnits": "1"}
            ]
        }));
        let kinds: Vec<&str> = act["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["deposit", "send", "withdraw", "privateAiFund"]);
    }
}
