//! Dolphin Network (`https://lighthouse.dphn.ai/run/text-v/v1`) decentralized inference adapter.
use axum::http::StatusCode;
pub use cloak_core::{
    DOLPHIN_API_BASE, DOLPHIN_DEFAULT_MODEL, DOLPHIN_METRICS_MODELS_URL, DOLPHIN_METRICS_STATS_URL,
    DolphinModelMetric, DolphinPoolStats, parse_dolphin_models_metrics, parse_dolphin_pool_stats,
};
use serde_json::{Value, json};

use crate::{
    error::DoorFailure,
    openai_compat::{OpenAiCompatHooks, default_http_error},
};

#[derive(Debug, Clone, Default)]
pub struct DolphinHooks;

impl OpenAiCompatHooks for DolphinHooks {
    fn provider_id(&self) -> &'static str {
        "dolphin"
    }

    fn base_url(&self) -> String {
        DOLPHIN_API_BASE.into()
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Dolphin request body must be a JSON object.")?;
        super::set_default_model_if_missing(obj, DOLPHIN_DEFAULT_MODEL);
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
                "Dolphin returned unreadable /models JSON.",
            )
        })?;
        if val.get("data").and_then(Value::as_array).is_some() {
            return Ok(body);
        }
        if let Some(arr) = val.as_array() {
            return serde_json::to_vec(&json!({ "object": "list", "data": arr }))
                .map_err(|_| DoorFailure::invalid_upstream());
        }
        Err(DoorFailure::bad_gateway(
            "invalid_upstream_response",
            "Dolphin /models response omitted the expected data array.",
        ))
    }

    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 180);
        let suffix = super::error_detail_suffix(&detail, 140);
        match status {
            401 => DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "dolphin_unauthorized",
                format!("Dolphin rejected your API key. Update it in Cloud AI → Dolphin{suffix}."),
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "dolphin_insufficient_credits",
                format!(
                    "Dolphin credit balance is insufficient. Check Credit Balance or redeem a \
                     coupon at app.dphn.ai{suffix}."
                ),
            ),
            404 => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "dolphin_model_offline",
                format!(
                    "Model is unknown or currently offline on Dolphin. Refresh models for live \
                     availability{suffix}."
                ),
            ),
            429 => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "Dolphin rate limit reached. Wait for Retry-After before retrying{suffix}."
                ),
            ),
            _ => default_http_error(self.provider_id(), status, body),
        }
    }
}
