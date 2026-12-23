//! AkashML (`https://api.akashml.com/v1`) direct host provider adapter.
pub const AKASHML_API_BASE: &str = "https://api.akashml.com/v1";
super::simple_compat_hooks!(AkashMlHooks, "akashml", AKASHML_API_BASE);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai_compat::OpenAiCompatHooks;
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
