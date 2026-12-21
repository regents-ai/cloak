//! Arkhai Simple Compute Market (SCM) & Alkahest Escrow Engine.

pub mod evm;
pub mod identity;
pub mod mcp;
pub mod registry;
pub mod storefront;
pub use storefront::*;
pub use evm::{
    ArkhaiClearSignField, ArkhaiClearSignPreview, ArkhaiClearSignStep, ArkhaiNetwork,
    ArkhaiWalletStatus, BASE_MAINNET_CHAIN_ID, BASE_SEPOLIA_CHAIN_ID, BroadcastEscrowOutcome,
    BroadcastReclaimOutcome, ETH_MAINNET_CHAIN_ID, OnchainReceiptStatus,
    ArkhaiTransport, BroadcastArbiterOutcome, LiveArbiterReleaseRequest, LiveEscrowBroadcastRequest, LiveReclaimBroadcastRequest,
    broadcast_arbiter_release_with_tor, broadcast_create_escrow_with_tor, broadcast_reclaim_escrow_with_tor,
    build_arkhai_clear_sign_preview, build_raw_demand_commitment_bytes, encode_confirmation_confirm, encode_trusted_oracle_arbitrate,
    fetch_wallet_status_with_tor, reconcile_onchain_tx_with_tor, require_arkhai_transport_posture,
};
pub use mcp::{ArkhaiMcpContext, arkhai_mcp_tool_definitions, dispatch_arkhai_mcp_tool_with_context, dispatch_arkhai_mcp_tool_with_tor};
pub use identity::{ScmBuyerIdentity, ScmEd25519Signer, ScmPrincipal, ScmScheme};
pub use registry::{
    DEFAULT_ARKHAI_REGISTRY_URL, DEFAULT_ARKHAI_WEBAPP_LOGIN_URL, LiveOrderbookListing, LiveOrderbookSnapshot,
    LiveRegistryDescriptor, ScmCatalogEntry, ScmDiscoveryContext, ScmDiscoveryQuery, ScmDomainKind, ScmOfferingMode, ScmRegistryEntry,
    RegistryPublishRequest, bootstrap_registry_descriptor, discover_registries, discover_registries_blocking_with_tor,
    discover_registries_with_tor, publish_registry_listing, validate_registry_publish,
};

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::agent_home::{PolicyDimensions, PolicyEpochStore, PolicySnapshot};
use crate::app_platform::{EgressTransport, OwnerOnlyJournal, evaluate_egress_policy};
use crate::approval_contract::{
    ApprovalBindingV3, ExecutionRevalidationInput, verify_approval_binding_for_execution,
};
use crate::jcs::{MAX_JS_SAFE_INTEGER, sha256_prefixed_jcs};
use crate::models::detect_system_memory_gib;
use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;
use crate::spend_guard::parse_usd_to_micro;
use crate::taskmarket::{scan_brief_for_prompt_injection, scan_for_disclosure};
use crate::vault::is_valid_evm_address;

pub const MAX_RAW_QUOTE_INPUT_BYTES: usize = 16_384;
pub const ARKHAI_SIMULATION_HONESTY_NOTICE: &str =
    "Simulation mode — no funds leave your wallet. Switch to Live On-Chain for Ethereum Mainnet or Base Sepolia.";

const JOURNAL_FILE: &str = "arkhai_deals.json";
const GAS_BUFFER_CENTS: u64 = 50;
const MAX_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ArkhaiError {
    #[error("{message}")]
    Coded { code: &'static str, message: String },
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

impl ArkhaiError {
    pub fn coded(code: &'static str, msg: impl Into<String>) -> Self {
        Self::Coded { code, message: msg.into() }
    }
    pub const fn code(&self) -> &'static str {
        match self { Self::Coded { code, .. } => code, Self::Io(_) => "io_error" }
    }
}

fn ensure(ok: bool, code: &'static str, msg: impl Into<String>) -> Result<(), ArkhaiError> {
    if ok { Ok(()) } else { Err(ArkhaiError::coded(code, msg)) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArkhaiEvidenceState { UnpinnedLocalSimulation, Documented, SourceObserved, LiveVerified }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArkhaiGpu { H200, H100, B200, A100 }

impl ArkhaiGpu {
    pub const fn as_str(self) -> &'static str {
        match self { Self::H200 => "H200", Self::H100 => "H100", Self::B200 => "B200", Self::A100 => "A100" }
    }
    pub const fn expected_min_vram_gb(self) -> u32 {
        match self { Self::B200 => 180, Self::H200 => 141, Self::H100 | Self::A100 => 80 }
    }
    pub const fn reference_hourly_cents_per_gpu(self) -> u64 {
        match self { Self::B200 => 550, Self::H200 => 325, Self::H100 => 240, Self::A100 => 135 }
    }
    pub fn parse_case_insensitive(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "H200" => Some(Self::H200), "H100" => Some(Self::H100),
            "B200" => Some(Self::B200), "A100" => Some(Self::A100),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiContractPin {
    pub name: String,
    pub chain_id: u64,
    pub address: String,
    pub evidence_state: ArkhaiEvidenceState,
    pub write_supported: bool,
}

pub fn compiled_arkhai_contracts() -> Vec<ArkhaiContractPin> {
    evm::pinned_network_contracts()
}

pub fn verify_arkhai_contract(chain_id: u64, address: &str, require_write: bool) -> Result<ArkhaiContractPin, ArkhaiError> {
    let addr = address.trim();
    ensure(is_valid_evm_address(addr), "unpinned_contract", format!("invalid EVM '{addr}'"))?;
    let pin = compiled_arkhai_contracts()
        .into_iter()
        .find(|e| e.chain_id == chain_id && e.address.eq_ignore_ascii_case(addr))
        .ok_or_else(|| ArkhaiError::coded("unpinned_contract", format!("unpinned {addr}")))?;
    ensure(
        !require_write || (pin.write_supported && pin.evidence_state == ArkhaiEvidenceState::LiveVerified),
        "unpinned_contract",
        "read-only contract; live writes blocked",
    )?;
    Ok(pin)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiNetworkPosture {
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub allowed: bool,
    pub via_tor: bool,
    pub summary: String,
    pub block_reason: Option<String>,
}

pub fn evaluate_arkhai_network_posture(
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    has_tor_socket: bool,
) -> ArkhaiNetworkPosture {
    let policy = evaluate_egress_policy(security_profile, offline_session_enforced, false, has_tor_socket, EgressTransport::DirectPrivateCloudOnly);
    let summary = if offline_session_enforced {
        "Offline Session · Local simulation"
    } else {
        match security_profile {
            SecurityProfile::LocalOnly => "Local only · Offline",
            SecurityProfile::AnonCloud => "Anon only · Direct HTTPS blocked (Tor planned next)",
            SecurityProfile::PrivateCloud => "Private Cloud · Direct HTTPS",
        }
    };
    let block_reason = if !offline_session_enforced && security_profile == SecurityProfile::AnonCloud {
        Some("Anon Cloud requires Tor; Arkhai live RPC and orderbook currently use direct HTTPS (Tor planned next).".into())
    } else {
        policy.reason
    };
    ArkhaiNetworkPosture { security_profile, offline_session_enforced, allowed: policy.allowed, via_tor: false, summary: summary.into(), block_reason }
}

pub fn evaluate_arkhai_network_posture_with_tor(
    security_profile: SecurityProfile, offline_session_enforced: bool, tor_socks_proxy: Option<&str>,
) -> ArkhaiNetworkPosture {
    let policy = crate::app_platform::evaluate_egress_policy_with_tor_proxy(
        security_profile, offline_session_enforced, false, tor_socks_proxy, EgressTransport::HttpsTorCapable,
    );
    let summary = match security_profile {
        _ if offline_session_enforced => "Offline Session · Local simulation",
        SecurityProfile::LocalOnly => "Local only · Offline",
        SecurityProfile::AnonCloud if policy.allowed => "Anon only · Tor SOCKS5",
        SecurityProfile::AnonCloud => "Anon only · Start Tor to connect",
        SecurityProfile::PrivateCloud if policy.use_tor => "Private Cloud · Tor SOCKS5",
        SecurityProfile::PrivateCloud => "Private Cloud · Direct HTTPS",
    };
    ArkhaiNetworkPosture {
        security_profile, offline_session_enforced, allowed: policy.allowed, via_tor: policy.use_tor,
        summary: summary.into(), block_reason: policy.reason,
    }
}

pub fn u128_to_be32(value: u128) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[16..].copy_from_slice(&value.to_be_bytes());
    out
}

pub fn be32_to_hex(bytes: &[u8; 32]) -> String { format!("0x{}", hex::encode(bytes)) }
pub fn format_usd_cents(cents: u64) -> String { format!("${}.{:02}", cents / 100, cents % 100) }

pub fn checked_escrow_total_cents(rate: u64, hours: u64, fees: u64) -> Result<(u64, [u8; 32]), ArkhaiError> {
    ensure(rate > 0 && (1..=9_999).contains(&hours), "invalid_input", "bad rate/hours")?;
    let total = u128::from(rate)
        .checked_mul(u128::from(hours))
        .and_then(|b| b.checked_add(u128::from(fees)))
        .ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "escrow total overflowed"))?;
    ensure(total <= MAX_JS_SAFE_INTEGER as u128, "arithmetic_overflow", "exceeds JCS safe ceiling")?;
    let micro = total.checked_mul(10_000).ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "micro-USD overflow"))?;
    Ok((total as u64, u128_to_be32(micro)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedQuoteRow {
    pub reference: String,
    pub gpu: ArkhaiGpu,
    pub total_cents: u64,
    pub canonical_line: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteExtractionResult {
    pub canonical_quotes_text: String,
    pub rows: Vec<ExtractedQuoteRow>,
    pub scrubbed_count: usize,
    pub disclosure_blocked: bool,
    pub disclosure_findings: Vec<String>,
    pub injection_flagged: bool,
    pub injection_reasons: Vec<String>,
}

struct QuoteRe { price: Regex, fee: Regex, count: Regex, dur: Regex, iso: Regex, rel: Regex }

fn quote_re() -> &'static QuoteRe {
    static RE: OnceLock<QuoteRe> = OnceLock::new();
    RE.get_or_init(|| QuoteRe {
        price: Regex::new(r"(?i)(?:\$|usd\s*)([0-9]{1,6}(?:\.[0-9]{1,2})?)\s*(?:/\s*(?:hr|hour|h)|per\s+h(?:our)?)").expect("p"),
        fee: Regex::new(r"(?i)(?:(?:fees?\s*[:=]?\s*\$?|plus\s*\$?)([0-9]{1,6}(?:\.[0-9]{1,2})?)|\$([0-9]{1,6}(?:\.[0-9]{1,2})?)\s*fees?)").expect("f"),
        count: Regex::new(r"(?i)\b([1-9][0-9]{0,2})\s*(?:x|×|gpus?)\s*(H200|H100|B200|A100)\b").expect("c"),
        dur: Regex::new(r"(?i)\b([1-9][0-9]{0,3})\s*(hours?|hrs?|h|days?|d)\b").expect("d"),
        iso: Regex::new(r"\b([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2})Z\b").expect("i"),
        rel: Regex::new(r"(?i)(?:expires?|valid)\s+(?:in\s+|for\s+)?([1-9][0-9]{0,2})\s*(h|hr|hrs|hours?|m|min|mins)").expect("r"),
    })
}

fn usd_cents(raw: &str) -> Option<u64> { parse_usd_to_micro(raw).map(|m| m / 10_000) }

fn json_cents(m: &serde_json::Map<String, Value>, cents_k: &str, usd_keys: &[&str]) -> Option<u64> {
    m.get(cents_k).and_then(Value::as_u64).or_else(|| {
        usd_keys.iter().find_map(|k| match m.get(*k)? {
            Value::String(s) => usd_cents(s),
            Value::Number(n) => usd_cents(&format!("{:.2}", n.as_f64()?)),
            _ => None,
        })
    })
}

fn sanitize_ref(raw: &str, idx: usize) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '|'))
        .collect();
    let t = clean.trim().trim_matches(|c| matches!(c, ':' | '-' | '"' | '\''));
    if t.is_empty() || t == "?" || t.contains('@') || t.contains("http") {
        return format!("quote-{}", idx + 1);
    }
    let s: String = t.chars().take(48).collect();
    if s.trim().is_empty() { format!("quote-{}", idx + 1) } else { s.trim().into() }
}

struct RowSpec<'a> {
    reference: String,
    gpu: ArkhaiGpu,
    count: u32,
    hours: u32,
    rate: u64,
    fees: Option<u64>,
    expiry: String,
    low: &'a str,
}

fn make_row(spec: RowSpec<'_>) -> Option<ExtractedQuoteRow> {
    let f = spec.fees.unwrap_or(0);
    let (total_cents, _) = checked_escrow_total_cents(spec.rate, u64::from(spec.hours), f).ok()?;
    let mut warnings = Vec::new();
    if spec.fees.is_none() { warnings.push("Fees unstated (defaulted to 0.00).".into()); }
    if ["auto-renew", "autorenew", "recurring"].iter().any(|k| spec.low.contains(k)) {
        warnings.push("Auto-renewal clause detected — enforce fixed-term cap.".into());
    }
    if ["egress", "bandwidth fee", "storage fee"].iter().any(|k| spec.low.contains(k)) {
        warnings.push("Egress/storage fee mentioned — confirm all-in cap.".into());
    }
    if !["non-preempt", "dedicated", "fixed-term"].iter().any(|k| spec.low.contains(k)) {
        warnings.push("Preemption SLA unverified.".into());
    }
    let canonical_line = format!(
        "{} | {} | {} | {} | USD | {}.{:02} | {}.{:02} | {}",
        spec.reference, spec.gpu.as_str(), spec.count, spec.hours, spec.rate / 100, spec.rate % 100, f / 100, f % 100, spec.expiry,
    );
    Some(ExtractedQuoteRow { reference: spec.reference, gpu: spec.gpu, total_cents, canonical_line, warnings })
}

fn parse_line(
    line: &str, idx: usize, def_gpu: ArkhaiGpu, def_cnt: u32, def_hrs: u32, now: DateTime<Utc>, def_exp: &str,
) -> Option<ExtractedQuoteRow> {
    let re = quote_re();
    let low = line.to_ascii_lowercase();
    let p: Vec<&str> = line.split('|').map(str::trim).collect();
    if p.len() == 8 && p[4].eq_ignore_ascii_case("USD") && re.iso.is_match(p[7]) {
        if let (Some(gpu), Ok(count), Ok(hours), Some(rate), Some(fees)) = (
            ArkhaiGpu::parse_case_insensitive(p[1]), p[2].parse(), p[3].parse(), usd_cents(p[5]), usd_cents(p[6]),
        ) && (1..=999).contains(&count) && (1..=9_999).contains(&hours) && rate > 0 {
            return make_row(RowSpec { reference: sanitize_ref(p[0], idx), gpu, count, hours, rate, fees: Some(fees), expiry: p[7].into(), low: &low });
        }
    }
    let rate = re.price.captures(line).and_then(|c| usd_cents(&c[1])).filter(|&c| c > 0)?;
    let up = line.to_ascii_uppercase();
    let (gpu, count) = re.count.captures(line).map_or_else(
        || {
            let g = ["H200", "B200", "H100", "A100"].into_iter().find(|k| up.contains(k)).and_then(ArkhaiGpu::parse_case_insensitive).unwrap_or(def_gpu);
            (g, def_cnt.clamp(1, 999))
        },
        |c| (ArkhaiGpu::parse_case_insensitive(&c[2]).unwrap_or(def_gpu), c[1].parse().unwrap_or(def_cnt).clamp(1, 999)),
    );
    let hrs = re.dur.captures(line).map_or(def_hrs, |c| {
        let n = c[1].parse::<u32>().unwrap_or(def_hrs);
        if c[2].starts_with(['d', 'D']) { n.saturating_mul(24) } else { n }
    });
    let exp = re.iso.captures(line).map(|c| format!("{}Z", &c[1])).or_else(|| {
        re.rel.captures(line).map(|c| {
            let n = c[1].parse::<i64>().unwrap_or(2).clamp(1, 168);
            let dt = if c[2].starts_with(['m', 'M']) { Duration::minutes(n) } else { Duration::hours(n) };
            (now + dt).format("%Y-%m-%dT%H:%MZ").to_string()
        })
    });
    let prefix = line.split([':', '|']).next().unwrap_or("");
    let fees = re.fee.captures(line).and_then(|c| c.get(1).or_else(|| c.get(2))).and_then(|m| usd_cents(m.as_str()));
    make_row(RowSpec {
        reference: sanitize_ref(prefix, idx),
        gpu,
        count,
        hours: hrs.clamp(1, 9_999),
        rate,
        fees,
        expiry: exp.unwrap_or_else(|| def_exp.into()),
        low: &low,
    })
}

pub fn extract_and_scrub_quotes(
    raw_input: &str, default_gpu: ArkhaiGpu, default_count: u32, default_hours: u32,
    now: DateTime<Utc>, private_terms: &[String], private_corpus: &[(String, String)],
) -> Result<QuoteExtractionResult, ArkhaiError> {
    ensure(raw_input.len() <= MAX_RAW_QUOTE_INPUT_BYTES, "invalid_input", "quote paste > 16 KiB")?;
    let inj = scan_brief_for_prompt_injection(raw_input);
    let leak = scan_for_disclosure(raw_input.as_bytes(), private_terms, private_corpus);
    let (scrubbed, scrubbed_count) = PrivacyShield::scrub_secrets(raw_input);
    let mut findings = leak.findings;
    if scrubbed_count > 0 && findings.is_empty() {
        findings.push(format!("PrivacyShield detected {scrubbed_count} secret pattern(s)."));
    }
    let blocked = scrubbed_count > 0 || leak.secret_count > 0 || !leak.private_term_hits.is_empty() || !leak.corpus_overlap_hits.is_empty();
    if inj.flagged || blocked {
        return Ok(QuoteExtractionResult {
            canonical_quotes_text: String::new(), rows: Vec::new(), scrubbed_count,
            disclosure_blocked: blocked, disclosure_findings: findings,
            injection_flagged: inj.flagged, injection_reasons: inj.reasons,
        });
    }
    let def_exp = (now + Duration::hours(2)).format("%Y-%m-%dT%H:%MZ").to_string();
    let mut rows = Vec::new();
    if let Ok(val) = serde_json::from_str::<Value>(scrubbed.trim()) {
        let items: Vec<&Value> = match &val {
            Value::Array(a) => a.iter().take(3).collect(),
            Value::Object(m) => m.get("quotes").and_then(Value::as_array).map(|a| a.iter().take(3).collect()).unwrap_or_else(|| vec![&val]),
            _ => Vec::new(),
        };
        for (i, item) in items.into_iter().enumerate() {
            let Some(m) = item.as_object() else { continue };
            let Some(rate) = json_cents(m, "hourlyVmCents", &["hourlyUsd", "vmPerHour"]).filter(|&c| c > 0) else { continue };
            let rf = ["reference", "seller", "provider"].iter().find_map(|k| m.get(*k).and_then(Value::as_str)).unwrap_or("");
            let gpu = m.get("gpu").and_then(Value::as_str).and_then(ArkhaiGpu::parse_case_insensitive).unwrap_or(default_gpu);
            let count = m.get("count").or_else(|| m.get("gpuCount")).and_then(Value::as_u64).unwrap_or(u64::from(default_count)).clamp(1, 999) as u32;
            let hours = m.get("hours").or_else(|| m.get("durationHours")).and_then(Value::as_u64).unwrap_or(u64::from(default_hours)).clamp(1, 9_999) as u32;
            let expiry = m.get("expiryUtc").or_else(|| m.get("expiresAt")).and_then(Value::as_str).and_then(|s| quote_re().iso.captures(s).map(|c| format!("{}Z", &c[1]))).unwrap_or_else(|| def_exp.clone());
            let low = item.to_string().to_ascii_lowercase();
            if let Some(row) = make_row(RowSpec {
                reference: sanitize_ref(rf, i),
                gpu,
                count,
                hours,
                rate,
                fees: json_cents(m, "feesCents", &["feesUsd", "totalFees"]),
                expiry,
                low: &low,
            }) {
                rows.push(row);
            }
        }
    } else {
        for line in scrubbed.lines().map(|l| l.trim().trim_start_matches('\u{FEFF}')).filter(|l| !l.is_empty()) {
            if rows.len() >= 3 { break; }
            if let Some(r) = parse_line(line, rows.len(), default_gpu, default_count, default_hours, now, &def_exp) { rows.push(r); }
        }
    }
    rows.sort_by_key(|r| r.total_cents);
    let canonical_quotes_text = rows.iter().map(|r| r.canonical_line.as_str()).collect::<Vec<_>>().join("\n");
    Ok(QuoteExtractionResult {
        canonical_quotes_text, rows, scrubbed_count, disclosure_blocked: false,
        disclosure_findings: findings, injection_flagged: false, injection_reasons: Vec::new(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeIntentRequest {
    pub workload_label: String,
    pub required_vram_gb: u32,
    pub hours: u32,
    pub max_budget_cents: u64,
    #[serde(default)]
    pub prefer_private_weights: bool,
    #[serde(default)]
    pub needs_dedicated_vm: bool,
    pub host_ram_gb_override: Option<u64>,
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    #[serde(default)]
    pub has_tor_socket: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComputeRailKind {
    LocalAppleSilicon,
    PrivateCloudInference,
    AntseedSwarm,
    ArkhaiScm,
    NoFeasibleRoute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RailScoreCard {
    pub rail: ComputeRailKind,
    pub title: String,
    pub eligible: bool,
    pub recommended: bool,
    pub estimated_total_cents: u64,
    pub privacy_posture: String,
    pub summary: String,
    pub block_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeRouteRecommendation {
    pub recommended_rail: ComputeRailKind,
    pub headline: String,
    pub rationale: String,
    pub rails: Vec<RailScoreCard>,
    pub posture: ArkhaiNetworkPosture,
}

pub fn route_compute_intent(req: &ComputeIntentRequest) -> ComputeRouteRecommendation {
    let posture = evaluate_arkhai_network_posture(req.security_profile, req.offline_session_enforced, req.has_tor_socket);
    route_with_posture(req, posture)
}

fn route_with_posture(req: &ComputeIntentRequest, posture: ArkhaiNetworkPosture) -> ComputeRouteRecommendation {
    let ram = req.host_ram_gb_override.unwrap_or_else(|| detect_system_memory_gib().unwrap_or(16));
    let hrs = u64::from(req.hours.clamp(1, 9_999));
    let usable = (ram.saturating_mul(70) / 100).max(4);
    let host_label = "device";
    let fits_ram = u64::from(req.required_vram_gb) <= usable;
    let local_ok = fits_ram && !req.needs_dedicated_vm;
    let gpu = match req.required_vram_gb { 142.. => ArkhaiGpu::B200, 81..=141 => ArkhaiGpu::H200, 49..=80 => ArkhaiGpu::H100, _ => ArkhaiGpu::A100 };
    let gpus = req.required_vram_gb.div_ceil(gpu.expected_min_vram_gb()).clamp(1, 8);
    let live_quote = if posture.allowed {
        registry::best_live_per_gpu_hourly_cents(gpu, Utc::now())
    } else {
        None
    };
    let per_gpu_hourly = live_quote.as_ref().map_or_else(|| gpu.reference_hourly_cents_per_gpu(), |(c, _)| *c);
    let ark_est = per_gpu_hourly.saturating_mul(u64::from(gpus)).saturating_mul(hrs);
    let ark_price_tag = live_quote.as_ref().map_or_else(
        || format!("Est. {} for {hrs} h + HW check.", format_usd_cents(ark_est)),
        |(_, host)| format!("Live {} for {hrs} h ({host}).", format_usd_cents(ark_est)),
    );
    let (cld_est, swm_est) = (120u64.saturating_mul(hrs), 85u64.saturating_mul(hrs));
    let within_budget = |est: u64| req.max_budget_cents == 0 || est <= req.max_budget_cents;
    let budget_blk = |est: u64| {
        (req.max_budget_cents > 0 && est > req.max_budget_cents).then(|| {
            format!("Est. {} exceeds {} ceiling.", format_usd_cents(est), format_usd_cents(req.max_budget_cents))
        })
    };
    let cld_ok = posture.allowed && !req.needs_dedicated_vm && !req.prefer_private_weights && within_budget(cld_est);
    let swm_ok = posture.allowed
        && req.security_profile == SecurityProfile::PrivateCloud
        && !req.offline_session_enforced
        && !req.needs_dedicated_vm
        && !req.prefer_private_weights
        && within_budget(swm_est);
    let ark_ok = posture.allowed && within_budget(ark_est);
    let local_blk = if local_ok {
        None
    } else if !fits_ram && req.needs_dedicated_vm {
        Some(format!("Needs {} GB (> ~{usable} GB safe RAM on this {ram} GB {host_label}) and a dedicated VM.", req.required_vram_gb))
    } else if !fits_ram {
        Some(format!("Needs {} GB, exceeding ~{usable} GB safe RAM on this {ram} GB {host_label}.", req.required_vram_gb))
    } else {
        Some("Workload requires a dedicated remote VM.".into())
    };
    let ark_blk = posture.block_reason.clone().or_else(|| budget_blk(ark_est));
    let vm_blk = (req.needs_dedicated_vm || req.prefer_private_weights).then(|| String::from("Needs dedicated VM/private weights."));
    let cld_blk = posture.block_reason.clone().or_else(|| vm_blk.clone()).or_else(|| budget_blk(cld_est));
    let swm_blk = if req.offline_session_enforced || req.security_profile == SecurityProfile::LocalOnly {
        posture.block_reason.clone()
    } else if req.security_profile == SecurityProfile::AnonCloud {
        Some("Anon Cloud (Tor-only) blocks Antseed P2P.".into())
    } else if !posture.allowed {
        posture.block_reason.clone()
    } else {
        vm_blk.or_else(|| budget_blk(swm_est))
    };
    let mut rails: Vec<RailScoreCard> = [
        (ComputeRailKind::LocalAppleSilicon, format!("This {host_label} ({ram} GB)"), local_ok, 0, "On-device · $0", format!("{} GB vs ~{usable} GB safe budget.", req.required_vram_gb), local_blk.clone()),
        (ComputeRailKind::ArkhaiScm, format!("Arkhai SCM ({gpus} × {})", gpu.as_str()), ark_ok, ark_est, if posture.via_tor { "Dedicated VM · Tor" } else { "Dedicated VM" }, ark_price_tag, ark_blk),
        (ComputeRailKind::PrivateCloudInference, "Private Cloud Inference".into(), cld_ok, cld_est, if posture.via_tor { "ZDR/TEE · Tor" } else { "ZDR/TEE API" }, format!("Token-metered (est. {}).", format_usd_cents(cld_est)), cld_blk),
        (ComputeRailKind::AntseedSwarm, "Antseed P2P Swarm".into(), swm_ok, swm_est, "Peer inference · Private Cloud", format!("Peer burst (est. {}).", format_usd_cents(swm_est)), swm_blk),
    ]
    .into_iter()
    .map(|(rail, title, eligible, estimated_total_cents, priv_p, summary, block_reason)| RailScoreCard {
        rail, title, eligible, recommended: false, estimated_total_cents, privacy_posture: priv_p.into(), summary, block_reason,
    })
    .collect();
    let priority: &[ComputeRailKind] = if req.needs_dedicated_vm || req.prefer_private_weights || req.required_vram_gb > 80 {
        &[ComputeRailKind::LocalAppleSilicon, ComputeRailKind::ArkhaiScm, ComputeRailKind::PrivateCloudInference, ComputeRailKind::AntseedSwarm]
    } else {
        &[ComputeRailKind::LocalAppleSilicon, ComputeRailKind::PrivateCloudInference, ComputeRailKind::AntseedSwarm, ComputeRailKind::ArkhaiScm]
    };
    let rec = priority
        .iter()
        .copied()
        .find(|kind| rails.iter().any(|r| r.rail == *kind && r.eligible))
        .unwrap_or(ComputeRailKind::NoFeasibleRoute);
    if let Some(chosen) = rails.iter_mut().find(|r| r.rail == rec && r.eligible) {
        chosen.recommended = true;
    }
    let (headline, rationale) = match rec {
        ComputeRailKind::LocalAppleSilicon => (
            format!("Run locally on this {ram} GB {host_label} ($0)"),
            if let Some(ref block) = posture.block_reason {
                format!("{} GB fits ~{usable} GB safe local RAM at $0; outbound compute is disabled ({}).", req.required_vram_gb, block.trim_end_matches('.'))
            } else {
                format!("{} GB fits ~{usable} GB safe local RAM at $0.", req.required_vram_gb)
            },
        ),
        ComputeRailKind::ArkhaiScm => (format!("Burst to Arkhai SCM ({gpus} × {} · est. {})", gpu.as_str(), format_usd_cents(ark_est)), "Dedicated VRAM or private weights; Alkahest caps exposure with a reclaim deadline.".into()),
        ComputeRailKind::PrivateCloudInference => (format!("Route to Private Cloud (est. {})", format_usd_cents(cld_est)), "Fits ZDR cloud inference without VM provisioning.".into()),
        ComputeRailKind::AntseedSwarm => (format!("Route to Antseed Swarm (est. {})", format_usd_cents(swm_est)), "Public burst fits decentralized swarm pricing.".into()),
        ComputeRailKind::NoFeasibleRoute => {
            let local_reason = local_blk.as_deref().unwrap_or("local host cannot satisfy workload").trim_end_matches('.');
            let remote_reason = if let Some(ref block) = posture.block_reason {
                block.trim_end_matches('.').to_string()
            } else if req.max_budget_cents > 0 {
                format!("all compatible remote rails exceed the {} budget ceiling", format_usd_cents(req.max_budget_cents))
            } else {
                "no remote rail satisfies the current security posture and workload constraints".into()
            };
            ("No feasible compute route".into(), format!("No feasible route: local ineligible ({local_reason}); remote blocked ({remote_reason})."))
        }
    };
    ComputeRouteRecommendation { recommended_rail: rec, headline, rationale, rails, posture }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlkahestStage { Demand, EscrowLocked, ArbiterCheck, Fulfilled, Settled, Reclaimable, Reclaimed, Disputed }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlkahestSettlementOutcome {
    Collected,
    #[serde(alias = "manualRequired")]
    ManualRequired,
    Expired,
    Reclaimed,
    Failed,
}

impl AlkahestSettlementOutcome {
    pub fn ends_deal(self) -> bool { matches!(self, Self::Expired | Self::Reclaimed | Self::Failed) }
    pub fn requires_operator(self) -> bool { self == Self::ManualRequired }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Collected => "collected", Self::ManualRequired => "manual_required", Self::Expired => "expired",
            Self::Reclaimed => "reclaimed", Self::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Option<Self> { Self::deserialize(Value::String(s.into())).ok() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArbiterKind { #[default] HardwareTruthProbe, SignedSshBenchmark, ManualOwnerRelease, TrustedOracle, Confirmation, Trivial }

impl ArbiterKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HardwareTruthProbe => "hardwareTruthProbe", Self::SignedSshBenchmark => "signedSshBenchmark",
            Self::ManualOwnerRelease => "manualOwnerRelease", Self::TrustedOracle => "trustedOracle",
            Self::Confirmation => "confirmation", Self::Trivial => "trivial",
        }
    }

    const fn contract(self) -> Self {
        match self {
            Self::HardwareTruthProbe | Self::SignedSshBenchmark => Self::TrustedOracle,
            Self::ManualOwnerRelease => Self::Confirmation,
            other => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DealTerms {
    pub reference: String,
    pub gpu: ArkhaiGpu,
    pub gpu_count: u32,
    pub hours: u32,
    pub hourly_vm_cents: u64,
    pub fees_cents: u64,
    pub total_cents: u64,
    pub cap_u256_hex: String,
    pub reclaim_deadline_utc: String,
    pub approval_digest_a: String,
    pub approval_digest_b: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProbeInput {
    pub raw_text: Option<String>,
    pub gpu_model: Option<String>,
    pub gpu_count: Option<u32>,
    pub vram_gb_per_gpu: Option<u32>,
    pub ecc_enabled: Option<bool>,
    pub nvlink_gbps: Option<u32>,
    pub tflops: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareTruthReport {
    pub passed: bool,
    pub promised_gpu: ArkhaiGpu,
    pub promised_count: u32,
    pub promised_min_vram_gb: u32,
    pub delivered_gpu: String,
    pub delivered_count: u32,
    pub delivered_vram_gb: u32,
    pub ecc_enabled: Option<bool>,
    pub nvlink_gbps: Option<u32>,
    pub tflops: Option<u32>,
    pub failure_reasons: Vec<String>,
    pub verified_at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DealReceipt {
    pub receipt_sha256: String,
    pub hardware_passed: bool,
    pub shareable_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlkahestDeal {
    pub deal_id: String,
    #[serde(flatten)]
    pub terms: DealTerms,
    pub max_exposure_after_reclaim_cents: u64,
    pub arbiter_kind: ArbiterKind,
    pub stage: AlkahestStage,
    pub evidence_state: ArkhaiEvidenceState,
    pub step_a_approved_at_utc: Option<String>,
    pub step_b_approved_at_utc: Option<String>,
    pub hardware_report: Option<HardwareTruthReport>,
    pub receipt: Option<DealReceipt>,
    pub proposal_source: Option<String>,
    #[serde(default)]
    pub network: ArkhaiNetwork,
    #[serde(default)]
    pub live_broadcast: bool,
    #[serde(default)]
    pub escrow_contract: Option<String>,
    #[serde(default)]
    pub token_address: Option<String>,
    #[serde(default)]
    pub arbiter_address: Option<String>,
    #[serde(default)]
    pub escrow_uid: Option<String>,
    #[serde(default)]
    pub approve_tx_hash: Option<String>,
    #[serde(default)]
    pub escrow_tx_hash: Option<String>,
    #[serde(default)]
    pub reclaim_tx_hash: Option<String>,
    #[serde(default)] pub arbiter_tx_hash: Option<String>,
    #[serde(default)] pub fulfillment_uid: Option<String>,
    #[serde(default)]
    pub broadcast_status: Option<String>,
    #[serde(default)]
    pub last_reconciled_at_utc: Option<String>,
    #[serde(default)] pub settlement_outcome: Option<AlkahestSettlementOutcome>,
}

impl AlkahestDeal {
    fn record_outcome(&mut self, status: &str, confirmed: bool, stage: AlkahestStage, now: DateTime<Utc>) {
        self.broadcast_status = Some(status.into());
        self.last_reconciled_at_utc = Some(now.to_rfc3339());
        if confirmed {
            self.stage = stage;
            self.evidence_state = ArkhaiEvidenceState::LiveVerified;
        }
    }

    fn in_flight(&self) -> bool {
        matches!(self.broadcast_status.as_deref(), Some(
            "approvePending" | "pendingReceipt" | "reclaimPending" | "arbiterPending" | "lockSubmitting" | "reclaimSubmitting"
        ))
    }

    pub fn needs_receipt(&self) -> bool {
        self.in_flight() || (
            self.broadcast_status.as_deref() == Some("confirmed")
                && !self.is_ended()
                && self.escrow_uid.is_none()
                && self.escrow_tx_hash.is_some()
                && self.latest_tx() == self.escrow_tx_hash.as_deref()
        )
    }

    pub fn latest_tx(&self) -> Option<&str> {
        let arbiter = self.arbiter_tx_hash.as_deref();
        match self.broadcast_status.as_deref() {
            Some("approvePending") => self.approve_tx_hash.as_deref(),
            Some("pendingReceipt" | "lockSubmitting") => self.escrow_tx_hash.as_deref(),
            Some("reclaimPending" | "reclaimSubmitting") => self.reclaim_tx_hash.as_deref(),
            Some("arbiterPending" | "arbiterReverted") => arbiter,
            _ => self.reclaim_tx_hash.as_deref().or(arbiter).or(self.escrow_tx_hash.as_deref()).or(self.approve_tx_hash.as_deref()),
        }
    }

    pub fn is_ended(&self) -> bool {
        matches!(self.stage, AlkahestStage::Settled | AlkahestStage::Reclaimed)
            || self.settlement_outcome.is_some_and(AlkahestSettlementOutcome::ends_deal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArkhaiProposalStatus { PendingOwnerApproval, Approved, Rejected }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDealProposal {
    pub proposal_id: String,
    pub caller_label: String,
    pub is_remote: bool,
    #[serde(flatten)]
    pub terms: DealTerms,
    pub rationale: String,
    pub status: ArkhaiProposalStatus,
    #[serde(default)]
    pub approval_binding_v3: Option<ApprovalBindingV3>,
    #[serde(default)]
    pub approval_binding_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDealRequest {
    pub reference: String,
    pub gpu: ArkhaiGpu,
    pub gpu_count: u32,
    pub hours: u32,
    pub hourly_vm_cents: u64,
    pub fees_cents: u64,
    #[serde(default)]
    pub arbiter_kind: ArbiterKind,
    pub reclaim_deadline_utc: Option<String>,
    pub contract_address: Option<String>,
    pub chain_id: Option<u64>,
    #[serde(default)]
    pub live_broadcast: bool,
    pub proposal_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralNodeSpec {
    pub engine: String,
    pub transport: String,
    pub lease_expires_utc: String,
    pub allowed: bool,
    pub block_reason: Option<String>,
    pub launch_command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedFundingPlan {
    pub total_funding_cents: u64,
    pub exact_u256_hex: String,
    pub dust_cents: u64,
    pub privacy_rail: String,
    pub ephemeral_buyer_note: String,
    pub live_broadcast_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BountyMarginReport {
    pub compute_share_pct: u8,
    pub within_safe_margin: bool,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiUserConfig {
    #[serde(default)]
    pub network: ArkhaiNetwork,
    #[serde(default)]
    pub live_mode: bool,
    #[serde(default)]
    pub registry_url: Option<String>,
    #[serde(default)]
    pub custom_rpc_url: Option<String>,
    #[serde(default)] pub registries: Vec<ScmRegistryEntry>,
}

impl ArkhaiUserConfig {
    pub fn effective_registries(&self) -> Vec<ScmRegistryEntry> {
        let mut entries = self.registries.clone();
        if entries.is_empty() && let Some(url) = self.registry_url.as_deref().filter(|s| !s.trim().is_empty()) {
            entries.push(ScmRegistryEntry::new(url));
        }
        entries.retain(|e| e.enabled);
        entries
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiActionBlocker {
    pub code: String,
    pub summary: String,
    pub human_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiActionGraph {
    pub stage: String,
    pub headline: String,
    pub next_step: String,
    pub blockers: Vec<ArkhaiActionBlocker>,
    pub available_agent_tools: Vec<String>,
    pub blocked_agent_tools: Vec<ArkhaiActionBlocker>,
    pub expired_demand_count: usize,
    pub expired_proposal_count: usize,
    pub in_flight_tx_count: usize,
    pub disputed_awaiting_deadline_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiSnapshot {
    pub evidence_state: ArkhaiEvidenceState,
    pub honesty_notice: String,
    pub posture: ArkhaiNetworkPosture,
    pub config: ArkhaiUserConfig,
    pub contracts: Vec<ArkhaiContractPin>,
    pub active_deal_count: usize,
    pub reclaimable_deal_count: usize,
    pub pending_proposal_count: usize,
    pub deals: Vec<AlkahestDeal>,
    pub proposals: Vec<AgentDealProposal>,
    pub action_graph: ArkhaiActionGraph,
    #[serde(default)] pub buyer_identity: Option<ScmBuyerIdentity>,
    #[serde(default)] pub agreements: Vec<ScmAgreementRecord>,
    #[serde(default)] pub seller_listings: Vec<ScmSellerListingRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalState {
    #[serde(default)]
    config: ArkhaiUserConfig,
    deals: Vec<AlkahestDeal>,
    proposals: Vec<AgentDealProposal>,
    #[serde(default)] pub agreements: Vec<ScmAgreementRecord>,
    #[serde(default)] pub seller_listings: Vec<ScmSellerListingRecord>,
}

fn parse_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw).ok().map(|dt| dt.with_timezone(&Utc))
}

fn build_terms(req: &CreateDealRequest, now: DateTime<Utc>) -> Result<DealTerms, ArkhaiError> {
    let r = req.reference.trim();
    ensure(!r.is_empty() && r.chars().count() <= 80, "invalid_input", "reference must be 1..=80 chars")?;
    ensure((1..=999).contains(&req.gpu_count) && (1..=9_999).contains(&req.hours), "invalid_input", "bad count/hours")?;
    let (total_cents, cap_be32) = checked_escrow_total_cents(req.hourly_vm_cents, u64::from(req.hours), req.fees_cents)?;
    let cap_u256_hex = be32_to_hex(&cap_be32);
    let dl = match req.reclaim_deadline_utc.as_deref() {
        Some(s) => parse_utc(s).ok_or_else(|| ArkhaiError::coded("invalid_input", "bad RFC3339 deadline"))?,
        None => now + Duration::hours(i64::from(req.hours) + 1),
    };
    ensure(dl > now, "invalid_input", "reclaimDeadlineUtc must be in the future")?;
    let dl_str = dl.to_rfc3339();
    let ser = |e: crate::jcs::JcsError| ArkhaiError::coded("serialization_error", e.to_string());
    let approval_digest_a = sha256_prefixed_jcs(&json!({
        "kind": "arkhai.alkahest.stepA.demand.v1", "reference": r, "gpu": req.gpu.as_str(),
        "gpuCount": req.gpu_count, "hours": req.hours, "maxTotalCents": total_cents,
        "arbiterKind": req.arbiter_kind.as_str(), "reclaimDeadlineUtc": dl_str, "authorizesFunds": false,
    })).map_err(ser)?;
    let net = req.chain_id.and_then(ArkhaiNetwork::from_chain_id).unwrap_or(ArkhaiNetwork::EthereumMainnet);
    let escrow_addr = if req.live_broadcast {
        req.contract_address.as_deref().or_else(|| net.escrow_contract()).unwrap_or("")
    } else {
        ""
    };
    let approval_digest_b = sha256_prefixed_jcs(&json!({
        "kind": "arkhai.alkahest.stepB.escrowCap.v1", "stepADigest": approval_digest_a, "capU256Hex": cap_u256_hex,
        "maxExposureAfterReclaimCents": 0, "reclaimDeadlineUtc": dl_str,
        "chainId": if req.live_broadcast { Some(net.chain_id()) } else { None },
        "escrowContract": if req.live_broadcast { Some(escrow_addr) } else { None },
        "liveBroadcast": req.live_broadcast,
        "evidenceState": if req.live_broadcast { "sourceObserved" } else { "unpinnedLocalSimulation" },
    })).map_err(ser)?;
    Ok(DealTerms {
        reference: r.into(), gpu: req.gpu, gpu_count: req.gpu_count, hours: req.hours,
        hourly_vm_cents: req.hourly_vm_cents, fees_cents: req.fees_cents, total_cents,
        cap_u256_hex, reclaim_deadline_utc: dl_str, approval_digest_a, approval_digest_b,
    })
}

fn parse_smi(raw: &str) -> (String, u32, u32, Option<bool>, Option<u32>, Option<u32>) {
    let (mut model, mut cnt, mut vram, mut ecc, mut nvl, mut tf) = (String::new(), 0u32, u32::MAX, None, None, None);
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let up = line.to_ascii_uppercase();
        if !["H200", "H100", "B200", "A100", "L40", "RTX", "T4"].iter().any(|k| up.contains(k)) { continue; }
        cnt = cnt.saturating_add(1);
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if model.is_empty() { model = cols.first().copied().unwrap_or(line).into(); }
        for c in cols {
            let l = c.to_ascii_lowercase();
            let num = || l.chars().filter(|x| x.is_ascii_digit()).collect::<String>().parse::<u32>().ok();
            if let Some(v) = l.strip_suffix("mib").and_then(|s| s.trim().parse::<u32>().ok()) { vram = vram.min(v.div_ceil(1024)); }
            else if let Some(v) = l.strip_suffix("gib").or_else(|| l.strip_suffix("gb")).and_then(|s| s.trim().parse::<u32>().ok()) { vram = vram.min(v); }
            else if l.contains("ecc") || l == "enabled" || l == "disabled" {
                let on = l == "enabled" || (l.contains("ecc") && (l.contains("on") || l.contains("enabled") || l.contains("true")));
                if !on {
                    ecc = Some(false);
                } else if ecc.is_none() {
                    ecc = Some(true);
                }
            }
            else if l.contains("nvlink") { nvl = num().or(nvl); }
            else if l.contains("tflops") { tf = num().or(tf); }
        }
    }
    (model, cnt, if vram == u32::MAX { 0 } else { vram }, ecc, nvl, tf)
}

pub fn evaluate_hardware_probe(
    promised_gpu: ArkhaiGpu, promised_count: u32, input: &HardwareProbeInput, now: DateTime<Utc>,
) -> HardwareTruthReport {
    let p = input.raw_text.as_deref().map(parse_smi).unwrap_or_default();
    let gpu = input.gpu_model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(p.0);
    let cnt = input.gpu_count.unwrap_or(p.1);
    let vram = input.vram_gb_per_gpu.unwrap_or(p.2);
    let ecc = input.ecc_enabled.or(p.3);
    let min_vram = promised_gpu.expected_min_vram_gb();
    let mut errs = Vec::new();
    if gpu.is_empty() || !gpu.to_ascii_uppercase().contains(promised_gpu.as_str()) {
        errs.push(format!("GPU mismatch: expected {}, observed '{}'.", promised_gpu.as_str(), if gpu.is_empty() { "none" } else { &gpu }));
    }
    if cnt < promised_count { errs.push(format!("GPU count shortfall: expected {promised_count}, observed {cnt}.")); }
    if vram < min_vram { errs.push(format!("VRAM shortfall: expected >= {min_vram} GB/GPU, observed {vram} GB.")); }
    if ecc == Some(false) { errs.push("ECC memory reported disabled.".into()); }
    HardwareTruthReport {
        passed: errs.is_empty(), promised_gpu, promised_count, promised_min_vram_gb: min_vram,
        delivered_gpu: gpu, delivered_count: cnt, delivered_vram_gb: vram, ecc_enabled: ecc,
        nvlink_gbps: input.nvlink_gbps.or(p.4), tflops: input.tflops.or(p.5),
        failure_reasons: errs, verified_at_utc: now.to_rfc3339(),
    }
}

pub fn build_deal_receipt(deal: &AlkahestDeal, rep: &HardwareTruthReport) -> Result<DealReceipt, ArkhaiError> {
    let sha = sha256_prefixed_jcs(&json!({
        "v": "arkhai.receipt.v1", "dealId": deal.deal_id, "stage": deal.stage, "ev": deal.evidence_state,
        "gpu": deal.terms.gpu.as_str(), "cnt": deal.terms.gpu_count, "hrs": deal.terms.hours,
        "a": deal.terms.approval_digest_a, "b": deal.terms.approval_digest_b, "cap": deal.terms.cap_u256_hex,
        "ok": rep.passed, "dg": rep.delivered_gpu, "dc": rep.delivered_count, "dv": rep.delivered_vram_gb, "at": rep.verified_at_utc,
    })).map_err(|e| ArkhaiError::coded("serialization_error", e.to_string()))?;
    let verdict = if rep.passed { "PASS" } else { "FAIL" };
    let shareable_markdown = format!(
        "### Arkhai Compute Proof (Redacted)\n- Deal: `{}`\n- Hardware: `{} × {}` ({} h)\n- Verdict: **{verdict}**\n- JCS Receipt: `{sha}`\n- Evidence: `{:?}`\n- Redacted: seller reference, wallets, SSH/IP",
        deal.deal_id, deal.terms.gpu_count, deal.terms.gpu.as_str(), deal.terms.hours, deal.evidence_state,
    );
    Ok(DealReceipt { receipt_sha256: sha, hardware_passed: rep.passed, shareable_markdown })
}

pub fn build_ephemeral_node_spec(
    deal: &AlkahestDeal, model_id: &str, engine: &str, posture: &ArkhaiNetworkPosture,
) -> EphemeralNodeSpec {
    let eng = if engine.trim().eq_ignore_ascii_case("sglang") { "sglang" } else { "vllm" };
    let clean: String = model_id.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '/' | '-' | '_' | '.')).take(96).collect();
    let model = if clean.is_empty() { "Qwen/Qwen3-32B-FP8".into() } else { clean };
    let tp = deal.terms.gpu_count.max(1);
    let launch_command = if eng == "sglang" {
        format!("python3 -m sglang.launch_server --model-path {model} --host 127.0.0.1 --port 8000 --tp {tp}")
    } else {
        format!("vllm serve {model} --host 127.0.0.1 --port 8000 --tensor-parallel-size {tp} --enable-prefix-caching")
    };
    EphemeralNodeSpec {
        engine: eng.into(),
        transport: if posture.via_tor { "Tor Onion service (SOCKS5 · zero clearnet UDP)" } else { "WireGuard ephemeral tunnel" }.into(),
        lease_expires_utc: deal.terms.reclaim_deadline_utc.clone(),
        allowed: posture.allowed,
        block_reason: posture.block_reason.clone(),
        launch_command,
    }
}

pub fn build_shielded_funding_plan(deal: &AlkahestDeal) -> Result<ShieldedFundingPlan, ArkhaiError> {
    let total_funding_cents = deal.terms.total_cents.checked_add(GAS_BUFFER_CENTS)
        .ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "funding overflow"))?;
    let micro = u128::from(total_funding_cents).checked_mul(10_000)
        .ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "micro-USD overflow"))?;
    Ok(ShieldedFundingPlan {
        total_funding_cents,
        exact_u256_hex: be32_to_hex(&u128_to_be32(micro)),
        dust_cents: 0,
        privacy_rail: "Privacy Pools v2 → Fresh Ephemeral Buyer Address".into(),
        ephemeral_buyer_note: format!("Exact exit {} ($0.00 dust) breaks vault linkability.", format_usd_cents(total_funding_cents)),
        live_broadcast_allowed: false,
    })
}

pub fn check_bounty_compute_margin(_bounty_id: &str, payout: u64, cost: u64) -> Result<BountyMarginReport, ArkhaiError> {
    ensure(payout > 0, "invalid_input", "bounty payout must be > 0 cents")?;
    let share = ((u128::from(cost) * 100) / u128::from(payout)).min(255) as u8;
    let safe = share <= 60 && payout > cost;
    let verdict = if safe { "safe margin retained" } else { "exceeds 60% margin guardrail" };
    Ok(BountyMarginReport {
        compute_share_pct: share,
        within_safe_margin: safe,
        rationale: format!("Compute ({}) is {share}% of bounty ({}) — {verdict}.", format_usd_cents(cost), format_usd_cents(payout)),
    })
}

pub struct ArkhaiJournal {
    journal: OwnerOnlyJournal<JournalState>,
}

fn build_action_graph(
    s: &JournalState,
    posture: &ArkhaiNetworkPosture,
    now: DateTime<Utc>,
    identity_invalid: bool,
) -> ArkhaiActionGraph {
    let is_expired = |utc: &str| parse_utc(utc).is_some_and(|dl| now >= dl);
    let in_flight_tx_count = s.deals.iter().filter(|d| d.live_broadcast && d.needs_receipt()).count();
    let open = s.deals.iter().filter(|d| !d.is_ended());
    let demands = open.clone().filter(|d| d.stage == AlkahestStage::Demand && !d.in_flight());
    let expired_demand_count = demands.clone().filter(|d| is_expired(&d.terms.reclaim_deadline_utc)).count();
    let active_demand_count = demands.count() - expired_demand_count;
    let verify_count = open.clone().filter(|d| {
        matches!(d.stage, AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck)
            && (!d.live_broadcast || d.broadcast_status.as_deref() == Some("confirmed") || d.escrow_uid.is_some())
    }).count();
    let disputed_awaiting_deadline_count = open.clone().filter(|d| {
        d.live_broadcast && d.stage == AlkahestStage::Disputed && !is_expired(&d.terms.reclaim_deadline_utc)
    }).count();
    let reclaim_ready_count = s.deals.iter().filter(|d| {
        !d.in_flight()
            && (d.stage == AlkahestStage::Reclaimable
                || (d.stage == AlkahestStage::Disputed
                    && (!d.live_broadcast || is_expired(&d.terms.reclaim_deadline_utc))))
    }).count();
    let pending = s.proposals.iter().filter(|p| p.status == ArkhaiProposalStatus::PendingOwnerApproval);
    let expired_proposal_count = pending.clone().filter(|p| is_expired(&p.terms.reclaim_deadline_utc)).count();
    let live_pending_proposals = pending.count() - expired_proposal_count;

    let mut blockers = Vec::new();
    let push = |out: &mut Vec<ArkhaiActionBlocker>, code: &str, summary: String, action: &str| {
        out.push(ArkhaiActionBlocker { code: code.into(), summary, human_action: action.into() });
    };
    if s.config.live_mode && !posture.allowed {
        let reason = posture.block_reason.clone().unwrap_or_else(|| "Outbound network blocked.".into());
        push(&mut blockers, "posture_blocked", reason, "Use Private Cloud (Offline off) or Simulation.");
    }
    if s.config.live_mode && !s.config.network.live_escrow_supported() {
        let msg = format!("Alkahest escrow is not deployed on {} yet.", s.config.network.label());
        push(&mut blockers, "read_only_network", msg, "Switch Network to Ethereum Mainnet or Base Sepolia.");
    }
    if identity_invalid {
        push(&mut blockers, "buyer_identity_invalid", "Local SCM buyer key is invalid or has unsafe permissions.".into(),
            "Rotate or retire the key in Market to restore signed discovery.");
    }
    let manual = open.filter(|d| d.settlement_outcome.is_some_and(AlkahestSettlementOutcome::requires_operator)).count();
    let mut counted = |n: usize, code: &str, summary: &str, action: &str| {
        if n > 0 { push(&mut blockers, code, format!("{n} {summary}"), action); }
    };
    counted(manual, "manual_required", "deal(s) need manual settlement.", "Review settlement in Deals.");
    counted(in_flight_tx_count, "in_flight_tx", "on-chain transaction(s) awaiting confirmation.",
        "Open Deals and select Check Status before retrying.");
    counted(reclaim_ready_count, "reclaim_ready", "escrow(s) eligible for 100% reclaim.",
        "Open Deals and select Reclaim to recover funds.");
    counted(disputed_awaiting_deadline_count, "disputed_awaiting_deadline", "live disputed deal(s) awaiting reclaim deadline.",
        "Wait for the reclaim countdown in Deals.");
    counted(expired_demand_count, "expired_demand", "staged demand(s) passed their deadline.",
        "Open Deals to re-stage fresh terms or dismiss.");
    counted(expired_proposal_count, "expired_proposal", "agent proposal(s) expired before approval.",
        "Dismiss expired proposals in Agents.");

    let mut available_agent_tools: Vec<String> = [
        "cloak_arkhai_compare_quotes",
        "cloak_arkhai_route_intent",
        "cloak_arkhai_propose_deal",
        "cloak_arkhai_deal_status",
    ].into_iter().map(String::from).collect();
    let mut blocked_agent_tools = Vec::new();
    let verify = "cloak_arkhai_verify_hardware";
    if s.deals.is_empty() {
        push(&mut blocked_agent_tools, verify, "No staged or active deal exists yet.".into(),
            "Stage a deal first or propose one via cloak_arkhai_propose_deal.");
    } else {
        available_agent_tools.push(verify.into());
    }
    let fetch = "cloak_arkhai_fetch_live_listings";
    let has_reg = !s.config.effective_registries().is_empty();
    if !posture.allowed {
        let reason = posture.block_reason.clone().unwrap_or_else(|| "Registry fetches blocked by posture.".into());
        push(&mut blocked_agent_tools, fetch, reason,
            "Use Private Cloud (Offline off), or call cloak_arkhai_compare_quotes with pasted offers.");
    } else if !has_reg {
        push(&mut blocked_agent_tools, fetch, "No owner-approved SCM Registry URL is saved yet.".into(),
            "Open Work -> Arkhai SCM -> Connect Live Registry (default https://registry.arkhai.io).");
    } else {
        available_agent_tools.push(fetch.into());
    }

    let (stage, headline, next_step) = if s.config.live_mode && !posture.allowed {
        ("postureBlocked", "Live mode paused by privacy posture".into(), "Open Privacy Settings or use Simulation.")
    } else if s.config.live_mode && !s.config.network.live_escrow_supported() {
        ("readOnlyNetwork", "Base Mainnet is read-only for Arkhai".into(), "Switch to Ethereum Mainnet or Base Sepolia.")
    } else if in_flight_tx_count > 0 {
        ("awaitingConfirmation", format!("{in_flight_tx_count} transaction(s) confirming"), "Open Deals -> Check Status.")
    } else if reclaim_ready_count > 0 {
        ("reclaimAttention", format!("{reclaim_ready_count} escrow(s) ready to reclaim"), "Open Deals to reclaim 100%.")
    } else if live_pending_proposals > 0 {
        ("reviewProposals", format!("{live_pending_proposals} agent proposal(s) waiting"), "Open Agents to review.")
    } else if verify_count > 0 {
        ("readyToVerify", format!("{verify_count} escrow(s) ready for hardware check"), "Open Deals -> Verify Hardware.")
    } else if active_demand_count > 0 {
        ("readyToLock", format!("{active_demand_count} staged deal(s) ready to lock"), "Open Deals -> Review & Lock.")
    } else if s.deals.is_empty() {
        ("readyToCompare", "No escrows created yet".into(), "Connect a registry or try example offers in Market.")
    } else {
        ("activePortfolio", format!("{} deal(s) tracked", s.deals.len()), "Compare offers or inspect receipts in Deals.")
    };
    ArkhaiActionGraph {
        stage: stage.into(),
        headline,
        next_step: next_step.into(),
        blockers,
        available_agent_tools,
        blocked_agent_tools,
        expired_demand_count,
        expired_proposal_count,
        in_flight_tx_count,
        disputed_awaiting_deadline_count,
    }
}

impl ArkhaiJournal {
    pub fn open(data_dir: &Path) -> Result<Self, ArkhaiError> {
        Ok(Self {
            journal: OwnerOnlyJournal::with_max_bytes(
                data_dir.join(JOURNAL_FILE),
                MAX_JOURNAL_BYTES,
            ),
        })
    }
    pub fn path(&self) -> &Path { self.journal.path() }

    fn map_io(e: std::io::Error) -> ArkhaiError {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return ArkhaiError::coded("invalid_input", format!("refusing symlinked Arkhai journal: {e}"));
        }
        let msg = e.to_string();
        match e.kind() {
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::InvalidInput => {
                ArkhaiError::coded("invalid_input", msg)
            }
            std::io::ErrorKind::InvalidData if msg.contains("cap") => {
                ArkhaiError::coded("invalid_input", msg)
            }
            std::io::ErrorKind::InvalidData => {
                ArkhaiError::coded("serialization_error", format!("corrupt journal: {msg}"))
            }
            _ => ArkhaiError::Io(e),
        }
    }

    fn mutate<T>(&self, f: impl FnOnce(&mut JournalState) -> Result<T, ArkhaiError>) -> Result<T, ArkhaiError> {
        let mut domain_err: Option<ArkhaiError> = None;
        match self.journal.mutate(|st| match f(st) {
            Ok(out) => Ok(out),
            Err(e) => {
                domain_err = Some(e);
                Err(std::io::Error::other("arkhai_domain_err"))
            }
        }) {
            Ok(out) => Ok(out),
            Err(io_err) => Err(domain_err.unwrap_or_else(|| Self::map_io(io_err))),
        }
    }

    fn deal_mut<'a>(s: &'a mut JournalState, id: &str) -> Result<&'a mut AlkahestDeal, ArkhaiError> {
        s.deals.iter_mut().find(|d| d.deal_id == id).ok_or_else(|| ArkhaiError::coded("not_found", id))
    }

    fn stage(
        s: &mut JournalState,
        terms: DealTerms,
        arbiter: ArbiterKind,
        src: Option<String>,
        network: ArkhaiNetwork,
        live_broadcast: bool,
    ) -> AlkahestDeal {
        let deal = AlkahestDeal {
            deal_id: format!("ark-{}", &Uuid::new_v4().simple().to_string()[..12]),
            terms,
            max_exposure_after_reclaim_cents: 0,
            arbiter_kind: arbiter,
            stage: AlkahestStage::Demand,
            evidence_state: if live_broadcast {
                ArkhaiEvidenceState::SourceObserved
            } else {
                ArkhaiEvidenceState::UnpinnedLocalSimulation
            },
            step_a_approved_at_utc: None,
            step_b_approved_at_utc: None,
            hardware_report: None,
            receipt: None,
            proposal_source: src,
            network,
            live_broadcast,
            escrow_contract: live_broadcast.then(|| network.escrow_contract().map(str::to_string)).flatten(),
            token_address: live_broadcast.then(|| network.usdc_address().to_string()),
            arbiter_address: live_broadcast.then(|| network.arbiter_address(arbiter).map(str::to_string)).flatten(),
            escrow_uid: None,
            approve_tx_hash: None,
            escrow_tx_hash: None,
            reclaim_tx_hash: None,
            arbiter_tx_hash: None,
            fulfillment_uid: None,
            broadcast_status: Some(if live_broadcast { "stagedLive" } else { "simulated" }.into()),
            last_reconciled_at_utc: None,
            settlement_outcome: None,
        };
        s.deals.insert(0, deal.clone());
        if s.deals.len() > 128 {
            let mut index = 0;
            s.deals.retain(|deal| {
                index += 1;
                index <= 128 || deal.needs_receipt()
            });
        }
        deal
    }

    fn reconcile_st(s: &mut JournalState, now: DateTime<Utc>) -> usize {
        let mut n = 0;
        for d in &mut s.deals {
            let live_confirmed = !d.live_broadcast
                || d.broadcast_status.as_deref() == Some("confirmed")
                || d.escrow_uid.is_some();
            if live_confirmed
                && matches!(d.stage, AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck)
                && parse_utc(&d.terms.reclaim_deadline_utc).is_some_and(|dl| now >= dl)
            {
                d.stage = AlkahestStage::Reclaimable;
                n += 1;
            }
        }
        n
    }

    pub fn reconcile(&self, now: DateTime<Utc>) -> Result<usize, ArkhaiError> {
        self.mutate(|s| Ok(Self::reconcile_st(s, now)))
    }

    pub fn snapshot(
        &self,
        posture: ArkhaiNetworkPosture,
        now: DateTime<Utc>,
    ) -> Result<ArkhaiSnapshot, ArkhaiError> {
        let (s, _) = self
            .journal
            .read_or_reconcile(|st| Self::reconcile_st(st, now) > 0)
            .map_err(Self::map_io)?;
        self.build_snapshot(s, posture, now)
    }

    pub fn snapshot_readonly(
        &self,
        posture: ArkhaiNetworkPosture,
        now: DateTime<Utc>,
    ) -> Result<ArkhaiSnapshot, ArkhaiError> {
        let s = self.journal.load_read_only().map_err(Self::map_io)?;
        self.build_snapshot(s, posture, now)
    }

    fn build_snapshot(&self, s: JournalState, posture: ArkhaiNetworkPosture, now: DateTime<Utc>) -> Result<ArkhaiSnapshot, ArkhaiError> {
        let active = |d: &&AlkahestDeal| !d.is_ended() && (d.settlement_outcome.is_some()
            || matches!(d.stage, AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck | AlkahestStage::Fulfilled));
        let live_ready = s.config.live_mode && s.config.network.live_escrow_supported();
        let honesty_notice = if live_ready {
            format!(
                "Live on {} over {}. Every escrow and reclaim requires owner approval.",
                s.config.network.label(), if posture.via_tor { "Tor" } else { "direct HTTPS" }
            )
        } else if s.config.live_mode {
            format!(
                "Alkahest escrow is not live on {} yet. Choose Ethereum Mainnet or Base Sepolia to lock USDC.",
                s.config.network.label()
            )
        } else {
            ARKHAI_SIMULATION_HONESTY_NOTICE.into()
        };
        let has_confirmed_live = s.deals.iter().any(|d| d.evidence_state == ArkhaiEvidenceState::LiveVerified);
        let data_dir = self.journal.path().parent().unwrap_or(Path::new("."));
        let (buyer_identity, identity_invalid) = match identity::load_public_identity(data_dir) {
            Ok(id) => (id, false),
            Err(_) => (None, true),
        };
        let action_graph = build_action_graph(&s, &posture, now, identity_invalid);
        Ok(ArkhaiSnapshot {
            buyer_identity,
            evidence_state: if has_confirmed_live {
                ArkhaiEvidenceState::LiveVerified
            } else if live_ready {
                ArkhaiEvidenceState::SourceObserved
            } else {
                ArkhaiEvidenceState::UnpinnedLocalSimulation
            },
            honesty_notice,
            posture,
            config: s.config,
            contracts: compiled_arkhai_contracts(),
            active_deal_count: s.deals.iter().filter(active).count(),
            reclaimable_deal_count: s.deals.iter().filter(|d| d.stage == AlkahestStage::Reclaimable).count(),
            pending_proposal_count: s.proposals.iter().filter(|p| p.status == ArkhaiProposalStatus::PendingOwnerApproval).count(),
            deals: s.deals,
            proposals: s.proposals,
            agreements: s.agreements,
            seller_listings: s.seller_listings,
            action_graph,
        })
    }

    pub fn update_config(
        &self,
        network: Option<ArkhaiNetwork>,
        live_mode: Option<bool>,
        registry_url: Option<Option<String>>,
        custom_rpc_url: Option<Option<String>>,
    ) -> Result<ArkhaiUserConfig, ArkhaiError> {
        for url in [&registry_url, &custom_rpc_url].into_iter().flatten().flatten() {
            if !url.trim().is_empty() { evm::validate_https_endpoint(url, false)?; }
        }
        let clean = |s: Option<String>| s.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        self.mutate(|s| {
            if let Some(n) = network { s.config.network = n; }
            if let Some(m) = live_mode { s.config.live_mode = m; }
            if let Some(url) = registry_url {
                let next = clean(url);
                if s.config.registry_url != next { registry::clear_live_orderbook_cache(); }
                s.config.registry_url = next;
            }
            if let Some(rpc) = custom_rpc_url { s.config.custom_rpc_url = clean(rpc); }
            Ok(s.config.clone())
        })
    }

    pub fn upsert_registry(&self, mut entry: ScmRegistryEntry) -> Result<ArkhaiUserConfig, ArkhaiError> {
        entry.url = evm::validate_https_endpoint(&entry.url, false)?.as_str().trim_end_matches('/').into();
        for p in &entry.pinned_principals { p.validate()?; }
        self.mutate(|s| {
            let entries = &mut s.config.registries;
            if entries.is_empty() && let Some(legacy) = s.config.registry_url.as_deref().filter(|s| !s.trim().is_empty()) {
                entries.push(ScmRegistryEntry::new(legacy));
            }
            if let Some(old) = entries.iter().find(|e| e.url == entry.url) {
                ensure(old.pinned_principals.is_empty() || old.pinned_principals == entry.pinned_principals,
                    "signature_invalid", "The saved registry keys do not match.")?;
            }
            entries.retain(|e| e.url != entry.url);
            ensure(entries.len() < registry::MAX_CONFIGURED_REGISTRIES, "invalid_input", "Up to eight registries are supported.")?;
            entries.push(entry);
            if s.config.registry_url.is_none() {
                s.config.registry_url = entries.last().filter(|e| e.enabled).map(|e| e.url.clone());
            }
            registry::clear_live_orderbook_cache();
            Ok(s.config.clone())
        })
    }

    pub fn remove_registry(&self, url: &str) -> Result<ArkhaiUserConfig, ArkhaiError> {
        let url = url.trim().trim_end_matches('/');
        self.mutate(|s| {
            s.config.registries.retain(|e| e.url.trim_end_matches('/') != url);
            if s.config.registry_url.as_deref().is_some_and(|u| u.trim_end_matches('/') == url) {
                s.config.registry_url = s.config.registries.iter().find(|e| e.enabled).map(|e| e.url.clone());
            }
            registry::clear_live_orderbook_cache();
            Ok(s.config.clone())
        })
    }

    pub fn apply_settlement_outcome(
        &self, id: &str, outcome: AlkahestSettlementOutcome, now: DateTime<Utc>,
    ) -> Result<(AlkahestDeal, bool), ArkhaiError> {
        use AlkahestStage::*;
        self.mutate(|s| {
            let d = Self::deal_mut(s, id)?;
            d.settlement_outcome = Some(outcome);
            d.last_reconciled_at_utc = Some(now.to_rfc3339());
            match outcome {
                AlkahestSettlementOutcome::Reclaimed => {
                    d.stage = Reclaimed;
                    d.broadcast_status = Some("reclaimed".into());
                }
                AlkahestSettlementOutcome::Expired if matches!(d.stage, EscrowLocked | ArbiterCheck | Fulfilled | Disputed) => {
                    d.stage = Reclaimable;
                }
                AlkahestSettlementOutcome::Failed => d.broadcast_status = Some("failed".into()),
                _ => (),
            }
            Ok((d.clone(), d.is_ended()))
        })
    }

    pub fn config(&self) -> Result<ArkhaiUserConfig, ArkhaiError> {
        Ok(self.journal.load_read_only().map_err(Self::map_io)?.config)
    }

    pub fn create_deal(&self, mut req: CreateDealRequest, now: DateTime<Utc>) -> Result<AlkahestDeal, ArkhaiError> {
        let saved_net = self.config()?.network;
        let net = match req.chain_id {
            Some(cid) => ArkhaiNetwork::from_chain_id(cid)
                .ok_or_else(|| ArkhaiError::coded("unpinned_contract", format!("unsupported chainId {cid}")))?,
            None => saved_net,
        };
        if req.live_broadcast {
            let cid = req.chain_id.unwrap_or_else(|| net.chain_id());
            let contract = req.contract_address.as_deref().or_else(|| net.escrow_contract()).unwrap_or("");
            verify_arkhai_contract(cid, contract, true)?;
            ensure(net.escrow_contract().is_some_and(|addr| addr.eq_ignore_ascii_case(contract.trim())),
                "unpinned_contract", "Choose the pinned escrow contract for this network.")?;
            req.chain_id = Some(cid);
            req.contract_address = Some(contract.to_string());
        }
        let terms = build_terms(&req, now)?;
        self.mutate(|s| Ok(Self::stage(s, terms, req.arbiter_kind, req.proposal_source, net, req.live_broadcast)))
    }

    pub fn approve_step_a(&self, deal_id: &str, digest_a: &str, now: DateTime<Utc>) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            ensure(d.stage == AlkahestStage::Demand, "invalid_transition", "Step A requires Demand")?;
            ensure(d.terms.approval_digest_a == digest_a.trim(), "digest_mismatch", "Step A digest mismatch")?;
            d.step_a_approved_at_utc = Some(now.to_rfc3339());
            Ok(d.clone())
        })
    }

    pub fn approve_step_b(
        &self, deal_id: &str, digest_b: &str, owner_auth_verified: bool, live_broadcast: bool, now: DateTime<Utc>,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        ensure(owner_auth_verified, "approval_required", "Touch ID / owner auth required for Step B.")?;
        ensure(!live_broadcast, "unpinned_contract", "Live Alkahest broadcast blocked until pinned.")?;
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            ensure(!d.live_broadcast, "invalid_transition", "Live on-chain deals must lock via live_lock_escrow.")?;
            ensure(d.stage == AlkahestStage::Demand, "invalid_transition", "Step B requires Demand")?;
            ensure(d.step_a_approved_at_utc.is_some(), "approval_required", "Approve Step A first.")?;
            ensure(d.terms.approval_digest_b == digest_b.trim(), "digest_mismatch", "Step B digest mismatch")?;
            ensure(parse_utc(&d.terms.reclaim_deadline_utc).is_some_and(|dl| now < dl), "invalid_transition", "Deadline passed.")?;
            d.step_b_approved_at_utc = Some(now.to_rfc3339());
            d.stage = AlkahestStage::EscrowLocked;
            Ok(d.clone())
        })
    }

    pub fn record_hardware_probe(&self, deal_id: &str, probe: &HardwareProbeInput, now: DateTime<Utc>) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            Self::reconcile_st(s, now);
            let d = Self::deal_mut(s, deal_id)?;
            ensure(matches!(d.stage, AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck | AlkahestStage::Disputed), "invalid_transition", "Probe requires EscrowLocked/ArbiterCheck/Disputed")?;
            if d.live_broadcast {
                ensure(
                    d.broadcast_status.as_deref() == Some("confirmed") || d.escrow_uid.is_some(),
                    "invalid_transition",
                    "Wait for the live escrow transaction to confirm before verifying hardware (select Check Status).",
                )?;
            }
            let rep = evaluate_hardware_probe(d.terms.gpu, d.terms.gpu_count, probe, now);
            d.stage = if rep.passed { AlkahestStage::Fulfilled } else { AlkahestStage::Disputed };
            d.receipt = Some(build_deal_receipt(d, &rep)?);
            d.hardware_report = Some(rep);
            Ok(d.clone())
        })
    }

    pub fn settle_or_reclaim(&self, deal_id: &str, action: &str, now: DateTime<Utc>) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            Self::reconcile_st(s, now);
            let d = Self::deal_mut(s, deal_id)?;
            ensure(
                !d.live_broadcast,
                "invalid_transition",
                "Live on-chain deals cannot use local simulation settle/reclaim; use live_reclaim_escrow.",
            )?;
            match action.trim().to_ascii_lowercase().as_str() {
                "settle" => {
                    ensure(d.stage == AlkahestStage::Fulfilled && d.hardware_report.as_ref().is_some_and(|r| r.passed), "invalid_transition", "Settle requires Fulfilled + passing Hardware Truth")?;
                    d.stage = AlkahestStage::Settled;
                    if let Some(ref rep) = d.hardware_report { d.receipt = Some(build_deal_receipt(d, rep)?); }
                }
                "reclaim" => {
                    ensure(matches!(d.stage, AlkahestStage::Reclaimable | AlkahestStage::Disputed), "invalid_transition", "Reclaim requires Reclaimable or Disputed")?;
                    d.stage = AlkahestStage::Reclaimed;
                }
                other => return Err(ArkhaiError::coded("invalid_input", format!("unknown action '{other}'"))),
            }
            Ok(d.clone())
        })
    }

    pub fn record_agent_proposal(
        &self, caller: &str, is_remote: bool, req: &CreateDealRequest, rationale: &str, now: DateTime<Utc>,
    ) -> Result<AgentDealProposal, ArkhaiError> {
        let terms = build_terms(req, now)?;
        let prop = AgentDealProposal {
            proposal_id: format!("prop-{}", &Uuid::new_v4().simple().to_string()[..10]),
            caller_label: caller.trim().chars().take(48).collect(),
            is_remote, terms,
            rationale: rationale.trim().chars().take(400).collect(),
            status: ArkhaiProposalStatus::PendingOwnerApproval,
            approval_binding_v3: None,
            approval_binding_sha256: None,
        };
        self.mutate(|s| {
            s.proposals.insert(0, prop.clone());
            s.proposals.truncate(64);
            Ok(prop)
        })
    }

    pub fn attach_proposal_binding(
        &self,
        proposal_id: &str,
        binding: ApprovalBindingV3,
    ) -> Result<AgentDealProposal, ArkhaiError> {
        let sha = binding
            .canonical_sha256()
            .map_err(|e| ArkhaiError::coded("serialization_error", e.to_string()))?;
        self.mutate(|s| {
            let p = s
                .proposals
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id)
                .ok_or_else(|| ArkhaiError::coded("not_found", proposal_id))?;
            p.approval_binding_v3 = Some(binding);
            p.approval_binding_sha256 = Some(sha);
            Ok(p.clone())
        })
    }

    pub fn resolve_proposal(&self, id: &str, approve: bool, now: DateTime<Utc>) -> Result<(AgentDealProposal, Option<AlkahestDeal>), ArkhaiError> {
        self.mutate(|s| {
            let p = s.proposals.iter_mut().find(|p| p.proposal_id == id).ok_or_else(|| ArkhaiError::coded("not_found", id))?;
            ensure(p.status == ArkhaiProposalStatus::PendingOwnerApproval, "invalid_transition", "Already resolved")?;
            if approve {
                ensure(parse_utc(&p.terms.reclaim_deadline_utc).is_some_and(|dl| dl > now), "invalid_transition", "Proposal deadline expired")?;
            }
            p.status = if approve { ArkhaiProposalStatus::Approved } else { ArkhaiProposalStatus::Rejected };
            let cloned = p.clone();
            let net = s.config.network;
            let deal = approve.then(|| Self::stage(s, cloned.terms.clone(), ArbiterKind::HardwareTruthProbe, Some(cloned.caller_label.clone()), net, false));
            Ok((cloned, deal))
        })
    }

    pub fn get_deal(&self, deal_id: &str) -> Result<AlkahestDeal, ArkhaiError> {
        let s = self.journal.load_read_only().map_err(Self::map_io)?;
        s.deals.into_iter().find(|d| d.deal_id == deal_id).ok_or_else(|| ArkhaiError::coded("not_found", deal_id))
    }

    pub fn validate_live_lock_ready(
        &self,
        deal_id: &str,
        digest_b: &str,
        owner_auth_verified: bool,
        now: DateTime<Utc>,
    ) -> Result<(AlkahestDeal, u64, u64), ArkhaiError> {
        ensure(owner_auth_verified, "approval_required", "Touch ID / owner auth required for live escrow.")?;
        let d = self.get_deal(deal_id)?;
        ensure(d.stage == AlkahestStage::Demand, "invalid_transition", "Live escrow lock requires Demand stage")?;
        ensure(d.live_broadcast, "invalid_transition", "Deal was staged for local simulation; stage a live deal to broadcast on-chain.")?;
        ensure(
            !d.in_flight(),
            "in_flight",
            "A live approval or escrow transaction is already pending for this deal. Select Check Status first.",
        )?;
        ensure(d.step_a_approved_at_utc.is_some(), "approval_required", "Approve Step A first.")?;
        ensure(d.terms.approval_digest_b == digest_b.trim(), "digest_mismatch", "Step B digest mismatch")?;
        let dl = parse_utc(&d.terms.reclaim_deadline_utc)
            .ok_or_else(|| ArkhaiError::coded("invalid_input", "invalid reclaimDeadlineUtc"))?;
        ensure(now < dl, "invalid_transition", "Deadline passed.")?;
        let amount_micro = d.terms.total_cents.checked_mul(10_000)
            .ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "USDC amount overflow"))?;
        let exp_unix = u64::try_from(dl.timestamp())
            .map_err(|_| ArkhaiError::coded("invalid_input", "invalid expiration timestamp"))?;
        Ok((d, amount_micro, exp_unix))
    }

    pub fn record_live_escrow_outcome(
        &self,
        deal_id: &str,
        outcome: &evm::BroadcastEscrowOutcome,
        now: DateTime<Utc>,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            d.step_b_approved_at_utc = Some(now.to_rfc3339());
            d.escrow_contract = Some(outcome.escrow_contract.clone());
            d.token_address = Some(outcome.token_address.clone());
            d.arbiter_address = Some(outcome.arbiter_address.clone());
            if let Some(ref h) = outcome.approve_tx_hash { d.approve_tx_hash = Some(h.clone()); }
            d.escrow_tx_hash.clone_from(&outcome.escrow_tx_hash);
            if outcome.escrow_tx_hash.is_none() || outcome.escrow_uid.is_some() {
                d.escrow_uid.clone_from(&outcome.escrow_uid);
            }
            d.broadcast_status = Some(outcome.status.clone());
            if outcome.confirmed { d.evidence_state = ArkhaiEvidenceState::LiveVerified; }
            if outcome.escrow_tx_hash.is_some() && outcome.status != "reverted" {
                d.stage = AlkahestStage::EscrowLocked;
            } else {
                d.stage = AlkahestStage::Demand;
                d.hardware_report = None;
                d.receipt = None;
            }
            d.last_reconciled_at_utc = Some(now.to_rfc3339());
            Ok(d.clone())
        })
    }

    pub fn record_live_arbiter_outcome(
        &self, deal_id: &str, fulfillment_uid: &str, outcome: &evm::BroadcastArbiterOutcome, now: DateTime<Utc>,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            d.arbiter_tx_hash = Some(outcome.arbiter_tx_hash.clone());
            d.fulfillment_uid = Some(fulfillment_uid.into());
            d.record_outcome(&outcome.status, outcome.confirmed, AlkahestStage::Settled, now);
            Ok(d.clone())
        })
    }

    pub fn upsert_agreement(&self, mut rec: ScmAgreementRecord) -> Result<ScmAgreementRecord, ArkhaiError> {
        self.mutate(|s| {
            rec.last_status_note = rec.last_status_note.as_deref().map(storefront::clean_note);
            rec.api_base_url = rec.api_base_url.filter(|url| storefront::public_api_url(url));
            s.agreements.retain(|a| a.agreement_id != rec.agreement_id);
            s.agreements.insert(0, rec.clone());
            s.agreements.truncate(64);
            Ok(rec)
        })
    }

    pub fn mark_agreement_contact_redacted(
        &self, agreement_id: &str, now: DateTime<Utc>,
    ) -> Result<ScmAgreementRecord, ArkhaiError> {
        self.mutate(|s| {
            let rec = s.agreements.iter_mut().find(|a| a.agreement_id == agreement_id)
                .ok_or_else(|| ArkhaiError::coded("not_found", "Agreement not found."))?;
            rec.contact_redacted = true;
            rec.updated_at_utc = now.to_rfc3339();
            Ok(rec.clone())
        })
    }

    pub fn upsert_seller_listing(&self, rec: ScmSellerListingRecord) -> Result<ScmSellerListingRecord, ArkhaiError> {
        self.mutate(|s| {
            s.seller_listings.retain(|l| l.local_id != rec.local_id);
            s.seller_listings.insert(0, rec.clone());
            s.seller_listings.truncate(32);
            Ok(rec)
        })
    }

    pub fn record_live_reclaim_outcome(
        &self,
        deal_id: &str,
        outcome: &evm::BroadcastReclaimOutcome,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            d.reclaim_tx_hash = Some(outcome.reclaim_tx_hash.clone());
            d.record_outcome(&outcome.status, outcome.confirmed, AlkahestStage::Reclaimed, Utc::now());
            Ok(d.clone())
        })
    }

    pub fn apply_onchain_reconcile(
        &self,
        deal_id: &str,
        status: &evm::OnchainReceiptStatus,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        self.apply_onchain_reconcile_at(deal_id, status, Utc::now())
    }

    pub fn apply_onchain_reconcile_at(
        &self,
        deal_id: &str,
        status: &evm::OnchainReceiptStatus,
        now: DateTime<Utc>,
    ) -> Result<AlkahestDeal, ArkhaiError> {
        self.mutate(|s| {
            let d = Self::deal_mut(s, deal_id)?;
            let tx = status.tx_hash.as_str();
            // A late receipt for an earlier step must not replace the current attempt.
            if d.latest_tx() != Some(tx) {
                return Err(ArkhaiError::coded("deal_changed", "The receipt belongs to a different transaction."));
            }
            if !d.in_flight() {
                // A confirmed lock can still lack its event log. Only fill in the missing ID.
                if d.needs_receipt() && status.status == "confirmed" && status.escrow_uid.is_some() {
                    d.escrow_uid.clone_from(&status.escrow_uid);
                    d.last_reconciled_at_utc = Some(now.to_rfc3339());
                }
                return Ok(d.clone());
            }
            let arbiter = d.arbiter_tx_hash.as_deref() == Some(tx);
            if arbiter || d.reclaim_tx_hash.as_deref() == Some(tx) {
                let (stage, done, reverted, pending) = if arbiter {
                    (AlkahestStage::Settled, "confirmed", "arbiterReverted", "arbiterPending")
                } else {
                    (AlkahestStage::Reclaimed, "reclaimed", "reclaimReverted", "reclaimPending")
                };
                let result = match status.status.as_str() {
                    "confirmed" => done, "reverted" => reverted, _ => pending,
                };
                d.record_outcome(result, status.status == "confirmed", stage, now);
                return Ok(d.clone());
            } else if d.escrow_tx_hash.as_deref() == Some(tx) {
                if let Some(ref uid) = status.escrow_uid {
                    d.escrow_uid = Some(uid.clone());
                }
                d.broadcast_status = Some(match status.status.as_str() {
                    "confirmed" => {
                        d.evidence_state = ArkhaiEvidenceState::LiveVerified;
                        if d.stage == AlkahestStage::Demand {
                            d.stage = AlkahestStage::EscrowLocked;
                        }
                        "confirmed".into()
                    }
                    "reverted" => {
                        d.stage = AlkahestStage::Demand;
                        d.escrow_uid = None;
                        d.hardware_report = None;
                        d.receipt = None;
                        "reverted".into()
                    }
                    _ => "pendingReceipt".into(),
                });
            } else if d.approve_tx_hash.as_deref() == Some(tx) && d.escrow_tx_hash.is_none() {
                d.broadcast_status = Some(match status.status.as_str() {
                    "confirmed" => "approveConfirmed".into(),
                    "reverted" => "approveReverted".into(),
                    _ => "approvePending".into(),
                });
            }
            d.last_reconciled_at_utc = Some(now.to_rfc3339());
            Ok(d.clone())
        })
    }

    pub fn dismiss_deal(&self, deal_id: &str) -> Result<bool, ArkhaiError> {
        self.mutate(|s| {
            let idx = s.deals.iter().position(|d| d.deal_id == deal_id)
                .ok_or_else(|| ArkhaiError::coded("not_found", deal_id))?;
            let d = &s.deals[idx];
            ensure(
                !d.in_flight(),
                "in_flight",
                "Cannot dismiss a deal while an on-chain transaction is in flight.",
            )?;
            ensure(
                d.stage == AlkahestStage::Demand
                    && d.latest_tx().is_none()
                    && d.escrow_uid.is_none(),
                "invalid_transition",
                "Only un-broadcasted Demand deals can be dismissed.",
            )?;
            s.deals.remove(idx);
            Ok(true)
        })
    }

    pub fn clear_journal(&self) -> Result<(), ArkhaiError> {
        self.mutate(|s| {
            s.deals.retain(AlkahestDeal::needs_receipt);
            s.proposals.clear();
            s.agreements.clear();
            s.seller_listings.clear();
            Ok(())
        })
    }

    pub fn list_in_flight_live_deals(&self) -> Result<Vec<AlkahestDeal>, ArkhaiError> {
        let s = self.journal.load_read_only().map_err(Self::map_io)?;
        Ok(s.deals
            .into_iter()
            .filter(|d| d.live_broadcast && d.needs_receipt() && d.latest_tx().is_some())
            .take(12)
            .collect())
    }
}

/// Side-effect-free live `PolicySnapshot` lookup combining persisted `PolicyEpochStore`
/// with live `(security_profile, offline_session_enforced)`.
pub fn arkhai_live_policy_snapshot(
    data_dir: &Path,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, ArkhaiError> {
    let persisted = PolicyEpochStore::open(data_dir)
        .current(now)
        .map_err(|e| ArkhaiError::coded("policy_error", e.to_string()))?;
    let epoch = persisted.as_ref().map_or(0, |p| p.policy_epoch);
    let mut dims = persisted
        .map(|p| p.dimensions)
        .unwrap_or_else(PolicyDimensions::default);
    dims.security_profile = security_profile;
    dims.offline_session_enforced = offline_session_enforced;
    PolicySnapshot::build(epoch, dims, now)
        .map_err(|e| ArkhaiError::coded("policy_error", e.to_string()))
}

fn verify_optional_clear_sign(
    data_dir: &Path,
    deal: &AlkahestDeal,
    action_kind: &str,
    wallet_address: Option<&str>,
    params: &Value,
    posture: &ArkhaiNetworkPosture,
    now: DateTime<Utc>,
) -> Result<(), ArkhaiError> {
    let expected_digest = params
        .get("expectedClearSigningDigest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let binding_val = params.get("approvalBindingV3").filter(|v| !v.is_null());
    let (exp, raw_binding) = match (expected_digest, binding_val) {
        (None, None) => return Ok(()),
        (Some(d), Some(b)) => (d, b),
        _ => {
            return Err(ArkhaiError::coded(
                "invalid_input",
                "expectedClearSigningDigest and approvalBindingV3 must both be provided together.",
            ));
        }
    };
    let live_policy = arkhai_live_policy_snapshot(
        data_dir,
        posture.security_profile,
        posture.offline_session_enforced,
        now,
    )?;
    let live_preview = evm::build_arkhai_clear_sign_preview(
        deal,
        action_kind,
        wallet_address,
        &live_policy,
        now,
    )?;
    ensure(
        exp == live_preview.clear_signing_digest_hex,
        "artifact_digest_mismatch",
        "Escrow terms or calldata changed since preview. Review again before signing.",
    )?;
    let binding: ApprovalBindingV3 = serde_json::from_value(raw_binding.clone())
        .map_err(|e| ArkhaiError::coded("invalid_input", format!("invalid approvalBindingV3: {e}")))?;
    verify_approval_binding_for_execution(
        &binding,
        &ExecutionRevalidationInput {
            live_policy: &live_policy,
            expected_operation_kind: &live_preview.approval_binding_v3.operation_kind,
            expected_stage: live_preview.approval_binding_v3.stage,
            expected_destination: &live_preview.approval_binding_v3.destination,
            live_artifact_or_args_sha256: &live_preview.clear_signing_digest_hex,
            actual_cost_micro_usd: live_preview.max_cost_micro_usd,
            expected_currency: "USDC",
            now,
        },
    )
    .map_err(|e| ArkhaiError::coded(e.code(), e.to_string()))?;
    Ok(())
}

fn to_val<T: Serialize>(v: T) -> Result<Value, ArkhaiError> {
    serde_json::to_value(v).map_err(|e| ArkhaiError::coded("serialization_error", e.to_string()))
}

/// Shared cross-platform JSON action dispatcher used by macOS (`cloak-ffi`) and Windows/Linux (`src-tauri`).
pub fn dispatch_arkhai_action(
    data_dir: &Path, action: &str, params: Value,
    security_profile: SecurityProfile, offline_session_enforced: bool, has_tor_socket: bool, now: DateTime<Utc>,
) -> Result<Value, ArkhaiError> {
    let opt = |k: &str| params.get(k).and_then(Value::as_str);
    let req = |k: &str| opt(k).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ArkhaiError::coded("invalid_input", format!("{k} is required")));
    let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
    let u = |k: &str| params.get(k).and_then(Value::as_u64);
    let posture = evaluate_arkhai_network_posture(security_profile, offline_session_enforced, has_tor_socket);
    let j = || ArkhaiJournal::open(data_dir);
    let include_snapshot = b("includeSnapshot");
    let res = match action.strip_prefix("arkhai.").unwrap_or(action) {
        "snapshot" => return to_val(j()?.snapshot(posture, now)?),
        "identity_status" => Ok(json!({ "identity": identity::load_public_identity(data_dir)? })),
        "ensure_identity" => {
            let (identity, created) = identity::ensure_identity(data_dir)?;
            Ok(json!({ "identity": identity, "created": created }))
        }
        "rotate_identity" => {
            let (identity, previous) = identity::rotate_identity(data_dir)?;
            Ok(json!({ "identity": identity, "previousPrincipal": previous }))
        }
        "retire_identity" => Ok(json!({ "retired": identity::retire_identity(data_dir)? })),
        "upsert_registry" => to_val(j()?.upsert_registry(ScmRegistryEntry::deserialize(params.get("entry").unwrap_or(&params))
            .map_err(|e| ArkhaiError::coded("invalid_input", e.to_string()))?)?),
        "remove_registry" => to_val(j()?.remove_registry(req("registryUrl")?)?),
        "record_settlement_outcome" => {
            let outcome = AlkahestSettlementOutcome::parse(req("outcome")?)
                .ok_or_else(|| ArkhaiError::coded("invalid_input", "Unknown settlement outcome."))?;
            let (deal, ended) = j()?.apply_settlement_outcome(req("dealId")?, outcome, now)?;
            Ok(json!({ "deal": deal, "ended": ended }))
        }
        "update_config" => {
            let net = opt("network").map(|s| ArkhaiNetwork::parse(s).ok_or_else(|| ArkhaiError::coded("invalid_input", format!("unknown network '{s}'")))).transpose()?;
            let live_mode = params.get("liveMode").and_then(Value::as_bool);
            let reg = params.get("registryUrl").map(|v| v.as_str().map(str::to_string));
            let rpc = params.get("customRpcUrl").map(|v| v.as_str().map(str::to_string));
            to_val(j()?.update_config(net, live_mode, reg, rpc)?)
        }
        "extract_quotes" => {
            let gpu = opt("defaultGpu").and_then(ArkhaiGpu::parse_case_insensitive).unwrap_or(ArkhaiGpu::H200);
            let terms: Vec<String> = params.get("privateTerms").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            to_val(extract_and_scrub_quotes(req("rawInput")?, gpu, u("defaultCount").unwrap_or(1).clamp(1, 999) as u32, u("defaultHours").unwrap_or(4).clamp(1, 9_999) as u32, now, &terms, &[])?)
        }
        "route_intent" => to_val(route_compute_intent(&ComputeIntentRequest {
            workload_label: opt("workloadLabel").unwrap_or("Compute burst").into(),
            required_vram_gb: u("requiredVramGb").unwrap_or(80).clamp(1, 2_048) as u32,
            hours: u("hours").unwrap_or(4).clamp(1, 9_999) as u32,
            max_budget_cents: u("maxBudgetCents").unwrap_or(0),
            prefer_private_weights: b("preferPrivateWeights"),
            needs_dedicated_vm: b("needsDedicatedVm"),
            host_ram_gb_override: u("hostRamGb"),
            security_profile, offline_session_enforced, has_tor_socket,
        })),
        "create_deal" => to_val(j()?.create_deal(serde_json::from_value(params).map_err(|e| ArkhaiError::coded("invalid_input", format!("invalid parameters: {e}")))?, now)?),
        "approve_step_a" => to_val(j()?.approve_step_a(req("dealId")?, req("expectedDigestA")?, now)?),
        "approve_step_b" => {
            let deal_id = req("dealId")?;
            let deal = j()?.get_deal(deal_id)?;
            verify_optional_clear_sign(
                data_dir,
                &deal,
                "lock",
                None,
                &params,
                &posture,
                now,
            )?;
            to_val(j()?.approve_step_b(
                deal_id,
                req("expectedDigestB")?,
                b("ownerAuthVerified"),
                b("liveBroadcast"),
                now,
            )?)
        }
        "prepare_clear_sign" => {
            let deal = j()?.get_deal(req("dealId")?)?;
            let policy = arkhai_live_policy_snapshot(
                data_dir,
                security_profile,
                offline_session_enforced,
                now,
            )?;
            to_val(evm::build_arkhai_clear_sign_preview(
                &deal,
                opt("actionKind").unwrap_or("lock"),
                opt("walletAddress"),
                &policy,
                now,
            )?)
        }
        "verify_hardware" => {
            let id = req("dealId")?.to_string();
            let probe: HardwareProbeInput = serde_json::from_value(params).map_err(|e| ArkhaiError::coded("invalid_input", format!("invalid parameters: {e}")))?;
            to_val(j()?.record_hardware_probe(&id, &probe, now)?)
        }
        "settle_or_reclaim" => to_val(j()?.settle_or_reclaim(req("dealId")?, req("action")?, now)?),
        "resolve_proposal" => {
            let (proposal, deal) = j()?.resolve_proposal(req("proposalId")?, b("approve"), now)?;
            Ok(json!({ "proposal": proposal, "deal": deal }))
        }
        "reconcile" => Ok(json!({ "transitioned": j()?.reconcile(now)? })),
        "dismiss_deal" => {
            let deal_id = req("dealId")?;
            let _in_flight = ArkhaiLiveDealGuard::acquire(data_dir, deal_id)?;
            Ok(json!({ "dismissed": j()?.dismiss_deal(deal_id)? }))
        }
        "clear_journal" => {
            j()?.clear_journal()?;
            registry::clear_live_orderbook_cache();
            Ok(json!({ "cleared": true }))
        }
        "ephemeral_node_spec" => to_val(build_ephemeral_node_spec(&j()?.get_deal(req("dealId")?)?, opt("modelId").unwrap_or("Qwen/Qwen3-32B-FP8"), opt("engine").unwrap_or("vllm"), &posture)),
        "shielded_funding_plan" => to_val(build_shielded_funding_plan(&j()?.get_deal(req("dealId")?)?)?),
        "check_bounty_margin" => to_val(check_bounty_compute_margin(
            opt("bountyId").unwrap_or("bounty"),
            u("bountyPayoutCents").ok_or_else(|| ArkhaiError::coded("invalid_input", "bountyPayoutCents is required"))?,
            u("computeCostCents").ok_or_else(|| ArkhaiError::coded("invalid_input", "computeCostCents is required"))?,
        )?),
        "verify_contract" => to_val(verify_arkhai_contract(
            u("chainId").ok_or_else(|| ArkhaiError::coded("invalid_input", "chainId is required"))?,
            req("address")?,
            b("requireWrite"),
        )?),
        "mcp_tools" => Ok(json!({ "tools": arkhai_mcp_tool_definitions() })),
        _ => Err(ArkhaiError::coded("unknown_op", format!("unsupported arkhai op: {action}"))),
    }?;
    if include_snapshot {
        let snap = j()?.snapshot(posture, now)?;
        return Ok(json!({ "result": res, "snapshot": snap }));
    }
    Ok(res)
}

/// Async cross-platform Arkhai dispatcher supporting live direct-HTTPS RPC & SCM Registry ops
/// (Phases 4A + 4B) alongside all sync journal/quote/router ops.
pub async fn dispatch_arkhai_action_async(
    data_dir: &Path,
    action: &str,
    params: Value,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    has_tor_socket: bool,
    now: DateTime<Utc>,
) -> Result<Value, ArkhaiError> {
    let opt = |k: &str| params.get(k).and_then(Value::as_str);
    let req = |k: &str| opt(k).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ArkhaiError::coded("invalid_input", format!("{k} is required")));
    let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
    let include_snapshot = b("includeSnapshot");
    let posture = evaluate_arkhai_network_posture(security_profile, offline_session_enforced, has_tor_socket);
    let j = ArkhaiJournal::open(data_dir)?;
    let cfg = j.config()?;
    let op = action.strip_prefix("arkhai.").unwrap_or(action);

    let res = match op {
        "wallet_status" => {
            let net = opt("network").and_then(ArkhaiNetwork::parse).unwrap_or(cfg.network);
            let rpc = opt("rpcUrl").or(cfg.custom_rpc_url.as_deref());
            to_val(evm::fetch_wallet_status(net, rpc, req("walletAddress")?, security_profile, offline_session_enforced, false).await?)?
        }
        "live_lock_escrow" | "live_reclaim_escrow" => {
            let wallet_addr = req("walletAddress")?.to_string();
            let key = zeroize::Zeroizing::new(req("privateKeyHex")?.to_string());
            return dispatch_arkhai_live_wallet_action(
                data_dir, op, params, &wallet_addr, key, security_profile, offline_session_enforced, has_tor_socket, now,
            ).await;
        }
        "reconcile_onchain" => {
            let deal_id = req("dealId")?.to_string();
            let deal = j.get_deal(&deal_id)?;
            let tx_hash = opt("txHash").or_else(|| deal.latest_tx())
                .ok_or_else(|| ArkhaiError::coded("invalid_input", "No on-chain txHash recorded for this deal."))?;
            let rpc = opt("rpcUrl").or(cfg.custom_rpc_url.as_deref());
            let status = evm::reconcile_onchain_tx(deal.network, rpc, tx_hash, security_profile, offline_session_enforced, false).await?;
            let updated = j.apply_onchain_reconcile_at(&deal_id, &status, now)?;
            json!({ "deal": updated, "receipt": status })
        }
        "reconcile_all_pending" => {
            let deadline_transitioned = j.reconcile(now)?;
            let pending = j.list_in_flight_live_deals()?;
            let mut confirmed = 0usize;
            let mut reverted = 0usize;
            let mut still_pending = 0usize;
            let mut failed = 0usize;
            let mut aborted_posture = false;
            let mut results = Vec::with_capacity(pending.len());
            if !pending.is_empty() {
                evm::require_direct_https_posture(security_profile, offline_session_enforced)?;
                let explicit_rpc = opt("rpcUrl");
                for deal in pending {
                    match PolicyEpochStore::open(data_dir).current(Utc::now()) {
                        Ok(Some(pol))
                            if pol.dimensions.security_profile != SecurityProfile::PrivateCloud
                                || pol.dimensions.offline_session_enforced =>
                        {
                            aborted_posture = true;
                            break;
                        }
                        Err(_) => {
                            aborted_posture = true;
                            break;
                        }
                        _ => {}
                    }
                    let Some(tx_hash) = deal.latest_tx() else { continue };
                    let scoped_cfg_rpc = (deal.network == cfg.network)
                        .then_some(cfg.custom_rpc_url.as_deref())
                        .flatten();
                    let rpc = explicit_rpc.or(scoped_cfg_rpc);
                    match evm::reconcile_onchain_tx(
                        deal.network, rpc, tx_hash, security_profile, offline_session_enforced, false,
                    )
                    .await
                    {
                        Ok(status) => {
                            let _ = j.apply_onchain_reconcile_at(&deal.deal_id, &status, now)?;
                            match status.status.as_str() {
                                "confirmed" => confirmed += 1,
                                "reverted" => reverted += 1,
                                _ => still_pending += 1,
                            }
                            results.push(json!({
                                "dealId": deal.deal_id,
                                "txHash": status.tx_hash,
                                "status": status.status,
                                "escrowUid": status.escrow_uid,
                            }));
                        }
                        Err(e) => {
                            failed += 1;
                            results.push(json!({
                                "dealId": deal.deal_id,
                                "txHash": tx_hash,
                                "status": "error",
                                "error": e.to_string(),
                            }));
                        }
                    }
                }
            }
            json!({
                "checked": results.len(),
                "confirmed": confirmed,
                "reverted": reverted,
                "stillPending": still_pending,
                "failed": failed,
                "abortedForPostureChange": aborted_posture,
                "deadlineTransitioned": deadline_transitioned,
                "results": results,
            })
        }
        "bootstrap_registry" => {
            let url = req("registryUrl")?;
            let d = bootstrap_registry_descriptor(url, security_profile, offline_session_enforced, now, false).await?;
            if b("pin") {
                ensure(d.signature_verified, "signature_invalid", "A signed descriptor is required to pin a registry.")?;
                j.upsert_registry(ScmRegistryEntry {
                    url: d.registry_url.clone(), label: d.name.clone(), authority_name: d.authority_name.clone(),
                    pinned_principals: d.authority_principals.clone(), schema_id: d.schema_id.clone(),
                    filter_spec_etag: d.filter_spec_etag.clone(), enabled: true,
                })?;
            }
            to_val(d)?
        }
        "discover_registries" | "fetch_live_listings" => {
            let mut entries = cfg.effective_registries();
            if let Some(url) = opt("registryUrl").map(str::trim).filter(|s| !s.is_empty()) {
                let url = evm::validate_https_endpoint(url, false)?.as_str().trim_end_matches('/').to_owned();
                entries = vec![cfg.registries.iter().find(|e| e.url == url).cloned().unwrap_or_else(|| ScmRegistryEntry::new(&url))];
            }
            let query = ScmDiscoveryQuery::deserialize(&params).map_err(|e| ArkhaiError::coded("invalid_input", e.to_string()))?;
            let signer = identity::load_signer(data_dir).ok().flatten();
            let ctx = ScmDiscoveryContext {
                security_profile, offline: offline_session_enforced, now, allow_loopback_http: false, read_api_key: opt("readApiKey"),
            };
            to_val(discover_registries(&entries, signer.as_ref(), &query, ctx).await?)?
        }
        _ => return dispatch_arkhai_action(data_dir, action, params, security_profile, offline_session_enforced, has_tor_socket, now),
    };
    if include_snapshot {
        let snap = j.snapshot(posture, now)?;
        return Ok(json!({ "result": res, "snapshot": snap }));
    }
    Ok(res)
}

fn in_flight_live_deals() -> &'static Mutex<HashSet<String>> {
    static LOCK: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(HashSet::new()))
}

pub struct ArkhaiLiveDealGuard {
    key: String,
}

impl ArkhaiLiveDealGuard {
    pub fn acquire(data_dir: &Path, deal_id: &str) -> Result<Self, ArkhaiError> {
        let key = format!("{}::{deal_id}", data_dir.display());
        let mut guard = in_flight_live_deals()
            .lock()
            .map_err(|_| ArkhaiError::coded("in_flight", "Live transaction lock poisoned"))?;
        if !guard.insert(key.clone()) {
            return Err(ArkhaiError::coded(
                "in_flight",
                "A live on-chain transaction is already in progress for this deal.",
            ));
        }
        Ok(Self { key })
    }
}

impl Drop for ArkhaiLiveDealGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = in_flight_live_deals().lock() {
            guard.remove(&self.key);
        }
    }
}

/// Typed live-wallet dispatcher taking `Zeroizing<String>` directly so callers (e.g. Tauri) never
/// copy private key material into `serde_json::Value`.
#[allow(clippy::too_many_arguments)]
pub async fn dispatch_arkhai_live_wallet_action(
    data_dir: &Path,
    action: &str,
    params: Value,
    wallet_address: &str,
    private_key_hex: zeroize::Zeroizing<String>,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    has_tor_socket: bool,
    now: DateTime<Utc>,
) -> Result<Value, ArkhaiError> {
    let opt = |k: &str| params.get(k).and_then(Value::as_str);
    let req = |k: &str| opt(k).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ArkhaiError::coded("invalid_input", format!("{k} is required")));
    let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
    let include_snapshot = b("includeSnapshot");
    let posture = evaluate_arkhai_network_posture(security_profile, offline_session_enforced, has_tor_socket);
    let j = ArkhaiJournal::open(data_dir)?;
    let cfg = j.config()?;
    let op = action.strip_prefix("arkhai.").unwrap_or(action);

    let check_approval = |deal: &AlkahestDeal, action: &str| {
        verify_optional_clear_sign(data_dir, deal, action, Some(wallet_address), &params, &posture, now)
    };
    let rpc = opt("rpcUrl").or(cfg.custom_rpc_url.as_deref());
    let transport = ArkhaiTransport {
        security_profile,
        offline: offline_session_enforced,
        tor_socks_proxy: None,
        allow_loopback_http: false,
    };
    let res = match op {
        "live_lock_escrow" => {
            let deal_id = req("dealId")?.to_string();
            let _in_flight = ArkhaiLiveDealGuard::acquire(data_dir, &deal_id)?;
            let (deal, amount_micro, exp_unix) =
                j.validate_live_lock_ready(&deal_id, req("expectedDigestB")?, b("ownerAuthVerified"), now)?;
            check_approval(&deal, "lock")?;
            let demand = evm::build_demand_commitment_bytes(
                &deal.deal_id, &deal.terms.approval_digest_a, &deal.terms.approval_digest_b, deal.arbiter_kind, wallet_address,
            )?;
            let outcome = j.submit_escrow(&deal, LiveEscrowBroadcastRequest {
                network: deal.network,
                custom_rpc: rpc,
                private_key_hex,
                expected_address: wallet_address,
                arbiter_kind: deal.arbiter_kind,
                demand_bytes: &demand,
                amount_micro_usd: amount_micro,
                expiration_unix: exp_unix,
                transport,
            }).await?;
            let updated = j.get_deal(&deal_id)?;
            json!({ "deal": updated, "broadcast": outcome })
        }
        "live_reclaim_escrow" => {
            ensure(b("ownerAuthVerified"), "approval_required", "Owner verification is required to reclaim on-chain escrow.")?;
            let deal_id = req("dealId")?.to_string();
            let _in_flight = ArkhaiLiveDealGuard::acquire(data_dir, &deal_id)?;
            let _ = j.reconcile(now)?;
            let deal = j.get_deal(&deal_id)?;
            ensure(deal.live_broadcast, "invalid_transition", "Only live on-chain deals can broadcast reclaim.")?;
            ensure(
                !deal.in_flight(),
                "in_flight",
                "A transaction is pending for this deal. Select Check Status first.",
            )?;
            ensure(matches!(deal.stage, AlkahestStage::Reclaimable | AlkahestStage::Disputed), "invalid_transition", "Reclaim requires Reclaimable or Disputed stage.")?;
            let dl = parse_utc(&deal.terms.reclaim_deadline_utc)
                .ok_or_else(|| ArkhaiError::coded("invalid_input", "invalid reclaimDeadlineUtc"))?;
            ensure(
                now >= dl,
                "invalid_transition",
                format!("On-chain reclaim unlocks after {} UTC (reclaiming early reverts on-chain).", deal.terms.reclaim_deadline_utc),
            )?;
            check_approval(&deal, "reclaim")?;
            let uid = deal.escrow_uid.as_deref().ok_or_else(|| ArkhaiError::coded("invalid_transition", "Missing on-chain escrowUid. Select Check Status first."))?;
            let outcome = j.submit_reclaim(&deal, LiveReclaimBroadcastRequest {
                network: deal.network,
                custom_rpc: rpc,
                private_key_hex,
                expected_address: wallet_address,
                escrow_uid: uid,
                transport,
            }).await?;
            let updated = j.get_deal(&deal_id)?;
            json!({ "deal": updated, "broadcast": outcome })
        }
        _ => return Err(ArkhaiError::coded("unknown_op", format!("unsupported live wallet op: {action}"))),
    };
    if include_snapshot {
        let snap = j.snapshot(posture, now)?;
        return Ok(json!({ "result": res, "snapshot": snap }));
    }
    Ok(res)
}
