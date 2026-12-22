//! Fireworks AI (`api.fireworks.ai` / `us.api.fireworks.ai`) shared endpoint constants,
//! US-only residency selection, and strict first-party ZDR model validation.

use serde::{Deserialize, Serialize};

pub const FIREWORKS_GLOBAL_API_BASE: &str = "https://api.fireworks.ai/inference/v1";
pub const FIREWORKS_US_API_BASE: &str = "https://us.api.fireworks.ai/inference/v1";
pub const FIREWORKS_DEFAULT_MODEL: &str = "accounts/fireworks/models/deepseek-v4p1-flash-1017";
pub const FIREWORKS_DEFAULT_US_MODEL: &str =
    "accounts/fireworks/routers/deepseek-v4p1-flash-1017-us";
pub const FIREWORKS_CONSOLE_URL: &str = "https://app.fireworks.ai";
pub const FIREWORKS_ZDR_POLICY_URL: &str =
    "https://fireworks.ai/blog/what-zero-data-retention-means-at-fireworks";
pub const FIREWORKS_TRUST_CENTER_URL: &str = "https://trust.fireworks.ai";

/// Regional endpoint residency for Fireworks Serverless inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FireworksResidency {
    #[default]
    Global,
    UsOnly,
}

impl FireworksResidency {
    pub const ALL: [Self; 2] = [Self::Global, Self::UsOnly];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::UsOnly => "usOnly",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::UsOnly => "US-only",
        }
    }

    pub const fn base_url(self) -> &'static str {
        match self {
            Self::Global => FIREWORKS_GLOBAL_API_BASE,
            Self::UsOnly => FIREWORKS_US_API_BASE,
        }
    }

    pub const fn host(self) -> &'static str {
        match self {
            Self::Global => "api.fireworks.ai",
            Self::UsOnly => "us.api.fireworks.ai",
        }
    }

    pub const fn default_model(self) -> &'static str {
        match self {
            Self::Global => FIREWORKS_DEFAULT_MODEL,
            Self::UsOnly => FIREWORKS_DEFAULT_US_MODEL,
        }
    }
}

/// Returns `true` only for first-party Fireworks resource identifiers
/// (`accounts/<account>/{models,routers,deployments}/<name>`).
///
/// Rejects Nexus auto-routing (`auto`), FireRouter aliases (`firerouter/*`), and third-party
/// commercial model names (`claude-*`, `gpt-*`, `anthropic/*`, `openai/*`, etc.) whose
/// external providers are outside Fireworks' Trail of Bits serverless ZDR boundary.
pub fn is_fireworks_first_party_model(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c == '?' || c == '#')
    {
        return false;
    }
    let mut parts = trimmed.split('/');
    let Some("accounts") = parts.next() else {
        return false;
    };
    let Some(account) = parts.next().filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(kind) = parts.next() else {
        return false;
    };
    let Some(name) = parts.next().filter(|s| !s.is_empty()) else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let _ = (account, name);
    matches!(kind, "models" | "routers" | "deployments")
}

/// Maps well-known Fireworks global serverless model IDs to their official US-only serverless
/// router IDs when `FireworksResidency::UsOnly` is active; leaves already-US or custom IDs intact.
pub fn resolve_fireworks_model_for_residency(model: &str, residency: FireworksResidency) -> String {
    let trimmed = model.trim();
    if residency != FireworksResidency::UsOnly {
        return trimmed.to_owned();
    }
    match trimmed {
        "accounts/fireworks/models/kimi-k3p1-pro" => {
            "accounts/fireworks/routers/kimi-k3p1-pro-us".to_owned()
        }
        "accounts/fireworks/models/kimi-k3" => "accounts/fireworks/routers/kimi-k3-us".to_owned(),
        "accounts/fireworks/models/deepseek-v4p1-flash" => {
            "accounts/fireworks/routers/deepseek-v4p1-flash-us".to_owned()
        }
        "accounts/fireworks/models/deepseek-v4p1-flash-1017" => {
            "accounts/fireworks/routers/deepseek-v4p1-flash-1017-us".to_owned()
        }
        "accounts/fireworks/models/deepseek-v4p1-flash-1214" => {
            "accounts/fireworks/routers/deepseek-v4p1-flash-1214-us".to_owned()
        }
        "accounts/fireworks/models/glm-5p3" => "accounts/fireworks/routers/glm-5p3-us".to_owned(),
        "accounts/fireworks/models/glm-5p3-flash" => {
            "accounts/fireworks/routers/glm-5p3-flash-us".to_owned()
        }
        other => other.to_owned(),
    }
}
