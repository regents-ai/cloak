//! Pearl Inference Platform (`https://inference.pearlresearch.ai/v1` & Enterprise EU/Custom) adapter.
use axum::http::StatusCode;
use cloak_core::{
    PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PearlConnectionProfile, PearlResidency,
    map_http_status_error, sanitize_pearl_chat_body, validate_custom_base_url, validate_pearl_endpoint_for_residency,
};
use serde_json::Value;
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

#[derive(Debug, Clone, Default)]
pub struct PearlHooks {
    pub residency: PearlResidency,
    pub custom_base_url: Option<String>,
}
impl PearlHooks {
    pub fn connection_profile(&self) -> PearlConnectionProfile {
        PearlConnectionProfile { residency: self.residency, custom_base_url: self.custom_base_url.clone(), ..Default::default() }
    }
}
impl OpenAiCompatHooks for PearlHooks {
    fn provider_id(&self) -> &'static str { "pearl" }
    fn base_url(&self) -> String {
        match self.residency {
            PearlResidency::Global => PEARL_GLOBAL_BASE_URL.into(),
            PearlResidency::EnterpriseEu => PEARL_EU_BASE_URL.into(),
            PearlResidency::EnterpriseCustom => self.custom_base_url.as_deref()
                .and_then(|u| validate_custom_base_url(u).ok()).unwrap_or_default(),
        }
    }
    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        validate_pearl_endpoint_for_residency(&self.connection_profile(), url)
            .map(|_| ()).map_err(|e| DoorFailure::forbidden(e.code(), e.to_string()))
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        sanitize_pearl_chat_body(body).map_err(|e| DoorFailure::bad_request(e.code(), e.to_string()))
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let e = map_http_status_error(status, body, None, None);
        DoorFailure::from_u16(e.http_status(), StatusCode::BAD_GATEWAY, e.code(), e.to_string())
    }
}
