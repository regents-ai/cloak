//! Tor-only live STARFISH V2 on-chain state reader, 4-chain ERC-8810 PQ recovery
//! coverage inspector, and real Keccak-256 CreateX/CREATE2 vanity salt miner.
//!
//! All external RPC calls enforce `via_tor = true` over Cloak's isolated Tor SOCKS5
//! resolver (`TorSocksResolver`), fail closed on `LocalOnly` / offline / missing Tor,
//! enforce `<= 1 MiB` response caps with redirects disabled, and support race-free
//! cancellation through `work_http::InFlightRegistry`.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::regents_work::validate_tor_socks_proxy;
use crate::security_profile::SecurityProfile;
use crate::starfish::{STARFISH_MAINNET_LANDER, has_forbidden_control_or_bidi};
use crate::taskmarket_tempo::TorSocksResolver;
use crate::work_http::{self, BoundedReadError, CancelGuard, InFlightRegistry};

pub const STARFISH_SEATS_V2: &str = "0x000000000001d9435df37952cec1fa0745303698";
pub const ERC8810_PQ_REGISTRY: &str = "0x0000000000002128fD14004c9f5EA831e93f2022";
pub const CREATEX_FACTORY: &str = "0xba5Ed099633D3B313e4D5F7bdc1305d3c28ba5Ed";
pub const TACIT_SALT_DEPLOYER: &str = "0x68575b073de49a94e3e3acf6f3a0d6e3b66267c7";

pub const MAX_RPC_RESPONSE_BYTES: usize = 1_048_576;
pub const MAX_VANITY_ITERATIONS: u32 = 250_000;
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const UNIT_SCALE: u64 = 100_000_000;
const MISSING_TOR_MSG: &str =
    "Start Cloak's Tor transport first. STARFISH and ERC-8810 reads never connect over clearnet.";

/// Keccak-256 of CreateX's CREATE3 proxy init code (`67363d3d37363d34f03d5260086018f3`).
pub const CREATEX_PROXY_INIT_HASH: [u8; 32] = [
    0x21, 0xc3, 0x5d, 0xbe, 0x1b, 0x34, 0x4a, 0x24, 0x88, 0xcf, 0x33, 0x21, 0xd6, 0xce, 0x54, 0x2f,
    0x8e, 0x9f, 0x30, 0x55, 0x44, 0xff, 0x09, 0xe4, 0x99, 0x3a, 0x62, 0x31, 0x9a, 0x49, 0x7c, 0x1f,
];

const ETH_RPCS: &[&str] = &[
    "https://ethereum-rpc.publicnode.com",
    "https://eth.drpc.org",
    "https://ethereum-json-rpc.stakely.io",
];

const PQ_CHAINS: &[(u64, &str, &[&str])] = &[
    (1, "Ethereum", ETH_RPCS),
    (
        8453,
        "Base",
        &[
            "https://base-rpc.publicnode.com",
            "https://base.drpc.org",
            "https://mainnet.base.org",
        ],
    ),
    (
        42161,
        "Arbitrum One",
        &[
            "https://arbitrum-one-rpc.publicnode.com",
            "https://arbitrum.drpc.org",
            "https://arb1.arbitrum.io/rpc",
        ],
    ),
    (
        10,
        "OP Mainnet",
        &[
            "https://optimism-rpc.publicnode.com",
            "https://optimism.drpc.org",
            "https://mainnet.optimism.io",
        ],
    ),
];

static IN_FLIGHT: LazyLock<InFlightRegistry> = LazyLock::new(InFlightRegistry::new);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarfishLiveError {
    pub code: &'static str,
    pub message: String,
}

impl StarfishLiveError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for StarfishLiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StarfishLiveError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StarfishLivePool {
    pub symbol: String,
    pub pool_units: u64,
    pub shares_units: u64,
    pub cap_units: Option<u64>,
    pub pool_formatted: String,
    pub cap_formatted: String,
    pub utilization_bps: Option<u16>,
    pub share_price_e6: u64,
    pub share_price_formatted: String,
    pub yield_formatted: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StarfishLiveSnapshot {
    pub fetched_at_unix: u64,
    pub rpc_host: String,
    pub height: u64,
    pub last_landed_unix: u64,
    pub last_block_time_unix: u64,
    pub queued: u64,
    pub queue_done: u64,
    pub pending_queue: u64,
    pub ziren_active: bool,
    pub sp1_active: bool,
    pub dropping_verifier: Option<u8>,
    pub drop_at_unix: u64,
    pub retired: bool,
    pub successor: Option<String>,
    pub frozen: bool,
    pub stuck: bool,
    pub backlogged: bool,
    pub seats_epoch: u64,
    pub staked_seats: u64,
    pub total_draw_seats: u64,
    pub house_retired: bool,
    pub current_leader: String,
    pub pools: Vec<StarfishLivePool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PqChainStatus {
    pub chain_id: u64,
    pub chain_name: String,
    pub rpc_host: String,
    pub status: String,
    pub registered: bool,
    pub permanent: bool,
    pub contested: bool,
    pub key_authorized: bool,
    pub account_kind: String,
    pub algorithm: String,
    pub commitment: Option<String>,
    pub rotation_hash: Option<String>,
    pub registered_at_unix: u64,
    pub updated_at_unix: u64,
    pub contested_at_unix: u64,
    pub nonce: u64,
    pub error: Option<String>,
}

impl PqChainStatus {
    fn error_row(chain_id: u64, chain_name: &str, rpc_host: String, error: String) -> Self {
        Self {
            chain_id,
            chain_name: chain_name.into(),
            rpc_host,
            status: "error".into(),
            registered: false,
            permanent: false,
            contested: false,
            key_authorized: false,
            account_kind: "Unknown".into(),
            algorithm: "None".into(),
            commitment: None,
            rotation_hash: None,
            registered_at_unix: 0,
            updated_at_unix: 0,
            contested_at_unix: 0,
            nonce: 0,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PqCoverageReport {
    pub account: String,
    pub registry: String,
    pub fetched_at_unix: u64,
    pub protected_count: u8,
    pub total_chains: u8,
    pub contested_count: u8,
    pub chains: Vec<PqChainStatus>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VanityScheme {
    TacitCreate3,
    CreatexCreate2,
    Eip1014Create2,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VanityMineRequest {
    pub scheme: VanityScheme,
    pub deployer: Option<String>,
    pub factory: Option<String>,
    pub init_code_hash: Option<String>,
    #[serde(default = "default_mainnet_chain_id")]
    pub chain_id: u64,
    #[serde(default)]
    pub start_nonce: u64,
    #[serde(default = "default_iterations")]
    pub iterations: u32,
}

fn default_mainnet_chain_id() -> u64 {
    1
}

fn default_iterations() -> u32 {
    50_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VanityBatchResult {
    pub scheme: VanityScheme,
    pub salt: String,
    pub predicted_address: String,
    pub leading_zero_bits: u8,
    pub leading_zero_bytes: u8,
    pub total_zero_bytes: u8,
    pub calldata_gas_saved: u32,
    pub iterations_run: u32,
    pub next_nonce: u64,
    pub elapsed_ms: u64,
}

pub fn cancel_live_request(request_id: &str) {
    IN_FLIGHT.cancel(request_id);
}

pub fn keccak256(data: &[u8]) -> [u8; 32] {
    crate::credentials::keccak256(data)
}

pub fn abi_selector(signature: &str) -> [u8; 4] {
    let hash = keccak256(signature.as_bytes());
    [hash[0], hash[1], hash[2], hash[3]]
}

pub fn eip55_checksum(address: &[u8; 20]) -> String {
    crate::credentials::to_eip55_checksum(address)
}

fn parse_fixed_hex<const N: usize>(
    raw: &str,
    allow_zero: bool,
    fmt_err: &str,
    zero_err: &str,
) -> Result<[u8; N], String> {
    if has_forbidden_control_or_bidi(raw) {
        return Err("Remove hidden control or bidirectional override characters.".into());
    }
    let trimmed = raw.trim();
    let body = trimmed
        .strip_prefix("0x")
        .ok_or_else(|| fmt_err.to_string())?;
    if body.len() != N * 2 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fmt_err.to_string());
    }
    let raw_bytes = hex::decode(body).map_err(|_| fmt_err.to_string())?;
    let mut out = [0u8; N];
    out.copy_from_slice(&raw_bytes);
    if !allow_zero && out == [0u8; N] {
        return Err(zero_err.to_string());
    }
    Ok(out)
}

pub fn parse_address_strict(raw: &str, allow_zero: bool) -> Result<[u8; 20], String> {
    let addr = parse_fixed_hex::<20>(
        raw,
        allow_zero,
        "Enter a 42-character 0x Ethereum address.",
        "Zero address is not allowed here.",
    )?;
    let trimmed = raw.trim();
    let body = &trimmed[2..];
    let has_lower = body.bytes().any(|b| (b'a'..=b'f').contains(&b));
    let has_upper = body.bytes().any(|b| (b'A'..=b'F').contains(&b));
    if has_lower && has_upper && eip55_checksum(&addr) != trimmed {
        return Err("Address failed EIP-55 mixed-case checksum verification.".into());
    }
    Ok(addr)
}

pub fn parse_bytes32_strict(raw: &str, allow_zero: bool) -> Result<[u8; 32], String> {
    parse_fixed_hex::<32>(
        raw,
        allow_zero,
        "Enter a 66-character 0x bytes32 hex value.",
        "Placeholder all-zero initCodeHash is rejected; enter a real keccak256(initCode).",
    )
}

pub fn enforce_tor_policy(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<(), StarfishLiveError> {
    if offline_session_enforced || profile == SecurityProfile::LocalOnly {
        return Err(StarfishLiveError::new(
            "starfish_offline_blocked",
            "On-chain Tor reads are paused while Local only / Offline mode is active.",
        ));
    }
    validate_tor_socks_proxy(true, tor_socks_proxy, MISSING_TOR_MSG)
        .map_err(|m| StarfishLiveError::new("starfish_needs_tor", m))
}

pub fn validate_rpc_url(url: &str) -> Result<String, StarfishLiveError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| StarfishLiveError::new("starfish_invalid_rpc", "Invalid RPC URL."))?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(StarfishLiveError::new(
            "starfish_invalid_rpc",
            "RPC URL must be credential-free HTTPS.",
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let allowed = PQ_CHAINS
        .iter()
        .flat_map(|(_, _, urls)| *urls)
        .filter_map(|u| u.strip_prefix("https://").and_then(|s| s.split('/').next()))
        .any(|h| h == host);
    if !allowed {
        return Err(StarfishLiveError::new(
            "starfish_invalid_rpc",
            "RPC host is not on Cloak's read-only allowlist.",
        ));
    }
    Ok(host)
}

fn encode_call(sig: &str, words: &[[u8; 32]]) -> String {
    let mut raw = Vec::with_capacity(4 + words.len() * 32);
    raw.extend_from_slice(&abi_selector(sig));
    for word in words {
        raw.extend_from_slice(word);
    }
    format!("0x{}", hex::encode(raw))
}

fn word_u64(v: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[24..32].copy_from_slice(&v.to_be_bytes());
    out
}

fn word_address(addr: &[u8; 20]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[12..32].copy_from_slice(addr);
    out
}

fn decode_hex_bytes(hex_str: &str) -> Result<Vec<u8>, String> {
    let body = hex_str
        .trim()
        .strip_prefix("0x")
        .ok_or_else(|| "RPC result is missing 0x prefix.".to_string())?;
    if body.len() % 2 != 0 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("RPC result contains invalid hex.".to_string());
    }
    hex::decode(body).map_err(|_| "Failed to decode RPC hex result.".to_string())
}

fn word_to_u64(word: &[u8]) -> Result<u64, String> {
    if word.len() != 32 || word[..24].iter().any(|&b| b != 0) {
        return Err("Expected u64-sized 32-byte ABI word.".into());
    }
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&word[24..32]);
    Ok(u64::from_be_bytes(buf))
}

fn decode_u64(hex_str: &str) -> Result<u64, String> {
    word_to_u64(&decode_hex_bytes(hex_str)?)
}

fn decode_addr(hex_str: &str) -> Result<[u8; 20], String> {
    let raw = decode_hex_bytes(hex_str)?;
    if raw.len() != 32 || raw[..12].iter().any(|&b| b != 0) {
        return Err("Expected 32-byte ABI address word.".into());
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&raw[12..32]);
    Ok(out)
}

fn decode_b32(hex_str: &str) -> Result<[u8; 32], String> {
    let raw = decode_hex_bytes(hex_str)?;
    if raw.len() != 32 {
        return Err("Expected 32-byte ABI bytes32 word.".into());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

pub fn format_value_units(units: u64) -> String {
    let whole = units / UNIT_SCALE;
    let frac = units % UNIT_SCALE;
    if frac == 0 {
        return whole.to_string();
    }
    let full = format!("{frac:08}");
    let trimmed = full[..6].trim_end_matches('0');
    if trimmed.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{trimmed}")
    }
}

fn format_share_price_and_yield(
    asset_index: usize,
    pool_units: u64,
    shares_units: u64,
) -> (u64, String, String) {
    let virtual_units: u128 = if asset_index == 0 || asset_index == 3 {
        100_000
    } else {
        100_000_000
    };
    let num = (u128::from(pool_units) + virtual_units) * 1_000_000u128;
    let den = u128::from(shares_units) + virtual_units;
    let price_e6 = (num / den).min(u128::from(u64::MAX)) as u64;
    let price_formatted = format!("{}.{:06}", price_e6 / 1_000_000, price_e6 % 1_000_000);

    let delta_e6 = i128::from(price_e6) - 1_000_000i128;
    let sign = if delta_e6 > 0 {
        "+"
    } else if delta_e6 < 0 {
        "-"
    } else {
        ""
    };
    let abs_e4 = delta_e6.unsigned_abs();
    let yield_formatted = format!("{sign}{}.{:04}%", abs_e4 / 10_000, abs_e4 % 10_000);
    (price_e6, price_formatted, yield_formatted)
}

pub fn build_starfish_live_batch() -> Value {
    const BLOCK_SIGS: &[&str] = &[
        "height()",
        "lastLanded()",
        "lastTime()",
        "queued()",
        "queueDone()",
        "disabled()",
        "dropping()",
        "dropAt()",
        "successor()",
        "frozen()",
        "stuck()",
        "backlogged()",
        "caps()",
    ];
    const SEAT_SIGS: &[&str] = &[
        "epoch()",
        "seats()",
        "draw()",
        "leader()",
        "houseGoneFrom()",
    ];
    let calls = BLOCK_SIGS
        .iter()
        .map(|s| (STARFISH_MAINNET_LANDER, encode_call(s, &[])))
        .chain((1..=4).map(|i| {
            (
                STARFISH_MAINNET_LANDER,
                encode_call("pools(bytes32)", &[word_u64(i)]),
            )
        }))
        .chain(
            SEAT_SIGS
                .iter()
                .map(|s| (STARFISH_SEATS_V2, encode_call(s, &[]))),
        );
    Value::Array(
        calls
            .enumerate()
            .map(|(idx, (to, data))| {
                json!({
                    "jsonrpc": "2.0",
                    "id": idx + 1,
                    "method": "eth_call",
                    "params": [{ "to": to, "data": data }, "latest"]
                })
            })
            .collect(),
    )
}

fn extract_batch_results(body: &[u8], expected_len: usize) -> Result<Vec<String>, String> {
    let items: Vec<Value> = serde_json::from_slice(body)
        .map_err(|_| "RPC returned malformed JSON-RPC batch.".to_string())?;
    if items.len() != expected_len {
        return Err(format!(
            "RPC batch returned {} responses; expected {expected_len}.",
            items.len()
        ));
    }
    let mut ordered = vec![None; expected_len];
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_u64)
            .filter(|&id| id > 0 && id as usize <= expected_len)
            .ok_or_else(|| "RPC batch response id missing or out of range.".to_string())?;
        if let Some(err) = item.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("RPC call reverted");
            return Err(format!("RPC error on call #{id}: {msg}"));
        }
        let res = item
            .get("result")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("RPC response #{id} missing hex result."))?;
        let slot = &mut ordered[(id - 1) as usize];
        if slot.is_some() {
            return Err("RPC batch returned duplicate id.".into());
        }
        *slot = Some(res.to_string());
    }
    ordered
        .into_iter()
        .map(|o| o.ok_or_else(|| "RPC batch missing expected id.".to_string()))
        .collect()
}

pub fn decode_starfish_live_batch(
    results: &[String],
    rpc_host: &str,
    fetched_at_unix: u64,
) -> Result<StarfishLiveSnapshot, String> {
    if results.len() != 22 {
        return Err("Expected 22 STARFISH eth_call results.".into());
    }
    let queued = decode_u64(&results[3])?;
    let queue_done = decode_u64(&results[4])?;
    let disabled = decode_u64(&results[5])? as u8;
    let dropping_raw = decode_u64(&results[6])? as u8;
    let successor_bytes = decode_addr(&results[8])?;
    let caps_word = decode_b32(&results[12])?;

    let mut pools = Vec::with_capacity(4);
    for (idx, symbol) in ["ETH", "TAC", "DAI", "wstETH"].iter().enumerate() {
        let raw_pool = decode_hex_bytes(&results[13 + idx])?;
        if raw_pool.len() != 64 {
            return Err("Expected 64-byte ABI response from pools(bytes32).".into());
        }
        let pool_units = word_to_u64(&raw_pool[..32])?;
        let shares_units = word_to_u64(&raw_pool[32..64])?;
        let mut cap_buf = [0u8; 8];
        cap_buf.copy_from_slice(&caps_word[idx * 8..(idx + 1) * 8]);
        let cap_raw = u64::from_be_bytes(cap_buf);
        let cap_units = (cap_raw != u64::MAX).then_some(cap_raw);
        let utilization_bps = cap_units.map(|cap| {
            if cap == 0 {
                10_000
            } else {
                ((u128::from(pool_units) * 10_000u128) / u128::from(cap)).min(10_000) as u16
            }
        });
        let (share_price_e6, share_price_formatted, yield_formatted) =
            format_share_price_and_yield(idx, pool_units, shares_units);
        pools.push(StarfishLivePool {
            symbol: (*symbol).into(),
            pool_units,
            shares_units,
            cap_units,
            pool_formatted: format_value_units(pool_units),
            cap_formatted: cap_units
                .map(format_value_units)
                .unwrap_or_else(|| "Uncapped".into()),
            utilization_bps,
            share_price_e6,
            share_price_formatted,
            yield_formatted,
        });
    }

    let seats_epoch = decode_u64(&results[17])?;
    let leader_bytes = decode_addr(&results[20])?;
    let house_gone_from = decode_u64(&results[21])?;
    let retired = successor_bytes != [0u8; 20];

    Ok(StarfishLiveSnapshot {
        fetched_at_unix,
        rpc_host: rpc_host.into(),
        height: decode_u64(&results[0])?,
        last_landed_unix: decode_u64(&results[1])?,
        last_block_time_unix: decode_u64(&results[2])?,
        queued,
        queue_done,
        pending_queue: queued.saturating_sub(queue_done),
        ziren_active: (disabled & 1) == 0,
        sp1_active: (disabled & 2) == 0,
        dropping_verifier: dropping_raw.checked_sub(1),
        drop_at_unix: decode_u64(&results[7])?,
        retired,
        successor: retired.then(|| eip55_checksum(&successor_bytes)),
        frozen: decode_u64(&results[9])? != 0,
        stuck: decode_u64(&results[10])? != 0,
        backlogged: decode_u64(&results[11])? != 0,
        seats_epoch,
        staked_seats: decode_u64(&results[18])?,
        total_draw_seats: decode_u64(&results[19])?,
        house_retired: house_gone_from != 0 && house_gone_from <= seats_epoch,
        current_leader: if leader_bytes == [0u8; 20] {
            "Open (anyone may land)".into()
        } else {
            eip55_checksum(&leader_bytes)
        },
        pools,
    })
}

/// Counts chains that are genuinely protected (`registered && !contested`) vs actively contested.
pub fn summarize_pq_coverage_counts(chains: &[PqChainStatus]) -> (u8, u8) {
    let protected = chains
        .iter()
        .filter(|c| c.registered && !c.contested)
        .count() as u8;
    let contested = chains.iter().filter(|c| c.contested).count() as u8;
    (protected, contested)
}

pub fn decode_pq_chain_batch(
    chain_id: u64,
    chain_name: &str,
    rpc_host: &str,
    entry_hex: &str,
    code_hex: &str,
) -> Result<PqChainStatus, String> {
    let raw = decode_hex_bytes(entry_hex)?;
    if raw.len() != 8 * 32 {
        return Err(format!(
            "Expected 256-byte entryOf(address) response; got {} bytes.",
            raw.len()
        ));
    }
    let registered_at_unix = word_to_u64(&raw[64..96])?;
    let contested_at_unix = word_to_u64(&raw[224..256])?;
    let registered = registered_at_unix != 0;
    let contested = contested_at_unix != 0;
    let alg = word_to_u64(&raw[160..192])? as u8;
    let algorithm = match alg {
        0xd1 => "ML-DSA-44".into(),
        0xfa => "Falcon-512".into(),
        0xfb => "Falcon-512 (Keccak)".into(),
        0 => "None".into(),
        other => format!("Type 0x{other:02x}"),
    };
    let code_trimmed = code_hex.trim();
    let code_bytes =
        if code_trimmed.eq_ignore_ascii_case("0x") || code_trimmed.eq_ignore_ascii_case("0x0") {
            Vec::new()
        } else {
            decode_hex_bytes(code_trimmed)?
        };
    let account_kind = if code_bytes.is_empty() {
        "EOA"
    } else if code_bytes.len() == 23
        && code_bytes[0] == 0xef
        && code_bytes[1] == 0x01
        && code_bytes[2] == 0x00
    {
        "EIP-7702"
    } else {
        "Contract"
    };

    Ok(PqChainStatus {
        chain_id,
        chain_name: chain_name.into(),
        rpc_host: rpc_host.into(),
        status: if contested {
            "contested"
        } else if registered {
            "protected"
        } else {
            "unregistered"
        }
        .into(),
        registered,
        permanent: registered && raw[32..64].iter().all(|&b| b == 0),
        contested,
        key_authorized: word_to_u64(&raw[192..224])? == 1,
        account_kind: account_kind.into(),
        algorithm,
        commitment: registered.then(|| format!("0x{}", hex::encode(&raw[0..32]))),
        rotation_hash: registered.then(|| format!("0x{}", hex::encode(&raw[32..64]))),
        registered_at_unix,
        updated_at_unix: word_to_u64(&raw[96..128])?,
        contested_at_unix,
        nonce: word_to_u64(&raw[128..160])?,
        error: None,
    })
}

fn register_in_flight(
    request_id: Option<&str>,
    label: &str,
) -> Result<(tokio::sync::oneshot::Receiver<()>, CancelGuard<'static>), StarfishLiveError> {
    IN_FLIGHT
        .register(request_id, "canceled", "in_progress")
        .map_err(|reason| {
            if reason == "canceled" {
                StarfishLiveError::new("starfish_canceled", format!("{label} canceled."))
            } else {
                StarfishLiveError::new(
                    "starfish_in_progress",
                    format!("{label} with this id is already running."),
                )
            }
        })
}

async fn post_tor_rpc_batch(
    tor: &TorSocksResolver,
    rpc_urls: &[&str],
    payload: &Value,
    expected_len: usize,
) -> Result<(String, Vec<String>), StarfishLiveError> {
    let body_bytes = serde_json::to_vec(payload)
        .map_err(|_| StarfishLiveError::new("starfish_encode", "Failed to serialize RPC batch."))?;
    let mut last_err = StarfishLiveError::new(
        "starfish_rpc_unreachable",
        "No allowlisted Ethereum RPC answered over Tor.",
    );

    for &url in rpc_urls {
        let host = validate_rpc_url(url)?;
        let client = tor.build_http_client(
            true,
            RPC_TIMEOUT,
            None,
            MISSING_TOR_MSG,
            |m| StarfishLiveError::new("starfish_needs_tor", m),
            |m| StarfishLiveError::new("starfish_http_init", m),
        )?;
        let mut resp = match client
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body(body_bytes.clone())
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => {
                last_err = StarfishLiveError::new(
                    "starfish_rpc_unreachable",
                    format!("Tor connection to {host} failed."),
                );
                continue;
            }
        };
        let status = resp.status().as_u16();
        if status == 429 || status == 503 {
            last_err = StarfishLiveError::new(
                "starfish_rate_limited",
                work_http::rate_limit_message(resp.headers(), "retrying over Tor"),
            );
            continue;
        }
        if status != 200 {
            last_err = StarfishLiveError::new(
                "starfish_http_status",
                format!("{host} returned HTTP {status}."),
            );
            continue;
        }
        let bytes = match work_http::read_bounded_bytes(&mut resp, MAX_RPC_RESPONSE_BYTES).await {
            Ok(b) => b,
            Err(BoundedReadError::Oversized) => {
                last_err = StarfishLiveError::new(
                    "starfish_oversized",
                    format!("{host} response exceeded Cloak's 1 MiB safety cap."),
                );
                continue;
            }
            Err(BoundedReadError::Transport) => {
                last_err = StarfishLiveError::new(
                    "starfish_rpc_unreachable",
                    format!("Reading Tor response from {host} failed."),
                );
                continue;
            }
        };
        match extract_batch_results(&bytes, expected_len) {
            Ok(results) => return Ok((host, results)),
            Err(msg) => last_err = StarfishLiveError::new("starfish_bad_rpc_response", msg),
        }
    }
    Err(last_err)
}

pub async fn fetch_starfish_live_status(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    tor_socks_proxy: Option<&str>,
    request_id: Option<&str>,
) -> Result<StarfishLiveSnapshot, StarfishLiveError> {
    enforce_tor_policy(profile, offline_session_enforced, tor_socks_proxy)?;
    let (mut cancel_rx, _guard) = register_in_flight(request_id, "STARFISH live read")?;
    let tor = TorSocksResolver::new(tor_socks_proxy.map(ToOwned::to_owned));
    let payload = build_starfish_live_batch();
    let fetch_fut = async {
        let (host, results) = post_tor_rpc_batch(&tor, ETH_RPCS, &payload, 22).await?;
        let now = Utc::now().timestamp().max(0) as u64;
        decode_starfish_live_batch(&results, &host, now)
            .map_err(|m| StarfishLiveError::new("starfish_decode", m))
    };
    tokio::select! {
        biased;
        _ = &mut cancel_rx => Err(StarfishLiveError::new("starfish_canceled", "STARFISH live read canceled.")),
        res = fetch_fut => res,
    }
}

pub async fn fetch_pq_coverage(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    tor_socks_proxy: Option<&str>,
    account_raw: &str,
    request_id: Option<&str>,
) -> Result<PqCoverageReport, StarfishLiveError> {
    let account_bytes = parse_address_strict(account_raw, false)
        .map_err(|m| StarfishLiveError::new("starfish_invalid_address", m))?;
    let account_checksum = eip55_checksum(&account_bytes);
    enforce_tor_policy(profile, offline_session_enforced, tor_socks_proxy)?;
    let (mut cancel_rx, _guard) = register_in_flight(request_id, "ERC-8810 PQ check")?;

    let tor = TorSocksResolver::new(tor_socks_proxy.map(ToOwned::to_owned));
    let entry_data = encode_call("entryOf(address)", &[word_address(&account_bytes)]);
    let batch = json!([
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_call",
            "params": [{ "to": ERC8810_PQ_REGISTRY, "data": entry_data }, "latest"]
        },
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "eth_getCode",
            "params": [&account_checksum, "latest"]
        }
    ]);

    let query_chain = |idx: usize| {
        let (chain_id, chain_name, rpcs) = PQ_CHAINS[idx];
        let payload = batch.clone();
        let tor_ref = &tor;
        async move {
            match post_tor_rpc_batch(tor_ref, rpcs, &payload, 2).await {
                Ok((host, res)) => {
                    decode_pq_chain_batch(chain_id, chain_name, &host, &res[0], &res[1])
                        .unwrap_or_else(|e| PqChainStatus::error_row(chain_id, chain_name, host, e))
                }
                Err(err) => PqChainStatus::error_row(
                    chain_id,
                    chain_name,
                    "unavailable".into(),
                    err.message,
                ),
            }
        }
    };

    let fetch_fut = async {
        let (c0, c1, c2, c3) = tokio::join!(
            query_chain(0),
            query_chain(1),
            query_chain(2),
            query_chain(3)
        );
        let chains = vec![c0, c1, c2, c3];
        let (protected_count, contested_count) = summarize_pq_coverage_counts(&chains);
        Ok(PqCoverageReport {
            account: account_checksum,
            registry: ERC8810_PQ_REGISTRY.into(),
            fetched_at_unix: Utc::now().timestamp().max(0) as u64,
            protected_count,
            total_chains: chains.len() as u8,
            contested_count,
            chains,
        })
    };

    tokio::select! {
        biased;
        _ = &mut cancel_rx => Err(StarfishLiveError::new("starfish_canceled", "ERC-8810 PQ check canceled.")),
        res = fetch_fut => res,
    }
}

pub fn leading_zero_bits(addr: &[u8; 20]) -> u8 {
    let mut bits = 0u8;
    for &b in addr {
        if b == 0 {
            bits = bits.saturating_add(8);
        } else {
            bits = bits.saturating_add(b.leading_zeros() as u8);
            break;
        }
    }
    bits
}

pub fn compute_vanity_address(
    scheme: VanityScheme,
    factory: [u8; 20],
    deployer: Option<[u8; 20]>,
    chain_id: u64,
    init_code_hash: Option<[u8; 32]>,
    salt: &[u8; 32],
) -> Result<[u8; 20], String> {
    let create2 = |dep: &[u8; 20], s: &[u8; 32], init: &[u8; 32]| -> [u8; 20] {
        let mut p = [0u8; 85];
        p[0] = 0xff;
        p[1..21].copy_from_slice(dep);
        p[21..53].copy_from_slice(s);
        p[53..85].copy_from_slice(init);
        let h = keccak256(&p);
        let mut out = [0u8; 20];
        out.copy_from_slice(&h[12..32]);
        out
    };
    match scheme {
        VanityScheme::TacitCreate3 => {
            let dep = deployer
                .ok_or_else(|| "Deployer address is required for Tacit CREATE3.".to_string())?;
            let mut m1 = [0u8; 64];
            m1[12..32].copy_from_slice(&dep);
            m1[32..64].copy_from_slice(salt);
            let proxy = create2(&factory, &keccak256(&m1), &CREATEX_PROXY_INIT_HASH);
            let mut m3 = [0u8; 23];
            m3[0] = 0xd6;
            m3[1] = 0x94;
            m3[2..22].copy_from_slice(&proxy);
            m3[22] = 0x01;
            let final_hash = keccak256(&m3);
            let mut out = [0u8; 20];
            out.copy_from_slice(&final_hash[12..32]);
            Ok(out)
        }
        VanityScheme::CreatexCreate2 => {
            let init = init_code_hash
                .ok_or_else(|| "initCodeHash is required for CreateX CREATE2.".to_string())?;
            let guarded = match deployer {
                Some(dep) => {
                    let mut g = [0u8; 96];
                    g[12..32].copy_from_slice(&dep);
                    g[56..64].copy_from_slice(&chain_id.to_be_bytes());
                    g[64..96].copy_from_slice(salt);
                    keccak256(&g)
                }
                None => {
                    let mut g = [0u8; 64];
                    g[24..32].copy_from_slice(&chain_id.to_be_bytes());
                    g[32..64].copy_from_slice(salt);
                    keccak256(&g)
                }
            };
            Ok(create2(&factory, &guarded, &init))
        }
        VanityScheme::Eip1014Create2 => {
            let dep = deployer
                .ok_or_else(|| "Deployer address is required for EIP-1014 CREATE2.".to_string())?;
            let init = init_code_hash
                .ok_or_else(|| "initCodeHash is required for EIP-1014 CREATE2.".to_string())?;
            Ok(create2(&dep, salt, &init))
        }
    }
}

pub fn mine_vanity_batch(req: &VanityMineRequest) -> Result<VanityBatchResult, String> {
    let iterations = req.iterations.clamp(1, MAX_VANITY_ITERATIONS);
    fn opt(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }
    let factory = parse_address_strict(opt(&req.factory).unwrap_or(CREATEX_FACTORY), false)?;
    let deployer = match opt(&req.deployer) {
        Some(raw) => Some(parse_address_strict(raw, false)?),
        None => match req.scheme {
            VanityScheme::TacitCreate3 => Some(parse_address_strict(TACIT_SALT_DEPLOYER, false)?),
            VanityScheme::CreatexCreate2 => None,
            VanityScheme::Eip1014Create2 => {
                return Err("Enter a real 0x deployer address for EIP-1014 CREATE2.".into());
            }
        },
    };
    let init_code_hash = match req.scheme {
        VanityScheme::TacitCreate3 => None,
        VanityScheme::CreatexCreate2 | VanityScheme::Eip1014Create2 => {
            let raw = opt(&req.init_code_hash).ok_or_else(|| {
                "Enter a real non-zero 32-byte keccak256(initCode) hash for CREATE2.".to_string()
            })?;
            Some(parse_bytes32_strict(raw, false)?)
        }
    };

    let utc_day = ((Utc::now().timestamp().max(0) as u64) / 86_400) as u16;
    let started = Instant::now();
    let mut best_salt = [0u8; 32];
    let mut best_addr = [0xffu8; 20];
    let mut best_bits = 0u8;
    let mut best_total_zeros = 0u8;

    for offset in 0..u64::from(iterations) {
        let nonce = req.start_nonce.wrapping_add(offset);
        let mut salt = [0u8; 32];
        if req.scheme != VanityScheme::Eip1014Create2 {
            if let Some(dep) = deployer {
                salt[..20].copy_from_slice(&dep);
            }
            salt[20] = if req.scheme == VanityScheme::CreatexCreate2 {
                0x01
            } else {
                0x00
            };
            if req.scheme == VanityScheme::TacitCreate3 {
                salt[21..23].copy_from_slice(&utc_day.to_be_bytes());
            }
        }
        salt[24..32].copy_from_slice(&nonce.to_be_bytes());

        let addr = compute_vanity_address(
            req.scheme,
            factory,
            deployer,
            req.chain_id,
            init_code_hash,
            &salt,
        )?;
        let bits = leading_zero_bits(&addr);
        let total_zeros = addr.iter().filter(|&&b| b == 0).count() as u8;
        if offset == 0 || bits > best_bits || (bits == best_bits && total_zeros > best_total_zeros)
        {
            best_salt = salt;
            best_addr = addr;
            best_bits = bits;
            best_total_zeros = total_zeros;
        }
    }

    Ok(VanityBatchResult {
        scheme: req.scheme,
        salt: format!("0x{}", hex::encode(best_salt)),
        predicted_address: eip55_checksum(&best_addr),
        leading_zero_bits: best_bits,
        leading_zero_bytes: best_bits / 8,
        total_zero_bytes: best_total_zeros,
        calldata_gas_saved: u32::from(best_total_zeros) * 12,
        iterations_run: iterations,
        next_nonce: req.start_nonce.wrapping_add(u64::from(iterations)),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
