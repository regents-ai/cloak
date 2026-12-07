//! Dev-gated Windows Tauri v2 integration for Cloak's shared `cloak-wallet` Rust engine.
//!
//! Mirrors macOS's `ShieldedWalletEngine`, `ShieldedWalletTunnel`, and
//! `ShieldedWalletClipboard` behind a deep-module seam:
//! - Dev-gated behind `CLOAK_SHIELDED_WALLET_DEV` until the Phase 1 audit closes.
//! - Fail-closed SHA-256 verification of `cloak-wallet.exe` before process spawn.
//! - Sandboxed child process (`env_clear()`, zero secrets in argv/env, Windows
//!   Job Object `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `CREATE_NO_WINDOW`).
//! - Loopback-only (`127.0.0.1`) HTTP `CONNECT :443` host-allowlist tunnel wired
//!   to Cloak's `SecurityProfile` and Tor SOCKS5 (`ATYP=0x03` remote DNS).
//! - Exact `wallet/engine/src/protocol.rs` stdin/stdout JSON-RPC framing plus
//!   typed Phase 2 views (`pool_stats`, `notes_and_utxos`, `activity_history`)
//!   with graceful empty/unavailable handling.
//! - 30-second sequence-number-guarded clipboard auto-clear (excluding secrets
//!   from Windows Clipboard History & Cloud Sync via Win32 clipboard formats).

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
use cloak_core::{
    ProcessJobObject, SecurityProfile as CoreSecurityProfile, write_owner_only_atomically,
};
use rand::RngCore;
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

const COMMON_ALLOWED_SERVICES: &[&str] = &[
    "rail-squid.squids.live",
    "ppoi.fdi.network",
    "raw.githubusercontent.com",
    "api.cow.fi",
    "app.across.to",
    "iris-api.circle.com",
];

// ---------------------------------------------------------------------------
// Dev Gate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShieldedWalletNetwork {
    Ethereum,
    Arbitrum,
    Polygon,
    Base,
    Arc,
    Tempo,
    Sepolia,
    TestChain,
}

impl ShieldedWalletNetwork {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ethereum => "ethereum",
            Self::Arbitrum => "arbitrum",
            Self::Polygon => "polygon",
            Self::Base => "base",
            Self::Arc => "arc",
            Self::Tempo => "tempo",
            Self::Sepolia => "sepolia",
            Self::TestChain => "testChain",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim() {
            "ethereum" => Some(Self::Ethereum),
            "arbitrum" => Some(Self::Arbitrum),
            "polygon" => Some(Self::Polygon),
            "base" => Some(Self::Base),
            "arc" => Some(Self::Arc),
            "tempo" => Some(Self::Tempo),
            "sepolia" => Some(Self::Sepolia),
            "testChain" | "test-chain" | "test_chain" => Some(Self::TestChain),
            _ => None,
        }
    }

    /// Fixed network JSON and host allowlist matching `ShieldedWallet.swift` + Phase 3 multi-chain.
    pub fn build_config(
        self,
        test_chain_file: &Path,
    ) -> Result<ShieldedWalletNetworkConfig, AppError> {
        let services: HashSet<String> = COMMON_ALLOWED_SERVICES
            .iter()
            .map(|h| (*h).to_string())
            .collect();
        let public_evm = |chain_id: u64, rpc_host: &str| {
            let mut hosts = services.clone();
            hosts.insert(rpc_host.to_string());
            Ok(ShieldedWalletNetworkConfig {
                network_json: json!({
                    "chainID": chain_id,
                    "rpc": format!("https://{rpc_host}"),
                }),
                allowed_hosts: hosts,
                test_chain_port: None,
                state_suffix: format!("-{chain_id}"),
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
                let raw = fs::read(test_chain_file).map_err(|err| {
                    if err.kind() == io::ErrorKind::NotFound {
                        AppError::InvalidInput("Start the test chain first.".to_string())
                    } else {
                        AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                    }
                })?;
                let parsed: Value = serde_json::from_slice(&raw).map_err(|_| {
                    AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                })?;
                let chain_id = parsed
                    .get("chainID")
                    .and_then(Value::as_u64)
                    .filter(|&id| id == 31_337)
                    .ok_or_else(|| {
                        AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                    })?;
                let rpc = parsed.get("rpc").and_then(Value::as_str).ok_or_else(|| {
                    AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                })?;
                let instance = parsed
                    .get("instance")
                    .and_then(Value::as_str)
                    .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| {
                        AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                    })?;
                let port = parse_loopback_http_port(rpc).ok_or_else(|| {
                    AppError::Storage("Cloak couldn’t read the test chain’s details.".into())
                })?;
                let mut hosts = HashSet::new();
                hosts.insert("raw.githubusercontent.com".to_string());
                Ok(ShieldedWalletNetworkConfig {
                    network_json: json!({
                        "chainID": chain_id,
                        "rpc": rpc,
                        "testChain": parsed,
                    }),
                    allowed_hosts: hosts,
                    test_chain_port: Some(port),
                    state_suffix: format!("-{chain_id}-{instance}"),
                })
            }
        }
    }
}

fn parse_loopback_http_port(rpc: &str) -> Option<u16> {
    let rest = rpc.strip_prefix("http://127.0.0.1:")?;
    let port_str = rest.split('/').next()?;
    port_str.parse::<u16>().ok()
}

#[derive(Debug, Clone)]
pub struct ShieldedWalletNetworkConfig {
    pub network_json: Value,
    pub allowed_hosts: HashSet<String>,
    pub test_chain_port: Option<u16>,
    pub state_suffix: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransportModeDto {
    Offline,
    Tor,
    TorRequiredUnavailable,
    DirectDegraded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedWalletDevStatusDto {
    pub enabled: bool,
    pub dev_toggle_available: bool,
    pub gate_source: String,
    pub sidecar_present: bool,
    pub sidecar_verified: bool,
    pub sidecar_message: Option<String>,
    pub transport_mode: TransportModeDto,
    pub tor_socks_addr: Option<String>,
}

fn env_truthy(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn compile_or_env_dev_flag() -> Option<&'static str> {
    if option_env!("CLOAK_SHIELDED_WALLET_DEV").is_some_and(env_truthy) {
        return Some("compile-flag");
    }
    if std::env::var("CLOAK_SHIELDED_WALLET_DEV")
        .ok()
        .as_deref()
        .is_some_and(env_truthy)
    {
        return Some("env");
    }
    None
}

// ---------------------------------------------------------------------------
// SecurityProfile + Tor Policy (Fail-Closed)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalletNetworkPolicy {
    Offline,
    TorSocks5(SocketAddr),
    DirectDegraded,
}

impl WalletNetworkPolicy {
    pub fn transport_mode(self) -> TransportModeDto {
        match self {
            Self::Offline => TransportModeDto::Offline,
            Self::TorSocks5(_) => TransportModeDto::Tor,
            Self::DirectDegraded => TransportModeDto::DirectDegraded,
        }
    }
}

/// Evaluates fail-closed transport rules for `cloak-wallet` against Cloak's
/// `SecurityProfile`, `token_tor` firewall toggle, and active Tor SOCKS5 address.
pub fn resolve_network_policy(
    profile: CoreSecurityProfile,
    token_tor_enabled: bool,
    tor_socks: Option<SocketAddr>,
) -> Result<WalletNetworkPolicy, AppError> {
    match profile {
        CoreSecurityProfile::LocalOnly => Ok(WalletNetworkPolicy::Offline),
        CoreSecurityProfile::AnonCloud => match tor_socks {
            Some(addr) => Ok(WalletNetworkPolicy::TorSocks5(addr)),
            None => Err(AppError::SecurityProfileBlocked(
                "Anon Private Cloud requires Tor to be running before Shielded Wallet can connect."
                    .to_string(),
            )),
        },
        CoreSecurityProfile::PrivateCloud => match tor_socks {
            Some(addr) => Ok(WalletNetworkPolicy::TorSocks5(addr)),
            None if token_tor_enabled => Err(AppError::SecurityProfileBlocked(
                "Tor routing is required by your Firewall settings, but Tor is not running. Start Tor in Private Cloud first."
                    .to_string(),
            )),
            None => Ok(WalletNetworkPolicy::DirectDegraded),
        },
    }
}

// ---------------------------------------------------------------------------
// Fail-Closed Sidecar Locator & SHA-256 Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSidecar {
    pub path: PathBuf,
    pub sha256_hex: String,
}

fn target_triple_suffix() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "aarch64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
    )))]
    {
        "x86_64-unknown-linux-gnu"
    }
}

pub fn locate_wallet_sidecar() -> Option<PathBuf> {
    if compile_or_env_dev_flag().is_some()
        && let Ok(custom) = std::env::var("CLOAK_WALLET_BIN")
    {
        let p = PathBuf::from(custom.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let triple = target_triple_suffix();
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("cloak-wallet-{triple}.exe"),
            "cloak-wallet.exe".to_string(),
        ]
    } else {
        vec![format!("cloak-wallet-{triple}"), "cloak-wallet".to_string()]
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let search_dirs = [
            exe_dir.to_path_buf(),
            exe_dir.join("binaries"),
            exe_dir.join("..").join("Resources").join("binaries"),
        ];
        for dir in search_dirs {
            for name in &names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

fn is_valid_sha256_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

fn constant_time_eq_ascii(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

fn parse_checksum_manifest(contents: &str, file_name: &str) -> Option<String> {
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        if !is_valid_sha256_hex(hash) {
            continue;
        }
        match parts.next() {
            None => return Some(hash.to_ascii_lowercase()),
            Some(entry_name) => {
                let cleaned = entry_name.trim_start_matches('*');
                let base = Path::new(cleaned)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(cleaned);
                if base.eq_ignore_ascii_case(file_name)
                    || base.eq_ignore_ascii_case("cloak-wallet.exe")
                    || base.eq_ignore_ascii_case("cloak-wallet")
                {
                    return Some(hash.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

fn expected_sha256_for_sidecar(path: &Path, allow_env_override: bool) -> Option<String> {
    if let Some(pinned) = option_env!("CLOAK_WALLET_SHA256")
        && is_valid_sha256_hex(pinned.trim())
    {
        return Some(pinned.trim().to_ascii_lowercase());
    }
    if allow_env_override
        && let Ok(env_hash) = std::env::var("CLOAK_SHIELDED_WALLET_SHA256")
        && is_valid_sha256_hex(env_hash.trim())
    {
        return Some(env_hash.trim().to_ascii_lowercase());
    }

    let file_name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    for manifest_name in ["cloak-wallet.sha256", "sidecar-checksums.sha256"] {
        let manifest_path = parent.join(manifest_name);
        if let Ok(meta) = fs::symlink_metadata(&manifest_path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
            && let Ok(contents) = fs::read_to_string(&manifest_path)
            && let Some(hash) = parse_checksum_manifest(&contents, file_name)
        {
            return Some(hash);
        }
    }
    None
}

/// Computes SHA-256 of `path` and verifies it against `expected_hex` fail-closed.
/// Rejects symlinks, missing digests, invalid hex, and mismatches.
pub fn verify_sidecar_sha256(
    path: &Path,
    expected_hex: Option<&str>,
) -> Result<VerifiedSidecar, AppError> {
    let meta = fs::symlink_metadata(path).map_err(|_| {
        AppError::Runtime("cloak-wallet sidecar binary was not found on disk.".to_string())
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AppError::Runtime(
            "Refusing to launch cloak-wallet: binary path is not a regular file.".to_string(),
        ));
    }

    let expected = expected_hex
        .map(str::trim)
        .filter(|h| is_valid_sha256_hex(h))
        .ok_or_else(|| {
            AppError::Runtime(
                "Refusing to launch cloak-wallet: missing SHA-256 verification digest (run stage-wallet-dev.ps1)."
                    .to_string(),
            )
        })?;

    let mut file = fs::File::open(path).map_err(|_| {
        AppError::Runtime("Could not open cloak-wallet binary for integrity check.".to_string())
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|_| {
            AppError::Runtime("Could not read cloak-wallet binary for integrity check.".to_string())
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if !constant_time_eq_ascii(&actual, expected) {
        return Err(AppError::Runtime(
            "Refusing to launch cloak-wallet: SHA-256 integrity verification failed.".to_string(),
        ));
    }
    Ok(VerifiedSidecar {
        path: path.to_path_buf(),
        sha256_hex: actual,
    })
}

// ---------------------------------------------------------------------------
// Loopback-Only Host-Allowlist Tunnel (HTTP CONNECT :443 -> Tor SOCKS5 / Direct)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelUpstream {
    TorSocks5(SocketAddr),
    Direct,
}

/// Loopback-only HTTP `CONNECT <host>:443 HTTP/1.1` proxy enforcing a fixed host
/// allowlist and forwarding bytes untouched (TLS stays end-to-end inside `cloak-wallet`).
/// Under Tor, resolves hostnames remotely via RFC 1928 SOCKS5 `ATYP=0x03` so DNS
/// never leaves the machine in plaintext.
pub struct ShieldedWalletTunnel {
    port: u16,
    shutdown_tx: watch::Sender<bool>,
}

impl ShieldedWalletTunnel {
    pub async fn start(
        allowed_hosts: HashSet<String>,
        upstream: TunnelUpstream,
    ) -> Result<Self, AppError> {
        let normalized_hosts: Arc<HashSet<String>> = Arc::new(
            allowed_hosts
                .into_iter()
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| is_valid_domain_host(h))
                .collect(),
        );
        let listener = TcpListener::bind(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALBACK_OR_LOOPBACK),
            0,
        ))
        .await
        .map_err(|_| {
            AppError::Runtime(
                "Cloak couldn’t open a loopback connection for the wallet. Try again.".to_string(),
            )
        })?;
        let port = listener
            .local_addr()
            .map_err(|_| AppError::Runtime("Could not read wallet tunnel port.".to_string()))?
            .port();

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((client, peer)) => {
                                if !peer.ip().is_loopback() {
                                    drop(client);
                                    continue;
                                }
                                let hosts = Arc::clone(&normalized_hosts);
                                tokio::spawn(async move {
                                    handle_tunnel_client(client, hosts, upstream).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        Ok(Self { port, shutdown_tx })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn shutdown_handle(&self) -> watch::Sender<bool> {
        self.shutdown_tx.clone()
    }

    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for ShieldedWalletTunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

trait Ipv4LoopbackCompat {
    const LOCALBACK_OR_LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
}

impl Ipv4LoopbackCompat for Ipv4Addr {}

fn is_valid_domain_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    // Reject IP literals, userinfo, paths, and whitespace.
    if host.parse::<IpAddr>().is_ok() {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

/// Parsed `CONNECT <host>:443 HTTP/1.1` request plus optional Tor circuit isolation tag
/// extracted from `Proxy-Authorization: Basic <base64(tag:...)>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest {
    pub host: String,
    pub circuit_tag: Option<String>,
}

/// Parses `CONNECT <host>:443 HTTP/1.1` and optional `Proxy-Authorization: Basic` circuit tag.
pub fn parse_connect_request(head: &[u8]) -> Option<ConnectRequest> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let first_line = lines.next()?;
    let mut parts = first_line.split(' ');
    let method = parts.next()?;
    let authority = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if method != "CONNECT" || version != "HTTP/1.1" {
        return None;
    }
    let host = authority.strip_suffix(":443")?.to_ascii_lowercase();
    if !is_valid_domain_host(&host) {
        return None;
    }
    let mut circuit_tag = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("proxy-authorization")
        {
            let trimmed = value.trim();
            if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("basic ") {
                let encoded = trimmed[6..].trim();
                if let Ok(decoded) = BASE64.decode(encoded)
                    && let Ok(creds) = std::str::from_utf8(&decoded)
                {
                    let raw_user = creds.split_once(':').map_or(creds, |(u, _)| u);
                    let sanitized: String = raw_user
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .take(96)
                        .collect();
                    if !sanitized.is_empty() {
                        circuit_tag = Some(sanitized);
                        break;
                    }
                }
            }
        }
    }
    Some(ConnectRequest { host, circuit_tag })
}

/// Parses `CONNECT <host>:443 HTTP/1.1` from the request head, returning lowercase host.
#[cfg(test)]
pub fn parse_connect_host_443(head: &[u8]) -> Option<String> {
    parse_connect_request(head).map(|req| req.host)
}

/// Builds per-connection RFC 1929 SOCKS5 username/password credentials so Tor's
/// `IsolateSOCKSAuth` assigns a fresh circuit per request / isolated tag.
fn isolation_credentials(circuit_tag: Option<&str>) -> (String, String) {
    let mut nonce = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let nonce_hex = hex::encode(nonce);
    let sanitized: String = circuit_tag
        .unwrap_or("cloak")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    let tag = if sanitized.is_empty() {
        "cloak"
    } else {
        sanitized.as_str()
    };
    let user = format!("sw-{tag}-{}", &nonce_hex[..16]);
    let pass = nonce_hex[16..].to_string();
    (user, pass)
}

async fn handle_tunnel_client(
    mut client: TcpStream,
    allowed_hosts: Arc<HashSet<String>>,
    upstream_mode: TunnelUpstream,
) {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        if buf.len() >= TUNNEL_HEAD_LIMIT {
            let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
            return;
        }
        match tokio::time::timeout(Duration::from_secs(10), client.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
            Ok(Ok(n)) => {
                let remaining = TUNNEL_HEAD_LIMIT - buf.len();
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            }
        }
    };

    let Some(req) = parse_connect_request(&buf[..head_end]) else {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        return;
    };
    if !allowed_hosts.contains(&req.host) {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        return;
    }

    let early = &buf[(head_end + 4)..];
    let upstream_result = match upstream_mode {
        TunnelUpstream::TorSocks5(socks_addr) => {
            dial_socks5_domain(socks_addr, &req.host, 443, req.circuit_tag.as_deref()).await
        }
        TunnelUpstream::Direct => tokio::time::timeout(
            Duration::from_secs(20),
            TcpStream::connect((req.host.as_str(), 443)),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "upstream dial timeout"))
        .and_then(|res| res),
    };

    let Ok(mut upstream) = upstream_result else {
        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
        return;
    };

    if client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    if !early.is_empty() && upstream.write_all(early).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// Dials `(host, port)` through an RFC 1928/1929 SOCKS5 proxy using per-connection
/// Username/Password credentials (`IsolateSOCKSAuth`) and `ATYP=0x03` remote DNS
/// so neither DNS nor circuit identity leaks across requests.
async fn dial_socks5_domain(
    socks_addr: SocketAddr,
    host: &str,
    port: u16,
    circuit_tag: Option<&str>,
) -> io::Result<TcpStream> {
    let host_bytes = host.as_bytes();
    if host_bytes.is_empty() || host_bytes.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SOCKS5 hostname length",
        ));
    }

    let mut stream = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(socks_addr))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Tor SOCKS5 connect timeout"))??;

    // Greeting: VER=5, NMETHODS=1, METHOD=0x02 (RFC 1929 Username/Password for IsolateSOCKSAuth).
    stream.write_all(&[0x05, 0x01, 0x02]).await?;
    let mut method_resp = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(15), stream.read_exact(&mut method_resp))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Tor SOCKS5 greeting timeout"))??;
    if method_resp != [0x05, 0x02] {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Tor SOCKS5 proxy rejected IsolateSOCKSAuth authentication method",
        ));
    }

    // RFC 1929 subnegotiation: VER=1, ULEN, UNAME, PLEN, PASSWD.
    let (user, pass) = isolation_credentials(circuit_tag);
    let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
    auth_req.push(0x01);
    auth_req.push(user.len() as u8);
    auth_req.extend_from_slice(user.as_bytes());
    auth_req.push(pass.len() as u8);
    auth_req.extend_from_slice(pass.as_bytes());
    stream.write_all(&auth_req).await?;

    let mut auth_resp = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(15), stream.read_exact(&mut auth_resp))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Tor SOCKS5 auth timeout"))??;
    if auth_resp != [0x01, 0x00] {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Tor SOCKS5 proxy rejected isolation credentials",
        ));
    }

    // Request: VER=5, CMD=1 (CONNECT), RSV=0, ATYP=3 (DOMAINNAME), LEN, HOST, PORT(BE).
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;

    let mut hdr = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(30), stream.read_exact(&mut hdr))
        .await
        .map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "Tor SOCKS5 connect reply timeout")
        })??;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("Tor SOCKS5 connect failed (code 0x{:02x})", hdr[1]),
        ));
    }
    let drain_len = match hdr[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            (len[0] as usize) + 2
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid SOCKS5 bound address type",
            ));
        }
    };
    let mut discard = vec![0u8; drain_len];
    stream.read_exact(&mut discard).await?;
    Ok(stream)
}

// ---------------------------------------------------------------------------
// 30-Second Sequence-Number-Guarded Clipboard Auto-Clear
// ---------------------------------------------------------------------------

/// Seam over system clipboard so 30s auto-clear and sequence-number protection
/// are unit-testable without mutating the developer's OS clipboard.
pub trait ClipboardBacking: Send + Sync {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String>;
    fn current_marker(&self) -> u64;
    fn clear(&self) -> Result<(), String>;
}

/// Platform clipboard adapter.
/// - On Windows: calls Win32 `OpenClipboard`/`EmptyClipboard`/`SetClipboardData`
///   with `CF_UNICODETEXT` plus `ExcludeClipboardContentFromMonitorProcessing`
///   and `CanIncludeInClipboardHistory` (DWORD 0) for sensitive writes, and reads
///   `GetClipboardSequenceNumber()`.
/// - On non-Windows (macOS dev/CI): uses Tauri's clipboard plugin and tracks a
///   SHA-256 fingerprint of clipboard content so clearing never wipes an
///   unrelated later copy.
pub struct SystemClipboardBacking {
    #[cfg(not(windows))]
    app: AppHandle,
}

impl SystemClipboardBacking {
    pub fn new(#[allow(unused_variables)] app: AppHandle) -> Self {
        Self {
            #[cfg(not(windows))]
            app,
        }
    }
}

#[cfg(windows)]
mod win32_clipboard {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{copy_nonoverlapping, null_mut};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    const CF_UNICODETEXT_FMT: u32 = 13;

    fn wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    unsafe fn set_global_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if hmem.is_null() {
            return Err("GlobalAlloc failed for clipboard".to_string());
        }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe {
                GlobalFree(hmem);
            }
            return Err("GlobalLock failed for clipboard".to_string());
        }
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            GlobalUnlock(hmem);
        }
        let res = unsafe { SetClipboardData(format, hmem) };
        if res.is_null() {
            unsafe {
                GlobalFree(hmem);
            }
            return Err("SetClipboardData failed".to_string());
        }
        Ok(())
    }

    pub fn sequence_number() -> u64 {
        unsafe { u64::from(GetClipboardSequenceNumber()) }
    }

    pub fn write_text(text: &str, sensitive: bool) -> Result<u64, String> {
        let wide = wide_nul(text);
        let byte_len = wide.len() * std::mem::size_of::<u16>();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), byte_len) };

        let opened = unsafe { OpenClipboard(null_mut()) };
        if opened == 0 {
            return Err("Could not open Windows clipboard".to_string());
        }

        let result = (|| -> Result<(), String> {
            if unsafe { EmptyClipboard() } == 0 {
                return Err("Could not empty Windows clipboard".to_string());
            }
            unsafe { set_global_bytes(CF_UNICODETEXT_FMT, bytes)? };
            if sensitive {
                let zero_dword = 0u32.to_ne_bytes();
                for name in [
                    "ExcludeClipboardContentFromMonitorProcessing",
                    "CanIncludeInClipboardHistory",
                    "CanUploadToCloudClipboard",
                ] {
                    let wname = wide_nul(name);
                    let fmt = unsafe { RegisterClipboardFormatW(wname.as_ptr()) };
                    if fmt != 0 {
                        let _ = unsafe { set_global_bytes(fmt, &zero_dword) };
                    }
                }
            }
            Ok(())
        })();

        unsafe {
            CloseClipboard();
        }
        result?;
        Ok(sequence_number())
    }

    pub fn clear() -> Result<(), String> {
        let opened = unsafe { OpenClipboard(null_mut()) };
        if opened == 0 {
            return Err("Could not open Windows clipboard".to_string());
        }
        let ok = unsafe { EmptyClipboard() } != 0;
        unsafe {
            CloseClipboard();
        }
        if ok {
            Ok(())
        } else {
            Err("Could not clear Windows clipboard".to_string())
        }
    }
}

#[cfg(not(windows))]
fn hash_marker(text: &str) -> u64 {
    let digest = Sha256::digest(text.as_bytes());
    u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

impl ClipboardBacking for SystemClipboardBacking {
    fn write_secret(&self, text: &str, sensitive: bool) -> Result<u64, String> {
        #[cfg(windows)]
        {
            win32_clipboard::write_text(text, sensitive)
        }
        #[cfg(not(windows))]
        {
            let _ = sensitive;
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app
                .clipboard()
                .write_text(text.to_string())
                .map_err(|e| e.to_string())?;
            Ok(hash_marker(text))
        }
    }

    fn current_marker(&self) -> u64 {
        #[cfg(windows)]
        {
            win32_clipboard::sequence_number()
        }
        #[cfg(not(windows))]
        {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app
                .clipboard()
                .read_text()
                .map(|t| hash_marker(&t))
                .unwrap_or(0)
        }
    }

    fn clear(&self) -> Result<(), String> {
        #[cfg(windows)]
        {
            win32_clipboard::clear()
        }
        #[cfg(not(windows))]
        {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            self.app.clipboard().clear().map_err(|e| e.to_string())
        }
    }
}

struct TrackedClipboardCopy {
    generation: u64,
    marker: u64,
}

/// Manages 30-second sequence-number-guarded clipboard auto-clear for shielded
/// wallet recovery phrases, viewing keys, and addresses.
pub struct ShieldedClipboardGuard {
    backing: Arc<dyn ClipboardBacking>,
    clear_delay: Duration,
    generation: AtomicU64,
    tracked: Mutex<Option<TrackedClipboardCopy>>,
}

impl ShieldedClipboardGuard {
    pub fn new(backing: Arc<dyn ClipboardBacking>, clear_delay: Duration) -> Self {
        Self {
            backing,
            clear_delay,
            generation: AtomicU64::new(0),
            tracked: Mutex::new(None),
        }
    }

    /// Copies `text` to the clipboard and schedules automatic removal after
    /// `clear_delay` (30 seconds in production) if nothing else overwrote it.
    pub fn copy_with_auto_clear(
        self: &Arc<Self>,
        text: &str,
        sensitive: bool,
    ) -> Result<u64, AppError> {
        let marker = self
            .backing
            .write_secret(text, sensitive)
            .map_err(AppError::Runtime)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut guard) = self.tracked.lock() {
            *guard = Some(TrackedClipboardCopy { generation, marker });
        }

        let this = Arc::clone(self);
        let delay = self.clear_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            this.clear_if_generation_and_marker_match(generation);
        });
        Ok(self.clear_delay.as_secs())
    }

    /// Clears immediately if and only if the clipboard still holds the last
    /// value written by Shielded Wallet.
    pub fn clear_now_if_owned(&self) -> bool {
        let tracked = self.tracked.lock().ok().and_then(|mut g| g.take());
        let Some(entry) = tracked else {
            return false;
        };
        if self.backing.current_marker() == entry.marker {
            let _ = self.backing.clear();
            return true;
        }
        false
    }

    fn clear_if_generation_and_marker_match(&self, expected_gen: u64) {
        let entry = {
            let Ok(mut guard) = self.tracked.lock() else {
                return;
            };
            match guard.as_ref() {
                Some(current) if current.generation == expected_gen => guard.take(),
                _ => return,
            }
        };
        if let Some(entry) = entry
            && self.backing.current_marker() == entry.marker
        {
            let _ = self.backing.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// Shared JSON-RPC Protocol Types (`wallet/engine/src/protocol.rs` + Phase 2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ShieldedAction {
    Deposit {
        token: Option<String>,
        amount: String,
    },
    Send {
        token: Option<String>,
        amount: String,
        to: String,
    },
    Withdraw {
        token: Option<String>,
        amount: String,
        to: String,
    },
}

impl ShieldedAction {
    /// Matches actions using case-insensitive address equality, mirroring
    /// `ShieldedWalletValues.swift:177-180`.
    pub fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Deposit {
                    token: t1,
                    amount: a1,
                },
                Self::Deposit {
                    token: t2,
                    amount: a2,
                },
            ) => a1 == a2 && opt_eq_ignore_case(t1.as_deref(), t2.as_deref()),
            (
                Self::Send {
                    token: t1,
                    amount: a1,
                    to: to1,
                },
                Self::Send {
                    token: t2,
                    amount: a2,
                    to: to2,
                },
            )
            | (
                Self::Withdraw {
                    token: t1,
                    amount: a1,
                    to: to1,
                },
                Self::Withdraw {
                    token: t2,
                    amount: a2,
                    to: to2,
                },
            ) => {
                a1 == a2
                    && opt_eq_ignore_case(t1.as_deref(), t2.as_deref())
                    && to1.eq_ignore_ascii_case(to2)
            }
            _ => false,
        }
    }
}

fn opt_eq_ignore_case(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedGasDto {
    pub gas_limit: String,
    pub max_fee_per_gas: String,
    pub max_priority_fee_per_gas: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedQuoteDto {
    pub action: ShieldedAction,
    pub protocol_fee: String,
    pub arrives: String,
    pub network_fee: String,
    pub transactions: Vec<ShieldedGasDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedPrivateBalanceDto {
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    pub available: String,
    pub pending: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedPublicBalanceDto {
    pub token: Option<String>,
    pub symbol: String,
    pub decimals: u8,
    pub amount: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedSnapshotDto {
    pub block: u64,
    pub private: Vec<ShieldedPrivateBalanceDto>,
    pub public: Vec<ShieldedPublicBalanceDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedOpenedDto {
    #[serde(rename = "walletID", alias = "walletId")]
    pub wallet_id: String,
    pub private_address: String,
    pub public_address: Option<String>,
    pub can_send: bool,
    pub snapshot: Option<ShieldedSnapshotDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedSentDto {
    pub transactions: Vec<String>,
    pub snapshot: ShieldedSnapshotDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedWalletStatusDto {
    pub dev_enabled: bool,
    pub has_wallet: bool,
    pub network: ShieldedWalletNetwork,
    pub transport_mode: TransportModeDto,
    pub tor_socks_addr: Option<String>,
    pub is_open: bool,
    pub opened: Option<ShieldedOpenedDto>,
    pub snapshot: Option<ShieldedSnapshotDto>,
    pub saved_at: Option<String>,
    pub sidecar_present: bool,
    pub sidecar_verified: bool,
    pub sidecar_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShieldedProgressEventDto {
    Block { block: u64, target: u64 },
    Step { step: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedQuoteHandleDto {
    pub quote_id: String,
    pub quote: ShieldedQuoteDto,
}

// --- Phase 2 Typed Views (`pool_stats`, `notes_and_utxos`, `activity_history`) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase2DataStatus {
    Available,
    Empty,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolBucketDto {
    #[serde(default)]
    pub token: Option<String>,
    pub symbol: String,
    pub label: String,
    #[serde(alias = "amount_units")]
    pub amount_units: String,
    pub decimals: u8,
    #[serde(default, alias = "deposit_count")]
    pub deposit_count: u64,
    #[serde(default, alias = "withdraw_count")]
    pub withdraw_count: u64,
    #[serde(default, alias = "recent_24h_count")]
    pub recent_24h_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub network: String,
    pub as_of_block: Option<u64>,
    pub updated_at: Option<String>,
    pub is_stale: bool,
    pub stale_reason: Option<String>,
    pub buckets: Vec<PoolBucketDto>,
    pub total_shielded_events: u64,
    pub disclaimer: String,
}

fn default_decimals_for_symbol(symbol: &str) -> u8 {
    match symbol.trim().to_ascii_uppercase().as_str() {
        "USDC" | "USDT" | "USDC.E" => 6,
        "WBTC" => 8,
        _ => 18,
    }
}

/// Converts a decimal token string (e.g. `"0.1"` with `decimals = 18`) into base integer units.
fn decimal_to_units(decimal: &str, decimals: u8) -> String {
    let trimmed = decimal.trim().trim_start_matches('+');
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return "0".to_string();
    }
    let (whole_raw, frac_raw) = match trimmed.split_once('.') {
        Some((w, f)) => (w, f),
        None => (trimmed, ""),
    };
    let whole_digits: String = whole_raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let frac_digits: String = frac_raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let dec = usize::from(decimals);
    let mut padded_frac = String::with_capacity(dec);
    for ch in frac_digits.chars().take(dec) {
        padded_frac.push(ch);
    }
    while padded_frac.len() < dec {
        padded_frac.push('0');
    }
    let combined = format!(
        "{}{}",
        if whole_digits.is_empty() {
            "0"
        } else {
            whole_digits.as_str()
        },
        padded_frac
    );
    let stripped = combined.trim_start_matches('0');
    if stripped.is_empty() {
        "0".to_string()
    } else {
        stripped.to_string()
    }
}

fn unix_to_rfc3339(ts: i64) -> Option<String> {
    if ts <= 0 {
        return None;
    }
    chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnginePoolBucket {
    #[serde(default)]
    token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")]
    symbol: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")]
    amount_units: Option<String>,
    #[serde(default, alias = "bucketAmountDecimal", alias = "bucket_amount_decimal")]
    bucket_amount_decimal: Option<String>,
    #[serde(default)]
    decimals: Option<u8>,
    #[serde(default, alias = "depositCount", alias = "deposit_count")]
    deposit_count: i64,
    #[serde(
        default,
        alias = "withdrawCount",
        alias = "withdraw_count",
        alias = "exitCount",
        alias = "exit_count"
    )]
    withdraw_count: i64,
    #[serde(default, alias = "recent24hCount", alias = "recent_24h_count")]
    recent_24h_count: i64,
}

impl EnginePoolBucket {
    fn into_dto(self) -> PoolBucketDto {
        let symbol = self
            .symbol
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ETH".to_string());
        let decimals = self
            .decimals
            .unwrap_or_else(|| default_decimals_for_symbol(&symbol));
        let amount_units = self.amount_units.unwrap_or_else(|| {
            decimal_to_units(self.bucket_amount_decimal.as_deref().unwrap_or("0"), decimals)
        });
        let label = self.label.unwrap_or_else(|| {
            let disp = self.bucket_amount_decimal.as_deref().unwrap_or("0");
            format!("{disp} {symbol}")
        });
        PoolBucketDto {
            token: self.token,
            symbol,
            label,
            amount_units,
            decimals,
            deposit_count: u64::try_from(self.deposit_count).unwrap_or(0),
            withdraw_count: u64::try_from(self.withdraw_count).unwrap_or(0),
            recent_24h_count: u64::try_from(self.recent_24h_count).unwrap_or(0),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnginePoolStatsPayload {
    #[serde(default, alias = "as_of_block")]
    as_of_block: Option<u64>,
    #[serde(default, alias = "updated_at")]
    updated_at: Option<String>,
    #[serde(default, alias = "as_of_unix")]
    as_of_unix: Option<i64>,
    #[serde(default, alias = "stale_after_seconds")]
    stale_after_seconds: Option<i32>,
    #[serde(default, alias = "is_stale")]
    is_stale: Option<bool>,
    #[serde(default, alias = "stale_reason")]
    stale_reason: Option<String>,
    #[serde(default)]
    buckets: Vec<EnginePoolBucket>,
    #[serde(default, alias = "total_shielded_events")]
    total_shielded_events: Option<u64>,
    #[serde(default)]
    disclaimer: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteLockState {
    #[serde(alias = "spendable")]
    Spendable,
    #[serde(alias = "poi_standby", alias = "poiStandby")]
    PoiStandby,
    #[serde(alias = "in_flight_broadcast", alias = "inFlightBroadcast")]
    InFlightBroadcast,
    #[serde(alias = "unconfirmed_block", alias = "unconfirmedBlock")]
    UnconfirmedBlock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedNoteDto {
    pub id: String,
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    #[serde(alias = "amount_units")]
    pub amount_units: String,
    #[serde(alias = "lock_state")]
    pub lock_state: NoteLockState,
    #[serde(alias = "lock_reason")]
    pub lock_reason: String,
    #[serde(default, alias = "unlocks_at")]
    pub unlocks_at: Option<String>,
    #[serde(default, alias = "block_number")]
    pub block_number: Option<u64>,
    #[serde(default, alias = "commitment_short")]
    pub commitment_short: Option<String>,
    #[serde(default, alias = "tx_hash")]
    pub tx_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesAndUtxosResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub as_of_block: Option<u64>,
    pub notes: Vec<ShieldedNoteDto>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum EngineTaggedLockReason {
    Spendable,
    #[serde(rename_all = "camelCase")]
    PoiStandby {
        #[serde(default, alias = "remaining_seconds")]
        remaining_seconds: i32,
        #[serde(default, alias = "standby_ends_at_unix")]
        standby_ends_at_unix: i64,
    },
    #[serde(rename_all = "camelCase")]
    InFlightBroadcast {
        #[serde(default, alias = "tx_ref")]
        tx_ref: String,
    },
    #[serde(rename_all = "camelCase")]
    UnconfirmedBlock {
        #[serde(default)]
        confirmations: i32,
        #[serde(default)]
        required: i32,
    },
    Spent,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum EngineLockReasonField {
    LegacyText(String),
    Tagged(EngineTaggedLockReason),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineNoteRecord {
    id: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")]
    symbol: Option<String>,
    #[serde(default)]
    decimals: Option<u8>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")]
    amount_units: Option<String>,
    #[serde(default, alias = "amountDecimal", alias = "amount_decimal")]
    amount_decimal: Option<String>,
    #[serde(default, alias = "lockState", alias = "lock_state")]
    lock_state: Option<NoteLockState>,
    #[serde(default, alias = "lockReason", alias = "lock_reason")]
    lock_reason: Option<EngineLockReasonField>,
    #[serde(default, alias = "unlocksAt", alias = "unlocks_at")]
    unlocks_at: Option<String>,
    #[serde(default, alias = "blockNumber", alias = "block_number")]
    block_number: Option<u64>,
    #[serde(
        default,
        alias = "commitmentShort",
        alias = "commitment_short",
        alias = "commitmentPrefix",
        alias = "commitment_prefix"
    )]
    commitment_short: Option<String>,
    #[serde(default, alias = "txHash", alias = "tx_hash")]
    tx_hash: Option<String>,
}

impl EngineNoteRecord {
    /// Converts a `protocol.rs::NoteRecord` or legacy note JSON into `ShieldedNoteDto`,
    /// returning `None` for already-`Spent` notes so only active UTXOs appear in the drawer.
    fn into_dto(self) -> Option<ShieldedNoteDto> {
        let symbol = self
            .symbol
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ETH".to_string());
        let decimals = self
            .decimals
            .unwrap_or_else(|| default_decimals_for_symbol(&symbol));
        let amount_units = self.amount_units.unwrap_or_else(|| {
            decimal_to_units(self.amount_decimal.as_deref().unwrap_or("0"), decimals)
        });
        let mut unlocks_at = self.unlocks_at;
        let mut tx_hash = self.tx_hash;
        let (lock_state, lock_reason) = match self.lock_reason {
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::Spent)) => return None,
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::Spendable)) => (
                NoteLockState::Spendable,
                "Cleared Private Proof of Innocence standby and ready to spend.".to_string(),
            ),
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::PoiStandby {
                remaining_seconds,
                standby_ends_at_unix,
            })) => {
                if unlocks_at.is_none() {
                    unlocks_at = unix_to_rfc3339(standby_ends_at_unix);
                }
                let mins = (remaining_seconds.max(0) + 59) / 60;
                (
                    NoteLockState::PoiStandby,
                    format!(
                        "Waiting for Private Proof of Innocence standby window ({mins} min remaining)."
                    ),
                )
            }
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::InFlightBroadcast {
                tx_ref,
            })) => {
                if tx_hash.is_none() && !tx_ref.trim().is_empty() {
                    tx_hash = Some(tx_ref);
                }
                (
                    NoteLockState::InFlightBroadcast,
                    "Broadcast in flight; awaiting inclusion on-chain.".to_string(),
                )
            }
            Some(EngineLockReasonField::Tagged(EngineTaggedLockReason::UnconfirmedBlock {
                confirmations,
                required,
            })) => (
                NoteLockState::UnconfirmedBlock,
                format!("Awaiting block confirmations ({confirmations}/{required})."),
            ),
            Some(EngineLockReasonField::LegacyText(text)) => (
                self.lock_state.unwrap_or(NoteLockState::Spendable),
                text,
            ),
            None => (
                self.lock_state.unwrap_or(NoteLockState::Spendable),
                "Spendable".to_string(),
            ),
        };
        Some(ShieldedNoteDto {
            id: self.id,
            token: self.token.unwrap_or_else(|| symbol.clone()),
            symbol,
            decimals,
            amount_units,
            lock_state,
            lock_reason,
            unlocks_at,
            block_number: self.block_number,
            commitment_short: self.commitment_short,
            tx_hash,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineNotesPayload {
    #[serde(default, alias = "as_of_block")]
    as_of_block: Option<u64>,
    #[serde(default)]
    notes: Vec<EngineNoteRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedActivityEntryDto {
    pub id: String,
    pub timestamp: String,
    pub kind: String,
    #[serde(default)]
    pub token: Option<String>,
    pub symbol: String,
    pub decimals: u8,
    #[serde(alias = "amount_units")]
    pub amount_units: String,
    #[serde(default, alias = "fee_units")]
    pub fee_units: Option<String>,
    #[serde(default)]
    pub counterparty: Option<String>,
    #[serde(default, alias = "tx_hash")]
    pub tx_hash: Option<String>,
    #[serde(default, alias = "block_number")]
    pub block_number: Option<u64>,
    pub status: String,
    #[serde(default)]
    pub memo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityHistoryResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub entries: Vec<ShieldedActivityEntryDto>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineActivityEntry {
    id: String,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default, alias = "timestampUnix", alias = "timestamp_unix")]
    timestamp_unix: Option<i64>,
    kind: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default, alias = "tokenSymbol", alias = "token_symbol")]
    symbol: Option<String>,
    #[serde(default)]
    decimals: Option<u8>,
    #[serde(default, alias = "amountUnits", alias = "amount_units")]
    amount_units: Option<String>,
    #[serde(default, alias = "amountDecimal", alias = "amount_decimal")]
    amount_decimal: Option<String>,
    #[serde(default, alias = "feeUnits", alias = "fee_units")]
    fee_units: Option<String>,
    #[serde(default, alias = "feeDecimal", alias = "fee_decimal")]
    fee_decimal: Option<String>,
    #[serde(default, alias = "counterpartyLabel", alias = "counterparty_label")]
    counterparty: Option<String>,
    #[serde(default, alias = "txHash", alias = "tx_hash")]
    tx_hash: Option<String>,
    #[serde(default, alias = "blockNumber", alias = "block_number")]
    block_number: Option<u64>,
    status: String,
    #[serde(default)]
    memo: Option<String>,
    #[serde(default, alias = "broadcastMode", alias = "broadcast_mode")]
    broadcast_mode: Option<String>,
}

impl EngineActivityEntry {
    fn into_dto(self) -> ShieldedActivityEntryDto {
        let symbol = self
            .symbol
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ETH".to_string());
        let decimals = self
            .decimals
            .unwrap_or_else(|| default_decimals_for_symbol(&symbol));
        let amount_units = self.amount_units.unwrap_or_else(|| {
            decimal_to_units(self.amount_decimal.as_deref().unwrap_or("0"), decimals)
        });
        let fee_units = self.fee_units.or_else(|| {
            self.fee_decimal
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|d| decimal_to_units(d, decimals))
        });
        let timestamp = self
            .timestamp
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.timestamp_unix.and_then(unix_to_rfc3339))
            .unwrap_or_default();
        let counterparty = self.counterparty.filter(|s| !s.trim().is_empty());
        let tx_hash = self.tx_hash.filter(|s| !s.trim().is_empty());
        let memo = self.memo.or_else(|| {
            self.broadcast_mode
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!("Broadcast: {m}"))
        });
        ShieldedActivityEntryDto {
            id: self.id,
            timestamp,
            kind: self.kind,
            token: self.token,
            symbol,
            decimals,
            amount_units,
            fee_units,
            counterparty,
            tx_hash,
            block_number: self.block_number,
            status: self.status,
            memo,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineActivityPayload {
    #[serde(default)]
    entries: Vec<EngineActivityEntry>,
}

// ---------------------------------------------------------------------------
// Engine Transport Seam (Sandboxed Child Process + Testable Mock)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct EngineFailure {
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for EngineFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

pub enum EngineCallError {
    Failure(EngineFailure),
    Transport(String),
}

impl From<EngineCallError> for AppError {
    fn from(value: EngineCallError) -> Self {
        match value {
            EngineCallError::Failure(f) => AppError::Runtime(f.message),
            EngineCallError::Transport(msg) => AppError::Runtime(msg),
        }
    }
}

pub type ProgressSink = dyn Fn(ShieldedProgressEventDto) + Send + Sync;

/// Seam over the `cloak-wallet` line-delimited JSON-RPC process so unit tests
/// exercise exact protocol framing and Phase 2 graceful fallbacks cleanly.
pub trait WalletEngineTransport: Send {
    fn request(
        &mut self,
        request_line: Zeroizing<Vec<u8>>,
        on_progress: Option<&ProgressSink>,
    ) -> Result<Value, EngineCallError>;
    fn is_alive(&mut self) -> bool;
    fn stop(&mut self);
    fn child_pid(&self) -> Option<u32> {
        None
    }
    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> {
        None
    }
}

/// Reserves a free ephemeral loopback port for `cloak-wallet`'s local ZK artifact server.
fn reserve_loopback_artifact_port() -> Result<u16, AppError> {
    let listener = std::net::TcpListener::bind(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        0,
    ))
    .map_err(|_| {
        AppError::Runtime("Cloak couldn’t reserve a loopback artifact port for the wallet.".into())
    })?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|_| AppError::Runtime("Could not read loopback artifact port.".into()))
}

/// Builds the proxy/no-proxy environment variables passed to `cloak-wallet`.
/// Matches macOS `ShieldedWalletEngine.swift:64-83`:
/// - Sets `HTTPS_PROXY` only (never `ALL_PROXY`, which breaks internal loopback artifact fetches).
/// - Sets `CLOAK_WALLET_ARTIFACT_PORT` to an ephemeral loopback port.
/// - Sets both `CLOAK_WALLET_NO_PROXY` and `NO_PROXY` to exact `127.0.0.1:<port>,localhost:<port>`
///   entries for `test_chain_port` (if any) and `artifact_port`.
fn build_sidecar_proxy_env(
    tunnel_port: Option<u16>,
    test_chain_port: Option<u16>,
    artifact_port: u16,
) -> Vec<(&'static str, String)> {
    let mut env = Vec::with_capacity(5);
    let mut bypass = Vec::with_capacity(4);
    if let Some(port) = test_chain_port {
        bypass.push(format!("127.0.0.1:{port}"));
        bypass.push(format!("localhost:{port}"));
    }
    bypass.push(format!("127.0.0.1:{artifact_port}"));
    bypass.push(format!("localhost:{artifact_port}"));
    let no_proxy = bypass.join(",");

    env.push(("CLOAK_WALLET_ARTIFACT_PORT", artifact_port.to_string()));
    env.push(("CLOAK_WALLET_NO_PROXY", no_proxy.clone()));
    env.push(("NO_PROXY", no_proxy));

    if let Some(port) = tunnel_port {
        env.push(("HTTPS_PROXY", format!("http://127.0.0.1:{port}")));
    } else {
        // Point proxy at discard port 9 so offline mode fails closed even
        // if a library unexpectedly tries to read proxy config.
        env.push(("HTTPS_PROXY", "http://127.0.0.1:9".to_string()));
        env.push(("HTTP_PROXY", "http://127.0.0.1:9".to_string()));
    }
    env
}

/// Sandboxed `cloak-wallet` child process transport.
/// - Cleared environment (`env_clear()`), zero secrets in argv/env.
/// - Attached to Windows `ProcessJobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
/// - All secrets travel exclusively over stdin pipe inside `Zeroizing<Vec<u8>>`.
pub struct ChildWalletTransport {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    _job: ProcessJobObject,
    tunnel: Option<ShieldedWalletTunnel>,
}

impl ChildWalletTransport {
    pub fn spawn(
        verified: &VerifiedSidecar,
        tunnel: Option<ShieldedWalletTunnel>,
        test_chain_port: Option<u16>,
    ) -> Result<Self, AppError> {
        let artifact_port = reserve_loopback_artifact_port()?;
        let mut cmd = Command::new(&verified.path);
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cloak_core::configure_child_death_signal(&mut cmd);

        // Pass strictly minimal OS runtime vars (never secrets or user env).
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
            if let Ok(sysroot) = std::env::var("SYSTEMROOT") {
                cmd.env("SYSTEMROOT", sysroot);
            }
        }

        for (key, value) in build_sidecar_proxy_env(
            tunnel.as_ref().map(|t| t.port()),
            test_chain_port,
            artifact_port,
        ) {
            cmd.env(key, value);
        }

        let mut child = cmd
            .spawn()
            .map_err(|_| AppError::Runtime("The wallet engine couldn’t start.".to_string()))?;

        // Attach child to Windows Kill-On-Close Job Object immediately.
        let job = match ProcessJobObject::attach_pid(child.id()) {
            Ok(j) => j,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::Runtime(
                    "Cloak couldn’t isolate the wallet engine process.".to_string(),
                ));
            }
        };

        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            AppError::Runtime("The wallet engine couldn’t open stdin.".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            AppError::Runtime("The wallet engine couldn’t open stdout.".to_string())
        })?;

        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            _job: job,
            tunnel,
        })
    }
}

impl WalletEngineTransport for ChildWalletTransport {
    fn request(
        &mut self,
        request_line: Zeroizing<Vec<u8>>,
        on_progress: Option<&ProgressSink>,
    ) -> Result<Value, EngineCallError> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(EngineCallError::Transport(
                "The wallet stopped unexpectedly. Try again.".to_string(),
            ));
        };
        if stdin.write_all(&request_line).is_err()
            || stdin.write_all(b"\n").is_err()
            || stdin.flush().is_err()
        {
            self.stop();
            return Err(EngineCallError::Transport(
                "The wallet stopped unexpectedly. Try again.".to_string(),
            ));
        }
        drop(request_line);

        let mut line_buf = Zeroizing::new(Vec::<u8>::new());
        loop {
            line_buf.clear();
            let read_res = self.stdout.read_until(b'\n', &mut line_buf);
            match read_res {
                Ok(0) => {
                    self.stop();
                    return Err(EngineCallError::Transport(
                        "The wallet stopped unexpectedly. Try again.".to_string(),
                    ));
                }
                Err(_) => {
                    self.stop();
                    return Err(EngineCallError::Transport(
                        "The wallet stopped unexpectedly. Try again.".to_string(),
                    ));
                }
                Ok(_) => {
                    while matches!(line_buf.last(), Some(b'\n' | b'\r')) {
                        line_buf.pop();
                    }
                    let parsed = parse_engine_line(&line_buf);
                    line_buf.clear();
                    match parsed {
                        Ok(EngineLine::Progress(progress)) => {
                            if let Some(sink) = on_progress {
                                sink(progress);
                            }
                        }
                        Ok(EngineLine::Ok(val)) => return Ok(val),
                        Ok(EngineLine::Error(failure)) => {
                            return Err(EngineCallError::Failure(failure));
                        }
                        Err(msg) => {
                            self.stop();
                            return Err(EngineCallError::Transport(msg));
                        }
                    }
                }
            }
        }
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        self.stdin.take();
        if let Some(tun) = self.tunnel.take() {
            tun.stop();
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn child_pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> {
        self.tunnel.as_ref().map(|t| t.shutdown_handle())
    }
}

impl Drop for ChildWalletTransport {
    fn drop(&mut self) {
        self.stop();
    }
}

enum EngineLine {
    Progress(ShieldedProgressEventDto),
    Ok(Value),
    Error(EngineFailure),
}

/// Parses one stdout line matching `wallet/engine/src/protocol.rs::Line`.
fn parse_engine_line(bytes: &[u8]) -> Result<EngineLine, String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| "The wallet sent an answer Cloak couldn’t read.".to_string())?;
    let Some(map) = value.as_object() else {
        return Err("The wallet sent an answer Cloak couldn’t read.".to_string());
    };
    if map.len() != 1 {
        return Err("The wallet sent an answer Cloak couldn’t read.".to_string());
    }
    if let Some(progress_val) = map.get("progress") {
        if let (Some(block), Some(target)) = (
            progress_val.get("block").and_then(Value::as_u64),
            progress_val.get("target").and_then(Value::as_u64),
        ) {
            return Ok(EngineLine::Progress(ShieldedProgressEventDto::Block {
                block,
                target,
            }));
        }
        if let Some(step) = progress_val.get("step").and_then(Value::as_str) {
            return Ok(EngineLine::Progress(ShieldedProgressEventDto::Step {
                step: step.to_string(),
            }));
        }
        return Err("The wallet sent an answer Cloak couldn’t read.".to_string());
    }
    if let Some(ok_val) = map.get("ok") {
        return Ok(EngineLine::Ok(ok_val.clone()));
    }
    if let Some(err_val) = map.get("error") {
        let code = err_val
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| "The wallet sent an answer Cloak couldn’t read.".to_string())?;
        let message = err_val
            .get("message")
            .and_then(Value::as_str)
            .ok_or_else(|| "The wallet sent an answer Cloak couldn’t read.".to_string())?;
        return Ok(EngineLine::Error(EngineFailure {
            code: code.to_string(),
            message: message.to_string(),
        }));
    }
    Err("The wallet sent an answer Cloak couldn’t read.".to_string())
}

// ---------------------------------------------------------------------------
// High-Level Engine Client (Protocol Framing + Phase 2 Graceful Fallbacks)
// ---------------------------------------------------------------------------

pub struct ShieldedEngineClient {
    transport: Box<dyn WalletEngineTransport>,
}

impl ShieldedEngineClient {
    pub fn new(transport: Box<dyn WalletEngineTransport>) -> Self {
        Self { transport }
    }

    pub fn is_alive(&mut self) -> bool {
        self.transport.is_alive()
    }

    pub fn stop(&mut self) {
        self.transport.stop();
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.transport.child_pid()
    }

    pub fn tunnel_shutdown(&self) -> Option<watch::Sender<bool>> {
        self.transport.tunnel_shutdown()
    }

    pub fn phrase(&mut self) -> Result<Zeroizing<String>, AppError> {
        let req = Zeroizing::new(br#"{"op":"phrase"}"#.to_vec());
        let ok = self.transport.request(req, None)?;
        let phrase = ok.get("phrase").and_then(Value::as_str).ok_or_else(|| {
            AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into())
        })?;
        Ok(Zeroizing::new(phrase.to_string()))
    }

    pub fn open(
        &mut self,
        secret_json_bytes: &[u8],
        network_json: &Value,
        state_directory: &Path,
    ) -> Result<ShieldedOpenedDto, AppError> {
        // Construct JSON line directly from raw secret bytes so secrets are never
        // copied through extra serde Value trees, and zeroize the request buffer.
        let network_str = serde_json::to_string(network_json)
            .map_err(|_| AppError::Runtime("Could not serialize network config.".into()))?;
        let dir_str = serde_json::to_string(&state_directory.to_string_lossy().as_ref())
            .map_err(|_| AppError::Runtime("Could not serialize state directory.".into()))?;

        let mut req = Zeroizing::new(Vec::with_capacity(
            64 + secret_json_bytes.len() + network_str.len() + dir_str.len(),
        ));
        req.extend_from_slice(br#"{"op":"open","secret":"#);
        req.extend_from_slice(secret_json_bytes);
        req.extend_from_slice(br#","network":"#);
        req.extend_from_slice(network_str.as_bytes());
        req.extend_from_slice(br#","stateDirectory":"#);
        req.extend_from_slice(dir_str.as_bytes());
        req.push(b'}');

        let ok = self.transport.request(req, None)?;
        serde_json::from_value(ok)
            .map_err(|_| AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into()))
    }

    pub fn sync(
        &mut self,
        on_progress: Option<&ProgressSink>,
    ) -> Result<ShieldedSnapshotDto, AppError> {
        let req = Zeroizing::new(br#"{"op":"sync"}"#.to_vec());
        let ok = self.transport.request(req, on_progress)?;
        serde_json::from_value(ok)
            .map_err(|_| AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into()))
    }

    pub fn quote(
        &mut self,
        action: &ShieldedAction,
    ) -> Result<(ShieldedQuoteDto, Value), AppError> {
        let req_bytes = serde_json::to_vec(&json!({ "op": "quote", "action": action }))
            .map_err(|_| AppError::InvalidInput("Could not encode quote request.".into()))?;
        let raw_quote = self.transport.request(Zeroizing::new(req_bytes), None)?;
        let typed: ShieldedQuoteDto = serde_json::from_value(raw_quote.clone()).map_err(|_| {
            AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into())
        })?;
        if !typed.action.matches(action) {
            return Err(AppError::Runtime(
                "The quote didn’t match your request. Review again.".to_string(),
            ));
        }
        Ok((typed, raw_quote))
    }

    /// Sends the engine's exact raw quote JSON back untouched.
    pub fn send(
        &mut self,
        raw_quote: &Value,
        on_progress: Option<&ProgressSink>,
    ) -> Result<ShieldedSentDto, AppError> {
        let req_bytes = serde_json::to_vec(&json!({ "op": "send", "quote": raw_quote }))
            .map_err(|_| AppError::InvalidInput("Could not encode send request.".into()))?;
        let ok = self
            .transport
            .request(Zeroizing::new(req_bytes), on_progress)?;
        serde_json::from_value(ok)
            .map_err(|_| AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into()))
    }

    pub fn faucet(&mut self) -> Result<ShieldedSnapshotDto, AppError> {
        let req = Zeroizing::new(br#"{"op":"faucet"}"#.to_vec());
        let ok = self.transport.request(req, None)?;
        serde_json::from_value(ok)
            .map_err(|_| AppError::Runtime("The wallet sent an answer Cloak couldn’t read.".into()))
    }

    /// Phase 2 RPC: `poolStats` (with graceful `pool_stats` fallback & unavailable state).
    pub fn pool_stats(
        &mut self,
        network: ShieldedWalletNetwork,
    ) -> Result<PoolStatsResponseDto, AppError> {
        match self.request_phase2_op("poolStats", "pool_stats")? {
            None => Ok(PoolStatsResponseDto {
                status: Phase2DataStatus::Unavailable,
                reason: Some(
                    "This cloak-wallet build does not expose pool_stats yet. Pool anonymity buckets will appear automatically once the Phase 2 engine RPC lands."
                        .to_string(),
                ),
                network: network.as_str().to_string(),
                as_of_block: None,
                updated_at: None,
                is_stale: false,
                stale_reason: None,
                buckets: Vec::new(),
                total_shielded_events: 0,
                disclaimer: POOL_DISCLAIMER.to_string(),
            }),
            Some(val) => {
                let payload: EnginePoolStatsPayload = serde_json::from_value(val).map_err(|_| {
                    AppError::Runtime("The wallet returned unreadable pool stats.".into())
                })?;
                let buckets: Vec<PoolBucketDto> = payload
                    .buckets
                    .into_iter()
                    .map(EnginePoolBucket::into_dto)
                    .collect();
                let updated_at = payload
                    .updated_at
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| payload.as_of_unix.and_then(unix_to_rfc3339));
                let is_stale = payload.is_stale.unwrap_or_else(|| {
                    match (payload.as_of_unix, payload.stale_after_seconds) {
                        (Some(as_of), Some(stale_after)) if stale_after > 0 => {
                            chrono::Utc::now().timestamp().saturating_sub(as_of)
                                > i64::from(stale_after)
                        }
                        _ => false,
                    }
                });
                let total_shielded_events = payload.total_shielded_events.unwrap_or_else(|| {
                    buckets
                        .iter()
                        .map(|b| b.deposit_count.saturating_add(b.withdraw_count))
                        .sum()
                });
                let disclaimer = payload
                    .disclaimer
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or_else(|| POOL_DISCLAIMER.to_string());
                let status = if buckets.is_empty() {
                    Phase2DataStatus::Empty
                } else {
                    Phase2DataStatus::Available
                };
                Ok(PoolStatsResponseDto {
                    status,
                    reason: None,
                    network: network.as_str().to_string(),
                    as_of_block: payload.as_of_block,
                    updated_at,
                    is_stale,
                    stale_reason: payload.stale_reason,
                    buckets,
                    total_shielded_events,
                    disclaimer,
                })
            }
        }
    }

    /// Phase 2 RPC: `notesAndUtxos` (with graceful `notes_and_utxos` fallback & unavailable state).
    pub fn notes_and_utxos(&mut self) -> Result<NotesAndUtxosResponseDto, AppError> {
        match self.request_phase2_op("notesAndUtxos", "notes_and_utxos")? {
            None => Ok(NotesAndUtxosResponseDto {
                status: Phase2DataStatus::Unavailable,
                reason: Some(
                    "This cloak-wallet build does not expose notes_and_utxos yet. Per-note POI lock windows will appear once the Phase 2 engine RPC lands."
                        .to_string(),
                ),
                as_of_block: None,
                notes: Vec::new(),
            }),
            Some(val) => {
                let payload: EngineNotesPayload = serde_json::from_value(val).map_err(|_| {
                    AppError::Runtime("The wallet returned unreadable notes data.".into())
                })?;
                let notes: Vec<ShieldedNoteDto> = payload
                    .notes
                    .into_iter()
                    .filter_map(EngineNoteRecord::into_dto)
                    .collect();
                let status = if notes.is_empty() {
                    Phase2DataStatus::Empty
                } else {
                    Phase2DataStatus::Available
                };
                Ok(NotesAndUtxosResponseDto {
                    status,
                    reason: None,
                    as_of_block: payload.as_of_block,
                    notes,
                })
            }
        }
    }

    /// Phase 2 RPC: `activityHistory` (with graceful `activity_history` fallback & unavailable state).
    pub fn activity_history(&mut self) -> Result<ActivityHistoryResponseDto, AppError> {
        match self.request_phase2_op("activityHistory", "activity_history")? {
            None => Ok(ActivityHistoryResponseDto {
                status: Phase2DataStatus::Unavailable,
                reason: Some(
                    "This cloak-wallet build does not expose activity_history yet. Shielded timeline entries will appear once the Phase 2 engine RPC lands."
                        .to_string(),
                ),
                entries: Vec::new(),
            }),
            Some(val) => {
                let payload: EngineActivityPayload = serde_json::from_value(val).map_err(|_| {
                    AppError::Runtime("The wallet returned unreadable activity history.".into())
                })?;
                let entries: Vec<ShieldedActivityEntryDto> = payload
                    .entries
                    .into_iter()
                    .map(EngineActivityEntry::into_dto)
                    .collect();
                let status = if entries.is_empty() {
                    Phase2DataStatus::Empty
                } else {
                    Phase2DataStatus::Available
                };
                Ok(ActivityHistoryResponseDto {
                    status,
                    reason: None,
                    entries,
                })
            }
        }
    }

    fn request_phase2_op(
        &mut self,
        camel_op: &str,
        snake_op: &str,
    ) -> Result<Option<Value>, AppError> {
        for op in [camel_op, snake_op] {
            let line = Zeroizing::new(format!(r#"{{"op":"{op}"}}"#).into_bytes());
            match self.transport.request(line, None) {
                Ok(val) => return Ok(Some(val)),
                Err(EngineCallError::Failure(f))
                    if f.code == "invalid-request" || f.code == "unknown-op" =>
                {
                    continue;
                }
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }

    fn request_phase3_payload_op(
        &mut self,
        ops: &[&str],
        params: &Value,
    ) -> Result<Option<Value>, AppError> {
        for &op in ops {
            let mut body = match params.clone() {
                Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            body.insert("op".to_string(), Value::String(op.to_string()));
            let raw = serde_json::to_vec(&Value::Object(body))
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            let line = Zeroizing::new(raw);
            match self.transport.request(line, None) {
                Ok(val) => return Ok(Some(val)),
                Err(EngineCallError::Failure(f))
                    if f.code == "invalid-request" || f.code == "unknown-op" =>
                {
                    continue;
                }
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }

    /// Phase 3 RPC: `supported_chains` (with graceful fallback to canonical read-only chain table).
    pub fn supported_chains(&mut self) -> Result<SupportedChainsResponseDto, AppError> {
        match self.request_phase2_op("supportedChains", "supported_chains")? {
            None => Ok(SupportedChainsResponseDto {
                status: Phase2DataStatus::Unavailable,
                reason: Some(
                    "This cloak-wallet build does not expose supported_chains yet. Showing Cloak's canonical multi-chain capability table."
                        .to_string(),
                ),
                chains: fallback_supported_chains(),
                is_fallback_catalog: true,
            }),
            Some(val) => {
                let chains_val = val.get("chains").cloned().unwrap_or(val);
                let chains: Vec<SupportedChainInfoDto> =
                    serde_json::from_value(chains_val).map_err(|_| {
                        AppError::Runtime(
                            "The wallet returned an unreadable supported_chains payload.".into(),
                        )
                    })?;
                let status = if chains.is_empty() {
                    Phase2DataStatus::Empty
                } else {
                    Phase2DataStatus::Available
                };
                Ok(SupportedChainsResponseDto {
                    status,
                    reason: None,
                    chains,
                    is_fallback_catalog: false,
                })
            }
        }
    }

    /// Phase 3 RPC: `private_swap_quote` (`camelCase` & `snake_case`).
    pub fn private_swap_quote(
        &mut self,
        request: &PrivateSwapQuoteRequestDto,
    ) -> Result<Option<PrivateSwapQuoteDto>, AppError> {
        let params = serde_json::to_value(request).map_err(|e| AppError::Runtime(e.to_string()))?;
        match self
            .request_phase3_payload_op(&["privateSwapQuote", "private_swap_quote"], &params)?
        {
            None => Ok(None),
            Some(val) => {
                let inner = val.get("quote").cloned().unwrap_or(val);
                let quote: PrivateSwapQuoteDto = serde_json::from_value(inner).map_err(|_| {
                    AppError::Runtime(
                        "The wallet returned an unreadable private swap quote.".into(),
                    )
                })?;
                Ok(Some(quote))
            }
        }
    }

    /// Phase 3 RPC: `private_swap_execute` (`camelCase` & `snake_case`).
    pub fn private_swap_execute(
        &mut self,
        request: &PrivateSwapExecuteRequestDto,
    ) -> Result<PrivateSwapExecuteResponseDto, AppError> {
        let params = serde_json::to_value(request).map_err(|e| AppError::Runtime(e.to_string()))?;
        match self
            .request_phase3_payload_op(&["privateSwapExecute", "private_swap_execute"], &params)?
        {
            None => Err(AppError::Runtime(
                "This cloak-wallet build does not expose private_swap_execute yet.".into(),
            )),
            Some(val) => serde_json::from_value(val).map_err(|_| {
                AppError::Runtime("The wallet returned an unreadable swap execution result.".into())
            }),
        }
    }

    /// Phase 3 RPC: `private_ai_fund_quote` / `fund_private_ai_quote` aliases.
    pub fn private_ai_fund_quote(
        &mut self,
        request: &PrivateAiFundQuoteRequestDto,
    ) -> Result<Option<PrivateAiFundQuoteDto>, AppError> {
        let params = serde_json::to_value(request).map_err(|e| AppError::Runtime(e.to_string()))?;
        match self.request_phase3_payload_op(
            &[
                "privateAiFundQuote",
                "private_ai_fund_quote",
                "fundPrivateAiQuote",
                "fund_private_ai_quote",
            ],
            &params,
        )? {
            None => Ok(None),
            Some(val) => {
                let inner = val.get("quote").cloned().unwrap_or(val);
                let quote: PrivateAiFundQuoteDto = serde_json::from_value(inner).map_err(|_| {
                    AppError::Runtime(
                        "The wallet returned an unreadable Private AI funding quote.".into(),
                    )
                })?;
                Ok(Some(quote))
            }
        }
    }

    /// Phase 3 RPC: `private_ai_fund_execute` / `fund_private_ai_execute` aliases.
    pub fn private_ai_fund_execute(
        &mut self,
        request: &PrivateAiFundExecuteRequestDto,
    ) -> Result<PrivateAiFundExecuteResponseDto, AppError> {
        let params = serde_json::to_value(request).map_err(|e| AppError::Runtime(e.to_string()))?;
        match self.request_phase3_payload_op(
            &[
                "privateAiFundExecute",
                "private_ai_fund_execute",
                "fundPrivateAiExecute",
                "fund_private_ai_execute",
            ],
            &params,
        )? {
            None => Err(AppError::Runtime(
                "This cloak-wallet build does not expose private_ai_fund_execute yet.".into(),
            )),
            Some(val) => serde_json::from_value(val).map_err(|_| {
                AppError::Runtime(
                    "The wallet returned an unreadable Private AI funding receipt.".into(),
                )
            }),
        }
    }

    /// Phase 4B/4C RPC: `hardwareDevices` / `hardware_devices`.
    /// Returns `Ok(None)` gracefully when running against an older engine binary.
    pub fn hardware_devices(
        &mut self,
        account_index: u32,
    ) -> Result<Option<HardwareDevicesResponseDto>, AppError> {
        let params = json!({ "accountIndex": account_index });
        match self.request_phase3_payload_op(&["hardwareDevices", "hardware_devices"], &params)? {
            None => Ok(None),
            Some(val) => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct EngineHardwareDevicesPayload {
                    #[serde(default = "default_hw_true", alias = "usb_only")]
                    usb_only: bool,
                    #[serde(default = "default_hw_true", alias = "bluetooth_blocked")]
                    bluetooth_blocked: bool,
                    #[serde(default, alias = "custody_model")]
                    custody_model: Option<String>,
                    #[serde(default, alias = "challenge_message")]
                    challenge_message: Option<String>,
                    #[serde(default, alias = "derivation_path")]
                    derivation_path: Option<String>,
                    #[serde(default, alias = "minimum_versions")]
                    minimum_versions: Option<HardwareMinimumVersionsDto>,
                    #[serde(default)]
                    devices: Vec<HardwareDeviceDto>,
                    #[serde(default, alias = "disclosure_summary")]
                    disclosure_summary: Option<String>,
                }
                fn default_hw_true() -> bool {
                    true
                }

                let parsed: EngineHardwareDevicesPayload =
                    serde_json::from_value(val).map_err(|_| {
                        AppError::Runtime(
                            "The wallet returned an unreadable hardwareDevices payload.".into(),
                        )
                    })?;
                let status = if parsed.devices.is_empty() {
                    "empty"
                } else {
                    "available"
                };
                Ok(Some(HardwareDevicesResponseDto {
                    status: status.to_string(),
                    reason: None,
                    engine_supported: true,
                    usb_only: parsed.usb_only,
                    bluetooth_blocked: parsed.bluetooth_blocked,
                    custody_model: parsed
                        .custody_model
                        .unwrap_or_else(|| HW_CUSTODY_MODEL.to_string()),
                    challenge_message: parsed
                        .challenge_message
                        .unwrap_or_else(|| hardware_challenge_message(account_index)),
                    derivation_path: parsed
                        .derivation_path
                        .unwrap_or_else(|| hardware_derivation_path(account_index)),
                    minimum_versions: parsed.minimum_versions.unwrap_or_default(),
                    devices: parsed.devices,
                    disclosure_summary: parsed
                        .disclosure_summary
                        .unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.to_string()),
                    active_custody: None,
                }))
            }
        }
    }

    /// Phase 4B/4C RPC: `hardwareDeriveWallet` / `hardware_derive_wallet` (+ `hardwareDeriveSeed` aliases).
    /// Serializes signature material inside a `Zeroizing<Vec<u8>>` buffer over stdin only.
    pub fn hardware_derive_wallet(
        &mut self,
        request: &HardwareDeriveRequestDto,
    ) -> Result<Option<EngineHardwareDeriveReply>, AppError> {
        let ops = [
            "hardwareDeriveWallet",
            "hardware_derive_wallet",
            "hardwareDeriveSeed",
            "hardware_derive_seed",
        ];
        for op in ops {
            let mut body = serde_json::Map::new();
            body.insert("op".to_string(), Value::String(op.to_string()));
            body.insert("vendor".to_string(), Value::String(request.vendor.clone()));
            body.insert("model".to_string(), Value::String(request.model.clone()));
            body.insert(
                "transport".to_string(),
                Value::String(request.transport.clone()),
            );
            body.insert(
                "firmwareVersion".to_string(),
                Value::String(request.firmware_version.clone()),
            );
            if let Some(ref app_ver) = request.app_version {
                body.insert("appVersion".to_string(), Value::String(app_ver.clone()));
            }
            body.insert(
                "accountIndex".to_string(),
                Value::Number(serde_json::Number::from(request.account_index)),
            );
            body.insert(
                "deviceAddress".to_string(),
                Value::String(request.device_address.clone()),
            );
            body.insert(
                "signatureHex".to_string(),
                Value::String(request.signature_hex.clone()),
            );
            body.insert(
                "disclosureAcknowledged".to_string(),
                Value::Bool(request.disclosure_acknowledged),
            );
            let raw = Zeroizing::new(
                serde_json::to_vec(&Value::Object(body))
                    .map_err(|e| AppError::Runtime(e.to_string()))?,
            );
            match self.transport.request(raw, None) {
                Ok(val) => {
                    let reply: EngineHardwareDeriveReply =
                        serde_json::from_value(val).map_err(|_| {
                            AppError::Runtime(
                                "The wallet returned an unreadable hardwareDeriveWallet reply."
                                    .into(),
                            )
                        })?;
                    return Ok(Some(reply));
                }
                Err(EngineCallError::Failure(f))
                    if f.code == "invalid-request" || f.code == "unknown-op" =>
                {
                    continue;
                }
                Err(other) => return Err(other.into()),
            }
        }
        Ok(None)
    }

    /// Phase 4B/4C RPC: `ephemeralVaults` / `ephemeral_vaults` (graceful unavailable fallback).
    pub fn ephemeral_vaults(&mut self) -> Result<EphemeralVaultsResponseDto, AppError> {
        match self.request_phase2_op("ephemeralVaults", "ephemeral_vaults")? {
            None => Ok(EphemeralVaultsResponseDto {
                status: "unavailable".to_string(),
                reason: Some(
                    "This cloak-wallet build does not expose ephemeralVaults yet. Ephemeral funding vault inspection and 0zk-only sweeping will appear once the Phase 4B engine binary is staged."
                        .to_string(),
                ),
                vaults: Vec::new(),
            }),
            Some(val) => {
                let vaults_val = val.get("vaults").cloned().unwrap_or(val);
                let vaults: Vec<EphemeralVaultStatusDto> = serde_json::from_value(vaults_val)
                    .map_err(|_| {
                        AppError::Runtime(
                            "The wallet returned an unreadable ephemeralVaults payload.".into(),
                        )
                    })?;
                let status = if vaults.is_empty() {
                    "empty"
                } else {
                    "available"
                };
                Ok(EphemeralVaultsResponseDto {
                    status: status.to_string(),
                    reason: None,
                    vaults,
                })
            }
        }
    }

    /// Phase 4B/4C RPC: `sweepEphemeral` / `sweep_ephemeral`.
    pub fn sweep_ephemeral(
        &mut self,
        address_index: u32,
    ) -> Result<Option<SweepEphemeralResponseDto>, AppError> {
        let params = json!({ "addressIndex": address_index });
        match self.request_phase3_payload_op(&["sweepEphemeral", "sweep_ephemeral"], &params)? {
            None => Ok(None),
            Some(val) => {
                let reply: SweepEphemeralResponseDto =
                    serde_json::from_value(val).map_err(|_| {
                        AppError::Runtime(
                            "The wallet returned an unreadable sweepEphemeral receipt.".into(),
                        )
                    })?;
                Ok(Some(reply))
            }
        }
    }

    /// Phase 4B/4C RPC: `privacyAudit` / `privacy_audit` (graceful unavailable fallback).
    pub fn privacy_audit(&mut self) -> Result<PrivacyAuditResponseDto, AppError> {
        match self.request_phase2_op("privacyAudit", "privacy_audit")? {
            None => Ok(PrivacyAuditResponseDto {
                status: "unavailable".to_string(),
                reason: Some(
                    "This cloak-wallet build does not expose privacyAudit yet. Live cryptographic self-audit diagnostics will appear once the Phase 4B engine binary is staged."
                        .to_string(),
                ),
                report: None,
            }),
            Some(val) => {
                let inner = val.get("report").cloned().unwrap_or(val);
                let report: PrivacyAuditReportDto = serde_json::from_value(inner).map_err(|_| {
                    AppError::Runtime(
                        "The wallet returned an unreadable privacyAudit report.".into(),
                    )
                })?;
                Ok(PrivacyAuditResponseDto {
                    status: "available".to_string(),
                    reason: None,
                    report: Some(report),
                })
            }
        }
    }

    /// Phase 5 Dev-only RPC: `leanPcsProveWhirClaim` / `lean_pcs_prove_whir_claim`.
    pub fn lean_pcs_prove_whir(
        &mut self,
        request: &LeanPcsWhirRequestDto,
    ) -> Result<LeanPcsWhirResponseDto, AppError> {
        let params = json!({
            "numVariables": request.num_variables,
            "syntheticSeedTag": request.synthetic_seed_tag.unwrap_or(42),
            "witnessClassification": request
                .witness_classification
                .as_deref()
                .unwrap_or("synthetic_test_fixture"),
        });
        match self.request_phase3_payload_op(
            &["leanPcsProveWhirClaim", "lean_pcs_prove_whir_claim"],
            &params,
        )? {
            None => Ok(LeanPcsWhirResponseDto {
                status: "unavailable".to_string(),
                reason: Some(
                    "This cloak-wallet build was compiled without --features lean-pcs-experimental."
                        .to_string(),
                ),
                result: None,
            }),
            Some(val) => {
                let telemetry: LeanPcsWhirTelemetryDto =
                    serde_json::from_value(val).map_err(|_| {
                        AppError::Runtime(
                            "The wallet returned an unreadable leanPcsProveWhirClaim payload."
                                .into(),
                        )
                    })?;
                Ok(LeanPcsWhirResponseDto {
                    status: "available".to_string(),
                    reason: None,
                    result: Some(telemetry),
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// CSV Formula-Injection Neutralization & Redacted-by-Default Export
// ---------------------------------------------------------------------------

/// Neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`)
/// including values with leading ASCII spaces, then RFC 4180 quotes the cell.
pub fn csv_safe_cell(raw: &str) -> String {
    let trimmed_start = raw.trim_start_matches(' ');
    let needs_prefix = trimmed_start
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let neutralized = if needs_prefix {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if neutralized.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

/// Formats activity history as CSV, redacting counterparty addresses, transaction
/// hashes, and memos by default unless `include_unredacted` is explicitly true.
pub fn format_activity_csv(
    entries: &[ShieldedActivityEntryDto],
    include_unredacted: bool,
) -> String {
    let mut lines = Vec::with_capacity(entries.len() + 1);
    lines.push(
        "timestamp,kind,symbol,amount_units,decimals,fee_units,status,block_number,counterparty,tx_hash,memo"
            .to_string(),
    );
    for entry in entries {
        let counterparty = if include_unredacted {
            entry.counterparty.as_deref().unwrap_or("")
        } else if entry.counterparty.is_some() {
            "[REDACTED]"
        } else {
            ""
        };
        let tx_hash = if include_unredacted {
            entry.tx_hash.as_deref().unwrap_or("")
        } else if entry.tx_hash.is_some() {
            "[REDACTED]"
        } else {
            ""
        };
        let memo = if include_unredacted {
            entry.memo.as_deref().unwrap_or("")
        } else if entry.memo.is_some() {
            "[REDACTED]"
        } else {
            ""
        };
        let row = [
            csv_safe_cell(&entry.timestamp),
            csv_safe_cell(&entry.kind),
            csv_safe_cell(&entry.symbol),
            csv_safe_cell(&entry.amount_units),
            csv_safe_cell(&entry.decimals.to_string()),
            csv_safe_cell(entry.fee_units.as_deref().unwrap_or("")),
            csv_safe_cell(&entry.status),
            csv_safe_cell(
                &entry
                    .block_number
                    .map(|b| b.to_string())
                    .unwrap_or_default(),
            ),
            csv_safe_cell(counterparty),
            csv_safe_cell(tx_hash),
            csv_safe_cell(memo),
        ]
        .join(",");
        lines.push(row);
    }
    lines.join("\n") + "\n"
}

pub fn format_activity_receipt_json(
    entries: &[ShieldedActivityEntryDto],
    include_unredacted: bool,
) -> Result<String, AppError> {
    let sanitized: Vec<ShieldedActivityEntryDto> = entries
        .iter()
        .map(|entry| {
            let mut copy = entry.clone();
            if !include_unredacted {
                if copy.counterparty.is_some() {
                    copy.counterparty = Some("[REDACTED]".to_string());
                }
                if copy.tx_hash.is_some() {
                    copy.tx_hash = Some("[REDACTED]".to_string());
                }
                if copy.memo.is_some() {
                    copy.memo = Some("[REDACTED]".to_string());
                }
            }
            copy
        })
        .collect();
    let doc = json!({
        "schema": "regents-cloak.shielded-wallet-receipt.v1",
        "redacted": !include_unredacted,
        "exportedAt": chrono::Utc::now().to_rfc3339(),
        "entries": sanitized,
    });
    serde_json::to_string_pretty(&doc).map_err(|e| AppError::Storage(e.to_string()))
}

// ---------------------------------------------------------------------------
// Managed Application State (`ShieldedWalletManager`)
// ---------------------------------------------------------------------------

struct LiveSession {
    client: ShieldedEngineClient,
    network: ShieldedWalletNetwork,
    transport_mode: TransportModeDto,
    opened: ShieldedOpenedDto,
    snapshot: Option<ShieldedSnapshotDto>,
    state_file_v2: PathBuf,
    state_file: PathBuf,
    pending_quote: Option<(String, Value)>,
}

/// Immediately terminates a live `cloak-wallet` child process by PID so in-flight
/// sync/proof reads unblock without waiting for `session` mutex acquisition.
fn force_kill_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_TERMINATE, TerminateProcess,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() {
                let _ = TerminateProcess(handle, 1);
                let _ = CloseHandle(handle);
            }
        }
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        if let Ok(p) = i32::try_from(pid)
            && p > 0
        {
            unsafe {
                let _ = kill(p, 9);
            }
        }
    }
}

pub struct ShieldedWalletManager {
    data_dir: PathBuf,
    vault: ShieldedWalletVault,
    network: Mutex<ShieldedWalletNetwork>,
    dev_toggle_override: Mutex<Option<bool>>,
    session: tokio::sync::Mutex<Option<LiveSession>>,
    active_child_pid: Arc<AtomicU32>,
    active_tunnel_shutdown: Mutex<Option<watch::Sender<bool>>>,
    clipboard: Mutex<Option<Arc<ShieldedClipboardGuard>>>,
    phase3_ledger: Phase3ExecutionLedger,
}

impl ShieldedWalletManager {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let dir = data_dir.into();
        let vault = ShieldedWalletVault::new(dir.clone());
        let phase3_ledger = Phase3ExecutionLedger::open(&dir);
        let saved_network = fs::read_to_string(dir.join("Shielded Wallet").join("network.txt"))
            .ok()
            .and_then(|s| ShieldedWalletNetwork::from_str_opt(&s))
            .unwrap_or(ShieldedWalletNetwork::Ethereum);
        let saved_dev_toggle =
            fs::read_to_string(dir.join("Shielded Wallet").join("dev-enabled.txt"))
                .ok()
                .map(|s| env_truthy(&s));
        Self {
            data_dir: dir,
            vault,
            network: Mutex::new(saved_network),
            dev_toggle_override: Mutex::new(saved_dev_toggle),
            session: tokio::sync::Mutex::new(None),
            active_child_pid: Arc::new(AtomicU32::new(0)),
            active_tunnel_shutdown: Mutex::new(None),
            clipboard: Mutex::new(None),
            phase3_ledger,
        }
    }

    fn record_active_handles(&self, client: &ShieldedEngineClient) {
        self.active_child_pid
            .store(client.child_pid().unwrap_or(0), Ordering::SeqCst);
        if let Ok(mut slot) = self.active_tunnel_shutdown.lock() {
            *slot = client.tunnel_shutdown();
        }
    }

    fn terminate_active_handles(&self) {
        if let Ok(mut slot) = self.active_tunnel_shutdown.lock()
            && let Some(tx) = slot.take()
        {
            let _ = tx.send(true);
        }
        let pid = self.active_child_pid.swap(0, Ordering::SeqCst);
        if pid != 0 {
            force_kill_pid(pid);
        }
    }

    pub fn attach_clipboard(&self, app: AppHandle) {
        let backing = Arc::new(SystemClipboardBacking::new(app));
        let guard = Arc::new(ShieldedClipboardGuard::new(backing, CLIPBOARD_CLEAR_DELAY));
        if let Ok(mut slot) = self.clipboard.lock() {
            *slot = Some(guard);
        }
    }

    fn clipboard_guard(&self) -> Result<Arc<ShieldedClipboardGuard>, AppError> {
        self.clipboard
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| AppError::Runtime("Clipboard guard is not initialized.".to_string()))
    }

    pub fn clear_clipboard_if_owned(&self) -> bool {
        self.clipboard
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .is_some_and(|c| c.clear_now_if_owned())
    }

    pub fn dev_toggle_available(&self) -> bool {
        compile_or_env_dev_flag().is_some() || cfg!(debug_assertions)
    }

    pub fn is_dev_enabled(&self) -> (bool, String) {
        if let Some(src) = compile_or_env_dev_flag() {
            let override_val = self.dev_toggle_override.lock().ok().and_then(|g| *g);
            let enabled = override_val.unwrap_or(true);
            return (enabled, src.to_string());
        }
        if cfg!(debug_assertions) {
            let override_val = self.dev_toggle_override.lock().ok().and_then(|g| *g);
            return (override_val.unwrap_or(false), "debug-build".to_string());
        }
        (false, "disabled".to_string())
    }

    pub fn ensure_dev_enabled(&self) -> Result<(), AppError> {
        let (enabled, _) = self.is_dev_enabled();
        if !enabled {
            return Err(AppError::SecurityProfileBlocked(
                "Shielded Wallet is dev-gated behind CLOAK_SHIELDED_WALLET_DEV until Phase 1 audit closes."
                    .to_string(),
            ));
        }
        Ok(())
    }

    pub fn set_dev_enabled(&self, enabled: bool) -> Result<(), AppError> {
        if !self.dev_toggle_available() {
            return Err(AppError::SecurityProfileBlocked(
                "Shielded Wallet cannot be enabled in release builds without CLOAK_SHIELDED_WALLET_DEV."
                    .to_string(),
            ));
        }
        if let Ok(mut guard) = self.dev_toggle_override.lock() {
            *guard = Some(enabled);
        }
        let flag_path = self
            .data_dir
            .join("Shielded Wallet")
            .join("dev-enabled.txt");
        let _ = write_owner_only_atomically(&flag_path, if enabled { b"1" } else { b"0" });
        Ok(())
    }

    pub fn current_network(&self) -> ShieldedWalletNetwork {
        self.network
            .lock()
            .map(|g| *g)
            .unwrap_or(ShieldedWalletNetwork::Ethereum)
    }

    pub fn set_network(&self, next: ShieldedWalletNetwork) {
        if let Ok(mut guard) = self.network.lock() {
            *guard = next;
        }
        let path = self.data_dir.join("Shielded Wallet").join("network.txt");
        let _ = write_owner_only_atomically(&path, next.as_str().as_bytes());
    }

    fn sidecar_probe(&self) -> (bool, bool, Option<String>) {
        let Some(path) = locate_wallet_sidecar() else {
            return (
                false,
                false,
                Some(
                    "cloak-wallet.exe is not staged yet. Run windows/scripts/stage-wallet-dev.ps1."
                        .to_string(),
                ),
            );
        };
        let allow_env = compile_or_env_dev_flag().is_some();
        let expected = expected_sha256_for_sidecar(&path, allow_env);
        match verify_sidecar_sha256(&path, expected.as_deref()) {
            Ok(_) => (true, true, None),
            Err(err) => (true, false, Some(err.to_string())),
        }
    }

    fn verify_and_locate_sidecar(&self) -> Result<VerifiedSidecar, AppError> {
        let path = locate_wallet_sidecar().ok_or_else(|| {
            AppError::Runtime(
                "cloak-wallet.exe is not staged yet. Run windows/scripts/stage-wallet-dev.ps1."
                    .to_string(),
            )
        })?;
        let allow_env = compile_or_env_dev_flag().is_some();
        let expected = expected_sha256_for_sidecar(&path, allow_env);
        verify_sidecar_sha256(&path, expected.as_deref())
    }

    fn compute_transport_status(
        &self,
        runtime: &CloakRuntime,
    ) -> (TransportModeDto, Option<SocketAddr>) {
        let cfg = runtime.door_state.config();
        let profile = cfg.security_profile();
        let token_tor = cfg.firewall_snapshot.token_tor;
        let tor_socks = runtime.tor_manager.socks_addr();
        match resolve_network_policy(profile, token_tor, tor_socks) {
            Ok(policy) => (policy.transport_mode(), tor_socks),
            Err(_) => (TransportModeDto::TorRequiredUnavailable, None),
        }
    }

    pub fn dev_status(&self, runtime: &CloakRuntime) -> ShieldedWalletDevStatusDto {
        let (enabled, gate_source) = self.is_dev_enabled();
        let (sidecar_present, sidecar_verified, sidecar_message) = self.sidecar_probe();
        let (transport_mode, tor_socks) = self.compute_transport_status(runtime);
        ShieldedWalletDevStatusDto {
            enabled,
            dev_toggle_available: self.dev_toggle_available(),
            gate_source,
            sidecar_present,
            sidecar_verified,
            sidecar_message,
            transport_mode,
            tor_socks_addr: tor_socks.map(|a| a.to_string()),
        }
    }

    pub async fn status(
        &self,
        runtime: &CloakRuntime,
    ) -> Result<ShieldedWalletStatusDto, AppError> {
        let (dev_enabled, _) = self.is_dev_enabled();
        let has_wallet = self.vault.exists().unwrap_or(false);
        let network = self.current_network();
        let (transport_mode, tor_socks) = self.compute_transport_status(runtime);
        let (sidecar_present, sidecar_verified, sidecar_message) = self.sidecar_probe();

        let guard = self.session.lock().await;
        let (is_open, opened, snapshot, saved_at) = match guard.as_ref() {
            Some(live) => {
                let saved_at = fs::metadata(&live.state_file_v2)
                    .or_else(|_| fs::metadata(&live.state_file))
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
                (
                    true,
                    Some(live.opened.clone()),
                    live.snapshot.clone(),
                    saved_at,
                )
            }
            None => (false, None, None, None),
        };

        Ok(ShieldedWalletStatusDto {
            dev_enabled,
            has_wallet,
            network,
            transport_mode,
            tor_socks_addr: tor_socks.map(|a| a.to_string()),
            is_open,
            opened,
            snapshot,
            saved_at,
            sidecar_present,
            sidecar_verified,
            sidecar_message,
        })
    }

    /// Stops any live `cloak-wallet` child + tunnel and clears owned clipboard secrets.
    /// Called on wallet close, SecurityProfile changes, network switch, forget, and app quit.
    /// Terminates the active child PID and tunnel BEFORE locking `self.session` so in-flight
    /// sync/proof calls unblock immediately instead of deadlocking "Cancel sync".
    pub async fn stop_session(&self) {
        self.terminate_active_handles();
        let mut guard = self.session.lock().await;
        if let Some(mut live) = guard.take() {
            live.client.stop();
        }
        drop(guard);
        self.terminate_active_handles();
        self.phase3_ledger.clear_pending();
        self.clear_clipboard_if_owned();
    }

    /// Blocking stop helper for synchronous shutdown hooks.
    pub fn stop_session_blocking(&self) {
        self.terminate_active_handles();
        if let Ok(mut guard) = self.session.try_lock()
            && let Some(mut live) = guard.take()
        {
            live.client.stop();
        }
        self.clear_clipboard_if_owned();
    }

    async fn spawn_engine_for_network(
        &self,
        runtime: &CloakRuntime,
        config: Option<&ShieldedWalletNetworkConfig>,
        require_online: bool,
    ) -> Result<(ShieldedEngineClient, TransportModeDto), AppError> {
        let verified = self.verify_and_locate_sidecar()?;
        let cfg = runtime.door_state.config();
        let profile = cfg.security_profile();
        let token_tor = cfg.firewall_snapshot.token_tor;
        let tor_socks = runtime.tor_manager.socks_addr();

        let (tunnel, test_port, mode) = match config {
            None => (None, None, TransportModeDto::Offline),
            Some(net_cfg) => {
                let policy = resolve_network_policy(profile, token_tor, tor_socks)?;
                match policy {
                    WalletNetworkPolicy::Offline => {
                        if require_online {
                            return Err(AppError::SecurityProfileBlocked(
                                "Choose zkAPI only (with Tor) or Cloud allowed in Settings to sync. Saved results stay available offline."
                                    .to_string(),
                            ));
                        }
                        (None, None, TransportModeDto::Offline)
                    }
                    WalletNetworkPolicy::TorSocks5(addr) => {
                        let tun = ShieldedWalletTunnel::start(
                            net_cfg.allowed_hosts.clone(),
                            TunnelUpstream::TorSocks5(addr),
                        )
                        .await?;
                        (Some(tun), net_cfg.test_chain_port, TransportModeDto::Tor)
                    }
                    WalletNetworkPolicy::DirectDegraded => {
                        let tun = ShieldedWalletTunnel::start(
                            net_cfg.allowed_hosts.clone(),
                            TunnelUpstream::Direct,
                        )
                        .await?;
                        (
                            Some(tun),
                            net_cfg.test_chain_port,
                            TransportModeDto::DirectDegraded,
                        )
                    }
                }
            }
        };

        let transport = ChildWalletTransport::spawn(&verified, tunnel, test_port)?;
        Ok((ShieldedEngineClient::new(Box::new(transport)), mode))
    }

    async fn ensure_open_session(
        &self,
        runtime: &CloakRuntime,
        require_online: bool,
    ) -> Result<(), AppError> {
        let network = self.current_network();
        let (desired_mode, _) = self.compute_transport_status(runtime);

        let mut guard = self.session.lock().await;
        if let Some(live) = guard.as_mut() {
            let alive = live.client.is_alive();
            let same_network = live.network == network;
            let same_transport = live.transport_mode == desired_mode;
            if alive && same_network && same_transport {
                if require_online && live.transport_mode == TransportModeDto::Offline {
                    return Err(AppError::SecurityProfileBlocked(
                        "Allowed connections is set to Local PC only. Saved balances remain available offline."
                            .to_string(),
                    ));
                }
                return Ok(());
            }
            live.client.stop();
            self.terminate_active_handles();
            *guard = None;
        }

        let secret_bytes = self
            .vault
            .read_secret_bytes()
            .map_err(vault_err_to_app)?
            .ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".to_string()))?;
        let folder = self.vault.prepare_folder().map_err(vault_err_to_app)?;
        let test_chain_file = folder.join("test-chain.json");
        let net_cfg = network.build_config(&test_chain_file)?;

        let (mut client, mode) = self
            .spawn_engine_for_network(runtime, Some(&net_cfg), require_online)
            .await?;
        self.record_active_handles(&client);

        let open_res = tokio::task::spawn_blocking(move || {
            let opened = client.open(&secret_bytes, &net_cfg.network_json, &folder);
            (client, opened, folder, net_cfg.state_suffix)
        })
        .await
        .map_err(|e| AppError::Runtime(format!("Wallet open worker failed: {e}")))?;

        let (mut client, opened_res, folder, state_suffix) = open_res;
        let opened = match opened_res {
            Ok(o) => o,
            Err(err) => {
                client.stop();
                self.terminate_active_handles();
                return Err(err);
            }
        };

        let state_file_v2 = folder.join(format!("{}{}.state2", opened.wallet_id, state_suffix));
        let state_file = folder.join(format!("{}{}.state", opened.wallet_id, state_suffix));
        let snapshot = opened.snapshot.clone();
        *guard = Some(LiveSession {
            client,
            network,
            transport_mode: mode,
            opened,
            snapshot,
            state_file_v2,
            state_file,
            pending_quote: None,
        });
        Ok(())
    }
}

fn vault_err_to_app(err: WalletVaultError) -> AppError {
    match err {
        WalletVaultError::AlreadySaved | WalletVaultError::InvalidSecret => {
            AppError::InvalidInput(err.to_string())
        }
        WalletVaultError::NotFound => AppError::InvalidInput(err.to_string()),
        _ => AppError::Storage(err.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Strictly-Scoped Tauri v2 Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn shielded_wallet_dev_status(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletDevStatusDto, AppError> {
    Ok(wallet.dev_status(&runtime))
}

#[tauri::command]
pub async fn shielded_wallet_set_dev_enabled(
    enabled: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletDevStatusDto, AppError> {
    wallet.set_dev_enabled(enabled)?;
    if !enabled {
        wallet.stop_session().await;
    }
    Ok(wallet.dev_status(&runtime))
}

#[tauri::command]
pub async fn shielded_wallet_status(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_set_network(
    network: ShieldedWalletNetwork,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.stop_session().await;
    wallet.set_network(network);
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_new_phrase(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<String, AppError> {
    wallet.ensure_dev_enabled()?;
    let (mut client, _) = wallet
        .spawn_engine_for_network(&runtime, None, false)
        .await?;
    let phrase = tokio::task::spawn_blocking(move || {
        let res = client.phrase();
        client.stop();
        res
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet phrase worker failed: {e}")))??;
    Ok((*phrase).clone())
}

#[tauri::command]
pub async fn shielded_wallet_create(
    phrase: String,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let secret = ShieldedSecret::normalized_phrase(&phrase).map_err(vault_err_to_app)?;
    wallet.vault.add_unique(&secret).map_err(vault_err_to_app)?;
    wallet.stop_session().await;
    let _ = wallet.ensure_open_session(&runtime, false).await;
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_import(
    kind: String,
    secret_value: String,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let secret = match kind.as_str() {
        "phrase" => ShieldedSecret::normalized_phrase(&secret_value).map_err(vault_err_to_app)?,
        "viewingKey" => {
            ShieldedSecret::normalized_viewing_key(&secret_value).map_err(vault_err_to_app)?
        }
        _ => {
            return Err(AppError::InvalidInput(
                "Secret kind must be 'phrase' or 'viewingKey'.".to_string(),
            ));
        }
    };

    // Validate secret against an offline engine before persisting (mirrors ShieldedWallet.swift:226-238).
    let folder = wallet.vault.prepare_folder().map_err(vault_err_to_app)?;
    let net_cfg = wallet
        .current_network()
        .build_config(&folder.join("test-chain.json"))?;
    let secret_bytes = secret.to_zeroizing_json().map_err(vault_err_to_app)?;
    let (mut client, _) = wallet
        .spawn_engine_for_network(&runtime, None, false)
        .await?;
    let validated = tokio::task::spawn_blocking(move || {
        let res = client.open(&secret_bytes, &net_cfg.network_json, &folder);
        client.stop();
        res
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet import worker failed: {e}")))?;
    let _ = validated?;

    wallet.vault.add_unique(&secret).map_err(vault_err_to_app)?;
    wallet.stop_session().await;
    let _ = wallet.ensure_open_session(&runtime, false).await;
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_open(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.ensure_open_session(&runtime, false).await?;
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_close(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.stop_session().await;
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_sync(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.ensure_open_session(&runtime, true).await?;

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let app_clone = app.clone();
    let (live, sync_res) = tokio::task::spawn_blocking(move || {
        let sink = move |evt: ShieldedProgressEventDto| {
            let _ = app_clone.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt);
        };
        let res = live.client.sync(Some(&sink));
        (live, res)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet sync worker failed: {e}")))?;

    let mut live = live;
    match sync_res {
        Ok(snapshot) => {
            live.snapshot = Some(snapshot);
            *guard = Some(live);
            drop(guard);
            wallet.status(&runtime).await
        }
        Err(err) => {
            if live.client.is_alive() {
                *guard = Some(live);
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_quote(
    action: ShieldedAction,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedQuoteHandleDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.ensure_open_session(&runtime, true).await?;

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (live, quote_res) = tokio::task::spawn_blocking(move || {
        let res = live.client.quote(&action);
        (live, res)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet quote worker failed: {e}")))?;

    let mut live = live;
    match quote_res {
        Ok((typed, raw_quote)) => {
            let quote_id = uuid::Uuid::new_v4().to_string();
            live.pending_quote = Some((quote_id.clone(), raw_quote));
            *guard = Some(live);
            Ok(ShieldedQuoteHandleDto {
                quote_id,
                quote: typed,
            })
        }
        Err(err) => {
            if live.client.is_alive() {
                *guard = Some(live);
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_send(
    quote_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedSentDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if !crate::funds::confirm_owner_for(
        &app,
        "Confirm it's you to sign and broadcast this Shielded Wallet transaction.",
    )
    .await?
    {
        return Err(AppError::Vault(
            "Owner verification was canceled, so the transaction was not sent.".to_string(),
        ));
    }
    wallet.ensure_open_session(&runtime, true).await?;

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let raw_quote = match live.pending_quote.take() {
        Some((stored_id, raw)) if stored_id == quote_id => raw,
        other => {
            live.pending_quote = other;
            *guard = Some(live);
            return Err(AppError::InvalidInput(
                "This quote expired or was already sent. Review again.".to_string(),
            ));
        }
    };

    let app_clone = app.clone();
    let (live, send_res) = tokio::task::spawn_blocking(move || {
        let sink = move |evt: ShieldedProgressEventDto| {
            let _ = app_clone.emit(EVENT_SHIELDED_WALLET_PROGRESS, evt);
        };
        let res = live.client.send(&raw_quote, Some(&sink));
        (live, res)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet send worker failed: {e}")))?;

    let mut live = live;
    match send_res {
        Ok(sent) => {
            live.snapshot = Some(sent.snapshot.clone());
            *guard = Some(live);
            Ok(sent)
        }
        Err(err) => {
            if live.client.is_alive() {
                *guard = Some(live);
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_faucet(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.ensure_open_session(&runtime, true).await?;

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (live, faucet_res) = tokio::task::spawn_blocking(move || {
        let res = live.client.faucet();
        (live, res)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Wallet faucet worker failed: {e}")))?;

    let mut live = live;
    match faucet_res {
        Ok(snapshot) => {
            live.snapshot = Some(snapshot);
            *guard = Some(live);
            drop(guard);
            wallet.status(&runtime).await
        }
        Err(err) => {
            if live.client.is_alive() {
                *guard = Some(live);
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_reveal_phrase(
    app: AppHandle,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<String, AppError> {
    wallet.ensure_dev_enabled()?;
    if !crate::funds::confirm_owner_for(
        &app,
        "Confirm it's you to show your Shielded Wallet recovery phrase.",
    )
    .await?
    {
        return Err(AppError::Vault(
            "Owner verification was canceled, so the recovery phrase stays hidden.".to_string(),
        ));
    }
    let secret = wallet
        .vault
        .read_secret()
        .map_err(vault_err_to_app)?
        .ok_or_else(|| AppError::InvalidInput("No wallet is saved on this PC.".to_string()))?;
    match &secret {
        ShieldedSecret::Phrase(phrase) => Ok(phrase.clone()),
        ShieldedSecret::ViewingKey(_) => Err(AppError::InvalidInput(
            "This wallet was added with a viewing key, so it has no recovery phrase.".to_string(),
        )),
    }
}

#[tauri::command]
pub async fn shielded_wallet_forget(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ShieldedWalletStatusDto, AppError> {
    wallet.ensure_dev_enabled()?;
    wallet.stop_session().await;
    wallet.vault.forget_all().map_err(vault_err_to_app)?;
    clear_custody_metadata(&wallet.data_dir);
    wallet.status(&runtime).await
}

#[tauri::command]
pub async fn shielded_wallet_pool_stats(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PoolStatsResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let network = wallet.current_network();
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(PoolStatsResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            network: network.as_str().to_string(),
            as_of_block: None,
            updated_at: None,
            is_stale: false,
            stale_reason: None,
            buckets: Vec::new(),
            total_shielded_events: 0,
            disclaimer: POOL_DISCLAIMER.to_string(),
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.pool_stats(network);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Pool stats worker failed: {e}")))?;

    let mut live = live;
    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_notes_and_utxos(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<NotesAndUtxosResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(NotesAndUtxosResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            as_of_block: None,
            notes: Vec::new(),
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.notes_and_utxos();
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Notes worker failed: {e}")))?;

    let mut live = live;
    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_activity_history(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<ActivityHistoryResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(ActivityHistoryResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            entries: Vec::new(),
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.activity_history();
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Activity worker failed: {e}")))?;

    let mut live = live;
    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_copy_secret(
    text: String,
    sensitive: bool,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<u64, AppError> {
    wallet.ensure_dev_enabled()?;
    let guard = wallet.clipboard_guard()?;
    guard.copy_with_auto_clear(&text, sensitive)
}

#[tauri::command]
pub async fn shielded_wallet_clear_clipboard(
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<bool, AppError> {
    wallet.ensure_dev_enabled()?;
    Ok(wallet.clear_clipboard_if_owned())
}

#[tauri::command]
pub async fn shielded_wallet_export_activity(
    path: String,
    format: String,
    include_unredacted: bool,
    entries: Vec<ShieldedActivityEntryDto>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<String, AppError> {
    wallet.ensure_dev_enabled()?;
    let target = PathBuf::from(path.trim());
    if target.as_os_str().is_empty() {
        return Err(AppError::InvalidInput(
            "Choose a destination file first.".into(),
        ));
    }
    let body = match format.as_str() {
        "csv" => format_activity_csv(&entries, include_unredacted),
        "json" => format_activity_receipt_json(&entries, include_unredacted)?,
        _ => {
            return Err(AppError::InvalidInput(
                "Export format must be 'csv' or 'json'.".to_string(),
            ));
        }
    };
    write_owner_only_atomically(&target, body.as_bytes())
        .map_err(|e| AppError::Storage(format!("Could not save export: {e}")))?;
    Ok(target.to_string_lossy().to_string())
}

// ---------------------------------------------------------------------------
// Phase 3B Tauri v2 Commands: Multi-Chain, Verified Private Swaps & Fund Private AI
// ---------------------------------------------------------------------------

fn collect_known_public_eoas(
    runtime: &CloakRuntime,
    shielded_public_addr: Option<&str>,
) -> HashSet<String> {
    let mut known = HashSet::new();
    if let Some(addr) = shielded_public_addr
        && let Some(norm) = normalize_eip55_address(addr, false)
    {
        known.insert(norm);
    }
    if let Ok(guard) = runtime.credentials.lock() {
        for wallet in guard.list_wallets() {
            if let Some(norm) = normalize_eip55_address(&wallet.address, false) {
                known.insert(norm);
            }
        }
    }
    known
}

#[tauri::command]
pub async fn shielded_wallet_supported_chains(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<SupportedChainsResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(SupportedChainsResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            chains: fallback_supported_chains(),
            is_fallback_catalog: true,
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Ok(SupportedChainsResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some("Wallet session is not open.".to_string()),
            chains: fallback_supported_chains(),
            is_fallback_catalog: true,
        });
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.supported_chains();
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Supported chains worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_private_swap_quote(
    request: PrivateSwapQuoteRequestDto,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PrivateSwapQuoteResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let token_tor = cfg.firewall_snapshot.token_tor;
    if !profile.allows_any_cloud() {
        return Err(AppError::SecurityProfileBlocked(
            "Private swaps are blocked under 'Local PC only'. Switch Allowed connections in General."
                .to_string(),
        ));
    }
    if let Err(err) = wallet.ensure_open_session(&runtime, true).await {
        return Ok(PrivateSwapQuoteResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            quote: None,
            verification: None,
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let req_clone = request.clone();
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.private_swap_quote(&req_clone);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Private swap quote worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    drop(guard);

    match res? {
        None => Ok(PrivateSwapQuoteResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(
                "This cloak-wallet build does not expose private_swap_quote yet. Verified CoW/Across quotes will activate once the Phase 3 engine RPC lands."
                    .to_string(),
            ),
            quote: None,
            verification: None,
        }),
        Some(quote) => {
            let consumed = wallet.phase3_ledger.consumed_quote_hashes();
            let now_unix = chrono::Utc::now().timestamp();
            let verification = verify_private_swap_quote(
                &quote,
                &request,
                profile,
                token_tor,
                &consumed,
                now_unix,
                SwapVerificationPolicy::default(),
            );
            if verification.approved {
                wallet.phase3_ledger.cache_swap_quote(request, quote.clone());
            }
            Ok(PrivateSwapQuoteResponseDto {
                status: Phase2DataStatus::Available,
                reason: None,
                quote: Some(quote),
                verification: Some(verification),
            })
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_private_swap_execute(
    request: PrivateSwapExecuteRequestDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PrivateSwapExecuteResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if !crate::funds::confirm_owner_for(
        &app,
        "Confirm it's you to execute this verified Private Swap.",
    )
    .await?
    {
        return Err(AppError::Vault(
            "Owner verification was canceled, so the Private Swap was not executed.".to_string(),
        ));
    }
    wallet.ensure_open_session(&runtime, true).await?;
    // Acquire `wallet.session` BEFORE reading or updating `phase3_ledger` so two
    // concurrent execute calls cannot race on the same quote digest (zero TOCTOU).
    let mut guard = wallet.session.lock().await;

    let cached = wallet
        .phase3_ledger
        .get_swap_quote(&request.quote_id)
        .ok_or_else(|| {
            AppError::InvalidInput(
                "This swap quote is missing, unverified, or already used. Request a fresh quote."
                    .to_string(),
            )
        })?;
    if !cached
        .quote
        .exact_quote_sha256
        .eq_ignore_ascii_case(request.exact_quote_sha256.trim())
    {
        return Err(AppError::InvalidInput(
            "Submitted swap quote hash does not match the verified quote.".to_string(),
        ));
    }

    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let token_tor = cfg.firewall_snapshot.token_tor;
    let consumed = wallet.phase3_ledger.consumed_quote_hashes();
    let now_unix = chrono::Utc::now().timestamp();
    let verification = verify_private_swap_quote(
        &cached.quote,
        &cached.request,
        profile,
        token_tor,
        &consumed,
        now_unix,
        SwapVerificationPolicy::default(),
    );
    if !verification.approved {
        let joined = verification
            .reasons
            .iter()
            .map(|r| r.message.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(AppError::SecurityProfileBlocked(format!(
            "Fail-closed swap verifier refused execution: {joined}"
        )));
    }
    let verified_hash = verification.verified_quote_sha256.ok_or_else(|| {
        AppError::SecurityProfileBlocked("Verified swap digest missing.".to_string())
    })?;

    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let exec_req = PrivateSwapExecuteRequestDto {
        quote_id: cached.quote.quote_id.clone(),
        exact_quote_sha256: verified_hash.clone(),
        isolated_tor_circuit_id: cached.quote.isolated_tor_circuit_id.clone(),
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.private_swap_execute(&exec_req);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Private swap execute worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }

    let receipt = res?;
    wallet
        .phase3_ledger
        .mark_swap_consumed(&cached.quote.quote_id, &verified_hash);
    drop(guard);
    Ok(receipt)
}

#[tauri::command]
pub async fn shielded_wallet_fund_ai_quote(
    request: PrivateAiFundQuoteRequestDto,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PrivateAiFundQuoteResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let token_tor = cfg.firewall_snapshot.token_tor;
    if !request.target.is_allowed(profile) {
        return Err(AppError::SecurityProfileBlocked(
            "This Private AI funding rail is blocked by your current Allowed connections profile."
                .to_string(),
        ));
    }
    if let Err(err) = wallet.ensure_open_session(&runtime, true).await {
        return Ok(PrivateAiFundQuoteResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(err.to_string()),
            quote: None,
            verification: None,
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let shielded_public_addr = live.opened.public_address.clone();
    let req_clone = request.clone();
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.private_ai_fund_quote(&req_clone);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Private AI fund quote worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    drop(guard);

    match res? {
        None => Ok(PrivateAiFundQuoteResponseDto {
            status: Phase2DataStatus::Unavailable,
            reason: Some(
                "This cloak-wallet build does not expose private_ai_fund_quote yet. 1-click Private AI funding will activate once the Phase 3 engine RPC lands."
                    .to_string(),
            ),
            quote: None,
            verification: None,
        }),
        Some(quote) => {
            let used_ephemeral = wallet.phase3_ledger.used_ephemeral_addresses();
            let consumed = wallet.phase3_ledger.consumed_quote_hashes();
            let known_eoas =
                collect_known_public_eoas(&runtime, shielded_public_addr.as_deref());
            let now_unix = chrono::Utc::now().timestamp();
            let verification = verify_private_ai_fund_quote(
                &quote,
                &request,
                profile,
                token_tor,
                &used_ephemeral,
                &known_eoas,
                &consumed,
                now_unix,
                AiFundVerificationPolicy::default(),
            );
            if verification.approved {
                wallet
                    .phase3_ledger
                    .cache_ai_fund_quote(request, quote.clone());
            }
            Ok(PrivateAiFundQuoteResponseDto {
                status: Phase2DataStatus::Available,
                reason: None,
                quote: Some(quote),
                verification: Some(verification),
            })
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_fund_ai_execute(
    request: PrivateAiFundExecuteRequestDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PrivateAiFundExecuteResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if !crate::funds::confirm_owner_for(
        &app,
        "Confirm it's you to fund Private AI from your Shielded Wallet.",
    )
    .await?
    {
        return Err(AppError::Vault(
            "Owner verification was canceled, so Private AI funding was not executed.".to_string(),
        ));
    }

    wallet.ensure_open_session(&runtime, true).await?;
    // Acquire `wallet.session` BEFORE reading or updating `phase3_ledger` so two
    // concurrent execute calls cannot race on the same quote or ephemeral address.
    let mut guard = wallet.session.lock().await;

    let cached = wallet
        .phase3_ledger
        .get_ai_fund_quote(&request.quote_id)
        .ok_or_else(|| {
            AppError::InvalidInput(
                "This Private AI funding quote is missing, unverified, or already used. Request a fresh quote."
                    .to_string(),
            )
        })?;
    if !cached
        .quote
        .exact_quote_sha256
        .eq_ignore_ascii_case(request.exact_quote_sha256.trim())
    {
        return Err(AppError::InvalidInput(
            "Submitted AI funding quote hash does not match the verified quote.".to_string(),
        ));
    }
    if !cached
        .quote
        .fresh_ephemeral_address
        .eq_ignore_ascii_case(request.fresh_ephemeral_address.trim())
    {
        return Err(AppError::InvalidInput(
            "Submitted ephemeral deposit address does not match the verified quote.".to_string(),
        ));
    }

    let shielded_public_addr = guard
        .as_ref()
        .and_then(|live| live.opened.public_address.clone());

    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let token_tor = cfg.firewall_snapshot.token_tor;
    let used_ephemeral = wallet.phase3_ledger.used_ephemeral_addresses();
    let consumed = wallet.phase3_ledger.consumed_quote_hashes();
    let known_eoas = collect_known_public_eoas(&runtime, shielded_public_addr.as_deref());
    let now_unix = chrono::Utc::now().timestamp();
    let verification = verify_private_ai_fund_quote(
        &cached.quote,
        &cached.request,
        profile,
        token_tor,
        &used_ephemeral,
        &known_eoas,
        &consumed,
        now_unix,
        AiFundVerificationPolicy::default(),
    );
    if !verification.approved {
        let joined = verification
            .reasons
            .iter()
            .map(|r| r.message.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(AppError::SecurityProfileBlocked(format!(
            "Fail-closed Private AI funding verifier refused execution: {joined}"
        )));
    }
    let verified_hash = verification.verified_quote_sha256.ok_or_else(|| {
        AppError::SecurityProfileBlocked("Verified funding digest missing.".into())
    })?;
    let normalized_ephemeral = verification.normalized_ephemeral_address.ok_or_else(|| {
        AppError::SecurityProfileBlocked("Verified ephemeral address missing.".into())
    })?;

    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };

    let exec_req = PrivateAiFundExecuteRequestDto {
        quote_id: cached.quote.quote_id.clone(),
        exact_quote_sha256: verified_hash.clone(),
        fresh_ephemeral_address: cached.quote.fresh_ephemeral_address.clone(),
        isolated_tor_circuit_id: cached.quote.isolated_tor_circuit_id.clone(),
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.private_ai_fund_execute(&exec_req);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Private AI fund execute worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }

    let receipt = res?;
    wallet.phase3_ledger.mark_ai_fund_consumed(
        &cached.quote.quote_id,
        &verified_hash,
        &normalized_ephemeral,
    );
    drop(guard);
    Ok(receipt)
}

// ---------------------------------------------------------------------------
// Phase 4C Tauri v2 Commands: USB-Only Hardware Custody, Ephemeral Sweep & Audit
// ---------------------------------------------------------------------------

fn hw_err_to_app(err: HardwareCustodyError) -> AppError {
    match err {
        HardwareCustodyError::TransportBlocked(_)
        | HardwareCustodyError::ModelBlocked(_)
        | HardwareCustodyError::VersionBlocked(_)
        | HardwareCustodyError::SweepDestinationRefused(_) => {
            AppError::SecurityProfileBlocked(err.to_string())
        }
        HardwareCustodyError::DisclosureRequired(_) | HardwareCustodyError::InvalidInput(_) => {
            AppError::InvalidInput(err.to_string())
        }
        HardwareCustodyError::Vault(_) => AppError::Storage(err.to_string()),
    }
}

/// Re-applies local fail-closed USB-only & minimum-version policy over engine-reported devices.
/// Transport and EOL model blocks stay strict; when a USB device has neither firmware nor app
/// version populated by registry enumeration, selection stays open while `validate_hardware_derive_request`
/// enforces strict SemVer checks fail-closed before derivation.
fn enforce_device_policy(mut device: HardwareDeviceDto) -> HardwareDeviceDto {
    let transport = HardwareTransport::parse_loose(&device.transport);
    let local_err = match HardwareVendor::from_str_strict(&device.vendor) {
        Some(vendor) => {
            if transport == HardwareTransport::UsbHid
                && device.firmware_version.is_none()
                && device.app_version.is_none()
            {
                evaluate_hardware_policy(
                    vendor,
                    &device.model,
                    transport,
                    Some("99.99.99"),
                    (vendor == HardwareVendor::Ledger).then_some("99.99.99"),
                )
                .err()
                .map(|e| e.to_string())
            } else {
                evaluate_hardware_policy(
                    vendor,
                    &device.model,
                    transport,
                    device.firmware_version.as_deref(),
                    device.app_version.as_deref(),
                )
                .err()
                .map(|e| e.to_string())
            }
        }
        None => Some(format!(
            "Unsupported hardware vendor '{}'. Only Ledger and Trezor over USB are supported.",
            device.vendor
        )),
    };
    if let Some(reason) = local_err {
        device.version_allowed = false;
        if device.block_reason.is_none() {
            device.block_reason = Some(reason);
        }
    }
    device
}

#[tauri::command]
pub async fn shielded_wallet_hardware_devices(
    account_index: Option<u32>,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<HardwareDevicesResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    let idx = account_index.unwrap_or(0);
    let active_custody = load_custody_metadata(&wallet.data_dir);
    let local_scan = scan_local_hardware_devices(
        &WindowsUsbHidEnumerator,
        idx,
        false,
        None,
        active_custody.clone(),
    );

    // Query offline sidecar `hardwareDevices` (works even before any wallet is created).
    let engine_reply = match wallet.spawn_engine_for_network(&runtime, None, false).await {
        Ok((mut client, _)) => tokio::task::spawn_blocking(move || {
            let res = client.hardware_devices(idx);
            client.stop();
            res
        })
        .await
        .map_err(|e| AppError::Runtime(format!("Hardware device scan worker failed: {e}")))?,
        Err(err) => {
            return Ok(HardwareDevicesResponseDto {
                status: "unavailable".to_string(),
                reason: Some(err.to_string()),
                engine_supported: false,
                ..local_scan
            });
        }
    };

    match engine_reply? {
        None => Ok(HardwareDevicesResponseDto {
            status: "unavailable".to_string(),
            reason: Some(
                "This cloak-wallet build does not expose hardwareDevices yet. Hardware-derived USB custody will activate automatically once the Phase 4B engine binary is staged."
                    .to_string(),
            ),
            engine_supported: false,
            ..local_scan
        }),
        Some(mut resp) => {
            let mut merged: Vec<HardwareDeviceDto> = resp
                .devices
                .into_iter()
                .map(enforce_device_policy)
                .collect();
            let seen_ids: HashSet<String> = merged.iter().map(|d| d.device_id.clone()).collect();
            for dev in local_scan.devices {
                if !seen_ids.contains(&dev.device_id) {
                    merged.push(dev);
                }
            }
            resp.devices = merged;
            resp.status = if resp.devices.is_empty() {
                "empty".to_string()
            } else {
                "available".to_string()
            };
            resp.usb_only = true;
            resp.bluetooth_blocked = true;
            resp.engine_supported = true;
            resp.active_custody = active_custody;
            Ok(resp)
        }
    }
}

#[tauri::command]
pub async fn shielded_wallet_hardware_derive(
    request: HardwareDeriveRequestDto,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<HardwareDeriveResultDto, AppError> {
    wallet.ensure_dev_enabled()?;
    // Fail-closed local guard FIRST: blocks Bluetooth/network/NFC, EOL Nano S,
    // unsafe Ledger Ethereum app < 1.11.0, outdated firmware, missing disclosure ack,
    // bad EIP-55 address, or malformed signature before touching the sidecar.
    validate_hardware_derive_request(&request).map_err(hw_err_to_app)?;

    if wallet.vault.exists().map_err(vault_err_to_app)? {
        return Err(AppError::InvalidInput(
            "A Shielded Wallet is already saved on this PC. Forget it first before deriving a hardware-backed wallet."
                .to_string(),
        ));
    }

    let (mut client, _) = wallet
        .spawn_engine_for_network(&runtime, None, false)
        .await?;
    let req_clone = request.clone();
    let reply_opt = tokio::task::spawn_blocking(move || {
        let res = client.hardware_derive_wallet(&req_clone);
        client.stop();
        res
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Hardware derive worker failed: {e}")))??;

    let reply = reply_opt.ok_or_else(|| {
        AppError::Runtime(
            "This cloak-wallet build does not expose hardwareDeriveWallet yet. Stage the Phase 4B engine binary first."
                .to_string(),
        )
    })?;

    let metadata = HardwareCustodyMetadataDto {
        custody_model: reply
            .custody_model
            .clone()
            .unwrap_or_else(|| HW_CUSTODY_MODEL.to_string()),
        vendor: request.vendor.trim().to_ascii_lowercase(),
        model: request.model.trim().to_ascii_lowercase(),
        transport: HardwareTransport::UsbHid.as_str().to_string(),
        firmware_version: request.firmware_version.trim().to_string(),
        app_version: request.app_version.clone(),
        account_index: request.account_index,
        derivation_path: reply
            .derivation_path
            .clone()
            .unwrap_or_else(|| hardware_derivation_path(request.account_index)),
        device_address: request.device_address.trim().to_string(),
        derived_at_unix: chrono::Utc::now().timestamp(),
        disclosure_summary: reply
            .disclosure_summary
            .clone()
            .unwrap_or_else(|| HW_DISCLOSURE_SUMMARY.to_string()),
    };

    let derived_phrase = Zeroizing::new(reply.phrase.clone());
    wrap_hardware_derived_seed_in_vault(&wallet.vault, &wallet.data_dir, derived_phrase, &metadata)
        .map_err(hw_err_to_app)?;

    wallet.stop_session().await;
    let _ = wallet.ensure_open_session(&runtime, false).await;

    Ok(HardwareDeriveResultDto {
        wallet_id: reply.wallet_id.clone(),
        private_address: reply.private_address.clone(),
        public_address: reply.public_address.clone(),
        custody: metadata,
    })
}

#[tauri::command]
pub async fn shielded_wallet_ephemeral_vaults(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<EphemeralVaultsResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(EphemeralVaultsResponseDto {
            status: "unavailable".to_string(),
            reason: Some(err.to_string()),
            vaults: Vec::new(),
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.ephemeral_vaults();
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Ephemeral vaults worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_sweep_ephemeral(
    request: SweepEphemeralRequestDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<SweepEphemeralResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if !crate::funds::confirm_owner_for(
        &app,
        "Confirm it's you to sweep ephemeral funds back to your shielded 0zk address.",
    )
    .await?
    {
        return Err(AppError::Vault(
            "Owner verification was canceled, so the ephemeral sweep was not sent.".to_string(),
        ));
    }
    wallet.ensure_open_session(&runtime, true).await?;

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let own_0zk = live.opened.private_address.clone();

    // Fail-closed BEFORE calling engine if caller passed any destination (refuses 0x EOA).
    if let Some(ref dest) = request.destination_private_address
        && let Err(err) = validate_sweep_destination_is_0zk(dest, &own_0zk)
    {
        *guard = Some(live);
        return Err(hw_err_to_app(err));
    }

    let addr_idx = request.address_index;
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.sweep_ephemeral(addr_idx);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Sweep ephemeral worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    drop(guard);

    let receipt = res?.ok_or_else(|| {
        AppError::Runtime(
            "This cloak-wallet build does not expose sweepEphemeral yet. Stage the Phase 4B engine binary first."
                .to_string(),
        )
    })?;

    // Fail-closed post-check: refuse any receipt whose destination is not our own 0zk address.
    validate_sweep_destination_is_0zk(&receipt.destination_private_address, &own_0zk)
        .map_err(hw_err_to_app)?;
    Ok(receipt)
}

#[tauri::command]
pub async fn shielded_wallet_privacy_audit(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
) -> Result<PrivacyAuditResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(PrivacyAuditResponseDto {
            status: "unavailable".to_string(),
            reason: Some(err.to_string()),
            report: None,
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.privacy_audit();
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Privacy audit worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

#[tauri::command]
pub async fn shielded_wallet_lean_pcs_prove_whir(
    runtime: State<'_, Arc<CloakRuntime>>,
    wallet: State<'_, Arc<ShieldedWalletManager>>,
    request: LeanPcsWhirRequestDto,
) -> Result<LeanPcsWhirResponseDto, AppError> {
    wallet.ensure_dev_enabled()?;
    if let Err(err) = wallet.ensure_open_session(&runtime, false).await {
        return Ok(LeanPcsWhirResponseDto {
            status: "unavailable".to_string(),
            reason: Some(err.to_string()),
            result: None,
        });
    }

    let mut guard = wallet.session.lock().await;
    let Some(mut live) = guard.take() else {
        return Err(AppError::Runtime("Wallet session is not open.".to_string()));
    };
    let (mut live, res) = tokio::task::spawn_blocking(move || {
        let r = live.client.lean_pcs_prove_whir(&request);
        (live, r)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("leanPCS WHIR worker failed: {e}")))?;

    if live.client.is_alive() {
        *guard = Some(live);
    }
    res
}

// ---------------------------------------------------------------------------
// Cross-Platform Unit Tests (macOS + Windows CI)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // --- 1. SHA-256 Fail-Closed Verification ---

    #[test]
    fn sidecar_sha256_fails_closed_on_missing_or_mismatched_hash() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("cloak-wallet.exe");
        fs::write(&bin, b"signed-cloak-wallet-payload").unwrap();
        let good_hash = hex::encode(Sha256::digest(b"signed-cloak-wallet-payload"));

        // Missing expected digest -> refused
        assert!(verify_sidecar_sha256(&bin, None).is_err());
        // Invalid hex -> refused
        assert!(verify_sidecar_sha256(&bin, Some("not-hex")).is_err());
        // Wrong hash -> refused
        assert!(verify_sidecar_sha256(&bin, Some(&"0".repeat(64))).is_err());
        // Exact match -> verified
        let verified = verify_sidecar_sha256(&bin, Some(&good_hash)).unwrap();
        assert_eq!(verified.sha256_hex, good_hash);

        // Manifest parsing
        let manifest = format!("{good_hash}  cloak-wallet-x86_64-pc-windows-msvc.exe\n");
        assert_eq!(
            parse_checksum_manifest(&manifest, "cloak-wallet-x86_64-pc-windows-msvc.exe")
                .as_deref(),
            Some(good_hash.as_str())
        );
    }

    // --- 2. SecurityProfile + Tor Fail-Closed Policy ---

    #[test]
    fn security_profile_network_policy_is_fail_closed() {
        let tor = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9050);

        // Local Only hard-blocks all network even when Tor is available.
        assert_eq!(
            resolve_network_policy(CoreSecurityProfile::LocalOnly, true, Some(tor)).unwrap(),
            WalletNetworkPolicy::Offline
        );

        // Anon Private Cloud requires Tor; fails closed without it.
        assert!(resolve_network_policy(CoreSecurityProfile::AnonCloud, true, None).is_err());
        assert_eq!(
            resolve_network_policy(CoreSecurityProfile::AnonCloud, true, Some(tor)).unwrap(),
            WalletNetworkPolicy::TorSocks5(tor)
        );

        // Private Cloud prefers Tor, fails closed if token_tor is ON and Tor is down,
        // and surfaces DirectDegraded only when token_tor is explicitly OFF.
        assert_eq!(
            resolve_network_policy(CoreSecurityProfile::PrivateCloud, false, Some(tor)).unwrap(),
            WalletNetworkPolicy::TorSocks5(tor)
        );
        assert!(resolve_network_policy(CoreSecurityProfile::PrivateCloud, true, None).is_err());
        assert_eq!(
            resolve_network_policy(CoreSecurityProfile::PrivateCloud, false, None).unwrap(),
            WalletNetworkPolicy::DirectDegraded
        );
    }

    // --- 3. Loopback Tunnel Allowlist & SOCKS5 ATYP=0x03 Remote DNS ---

    #[test]
    fn parse_connect_host_enforces_443_and_valid_domain() {
        assert_eq!(
            parse_connect_host_443(b"CONNECT Ethereum-RPC.PublicNode.com:443 HTTP/1.1\r\nHost: x"),
            Some("ethereum-rpc.publicnode.com".to_string())
        );
        assert_eq!(
            parse_connect_host_443(b"CONNECT ethereum-rpc.publicnode.com:80 HTTP/1.1"),
            None
        );
        assert_eq!(
            parse_connect_host_443(b"GET https://ethereum-rpc.publicnode.com HTTP/1.1"),
            None
        );
        assert_eq!(
            parse_connect_host_443(b"CONNECT 127.0.0.1:443 HTTP/1.1"),
            None
        );
    }

    #[tokio::test]
    async fn tunnel_enforces_host_allowlist_and_forwards_over_socks5_remote_dns() {
        // Spawn a mock RFC 1928/1929 SOCKS5 server that asserts METHOD=0x02 (IsolateSOCKSAuth),
        // records RFC 1929 credentials & ATYP=0x03 domains across two requests, and echoes bytes.
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
        let seen_clone = Arc::clone(&seen);

        let socks_task = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut s, _)) = socks_listener.accept().await {
                    let mut greet = [0u8; 3];
                    s.read_exact(&mut greet).await.unwrap();
                    assert_eq!(greet, [0x05, 0x01, 0x02]);
                    s.write_all(&[0x05, 0x02]).await.unwrap();

                    // RFC 1929 username/password subnegotiation
                    let mut auth_hdr = [0u8; 2];
                    s.read_exact(&mut auth_hdr).await.unwrap();
                    assert_eq!(auth_hdr[0], 0x01);
                    let mut user = vec![0u8; auth_hdr[1] as usize];
                    s.read_exact(&mut user).await.unwrap();
                    let mut plen = [0u8; 1];
                    s.read_exact(&mut plen).await.unwrap();
                    let mut pass = vec![0u8; plen[0] as usize];
                    s.read_exact(&mut pass).await.unwrap();
                    s.write_all(&[0x01, 0x00]).await.unwrap();

                    let mut req_hdr = [0u8; 5];
                    s.read_exact(&mut req_hdr).await.unwrap();
                    assert_eq!(&req_hdr[..4], &[0x05, 0x01, 0x00, 0x03]); // ATYP=0x03 domain!
                    let len = req_hdr[4] as usize;
                    let mut domain = vec![0u8; len];
                    s.read_exact(&mut domain).await.unwrap();
                    let mut port_be = [0u8; 2];
                    s.read_exact(&mut port_be).await.unwrap();
                    assert_eq!(u16::from_be_bytes(port_be), 443);
                    seen_clone.lock().unwrap().push((
                        String::from_utf8(user).unwrap(),
                        String::from_utf8(pass).unwrap(),
                        String::from_utf8(domain).unwrap(),
                    ));

                    // Reply success with 127.0.0.1:0
                    s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                        .await
                        .unwrap();

                    let mut payload = [0u8; 4];
                    s.read_exact(&mut payload).await.unwrap();
                    s.write_all(&payload).await.unwrap();
                }
            }
        });

        let mut allowed = HashSet::new();
        allowed.insert("ppoi.fdi.network".to_string());
        let tunnel = ShieldedWalletTunnel::start(allowed, TunnelUpstream::TorSocks5(socks_addr))
            .await
            .unwrap();

        // 1) Disallowed host -> 403 Forbidden
        let mut denied = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .unwrap();
        denied
            .write_all(b"CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n")
            .await
            .unwrap();
        let mut resp = vec![0u8; 64];
        let n = denied.read(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 403"));

        // 2) First allowlisted host with default tag -> 200 via IsolateSOCKSAuth + remote DNS
        let mut ok_conn = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .unwrap();
        ok_conn
            .write_all(
                b"CONNECT ppoi.fdi.network:443 HTTP/1.1\r\nHost: ppoi.fdi.network:443\r\n\r\n",
            )
            .await
            .unwrap();
        let mut ok_resp = vec![0u8; 64];
        let n = ok_conn.read(&mut ok_resp).await.unwrap();
        assert!(String::from_utf8_lossy(&ok_resp[..n]).starts_with("HTTP/1.1 200"));
        ok_conn.write_all(b"PING").await.unwrap();
        let mut echo = [0u8; 4];
        ok_conn.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"PING");

        // 3) Second allowlisted host with Proxy-Authorization circuit tag -> distinct credentials
        let auth_hdr = BASE64.encode("swap-circuit-7:x");
        let mut ok_conn2 = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .unwrap();
        ok_conn2
            .write_all(
                format!(
                    "CONNECT ppoi.fdi.network:443 HTTP/1.1\r\nHost: ppoi.fdi.network:443\r\nProxy-Authorization: Basic {auth_hdr}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let n = ok_conn2.read(&mut ok_resp).await.unwrap();
        assert!(String::from_utf8_lossy(&ok_resp[..n]).starts_with("HTTP/1.1 200"));
        ok_conn2.write_all(b"PONG").await.unwrap();
        ok_conn2.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"PONG");

        socks_task.await.unwrap();
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[0].0.starts_with("sw-cloak-"));
        assert!(recorded[1].0.starts_with("sw-swap-circuit-7-"));
        assert_ne!(recorded[0].0, recorded[1].0);
        assert_ne!(recorded[0].1, recorded[1].1);
        assert_eq!(recorded[0].2, "ppoi.fdi.network");
        assert_eq!(recorded[1].2, "ppoi.fdi.network");
        tunnel.stop();
    }

    #[test]
    fn sidecar_proxy_env_omits_all_proxy_and_sets_artifact_and_no_proxy_ports() {
        let online = build_sidecar_proxy_env(Some(41_000), Some(8545), 52_000);
        assert!(online.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:41000"));
        assert!(!online.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(online.iter().any(|(k, v)| *k == "CLOAK_WALLET_ARTIFACT_PORT" && v == "52000"));
        let expected_no_proxy =
            "127.0.0.1:8545,localhost:8545,127.0.0.1:52000,localhost:52000";
        assert!(online.iter().any(|(k, v)| *k == "CLOAK_WALLET_NO_PROXY" && v == expected_no_proxy));
        assert!(online.iter().any(|(k, v)| *k == "NO_PROXY" && v == expected_no_proxy));

        let offline = build_sidecar_proxy_env(None, None, 53_000);
        assert!(offline.iter().any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://127.0.0.1:9"));
        assert!(offline.iter().any(|(k, v)| *k == "HTTP_PROXY" && v == "http://127.0.0.1:9"));
        assert!(!offline.iter().any(|(k, _)| *k == "ALL_PROXY"));
        assert!(offline.iter().any(|(k, v)| *k == "CLOAK_WALLET_ARTIFACT_PORT" && v == "53000"));
    }

    #[test]
    fn phase2_parsers_accept_verbatim_engine_protocol_rs_payloads() {
        let pool_json = json!({
            "ok": {
                "chainId": 1,
                "asOfUnix": 1_765_000_000i64,
                "staleAfterSeconds": 900,
                "buckets": [{
                    "tokenSymbol": "USDC",
                    "bucketAmountDecimal": "100",
                    "depositCount": 14,
                    "exitCount": 9,
                    "windowDays": 30
                }],
                "isDistinctDepositorEstimate": false,
                "disclaimer": "Engine pool disclaimer"
            }
        })
        .to_string();
        let notes_json = json!({
            "ok": {
                "chainId": 1,
                "asOfBlock": 21_500_000u64,
                "asOfUnix": 1_765_000_000i64,
                "notes": [
                    {
                        "id": "note-poi",
                        "tokenSymbol": "ETH",
                        "amountDecimal": "0.1",
                        "chainId": 1,
                        "lockReason": {
                            "kind": "poiStandby",
                            "remainingSeconds": 1800,
                            "standbyEndsAtUnix": 1_765_001_800i64
                        },
                        "receivedAtUnix": 1_764_998_200i64,
                        "commitmentPrefix": "0xabcd1234"
                    },
                    {
                        "id": "note-spent",
                        "tokenSymbol": "ETH",
                        "amountDecimal": "0.5",
                        "chainId": 1,
                        "lockReason": { "kind": "spent" },
                        "receivedAtUnix": 1_764_900_000i64,
                        "commitmentPrefix": "0xdeadbeef"
                    }
                ]
            }
        })
        .to_string();
        let activity_json = json!({
            "ok": {
                "chainId": 1,
                "asOfUnix": 1_765_000_000i64,
                "isEncryptedAtRest": true,
                "entries": [{
                    "id": "act-1",
                    "kind": "transfer",
                    "tokenSymbol": "USDC",
                    "amountDecimal": "25.5",
                    "feeDecimal": "0.15",
                    "status": "confirmed",
                    "timestampUnix": 1_765_000_000i64,
                    "txHash": "0xfeedface",
                    "counterpartyLabel": "0zk1...9999",
                    "broadcastMode": "broadcaster"
                }]
            }
        })
        .to_string();

        let mock = MockEngineTransport::new(vec![
            vec![pool_json.as_str()],
            vec![notes_json.as_str()],
            vec![activity_json.as_str()],
        ]);
        let mut client = ShieldedEngineClient::new(Box::new(mock));

        let pool = client.pool_stats(ShieldedWalletNetwork::Ethereum).unwrap();
        assert_eq!(pool.status, Phase2DataStatus::Available);
        assert_eq!(pool.buckets.len(), 1);
        assert_eq!(pool.buckets[0].symbol, "USDC");
        assert_eq!(pool.buckets[0].amount_units, "100000000");
        assert_eq!(pool.buckets[0].deposit_count, 14);
        assert_eq!(pool.buckets[0].withdraw_count, 9);
        assert_eq!(pool.total_shielded_events, 23);
        assert_eq!(pool.disclaimer, "Engine pool disclaimer");

        let notes = client.notes_and_utxos().unwrap();
        assert_eq!(notes.status, Phase2DataStatus::Available);
        assert_eq!(notes.as_of_block, Some(21_500_000));
        assert_eq!(notes.notes.len(), 1, "spent notes must be filtered out");
        assert_eq!(notes.notes[0].symbol, "ETH");
        assert_eq!(notes.notes[0].amount_units, "100000000000000000");
        assert_eq!(notes.notes[0].lock_state, NoteLockState::PoiStandby);
        assert!(notes.notes[0].unlocks_at.is_some());
        assert_eq!(notes.notes[0].commitment_short.as_deref(), Some("0xabcd1234"));

        let activity = client.activity_history().unwrap();
        assert_eq!(activity.status, Phase2DataStatus::Available);
        assert_eq!(activity.entries.len(), 1);
        assert_eq!(activity.entries[0].symbol, "USDC");
        assert_eq!(activity.entries[0].amount_units, "25500000");
        assert_eq!(activity.entries[0].fee_units.as_deref(), Some("150000"));
        assert_eq!(activity.entries[0].counterparty.as_deref(), Some("0zk1...9999"));
        assert_eq!(activity.entries[0].tx_hash.as_deref(), Some("0xfeedface"));
        assert!(activity.entries[0].timestamp.starts_with("2025-"));
    }

    // --- 4. Protocol Framing & Phase 2 Graceful Fallbacks ---

    struct MockEngineTransport {
        sent_lines: Vec<String>,
        responses: VecDeque<Vec<String>>,
        alive: bool,
    }

    impl MockEngineTransport {
        fn new(responses: Vec<Vec<&str>>) -> Self {
            Self {
                sent_lines: Vec::new(),
                responses: responses
                    .into_iter()
                    .map(|batch| batch.into_iter().map(String::from).collect())
                    .collect(),
                alive: true,
            }
        }
    }

    impl WalletEngineTransport for MockEngineTransport {
        fn request(
            &mut self,
            request_line: Zeroizing<Vec<u8>>,
            on_progress: Option<&ProgressSink>,
        ) -> Result<Value, EngineCallError> {
            self.sent_lines
                .push(String::from_utf8_lossy(&request_line).to_string());
            let batch = self
                .responses
                .pop_front()
                .ok_or_else(|| EngineCallError::Transport("unexpected request".into()))?;
            for line in batch {
                match parse_engine_line(line.as_bytes()).map_err(EngineCallError::Transport)? {
                    EngineLine::Progress(evt) => {
                        if let Some(sink) = on_progress {
                            sink(evt);
                        }
                    }
                    EngineLine::Ok(val) => return Ok(val),
                    EngineLine::Error(f) => return Err(EngineCallError::Failure(f)),
                }
            }
            Err(EngineCallError::Transport("missing final line".into()))
        }

        fn is_alive(&mut self) -> bool {
            self.alive
        }

        fn stop(&mut self) {
            self.alive = false;
        }
    }

    #[test]
    fn engine_client_speaks_protocol_rs_and_handles_phase2_unavailable_gracefully() {
        let quote_ok = r#"{"ok":{"action":{"kind":"deposit","token":null,"amount":"100000000000000000"},"protocolFee":"250000000000000","arrives":"99750000000000000","networkFee":"2100000000000000","transactions":[{"gasLimit":"210000","maxFeePerGas":"10000000000","maxPriorityFeePerGas":"1000000000"}]}}"#;
        let sent_ok = r#"{"ok":{"transactions":["0xabc123"],"snapshot":{"block":42,"private":[],"public":[]}}}"#;
        let invalid_req =
            r#"{"error":{"code":"invalid-request","message":"The request could not be read."}}"#;

        let mock = MockEngineTransport::new(vec![
            vec![r#"{"ok":{"phrase":"word1 word2"}}"#],
            vec![
                r#"{"progress":{"block":10,"target":42}}"#,
                r#"{"ok":{"block":42,"private":[],"public":[]}}"#,
            ],
            vec![quote_ok],
            vec![r#"{"progress":{"step":"proving"}}"#, sent_ok],
            // poolStats + pool_stats both unsupported on Phase 1 engine -> graceful Unavailable
            vec![invalid_req],
            vec![invalid_req],
            // notesAndUtxos supported on Phase 2 engine
            vec![
                r#"{"ok":{"asOfBlock":42,"notes":[{"id":"n1","token":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","symbol":"USDC","decimals":6,"amountUnits":"100000000","lockState":"poiStandby","lockReason":"Waiting for 1-hour Private Proof of Innocence standby window."}]}}"#,
            ],
        ]);

        let mut client = ShieldedEngineClient::new(Box::new(mock));
        assert_eq!(*client.phrase().unwrap(), "word1 word2");

        let progress_seen = Arc::new(Mutex::new(Vec::<ShieldedProgressEventDto>::new()));
        let sink_ref = Arc::clone(&progress_seen);
        let sink = move |evt: ShieldedProgressEventDto| sink_ref.lock().unwrap().push(evt);
        let snap = client.sync(Some(&sink)).unwrap();
        assert_eq!(snap.block, 42);

        let action = ShieldedAction::Deposit {
            token: None,
            amount: "100000000000000000".to_string(),
        };
        let (quote, raw) = client.quote(&action).unwrap();
        assert_eq!(quote.arrives, "99750000000000000");

        let sent = client.send(&raw, Some(&sink)).unwrap();
        assert_eq!(sent.transactions, vec!["0xabc123"]);
        assert_eq!(progress_seen.lock().unwrap().len(), 2);

        // Phase 2 pool_stats falls back gracefully without killing engine
        let pool = client.pool_stats(ShieldedWalletNetwork::Ethereum).unwrap();
        assert_eq!(pool.status, Phase2DataStatus::Unavailable);
        assert!(client.is_alive());

        // Phase 2 notes_and_utxos parses cleanly when available
        let notes = client.notes_and_utxos().unwrap();
        assert_eq!(notes.status, Phase2DataStatus::Available);
        assert_eq!(notes.notes.len(), 1);
        assert_eq!(notes.notes[0].lock_state, NoteLockState::PoiStandby);
    }

    // --- 5. 30s Sequence-Guarded Clipboard Auto-Clear ---

    struct MockClipboard {
        seq: AtomicU64,
        contents: Mutex<Option<String>>,
    }

    impl MockClipboard {
        fn new() -> Self {
            Self {
                seq: AtomicU64::new(1),
                contents: Mutex::new(None),
            }
        }

        fn external_copy(&self, text: &str) {
            *self.contents.lock().unwrap() = Some(text.to_string());
            self.seq.fetch_add(1, Ordering::SeqCst);
        }

        fn text(&self) -> Option<String> {
            self.contents.lock().unwrap().clone()
        }
    }

    impl ClipboardBacking for MockClipboard {
        fn write_secret(&self, text: &str, _sensitive: bool) -> Result<u64, String> {
            *self.contents.lock().unwrap() = Some(text.to_string());
            Ok(self.seq.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_marker(&self) -> u64 {
            self.seq.load(Ordering::SeqCst)
        }

        fn clear(&self) -> Result<(), String> {
            *self.contents.lock().unwrap() = None;
            self.seq.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn clipboard_auto_clear_respects_sequence_number_discipline() {
        let backing = Arc::new(MockClipboard::new());
        let guard = Arc::new(ShieldedClipboardGuard::new(
            backing.clone(),
            Duration::from_millis(25),
        ));

        // 1) Untouched copy gets cleared after delay.
        guard.copy_with_auto_clear("secret-phrase", true).unwrap();
        assert_eq!(backing.text().as_deref(), Some("secret-phrase"));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(backing.text(), None);

        // 2) If user copies something else before delay expires, timer must NOT wipe it!
        guard.copy_with_auto_clear("secret-phrase-2", true).unwrap();
        backing.external_copy("user-unrelated-text");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(backing.text().as_deref(), Some("user-unrelated-text"));

        // 3) Immediate clear_now_if_owned clears owned secret immediately.
        guard.copy_with_auto_clear("0zk1234", false).unwrap();
        assert!(guard.clear_now_if_owned());
        assert_eq!(backing.text(), None);
    }

    // --- 6. CSV Formula Injection & Redacted-by-Default Export ---

    #[test]
    fn csv_export_neutralizes_formula_injection_and_redacts_by_default() {
        assert_eq!(
            csv_safe_cell("=HYPERLINK(\"http://evil\")"),
            "\"'=HYPERLINK(\"\"http://evil\"\")\""
        );
        assert_eq!(csv_safe_cell("+1+1"), "'+1+1");
        assert_eq!(csv_safe_cell("-CMD|'/C calc'!A0"), "'-CMD|'/C calc'!A0");
        assert_eq!(csv_safe_cell("@SUM(A1:A2)"), "'@SUM(A1:A2)");
        assert_eq!(csv_safe_cell("  =1+1"), "'  =1+1");
        assert_eq!(csv_safe_cell("USDC"), "USDC");

        let entries = vec![ShieldedActivityEntryDto {
            id: "a1".to_string(),
            timestamp: "2026-12-06T03:00:00Z".to_string(),
            kind: "withdraw".to_string(),
            token: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_string()),
            symbol: "USDC".to_string(),
            decimals: 6,
            amount_units: "100000000".to_string(),
            fee_units: Some("250000".to_string()),
            counterparty: Some("0x1111222233334444555566667777888899990000".to_string()),
            tx_hash: Some("0xdeadbeef".to_string()),
            block_number: Some(26_559_011),
            status: "confirmed".to_string(),
            memo: Some("=SUM(A1:A9)".to_string()),
        }];

        let redacted = format_activity_csv(&entries, false);
        assert!(redacted.contains("[REDACTED]"));
        assert!(!redacted.contains("0x11112222"));
        assert!(!redacted.contains("0xdeadbeef"));
        assert!(!redacted.contains("SUM"));

        let unredacted = format_activity_csv(&entries, true);
        assert!(unredacted.contains("0x1111222233334444555566667777888899990000"));
        assert!(unredacted.contains("'=SUM(A1:A9)"));
    }

    // --- 7. Phase 3B Multi-Chain Allowlist & JSON-RPC Framing / Graceful Fallbacks ---

    #[test]
    fn phase3_multichain_configs_allowlist_canonical_rpc_and_bridge_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let dummy = dir.path().join("test-chain.json");

        let arb = ShieldedWalletNetwork::Arbitrum
            .build_config(&dummy)
            .unwrap();
        assert_eq!(arb.network_json["chainID"], json!(42_161u64));
        assert!(
            arb.allowed_hosts
                .contains("arbitrum-one-rpc.publicnode.com")
        );
        assert!(arb.allowed_hosts.contains("api.cow.fi"));
        assert!(arb.allowed_hosts.contains("app.across.to"));

        let base = ShieldedWalletNetwork::Base.build_config(&dummy).unwrap();
        assert_eq!(base.network_json["chainID"], json!(8_453u64));
        assert!(base.allowed_hosts.contains("base-rpc.publicnode.com"));
        assert!(base.allowed_hosts.contains("iris-api.circle.com"));

        let arc = ShieldedWalletNetwork::Arc.build_config(&dummy).unwrap();
        assert_eq!(arc.network_json["chainID"], json!(5_042u64));
        assert!(arc.allowed_hosts.contains("rpc.arc.network"));
    }

    #[test]
    fn phase3_rpc_client_handles_graceful_fallback_and_alias_routing() {
        use crate::shielded_phase3::{PrivateAiFundingTarget, ShieldedChainId};

        let ai_ok = json!({
            "ok": {
                "quote": {
                    "quoteId": "ai-alias-1",
                    "target": "zkapi_eth",
                    "sourceChainId": 1,
                    "destinationChainId": 1,
                    "sourceTokenSymbol": "ETH",
                    "sourceAmountDecimal": "0.025",
                    "destinationTokenSymbol": "ETH",
                    "freshEphemeralAddress": "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
                    "addressIndex": 1,
                    "isolatedTorCircuitId": "tor-circ-12345678",
                    "routeSummary": "Ethereum Shielded ETH -> zkAPI Ephemeral ETH",
                    "estimatedAiCreditsUsd": "62.50",
                    "minReceivedDecimal": "0.0245",
                    "feeDecimal": "0.0005",
                    "chainlinkReferenceRateDecimal": "1.0",
                    "chainlinkOracle": {
                        "feedAddress": "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419",
                        "pairLabel": "ETH / ETH",
                        "referenceRateDecimal": "1.0",
                        "updatedAtUnix": 1780000000,
                        "heartbeatSeconds": 3600
                    },
                    "expiresAtUnix": 1780000300,
                    "exactQuoteSha256": "deadbeef"
                }
            }
        })
        .to_string();

        let transport = MockEngineTransport::new(vec![
            vec![r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#],
            vec![r#"{"error":{"code":"unknown-op","message":"unknown op"}}"#],
            vec![r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#],
            vec![r#"{"error":{"code":"unknown-op","message":"unknown op"}}"#],
            vec![r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#],
            vec![ai_ok.as_str()],
        ]);

        let mut client = ShieldedEngineClient::new(Box::new(transport));
        let chains = client.supported_chains().unwrap();
        assert_eq!(chains.status, Phase2DataStatus::Unavailable);
        assert!(chains.is_fallback_catalog);
        assert!(
            chains
                .chains
                .iter()
                .any(|c| c.chain_id == ShieldedChainId::Base)
        );
        assert!(
            chains
                .chains
                .iter()
                .any(|c| c.chain_id == ShieldedChainId::Arc)
        );

        let ai_req = PrivateAiFundQuoteRequestDto {
            target: PrivateAiFundingTarget::ZkapiEth,
            source_chain_id: ShieldedChainId::Ethereum,
            source_token_symbol: "ETH".to_string(),
            source_token_address: None,
            source_amount_decimal: "0.025".to_string(),
            max_slippage_bps: 50,
            require_isolated_tor_circuit: true,
            destination_deposit_address: None,
        };
        let quote = client
            .private_ai_fund_quote(&ai_req)
            .unwrap()
            .expect("alias quote parsed");
        assert_eq!(quote.quote_id, "ai-alias-1");
        assert_eq!(quote.target, PrivateAiFundingTarget::ZkapiEth);
    }

    // --- 8. Phase 4C Hardware Custody, Ephemeral Vault Sweep & Privacy Audit RPC Parity ---

    #[test]
    fn phase4_rpc_client_handles_hardware_ephemeral_audit_and_graceful_fallbacks() {
        let invalid_req = r#"{"error":{"code":"invalid-request","message":"unknown op"}}"#;
        let hw_devices_ok = json!({
            "ok": {
                "usbOnly": true,
                "bluetoothBlocked": true,
                "custodyModel": "hardware_derived_software",
                "challengeMessage": hardware_challenge_message(0),
                "derivationPath": "m/44'/60'/0'/0/0",
                "minimumVersions": HardwareMinimumVersionsDto::default(),
                "devices": [{
                    "deviceId": "usb-ledger-1",
                    "vendor": "ledger",
                    "model": "nano_x",
                    "transport": "usb_hid",
                    "firmwareVersion": "2.2.4",
                    "appVersion": "1.12.0",
                    "versionAllowed": true,
                    "blockReason": null
                }],
                "disclosureSummary": HW_DISCLOSURE_SUMMARY
            }
        })
        .to_string();
        let hw_derive_ok = json!({
            "ok": {
                "phrase": "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                "walletID": "hw-wlt-01",
                "privateAddress": "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd",
                "publicAddress": "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
                "custodyModel": "hardware_derived_software"
            }
        })
        .to_string();
        let vaults_ok = json!({
            "ok": {
                "vaults": [{
                    "addressIndex": 1,
                    "ephemeralAddress": "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
                    "target": "veniceBaseUsdc",
                    "destinationChainId": 8453,
                    "tokenSymbol": "USDC",
                    "fundedAmountDecimal": "25.00",
                    "liveUsdcDecimal": "12.40",
                    "liveEthDecimal": "0.0005",
                    "fundingTxHash": "0xaa11",
                    "createdAtUnix": 1780000100,
                    "status": "funded"
                }]
            }
        })
        .to_string();
        let sweep_ok = json!({
            "ok": {
                "addressIndex": 1,
                "ephemeralAddress": "0x742d35Cc6634C0532925a3b844Bc454e4438f44e",
                "sweptTokenSymbol": "USDC",
                "sweptAmountDecimal": "12.40",
                "destinationPrivateAddress": "0zk1qy9f8c2a4d71e5082a9b1407c3e6812d9a44f7c108e29b31654a90cd",
                "txHash": "0xbb22",
                "status": "swept"
            }
        })
        .to_string();
        let audit_ok = json!({
            "ok": {
                "chainId": 1,
                "auditedAtUnix": 1780000200,
                "stateFileEncryptedV2": true,
                "statePermissionsOctal": "0600",
                "opaqueStateFilename": true,
                "artifactsVerifiedCount": 6,
                "artifactsTotalPinned": 6,
                "tamperedArtifactPaths": [],
                "rpcQuorumCount": 3,
                "rpcQuorumAgreed": true,
                "chainlinkLive": true,
                "ethUsdPrice": "2500.10",
                "usdcUsdPrice": "1.0001",
                "oracleAgeSeconds": 42,
                "poiPosture": "enforced",
                "tlsResumptionDisabled": true,
                "ephemeralVaultCount": 1,
                "ephemeralReuseCount": 0,
                "mainEoaCollisionCount": 0,
                "consumedQuoteCount": 1
            }
        })
        .to_string();

        let transport = MockEngineTransport::new(vec![
            // hardwareDevices falls back from camelCase -> snake_case
            vec![invalid_req],
            vec![hw_devices_ok.as_str()],
            // hardwareDeriveWallet succeeds on camelCase
            vec![hw_derive_ok.as_str()],
            // ephemeralVaults succeeds
            vec![vaults_ok.as_str()],
            // sweepEphemeral succeeds
            vec![sweep_ok.as_str()],
            // privacyAudit succeeds
            vec![audit_ok.as_str()],
            // Graceful unavailable when engine lacks op
            vec![invalid_req],
            vec![invalid_req],
        ]);
        let mut client = ShieldedEngineClient::new(Box::new(transport));

        let hw = client.hardware_devices(0).unwrap().expect("hw devices");
        assert!(hw.usb_only);
        assert!(hw.bluetooth_blocked);
        assert_eq!(hw.devices.len(), 1);
        assert_eq!(hw.devices[0].model, "nano_x");

        let derive_req = HardwareDeriveRequestDto {
            vendor: "ledger".into(),
            model: "nano_x".into(),
            transport: "usb_hid".into(),
            firmware_version: "2.2.4".into(),
            app_version: Some("1.12.0".into()),
            account_index: 0,
            device_address: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".into(),
            signature_hex: format!("0x{}", "cd".repeat(65)),
            disclosure_acknowledged: true,
        };
        let derived = client
            .hardware_derive_wallet(&derive_req)
            .unwrap()
            .expect("derived wallet");
        assert_eq!(derived.wallet_id, "hw-wlt-01");
        assert!(derived.private_address.starts_with("0zk"));

        let vaults = client.ephemeral_vaults().unwrap();
        assert_eq!(vaults.status, "available");
        assert_eq!(vaults.vaults.len(), 1);
        assert_eq!(vaults.vaults[0].address_index, 1);

        let swept = client.sweep_ephemeral(1).unwrap().expect("swept");
        assert_eq!(swept.status, "swept");
        assert!(
            validate_sweep_destination_is_0zk(
                &swept.destination_private_address,
                &derived.private_address
            )
            .is_ok()
        );

        let audit = client.privacy_audit().unwrap();
        assert_eq!(audit.status, "available");
        let rep = audit.report.expect("audit report");
        assert!(rep.state_file_encrypted_v2);
        assert!(rep.tls_resumption_disabled);
        assert_eq!(rep.ephemeral_reuse_count, 0);
        assert_eq!(rep.main_eoa_collision_count, 0);

        let unavailable = client.privacy_audit().unwrap();
        assert_eq!(unavailable.status, "unavailable");
        assert!(unavailable.report.is_none());
    }
}
