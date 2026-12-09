//! AkashML (`https://api.akashml.com/v1`) direct host provider adapter.
//! Preserves honest `TransientWithErrorLogException { days: 30 }` & `VerificationStatus::None`.

use crate::openai_compat::OpenAiCompatHooks;

pub const AKASHML_API_BASE: &str = "https://api.akashml.com/v1";

#[derive(Debug, Clone, Default)]
pub struct AkashMlHooks;

impl OpenAiCompatHooks for AkashMlHooks {
    fn provider_id(&self) -> &'static str { "akashml" }
    fn base_url(&self) -> String { AKASHML_API_BASE.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{ProviderRegistry, RetentionPolicyKind, VerificationStatus};

    #[test]
    fn akashml_preserves_30_day_error_log_exception_and_unverified_status() {
        let h = AkashMlHooks;
        assert!(ProviderRegistry::bundled().validate_url(h.provider_id(), &format!("{}/chat/completions", h.base_url())).is_ok());
        let def = ProviderRegistry::bundled().get("akashml").unwrap();
        assert_eq!(def.privacy_matrix.retention_policy.kind, RetentionPolicyKind::TransientWithErrorLogException { days: 30 });
        assert_eq!(def.privacy_matrix.verification_status, VerificationStatus::None);
    }
}
