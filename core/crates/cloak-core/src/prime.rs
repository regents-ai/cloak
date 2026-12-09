//! Prime Intellect Inference (`https://api.pinference.ai/api/v1`) catalog parsing, provenance
//! classification (`PrimeHosted` vs `PrimeGateway` vs `Unknown`), and conservative defaults.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{provider_catalog::SignedCatalog, provider_registry::ProviderRegistry};

pub const PRIME_API_ORIGIN: &str = "https://api.pinference.ai";
pub const PRIME_API_BASE: &str = "https://api.pinference.ai/api/v1";
pub const PRIME_ALLOWED_HEADERS: &[&str] = &["authorization", "content-type", "accept", "x-prime-team-id"];
pub const PRIME_LOCAL_SPEND_CAP_DISCLAIMER: &str = "This cap is enforced locally by Regents Cloak. Prime Inference API keys do not expose an automatic remote spend cap; review billing in your Prime Intellect account.";
pub const PRIME_DEFAULT_CONTEXT_WINDOW: u32 = 8_192;
pub const PRIME_DEFAULT_MAX_OUTPUT_TOKENS: u32 = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum PrimeHostClass { PrimeHosted, PrimeGateway, Unknown }

impl PrimeHostClass {
    pub const fn badge(self) -> &'static str {
        match self { Self::PrimeHosted => "Prime Hosted", Self::PrimeGateway => "Prime Gateway", Self::Unknown => "Unverified Host" }
    }
    pub const fn as_str(self) -> &'static str {
        match self { Self::PrimeHosted => "prime_hosted", Self::PrimeGateway => "prime_gateway", Self::Unknown => "unknown" }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrimeCatalogModel {
    pub id: String, pub display_name: String, pub owner: Option<String>,
    pub host_class: PrimeHostClass,
    pub context_window: u32, pub max_output_tokens: u32,
    pub supports_vision: bool, pub supports_tools: bool, pub supports_reasoning: bool,
    pub metadata_complete: bool,
    pub input_micro_usd_per_million: Option<u64>,
    pub output_micro_usd_per_million: Option<u64>,
    pub cached_input_micro_usd_per_million: Option<u64>,
}

pub fn is_allowed_prime_url(raw: &str) -> bool {
    ProviderRegistry::bundled().validate_url("prime_inference", raw).is_ok()
}

fn classify_host(id: &str, owner: Option<&str>, entry: &Value, cat_class: Option<&str>) -> PrimeHostClass {
    if entry.get("gateway").and_then(Value::as_bool) == Some(true)
        || entry.get("is_gateway").and_then(Value::as_bool) == Some(true)
    { return PrimeHostClass::PrimeGateway; }
    let explicit = entry.get("host_class").or_else(|| entry.get("hostClass"))
        .or_else(|| entry.get("hosting")).and_then(Value::as_str).or(cat_class);
    if let Some(tag) = explicit {
        let l = tag.trim().to_ascii_lowercase();
        if matches!(l.as_str(), "prime_hosted" | "primehosted" | "direct" | "native") { return PrimeHostClass::PrimeHosted; }
        if matches!(l.as_str(), "prime_gateway" | "primegateway" | "gateway" | "routed" | "third_party") { return PrimeHostClass::PrimeGateway; }
    }
    if let Some(o) = owner {
        let ol = o.trim().to_ascii_lowercase();
        if matches!(ol.as_str(), "prime" | "prime-intellect" | "prime_intellect" | "pinference") {
            return PrimeHostClass::PrimeHosted;
        }
        if matches!(ol.as_str(), "openai" | "anthropic" | "google" | "x-ai" | "xai" | "cohere" | "mistralai" | "perplexity") {
            return PrimeHostClass::PrimeGateway;
        }
    }
    let id_l = id.to_ascii_lowercase();
    if ["openai/", "anthropic/", "google/", "x-ai/", "cohere/", "perplexity/"].iter().any(|p| id_l.starts_with(p)) {
        return PrimeHostClass::PrimeGateway;
    }
    PrimeHostClass::Unknown
}

fn usd_to_micro(v: Option<&Value>) -> Option<u64> {
    let f = v.and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()))?;
    (f.is_finite() && f >= 0.0).then_some((f * 1_000_000.0).round() as u64)
}

/// Parses live `GET /api/v1/models` from Prime Inference. Live `/models` is authoritative for
/// availability; optional `SignedCatalog` enriches missing metadata while conservative defaults
/// apply whenever metadata is incomplete (`8K` context, `4K` output, vision/tools/reasoning `false`).
pub fn parse_prime_models(body: &[u8], fallback_catalog: Option<&SignedCatalog>) -> Result<Vec<PrimeCatalogModel>, String> {
    let root: Value = serde_json::from_slice(body).map_err(|e| format!("invalid prime /models JSON: {e}"))?;
    let data = root.get("data").and_then(Value::as_array).ok_or_else(|| "prime /models missing data array".to_string())?;
    let mut out = Vec::with_capacity(data.len());
    for entry in data {
        let Some(id) = entry.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue; };
        let cat = fallback_catalog.and_then(|c| c.model_for("prime_inference", id));
        let owner = entry.get("owned_by").or_else(|| entry.get("owner")).and_then(Value::as_str).map(str::to_string);
        let host_class = classify_host(id, owner.as_deref(), entry, cat.and_then(|c| c.host_class.as_deref()));
        let live_ctx = entry.get("context_length").or_else(|| entry.get("context_window")).and_then(Value::as_u64).map(|v| v as u32);
        let live_out = entry.get("max_output_tokens").or_else(|| entry.get("max_completion_tokens")).and_then(Value::as_u64).map(|v| v as u32);
        let caps = entry.get("capabilities");
        let cap_bool = |k: &str| caps.and_then(|c| c.get(k)).or_else(|| entry.get(k)).and_then(Value::as_bool);
        let f_micro = |opt: Option<f64>| opt.filter(|f| f.is_finite() && *f >= 0.0).map(|f| (f * 1_000_000.0).round() as u64);
        let pricing = entry.get("pricing");
        let in_p = usd_to_micro(pricing.and_then(|p| p.get("input"))).or_else(|| f_micro(cat.and_then(|c| c.pricing.as_ref()?.input_usd_per_mtok)));
        let out_p = usd_to_micro(pricing.and_then(|p| p.get("output"))).or_else(|| f_micro(cat.and_then(|c| c.pricing.as_ref()?.output_usd_per_mtok)));
        let cached_p = usd_to_micro(pricing.and_then(|p| p.get("cached_input"))).or_else(|| f_micro(cat.and_then(|c| c.pricing.as_ref()?.cached_input_usd_per_mtok)));
        let metadata_complete = (live_ctx.is_some() || cat.is_some_and(|c| c.context_window > 0))
            && in_p.is_some() && out_p.is_some() && host_class != PrimeHostClass::Unknown;
        out.push(PrimeCatalogModel {
            id: id.into(),
            display_name: entry.get("name").and_then(Value::as_str).or_else(|| cat.map(|c| c.display_name.as_str())).unwrap_or(id).into(),
            owner, host_class,
            context_window: live_ctx.or_else(|| cat.filter(|c| c.context_window > 0).map(|c| c.context_window as u32)).unwrap_or(PRIME_DEFAULT_CONTEXT_WINDOW),
            max_output_tokens: live_out.or_else(|| cat.filter(|c| c.max_output > 0).map(|c| c.max_output as u32)).unwrap_or(PRIME_DEFAULT_MAX_OUTPUT_TOKENS),
            supports_vision: cap_bool("vision").or_else(|| cap_bool("supports_vision")).or_else(|| cat.map(|c| c.modalities.iter().any(|m| m.eq_ignore_ascii_case("image") || m.eq_ignore_ascii_case("vision")))).unwrap_or(false),
            supports_tools: cap_bool("tools").or_else(|| cap_bool("supports_tools")).or_else(|| cat.map(|c| c.tools)).unwrap_or(false),
            supports_reasoning: cap_bool("reasoning").or_else(|| cap_bool("supports_reasoning")).or_else(|| cat.map(|c| c.reasoning)).unwrap_or(false),
            metadata_complete, input_micro_usd_per_million: in_p, output_micro_usd_per_million: out_p, cached_input_micro_usd_per_million: cached_p,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_catalog::SignedCatalog;

    #[test]
    fn prime_url_allowlist_and_provenance_classification_and_conservative_defaults() {
        assert!(is_allowed_prime_url("https://api.pinference.ai/api/v1/models"));
        assert!(is_allowed_prime_url("https://api.pinference.ai/api/v1/chat/completions"));
        assert!(!is_allowed_prime_url("https://api.pinference.ai/api/v1/../admin"));
        assert!(!is_allowed_prime_url("https://evil.example/api/v1/models"));

        let cat = SignedCatalog::bundled();
        let live = br#"{"object":"list","data":[
            {"id":"qwen/qwen3-235b-a22b","owned_by":"prime-intellect"},
            {"id":"anthropic/claude-sonnet-4","owned_by":"anthropic"},
            {"id":"mystery-model-9b"}
        ]}"#;
        let parsed = parse_prime_models(live, Some(&cat)).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].host_class, PrimeHostClass::PrimeHosted);
        assert!(parsed[0].metadata_complete);
        assert_eq!(parsed[1].host_class, PrimeHostClass::PrimeGateway);
        assert_ne!(parsed[1].host_class, PrimeHostClass::PrimeHosted);
        assert_eq!(parsed[2].host_class, PrimeHostClass::Unknown);
        assert!(!parsed[2].metadata_complete);
        assert_eq!((parsed[2].context_window, parsed[2].max_output_tokens, parsed[2].supports_vision, parsed[2].supports_tools), (8_192, 4_096, false, false));
    }
}
