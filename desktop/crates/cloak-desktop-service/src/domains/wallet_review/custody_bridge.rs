//! Verified custody sidecar supervisor (`cloak-wallet` + `cloak-zcash-wallet`),
//! Private Funds Tor-only SOCKS5 proxy enforcement, bounded deadlock-free stdio JSON-RPC
//! framing, hard lifecycle teardown, USB HID hardware scanning, Tor ENS resolution,
//! `.cloakvault`/seed recovery, and honest 11-rail runtime status probing.

mod dispatch;
mod operations;
mod sidecar;
mod tor_bridge;
mod types;

pub use operations::validate_ens_name_and_hash;
pub use sidecar::resolve_verified_sidecar;
pub use tor_bridge::probe_private_funds_tor_socks;
pub use types::*;

use std::fmt;
use std::io::Write;
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering, compiler_fence};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use cloak_core::integration_kit::{addr_to_word, encode_hex_0x, is_tx_hash_hex};
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use wallet_clear_sign_core::{U256, eip55_checksum, parse_eip55_or_hex_address};

use crate::domains::types::ServiceError;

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

fn require_nonzero_evm_addr(raw: &str, label: &str) -> Result<String, ServiceError> {
    let bytes = parse_eip55_or_hex_address(raw).map_err(|e| blocked(format!("{label}: {e}")))?;
    if bytes == [0u8; 20] {
        return Err(blocked(format!("Zero {label} is blocked.")));
    }
    Ok(eip55_checksum(&bytes))
}

fn require_tor_routed(val: &Value, chain_id: u64, what: &str) -> Result<bool, ServiceError> {
    let routed = j_bool(val, "routedViaTor").unwrap_or(false);
    if chain_id != 31_337 && !routed {
        return Err(worker_err(format!(
            "Refused {what} response not routed over Private Funds Tor."
        )));
    }
    Ok(routed)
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
    let addr_word = addr_to_word(addr, true).map_err(|e| rej_err("invalid-address", e))?;
    let amount = U256::from_ascii_digits(amount_dec.trim())
        .map_err(|e| rej_err("invalid-amount", e.to_string()))?;
    Ok(format!(
        "0x{selector_hex}{}{}",
        hex::encode(addr_word),
        hex::encode(amount.to_be_bytes())
    ))
}

/// Extracts the first `0x` + 64-hex-char transaction hash embedded in a diagnostic string.
pub(crate) fn extract_tx_hash_from_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    (0..=bytes.len().checked_sub(66)?).find_map(|i| {
        text.get(i..i + 66)
            .filter(|cand| cand.starts_with("0x") || cand.starts_with("0X"))
            .map(str::to_ascii_lowercase)
            .filter(|lower| is_tx_hash_hex(lower))
    })
}

pub(super) fn encode_0x_bytes(bytes: &[u8]) -> String {
    encode_hex_0x(bytes)
}
