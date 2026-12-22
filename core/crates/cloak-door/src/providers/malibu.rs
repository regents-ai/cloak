//! Malibu (`https://api.malibu.tech/v1`) Apple Silicon provider pool adapter.
use std::collections::BTreeMap;
use axum::http::StatusCode;
use cloak_core::SecurityProfile;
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
    fn normalize_models(&self, raw: Vec<u8>) -> Result<Vec<u8>, DoorFailure> { super::validate_models_json(raw, "Malibu", false) }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let is_quota = status == 429 && String::from_utf8_lossy(body).to_ascii_lowercase().contains("quota_exhausted");
        let (st, code, msg) = match status {
            401 | 403 => (StatusCode::UNAUTHORIZED, "malibu_unauthorized",
                "Malibu rejected your API key (mp_...). Replace it in Cloud AI → Malibu."),
            404 => (StatusCode::NOT_FOUND, "model_not_found", "Malibu has no ready Apple Silicon providers for this model right now."),
            429 if is_quota => (StatusCode::TOO_MANY_REQUESTS, "malibu_quota_exhausted",
                "Malibu daily free quota (1M tokens/day on GLM 5.3 Flash Uncensored) is exhausted. Wait for reset or switch providers."),
            429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Malibu rate limit reached. Wait a moment before retrying."),
            503 => (StatusCode::SERVICE_UNAVAILABLE, "malibu_no_ready_host",
                "No Malibu Apple Silicon hosts have a free slot right now. Retry shortly or switch providers."),
            _ => return DoorFailure::bad_gateway(
                "malibu_upstream_error", "Malibu could not complete the request right now. Try again shortly.",
            ).with_detail(format!("Malibu returned HTTP {status}")),
        };
        DoorFailure::new(st, code, msg)
    }
}
