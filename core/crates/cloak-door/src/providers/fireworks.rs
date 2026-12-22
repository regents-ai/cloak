//! Fireworks AI (`https://api.fireworks.ai/inference/v1` and `https://us.api.fireworks.ai/inference/v1`)
//! audited serverless ZDR inference adapter.

use axum::http::StatusCode;
pub use cloak_core::{
    FIREWORKS_CONSOLE_URL, FIREWORKS_DEFAULT_MODEL, FIREWORKS_DEFAULT_US_MODEL,
    FIREWORKS_GLOBAL_API_BASE, FIREWORKS_TRUST_CENTER_URL, FIREWORKS_US_API_BASE,
    FIREWORKS_ZDR_POLICY_URL, FireworksResidency, is_fireworks_first_party_model,
    resolve_fireworks_model_for_residency,
};
use serde_json::{Value, json};

use crate::{
    error::DoorFailure,
    openai_compat::{OpenAiCompatHooks, default_http_error},
};

#[derive(Debug, Clone, Default)]
pub struct FireworksHooks {
    pub residency: FireworksResidency,
}

impl OpenAiCompatHooks for FireworksHooks {
    fn provider_id(&self) -> &'static str {
        "fireworks"
    }

    fn base_url(&self) -> String {
        self.residency.base_url().into()
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj =
            super::require_json_object(body, "Fireworks request body must be a JSON object.")?;
        if obj.get("store").and_then(Value::as_bool) == Some(true) {
            return Err(DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "fireworks_store_blocked",
                "Fireworks ZDR mode blocks `store: true` so prompts are never persisted.",
            ));
        }
        obj.remove("store");
        super::set_default_model_if_missing(obj, self.residency.default_model());
        let raw_model = obj
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !is_fireworks_first_party_model(&raw_model) {
            return Err(DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "fireworks_third_party_model_blocked",
                format!(
                    "Fireworks ZDR mode blocks third-party Nexus and external router models \
                     ('{raw_model}'). Select a first-party Fireworks model \
                     (accounts/fireworks/models/... or accounts/fireworks/routers/...)."
                ),
            ));
        }
        let resolved = resolve_fireworks_model_for_residency(&raw_model, self.residency);
        if resolved != raw_model {
            obj.insert("model".into(), json!(resolved));
        }
        if obj.get("stream").and_then(Value::as_bool) == Some(true)
            && let Some(opts) = obj
                .entry("stream_options")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        {
            opts.insert("include_usage".into(), json!(true));
        }
        Ok(())
    }

    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        let val: Value = serde_json::from_slice(&body).map_err(|_| {
            DoorFailure::bad_gateway(
                "invalid_upstream_response",
                "Fireworks returned unreadable /models JSON.",
            )
        })?;
        let items = val
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| val.as_array())
            .ok_or_else(|| {
                DoorFailure::bad_gateway(
                    "invalid_upstream_response",
                    "Fireworks /models response omitted the expected data array.",
                )
            })?;
        let filtered: Vec<Value> = items
            .iter()
            .filter(|item| {
                item.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(is_fireworks_first_party_model)
            })
            .cloned()
            .collect();
        serde_json::to_vec(&json!({ "object": "list", "data": filtered }))
            .map_err(|_| DoorFailure::invalid_upstream())
    }

    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 180);
        let detail_low = detail.to_ascii_lowercase();
        let suffix = super::error_detail_suffix(&detail, 140);
        match status {
            401 => DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "fireworks_unauthorized",
                format!(
                    "Fireworks rejected your API key. Update it in Cloud AI → Fireworks{suffix}."
                ),
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "fireworks_insufficient_credits",
                format!(
                    "Fireworks prepaid credit balance is depleted. Add credits at \
                     app.fireworks.ai{suffix}."
                ),
            ),
            403 => {
                if detail_low.contains("region")
                    || detail_low.contains("location")
                    || detail_low.contains("us.api.fireworks.ai")
                {
                    DoorFailure::new(
                        StatusCode::FORBIDDEN,
                        "fireworks_residency_mismatch",
                        format!(
                            "Fireworks blocked this request under your account's Inference \
                             Location policy. Switch Residency in Cloud AI → Fireworks to US-only \
                             (us.api.fireworks.ai){suffix}."
                        ),
                    )
                } else {
                    DoorFailure::new(
                        StatusCode::FORBIDDEN,
                        "fireworks_forbidden",
                        format!(
                            "Fireworks rejected this request (HTTP 403). Check your API key and \
                             Governance settings at app.fireworks.ai{suffix}."
                        ),
                    )
                }
            }
            404 => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "fireworks_model_unavailable",
                format!(
                    "Model is unknown or unavailable on Fireworks ({}){suffix}. Refresh models \
                     for live availability.",
                    self.residency.label()
                ),
            ),
            412 => DoorFailure::new(
                StatusCode::PRECONDITION_FAILED,
                "fireworks_account_precondition",
                format!(
                    "Fireworks returned HTTP 412 (account suspended, monthly spend cap reached, \
                     or adapter unavailable){suffix}."
                ),
            ),
            429 => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "Fireworks serverless rate limit reached. Wait briefly before retrying{suffix}."
                ),
            ),
            503 => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "provider_unavailable",
                format!("Fireworks serverless capacity is temporarily unavailable{suffix}."),
            ),
            _ => default_http_error(self.provider_id(), status, body),
        }
    }
}
