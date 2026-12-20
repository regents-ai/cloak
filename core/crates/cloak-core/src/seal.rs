//! Native SEAL Private Rail (`Polylog-Labs/seal-mono-repo`) core adapter.
//!
//! Strictly Sepolia-only (`CLOAK_SEAL_MAINNET_AUDITED` compile-locked OFF in production),
//! and fail-closed on `LocalOnly`, offline sessions, missing Tor, SSRF, redirects, and symlinks.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use tiny_keccak::{Hasher, Keccak};

use crate::diagnostics::redact_diagnostic_text;
use crate::memory_governor::{MemoryGovernor, physical_usable_budget_bytes};
use crate::regents_work::validate_tor_socks_proxy;
use crate::security_profile::SecurityProfile;
use crate::starfish::has_forbidden_control_or_bidi;
use crate::starfish_live::{parse_address_strict, parse_bytes32_strict};

pub const SEAL_MAINNET_AUDITED: bool = option_env!("CLOAK_SEAL_MAINNET_AUDITED").is_some();
pub const SEPOLIA_CHAIN_ID: u64 = 11_155_111;
pub const SEPOLIA_DEPLOYMENT_BLOCK: u64 = 12_354_772;
pub const SEPOLIA_POOL: &str = "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93";
pub const SEPOLIA_RFQ_ADAPTER: &str = "0x076F79E208EeA1e8BBE79a82Af42bbdE3cC993cB";
pub const SEPOLIA_DEFAULT_RPC_URL: &str = "https://ethereum-sepolia.publicnode.com";
pub const PROVER_MIN_HEADROOM_BYTES: u64 = 786_432_000;
pub const MAX_CLI_OUTPUT_BYTES: usize = 1_048_576;
pub const MAX_CONFIG_BYTES: usize = 262_144;
pub const MAX_BACKUP_BYTES: usize = 4_194_304;
pub const SEAL_ADDRESS_LEN: usize = 1_758;
pub const SECURITY_DISCLOSURE: &str = "Sepolia testnet preview only. Ethereum mainnet is compile-locked off. \
    SEAL uses a hash-based SNARK with zero ASPs and zero protocol viewing keys. Proof bounds are conditional. \
    Joint Fiat-Shamir and refinement reviews are open. Classical analysis gives no numerical quantum forgery bound. \
    Stablecoin issuers can restrict both idle and Aave holdings. The signer pays gas for direct exits. \
    Deposits, withdrawals and settlement timing are public. Providers see network requests, relayers see submitted \
    actions and hosted RFQ makers see requested positions, amounts and accepted taker legs.";
pub const BACKUP_WARNING: &str = "Your 24 recovery words alone do NOT recover off-chain RFQ legs, peer payment memos (reclaimable or final direct), or pending outgoing payments. Export and verify an encrypted SEAL backup (0600) after activity.";

const SEPOLIA_PINS_JSON: &str = include_str!("../../../../reference/seal-sepolia-pins.v1.json");
const X25519_LOW_ORDER_HEX: &[&str] = &[
    "0000000000000000000000000000000000000000000000000000000000000000",
    "0100000000000000000000000000000000000000000000000000000000000000",
    "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
    "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
    "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealError {
    pub code: &'static str,
    pub message: String,
}

impl SealError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SealError {}

pub(crate) fn err<T>(code: &'static str, msg: impl Into<String>) -> Result<T, SealError> {
    Err(SealError::new(code, msg))
}

pub(crate) fn ensure(
    cond: bool,
    code: &'static str,
    msg: impl Into<String>,
) -> Result<(), SealError> {
    if cond { Ok(()) } else { err(code, msg) }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealPositionSpec {
    pub id: String,
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealSepoliaPins {
    pub deployment_id: String,
    pub chain_id: u64,
    pub chain_name: String,
    pub deployment_block: u64,
    #[serde(skip_serializing)]
    pub checkpoint_hash: String,
    pub pool: String,
    pub aave_pool: String,
    pub intent_adapter: String,
    pub rfq_adapter: String,
    pub convert_adapter: String,
    pub default_rpc_url: String,
    pub relayer_url: String,
    #[serde(skip_serializing)]
    pub allowed_rpc_hosts: Vec<String>,
    #[serde(skip_serializing)]
    pub allowed_relayer_hosts: Vec<String>,
    pub positions: Vec<SealPositionSpec>,
    #[serde(skip_serializing)]
    pub code_hashes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealProverMemoryStatus {
    pub required_headroom_bytes: u64,
    pub usable_budget_bytes: u64,
    pub active_governor_bytes: u64,
    pub available_headroom_bytes: u64,
    pub sufficient: bool,
    pub recommend_unload_local_models: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealRegistrySnapshot {
    #[serde(flatten)]
    pub pins: SealSepoliaPins,
    pub mainnet_audited: bool,
    pub prover_min_headroom_bytes: u64,
    pub security_disclosure: String,
    pub backup_warning: String,
    pub pinned_code_hash_count: usize,
    pub prover_memory: SealProverMemoryStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealDeploymentSummary {
    pub deployment_id: String,
    pub chain_id: u64,
    pub pool: String,
    pub from_block: u64,
    pub rpc_host: String,
    pub relayer_host: Option<String>,
    pub verified_code_hashes: usize,
    pub relayer_pins_verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealAddressSummary {
    pub suite: u8,
    pub pk_hex: String,
    pub fingerprint: String,
    pub length: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealBalanceRow {
    pub position_id: String,
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    pub mode: String,
    pub shares: String,
    pub assets: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SealPendingPayment {
    pub direction: String,
    pub status: String,
    pub commitment: String,
    pub position: String,
    pub shares: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealBalanceSnapshot {
    pub block: String,
    pub block_hash: String,
    pub idle_balances: Vec<SealBalanceRow>,
    pub aave_earn_balances: Vec<SealBalanceRow>,
    pub note_count: usize,
    pub reserved_note_count: usize,
    pub payments: Vec<SealPendingPayment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SealAction {
    Positions,
    Balance,
    Sync,
    AccountAddress,
    AccountNew {
        words_out: String,
    },
    AccountImportBackup {
        input_path: String,
    },
    AccountImportWords {
        words_file: String,
    },
    PaymentList,
    RfqPrecommitment {
        position: String,
    },
    Deposit {
        position: String,
        amount_atomic: String,
        min_shares: Option<String>,
        execute: bool,
    },
    Withdraw {
        position: String,
        shares: String,
        recipient_evm: Option<String>,
        min_assets: Option<String>,
        execute: bool,
    },
    Convert {
        source: String,
        destination: String,
        shares: String,
        min_shares: Option<String>,
        execute: bool,
    },
    Consolidate {
        position: String,
        execute: bool,
    },
    PaymentImport {
        input_path: String,
    },
    PaymentSend {
        position: String,
        shares: String,
        recipient_seal: String,
        output_path: String,
        direct_final: bool,
        execute: bool,
    },
    PaymentClaim {
        commitment: String,
        execute: bool,
    },
    PaymentReclaim {
        commitment: String,
        execute: bool,
    },
    RfqLegPreview {
        sell_position: String,
        buy_position: String,
        shares: String,
        to_precommitment: String,
        trade_hash: String,
        adapter: String,
        deadline: u64,
        #[serde(default)]
        execute: bool,
    },
    AccountExport {
        output_path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealCliInvocation {
    pub argv: Vec<String>,
    pub tor_proxy_env: String,
    pub seatbelt_profile: String,
    pub requires_touch_id: bool,
    pub executes_on_chain: bool,
    pub prover_memory: SealProverMemoryStatus,
    pub disclosures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SealBackupReceipt {
    pub path: String,
    pub bytes: usize,
    pub sha256_hex: String,
    pub mode_octal: String,
    pub format: String,
    pub stack: String,
}

pub(crate) fn pins() -> &'static SealSepoliaPins {
    static PINS: OnceLock<SealSepoliaPins> = OnceLock::new();
    PINS.get_or_init(|| {
        serde_json::from_str(SEPOLIA_PINS_JSON).expect("valid seal-sepolia-pins.v1.json")
    })
}

/// Builds the canonical pinned Sepolia `testnet-config.json` document expected by upstream `seal-cli`.
pub fn canonical_sepolia_config_json() -> Result<String, SealError> {
    let p = pins();
    let cfg = serde_json::json!({
        "version": 1,
        "local": false,
        "deploymentId": p.deployment_id,
        "chainId": p.chain_id,
        "chainName": "Ethereum Sepolia",
        "rpcUrl": p.default_rpc_url,
        "rpcPolicy": {
            "checkpoint": {
                "number": p.deployment_block,
                "hash": p.checkpoint_hash,
            },
            "maxHeadAgeSeconds": 300,
            "maxHeadLagBlocks": 8,
            "requestTimeoutMs": 8000
        },
        "pool": p.pool,
        "aavePool": p.aave_pool,
        "sealPool": {
            "chainId": p.chain_id,
            "deploymentBlock": p.deployment_block,
            "fromBlock": p.deployment_block,
            "aavePool": p.aave_pool,
            "pool": p.pool,
            "intentAdapter": p.intent_adapter,
            "rfqAdapter": p.rfq_adapter,
            "convertAdapter": p.convert_adapter,
            "positions": p.positions,
            "codeHashes": p.code_hashes,
        },
        "codeHashes": p.code_hashes,
        "relayerUrl": p.relayer_url,
    });
    let text = serde_json::to_string_pretty(&cfg).map_err(|_| {
        SealError::new("seal_invalid_config", "Failed to serialize Sepolia config.")
    })?;
    let _ = validate_deployment_config(&text, None)?;
    Ok(text)
}

pub fn check_prover_memory_with_reserved(
    host_ram_bytes: u64,
    active_governor_bytes: u64,
    metal_max_bytes: Option<u64>,
) -> SealProverMemoryStatus {
    let usable = physical_usable_budget_bytes(host_ram_bytes, metal_max_bytes);
    let available = usable.saturating_sub(active_governor_bytes);
    SealProverMemoryStatus {
        required_headroom_bytes: PROVER_MIN_HEADROOM_BYTES,
        usable_budget_bytes: usable,
        active_governor_bytes,
        available_headroom_bytes: available,
        sufficient: available >= PROVER_MIN_HEADROOM_BYTES,
        recommend_unload_local_models: active_governor_bytes > 0
            && available < PROVER_MIN_HEADROOM_BYTES.saturating_mul(2),
    }
}

pub fn check_prover_memory(
    governor: &MemoryGovernor,
    host_ram_bytes: u64,
    metal_max_bytes: Option<u64>,
) -> SealProverMemoryStatus {
    let snap = governor.snapshot();
    let usable = snap
        .memory_budget_bytes
        .unwrap_or_else(|| physical_usable_budget_bytes(host_ram_bytes, metal_max_bytes));
    let available = usable.saturating_sub(snap.total_estimated_bytes);
    SealProverMemoryStatus {
        required_headroom_bytes: PROVER_MIN_HEADROOM_BYTES,
        usable_budget_bytes: usable,
        active_governor_bytes: snap.total_estimated_bytes,
        available_headroom_bytes: available,
        sufficient: available >= PROVER_MIN_HEADROOM_BYTES,
        recommend_unload_local_models: snap.active_heavy.is_some(),
    }
}

pub fn registry_snapshot_with_reserved(
    host_ram_bytes: u64,
    active_governor_bytes: u64,
) -> SealRegistrySnapshot {
    let p = pins();
    SealRegistrySnapshot {
        pins: p.clone(),
        mainnet_audited: SEAL_MAINNET_AUDITED,
        prover_min_headroom_bytes: PROVER_MIN_HEADROOM_BYTES,
        security_disclosure: SECURITY_DISCLOSURE.into(),
        backup_warning: BACKUP_WARNING.into(),
        pinned_code_hash_count: p.code_hashes.len(),
        prover_memory: check_prover_memory_with_reserved(
            host_ram_bytes,
            active_governor_bytes,
            None,
        ),
    }
}

pub fn registry_snapshot(host_ram_bytes: u64) -> SealRegistrySnapshot {
    registry_snapshot_with_reserved(host_ram_bytes, 0)
}

pub fn reject_http_redirect_status(status: u16) -> Result<(), SealError> {
    ensure(
        !(300..400).contains(&status),
        "seal_redirect_blocked",
        format!("SEAL refused HTTP {status} redirect."),
    )
}

pub fn validate_endpoint_url(raw: &str, allow_relayer: bool) -> Result<String, SealError> {
    ensure(
        !has_forbidden_control_or_bidi(raw),
        "seal_invalid_url",
        "URL contains disallowed control/bidi characters.",
    )?;
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| SealError::new("seal_invalid_url", "Invalid SEAL endpoint URL."))?;
    ensure(
        parsed.scheme() == "https"
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none(),
        "seal_invalid_url",
        "SEAL endpoints must use credential-free HTTPS.",
    )?;
    let Some(url::Host::Domain(domain)) = parsed.host() else {
        return err(
            "seal_ssrf_blocked",
            "Literal IP addresses are forbidden for SEAL endpoints.",
        );
    };
    let host = domain.to_ascii_lowercase();
    let allowed = if allow_relayer {
        &pins().allowed_relayer_hosts
    } else {
        &pins().allowed_rpc_hosts
    };
    ensure(
        allowed.iter().any(|h| h == &host),
        "seal_ssrf_blocked",
        format!("Host '{host}' is not on Cloak's pinned Sepolia allowlist."),
    )?;
    Ok(host)
}

pub fn enforce_network_policy(
    profile: SecurityProfile,
    offline: bool,
    tor_socks_proxy: Option<&str>,
    rpc_url: &str,
) -> Result<(String, String), SealError> {
    ensure(
        !offline && profile != SecurityProfile::LocalOnly,
        "seal_offline_blocked",
        "SEAL network actions are blocked while Local only or Strict Offline Session is active.",
    )?;
    validate_tor_socks_proxy(
        true,
        tor_socks_proxy,
        "Start Cloak's isolated Tor transport first. SEAL never connects over clearnet.",
    )
    .map_err(|m| SealError::new("seal_needs_tor", m))?;
    let host = validate_endpoint_url(rpc_url, false)?;
    Ok((tor_socks_proxy.unwrap_or_default().trim().into(), host))
}

fn parse_config_json(raw: &str, label: &str) -> Result<Value, SealError> {
    ensure(
        raw.len() <= MAX_CONFIG_BYTES && !has_forbidden_control_or_bidi(raw),
        "seal_invalid_config",
        format!("{label} exceeds 256 KiB or has forbidden characters."),
    )?;
    serde_json::from_str(raw.trim())
        .map_err(|_| SealError::new("seal_invalid_config", format!("{label} is malformed JSON.")))
}

fn verify_code_hashes(v: &Value) -> Result<(), SealError> {
    let obj = v
        .get("sealPool")
        .and_then(|s| s.get("codeHashes"))
        .or_else(|| v.get("codeHashes"))
        .and_then(Value::as_object)
        .ok_or_else(|| SealError::new("seal_pin_mismatch", "Missing codeHashes pin table."))?;
    let map: BTreeMap<String, String> = obj
        .iter()
        .filter_map(|(k, h)| {
            h.as_str()
                .map(|s| (k.to_ascii_lowercase(), s.to_ascii_lowercase()))
        })
        .collect();
    for (addr, expected) in &pins().code_hashes {
        let actual = map.get(&addr.to_ascii_lowercase()).map(String::as_str);
        ensure(
            actual == Some(expected.to_ascii_lowercase().as_str()),
            "seal_pin_mismatch",
            format!("Pinned Sepolia codeHash mismatch for {addr}."),
        )?;
    }
    Ok(())
}

pub fn validate_deployment_config(
    raw_json: &str,
    relayer_pins_json: Option<&str>,
) -> Result<SealDeploymentSummary, SealError> {
    let p = pins();
    let cfg = parse_config_json(raw_json, "Deployment config")?;
    let chain_id = cfg["chainId"]
        .as_u64()
        .ok_or_else(|| SealError::new("seal_invalid_config", "Config missing numeric chainId."))?;
    ensure(
        chain_id != 1 || SEAL_MAINNET_AUDITED,
        "seal_mainnet_blocked",
        "Ethereum Mainnet (chainId 1) is compile-locked off until upstream SEAL deploys audited mainnet contracts and closes SECURITY.md release obligations.",
    )?;
    ensure(
        chain_id == p.chain_id,
        "seal_unsupported_chain",
        format!(
            "Only Ethereum Sepolia ({}) is supported; got chainId {chain_id}.",
            p.chain_id
        ),
    )?;
    let pool_str = cfg["sealPool"]["pool"]
        .as_str()
        .or_else(|| cfg["pool"].as_str())
        .unwrap_or("");
    parse_address_strict(pool_str, false).map_err(|e| SealError::new("seal_invalid_config", e))?;
    ensure(
        pool_str.eq_ignore_ascii_case(&p.pool),
        "seal_pin_mismatch",
        "Pool address does not match pinned Sepolia SealPool.",
    )?;
    let from_block = cfg["sealPool"]["fromBlock"].as_u64().unwrap_or(0);
    ensure(
        from_block == p.deployment_block,
        "seal_pin_mismatch",
        "Deployment fromBlock does not match pinned Sepolia block.",
    )?;
    if let Some(cp) = cfg.get("rpcPolicy").and_then(|r| r.get("checkpoint")) {
        let cp_ok = cp["number"].as_u64() == Some(p.deployment_block)
            && cp["hash"]
                .as_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(&p.checkpoint_hash));
        ensure(
            cp_ok,
            "seal_pin_mismatch",
            "RPC checkpoint does not match pinned Sepolia deployment block.",
        )?;
    }
    let rpc_host = validate_endpoint_url(cfg["rpcUrl"].as_str().unwrap_or(""), false)?;
    let relayer_host = match cfg["relayerUrl"].as_str() {
        Some(u) if !u.trim().is_empty() => Some(validate_endpoint_url(u, true)?),
        _ => None,
    };
    verify_code_hashes(&cfg)?;
    let relayer_pins_verified = if let Some(raw_pins) = relayer_pins_json {
        let rp = parse_config_json(raw_pins, "relayer-pins.json")?;
        let match_head = rp["chainId"].as_u64() == Some(p.chain_id)
            && rp["pool"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&p.pool));
        ensure(
            match_head,
            "seal_pin_mismatch",
            "relayer-pins.json chainId or pool does not match pinned Sepolia.",
        )?;
        verify_code_hashes(&rp)?;
        true
    } else {
        false
    };
    Ok(SealDeploymentSummary {
        deployment_id: cfg["deploymentId"]
            .as_str()
            .unwrap_or(&p.deployment_id)
            .into(),
        chain_id,
        pool: p.pool.clone(),
        from_block,
        rpc_host,
        relayer_host,
        verified_code_hashes: p.code_hashes.len(),
        relayer_pins_verified,
    })
}

/// Exact upstream SPEC §4.13 `SEAL_...` address validator.
pub fn validate_seal_address(raw: &str) -> Result<SealAddressSummary, SealError> {
    ensure(
        !has_forbidden_control_or_bidi(raw),
        "seal_address_alphabet",
        "Remove hidden control or bidirectional override characters.",
    )?;
    let rest = raw.strip_prefix("SEAL_").ok_or_else(|| {
        SealError::new(
            "seal_address_prefix",
            "A SEAL address must start with SEAL_.",
        )
    })?;
    ensure(
        raw.encode_utf16().count() == SEAL_ADDRESS_LEN,
        "seal_address_length",
        "SEAL address must be 1,758 characters (SEAL_ + 1,753 letters).",
    )?;
    let digits: Vec<u32> = rest
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a') as u32 + 26),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .filter(|d| d.len() == 1_753)
        .ok_or_else(|| {
            SealError::new(
                "seal_address_alphabet",
                "SEAL address allows only ASCII letters A-Z and a-z.",
            )
        })?;
    let luhn: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| {
            if i % 2 == 1 {
                (d * 2) / 52 + (d * 2) % 52
            } else {
                d
            }
        })
        .sum();
    ensure(
        luhn % 52 == 0,
        "seal_address_check",
        "SEAL address check letter failed (Luhn mod 52).",
    )?;

    let mut bytes = [0u8; 1_226];
    let mut at = 0usize;
    for block in bytes.chunks_mut(7) {
        let n = if block.len() == 7 { 10 } else { 2 };
        let val = digits[at..at + n]
            .iter()
            .fold(0u64, |acc, &d| acc * 52 + d as u64);
        at += n;
        ensure(
            val >> (8 * block.len()) == 0,
            "seal_address_block",
            "SEAL address block out of range.",
        )?;
        for (i, b) in block.iter_mut().rev().enumerate() {
            *b = (val >> (8 * i)) as u8;
        }
    }

    ensure(
        bytes[0] == 0x02,
        "seal_address_suite",
        "Unsupported SEAL address suite version.",
    )?;
    let mut keccak = Keccak::v256();
    let mut digest = [0u8; 32];
    keccak.update(b"SEAL address");
    keccak.update(&bytes[..1_222]);
    keccak.finalize(&mut digest);
    ensure(
        digest[..4] == bytes[1_222..1_226],
        "seal_address_checksum",
        "SEAL address keccak256 checksum mismatch.",
    )?;

    let pk_bytes = &bytes[1..33];
    let non_canonical_pk = pk_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .any(|l| u32::from_be_bytes(*l) >= 0x7f00_0001);
    ensure(
        !non_canonical_pk,
        "seal_address_field",
        "SEAL address holds a non-canonical KoalaBear field element.",
    )?;

    let packed = &bytes[33..1_222];
    for poly in 0..3 {
        let mut val = packed[poly * 375..(poly + 1) * 375].to_vec();
        for _ in 0..256 {
            let mut rem = 0u32;
            for b in &mut val {
                let t = (rem << 8) | (*b as u32);
                *b = (t / 3329) as u8;
                rem = t % 3329;
            }
        }
        ensure(
            !val.iter().any(|&b| b != 0),
            "seal_address_key",
            "SEAL address holds an out-of-range ML-KEM-768 viewing key.",
        )?;
    }

    let pk_x = &packed[1_157..1_189];
    let canonical_x = pk_x[31] < 0x7f
        || (pk_x[31] == 0x7f && (pk_x[0] < 0xed || pk_x[1..31].iter().any(|&b| b != 0xff)));
    let low_order = X25519_LOW_ORDER_HEX.contains(&hex::encode(pk_x).as_str());
    ensure(
        canonical_x && !low_order,
        "seal_address_key",
        "SEAL address holds an invalid or low-order X25519 key.",
    )?;

    let pk_hex = format!("0x{}", hex::encode(pk_bytes));
    let fingerprint = format!("SEAL {}…{}", &pk_hex[2..10], &pk_hex[pk_hex.len() - 8..]);
    Ok(SealAddressSummary {
        suite: bytes[0],
        pk_hex,
        fingerprint,
        length: SEAL_ADDRESS_LEN,
    })
}

pub fn redact_seal_secrets(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
                && (!c.is_control() || matches!(c, ' ' | '\t' | '\n'))
        })
        .collect();
    let mut s = redact_diagnostic_text(&cleaned);
    for key in [
        "SEAL_SENDER_PRIVATE_KEY",
        "SEAL_FEE_SPEND_KEY",
        "SEAL_KEY_FILE",
    ] {
        while let Some(pos) = s.find(key) {
            let tail = &s[pos + key.len()..];
            let end = tail.find(['\n', '\r', ' ', ';']).unwrap_or(tail.len());
            s.replace_range(pos..pos + key.len() + end, "<redacted-seal-env>");
        }
    }
    s.chars().take(512).collect()
}

pub fn parse_cli_envelope(raw_stdout: &str) -> Result<Value, SealError> {
    ensure(
        raw_stdout.len() <= MAX_CLI_OUTPUT_BYTES,
        "seal_output_too_large",
        "SEAL worker JSON output exceeded 1 MiB limit.",
    )?;
    let env: Value = serde_json::from_str(raw_stdout.trim()).map_err(|_| {
        SealError::new(
            "seal_invalid_envelope",
            "SEAL worker emitted malformed JSON.",
        )
    })?;
    let obj = env.as_object().ok_or_else(|| {
        SealError::new(
            "seal_invalid_envelope",
            "SEAL envelope must be a JSON object.",
        )
    })?;
    ensure(
        obj.get("schemaVersion").and_then(Value::as_u64) == Some(1),
        "seal_unsupported_schema",
        "Expected SEAL JSON schemaVersion 1.",
    )?;
    match obj.get("ok").and_then(Value::as_bool) {
        Some(true) if obj.contains_key("data") && !obj.contains_key("error") => {
            let mut data = obj["data"].clone();
            if let Some(map) = data.as_object_mut() {
                map.remove("words");
            }
            Ok(data)
        }
        Some(false) => {
            let msg = obj
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("SEAL command failed.");
            err("seal_cli_error", redact_seal_secrets(msg))
        }
        _ => err("seal_invalid_envelope", "Ambiguous SEAL JSON envelope."),
    }
}

pub fn parse_balance_envelope(raw_stdout: &str) -> Result<SealBalanceSnapshot, SealError> {
    let data = parse_cli_envelope(raw_stdout)?;
    let mut idle_balances = Vec::new();
    let mut aave_earn_balances = Vec::new();
    for row in data["balances"].as_array().into_iter().flatten() {
        let p = &row["position"];
        let mode = p["mode"].as_str().unwrap_or("idle").to_string();
        let entry = SealBalanceRow {
            position_id: p["id"].as_str().unwrap_or("").into(),
            token: p["token"].as_str().unwrap_or("").into(),
            symbol: p["symbol"].as_str().unwrap_or("TOKEN").into(),
            decimals: p["decimals"].as_u64().unwrap_or(18).min(18) as u8,
            mode: mode.clone(),
            shares: row["shares"].as_str().unwrap_or("0").into(),
            assets: row["assets"].as_str().unwrap_or("0").into(),
        };
        if mode == "aave" {
            aave_earn_balances.push(entry);
        } else {
            idle_balances.push(entry);
        }
    }
    let notes = data["notes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let reserved_note_count = notes
        .iter()
        .filter(|n| n["reserved"].as_bool() == Some(true))
        .count();
    Ok(SealBalanceSnapshot {
        block: data["block"].as_str().unwrap_or("0").into(),
        block_hash: data["blockHash"].as_str().unwrap_or("").into(),
        idle_balances,
        aave_earn_balances,
        note_count: notes.len(),
        reserved_note_count,
        payments: serde_json::from_value(data["payments"].clone()).unwrap_or_default(),
    })
}

fn validate_path_chars(raw: &str, allow_backslash: bool) -> Result<(), SealError> {
    let has_bad = raw.contains(['\0', '\n', '\r', '"', '(', ')', ';'])
        || (!allow_backslash && raw.contains('\\'));
    ensure(
        !raw.is_empty() && !has_forbidden_control_or_bidi(raw) && !has_bad,
        "seal_unsafe_path",
        "Path contains disallowed Seatbelt metacharacters.",
    )
}

pub(crate) fn validate_safe_path(raw: &str, check_symlinks: bool) -> Result<String, SealError> {
    let trimmed = raw.trim();
    ensure(
        !trimmed.starts_with('-'),
        "seal_unsafe_path",
        "Path must not start with '-'.",
    )?;
    validate_path_chars(trimmed, cfg!(windows))?;
    let path = Path::new(trimmed);
    ensure(
        path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)),
        "seal_unsafe_path",
        "SEAL paths must be absolute without '..' traversal.",
    )?;
    if check_symlinks {
        ensure(
            !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()),
            "seal_symlink_rejected",
            "Refused symbolic link path.",
        )?;
        for anc in path
            .ancestors()
            .skip(1)
            .take_while(|a| !a.as_os_str().is_empty() && *a != Path::new("/"))
        {
            if let Ok(md) = fs::symlink_metadata(anc) {
                let is_allowed_macos_link = matches!(anc.to_str(), Some("/var" | "/tmp" | "/etc"));
                ensure(
                    !md.file_type().is_symlink() || is_allowed_macos_link,
                    "seal_symlink_rejected",
                    "Refused path traversing a symbolic link.",
                )?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = md.permissions().mode();
                    ensure(
                        (mode & 0o002) == 0 || (mode & 0o1000) != 0,
                        "seal_unsafe_path",
                        "Refused path under a world-writable directory.",
                    )?;
                }
            }
        }
    }
    Ok(trimmed.into())
}

pub(crate) fn canonicalize_seatbelt_path(raw: &str) -> Result<String, SealError> {
    let path = Path::new(raw);
    let resolved = if let Ok(canon) = fs::canonicalize(path) {
        canon.to_string_lossy().into_owned()
    } else {
        let mut tail = Vec::new();
        let mut cur = path;
        let mut out = None;
        while let Some(parent) = cur.parent() {
            if let Some(name) = cur.file_name() {
                tail.push(name);
            }
            if let Ok(mut base) = fs::canonicalize(parent) {
                for seg in tail.into_iter().rev() {
                    base.push(seg);
                }
                out = Some(base.to_string_lossy().into_owned());
                break;
            }
            cur = parent;
        }
        out.unwrap_or_else(|| PathBuf::from(raw).to_string_lossy().into_owned())
    };
    validate_path_chars(&resolved, false)?;
    Ok(resolved)
}

fn validate_positive_u128(raw: &str, field: &str) -> Result<String, SealError> {
    let v: u128 = raw
        .trim()
        .parse()
        .map_err(|_| SealError::new("seal_invalid_amount", format!("Invalid decimal {field}.")))?;
    ensure(
        v > 0,
        "seal_invalid_amount",
        format!("{field} must be positive."),
    )?;
    Ok(v.to_string())
}

fn validate_position_arg(raw: &str) -> Result<String, SealError> {
    let s = raw.trim();
    ensure(
        !s.is_empty() && !s.starts_with('-') && !has_forbidden_control_or_bidi(s),
        "seal_invalid_position",
        "Invalid SEAL position identifier.",
    )?;
    if pins()
        .positions
        .iter()
        .any(|p| p.id.eq_ignore_ascii_case(s))
    {
        return Ok(s.to_ascii_lowercase());
    }
    let (base, mode) = s.rsplit_once(':').unwrap_or((s, "idle"));
    ensure(
        matches!(mode, "idle" | "aave"),
        "seal_invalid_position",
        "Position suffix must be :idle or :aave.",
    )?;
    let (token, arg) = if base.eq_ignore_ascii_case("eth") {
        let arg = if mode == "aave" { "eth:aave" } else { "eth" };
        ("0x0000000000000000000000000000000000000000", arg)
    } else {
        parse_address_strict(base, true).map_err(|e| SealError::new("seal_invalid_position", e))?;
        (base, s)
    };
    let registered = pins()
        .positions
        .iter()
        .any(|p| p.token.eq_ignore_ascii_case(token) && p.mode == mode);
    ensure(
        registered,
        "seal_invalid_position",
        "Position is not registered on pinned Sepolia SealPool.",
    )?;
    Ok(arg.into())
}

pub fn build_offline_seatbelt_profile(work_dir: &str) -> Result<String, SealError> {
    let safe_work = canonicalize_seatbelt_path(&validate_safe_path(work_dir, true)?)?;
    Ok(format!(
        r#"(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))(allow file-write* (subpath "{safe_work}"))"#
    ))
}

pub fn build_seatbelt_profile(work_dir: &str, tor_socks_proxy: &str) -> Result<String, SealError> {
    let base = build_offline_seatbelt_profile(work_dir)?;
    let tor = tor_socks_proxy.trim();
    let net_rule = if let Some(sock) = tor
        .strip_prefix("unix:")
        .or_else(|| tor.starts_with('/').then_some(tor))
    {
        let safe_sock = canonicalize_seatbelt_path(&validate_safe_path(sock, false)?)?;
        format!(r#"(allow network-outbound (remote unix-socket (path-literal "{safe_sock}")))"#)
    } else if let Ok(url) = url::Url::parse(tor)
        && url.scheme() == "socks5h"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        && url.username().is_empty()
        && url.password().is_none()
    {
        let port = url.port().unwrap_or(9050);
        format!(r#"(allow network-outbound (remote tcp "localhost:{port}"))"#)
    } else {
        return err(
            "seal_needs_tor",
            "SEAL Seatbelt confinement requires socks5h://127.0.0.1:<port> or unix:<socket> Tor proxy.",
        );
    };
    Ok(format!("{base}{net_rule}"))
}

pub fn build_loopback_rpc_seatbelt_profile(
    writable_state_dir: &str,
    loopback_port: u16,
) -> Result<String, SealError> {
    ensure(
        loopback_port > 0,
        "seal_needs_tor",
        "Loopback RPC bridge port must be positive.",
    )?;
    let base = build_offline_seatbelt_profile(writable_state_dir)?;
    Ok(format!(
        r#"{base}(allow network-outbound (remote tcp "localhost:{loopback_port}"))"#
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn build_cli_invocation(
    action: &SealAction,
    profile: SecurityProfile,
    offline: bool,
    tor_socks_proxy: Option<&str>,
    rpc_url: &str,
    config_path: &str,
    db_path: &str,
    key_file: &str,
    work_dir: &str,
    touch_id_confirmed: bool,
    host_ram_bytes: u64,
) -> Result<SealCliInvocation, SealError> {
    let cfg = validate_safe_path(config_path, true)?;
    let db = validate_safe_path(db_path, true)?;
    let kf = validate_safe_path(key_file, true)?;
    let is_local_export = matches!(action, SealAction::AccountExport { .. });
    let tor_env = if is_local_export {
        let _ = validate_endpoint_url(rpc_url, false)?;
        String::new()
    } else {
        enforce_network_policy(profile, offline, tor_socks_proxy, rpc_url)?.0
    };
    let sbpl = if cfg!(windows) {
        validate_safe_path(work_dir, true)?;
        String::new()
    } else if is_local_export {
        build_offline_seatbelt_profile(work_dir)?
    } else {
        build_seatbelt_profile(work_dir, &tor_env)?
    };

    let mut argv = vec![
        "--json".into(),
        "--config".into(),
        cfg,
        "--rpc-url".into(),
        rpc_url.trim().into(),
    ];
    if !matches!(action, SealAction::Positions) {
        argv.extend(["--db".into(), db, "--key-file".into(), kf]);
    }
    let mut disclosures = vec![SECURITY_DISCLOSURE.into()];
    let mut req_tid = false;
    let mut on_chain = false;
    let tid = |cond: bool, what: &str| {
        ensure(
            !cond || touch_id_confirmed,
            "seal_touch_id_required",
            format!("Touch ID approval is required before {what}."),
        )
    };
    let req_min = |cond: bool, val: &Option<String>, field: &str| {
        ensure(
            !cond || val.is_some(),
            "seal_min_required",
            format!("Run a dry-run quote first and pass {field} when executing."),
        )
    };
    let push_opt = |av: &mut Vec<String>,
                    flag: &str,
                    val: &Option<String>,
                    name: &str|
     -> Result<(), SealError> {
        if let Some(v) = val {
            av.extend([flag.into(), validate_positive_u128(v, name)?]);
        }
        Ok(())
    };

    match action {
        SealAction::Positions => argv.push("positions".into()),
        SealAction::Balance => argv.push("balance".into()),
        SealAction::Sync => argv.push("sync".into()),
        SealAction::AccountAddress => argv.extend(["account".into(), "address".into()]),
        SealAction::AccountNew { words_out } => {
            tid(true, "creating a new SEAL account")?;
            req_tid = true;
            argv.extend([
                "account".into(),
                "new".into(),
                "--words-out".into(),
                validate_safe_path(words_out, true)?,
            ]);
            disclosures.push(BACKUP_WARNING.into());
        }
        SealAction::AccountImportBackup { input_path } => {
            tid(true, "importing an encrypted SEAL backup")?;
            req_tid = true;
            argv.extend([
                "account".into(),
                "import".into(),
                validate_safe_path(input_path, true)?,
            ]);
        }
        SealAction::AccountImportWords { words_file } => {
            tid(true, "restoring a SEAL account from 24 words")?;
            req_tid = true;
            argv.extend([
                "--words-file".into(),
                validate_safe_path(words_file, true)?,
                "account".into(),
                "import".into(),
                "--words".into(),
            ]);
            disclosures.push(BACKUP_WARNING.into());
        }
        SealAction::PaymentList => argv.extend(["payment".into(), "list".into()]),
        SealAction::RfqPrecommitment { position } => {
            tid(true, "creating an RFQ precommitment")?;
            req_tid = true;
            argv.extend([
                "rfq".into(),
                "precommitment".into(),
                "--position".into(),
                validate_position_arg(position)?,
            ]);
            disclosures.push(BACKUP_WARNING.into());
        }
        SealAction::Deposit {
            position,
            amount_atomic,
            min_shares,
            execute,
        } => {
            tid(*execute, "executing a deposit")?;
            req_min(*execute, min_shares, "minShares")?;
            (req_tid, on_chain) = (*execute, *execute);
            argv.extend([
                "deposit".into(),
                validate_position_arg(position)?,
                validate_positive_u128(amount_atomic, "amount")?,
            ]);
            push_opt(&mut argv, "--min-shares", min_shares, "minShares")?;
            disclosures.push(
                "Deposits are public on Sepolia (amount, token, and funding EVM address).".into(),
            );
        }
        SealAction::Withdraw {
            position,
            shares,
            recipient_evm,
            min_assets,
            execute,
        } => {
            tid(*execute, "executing a withdrawal")?;
            req_min(*execute, min_assets, "minAssets")?;
            (req_tid, on_chain) = (*execute, *execute);
            argv.extend([
                "withdraw".into(),
                validate_position_arg(position)?,
                validate_positive_u128(shares, "shares")?,
            ]);
            if let Some(r) = recipient_evm {
                parse_address_strict(r, false)
                    .map_err(|e| SealError::new("seal_invalid_address", e))?;
                argv.extend(["--recipient".into(), r.trim().into()]);
            }
            push_opt(&mut argv, "--min-assets", min_assets, "minAssets")?;
            disclosures
                .push("Withdrawals are public on Sepolia (recipient address and amount).".into());
        }
        SealAction::Convert {
            source,
            destination,
            shares,
            min_shares,
            execute,
        } => {
            tid(*execute, "converting to/from Aave V3")?;
            req_min(*execute, min_shares, "minShares")?;
            (req_tid, on_chain) = (*execute, *execute);
            argv.extend([
                "convert".into(),
                validate_position_arg(source)?,
                validate_position_arg(destination)?,
                validate_positive_u128(shares, "shares")?,
            ]);
            push_opt(&mut argv, "--min-shares", min_shares, "minShares")?;
        }
        SealAction::Consolidate { position, execute } => {
            tid(*execute, "consolidating private SEAL notes")?;
            (req_tid, on_chain) = (*execute, *execute);
            argv.extend(["consolidate".into(), validate_position_arg(position)?]);
        }
        SealAction::PaymentImport { input_path } => {
            tid(true, "importing a private SEAL payment file")?;
            req_tid = true;
            argv.extend([
                "payment".into(),
                "import".into(),
                validate_safe_path(input_path, true)?,
            ]);
            disclosures.push(BACKUP_WARNING.into());
        }
        SealAction::PaymentSend {
            position,
            shares,
            recipient_seal,
            output_path,
            direct_final,
            execute,
        } => {
            tid(*execute, "sending a private payment")?;
            validate_seal_address(recipient_seal)?;
            (req_tid, on_chain) = (*execute, *execute);
            argv.extend([
                "payment".into(),
                "send".into(),
                validate_position_arg(position)?,
                validate_positive_u128(shares, "shares")?,
                recipient_seal.trim().into(),
                "--output".into(),
                validate_safe_path(output_path, true)?,
            ]);
            if *direct_final {
                argv.push("--direct".into());
                disclosures
                    .push("Direct payment is final on arrival and cannot be reclaimed.".into());
            } else {
                disclosures.push(
                    "Reclaimable payment: recipient claims privately, or you may reclaim 7 days after its committed root."
                        .into(),
                );
            }
            disclosures.push(BACKUP_WARNING.into());
        }
        SealAction::PaymentClaim {
            commitment,
            execute,
        }
        | SealAction::PaymentReclaim {
            commitment,
            execute,
        } => {
            tid(*execute, "settling a payment")?;
            parse_bytes32_strict(commitment, false)
                .map_err(|e| SealError::new("seal_invalid_commitment", e))?;
            (req_tid, on_chain) = (*execute, *execute);
            let sub = if matches!(action, SealAction::PaymentClaim { .. }) {
                "claim"
            } else {
                "reclaim"
            };
            argv.extend(["payment".into(), sub.into(), commitment.trim().into()]);
        }
        SealAction::RfqLegPreview {
            sell_position,
            buy_position,
            shares,
            to_precommitment,
            trade_hash,
            adapter,
            deadline,
            execute,
        } => {
            tid(*execute, "proving an RFQ leg")?;
            req_tid = *execute;
            ensure(
                adapter.trim().eq_ignore_ascii_case(&pins().rfq_adapter),
                "seal_pin_mismatch",
                "RFQ adapter does not match pinned Sepolia RfqAdapter.",
            )?;
            parse_bytes32_strict(trade_hash, false)
                .map_err(|e| SealError::new("seal_invalid_trade_hash", e))?;
            parse_bytes32_strict(to_precommitment, false)
                .map_err(|e| SealError::new("seal_invalid_precommitment", e))?;
            ensure(
                *deadline > 0,
                "seal_invalid_deadline",
                "RFQ deadline must be positive.",
            )?;
            let sell = validate_position_arg(sell_position)?;
            let _ = validate_position_arg(buy_position)?;
            argv.extend([
                "rfq".into(),
                "leg".into(),
                "--position".into(),
                sell,
                "--shares".into(),
                validate_positive_u128(shares, "shares")?,
                "--to-precommitment".into(),
                to_precommitment.trim().into(),
                "--trade-hash".into(),
                trade_hash.trim().into(),
                "--adapter".into(),
                pins().rfq_adapter.clone(),
                "--deadline".into(),
                deadline.to_string(),
            ]);
            disclosures.push(
                "RFQ Maker Visibility: contacted makers see pair, rounded size, and your accepted taker proof/nullifiers. Export an encrypted backup after RFQ activity."
                    .into(),
            );
        }
        SealAction::AccountExport { output_path } => {
            tid(true, "exporting an encrypted SEAL backup")?;
            req_tid = true;
            argv.extend([
                "account".into(),
                "export".into(),
                validate_safe_path(output_path, true)?,
            ]);
            disclosures.push(BACKUP_WARNING.into());
        }
    }
    if on_chain {
        argv.push("--execute".into());
    }
    Ok(SealCliInvocation {
        argv,
        tor_proxy_env: tor_env,
        seatbelt_profile: sbpl,
        requires_touch_id: req_tid,
        executes_on_chain: on_chain,
        prover_memory: check_prover_memory(&MemoryGovernor::default(), host_ram_bytes, None),
        disclosures,
    })
}

/// Validates a `seal-account` AES-256-GCM encrypted backup payload matching upstream `seal-cli/src/store.rs`.
pub fn validate_encrypted_backup_bytes(bytes: &[u8]) -> Result<(String, String), SealError> {
    ensure(
        !bytes.is_empty() && bytes.len() <= MAX_BACKUP_BYTES,
        "seal_invalid_backup",
        "Encrypted backup must be between 1 byte and 4 MiB.",
    )?;
    let parsed: Value = serde_json::from_slice(bytes).map_err(|_| {
        SealError::new(
            "seal_invalid_backup",
            "SEAL backup payload is not valid JSON.",
        )
    })?;
    let obj = parsed.as_object().ok_or_else(|| {
        SealError::new("seal_invalid_backup", "SEAL backup must be a JSON object.")
    })?;
    let format = obj.get("format").and_then(Value::as_str).unwrap_or("");
    let stack = obj.get("stack").and_then(Value::as_str).unwrap_or("");
    let nonce_b64 = obj.get("nonce").and_then(Value::as_str).unwrap_or("");
    let cipher_b64 = obj.get("ciphertext").and_then(Value::as_str).unwrap_or("");
    let nonce_bytes = BASE64_STANDARD.decode(nonce_b64).unwrap_or_default();
    let cipher_bytes = BASE64_STANDARD.decode(cipher_b64).unwrap_or_default();
    ensure(
        obj.len() == 4
            && format == "seal-account"
            && stack == "hash-based"
            && nonce_bytes.len() == 12
            && cipher_bytes.len() >= 17,
        "seal_invalid_backup",
        "Refused backup: expected encrypted seal-account (hash-based) envelope with 12-byte base64 AES-256-GCM nonce and ciphertext.",
    )?;
    Ok((format.into(), stack.into()))
}

pub(crate) fn write_atomic_owner_file(dest: &Path, bytes: &[u8]) -> Result<(), SealError> {
    let parent = dest.parent().ok_or_else(|| {
        SealError::new("seal_unsafe_path", "Target path has no parent directory.")
    })?;
    let tmp = parent.join(format!(".cloak-seal-atomic-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = crate::storage::create_new_owner_only_file(&tmp).map_err(|e| {
        SealError::new(
            "seal_backup_io",
            format!("Cannot create atomic temp file: {e}"),
        )
    })?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return err("seal_backup_io", format!("Atomic write failed: {e}"));
    }
    drop(file);
    if fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&tmp);
        return err(
            "seal_symlink_rejected",
            "Destination became a symbolic link.",
        );
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return err("seal_backup_io", format!("Atomic save failed: {e}"));
    }
    Ok(())
}

/// Builds a human-readable Private Inbox review checklist for an agent-proposed SEAL Sepolia action.
/// Performs zero network I/O and never reads or touches wallet keys.
pub fn review_draft(
    kind: &str,
    position: Option<&str>,
    amount_human: Option<&str>,
    recipient_seal: Option<&str>,
) -> Result<(String, String), SealError> {
    let normalized = kind.trim().to_ascii_lowercase();
    let (heading, specifics) = match normalized.as_str() {
        "deposit" => (
            "SEAL Sepolia Deposit Review",
            "Deposits are public on Sepolia (funding wallet, token, and amount are visible on-chain). Run Preview Deposit first, then confirm with Touch ID in Cloak → Private → SEAL.",
        ),
        "send_reclaimable" => (
            "SEAL Private Send Review (7-Day Reclaimable)",
            "Default safe mode: recipient claims privately, or you can reclaim 7 days after its committed root. Confirm with Touch ID in Cloak → Private → SEAL.",
        ),
        "send_final" => (
            "SEAL Private Send Review (Final Direct)",
            "Final on arrival: recipient receives immediately and you cannot reclaim it. Double-check the recipient fingerprint and confirm with Touch ID in Cloak → Private → SEAL.",
        ),
        "convert" => (
            "SEAL Private Aave V3 Convert Review",
            "Converts shielded shares between Private Cash and Private Aave V3 Earn inside the Sepolia pool. Quote minShares first, then confirm with Touch ID.",
        ),
        "withdraw" => (
            "SEAL Sepolia Public Withdrawal Review",
            "Withdrawals are public on Sepolia (recipient 0x address and amount are visible on-chain). Quote minAssets first, then confirm with Touch ID.",
        ),
        "rfq" => (
            "SEAL Private Swap (RFQ) Review",
            "Contacted quote makers see the trading pair, rounded size, and your accepted proof/nullifiers. Verify the pinned Sepolia RFQ adapter and confirm with Touch ID.",
        ),
        "backup" => (
            "SEAL Encrypted Backup Checklist",
            "Export an encrypted seal-account backup (0600) offline in Cloak → Private → SEAL and run Verify Backup on the saved file.",
        ),
        _ => {
            return err(
                "seal_invalid_review_kind",
                "Expected kind: deposit, send_reclaimable, send_final, convert, withdraw, rfq, or backup.",
            );
        }
    };
    let pos_line = match position.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => format!("- **Position:** `{}`\n", validate_position_arg(p)?),
        None => String::new(),
    };
    let amt_line = match amount_human.map(str::trim).filter(|s| !s.is_empty()) {
        Some(a) => {
            ensure(
                a.len() <= 48 && !has_forbidden_control_or_bidi(a),
                "seal_invalid_amount",
                "Amount preview contains invalid characters.",
            )?;
            format!("- **Requested amount:** `{a}`\n")
        }
        None => String::new(),
    };
    let rec_line = match recipient_seal.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => {
            let summary = validate_seal_address(r)?;
            format!(
                "- **Recipient SEAL address:** verified (`{}`, suite {}, {} chars)\n",
                summary.fingerprint, summary.suite, summary.length
            )
        }
        None => {
            ensure(
                !matches!(normalized.as_str(), "send_reclaimable" | "send_final"),
                "seal_invalid_address",
                "Private send review drafts require a valid recipient SEAL_... address.",
            )?;
            String::new()
        }
    };
    let body = format!(
        "# {heading}\n\n\
         - **Network:** Ethereum Sepolia Testnet (`chainId 11155111`; Ethereum mainnet is locked off)\n\
         - **Pinned Pool:** `{SEPOLIA_POOL}`\n\
         - **Pinned RFQ Adapter:** `{SEPOLIA_RFQ_ADAPTER}`\n\
         {pos_line}{amt_line}{rec_line}\n\
         ## Review Notes\n\n\
         {specifics}\n\n\
         ## Important Disclosures\n\n\
         - {SECURITY_DISCLOSURE}\n\
         - {BACKUP_WARNING}\n\
         - This draft was written with no wallet or private-key access. Execute only from Cloak's native Private → SEAL screen with Touch ID.\n"
    );
    Ok((heading.into(), body))
}

/// Atomically writes a cryptographically validated encrypted `seal-account` backup (`0600` + `O_NOFOLLOW`).
pub fn write_encrypted_backup_atomic(
    dest_path: &str,
    bytes: &[u8],
) -> Result<SealBackupReceipt, SealError> {
    let (format, stack) = validate_encrypted_backup_bytes(bytes)?;
    let clean = validate_safe_path(dest_path, true)?;
    write_atomic_owner_file(Path::new(&clean), bytes)?;
    Ok(SealBackupReceipt {
        path: clean,
        bytes: bytes.len(),
        sha256_hex: hex::encode(Sha256::digest(bytes)),
        mode_octal: "0600".into(),
        format,
        stack,
    })
}
