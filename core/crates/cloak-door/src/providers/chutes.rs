//! Chutes SN64 (`https://llm.chutes.ai/v1`) standard HTTPS provider adapter.
pub const CHUTES_API_BASE: &str = "https://llm.chutes.ai/v1";
pub const CHUTES_STANDARD_HTTPS_WARNING: &str =
    "Standard HTTPS — selecting a TEE model here does NOT enable client-side encryption.";
pub const CHUTES_WINDOWS_UNSUPPORTED_NOTE: &str =
    "Chutes Attested E2EE is available on macOS and Linux; Windows is currently unsupported.";
super::simple_compat_hooks!(ChutesStandardHttpsHooks, "chutes", CHUTES_API_BASE);
