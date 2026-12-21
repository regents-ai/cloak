//! Verified custody sidecar supervisor (`cloak-wallet` + `cloak-zcash-wallet`),
//! Private Funds Tor-only SOCKS5 proxy enforcement, bounded deadlock-free stdio JSON-RPC
//! framing, hard lifecycle teardown, USB HID hardware scanning, Tor ENS resolution,
//! `.cloakvault`/seed recovery, and honest 11-rail runtime status probing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::ops::Deref;
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt as _;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, compiler_fence};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use chrono::Utc;
#[cfg(unix)]
use cloak_core::TorSocksResolver;
use cloak_core::approval_contract::{
    ApprovalStage, ExecutionRevalidationInput, verify_approval_binding_for_execution,
};
use cloak_core::credentials::{EncryptedCredentialStore, keccak256};
use cloak_core::hardware_policy::{
    HardwareTransport, HardwareVendor, evaluate_hardware_policy, hardware_challenge_message,
    hardware_derivation_path,
};
use cloak_core::seal_exec::verify_backup_file;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::{
    env_override_binary, locate_bundled_manifest, locate_installed_sidecar, resolve_sidecar_path,
    verify_sidecar_against_manifest, verify_sidecar_before_spawn,
};
use cloak_core::starfish::StarfishArchiveReport;
use cloak_core::starfish_journal::{self, StarfishJournalError, StarfishJournalView};
use cloak_core::starfish_live::StarfishLiveSnapshot;
#[cfg(unix)]
use cloak_core::storage::unix_socket_owned_by_self;
use cloak_core::storage::{
    ProcessJobObject, SecretStore, make_owner_only_dir, reject_symlink_path, spawn_managed_child,
    write_owner_only_atomically,
};
#[cfg(unix)]
use cloak_core::tor::default_tor_unix_socket_path;
use cloak_core::vault::{WalletRecoveryVault, is_valid_evm_address};
use cloak_core::zama::{has_verified_valid_wrapper, load_zama_journal_read_only};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use uuid::Uuid;
use wallet_clear_sign_core::{
    AssetAmount, PrecisionProvenance, RailKind, ReviewPlanV1, ReviewSemantics, TxObservation,
    TxStatus, U256, eip55_checksum, format_exact_decimal, parse_checked_decimal,
    parse_eip55_or_hex_address, sha256_prefixed_jcs, types::UNCERTAIN_DISPATCH_MESSAGE,
};

use super::{is_pool_plan, is_zcash_plan};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, PrivateClearSignPlan, PrivateClearSignRequest, PrivateFundsRailId,
};
use crate::ledger::{ActivityOutcome, AttemptRecord, ClearSignActivityRecord, ProposalRecord};
use crate::service::{DesktopService, ServiceInner, build_policy_snapshot, wire_to_profile};

/// Maximum single stdio JSON response line accepted from a custody sidecar (4 MiB).
pub const MAX_SIDECAR_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Opaque non-secret marker persisted in `DesktopService` metadata so plaintext secrets are
/// never written to SQLite when copying seeds or viewing keys to the OS clipboard.
pub const OWNED_CLIPBOARD_MARKER: &str = "cloak-owned-clipboard-v1";
const MAX_STDERR_TAIL_BYTES: usize = 1024;
const MAX_CONNECT_HEADER_BYTES: usize = 4096;
const MAX_CONNECT_CONNS: usize = 64;
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const BROADCAST_RPC_TIMEOUT: Duration = Duration::from_secs(60);
const PREWARM_RPC_TIMEOUT: Duration = Duration::from_secs(180);
pub const USB_SCAN_UNAVAILABLE: Option<&str> = None;
// Mirrors cloak-wallet's default_allowance_targets. The reply lists only nonzero approvals.
pub const DEFAULT_USDC_SPENDERS: usize = 4;
const TOR_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const CONNECT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const BLACKHOLE_SOCKS5_PROXY: &str = "socks5h://127.0.0.1:9";
const BLACKHOLE_HTTP_PROXY: &str = "http://127.0.0.1:9";
const DEFAULT_ZCASH_TESTNET_ENDPOINT: &str = "https://testnet.zec.rocks:443";
const ZCASH_DB_KEY_AAD: &[u8] = b"regents-cloak/zcash-db-key/v1";
const TOR_UNAVAILABLE_ERR: &str =
    "Private Funds Tor circuit is unavailable; refusing clearnet fallback.";

static NEXT_SIDECAR_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_SIDECAR_COUNT: AtomicUsize = AtomicUsize::new(0);

fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn clear_opt<T>(m: &Mutex<Option<T>>) {
    if let Ok(mut g) = m.lock() {
        *g = None;
    }
}

fn blocked(msg: impl Into<String>) -> ServiceError {
    ServiceError::ExecutionBlocked(msg.into())
}

fn worker_err(msg: impl Into<String>) -> ServiceError {
    ServiceError::Worker(msg.into())
}

fn tor_err(msg: impl Into<String>) -> CustodyBridgeError {
    CustodyBridgeError::TorRequired(msg.into())
}

fn proto_err(msg: impl Into<String>) -> CustodyBridgeError {
    CustodyBridgeError::Protocol(msg.into())
}

fn io_err(msg: impl Into<String>) -> CustodyBridgeError {
    CustodyBridgeError::Io(msg.into())
}

fn rej_err(code: &str, msg: impl Into<String>) -> CustodyBridgeError {
    CustodyBridgeError::SidecarRejected {
        code: code.into(),
        message: msg.into(),
    }
}

fn write_flush(s: &mut impl Write, buf: &[u8]) -> std::io::Result<()> {
    s.write_all(buf)?;
    s.flush()
}

fn j_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn j_nonempty<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    j_str(v, key).map(str::trim).filter(|s| !s.is_empty())
}

fn j_str_or(v: &Value, key: &str, default: &str) -> String {
    j_str(v, key).unwrap_or(default).to_owned()
}

fn j_bool(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn j_str_vec(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn wipe_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid aligned mutable reference inside `buf`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub(crate) fn wipe_string(s: &mut String) {
    // SAFETY: writing zeros preserves valid UTF-8 before clearing length to 0.
    unsafe { wipe_bytes(s.as_bytes_mut()) };
    s.clear();
}

/// String wrapper that redacts `Debug` output and volatile-zeros its buffer on drop.
#[derive(Default)]
pub struct ZeroizingText(String);

impl ZeroizingText {
    pub fn new(inner: String) -> Self {
        Self(inner)
    }

    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl Deref for ZeroizingText {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for ZeroizingText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZeroizingText([REDACTED])")
    }
}

impl Drop for ZeroizingText {
    fn drop(&mut self) {
        wipe_string(&mut self.0);
    }
}

fn wipe_json_strings(val: &mut Value) {
    match val {
        Value::String(s) => wipe_string(s),
        Value::Array(arr) => arr.iter_mut().for_each(wipe_json_strings),
        Value::Object(map) => map.values_mut().for_each(wipe_json_strings),
        _ => {}
    }
}

/// Generates a random 16-byte salt for in-memory clipboard matching.
pub fn random_clipboard_salt() -> [u8; 16] {
    let mut salt = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    salt
}

/// Computes `SHA-256(salt || text)` without persisting or exposing `text`.
pub fn salted_clipboard_digest(salt: &[u8; 16], text: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(text.as_bytes());
    hasher.finalize().into()
}

fn is_blocked_zcash_address(addr: &str) -> bool {
    let low = addr.trim().to_ascii_lowercase();
    const BLOCKED: &[&str] = &[
        "t1",
        "t3",
        "tm",
        "t2",
        "tex1",
        "textest1",
        "zs1",
        "ztestsapling1",
    ];
    !low.is_empty() && BLOCKED.iter().any(|p| low.starts_with(p))
}

fn normalize_lexical(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

fn parse_eip155_chain_id(caip2: &str) -> Option<u64> {
    caip2.trim().strip_prefix("eip155:")?.parse::<u64>().ok()
}

fn encode_erc20_addr_uint(
    selector_hex: &str,
    addr: &str,
    amount_dec: &str,
) -> Result<String, CustodyBridgeError> {
    let bytes =
        parse_eip55_or_hex_address(addr).map_err(|e| rej_err("invalid-address", e.to_string()))?;
    if bytes == [0u8; 20] {
        return Err(rej_err("invalid-address", "Zero EVM address is blocked."));
    }
    let amount = U256::from_ascii_digits(amount_dec.trim())
        .map_err(|e| rej_err("invalid-amount", e.to_string()))?;
    Ok(format!(
        "0x{selector_hex}{}{}{}",
        "0".repeat(24),
        hex::encode(bytes),
        hex::encode(amount.to_be_bytes())
    ))
}

/// Extracts the first `0x` + 64-hex-char transaction hash embedded in a diagnostic string.
pub(crate) fn extract_tx_hash_from_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    (0..=bytes.len().checked_sub(66)?).find_map(|i| {
        (bytes[i] == b'0'
            && matches!(bytes[i + 1], b'x' | b'X')
            && bytes[i + 2..i + 66].iter().all(u8::is_ascii_hexdigit))
        .then(|| text[i..i + 66].to_ascii_lowercase())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustodySidecarKind {
    CloakWallet,
    CloakZcashWallet,
}

impl CustodySidecarKind {
    const ALL: [Self; 2] = [Self::CloakWallet, Self::CloakZcashWallet];

    pub const fn binary_stem(self) -> &'static str {
        match self {
            Self::CloakWallet => "cloak-wallet",
            Self::CloakZcashWallet => "cloak-zcash-wallet",
        }
    }

    pub const fn env_var(self) -> &'static str {
        match self {
            Self::CloakWallet => "CLOAK_WALLET_BIN",
            Self::CloakZcashWallet => "CLOAK_ZCASH_WALLET_BIN",
        }
    }

    pub const fn binary_names(self) -> &'static [&'static str] {
        match (self, cfg!(windows)) {
            (Self::CloakWallet, true) => &["cloak-wallet.exe"],
            (Self::CloakWallet, false) => &["cloak-wallet"],
            (Self::CloakZcashWallet, true) => &["cloak-zcash-wallet.exe"],
            (Self::CloakZcashWallet, false) => &["cloak-zcash-wallet"],
        }
    }

    pub const fn install_rel_dirs(self) -> &'static [&'static str] {
        match self {
            Self::CloakWallet => &[
                "",
                "binaries",
                "../Helpers",
                "../Resources/binaries",
                "../lib/Regents Cloak",
                "../lib/regents-cloak",
                "wallet",
            ],
            Self::CloakZcashWallet => &[
                "",
                "binaries",
                "zcash",
                "runtime-packs/anon_funds_zcash",
                "packs/anon_funds_zcash",
                "../Helpers",
                "../Resources/anon_funds_zcash",
                "../lib/Regents Cloak",
                "../lib/regents-cloak",
            ],
        }
    }

    pub const fn dev_cwd_rel_dirs(self) -> &'static [&'static str] {
        match self {
            Self::CloakWallet => &[
                "wallet/target/release",
                "wallet/target/debug",
                "app/build/Cloak.app/Contents/Helpers",
            ],
            Self::CloakZcashWallet => &[
                "zcash/target/release",
                "zcash/target/debug",
                "packs/anon_funds_zcash",
            ],
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CustodyBridgeError {
    #[error("Custody sidecar not staged ({sidecar}): {detail}")]
    NotStaged { sidecar: String, detail: String },
    #[error("Custody sidecar verification blocked spawn: {0}")]
    IntegrityFailed(String),
    #[error("Private Funds Tor SOCKS5 required: {0}")]
    TorRequired(String),
    #[error("Private Funds posture blocked custody request: {0}")]
    PostureBlocked(String),
    #[error("Custody sidecar rejected request ({code}): {message}")]
    SidecarRejected { code: String, message: String },
    #[error("Custody sidecar I/O error: {0}")]
    Io(String),
    #[error("Custody sidecar protocol error: {0}")]
    Protocol(String),
    #[error("Custody sidecar request timed out: {0}")]
    Timeout(String),
    #[error("Custody sidecar torn down: {0}")]
    TornDown(String),
    #[error("Custody sidecar exited unexpectedly: {0}")]
    ExitedUnexpectedly(String),
}

impl From<CustodyBridgeError> for ServiceError {
    fn from(err: CustodyBridgeError) -> Self {
        match err {
            CustodyBridgeError::NotStaged { .. }
            | CustodyBridgeError::IntegrityFailed(_)
            | CustodyBridgeError::PostureBlocked(_) => Self::ExecutionBlocked(err.to_string()),
            other => Self::Worker(other.to_string()),
        }
    }
}

impl CustodyBridgeError {
    pub fn into_service_error(self) -> ServiceError {
        self.into()
    }

    fn is_pre_broadcast(&self) -> bool {
        match self {
            Self::NotStaged { .. }
            | Self::IntegrityFailed(_)
            | Self::TorRequired(_)
            | Self::PostureBlocked(_) => true,
            Self::SidecarRejected { code, message } => {
                is_definitive_pre_broadcast_code(code, message)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustodySidecarStatus {
    pub kind: CustodySidecarKind,
    pub staged: bool,
    pub verified: bool,
    pub running: bool,
    pub binary_path: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHardwareDevice {
    pub device_id: String,
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    pub app_version: Option<String>,
    pub version_allowed: bool,
    pub block_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareScanReport {
    pub sidecar_staged: bool,
    pub usb_only: bool,
    pub bluetooth_blocked: bool,
    pub challenge_message: String,
    pub derivation_path: String,
    pub devices: Vec<LiveHardwareDevice>,
    pub status_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveAllowanceEntry {
    pub id: String,
    pub chain_id: u64,
    pub token_symbol: String,
    pub token_decimals: u8,
    pub token_address: String,
    pub spender_label: String,
    pub spender_address: String,
    pub allowance_raw: String,
    pub amount_display: String,
    pub state: AllowanceBadgeState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnsResolutionResult {
    pub name: String,
    pub namehash: String,
    pub resolver: String,
    pub address: Option<String>,
    pub stealth_meta_address: Option<String>,
    pub routed_via_isolated_tor: bool,
    pub ccip_used: bool,
    #[serde(default)]
    pub wildcard_used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedRailgunQuote {
    pub chain_id: u64,
    pub action_kind: String,
    pub token_symbol: String,
    pub amount_decimal: String,
    pub recipient: Option<String>,
    pub protocol_fee_atomic: String,
    pub arrives_atomic: String,
    pub network_fee_wei: String,
    pub broadcast_mode: String,
    pub expires_at_unix: i64,
    pub quote_json: Value,
    #[serde(skip)]
    binding: Option<(OpenedWalletSession, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunArtifactStatus {
    pub ready: bool,
    pub cached_circuits: Vec<String>,
    pub missing_circuits: Vec<String>,
    pub pinned_commit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunTokenBalance {
    pub symbol: String,
    pub decimals: u8,
    pub available_decimal: String,
    pub pending_decimal: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailgunWalletSnapshot {
    pub chain_id: u64,
    pub synced_block: u64,
    pub private_balances: Vec<RailgunTokenBalance>,
    pub public_balances: Vec<RailgunTokenBalance>,
    pub notes_total: usize,
    pub notes_spendable: usize,
    pub notes_poi_standby: usize,
    pub notes_in_flight: usize,
    pub artifacts: Option<RailgunArtifactStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocatedEphemeralRecipient {
    pub address_index: u32,
    pub address: String,
    pub purpose: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanPcsStatusSummary {
    pub experimental_enabled: bool,
    pub profile_id: String,
    pub dialect: String,
    pub hiding_mode: String,
    pub is_zero_knowledge: bool,
    pub interoperating_execution_clients: u8,
    pub unsatisfied_production_gates: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedPrivacyPoolsPlan {
    pub op_id: String,
    pub plan_sha256: String,
    pub chain_id: u64,
    pub kind: String,
    pub asset_symbol: String,
    pub amount_decimal: String,
    pub processor_address: String,
    pub recipient: Option<String>,
    pub fee_decimal: String,
    pub fee_symbol: String,
    pub expires_at_unix: i64,
    pub requires_ragequit_ack: bool,
    pub privacy_impact_summary: Option<String>,
    #[serde(skip)]
    binding: Option<(OpenedWalletSession, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsReadiness {
    pub next_action: Option<String>,
    pub trees_loaded_in_memory: bool,
    pub worker_available: bool,
    pub artifacts_ready: bool,
    #[serde(skip)]
    pub in_flight_op_ids: Vec<String>,
    #[serde(default)]
    pub max_spendable_note_by_asset: BTreeMap<String, String>,
    pub spendable_by_asset: BTreeMap<String, String>,
    pub pending_by_asset: BTreeMap<String, String>,
}

impl PrivacyPoolsReadiness {
    fn from_state(state: &Value, chain: u64) -> Result<Self, ServiceError> {
        let mut ready: Self = decode_wallet_view(state)?;
        if state["chainId"] != chain {
            return Err(ServiceError::ExecutionBlocked(
                "Refresh the selected network.".into(),
            ));
        }
        for row in decode_wallet_view::<Vec<Value>>(&state["inFlightOps"])? {
            if matches!(
                row["status"].as_str(),
                Some("in_flight" | "outcome_unknown")
            ) {
                let id: String = decode_wallet_view(&row["opId"])?;
                if id.is_empty() {
                    return Err(ServiceError::Worker("Missing wallet operation ID.".into()));
                }
                ready.in_flight_op_ids.push(id);
            }
        }
        Ok(ready)
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatsSnapshot {
    pub chain_id: u64,
    pub as_of_block: u64,
    pub as_of_unix: i64,
    pub stale_after_seconds: i32,
    pub protocol: String,
    pub tokens: Vec<PoolTokenStats>,
}

impl PoolStatsSnapshot {
    pub fn is_stale(&self) -> bool {
        let age = Utc::now().timestamp().saturating_sub(self.as_of_unix);
        !(0..i64::from(self.stale_after_seconds)).contains(&age)
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolTokenStats {
    pub token_symbol: String,
    pub pool_balance_decimal: String,
    pub deposits_24h: i64,
    pub exits_24h: i64,
}

#[derive(Clone)]
pub struct PrivateQuoteRequest {
    pub source_chain_id: u64,
    pub source_token_symbol: &'static str,
    pub source_amount_decimal: String,
    pub destination_chain_id: u64,
    pub destination_token_symbol: &'static str,
    pub max_slippage_bps: u32,
    pub recipient_address: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateQuotePreview {
    #[serde(alias = "sellTokenSymbol")]
    pub source_token_symbol: String,
    #[serde(alias = "buyTokenSymbol")]
    pub destination_token_symbol: String,
    #[serde(alias = "minBuyAmountDecimal")]
    pub min_received_decimal: String,
    pub fee_decimal: String,
    pub expires_at_unix: i64,
    pub fresh_ephemeral_address: Option<String>,
    pub estimated_ai_credits_usd: Option<String>,
    pub expected_buy_amount_decimal: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralVaultStatus {
    pub address_index: u32,
    pub ephemeral_address: String,
    pub destination_chain_id: u64,
    pub polled_chain_id: Option<u64>,
    pub live_usdc_decimal: String,
    pub live_eth_decimal: String,
    pub live_weth_decimal: Option<String>,
    pub balance_read_failed: bool,
    pub sweep_blocked_reason: Option<String>,
    can_sweep_on_active_network: Option<bool>,
    #[serde(skip)]
    pub sweep_request_id: Option<Uuid>,
}

#[derive(Clone)]
pub struct SweepSimulation {
    pub address_index: u32,
    pub pool: &'static str,
    pub amount_decimal: String,
    pub symbol: &'static str,
}

fn decode_wallet_view<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, ServiceError> {
    T::deserialize(value).map_err(|_| {
        ServiceError::Worker("Incomplete wallet response. Refresh and try again.".into())
    })
}

impl OpenedWalletSession {
    fn is_separate_address(&self, address: &str) -> bool {
        let parse = |s: &str| parse_eip55_or_hex_address(s).ok().filter(|a| *a != [0; 20]);
        self.public_address
            .as_deref()
            .and_then(parse)
            .zip(parse(address))
            .is_some_and(|(owner, other)| owner != other)
    }

    fn sweep_id(&self, vault: &EphemeralVaultStatus) -> Uuid {
        let binding = json!([self.instance_id, self.public_address, self.chain_id, vault]);
        let digest = Sha256::digest(binding.to_string().as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        Uuid::from_bytes(bytes)
    }
}

impl PrivateQuoteRequest {
    fn preview(&self, reply: Value) -> Result<PrivateQuotePreview, ServiceError> {
        if reply["sourceChainId"] != self.source_chain_id
            || reply["destinationChainId"] != self.destination_chain_id
            || j_nonempty(&reply, "isolatedTorCircuitId").is_none()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        let preview: PrivateQuotePreview = decode_wallet_view(&reply)?;
        if preview.source_token_symbol != self.source_token_symbol
            || preview.destination_token_symbol != self.destination_token_symbol
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        if preview.expires_at_unix <= Utc::now().timestamp()
            || parse_checked_decimal(&preview.min_received_decimal, 18)?.is_zero()
        {
            return Err(ServiceError::Worker(
                "Quote expired or too small. Request another quote.".into(),
            ));
        }
        parse_checked_decimal(&preview.fee_decimal, 18)?;
        for amount in [
            &preview.estimated_ai_credits_usd,
            &preview.expected_buy_amount_decimal,
        ]
        .into_iter()
        .flatten()
        {
            parse_checked_decimal(amount, 18)?;
        }
        Ok(preview)
    }
}

macro_rules! impl_redacted_secret_drop {
    ($ty:ident, $secret:ident, [$($plain:ident),+]) => {
        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field(stringify!($secret), &"[REDACTED]")
                    $(.field(stringify!($plain), &self.$plain))+
                    .finish()
            }
        }
        impl Drop for $ty {
            fn drop(&mut self) {
                wipe_string(&mut self.$secret);
            }
        }
    };
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedCreateResult {
    pub phrase: String,
    pub word_count: usize,
    pub sidecar_kind: CustodySidecarKind,
}
impl_redacted_secret_drop!(SeedCreateResult, phrase, [word_count, sidecar_kind]);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedImportResult {
    pub wallet_id: String,
    pub chain_id: u64,
    pub private_address: String,
    pub public_address: Option<String>,
    pub synced_block: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZcashCreateResult {
    pub wallet_id: String,
    pub mnemonic24: String,
    pub unified_address: String,
    pub birthday_height: u64,
}
impl_redacted_secret_drop!(
    ZcashCreateResult,
    mnemonic24,
    [wallet_id, unified_address, birthday_height]
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZcashRestoreResult {
    pub wallet_id: String,
    pub network: String,
    pub unified_address: String,
    pub birthday_height: u64,
    pub pending_txids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultBackupResult {
    pub path: String,
    pub entry_count: usize,
    pub sha256_prefix: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRestoreResult {
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    pub total_wallets: usize,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSafeState {
    pub chain_id: u64,
    pub safe_address: String,
    pub nonce: u64,
    pub threshold: u64,
    pub owners: Vec<String>,
    pub routed_via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiState {
    pub module: String,
    pub chain_id: u64,
    pub owner: String,
    pub routed_via_tor: bool,
    pub summary: String,
    pub fields: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiPlanRequest {
    pub module: String,
    pub action: String,
    pub chain_id: u64,
    pub from: Option<String>,
    pub receiver: Option<String>,
    pub safe_address: Option<String>,
    pub safe_nonce: u64,
    pub reset_approval_after: bool,
    pub vault_address: Option<String>,
    pub asset_token: Option<String>,
    pub amount_raw: Option<String>,
    pub sell_token: Option<String>,
    pub buy_token: Option<String>,
    pub part_sell_amount_raw: Option<String>,
    pub min_part_limit_raw: Option<String>,
    pub num_parts: Option<u64>,
    pub frequency_seconds: Option<u64>,
    pub span_seconds: Option<u64>,
    pub order_hash_hex: Option<String>,
    pub ens_name: Option<String>,
    pub ens_resolver: Option<String>,
    pub ens_target_address: Option<String>,
    pub ens_text_key: Option<String>,
    pub ens_text_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveDefiPlanResult {
    pub module: String,
    pub action: String,
    pub execution_mode: String,
    pub atomic_batch: bool,
    pub chain_id: u64,
    pub target_address: String,
    pub value_wei_dec: String,
    pub calldata_hex: String,
    pub safe_tx: Option<wallet_clear_sign_core::SafeTxInputCore>,
    pub order_hash_hex: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAllowanceTarget {
    pub token: String,
    pub spender: String,
    pub token_symbol: Option<String>,
    pub token_decimals: Option<u8>,
    pub spender_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RailConnectionState {
    ConnectedSynced,
    ConnectedAwaitingSync,
    StagedDisconnected,
    NotConnected,
}

impl RailConnectionState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConnectedSynced => "Connected · Synced",
            Self::ConnectedAwaitingSync => "Connected · Awaiting sync",
            Self::StagedDisconnected => "Sidecar staged · Standby",
            Self::NotConnected => "Sidecar / daemon not connected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailRuntimeStatus {
    pub rail: PrivateFundsRailId,
    pub connection: RailConnectionState,
    pub detail: String,
    pub balance_summary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllRailsRuntimeStatus {
    #[serde(skip)]
    pub wallet_session: Option<Uuid>,
    pub wallet_sidecar: Option<CustodySidecarStatus>,
    pub zcash_sidecar: Option<CustodySidecarStatus>,
    pub tor_endpoint: Option<String>,
    pub wallet_opened_address: Option<String>,
    pub wallet_private_address: Option<String>,
    #[serde(default)]
    pub wallet_chain_id: Option<u64>,
    pub wallet_synced_block: u64,
    pub zcash_unified_address: Option<String>,
    pub zcash_spendable_zatoshis: u64,
    pub zcash_synced_height: u64,
    pub zcash_tip_height: u64,
    pub zcash_pending_txids: Vec<String>,
    pub zama_wrapper_valid: bool,
    pub zama_interrupted_count: usize,
    pub gnosis_binaries_verified: bool,
    pub gnosis_daemon_running: bool,
    pub rails: Vec<RailRuntimeStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveClearSignDispatchOutcome {
    #[serde(skip)]
    pub pool_readiness: Option<Box<PrivacyPoolsReadiness>>,
    pub proposal_id: String,
    pub attempt_id: String,
    pub stage: String,
    pub tx_hash: Option<String>,
    pub receipt_verified: bool,
    pub routed_via_tor: bool,
    pub hardware_packets_hex: Vec<String>,
    pub summary: String,
}

impl LiveClearSignDispatchOutcome {
    pub fn activity_outcome(&self) -> ActivityOutcome {
        if self.stage == "asp_screening_pending" {
            ActivityOutcome::Submitted
        } else {
            ActivityOutcome::from_stage(&self.stage, self.receipt_verified)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenedWalletSession {
    session: Uuid,
    wallet_id: String,
    instance_id: u64,
    chain_id: u64,
    private_address: String,
    public_address: Option<String>,
    synced_block: u64,
    balance_summary: Option<String>,
}

#[derive(Clone, Debug)]
struct OpenedZcashSession {
    instance_id: u64,
    wallet_id: String,
    unified_address: String,
    spendable_zatoshis: u64,
    synced_height: u64,
    tip_height: u64,
    pending_txids: Vec<String>,
}

pub(crate) struct LiveStatusPoll {
    pub observations: Vec<TxObservation>,
    pub chain_instance: Option<String>,
}

pub(crate) enum LiveAttemptDispatchResult {
    Observations {
        observations: Vec<TxObservation>,
        chain_instance: Option<String>,
    },
    FailedPreBroadcast(String),
    OutcomeUnknown(String),
    TorUnavailable(String),
}

fn probe_socks5_stream(stream: &mut (impl Read + Write)) -> bool {
    if write_flush(stream, &[0x05, 0x01, 0x02]).is_err() {
        return false;
    }
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).is_ok() && resp == [0x05, 0x02]
}

fn set_tcp_timeouts(stream: &TcpStream, timeout: Option<Duration>) {
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
}

/// Probes ONLY Private Funds' own Tor SOCKS5 endpoints (managed Unix socket or loopback TCP).
/// Never reads Cloud AI token Tor settings and never falls back to clearnet.
pub fn probe_private_funds_tor_socks(data_dir: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        let mut unix_cands = Vec::with_capacity(3);
        if let Ok(env_sock) = std::env::var("CLOAK_TOR_SOCKS_UNIX")
            && !env_sock.trim().is_empty()
        {
            unix_cands.push(PathBuf::from(env_sock.trim()));
        }
        unix_cands.push(default_tor_unix_socket_path(data_dir));
        unix_cands.push(default_tor_unix_socket_path(&data_dir.join("tor")));
        for path in unix_cands {
            if validate_managed_tor_unix_socket(&path).is_ok()
                && let Ok(mut stream) = UnixStream::connect(&path)
            {
                let _ = stream.set_read_timeout(Some(TOR_PROBE_TIMEOUT));
                let _ = stream.set_write_timeout(Some(TOR_PROBE_TIMEOUT));
                if probe_socks5_stream(&mut stream) {
                    return Some(format!("unix:{}", path.display()));
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = data_dir;

    let mut ports: Vec<u16> = std::env::var("CLOAK_TOR_SOCKS_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .into_iter()
        .collect();
    for p in [9050u16, 9150u16] {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports.into_iter().find_map(|port| {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&addr, TOR_PROBE_TIMEOUT).ok()?;
        set_tcp_timeouts(&stream, Some(TOR_PROBE_TIMEOUT));
        probe_socks5_stream(&mut stream).then(|| format!("socks5h://127.0.0.1:{port}"))
    })
}

#[cfg(unix)]
fn validate_managed_tor_unix_socket(path: &Path) -> Result<(), CustodyBridgeError> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(tor_err(
            "Tor Unix socket path must not contain parent traversal.",
        ));
    }
    reject_symlink_path(path)
        .map_err(|e| tor_err(format!("Refused symlink Tor Unix socket: {e}")))?;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| tor_err(format!("Tor Unix socket unavailable: {e}")))?;
    if !meta.file_type().is_socket() {
        return Err(tor_err("Tor Unix proxy path is not a Unix domain socket."));
    }
    if !unix_socket_owned_by_self(path) {
        return Err(tor_err("Tor Unix socket is not owned by the current user."));
    }
    Ok(())
}

fn parse_loopback_socks5(raw: &str) -> Result<SocketAddr, CustodyBridgeError> {
    let rest = raw
        .trim()
        .strip_prefix("socks5h://")
        .ok_or_else(|| tor_err("Tor proxy must use socks5h://"))?;
    let host_port = rest.rsplit('@').next().unwrap_or(rest);
    let (host, port_str) = if let Some(bracket) = host_port.strip_prefix('[') {
        bracket
            .split_once("]:")
            .ok_or_else(|| tor_err("Malformed IPv6 Tor proxy."))?
    } else {
        host_port
            .rsplit_once(':')
            .ok_or_else(|| tor_err("Tor proxy missing port."))?
    };
    let port = port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| tor_err("Invalid Tor proxy port."))?;
    let ip = if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else if host == "::1" {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        return Err(tor_err("Tor SOCKS5 proxy must be loopback-only."));
    };
    Ok(SocketAddr::new(ip, port))
}

type BridgeStreams = Arc<Mutex<BTreeMap<SocketAddr, Vec<TcpStream>>>>;
struct ActiveConnGuard(BridgeStreams, SocketAddr);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.lock().expect("bridge streams").remove(&self.1);
    }
}

/// Hardened in-process loopback HTTP `CONNECT` proxy tunneling strictly into Private Funds'
/// verified loopback Tor SOCKS5h endpoint with `ATYP=0x03` remote DNS and `IsolateSOCKSAuth`.
struct TorConnectBridge {
    listen_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    streams: BridgeStreams,
    accept_thread: Option<JoinHandle<()>>,
}

impl TorConnectBridge {
    fn start(kind: CustodySidecarKind, upstream_socks: &str) -> Result<Self, CustodyBridgeError> {
        let upstream_target = parse_loopback_socks5(upstream_socks)?;
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .map_err(|e| CustodyBridgeError::Io(format!("bind Tor CONNECT bridge: {e}")))?;
        let listen_addr = listener
            .local_addr()
            .map_err(|e| CustodyBridgeError::Io(format!("Tor CONNECT bridge addr: {e}")))?;
        let mut nonce = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let streams = BridgeStreams::default();
        let active = Arc::clone(&streams);
        let handle = std::thread::Builder::new()
            .name(format!("cloak-{}-tor-bridge", kind.binary_stem()))
            .spawn(move || {
                while !shutdown_bg.load(Ordering::Acquire) {
                    let Ok((stream, peer)) = listener.accept() else {
                        break;
                    };
                    if shutdown_bg.load(Ordering::Acquire) || !peer.ip().is_loopback() {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    let Ok(client) = stream.try_clone() else {
                        continue;
                    };
                    let mut conns = active.lock().expect("bridge streams");
                    if conns.len() >= MAX_CONNECT_CONNS || conns.contains_key(&peer) {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    conns.insert(peer, vec![client]);
                    drop(conns);
                    let guard = ActiveConnGuard(Arc::clone(&active), peer);
                    let _ = std::thread::Builder::new()
                        .name("cloak-tor-bridge-conn".into())
                        .spawn(move || {
                            handle_connect_client(stream, kind, &upstream_target, &nonce, &guard);
                        });
                }
            })
            .map_err(|e| CustodyBridgeError::Io(format!("spawn Tor CONNECT bridge: {e}")))?;
        Ok(Self {
            listen_addr,
            shutdown,
            streams,
            accept_thread: Some(handle),
        })
    }

    fn http_proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.listen_addr.port())
    }
}

impl Drop for TorConnectBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.listen_addr, Duration::from_millis(50));
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
        let mut streams = self.streams.lock().expect("bridge streams");
        for s in streams.values().flatten() {
            let _ = s.shutdown(Shutdown::Both);
        }
        streams.clear();
    }
}

fn validate_connect_target(
    kind: CustodySidecarKind,
    authority: &str,
) -> Result<(String, u16), u16> {
    if authority.contains(['[', ']', '@']) {
        return Err(403);
    }
    let (host, port_str) = authority.rsplit_once(':').ok_or(400u16)?;
    let port: u16 = port_str.parse().map_err(|_| 400u16)?;
    let low = host.to_ascii_lowercase();
    const LOCAL_SUFFIXES: &[&str] = &[
        ".localhost",
        ".local",
        ".internal",
        ".home.arpa",
        ".lan",
        ".localdomain",
    ];
    let bad_host = host.is_empty()
        || host.len() > 253
        || host.ends_with('.')
        || host.parse::<IpAddr>().is_ok()
        || low == "localhost"
        || !low.contains('.')
        || LOCAL_SUFFIXES.iter().any(|s| low.ends_with(s))
        || !low.split('.').all(|lbl| {
            !lbl.is_empty()
                && lbl.len() <= 63
                && !lbl.starts_with('-')
                && !lbl.ends_with('-')
                && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if bad_host {
        return Err(403);
    }
    let allowed = match kind {
        CustodySidecarKind::CloakWallet => port == 443,
        CustodySidecarKind::CloakZcashWallet => {
            matches!(port, 443 | 9067)
                && matches!(
                    low.as_str(),
                    "testnet.zec.rocks" | "lightwalletd.testnet.electriccoin.co"
                )
        }
    };
    allowed.then_some((low, port)).ok_or(403)
}

fn parse_connect_request(
    kind: CustodySidecarKind,
    header_bytes: &[u8],
) -> Result<(String, u16, Option<&str>), u16> {
    let header = std::str::from_utf8(header_bytes).map_err(|_| 400u16)?;
    let mut lines = header.split("\r\n");
    let mut parts = lines.next().ok_or(400u16)?.split_whitespace();
    let (Some(method), Some(authority), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(400);
    };
    if method != "CONNECT" {
        return Err(405);
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(400);
    }
    let (host, port) = validate_connect_target(kind, authority)?;
    let auth = lines
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("proxy-authorization"))
        .map(|(_, v)| v.trim())
        .last();
    Ok((host, port, auth))
}

fn send_http_err(stream: &mut TcpStream, code: u16) {
    let reason = match code {
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        _ => "Bad Gateway",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.flush();
}

fn handle_connect_client(
    mut client: TcpStream,
    kind: CustodySidecarKind,
    upstream_target: &SocketAddr,
    nonce: &[u8; 16],
    guard: &ActiveConnGuard,
) {
    if let Err(Some(code)) = handle_connect_inner(&mut client, kind, upstream_target, nonce, guard)
    {
        send_http_err(&mut client, code);
    }
}

fn handle_connect_inner(
    client: &mut TcpStream,
    kind: CustodySidecarKind,
    upstream_target: &SocketAddr,
    nonce: &[u8; 16],
    guard: &ActiveConnGuard,
) -> Result<(), Option<u16>> {
    set_tcp_timeouts(client, Some(CONNECT_HANDSHAKE_TIMEOUT));
    let (mut buf, mut chunk) = (Vec::with_capacity(512), [0u8; 512]);
    let header_end = loop {
        let n = client.read(&mut chunk).map_err(|_| None)?;
        if n == 0 {
            return Err(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_CONNECT_HEADER_BYTES {
            return Err(Some(400));
        }
    };
    let (host, port, auth_hdr) =
        parse_connect_request(kind, &buf[..header_end - 4]).map_err(Some)?;
    let tag = if let Some(hdr) = auth_hdr {
        hex::encode(&salted_clipboard_digest(nonce, hdr)[..16])
    } else {
        hex::encode(random_clipboard_salt())
    };
    let mut upstream = TcpStream::connect_timeout(upstream_target, CONNECT_HANDSHAKE_TIMEOUT)
        .map_err(|_| Some(502))?;
    let handle = upstream.try_clone().map_err(|_| None)?;
    guard
        .0
        .lock()
        .expect("bridge streams")
        .get_mut(&guard.1)
        .ok_or(None)?
        .push(handle);
    set_tcp_timeouts(&upstream, Some(CONNECT_HANDSHAKE_TIMEOUT));
    socks5h_connect_domain(&mut upstream, &host, port, &tag).map_err(|_| Some(502))?;
    write_flush(client, b"HTTP/1.1 200 Connection established\r\n\r\n").map_err(|_| None)?;
    let early = &buf[header_end..];
    if !early.is_empty() {
        write_flush(&mut upstream, early).map_err(|_| None)?;
    }
    set_tcp_timeouts(client, None);
    set_tcp_timeouts(&upstream, None);
    let (mut c_read, mut c_write, mut u_read) = (
        client.try_clone().map_err(|_| None)?,
        client.try_clone().map_err(|_| None)?,
        upstream.try_clone().map_err(|_| None)?,
    );
    let pump = std::thread::Builder::new()
        .name("cloak-tor-bridge-pump".into())
        .spawn(move || {
            let _ = std::io::copy(&mut u_read, &mut c_write);
            let _ = c_write.shutdown(Shutdown::Write);
        });
    let _ = std::io::copy(&mut c_read, &mut upstream);
    let _ = upstream.shutdown(Shutdown::Write);
    if let Ok(h) = pump {
        let _ = h.join();
    }
    Ok(())
}

fn socks5h_connect_domain(
    stream: &mut (impl Read + Write),
    host: &str,
    port: u16,
    iso_user: &str,
) -> std::io::Result<()> {
    let other = std::io::Error::other;
    if !probe_socks5_stream(stream) {
        return Err(other("SOCKS5 authentication method required"));
    }
    let (u, hb) = (iso_user.as_bytes(), host.as_bytes());
    let ulen = u8::try_from(u.len()).map_err(|_| other("user len"))?;
    let mut auth = Vec::with_capacity(4 + u.len());
    auth.extend_from_slice(&[0x01, ulen]);
    auth.extend_from_slice(u);
    auth.extend_from_slice(&[0x01, b'c']);
    write_flush(stream, &auth)?;
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp)?;
    if resp != [0x01, 0x00] {
        return Err(other("SOCKS5 auth rejected"));
    }
    let hlen = u8::try_from(hb.len()).map_err(|_| other("host len"))?;
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hlen]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&port.to_be_bytes());
    write_flush(stream, &req)?;
    let mut rep = [0u8; 4];
    stream.read_exact(&mut rep)?;
    if rep[0] != 0x05 || rep[1] != 0x00 {
        return Err(other("SOCKS5 CONNECT failed"));
    }
    let drain = match rep[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut l = [0u8; 1];
            stream.read_exact(&mut l)?;
            usize::from(l[0]) + 2
        }
        _ => return Err(other("SOCKS5 unknown atyp")),
    };
    let mut sink = [0u8; 260];
    stream.read_exact(&mut sink[..drain])
}

// ============================================================================
// Sidecar Resolution & Integrity Verification
// ============================================================================

fn is_safe_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let regular = !meta.file_type().is_symlink() && meta.file_type().is_file() && meta.len() > 0;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        regular && (mode & 0o002) == 0 && (mode & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        regular
    }
}

fn verify_resolved_sidecar_path(
    raw_path: PathBuf,
    manifest: Option<&Path>,
    env_override: Option<&Path>,
    exe: Option<&Path>,
) -> Result<PathBuf, CustodyBridgeError> {
    let fail = |msg: String| CustodyBridgeError::IntegrityFailed(msg);
    let path = if env_override == Some(raw_path.as_path()) {
        reject_symlink_path(&raw_path).map_err(|_| {
            fail(format!(
                "{} override contains a symlink or parent traversal.",
                raw_path.display()
            ))
        })?;
        raw_path
    } else {
        if let Some(exe_parent) = exe.and_then(Path::parent)
            && raw_path.starts_with(exe_parent)
            && reject_symlink_path(exe_parent).is_err()
        {
            return Err(fail(format!(
                "Install directory {} contains a symlink.",
                exe_parent.display()
            )));
        }
        let norm = normalize_lexical(&raw_path).ok_or_else(|| {
            fail(format!(
                "{} escapes filesystem root during normalization.",
                raw_path.display()
            ))
        })?;
        reject_symlink_path(&norm)
            .map_err(|_| fail(format!("{} contains a symlink component.", norm.display())))?;
        norm
    };
    if !is_safe_executable_file(&path) {
        return Err(fail(format!(
            "{} is not an owner-safe regular executable file.",
            path.display()
        )));
    }
    if let Some(manifest_path) = manifest {
        verify_sidecar_against_manifest(&path, manifest_path).map_err(|e| {
            fail(format!(
                "SHA-256 manifest pin rejected {}: {e}",
                path.display()
            ))
        })?;
    }
    if manifest.is_none() || cfg!(windows) {
        verify_sidecar_before_spawn(&path).map_err(|e| {
            fail(format!(
                "Pre-spawn verification rejected {}: {e}",
                path.display()
            ))
        })?;
    }
    Ok(path)
}

fn find_verified_pack_binary(
    data_dir: &Path,
    kind: CustodySidecarKind,
    manifest: &Path,
) -> Option<PathBuf> {
    if kind != CustodySidecarKind::CloakZcashWallet {
        return None;
    }
    [
        "runtime-packs/anon_funds_zcash",
        "packs/anon_funds_zcash",
        "zcash",
    ]
    .into_iter()
    .flat_map(|sub| {
        kind.binary_names()
            .iter()
            .map(move |n| data_dir.join(sub).join(n))
    })
    .find(|p| is_safe_executable_file(p) && verify_sidecar_against_manifest(p, manifest).is_ok())
}

/// Resolves and verifies a custody sidecar binary before spawn.
/// Release builds resolve ONLY from signed install directories adjacent to `current_exe()`.
pub fn resolve_verified_sidecar(
    kind: CustodySidecarKind,
    data_dir: &Path,
) -> Result<PathBuf, CustodyBridgeError> {
    let exe = std::env::current_exe().ok();
    let env_override = env_override_binary(kind.env_var());
    #[cfg(debug_assertions)]
    let cwd = std::env::current_dir().ok();
    #[cfg(not(debug_assertions))]
    let cwd: Option<PathBuf> = None;
    let manifest = locate_bundled_manifest(exe.as_deref());
    let resolved = resolve_sidecar_path(
        exe.as_deref(),
        env_override.as_deref(),
        cwd.as_deref(),
        None,
        kind.binary_names(),
        kind.install_rel_dirs(),
        kind.dev_cwd_rel_dirs(),
        false,
        !cfg!(debug_assertions),
    )
    .or_else(|| {
        manifest
            .as_deref()
            .and_then(|m| find_verified_pack_binary(data_dir, kind, m))
    })
    .ok_or_else(|| CustodyBridgeError::NotStaged {
        sidecar: kind.binary_stem().to_owned(),
        detail: format!(
            "{} binary not found in staged install directories.",
            kind.binary_stem()
        ),
    })?;
    verify_resolved_sidecar_path(
        resolved,
        manifest.as_deref(),
        env_override.as_deref(),
        exe.as_deref(),
    )
}

// ============================================================================
// Bounded, Deadlock-Free Stdio JSON-RPC Sidecar Process Supervisor
// ============================================================================

struct InFlightWaiter {
    expected_op_id: Option<String>,
    tx: mpsc::SyncSender<Result<Value, CustodyBridgeError>>,
}

struct SupervisedSidecar {
    instance_id: u64,
    kind: CustodySidecarKind,
    binary_path: PathBuf,
    tor_proxy_url: String,
    tor_online: bool,
    alive: Arc<AtomicBool>,
    counted_active: AtomicBool,
    call_lock: Mutex<()>,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    job: Mutex<Option<ProcessJobObject>>,
    connect_bridge: Mutex<Option<TorConnectBridge>>,
    in_flight: Arc<Mutex<Option<InFlightWaiter>>>,
}

fn read_bounded_line(
    reader: &mut BufReader<impl Read>,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, CustodyBridgeError> {
    out.clear();
    loop {
        let buf = reader
            .fill_buf()
            .map_err(|e| CustodyBridgeError::Io(format!("sidecar stdout read: {e}")))?;
        if buf.is_empty() {
            return Ok(out.len());
        }
        let nl = buf.iter().position(|&b| b == b'\n');
        let take = nl.map_or(buf.len(), |pos| pos + 1);
        if out.len().saturating_add(take) > max_bytes {
            if nl.is_some() {
                reader.consume(take);
            }
            return Err(CustodyBridgeError::Protocol(format!(
                "sidecar line exceeded {max_bytes}-byte safety cap"
            )));
        }
        out.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if nl.is_some() {
            return Ok(out.len());
        }
    }
}

fn finish_waiter(slot: &Mutex<Option<InFlightWaiter>>, result: Result<Value, CustodyBridgeError>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(waiter) = guard.take()
    {
        let _ = waiter.tx.try_send(result);
    }
}

fn parse_sidecar_frame(
    kind: CustodySidecarKind,
    raw: &[u8],
    expected_op_id: Option<&str>,
) -> Result<Option<Value>, CustodyBridgeError> {
    use CustodyBridgeError::{Protocol, SidecarRejected};
    let text = std::str::from_utf8(raw)
        .map_err(|_| Protocol("sidecar emitted non-UTF-8 stdout frame".into()))?
        .trim();
    if text.is_empty() {
        return Ok(None);
    }
    let Value::Object(mut obj) = serde_json::from_str(text)
        .map_err(|e| Protocol(format!("malformed sidecar JSON frame: {e}")))?
    else {
        return Err(Protocol("sidecar JSON frame must be an object".into()));
    };
    let rejected = |err: &Value, code: String, fallback: &str| SidecarRejected {
        code,
        message: j_str_or(err, "message", fallback),
    };
    if obj.contains_key("progress") && obj.len() == 1 {
        return Ok(None);
    }
    if obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0") {
        if let Some(err) = obj.get("error") {
            let code = err
                .get("code")
                .map(ToString::to_string)
                .unwrap_or_else(|| "rpc-error".into());
            return Err(rejected(err, code, "sidecar RPC error"));
        }
        if let Some(res) = obj.remove("result") {
            return Ok(Some(res));
        }
    }
    let zcash = kind == CustodySidecarKind::CloakZcashWallet
        || (obj.contains_key("schemaVersion") && obj.contains_key("opId"));
    let (default_code, default_msg, missing) = if zcash {
        if obj.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
            return Err(Protocol("Zcash sidecar schemaVersion must equal 1".into()));
        }
        if let Some(exp) = expected_op_id
            && obj.get("opId").and_then(Value::as_str) != Some(exp)
        {
            return Err(Protocol("Zcash sidecar opId mismatch".into()));
        }
        if obj.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(Some(obj.remove("result").unwrap_or(Value::Null)));
        }
        (
            "zcash-error",
            "Zcash sidecar rejected request",
            "Zcash sidecar response missing result/error",
        )
    } else {
        if let Some(ok) = obj.remove("ok") {
            return Ok(Some(ok));
        }
        (
            "wallet-error",
            "Wallet sidecar rejected request",
            "Unrecognized custody sidecar response envelope",
        )
    };
    if let Some(err) = obj.get("error") {
        return Err(rejected(
            err,
            j_str_or(err, "code", default_code),
            default_msg,
        ));
    }
    Err(Protocol(missing.into()))
}

fn copy_env_vars(cmd: &mut Command, keys: &[&str]) {
    for key in keys {
        if let Ok(val) = std::env::var(key)
            && !val.is_empty()
        {
            cmd.env(key, val);
        }
    }
}

impl SupervisedSidecar {
    fn spawn(
        kind: CustodySidecarKind,
        binary_path: PathBuf,
        data_dir: &Path,
        tor_proxy_url: String,
        tor_online: bool,
    ) -> Result<Arc<Self>, CustodyBridgeError> {
        let (verified_proxy, bridge, http_proxy_url) = if tor_online {
            let canonical = format!("socks5h://{}", parse_loopback_socks5(&tor_proxy_url)?);
            let b = TorConnectBridge::start(kind, &canonical)?;
            let url = b.http_proxy_url();
            (canonical, Some(b), url)
        } else {
            (
                BLACKHOLE_SOCKS5_PROXY.to_owned(),
                None,
                BLACKHOLE_HTTP_PROXY.to_owned(),
            )
        };
        let zcash_dir = data_dir.join("zcash");
        let _ = make_owner_only_dir(data_dir);
        let _ = make_owner_only_dir(&zcash_dir);

        let mut cmd = Command::new(&binary_path);
        cmd.env_clear()
            .env("ALL_PROXY", &verified_proxy)
            .env("HTTPS_PROXY", &http_proxy_url)
            .env("HTTP_PROXY", &http_proxy_url)
            .env(
                "CLOAK_WALLET_TOR_ACTIVE",
                if tor_online { "1" } else { "0" },
            )
            .env("CLOAK_PRIVATE_FUNDS_TOR_ONLY", "1")
            .env("CLOAK_APP_SUPPORT_DIR", data_dir)
            .env("CLOAK_ZCASH_DATA_DIR", &zcash_dir);
        #[cfg(unix)]
        copy_env_vars(&mut cmd, &["HOME", "TMPDIR", "LANG", "LC_ALL", "PATH"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
            copy_env_vars(
                &mut cmd,
                &["USERPROFILE", "SystemRoot", "TEMP", "TMP", "PATH"],
            );
        }
        #[cfg(debug_assertions)]
        copy_env_vars(
            &mut cmd,
            &[
                "CLOAK_WALLET_MOCK_HID_DEVICES",
                "CLOAK_NODE_BIN",
                "CLOAK_PRIVACY_POOLS_WORKER_DIR",
                "CLOAK_MOCK_SIDECAR_LOG",
            ],
        );
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = spawn_managed_child(cmd)
            .map_err(|e| CustodyBridgeError::Io(format!("spawn {}: {e}", kind.binary_stem())))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CustodyBridgeError::Io("sidecar stdio unavailable".into()));
        };
        let alive = Arc::new(AtomicBool::new(true));
        let in_flight: Arc<Mutex<Option<InFlightWaiter>>> = Arc::new(Mutex::new(None));
        let stderr_tail = Arc::new(Mutex::new(String::new()));

        if let Some(err_pipe) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            let _ = std::thread::Builder::new()
                .name(format!("cloak-{}-stderr", kind.binary_stem()))
                .spawn(move || {
                    let (mut reader, mut buf) = (BufReader::new(err_pipe), [0u8; 512]);
                    while let Ok(n) = reader.read(&mut buf)
                        && n > 0
                    {
                        if let Ok(mut g) = tail_ref.lock() {
                            g.push_str(&String::from_utf8_lossy(&buf[..n]));
                            if g.len() > MAX_STDERR_TAIL_BYTES {
                                let cut = g.ceil_char_boundary(g.len() - MAX_STDERR_TAIL_BYTES);
                                g.drain(..cut);
                            }
                        }
                    }
                });
        }

        ACTIVE_SIDECAR_COUNT.fetch_add(1, Ordering::AcqRel);
        let sup = Arc::new(Self {
            instance_id: NEXT_SIDECAR_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            kind,
            binary_path,
            tor_proxy_url: verified_proxy,
            tor_online,
            alive: Arc::clone(&alive),
            counted_active: AtomicBool::new(true),
            call_lock: Mutex::new(()),
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            job: Mutex::new(job),
            connect_bridge: Mutex::new(bridge),
            in_flight: Arc::clone(&in_flight),
        });

        let weak_sup = Arc::downgrade(&sup);
        std::thread::Builder::new()
            .name(format!("cloak-{}-stdout", kind.binary_stem()))
            .spawn(move || {
                let (mut reader, mut line) = (BufReader::new(stdout), Vec::with_capacity(4096));
                let (err, reason) = loop {
                    match read_bounded_line(&mut reader, &mut line, MAX_SIDECAR_LINE_BYTES) {
                        Ok(0) => {
                            let diag = stderr_tail
                                .lock()
                                .ok()
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty());
                            let msg = match diag {
                                Some(d) => format!("{} exited ({d})", kind.binary_stem()),
                                None => {
                                    format!("{} closed stdout unexpectedly", kind.binary_stem())
                                }
                            };
                            break (
                                CustodyBridgeError::ExitedUnexpectedly(msg),
                                "custody sidecar closed stdout",
                            );
                        }
                        Ok(_) => {
                            let expected = in_flight
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().and_then(|w| w.expected_op_id.clone()));
                            let parsed = parse_sidecar_frame(kind, &line, expected.as_deref());
                            wipe_bytes(&mut line);
                            if let Some(res) = parsed.transpose() {
                                finish_waiter(&in_flight, res);
                            }
                        }
                        Err(err) => {
                            wipe_bytes(&mut line);
                            break (err, "stdout framing violation");
                        }
                    }
                };
                alive.store(false, Ordering::Release);
                finish_waiter(&in_flight, Err(err));
                if let Some(s) = weak_sup.upgrade() {
                    s.teardown_hard(reason);
                }
            })
            .map_err(|err| {
                sup.teardown_hard("stdout reader thread spawn failed");
                CustodyBridgeError::Io(format!("spawn {} stdout reader: {err}", kind.binary_stem()))
            })?;
        Ok(sup)
    }

    fn is_running(&self) -> bool {
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        let mut g = lock_unpoison(&self.child);
        let running = g.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !running {
            *g = None;
            self.alive.store(false, Ordering::Release);
        }
        running
    }

    fn call_request(
        &self,
        op: &str,
        mut request: Value,
        expected_op_id: Option<String>,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let bytes = serde_json::to_vec(&request);
        wipe_json_strings(&mut request);
        let bytes = bytes.map_err(|e| {
            let pfx = if expected_op_id.is_some() {
                "zcash "
            } else {
                ""
            };
            proto_err(format!("serialize {pfx}{op}: {e}"))
        })?;
        Ok((
            self.call_line(bytes, expected_op_id, timeout)?,
            self.instance_id,
        ))
    }

    fn call_line(
        &self,
        mut payload: Vec<u8>,
        expected_op_id: Option<String>,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        if !payload.ends_with(b"\n") {
            payload.push(b'\n');
        }
        let _serial = lock_unpoison(&self.call_lock);
        if !self.is_running() {
            wipe_bytes(&mut payload);
            return Err(CustodyBridgeError::ExitedUnexpectedly(format!(
                "{} is not running",
                self.kind.binary_stem()
            )));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        *lock_unpoison(&self.in_flight) = Some(InFlightWaiter { expected_op_id, tx });
        let write_res = match lock_unpoison(&self.stdin).as_mut() {
            Some(pipe) => {
                write_flush(pipe, &payload).map_err(|e| io_err(format!("sidecar stdin write: {e}")))
            }
            None => Err(CustodyBridgeError::TornDown(
                "sidecar stdin closed by teardown".into(),
            )),
        };
        wipe_bytes(&mut payload);
        if let Err(err) = write_res {
            *lock_unpoison(&self.in_flight) = None;
            return Err(err);
        }
        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                *lock_unpoison(&self.in_flight) = None;
                self.teardown_hard("request timeout");
                Err(CustodyBridgeError::Timeout(format!(
                    "{} did not reply within {}s",
                    self.kind.binary_stem(),
                    timeout.as_secs()
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CustodyBridgeError::TornDown(
                "custody sidecar reader channel closed".into(),
            )),
        }
    }

    fn teardown_hard(&self, reason: &str) {
        self.alive.store(false, Ordering::Release);
        if self.counted_active.swap(false, Ordering::AcqRel) {
            ACTIVE_SIDECAR_COUNT.fetch_sub(1, Ordering::AcqRel);
        }
        finish_waiter(
            &self.in_flight,
            Err(CustodyBridgeError::TornDown(reason.to_owned())),
        );
        clear_opt(&self.connect_bridge);
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        clear_opt(&self.job);
        clear_opt(&self.stdin);
    }
}

impl Drop for SupervisedSidecar {
    fn drop(&mut self) {
        self.teardown_hard("custody sidecar dropped");
    }
}

struct CustodyPosture {
    locked: bool,
    offline: bool,
    profile: SecurityProfile,
    profile_wire: String,
    tor_available: bool,
    sgen: u64,
    epoch: u64,
    fixture_mode: bool,
}

impl CustodyPosture {
    fn read(g: &ServiceInner) -> Self {
        Self {
            locked: g.meta.locked,
            offline: g.meta.offline_session_enforced,
            profile: wire_to_profile(&g.meta.security_profile),
            profile_wire: g.meta.security_profile.clone(),
            tor_available: g.meta.tor_available,
            sgen: g.meta.service_generation,
            epoch: g.meta.policy_epoch,
            fixture_mode: g.fixture_mode,
        }
    }

    fn network_blocked(&self) -> bool {
        self.offline || self.profile == SecurityProfile::LocalOnly
    }

    fn teardown_reason(&self, slot: &ServiceCustodySlot) -> Option<(&'static str, bool)> {
        let sgen = slot.attached_session_gen.load(Ordering::Acquire);
        let ep = slot.attached_policy_epoch.load(Ordering::Acquire);
        if self.offline {
            Some(("Offline Session enforced", false))
        } else if self.profile == SecurityProfile::LocalOnly {
            Some(("Local only security profile active", false))
        } else if self.locked {
            Some(("Private Funds session locked", false))
        } else if sgen != 0 && self.sgen != sgen {
            Some(("Service generation changed", false))
        } else if ep != 0 && self.epoch != ep {
            Some(("Security policy epoch changed", false))
        } else if !self.tor_available && slot.has_running_sidecars(true) {
            Some(("Private Funds Tor circuit dropped", true))
        } else {
            None
        }
    }
}

struct ServiceCustodySlot {
    data_dir: PathBuf,
    sidecars: [Mutex<Option<Arc<SupervisedSidecar>>>; 2],
    #[cfg(unix)]
    tor_resolver: Mutex<Option<TorSocksResolver>>,
    cached_tor_endpoint: Mutex<Option<String>>,
    wallet_opened: Mutex<Option<OpenedWalletSession>>,
    zcash_opened: Mutex<Option<OpenedZcashSession>>,
    attached_session_gen: AtomicU64,
    attached_policy_epoch: AtomicU64,
    watchdog_running: AtomicBool,
}

impl ServiceCustodySlot {
    fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            sidecars: [Mutex::new(None), Mutex::new(None)],
            #[cfg(unix)]
            tor_resolver: Mutex::new(None),
            cached_tor_endpoint: Mutex::new(None),
            wallet_opened: Mutex::new(None),
            zcash_opened: Mutex::new(None),
            attached_session_gen: AtomicU64::new(0),
            attached_policy_epoch: AtomicU64::new(0),
            watchdog_running: AtomicBool::new(false),
        }
    }

    fn holder(&self, kind: CustodySidecarKind) -> &Mutex<Option<Arc<SupervisedSidecar>>> {
        &self.sidecars[kind as usize]
    }

    fn running(&self, kind: CustodySidecarKind) -> Option<Arc<SupervisedSidecar>> {
        self.holder(kind)
            .lock()
            .ok()?
            .as_ref()
            .filter(|s| s.is_running())
            .cloned()
    }

    fn opened_if_running<T: Clone>(
        &self,
        kind: CustodySidecarKind,
        slot: &Mutex<Option<T>>,
        id_of: impl Fn(&T) -> u64,
    ) -> Option<T> {
        let id = self.running(kind)?.instance_id;
        slot.lock()
            .ok()?
            .as_ref()
            .filter(|o| id_of(o) == id)
            .cloned()
    }

    fn has_running_sidecars(&self, online_only: bool) -> bool {
        CustodySidecarKind::ALL.into_iter().any(|k| {
            self.running(k)
                .is_some_and(|s| !online_only || s.tor_online)
        })
    }

    fn clear_opened(&self, kind: CustodySidecarKind) {
        match kind {
            CustodySidecarKind::CloakWallet => clear_opt(&self.wallet_opened),
            CustodySidecarKind::CloakZcashWallet => clear_opt(&self.zcash_opened),
        }
    }

    fn teardown_hard(&self, reason: &str) {
        for kind in CustodySidecarKind::ALL {
            if let Ok(mut g) = self.holder(kind).lock()
                && let Some(sup) = g.take()
            {
                sup.teardown_hard(reason);
            }
            self.clear_opened(kind);
        }
        #[cfg(unix)]
        clear_opt(&self.tor_resolver);
    }

    fn clear_cached_tor(&self) {
        clear_opt(&self.cached_tor_endpoint);
        #[cfg(unix)]
        clear_opt(&self.tor_resolver);
    }

    fn resolve_tor_proxy_url(
        &self,
        require_live_tor: bool,
        service_tor_available: bool,
    ) -> Result<(String, bool), CustodyBridgeError> {
        let raw_ep = service_tor_available
            .then(|| {
                self.cached_tor_endpoint
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .or_else(|| {
                        let probed = probe_private_funds_tor_socks(&self.data_dir);
                        if let Some(ref ep) = probed
                            && let Ok(mut g) = self.cached_tor_endpoint.lock()
                        {
                            *g = Some(ep.clone());
                        }
                        probed
                    })
            })
            .flatten();
        let Some(raw) = raw_ep else {
            return if !require_live_tor {
                Ok((BLACKHOLE_SOCKS5_PROXY.to_owned(), false))
            } else if !service_tor_available {
                Err(tor_err(TOR_UNAVAILABLE_ERR))
            } else {
                Err(tor_err(
                    "No live Private Funds Tor SOCKS5 circuit available; clearnet fallback blocked.",
                ))
            };
        };
        #[cfg(unix)]
        let raw = if let Some(rest) = raw.trim().strip_prefix("unix:") {
            let sock = rest.strip_prefix("//").unwrap_or(rest);
            if sock.is_empty()
                || !sock.starts_with('/')
                || sock.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return Err(tor_err("Tor Unix socket proxy must be an absolute path."));
            }
            validate_managed_tor_unix_socket(Path::new(sock))?;
            let mut g = lock_unpoison(&self.tor_resolver);
            let resolver = g.get_or_insert_with(|| TorSocksResolver::new(None));
            resolver.set(Some(format!("unix://{sock}")));
            resolver
                .resolve_proxy_url("Private Funds Tor Unix socket unavailable")
                .map_err(tor_err)?
        } else {
            raw
        };
        Ok((format!("socks5h://{}", parse_loopback_socks5(&raw)?), true))
    }
}

impl Drop for ServiceCustodySlot {
    fn drop(&mut self) {
        self.teardown_hard("service custody slot dropped");
    }
}

static SERVICE_CUSTODY_SLOTS: crate::service::ServiceSlotMap<Arc<ServiceCustodySlot>> =
    crate::service::ServiceSlotMap::new();

fn custody_slot_for_service(svc: &DesktopService) -> Arc<ServiceCustodySlot> {
    SERVICE_CUSTODY_SLOTS.get_or_init(svc, |dir| Arc::new(ServiceCustodySlot::new(dir.to_owned())))
}

fn ensure_custody_watchdog(svc: &DesktopService, slot: &Arc<ServiceCustodySlot>) {
    let claim = |s: &ServiceCustodySlot| {
        s.watchdog_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    };
    if !claim(slot) {
        return;
    }
    let (svc_weak, slot_weak) = (Arc::downgrade(&svc.inner), Arc::downgrade(slot));
    let sub = svc.subscribe(8);
    let wakeup_rx = sub.lock().map(|s| s.wakeup_receiver()).ok();
    let spawned = std::thread::Builder::new()
        .name("cloak-custody-watchdog".into())
        .spawn(move || {
            let _keep_sub = sub;
            loop {
                if let Some(ref rx) = wakeup_rx {
                    smol::block_on(smol::future::race(
                        async {
                            let _ = rx.recv().await;
                        },
                        async {
                            smol::Timer::after(Duration::from_millis(25)).await;
                        },
                    ));
                    while rx.try_recv().is_ok() {}
                } else {
                    std::thread::sleep(Duration::from_millis(25));
                }
                let Some(slot_s) = slot_weak.upgrade() else {
                    break;
                };
                if !slot_s.has_running_sidecars(false) {
                    slot_s.watchdog_running.store(false, Ordering::Release);
                    if slot_s.has_running_sidecars(false) && claim(&slot_s) {
                        continue;
                    }
                    break;
                }
                let reason = match svc_weak.upgrade() {
                    None => Some(("DesktopService dropped", false)),
                    Some(inner) => {
                        CustodyPosture::read(&lock_unpoison(&inner)).teardown_reason(&slot_s)
                    }
                };
                if let Some((why, tor_dropped)) = reason {
                    if tor_dropped {
                        slot_s.clear_cached_tor();
                    }
                    slot_s.teardown_hard(why);
                    slot_s.watchdog_running.store(false, Ordering::Release);
                    if svc_weak.strong_count() == 0 {
                        SERVICE_CUSTODY_SLOTS.prune();
                        break;
                    }
                    if slot_s.has_running_sidecars(false) && claim(&slot_s) {
                        continue;
                    }
                    break;
                }
            }
        });
    if spawned.is_err() {
        slot.watchdog_running.store(false, Ordering::Release);
    }
}

// ============================================================================
// Pure Local ENS & BIP-39 / Network Helpers
// ============================================================================

/// Validates an ENS name locally and computes canonical EIP-137 `namehash` without network I/O.
pub fn validate_ens_name_and_hash(name: &str) -> Result<(String, String), String> {
    let normalized = name.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 253 {
        return Err("ENS name is empty or exceeds 253 characters.".into());
    }
    let labels: Vec<&str> = normalized.split('.').collect();
    if labels.len() < 2 {
        return Err("Enter a full ENS name (for example, vitalik.eth).".into());
    }
    let mut node = [0u8; 32];
    for label in labels.iter().rev() {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("ENS label contains invalid characters or hyphen placement.".into());
        }
        let mut combined = [0u8; 64];
        combined[..32].copy_from_slice(&node);
        combined[32..].copy_from_slice(&keccak256(label.as_bytes()));
        node = keccak256(&combined);
    }
    Ok((normalized, format!("0x{}", hex::encode(node))))
}

fn default_https_rpc_for_chain(chain_id: u64) -> Result<&'static str, ServiceError> {
    match chain_id {
        1 => Ok("https://ethereum-rpc.publicnode.com"),
        8_453 => Ok("https://base-rpc.publicnode.com"),
        42_161 => Ok("https://arbitrum-one-rpc.publicnode.com"),
        137 => Ok("https://polygon-bor-rpc.publicnode.com"),
        11_155_111 => Ok("https://ethereum-sepolia-rpc.publicnode.com"),
        _ => Err(blocked(format!(
            "Unsupported EVM chain ID {chain_id} for custody sidecar RPC."
        ))),
    }
}

fn validate_seed_words(raw: &str, expected_words: usize) -> Result<String, ServiceError> {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() != expected_words {
        return Err(blocked(format!(
            "Expected exactly {expected_words} lowercase recovery words (got {}).",
            words.len()
        )));
    }
    let mut normalized = String::with_capacity(words.len() * 7);
    for (idx, w) in words.iter().enumerate() {
        let lower = w.to_ascii_lowercase();
        if lower.len() < 3 || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
            wipe_string(&mut normalized);
            return Err(blocked(
                "Recovery phrase must contain valid ASCII BIP-39 words.",
            ));
        }
        if idx > 0 {
            normalized.push(' ');
        }
        normalized.push_str(&lower);
    }
    Ok(normalized)
}

fn load_or_create_zcash_db_key_hex(data_dir: &Path) -> Result<String, ServiceError> {
    let key_path = data_dir.join("zcash/db.key.sealed");
    reject_symlink_path(&key_path).map_err(|e| blocked(format!("Unsafe Zcash key path: {e}")))?;
    let store = SecretStore::new(data_dir);
    if key_path.is_file() {
        let raw = fs::read(&key_path)
            .map_err(|e| worker_err(format!("Could not read sealed Zcash key: {e}")))?;
        let mut plain = store
            .unprotect(&raw, ZCASH_DB_KEY_AAD)
            .map_err(|e| worker_err(format!("Could not unseal Zcash key: {e}")))?;
        if plain.len() != 32 {
            wipe_bytes(&mut plain);
            return Err(worker_err("Sealed Zcash DB key has invalid length."));
        }
        let hex_key = hex::encode(&plain);
        wipe_bytes(&mut plain);
        return Ok(hex_key);
    }
    let mut raw_key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw_key);
    let sealed = store
        .protect(&raw_key, ZCASH_DB_KEY_AAD)
        .map_err(|e| worker_err(format!("Could not seal Zcash DB key: {e}")))?;
    let hex_key = hex::encode(raw_key);
    wipe_bytes(&mut raw_key);
    write_owner_only_atomically(&key_path, &sealed)
        .map_err(|e| worker_err(format!("Could not save sealed Zcash DB key: {e}")))?;
    Ok(hex_key)
}

// ============================================================================
// DesktopService Custody Bridge Operations
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHwDevice {
    device_id: Option<String>,
    vendor: Option<String>,
    model: Option<String>,
    transport: Option<String>,
    firmware_version: Option<String>,
    app_version: Option<String>,
    #[serde(default)]
    version_allowed: bool,
    block_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAllowanceItem {
    #[serde(default)]
    token: String,
    #[serde(default)]
    spender: String,
    token_symbol: Option<String>,
    token_decimals: Option<u64>,
    spender_label: Option<String>,
    allowance_raw: Option<String>,
    #[serde(default)]
    is_unlimited: bool,
    allowance_formatted: Option<String>,
}

impl DesktopService {
    fn custody_posture(&self) -> CustodyPosture {
        CustodyPosture::read(&self.wallet_lock())
    }

    fn opened_wallet_address(&self) -> Option<String> {
        custody_slot_for_service(self)
            .wallet_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|w| w.public_address.clone()))
    }

    pub(crate) fn active_evm_wallet_address(&self) -> Option<String> {
        self.opened_wallet_address()
    }

    /// Signs a UTF-8 EIP-191 personal message inside the supervised `cloak-wallet` sidecar
    /// without exposing private keys to the desktop host.
    pub(crate) fn wallet_personal_sign_message(
        &self,
        message: &str,
        expected_address: Option<&str>,
        purpose: &str,
    ) -> Result<(String, String), ServiceError> {
        let val = self.wallet_rpc(
            "personalSignMessage",
            json!({
                "message": message,
                "expectedAddress": expected_address,
                "purpose": purpose,
            }),
            false,
        )?;
        let addr = j_nonempty(&val, "address")
            .ok_or_else(|| {
                ServiceError::Runtime("cloak-wallet reply missing signer address.".into())
            })?
            .to_owned();
        let sig = j_nonempty(&val, "signatureHex")
            .ok_or_else(|| {
                ServiceError::Runtime("cloak-wallet reply missing signatureHex.".into())
            })?
            .to_owned();
        Ok((addr, sig))
    }

    /// Builds Ledger/Trezor USB HID personal-message packets and/or verifies a hardware signature
    /// via `cloak-wallet`'s `hardwareSignMessage` op.
    pub(crate) fn wallet_hardware_sign_message(&self, req: Value) -> Result<Value, ServiceError> {
        self.wallet_rpc("hardwareSignMessage", req, false)
            .map_err(Into::into)
    }

    /// Returns whether `DesktopService` currently tracks an opaque owned-clipboard marker.
    pub fn has_owned_clipboard_secret(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|g| g.meta.owned_clipboard_token.is_some())
    }

    /// Immediately hard-kills and reaps all supervised custody sidecars for this service.
    pub fn teardown_custody_sidecars(&self, reason: &str) {
        if ACTIVE_SIDECAR_COUNT.load(Ordering::Acquire) != 0 {
            custody_slot_for_service(self).teardown_hard(reason);
        }
    }

    /// Clears any cached Private Funds Tor endpoint and Unix bridge for this service if a custody
    /// slot already exists (zero allocation when idle). Must be called after dropping `ServiceInner`.
    pub(crate) fn clear_custody_cached_tor(&self) {
        if let Some(slot) = SERVICE_CUSTODY_SLOTS.get(self) {
            slot.clear_cached_tor();
        }
    }

    /// Records the latest reachable Private Funds Tor SOCKS5 endpoint (or `None` when Tor stops).
    pub fn record_private_funds_tor_endpoint(&self, endpoint: Option<String>) {
        let slot = custody_slot_for_service(self);
        if let Ok(mut g) = slot.cached_tor_endpoint.lock() {
            *g = endpoint.clone();
        }
        if endpoint.is_none() {
            slot.teardown_hard("Private Funds Tor endpoint cleared");
        }
    }

    /// Side-effect-free readiness status for a custody sidecar binary.
    pub fn custody_sidecar_status(&self, kind: CustodySidecarKind) -> CustodySidecarStatus {
        let slot = custody_slot_for_service(self);
        let mk = |staged, running, binary_path, detail| CustodySidecarStatus {
            kind,
            staged,
            verified: staged,
            running,
            binary_path,
            detail,
        };
        if let Some(s) = slot.running(kind) {
            return mk(
                true,
                true,
                Some(s.binary_path.display().to_string()),
                format!("Verified {} custody sidecar attached.", kind.binary_stem()),
            );
        }
        match resolve_verified_sidecar(kind, &slot.data_dir) {
            Ok(p) => mk(
                true,
                false,
                Some(p.display().to_string()),
                format!(
                    "Verified {} staged on disk (standby until needed).",
                    kind.binary_stem()
                ),
            ),
            Err(CustodyBridgeError::NotStaged { detail, .. }) => mk(
                false,
                false,
                None,
                format!("Custody sidecar not staged — {detail}"),
            ),
            Err(err) => mk(false, false, None, err.to_string()),
        }
    }

    pub(crate) fn check_production_custody_ready_for_rail(
        &self,
        rail: RailKind,
    ) -> Result<(), ServiceError> {
        let kind = match rail {
            RailKind::ZcashShielded => CustodySidecarKind::CloakZcashWallet,
            _ => CustodySidecarKind::CloakWallet,
        };
        let p = self.custody_posture();
        if p.locked {
            return Err(ServiceError::Locked(
                "Private Funds is locked; unlock with fresh owner presence.".into(),
            ));
        }
        if p.network_blocked() {
            return Err(blocked(
                "Custody dispatch blocked in Local only or Offline Session.",
            ));
        }
        if !p.tor_available {
            return Err(worker_err(TOR_UNAVAILABLE_ERR));
        }
        resolve_verified_sidecar(kind, &custody_slot_for_service(self).data_dir)?;
        Ok(())
    }

    fn verify_and_consume_presence(
        &self,
        presence: &PresenceEvidence,
        audit_kind: &str,
        audit_msg: &str,
    ) -> Result<(u64, u64), ServiceError> {
        let mut g = self.wallet_lock();
        g.require_wallet_unlocked()?;
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            g.audit(
                "private_funds",
                0,
                "presence_denied",
                "Rejected Private Funds custody request with stale, replayed, or denied presence.",
            );
            return Err(ServiceError::PresenceFailed(
                presence
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Fresh OS owner presence is required.".into()),
            ));
        }
        g.audit("private_funds", 0, audit_kind, audit_msg);
        Ok((g.meta.service_generation, g.meta.policy_epoch))
    }

    fn authorize_recovery(
        &self,
        presence: &PresenceEvidence,
        purpose: &str,
    ) -> Result<(), ServiceError> {
        self.verify_and_consume_presence(
            presence,
            "presence_authorized",
            &format!("Authorized {purpose}."),
        )?;
        Ok(())
    }

    fn record_custody_success(&self, action: &str, message: &str) {
        self.wallet_lock()
            .audit("private_funds", 0, action, message);
    }

    fn acquire_sidecar(
        &self,
        kind: CustodySidecarKind,
        require_live_tor: bool,
    ) -> Result<Arc<SupervisedSidecar>, CustodyBridgeError> {
        let p = self.custody_posture();
        if p.locked {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds is locked.".into(),
            ));
        }
        if p.network_blocked() {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds custody sidecars are blocked in Local only / Offline Session."
                    .into(),
            ));
        }
        if require_live_tor && !p.tor_available {
            return Err(CustodyBridgeError::TorRequired(TOR_UNAVAILABLE_ERR.into()));
        }
        let slot = custody_slot_for_service(self);
        let (proxy_url, tor_online) =
            slot.resolve_tor_proxy_url(require_live_tor, p.tor_available)?;
        let bin_path = resolve_verified_sidecar(kind, &slot.data_dir)?;

        let mut guard = lock_unpoison(slot.holder(kind));
        if let Some(existing) = guard.as_ref() {
            let same_gen = slot.attached_session_gen.load(Ordering::Acquire) == p.sgen
                && slot.attached_policy_epoch.load(Ordering::Acquire) == p.epoch;
            if existing.is_running()
                && same_gen
                && existing.tor_proxy_url == proxy_url
                && existing.tor_online == tor_online
                && existing.binary_path == bin_path
            {
                return Ok(Arc::clone(existing));
            }
            existing.teardown_hard("restarting custody sidecar for new generation or Tor proxy");
            *guard = None;
            slot.clear_opened(kind);
        }

        let spawned =
            SupervisedSidecar::spawn(kind, bin_path, &slot.data_dir, proxy_url, tor_online)?;
        slot.attached_session_gen.store(p.sgen, Ordering::Release);
        slot.attached_policy_epoch.store(p.epoch, Ordering::Release);
        *guard = Some(Arc::clone(&spawned));
        drop(guard);

        let now = self.custody_posture();
        if now.locked || now.network_blocked() || now.sgen != p.sgen || now.epoch != p.epoch {
            slot.teardown_hard("Posture changed during sidecar spawn");
            return Err(CustodyBridgeError::PostureBlocked(
                "Session posture changed during custody sidecar startup.".into(),
            ));
        }
        if tor_online && !now.tor_available {
            slot.clear_cached_tor();
            slot.teardown_hard("Tor dropped during sidecar spawn");
            return Err(tor_err(
                "Private Funds Tor circuit dropped during sidecar startup.",
            ));
        }
        ensure_custody_watchdog(self, &slot);
        Ok(spawned)
    }

    fn wallet_rpc(&self, op: &str, req: Value, tor: bool) -> Result<Value, CustodyBridgeError> {
        self.call_wallet_json(op, req, tor, DEFAULT_RPC_TIMEOUT)
    }

    fn zcash_rpc(&self, op: &str, params: Value, tor: bool) -> Result<Value, CustodyBridgeError> {
        self.call_zcash_op(op, params, tor, DEFAULT_RPC_TIMEOUT)
    }

    fn call_wallet_json_with_id(
        &self,
        op: &str,
        mut request: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakWallet, require_live_tor)
            .inspect_err(|_| wipe_json_strings(&mut request))?;
        request["op"] = Value::String(op.to_owned());
        sidecar.call_request(op, request, None, timeout)
    }

    fn call_wallet_json(
        &self,
        op: &str,
        request: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_wallet_json_with_id(op, request, require_live_tor, timeout)
            .map(|(v, _)| v)
    }

    fn call_zcash_op_with_id(
        &self,
        op: &str,
        mut params: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakZcashWallet, require_live_tor)
            .inspect_err(|_| wipe_json_strings(&mut params))?;
        let wallet_id = custody_slot_for_service(self)
            .zcash_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|z| z.wallet_id.clone()))
            .unwrap_or_else(|| "default".into());
        let sgen = self.custody_posture().sgen;
        let op_id = Uuid::new_v4().to_string();
        let req = json!({
            "schemaVersion": 1,
            "opId": op_id,
            "walletId": wallet_id,
            "network": "testnet",
            "sessionGeneration": sgen,
            "op": op,
            "params": params,
        });
        sidecar.call_request(op, req, Some(op_id), timeout)
    }

    fn call_zcash_op(
        &self,
        op: &str,
        params: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_zcash_op_with_id(op, params, require_live_tor, timeout)
            .map(|(v, _)| v)
    }

    fn build_allowance_revoke(
        &self,
        chain_id: u64,
        token: &str,
        spender: &str,
        sec_profile: &str,
    ) -> Result<(Value, Value), CustodyBridgeError> {
        let built = self.wallet_rpc(
            "allowanceRevokeBuild",
            json!({
                "chainId": chain_id,
                "token": token,
                "spender": spender,
                "populateLiveParams": true,
                "simulate": true,
                "securityProfile": sec_profile,
            }),
            true,
        )?;
        let tx = built
            .get("tx")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar revoke build missing tx."))?;
        let binding = built
            .get("preview")
            .and_then(|p| p.get("binding"))
            .cloned()
            .ok_or_else(|| proto_err("Sidecar revoke build missing review binding."))?;
        Ok((tx, binding))
    }

    fn preview_safe_tx(
        &self,
        safe_tx: &Value,
        expected_hash: Option<&str>,
        mismatch_msg: &str,
    ) -> Result<Value, CustodyBridgeError> {
        let preview = self.wallet_rpc("safeTxPreview", json!({ "safeTx": safe_tx }), false)?;
        if let Some(exp) = expected_hash.filter(|h| !h.is_empty())
            && !j_str(&preview, "safeTxHashHex").is_some_and(|got| got.eq_ignore_ascii_case(exp))
        {
            return Err(rej_err("rejected", mismatch_msg));
        }
        preview
            .get("binding")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar safeTxPreview missing review binding."))
    }

    fn preview_eip1559_tx(
        &self,
        chain_id: u64,
        to: &str,
        value_wei: &str,
        data_hex: &str,
        from: Option<&str>,
        sec_profile: &str,
    ) -> Result<(Value, Value), CustodyBridgeError> {
        let mut tx = build_unsigned_eip1559_json(chain_id, to, value_wei, data_hex, from);
        let preview = self.wallet_rpc(
            "clearSignPreview",
            json!({ "tx": tx, "simulate": true, "securityProfile": sec_profile }),
            true,
        )?;
        if let Some(updated) = preview.get("tx").filter(|v| v.is_object()) {
            tx = updated.clone();
        }
        let binding = preview
            .get("binding")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar clearSignPreview missing review binding."))?;
        Ok((tx, binding))
    }

    /// Queries `cloak-wallet`'s `hardwareDevices` RPC off the UI thread and evaluates every
    /// discovered device against `cloak_core::hardware_policy` (USB-only, EOL Nano S blocked).
    pub fn scan_hardware_devices(
        &self,
        account_index: u32,
    ) -> Result<HardwareScanReport, ServiceError> {
        let mut report = HardwareScanReport {
            sidecar_staged: false,
            usb_only: true,
            bluetooth_blocked: true,
            challenge_message: hardware_challenge_message(account_index),
            derivation_path: hardware_derivation_path(account_index),
            devices: Vec::new(),
            status_message: String::new(),
        };
        let val = match self.wallet_rpc(
            "hardwareDevices",
            json!({ "accountIndex": account_index }),
            false,
        ) {
            Ok(val) => val,
            Err(CustodyBridgeError::NotStaged { detail, .. }) => {
                report.status_message = format!("Custody sidecar not staged — {detail}");
                return Ok(report);
            }
            Err(err) => return Err(err.into()),
        };
        let raw_list: Vec<RawHwDevice> = val
            .get("devices")
            .and_then(|d| serde_json::from_value(d.clone()).ok())
            .unwrap_or_default();
        report.sidecar_staged = true;
        report.usb_only = j_bool(&val, "usbOnly").unwrap_or(true);
        report.bluetooth_blocked = j_bool(&val, "bluetoothBlocked").unwrap_or(true);
        if let Some(m) = j_str(&val, "challengeMessage") {
            report.challenge_message = m.to_owned();
        }
        if let Some(p) = j_str(&val, "derivationPath") {
            report.derivation_path = p.to_owned();
        }
        report.devices = raw_list
            .into_iter()
            .map(|item| {
                let vendor = item.vendor.unwrap_or_else(|| "unknown".into());
                let model = item.model.unwrap_or_else(|| "unknown".into());
                let transport = item.transport.unwrap_or_else(|| "unknown".into());
                let fw = item.firmware_version.unwrap_or_else(|| "unverified".into());
                let host_policy = HardwareVendor::from_str_strict(&vendor)
                    .ok_or_else(|| format!("Unsupported hardware vendor '{vendor}'."))
                    .and_then(|v| {
                        let norm = model.trim().to_ascii_lowercase().replace(['-', ' '], "_");
                        let canon = match (v, norm.as_str()) {
                            (HardwareVendor::Trezor, "one") => "trezor_one",
                            (HardwareVendor::Trezor, "model_t" | "t") => "trezor_model_t",
                            (HardwareVendor::Trezor, "safe_3") => "trezor_safe_3",
                            (HardwareVendor::Trezor, "safe_5") => "trezor_safe_5",
                            (_, other) => other,
                        };
                        evaluate_hardware_policy(
                            v,
                            canon,
                            HardwareTransport::parse_loose(&transport),
                            Some(&fw),
                            item.app_version.as_deref(),
                        )
                        .map_err(|e| e.to_string())
                    });
                let (version_allowed, block_reason) = match host_policy {
                    Ok(()) if item.version_allowed => (true, None),
                    Ok(()) => (
                        false,
                        item.block_reason
                            .or_else(|| Some("Device blocked by sidecar policy.".into())),
                    ),
                    Err(reason) => (false, item.block_reason.or(Some(reason))),
                };
                LiveHardwareDevice {
                    device_id: item.device_id.unwrap_or_else(|| "usb-device".into()),
                    vendor,
                    model,
                    transport,
                    firmware_version: fw,
                    app_version: item.app_version,
                    version_allowed,
                    block_reason,
                }
            })
            .collect();
        report.status_message = if report.devices.is_empty() {
            USB_SCAN_UNAVAILABLE
                .unwrap_or("No USB test devices found.")
                .into()
        } else {
            let ok_cnt = report.devices.iter().filter(|d| d.version_allowed).count();
            format!(
                "Detected {} USB device(s) ({ok_cnt} verified allowed).",
                report.devices.len()
            )
        };
        Ok(report)
    }

    fn wallet_preview_op(
        &self,
        op: &'static str,
        chain: Option<u64>,
        expected_session: Option<Uuid>,
        fields: Value,
    ) -> Result<(Value, OpenedWalletSession), ServiceError> {
        self.wallet_preview_op_timeout(op, chain, expected_session, fields, DEFAULT_RPC_TIMEOUT)
    }

    fn wallet_preview_op_timeout(
        &self,
        op: &'static str,
        chain: Option<u64>,
        expected_session: Option<Uuid>,
        fields: Value,
        timeout: Duration,
    ) -> Result<(Value, OpenedWalletSession), ServiceError> {
        let slot = custody_slot_for_service(self);
        let session = || {
            let p = self.custody_posture();
            if p.locked {
                return Err(ServiceError::Locked("Private Funds".into()));
            }
            if p.fixture_mode || !p.tor_available || p.network_blocked() {
                return Err(blocked("Connect Private Funds through Tor."));
            }
            let opened = slot
                .wallet_opened
                .lock()
                .ok()
                .and_then(|w| w.clone())
                .filter(|w| chain.is_none_or(|id| id == w.chain_id))
                .filter(|w| expected_session.is_none_or(|id| id == w.session))
                .ok_or_else(|| blocked("Open the wallet on the selected network."))?;
            Ok(((p.sgen, p.epoch), opened))
        };
        let (version, wallet) = session()?;
        if !fields.is_object() {
            return Err(worker_err("Invalid wallet request."));
        }
        let (reply, instance) = self.call_wallet_json_with_id(op, fields, true, timeout)?;
        let (current, opened) = session()?;
        if version != current
            || instance != wallet.instance_id
            || wallet != opened
            || reply["routedViaTor"] == false
        {
            return Err(blocked("Wallet connection changed. Refresh and try again."));
        }
        Ok((reply, wallet))
    }

    pub fn prepare_privacy_pool(
        &self,
        mut req: PrivateClearSignRequest,
        session: Uuid,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        let invalid = || blocked("Wallet or quote details changed. Prepare a fresh review.");
        let kind = match req.operation_kind.as_str() {
            "ppv2.deposit" => "deposit",
            "ppv2.relayed_withdraw" => "relayed_withdraw",
            "ppv2.private_transfer" => "private_transfer",
            "ppv2.ragequit" | "ppv2.ragequit_public_exit" => "ragequit_public_exit",
            _ => return Err(invalid()),
        };
        let (amount, asset) = req.amount_display.split_once(' ').ok_or_else(invalid)?;
        let is_ragequit = kind == "ragequit_public_exit";
        let recipient = matches!(kind, "relayed_withdraw" | "private_transfer")
            .then_some(req.target_address.as_str());
        let (reply, wallet) = self.wallet_preview_op(
            "privacyPoolsPrepare",
            Some(req.chain_id),
            Some(session),
            json!({
                "kind": kind,
                "assetSymbol": asset,
                "amountDecimal": amount,
                "recipient": recipient,
            }),
        )?;
        let mut pool: PreparedPrivacyPoolsPlan = decode_wallet_view(&reply)?;
        let asset_decimals = if asset.eq_ignore_ascii_case("ETH") {
            18
        } else {
            6
        };
        let amount_ok = if is_ragequit {
            parse_checked_decimal(&pool.amount_decimal, asset_decimals)
                .is_ok_and(|u| !u.is_zero())
        } else {
            pool.amount_decimal == amount
        };
        if wallet.public_address.is_none()
            || req.rail != PrivateFundsRailId::PrivacyPoolsV2
            || pool.chain_id != req.chain_id
            || pool.kind != kind
            || pool.asset_symbol != asset
            || req.token_symbol.as_deref() != Some(asset)
            || !amount_ok
            || pool.recipient.as_deref() != recipient
            || pool.op_id.trim().is_empty()
            || pool.plan_sha256.len() != 64
            || !pool.plan_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || pool.requires_ragequit_ack != is_ragequit
            || pool.expires_at_unix <= Utc::now().timestamp()
        {
            return Err(invalid());
        }
        if is_ragequit {
            req.amount_display = format!("{} {}", pool.amount_decimal, pool.asset_symbol);
        }
        req.target_address.clone_from(&pool.processor_address);
        if let Some(summary) = &pool.privacy_impact_summary {
            req.disclosure_note.clone_from(summary);
        }
        let mut plan = self.build_private_clear_sign_review(&req)?;
        if pool.requires_ragequit_ack {
            plan.required_acks.push((
                "ragequit_public_exit".into(),
                "I understand this exit is public.".into(),
            ));
        }
        plan.plan_jcs_sha256 = sha256_prefixed_jcs(&(
            &plan.plan_jcs_sha256,
            &pool,
            wallet.instance_id,
            &wallet.wallet_id,
            &wallet.public_address,
            session,
        ))?;
        plan.approval_binding
            .artifact_or_args_sha256
            .clone_from(&plan.plan_jcs_sha256);
        pool.binding = Some((wallet, sha256_prefixed_jcs(&(&plan, &pool))?));
        plan.prepared_pool = Some(Box::new(pool));
        Ok(plan)
    }

    pub fn prewarm_privacy_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<PrivacyPoolsReadiness, ServiceError> {
        let (state, _) = self.wallet_preview_op_timeout(
            "privacyPoolsPrewarm",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        if state["perTxTorIsolated"] == false {
            return Err(worker_err(
                "Refused Privacy Pools prewarm response reporting non-Tor routing.",
            ));
        }
        PrivacyPoolsReadiness::from_state(&state, chain_id)
    }

    pub fn allocate_ephemeral_recipient(
        &self,
        chain_id: u64,
        purpose: &str,
        destination_label: &str,
    ) -> Result<AllocatedEphemeralRecipient, ServiceError> {
        let (reply, wallet) = self.wallet_preview_op(
            "allocateEphemeralRecipient",
            Some(chain_id),
            None,
            json!({
                "purpose": purpose,
                "destinationLabel": destination_label,
                "chainId": chain_id,
            }),
        )?;
        let out: AllocatedEphemeralRecipient = decode_wallet_view(&reply)?;
        if !wallet.is_separate_address(&out.address) {
            return Err(worker_err(
                "Refused ephemeral recipient matching the opened main EOA.",
            ));
        }
        Ok(out)
    }

    pub fn lean_pcs_status(
        &self,
        profile: Option<&str>,
    ) -> Result<LeanPcsStatusSummary, ServiceError> {
        let req = json!({ "profile": profile });
        match self.wallet_rpc("leanPcsStatus", req, false) {
            Ok(val) => {
                let experimental = j_bool(&val, "experimentalEnabled").unwrap_or(false);
                let hiding_mode = j_str_or(&val, "hidingMode", "NonZkPrototypeGf192");
                let is_zk = j_bool(&val, "isZeroKnowledge").unwrap_or(false);
                let gates = j_str_vec(&val, "unsatisfiedProductionGates");
                let note = if !experimental {
                    "Experimental leanPCS feature is compiled out of this production sidecar."
                        .to_owned()
                } else if !is_zk {
                    format!(
                        "Dev prototype active ({hiding_mode}; non-ZK synthetic lab only; \
                         {} production gate(s) open).",
                        gates.len()
                    )
                } else {
                    format!("Experimental leanPCS profile ready ({hiding_mode}).")
                };
                Ok(LeanPcsStatusSummary {
                    experimental_enabled: experimental,
                    profile_id: j_str_or(&val, "profileId", "daisugi-devnet-0"),
                    dialect: j_str_or(&val, "dialect", "eip8288-draft"),
                    hiding_mode,
                    is_zero_knowledge: is_zk,
                    interoperating_execution_clients: val
                        .get("interoperatingExecutionClients")
                        .and_then(Value::as_u64)
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or(0),
                    unsatisfied_production_gates: gates,
                    note,
                })
            }
            Err(CustodyBridgeError::SidecarRejected { message, .. }) => {
                Ok(LeanPcsStatusSummary {
                    experimental_enabled: false,
                    profile_id: "hegota-devnet-0".into(),
                    dialect: "compiled-out".into(),
                    hiding_mode: "disabled".into(),
                    is_zero_knowledge: false,
                    interoperating_execution_clients: 0,
                    unsatisfied_production_gates: vec![
                        "lean-pcs-experimental feature disabled in production build".into(),
                    ],
                    note: message,
                })
            }
            Err(err) => Err(err.into()),
        }
    }

    pub fn sync_railgun_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<RailgunWalletSnapshot, ServiceError> {
        let (snap_val, _) = self.wallet_preview_op_timeout(
            "sync",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        let notes_val = self
            .wallet_preview_op("notesAndUtxos", Some(chain_id), Some(session), json!({}))
            .map(|(v, _)| v)
            .unwrap_or_else(|_| json!({}));
        Ok(decode_railgun_snapshot(chain_id, &snap_val, &notes_val))
    }

    pub fn prewarm_railgun_artifacts(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<RailgunArtifactStatus, ServiceError> {
        let (val, _) = self.wallet_preview_op_timeout(
            "prewarm",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        decode_wallet_view(&val)
    }

    pub fn prepare_railgun_op(
        &self,
        mut req: PrivateClearSignRequest,
        session: Uuid,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        let invalid = || blocked("Wallet or RAILGUN quote details changed. Prepare a fresh review.");
        let (amount_dec, asset) = req.amount_display.split_once(' ').ok_or_else(invalid)?;
        let (token_addr, decimals) = railgun_token_meta(req.chain_id, asset)
            .ok_or_else(|| blocked("Choose USDC or ETH on a supported RAILGUN network."))?;
        let atomic = parse_checked_decimal(amount_dec, decimals)
            .map_err(|e| blocked(e.to_string()))?;
        if atomic.is_zero() {
            return Err(blocked("Amount must be greater than zero."));
        }
        let amount_atomic = atomic.to_dec_string();
        let (action_kind, action_json, recipient_opt) = match req.operation_kind.as_str() {
            "railgun.deposit" => {
                let tok = if asset.eq_ignore_ascii_case("ETH") {
                    Value::Null
                } else {
                    json!(token_addr)
                };
                (
                    "deposit",
                    json!({ "kind": "deposit", "token": tok, "amount": amount_atomic }),
                    None,
                )
            }
            "railgun.send" => {
                let to = req.target_address.trim().to_owned();
                if !to.starts_with("0zk") || to.len() < 60 {
                    return Err(blocked("Enter a valid RAILGUN 0zk recipient address."));
                }
                (
                    "send",
                    json!({
                        "kind": "send",
                        "token": token_addr,
                        "amount": amount_atomic,
                        "to": to,
                    }),
                    Some(to),
                )
            }
            "railgun.withdraw" => {
                let bytes = parse_eip55_or_hex_address(&req.target_address)
                    .map_err(|e| blocked(e.to_string()))?;
                if bytes == [0u8; 20] {
                    return Err(blocked("Zero target EVM address is blocked."));
                }
                let to = eip55_checksum(&bytes);
                (
                    "withdraw",
                    json!({
                        "kind": "withdraw",
                        "token": token_addr,
                        "amount": amount_atomic,
                        "to": to,
                    }),
                    Some(to),
                )
            }
            _ => return Err(invalid()),
        };
        let (reply, wallet) = self.wallet_preview_op(
            "quote",
            Some(req.chain_id),
            Some(session),
            json!({
                "action": action_json,
                "broadcast": { "mode": "self_eoa" },
            }),
        )?;
        let protocol_fee = j_nonempty(&reply, "protocolFee")
            .ok_or_else(invalid)?
            .to_owned();
        let arrives = j_nonempty(&reply, "arrives")
            .ok_or_else(invalid)?
            .to_owned();
        let network_fee = j_nonempty(&reply, "networkFee")
            .ok_or_else(invalid)?
            .to_owned();
        let broadcast_mode = j_str_or(&reply, "broadcastMode", "self_eoa");
        if action_kind == "deposit" {
            let self_addr = wallet
                .public_address
                .clone()
                .ok_or_else(|| blocked("Open an EVM wallet with a public address first."))?;
            req.target_address = self_addr;
        }
        let expires_at_unix = Utc::now().timestamp() + 180;
        let mut rg = PreparedRailgunQuote {
            chain_id: req.chain_id,
            action_kind: action_kind.into(),
            token_symbol: asset.to_owned(),
            amount_decimal: amount_dec.to_owned(),
            recipient: recipient_opt,
            protocol_fee_atomic: protocol_fee,
            arrives_atomic: arrives,
            network_fee_wei: network_fee,
            broadcast_mode,
            expires_at_unix,
            quote_json: reply,
            binding: None,
        };
        let mut plan = self.build_private_clear_sign_review(&req)?;
        plan.plan_jcs_sha256 = sha256_prefixed_jcs(&(
            &plan.plan_jcs_sha256,
            &rg,
            wallet.instance_id,
            &wallet.wallet_id,
            &wallet.public_address,
            session,
        ))?;
        plan.approval_binding
            .artifact_or_args_sha256
            .clone_from(&plan.plan_jcs_sha256);
        rg.binding = Some((wallet, sha256_prefixed_jcs(&(&plan, &rg))?));
        plan.prepared_railgun = Some(Box::new(rg));
        Ok(plan)
    }

    pub fn privacy_pool_readiness(
        &self,
        chain: u64,
        session: Uuid,
        op_id: Option<&str>,
    ) -> Result<PrivacyPoolsReadiness, ServiceError> {
        let op = if op_id.is_some() {
            "privacyPoolsReconcile"
        } else {
            "privacyPoolsState"
        };
        let (state, _) =
            self.wallet_preview_op(op, Some(chain), Some(session), json!({ "opId": op_id }))?;
        if op_id.is_some() && state["perTxTorIsolated"] != true {
            return Err(blocked("Refresh the wallet connection."));
        }
        PrivacyPoolsReadiness::from_state(&state, chain)
    }

    pub fn sync_privacy_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<(PoolStatsSnapshot, PrivacyPoolsReadiness), ServiceError> {
        let (state, _) =
            self.wallet_preview_op("privacyPoolsSync", Some(chain_id), Some(session), json!({}))?;
        let stats: PoolStatsSnapshot = decode_wallet_view(&state["poolStats"])?;
        if state["supportedOnChain"] != true
            || state["perTxTorIsolated"] != true
            || state["syncedBlock"] != stats.as_of_block
            || stats.as_of_block == 0
            || stats.chain_id != chain_id
            || stats.protocol != "privacy_pools_v2"
        {
            return Err(worker_err(
                "Couldn’t verify the selected pool over Tor. Sync again.",
            ));
        }
        Ok((stats, PrivacyPoolsReadiness::from_state(&state, chain_id)?))
    }

    pub fn private_ai_fund_quote(
        &self,
        request: PrivateQuoteRequest,
    ) -> Result<PrivateQuotePreview, ServiceError> {
        let target = match (
            request.destination_chain_id,
            request.destination_token_symbol,
        ) {
            (1, "ETH") => "zkapiEth",
            (8453, "USDC") => "veniceBaseUsdc",
            (4217, "USDC.e") => "boundlessTempoUsdce",
            _ => return Err(blocked("Choose a supported AI provider.")),
        };
        let (reply, wallet) = self.wallet_preview_op(
            "privateAiFundQuote",
            Some(request.source_chain_id),
            None,
            json!({
                "target": target,
                "sourceChainId": request.source_chain_id,
                "sourceTokenSymbol": request.source_token_symbol,
                "sourceAmountDecimal": request.source_amount_decimal,
                "maxSlippageBps": request.max_slippage_bps,
                "requireIsolatedTorCircuit": true,
                "destinationDepositAddress": request.recipient_address,
            }),
        )?;
        if reply["target"] != target
            || reply["destinationDepositAddress"] != json!(request.recipient_address)
            || reply["sourceAmountDecimal"] != request.source_amount_decimal
            || !reply["estimatedAiCreditsUsd"].is_string()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        let preview = request.preview(reply)?;
        let addr = preview
            .fresh_ephemeral_address
            .as_deref()
            .unwrap_or_default();
        if !wallet.is_separate_address(addr)
            || request
                .recipient_address
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(addr))
        {
            return Err(worker_err(
                "Couldn’t verify the one-time address. Request a new quote.",
            ));
        }
        Ok(preview)
    }

    pub fn private_swap_quote(
        &self,
        request: PrivateQuoteRequest,
    ) -> Result<PrivateQuotePreview, ServiceError> {
        let (reply, _) = self.wallet_preview_op(
            "privateSwapQuote",
            Some(request.source_chain_id),
            None,
            json!({
                "sourceChainId": request.source_chain_id,
                "destinationChainId": request.destination_chain_id,
                "sellTokenSymbol": request.source_token_symbol,
                "buyTokenSymbol": request.destination_token_symbol,
                "sellAmountDecimal": request.source_amount_decimal,
                "maxSlippageBps": request.max_slippage_bps,
                "recipientAddress": request.recipient_address,
            }),
        )?;
        if reply["sellAmountDecimal"] != request.source_amount_decimal
            || reply["recipientAddress"] != json!(request.recipient_address)
            || reply["slippageBps"] != request.max_slippage_bps
            || !reply["expectedBuyAmountDecimal"].is_string()
            || !reply["freshEphemeralAddress"].is_null()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        request.preview(reply)
    }

    pub fn ephemeral_vaults(&self) -> Result<Vec<EphemeralVaultStatus>, ServiceError> {
        let (reply, wallet) = self.wallet_preview_op("ephemeralVaults", None, None, json!({}))?;
        let mut vaults: Vec<EphemeralVaultStatus> = decode_wallet_view(&reply["vaults"])?;
        let (mut indices, mut addresses) = (BTreeSet::new(), BTreeSet::new());
        for v in &mut vaults {
            if !indices.insert(v.address_index)
                || !addresses.insert(v.ephemeral_address.trim().to_ascii_lowercase())
                || !wallet.is_separate_address(&v.ephemeral_address)
                || v.polled_chain_id.is_some_and(|id| id != wallet.chain_id)
            {
                return Err(worker_err(
                    "Couldn’t verify the wallet’s one-time addresses. Refresh vaults.",
                ));
            }
            if v.polled_chain_id.is_none() || v.balance_read_failed {
                continue;
            }
            parse_checked_decimal(&v.live_usdc_decimal, 6)?;
            parse_checked_decimal(&v.live_eth_decimal, 18)?;
            if let Some(weth) = &v.live_weth_decimal {
                parse_checked_decimal(weth, 18)?;
            }
            if v.can_sweep_on_active_network == Some(true) && v.sweep_blocked_reason.is_none() {
                v.sweep_request_id = Some(wallet.sweep_id(v));
            }
        }
        Ok(vaults)
    }

    /// Balance preview only. The wallet has no dry-run fee RPC. Never submit a sweep.
    pub fn simulate_owner_pool_sweep(
        &self,
        address_index: u32,
        request_id: Uuid,
    ) -> Result<SweepSimulation, ServiceError> {
        if request_id.is_nil() {
            return Err(blocked("Refresh vaults to start a preview."));
        }
        let vault = self
            .ephemeral_vaults()?
            .into_iter()
            .find(|v| v.address_index == address_index && v.sweep_request_id == Some(request_id))
            .ok_or_else(|| {
                blocked("Vault or balance changed. Refresh vaults before previewing.")
            })?;
        let chain = vault
            .polled_chain_id
            .ok_or(ServiceError::PlanDigestMismatch)?;
        let (reply, wallet) = self.wallet_preview_op("poolStats", Some(chain), None, json!({}))?;
        let stats: PoolStatsSnapshot = decode_wallet_view(&reply)?;
        let (protocol, pool) = if chain == 8453 {
            ("privacy_pools_v2", "Privacy Pools v2")
        } else {
            ("railgun", "RAILGUN")
        };
        if wallet.sweep_id(&vault) != request_id
            || stats.chain_id != chain
            || stats.protocol != protocol
            || stats.as_of_block == 0
            || stats.is_stale()
        {
            return Err(worker_err(
                "Pool data unavailable. Refresh the wallet and try again.",
            ));
        }
        let (symbol, amount_decimal) =
            if !parse_checked_decimal(&vault.live_usdc_decimal, 6)?.is_zero() {
                ("USDC", vault.live_usdc_decimal)
            } else if let Some(weth) = vault.live_weth_decimal.filter(|_| chain != 8453)
                && !parse_checked_decimal(&weth, 18)?.is_zero()
            {
                ("WETH", weth)
            } else {
                let reserve = if matches!(chain, 8453 | 42161 | 137) {
                    "0.0002"
                } else {
                    "0.003"
                };
                let amount = parse_checked_decimal(&vault.live_eth_decimal, 18)?
                    .checked_sub(parse_checked_decimal(reserve, 18)?)
                    .filter(|n| !n.is_zero())
                    .ok_or_else(|| blocked("No ETH remains after the gas reserve."))?;
                ("ETH", format_exact_decimal(amount, 18, true))
            };
        Ok(SweepSimulation {
            address_index,
            pool,
            amount_decimal,
            symbol,
        })
    }

    /// Checks the wallet's default USDC spenders over Private Funds Tor.
    pub fn scan_token_allowances(
        &self,
        owner: Option<&str>,
    ) -> Result<Vec<LiveAllowanceEntry>, ServiceError> {
        self.scan_token_allowances_with_targets(owner, &[])
    }

    /// Checks ERC-20 token approvals over Private Funds Tor, supporting both the default USDC
    /// spender set (when `targets` is empty) and arbitrary custom `(token, spender)` pairs.
    pub fn scan_token_allowances_with_targets(
        &self,
        owner: Option<&str>,
        targets: &[CustomAllowanceTarget],
    ) -> Result<Vec<LiveAllowanceEntry>, ServiceError> {
        let owner = owner.map(str::trim).filter(|s| !s.is_empty());
        let mut req = json!({ "securityProfile": self.custody_posture().profile_wire });
        if let Some(addr) = owner {
            let checked = parse_eip55_or_hex_address(addr).map_err(|e| blocked(e.to_string()))?;
            req["owner"] = json!(eip55_checksum(&checked));
        }
        if !targets.is_empty() {
            let mut encoded_targets = Vec::with_capacity(targets.len());
            for t in targets {
                let tok = parse_eip55_or_hex_address(&t.token)
                    .map_err(|e| blocked(format!("Token address: {e}")))?;
                let sp = parse_eip55_or_hex_address(&t.spender)
                    .map_err(|e| blocked(format!("Spender address: {e}")))?;
                if tok == [0u8; 20] || sp == [0u8; 20] {
                    return Err(blocked(
                        "Custom allowance scan requires non-zero token and spender addresses.",
                    ));
                }
                encoded_targets.push(json!({
                    "token": eip55_checksum(&tok),
                    "spender": eip55_checksum(&sp),
                    "tokenSymbol": t.token_symbol.as_deref().unwrap_or("ERC20"),
                    "tokenDecimals": t.token_decimals.unwrap_or(18),
                    "spenderLabel": t.spender_label.as_deref().unwrap_or("Custom Spender"),
                }));
            }
            req["targets"] = Value::Array(encoded_targets);
        }
        let val = self.wallet_rpc("allowanceScan", req, true)?;
        let chain_id = val
            .get("chainId")
            .and_then(Value::as_u64)
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                worker_err("Allowance scan response omitted a valid numeric chainId.")
            })?;
        if chain_id != 31_337 && j_bool(&val, "routedViaTor") != Some(true) {
            return Err(worker_err(
                "Refused allowance scan response that was not routed over Private Funds Tor.",
            ));
        }
        if targets.is_empty() && !matches!(chain_id, 1 | 137 | 8_453 | 42_161 | 11_155_111) {
            return Err(blocked(format!(
                "Default USDC scans are unavailable on chain {chain_id}. Add a custom token + spender pair to scan on this chain."
            )));
        }
        let wallet = j_str(&val, "owner").unwrap_or_default();
        if !is_valid_evm_address(wallet) || owner.is_some_and(|a| !wallet.eq_ignore_ascii_case(a)) {
            return Err(worker_err("Allowance scan returned an unexpected wallet."));
        }
        let raw_items: Vec<RawAllowanceItem> = val
            .get("allowances")
            .filter(|v| v.is_array())
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| worker_err("Allowance scan returned no results list."))?;
        raw_items
            .into_iter()
            .map(|item| {
                if !is_valid_evm_address(&item.token) || !is_valid_evm_address(&item.spender) {
                    return Err(worker_err("Invalid address in allowance scan."));
                }
                let sym = item.token_symbol.unwrap_or_else(|| "ERC20".into());
                let raw = item.allowance_raw.unwrap_or_else(|| "0".into());
                let is_zero = U256::from_ascii_digits(raw.trim()).is_ok_and(|u| u == U256::ZERO);
                let state = if item.is_unlimited {
                    AllowanceBadgeState::UnlimitedRisk
                } else if is_zero {
                    AllowanceBadgeState::RevokedVerified
                } else {
                    AllowanceBadgeState::BoundedActive
                };
                let amount_display = item
                    .allowance_formatted
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{raw} {sym}"));
                let spender_label = item
                    .spender_label
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| item.spender.clone());
                Ok(LiveAllowanceEntry {
                    id: format!("{chain_id}:{wallet}:{}:{}", item.token, item.spender)
                        .to_ascii_lowercase(),
                    chain_id,
                    token_symbol: sym,
                    token_decimals: item
                        .token_decimals
                        .and_then(|d| u8::try_from(d).ok())
                        .unwrap_or(18),
                    token_address: item.token,
                    spender_label,
                    spender_address: item.spender,
                    allowance_raw: raw,
                    amount_display,
                    state,
                })
            })
            .collect()
    }

    /// Queries live Gnosis Safe v1.4.1 on-chain state (`nonce`, `threshold`, `owners`) via
    /// `cloak-wallet`'s `safeState` RPC strictly over Private Funds Tor.
    pub fn fetch_safe_state(&self, safe_address: &str) -> Result<LiveSafeState, ServiceError> {
        let checked = parse_eip55_or_hex_address(safe_address)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        if checked == [0u8; 20] {
            return Err(ServiceError::ExecutionBlocked(
                "Zero Safe address is blocked.".into(),
            ));
        }
        let profile = {
            let g = self.inner.lock().expect("service lock");
            g.meta.security_profile.clone()
        };
        let mut fields = Map::new();
        fields.insert("safeAddress".into(), json!(eip55_checksum(&checked)));
        fields.insert("securityProfile".into(), json!(profile));
        let val = self.wallet_rpc("safeState", Value::Object(fields), true)?;
        let chain_id = val.get("chainId").and_then(Value::as_u64).unwrap_or(0);
        let routed_via_tor = val
            .get("routedViaTor")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if chain_id != 31_337 && !routed_via_tor {
            return Err(ServiceError::Worker(
                "Refused Safe state response not routed over Private Funds Tor.".into(),
            ));
        }
        let owners = val
            .get("owners")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(LiveSafeState {
            chain_id,
            safe_address: val
                .get("safeAddress")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| eip55_checksum(&checked)),
            nonce: val.get("nonce").and_then(Value::as_u64).unwrap_or(0),
            threshold: val.get("threshold").and_then(Value::as_u64).unwrap_or(1),
            owners,
            routed_via_tor,
        })
    }

    /// Reads native OS P-256 passkey signer status for Gnosis Safe `SafeWebAuthnSigner`.
    pub fn safe_passkey_status(&self) -> cloak_platform::passkey::SafePasskeyStatus {
        cloak_platform::passkey::safe_passkey_status(
            cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
        )
    }

    /// Enrolls (or loads) the native OS P-256 passkey for Gnosis Safe `SafeWebAuthnSigner`.
    pub fn ensure_safe_passkey(
        &self,
    ) -> Result<cloak_platform::passkey::SafePasskeyStatus, ServiceError> {
        cloak_platform::passkey::ensure_safe_passkey_key(
            cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
        )
        .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))
    }

    /// Reads live protocol state (`morpho`, `stake_eth`, `cow_orders`, `ens`) via `cloak-wallet`'s
    /// `defiReadState` RPC over Private Funds Tor.
    pub fn read_defi_state(
        &self,
        module: &str,
        owner: Option<&str>,
        vault_address: Option<&str>,
        morpho_market_id_hex: Option<&str>,
        ens_name: Option<&str>,
    ) -> Result<LiveDefiState, ServiceError> {
        let profile = {
            let g = self.inner.lock().expect("service lock");
            g.meta.security_profile.clone()
        };
        let mut fields = Map::new();
        fields.insert("module".into(), json!(module));
        fields.insert("securityProfile".into(), json!(profile));
        if let Some(o) = owner.map(str::trim).filter(|s| !s.is_empty()) {
            let checked = parse_eip55_or_hex_address(o)
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            fields.insert("owner".into(), json!(eip55_checksum(&checked)));
        }
        if let Some(v) = vault_address.map(str::trim).filter(|s| !s.is_empty()) {
            let checked = parse_eip55_or_hex_address(v)
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            fields.insert("vaultAddress".into(), json!(eip55_checksum(&checked)));
        }
        if let Some(m) = morpho_market_id_hex
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fields.insert("morphoMarketIdHex".into(), json!(m));
        }
        if let Some(n) = ens_name.map(str::trim).filter(|s| !s.is_empty()) {
            fields.insert("ensName".into(), json!(n));
        }
        let val = self.wallet_rpc("defiReadState", Value::Object(fields), true)?;
        let chain_id = val.get("chainId").and_then(Value::as_u64).unwrap_or(0);
        let routed_via_tor = val
            .get("routedViaTor")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if chain_id != 31_337 && !routed_via_tor {
            return Err(ServiceError::Worker(
                "Refused DeFi state response not routed over Private Funds Tor.".into(),
            ));
        }
        let pairs = val
            .get("fields")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        Some((
                            item.get("label")?.as_str()?.to_owned(),
                            item.get("value")?.as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(LiveDefiState {
            module: val
                .get("module")
                .and_then(Value::as_str)
                .unwrap_or(module)
                .to_owned(),
            chain_id,
            owner: val
                .get("owner")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            routed_via_tor,
            summary: val
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("DeFi state loaded.")
                .to_owned(),
            fields: pairs,
        })
    }

    /// Builds an ABI-encoded EOA or atomic Gnosis Safe `MultiSendCallOnly` DeFi execution plan
    /// via `cloak-wallet`'s `defiBuildPlan` RPC (`populateLiveParams` + Tor simulation).
    pub fn build_defi_plan(
        &self,
        req: &LiveDefiPlanRequest,
    ) -> Result<LiveDefiPlanResult, ServiceError> {
        let profile = {
            let g = self.inner.lock().expect("service lock");
            g.meta.security_profile.clone()
        };
        let mut fields = Map::new();
        fields.insert("module".into(), json!(req.module));
        fields.insert("action".into(), json!(req.action));
        fields.insert("chainId".into(), json!(req.chain_id));
        fields.insert("safeNonce".into(), json!(req.safe_nonce));
        fields.insert("resetApprovalAfter".into(), json!(req.reset_approval_after));
        fields.insert("populateLiveParams".into(), json!(true));
        fields.insert("simulate".into(), json!(true));
        fields.insert("securityProfile".into(), json!(profile));
        let mut insert_opt = |k: &str, v: &Option<String>| {
            if let Some(s) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                fields.insert(k.into(), json!(s));
            }
        };
        insert_opt("from", &req.from);
        insert_opt("receiver", &req.receiver);
        insert_opt("safeAddress", &req.safe_address);
        insert_opt("vaultAddress", &req.vault_address);
        insert_opt("assetToken", &req.asset_token);
        insert_opt("amountRaw", &req.amount_raw);
        insert_opt("sellToken", &req.sell_token);
        insert_opt("buyToken", &req.buy_token);
        insert_opt("partSellAmountRaw", &req.part_sell_amount_raw);
        insert_opt("minPartLimitRaw", &req.min_part_limit_raw);
        insert_opt("orderHashHex", &req.order_hash_hex);
        insert_opt("ensName", &req.ens_name);
        insert_opt("ensResolver", &req.ens_resolver);
        insert_opt("ensTargetAddress", &req.ens_target_address);
        insert_opt("ensTextKey", &req.ens_text_key);
        insert_opt("ensTextValue", &req.ens_text_value);
        if let Some(n) = req.num_parts {
            fields.insert("numParts".into(), json!(n));
        }
        if let Some(f) = req.frequency_seconds {
            fields.insert("frequencySeconds".into(), json!(f));
        }
        if let Some(s) = req.span_seconds {
            fields.insert("spanSeconds".into(), json!(s));
        }
        let val = self.wallet_rpc("defiBuildPlan", Value::Object(fields), true)?;
        let execution_mode = val
            .get("executionMode")
            .and_then(Value::as_str)
            .unwrap_or("eoa")
            .to_owned();
        let atomic_batch = val
            .get("atomicBatch")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let order_hash_hex = val
            .get("orderHashHex")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let notes = val
            .get("notes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        if let Some(stx_val) = val.get("safeTx").filter(|v| v.is_object()) {
            let safe_tx: wallet_clear_sign_core::SafeTxInputCore =
                serde_json::from_value(stx_val.clone()).map_err(|e| {
                    ServiceError::Worker(format!("Decode defiBuildPlan safeTx: {e}"))
                })?;
            return Ok(LiveDefiPlanResult {
                module: req.module.clone(),
                action: req.action.clone(),
                execution_mode,
                atomic_batch,
                chain_id: safe_tx.chain_id,
                target_address: safe_tx.to.clone(),
                value_wei_dec: safe_tx.value_wei.clone(),
                calldata_hex: safe_tx.data_hex.clone(),
                safe_tx: Some(safe_tx),
                order_hash_hex,
                notes,
            });
        }
        let tx = val.get("tx").filter(|v| v.is_object()).ok_or_else(|| {
            ServiceError::Worker("defiBuildPlan returned neither safeTx nor tx.".into())
        })?;
        let target_address = tx
            .get("to")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let value_wei_dec = tx
            .get("valueWei")
            .and_then(Value::as_str)
            .unwrap_or("0")
            .to_owned();
        let calldata_hex = tx
            .get("dataHex")
            .and_then(Value::as_str)
            .unwrap_or("0x")
            .to_owned();
        let chain_id = tx
            .get("chainId")
            .and_then(Value::as_u64)
            .unwrap_or(req.chain_id);
        Ok(LiveDefiPlanResult {
            module: req.module.clone(),
            action: req.action.clone(),
            execution_mode,
            atomic_batch,
            chain_id,
            target_address,
            value_wei_dec,
            calldata_hex,
            safe_tx: None,
            order_hash_hex,
            notes,
        })
    }

    /// Resolves an ENS `.eth` name strictly over Private Funds' isolated Tor circuit via
    /// `cloak-wallet`'s `resolveEns` op (including ERC-3668 CCIP-Read SSRF validation).
    pub fn resolve_ens_over_tor(&self, name: &str) -> Result<EnsResolutionResult, ServiceError> {
        let (normalized, local_hash) = validate_ens_name_and_hash(name).map_err(blocked)?;
        let val = self.wallet_rpc("resolveEns", json!({ "name": normalized }), true)?;
        let routed_via_isolated_tor = j_bool(&val, "routedViaIsolatedTor").unwrap_or(false);
        if !routed_via_isolated_tor {
            return Err(worker_err(
                "Refused ENS resolution response that was not routed over isolated Tor.",
            ));
        }
        if let Some(got) = j_str(&val, "namehash")
            && !got.eq_ignore_ascii_case(&local_hash)
        {
            return Err(worker_err(
                "Refused ENS resolution response whose namehash did not match the requested name.",
            ));
        }
        let address = j_nonempty(&val, "address")
            .map(|raw| {
                let bytes = parse_eip55_or_hex_address(raw)
                    .map_err(|e| worker_err(format!("Invalid ENS address returned: {e}")))?;
                if bytes == [0u8; 20] {
                    return Err(worker_err(
                        "Refused ENS resolution returning the zero address.",
                    ));
                }
                Ok(eip55_checksum(&bytes))
            })
            .transpose()?;
        Ok(EnsResolutionResult {
            name: j_str_or(&val, "name", &normalized),
            namehash: j_str_or(&val, "namehash", &local_hash),
            resolver: j_str_or(&val, "resolver", ""),
            address,
            stealth_meta_address: j_str(&val, "stealthMetaAddress").map(str::to_owned),
            routed_via_isolated_tor,
            ccip_used: j_bool(&val, "ccipUsed").unwrap_or(false),
            wildcard_used: j_bool(&val, "wildcardUsed").unwrap_or(false),
        })
    }

    fn presence_wallet_secret_field(
        &self,
        presence: &PresenceEvidence,
        action: &str,
        audit_msg: &str,
        op: &str,
        field: &str,
        empty_err: &str,
    ) -> Result<String, ServiceError> {
        self.authorize_recovery(presence, &action.replace('_', " "))?;
        let mut val = self.wallet_rpc(op, json!({}), false)?;
        let extracted = j_nonempty(&val, field).map(str::to_owned);
        wipe_json_strings(&mut val);
        let secret = extracted.ok_or_else(|| worker_err(empty_err))?;
        self.record_custody_success(action, audit_msg);
        Ok(secret)
    }

    fn open_verified_credential_store(&self) -> Result<EncryptedCredentialStore, ServiceError> {
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        reject_symlink_path(&cred_path).map_err(|e| blocked(format!("Unsafe vault store: {e}")))?;
        EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
            .map_err(|e| worker_err(e.to_string()))
    }

    /// Generates a fresh 12-word BIP-39 EVM shielded seed via `cloak-wallet` behind fresh OS presence.
    pub fn create_evm_shielded_seed(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<SeedCreateResult, ServiceError> {
        let phrase = self.presence_wallet_secret_field(
            presence,
            "evm_seed_create",
            "Generated ephemeral 12-word EVM shielded seed via verified custody sidecar.",
            "phrase",
            "phrase",
            "Custody sidecar returned an empty recovery phrase.",
        )?;
        Ok(SeedCreateResult {
            word_count: phrase.split_whitespace().count(),
            phrase,
            sidecar_kind: CustodySidecarKind::CloakWallet,
        })
    }

    /// Opens / imports a 12-word EVM shielded seed in `cloak-wallet` over Tor behind fresh OS presence.
    pub fn import_evm_shielded_seed(
        &self,
        phrase: &str,
        chain_id: u64,
        presence: &PresenceEvidence,
    ) -> Result<SeedImportResult, ServiceError> {
        let clean = ZeroizingText::new(validate_seed_words(phrase, 12)?);
        self.authorize_recovery(presence, &format!("EVM wallet import on chain {chain_id}"))?;
        let rpc = default_https_rpc_for_chain(chain_id)?;
        let slot = custody_slot_for_service(self);
        let state_dir = slot.data_dir.join("shielded-wallet");
        let _ = make_owner_only_dir(&state_dir);

        *slot.wallet_opened.lock().expect("wallet session") = None;
        let (val, instance_id) = self.call_wallet_json_with_id(
            "open",
            json!({
                "secret": { "phrase": &*clean },
                "network": { "chainID": chain_id, "rpc": rpc },
                "stateDirectory": state_dir,
            }),
            true,
            BROADCAST_RPC_TIMEOUT,
        )?;
        drop(clean);
        let wallet_id = j_str(&val, "walletID")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| worker_err("Missing wallet identity."))?
            .to_owned();
        let private_address = j_str_or(&val, "privateAddress", "");
        let public_address = j_str(&val, "publicAddress").map(str::to_owned);
        let synced_block = val
            .get("syncedBlock")
            .or_else(|| val.get("snapshot").and_then(|s| s.get("block")))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let balance_summary = val.get("snapshot").and_then(summarize_wallet_snapshot);
        if let Ok(mut opened) = slot.wallet_opened.lock() {
            *opened = Some(OpenedWalletSession {
                session: Uuid::new_v4(),
                wallet_id: wallet_id.clone(),
                instance_id,
                chain_id,
                private_address: private_address.clone(),
                public_address: public_address.clone(),
                synced_block,
                balance_summary,
            });
        }
        self.record_custody_success(
            "evm_seed_import",
            &format!("Opened 12-word EVM shielded wallet on chain {chain_id}."),
        );
        Ok(SeedImportResult {
            wallet_id,
            chain_id,
            private_address,
            public_address,
            synced_block,
        })
    }

    /// Exports the active RAILGUN 0zk viewing key from `cloak-wallet` behind fresh OS presence.
    pub fn reveal_railgun_viewing_key(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<String, ServiceError> {
        self.presence_wallet_secret_field(
            presence,
            "railgun_viewing_key_export",
            "Exported volatile RAILGUN viewing key from verified custody sidecar.",
            "exportViewingKey",
            "viewingKey",
            "No RAILGUN viewing key returned (open a 12-word shielded wallet first).",
        )
    }

    fn record_zcash_opened_from_reply(
        slot: &ServiceCustodySlot,
        instance_id: u64,
        val: &Value,
        fallback_bday: u64,
        bad_addr_err: &str,
    ) -> Result<(String, String, u64, Vec<String>), ServiceError> {
        let wallet_id = j_str_or(val, "walletId", "default");
        let unified_address = j_str_or(val, "unifiedAddress", "");
        if is_blocked_zcash_address(&unified_address) {
            return Err(worker_err(bad_addr_err));
        }
        let bday = val
            .get("birthdayHeight")
            .and_then(Value::as_u64)
            .unwrap_or(fallback_bday);
        let pending_txids = j_str_vec(val, "pendingTxids");
        if let Ok(mut opened) = slot.zcash_opened.lock() {
            *opened = Some(OpenedZcashSession {
                instance_id,
                wallet_id: wallet_id.clone(),
                unified_address: unified_address.clone(),
                spendable_zatoshis: 0,
                synced_height: 0,
                tip_height: 0,
                pending_txids: pending_txids.clone(),
            });
        }
        Ok((wallet_id, unified_address, bday, pending_txids))
    }

    /// Generates a fresh isolated 24-word Zcash Orchard seed via `cloak-zcash-wallet`.
    pub fn create_zcash_seed(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<ZcashCreateResult, ServiceError> {
        self.authorize_recovery(presence, "Zcash wallet creation")?;
        let slot = custody_slot_for_service(self);
        let db_key = ZeroizingText::new(load_or_create_zcash_db_key_hex(&slot.data_dir)?);
        let (mut val, instance_id) = self.call_zcash_op_with_id(
            "CreateWallet",
            json!({ "dbKeyHex": &*db_key, "endpoint": Value::Null }),
            false,
            DEFAULT_RPC_TIMEOUT,
        )?;
        drop(db_key);
        let mut mnemonic24 = ZeroizingText::new(j_str_or(&val, "mnemonic24", ""));
        if mnemonic24.split_whitespace().count() != 24 {
            wipe_json_strings(&mut val);
            return Err(worker_err(
                "Zcash sidecar did not return a valid 24-word recovery phrase.",
            ));
        }
        let reply = Self::record_zcash_opened_from_reply(
            &slot,
            instance_id,
            &val,
            0,
            "Refused non-Orchard transparent or Sapling Zcash address.",
        );
        wipe_json_strings(&mut val);
        let (wallet_id, unified_address, birthday_height, _) = reply?;
        self.record_custody_success(
            "zcash_seed_create",
            "Created isolated 24-word Zcash Orchard wallet via verified sidecar.",
        );
        Ok(ZcashCreateResult {
            wallet_id,
            mnemonic24: mnemonic24.take(),
            unified_address,
            birthday_height,
        })
    }

    /// Restores an isolated 24-word Zcash Orchard seed via `cloak-zcash-wallet`.
    pub fn restore_zcash_seed(
        &self,
        mnemonic24: &str,
        birthday_height: Option<u64>,
        presence: &PresenceEvidence,
    ) -> Result<ZcashRestoreResult, ServiceError> {
        let clean = ZeroizingText::new(validate_seed_words(mnemonic24, 24)?);
        self.authorize_recovery(presence, "Zcash wallet restore")?;
        let slot = custody_slot_for_service(self);
        let db_key = ZeroizingText::new(load_or_create_zcash_db_key_hex(&slot.data_dir)?);
        let (val, instance_id) = self.call_zcash_op_with_id(
            "RestoreWallet",
            json!({
                "mnemonic24": &*clean,
                "dbKeyHex": &*db_key,
                "birthdayHeight": birthday_height,
                "useQsk": true,
                "endpoint": DEFAULT_ZCASH_TESTNET_ENDPOINT,
            }),
            true,
            BROADCAST_RPC_TIMEOUT,
        )?;
        drop(clean);
        drop(db_key);
        let network = j_str_or(&val, "network", "testnet");
        let (wallet_id, unified_address, birthday_height, pending_txids) =
            Self::record_zcash_opened_from_reply(
                &slot,
                instance_id,
                &val,
                birthday_height.unwrap_or(0),
                "Refused non-Orchard transparent or Sapling Zcash address on restore.",
            )?;
        self.record_custody_success(
            "zcash_seed_restore",
            "Restored isolated 24-word Zcash Orchard wallet via verified sidecar.",
        );
        Ok(ZcashRestoreResult {
            wallet_id,
            network,
            unified_address,
            birthday_height,
            pending_txids,
        })
    }

    fn require_backup_passphrase(passphrase: &str) -> Result<(), ServiceError> {
        if passphrase.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
            return Err(blocked(format!(
                "Use a recovery passphrase of at least {} characters.",
                WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
            )));
        }
        Ok(())
    }

    fn prepare_backup_dest(
        data_dir: &Path,
        prefix: &str,
        ext: &str,
    ) -> Result<PathBuf, ServiceError> {
        let backups_dir = data_dir.join("backups");
        make_owner_only_dir(&backups_dir)
            .map_err(|e| worker_err(format!("Could not prepare backups dir: {e}")))?;
        let mut buf = [0u8; 4];
        rand::rngs::OsRng.fill_bytes(&mut buf);
        Ok(backups_dir.join(format!(
            "{prefix}-{}-{}.{ext}",
            Utc::now().format("%Y-%m-%d-%H%M%S"),
            hex::encode(buf)
        )))
    }

    /// Exports an encrypted `.cloakvault` backup (PBKDF2-HMAC-SHA512 600k + ChaCha20-Poly1305)
    /// into `<data_dir>/backups/` with owner-only `0600` permissions behind fresh OS presence.
    pub fn export_cloakvault_backup(
        &self,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultBackupResult, ServiceError> {
        Self::require_backup_passphrase(passphrase)?;
        self.authorize_recovery(presence, ".cloakvault backup export")?;
        let dest =
            Self::prepare_backup_dest(&self.data_dir(), "Regents-Cloak-Wallets", "cloakvault")?;
        let summary = self
            .open_verified_credential_store()?
            .export_cloakvault(passphrase, &dest)
            .map_err(|e| worker_err(e.to_string()))?;
        self.record_custody_success(
            "cloakvault_export",
            "Exported encrypted 0600 .cloakvault recovery backup.",
        );
        Ok(VaultBackupResult {
            path: summary.path,
            entry_count: summary.entry_count,
            sha256_prefix: summary.sha256_prefix,
            summary: summary.summary,
        })
    }

    /// Decrypts and restores non-conflicting wallets from a `.cloakvault` backup behind fresh presence.
    pub fn restore_cloakvault_backup(
        &self,
        source_path: &Path,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultRestoreResult, ServiceError> {
        if passphrase.trim().is_empty() {
            return Err(blocked(
                "Enter the backup passphrase to decrypt .cloakvault.",
            ));
        }
        reject_symlink_path(source_path)
            .map_err(|e| blocked(format!("Refused unsafe backup path: {e}")))?;
        self.authorize_recovery(presence, ".cloakvault backup restore")?;
        let bytes = EncryptedCredentialStore::read_cloakvault(source_path)
            .map_err(|e| worker_err(e.to_string()))?;
        let imported = self
            .open_verified_credential_store()?
            .import_cloakvault_bytes(&bytes, passphrase)
            .map_err(|e| worker_err(e.to_string()))?;
        self.record_custody_success(
            "cloakvault_restore",
            "Restored encrypted .cloakvault recovery backup into local credential store.",
        );
        Ok(VaultRestoreResult {
            imported_count: imported.imported_count,
            skipped_duplicates: imported.skipped_duplicates,
            total_wallets: imported.wallets.len(),
            addresses: imported.wallets.into_iter().map(|w| w.address).collect(),
        })
    }

    /// Exports an encrypted 0600 Zcash recovery envelope from `cloak-zcash-wallet`.
    pub fn export_zcash_recovery_backup(
        &self,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultBackupResult, ServiceError> {
        Self::require_backup_passphrase(passphrase)?;
        self.authorize_recovery(presence, "Zcash backup export")?;
        let val = self.zcash_rpc("ExportRecovery", json!({ "passphrase": passphrase }), false)?;
        let bytes = serde_json::to_vec_pretty(&val)
            .map_err(|e| worker_err(format!("Encode Zcash backup: {e}")))?;
        let dest =
            Self::prepare_backup_dest(&self.data_dir(), "Regents-Cloak-Zcash", "cloakzcash")?;
        write_owner_only_atomically(&dest, &bytes)
            .map_err(|e| worker_err(format!("Write Zcash backup: {e}")))?;
        self.record_custody_success(
            "zcash_backup_export",
            "Exported encrypted 0600 Zcash recovery backup.",
        );
        Ok(VaultBackupResult {
            path: dest.display().to_string(),
            entry_count: 1,
            sha256_prefix: hex::encode(&Sha256::digest(&bytes)[..8]),
            summary: format!("Saved encrypted 0600 Zcash backup to {}", dest.display()),
        })
    }

    /// Side-effect-free read of the durable `0600` STARFISH V2 journal, live share valuations,
    /// recovery advisory, and live `PolicyEpoch` (never creates directories or writes disk).
    pub fn tacit_journal_view(&self) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::build_journal_view(&self.data_dir(), Utc::now())
    }

    /// Explicit crash/posture reconciliation for interrupted or expired STARFISH operations.
    pub fn tacit_reconcile_journal(
        &self,
    ) -> Result<(StarfishJournalView, usize), StarfishJournalError> {
        starfish_journal::reconcile_interrupted_operations(&self.data_dir(), Utc::now())
    }

    /// Verifies a public STARFISH V2 archive offline and saves newly discovered bookmarks.
    pub fn tacit_ingest_archive(
        &self,
        raw_json: &str,
    ) -> Result<(StarfishArchiveReport, usize, StarfishJournalView), StarfishJournalError> {
        starfish_journal::ingest_verified_archive(&self.data_dir(), raw_json, Utc::now())
    }

    /// Removes a recovered STARFISH bookmark from the durable `0600` journal.
    pub fn tacit_remove_note(
        &self,
        bookmark: &str,
    ) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::remove_recovered_note(&self.data_dir(), bookmark, Utc::now())
    }

    /// Persists a Tor-verified live STARFISH V2 snapshot into the `0600` journal.
    pub fn tacit_record_live_snapshot(
        &self,
        snap: StarfishLiveSnapshot,
    ) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::record_live_snapshot(&self.data_dir(), snap, Utc::now())
    }

    /// Side-effect-free runtime status probe across all 11 Private Funds rails.
    /// Runs off the UI thread and strictly distinguishes live synced custody from unattached sidecars.
    pub fn probe_all_private_rails_status(&self) -> AllRailsRuntimeStatus {
        use PrivateFundsRailId as Rail;
        use RailConnectionState as Conn;
        let data_dir = self.data_dir();
        let slot = custody_slot_for_service(self);
        let posture = self.custody_posture();
        let wallet_st = self.custody_sidecar_status(CustodySidecarKind::CloakWallet);
        let zcash_st = self.custody_sidecar_status(CustodySidecarKind::CloakZcashWallet);
        let tor_ep = (!posture.locked && !posture.network_blocked())
            .then(|| {
                slot.cached_tor_endpoint
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .or_else(|| probe_private_funds_tor_socks(&data_dir))
            })
            .flatten();

        let wallet_opened =
            slot.opened_if_running(CustodySidecarKind::CloakWallet, &slot.wallet_opened, |o| {
                o.instance_id
            });
        let zcash_opened = slot.opened_if_running(
            CustodySidecarKind::CloakZcashWallet,
            &slot.zcash_opened,
            |o| o.instance_id,
        );

        let zama_journal = load_zama_journal_read_only(&data_dir).ok();
        let zama_valid = zama_journal.as_ref().is_some_and(|j| {
            j.verified_wrappers.iter().any(|w| {
                has_verified_valid_wrapper(
                    j,
                    cloak_core::zama::ZamaNetwork::Sepolia,
                    &w.wrapper_address,
                )
            })
        });
        let zama_interrupted = zama_journal.as_ref().map_or(0, |j| {
            j.operations
                .iter()
                .filter(|op| {
                    op.needs_reconcile_on_reopen
                        || matches!(
                            op.phase,
                            cloak_core::zama::ZamaOperationPhase::Submitted
                                | cloak_core::zama::ZamaOperationPhase::Confirming
                                | cloak_core::zama::ZamaOperationPhase::WaitingForFinalization
                        )
                })
                .count()
        });

        let exe = std::env::current_exe().ok();
        let manifest = locate_bundled_manifest(exe.as_deref());
        let ext = if cfg!(windows) { ".exe" } else { "" };
        let sidecar_ok = |env: &str, stem: &str, subs: &[&str]| {
            let name = format!("{stem}{ext}");
            is_pinned_sidecar_present(env, &[name.as_str()], subs, manifest.as_deref())
        };
        let gnosis_bins_ok = [
            ("CLOAK_GNOSIS_VPN_CTL_BIN", "gnosis_vpn-ctl"),
            ("CLOAK_GNOSIS_VPN_ROOT_BIN", "gnosis_vpn-root"),
            ("CLOAK_GNOSIS_VPN_WORKER_BIN", "gnosis_vpn-worker"),
        ]
        .iter()
        .all(|(env, stem)| sidecar_ok(env, stem, &["gnosis-vpn", "binaries", ""]));
        let gnosis_daemon_running = probe_gnosis_vpn_daemon_socket(&data_dir);
        let seal_bin_ok = sidecar_ok(
            "CLOAK_SEAL_BIN",
            "seal",
            &[
                "runtime-packs/anon_funds_seal",
                "packs/anon_funds_seal",
                "seal-sepolia",
                "seal-sepolia-dev",
                "seal",
                "binaries",
                "",
            ],
        );
        let seal_bkp_ok = has_verified_seal_backup(&data_dir);
        let tacit_ok = sidecar_ok(
            "CLOAK_TACIT_PROVER_BIN",
            "tacit-prover",
            &["tacit", "binaries", ""],
        );
        let tacit_view = starfish_journal::build_journal_view(&data_dir, Utc::now()).ok();
        let aztec_ok = sidecar_ok(
            "CLOAK_AZTEC_HELPER_BIN",
            "cloak-aztec-helper",
            &["packs/anon_funds_aztec", "binaries", ""],
        );

        let conn_of = |connected: bool, staged: bool| match (connected, staged) {
            (true, _) => Conn::ConnectedSynced,
            (false, true) => Conn::StagedDisconnected,
            (false, false) => Conn::NotConnected,
        };
        let evm_conn = match wallet_opened.as_ref().filter(|_| wallet_st.running) {
            Some(w) if w.synced_block > 0 => Conn::ConnectedSynced,
            Some(_) => Conn::ConnectedAwaitingSync,
            None => conn_of(false, wallet_st.staged),
        };
        let zcash_synced = zcash_opened
            .as_ref()
            .filter(|z| zcash_st.running && z.tip_height > 0 && z.synced_height == z.tip_height);
        let wallet_bal = wallet_opened
            .as_ref()
            .filter(|w| w.synced_block > 0)
            .map(|w| {
                let det = w
                    .balance_summary
                    .as_ref()
                    .or(w.public_address.as_ref())
                    .unwrap_or(&w.private_address);
                format!("Chain {} · Block {} · {det}", w.chain_id, w.synced_block)
            });
        let zcash_conn = if zcash_st.running && zcash_opened.is_some() && zcash_synced.is_none() {
            Conn::ConnectedAwaitingSync
        } else {
            conn_of(zcash_synced.is_some(), zcash_st.staged)
        };
        let zcash_bal = zcash_synced.map(|z| {
            format!(
                "{} zats · height {}/{}",
                z.spendable_zatoshis, z.synced_height, z.tip_height
            )
        });
        let aztec_live = self
            .aztec_runtime
            .lock()
            .ok()
            .map(|s| {
                (
                    s.is_running() && s.account_open,
                    s.is_running(),
                    s.balances.len(),
                    s.network.label(),
                )
            })
            .unwrap_or((false, false, 0, "Testnet Alpha"));
        let aztec_conn = if aztec_live.0 {
            Conn::ConnectedSynced
        } else if aztec_live.1 {
            Conn::ConnectedAwaitingSync
        } else {
            conn_of(false, aztec_ok)
        };
        let aztec_det = if aztec_live.0 {
            format!(
                "Aztec {} PXE active ({} shielded assets).",
                aztec_live.3, aztec_live.2
            )
        } else if aztec_live.1 {
            format!("Aztec {} helper running (wallet locked).", aztec_live.3)
        } else if aztec_ok {
            "cloak-aztec-helper staged on disk; unlock or create an Aztec account.".into()
        } else {
            "Install anon_funds_aztec runtime pack to unlock Aztec & zk.money.".into()
        };
        let zama_worker_staged = data_dir
            .join("packs/anon_funds_zama/worker/src/worker.mjs")
            .is_file()
            || std::env::var_os("CLOAK_ZAMA_WORKER_MJS").is_some();
        let zama_live = self
            .zama_runtime
            .lock()
            .ok()
            .is_some_and(|s| s.is_running());
        let zama_det = if zama_valid && zama_live {
            format!(
                "Verified Sepolia wrapper · worker active ({zama_interrupted} pending)."
            )
        } else if zama_valid {
            format!(
                "Verified Sepolia wrapper in local journal ({zama_interrupted} pending)."
            )
        } else if zama_worker_staged {
            "anon_funds_zama pack staged; verify Sepolia wrapper onchain.".into()
        } else {
            "Install anon_funds_zama runtime pack or verify Sepolia wrapper onchain.".into()
        };
        let gnosis_det = if gnosis_daemon_running {
            "gnosis_vpn-ctl daemon socket responsive."
        } else if gnosis_bins_ok {
            "gnosis_vpn binaries present; daemon offline."
        } else {
            "Sidecar / daemon not connected (gnosis_vpn binaries not staged)."
        };
        let mk = |rail, connection, detail: String, balance_summary| RailRuntimeStatus {
            rail,
            connection,
            detail,
            balance_summary,
        };
        let staged = |rail, ok: bool, yes: &str, no: &str| {
            mk(
                rail,
                conn_of(false, ok),
                if ok { yes } else { no }.into(),
                None,
            )
        };
        let tacit_base = if tacit_ok {
            "tacit-prover binary staged on disk"
        } else {
            "Sidecar / daemon not connected (tacit-prover not staged)"
        };
        let tacit_det = match tacit_view.as_ref().filter(|v| {
            !v.journal.notes.is_empty() || v.active_op_count > 0 || v.needs_reconcile_count > 0
        }) {
            Some(v) => format!(
                "{tacit_base} · Journal: {} bookmarks, {} active ops, {} to reconcile.",
                v.journal.notes.len(),
                v.active_op_count,
                v.needs_reconcile_count,
            ),
            None => format!("{tacit_base}."),
        };
        let rails = vec![
            mk(
                Rail::PrivacyPoolsV2,
                evm_conn,
                wallet_st.detail.clone(),
                None,
            ),
            mk(
                Rail::Railgun,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal.clone(),
            ),
            mk(Rail::Zcash, zcash_conn, zcash_st.detail.clone(), zcash_bal),
            mk(
                Rail::PqaiEthereum,
                conn_of(false, wallet_st.staged),
                "Offline hegota-devnet-0 structural policy ready (Mainnet locked off).".into(),
                None,
            ),
            mk(Rail::Tacit, conn_of(false, tacit_ok), tacit_det, None),
            staged(
                Rail::Seal,
                seal_bin_ok || seal_bkp_ok,
                if seal_bin_ok && seal_bkp_ok {
                    "Pinned seal worker and encrypted 0600 backup ready for confined Tor runs."
                } else if seal_bin_ok {
                    "Pinned seal worker staged on disk; export an encrypted 0600 backup after setup."
                } else {
                    "Encrypted 0600 SEAL backup present; install or verify pinned seal worker."
                },
                "SEAL worker not installed (install anon_funds_seal pack or verify a local seal binary).",
            ),
            mk(Rail::Aztec, aztec_conn, aztec_det, None),
            mk(
                Rail::Zama,
                conn_of(zama_valid && zama_live, zama_valid || zama_worker_staged),
                zama_det,
                None,
            ),
            self.probe_monerium_rail_status(tor_ep.as_deref()),
            mk(
                Rail::GnosisVpn,
                conn_of(gnosis_daemon_running, gnosis_bins_ok),
                gnosis_det.into(),
                None,
            ),
            mk(
                Rail::NativeSignerDefi,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal,
            ),
        ];
        let mut status = AllRailsRuntimeStatus {
            wallet_sidecar: Some(wallet_st),
            zcash_sidecar: Some(zcash_st),
            tor_endpoint: tor_ep,
            zama_wrapper_valid: zama_valid,
            zama_interrupted_count: zama_interrupted,
            gnosis_binaries_verified: gnosis_bins_ok,
            gnosis_daemon_running,
            rails,
            ..Default::default()
        };
        if let Some(w) = wallet_opened {
            status.wallet_session = Some(w.session);
            status.wallet_opened_address = w.public_address;
            status.wallet_private_address = Some(w.private_address);
            status.wallet_chain_id = Some(w.chain_id);
            status.wallet_synced_block = w.synced_block;
        }
        if let Some(z) = zcash_opened {
            status.zcash_unified_address = Some(z.unified_address);
            status.zcash_spendable_zatoshis = z.spendable_zatoshis;
            status.zcash_synced_height = z.synced_height;
            status.zcash_tip_height = z.tip_height;
            status.zcash_pending_txids = z.pending_txids;
        }
        status
    }

    pub fn list_clear_sign_outcomes(&self) -> Vec<ClearSignActivityRecord> {
        self.wallet_lock()
            .ledger
            .list_clear_sign_outcomes(64)
            .unwrap_or_default()
    }

    pub fn record_clear_sign_outcome(
        &self,
        rec: &ClearSignActivityRecord,
    ) -> Result<(), ServiceError> {
        self.wallet_lock().ledger.upsert_clear_sign_outcome(rec)?;
        Ok(())
    }

    fn persist_clear_sign_dispatch_outcome(
        &self,
        plan: &PrivateClearSignPlan,
        outcome: &LiveClearSignDispatchOutcome,
    ) -> Result<(), ServiceError> {
        let tx_tag = outcome
            .tx_hash
            .as_deref()
            .map(|h| {
                let n = h.chars().count();
                if n > 18 {
                    let head: String = h.chars().take(10).collect();
                    let tail: String = h.chars().skip(n - 6).collect();
                    format!("{head}…{tail}")
                } else {
                    h.to_owned()
                }
            })
            .unwrap_or_else(|| "pending-hash".into());
        let typed = outcome.activity_outcome();
        let label = match outcome.stage.as_str() {
            "asp_screening_pending" => "Deposit screening pending",
            "failed" => "Failed before broadcast",
            _ => typed.label(),
        };
        self.record_clear_sign_outcome(&ClearSignActivityRecord {
            attempt_id: outcome.attempt_id.clone(),
            proposal_id: outcome.proposal_id.clone(),
            rail_key: format!("{:?}", plan.rail),
            headline: plan.headline.clone(),
            detail: format!("{tx_tag} · Chain {} · {label}", plan.chain_id),
            amount_display: plan.amount_display.clone(),
            outcome: typed,
            tx_hash: outcome.tx_hash.clone(),
            updated_at: Utc::now().to_rfc3339(),
        })
    }

    /// Record the attempt before sending. Once sent, retain the wallet's outcome even if the dialog closed.
    fn broadcast_wallet_op_durable(
        &self,
        plan: &PrivateClearSignPlan,
        ids: (&str, &str),
        rpc_op: &str,
        mut request: Value,
        pool_sidecar: Option<&SupervisedSidecar>,
        hardware_packets_hex: Vec<String>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (proposal_id, attempt_id) = ids;
        request["attemptId"] = json!(attempt_id);
        let revoke = rpc_op == "allowanceRevokeBroadcast";
        let mut outcome = LiveClearSignDispatchOutcome {
            pool_readiness: None,
            proposal_id: proposal_id.to_owned(),
            attempt_id: attempt_id.to_owned(),
            stage: "submitted".into(),
            tx_hash: None,
            receipt_verified: false,
            routed_via_tor: false,
            hardware_packets_hex,
            summary: String::new(),
        };
        self.persist_clear_sign_dispatch_outcome(plan, &outcome)?;
        let rpc_timeout = if matches!(rpc_op, "privacyPoolsExecute" | "send") {
            PREWARM_RPC_TIMEOUT
        } else {
            BROADCAST_RPC_TIMEOUT
        };
        let result = if let Some(sidecar) = pool_sidecar {
            request["op"] = json!(rpc_op);
            sidecar
                .call_request(rpc_op, request, None, rpc_timeout)
                .map(|(reply, _)| reply)
        } else {
            self.call_wallet_json(rpc_op, request, true, rpc_timeout)
        }
        .and_then(|resp| Self::apply_broadcast_reply(&mut outcome, plan, &resp));
        if let Err(err) = result {
            if !revoke && pool_sidecar.is_none() {
                outcome.stage = "outcome_unknown".into();
                let _ = self.persist_clear_sign_dispatch_outcome(plan, &outcome);
                return Err(err.into());
            }
            let refused = err.is_pre_broadcast();
            outcome.stage = if refused { "failed" } else { "outcome_unknown" }.into();
            outcome.summary = match err {
                CustodyBridgeError::SidecarRejected { code, message } if code == "network" => {
                    outcome.tx_hash = extract_tx_hash_from_text(&message);
                    format!("{UNCERTAIN_DISPATCH_MESSAGE} {message}")
                }
                err if refused => err.to_string(),
                _ => UNCERTAIN_DISPATCH_MESSAGE.to_owned(),
            };
        }
        if let Err(err) = self.persist_clear_sign_dispatch_outcome(plan, &outcome) {
            if !revoke && pool_sidecar.is_none() {
                return Err(err);
            }
            outcome
                .summary
                .push_str(&format!(" Could not update Activity. {err}"));
        }
        Ok(outcome)
    }

    fn sign_and_broadcast_built_tx(
        &self,
        plan: &PrivateClearSignPlan,
        ids: (&str, &str),
        rpc_op: &str,
        sec_profile: String,
        hw: (Option<&LiveHardwareDevice>, Option<&str>),
        payload: (Value, Value),
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (tx_val, binding_val) = payload;
        let mut req = json!({
            "tx": tx_val,
            "binding": binding_val,
            "allowMainnet": plan.is_mainnet,
            "riskAcknowledged": true,
            "securityProfile": sec_profile,
        });
        let hw_packets = match self.maybe_sign_with_hardware(
            plan,
            ids,
            hw.0,
            hw.1,
            &req["binding"],
            (Some(&req["tx"]), None),
        )? {
            HardwareSignStep::ProceedSoftware => Vec::new(),
            HardwareSignStep::ProceedHardware {
                signature_hex,
                signer_address,
                packets_hex,
            } => {
                req["hardwareSignatureHex"] = json!(signature_hex);
                req["hardwareSignerAddress"] = json!(signer_address);
                packets_hex
            }
            HardwareSignStep::AwaitingSignature(outcome) => return Ok(outcome),
        };
        self.broadcast_wallet_op_durable(plan, ids, rpc_op, req, None, hw_packets)
    }

    /// Executes a staged `PrivateClearSignPlan` via the verified custody sidecar after fresh OS
    /// Owner Presence verification and `ApprovalBindingV3` revalidation (NEVER fabricates success!).
    /// For revokes, `Err` means nothing was sent. An uncertain broadcast returns `outcome_unknown`.
    pub fn dispatch_live_clear_sign_plan(
        &self,
        plan: &PrivateClearSignPlan,
        presence: &PresenceEvidence,
        acknowledgments: &BTreeSet<String>,
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        self.dispatch_live_clear_sign_plan_ext(
            plan,
            presence,
            acknowledgments,
            hardware_device,
            hardware_signature_hex,
            None,
        )
    }

    /// Extended live Clear-Sign dispatcher supporting optional native OS P-256 `SafeWebAuthnSigner`
    /// EIP-1271 contract signing for `safe.v141.execTransaction`.
    pub fn dispatch_live_clear_sign_plan_ext(
        &self,
        plan: &PrivateClearSignPlan,
        presence: &PresenceEvidence,
        acknowledgments: &BTreeSet<String>,
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
        safe_passkey_signer_addr: Option<&str>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (live_gen, live_epoch) = self.verify_and_consume_presence(
            presence,
            "clear_sign_live_dispatch",
            &format!(
                "Authorized Clear-Sign live custody dispatch for {} rev {}.",
                plan.operation_kind, plan.revision
            ),
        )?;
        if plan.service_generation != live_gen || plan.policy_epoch != live_epoch {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: plan.revision,
                got_rev: plan.revision,
                expected_gen: live_gen,
                got_gen: plan.service_generation,
            });
        }
        let op = plan.operation_kind.as_str();
        let pool = plan.prepared_pool.as_deref();
        let railgun = plan.prepared_railgun.as_deref();
        let stale = || blocked("Wallet or plan changed. Prepare a fresh review.");
        if op.starts_with("ppv2.")
            || pool.is_some()
            || plan.rail == PrivateFundsRailId::PrivacyPoolsV2
        {
            let pool = pool.ok_or_else(stale)?;
            let (_, digest) = pool.binding.as_ref().ok_or_else(stale)?;
            if pool.expires_at_unix <= Utc::now().timestamp() {
                return Err(blocked("Quote expired. Prepare a fresh review."));
            }
            let all_acks = plan
                .required_acks
                .iter()
                .all(|(id, _)| acknowledgments.contains(id));
            if &sha256_prefixed_jcs(&(plan, pool))? != digest
                || !all_acks
                || (pool.requires_ragequit_ack && !acknowledgments.contains("ragequit_public_exit"))
            {
                return Err(stale());
            }
        } else if op.starts_with("railgun.") || railgun.is_some() {
            let rg = railgun.ok_or_else(stale)?;
            let (_, digest) = rg.binding.as_ref().ok_or_else(stale)?;
            if rg.expires_at_unix <= Utc::now().timestamp() {
                return Err(blocked("RAILGUN quote expired. Prepare a fresh review."));
            }
            let all_acks = plan
                .required_acks
                .iter()
                .all(|(id, _)| acknowledgments.contains(id));
            if &sha256_prefixed_jcs(&(plan, rg))? != digest || !all_acks {
                return Err(stale());
            }
        }
        let (sec_profile, live_policy) = {
            let g = self.wallet_lock();
            (
                g.meta.security_profile.clone(),
                build_policy_snapshot(&g.meta)?,
            )
        };
        let proposal_id =
            crate::ledger::clear_sign_proposal_id(plan.revision, &plan.plan_jcs_sha256);
        let attempt_id = format!("att-pf-r{}-{}", plan.revision, Uuid::new_v4().simple());
        let expected_dest_prefix = format!("eip155:{}:", plan.chain_id);
        let bound_addr = plan
            .approval_binding
            .destination
            .strip_prefix(&expected_dest_prefix)
            .ok_or_else(|| {
                ServiceError::ApprovalRevalidation(
                    "Approval binding destination chain ID mismatches plan.".into(),
                )
            })?;
        let addr_matches = match (
            parse_eip55_or_hex_address(bound_addr),
            parse_eip55_or_hex_address(&plan.target_display),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => bound_addr.eq_ignore_ascii_case(&plan.target_display),
        };
        if !addr_matches {
            return Err(ServiceError::ApprovalRevalidation(
                "Approval binding destination address mismatches displayed target.".into(),
            ));
        }
        verify_approval_binding_for_execution(
            &plan.approval_binding,
            &ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: &plan.operation_kind,
                expected_stage: ApprovalStage::from_op_id(&plan.operation_kind),
                expected_destination: &plan.approval_binding.destination,
                live_artifact_or_args_sha256: &plan.plan_jcs_sha256,
                actual_cost_micro_usd: plan.requested_micro_usd.unwrap_or(0),
                expected_currency: if plan.requested_micro_usd.is_some() {
                    "USD"
                } else {
                    "UNVALUED"
                },
                now: Utc::now(),
            },
        )
        .map_err(|e| ServiceError::ApprovalRevalidation(e.to_string()))?;

        let ids = (proposal_id.as_str(), attempt_id.as_str());
        if op == "evm.allowance.revoke" {
            let spender = plan
                .decoded_call
                .as_ref()
                .ok_or_else(|| blocked("Missing decoded ERC-20 revoke intent."))?
                .counterparty
                .as_deref()
                .ok_or_else(|| blocked("Missing spender address for allowance revoke."))?;
            let payload = self.build_allowance_revoke(
                plan.chain_id,
                &plan.target_display,
                spender,
                &sec_profile,
            )?;
            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "allowanceRevokeBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                payload,
            )
        } else if op == "safe.v141.execTransaction" {
            let safe_tx = plan.safe_tx.as_ref().ok_or_else(|| {
                blocked("Missing Safe v1.4.1 transaction payload for live execution.")
            })?;
            if safe_tx.chain_id != plan.chain_id {
                return Err(blocked("Safe transaction chain ID mismatches plan."));
            }
            let safe_tx_val = serde_json::to_value(safe_tx)
                .map_err(|e| blocked(format!("Encode Safe tx: {e}")))?;
            let binding_val = self
                .preview_safe_tx(
                    &safe_tx_val,
                    plan.safe_hashes
                        .as_ref()
                        .map(|h| h.safe_tx_hash_hex.as_str()),
                    "Sidecar Safe EIP-712 hash mismatched locally verified clear-sign hash.",
                )
                .map_err(|err| match err {
                    CustodyBridgeError::SidecarRejected { message, .. } => blocked(message),
                    other => other.into(),
                })?;
            let mut hw_packets = Vec::new();
            let signatures = if hardware_device.is_none()
                && let Some(signer_contract) = safe_passkey_signer_addr
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let checked_signer = parse_eip55_or_hex_address(signer_contract)
                    .map_err(|e| ServiceError::ExecutionBlocked(format!("Passkey signer: {e}")))?;
                if checked_signer == [0u8; 20] {
                    return Err(ServiceError::ExecutionBlocked(
                        "SafeWebAuthnSigner contract address must be non-zero.".into(),
                    ));
                }
                let hash_hex = binding_val
                    .get("safeTxHashHex")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ServiceError::Worker("Sidecar safeTxPreview missing safeTxHashHex.".into())
                    })?;
                let hash_bytes = hex::decode(hash_hex.trim_start_matches("0x"))
                    .ok()
                    .and_then(|b| <[u8; 32]>::try_from(b).ok())
                    .ok_or_else(|| {
                        ServiceError::Worker("Invalid 32-byte safeTxHashHex from sidecar.".into())
                    })?;
                let assertion = cloak_platform::passkey::sign_safe_tx_hash_with_passkey(
                    cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
                    hash_bytes,
                    &format!("Sign Gnosis Safe transaction for {}", plan.headline),
                )
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
                json!([{
                    "kind": "contract_eip1271",
                    "signer": eip55_checksum(&checked_signer),
                    "signatureDataHex": assertion.signature_data_hex,
                }])
            } else {
                match self.maybe_sign_with_hardware(
                    plan,
                    ids,
                    hardware_device,
                    hardware_signature_hex,
                    &binding_val,
                    (None, Some(&safe_tx_val)),
                )? {
                    HardwareSignStep::ProceedSoftware => json!([{ "kind": "local_wallet" }]),
                    HardwareSignStep::ProceedHardware {
                        signature_hex,
                        signer_address,
                        packets_hex,
                    } => {
                        hw_packets = packets_hex;
                        json!([{
                            "kind": "eoa",
                            "signer": signer_address,
                            "signatureHex": signature_hex,
                        }])
                    }
                    HardwareSignStep::AwaitingSignature(outcome) => return Ok(outcome),
                }
            };
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "safeTxExecute",
                json!({
                    "safeTx": safe_tx_val,
                    "binding": binding_val,
                    "signatures": signatures,
                    "allowMainnet": plan.is_mainnet,
                    "riskAcknowledged": true,
                    "securityProfile": sec_profile,
                }),
                None,
                hw_packets,
            )
        } else if let Some(pool) = pool {
            let sidecar = self
                .acquire_sidecar(CustodySidecarKind::CloakWallet, true)
                .map_err(|_| stale())?;
            let slot = custody_slot_for_service(self);
            let (wallet, _) = pool.binding.as_ref().ok_or_else(stale)?;
            if !sidecar.is_running()
                || sidecar.instance_id != wallet.instance_id
                || slot.wallet_opened.lock().expect("wallet session").as_ref() != Some(wallet)
            {
                return Err(stale());
            }
            let mut req = json!({
                "opId": pool.op_id,
                "planSha256": pool.plan_sha256,
                "ownerAuthenticated": true,
            });
            if pool.kind == "ragequit_public_exit" && pool.requires_ragequit_ack {
                req["explicitRagequitAck"] = json!(true);
            }
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "privacyPoolsExecute",
                req,
                Some(&sidecar),
                Vec::new(),
            )
        } else if plan.rail == PrivateFundsRailId::Seal || op.starts_with("seal.") {
            Err(blocked(
                "SEAL operations run only through the confined SEAL worker, never as raw EVM transactions.",
            ))
        } else if let Some(rg) = railgun {
            let sidecar = self
                .acquire_sidecar(CustodySidecarKind::CloakWallet, true)
                .map_err(|_| stale())?;
            let slot = custody_slot_for_service(self);
            let (wallet, _) = rg.binding.as_ref().ok_or_else(stale)?;
            if !sidecar.is_running()
                || sidecar.instance_id != wallet.instance_id
                || slot.wallet_opened.lock().expect("wallet session").as_ref() != Some(wallet)
            {
                return Err(stale());
            }
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "send",
                json!({ "quote": rg.quote_json }),
                Some(&sidecar),
                Vec::new(),
            )
        } else {
            let target_bytes = parse_eip55_or_hex_address(&plan.target_display)
                .map_err(|e| blocked(e.to_string()))?;
            if target_bytes == [0u8; 20] {
                return Err(blocked("Zero target EVM address is blocked."));
            }
            let value_wei = Some(plan.value_wei_dec.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("0");
            let data_hex = Some(plan.calldata_hex.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("0x");
            let payload = self.preview_eip1559_tx(
                plan.chain_id,
                &eip55_checksum(&target_bytes),
                value_wei,
                data_hex,
                self.opened_wallet_address().as_deref(),
                &sec_profile,
            )?;
            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "eip1559SignAndBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                payload,
            )
        }
    }

    fn apply_broadcast_reply(
        outcome: &mut LiveClearSignDispatchOutcome,
        plan: &PrivateClearSignPlan,
        resp: &Value,
    ) -> Result<(), CustodyBridgeError> {
        if plan.prepared_railgun.is_some() {
            let first_tx = resp
                .get("transactions")
                .and_then(Value::as_array)
                .and_then(|arr| arr.iter().filter_map(Value::as_str).find(|s| !s.is_empty()))
                .map(str::to_owned);
            outcome.tx_hash = first_tx;
            outcome.routed_via_tor = true;
            if outcome.tx_hash.is_some() && resp.get("snapshot").is_some() {
                outcome.stage = "confirmed".to_owned();
                outcome.receipt_verified = true;
                outcome.summary = "RAILGUN transaction confirmed over isolated Tor.".to_owned();
            } else {
                outcome.stage = "outcome_unknown".to_owned();
                outcome.receipt_verified = false;
                outcome.summary = UNCERTAIN_DISPATCH_MESSAGE.to_owned();
            }
            return Ok(());
        }
        let raw_status = j_str(resp, "status")
            .unwrap_or_default()
            .to_ascii_lowercase();
        outcome.tx_hash = j_nonempty(resp, "txHash").map(str::to_owned);
        outcome.routed_via_tor = if plan.operation_kind.starts_with("ppv2.") {
            let isolated = resp
                .get("state")
                .and_then(|s| j_bool(s, "perTxTorIsolated"));
            let explicit = j_bool(resp, "routedViaTor");
            if isolated == Some(false) || explicit == Some(false) {
                return Err(proto_err(
                    "Refused Privacy Pools response reporting non-Tor routing.",
                ));
            }
            isolated.or(explicit).unwrap_or(false)
        } else if plan.chain_id != 31_337 {
            if j_bool(resp, "routedViaTor") != Some(true) {
                return Err(proto_err(
                    "Refused custody broadcast response missing verified Tor routing confirmation.",
                ));
            }
            true
        } else {
            j_bool(resp, "routedViaTor").unwrap_or(false)
        };
        let stage = match sidecar_stage(&raw_status) {
            "confirmed" if outcome.tx_hash.is_some() => "confirmed",
            s @ ("asp_screening_pending" | "submitted" | "reverted_with_fees" | "expired") => s,
            "failed" | "rejected" => "failed",
            _ => "outcome_unknown",
        };
        outcome.stage = stage.to_owned();
        if plan.prepared_pool.is_some() {
            let mut ready = PrivacyPoolsReadiness::from_state(&resp["state"], plan.chain_id)
                .map_err(|e| proto_err(e.to_string()))?;
            if matches!(stage, "submitted" | "outcome_unknown")
                && let Some(id) = j_nonempty(resp, "opId")
                && !ready.in_flight_op_ids.iter().any(|k| k == id)
            {
                ready.in_flight_op_ids.push(id.to_owned());
            }
            outcome.pool_readiness = Some(Box::new(ready));
        }
        outcome.receipt_verified = stage == "confirmed";
        outcome.summary = match stage {
            "asp_screening_pending" => "Wait for screening before spending this deposit.",
            "outcome_unknown" => UNCERTAIN_DISPATCH_MESSAGE,
            "failed" => "The wallet rejected the transaction.",
            _ => j_str(resp, "actionSummary").unwrap_or_else(|| outcome.activity_outcome().label()),
        }
        .to_owned();
        Ok(())
    }

    fn maybe_sign_with_hardware(
        &self,
        plan: &PrivateClearSignPlan,
        dispatch_ids: (&str, &str),
        hardware_device: Option<&LiveHardwareDevice>,
        hardware_signature_hex: Option<&str>,
        binding_val: &Value,
        payloads: (Option<&Value>, Option<&Value>),
    ) -> Result<HardwareSignStep, ServiceError> {
        let Some(hw) = hardware_device else {
            return Ok(HardwareSignStep::ProceedSoftware);
        };
        if !hw.version_allowed {
            return Err(blocked(format!(
                "Blocked hardware signer {} {} cannot be used.",
                hw.vendor, hw.model
            )));
        }
        let device_addr = payloads
            .0
            .and_then(|tv| j_nonempty(tv, "from"))
            .filter(|s| is_valid_evm_address(s))
            .map(str::to_owned)
            .or_else(|| self.opened_wallet_address())
            .ok_or_else(|| {
                blocked("Open or bind a hardware signer account address before USB Clear-Sign.")
            })?;
        let mut sig = hardware_signature_hex
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut req = json!({
            "deviceId": hw.device_id,
            "vendor": hw.vendor,
            "model": hw.model,
            "transport": hw.transport,
            "firmwareVersion": hw.firmware_version,
            "appVersion": hw.app_version,
            "accountIndex": 0,
            "deviceAddress": device_addr,
            "binding": binding_val,
            "executeOverUsb": sig.is_none(),
        });
        if let Some(tv) = payloads.0 {
            req["tx"] = tv.clone();
        }
        if let Some(stv) = payloads.1 {
            req["safeTx"] = stv.clone();
        }
        if let Some(ref s) = sig {
            req["signatureHex"] = json!(s);
        }
        let resp = self.call_wallet_json("hardwareSignTx", req, false, BROADCAST_RPC_TIMEOUT)?;
        let packets_hex = j_str_vec(&resp, "hidPacketsHex");
        sig = sig.or_else(|| {
            j_nonempty(&resp, "signatureHex")
                .or_else(|| j_nonempty(&resp, "verifiedSignatureHex"))
                .map(str::to_owned)
        });
        if let Some(signature_hex) = sig {
            Ok(HardwareSignStep::ProceedHardware {
                signature_hex,
                signer_address: device_addr,
                packets_hex,
            })
        } else {
            let outcome = LiveClearSignDispatchOutcome {
                pool_readiness: None,
                proposal_id: dispatch_ids.0.to_owned(),
                attempt_id: dispatch_ids.1.to_owned(),
                stage: "awaiting_hardware_signature".into(),
                tx_hash: None,
                receipt_verified: false,
                routed_via_tor: true,
                hardware_packets_hex: packets_hex,
                summary: format!(
                    "Prepared USB HID Clear-Sign packets for {} {}; confirm signature on hardware device before broadcast.",
                    hw.vendor, hw.model
                ),
            };
            self.persist_clear_sign_dispatch_outcome(plan, &outcome)?;
            Ok(HardwareSignStep::AwaitingSignature(outcome))
        }
    }

    /// Dispatches a Lock #2 authorized durable `AttemptRecord` to the verified attached custody
    /// sidecar in non-fixture production mode (NEVER holds `self.inner.lock()` across I/O!).
    pub(crate) fn dispatch_attempt_to_live_custody(
        &self,
        attempt: &AttemptRecord,
        rec: &ProposalRecord,
    ) -> LiveAttemptDispatchResult {
        let plan = &rec.plan;
        let rpc_res = if is_zcash_plan(plan) {
            self.call_zcash_op(
                "Broadcast",
                json!({
                    "attemptId": attempt.attempt_id,
                    "proposalId": plan.proposal_id,
                    "operationKind": plan.operation_kind,
                    "caip2": plan.chain_context.caip2,
                    "transactionIds": attempt.expected_tx_refs,
                }),
                true,
                BROADCAST_RPC_TIMEOUT,
            )
            .map_err(DispatchRpcError::Uncertain)
        } else {
            self.dispatch_wallet_attempt(attempt, rec)
        };
        match rpc_res {
            Ok(val) => interpret_live_dispatch_reply(attempt, plan, &val),
            Err(DispatchRpcError::PreBroadcast(CustodyBridgeError::TorRequired(msg)))
            | Err(DispatchRpcError::Uncertain(CustodyBridgeError::TorRequired(msg))) => {
                LiveAttemptDispatchResult::TorUnavailable(msg)
            }
            Err(DispatchRpcError::PreBroadcast(err)) => {
                LiveAttemptDispatchResult::FailedPreBroadcast(err.to_string())
            }
            Err(DispatchRpcError::Uncertain(err)) if err.is_pre_broadcast() => {
                let detail = match err {
                    CustodyBridgeError::NotStaged { detail, .. }
                    | CustodyBridgeError::IntegrityFailed(detail)
                    | CustodyBridgeError::PostureBlocked(detail) => detail,
                    CustodyBridgeError::SidecarRejected { code, message } => {
                        format!("{code}: {message}")
                    }
                    other => other.to_string(),
                };
                LiveAttemptDispatchResult::FailedPreBroadcast(detail)
            }
            Err(DispatchRpcError::Uncertain(CustodyBridgeError::SidecarRejected {
                code,
                message,
            })) => LiveAttemptDispatchResult::OutcomeUnknown(format!(
                "{UNCERTAIN_DISPATCH_MESSAGE} ({code}: {message})"
            )),
            Err(DispatchRpcError::Uncertain(_)) => {
                LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned())
            }
        }
    }

    fn dispatch_wallet_attempt(
        &self,
        attempt: &AttemptRecord,
        rec: &ProposalRecord,
    ) -> Result<Value, DispatchRpcError> {
        let plan = &rec.plan;
        let sec_profile = self.custody_posture().profile_wire;
        let opened_from = self.opened_wallet_address();
        let pre = DispatchRpcError::PreBroadcast;
        if matches!(plan.semantics, ReviewSemantics::PrivateMultiTx { .. }) {
            return Err(pre(proto_err(
                "A wallet-prepared plan or quote is required for private sends.",
            )));
        }
        let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
        let set_tx = |f: &mut Map<String, Value>, (tx, binding): (Value, Value)| {
            f.insert("tx".into(), tx);
            f.insert("binding".into(), binding);
        };
        let preview_eip1559 = |f: &mut Map<String, Value>,
                               to: &str,
                               val_wei: &str,
                               data: &str,
                               from: Option<&str>|
         -> Result<&'static str, DispatchRpcError> {
            let pair = self
                .preview_eip1559_tx(chain_id, to, val_wei, data, from, &sec_profile)
                .map_err(pre)?;
            set_tx(f, pair);
            Ok("eip1559SignAndBroadcast")
        };
        let mut fields = Map::from_iter([
            ("attemptId".into(), json!(attempt.attempt_id)),
            ("proposalId".into(), json!(rec.proposal_id)),
            ("planDigestSha256".into(), json!(rec.plan_digest)),
            ("operationKind".into(), json!(plan.operation_kind)),
            ("caip2".into(), json!(plan.chain_context.caip2)),
            (
                "allowMainnet".into(),
                json!(!plan.chain_context.network_class.is_test_environment()),
            ),
            ("riskAcknowledged".into(), json!(true)),
            ("securityProfile".into(), json!(sec_profile)),
        ]);
        if let Some(ref binding_json) = rec.decision_binding_json {
            fields.insert("approvalBindingJson".into(), json!(binding_json));
        }

        let op_name = match &plan.semantics {
            ReviewSemantics::EvmAllowanceChange {
                token_contract,
                spender_address,
                requested_allowance,
                ..
            } if requested_allowance.atomic_decimal.trim() == "0" => {
                let pair = self
                    .build_allowance_revoke(chain_id, token_contract, spender_address, &sec_profile)
                    .map_err(pre)?;
                set_tx(&mut fields, pair);
                fields.insert("token".into(), json!(token_contract));
                fields.insert("spender".into(), json!(spender_address));
                "allowanceRevokeBroadcast"
            }
            ReviewSemantics::EvmAllowanceChange {
                token_contract,
                spender_address,
                requested_allowance,
                ..
            } => {
                let data = encode_erc20_addr_uint(
                    "095ea7b3",
                    spender_address,
                    &requested_allowance.atomic_decimal,
                )
                .map_err(pre)?;
                preview_eip1559(
                    &mut fields,
                    token_contract,
                    "0",
                    &data,
                    opened_from.as_deref(),
                )?
            }
            ReviewSemantics::SafeBatchV141(safe) => {
                if safe.outer_operation == 1 && !safe.pinned_multisend_call_only {
                    return Err(pre(rej_err(
                        "rejected",
                        "Blocked Safe DELEGATECALL without pinned MultiSendCallOnly.",
                    )));
                }
                if safe.outer_operation != 0 {
                    return Err(pre(rej_err(
                        "invalid-request",
                        "Cannot dispatch Safe multi-send batch without raw calldata.",
                    )));
                }
                let safe_tx = json!({
                    "chainId": chain_id,
                    "safeAddress": safe.safe_address,
                    "to": safe.outer_target,
                    "valueWei": "0",
                    "dataHex": "0x",
                    "operation": safe.outer_operation,
                    "safeTxGas": "0",
                    "baseGas": "0",
                    "gasPrice": "0",
                    "gasToken": "0x0000000000000000000000000000000000000000",
                    "refundReceiver": "0x0000000000000000000000000000000000000000",
                    "nonce": safe.nonce,
                });
                let binding = self
                    .preview_safe_tx(
                        &safe_tx,
                        Some(&safe.safe_tx_hash_hex),
                        "Safe batch calldata/value is missing or hash mismatched.",
                    )
                    .map_err(pre)?;
                fields.insert("safeTx".into(), safe_tx);
                fields.insert("binding".into(), binding);
                fields.insert("signatures".into(), json!([{ "kind": "local_wallet" }]));
                fields.insert("safeAddress".into(), json!(safe.safe_address));
                fields.insert("safeTxHashHex".into(), json!(safe.safe_tx_hash_hex));
                fields.insert("nonce".into(), json!(safe.nonce));
                "safeTxExecute"
            }
            ReviewSemantics::PrivateMultiTx { .. } => unreachable!(),
            ReviewSemantics::EvmTransfer {
                from_address,
                to_address,
                token_contract,
                amount,
                ..
            } => {
                let from_ref = (!from_address.trim().is_empty())
                    .then_some(from_address.as_str())
                    .or(opened_from.as_deref());
                let (to_target, val_wei, data) = match token_contract.as_deref() {
                    Some(tok) if !tok.trim().is_empty() => (
                        tok.to_owned(),
                        "0".to_owned(),
                        encode_erc20_addr_uint("a9059cbb", to_address, &amount.atomic_decimal)
                            .map_err(pre)?,
                    ),
                    _ => (
                        to_address.clone(),
                        amount.atomic_decimal.clone(),
                        "0x".into(),
                    ),
                };
                fields.insert("to".into(), json!(to_address));
                fields.insert("token".into(), json!(token_contract));
                fields.insert("amountAtomic".into(), json!(amount.atomic_decimal));
                preview_eip1559(&mut fields, &to_target, &val_wei, &data, from_ref)?
            }
            ReviewSemantics::EvmUnknownCall {
                target_address,
                calldata_byte_len,
                value_amount,
                ..
            } => {
                if *calldata_byte_len > 0 {
                    return Err(pre(rej_err(
                        "invalid-request",
                        "Cannot dispatch EvmUnknownCall without full calldata bytes.",
                    )));
                }
                preview_eip1559(
                    &mut fields,
                    target_address,
                    &value_amount.atomic_decimal,
                    "0x",
                    opened_from.as_deref(),
                )?
            }
        };

        self.call_wallet_json(op_name, Value::Object(fields), true, BROADCAST_RPC_TIMEOUT)
            .map_err(DispatchRpcError::Uncertain)
    }

    pub fn reconcile_zcash_pending(
        &self,
        address: &str,
        ids: &[String],
    ) -> Result<Vec<String>, ServiceError> {
        let (reply, receipts, pending) = self.poll_zcash(Some(address), ids)?;
        let attempts = self.wallet_lock().ledger.list_attempts()?;
        for att in attempts
            .into_iter()
            .filter(|a| a.expected_tx_refs.iter().any(|id| ids.contains(id)))
        {
            let plan = self.wallet_lock().wallet_proposal(&att.proposal_id)?.plan;
            if is_zcash_plan(&plan)
                && let Some(poll) = zcash_attempt_status(&att, &plan, &reply, &receipts)
            {
                self.apply_observations_and_reconcile(
                    &att.attempt_id,
                    poll.observations,
                    poll.chain_instance,
                )?;
            }
        }
        Ok(pending)
    }

    fn poll_zcash(
        &self,
        address: Option<&str>,
        ids: &[String],
    ) -> Result<(Value, Vec<TxObservation>, Vec<String>), ServiceError> {
        let slot = custody_slot_for_service(self);
        let changed = || blocked("Refresh the open Zcash wallet.");
        let wallet = slot
            .zcash_opened
            .lock()
            .expect("Zcash session")
            .clone()
            .ok_or_else(changed)?;
        if ids.is_empty()
            || address.is_some_and(|a| {
                a != wallet.unified_address
                    || ids
                        .iter()
                        .any(|id| id.is_empty() || !wallet.pending_txids.contains(id))
            })
        {
            return Err(changed());
        }
        let (reply, instance) = self.call_zcash_op_with_id(
            "Reconcile",
            json!({ "transactionIds": ids }),
            true,
            DEFAULT_RPC_TIMEOUT,
        )?;
        if instance != wallet.instance_id || reply["routedViaTor"] == false {
            return Err(changed());
        }
        let mut receipts = zcash_observations(&reply);
        for row in reply["entries"].as_array().into_iter().flatten() {
            if let (Some(id), Some(status)) = (row["txHash"].as_str(), row["status"].as_str())
                && row["receiptVerified"] != false
                && status != "failed"
                && !receipts.iter().any(|tx| tx.tx_ref == id)
            {
                receipts.push(observed_tx(id, status, true));
            }
        }
        receipts.retain(|tx| ids.contains(&tx.tx_ref));
        let mut opened = slot.zcash_opened.lock().expect("Zcash session");
        let current = opened
            .as_mut()
            .filter(|w| {
                w.instance_id == instance
                    && w.wallet_id == wallet.wallet_id
                    && w.unified_address == wallet.unified_address
            })
            .ok_or_else(changed)?;
        current.pending_txids.retain(|id| {
            !receipts.iter().any(|tx| {
                tx.tx_ref == *id
                    && tx.receipt_verified
                    && matches!(
                        tx.status,
                        TxStatus::Confirmed | TxStatus::RevertedWithFees | TxStatus::Expired
                    )
            })
        });
        Ok((reply, receipts, current.pending_txids.clone()))
    }

    /// Queries the live custody sidecar for updated status on a previously dispatched attempt.
    pub(crate) fn query_live_attempt_status(
        &self,
        attempt: &AttemptRecord,
        plan: &ReviewPlanV1,
    ) -> Result<Option<LiveStatusPoll>, ServiceError> {
        if is_zcash_plan(plan) {
            let (reply, receipts, _) = self.poll_zcash(None, &attempt.expected_tx_refs)?;
            return Ok(zcash_attempt_status(attempt, plan, &reply, &receipts));
        }
        let pools = is_pool_plan(plan);
        let reply = if pools {
            let chain = parse_eip155_chain_id(&plan.chain_context.caip2)
                .ok_or_else(|| blocked("Missing Privacy Pools network."))?;
            let (state, wallet) =
                self.wallet_preview_op("privacyPoolsState", Some(chain), None, json!({}))?;
            let known = known_tx_refs(attempt);
            let Some(id) = state["inFlightOps"].as_array().and_then(|rows| {
                rows.iter().find_map(|row| {
                    let id = j_nonempty(row, "opId")?;
                    let hash = j_str(row, "txHash").unwrap_or_default();
                    (known.contains(&id.to_ascii_lowercase())
                        || known.contains(&hash.to_ascii_lowercase()))
                    .then_some(id)
                })
            }) else {
                return Ok(None);
            };
            let (state, _) = self.wallet_preview_op(
                "privacyPoolsReconcile",
                Some(chain),
                Some(wallet.session),
                json!({ "opId": id }),
            )?;
            if state["chainId"] != chain || state["perTxTorIsolated"] != true {
                return Ok(None);
            }
            state
        } else {
            self.wallet_rpc("activityHistory", json!({}), true)?
        };
        if let Some(observations) = extract_reconcile_observations(attempt, plan, &reply) {
            return Ok(Some(LiveStatusPoll {
                observations,
                chain_instance: j_str(&reply, "chainInstanceGen").map(str::to_owned),
            }));
        }
        if pools {
            return Ok(None);
        }
        match interpret_live_dispatch_reply(attempt, plan, &reply) {
            LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance,
            } => Ok(Some(LiveStatusPoll {
                observations,
                chain_instance,
            })),
            _ => Ok(None),
        }
    }
}

enum HardwareSignStep {
    ProceedSoftware,
    ProceedHardware {
        signature_hex: String,
        signer_address: String,
        packets_hex: Vec<String>,
    },
    AwaitingSignature(LiveClearSignDispatchOutcome),
}

enum DispatchRpcError {
    PreBroadcast(CustodyBridgeError),
    Uncertain(CustodyBridgeError),
}

fn require_eip155_chain_id(caip2: &str) -> Result<u64, DispatchRpcError> {
    parse_eip155_chain_id(caip2).ok_or_else(|| {
        DispatchRpcError::PreBroadcast(rej_err(
            "invalid-request",
            format!("Invalid CAIP-2 EVM chain ID '{caip2}'."),
        ))
    })
}

fn build_unsigned_eip1559_json(
    chain_id: u64,
    to: &str,
    value_wei: &str,
    data_hex: &str,
    from: Option<&str>,
) -> Value {
    let mut tx = json!({
        "chainId": chain_id,
        "nonce": 0u64,
        "maxPriorityFeePerGasWei": "0",
        "maxFeePerGasWei": "0",
        "gasLimit": if data_hex == "0x" { 21_000u64 } else { 250_000u64 },
        "to": to,
        "valueWei": value_wei,
        "dataHex": data_hex,
    });
    if let Some(addr) = from.filter(|s| is_valid_evm_address(s)) {
        tx["from"] = json!(addr);
    }
    tx
}

fn is_definitive_pre_broadcast_code(code: &str, message: &str) -> bool {
    let low_msg = message.to_ascii_lowercase();
    if low_msg.contains("outcome is unknown") || low_msg.contains("uncertain") {
        return false;
    }
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "invalid-request"
            | "invalid_request"
            | "invalid-secret"
            | "invalid-address"
            | "invalid-amount"
            | "view-only"
            | "insufficient-funds"
            | "wrong-chain"
            | "not-test-chain"
            | "rejected"
            | "spec-mismatch"
            | "non-zk-prototype-guard"
            | "incomplete-recovery"
            | "state-unreadable"
    )
}

fn summarize_wallet_snapshot(snapshot: &Value) -> Option<String> {
    let mut parts = Vec::new();
    for (bucket, label) in [("private", "shielded"), ("public", "public")] {
        for item in snapshot
            .get(bucket)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(sym) = j_nonempty(item, "symbol").or_else(|| j_nonempty(item, "tokenSymbol"))
            else {
                continue;
            };
            let decimals = item
                .get("decimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let raw = j_nonempty(item, "available")
                .or_else(|| j_nonempty(item, "amount"))
                .or_else(|| j_nonempty(item, "balance"));
            let formatted = if let Some(r) = raw
                && let Ok(units) = U256::from_ascii_digits(r)
            {
                if units == U256::ZERO {
                    continue;
                }
                format_exact_decimal(units, decimals, true)
            } else if let Some(f) =
                j_nonempty(item, "formatted").filter(|s| !matches!(*s, "0" | "0.0"))
            {
                f.to_owned()
            } else {
                continue;
            };
            parts.push(format!("{formatted} {sym} ({label})"));
            if parts.len() >= 3 {
                return Some(parts.join(", "));
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn railgun_token_meta(chain_id: u64, symbol: &str) -> Option<(&'static str, u8)> {
    match (chain_id, symbol.to_ascii_uppercase().as_str()) {
        (1, "USDC") => Some(("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", 6)),
        (1, "ETH" | "WETH") => Some(("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", 18)),
        (42_161, "USDC") => Some(("0xaf88d065e77c8cC2239327C5EDb3A432268e5831", 6)),
        (42_161, "ETH" | "WETH") => Some(("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1", 18)),
        (137, "USDC") => Some(("0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359", 6)),
        (137, "POL" | "WPOL" | "ETH") => {
            Some(("0x0d500B1d8E8eF31E21C99d1Db9A6444d3ADf1270", 18))
        }
        (11_155_111, "USDC") => Some(("0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", 6)),
        (11_155_111, "ETH" | "WETH") => Some(("0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14", 18)),
        _ => None,
    }
}

fn decode_railgun_balances(arr: Option<&Vec<Value>>, is_private: bool) -> Vec<RailgunTokenBalance> {
    let Some(items) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let symbol = j_nonempty(item, "symbol")?.to_owned();
            let decimals = item
                .get("decimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let fmt_raw = |key: &str| -> String {
                j_nonempty(item, key)
                    .and_then(|r| U256::from_ascii_digits(r).ok())
                    .map(|u| format_exact_decimal(u, decimals, true))
                    .unwrap_or_else(|| "0".into())
            };
            let available_decimal = if is_private {
                fmt_raw("available")
            } else {
                fmt_raw("amount")
            };
            let pending_decimal = if is_private {
                fmt_raw("pending")
            } else {
                "0".into()
            };
            Some(RailgunTokenBalance {
                symbol,
                decimals,
                available_decimal,
                pending_decimal,
            })
        })
        .collect()
}

fn decode_railgun_snapshot(
    chain_id: u64,
    snap_val: &Value,
    notes_val: &Value,
) -> RailgunWalletSnapshot {
    let synced_block = snap_val
        .get("block")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let private_balances =
        decode_railgun_balances(snap_val.get("private").and_then(Value::as_array), true);
    let public_balances =
        decode_railgun_balances(snap_val.get("public").and_then(Value::as_array), false);
    let mut notes_total = 0usize;
    let mut notes_spendable = 0usize;
    let mut notes_poi_standby = 0usize;
    let mut notes_in_flight = 0usize;
    if let Some(notes) = notes_val.get("notes").and_then(Value::as_array) {
        for note in notes {
            let kind = note
                .pointer("/lockReason/kind")
                .and_then(Value::as_str)
                .unwrap_or("");
            if kind == "spent" {
                continue;
            }
            notes_total += 1;
            match kind {
                "spendable" => notes_spendable += 1,
                "poiStandby" => notes_poi_standby += 1,
                "inFlightBroadcast" => notes_in_flight += 1,
                _ => {}
            }
        }
    }
    RailgunWalletSnapshot {
        chain_id,
        synced_block,
        private_balances,
        public_balances,
        notes_total,
        notes_spendable,
        notes_poi_standby,
        notes_in_flight,
        artifacts: None,
    }
}

fn is_pinned_sidecar_present(
    env_var: &str,
    names: &[&str],
    subdirs: &[&str],
    manifest: Option<&Path>,
) -> bool {
    let (Some(manifest), Some(found)) = (
        manifest,
        locate_installed_sidecar(env_var, names, subdirs, subdirs, &[], false),
    ) else {
        return false;
    };
    let env_ovr = env_override_binary(env_var);
    if env_ovr.as_deref() == Some(found.as_path()) && reject_symlink_path(&found).is_err() {
        return false;
    }
    verify_resolved_sidecar_path(found, Some(manifest), None, None).is_ok()
}

fn sidecar_stage(status: &str) -> &str {
    match status {
        "confirmed_on_chain" | "ragequit_confirmed" => "confirmed",
        "deposit_asp_screening_pending" => "asp_screening_pending",
        "broadcast"
        | "pending"
        | "awaiting_confirmation"
        | "in_flight"
        | "in_flight_submitted"
        | "ragequit_in_flight"
        | "ragequit_submitted"
        | "ragequit_public_exit_submitted" => "submitted",
        "reverted" | "deposit_reverted" | "reverted_on_chain" | "ragequit_reverted" => {
            "reverted_with_fees"
        }
        "expired_not_spent" | "deposit_dropped" | "dropped_on_chain" => "expired",
        other => other,
    }
}

fn map_status_str_to_tx(status_str: &str, has_hash: bool) -> (TxStatus, bool, &'static str) {
    match sidecar_stage(status_str) {
        "confirmed" | "mined" | "verified" | "settled" | "completed" if has_hash => (
            TxStatus::Confirmed,
            true,
            "Confirmed on chain (custody sidecar receipt verified).",
        ),
        "reverted_with_fees" | "failed" => (
            TxStatus::RevertedWithFees,
            true,
            "Transaction reverted on chain; network fee was charged.",
        ),
        "expired" => (
            TxStatus::Expired,
            true,
            "Transaction expired before block inclusion; no network fee was charged.",
        ),
        "reorged" | "reorged_missing" => (
            TxStatus::ReorgedMissing,
            false,
            "Previously confirmed receipt disappeared after a reorg.",
        ),
        "asp_screening_pending" => (
            TxStatus::AwaitingConfirmation,
            false,
            "Wait for screening before spending this deposit.",
        ),
        "submitted" => (
            TxStatus::Submitted,
            false,
            "Broadcast by custody sidecar; awaiting on-chain confirmation.",
        ),
        _ => (TxStatus::OutcomeUnknown, false, UNCERTAIN_DISPATCH_MESSAGE),
    }
}

fn parse_observed_fee(
    val: &Value,
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    zcash: bool,
) -> Option<AssetAmount> {
    let keys: &[&str] = if zcash {
        &["actualFeeZat", "feeZatoshis"]
    } else {
        &["actualFeeWei", "feeChargedWei"]
    };
    let atomic = keys.iter().find_map(|k| match val.get(*k)? {
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.clone())
        }
        Value::Number(n) if zcash => n.as_u64().map(|u| u.to_string()),
        _ => None,
    })?;
    let mut tpl = attempt
        .reserved_fee
        .clone()
        .or_else(|| plan.max_fees.first().cloned())
        .unwrap_or_else(|| {
            let (slip44, sym, dec) = if zcash {
                (133, "ZEC", 8)
            } else {
                (60, "ETH", 18)
            };
            AssetAmount {
                chain_ref: plan.chain_context.caip2.clone(),
                asset_id: format!("{}/slip44:{slip44}", plan.chain_context.caip2),
                display_symbol: Some(sym.into()),
                decimals: dec,
                atomic_decimal: "0".into(),
                precision: PrecisionProvenance::VerifiedOnChainMetadata,
            }
        });
    tpl.atomic_decimal = atomic;
    Some(tpl)
}

fn known_tx_refs(attempt: &AttemptRecord) -> BTreeSet<String> {
    attempt
        .expected_tx_refs
        .iter()
        .chain(attempt.tx_observations.iter().map(|o| &o.tx_ref))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .chain(
            attempt
                .last_error
                .as_deref()
                .and_then(extract_tx_hash_from_text),
        )
        .collect()
}

fn observed_tx(id: &str, status: &str, has_hash: bool) -> TxObservation {
    let (status, receipt_verified, message) = map_status_str_to_tx(status, has_hash);
    TxObservation {
        tx_ref: id.to_owned(),
        status,
        status_message: message.to_owned(),
        block_ref: None,
        fee_charged: None,
        principal_settled: status == TxStatus::Confirmed,
        receipt_verified,
    }
}

fn zcash_observations(reply: &Value) -> Vec<TxObservation> {
    let (mut obs, mut seen) = (Vec::new(), BTreeSet::new());
    for key in [
        "outcomeUnknown",
        "pending",
        "submitted",
        "confirmed",
        "expired",
    ] {
        for id in reply[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !id.is_empty() && seen.insert(id) {
                obs.push(observed_tx(id, key, true));
            }
        }
    }
    obs
}

fn zcash_attempt_status(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    reply: &Value,
    receipts: &[TxObservation],
) -> Option<LiveStatusPoll> {
    let mut observations: Vec<_> = receipts
        .iter()
        .filter(|tx| attempt.expected_tx_refs.contains(&tx.tx_ref))
        .cloned()
        .collect();
    if receipts.len() == 1
        && let [tx] = observations.as_mut_slice()
        && tx.status != TxStatus::Expired
    {
        tx.fee_charged = parse_observed_fee(reply, attempt, plan, true);
    }
    (!observations.is_empty()).then(|| LiveStatusPoll {
        observations,
        chain_instance: j_str(reply, "chainInstanceGen").map(str::to_owned),
    })
}

fn extract_reconcile_observations(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    reply: &Value,
) -> Option<Vec<TxObservation>> {
    let known = known_tx_refs(attempt);
    let (mut obs, mut seen) = (Vec::new(), BTreeSet::new());
    let ops = reply
        .get("inFlightOps")
        .unwrap_or(&reply["state"]["inFlightOps"]);
    for (pool, rows) in [(is_pool_plan(plan), &reply["entries"]), (true, ops)] {
        for row in rows.as_array().into_iter().flatten() {
            let hash = j_str(row, "txHash").unwrap_or_default().trim();
            let op = j_str(row, "opId").unwrap_or_default().trim();
            let matched = known.contains(&hash.to_ascii_lowercase())
                || if pool {
                    known.contains(&op.to_ascii_lowercase())
                } else {
                    j_nonempty(row, "id") == Some(attempt.attempt_id.as_str())
                };
            let id = if pool && hash.is_empty() { op } else { hash };
            if !matched || id.is_empty() || !seen.insert(id.to_ascii_lowercase()) {
                continue;
            }
            let status = j_str(row, "status")
                .unwrap_or("submitted")
                .to_ascii_lowercase();
            let mut tx = observed_tx(id, &status, !hash.is_empty());
            if tx.status != TxStatus::Expired {
                tx.fee_charged = parse_observed_fee(row, attempt, plan, false);
            }
            obs.push(tx);
        }
    }
    (!obs.is_empty()).then_some(obs)
}

fn interpret_live_dispatch_reply(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    val: &Value,
) -> LiveAttemptDispatchResult {
    let observed_instance = j_str(val, "chainInstanceGen").map(str::to_owned);
    if is_zcash_plan(plan) {
        let mut observations = zcash_observations(val);
        if !observations.is_empty() {
            if val["routedViaTor"] == false {
                return LiveAttemptDispatchResult::OutcomeUnknown(
                    UNCERTAIN_DISPATCH_MESSAGE.to_owned(),
                );
            }
            if let [tx] = observations.as_mut_slice()
                && tx.status != TxStatus::Expired
            {
                tx.fee_charged = parse_observed_fee(val, attempt, plan, true);
            }
            return LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance: observed_instance,
            };
        }
    }

    let clearnet = j_bool(val, "routedViaTor") == Some(false)
        || val.get("state").and_then(|s| j_bool(s, "perTxTorIsolated")) == Some(false);
    if clearnet {
        return match j_nonempty(val, "txHash") {
            Some(h) => LiveAttemptDispatchResult::OutcomeUnknown(format!(
                "Sidecar reported non-Tor routing for {h}; holds retained pending inspection."
            )),
            None => LiveAttemptDispatchResult::FailedPreBroadcast(
                "Sidecar reported non-Tor routing.".into(),
            ),
        };
    }

    let status_str = j_str(val, "status")
        .unwrap_or("submitted")
        .to_ascii_lowercase();
    if matches!(status_str.as_str(), "failed" | "rejected") {
        let reason = j_str(val, "reason")
            .or_else(|| j_str(val, "actionSummary"))
            .unwrap_or("Custody sidecar rejected execution before broadcast.");
        return LiveAttemptDispatchResult::FailedPreBroadcast(reason.to_owned());
    }

    let mut tx_refs: Vec<String> = j_nonempty(val, "txHash")
        .map(str::to_owned)
        .into_iter()
        .collect();
    for h in j_str_vec(val, "transactions") {
        if !h.is_empty() && !tx_refs.iter().any(|e| e == &h) {
            tx_refs.push(h);
        }
    }
    if tx_refs.is_empty() {
        return LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned());
    }
    let per_tx_fee = (map_status_str_to_tx(&status_str, true).0 != TxStatus::Expired
        && tx_refs.len() == 1)
        .then(|| parse_observed_fee(val, attempt, plan, false))
        .flatten();
    let block_ref = val
        .get("blockRef")
        .or_else(|| val.get("blockNumber"))
        .map(|b| match b {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
    let observations = tx_refs
        .into_iter()
        .map(|tx_ref| {
            let mut tx = observed_tx(&tx_ref, &status_str, true);
            tx.block_ref = block_ref.clone();
            tx.fee_charged = per_tx_fee.clone();
            tx
        })
        .collect();
    LiveAttemptDispatchResult::Observations {
        observations,
        chain_instance: observed_instance,
    }
}

fn has_verified_seal_backup(data_dir: &Path) -> bool {
    ["seal-sepolia-dev", "seal-sepolia", "seal", ""]
        .into_iter()
        .flat_map(|sub| {
            let d = if sub.is_empty() {
                data_dir.to_path_buf()
            } else {
                data_dir.join(sub)
            };
            [
                d.join("seal-sepolia-backup.json"),
                d.join("seal-sepolia.cloakseal"),
            ]
        })
        .any(|p| {
            reject_symlink_path(&p).is_ok()
                && fs::symlink_metadata(&p)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file())
                && verify_backup_file(&p.to_string_lossy()).is_ok_and(|r| {
                    u32::from_str_radix(&r.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0)
                })
        })
}

fn probe_gnosis_vpn_daemon_socket(data_dir: &Path) -> bool {
    #[cfg(unix)]
    {
        [
            data_dir.join("gnosis-vpn/gnosis_vpn.sock"),
            PathBuf::from("/var/run/gnosis_vpn.sock"),
        ]
        .iter()
        .any(|p| {
            reject_symlink_path(p).is_ok()
                && fs::symlink_metadata(p)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_socket())
                && UnixStream::connect(p).is_ok()
        })
    }
    #[cfg(not(unix))]
    {
        let _ = data_dir;
        false
    }
}
