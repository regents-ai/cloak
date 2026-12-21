use std::collections::{BTreeMap, BTreeSet}; use std::fs; use std::path::{Path, PathBuf}; use chrono::{DateTime, Datelike, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize}; const APPLE_REF_EPOCH_UNIX_SECS: f64 = 978_307_200.0;
fn parse_flexible_ts_value(v: &serde_json::Value) -> Option<DateTime<Utc>> { match v {
        serde_json::Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc)), serde_json::Value::Number(n) => {
            let secs = n.as_f64().filter(|x| x.is_finite())? + APPLE_REF_EPOCH_UNIX_SECS; DateTime::from_timestamp(secs.floor() as i64, ((secs - secs.floor()) * 1e9) as u32) }
        _ => None, } }
fn de_flexible_ts<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> { let v = serde_json::Value::deserialize(d)?;
    parse_flexible_ts_value(&v).ok_or_else(|| serde::de::Error::custom("invalid timestamp")) }
fn de_opt_flexible_ts<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> { let v = Option::<serde_json::Value>::deserialize(d)?; match v {
        None | Some(serde_json::Value::Null) => Ok(None), Some(val) => parse_flexible_ts_value(&val).map(Some).ok_or_else(|| serde::de::Error::custom("invalid timestamp")), } }
use thiserror::Error; use uuid::Uuid; use crate::storage;
type SpendGuardRamSnapshot = (
    Vec<SpendReceipt>,
    BTreeMap<String, u64>,
    BTreeMap<String, u64>,
    BTreeMap<String, u64>,
    BTreeMap<String, u64>,
    BTreeMap<Uuid, SettledSpendRecord>,
    Option<DateTime<Utc>>,
);

/// Durable settlement record independent of clearable UI receipt history.
/// Preserves idempotency verification and refund crediting even after `clear_history()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettledSpendRecord {
    pub idempotency_key: String,
    #[serde(deserialize_with = "de_flexible_ts")]
    pub timestamp: DateTime<Utc>,
    #[serde(rename = "appID", alias = "appId")]
    pub app_id: Option<Uuid>,
    pub settled: bool,
    pub committed_micro_usd: u64,
    #[serde(default)]
    pub refunded_micro_usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
}
/// Reviewed single-source manifest for Cloak's four payment networks (`PaymentNetworks.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum PaymentNetworkId { Ethereum, Base, Tempo,
    Arc, }
impl PaymentNetworkId { pub const ALL: [Self; 4] = [Self::Ethereum, Self::Base, Self::Tempo, Self::Arc];
    pub const fn name(self) -> &'static str { match self { Self::Ethereum => "Ethereum", Self::Base => "Base", Self::Tempo => "Tempo", Self::Arc => "Arc" } }
    pub const fn chain_id(self) -> u64 { match self { Self::Ethereum => 1, Self::Base => 8453, Self::Tempo => 4217, Self::Arc => 5042 } }
    pub const fn accepts_chain_id(self, chain_id: u64) -> bool { match self { Self::Ethereum => chain_id == 1, Self::Base => matches!(chain_id, 8453 | 84532),
            Self::Tempo => matches!(chain_id, 4217 | 42431), Self::Arc => chain_id == 5042, } } }
pub(crate) fn format_micro_units(micro: u64, prefix: &str) -> String {
    let (whole, rem) = (micro / 1_000_000, micro % 1_000_000);
    if rem % 10_000 == 0 {
        return format!("{prefix}{whole}.{:02}", rem / 10_000);
    }
    let mut frac = format!("{rem:06}");
    while frac.len() > 2 && frac.ends_with('0') {
        frac.pop();
    }
    format!("{prefix}{whole}.{frac}")
}
pub fn format_micro_usd(micro_usd: u64) -> String { format_micro_units(micro_usd, "$") }
pub fn format_diem(micro_units: u64) -> String { format_micro_units(micro_units, "") }
pub fn parse_usd_to_micro(input: &str) -> Option<u64> { let trimmed = input.trim(); let stripped = trimmed.strip_prefix('$').unwrap_or(trimmed).replace(',', "");
    if stripped.is_empty() || stripped.starts_with('-') { return None; } let mut parts = stripped.split('.'); let whole_str = match parts.next()? { "" => "0", w => w };
    let frac_raw = parts.next().unwrap_or("");
    if parts.next().is_some() || !whole_str.bytes().all(|b| b.is_ascii_digit()) || !frac_raw.bytes().all(|b| b.is_ascii_digit()) || frac_raw.len() > 6 { return None; }
    whole_str.parse::<u64>().ok()?.checked_mul(1_000_000)?.checked_add(format!("{frac_raw:0<6}").parse::<u64>().ok()?) }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpendPolicy { pub enabled: bool,
    #[serde(rename = "dailyLimitMicroUSD", alias = "dailyLimitMicroUsd")] pub daily_limit_micro_usd: u64, #[serde(rename = "monthlyLimitMicroUSD", alias = "monthlyLimitMicroUsd")]
    pub monthly_limit_micro_usd: Option<u64>, #[serde(rename = "perCallLimitMicroUSD", alias = "perCallLimitMicroUsd")] pub per_call_limit_micro_usd: u64,
    pub allowed_networks: BTreeSet<PaymentNetworkId>, pub allowed_providers: BTreeSet<String>, pub allowed_recipients: BTreeSet<String>, }
impl SpendPolicy { pub const DEFAULT_DAILY_LIMIT_MICRO_USD: u64 = 5_000_000; pub const DEFAULT_MONTHLY_LIMIT_MICRO_USD: u64 = 50_000_000;
    pub const DEFAULT_PER_CALL_LIMIT_MICRO_USD: u64 = 500_000;
    pub fn enabled_defaults() -> Self { Self { enabled: true, daily_limit_micro_usd: Self::DEFAULT_DAILY_LIMIT_MICRO_USD,
            monthly_limit_micro_usd: Some(Self::DEFAULT_MONTHLY_LIMIT_MICRO_USD), per_call_limit_micro_usd: Self::DEFAULT_PER_CALL_LIMIT_MICRO_USD,
            allowed_networks: PaymentNetworkId::ALL.into_iter().collect(), allowed_providers: BTreeSet::new(), allowed_recipients: BTreeSet::new(), } }
    pub fn disabled() -> Self { Self { enabled: false, monthly_limit_micro_usd: None, ..Self::enabled_defaults() } }
    pub fn normalized(mut self) -> Self { self.allowed_providers = self.allowed_providers.into_iter().map(|s| s.to_lowercase()).collect();
        self.allowed_recipients = self.allowed_recipients.into_iter().map(|s| s.to_lowercase()).collect(); self } }
impl Default for SpendPolicy { fn default() -> Self { Self::enabled_defaults() } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum SpendFundingKind { WalletPayment, AccountCredit }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "lowercase")] pub enum SpendCostSource { Reported, Estimated, Unknown }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpendQuote { pub idempotency_key: String, #[serde(alias = "appID")]
    pub app_id: Option<Uuid>, pub service: String, pub provider: String, pub recipient: Option<String>, pub network: Option<PaymentNetworkId>, #[serde(alias = "expectedChainID")]
    pub expected_chain_id: Option<u64>, pub asset: String, #[serde(alias = "maxMicroUSD")] pub max_micro_usd: u64, #[serde(alias = "leavesThisMac")] pub leaves_this_device: String,
    pub funding_kind: SpendFundingKind, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CorruptLedgerState { pub quarantined_file: Option<String>,
    pub detected_at: DateTime<Utc>, pub reason: String, }
#[derive(Debug, Error, Clone, PartialEq, Eq)] pub enum SpendRejection { #[error("Blocked before signing: {} expects chain ID {expected}, not {actual}.", network.name())]
    WrongChain { expected: u64, actual: u64, network: PaymentNetworkId }, #[error("Blocked by Cloak Spend Guardrails: {} is not enabled in your allowed networks.", .0.name())]
    NetworkNotAllowed(PaymentNetworkId), #[error("Blocked by Cloak Spend Guardrails: provider '{0}' is not in your allowlist.")] ProviderNotAllowed(String),
    #[error("Blocked by Cloak Spend Guardrails: recipient {0} is not in your allowlist.")] RecipientNotAllowed(String),
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your per-call cap of {}.", format_micro_usd(*requested), format_micro_usd(*limit))]
    ExceedsPerCallLimit { requested: u64, limit: u64 },
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your remaining daily budget ({} left of {}).", format_micro_usd(*requested), format_micro_usd(*remaining), format_micro_usd(*limit))]
    ExceedsDailyLimit { requested: u64, remaining: u64, limit: u64 },
    #[error("Blocked by Cloak Spend Guardrails: max cost {} exceeds your remaining monthly budget ({} left of {}).", format_micro_usd(*requested), format_micro_usd(*remaining), format_micro_usd(*limit))]
    ExceedsMonthlyLimit { requested: u64, remaining: u64, limit: u64 }, #[error("Blocked duplicate payment retry while an identical authorization is already in flight.")]
    DuplicateInFlight { idempotency_key: String },
    #[error("Blocked by Cloak Spend Guardrails: spending ledger could not be verified ({reason}).{} Recover and reset Spend Guardrails in Connected Apps before resuming paid sends.", quarantined_path.as_deref().map(|p| format!(" Unreadable ledger preserved at {p}.")).unwrap_or_default())]
    LedgerCorrupted { quarantined_path: Option<String>, reason: String },
    #[error("Blocked by Cloak Spend Guardrails: system clock moved backward before the ledger's last recorded timestamp. Restore accurate system time before resuming paid sends.")]
    ClockRollback { observed: DateTime<Utc>, high_water_mark: DateTime<Utc> },
    #[error(
        "Blocked by Cloak Spend Guardrails: spending ledger could not be persisted ({reason}). \
         Signing and dispatch paused for safety."
    )]
    PersistenceFailed { reason: String },
}
impl SpendRejection {
    pub const fn door_error_code(&self) -> &'static str { match self { Self::LedgerCorrupted { .. } => "spend_ledger_corrupted",
            Self::ClockRollback { .. } => "spend_clock_rollback", Self::PersistenceFailed { .. } => "spend_ledger_persistence_failed", _ => "budget_limit_exceeded", } }
    pub const fn door_http_status(&self) -> u16 { match self { Self::LedgerCorrupted { .. } | Self::ClockRollback { .. } | Self::PersistenceFailed { .. } => 503, _ => 402 } } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum SpendReceiptStatus { Reserved, Settled, Ambiguous, Released, Failed }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpendReceipt { pub id: Uuid, pub idempotency_key: String,
    #[serde(rename = "appID", alias = "appId")] pub app_id: Option<Uuid>, #[serde(deserialize_with = "de_flexible_ts")] pub timestamp: DateTime<Utc>, pub service: String,
    pub provider: String, pub recipient: Option<String>, #[serde(default)] pub network: Option<PaymentNetworkId>, #[serde(default, rename = "chainID", alias = "chainId")]
    pub chain_id: Option<u64>, pub asset: String, #[serde(rename = "authorizedMaxMicroUSD", alias = "authorizedMaxMicroUsd")] pub authorized_max_micro_usd: u64,
    #[serde(rename = "actualChargeMicroUSD", alias = "actualChargeMicroUsd")] pub actual_charge_micro_usd: Option<u64>,
    #[serde(rename = "networkFeeMicroUSD", alias = "networkFeeMicroUsd")] pub network_fee_micro_usd: Option<u64>, pub tx_hash: Option<String>, pub status: SpendReceiptStatus,
    #[serde(alias = "leavesThisMac")] pub leaves_this_device: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub funding_kind: Option<SpendFundingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub cost_source: Option<SpendCostSource>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "diemCreditsMicroUSD", alias = "diemCreditsMicroUsd")] pub diem_credits_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "usdCreditsMicroUSD", alias = "usdCreditsMicroUsd")] pub usd_credits_micro_usd: Option<u64>, }
impl SpendReceipt {
    pub fn effective_funding_kind(&self) -> SpendFundingKind {
        self.funding_kind.unwrap_or(if self.network.is_none() { SpendFundingKind::AccountCredit } else { SpendFundingKind::WalletPayment }) }
    pub fn is_account_credit(&self) -> bool { self.effective_funding_kind() == SpendFundingKind::AccountCredit }
    pub fn rail_label(&self) -> String { if self.is_account_credit() { let mut chars = self.provider.chars();
            let cap = chars.next().map_or_else(|| "Provider".into(), |c| format!("{}{}", c.to_uppercase(), chars.as_str())); return format!("{cap} account · {}", self.asset); }
        self.network.map_or_else(|| self.asset.clone(), |net| format!("{} · {}", net.name(), self.asset)) }
    pub fn usage_detail_summary(&self) -> Option<String> { match self.cost_source? {
            SpendCostSource::Reported => match (self.diem_credits_micro_usd.unwrap_or(0), self.usd_credits_micro_usd.unwrap_or(0)) {
                (d, u) if d > 0 && u > 0 => Some(format!("{} DIEM + {} USD/bundled", format_diem(d), format_micro_usd(u))),
                (d, _) if d > 0 => Some(format!("{} DIEM credits", format_diem(d))), (_, u) if u > 0 => Some(format!("{} USD/bundled credits", format_micro_usd(u))), _ => None, },
            SpendCostSource::Estimated => Some(self.actual_charge_micro_usd.map_or_else(|| "Estimated usage (cost omitted)".into(), |a| format!("Est. {} (cost omitted)", format_micro_usd(a)))),
            SpendCostSource::Unknown => Some("Usage unknown (unresolved)".into()), } } }
#[derive(Debug, Clone, PartialEq, Eq)] pub enum SpendDecision { Approved { reservation_id: Uuid }, IdempotentReplay { receipt: Box<SpendReceipt> }, Rejected(SpendRejection), }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct AppSpendSummary {
    #[serde(rename = "spentTodayMicroUSD", alias = "spentTodayMicroUsd")] pub spent_today_micro_usd: u64, #[serde(rename = "reservedMicroUSD", alias = "reservedMicroUsd")]
    pub reserved_micro_usd: u64, #[serde(rename = "spentThisMonthMicroUSD", alias = "spentThisMonthMicroUsd")] pub spent_this_month_micro_usd: u64,
    #[serde(rename = "reservedThisMonthMicroUSD", alias = "reservedThisMonthMicroUsd")] pub reserved_this_month_micro_usd: u64, }
impl AppSpendSummary {
    pub fn remaining_today_micro_usd(&self, limit: u64) -> u64 { limit.saturating_sub(self.spent_today_micro_usd.saturating_add(self.reserved_micro_usd)) }
    pub fn remaining_this_month_micro_usd(&self, limit: u64) -> u64 { limit.saturating_sub(self.spent_this_month_micro_usd.saturating_add(self.reserved_this_month_micro_usd)) } }
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpendSnapshot {
    #[serde(rename = "spentTodayMicroUSD", alias = "spentTodayMicroUsd")] pub spent_today_micro_usd: u64, #[serde(rename = "reservedMicroUSD", alias = "reservedMicroUsd")]
    pub reserved_micro_usd: u64, #[serde(rename = "spentThisMonthMicroUSD", alias = "spentThisMonthMicroUsd")] pub spent_this_month_micro_usd: u64,
    #[serde(rename = "reservedThisMonthMicroUSD", alias = "reservedThisMonthMicroUsd")] pub reserved_this_month_micro_usd: u64, pub recent_receipts: Vec<SpendReceipt>,
    pub app_totals: BTreeMap<Uuid, AppSpendSummary>, pub corruption: Option<CorruptLedgerState>, }
impl SpendSnapshot {
    pub fn spend_summary_for(&self, app_id: Uuid) -> AppSpendSummary { self.app_totals.get(&app_id).copied().unwrap_or_default() }
    pub fn remaining_today_micro_usd(&self, limit: u64) -> u64 {
        if self.corruption.is_some() { 0 } else { limit.saturating_sub(self.spent_today_micro_usd.saturating_add(self.reserved_micro_usd)) } }
    pub fn remaining_this_month_micro_usd(&self, limit: u64) -> u64 {
        if self.corruption.is_some() { 0 } else { limit.saturating_sub(self.spent_this_month_micro_usd.saturating_add(self.reserved_this_month_micro_usd)) } } }
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLedger {
    receipts: Vec<SpendReceipt>,
    #[serde(rename = "dailyCommittedMicroUSD", alias = "dailyCommittedMicroUsd")]
    daily_committed_micro_usd: BTreeMap<String, u64>,
    #[serde(default, rename = "dailyCommittedByAppMicroUSD", alias = "dailyCommittedByAppMicroUsd")]
    daily_committed_by_app_micro_usd: Option<BTreeMap<String, u64>>,
    #[serde(default, rename = "monthlyCommittedMicroUSD", alias = "monthlyCommittedMicroUsd")]
    monthly_committed_micro_usd: Option<BTreeMap<String, u64>>,
    #[serde(default, rename = "monthlyCommittedByAppMicroUSD", alias = "monthlyCommittedByAppMicroUsd")]
    monthly_committed_by_app_micro_usd: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    settled_records: BTreeMap<Uuid, SettledSpendRecord>,
    #[serde(default, deserialize_with = "de_opt_flexible_ts")]
    high_water_timestamp: Option<DateTime<Utc>>,
}
pub struct SpendLedger {
    receipts: Vec<SpendReceipt>,
    daily_committed_micro_usd: BTreeMap<String, u64>,
    daily_committed_by_app_micro_usd: BTreeMap<String, u64>,
    monthly_committed_micro_usd: BTreeMap<String, u64>,
    monthly_committed_by_app_micro_usd: BTreeMap<String, u64>,
    settled_records: BTreeMap<Uuid, SettledSpendRecord>,
    corrupt_state: Option<CorruptLedgerState>,
    quarantined_path: Option<PathBuf>,
    high_water_timestamp: Option<DateTime<Utc>>,
    last_persistence_error: Option<String>,
    file: Option<PathBuf>,
    disk_stamp: Option<(std::time::SystemTime, u64)>,
    max_stored_receipts: usize,
}
fn add_micro(map: &mut BTreeMap<String, u64>, key: String, delta: u64) { if delta > 0 { *map.entry(key).or_insert(0) = map.get(&key).copied().unwrap_or(0).saturating_add(delta); }
}
fn sub_micro(map: &mut BTreeMap<String, u64>, key: &str, delta: u64) { if delta > 0 && let Some(v) = map.get_mut(key) { *v = v.saturating_sub(delta); } }
fn load_or_rebuild_committed(loaded: Option<BTreeMap<String, u64>>, promoted: &[SpendReceipt], key_for: impl Fn(&SpendReceipt) -> Option<String>,
    fallback: impl FnOnce(&mut BTreeMap<String, u64>),) -> BTreeMap<String, u64> { match loaded { Some(mut m) => { for r in promoted {
                if let Some(k) = key_for(r) { add_micro(&mut m, k, r.authorized_max_micro_usd); } } m } None => { let mut m = BTreeMap::new(); fallback(&mut m); m } } }
fn check_budget_caps(requested: u64, per_call: Option<u64>, daily: Option<(u64, u64)>, monthly: Option<(u64, u64)>,) -> Option<SpendRejection> {
    if let Some(limit) = per_call && requested > limit { return Some(SpendRejection::ExceedsPerCallLimit { requested, limit }); }
    if let Some((limit, remaining)) = daily && requested > remaining { return Some(SpendRejection::ExceedsDailyLimit { requested, remaining, limit }); }
    if let Some((limit, remaining)) = monthly && requested > remaining { return Some(SpendRejection::ExceedsMonthlyLimit { requested, remaining, limit }); } None }
fn prune_committed(main: &mut BTreeMap<String, u64>, by_app: &mut BTreeMap<String, u64>, max_keys: usize) { if main.len() > max_keys {
        let keep: BTreeSet<String> = main.keys().rev().take(max_keys).cloned().collect(); main.retain(|k, _| keep.contains(k));
        by_app.retain(|k, _| k.split('|').next().is_some_and(|p| keep.contains(p))); } }
impl SpendLedger { const MAX_TRACKED_DAYS: usize = 14; const MAX_TRACKED_MONTHS: usize = 12; const FAR_FUTURE_POISON_SECS: i64 = 31 * 86_400;
    pub fn in_memory() -> Self { Self::open(None, 200) }
    pub fn open(file: Option<PathBuf>, max_stored_receipts: usize) -> Self {
        Self::open_internal(file, max_stored_receipts, true, true)
    }
    pub fn open_live(file: Option<PathBuf>, max_stored_receipts: usize) -> Self {
        Self::open_internal(file, max_stored_receipts, false, true)
    }
    pub fn open_readonly(file: Option<PathBuf>, max_stored_receipts: usize) -> Self {
        Self::open_internal(file, max_stored_receipts, false, false)
    }
    fn open_internal(
        file: Option<PathBuf>,
        max_stored_receipts: usize,
        promote_reserved: bool,
        quarantine: bool,
    ) -> Self {
        let mut ledger = Self {
            receipts: Vec::new(),
            daily_committed_micro_usd: BTreeMap::new(),
            daily_committed_by_app_micro_usd: BTreeMap::new(),
            monthly_committed_micro_usd: BTreeMap::new(),
            monthly_committed_by_app_micro_usd: BTreeMap::new(),
            settled_records: BTreeMap::new(),
            corrupt_state: None,
            quarantined_path: None,
            high_water_timestamp: None,
            last_persistence_error: None,
            disk_stamp: file.as_deref().and_then(storage::file_stamp),
            file: file.clone(),
            max_stored_receipts,
        };
        let Some(path) = file.filter(|p| p.exists()) else { return ledger };
        let data = match fs::read(&path) {
            Ok(b) => b,
            Err(err) => {
                ledger.corrupt_state = Some(CorruptLedgerState {
                    quarantined_file: None,
                    detected_at: Utc::now(),
                    reason: format!("unreadable file: {err}"),
                });
                return ledger;
            }
        };
        let (loaded_receipts, ld, lda, lm, lma, loaded_settled, loaded_hwm) =
            if let Ok(p) = serde_json::from_slice::<PersistedLedger>(&data) {
                (
                    p.receipts,
                    Some(p.daily_committed_micro_usd),
                    p.daily_committed_by_app_micro_usd,
                    p.monthly_committed_micro_usd,
                    p.monthly_committed_by_app_micro_usd,
                    p.settled_records,
                    p.high_water_timestamp,
                )
            } else if let Ok(legacy) = serde_json::from_slice::<Vec<SpendReceipt>>(&data) {
                (legacy, None, None, None, None, BTreeMap::new(), None)
            } else {
                let quarantine = if quarantine {
                    storage::quarantine_corrupt_file(&path, &data, "spend-ledger")
                } else {
                    None
                };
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
        ledger.settled_records = loaded_settled;
        let mut promoted = Vec::new();
        ledger.receipts = loaded_receipts
            .into_iter()
            .map(|mut item| {
                if promote_reserved && item.status == SpendReceiptStatus::Reserved {
                    item.status = SpendReceiptStatus::Ambiguous;
                    promoted.push(item.clone());
                }
                item
            })
            .collect();
        ledger.daily_committed_micro_usd = load_or_rebuild_committed(ld, &promoted, |r| Some(day_key(r.timestamp)), |m| {
            for r in &ledger.receipts { add_micro(m, day_key(r.timestamp), committed_amount_for_receipt(r)); } });
        ledger.daily_committed_by_app_micro_usd = load_or_rebuild_committed(lda, &promoted, |r| r.app_id.map(|id| app_day_key(r.timestamp, id)), |m| {
            for r in &ledger.receipts { if let Some(id) = r.app_id { add_micro(m, app_day_key(r.timestamp, id), committed_amount_for_receipt(r)); } } });
        ledger.monthly_committed_micro_usd = load_or_rebuild_committed(lm, &promoted, |r| Some(month_key(r.timestamp)), |m| {
            for (k, &amt) in &ledger.daily_committed_micro_usd { if k.len() >= 7 { add_micro(m, k[..7].to_string(), amt); } } });
        ledger.monthly_committed_by_app_micro_usd = load_or_rebuild_committed(lma, &promoted, |r| r.app_id.map(|id| app_month_key(r.timestamp, id)), |m| {
            for (k, &amt) in &ledger.daily_committed_by_app_micro_usd {
                if let Some((day, app)) = k.split_once('|') && day.len() >= 7 { add_micro(m, format!("{}|{app}", &day[..7]), amt); } } });
        ledger.high_water_timestamp = loaded_hwm.or_else(|| ledger.receipts.iter().map(|r| r.timestamp).max()); ledger }
    fn reload_if_changed(&mut self) {
        let Some(path) = self.file.clone() else { return; };
        if !path.is_file() { return; }
        if storage::file_stamp(&path) != self.disk_stamp {
            let fresh = Self::open_internal(Some(path), self.max_stored_receipts, false, true);
            self.disk_stamp = fresh.disk_stamp;
            if fresh.corrupt_state.is_some() {
                self.corrupt_state = fresh.corrupt_state;
                self.quarantined_path = fresh.quarantined_path;
                return;
            }
            self.receipts = fresh.receipts;
            self.daily_committed_micro_usd = fresh.daily_committed_micro_usd;
            self.daily_committed_by_app_micro_usd = fresh.daily_committed_by_app_micro_usd;
            self.monthly_committed_micro_usd = fresh.monthly_committed_micro_usd;
            self.monthly_committed_by_app_micro_usd = fresh.monthly_committed_by_app_micro_usd;
            self.settled_records = fresh.settled_records;
            self.corrupt_state = None;
            self.quarantined_path = None;
            self.high_water_timestamp = fresh.high_water_timestamp;
        }
    }
    fn with_locked_disk<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R { let Some(path) = self.file.clone() else { return f(self); };
        if !path.parent().is_some_and(|p| p.is_dir()) { return f(self); } let mut slot = Some(f);
        if let Ok(r) = storage::with_file_lock::<R, std::io::Error>(&path, || { self.reload_if_changed(); Ok((slot.take().unwrap())(self)) }) { return r; }
        (slot.take().unwrap())(self) }
    fn fold_future_clock_poison(&mut self, now: DateTime<Utc>) -> bool { let (dk, mk, mut changed) = (day_key(now), month_key(now), false);
        for (map, cutoff) in [(&mut self.daily_committed_micro_usd, dk.as_str()), (&mut self.monthly_committed_micro_usd, mk.as_str())] {
            let fut: Vec<_> = map.iter().filter(|(k, _)| k.as_str() > cutoff).map(|(k, &v)| (k.clone(), v)).collect();
            for (k, v) in fut { map.remove(&k); add_micro(map, cutoff.into(), v); changed = true; } }
        for (map, cutoff) in [(&mut self.daily_committed_by_app_micro_usd, dk.as_str()), (&mut self.monthly_committed_by_app_micro_usd, mk.as_str())] {
            let fut: Vec<_> = map.iter().filter(|(k, _)| k.split('|').next().is_some_and(|p| p > cutoff)).map(|(k, &v)| (k.clone(), v)).collect();
            for (k, v) in fut { map.remove(&k); if let Some((_, app)) = k.split_once('|') { add_micro(map, format!("{cutoff}|{app}"), v); } changed = true; } }
        if self.high_water_timestamp.is_some_and(|h| h > now) { self.high_water_timestamp = Some(now); changed = true; } changed }
    pub fn is_corrupted(&self) -> bool { self.corrupt_state.is_some() }
    pub fn quarantined_file_path(&self) -> Option<&Path> { self.quarantined_path.as_deref() }
    pub fn last_persistence_error(&self) -> Option<&str> { self.last_persistence_error.as_deref() }
    pub fn authorize(&mut self, quote: &SpendQuote, policy: &SpendPolicy, app_daily_limit_micro_usd: Option<u64>, app_monthly_limit_micro_usd: Option<u64>,
        app_per_call_limit_micro_usd: Option<u64>, now: DateTime<Utc>,) -> SpendDecision {
        self.with_locked_disk(|s| s.authorize_inner(quote, policy, app_daily_limit_micro_usd, app_monthly_limit_micro_usd, app_per_call_limit_micro_usd, now)) }
    fn authorize_inner(&mut self, quote: &SpendQuote, policy: &SpendPolicy, app_daily_limit_micro_usd: Option<u64>, app_monthly_limit_micro_usd: Option<u64>,
        app_per_call_limit_micro_usd: Option<u64>, now: DateTime<Utc>,) -> SpendDecision { if quote.funding_kind == SpendFundingKind::WalletPayment {
            let Some(network) = quote.network else { return SpendDecision::Rejected(SpendRejection::NetworkNotAllowed(PaymentNetworkId::Base)); };
            let (expected, actual) = (network.chain_id(), quote.expected_chain_id.unwrap_or(0));
            if !network.accepts_chain_id(actual) { return SpendDecision::Rejected(SpendRejection::WrongChain { expected, actual, network }); } }
        if let Some(existing) = self.receipts.iter().find(|r| r.idempotency_key == quote.idempotency_key) { match existing.status {
                SpendReceiptStatus::Settled => return SpendDecision::IdempotentReplay { receipt: Box::new(existing.clone()) },
                SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous => return SpendDecision::Rejected(SpendRejection::DuplicateInFlight { idempotency_key: quote.idempotency_key.clone() }),
                SpendReceiptStatus::Released | SpendReceiptStatus::Failed => {} } }
        if self.last_persistence_error.is_some() {
            match self.persist() {
                Ok(()) => { self.last_persistence_error = None; }
                Err(reason) => {
                    self.last_persistence_error = Some(reason.clone());
                    return SpendDecision::Rejected(SpendRejection::PersistenceFailed { reason });
                }
            }
        }
        let has_app_cap = quote.app_id.is_some() && (app_daily_limit_micro_usd.is_some() || app_monthly_limit_micro_usd.is_some() || app_per_call_limit_micro_usd.is_some());
        if (policy.enabled || has_app_cap) && let Some(c) = &self.corrupt_state {
            return SpendDecision::Rejected(SpendRejection::LedgerCorrupted { quarantined_path: c.quarantined_file.clone(), reason: c.reason.clone() }); }
        let far_future_poison = self.high_water_timestamp.is_some_and(|hwm| (hwm - now).num_seconds() > Self::FAR_FUTURE_POISON_SECS);
        let effective_now = if far_future_poison { now } else { self.high_water_timestamp.filter(|&h| now < h).unwrap_or(now) };
        let eval_now = if now < effective_now { now } else { effective_now };
        if policy.enabled { if quote.funding_kind == SpendFundingKind::WalletPayment {
                let net = quote.network.unwrap_or(PaymentNetworkId::Base);
                if quote.network.is_none() || !policy.allowed_networks.contains(&net) { return SpendDecision::Rejected(SpendRejection::NetworkNotAllowed(net)); } }
            if !policy.allowed_providers.is_empty() && !policy.allowed_providers.contains(&quote.provider.to_lowercase()) {
                return SpendDecision::Rejected(SpendRejection::ProviderNotAllowed(quote.provider.clone())); }
            if !policy.allowed_recipients.is_empty() { let target = quote.recipient.as_deref().map(str::to_lowercase).unwrap_or_default();
                if target.is_empty() || !policy.allowed_recipients.contains(&target) {
                    return SpendDecision::Rejected(SpendRejection::RecipientNotAllowed(quote.recipient.clone().unwrap_or_else(|| "(missing)".into()))); } }
            let (ds, dr) = self.totals_today(eval_now); let daily = (policy.daily_limit_micro_usd, policy.daily_limit_micro_usd.saturating_sub(ds.saturating_add(dr)));
            let monthly = policy.monthly_limit_micro_usd.map(|l| { let (ms, mr) = self.totals_this_month(eval_now); (l, l.saturating_sub(ms.saturating_add(mr))) });
            if let Some(rej) = check_budget_caps(quote.max_micro_usd, Some(policy.per_call_limit_micro_usd), Some(daily), monthly) { return SpendDecision::Rejected(rej); } }
        if let Some(app_id) = quote.app_id { let s = self.totals_for_app(app_id, eval_now); if let Some(rej) = check_budget_caps(quote.max_micro_usd,
                app_per_call_limit_micro_usd, app_daily_limit_micro_usd.map(|l| (l, s.remaining_today_micro_usd(l))),
                app_monthly_limit_micro_usd.map(|l| (l, s.remaining_this_month_micro_usd(l))),) { return SpendDecision::Rejected(rej); } }
        if far_future_poison { self.fold_future_clock_poison(now); }
        let id = Uuid::new_v4(); let prev_hwm = self.high_water_timestamp; if self.high_water_timestamp.is_none_or(|h| effective_now > h) { self.high_water_timestamp = Some(effective_now); }
        let is_credit = quote.funding_kind == SpendFundingKind::AccountCredit; self.receipts.insert(0, SpendReceipt {
            id, idempotency_key: quote.idempotency_key.clone(), app_id: quote.app_id, timestamp: effective_now,
            service: quote.service.clone(), provider: quote.provider.clone(), recipient: quote.recipient.clone(),
            network: if is_credit { None } else { quote.network }, chain_id: if is_credit { None } else { quote.expected_chain_id }, asset: quote.asset.clone(),
            authorized_max_micro_usd: quote.max_micro_usd, actual_charge_micro_usd: None, network_fee_micro_usd: None,
            tx_hash: None, status: SpendReceiptStatus::Reserved, leaves_this_device: quote.leaves_this_device.clone(),
            funding_kind: Some(quote.funding_kind), cost_source: None, diem_credits_micro_usd: None, usd_credits_micro_usd: None, }); if let Err(reason) = self.trim_and_persist() {
            if let Some(pos) = self.receipts.iter().position(|r| r.id == id) { self.receipts.remove(pos); } self.high_water_timestamp = prev_hwm;
            self.last_persistence_error = Some(reason.clone()); return SpendDecision::Rejected(SpendRejection::PersistenceFailed { reason }); } self.last_persistence_error = None;
        SpendDecision::Approved { reservation_id: id } }
    fn snapshot_ram_state(&self) -> SpendGuardRamSnapshot {
        (
            self.receipts.clone(),
            self.daily_committed_micro_usd.clone(),
            self.daily_committed_by_app_micro_usd.clone(),
            self.monthly_committed_micro_usd.clone(),
            self.monthly_committed_by_app_micro_usd.clone(),
            self.settled_records.clone(),
            self.high_water_timestamp,
        )
    }
    fn restore_ram_state(&mut self, snap: SpendGuardRamSnapshot) {
        self.receipts = snap.0;
        self.daily_committed_micro_usd = snap.1;
        self.daily_committed_by_app_micro_usd = snap.2;
        self.monthly_committed_micro_usd = snap.3;
        self.monthly_committed_by_app_micro_usd = snap.4;
        self.settled_records = snap.5;
        self.high_water_timestamp = snap.6;
    }
    fn commit_or_rollback(&mut self, prev: SpendGuardRamSnapshot) -> Result<(), String> {
        let res = self.trim_and_persist();
        if let Err(ref e) = res { self.restore_ram_state(prev); self.last_persistence_error = Some(e.clone()); } else { self.last_persistence_error = None; }
        res
    }
    pub fn settle(&mut self, reservation_id: Uuid, actual_micro_usd: u64, network_fee_micro_usd: Option<u64>, tx_hash: Option<String>) {
        self.settle_detailed(reservation_id, actual_micro_usd, network_fee_micro_usd, tx_hash, None, None, None); }
    #[allow(clippy::too_many_arguments)] pub fn settle_detailed(&mut self, reservation_id: Uuid, actual_micro_usd: u64, network_fee_micro_usd: Option<u64>, tx_hash: Option<String>,
        cost_source: Option<SpendCostSource>, diem_credits_micro_usd: Option<u64>, usd_credits_micro_usd: Option<u64>,) { self.with_locked_disk(|s| {
        if !s.receipts.iter().any(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved) { return; }
        let prev = s.snapshot_ram_state();
        let Some(r) = s.find_reserved_mut(reservation_id) else { return };
        r.actual_charge_micro_usd = Some(actual_micro_usd);
        r.network_fee_micro_usd = network_fee_micro_usd;
        r.tx_hash = tx_hash.clone();
        r.status = SpendReceiptStatus::Settled;
        r.cost_source = cost_source;
        r.diem_credits_micro_usd = diem_credits_micro_usd;
        r.usd_credits_micro_usd = usd_credits_micro_usd;
        let committed = actual_micro_usd.saturating_add(network_fee_micro_usd.unwrap_or(0));
        let (ts, app_id, idempotency_key) = (r.timestamp, r.app_id, r.idempotency_key.clone());
        s.record_committed_spend(committed, ts, app_id);
        s.settled_records.insert(
            reservation_id,
            SettledSpendRecord {
                idempotency_key,
                timestamp: ts,
                app_id,
                settled: true,
                committed_micro_usd: committed,
                refunded_micro_usd: 0,
                tx_hash,
            },
        );
        s.prune_settled_records();
        let _ = s.commit_or_rollback(prev); }); }
    pub fn mark_ambiguous(&mut self, reservation_id: Uuid) { self.mark_ambiguous_with_source(reservation_id, SpendCostSource::Unknown); }
    pub fn mark_ambiguous_with_source(&mut self, reservation_id: Uuid, cost_source: SpendCostSource) { self.with_locked_disk(|s| {
        if !s.receipts.iter().any(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved) { return; }
        let prev = s.snapshot_ram_state();
        let Some(r) = s.find_reserved_mut(reservation_id) else { return };
        r.status = SpendReceiptStatus::Ambiguous; r.cost_source = Some(cost_source); let (ceiling, ts, app_id) = (r.authorized_max_micro_usd, r.timestamp, r.app_id);
        s.record_committed_spend(ceiling, ts, app_id); let _ = s.commit_or_rollback(prev); }); }
    #[allow(clippy::too_many_arguments)] pub fn record_direct_usage(&mut self, idempotency_key: String, service: String, provider: String, funding_kind: SpendFundingKind,
        network: Option<PaymentNetworkId>, asset: String, compute_micro_usd: Option<u64>, cost_source: SpendCostSource,
        diem_credits_micro_usd: Option<u64>, usd_credits_micro_usd: Option<u64>, unresolved: bool, leaves_this_device: String, now: DateTime<Utc>,) { self.with_locked_disk(|s| {
        if s.corrupt_state.is_some() || s.receipts.iter().any(|r| r.idempotency_key == idempotency_key) { return; }
        let prev = s.snapshot_ram_state();
        let effective_now = s.high_water_timestamp.filter(|&h| now < h).unwrap_or(now); let is_credit = funding_kind == SpendFundingKind::AccountCredit;
        let chain_id = if is_credit { None } else { network.map(PaymentNetworkId::chain_id) };
        if s.high_water_timestamp.is_none_or(|h| effective_now > h) { s.high_water_timestamp = Some(effective_now); } s.receipts.insert(0, SpendReceipt {
            id: Uuid::new_v4(), idempotency_key, app_id: None, timestamp: effective_now, service, provider, recipient: None,
            network: if is_credit { None } else { network }, chain_id, asset, authorized_max_micro_usd: compute_micro_usd.unwrap_or(0),
            actual_charge_micro_usd: compute_micro_usd, network_fee_micro_usd: None, tx_hash: None,
            status: if unresolved || cost_source == SpendCostSource::Unknown { SpendReceiptStatus::Ambiguous } else { SpendReceiptStatus::Settled },
            leaves_this_device, funding_kind: Some(funding_kind), cost_source: Some(cost_source), diem_credits_micro_usd, usd_credits_micro_usd, });
        if let Some(c) = compute_micro_usd.filter(|&c| c > 0) { s.record_committed_spend(c, effective_now, None); } let _ = s.commit_or_rollback(prev); });
    }
    pub fn release(&mut self, reservation_id: Uuid, failed: bool) { self.with_locked_disk(|s| {
        if !s.receipts.iter().any(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Reserved) { return; }
        let prev = s.snapshot_ram_state();
        let Some(r) = s.find_reserved_mut(reservation_id) else { return };
        r.status = if failed { SpendReceiptStatus::Failed } else { SpendReceiptStatus::Released }; let _ = s.commit_or_rollback(prev); }); }
    /// Idempotently reconciles a `Reserved` or post-crash `Ambiguous` reservation to `Settled` or `Failed`
    /// without double-counting committed spend. Returns `Ok(true)` if transitioned, `Ok(false)` if already terminal.
    pub fn reconcile_reservation(
        &mut self,
        reservation_id: Uuid,
        actual_micro_usd: Option<u64>,
        network_fee_micro_usd: Option<u64>,
        tx_hash: Option<String>,
        failed: bool,
    ) -> Result<bool, String> {
        self.with_locked_disk(|s| {
            let Some(idx) = s.receipts.iter().position(|r| r.id == reservation_id) else {
                return Ok(false);
            };
            let prev = s.receipts[idx].status;
            if !matches!(prev, SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous) {
                return Ok(false);
            }
            let snap = s.snapshot_ram_state();
            let ts = s.receipts[idx].timestamp;
            let app_id = s.receipts[idx].app_id;
            let max_amt = s.receipts[idx].authorized_max_micro_usd;
            let idempotency_key = s.receipts[idx].idempotency_key.clone();
            let new_committed = if failed {
                s.receipts[idx].status = SpendReceiptStatus::Failed;
                0
            } else {
                let actual = actual_micro_usd.unwrap_or(max_amt);
                s.receipts[idx].actual_charge_micro_usd = Some(actual);
                s.receipts[idx].network_fee_micro_usd = network_fee_micro_usd;
                if tx_hash.is_some() {
                    s.receipts[idx].tx_hash = tx_hash.clone();
                }
                s.receipts[idx].status = SpendReceiptStatus::Settled;
                actual.saturating_add(network_fee_micro_usd.unwrap_or(0))
            };
            match prev {
                SpendReceiptStatus::Reserved if new_committed > 0 => {
                    s.record_committed_spend(new_committed, ts, app_id);
                }
                SpendReceiptStatus::Ambiguous => {
                    if new_committed > max_amt {
                        s.record_committed_spend(new_committed - max_amt, ts, app_id);
                    } else if new_committed < max_amt {
                        let diff = max_amt - new_committed;
                        sub_micro(&mut s.daily_committed_micro_usd, &day_key(ts), diff);
                        sub_micro(&mut s.monthly_committed_micro_usd, &month_key(ts), diff);
                        if let Some(id) = app_id {
                            sub_micro(&mut s.daily_committed_by_app_micro_usd, &app_day_key(ts, id), diff);
                            sub_micro(&mut s.monthly_committed_by_app_micro_usd, &app_month_key(ts, id), diff);
                        }
                    }
                }
                _ => {}
            }
            let stored_tx = s.receipts[idx].tx_hash.clone();
            s.settled_records.insert(
                reservation_id,
                SettledSpendRecord {
                    idempotency_key,
                    timestamp: ts,
                    app_id,
                    settled: !failed,
                    committed_micro_usd: new_committed,
                    refunded_micro_usd: 0,
                    tx_hash: stored_tx,
                },
            );
            s.prune_settled_records();
            s.commit_or_rollback(snap).map(|()| true)
        })
    }

    /// Looks up durable terminal state for a reservation, independent of `clear_history()`.
    pub fn lookup_reconciled(&self, reservation_id: Uuid) -> Option<SettledSpendRecord> {
        if let Some(p) = &self.file
            && p.is_file()
            && storage::file_stamp(p) != self.disk_stamp
        {
            return Self::open_live(Some(p.clone()), self.max_stored_receipts)
                .lookup_reconciled_inner(reservation_id);
        }
        self.lookup_reconciled_inner(reservation_id)
    }

    fn lookup_reconciled_inner(&self, reservation_id: Uuid) -> Option<SettledSpendRecord> {
        if let Some(rec) = self.settled_records.get(&reservation_id) {
            return Some(rec.clone());
        }
        self.receipts.iter().find_map(|r| {
            if r.id != reservation_id {
                return None;
            }
            match r.status {
                SpendReceiptStatus::Settled => Some(SettledSpendRecord {
                    idempotency_key: r.idempotency_key.clone(),
                    timestamp: r.timestamp,
                    app_id: r.app_id,
                    settled: true,
                    committed_micro_usd: committed_amount_for_receipt(r),
                    refunded_micro_usd: 0,
                    tx_hash: r.tx_hash.clone(),
                }),
                SpendReceiptStatus::Failed | SpendReceiptStatus::Released => Some(SettledSpendRecord {
                    idempotency_key: r.idempotency_key.clone(),
                    timestamp: r.timestamp,
                    app_id: r.app_id,
                    settled: false,
                    committed_micro_usd: 0,
                    refunded_micro_usd: 0,
                    tx_hash: r.tx_hash.clone(),
                }),
                SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous => None,
            }
        })
    }

    /// Durably credits a confirmed on-chain refund against a settled upfront hold,
    /// reducing daily/monthly committed totals idempotently even after `clear_history()`.
    /// Returns the newly credited micro-USD delta.
    pub fn adjust_settled_refund(
        &mut self,
        reservation_id: Uuid,
        refund_micro_usd: u64,
    ) -> Result<u64, String> {
        self.with_locked_disk(|s| {
            if s.corrupt_state.is_some() || refund_micro_usd == 0 {
                return Ok(0);
            }
            let Some(mut rec) = s.lookup_reconciled_inner(reservation_id) else {
                return Ok(0);
            };
            if !rec.settled {
                return Ok(0);
            }
            let target_refund = refund_micro_usd.min(rec.committed_micro_usd);
            let delta = target_refund.saturating_sub(rec.refunded_micro_usd);
            if delta == 0 {
                return Ok(0);
            }
            let snap = s.snapshot_ram_state();
            sub_micro(&mut s.daily_committed_micro_usd, &day_key(rec.timestamp), delta);
            sub_micro(&mut s.monthly_committed_micro_usd, &month_key(rec.timestamp), delta);
            if let Some(app_id) = rec.app_id {
                sub_micro(
                    &mut s.daily_committed_by_app_micro_usd,
                    &app_day_key(rec.timestamp, app_id),
                    delta,
                );
                sub_micro(
                    &mut s.monthly_committed_by_app_micro_usd,
                    &app_month_key(rec.timestamp, app_id),
                    delta,
                );
            }
            rec.refunded_micro_usd = target_refund;
            let net_micro = rec.committed_micro_usd.saturating_sub(target_refund);
            if let Some(r) = s
                .receipts
                .iter_mut()
                .find(|r| r.id == reservation_id && r.status == SpendReceiptStatus::Settled)
            {
                r.actual_charge_micro_usd = Some(net_micro);
            }
            s.settled_records.insert(reservation_id, rec);
            s.prune_settled_records();
            s.commit_or_rollback(snap).map(|()| delta)
        })
    }

    fn prune_settled_records(&mut self) {
        if self.settled_records.len() <= 512 {
            return;
        }
        let keep_months: BTreeSet<String> = self
            .monthly_committed_micro_usd
            .keys()
            .rev()
            .take(Self::MAX_TRACKED_MONTHS)
            .cloned()
            .collect();
        if !keep_months.is_empty() {
            self.settled_records
                .retain(|_, rec| keep_months.contains(&month_key(rec.timestamp)));
        }
    }
    fn snapshot_inner(&self, now: DateTime<Utc>) -> SpendSnapshot { let (spent_today_micro_usd, reserved_micro_usd) = self.totals_today(now);
        let (spent_this_month_micro_usd, reserved_this_month_micro_usd) = self.totals_this_month(now); SpendSnapshot {
            spent_today_micro_usd, reserved_micro_usd, spent_this_month_micro_usd, reserved_this_month_micro_usd, recent_receipts: self.receipts.iter().take(30).cloned().collect(),
            app_totals: self.all_app_totals(now), corruption: self.corrupt_state.clone(), } }
    pub fn snapshot(&self, now: DateTime<Utc>) -> SpendSnapshot {
        if let Some(p) = &self.file && p.is_file() && storage::file_stamp(p) != self.disk_stamp { return Self::open_live(Some(p.clone()), self.max_stored_receipts).snapshot_inner(now); }
        self.snapshot_inner(now) }
    pub fn all_receipts(&self) -> Vec<SpendReceipt> {
        if let Some(p) = &self.file && p.is_file() && storage::file_stamp(p) != self.disk_stamp { return Self::open_live(Some(p.clone()), self.max_stored_receipts).receipts; }
        self.receipts.clone() }
    pub fn acknowledge_and_reset_corrupt_ledger(&mut self, carry_forward_spent_today_micro_usd: u64, now: DateTime<Utc>) -> Option<PathBuf> { self.corrupt_state.as_ref()?;
        let backup = self.quarantined_path.take(); self.corrupt_state = None; self.last_persistence_error = None; self.receipts.clear(); self.daily_committed_micro_usd.clear();
        self.daily_committed_by_app_micro_usd.clear();
        self.monthly_committed_micro_usd.clear();
        self.monthly_committed_by_app_micro_usd.clear();
        self.settled_records.clear();
        self.high_water_timestamp = Some(now); if carry_forward_spent_today_micro_usd > 0 { self.record_committed_spend(carry_forward_spent_today_micro_usd, now, None); }
        self.last_persistence_error = self.persist().err(); backup }
    pub fn clear_history(&mut self) { self.with_locked_disk(|s| {
        if s.corrupt_state.is_some() { return; }
        let prev = s.receipts.clone();
        s.receipts.retain(|r| matches!(r.status, SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous));
        if let Err(err) = s.persist() { s.receipts = prev; s.last_persistence_error = Some(err); } else { s.last_persistence_error = None; }
    }); }
    fn find_reserved_mut(&mut self, id: Uuid) -> Option<&mut SpendReceipt> { self.receipts.iter_mut().find(|r| r.id == id && r.status == SpendReceiptStatus::Reserved) }
    fn totals_today(&self, now: DateTime<Utc>) -> (u64, u64) { let dk = day_key(now);
        let spent = self.daily_committed_micro_usd.range(dk.clone()..).fold(0u64, |a, (_, &v)| a.saturating_add(v));
        let reserved = self.receipts.iter().filter(|r| r.status == SpendReceiptStatus::Reserved && day_key(r.timestamp) >= dk).fold(0u64, |a, r| a.saturating_add(r.authorized_max_micro_usd));
        (spent, reserved) }
    fn totals_this_month(&self, now: DateTime<Utc>) -> (u64, u64) { let mk = month_key(now);
        let spent = self.monthly_committed_micro_usd.range(mk.clone()..).fold(0u64, |a, (_, &v)| a.saturating_add(v));
        let reserved = self.receipts.iter().filter(|r| r.status == SpendReceiptStatus::Reserved && month_key(r.timestamp) >= mk).fold(0u64, |a, r| a.saturating_add(r.authorized_max_micro_usd));
        (spent, reserved) }
    fn totals_for_app(&self, app_id: Uuid, now: DateTime<Utc>) -> AppSpendSummary { let (dk, mk, id_str, mut dr, mut mr) = (day_key(now), month_key(now), app_id.to_string(), 0u64, 0u64);
        for r in self.receipts.iter().filter(|r| r.app_id == Some(app_id) && r.status == SpendReceiptStatus::Reserved) {
            if day_key(r.timestamp) >= dk { dr = dr.saturating_add(r.authorized_max_micro_usd); }
            if month_key(r.timestamp) >= mk { mr = mr.saturating_add(r.authorized_max_micro_usd); } }
        let sum_app = |map: &BTreeMap<String, u64>, min_prefix: &str| map.iter().filter(|(k, _)| k.split_once('|').is_some_and(|(p, a)| p >= min_prefix && a == id_str)).fold(0u64, |acc, (_, &v)| acc.saturating_add(v));
        AppSpendSummary { spent_today_micro_usd: sum_app(&self.daily_committed_by_app_micro_usd, &dk), reserved_micro_usd: dr,
            spent_this_month_micro_usd: sum_app(&self.monthly_committed_by_app_micro_usd, &mk), reserved_this_month_micro_usd: mr } }
    fn all_app_totals(&self, now: DateTime<Utc>) -> BTreeMap<Uuid, AppSpendSummary> { let (dk, mk) = (day_key(now), month_key(now)); let mut ids = BTreeSet::new();
        for (map, min_p) in [(&self.daily_committed_by_app_micro_usd, dk.as_str()), (&self.monthly_committed_by_app_micro_usd, mk.as_str())] {
            ids.extend(map.keys().filter_map(|k| k.split_once('|').and_then(|(p, id)| (p >= min_p).then(|| Uuid::parse_str(id).ok()).flatten()))); }
        ids.extend(self.receipts.iter().filter(|r| r.status == SpendReceiptStatus::Reserved && (day_key(r.timestamp) >= dk || month_key(r.timestamp) >= mk)).filter_map(|r| r.app_id));
        ids.into_iter().map(|id| (id, self.totals_for_app(id, now))).collect() }
    fn record_committed_spend(&mut self, micro_usd: u64, date: DateTime<Utc>, app_id: Option<Uuid>) { add_micro(&mut self.daily_committed_micro_usd, day_key(date), micro_usd);
        add_micro(&mut self.monthly_committed_micro_usd, month_key(date), micro_usd); if let Some(id) = app_id {
            add_micro(&mut self.daily_committed_by_app_micro_usd, app_day_key(date, id), micro_usd);
            add_micro(&mut self.monthly_committed_by_app_micro_usd, app_month_key(date, id), micro_usd); }
        prune_committed(&mut self.daily_committed_micro_usd, &mut self.daily_committed_by_app_micro_usd, Self::MAX_TRACKED_DAYS);
        prune_committed(&mut self.monthly_committed_micro_usd, &mut self.monthly_committed_by_app_micro_usd, Self::MAX_TRACKED_MONTHS); }
    fn trim_and_persist(&mut self) -> Result<(), String> { while self.receipts.len() > self.max_stored_receipts {
            let Some(idx) = self.receipts.iter().rposition(|r| !matches!(r.status, SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous)) else { break }; self.receipts.remove(idx); } self.persist() }
    fn persist(&mut self) -> Result<(), String> { if self.corrupt_state.is_some() { return Ok(()); } let Some(path) = &self.file else { return Ok(()); };
        let payload = PersistedLedger {
            receipts: self.receipts.clone(),
            daily_committed_micro_usd: self.daily_committed_micro_usd.clone(),
            daily_committed_by_app_micro_usd: Some(self.daily_committed_by_app_micro_usd.clone()),
            monthly_committed_micro_usd: Some(self.monthly_committed_micro_usd.clone()),
            monthly_committed_by_app_micro_usd: Some(self.monthly_committed_by_app_micro_usd.clone()),
            settled_records: self.settled_records.clone(),
            high_water_timestamp: self.high_water_timestamp,
        };
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| format!("serialize spend ledger: {e}"))?;
        storage::write_owner_only_atomically(path, &bytes).map_err(|e| format!("write spend ledger {}: {e}", path.display()))?;
        self.disk_stamp = storage::file_stamp(path); Ok(()) } }
fn committed_amount_for_receipt(r: &SpendReceipt) -> u64 { match r.status {
        SpendReceiptStatus::Settled => r.actual_charge_micro_usd.unwrap_or(r.authorized_max_micro_usd).saturating_add(r.network_fee_micro_usd.unwrap_or(0)),
        SpendReceiptStatus::Ambiguous => r.authorized_max_micro_usd, SpendReceiptStatus::Reserved | SpendReceiptStatus::Released | SpendReceiptStatus::Failed => 0, } }
fn day_key(dt: DateTime<Utc>) -> String { format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day()) }
fn month_key(dt: DateTime<Utc>) -> String { format!("{:04}-{:02}", dt.year(), dt.month()) }
fn app_day_key(dt: DateTime<Utc>, app_id: Uuid) -> String { format!("{}|{app_id}", day_key(dt)) }
fn app_month_key(dt: DateTime<Utc>, app_id: Uuid) -> String { format!("{}|{app_id}", month_key(dt)) }
fn start_of_local_day(dt: DateTime<Utc>) -> DateTime<Utc> { dt.date_naive().and_hms_opt(0, 0, 0).map_or(dt, |n| n.and_utc()) }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudSpendProviderBreakdown { pub provider_id: String,
    pub provider_name: String, pub request_count: usize, pub reported_count: usize, pub estimated_count: usize, pub unresolved_count: usize, pub diem_micro_usd: u64,
    pub account_credit_usd_micro_usd: u64, pub wallet_stablecoin_micro_usd: u64, pub total_compute_micro_usd: u64, pub share_of_compute: f64, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CloudSpendSummary { pub timeframe: String, pub provider_filter: String,
    pub generated_at: DateTime<Utc>, pub total_requests: usize, pub reported_count: usize, pub estimated_count: usize, pub unresolved_count: usize, pub diem_credits_micro_usd: u64,
    pub account_credits_usd_micro_usd: u64, pub wallet_stablecoin_micro_usd: u64, pub total_compute_micro_usd: u64, pub provider_breakdowns: Vec<CloudSpendProviderBreakdown>,
    pub receipts: Vec<SpendReceipt>, }
fn normalize_provider_id(raw: &str) -> String { let lower = raw.trim().to_lowercase(); if lower.contains("venice") { "venice".into() }
    else if lower.contains("boundless") || lower.contains("tempo") { "boundless".into() } else if lower.contains("near") { "near".into() }
    else if lower.contains("zkapi") || lower.contains("anon") { "zkapi".into() } else if lower.contains("prime") { "prime_inference".into() }
    else if lower.contains("openrouter") { "openrouter".into() } else if lower.contains("engy") { "engy".into() } else if lower.contains("deepinfra") { "deepinfra".into() }
    else if lower.contains("akash") { "akashml".into() } else if lower.contains("malibu") { "malibu".into() } else if lower.contains("chutes") { "chutes".into() } else { lower } }
fn display_provider_name(provider_id: &str) -> String { match provider_id { "venice" => "Venice", "boundless" => "Boundless", "near" => "NEAR AI", "zkapi" => "Anon Inference",
        "prime_inference" => "Prime Inference", "openrouter" => "OpenRouter", "engy" => "Engy (SN53)",
        "deepinfra" => "DeepInfra", "akashml" => "AkashML", "malibu" => "Malibu", "chutes" => "Chutes (SN64)", "phala" => "Phala", other => other, }.into() }
pub fn summarize_spend_receipts(receipts: &[SpendReceipt], timeframe: &str, provider_filter: &str, now: DateTime<Utc>) -> CloudSpendSummary { let cutoff = match timeframe {
        "today" => Some(start_of_local_day(now)), "7d" | "sevenDays" => Some(now - chrono::Duration::days(7)), "30d" | "thirtyDays" => Some(now - chrono::Duration::days(30)),
        _ => None, }; let filter_norm = provider_filter.trim().to_lowercase(); let mut filtered: Vec<SpendReceipt> = receipts.iter()
        .filter(|r| cutoff.is_none_or(|m| r.timestamp >= m) && (filter_norm.is_empty() || filter_norm == "all" || normalize_provider_id(&r.provider) == filter_norm))
        .cloned().collect(); filtered.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));
    #[derive(Default)] struct Acc { requests: usize, reported: usize, estimated: usize, unresolved: usize, diem: u64, account_usd: u64, wallet_stable: u64, compute: u64 }
    let mut by_provider: BTreeMap<String, Acc> = BTreeMap::new(); for r in &filtered {
        if matches!(r.status, SpendReceiptStatus::Released | SpendReceiptStatus::Failed) { continue; } let pid = normalize_provider_id(&r.provider);
        let acc = by_provider.entry(pid.clone()).or_default(); acc.requests += 1; if r.status == SpendReceiptStatus::Reserved { continue; }
        if r.status == SpendReceiptStatus::Ambiguous || r.cost_source == Some(SpendCostSource::Unknown) { acc.unresolved += 1; continue; }
        if r.cost_source == Some(SpendCostSource::Estimated) { acc.estimated += 1; } else { acc.reported += 1; } let compute = r.actual_charge_micro_usd.unwrap_or(0);
        acc.compute = acc.compute.saturating_add(compute); match r.effective_funding_kind() { SpendFundingKind::AccountCredit => {
                let (diem, usd) = (r.diem_credits_micro_usd.unwrap_or(0), r.usd_credits_micro_usd.unwrap_or(0)); acc.diem = acc.diem.saturating_add(diem);
                acc.account_usd = acc.account_usd.saturating_add(if usd > 0 { usd } else if diem == 0 { compute } else { 0 }); }
            SpendFundingKind::WalletPayment if pid != "zkapi" => acc.wallet_stable = acc.wallet_stable.saturating_add(compute), SpendFundingKind::WalletPayment => {} } }
    let total_compute: u64 = by_provider.values().fold(0u64, |s, a| s.saturating_add(a.compute));
    let mut breakdowns: Vec<_> = by_provider.iter().map(|(pid, a)| CloudSpendProviderBreakdown { provider_name: display_provider_name(pid), provider_id: pid.clone(),
        request_count: a.requests, reported_count: a.reported, estimated_count: a.estimated, unresolved_count: a.unresolved,
        diem_micro_usd: a.diem, account_credit_usd_micro_usd: a.account_usd, wallet_stablecoin_micro_usd: a.wallet_stable, total_compute_micro_usd: a.compute,
        share_of_compute: if total_compute > 0 { a.compute as f64 / total_compute as f64 } else { 0.0 }, }).collect();
    breakdowns.sort_by(|a, b| b.total_compute_micro_usd.cmp(&a.total_compute_micro_usd).then_with(|| b.request_count.cmp(&a.request_count)).then_with(|| a.provider_name.cmp(&b.provider_name)));
    CloudSpendSummary { timeframe: timeframe.into(), provider_filter: provider_filter.into(), generated_at: now, total_requests: by_provider.values().map(|a| a.requests).sum(),
        reported_count: by_provider.values().map(|a| a.reported).sum(), estimated_count: by_provider.values().map(|a| a.estimated).sum(),
        unresolved_count: by_provider.values().map(|a| a.unresolved).sum(), diem_credits_micro_usd: by_provider.values().fold(0u64, |s, a| s.saturating_add(a.diem)),
        account_credits_usd_micro_usd: by_provider.values().fold(0u64, |s, a| s.saturating_add(a.account_usd)),
        wallet_stablecoin_micro_usd: by_provider.values().fold(0u64, |s, a| s.saturating_add(a.wallet_stable)),
        total_compute_micro_usd: total_compute, provider_breakdowns: breakdowns, receipts: filtered, } }
fn format_micro_decimal(micro: u64) -> String { format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000) }
fn escape_csv_cell(raw: &str) -> String { let mut cleaned = raw.replace("\r\n", " ").replace(['\n', '\r'], " ");
    if matches!(cleaned.chars().next(), Some('=' | '+' | '-' | '@' | '\t')) { cleaned.insert(0, '\''); }
    if cleaned.contains([',', '"', '\'']) { format!("\"{}\"", cleaned.replace('"', "\"\"")) } else { cleaned } }
pub fn export_spend_receipts_csv(summary: &CloudSpendSummary) -> String {
    let mut rows = vec!["timestamp_utc,provider,service,funding_kind,cost_source,status,rail,compute_usd,diem_credits,usd_credits,note".to_string()]; for r in &summary.receipts {
        let funding = match r.effective_funding_kind() { SpendFundingKind::WalletPayment => "wallet_payment", SpendFundingKind::AccountCredit => "account_credit" };
        let source = match r.cost_source { Some(SpendCostSource::Reported) => "reported", Some(SpendCostSource::Estimated) => "estimated", Some(SpendCostSource::Unknown) => "unknown", None => "" };
        let status = match r.status { SpendReceiptStatus::Reserved => "reserved", SpendReceiptStatus::Settled => "settled", SpendReceiptStatus::Ambiguous => "ambiguous", SpendReceiptStatus::Released => "released", SpendReceiptStatus::Failed => "failed" };
        let fields = [r.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true), display_provider_name(&normalize_provider_id(&r.provider)),
            r.service.clone(), funding.into(), source.into(), status.into(), r.rail_label(), r.actual_charge_micro_usd.map(format_micro_decimal).unwrap_or_default(),
            r.diem_credits_micro_usd.map(format_micro_decimal).unwrap_or_default(), r.usd_credits_micro_usd.map(format_micro_decimal).unwrap_or_default(),
            r.usage_detail_summary().unwrap_or_else(|| r.leaves_this_device.clone()),]; rows.push(fields.iter().map(|f| escape_csv_cell(f)).collect::<Vec<_>>().join(",")); }
    format!("{}\r\n", rows.join("\r\n")) }
pub fn export_spend_receipts_json(summary: &CloudSpendSummary) -> Result<Vec<u8>, serde_json::Error> { serde_json::to_vec_pretty(summary) }
/// Thread-safe spending sink so async provider calls never hold a `SpendLedger` lock across `.await`.
pub trait SpendSink: Send + Sync {
    fn authorize(&self, quote: &SpendQuote, policy: &SpendPolicy, now: DateTime<Utc>) -> SpendDecision;
    fn release(&self, reservation_id: Uuid, failed: bool);
    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<SpendCostSource>);
    fn settle(&self, reservation_id: Uuid, actual_micro_usd: u64, source: SpendCostSource, tx_hash: Option<String>);
}
impl SpendSink for std::sync::Mutex<SpendLedger> {
    fn authorize(&self, quote: &SpendQuote, policy: &SpendPolicy, now: DateTime<Utc>) -> SpendDecision {
        self.lock().unwrap_or_else(|e| e.into_inner()).authorize(quote, policy, None, None, None, now)
    }
    fn release(&self, reservation_id: Uuid, failed: bool) { self.lock().unwrap_or_else(|e| e.into_inner()).release(reservation_id, failed); }
    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<SpendCostSource>) {
        let mut g = self.lock().unwrap_or_else(|e| e.into_inner());
        match source { Some(s) => g.mark_ambiguous_with_source(reservation_id, s), None => g.mark_ambiguous(reservation_id) }
    }
    fn settle(&self, reservation_id: Uuid, actual_micro_usd: u64, source: SpendCostSource, tx_hash: Option<String>) {
        self.lock().unwrap_or_else(|e| e.into_inner()).settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(source), None, None);
    }
}
/// No-op sink for paths where an outer caller (`DoorState`) owns the `SpendLedger` reservation.
pub struct NoopSpendSink;
impl SpendSink for NoopSpendSink {
    fn authorize(&self, _quote: &SpendQuote, _policy: &SpendPolicy, _now: DateTime<Utc>) -> SpendDecision { SpendDecision::Approved { reservation_id: Uuid::new_v4() } }
    fn release(&self, _reservation_id: Uuid, _failed: bool) {}
    fn mark_ambiguous(&self, _reservation_id: Uuid, _source: Option<SpendCostSource>) {}
    fn settle(&self, _reservation_id: Uuid, _actual_micro_usd: u64, _source: SpendCostSource, _tx_hash: Option<String>) {}
}
#[cfg(test)]
mod tests { use super::*;
    fn sample_quote(key: &str, max_micro_usd: u64, app_id: Option<Uuid>) -> SpendQuote { SpendQuote {
            idempotency_key: key.into(), app_id, service: "Connected App".into(), provider: "boundless".into(),
            recipient: None, network: Some(PaymentNetworkId::Tempo), expected_chain_id: Some(PaymentNetworkId::Tempo.chain_id()),
            asset: "USDC.e".into(), max_micro_usd, leaves_this_device: "Rewritten prompt only".into(), funding_kind: SpendFundingKind::WalletPayment, } }
    fn approve(ledger: &mut SpendLedger, q: &SpendQuote, pol: &SpendPolicy, app_daily: Option<u64>, now: DateTime<Utc>) -> Uuid {
        match ledger.authorize(q, pol, app_daily, None, None, now) { SpendDecision::Approved { reservation_id } => reservation_id,
            other => panic!("Expected Approved, got {other:?}"), } }
    #[test]
    fn micro_usd_formatting_and_parsing_exact() {
        assert_eq!((format_micro_usd(0), format_micro_usd(500_000), format_micro_usd(5_000_000), format_micro_usd(12_345_600)), ("$0.00".into(), "$0.50".into(), "$5.00".into(), "$12.3456".into()));
        assert_eq!((parse_usd_to_micro("$5"), parse_usd_to_micro("$0.50"), parse_usd_to_micro("12.345678"), parse_usd_to_micro("-1.00")), (Some(5_000_000), Some(500_000), Some(12_345_678), None));
    }
    #[test]
    fn enforces_caps_idempotency_and_per_app_limits() { let (now, app_id) = (Utc::now(), Uuid::new_v4()); let mut ledger = SpendLedger::in_memory();
        let policy = SpendPolicy { daily_limit_micro_usd: 1_000_000, per_call_limit_micro_usd: 600_000, ..SpendPolicy::enabled_defaults() };
        let bad_chain = SpendQuote { expected_chain_id: Some(999), ..sample_quote("q-chain", 100_000, Some(app_id)) };
        assert!(matches!(ledger.authorize(&bad_chain, &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::WrongChain { .. })));
        assert!(matches!(ledger.authorize(&sample_quote("q-big", 700_000, Some(app_id)), &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit { .. })));
        let q1 = sample_quote("q-1", 500_000, Some(app_id)); let res_id = approve(&mut ledger, &q1, &policy, Some(500_000), now);
        assert!(matches!(ledger.authorize(&q1, &policy, Some(500_000), None, None, now), SpendDecision::Rejected(SpendRejection::DuplicateInFlight { .. })));
        ledger.settle(res_id, 400_000, None, Some("0xabc".into()));
        assert!(matches!(ledger.authorize(&q1, &policy, Some(500_000), None, None, now), SpendDecision::IdempotentReplay { .. }));
        assert!(matches!(ledger.authorize(&sample_quote("q-2", 200_000, Some(app_id)), &policy, Some(500_000), None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit { remaining: 100_000, limit: 500_000, .. })));
        ledger.clear_history(); let snap = ledger.snapshot(now); assert!(snap.spent_today_micro_usd == 400_000 && snap.recent_receipts.is_empty()); }
    #[test]
    fn corrupt_ledger_quarantines_fail_closed_and_recovers_explicitly() { let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("spend-ledger.json");
        let corrupt = b"{not-valid-json-corrupted-disk!!!"; fs::write(&path, corrupt).unwrap(); let mut ledger = SpendLedger::open(Some(path), 200); assert!(ledger.is_corrupted());
        let backup = ledger.quarantined_file_path().unwrap().to_path_buf();
        assert!(backup.exists() && backup.file_name().unwrap().to_str().unwrap().contains(".corrupt-") && fs::read(&backup).unwrap() == corrupt);
        let (policy, q) = (SpendPolicy::enabled_defaults(), sample_quote("q-corrupt", 50_000, None)); match ledger.authorize(&q, &policy, None, None, None, Utc::now()) {
            SpendDecision::Rejected(rej @ SpendRejection::LedgerCorrupted { .. }) => assert_eq!((rej.door_error_code(), rej.door_http_status()), ("spend_ledger_corrupted", 503)),
            other => panic!("Expected LedgerCorrupted, got {other:?}"), } let snap = ledger.snapshot(Utc::now());
        assert!(snap.corruption.is_some() && snap.remaining_today_micro_usd(5_000_000) == 0);
        assert_eq!(ledger.acknowledge_and_reset_corrupt_ledger(250_000, Utc::now()), Some(backup));
        assert!(!ledger.is_corrupted() && ledger.snapshot(Utc::now()).spent_today_micro_usd == 250_000);
        assert!(matches!(ledger.authorize(&q, &policy, None, None, None, Utc::now()), SpendDecision::Approved { .. })); }
    #[test]
    fn a_ledger_that_is_not_quarantined_is_never_reset() { let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("spend-ledger.json");
        let (now, policy, app) = (Utc::now(), SpendPolicy::enabled_defaults(), Uuid::new_v4()); let mut ledger = SpendLedger::open(Some(path.clone()), 200);
        let id = approve(&mut ledger, &sample_quote("q-settled", 300_000, Some(app)), &policy, None, now); ledger.settle(id, 250_000, None, None);
        approve(&mut ledger, &sample_quote("q-pending", 200_000, Some(app)), &policy, None, now); let (before, on_disk) = (ledger.snapshot(now), fs::read(&path).unwrap());
        assert_eq!(ledger.acknowledge_and_reset_corrupt_ledger(0, now), None);
        assert_eq!((ledger.snapshot(now), before.spent_today_micro_usd, before.reserved_micro_usd, fs::read(&path).unwrap()), (before, 250_000, 200_000, on_disk)); }
    #[test]
    fn crash_recovery_promotes_reserved_receipts_to_ambiguous_fail_closed() { let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("spend-ledger.json");
        let (now, policy) = (Utc::now(), SpendPolicy { daily_limit_micro_usd: 500_000, per_call_limit_micro_usd: 500_000, ..SpendPolicy::enabled_defaults() });
        { approve(&mut SpendLedger::open(Some(path.clone()), 200), &sample_quote("q-crash", 400_000, None), &policy, None, now); }
        let mut recovered = SpendLedger::open(Some(path), 200); let snap = recovered.snapshot(now);
        assert_eq!((snap.spent_today_micro_usd, snap.reserved_micro_usd, snap.recent_receipts[0].status), (400_000, 0, SpendReceiptStatus::Ambiguous));
        assert!(matches!(recovered.authorize(&sample_quote("q-after-crash", 200_000, None), &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit { remaining: 100_000, .. })));
    }
    #[test]
    fn account_credit_enforces_caps_without_evm_network_and_separates_rails_in_summary_and_exports() { let now = Utc::now(); let mut ledger = SpendLedger::in_memory();
        let mut policy = SpendPolicy { daily_limit_micro_usd: 1_000_000, per_call_limit_micro_usd: 500_000, ..SpendPolicy::enabled_defaults() }; policy.allowed_networks.clear();
        let cq = |key: &str, service: &str, provider: &str, asset: &str, max: u64| SpendQuote {
            idempotency_key: key.into(), app_id: None, service: service.into(), provider: provider.into(),
            recipient: None, network: None, expected_chain_id: None, funding_kind: SpendFundingKind::AccountCredit,
            asset: asset.into(), max_micro_usd: max, leaves_this_device: "Rewritten prompt only".into(), };
        let venice = cq("venice-diem-1", "=CMD|'/C calc'!A0 · Venice", "venice", "Venice credits", 300_000); let rv = approve(&mut ledger, &venice, &policy, None, now);
        ledger.settle_detailed(rv, 250_000, None, None, Some(SpendCostSource::Reported), Some(200_000), Some(50_000));
        let rn = approve(&mut ledger, &cq("near-credit-1", "Connected App · NEAR", "near", "NEAR credits", 200_000), &policy, None, now);
        ledger.mark_ambiguous_with_source(rn, SpendCostSource::Unknown);
        assert!(matches!(ledger.authorize(&SpendQuote { idempotency_key: "venice-over-cap".into(), max_micro_usd: 600_000, ..venice }, &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsPerCallLimit { .. })));
        let receipts = ledger.all_receipts(); let summary = summarize_spend_receipts(&receipts, "all", "all", now);
        assert_eq!((receipts.len(), summary.diem_credits_micro_usd, summary.account_credits_usd_micro_usd, summary.wallet_stablecoin_micro_usd, summary.unresolved_count, summary.reported_count, summary.provider_breakdowns.len()), (2, 200_000, 50_000, 0, 1, 1, 2));
        let csv = export_spend_receipts_csv(&summary); for needle in ["'=CMD|'/C calc'!A0", "0.200000", "account_credit", "unknown"] { assert!(csv.contains(needle)); }
        let p: serde_json::Value = serde_json::from_slice(&export_spend_receipts_json(&summary).unwrap()).unwrap();
        assert_eq!((&p["diemCreditsMicroUsd"], &p["accountCreditsUsdMicroUsd"], &p["unresolvedCount"], p["receipts"].as_array().unwrap().len()), (&serde_json::json!(200_000), &serde_json::json!(50_000), &serde_json::json!(1), 2));
    }
    #[test]
    fn persistence_failure_rolls_back_reservation_fail_closed() { let dir = tempfile::tempdir().unwrap(); let file_as_dir = dir.path().join("blocked-parent");
        fs::write(&file_as_dir, b"not a directory").unwrap(); let unwriteable = file_as_dir.join("spend-ledger.json");
        let (now, policy) = (Utc::now(), SpendPolicy::enabled_defaults()); let mut ledger = SpendLedger::open(Some(unwriteable), 200);
        match ledger.authorize(&sample_quote("q-fail-persist", 100_000, None), &policy, None, None, None, now) {
            SpendDecision::Rejected(rej @ SpendRejection::PersistenceFailed { .. }) => {
                assert_eq!((rej.door_error_code(), rej.door_http_status()), ("spend_ledger_persistence_failed", 503)); }
            other => panic!("Expected PersistenceFailed, got {other:?}"), } assert!(ledger.all_receipts().is_empty(), "failed reservation must be rolled back");
        assert_eq!(ledger.snapshot(now).reserved_micro_usd, 0); assert!(ledger.last_persistence_error().is_some());
        // P0: Once disk path becomes writable again, authorize() recovers instead of wedging forever!
        fs::remove_file(&file_as_dir).unwrap(); fs::create_dir_all(&file_as_dir).unwrap();
        let recovered_id = approve(&mut ledger, &sample_quote("q-recovered", 100_000, None), &policy, None, now);
        assert!(ledger.last_persistence_error().is_none()); ledger.mark_ambiguous(recovered_id);
        // P0: clear_history() and trim_and_persist() MUST retain Ambiguous receipts!
        ledger.clear_history(); assert_eq!((ledger.all_receipts().len(), ledger.all_receipts()[0].status), (1, SpendReceiptStatus::Ambiguous));
        // P0: settle/release/reconcile roll back RAM state when persist fails!
        let r2 = approve(&mut ledger, &sample_quote("q-rollback-settle", 50_000, None), &policy, None, now);
        let blocked_dir = dir.path().join("blocked-dir-2"); fs::write(&blocked_dir, b"file").unwrap();
        ledger.file = Some(blocked_dir.join("spend-ledger.json")); ledger.settle(r2, 40_000, None, None);
        assert!(ledger.last_persistence_error().is_some());
        assert_eq!(ledger.all_receipts().iter().find(|r| r.id == r2).unwrap().status, SpendReceiptStatus::Reserved); }
    #[test]
    fn future_clock_poison_recovers_without_lockout_and_shared_disk_enforces_caps() { let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("spend-ledger.json");
        let (now, future) = (Utc::now(), Utc::now() + chrono::Duration::days(180));
        let policy = SpendPolicy { daily_limit_micro_usd: 1_000_000, per_call_limit_micro_usd: 600_000, ..SpendPolicy::enabled_defaults() };
        let mut l1 = SpendLedger::open(Some(path.clone()), 200); let r_fut = approve(&mut l1, &sample_quote("q-fut", 400_000, None), &policy, None, future); l1.settle(r_fut, 400_000, None, None);
        let r_now = approve(&mut l1, &sample_quote("q-now", 500_000, None), &policy, None, now); l1.settle(r_now, 500_000, None, None);
        assert!(matches!(l1.authorize(&sample_quote("q-over", 200_000, None), &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit { remaining: 100_000, .. })));
        let mut l2 = SpendLedger::open_live(Some(path), 200);
        assert!(matches!(l2.authorize(&sample_quote("q-sib", 200_000, None), &policy, None, None, None, now), SpendDecision::Rejected(SpendRejection::ExceedsDailyLimit { remaining: 100_000, .. })));
        assert_eq!(l2.snapshot(now).spent_today_micro_usd, 900_000);
        assert!(matches!(l2.authorize(&sample_quote("q-tom", 500_000, None), &policy, None, None, None, now + chrono::Duration::days(2)), SpendDecision::Approved { .. }));
    }

    #[test]
    fn adjust_settled_refund_reduces_daily_and_monthly_caps_idempotently_and_survives_clear_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spend-ledger.json");
        let now = Utc::now();
        let app_id = Uuid::new_v4();
        let policy = SpendPolicy {
            daily_limit_micro_usd: 100_000,
            monthly_limit_micro_usd: Some(200_000),
            per_call_limit_micro_usd: 100_000,
            ..SpendPolicy::enabled_defaults()
        };
        let mut ledger = SpendLedger::open(Some(path.clone()), 200);
        let q = sample_quote("boundless-hold-1", 50_000, Some(app_id));
        let res_id = approve(&mut ledger, &q, &policy, Some(100_000), now);
        assert!(
            ledger
                .reconcile_reservation(res_id, Some(50_000), None, Some("0xtx1".into()), false)
                .unwrap()
        );
        let snap1 = ledger.snapshot(now);
        assert_eq!(snap1.spent_today_micro_usd, 50_000);
        assert_eq!(snap1.spent_this_month_micro_usd, 50_000);
        assert_eq!(snap1.spend_summary_for(app_id).spent_today_micro_usd, 50_000);

        // Clear UI receipt history: durable settled record MUST survive for recovery & refunds.
        ledger.clear_history();
        assert!(ledger.all_receipts().is_empty());
        let rec = ledger.lookup_reconciled(res_id).expect("durable settled record");
        assert!(rec.settled);
        assert_eq!(rec.idempotency_key, "boundless-hold-1");
        assert_eq!(rec.committed_micro_usd, 50_000);
        assert_eq!(rec.tx_hash.as_deref(), Some("0xtx1"));

        // Credit confirmed on-chain refund ($0.048 of $0.05 hold).
        let credited = ledger.adjust_settled_refund(res_id, 48_000).unwrap();
        assert_eq!(credited, 48_000);
        // Repeating the same refund is strictly idempotent.
        assert_eq!(ledger.adjust_settled_refund(res_id, 48_000).unwrap(), 0);

        let snap2 = ledger.snapshot(now);
        assert_eq!(snap2.spent_today_micro_usd, 2_000);
        assert_eq!(snap2.spent_this_month_micro_usd, 2_000);
        assert_eq!(snap2.spend_summary_for(app_id).spent_today_micro_usd, 2_000);
        assert_eq!(snap2.spend_summary_for(app_id).spent_this_month_micro_usd, 2_000);

        // Reload from disk and confirm durability + over-refund clamp.
        let mut reloaded = SpendLedger::open(Some(path), 200);
        assert_eq!(reloaded.snapshot(now).spent_today_micro_usd, 2_000);
        let rec2 = reloaded.lookup_reconciled(res_id).unwrap();
        assert_eq!(rec2.refunded_micro_usd, 48_000);
        let extra = reloaded.adjust_settled_refund(res_id, 999_999).unwrap();
        assert_eq!(extra, 2_000);
        assert_eq!(reloaded.snapshot(now).spent_today_micro_usd, 0);
    }
}
