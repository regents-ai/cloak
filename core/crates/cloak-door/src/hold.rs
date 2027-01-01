//! Paid request spending hold sizing, output-token capping, and token/cost settlement.

use cloak_core::DoorRoute;
use serde_json::Value;
use crate::chat_stream::VeniceCost;
use crate::error::DoorFailure;

const FALLBACK_INPUT_PER_MILLION_USD: f64 = 5.0;
const FALLBACK_OUTPUT_PER_MILLION_USD: f64 = 15.0;
const DEFAULT_UNBOUNDED_OUTPUT_TOKENS: u64 = 4_096;
const MIN_ALLOWED_OUTPUT_TOKENS: u64 = 64;
const MAX_CAPPED_OUTPUT_TOKENS: u64 = 16_384;
pub const MIN_HOLD_MICRO_USD: u64 = 50_000;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Pricing {
    protocol_cap_micro_usd: Option<u64>,
    input_per_million_usd: Option<f64>,
    output_per_million_usd: Option<f64>,
    min_output_tokens: Option<u64>,
    input_bound: Option<u64>,
}

fn parse_rate_val(v: &Value) -> Option<f64> {
    let num = |x: &Value| x.as_f64().or_else(|| x.as_str()?.parse().ok());
    num(v).or_else(|| num(v.get("usd")?))
}

impl Pricing {
    pub fn in_list(list: &[u8], model: &str) -> Option<Self> {
        Self::for_request(list, model, None)
    }

    pub fn for_request(list: &[u8], model: &str, input_bound: Option<u64>) -> Option<Self> {
        let root: Value = serde_json::from_slice(list).ok()?;
        let entry = root.get("data")?.as_array()?.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(model))?;
        let protocol_cap_micro_usd = entry.get("oaRequestLimitMicroUsd").and_then(|c| c.as_u64().or_else(|| c.as_str()?.parse().ok()));
        let min_output_tokens = input_bound.and_then(|_| entry.get("min_output_tokens")?.as_u64());
        // For byte-bounded requests, reserve at the highest rate the input can reach.
        let tiers = entry["pricing_tiers"].as_array().into_iter().flatten().filter(|tier| {
            tier["above_input_tokens"].as_u64().zip(input_bound).is_some_and(|(limit, n)| n > limit)
        });
        let sources = [entry.get("pricing"), entry.get("model_spec").and_then(|s| s.get("pricing"))];
        let rate = |key: &str| {
            let base = sources.into_iter().flatten().find_map(|p| parse_rate_val(p.get(key)?));
            base.into_iter()
                .chain(tiers.clone().filter_map(|tier| parse_rate_val(&tier["pricing"][key])))
                .filter(|v| v.is_finite() && *v >= 0.0)
                .reduce(f64::max)
        };
        let has_override_container = [
            "overrides",
            "pricing_overrides",
            "scheduled_overrides",
            "schedule",
            "windows",
        ]
        .iter()
        .any(|k| {
            entry.get(*k).is_some()
                || entry.get("pricing").and_then(|p| p.get(*k)).is_some()
        });
        let sched = has_override_container
            .then(|| cloak_core::orbio::service::parse_gateway_max_mtok_pricing(entry));
        let input = rate("input")
            .or_else(|| rate("prompt").map(|p| p * 1_000_000.0))
            .into_iter()
            .chain(sched.and_then(|s| s.max_input_usd_per_mtok))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .reduce(f64::max);
        let output = rate("output")
            .or_else(|| rate("completion").map(|c| c * 1_000_000.0))
            .into_iter()
            .chain(sched.and_then(|s| s.max_output_usd_per_mtok))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .reduce(f64::max);
        (protocol_cap_micro_usd.is_some() || min_output_tokens.is_some() || input.is_some() || output.is_some())
            .then_some(Self {
                protocol_cap_micro_usd, min_output_tokens, input_bound,
                input_per_million_usd: input, output_per_million_usd: output,
            })
    }
    /// An estimate for display only. Only the provider's exact offer can be signed.
    pub(crate) fn boundless_estimate(self, input_bytes: usize, output_limit: u64, upfront: u64) -> Option<u64> {
        let input = input_bytes.div_ceil(4) as f64 * self.input_per_million_usd?;
        let output = output_limit.min(250) as f64 * self.output_per_million_usd?;
        let estimate = ((input + output).ceil() as u64).max(1_000).min(upfront);
        Some(if upfront - estimate < 500 { upfront } else { estimate })
    }
    fn input_rate(p: Option<Self>) -> f64 { p.and_then(|p| p.input_per_million_usd).unwrap_or(FALLBACK_INPUT_PER_MILLION_USD) }
    fn output_rate(p: Option<Self>) -> f64 { p.and_then(|p| p.output_per_million_usd).unwrap_or(FALLBACK_OUTPUT_PER_MILLION_USD) }
}

fn safe_micro_usd(tokens: u64, rate_per_million: f64) -> u64 {
    if tokens == 0 || !rate_per_million.is_finite() || rate_per_million <= 0.0 { return 0; }
    (tokens as f64 * rate_per_million).ceil() as u64
}

pub(crate) fn plan(body: Vec<u8>, pricing: Option<Pricing>, cap: Option<u64>) -> (Vec<u8>, u64) {
    let (input_rate, output_rate) = (Pricing::input_rate(pricing), Pricing::output_rate(pricing));
    let input = pricing.and_then(|p| p.input_bound).unwrap_or_else(|| (body.len() as u64).div_ceil(3));
    let input_cost = safe_micro_usd(input.max(1), input_rate);
    let floor = MIN_HOLD_MICRO_USD.max(pricing.and_then(|p| p.protocol_cap_micro_usd).unwrap_or(0));
    let min_out = pricing.and_then(|p| p.min_output_tokens).unwrap_or(0);
    let floor_tokens = MIN_ALLOWED_OUTPUT_TOKENS.max(min_out);
    let default_tokens = DEFAULT_UNBOUNDED_OUTPUT_TOKENS.max(min_out);
    let total_for = |out_toks: u64| floor.max(input_cost.saturating_add(safe_micro_usd(out_toks, output_rate)));
    let Ok(Value::Object(mut root)) = serde_json::from_slice::<Value>(&body) else {
        return (body, total_for(default_tokens));
    };
    let asked = |k: &str| root.get(k).and_then(Value::as_i64);
    if let Some(max_out) = asked("max_completion_tokens").or_else(|| asked("max_tokens")).filter(|t| *t > 0) {
        return (body, total_for((max_out as u64).max(min_out)));
    }
    let Some(cap) = cap else { return (body, total_for(default_tokens)); };
    if input_cost < cap {
        let affordable = ((cap - input_cost) as f64 / output_rate.max(0.01)).floor();
        let tokens = if affordable >= MAX_CAPPED_OUTPUT_TOKENS as f64 { MAX_CAPPED_OUTPUT_TOKENS } else { affordable.max(0.0) as u64 };
        if tokens >= floor_tokens {
            root.insert("max_tokens".into(), Value::from(tokens));
            return (serde_json::to_vec(&root).unwrap_or(body), total_for(tokens));
        }
    }
    (body, total_for(floor_tokens).max(cap.saturating_add(1)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChargeOutcome {
    Reported { compute_micro_usd: u64, diem_micro_usd: Option<u64>, usd_micro_usd: Option<u64> },
    Estimated { compute_micro_usd: u64 },
    Unknown,
}

pub(crate) fn charge_detailed(completion: &[u8], pricing: Option<Pricing>, route: DoorRoute) -> ChargeOutcome {
    if route == DoorRoute::Venice
        && let Some(r) = VeniceCost::from_completion_json(completion)
        && let Some(compute_micro_usd) = r.total_compute_micro_usd()
    {
        return ChargeOutcome::Reported {
            compute_micro_usd, diem_micro_usd: r.diem_micro_units(), usd_micro_usd: r.usd_micro_units(),
        };
    }
    let Ok(root) = serde_json::from_slice::<Value>(completion) else {
        return ChargeOutcome::Unknown;
    };
    if route == DoorRoute::Phala {
        if let Some(compute_micro_usd) = cloak_core::cloud_usage::extract_reported_cost_micro_usd(&root) {
            return ChargeOutcome::Reported {
                compute_micro_usd,
                diem_micro_usd: None,
                usd_micro_usd: Some(compute_micro_usd),
            };
        }
        // Omitted or null `usage.cost` on Phala (#957) is unknown, never `$0` / free.
        if pricing.is_none() {
            return ChargeOutcome::Unknown;
        }
    }
    let Some(usage) = root.get("usage") else {
        return ChargeOutcome::Unknown;
    };
    let count = |a: &str, b: &str| usage.get(a).or_else(|| usage.get(b)).and_then(Value::as_i64).unwrap_or(0);
    let (input, output) = (count("prompt_tokens", "input_tokens"), count("completion_tokens", "output_tokens"));
    if input <= 0 && output <= 0 { return ChargeOutcome::Unknown; }
    let cost = input as f64 * Pricing::input_rate(pricing) + output as f64 * Pricing::output_rate(pricing);
    ChargeOutcome::Estimated { compute_micro_usd: (cost.ceil() as u64).max(1) }
}

#[cfg(test)]
pub(crate) fn charge(completion: &[u8], pricing: Option<Pricing>, hold: u64) -> u64 {
    match charge_detailed(completion, pricing, DoorRoute::Tempo) {
        ChargeOutcome::Reported { compute_micro_usd, .. } | ChargeOutcome::Estimated { compute_micro_usd } => compute_micro_usd,
        ChargeOutcome::Unknown => hold,
    }
}

fn is_uncharged_common_code(code: &str) -> bool {
    matches!(
        code,
        "provider_unavailable" | "provider_unreachable" | "disallowed_provider_origin" | "redirect_refused"
            | "chat_model_required" | "chat_storage_disabled" | "chat_request_declined" | "fluence_zdr_unavailable"
            | "surplus_zdr_unavailable" | "surplus_zdr_incompatible_store"
            | "gray_route_ineligible" | "malibu_model_unavailable"
            | "venice_model_mismatch" | "venice_price_missing" | "orbio_gateway_invalid_request"
            | "chutes_attestation_failed" | "chutes_e2ee_not_configured" | "invalid_identity" | "tor_not_running"
            | "sender_sidecar_unavailable" | "sender_unreachable"
            | "pearl_not_configured" | "pearl_residency_mismatch" | "pearl_profile_blocked"
            | "pearl_redirect_refused" | "pearl_unauthorized" | "pearl_credit_exhausted"
            | "pearl_model_not_found" | "pearl_bad_request" | "pearl_rate_limited"
            | "pearl_spend_cap_exceeded" | "pearl_tor_required" | "pearl_schema_invalid"
            | "fireworks_store_blocked" | "fireworks_third_party_model_blocked"
            | "fireworks_residency_mismatch" | "fireworks_account_precondition"
            | "lutheos_unauthorized" | "lutheos_insufficient_credit"
            | "morph_unauthorized" | "morph_insufficient_credits"
            | "morph_privileged_access_required" | "morph_forbidden"
    )
}

pub(crate) fn nothing_charged(failure: &DoorFailure) -> bool {
    if failure.code == "surplus_upstream_uncertain" { return false; }
    matches!(failure.status.as_u16(), 400..=404 | 422 | 429)
        || is_uncharged_common_code(failure.code)
        || matches!(
            failure.code,
            "venice_unavailable" | "cloak_stopped" | "sender_no_turn" | "sender_spawn_failed" | "sender_boot_failed"
                | "zkapi_requires_sealed_vm" | "zkapi_unreachable" | "pay_frame_too_large" | "prime_unavailable"
                | "engy_no_eligible_worker" | "capability_unsupported" | "surplus_payment_uncertain"
                | "surplus_guard_persist_failed" | "surplus_sign_failed" | "surplus_encode_failed"
                | "boundless_x402_paused" | "boundless_x402_invalid_offer" | "boundless_x402_unavailable"
                | "boundless_x402_refused" | "near_sidecar_missing" | "near_sidecar_spawn_failed"
                | "near_not_sent" | "phala_not_sent" | "phala_no_verified_host"
                | "phala_pinned_instance_invalid" | "antseed_endpoint_not_served"
                | "orbio_tor_not_qualified"
                | "orbio_worker_unavailable" | "orbio_trust_policy_outdated" | "orbio_broker_blocked"
                | "orbio_incognito_unavailable" | "orbio_gateway_unavailable" | "orbio_profile_blocked"
                | "orbio_scope_required" | "orbio_not_connected" | "opengradient_not_configured"
                | "opengradient_tor_not_qualified" | "opengradient_wallet_missing" | "opengradient_payment_pending"
                | "opengradient_payment_error" | "opengradient_disallowed_url" | "opengradient_unsupported_request"
                | "opengradient_registry_error"
        )
}

pub(crate) fn is_uncharged_stream_error_code(code: &str) -> bool {
    is_uncharged_common_code(code)
        || matches!(code, "provider_unauthorized" | "insufficient_funds" | "model_not_found" | "rate_limited")
}

#[cfg(test)]
mod tests {
    use super::*;
    const CHAT: &[u8] = br#"{"model":"m","messages":[{"role":"user","content":"hello"}]}"#;
    fn max_tokens(body: &[u8]) -> Option<u64> { serde_json::from_slice::<Value>(body).unwrap()["max_tokens"].as_u64() }

    #[test]
    fn an_answer_length_the_app_set_is_held_in_full_and_not_changed() {
        let body = br#"{"model":"m","messages":[],"max_tokens":10000}"#.to_vec();
        let (sent, hold) = plan(body.clone(), None, Some(1_000));
        assert_eq!((sent, hold), (body, 150_080));
    }

    #[test]
    fn a_request_without_an_answer_length_is_capped_to_fit_the_limit() {
        let (sent, hold) = plan(CHAT.to_vec(), None, Some(100_000));
        assert_eq!((max_tokens(&sent), hold), (Some(6_660), 100_000));
        assert_eq!(max_tokens(&plan(CHAT.to_vec(), None, Some(u64::MAX)).0), Some(16_384));
    }

    #[test]
    fn a_request_that_cannot_fit_holds_more_than_the_limit() {
        assert_eq!(plan(CHAT.to_vec(), None, Some(10_000)).1, MIN_HOLD_MICRO_USD);
        let dear = Pricing {
            protocol_cap_micro_usd: None,
            input_per_million_usd: Some(1e6),
            output_per_million_usd: Some(1e6),
            ..Pricing::default()
        };
        assert!(plan(CHAT.to_vec(), Some(dear), Some(60_000)).1 > 60_000);
    }

    #[test]
    fn a_huge_answer_length_holds_the_most_without_overflowing() {
        assert_eq!(plan(format!(r#"{{"model":"m","messages":[],"max_tokens":{}}}"#, i64::MAX).into_bytes(), None, None).1, u64::MAX);
        let extreme = Pricing {
            protocol_cap_micro_usd: Some(u64::MAX),
            input_per_million_usd: Some(f64::INFINITY),
            output_per_million_usd: Some(f64::MAX),
            ..Pricing::default()
        };
        assert_eq!(plan(CHAT.to_vec(), Some(extreme), Some(u64::MAX)).1, u64::MAX);
        assert_eq!(safe_micro_usd(u64::MAX, f64::MAX), u64::MAX);
        assert_eq!(charge(br#"{"usage":{"prompt_tokens":9223372036854775807,"completion_tokens":9223372036854775807}}"#, None, 1), u64::MAX);
    }

    #[test]
    fn the_charge_is_the_providers_token_count_at_the_listed_price() {
        let list = br#"{"data":[{"id":"m","pricing":{"input":0.5,"output":"2"}},{"id":"z","oaRequestLimitMicroUsd":"70000","pricing":{"prompt":0.000001,"completion":0.000004}}]}"#;
        let (m, z) = (Pricing::in_list(list, "m"), Pricing::in_list(list, "z"));
        assert_eq!(Pricing::in_list(list, "gone"), None);
        let c = br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#;
        assert_eq!((charge(c, m, 50_000), charge(c, z, 50_000), charge(c, None, 50_000), charge(br#"{"choices":[]}"#, m, 50_000)), (1_500, 3_000, 12_500, 50_000));
        assert_eq!(plan(CHAT.to_vec(), z, None).1, 70_000);
    }

    #[test]
    fn charge_detailed_prefers_venice_reported_diem_and_marks_missing_usage_unknown() {
        let p = Pricing::in_list(br#"{"data":[{"id":"qwen","model_spec":{"pricing":{"input":{"usd":0.4},"output":{"usd":1.6}}}}]}"#, "qwen");
        assert!(p.is_some());
        assert_eq!(charge_detailed(br#"{"cost":{"usd":0,"diem":0.25},"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#, p, DoorRoute::Venice),
                   ChargeOutcome::Reported { compute_micro_usd: 250_000, diem_micro_usd: Some(250_000), usd_micro_usd: None });
        assert_eq!(charge_detailed(br#"{"cost":{"usd":0.02,"diem":0.10}}"#, p, DoorRoute::Venice),
                   ChargeOutcome::Reported { compute_micro_usd: 120_000, diem_micro_usd: Some(100_000), usd_micro_usd: Some(20_000) });
        assert_eq!(charge_detailed(br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#, p, DoorRoute::Venice),
                   ChargeOutcome::Estimated { compute_micro_usd: 1_200 });
        assert_eq!(charge_detailed(br#"{"choices":[{"message":{"content":"hi"}}]}"#, p, DoorRoute::Venice), ChargeOutcome::Unknown);
    }

    #[test]
    fn a_failed_paid_request_releases_its_hold_only_when_nothing_was_charged() {
        let kinds: &[(u16, &str, bool)] = &[
            (400, "invalid_request_error", true), (401, "venice_api_key_missing", true), (503, "venice_unavailable", true),
            (503, "sender_sidecar_unavailable", true), (502, "venice_failed", false), (401, "venice_unauthorized", true),
            (402, "insufficient_funds", true), (404, "model_not_found", true), (429, "rate_limited", true),
            (502, "venice_upstream_error", false), (502, "invalid_upstream_response", false), (402, "tempo_wallet_required", true),
            (503, "sender_unreachable", true), (503, "sender_no_turn", true), (502, "sender_io_error", false),
            (502, "sender_closed", false), (502, "sender_protocol_error", false), (500, "deposit_persist_failed", false),
            (500, "sender_task_failed", false), (401, "wallet_refused", true), (404, "model_unavailable", true),
            (503, "tor_down", false), (503, "tor_exit_blocked", false), (502, "sender_failed", false),
            (503, "zkapi_requires_sealed_vm", true), (503, "zkapi_unreachable", true), (413, "pay_frame_too_large", true),
            (503, "pay_stream_closed", false), (502, "pay_stream_closed", false), (502, "pay_frame_error", false),
            (502, "pay_invalid_held", false), (502, "pay_invalid_answer", false), (502, "pay_unknown_frame", false),
            (500, "zkapi_task_failed", false), (408, "request_stopped", false), (402, "funding_required", true),
            (409, "withdrawal_pending", false), (429, "busy", true), (404, "invalid_model", true),
            (402, "model_budget_unavailable", true), (502, "provider_failed", false), (408, "request_cancelled", false),
            (502, "zkapi_failed", false), (409, "surplus_payment_uncertain", true), (503, "tor_not_running", true),
            (503, "near_sidecar_missing", true), (502, "near_not_sent", true), (501, "chutes_e2ee_not_configured", true),
            (502, "phala_not_sent", true), (503, "phala_no_verified_host", true), (502, "phala_receipt_failed", false),
            (409, "opengradient_payment_uncertain", false), (503, "opengradient_registry_error", true),
            (422, "opengradient_unsupported_request", true), (402, "opengradient_payment_error", true),
            (403, "security_profile_blocked", true), (402, "budget_limit_exceeded", true),
            (502, "opengradient_verification_failed", false), (502, "opengradient_upstream_error", false),
        ];
        for &(status, code, released) in kinds {
            assert_eq!(nothing_charged(&DoorFailure::new(axum::http::StatusCode::from_u16(status).unwrap(), code, "")), released, "{status} {code}");
        }
    }
}
