//! Pure-Rust Tempo MPP (`0x76` / `0x78` fee-payer transactions, `WWW-Authenticate: Payment` /
//! `Authorization: Payment`), RFC-4180 CSV parsing, presigned-upload SSRF validation,
//! cross-platform file locking, and Unix-socket Tor SOCKS5 bridging for Taskmarket.

use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::credentials::keccak256;
use crate::storage;
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner, TaskmarketError};

pub const TEMPO_TX_TYPE_ID: u8 = 0x76;
pub const TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID: u8 = 0x78;
pub const TEMPO_MAX_FEE_PER_GAS: u128 = 41_000_000_000; // 20 gwei * 2 + 1 gwei
pub const TEMPO_MAX_PRIORITY_FEE_PER_GAS: u128 = 1_000_000_000; // 1 gwei
pub const TEMPO_DEFAULT_SPONSORED_GAS_LIMIT: u64 = 1_000_000;
pub const TEMPO_EXPIRING_NONCE_VALID_BEFORE_SECS: u64 = 25;
pub const TEMPO_MAX_VALID_BEFORE_AHEAD_SECS: u64 = 240;

// ---- Minimal Canonical RLP Encoder ----

pub fn rlp_encode_bytes(data: &[u8]) -> Vec<u8> {
    if data.len() == 1 && data[0] < 0x80 {
        return vec![data[0]];
    }
    let mut out = Vec::with_capacity(data.len() + 9);
    if data.len() <= 55 {
        out.push(0x80 + data.len() as u8);
    } else {
        let len_bytes = be_minimal_usize(data.len());
        out.push(0xb7 + len_bytes.len() as u8);
        out.extend_from_slice(&len_bytes);
    }
    out.extend_from_slice(data);
    out
}

pub fn rlp_encode_list(encoded_items: &[Vec<u8>]) -> Vec<u8> {
    let payload_len: usize = encoded_items.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(payload_len + 9);
    if payload_len <= 55 {
        out.push(0xc0 + payload_len as u8);
    } else {
        let len_bytes = be_minimal_usize(payload_len);
        out.push(0xf7 + len_bytes.len() as u8);
        out.extend_from_slice(&len_bytes);
    }
    for item in encoded_items {
        out.extend_from_slice(item);
    }
    out
}

pub fn rlp_encode_u64(v: u64) -> Vec<u8> {
    if v == 0 {
        return vec![0x80];
    }
    let be = v.to_be_bytes();
    let first = be.iter().position(|&b| b != 0).unwrap_or(be.len());
    rlp_encode_bytes(&be[first..])
}

pub fn rlp_encode_u128(v: u128) -> Vec<u8> {
    if v == 0 {
        return vec![0x80];
    }
    let be = v.to_be_bytes();
    let first = be.iter().position(|&b| b != 0).unwrap_or(be.len());
    rlp_encode_bytes(&be[first..])
}

fn be_minimal_usize(v: usize) -> Vec<u8> {
    let be = (v as u64).to_be_bytes();
    let first = be.iter().position(|&b| b != 0).unwrap_or(be.len() - 1);
    be[first..].to_vec()
}

fn parse_evm_addr20(addr: &str) -> Result<[u8; 20], TaskmarketError> {
    let clean = addr.trim().trim_start_matches("0x").trim_start_matches("0X");
    let raw = hex::decode(clean)
        .map_err(|e| TaskmarketError::InvalidState(format!("invalid EVM address '{addr}': {e}")))?;
    if raw.len() != 20 {
        return Err(TaskmarketError::InvalidState(format!(
            "invalid EVM address length for '{addr}'"
        )));
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn u128_word(v: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..32].copy_from_slice(&v.to_be_bytes());
    w
}

fn addr20_word(addr: [u8; 20]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..32].copy_from_slice(&addr);
    w
}

/// Encodes TIP-20 `transfer(address to, uint256 amount)`.
pub fn encode_tip20_transfer(to: &str, amount: u128) -> Result<Vec<u8>, TaskmarketError> {
    let to20 = parse_evm_addr20(to)?;
    let mut out = Vec::with_capacity(4 + 64);
    out.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]);
    out.extend_from_slice(&addr20_word(to20));
    out.extend_from_slice(&u128_word(amount));
    Ok(out)
}

/// Encodes TIP-20 `transferWithMemo(address to, uint256 amount, bytes32 memo)`.
pub fn encode_tip20_transfer_with_memo(
    to: &str,
    amount: u128,
    memo: [u8; 32],
) -> Result<Vec<u8>, TaskmarketError> {
    let to20 = parse_evm_addr20(to)?;
    let selector = &keccak256(b"transferWithMemo(address,uint256,bytes32)")[..4];
    let mut out = Vec::with_capacity(4 + 96);
    out.extend_from_slice(selector);
    out.extend_from_slice(&addr20_word(to20));
    out.extend_from_slice(&u128_word(amount));
    out.extend_from_slice(&memo);
    Ok(out)
}

/// Encodes the 32-byte MPP attribution memo matching `mpp::tempo::attribution::encode`.
pub fn encode_mpp_attribution_memo(challenge_id: &str, server_id: &str) -> [u8; 32] {
    let tag = keccak256(b"mpp");
    let srv = keccak256(server_id.as_bytes());
    let nonce = keccak256(challenge_id.as_bytes());
    let mut buf = [0u8; 32];
    buf[..4].copy_from_slice(&tag[..4]);
    buf[4] = 0x01;
    buf[5..15].copy_from_slice(&srv[..10]);
    // bytes 15..25 remain 0x00 (anonymous clientId)
    buf[25..32].copy_from_slice(&nonce[..7]);
    buf
}

fn encode_tempo_single_call(target: [u8; 20], calldata: &[u8]) -> Vec<u8> {
    let call_item = rlp_encode_list(&[
        rlp_encode_bytes(&target),
        rlp_encode_u64(0),
        rlp_encode_bytes(calldata),
    ]);
    rlp_encode_list(&[call_item])
}

/// Signs a fee-sponsored Tempo transaction (expiring nonce `U256::MAX`, `nonce = 0`, empty fee token)
/// and returns BOTH:
/// - `envelope_78`: `0x78 || rlp(...)` for MPP `Authorization: Payment` fee-payer sponsorship
/// - `tx_76`: `0x76 || rlp(...)` with `0x00` fee-payer placeholder for `POST /wallet/withdraw` (`method: "signed-transfer"`)
pub fn sign_tempo_sponsored_call(
    signer: &EvmSecp256k1Signer,
    chain_id: u64,
    token_contract: &str,
    calldata: &[u8],
    valid_before: u64,
    gas_limit: u64,
) -> Result<(Vec<u8>, Vec<u8>), TaskmarketError> {
    let target = parse_evm_addr20(token_contract)?;
    let sender = parse_evm_addr20(signer.payer_address())?;
    let calls_rlp = encode_tempo_single_call(target, calldata);
    let empty_list = rlp_encode_list(&[]);
    let expiring_nonce_key = rlp_encode_bytes(&[0xffu8; 32]);

    // Preimage matching tempo-primitives `TempoTransaction::encode_for_signing` with fee_payer_signature = Some(marker):
    // 0x76 || rlp([chainId, maxPriorityFeePerGas, maxFeePerGas, gasLimit, calls, accessList,
    //              nonceKey, nonce, validBefore, validAfter(empty), feeToken(skipped=empty),
    //              feePayerPlaceholder(0x00), tempoAuthorizationList([])])
    let signing_fields = vec![
        rlp_encode_u64(chain_id),
        rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS),
        rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS),
        rlp_encode_u64(gas_limit),
        calls_rlp.clone(),
        empty_list.clone(),
        expiring_nonce_key.clone(),
        rlp_encode_u64(0),
        rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token skipped for fee-payer mode
        vec![0x00], // fee_payer_signature placeholder byte (single byte 0x00)
        empty_list.clone(),
    ];
    let mut preimage = Vec::new();
    preimage.push(TEMPO_TX_TYPE_ID);
    preimage.extend_from_slice(&rlp_encode_list(&signing_fields));
    let sig_hash = keccak256(&preimage);
    let sig_bytes = signer.sign_digest_raw_65(&sig_hash)?;
    let sig_rlp = rlp_encode_bytes(&sig_bytes);

    // 0x76 fee-payer-service wire form (identical fields + trailing signature)
    let mut fields_76 = signing_fields;
    fields_76.push(sig_rlp.clone());
    let mut tx_76 = Vec::new();
    tx_76.push(TEMPO_TX_TYPE_ID);
    tx_76.extend_from_slice(&rlp_encode_list(&fields_76));

    // 0x78 FeePayerEnvelope78 wire form (replaces 0x00 slot with sender address, + trailing signature)
    let fields_78 = vec![
        rlp_encode_u64(chain_id),
        rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS),
        rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS),
        rlp_encode_u64(gas_limit),
        calls_rlp,
        empty_list.clone(),
        expiring_nonce_key,
        rlp_encode_u64(0),
        rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token = None
        rlp_encode_bytes(&sender),
        empty_list,
        sig_rlp,
    ];
    let mut env_78 = Vec::new();
    env_78.push(TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID);
    env_78.extend_from_slice(&rlp_encode_list(&fields_78));

    Ok((env_78, tx_76))
}

// ---- MPP WWW-Authenticate: Payment & Authorization: Payment ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MppChallenge {
    pub id: String,
    pub realm: String,
    pub method: String,
    pub intent: String,
    pub request_b64: String,
    pub request_json: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque: Option<String>,
}

/// Parses `WWW-Authenticate: Payment id="...", realm="...", method="tempo", intent="charge", request="..."`.
pub fn parse_mpp_www_authenticate(header: &str) -> Option<MppChallenge> {
    let trimmed = header.trim();
    // Find "Payment " scheme (case-insensitive)
    let rest = if let Some(idx) = trimmed.to_ascii_lowercase().find("payment ") {
        &trimmed[idx + "payment ".len()..]
    } else {
        return None;
    };
    let mut params = BTreeMap::<String, String>::new();
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' {
            i += 1;
        }
        let key = rest[key_start..i].trim().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            // Next challenge scheme started
            break;
        }
        i += 1; // skip '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    s.push(bytes[i + 1] as char);
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    s.push(bytes[i] as char);
                    i += 1;
                }
            }
            s
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b',' && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            rest[val_start..i].to_string()
        };
        if !key.is_empty() {
            params.insert(key, val);
        }
    }

    let id = params.remove("id")?;
    let realm = params.remove("realm")?;
    let method = params.remove("method")?;
    let intent = params.remove("intent")?;
    let request_b64 = params.remove("request")?;
    let decoded = URL_SAFE_NO_PAD
        .decode(request_b64.trim())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(request_b64.trim()))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(request_b64.trim()))
        .ok()?;
    let request_json: Value = serde_json::from_slice(&decoded).ok()?;
    Some(MppChallenge {
        id,
        realm,
        method,
        intent,
        request_b64,
        request_json,
        expires: params.remove("expires"),
        description: params.remove("description"),
        digest: params.remove("digest"),
        opaque: params.remove("opaque"),
    })
}

/// Formats an MPP `Authorization: Payment <base64url-json>` header value for Tempo `charge`.
pub fn format_mpp_tempo_authorization(
    mpp: &MppChallenge,
    chain_id: u64,
    from: &str,
    signed_tx_bytes: &[u8],
) -> Result<String, TaskmarketError> {
    let mut echo = serde_json::Map::new();
    echo.insert("id".into(), json!(mpp.id));
    echo.insert("realm".into(), json!(mpp.realm));
    echo.insert("method".into(), json!(mpp.method));
    echo.insert("intent".into(), json!(mpp.intent));
    echo.insert("request".into(), json!(mpp.request_b64));
    if let Some(ref exp) = mpp.expires {
        echo.insert("expires".into(), json!(exp));
    }
    if let Some(ref desc) = mpp.description {
        echo.insert("description".into(), json!(desc));
    }
    if let Some(ref dig) = mpp.digest {
        echo.insert("digest".into(), json!(dig));
    }
    if let Some(ref opq) = mpp.opaque {
        echo.insert("opaque".into(), json!(opq));
    }
    let cred = json!({
        "challenge": Value::Object(echo),
        "source": format!("did:pkh:eip155:{chain_id}:{from}"),
        "payload": {
            "type": "transaction",
            "signature": format!("0x{}", hex::encode(signed_tx_bytes)),
        }
    });
    let encoded = URL_SAFE_NO_PAD.encode(cred.to_string().as_bytes());
    Ok(format!("Payment {encoded}"))
}

pub fn parse_hex_32(s: &str) -> Option<[u8; 32]> {
    let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    let raw = hex::decode(clean).ok()?;
    if raw.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Some(out)
}

// ---- RFC-4180 CSV Row Parser (Bug 10.2) ----

/// Parses a single RFC-4180 CSV line supporting quoted commas and `""` escaped quotes.
pub fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.trim().is_empty() {
            cur.clear();
            in_quotes = true;
        } else if c == ',' {
            fields.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    fields.push(cur.trim().to_string());
    fields
}

// ---- Presigned Upload URL SSRF / Scheme Guard (Bug 5.6) ----

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64) // CGNAT 100.64/10
                || v4 == Ipv4Addr::new(169, 254, 169, 254)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || v6.to_ipv4_mapped().is_some_and(|v4| is_non_public_ip(IpAddr::V4(v4)))
                || v6 == Ipv6Addr::LOCALHOST
        }
    }
}

/// Validates a server-supplied presigned upload URL per `raw-api.md:544`:
/// Allows ONLY `https://` on a public host, OR plain `http://` to loopback (`127.0.0.1` / `localhost` / `[::1]`).
pub fn validate_presigned_upload_url(raw_url: &str) -> Result<(), TaskmarketError> {
    let parsed = reqwest::Url::parse(raw_url)
        .map_err(|e| TaskmarketError::Http(format!("invalid presigned uploadUrl: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TaskmarketError::Http(
            "refusing presigned uploadUrl containing embedded credentials".into(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| TaskmarketError::Http("presigned uploadUrl missing host".into()))?;
    let host_low = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    let is_loopback_host = matches!(host_low.as_str(), "localhost" | "127.0.0.1" | "::1");
    match parsed.scheme() {
        "http" => {
            if is_loopback_host {
                Ok(())
            } else {
                Err(TaskmarketError::Http(format!(
                    "refusing non-HTTPS presigned uploadUrl host '{host}'"
                )))
            }
        }
        "https" => {
            if is_loopback_host || host_low.ends_with(".local") || host_low.ends_with(".internal") {
                return Err(TaskmarketError::Http(format!(
                    "refusing internal/loopback HTTPS presigned uploadUrl host '{host}'"
                )));
            }
            if let Ok(ip) = host_low.parse::<IpAddr>()
                && is_non_public_ip(ip)
            {
                return Err(TaskmarketError::Http(format!(
                    "refusing non-public IP presigned uploadUrl host '{host}'"
                )));
            }
            Ok(())
        }
        other => Err(TaskmarketError::Http(format!(
            "refusing unsupported presigned uploadUrl scheme '{other}'"
        ))),
    }
}

// ---- Cross-Platform In-Process + Cross-Process Advisory Lock (Bug 27) ----

static DIR_MUTEXES: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn dir_mutex(dir: &Path) -> Arc<Mutex<()>> {
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut map = DIR_MUTEXES.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// RAII exclusive lock coordinating concurrent FFI / Tauri / MCP / CLI access to `<data_dir>/taskmarket/`.
pub struct TaskmarketScopedLock {
    _arc: Arc<Mutex<()>>,
    lock_file: PathBuf,
}

impl TaskmarketScopedLock {
    /// Acquires an exclusive cross-process lockfile (stale-lock safe after 60s) under `tm_dir`.
    pub fn acquire(tm_dir: &Path) -> Result<Self, TaskmarketError> {
        storage::make_owner_only_dir(tm_dir)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("lock dir: {e}")))?;
        let arc = dir_mutex(tm_dir);
        let lock_file = tm_dir.join(".taskmarket.lock");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _guard = arc.lock().unwrap_or_else(|e| e.into_inner());
            match OpenOptions::new().write(true).create_new(true).open(&lock_file) {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}", std::process::id());
                    let _ = f.sync_all();
                    drop(_guard);
                    return Ok(Self { _arc: arc, lock_file });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(&lock_file)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(60));
                    if stale {
                        let _ = std::fs::remove_file(&lock_file);
                        continue;
                    }
                    drop(_guard);
                    if Instant::now() >= deadline {
                        return Err(TaskmarketError::JournalPersistenceFailed(format!(
                            "timed out acquiring Taskmarket state lock at {}",
                            lock_file.display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    return Err(TaskmarketError::JournalPersistenceFailed(format!(
                        "acquire lock {}: {e}",
                        lock_file.display()
                    )));
                }
            }
        }
    }
}

impl Drop for TaskmarketScopedLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_file);
    }
}

/// Runs a short synchronous critical section under the exclusive cross-process lock.
pub fn with_taskmarket_lock<T>(
    tm_dir: &Path,
    f: impl FnOnce() -> Result<T, TaskmarketError>,
) -> Result<T, TaskmarketError> {
    let _lock = TaskmarketScopedLock::acquire(tm_dir)?;
    f()
}

// ---- Loopback TCP -> Unix Domain Socket Bridge for macOS/Linux Bundled Tor ----

#[cfg(unix)]
pub struct UnixTorBridge {
    port: u16,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

#[cfg(unix)]
impl UnixTorBridge {
    /// Spawns a loopback-only (`127.0.0.1:0`) TCP relay forwarding raw SOCKS5 bytes to Tor's
    /// Unix domain socket (`supervisor.torSocket` on macOS or Linux `tor-socks.sock`).
    pub fn start(unix_socket_path: String) -> Result<Self, TaskmarketError> {
        let path = PathBuf::from(&unix_socket_path);
        if !path.exists() {
            return Err(TaskmarketError::TorRequired(format!(
                "Tor Unix socket '{}' does not exist",
                path.display()
            )));
        }
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| TaskmarketError::TorRequired(format!("bind loopback Tor bridge: {e}")))?;
        let port = std_listener
            .local_addr()
            .map_err(|e| TaskmarketError::TorRequired(format!("bridge local_addr: {e}")))?
            .port();
        std_listener
            .set_nonblocking(true)
            .map_err(|e| TaskmarketError::TorRequired(format!("bridge nonblocking: {e}")))?;
        let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
                    return;
                };
                loop {
                    tokio::select! {
                        _ = &mut rx => break,
                        res = listener.accept() => {
                            let Ok((mut tcp, _)) = res else { break; };
                            let sock_path = path.clone();
                            tokio::spawn(async move {
                                if let Ok(mut unix) = tokio::net::UnixStream::connect(&sock_path).await {
                                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut unix).await;
                                }
                            });
                        }
                    }
                }
            });
        } else {
            // Synchronous fallback thread if constructed outside an active Tokio runtime
            std::thread::spawn(move || {
                let _ = std_listener.set_nonblocking(false);
                while rx.try_recv().is_err() {
                    if let Ok((mut tcp, _)) = std_listener.accept() {
                        let sock_path = path.clone();
                        std::thread::spawn(move || {
                            if let Ok(mut unix) = std::os::unix::net::UnixStream::connect(&sock_path) {
                                let (Ok(mut tcp_r), Ok(mut unix_w)) = (tcp.try_clone(), unix.try_clone()) else {
                                    return;
                                };
                                let t = std::thread::spawn(move || {
                                    let _ = std::io::copy(&mut tcp_r, &mut unix_w);
                                });
                                let _ = std::io::copy(&mut unix, &mut tcp);
                                let _ = t.join();
                            }
                        });
                    }
                }
            });
        }
        Ok(Self {
            port,
            shutdown_tx: Some(tx),
        })
    }

    pub fn loopback_port(&self) -> u16 {
        self.port
    }
}

#[cfg(unix)]
impl Drop for UnixTorBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}
