//! DeepInfra (`https://api.deepinfra.com/v1/openai`) direct host provider adapter.
use serde_json::{Value, json};
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

pub const DEEPINFRA_API_BASE: &str = "https://api.deepinfra.com/v1/openai";
pub const DEEPINFRA_THIRD_PARTY_BADGE: &str = "Third-party (not direct ZDR)";

#[derive(Debug, Clone, Default)]
pub struct DeepInfraHooks;

fn is_third_party_model(id: &str, owner: Option<&str>) -> bool {
    let id_l = id.trim().to_ascii_lowercase();
    ["openai/", "anthropic/", "google/gemini", "x-ai/", "cohere/", "perplexity/"].iter().any(|p| id_l.starts_with(p))
        || matches!(owner.map(|o| o.trim().to_ascii_lowercase()).as_deref(),
            Some("openai" | "anthropic" | "google" | "x-ai" | "xai" | "cohere" | "perplexity"))
}
impl OpenAiCompatHooks for DeepInfraHooks {
    fn provider_id(&self) -> &'static str { "deepinfra" }
    fn base_url(&self) -> String { DEEPINFRA_API_BASE.into() }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        let mut root: Value = serde_json::from_slice(&body).map_err(|_| DoorFailure::invalid_upstream())?;
        for item in root.get_mut("data").and_then(Value::as_array_mut).into_iter().flatten() {
            if is_third_party_model(item.get("id").and_then(Value::as_str).unwrap_or(""), item.get("owned_by").and_then(Value::as_str))
                && let Some(obj) = item.as_object_mut()
            {
                obj.insert("thirdPartyRouted".into(), json!(true));
                obj.insert("hostBadge".into(), json!(DEEPINFRA_THIRD_PARTY_BADGE));
            }
        }
        serde_json::to_vec(&root).map_err(|_| DoorFailure::invalid_upstream())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{PlaintextAccess, ProviderRegistry};

    #[test]
    fn deepinfra_origin_and_serving_host_only_matrix() {
        let h = DeepInfraHooks;
        assert!(ProviderRegistry::bundled().validate_url(h.provider_id(), &format!("{}/chat/completions", h.base_url())).is_ok());
        let def = ProviderRegistry::bundled().get("deepinfra").unwrap();
        assert_eq!(def.privacy_matrix.plaintext_access, PlaintextAccess::ServingHostOnly);
    }
}
