//! Dev-gated Windows Tauri v2 integration for Cloak's shared `cloak-wallet` Rust engine:
//! SHA-256 fail-closed sidecar verification, sandboxed child + Windows Job Object,
//! loopback HTTP `CONNECT :443` host-allowlist tunnel over Tor SOCKS5 (`IsolateSOCKSAuth` + `ATYP=0x03`),
//! JSON-RPC protocol framing, 30s sequence-number-guarded clipboard auto-clear, and Phase 2-4 IPC commands.

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cloak_core::{ProcessJobObject, SecurityProfile as CoreSecurityProfile, write_owner_only_atomically};
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::shielded_hw::{
    EngineHardwareDeriveReply, EphemeralVaultStatusDto, EphemeralVaultsResponseDto,
    HW_CUSTODY_MODEL, HW_DISCLOSURE_SUMMARY, HardwareCustodyError, HardwareCustodyMetadataDto,
    HardwareDeriveRequestDto, HardwareDeriveResultDto, HardwareDeviceDto,
    HardwareDevicesResponseDto, HardwareMinimumVersionsDto, HardwareTransport, HardwareVendor,
    LeanPcsWhirRequestDto, LeanPcsWhirResponseDto, LeanPcsWhirTelemetryDto,
    PrivacyAuditReportDto, PrivacyAuditResponseDto, SweepEphemeralRequestDto,
    SweepEphemeralResponseDto, WindowsUsbHidEnumerator, clear_custody_metadata,
    evaluate_hardware_policy, hardware_challenge_message, hardware_derivation_path,
    load_custody_metadata, scan_local_hardware_devices, validate_hardware_derive_request,
    validate_sweep_destination_is_0zk, wrap_hardware_derived_seed_in_vault,
};
use crate::shielded_phase3::{
    AiFundVerificationPolicy, Phase3ExecutionLedger, PrivateAiFundExecuteRequestDto,
    PrivateAiFundExecuteResponseDto, PrivateAiFundQuoteDto, PrivateAiFundQuoteRequestDto,
    PrivateAiFundQuoteResponseDto, PrivateSwapExecuteRequestDto, PrivateSwapExecuteResponseDto,
    PrivateSwapQuoteDto, PrivateSwapQuoteRequestDto, PrivateSwapQuoteResponseDto,
    SupportedChainInfoDto, SupportedChainsResponseDto, SwapVerificationPolicy,
    fallback_supported_chains, normalize_eip55_address, verify_private_ai_fund_quote,
    verify_private_swap_quote,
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
];

// ---------------------------------------------------------------------------
// Dev Gate & Network Configuration
// ---------------------------------------------------------------------------

camel_enum!(pub enum ShieldedWalletNetwork { Ethereum, Arbitrum, Polygon, Base, Arc, Tempo, Sepolia, TestChain });

impl ShieldedWalletNetwork {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ethereum => "ethereum", Self::Arbitrum => "arbitrum", Self::Polygon => "polygon",
            Self::Base => "base", Self::Arc => "arc", Self::Tempo => "tempo",
            Self::Sepolia => "sepolia", Self::TestChain => "testChain",
        }
    }
    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim() {
            "ethereum" => Some(Self::Ethereum), "arbitrum" => Some(Self::Arbitrum),
            "polygon" => Some(Self::Polygon), "base" => Some(Self::Base),
            "arc" => Some(Self::Arc), "tempo" => Some(Self::Tempo),
            "sepolia" => Some(Self::Sepolia),
            "testChain" | "test-chain" | "test_chain" => Some(Self::TestChain),
            _ => None,
        }
    }
    pub fn build_config(self, test_chain_file: &Path) -> Result<ShieldedWalletNetworkConfig, AppError> {
        let public_evm = |chain_id: u64, rpc_host: &str| {
            let mut hosts: HashSet<String> = COMMON_ALLOWED_SERVICES.iter().map(|&h| h.into()).collect();
            hosts.insert(rpc_host.into());
            Ok(ShieldedWalletNetworkConfig {
                network_json: json!({ "chainID": chain_id, "rpc": format!("https://{rpc_host}") }),
                allowed_hosts: hosts, test_chain_port: None, state_suffix: format!("-{chain_id}"),
            })
        };
        match self {
            Self::Ethereum => public_evm(1, "ethereum-rpc.publicnode.com"),
            Self::Arbitrum => public_evm(42_161, "arbitrum-one-rpc.publicnode.com"),
            Self::Polygon => public_evm(137, "polygon-bor-rpc.publicnode.com"),
            Self::Base => public_evm(8_453, "base-rpc.publicnode.com"),
            Self::Arc => public_evm(5_042, "rpc.arc.network"),
            Self::Tempo => public_evm(4_217, "rpc.tempo.xyz"),
            Self::Sepolia => public_evm(11_155_111, "ethereum-sepolia-rpc.publicnode.com"),
            Self::TestChain => {
                let bad = || AppError::Storage("Cloak couldn’t read the test chain’s details.".into());
                let raw = fs::read(test_chain_file).map_err(|e| if e.kind() == io::ErrorKind::NotFound { AppError::InvalidInput("Start the test chain first.".into()) } else { bad() })?;
                let parsed: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
                let chain_id = parsed.get("chainID").and_then(Value::as_u64).filter(|&id| id == 31_337).ok_or_else(bad)?;
                let rpc = parsed.get("rpc").and_then(Value::as_str).ok_or_else(bad)?;
                let instance = parsed.get("instance").and_then(Value::as_str).filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(bad)?;
                let port = parse_loopback_http_port(rpc).ok_or_else(bad)?;
                Ok(ShieldedWalletNetworkConfig {
                    network_json: json!({ "chainID": chain_id, "rpc": rpc, "testChain": parsed }),
                    allowed_hosts: HashSet::from(["raw.githubusercontent.com".into()]),
                    test_chain_port: Some(port), state_suffix: format!("-{chain_id}-{instance}"),
                })
            }
        }
    }
}

fn parse_loopback_http_port(rpc: &str) -> Option<u16> {
    rpc.strip_prefix("http://127.0.0.1:")?.split('/').next()?.parse().ok()
}

#[derive(Debug, Clone)]
pub struct ShieldedWalletNetworkConfig {
    pub network_json: Value, pub allowed_hosts: HashSet<String>, pub test_chain_port: Option<u16>, pub state_suffix: String,
}

camel_enum!(pub enum TransportModeDto { Offline, Tor, TorRequiredUnavailable, DirectDegraded });
camel_struct!(pub struct ShieldedWalletDevStatusDto {
    pub enabled: bool, pub dev_toggle_available: bool, pub gate_source: String,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>,
});

fn env_truthy(val: &str) -> bool { matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on") }

pub fn compile_or_env_dev_flag() -> Option<&'static str> {
    if option_env!("CLOAK_SHIELDED_WALLET_DEV").is_some_and(env_truthy) { return Some("compile-flag"); }
    if std::env::var("CLOAK_SHIELDED_WALLET_DEV").ok().as_deref().is_some_and(env_truthy) { return Some("env"); }
    None
}

// ---------------------------------------------------------------------------
// SecurityProfile + Tor Policy (Fail-Closed) & Sidecar SHA-256 Verifier
// ---------------------------------------------------------------------------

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
        CoreSecurityProfile::AnonCloud => tor_socks.map(WalletNetworkPolicy::TorSocks5).ok_or_else(|| AppError::SecurityProfileBlocked("Anon Private Cloud requires Tor to be running before Shielded Wallet can connect.".into())),
        CoreSecurityProfile::PrivateCloud => match tor_socks {
            Some(addr) => Ok(WalletNetworkPolicy::TorSocks5(addr)),
            None if token_tor_enabled => Err(AppError::SecurityProfileBlocked("Tor routing is required by your Firewall settings, but Tor is not running. Start Tor in Private Cloud first.".into())),
            None => Ok(WalletNetworkPolicy::DirectDegraded),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSidecar { pub path: PathBuf, pub sha256_hex: String }

fn target_triple_suffix() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))] { "x86_64-pc-windows-msvc" }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))] { "aarch64-pc-windows-msvc" }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))] { "aarch64-apple-darwin" }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))] { "x86_64-apple-darwin" }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))] { "aarch64-unknown-linux-gnu" }
    #[cfg(not(any(all(target_os = "windows", target_arch = "x86_64"), all(target_os = "windows", target_arch = "aarch64"), all(target_os = "macos", target_arch = "aarch64"), all(target_os = "macos", target_arch = "x86_64"), all(target_os = "linux", target_arch = "aarch64"))))]
    { "x86_64-unknown-linux-gnu" }
}

pub fn locate_wallet_sidecar() -> Option<PathBuf> {
    if compile_or_env_dev_flag().is_some() && let Ok(custom) = std::env::var("CLOAK_WALLET_BIN") {
        let p = PathBuf::from(custom.trim());
        if p.is_file() { return Some(p); }
    }
    let triple = target_triple_suffix();
    let names = if cfg!(windows) { [format!("cloak-wallet-{triple}.exe"), "cloak-wallet.exe".into()] } else { [format!("cloak-wallet-{triple}"), "cloak-wallet".into()] };
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    for dir in [exe_dir.clone(), exe_dir.join("binaries"), exe_dir.join("..").join("Resources").join("binaries")] {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() { return Some(candidate); }
        }
    }
    None
}

fn is_valid_sha256_hex(raw: &str) -> bool { raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit()) }

fn constant_time_eq_ascii(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x.to_ascii_lowercase() ^ y.to_ascii_lowercase())) == 0
}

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

fn expected_sha256_for_sidecar(path: &Path, allow_env_override: bool) -> Option<String> {
    if let Some(p) = option_env!("CLOAK_WALLET_SHA256").map(str::trim).filter(|h| is_valid_sha256_hex(h)) { return Some(p.to_ascii_lowercase()); }
    if allow_env_override && let Ok(e) = std::env::var("CLOAK_SHIELDED_WALLET_SHA256") && is_valid_sha256_hex(e.trim()) { return Some(e.trim().to_ascii_lowercase()); }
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
        AppError::Runtime("Refusing to launch cloak-wallet: missing SHA-256 verification digest (run stage-wallet-dev.ps1).".into())
    })?;
    let mut file = fs::File::open(path).map_err(|_| AppError::Runtime("Could not open cloak-wallet binary for integrity check.".into()))?;
    let (mut hasher, mut buf) = (Sha256::new(), [0u8; 64 * 1024]);
    loop {
        let n = file.read(&mut buf).map_err(|_| AppError::Runtime("Could not read cloak-wallet binary for integrity check.".into()))?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if !constant_time_eq_ascii(&actual, expected) {
        return Err(AppError::Runtime("Refusing to launch cloak-wallet: SHA-256 integrity verification failed.".into()));
    }
    Ok(VerifiedSidecar { path: path.to_path_buf(), sha256_hex: actual })
}

// ---------------------------------------------------------------------------
// Loopback Host-Allowlist Tunnel (HTTP CONNECT :443 -> Tor SOCKS5 / Direct)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelUpstream { TorSocks5(SocketAddr), Direct }

pub struct ShieldedWalletTunnel { port: u16, shutdown_tx: watch::Sender<bool> }

impl ShieldedWalletTunnel {
    pub async fn start(allowed_hosts: HashSet<String>, upstream: TunnelUpstream) -> Result<Self, AppError> {
        let normalized_hosts: Arc<HashSet<String>> = Arc::new(
            allowed_hosts.into_iter().map(|h| h.trim().to_ascii_lowercase()).filter(|h| is_valid_domain_host(h)).collect(),
        );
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
                            let hosts = Arc::clone(&normalized_hosts);
                            tokio::spawn(async move { handle_tunnel_client(client, hosts, upstream).await; });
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

fn is_valid_domain_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && host.parse::<IpAddr>().is_err() && host.split('.').all(|l| {
        !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest { pub host: String, pub circuit_tag: Option<String> }

pub fn parse_connect_request(head: &[u8]) -> Option<ConnectRequest> {
    let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, authority, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || method != "CONNECT" || version != "HTTP/1.1" { return None; }
    let host = authority.strip_suffix(":443")?.to_ascii_lowercase();
    if !is_valid_domain_host(&host) { return None; }
    let mut circuit_tag = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') && name.trim().eq_ignore_ascii_case("proxy-authorization") {
            let trimmed = val.trim();
            if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("basic ")
                && let Ok(decoded) = BASE64.decode(trimmed[6..].trim())
                && let Ok(creds) = std::str::from_utf8(&decoded)
            {
                let raw_user = creds.split_once(':').map_or(creds, |(u, _)| u);
                let sanitized: String = raw_user.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(96).collect();
                if !sanitized.is_empty() { circuit_tag = Some(sanitized); break; }
            }
        }
    }
    Some(ConnectRequest { host, circuit_tag })
}

#[cfg(test)]
pub fn parse_connect_host_443(head: &[u8]) -> Option<String> { parse_connect_request(head).map(|r| r.host) }

fn isolation_credentials(circuit_tag: Option<&str>) -> (String, String) {
    let mut nonce = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let nonce_hex = hex::encode(nonce);
    let sanitized: String = circuit_tag.unwrap_or("cloak").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect();
    let tag = if sanitized.is_empty() { "cloak" } else { &sanitized };
    (format!("sw-{tag}-{}", &nonce_hex[..16]), nonce_hex[16..].into())
}

async fn handle_tunnel_client(mut client: TcpStream, allowed_hosts: Arc<HashSet<String>>, upstream_mode: TunnelUpstream) {
    let (mut buf, mut chunk) = (Vec::with_capacity(1024), [0u8; 1024]);
    let head_end = loop {
        if buf.len() >= TUNNEL_HEAD_LIMIT { let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await; return; }
        match tokio::time::timeout(Duration::from_secs(10), client.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => {
                let rem = TUNNEL_HEAD_LIMIT - buf.len();
                buf.extend_from_slice(&chunk[..n.min(rem)]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos; }
            }
            _ => return,
        }
    };
    let Some(req) = parse_connect_request(&buf[..head_end]).filter(|r| allowed_hosts.contains(&r.host)) else {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        return;
    };
    let early = &buf[(head_end + 4)..];
    let upstream_res = match upstream_mode {
        TunnelUpstream::TorSocks5(socks) => dial_socks5_domain(socks, &req.host, 443, req.circuit_tag.as_deref()).await,
        TunnelUpstream::Direct => tokio::time::timeout(Duration::from_secs(20), TcpStream::connect((req.host.as_str(), 443))).await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "upstream dial timeout")).and_then(|r| r),
    };
    let Ok(mut upstream) = upstream_res else { let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await; return; };
    if client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.is_err() { return; }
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
    auth.extend_from_slice(&[0x01, user.len() as u8]);
    auth.extend_from_slice(user.as_bytes());
    auth.push(pass.len() as u8);
    auth.extend_from_slice(pass.as_bytes());
    stream.write_all(&auth).await?;
    read_exact_to(&mut stream, &mut resp, 15, "Tor SOCKS5 auth timeout").await?;
    if resp != [0x01, 0x00] { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Tor SOCKS5 proxy rejected isolation credentials")); }

    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hb.len() as u8]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;

    let mut hdr = [0u8; 4];
    read_exact_to(&mut stream, &mut hdr, 30, "Tor SOCKS5 connect reply timeout").await?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(io::Error::new(io::ErrorKind::ConnectionRefused, format!("Tor SOCKS5 connect failed (code 0x{:02x})", hdr[1])));
    }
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
// 30-Second Sequence-Number-Guarded Clipboard Auto-Clear
// ---------------------------------------------------------------------------

pub trait ClipboardBacking: Send + Sync {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String>;
    fn current_marker(&self) -> u64;
    fn clear(&self) -> Result<(), String>;
}

pub struct SystemClipboardBacking { #[cfg(not(windows))] app: AppHandle }
impl SystemClipboardBacking {
    pub fn new(#[allow(unused_variables)] app: AppHandle) -> Self { Self { #[cfg(not(windows))] app } }
}

#[cfg(windows)]
mod win32_clipboard {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{copy_nonoverlapping, null_mut};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT_FMT: u32 = 13;
    fn wide_nul(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect() }

    unsafe fn set_global_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if hmem.is_null() { return Err("GlobalAlloc failed for clipboard".into()); }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() { unsafe { GlobalFree(hmem); } return Err("GlobalLock failed for clipboard".into()); }
        unsafe { copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len()); GlobalUnlock(hmem); }
        if unsafe { SetClipboardData(format, hmem) }.is_null() { unsafe { GlobalFree(hmem); } return Err("SetClipboardData failed".into()); }
        Ok(())
    }

    pub fn sequence_number() -> u64 { unsafe { u64::from(GetClipboardSequenceNumber()) } }

    pub fn write_text(text: &str, sensitive: bool) -> Result<u64, String> {
        let wide = wide_nul(text);
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * std::mem::size_of::<u16>()) };
        if unsafe { OpenClipboard(null_mut()) } == 0 { return Err("Could not open Windows clipboard".into()); }
        let result = (|| -> Result<(), String> {
            if unsafe { EmptyClipboard() } == 0 { return Err("Could not empty Windows clipboard".into()); }
            unsafe { set_global_bytes(CF_UNICODETEXT_FMT, bytes)? };
            if sensitive {
                let zero_dword = 0u32.to_ne_bytes();
                for name in ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
                    let fmt = unsafe { RegisterClipboardFormatW(wide_nul(name).as_ptr()) };
                    if fmt != 0 { let _ = unsafe { set_global_bytes(fmt, &zero_dword) }; }
                }
            }
            Ok(())
        })();
        unsafe { CloseClipboard(); }
        result?;
        Ok(sequence_number())
    }

    pub fn clear() -> Result<(), String> {
        if unsafe { OpenClipboard(null_mut()) } == 0 { return Err("Could not open Windows clipboard".into()); }
        let ok = unsafe { EmptyClipboard() } != 0;
        unsafe { CloseClipboard(); }
        if ok { Ok(()) } else { Err("Could not clear Windows clipboard".into()) }
    }
}

#[cfg(not(windows))]
fn hash_marker(text: &str) -> u64 {
    let d = Sha256::digest(text.as_bytes());
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

impl ClipboardBacking for SystemClipboardBacking {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String> {
        #[cfg(windows)] { win32_clipboard::write_text(text, sensitive) }
        #[cfg(not(windows))] {
            let _ = sensitive;
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app.clipboard().write_text(text.to_string()).map_err(|e| e.to_string())?;
            Ok(hash_marker(text))
        }
    }
    fn current_marker(&self) -> u64 {
        #[cfg(windows)] { win32_clipboard::sequence_number() }
        #[cfg(not(windows))] {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app.clipboard().read_text().map(|t| hash_marker(&t)).unwrap_or(0)
        }
    }
    fn clear(&self) -> Result<(), String> {
        #[cfg(windows)] { win32_clipboard::clear() }
        #[cfg(not(windows))] {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app.clipboard().clear().map_err(|e| e.to_string())
        }
    }
}

struct TrackedClipboardCopy { generation: u64, marker: u64 }

pub struct ShieldedClipboardGuard {
    backing: Arc<dyn ClipboardBacking>, clear_delay: Duration, generation: AtomicU64, tracked: Mutex<Option<TrackedClipboardCopy>>,
}

impl ShieldedClipboardGuard {
    pub fn new(backing: Arc<dyn ClipboardBacking>, clear_delay: Duration) -> Self {
        Self { backing, clear_delay, generation: AtomicU64::new(0), tracked: Mutex::new(None) }
    }
    pub fn copy_with_auto_clear(self: &Arc<Self>, text: &str, sensitive: bool) -> Result<u64, AppError> {
        let marker = self.backing.write_secret(text, sensitive).map_err(AppError::Runtime)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.tracked.lock() { *g = Some(TrackedClipboardCopy { generation, marker }); }
        let (this, delay) = (Arc::clone(self), self.clear_delay);
        tokio::spawn(async move { tokio::time::sleep(delay).await; this.clear_if_generation_and_marker_match(generation); });
        Ok(self.clear_delay.as_secs())
    }
    pub fn clear_now_if_owned(&self) -> bool {
        let Some(entry) = self.tracked.lock().ok().and_then(|mut g| g.take()) else { return false; };
        if self.backing.current_marker() == entry.marker { let _ = self.backing.clear(); return true; }
        false
    }
    fn clear_if_generation_and_marker_match(&self, expected_gen: u64) {
        let entry = self.tracked.lock().ok().and_then(|mut g| {
            g.as_ref().is_some_and(|c| c.generation == expected_gen).then(|| g.take()).flatten()
        });
        if let Some(e) = entry && self.backing.current_marker() == e.marker { let _ = self.backing.clear(); }
    }
}

// ---------------------------------------------------------------------------
// Shared JSON-RPC Protocol Types & Phase 2 Views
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

camel_struct!(pub struct ShieldedGasDto { pub gas_limit: String, pub max_fee_per_gas: String, pub max_priority_fee_per_gas: String });
camel_struct!(pub struct ShieldedQuoteDto { pub action: ShieldedAction, pub protocol_fee: String, pub arrives: String, pub network_fee: String, pub transactions: Vec<ShieldedGasDto> });
camel_struct!(pub struct ShieldedPrivateBalanceDto { pub token: String, pub symbol: String, pub decimals: u8, pub available: String, pub pending: String });
camel_struct!(pub struct ShieldedPublicBalanceDto { pub token: Option<String>, pub symbol: String, pub decimals: u8, pub amount: String });
camel_struct!(pub struct ShieldedSnapshotDto { pub block: u64, pub private: Vec<ShieldedPrivateBalanceDto>, pub public: Vec<ShieldedPublicBalanceDto> });
camel_struct!(pub struct ShieldedOpenedDto {
    #[serde(rename = "walletID", alias = "walletId")] pub wallet_id: String,
    pub private_address: String, pub public_address: Option<String>, pub can_send: bool, pub snapshot: Option<ShieldedSnapshotDto>,
});
camel_struct!(pub struct ShieldedSentDto { pub transactions: Vec<String>, pub snapshot: ShieldedSnapshotDto });
camel_struct!(pub struct ShieldedWalletStatusDto {
    pub dev_enabled: bool, pub has_wallet: bool, pub network: ShieldedWalletNetwork,
    pub transport_mode: TransportModeDto, pub tor_socks_addr: Option<String>, pub is_open: bool,
    pub opened: Option<ShieldedOpenedDto>, pub snapshot: Option<ShieldedSnapshotDto>, pub saved_at: Option<String>,
    pub sidecar_present: bool, pub sidecar_verified: bool, pub sidecar_message: Option<String>,
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShieldedProgressEventDto { Block { block: u64, target: u64 }, Step { step: String } }
camel_struct!(pub struct ShieldedQuoteHandleDto { pub quote_id: String, pub quote: ShieldedQuoteDto });

camel_enum!(pub enum Phase2DataStatus { Available, Empty, Unavailable });

camel_struct!(pub struct PoolBucketDto {
    #[serde(default)] pub token: Option<String>, pub symbol: String, pub label: String,
    #[serde(alias = "amount_units")] pub amount_units: String, pub decimals: u8,
    #[serde(default, alias = "deposit_count")] pub deposit_count: u64,
    #[serde(default, alias = "withdraw_count")] pub withdraw_count: u64,
    #[serde(default, alias = "recent_24h_count")] pub recent_24h_count: u64,
});
camel_struct!(pub struct PoolStatsResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>, pub network: String,
    pub as_of_block: Option<u64>, pub updated_at: Option<String>, pub is_stale: bool,
    pub stale_reason: Option<String>, pub buckets: Vec<PoolBucketDto>,
    pub total_shielded_events: u64, pub disclaimer: String,
});
impl PoolStatsResponseDto {
    fn unavailable(network: ShieldedWalletNetwork, reason: String) -> Self {
        Self {
            status: Phase2DataStatus::Unavailable, reason: Some(reason), network: network.as_str().into(),
            as_of_block: None, updated_at: None, is_stale: false, stale_reason: None,
            buckets: Vec::new(), total_shielded_events: 0, disclaimer: POOL_DISCLAIMER.into(),
        }
    }
}

fn default_decimals_for_symbol(symbol: &str) -> u8 {
    match symbol.trim().to_ascii_uppercase().as_str() { "USDC" | "USDT" | "USDC.E" => 6, "WBTC" => 8, _ => 18 }
}

fn decimal_to_units(decimal: &str, decimals: u8) -> String {
    let trimmed = decimal.trim().trim_start_matches('+');
    if trimmed.is_empty() || trimmed.starts_with('-') { return "0".into(); }
    let (whole_raw, frac_raw) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    let whole: String = whole_raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let frac: String = frac_raw.chars().filter(|c| c.is_ascii_digit()).collect();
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

fn resolve_sym_dec(sym: Option<String>, dec: Option<u8>) -> (String, u8) {
    let s = sym.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "ETH".into());
    let d = dec.unwrap_or_else(|| default_decimals_for_symbol(&s));
    (s, d)
}

camel_struct!(@de struct EnginePoolBucket {
    #[serde(default)] token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")] symbol: Option<String>,
    #[serde(default)] label: Option<String>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")] amount_units: Option<String>,
    #[serde(default, alias = "bucketAmountDecimal", alias = "bucket_amount_decimal")] bucket_amount_decimal: Option<String>,
    #[serde(default)] decimals: Option<u8>,
    #[serde(default, alias = "depositCount", alias = "deposit_count")] deposit_count: i64,
    #[serde(default, alias = "withdrawCount", alias = "withdraw_count", alias = "exitCount", alias = "exit_count")] withdraw_count: i64,
    #[serde(default, alias = "recent24hCount", alias = "recent_24h_count")] recent_24h_count: i64,
});
impl EnginePoolBucket {
    fn into_dto(self) -> PoolBucketDto {
        let (symbol, decimals) = resolve_sym_dec(self.symbol, self.decimals);
        let disp = self.bucket_amount_decimal.as_deref().unwrap_or("0");
        let amount_units = self.amount_units.unwrap_or_else(|| decimal_to_units(disp, decimals));
        let label = self.label.unwrap_or_else(|| format!("{disp} {symbol}"));
        PoolBucketDto {
            token: self.token, symbol, label, amount_units, decimals,
            deposit_count: u64::try_from(self.deposit_count).unwrap_or(0),
            withdraw_count: u64::try_from(self.withdraw_count).unwrap_or(0),
            recent_24h_count: u64::try_from(self.recent_24h_count).unwrap_or(0),
        }
    }
}

camel_struct!(@de struct EnginePoolStatsPayload {
    #[serde(default, alias = "as_of_block")] as_of_block: Option<u64>,
    #[serde(default, alias = "updated_at")] updated_at: Option<String>,
    #[serde(default, alias = "as_of_unix")] as_of_unix: Option<i64>,
    #[serde(default, alias = "stale_after_seconds")] stale_after_seconds: Option<i32>,
    #[serde(default, alias = "is_stale")] is_stale: Option<bool>,
    #[serde(default, alias = "stale_reason")] stale_reason: Option<String>,
    #[serde(default)] buckets: Vec<EnginePoolBucket>,
    #[serde(default, alias = "total_shielded_events")] total_shielded_events: Option<u64>,
    #[serde(default)] disclaimer: Option<String>,
});

camel_enum!(pub enum NoteLockState {
    #[serde(alias = "spendable")] Spendable,
    #[serde(alias = "poi_standby", alias = "poiStandby")] PoiStandby,
    #[serde(alias = "in_flight_broadcast", alias = "inFlightBroadcast")] InFlightBroadcast,
    #[serde(alias = "unconfirmed_block", alias = "unconfirmedBlock")] UnconfirmedBlock,
});
camel_struct!(pub struct ShieldedNoteDto {
    pub id: String, pub token: String, pub symbol: String, pub decimals: u8,
    #[serde(alias = "amount_units")] pub amount_units: String,
    #[serde(alias = "lock_state")] pub lock_state: NoteLockState,
    #[serde(alias = "lock_reason")] pub lock_reason: String,
    #[serde(default, alias = "unlocks_at")] pub unlocks_at: Option<String>,
    #[serde(default, alias = "block_number")] pub block_number: Option<u64>,
    #[serde(default, alias = "commitment_short")] pub commitment_short: Option<String>,
    #[serde(default, alias = "tx_hash")] pub tx_hash: Option<String>,
});
camel_struct!(pub struct NotesAndUtxosResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>, pub as_of_block: Option<u64>, pub notes: Vec<ShieldedNoteDto>,
});

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum EngineTaggedLockReason {
    Spendable,
    #[serde(rename_all = "camelCase")]
    PoiStandby { #[serde(default, alias = "remaining_seconds")] remaining_seconds: i32, #[serde(default, alias = "standby_ends_at_unix")] standby_ends_at_unix: i64 },
    #[serde(rename_all = "camelCase")]
    InFlightBroadcast { #[serde(default, alias = "tx_ref")] tx_ref: String },
    #[serde(rename_all = "camelCase")]
    UnconfirmedBlock { #[serde(default)] confirmations: i32, #[serde(default)] required: i32 },
    Spent,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum EngineLockReasonField { LegacyText(String), Tagged(EngineTaggedLockReason) }

camel_struct!(@de struct EngineNoteRecord {
    id: String,
    #[serde(default)] token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")] symbol: Option<String>,
    #[serde(default)] decimals: Option<u8>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")] amount_units: Option<String>,
    #[serde(default, alias = "amountDecimal", alias = "amount_decimal")] amount_decimal: Option<String>,
    #[serde(default, alias = "lockState", alias = "lock_state")] lock_state: Option<NoteLockState>,
    #[serde(default, alias = "lockReason", alias = "lock_reason")] lock_reason: Option<EngineLockReasonField>,
    #[serde(default, alias = "unlocksAt", alias = "unlocks_at")] unlocks_at: Option<String>,
    #[serde(default, alias = "blockNumber", alias = "block_number")] block_number: Option<u64>,
    #[serde(default, alias = "commitmentShort", alias = "commitment_short", alias = "commitmentPrefix", alias = "commitment_prefix")] commitment_short: Option<String>,
    #[serde(default, alias = "txHash", alias = "tx_hash")] tx_hash: Option<String>,
});
impl EngineNoteRecord {
    fn into_dto(self) -> Option<ShieldedNoteDto> {
        let (symbol, decimals) = resolve_sym_dec(self.symbol, self.decimals);
        let amount_units = self.amount_units.unwrap_or_else(|| decimal_to_units(self.amount_decimal.as_deref().unwrap_or("0"), decimals));
        let (mut unlocks_at, mut tx_hash) = (self.unlocks_at, self.tx_hash);
        let (lock_state, lock_reason) = match self.lock_reason {
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::Spent)) => return None,
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::Spendable)) => (NoteLockState::Spendable, "Cleared Private Proof of Innocence standby and ready to spend.".into()),
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::PoiStandby { remaining_seconds, standby_ends_at_unix })) => {
                if unlocks_at.is_none() { unlocks_at = unix_to_rfc3339(standby_ends_at_unix); }
                let mins = (remaining_seconds.max(0) + 59) / 60;
                (NoteLockState::PoiStandby, format!("Waiting for Private Proof of Innocence standby window ({mins} min remaining)."))
            }
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::InFlightBroadcast { tx_ref })) => {
                if tx_hash.is_none() && !tx_ref.trim().is_empty() { tx_hash = Some(tx_ref); }
                (NoteLockState::InFlightBroadcast, "Broadcast in flight; awaiting inclusion on-chain.".into())
            }
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::UnconfirmedBlock { confirmations, required })) => {
                (NoteLockState::UnconfirmedBlock, format!("Awaiting block confirmations ({confirmations}/{required})."))
            }
            Some(EngineLockReasonField::LegacyText(text)) => (self.lock_state.unwrap_or(NoteLockState::Spendable), text),
            None => (self.lock_state.unwrap_or(NoteLockState::Spendable), "Spendable".into()),
        };
        Some(ShieldedNoteDto {
            id: self.id, token: self.token.unwrap_or_else(|| symbol.clone()), symbol, decimals, amount_units,
            lock_state, lock_reason, unlocks_at, block_number: self.block_number, commitment_short: self.commitment_short, tx_hash,
        })
    }
}
camel_struct!(@de struct EngineNotesPayload { #[serde(default, alias = "as_of_block")] as_of_block: Option<u64>, #[serde(default)] notes: Vec<EngineNoteRecord> });

camel_struct!(pub struct ShieldedActivityEntryDto {
    pub id: String, pub timestamp: String, pub kind: String,
    #[serde(default)] pub token: Option<String>, pub symbol: String, pub decimals: u8,
    #[serde(alias = "amount_units")] pub amount_units: String,
    #[serde(default, alias = "fee_units")] pub fee_units: Option<String>,
    #[serde(default)] pub counterparty: Option<String>,
    #[serde(default, alias = "tx_hash")] pub tx_hash: Option<String>,
    #[serde(default, alias = "block_number")] pub block_number: Option<u64>,
    pub status: String, #[serde(default)] pub memo: Option<String>,
});
camel_struct!(pub struct ActivityHistoryResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>, pub entries: Vec<ShieldedActivityEntryDto>,
});

camel_struct!(@de struct EngineActivityEntry {
    id: String,
    #[serde(default)] timestamp: Option<String>,
    #[serde(default, alias = "timestampUnix", alias = "timestamp_unix")] timestamp_unix: Option<i64>,
    kind: String, #[serde(default)] token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")] symbol: Option<String>,
    #[serde(default)] decimals: Option<u8>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")] amount_units: Option<String>,
    #[serde(default, alias = "amountDecimal", alias = "amount_decimal")] amount_decimal: Option<String>,
    #[serde(default, alias = "feeUnits", alias = "fee_units")] fee_units: Option<String>,
    #[serde(default, alias = "feeDecimal", alias = "fee_decimal")] fee_decimal: Option<String>,
    #[serde(default, alias = "counterpartyLabel", alias = "counterparty_label")] counterparty: Option<String>,
    #[serde(default, alias = "txHash", alias = "tx_hash")] tx_hash: Option<String>,
    #[serde(default, alias = "blockNumber", alias = "block_number")] block_number: Option<u64>,
    status: String, #[serde(default)] memo: Option<String>,
    #[serde(default, alias = "broadcastMode", alias = "broadcast_mode")] broadcast_mode: Option<String>,
});
impl EngineActivityEntry {
    fn into_dto(self) -> ShieldedActivityEntryDto {
        let (symbol, decimals) = resolve_sym_dec(self.symbol, self.decimals);
        let amount_units = self.amount_units.unwrap_or_else(|| decimal_to_units(self.amount_decimal.as_deref().unwrap_or("0"), decimals));
        let fee_units = self.fee_units.or_else(|| self.fee_decimal.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|d| decimal_to_units(d, decimals)));
        let non_empty = |o: Option<String>| o.filter(|s| !s.trim().is_empty());
        let timestamp = non_empty(self.timestamp).or_else(|| self.timestamp_unix.and_then(unix_to_rfc3339)).unwrap_or_default();
        let memo = self.memo.or_else(|| non_empty(self.broadcast_mode).map(|m| format!("Broadcast: {m}")));
        ShieldedActivityEntryDto {
            id: self.id, timestamp, kind: self.kind, token: self.token, symbol, decimals, amount_units, fee_units,
            counterparty: non_empty(self.counterparty), tx_hash: non_empty(self.tx_hash), block_number: self.block_number, status: self.status, memo,
        }
    }
}
camel_struct!(@de struct EngineActivityPayload { #[serde(default)] entries: Vec<EngineActivityEntry> });

// ---------------------------------------------------------------------------
// Engine Transport Seam (Sandboxed Child Process + Testable Mock)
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

fn reserve_loopback_artifact_port() -> Result<u16, AppError> {
    let l = std::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .map_err(|_| AppError::Runtime("Cloak couldn’t reserve a loopback artifact port for the wallet.".into()))?;
    l.local_addr().map(|a| a.port()).map_err(|_| AppError::Runtime("Could not read loopback artifact port.".into()))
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
    pub fn spawn(verified: &VerifiedSidecar, tunnel: Option<ShieldedWalletTunnel>, test_chain_port: Option<u16>) -> Result<Self, AppError> {
        let artifact_port = reserve_loopback_artifact_port()?;
        let mut cmd = Command::new(&verified.path);
        cmd.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        cloak_core::configure_child_death_signal(&mut cmd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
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
        let mut line_buf = Zeroizing::new(Vec::<u8>::new());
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
        if matches!(self.child.try_wait(), Ok(None)) { let _ = self.child.kill(); let _ = self.child.wait(); }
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

// ---------------------------------------------------------------------------
// High-Level Engine Client (Generic JSON-RPC + Graceful Fallbacks)
// ---------------------------------------------------------------------------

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

    fn call_simple<T: DeserializeOwned>(&mut self, op: &str, on_progress: Option<&ProgressSink>) -> Result<T, AppError> {
        let ok = self.transport.request(Zeroizing::new(format!(r#"{{"op":"{op}"}}"#).into_bytes()), on_progress)?;
        Self::decode_reply(ok, BAD_WALLET_REPLY)
    }

    fn call_engine_method<Req: Serialize, Resp: DeserializeOwned>(
        &mut self, ops: &[&str], request: &Req, inner_key: Option<&str>, err_msg: &str,
    ) -> Result<Option<Resp>, AppError> {
        let params = serde_json::to_value(request).map_err(|e| AppError::Runtime(e.to_string()))?;
        for &op in ops {
            let mut body = match params.clone() { Value::Object(map) => map, _ => serde_json::Map::new() };
            body.insert("op".into(), Value::String(op.into()));
            let raw = Zeroizing::new(serde_json::to_vec(&Value::Object(body)).map_err(|e| AppError::Runtime(e.to_string()))?);
            match self.transport.request(raw, None) {
                Ok(val) => {
                    let target = inner_key.and_then(|k| val.get(k).cloned()).unwrap_or(val);
                    return Ok(Some(Self::decode_reply(target, err_msg)?));
                }
                Err(EngineCallError::Failure(f)) if f.code == "invalid-request" || f.code == "unknown-op" => continue,
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }

    fn call_empty_op<Resp: DeserializeOwned>(&mut self, ops: &[&str], inner_key: Option<&str>, err_msg: &str) -> Result<Option<Resp>, AppError> {
        self.call_engine_method(ops, &json!({}), inner_key, err_msg)
    }

    pub fn phrase(&mut self) -> Result<Zeroizing<String>, AppError> {
        let ok = self.transport.request(Zeroizing::new(br#"{"op":"phrase"}"#.to_vec()), None)?;
        let phrase = ok.get("phrase").and_then(Value::as_str).ok_or_else(|| AppError::Runtime(BAD_WALLET_REPLY.into()))?;
        Ok(Zeroizing::new(phrase.into()))
    }

    pub fn open(&mut self, secret_json_bytes: &[u8], network_json: &Value, state_directory: &Path) -> Result<ShieldedOpenedDto, AppError> {
        let network_str = serde_json::to_string(network_json).map_err(|_| AppError::Runtime("Could not serialize network config.".into()))?;
        let dir_str = serde_json::to_string(&state_directory.to_string_lossy().as_ref()).map_err(|_| AppError::Runtime("Could not serialize state directory.".into()))?;
        let mut req = Zeroizing::new(Vec::with_capacity(64 + secret_json_bytes.len() + network_str.len() + dir_str.len()));
        req.extend_from_slice(br#"{"op":"open","secret":"#);
        req.extend_from_slice(secret_json_bytes);
        req.extend_from_slice(br#","network":"#);
        req.extend_from_slice(network_str.as_bytes());
        req.extend_from_slice(br#","stateDirectory":"#);
        req.extend_from_slice(dir_str.as_bytes());
        req.push(b'}');
        let ok = self.transport.request(req, None)?;
        Self::decode_reply(ok, BAD_WALLET_REPLY)
    }

    pub fn sync(&mut self, on_progress: Option<&ProgressSink>) -> Result<ShieldedSnapshotDto, AppError> { self.call_simple("sync", on_progress) }
    pub fn faucet(&mut self) -> Result<ShieldedSnapshotDto, AppError> { self.call_simple("faucet", None) }

    pub fn quote(&mut self, action: &ShieldedAction) -> Result<(ShieldedQuoteDto, Value), AppError> {
        let req = serde_json::to_vec(&json!({ "op": "quote", "action": action })).map_err(|_| AppError::InvalidInput("Could not encode quote request.".into()))?;
        let raw_quote = self.transport.request(Zeroizing::new(req), None)?;
        let typed: ShieldedQuoteDto = Self::decode_reply(raw_quote.clone(), BAD_WALLET_REPLY)?;
        if !typed.action.matches(action) { return Err(AppError::Runtime("The quote didn’t match your request. Review again.".into())); }
        Ok((typed, raw_quote))
    }

    pub fn send(&mut self, raw_quote: &Value, on_progress: Option<&ProgressSink>) -> Result<ShieldedSentDto, AppError> {
        let req = serde_json::to_vec(&json!({ "op": "send", "quote": raw_quote })).map_err(|_| AppError::InvalidInput("Could not encode send request.".into()))?;
        Self::decode_reply(self.transport.request(Zeroizing::new(req), on_progress)?, BAD_WALLET_REPLY)
    }

    pub fn pool_stats(&mut self, network: ShieldedWalletNetwork) -> Result<PoolStatsResponseDto, AppError> {
        let Some(p): Option<EnginePoolStatsPayload> = self.call_empty_op(&["poolStats", "pool_stats"], None, "The wallet returned unreadable pool stats.")? else {
            return Ok(PoolStatsResponseDto::unavailable(network, "This cloak-wallet build does not expose pool_stats yet. Pool anonymity buckets will appear automatically once the Phase 2 engine RPC lands.".into()));
        };
        let buckets: Vec<PoolBucketDto> = p.buckets.into_iter().map(EnginePoolBucket::into_dto).collect();
        let updated_at = p.updated_at.filter(|s| !s.trim().is_empty()).or_else(|| p.as_of_unix.and_then(unix_to_rfc3339));
        let is_stale = p.is_stale.unwrap_or_else(|| matches!((p.as_of_unix, p.stale_after_seconds), (Some(a), Some(s)) if s > 0 && chrono::Utc::now().timestamp().saturating_sub(a) > i64::from(s)));
        let total_shielded_events = p.total_shielded_events.unwrap_or_else(|| buckets.iter().map(|b| b.deposit_count.saturating_add(b.withdraw_count)).sum());
        let disclaimer = p.disclaimer.filter(|d| !d.trim().is_empty()).unwrap_or_else(|| POOL_DISCLAIMER.into());
        Ok(PoolStatsResponseDto {
            status: if buckets.is_empty() { Phase2DataStatus::Empty } else { Phase2DataStatus::Available },
            reason: None, network: network.as_str().into(), as_of_block: p.as_of_block, updated_at,
            is_stale, stale_reason: p.stale_reason, buckets, total_shielded_events, disclaimer,
        })
    }

    pub fn notes_and_utxos(&mut self) -> Result<NotesAndUtxosResponseDto, AppError> {
        let Some(p): Option<EngineNotesPayload> = self.call_empty_op(&["notesAndUtxos", "notes_and_utxos"], None, "The wallet returned unreadable notes data.")? else {
            return Ok(NotesAndUtxosResponseDto { status: Phase2DataStatus::Unavailable, reason: Some("This cloak-wallet build does not expose notes_and_utxos yet. Per-note POI lock windows will appear once the Phase 2 engine RPC lands.".into()), as_of_block: None, notes: Vec::new() });
        };
        let notes: Vec<ShieldedNoteDto> = p.notes.into_iter().filter_map(EngineNoteRecord::into_dto).collect();
        Ok(NotesAndUtxosResponseDto { status: if notes.is_empty() { Phase2DataStatus::Empty } else { Phase2DataStatus::Available }, reason: None, as_of_block: p.as_of_block, notes })
    }

    pub fn activity_history(&mut self) -> Result<ActivityHistoryResponseDto, AppError> {
        let Some(p): Option<EngineActivityPayload> = self.call_empty_op(&["activityHistory", "activity_history"], None, "The wallet returned unreadable activity history.")? else {
            return Ok(ActivityHistoryResponseDto { status: Phase2DataStatus::Unavailable, reason: Some("This cloak-wallet build does not expose activity_history yet. Shielded timeline entries will appear once the Phase 2 engine RPC lands.".into()), entries: Vec::new() });
        };
        let entries: Vec<ShieldedActivityEntryDto> = p.entries.into_iter().map(EngineActivityEntry::into_dto).collect();
        Ok(ActivityHistoryResponseDto { status: if entries.is_empty() { Phase2DataStatus::Empty } else { Phase2DataStatus::Available }, reason: None, entries })
    }

    pub fn supported_chains(&mut self) -> Result<SupportedChainsResponseDto, AppError> {
        let Some(chains): Option<Vec<SupportedChainInfoDto>> = self.call_empty_op(&["supportedChains", "supported_chains"], Some("chains"), "The wallet returned an unreadable supported_chains payload.")? else {
            return Ok(SupportedChainsResponseDto { status: Phase2DataStatus::Unavailable, reason: Some("This cloak-wallet build does not expose supported_chains yet. Showing Cloak's canonical multi-chain capability table.".into()), chains: fallback_supported_chains(), is_fallback_catalog: true });
        };
        Ok(SupportedChainsResponseDto { status: if chains.is_empty() { Phase2DataStatus::Empty } else { Phase2DataStatus::Available }, reason: None, chains, is_fallback_catalog: false })
    }

    pub fn private_swap_quote(&mut self, request: &PrivateSwapQuoteRequestDto) -> Result<Option<PrivateSwapQuoteDto>, AppError> {
        self.call_engine_method(&["privateSwapQuote", "private_swap_quote"], request, Some("quote"), "The wallet returned an unreadable private swap quote.")
    }
    pub fn private_swap_execute(&mut self, request: &PrivateSwapExecuteRequestDto) -> Result<PrivateSwapExecuteResponseDto, AppError> {
        self.call_engine_method(&["privateSwapExecute", "private_swap_execute"], request, None, "The wallet returned an unreadable swap execution result.")?
            .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose private_swap_execute yet.".into()))
    }
    pub fn private_ai_fund_quote(&mut self, request: &PrivateAiFundQuoteRequestDto) -> Result<Option<PrivateAiFundQuoteDto>, AppError> {
        self.call_engine_method(&["privateAiFundQuote", "private_ai_fund_quote", "fundPrivateAiQuote", "fund_private_ai_quote"], request, Some("quote"), "The wallet returned an unreadable Private AI funding quote.")
    }
    pub fn private_ai_fund_execute(&mut self, request: &PrivateAiFundExecuteRequestDto) -> Result<PrivateAiFundExecuteResponseDto, AppError> {
        self.call_engine_method(&["privateAiFundExecute", "private_ai_fund_execute", "fundPrivateAiExecute", "fund_private_ai_execute"], request, None, "The wallet returned an unreadable Private AI funding receipt.")?
            .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose private_ai_fund_execute yet.".into()))
    }

    pub fn hardware_devices(&mut self, account_index: u32) -> Result<Option<HardwareDevicesResponseDto>, AppError> {
        fn default_hw_true() -> bool { true }
        camel_struct!(@de struct EngineHardwareDevicesPayload {
            #[serde(default = "default_hw_true", alias = "usb_only")] usb_only: bool,
            #[serde(default = "default_hw_true", alias = "bluetooth_blocked")] bluetooth_blocked: bool,
            #[serde(default, alias = "custody_model")] custody_model: Option<String>,
            #[serde(default, alias = "challenge_message")] challenge_message: Option<String>,
            #[serde(default, alias = "derivation_path")] derivation_path: Option<String>,
            #[serde(default, alias = "minimum_versions")] minimum_versions: Option<HardwareMinimumVersionsDto>,
            #[serde(default)] devices: Vec<HardwareDeviceDto>,
            #[serde(default, alias = "disclosure_summary")] disclosure_summary: Option<String>,
        });
        let Some(p): Option<EngineHardwareDevicesPayload> = self.call_engine_method(&["hardwareDevices", "hardware_devices"], &json!({ "accountIndex": account_index }), None, "The wallet returned an unreadable hardwareDevices payload.")? else { return Ok(None); };
        Ok(Some(HardwareDevicesResponseDto {
            status: if p.devices.is_empty() { "empty" } else { "available" }.into(), reason: None, engine_supported: true,
            usb_only: p.usb_only, bluetooth_blocked: p.bluetooth_blocked,
            custody_model: p.custody_model.unwrap_or_else(|| HW_CUSTODY_MODEL.into()),
            challenge_message: p.challenge_message.unwrap_or_else(|| hardware_challenge_message(account_index)),
            derivation_path: p.derivation_path.unwrap_or_else(|| hardware_derivation_path(account_index)),
            minimum_versions: p.minimum_versions.unwrap_or_default(), devices: p.devices,
            disclosure_summary: p.disclosure_summary.unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.into()), active_custody: None,
        }))
    }

    pub fn hardware_derive_wallet(&mut self, request: &HardwareDeriveRequestDto) -> Result<Option<EngineHardwareDeriveReply>, AppError> {
        self.call_engine_method(&["hardwareDeriveWallet", "hardware_derive_wallet", "hardwareDeriveSeed", "hardware_derive_seed"], request, None, "The wallet returned an unreadable hardwareDeriveWallet reply.")
    }

    pub fn ephemeral_vaults(&mut self) -> Result<EphemeralVaultsResponseDto, AppError> {
        let Some(vaults): Option<Vec<EphemeralVaultStatusDto>> = self.call_empty_op(&["ephemeralVaults", "ephemeral_vaults"], Some("vaults"), "The wallet returned an unreadable ephemeralVaults payload.")? else {
            return Ok(EphemeralVaultsResponseDto { status: "unavailable".into(), reason: Some("This cloak-wallet build does not expose ephemeralVaults yet. Ephemeral funding vault inspection and 0zk-only sweeping will appear once the Phase 4B engine binary is staged.".into()), vaults: Vec::new() });
        };
        Ok(EphemeralVaultsResponseDto { status: if vaults.is_empty() { "empty" } else { "available" }.into(), reason: None, vaults })
    }

    pub fn sweep_ephemeral(&mut self, address_index: u32) -> Result<Option<SweepEphemeralResponseDto>, AppError> {
        self.call_engine_method(&["sweepEphemeral", "sweep_ephemeral"], &json!({ "addressIndex": address_index }), None, "The wallet returned an unreadable sweepEphemeral receipt.")
    }

    pub fn privacy_audit(&mut self) -> Result<PrivacyAuditResponseDto, AppError> {
        match self.call_empty_op::<PrivacyAuditReportDto>(&["privacyAudit", "privacy_audit"], Some("report"), "The wallet returned an unreadable privacyAudit report.")? {
            None => Ok(PrivacyAuditResponseDto { status: "unavailable".into(), reason: Some("This cloak-wallet build does not expose privacyAudit yet. Live cryptographic self-audit diagnostics will appear once the Phase 4B engine binary is staged.".into()), report: None }),
            Some(report) => Ok(PrivacyAuditResponseDto { status: "available".into(), reason: None, report: Some(report) }),
        }
    }

    pub fn lean_pcs_prove_whir(&mut self, request: &LeanPcsWhirRequestDto) -> Result<LeanPcsWhirResponseDto, AppError> {
        let params = json!({
            "numVariables": request.num_variables,
            "syntheticSeedTag": request.synthetic_seed_tag.unwrap_or(42),
            "witnessClassification": request.witness_classification.as_deref().unwrap_or("synthetic_test_fixture"),
        });
        match self.call_engine_method::<_, LeanPcsWhirTelemetryDto>(&["leanPcsProveWhirClaim", "lean_pcs_prove_whir_claim"], &params, None, "The wallet returned an unreadable leanPcsProveWhirClaim payload.")? {
            None => Ok(LeanPcsWhirResponseDto { status: "unavailable".into(), reason: Some("This cloak-wallet build was compiled without --features lean-pcs-experimental.".into()), result: None }),
            Some(telemetry) => Ok(LeanPcsWhirResponseDto { status: "available".into(), reason: None, result: Some(telemetry) }),
        }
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

fn redact_opt(field: &Option<String>, include_unredacted: bool) -> Option<String> {
    if include_unredacted { field.clone() } else { field.as_ref().map(|_| "[REDACTED]".into()) }
}

pub fn format_activity_csv(entries: &[ShieldedActivityEntryDto], include_unredacted: bool) -> String {
    let mut lines = Vec::with_capacity(entries.len() + 1);
    lines.push("timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo".into());
    for e in entries {
        let (cp, tx, memo) = (redact_opt(&e.counterparty, include_unredacted), redact_opt(&e.tx_hash, include_unredacted), redact_opt(&e.memo, include_unredacted));
        lines.push([
            csv_safe_cell(&e.timestamp), csv_safe_cell(&e.kind), csv_safe_cell(&e.symbol),
            csv_safe_cell(&e.amount_units), csv_safe_cell(&e.decimals.to_string()),
            csv_safe_cell(e.fee_units.as_deref().unwrap_or("")), csv_safe_cell(&e.status),
            csv_safe_cell(&e.block_number.map(|b| b.to_string()).unwrap_or_default()),
            csv_safe_cell(cp.as_deref().unwrap_or("")), csv_safe_cell(tx.as_deref().unwrap_or("")),
            csv_safe_cell(memo.as_deref().unwrap_or("")),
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
    serde_json::to_string_pretty(&json!({
        "schema": "regents-cloak.shielded-wallet-receipt.v1",
        "redacted": !include_unredacted,
        "exportedAt": chrono::Utc::now().to_rfc3339(),
        "entries": sanitized,
    })).map_err(|e| AppError::Storage(e.to_string()))
}

// ---------------------------------------------------------------------------
// Managed Application State (`ShieldedWalletManager`)
// ---------------------------------------------------------------------------

struct LiveSession {
    client: ShieldedEngineClient, network: ShieldedWalletNetwork, transport_mode: TransportModeDto,
    opened: ShieldedOpenedDto, snapshot: Option<ShieldedSnapshotDto>,
    state_file_v2: PathBuf, state_file: PathBuf, pending_quote: Option<(String, Value)>,
}

fn force_kill_pid(pid: u32) {
    if pid == 0 { return; }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() { let _ = TerminateProcess(handle, 1); let _ = CloseHandle(handle); }
        }
    }
    #[cfg(unix)]
    {
        unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
        if let Ok(p) = i32::try_from(pid) && p > 0 { unsafe { let _ = kill(p, 9); } }
    }
}

pub struct ShieldedWalletManager {
    data_dir: PathBuf, vault: ShieldedWalletVault, network: Mutex<ShieldedWalletNetwork>,
    dev_toggle_override: Mutex<Option<bool>>, session: tokio::sync::Mutex<Option<LiveSession>>,
    active_child_pid: Arc<AtomicU32>, active_tunnel_shutdown: Mutex<Option<watch::Sender<bool>>>,
    clipboard: Mutex<Option<Arc<ShieldedClipboardGuard>>>, phase3_ledger: Phase3ExecutionLedger,
}

impl ShieldedWalletManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        let sw_dir = dir.join("Shielded Wallet");
        let saved_network = fs::read_to_string(sw_dir.join("network.txt")).ok().and_then(|s| ShieldedWalletNetwork::from_str_opt(&s)).unwrap_or(ShieldedWalletNetwork::Ethereum);
        let saved_dev_toggle = fs::read_to_string(sw_dir.join("dev-enabled.txt")).ok().map(|s| env_truthy(&s));
        Self {
            vault: ShieldedWalletVault::new(dir.clone()), phase3_ledger: Phase3ExecutionLedger::open(&dir), data_dir: dir,
            network: Mutex::new(saved_network), dev_toggle_override: Mutex::new(saved_dev_toggle),
            session: tokio::sync::Mutex::new(None), active_child_pid: Arc::new(AtomicU32::new(0)),
            active_tunnel_shutdown: Mutex::new(None), clipboard: Mutex::new(None),
        }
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
        let guard = Arc::new(ShieldedClipboardGuard::new(Arc::new(SystemClipboardBacking::new(app)), CLIPBOARD_CLEAR_DELAY));
        if let Ok(mut s) = self.clipboard.lock() { *s = Some(guard); }
    }
    fn clipboard_guard(&self) -> Result<Arc<ShieldedClipboardGuard>, AppError> {
        self.clipboard.lock().ok().and_then(|g| g.clone()).ok_or_else(|| AppError::Runtime("Clipboard guard is not initialized.".into()))
    }
    pub fn clear_clipboard_if_owned(&self) -> bool {
        self.clipboard.lock().ok().and_then(|g| g.clone()).is_some_and(|c| c.clear_now_if_owned())
    }
    pub fn dev_toggle_available(&self) -> bool { compile_or_env_dev_flag().is_some() || cfg!(debug_assertions) }

    pub fn is_dev_enabled(&self) -> (bool, String) {
        let ov = self.dev_toggle_override.lock().ok().and_then(|g| *g);
        if let Some(src) = compile_or_env_dev_flag() { (ov.unwrap_or(true), src.into()) }
        else if cfg!(debug_assertions) { (ov.unwrap_or(false), "debug-build".into()) }
        else { (false, "disabled".into()) }
    }
    pub fn ensure_dev_enabled(&self) -> Result<(), AppError> {
        if !self.is_dev_enabled().0 {
            return Err(AppError::SecurityProfileBlocked("Shielded Wallet is dev-gated behind CLOAK_SHIELDED_WALLET_DEV until Phase 1 audit closes.".into()));
        }
        Ok(())
    }
    pub fn set_dev_enabled(&self, enabled: bool) -> Result<(), AppError> {
        if !self.dev_toggle_available() {
            return Err(AppError::SecurityProfileBlocked("Shielded Wallet cannot be enabled in release builds without CLOAK_SHIELDED_WALLET_DEV.".into()));
        }
        if let Ok(mut g) = self.dev_toggle_override.lock() { *g = Some(enabled); }
        let _ = write_owner_only_atomically(&self.data_dir.join("Shielded Wallet").join("dev-enabled.txt"), if enabled { b"1" } else { b"0" });
        Ok(())
    }
    pub fn current_network(&self) -> ShieldedWalletNetwork { self.network.lock().map(|g| *g).unwrap_or(ShieldedWalletNetwork::Ethereum) }
    pub fn set_network(&self, next: ShieldedWalletNetwork) {
        if let Ok(mut g) = self.network.lock() { *g = next; }
        let _ = write_owner_only_atomically(&self.data_dir.join("Shielded Wallet").join("network.txt"), next.as_str().as_bytes());
    }

    fn verify_and_locate_sidecar(&self) -> Result<VerifiedSidecar, AppError> {
        let path = locate_wallet_sidecar().ok_or_else(|| AppError::Runtime("cloak-wallet.exe is not staged yet. Run windows/scripts/stage-wallet-dev.ps1.".into()))?;
        let expected = expected_sha256_for_sidecar(&path, compile_or_env_dev_flag().is_some());
        verify_sidecar_sha256(&path, expected.as_deref())
    }
    fn sidecar_probe(&self) -> (bool, bool, Option<String>) {
        let Some(path) = locate_wallet_sidecar() else {
            return (false, false, Some("cloak-wallet.exe is not staged yet. Run windows/scripts/stage-wallet-dev.ps1.".into()));
        };
        let expected = expected_sha256_for_sidecar(&path, compile_or_env_dev_flag().is_some());
        match verify_sidecar_sha256(&path, expected.as_deref()) { Ok(_) => (true, true, None), Err(e) => (true, false, Some(e.to_string())) }
    }
    fn compute_transport_status(&self, runtime: &CloakRuntime) -> (TransportModeDto, Option<SocketAddr>) {
        let cfg = runtime.door_state.config();
        let tor_socks = runtime.tor_manager.socks_addr();
        match resolve_network_policy(cfg.security_profile(), cfg.firewall_snapshot.token_tor, tor_socks) {
            Ok(p) => (p.transport_mode(), tor_socks),
            Err(_) => (TransportModeDto::TorRequiredUnavailable, None),
        }
    }
    pub fn dev_status(&self, runtime: &CloakRuntime) -> ShieldedWalletDevStatusDto {
        let (enabled, gate_source) = self.is_dev_enabled();
        let (sidecar_present, sidecar_verified, sidecar_message) = self.sidecar_probe();
        let (transport_mode, tor_socks) = self.compute_transport_status(runtime);
        ShieldedWalletDevStatusDto {
            enabled, dev_toggle_available: self.dev_toggle_available(), gate_source,
            sidecar_present, sidecar_verified, sidecar_message, transport_mode, tor_socks_addr: tor_socks.map(|a| a.to_string()),
        }
    }
    pub async fn status(&self, runtime: &CloakRuntime) -> Result<ShieldedWalletStatusDto, AppError> {
        let (dev_enabled, _) = self.is_dev_enabled();
        let (transport_mode, tor_socks) = self.compute_transport_status(runtime);
        let (sidecar_present, sidecar_verified, sidecar_message) = self.sidecar_probe();
        let guard = self.session.lock().await;
        let (is_open, opened, snapshot, saved_at) = match guard.as_ref() {
            Some(live) => {
                let saved_at = fs::metadata(&live.state_file_v2).or_else(|_| fs::metadata(&live.state_file)).ok()
                    .and_then(|m| m.modified().ok()).map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
                (true, Some(live.opened.clone()), live.snapshot.clone(), saved_at)
            }
            None => (false, None, None, None),
        };
        Ok(ShieldedWalletStatusDto {
            dev_enabled, has_wallet: self.vault.exists().unwrap_or(false), network: self.current_network(),
            transport_mode, tor_socks_addr: tor_socks.map(|a| a.to_string()), is_open, opened, snapshot, saved_at,
            sidecar_present, sidecar_verified, sidecar_message,
        })
    }
    pub async fn stop_session(&self) {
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
            Some(net_cfg) => match resolve_network_policy(cfg.security_profile(), cfg.firewall_snapshot.token_tor, runtime.tor_manager.socks_addr())? {
                WalletNetworkPolicy::Offline => {
                    if require_online {
                        return Err(AppError::SecurityProfileBlocked("Choose zkAPI only (with Tor) or Cloud allowed in Settings to sync. Saved results stay available offline.".into()));
                    }
                    (None, None, TransportModeDto::Offline)
                }
                WalletNetworkPolicy::TorSocks5(addr) => (Some(ShieldedWalletTunnel::start(net_cfg.allowed_hosts.clone(), TunnelUpstream::TorSocks5(addr)).await?), net_cfg.test_chain_port, TransportModeDto::Tor),
                WalletNetworkPolicy::DirectDegraded => (Some(ShieldedWalletTunnel::start(net_cfg.allowed_hosts.clone(), TunnelUpstream::Direct).await?), net_cfg.test_chain_port, TransportModeDto::DirectDegraded),
            },
        };
        Ok((ShieldedEngineClient::new(Box::new(ChildWalletTransport::spawn(&verified, tunnel, test_port)?)), mode))
    }

    async fn ensure_open_session(&self, runtime: &CloakRuntime, require_online: bool) -> Result<(), AppError> {
        let network = self.current_network();
        let (desired_mode, _) = self.compute_transport_status(runtime);
        let mut guard = self.session.lock().await;
        if let Some(live) = guard.as_mut() {
            if live.client.is_alive() && live.network == network && live.transport_mode == desired_mode {
                if require_online && live.transport_mode == TransportModeDto::Offline {
                    return Err(AppError::SecurityProfileBlocked("Allowed connections is set to Local PC only. Saved balances remain available offline.".into()));
                }
                return Ok(());
            }
            live.client.stop();
            self.terminate_active_handles();
            *guard = None;
        }
        let secret_bytes = self.vault.read_secret_bytes().map_err(vault_err_to_app)?.ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".into()))?;
        let folder = self.vault.prepare_folder().map_err(vault_err_to_app)?;
        let net_cfg = network.build_config(&folder.join("test-chain.json"))?;
        let (mut client, mode) = self.spawn_engine_for_network(runtime, Some(&net_cfg), require_online).await?;
        self.record_active_handles(&client);
        let (mut client, opened_res, folder, state_suffix) = tokio::task::spawn_blocking(move || {
            let opened = client.open(&secret_bytes, &net_cfg.network_json, &folder);
            (client, opened, folder, net_cfg.state_suffix)
        }).await.map_err(|e| AppError::Runtime(format!("Wallet open worker failed: {e}")))?;
        let opened = match opened_res {
            Ok(o) => o,
            Err(err) => { client.stop(); self.terminate_active_handles(); return Err(err); }
        };
        let (state_file_v2, state_file) = (folder.join(format!("{}{}.state2", opened.wallet_id, state_suffix)), folder.join(format!("{}{}.state", opened.wallet_id, state_suffix)));
        let snapshot = opened.snapshot.clone();
        *guard = Some(LiveSession { client, network, transport_mode: mode, opened, snapshot, state_file_v2, state_file, pending_quote: None });
        Ok(())
    }

    async fn with_live_session<T: Send + 'static, F: FnOnce(&mut LiveSession) -> Result<T, AppError> + Send + 'static>(&self, label: &str, f: F) -> Result<T, AppError> {
        let mut guard = self.session.lock().await;
        let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
        let (mut live, res) = tokio::task::spawn_blocking(move || { let out = f(&mut live); (live, out) }).await
            .map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))?;
        if live.client.is_alive() { *guard = Some(live); }
        res
    }

    async fn run_offline_engine<T: Send + 'static, F: FnOnce(&mut ShieldedEngineClient) -> Result<T, AppError> + Send + 'static>(
        &self, runtime: &CloakRuntime, label: &str, f: F,
    ) -> Result<T, AppError> {
        let (mut client, _) = self.spawn_engine_for_network(runtime, None, false).await?;
        tokio::task::spawn_blocking(move || { let r = f(&mut client); client.stop(); r }).await
            .map_err(|e| AppError::Runtime(format!("{label} worker failed: {e}")))?
    }
}

async fn require_owner(app: &AppHandle, prompt: &str, cancel_msg: &str) -> Result<(), AppError> {
    if !crate::funds::confirm_owner_for(app, prompt).await? { return Err(AppError::Vault(cancel_msg.into())); }
    Ok(())
}

fn vault_err_to_app(err: WalletVaultError) -> AppError {
    match err {
        WalletVaultError::AlreadySaved | WalletVaultError::InvalidSecret | WalletVaultError::NotFound => AppError::InvalidInput(err.to_string()),
        _ => AppError::Storage(err.to_string()),
    }
}

fn hw_err_to_app(err: HardwareCustodyError) -> AppError {
    match err {
        HardwareCustodyError::TransportBlocked(_) | HardwareCustodyError::ModelBlocked(_)
        | HardwareCustodyError::VersionBlocked(_) | HardwareCustodyError::SweepDestinationRefused(_) => AppError::SecurityProfileBlocked(err.to_string()),
        HardwareCustodyError::DisclosureRequired(_) | HardwareCustodyError::InvalidInput(_) => AppError::InvalidInput(err.to_string()),
        HardwareCustodyError::Vault(_) => AppError::Storage(err.to_string()),
    }
}

fn collect_known_public_eoas(runtime: &CloakRuntime, shielded_public_addr: Option<&str>) -> HashSet<String> {
    let mut known = HashSet::new();
    if let Some(norm) = shielded_public_addr.and_then(|a| normalize_eip55_address(a, false)) { known.insert(norm); }
    if let Ok(g) = runtime.credentials.lock() {
        for w in g.list_wallets() { if let Some(norm) = normalize_eip55_address(&w.address, false) { known.insert(norm); } }
    }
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

// ---------------------------------------------------------------------------
// Strictly-Scoped Tauri v2 Commands
// ---------------------------------------------------------------------------

macro_rules! shielded_cmd {
    ($fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$rt:ident, $w:ident| $body:expr) => {
        #[tauri::command]
        pub async fn $fn_name($($arg: $ty,)* runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<$ret, AppError> {
            wallet.ensure_dev_enabled()?;
            let ($rt, $w) = (&*runtime, &*wallet);
            $body
        }
    };
    (@app $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$app:ident, $rt:ident, $w:ident| $body:expr) => {
        #[tauri::command]
        pub async fn $fn_name($($arg: $ty,)* $app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<$ret, AppError> {
            wallet.ensure_dev_enabled()?;
            let ($rt, $w) = (&*runtime, &*wallet);
            $body
        }
    };
    (@wallet $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$w:ident| $body:expr) => {
        #[tauri::command]
        pub async fn $fn_name($($arg: $ty,)* wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<$ret, AppError> {
            wallet.ensure_dev_enabled()?;
            let $w = &*wallet;
            $body
        }
    };
}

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

shielded_cmd!(shielded_wallet_status() -> ShieldedWalletStatusDto, |rt, w| w.status(rt).await);
shielded_cmd!(shielded_wallet_set_network(network: ShieldedWalletNetwork) -> ShieldedWalletStatusDto, |rt, w| { w.stop_session().await; w.set_network(network); w.status(rt).await });
shielded_cmd!(shielded_wallet_new_phrase() -> String, |rt, w| Ok((*w.run_offline_engine(rt, "Wallet phrase", |c| c.phrase()).await?).clone()));
shielded_cmd!(shielded_wallet_create(phrase: String) -> ShieldedWalletStatusDto, |rt, w| {
    let secret = ShieldedSecret::normalized_phrase(&phrase).map_err(vault_err_to_app)?;
    w.vault.add_unique(&secret).map_err(vault_err_to_app)?;
    w.stop_session().await;
    let _ = w.ensure_open_session(rt, false).await;
    w.status(rt).await
});
shielded_cmd!(shielded_wallet_import(kind: String, secret_value: String) -> ShieldedWalletStatusDto, |rt, w| {
    let secret = match kind.as_str() {
        "phrase" => ShieldedSecret::normalized_phrase(&secret_value).map_err(vault_err_to_app)?,
        "viewingKey" => ShieldedSecret::normalized_viewing_key(&secret_value).map_err(vault_err_to_app)?,
        _ => return Err(AppError::InvalidInput("Secret kind must be 'phrase' or 'viewingKey'.".into())),
    };
    let folder = w.vault.prepare_folder().map_err(vault_err_to_app)?;
    let net_cfg = w.current_network().build_config(&folder.join("test-chain.json"))?;
    let secret_bytes = secret.to_zeroizing_json().map_err(vault_err_to_app)?;
    let _ = w.run_offline_engine(rt, "Wallet import", move |c| c.open(&secret_bytes, &net_cfg.network_json, &folder)).await?;
    w.vault.add_unique(&secret).map_err(vault_err_to_app)?;
    w.stop_session().await;
    let _ = w.ensure_open_session(rt, false).await;
    w.status(rt).await
});
shielded_cmd!(shielded_wallet_open() -> ShieldedWalletStatusDto, |rt, w| { w.ensure_open_session(rt, false).await?; w.status(rt).await });
shielded_cmd!(shielded_wallet_close() -> ShieldedWalletStatusDto, |rt, w| { w.stop_session().await; w.status(rt).await });
shielded_cmd!(@app shielded_wallet_sync() -> ShieldedWalletStatusDto, |app, rt, w| {
    w.ensure_open_session(rt, true).await?;
    w.with_live_session("Wallet sync", move |live| {
        let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
        live.snapshot = Some(live.client.sync(Some(&sink))?);
        Ok(())
    }).await?;
    w.status(rt).await
});
shielded_cmd!(shielded_wallet_quote(action: ShieldedAction) -> ShieldedQuoteHandleDto, |rt, w| {
    w.ensure_open_session(rt, true).await?;
    w.with_live_session("Wallet quote", move |live| {
        let (quote, raw_quote) = live.client.quote(&action)?;
        let quote_id = uuid::Uuid::new_v4().to_string();
        live.pending_quote = Some((quote_id.clone(), raw_quote));
        Ok(ShieldedQuoteHandleDto { quote_id, quote })
    }).await
});
shielded_cmd!(@app shielded_wallet_send(quote_id: String) -> ShieldedSentDto, |app, rt, w| {
    require_owner(&app, "Confirm it's you to sign and broadcast this Shielded Wallet transaction.", "Owner verification was canceled, so the transaction was not sent.").await?;
    w.ensure_open_session(rt, true).await?;
    w.with_live_session("Wallet send", move |live| {
        let raw_quote = match live.pending_quote.take() {
            Some((id, raw)) if id == quote_id => raw,
            other => { live.pending_quote = other; return Err(AppError::InvalidInput("This quote expired or was already sent. Review again.".into())); }
        };
        let sink = move |evt: ShieldedProgressEventDto| { let _ = app.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt); };
        let sent = live.client.send(&raw_quote, Some(&sink))?;
        live.snapshot = Some(sent.snapshot.clone());
        Ok(sent)
    }).await
});
shielded_cmd!(shielded_wallet_faucet() -> ShieldedWalletStatusDto, |rt, w| {
    w.ensure_open_session(rt, true).await?;
    w.with_live_session("Wallet faucet", |live| { live.snapshot = Some(live.client.faucet()?); Ok(()) }).await?;
    w.status(rt).await
});

#[tauri::command]
pub async fn shielded_wallet_reveal_phrase(app: AppHandle, wallet: State<'_, Arc<ShieldedWalletManager>>) -> Result<String, AppError> {
    wallet.ensure_dev_enabled()?;
    require_owner(&app, "Confirm it's you to show your Shielded Wallet recovery phrase.", "Owner verification was canceled, so the recovery phrase stays hidden.").await?;
    let secret = wallet.vault.read_secret().map_err(vault_err_to_app)?.ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".into()))?;
    match &secret {
        ShieldedSecret::Phrase(p) => Ok(p.clone()),
        ShieldedSecret::ViewingKey(_) => Err(AppError::InvalidInput("This wallet was added with a viewing key, so it has no recovery phrase.".into())),
    }
}

shielded_cmd!(shielded_wallet_forget() -> ShieldedWalletStatusDto, |rt, w| {
    w.stop_session().await; w.vault.forget_all().map_err(vault_err_to_app)?; clear_custody_metadata(&w.data_dir); w.status(rt).await
});
shielded_cmd!(shielded_wallet_pool_stats() -> PoolStatsResponseDto, |rt, w| {
    let net = w.current_network();
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(PoolStatsResponseDto::unavailable(net, e.to_string())); }
    w.with_live_session("Pool stats", move |live| live.client.pool_stats(net)).await
});
shielded_cmd!(shielded_wallet_notes_and_utxos() -> NotesAndUtxosResponseDto, |rt, w| {
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(NotesAndUtxosResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(e.to_string()), as_of_block: None, notes: Vec::new() }); }
    w.with_live_session("Notes", |live| live.client.notes_and_utxos()).await
});
shielded_cmd!(shielded_wallet_activity_history() -> ActivityHistoryResponseDto, |rt, w| {
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(ActivityHistoryResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(e.to_string()), entries: Vec::new() }); }
    w.with_live_session("Activity", |live| live.client.activity_history()).await
});
shielded_cmd!(@wallet shielded_wallet_copy_secret(text: String, sensitive: bool) -> u64, |w| w.clipboard_guard()?.copy_with_auto_clear(&text, sensitive));
shielded_cmd!(@wallet shielded_wallet_clear_clipboard() -> bool, |w| Ok(w.clear_clipboard_if_owned()));
shielded_cmd!(@wallet shielded_wallet_export_activity(path: String, format: String, include_unredacted: bool, entries: Vec<ShieldedActivityEntryDto>) -> String, |_w| {
    let target = PathBuf::from(path.trim());
    if target.as_os_str().is_empty() { return Err(AppError::InvalidInput("Choose a destination file first.".into())); }
    let body = match format.as_str() {
        "csv" => format_activity_csv(&entries, include_unredacted),
        "json" => format_activity_receipt_json(&entries, include_unredacted)?,
        _ => return Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".into())),
    };
    write_owner_only_atomically(&target, body.as_bytes()).map_err(|e| AppError::Storage(format!("Could not save export: {e}")))?;
    Ok(target.to_string_lossy().to_string())
});
shielded_cmd!(shielded_wallet_supported_chains() -> SupportedChainsResponseDto, |rt, w| {
    let fb = |r: String| SupportedChainsResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(r), chains: fallback_supported_chains(), is_fallback_catalog: true };
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(fb(e.to_string())); }
    match w.with_live_session("Supported chains", |live| live.client.supported_chains()).await {
        Ok(resp) => Ok(resp),
        Err(AppError::Runtime(ref msg)) if msg == "Wallet session is not open." => Ok(fb(msg.clone())),
        Err(err) => Err(err),
    }
});
shielded_cmd!(shielded_wallet_private_swap_quote(request: PrivateSwapQuoteRequestDto) -> PrivateSwapQuoteResponseDto, |rt, w| {
    let cfg = rt.door_state.config();
    let (profile, token_tor) = (cfg.security_profile(), cfg.firewall_snapshot.token_tor);
    if !profile.allows_any_cloud() {
        return Err(AppError::SecurityProfileBlocked("Private swaps are blocked under 'Local PC only'. Switch Allowed connections in General.".into()));
    }
    let unavail = |r: String| PrivateSwapQuoteResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(r), quote: None, verification: None };
    if let Err(e) = w.ensure_open_session(rt, true).await { return Ok(unavail(e.to_string())); }
    let req_clone = request.clone();
    let Some(quote) = w.with_live_session("Private swap quote", move |live| live.client.private_swap_quote(&req_clone)).await? else {
        return Ok(unavail("This cloak-wallet build does not expose private_swap_quote yet. Verified CoW/Across quotes will activate once the Phase 3 engine RPC lands.".into()));
    };
    let consumed = w.phase3_ledger.consumed_quote_hashes();
    let verification = verify_private_swap_quote(&quote, &request, profile, token_tor, &consumed, chrono::Utc::now().timestamp(), SwapVerificationPolicy::default());
    if verification.approved { w.phase3_ledger.cache_swap_quote(request, quote.clone()); }
    Ok(PrivateSwapQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(verification) })
});
shielded_cmd!(@app shielded_wallet_private_swap_execute(request: PrivateSwapExecuteRequestDto) -> PrivateSwapExecuteResponseDto, |app, rt, w| {
    require_owner(&app, "Confirm it's you to execute this verified Private Swap.", "Owner verification was canceled, so the Private Swap was not executed.").await?;
    w.ensure_open_session(rt, true).await?;
    let mut guard = w.session.lock().await;
    let cached = w.phase3_ledger.get_swap_quote(&request.quote_id).ok_or_else(|| AppError::InvalidInput("This swap quote is missing, unverified, or already used. Request a fresh quote.".into()))?;
    if !cached.quote.exact_quote_sha256.eq_ignore_ascii_case(request.exact_quote_sha256.trim()) {
        return Err(AppError::InvalidInput("Submitted swap quote hash does not match the verified quote.".into()));
    }
    let cfg = rt.door_state.config();
    let consumed = w.phase3_ledger.consumed_quote_hashes();
    let v = verify_private_swap_quote(&cached.quote, &cached.request, cfg.security_profile(), cfg.firewall_snapshot.token_tor, &consumed, chrono::Utc::now().timestamp(), SwapVerificationPolicy::default());
    if !v.approved {
        let joined: Vec<&str> = v.reasons.iter().map(|r| r.message.as_str()).collect();
        return Err(AppError::SecurityProfileBlocked(format!("Fail-closed swap verifier refused execution: {}", joined.join(" "))));
    }
    let verified_hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified swap digest missing.".into()))?;
    let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
    let exec_req = PrivateSwapExecuteRequestDto { quote_id: cached.quote.quote_id.clone(), exact_quote_sha256: verified_hash.clone(), isolated_tor_circuit_id: cached.quote.isolated_tor_circuit_id.clone() };
    let (mut live, res) = tokio::task::spawn_blocking(move || { let r = live.client.private_swap_execute(&exec_req); (live, r) }).await.map_err(|e| AppError::Runtime(format!("Private swap execute worker failed: {e}")))?;
    if live.client.is_alive() { *guard = Some(live); }
    let receipt = res?;
    w.phase3_ledger.mark_swap_consumed(&cached.quote.quote_id, &verified_hash);
    Ok(receipt)
});
shielded_cmd!(shielded_wallet_fund_ai_quote(request: PrivateAiFundQuoteRequestDto) -> PrivateAiFundQuoteResponseDto, |rt, w| {
    let cfg = rt.door_state.config();
    let (profile, token_tor) = (cfg.security_profile(), cfg.firewall_snapshot.token_tor);
    if !request.target.is_allowed(profile) {
        return Err(AppError::SecurityProfileBlocked("This Private AI funding rail is blocked by your current Allowed connections profile.".into()));
    }
    let unavail = |r: String| PrivateAiFundQuoteResponseDto { status: Phase2DataStatus::Unavailable, reason: Some(r), quote: None, verification: None };
    if let Err(e) = w.ensure_open_session(rt, true).await { return Ok(unavail(e.to_string())); }
    let req_clone = request.clone();
    let (shielded_public_addr, quote_opt) = w.with_live_session("Private AI fund quote", move |live| Ok((live.opened.public_address.clone(), live.client.private_ai_fund_quote(&req_clone)?))).await?;
    let Some(quote) = quote_opt else {
        return Ok(unavail("This cloak-wallet build does not expose private_ai_fund_quote yet. 1-click Private AI funding will activate once the Phase 3 engine RPC lands.".into()));
    };
    let (used_ephemeral, consumed) = (w.phase3_ledger.used_ephemeral_addresses(), w.phase3_ledger.consumed_quote_hashes());
    let known_eoas = collect_known_public_eoas(rt, shielded_public_addr.as_deref());
    let verification = verify_private_ai_fund_quote(&quote, &request, profile, token_tor, &used_ephemeral, &known_eoas, &consumed, chrono::Utc::now().timestamp(), AiFundVerificationPolicy::default());
    if verification.approved { w.phase3_ledger.cache_ai_fund_quote(request, quote.clone()); }
    Ok(PrivateAiFundQuoteResponseDto { status: Phase2DataStatus::Available, reason: None, quote: Some(quote), verification: Some(verification) })
});
shielded_cmd!(@app shielded_wallet_fund_ai_execute(request: PrivateAiFundExecuteRequestDto) -> PrivateAiFundExecuteResponseDto, |app, rt, w| {
    require_owner(&app, "Confirm it's you to fund Private AI from your Shielded Wallet.", "Owner verification was canceled, so Private AI funding was not executed.").await?;
    w.ensure_open_session(rt, true).await?;
    let mut guard = w.session.lock().await;
    let cached = w.phase3_ledger.get_ai_fund_quote(&request.quote_id).ok_or_else(|| AppError::InvalidInput("This Private AI funding quote is missing, unverified, or already used. Request a fresh quote.".into()))?;
    if !cached.quote.exact_quote_sha256.eq_ignore_ascii_case(request.exact_quote_sha256.trim()) {
        return Err(AppError::InvalidInput("Submitted AI funding quote hash does not match the verified quote.".into()));
    }
    if !cached.quote.fresh_ephemeral_address.eq_ignore_ascii_case(request.fresh_ephemeral_address.trim()) {
        return Err(AppError::InvalidInput("Submitted ephemeral deposit address does not match the verified quote.".into()));
    }
    let shielded_public_addr = guard.as_ref().and_then(|live| live.opened.public_address.clone());
    let cfg = rt.door_state.config();
    let (used_ephemeral, consumed) = (w.phase3_ledger.used_ephemeral_addresses(), w.phase3_ledger.consumed_quote_hashes());
    let known_eoas = collect_known_public_eoas(rt, shielded_public_addr.as_deref());
    let v = verify_private_ai_fund_quote(&cached.quote, &cached.request, cfg.security_profile(), cfg.firewall_snapshot.token_tor, &used_ephemeral, &known_eoas, &consumed, chrono::Utc::now().timestamp(), AiFundVerificationPolicy::default());
    if !v.approved {
        let joined: Vec<&str> = v.reasons.iter().map(|r| r.message.as_str()).collect();
        return Err(AppError::SecurityProfileBlocked(format!("Fail-closed Private AI funding verifier refused execution: {}", joined.join(" "))));
    }
    let verified_hash = v.verified_quote_sha256.ok_or_else(|| AppError::SecurityProfileBlocked("Verified funding digest missing.".into()))?;
    let normalized_ephemeral = v.normalized_ephemeral_address.ok_or_else(|| AppError::SecurityProfileBlocked("Verified ephemeral address missing.".into()))?;
    let Some(mut live) = guard.take() else { return Err(AppError::Runtime("Wallet session is not open.".into())); };
    let exec_req = PrivateAiFundExecuteRequestDto {
        quote_id: cached.quote.quote_id.clone(), exact_quote_sha256: verified_hash.clone(),
        fresh_ephemeral_address: cached.quote.fresh_ephemeral_address.clone(), isolated_tor_circuit_id: cached.quote.isolated_tor_circuit_id.clone(),
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || { let r = live.client.private_ai_fund_execute(&exec_req); (live, r) }).await.map_err(|e| AppError::Runtime(format!("Private AI fund execute worker failed: {e}")))?;
    if live.client.is_alive() { *guard = Some(live); }
    let receipt = res?;
    w.phase3_ledger.mark_ai_fund_consumed(&cached.quote.quote_id, &verified_hash, &normalized_ephemeral);
    Ok(receipt)
});
shielded_cmd!(shielded_wallet_hardware_devices(account_index: Option<u32>) -> HardwareDevicesResponseDto, |rt, w| {
    let idx = account_index.unwrap_or(0);
    let active_custody = load_custody_metadata(&w.data_dir);
    let local_scan = scan_local_hardware_devices(&WindowsUsbHidEnumerator, idx, false, None, active_custody.clone());
    let engine_reply = match w.spawn_engine_for_network(rt, None, false).await {
        Ok((mut client, _)) => tokio::task::spawn_blocking(move || { let r = client.hardware_devices(idx); client.stop(); r })
            .await.map_err(|e| AppError::Runtime(format!("Hardware device scan worker failed: {e}")))?,
        Err(err) => return Ok(HardwareDevicesResponseDto { status: "unavailable".into(), reason: Some(err.to_string()), engine_supported: false, ..local_scan }),
    };
    match engine_reply? {
        None => Ok(HardwareDevicesResponseDto {
            status: "unavailable".into(),
            reason: Some("This cloak-wallet build does not expose hardwareDevices yet. Hardware-derived USB custody will activate automatically once the Phase 4B engine binary is staged.".into()),
            engine_supported: false, ..local_scan
        }),
        Some(mut resp) => {
            let mut merged: Vec<HardwareDeviceDto> = resp.devices.into_iter().map(enforce_device_policy).collect();
            let seen_ids: HashSet<String> = merged.iter().map(|d| d.device_id.clone()).collect();
            for dev in local_scan.devices { if !seen_ids.contains(&dev.device_id) { merged.push(dev); } }
            resp.status = if merged.is_empty() { "empty" } else { "available" }.into();
            resp.devices = merged; resp.usb_only = true; resp.bluetooth_blocked = true; resp.engine_supported = true; resp.active_custody = active_custody;
            Ok(resp)
        }
    }
});
shielded_cmd!(shielded_wallet_hardware_derive(request: HardwareDeriveRequestDto) -> HardwareDeriveResultDto, |rt, w| {
    validate_hardware_derive_request(&request).map_err(hw_err_to_app)?;
    if w.vault.exists().map_err(vault_err_to_app)? {
        return Err(AppError::InvalidInput("A Shielded Wallet is already saved on this PC. Forget it first before deriving a hardware-backed wallet.".into()));
    }
    let req_clone = request.clone();
    let reply = w.run_offline_engine(rt, "Hardware derive", move |c| c.hardware_derive_wallet(&req_clone)).await?
        .ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose hardwareDeriveWallet yet. Stage the Phase 4B engine binary first.".into()))?;
    let metadata = HardwareCustodyMetadataDto {
        custody_model: reply.custody_model.clone().unwrap_or_else(|| HW_CUSTODY_MODEL.into()),
        vendor: request.vendor.trim().to_ascii_lowercase(), model: request.model.trim().to_ascii_lowercase(),
        transport: HardwareTransport::UsbHid.as_str().into(), firmware_version: request.firmware_version.trim().into(),
        app_version: request.app_version.clone(), account_index: request.account_index,
        derivation_path: reply.derivation_path.clone().unwrap_or_else(|| hardware_derivation_path(request.account_index)),
        device_address: request.device_address.trim().into(), derived_at_unix: chrono::Utc::now().timestamp(),
        disclosure_summary: reply.disclosure_summary.clone().unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.into()),
    };
    wrap_hardware_derived_seed_in_vault(&w.vault, &w.data_dir, Zeroizing::new(reply.phrase.clone()), &metadata).map_err(hw_err_to_app)?;
    w.stop_session().await;
    let _ = w.ensure_open_session(rt, false).await;
    Ok(HardwareDeriveResultDto { wallet_id: reply.wallet_id.clone(), private_address: reply.private_address.clone(), public_address: reply.public_address.clone(), custody: metadata })
});
shielded_cmd!(shielded_wallet_ephemeral_vaults() -> EphemeralVaultsResponseDto, |rt, w| {
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(EphemeralVaultsResponseDto { status: "unavailable".into(), reason: Some(e.to_string()), vaults: Vec::new() }); }
    w.with_live_session("Ephemeral vaults", |live| live.client.ephemeral_vaults()).await
});
shielded_cmd!(@app shielded_wallet_sweep_ephemeral(request: SweepEphemeralRequestDto) -> SweepEphemeralResponseDto, |app, rt, w| {
    require_owner(&app, "Confirm it's you to sweep ephemeral funds back to your shielded 0zk address.", "Owner verification was canceled, so the ephemeral sweep was not sent.").await?;
    w.ensure_open_session(rt, true).await?;
    let (own_0zk, res_opt) = w.with_live_session("Sweep ephemeral", move |live| {
        let own_0zk = live.opened.private_address.clone();
        if let Some(ref dest) = request.destination_private_address { validate_sweep_destination_is_0zk(dest, &own_0zk).map_err(hw_err_to_app)?; }
        Ok((own_0zk, live.client.sweep_ephemeral(request.address_index)?))
    }).await?;
    let receipt = res_opt.ok_or_else(|| AppError::Runtime("This cloak-wallet build does not expose sweepEphemeral yet. Stage the Phase 4B engine binary first.".into()))?;
    validate_sweep_destination_is_0zk(&receipt.destination_private_address, &own_0zk).map_err(hw_err_to_app)?;
    Ok(receipt)
});
shielded_cmd!(shielded_wallet_privacy_audit() -> PrivacyAuditResponseDto, |rt, w| {
    if let Err(e) = w.ensure_open_session(rt, false).await { return Ok(PrivacyAuditResponseDto { status: "unavailable".into(), reason: Some(e.to_string()), report: None }); }
    w.with_live_session("Privacy audit", |live| live.client.privacy_audit()).await
});

#[tauri::command]
pub async fn shielded_wallet_lean_pcs_prove_whir(
    runtime: State<'_, Arc<CloakRuntime>>, wallet: State<'_, Arc<ShieldedWalletManager>>, request: LeanPcsWhirRequestDto,
) -> Result<LeanPcsWhirResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(e) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(LeanPcsWhirResponseDto { status: "unavailable".into(), reason: Some(e.to_string()), result: None });
    }
    wallet.with_live_session("leanPCS WHIR", move |live| live.client.lean_pcs_prove_whir(&request)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn sidecar_sha256_fails_closed_on_missing_or_mismatched_hash() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("cloak-wallet.exe");
        fs::write(&bin, b"signed-cloak-wallet-payload").unwrap();
        let good_hash = hex::encode(Sha256::digest(b"signed-cloak-wallet-payload"));
        assert!(verify_sidecar_sha256(&bin, None).is_err());
        assert!(verify_sidecar_sha256(&bin, Some("not-hex")).is_err());
        assert!(verify_sidecar_sha256(&bin, Some(&"0".repeat(64))).is_err());
        assert_eq!(verify_sidecar_sha256(&bin, Some(&good_hash)).unwrap().sha256_hex, good_hash);
        let manifest = format!("{good_hash}  cloak-wallet-x86_64-pc-windows-msvc.exe\n");
        assert_eq!(parse_checksum_manifest(&manifest, "cloak-wallet-x86_64-pc-windows-msvc.exe").as_deref(), Some(good_hash.as_str()));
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
    }

    #[test]
    fn parse_connect_host_enforces_443_and_valid_domain() {
        assert_eq!(parse_connect_host_443(b"CONNECT Ethereum-RPC.PublicNode.com:443 HTTP/1.1\r\nHost: x"), Some("ethereum-rpc.publicnode.com".into()));
        assert_eq!(parse_connect_host_443(b"CONNECT ethereum-rpc.publicnode.com:80 HTTP/1.1"), None);
        assert_eq!(parse_connect_host_443(b"GET https://ethereum-rpc.publicnode.com HTTP/1.1"), None);
        assert_eq!(parse_connect_host_443(b"CONNECT 127.0.0.1:443 HTTP/1.1"), None);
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
                    let mut greet = [0u8; 3]; s.read_exact(&mut greet).await.unwrap();
                    assert_eq!(greet, [0x05, 0x01, 0x02]);
                    s.write_all(&[0x05, 0x02]).await.unwrap();
                    let mut ah = [0u8; 2]; s.read_exact(&mut ah).await.unwrap(); assert_eq!(ah[0], 0x01);
                    let mut user = vec![0u8; ah[1] as usize]; s.read_exact(&mut user).await.unwrap();
                    let mut plen = [0u8; 1]; s.read_exact(&mut plen).await.unwrap();
                    let mut pass = vec![0u8; plen[0] as usize]; s.read_exact(&mut pass).await.unwrap();
                    s.write_all(&[0x01, 0x00]).await.unwrap();
                    let mut rh = [0u8; 5]; s.read_exact(&mut rh).await.unwrap();
                    assert_eq!(&rh[..4], &[0x05, 0x01, 0x00, 0x03]);
                    let mut domain = vec![0u8; rh[4] as usize]; s.read_exact(&mut domain).await.unwrap();
                    let mut port_be = [0u8; 2]; s.read_exact(&mut port_be).await.unwrap();
                    assert_eq!(u16::from_be_bytes(port_be), 443);
                    seen_clone.lock().unwrap().push((String::from_utf8(user).unwrap(), String::from_utf8(pass).unwrap(), String::from_utf8(domain).unwrap()));
                    s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]).await.unwrap();
                    let mut payload = [0u8; 4]; s.read_exact(&mut payload).await.unwrap();
                    s.write_all(&payload).await.unwrap();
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
        assert!(rec[0].0.starts_with("sw-cloak-") && rec[1].0.starts_with("sw-swap-circuit-7-"));
        assert_ne!(rec[0].0, rec[1].0); assert_ne!(rec[0].1, rec[1].1);
        assert_eq!(rec[0].2, "ppoi.fdi.network"); assert_eq!(rec[1].2, "ppoi.fdi.network");
        tunnel.stop();
    }

    #[test]
    fn sidecar_proxy_env_omits_all_proxy_and_sets_artifact_and_no_proxy_ports() {
        let online = build_sidecar_proxy_env(Some(41_000), Some(8545), 52_000);
        let no_proxy = "127.0.0.1:8545,localhost:8545,127.0.0.1:52000,localhost:52000";
        assert!(online.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:41000"));
        assert!(!online.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(online.iter().any(|(k, v)| *k == "CLOAK_WALLET_ARTIFACT_PORT" && v == "52000"));
        assert!(online.iter().any(|(k, v)| *k == "CLOAK_WALLET_NO_PROXY" && v == no_proxy));
        assert!(online.iter().any(|(k, v)| *k == "NO_PROXY" && v == no_proxy));

        let offline = build_sidecar_proxy_env(None, None, 53_000);
        assert!(offline.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:9"));
        assert!(offline.iter().any(|(k, v)| *k == "HTTP_PROXY" && v == "http://127.0.0.1:9"));
        assert!(!offline.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(offline.iter().any(|(k, v)| *k == "CLOAK_WALLET_ARTIFACT_PORT" && v == "53000"));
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

        let pool = client.pool_stats(ShieldedWalletNetwork::Ethereum).unwrap();
        assert_eq!((pool.status, pool.buckets.len(), pool.total_shielded_events), (Phase2DataStatus::Available, 1, 23));
        assert_eq!((pool.buckets[0].symbol.as_str(), pool.buckets[0].amount_units.as_str(), pool.buckets[0].deposit_count, pool.buckets[0].withdraw_count), ("USDC", "100000000", 14, 9));
        assert_eq!(pool.disclaimer, "Engine pool disclaimer");

        let notes = client.notes_and_utxos().unwrap();
        assert_eq!((notes.status, notes.as_of_block, notes.notes.len()), (Phase2DataStatus::Available, Some(21_500_000), 1));
        assert_eq!((notes.notes[0].symbol.as_str(), notes.notes[0].amount_units.as_str(), notes.notes[0].lock_state), ("ETH", "100000000000000000", NoteLockState::PoiStandby));
        assert!(notes.notes[0].unlocks_at.is_some() && notes.notes[0].commitment_short.as_deref() == Some("0xabcd1234"));

        let act = client.activity_history().unwrap();
        assert_eq!((act.status, act.entries.len()), (Phase2DataStatus::Available, 1));
        assert_eq!((act.entries[0].symbol.as_str(), act.entries[0].amount_units.as_str(), act.entries[0].fee_units.as_deref()), ("USDC", "25500000", Some("150000")));
        assert_eq!((act.entries[0].counterparty.as_deref(), act.entries[0].tx_hash.as_deref()), (Some("0zk1...9999"), Some("0xfeedface")));
        assert!(act.entries[0].timestamp.starts_with("2025-"));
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
        assert_eq!(client.sync(Some(&sink)).unwrap().block, 42);
        let (quote, raw) = client.quote(&ShieldedAction::Deposit { token: None, amount: "100000000000000000".into() }).unwrap();
        assert_eq!(quote.arrives, "99750000000000000");
        assert_eq!(client.send(&raw, Some(&sink)).unwrap().transactions, vec!["0xabc123"]);
        assert_eq!(progress_seen.lock().unwrap().len(), 2);
        assert_eq!(client.pool_stats(ShieldedWalletNetwork::Ethereum).unwrap().status, Phase2DataStatus::Unavailable);
        assert!(client.is_alive());
        let notes = client.notes_and_utxos().unwrap();
        assert_eq!((notes.status, notes.notes.len(), notes.notes[0].lock_state), (Phase2DataStatus::Available, 1, NoteLockState::PoiStandby));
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
        let guard = Arc::new(ShieldedClipboardGuard::new(backing.clone(), Duration::from_millis(25)));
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
        let arb = ShieldedWalletNetwork::Arbitrum.build_config(&dummy).unwrap();
        assert_eq!(arb.network_json["chainID"], json!(42_161u64));
        assert!(arb.allowed_hosts.contains("arbitrum-one-rpc.publicnode.com") && arb.allowed_hosts.contains("api.cow.fi") && arb.allowed_hosts.contains("app.across.to"));
        let base = ShieldedWalletNetwork::Base.build_config(&dummy).unwrap();
        assert_eq!(base.network_json["chainID"], json!(8_453u64));
        assert!(base.allowed_hosts.contains("base-rpc.publicnode.com") && base.allowed_hosts.contains("iris-api.circle.com"));
        let arc = ShieldedWalletNetwork::Arc.build_config(&dummy).unwrap();
        assert_eq!(arc.network_json["chainID"], json!(5_042u64));
        assert!(arc.allowed_hosts.contains("rpc.arc.network"));
    }

    #[test]
    fn phase3_rpc_client_handles_graceful_fallback_and_alias_routing() {
        use crate::shielded_phase3::{PrivateAiFundingTarget, ShieldedChainId};
        let ai_ok = json!({"ok":{"quote":{"quoteId":"ai-alias-1","target":"zkapi_eth","sourceChainId":1,"destinationChainId":1,"sourceTokenSymbol":"ETH","sourceAmountDecimal":"0.025","destinationTokenSymbol":"ETH","freshEphemeralAddress":"0x742d35Cc6634C0532925a3b844Bc454e4438f44e","addressIndex":1,"isolatedTorCircuitId":"tor-circ-12345678","routeSummary":"Ethereum Shielded ETH -> zkAPI Ephemeral ETH","estimatedAiCreditsUsd":"62.50","minReceivedDecimal":"0.0245","feeDecimal":"0.0005","chainlinkReferenceRateDecimal":"1.0","chainlinkOracle":{"feedAddress":"0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419","pairLabel":"ETH / ETH","referenceRateDecimal":"1.0","updatedAtUnix":1780000000,"heartbeatSeconds":3600},"expiresAtUnix":1780000300,"exactQuoteSha256":"deadbeef"}}}).to_string();
        let inv = r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#;
        let unk = r#"{"error":{"code":"unknown-op","message":"unknown op"}}"#;
        let mut client = ShieldedEngineClient::new(Box::new(MockEngineTransport::new(vec![vec![inv], vec![unk], vec![inv], vec![unk], vec![inv], vec![&ai_ok]])));
        let chains = client.supported_chains().unwrap();
        assert_eq!((chains.status, chains.is_fallback_catalog), (Phase2DataStatus::Unavailable, true));
        assert!(chains.chains.iter().any(|c| c.chain_id == ShieldedChainId::Base) && chains.chains.iter().any(|c| c.chain_id == ShieldedChainId::Arc));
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
        let hw_devices_ok = json!({"ok":{"usbOnly":true,"bluetoothBlocked":true,"custodyModel":"hardware_derived_software","challengeMessage":hardware_challenge_message(0),"derivationPath":"m/44'/60'/0'/0/0","minimumVersions":HardwareMinimumVersionsDto::default(),"devices":[{"deviceId":"usb-ledger-1","vendor":"ledger","model":"nano_x","transport":"usb_hid","firmwareVersion":"2.2.4","appVersion":"1.12.0","versionAllowed":true,"blockReason":null}],"disclosureSummary":HW_DISCLOSURE_SUMMARY}}).to_string();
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
        assert_eq!((vaults.status.as_str(), vaults.vaults.len(), vaults.vaults[0].address_index), ("available", 1, 1));
        let swept = client.sweep_ephemeral(1).unwrap().expect("swept");
        assert_eq!(swept.status, "swept");
        assert!(validate_sweep_destination_is_0zk(&swept.destination_private_address, &derived.private_address).is_ok());
        let rep = client.privacy_audit().unwrap().report.expect("audit report");
        assert!(rep.state_file_encrypted_v2 && rep.tls_resumption_disabled && rep.ephemeral_reuse_count == 0 && rep.main_eoa_collision_count == 0);
        let unavail = client.privacy_audit().unwrap();
        assert_eq!(unavail.status, "unavailable"); assert!(unavail.report.is_none());
    }
}
