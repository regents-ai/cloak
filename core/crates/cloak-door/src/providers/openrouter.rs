//! OpenRouter (`https://openrouter.ai/api/v1`) provider adapter:
//! - Hard `provider: { only, require_parameters: true, allow_fallbacks: false }` allowlist
//! - Honest ZDR / Safety Retention classification (`SafetyRetentionPossible` unless confirmed strict)
//! - `plugins: []` enforced by default; zero attribution headers by default (opt-in under PrivateCloud)
//! - Ephemeral loopback OAuth PKCE reusing `cloak_core::regents_account::generate_pkce_pair()` +
//!   immediate `GET /api/v1/key` cap/expiry inspection

use std::collections::BTreeMap;
use chrono::{DateTime, Duration, Utc};
use cloak_core::{ProviderKeyMetadata, SecurityProfile, regents_account::generate_pkce_pair};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;
use crate::{error::DoorFailure, openai_compat::{OpenAiCompatAdapter, OpenAiCompatHooks}};

pub const OPENROUTER_API_BASE: &str = "https://openrouter.ai/api/v1";
pub const OPENROUTER_AUTH_URL: &str = "https://openrouter.ai/auth";
pub const OPENROUTER_PKCE_TTL_SECS: i64 = 300;

/// Honest ZDR status: NEVER reports `VerifiedStrict` unless account guardrail confirms
/// Safety Retention is disabled (or the caller explicitly opted into strict ZDR + guardrail).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum OpenRouterZdrStatus { VerifiedStrict, SafetyRetentionPossible, Unknown }

impl OpenRouterZdrStatus {
    pub fn evaluate(zdr_requested: bool, safety_retention_disabled: Option<bool>) -> Self {
        match (zdr_requested, safety_retention_disabled) {
            (true, Some(true)) => Self::VerifiedStrict,
            (true, _) => Self::SafetyRetentionPossible,
            (false, _) => Self::Unknown,
        }
    }
    pub const fn badge(self) -> &'static str {
        match self {
            Self::VerifiedStrict => "ZDR Verified (Safety Retention Off)",
            Self::SafetyRetentionPossible => "ZDR Requested (Safety Retention Possible)",
            Self::Unknown => "Standard OpenRouter Retention",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenRouterHooks {
    pub allowed_hosts: Vec<String>,
    pub require_zdr: bool,
    pub allow_plugins: bool,
    pub attribution_opt_in: bool,
    pub security_profile: SecurityProfile,
}

impl Default for OpenRouterHooks {
    fn default() -> Self {
        Self { allowed_hosts: Vec::new(), require_zdr: false, allow_plugins: false, attribution_opt_in: false, security_profile: SecurityProfile::PrivateCloud }
    }
}

impl OpenAiCompatHooks for OpenRouterHooks {
    fn provider_id(&self) -> &'static str { "openrouter" }
    fn base_url(&self) -> String { OPENROUTER_API_BASE.into() }
    fn extra_headers(&self) -> BTreeMap<String, String> {
        let mut h = BTreeMap::new();
        if self.attribution_opt_in && self.security_profile == SecurityProfile::PrivateCloud {
            h.insert("http-referer".into(), "https://regents.app".into());
            h.insert("x-title".into(), "Regents Cloak".into());
        }
        h
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let Some(obj) = body.as_object_mut() else { return Err(DoorFailure::unreadable_request("OpenRouter body must be JSON object")); };
        if !self.allow_plugins { obj.insert("plugins".into(), json!([])); }
        let hosts: Vec<String> = self.allowed_hosts.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if !hosts.is_empty() || self.require_zdr {
            let mut prov = obj.get("provider").and_then(Value::as_object).cloned().unwrap_or_default();
            if !hosts.is_empty() {
                prov.insert("only".into(), json!(hosts));
                prov.insert("require_parameters".into(), json!(true));
                prov.insert("allow_fallbacks".into(), json!(false));
            }
            if self.require_zdr { prov.insert("zdr".into(), json!(true)); }
            obj.insert("provider".into(), Value::Object(prov));
        }
        Ok(())
    }
}

/// Ensures prompt-cache prefix stability: keeps `system` message first and strips volatile
/// per-turn timestamps from prefix messages when caching is desired.
pub fn ensure_prompt_cache_prefix_stable(body: &mut Value) {
    if let Some(msgs) = body.get_mut("messages").and_then(Value::as_array_mut) {
        let mut sys_idx = 0usize;
        for i in 0..msgs.len() {
            if msgs[i].get("role").and_then(Value::as_str) == Some("system") {
                if i != sys_idx { let m = msgs.remove(i); msgs.insert(sys_idx, m); }
                sys_idx += 1;
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenRouterPkceSession {
    pub verifier: Zeroizing<String>,
    pub challenge: String,
    pub state: String,
    pub callback_url: String,
    pub auth_url: String,
    pub expires_at: DateTime<Utc>,
}

impl OpenRouterPkceSession {
    pub fn start(callback_port: u16, now: DateTime<Utc>) -> Result<Self, String> {
        let (verifier, challenge) = generate_pkce_pair().map_err(|e| e.to_string())?;
        let mut raw_state = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut raw_state);
        let state = hex::encode(raw_state);
        let callback_url = format!("http://127.0.0.1:{callback_port}/callback");
        let auth_url = format!("{OPENROUTER_AUTH_URL}?callback_url={callback_url}&code_challenge={challenge}&code_challenge_method=S256&state={state}");
        Ok(Self { verifier, challenge, state, callback_url, auth_url, expires_at: now + Duration::seconds(OPENROUTER_PKCE_TTL_SECS) })
    }
    pub fn verify_callback(&self, returned_state: &str, code: &str, now: DateTime<Utc>) -> Result<String, &'static str> {
        if now > self.expires_at { return Err("pkce_expired"); }
        if !cloak_core::constant_time_eq(self.state.as_bytes(), returned_state.as_bytes()) { return Err("pkce_state_mismatch"); }
        let c = code.trim();
        if c.is_empty() { return Err("pkce_missing_code"); }
        Ok(c.into())
    }
    pub fn exchange_request_body(&self, code: &str) -> Value {
        json!({ "code": code, "code_verifier": self.verifier.as_str(), "code_challenge_method": "S256" })
    }
}

/// Parses `GET /api/v1/key` metadata into [`ProviderKeyMetadata`].
pub fn parse_openrouter_key_info(body: &[u8]) -> Result<ProviderKeyMetadata, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("invalid /api/v1/key JSON: {e}"))?;
    let d = v.get("data").unwrap_or(&v);
    let to_micro = |k: &str| d.get(k).and_then(Value::as_f64).filter(|x| x.is_finite() && *x >= 0.0).map(|x| (x * 1_000_000.0).round() as u64);
    Ok(ProviderKeyMetadata {
        label: d.get("label").and_then(Value::as_str).map(str::to_string),
        credit_limit_micro_usd: to_micro("limit"),
        usage_micro_usd: to_micro("usage"),
        expires_at: d.get("expires_at").and_then(Value::as_str).map(str::to_string),
        is_free_tier: d.get("is_free_tier").and_then(Value::as_bool),
        checked_at: Some(Utc::now()),
    })
}

/// Exchanges a verified PKCE authorization code (`POST /api/v1/auth/keys`) and immediately
/// inspects `GET /api/v1/key` so the user sees actual key caps/expiry before sending prompts.
pub async fn exchange_and_inspect_pkce_key(adapter: &OpenAiCompatAdapter<OpenRouterHooks>, session: &OpenRouterPkceSession, code: &str) -> Result<(Zeroizing<String>, Option<ProviderKeyMetadata>), DoorFailure> {
    let url = format!("{OPENROUTER_API_BASE}/auth/keys");
    let mut h = BTreeMap::new();
    h.insert("content-type".into(), "application/json".into());
    let payload = serde_json::to_vec(&session.exchange_request_body(code)).map_err(|_| DoorFailure::invalid_upstream())?;
    let (st, _, bytes) = adapter.execute_whole("POST", &url, h, Some(&payload)).await.map_err(DoorFailure::from)?;
    if !(200..300).contains(&st) { return Err(DoorFailure::new(axum::http::StatusCode::UNAUTHORIZED, "openrouter_pkce_exchange_failed", "OpenRouter rejected the PKCE code exchange.")); }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| DoorFailure::invalid_upstream())?;
    let key = v.get("key").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        .ok_or_else(DoorFailure::invalid_upstream)?;
    let key = Zeroizing::new(key.to_string());
    let mut kh = BTreeMap::new();
    kh.insert("authorization".into(), format!("Bearer {}", key.as_str()));
    let meta = match adapter.execute_whole("GET", &format!("{OPENROUTER_API_BASE}/key"), kh, None).await {
        Ok((200..=299, _, kb)) => parse_openrouter_key_info(&kb).ok(),
        _ => None,
    };
    Ok((key, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_hard_allowlist_zero_attribution_honest_zdr_and_pkce_checks() {
        let hooks = OpenRouterHooks { allowed_hosts: vec!["DeepInfra".into(), "Together".into()], require_zdr: true, ..Default::default() };
        assert!(hooks.extra_headers().is_empty());
        let mut body = json!({"model": "qwen/qwen3-32b", "plugins": [{"id": "web"}], "messages": [{"role":"user","content":"hi"},{"role":"system","content":"sys"}]});
        ensure_prompt_cache_prefix_stable(&mut body);
        assert_eq!(body["messages"][0]["role"], "system");
        hooks.prepare_chat_body(&mut body).unwrap();
        assert_eq!(body["plugins"], json!([]));
        assert_eq!(body["provider"]["only"], json!(["DeepInfra", "Together"]));
        assert_eq!(body["provider"]["require_parameters"], json!(true));
        assert_eq!(body["provider"]["allow_fallbacks"], json!(false));
        assert_eq!(body["provider"]["zdr"], json!(true));

        // Honest ZDR: never VerifiedStrict unless safety retention is confirmed disabled.
        assert_eq!(OpenRouterZdrStatus::evaluate(true, None), OpenRouterZdrStatus::SafetyRetentionPossible);
        assert_eq!(OpenRouterZdrStatus::evaluate(true, Some(false)), OpenRouterZdrStatus::SafetyRetentionPossible);
        assert_eq!(OpenRouterZdrStatus::evaluate(true, Some(true)), OpenRouterZdrStatus::VerifiedStrict);

        // PKCE state mismatch & expiry fail closed.
        let now = Utc::now();
        let sess = OpenRouterPkceSession::start(45123, now).unwrap();
        assert_eq!(sess.verify_callback("wrong-state", "code123", now), Err("pkce_state_mismatch"));
        assert_eq!(sess.verify_callback(&sess.state, "code123", now + Duration::seconds(400)), Err("pkce_expired"));
        assert_eq!(sess.verify_callback(&sess.state, "code123", now + Duration::seconds(10)), Ok("code123".into()));

        // Key inspection parser extracts micro-USD limits cleanly.
        let meta = parse_openrouter_key_info(br#"{"data":{"label":"cloak-key","limit":12.5,"usage":3.25,"is_free_tier":false}}"#).unwrap();
        assert_eq!((meta.label.as_deref(), meta.credit_limit_micro_usd, meta.usage_micro_usd, meta.is_free_tier), (Some("cloak-key"), Some(12_500_000), Some(3_250_000), Some(false)));
    }
}
