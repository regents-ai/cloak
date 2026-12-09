//! Full Orbio Suite integration for Regents Cloak (OAuth 2.1 PKCE + Incognito Attested Private
//! Text + Standard Cloud Model Gateway + Hosted Tools + Managed Agent Infrastructure).
//!
//! Security & privacy invariants verified in `formal/models/OrbioOAuthAndPrivateText.tla`:
//! - Strictly `SecurityProfile::PrivateCloud` ("Cloud allowed") only; zero network calls under
//!   `LocalOnly` or `AnonCloud`.
//! - Single serialized rotating refresh authority in [`oauth::OrbioOAuthManager`]; atomic persist
//!   before release; lost responses enter `RefreshUncertain` instead of replaying old refresh tokens.
//! - Zero OAuth tokens in the Incognito Node worker, renderers, logs, or CLI arguments; all HTTP
//!   (including transitive `@phala/dcap-qvl` collateral) is brokered by [`broker::OrbioNetworkBroker`]
//!   which injects Bearer strictly on `https://api.orbio.so` and strips auth headers on collateral.
//! - Strict separation between attested `orbio_incognito` (single text prompt, buffered verified
//!   release, `keyCustodyAppraised: false`) and standard `orbio_gateway` (zero silent downgrade).

pub mod broker;
pub mod infra;
pub mod oauth;
pub mod policy;
pub mod service;
pub mod tools;
pub mod worker;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    storage::StorageError,
    task_grant::{CostStatus, GrantCaller},
};

/// Official registered Regents Cloak public native OAuth client ID (PKCE S256, no client secret).
pub const DEFAULT_ORBIO_CLIENT_ID: &str = "orbio_app_5lT7ZcfV-CrUUIpb8hw2-w";
pub const ORBIO_ISSUER: &str = "https://www.orbio.so";
pub const ORBIO_API_ORIGIN: &str = "https://api.orbio.so";
pub const ORBIO_API_V1_BASE: &str = "https://api.orbio.so/api/v1";
pub const ORBIO_ANTHROPIC_BASE: &str = "https://api.orbio.so/api";
pub const ORBIO_LOOPBACK_CALLBACK_PORT: u16 = 17659;
pub const ORBIO_LOOPBACK_REDIRECT_URI: &str = "http://localhost:17659/oauth/orbio/callback";
pub const ORBIO_MAC_REDIRECT_URI: &str = "cloak://oauth/orbio/callback";
pub const ORBIO_MAC_DEV_REDIRECT_URI: &str = "cloak-dev://oauth/orbio/callback";
pub const ORBIO_ALLOWED_REDIRECT_URIS: &[&str] = &[
    ORBIO_MAC_REDIRECT_URI,
    ORBIO_MAC_DEV_REDIRECT_URI,
    ORBIO_LOOPBACK_REDIRECT_URI,
];

pub const ORBIO_INCOGNITO_PACKAGE_VERSION: &str = "0.1.0-alpha.9";
pub const ORBIO_INCOGNITO_TARBALL_SHA512: &str =
    "sha512-n+vuayFbsbNEbYy5iY2QlfjGhQdzY/40WTFRQOy4/Wg6Laixz3VZyGs1s61+Jpo2X8SiSKEpFa3nTy3LAcFrlw==";
pub const AMBIGUOUS_CHARGE_NOTICE: &str = "Answer unavailable. Charge status pending.";

pub const DEFAULT_ORBIO_SCOPES: &[&str] = &["balance", "inference"];
pub const ORBIO_SCOPE_TOOLS: &str = "tools";
pub const ORBIO_SCOPE_SOCIAL: &str = "social";
pub const ORBIO_SCOPE_INFRA: &str = "infra";

/// Current live default models on `https://api.orbio.so/api/v1/incognito/models`.
pub const DEFAULT_ORBIO_PHALA_MODEL: &str = "deepseek/deepseek-v3.2";
pub const DEFAULT_ORBIO_NEAR_MODEL: &str = "deepseek-ai/DeepSeek-V4.1-Flash-1017";
pub const DEFAULT_ORBIO_PRIVATE_MODEL: &str = "orbio/deepseek-v4.1-flash-uncensored";

/// Formats a micro-USD / micro-CREDIT ceiling as Orbio's required 6-decimal CREDIT string
/// (e.g., `5_500` -> `"0.005500"`, `250_000` -> `"0.250000"`).
pub fn format_micro_usd_credit(micro_usd: u64) -> String {
    format!("{}.{:06}", micro_usd / 1_000_000, micro_usd % 1_000_000)
}

/// Parses a decimal USD/CREDIT number or string (e.g., `"0.005500"` or `0.0055`) into micro-USD.
pub fn parse_credit_to_micro_usd(val: &Value) -> Option<u64> {
    let f = val
        .as_f64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if !f.is_finite() || f < 0.0 {
        return None;
    }
    Some((f * 1_000_000.0).round() as u64)
}

/// Extracts an upstream-reported actual cost in micro-USD from a JSON tool/infra/completion payload.
pub fn extract_reported_cost_micro_usd(v: &Value) -> Option<u64> {
    for ptr in [
        "/cost_micro_usd",
        "/charged_micro_usd",
        "/billing/cost_micro_usd",
        "/meta/cost_micro_usd",
        "/result/cost_micro_usd",
    ] {
        if let Some(n) = v.pointer(ptr).and_then(Value::as_u64) {
            return Some(n);
        }
    }
    for ptr in [
        "/cost_usd",
        "/charged_credits",
        "/charge_usd",
        "/cost",
        "/billing/cost",
        "/billing/charged_credits",
        "/billing/cost_usd",
        "/usage/cost",
        "/usage/cost_usd",
        "/meta/cost",
        "/meta/charged_credits",
        "/result/cost_usd",
        "/result/charged_credits",
    ] {
        if let Some(val) = v.pointer(ptr)
            && let Some(micro) = parse_credit_to_micro_usd(val)
        {
            return Some(micro);
        }
    }
    None
}

/// Formats an Incognito model ID for OpenAI-compatible Door routing without double-prefixing
/// native `phala/*` model IDs (e.g. `phala/deepseek-v4.1-flash-1017-uncensored` stays as-is,
/// while `phala` + `deepseek/deepseek-v3.2` becomes `phala/deepseek/deepseek-v3.2`).
pub fn qualified_incognito_model_id(provider: OrbioServingProvider, model_id: &str) -> String {
    let trimmed = model_id.trim();
    let prefix = format!("{}/", provider.as_str());
    if trimmed.to_ascii_lowercase().starts_with(&prefix) {
        trimmed.to_string()
    } else {
        format!("{prefix}{trimmed}")
    }
}

/// Splits a Door-routed Incognito model identifier into `(provider, upstream_model_id)`.
/// Preserves native single-slash `phala/<model>` IDs while stripping routing prefixes like
/// `phala/deepseek/deepseek-v3.2`, `near/deepseek-ai/DeepSeek-V4.1-Flash-1017`, or
/// `orbio-private/orbio/deepseek-v4.1-flash-uncensored`.
pub fn split_incognito_model_id(raw: &str) -> (OrbioServingProvider, String) {
    let trimmed = raw.trim();
    if let Some((prefix, rest)) = trimmed.split_once('/')
        && let Some(prov) = OrbioServingProvider::parse(prefix)
        && !rest.trim().is_empty()
    {
        let rest_trimmed = rest.trim();
        if rest_trimmed.contains('/') {
            return (prov, rest_trimmed.to_string());
        }
        return (prov, trimmed.to_string());
    }
    if trimmed.to_ascii_lowercase().starts_with("orbio/") {
        return (OrbioServingProvider::OrbioPrivate, trimmed.to_string());
    }
    (OrbioServingProvider::Phala, trimmed.to_string())
}

/// Abstraction over a synchronized `SpendLedger` so callers (DoorState, FFI, Tauri, tests)
/// never hold a mutex across `.await` and never spin up conflicting file-backed ledgers.
pub trait OrbioSpendSink: Send + Sync {
    fn authorize(
        &self,
        quote: &crate::spend_guard::SpendQuote,
        policy: &crate::spend_guard::SpendPolicy,
        now: DateTime<Utc>,
    ) -> crate::spend_guard::SpendDecision;
    fn release(&self, reservation_id: Uuid, failed: bool);
    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<crate::spend_guard::SpendCostSource>);
    fn settle(
        &self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        source: crate::spend_guard::SpendCostSource,
        tx_hash: Option<String>,
    );
}

impl OrbioSpendSink for std::sync::Mutex<crate::spend_guard::SpendLedger> {
    fn authorize(
        &self,
        quote: &crate::spend_guard::SpendQuote,
        policy: &crate::spend_guard::SpendPolicy,
        now: DateTime<Utc>,
    ) -> crate::spend_guard::SpendDecision {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorize(quote, policy, None, None, None, now)
    }
    fn release(&self, reservation_id: Uuid, failed: bool) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .release(reservation_id, failed);
    }
    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<crate::spend_guard::SpendCostSource>) {
        let mut g = self.lock().unwrap_or_else(|e| e.into_inner());
        match source {
            Some(s) => g.mark_ambiguous_with_source(reservation_id, s),
            None => g.mark_ambiguous(reservation_id),
        }
    }
    fn settle(
        &self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        source: crate::spend_guard::SpendCostSource,
        tx_hash: Option<String>,
    ) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(source), None, None);
    }
}

/// No-op sink for paths (such as `cloak-door` `CompositeUpstreamAdapter`) where `DoorState`
/// already owns the outer `SpendLedger` reservation and settlement for the HTTP turn.
pub struct NoopOrbioSpendSink;

impl OrbioSpendSink for NoopOrbioSpendSink {
    fn authorize(
        &self,
        _quote: &crate::spend_guard::SpendQuote,
        _policy: &crate::spend_guard::SpendPolicy,
        _now: DateTime<Utc>,
    ) -> crate::spend_guard::SpendDecision {
        crate::spend_guard::SpendDecision::Approved {
            reservation_id: Uuid::new_v4(),
        }
    }
    fn release(&self, _reservation_id: Uuid, _failed: bool) {}
    fn mark_ambiguous(&self, _reservation_id: Uuid, _source: Option<crate::spend_guard::SpendCostSource>) {}
    fn settle(
        &self,
        _reservation_id: Uuid,
        _actual_micro_usd: u64,
        _source: crate::spend_guard::SpendCostSource,
        _tx_hash: Option<String>,
    ) {
    }
}

#[derive(Debug, Error)]
pub enum OrbioError {
    #[error("{0}")]
    ProfileBlocked(String),
    #[error("Orbio account is not connected. Connect in Cloud AI -> Orbio first.")]
    NotConnected,
    #[error("Orbio OAuth session refresh outcome was uncertain ({0}). Reconnect your Orbio account to recover without replaying rotated credentials.")]
    RefreshUncertain(String),
    #[error("Orbio OAuth failed: {0}")]
    OAuthFailed(String),
    #[error("Orbio Incognito does not support {0}. Use Orbio Gateway (Standard Cloud) explicitly if you need this capability.")]
    CapabilityUnsupported(String),
    #[error("Orbio network broker blocked request: {0}")]
    BrokerBlocked(String),
    #[error("Tor transport is required for this Orbio request, but no verified Tor SOCKS5 proxy is configured ({0}).")]
    TorNotQualified(String),
    #[error("Orbio Incognito evidence verification failed: {0}")]
    VerificationFailed(String),
    #[error("Orbio Incognito trust policy is outdated or unrecognized: {0}")]
    TrustPolicyOutdated(String),
    #[error("{notice} ({detail})")]
    ChargeStatusPending { notice: String, detail: String, operation_id: Uuid },
    #[error("Orbio OAuth scope '{0}' is not granted. Upgrade scopes in Cloud AI -> Orbio first.")]
    ScopeRequired(String),
    #[error("Explicit user consent required before executing this Orbio action: {0}")]
    ConsentRequired(String),
    #[error("Blocked by Cloak Spend Guardrails: {0}")]
    BudgetRejected(String),
    #[error("Orbio Incognito worker is unavailable: {0}")]
    WorkerUnavailable(String),
    #[error("Orbio API returned HTTP {status}: {message}")]
    UpstreamError { status: u16, code: String, message: String, retryable: bool },
    #[error("Secret storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl OrbioError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ProfileBlocked(_) => "security_profile_blocked",
            Self::NotConnected => "orbio_not_connected",
            Self::RefreshUncertain(_) => "orbio_refresh_uncertain",
            Self::OAuthFailed(_) => "orbio_oauth_failed",
            Self::CapabilityUnsupported(_) => "capability_unsupported",
            Self::BrokerBlocked(_) => "orbio_broker_blocked",
            Self::TorNotQualified(_) => "orbio_tor_not_qualified",
            Self::VerificationFailed(_) => "orbio_verification_failed",
            Self::TrustPolicyOutdated(_) => "orbio_trust_policy_outdated",
            Self::ChargeStatusPending { .. } => "orbio_charge_status_pending",
            Self::ScopeRequired(_) => "orbio_scope_required",
            Self::ConsentRequired(_) => "orbio_consent_required",
            Self::BudgetRejected(_) => "budget_limit_exceeded",
            Self::WorkerUnavailable(_) => "orbio_worker_unavailable",
            Self::UpstreamError { .. } => "orbio_upstream_error",
            Self::Storage(_) => "orbio_storage_error",
            Self::Io(_) => "orbio_io_error",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::ProfileBlocked(_) | Self::BrokerBlocked(_) | Self::ScopeRequired(_) | Self::ConsentRequired(_) => 403,
            Self::NotConnected | Self::RefreshUncertain(_) | Self::OAuthFailed(_) => 401,
            Self::CapabilityUnsupported(_) => 422,
            Self::BudgetRejected(_) => 402,
            Self::TorNotQualified(_) | Self::WorkerUnavailable(_) | Self::TrustPolicyOutdated(_) => 503,
            Self::VerificationFailed(_) | Self::ChargeStatusPending { .. } => 502,
            Self::UpstreamError { status, .. } => *status,
            Self::Storage(_) | Self::Io(_) => 500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioConnectionState {
    Disconnected,
    Connected,
    SuspendedByProfile,
    RefreshUncertain,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioAccountKeyInfo {
    pub balance_usd: Option<f64>,
    pub usage_usd: Option<f64>,
    pub limit_usd: Option<f64>,
    pub app_fee_bps: Option<u32>,
    pub label: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioConnectionStatus {
    pub state: OrbioConnectionState,
    pub allowed_in_current_profile: bool,
    pub profile_notice: Option<String>,
    pub client_id: String,
    #[serde(default)]
    pub granted_scopes: Vec<String>,
    pub expires_at_unix: Option<i64>,
    pub key_info: Option<OrbioAccountKeyInfo>,
    pub uncertain_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioPendingOAuth {
    pub state: String,
    pub redirect_uri: String,
    pub auth_url: String,
    pub requested_scopes: Vec<String>,
    pub expires_at_unix: i64,
    #[serde(skip_serializing)]
    pub(crate) pkce_verifier: Zeroizing<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OrbioServingProvider {
    Phala,
    Near,
    OrbioPrivate,
}

impl OrbioServingProvider {
    pub const ALL: [Self; 3] = [Self::Phala, Self::Near, Self::OrbioPrivate];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Phala => "phala",
            Self::Near => "near",
            Self::OrbioPrivate => "orbio-private",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "phala" => Some(Self::Phala),
            "near" => Some(Self::Near),
            "orbio-private" | "orbio_private" | "orbioprivate" => Some(Self::OrbioPrivate),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Phala => "Phala (Attested Gateway)",
            Self::Near => "NEAR (Model Enclave)",
            Self::OrbioPrivate => "Orbio-Private (Pinned Enclave)",
        }
    }

    pub const fn protocol_label(self) -> &'static str {
        match self {
            Self::Phala => "Phala E2EE v2 (Gateway Attested)",
            Self::Near => "NEAR E2EE v3 (TDX + NVIDIA GPU)",
            Self::OrbioPrivate => "Orbio-Private E2EE v3 (Compose-Pinned)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioEvidenceScope {
    pub provider: OrbioServingProvider,
    pub software_trust: String,
    pub key_source: String,
    pub upstream_evidence: String,
    pub compose_pinned: bool,
    /// Upstream `@orbiodotso/incognito` reports `false` across all 3 providers; Cloak preserves this honestly.
    pub key_custody_appraised: bool,
    pub honesty_note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioVerificationOutcome {
    EvidenceVerified,
    VerificationFailed,
    TrustPolicyOutdated,
    UnverifiedOutcomeUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioVerificationReceipt {
    pub operation_id: Uuid,
    pub receipt_id: Option<String>,
    pub serving_provider: OrbioServingProvider,
    pub model: String,
    pub protocol: String,
    pub outcome: OrbioVerificationOutcome,
    pub scope: OrbioEvidenceScope,
    #[serde(default)]
    pub attestation_checks: Vec<String>,
    #[serde(default)]
    pub receipt_checks: Vec<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cost_status: CostStatus,
    pub charge_notice: Option<String>,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioPrivateModel {
    pub provider: OrbioServingProvider,
    pub id: String,
    pub name: String,
    pub context_length: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_usd_per_mtok: Option<f64>,
    pub output_usd_per_mtok: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioGatewayModel {
    pub id: String,
    pub name: String,
    pub context_length: Option<u64>,
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub input_usd_per_mtok: Option<f64>,
    pub output_usd_per_mtok: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioProgressStage {
    Evidence,
    Sealing,
    Enclave,
    Verifying,
    Verified,
    OutcomeUnknown,
}

impl OrbioProgressStage {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "evidence" => Some(Self::Evidence),
            "sealing" => Some(Self::Sealing),
            "enclave" => Some(Self::Enclave),
            "verifying" => Some(Self::Verifying),
            "verified" => Some(Self::Verified),
            "outcome_unknown" | "outcomeunknown" => Some(Self::OutcomeUnknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioPrivateTextRequest {
    pub provider: OrbioServingProvider,
    pub model: String,
    pub prompt: String,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub via_tor: bool,
    #[serde(default)]
    pub estimated_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub operation_id: Option<Uuid>,
    #[serde(default)]
    pub grant_id: Option<Uuid>,
    #[serde(default = "default_grant_caller")]
    pub caller: GrantCaller,
}

fn default_grant_caller() -> GrantCaller { GrantCaller::NativeChat }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioPrivateTextResult {
    pub operation_id: Uuid,
    pub provider: OrbioServingProvider,
    pub model: String,
    pub text: String,
    pub reasoning: Option<String>,
    pub receipt: OrbioVerificationReceipt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioToolSpec {
    pub name: String,
    pub description: String,
    pub category: String,
    pub requires_social_scope: bool,
    pub requires_publish_consent: bool,
    pub estimated_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub input_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioToolCallRequest {
    pub tool_name: String,
    #[serde(default)]
    pub arguments: Value,
    #[serde(default)]
    pub publish_confirmed: bool,
    #[serde(default)]
    pub max_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioToolCallResult {
    pub operation_id: Uuid,
    pub tool_name: String,
    pub result: Value,
    pub cost_status: CostStatus,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioInfraToolSpec {
    pub name: String,
    pub description: String,
    pub mutates_remote_state: bool,
    pub requires_expiry_consent: bool,
    #[serde(default)]
    pub input_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioInfraCallRequest {
    pub tool_name: String,
    #[serde(default)]
    pub arguments: Value,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub max_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub expiry_deletion_accepted: bool,
    #[serde(default)]
    pub non_abortable_accepted: bool,
    #[serde(default)]
    pub via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioInfraCallResult {
    pub operation_id: Uuid,
    pub tool_name: String,
    pub idempotency_key: String,
    pub result: Value,
    pub cost_status: CostStatus,
    pub charge_notice: Option<String>,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioSuiteStatus {
    pub connection: OrbioConnectionStatus,
    pub incognito_worker_ready: bool,
    pub incognito_worker_detail: String,
    pub tor_qualified: bool,
    #[serde(default)]
    pub recent_receipts: Vec<OrbioVerificationReceipt>,
    pub unresolved_operations: usize,
}
