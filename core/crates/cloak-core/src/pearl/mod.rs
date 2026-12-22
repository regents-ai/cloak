//! Pearl Inference Platform integration core (OpenAI-compatible cloud inference & safe agent rail).
//! Scope: `GET /models`, `POST /chat/completions`, `POST /completions`, prepaid USD credits (HTTP 402),
//! Global / Enterprise EU / validated Enterprise Custom HTTPS. Excludes L1 blockchain, `$PRL`, mining.

pub mod catalog;
pub mod mcp;
pub mod schema_tools;

use std::collections::HashMap;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use url::{Host, Url};
use uuid::Uuid;

use crate::cloud_usage::NormalizedTokenUsage;
use crate::credentials::EncryptedCredentialStore;
use crate::diagnostics::redact_diagnostic_text;
use crate::integration_kit::TypedStore;
use crate::privacy_shield::{
    PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RedactionMap,
};
use crate::security_profile::{DoorRoute, SecurityProfile};
use crate::state::sha256;
use crate::storage::{self, SecretStore};
use crate::taskmarket_tempo::is_non_public_ip;

pub use catalog::{
    PearlCapability, PearlCatalogSnapshot, PearlModelRecord, parse_models_response,
    resolve_model_strict, validate_pearl_request_capabilities,
};
pub use mcp::{
    PEARL_MCP_READ_TOOLS, PEARL_MCP_TOOLS, PearlMcpDispatchContext, dispatch_pearl_mcp_tool,
    evaluate_pearl_readiness, pearl_mcp_tool_definitions,
};
pub use schema_tools::{
    MAX_SCHEMA_DEPTH, MAX_SCHEMA_PATTERN_LEN, MAX_TOOL_ARGS_BYTES, MAX_VISION_DATA_URI_BYTES,
    SchemaValidationError, SchemaValidationResult, ToolApprovalDecision, ToolCallGateResult,
    ToolRiskTier, canonicalize_and_gate_tool_call, validate_json_against_schema,
    validate_vision_image_data_uri,
};

pub const PEARL_GLOBAL_BASE_URL: &str = "https://inference.pearlresearch.ai/v1";
pub const PEARL_EU_BASE_URL: &str = "https://inference-eu.pearlresearch.ai/v1";
pub const PEARL_DASHBOARD_URL: &str = "https://platform.pearlresearch.ai";
pub const PEARL_API_KEY_PREFIX: &str = "sk-prl-infapi-";
pub const PEARL_CATALOG_TTL_SECS: u64 = 300;
pub const PEARL_MAX_CUSTOM_URL_LEN: usize = 2048;
pub const PEARL_MAX_RECEIPTS: usize = 1000;
pub const PEARL_MAX_CONCURRENCY_CAP: u8 = 16;

/// Canonical 8 flagship coding agents supported for 1-click Cloak Incognito Pearl wiring.
pub const PEARL_CODING_AGENTS: &[(&str, &str, &str)] = &[
    ("claude-code", "Claude Code", "Anthropic CLI routed via Cloak localhost pass"),
    ("codex", "Codex CLI", "OpenAI Codex agent routed via Cloak Door"),
    ("hermes", "Hermes", "Autonomous agent routed via Cloak Door"),
    ("grok-build", "Cursor / Grok Build", "Editor agent routed via Cloak Door"),
    ("opencode", "OpenCode", "OpenAI-compatible localhost coding agent"),
    ("aider", "Aider", "Terminal pair programmer over 127.0.0.1"),
    ("continue", "Continue", "IDE assistant routed via Cloak Door"),
    ("cline", "Cline", "Autonomous editor agent with local approval"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PearlResidency {
    #[default]
    Global,
    EnterpriseEu,
    EnterpriseCustom,
}

impl PearlResidency {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::EnterpriseEu => "enterpriseEu",
            Self::EnterpriseCustom => "enterpriseCustom",
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "Global (US/Global)",
            Self::EnterpriseEu => "Enterprise EU",
            Self::EnterpriseCustom => "Enterprise Custom HTTPS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorePromptsPosture {
    #[default]
    UnknownUserDeclared,
    DeclaredOff,
    DeclaredOn,
}

impl StorePromptsPosture {
    pub const fn honesty_label(self) -> &'static str {
        match self {
            Self::UnknownUserDeclared => "Store prompts: Unknown / user declared",
            Self::DeclaredOff => "Store prompts: User declared Off (verify in Pearl dashboard)",
            Self::DeclaredOn => "Store prompts: User declared On (verify in Pearl dashboard)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlConnectionProfile {
    #[serde(default)]
    pub residency: PearlResidency,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_base_url: Option<String>,
    #[serde(default)]
    pub store_prompts: StorePromptsPosture,
    #[serde(default)]
    pub via_tor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_model_id: Option<String>,
    #[serde(default = "default_concurrency")]
    pub max_concurrency: u8,
    #[serde(default = "default_daily_cap")]
    pub daily_spend_cap_micro_usd: u64,
    #[serde(default = "default_per_req_cap")]
    pub per_request_cap_micro_usd: u64,
    #[serde(default)]
    pub session_spend_cap_micro_usd: u64,
}

fn default_concurrency() -> u8 { 4 }
fn default_daily_cap() -> u64 { 25_000_000 }
fn default_per_req_cap() -> u64 { 2_000_000 }

impl Default for PearlConnectionProfile {
    fn default() -> Self {
        Self {
            residency: PearlResidency::Global, custom_base_url: None,
            store_prompts: StorePromptsPosture::UnknownUserDeclared, via_tor: false, selected_model_id: None,
            max_concurrency: default_concurrency(), daily_spend_cap_micro_usd: default_daily_cap(),
            per_request_cap_micro_usd: default_per_req_cap(), session_spend_cap_micro_usd: 0,
        }
    }
}

fn resolve_residency_base(residency: PearlResidency, custom: Option<&str>) -> Result<String, PearlError> {
    match residency {
        PearlResidency::Global => Ok(PEARL_GLOBAL_BASE_URL.to_string()),
        PearlResidency::EnterpriseEu => Ok(PEARL_EU_BASE_URL.to_string()),
        PearlResidency::EnterpriseCustom => {
            let raw = custom.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                block_url("Enterprise Custom residency requires an explicit HTTPS base URL.")
            })?;
            validate_custom_base_url(raw)
        }
    }
}

impl PearlConnectionProfile {
    pub fn resolved_base_url(&self) -> Result<String, PearlError> {
        resolve_residency_base(self.residency, self.custom_base_url.as_deref())
    }
    pub fn effective_concurrency(&self) -> u8 {
        self.max_concurrency.clamp(1, PEARL_MAX_CONCURRENCY_CAP)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PearlError {
    #[error("Pearl is disabled under the current Security Profile: {0}")]
    ProfileBlocked(String),
    #[error("Pearl API key is not configured.")]
    NotConfigured,
    #[error("Pearl residency policy rejected endpoint: {0}")]
    ResidencyBlocked(String),
    #[error("Pearl redirected upstream request (blocked automatically).")]
    RedirectRefused,
    #[error("Pearl rejected credentials (HTTP 401): {0}")]
    Unauthorized(String),
    #[error("Insufficient Pearl prepaid credits (HTTP 402). Top up at {PEARL_DASHBOARD_URL}: {0}")]
    CreditExhausted(String),
    #[error("Model '{0}' is not in the live Pearl catalog (HTTP 404). Refresh models and pick an available model explicitly.")]
    ModelNotFound(String),
    #[error("Pearl rejected request (HTTP 400): {0}")]
    BadRequest(String),
    #[error("Pearl rate-limited request (HTTP 429): {message}")]
    RateLimited { retry_after_secs: Option<u64>, message: String },
    #[error("Pearl upstream server error (HTTP {status}): {message}")]
    UpstreamTransient { status: u16, message: String },
    #[error("Pearl spend cap exceeded: {0}")]
    SpendCapExceeded(String),
    #[error("Pearl max concurrency limit ({max}) reached. Wait for in-flight requests to finish or raise concurrency.")]
    ConcurrencyLimit { max: u8 },
    #[error("Pearl Tor routing required but Tor SOCKS proxy is unavailable.")]
    TorRequired,
    #[error("Pearl JSON Schema validation failed: {0}")]
    SchemaInvalid(String),
    #[error("Unsupported Pearl model capability or parameter: {0}")]
    UnsupportedControl(String),
    #[error("Strict Offline Session is active: {0}")]
    NetworkGateBlocked(String),
    #[error("Pearl network error: {0}")]
    Network(String),
    #[error("Pearl storage error: {0}")]
    Storage(String),
}

impl PearlError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ProfileBlocked(_) => "pearl_profile_blocked",
            Self::NotConfigured => "pearl_not_configured",
            Self::ResidencyBlocked(_) => "pearl_residency_mismatch",
            Self::RedirectRefused => "pearl_redirect_refused",
            Self::Unauthorized(_) => "pearl_unauthorized",
            Self::CreditExhausted(_) => "pearl_credit_exhausted",
            Self::ModelNotFound(_) => "pearl_model_not_found",
            Self::BadRequest(_) => "pearl_bad_request",
            Self::RateLimited { .. } => "pearl_rate_limited",
            Self::UpstreamTransient { .. } => "pearl_upstream_error",
            Self::SpendCapExceeded(_) => "pearl_spend_cap_exceeded",
            Self::ConcurrencyLimit { .. } => "pearl_concurrency_limit",
            Self::TorRequired => "pearl_tor_required",
            Self::SchemaInvalid(_) => "pearl_schema_invalid",
            Self::UnsupportedControl(_) => "pearl_unsupported_control",
            Self::NetworkGateBlocked(_) => "network_gate_blocked",
            Self::Network(_) => "pearl_network_error",
            Self::Storage(_) => "pearl_storage_error",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::ProfileBlocked(_) | Self::ResidencyBlocked(_) | Self::NetworkGateBlocked(_) => 403,
            Self::NotConfigured | Self::Unauthorized(_) => 401,
            Self::CreditExhausted(_) | Self::SpendCapExceeded(_) => 402,
            Self::ModelNotFound(_) => 404,
            Self::BadRequest(_) | Self::SchemaInvalid(_) => 400,
            Self::UnsupportedControl(_) => 422,
            Self::RateLimited { .. } | Self::ConcurrencyLimit { .. } => 429,
            Self::RedirectRefused => 502,
            Self::TorRequired | Self::Network(_) => 503,
            Self::UpstreamTransient { status, .. } => *status,
            Self::Storage(_) => 500,
        }
    }

    /// True strictly when the request definitely stopped before upstream billing could accrue.
    pub const fn is_definite_pre_charge(&self) -> bool {
        !matches!(self, Self::UpstreamTransient { .. } | Self::Network(_) | Self::Storage(_))
    }

    /// Bounded retry matrix: max 2 retries, ONLY before first emitted token, ONLY on 429/5xx/network.
    pub fn retry_delay_ms(&self, attempt: u8, emitted_any_token: bool) -> Option<u64> {
        if emitted_any_token || attempt >= 2 {
            return None;
        }
        match self {
            Self::RateLimited { retry_after_secs, .. } => Some(
                retry_after_secs
                    .unwrap_or(if attempt == 0 { 1 } else { 3 })
                    .clamp(1, 30)
                    .saturating_mul(1_000),
            ),
            Self::UpstreamTransient { status, .. } if *status >= 500 => {
                Some(if attempt == 0 { 400 } else { 1_200 })
            }
            Self::Network(_) => Some(if attempt == 0 { 350 } else { 1_000 }),
            _ => None,
        }
    }
}

fn block_url(msg: impl Into<String>) -> PearlError {
    PearlError::ResidencyBlocked(msg.into())
}

fn transport_label_for(via_tor: bool) -> &'static str {
    if via_tor { "Tor · TLS 1.3" } else { "Direct HTTPS · TLS 1.3" }
}

fn reject_unsafe_url_parts(parsed: &Url, raw: &str, scope: &str) -> Result<(), PearlError> {
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(block_url(format!("{scope} cannot contain embedded credentials.")));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(block_url(format!("{scope} cannot contain query strings or fragments.")));
    }
    if raw.contains("..") || raw.to_ascii_lowercase().contains("%2e%2e") {
        return Err(block_url("Path traversal rejected."));
    }
    Ok(())
}

pub fn validate_custom_base_url(raw: &str) -> Result<String, PearlError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > PEARL_MAX_CUSTOM_URL_LEN {
        return Err(block_url("Custom Pearl URL must be between 1 and 2048 characters."));
    }
    if trimmed.contains("..") || trimmed.to_ascii_lowercase().contains("%2e%2e") {
        return Err(block_url("Custom Pearl URL cannot contain path traversal segments."));
    }
    let parsed = Url::parse(trimmed).map_err(|_| block_url("Custom Pearl URL is not a valid URL."))?;
    if parsed.scheme() != "https" {
        return Err(block_url("Custom Pearl endpoint must use HTTPS."));
    }
    reject_unsafe_url_parts(&parsed, trimmed, "Custom Pearl base URL")?;
    match parsed.host() {
        Some(Host::Ipv4(v4)) if is_non_public_ip(IpAddr::V4(v4)) => Err(block_url(
            "Custom Pearl URL cannot target private, loopback, CGNAT, or reserved IPv4 addresses.",
        )),
        Some(Host::Ipv6(v6)) if is_non_public_ip(IpAddr::V6(v6)) => Err(block_url(
            "Custom Pearl URL cannot target private, loopback, link-local, or IPv4-mapped local IPv6 addresses.",
        )),
        Some(Host::Domain(dom)) => {
            let norm = dom.trim_end_matches('.').to_ascii_lowercase();
            let bad = norm.is_empty() || norm.contains('%') || norm == "localhost"
                || norm.ends_with(".localhost") || norm.ends_with(".local") || norm.ends_with(".internal");
            if bad {
                return Err(block_url("Custom Pearl URL cannot target localhost or local-network hostnames."));
            }
            Ok(trimmed.to_string())
        }
        Some(Host::Ipv4(_)) | Some(Host::Ipv6(_)) => Ok(trimmed.to_string()),
        None => Err(block_url("Custom Pearl URL must have a hostname.")),
    }
}

pub fn enforce_pearl_profile(profile: SecurityProfile) -> Result<(), PearlError> {
    profile.route_refusal(DoorRoute::Pearl).map_or(Ok(()), |r| Err(PearlError::ProfileBlocked(r)))
}

pub fn validate_pearl_endpoint_for_residency(profile: &PearlConnectionProfile, url: &str) -> Result<String, PearlError> {
    let expected = profile.resolved_base_url()?;
    let parsed = Url::parse(url).map_err(|_| block_url("Invalid target URL."))?;
    let exp = Url::parse(&expected).map_err(|_| block_url("Invalid configured base URL."))?;
    reject_unsafe_url_parts(&parsed, url, "Pearl endpoint URL")?;
    if parsed.scheme() != "https"
        || parsed.host() != exp.host()
        || parsed.port_or_known_default() != exp.port_or_known_default()
    {
        return Err(block_url(format!(
            "Target host '{}' does not match active {} residency ('{}').",
            parsed.host_str().unwrap_or("<none>"), profile.residency.label(), exp.host_str().unwrap_or("<none>")
        )));
    }
    let (path, base) = (parsed.path(), exp.path().trim_end_matches('/'));
    if !["/models", "/chat/completions", "/completions"].iter().any(|suf| path == format!("{base}{suf}")) {
        return Err(block_url(format!(
            "Path '{path}' is outside Pearl's {base}/{{models,chat/completions,completions}} allowlist."
        )));
    }
    Ok(parsed.to_string())
}

/// Strips prior assistant reasoning traces, enforces inline-only base64 vision data URIs,
/// and canonically sorts tool definitions to preserve Pearl prompt-cache prefix stability.
pub fn sanitize_pearl_chat_body(body: &mut Value) -> Result<(), PearlError> {
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for obj in messages.iter_mut().filter_map(Value::as_object_mut) {
            for key in ["reasoning", "reasoning_content", "reasoning_text"] {
                obj.remove(key);
            }
            if let Some(parts) = obj.get("content").and_then(Value::as_array) {
                for url in parts.iter().filter_map(|p| p.pointer("/image_url/url").and_then(Value::as_str)) {
                    validate_vision_image_data_uri(url)?;
                }
            }
        }
    }
    if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
        fn tool_name(v: &Value) -> &str {
            v.pointer("/function/name").and_then(Value::as_str).unwrap_or("")
        }
        tools.sort_by(|a, b| tool_name(a).cmp(tool_name(b)));
    }
    Ok(())
}

/// Deterministic cache-friendly prefix builder: preserves system prompt first, sorts tools, strips reasoning.
pub fn build_cache_stable_chat_request(
    model_id: &str,
    system_prompt: Option<&str>,
    history_messages: &[Value],
    tools: &[Value],
    stream: bool,
) -> Value {
    let mut messages = Vec::new();
    if let Some(sys) = system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        messages.push(json!({"role": "system", "content": sys}));
    }
    messages.extend(history_messages.iter().filter(|m| m.is_object()).cloned());
    let mut body = json!({ "model": model_id, "messages": messages, "stream": stream });
    if stream {
        body["stream_options"] = json!({"include_usage": true});
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.to_vec());
    }
    let _ = sanitize_pearl_chat_body(&mut body);
    body
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlUsageReceipt {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub residency: PearlResidency,
    pub endpoint_host: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_micro_usd: Option<u64>,
    pub status: String,
    #[serde(default)]
    pub partial_stream: bool,
    #[serde(default)]
    pub client_stopped: bool,
    #[serde(default)]
    pub store_prompts_posture: StorePromptsPosture,
    #[serde(default)]
    pub via_tor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub privacy_masked_count: u32,
    pub redacted_summary: String,
}

#[derive(Debug, Default)]
pub struct PearlReceiptInput<'a> {
    pub endpoint_host: &'a str,
    pub model_id: &'a str,
    pub upstream_request_id: Option<&'a str>,
    pub usage: Option<&'a NormalizedTokenUsage>,
    pub estimated_micro_usd: Option<u64>,
    pub status: &'a str,
    pub partial_stream: bool,
    pub client_stopped: bool,
    pub latency_ms: Option<u64>,
    pub privacy_masked_count: u32,
    pub raw_summary: &'a str,
}

impl PearlUsageReceipt {
    pub fn new_redacted(profile: &PearlConnectionProfile, input: PearlReceiptInput<'_>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(), timestamp: Utc::now(), residency: profile.residency,
            endpoint_host: input.endpoint_host.into(), model_id: input.model_id.into(),
            upstream_request_id: input.upstream_request_id.map(redact_diagnostic_text),
            prompt_tokens: input.usage.and_then(|u| u.prompt_tokens),
            completion_tokens: input.usage.and_then(|u| u.completion_tokens),
            cached_prompt_tokens: input.usage.and_then(|u| u.cached_prompt_tokens),
            reasoning_tokens: input.usage.and_then(|u| u.reasoning_tokens),
            estimated_micro_usd: input.estimated_micro_usd, status: input.status.into(),
            partial_stream: input.partial_stream, client_stopped: input.client_stopped,
            store_prompts_posture: profile.store_prompts, via_tor: profile.via_tor,
            latency_ms: input.latency_ms, privacy_masked_count: input.privacy_masked_count,
            redacted_summary: redact_diagnostic_text(input.raw_summary),
        }
    }
    pub fn expected_residency_host(&self, custom_base_url: Option<&str>) -> Option<String> {
        let base = resolve_residency_base(self.residency, custom_base_url).ok()?;
        Url::parse(&base).ok()?.host_str().map(str::to_ascii_lowercase)
    }
    pub fn residency_verified(&self, custom_base_url: Option<&str>) -> bool {
        let actual = self.endpoint_host.trim().to_ascii_lowercase();
        !actual.is_empty() && self.expected_residency_host(custom_base_url).is_some_and(|exp| exp == actual)
    }
    pub const fn transport_label(&self) -> &'static str {
        if self.via_tor { "Tor · TLS 1.3" } else { "Direct HTTPS · TLS 1.3" }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlTelemetrySummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_pct: Option<u8>,
    pub cached_tokens_saved: u64,
    pub verified_receipt_count: usize,
    pub total_receipt_count: usize,
    pub total_privacy_masked: u64,
}

pub fn summarize_pearl_telemetry(state: &PearlPersistedState) -> PearlTelemetrySummary {
    let custom = state.profile.custom_base_url.as_deref();
    let (mut lat_sum, mut lat_n, mut prompt_sum, mut cached_sum, mut verified, mut masked) =
        (0u64, 0u64, 0u64, 0u64, 0usize, 0u64);
    for r in &state.recent_receipts {
        if let Some(ms) = r.latency_ms.filter(|&m| m > 0) {
            lat_sum = lat_sum.saturating_add(ms);
            lat_n += 1;
        }
        prompt_sum = prompt_sum.saturating_add(r.prompt_tokens.unwrap_or(0));
        cached_sum = cached_sum.saturating_add(r.cached_prompt_tokens.unwrap_or(0));
        verified += usize::from(r.residency_verified(custom));
        masked = masked.saturating_add(u64::from(r.privacy_masked_count));
    }
    PearlTelemetrySummary {
        avg_latency_ms: (lat_n > 0).then(|| (lat_sum / lat_n).max(1)),
        cache_hit_pct: (prompt_sum > 0 && cached_sum > 0)
            .then(|| ((cached_sum.min(prompt_sum).saturating_mul(100)) / prompt_sum).min(100) as u8),
        cached_tokens_saved: cached_sum,
        verified_receipt_count: verified,
        total_receipt_count: state.recent_receipts.len(),
        total_privacy_masked: masked,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlEgressPreview {
    pub allowed: bool,
    pub blocked_secrets: Vec<String>,
    pub masked_pii_count: u32,
    pub preview_prompt: String,
    pub estimated_prompt_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cached_savings_pct: Option<u8>,
    pub local_ai_micro_usd: u64,
    pub residency_host: String,
    pub via_tor: bool,
    pub transport_label: String,
}

pub fn estimate_pearl_turn_micro_usd(
    state: &PearlPersistedState,
    model_id: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
) -> Option<u64> {
    let model = state.cached_catalog.as_ref()?.models.iter().find(|m| m.id == model_id)?;
    estimate_model_micro_usd(model, prompt_tokens, completion_tokens)
}

fn estimate_model_micro_usd(
    model: &PearlModelRecord,
    prompt_tokens: u64,
    completion_tokens: u64,
) -> Option<u64> {
    let (in_rate, out_rate) = (model.input_usd_per_mtok?, model.output_usd_per_mtok?);
    if !in_rate.is_finite() || !out_rate.is_finite() || in_rate < 0.0 || out_rate < 0.0 {
        return None;
    }
    let micro = ((prompt_tokens as f64) * in_rate + (completion_tokens as f64) * out_rate).round();
    if !micro.is_finite() || micro < 0.0 {
        return None;
    }
    let total = if micro >= (u64::MAX as f64) { u64::MAX } else { micro as u64 };
    (total > 0).then_some(total)
}

/// Runs Privacy Shield + cost estimation locally ($0, zero egress) before sending a Pearl prompt.
pub fn preview_pearl_egress(
    state: &PearlPersistedState, model_id: Option<&str>, system_prompt: &str,
    user_prompt: &str, policy: &PrivacyShieldPolicy,
) -> PearlEgressPreview {
    let selected_id = model_id.map(str::trim).filter(|s| !s.is_empty())
        .or(state.profile.selected_model_id.as_deref()).unwrap_or("unselected");
    let body = build_cache_stable_chat_request(
        selected_id, Some(system_prompt), &[json!({ "role": "user", "content": user_prompt })], &[], true,
    );
    let mut map = RedactionMap::default();
    let (allowed, blocked_secrets, masked_pii_count, preview_prompt) =
        match PrivacyShield::protect_request_json(&serde_json::to_vec(&body).unwrap_or_default(), &mut map, policy) {
            Ok(prot) => {
                let wire = serde_json::from_slice::<Value>(&prot.data).ok()
                    .and_then(|v| v.get("messages")?.as_array()?.last()?.get("content")?.as_str().map(str::to_string))
                    .unwrap_or_else(|| user_prompt.to_string());
                (true, Vec::new(), prot.masked_count.min(u32::MAX as usize) as u32, wire)
            }
            Err(PrivacyShieldError::SecretBlocked { kinds, .. }) => (false, kinds, 0, redact_diagnostic_text(user_prompt)),
            Err(_) => (false, vec!["Privacy Shield error".into()], 0, String::new()),
        };
    let est_prompt = (system_prompt.len() + user_prompt.len()).div_ceil(4).max(1) as u64;
    let model = state.cached_catalog.as_ref().and_then(|c| c.models.iter().find(|m| m.id == selected_id));
    let estimated_micro_usd = model.and_then(|m| estimate_model_micro_usd(m, est_prompt, 512));
    let estimated_cached_savings_pct = model.and_then(|m| {
        let (inp, cached) = (m.input_usd_per_mtok?, m.cached_input_usd_per_mtok?);
        (inp > 0.0 && cached >= 0.0 && cached < inp)
            .then(|| (((inp - cached) / inp) * 100.0).round().clamp(1.0, 99.0) as u8)
    });
    let residency_host = state.profile.resolved_base_url().ok()
        .and_then(|u| Url::parse(&u).ok().and_then(|p| p.host_str().map(str::to_string)))
        .unwrap_or_else(|| "unconfigured".into());
    let via_tor = state.profile.via_tor;
    PearlEgressPreview {
        allowed, blocked_secrets, masked_pii_count, preview_prompt,
        estimated_prompt_tokens: est_prompt, estimated_micro_usd, estimated_cached_savings_pct,
        local_ai_micro_usd: 0, residency_host, via_tor, transport_label: transport_label_for(via_tor).into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PearlSpendCapDecision {
    Allowed {
        #[serde(rename = "remainingDailyMicroUsd")]
        remaining_daily_micro_usd: u64,
    },
    NearCap {
        #[serde(rename = "remainingDailyMicroUsd")]
        remaining_daily_micro_usd: u64,
        #[serde(rename = "usedPercent")]
        used_percent: u8,
    },
    Blocked { reason: String },
}

pub fn check_pearl_spend_cap(
    profile: &PearlConnectionProfile,
    spent_today_micro_usd: u64,
    estimated_turn_micro_usd: u64,
) -> PearlSpendCapDecision {
    let usd = |u: u64| u as f64 / 1_000_000.0;
    if profile.per_request_cap_micro_usd > 0 && estimated_turn_micro_usd > profile.per_request_cap_micro_usd {
        return PearlSpendCapDecision::Blocked {
            reason: format!(
                "Estimated request cost (${:.4}) exceeds Pearl per-request cap (${:.4}).",
                usd(estimated_turn_micro_usd),
                usd(profile.per_request_cap_micro_usd)
            ),
        };
    }
    if profile.daily_spend_cap_micro_usd > 0 {
        let projected = spent_today_micro_usd.saturating_add(estimated_turn_micro_usd);
        if projected > profile.daily_spend_cap_micro_usd {
            return PearlSpendCapDecision::Blocked {
                reason: format!(
                    "Projected Pearl daily spend (${:.4}) exceeds daily cap (${:.4}).",
                    usd(projected),
                    usd(profile.daily_spend_cap_micro_usd)
                ),
            };
        }
        let remaining_daily_micro_usd = profile.daily_spend_cap_micro_usd.saturating_sub(projected);
        let used_percent = ((projected.saturating_mul(100)) / profile.daily_spend_cap_micro_usd).min(100) as u8;
        return if used_percent >= 80 {
            PearlSpendCapDecision::NearCap { remaining_daily_micro_usd, used_percent }
        } else {
            PearlSpendCapDecision::Allowed { remaining_daily_micro_usd }
        };
    }
    PearlSpendCapDecision::Allowed { remaining_daily_micro_usd: u64::MAX }
}

/// Durable per-UTC-day settled spend ledger persisted independently of presentation receipt history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlDailySpendLedger {
    #[serde(default)]
    pub utc_day: String,
    #[serde(default)]
    pub settled_micro_usd: u64,
    #[serde(default)]
    pub settled_turns: u64,
    #[serde(default)]
    pub conservative_fallback_turns: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlSpendSummary {
    pub utc_day: String,
    pub settled_today_micro_usd: u64,
    pub in_flight_reserved_micro_usd: u64,
    pub effective_today_micro_usd: u64,
    #[serde(default)]
    pub session_settled_micro_usd: u64,
    #[serde(default)]
    pub session_effective_micro_usd: u64,
    pub active_turns: usize,
    pub daily_spend: PearlDailySpendLedger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlTurnReservation {
    pub reservation_id: u64,
    pub utc_day: String,
    pub reserved_micro_usd: u64,
    pub settled_today_micro_usd: u64,
    pub in_flight_reserved_micro_usd: u64,
    pub active_turns: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlTurnSettlement {
    pub reservation_id: u64,
    pub already_settled: bool,
    pub charged_micro_usd: u64,
    pub used_conservative_fallback: bool,
    pub settled_today_micro_usd: u64,
    pub in_flight_reserved_micro_usd: u64,
    pub active_turns: usize,
    pub daily_spend: PearlDailySpendLedger,
    pub receipt_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlCatalogCommitResult {
    pub committed: bool,
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<PearlCatalogSnapshot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PearlPersistedState {
    #[serde(default)]
    pub profile: PearlConnectionProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_catalog: Option<PearlCatalogSnapshot>,
    #[serde(default)]
    pub recent_receipts: Vec<PearlUsageReceipt>,
    #[serde(default)]
    pub daily_spend: PearlDailySpendLedger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quarantined_corrupt_path: Option<String>,
}

pub fn pearl_utc_day(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

fn sum_receipts_for_utc_date(receipts: &[PearlUsageReceipt], day: NaiveDate) -> (u64, u64) {
    receipts.iter().fold((0u64, 0u64), |(tot, turns), r| {
        if r.timestamp.date_naive() == day
            && let Some(cost) = r.estimated_micro_usd
            && cost > 0
        {
            (tot.saturating_add(cost), turns.saturating_add(1))
        } else {
            (tot, turns)
        }
    })
}

impl PearlPersistedState {
    pub fn sync_daily_spend_for_day(&mut self, now: DateTime<Utc>) {
        let today = pearl_utc_day(now);
        if self.daily_spend.utc_day == today {
            return;
        }
        let (settled_micro_usd, settled_turns) = if self.daily_spend.utc_day.is_empty() {
            sum_receipts_for_utc_date(&self.recent_receipts, now.date_naive())
        } else {
            (0, 0)
        };
        self.daily_spend = PearlDailySpendLedger {
            utc_day: today, settled_micro_usd, settled_turns, conservative_fallback_turns: 0,
        };
    }

    pub fn settled_today_micro_usd(&self, now: DateTime<Utc>) -> u64 {
        let today = pearl_utc_day(now);
        if self.daily_spend.utc_day == today {
            self.daily_spend.settled_micro_usd
        } else if self.daily_spend.utc_day.is_empty() {
            sum_receipts_for_utc_date(&self.recent_receipts, now.date_naive()).0
        } else {
            0
        }
    }
}

static PEARL_STATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PEARL_INFLIGHT: OnceLock<Mutex<HashMap<PathBuf, DirInFlightState>>> = OnceLock::new();
static PEARL_RESERVATION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default)]
struct DirInFlightState {
    session_settled_micro_usd: u64,
    reservations: HashMap<u64, u64>,
}

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
fn pearl_state_lock() -> &'static Mutex<()> {
    PEARL_STATE_LOCK.get_or_init(|| Mutex::new(()))
}
fn pearl_inflight_map() -> &'static Mutex<HashMap<PathBuf, DirInFlightState>> {
    PEARL_INFLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
}
fn canonical_pearl_dir(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}
fn active_inflight_totals(map: &HashMap<PathBuf, DirInFlightState>, key: &Path) -> (usize, u64, u64) {
    let Some(dir) = map.get(key) else { return (0, 0, 0); };
    let reserved = dir.reservations.values().copied().fold(0u64, u64::saturating_add);
    (dir.reservations.len(), reserved, dir.session_settled_micro_usd)
}
fn normalized_custom_url(raw: Option<&str>) -> Option<String> {
    let t = raw?.trim();
    (!t.is_empty()).then(|| validate_custom_base_url(t).unwrap_or_else(|_| t.trim_end_matches('/').to_string()))
}

pub fn pearl_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pearl_state.json")
}

fn load_pearl_state_raw(data_dir: &Path) -> PearlPersistedState {
    let path = pearl_state_path(data_dir);
    let Ok(bytes) = fs::read(&path) else { return PearlPersistedState::default(); };
    serde_json::from_slice::<PearlPersistedState>(&bytes).unwrap_or_else(|_| {
        let quarantine = data_dir.join(format!("pearl_state.corrupt-{}.json", Utc::now().timestamp()));
        let _ = storage::write_owner_only_atomically(&quarantine, &bytes);
        let _ = fs::remove_file(&path);
        PearlPersistedState {
            quarantined_corrupt_path: Some(quarantine.display().to_string()),
            ..PearlPersistedState::default()
        }
    })
}

pub fn load_pearl_state(data_dir: &Path) -> PearlPersistedState {
    let mut state = load_pearl_state_raw(data_dir);
    state.sync_daily_spend_for_day(Utc::now());
    state
}

pub fn save_pearl_state(data_dir: &Path, state: &PearlPersistedState) -> Result<(), PearlError> {
    storage::make_owner_only_dir(data_dir).map_err(|e| PearlError::Storage(e.to_string()))?;
    let mut trimmed = state.clone();
    trimmed.recent_receipts.truncate(PEARL_MAX_RECEIPTS);
    TypedStore::new(pearl_state_path(data_dir))
        .save_atomic(&trimmed)
        .map_err(|e| PearlError::Storage(e.to_string()))
}

fn mutate_pearl_state_raw<T, F>(data_dir: &Path, f: F) -> Result<T, PearlError>
where
    F: FnOnce(&mut PearlPersistedState) -> Result<T, PearlError>,
{
    let _guard = lock_unpoison(pearl_state_lock());
    let mut state = load_pearl_state_raw(data_dir);
    let out = f(&mut state)?;
    save_pearl_state(data_dir, &state)?;
    Ok(out)
}

/// Serializes a read-modify-write mutation on `pearl_state.json` under an in-process mutex.
/// Callers must NEVER hold this lock across network awaits.
pub fn mutate_pearl_state<T, F>(data_dir: &Path, f: F) -> Result<T, PearlError>
where
    F: FnOnce(&mut PearlPersistedState) -> Result<T, PearlError>,
{
    mutate_pearl_state_raw(data_dir, |state| {
        state.sync_daily_spend_for_day(Utc::now());
        f(state)
    })
}

/// Commits ONLY `cached_catalog` against the latest persisted state when the current
/// `(residency, custom_base_url, key_fingerprint)` generation still matches the request.
pub fn commit_pearl_catalog_if_matching(
    data_dir: &Path,
    expected_residency: PearlResidency,
    expected_custom_base_url: Option<&str>,
    expected_key_fingerprint: &str,
    current_key_fingerprint: Option<&str>,
    snapshot: PearlCatalogSnapshot,
) -> Result<PearlCatalogCommitResult, PearlError> {
    let _guard = lock_unpoison(pearl_state_lock());
    let mut state = load_pearl_state(data_dir);
    let stale_res = |msg: &str, catalog| {
        Ok(PearlCatalogCommitResult { committed: false, stale: true, reason: Some(msg.into()), catalog })
    };
    if state.profile.residency != expected_residency {
        return stale_res(
            "Pearl residency changed while refreshing models; discarded stale catalog.",
            state.cached_catalog,
        );
    }
    if expected_residency == PearlResidency::EnterpriseCustom {
        let cur_url = normalized_custom_url(state.profile.custom_base_url.as_deref());
        let exp_url = normalized_custom_url(expected_custom_base_url);
        if exp_url.is_some() && cur_url != exp_url {
            return stale_res(
                "Pearl custom endpoint changed while refreshing models; discarded stale catalog.",
                state.cached_catalog,
            );
        }
    }
    if let Some(cur_fp) = current_key_fingerprint
        && !expected_key_fingerprint.is_empty()
        && cur_fp != expected_key_fingerprint
    {
        return stale_res(
            "Pearl API key changed while refreshing models; discarded stale catalog.",
            state.cached_catalog,
        );
    }
    state.cached_catalog = Some(snapshot.clone());
    save_pearl_state(data_dir, &state)?;
    Ok(PearlCatalogCommitResult { committed: true, stale: false, reason: None, catalog: Some(snapshot) })
}

pub fn record_pearl_receipt_durable(
    data_dir: &Path,
    mut receipt: PearlUsageReceipt,
    conservative_fallback_micro_usd: u64,
    now: DateTime<Utc>,
) -> Result<PearlPersistedState, PearlError> {
    mutate_pearl_state_raw(data_dir, |state| {
        state.sync_daily_spend_for_day(now);
        let (billable, used_fallback) = match receipt.estimated_micro_usd {
            Some(v) if v > 0 => (v, false),
            _ if conservative_fallback_micro_usd > 0 => {
                receipt.estimated_micro_usd = Some(conservative_fallback_micro_usd);
                (conservative_fallback_micro_usd, true)
            }
            _ => (0, false),
        };
        if billable > 0 && receipt.timestamp.date_naive() == now.date_naive() {
            record_settled_daily_spend(&mut state.daily_spend, billable, used_fallback);
        }
        push_redacted_receipt(state, receipt);
        Ok(state.clone())
    })
}

fn record_settled_daily_spend(daily: &mut PearlDailySpendLedger, charged: u64, used_fallback: bool) {
    daily.settled_micro_usd = daily.settled_micro_usd.saturating_add(charged);
    daily.settled_turns = daily.settled_turns.saturating_add(1);
    if used_fallback {
        daily.conservative_fallback_turns = daily.conservative_fallback_turns.saturating_add(1);
    }
}

fn push_redacted_receipt(state: &mut PearlPersistedState, mut receipt: PearlUsageReceipt) {
    receipt.redacted_summary = redact_diagnostic_text(&receipt.redacted_summary);
    receipt.upstream_request_id = receipt.upstream_request_id.map(|s| redact_diagnostic_text(&s));
    state.recent_receipts.insert(0, receipt);
    state.recent_receipts.truncate(PEARL_MAX_RECEIPTS);
}

fn with_synced_pearl_state<R>(data_dir: &Path, now: DateTime<Utc>, f: impl FnOnce(PearlPersistedState) -> R) -> R {
    let _guard = lock_unpoison(pearl_state_lock());
    let mut state = load_pearl_state_raw(data_dir);
    state.sync_daily_spend_for_day(now);
    f(state)
}

fn build_spend_summary(
    state: PearlPersistedState,
    now: DateTime<Utc>,
    (active_turns, in_flight, session_settled): (usize, u64, u64),
) -> PearlSpendSummary {
    let settled = state.settled_today_micro_usd(now);
    PearlSpendSummary {
        utc_day: pearl_utc_day(now),
        settled_today_micro_usd: settled,
        in_flight_reserved_micro_usd: in_flight,
        effective_today_micro_usd: settled.saturating_add(in_flight),
        session_settled_micro_usd: session_settled,
        session_effective_micro_usd: session_settled.saturating_add(in_flight),
        active_turns,
        daily_spend: state.daily_spend,
    }
}

pub fn clear_pearl_cached_catalog(data_dir: &Path) -> Result<PearlPersistedState, PearlError> {
    mutate_pearl_state(data_dir, |state| {
        state.cached_catalog = None;
        Ok(state.clone())
    })
}

pub fn clear_pearl_receipts_preserving_spend(
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<(usize, PearlPersistedState), PearlError> {
    mutate_pearl_state_raw(data_dir, |state| {
        state.sync_daily_spend_for_day(now);
        let removed = state.recent_receipts.len();
        state.recent_receipts.clear();
        Ok((removed, state.clone()))
    })
}

pub fn pearl_active_spend_summary(data_dir: &Path, now: DateTime<Utc>) -> PearlSpendSummary {
    with_synced_pearl_state(data_dir, now, |state| {
        let totals = active_inflight_totals(&lock_unpoison(pearl_inflight_map()), &canonical_pearl_dir(data_dir));
        build_spend_summary(state, now, totals)
    })
}

pub fn pearl_reset_session_spend(data_dir: &Path, now: DateTime<Utc>) -> PearlSpendSummary {
    with_synced_pearl_state(data_dir, now, |state| {
        let key = canonical_pearl_dir(data_dir);
        let mut map = lock_unpoison(pearl_inflight_map());
        if let Some(entry) = map.get_mut(&key) {
            entry.session_settled_micro_usd = 0;
            if entry.reservations.is_empty() {
                map.remove(&key);
            }
        }
        build_spend_summary(state, now, active_inflight_totals(&map, &key))
    })
}

pub fn pearl_reserve_turn(
    data_dir: &Path,
    estimated_micro_usd: u64,
    now: DateTime<Utc>,
) -> Result<PearlTurnReservation, PearlError> {
    with_synced_pearl_state(data_dir, now, |state| {
        let settled = state.settled_today_micro_usd(now);
        let key = canonical_pearl_dir(data_dir);
        let max_conc = state.profile.effective_concurrency();
        let mut map = lock_unpoison(pearl_inflight_map());
        let (active_turns, active_reserved, session_settled) = active_inflight_totals(&map, &key);
        if active_turns >= usize::from(max_conc) {
            return Err(PearlError::ConcurrencyLimit { max: max_conc });
        }
        if let PearlSpendCapDecision::Blocked { reason } =
            check_pearl_spend_cap(&state.profile, settled.saturating_add(active_reserved), estimated_micro_usd)
        {
            return Err(PearlError::SpendCapExceeded(reason));
        }
        if state.profile.session_spend_cap_micro_usd > 0 {
            let proj = session_settled.saturating_add(active_reserved).saturating_add(estimated_micro_usd);
            if proj > state.profile.session_spend_cap_micro_usd {
                return Err(PearlError::SpendCapExceeded(format!(
                    "Projected Pearl session spend (${:.4}) exceeds session cap (${:.4}).",
                    proj as f64 / 1_000_000.0,
                    state.profile.session_spend_cap_micro_usd as f64 / 1_000_000.0
                )));
            }
        }
        let reservation_id = PEARL_RESERVATION_SEQ.fetch_add(1, Ordering::Relaxed);
        map.entry(key).or_default().reservations.insert(reservation_id, estimated_micro_usd);
        Ok(PearlTurnReservation {
            reservation_id, utc_day: pearl_utc_day(now), reserved_micro_usd: estimated_micro_usd,
            settled_today_micro_usd: settled,
            in_flight_reserved_micro_usd: active_reserved.saturating_add(estimated_micro_usd),
            active_turns: active_turns + 1,
        })
    })
}

pub fn pearl_settle_turn(
    data_dir: &Path,
    reservation_id: u64,
    receipt: Option<PearlUsageReceipt>,
    sent_to_upstream: bool,
    now: DateTime<Utc>,
) -> Result<PearlTurnSettlement, PearlError> {
    with_synced_pearl_state(data_dir, now, |mut state| {
        let key = canonical_pearl_dir(data_dir);
        let (removed, remaining_turns, remaining_in_flight) = {
            let mut map = lock_unpoison(pearl_inflight_map());
            let removed = map.get_mut(&key).and_then(|d| d.reservations.remove(&reservation_id));
            if map.get(&key).is_some_and(|d| d.reservations.is_empty() && d.session_settled_micro_usd == 0) {
                map.remove(&key);
            }
            let (turns, reserved, _) = active_inflight_totals(&map, &key);
            (removed, turns, reserved)
        };
        let build = |st: PearlPersistedState, already_settled, charged_micro_usd, used_conservative_fallback| {
            PearlTurnSettlement {
                reservation_id, already_settled, charged_micro_usd, used_conservative_fallback,
                settled_today_micro_usd: st.settled_today_micro_usd(now),
                in_flight_reserved_micro_usd: remaining_in_flight,
                active_turns: remaining_turns,
                receipt_count: st.recent_receipts.len(),
                daily_spend: st.daily_spend,
            }
        };
        let Some(reserved_micro_usd) = removed else { return Ok(build(state, true, 0, false)); };
        if !sent_to_upstream {
            return Ok(build(state, false, 0, false));
        }
        let (mut charged, mut used_fallback) = (reserved_micro_usd, true);
        if let Some(mut r) = receipt {
            match r.estimated_micro_usd {
                Some(v) if v > 0 => {
                    charged = v;
                    used_fallback = false;
                }
                _ => r.estimated_micro_usd = (charged > 0).then_some(charged),
            }
            push_redacted_receipt(&mut state, r);
        }
        if charged > 0 {
            record_settled_daily_spend(&mut state.daily_spend, charged, used_fallback);
            let mut map = lock_unpoison(pearl_inflight_map());
            let dir_entry = map.entry(key).or_default();
            dir_entry.session_settled_micro_usd = dir_entry.session_settled_micro_usd.saturating_add(charged);
        }
        save_pearl_state(data_dir, &state)?;
        Ok(build(state, false, charged, used_fallback))
    })
}

#[derive(Debug)]
pub struct PearlReservationGuard {
    data_dir: PathBuf,
    reservation_id: u64,
    reserved_micro_usd: u64,
    started_at: std::time::Instant,
    privacy_masked_count: u32,
    sent_to_upstream: bool,
    settled: bool,
}

impl PearlReservationGuard {
    pub fn reserve(data_dir: &Path, estimated_micro_usd: u64) -> Result<Self, PearlError> {
        let token = pearl_reserve_turn(data_dir, estimated_micro_usd, Utc::now())?;
        Ok(Self {
            data_dir: data_dir.to_path_buf(), reservation_id: token.reservation_id,
            reserved_micro_usd: token.reserved_micro_usd, started_at: std::time::Instant::now(),
            privacy_masked_count: 0, sent_to_upstream: false, settled: false,
        })
    }
    pub fn reservation_id(&self) -> u64 { self.reservation_id }
    pub fn reserved_micro_usd(&self) -> u64 { self.reserved_micro_usd }
    pub fn set_privacy_masked_count(&mut self, count: u32) { self.privacy_masked_count = count; }
    pub fn mark_sent(&mut self) { self.sent_to_upstream = true; }

    pub fn settle_with_receipt(&mut self, mut receipt: PearlUsageReceipt) -> Result<PearlTurnSettlement, PearlError> {
        self.sent_to_upstream = true;
        self.settled = true;
        if receipt.latency_ms.is_none() {
            receipt.latency_ms = Some(self.started_at.elapsed().as_millis().max(1) as u64);
        }
        if receipt.privacy_masked_count == 0 && self.privacy_masked_count > 0 {
            receipt.privacy_masked_count = self.privacy_masked_count;
        }
        pearl_settle_turn(&self.data_dir, self.reservation_id, Some(receipt), true, Utc::now())
    }

    pub fn release_pre_charge(&mut self) -> Result<PearlTurnSettlement, PearlError> {
        self.settled = true;
        pearl_settle_turn(&self.data_dir, self.reservation_id, None, false, Utc::now())
    }
}

impl Drop for PearlReservationGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.settled = true;
            let _ = pearl_settle_turn(&self.data_dir, self.reservation_id, None, self.sent_to_upstream, Utc::now());
        }
    }
}

/// Checks whether a real Pearl API key is present in `<data_dir>/credentials.enc`.
pub fn has_stored_pearl_api_key(data_dir: &Path) -> bool {
    let path = data_dir.join("credentials.enc");
    path.exists()
        && EncryptedCredentialStore::open(path, SecretStore::new(data_dir))
            .is_ok_and(|store| store.provider_api_key("pearl").is_some())
}

pub fn map_http_status_error(
    status: u16,
    body: &[u8],
    retry_after_secs: Option<u64>,
    requested_model: Option<&str>,
) -> PearlError {
    let raw_msg = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("HTTP {status}"));
    let msg = redact_diagnostic_text(&raw_msg);
    match status {
        300..=399 => PearlError::RedirectRefused,
        401 | 403 => PearlError::Unauthorized(msg),
        402 => PearlError::CreditExhausted(msg),
        404 => PearlError::ModelNotFound(requested_model.unwrap_or("unknown").to_string()),
        400 | 422 => PearlError::BadRequest(msg),
        429 => PearlError::RateLimited { retry_after_secs, message: msg },
        500..=599 => PearlError::UpstreamTransient { status, message: msg },
        _ => PearlError::BadRequest(msg),
    }
}

pub fn key_fingerprint_prefix(api_key: &str) -> String {
    hex::encode(&sha256(api_key.trim().as_bytes())[..6])
}
