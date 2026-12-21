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
use std::sync::{Arc, Mutex, mpsc};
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
use crate::ledger::{ActivityOutcome, AttemptRecord, ProposalRecord};
use crate::service::{DesktopService, build_policy_snapshot, wire_to_profile};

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
pub const USB_SCAN_UNAVAILABLE: Option<&str> = None;
// Mirrors cloak-wallet's default_allowance_targets. The reply lists only nonzero approvals.
pub const DEFAULT_USDC_SPENDERS: usize = 4;
const TOR_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const CONNECT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const BLACKHOLE_SOCKS5_PROXY: &str = "socks5h://127.0.0.1:9";
const BLACKHOLE_HTTP_PROXY: &str = "http://127.0.0.1:9";
const DEFAULT_ZCASH_TESTNET_ENDPOINT: &str = "https://testnet.zec.rocks:443";
const ZCASH_DB_KEY_AAD: &[u8] = b"regents-cloak/zcash-db-key/v1";

static NEXT_SIDECAR_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_SIDECAR_COUNT: AtomicUsize = AtomicUsize::new(0);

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
        Value::Array(arr) => {
            for item in arr {
                wipe_json_strings(item);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                wipe_json_strings(v);
            }
        }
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
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    out
}

fn unique_backup_suffix() -> String {
    let mut buf = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

fn is_blocked_zcash_address(addr: &str) -> bool {
    let low = addr.trim().to_ascii_lowercase();
    !low.is_empty()
        && (low.starts_with("t1")
            || low.starts_with("t3")
            || low.starts_with("tm")
            || low.starts_with("t2")
            || low.starts_with("tex1")
            || low.starts_with("textest1")
            || low.starts_with("zs1")
            || low.starts_with("ztestsapling1"))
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
        parse_eip55_or_hex_address(addr).map_err(|e| CustodyBridgeError::SidecarRejected {
            code: "invalid-address".into(),
            message: e.to_string(),
        })?;
    if bytes == [0u8; 20] {
        return Err(CustodyBridgeError::SidecarRejected {
            code: "invalid-address".into(),
            message: "Zero EVM address is blocked.".into(),
        });
    }
    let amount = U256::from_ascii_digits(amount_dec.trim()).map_err(|e| {
        CustodyBridgeError::SidecarRejected {
            code: "invalid-amount".into(),
            message: e.to_string(),
        }
    })?;
    let mut out = String::with_capacity(2 + 8 + 64 + 64);
    out.push_str("0x");
    out.push_str(selector_hex);
    out.push_str(&"0".repeat(24));
    out.push_str(&hex::encode(bytes));
    out.push_str(&hex::encode(amount.to_be_bytes()));
    Ok(out)
}

/// Extracts the first `0x` + 64-hex-char transaction hash embedded in a diagnostic string.
pub(crate) fn extract_tx_hash_from_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 66 {
        return None;
    }
    for i in 0..=bytes.len() - 66 {
        if bytes[i] == b'0'
            && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X')
            && bytes[i + 2..i + 66].iter().all(u8::is_ascii_hexdigit)
        {
            return Some(text[i..i + 66].to_ascii_lowercase());
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustodySidecarKind {
    CloakWallet,
    CloakZcashWallet,
}

impl CustodySidecarKind {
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

impl CustodyBridgeError {
    pub fn into_service_error(self) -> ServiceError {
        match self {
            Self::NotStaged { .. } | Self::IntegrityFailed(_) | Self::PostureBlocked(_) => {
                ServiceError::ExecutionBlocked(self.to_string())
            }
            other => ServiceError::Worker(other.to_string()),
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
    // Only a live preparation can bind the wallet and the complete reviewed fields.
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

    // Identical retries select the same snapshot. A different wallet, index or balance invalidates it.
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
            || reply["isolatedTorCircuitId"]
                .as_str()
                .is_none_or(|id| id.trim().is_empty())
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedCreateResult {
    pub phrase: String,
    pub word_count: usize,
    pub sidecar_kind: CustodySidecarKind,
}

impl fmt::Debug for SeedCreateResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeedCreateResult")
            .field("phrase", &"[REDACTED]")
            .field("word_count", &self.word_count)
            .field("sidecar_kind", &self.sidecar_kind)
            .finish()
    }
}

impl Drop for SeedCreateResult {
    fn drop(&mut self) {
        wipe_string(&mut self.phrase);
    }
}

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

impl fmt::Debug for ZcashCreateResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZcashCreateResult")
            .field("wallet_id", &self.wallet_id)
            .field("mnemonic24", &"[REDACTED]")
            .field("unified_address", &self.unified_address)
            .field("birthday_height", &self.birthday_height)
            .finish()
    }
}

impl Drop for ZcashCreateResult {
    fn drop(&mut self) {
        wipe_string(&mut self.mnemonic24);
    }
}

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

// ============================================================================
// Private Funds Tor SOCKS5 Probing (Strictly Separate From AI-Token Tor)
// ============================================================================

fn probe_socks5_stream(stream: &mut (impl Read + Write)) -> bool {
    // Check method availability only. Each CONNECT authenticates with its own tag.
    const GREETING: [u8; 3] = [0x05, 0x01, 0x02];
    if stream.write_all(&GREETING).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).is_ok() && resp == [0x05, 0x02]
}

/// Probes ONLY Private Funds' own Tor SOCKS5 endpoints (managed Unix socket or loopback TCP).
/// Never reads Cloud AI token Tor settings and never falls back to clearnet.
pub fn probe_private_funds_tor_socks(data_dir: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        let mut unix_cands = Vec::new();
        if let Ok(env_sock) = std::env::var("CLOAK_TOR_SOCKS_UNIX") {
            let trimmed = env_sock.trim();
            if !trimmed.is_empty() {
                unix_cands.push(PathBuf::from(trimmed));
            }
        }
        unix_cands.push(default_tor_unix_socket_path(data_dir));
        unix_cands.push(default_tor_unix_socket_path(&data_dir.join("tor")));
        for path in unix_cands {
            if validate_managed_tor_unix_socket(&path).is_err() {
                continue;
            }
            if let Ok(mut stream) = UnixStream::connect(&path) {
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

    let mut ports = Vec::new();
    if let Some(env_port) = std::env::var("CLOAK_TOR_SOCKS_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
    {
        ports.push(env_port);
    }
    for p in [9050u16, 9150u16] {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    for port in ports {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, TOR_PROBE_TIMEOUT) {
            let _ = stream.set_read_timeout(Some(TOR_PROBE_TIMEOUT));
            let _ = stream.set_write_timeout(Some(TOR_PROBE_TIMEOUT));
            if probe_socks5_stream(&mut stream) {
                return Some(format!("socks5h://127.0.0.1:{port}"));
            }
        }
    }
    None
}

#[cfg(unix)]
fn validate_managed_tor_unix_socket(path: &Path) -> Result<(), CustodyBridgeError> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CustodyBridgeError::TorRequired(
            "Tor Unix socket path must not contain parent traversal.".into(),
        ));
    }
    reject_symlink_path(path).map_err(|e| {
        CustodyBridgeError::TorRequired(format!("Refused symlink Tor Unix socket: {e}"))
    })?;
    let meta = fs::symlink_metadata(path).map_err(|e| {
        CustodyBridgeError::TorRequired(format!("Tor Unix socket unavailable: {e}"))
    })?;
    if !meta.file_type().is_socket() {
        return Err(CustodyBridgeError::TorRequired(
            "Tor Unix proxy path is not a Unix domain socket.".into(),
        ));
    }
    if !unix_socket_owned_by_self(path) {
        return Err(CustodyBridgeError::TorRequired(
            "Tor Unix socket is not owned by the current user.".into(),
        ));
    }
    Ok(())
}

fn parse_loopback_socks5(raw: &str) -> Result<SocketAddr, CustodyBridgeError> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("socks5h://")
        .ok_or_else(|| CustodyBridgeError::TorRequired("Tor proxy must use socks5h://".into()))?;
    let host_port = rest.rsplit('@').next().unwrap_or(rest);
    let (host, port_str) = if let Some(bracket) = host_port.strip_prefix('[') {
        let (h, tail) = bracket
            .split_once("]:")
            .ok_or_else(|| CustodyBridgeError::TorRequired("Malformed IPv6 Tor proxy.".into()))?;
        (h, tail)
    } else {
        host_port
            .rsplit_once(':')
            .ok_or_else(|| CustodyBridgeError::TorRequired("Tor proxy missing port.".into()))?
    };
    let port: u16 = port_str
        .parse()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| CustodyBridgeError::TorRequired("Invalid Tor proxy port.".into()))?;
    let ip = if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else if host == "::1" {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        return Err(CustodyBridgeError::TorRequired(
            "Tor SOCKS5 proxy must be loopback-only.".into(),
        ));
    };
    Ok(SocketAddr::new(ip, port))
}

// ============================================================================
// Loopback HTTP CONNECT -> Tor SOCKS5h Bridge (for reqwest without `socks`)
// ============================================================================

type BridgeStreams = Arc<Mutex<BTreeMap<SocketAddr, Vec<TcpStream>>>>;

struct ActiveConnGuard(BridgeStreams, SocketAddr);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.lock().expect("bridge streams").remove(&self.1);
    }
}

/// Hardened in-process loopback HTTP `CONNECT` proxy tunneling strictly into Private Funds'
/// verified loopback Tor SOCKS5h endpoint with `ATYP=0x03` remote DNS and `IsolateSOCKSAuth`.
/// Required because `cloak-wallet` compiles `reqwest` without the `socks` feature and uses
/// `HTTPS_PROXY=http://127.0.0.1:<port>` (matching macOS `ShieldedWalletEngine.swift` and
/// Windows `shielded_wallet.rs`). Never resolves DNS locally and never dials clearnet.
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
                    let mut connections = active.lock().expect("bridge streams");
                    if connections.len() >= MAX_CONNECT_CONNS || connections.contains_key(&peer) {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    connections.insert(peer, vec![client]);
                    drop(connections);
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

    /// Returns the loopback proxy URL without embedded userinfo: `wallet/engine/src/http.rs`
    /// unconditionally overwrites `Proxy-Authorization` with `.basic_auth(&tag, "x")` per
    /// request for Tor `IsolateSOCKSAuth`, so requiring a static URL token here would break
    /// `cloak-wallet` and its circuit isolation.
    fn http_proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.listen_addr.port())
    }
}

impl Drop for TorConnectBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.listen_addr, Duration::from_millis(50));
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let mut streams = self.streams.lock().expect("bridge streams");
        for stream in streams.values().flatten() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        streams.clear();
    }
}

fn validate_connect_target(
    kind: CustodySidecarKind,
    authority: &str,
) -> Result<(String, u16), u16> {
    if authority.contains('[') || authority.contains(']') || authority.contains('@') {
        return Err(403);
    }
    let (host, port_str) = authority.rsplit_once(':').ok_or(400u16)?;
    let port: u16 = port_str.parse().map_err(|_| 400u16)?;
    if host.is_empty() || host.len() > 253 || host.ends_with('.') || host.parse::<IpAddr>().is_ok()
    {
        return Err(403);
    }
    let low = host.to_ascii_lowercase();
    if low == "localhost"
        || !low.contains('.')
        || low.ends_with(".localhost")
        || low.ends_with(".local")
        || low.ends_with(".internal")
        || low.ends_with(".home.arpa")
        || low.ends_with(".lan")
        || low.ends_with(".localdomain")
    {
        return Err(403);
    }
    let valid_labels = low.split('.').all(|lbl| {
        !lbl.is_empty()
            && lbl.len() <= 63
            && !lbl.starts_with('-')
            && !lbl.ends_with('-')
            && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !valid_labels {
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
    if !allowed {
        return Err(403);
    }
    Ok((low, port))
}

fn send_http_err(stream: &mut TcpStream, code: u16) {
    let reason = match code {
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        _ => "Bad Gateway",
    };
    let resp = format!("HTTP/1.1 {code} {reason}\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn handle_connect_client(
    mut client: TcpStream,
    kind: CustodySidecarKind,
    upstream_target: &SocketAddr,
    nonce: &[u8; 16],
    guard: &ActiveConnGuard,
) {
    let _ = client.set_read_timeout(Some(CONNECT_HANDSHAKE_TIMEOUT));
    let _ = client.set_write_timeout(Some(CONNECT_HANDSHAKE_TIMEOUT));
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = loop {
        let Ok(n) = client.read(&mut chunk) else {
            return;
        };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_CONNECT_HEADER_BYTES {
            send_http_err(&mut client, 400);
            return;
        }
    };
    let Ok(header_str) = std::str::from_utf8(&buf[..header_end - 4]) else {
        send_http_err(&mut client, 400);
        return;
    };
    let mut lines = header_str.split("\r\n");
    let Some(req_line) = lines.next() else {
        send_http_err(&mut client, 400);
        return;
    };
    let mut parts = req_line.split_whitespace();
    let (Some(method), Some(authority), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        send_http_err(&mut client, 400);
        return;
    };
    if method != "CONNECT" {
        send_http_err(&mut client, 405);
        return;
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        send_http_err(&mut client, 400);
        return;
    }
    let (host, port) = match validate_connect_target(kind, authority) {
        Ok(t) => t,
        Err(code) => {
            send_http_err(&mut client, code);
            return;
        }
    };
    let mut auth_hdr: Option<&str> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("proxy-authorization")
        {
            auth_hdr = Some(v.trim());
        }
    }
    let tag = if let Some(hdr) = auth_hdr {
        let mut h = Sha256::new();
        h.update(nonce);
        h.update(hdr.as_bytes());
        hex::encode(&h.finalize()[..16])
    } else {
        let mut r = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut r);
        hex::encode(r)
    };
    let Ok(mut upstream) = TcpStream::connect_timeout(upstream_target, CONNECT_HANDSHAKE_TIMEOUT)
    else {
        send_http_err(&mut client, 502);
        return;
    };
    let Ok(handle) = upstream.try_clone() else {
        return;
    };
    {
        let mut streams = guard.0.lock().expect("bridge streams");
        let Some(pair) = streams.get_mut(&guard.1) else {
            return;
        };
        pair.push(handle);
    }
    let _ = upstream.set_read_timeout(Some(CONNECT_HANDSHAKE_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(CONNECT_HANDSHAKE_TIMEOUT));
    if socks5h_connect_domain(&mut upstream, &host, port, &tag).is_err() {
        send_http_err(&mut client, 502);
        return;
    }
    if client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .is_err()
        || client.flush().is_err()
    {
        return;
    }
    let early = &buf[header_end..];
    if !early.is_empty() && (upstream.write_all(early).is_err() || upstream.flush().is_err()) {
        return;
    }
    let _ = client.set_read_timeout(None);
    let _ = client.set_write_timeout(None);
    let _ = upstream.set_read_timeout(None);
    let _ = upstream.set_write_timeout(None);
    let (Ok(mut c_read), Ok(mut u_read)) = (client.try_clone(), upstream.try_clone()) else {
        return;
    };
    let mut c_write = client;
    let mut u_write = upstream;
    let pump = std::thread::Builder::new()
        .name("cloak-tor-bridge-pump".into())
        .spawn(move || {
            let _ = std::io::copy(&mut u_read, &mut c_write);
            let _ = c_write.shutdown(Shutdown::Write);
        });
    let _ = std::io::copy(&mut c_read, &mut u_write);
    let _ = u_write.shutdown(Shutdown::Write);
    if let Ok(h) = pump {
        let _ = h.join();
    }
}

fn socks5h_connect_domain(
    stream: &mut (impl Read + Write),
    host: &str,
    port: u16,
    iso_user: &str,
) -> std::io::Result<()> {
    if !probe_socks5_stream(stream) {
        return Err(std::io::Error::other(
            "SOCKS5 authentication method required",
        ));
    }
    let u = iso_user.as_bytes();
    let p = b"c";
    let mut auth = Vec::with_capacity(3 + u.len() + p.len());
    auth.push(0x01);
    auth.push(u8::try_from(u.len()).map_err(|_| std::io::Error::other("user len"))?);
    auth.extend_from_slice(u);
    auth.push(u8::try_from(p.len()).map_err(|_| std::io::Error::other("pass len"))?);
    auth.extend_from_slice(p);
    stream.write_all(&auth)?;
    stream.flush()?;
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp)?;
    if resp != [0x01, 0x00] {
        return Err(std::io::Error::other("SOCKS5 auth rejected"));
    }
    let hb = host.as_bytes();
    let hlen = u8::try_from(hb.len()).map_err(|_| std::io::Error::other("host len"))?;
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hlen]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req)?;
    stream.flush()?;
    let mut rep = [0u8; 4];
    stream.read_exact(&mut rep)?;
    if rep[0] != 0x05 || rep[1] != 0x00 {
        return Err(std::io::Error::other("SOCKS5 CONNECT failed"));
    }
    let drain_len: usize = match rep[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut l = [0u8; 1];
            stream.read_exact(&mut l)?;
            usize::from(l[0]) + 2
        }
        _ => return Err(std::io::Error::other("SOCKS5 unknown atyp")),
    };
    let mut sink = [0u8; 260];
    stream.read_exact(&mut sink[..drain_len])?;
    Ok(())
}

// ============================================================================
// Sidecar Resolution & Integrity Verification
// ============================================================================

fn is_safe_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let is_regular = !meta.file_type().is_symlink() && meta.file_type().is_file() && meta.len() > 0;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        is_regular && (mode & 0o002) == 0 && (mode & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        is_regular
    }
}

fn find_verified_pack_binary(
    data_dir: &Path,
    kind: CustodySidecarKind,
    manifest: &Path,
) -> Option<PathBuf> {
    if kind != CustodySidecarKind::CloakZcashWallet {
        return None;
    }
    let bases = [
        data_dir.join("runtime-packs/anon_funds_zcash"),
        data_dir.join("packs/anon_funds_zcash"),
        data_dir.join("zcash"),
    ];
    for base in bases {
        for name in kind.binary_names() {
            let cand = base.join(name);
            if is_safe_executable_file(&cand)
                && verify_sidecar_against_manifest(&cand, manifest).is_ok()
            {
                return Some(cand);
            }
        }
    }
    None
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
    resolve_verified_sidecar_inner(
        kind,
        data_dir,
        exe.as_deref(),
        env_override.as_deref(),
        cwd.as_deref(),
        !cfg!(debug_assertions),
    )
}

fn resolve_verified_sidecar_inner(
    kind: CustodySidecarKind,
    data_dir: &Path,
    exe: Option<&Path>,
    env_override: Option<&Path>,
    cwd: Option<&Path>,
    release_mode: bool,
) -> Result<PathBuf, CustodyBridgeError> {
    let manifest = locate_bundled_manifest(exe);
    let resolved = resolve_sidecar_path(
        exe,
        env_override,
        cwd,
        None,
        kind.binary_names(),
        kind.install_rel_dirs(),
        kind.dev_cwd_rel_dirs(),
        false,
        release_mode,
    )
    .or_else(|| {
        manifest
            .as_deref()
            .and_then(|m| find_verified_pack_binary(data_dir, kind, m))
    });

    let Some(raw_path) = resolved else {
        return Err(CustodyBridgeError::NotStaged {
            sidecar: kind.binary_stem().to_owned(),
            detail: format!(
                "{} binary not found in staged install directories.",
                kind.binary_stem()
            ),
        });
    };

    let path = if env_override == Some(raw_path.as_path()) {
        if reject_symlink_path(&raw_path).is_err() {
            return Err(CustodyBridgeError::IntegrityFailed(format!(
                "{} override contains a symlink or parent traversal.",
                raw_path.display()
            )));
        }
        raw_path
    } else {
        if let Some(exe_parent) = exe.and_then(Path::parent)
            && raw_path.starts_with(exe_parent)
            && reject_symlink_path(exe_parent).is_err()
        {
            return Err(CustodyBridgeError::IntegrityFailed(format!(
                "Install directory {} contains a symlink.",
                exe_parent.display()
            )));
        }
        let Some(norm) = normalize_lexical(&raw_path) else {
            return Err(CustodyBridgeError::IntegrityFailed(format!(
                "{} escapes filesystem root during normalization.",
                raw_path.display()
            )));
        };
        if reject_symlink_path(&norm).is_err() {
            return Err(CustodyBridgeError::IntegrityFailed(format!(
                "{} contains a symlink component.",
                norm.display()
            )));
        }
        norm
    };

    if !is_safe_executable_file(&path) {
        return Err(CustodyBridgeError::IntegrityFailed(format!(
            "{} is not an owner-safe regular executable file.",
            path.display()
        )));
    }
    if let Some(ref manifest_path) = manifest {
        verify_sidecar_against_manifest(&path, manifest_path).map_err(|e| {
            CustodyBridgeError::IntegrityFailed(format!(
                "SHA-256 manifest pin rejected {}: {e}",
                path.display()
            ))
        })?;
        #[cfg(windows)]
        verify_sidecar_before_spawn(&path).map_err(|e| {
            CustodyBridgeError::IntegrityFailed(format!(
                "Pre-spawn verification rejected {}: {e}",
                path.display()
            ))
        })?;
    } else {
        verify_sidecar_before_spawn(&path).map_err(|e| {
            CustodyBridgeError::IntegrityFailed(format!(
                "Pre-spawn verification rejected {}: {e}",
                path.display()
            ))
        })?;
    }
    Ok(path)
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
        let newline = buf.iter().position(|&b| b == b'\n');
        let take = newline.map_or(buf.len(), |pos| pos + 1);
        if out.len().saturating_add(take) > max_bytes {
            if newline.is_some() {
                reader.consume(take);
            }
            return Err(CustodyBridgeError::Protocol(format!(
                "sidecar line exceeded {max_bytes}-byte safety cap"
            )));
        }
        out.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if newline.is_some() {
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

// None denotes progress, which leaves the current request pending.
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
        message: err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned(),
    };

    // Intermediate progress frame (`cloak-wallet` emits `{"progress": ...}`).
    if obj.contains_key("progress") && obj.len() == 1 {
        return Ok(None);
    }

    // Standard JSON-RPC 2.0 response envelope (`{"jsonrpc":"2.0","id":...,"result"| "error":...}`).
    if obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0") {
        if let Some(err) = obj.get("error") {
            let code = err
                .get("code")
                .map(|c| c.to_string())
                .unwrap_or_else(|| "rpc-error".into());
            return Err(rejected(err, code, "sidecar RPC error"));
        }
        if let Some(res) = obj.remove("result") {
            return Ok(Some(res));
        }
    }

    // `cloak-zcash-wallet` response envelope (`schemaVersion: 1`, `opId`, `ok`, `result` | `error`).
    let zcash = kind == CustodySidecarKind::CloakZcashWallet
        || (obj.contains_key("schemaVersion") && obj.contains_key("opId"));
    let (default_code, default_message, missing) = if zcash {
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
        // `cloak-wallet` native wire format (`{"ok": ...}` or `{"error": {"code":..., "message":...}}`).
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
        let code = err
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or(default_code);
        return Err(rejected(err, code.to_owned(), default_message));
    }
    Err(Protocol(missing.into()))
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
        cmd.env_clear();
        // Minimal safe OS environment + strict Private Funds Tor proxy (zero clearnet!).
        // `ALL_PROXY` points to loopback Tor SOCKS5h; `HTTPS_PROXY`/`HTTP_PROXY` point to the
        // in-process loopback HTTP CONNECT -> Tor SOCKS5h bridge because `cloak-wallet` builds
        // `reqwest` without the `socks` feature. Offline ops receive the loopback :9 blackhole.
        cmd.env("ALL_PROXY", &verified_proxy);
        cmd.env("HTTPS_PROXY", &http_proxy_url);
        cmd.env("HTTP_PROXY", &http_proxy_url);
        cmd.env(
            "CLOAK_WALLET_TOR_ACTIVE",
            if tor_online { "1" } else { "0" },
        );
        cmd.env("CLOAK_PRIVATE_FUNDS_TOR_ONLY", "1");
        cmd.env("CLOAK_APP_SUPPORT_DIR", data_dir);
        cmd.env("CLOAK_ZCASH_DATA_DIR", &zcash_dir);

        #[cfg(unix)]
        for key in ["HOME", "TMPDIR", "LANG", "LC_ALL", "PATH"] {
            if let Ok(val) = std::env::var(key)
                && !val.is_empty()
            {
                cmd.env(key, val);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
            for key in ["USERPROFILE", "SystemRoot", "TEMP", "TMP", "PATH"] {
                if let Ok(val) = std::env::var(key)
                    && !val.is_empty()
                {
                    cmd.env(key, val);
                }
            }
        }
        #[cfg(debug_assertions)]
        for key in [
            "CLOAK_WALLET_MOCK_HID_DEVICES",
            "CLOAK_NODE_BIN",
            "CLOAK_PRIVACY_POOLS_WORKER_DIR",
            "CLOAK_MOCK_SIDECAR_LOG",
        ] {
            if let Ok(val) = std::env::var(key)
                && !val.is_empty()
            {
                cmd.env(key, val);
            }
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = spawn_managed_child(cmd)
            .map_err(|e| CustodyBridgeError::Io(format!("spawn {}: {e}", kind.binary_stem())))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CustodyBridgeError::Io("sidecar stdin unavailable".into()));
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(CustodyBridgeError::Io("sidecar stdout unavailable".into()));
        };
        let stderr = child.stderr.take();

        let alive = Arc::new(AtomicBool::new(true));
        let in_flight: Arc<Mutex<Option<InFlightWaiter>>> = Arc::new(Mutex::new(None));
        let stderr_tail = Arc::new(Mutex::new(String::new()));

        if let Some(err_pipe) = stderr {
            let tail_ref = Arc::clone(&stderr_tail);
            let _ = std::thread::Builder::new()
                .name(format!("cloak-{}-stderr", kind.binary_stem()))
                .spawn(move || {
                    let mut reader = BufReader::new(err_pipe);
                    let mut buf = [0u8; 512];
                    while let Ok(n) = reader.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        if let Ok(mut guard) = tail_ref.lock() {
                            guard.push_str(&chunk);
                            if guard.len() > MAX_STDERR_TAIL_BYTES {
                                let drop_len = guard.len() - MAX_STDERR_TAIL_BYTES;
                                let cut = guard.ceil_char_boundary(drop_len);
                                guard.drain(..cut);
                            }
                        }
                    }
                });
        }

        let instance_id = NEXT_SIDECAR_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);
        ACTIVE_SIDECAR_COUNT.fetch_add(1, Ordering::AcqRel);
        let sup = Arc::new(Self {
            instance_id,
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
        let reader_spawn = std::thread::Builder::new()
            .name(format!("cloak-{}-stdout", kind.binary_stem()))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line_buf = Vec::with_capacity(4096);
                loop {
                    let read_res =
                        read_bounded_line(&mut reader, &mut line_buf, MAX_SIDECAR_LINE_BYTES);
                    match read_res {
                        Ok(0) => {
                            alive.store(false, Ordering::Release);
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
                            finish_waiter(
                                &in_flight,
                                Err(CustodyBridgeError::ExitedUnexpectedly(msg)),
                            );
                            if let Some(strong) = weak_sup.upgrade() {
                                strong.teardown_hard("custody sidecar closed stdout");
                            }
                            break;
                        }
                        Ok(_) => {
                            let expected = in_flight
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().and_then(|w| w.expected_op_id.clone()));
                            let parsed = parse_sidecar_frame(kind, &line_buf, expected.as_deref());
                            wipe_bytes(&mut line_buf);
                            if let Some(result) = parsed.transpose() {
                                finish_waiter(&in_flight, result);
                            }
                        }
                        Err(err) => {
                            wipe_bytes(&mut line_buf);
                            alive.store(false, Ordering::Release);
                            finish_waiter(&in_flight, Err(err));
                            if let Some(strong) = weak_sup.upgrade() {
                                strong.teardown_hard("stdout framing violation");
                            }
                            break;
                        }
                    }
                }
            });
        if let Err(err) = reader_spawn {
            sup.teardown_hard("stdout reader thread spawn failed");
            return Err(CustodyBridgeError::Io(format!(
                "spawn {} stdout reader: {err}",
                kind.binary_stem()
            )));
        }

        Ok(sup)
    }

    fn is_running(&self) -> bool {
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        let mut g = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let Some(child) = g.as_mut() else {
            self.alive.store(false, Ordering::Release);
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => {
                *g = None;
                self.alive.store(false, Ordering::Release);
                false
            }
            Ok(None) => true,
        }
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
            let prefix = if expected_op_id.is_some() {
                "zcash "
            } else {
                ""
            };
            CustodyBridgeError::Protocol(format!("serialize {prefix}{op}: {e}"))
        })?;
        let reply = self.call_line(bytes, expected_op_id, timeout)?;
        Ok((reply, self.instance_id))
    }

    fn call_line(
        &self,
        mut payload_bytes: Vec<u8>,
        expected_op_id: Option<String>,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        if !payload_bytes.ends_with(b"\n") {
            payload_bytes.push(b'\n');
        }
        let _serial = self.call_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.is_running() {
            wipe_bytes(&mut payload_bytes);
            return Err(CustodyBridgeError::ExitedUnexpectedly(format!(
                "{} is not running",
                self.kind.binary_stem()
            )));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut slot = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(InFlightWaiter { expected_op_id, tx });
        }

        let write_res = {
            let mut stdin_guard = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
            match stdin_guard.as_mut() {
                Some(pipe) => pipe
                    .write_all(&payload_bytes)
                    .and_then(|()| pipe.flush())
                    .map_err(|e| CustodyBridgeError::Io(format!("sidecar stdin write: {e}"))),
                None => Err(CustodyBridgeError::TornDown(
                    "sidecar stdin closed by teardown".into(),
                )),
            }
        };
        wipe_bytes(&mut payload_bytes);
        if let Err(err) = write_res {
            let mut slot = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
            return Err(err);
        }

        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut slot = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                *slot = None;
                drop(slot);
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

    /// Hard teardown: fails any in-flight waiter immediately (zero deadlock!), sends SIGKILL /
    /// TerminateProcess and `wait()`s the child BEFORE locking `stdin` (so a hung child with a
    /// full pipe buffer can never deadlock `teardown_hard`), then drops job object and closes stdin.
    fn teardown_hard(&self, reason: &str) {
        self.alive.store(false, Ordering::Release);
        if self.counted_active.swap(false, Ordering::AcqRel) {
            ACTIVE_SIDECAR_COUNT.fetch_sub(1, Ordering::AcqRel);
        }
        finish_waiter(
            &self.in_flight,
            Err(CustodyBridgeError::TornDown(reason.to_owned())),
        );
        if let Ok(mut bridge_g) = self.connect_bridge.lock() {
            *bridge_g = None;
        }
        if let Ok(mut child_g) = self.child.lock()
            && let Some(mut c) = child_g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Ok(mut job_g) = self.job.lock() {
            *job_g = None;
        }
        if let Ok(mut stdin_g) = self.stdin.lock() {
            *stdin_g = None;
        }
    }
}

impl Drop for SupervisedSidecar {
    fn drop(&mut self) {
        self.teardown_hard("custody sidecar dropped");
    }
}

// ============================================================================
// Per-DesktopService Custody Registry & Lifecycle Teardown Watchdog
// ============================================================================

struct ServiceCustodySlot {
    data_dir: PathBuf,
    wallet: Mutex<Option<Arc<SupervisedSidecar>>>,
    zcash: Mutex<Option<Arc<SupervisedSidecar>>>,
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
            wallet: Mutex::new(None),
            zcash: Mutex::new(None),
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
        match kind {
            CustodySidecarKind::CloakWallet => &self.wallet,
            CustodySidecarKind::CloakZcashWallet => &self.zcash,
        }
    }

    fn running(&self, kind: CustodySidecarKind) -> Option<Arc<SupervisedSidecar>> {
        let guard = self.holder(kind).lock().ok()?;
        guard.as_ref().filter(|s| s.is_running()).cloned()
    }

    fn has_running_sidecars(&self, online_only: bool) -> bool {
        let running = |kind| {
            self.running(kind)
                .is_some_and(|s| !online_only || s.tor_online)
        };
        let wallet = running(CustodySidecarKind::CloakWallet);
        let zcash = running(CustodySidecarKind::CloakZcashWallet);
        wallet || zcash
    }

    fn teardown_hard(&self, reason: &str) {
        for holder in [&self.wallet, &self.zcash] {
            if let Ok(mut g) = holder.lock()
                && let Some(sup) = g.take()
            {
                sup.teardown_hard(reason);
            }
        }
        #[cfg(unix)]
        if let Ok(mut g) = self.tor_resolver.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.wallet_opened.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.zcash_opened.lock() {
            *g = None;
        }
    }

    fn clear_cached_tor(&self) {
        if let Ok(mut g) = self.cached_tor_endpoint.lock() {
            *g = None;
        }
        #[cfg(unix)]
        if let Ok(mut g) = self.tor_resolver.lock() {
            *g = None;
        }
    }

    fn resolve_tor_proxy_url(
        &self,
        require_live_tor: bool,
        service_tor_available: bool,
    ) -> Result<(String, bool), CustodyBridgeError> {
        if !service_tor_available {
            if require_live_tor {
                return Err(CustodyBridgeError::TorRequired(
                    "Private Funds Tor circuit is unavailable; refusing clearnet fallback.".into(),
                ));
            }
            return Ok((BLACKHOLE_SOCKS5_PROXY.to_owned(), false));
        }
        let raw_endpoint = {
            let cached = self.cached_tor_endpoint.lock().ok().and_then(|g| g.clone());
            match cached {
                Some(ep) => Some(ep),
                None => {
                    let probed = probe_private_funds_tor_socks(&self.data_dir);
                    if let Some(ref ep) = probed
                        && let Ok(mut g) = self.cached_tor_endpoint.lock()
                    {
                        *g = Some(ep.clone());
                    }
                    probed
                }
            }
        };

        let Some(raw) = raw_endpoint else {
            if require_live_tor {
                return Err(CustodyBridgeError::TorRequired(
                    "No live Private Funds Tor SOCKS5 circuit available; clearnet fallback blocked."
                        .into(),
                ));
            }
            return Ok((BLACKHOLE_SOCKS5_PROXY.to_owned(), false));
        };

        // Only the shared resolver bridges Unix sockets. Both it and a supplied TCP
        // endpoint must yield a numeric loopback address before reaching the sidecar.
        #[cfg(unix)]
        let raw = if let Some(rest) = raw.trim().strip_prefix("unix:") {
            let sock_path = rest.strip_prefix("//").unwrap_or(rest);
            if sock_path.is_empty()
                || !sock_path.starts_with('/')
                || sock_path.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return Err(CustodyBridgeError::TorRequired(
                    "Tor Unix socket proxy must be an absolute path.".into(),
                ));
            }
            validate_managed_tor_unix_socket(Path::new(sock_path))?;
            let mut g = self.tor_resolver.lock().unwrap_or_else(|e| e.into_inner());
            let resolver = g.get_or_insert_with(|| TorSocksResolver::new(None));
            resolver.set(Some(format!("unix://{sock_path}")));
            resolver
                .resolve_proxy_url("Private Funds Tor Unix socket unavailable")
                .map_err(CustodyBridgeError::TorRequired)?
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

fn prune_dead_custody_slots() {
    SERVICE_CUSTODY_SLOTS.prune();
}

fn custody_slot_for_service(svc: &DesktopService) -> Arc<ServiceCustodySlot> {
    SERVICE_CUSTODY_SLOTS.get_or_init(svc, |data_dir| {
        Arc::new(ServiceCustodySlot::new(data_dir.to_path_buf()))
    })
}

fn ensure_custody_watchdog(svc: &DesktopService, slot: &Arc<ServiceCustodySlot>) {
    if slot
        .watchdog_running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let svc_weak = Arc::downgrade(&svc.inner);
    let slot_weak = Arc::downgrade(slot);
    let sub = svc.subscribe(8);
    let wakeup_rx = sub.lock().map(|s| s.wakeup_receiver()).ok();
    let spawn_res = std::thread::Builder::new()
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
                let Some(slot_strong) = slot_weak.upgrade() else {
                    break;
                };
                if !slot_strong.has_running_sidecars(false) {
                    slot_strong.watchdog_running.store(false, Ordering::Release);
                    if slot_strong.has_running_sidecars(false)
                        && slot_strong
                            .watchdog_running
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        continue;
                    }
                    break;
                }
                let (teardown_reason, tor_dropped) = match svc_weak.upgrade() {
                    None => (Some("DesktopService dropped"), false),
                    Some(inner_arc) => {
                        let (offline, prof, locked, sgen, epoch, tor_avail) = {
                            let g = inner_arc.lock().unwrap_or_else(|e| e.into_inner());
                            (
                                g.meta.offline_session_enforced,
                                wire_to_profile(&g.meta.security_profile),
                                g.meta.locked,
                                g.meta.service_generation,
                                g.meta.policy_epoch,
                                g.meta.tor_available,
                            )
                        };
                        let attached_gen = slot_strong.attached_session_gen.load(Ordering::Acquire);
                        let attached_ep = slot_strong.attached_policy_epoch.load(Ordering::Acquire);
                        if offline {
                            (Some("Offline Session enforced"), false)
                        } else if prof == SecurityProfile::LocalOnly {
                            (Some("Local only security profile active"), false)
                        } else if locked {
                            (Some("Private Funds session locked"), false)
                        } else if attached_gen != 0 && sgen != attached_gen {
                            (Some("Service generation changed"), false)
                        } else if attached_ep != 0 && epoch != attached_ep {
                            (Some("Security policy epoch changed"), false)
                        } else if !tor_avail && slot_strong.has_running_sidecars(true) {
                            (Some("Private Funds Tor circuit dropped"), true)
                        } else {
                            (None, false)
                        }
                    }
                };
                if let Some(reason) = teardown_reason {
                    if tor_dropped {
                        slot_strong.clear_cached_tor();
                    }
                    slot_strong.teardown_hard(reason);
                    slot_strong.watchdog_running.store(false, Ordering::Release);
                    if svc_weak.strong_count() == 0 {
                        prune_dead_custody_slots();
                        break;
                    }
                    if slot_strong.has_running_sidecars(false)
                        && slot_strong
                            .watchdog_running
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        continue;
                    }
                    break;
                }
            }
        });
    if spawn_res.is_err() {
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
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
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
        _ => Err(ServiceError::ExecutionBlocked(format!(
            "Unsupported EVM chain ID {chain_id} for custody sidecar RPC."
        ))),
    }
}

fn validate_seed_words(raw: &str, expected_words: usize) -> Result<String, ServiceError> {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() != expected_words {
        return Err(ServiceError::ExecutionBlocked(format!(
            "Expected exactly {expected_words} lowercase recovery words (got {}).",
            words.len()
        )));
    }
    let mut normalized = String::with_capacity(words.len() * 7);
    for (idx, w) in words.iter().enumerate() {
        let lower = w.to_ascii_lowercase();
        if lower.len() < 3 || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
            wipe_string(&mut normalized);
            return Err(ServiceError::ExecutionBlocked(
                "Recovery phrase must contain valid ASCII BIP-39 words.".into(),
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
    reject_symlink_path(&key_path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe Zcash key path: {e}")))?;
    let store = SecretStore::new(data_dir);
    if key_path.is_file() {
        let raw = fs::read(&key_path)
            .map_err(|e| ServiceError::Worker(format!("Could not read sealed Zcash key: {e}")))?;
        let mut plain = store
            .unprotect(&raw, ZCASH_DB_KEY_AAD)
            .map_err(|e| ServiceError::Worker(format!("Could not unseal Zcash key: {e}")))?;
        if plain.len() != 32 {
            wipe_bytes(&mut plain);
            return Err(ServiceError::Worker(
                "Sealed Zcash DB key has invalid length.".into(),
            ));
        }
        let hex_key = hex::encode(&plain);
        wipe_bytes(&mut plain);
        return Ok(hex_key);
    }
    let mut raw_key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw_key);
    let sealed = store
        .protect(&raw_key, ZCASH_DB_KEY_AAD)
        .map_err(|e| ServiceError::Worker(format!("Could not seal Zcash DB key: {e}")))?;
    let hex_key = hex::encode(raw_key);
    wipe_bytes(&mut raw_key);
    write_owner_only_atomically(&key_path, &sealed)
        .map_err(|e| ServiceError::Worker(format!("Could not save sealed Zcash DB key: {e}")))?;
    Ok(hex_key)
}

// ============================================================================
// DesktopService Custody Bridge Operations
// ============================================================================

impl DesktopService {
    /// Returns whether `DesktopService` currently tracks an opaque owned-clipboard marker.
    pub fn has_owned_clipboard_secret(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|g| g.meta.owned_clipboard_token.is_some())
    }

    /// Immediately hard-kills and reaps all supervised custody sidecars for this service.
    pub fn teardown_custody_sidecars(&self, reason: &str) {
        if ACTIVE_SIDECAR_COUNT.load(Ordering::Acquire) == 0 {
            return;
        }
        let slot = custody_slot_for_service(self);
        slot.teardown_hard(reason);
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
        if let Some(sidecar) = slot.running(kind) {
            let p = &sidecar.binary_path;
            return CustodySidecarStatus {
                kind,
                staged: true,
                verified: true,
                running: true,
                binary_path: Some(p.display().to_string()),
                detail: format!("Verified {} custody sidecar attached.", kind.binary_stem()),
            };
        }
        match resolve_verified_sidecar(kind, &slot.data_dir) {
            Ok(p) => CustodySidecarStatus {
                kind,
                staged: true,
                verified: true,
                running: false,
                binary_path: Some(p.display().to_string()),
                detail: format!(
                    "Verified {} staged on disk (standby until needed).",
                    kind.binary_stem()
                ),
            },
            Err(CustodyBridgeError::NotStaged { detail, .. }) => CustodySidecarStatus {
                kind,
                staged: false,
                verified: false,
                running: false,
                binary_path: None,
                detail: format!("Custody sidecar not staged — {detail}"),
            },
            Err(err) => CustodySidecarStatus {
                kind,
                staged: false,
                verified: false,
                running: false,
                binary_path: None,
                detail: err.to_string(),
            },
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
        let (locked, offline, profile, tor_available) = {
            let g = self.inner.lock().expect("service lock");
            (
                g.meta.locked,
                g.meta.offline_session_enforced,
                wire_to_profile(&g.meta.security_profile),
                g.meta.tor_available,
            )
        };
        if locked {
            return Err(ServiceError::Locked(
                "Private Funds is locked; unlock with fresh owner presence.".into(),
            ));
        }
        if offline || profile == SecurityProfile::LocalOnly {
            return Err(ServiceError::ExecutionBlocked(
                "Custody dispatch blocked in Local only or Offline Session.".into(),
            ));
        }
        if !tor_available {
            return Err(ServiceError::Worker(
                "Private Funds Tor circuit is unavailable; refusing clearnet fallback.".into(),
            ));
        }
        let slot = custody_slot_for_service(self);
        resolve_verified_sidecar(kind, &slot.data_dir)
            .map(|_| ())
            .map_err(CustodyBridgeError::into_service_error)
    }

    fn verify_and_consume_presence(
        &self,
        presence: &PresenceEvidence,
        audit_kind: &str,
        audit_msg: &str,
    ) -> Result<(u64, u64), ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::Locked(
                g.meta
                    .lock_reason
                    .clone()
                    .unwrap_or_else(|| "Locked".into()),
            ));
        }
        let ok = presence.is_authorized_for(
            self.owner_principal_id,
            &self.device_id,
            g.meta.service_generation,
            g.presence_lock_epoch,
            g.fixture_mode,
        ) && (presence.simulated || g.pending_presence_nonces.remove(&presence.nonce));
        if !ok {
            let _ = g.ledger.record_audit(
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
        let _ = g
            .ledger
            .record_audit("private_funds", 0, audit_kind, audit_msg);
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
        let mut g = self.inner.lock().expect("service lock");
        let _ = g.ledger.record_audit("private_funds", 0, action, message);
    }

    fn acquire_sidecar(
        &self,
        kind: CustodySidecarKind,
        require_live_tor: bool,
    ) -> Result<Arc<SupervisedSidecar>, CustodyBridgeError> {
        let posture = || {
            let g = self.inner.lock().expect("service lock");
            (
                g.meta.locked,
                g.meta.offline_session_enforced,
                wire_to_profile(&g.meta.security_profile),
                g.meta.tor_available,
                g.meta.service_generation,
                g.meta.policy_epoch,
            )
        };
        let (locked, offline, profile, tor_available, sgen, epoch) = posture();
        if locked {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds is locked.".into(),
            ));
        }
        if offline || profile == SecurityProfile::LocalOnly {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds custody sidecars are blocked in Local only / Offline Session."
                    .into(),
            ));
        }
        if require_live_tor && !tor_available {
            return Err(CustodyBridgeError::TorRequired(
                "Private Funds Tor circuit is unavailable; refusing clearnet fallback.".into(),
            ));
        }

        let slot = custody_slot_for_service(self);
        let (proxy_url, tor_online) =
            slot.resolve_tor_proxy_url(require_live_tor, tor_available)?;
        let bin_path = resolve_verified_sidecar(kind, &slot.data_dir)?;

        let holder = slot.holder(kind);
        let mut guard = holder.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            let same_gen = slot.attached_session_gen.load(Ordering::Acquire) == sgen
                && slot.attached_policy_epoch.load(Ordering::Acquire) == epoch;
            let same_proxy =
                existing.tor_proxy_url == proxy_url && existing.tor_online == tor_online;
            if existing.is_running() && same_gen && same_proxy && existing.binary_path == bin_path {
                return Ok(Arc::clone(existing));
            }
            existing.teardown_hard("restarting custody sidecar for new generation or Tor proxy");
            *guard = None;
            match kind {
                CustodySidecarKind::CloakWallet => {
                    if let Ok(mut o) = slot.wallet_opened.lock() {
                        *o = None;
                    }
                }
                CustodySidecarKind::CloakZcashWallet => {
                    if let Ok(mut o) = slot.zcash_opened.lock() {
                        *o = None;
                    }
                }
            }
        }

        let spawned =
            SupervisedSidecar::spawn(kind, bin_path, &slot.data_dir, proxy_url, tor_online)?;
        slot.attached_session_gen.store(sgen, Ordering::Release);
        slot.attached_policy_epoch.store(epoch, Ordering::Release);
        *guard = Some(Arc::clone(&spawned));
        drop(guard);

        let (locked_now, offline_now, prof_now, tor_now, sgen_now, epoch_now) = posture();
        if locked_now
            || offline_now
            || prof_now == SecurityProfile::LocalOnly
            || sgen_now != sgen
            || epoch_now != epoch
        {
            slot.teardown_hard("Posture changed during sidecar spawn");
            return Err(CustodyBridgeError::PostureBlocked(
                "Session posture changed during custody sidecar startup.".into(),
            ));
        }
        if tor_online && !tor_now {
            slot.clear_cached_tor();
            slot.teardown_hard("Tor dropped during sidecar spawn");
            return Err(CustodyBridgeError::TorRequired(
                "Private Funds Tor circuit dropped during sidecar startup.".into(),
            ));
        }

        ensure_custody_watchdog(self, &slot);
        Ok(spawned)
    }

    fn call_wallet_op_with_id(
        &self,
        op: &str,
        fields: Map<String, Value>,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let mut request = Value::Object(fields);
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakWallet, require_live_tor)
            .inspect_err(|_| wipe_json_strings(&mut request))?;
        request["op"] = Value::String(op.to_owned());
        sidecar.call_request(op, request, None, timeout)
    }

    fn call_wallet_op(
        &self,
        op: &str,
        fields: Map<String, Value>,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_wallet_op_with_id(op, fields, require_live_tor, timeout)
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
        let slot = custody_slot_for_service(self);
        let wallet_id = slot
            .zcash_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|z| z.wallet_id.clone()))
            .unwrap_or_else(|| "default".into());
        let sgen = self
            .inner
            .lock()
            .expect("service lock")
            .meta
            .service_generation;
        let op_id = Uuid::new_v4().to_string();
        let mut req = json!({
            "schemaVersion": 1,
            "opId": op_id,
            "walletId": wallet_id,
            "network": "testnet",
            "sessionGeneration": sgen,
            "op": op,
        });
        req["params"] = params;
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

    /// Queries `cloak-wallet`'s `hardwareDevices` RPC off the UI thread and evaluates every
    /// discovered device against `cloak_core::hardware_policy` (USB-only, EOL Nano S blocked).
    pub fn scan_hardware_devices(
        &self,
        account_index: u32,
    ) -> Result<HardwareScanReport, ServiceError> {
        let mut fields = Map::new();
        fields.insert("accountIndex".into(), json!(account_index));
        match self.call_wallet_op("hardwareDevices", fields, false, DEFAULT_RPC_TIMEOUT) {
            Ok(val) => {
                let raw_devices = val
                    .get("devices")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut devices = Vec::with_capacity(raw_devices.len());
                for item in raw_devices {
                    let device_id = item
                        .get("deviceId")
                        .and_then(Value::as_str)
                        .unwrap_or("usb-device")
                        .to_owned();
                    let vendor = item
                        .get("vendor")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_owned();
                    let model = item
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_owned();
                    let transport = item
                        .get("transport")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_owned();
                    let firmware_version = item
                        .get("firmwareVersion")
                        .and_then(Value::as_str)
                        .unwrap_or("unverified")
                        .to_owned();
                    let app_version = item
                        .get("appVersion")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let sidecar_allowed = item
                        .get("versionAllowed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let sidecar_block = item
                        .get("blockReason")
                        .and_then(Value::as_str)
                        .map(str::to_owned);

                    // Independent host-side hardware policy verification.
                    let host_policy = HardwareVendor::from_str_strict(&vendor)
                        .ok_or_else(|| format!("Unsupported hardware vendor '{vendor}'."))
                        .and_then(|v| {
                            let canonical_model = match (
                                v,
                                model
                                    .trim()
                                    .to_ascii_lowercase()
                                    .replace(['-', ' '], "_")
                                    .as_str(),
                            ) {
                                (HardwareVendor::Trezor, "one") => "trezor_one".to_owned(),
                                (HardwareVendor::Trezor, "model_t" | "t") => {
                                    "trezor_model_t".to_owned()
                                }
                                (HardwareVendor::Trezor, "safe_3") => "trezor_safe_3".to_owned(),
                                (HardwareVendor::Trezor, "safe_5") => "trezor_safe_5".to_owned(),
                                (_, other) => other.to_owned(),
                            };
                            evaluate_hardware_policy(
                                v,
                                &canonical_model,
                                HardwareTransport::parse_loose(&transport),
                                Some(&firmware_version),
                                app_version.as_deref(),
                            )
                            .map_err(|e| e.to_string())
                        });
                    let (version_allowed, block_reason) = match host_policy {
                        Ok(()) if sidecar_allowed => (true, None),
                        Ok(()) => (
                            false,
                            sidecar_block
                                .or_else(|| Some("Device blocked by sidecar policy.".into())),
                        ),
                        Err(reason) => (false, sidecar_block.or(Some(reason))),
                    };
                    devices.push(LiveHardwareDevice {
                        device_id,
                        vendor,
                        model,
                        transport,
                        firmware_version,
                        app_version,
                        version_allowed,
                        block_reason,
                    });
                }
                let challenge_message = val
                    .get("challengeMessage")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| hardware_challenge_message(account_index));
                let derivation_path = val
                    .get("derivationPath")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| hardware_derivation_path(account_index));
                let status_message = if devices.is_empty() {
                    "No USB hardware wallet detected. Connect a Ledger or Trezor over USB cable and unlock the Ethereum app."
                        .into()
                } else {
                    let allowed_cnt = devices.iter().filter(|d| d.version_allowed).count();
                    format!(
                        "Detected {} USB device(s) ({allowed_cnt} verified allowed).",
                        devices.len()
                    )
                };
                Ok(HardwareScanReport {
                    sidecar_staged: true,
                    usb_only: val.get("usbOnly").and_then(Value::as_bool).unwrap_or(true),
                    bluetooth_blocked: val
                        .get("bluetoothBlocked")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    challenge_message,
                    derivation_path,
                    devices,
                    status_message,
                })
            }
            Err(CustodyBridgeError::NotStaged { detail, .. }) => Ok(HardwareScanReport {
                sidecar_staged: false,
                usb_only: true,
                bluetooth_blocked: true,
                challenge_message: hardware_challenge_message(account_index),
                derivation_path: hardware_derivation_path(account_index),
                devices: Vec::new(),
                status_message: format!("Custody sidecar not staged — {detail}"),
            }),
            Err(err) => Err(err.into_service_error()),
        }
    }

    fn wallet_preview_op(
        &self,
        op: &'static str,
        chain: Option<u64>,
        expected_session: Option<Uuid>,
        fields: Value,
    ) -> Result<(Value, OpenedWalletSession), ServiceError> {
        let slot = custody_slot_for_service(self);
        let session = || {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked {
                return Err(ServiceError::Locked("Private Funds".into()));
            }
            if g.fixture_mode
                || !g.meta.tor_available
                || g.meta.offline_session_enforced
                || wire_to_profile(&g.meta.security_profile) == SecurityProfile::LocalOnly
            {
                return Err(ServiceError::ExecutionBlocked(
                    "Connect Private Funds through Tor.".into(),
                ));
            }
            let version = (g.meta.service_generation, g.meta.policy_epoch);
            drop(g);
            let opened = slot
                .wallet_opened
                .lock()
                .ok()
                .and_then(|w| w.clone())
                .filter(|w| chain.is_none_or(|id| id == w.chain_id))
                .filter(|w| expected_session.is_none_or(|id| id == w.session))
                .ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "Open the wallet on the selected network.".into(),
                    )
                })?;
            Ok((version, opened))
        };
        let (version, wallet) = session()?;
        let Value::Object(fields) = fields else {
            return Err(ServiceError::Worker("Invalid wallet request.".into()));
        };
        let (reply, instance) = self
            .call_wallet_op_with_id(op, fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        let (current, opened) = session()?;
        if version != current
            || instance != wallet.instance_id
            || wallet != opened
            || reply["routedViaTor"] == false
        {
            return Err(ServiceError::ExecutionBlocked(
                "Wallet connection changed. Refresh and try again.".into(),
            ));
        }
        Ok((reply, wallet))
    }

    pub fn prepare_privacy_pool(
        &self,
        mut req: PrivateClearSignRequest,
        session: Uuid,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        let invalid = || {
            ServiceError::ExecutionBlocked(
                "Wallet or quote details changed. Prepare a fresh review.".into(),
            )
        };
        let kind = match req.operation_kind.as_str() {
            "ppv2.deposit" => "deposit",
            "ppv2.relayed_withdraw" => "relayed_withdraw",
            "ppv2.private_transfer" => "private_transfer",
            "ppv2.ragequit" | "ppv2.ragequit_public_exit" => "ragequit_public_exit",
            _ => return Err(invalid()),
        };
        let (amount, asset) = req.amount_display.split_once(' ').ok_or_else(invalid)?;
        let recipient = matches!(kind, "relayed_withdraw" | "private_transfer")
            .then_some(req.target_address.as_str());
        let (reply, wallet) = self.wallet_preview_op(
            "privacyPoolsPrepare", Some(req.chain_id), Some(session),
            json!({"kind": kind, "assetSymbol": asset, "amountDecimal": amount, "recipient": recipient}),
        )?;
        let mut pool: PreparedPrivacyPoolsPlan = decode_wallet_view(&reply)?;
        if wallet.public_address.is_none()
            || req.rail != PrivateFundsRailId::PrivacyPoolsV2
            || pool.chain_id != req.chain_id
            || pool.kind != kind
            || pool.asset_symbol != asset
            || req.token_symbol.as_deref() != Some(asset)
            || pool.amount_decimal != amount
            || pool.recipient.as_deref() != recipient
            || pool.op_id.trim().is_empty()
            || pool.plan_sha256.len() != 64
            || !pool.plan_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || pool.requires_ragequit_ack != (kind == "ragequit_public_exit")
            || pool.expires_at_unix <= Utc::now().timestamp()
        {
            return Err(invalid());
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
            self.wallet_preview_op(op, Some(chain), Some(session), json!({"opId": op_id}))?;
        if op_id.is_some() && state["perTxTorIsolated"] != true {
            return Err(ServiceError::ExecutionBlocked(
                "Refresh the wallet connection.".into(),
            ));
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
            return Err(ServiceError::Worker(
                "Couldn’t verify the selected pool over Tor. Sync again.".into(),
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
            _ => {
                return Err(ServiceError::ExecutionBlocked(
                    "Choose a supported AI provider.".into(),
                ));
            }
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
        let address = preview
            .fresh_ephemeral_address
            .as_deref()
            .unwrap_or_default();
        if !wallet.is_separate_address(address)
            || request
                .recipient_address
                .as_deref()
                .is_some_and(|dest| dest.eq_ignore_ascii_case(address))
        {
            return Err(ServiceError::Worker(
                "Couldn’t verify the one-time address. Request a new quote.".into(),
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
        let mut indices = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for v in &mut vaults {
            if !indices.insert(v.address_index)
                || !addresses.insert(v.ephemeral_address.trim().to_ascii_lowercase())
                || !wallet.is_separate_address(&v.ephemeral_address)
                || v.polled_chain_id.is_some_and(|id| id != wallet.chain_id)
            {
                return Err(ServiceError::Worker(
                    "Couldn’t verify the wallet’s one-time addresses. Refresh vaults.".into(),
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
            return Err(ServiceError::ExecutionBlocked(
                "Refresh vaults to start a preview.".into(),
            ));
        }
        let vault = self
            .ephemeral_vaults()?
            .into_iter()
            .find(|v| v.address_index == address_index && v.sweep_request_id == Some(request_id))
            .ok_or_else(|| {
                ServiceError::ExecutionBlocked(
                    "Vault or balance changed. Refresh vaults before previewing.".into(),
                )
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
            return Err(ServiceError::Worker(
                "Pool data unavailable. Refresh the wallet and try again.".into(),
            ));
        }
        // Match the engine's token priority and ETH dust reserve. This is not a gas quote.
        let (symbol, amount_decimal) = if !parse_checked_decimal(&vault.live_usdc_decimal, 6)?
            .is_zero()
        {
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
                .ok_or_else(|| {
                    ServiceError::ExecutionBlocked("No ETH remains after the gas reserve.".into())
                })?;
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
        let mut fields = Map::new();
        let owner = owner.map(str::trim).filter(|s| !s.is_empty());
        if let Some(addr) = owner {
            let checked = parse_eip55_or_hex_address(addr)
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            fields.insert("owner".into(), json!(eip55_checksum(&checked)));
        }
        if !targets.is_empty() {
            let mut encoded_targets = Vec::with_capacity(targets.len());
            for t in targets {
                let tok = parse_eip55_or_hex_address(&t.token)
                    .map_err(|e| ServiceError::ExecutionBlocked(format!("Token address: {e}")))?;
                let sp = parse_eip55_or_hex_address(&t.spender)
                    .map_err(|e| ServiceError::ExecutionBlocked(format!("Spender address: {e}")))?;
                if tok == [0u8; 20] || sp == [0u8; 20] {
                    return Err(ServiceError::ExecutionBlocked(
                        "Custom allowance scan requires non-zero token and spender addresses."
                            .into(),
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
            fields.insert("targets".into(), Value::Array(encoded_targets));
        }
        let profile = {
            let g = self.inner.lock().expect("service lock");
            g.meta.security_profile.clone()
        };
        fields.insert("securityProfile".into(), json!(profile));
        let val = self
            .call_wallet_op("allowanceScan", fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        let chain_id = val
            .get("chainId")
            .and_then(Value::as_u64)
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                ServiceError::Worker(
                    "Allowance scan response omitted a valid numeric chainId.".into(),
                )
            })?;
        if chain_id != 31_337 && val.get("routedViaTor").and_then(Value::as_bool) != Some(true) {
            return Err(ServiceError::Worker(
                "Refused allowance scan response that was not routed over Private Funds Tor."
                    .into(),
            ));
        }
        // Default USDC scan only covers the 5 supported USDC chains; custom targets work on any chain.
        if targets.is_empty() && !matches!(chain_id, 1 | 137 | 8_453 | 42_161 | 11_155_111) {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Default USDC scans are unavailable on chain {chain_id}. Add a custom token + spender pair to scan on this chain."
            )));
        }
        let wallet = val.get("owner").and_then(Value::as_str).unwrap_or_default();
        if !is_valid_evm_address(wallet) || owner.is_some_and(|a| !wallet.eq_ignore_ascii_case(a)) {
            return Err(ServiceError::Worker(
                "Allowance scan returned an unexpected wallet.".into(),
            ));
        }
        let raw_list = val
            .get("allowances")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ServiceError::Worker("Allowance scan returned no results list.".into())
            })?;
        let mut out = Vec::with_capacity(raw_list.len());
        for item in raw_list {
            let token_address = item
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let spender_address = item
                .get("spender")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !is_valid_evm_address(&token_address) || !is_valid_evm_address(&spender_address) {
                return Err(ServiceError::Worker(
                    "Invalid address in allowance scan.".into(),
                ));
            }
            let token_symbol = item
                .get("tokenSymbol")
                .and_then(Value::as_str)
                .unwrap_or("ERC20")
                .to_owned();
            let token_decimals = item
                .get("tokenDecimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let spender_label = item
                .get("spenderLabel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&spender_address)
                .to_owned();
            let allowance_raw = item
                .get("allowanceRaw")
                .and_then(Value::as_str)
                .unwrap_or("0")
                .to_owned();
            let is_unlimited = item
                .get("isUnlimited")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let amount_display = item
                .get("allowanceFormatted")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{allowance_raw} {token_symbol}"));
            let is_zero =
                U256::from_ascii_digits(allowance_raw.trim()).is_ok_and(|u| u == U256::ZERO);
            let state = if is_unlimited {
                AllowanceBadgeState::UnlimitedRisk
            } else if is_zero {
                AllowanceBadgeState::RevokedVerified
            } else {
                AllowanceBadgeState::BoundedActive
            };
            out.push(LiveAllowanceEntry {
                id: format!("{chain_id}:{wallet}:{token_address}:{spender_address}")
                    .to_ascii_lowercase(),
                chain_id,
                token_symbol,
                token_decimals,
                token_address,
                spender_label,
                spender_address,
                allowance_raw,
                amount_display,
                state,
            });
        }
        Ok(out)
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
        let val = self
            .call_wallet_op("safeState", fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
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
        let val = self
            .call_wallet_op("defiReadState", fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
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
        let val = self
            .call_wallet_op("defiBuildPlan", fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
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
        let (normalized, local_hash) =
            validate_ens_name_and_hash(name).map_err(ServiceError::ExecutionBlocked)?;
        let mut fields = Map::new();
        fields.insert("name".into(), json!(normalized));
        let val = self
            .call_wallet_op("resolveEns", fields, true, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        let routed_via_isolated_tor = val
            .get("routedViaIsolatedTor")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !routed_via_isolated_tor {
            return Err(ServiceError::Worker(
                "Refused ENS resolution response that was not routed over isolated Tor.".into(),
            ));
        }
        if let Some(returned_hash) = val.get("namehash").and_then(Value::as_str)
            && !returned_hash.eq_ignore_ascii_case(&local_hash)
        {
            return Err(ServiceError::Worker(
                "Refused ENS resolution response whose namehash did not match the requested name."
                    .into(),
            ));
        }
        let address = val
            .get("address")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| {
                let bytes = parse_eip55_or_hex_address(raw).map_err(|e| {
                    ServiceError::Worker(format!("Invalid ENS address returned: {e}"))
                })?;
                if bytes == [0u8; 20] {
                    return Err(ServiceError::Worker(
                        "Refused ENS resolution returning the zero address.".into(),
                    ));
                }
                Ok(eip55_checksum(&bytes))
            })
            .transpose()?;
        Ok(EnsResolutionResult {
            name: val
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&normalized)
                .to_owned(),
            namehash: val
                .get("namehash")
                .and_then(Value::as_str)
                .unwrap_or(&local_hash)
                .to_owned(),
            resolver: val
                .get("resolver")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            address,
            stealth_meta_address: val
                .get("stealthMetaAddress")
                .and_then(Value::as_str)
                .map(str::to_owned),
            routed_via_isolated_tor,
            ccip_used: val
                .get("ccipUsed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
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
        let mut val = self
            .call_wallet_op(op, Map::new(), false, DEFAULT_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        let extracted = val
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        wipe_json_strings(&mut val);
        let secret = extracted.ok_or_else(|| ServiceError::Worker(empty_err.into()))?;
        self.record_custody_success(action, audit_msg);
        Ok(secret)
    }

    fn open_verified_credential_store(&self) -> Result<EncryptedCredentialStore, ServiceError> {
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        reject_symlink_path(&cred_path)
            .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe vault store: {e}")))?;
        EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
            .map_err(|e| ServiceError::Worker(e.to_string()))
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

        let mut fields = Map::new();
        fields.insert("secret".into(), json!({ "phrase": &*clean }));
        fields.insert("network".into(), json!({ "chainID": chain_id, "rpc": rpc }));
        fields.insert("stateDirectory".into(), json!(state_dir));
        *slot.wallet_opened.lock().expect("wallet session") = None;
        let (val, instance_id) = self
            .call_wallet_op_with_id("open", fields, true, BROADCAST_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        drop(clean);
        let wallet_id = val
            .get("walletID")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ServiceError::Worker("Missing wallet identity.".into()))?
            .to_owned();
        let private_address = val
            .get("privateAddress")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let public_address = val
            .get("publicAddress")
            .and_then(Value::as_str)
            .map(str::to_owned);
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
        let wallet_id = val
            .get("walletId")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned();
        let unified_address = val
            .get("unifiedAddress")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if is_blocked_zcash_address(&unified_address) {
            return Err(ServiceError::Worker(bad_addr_err.into()));
        }
        let bday = val
            .get("birthdayHeight")
            .and_then(Value::as_u64)
            .unwrap_or(fallback_bday);
        let pending_txids: Vec<String> = val
            .get("pendingTxids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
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
        let (mut val, instance_id) = self
            .call_zcash_op_with_id(
                "CreateWallet",
                json!({ "dbKeyHex": &*db_key, "endpoint": Value::Null }),
                false,
                DEFAULT_RPC_TIMEOUT,
            )
            .map_err(CustodyBridgeError::into_service_error)?;
        drop(db_key);
        let mut mnemonic24 = ZeroizingText::new(
            val.get("mnemonic24")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        );
        if mnemonic24.split_whitespace().count() != 24 {
            wipe_json_strings(&mut val);
            return Err(ServiceError::Worker(
                "Zcash sidecar did not return a valid 24-word recovery phrase.".into(),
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
        let (val, instance_id) = self
            .call_zcash_op_with_id(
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
            )
            .map_err(CustodyBridgeError::into_service_error)?;
        drop(clean);
        drop(db_key);
        let network = val
            .get("network")
            .and_then(Value::as_str)
            .unwrap_or("testnet")
            .to_owned();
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
            return Err(ServiceError::ExecutionBlocked(format!(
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
            .map_err(|e| ServiceError::Worker(format!("Could not prepare backups dir: {e}")))?;
        let stamp = Utc::now().format("%Y-%m-%d-%H%M%S");
        let suffix = unique_backup_suffix();
        Ok(backups_dir.join(format!("{prefix}-{stamp}-{suffix}.{ext}")))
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
        let store = self.open_verified_credential_store()?;
        let dest =
            Self::prepare_backup_dest(&self.data_dir(), "Regents-Cloak-Wallets", "cloakvault")?;
        let summary = store
            .export_cloakvault(passphrase, &dest)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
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
            return Err(ServiceError::ExecutionBlocked(
                "Enter the backup passphrase to decrypt .cloakvault.".into(),
            ));
        }
        reject_symlink_path(source_path).map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Refused unsafe backup path: {e}"))
        })?;
        self.authorize_recovery(presence, ".cloakvault backup restore")?;
        let bytes = EncryptedCredentialStore::read_cloakvault(source_path)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
        let mut store = self.open_verified_credential_store()?;
        let imported = store
            .import_cloakvault_bytes(&bytes, passphrase)
            .map_err(|e| ServiceError::Worker(e.to_string()))?;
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
        let val = self
            .call_zcash_op(
                "ExportRecovery",
                json!({ "passphrase": passphrase }),
                false,
                DEFAULT_RPC_TIMEOUT,
            )
            .map_err(CustodyBridgeError::into_service_error)?;
        let bytes = serde_json::to_vec_pretty(&val)
            .map_err(|e| ServiceError::Worker(format!("Encode Zcash backup: {e}")))?;
        let dest =
            Self::prepare_backup_dest(&self.data_dir(), "Regents-Cloak-Zcash", "cloakzcash")?;
        write_owner_only_atomically(&dest, &bytes)
            .map_err(|e| ServiceError::Worker(format!("Write Zcash backup: {e}")))?;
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

    /// Side-effect-free runtime status probe across all 11 Private Funds rails.
    /// Runs off the UI thread and strictly distinguishes live synced custody from unattached sidecars.
    pub fn probe_all_private_rails_status(&self) -> AllRailsRuntimeStatus {
        let data_dir = self.data_dir();
        let slot = custody_slot_for_service(self);
        let (locked, offline, profile) = {
            let g = self.inner.lock().expect("service lock");
            (
                g.meta.locked,
                g.meta.offline_session_enforced,
                wire_to_profile(&g.meta.security_profile),
            )
        };
        let wallet_st = self.custody_sidecar_status(CustodySidecarKind::CloakWallet);
        let zcash_st = self.custody_sidecar_status(CustodySidecarKind::CloakZcashWallet);
        let can_probe_tor = !locked && !offline && profile != SecurityProfile::LocalOnly;
        let tor_ep = if can_probe_tor {
            slot.cached_tor_endpoint
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .or_else(|| probe_private_funds_tor_socks(&data_dir))
        } else {
            None
        };

        let wallet_run_id = slot
            .running(CustodySidecarKind::CloakWallet)
            .map(|s| s.instance_id);
        let zcash_run_id = slot
            .running(CustodySidecarKind::CloakZcashWallet)
            .map(|s| s.instance_id);
        let wallet_opened = wallet_run_id.and_then(|rid| {
            slot.wallet_opened
                .lock()
                .ok()
                .and_then(|g| g.as_ref().filter(|o| o.instance_id == rid).cloned())
        });
        let zcash_opened = zcash_run_id.and_then(|rid| {
            slot.zcash_opened
                .lock()
                .ok()
                .and_then(|g| g.as_ref().filter(|o| o.instance_id == rid).cloned())
        });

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
        let gnosis_subs: &[&str] = &["gnosis-vpn", "binaries", ""];
        let gnosis_bins_ok = [
            ("CLOAK_GNOSIS_VPN_CTL_BIN", "gnosis_vpn-ctl"),
            ("CLOAK_GNOSIS_VPN_ROOT_BIN", "gnosis_vpn-root"),
            ("CLOAK_GNOSIS_VPN_WORKER_BIN", "gnosis_vpn-worker"),
        ]
        .iter()
        .all(|(env, stem)| sidecar_ok(env, stem, gnosis_subs));
        let gnosis_daemon_running = probe_gnosis_vpn_daemon_socket(&data_dir);

        let seal_bkp_ok = ["seal-sepolia-dev", "seal-sepolia", "seal", ""]
            .iter()
            .flat_map(|sub| {
                let d = if sub.is_empty() {
                    data_dir.clone()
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
                    && verify_backup_file(&p.to_string_lossy()).is_ok_and(|rec| {
                        u32::from_str_radix(&rec.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0)
                    })
            });

        let tacit_prover_ok = sidecar_ok(
            "CLOAK_TACIT_PROVER_BIN",
            "tacit-prover",
            &["tacit", "binaries", ""],
        );
        let aztec_helper_ok = sidecar_ok(
            "CLOAK_AZTEC_HELPER_BIN",
            "cloak-aztec-helper",
            &["packs/anon_funds_aztec", "binaries", ""],
        );

        let sidecar_conn = |connected: bool, staged: bool| {
            if connected {
                RailConnectionState::ConnectedSynced
            } else if staged {
                RailConnectionState::StagedDisconnected
            } else {
                RailConnectionState::NotConnected
            }
        };
        let evm_conn = match wallet_opened.as_ref().filter(|_| wallet_st.running) {
            Some(w) if w.synced_block > 0 => RailConnectionState::ConnectedSynced,
            Some(_) => RailConnectionState::ConnectedAwaitingSync,
            None => sidecar_conn(false, wallet_st.staged),
        };
        let zcash_synced = zcash_opened
            .as_ref()
            .filter(|z| zcash_st.running && z.tip_height > 0 && z.synced_height == z.tip_height);

        let wallet_bal = wallet_opened
            .as_ref()
            .filter(|w| w.synced_block > 0)
            .map(|w| {
                let detail = w
                    .balance_summary
                    .as_ref()
                    .or(w.public_address.as_ref())
                    .unwrap_or(&w.private_address);
                format!("Chain {} · Block {} · {detail}", w.chain_id, w.synced_block)
            });
        let rail_row = |rail, connection, detail: String, balance_summary| RailRuntimeStatus {
            rail,
            connection,
            detail,
            balance_summary,
        };
        let staged_rail = |rail, ok: bool, yes: &str, no: &str| {
            rail_row(
                rail,
                sidecar_conn(false, ok),
                if ok { yes } else { no }.into(),
                None,
            )
        };
        let zama_detail = if zama_valid {
            format!("Verified Sepolia wrapper in local journal ({zama_interrupted} pending).")
        } else {
            "Sidecar / daemon not connected (Sepolia wrapper unverified).".into()
        };
        let gnosis_detail = if gnosis_daemon_running {
            "gnosis_vpn-ctl daemon socket responsive."
        } else if gnosis_bins_ok {
            "gnosis_vpn binaries present; daemon offline."
        } else {
            "Sidecar / daemon not connected (gnosis_vpn binaries not staged)."
        };
        let zcash_bal = zcash_synced.map(|z| {
            format!(
                "{} zats · height {}/{}",
                z.spendable_zatoshis, z.synced_height, z.tip_height
            )
        });
        let rails = vec![
            rail_row(
                PrivateFundsRailId::PrivacyPoolsV2,
                evm_conn,
                wallet_st.detail.clone(),
                None,
            ),
            rail_row(
                PrivateFundsRailId::Railgun,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal.clone(),
            ),
            rail_row(
                PrivateFundsRailId::Zcash,
                if zcash_st.running && zcash_opened.is_some() && zcash_synced.is_none() {
                    RailConnectionState::ConnectedAwaitingSync
                } else {
                    sidecar_conn(zcash_synced.is_some(), zcash_st.staged)
                },
                zcash_st.detail.clone(),
                zcash_bal,
            ),
            rail_row(
                PrivateFundsRailId::PqaiEthereum,
                sidecar_conn(false, wallet_st.staged),
                "Offline hegota-devnet-0 structural policy ready (Mainnet locked off).".into(),
                None,
            ),
            staged_rail(
                PrivateFundsRailId::Tacit,
                tacit_prover_ok,
                "tacit-prover binary staged on disk.",
                "Sidecar / daemon not connected (tacit-prover not staged).",
            ),
            staged_rail(
                PrivateFundsRailId::Seal,
                seal_bkp_ok,
                "Encrypted 0600 SEAL backup present; verify pinned seal-cli before live quote.",
                "Sidecar / daemon not connected (pinned seal-cli and 0600 backup required).",
            ),
            staged_rail(
                PrivateFundsRailId::Aztec,
                aztec_helper_ok,
                "cloak-aztec-helper staged on disk (preview only).",
                "Sidecar / daemon not connected (cloak-aztec-helper not staged).",
            ),
            rail_row(
                PrivateFundsRailId::Zama,
                sidecar_conn(
                    zama_valid && evm_conn == RailConnectionState::ConnectedSynced,
                    zama_valid,
                ),
                zama_detail,
                None,
            ),
            rail_row(
                PrivateFundsRailId::Monerium,
                RailConnectionState::NotConnected,
                "Sidecar / daemon not connected (OAuth PKCE + SIWE session inactive).".into(),
                None,
            ),
            rail_row(
                PrivateFundsRailId::GnosisVpn,
                sidecar_conn(gnosis_daemon_running, gnosis_bins_ok),
                gnosis_detail.into(),
                None,
            ),
            rail_row(
                PrivateFundsRailId::NativeSignerDefi,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal,
            ),
        ];

        AllRailsRuntimeStatus {
            wallet_session: wallet_opened.as_ref().map(|w| w.session),
            wallet_sidecar: Some(wallet_st),
            zcash_sidecar: Some(zcash_st),
            tor_endpoint: tor_ep,
            wallet_opened_address: wallet_opened
                .as_ref()
                .and_then(|w| w.public_address.clone()),
            wallet_private_address: wallet_opened.as_ref().map(|w| w.private_address.clone()),
            wallet_chain_id: wallet_opened.as_ref().map(|w| w.chain_id),
            wallet_synced_block: wallet_opened.as_ref().map_or(0, |w| w.synced_block),
            zcash_unified_address: zcash_opened.as_ref().map(|z| z.unified_address.clone()),
            zcash_spendable_zatoshis: zcash_opened.as_ref().map_or(0, |z| z.spendable_zatoshis),
            zcash_synced_height: zcash_opened.as_ref().map_or(0, |z| z.synced_height),
            zcash_tip_height: zcash_opened.as_ref().map_or(0, |z| z.tip_height),
            zcash_pending_txids: zcash_opened
                .as_ref()
                .map(|z| z.pending_txids.clone())
                .unwrap_or_default(),
            zama_wrapper_valid: zama_valid,
            zama_interrupted_count: zama_interrupted,
            gnosis_binaries_verified: gnosis_bins_ok,
            gnosis_daemon_running,
            rails,
        }
    }

    pub fn list_clear_sign_outcomes(&self) -> Vec<crate::ledger::ClearSignActivityRecord> {
        self.inner
            .lock()
            .expect("service lock")
            .ledger
            .list_clear_sign_outcomes(64)
            .unwrap_or_default()
    }

    pub fn record_clear_sign_outcome(
        &self,
        rec: &crate::ledger::ClearSignActivityRecord,
    ) -> Result<(), ServiceError> {
        self.inner
            .lock()
            .expect("service lock")
            .ledger
            .upsert_clear_sign_outcome(rec)?;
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
        let rec = crate::ledger::ClearSignActivityRecord {
            attempt_id: outcome.attempt_id.clone(),
            proposal_id: outcome.proposal_id.clone(),
            rail_key: format!("{:?}", plan.rail),
            headline: plan.headline.clone(),
            detail: format!("{tx_tag} · Chain {} · {label}", plan.chain_id),
            amount_display: plan.amount_display.clone(),
            outcome: typed,
            tx_hash: outcome.tx_hash.clone(),
            updated_at: Utc::now().to_rfc3339(),
        };
        self.record_clear_sign_outcome(&rec)
    }

    /// Record the attempt before sending. Once sent, retain the wallet's outcome even if the dialog closed.
    fn broadcast_wallet_op_durable(
        &self,
        plan: &PrivateClearSignPlan,
        ids: (&str, &str),
        rpc_op: &str,
        mut fields: Map<String, Value>,
        pool_sidecar: Option<&SupervisedSidecar>,
        hardware_packets_hex: Vec<String>,
    ) -> Result<LiveClearSignDispatchOutcome, ServiceError> {
        let (proposal_id, attempt_id) = ids;
        fields.insert("attemptId".into(), json!(attempt_id));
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
        let result = if let Some(sidecar) = pool_sidecar {
            fields.insert("op".into(), json!(rpc_op));
            sidecar
                .call_request(rpc_op, Value::Object(fields), None, BROADCAST_RPC_TIMEOUT)
                .map(|(reply, _)| reply)
        } else {
            self.call_wallet_op(rpc_op, fields, true, BROADCAST_RPC_TIMEOUT)
        }
        .and_then(|resp| Self::apply_broadcast_reply(&mut outcome, plan, &resp));
        if let Err(err) = result {
            if !revoke && pool_sidecar.is_none() {
                outcome.stage = "outcome_unknown".into();
                let _ = self.persist_clear_sign_dispatch_outcome(plan, &outcome);
                return Err(err.into_service_error());
            }
            // A lost reply must still leave a visible recovery path.
            let refused = match &err {
                CustodyBridgeError::NotStaged { .. }
                | CustodyBridgeError::IntegrityFailed(_)
                | CustodyBridgeError::TorRequired(_)
                | CustodyBridgeError::PostureBlocked(_) => true,
                CustodyBridgeError::SidecarRejected { code, message } => {
                    is_definitive_pre_broadcast_code(code, message)
                }
                _ => false,
            };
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
        let mut fields = Map::new();
        let hw_packets = match self.maybe_sign_with_hardware(
            plan,
            ids,
            hw.0,
            hw.1,
            &binding_val,
            (Some(&tx_val), None),
        )? {
            HardwareSignStep::ProceedSoftware => Vec::new(),
            HardwareSignStep::ProceedHardware {
                signature_hex,
                signer_address,
                packets_hex,
            } => {
                fields.insert("hardwareSignatureHex".into(), json!(signature_hex));
                fields.insert("hardwareSignerAddress".into(), json!(signer_address));
                packets_hex
            }
            HardwareSignStep::AwaitingSignature(outcome) => return Ok(outcome),
        };
        fields.insert("tx".into(), tx_val);
        fields.insert("binding".into(), binding_val);
        fields.insert("allowMainnet".into(), json!(plan.is_mainnet));
        fields.insert("riskAcknowledged".into(), json!(true));
        fields.insert("securityProfile".into(), json!(sec_profile));
        self.broadcast_wallet_op_durable(plan, ids, rpc_op, fields, None, hw_packets)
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
        let stale = || {
            ServiceError::ExecutionBlocked("Wallet or plan changed. Prepare a fresh review.".into())
        };
        if op.starts_with("ppv2.")
            || pool.is_some()
            || plan.rail == PrivateFundsRailId::PrivacyPoolsV2
        {
            let pool = pool.ok_or_else(stale)?;
            let (_, digest) = pool.binding.as_ref().ok_or_else(stale)?;
            if pool.expires_at_unix <= Utc::now().timestamp() {
                return Err(ServiceError::ExecutionBlocked(
                    "Quote expired. Prepare a fresh review.".into(),
                ));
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
        }
        let (sec_profile, live_policy) = {
            let g = self.inner.lock().expect("service lock");
            (
                g.meta.security_profile.clone(),
                build_policy_snapshot(&g.meta)?,
            )
        };
        let proposal_id =
            crate::ledger::clear_sign_proposal_id(plan.revision, &plan.plan_jcs_sha256);
        let attempt_id = format!(
            "att-pf-r{}-{}",
            plan.revision,
            uuid::Uuid::new_v4().simple()
        );
        let expected_dest_prefix = format!("eip155:{}:", plan.chain_id);
        let Some(bound_addr) = plan
            .approval_binding
            .destination
            .strip_prefix(&expected_dest_prefix)
        else {
            return Err(ServiceError::ApprovalRevalidation(
                "Approval binding destination chain ID mismatches plan.".into(),
            ));
        };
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
            let decoded = plan.decoded_call.as_ref().ok_or_else(|| {
                ServiceError::ExecutionBlocked("Missing decoded ERC-20 revoke intent.".into())
            })?;
            let spender = decoded.counterparty.as_deref().ok_or_else(|| {
                ServiceError::ExecutionBlocked(
                    "Missing spender address for allowance revoke.".into(),
                )
            })?;
            let mut build_fields = Map::new();
            build_fields.insert("chainId".into(), json!(plan.chain_id));
            build_fields.insert("token".into(), json!(plan.target_display));
            build_fields.insert("spender".into(), json!(spender));
            build_fields.insert("populateLiveParams".into(), json!(true));
            build_fields.insert("simulate".into(), json!(true));
            build_fields.insert("securityProfile".into(), json!(sec_profile));
            let built = self
                .call_wallet_op(
                    "allowanceRevokeBuild",
                    build_fields,
                    true,
                    DEFAULT_RPC_TIMEOUT,
                )
                .map_err(CustodyBridgeError::into_service_error)?;
            let tx_val = built
                .get("tx")
                .cloned()
                .ok_or_else(|| ServiceError::Worker("Sidecar revoke build missing tx.".into()))?;
            let binding_val = built
                .get("preview")
                .and_then(|p| p.get("binding"))
                .cloned()
                .ok_or_else(|| {
                    ServiceError::Worker("Sidecar revoke build missing review binding.".into())
                })?;

            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "allowanceRevokeBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                (tx_val, binding_val),
            )
        } else if op == "safe.v141.execTransaction" {
            let safe_tx = plan.safe_tx.as_ref().ok_or_else(|| {
                ServiceError::ExecutionBlocked(
                    "Missing Safe v1.4.1 transaction payload for live execution.".into(),
                )
            })?;
            if safe_tx.chain_id != plan.chain_id {
                return Err(ServiceError::ExecutionBlocked(
                    "Safe transaction chain ID mismatches plan.".into(),
                ));
            }
            let safe_tx_val = serde_json::to_value(safe_tx)
                .map_err(|e| ServiceError::ExecutionBlocked(format!("Encode Safe tx: {e}")))?;
            let mut prev_fields = Map::new();
            prev_fields.insert("safeTx".into(), safe_tx_val.clone());
            let preview = self
                .call_wallet_op("safeTxPreview", prev_fields, false, DEFAULT_RPC_TIMEOUT)
                .map_err(CustodyBridgeError::into_service_error)?;
            if let (Some(sh), Some(got_hash)) = (
                plan.safe_hashes.as_ref(),
                preview.get("safeTxHashHex").and_then(Value::as_str),
            ) && !got_hash.eq_ignore_ascii_case(&sh.safe_tx_hash_hex)
            {
                return Err(ServiceError::ExecutionBlocked(
                    "Sidecar Safe EIP-712 hash mismatched locally verified clear-sign hash.".into(),
                ));
            }
            let binding_val = preview.get("binding").cloned().ok_or_else(|| {
                ServiceError::Worker("Sidecar safeTxPreview missing review binding.".into())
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
                let hash_hex = preview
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
            let mut safe_fields = Map::new();
            safe_fields.insert("safeTx".into(), safe_tx_val);
            safe_fields.insert("binding".into(), binding_val);
            safe_fields.insert("signatures".into(), signatures);
            safe_fields.insert("allowMainnet".into(), json!(plan.is_mainnet));
            safe_fields.insert("riskAcknowledged".into(), json!(true));
            safe_fields.insert("securityProfile".into(), json!(sec_profile));
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "safeTxExecute",
                safe_fields,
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
            let mut fields = Map::new();
            fields.insert("opId".into(), json!(pool.op_id));
            fields.insert("planSha256".into(), json!(pool.plan_sha256));
            fields.insert("ownerAuthenticated".into(), json!(true));
            if pool.kind == "ragequit_public_exit" && pool.requires_ragequit_ack {
                fields.insert("explicitRagequitAck".into(), json!(true));
            }
            self.broadcast_wallet_op_durable(
                plan,
                ids,
                "privacyPoolsExecute",
                fields,
                Some(&sidecar),
                Vec::new(),
            )
        } else {
            let target_bytes = parse_eip55_or_hex_address(&plan.target_display)
                .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
            if target_bytes == [0u8; 20] {
                return Err(ServiceError::ExecutionBlocked(
                    "Zero target EVM address is blocked.".into(),
                ));
            }
            let value_wei = if plan.value_wei_dec.trim().is_empty() {
                "0"
            } else {
                plan.value_wei_dec.trim()
            };
            let data_hex = if plan.calldata_hex.trim().is_empty() {
                "0x"
            } else {
                plan.calldata_hex.trim()
            };
            let opened_from = custody_slot_for_service(self)
                .wallet_opened
                .lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|w| w.public_address.clone()));
            let mut tx_val = build_unsigned_eip1559_json(
                plan.chain_id,
                &eip55_checksum(&target_bytes),
                value_wei,
                data_hex,
                opened_from.as_deref(),
            );
            let mut prev_fields = Map::new();
            prev_fields.insert("tx".into(), tx_val.clone());
            prev_fields.insert("simulate".into(), json!(true));
            prev_fields.insert("securityProfile".into(), json!(sec_profile));
            let preview = self
                .call_wallet_op("clearSignPreview", prev_fields, true, DEFAULT_RPC_TIMEOUT)
                .map_err(CustodyBridgeError::into_service_error)?;
            if let Some(updated_tx) = preview.get("tx")
                && updated_tx.is_object()
            {
                tx_val = updated_tx.clone();
            }
            let binding_val = preview.get("binding").cloned().ok_or_else(|| {
                ServiceError::Worker("Sidecar clearSignPreview missing review binding.".into())
            })?;
            self.sign_and_broadcast_built_tx(
                plan,
                ids,
                "eip1559SignAndBroadcast",
                sec_profile,
                (hardware_device, hardware_signature_hex),
                (tx_val, binding_val),
            )
        }
    }

    fn apply_broadcast_reply(
        outcome: &mut LiveClearSignDispatchOutcome,
        plan: &PrivateClearSignPlan,
        resp: &Value,
    ) -> Result<(), CustodyBridgeError> {
        let raw_status = resp
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        outcome.tx_hash = resp
            .get("txHash")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(str::to_owned);
        outcome.routed_via_tor = if plan.operation_kind.starts_with("ppv2.") {
            let state_isolated = resp
                .get("state")
                .and_then(|s| s.get("perTxTorIsolated"))
                .and_then(Value::as_bool);
            let explicit = resp.get("routedViaTor").and_then(Value::as_bool);
            if state_isolated == Some(false) || explicit == Some(false) {
                return Err(CustodyBridgeError::Protocol(
                    "Refused Privacy Pools response reporting non-Tor routing.".into(),
                ));
            }
            state_isolated.or(explicit).unwrap_or(false)
        } else if plan.chain_id != 31_337 {
            if resp.get("routedViaTor").and_then(Value::as_bool) != Some(true) {
                return Err(CustodyBridgeError::Protocol(
                    "Refused custody broadcast response missing verified Tor routing confirmation."
                        .into(),
                ));
            }
            true
        } else {
            resp.get("routedViaTor")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let stage = match sidecar_stage(&raw_status) {
            "confirmed" if outcome.tx_hash.is_some() => "confirmed",
            stage @ ("asp_screening_pending" | "submitted" | "reverted_with_fees" | "expired") => {
                stage
            }
            "failed" | "rejected" => "failed",
            _ => "outcome_unknown",
        };
        outcome.stage = stage.to_owned();
        if plan.prepared_pool.is_some() {
            let mut ready = PrivacyPoolsReadiness::from_state(&resp["state"], plan.chain_id)
                .map_err(|e| CustodyBridgeError::Protocol(e.to_string()))?;
            if matches!(stage, "submitted" | "outcome_unknown")
                && let Some(id) = resp["opId"].as_str().filter(|id| !id.is_empty())
                && !ready.in_flight_op_ids.iter().any(|known| known == id)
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
            _ => resp
                .get("actionSummary")
                .and_then(Value::as_str)
                .unwrap_or_else(|| outcome.activity_outcome().label()),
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
        let (proposal_id, attempt_id) = dispatch_ids;
        let (tx_val, safe_tx_val) = payloads;
        let Some(hw) = hardware_device else {
            return Ok(HardwareSignStep::ProceedSoftware);
        };
        if !hw.version_allowed {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Blocked hardware signer {} {} cannot be used.",
                hw.vendor, hw.model
            )));
        }
        let slot = custody_slot_for_service(self);
        let opened_addr = slot
            .wallet_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|w| w.public_address.clone()));
        let tx_from = tx_val
            .and_then(|tv| tv.get("from"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_valid_evm_address(s))
            .map(str::to_owned);
        let device_addr = tx_from.or(opened_addr).ok_or_else(|| {
            ServiceError::ExecutionBlocked(
                "Open or bind a hardware signer account address before USB Clear-Sign.".into(),
            )
        })?;
        let mut resolved_sig = hardware_signature_hex
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut hw_fields = Map::new();
        hw_fields.insert("deviceId".into(), json!(hw.device_id));
        hw_fields.insert("vendor".into(), json!(hw.vendor));
        hw_fields.insert("model".into(), json!(hw.model));
        hw_fields.insert("transport".into(), json!(hw.transport));
        hw_fields.insert("firmwareVersion".into(), json!(hw.firmware_version));
        hw_fields.insert("appVersion".into(), json!(hw.app_version));
        hw_fields.insert("accountIndex".into(), json!(0));
        hw_fields.insert("deviceAddress".into(), json!(device_addr));
        hw_fields.insert("binding".into(), binding_val.clone());
        hw_fields.insert("executeOverUsb".into(), json!(resolved_sig.is_none()));
        if let Some(tv) = tx_val {
            hw_fields.insert("tx".into(), tv.clone());
        }
        if let Some(stv) = safe_tx_val {
            hw_fields.insert("safeTx".into(), stv.clone());
        }
        if let Some(ref sig) = resolved_sig {
            hw_fields.insert("signatureHex".into(), json!(sig));
        }
        let hw_resp = self
            .call_wallet_op("hardwareSignTx", hw_fields, false, BROADCAST_RPC_TIMEOUT)
            .map_err(CustodyBridgeError::into_service_error)?;
        let packets_hex: Vec<String> = hw_resp
            .get("hidPacketsHex")
            .and_then(Value::as_array)
            .map(|pkts| {
                pkts.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if resolved_sig.is_none() {
            resolved_sig = hw_resp
                .get("signatureHex")
                .or_else(|| hw_resp.get("verifiedSignatureHex"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if let Some(sig) = resolved_sig {
            Ok(HardwareSignStep::ProceedHardware {
                signature_hex: sig,
                signer_address: device_addr,
                packets_hex,
            })
        } else {
            let outcome = LiveClearSignDispatchOutcome {
                pool_readiness: None,
                proposal_id: proposal_id.to_owned(),
                attempt_id: attempt_id.to_owned(),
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
            self.dispatch_zcash_attempt(attempt, plan)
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
            Err(DispatchRpcError::Uncertain(
                CustodyBridgeError::NotStaged { detail, .. }
                | CustodyBridgeError::IntegrityFailed(detail)
                | CustodyBridgeError::PostureBlocked(detail),
            )) => LiveAttemptDispatchResult::FailedPreBroadcast(detail),
            Err(DispatchRpcError::Uncertain(CustodyBridgeError::SidecarRejected {
                code,
                message,
            })) => {
                if is_definitive_pre_broadcast_code(&code, &message) {
                    LiveAttemptDispatchResult::FailedPreBroadcast(format!("{code}: {message}"))
                } else {
                    LiveAttemptDispatchResult::OutcomeUnknown(format!(
                        "{UNCERTAIN_DISPATCH_MESSAGE} ({code}: {message})"
                    ))
                }
            }
            Err(DispatchRpcError::Uncertain(
                CustodyBridgeError::Timeout(_)
                | CustodyBridgeError::ExitedUnexpectedly(_)
                | CustodyBridgeError::TornDown(_)
                | CustodyBridgeError::Io(_)
                | CustodyBridgeError::Protocol(_),
            )) => LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned()),
        }
    }

    fn dispatch_wallet_attempt(
        &self,
        attempt: &AttemptRecord,
        rec: &ProposalRecord,
    ) -> Result<Value, DispatchRpcError> {
        let plan = &rec.plan;
        let sec_profile = {
            let g = self.inner.lock().expect("service lock");
            g.meta.security_profile.clone()
        };
        let allow_mainnet = !plan.chain_context.network_class.is_test_environment();
        let opened_from = custody_slot_for_service(self)
            .wallet_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|w| w.public_address.clone()));

        let mut fields = Map::new();
        fields.insert("attemptId".into(), json!(attempt.attempt_id));
        fields.insert("proposalId".into(), json!(rec.proposal_id));
        fields.insert("planDigestSha256".into(), json!(rec.plan_digest));
        fields.insert("operationKind".into(), json!(plan.operation_kind));
        fields.insert("caip2".into(), json!(plan.chain_context.caip2));
        fields.insert("allowMainnet".into(), json!(allow_mainnet));
        fields.insert("riskAcknowledged".into(), json!(true));
        fields.insert("securityProfile".into(), json!(sec_profile));
        if let Some(ref binding_json) = rec.decision_binding_json {
            fields.insert("approvalBindingJson".into(), json!(binding_json));
        }

        let op_name = match &plan.semantics {
            ReviewSemantics::EvmAllowanceChange {
                token_contract,
                spender_address,
                requested_allowance,
                ..
            } => {
                let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
                let is_revoke = requested_allowance.atomic_decimal.trim() == "0";
                if is_revoke {
                    let mut bf = Map::new();
                    bf.insert("chainId".into(), json!(chain_id));
                    bf.insert("token".into(), json!(token_contract));
                    bf.insert("spender".into(), json!(spender_address));
                    bf.insert("populateLiveParams".into(), json!(true));
                    bf.insert("simulate".into(), json!(true));
                    bf.insert("securityProfile".into(), json!(sec_profile));
                    let built = self
                        .call_wallet_op("allowanceRevokeBuild", bf, true, DEFAULT_RPC_TIMEOUT)
                        .map_err(DispatchRpcError::PreBroadcast)?;
                    let tx_val = built.get("tx").cloned().ok_or_else(|| {
                        DispatchRpcError::PreBroadcast(CustodyBridgeError::Protocol(
                            "allowanceRevokeBuild missing tx".into(),
                        ))
                    })?;
                    let binding_val = built
                        .get("preview")
                        .and_then(|p| p.get("binding"))
                        .cloned()
                        .ok_or_else(|| {
                            DispatchRpcError::PreBroadcast(CustodyBridgeError::Protocol(
                                "allowanceRevokeBuild missing preview.binding".into(),
                            ))
                        })?;
                    fields.insert("tx".into(), tx_val);
                    fields.insert("binding".into(), binding_val);
                    fields.insert("token".into(), json!(token_contract));
                    fields.insert("spender".into(), json!(spender_address));
                    "allowanceRevokeBroadcast"
                } else {
                    let data_hex = encode_erc20_addr_uint(
                        "095ea7b3",
                        spender_address,
                        &requested_allowance.atomic_decimal,
                    )
                    .map_err(DispatchRpcError::PreBroadcast)?;
                    let (tx_val, binding_val) = self.preview_eip1559_for_attempt(
                        chain_id,
                        token_contract,
                        "0",
                        &data_hex,
                        opened_from.as_deref(),
                        &sec_profile,
                    )?;
                    fields.insert("tx".into(), tx_val);
                    fields.insert("binding".into(), binding_val);
                    "eip1559SignAndBroadcast"
                }
            }
            ReviewSemantics::SafeBatchV141(safe) => {
                let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
                if safe.outer_operation == 1 && !safe.pinned_multisend_call_only {
                    return Err(DispatchRpcError::PreBroadcast(
                        CustodyBridgeError::SidecarRejected {
                            code: "rejected".into(),
                            message: "Blocked Safe DELEGATECALL without pinned MultiSendCallOnly."
                                .into(),
                        },
                    ));
                }
                if safe.outer_operation != 0 {
                    return Err(DispatchRpcError::PreBroadcast(
                        CustodyBridgeError::SidecarRejected {
                            code: "invalid-request".into(),
                            message: "Cannot dispatch Safe multi-send batch without raw calldata."
                                .into(),
                        },
                    ));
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
                let mut pf = Map::new();
                pf.insert("safeTx".into(), safe_tx.clone());
                let preview = self
                    .call_wallet_op("safeTxPreview", pf, false, DEFAULT_RPC_TIMEOUT)
                    .map_err(DispatchRpcError::PreBroadcast)?;
                let got_hash = preview
                    .get("safeTxHashHex")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !safe.safe_tx_hash_hex.is_empty()
                    && !got_hash.eq_ignore_ascii_case(&safe.safe_tx_hash_hex)
                {
                    return Err(DispatchRpcError::PreBroadcast(
                        CustodyBridgeError::SidecarRejected {
                            code: "rejected".into(),
                            message: "Safe batch calldata/value is missing or hash mismatched."
                                .into(),
                        },
                    ));
                }
                let binding_val = preview.get("binding").cloned().ok_or_else(|| {
                    DispatchRpcError::PreBroadcast(CustodyBridgeError::Protocol(
                        "safeTxPreview missing binding".into(),
                    ))
                })?;
                fields.insert("safeTx".into(), safe_tx);
                fields.insert("binding".into(), binding_val);
                fields.insert("signatures".into(), json!([{ "kind": "local_wallet" }]));
                fields.insert("safeAddress".into(), json!(safe.safe_address));
                fields.insert("safeTxHashHex".into(), json!(safe.safe_tx_hash_hex));
                fields.insert("nonce".into(), json!(safe.nonce));
                "safeTxExecute"
            }
            ReviewSemantics::PrivateMultiTx { .. } => {
                return Err(DispatchRpcError::PreBroadcast(
                    CustodyBridgeError::Protocol(
                        "A wallet-prepared plan or quote is required for private sends.".into(),
                    ),
                ));
            }
            ReviewSemantics::EvmTransfer {
                from_address,
                to_address,
                token_contract,
                amount,
                ..
            } => {
                let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
                let from_ref = (!from_address.trim().is_empty())
                    .then_some(from_address.as_str())
                    .or(opened_from.as_deref());
                let (to_target, value_wei, data_hex) = match token_contract.as_deref() {
                    Some(token) if !token.trim().is_empty() => {
                        let data =
                            encode_erc20_addr_uint("a9059cbb", to_address, &amount.atomic_decimal)
                                .map_err(DispatchRpcError::PreBroadcast)?;
                        (token.to_owned(), "0".to_owned(), data)
                    }
                    _ => (
                        to_address.clone(),
                        amount.atomic_decimal.clone(),
                        "0x".to_owned(),
                    ),
                };
                let (tx_val, binding_val) = self.preview_eip1559_for_attempt(
                    chain_id,
                    &to_target,
                    &value_wei,
                    &data_hex,
                    from_ref,
                    &sec_profile,
                )?;
                fields.insert("tx".into(), tx_val);
                fields.insert("binding".into(), binding_val);
                fields.insert("to".into(), json!(to_address));
                fields.insert("token".into(), json!(token_contract));
                fields.insert("amountAtomic".into(), json!(amount.atomic_decimal));
                "eip1559SignAndBroadcast"
            }
            ReviewSemantics::EvmUnknownCall {
                target_address,
                calldata_byte_len,
                value_amount,
                ..
            } => {
                if *calldata_byte_len > 0 {
                    return Err(DispatchRpcError::PreBroadcast(
                        CustodyBridgeError::SidecarRejected {
                            code: "invalid-request".into(),
                            message: "Cannot dispatch EvmUnknownCall without full calldata bytes."
                                .into(),
                        },
                    ));
                }
                let chain_id = require_eip155_chain_id(&plan.chain_context.caip2)?;
                let (tx_val, binding_val) = self.preview_eip1559_for_attempt(
                    chain_id,
                    target_address,
                    &value_amount.atomic_decimal,
                    "0x",
                    opened_from.as_deref(),
                    &sec_profile,
                )?;
                fields.insert("tx".into(), tx_val);
                fields.insert("binding".into(), binding_val);
                "eip1559SignAndBroadcast"
            }
        };

        self.call_wallet_op(op_name, fields, true, BROADCAST_RPC_TIMEOUT)
            .map_err(DispatchRpcError::Uncertain)
    }

    fn preview_eip1559_for_attempt(
        &self,
        chain_id: u64,
        to: &str,
        value_wei: &str,
        data_hex: &str,
        from: Option<&str>,
        sec_profile: &str,
    ) -> Result<(Value, Value), DispatchRpcError> {
        let mut tx_val = build_unsigned_eip1559_json(chain_id, to, value_wei, data_hex, from);
        let mut pf = Map::new();
        pf.insert("tx".into(), tx_val.clone());
        pf.insert("simulate".into(), json!(true));
        pf.insert("securityProfile".into(), json!(sec_profile));
        let preview = self
            .call_wallet_op("clearSignPreview", pf, true, DEFAULT_RPC_TIMEOUT)
            .map_err(DispatchRpcError::PreBroadcast)?;
        if let Some(updated_tx) = preview.get("tx")
            && updated_tx.is_object()
        {
            tx_val = updated_tx.clone();
        }
        let binding_val = preview.get("binding").cloned().ok_or_else(|| {
            DispatchRpcError::PreBroadcast(CustodyBridgeError::Protocol(
                "clearSignPreview missing binding".into(),
            ))
        })?;
        Ok((tx_val, binding_val))
    }

    fn dispatch_zcash_attempt(
        &self,
        attempt: &AttemptRecord,
        plan: &ReviewPlanV1,
    ) -> Result<Value, CustodyBridgeError> {
        let params = json!({
            "attemptId": attempt.attempt_id,
            "proposalId": plan.proposal_id,
            "operationKind": plan.operation_kind,
            "caip2": plan.chain_context.caip2,
            "transactionIds": attempt.expected_tx_refs,
        });
        self.call_zcash_op("Broadcast", params, true, BROADCAST_RPC_TIMEOUT)
    }

    pub fn reconcile_zcash_pending(
        &self,
        address: &str,
        ids: &[String],
    ) -> Result<Vec<String>, ServiceError> {
        let (reply, receipts, pending) = self.poll_zcash(Some(address), ids)?;
        // A restored wallet can have pending transactions without a desktop attempt.
        let attempts = self
            .inner
            .lock()
            .expect("service lock")
            .ledger
            .list_attempts()?;
        for att in attempts {
            if !att.expected_tx_refs.iter().any(|id| ids.contains(id)) {
                continue;
            }
            let plan = self
                .inner
                .lock()
                .expect("service lock")
                .wallet_proposal(&att.proposal_id)?
                .plan;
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
        let changed = || ServiceError::ExecutionBlocked("Refresh the open Zcash wallet.".into());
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
        let (reply, instance) = self
            .call_zcash_op_with_id(
                "Reconcile",
                json!({"transactionIds": ids}),
                true,
                DEFAULT_RPC_TIMEOUT,
            )
            .map_err(CustodyBridgeError::into_service_error)?;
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
            let chain = parse_eip155_chain_id(&plan.chain_context.caip2).ok_or_else(|| {
                ServiceError::ExecutionBlocked("Missing Privacy Pools network.".into())
            })?;
            let (state, wallet) =
                self.wallet_preview_op("privacyPoolsState", Some(chain), None, json!({}))?;
            let known = known_tx_refs(attempt);
            let Some(rows) = state["inFlightOps"].as_array() else {
                return Ok(None);
            };
            let Some(id) = rows.iter().find_map(|row| {
                let id = row["opId"].as_str().filter(|id| !id.is_empty())?;
                let hash = row["txHash"].as_str().unwrap_or_default();
                (known.contains(&id.to_ascii_lowercase())
                    || known.contains(&hash.to_ascii_lowercase()))
                .then_some(id)
            }) else {
                return Ok(None);
            };
            let (state, _) = self.wallet_preview_op(
                "privacyPoolsReconcile",
                Some(chain),
                Some(wallet.session),
                json!({"opId": id}),
            )?;
            if state["chainId"] != chain || state["perTxTorIsolated"] != true {
                return Ok(None);
            }
            state
        } else {
            self.call_wallet_op("activityHistory", Map::new(), true, DEFAULT_RPC_TIMEOUT)
                .map_err(CustodyBridgeError::into_service_error)?
        };
        if let Some(obs) = extract_reconcile_observations(attempt, plan, &reply) {
            return Ok(Some(LiveStatusPoll {
                observations: obs,
                chain_instance: reply
                    .get("chainInstanceGen")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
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
        DispatchRpcError::PreBroadcast(CustodyBridgeError::SidecarRejected {
            code: "invalid-request".into(),
            message: format!("Invalid CAIP-2 EVM chain ID '{caip2}'."),
        })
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
        let Some(arr) = snapshot.get(bucket).and_then(Value::as_array) else {
            continue;
        };
        for item in arr {
            let Some(sym) = item
                .get("symbol")
                .or_else(|| item.get("tokenSymbol"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let decimals = item
                .get("decimals")
                .and_then(Value::as_u64)
                .and_then(|d| u8::try_from(d).ok())
                .unwrap_or(18);
            let raw_atomic = item
                .get("available")
                .or_else(|| item.get("amount"))
                .or_else(|| item.get("balance"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let formatted = if let Some(raw) = raw_atomic
                && let Ok(units) = U256::from_ascii_digits(raw)
            {
                if units == U256::ZERO {
                    continue;
                }
                format_exact_decimal(units, decimals, true)
            } else if let Some(fmt_str) = item
                .get("formatted")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "0" && *s != "0.0")
            {
                fmt_str.to_owned()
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

fn is_pinned_sidecar_present(
    env_var: &str,
    names: &[&str],
    subdirs: &[&str],
    manifest: Option<&Path>,
) -> bool {
    let Some(manifest_path) = manifest else {
        return false;
    };
    let Some(found) = locate_installed_sidecar(env_var, names, subdirs, subdirs, &[], false) else {
        return false;
    };
    if env_override_binary(env_var).as_deref() == Some(found.as_path())
        && reject_symlink_path(&found).is_err()
    {
        return false;
    }
    let Some(norm) = normalize_lexical(&found) else {
        return false;
    };
    let ok = reject_symlink_path(&norm).is_ok()
        && is_safe_executable_file(&norm)
        && verify_sidecar_against_manifest(&norm, manifest_path).is_ok();
    #[cfg(windows)]
    let ok = ok && verify_sidecar_before_spawn(&norm).is_ok();
    ok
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
    let mut template = attempt
        .reserved_fee
        .clone()
        .or_else(|| plan.max_fees.first().cloned())
        .unwrap_or_else(|| {
            if zcash {
                AssetAmount {
                    chain_ref: plan.chain_context.caip2.clone(),
                    asset_id: format!("{}/slip44:133", plan.chain_context.caip2),
                    display_symbol: Some("ZEC".into()),
                    decimals: 8,
                    atomic_decimal: "0".into(),
                    precision: PrecisionProvenance::VerifiedOnChainMetadata,
                }
            } else {
                AssetAmount {
                    chain_ref: plan.chain_context.caip2.clone(),
                    asset_id: format!("{}/slip44:60", plan.chain_context.caip2),
                    display_symbol: Some("ETH".into()),
                    decimals: 18,
                    atomic_decimal: "0".into(),
                    precision: PrecisionProvenance::VerifiedOnChainMetadata,
                }
            }
        });
    template.atomic_decimal = atomic;
    Some(template)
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
    let mut obs = Vec::new();
    let mut seen = BTreeSet::new();
    // A conflicting pending report always takes precedence over settlement.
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
        chain_instance: reply["chainInstanceGen"].as_str().map(str::to_owned),
    })
}

fn extract_reconcile_observations(
    attempt: &AttemptRecord,
    plan: &ReviewPlanV1,
    reply: &Value,
) -> Option<Vec<TxObservation>> {
    let known = known_tx_refs(attempt);
    let mut obs = Vec::new();
    let mut seen = BTreeSet::new();
    let operations = reply
        .get("inFlightOps")
        .unwrap_or(&reply["state"]["inFlightOps"]);
    for (pool, rows) in [(is_pool_plan(plan), &reply["entries"]), (true, operations)] {
        for row in rows.as_array().into_iter().flatten() {
            let hash = row["txHash"].as_str().unwrap_or_default().trim();
            let op = row["opId"].as_str().unwrap_or_default().trim();
            let matched = known.contains(&hash.to_ascii_lowercase())
                || if pool {
                    known.contains(&op.to_ascii_lowercase())
                } else {
                    row["id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty() && id.trim() == attempt.attempt_id)
                };
            let id = if pool && hash.is_empty() { op } else { hash };
            if !matched || id.is_empty() || !seen.insert(id.to_ascii_lowercase()) {
                continue;
            }
            let status = row["status"]
                .as_str()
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
    let observed_instance = val
        .get("chainInstanceGen")
        .and_then(Value::as_str)
        .map(str::to_owned);

    if is_zcash_plan(plan) {
        let mut observations = zcash_observations(val);
        if !observations.is_empty() && val["routedViaTor"] == false {
            return LiveAttemptDispatchResult::OutcomeUnknown(
                UNCERTAIN_DISPATCH_MESSAGE.to_owned(),
            );
        }
        if let [tx] = observations.as_mut_slice()
            && tx.status != TxStatus::Expired
        {
            tx.fee_charged = parse_observed_fee(val, attempt, plan, true);
        }
        if !observations.is_empty() {
            return LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance: observed_instance,
            };
        }
    }

    let clearnet_reported = val.get("routedViaTor").and_then(Value::as_bool) == Some(false)
        || val
            .get("state")
            .and_then(|s| s.get("perTxTorIsolated"))
            .and_then(Value::as_bool)
            == Some(false);
    if clearnet_reported {
        if let Some(h) = val
            .get("txHash")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return LiveAttemptDispatchResult::OutcomeUnknown(format!(
                "Sidecar reported non-Tor routing for {h}; holds retained pending inspection."
            ));
        }
        return LiveAttemptDispatchResult::FailedPreBroadcast(
            "Sidecar reported non-Tor routing.".into(),
        );
    }

    // Standard `cloak-wallet` tx reply (`status`, `txHash`, optional `transactions`, optional `feeChargedWei`).
    let status_str = val
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("submitted")
        .to_ascii_lowercase();
    if matches!(status_str.as_str(), "failed" | "rejected") {
        let reason = val
            .get("reason")
            .or_else(|| val.get("actionSummary"))
            .and_then(Value::as_str)
            .unwrap_or("Custody sidecar rejected execution before broadcast.");
        return LiveAttemptDispatchResult::FailedPreBroadcast(reason.to_owned());
    }

    let mut tx_refs: Vec<String> = Vec::new();
    if let Some(h) = val
        .get("txHash")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        tx_refs.push(h.to_owned());
    }
    if let Some(arr) = val.get("transactions").and_then(Value::as_array) {
        for h in arr.iter().filter_map(Value::as_str) {
            if !h.is_empty() && !tx_refs.iter().any(|existing| existing == h) {
                tx_refs.push(h.to_owned());
            }
        }
    }
    if tx_refs.is_empty() {
        return LiveAttemptDispatchResult::OutcomeUnknown(UNCERTAIN_DISPATCH_MESSAGE.to_owned());
    }
    let (tx_status, receipt_verified, status_message) = map_status_str_to_tx(&status_str, true);

    let fee_charged = (tx_status != TxStatus::Expired)
        .then(|| parse_observed_fee(val, attempt, plan, false))
        .flatten();

    let block_ref = val
        .get("blockRef")
        .or_else(|| val.get("blockNumber"))
        .map(|b| match b {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });

    let per_tx_fee = if tx_refs.len() == 1 {
        fee_charged
    } else {
        None
    };
    let observations = tx_refs
        .into_iter()
        .map(|tx_ref| TxObservation {
            tx_ref,
            status: tx_status,
            status_message: status_message.to_owned(),
            block_ref: block_ref.clone(),
            fee_charged: per_tx_fee.clone(),
            principal_settled: tx_status == TxStatus::Confirmed,
            receipt_verified,
        })
        .collect();
    LiveAttemptDispatchResult::Observations {
        observations,
        chain_instance: observed_instance,
    }
}

fn probe_gnosis_vpn_daemon_socket(data_dir: &Path) -> bool {
    #[cfg(unix)]
    {
        let candidates = [
            data_dir.join("gnosis-vpn/gnosis_vpn.sock"),
            PathBuf::from("/var/run/gnosis_vpn.sock"),
        ];
        candidates.iter().any(|p| {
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
