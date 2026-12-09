//! DeepInfra (`https://api.deepinfra.com/v1/openai`) direct host provider adapter.

use crate::openai_compat::OpenAiCompatHooks;

pub const DEEPINFRA_API_BASE: &str = "https://api.deepinfra.com/v1/openai";

#[derive(Debug, Clone, Default)]
pub struct DeepInfraHooks;

impl OpenAiCompatHooks for DeepInfraHooks {
    fn provider_id(&self) -> &'static str { "deepinfra" }
    fn base_url(&self) -> String { DEEPINFRA_API_BASE.into() }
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
