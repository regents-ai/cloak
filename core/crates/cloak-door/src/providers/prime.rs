//! Prime Intellect Inference (`https://api.pinference.ai/api/v1`) provider adapter hooks.
use std::collections::BTreeMap;
use cloak_core::{PRIME_API_BASE, PrimeHostClass, SignedCatalog, parse_prime_models};
use serde_json::{Value, json};
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

#[derive(Debug, Clone)]
pub struct PrimeHooks {
    pub team_id: Option<String>,
    pub show_gateway_models: bool,
    pub fallback_catalog: Option<SignedCatalog>,
}
impl Default for PrimeHooks {
    fn default() -> Self { Self { team_id: None, show_gateway_models: true, fallback_catalog: Some(SignedCatalog::bundled()) } }
}
impl OpenAiCompatHooks for PrimeHooks {
    fn provider_id(&self) -> &'static str { "prime_inference" }
    fn base_url(&self) -> String { PRIME_API_BASE.into() }
    fn extra_headers(&self) -> BTreeMap<String, String> {
        self.team_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
            .map(|tid| BTreeMap::from([("x-prime-team-id".into(), tid.into())])).unwrap_or_default()
    }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        let created_by_id: BTreeMap<String, Value> = serde_json::from_slice::<Value>(&body).ok()
            .and_then(|v| v.get("data").and_then(Value::as_array).cloned()).into_iter().flatten()
            .filter_map(|it| Some((it.get("id")?.as_str()?.to_string(), it.get("created").or_else(|| it.get("created_at"))?.clone())))
            .collect();
        let models = parse_prime_models(&body, self.fallback_catalog.as_ref()).map_err(|e| DoorFailure::invalid_upstream().with_detail(e))?;
        let data: Vec<Value> = models.into_iter()
            .filter(|m| self.show_gateway_models || m.host_class != PrimeHostClass::PrimeGateway)
            .map(|m| {
                let mut v = json!({
                    "id": m.id, "object": "model", "name": m.display_name, "owned_by": m.owner,
                    "hostClass": m.host_class, "hostBadge": m.host_class.badge(), "contextWindow": m.context_window,
                    "maxOutputTokens": m.max_output_tokens, "supportsVision": m.supports_vision, "supportsTools": m.supports_tools,
                    "supportsReasoning": m.supports_reasoning, "metadataComplete": m.metadata_complete,
                });
                if let Some(ts) = created_by_id.get(&m.id) { v["created"] = ts.clone(); }
                if let (Some(i), Some(o)) = (m.input_micro_usd_per_million, m.output_micro_usd_per_million) {
                    v["pricing"] = json!({"input": i as f64 / 1_000_000.0, "output": o as f64 / 1_000_000.0});
                }
                v
            }).collect();
        serde_json::to_vec(&json!({"object": "list", "data": data})).map_err(|_| DoorFailure::invalid_upstream())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prime_hooks_forwards_team_id_only_when_non_empty_and_filters_gateway_models() {
        let h_none = PrimeHooks { team_id: Some("   ".into()), show_gateway_models: true, ..Default::default() };
        assert!(!h_none.extra_headers().contains_key("x-prime-team-id"));
        let h_team = PrimeHooks { team_id: Some(" team_42 ".into()), show_gateway_models: false, ..Default::default() };
        assert_eq!(h_team.extra_headers().get("x-prime-team-id").map(String::as_str), Some("team_42"));
        let live = br#"{"object":"list","data":[{"id":"intellect-3","owned_by":"prime-intellect"},{"id":"openai/gpt-5","owned_by":"openai"}]}"#;
        let only_hosted: Value = serde_json::from_slice(&h_team.normalize_models(live.to_vec()).unwrap()).unwrap();
        assert_eq!(only_hosted["data"].as_array().unwrap().len(), 1);
        assert_eq!(only_hosted["data"][0]["hostBadge"], "Prime Hosted");
        let both: Value = serde_json::from_slice(&h_none.normalize_models(live.to_vec()).unwrap()).unwrap();
        assert_eq!(both["data"].as_array().unwrap().len(), 2);
        assert_eq!(both["data"][1]["hostBadge"], "Prime Gateway");
    }
}
