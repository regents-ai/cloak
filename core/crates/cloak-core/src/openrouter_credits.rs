//! OpenRouter Agent Credit Purchases via Machine Payments Protocol (MPP) on Tempo.
//!
//! Protocol reference:
//! - Docs: `https://openrouter.ai/docs/guides/features/agent-credit-purchases`
//! - Setup spec: `https://openrouter.ai/api/v1/credits/purchases/setup`
//!
//! Safety & durability invariants:
//! - Strictly requires an account-level Management Key (`billing:write` to buy, `billing:read`
//!   to poll) stored encrypted under `"openrouter_management"`, distinct from inference keys.
//! - Uses `X-Api-Key` + `Authorization: Payment <cred>` on the paid `POST`, and
//!   `Authorization: Bearer <key>` on unpaid quote `POST` / status `GET` / unpaid 24h recovery.
//! - Persists `PossiblySent` to `<data_dir>/openrouter-credit-purchases.json` BEFORE signing
//!   or dispatching the paid Tempo MPP request, and NEVER auto-pays a second `402` challenge
//!   after a possible payment.
//! - Reads (`list_readonly`) are strictly side-effect free; crash promotion runs explicitly
//!   once at startup (`reconcile_startup`).
//! - All outbound HTTP requests honor Cloak's `TorSocksResolver` + post-DNS IP pinning.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::diagnostics::redact_diagnostic_text;
use crate::integration_kit::{
    EvmRpcClient, IntegrationHttp, TypedStore, encode_erc20_balance_of, encode_hex_0x,
    parse_hex_u128,
};
use crate::net_transport::{PinnedHttpClientOptions, TorSocksResolver};
use crate::spend_guard::format_micro_usd;
use crate::storage;
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner};
use crate::taskmarket_tempo::{
    MppChallenge, TEMPO_DEFAULT_SPONSORED_GAS_LIMIT, TEMPO_EXPIRING_NONCE_VALID_BEFORE_SECS,
    TEMPO_MAX_VALID_BEFORE_AHEAD_SECS, encode_mpp_attribution_memo,
    encode_tip20_transfer_with_memo, format_mpp_tempo_authorization,
    parse_all_mpp_www_authenticate, parse_hex_32, sign_tempo_self_paid_call,
    sign_tempo_sponsored_call,
};
use crate::vault::is_valid_evm_address;

pub const OPENROUTER_ORIGIN: &str = "https://openrouter.ai";
pub const OPENROUTER_CREDITS_PURCHASES_URL: &str = "https://openrouter.ai/api/v1/credits/purchases";
pub const OPENROUTER_CREDITS_URL: &str = "https://openrouter.ai/api/v1/credits";
pub const OPENROUTER_MANAGEMENT_KEYS_URL: &str =
    "https://openrouter.ai/settings/management-keys?preset=credit-purchasing";
pub const OPENROUTER_DOCS_URL: &str =
    "https://openrouter.ai/docs/guides/features/agent-credit-purchases";
pub const OPENROUTER_SUPPORT_URL: &str = "https://openrouter.ai/support";
pub const OPENROUTER_LINK_CLI_DOCS_URL: &str = "https://mpp.dev/tools/wallet#link-cli";

/// Distinct encrypted `credentials.enc` slot for the account-level Management Key (`billing:write`).
pub const OPENROUTER_MANAGEMENT_KEY_ID: &str = "openrouter_management";

pub const OPENROUTER_TEMPO_CHAIN_ID: u64 = 4217;
pub const OPENROUTER_TEMPO_RPC_URL: &str = "https://rpc.tempo.xyz";
pub const OPENROUTER_TEMPO_OUSD: &str = "0x20c0000000000000000000006a37da5c996874be";
pub const OPENROUTER_TEMPO_USDCE: &str = "0x20c000000000000000000000b9537d11c60e8b50";

pub const OPENROUTER_MIN_CREDIT_MICRO_USD: u64 = 5_000_000; // $5.00
pub const OPENROUTER_MAX_TOTAL_MICRO_USD: u64 = 10_000_000_000; // $10,000.00 incl. fees
pub const OPENROUTER_CREDIT_PRESETS_MICRO_USD: &[u64] = &[
    5_000_000,   // $5
    10_000_000,  // $10
    25_000_000,  // $25
    50_000_000,  // $50
    100_000_000, // $100
];

pub const OPENROUTER_QUOTE_TTL_SECS: i64 = 600; // 10 min
pub const OPENROUTER_IDEMPOTENCY_WINDOW_SECS: i64 = 86_400; // 24 hours
pub const OPENROUTER_POLL_INTERVAL_SECS: u64 = 10;
pub const OPENROUTER_AWAITING_SUPPORT_SECS: i64 = 600; // 10 min stuck awaiting_payment
pub const OPENROUTER_PROCESSING_SUPPORT_SECS: i64 = 1_800; // 30 min max poll window

const JOURNAL_FILE_NAME: &str = "openrouter-credit-purchases.json";
const JOURNAL_SCHEMA_VERSION: u32 = 1;
const MAX_JOURNAL_ENTRIES: usize = 100;
const MAX_HTTP_RESPONSE_BYTES: usize = 512 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterTempoToken {
    #[default]
    Ousd,
    Usdce,
}

impl OpenRouterTempoToken {
    pub const ALL: [Self; 2] = [Self::Ousd, Self::Usdce];

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Ousd => "OUSD",
            Self::Usdce => "USDC.e",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ousd => "Open USD (OUSD)",
            Self::Usdce => "Bridged USDC (USDC.e)",
        }
    }

    pub const fn contract(self) -> &'static str {
        match self {
            Self::Ousd => OPENROUTER_TEMPO_OUSD,
            Self::Usdce => OPENROUTER_TEMPO_USDCE,
        }
    }

    pub fn from_contract(raw: &str) -> Option<Self> {
        let clean = raw.trim();
        if clean.eq_ignore_ascii_case(OPENROUTER_TEMPO_OUSD) {
            Some(Self::Ousd)
        } else if clean.eq_ignore_ascii_case(OPENROUTER_TEMPO_USDCE) {
            Some(Self::Usdce)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterTempoOffer {
    pub challenge_id: String,
    pub token: OpenRouterTempoToken,
    pub token_contract: String,
    pub chain_id: u64,
    pub recipient: String,
    pub credit_micro_usd: u64,
    pub fee_micro_usd: u64,
    pub total_micro_usd: u64,
    pub fee_payer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub raw_challenge: MppChallenge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterStripeOffer {
    pub challenge_id: String,
    pub currency: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterCreditQuote {
    pub idempotency_key: String,
    pub body_json: String,
    pub credit_amount_usd: String,
    pub credit_micro_usd: u64,
    pub quoted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub tempo_offers: Vec<OpenRouterTempoOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stripe_offer: Option<OpenRouterStripeOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_url: Option<String>,
}

impl OpenRouterCreditQuote {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        now >= self.expires_at
    }

    pub fn offer_for(&self, token: OpenRouterTempoToken) -> Option<&OpenRouterTempoOffer> {
        self.tempo_offers.iter().find(|o| o.token == token)
    }

    pub fn preferred_offer(
        &self,
        preferred: OpenRouterTempoToken,
    ) -> Option<&OpenRouterTempoOffer> {
        self.offer_for(preferred)
            .or_else(|| self.tempo_offers.first())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterAccountCredits {
    pub total_credits_micro_usd: u64,
    pub total_usage_micro_usd: u64,
    pub remaining_micro_usd: u64,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterTempoWalletBalances {
    pub address: String,
    pub ousd_micro_usd: u64,
    pub usdce_micro_usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_error: Option<String>,
    pub checked_at: DateTime<Utc>,
}

impl OpenRouterTempoWalletBalances {
    pub fn balance_for(&self, token: OpenRouterTempoToken) -> u64 {
        match token {
            OpenRouterTempoToken::Ousd => self.ousd_micro_usd,
            OpenRouterTempoToken::Usdce => self.usdce_micro_usd,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterPurchasePhase {
    Reserved,
    PossiblySent,
    AwaitingPayment,
    Processing,
    Credited,
    Failed,
    NeedsSupport,
}

impl OpenRouterPurchasePhase {
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Reserved | Self::PossiblySent | Self::AwaitingPayment | Self::Processing
        )
    }

    pub const fn is_pollable(self) -> bool {
        matches!(self, Self::AwaitingPayment | Self::Processing)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reserved => "Reserved",
            Self::PossiblySent => "Uncertain — Recovering",
            Self::AwaitingPayment => "Awaiting Tempo transfer",
            Self::Processing => "Processing credits",
            Self::Credited => "Credited",
            Self::Failed => "Failed",
            Self::NeedsSupport => "Needs Support",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterPurchaseRecord {
    pub id: Uuid,
    pub idempotency_key: String,
    pub body_json: String,
    pub credit_amount_usd: String,
    pub credit_micro_usd: u64,
    pub fee_micro_usd: u64,
    pub total_micro_usd: u64,
    pub token: OpenRouterTempoToken,
    pub chain_id: u64,
    pub payer: String,
    pub recipient: String,
    pub fee_payer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_reservation_id: Option<Uuid>,
    pub phase: OpenRouterPurchasePhase,
    pub status_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    pub via_tor: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub idempotency_expires_at: DateTime<Utc>,
}

impl OpenRouterPurchaseRecord {
    pub fn is_within_idempotency_window(&self, now: DateTime<Utc>) -> bool {
        now < self.idempotency_expires_at
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalDoc {
    #[serde(default = "default_journal_version")]
    version: u32,
    #[serde(default)]
    records: Vec<OpenRouterPurchaseRecord>,
}

const fn default_journal_version() -> u32 {
    JOURNAL_SCHEMA_VERSION
}

impl Default for JournalDoc {
    fn default() -> Self {
        Self {
            version: JOURNAL_SCHEMA_VERSION,
            records: Vec::new(),
        }
    }
}

/// Durable, owner-only (`0600`) purchase journal at `<data_dir>/openrouter-credit-purchases.json`.
/// Reads (`list_readonly`) never mutate disk state; crash promotion runs strictly on startup.
pub struct OpenRouterCreditJournal;

impl OpenRouterCreditJournal {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(JOURNAL_FILE_NAME)
    }

    /// Strictly side-effect-free read of persisted purchase records (newest first).
    pub fn list_readonly(data_dir: &Path) -> Result<Vec<OpenRouterPurchaseRecord>, String> {
        let store = TypedStore::<JournalDoc>::new(Self::path(data_dir));
        let mut records = store.load_read_only().map_err(|e| e.to_string())?.records;
        records.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(records)
    }

    /// Explicit startup-only crash recovery: promotes any stranded `Reserved` record into
    /// `PossiblySent` so a crashed payment is never auto-paid a second time.
    pub fn reconcile_startup(data_dir: &Path) -> Result<usize, String> {
        let path = Self::path(data_dir);
        if !path.exists() {
            return Ok(0);
        }
        storage::with_file_lock(&path, || {
            let store = TypedStore::<JournalDoc>::new(&path);
            let mut doc = store.load_read_only()?;
            let mut promoted = 0usize;
            let now = Utc::now();
            for rec in &mut doc.records {
                if rec.phase == OpenRouterPurchasePhase::Reserved {
                    rec.phase = OpenRouterPurchasePhase::PossiblySent;
                    rec.status_message = "Cloak closed while this payment was in flight. \
                        Check status safely with the original Idempotency-Key; do not pay again."
                        .into();
                    rec.updated_at = now;
                    promoted += 1;
                }
            }
            if promoted > 0 {
                store.save_atomic(&doc)?;
            }
            Ok(promoted)
        })
        .map_err(|e: std::io::Error| {
            format!("OpenRouter credit journal startup reconciliation failed: {e}")
        })
    }

    /// Atomically inserts or updates a purchase record while preserving all unresolved records.
    pub fn upsert(data_dir: &Path, record: OpenRouterPurchaseRecord) -> Result<(), String> {
        let path = Self::path(data_dir);
        if let Some(parent) = path.parent() {
            storage::make_owner_only_dir(parent)
                .map_err(|e| format!("Could not prepare OpenRouter credit journal dir: {e}"))?;
        }
        storage::with_file_lock(&path, || {
            let store = TypedStore::<JournalDoc>::new(&path);
            let mut doc = store.load_read_only()?;
            if let Some(slot) = doc.records.iter_mut().find(|r| r.id == record.id) {
                *slot = record;
            } else {
                doc.records.push(record);
            }
            doc.records.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            prune_journal_records(&mut doc.records);
            store.save_atomic(&doc)?;
            Ok(())
        })
        .map_err(|e: std::io::Error| {
            format!("Could not persist OpenRouter credit purchase journal: {e}")
        })
    }
}

fn prune_journal_records(records: &mut Vec<OpenRouterPurchaseRecord>) {
    if records.len() <= MAX_JOURNAL_ENTRIES {
        return;
    }
    let mut kept = Vec::with_capacity(MAX_JOURNAL_ENTRIES);
    let mut terminal = Vec::new();
    for rec in records.drain(..) {
        if rec.phase.is_active() || rec.phase == OpenRouterPurchasePhase::NeedsSupport {
            kept.push(rec);
        } else {
            terminal.push(rec);
        }
    }
    let remaining = MAX_JOURNAL_ENTRIES.saturating_sub(kept.len());
    kept.extend(terminal.into_iter().take(remaining));
    kept.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    *records = kept;
}

/// Parses a user-entered USD credit amount into `(credit_micro_usd, canonical_two_decimal_str)`.
/// Enforces OpenRouter's `$5.00` minimum, at most 2 decimal places, and `$10,000.00` ceiling.
pub fn parse_openrouter_credit_amount(raw: &str) -> Result<(u64, String), String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('$')
        .unwrap_or(trimmed)
        .replace(',', "");
    if stripped.is_empty() {
        return Err("Enter a credit amount (minimum $5.00).".into());
    }
    if stripped.starts_with('-') {
        return Err("Credit amount must be positive.".into());
    }
    let mut parts = stripped.split('.');
    let whole_str = match parts.next().unwrap_or("") {
        "" => "0",
        w => w,
    };
    let frac_raw = parts.next().unwrap_or("");
    if parts.next().is_some()
        || !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_raw.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("Enter a valid USD amount like 10.00.".into());
    }
    if frac_raw.len() > 2 {
        return Err("OpenRouter credit amounts accept at most two decimal places.".into());
    }
    let whole = whole_str
        .parse::<u64>()
        .map_err(|_| "Credit amount is too large.".to_owned())?;
    let cents = format!("{frac_raw:0<2}")
        .parse::<u64>()
        .map_err(|_| "Invalid cents value.".to_owned())?;
    let micro = whole
        .checked_mul(1_000_000)
        .and_then(|w| w.checked_add(cents.saturating_mul(10_000)))
        .ok_or_else(|| "Credit amount overflowed.".to_owned())?;
    if micro < OPENROUTER_MIN_CREDIT_MICRO_USD {
        return Err("OpenRouter's minimum credit purchase is $5.00.".into());
    }
    if micro > OPENROUTER_MAX_TOTAL_MICRO_USD {
        return Err("OpenRouter Tempo purchases are capped at $10,000.00 including fees.".into());
    }
    Ok((micro, format!("{whole}.{cents:02}")))
}

/// Validates an OpenRouter purchase ID (`^pi_[A-Za-z0-9]{1,64}$`) before path interpolation.
pub fn validate_openrouter_purchase_id(raw: &str) -> Result<&str, String> {
    let id = raw.trim();
    let rest = id
        .strip_prefix("pi_")
        .ok_or_else(|| "Unexpected OpenRouter purchase ID format.".to_owned())?;
    if rest.is_empty() || rest.len() > 64 || !rest.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("Unexpected OpenRouter purchase ID format.".into());
    }
    Ok(id)
}

/// Resolves and strictly allowlists an OpenRouter `Location` header into `(purchase_id, full_url)`.
pub fn resolve_openrouter_location(location: &str) -> Result<(String, String), String> {
    let trimmed = location.trim();
    let path = if let Some(rel) = trimmed.strip_prefix('/') {
        format!("/{rel}")
    } else if let Some(rest) = trimmed.strip_prefix(OPENROUTER_ORIGIN) {
        rest.to_owned()
    } else {
        return Err("Refused unexpected Location origin from OpenRouter.".into());
    };
    let clean_path = path.split(['?', '#']).next().unwrap_or(&path);
    let id_raw = clean_path
        .strip_prefix("/api/v1/credits/purchases/")
        .ok_or_else(|| "Refused unexpected OpenRouter purchase Location path.".to_owned())?;
    let id = validate_openrouter_purchase_id(id_raw)?;
    Ok((
        id.to_owned(),
        format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{id}"),
    ))
}

/// Extracts a Tempo `0x<64-hex>` transaction hash from an MPP `Payment-Receipt` header.
pub fn parse_payment_receipt_tx_hash(raw: &str) -> Option<String> {
    let t = raw.trim();
    if is_tx_hash_66(t) {
        return Some(t.to_owned());
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(t)
        .or_else(|_| URL_SAFE.decode(t))
        .or_else(|_| STANDARD.decode(t))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .or_else(|| serde_json::from_str::<Value>(t).ok())?;
    for key in ["reference", "txHash", "tx_hash", "hash", "transactionHash"] {
        if let Some(s) = decoded.get(key).and_then(Value::as_str)
            && is_tx_hash_66(s.trim())
        {
            return Some(s.trim().to_owned());
        }
    }
    None
}

fn is_tx_hash_66(s: &str) -> bool {
    s.len() == 66
        && s.starts_with("0x")
        && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
        && s[2..].bytes().any(|b| b != b'0')
}

fn json_u64(v: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(val) = v.get(*key) else { continue };
        if let Some(n) = val.as_u64() {
            return Some(n);
        }
        if let Some(s) = val.as_str()
            && let Ok(n) = s.trim().parse::<u64>()
        {
            return Some(n);
        }
    }
    None
}

fn json_str(v: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn parse_usd_string_to_micro(raw: &str) -> Option<u64> {
    crate::spend_guard::parse_usd_to_micro(raw)
}

fn checked_f64_to_micro(v: f64) -> Option<u64> {
    if !v.is_finite() || v < 0.0 || v > 1_000_000_000.0 {
        return None;
    }
    let scaled = (v * 1_000_000.0).round();
    if scaled.is_finite() && scaled >= 0.0 && scaled <= u64::MAX as f64 {
        Some(scaled as u64)
    } else {
        None
    }
}

/// Parses all `WWW-Authenticate: Payment` challenges from a `402` response into a structured quote.
pub fn parse_openrouter_402_quote(
    headers: &HeaderMap,
    body: &[u8],
    idempotency_key: String,
    body_json: String,
    credit_amount_usd: String,
    credit_micro_usd: u64,
    now: DateTime<Utc>,
) -> Result<OpenRouterCreditQuote, String> {
    let mut challenges = Vec::new();
    for val in headers.get_all("www-authenticate") {
        if let Ok(s) = val.to_str() {
            challenges.extend(parse_all_mpp_www_authenticate(s));
        }
    }
    if challenges.is_empty() {
        return Err(
            "OpenRouter returned HTTP 402 without a valid MPP WWW-Authenticate Payment challenge."
                .into(),
        );
    }

    let mut tempo_offers = Vec::new();
    let mut stripe_offer = None;
    let mut earliest_expiry: Option<DateTime<Utc>> = None;

    for ch in challenges {
        if !ch.intent.eq_ignore_ascii_case("charge") {
            continue;
        }
        let ch_exp = ch
            .expires
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        if let Some(exp) = ch_exp {
            earliest_expiry = Some(match earliest_expiry {
                Some(cur) => cur.min(exp),
                None => exp,
            });
        }
        if ch.method.eq_ignore_ascii_case("tempo") {
            let req = &ch.request_json;
            let md = req.get("methodDetails");
            let chain_id = md
                .and_then(|m| json_u64(m, &["chainId", "chain_id"]))
                .or_else(|| json_u64(req, &["chainId", "chain_id"]))
                .unwrap_or(OPENROUTER_TEMPO_CHAIN_ID);
            if chain_id != OPENROUTER_TEMPO_CHAIN_ID {
                continue;
            }
            let Some(currency) = json_str(req, &["currency", "asset"]) else {
                continue;
            };
            let Some(token) = OpenRouterTempoToken::from_contract(&currency) else {
                continue;
            };
            let Some(recipient) = json_str(req, &["recipient", "payTo"])
                .filter(|r| is_valid_evm_address(r) && r[2..].bytes().any(|b| b != b'0'))
            else {
                continue;
            };
            let Some(total_micro_usd) = json_u64(req, &["amount", "maxAmountRequired"]) else {
                continue;
            };
            if total_micro_usd < credit_micro_usd
                || total_micro_usd > OPENROUTER_MAX_TOTAL_MICRO_USD
            {
                continue;
            }
            let fee_payer = md
                .and_then(|m| m.get("feePayer").and_then(Value::as_bool))
                .unwrap_or(true);
            let memo_hex = md
                .and_then(|m| json_str(m, &["memo"]))
                .filter(|s| parse_hex_32(s).is_some());
            let fee_micro_usd = total_micro_usd.saturating_sub(credit_micro_usd);
            if !tempo_offers
                .iter()
                .any(|o: &OpenRouterTempoOffer| o.token == token)
            {
                tempo_offers.push(OpenRouterTempoOffer {
                    challenge_id: ch.id.clone(),
                    token,
                    token_contract: token.contract().to_owned(),
                    chain_id,
                    recipient,
                    credit_micro_usd,
                    fee_micro_usd,
                    total_micro_usd,
                    fee_payer,
                    memo_hex,
                    expires_at: ch_exp,
                    description: ch.description.as_deref().map(redact_diagnostic_text),
                    raw_challenge: ch,
                });
            }
        } else if ch.method.eq_ignore_ascii_case("stripe") && stripe_offer.is_none() {
            let req = &ch.request_json;
            let currency = json_str(req, &["currency"]).unwrap_or_else(|| "usd".into());
            // Stripe MPP `amount` is in minor currency units (cents -> 10_000 micro-USD).
            let total_micro_usd =
                json_u64(req, &["amount"]).and_then(|cents| cents.checked_mul(10_000));
            stripe_offer = Some(OpenRouterStripeOffer {
                challenge_id: ch.id.clone(),
                currency,
                total_micro_usd,
                description: ch.description.as_deref().map(redact_diagnostic_text),
                expires_at: ch_exp,
            });
        }
    }

    if tempo_offers.is_empty() && stripe_offer.is_none() {
        return Err(
            "OpenRouter returned no supported Tempo (OUSD / USDC.e) or card payment options."
                .into(),
        );
    }
    // Keep OUSD first when both Tempo tokens are offered.
    tempo_offers.sort_by_key(|o| match o.token {
        OpenRouterTempoToken::Ousd => 0u8,
        OpenRouterTempoToken::Usdce => 1u8,
    });
    let setup_url = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| json_str(&v, &["setup"]));
    let expires_at =
        earliest_expiry.unwrap_or_else(|| now + ChronoDuration::seconds(OPENROUTER_QUOTE_TTL_SECS));

    Ok(OpenRouterCreditQuote {
        idempotency_key,
        body_json,
        credit_amount_usd,
        credit_micro_usd,
        quoted_at: now,
        expires_at,
        tempo_offers,
        stripe_offer,
        setup_url,
    })
}

/// Signs a reviewed OpenRouter Tempo MPP `charge` offer (pull mode), returning
/// `(payer_address, "Payment <base64url-json>")`.
/// Supports BOTH fee-sponsored (`0x78` envelope) and self-paid (`0x76` TIP-20 gas) challenges.
pub fn sign_openrouter_tempo_offer(
    offer: &OpenRouterTempoOffer,
    private_key_hex: &str,
    now: DateTime<Utc>,
) -> Result<(String, String), String> {
    if offer.chain_id != OPENROUTER_TEMPO_CHAIN_ID {
        return Err(format!(
            "Refused unsupported Tempo chain ID {} (expected {}).",
            offer.chain_id, OPENROUTER_TEMPO_CHAIN_ID
        ));
    }
    if OpenRouterTempoToken::from_contract(&offer.token_contract) != Some(offer.token) {
        return Err("Tempo offer token contract did not match allowlisted OUSD or USDC.e.".into());
    }
    if !is_valid_evm_address(&offer.recipient) || !offer.recipient[2..].bytes().any(|b| b != b'0') {
        return Err("Tempo offer recipient address is invalid.".into());
    }
    if offer.total_micro_usd < OPENROUTER_MIN_CREDIT_MICRO_USD
        || offer.total_micro_usd > OPENROUTER_MAX_TOTAL_MICRO_USD
    {
        return Err("Tempo offer total is outside OpenRouter's allowed bounds.".into());
    }
    if offer.expires_at.is_some_and(|exp| now >= exp) {
        return Err("This quote expired. Request a fresh quote before paying.".into());
    }

    let signer = EvmSecp256k1Signer::from_private_key_hex(private_key_hex.to_owned())
        .map_err(|e| format!("Could not initialize Tempo wallet signer: {e}"))?;
    let mpp = &offer.raw_challenge;
    let memo = offer
        .memo_hex
        .as_deref()
        .and_then(parse_hex_32)
        .unwrap_or_else(|| encode_mpp_attribution_memo(&mpp.id, &mpp.realm));
    let calldata =
        encode_tip20_transfer_with_memo(&offer.recipient, offer.total_micro_usd as u128, memo)
            .map_err(|e| format!("Could not encode Tempo TIP-20 transfer: {e}"))?;

    let now_unix = now.timestamp().max(0) as u64;
    let mut valid_before = now_unix.saturating_add(TEMPO_EXPIRING_NONCE_VALID_BEFORE_SECS);
    if let Some(exp) = offer.expires_at {
        let exp_unix = exp.timestamp().max(0) as u64;
        valid_before = valid_before.min(exp_unix.saturating_add(1));
    }
    valid_before = valid_before.min(now_unix.saturating_add(TEMPO_MAX_VALID_BEFORE_AHEAD_SECS));

    let signed_bytes = if offer.fee_payer {
        let (env_78, _tx_76) = sign_tempo_sponsored_call(
            &signer,
            offer.chain_id,
            &offer.token_contract,
            &calldata,
            valid_before,
            TEMPO_DEFAULT_SPONSORED_GAS_LIMIT,
        )
        .map_err(|e| format!("Tempo sponsored signing failed: {e}"))?;
        env_78
    } else {
        sign_tempo_self_paid_call(
            &signer,
            offer.chain_id,
            &offer.token_contract,
            &calldata,
            valid_before,
            TEMPO_DEFAULT_SPONSORED_GAS_LIMIT,
        )
        .map_err(|e| format!("Tempo self-paid signing failed: {e}"))?
    };

    let payer = signer.payer_address().to_owned();
    let header_value = format_mpp_tempo_authorization(mpp, offer.chain_id, &payer, &signed_bytes)
        .map_err(|e| format!("Could not format MPP Payment credential: {e}"))?;
    Ok((payer, header_value))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRouterPurchaseApiData {
    pub purchase_id: String,
    pub status: String,
    pub credit_amount_usd: Option<String>,
    pub platform_fee_usd: Option<String>,
    pub total_charged_usd: Option<String>,
    pub failure_reason: Option<String>,
    pub location: Option<String>,
    pub tx_hash: Option<String>,
}

fn parse_purchase_api_data(
    headers: &HeaderMap,
    body: &[u8],
) -> Result<OpenRouterPurchaseApiData, String> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|_| "OpenRouter returned unreadable purchase JSON.".to_owned())?;
    let data = root.get("data").unwrap_or(&root);
    let raw_id = json_str(data, &["id"])
        .ok_or_else(|| "OpenRouter purchase response was missing data.id.".to_owned())?;
    let purchase_id = validate_openrouter_purchase_id(&raw_id)?.to_owned();
    let status = json_str(data, &["status"]).unwrap_or_else(|| "awaiting_payment".into());
    let location = headers
        .get("location")
        .and_then(|v| v.to_str().ok())
        .and_then(|loc| resolve_openrouter_location(loc).ok())
        .map(|(_, url)| url)
        .or_else(|| Some(format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{purchase_id}")));
    let tx_hash = headers
        .get("payment-receipt")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_payment_receipt_tx_hash);
    Ok(OpenRouterPurchaseApiData {
        purchase_id,
        status,
        credit_amount_usd: json_str(data, &["credit_amount_usd"]),
        platform_fee_usd: json_str(data, &["platform_fee_usd"]),
        total_charged_usd: json_str(data, &["total_charged_usd"]),
        failure_reason: json_str(data, &["failure_reason"])
            .as_deref()
            .map(redact_diagnostic_text),
        location,
        tx_hash,
    })
}

fn extract_503_recovery_purchase(headers: &HeaderMap, body: &[u8]) -> Option<(String, String)> {
    if let Some(loc) = headers.get("location").and_then(|v| v.to_str().ok())
        && let Ok(pair) = resolve_openrouter_location(loc)
    {
        return Some(pair);
    }
    let root = serde_json::from_slice::<Value>(body).ok()?;
    let pid = root
        .pointer("/error/metadata/purchase_id")
        .and_then(Value::as_str)?;
    let valid = validate_openrouter_purchase_id(pid).ok()?;
    Some((
        valid.to_owned(),
        format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{valid}"),
    ))
}

fn extract_openrouter_error(status: u16, body: &[u8]) -> String {
    let raw_msg = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        ["/error/message", "/detail", "/message", "/title"]
            .into_iter()
            .find_map(|p| v.pointer(p).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(redact_diagnostic_text)
    });
    match status {
        401 => "OpenRouter rejected the Management Key (HTTP 401). Check your account-level Management Key.".into(),
        403 => raw_msg
            .map(|m| {
                format!(
                    "HTTP 403: {m} — Account-level Management Key with Billing (Read & Write) is \
                     required; workspace keys cannot buy credits."
                )
            })
            .unwrap_or_else(|| {
                "HTTP 403: Account-level Management Key with Billing (Read & Write) is required; \
                 workspace keys cannot buy credits."
                    .into()
            }),
        404 => "OpenRouter reported this purchase or account credit purchasing is unavailable (HTTP 404).".into(),
        409 => raw_msg
            .map(|m| format!("HTTP 409 Conflict: {m}"))
            .unwrap_or_else(|| "HTTP 409 Conflict: Quote price changed or Idempotency-Key was reused with a different amount.".into()),
        429 => "OpenRouter rate-limited credit purchase requests (HTTP 429). Wait briefly and retry.".into(),
        _ => match raw_msg {
            Some(m) => format!("HTTP {status}: {m}"),
            None => format!("OpenRouter returned HTTP {status}."),
        },
    }
}

pub async fn build_openrouter_http_client(
    url_str: &str,
    via_tor: bool,
    tor_proxy: Option<String>,
) -> Result<reqwest::Client, String> {
    let url = reqwest::Url::parse(url_str).map_err(|e| format!("Invalid URL: {e}"))?;
    let resolver = TorSocksResolver::new(tor_proxy);
    resolver
        .build_pinned_http_client_for_url(
            &url,
            PinnedHttpClientOptions {
                via_tor,
                allow_explicit_loopback: false,
                timeout: HTTP_TIMEOUT,
                user_agent: Some("RegentsCloak/0.12"),
                missing_tor_msg: "Start Tor before contacting OpenRouter over Tor.",
            },
            |e| e,
            |e| e,
        )
        .await
}

/// Fetches account-level credit totals (`GET /api/v1/credits`).
/// Note: OpenRouter documents `/api/v1/credits` can lag `status: credited` by ~15 seconds.
pub async fn fetch_openrouter_account_credits(
    client: &reqwest::Client,
    api_or_mgmt_key: &str,
) -> Result<OpenRouterAccountCredits, String> {
    let mut resp = client
        .get(OPENROUTER_CREDITS_URL)
        .header(AUTHORIZATION, format!("Bearer {}", api_or_mgmt_key.trim()))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| {
            format!(
                "Could not fetch OpenRouter credits: {}",
                redact_diagnostic_text(&e.to_string())
            )
        })?;
    let status = resp.status().as_u16();
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_HTTP_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Could not read OpenRouter credits response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(extract_openrouter_error(status, &bytes));
    }
    let root: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "OpenRouter /api/v1/credits returned unreadable JSON.".to_owned())?;
    let data = root.get("data").unwrap_or(&root);
    let read_micro = |k: &str| {
        data.get(k).and_then(|v| {
            v.as_f64()
                .and_then(checked_f64_to_micro)
                .or_else(|| v.as_str().and_then(parse_usd_string_to_micro))
        })
    };
    let total_credits = read_micro("total_credits")
        .ok_or_else(|| "OpenRouter credits response missing total_credits.".to_owned())?;
    let total_usage = read_micro("total_usage").unwrap_or(0);
    Ok(OpenRouterAccountCredits {
        total_credits_micro_usd: total_credits,
        total_usage_micro_usd: total_usage,
        remaining_micro_usd: total_credits.saturating_sub(total_usage),
        checked_at: Utc::now(),
    })
}

/// Queries Tempo Mainnet RPC (`https://rpc.tempo.xyz`) for both OUSD and USDC.e balances
/// of Cloak's shared Tempo wallet in one batched `eth_call` request.
pub async fn fetch_openrouter_tempo_balances(
    client: reqwest::Client,
    wallet_address: &str,
    rpc_url_override: Option<&str>,
) -> OpenRouterTempoWalletBalances {
    let now = Utc::now();
    let addr = wallet_address.trim().to_owned();
    let mut out = OpenRouterTempoWalletBalances {
        address: addr.clone(),
        ousd_micro_usd: 0,
        usdce_micro_usd: 0,
        rpc_error: None,
        checked_at: now,
    };
    if !is_valid_evm_address(&addr) {
        out.rpc_error = Some("Invalid Tempo wallet address.".into());
        return out;
    }
    let call_data = match encode_erc20_balance_of(&addr) {
        Ok(b) => encode_hex_0x(&b),
        Err(e) => {
            out.rpc_error = Some(e);
            return out;
        }
    };
    let batch = vec![
        EvmRpcClient::eth_call_request(1, OPENROUTER_TEMPO_OUSD, &call_data),
        EvmRpcClient::eth_call_request(2, OPENROUTER_TEMPO_USDCE, &call_data),
    ];
    let rpc = EvmRpcClient::single(
        rpc_url_override.unwrap_or(OPENROUTER_TEMPO_RPC_URL),
        client,
        None,
    );
    let by_id = match rpc.post_batch(&batch, None, "Tempo RPC").await {
        Ok((_, map)) => map,
        Err(e) => {
            out.rpc_error = Some(redact_diagnostic_text(&e.to_string()));
            return out;
        }
    };
    for (id, item) in by_id {
        if let Some(err) = item.get("error") {
            out.rpc_error = Some(redact_diagnostic_text(&err.to_string()));
            continue;
        }
        if let Some(res) = item.get("result").and_then(Value::as_str) {
            let val = parse_hex_u128(res).unwrap_or(0).min(u64::MAX as u128) as u64;
            match id {
                1 => out.ousd_micro_usd = val,
                2 => out.usdce_micro_usd = val,
                _ => {}
            }
        }
    }
    out
}

/// Step 1 — Requests a free, non-charging `402` quote with a fresh `Idempotency-Key`.
pub async fn request_openrouter_credit_quote(
    client: &reqwest::Client,
    management_key: &str,
    credit_amount_raw: &str,
) -> Result<OpenRouterCreditQuote, String> {
    let (credit_micro_usd, credit_amount_usd) = parse_openrouter_credit_amount(credit_amount_raw)?;
    let idempotency_key = Uuid::new_v4().to_string();
    let body_json = json!({ "credit_amount_usd": credit_amount_usd }).to_string();

    let mut resp = client
        .post(OPENROUTER_CREDITS_PURCHASES_URL)
        .header(AUTHORIZATION, format!("Bearer {}", management_key.trim()))
        .header("Idempotency-Key", &idempotency_key)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header("Accept", "application/json")
        .body(body_json.clone())
        .send()
        .await
        .map_err(|e| {
            format!(
                "Could not request OpenRouter quote: {}",
                redact_diagnostic_text(&e.to_string())
            )
        })?;

    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_HTTP_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Could not read OpenRouter quote response: {e}"))?;

    if status == 402 {
        return parse_openrouter_402_quote(
            &headers,
            &bytes,
            idempotency_key,
            body_json,
            credit_amount_usd,
            credit_micro_usd,
            Utc::now(),
        );
    }
    Err(extract_openrouter_error(status, &bytes))
}

#[derive(Debug, Clone)]
pub enum OpenRouterSubmitOutcome {
    Accepted(OpenRouterPurchaseApiData),
    /// HTTP 503 that still identified the purchase (`Location` or `error.metadata.purchase_id`).
    DeferredPoll {
        purchase_id: String,
        location: String,
        message: String,
    },
    /// Rejected strictly before payment settlement (e.g. 401/403 auth rejection).
    AuthRejected(String),
    /// Outcome unknown after signing/sending — MUST stay `PossiblySent` and never auto-pay again!
    Uncertain(String),
}

/// Step 3 — Dispatches the signed Tempo MPP credential ONCE with `X-Api-Key` +
/// `Authorization: Payment ...` + identical `Idempotency-Key` + identical JSON body.
pub async fn submit_openrouter_tempo_purchase(
    client: &reqwest::Client,
    management_key: &str,
    idempotency_key: &str,
    body_json: &str,
    authorization_payment: &str,
) -> OpenRouterSubmitOutcome {
    let send = client
        .post(OPENROUTER_CREDITS_PURCHASES_URL)
        .header("X-Api-Key", management_key.trim())
        .header(AUTHORIZATION, authorization_payment)
        .header("Idempotency-Key", idempotency_key)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header("Accept", "application/json")
        .body(body_json.to_owned())
        .send()
        .await;

    let mut resp = match send {
        Ok(r) => r,
        Err(e) => {
            return OpenRouterSubmitOutcome::Uncertain(format!(
                "Network interrupted while submitting Tempo payment ({}). \
                 Do not pay again — use Check Status to recover safely with the original Idempotency-Key.",
                redact_diagnostic_text(&e.to_string())
            ));
        }
    };

    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = match IntegrationHttp::read_bounded(&mut resp, MAX_HTTP_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return OpenRouterSubmitOutcome::Uncertain(format!(
                "Response stream interrupted after sending Tempo payment ({e}). \
                 Do not pay again — use Check Status to recover safely."
            ));
        }
    };

    if status == 202 || (200..300).contains(&status) {
        return match parse_purchase_api_data(&headers, &bytes) {
            Ok(data) => OpenRouterSubmitOutcome::Accepted(data),
            Err(err) => OpenRouterSubmitOutcome::Uncertain(format!(
                "OpenRouter accepted the payment (HTTP {status}) but response metadata was incomplete ({err}). \
                 Use Check Status to recover the purchase ID."
            )),
        };
    }

    if status == 503 {
        if let Some((purchase_id, location)) = extract_503_recovery_purchase(&headers, &bytes) {
            return OpenRouterSubmitOutcome::DeferredPoll {
                purchase_id,
                location,
                message: "OpenRouter returned HTTP 503 with a purchase ID. Polling status safely without paying again.".into(),
            };
        }
        return OpenRouterSubmitOutcome::Uncertain(
            "OpenRouter returned HTTP 503 without a Location header. Your Tempo payment may have gone out — \
             do not pay again; wait a moment and click Recover Status."
                .into(),
        );
    }

    if matches!(status, 401 | 403) {
        return OpenRouterSubmitOutcome::AuthRejected(extract_openrouter_error(status, &bytes));
    }

    // Per OpenRouter's spec, 400/402/409/429/5xx after a paid Tempo attempt does NOT prove no
    // funds moved; keep PossiblySent and require unpaid recovery / wallet inspection.
    OpenRouterSubmitOutcome::Uncertain(format!(
        "{} Your Tempo transfer may still be settling — do not pay again; use Recover Status.",
        extract_openrouter_error(status, &bytes)
    ))
}

/// Step 4 — Polls `GET /api/v1/credits/purchases/{purchase_id}` using `Authorization: Bearer`.
pub async fn poll_openrouter_purchase(
    client: &reqwest::Client,
    management_key: &str,
    purchase_id: &str,
) -> Result<OpenRouterPurchaseApiData, String> {
    let valid_id = validate_openrouter_purchase_id(purchase_id)?;
    let url = format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{valid_id}");
    let mut resp = client
        .get(&url)
        .header(AUTHORIZATION, format!("Bearer {}", management_key.trim()))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| {
            format!(
                "Could not poll OpenRouter purchase status: {}",
                redact_diagnostic_text(&e.to_string())
            )
        })?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_HTTP_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Could not read OpenRouter status response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(extract_openrouter_error(status, &bytes));
    }
    parse_purchase_api_data(&headers, &bytes)
}

#[derive(Debug, Clone)]
pub enum OpenRouterRecoverOutcome {
    Recovered(OpenRouterPurchaseApiData),
    /// OpenRouter answered 402 — transfer not seen yet. NEVER pay this challenge!
    NotYetSeen(String),
    /// Server reported 503 with Location / purchase_id.
    DeferredPoll {
        purchase_id: String,
        location: String,
    },
    Error(String),
}

/// Safe 24-hour unpaid recovery for a `PossiblySent` Tempo purchase without a `purchase_id`.
/// Sends the exact original `Idempotency-Key` and `body_json` with NO payment credential.
pub async fn recover_openrouter_possibly_sent(
    client: &reqwest::Client,
    management_key: &str,
    idempotency_key: &str,
    body_json: &str,
) -> OpenRouterRecoverOutcome {
    let send = client
        .post(OPENROUTER_CREDITS_PURCHASES_URL)
        .header(AUTHORIZATION, format!("Bearer {}", management_key.trim()))
        .header("Idempotency-Key", idempotency_key)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header("Accept", "application/json")
        .body(body_json.to_owned())
        .send()
        .await;
    let mut resp = match send {
        Ok(r) => r,
        Err(e) => {
            return OpenRouterRecoverOutcome::Error(format!(
                "Could not check OpenRouter purchase recovery: {}",
                redact_diagnostic_text(&e.to_string())
            ));
        }
    };
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = match IntegrationHttp::read_bounded(&mut resp, MAX_HTTP_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => return OpenRouterRecoverOutcome::Error(format!("Recovery read error: {e}")),
    };
    if status == 202 || (200..300).contains(&status) {
        return match parse_purchase_api_data(&headers, &bytes) {
            Ok(data) => OpenRouterRecoverOutcome::Recovered(data),
            Err(e) => OpenRouterRecoverOutcome::Error(e),
        };
    }
    if status == 402 {
        return OpenRouterRecoverOutcome::NotYetSeen(
            "OpenRouter has not seen a Tempo transfer for this Idempotency-Key yet. \
             Wait a minute and check again — do not pay again unless you verified your Tempo wallet."
                .into(),
        );
    }
    if status == 503
        && let Some((purchase_id, location)) = extract_503_recovery_purchase(&headers, &bytes)
    {
        return OpenRouterRecoverOutcome::DeferredPoll {
            purchase_id,
            location,
        };
    }
    OpenRouterRecoverOutcome::Error(extract_openrouter_error(status, &bytes))
}

/// Applies an OpenRouter API purchase status update to a journal record and enforces
/// OpenRouter's 10-minute `awaiting_payment` / 30-minute `processing` support thresholds.
pub fn apply_poll_data_to_record(
    rec: &mut OpenRouterPurchaseRecord,
    data: &OpenRouterPurchaseApiData,
    now: DateTime<Utc>,
) {
    rec.purchase_id = Some(data.purchase_id.clone());
    if data.location.is_some() {
        rec.location = data.location.clone();
    }
    if data.tx_hash.is_some() {
        rec.tx_hash = data.tx_hash.clone();
    }
    if let Some(ref reason) = data.failure_reason {
        rec.failure_reason = Some(reason.clone());
    }
    rec.updated_at = now;
    let anchor = rec.submitted_at.unwrap_or(rec.created_at);
    let elapsed_secs = now.signed_duration_since(anchor).num_seconds().max(0);
    match data.status.as_str() {
        "credited" => {
            rec.phase = OpenRouterPurchasePhase::Credited;
            rec.status_message = format!(
                "{} added to your OpenRouter account (paid {} {}).",
                format_micro_usd(rec.credit_micro_usd),
                format_micro_usd(rec.total_micro_usd).trim_start_matches('$'),
                rec.token.symbol()
            );
        }
        "failed" => {
            rec.phase = OpenRouterPurchasePhase::Failed;
            let why = rec
                .failure_reason
                .as_deref()
                .unwrap_or("Payment or transfer failed.");
            rec.status_message = format!(
                "{why} Check your Tempo wallet before trying a new purchase — if a transfer went out, contact OpenRouter Support."
            );
        }
        "processing" => {
            if elapsed_secs >= OPENROUTER_PROCESSING_SUPPORT_SECS {
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message =
                    "Still processing after 30 minutes. Stop retrying and contact \
                                      OpenRouter Support with the Purchase ID and Tempo tx hash."
                        .into();
            } else {
                rec.phase = OpenRouterPurchasePhase::Processing;
                rec.status_message =
                    "Tempo transfer received; OpenRouter is minting credits…".into();
            }
        }
        _ => {
            if elapsed_secs >= OPENROUTER_AWAITING_SUPPORT_SECS {
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message = "Still awaiting payment after 10 minutes. Do not pay again — \
                                      check your Tempo wallet and contact OpenRouter Support with \
                                      the Purchase ID."
                    .into();
            } else {
                rec.phase = OpenRouterPurchasePhase::AwaitingPayment;
                rec.status_message =
                    "Submitted to OpenRouter; waiting for Tempo transfer confirmation…".into();
            }
        }
    }
}
