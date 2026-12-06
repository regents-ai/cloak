//! Unified Cloud Usage Accounting, Venice DIEM & Rate Limits, Pre-Send Cloud Cost
//! Estimates, Funds Activity Analytics/Exports, and Tray Credit Glance (macOS 0.7.0 parity).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::security_profile::DoorRoute;
use crate::spend_guard::{SpendReceipt, SpendReceiptStatus, format_micro_usd};
use crate::surplus::SurplusTurnReceipt;

/// How a cloud turn was funded: directly from a self-custodial wallet or from a
/// provider account/API-key credit bucket (e.g. Venice DIEM / USD / bundled credits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudFundingKind {
    WalletPayment,
    AccountCredit,
}

/// Provenance of a cloud turn's cost figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudCostSource {
    Reported,
    Estimated,
    Unknown,
}

/// Settlement certainty of a cloud turn's usage accounting.
/// Never fabricates `0` when cost was omitted or stream was interrupted (`Unresolved`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudUsageStatus {
    Settled,
    Estimated,
    Unresolved,
}

/// Normalized per-turn cloud usage & cost receipt shared across Native Chat,
/// Connected Apps, Funds Activity analytics, and tamper-evident receipt bundles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUsageReceipt {
    pub funding_kind: CloudFundingKind,
    pub cost_source: CloudCostSource,
    pub status: CloudUsageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "computeValueMicroUSD",
        alias = "computeValueMicroUsd"
    )]
    pub compute_value_micro_usd: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "diemCreditsMicroUSD",
        alias = "diemCreditsMicroUsd"
    )]
    pub diem_credits_micro_usd: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "usdCreditsMicroUSD",
        alias = "usdCreditsMicroUsd"
    )]
    pub usd_credits_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eth_spent_gwei: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl CloudUsageReceipt {
    /// Builds a usage receipt from Venice completion `cost: { usd, diem }` and token counts.
    /// Never fabricates `$0` when Venice omits cost or stream ended early.
    pub fn from_venice_turn(
        paid_with_key: bool,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
        cost_usd: Option<f64>,
        cost_diem: Option<f64>,
        interrupted: bool,
    ) -> Self {
        let total_tokens = match (prompt_tokens, completion_tokens) {
            (Some(p), Some(c)) => Some(p.saturating_add(c)),
            (Some(p), None) => Some(p),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        let to_micro = |v: Option<f64>| -> Option<u64> {
            v.filter(|n| n.is_finite() && *n >= 0.0)
                .map(|n| (n * 1_000_000.0).round() as u64)
        };
        let usd_micro = to_micro(cost_usd);
        let diem_micro = to_micro(cost_diem);
        let has_reported = !interrupted && (usd_micro.is_some() || diem_micro.is_some());

        let compute_value_micro_usd = match (usd_micro, diem_micro) {
            (Some(u), Some(d)) => Some(u.saturating_add(d)),
            (Some(u), None) => Some(u),
            (None, Some(d)) => Some(d),
            (None, None) => None,
        };

        Self {
            funding_kind: if paid_with_key {
                CloudFundingKind::AccountCredit
            } else {
                CloudFundingKind::WalletPayment
            },
            cost_source: if has_reported {
                CloudCostSource::Reported
            } else {
                CloudCostSource::Unknown
            },
            status: if has_reported {
                CloudUsageStatus::Settled
            } else {
                CloudUsageStatus::Unresolved
            },
            prompt_tokens,
            completion_tokens,
            total_tokens,
            compute_value_micro_usd: if has_reported {
                compute_value_micro_usd
            } else {
                None
            },
            diem_credits_micro_usd: if has_reported { diem_micro } else { None },
            usd_credits_micro_usd: if has_reported && paid_with_key {
                usd_micro
            } else {
                None
            },
            eth_spent_gwei: None,
            rail_label: Some(if paid_with_key {
                if diem_micro.is_some_and(|d| d > 0) {
                    "Venice DIEM".to_string()
                } else {
                    "Venice API Key".to_string()
                }
            } else {
                "Venice Base USDC".to_string()
            }),
            note: if interrupted {
                Some("Stopped early — provider cost unresolved.".to_string())
            } else if !has_reported {
                Some("Provider omitted cost for this turn.".to_string())
            } else {
                None
            },
        }
    }

    /// Builds a normalized usage receipt from a Surplus Intelligence turn receipt.
    pub fn from_surplus_turn(
        receipt: &SurplusTurnReceipt,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
        paid_with_key: bool,
    ) -> Self {
        let total_tokens = match (prompt_tokens, completion_tokens) {
            (Some(p), Some(c)) => Some(p.saturating_add(c)),
            (Some(p), None) => Some(p),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        let cost = receipt.settled_micro_usd.or(receipt.buyer_cost_micro_usd);
        let settled = cost.is_some();
        let rail = match (paid_with_key, receipt.payment_scheme) {
            (true, _) => "Surplus API Key",
            (false, Some(crate::surplus::SurplusPaymentScheme::Upto)) => {
                "Surplus Permit2 Base USDC"
            }
            (false, _) => "Surplus x402 Base USDC",
        };
        let note = receipt
            .savings_usd
            .as_ref()
            .map(|s| format!("Saved {s} vs list price"));
        Self {
            funding_kind: if paid_with_key {
                CloudFundingKind::AccountCredit
            } else {
                CloudFundingKind::WalletPayment
            },
            cost_source: if settled {
                CloudCostSource::Reported
            } else {
                CloudCostSource::Unknown
            },
            status: if settled {
                CloudUsageStatus::Settled
            } else {
                CloudUsageStatus::Unresolved
            },
            prompt_tokens,
            completion_tokens,
            total_tokens,
            compute_value_micro_usd: cost,
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: if paid_with_key { cost } else { None },
            eth_spent_gwei: None,
            rail_label: Some(rail.to_string()),
            note,
        }
    }

    /// Builds an unresolved usage receipt when cost could not be observed (never fakes `$0`).
    pub fn unresolved(
        funding_kind: CloudFundingKind,
        rail_label: impl Into<String>,
        note: impl Into<String>,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
    ) -> Self {
        let total_tokens = match (prompt_tokens, completion_tokens) {
            (Some(p), Some(c)) => Some(p.saturating_add(c)),
            (Some(p), None) => Some(p),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        Self {
            funding_kind,
            cost_source: CloudCostSource::Unknown,
            status: CloudUsageStatus::Unresolved,
            prompt_tokens,
            completion_tokens,
            total_tokens,
            compute_value_micro_usd: None,
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: None,
            eth_spent_gwei: None,
            rail_label: Some(rail_label.into()),
            note: Some(note.into()),
        }
    }

    /// Compact single-line badge label for chat turns, thread pill, or Quick Bar.
    pub fn short_label(&self) -> String {
        if let Some(diem) = self.diem_credits_micro_usd
            && diem > 0
        {
            return format!("{} DIEM", format_micro_usd(diem));
        }
        if let Some(gwei) = self.eth_spent_gwei
            && gwei > 0
        {
            return format!("{:.6} ETH", gwei as f64 / 1_000_000_000.0);
        }
        if let Some(micro) = self.compute_value_micro_usd {
            return format_micro_usd(micro);
        }
        "cost unknown".to_string()
    }
}

// ---------------------------------------------------------------------------
// Venice DIEM Credits & Per-Model Rate Limits (`GET /api_keys/rate_limits`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceModelRateLimit {
    pub api_model_id: String,
    pub rpm: Option<u64>,
    pub rpd: Option<u64>,
    pub tpm: Option<u64>,
    pub tpd: Option<u64>,
}

/// Decoded Venice API-key DIEM/USD/bundled credits and rate limits.
/// Strictly separate from on-chain Base USDC wallet balances (`totalSpendableMicroUSD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VeniceAccountStatus {
    pub access_permitted: bool,
    pub usd_balance: Option<f64>,
    pub diem_balance: Option<f64>,
    pub bundled_credits: Option<f64>,
    pub next_epoch_begins: Option<String>,
    pub key_expiration: Option<String>,
    #[serde(default)]
    pub rate_limits: Vec<VeniceModelRateLimit>,
    pub via_tor: bool,
    pub fetched_at: Option<DateTime<Utc>>,
}

impl VeniceAccountStatus {
    /// Decodes the JSON body of `GET https://api.venice.ai/api/v1/api_keys/rate_limits`.
    pub fn parse_rate_limits_body(body: &[u8], via_tor: bool) -> Option<Self> {
        let root: Value = serde_json::from_slice(body).ok()?;
        let data = root.get("data").unwrap_or(&root);
        let balances = data.get("balances");
        let parse_f64 = |v: Option<&Value>| -> Option<f64> {
            match v {
                Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
                _ => None,
            }
        };
        let parse_u64 = |v: Option<&Value>| -> Option<u64> {
            match v {
                Some(Value::Number(n)) => n.as_u64(),
                Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
                _ => None,
            }
        };

        let mut rate_limits = Vec::new();
        if let Some(items) = data.get("rateLimits").and_then(Value::as_array) {
            for item in items {
                let Some(model_id) = item.get("apiModelId").and_then(Value::as_str) else {
                    continue;
                };
                let mut rpm = None;
                let mut rpd = None;
                let mut tpm = None;
                let mut tpd = None;
                if let Some(limits) = item.get("rateLimits").and_then(Value::as_array) {
                    for lim in limits {
                        let kind = lim
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        let amt = parse_u64(lim.get("amount"));
                        match kind.as_str() {
                            "RPM" => rpm = amt,
                            "RPD" => rpd = amt,
                            "TPM" => tpm = amt,
                            "TPD" => tpd = amt,
                            _ => {}
                        }
                    }
                }
                rate_limits.push(VeniceModelRateLimit {
                    api_model_id: model_id.to_string(),
                    rpm,
                    rpd,
                    tpm,
                    tpd,
                });
            }
        }

        Some(Self {
            access_permitted: data
                .get("accessPermitted")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            usd_balance: parse_f64(balances.and_then(|b| b.get("USD"))),
            diem_balance: parse_f64(balances.and_then(|b| b.get("DIEM"))),
            bundled_credits: parse_f64(balances.and_then(|b| b.get("BUNDLED_CREDITS"))),
            next_epoch_begins: data
                .get("nextEpochBegins")
                .and_then(Value::as_str)
                .map(str::to_string),
            key_expiration: data
                .get("keyExpiration")
                .and_then(Value::as_str)
                .map(str::to_string),
            rate_limits,
            via_tor,
            fetched_at: Some(Utc::now()),
        })
    }

    pub fn rate_limit_for_model(&self, model_id: &str) -> Option<&VeniceModelRateLimit> {
        self.rate_limits
            .iter()
            .find(|r| r.api_model_id.eq_ignore_ascii_case(model_id))
    }
}

// ---------------------------------------------------------------------------
// Zero-Network Pre-Send Cloud Cost Estimate (`CloudCostEstimate`)
// ---------------------------------------------------------------------------

/// Zero-network pre-send cloud cost estimate displayed in Review Cloud Request
/// and optional composer preview. Strictly excluded from review fingerprint!
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudCostEstimate {
    pub route: DoorRoute,
    pub model: String,
    pub approx_input_tokens: u64,
    pub typical_reply_min_tokens: u64,
    pub typical_reply_max_tokens: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "lowMicroUSD",
        alias = "lowMicroUsd"
    )]
    pub low_micro_usd: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "highMicroUSD",
        alias = "highMicroUsd"
    )]
    pub high_micro_usd: Option<u64>,
    pub funding_source_label: String,
    pub available_capacity_note: Option<String>,
    pub is_capacity_warning: bool,
    pub display_range: String,
}

/// Exact macOS heuristic: `sum(max(1, (chars + 3) / 4) + 4)` across message texts.
pub fn estimate_approx_tokens<S: AsRef<str>>(messages: &[S]) -> u64 {
    messages
        .iter()
        .map(|m| {
            let chars = m.as_ref().chars().count() as u64;
            chars.saturating_add(3).div_ceil(4).max(1).saturating_add(4)
        })
        .sum()
}

/// Computes a zero-network pre-send cost estimate using typical reply range `250..=1_000` tokens.
#[allow(clippy::too_many_arguments)]
pub fn estimate_cloud_cost<S: AsRef<str>>(
    route: DoorRoute,
    model: &str,
    messages: &[S],
    input_usd_per_mtok: Option<f64>,
    output_usd_per_mtok: Option<f64>,
    funding_source_label: impl Into<String>,
    available_capacity_note: Option<String>,
    is_capacity_warning: bool,
) -> CloudCostEstimate {
    const MIN_REPLY: u64 = 250;
    const MAX_REPLY: u64 = 1_000;
    let approx_input_tokens = estimate_approx_tokens(messages);

    let (low_micro_usd, high_micro_usd, display_range) = if let (Some(in_p), Some(out_p)) =
        (input_usd_per_mtok, output_usd_per_mtok)
        && in_p.is_finite()
        && out_p.is_finite()
        && in_p >= 0.0
        && out_p >= 0.0
    {
        let in_micro = (approx_input_tokens as f64) * in_p;
        let low = (in_micro + (MIN_REPLY as f64) * out_p).round().max(1.0) as u64;
        let high = (in_micro + (MAX_REPLY as f64) * out_p)
            .round()
            .max(low as f64) as u64;
        let label = format!(
            "Est. {} – {}",
            format_micro_usd(low),
            format_micro_usd(high)
        );
        (Some(low), Some(high), label)
    } else {
        (
            None,
            None,
            format!("~{approx_input_tokens} input tok (live price unavailable)"),
        )
    };

    CloudCostEstimate {
        route,
        model: model.to_string(),
        approx_input_tokens,
        typical_reply_min_tokens: MIN_REPLY,
        typical_reply_max_tokens: MAX_REPLY,
        low_micro_usd,
        high_micro_usd,
        funding_source_label: funding_source_label.into(),
        available_capacity_note,
        is_capacity_warning,
        display_range,
    }
}

// ---------------------------------------------------------------------------
// Unified Funds Activity Analytics & Formula-Safe 15-Column CSV / JSON Exports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ActivityRangeFilter {
    Today,
    SevenDays,
    #[default]
    ThirtyDays,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudActivityEvent {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    /// `"chat"` (Native Chat) or `"app"` (Connected App via Door).
    pub source: String,
    pub app_name: String,
    pub provider: String,
    pub model: String,
    pub funding_kind: CloudFundingKind,
    pub cost_source: CloudCostSource,
    pub status: CloudUsageStatus,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    #[serde(rename = "computeValueMicroUSD", alias = "computeValueMicroUsd")]
    pub compute_value_micro_usd: Option<u64>,
    #[serde(rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")]
    pub diem_credits_micro_usd: Option<u64>,
    #[serde(rename = "usdCreditsMicroUSD", alias = "usdCreditsMicroUsd")]
    pub usd_credits_micro_usd: Option<u64>,
    pub eth_spent_gwei: Option<u64>,
    pub rail_label: String,
    pub note: Option<String>,
}

impl CloudActivityEvent {
    pub fn from_spend_receipt(receipt: &SpendReceipt) -> Self {
        Self::from_spend_receipt_with_app_name(receipt, None)
    }

    pub fn from_spend_receipt_with_app_name(
        receipt: &SpendReceipt,
        app_name: Option<&str>,
    ) -> Self {
        let status = match receipt.status {
            SpendReceiptStatus::Settled => CloudUsageStatus::Settled,
            SpendReceiptStatus::Reserved => CloudUsageStatus::Estimated,
            SpendReceiptStatus::Ambiguous
            | SpendReceiptStatus::Failed
            | SpendReceiptStatus::Released => CloudUsageStatus::Unresolved,
        };
        let amount = receipt
            .actual_charge_micro_usd
            .or(Some(receipt.authorized_max_micro_usd));
        let is_eth = receipt.provider.eq_ignore_ascii_case("zkapi");
        let resolved_app = app_name
            .map(str::to_string)
            .or_else(|| receipt.app_id.map(|id| id.to_string()))
            .unwrap_or_else(|| "Cloak".to_string());
        Self {
            id: receipt.id.to_string(),
            timestamp: receipt.timestamp,
            source: "app".to_string(),
            app_name: resolved_app,
            provider: receipt.provider.clone(),
            model: if receipt.service.trim().is_empty() {
                "auto".to_string()
            } else {
                receipt.service.clone()
            },
            funding_kind: CloudFundingKind::WalletPayment,
            cost_source: if receipt.actual_charge_micro_usd.is_some() {
                CloudCostSource::Reported
            } else {
                CloudCostSource::Estimated
            },
            status,
            prompt_tokens: None,
            completion_tokens: None,
            compute_value_micro_usd: if is_eth { None } else { amount },
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: None,
            eth_spent_gwei: None,
            rail_label: match receipt.network {
                Some(net) => format!("{} {}", net.name(), receipt.asset),
                None => receipt.asset.clone(),
            },
            note: if receipt.leaves_this_device.trim().is_empty() {
                None
            } else {
                Some(receipt.leaves_this_device.clone())
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSpendBreakdown {
    pub provider: String,
    pub turn_count: usize,
    #[serde(rename = "totalMicroUSD", alias = "totalMicroUsd")]
    pub total_micro_usd: u64,
    pub eth_spent_gwei: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSpendAnalytics {
    pub range: ActivityRangeFilter,
    pub provider_filter: Option<String>,
    #[serde(rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")]
    pub diem_credits_micro_usd: u64,
    #[serde(rename = "accountCreditsMicroUSD", alias = "accountCreditsMicroUsd")]
    pub account_credits_micro_usd: u64,
    #[serde(
        rename = "walletStablecoinsMicroUSD",
        alias = "walletStablecoinsMicroUsd"
    )]
    pub wallet_stablecoins_micro_usd: u64,
    pub zkapi_eth_gwei: u64,
    pub total_turns: usize,
    pub unresolved_turns: usize,
    pub provider_breakdown: Vec<ProviderSpendBreakdown>,
    pub recent_events: Vec<CloudActivityEvent>,
}

pub fn build_cloud_spend_analytics(
    events: &[CloudActivityEvent],
    range: ActivityRangeFilter,
    provider_filter: Option<&str>,
    now: DateTime<Utc>,
) -> CloudSpendAnalytics {
    let cutoff = match range {
        ActivityRangeFilter::Today => Some(now - Duration::hours(24)),
        ActivityRangeFilter::SevenDays => Some(now - Duration::days(7)),
        ActivityRangeFilter::ThirtyDays => Some(now - Duration::days(30)),
        ActivityRangeFilter::All => None,
    };
    let filter_norm = provider_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .map(str::to_ascii_lowercase);

    let mut filtered: Vec<CloudActivityEvent> = events
        .iter()
        .filter(|e| cutoff.is_none_or(|c| e.timestamp >= c))
        .filter(|e| {
            filter_norm
                .as_deref()
                .is_none_or(|p| e.provider.to_ascii_lowercase() == p)
        })
        .cloned()
        .collect();
    filtered.sort_by_key(|e| std::cmp::Reverse(e.timestamp));

    let mut diem_credits_micro_usd = 0u64;
    let mut account_credits_micro_usd = 0u64;
    let mut wallet_stablecoins_micro_usd = 0u64;
    let mut zkapi_eth_gwei = 0u64;
    let mut unresolved_turns = 0usize;
    let mut by_provider: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new();

    for ev in &filtered {
        if ev.status == CloudUsageStatus::Unresolved {
            unresolved_turns += 1;
        }
        let diem = ev.diem_credits_micro_usd.unwrap_or(0);
        let usd_cred = ev.usd_credits_micro_usd.unwrap_or(0);
        let compute = ev.compute_value_micro_usd.unwrap_or(0);
        let eth = ev.eth_spent_gwei.unwrap_or(0);

        diem_credits_micro_usd = diem_credits_micro_usd.saturating_add(diem);
        zkapi_eth_gwei = zkapi_eth_gwei.saturating_add(eth);
        match ev.funding_kind {
            CloudFundingKind::AccountCredit => {
                let cred_part = if usd_cred > 0 {
                    usd_cred
                } else {
                    compute.saturating_sub(diem)
                };
                account_credits_micro_usd = account_credits_micro_usd.saturating_add(cred_part);
            }
            CloudFundingKind::WalletPayment => {
                wallet_stablecoins_micro_usd = wallet_stablecoins_micro_usd.saturating_add(compute);
            }
        }

        let entry = by_provider.entry(ev.provider.clone()).or_insert((0, 0, 0));
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(compute);
        entry.2 = entry.2.saturating_add(eth);
    }

    let mut provider_breakdown: Vec<ProviderSpendBreakdown> = by_provider
        .into_iter()
        .map(
            |(provider, (turn_count, total_micro_usd, eth_spent_gwei))| ProviderSpendBreakdown {
                provider,
                turn_count,
                total_micro_usd,
                eth_spent_gwei,
            },
        )
        .collect();
    provider_breakdown.sort_by_key(|p| std::cmp::Reverse(p.total_micro_usd));

    let total_turns = filtered.len();
    filtered.truncate(60);

    CloudSpendAnalytics {
        range,
        provider_filter: filter_norm,
        diem_credits_micro_usd,
        account_credits_micro_usd,
        wallet_stablecoins_micro_usd,
        zkapi_eth_gwei,
        total_turns,
        unresolved_turns,
        provider_breakdown,
        recent_events: filtered,
    }
}

/// Neutralizes CSV spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`)
/// and RFC 4180 quotes cells containing commas, quotes, or newlines.
pub fn csv_formula_safe(raw: &str) -> String {
    let trimmed_start = raw.trim_start_matches(' ');
    let dangerous = trimmed_start
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let safe = if dangerous {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// 15-column RFC 4180 CSV export matching macOS 0.7.0 Funds Activity (zero prompts or keys).
pub fn format_cloud_activity_csv(events: &[CloudActivityEvent]) -> String {
    let mut lines = Vec::with_capacity(events.len() + 1);
    lines.push(
        "timestamp,source,app_name,provider,model,funding_kind,cost_source,status,prompt_tokens,completion_tokens,compute_value_micro_usd,diem_credits_micro_usd,usd_credits_micro_usd,eth_spent_gwei,rail_label"
            .to_string(),
    );
    for ev in events {
        let opt_u64 = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_default();
        let fk = match ev.funding_kind {
            CloudFundingKind::WalletPayment => "wallet_payment",
            CloudFundingKind::AccountCredit => "account_credit",
        };
        let cs = match ev.cost_source {
            CloudCostSource::Reported => "reported",
            CloudCostSource::Estimated => "estimated",
            CloudCostSource::Unknown => "unknown",
        };
        let st = match ev.status {
            CloudUsageStatus::Settled => "settled",
            CloudUsageStatus::Estimated => "estimated",
            CloudUsageStatus::Unresolved => "unresolved",
        };
        let row = [
            csv_formula_safe(&ev.timestamp.to_rfc3339()),
            csv_formula_safe(&ev.source),
            csv_formula_safe(&ev.app_name),
            csv_formula_safe(&ev.provider),
            csv_formula_safe(&ev.model),
            csv_formula_safe(fk),
            csv_formula_safe(cs),
            csv_formula_safe(st),
            csv_formula_safe(&opt_u64(ev.prompt_tokens)),
            csv_formula_safe(&opt_u64(ev.completion_tokens)),
            csv_formula_safe(&opt_u64(ev.compute_value_micro_usd)),
            csv_formula_safe(&opt_u64(ev.diem_credits_micro_usd)),
            csv_formula_safe(&opt_u64(ev.usd_credits_micro_usd)),
            csv_formula_safe(&opt_u64(ev.eth_spent_gwei)),
            csv_formula_safe(&ev.rail_label),
        ]
        .join(",");
        lines.push(row);
    }
    lines.join("\n") + "\n"
}

/// Metadata-only JSON export (zero prompts, replies, or API keys).
pub fn format_cloud_activity_json(
    analytics: &CloudSpendAnalytics,
) -> Result<String, serde_json::Error> {
    let doc = json!({
        "schema": "regents-cloak.cloud-activity.v1",
        "exportedAt": Utc::now().to_rfc3339(),
        "analytics": analytics,
    });
    serde_json::to_string_pretty(&doc)
}

// ---------------------------------------------------------------------------
// Tray Credit Glance (Priority 1: zkAPI Expiry, Priority 2: Venice DIEM/Key)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudCreditGlance {
    /// `"zkapiExpiry"` | `"veniceDiem"` | `"veniceKey"` | `"ready"`
    pub kind: String,
    /// `"green"` | `"amber"` | `"red"` | `"neutral"`
    pub tone: String,
    pub headline: String,
    pub detail: String,
    pub action_label: Option<String>,
}

pub fn compute_tray_credit_glance(
    deposit_expires_unix: Option<u64>,
    venice_account: Option<&VeniceAccountStatus>,
    now_unix: u64,
) -> Option<CloudCreditGlance> {
    // Priority 1: zkAPI deposit expiry due/near (< 10 days)
    if let Some(exp) = deposit_expires_unix {
        let remaining_secs = exp.saturating_sub(now_unix);
        let remaining_days = remaining_secs / 86_400;
        if exp <= now_unix {
            return Some(CloudCreditGlance {
                kind: "zkapiExpiry".to_string(),
                tone: "red".to_string(),
                headline: "zkAPI deposit expired".to_string(),
                detail: "Withdraw your remaining ETH to your wallet in Funds.".to_string(),
                action_label: Some("Open Funds".to_string()),
            });
        }
        if remaining_days <= 2 {
            return Some(CloudCreditGlance {
                kind: "zkapiExpiry".to_string(),
                tone: "red".to_string(),
                headline: format!(
                    "zkAPI deposit expires in {}h",
                    (remaining_secs / 3600).max(1)
                ),
                detail: "Renew or withdraw before expiry.".to_string(),
                action_label: Some("Open Funds".to_string()),
            });
        }
        if remaining_days <= 10 {
            return Some(CloudCreditGlance {
                kind: "zkapiExpiry".to_string(),
                tone: "amber".to_string(),
                headline: format!("zkAPI expires in {remaining_days}d"),
                detail: "Auto-withdraw runs 3 days before expiry if enabled.".to_string(),
                action_label: Some("Open Funds".to_string()),
            });
        }
    }

    // Priority 2: Venice DIEM / API key credit status
    if let Some(venice) = venice_account {
        if !venice.access_permitted {
            return Some(CloudCreditGlance {
                kind: "veniceKey".to_string(),
                tone: "red".to_string(),
                headline: "Venice API key paused".to_string(),
                detail: "Key has no spendable DIEM/USD credits or access is disabled.".to_string(),
                action_label: Some("Private Cloud".to_string()),
            });
        }
        if let Some(diem) = venice.diem_balance
            && diem > 0.0
        {
            let refresh_note = venice
                .next_epoch_begins
                .as_deref()
                .map(|e| format!(" · refreshes {e}"))
                .unwrap_or_default();
            return Some(CloudCreditGlance {
                kind: "veniceDiem".to_string(),
                tone: "green".to_string(),
                headline: format!("Venice {:.2} DIEM ready", diem),
                detail: format!("Daily DIEM allowance active{refresh_note}"),
                action_label: Some("Funds".to_string()),
            });
        }
        if let Some(usd) = venice.usd_balance {
            return Some(CloudCreditGlance {
                kind: "veniceKey".to_string(),
                tone: if usd > 0.0 { "green" } else { "amber" }.to_string(),
                headline: format!("Venice key ${usd:.2} USD"),
                detail: "Account credit balance (separate from Base USDC wallet).".to_string(),
                action_label: Some("Funds".to_string()),
            });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    "rateLimits": [
                        { "type": "RPM", "amount": 60 },
                        { "type": "TPM", "amount": 250000 }
                    ]
                }]
            }
        }"#;
        let parsed = VeniceAccountStatus::parse_rate_limits_body(body, true).unwrap();
        assert!(parsed.access_permitted);
        assert_eq!(parsed.diem_balance, Some(4.75));
        assert_eq!(parsed.usd_balance, Some(12.5));
        assert_eq!(parsed.bundled_credits, Some(1.2));
        let rl = parsed.rate_limit_for_model("venice-uncensored").unwrap();
        assert_eq!(rl.rpm, Some(60));
        assert_eq!(rl.tpm, Some(250_000));

        // Interrupted turn never fabricates $0
        let interrupted =
            CloudUsageReceipt::from_venice_turn(true, Some(120), Some(15), None, None, true);
        assert_eq!(interrupted.status, CloudUsageStatus::Unresolved);
        assert_eq!(interrupted.compute_value_micro_usd, None);
        assert_eq!(interrupted.short_label(), "cost unknown");

        // Reported DIEM turn tracks DIEM separately
        let settled = CloudUsageReceipt::from_venice_turn(
            true,
            Some(200),
            Some(100),
            Some(0.0),
            Some(0.0042),
            false,
        );
        assert_eq!(settled.status, CloudUsageStatus::Settled);
        assert_eq!(settled.diem_credits_micro_usd, Some(4_200));
    }

    #[test]
    fn pre_send_cost_estimate_and_csv_export_neutralize_formulas() {
        let est = estimate_cloud_cost(
            DoorRoute::Surplus,
            "anthropic/claude-sonnet-4",
            &["Explain zero-knowledge proofs clearly."],
            Some(2.0),
            Some(10.0),
            "Surplus Base USDC",
            Some("Balance $10.00".to_string()),
            false,
        );
        assert!(est.approx_input_tokens >= 10);
        assert!(est.low_micro_usd.unwrap() < est.high_micro_usd.unwrap());
        assert!(est.display_range.starts_with("Est. "));

        let ev = CloudActivityEvent {
            id: "ev-1".into(),
            timestamp: Utc::now(),
            source: "chat".into(),
            app_name: "=CMD|'calc'!A0".into(),
            provider: "venice".into(),
            model: "venice-uncensored".into(),
            funding_kind: CloudFundingKind::AccountCredit,
            cost_source: CloudCostSource::Reported,
            status: CloudUsageStatus::Settled,
            prompt_tokens: Some(100),
            completion_tokens: Some(250),
            compute_value_micro_usd: Some(5_000),
            diem_credits_micro_usd: Some(5_000),
            usd_credits_micro_usd: Some(0),
            eth_spent_gwei: None,
            rail_label: "Venice DIEM".into(),
            note: None,
        };
        let csv = format_cloud_activity_csv(&[ev]);
        assert!(csv.contains("'=CMD|'calc'!A0"));
        assert_eq!(csv.lines().next().unwrap().split(',').count(), 15);
    }
}
