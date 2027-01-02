//! MegaETH Gray.ai (`gray.ai` / `api.gray.ai`) shared cross-OS core:
//! - Live public catalog (`/api/v1/catalog`), `/v1/models`, and `/api/v1/incidents` parser & fetcher
//! - Free API key & balance inspection (`GET /v1/key`)
//! - `x-gray-routing` JSON header builder (modes, `trusted_hosts`, `relay_changes`, 64-hex pinning)
//! - Direct API Provider Standard v2.9 offline pre-flight validator & optional live probe
//! - Secret-free Cloak Incognito (`127.0.0.1:<port>/v1`) coding-agent routing & `gray-lane-verify` recipes
//! - Honest disclosures covering Intel TDX gateway vs serving-host plaintext, MegaETH chain 4326
//!   `USDm`/`gCREDIT` settlement, 5% buyer-paid fee, payout holdback, and automated check caps.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::integration_kit::{IntegrationHttp, TypedStore};
use crate::provider_registry::ProviderRegistry;
use crate::regents_work::validate_tor_socks_proxy;
use crate::security_profile::SecurityProfile;
use crate::TorSocksResolver;

pub const GRAY_API_ORIGIN: &str = "https://api.gray.ai";
pub const GRAY_CONSOLE_ORIGIN: &str = "https://gray.ai";
pub const GRAY_API_BASE: &str = "https://api.gray.ai/v1";
pub const GRAY_ANTHROPIC_BASE: &str = "https://api.gray.ai";
pub const GRAY_GEMINI_BASE: &str = "https://api.gray.ai/v1beta";
pub const GRAY_CATALOG_URL: &str = "https://gray.ai/api/v1/catalog";
pub const GRAY_MODELS_URL: &str = "https://api.gray.ai/v1/models";
pub const GRAY_KEY_URL: &str = "https://api.gray.ai/v1/key";
pub const GRAY_INCIDENTS_URL: &str = "https://gray.ai/api/v1/incidents";
pub const GRAY_DEFAULT_MODEL: &str = "deepseek/deepseek-v4.1-flash";

pub const GRAY_KEYS_CONSOLE_URL: &str = "https://gray.ai/app/keys";
pub const GRAY_CREDITS_CONSOLE_URL: &str = "https://gray.ai/app/credits/add";
pub const GRAY_MODELS_CONSOLE_URL: &str = "https://gray.ai/app/models";
pub const GRAY_ACTIVITY_CONSOLE_URL: &str = "https://gray.ai/app/activity";
pub const GRAY_INCIDENTS_CONSOLE_URL: &str = "https://gray.ai/app/incidents";
pub const GRAY_PROVIDE_SETUP_URL: &str = "https://gray.ai/app/provide/setup";
pub const GRAY_DOCS_URL: &str = "https://gray.ai/docs";
pub const GRAY_PROVIDER_GUIDE_URL: &str = "https://gray.ai/docs/api-provider-guide";
pub const GRAY_PROVIDER_STANDARD_URL: &str = "https://gray.ai/docs/api-provider-standard";
pub const GRAY_LANE_VERIFY_VERSION: &str = "1.17.0";
pub const GRAY_LANE_VERIFY_URL: &str =
    "https://releases.gray.ai/lane-verify/1.17.0/gray-lane-verify-1.17.0.mjs";

pub const GRAY_MEGAETH_CHAIN_ID: u64 = 4326;
pub const GRAY_MEGAETH_USDM_ADDRESS: &str = "0xfafddbb3fc7688494971a79cc65dca3ef82079e7";
pub const GRAY_GCREDIT_CONTRACT: &str = "0x2157b9e097dabfb8bb0978c5ae9c81bcfe8b4265";
pub const GRAY_BRAND_MARK_SVG_PATH: &str = concat!(
    "M40 40H46.25V140H40V40ZM58.75 40H65V140H58.75V40Z",
    "M77.5 40H83.75V140H73.3333V73.3333H77.5V40Z",
    "M96.25 40H102.5V140H92.0833V73.3333H96.25V40Z",
    "M115 40H121.25V106.667H129.583V73.3333H133.75V40H140V140H106.667V106.667H110.833V73.3333H115V40Z"
);

const MAX_TELEMETRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_URL_BYTES: usize = 2048;
const MAX_KEY_BYTES: usize = 8192;

const RESERVED_TLDS: &[&str] = &[
    "invalid", "local", "internal", "localhost", "test", "example", "arpa", "onion",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrayRoutingMode {
    #[default]
    Standard,
    Interactive,
    Autonomous,
    Flex,
}

impl GrayRoutingMode {
    pub const ALL: &'static [(Self, &'static str)] = &[
        (Self::Standard, "Standard"),
        (Self::Interactive, "Interactive"),
        (Self::Autonomous, "Autonomous"),
        (Self::Flex, "Flex"),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Interactive => "interactive",
            Self::Autonomous => "autonomous",
            Self::Flex => "flex",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Standard => "Balanced 1.2x throughput & TTFT (default).",
            Self::Interactive => "2x TTFT weight, >=99.5% target uptime for live chat.",
            Self::Autonomous => "3x uncapped throughput for multi-turn coding agents.",
            Self::Flex => "1x weights — lowest real per-request cost for batch runs.",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "interactive" => Self::Interactive,
            "autonomous" => Self::Autonomous,
            "flex" => Self::Flex,
            _ => Self::Standard,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayRoutingHeaderConfig {
    pub mode: GrayRoutingMode,
    pub trusted_hosts: bool,
    pub exclude_relay_changes: bool,
    pub allow_fallbacks: bool,
    pub session_affinity: bool,
    pub only_refs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_microusd_per_million: Option<u64>,
}

impl Default for GrayRoutingHeaderConfig {
    fn default() -> Self {
        Self {
            mode: GrayRoutingMode::Standard,
            trusted_hosts: true,
            exclude_relay_changes: false,
            allow_fallbacks: true,
            session_affinity: true,
            only_refs: Vec::new(),
            max_input_microusd_per_million: None,
            max_output_microusd_per_million: None,
        }
    }
}

/// Validates a 64-character hex Gray route (`provider_ref`) or workspace (`supplier_ref`) ID.
pub fn is_valid_gray_ref_hex(raw: &str) -> bool {
    let t = raw.trim();
    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns true if `text` carries synthetic or real Gray / Bedrock credential prefixes.
pub fn contains_gray_secret(text: &str) -> bool {
    text.contains("gray_key_") || text.contains("GSC-") || text.contains("bedrock-api-key-")
}

/// Computes the highest supplier price (`microusd/1M`) that lands at or below `buyer_microusd`
/// after Gray's 5% buyer-paid fee (`buyer = supplier * 1.05`).
pub const fn max_supplier_microusd_per_million(buyer_microusd: u64) -> u64 {
    ((buyer_microusd as u128) * 100 / 105) as u64
}

impl GrayRoutingHeaderConfig {
    /// Serializes a validated `x-gray-routing` JSON header value.
    pub fn build_header_json(&self) -> Result<String, String> {
        let mut obj = Map::new();
        obj.insert("mode".into(), json!(self.mode.as_str()));
        if self.trusted_hosts { obj.insert("trusted_hosts".into(), json!(true)); }
        if self.exclude_relay_changes { obj.insert("relay_changes".into(), json!("exclude")); }
        if !self.allow_fallbacks { obj.insert("allow_fallbacks".into(), json!(false)); }
        if !self.session_affinity { obj.insert("affinity".into(), json!("off")); }
        let mut clean = Vec::with_capacity(self.only_refs.len());
        for raw in &self.only_refs {
            let t = raw.trim().to_ascii_lowercase();
            if t.is_empty() { continue; }
            if !is_valid_gray_ref_hex(&t) {
                return Err(format!("Invalid Gray route/supplier ref '{}': must be exactly 64 hex characters.", raw.trim()));
            }
            clean.push(t);
        }
        if !clean.is_empty() { obj.insert("only".into(), json!(clean)); }
        if self.max_input_microusd_per_million.is_some() || self.max_output_microusd_per_million.is_some() {
            let mut mp = Map::new();
            if let Some(v) = self.max_input_microusd_per_million { mp.insert("input_microusd_per_million".into(), json!(v)); }
            if let Some(v) = self.max_output_microusd_per_million { mp.insert("output_microusd_per_million".into(), json!(v)); }
            obj.insert("max_price".into(), Value::Object(mp));
        }
        serde_json::to_string(&Value::Object(obj)).map_err(|e| format!("Could not encode x-gray-routing JSON: {e}"))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrayOfferAvailability {
    Available,
    Unavailable,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayAcceptedClient {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayEndpointMetadata {
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_tier: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayModelPricing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_microusd_per_million: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_unit_usd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_name: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub unit_price_selectors: BTreeMap<String, u64>,
}

impl GrayModelPricing {
    pub fn has_nonzero_token_pricing(&self) -> bool {
        [
            self.input_microusd_per_million,
            self.output_microusd_per_million,
            self.max_input_microusd_per_million,
            self.max_output_microusd_per_million,
        ]
        .into_iter()
        .flatten()
        .any(|v| v > 0)
    }

    pub fn has_nonzero_media_unit_pricing(&self) -> bool {
        self.unit_microusd_per_million.is_some_and(|v| v > 0)
            || self.unit_price_selectors.values().any(|&v| v > 0)
            || self
                .per_unit_usd
                .as_deref()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .is_some_and(|v| v.is_finite() && v > 0.0)
    }

    /// True when token prices are absent or zero while per-unit media pricing is non-zero
    /// (for example video-only models billed per second). Never treat such rows as free.
    pub fn is_non_token_only(&self) -> bool {
        !self.has_nonzero_token_pricing() && self.has_nonzero_media_unit_pricing()
    }

    pub fn display_summary(&self) -> String {
        if self.is_non_token_only() {
            if let Some(per_unit) = self.per_unit_usd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let unit = self.unit_name.as_deref().unwrap_or("unit");
                return format!("${per_unit}/{unit} (non-token media; not available for chat)");
            }
            if let Some(um) = self.unit_microusd_per_million.filter(|&v| v > 0) {
                let usd = (um as f64) / 1_000_000_000_000.0;
                return format!("${usd:.4}/unit (non-token media; not available for chat)");
            }
            return "Non-token unit pricing (not available for chat)".into();
        }
        match (self.input_microusd_per_million, self.output_microusd_per_million) {
            (Some(i), Some(o)) if i > 0 || o > 0 => {
                format!("${:.4}/M in · ${:.4}/M out", (i as f64) / 1_000_000.0, (o as f64) / 1_000_000.0)
            }
            _ => "Price unknown".into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayProviderOffer {
    pub id: String,
    pub supplier: String,
    pub supplier_label: String,
    pub protocol: String,
    pub confidential: bool,
    pub availability: GrayOfferAvailability,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accepted_clients: Vec<GrayAcceptedClient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<bool>,
    pub capabilities: Vec<String>,
    pub verification_status: String,
    pub compatibility_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_expires_at_ms: Option<u64>,
    pub pricing: GrayModelPricing,
}

fn canonical_gray_capability(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "structured_output" | "structured_outputs" | "response_format" => "structured_output".into(),
        other => other.into(),
    }
}

impl GrayProviderOffer {
    pub fn is_explicitly_unavailable(&self) -> bool {
        self.availability == GrayOfferAvailability::Unavailable
    }

    pub fn is_verification_failed_or_expired(&self, now_ms: u64) -> bool {
        let failed = |s: &str| {
            matches!(s.trim().to_ascii_lowercase().as_str(), "failed" | "rejected" | "expired")
        };
        failed(&self.verification_status)
            || failed(&self.compatibility_status)
            || self.verification_expires_at_ms.is_some_and(|exp| exp <= now_ms)
    }

    pub fn accepts_client(&self, client_id: &str) -> bool {
        if self.accepted_clients.is_empty() {
            return true;
        }
        let target = client_id.trim();
        !target.is_empty() && self.accepted_clients.iter().any(|c| c.id.eq_ignore_ascii_case(target))
    }

    pub fn supports_required_capabilities(&self, required: &[&str]) -> bool {
        required.iter().all(|req| {
            let want = canonical_gray_capability(req);
            self.capabilities.iter().any(|cap| canonical_gray_capability(cap) == want)
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayCatalogModel {
    pub id: String,
    pub display_name: String,
    pub owned_by: String,
    pub available: bool,
    pub model_checked: bool,
    pub provider_count: u32,
    pub protocols: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<GrayEndpointMetadata>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub output_modalities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u64>,
    pub capabilities: Vec<String>,
    pub pricing: GrayModelPricing,
    pub providers: Vec<GrayProviderOffer>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayIncidentSummary {
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayDisclosureFacts {
    pub gateway_tee_boundary: String,
    pub model_host_boundary: String,
    pub receipt_verification_note: String,
    pub megaeth_settlement_note: String,
    pub provider_economics_note: String,
    pub provider_holdback_and_checks_note: String,
}

impl Default for GrayDisclosureFacts {
    fn default() -> Self {
        Self {
            gateway_tee_boundary: concat!(
                "Standard Gray routes (default when confidential routing is not enforced) can retain ",
                "encrypted conversation history in Gray Activity until workspace closure. ",
                "Verifiable confidential routes require explicit verifiable routing (provider.verifiable=true ",
                "or a verifiable-only key) on a compatible model and protocol."
            )
            .into(),
            model_host_boundary: concat!(
                "Upstream model hosts still receive prompt plaintext under their own terms on both ",
                "standard and frontier confidential routes (confidential GPU enclaves require separate ",
                "hardware evidence). Enable Trusted hosts only to pin TLS-verified official vendors / AWS Bedrock, ",
                "and keep Cloak Privacy Shield on."
            )
            .into(),
            receipt_verification_note: concat!(
                "Verify any turn's x-receipt-id locally within 30 days using open-source ",
                "gray-lane-verify v1.17.0 (Cloak does not inline-verify TDX quotes yet)."
            )
            .into(),
            megaeth_settlement_note: concat!(
                "1 gCREDIT = $1.00 USD on MegaETH Mainnet (chain 4326). Deposit USDm on MegaETH ",
                "or USDC on Base (instant), ETH/BSC stablecoins ($1–$10k), or cards with 0% fee."
            )
            .into(),
            provider_economics_note: concat!(
                "Direct API providers keep 100% of their set price (Gray adds 5% to buyers). ",
                "Earnings accrue in gCREDIT on MegaETH; withdrawals are not open yet (no ROI claims)."
            )
            .into(),
            provider_holdback_and_checks_note: concat!(
                "Holdback: 25% for 14d (new) -> 10% for 7d (30d clean) on Direct API, or 5% for 7d ",
                "on BYOC CVM. Automated check spend caps at max($10/day, 1% of 24h earnings)."
            )
            .into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayCatalogSnapshot {
    pub models: Vec<GrayCatalogModel>,
    pub incidents: Vec<GrayIncidentSummary>,
    pub disclosures: GrayDisclosureFacts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_retry_after_secs: Option<u64>,
    pub warnings: Vec<String>,
    pub fetched_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayKeyStatus {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance_micro_usd: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_remaining_micro_usd: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_reset_unix: Option<u64>,
    pub trusted_hosts_only: bool,
    pub allowed_models: Vec<String>,
    pub fetched_at: String,
}

fn parse_pricing_val(v: &Value) -> GrayModelPricing {
    let pick = |k: &str| v.get(k).and_then(Value::as_u64);
    let unit_microusd = v
        .pointer("/media/unit_microusd_per_million")
        .or_else(|| v.get("unit_microusd_per_million"))
        .and_then(Value::as_u64);
    let mut unit_price_selectors = BTreeMap::new();
    if let Some(obj) = v
        .get("unit_prices")
        .or_else(|| v.pointer("/media/unit_prices"))
        .and_then(Value::as_object)
    {
        for (k, val) in obj {
            if let Some(n) = val.as_u64() {
                unit_price_selectors.insert(k.clone(), n);
            }
        }
    }
    let per_unit_usd = v.get("per_unit").and_then(|val| match val {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let unit_name = v.get("unit").and_then(Value::as_str).map(str::to_string);
    GrayModelPricing {
        input_microusd_per_million: pick("input_microusd_per_million"),
        output_microusd_per_million: pick("output_microusd_per_million"),
        cache_read_microusd_per_million: pick("cache_read_microusd_per_million"),
        cache_write_microusd_per_million: pick("cache_write_microusd_per_million"),
        max_input_microusd_per_million: pick("max_input_microusd_per_million"),
        max_output_microusd_per_million: pick("max_output_microusd_per_million"),
        unit_microusd_per_million: unit_microusd,
        per_unit_usd,
        unit_name,
        unit_price_selectors,
    }
}

fn parse_accepted_clients(v: Option<&Value>) -> Vec<GrayAcceptedClient> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        return Some(GrayAcceptedClient { id: s.to_string(), name: None });
                    }
                    let id = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
                    Some(GrayAcceptedClient {
                        id: id.to_string(),
                        name: item.get("name").and_then(Value::as_str).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_endpoints_meta(v: Option<&Value>) -> Vec<GrayEndpointMetadata> {
    v.and_then(Value::as_array)
        .map(|eps| {
            eps.iter()
                .filter_map(|e| {
                    let protocol = e.get("protocol").and_then(Value::as_str)?.trim().to_string();
                    let path = e
                        .get("endpoint")
                        .or_else(|| e.get("path"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let translated = e.get("translated").and_then(Value::as_bool);
                    let agent_tier = e.get("agent_tier").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
                    Some(GrayEndpointMetadata { protocol, path, translated, agent_tier })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Returns true only when a `/v1/models` row is compatible with Gray's `/v1/chat/completions`
/// OpenAI-chat adapter (excludes videos-only, messages-only, responses-only, unavailable, and
/// non-token-only media models).
pub fn is_gray_v1_model_chat_compatible(entry: &Value) -> bool {
    if entry.get("available").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    let out_mods = string_vec(
        entry.get("output_modalities").or_else(|| entry.pointer("/architecture/output_modalities")),
    );
    if !out_mods.is_empty() && !out_mods.iter().any(|m| m.eq_ignore_ascii_case("text")) {
        return false;
    }
    if let Some(p) = entry.get("pricing").and_then(Value::as_object) {
        let has_per_unit = p.get("per_unit").is_some() || p.get("unit").is_some();
        let has_token = entry
            .get("pricing_per_million")
            .and_then(Value::as_object)
            .is_some_and(|m| !m.is_empty())
            || p.get("prompt").is_some()
            || p.get("input").is_some()
            || p.get("input_microusd_per_million").is_some();
        if has_per_unit && !has_token {
            return false;
        }
    }
    if let Some(eps) = entry.get("endpoints").and_then(Value::as_array) {
        return eps.iter().any(|ep| {
            let is_chat = ep.get("protocol").and_then(Value::as_str) == Some("open_ai_chat")
                || ep
                    .get("endpoint")
                    .or_else(|| ep.get("path"))
                    .and_then(Value::as_str)
                    == Some("/v1/chat/completions");
            is_chat && ep.get("available").and_then(Value::as_bool) != Some(false)
        });
    }
    if let Some(protos) = entry.get("protocols").and_then(Value::as_array) {
        return protos.iter().any(|p| p.as_str() == Some("open_ai_chat"));
    }
    true
}

fn string_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn parse_usd_decimal_to_micro(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() { return n.checked_mul(1_000_000); }
    let text = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    if text.starts_with('-') || text.is_empty() { return None; }
    let (whole_s, frac_s) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let whole: u64 = if whole_s.is_empty() { 0 } else { whole_s.parse().ok()? };
    let mut frac_buf = String::with_capacity(6);
    for ch in frac_s.chars().take(6) {
        if !ch.is_ascii_digit() { return None; }
        frac_buf.push(ch);
    }
    while frac_buf.len() < 6 { frac_buf.push('0'); }
    whole.checked_mul(1_000_000)?.checked_add(frac_buf.parse().ok()?)
}

struct GrayModelMeta {
    display_name: String,
    owner: String,
    context_length: Option<u64>,
    max_completion_tokens: Option<u64>,
    protocols: Vec<String>,
    endpoints: Vec<GrayEndpointMetadata>,
    output_modalities: Vec<String>,
    v1_pricing: Option<GrayModelPricing>,
}

fn parse_provider_offer(p: &Value) -> Option<GrayProviderOffer> {
    let pid = p["id"].as_str()?;
    let sup = p["supplier"].as_str().unwrap_or("");
    let short = sup.get(..8).unwrap_or(pid.get(..8).unwrap_or("unknown"));
    let availability = match p.get("available").and_then(Value::as_bool) {
        Some(true) => GrayOfferAvailability::Available,
        Some(false) => GrayOfferAvailability::Unavailable,
        None => GrayOfferAvailability::Unknown,
    };
    Some(GrayProviderOffer {
        id: pid.to_string(),
        supplier: sup.to_string(),
        supplier_label: format!("Provider {short}"),
        protocol: p["protocol"].as_str().unwrap_or("open_ai_chat").to_string(),
        confidential: p["confidential"].as_bool().unwrap_or(false),
        availability,
        accepted_clients: parse_accepted_clients(p.get("accepted_clients")),
        translated: p.get("translated").and_then(Value::as_bool),
        relay: p.get("relay").and_then(Value::as_bool),
        capabilities: string_vec(p.get("capabilities")),
        verification_status: p.pointer("/verification/status").and_then(Value::as_str).unwrap_or("not_checked").to_string(),
        compatibility_status: p.pointer("/verification/compatibility").and_then(Value::as_str).unwrap_or("not_checked").to_string(),
        verification_expires_at_ms: p
            .pointer("/verification/expires_at")
            .or_else(|| p.pointer("/verification/expires_at_ms"))
            .and_then(Value::as_u64),
        pricing: p.get("pricing").map(parse_pricing_val).unwrap_or_default(),
    })
}

/// Parses and merges live Gray `/api/v1/catalog`, `/v1/models`, and `/api/v1/incidents` payloads.
pub fn parse_gray_catalog_snapshot(
    catalog_json: Option<&[u8]>,
    models_json: Option<&[u8]>,
    incidents_json: Option<&[u8]>,
    mut warnings: Vec<String>,
    rate_limit_retry_after_secs: Option<u64>,
    fetched_at: String,
) -> GrayCatalogSnapshot {
    let mut meta_by_id: BTreeMap<String, GrayModelMeta> = BTreeMap::new();
    if let Some(bytes) = models_json {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(root) => {
                for entry in root["data"].as_array().into_iter().flatten() {
                    let Some(id) = entry["id"].as_str() else { continue; };
                    let endpoints = parse_endpoints_meta(entry.get("endpoints"));
                    let protos: Vec<String> = endpoints
                        .iter()
                        .map(|e| e.protocol.clone())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    let disp = entry.get("display_name").or_else(|| entry.get("name"))
                        .and_then(Value::as_str).unwrap_or(id);
                    let out_mods = string_vec(
                        entry.get("output_modalities").or_else(|| entry.pointer("/architecture/output_modalities")),
                    );
                    meta_by_id.insert(id.to_string(), GrayModelMeta {
                        display_name: disp.to_string(),
                        owner: entry["owned_by"].as_str().unwrap_or_else(|| id.split('/').next().unwrap_or("gray")).to_string(),
                        context_length: entry["context_length"].as_u64()
                            .or_else(|| entry.pointer("/top_provider/context_length").and_then(Value::as_u64)),
                        max_completion_tokens: entry.pointer("/top_provider/max_completion_tokens").and_then(Value::as_u64),
                        protocols: protos,
                        endpoints,
                        output_modalities: out_mods,
                        v1_pricing: entry.get("pricing").map(parse_pricing_val),
                    });
                }
            }
            Err(_) => warnings.push("v1/models returned unreadable JSON".into()),
        }
    }

    let (mut models, mut seen_ids) = (Vec::new(), BTreeSet::new());
    if let Some(bytes) = catalog_json {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(root) => {
                for entry in root["models"].as_array().into_iter().flatten() {
                    let Some(id) = entry["id"].as_str() else { continue; };
                    seen_ids.insert(id.to_string());
                    let meta = meta_by_id.get(id);
                    let mut providers: Vec<GrayProviderOffer> = entry["providers"].as_array()
                        .map(|ps| ps.iter().filter_map(parse_provider_offer).collect()).unwrap_or_default();
                    if let Some(m) = meta {
                        for offer in &mut providers {
                            if offer.translated.is_none()
                                && let Some(ep) = m.endpoints.iter().find(|e| e.protocol == offer.protocol)
                            {
                                offer.translated = ep.translated;
                            }
                        }
                    }
                    let caps: Vec<String> = providers
                        .iter()
                        .filter(|p| !p.is_explicitly_unavailable())
                        .flat_map(|p| p.capabilities.iter().cloned())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    let mut protos = string_vec(entry.get("protocols"));
                    if protos.is_empty() && let Some(m) = meta { protos = m.protocols.clone(); }
                    let provider_count = entry["provider_count"].as_u64()
                        .and_then(|n| u32::try_from(n).ok()).unwrap_or(providers.len() as u32);
                    let mut pricing = entry.get("pricing").map(parse_pricing_val).unwrap_or_default();
                    if let Some(vp) = meta.and_then(|m| m.v1_pricing.as_ref()) {
                        if pricing.per_unit_usd.is_none() { pricing.per_unit_usd = vp.per_unit_usd.clone(); }
                        if pricing.unit_name.is_none() { pricing.unit_name = vp.unit_name.clone(); }
                        if pricing.unit_microusd_per_million.is_none() {
                            pricing.unit_microusd_per_million = vp.unit_microusd_per_million;
                        }
                    }
                    for offer in &providers {
                        if pricing.unit_microusd_per_million.is_none() {
                            pricing.unit_microusd_per_million = offer.pricing.unit_microusd_per_million;
                        }
                        if pricing.unit_price_selectors.is_empty() && !offer.pricing.unit_price_selectors.is_empty() {
                            pricing.unit_price_selectors = offer.pricing.unit_price_selectors.clone();
                        }
                    }
                    models.push(GrayCatalogModel {
                        id: id.to_string(),
                        display_name: meta.map_or_else(|| id.to_string(), |m| m.display_name.clone()),
                        owned_by: meta.map_or_else(|| id.split('/').next().unwrap_or("gray").into(), |m| m.owner.clone()),
                        available: entry["available"].as_bool().unwrap_or(provider_count > 0),
                        model_checked: entry["model_checked"].as_bool().unwrap_or(false),
                        provider_count,
                        protocols: protos,
                        endpoints: meta.map(|m| m.endpoints.clone()).unwrap_or_default(),
                        output_modalities: meta.map(|m| m.output_modalities.clone()).unwrap_or_default(),
                        context_length: meta.and_then(|m| m.context_length),
                        max_completion_tokens: meta.and_then(|m| m.max_completion_tokens),
                        capabilities: caps,
                        pricing,
                        providers,
                    });
                }
            }
            Err(_) => warnings.push("catalog returned unreadable JSON".into()),
        }
    }

    for (id, meta) in meta_by_id {
        if seen_ids.contains(&id) { continue; }
        models.push(GrayCatalogModel {
            id,
            display_name: meta.display_name,
            owned_by: meta.owner,
            available: true,
            protocols: meta.protocols,
            endpoints: meta.endpoints,
            output_modalities: meta.output_modalities,
            context_length: meta.context_length,
            max_completion_tokens: meta.max_completion_tokens,
            pricing: meta.v1_pricing.unwrap_or_default(),
            ..Default::default()
        });
    }
    models.sort_by(|a, b| {
        b.available.cmp(&a.available).then_with(|| b.model_checked.cmp(&a.model_checked)).then_with(|| a.id.cmp(&b.id))
    });

    let mut incidents = Vec::new();
    if let Some(bytes) = incidents_json {
        if let Ok(root) = serde_json::from_slice::<Value>(bytes) {
            for item in root["incidents"].as_array().into_iter().flatten() {
                let title = item.get("title").or_else(|| item.get("summary"))
                    .and_then(Value::as_str).unwrap_or("Active incident").to_string();
                incidents.push(GrayIncidentSummary {
                    id: item["id"].as_str().unwrap_or("").to_string(),
                    title,
                    status: item["status"].as_str().unwrap_or("open").to_string(),
                    updated_at: item["updated_at"].as_str().map(str::to_string),
                });
            }
        } else {
            warnings.push("incidents returned unreadable JSON".into());
        }
    }

    GrayCatalogSnapshot {
        models, incidents, disclosures: GrayDisclosureFacts::default(),
        rate_limit_retry_after_secs, warnings, fetched_at,
    }
}

const GRAY_MISSING_TOR_MSG: &str =
    "Tor routing is enabled for MegaETH Gray.ai and Tor is stopped. Start Tor or turn off Tor routing.";

fn build_gray_http_client(via_tor: bool, tor_socks_proxy: Option<&str>) -> Result<(Client, TorSocksResolver), String> {
    validate_tor_socks_proxy(via_tor, tor_socks_proxy, GRAY_MISSING_TOR_MSG)?;
    let resolver = TorSocksResolver::new(tor_socks_proxy.map(str::to_string));
    let client = resolver.build_http_client(
        via_tor, Duration::from_secs(20), None, GRAY_MISSING_TOR_MSG,
        |e| e, |e| format!("Could not initialize Gray HTTP client: {e}"),
    )?;
    Ok((client, resolver))
}

fn ensure_gray_network_allowed(profile: SecurityProfile, offline_session_enforced: bool) -> Result<(), String> {
    if offline_session_enforced {
        return Err("Offline Session is active — MegaETH Gray.ai network requests are paused.".into());
    }
    if profile != SecurityProfile::PrivateCloud {
        return Err("MegaETH Gray.ai requires Cloud allowed. Disabled under Local only and zkAPI only.".into());
    }
    Ok(())
}

/// Fetches live Gray catalog, `/v1/models`, and `/api/v1/incidents` under strict posture,
/// origin-pin, no-redirect, Tor, and 2 MiB safety-cap invariants.
pub async fn fetch_gray_catalog_snapshot(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<GrayCatalogSnapshot, String> {
    ensure_gray_network_allowed(profile, offline_session_enforced)?;
    let reg = ProviderRegistry::bundled();
    for url in [GRAY_CATALOG_URL, GRAY_MODELS_URL, GRAY_INCIDENTS_URL] {
        reg.validate_url("gray", url).map_err(|e| format!("Origin check blocked Gray URL: {e}"))?;
    }
    let (client, _tor_resolver) = build_gray_http_client(via_tor, tor_socks_proxy)?;

    async fn get_one(client: &Client, url: &str) -> Result<(u16, Option<u64>, Vec<u8>), String> {
        let mut resp = client.get(url).header("accept", "application/json").send().await
            .map_err(|e| format!("network error: {e}"))?;
        let status = resp.status().as_u16();
        let ra = IntegrationHttp::retry_after_secs(resp.headers());
        if (300..400).contains(&status) {
            return Err("redirect refused (origin-pinned transport)".into());
        }
        let body = IntegrationHttp::read_bounded(&mut resp, MAX_TELEMETRY_BYTES).await
            .map_err(|_| "response exceeded 2 MiB safety cap or failed to read".to_string())?;
        Ok((status, ra, body))
    }

    let (cat_r, mod_r, inc_r) = tokio::join!(
        get_one(&client, GRAY_CATALOG_URL),
        get_one(&client, GRAY_MODELS_URL),
        get_one(&client, GRAY_INCIDENTS_URL),
    );
    let (mut warnings, mut retry_after) = (Vec::new(), None::<u64>);
    let mut take = |res: Result<(u16, Option<u64>, Vec<u8>), String>, name: &str| match res {
        Ok((429, ra, _)) => {
            let secs = ra.unwrap_or(60);
            retry_after = Some(retry_after.map_or(secs, |cur| cur.max(secs)));
            warnings.push(format!("{name} rate limited (HTTP 429, wait {secs}s)"));
            None
        }
        Ok((code, _, body)) if (200..300).contains(&code) => Some(body),
        Ok((code, _, _)) => { warnings.push(format!("{name} returned HTTP {code}")); None }
        Err(err) => { warnings.push(format!("{name} unavailable ({err})")); None }
    };
    let (cat_b, mod_b, inc_b) = (take(cat_r, "catalog"), take(mod_r, "models"), take(inc_r, "incidents"));
    if cat_b.is_none() && mod_b.is_none() { return Err(warnings.join("; ")); }
    Ok(parse_gray_catalog_snapshot(
        cat_b.as_deref(), mod_b.as_deref(), inc_b.as_deref(), warnings, retry_after,
        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    ))
}

/// Calls free `GET https://api.gray.ai/v1/key` to inspect key name, balance, limits, and scope.
/// Never logs or returns the raw API key.
pub async fn fetch_gray_key_status(
    api_key: &str,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<GrayKeyStatus, String> {
    ensure_gray_network_allowed(profile, offline_session_enforced)?;
    let key = api_key.trim();
    if key.is_empty() { return Err("Save your Gray API key (gray_key_...) first.".into()); }
    ProviderRegistry::bundled().validate_url("gray", GRAY_KEY_URL)
        .map_err(|e| format!("Origin check blocked Gray key URL: {e}"))?;
    let (client, _tor_resolver) = build_gray_http_client(via_tor, tor_socks_proxy)?;
    let mut resp = client.get(GRAY_KEY_URL)
        .header("accept", "application/json").header("authorization", format!("Bearer {key}"))
        .send().await.map_err(|e| format!("Could not reach Gray /v1/key: {e}"))?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err("Gray /v1/key redirect refused (origin-pinned transport).".into());
    }
    let body = IntegrationHttp::read_bounded(&mut resp, 256 * 1024).await
        .map_err(|_| "Gray /v1/key response exceeded safety cap.".to_string())?;
    if !(200..300).contains(&status) {
        return Err(match status {
            401 => "Gray rejected this API key (HTTP 401 credential_refused).".into(),
            403 => "Gray account or key is restricted (HTTP 403).".into(),
            429 => "Gray rate limit reached on /v1/key (HTTP 429).".into(),
            _ => format!("Gray /v1/key returned HTTP {status}."),
        });
    }
    let val: Value = serde_json::from_slice(&body)
        .map_err(|_| "Gray /v1/key returned unreadable JSON.".to_string())?;
    let data = val.get("data").unwrap_or(&val);
    Ok(GrayKeyStatus {
        name: data.get("name").or_else(|| data.get("label")).and_then(Value::as_str).unwrap_or("Gray API Key").to_string(),
        balance_micro_usd: data["balance_microusd"].as_u64().or_else(|| data.get("balance").and_then(parse_usd_decimal_to_micro)),
        limit_remaining_micro_usd: data["limit_remaining_microusd"].as_u64()
            .or_else(|| data.get("limit_remaining").and_then(parse_usd_decimal_to_micro)),
        limit_reset_unix: data["limit_reset"].as_u64(),
        trusted_hosts_only: data.get("trusted_hosts_only").or_else(|| data.get("trusted_hosts"))
            .and_then(Value::as_bool).unwrap_or(false),
        allowed_models: string_vec(data.get("models")),
        fetched_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    })
}

/// Strictly side-effect-free read of cached Gray catalog snapshot (never creates files).
pub fn load_cached_gray_catalog_snapshot(data_dir: &Path) -> Option<GrayCatalogSnapshot> {
    TypedStore::<GrayCatalogSnapshot>::new(data_dir.join("gray/catalog_cache.json"))
        .load_read_only().ok().filter(|s| !s.fetched_at.is_empty())
}

/// Atomically persists a freshly fetched Gray catalog snapshot with owner-only permissions.
pub fn save_cached_gray_catalog_snapshot(data_dir: &Path, snapshot: &GrayCatalogSnapshot) -> Result<(), String> {
    TypedStore::<GrayCatalogSnapshot>::new(data_dir.join("gray/catalog_cache.json"))
        .mutate(|slot| { *slot = snapshot.clone(); Ok(()) })
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Work Section: Direct API Provider Standard v2.9 Pre-Flight Validator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrayProviderProtocol {
    #[default]
    OpenAiChat,
    OpenAiResponses,
    AnthropicMessages,
    Gemini,
    AwsBedrock,
    Embeddings,
    Images,
    ImageEdits,
    Speech,
    Transcriptions,
    Translations,
    Videos,
    Rerank,
}

impl GrayProviderProtocol {
    pub const PRIMARY_ITEMS: &'static [(Self, &'static str)] = &[
        (Self::OpenAiChat, "OpenAI Chat"),
        (Self::OpenAiResponses, "OpenAI Responses"),
        (Self::AnthropicMessages, "Anthropic Messages"),
        (Self::Gemini, "Gemini"),
        (Self::AwsBedrock, "AWS Bedrock"),
        (Self::Videos, "OpenAI Videos v2.5"),
    ];

    const fn meta(self) -> (&'static str, bool, &'static str) {
        match self {
            Self::OpenAiChat => ("open_ai_chat", false, "/v1/chat/completions"),
            Self::OpenAiResponses => ("open_ai_responses", false, "/v1/responses"),
            Self::AnthropicMessages => ("anthropic_messages", false, "/v1/messages"),
            Self::Gemini => ("gemini", false, "/v1beta/models/<model>:generateContent"),
            Self::AwsBedrock => ("aws_bedrock", false, "/model/<url-encoded-arn>/converse"),
            Self::Embeddings => ("embeddings", true, "/v1/embeddings"),
            Self::Images => ("images", true, "/v1/images/generations"),
            Self::ImageEdits => ("image_edits", true, "/v1/images/edits"),
            Self::Speech => ("speech", true, "/v1/audio/speech"),
            Self::Transcriptions => ("transcriptions", true, "/v1/audio/transcriptions"),
            Self::Translations => ("translations", true, "/v1/audio/translations"),
            Self::Videos => ("open_ai_videos", true, "/v1/videos"),
            Self::Rerank => ("rerank", true, "/v1/rerank"),
        }
    }
    pub const fn as_str(self) -> &'static str { self.meta().0 }
    pub const fn is_section13(self) -> bool { self.meta().1 }
    fn default_suffix(self) -> &'static str { self.meta().2 }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open_ai_responses" | "responses" => Self::OpenAiResponses,
            "anthropic_messages" | "anthropic" => Self::AnthropicMessages,
            "gemini" | "google" => Self::Gemini,
            "aws_bedrock" | "bedrock" => Self::AwsBedrock,
            "embeddings" => Self::Embeddings,
            "images" | "image_generations" => Self::Images,
            "image_edits" => Self::ImageEdits,
            "speech" => Self::Speech,
            "transcriptions" => Self::Transcriptions,
            "translations" => Self::Translations,
            "videos" | "open_ai_videos" => Self::Videos,
            "rerank" => Self::Rerank,
            _ => Self::OpenAiChat,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrayProviderAuthHeader {
    #[default]
    AuthorizationBearer,
    AnthropicApiKey,
    GeminiApiKey,
}

impl GrayProviderAuthHeader {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::AuthorizationBearer, "Authorization: Bearer"),
        (Self::AnthropicApiKey, "x-api-key"),
        (Self::GeminiApiKey, "x-goog-api-key"),
    ];

    pub const fn header_name(self) -> &'static str {
        match self {
            Self::AuthorizationBearer => "authorization",
            Self::AnthropicApiKey => "x-api-key",
            Self::GeminiApiKey => "x-goog-api-key",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "x-api-key" | "anthropic_api_key" => Self::AnthropicApiKey,
            "x-goog-api-key" | "gemini_api_key" => Self::GeminiApiKey,
            _ => Self::AuthorizationBearer,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayEndpointValidationInput {
    pub base_url: String,
    pub protocol: GrayProviderProtocol,
    pub auth_header: GrayProviderAuthHeader,
    pub custom_model_path: Option<String>,
    pub bedrock_profile_arn: Option<String>,
    /// Optional non-secret key shape metadata (never pass raw secrets via MCP).
    pub key_byte_len: Option<usize>,
    pub key_has_control_chars: bool,
    pub key_starts_with_bedrock_short_term: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayClauseCheck {
    pub clause: String,
    pub passed: bool,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GrayEndpointValidationReport {
    pub ready_to_connect: bool,
    pub is_bedrock: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derived_request_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derived_models_list_url: Option<String>,
    pub checks: Vec<GrayClauseCheck>,
    pub blocking_issues: Vec<String>,
    pub advisories: Vec<String>,
}

fn join_base_and_suffix(base_path: &str, suffix: &str) -> String {
    let trimmed = base_path.trim_end_matches('/');
    let prefix = if trimmed.is_empty() { "" } else { trimmed };
    if suffix.starts_with("/v1beta/") && prefix.ends_with("/v1beta") {
        format!("{prefix}{}", suffix.trim_start_matches("/v1beta"))
    } else if suffix.starts_with("/v1/") && prefix.ends_with("/v1") {
        format!("{prefix}{}", suffix.trim_start_matches("/v1"))
    } else {
        format!("{prefix}{suffix}")
    }
}

fn is_valid_gray_public_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 253 {
        return Err("Host must be 1–253 characters (Clause 9.3).".into());
    }
    if host.parse::<IpAddr>().is_ok() || host.starts_with('[') {
        return Err("Host must be a public domain name, never an IP address (Clauses 1.2 & 9.3).".into());
    }
    if host != host.to_ascii_lowercase() {
        return Err("Host must be lowercase ASCII (Clause 9.3).".into());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err("Host must have at least two DNS labels (Clause 9.3).".into());
    }
    if !labels.last().copied().unwrap_or("").bytes().next().is_some_and(|b| b.is_ascii_lowercase()) {
        return Err("Top-level domain must start with a lowercase letter (Clause 9.3).".into());
    }
    for label in &labels {
        let ok = (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok { return Err(format!("Invalid DNS label '{label}' (Clause 9.3).")); }
    }
    if host == "gray.ai" || host.ends_with(".gray.ai") {
        return Err("Host must not be under Gray's own domain gray.ai (Clauses 1.2 & 9.3).".into());
    }
    for reserved in RESERVED_TLDS {
        if host == *reserved || host.ends_with(&format!(".{reserved}")) {
            return Err(format!("Reserved domain '.{reserved}' is refused (Clause 9.3)."));
        }
    }
    Ok(())
}

fn parse_bedrock_region_from_host(host: &str) -> Option<&str> {
    let region = host.strip_prefix("bedrock-runtime.")?.strip_suffix(".amazonaws.com")?;
    (!region.is_empty() && !region.contains('.')).then_some(region)
}

fn parse_bedrock_region_from_arn(arn: &str) -> Option<&str> {
    let mut parts = arn.trim().split(':');
    let (p0, p1, p2, region) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    (p0 == "arn" && p1.starts_with("aws") && p2 == "bedrock" && !region.is_empty()).then_some(region)
}

/// Validates a Direct API provider endpoint offline against Gray Inference API Standard v2.9.
pub fn validate_gray_provider_endpoint(input: &GrayEndpointValidationInput) -> GrayEndpointValidationReport {
    let mut report = GrayEndpointValidationReport::default();
    let mut push = |clause: &str, passed: bool, level: &str, msg: String| {
        if !passed {
            let line = format!("Clause {clause}: {msg}");
            if level == "must" { report.blocking_issues.push(line); } else { report.advisories.push(line); }
        }
        report.checks.push(GrayClauseCheck { clause: clause.into(), passed, level: level.into(), message: msg });
    };

    let raw = input.base_url.trim();
    if raw.is_empty() {
        push("1.1", false, "must", "Enter your public HTTPS API base URL (e.g. https://api.example.com/v1).".into());
        return report;
    }
    let (effective_url, effective_arn) = if raw.starts_with("arn:") {
        if let Some(region) = parse_bedrock_region_from_arn(raw) {
            (format!("https://bedrock-runtime.{region}.amazonaws.com"), Some(raw.to_string()))
        } else {
            push("1.1", false, "must", "Unrecognized ARN; paste a valid AWS Bedrock inference profile ARN or https:// base URL.".into());
            return report;
        }
    } else {
        (raw.to_string(), input.bedrock_profile_arn.clone())
    };

    let len_ok = effective_url.len() <= MAX_URL_BYTES;
    push("1.4", len_ok, "must", if len_ok {
        "Base URL length within 2048-byte bound.".into()
    } else {
        format!("Base URL exceeds {MAX_URL_BYTES} bytes.")
    });

    let parsed = match Url::parse(&effective_url) {
        Ok(u) => u,
        Err(e) => { push("1.1", false, "must", format!("Malformed base URL: {e}")); return report; }
    };

    let https_ok = parsed.scheme() == "https";
    push("1.1", https_ok, "must",
        if https_ok { "Uses https:// transport." } else { "Base URL must start with https://." }.into());

    let port_ok = parsed.port().is_none() || parsed.port() == Some(443);
    push("1.5/9.2", port_ok, "must", if port_ok {
        "Uses default port 443 (required by Gray's Intel TDX confidential VM).".into()
    } else {
        format!("Port {} is refused; Gray's confidential VM connects to port 443 only.", parsed.port().unwrap_or(0))
    });

    let has_azure_ver = parsed.query().is_some_and(|q| q.to_ascii_lowercase().contains("api-version"));
    let clean_url_ok = parsed.username().is_empty() && parsed.password().is_none()
        && parsed.query().is_none() && parsed.fragment().is_none();
    push(if has_azure_ver { "8.3/1.4" } else { "1.4/9.2" }, clean_url_ok, "must", if clean_url_ok {
        "No embedded credentials, query string, or URL fragment."
    } else if has_azure_ver {
        "Azure OpenAI ?api-version deployment URLs are unsupported (Clause 8.3)."
    } else {
        "Base URL must omit username, password, query (?...), and fragment (#...)."
    }.into());

    let host = parsed.host_str().unwrap_or("");
    let raw_host_slice = effective_url.strip_prefix("https://").or_else(|| effective_url.strip_prefix("http://"))
        .unwrap_or("").split(['/', '?', '#', ':']).next().unwrap_or(host);
    match is_valid_gray_public_host(raw_host_slice) {
        Ok(()) => push("1.2/9.3", true, "must", format!("Valid lowercase public domain '{host}'.")),
        Err(msg) => push("1.2/9.3", false, "must", msg),
    }

    let is_bedrock = input.protocol == GrayProviderProtocol::AwsBedrock
        || host.starts_with("bedrock-runtime.") || host.contains("bedrock-mantle.");
    report.is_bedrock = is_bedrock;
    if is_bedrock {
        let mantle_bad = host.contains("bedrock-mantle");
        if mantle_bad { push("9.1", false, "must", "bedrock-mantle endpoints are not supported by Gray.".into()); }
        if let Some(region) = parse_bedrock_region_from_host(host) {
            let unsupported = region.starts_with("cn-") || region.starts_with("us-gov-");
            push("9.1", !unsupported, "must", if unsupported {
                format!("AWS Bedrock region '{region}' (China/GovCloud) is unsupported.")
            } else {
                format!("Commercial AWS Bedrock region '{region}' detected.")
            });
            if let Some(arn_region) = effective_arn.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .and_then(parse_bedrock_region_from_arn)
            {
                let ok = arn_region == region;
                push("9.1", ok, "must", if ok {
                    format!("Bedrock profile ARN region ({arn_region}) matches endpoint region.")
                } else {
                    format!("Bedrock ARN region '{arn_region}' does not match base URL region '{region}'.")
                });
            }
        } else if !mantle_bad {
            push("9.1", false, "must", "AWS Bedrock address must be https://bedrock-runtime.<region>.amazonaws.com.".into());
        }
        if input.key_starts_with_bedrock_short_term {
            push("3.2", false, "must", concat!(
                "Short-term Bedrock keys (bedrock-api-key-...) expire in <=12h and are refused; ",
                "use a long-term Bedrock API key."
            ).into());
        }
    }

    let auth_ok = if input.protocol.is_section13() || is_bedrock {
        input.auth_header == GrayProviderAuthHeader::AuthorizationBearer
    } else {
        match input.auth_header {
            GrayProviderAuthHeader::AuthorizationBearer => true,
            GrayProviderAuthHeader::AnthropicApiKey => input.protocol == GrayProviderProtocol::AnthropicMessages,
            GrayProviderAuthHeader::GeminiApiKey => input.protocol == GrayProviderProtocol::Gemini,
        }
    };
    push("3.1", auth_ok, "must", if auth_ok {
        format!("Auth header '{}' matches protocol {}.", input.auth_header.header_name(), input.protocol.as_str())
    } else {
        format!("Protocol '{}' requires Authorization: Bearer (or its own protocol header).", input.protocol.as_str())
    });

    if let Some(klen) = input.key_byte_len {
        let key_ok = klen > 0 && klen <= MAX_KEY_BYTES && !input.key_has_control_chars;
        push("3.2", key_ok, "must", if key_ok {
            "Dedicated API key length and character set valid.".into()
        } else {
            format!("API key must be 1..={MAX_KEY_BYTES} bytes with no control characters.")
        });
    }

    let base_path = parsed.path();
    let derived_req = if let Some(custom) = input.custom_model_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let lower = custom.to_ascii_lowercase();
        let bad_seg = custom.split('/').any(|s| s == "." || s == "..")
            || lower.contains("%2e") || lower.contains("%2f")
            || custom.contains('?') || custom.contains('{') || custom.contains('}');
        let base_prefix = base_path.trim_end_matches('/');
        let under_base = base_prefix.is_empty() || custom == base_prefix
            || custom.strip_prefix(base_prefix).is_some_and(|r| r.starts_with('/'));
        let path_ok = custom.starts_with('/') && custom.len() <= MAX_URL_BYTES && !bad_seg && under_base;
        push("1.7/9.4", path_ok, "must", if path_ok {
            format!("Custom request path '{custom}' is valid under base path.")
        } else {
            "Custom model path must start with '/', stay under base URL path, and omit query/placeholders/dot-segments.".into()
        });
        custom.to_string()
    } else {
        let eff_proto = if is_bedrock { GrayProviderProtocol::AwsBedrock } else { input.protocol };
        let p = join_base_and_suffix(base_path, eff_proto.default_suffix());
        push("1.7", true, "must", format!("Default request path: {p}"));
        p
    };
    report.derived_request_path = Some(derived_req);

    if !is_bedrock && https_ok && port_ok {
        let origin = format!("https://{host}");
        report.derived_models_list_url = Some(match input.protocol {
            GrayProviderProtocol::Gemini => format!("{origin}{}?pageSize=1000", join_base_and_suffix(base_path, "/v1beta/models")),
            GrayProviderProtocol::AnthropicMessages => format!("{origin}{}?limit=1000", join_base_and_suffix(base_path, "/v1/models")),
            _ => format!("{origin}{}", join_base_and_suffix(base_path, "/v1/models")),
        });
    }

    report.advisories.extend([
        concat!(
            "Clause 2.4 & 4.3: Ensure both buffered & streamed responses honor ",
            "max_tokens/max_completion_tokens and include usage (stream_options.include_usage: true)."
        ).into(),
        concat!(
            "Clause 9.5: Requests come from Gray's Intel TDX VM & checks from Cloudflare ",
            "(no fixed source IPs; public CA TLS & zero 3xx redirects required)."
        ).into(),
    ]);
    report.ready_to_connect = report.blocking_issues.is_empty();
    report
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayEndpointProbeResult {
    pub url_probed: String,
    pub http_status: u16,
    pub latency_ms: u64,
    pub redirect_free: bool,
    pub models_discovered: usize,
    pub sample_models: Vec<String>,
    pub summary: String,
}

/// Runs an optional read-only live pre-flight probe (`GET` model list, Clause 7.1 + Clause 1.6 no-redirect)
/// against the operator's validated public HTTPS endpoint. Never echoes credentials.
pub async fn probe_gray_provider_endpoint(
    input: &GrayEndpointValidationInput,
    api_key: &str,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<GrayEndpointProbeResult, String> {
    ensure_gray_network_allowed(profile, offline_session_enforced)?;
    let report = validate_gray_provider_endpoint(input);
    if !report.ready_to_connect {
        return Err(format!("Fix Standard v2.9 blocking checks first: {}", report.blocking_issues.join(" | ")));
    }
    let Some(models_url) = report.derived_models_list_url else {
        return Err(concat!(
            "AWS Bedrock uses Converse ARN paths rather than GET /v1/models; ",
            "run the 8-step Joint Test Run in your AWS account."
        ).into());
    };
    let (client, _tor_resolver) = build_gray_http_client(via_tor, tor_socks_proxy)?;
    let mut req = client.get(&models_url).header("accept", "application/json");
    let key = api_key.trim();
    if !key.is_empty() {
        req = match input.auth_header {
            GrayProviderAuthHeader::AuthorizationBearer => req.header("authorization", format!("Bearer {key}")),
            GrayProviderAuthHeader::AnthropicApiKey => req.header("x-api-key", key),
            GrayProviderAuthHeader::GeminiApiKey => req.header("x-goog-api-key", key),
        };
    }
    let started = Instant::now();
    let mut resp = req.send().await.map_err(|e| format!("TLS / connection check failed (Clause 1.3/9.5): {e}"))?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Ok(GrayEndpointProbeResult {
            url_probed: models_url, http_status: status, latency_ms, redirect_free: false,
            models_discovered: 0, sample_models: Vec::new(),
            summary: format!("Failed Clause 1.6: endpoint returned HTTP {status} redirect (Gray follows no 3xx)."),
        });
    }
    let body = IntegrationHttp::read_bounded(&mut resp, MAX_TELEMETRY_BYTES).await
        .map_err(|_| "Model list response exceeded 2 MiB safety cap.".to_string())?;
    let (mut sample_models, mut count) = (Vec::new(), 0usize);
    if (200..300).contains(&status)
        && let Ok(val) = serde_json::from_slice::<Value>(&body)
        && let Some(items) = val.get("data").or_else(|| val.get("models")).and_then(Value::as_array)
    {
        count = items.len();
        sample_models.extend(items.iter().take(12).filter_map(|it| {
            it.get("id").or_else(|| it.get("name")).and_then(Value::as_str).map(str::to_string)
        }));
    }
    let summary = if (200..300).contains(&status) {
        format!("Passed TLS & no-redirect check (HTTP {status} in {latency_ms} ms; {count} models listed).")
    } else if status == 401 || status == 403 {
        format!("TLS & no-redirect OK, but endpoint rejected credential (HTTP {status} — check Clause 3.1 header & key).")
    } else {
        format!("TLS & no-redirect OK, model list returned HTTP {status} (Clause 7.1 is optional; models can be entered by hand).")
    };
    Ok(GrayEndpointProbeResult {
        url_probed: models_url, http_status: status, latency_ms, redirect_free: true,
        models_discovered: count, sample_models, summary,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayMatchedSelfRoute {
    pub model_id: String,
    pub provider_ref: String,
    pub supplier_ref: String,
    pub supplier_label: String,
    pub protocol: String,
    pub verification_status: String,
    pub confidential: bool,
    pub availability: GrayOfferAvailability,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_clients: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated: Option<bool>,
    pub eligible_for_cloak_chat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ineligible_reason: Option<String>,
    pub test_model_pin: String,
    pub test_routing_header: String,
}

fn cloak_chat_offer_ineligible_reason(p: &GrayProviderOffer, client_id: &str) -> Option<String> {
    if p.protocol != "open_ai_chat" {
        return Some(format!("protocol '{}' is not OpenAI Chat (/v1/chat/completions)", p.protocol));
    }
    if p.is_explicitly_unavailable() {
        return Some("offer is explicitly marked available:false".into());
    }
    let now_ms = Utc::now().timestamp_millis().max(0) as u64;
    if p.is_verification_failed_or_expired(now_ms) {
        return Some("offer verification failed or expired".into());
    }
    if !p.accepts_client(client_id) {
        let allowed: Vec<&str> = p.accepted_clients.iter().map(|c| c.id.as_str()).collect();
        return Some(format!(
            "offer restricts accepted_clients to [{}] (excludes '{client_id}')",
            allowed.join(", ")
        ));
    }
    if p.translated == Some(true) {
        return Some("endpoint is translated rather than native".into());
    }
    None
}

/// Finds all live public catalog routes matching a 64-hex `provider_ref` or `supplier_ref`,
/// preserving per-offer availability, accepted client scope, and translation flags.
pub fn find_routes_for_ref(snapshot: &GrayCatalogSnapshot, ref_hex: &str) -> Result<Vec<GrayMatchedSelfRoute>, String> {
    let needle = ref_hex.trim().to_ascii_lowercase();
    if !is_valid_gray_ref_hex(&needle) {
        return Err("Enter a 64-character hex provider_ref or supplier_ref from Gray Console → Models.".into());
    }
    Ok(snapshot.models.iter().flat_map(|m| {
        m.providers.iter().filter(|p| p.id.eq_ignore_ascii_case(&needle) || p.supplier.eq_ignore_ascii_case(&needle)).map(|p| {
            let reason = cloak_chat_offer_ineligible_reason(p, "other-agent");
            GrayMatchedSelfRoute {
                model_id: m.id.clone(),
                provider_ref: p.id.clone(),
                supplier_ref: p.supplier.clone(),
                supplier_label: p.supplier_label.clone(),
                protocol: p.protocol.clone(),
                verification_status: p.verification_status.clone(),
                confidential: p.confidential,
                availability: p.availability,
                accepted_clients: p.accepted_clients.iter().map(|c| c.id.clone()).collect(),
                translated: p.translated,
                eligible_for_cloak_chat: reason.is_none(),
                ineligible_reason: reason,
                test_model_pin: format!("{}@{}", m.id, p.id),
                test_routing_header: format!(r#"x-gray-routing: {{"only":["{}"]}}"#, p.id),
            }
        })
    }).collect())
}

#[derive(Debug, Clone, Copy)]
pub struct GrayChatAdmissionRequest<'a> {
    pub model_id: &'a str,
    pub pin_ref: Option<&'a str>,
    pub client_id: &'a str,
    pub require_confidential: bool,
    pub require_native_endpoint: bool,
    pub required_capabilities: &'a [&'a str],
}

/// Evaluates Gray chat admission strictly per offer (never using model-level capability union
/// and never falling back to unavailable, client-restricted, non-chat, ordinary, or translated
/// routes).
pub fn validate_gray_chat_admission<'a>(
    snapshot: &'a GrayCatalogSnapshot,
    req: &GrayChatAdmissionRequest<'_>,
) -> Result<Vec<&'a GrayProviderOffer>, String> {
    let target = req.model_id.trim();
    let model = snapshot
        .models
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(target))
        .ok_or_else(|| format!("Gray model '{target}' was not found in the catalog."))?;
    if !model.available {
        return Err(format!("Gray model '{target}' is currently unavailable."));
    }
    if model.pricing.is_non_token_only() {
        return Err(format!(
            "Gray model '{target}' uses non-token media pricing ({}) and is not available for chat.",
            model.pricing.display_summary()
        ));
    }
    if !model.output_modalities.is_empty()
        && !model.output_modalities.iter().any(|m| m.eq_ignore_ascii_case("text"))
    {
        return Err(format!("Gray model '{target}' does not support text chat output."));
    }
    let has_chat_proto = model.protocols.iter().any(|p| p == "open_ai_chat")
        || model.endpoints.iter().any(|e| e.protocol == "open_ai_chat")
        || model.providers.iter().any(|p| p.protocol == "open_ai_chat");
    if !has_chat_proto {
        return Err(format!(
            "Gray model '{target}' does not support OpenAI Chat (/v1/chat/completions); available protocols: [{}].",
            model.protocols.join(", ")
        ));
    }
    if req.require_native_endpoint
        && model
            .endpoints
            .iter()
            .find(|e| e.protocol == "open_ai_chat")
            .is_some_and(|e| e.translated == Some(true))
    {
        return Err(format!(
            "Gray model '{target}' OpenAI Chat endpoint is translated rather than native."
        ));
    }
    let pin = req.pin_ref.map(str::trim).filter(|s| !s.is_empty());
    let mut matching_proto = Vec::new();
    for offer in &model.providers {
        if offer.protocol != "open_ai_chat" {
            continue;
        }
        if let Some(p_hex) = pin
            && !offer.id.eq_ignore_ascii_case(p_hex)
            && !offer.supplier.eq_ignore_ascii_case(p_hex)
        {
            continue;
        }
        matching_proto.push(offer);
    }
    if matching_proto.is_empty() {
        return Err(if let Some(p_hex) = pin {
            format!("Pinned Gray route '{p_hex}' offers no OpenAI Chat route for '{target}'.")
        } else {
            format!("Gray model '{target}' has no OpenAI Chat provider offers.")
        });
    }
    let now_ms = Utc::now().timestamp_millis().max(0) as u64;
    let (mut eligible, mut reasons) = (Vec::new(), Vec::new());
    for offer in matching_proto {
        let reject = if offer.is_explicitly_unavailable() {
            Some("is unavailable")
        } else if offer.is_verification_failed_or_expired(now_ms) {
            Some("verification failed or expired")
        } else if !offer.accepts_client(req.client_id) {
            Some("restricts accepted clients")
        } else if req.require_confidential && !offer.confidential {
            Some("is not confidential")
        } else if req.require_native_endpoint && offer.translated == Some(true) {
            Some("is translated")
        } else if !offer.supports_required_capabilities(req.required_capabilities) {
            Some("lacks required capability")
        } else {
            None
        };
        if let Some(why) = reject {
            reasons.push(format!("{} {why}", offer.supplier_label));
        } else {
            eligible.push(offer);
        }
    }
    if eligible.is_empty() {
        return Err(format!(
            "No eligible Gray OpenAI Chat offer for '{target}': {}.",
            reasons.join("; ")
        ));
    }
    Ok(eligible)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayHarnessRecipe {
    pub id: String,
    pub label: String,
    pub snippet: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrayAgentRoutePlan {
    pub route: String,
    pub model_id: String,
    pub cloak_base_url: String,
    pub routing_header_json: String,
    pub allowed_by_posture: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
    pub api_key_configured: bool,
    pub privacy_shield_enabled: bool,
    pub tor_requested: bool,
    pub tor_running: bool,
    pub env_snippet: String,
    pub lane_verify_snippet: String,
    pub recipes: Vec<GrayHarnessRecipe>,
}

#[derive(Debug, Clone)]
pub struct GrayRoutePlanInput<'a> {
    pub door_port: u16,
    pub model_id: Option<&'a str>,
    pub routing: GrayRoutingHeaderConfig,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub via_tor: bool,
    pub tor_running: bool,
    pub privacy_shield_enabled: bool,
    pub api_key_configured: bool,
    pub harness_filter: Option<&'a str>,
}

/// Builds secret-free Cloak Incognito + multi-protocol Gray coding-agent recipes.
pub fn build_gray_agent_route_plan(input: GrayRoutePlanInput<'_>) -> GrayAgentRoutePlan {
    let model = input.model_id.map(str::trim).filter(|m| !m.is_empty() && *m != "cloak-local")
        .unwrap_or(GRAY_DEFAULT_MODEL).to_string();
    let base_url = format!("http://127.0.0.1:{}/v1", input.door_port);
    let routing_json = input.routing.build_header_json()
        .unwrap_or_else(|_| r#"{"mode":"standard","trusted_hosts":true}"#.into());
    let block_reason = if input.offline_session_enforced {
        Some("Offline Session is active — disable Offline Session to reach MegaETH Gray.ai.".into())
    } else if input.profile != SecurityProfile::PrivateCloud {
        Some("MegaETH Gray.ai requires Cloud allowed. Switch Security Profile first.".into())
    } else if input.via_tor && !input.tor_running {
        Some("Tor routing is enabled for MegaETH Gray.ai and Tor is stopped. Start Tor or disable Tor routing.".into())
    } else {
        None
    };

    let env_snippet = format!(
        "export OPENAI_BASE_URL=\"{base_url}\"\nexport OPENAI_API_KEY=\"<Cloak Connected App token>\"\nexport OPENAI_MODEL=\"{model}\""
    );
    let lane_verify_snippet = format!(
        "curl -fsSLO {GRAY_LANE_VERIFY_URL} && node gray-lane-verify-{GRAY_LANE_VERIFY_VERSION}.mjs \
         check <x-receipt-id> --request request.json --response response.bin"
    );
    let recipe = |id: &str, label: &str, snippet: String, note: &str| GrayHarnessRecipe {
        id: id.into(), label: label.into(), snippet, note: note.into(),
    };
    let all_recipes = vec![
        recipe(
            "cloak-incognito", "Any Coding Agent via Cloak Incognito (3-OS)", env_snippet.clone(),
            concat!(
                "Masks secrets on macOS, Windows, and Linux via Cloak Privacy Shield before ",
                "reaching Gray's Intel TDX gateway. Your gray_key_... stays in OS Keychain/Keyring."
            ),
        ),
        recipe(
            "claude-code", "Claude Code (Anthropic Messages on Gray)",
            format!(
                "ANTHROPIC_BASE_URL=\"{GRAY_ANTHROPIC_BASE}\"\n\
                 # Preferred: route via Cloak Incognito ({base_url}) or configure ~/.config/gray/claude-settings.json\n\
                 # Active x-gray-routing header: {routing_json}"
            ),
            "Gray serves Anthropic Messages natively (/v1/messages) with adaptive thinking and trusted-hosts enforcement.",
        ),
        recipe(
            "codex", "Codex CLI (OpenAI Responses / Cloak Door)",
            format!(
                "[model_providers.cloak_gray]\nname = \"Cloak (MegaETH Gray.ai)\"\n\
                 base_url = \"{base_url}\"\nenv_key = \"CLOAK_APP_KEY\"\nwire_api = \"chat\"\n\n\
                 model_provider = \"cloak_gray\"\nmodel = \"{model}\""
            ),
            "Routes Codex through Cloak Privacy Shield & spend guardrails; for direct OpenAI Responses use https://api.gray.ai/v1.",
        ),
        recipe(
            "verify-receipt", "Verify Signed TEE Receipt (gray-lane-verify)", lane_verify_snippet.clone(),
            "Independently verifies x-receipt-id enclave attestation & transit integrity within 30 days (Node 22+).",
        ),
    ];

    let recipes = input.harness_filter.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).map(|f| {
        let hits: Vec<_> = all_recipes.iter()
            .filter(|r| r.id.to_ascii_lowercase().contains(&f) || r.label.to_ascii_lowercase().contains(&f))
            .cloned().collect();
        if hits.is_empty() { all_recipes.clone() } else { hits }
    }).unwrap_or(all_recipes);

    GrayAgentRoutePlan {
        route: "gray".into(), model_id: model, cloak_base_url: base_url, routing_header_json: routing_json,
        allowed_by_posture: block_reason.is_none(), block_reason, api_key_configured: input.api_key_configured,
        privacy_shield_enabled: input.privacy_shield_enabled, tor_requested: input.via_tor,
        tor_running: input.tor_running, env_snippet, lane_verify_snippet, recipes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_gray_catalog_models_and_computes_supplier_price() {
        let catalog = br#"{
          "models": [{
            "id": "deepseek/deepseek-v4.1-flash",
            "available": true,
            "model_checked": true,
            "protocols": ["anthropic_messages", "open_ai_chat"],
            "provider_count": 1,
            "pricing": {
              "input_microusd_per_million": 173250,
              "output_microusd_per_million": 693000,
              "cache_read_microusd_per_million": 3465
            },
            "providers": [{
              "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
              "supplier": "5dc046b960786f2deeca0e2460b27c3e51ff7e7eb6ba8da211c557fc6797d9dd",
              "protocol": "open_ai_chat",
              "confidential": true,
              "capabilities": ["tools", "structured_output", "reasoning"],
              "verification": { "status": "passed", "compatibility": "passed" },
              "pricing": { "input_microusd_per_million": 173250, "output_microusd_per_million": 693000 }
            }]
          }],
          "unavailable": []
        }"#;
        let v1_models = br#"{
          "object": "list",
          "data": [{
            "id": "deepseek/deepseek-v4.1-flash",
            "display_name": "DeepSeek V4.1 Flash",
            "owned_by": "deepseek",
            "context_length": 131072,
            "top_provider": { "context_length": 131072, "max_completion_tokens": 16384 }
          }]
        }"#;
        let incidents = br#"{"incidents":[]}"#;
        let snap = parse_gray_catalog_snapshot(
            Some(catalog),
            Some(v1_models),
            Some(incidents),
            Vec::new(),
            None,
            "2026-12-16T20:00:00Z".into(),
        );
        assert_eq!(snap.models.len(), 1);
        let m = &snap.models[0];
        assert_eq!(m.display_name, "DeepSeek V4.1 Flash");
        assert_eq!(m.context_length, Some(131_072));
        assert_eq!(m.providers[0].supplier_label, "Provider 5dc046b9");
        assert_eq!(max_supplier_microusd_per_million(1_050_000), 1_000_000);

        let found = find_routes_for_ref(
            &snap,
            "5dc046b960786f2deeca0e2460b27c3e51ff7e7eb6ba8da211c557fc6797d9dd",
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .test_model_pin
                .contains("deepseek/deepseek-v4.1-flash@aaaa")
        );
    }

    #[test]
    fn routing_header_validates_64_hex_refs_and_emits_trusted_hosts() {
        let mut cfg = GrayRoutingHeaderConfig {
            mode: GrayRoutingMode::Autonomous,
            trusted_hosts: true,
            exclude_relay_changes: true,
            allow_fallbacks: false,
            session_affinity: false,
            only_refs: vec![
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            ],
            max_input_microusd_per_million: Some(2_000_000),
            max_output_microusd_per_million: None,
        };
        let encoded = cfg.build_header_json().unwrap();
        let val: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(val["mode"], "autonomous");
        assert_eq!(val["trusted_hosts"], true);
        assert_eq!(val["relay_changes"], "exclude");
        assert_eq!(val["allow_fallbacks"], false);
        assert_eq!(val["affinity"], "off");
        assert_eq!(val["max_price"]["input_microusd_per_million"], 2_000_000);

        cfg.only_refs = vec!["not-hex".into()];
        assert!(cfg.build_header_json().is_err());
    }

    #[test]
    fn standard_v2_9_validator_enforces_host_port_bedrock_and_section13_rules() {
        let ok = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
            base_url: "https://inference.example.org/v1".into(),
            protocol: GrayProviderProtocol::OpenAiChat,
            auth_header: GrayProviderAuthHeader::AuthorizationBearer,
            key_byte_len: Some(48),
            ..Default::default()
        });
        assert!(ok.ready_to_connect, "{:?}", ok.blocking_issues);
        assert_eq!(
            ok.derived_request_path.as_deref(),
            Some("/v1/chat/completions")
        );
        assert_eq!(
            ok.derived_models_list_url.as_deref(),
            Some("https://inference.example.org/v1/models")
        );

        let bad_ip_port = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
            base_url: "http://192.0.2.1:8443/v1?api-version=2024".into(),
            protocol: GrayProviderProtocol::OpenAiChat,
            auth_header: GrayProviderAuthHeader::AuthorizationBearer,
            ..Default::default()
        });
        assert!(!bad_ip_port.ready_to_connect);
        assert!(bad_ip_port.blocking_issues.len() >= 4);

        let bad_bedrock = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
            base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".into(),
            protocol: GrayProviderProtocol::AwsBedrock,
            auth_header: GrayProviderAuthHeader::AuthorizationBearer,
            bedrock_profile_arn: Some(
                "arn:aws:bedrock:eu-west-1:123456789012:application-inference-profile/abc".into(),
            ),
            key_starts_with_bedrock_short_term: true,
            ..Default::default()
        });
        assert!(!bad_bedrock.ready_to_connect);
        assert!(bad_bedrock.is_bedrock);

        let bad_video_header = validate_gray_provider_endpoint(&GrayEndpointValidationInput {
            base_url: "https://video.example.org".into(),
            protocol: GrayProviderProtocol::Videos,
            auth_header: GrayProviderAuthHeader::AnthropicApiKey,
            ..Default::default()
        });
        assert!(!bad_video_header.ready_to_connect);
        assert!(contains_gray_secret("gray_key_secret123"));
        assert!(contains_gray_secret("GSC-1234-5678-9012"));
        assert!(contains_gray_secret("bedrock-api-key-abc"));
    }

    #[test]
    fn route_plan_blocks_offline_local_and_stopped_tor() {
        let local_plan = build_gray_agent_route_plan(GrayRoutePlanInput {
            door_port: 8742,
            model_id: None,
            routing: GrayRoutingHeaderConfig::default(),
            profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false,
            via_tor: false,
            tor_running: false,
            privacy_shield_enabled: true,
            api_key_configured: true,
            harness_filter: None,
        });
        assert!(!local_plan.allowed_by_posture);
        assert_eq!(local_plan.model_id, GRAY_DEFAULT_MODEL);
        assert!(!local_plan.env_snippet.contains("gray_key_"));

        let tor_plan = build_gray_agent_route_plan(GrayRoutePlanInput {
            door_port: 8742,
            model_id: Some("anthropic/claude-sonnet-5.5"),
            routing: GrayRoutingHeaderConfig::default(),
            profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            via_tor: true,
            tor_running: false,
            privacy_shield_enabled: true,
            api_key_configured: true,
            harness_filter: Some("verify"),
        });
        assert!(!tor_plan.allowed_by_posture);
        assert_eq!(tor_plan.recipes.len(), 1);
        assert_eq!(tor_plan.recipes[0].id, "verify-receipt");
    }
}
