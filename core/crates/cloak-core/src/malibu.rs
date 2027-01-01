//! Shared cross-OS Malibu (`api.malibu.tech`) public pool telemetry, live
//! schema parser (status + models alias bridge + 24h map/array stats), honest
//! disclosure evaluation, and Cloak Incognito (`127.0.0.1:8742`) agent routing
//! recipes.
//!
//! Client inference is portable across macOS, Windows, and Linux; MLX compute
//! hosting (`macprovider-cli`) remains Apple Silicon macOS only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app_platform::OwnerOnlyJournal;
use crate::integration_kit::{DirectHttpOptions, IntegrationHttp, JsonParams};
use crate::provider_registry::ProviderRegistry;
use crate::security_profile::SecurityProfile;
use crate::work_http::{read_bounded_bytes, retry_after_seconds};

pub const MALIBU_API_ORIGIN: &str = "https://api.malibu.tech";
pub const MALIBU_API_BASE: &str = "https://api.malibu.tech/v1";
pub const MALIBU_DEFAULT_MODEL: &str = "glm-5.3-flash-uncensored";
pub const MALIBU_STATUS_URL: &str = "https://api.malibu.tech/v1/status";
pub const MALIBU_MODEL_STATS_URL: &str = "https://api.malibu.tech/v1/stats/models";
pub const MALIBU_MODELS_URL: &str = "https://api.malibu.tech/v1/models";
pub const MALIBU_GITHUB_KEY_START_URL: &str = "https://api.malibu.tech/auth/github/start";
pub const MALIBU_HOST_PORTAL_URL: &str = "https://malibu.tech/host";

const MAX_TELEMETRY_BYTES: usize = 2 * 1024 * 1024;
const USDC_NOTICE: &str = concat!(
    "USDC earnings are recorded per served work on Base Mainnet (chain 8453); ",
    "payouts remain gated by coordinator beta flag (payoutsEnabled)."
);
const POINTS_NOTICE: &str = concat!(
    "MALIBU beta points track Provisional/Trusted tier progress; ",
    "held points are not released and have no withdrawals yet. No ROI or $/time claims."
);
const APP_ATTEST_NOTE: &str = concat!(
    "macOS 27+ Apple App Attest binds to Malibu.app's bundle ID; ",
    "Cloak never forges another app's attestation."
);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MalibuPoolCounts {
    #[serde(alias = "total_providers")]
    pub total_providers: u32,
    pub ready: u32,
    pub busy: u32,
    pub degraded: u32,
    pub draining: u32,
    pub unavailable: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MalibuFreeAccess {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requirement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid_alternative: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MalibuMergedModel {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_id: Option<String>,
    pub aliases: Vec<String>,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_tier: Option<String>,
    pub provider_count: u32,
    pub ready_provider_count: u32,
    pub total_slots: u32,
    pub slots_free: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    pub tools: bool,
    pub reasoning: bool,
    pub response_format: bool,
    pub vision: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_access: Option<MalibuFreeAccess>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash_verification_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_provider_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_integrity_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay_blind_chat_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_p50_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_p95_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode_tok_per_s_p50: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime_24h_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_hit_rate_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_count_24h: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MalibuDisclosureFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scoped_model_id: Option<String>,
    pub is_hardware_tee_verified: bool,
    pub hardware_attestation_status: String,
    pub provider_leg_encryption_status: String,
    pub weight_hash_status: String,
    pub compute_integrity_status: String,
    pub plaintext_boundary_status: String,
    pub app_attest_boundary: String,
    pub usdc_earnings_notice: String,
    pub malibu_points_notice: String,
}

impl Default for MalibuDisclosureFacts {
    fn default() -> Self {
        Self {
            scoped_model_id: None,
            is_hardware_tee_verified: false,
            hardware_attestation_status: "Unsupported (no hardware TEE attestation)".into(),
            provider_leg_encryption_status: concat!(
                "None or partial coordinator-to-provider leg only ",
                "(NOT client-to-provider end-to-end encryption)"
            )
            .into(),
            weight_hash_status: "Unreported (not verified)".into(),
            compute_integrity_status: "Unavailable (no cryptographic compute proof)".into(),
            plaintext_boundary_status: concat!(
                "Unavailable (serving hosts and coordinator see request plaintext; ",
                "Cloak Privacy Shield scrubs before sending)"
            )
            .into(),
            app_attest_boundary: APP_ATTEST_NOTE.into(),
            usdc_earnings_notice: USDC_NOTICE.into(),
            malibu_points_notice: POINTS_NOTICE.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MalibuPoolSnapshot {
    pub status: String,
    pub degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    pub pool: MalibuPoolCounts,
    pub models: Vec<MalibuMergedModel>,
    pub disclosures: MalibuDisclosureFacts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_retry_after_secs: Option<u64>,
    pub warnings: Vec<String>,
    pub fetched_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MalibuHarnessRecipe {
    pub id: String,
    pub label: String,
    pub snippet: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MalibuAgentRoutePlan {
    pub route: String,
    pub model_id: String,
    pub cloak_base_url: String,
    pub api_key_policy: String,
    pub allowed_by_posture: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
    pub api_key_configured: Option<bool>,
    pub privacy_shield_enabled: Option<bool>,
    pub tor_requested: bool,
    pub tor_running: bool,
    pub hosting_platform_note: String,
    pub plaintext_disclosure: String,
    pub env_snippet: String,
    pub recipes: Vec<MalibuHarnessRecipe>,
}

#[derive(Debug, Clone, Copy)]
pub struct MalibuRoutePlanInput<'a> {
    pub door_port: u16,
    pub model_id: Option<&'a str>,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub via_tor: bool,
    pub tor_running: bool,
    pub privacy_shield_enabled: Option<bool>,
    pub api_key_configured: Option<bool>,
    pub harness_filter: Option<&'a str>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WireStatus {
    status: Option<String>,
    degraded: bool,
    coordinator: Option<Value>,
    pool: MalibuPoolCounts,
    models: Vec<WireStatusModel>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct WireStatusModel {
    id: String,
    provider_count: u32,
    ready_provider_count: u32,
    total_slots: u32,
    slots_free: u32,
    max_context_tokens: Option<u64>,
    available: Option<bool>,
    tool_choice_modes: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WireStat {
    model: Option<String>,
    id: Option<String>,
    ttft_p50_ms: Option<f64>,
    ttft_p95_ms: Option<f64>,
    decode_tok_per_s_p50: Option<f64>,
    uptime_24h_pct: Option<f64>,
    cache_hit_rate_pct: Option<f64>,
    sample_count_24h: Option<u64>,
}

fn nonneg(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x >= 0.0)
}

fn pct(v: Option<f64>) -> Option<f64> {
    nonneg(v).map(|x| x.clamp(0.0, 100.0))
}

fn norm(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

fn parse_stats_map(raw: Option<&[u8]>, warnings: &mut Vec<String>) -> BTreeMap<String, WireStat> {
    let mut out = BTreeMap::new();
    let Some(bytes) = raw else {
        return out;
    };
    let Ok(val) = serde_json::from_slice::<Value>(bytes) else {
        warnings.push("stats returned unreadable JSON".into());
        return out;
    };
    if let Some(map) = val.get("models").and_then(Value::as_object) {
        for (k, v) in map {
            if let Ok(stat) = serde_json::from_value::<WireStat>(v.clone()) {
                out.insert(norm(k), stat);
            }
        }
    } else if let Some(arr) = val
        .get("models")
        .or_else(|| val.get("data"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Ok(stat) = serde_json::from_value::<WireStat>(item.clone())
                && let Some(id) = stat.model.as_deref().or(stat.id.as_deref())
            {
                out.insert(norm(id), stat);
            }
        }
    }
    out
}

fn format_provider_leg_disclosure(root: &Value) -> (String, String) {
    let hw_att = root
        .pointer("/tier1_disclosure/hardware_attestation")
        .or_else(|| root.pointer("/tier2/attestation/state"))
        .and_then(Value::as_str)
        .unwrap_or("unsupported");
    let hw_label = format!("Hardware attestation: {hw_att} (no hardware TEE verification)");
    let leg_state = root
        .pointer("/tier1_disclosure/provider_leg_encryption")
        .or_else(|| root.pointer("/tier1_disclosure/tier2/encrypted_leg/state"))
        .or_else(|| root.pointer("/tier2/encrypted_leg/state"))
        .and_then(Value::as_str)
        .unwrap_or("none");
    let leg_scope = root
        .pointer("/tier1_disclosure/tier2/encrypted_leg/scope")
        .or_else(|| root.pointer("/tier2/encrypted_leg/scope"))
        .and_then(Value::as_str)
        .unwrap_or("coordinator_to_provider_only");
    let mixed = root
        .pointer("/tier1_disclosure/tier2/encrypted_leg/mixed")
        .or_else(|| root.pointer("/tier2/encrypted_leg/mixed"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let leg_label = if leg_state.eq_ignore_ascii_case("none") {
        "Provider-leg encryption: none (plaintext to coordinator and serving host)".into()
    } else {
        let mix_note = if mixed { ", mixed providers" } else { "" };
        format!(
            "Provider-leg encryption: {leg_state} ({leg_scope}{mix_note}; \
             NOT client-to-provider E2EE; plaintext still reaches coordinator and serving host)"
        )
    };
    (hw_label, leg_label)
}

fn relay_blind_mode_of(entry: &Value) -> Option<&str> {
    entry
        .pointer("/relay_blind_request_encryption/status")
        .or_else(|| {
            entry.pointer("/relay_blind_request_encryption/endpoint_families/chat_completions/required_mode")
        })
        .and_then(Value::as_str)
}

fn format_weight_hash_for_single(model_id: Option<&str>, status: Option<&str>) -> String {
    let scope = model_id.map(|id| format!(" for '{id}'")).unwrap_or_default();
    match status {
        Some("all_verified") => format!("Weight hashes verified{scope} (model files only, not compute proof)"),
        Some(other) => format!("Weight hash status{scope}: {other}"),
        None => format!("Weight hashes unreported{scope} (not verified)"),
    }
}

fn format_compute_status(status: Option<&str>) -> String {
    match status {
        None | Some("unavailable") => "Unavailable (weight hashes do not prove honest compute)".into(),
        Some(other) => format!("Compute integrity: {other} (unverified by Cloak)"),
    }
}

fn format_relay_blind_status(mode: Option<&str>) -> String {
    match mode {
        None => concat!(
            "Relay-blind unreported (serving hosts and relays see plaintext; ",
            "Cloak Privacy Shield scrubs prompts before sending)"
        )
        .into(),
        Some(m) if m.contains("unavailable") || m.contains("unsupported") => concat!(
            "Relay-blind unavailable on direct API (serving hosts see plaintext; ",
            "Cloak Privacy Shield scrubs prompts before sending)"
        )
        .into(),
        Some(m) => format!(
            "Relay-blind request-only ({m}; responses remain visible to relays and serving hosts still see plaintext)"
        ),
    }
}

/// Evaluates Malibu disclosures either strictly for one exact `selected_model_id` or as an
/// order-independent aggregate across the full `/v1/models` catalog (never picking the first
/// non-missing row across heterogeneous models and never promoting partial leg encryption to TEE).
pub fn evaluate_disclosures_for_model(
    models: Option<&Value>,
    selected_model_id: Option<&str>,
) -> MalibuDisclosureFacts {
    let Some(root) = models else {
        return MalibuDisclosureFacts::default();
    };
    let (hardware_attestation_status, provider_leg_encryption_status) = format_provider_leg_disclosure(root);
    let entries = root.get("data").and_then(Value::as_array);
    if let Some(target) = selected_model_id.map(str::trim).filter(|s| !s.is_empty()) {
        let matched = entries
            .and_then(|arr| {
                arr.iter()
                    .find(|m| m.get("id").and_then(Value::as_str).is_some_and(|id| id.eq_ignore_ascii_case(target)))
            });
        let (hash_raw, compute_raw, relay_raw) = match matched {
            Some(m) => (
                m.pointer("/hash_verification/status").and_then(Value::as_str),
                m.pointer("/compute_integrity/status").and_then(Value::as_str),
                relay_blind_mode_of(m),
            ),
            None => (None, None, None),
        };
        return MalibuDisclosureFacts {
            scoped_model_id: Some(target.to_string()),
            is_hardware_tee_verified: false,
            hardware_attestation_status,
            provider_leg_encryption_status,
            weight_hash_status: format_weight_hash_for_single(Some(target), hash_raw),
            compute_integrity_status: format_compute_status(compute_raw),
            plaintext_boundary_status: format_relay_blind_status(relay_raw),
            app_attest_boundary: APP_ATTEST_NOTE.into(),
            usdc_earnings_notice: USDC_NOTICE.into(),
            malibu_points_notice: POINTS_NOTICE.into(),
        };
    }

    let total = entries.map_or(0, Vec::len);
    let (mut verified_n, mut failed_n, mut other_n, mut unreported_n) = (0usize, 0usize, 0usize, 0usize);
    let (mut compute_reported_n, mut relay_avail_n) = (0usize, 0usize);
    for m in entries.into_iter().flatten() {
        match m.pointer("/hash_verification/status").and_then(Value::as_str) {
            Some("all_verified") => verified_n += 1,
            Some(s) if s.contains("fail") || s.contains("mismatch") => failed_n += 1,
            Some(_) => other_n += 1,
            None => unreported_n += 1,
        }
        if m.pointer("/compute_integrity/status")
            .and_then(Value::as_str)
            .is_some_and(|s| s != "unavailable")
        {
            compute_reported_n += 1;
        }
        if relay_blind_mode_of(m).is_some_and(|s| !s.contains("unavailable") && !s.contains("unsupported")) {
            relay_avail_n += 1;
        }
    }
    let weight_hash_status = if total == 0 {
        format_weight_hash_for_single(None, root.pointer("/hash_verification/status").and_then(Value::as_str))
    } else if failed_n > 0 {
        format!(
            "Weight hash mismatch/failure on {failed_n} of {total} models ({verified_n} all_verified, {unreported_n} unreported)"
        )
    } else if verified_n == total && other_n == 0 {
        format!("Weight hashes verified for all {total} model(s) (model files only, not compute proof)")
    } else if verified_n > 0 || other_n > 0 {
        format!(
            "Weight hashes: {verified_n} of {total} models report all_verified ({unreported_n} unreported, not verified; model files only)"
        )
    } else {
        format!("Weight hashes unreported across all {total} models (not verified)")
    };
    let compute_integrity_status = if compute_reported_n == 0 {
        format_compute_status(root.pointer("/compute_integrity/status").and_then(Value::as_str))
    } else {
        format!("Compute integrity reported on {compute_reported_n} of {total} models (unverified by Cloak)")
    };
    let plaintext_boundary_status = if relay_avail_n == 0 {
        format_relay_blind_status(Some("required_unavailable"))
    } else {
        format!(
            "Relay-blind request-only advertised on {relay_avail_n} of {total} models \
             (responses visible to relays; serving hosts still see plaintext)"
        )
    };
    MalibuDisclosureFacts {
        scoped_model_id: None,
        is_hardware_tee_verified: false,
        hardware_attestation_status,
        provider_leg_encryption_status,
        weight_hash_status,
        compute_integrity_status,
        plaintext_boundary_status,
        app_attest_boundary: APP_ATTEST_NOTE.into(),
        usdc_earnings_notice: USDC_NOTICE.into(),
        malibu_points_notice: POINTS_NOTICE.into(),
    }
}

fn evaluate_disclosures(models: Option<&Value>) -> MalibuDisclosureFacts {
    evaluate_disclosures_for_model(models, None)
}

impl MalibuPoolSnapshot {
    /// Returns disclosures scoped strictly to one exact model ID from this snapshot
    /// (never transferring another model's hash or relay-blind status).
    pub fn disclosures_for_model(&self, model_id: &str) -> MalibuDisclosureFacts {
        let target = model_id.trim();
        let matched = self.models.iter().find(|m| m.id.eq_ignore_ascii_case(target));
        MalibuDisclosureFacts {
            scoped_model_id: Some(target.to_string()),
            is_hardware_tee_verified: false,
            hardware_attestation_status: self.disclosures.hardware_attestation_status.clone(),
            provider_leg_encryption_status: self.disclosures.provider_leg_encryption_status.clone(),
            weight_hash_status: format_weight_hash_for_single(
                Some(target),
                matched.and_then(|m| m.hash_verification_status.as_deref()),
            ),
            compute_integrity_status: format_compute_status(
                matched.and_then(|m| m.compute_integrity_status.as_deref()),
            ),
            plaintext_boundary_status: format_relay_blind_status(
                matched.and_then(|m| m.relay_blind_chat_mode.as_deref()),
            ),
            app_attest_boundary: self.disclosures.app_attest_boundary.clone(),
            usdc_earnings_notice: self.disclosures.usdc_earnings_notice.clone(),
            malibu_points_notice: self.disclosures.malibu_points_notice.clone(),
        }
    }
}

fn find_stat<'a>(
    stats: &'a BTreeMap<String, WireStat>,
    canonical: &str,
    status_id: Option<&str>,
    aliases: &[String],
) -> Option<&'a WireStat> {
    stats
        .get(&norm(canonical))
        .or_else(|| status_id.and_then(|s| stats.get(&norm(s))))
        .or_else(|| aliases.iter().find_map(|a| stats.get(&norm(a))))
        .or_else(|| {
            let tail = status_id?.rsplit('/').next().map(norm)?;
            stats
                .iter()
                .find(|(k, _)| !k.is_empty() && tail.starts_with(*k))
                .map(|(_, v)| v)
        })
}

fn apply_stat(model: &mut MalibuMergedModel, stat: Option<&WireStat>) {
    if let Some(s) = stat {
        model.ttft_p50_ms = nonneg(s.ttft_p50_ms);
        model.ttft_p95_ms = nonneg(s.ttft_p95_ms);
        model.decode_tok_per_s_p50 = nonneg(s.decode_tok_per_s_p50);
        model.uptime_24h_pct = pct(s.uptime_24h_pct);
        model.cache_hit_rate_pct = pct(s.cache_hit_rate_pct);
        model.sample_count_24h = s.sample_count_24h;
    }
}

fn parse_free_access(entry: &Value) -> Option<MalibuFreeAccess> {
    let fa = entry.get("free_access")?;
    if fa.is_null() || fa == &Value::Bool(false) {
        return None;
    }
    let str_of = |k: &str| fa.get(k).and_then(Value::as_str).map(str::to_string);
    Some(MalibuFreeAccess {
        tier: str_of("tier").or_else(|| str_of("plan")),
        requirement: str_of("requirement").or_else(|| str_of("entitlement")),
        paid_alternative: str_of("paid_alternative"),
        daily_tokens: fa.get("daily_tokens").and_then(Value::as_u64),
    })
}

/// Parses and merges live Malibu `/v1/status`, `/v1/stats/models`, and `/v1/models`
/// payloads, bridging HF repo IDs from `/v1/status` to canonical IDs and 24h stats.
pub fn parse_malibu_pool_snapshot(
    status_json: Option<&[u8]>,
    stats_json: Option<&[u8]>,
    models_json: Option<&[u8]>,
    mut warnings: Vec<String>,
    rate_limit_retry_after_secs: Option<u64>,
    fetched_at: String,
) -> MalibuPoolSnapshot {
    let status_wire: Option<WireStatus> = status_json.and_then(|b| {
        serde_json::from_slice(b).ok().or_else(|| {
            warnings.push("status returned unreadable JSON".into());
            None
        })
    });
    let stats_map = parse_stats_map(stats_json, &mut warnings);
    let models_val: Option<Value> = models_json.and_then(|b| {
        serde_json::from_slice::<Value>(b)
            .ok()
            .filter(Value::is_object)
            .or_else(|| {
                warnings.push("models returned unreadable JSON".into());
                None
            })
    });
    let disclosures = evaluate_disclosures(models_val.as_ref());

    let status_list = status_wire
        .as_ref()
        .map(|s| s.models.clone())
        .unwrap_or_default();
    let status_by_key: BTreeMap<String, &WireStatusModel> =
        status_list.iter().map(|sm| (norm(&sm.id), sm)).collect();

    let mut merged = Vec::new();
    let mut matched = BTreeSet::new();

    if let Some(arr) = models_val.as_ref().and_then(|v| v.get("data").and_then(Value::as_array)) {
        for entry in arr {
            let jp = JsonParams(entry);
            let Some(id) = jp.opt_str_raw("id") else { continue };
            let aliases = jp.str_vec("aliases");
            let routed = entry.get("routed").and_then(Value::as_bool);
            let key = norm(id);
            // Only join Apple Silicon pool telemetry on exact ID or explicit alias match,
            // and never join local pool status onto externally routed (`routed: true`) models.
            let joined = if routed == Some(true) || key.is_empty() {
                None
            } else {
                status_by_key
                    .get(&key)
                    .copied()
                    .or_else(|| aliases.iter().find_map(|a| status_by_key.get(&norm(a)).copied()))
            };
            let sid = joined.map(|s| s.id.clone());
            if let Some(ref s) = sid {
                matched.insert(norm(s));
            }
            let u32_of = |ptr: &str| entry.pointer(ptr).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
            let cap_bool = |ptr: &str| entry.pointer(ptr).and_then(Value::as_bool).unwrap_or(false);
            let total_slots = joined.map_or(u32_of("/total_slots").unwrap_or(0), |s| s.total_slots);
            let provider_count = joined.map_or(u32_of("/provider_count").unwrap_or(0), |s| s.provider_count);
            let catalog_available = entry.get("available").and_then(Value::as_bool);
            let pool_available = joined.and_then(|s| s.available);
            let ready = joined.map_or(if catalog_available == Some(true) { provider_count } else { 0 }, |s| {
                s.ready_provider_count
            });
            let available = if routed == Some(true) {
                catalog_available == Some(true)
            } else if catalog_available == Some(false) || pool_available == Some(false) {
                false
            } else {
                catalog_available == Some(true) || (catalog_available.is_none() && pool_available == Some(true))
            };
            // Live exact-ID context limit takes priority; status join may narrow it, never widen it.
            let exact_ctx = jp
                .opt_u64("max_context_tokens")
                .or_else(|| jp.opt_u64("context_length"))
                .or_else(|| entry.pointer("/capabilities/max_context_tokens").and_then(Value::as_u64));
            let max_context_tokens = match (exact_ctx, joined.and_then(|s| s.max_context_tokens)) {
                (Some(live), Some(st)) => Some(live.min(st)),
                (Some(live), None) => Some(live),
                (None, Some(st)) => Some(st),
                (None, None) => None,
            };
            let reasoning_efforts = entry
                .pointer("/capabilities/reasoning_efforts")
                .or_else(|| entry.get("reasoning_efforts"))
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let mut row = MalibuMergedModel {
                id: id.to_string(),
                status_id: sid.clone(),
                aliases: aliases.clone(),
                available,
                catalog_available,
                pool_available,
                routed,
                owned_by: jp.opt_str_raw("owned_by").map(str::to_string),
                verification_tier: jp.opt_str_raw("verification_tier").map(str::to_string),
                provider_count,
                ready_provider_count: ready,
                total_slots,
                slots_free: joined.map_or(0, |s| s.slots_free.min(total_slots)),
                max_context_tokens,
                max_output_tokens: jp
                    .opt_u64("max_output_tokens")
                    .or_else(|| entry.pointer("/capabilities/max_output_tokens").and_then(Value::as_u64)),
                tools: cap_bool("/capabilities/tools"),
                reasoning: cap_bool("/capabilities/reasoning"),
                response_format: cap_bool("/capabilities/response_format"),
                vision: cap_bool("/capabilities/vision"),
                reasoning_efforts,
                free_access: parse_free_access(entry),
                hash_verification_status: entry
                    .pointer("/hash_verification/status")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                verified_provider_count: u32_of("/hash_verification/verified_provider_count")
                    .or_else(|| u32_of("/hash_verification/verified_count")),
                compute_integrity_status: entry
                    .pointer("/compute_integrity/status")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                relay_blind_chat_mode: relay_blind_mode_of(entry).map(str::to_string),
                ..Default::default()
            };
            apply_stat(&mut row, find_stat(&stats_map, id, sid.as_deref(), &aliases));
            merged.push(row);
        }
    }

    for sm in &status_list {
        if matched.contains(&norm(&sm.id)) {
            continue;
        }
        let mut row = MalibuMergedModel {
            id: sm.id.clone(),
            status_id: Some(sm.id.clone()),
            available: sm.available.unwrap_or(sm.ready_provider_count > 0),
            provider_count: sm.provider_count,
            ready_provider_count: sm.ready_provider_count,
            total_slots: sm.total_slots,
            slots_free: sm.slots_free.min(sm.total_slots),
            max_context_tokens: sm.max_context_tokens,
            tools: !sm.tool_choice_modes.is_empty(),
            ..Default::default()
        };
        apply_stat(&mut row, find_stat(&stats_map, &sm.id, Some(&sm.id), &[]));
        merged.push(row);
    }

    merged.sort_by(|a, b| {
        b.available
            .cmp(&a.available)
            .then_with(|| b.slots_free.cmp(&a.slots_free))
            .then_with(|| a.id.cmp(&b.id))
    });

    MalibuPoolSnapshot {
        status: status_wire
            .as_ref()
            .and_then(|s| s.status.clone())
            .unwrap_or_else(|| "unknown".into()),
        degraded: status_wire.as_ref().is_some_and(|s| s.degraded),
        checked_at: status_wire.as_ref().and_then(|s| {
            s.coordinator
                .as_ref()?
                .get("checked_at")?
                .as_str()
                .map(str::to_string)
        }),
        pool: status_wire.map(|s| s.pool).unwrap_or_default(),
        models: merged,
        disclosures,
        rate_limit_retry_after_secs,
        warnings,
        fetched_at,
    }
}

/// Fetches live Malibu pool telemetry (`/v1/status`, `/v1/stats/models`, `/v1/models`)
/// under strict posture, origin-pin, no-redirect, Tor, and byte-cap invariants.
pub async fn fetch_malibu_pool_snapshot(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
) -> Result<MalibuPoolSnapshot, String> {
    if offline_session_enforced {
        return Err("Offline Session is active — Malibu telemetry is paused.".into());
    }
    if profile != SecurityProfile::PrivateCloud {
        return Err(
            "Malibu requires Cloud allowed (All modes). Disabled under Local only and zkAPI only."
                .into(),
        );
    }
    let reg = ProviderRegistry::bundled();
    for url in [MALIBU_STATUS_URL, MALIBU_MODEL_STATS_URL, MALIBU_MODELS_URL] {
        reg.validate_url("malibu", url)
            .map_err(|e| format!("Origin check blocked Malibu telemetry URL: {e}"))?;
    }

    let client = if via_tor {
        let proxy_url = validate_tor_socks_proxy(tor_socks_proxy)?;
        IntegrationHttp::tor_from_proxy_url(
            proxy_url,
            Duration::from_secs(20),
            Some(Duration::from_secs(15)),
            None,
            None,
            false,
        )
    } else {
        IntegrationHttp::build_direct(DirectHttpOptions {
            timeout: Duration::from_secs(20),
            connect_timeout: Some(Duration::from_secs(15)),
            referer: false,
            ..Default::default()
        })
        .map_err(|e| e.to_string())
    }
    .map_err(|e| format!("Could not initialize Malibu HTTP client: {e}"))?;

    async fn get_one(client: &Client, url: &str) -> Result<(u16, Option<u64>, Vec<u8>), String> {
        let mut resp = client
            .get(url)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("network error: {e}"))?;
        let status = resp.status().as_u16();
        let retry_after = retry_after_seconds(resp.headers());
        if (300..400).contains(&status) {
            return Err("redirect refused (origin-pinned transport)".into());
        }
        let body = read_bounded_bytes(&mut resp, MAX_TELEMETRY_BYTES)
            .await
            .map_err(|_| "response exceeded 2 MiB safety cap or failed to read".to_string())?;
        Ok((status, retry_after, body))
    }

    let (st_r, stats_r, mod_r) = tokio::join!(
        get_one(&client, MALIBU_STATUS_URL),
        get_one(&client, MALIBU_MODEL_STATS_URL),
        get_one(&client, MALIBU_MODELS_URL),
    );
    let (mut warnings, mut retry_after) = (Vec::new(), None::<u64>);
    let mut take = |res: Result<(u16, Option<u64>, Vec<u8>), String>, name: &str| match res {
        Ok((429, ra, _)) => {
            let secs = ra.unwrap_or(60);
            retry_after = Some(retry_after.map_or(secs, |cur| cur.max(secs)));
            warnings.push(format!("{name} rate limited (HTTP 429, wait {secs}s)"));
            None
        }
        Ok((code, _, body)) if (200..300).contains(&code) => Some(body),
        Ok((code, _, _)) => {
            warnings.push(format!("{name} returned HTTP {code}"));
            None
        }
        Err(err) => {
            warnings.push(format!("{name} unavailable ({err})"));
            None
        }
    };

    let (st_b, stats_b, mod_b) = (
        take(st_r, "status"),
        take(stats_r, "stats"),
        take(mod_r, "models"),
    );
    if st_b.is_none() && stats_b.is_none() && mod_b.is_none() {
        return Err(warnings.join("; "));
    }
    Ok(parse_malibu_pool_snapshot(
        st_b.as_deref(),
        stats_b.as_deref(),
        mod_b.as_deref(),
        warnings,
        retry_after,
        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    ))
}

/// Strictly side-effect-free read of the cached Malibu pool snapshot (never creates files).
pub fn load_cached_malibu_pool_snapshot(data_dir: &Path) -> Option<MalibuPoolSnapshot> {
    let path = data_dir.join("malibu").join("pool_cache.json");
    if !path.is_file() {
        return None;
    }
    OwnerOnlyJournal::<MalibuPoolSnapshot>::new(path)
        .load_read_only()
        .ok()
        .filter(|s| !s.fetched_at.is_empty())
}

/// Persists a freshly fetched Malibu pool snapshot atomically with owner-only permissions.
pub fn save_cached_malibu_pool_snapshot(
    data_dir: &Path,
    snapshot: &MalibuPoolSnapshot,
) -> Result<(), String> {
    let path = data_dir.join("malibu").join("pool_cache.json");
    OwnerOnlyJournal::<MalibuPoolSnapshot>::new(path)
        .mutate(|slot| {
            *slot = snapshot.clone();
            Ok(())
        })
        .map_err(|e| e.to_string())
}

const MAX_MALIBU_MODEL_ID_LEN: usize = 160;

fn validate_tor_socks_proxy(tor_socks_proxy: Option<&str>) -> Result<&str, String> {
    let proxy_url = tor_socks_proxy
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "Tor routing is enabled for Malibu, and Tor is stopped. Start Tor or disable Tor routing."
                .to_string()
        })?;
    let rest = proxy_url.strip_prefix("socks5h://").ok_or_else(|| {
        "Tor proxy must use socks5h:// so DNS lookups stay inside Tor.".to_string()
    })?;
    if rest.trim().is_empty() {
        return Err("Tor proxy must include a host after socks5h://.".to_string());
    }
    Ok(proxy_url)
}

/// Validates an explicitly provided Malibu model ID without silently falling back to a static default.
pub fn validate_explicit_malibu_model_id(raw: Option<&str>) -> Result<String, String> {
    raw.map(|s| s.trim_matches([' ', '\t']))
        .filter(|m| {
            !m.is_empty()
                && m.len() <= MAX_MALIBU_MODEL_ID_LEN
                && *m != "cloak-local"
                && m.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_' | b':' | b'/' | b'@' | b'-')
                })
        })
        .map(str::to_string)
        .ok_or_else(|| {
            "Choose an explicit available Malibu model ID before sending (no automatic default substitution).".into()
        })
}

/// Checks whether `model_id` is explicitly available in `snapshot` without silently redirecting
/// to a paid alternative or a static default model.
pub fn check_malibu_model_ready<'a>(
    snapshot: &'a MalibuPoolSnapshot,
    model_id: &str,
) -> Result<&'a MalibuMergedModel, String> {
    let target = model_id.trim();
    let model = snapshot
        .models
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(target))
        .ok_or_else(|| {
            format!(
                "Malibu model '{target}' is not in the live catalog (it may have been removed or require a different entitlement)."
            )
        })?;
    if !model.available {
        let detail = if model.pool_available == Some(false) || (model.total_slots > 0 && model.slots_free == 0) {
            "no free host slots right now"
        } else if model.catalog_available.is_none() {
            "availability is unreported"
        } else {
            "marked unavailable in live catalog"
        };
        return Err(format!("Malibu model '{target}' cannot be called right now ({detail})."));
    }
    Ok(model)
}

/// Sanitizes a model ID with a strict ASCII allowlist before interpolating into shell/TOML snippets.
pub fn sanitize_malibu_model_id(raw: Option<&str>) -> String {
    validate_explicit_malibu_model_id(raw).unwrap_or_else(|_| MALIBU_DEFAULT_MODEL.to_string())
}

/// Builds a secret-free Cloak Incognito (`127.0.0.1:<port>/v1`) coding-agent routing plan.
pub fn build_malibu_agent_route_plan(input: MalibuRoutePlanInput<'_>) -> MalibuAgentRoutePlan {
    let model = sanitize_malibu_model_id(input.model_id);
    let base_url = format!("http://127.0.0.1:{}/v1", input.door_port);
    let block_reason = if input.offline_session_enforced {
        Some("Offline Session is active — disable Offline Session to reach Malibu.".into())
    } else if input.profile != SecurityProfile::PrivateCloud {
        Some("Malibu requires Cloud allowed (All modes). Switch Security Profile first.".into())
    } else if input.via_tor && !input.tor_running {
        Some(
            "Tor routing is enabled for Malibu and Tor is stopped. Start Tor or turn off Tor routing."
                .into(),
        )
    } else {
        None
    };

    let env_snippet = format!(
        "export OPENAI_BASE_URL=\"{base_url}\"\nexport OPENAI_API_KEY=\"<Cloak Connected App token>\"\nexport OPENAI_MODEL=\"{model}\""
    );
    let all_recipes = vec![
        MalibuHarnessRecipe {
            id: "openai-env".into(),
            label: "Any OpenAI-Compatible Agent".into(),
            snippet: env_snippet.clone(),
            note: "Routes through Cloak Incognito with Privacy Shield scrubbing before prompts reach Malibu.".into(),
        },
        MalibuHarnessRecipe {
            id: "codex".into(),
            label: "Codex CLI".into(),
            snippet: format!(
                concat!(
                    "[model_providers.cloak_malibu]\nname = \"Cloak (Malibu)\"\n",
                    "base_url = \"{base}\"\nenv_key = \"CLOAK_APP_KEY\"\nwire_api = \"chat\"\n\n",
                    "model_provider = \"cloak_malibu\"\nmodel = \"{model}\""
                ),
                base = base_url,
                model = model
            ),
            note: "Keep mp_... only in Cloak's OS Keychain/Keyring; pass a scoped Cloak Connected App token.".into(),
        },
        MalibuHarnessRecipe {
            id: "cline-cursor".into(),
            label: "Cursor / Cline / Continue".into(),
            snippet: format!(
                "Base URL: {base_url}\nAPI Key: <Cloak Connected App token>\nModel: {model}"
            ),
            note: "Uses Cloak spend caps, durable receipts, and sticky prompt cache without exposing your Malibu key.".into(),
        },
    ];
    let recipes = input
        .harness_filter
        .map(norm)
        .filter(|s| !s.is_empty())
        .map(|f| {
            let hits: Vec<_> = all_recipes
                .iter()
                .filter(|r| norm(&r.id).contains(&f) || norm(&r.label).contains(&f))
                .cloned()
                .collect();
            if hits.is_empty() {
                all_recipes.clone()
            } else {
                hits
            }
        })
        .unwrap_or(all_recipes);

    MalibuAgentRoutePlan {
        route: "malibu".into(),
        model_id: model,
        cloak_base_url: base_url,
        api_key_policy: concat!(
            "Keep your Malibu mp_... key inside Cloak's Keychain/Keyring; ",
            "agents authenticate only with a scoped Cloak token."
        )
        .into(),
        allowed_by_posture: block_reason.is_none(),
        block_reason,
        api_key_configured: input.api_key_configured,
        privacy_shield_enabled: input.privacy_shield_enabled,
        tor_requested: input.via_tor,
        tor_running: input.tor_running,
        hosting_platform_note: concat!(
            "Malibu Cloud Client works on macOS, Windows, and Linux; ",
            "Apple Silicon MLX hosting is macOS-only."
        )
        .into(),
        plaintext_disclosure: concat!(
            "Serving Malibu hosts and coordinator read prompt plaintext. Weight-hash verification is ",
            "model-specific (unreported on routed models), compute proofs and hardware TEE attestation ",
            "are unavailable, and any provider-leg encryption covers coordinator-to-provider only (not client E2EE). ",
            "Privacy Shield scrubs before sending."
        )
        .into(),
        env_snippet,
        recipes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_malibu_map_stats_aliases_and_nested_disclosures() {
        let status = br#"{
            "status": "up",
            "degraded": false,
            "coordinator": { "status": "up", "checked_at": "2026-12-16T08:53:01Z" },
            "pool": { "total_providers": 5, "ready": 3, "busy": 2, "degraded": 0, "draining": 0, "unavailable": 0 },
            "models": [
                {
                    "id": "Solstice-AI/GLM-5.3-Flash-UNCENSORED-mlx-oQ4e-DFlash2",
                    "provider_count": 1,
                    "ready_provider_count": 1,
                    "total_slots": 8,
                    "slots_free": 1,
                    "max_context_tokens": 200000,
                    "available": true
                }
            ]
        }"#;
        let stats = br#"{
            "window_seconds": 86400,
            "models": {
                "glm-5.3-flash-uncensored": {
                    "ttft_p50_ms": 5990,
                    "ttft_p95_ms": 88020,
                    "decode_tok_per_s_p50": 1000,
                    "uptime_24h_pct": 78.29,
                    "cache_hit_rate_pct": 73.76,
                    "sample_count_24h": 129
                }
            }
        }"#;
        let models = br#"{
            "data": [
                {
                    "id": "glm-5.3-flash-uncensored",
                    "aliases": ["Solstice-AI/GLM-5.3-Flash-UNCENSORED-mlx-oQ4e-DFlash2"],
                    "available": true,
                    "provider_count": 1,
                    "total_slots": 8,
                    "max_context_tokens": 200000,
                    "max_output_tokens": 65536,
                    "capabilities": { "tools": true, "reasoning": true, "response_format": true, "vision": false },
                    "hash_verification": { "status": "all_verified", "verified_provider_count": 1 },
                    "compute_integrity": { "status": "unavailable" },
                    "relay_blind_request_encryption": {
                        "endpoint_families": { "chat_completions": { "required_mode": "required_unavailable" } }
                    }
                }
            ]
        }"#;

        let snap = parse_malibu_pool_snapshot(
            Some(status),
            Some(stats),
            Some(models),
            Vec::new(),
            None,
            "2026-12-16T08:55:00Z".into(),
        );
        assert_eq!(snap.status, "up");
        assert_eq!(snap.pool.ready, 3);
        assert_eq!(snap.models.len(), 1);
        let m = &snap.models[0];
        assert_eq!(m.id, "glm-5.3-flash-uncensored");
        assert_eq!(
            m.status_id.as_deref(),
            Some("Solstice-AI/GLM-5.3-Flash-UNCENSORED-mlx-oQ4e-DFlash2")
        );
        assert_eq!(m.slots_free, 1);
        assert_eq!(m.total_slots, 8);
        assert_eq!(m.ttft_p50_ms, Some(5990.0));
        assert_eq!(m.decode_tok_per_s_p50, Some(1000.0));
        assert_eq!(m.cache_hit_rate_pct, Some(73.76));
        assert_eq!(m.verified_provider_count, Some(1));
        assert!(m.tools && m.reasoning && m.response_format && !m.vision);
        assert!(!snap.disclosures.is_hardware_tee_verified);
        assert!(
            snap.disclosures
                .weight_hash_status
                .contains("Weight hashes verified")
        );
        assert!(
            snap.disclosures
                .compute_integrity_status
                .contains("do not prove honest compute")
        );
        assert!(
            snap.disclosures
                .plaintext_boundary_status
                .contains("serving hosts see plaintext")
        );
    }

    #[test]
    fn parses_legacy_array_stats_and_clamps_bad_numbers() {
        let stats = br#"{"models":[{"model":"qwen3-8b","ttft_p50_ms":-10,"uptime_24h_pct":142.5,"cache_hit_rate_pct":-5}]}"#;
        let status = br#"{"status":"ok","pool":{"ready":1,"total_providers":1},"models":[{"id":"qwen3-8b","slots_free":9,"total_slots":4,"ready_provider_count":1,"provider_count":1,"available":true}]}"#;
        let snap = parse_malibu_pool_snapshot(
            Some(status),
            Some(stats),
            None,
            Vec::new(),
            None,
            "2026-12-16T09:00:00Z".into(),
        );
        assert_eq!(snap.models.len(), 1);
        let m = &snap.models[0];
        assert_eq!(m.slots_free, 4);
        assert_eq!(m.ttft_p50_ms, None);
        assert_eq!(m.uptime_24h_pct, Some(100.0));
        assert_eq!(m.cache_hit_rate_pct, None);
    }

    #[test]
    fn route_plan_blocks_offline_and_non_cloud_postures_and_never_embeds_raw_key() {
        let blocked = build_malibu_agent_route_plan(MalibuRoutePlanInput {
            door_port: 8742,
            model_id: Some("cloak-local"),
            profile: SecurityProfile::AnonCloud,
            offline_session_enforced: false,
            via_tor: false,
            tor_running: false,
            privacy_shield_enabled: Some(true),
            api_key_configured: Some(false),
            harness_filter: None,
        });
        assert!(!blocked.allowed_by_posture);
        assert_eq!(blocked.model_id, MALIBU_DEFAULT_MODEL);
        assert_eq!(blocked.privacy_shield_enabled, Some(true));
        assert_eq!(blocked.api_key_configured, Some(false));
        assert!(blocked.block_reason.is_some());

        let tor_blocked = build_malibu_agent_route_plan(MalibuRoutePlanInput {
            door_port: 8742,
            model_id: Some("glm-5.3-flash-uncensored"),
            profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            via_tor: true,
            tor_running: false,
            privacy_shield_enabled: None,
            api_key_configured: None,
            harness_filter: Some("codex"),
        });
        assert!(!tor_blocked.allowed_by_posture);
        assert_eq!(tor_blocked.privacy_shield_enabled, None);
        assert_eq!(tor_blocked.api_key_configured, None);
        assert_eq!(tor_blocked.recipes.len(), 1);
        assert_eq!(tor_blocked.recipes[0].id, "codex");
    }

    #[test]
    fn sanitize_model_id_rejects_shell_and_toml_injection_and_oversized_inputs() {
        assert_eq!(
            sanitize_malibu_model_id(Some("  zai-org/GLM-5.3-Flash:free@v1_0.1  ")),
            "zai-org/GLM-5.3-Flash:free@v1_0.1"
        );
        let max_valid = "a".repeat(MAX_MALIBU_MODEL_ID_LEN);
        assert_eq!(sanitize_malibu_model_id(Some(&max_valid)), max_valid);

        let too_long = "a".repeat(MAX_MALIBU_MODEL_ID_LEN + 1);
        for bad in [
            "",
            "   ",
            "cloak-local",
            "glm\"; rm -rf / #",
            "glm$(id)",
            "glm`id`",
            "glm\\nmodel",
            "glm\nexport EVIL=1",
            "glm\n",
            "glm\revil",
            "glm with space",
            "glm\x00null",
            &too_long,
        ] {
            assert_eq!(
                sanitize_malibu_model_id(Some(bad)),
                MALIBU_DEFAULT_MODEL,
                "expected fallback for {bad:?}"
            );
            let plan = build_malibu_agent_route_plan(MalibuRoutePlanInput {
                door_port: 8742,
                model_id: Some(bad),
                profile: SecurityProfile::PrivateCloud,
                offline_session_enforced: false,
                via_tor: false,
                tor_running: false,
                privacy_shield_enabled: None,
                api_key_configured: None,
                harness_filter: None,
            });
            assert_eq!(plan.model_id, MALIBU_DEFAULT_MODEL);
            assert!(
                plan.env_snippet
                    .contains(&format!("OPENAI_MODEL=\"{MALIBU_DEFAULT_MODEL}\""))
            );
            let codex = plan.recipes.iter().find(|r| r.id == "codex").unwrap();
            assert!(
                codex
                    .snippet
                    .contains(&format!("model = \"{MALIBU_DEFAULT_MODEL}\""))
            );
        }
    }

    #[test]
    fn empty_keys_never_prefix_match_and_tor_proxy_requires_socks5h() {
        let status =
            br#"{"status":"ok","models":[{"id":"org/alpha-7b","total_slots":4,"slots_free":2}]}"#;
        let stats = br#"{"models":{"":{"ttft_p50_ms":999}}}"#;
        let models = br#"{"data":[{"id":""},{"id":"org/alpha-7b"}]}"#;
        let snap = parse_malibu_pool_snapshot(
            Some(status),
            Some(stats),
            Some(models),
            Vec::new(),
            None,
            "2026-12-17T00:00:00Z".into(),
        );
        let empty = snap.models.iter().find(|m| m.id.is_empty()).unwrap();
        assert_eq!(empty.slots_free, 0);
        assert_eq!(empty.status_id, None);
        let alpha = snap.models.iter().find(|m| m.id == "org/alpha-7b").unwrap();
        assert_eq!(alpha.slots_free, 2);
        assert_eq!(alpha.ttft_p50_ms, None);

        assert_eq!(
            validate_tor_socks_proxy(Some("socks5h://127.0.0.1:9050")),
            Ok("socks5h://127.0.0.1:9050")
        );
        for bad in [
            None,
            Some(""),
            Some("socks5://127.0.0.1:9050"),
            Some("http://127.0.0.1:8080"),
            Some("socks5h://"),
            Some("socks5h://   "),
        ] {
            assert!(
                validate_tor_socks_proxy(bad).is_err(),
                "expected err for {bad:?}"
            );
        }
    }
}
