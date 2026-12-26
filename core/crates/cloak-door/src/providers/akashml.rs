//! AkashML (`https://api.akashml.com/v1`) direct host provider adapter.
pub const AKASHML_API_BASE: &str = "https://api.akashml.com/v1";
super::simple_compat_hooks!(AkashMlHooks, "akashml", AKASHML_API_BASE);
