use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::storage;

/// Reviewed single-source manifest for Cloak's four payment networks (`PaymentNetworks.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PaymentNetworkId {
    Ethereum,
    Base,
    Tempo,
    Arc,
}

impl PaymentNetworkId {
    pub const ALL: [Self; 4] = [Self::Ethereum, Self::Base, Self::Tempo, Self::Arc];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ethereum => "Ethereum",
            Self::Base => "Base",
            Self::Tempo => "Tempo",
            Self::Arc => "Arc",
        }
    }

    pub const fn chain_id(self) -> u64 {
        match self {
            Self::Ethereum => 1,
            Self::Base => 8453,
            Self::Tempo => 4217,
            Self::Arc => 5042,
        }
    }

    pub const fn stable_asset(self) -> &'static str {
        match self {
            Self::Ethereum | Self::Base | Self::Arc => "USDC",
            Self::Tempo => "USDC.e",
        }
    }
}

/// Exact integer USD formatting from 6-decimal micro-USD (`$1.00 == 1_000_000`).
/// Zero floating-point arithmetic.
pub fn format_micro_usd(micro_usd: u64) -> String {
    let dollars = micro_usd / 1_000_000;
    let remainder = micro_usd % 1_000_000;
    let cents = remainder / 10_000;
    let sub_cents = remainder % 10_000;
    if sub_cents == 0 {
        return format!("${dollars}.{cents:02}");
    }
    let mut frac = format!("{remainder:06}");
    while frac.len() > 2 && frac.ends_with('0') {
        frac.pop();
    }
    format!("${dollars}.{frac}")
}

/// Strictly parses human USD strings like `"5"`, `"$0.50"`, or `"12.345678"` into
/// exact 6-decimal micro-USD without floating-point rounding.
pub fn parse_usd_to_micro(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    let stripped = trimmed.strip_prefix('$').unwrap_or(trimmed).replace(',', "");
    if stripped.is_empty() || stripped.starts_with('-') {
        return None;
    }
    let mut parts = stripped.split('.');
    let whole_raw = parts.next()?;
    let frac_raw = parts.next().unwrap_or("");
    if parts.next().is_some() {
        return None;
    }
    let whole_str = if whole_raw.is_empty() { "0" } else { whole_raw };
    if !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_raw.bytes().all(|b| b.is_ascii_digit())
        || frac_raw.len() > 6
    {
        return None;
    }
    let whole: u64 = whole_str.parse().ok()?;
    let mut padded_frac = String::with_capacity(6);
    padded_frac.push_str(frac_raw);
    for _ in frac_raw.len()..6 {
        padded_frac.push('0');
    }
    let frac: u64 = padded_frac.parse().ok()?;
    whole.checked_mul(1_000_000)?.checked_add(frac)
}

/// Deterministic local spending policy enforced outside the LLM.
/// Agents and prompts cannot alter or bypass these limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendPolicy {
    pub enabled: bool,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")]
    pub daily_limit_micro_usd: u64,
    #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")]
    pub monthly_limit_micro_usd: Option<u64>,
    #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")]
    pub per_call_limit_micro_usd: u64,
    pub allowed_networks: BTreeSet<PaymentNetworkId>,
    pub allowed_providers: BTreeSet<String>,
    pub allowed_recipients: BTreeSet<String>,
}

impl SpendPolicy {
    pub const DEFAULT_DAILY_LIMIT_MICRO_USD: u64 = 5_000_000; // $5.00 / day
    pub const DEFAULT_MONTHLY_LIMIT_MICRO_USD: u64 = 50_000_000; // $50.00 / month
    pub const DEFAULT_PER_CALL_LIMIT_MICRO_USD: u64 = 500_000; // $0.50 / call

    pub fn enabled_defaults() -> Self {
        Self {
            enabled: true,
            daily_limit_micro_usd: Self::DEFAULT_DAILY_LIMIT_MICRO_USD,
            monthly_limit_micro_usd: Some(Self::DEFAULT_MONTHLY_LIMIT_MICRO_USD),
            per_call_limit_micro_usd: Self::DEFAULT_PER_CALL_LIMIT_MICRO_USD,
            allowed_networks: PaymentNetworkId::ALL.into_iter().collect(),
            allowed_providers: BTreeSet::new(),
            allowed_recipients: BTreeSet::new(),
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            daily_limit_micro_usd: Self::DEFAULT_DAILY_LIMIT_MICRO_USD,
            monthly_limit_micro_usd: None,
            per_call_limit_micro_usd: Self::DEFAULT_PER_CALL_LIMIT_MICRO_USD,
            allowed_networks: PaymentNetworkId::ALL.into_iter().collect(),
            allowed_providers: BTreeSet::new(),
            allowed_recipients: BTreeSet::new(),
        }
    }

    pub fn normalized(mut self) -> Self {
        self.allowed_providers = self
            .allowed_providers
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect();
        self.allowed_recipients = self
            .allowed_recipients
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect();
        self
    }
}

impl Default for SpendPolicy {
    fn default() -> Self {
        Self::enabled_defaults()
    }
}

/// Distinguishes actual on-chain / wallet payment activity from provider
/// account-credit consumption (such as Venice DIEM daily credits or NEAR AI
/// API-key credits). Matches `SpendFundingKind` in `SpendGuard.swift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpendFundingKind {
    WalletPayment,
    AccountCredit,
}

/// How a receipt's compute usage value and credit breakdown were obtained.
/// Matches `SpendCostSource` in `SpendGuard.swift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpendCostSource {
    Reported,
    Estimated,
    Unknown,
}

/// Formats 6-decimal micro-DIEM cleanly (e.g. `250_000` -> `"0.25"`, `1_234_500` -> `"1.2345"`).
pub fn format_diem(micro_units: u64) -> String {
    let whole = micro_units / 1_000_000;
    let remainder = micro_units % 1_000_000;
    let cents = remainder / 10_000;
    let sub_cents = remainder % 10_000;
    if sub_cents == 0 {
        return format!("{whole}.{cents:02}");
    }
    let mut frac = format!("{remainder:06}");
    while frac.len() > 2 && frac.ends_with('0') {
        frac.pop();
    }
    format!("{whole}.{frac}")
}

/// Pre-authorization quote evaluated deterministically before signing or paying.
/// Never carries prompt text, prompt hashes, or local file paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendQuote {
    pub idempotency_key: String,
    pub app_id: Option<Uuid>,
    pub service: String,
    pub provider: String,
    pub recipient: Option<String>,
    /// On-chain network for `WalletPayment`; `None` for `AccountCredit`.
    pub network: Option<PaymentNetworkId>,
    /// Expected EVM chain ID for `WalletPayment`; `None` for `AccountCredit`.
    pub expected_chain_id: Option<u64>,
    pub asset: String,
    pub max_micro_usd: u64,
    pub leaves_this_device: String,
    pub funding_kind: SpendFundingKind,
}

/// Recorded state when the on-disk spending ledger could not be read or decoded.
/// Unreadable history is NEVER silently reset into a fresh allowance: the original
/// bytes are preserved in an owner-only quarantine file and spending stays blocked
/// until the user explicitly inspects and resets the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorruptLedgerState {
    pub quarantined_file: Option<String>,
    pub detected_at: DateTime<Utc>,
    pub reason: String,
}

/// Why a spend authorization was deterministically rejected before signing.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SpendRejection {
    #[error("Blocked before signing: {} expects chain ID {expected}, not {actual}.", network.name())]
    WrongChain {
        expected: u64,
        actual: u64,
        network: PaymentNetworkId,
    },
    #[error("Blocked by Cloak Spend Guardrails: {} is not enabled in your allowed networks.", .0.name())]
    NetworkNotAllowed(PaymentNetworkId),
    #[error("Blocked by Cloak Spend Guardrails: provider '{0}' is not in your allowlist.")]
    ProviderNotAllowed(String),
    #[error("Blocked by Cloak Spend Guardrails: recipient {0} is not in your allowlist.")]
    RecipientNotAllowed(String),
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your per-call cap of {}.", format_micro_usd(*requested), format_micro_usd(*limit))]
    ExceedsPerCallLimit { requested: u64, limit: u64 },
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your remaining daily budget ({} left of {}).", format_micro_usd(*requested), format_micro_usd(*remaining), format_micro_usd(*limit))]
    ExceedsDailyLimit {
        requested: u64,
        remaining: u64,
        limit: u64,
    },
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your remaining monthly budget ({} left of {}).", format_micro_usd(*requested), format_micro_usd(*remaining), format_micro_usd(*limit))]
    ExceedsMonthlyLimit {
        requested: u64,
        remaining: u64,
        limit: u64,
    },
    #[error("Blocked duplicate payment retry while an identical authorization is already in flight.")]
    DuplicateInFlight { idempotency_key: String },
    #[error("Blocked by Cloak Spend Guardrails: spending ledger could not be verified ({reason}).{} Recover and reset Spend Guardrails in Connected Apps before resuming paid sends.", quarantined_path.as_deref().map(|p| format!(" Unreadable ledger preserved at {p}.")).unwrap_or_default())]
    LedgerCorrupted {
        quarantined_path: Option<String>,
        reason: String,
    },
}

impl SpendRejection {
    /// Canonical CloakDoor error code matching `Door.swift`.
    pub const fn door_error_code(&self) -> &'static str {
        match self {
            Self::LedgerCorrupted { .. } => "spend_ledger_corrupted",
            _ => "budget_limit_exceeded",
        }
    }

    pub const fn door_http_status(&self) -> u16 {
        match self {
            Self::LedgerCorrupted { .. } => 503,
            _ => 402,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpendReceiptStatus {
    Reserved,
    Settled,
    Ambiguous,
    Released,
    Failed,
}

/// Explicit, privacy-safe payment or account-credit usage receipt. Stores only
/// settlement identifiers and normalized amounts — never prompts, prompt hashes,
/// or repository paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendReceipt {
    pub id: Uuid,
    pub idempotency_key: String,
    #[serde(rename = "appID", alias = "appId")]
    pub app_id: Option<Uuid>,
    pub timestamp: DateTime<Utc>,
    pub service: String,
    pub provider: String,
    pub recipient: Option<String>,
    /// Payment network for wallet transfers; `None` for account-credit consumption.
    #[serde(default)]
    pub network: Option<PaymentNetworkId>,
    /// EVM chain ID for wallet transfers; `None` for account-credit consumption.
    #[serde(default, rename = "chainID", alias = "chainId")]
    pub chain_id: Option<u64>,
    pub asset: String,
    #[serde(rename = "authorizedMaxMicroUSD", alias = "authorizedMaxMicroUsd")]
    pub authorized_max_micro_usd: u64,
    #[serde(rename = "actualChargeMicroUSD", alias = "actualChargeMicroUsd")]
    pub actual_charge_micro_usd: Option<u64>,
    #[serde(rename = "networkFeeMicroUSD", alias = "networkFeeMicroUsd")]
    pub network_fee_micro_usd: Option<u64>,
    pub tx_hash: Option<String>,
    pub status: SpendReceiptStatus,
    #[serde(alias = "leavesThisMac")]
    pub leaves_this_device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub funding_kind: Option<SpendFundingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_source: Option<SpendCostSource>,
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
}

impl SpendReceipt {
    pub fn effective_funding_kind(&self) -> SpendFundingKind {
        self.funding_kind.unwrap_or_else(|| {
            if self.network.is_none() {
                SpendFundingKind::AccountCredit
            } else {
                SpendFundingKind::WalletPayment
            }
        })
    }

    pub fn is_account_credit(&self) -> bool {
        self.effective_funding_kind() == SpendFundingKind::AccountCredit
    }

    pub fn rail_label(&self) -> String {
        if self.is_account_credit() {
            let mut chars = self.provider.chars();
            let cap = match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Provider".to_string(),
            };
            return format!("{cap} account · {}", self.asset);
        }
        if let Some(net) = self.network {
            return format!("{} · {}", net.name(), self.asset);
        }
        self.asset.clone()
    }

    pub fn usage_detail_summary(&self) -> Option<String> {
        let source = self.cost_source?;
        match source {
            SpendCostSource::Reported => {
                let diem = self.diem_credits_micro_usd.unwrap_or(0);
                let usd = self.usd_credits_micro_usd.unwrap_or(0);
                if diem > 0 && usd > 0 {
                    Some(format!(
                        "{} DIEM + {} USD/bundled",
                        format_diem(diem),
                        format_micro_usd(usd)
                    ))
                } else if diem > 0 {
                    Some(format!("{} DIEM credits", format_diem(diem)))
                } else if usd > 0 {
                    Some(format!("{} USD/bundled credits", format_micro_usd(usd)))
                } else {
                    None
                }
            }
            SpendCostSource::Estimated => Some(match self.actual_charge_micro_usd {
                Some(actual) => format!("Est. {} (cost omitted)", format_micro_usd(actual)),
                None => "Estimated usage (cost omitted)".to_string(),
            }),
            SpendCostSource::Unknown => Some("Usage unknown (unresolved)".to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpendDecision {
    Approved { reservation_id: Uuid },
    IdempotentReplay { receipt: Box<SpendReceipt> },
    Rejected(SpendRejection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSpendSummary {
    #[serde(rename = "spentTodayMicroUSD", alias = "spentTodayMicroUsd")]
    pub spent_today_micro_usd: u64,
    #[serde(rename = "reservedMicroUSD", alias = "reservedMicroUsd")]
    pub reserved_micro_usd: u64,
    #[serde(rename = "spentThisMonthMicroUSD", alias = "spentThisMonthMicroUsd")]
    pub spent_this_month_micro_usd: u64,
    #[serde(
        rename = "reservedThisMonthMicroUSD",
        alias = "reservedThisMonthMicroUsd"
    )]
    pub reserved_this_month_micro_usd: u64,
}

impl AppSpendSummary {
    pub fn remaining_today_micro_usd(&self, limit: u64) -> u64 {
        let committed = self
            .spent_today_micro_usd
            .saturating_add(self.reserved_micro_usd);
        limit.saturating_sub(committed)
    }

    pub fn remaining_this_month_micro_usd(&self, limit: u64) -> u64 {
        let committed = self
            .spent_this_month_micro_usd
            .saturating_add(self.reserved_this_month_micro_usd);
        limit.saturating_sub(committed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendSnapshot {
    #[serde(rename = "spentTodayMicroUSD", alias = "spentTodayMicroUsd")]
    pub spent_today_micro_usd: u64,
    #[serde(rename = "reservedMicroUSD", alias = "reservedMicroUsd")]
    pub reserved_micro_usd: u64,
    #[serde(rename = "spentThisMonthMicroUSD", alias = "spentThisMonthMicroUsd")]
    pub spent_this_month_micro_usd: u64,
    #[serde(
        rename = "reservedThisMonthMicroUSD",
        alias = "reservedThisMonthMicroUsd"
    )]
    pub reserved_this_month_micro_usd: u64,
    pub recent_receipts: Vec<SpendReceipt>,
    pub app_totals: BTreeMap<Uuid, AppSpendSummary>,
    pub corruption: Option<CorruptLedgerState>,
}

impl SpendSnapshot {
    pub fn spend_summary_for(&self, app_id: Uuid) -> AppSpendSummary {
        self.app_totals.get(&app_id).copied().unwrap_or_default()
    }

    pub fn remaining_today_micro_usd(&self, limit: u64) -> u64 {
        if self.corruption.is_some() {
            return 0;
        }
        let committed = self
            .spent_today_micro_usd
            .saturating_add(self.reserved_micro_usd);
        limit.saturating_sub(committed)
    }

    pub fn remaining_this_month_micro_usd(&self, limit: u64) -> u64 {
        if self.corruption.is_some() {
            return 0;
        }
        let committed = self
            .spent_this_month_micro_usd
            .saturating_add(self.reserved_this_month_micro_usd);
        limit.saturating_sub(committed)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLedger {
    receipts: Vec<SpendReceipt>,
    #[serde(rename = "dailyCommittedMicroUSD", alias = "dailyCommittedMicroUsd")]
    daily_committed_micro_usd: BTreeMap<String, u64>,
    #[serde(
        default,
        rename = "dailyCommittedByAppMicroUSD",
        alias = "dailyCommittedByAppMicroUsd"
    )]
    daily_committed_by_app_micro_usd: Option<BTreeMap<String, u64>>,
    #[serde(
        default,
        rename = "monthlyCommittedMicroUSD",
        alias = "monthlyCommittedMicroUsd"
    )]
    monthly_committed_micro_usd: Option<BTreeMap<String, u64>>,
    #[serde(
        default,
        rename = "monthlyCommittedByAppMicroUSD",
        alias = "monthlyCommittedByAppMicroUsd"
    )]
    monthly_committed_by_app_micro_usd: Option<BTreeMap<String, u64>>,
}

/// Deterministic spending ledger enforcing exact micro-USD budgets, atomic reservations,
/// chain-ID verification, idempotency, crash recovery, and fail-closed corrupt-ledger quarantine.
pub struct SpendLedger {
    receipts: Vec<SpendReceipt>,
    daily_committed_micro_usd: BTreeMap<String, u64>,
    daily_committed_by_app_micro_usd: BTreeMap<String, u64>,
    monthly_committed_micro_usd: BTreeMap<String, u64>,
    monthly_committed_by_app_micro_usd: BTreeMap<String, u64>,
    corrupt_state: Option<CorruptLedgerState>,
    quarantined_path: Option<PathBuf>,
    file: Option<PathBuf>,
    max_stored_receipts: usize,
}

impl SpendLedger {
    const MAX_TRACKED_DAYS: usize = 14;
    const MAX_TRACKED_MONTHS: usize = 12;

    pub fn in_memory() -> Self {
        Self::open(None, 200)
    }

    pub fn open(file: Option<PathBuf>, max_stored_receipts: usize) -> Self {
        let mut ledger = Self {
            receipts: Vec::new(),
            daily_committed_micro_usd: BTreeMap::new(),
            daily_committed_by_app_micro_usd: BTreeMap::new(),
            monthly_committed_micro_usd: BTreeMap::new(),
            monthly_committed_by_app_micro_usd: BTreeMap::new(),
            corrupt_state: None,
            quarantined_path: None,
            file: file.clone(),
            max_stored_receipts,
        };

        let Some(path) = file else {
            return ledger;
        };
        if !path.exists() {
            return ledger;
        }

        let data = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                ledger.corrupt_state = Some(CorruptLedgerState {
                    quarantined_file: None,
                    detected_at: Utc::now(),
                    reason: format!("unreadable file: {err}"),
                });
                return ledger;
            }
        };

        let (loaded_receipts, loaded_daily, loaded_daily_app, loaded_monthly, loaded_monthly_app) =
            if let Ok(persisted) = serde_json::from_slice::<PersistedLedger>(&data) {
                (
                    persisted.receipts,
                    Some(persisted.daily_committed_micro_usd),
                    persisted.daily_committed_by_app_micro_usd,
                    persisted.monthly_committed_micro_usd,
                    persisted.monthly_committed_by_app_micro_usd,
                )
            } else if let Ok(legacy) = serde_json::from_slice::<Vec<SpendReceipt>>(&data) {
                (legacy, None, None, None, None)
            } else {
                // Fail closed: preserve unreadable bytes in an owner-only `.corrupt-*.json`
                // backup and refuse spending until explicit user recovery.
                let quarantine = quarantine_corrupt_bytes(&data, &path);
                let name = quarantine
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                ledger.quarantined_path = quarantine;
                ledger.corrupt_state = Some(CorruptLedgerState {
                    quarantined_file: name,
                    detected_at: Utc::now(),
                    reason: format!("corrupt JSON ledger ({} bytes)", data.len()),
                });
                return ledger;
            };

        // Fail-closed crash recovery: promote any persisted `.reserved` entry to `.ambiguous`
        // and count its authorized ceiling against daily/monthly spend.
        let mut promoted_ambiguous = Vec::new();
        ledger.receipts = loaded_receipts
            .into_iter()
            .map(|mut item| {
                if item.status == SpendReceiptStatus::Reserved {
                    item.status = SpendReceiptStatus::Ambiguous;
                    promoted_ambiguous.push(item.clone());
                }
                item
            })
            .collect();

        if let Some(mut daily) = loaded_daily {
            for r in &promoted_ambiguous {
                let key = day_key(r.timestamp);
                let entry = daily.entry(key).or_insert(0);
                *entry = entry.saturating_add(r.authorized_max_micro_usd);
            }
            ledger.daily_committed_micro_usd = daily;
        } else {
            for r in &ledger.receipts {
                let amount = committed_amount_for_receipt(r);
                if amount > 0 {
                    let key = day_key(r.timestamp);
                    let entry = ledger.daily_committed_micro_usd.entry(key).or_insert(0);
                    *entry = entry.saturating_add(amount);
                }
            }
        }

        if let Some(mut daily_app) = loaded_daily_app {
            for r in &promoted_ambiguous {
                if let Some(app_id) = r.app_id {
                    let key = app_day_key(r.timestamp, app_id);
                    let entry = daily_app.entry(key).or_insert(0);
                    *entry = entry.saturating_add(r.authorized_max_micro_usd);
                }
            }
            ledger.daily_committed_by_app_micro_usd = daily_app;
        } else {
            for r in &ledger.receipts {
                let Some(app_id) = r.app_id else { continue };
                let amount = committed_amount_for_receipt(r);
                if amount > 0 {
                    let key = app_day_key(r.timestamp, app_id);
                    let entry = ledger
                        .daily_committed_by_app_micro_usd
                        .entry(key)
                        .or_insert(0);
                    *entry = entry.saturating_add(amount);
                }
            }
        }

        if let Some(mut monthly) = loaded_monthly {
            for r in &promoted_ambiguous {
                let key = month_key(r.timestamp);
                let entry = monthly.entry(key).or_insert(0);
                *entry = entry.saturating_add(r.authorized_max_micro_usd);
            }
            ledger.monthly_committed_micro_usd = monthly;
        } else {
            for (d_key, amount) in &ledger.daily_committed_micro_usd {
                if d_key.len() >= 7 {
                    let m_key = d_key[..7].to_string();
                    let entry = ledger.monthly_committed_micro_usd.entry(m_key).or_insert(0);
                    *entry = entry.saturating_add(*amount);
                }
            }
        }

        if let Some(mut monthly_app) = loaded_monthly_app {
            for r in &promoted_ambiguous {
                if let Some(app_id) = r.app_id {
                    let key = app_month_key(r.timestamp, app_id);
                    let entry = monthly_app.entry(key).or_insert(0);
                    *entry = entry.saturating_add(r.authorized_max_micro_usd);
                }
            }
            ledger.monthly_committed_by_app_micro_usd = monthly_app;
        } else {
            for (ad_key, amount) in &ledger.daily_committed_by_app_micro_usd {
                if let Some((day, app)) = ad_key.split_once('|')
                    && day.len() >= 7
                {
                    let key = format!("{}|{app}", &day[..7]);
                    let entry = ledger
                        .monthly_committed_by_app_micro_usd
                        .entry(key)
                        .or_insert(0);
                    *entry = entry.saturating_add(*amount);
                }
            }
        }

        ledger
    }

    pub fn is_corrupted(&self) -> bool {
        self.corrupt_state.is_some()
    }

    pub fn quarantined_file_path(&self) -> Option<&Path> {
        self.quarantined_path.as_deref()
    }

    /// Evaluates `quote` deterministically and atomically reserves up to `quote.max_micro_usd`
    /// against today's & this month's global and optional per-app budgets before signing/paying.
    pub fn authorize(
        &mut self,
        quote: &SpendQuote,
        policy: &SpendPolicy,
        app_daily_limit_micro_usd: Option<u64>,
        app_monthly_limit_micro_usd: Option<u64>,
        app_per_call_limit_micro_usd: Option<u64>,
        now: DateTime<Utc>,
    ) -> SpendDecision {
        // 1. Always verify chain ID matches the manifest before signing any on-chain wallet payment.
        if quote.funding_kind == SpendFundingKind::WalletPayment {
            let Some(network) = quote.network else {
                return SpendDecision::Rejected(SpendRejection::NetworkNotAllowed(
                    PaymentNetworkId::Base,
                ));
            };
            let expected_chain = network.chain_id();
            let actual_chain = quote.expected_chain_id.unwrap_or(0);
            if actual_chain != expected_chain {
                return SpendDecision::Rejected(SpendRejection::WrongChain {
                    expected: expected_chain,
                    actual: actual_chain,
                    network,
                });
            }
        }

        // 2. Idempotency check: retries never double-charge or double-reserve.
        if let Some(existing) = self
            .receipts
            .iter()
            .find(|r| r.idempotency_key == quote.idempotency_key)
        {
            match existing.status {
                SpendReceiptStatus::Settled => {
                    return SpendDecision::IdempotentReplay {
                        receipt: Box::new(existing.clone()),
                    };
                }
                SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous => {
                    return SpendDecision::Rejected(SpendRejection::DuplicateInFlight {
                        idempotency_key: quote.idempotency_key.clone(),
                    });
                }
                SpendReceiptStatus::Released | SpendReceiptStatus::Failed => {}
            }
        }

        let has_per_app_cap = quote.app_id.is_some()
            && (app_daily_limit_micro_usd.is_some()
                || app_monthly_limit_micro_usd.is_some()
                || app_per_call_limit_micro_usd.is_some());
        if (policy.enabled || has_per_app_cap)
            && let Some(corrupt) = &self.corrupt_state
        {
            return SpendDecision::Rejected(SpendRejection::LedgerCorrupted {
                quarantined_path: corrupt.quarantined_file.clone(),
                reason: corrupt.reason.clone(),
            });
        }

        // 3. Enforce global deterministic spending policy when enabled.
        if policy.enabled {
            if quote.funding_kind == SpendFundingKind::WalletPayment {
                let network = quote.network.unwrap_or(PaymentNetworkId::Base);
                if quote.network.is_none() || !policy.allowed_networks.contains(&network) {
                    return SpendDecision::Rejected(SpendRejection::NetworkNotAllowed(network));
                }
            }
            if !policy.allowed_providers.is_empty()
                && !policy
                    .allowed_providers
                    .contains(&quote.provider.to_lowercase())
            {
                return SpendDecision::Rejected(SpendRejection::ProviderNotAllowed(
                    quote.provider.clone(),
                ));
            }
            if !policy.allowed_recipients.is_empty() {
                let target = quote
                    .recipient
                    .as_deref()
                    .map(str::to_lowercase)
                    .unwrap_or_default();
                if target.is_empty() || !policy.allowed_recipients.contains(&target) {
                    return SpendDecision::Rejected(SpendRejection::RecipientNotAllowed(
                        quote
                            .recipient
                            .clone()
                            .unwrap_or_else(|| "(missing)".to_string()),
                    ));
                }
            }
            if quote.max_micro_usd > policy.per_call_limit_micro_usd {
                return SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit {
                    requested: quote.max_micro_usd,
                    limit: policy.per_call_limit_micro_usd,
                });
            }
            let (spent, reserved) = self.totals_today(now);
            let committed = spent.saturating_add(reserved);
            let remaining = policy.daily_limit_micro_usd.saturating_sub(committed);
            if quote.max_micro_usd > remaining {
                return SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit {
                    requested: quote.max_micro_usd,
                    remaining,
                    limit: policy.daily_limit_micro_usd,
                });
            }
            if let Some(monthly_limit) = policy.monthly_limit_micro_usd {
                let (m_spent, m_reserved) = self.totals_this_month(now);
                let m_committed = m_spent.saturating_add(m_reserved);
                let m_remaining = monthly_limit.saturating_sub(m_committed);
                if quote.max_micro_usd > m_remaining {
                    return SpendDecision::Rejected(SpendRejection::ExceedsMonthlyLimit {
                        requested: quote.max_micro_usd,
                        remaining: m_remaining,
                        limit: monthly_limit,
                    });
                }
            }
        }

        // 4. Enforce per-app daily, monthly, and per-request limits when configured.
        if let Some(app_id) = quote.app_id {
            if let Some(app_per_call) = app_per_call_limit_micro_usd
                && quote.max_micro_usd > app_per_call
            {
                return SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit {
                    requested: quote.max_micro_usd,
                    limit: app_per_call,
                });
            }
            let summary = self.totals_for_app(app_id, now);
            if let Some(app_daily) = app_daily_limit_micro_usd {
                let remaining = summary.remaining_today_micro_usd(app_daily);
                if quote.max_micro_usd > remaining {
                    return SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit {
                        requested: quote.max_micro_usd,
                        remaining,
                        limit: app_daily,
                    });
                }
            }
            if let Some(app_monthly) = app_monthly_limit_micro_usd {
                let remaining = summary.remaining_this_month_micro_usd(app_monthly);
                if quote.max_micro_usd > remaining {
                    return SpendDecision::Rejected(SpendRejection::ExceedsMonthlyLimit {
                        requested: quote.max_micro_usd,
                        remaining,
                        limit: app_monthly,
                    });
                }
            }
        }

        // 5. Atomically reserve budget and persist.
        let id = Uuid::new_v4();
        let receipt = SpendReceipt {
            id,
            idempotency_key: quote.idempotency_key.clone(),
            app_id: quote.app_id,
            timestamp: now,
            service: quote.service.clone(),
            provider: quote.provider.clone(),
            recipient: quote.recipient.clone(),
            network: quote.network,
            chain_id: quote.expected_chain_id,
            asset: quote.asset.clone(),
            authorized_max_micro_usd: quote.max_micro_usd,
            actual_charge_micro_usd: None,
            network_fee_micro_usd: None,
            tx_hash: None,
            status: SpendReceiptStatus::Reserved,
            leaves_this_device: quote.leaves_this_device.clone(),
            funding_kind: Some(quote.funding_kind),
            cost_source: None,
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: None,
        };
        self.receipts.insert(0, receipt);
        self.trim_stored_receipts();
        self.persist();
        SpendDecision::Approved { reservation_id: id }
    }

    /// Reconciles a `.reserved` receipt once settlement completes.
    pub fn settle(
        &mut self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        network_fee_micro_usd: Option<u64>,
        tx_hash: Option<String>,
    ) {
        self.settle_detailed(
            reservation_id,
            actual_micro_usd,
            network_fee_micro_usd,
            tx_hash,
            None,
            None,
            None,
        );
    }

    /// Reconciles a `.reserved` receipt with explicit cost source and credit
    /// breakdown (DIEM vs USD/bundled credits vs estimated token usage).
    #[allow(clippy::too_many_arguments)]
    pub fn settle_detailed(
        &mut self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        network_fee_micro_usd: Option<u64>,
        tx_hash: Option<String>,
        cost_source: Option<SpendCostSource>,
        diem_credits_micro_usd: Option<u64>,
        usd_credits_micro_usd: Option<u64>,
    ) {
        let Some(index) = self
            .receipts
            .iter()
            .position(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved)
        else {
            return;
        };
        self.receipts[index].actual_charge_micro_usd = Some(actual_micro_usd);
        self.receipts[index].network_fee_micro_usd = network_fee_micro_usd;
        self.receipts[index].tx_hash = tx_hash;
        self.receipts[index].status = SpendReceiptStatus::Settled;
        self.receipts[index].cost_source = cost_source;
        self.receipts[index].diem_credits_micro_usd = diem_credits_micro_usd;
        self.receipts[index].usd_credits_micro_usd = usd_credits_micro_usd;
        let committed = actual_micro_usd.saturating_add(network_fee_micro_usd.unwrap_or(0));
        let ts = self.receipts[index].timestamp;
        let app_id = self.receipts[index].app_id;
        self.record_committed_spend(committed, ts, app_id);
        self.trim_stored_receipts();
        self.persist();
    }

    /// Marks an uncertain in-flight reservation as `.ambiguous`, conservatively counting its
    /// reserved ceiling against today's and this month's spend.
    pub fn mark_ambiguous(&mut self, reservation_id: Uuid) {
        self.mark_ambiguous_with_source(reservation_id, SpendCostSource::Unknown);
    }

    /// Marks an uncertain or unpriced reservation as `.ambiguous` with explicit `cost_source`.
    pub fn mark_ambiguous_with_source(
        &mut self,
        reservation_id: Uuid,
        cost_source: SpendCostSource,
    ) {
        let Some(index) = self
            .receipts
            .iter()
            .position(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved)
        else {
            return;
        };
        self.receipts[index].status = SpendReceiptStatus::Ambiguous;
        self.receipts[index].cost_source = Some(cost_source);
        let ceiling = self.receipts[index].authorized_max_micro_usd;
        let ts = self.receipts[index].timestamp;
        let app_id = self.receipts[index].app_id;
        self.record_committed_spend(ceiling, ts, app_id);
        self.trim_stored_receipts();
        self.persist();
    }

    /// Releases a `.reserved` receipt after a failed or cancelled call so budget returns.
    pub fn release(&mut self, reservation_id: Uuid, failed: bool) {
        let Some(index) = self
            .receipts
            .iter()
            .position(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved)
        else {
            return;
        };
        self.receipts[index].status = if failed {
            SpendReceiptStatus::Failed
        } else {
            SpendReceiptStatus::Released
        };
        self.trim_stored_receipts();
        self.persist();
    }

    /// Point-in-time summary for UI and CloakDoor budget planning.
    pub fn snapshot(&self, now: DateTime<Utc>) -> SpendSnapshot {
        let (spent_today, reserved_today) = self.totals_today(now);
        let (spent_month, reserved_month) = self.totals_this_month(now);
        SpendSnapshot {
            spent_today_micro_usd: spent_today,
            reserved_micro_usd: reserved_today,
            spent_this_month_micro_usd: spent_month,
            reserved_this_month_micro_usd: reserved_month,
            recent_receipts: self.receipts.iter().take(30).cloned().collect(),
            app_totals: self.all_app_totals(now),
            corruption: self.corrupt_state.clone(),
        }
    }

    /// Returns all persisted privacy-safe spending receipts (newest first) for
    /// Funds → Activity summaries and accounting exports.
    pub fn all_receipts(&self) -> Vec<SpendReceipt> {
        self.receipts.clone()
    }

    /// Explicit recovery path after a corrupt ledger has been quarantined.
    /// Clears the corruption block, optionally carries forward a conservative spend floor
    /// for today, writes a fresh valid owner-only ledger, and returns the preserved backup path.
    /// A ledger that is not quarantined is left as it is, so its totals and limits stand.
    pub fn acknowledge_and_reset_corrupt_ledger(
        &mut self,
        carry_forward_spent_today_micro_usd: u64,
        now: DateTime<Utc>,
    ) -> Option<PathBuf> {
        self.corrupt_state.take()?;
        let backup = self.quarantined_path.take();
        self.receipts.clear();
        self.daily_committed_micro_usd.clear();
        self.daily_committed_by_app_micro_usd.clear();
        self.monthly_committed_micro_usd.clear();
        self.monthly_committed_by_app_micro_usd.clear();
        if carry_forward_spent_today_micro_usd > 0 {
            self.record_committed_spend(carry_forward_spent_today_micro_usd, now, None);
        }
        self.persist();
        backup
    }

    /// Clears finalized receipts from display history while preserving committed spend totals
    /// so clearing history never resets limits.
    pub fn clear_history(&mut self) {
        if self.corrupt_state.is_some() {
            return;
        }
        self.receipts
            .retain(|r| r.status == SpendReceiptStatus::Reserved);
        self.persist();
    }

    fn totals_today(&self, now: DateTime<Utc>) -> (u64, u64) {
        let key = day_key(now);
        let spent = self
            .daily_committed_micro_usd
            .get(&key)
            .copied()
            .unwrap_or(0);
        let start = start_of_local_day(now);
        let reserved = self
            .receipts
            .iter()
            .filter(|r| r.status == SpendReceiptStatus::Reserved && r.timestamp >= start)
            .fold(0u64, |acc, r| acc.saturating_add(r.authorized_max_micro_usd));
        (spent, reserved)
    }

    fn totals_this_month(&self, now: DateTime<Utc>) -> (u64, u64) {
        let key = month_key(now);
        let spent = self
            .monthly_committed_micro_usd
            .get(&key)
            .copied()
            .unwrap_or(0);
        let reserved = self
            .receipts
            .iter()
            .filter(|r| r.status == SpendReceiptStatus::Reserved && month_key(r.timestamp) == key)
            .fold(0u64, |acc, r| acc.saturating_add(r.authorized_max_micro_usd));
        (spent, reserved)
    }

    fn totals_for_app(&self, app_id: Uuid, now: DateTime<Utc>) -> AppSpendSummary {
        let day_spent = self
            .daily_committed_by_app_micro_usd
            .get(&app_day_key(now, app_id))
            .copied()
            .unwrap_or(0);
        let m_key = month_key(now);
        let month_spent = self
            .monthly_committed_by_app_micro_usd
            .get(&app_month_key(now, app_id))
            .copied()
            .unwrap_or(0);
        let start = start_of_local_day(now);
        let mut day_reserved = 0u64;
        let mut month_reserved = 0u64;
        for r in &self.receipts {
            if r.app_id == Some(app_id) && r.status == SpendReceiptStatus::Reserved {
                if r.timestamp >= start {
                    day_reserved = day_reserved.saturating_add(r.authorized_max_micro_usd);
                }
                if month_key(r.timestamp) == m_key {
                    month_reserved = month_reserved.saturating_add(r.authorized_max_micro_usd);
                }
            }
        }
        AppSpendSummary {
            spent_today_micro_usd: day_spent,
            reserved_micro_usd: day_reserved,
            spent_this_month_micro_usd: month_spent,
            reserved_this_month_micro_usd: month_reserved,
        }
    }

    fn all_app_totals(&self, now: DateTime<Utc>) -> BTreeMap<Uuid, AppSpendSummary> {
        let day_prefix = format!("{}|", day_key(now));
        let month_prefix = format!("{}|", month_key(now));
        let m_key = month_key(now);
        let start = start_of_local_day(now);

        let mut ids = BTreeSet::new();
        for k in self.daily_committed_by_app_micro_usd.keys() {
            if let Some(rest) = k.strip_prefix(&day_prefix)
                && let Ok(id) = Uuid::parse_str(rest)
            {
                ids.insert(id);
            }
        }
        for k in self.monthly_committed_by_app_micro_usd.keys() {
            if let Some(rest) = k.strip_prefix(&month_prefix)
                && let Ok(id) = Uuid::parse_str(rest)
            {
                ids.insert(id);
            }
        }
        for r in &self.receipts {
            if r.status == SpendReceiptStatus::Reserved
                && let Some(app_id) = r.app_id
                && (r.timestamp >= start || month_key(r.timestamp) == m_key)
            {
                ids.insert(app_id);
            }
        }

        let mut out = BTreeMap::new();
        for id in ids {
            out.insert(id, self.totals_for_app(id, now));
        }
        out
    }

    fn record_committed_spend(&mut self, micro_usd: u64, date: DateTime<Utc>, app_id: Option<Uuid>) {
        let d_key = day_key(date);
        let d_entry = self.daily_committed_micro_usd.entry(d_key).or_insert(0);
        *d_entry = d_entry.saturating_add(micro_usd);

        let m_key = month_key(date);
        let m_entry = self.monthly_committed_micro_usd.entry(m_key).or_insert(0);
        *m_entry = m_entry.saturating_add(micro_usd);

        if let Some(id) = app_id {
            let ad_key = app_day_key(date, id);
            let ad_entry = self
                .daily_committed_by_app_micro_usd
                .entry(ad_key)
                .or_insert(0);
            *ad_entry = ad_entry.saturating_add(micro_usd);

            let am_key = app_month_key(date, id);
            let am_entry = self
                .monthly_committed_by_app_micro_usd
                .entry(am_key)
                .or_insert(0);
            *am_entry = am_entry.saturating_add(micro_usd);
        }

        if self.daily_committed_micro_usd.len() > Self::MAX_TRACKED_DAYS {
            let keep: BTreeSet<String> = self
                .daily_committed_micro_usd
                .keys()
                .rev()
                .take(Self::MAX_TRACKED_DAYS)
                .cloned()
                .collect();
            self.daily_committed_micro_usd
                .retain(|k, _| keep.contains(k));
            self.daily_committed_by_app_micro_usd
                .retain(|k, _| k.split('|').next().is_some_and(|day| keep.contains(day)));
        }

        if self.monthly_committed_micro_usd.len() > Self::MAX_TRACKED_MONTHS {
            let keep: BTreeSet<String> = self
                .monthly_committed_micro_usd
                .keys()
                .rev()
                .take(Self::MAX_TRACKED_MONTHS)
                .cloned()
                .collect();
            self.monthly_committed_micro_usd
                .retain(|k, _| keep.contains(k));
            self.monthly_committed_by_app_micro_usd.retain(|k, _| {
                k.split('|')
                    .next()
                    .is_some_and(|month| keep.contains(month))
            });
        }
    }

    fn trim_stored_receipts(&mut self) {
        while self.receipts.len() > self.max_stored_receipts {
            let Some(idx) = self
                .receipts
                .iter()
                .rposition(|r| r.status != SpendReceiptStatus::Reserved)
            else {
                break;
            };
            self.receipts.remove(idx);
        }
    }

    fn persist(&self) {
        // Fail closed: NEVER overwrite an unreadable ledger file on disk until explicit recovery.
        if self.corrupt_state.is_some() {
            return;
        }
        let Some(path) = &self.file else {
            return;
        };
        let payload = PersistedLedger {
            receipts: self.receipts.clone(),
            daily_committed_micro_usd: self.daily_committed_micro_usd.clone(),
            daily_committed_by_app_micro_usd: Some(self.daily_committed_by_app_micro_usd.clone()),
            monthly_committed_micro_usd: Some(self.monthly_committed_micro_usd.clone()),
            monthly_committed_by_app_micro_usd: Some(
                self.monthly_committed_by_app_micro_usd.clone(),
            ),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
            let _ = storage::write_owner_only_atomically(path, &bytes);
        }
    }
}

fn committed_amount_for_receipt(r: &SpendReceipt) -> u64 {
    match r.status {
        SpendReceiptStatus::Settled => r
            .actual_charge_micro_usd
            .unwrap_or(r.authorized_max_micro_usd)
            .saturating_add(r.network_fee_micro_usd.unwrap_or(0)),
        SpendReceiptStatus::Ambiguous => r.authorized_max_micro_usd,
        SpendReceiptStatus::Reserved
        | SpendReceiptStatus::Released
        | SpendReceiptStatus::Failed => 0,
    }
}

fn day_key(dt: DateTime<Utc>) -> String {
    let local = dt.with_timezone(&Local);
    format!(
        "{:04}-{:02}-{:02}",
        local.year(),
        local.month(),
        local.day()
    )
}

fn month_key(dt: DateTime<Utc>) -> String {
    let local = dt.with_timezone(&Local);
    format!("{:04}-{:02}", local.year(), local.month())
}

fn app_day_key(dt: DateTime<Utc>, app_id: Uuid) -> String {
    format!("{}|{app_id}", day_key(dt))
}

fn app_month_key(dt: DateTime<Utc>, app_id: Uuid) -> String {
    format!("{}|{app_id}", month_key(dt))
}

fn start_of_local_day(dt: DateTime<Utc>) -> DateTime<Utc> {
    let local = dt.with_timezone(&Local);
    let date = local.date_naive();
    let naive_midnight = date.and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&naive_midnight)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(dt)
}

fn quarantine_corrupt_bytes(data: &[u8], original: &Path) -> Option<PathBuf> {
    let dir = original.parent()?;
    let stamp = Utc::now()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
        .replace(':', "-");
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("spend-ledger");
    let ext = original
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("json");
    let suffix = &Uuid::new_v4().to_string()[..8];
    let backup = dir.join(format!("{stem}.corrupt-{stamp}-{suffix}.{ext}"));
    storage::write_owner_only_atomically(&backup, data).ok()?;
    Some(backup)
}

/// Per-provider breakdown for unified multi-rail Cloud Spend Activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSpendProviderBreakdown {
    pub provider_id: String,
    pub provider_name: String,
    pub request_count: usize,
    pub reported_count: usize,
    pub estimated_count: usize,
    pub unresolved_count: usize,
    pub diem_micro_usd: u64,
    pub account_credit_usd_micro_usd: u64,
    pub wallet_stablecoin_micro_usd: u64,
    pub total_compute_micro_usd: u64,
    pub share_of_compute: f64,
}

/// Privacy-safe multi-rail cloud spend summary strictly separating DIEM credits,
/// account credits, wallet stablecoins, and unresolved/ambiguous events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSpendSummary {
    pub timeframe: String,
    pub provider_filter: String,
    pub generated_at: DateTime<Utc>,
    pub total_requests: usize,
    pub reported_count: usize,
    pub estimated_count: usize,
    pub unresolved_count: usize,
    pub diem_credits_micro_usd: u64,
    pub account_credits_usd_micro_usd: u64,
    pub wallet_stablecoin_micro_usd: u64,
    pub total_compute_micro_usd: u64,
    pub provider_breakdowns: Vec<CloudSpendProviderBreakdown>,
    pub receipts: Vec<SpendReceipt>,
}

fn normalize_provider_id(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    if lower.contains("venice") {
        "venice".to_string()
    } else if lower.contains("boundless") || lower.contains("tempo") {
        "boundless".to_string()
    } else if lower.contains("near") {
        "near".to_string()
    } else if lower.contains("zkapi") || lower.contains("anon") {
        "zkapi".to_string()
    } else {
        lower
    }
}

fn display_provider_name(provider_id: &str) -> String {
    match provider_id {
        "venice" => "Venice".to_string(),
        "boundless" => "Boundless".to_string(),
        "near" => "NEAR AI".to_string(),
        "zkapi" => "Anon Inference".to_string(),
        other => other.to_string(),
    }
}

/// Summarizes persisted `SpendReceipt` records across timeframe (`"today"`, `"7d"`,
/// `"30d"`, `"all"`) and provider filter (`"all"`, `"venice"`, `"boundless"`, `"near"`, `"zkapi"`).
pub fn summarize_spend_receipts(
    receipts: &[SpendReceipt],
    timeframe: &str,
    provider_filter: &str,
    now: DateTime<Utc>,
) -> CloudSpendSummary {
    let cutoff: Option<DateTime<Utc>> = match timeframe {
        "today" => {
            let local_now = now.with_timezone(&Local);
            Local
                .with_ymd_and_hms(local_now.year(), local_now.month(), local_now.day(), 0, 0, 0)
                .single()
                .map(|dt| dt.with_timezone(&Utc))
        }
        "7d" | "sevenDays" => Some(now - chrono::Duration::days(7)),
        "30d" | "thirtyDays" => Some(now - chrono::Duration::days(30)),
        _ => None,
    };
    let filter_norm = provider_filter.trim().to_lowercase();

    let mut filtered: Vec<SpendReceipt> = receipts
        .iter()
        .filter(|r| {
            if let Some(min_ts) = cutoff
                && r.timestamp < min_ts
            {
                return false;
            }
            if filter_norm.is_empty() || filter_norm == "all" {
                return true;
            }
            normalize_provider_id(&r.provider) == filter_norm
        })
        .cloned()
        .collect();
    filtered.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));

    let mut total_requests = 0usize;
    let mut reported_count = 0usize;
    let mut estimated_count = 0usize;
    let mut unresolved_count = 0usize;
    let mut total_diem = 0u64;
    let mut total_account_usd = 0u64;
    let mut total_wallet_stablecoin = 0u64;
    let mut total_compute = 0u64;

    #[derive(Default)]
    struct Acc {
        request_count: usize,
        reported_count: usize,
        estimated_count: usize,
        unresolved_count: usize,
        diem_micro_usd: u64,
        account_credit_usd_micro_usd: u64,
        wallet_stablecoin_micro_usd: u64,
        total_compute_micro_usd: u64,
    }
    let mut by_provider: BTreeMap<String, Acc> = BTreeMap::new();

    for r in &filtered {
        if matches!(
            r.status,
            SpendReceiptStatus::Released | SpendReceiptStatus::Failed
        ) {
            continue;
        }
        let pid = normalize_provider_id(&r.provider);
        total_requests += 1;
        let acc = by_provider.entry(pid.clone()).or_default();
        acc.request_count += 1;

        if r.status == SpendReceiptStatus::Reserved {
            continue;
        }
        if r.status == SpendReceiptStatus::Ambiguous
            || r.cost_source == Some(SpendCostSource::Unknown)
        {
            unresolved_count += 1;
            acc.unresolved_count += 1;
            continue;
        }

        if r.cost_source == Some(SpendCostSource::Estimated) {
            estimated_count += 1;
            acc.estimated_count += 1;
        } else {
            reported_count += 1;
            acc.reported_count += 1;
        }

        let compute = r.actual_charge_micro_usd.unwrap_or(0);
        total_compute = total_compute.saturating_add(compute);
        acc.total_compute_micro_usd = acc.total_compute_micro_usd.saturating_add(compute);

        match r.effective_funding_kind() {
            SpendFundingKind::AccountCredit => {
                let diem = r.diem_credits_micro_usd.unwrap_or(0);
                let usd = r.usd_credits_micro_usd.unwrap_or(0);
                if diem > 0 {
                    total_diem = total_diem.saturating_add(diem);
                    acc.diem_micro_usd = acc.diem_micro_usd.saturating_add(diem);
                }
                if usd > 0 {
                    total_account_usd = total_account_usd.saturating_add(usd);
                    acc.account_credit_usd_micro_usd =
                        acc.account_credit_usd_micro_usd.saturating_add(usd);
                } else if diem == 0 && compute > 0 {
                    total_account_usd = total_account_usd.saturating_add(compute);
                    acc.account_credit_usd_micro_usd =
                        acc.account_credit_usd_micro_usd.saturating_add(compute);
                }
            }
            SpendFundingKind::WalletPayment => {
                if pid != "zkapi" && compute > 0 {
                    total_wallet_stablecoin = total_wallet_stablecoin.saturating_add(compute);
                    acc.wallet_stablecoin_micro_usd =
                        acc.wallet_stablecoin_micro_usd.saturating_add(compute);
                }
            }
        }
    }

    let mut breakdowns: Vec<CloudSpendProviderBreakdown> = by_provider
        .into_iter()
        .map(|(pid, acc)| {
            let share = if total_compute > 0 {
                acc.total_compute_micro_usd as f64 / total_compute as f64
            } else {
                0.0
            };
            CloudSpendProviderBreakdown {
                provider_name: display_provider_name(&pid),
                provider_id: pid,
                request_count: acc.request_count,
                reported_count: acc.reported_count,
                estimated_count: acc.estimated_count,
                unresolved_count: acc.unresolved_count,
                diem_micro_usd: acc.diem_micro_usd,
                account_credit_usd_micro_usd: acc.account_credit_usd_micro_usd,
                wallet_stablecoin_micro_usd: acc.wallet_stablecoin_micro_usd,
                total_compute_micro_usd: acc.total_compute_micro_usd,
                share_of_compute: share,
            }
        })
        .collect();
    breakdowns.sort_by(|a, b| {
        b.total_compute_micro_usd
            .cmp(&a.total_compute_micro_usd)
            .then_with(|| b.request_count.cmp(&a.request_count))
            .then_with(|| a.provider_name.cmp(&b.provider_name))
    });

    CloudSpendSummary {
        timeframe: timeframe.to_string(),
        provider_filter: provider_filter.to_string(),
        generated_at: now,
        total_requests,
        reported_count,
        estimated_count,
        unresolved_count,
        diem_credits_micro_usd: total_diem,
        account_credits_usd_micro_usd: total_account_usd,
        wallet_stablecoin_micro_usd: total_wallet_stablecoin,
        total_compute_micro_usd: total_compute,
        provider_breakdowns: breakdowns,
        receipts: filtered,
    }
}

fn format_micro_decimal(micro: u64) -> String {
    format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000)
}

fn escape_csv_cell(raw: &str) -> String {
    let mut cleaned = raw.replace("\r\n", " ").replace(['\n', '\r'], " ");
    if matches!(
        cleaned.chars().next(),
        Some('=' | '+' | '-' | '@' | '\t')
    ) {
        cleaned.insert(0, '\'');
    }
    if cleaned.contains([',', '"', '\'']) {
        let escaped = cleaned.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        cleaned
    }
}

/// RFC 4180 formula-hardened metadata-only CSV accounting export.
pub fn export_spend_receipts_csv(summary: &CloudSpendSummary) -> String {
    let mut rows = vec![
        "timestamp_utc,provider,service,funding_kind,cost_source,status,rail,compute_usd,diem_credits,usd_credits,note".to_string(),
    ];
    for r in &summary.receipts {
        let funding = match r.effective_funding_kind() {
            SpendFundingKind::WalletPayment => "wallet_payment",
            SpendFundingKind::AccountCredit => "account_credit",
        };
        let source = match r.cost_source {
            Some(SpendCostSource::Reported) => "reported",
            Some(SpendCostSource::Estimated) => "estimated",
            Some(SpendCostSource::Unknown) => "unknown",
            None => "",
        };
        let status = match r.status {
            SpendReceiptStatus::Reserved => "reserved",
            SpendReceiptStatus::Settled => "settled",
            SpendReceiptStatus::Ambiguous => "ambiguous",
            SpendReceiptStatus::Released => "released",
            SpendReceiptStatus::Failed => "failed",
        };
        let fields = [
            r.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true),
            display_provider_name(&normalize_provider_id(&r.provider)),
            r.service.clone(),
            funding.to_string(),
            source.to_string(),
            status.to_string(),
            r.rail_label(),
            r.actual_charge_micro_usd
                .map(format_micro_decimal)
                .unwrap_or_default(),
            r.diem_credits_micro_usd
                .map(format_micro_decimal)
                .unwrap_or_default(),
            r.usd_credits_micro_usd
                .map(format_micro_decimal)
                .unwrap_or_default(),
            r.usage_detail_summary()
                .unwrap_or_else(|| r.leaves_this_device.clone()),
        ];
        let line: Vec<String> = fields.iter().map(|f| escape_csv_cell(f)).collect();
        rows.push(line.join(","));
    }
    format!("{}\r\n", rows.join("\r\n"))
}

/// Pretty-printed JSON accounting report (metadata only).
pub fn export_spend_receipts_json(summary: &CloudSpendSummary) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_quote(key: &str, max_micro_usd: u64, app_id: Option<Uuid>) -> SpendQuote {
        SpendQuote {
            idempotency_key: key.to_string(),
            app_id,
            service: "Connected App".to_string(),
            provider: "boundless".to_string(),
            recipient: None,
            network: Some(PaymentNetworkId::Tempo),
            expected_chain_id: Some(PaymentNetworkId::Tempo.chain_id()),
            asset: "USDC.e".to_string(),
            max_micro_usd,
            leaves_this_device: "Rewritten prompt only".to_string(),
            funding_kind: SpendFundingKind::WalletPayment,
        }
    }

    #[test]
    fn micro_usd_formatting_and_parsing_exact() {
        assert_eq!(format_micro_usd(0), "$0.00");
        assert_eq!(format_micro_usd(500_000), "$0.50");
        assert_eq!(format_micro_usd(5_000_000), "$5.00");
        assert_eq!(format_micro_usd(12_345_600), "$12.3456");
        assert_eq!(parse_usd_to_micro("$5"), Some(5_000_000));
        assert_eq!(parse_usd_to_micro("$0.50"), Some(500_000));
        assert_eq!(parse_usd_to_micro("12.345678"), Some(12_345_678));
        assert_eq!(parse_usd_to_micro("-1.00"), None);
    }

    #[test]
    fn enforces_caps_idempotency_and_per_app_limits() {
        let now = Utc::now();
        let mut ledger = SpendLedger::in_memory();
        let mut policy = SpendPolicy::enabled_defaults();
        policy.daily_limit_micro_usd = 1_000_000; // $1.00
        policy.per_call_limit_micro_usd = 600_000; // $0.60

        let app_id = Uuid::new_v4();

        // Wrong chain rejected
        let mut bad_chain = sample_quote("q-chain", 100_000, Some(app_id));
        bad_chain.expected_chain_id = Some(999);
        assert!(matches!(
            ledger.authorize(&bad_chain, &policy, None, None, None, now),
            SpendDecision::Rejected(SpendRejection::WrongChain { .. })
        ));

        // Exceeds per-call cap
        let big = sample_quote("q-big", 700_000, Some(app_id));
        assert!(matches!(
            ledger.authorize(&big, &policy, None, None, None, now),
            SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit { .. })
        ));

        // Approve & settle $0.40
        let q1 = sample_quote("q-1", 500_000, Some(app_id));
        let res_id = match ledger.authorize(&q1, &policy, Some(500_000), None, None, now) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            other => panic!("Expected Approved, got {other:?}"),
        };
        // Duplicate in-flight blocked
        assert!(matches!(
            ledger.authorize(&q1, &policy, Some(500_000), None, None, now),
            SpendDecision::Rejected(SpendRejection::DuplicateInFlight { .. })
        ));
        ledger.settle(res_id, 400_000, None, Some("0xabc".to_string()));

        // Settled idempotency key replays cleanly
        assert!(matches!(
            ledger.authorize(&q1, &policy, Some(500_000), None, None, now),
            SpendDecision::IdempotentReplay { .. }
        ));

        // Per-app daily limit ($0.50) has only $0.10 remaining -> $0.20 rejected!
        let q2 = sample_quote("q-2", 200_000, Some(app_id));
        assert!(matches!(
            ledger.authorize(&q2, &policy, Some(500_000), None, None, now),
            SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit {
                remaining: 100_000,
                limit: 500_000,
                ..
            })
        ));

        // Clearing history never resets committed spend totals
        ledger.clear_history();
        let snap = ledger.snapshot(now);
        assert_eq!(snap.spent_today_micro_usd, 400_000);
        assert!(snap.recent_receipts.is_empty());
    }

    #[test]
    fn corrupt_ledger_quarantines_fail_closed_and_recovers_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("spend-ledger.json");
        let corrupt_bytes = b"{not-valid-json-corrupted-disk!!!";
        fs::write(&ledger_path, corrupt_bytes).unwrap();

        let mut ledger = SpendLedger::open(Some(ledger_path.clone()), 200);
        assert!(ledger.is_corrupted());
        let backup = ledger.quarantined_file_path().unwrap().to_path_buf();
        assert!(backup.exists());
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains(".corrupt-")
        );
        assert_eq!(fs::read(&backup).unwrap(), corrupt_bytes);

        let policy = SpendPolicy::enabled_defaults();
        let q = sample_quote("q-corrupt", 50_000, None);
        let decision = ledger.authorize(&q, &policy, None, None, None, Utc::now());
        match decision {
            SpendDecision::Rejected(rej @ SpendRejection::LedgerCorrupted { .. }) => {
                assert_eq!(rej.door_error_code(), "spend_ledger_corrupted");
                assert_eq!(rej.door_http_status(), 503);
            }
            other => panic!("Expected LedgerCorrupted, got {other:?}"),
        }

        // Snapshot reports 0 remaining while corrupted
        let snap = ledger.snapshot(Utc::now());
        assert!(snap.corruption.is_some());
        assert_eq!(snap.remaining_today_micro_usd(5_000_000), 0);

        // Explicit recovery with conservative carry-forward restores operation
        let recovered_backup = ledger.acknowledge_and_reset_corrupt_ledger(250_000, Utc::now());
        assert_eq!(recovered_backup, Some(backup));
        assert!(!ledger.is_corrupted());
        assert_eq!(ledger.snapshot(Utc::now()).spent_today_micro_usd, 250_000);
        assert!(matches!(
            ledger.authorize(&q, &policy, None, None, None, Utc::now()),
            SpendDecision::Approved { .. }
        ));
    }

    #[test]
    fn a_ledger_that_is_not_quarantined_is_never_reset() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("spend-ledger.json");
        let now = Utc::now();
        let policy = SpendPolicy::enabled_defaults();
        let mut ledger = SpendLedger::open(Some(ledger_path.clone()), 200);
        let app = Uuid::new_v4();
        let settled = sample_quote("q-settled", 300_000, Some(app));
        let SpendDecision::Approved { reservation_id } =
            ledger.authorize(&settled, &policy, None, None, None, now)
        else {
            panic!("Expected the first request to be approved");
        };
        ledger.settle(reservation_id, 250_000, None, None);
        let pending = sample_quote("q-pending", 200_000, Some(app));
        assert!(matches!(
            ledger.authorize(&pending, &policy, None, None, None, now),
            SpendDecision::Approved { .. }
        ));
        let before = ledger.snapshot(now);
        let on_disk = fs::read(&ledger_path).unwrap();

        assert_eq!(ledger.acknowledge_and_reset_corrupt_ledger(0, now), None);

        assert_eq!(ledger.snapshot(now), before);
        assert_eq!(before.spent_today_micro_usd, 250_000);
        assert_eq!(before.reserved_micro_usd, 200_000);
        assert_eq!(fs::read(&ledger_path).unwrap(), on_disk);
    }

    #[test]
    fn crash_recovery_promotes_reserved_receipts_to_ambiguous_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("spend-ledger.json");
        let now = Utc::now();
        let mut policy = SpendPolicy::enabled_defaults();
        policy.daily_limit_micro_usd = 500_000;
        policy.per_call_limit_micro_usd = 500_000;

        {
            let mut ledger = SpendLedger::open(Some(ledger_path.clone()), 200);
            let q = sample_quote("q-crash", 400_000, None);
            assert!(matches!(
                ledger.authorize(&q, &policy, None, None, None, now),
                SpendDecision::Approved { .. }
            ));
            // Simulate abrupt crash without settling or releasing.
        }

        // Re-open ledger: reserved receipt must be promoted to Ambiguous and count against daily budget!
        let mut recovered = SpendLedger::open(Some(ledger_path), 200);
        let snap = recovered.snapshot(now);
        assert_eq!(snap.spent_today_micro_usd, 400_000);
        assert_eq!(snap.reserved_micro_usd, 0);
        assert_eq!(snap.recent_receipts[0].status, SpendReceiptStatus::Ambiguous);

        // Only $0.10 remains today -> $0.20 must be rejected!
        let q2 = sample_quote("q-after-crash", 200_000, None);
        assert!(matches!(
            recovered.authorize(&q2, &policy, None, None, None, now),
            SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit {
                remaining: 100_000,
                ..
            })
        ));
    }

    #[test]
    fn account_credit_enforces_caps_without_evm_network_and_separates_rails_in_summary_and_exports() {
        let now = Utc::now();
        let mut ledger = SpendLedger::in_memory();
        let mut policy = SpendPolicy::enabled_defaults();
        policy.allowed_networks.clear(); // No EVM chains enabled at all!
        policy.daily_limit_micro_usd = 1_000_000; // $1.00
        policy.per_call_limit_micro_usd = 500_000; // $0.50

        let venice_quote = SpendQuote {
            idempotency_key: "venice-diem-1".to_string(),
            app_id: None,
            service: "=CMD|'/C calc'!A0 · Venice".to_string(), // Formula-injection payload test
            provider: "venice".to_string(),
            recipient: None,
            network: None,
            expected_chain_id: None,
            funding_kind: SpendFundingKind::AccountCredit,
            asset: "Venice credits".to_string(),
            max_micro_usd: 300_000,
            leaves_this_device: "Rewritten prompt only".to_string(),
        };
        let res_venice = match ledger.authorize(&venice_quote, &policy, None, None, None, now) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            other => panic!("AccountCredit should not require EVM networks, got {other:?}"),
        };
        ledger.settle_detailed(
            res_venice,
            250_000,
            None,
            None,
            Some(SpendCostSource::Reported),
            Some(200_000),
            Some(50_000),
        );

        let near_quote = SpendQuote {
            idempotency_key: "near-credit-1".to_string(),
            app_id: None,
            service: "Connected App · NEAR".to_string(),
            provider: "near".to_string(),
            recipient: None,
            network: None,
            expected_chain_id: None,
            funding_kind: SpendFundingKind::AccountCredit,
            asset: "NEAR credits".to_string(),
            max_micro_usd: 200_000,
            leaves_this_device: "Rewritten prompt only".to_string(),
        };
        let res_near = match ledger.authorize(&near_quote, &policy, None, None, None, now) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            other => panic!("NEAR AccountCredit should approve, got {other:?}"),
        };
        ledger.mark_ambiguous_with_source(res_near, SpendCostSource::Unknown);

        // Exceeding remaining daily cap ($1.00 - $0.25 - $0.20 = $0.55; per-call cap is $0.50)
        // must still reject AccountCredit quotes!
        let mut over_cap = venice_quote.clone();
        over_cap.idempotency_key = "venice-over-cap".to_string();
        over_cap.max_micro_usd = 600_000;
        assert!(matches!(
            ledger.authorize(&over_cap, &policy, None, None, None, now),
            SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit { .. })
        ));

        let receipts = ledger.all_receipts();
        assert_eq!(receipts.len(), 2);
        let summary = summarize_spend_receipts(&receipts, "all", "all", now);
        assert_eq!(summary.diem_credits_micro_usd, 200_000);
        assert_eq!(summary.account_credits_usd_micro_usd, 50_000);
        assert_eq!(summary.wallet_stablecoin_micro_usd, 0);
        assert_eq!(summary.unresolved_count, 1);
        assert_eq!(summary.reported_count, 1);
        assert_eq!(summary.provider_breakdowns.len(), 2);

        let csv = export_spend_receipts_csv(&summary);
        // Formula injection in service field must be neutralized with leading single quote.
        assert!(csv.contains("'=CMD|'/C calc'!A0"));
        assert!(csv.contains("0.200000"));
        assert!(csv.contains("account_credit"));
        assert!(csv.contains("unknown"));

        let json_bytes = export_spend_receipts_json(&summary).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(parsed["diemCreditsMicroUsd"], 200_000);
        assert_eq!(parsed["accountCreditsUsdMicroUsd"], 50_000);
        assert_eq!(parsed["unresolvedCount"], 1);
        assert_eq!(parsed["receipts"].as_array().unwrap().len(), 2);
    }
}
