//! Unified Cloud Usage Accounting, Venice DIEM & Rate Limits, Pre-Send Cloud Cost
//! Estimates, Funds Activity Analytics/Exports, and Tray Credit Glance (macOS 0.7.0 parity).
use std::collections::BTreeMap; use chrono::{DateTime, Duration, Utc}; use serde::{Deserialize, Serialize}; use serde_json::{Value, json}; use crate::security_profile::DoorRoute;
use crate::spend_guard::{
    SpendCostSource, SpendFundingKind, SpendReceipt, SpendReceiptStatus, format_micro_usd,
};
/// How a cloud turn was funded: directly from a self-custodial wallet or from a
/// provider account/API-key credit bucket (e.g. Venice DIEM / USD / bundled credits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum CloudFundingKind { WalletPayment, AccountCredit, }
impl CloudFundingKind {
    fn as_str(self) -> &'static str { match self { Self::WalletPayment => "wallet_payment", Self::AccountCredit => "account_credit", } } }
/// Provenance of a cloud turn's cost figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum CloudCostSource { Reported, Estimated, Unknown, }
impl CloudCostSource {
    fn as_str(self) -> &'static str { match self { Self::Reported => "reported", Self::Estimated => "estimated", Self::Unknown => "unknown", } } }
/// Settlement certainty of a cloud turn's usage accounting.
/// Never fabricates `0` when cost was omitted or stream was interrupted (`Unresolved`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum CloudUsageStatus { Settled, Estimated, Unresolved, Released, Failed, }
impl CloudUsageStatus {
    fn as_str(self) -> &'static str { match self { Self::Settled => "settled", Self::Estimated => "estimated", Self::Unresolved => "unresolved", Self::Released => "released", Self::Failed => "failed", } } }
fn sum_opt_u64(a: Option<u64>, b: Option<u64>) -> Option<u64> { match (a, b) { (Some(x), Some(y)) => Some(x.saturating_add(y)), (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None, } }
fn funding_for(paid_with_key: bool) -> CloudFundingKind { if paid_with_key { CloudFundingKind::AccountCredit } else { CloudFundingKind::WalletPayment } }
/// Normalized per-turn token counts preserving cached prompt & reasoning tokens without double counting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct NormalizedTokenUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cached_prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub total_tokens: Option<u64>, #[serde(default = "default_true")] pub cached_included_in_prompt: bool,
    #[serde(default = "default_true")] pub reasoning_included_in_completion: bool, }
fn default_true() -> bool { true }
impl NormalizedTokenUsage {
    pub fn from_usage_value(u: &Value) -> Option<Self> { let prompt_tokens = u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(Value::as_u64);
        let completion_tokens = u.get("completion_tokens").or_else(|| u.get("output_tokens")).and_then(Value::as_u64);
        let cached_included_in_prompt = u.get("cache_read_input_tokens").is_none();
        let raw_cached = u
            .pointer("/prompt_tokens_details/cached_tokens")
            .or_else(|| u.get("cache_read_input_tokens"))
            .or_else(|| u.get("input_cache_read"))
            .and_then(Value::as_u64);
        let cached_prompt_tokens = match (cached_included_in_prompt, prompt_tokens, raw_cached) {
            (true, Some(prompt), Some(cached)) => Some(cached.min(prompt)),
            (_, _, other) => other,
        };
        let cache_write_tokens = u.get("cache_creation_input_tokens").or_else(|| u.pointer("/prompt_tokens_details/cache_write_tokens")).and_then(Value::as_u64);
        let reasoning_tokens = u.pointer("/completion_tokens_details/reasoning_tokens").or_else(|| u.get("reasoning_tokens")).and_then(Value::as_u64);
        let total_tokens = u.get("total_tokens").and_then(Value::as_u64).or_else(|| sum_opt_u64(prompt_tokens, completion_tokens));
        (prompt_tokens.is_some() || completion_tokens.is_some() || total_tokens.is_some()).then_some(Self {
            prompt_tokens,
            completion_tokens,
            cached_prompt_tokens,
            cache_write_tokens,
            reasoning_tokens,
            total_tokens,
            cached_included_in_prompt,
            reasoning_included_in_completion: true,
        }) }
    pub fn uncached_prompt_tokens(&self) -> u64 { let p = self.prompt_tokens.unwrap_or(0);
        if self.cached_included_in_prompt { p.saturating_sub(self.cached_prompt_tokens.unwrap_or(0)) } else { p } }
    pub fn cache_hit_percent(&self) -> Option<u8> { let cached = self.cached_prompt_tokens.filter(|&c| c > 0)?; let denom = if self.cached_included_in_prompt {
            self.prompt_tokens.unwrap_or(0).max(cached) } else { self.prompt_tokens.unwrap_or(0).saturating_add(cached).saturating_add(self.cache_write_tokens.unwrap_or(0)) };
        (denom > 0).then(|| ((cached.saturating_mul(100)) / denom).min(100) as u8) } }
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ModelPricingSpec { pub input_usd_per_mtok: Option<f64>,
    pub output_usd_per_mtok: Option<f64>, pub cached_input_usd_per_mtok: Option<f64>, }
pub trait UsageAccountant: Send + Sync {
    fn normalize_usage(&self, response_json: Option<&Value>, stream_usage: Option<&NormalizedTokenUsage>, pricing: Option<&ModelPricingSpec>, interrupted: bool,
    ) -> CloudUsageReceipt; }
/// Extracts an explicitly reported finite non-negative USD cost in micro-USD.
/// Returns `None` when omitted or `null` so missing `usage.cost` is never mistaken for `$0`.
pub fn extract_reported_cost_micro_usd(root: &Value) -> Option<u64> {
    const POINTERS: &[&str] = &[
        "/usage/cost",
        "/message/usage/cost",
        "/response/usage/cost",
        "/cost/usd",
        "/cost",
    ];
    let usd = POINTERS
        .iter()
        .find_map(|ptr| json_f64(root.pointer(ptr)))
        .filter(|&n| n.is_finite() && n >= 0.0)?;
    let scaled = (usd * 1_000_000.0).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    format!("{scaled:.0}").parse::<u64>().ok()
}

pub struct StandardUsageAccountant { pub funding_kind: CloudFundingKind, pub rail_label: String, pub metering_delay_warning: bool, }
impl UsageAccountant for StandardUsageAccountant {
    fn normalize_usage(
        &self,
        response_json: Option<&Value>,
        stream_usage: Option<&NormalizedTokenUsage>,
        pricing: Option<&ModelPricingSpec>,
        interrupted: bool,
    ) -> CloudUsageReceipt {
        let usage = stream_usage
            .cloned()
            .or_else(|| {
                response_json
                    .and_then(|v| v.get("usage"))
                    .and_then(NormalizedTokenUsage::from_usage_value)
            })
            .unwrap_or_default();
        let req_id = response_json.and_then(|v| v.get("id")).and_then(Value::as_str).map(str::to_string);
        let reported_usd = response_json.and_then(extract_reported_cost_micro_usd);
        if interrupted { let mut r = CloudUsageReceipt::unresolved(self.funding_kind, self.rail_label.clone(),
                "Stopped or interrupted before completion — provider cost pending/unresolved.", usage.prompt_tokens, usage.completion_tokens);
            r.cached_input_tokens = usage.cached_prompt_tokens; r.reasoning_tokens = usage.reasoning_tokens; r.upstream_request_id = req_id; r.cancellation_confirmed = Some(false);
            r.metering_delay_warning = self.metering_delay_warning; return r; } let (cost_source, status, compute) = if let Some(micro) = reported_usd {
            (CloudCostSource::Reported, CloudUsageStatus::Settled, Some(micro)) } else if let Some(p) = pricing
            && let (Some(in_r), Some(out_r)) = (p.input_usd_per_mtok, p.output_usd_per_mtok) && (usage.prompt_tokens.unwrap_or(0) > 0 || usage.completion_tokens.unwrap_or(0) > 0) {
            let cached_rate = p.cached_input_usd_per_mtok.unwrap_or(in_r); let micro = (usage.uncached_prompt_tokens() as f64 * in_r
                + usage.cached_prompt_tokens.unwrap_or(0) as f64 * cached_rate + usage.completion_tokens.unwrap_or(0) as f64 * out_r).ceil().max(1.0) as u64;
            (CloudCostSource::Estimated, CloudUsageStatus::Estimated, Some(micro)) } else { (CloudCostSource::Unknown, CloudUsageStatus::Unresolved, None) }; CloudUsageReceipt {
            funding_kind: self.funding_kind, cost_source, status, prompt_tokens: usage.prompt_tokens, completion_tokens: usage.completion_tokens, total_tokens: usage.total_tokens,
            cached_input_tokens: usage.cached_prompt_tokens, reasoning_tokens: usage.reasoning_tokens, compute_value_micro_usd: compute, diem_credits_micro_usd: None,
            usd_credits_micro_usd: (self.funding_kind == CloudFundingKind::AccountCredit).then_some(compute).flatten(),
            eth_spent_gwei: None, rail_label: Some(self.rail_label.clone()),
            note: (status == CloudUsageStatus::Unresolved).then(|| "Provider omitted cost/pricing for this turn.".into()),
            upstream_request_id: req_id, cancellation_confirmed: None, metering_delay_warning: self.metering_delay_warning, } } }
/// Normalized per-turn cloud usage & cost receipt shared across Native Chat,
/// Connected Apps, Funds Activity analytics, and tamper-evident receipt bundles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudUsageReceipt { pub funding_kind: CloudFundingKind,
    pub cost_source: CloudCostSource, pub status: CloudUsageStatus, #[serde(default, skip_serializing_if = "Option::is_none")] pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub completion_tokens: Option<u64>, #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>, #[serde(default, skip_serializing_if = "Option::is_none")] pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "computeValueMicroUSD", alias = "computeValueMicroUsd")] pub compute_value_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")] pub diem_credits_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "usdCreditsMicroUSD", alias = "usdCreditsMicroUsd")] pub usd_credits_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub eth_spent_gwei: Option<u64>, #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_label: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub note: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_request_id: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub cancellation_confirmed: Option<bool>, #[serde(default)]
    pub metering_delay_warning: bool, }
impl CloudUsageReceipt {
    /// Builds a usage receipt from Venice completion `cost: { usd, diem }` and token counts.
    /// Never fabricates `$0` when Venice omits cost or stream ended early.
    pub fn from_venice_turn(paid_with_key: bool, prompt_tokens: Option<u64>, completion_tokens: Option<u64>, cost_usd: Option<f64>, cost_diem: Option<f64>, interrupted: bool,
    ) -> Self { let to_micro = |v: Option<f64>| v.filter(|n| n.is_finite() && *n >= 0.0).map(|n| (n * 1_000_000.0).round() as u64);
        let (usd_micro, diem_micro) = (to_micro(cost_usd), to_micro(cost_diem)); let has_reported = !interrupted && (usd_micro.is_some() || diem_micro.is_some());
        let rail = match (paid_with_key, diem_micro.is_some_and(|d| d > 0)) { (true, true) => "Venice DIEM", (true, false) => "Venice API Key", (false, _) => "Venice Base USDC", };
        Self { funding_kind: funding_for(paid_with_key), cost_source: if has_reported { CloudCostSource::Reported } else { CloudCostSource::Unknown },
            status: if has_reported { CloudUsageStatus::Settled } else { CloudUsageStatus::Unresolved }, prompt_tokens, completion_tokens,
            total_tokens: sum_opt_u64(prompt_tokens, completion_tokens), cached_input_tokens: None, reasoning_tokens: None,
            compute_value_micro_usd: has_reported.then(|| sum_opt_u64(usd_micro, diem_micro)).flatten(), diem_credits_micro_usd: has_reported.then_some(diem_micro).flatten(),
            usd_credits_micro_usd: (has_reported && paid_with_key).then_some(usd_micro).flatten(), eth_spent_gwei: None, rail_label: Some(rail.into()), note: if interrupted {
                Some("Stopped early — provider cost unresolved.".into()) } else if !has_reported { Some("Provider omitted cost for this turn.".into()) } else { None },
            upstream_request_id: None, cancellation_confirmed: interrupted.then_some(false), metering_delay_warning: false, } }
    /// Builds an unresolved usage receipt when cost could not be observed (never fakes `$0`).
    pub fn unresolved(funding_kind: CloudFundingKind, rail_label: impl Into<String>, note: impl Into<String>, prompt_tokens: Option<u64>, completion_tokens: Option<u64>,) -> Self {
        Self { funding_kind, cost_source: CloudCostSource::Unknown, status: CloudUsageStatus::Unresolved, prompt_tokens, completion_tokens,
            total_tokens: sum_opt_u64(prompt_tokens, completion_tokens), cached_input_tokens: None, reasoning_tokens: None, compute_value_micro_usd: None,
            diem_credits_micro_usd: None, usd_credits_micro_usd: None, eth_spent_gwei: None, rail_label: Some(rail_label.into()), note: Some(note.into()),
            upstream_request_id: None, cancellation_confirmed: None, metering_delay_warning: false, } }
    /// Compact single-line badge label for chat turns, thread pill, or Quick Bar.
    pub fn short_label(&self) -> String { if let Some(diem) = self.diem_credits_micro_usd.filter(|&d| d > 0) { format!("{} DIEM", format_micro_usd(diem))
        } else if let Some(gwei) = self.eth_spent_gwei.filter(|&g| g > 0) { format!("{:.6} ETH", gwei as f64 / 1_000_000_000.0)
        } else if let Some(micro) = self.compute_value_micro_usd { format_micro_usd(micro) } else { "cost unknown".into() } } }
// Venice DIEM Credits & Per-Model Rate Limits (`GET /api_keys/rate_limits`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceModelRateLimit {
    pub api_model_id: String,
    pub rpm: Option<u64>,
    pub rpd: Option<u64>,
    pub tpm: Option<u64>,
    pub tpd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
}
/// Decoded Venice API-key DIEM/USD/bundled credits and rate limits.
/// Strictly separate from on-chain Base USDC wallet balances (`totalSpendableMicroUSD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub struct VeniceAccountStatus { pub access_permitted: bool,
    pub usd_balance: Option<f64>, pub diem_balance: Option<f64>, pub bundled_credits: Option<f64>, pub next_epoch_begins: Option<String>, pub key_expiration: Option<String>,
    #[serde(default)] pub rate_limits: Vec<VeniceModelRateLimit>, pub via_tor: bool, pub fetched_at: Option<DateTime<Utc>>, }
fn json_f64(v: Option<&Value>) -> Option<f64> { match v { Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()), _ => None, } }
fn json_u64(v: Option<&Value>) -> Option<u64> { match v { Some(Value::Number(n)) => n.as_u64(), Some(Value::String(s)) => s.trim().parse::<u64>().ok(), _ => None, } }
impl VeniceAccountStatus {
    /// Decodes the JSON body of `GET https://api.venice.ai/api/v1/api_keys/rate_limits`.
    pub fn parse_rate_limits_body(body: &[u8], via_tor: bool) -> Option<Self> { let root: Value = serde_json::from_slice(body).ok()?; let data = root.get("data").unwrap_or(&root);
        let balances = data.get("balances"); let rate_limits = data.get("rateLimits").and_then(Value::as_array).map(|items| { items.iter().filter_map(|item| {
                        let api_model_id = item.get("apiModelId")?.as_str()?.to_string(); let (mut rpm, mut rpd, mut tpm, mut tpd) = (None, None, None, None);
                        for lim in item.get("rateLimits").and_then(Value::as_array).into_iter().flatten() { let amt = json_u64(lim.get("amount"));
                            match lim.get("type").and_then(Value::as_str).unwrap_or("").to_ascii_uppercase().as_str() { "RPM" => rpm = amt, "RPD" => rpd = amt, "TPM" => tpm = amt,
                                "TPD" => tpd = amt, _ => {} } }
                        let tier = item
                            .get("tier")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        Some(VeniceModelRateLimit {
                            api_model_id,
                            rpm,
                            rpd,
                            tpm,
                            tpd,
                            tier,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            access_permitted: data.get("accessPermitted").and_then(Value::as_bool).unwrap_or(true), usd_balance: json_f64(balances.and_then(|b| b.get("USD"))),
            diem_balance: json_f64(balances.and_then(|b| b.get("DIEM"))), bundled_credits: json_f64(balances.and_then(|b| b.get("BUNDLED_CREDITS"))),
            next_epoch_begins: data.get("nextEpochBegins").and_then(Value::as_str).map(str::to_string),
            key_expiration: data.get("keyExpiration").and_then(Value::as_str).map(str::to_string), rate_limits, via_tor, fetched_at: Some(Utc::now()), }) }
    pub fn rate_limit_for_model(&self, model_id: &str) -> Option<&VeniceModelRateLimit> { self.rate_limits.iter().find(|r| r.api_model_id.eq_ignore_ascii_case(model_id)) } }
// Zero-Network Pre-Send Cloud Cost Estimate (`CloudCostEstimate`)
/// Zero-network pre-send cloud cost estimate displayed in Review Cloud Request
/// and optional composer preview. Strictly excluded from review fingerprint!
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudCostEstimate { pub route: DoorRoute, pub model: String,
    pub approx_input_tokens: u64, pub typical_reply_min_tokens: u64, pub typical_reply_max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "lowMicroUSD", alias = "lowMicroUsd")] pub low_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "highMicroUSD", alias = "highMicroUsd")] pub high_micro_usd: Option<u64>, pub funding_source_label: String,
    pub available_capacity_note: Option<String>, pub is_capacity_warning: bool, pub display_range: String, }
/// Exact macOS heuristic: `sum(max(1, (chars + 3) / 4) + 4)` across message texts.
pub fn estimate_approx_tokens<S: AsRef<str>>(messages: &[S]) -> u64 { messages.iter()
        .map(|m| (m.as_ref().chars().count() as u64).saturating_add(3).div_ceil(4).max(1).saturating_add(4)).sum() }
/// Computes a zero-network pre-send cost estimate using typical reply range `250..=1_000` tokens.
#[allow(clippy::too_many_arguments)] pub fn estimate_cloud_cost<S: AsRef<str>>(route: DoorRoute, model: &str, messages: &[S], input_usd_per_mtok: Option<f64>,
    output_usd_per_mtok: Option<f64>, funding_source_label: impl Into<String>, available_capacity_note: Option<String>, is_capacity_warning: bool,) -> CloudCostEstimate {
    const MIN_REPLY: u64 = 250; const MAX_REPLY: u64 = 1_000; let approx_input_tokens = estimate_approx_tokens(messages);
    let (low_micro_usd, high_micro_usd, display_range) = if let (Some(in_p), Some(out_p)) = (input_usd_per_mtok, output_usd_per_mtok) && in_p.is_finite() && out_p.is_finite()
        && in_p >= 0.0 && out_p >= 0.0 { let in_micro = (approx_input_tokens as f64) * in_p; let low = (in_micro + (MIN_REPLY as f64) * out_p).round().max(1.0) as u64;
        let high = (in_micro + (MAX_REPLY as f64) * out_p).round().max(low as f64) as u64;
        (Some(low), Some(high), format!("Est. {} – {}", format_micro_usd(low), format_micro_usd(high))) } else {
        (None, None, format!("~{approx_input_tokens} input tok (live price unavailable)")) }; CloudCostEstimate { route, model: model.to_string(), approx_input_tokens,
        typical_reply_min_tokens: MIN_REPLY, typical_reply_max_tokens: MAX_REPLY, low_micro_usd, high_micro_usd, funding_source_label: funding_source_label.into(),
        available_capacity_note, is_capacity_warning, display_range, } }
// Unified Funds Activity Analytics & Formula-Safe 15-Column CSV / JSON Exports
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub enum ActivityRangeFilter { Today, SevenDays, #[default]
    ThirtyDays, All, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudActivityEvent { pub id: String, pub timestamp: DateTime<Utc>,
    /// `"chat"` (Native Chat) or `"app"` (Connected App via Door).
    pub source: String, pub app_name: String, pub provider: String, pub model: String, pub funding_kind: CloudFundingKind, pub cost_source: CloudCostSource,
    pub status: CloudUsageStatus, pub prompt_tokens: Option<u64>, pub completion_tokens: Option<u64>, #[serde(rename = "computeValueMicroUSD", alias = "computeValueMicroUsd")]
    pub compute_value_micro_usd: Option<u64>, #[serde(rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")] pub diem_credits_micro_usd: Option<u64>,
    #[serde(rename = "usdCreditsMicroUSD", alias = "usdCreditsMicroUsd")] pub usd_credits_micro_usd: Option<u64>, pub eth_spent_gwei: Option<u64>, pub rail_label: String,
    pub note: Option<String>, }
impl CloudActivityEvent {
    pub fn from_spend_receipt(receipt: &SpendReceipt) -> Self { Self::from_spend_receipt_with_app_name(receipt, None) }
    pub fn from_spend_receipt_with_app_name(receipt: &SpendReceipt, app_name: Option<&str>) -> Self {
        let funding_kind = match receipt.effective_funding_kind() {
            SpendFundingKind::WalletPayment => CloudFundingKind::WalletPayment,
            SpendFundingKind::AccountCredit => CloudFundingKind::AccountCredit,
        };
        let explicit_source = receipt.cost_source.map(|src| match src {
            SpendCostSource::Reported => CloudCostSource::Reported,
            SpendCostSource::Estimated => CloudCostSource::Estimated,
            SpendCostSource::Unknown => CloudCostSource::Unknown,
        });
        let (status, cost_source, amount) = match receipt.status {
            SpendReceiptStatus::Settled => {
                let src = explicit_source.unwrap_or(if receipt.actual_charge_micro_usd.is_some() {
                    CloudCostSource::Reported
                } else {
                    CloudCostSource::Estimated
                });
                let st = match src {
                    CloudCostSource::Unknown => CloudUsageStatus::Unresolved,
                    CloudCostSource::Estimated => CloudUsageStatus::Estimated,
                    CloudCostSource::Reported => CloudUsageStatus::Settled,
                };
                let amt = if st == CloudUsageStatus::Unresolved {
                    None
                } else {
                    receipt
                        .actual_charge_micro_usd
                        .or(Some(receipt.authorized_max_micro_usd))
                };
                (st, src, amt)
            }
            SpendReceiptStatus::Reserved => (
                CloudUsageStatus::Estimated,
                explicit_source.unwrap_or(CloudCostSource::Estimated),
                Some(receipt.authorized_max_micro_usd),
            ),
            SpendReceiptStatus::Ambiguous => (
                CloudUsageStatus::Unresolved,
                explicit_source.unwrap_or(CloudCostSource::Unknown),
                receipt.actual_charge_micro_usd,
            ),
            SpendReceiptStatus::Released => {
                (CloudUsageStatus::Released, CloudCostSource::Reported, Some(0))
            }
            SpendReceiptStatus::Failed => {
                (CloudUsageStatus::Failed, CloudCostSource::Reported, Some(0))
            }
        };
        let source = if receipt.app_id.is_some() { "app" } else { "chat" }.to_string();
        if let Some(payment) = &receipt.boundless {
            let net = payment.net_cost(receipt.authorized_max_micro_usd);
            let refund_pending = payment.refund_pending();
            let unresolved = (status == CloudUsageStatus::Settled && net.is_none()) || refund_pending;
            let refund_note = if let Some(ref rep) = payment.reported_refund
                && payment.refund.is_some()
            {
                Some(format!(
                    "Refund verified (−{})",
                    format_micro_usd(rep.amount_micro_usd)
                ))
            } else if refund_pending
                && let Some(ref rep) = payment.reported_refund
            {
                Some(format!(
                    "Refund pending ({})",
                    format_micro_usd(rep.amount_micro_usd)
                ))
            } else if payment.needs_manual_tx && payment.debit.is_none() {
                Some("Payment check needed".into())
            } else {
                receipt.usage_detail_summary()
            };
            return Self {
                id: receipt.id.to_string(),
                timestamp: receipt.timestamp,
                source,
                app_name: app_name
                    .unwrap_or(if receipt.app_id.is_some() { "Connected app" } else { "Chat" })
                    .into(),
                provider: receipt.provider.clone(),
                model: payment.model.clone(),
                funding_kind,
                cost_source: if unresolved { CloudCostSource::Unknown } else { cost_source },
                status: if unresolved { CloudUsageStatus::Unresolved } else { status },
                prompt_tokens: None,
                completion_tokens: None,
                compute_value_micro_usd: if unresolved {
                    None
                } else if status == CloudUsageStatus::Settled {
                    net
                } else {
                    amount
                },
                diem_credits_micro_usd: receipt.diem_credits_micro_usd,
                usd_credits_micro_usd: receipt.usd_credits_micro_usd,
                eth_spent_gwei: None,
                rail_label: "Boundless · Base".into(),
                note: refund_note,
            };
        }
        let is_eth = receipt.provider.eq_ignore_ascii_case("zkapi");
        let note = receipt.usage_detail_summary().or_else(|| {
            (!receipt.leaves_this_device.trim().is_empty()).then(|| receipt.leaves_this_device.clone())
        });
        Self {
            id: receipt.id.to_string(),
            timestamp: receipt.timestamp,
            source,
            app_name: app_name
                .map(str::to_string)
                .or_else(|| receipt.app_id.map(|id| id.to_string()))
                .unwrap_or_else(|| "Cloak".into()),
            provider: receipt.provider.clone(),
            model: if receipt.service.trim().is_empty() {
                "auto".into()
            } else {
                receipt.service.clone()
            },
            funding_kind,
            cost_source,
            status,
            prompt_tokens: None,
            completion_tokens: None,
            compute_value_micro_usd: (!is_eth).then_some(amount).flatten(),
            diem_credits_micro_usd: receipt.diem_credits_micro_usd,
            usd_credits_micro_usd: receipt.usd_credits_micro_usd,
            eth_spent_gwei: None,
            rail_label: receipt.rail_label(),
            note,
        }
    } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct ProviderSpendBreakdown { pub provider: String, pub turn_count: usize,
    #[serde(rename = "totalMicroUSD", alias = "totalMicroUsd")] pub total_micro_usd: u64, pub eth_spent_gwei: u64, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudSpendAnalytics { pub range: ActivityRangeFilter,
    pub provider_filter: Option<String>, #[serde(rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")] pub diem_credits_micro_usd: u64,
    #[serde(rename = "accountCreditsMicroUSD", alias = "accountCreditsMicroUsd")] pub account_credits_micro_usd: u64,
    #[serde(rename = "walletStablecoinsMicroUSD", alias = "walletStablecoinsMicroUsd")] pub wallet_stablecoins_micro_usd: u64, pub zkapi_eth_gwei: u64, pub total_turns: usize,
    pub unresolved_turns: usize, pub provider_breakdown: Vec<ProviderSpendBreakdown>, pub recent_events: Vec<CloudActivityEvent>, }
pub fn build_cloud_spend_analytics(events: &[CloudActivityEvent], range: ActivityRangeFilter, provider_filter: Option<&str>, now: DateTime<Utc>,) -> CloudSpendAnalytics {
    let cutoff = match range { ActivityRangeFilter::Today => Some(now - Duration::hours(24)), ActivityRangeFilter::SevenDays => Some(now - Duration::days(7)),
        ActivityRangeFilter::ThirtyDays => Some(now - Duration::days(30)), ActivityRangeFilter::All => None, }; let filter_norm = provider_filter.map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")).map(str::to_ascii_lowercase); let mut filtered: Vec<CloudActivityEvent> = events.iter()
        .filter(|e| cutoff.is_none_or(|c| e.timestamp >= c)).filter(|e| filter_norm.as_deref().is_none_or(|p| e.provider.to_ascii_lowercase() == p)).cloned().collect();
    filtered.sort_by_key(|e| std::cmp::Reverse(e.timestamp)); let (mut diem_tot, mut acct_tot, mut wallet_tot, mut eth_tot, mut unresolved) = (0u64, 0u64, 0u64, 0u64, 0usize);
    let mut by_provider: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new(); for ev in &filtered {
        if matches!(ev.status, CloudUsageStatus::Released | CloudUsageStatus::Failed) { continue; }
        if ev.status == CloudUsageStatus::Unresolved { unresolved += 1; }
        let (diem, usd_cred, compute, eth) = (ev.diem_credits_micro_usd.unwrap_or(0), ev.usd_credits_micro_usd.unwrap_or(0), ev.compute_value_micro_usd.unwrap_or(0),
            ev.eth_spent_gwei.unwrap_or(0),); diem_tot = diem_tot.saturating_add(diem); eth_tot = eth_tot.saturating_add(eth); match ev.funding_kind {
            CloudFundingKind::AccountCredit => { acct_tot = acct_tot.saturating_add(if usd_cred > 0 { usd_cred } else { compute.saturating_sub(diem) }); }
            CloudFundingKind::WalletPayment => wallet_tot = wallet_tot.saturating_add(compute), } let entry = by_provider.entry(ev.provider.clone()).or_insert((0, 0, 0));
        entry.0 += 1; entry.1 = entry.1.saturating_add(compute); entry.2 = entry.2.saturating_add(eth); } let mut provider_breakdown: Vec<ProviderSpendBreakdown> = by_provider
        .into_iter().map(|(provider, (turn_count, total_micro_usd, eth_spent_gwei))| ProviderSpendBreakdown { provider, turn_count, total_micro_usd, eth_spent_gwei, }).collect();
    provider_breakdown.sort_by_key(|p| std::cmp::Reverse(p.total_micro_usd)); let total_turns = filtered.len(); filtered.truncate(60); CloudSpendAnalytics { range,
        provider_filter: filter_norm, diem_credits_micro_usd: diem_tot, account_credits_micro_usd: acct_tot, wallet_stablecoins_micro_usd: wallet_tot, zkapi_eth_gwei: eth_tot,
        total_turns, unresolved_turns: unresolved, provider_breakdown, recent_events: filtered, } }
/// Neutralizes CSV spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`)
/// and RFC 4180 quotes cells containing commas, quotes, or newlines.
pub fn csv_formula_safe(raw: &str) -> String { let dangerous = raw.trim_start_matches(' ').chars().next().is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let safe = if dangerous { format!("'{raw}") } else { raw.to_string() }; if safe.contains([',', '"', '\n', '\r']) { format!("\"{}\"", safe.replace('"', "\"\"")) } else { safe }
}
/// 15-column RFC 4180 CSV export matching macOS 0.7.0 Funds Activity (zero prompts or keys).
pub fn format_cloud_activity_csv(events: &[CloudActivityEvent]) -> String { let mut lines = Vec::with_capacity(events.len() + 1);
    lines.push("timestamp,source,app_name,provider,model,funding_kind,cost_source,status,prompt_tokens,completion_tokens,compute_value_micro_usd,diem_credits_micro_usd,usd_credits_micro_usd,eth_spent_gwei,rail_label".to_string());
    let opt = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_default(); for ev in events { lines.push([csv_formula_safe(&ev.timestamp.to_rfc3339()),
            csv_formula_safe(&ev.source), csv_formula_safe(&ev.app_name), csv_formula_safe(&ev.provider), csv_formula_safe(&ev.model), csv_formula_safe(ev.funding_kind.as_str()),
            csv_formula_safe(ev.cost_source.as_str()), csv_formula_safe(ev.status.as_str()), csv_formula_safe(&opt(ev.prompt_tokens)), csv_formula_safe(&opt(ev.completion_tokens)),
            csv_formula_safe(&opt(ev.compute_value_micro_usd)), csv_formula_safe(&opt(ev.diem_credits_micro_usd)), csv_formula_safe(&opt(ev.usd_credits_micro_usd)),
            csv_formula_safe(&opt(ev.eth_spent_gwei)), csv_formula_safe(&ev.rail_label),].join(",")); } lines.join("\n") + "\n" }
/// Metadata-only JSON export (zero prompts, replies, or API keys).
pub fn format_cloud_activity_json(analytics: &CloudSpendAnalytics) -> Result<String, serde_json::Error> { serde_json::to_string_pretty(&json!({
        "schema": "regents-cloak.cloud-activity.v1", "exportedAt": Utc::now().to_rfc3339(), "analytics": analytics, })) }
// Tray Credit Glance (Priority 1: zkAPI Expiry, Priority 2: Venice DIEM/Key)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudCreditGlance {
    /// `"zkapiExpiry"` | `"veniceDiem"` | `"veniceKey"` | `"ready"`
    pub kind: String,
    /// `"green"` | `"amber"` | `"red"` | `"neutral"`
    pub tone: String, pub headline: String, pub detail: String, pub action_label: Option<String>, }
fn glance(kind: &str, tone: &str, headline: impl Into<String>, detail: impl Into<String>, action: &str) -> CloudCreditGlance { CloudCreditGlance { kind: kind.into(),
        tone: tone.into(), headline: headline.into(), detail: detail.into(), action_label: Some(action.into()), } }
pub fn compute_tray_credit_glance(deposit_expires_unix: Option<u64>, venice_account: Option<&VeniceAccountStatus>, now_unix: u64,) -> Option<CloudCreditGlance> {
    if let Some(exp) = deposit_expires_unix { let rem_secs = exp.saturating_sub(now_unix); let rem_days = rem_secs / 86_400; if exp <= now_unix {
            return Some(glance("zkapiExpiry", "red", "zkAPI deposit expired", "Withdraw your remaining ETH to your wallet in Funds.", "Open Funds")); }
        if rem_days <= 2 {
            return Some(glance("zkapiExpiry", "red", format!("zkAPI deposit expires in {}h", (rem_secs / 3600).max(1)), "Renew or withdraw before expiry.", "Open Funds")); }
        if rem_days <= 10 {
            return Some(glance("zkapiExpiry", "amber", format!("zkAPI expires in {rem_days}d"), "Auto-withdraw runs 3 days before expiry if enabled.", "Open Funds")); } }
    if let Some(v) = venice_account { if !v.access_permitted {
            return Some(glance("veniceKey", "red", "Venice API key paused", "Key has no spendable DIEM/USD credits or access is disabled.", "Private Cloud")); }
        if let Some(diem) = v.diem_balance.filter(|&d| d > 0.0) { let note = v.next_epoch_begins.as_deref().map(|e| format!(" · refreshes {e}")).unwrap_or_default();
            return Some(glance("veniceDiem", "green", format!("Venice {diem:.2} DIEM ready"), format!("Daily DIEM allowance active{note}"), "Funds")); }
        if let Some(usd) = v.usd_balance { let tone = if usd > 0.0 { "green" } else { "amber" };
            return Some(glance("veniceKey", tone, format!("Venice key ${usd:.2} USD"), "Account credit balance (separate from Base USDC wallet).", "Funds")); } } None }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn decodes_venice_rate_limits_diem_and_keeps_cost_honest() {
        let body = br#"{
            "data": {
                "accessPermitted": true,
                "balances": { "USD": 12.5, "DIEM": 4.75, "BUNDLED_CREDITS": 1.2 },
                "nextEpochBegins": "2026-12-07T00:00:00Z",
                "keyExpiration": null,
                "rateLimits": [{
                    "apiModelId": "venice-uncensored",
                    "rateLimits": [{ "type": "RPM", "amount": 60 }, { "type": "TPM", "amount": 250000 }]
                }]
            }
        }"#;
        let parsed = VeniceAccountStatus::parse_rate_limits_body(body, true).unwrap(); assert!(parsed.access_permitted);
        assert_eq!((parsed.diem_balance, parsed.usd_balance, parsed.bundled_credits), (Some(4.75), Some(12.5), Some(1.2)));
        let rl = parsed.rate_limit_for_model("venice-uncensored").unwrap(); assert_eq!((rl.rpm, rl.tpm), (Some(60), Some(250_000)));
        let interrupted = CloudUsageReceipt::from_venice_turn(true, Some(120), Some(15), None, None, true); assert_eq!(interrupted.status, CloudUsageStatus::Unresolved);
        assert_eq!(interrupted.compute_value_micro_usd, None); assert_eq!(interrupted.short_label(), "cost unknown");
        let settled = CloudUsageReceipt::from_venice_turn(true, Some(200), Some(100), Some(0.0), Some(0.0042), false); assert_eq!(settled.status, CloudUsageStatus::Settled);
        assert_eq!(settled.diem_credits_micro_usd, Some(4_200)); }
    #[test]
    fn pre_send_cost_estimate_and_csv_export_neutralize_formulas() { let est = estimate_cloud_cost(DoorRoute::Surplus, "anthropic/claude-sonnet-4",
            &["Explain zero-knowledge proofs clearly."], Some(2.0), Some(10.0), "Surplus Base USDC", Some("Balance $10.00".into()), false,); assert!(est.approx_input_tokens >= 10);
        assert!(est.low_micro_usd.unwrap() < est.high_micro_usd.unwrap()); assert!(est.display_range.starts_with("Est. ")); let ev = CloudActivityEvent {
            id: "ev-1".into(), timestamp: Utc::now(), source: "chat".into(), app_name: "=CMD|'calc'!A0".into(), provider: "venice".into(), model: "venice-uncensored".into(),
            funding_kind: CloudFundingKind::AccountCredit, cost_source: CloudCostSource::Reported, status: CloudUsageStatus::Settled,
            prompt_tokens: Some(100), completion_tokens: Some(250), compute_value_micro_usd: Some(5_000),
            diem_credits_micro_usd: Some(5_000), usd_credits_micro_usd: Some(0), eth_spent_gwei: None, rail_label: "Venice DIEM".into(), note: None, };
        let csv = format_cloud_activity_csv(&[ev]); assert!(csv.contains("'=CMD|'calc'!A0")); assert_eq!(csv.lines().next().unwrap().split(',').count(), 15);
        // Released/Failed SpendReceipts must map to 0 cost and Released/Failed status (never Unresolved with max ceiling).
        let mk_receipt = |status| SpendReceipt { boundless: None,
            id: uuid::Uuid::new_v4(), idempotency_key: "k".into(), app_id: None, timestamp: Utc::now(),
            service: "chat".into(), provider: "venice".into(), recipient: None, network: None, chain_id: None,
            asset: "USDC".into(), authorized_max_micro_usd: 500_000, actual_charge_micro_usd: None,
            network_fee_micro_usd: None, tx_hash: None, status, leaves_this_device: String::new(),
            funding_kind: None, cost_source: None, diem_credits_micro_usd: None, usd_credits_micro_usd: None,
        };
        let rel = CloudActivityEvent::from_spend_receipt(&mk_receipt(SpendReceiptStatus::Released));
        let fail = CloudActivityEvent::from_spend_receipt(&mk_receipt(SpendReceiptStatus::Failed));
        assert_eq!((rel.status, rel.compute_value_micro_usd), (CloudUsageStatus::Released, Some(0)));
        assert_eq!((fail.status, fail.compute_value_micro_usd), (CloudUsageStatus::Failed, Some(0)));
        let analytics = build_cloud_spend_analytics(&[rel, fail], ActivityRangeFilter::All, None, Utc::now());
        assert_eq!((analytics.unresolved_turns, analytics.wallet_stablecoins_micro_usd), (0, 0));
    }
}
