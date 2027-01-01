//! Malibu (`https://api.malibu.tech/v1`) Apple Silicon provider pool adapter.
use std::collections::BTreeMap;
use std::path::Path;
use axum::http::StatusCode;
use cloak_core::{
    SecurityProfile, check_malibu_model_ready, load_cached_malibu_pool_snapshot,
    validate_explicit_malibu_model_id,
};
use serde_json::{Value, json};
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

pub const MALIBU_API_BASE: &str = "https://api.malibu.tech/v1";
pub const MALIBU_DEFAULT_MODEL: &str = "glm-5.3-flash-uncensored";

#[derive(Debug, Clone)]
pub struct MalibuHooks {
    pub attribution_opt_in: bool,
    pub security_profile: SecurityProfile,
    pub conversation_id: Option<String>,
}
impl Default for MalibuHooks {
    fn default() -> Self {
        Self { attribution_opt_in: false, security_profile: SecurityProfile::LocalOnly, conversation_id: None }
    }
}

/// Validates an outbound Malibu chat request against an explicit model ID and cached live pool
/// state before any upstream POST (never silently mapping removed or unavailable SKUs to a paid
/// alternative or static default).
pub fn preflight_malibu_chat_model(data_dir: Option<&Path>, body: &Value) -> Result<(), DoorFailure> {
    let model = validate_explicit_malibu_model_id(body.get("model").and_then(Value::as_str))
        .map_err(|msg| DoorFailure::bad_request("chat_model_required", msg))?;
    if let Some(snap) = data_dir.and_then(load_cached_malibu_pool_snapshot) {
        check_malibu_model_ready(&snap, &model)
            .map_err(|msg| DoorFailure::unavailable("malibu_model_unavailable", msg))?;
    }
    Ok(())
}

impl OpenAiCompatHooks for MalibuHooks {
    fn provider_id(&self) -> &'static str { "malibu" }
    fn base_url(&self) -> String { MALIBU_API_BASE.into() }
    fn extra_headers(&self) -> BTreeMap<String, String> {
        let mut h = super::attribution_headers(self.attribution_opt_in, self.security_profile, &[("x-cloak-referral", "regents-cloak")]);
        if let Some(conv) = self.conversation_id.as_deref()
            .map(|r| r.chars().filter(|c| c.is_ascii_graphic() && !matches!(c, '\r' | '\n')).take(128).collect::<String>())
            .filter(|s| !s.is_empty())
        {
            h.insert("x-macprovider-conversation".into(), conv);
        }
        h
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Malibu request body must be a JSON object.")?;
        super::set_default_model_if_missing(obj, MALIBU_DEFAULT_MODEL);
        match obj.get("n") {
            None | Some(Value::Null) => { obj.insert("n".into(), json!(1)); }
            Some(v) if v.as_u64() == Some(1) => {}
            Some(_) => return Err(DoorFailure::bad_request("malibu_unsupported_n", "Malibu only supports n = 1 per completion request.")),
        }
        Ok(())
    }
    fn normalize_models(&self, raw: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        let validated = super::validate_models_json(raw, "Malibu", false)?;
        let Ok(val) = serde_json::from_slice::<Value>(&validated) else {
            return Ok(validated);
        };
        if val.get("data").and_then(Value::as_array).is_none() {
            return Ok(validated);
        }
        // Only advertise models explicitly marked available:true in live /v1/models
        // (excludes available:false and unknown-availability meta-aliases such as malibu/auto).
        super::chat_models_only(&validated, |row| {
            row.get("available").and_then(Value::as_bool) == Some(true)
        })
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
        let is_quota = status == 429 && lower.contains("quota_exhausted");
        let is_slots_busy = status == 429 && lower.contains("plan_slots_busy");
        let (st, code, msg) = match status {
            401 | 403 => (StatusCode::UNAUTHORIZED, "malibu_unauthorized",
                "Malibu rejected your API key (mp_...). Replace it in Cloud AI → Malibu."),
            402 => (StatusCode::PAYMENT_REQUIRED, "malibu_insufficient_balance",
                "Malibu account balance is insufficient for this model. Check your Malibu credits or plan entitlement."),
            404 => (StatusCode::NOT_FOUND, "model_not_found",
                "Malibu does not currently serve this model (it may be unavailable, removed, or require another plan)."),
            429 if is_slots_busy => (StatusCode::TOO_MANY_REQUESTS, "malibu_plan_slots_busy",
                "Malibu plan slots are busy right now. Honor Retry-After before retrying."),
            429 if is_quota => (StatusCode::TOO_MANY_REQUESTS, "malibu_quota_exhausted",
                "Malibu quota or free allowance for this model is exhausted. Wait for reset, check your entitlement, or switch providers."),
            429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Malibu rate limit reached. Wait a moment before retrying."),
            503 => (StatusCode::SERVICE_UNAVAILABLE, "malibu_no_ready_host",
                "No Malibu host has a free slot for this model right now. Retry shortly or switch providers."),
            _ => return DoorFailure::bad_gateway(
                "malibu_upstream_error", "Malibu could not complete the request right now. Try again shortly.",
            ).with_detail(format!("Malibu returned HTTP {status}")),
        };
        DoorFailure::new(st, code, msg)
    }
}
