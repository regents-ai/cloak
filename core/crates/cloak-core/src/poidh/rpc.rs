//! Authoritative read-only POIDH v3 `eth_call` verifier and `pendingWithdrawals` reader.
//!
//! Enforces fail-closed `SecurityProfile` (PrivateCloud only, matching UI & IMD) /
//! `Strict Offline Session` / Tor SOCKS5 routing via `evaluate_poidh_egress` and
//! `TorSocksResolver::build_http_client`, no redirects, and bounded JSON-RPC streaming.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::app_platform::{EgressDecision, EgressTransport, evaluate_egress_policy_with_proxy};
use crate::poidh::{PoidhCanonicalId, PoidhError, PoidhNetwork, is_private_or_loopback_host};
use crate::security_profile::SecurityProfile;
use crate::taskmarket_tempo::TorSocksResolver;
use crate::vault::is_valid_evm_address;
use crate::work_http::{BoundedReadError, read_bounded_bytes};

pub const MAX_RPC_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_ABI_STRING_BYTES: usize = 64 * 1024;
pub(crate) const ZERO_ADDRESS: &str = "0x0000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhRpcPolicy {
    pub profile: SecurityProfile,
    pub offline: bool,
    pub prefer_tor: bool,
    #[serde(default)]
    pub tor_socks_proxy: Option<String>,
    #[serde(default)]
    pub rpc_url_override: Option<String>,
    #[serde(skip)]
    pub allow_loopback_rpc_for_test: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhExpectedSnapshot {
    #[serde(default)]
    pub issuer: Option<String>,
    #[serde(default)]
    pub amount_wei: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnChainBountyStage {
    Open,
    Voting,
    Accepted,
    Canceled,
}

impl OnChainBountyStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Voting => "voting",
            Self::Accepted => "accepted",
            Self::Canceled => "canceled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoidhVerificationStatus {
    Verified,
    Mismatch,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnChainBounty {
    pub id: u64,
    pub issuer: String,
    pub name: String,
    pub description: String,
    pub amount_wei: String,
    pub claimer: String,
    pub created_at: u64,
    pub claim_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnChainVoteTracker {
    pub yes_wei: String,
    pub no_wei: String,
    pub deadline_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnChainClaim {
    pub id: u64,
    pub issuer: String,
    pub bounty_id: u64,
    pub bounty_issuer: String,
    pub name: String,
    pub description: String,
    pub created_at: u64,
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhChainVerification {
    pub status: PoidhVerificationStatus,
    pub network: PoidhNetwork,
    pub chain_id: u64,
    pub number: u64,
    pub contract_id: u64,
    pub contract_address: String,
    pub rpc_endpoint: String,
    pub verified_via_tor: bool,
    pub checked_at_utc: String,
    pub on_chain_stage: Option<OnChainBountyStage>,
    pub on_chain_issuer: Option<String>,
    pub on_chain_amount_wei: Option<String>,
    pub on_chain_amount_eth: Option<String>,
    pub on_chain_claimer: Option<String>,
    pub on_chain_claim_id: Option<u64>,
    pub voting_claim_id: Option<u64>,
    pub vote_tracker: Option<OnChainVoteTracker>,
    pub min_bounty_wei: Option<String>,
    pub min_contribution_wei: Option<String>,
    #[serde(default)]
    pub ever_had_external_contributor: Option<bool>,
    #[serde(default)]
    pub participant_count: Option<u64>,
    pub mismatches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhPendingWithdrawal {
    pub network: PoidhNetwork,
    pub chain_id: u64,
    pub contract_address: String,
    pub address: String,
    pub amount_wei: String,
    pub amount_eth: String,
    pub has_withdrawable: bool,
    pub rpc_endpoint: String,
    pub verified_via_tor: bool,
    pub checked_at_utc: String,
}

/// Evaluates fail-closed POIDH egress parity with macOS `allowsCloudIntegrations` and IMD:
/// blocks `LocalOnly`, `AnonCloud`, and `Strict Offline Session`; under `PrivateCloud`, enforces Tor when preferred.
pub fn evaluate_poidh_egress(
    profile: SecurityProfile,
    offline: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> EgressDecision {
    if !offline && profile == SecurityProfile::AnonCloud {
        return EgressDecision {
            allowed: false,
            use_tor: false,
            code: "profile_blocked".into(),
            reason: Some(
                "POIDH reads require All modes in Settings → General → Connections.".into(),
            ),
        };
    }
    evaluate_egress_policy_with_proxy(
        profile,
        offline,
        prefer_tor,
        tor_socks_proxy,
        EgressTransport::HttpsTorCapable,
    )
}

impl PoidhRpcPolicy {
    pub(crate) fn enforce_egress(&self, fallback_msg: &str) -> Result<bool, PoidhError> {
        let d = evaluate_poidh_egress(
            self.profile,
            self.offline,
            self.prefer_tor,
            self.tor_socks_proxy.as_deref(),
        );
        if !d.allowed {
            return Err(PoidhError::Blocked(
                d.reason.unwrap_or_else(|| fallback_msg.into()),
            ));
        }
        Ok(d.use_tor)
    }

    pub(crate) fn build_http_client(
        &self,
        use_tor: bool,
        timeout_secs: u64,
        user_agent: &'static str,
        tor_msg: &str,
    ) -> Result<(reqwest::Client, TorSocksResolver), PoidhError> {
        let resolver = TorSocksResolver::new(self.tor_socks_proxy.clone());
        let client = resolver.build_http_client(
            use_tor,
            Duration::from_secs(timeout_secs),
            Some(user_agent),
            tor_msg,
            PoidhError::Blocked,
            PoidhError::RpcUnavailable,
        )?;
        Ok((client, resolver))
    }
}

pub fn function_selector(signature: &str) -> [u8; 4] {
    let out = crate::credentials::keccak256(signature.as_bytes());
    [out[0], out[1], out[2], out[3]]
}

fn encode_call_words(signature: &str, words: &[[u8; 32]]) -> String {
    let mut data = Vec::with_capacity(4 + words.len() * 32);
    data.extend_from_slice(&function_selector(signature));
    for word in words {
        data.extend_from_slice(word);
    }
    format!("0x{}", hex::encode(data))
}

fn u64_abi_word(value: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..32].copy_from_slice(&value.to_be_bytes());
    w
}

pub fn encode_empty_call(signature: &str) -> String {
    encode_call_words(signature, &[])
}

pub fn encode_uint256_call(signature: &str, value: u64) -> String {
    encode_call_words(signature, &[u64_abi_word(value)])
}

pub fn encode_uint256_uint256_call(signature: &str, a: u64, b: u64) -> String {
    encode_call_words(signature, &[u64_abi_word(a), u64_abi_word(b)])
}

pub fn encode_address_call(signature: &str, address: &str) -> Result<String, PoidhError> {
    if !is_valid_evm_address(address) {
        return Err(PoidhError::InvalidAddress);
    }
    let addr_bytes = hex::decode(&address[2..]).map_err(|_| PoidhError::InvalidAddress)?;
    let mut word = [0u8; 32];
    word[12..32].copy_from_slice(&addr_bytes);
    Ok(encode_call_words(signature, &[word]))
}

pub(crate) fn u256_be_to_decimal(word: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0];
    for &byte in word {
        let mut carry = u16::from(byte);
        for d in &mut digits {
            let v = u16::from(*d) * 256 + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    digits.iter().rev().map(|d| (b'0' + *d) as char).collect()
}

pub fn format_wei_exact(wei: &str) -> String {
    let trimmed = wei.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return "0 ETH".into();
    }
    let padded = if trimmed.len() < 19 {
        format!("{}{trimmed}", "0".repeat(19 - trimmed.len()))
    } else {
        trimmed.to_string()
    };
    let split = padded.len() - 18;
    let whole_raw = padded[..split].trim_start_matches('0');
    let whole_grouped = group_thousands(if whole_raw.is_empty() { "0" } else { whole_raw });
    let frac = padded[split..].trim_end_matches('0');
    if frac.is_empty() {
        format!("{whole_grouped} ETH")
    } else {
        format!("{whole_grouped}.{frac} ETH")
    }
}

fn group_thousands(digits: &str) -> String {
    let bytes = digits.as_bytes();
    if bytes.len() <= 3 {
        return digits.to_string();
    }
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub(crate) fn decode_hex_result(raw: &str) -> Result<Vec<u8>, PoidhError> {
    let stripped = raw
        .trim()
        .strip_prefix("0x")
        .ok_or_else(|| PoidhError::RpcDecode("RPC result missing 0x prefix.".into()))?;
    if stripped.len() % 2 != 0 {
        return Err(PoidhError::RpcDecode(
            "RPC hex result has odd length.".into(),
        ));
    }
    hex::decode(stripped).map_err(|_| PoidhError::RpcDecode("RPC result is not valid hex.".into()))
}

pub(crate) fn word_to_u64(word: &[u8]) -> Result<u64, PoidhError> {
    if word.len() != 32 || word[..24].iter().any(|&b| b != 0) {
        return Err(PoidhError::RpcDecode("ABI uint256 overflows u64.".into()));
    }
    let mut tail = [0u8; 8];
    tail.copy_from_slice(&word[24..32]);
    Ok(u64::from_be_bytes(tail))
}

pub(crate) fn word_to_address(word: &[u8]) -> Result<String, PoidhError> {
    if word.len() != 32 || word[..12].iter().any(|&b| b != 0) {
        return Err(PoidhError::RpcDecode(
            "ABI address word has non-zero padding.".into(),
        ));
    }
    Ok(format!("0x{}", hex::encode(&word[12..32])))
}

fn decode_abi_string(bytes: &[u8], offset_word: &[u8]) -> Result<String, PoidhError> {
    let offset = usize::try_from(word_to_u64(offset_word)?)
        .map_err(|_| PoidhError::RpcDecode("ABI string offset overflow.".into()))?;
    let len_end = offset
        .checked_add(32)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| PoidhError::RpcDecode("ABI string offset out of bounds.".into()))?;
    let str_len = usize::try_from(word_to_u64(&bytes[offset..len_end])?)
        .map_err(|_| PoidhError::RpcDecode("ABI string length overflow.".into()))?;
    if str_len > MAX_ABI_STRING_BYTES {
        return Err(PoidhError::RpcDecode(
            "ABI string exceeds 64 KiB cap.".into(),
        ));
    }
    let str_end = len_end
        .checked_add(str_len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| PoidhError::RpcDecode("ABI string body truncated.".into()))?;
    Ok(String::from_utf8_lossy(&bytes[len_end..str_end]).into_owned())
}

pub fn decode_uint256_word(bytes: &[u8]) -> Result<String, PoidhError> {
    if bytes.len() < 32 {
        return Err(PoidhError::RpcDecode(
            "Expected 32-byte uint256 ABI word.".into(),
        ));
    }
    Ok(u256_be_to_decimal(&bytes[..32]))
}

pub fn decode_bool_word(bytes: &[u8]) -> Result<bool, PoidhError> {
    if bytes.len() < 32 {
        return Err(PoidhError::RpcDecode(
            "Expected 32-byte bool ABI word.".into(),
        ));
    }
    match word_to_u64(&bytes[..32])? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(PoidhError::RpcDecode(
            "Invalid ABI bool word (expected 0 or 1).".into(),
        )),
    }
}

pub(crate) fn decode_participants_count_abi(bytes: &[u8]) -> Result<usize, PoidhError> {
    if bytes.len() < 64 {
        return Err(PoidhError::RpcDecode(
            "getParticipants response truncated.".into(),
        ));
    }
    let offset = usize::try_from(word_to_u64(&bytes[0..32])?)
        .map_err(|_| PoidhError::RpcDecode("getParticipants offset overflow.".into()))?;
    let len_end = offset
        .checked_add(32)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| PoidhError::RpcDecode("getParticipants offset out of bounds.".into()))?;
    let count = usize::try_from(word_to_u64(&bytes[offset..len_end])?)
        .map_err(|_| PoidhError::RpcDecode("getParticipants length overflow.".into()))?;
    let needed = count
        .checked_mul(32)
        .and_then(|n| len_end.checked_add(n))
        .ok_or_else(|| PoidhError::RpcDecode("getParticipants array overflow.".into()))?;
    if needed > bytes.len() {
        return Err(PoidhError::RpcDecode(
            "getParticipants array truncated.".into(),
        ));
    }
    Ok(count)
}

/// Decodes `PoidhV3.claims(uint256)` tuple:
/// `(uint256 id, address issuer, uint256 bountyId, address bountyIssuer, string name, string description, uint256 createdAt, bool accepted)`.
pub fn decode_claim_tuple(bytes: &[u8]) -> Result<OnChainClaim, PoidhError> {
    if bytes.len() < 8 * 32 {
        return Err(PoidhError::RpcDecode(
            "Claim ABI response shorter than 8 words.".into(),
        ));
    }
    Ok(OnChainClaim {
        id: word_to_u64(&bytes[0..32])?,
        issuer: word_to_address(&bytes[32..64])?,
        bounty_id: word_to_u64(&bytes[64..96])?,
        bounty_issuer: word_to_address(&bytes[96..128])?,
        name: decode_abi_string(bytes, &bytes[128..160])?,
        description: decode_abi_string(bytes, &bytes[160..192])?,
        created_at: word_to_u64(&bytes[192..224])?,
        accepted: decode_bool_word(&bytes[224..256])?,
    })
}

/// Decodes `PoidhV3.getClaimsByBountyId(uint256, uint256)` returning non-empty claims only.
pub fn decode_claims_array(bytes: &[u8]) -> Result<Vec<OnChainClaim>, PoidhError> {
    if bytes.len() < 64 {
        return Err(PoidhError::RpcDecode(
            "Claims array ABI response truncated.".into(),
        ));
    }
    let arr_off = usize::try_from(word_to_u64(&bytes[0..32])?)
        .map_err(|_| PoidhError::RpcDecode("Claims array offset overflow.".into()))?;
    let len_end = arr_off
        .checked_add(32)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| PoidhError::RpcDecode("Claims array offset out of bounds.".into()))?;
    let len = usize::try_from(word_to_u64(&bytes[arr_off..len_end])?)
        .map_err(|_| PoidhError::RpcDecode("Claims array length overflow.".into()))?;
    if len > 64 {
        return Err(PoidhError::RpcDecode(
            "Claims array exceeds 64-item cap.".into(),
        ));
    }
    let elems_base = len_end;
    let offsets_end = len
        .checked_mul(32)
        .and_then(|n| elems_base.checked_add(n))
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| PoidhError::RpcDecode("Claims element offsets truncated.".into()))?;
    let _ = offsets_end;
    let mut claims = Vec::with_capacity(len);
    for i in 0..len {
        let word_start = elems_base + i * 32;
        let rel = usize::try_from(word_to_u64(&bytes[word_start..word_start + 32])?)
            .map_err(|_| PoidhError::RpcDecode("Claim element offset overflow.".into()))?;
        let elem_start = elems_base
            .checked_add(rel)
            .filter(|&s| s < bytes.len())
            .ok_or_else(|| PoidhError::RpcDecode("Claim element offset out of bounds.".into()))?;
        let claim = decode_claim_tuple(&bytes[elem_start..])?;
        if claim.issuer != ZERO_ADDRESS {
            claims.push(claim);
        }
    }
    Ok(claims)
}

/// Decodes `PoidhV3.bounties(uint256)` tuple:
/// `(uint256 id, address issuer, string name, string description, uint256 amount, address claimer, uint256 createdAt, uint256 claimId)`.
pub fn decode_bounty_tuple(bytes: &[u8]) -> Result<OnChainBounty, PoidhError> {
    if bytes.len() < 8 * 32 {
        return Err(PoidhError::RpcDecode(
            "Bounty ABI response shorter than 8 words.".into(),
        ));
    }
    Ok(OnChainBounty {
        id: word_to_u64(&bytes[0..32])?,
        issuer: word_to_address(&bytes[32..64])?,
        name: decode_abi_string(bytes, &bytes[64..96])?,
        description: decode_abi_string(bytes, &bytes[96..128])?,
        amount_wei: u256_be_to_decimal(&bytes[128..160]),
        claimer: word_to_address(&bytes[160..192])?,
        created_at: word_to_u64(&bytes[192..224])?,
        claim_id: word_to_u64(&bytes[224..256])?,
    })
}

/// Decodes `PoidhV3.bountyVotingTracker(uint256)` tuple `(uint256 yes, uint256 no, uint256 deadline)`.
pub fn decode_voting_tracker(bytes: &[u8]) -> Result<OnChainVoteTracker, PoidhError> {
    if bytes.len() < 3 * 32 {
        return Err(PoidhError::RpcDecode(
            "Voting tracker ABI response shorter than 3 words.".into(),
        ));
    }
    Ok(OnChainVoteTracker {
        yes_wei: u256_be_to_decimal(&bytes[0..32]),
        no_wei: u256_be_to_decimal(&bytes[32..64]),
        deadline_unix: word_to_u64(&bytes[64..96])?,
    })
}

fn resolve_rpc_endpoint(
    network: PoidhNetwork,
    policy: &PoidhRpcPolicy,
) -> Result<String, PoidhError> {
    let raw = policy
        .rpc_url_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| network.default_rpc_url());
    let parsed =
        Url::parse(raw).map_err(|_| PoidhError::Blocked("Invalid POIDH RPC URL.".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PoidhError::Blocked(
            "POIDH RPC URL must not embed credentials.".into(),
        ));
    }
    if policy.allow_loopback_rpc_for_test {
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(PoidhError::Blocked("Unsupported test RPC scheme.".into()));
        }
        return Ok(parsed.as_str().to_string());
    }
    if parsed.scheme() != "https" || is_private_or_loopback_host(parsed.host_str().unwrap_or("")) {
        return Err(PoidhError::Blocked(
            "POIDH RPC endpoint must be a public https:// host.".into(),
        ));
    }
    Ok(parsed.as_str().to_string())
}

pub(crate) async fn send_rpc_batch(
    network: PoidhNetwork,
    policy: &PoidhRpcPolicy,
    batch: Vec<Value>,
) -> Result<(String, bool, HashMap<u64, Value>), PoidhError> {
    let use_tor = policy.enforce_egress("POIDH RPC read blocked by security policy.")?;
    let endpoint = resolve_rpc_endpoint(network, policy)?;
    let (client, _tor) = policy.build_http_client(
        use_tor,
        15,
        "Regents-Cloak-POIDH/2",
        "Start Tor before reading on-chain POIDH v3 state.",
    )?;
    let mut resp = client
        .post(&endpoint)
        .header("Accept", "application/json")
        .json(&batch)
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("POIDH RPC request failed: {e}")))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(PoidhError::RpcUnavailable(format!(
            "POIDH RPC returned HTTP {status}."
        )));
    }
    let body = read_bounded_bytes(&mut resp, MAX_RPC_RESPONSE_BYTES)
        .await
        .map_err(|e| match e {
            BoundedReadError::Oversized => {
                PoidhError::RpcDecode("POIDH RPC response exceeded 512 KiB.".into())
            }
            BoundedReadError::Transport => {
                PoidhError::RpcUnavailable("POIDH RPC stream interrupted.".into())
            }
        })?;
    let items: Vec<Value> = serde_json::from_slice(&body).map_err(|e| {
        PoidhError::RpcDecode(format!("Invalid POIDH JSON-RPC batch response: {e}"))
    })?;
    let mut by_id = HashMap::with_capacity(items.len());
    for item in items {
        if let Some(id) = item.get("id").and_then(Value::as_u64) {
            by_id.insert(id, item);
        }
    }
    Ok((endpoint, use_tor, by_id))
}

pub(crate) fn extract_result_hex(
    by_id: &HashMap<u64, Value>,
    id: u64,
    label: &str,
) -> Result<String, PoidhError> {
    let entry = by_id
        .get(&id)
        .ok_or_else(|| PoidhError::RpcDecode(format!("Missing JSON-RPC response for {label}.")))?;
    if let Some(err) = entry.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("RPC error");
        return Err(PoidhError::RpcUnavailable(format!(
            "{label} RPC error: {msg}"
        )));
    }
    entry
        .get("result")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| PoidhError::RpcDecode(format!("Missing hex result for {label}.")))
}

pub(crate) fn verify_rpc_chain_id(
    by_id: &HashMap<u64, Value>,
    expected: u64,
) -> Result<(), PoidhError> {
    let hex_chain = extract_result_hex(by_id, 1, "eth_chainId")?;
    let trimmed = hex_chain
        .trim()
        .strip_prefix("0x")
        .ok_or_else(|| PoidhError::RpcDecode("Invalid eth_chainId hex.".into()))?;
    let actual = u64::from_str_radix(trimmed, 16)
        .map_err(|_| PoidhError::RpcDecode("Unparseable eth_chainId.".into()))?;
    if actual != expected {
        return Err(PoidhError::RpcDecode(format!(
            "RPC chain ID mismatch: expected {expected}, got {actual}."
        )));
    }
    Ok(())
}

pub(crate) fn opt_hex_bytes(by_id: &HashMap<u64, Value>, id: u64, label: &str) -> Option<Vec<u8>> {
    extract_result_hex(by_id, id, label)
        .ok()
        .and_then(|h| decode_hex_result(&h).ok())
}

/// Verifies a canonical POIDH v3 bounty against live on-chain contract state via `eth_call`.
pub async fn verify_bounty_on_chain(
    id: &PoidhCanonicalId,
    expected: Option<&PoidhExpectedSnapshot>,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhChainVerification, PoidhError> {
    let to = id.contract_address.as_str();
    let call = |rpc_id: u64, data: String| json!({"jsonrpc": "2.0", "id": rpc_id, "method": "eth_call", "params": [{"to": to, "data": data}, "latest"]});
    let batch = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": []}),
        call(2, encode_uint256_call("bounties(uint256)", id.contract_id)),
        call(
            3,
            encode_uint256_call("bountyCurrentVotingClaim(uint256)", id.contract_id),
        ),
        call(
            4,
            encode_uint256_call("bountyVotingTracker(uint256)", id.contract_id),
        ),
        call(5, encode_empty_call("MIN_BOUNTY_AMOUNT()")),
        call(6, encode_empty_call("MIN_CONTRIBUTION()")),
        call(
            7,
            encode_uint256_call("everHadExternalContributor(uint256)", id.contract_id),
        ),
        call(
            8,
            encode_uint256_call("getParticipants(uint256)", id.contract_id),
        ),
    ];
    let (rpc_endpoint, verified_via_tor, by_id) = send_rpc_batch(id.network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, id.chain_id)?;

    let mut out = PoidhChainVerification {
        status: PoidhVerificationStatus::NotFound,
        network: id.network,
        chain_id: id.chain_id,
        number: id.number,
        contract_id: id.contract_id,
        contract_address: id.contract_address.clone(),
        rpc_endpoint,
        verified_via_tor,
        checked_at_utc: Utc::now().to_rfc3339(),
        on_chain_stage: None,
        on_chain_issuer: None,
        on_chain_amount_wei: None,
        on_chain_amount_eth: None,
        on_chain_claimer: None,
        on_chain_claim_id: None,
        voting_claim_id: None,
        vote_tracker: None,
        min_bounty_wei: opt_hex_bytes(&by_id, 5, "MIN_BOUNTY_AMOUNT")
            .and_then(|b| decode_uint256_word(&b).ok()),
        min_contribution_wei: opt_hex_bytes(&by_id, 6, "MIN_CONTRIBUTION")
            .and_then(|b| decode_uint256_word(&b).ok()),
        ever_had_external_contributor: opt_hex_bytes(&by_id, 7, "everHadExternalContributor")
            .and_then(|b| decode_bool_word(&b).ok()),
        participant_count: opt_hex_bytes(&by_id, 8, "getParticipants")
            .and_then(|b| decode_participants_count_abi(&b).ok())
            .map(|n| n as u64),
        mismatches: Vec::new(),
    };

    let bounty_bytes = decode_hex_result(&extract_result_hex(&by_id, 2, "bounties")?)?;
    if bounty_bytes.is_empty() {
        out.mismatches
            .push("Bounty not found on POIDH v3 contract.".into());
        return Ok(out);
    }
    let bounty = decode_bounty_tuple(&bounty_bytes)?;
    if bounty.issuer == ZERO_ADDRESS || bounty.id != id.contract_id {
        out.mismatches
            .push("Bounty ID does not exist on the v3 contract.".into());
        return Ok(out);
    }

    let voting_claim_id = opt_hex_bytes(&by_id, 3, "bountyCurrentVotingClaim").and_then(|b| {
        (b.len() >= 32)
            .then(|| word_to_u64(&b[..32]).ok())
            .flatten()
    });
    let vote_tracker = opt_hex_bytes(&by_id, 4, "bountyVotingTracker")
        .and_then(|b| decode_voting_tracker(&b).ok());

    let stage = if bounty.claimer.eq_ignore_ascii_case(&bounty.issuer) {
        OnChainBountyStage::Canceled
    } else if bounty.claimer != ZERO_ADDRESS {
        OnChainBountyStage::Accepted
    } else if voting_claim_id.unwrap_or(0) > 0 {
        OnChainBountyStage::Voting
    } else {
        OnChainBountyStage::Open
    };

    if let Some(exp) = expected {
        if let Some(exp_issuer) = exp
            .issuer
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !exp_issuer.eq_ignore_ascii_case(&bounty.issuer)
        {
            out.mismatches.push(format!(
                "Issuer mismatch: indexed {exp_issuer} vs on-chain {}.",
                bounty.issuer
            ));
        }
        if let Some(exp_wei) = exp
            .amount_wei
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && exp_wei != bounty.amount_wei
        {
            out.mismatches.push(format!(
                "Reward mismatch: indexed {} vs on-chain {}.",
                format_wei_exact(exp_wei),
                format_wei_exact(&bounty.amount_wei)
            ));
        }
        if let Some(exp_stage) = exp
            .stage
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let stage_ok = match exp_stage.to_ascii_lowercase().as_str() {
                "open" => Some(stage == OnChainBountyStage::Open),
                "voting" | "unresolved vote" => Some(stage == OnChainBountyStage::Voting),
                "accepted" => Some(stage == OnChainBountyStage::Accepted),
                "canceled" | "cancelled" => Some(stage == OnChainBountyStage::Canceled),
                "completed" => Some(matches!(
                    stage,
                    OnChainBountyStage::Accepted | OnChainBountyStage::Canceled
                )),
                _ => None,
            };
            match stage_ok {
                Some(true) => {}
                Some(false) => out.mismatches.push(format!(
                    "Status mismatch: indexed '{exp_stage}' vs on-chain '{}'.",
                    stage.as_str()
                )),
                None => out.mismatches.push(format!(
                    "Status mismatch: unrecognized indexed stage '{exp_stage}' vs on-chain '{}'.",
                    stage.as_str()
                )),
            }
        }
    }

    out.status = if out.mismatches.is_empty() {
        PoidhVerificationStatus::Verified
    } else {
        PoidhVerificationStatus::Mismatch
    };
    out.on_chain_stage = Some(stage);
    out.on_chain_amount_eth = Some(format_wei_exact(&bounty.amount_wei));
    out.on_chain_issuer = Some(bounty.issuer);
    out.on_chain_amount_wei = Some(bounty.amount_wei);
    out.on_chain_claimer = Some(bounty.claimer);
    out.on_chain_claim_id = Some(bounty.claim_id);
    out.voting_claim_id = voting_claim_id;
    out.vote_tracker = vote_tracker;
    Ok(out)
}

/// Reads pull-payment `pendingWithdrawals(address)` from the POIDH v3 contract (strictly read-only).
pub async fn query_pending_withdrawals(
    network: PoidhNetwork,
    address: &str,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhPendingWithdrawal, PoidhError> {
    let call_data = encode_address_call("pendingWithdrawals(address)", address)?;
    let contract = network.v3_core_contract();
    let batch = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": []}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{"to": contract, "data": call_data}, "latest"]}),
    ];
    let (rpc_endpoint, verified_via_tor, by_id) = send_rpc_batch(network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, network.chain_id())?;
    let bytes = decode_hex_result(&extract_result_hex(&by_id, 2, "pendingWithdrawals")?)?;
    let amount_wei = decode_uint256_word(&bytes)?;
    let amount_eth = format_wei_exact(&amount_wei);
    let has_withdrawable = amount_wei != "0";
    Ok(PoidhPendingWithdrawal {
        network,
        chain_id: network.chain_id(),
        contract_address: contract.to_string(),
        address: address.to_string(),
        amount_wei,
        amount_eth,
        has_withdrawable,
        rpc_endpoint,
        verified_via_tor,
        checked_at_utc: Utc::now().to_rfc3339(),
    })
}

/// Reads up to 10 on-chain claims for a POIDH v3 bounty via `getClaimsByBountyId(uint256,uint256)`.
pub async fn query_bounty_claims_on_chain(
    id: &PoidhCanonicalId,
    offset: u64,
    policy: &PoidhRpcPolicy,
) -> Result<Vec<OnChainClaim>, PoidhError> {
    let call_data = encode_uint256_uint256_call(
        "getClaimsByBountyId(uint256,uint256)",
        id.contract_id,
        offset,
    );
    let batch = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": []}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{"to": &id.contract_address, "data": call_data}, "latest"]}),
    ];
    let (_, _, by_id) = send_rpc_batch(id.network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, id.chain_id)?;
    let bytes = decode_hex_result(&extract_result_hex(&by_id, 2, "getClaimsByBountyId")?)?;
    decode_claims_array(&bytes)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhEthUsdQuote {
    pub network: PoidhNetwork,
    pub price_usd: f64,
    pub updated_at_unix: u64,
    pub aggregator_address: String,
    pub verified_via_tor: bool,
}

type EthUsdCacheMap = HashMap<(PoidhNetwork, bool), (Instant, PoidhEthUsdQuote)>;

static ETH_USD_CACHE: OnceLock<Mutex<EthUsdCacheMap>> = OnceLock::new();

const ETH_USD_CACHE_TTL: Duration = Duration::from_secs(300);
const CHAINLINK_MAX_STALE_SECS: u64 = 7_200;

fn chainlink_eth_usd_aggregator(network: PoidhNetwork) -> &'static str {
    match network {
        PoidhNetwork::Ethereum => "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419",
        PoidhNetwork::Base => "0x71041dddad3595F9CEd3DCCCFBe3D1F4b0a16Bb7",
        PoidhNetwork::Arbitrum => "0x639Fe6ab55C921f74e7fac1ee960C0B6293ba612",
    }
}

/// Decodes Chainlink AggregatorV3 `latestRoundData()` tuple `(roundId, answer, startedAt, updatedAt, answeredInRound)`.
pub fn decode_chainlink_eth_usd_round(bytes: &[u8]) -> Result<(f64, u64), PoidhError> {
    if bytes.len() < 5 * 32 {
        return Err(PoidhError::RpcDecode(
            "Chainlink latestRoundData response shorter than 5 words.".into(),
        ));
    }
    // int256 answer: reject negative or zero prices (MSB bit set in two's complement).
    if (bytes[32] & 0x80) != 0 {
        return Err(PoidhError::RpcDecode(
            "Chainlink ETH/USD price was negative.".into(),
        ));
    }
    let answer_str = u256_be_to_decimal(&bytes[32..64]);
    let answer_u128 = answer_str.parse::<u128>().map_err(|_| {
        PoidhError::RpcDecode("Chainlink ETH/USD answer exceeded numeric bounds.".into())
    })?;
    if answer_u128 == 0 {
        return Err(PoidhError::RpcDecode(
            "Chainlink ETH/USD price was zero.".into(),
        ));
    }
    let updated_at = word_to_u64(&bytes[96..128])?;
    let price_usd = (answer_u128 as f64) / 100_000_000.0;
    if !price_usd.is_finite() || price_usd <= 0.0 || price_usd > 1_000_000.0 {
        return Err(PoidhError::RpcDecode(
            "Chainlink ETH/USD price was outside sanity range.".into(),
        ));
    }
    Ok((price_usd, updated_at))
}

/// Queries live on-chain Chainlink `ETH/USD` price (8 decimals) with a 5-minute TTL cache.
pub async fn query_eth_usd_price(
    network: PoidhNetwork,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhEthUsdQuote, PoidhError> {
    let use_tor = policy.enforce_egress("Price oracle reads are blocked by security policy.")?;
    let cache = ETH_USD_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cache_key = (network, use_tor);
    if policy.rpc_url_override.is_none()
        && let Ok(guard) = cache.lock()
        && let Some((ts, quote)) = guard.get(&cache_key)
        && ts.elapsed() < ETH_USD_CACHE_TTL
    {
        return Ok(quote.clone());
    }
    let feed = chainlink_eth_usd_aggregator(network);
    let batch = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": []}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{"to": feed, "data": "0xfeaf968c"}, "latest"]}),
    ];
    let (_, verified_via_tor, by_id) = send_rpc_batch(network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, network.chain_id())?;
    let bytes = decode_hex_result(&extract_result_hex(&by_id, 2, "latestRoundData")?)?;
    let (price_usd, updated_at_unix) = decode_chainlink_eth_usd_round(&bytes)?;
    let now_unix = Utc::now().timestamp().max(0) as u64;
    if !policy.allow_loopback_rpc_for_test
        && now_unix.saturating_sub(updated_at_unix) > CHAINLINK_MAX_STALE_SECS
    {
        return Err(PoidhError::RpcDecode(
            "Chainlink ETH/USD oracle price is stale.".into(),
        ));
    }
    let quote = PoidhEthUsdQuote {
        network,
        price_usd,
        updated_at_unix,
        aggregator_address: feed.to_string(),
        verified_via_tor,
    };
    if policy.rpc_url_override.is_none()
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(cache_key, (Instant::now(), quote.clone()));
    }
    Ok(quote)
}
