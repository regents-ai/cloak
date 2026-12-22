//! Morph (`https://api.morphllm.com/v1`) OpenAI-compatible inference adapter
//! for fast open-weight coding models and approved uncensored/abliterated models.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{
    error::DoorFailure,
    openai_compat::{OpenAiCompatHooks, default_http_error},
};

pub const MORPH_API_BASE: &str = "https://api.morphllm.com/v1";
pub const MORPH_DEFAULT_MODEL: &str = "morph-dsv41flash-1214";
pub const MORPH_PUBLIC_MODELS_URL: &str = "https://www.morphllm.com/api/models/json";
pub const MORPH_DOCS_URL: &str = "https://docs.morphllm.com/quickstart";
pub const MORPH_DASHBOARD_URL: &str = "https://morphllm.com/dashboard/api-keys";
pub const MORPH_PRIVILEGED_ACCESS_URL: &str = "https://www.morphllm.com/privileged-access";

#[derive(Debug, Clone, Default)]
pub struct MorphHooks;

impl OpenAiCompatHooks for MorphHooks {
    fn provider_id(&self) -> &'static str {
        "morph"
    }

    fn base_url(&self) -> String {
        MORPH_API_BASE.into()
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Morph request body must be a JSON object.")?;
        super::set_default_model_if_missing(obj, MORPH_DEFAULT_MODEL);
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
        super::validate_models_json(body, "Morph", true)
    }

    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 180);
        let low = detail.to_ascii_lowercase();
        let suffix = super::error_detail_suffix(&detail, 140);
        match status {
            401 => DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "morph_unauthorized",
                format!("Morph rejected your API key. Update it in Cloud AI → Morph{suffix}."),
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "morph_insufficient_credits",
                format!(
                    "Morph prepaid credit balance is depleted. Top up credits at \
                     morphllm.com/dashboard{suffix}."
                ),
            ),
            403 => {
                if low.contains("privileged")
                    || low.contains("abliterated")
                    || low.contains("uncensored")
                {
                    DoorFailure::new(
                        StatusCode::FORBIDDEN,
                        "morph_privileged_access_required",
                        format!(
                            "Morph requires organization approval for uncensored/abliterated \
                             models. Request access at morphllm.com/privileged-access{suffix}."
                        ),
                    )
                } else {
                    DoorFailure::new(
                        StatusCode::FORBIDDEN,
                        "morph_forbidden",
                        format!(
                            "Morph rejected this request (HTTP 403). Check your key permissions \
                             or privileged-access status at morphllm.com{suffix}."
                        ),
                    )
                }
            }
            429 => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "Morph rate limit, budget limit, or capacity cap reached. Wait briefly \
                     before retrying{suffix}."
                ),
            ),
            502 | 503 => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "provider_unavailable",
                format!("Morph inference capacity is temporarily unavailable{suffix}."),
            ),
            _ => default_http_error(self.provider_id(), status, body),
        }
    }
}
