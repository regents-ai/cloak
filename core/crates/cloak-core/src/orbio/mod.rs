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

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    integration_kit::checked_micro_usd_from_f64,
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote},
    storage::StorageError,
    task_grant::{CostStatus, GrantCaller, OperationJournal, OperationState},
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
    ORBIO_MAC_REDIRECT_URI, ORBIO_MAC_DEV_REDIRECT_URI, ORBIO_LOOPBACK_REDIRECT_URI,
];

pub const ORBIO_INCOGNITO_PACKAGE_VERSION: &str = "0.1.0-alpha.9";
pub const ORBIO_INCOGNITO_TARBALL_SHA512: &str =
    "sha512-n+vuayFbsbNEbYy5iY2QlfjGhQdzY/40WTFRQOy4/Wg6Laixz3VZyGs1s61+Jpo2X8SiSKEpFa3nTy3LAcFrlw==";
pub const AMBIGUOUS_CHARGE_NOTICE: &str = "Answer unavailable. Charge status pending.";

pub const DEFAULT_ORBIO_SCOPES: &[&str] = &["balance", "inference"];
pub const ORBIO_SCOPE_TOOLS: &str = "tools";
pub const ORBIO_SCOPE_SOCIAL: &str = "social";
pub const ORBIO_SCOPE_INFRA: &str = "infra";
pub const DEFAULT_ORBIO_PHALA_MODEL: &str = "deepseek/deepseek-v3.2";

pub use crate::spend_guard::{NoopSpendSink as NoopOrbioSpendSink, SpendSink as OrbioSpendSink};

/// Formats a micro-USD / micro-CREDIT ceiling as Orbio's required 6-decimal CREDIT string.
pub fn format_micro_usd_credit(micro_usd: u64) -> String {
    format!("{}.{:06}", micro_usd / 1_000_000, micro_usd % 1_000_000)
}

/// Parses a decimal USD/CREDIT number or string (e.g., `"0.005500"` or `0.0055`) into micro-USD.
pub fn parse_credit_to_micro_usd(val: &Value) -> Option<u64> {
    let f = val.as_f64().or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    checked_micro_usd_from_f64(f)
}

/// Extracts an upstream-reported actual cost in micro-USD from a JSON tool/infra/completion payload.
pub fn extract_reported_cost_micro_usd(v: &Value) -> Option<u64> {
    const MICRO_PTRS: &[&str] = &[
        "/cost_micro_usd", "/charged_micro_usd", "/billing/cost_micro_usd",
        "/meta/cost_micro_usd", "/result/cost_micro_usd",
    ];
    const USD_PTRS: &[&str] = &[
        "/cost_usd", "/charged_credits", "/charge_usd", "/cost", "/billing/cost",
        "/billing/charged_credits", "/billing/cost_usd", "/usage/cost", "/usage/cost_usd",
        "/meta/cost", "/meta/charged_credits", "/result/cost_usd", "/result/charged_credits",
    ];
    MICRO_PTRS.iter().find_map(|p| v.pointer(p).and_then(Value::as_u64))
        .or_else(|| USD_PTRS.iter().find_map(|p| v.pointer(p).and_then(parse_credit_to_micro_usd)))
}

/// Formats an Incognito model ID for OpenAI-compatible Door routing without double-prefixing.
pub fn qualified_incognito_model_id(provider: OrbioServingProvider, model_id: &str) -> String {
    let (trimmed, prefix) = (model_id.trim(), format!("{}/", provider.as_str()));
    if trimmed.to_ascii_lowercase().starts_with(&prefix) { trimmed.to_string() } else { format!("{prefix}{trimmed}") }
}

/// Splits a Door-routed Incognito model identifier into `(provider, upstream_model_id)`.
pub fn split_incognito_model_id(raw: &str) -> (OrbioServingProvider, String) {
    let trimmed = raw.trim();
    if let Some((prefix, rest)) = trimmed.split_once('/')
        && let Some(prov) = OrbioServingProvider::parse(prefix)
        && !rest.trim().is_empty()
    {
        let r = rest.trim();
        return (prov, if r.contains('/') { r } else { trimmed }.to_string());
    }
    let prov = if trimmed.to_ascii_lowercase().starts_with("orbio/") {
        OrbioServingProvider::OrbioPrivate
    } else {
        OrbioServingProvider::Phala
    };
    (prov, trimmed.to_string())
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
    #[error("Orbio request invalid: {0}")]
    InvalidRequest(String),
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
            Self::InvalidRequest(_) => "invalid_params",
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
            Self::InvalidRequest(_) => 400,
            Self::Storage(_) | Self::Io(_) => 500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioConnectionState { Disconnected, Connected, SuspendedByProfile, RefreshUncertain, Revoked }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioAccountKeyInfo {
    pub balance_usd: Option<f64>,
    pub usage_usd: Option<f64>,
    pub limit_usd: Option<f64>,
    pub app_fee_bps: Option<u32>,
    pub label: Option<String>,
    #[serde(default)] pub scopes: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioConnectionStatus {
    pub state: OrbioConnectionState,
    pub allowed_in_current_profile: bool,
    pub profile_notice: Option<String>,
    pub client_id: String,
    #[serde(default)] pub granted_scopes: Vec<String>,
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
    #[serde(skip_serializing)] pub(crate) pkce_verifier: Zeroizing<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OrbioServingProvider { Phala, Near, OrbioPrivate }

impl OrbioServingProvider {
    pub const ALL: [Self; 3] = [Self::Phala, Self::Near, Self::OrbioPrivate];

    const fn meta(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Phala => ("phala", "Phala (Attested Gateway)", "Phala E2EE v2 (Gateway Attested)"),
            Self::Near => ("near", "NEAR (Model Enclave)", "NEAR E2EE v3 (TDX + NVIDIA GPU)"),
            Self::OrbioPrivate => ("orbio-private", "Orbio-Private (Pinned Enclave)", "Orbio-Private E2EE v3 (Compose-Pinned)"),
        }
    }

    pub const fn as_str(self) -> &'static str { self.meta().0 }
    pub const fn display_name(self) -> &'static str { self.meta().1 }
    pub const fn protocol_label(self) -> &'static str { self.meta().2 }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "phala" => Some(Self::Phala),
            "near" => Some(Self::Near),
            "orbio-private" | "orbio_private" | "orbioprivate" => Some(Self::OrbioPrivate),
            _ => None,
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
    #[serde(default)] pub attestation_checks: Vec<String>,
    #[serde(default)] pub receipt_checks: Vec<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_usd_per_mtok: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_input_usd_per_mtok: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_output_usd_per_mtok: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub input_modalities: Vec<String>,
    #[serde(default)]
    pub output_modalities: Vec<String>,
    #[serde(default)]
    pub supported_parameters: Vec<String>,
    #[serde(default)]
    pub has_scheduled_overrides: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OrbioGatewayPricing {
    pub max_input_usd_per_mtok: Option<f64>,
    pub max_output_usd_per_mtok: Option<f64>,
    pub max_cache_read_usd_per_mtok: Option<f64>,
    pub base_input_usd_per_mtok: Option<f64>,
    pub base_output_usd_per_mtok: Option<f64>,
    pub has_scheduled_overrides: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbioProgressStage { Evidence, Sealing, Enclave, Verifying, Verified, OutcomeUnknown }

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
    #[serde(default)] pub max_tokens: Option<u32>,
    #[serde(default)] pub via_tor: bool,
    #[serde(default)] pub estimated_cost_micro_usd: Option<u64>,
    #[serde(default)] pub operation_id: Option<Uuid>,
    #[serde(default)] pub grant_id: Option<Uuid>,
    #[serde(default = "default_grant_caller")] pub caller: GrantCaller,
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
    #[serde(default)] pub input_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioToolCallRequest {
    pub tool_name: String,
    #[serde(default)] pub arguments: Value,
    #[serde(default)] pub publish_confirmed: bool,
    #[serde(default)] pub max_cost_micro_usd: Option<u64>,
    #[serde(default)] pub idempotency_key: Option<String>,
    #[serde(default)] pub via_tor: bool,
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
    #[serde(default)] pub input_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbioInfraCallRequest {
    pub tool_name: String,
    #[serde(default)] pub arguments: Value,
    #[serde(default)] pub idempotency_key: Option<String>,
    #[serde(default)] pub max_cost_micro_usd: Option<u64>,
    #[serde(default)] pub expiry_deletion_accepted: bool,
    #[serde(default)] pub non_abortable_accepted: bool,
    #[serde(default)] pub via_tor: bool,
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
    #[serde(default)] pub recent_receipts: Vec<OrbioVerificationReceipt>,
    pub unresolved_operations: usize,
}

pub(super) fn require_private_cloud(profile: SecurityProfile, feature: &str) -> Result<(), OrbioError> {
    if profile != SecurityProfile::PrivateCloud {
        return Err(OrbioError::ProfileBlocked(profile.refusal_message(feature)));
    }
    Ok(())
}

pub(super) fn resolve_orbio_max_cost(req_cap: Option<u64>, body_cap: Option<u64>, default: u64) -> u64 {
    req_cap.into_iter().chain(body_cap).max().unwrap_or(default)
}

pub(super) fn transition_orbio_journal(journal: &Mutex<OperationJournal>, op_id: Uuid, state: OperationState, cost: Option<CostStatus>) {
    if let Ok(mut j) = journal.lock() { let _ = j.transition(op_id, state, cost, Utc::now()); }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn begin_orbio_journal(
    journal: &Mutex<OperationJournal>, grant_id: Option<Uuid>, provider: ProviderId,
    reservation_id: Option<Uuid>, input_hash: String, now: DateTime<Utc>,
    spend_sink: &dyn OrbioSpendSink, err_fn: impl FnOnce(String) -> OrbioError,
) -> Result<Uuid, OrbioError> {
    let res = journal.lock()
        .map_err(|_| OrbioError::WorkerUnavailable("journal lock poisoned".into()))
        .and_then(|mut j| j.begin(grant_id, provider, reservation_id, input_hash, now).map_err(err_fn));
    match res {
        Ok(rec) => Ok(rec.operation_id),
        Err(e) => {
            if let Some(rid) = reservation_id { spend_sink.release(rid, true); }
            Err(e)
        }
    }
}

pub(super) fn validate_tool_name<'a>(name: &'a str, kind: &str) -> Result<&'a str, OrbioError> {
    let t = name.trim();
    if t.is_empty() || t.len() > 80 || !t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return Err(OrbioError::BrokerBlocked(format!("invalid {kind} name '{name}'")));
    }
    Ok(t)
}

pub(super) fn parse_json_items(body: &[u8], code: &str, k1: &str, k2: &str) -> Result<Vec<Value>, OrbioError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| OrbioError::UpstreamError {
        status: 502, code: code.into(), message: e.to_string(), retryable: false,
    })?;
    Ok(v.get(k1).or_else(|| v.get(k2)).and_then(Value::as_array).cloned().unwrap_or_default())
}

pub(super) fn parse_object_args_and_max_cost(
    arguments: &Value, req_cap: Option<u64>, kind: &str,
) -> Result<(Value, Option<u64>), OrbioError> {
    let body_val = if arguments.is_null() { json!({}) }
        else if arguments.is_object() { arguments.clone() }
        else { return Err(OrbioError::BrokerBlocked(format!("{kind} arguments must be a JSON object."))); };
    let body_max = if let Some(raw_max) = body_val.get("max_cost") {
        let parsed = parse_credit_to_micro_usd(raw_max)
            .ok_or_else(|| OrbioError::BudgetRejected("Invalid arguments.max_cost value.".into()))?;
        if let Some(cap) = req_cap && parsed > cap {
            return Err(OrbioError::BudgetRejected(format!(
                "arguments.max_cost ({}) exceeds approved max_cost_micro_usd ({}).",
                format_micro_usd_credit(parsed), format_micro_usd_credit(cap),
            )));
        }
        Some(parsed)
    } else { None };
    Ok((body_val, body_max))
}

pub(super) fn extract_upstream_error(status: u16, parsed: &Value, default_code: &str, default_msg: &str) -> OrbioError {
    let err = parsed.get("error");
    OrbioError::UpstreamError {
        status,
        code: err.and_then(|e| e.get("code")).and_then(Value::as_str).unwrap_or(default_code).into(),
        message: err.and_then(|e| e.get("message").or(Some(e))).and_then(Value::as_str).unwrap_or(default_msg).into(),
        retryable: err.and_then(|e| e.get("retryable")).and_then(Value::as_bool).unwrap_or(false),
    }
}

#[allow(clippy::too_many_arguments)]
async fn broker_exchange_raw(
    profile: SecurityProfile, broker: &broker::OrbioNetworkBroker, api_v1_base: Option<&str>,
    method: &str, path: &str, headers: BTreeMap<String, String>, body: Option<&[u8]>, token: Option<&str>, via_tor: bool,
) -> Result<(u16, Vec<u8>), OrbioError> {
    let base = api_v1_base.unwrap_or(ORBIO_API_V1_BASE).trim_end_matches('/');
    let suffix = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    let req = broker::WorkerHttpRequest {
        method: method.to_ascii_uppercase(), url: format!("{base}{suffix}"),
        headers, body_base64: body.map(|b| BASE64.encode(b)),
    };
    let resp = broker.execute_worker_request(profile, &req, token, via_tor).await?;
    Ok((resp.status, BASE64.decode(&resp.body_base64).unwrap_or_default()))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn worker_request_bytes(
    profile: SecurityProfile, feature: &str, oauth: &oauth::OrbioOAuthManager,
    broker: &broker::OrbioNetworkBroker, api_v1_base: Option<&str>, method: &str, path: &str,
    headers: BTreeMap<String, String>, body: Option<&[u8]>, require_auth: bool, err_code: &str, via_tor: bool,
) -> Result<Vec<u8>, OrbioError> {
    require_private_cloud(profile, feature)?;
    let token = match oauth.access_token(profile, via_tor, Utc::now()).await {
        Ok(t) => Some(t),
        Err(e) if require_auth => return Err(e),
        Err(_) => None,
    };
    let (status, bytes) = broker_exchange_raw(
        profile, broker, api_v1_base, method, path, headers, body, token.as_deref().map(String::as_str), via_tor,
    ).await?;
    if !(200..300).contains(&status) {
        return Err(OrbioError::UpstreamError {
            status, code: err_code.into(), message: String::from_utf8_lossy(&bytes).into_owned(), retryable: status >= 500,
        });
    }
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn worker_get_bytes(
    profile: SecurityProfile, feature: &str, oauth: &oauth::OrbioOAuthManager,
    broker: &broker::OrbioNetworkBroker, api_v1_base: Option<&str>, path: &str,
    require_auth: bool, err_code: &str, via_tor: bool,
) -> Result<Vec<u8>, OrbioError> {
    worker_request_bytes(
        profile, feature, oauth, broker, api_v1_base, "GET", path, BTreeMap::new(), None, require_auth, err_code, via_tor,
    ).await
}

pub(super) fn settle_tool_cost(
    spend_sink: &dyn OrbioSpendSink, reservation_id: Uuid, parsed: &Value,
    fallback_est: Option<u64>, tx_hash: Option<String>,
) -> CostStatus {
    if let Some(actual) = extract_reported_cost_micro_usd(parsed) {
        spend_sink.settle(reservation_id, actual, SpendCostSource::Reported, tx_hash);
        CostStatus::Settled
    } else if let Some(est) = fallback_est {
        spend_sink.settle(reservation_id, est, SpendCostSource::Estimated, tx_hash);
        CostStatus::Estimated
    } else {
        spend_sink.mark_ambiguous(reservation_id, Some(SpendCostSource::Unknown));
        CostStatus::CostPending
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn authorize_orbio_spend(
    spend_sink: &dyn OrbioSpendSink, spend_policy: &SpendPolicy, idempotency_key: &str,
    app_id: Option<Uuid>, provider: &str, service: String, max_micro_usd: u64,
    leaves_this_device: String, replay_msg: &str, now: DateTime<Utc>,
) -> Result<Uuid, OrbioError> {
    let quote = SpendQuote {
        idempotency_key: idempotency_key.to_string(), app_id, service, provider: provider.into(),
        recipient: None, network: None, expected_chain_id: None, asset: "Orbio USD".into(),
        max_micro_usd, leaves_this_device, funding_kind: SpendFundingKind::AccountCredit,
    };
    match spend_sink.authorize(&quote, spend_policy, now) {
        SpendDecision::Approved { reservation_id } => Ok(reservation_id),
        SpendDecision::IdempotentReplay { .. } => Err(OrbioError::BudgetRejected(replay_msg.into())),
        SpendDecision::Rejected(rej) => Err(OrbioError::BudgetRejected(rej.to_string())),
    }
}

pub(super) fn finalize_orbio_failure(
    journal: Option<(&Mutex<OperationJournal>, Uuid)>, spend_sink: &dyn OrbioSpendSink,
    reservation_id: Option<Uuid>, ambiguous: bool, ambiguous_source: Option<SpendCostSource>,
) {
    let (state, cost) = if ambiguous {
        (OperationState::OutcomeUnknown, Some(CostStatus::CostPending))
    } else { (OperationState::Cancelled, None) };
    if let Some((j, op_id)) = journal { transition_orbio_journal(j, op_id, state, cost); }
    if let Some(rid) = reservation_id {
        if ambiguous { spend_sink.mark_ambiguous(rid, ambiguous_source); } else { spend_sink.release(rid, true); }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_orbio_tool_post(
    profile: SecurityProfile, oauth: &oauth::OrbioOAuthManager, broker: &broker::OrbioNetworkBroker,
    api_v1_base: Option<&str>, path: &str, payload: &[u8], idempotency_key: &str, via_tor: bool,
    now: DateTime<Utc>, journal: Option<(&Mutex<OperationJournal>, Uuid)>, spend_sink: &dyn OrbioSpendSink,
    reservation_id: Option<Uuid>, fallback_est: Option<u64>, err_code: &str, err_msg: &str,
    pending_infra_tool: Option<&str>,
) -> Result<(Value, CostStatus), OrbioError> {
    let mut drop_guard = ReservationDropGuard::new(journal, spend_sink, reservation_id);
    let token = oauth.access_token(profile, via_tor, now).await?;
    if let Some((j, op_id)) = journal {
        transition_orbio_journal(j, op_id, OperationState::Accepted, Some(CostStatus::CostPending));
    }
    drop_guard.mark_dispatched();
    let headers = BTreeMap::from([
        ("content-type".into(), "application/json".into()),
        ("idempotency-key".into(), idempotency_key.to_string()),
    ]);
    let (status, bytes) = match broker_exchange_raw(
        profile, broker, api_v1_base, "POST", path, headers, Some(payload), Some(token.as_str()), via_tor,
    ).await {
        Ok(r) => r,
        Err(e) => {
            drop_guard.disarm();
            finalize_orbio_failure(journal, spend_sink, reservation_id, true, None);
            if let (Some((_, op_id)), Some(tool_name)) = (journal, pending_infra_tool) {
                return Err(OrbioError::ChargeStatusPending {
                    notice: AMBIGUOUS_CHARGE_NOTICE.into(),
                    detail: format!("Orbio infra '{tool_name}' response lost ({e}). Reconcile via `operation.get` before retrying."),
                    operation_id: op_id,
                });
            }
            return Err(e);
        }
    };
    drop_guard.disarm();
    let parsed: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    if !(200..300).contains(&status) {
        finalize_orbio_failure(journal, spend_sink, reservation_id, status >= 500, None);
        return Err(extract_upstream_error(status, &parsed, err_code, err_msg));
    }
    let cost_status = reservation_id
        .map(|rid| settle_tool_cost(spend_sink, rid, &parsed, fallback_est, None))
        .unwrap_or(CostStatus::Settled);
    if let Some((j, op_id)) = journal { transition_orbio_journal(j, op_id, OperationState::Completed, Some(cost_status)); }
    Ok((parsed, cost_status))
}

pub(super) struct TempLedgerSink<'a> {
    target: &'a mut SpendLedger,
    pub sink: Mutex<SpendLedger>,
}
impl<'a> TempLedgerSink<'a> {
    pub fn new(target: &'a mut SpendLedger) -> Self {
        let owned = std::mem::replace(target, SpendLedger::in_memory());
        Self { target, sink: Mutex::new(owned) }
    }
}
impl Drop for TempLedgerSink<'_> {
    fn drop(&mut self) {
        let mut g = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        *self.target = std::mem::replace(&mut *g, SpendLedger::in_memory());
    }
}

pub(super) struct ReservationDropGuard<'a> {
    journal: Option<(&'a Mutex<OperationJournal>, Uuid)>,
    spend_sink: &'a dyn OrbioSpendSink,
    reservation_id: Option<Uuid>,
    dispatched: Arc<AtomicBool>,
    armed: bool,
}

impl<'a> ReservationDropGuard<'a> {
    pub fn new(
        journal: Option<(&'a Mutex<OperationJournal>, Uuid)>, spend_sink: &'a dyn OrbioSpendSink, reservation_id: Option<Uuid>,
    ) -> Self {
        Self { journal, spend_sink, reservation_id, dispatched: Arc::new(AtomicBool::new(false)), armed: true }
    }
    pub fn dispatched_flag(&self) -> Arc<AtomicBool> { Arc::clone(&self.dispatched) }
    pub fn mark_dispatched(&self) { self.dispatched.store(true, Ordering::SeqCst); }
    pub fn disarm(&mut self) { self.armed = false; }
}

impl Drop for ReservationDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed { return; }
        let dispatched = self.dispatched.load(Ordering::SeqCst);
        finalize_orbio_failure(self.journal, self.spend_sink, self.reservation_id, dispatched, Some(SpendCostSource::Unknown));
    }
}
