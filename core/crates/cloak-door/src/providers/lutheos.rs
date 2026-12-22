//! Lutheos (`https://lutheos.com/v1`) OpenAI-compatible inference adapter
//! serving abliterated and standard open-weight models with contract ZDR.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{
    error::DoorFailure,
    openai_compat::{OpenAiCompatHooks, default_http_error},
};

pub const LUTHEOS_API_BASE: &str = "https://lutheos.com/v1";
pub const LUTHEOS_DEFAULT_MODEL: &str = "deepseek-v4.1-flash-abliterated";
pub const LUTHEOS_PUBLIC_MODELS_URL: &str = "https://lutheos.com/api/models.json";
pub const LUTHEOS_DOCS_URL: &str = "https://lutheos.com/en/docs";
pub const LUTHEOS_SIGN_IN_URL: &str = "https://lutheos.com/sign-in";
pub const LUTHEOS_PRIVACY_URL: &str = "https://lutheos.com/en/privacy";

#[derive(Debug, Clone, Default)]
pub struct LutheosHooks;

impl OpenAiCompatHooks for LutheosHooks {
    fn provider_id(&self) -> &'static str {
        "lutheos"
    }

    fn base_url(&self) -> String {
        LUTHEOS_API_BASE.into()
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Lutheos request body must be a JSON object.")?;
        super::set_default_model_if_missing(obj, LUTHEOS_DEFAULT_MODEL);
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
        super::validate_models_json(body, "Lutheos", true)
    }

    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 180);
        let suffix = super::error_detail_suffix(&detail, 140);
        match status {
            401 => DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "lutheos_unauthorized",
                format!(
                    "Lutheos rejected your API key (lrsk-...). Update it in Cloud AI → \
                     Lutheos{suffix}."
                ),
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "lutheos_insufficient_credit",
                format!(
                    "Lutheos prepaid balance is depleted. Top up your account at \
                     lutheos.com{suffix}."
                ),
            ),
            429 => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "Lutheos rate or concurrency limit reached. Wait briefly before \
                     retrying{suffix}."
                ),
            ),
            502 | 503 => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "provider_unavailable",
                format!(
                    "Lutheos GPU capacity is temporarily unavailable (failed requests before \
                     output starts are not billed){suffix}."
                ),
            ),
            _ => default_http_error(self.provider_id(), status, body),
        }
    }
}
