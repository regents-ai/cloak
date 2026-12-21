//! Pure-Rust Tempo MPP (`0x76` / `0x78` fee-payer transactions, `WWW-Authenticate: Payment` /
//! `Authorization: Payment`), RFC-4180 CSV parsing, presigned-upload SSRF validation,
//! cross-platform file locking, and Unix-socket Tor SOCKS5 bridging for Taskmarket.
use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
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
pub fn rlp_encode_bytes(data: &[u8]) -> Vec<u8> { if data.len() == 1 && data[0] < 0x80 { return vec![data[0]]; } let mut out = Vec::with_capacity(data.len() + 9); if data.len() <= 55 { out.push(0x80 + data.len() as u8); } else { let len_bytes = be_minimal_usize(data.len()); out.push(0xb7 + len_bytes.len() as u8); out.extend_from_slice(&len_bytes); } out.extend_from_slice(data); out }
pub fn rlp_encode_list(encoded_items: &[Vec<u8>]) -> Vec<u8> { let payload_len: usize = encoded_items.iter().map(Vec::len).sum(); let mut out = Vec::with_capacity(payload_len + 9); if payload_len <= 55 { out.push(0xc0 + payload_len as u8); } else { let len_bytes = be_minimal_usize(payload_len); out.push(0xf7 + len_bytes.len() as u8); out.extend_from_slice(&len_bytes); } for item in encoded_items { out.extend_from_slice(item); } out }
pub fn rlp_encode_u64(v: u64) -> Vec<u8> { if v == 0 { return vec![0x80]; } let be = v.to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len()); rlp_encode_bytes(&be[first..]) }
pub fn rlp_encode_u128(v: u128) -> Vec<u8> { if v == 0 { return vec![0x80]; } let be = v.to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len()); rlp_encode_bytes(&be[first..]) }
fn be_minimal_usize(v: usize) -> Vec<u8> { let be = (v as u64).to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len() - 1); be[first..].to_vec() }
fn parse_evm_addr20(addr: &str) -> Result<[u8; 20], TaskmarketError> { let clean = addr.trim().trim_start_matches("0x").trim_start_matches("0X"); let raw = hex::decode(clean).map_err(|e| TaskmarketError::InvalidState(format!("invalid EVM address '{addr}': {e}")))?; if raw.len() != 20 { return Err(TaskmarketError::InvalidState(format!( "invalid EVM address length for '{addr}'" ))); } let mut out = [0u8; 20]; out.copy_from_slice(&raw); Ok(out) }
fn u128_word(v: u128) -> [u8; 32] { let mut w = [0u8; 32]; w[16..32].copy_from_slice(&v.to_be_bytes()); w }
fn addr20_word(addr: [u8; 20]) -> [u8; 32] { let mut w = [0u8; 32]; w[12..32].copy_from_slice(&addr); w }
/// Encodes TIP-20 `transfer(address to, uint256 amount)`.
pub fn encode_tip20_transfer(to: &str, amount: u128) -> Result<Vec<u8>, TaskmarketError> { let to20 = parse_evm_addr20(to)?; let mut out = Vec::with_capacity(4 + 64); out.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]); out.extend_from_slice(&addr20_word(to20)); out.extend_from_slice(&u128_word(amount)); Ok(out) }
/// Encodes TIP-20 `transferWithMemo(address to, uint256 amount, bytes32 memo)`.
pub fn encode_tip20_transfer_with_memo(to: &str, amount: u128, memo: [u8; 32],) -> Result<Vec<u8>, TaskmarketError> { let to20 = parse_evm_addr20(to)?; let selector = &keccak256(b"transferWithMemo(address,uint256,bytes32)")[..4]; let mut out = Vec::with_capacity(4 + 96); out.extend_from_slice(selector); out.extend_from_slice(&addr20_word(to20)); out.extend_from_slice(&u128_word(amount)); out.extend_from_slice(&memo); Ok(out) }
/// Encodes the 32-byte MPP attribution memo matching `mpp::tempo::attribution::encode`.
pub fn encode_mpp_attribution_memo(challenge_id: &str, server_id: &str) -> [u8; 32] {
    let tag = keccak256(b"mpp"); let srv = keccak256(server_id.as_bytes()); let nonce = keccak256(challenge_id.as_bytes()); let mut buf = [0u8; 32]; buf[..4].copy_from_slice(&tag[..4]); buf[4] = 0x01; buf[5..15].copy_from_slice(&srv[..10]);
    // bytes 15..25 remain 0x00 (anonymous clientId)
    buf[25..32].copy_from_slice(&nonce[..7]);
    buf
}
fn encode_tempo_single_call(target: [u8; 20], calldata: &[u8]) -> Vec<u8> { let call_item = rlp_encode_list(&[rlp_encode_bytes(&target), rlp_encode_u64(0), rlp_encode_bytes(calldata),]); rlp_encode_list(&[call_item]) }
/// Signs a fee-sponsored Tempo transaction (expiring nonce `U256::MAX`, `nonce = 0`, empty fee token)
/// and returns BOTH:
/// - `envelope_78`: `0x78 || rlp(...)` for MPP `Authorization: Payment` fee-payer sponsorship
/// - `tx_76`: `0x76 || rlp(...)` with `0x00` fee-payer placeholder for `POST /wallet/withdraw` (`method: "signed-transfer"`)
pub fn sign_tempo_sponsored_call(
    signer: &EvmSecp256k1Signer, chain_id: u64, token_contract: &str, calldata: &[u8], valid_before: u64, gas_limit: u64,
) -> Result<(Vec<u8>, Vec<u8>), TaskmarketError> {
    let target = parse_evm_addr20(token_contract)?; let sender = parse_evm_addr20(signer.payer_address())?; let calls_rlp = encode_tempo_single_call(target, calldata); let empty_list = rlp_encode_list(&[]); let expiring_nonce_key = rlp_encode_bytes(&[0xffu8; 32]);
    // Preimage matching tempo-primitives `TempoTransaction::encode_for_signing` with fee_payer_signature = Some(marker):
    // 0x76 || rlp([chainId, maxPriorityFeePerGas, maxFeePerGas, gasLimit, calls, accessList,
    //              nonceKey, nonce, validBefore, validAfter(empty), feeToken(skipped=empty),
    //              feePayerPlaceholder(0x00), tempoAuthorizationList([])])
    let signing_fields = vec![
        rlp_encode_u64(chain_id), rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS), rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS), rlp_encode_u64(gas_limit), calls_rlp.clone(), empty_list.clone(), expiring_nonce_key.clone(), rlp_encode_u64(0), rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token skipped for fee-payer mode
        vec![0x00], // fee_payer_signature placeholder byte (single byte 0x00)
        empty_list.clone(),
    ];
    let mut preimage = Vec::new(); preimage.push(TEMPO_TX_TYPE_ID); preimage.extend_from_slice(&rlp_encode_list(&signing_fields)); let sig_hash = keccak256(&preimage); let sig_bytes = signer.sign_digest_raw_65(&sig_hash)?; let sig_rlp = rlp_encode_bytes(&sig_bytes);
    // 0x76 fee-payer-service wire form (identical fields + trailing signature)
    let mut fields_76 = signing_fields; fields_76.push(sig_rlp.clone()); let mut tx_76 = Vec::new(); tx_76.push(TEMPO_TX_TYPE_ID); tx_76.extend_from_slice(&rlp_encode_list(&fields_76));
    // 0x78 FeePayerEnvelope78 wire form (replaces 0x00 slot with sender address, + trailing signature)
    let fields_78 = vec![
        rlp_encode_u64(chain_id), rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS), rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS), rlp_encode_u64(gas_limit), calls_rlp, empty_list.clone(), expiring_nonce_key, rlp_encode_u64(0), rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token = None
        rlp_encode_bytes(&sender), empty_list, sig_rlp,
    ];
    let mut env_78 = Vec::new(); env_78.push(TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID); env_78.extend_from_slice(&rlp_encode_list(&fields_78));
    Ok((env_78, tx_76))
}
// ---- MPP WWW-Authenticate: Payment & Authorization: Payment ----
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MppChallenge { pub id: String, pub realm: String, pub method: String, pub intent: String, pub request_b64: String, pub request_json: Value, #[serde(default, skip_serializing_if = "Option::is_none")] pub expires: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub digest: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub opaque: Option<String>, }
/// Parses `WWW-Authenticate: Payment id="...", realm="...", method="tempo", intent="charge", request="..."`.
pub fn parse_mpp_www_authenticate(header: &str) -> Option<MppChallenge> {
    let trimmed = header.trim();
    // Find "Payment " scheme (case-insensitive)
    let idx = trimmed.to_ascii_lowercase().find("payment ")?;
    let (rest, mut params, mut i) = (&trimmed[idx + "payment ".len()..], BTreeMap::<String, String>::new(), 0usize);
    let bytes = rest.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') { i += 1; } if i >= bytes.len() { break; }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' { i += 1; }
        let key = rest[key_start..i].trim().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
        if i >= bytes.len() || bytes[i] != b'=' {
            // Next challenge scheme started
            break;
        }
        i += 1; // skip '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
        let val = if i < bytes.len() && bytes[i] == b'"' { i += 1; let mut s = String::new(); while i < bytes.len() { if bytes[i] == b'\\' && i + 1 < bytes.len() { s.push(bytes[i + 1] as char); i += 2; } else if bytes[i] == b'"' { i += 1; break; } else { s.push(bytes[i] as char); i += 1; } } s } else { let val_start = i; while i < bytes.len() && bytes[i] != b',' && !bytes[i].is_ascii_whitespace() { i += 1; } rest[val_start..i].to_string() };
        if !key.is_empty() { params.insert(key, val); }
    }
    let id = params.remove("id")?; let realm = params.remove("realm")?; let method = params.remove("method")?; let intent = params.remove("intent")?; let request_b64 = params.remove("request")?; let decoded = URL_SAFE_NO_PAD.decode(request_b64.trim()).or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(request_b64.trim())).or_else(|_| base64::engine::general_purpose::STANDARD.decode(request_b64.trim())).ok()?; let request_json: Value = serde_json::from_slice(&decoded).ok()?;
    Some(MppChallenge { id, realm, method, intent, request_b64, request_json, expires: params.remove("expires"), description: params.remove("description"), digest: params.remove("digest"), opaque: params.remove("opaque"), })
}
/// Formats an MPP `Authorization: Payment <base64url-json>` header value for Tempo `charge`.
pub fn format_mpp_tempo_authorization(
    mpp: &MppChallenge, chain_id: u64, from: &str, signed_tx_bytes: &[u8],
) -> Result<String, TaskmarketError> {
    let mut echo = serde_json::Map::new(); echo.insert("id".into(), json!(mpp.id)); echo.insert("realm".into(), json!(mpp.realm)); echo.insert("method".into(), json!(mpp.method)); echo.insert("intent".into(), json!(mpp.intent)); echo.insert("request".into(), json!(mpp.request_b64));
    for (k, v) in [("expires", &mpp.expires), ("description", &mpp.description), ("digest", &mpp.digest), ("opaque", &mpp.opaque)] { if let Some(s) = v { echo.insert(k.into(), json!(s)); } }
    let cred = json!({ "challenge": Value::Object(echo), "source": format!("did:pkh:eip155:{chain_id}:{from}"), "payload": { "type": "transaction", "signature": format!("0x{}", hex::encode(signed_tx_bytes)) } }); let encoded = URL_SAFE_NO_PAD.encode(cred.to_string().as_bytes());
    Ok(format!("Payment {encoded}"))
}
pub fn parse_hex_32(s: &str) -> Option<[u8; 32]> { let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X"); let raw = hex::decode(clean).ok()?; if raw.len() != 32 { return None; } let mut out = [0u8; 32]; out.copy_from_slice(&raw); Some(out) }
// ---- RFC-4180 CSV Row Parser (Bug 10.2) ----
/// Parses a single RFC-4180 CSV line supporting quoted commas and `""` escaped quotes.
pub fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new(); let mut cur = String::new(); let mut chars = line.chars().peekable(); let mut in_quotes = false;
    while let Some(c) = chars.next() { if in_quotes { if c == '"' { if chars.peek() == Some(&'"') { chars.next(); cur.push('"'); } else { in_quotes = false; } } else { cur.push(c); } } else if c == '"' && cur.trim().is_empty() { cur.clear(); in_quotes = true; } else if c == ',' { fields.push(cur.trim().to_string()); cur.clear(); } else { cur.push(c); } }
    fields.push(cur.trim().to_string());
    fields
}
// ---- Shared Hex & URL/IP SSRF Helpers (Bug 5.6) ----
pub(crate) fn strip_hex_prefix(s: &str) -> &str {
    let t = s.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t)
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let clean = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    matches!(clean.as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// Returns true for known cloud metadata hostnames and literals that must never be contacted,
/// even when explicit loopback testing is enabled.
pub fn is_always_blocked_metadata_host(host: &str) -> bool {
    let norm = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "metadata"
            | "metadata.goog"
            | "metadata.google.internal"
            | "metadata.azure.internal"
            | "metadata.tencentyun.com"
            | "instance-data"
            | "169.254.169.254"
            | "100.100.100.200"
            | "fd00:ec2::254"
    )
}

/// Returns true only when `host` explicitly names loopback (`localhost`, `127.0.0.0/8`, or `::1`).
/// Public domain names that DNS-rebind to loopback always return `false`.
pub fn is_explicit_loopback_host(host: &str) -> bool {
    let raw = host.trim();
    if raw.ends_with('.') {
        return false;
    }
    let clean = raw.trim_start_matches('[').trim_end_matches(']');
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    clean.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns true when `ip` falls in any non-public, loopback, RFC 1918 private, link-local,
/// CGNAT, cloud metadata, multicast, benchmarking, documentation, tunneling (6to4 / Teredo /
/// NAT64), discard, or non-Global-Unicast IPv6 range (`GHSA-cwwp-h393-7c44`).
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
                || (o[0] == 192 && o[1] == 0)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xe000) != 0x2000
                || segs[0] == 0x2002
                || (segs[0] == 0x2001 && (segs[1] == 0 || segs[1] == 0x0db8))
        }
    }
}

/// Validated, post-DNS resolved socket addresses pinned for a specific hostname.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedHostAddrs {
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

/// Validates a set of post-DNS resolved `SocketAddr`s for `host` against SSRF and DNS rebinding.
/// Loopback addresses are permitted strictly when `allow_explicit_loopback` is true AND `host`
/// itself is an explicit loopback host (`localhost`, `127.0.0.1`, `::1`); public domains that
/// resolve to loopback, private, link-local, CGNAT, or metadata IPs are always rejected.
pub fn validate_resolved_socket_addrs(
    host: &str,
    addrs: &[SocketAddr],
    allow_explicit_loopback: bool,
) -> Result<Vec<SocketAddr>, String> {
    let trimmed = host.trim();
    let clean = trimmed
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty() {
        return Err("Target URL is missing a host.".into());
    }
    if is_always_blocked_metadata_host(&clean) {
        return Err(format!("Blocked connection to metadata host '{trimmed}'."));
    }
    if clean == "onion" || clean.ends_with(".onion") {
        return Err(format!(
            "Blocked direct clearnet DNS lookup for Tor .onion host '{trimmed}'."
        ));
    }
    if addrs.is_empty() {
        return Err(format!("DNS lookup returned no addresses for '{trimmed}'."));
    }
    let permit_loopback = allow_explicit_loopback && is_explicit_loopback_host(trimmed);
    let mut validated = Vec::with_capacity(addrs.len());
    for &addr in addrs {
        let ip = addr.ip();
        let allowed = if permit_loopback && ip.is_loopback() {
            true
        } else {
            !is_non_public_ip(ip)
        };
        if !allowed {
            return Err(format!(
                "Blocked connection to non-public IP {} resolved for host '{trimmed}'.",
                ip
            ));
        }
        validated.push(addr);
    }
    Ok(validated)
}

/// Resolves `host:port` (or validates an IP literal directly) and returns validated `SocketAddr`s
/// ready to pin on an outbound `reqwest::Client` via `.resolve_to_addrs(...)`.
pub async fn resolve_and_pin_host_addrs(
    host: &str,
    port: u16,
    allow_explicit_loopback: bool,
) -> Result<PinnedHostAddrs, String> {
    let trimmed = host.trim();
    let clean = trimmed.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean.parse::<IpAddr>() {
        let addrs = validate_resolved_socket_addrs(
            trimmed,
            &[SocketAddr::new(ip, port)],
            allow_explicit_loopback,
        )?;
        return Ok(PinnedHostAddrs {
            host: clean.to_string(),
            addrs,
        });
    }
    let norm_dom = clean.trim_end_matches('.').to_ascii_lowercase();
    if is_always_blocked_metadata_host(&norm_dom) {
        return Err(format!("Blocked connection to metadata host '{trimmed}'."));
    }
    if norm_dom == "onion" || norm_dom.ends_with(".onion") {
        return Err(format!(
            "Blocked direct clearnet DNS lookup for Tor .onion host '{trimmed}'."
        ));
    }
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((clean, port))
        .await
        .map_err(|e| format!("DNS resolution failed for '{trimmed}': {e}"))?
        .collect();
    let validated = validate_resolved_socket_addrs(trimmed, &resolved, allow_explicit_loopback)?;
    Ok(PinnedHostAddrs {
        host: clean.to_string(),
        addrs: validated,
    })
}

/// `reqwest::dns::Resolve` implementation that validates every resolved IP address post-DNS
/// before `hyper` dials the TCP socket, closing DNS-rebinding TOCTOU windows on pooled clients.
#[derive(Debug, Clone, Copy)]
pub struct SafePinnedDnsResolver {
    allow_explicit_loopback: bool,
}

impl SafePinnedDnsResolver {
    pub fn new(allow_explicit_loopback: bool) -> Self {
        Self {
            allow_explicit_loopback,
        }
    }
}

impl Resolve for SafePinnedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let allow_loopback = self.allow_explicit_loopback;
        Box::pin(async move {
            let pinned = resolve_and_pin_host_addrs(&host, 0, allow_loopback)
                .await
                .map_err(|msg| {
                    Box::new(std::io::Error::new(std::io::ErrorKind::PermissionDenied, msg))
                        as Box<dyn std::error::Error + Send + Sync>
                })?;
            let iter: Addrs = Box::new(pinned.addrs.into_iter());
            Ok(iter)
        })
    }
}
/// Returns true when `base_url` explicitly targets a plain-HTTP loopback server (used only by local test servers).
pub fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(base_url.trim()) else { return false };
    parsed.scheme() == "http" && parsed.host_str().is_some_and(is_loopback_host)
}

/// Validates a server-supplied presigned URL (`uploadUrl` / `previewUrl` / `downloadUrl`):
/// Allows ONLY `https://` on a public host. Plain `http://` loopback is refused unless
/// `allow_http_loopback` is true (strictly when the configured API `base_url` itself is loopback).
pub fn validate_presigned_url_with_loopback(
    raw_url: &str,
    allow_http_loopback: bool,
) -> Result<(), TaskmarketError> {
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| TaskmarketError::Http(format!("invalid presigned URL: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TaskmarketError::Http(
            "refusing presigned URL containing embedded credentials".into(),
        ));
    }
    let host = parsed.host_str().ok_or_else(|| TaskmarketError::Http("presigned URL missing host".into()))?;
    let host_low = host.trim_matches(|c| c == '[' || c == ']').trim_end_matches('.').to_ascii_lowercase();
    let loopback = is_loopback_host(&host_low);
    match parsed.scheme() {
        "http" => {
            if loopback && allow_http_loopback {
                Ok(())
            } else {
                Err(TaskmarketError::Http(format!("refusing non-HTTPS presigned URL host '{host}'")))
            }
        }
        "https" => {
            if loopback || host_low.ends_with(".local") || host_low.ends_with(".internal") {
                return Err(TaskmarketError::Http(format!(
                    "refusing internal/loopback HTTPS presigned URL host '{host}'"
                )));
            }
            if let Ok(ip) = host_low.parse::<IpAddr>() && is_non_public_ip(ip) {
                return Err(TaskmarketError::Http(format!(
                    "refusing non-public IP presigned URL host '{host}'"
                )));
            }
            Ok(())
        }
        other => Err(TaskmarketError::Http(format!("refusing unsupported presigned URL scheme '{other}'"))),
    }
}

/// Strict default validator for presigned URLs — refuses ALL `http://` (including loopback),
/// internal `.local`/`.internal` hosts, embedded credentials, and non-public IP literals.
pub fn validate_presigned_upload_url(raw_url: &str) -> Result<(), TaskmarketError> {
    validate_presigned_url_with_loopback(raw_url, false)
}

/// Validates a presigned URL and, when making a direct (non-Tor) request to a non-loopback host,
/// resolves DNS upfront to block DNS-rebinding SSRF to loopback, RFC1918, link-local, or cloud metadata IPs.
pub async fn validate_presigned_url_dns(
    raw_url: &str,
    allow_http_loopback: bool,
    require_tor: bool,
) -> Result<(), TaskmarketError> {
    validate_presigned_url_with_loopback(raw_url, allow_http_loopback)?;
    if require_tor {
        // Under Tor (`socks5h://`), DNS resolves remotely at the exit node — never leak locally.
        return Ok(());
    }
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| TaskmarketError::Http(format!("invalid presigned URL: {e}")))?;
    let host = parsed.host_str().ok_or_else(|| TaskmarketError::Http("presigned URL missing host".into()))?;
    let host_low = host.trim_matches(|c| c == '[' || c == ']').trim_end_matches('.').to_ascii_lowercase();
    if allow_http_loopback && parsed.scheme() == "http" && is_loopback_host(&host_low) {
        return Ok(());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let mut resolved = tokio::net::lookup_host((host_low.as_str(), port))
        .await
        .map_err(|e| TaskmarketError::Http(format!("DNS lookup failed for presigned host '{host}': {e}")))?;
    let mut count = 0usize;
    for addr in resolved.by_ref() {
        count += 1;
        if is_non_public_ip(addr.ip()) {
            return Err(TaskmarketError::Http(format!(
                "refusing presigned URL host '{host}' resolving to non-public IP {}",
                addr.ip()
            )));
        }
    }
    if count == 0 {
        return Err(TaskmarketError::Http(format!("presigned host '{host}' resolved to zero addresses")));
    }
    Ok(())
}
// ---- Cross-Platform In-Process + Cross-Process Advisory Lock (Bug 27) ----
static DIR_MUTEXES: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn dir_mutex(dir: &Path) -> Arc<Mutex<()>> { let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()); let mut map = DIR_MUTEXES.lock().unwrap_or_else(|e| e.into_inner()); map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))).clone() }
/// RAII exclusive lock coordinating concurrent FFI / Tauri / MCP / CLI access to `<data_dir>/taskmarket/`.
pub struct TaskmarketScopedLock { _arc: Arc<Mutex<()>>, lock_file: PathBuf, token: String }
#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 { return false; }
    if pid == std::process::id() { return true; }
    unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
    let Ok(pid_i32) = i32::try_from(pid) else { return false };
    // SAFETY: POSIX `kill(pid, 0)` performs only an existence/permission probe without sending a signal.
    let rc = unsafe { kill(pid_i32, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM => alive under another user
}
#[cfg(not(unix))]
fn is_pid_alive(pid: u32) -> bool { pid != 0 && pid == std::process::id() }
fn parse_lock_pid(content: &str) -> Option<u32> {
    content.lines().find_map(|l| l.trim().strip_prefix("pid=").and_then(|v| v.trim().parse::<u32>().ok()))
}
fn parse_lock_token(content: &str) -> Option<&str> {
    content.lines().find_map(|l| l.trim().strip_prefix("token=").map(str::trim).filter(|s| !s.is_empty()))
}
impl TaskmarketScopedLock {
    /// Acquires an exclusive cross-process lockfile (stale-lock safe after 60s when owner PID is dead) under `tm_dir`.
    pub fn acquire(tm_dir: &Path) -> Result<Self, TaskmarketError> {
        storage::make_owner_only_dir(tm_dir).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("lock dir: {e}")))?;
        let arc = dir_mutex(tm_dir);
        let lock_file = tm_dir.join(".taskmarket.lock");
        let token = uuid::Uuid::new_v4().to_string();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _guard = arc.lock().unwrap_or_else(|e| e.into_inner());
            match OpenOptions::new().write(true).create_new(true).open(&lock_file) {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}\ntoken={}", std::process::id(), token);
                    let _ = f.sync_all();
                    drop(_guard);
                    return Ok(Self { _arc: arc, lock_file, token });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale_age = std::fs::metadata(&lock_file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60));
                    if stale_age {
                        let owner_alive = std::fs::read_to_string(&lock_file).ok().and_then(|s| parse_lock_pid(&s)).is_some_and(is_pid_alive);
                        if !owner_alive {
                            let _ = std::fs::remove_file(&lock_file);
                            continue;
                        }
                    }
                    drop(_guard);
                    if Instant::now() >= deadline { return Err(TaskmarketError::JournalPersistenceFailed(format!( "timed out acquiring Taskmarket state lock at {}", lock_file.display() ))); }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => { return Err(TaskmarketError::JournalPersistenceFailed(format!( "acquire lock {}: {e}", lock_file.display() ))); }
            }
        }
    }
}
impl Drop for TaskmarketScopedLock {
    fn drop(&mut self) {
        let _guard = self._arc.lock().unwrap_or_else(|e| e.into_inner());
        let owns_lock = std::fs::read_to_string(&self.lock_file)
            .ok()
            .is_some_and(|s| parse_lock_token(&s) == Some(self.token.as_str()));
        if owns_lock {
            let _ = std::fs::remove_file(&self.lock_file);
        }
    }
}
/// Runs a short synchronous critical section under the exclusive cross-process lock.
pub fn with_taskmarket_lock<T>(tm_dir: &Path, f: impl FnOnce() -> Result<T, TaskmarketError>,) -> Result<T, TaskmarketError> { let _lock = TaskmarketScopedLock::acquire(tm_dir)?; f() }
// ---- Loopback TCP -> Unix Domain Socket Bridge for macOS/Linux Bundled Tor ----
#[cfg(unix)] pub struct UnixTorBridge { port: u16, shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>, } #[cfg(unix)] impl UnixTorBridge {
    /// Spawns a loopback-only (`127.0.0.1:0`) TCP relay forwarding raw SOCKS5 bytes to Tor's
    /// Unix domain socket (`supervisor.torSocket` on macOS or Linux `tor-socks.sock`).
    pub fn start(unix_socket_path: String) -> Result<Self, TaskmarketError> {
        let path = PathBuf::from(&unix_socket_path);
        if !path.exists() { return Err(TaskmarketError::TorRequired(format!( "Tor Unix socket '{}' does not exist", path.display() ))); }
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| TaskmarketError::TorRequired(format!("bind loopback Tor bridge: {e}")))?; let port = std_listener.local_addr().map_err(|e| TaskmarketError::TorRequired(format!("bridge local_addr: {e}")))?.port(); std_listener.set_nonblocking(true).map_err(|e| TaskmarketError::TorRequired(format!("bridge nonblocking: {e}")))?; let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move { let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else { return; }; loop { tokio::select! { _ = &mut rx => break, res = listener.accept() => { let Ok((mut tcp, _)) = res else { break; }; let sock_path = path.clone(); tokio::spawn(async move { if let Ok(mut unix) = tokio::net::UnixStream::connect(&sock_path).await { let _ = tokio::io::copy_bidirectional(&mut tcp, &mut unix).await; } }); } } } });
        } else {
            // Synchronous fallback thread if constructed outside an active Tokio runtime
            std::thread::spawn(move || {
                let _ = std_listener.set_nonblocking(false);
                while rx.try_recv().is_err() { if let Ok((mut tcp, _)) = std_listener.accept() { let sock_path = path.clone(); std::thread::spawn(move || { if let Ok(mut unix) = std::os::unix::net::UnixStream::connect(&sock_path) { let (Ok(mut tcp_r), Ok(mut unix_w)) = (tcp.try_clone(), unix.try_clone()) else { return; }; let t = std::thread::spawn(move || { let _ = std::io::copy(&mut tcp_r, &mut unix_w); }); let _ = std::io::copy(&mut unix, &mut tcp); let _ = t.join(); } }); } }
            });
        }
        Ok(Self { port, shutdown_tx: Some(tx), })
    }
    pub fn loopback_port(&self) -> u16 { self.port }
}
#[cfg(unix)] impl Drop for UnixTorBridge { fn drop(&mut self) { if let Some(tx) = self.shutdown_tx.take() { let _ = tx.send(()); } } }

/// Shared thread-safe Tor SOCKS5 proxy resolver supporting both TCP (`socks5h://host:port`)
/// and macOS/Linux Unix domain sockets (via a lazily cached `UnixTorBridge`).
pub struct TorSocksResolver {
    raw: Mutex<Option<String>>,
    #[cfg(unix)]
    bridge: Mutex<Option<(String, UnixTorBridge)>>,
}

impl TorSocksResolver {
    pub fn new(proxy: Option<String>) -> Self {
        Self {
            raw: Mutex::new(proxy.filter(|s| !s.trim().is_empty())),
            #[cfg(unix)]
            bridge: Mutex::new(None),
        }
    }

    pub fn set(&self, proxy: Option<String>) {
        let next = proxy.filter(|s| !s.trim().is_empty());
        #[cfg_attr(not(unix), allow(unused_variables))]
        let changed = self.raw.lock().map(|mut g| { let c = *g != next; *g = next; c }).unwrap_or(false);
        #[cfg(unix)]
        if changed && let Ok(mut b) = self.bridge.lock() { *b = None; }
    }

    pub fn raw(&self) -> Option<String> { self.raw.lock().ok().and_then(|g| g.clone()) }
    pub fn is_configured(&self) -> bool { self.raw().is_some() }

    pub fn resolve_proxy_url(&self, missing_msg: &str) -> Result<String, String> {
        let Some(raw) = self.raw() else { return Err(missing_msg.into()); };
        let trimmed = raw.trim();
        #[cfg(unix)]
        {
            let unix_path = trimmed
                .strip_prefix("unix://")
                .or_else(|| trimmed.strip_prefix("socks5h://").filter(|rest| rest.starts_with('/')))
                .or_else(|| trimmed.strip_prefix("socks5://").filter(|rest| rest.starts_with('/')))
                .or_else(|| trimmed.starts_with('/').then_some(trimmed));
            if let Some(sock_path) = unix_path {
                let mut g = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((cached, bridge)) = g.as_ref() && cached == sock_path {
                    return Ok(format!("socks5h://127.0.0.1:{}", bridge.loopback_port()));
                }
                let bridge = UnixTorBridge::start(sock_path.to_string())
                    .map_err(|e| format!("Tor Unix socket bridge failed: {e}"))?;
                let port = bridge.loopback_port();
                *g = Some((sock_path.to_string(), bridge));
                return Ok(format!("socks5h://127.0.0.1:{port}"));
            }
        }
        Ok(if trimmed.contains("://") { trimmed.to_string() } else { format!("socks5h://{trimmed}") })
    }

    pub fn build_http_client<E>(
        &self,
        via_tor: bool,
        timeout: Duration,
        user_agent: Option<&str>,
        missing_tor_msg: &str,
        map_tor_err: impl Fn(String) -> E,
        map_build_err: impl Fn(String) -> E,
    ) -> Result<reqwest::Client, E> {
        let make_builder = || {
            let b = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(timeout);
            match user_agent {
                Some(ua) => b.user_agent(ua),
                None => b,
            }
        };
        if !via_tor {
            type DirectClientPool = Mutex<HashMap<(u64, Option<String>), reqwest::Client>>;
            static DIRECT_POOL: std::sync::OnceLock<DirectClientPool> = std::sync::OnceLock::new();
            let key = (timeout.as_secs(), user_agent.map(str::to_string));
            let pool = DIRECT_POOL.get_or_init(|| Mutex::new(HashMap::new()));
            if let Ok(guard) = pool.lock() && let Some(cached) = guard.get(&key) {
                return Ok(cached.clone());
            }
            let client = make_builder().build().map_err(|e| map_build_err(e.to_string()))?;
            if let Ok(mut guard) = pool.lock() {
                if guard.len() >= 16 {
                    guard.clear();
                }
                guard.insert(key, client.clone());
            }
            return Ok(client);
        }
        let proxy_url = self.resolve_proxy_url(missing_tor_msg).map_err(&map_tor_err)?;
        let isolated = isolate_socks5_url(&proxy_url).map_err(&map_tor_err)?;
        let proxy = reqwest::Proxy::all(&isolated)
            .map_err(|e| map_tor_err(format!("invalid Tor proxy URL: {e}")))?;
        make_builder().proxy(proxy).build().map_err(|e| map_build_err(e.to_string()))
    }

    /// Builds a Tor-aware HTTP client with post-DNS IP pinning for direct connections:
    /// - When `opts.via_tor == true`, routes strictly via `socks5h://` (remote DNS through Tor,
    ///   zero local DNS lookup, zero clearnet fallback).
    /// - When `opts.via_tor == false`, resolves DNS for `url`, rejects any non-public/metadata/
    ///   rebound IP, and pins the exact validated `SocketAddr`s via `.resolve_to_addrs(...)`
    ///   plus `SafePinnedDnsResolver`.
    pub async fn build_pinned_http_client_for_url<E>(
        &self,
        url: &reqwest::Url,
        opts: PinnedHttpClientOptions<'_>,
        map_tor_err: impl Fn(String) -> E,
        map_build_err: impl Fn(String) -> E,
    ) -> Result<reqwest::Client, E> {
        if opts.via_tor {
            return self.build_http_client(
                true,
                opts.timeout,
                opts.user_agent,
                opts.missing_tor_msg,
                map_tor_err,
                map_build_err,
            );
        }
        let host = url
            .host_str()
            .ok_or_else(|| map_build_err("target URL is missing a host".into()))?;
        let port = url
            .port_or_known_default()
            .unwrap_or(if url.scheme() == "http" { 80 } else { 443 });
        let pinned = resolve_and_pin_host_addrs(host, port, opts.allow_explicit_loopback)
            .await
            .map_err(&map_build_err)?;
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(opts.timeout)
            .dns_resolver(Arc::new(SafePinnedDnsResolver::new(
                opts.allow_explicit_loopback,
            )));
        if let Some(ua) = opts.user_agent {
            builder = builder.user_agent(ua);
        }
        if matches!(url.host(), Some(url::Host::Domain(_))) {
            builder = builder.resolve_to_addrs(&pinned.host, &pinned.addrs);
        }
        builder.build().map_err(|e| map_build_err(e.to_string()))
    }
}

/// Configuration options for `TorSocksResolver::build_pinned_http_client_for_url`.
#[derive(Debug, Clone, Copy)]
pub struct PinnedHttpClientOptions<'a> {
    pub via_tor: bool,
    pub allow_explicit_loopback: bool,
    pub timeout: Duration,
    pub user_agent: Option<&'a str>,
    pub missing_tor_msg: &'a str,
}

pub(crate) fn isolate_socks5_url(raw: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(raw).map_err(|e| format!("invalid Tor proxy URL: {e}"))?;
    if !matches!(parsed.scheme(), "socks5h" | "socks5") { return Err("Tor proxy URL must use socks5h://".to_string()); }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "::1" | "[::1]" | "localhost") { return Err("Tor SOCKS5 proxy must be loopback-only".to_string()); }
    let rest = raw.strip_prefix("socks5h://").or_else(|| raw.strip_prefix("socks5://")).unwrap();
    if rest.contains('@') { return Ok(format!("socks5h://{rest}")); }
    let mut cred = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut cred);
    Ok(format!("socks5h://{}:{}@{rest}", hex::encode(&cred[..12]), hex::encode(&cred[12..])))
}

#[cfg(test)]
mod post_dns_pinning_tests {
    use super::*;

    #[test]
    fn non_public_ip_and_dns_rebinding_checks_block_private_metadata_and_tunnel_ranges() {
        for blocked in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.5",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "100::1",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1::1",
            "2001::4136:e378:8000:63bf:3fff:fdd2",
            "2001:db8::1",
            "2002:7f00:1::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "ff02::1",
        ] {
            let ip: IpAddr = blocked.parse().expect(blocked);
            assert!(is_non_public_ip(ip), "expected non-public rejection for {blocked}");
        }
        for public in ["1.1.1.1", "93.184.216.34", "2606:4700::1", "2606:2800:220:1::1"] {
            let ip: IpAddr = public.parse().expect(public);
            assert!(!is_non_public_ip(ip), "expected public allowance for {public}");
        }

        // Public hostname DNS-rebinding to loopback or metadata is blocked even when
        // allow_explicit_loopback is true.
        let loopback_addr: SocketAddr = "127.0.0.1:443".parse().unwrap();
        let imds_addr: SocketAddr = "169.254.169.254:80".parse().unwrap();
        let public_addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        assert!(validate_resolved_socket_addrs("rebind.example.com", &[loopback_addr], true).is_err());
        assert!(
            validate_resolved_socket_addrs("rebind.example.com", &[public_addr, imds_addr], true)
                .is_err()
        );
        assert!(validate_resolved_socket_addrs("metadata.goog", &[public_addr], true).is_err());
        assert!(validate_resolved_socket_addrs("example.onion", &[public_addr], true).is_err());
        assert!(validate_resolved_socket_addrs("openface.co", &[], false).is_err());
        assert_eq!(
            validate_resolved_socket_addrs("openface.co", &[public_addr], false).unwrap(),
            vec![public_addr]
        );
        assert_eq!(
            validate_resolved_socket_addrs("localhost", &[loopback_addr], true).unwrap(),
            vec![loopback_addr]
        );
        assert!(validate_resolved_socket_addrs("localhost", &[loopback_addr], false).is_err());
        assert!(validate_resolved_socket_addrs("localhost", &[imds_addr], true).is_err());
    }

    #[tokio::test]
    async fn pinned_tor_aware_client_requires_tor_when_enabled_and_pins_loopback_tests() {
        let resolver = TorSocksResolver::new(None);
        let url = reqwest::Url::parse("https://openface.co/api/v1/stats").unwrap();
        let tor_err = resolver
            .build_pinned_http_client_for_url(
                &url,
                PinnedHttpClientOptions {
                    via_tor: true,
                    allow_explicit_loopback: false,
                    timeout: Duration::from_secs(5),
                    user_agent: None,
                    missing_tor_msg: "tor missing",
                },
                |e| e,
                |e| e,
            )
            .await;
        assert_eq!(tor_err.unwrap_err(), "tor missing");

        let blocked_ip = reqwest::Url::parse("https://169.254.169.254/latest/meta-data").unwrap();
        assert!(
            resolver
                .build_pinned_http_client_for_url(
                    &blocked_ip,
                    PinnedHttpClientOptions {
                        via_tor: false,
                        allow_explicit_loopback: true,
                        timeout: Duration::from_secs(5),
                        user_agent: None,
                        missing_tor_msg: "tor missing",
                    },
                    |e| e,
                    |e| e,
                )
                .await
                .is_err()
        );
    }
}
