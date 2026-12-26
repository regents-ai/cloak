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
//! - Persists `PossiblySent` to `<data_dir>/openrouter-credit-purchases.json` before
//!   dispatching the paid Tempo MPP request, and NEVER auto-pays a second `402` challenge
//!   after a possible payment.
//! - Reads (`list_readonly`) are strictly side-effect free; crash promotion runs explicitly
//!   once at startup (`reconcile_startup`).
//! - All outbound HTTP requests honor Cloak's `TorSocksResolver` + post-DNS IP pinning.

mod receipt;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::diagnostics::redact_diagnostic_text;
use crate::integration_kit::{
    EvmRpcClient, IntegrationHttp, TypedStore, encode_erc20_balance_of, encode_hex_0x,
    parse_hex_u128,
};
use crate::net_transport::{PinnedHttpClientOptions, TorSocksResolver};
use crate::spend_guard::{SpendCostSource, SpendLedger, SpendReceiptStatus, format_micro_usd};
use crate::state::constant_time_eq;
use crate::storage;
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner};
use crate::taskmarket_tempo::{
    MppChallenge, TEMPO_DEFAULT_SPONSORED_GAS_LIMIT, TEMPO_EXPIRING_NONCE_VALID_BEFORE_SECS,
    TEMPO_MAX_FEE_PER_GAS, TEMPO_MAX_VALID_BEFORE_AHEAD_SECS, encode_mpp_attribution_memo,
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
pub const OPENROUTER_RECOVERY_402_WAIT_SECS: u64 = 60; // ~1 min wait after repeated 402
pub const OPENROUTER_VISIBLE_TX_AWAITING_SUPPORT_SECS: i64 = 120; // sooner when tx already visible
pub const OPENROUTER_AWAITING_SUPPORT_SECS: i64 = 600; // 10 min stuck awaiting_payment / 402
pub const OPENROUTER_PROCESSING_SUPPORT_SECS: i64 = 1_800; // 30 min max poll window

const JOURNAL_FILE_NAME: &str = "openrouter-credit-purchases.json";
const JOURNAL_SCHEMA_VERSION: u32 = 2;
const ACCOUNT_FINGERPRINT_DOMAIN: &[u8] = b"regents-cloak:openrouter-management-account:v1:";
const ACCOUNT_FINGERPRINT_PREFIX: &str = "sha256:";
const MAX_JOURNAL_ENTRIES: usize = 100;
const MAX_HTTP_RESPONSE_BYTES: usize = 512 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Conservative, non-secret, opaque account-continuity token derived from the currently
/// authenticated OpenRouter Management credential. Intentionally omits `Display` and
/// `Serialize`, and redacts `Debug`, so it can never be exposed to UI records or logs.
#[derive(Clone)]
pub struct OpenRouterAccountToken([u8; 32]);

impl OpenRouterAccountToken {
    pub fn from_management_key(management_key: &str) -> Result<Self, String> {
        let trimmed = management_key.trim();
        if trimmed.is_empty() {
            return Err("OpenRouter Management Key is empty.".into());
        }
        let mut hasher = Sha256::new();
        hasher.update(ACCOUNT_FINGERPRINT_DOMAIN);
        hasher.update(trimmed.as_bytes());
        Ok(Self(hasher.finalize().into()))
    }

    fn to_persisted_fingerprint(&self) -> String {
        format!("{ACCOUNT_FINGERPRINT_PREFIX}{}", hex::encode(self.0))
    }

    fn matches_persisted_fingerprint(&self, stored: &str) -> bool {
        let current = self.to_persisted_fingerprint();
        constant_time_eq(current.as_bytes(), stored.trim().as_bytes())
    }
}

impl PartialEq for OpenRouterAccountToken {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(&self.0, &other.0)
    }
}

impl Eq for OpenRouterAccountToken {}

impl fmt::Debug for OpenRouterAccountToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenRouterAccountToken(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterAccountContinuity {
    Matched,
    Mismatch,
    UnknownLegacy,
    MissingKey,
}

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

impl OpenRouterTempoOffer {
    /// Self-paid Tempo transactions name the same six-decimal TIP-20 as their fee token.
    /// Round the signing envelope's gas cap up to token base units.
    pub fn max_network_fee(&self) -> u64 {
        if self.fee_payer {
            return 0;
        }
        receipt::network_fee(
            TEMPO_DEFAULT_SPONSORED_GAS_LIMIT.into(),
            TEMPO_MAX_FEE_PER_GAS,
        )
    }

    pub fn transfer_memo(&self) -> [u8; 32] {
        self.memo_hex
            .as_deref()
            .and_then(parse_hex_32)
            .unwrap_or_else(|| {
                encode_mpp_attribution_memo(&self.raw_challenge.id, &self.raw_challenge.realm)
            })
    }

    pub fn max_debit(&self) -> Result<u64, String> {
        self.total_micro_usd
            .checked_add(self.max_network_fee())
            .ok_or_else(|| "The Tempo debit is too large.".into())
    }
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
    // Local review context is deliberately lost on serialization. A restored quote is read-only.
    #[serde(skip)]
    review: Option<OpenRouterAccountToken>,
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
    fn review_token(
        &self,
        key: &str,
        wallets: &crate::shared_wallet::View,
        session: (u64, u64, bool),
    ) -> Result<OpenRouterAccountToken, String> {
        let payer = wallets
            .active_account("openrouter.credits")
            .map(|a| (a.id, &a.address));
        let context = serde_json::to_vec(&(self, session, wallets.revision, payer))
            .map_err(|_| "Refresh the OpenRouter quote.")?;
        let mut digest = Sha256::new();
        digest.update(b"cloak:openrouter:review:v2");
        digest.update(OpenRouterAccountToken::from_management_key(key)?.0);
        digest.update(context);
        Ok(OpenRouterAccountToken(digest.finalize().into()))
    }

    pub fn verify_review(
        &self,
        key: &str,
        wallets: &crate::shared_wallet::View,
        session: (u64, u64, bool),
    ) -> Result<(), String> {
        let current = self.review_token(key, wallets, session)?;
        if self.review.as_ref() != Some(&current) {
            return Err("Your account, connection, or quote changed. Get a new quote.".into());
        }
        Ok(())
    }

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

    pub fn idempotency_deadline(&self) -> DateTime<Utc> {
        self.quoted_at + ChronoDuration::seconds(OPENROUTER_IDEMPOTENCY_WINDOW_SECS)
    }

    pub fn validate_for_tempo_offer(
        &self,
        token: OpenRouterTempoToken,
        now: DateTime<Utc>,
    ) -> Result<&OpenRouterTempoOffer, String> {
        let key = self.idempotency_key.trim();
        if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
            return Err("Quote is missing a valid Idempotency-Key. Request a fresh quote.".into());
        }
        validate_unpaid_body_json(
            &self.body_json,
            &self.credit_amount_usd,
            self.credit_micro_usd,
        )?;
        if self.credit_micro_usd < OPENROUTER_MIN_CREDIT_MICRO_USD
            || self.credit_micro_usd > OPENROUTER_MAX_TOTAL_MICRO_USD
        {
            return Err("Quote credit amount is outside OpenRouter's allowed bounds.".into());
        }
        if self.is_expired(now) || now >= self.idempotency_deadline() {
            return Err("This quote expired. Request a fresh quote before paying.".into());
        }
        let offer = self
            .offer_for(token)
            .ok_or_else(|| format!("OpenRouter did not offer {} in this quote.", token.symbol()))?;
        if offer.chain_id != OPENROUTER_TEMPO_CHAIN_ID {
            return Err("Quote Tempo chain ID is not supported.".into());
        }
        if OpenRouterTempoToken::from_contract(&offer.token_contract) != Some(offer.token) {
            return Err("Quote token contract does not match allowlisted OUSD or USDC.e.".into());
        }
        if !is_valid_evm_address(&offer.recipient)
            || !offer.recipient[2..].bytes().any(|b| b != b'0')
        {
            return Err("Quote deposit recipient address is invalid.".into());
        }
        if offer.credit_micro_usd != self.credit_micro_usd
            || offer.credit_micro_usd.checked_add(offer.fee_micro_usd)
                != Some(offer.total_micro_usd)
            || offer.total_micro_usd < OPENROUTER_MIN_CREDIT_MICRO_USD
            || offer.total_micro_usd > OPENROUTER_MAX_TOTAL_MICRO_USD
        {
            return Err("Quote totals did not match the requested credit amount and fee.".into());
        }
        if offer.expires_at.is_some_and(|exp| now >= exp) {
            return Err("This quote expired. Request a fresh quote before paying.".into());
        }
        Ok(offer)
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

    pub const fn is_unresolved(self) -> bool {
        self.is_active() || matches!(self, Self::NeedsSupport)
    }

    pub const fn is_pollable(self) -> bool {
        matches!(self, Self::AwaitingPayment | Self::Processing)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reserved => "Reserved",
            Self::PossiblySent => "Transfer unconfirmed",
            Self::AwaitingPayment => "Awaiting Tempo transfer",
            Self::Processing => "Processing",
            Self::Credited => "Credited",
            Self::Failed => "Failed",
            Self::NeedsSupport => "Needs Support",
        }
    }
}

/// Independent debit / transfer state, separate from OpenRouter credit fulfillment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterDebitState {
    #[default]
    Unknown,
    NotPaid,
    Unconfirmed,
    Confirmed,
}

/// Independent credit delivery state, separate from Tempo transfer settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterFulfillmentState {
    #[default]
    Pending,
    Accepted,
    WaitingForCredits,
    Credited,
    NotDelivered,
}

const fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

const fn is_false(v: &bool) -> bool {
    !*v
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer_account_id: Option<Uuid>,
    pub payer: String,
    pub recipient: String,
    pub fee_payer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_challenge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_fee_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_reservation_id: Option<Uuid>,
    pub phase: OpenRouterPurchasePhase,
    #[serde(default)]
    pub debit_state: OpenRouterDebitState,
    #[serde(default)]
    pub fulfillment_state: OpenRouterFulfillmentState,
    pub status_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    pub via_tor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_request_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debit_confirmed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credited_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub idempotency_expires_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub recovery_402_count: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub evidence_conflict: bool,
}

impl OpenRouterPurchaseRecord {
    pub fn idempotency_deadline(&self) -> Option<DateTime<Utc>> {
        let started = self.first_request_at?;
        let from_first = started + ChronoDuration::seconds(OPENROUTER_IDEMPOTENCY_WINDOW_SECS);
        Some(from_first.min(self.idempotency_expires_at))
    }

    pub fn is_within_idempotency_window(&self, now: DateTime<Utc>) -> bool {
        let Some(started) = self.first_request_at else {
            return false;
        };
        let Some(deadline) = self.idempotency_deadline() else {
            return false;
        };
        now >= started && now < deadline
    }

    pub fn has_valid_original_request(&self) -> bool {
        let key = self.idempotency_key.trim();
        !key.is_empty()
            && !key.chars().any(char::is_control)
            && validate_unpaid_body_json(
                &self.body_json,
                &self.credit_amount_usd,
                self.credit_micro_usd,
            )
            .is_ok()
    }

    pub fn is_debit_confirmed(&self) -> bool {
        self.debit_state == OpenRouterDebitState::Confirmed
            || self.phase == OpenRouterPurchasePhase::Credited
    }

    pub fn is_definitive_non_payment(&self) -> bool {
        self.phase == OpenRouterPurchasePhase::Failed
            && self.debit_state == OpenRouterDebitState::NotPaid
            && self.tx_hash.is_none()
            && !self.evidence_conflict
    }

    /// Wallet activity and purchase history show the same transfer and delivery evidence.
    pub fn transfer_label(&self) -> &'static str {
        if self.evidence_conflict {
            "Conflicting evidence"
        } else if self.is_definitive_non_payment() {
            "No payment made"
        } else if self.is_debit_confirmed() {
            "Paid"
        } else if self.phase == OpenRouterPurchasePhase::Reserved
            && self.debit_state == OpenRouterDebitState::Unknown
            && self.submitted_at.is_none()
            && self.tx_hash.is_none()
        {
            "Not sent"
        } else {
            "Transfer unconfirmed"
        }
    }

    pub fn delivery_label(&self) -> &'static str {
        use OpenRouterFulfillmentState as Delivery;
        use OpenRouterPurchasePhase as Phase;
        match (self.phase, self.fulfillment_state) {
            _ if self.evidence_conflict => "Stopped · needs help",
            (Phase::Credited, _) | (_, Delivery::Credited) => "Credits delivered",
            _ if self.is_definitive_non_payment() => "Not delivered",
            (_, Delivery::NotDelivered) => "Not delivered",
            (Phase::Processing, _) | (_, Delivery::WaitingForCredits) => "Waiting for credits",
            (_, Delivery::Accepted) => "Accepted · waiting for credits",
            _ => "Pending",
        }
    }

    pub fn is_terminal_closed(&self) -> bool {
        !self.evidence_conflict
            && (self.phase == OpenRouterPurchasePhase::Credited || self.is_definitive_non_payment())
    }

    pub fn is_unresolved(&self) -> bool {
        !self.is_terminal_closed()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalDoc {
    #[serde(default = "default_legacy_journal_version")]
    version: u32,
    records: Vec<OpenRouterPurchaseRecord>,
    /// Owner-only opaque account-continuity fingerprints keyed by record ID; never placed on
    /// UI-facing `OpenRouterPurchaseRecord` or snapshot DTOs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    account_fingerprints: BTreeMap<Uuid, String>,
}

const fn default_legacy_journal_version() -> u32 {
    1
}

impl Default for JournalDoc {
    fn default() -> Self {
        Self {
            version: JOURNAL_SCHEMA_VERSION,
            records: Vec::new(),
            account_fingerprints: BTreeMap::new(),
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

    fn load_doc_readonly(data_dir: &Path) -> Result<JournalDoc, String> {
        let invalid = "Can’t verify OpenRouter payment history. Keep the original file.";
        let store = TypedStore::<JournalDoc>::new(Self::path(data_dir));
        let doc = store.load_read_only().map_err(|_| invalid.to_owned())?;
        let mut ids = BTreeSet::new();
        let mut reservations = BTreeSet::new();
        let mut keys = BTreeSet::new();
        if !(1..=JOURNAL_SCHEMA_VERSION).contains(&doc.version)
            || doc.records.iter().any(|r| {
                !ids.insert(r.id)
                    || r.spend_reservation_id
                        .is_some_and(|id| !reservations.insert(id))
                    || (!r.idempotency_key.is_empty() && !keys.insert(&r.idempotency_key))
                    || r.credit_micro_usd.checked_add(r.fee_micro_usd) != Some(r.total_micro_usd)
                    || r.chain_id != OPENROUTER_TEMPO_CHAIN_ID
            })
        {
            return Err(invalid.into());
        }
        Ok(doc)
    }

    /// Strictly side-effect-free read of persisted purchase records (newest first).
    pub fn list_readonly(data_dir: &Path) -> Result<Vec<OpenRouterPurchaseRecord>, String> {
        let mut records = Self::load_doc_readonly(data_dir)?.records;
        records.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(records)
    }

    /// Read-only check verifying whether `management_key` matches the opaque account identity
    /// recorded when `record_id` was created.
    pub fn check_account_continuity(
        data_dir: &Path,
        record_id: Uuid,
        management_key: &str,
    ) -> Result<OpenRouterAccountContinuity, String> {
        let doc = Self::load_doc_readonly(data_dir)?;
        Ok(check_continuity_in_doc(
            &doc,
            record_id,
            Some(management_key),
        ))
    }

    /// Read-only lookup for any unresolved OpenRouter purchase blocking a new top-up.
    pub fn find_blocking_purchase_readonly(
        data_dir: &Path,
        management_key: Option<&str>,
    ) -> Result<Option<(OpenRouterPurchaseRecord, OpenRouterAccountContinuity)>, String> {
        let doc = Self::load_doc_readonly(data_dir)?;
        Ok(find_blocking_in_doc(&doc, management_key))
    }

    /// Read-only preflight guard preventing duplicate or overlapping OpenRouter Tempo purchases.
    pub fn check_can_start_purchase_readonly(
        data_dir: &Path,
        management_key: &str,
    ) -> Result<(), String> {
        let doc = Self::load_doc_readonly(data_dir)?;
        ensure_no_blocking_in_doc(&doc, Some(management_key), None)
    }

    fn mutate_doc<R, F>(data_dir: &Path, ensure_dir: bool, f: F) -> Result<R, String>
    where
        F: FnOnce(&mut JournalDoc) -> Result<(bool, R), String>,
    {
        let path = Self::path(data_dir);
        if ensure_dir && let Some(parent) = path.parent() {
            storage::make_owner_only_dir(parent)
                .map_err(|e| format!("Could not prepare OpenRouter credit journal dir: {e}"))?;
        }
        let mut logic_err: Option<String> = None;
        let mut out: Option<R> = None;
        let mut f = Some(f);
        let io_res = storage::with_file_lock(&path, || {
            let store = TypedStore::<JournalDoc>::new(&path);
            let mut doc = Self::load_doc_readonly(data_dir).map_err(std::io::Error::other)?;
            match f.take().expect("once")(&mut doc) {
                Ok((dirty, val)) => {
                    if dirty {
                        doc.version = doc.version.max(JOURNAL_SCHEMA_VERSION);
                        doc.records.sort_by_key(|a| std::cmp::Reverse(a.created_at));
                        prune_journal_doc(&mut doc);
                        store.save_atomic(&doc)?;
                    }
                    out = Some(val);
                }
                Err(msg) => logic_err = Some(msg),
            }
            Ok(())
        });
        if let Some(msg) = logic_err {
            return Err(msg);
        }
        io_res.map_err(|e: std::io::Error| {
            format!("Could not persist OpenRouter credit purchase journal: {e}")
        })?;
        out.ok_or_else(|| "OpenRouter credit journal update did not complete.".into())
    }

    /// Atomically verifies no unresolved purchase or duplicate `Idempotency-Key` exists under
    /// the journal's OS file lock, then persists `record` and its opaque account fingerprint.
    pub fn claim_purchase_atomic(
        data_dir: &Path,
        record: OpenRouterPurchaseRecord,
        management_key: &str,
    ) -> Result<(), String> {
        let token = OpenRouterAccountToken::from_management_key(management_key)?;
        Self::mutate_doc(data_dir, true, |doc| {
            ensure_no_blocking_in_doc(doc, Some(management_key), Some(&record.idempotency_key))?;
            if doc
                .records
                .iter()
                .any(|r| r.id == record.id || r.spend_reservation_id == Some(record.id))
            {
                return Err("This purchase is already recorded. Check its status.".into());
            }
            doc.account_fingerprints
                .insert(record.id, token.to_persisted_fingerprint());
            doc.records.push(record);
            Ok((true, ()))
        })
    }

    /// Atomically mutates the live on-disk record `record_id` under the journal lock
    /// (preventing stale read-await-write clobbering) and returns the persisted record.
    pub fn update_record<F>(
        data_dir: &Path,
        record_id: Uuid,
        mutate: F,
    ) -> Result<OpenRouterPurchaseRecord, String>
    where
        F: FnOnce(&mut OpenRouterPurchaseRecord),
    {
        Self::mutate_doc(data_dir, false, |doc| {
            let Some(slot) = doc.records.iter_mut().find(|r| r.id == record_id) else {
                return Err("Purchase record not found.".into());
            };
            mutate(slot);
            Ok((true, slot.clone()))
        })
    }

    /// Claim a short interval across windows before making an unpaid status request.
    /// A crash during the read must not prevent a later check.
    pub fn begin_status(
        data_dir: &Path,
        expected: &OpenRouterPurchaseRecord,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        Self::mutate_doc(data_dir, false, |doc| {
            let row = doc
                .records
                .iter_mut()
                .find(|r| r.id == expected.id)
                .ok_or("Purchase not found.")?;
            if row != expected
                || row.phase == OpenRouterPurchasePhase::Reserved
                || row.evidence_conflict
                || row.is_terminal_closed()
            {
                return Err("Purchase changed. Refresh the receipt.".into());
            }
            let now = Utc::now();
            if row.next_retry_at.is_some_and(|t| t > now) {
                return Err("Please wait before checking this purchase again.".into());
            }
            row.next_retry_at =
                Some(now + ChronoDuration::seconds(OPENROUTER_POLL_INTERVAL_SECS as i64));
            Ok((true, row.clone()))
        })
    }

    /// Explicit startup-only crash recovery and v1->v2 migration.
    /// Resolves interrupted reservations and preserves nonterminal and
    /// `NeedsSupport` records (including legacy `Failed` entries with open holds or tx hashes),
    /// and synchronizes `spend-ledger.json` when present using the same spend rules as live
    /// polling and recovery.
    pub fn reconcile_startup(data_dir: &Path) -> Result<usize, String> {
        let path = Self::path(data_dir);
        let ledger_path = data_dir.join("spend-ledger.json");
        if ledger_path.is_file() {
            let mut ledger = SpendLedger::open_live(Some(ledger_path), 200);
            Self::reconcile_startup_with_spend_ledger(data_dir, &mut ledger)
        } else if path.exists() {
            Self::reconcile_startup_journal_only(data_dir, &BTreeSet::new())
                .map(|(promoted, _)| promoted)
        } else {
            Ok(0)
        }
    }

    /// Explicit startup-only reconciliation against a caller-supplied `SpendLedger`.
    /// Acquires the journal lock and `SpendLedger` lock sequentially (never nested).
    pub fn reconcile_startup_with_spend_ledger(
        data_dir: &Path,
        ledger: &mut SpendLedger,
    ) -> Result<usize, String> {
        let mut count = 0usize;
        let path = Self::path(data_dir);
        let open_holds: BTreeSet<Uuid> = ledger
            .all_receipts()
            .into_iter()
            .filter(|r| {
                matches!(
                    r.status,
                    SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous
                )
            })
            .map(|r| r.id)
            .collect();
        if path.exists() {
            let (promoted, records) = Self::reconcile_startup_journal_only(data_dir, &open_holds)?;
            count += promoted;
            for rec in &records {
                if sync_openrouter_spend_ledger(ledger, rec)? {
                    count += 1;
                }
            }
        }
        // Promote any orphaned OpenRouter Reserved hold not matched by a journal record.
        for r in ledger.all_receipts() {
            if r.service == "openrouter_credits" && r.status == SpendReceiptStatus::Reserved {
                ledger.try_mark_ambiguous_with_source(r.id, SpendCostSource::Reported)?;
                count += 1;
            }
        }
        Ok(count)
    }

    fn reconcile_startup_journal_only(
        data_dir: &Path,
        hold_set: &BTreeSet<Uuid>,
    ) -> Result<(usize, Vec<OpenRouterPurchaseRecord>), String> {
        Self::mutate_doc(data_dir, false, |doc| {
            let mut promoted = 0usize;
            let mut dirty = doc.version < JOURNAL_SCHEMA_VERSION;
            let now = Utc::now();
            for rec in &mut doc.records {
                if migrate_and_reconcile_record_on_startup(rec, hold_set, now) {
                    promoted += 1;
                    dirty = true;
                } else if normalize_legacy_record_states(rec) {
                    dirty = true;
                }
            }
            Ok((dirty, (promoted, doc.records.clone())))
        })
    }

    /// Atomically inserts or updates a purchase record while preserving all unresolved records
    /// and any stored opaque account fingerprint for `record.id`.
    pub fn upsert(data_dir: &Path, record: OpenRouterPurchaseRecord) -> Result<(), String> {
        Self::mutate_doc(data_dir, true, |doc| {
            if let Some(slot) = doc.records.iter_mut().find(|r| r.id == record.id) {
                *slot = record;
            } else {
                doc.records.push(record);
            }
            Ok((true, ()))
        })
    }
}

fn check_continuity_in_doc(
    doc: &JournalDoc,
    record_id: Uuid,
    management_key: Option<&str>,
) -> OpenRouterAccountContinuity {
    let Some(stored_fp) = doc.account_fingerprints.get(&record_id) else {
        return OpenRouterAccountContinuity::UnknownLegacy;
    };
    let Some(key) = management_key.map(str::trim).filter(|k| !k.is_empty()) else {
        return OpenRouterAccountContinuity::MissingKey;
    };
    match OpenRouterAccountToken::from_management_key(key) {
        Ok(tok) if tok.matches_persisted_fingerprint(stored_fp) => {
            OpenRouterAccountContinuity::Matched
        }
        Ok(_) => OpenRouterAccountContinuity::Mismatch,
        Err(_) => OpenRouterAccountContinuity::MissingKey,
    }
}

fn find_blocking_in_doc(
    doc: &JournalDoc,
    management_key: Option<&str>,
) -> Option<(OpenRouterPurchaseRecord, OpenRouterAccountContinuity)> {
    let rec = doc.records.iter().find(|r| r.is_unresolved())?;
    let continuity = check_continuity_in_doc(doc, rec.id, management_key);
    Some((rec.clone(), continuity))
}

fn ensure_no_blocking_in_doc(
    doc: &JournalDoc,
    management_key: Option<&str>,
    new_idempotency_key: Option<&str>,
) -> Result<(), String> {
    if let Some(key) = new_idempotency_key
        && doc.records.iter().any(|r| r.idempotency_key == key)
    {
        return Err(
            "An OpenRouter purchase with this Idempotency-Key already exists. Check its status \
             instead of starting a duplicate payment."
                .into(),
        );
    }
    if let Some((blocking, continuity)) = find_blocking_in_doc(doc, management_key) {
        let msg = match continuity {
            OpenRouterAccountContinuity::Matched => format!(
                "An earlier ${} OpenRouter credit purchase is still unresolved ({}). Check or \
                 recover its status before starting a new purchase.",
                blocking.credit_amount_usd,
                blocking.phase.label()
            ),
            OpenRouterAccountContinuity::UnknownLegacy => format!(
                "An earlier ${} OpenRouter credit purchase has no verified account reference ({}). \
                 Resolve or review it in Needs Support before starting a new purchase.",
                blocking.credit_amount_usd,
                blocking.phase.label()
            ),
            OpenRouterAccountContinuity::Mismatch | OpenRouterAccountContinuity::MissingKey => {
                format!(
                    "An earlier ${} OpenRouter credit purchase from another Management Key is \
                     still unresolved ({}). Restore the original Management Key to resolve it \
                     before starting a new purchase.",
                    blocking.credit_amount_usd,
                    blocking.phase.label()
                )
            }
        };
        return Err(msg);
    }
    Ok(())
}

fn migrate_and_reconcile_record_on_startup(
    rec: &mut OpenRouterPurchaseRecord,
    open_spend_holds: &BTreeSet<Uuid>,
    now: DateTime<Utc>,
) -> bool {
    if rec.phase == OpenRouterPurchasePhase::Reserved {
        // Only the unified operation ID guarantees we committed a dispatch marker before sending.
        if rec.spend_reservation_id == Some(rec.id)
            && rec.submitted_at.is_none()
            && !rec.evidence_conflict
            && rec.debit_state == OpenRouterDebitState::Unknown
            && rec.tx_hash.is_none()
            && rec.purchase_id.is_none()
            && rec.debit_confirmed_at.is_none()
            && rec.credited_at.is_none()
        {
            rec.phase = OpenRouterPurchasePhase::Failed;
            rec.debit_state = OpenRouterDebitState::NotPaid;
            rec.fulfillment_state = OpenRouterFulfillmentState::NotDelivered;
            rec.status_message = "Stopped before sending. No payment made.".into();
            rec.updated_at = now;
            return true;
        }

        rec.phase = OpenRouterPurchasePhase::PossiblySent;
        rec.debit_state = OpenRouterDebitState::Unconfirmed;
        rec.fulfillment_state = OpenRouterFulfillmentState::Pending;
        rec.status_message = "Cloak closed while this payment was in flight. \
            Check status safely with the original Idempotency-Key; do not pay again."
            .into();
        rec.updated_at = now;
        return true;
    }
    if rec.phase == OpenRouterPurchasePhase::Failed
        && rec.debit_state == OpenRouterDebitState::Unknown
    {
        let has_open_hold = rec
            .spend_reservation_id
            .is_some_and(|id| open_spend_holds.contains(&id));
        if rec.tx_hash.is_some() || has_open_hold {
            rec.phase = OpenRouterPurchasePhase::NeedsSupport;
            rec.debit_state = OpenRouterDebitState::Unconfirmed;
            rec.fulfillment_state = OpenRouterFulfillmentState::NotDelivered;
            rec.status_message = "An earlier failed purchase still has transfer evidence or an \
                open spend hold. Do not pay again — check your Tempo wallet and contact OpenRouter \
                Support."
                .into();
            rec.updated_at = now;
            return true;
        }
    }
    false
}

fn normalize_legacy_record_states(rec: &mut OpenRouterPurchaseRecord) -> bool {
    if rec.debit_state != OpenRouterDebitState::Unknown {
        return false;
    }
    match rec.phase {
        OpenRouterPurchasePhase::Credited => {
            rec.debit_state = OpenRouterDebitState::Confirmed;
            rec.fulfillment_state = OpenRouterFulfillmentState::Credited;
            true
        }
        OpenRouterPurchasePhase::Processing => {
            rec.debit_state = OpenRouterDebitState::Unconfirmed;
            rec.fulfillment_state = OpenRouterFulfillmentState::WaitingForCredits;
            true
        }
        OpenRouterPurchasePhase::AwaitingPayment => {
            rec.debit_state = OpenRouterDebitState::Unconfirmed;
            rec.fulfillment_state = OpenRouterFulfillmentState::Accepted;
            true
        }
        OpenRouterPurchasePhase::PossiblySent => {
            rec.debit_state = OpenRouterDebitState::Unconfirmed;
            true
        }
        OpenRouterPurchasePhase::NeedsSupport => {
            rec.debit_state = OpenRouterDebitState::Unconfirmed;
            true
        }
        OpenRouterPurchasePhase::Reserved | OpenRouterPurchasePhase::Failed => false,
    }
}

fn prune_journal_doc(doc: &mut JournalDoc) {
    prune_journal_records(&mut doc.records);
    let kept_ids: BTreeSet<Uuid> = doc.records.iter().map(|r| r.id).collect();
    doc.account_fingerprints
        .retain(|id, _| kept_ids.contains(id));
}

fn prune_journal_records(records: &mut Vec<OpenRouterPurchaseRecord>) {
    if records.len() <= MAX_JOURNAL_ENTRIES {
        return;
    }
    let mut kept = Vec::with_capacity(MAX_JOURNAL_ENTRIES);
    let mut terminal = Vec::new();
    for rec in records.drain(..) {
        if rec.is_unresolved() {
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

/// Applies the authoritative OpenRouter spend-ledger transition for `record` idempotently.
/// Shared across submit, polling, recovery, and startup reconciliation:
/// - Confirmed debit (`Credited`, or `debit_state == Confirmed` without conflict)
///   settles the reservation ONCE even while credit delivery is still pending.
/// - Definitive non-payment (`Failed` + `NotPaid` + no `tx_hash` + no conflict) releases ONCE.
/// - Uncertain, awaiting, `NeedsSupport`, or conflicting records NEVER release their hold.
pub fn sync_openrouter_spend_ledger(
    ledger: &mut SpendLedger,
    record: &OpenRouterPurchaseRecord,
) -> Result<bool, String> {
    let Some(res_id) = record.spend_reservation_id else {
        return Ok(false);
    };
    if ledger.is_corrupted() {
        return Err("Spending history needs attention.".into());
    }
    let Some(hold) = ledger.all_receipts().into_iter().find(|r| r.id == res_id) else {
        // The journal is persisted before the hold. Older closed receipts can also be pruned.
        return Ok(false);
    };
    let cap = if record.fee_payer || res_id != record.id {
        0
    } else {
        receipt::network_fee(
            TEMPO_DEFAULT_SPONSORED_GAS_LIMIT.into(),
            TEMPO_MAX_FEE_PER_GAS,
        )
    };
    if hold.service != "openrouter_credits"
        || hold.provider != "openrouter"
        || hold.idempotency_key != format!("openrouter-credits:{}", record.idempotency_key)
        || hold.network != Some(crate::spend_guard::PaymentNetworkId::Tempo)
        || hold.chain_id != Some(record.chain_id)
        || hold.recipient.as_deref() != Some(&record.recipient)
        || hold.asset != record.token.symbol()
        || record.total_micro_usd.checked_add(cap) != Some(hold.authorized_max_micro_usd)
        || record.network_fee_micro_usd.is_some_and(|fee| fee > cap)
    {
        return Err("OpenRouter payment and spending history disagree. Keep both records.".into());
    }
    if record.evidence_conflict {
        ledger.try_mark_ambiguous_with_source(res_id, SpendCostSource::Reported)?;
        return Ok(false);
    }
    if record.is_debit_confirmed() {
        let estimated = cap != 0 && record.network_fee_micro_usd.is_none();
        return ledger.reconcile_reservation_with_source(
            res_id,
            Some(record.total_micro_usd),
            Some(record.network_fee_micro_usd.unwrap_or(cap)),
            record.tx_hash.clone(),
            false,
            Some(if estimated {
                SpendCostSource::Estimated
            } else {
                SpendCostSource::Reported
            }),
        );
    }
    if record.is_definitive_non_payment() {
        return ledger.reconcile_reservation(res_id, None, None, None, true);
    }
    if record.phase != OpenRouterPurchasePhase::Reserved {
        ledger.try_mark_ambiguous_with_source(res_id, SpendCostSource::Reported)?;
    }
    Ok(false)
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

fn json_decimal_str(v: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(val) = v.get(*key) else { continue };
        if let Some(s) = val.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        } else if let Some(n) = val.as_number() {
            return Some(n.to_string());
        } else if !val.is_null() {
            return Some(val.to_string());
        }
    }
    None
}

fn parse_usd_string_to_micro(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if let Some(micro) = crate::spend_guard::parse_usd_to_micro(trimmed) {
        return Some(micro);
    }
    if let Some((whole, frac)) = trimmed.strip_prefix('$').unwrap_or(trimmed).split_once('.') {
        let trimmed_frac = frac.trim_end_matches('0');
        let normalized = if trimmed_frac.is_empty() {
            whole.to_owned()
        } else {
            format!("{whole}.{trimmed_frac}")
        };
        if let Some(micro) = crate::spend_guard::parse_usd_to_micro(&normalized) {
            return Some(micro);
        }
    }
    if trimmed.contains(['e', 'E'])
        && let Ok(v) = trimmed.parse::<f64>()
        && v.is_finite()
        && v >= 0.0
    {
        let scaled = v * 1_000_000.0;
        let rounded = scaled.round();
        if (scaled - rounded).abs() < 1e-9 && rounded >= 0.0 && rounded <= u64::MAX as f64 {
            return Some(rounded as u64);
        }
    }
    None
}

fn validate_unpaid_body_json(
    body_json: &str,
    expected_credit_amount_usd: &str,
    expected_credit_micro_usd: u64,
) -> Result<(), String> {
    if body_json.trim().is_empty() {
        return Err("Original unpaid request body is missing.".into());
    }
    let val: Value = serde_json::from_str(body_json)
        .map_err(|_| "Original unpaid request body is not valid JSON.".to_owned())?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Original unpaid request body must be a JSON object.".to_owned())?;
    let raw_amt = json_decimal_str(&val, &["credit_amount_usd"])
        .ok_or_else(|| "Original unpaid request body is missing credit_amount_usd.".to_owned())?;
    let parsed_micro = parse_usd_string_to_micro(&raw_amt).ok_or_else(|| {
        "Original unpaid request body has an invalid credit_amount_usd.".to_owned()
    })?;
    if parsed_micro != expected_credit_micro_usd {
        return Err("Original unpaid request body amount does not match the quote.".into());
    }
    if let Some(s) = obj.get("credit_amount_usd").and_then(Value::as_str)
        && s.trim() != expected_credit_amount_usd.trim()
    {
        return Err("Original unpaid request body amount format does not match the quote.".into());
    }
    Ok(())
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
        review: None,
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
    let memo = offer.transfer_memo();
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRouterPurchaseApiData {
    pub purchase_id: String,
    pub status: String,
    pub credit_amount_usd: Option<String>,
    pub platform_fee_usd: Option<String>,
    pub total_charged_usd: Option<String>,
    pub failure_reason: Option<String>,
    pub location: Option<String>,
    pub tx_hash: Option<String>,
    pub payment_method: Option<String>,
    pub token: Option<String>,
    pub token_contract: Option<String>,
    pub currency: Option<String>,
    pub chain_id: Option<u64>,
    pub network: Option<String>,
    pub recipient: Option<String>,
    pub payer: Option<String>,
    pub idempotency_key: Option<String>,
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
    let status = match data.get("status") {
        None | Some(Value::Null) => "awaiting_payment".into(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
        Some(other) => other.to_string(),
    };
    let location = if let Some(raw_loc) = headers.get("location") {
        let loc_str = raw_loc
            .to_str()
            .map_err(|_| "OpenRouter returned a non-UTF-8 Location header.".to_owned())?;
        let (_, resolved_url) = resolve_openrouter_location(loc_str)?;
        Some(resolved_url)
    } else {
        Some(format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{purchase_id}"))
    };
    let header_tx = headers
        .get("payment-receipt")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_payment_receipt_tx_hash);
    let body_tx = json_str(
        data,
        &[
            "tx_hash",
            "txHash",
            "transaction_hash",
            "transactionHash",
            "payment_tx_hash",
            "paymentTxHash",
        ],
    );
    if let (Some(htx), Some(btx)) = (header_tx.as_deref(), body_tx.as_deref())
        && !htx.eq_ignore_ascii_case(btx)
    {
        return Err(
            "OpenRouter Payment-Receipt transaction hash conflicted with response tx_hash.".into(),
        );
    }
    let tx_hash = header_tx.or(body_tx);
    let mut chain_id = json_u64(data, &["chain_id", "chainId"]);
    let network = json_str(data, &["network", "chain"]);
    if chain_id.is_none()
        && let Some(raw_chain) = data
            .get("chain_id")
            .or_else(|| data.get("chainId"))
            .filter(|v| !v.is_null())
    {
        let parsed = raw_chain.as_str().and_then(|s| {
            let low = s.trim().to_ascii_lowercase();
            low.strip_prefix("eip155:")
                .unwrap_or(&low)
                .parse::<u64>()
                .ok()
        });
        // Preserve unparseable non-null chain_id as `Some(0)` so validation triggers a conflict
        // rather than silently accepting a separate `network` field.
        chain_id = Some(parsed.unwrap_or(0));
    }
    Ok(OpenRouterPurchaseApiData {
        purchase_id,
        status,
        credit_amount_usd: json_decimal_str(data, &["credit_amount_usd", "creditAmountUsd"]),
        platform_fee_usd: json_decimal_str(
            data,
            &["platform_fee_usd", "platformFeeUsd", "fee_usd", "feeUsd"],
        ),
        total_charged_usd: json_decimal_str(
            data,
            &[
                "total_charged_usd",
                "totalChargedUsd",
                "amount_usd",
                "amountUsd",
            ],
        ),
        failure_reason: json_str(data, &["failure_reason", "failureReason"])
            .as_deref()
            .map(redact_diagnostic_text),
        location,
        tx_hash,
        payment_method: json_str(data, &["payment_method", "paymentMethod", "method"]),
        token: json_str(data, &["token", "asset", "payment_token", "paymentToken"]),
        token_contract: json_str(
            data,
            &[
                "token_contract",
                "tokenContract",
                "token_address",
                "tokenAddress",
                "currency_address",
                "currencyAddress",
            ],
        ),
        currency: json_str(data, &["currency", "payment_currency", "paymentCurrency"]),
        chain_id,
        network,
        recipient: json_str(
            data,
            &[
                "recipient",
                "deposit_address",
                "depositAddress",
                "pay_to",
                "payTo",
            ],
        ),
        payer: json_str(
            data,
            &[
                "payer",
                "from",
                "sender",
                "payer_address",
                "payerAddress",
                "wallet_address",
                "walletAddress",
            ],
        ),
        idempotency_key: json_str(data, &["idempotency_key", "idempotencyKey"]),
    })
}

fn extract_503_recovery_purchase(headers: &HeaderMap, body: &[u8]) -> Option<(String, String)> {
    let from_header = headers
        .get("location")
        .and_then(|v| v.to_str().ok())
        .and_then(|loc| resolve_openrouter_location(loc).ok());
    let from_body = serde_json::from_slice::<Value>(body).ok().and_then(|root| {
        root.pointer("/error/metadata/purchase_id")
            .and_then(Value::as_str)
            .and_then(|pid| validate_openrouter_purchase_id(pid).ok())
            .map(|valid| {
                (
                    valid.to_owned(),
                    format!("{OPENROUTER_CREDITS_PURCHASES_URL}/{valid}"),
                )
            })
    });
    match (from_header, from_body) {
        (Some(h), Some(b)) if h.0 != b.0 => None,
        (Some(h), _) => Some(h),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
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
    let batch = [
        EvmRpcClient::json_rpc_request(1, "eth_chainId", json!([])),
        EvmRpcClient::eth_call_request(2, OPENROUTER_TEMPO_OUSD, &call_data),
        EvmRpcClient::eth_call_request(3, OPENROUTER_TEMPO_USDCE, &call_data),
    ];
    let rpc = EvmRpcClient::single(
        rpc_url_override.unwrap_or(OPENROUTER_TEMPO_RPC_URL),
        client,
        None,
    );
    let Ok((_, replies)) = rpc
        .post_batch(&batch, Some(OPENROUTER_TEMPO_CHAIN_ID), "Tempo RPC")
        .await
    else {
        out.rpc_error = Some("Couldn’t verify the network and balances on Tempo.".into());
        return out;
    };
    let balance = |id: u64| {
        let res = replies.get(&id)?.get("result")?.as_str()?;
        if res.len() != 66 || !res.starts_with("0x") || replies[&id].get("error").is_some() {
            return None;
        }
        u64::try_from(parse_hex_u128(res).ok()?).ok()
    };
    if let (Some(ousd), Some(usdce)) = (balance(2), balance(3)) {
        out.ousd_micro_usd = ousd;
        out.usdce_micro_usd = usdce;
    } else {
        out.rpc_error =
            Some("Couldn’t verify both Tempo token balances. Refresh to try again.".into());
    }
    out
}

/// Step 1 — Requests a free, non-charging `402` quote with a fresh `Idempotency-Key`.
pub async fn request_openrouter_credit_quote(
    client: &reqwest::Client,
    management_key: &str,
    credit_amount_raw: &str,
    wallets: &crate::shared_wallet::View,
    session: (u64, u64, bool),
) -> Result<OpenRouterCreditQuote, String> {
    let (credit_micro_usd, credit_amount_usd) = parse_openrouter_credit_amount(credit_amount_raw)?;
    let idempotency_key = Uuid::new_v4().to_string();
    let body_json = json!({ "credit_amount_usd": credit_amount_usd }).to_string();
    // Anchor the 24-hour idempotency window BEFORE the first unpaid POST leaves this device.
    let first_request_at = Utc::now();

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
        let mut quote = parse_openrouter_402_quote(
            &headers,
            &bytes,
            idempotency_key,
            body_json,
            credit_amount_usd,
            credit_micro_usd,
            first_request_at,
        )?;
        quote.review = Some(quote.review_token(management_key, wallets, session)?);
        return Ok(quote);
    }
    Err(extract_openrouter_error(status, &bytes))
}

#[derive(Debug, Clone)]
pub enum OpenRouterSubmitOutcome {
    Accepted(Box<OpenRouterPurchaseApiData>),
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
            Ok(data) => OpenRouterSubmitOutcome::Accepted(Box::new(data)),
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
    Recovered(Box<OpenRouterPurchaseApiData>),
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
            Ok(data) => OpenRouterRecoverOutcome::Recovered(Box::new(data)),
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

fn token_matches_symbol_or_contract(raw: &str, expected: OpenRouterTempoToken) -> bool {
    let clean = raw.trim();
    if let Some(tok) = OpenRouterTempoToken::from_contract(clean) {
        return tok == expected;
    }
    match expected {
        OpenRouterTempoToken::Ousd => clean.eq_ignore_ascii_case("ousd"),
        OpenRouterTempoToken::Usdce => {
            clean.eq_ignore_ascii_case("usdc.e") || clean.eq_ignore_ascii_case("usdce")
        }
    }
}

fn payer_matches_record(raw: &str, expected_payer: &str, expected_chain_id: u64) -> bool {
    let clean = raw.trim();
    if let Some(rest) = clean.strip_prefix("did:pkh:eip155:")
        && let Some((chain_part, addr_part)) = rest.split_once(':')
    {
        return chain_part.parse::<u64>().ok() == Some(expected_chain_id)
            && addr_part.eq_ignore_ascii_case(expected_payer);
    }
    clean.eq_ignore_ascii_case(expected_payer)
}

fn network_matches_chain(raw: &str, expected_chain_id: u64) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    if let Some(cid) = low.strip_prefix("eip155:") {
        return cid.parse::<u64>().ok() == Some(expected_chain_id);
    }
    if let Ok(cid) = low.parse::<u64>() {
        return cid == expected_chain_id;
    }
    expected_chain_id == OPENROUTER_TEMPO_CHAIN_ID
        && matches!(low.as_str(), "tempo" | "tempo-mainnet")
}

/// Verifies returned purchase ID and EVERY supplied financial/identity field against stored
/// original purchase facts before mutating a record. Any mismatch stops processing.
pub fn validate_api_data_against_record(
    rec: &OpenRouterPurchaseRecord,
    data: &OpenRouterPurchaseApiData,
) -> Result<(), String> {
    let valid_id = validate_openrouter_purchase_id(&data.purchase_id)?;
    let reject = |ok: bool, msg: &str| if ok { Ok(()) } else { Err(msg.to_owned()) };

    reject(
        rec.purchase_id.as_deref().is_none_or(|id| id == valid_id),
        "OpenRouter returned a different purchase ID than this saved purchase.",
    )?;
    if let Some(ref loc) = data.location {
        let (loc_id, _) = resolve_openrouter_location(loc)?;
        reject(
            loc_id == valid_id,
            "OpenRouter Location header pointed to a different purchase ID.",
        )?;
        reject(
            rec.location.as_deref().is_none_or(|prev| prev == loc),
            "OpenRouter Location header conflicted with this saved purchase.",
        )?;
    }
    reject(
        data.idempotency_key
            .as_deref()
            .is_none_or(|k| k.trim() == rec.idempotency_key),
        "OpenRouter returned a different Idempotency-Key than this saved purchase.",
    )?;
    reject(
        rec.credit_micro_usd.checked_add(rec.fee_micro_usd) == Some(rec.total_micro_usd),
        "Saved purchase totals are internally inconsistent.",
    )?;
    for (supplied, expected, label) in [
        (
            &data.credit_amount_usd,
            rec.credit_micro_usd,
            "credit amount",
        ),
        (&data.platform_fee_usd, rec.fee_micro_usd, "platform fee"),
        (&data.total_charged_usd, rec.total_micro_usd, "total charge"),
    ] {
        if let Some(raw) = supplied
            && parse_usd_string_to_micro(raw) != Some(expected)
        {
            return Err(format!(
                "OpenRouter returned a {label} that did not match this saved purchase."
            ));
        }
    }
    reject(
        data.payment_method
            .as_deref()
            .is_none_or(|m| m.trim().eq_ignore_ascii_case("tempo")),
        "OpenRouter returned a non-Tempo payment method for this purchase.",
    )?;
    reject(
        data.token_contract
            .as_deref()
            .is_none_or(|c| c.trim().eq_ignore_ascii_case(rec.token.contract())),
        "OpenRouter returned a different Tempo token contract.",
    )?;
    reject(
        data.token
            .as_deref()
            .is_none_or(|t| token_matches_symbol_or_contract(t, rec.token)),
        "OpenRouter returned a different Tempo token than this saved purchase.",
    )?;
    reject(
        data.currency.as_deref().is_none_or(|cur| {
            cur.trim().eq_ignore_ascii_case("usd")
                || token_matches_symbol_or_contract(cur, rec.token)
        }),
        "OpenRouter returned a different currency than this saved purchase.",
    )?;
    reject(
        data.chain_id.is_none_or(|cid| cid == rec.chain_id),
        "OpenRouter returned a different chain ID than this saved purchase.",
    )?;
    reject(
        data.network
            .as_deref()
            .is_none_or(|net| network_matches_chain(net, rec.chain_id)),
        "OpenRouter returned a different network than this saved purchase.",
    )?;
    reject(
        data.recipient
            .as_deref()
            .is_none_or(|r| r.trim().eq_ignore_ascii_case(&rec.recipient)),
        "OpenRouter returned a different deposit recipient than this saved purchase.",
    )?;
    reject(
        data.payer
            .as_deref()
            .is_none_or(|p| payer_matches_record(p, &rec.payer, rec.chain_id)),
        "OpenRouter returned a different payer address than this saved purchase.",
    )?;
    if let Some(ref tx) = data.tx_hash {
        reject(
            is_tx_hash_66(tx.trim()),
            "OpenRouter returned a malformed Tempo transaction hash.",
        )?;
        reject(
            rec.tx_hash
                .as_deref()
                .is_none_or(|prev| prev.eq_ignore_ascii_case(tx.trim())),
            "OpenRouter returned a different Tempo transaction hash than previously recorded.",
        )?;
    }
    let status = data.status.trim().to_ascii_lowercase();
    reject(
        matches!(
            status.as_str(),
            "credited"
                | "processing"
                | "awaiting_payment"
                | "accepted"
                | "pending"
                | "failed"
                | "expired"
                | "canceled"
                | "cancelled"
        ),
        "OpenRouter returned an unrecognized purchase status.",
    )?;
    reject(
        !rec.is_definitive_non_payment(),
        "OpenRouter returned purchase status for a locally aborted unpaid record.",
    )?;
    reject(
        !(rec.phase == OpenRouterPurchasePhase::Credited && status != "credited"),
        "OpenRouter reported a non-credited status for an already credited purchase.",
    )?;
    Ok(())
}

fn mark_record_conflict(rec: &mut OpenRouterPurchaseRecord, reason: String, now: DateTime<Utc>) {
    rec.evidence_conflict = true;
    rec.phase = OpenRouterPurchasePhase::NeedsSupport;
    rec.failure_reason = Some(reason.clone());
    rec.status_message =
        format!("Stopped processing: {reason} Do not pay again — contact OpenRouter Support.");
    rec.next_retry_at = None;
    rec.updated_at = now;
}

/// Applies an OpenRouter API purchase status update to a journal record after verifying all
/// supplied financial fields, tracking debit vs fulfillment independently, and enforcing
/// escalation thresholds (2m with visible tx / 10m awaiting payment / 30m processing).
pub fn apply_poll_data_to_record(
    rec: &mut OpenRouterPurchaseRecord,
    data: &OpenRouterPurchaseApiData,
    now: DateTime<Utc>,
) {
    if rec.evidence_conflict {
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.next_retry_at = None;
        return;
    }
    if let Err(conflict) = validate_api_data_against_record(rec, data) {
        mark_record_conflict(rec, conflict, now);
        return;
    }
    rec.purchase_id = Some(data.purchase_id.clone());
    if data.location.is_some() {
        rec.location = data.location.clone();
    }
    if let Some(ref tx) = data.tx_hash {
        rec.tx_hash = Some(tx.trim().to_owned());
    }
    if let Some(ref reason) = data.failure_reason {
        rec.failure_reason = Some(reason.clone());
    }
    rec.next_retry_at = None;
    rec.updated_at = now;

    let anchor = rec.submitted_at.unwrap_or(rec.created_at);
    let elapsed_secs = now.signed_duration_since(anchor).num_seconds().max(0);
    match data.status.trim().to_ascii_lowercase().as_str() {
        "credited" => {
            rec.debit_state = OpenRouterDebitState::Confirmed;
            rec.debit_confirmed_at.get_or_insert(now);
            rec.fulfillment_state = OpenRouterFulfillmentState::Credited;
            rec.credited_at.get_or_insert(now);
            rec.phase = OpenRouterPurchasePhase::Credited;
            rec.status_message = format!(
                "{} added to your OpenRouter account (paid {} {}).",
                format_micro_usd(rec.credit_micro_usd),
                format_micro_usd(rec.total_micro_usd).trim_start_matches('$'),
                rec.token.symbol()
            );
        }
        "processing" => {
            if !rec.is_debit_confirmed() {
                rec.debit_state = OpenRouterDebitState::Unconfirmed;
            }
            rec.fulfillment_state = OpenRouterFulfillmentState::WaitingForCredits;
            if elapsed_secs >= OPENROUTER_PROCESSING_SUPPORT_SECS {
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message =
                    "Still processing after 30 minutes. Contact OpenRouter before paying again."
                        .into();
            } else {
                rec.phase = OpenRouterPurchasePhase::Processing;
                rec.status_message = if rec.is_debit_confirmed() {
                    "Paid · waiting for credits".into()
                } else {
                    "OpenRouter is processing your request. Transfer unconfirmed.".into()
                };
            }
        }
        "failed" | "expired" | "canceled" | "cancelled" => {
            // Neither a missing tx hash nor an unconfirmed tx hash proves non-payment or confirmed
            // settlement after dispatch; keep NeedsSupport and never auto-release an uncertain hold.
            rec.fulfillment_state = OpenRouterFulfillmentState::NotDelivered;
            let why = rec
                .failure_reason
                .as_deref()
                .unwrap_or("Payment or credit delivery did not complete.");
            if rec.debit_state == OpenRouterDebitState::Confirmed {
                rec.debit_confirmed_at.get_or_insert(now);
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message = format!(
                    "Tempo transfer was confirmed, but OpenRouter reported credit delivery failed \
                     ({why}). Do not pay again — contact OpenRouter Support with the Purchase ID \
                     and Tempo tx hash."
                );
            } else {
                rec.debit_state = OpenRouterDebitState::Unconfirmed;
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message = if rec.tx_hash.is_some() {
                    format!(
                        "{why} A Tempo transaction hash was recorded, so transfer outcome is \
                         unconfirmed — do not pay again until you verify your Tempo wallet or \
                         contact OpenRouter Support with the Purchase ID and tx hash."
                    )
                } else {
                    format!(
                        "{why} Transfer outcome is unconfirmed — do not pay again until you \
                         verify your Tempo wallet or contact OpenRouter Support."
                    )
                };
            }
        }
        _ => {
            // "awaiting_payment" | "accepted" | "pending": accepted is distinct from credited.
            if rec.debit_state == OpenRouterDebitState::Unknown {
                rec.debit_state = OpenRouterDebitState::Unconfirmed;
            }
            rec.fulfillment_state = OpenRouterFulfillmentState::Accepted;
            let threshold = if rec.tx_hash.is_some() || rec.is_debit_confirmed() {
                OPENROUTER_VISIBLE_TX_AWAITING_SUPPORT_SECS
            } else {
                OPENROUTER_AWAITING_SUPPORT_SECS
            };
            if elapsed_secs >= threshold {
                rec.phase = OpenRouterPurchasePhase::NeedsSupport;
                rec.status_message = if rec.tx_hash.is_some() {
                    "A Tempo transfer is already recorded, but OpenRouter still reports awaiting \
                     payment. Do not pay again — contact OpenRouter Support with the Purchase ID \
                     and Tempo tx hash."
                        .into()
                } else {
                    "Still awaiting payment after 10 minutes. Do not pay again — check your Tempo \
                     wallet and contact OpenRouter Support with the Purchase ID."
                        .into()
                };
            } else {
                rec.phase = OpenRouterPurchasePhase::AwaitingPayment;
                rec.status_message =
                    "Accepted by OpenRouter; waiting for Tempo transfer confirmation…".into();
            }
        }
    }
}

/// Applies an HTTP 503 deferred-poll Purchase ID recovery result after verifying ID/location
/// consistency and without downgrading an already confirmed debit.
pub fn apply_deferred_poll_to_record(
    rec: &mut OpenRouterPurchaseRecord,
    purchase_id: String,
    location: String,
    message: String,
    now: DateTime<Utc>,
) {
    if rec.evidence_conflict {
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.next_retry_at = None;
        return;
    }
    let valid_id = match validate_openrouter_purchase_id(&purchase_id) {
        Ok(id) => id.to_owned(),
        Err(err) => {
            mark_record_conflict(rec, err, now);
            return;
        }
    };
    if let Some(ref existing) = rec.purchase_id
        && existing != &valid_id
    {
        mark_record_conflict(
            rec,
            "OpenRouter returned a different purchase ID on HTTP 503.".into(),
            now,
        );
        return;
    }
    match resolve_openrouter_location(&location) {
        Ok((loc_id, _)) if loc_id == valid_id => {}
        _ => {
            mark_record_conflict(
                rec,
                "OpenRouter HTTP 503 Location header did not match the purchase ID.".into(),
                now,
            );
            return;
        }
    }
    rec.purchase_id = Some(valid_id);
    rec.location = Some(location);
    rec.next_retry_at = None;
    rec.updated_at = now;
    if rec.is_debit_confirmed() {
        return;
    }
    if rec.debit_state == OpenRouterDebitState::Unknown {
        rec.debit_state = OpenRouterDebitState::Unconfirmed;
    }
    rec.fulfillment_state = OpenRouterFulfillmentState::Accepted;
    let anchor = rec.submitted_at.unwrap_or(rec.created_at);
    let elapsed_secs = now.signed_duration_since(anchor).num_seconds().max(0);
    let threshold = if rec.tx_hash.is_some() {
        OPENROUTER_VISIBLE_TX_AWAITING_SUPPORT_SECS
    } else {
        OPENROUTER_AWAITING_SUPPORT_SECS
    };
    if elapsed_secs >= threshold {
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.status_message = "Recovered Purchase ID, but payment is still unconfirmed past the \
             wait threshold. Do not pay again — contact OpenRouter Support."
            .into();
    } else {
        rec.phase = OpenRouterPurchasePhase::AwaitingPayment;
        rec.status_message = message;
    }
}

/// Applies an HTTP 402 response during unpaid no-ID recovery (NEVER pays the returned challenge).
/// Sets a ~1-minute retry guidance, escalates immediately if a transfer is already visible or
/// debit was confirmed, and escalates after ~10 minutes of repeated 402 responses.
pub fn apply_recovery_402_to_record(rec: &mut OpenRouterPurchaseRecord, now: DateTime<Utc>) {
    if rec.evidence_conflict {
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.next_retry_at = None;
        return;
    }
    if rec.is_debit_confirmed() {
        mark_record_conflict(
            rec,
            "OpenRouter returned HTTP 402 for a purchase whose debit was already confirmed.".into(),
            now,
        );
        return;
    }
    rec.recovery_402_count = rec.recovery_402_count.saturating_add(1);
    rec.updated_at = now;
    if rec.debit_state == OpenRouterDebitState::Unknown {
        rec.debit_state = OpenRouterDebitState::Unconfirmed;
    }
    if rec.tx_hash.is_some() {
        rec.next_retry_at = None;
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.status_message =
            "A Tempo transfer is already recorded, but OpenRouter did not recognize this \
             Idempotency-Key (HTTP 402). Do not pay again — contact OpenRouter Support with the \
             Idempotency-Key and Tempo tx hash."
                .into();
        return;
    }
    let anchor = rec.submitted_at.unwrap_or(rec.created_at);
    let elapsed = now.signed_duration_since(anchor).num_seconds().max(0);
    if elapsed >= OPENROUTER_AWAITING_SUPPORT_SECS {
        rec.next_retry_at = None;
        rec.phase = OpenRouterPurchasePhase::NeedsSupport;
        rec.status_message =
            "OpenRouter still has not seen a transfer after 10 minutes (HTTP 402). Do not pay \
             again — check your Tempo wallet and contact OpenRouter Support with the \
             Idempotency-Key."
                .into();
    } else {
        rec.next_retry_at =
            Some(now + ChronoDuration::seconds(OPENROUTER_RECOVERY_402_WAIT_SECS as i64));
        rec.phase = OpenRouterPurchasePhase::PossiblySent;
        rec.status_message =
            "OpenRouter has not seen a Tempo transfer for this Idempotency-Key yet. Wait about 1 \
             minute before checking again — do not pay again."
                .into();
    }
}
