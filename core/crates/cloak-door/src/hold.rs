//! A paid request's spending hold, sized from the request and the model's
//! price, with the answer capped to fit the limit, and the charge settled
//! from the provider's token counts, as the Mac's `Door.swift` does
//! (`planSpendAndCapOutput`, `actualMicroUSD`, `modelPricing`, 2163–2297).

use cloak_core::DoorRoute;
use serde_json::Value;

use crate::chat_stream::VeniceCost;
use crate::error::DoorFailure;

/// US dollars per million tokens when the provider lists no price.
const FALLBACK_INPUT_PER_MILLION_USD: f64 = 5.0;
const FALLBACK_OUTPUT_PER_MILLION_USD: f64 = 15.0;
/// The answer's length assumed when the request sets none and no limit applies.
const DEFAULT_UNBOUNDED_OUTPUT_TOKENS: u64 = 4_096;
/// The shortest answer Cloak caps a request to.
const MIN_ALLOWED_OUTPUT_TOKENS: u64 = 64;
/// The longest answer Cloak caps a request to.
const MAX_CAPPED_OUTPUT_TOKENS: u64 = 16_384;
/// The smallest hold for a paid request, $0.05 (the Mac's `requestMaxMicroUSD`).
const MIN_HOLD_MICRO_USD: u64 = 50_000;

/// A model's price and the provider's own per-request ceiling, from its
/// `/v1/models` entry.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Pricing {
    /// zkAPI's per-request ticket ceiling (`oaRequestLimitMicroUsd`).
    protocol_cap_micro_usd: Option<u64>,
    input_per_million_usd: Option<f64>,
    output_per_million_usd: Option<f64>,
}

impl Pricing {
    /// `model`'s price in a provider's `/v1/models` answer; `None` when it
    /// lists none.
    pub fn in_list(list: &[u8], model: &str) -> Option<Self> {
        let root: Value = serde_json::from_slice(list).ok()?;
        let entry = root
            .get("data")?
            .as_array()?
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(model))?;
        let protocol_cap_micro_usd = entry.get("oaRequestLimitMicroUsd").and_then(|cap| {
            cap.as_u64()
                .or_else(|| cap.as_str().and_then(|s| s.parse().ok()))
        });
        let listed = entry.get("pricing");
        let spec_pricing = entry
            .get("model_spec")
            .and_then(|s| s.get("pricing"));
        let rate = |key: &str| {
            listed
                .and_then(|p| p.get(key))
                .and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str()?.parse().ok())
                        .or_else(|| {
                            v.get("usd")
                                .and_then(|u| u.as_f64().or_else(|| u.as_str()?.parse().ok()))
                        })
                })
                .or_else(|| {
                    spec_pricing
                        .and_then(|p| p.get(key))
                        .and_then(|v| {
                            v.as_f64()
                                .or_else(|| v.as_str()?.parse().ok())
                                .or_else(|| {
                                    v.get("usd").and_then(|u| {
                                        u.as_f64().or_else(|| u.as_str()?.parse().ok())
                                    })
                                })
                        })
                })
                .filter(|v| *v >= 0.0)
        };
        // Boundless and Venice list dollars per million tokens; OpenRouter and
        // zkAPI list dollars per token.
        let input = rate("input").or_else(|| rate("prompt").map(|p| p * 1_000_000.0));
        let output = rate("output").or_else(|| rate("completion").map(|c| c * 1_000_000.0));
        (protocol_cap_micro_usd.is_some() || input.is_some() || output.is_some()).then_some(Self {
            protocol_cap_micro_usd,
            input_per_million_usd: input,
            output_per_million_usd: output,
        })
    }

    fn input_rate(pricing: Option<Self>) -> f64 {
        pricing
            .and_then(|p| p.input_per_million_usd)
            .unwrap_or(FALLBACK_INPUT_PER_MILLION_USD)
    }

    fn output_rate(pricing: Option<Self>) -> f64 {
        pricing
            .and_then(|p| p.output_per_million_usd)
            .unwrap_or(FALLBACK_OUTPUT_PER_MILLION_USD)
    }
}

/// `ceil(tokens × rate)` in micro-USD, at most `u64::MAX`, whatever the app
/// asked for (`safeMicroUSD`).
fn safe_micro_usd(tokens: u64, rate_per_million: f64) -> u64 {
    if tokens == 0 || !rate_per_million.is_finite() || rate_per_million <= 0.0 {
        return 0;
    }
    // A float past `u64::MAX` converts to `u64::MAX`.
    (tokens as f64 * rate_per_million).ceil() as u64
}

/// The most a request can cost, and its body with `max_tokens` added when it
/// sets no answer length and a limit applies (`cap`, the least of the limits
/// left), so the answer cannot run past it (`planSpendAndCapOutput`). When
/// even the shortest answer does not fit, the hold is over `cap`, so the
/// request is refused before anything is sent.
pub(crate) fn plan(body: Vec<u8>, pricing: Option<Pricing>, cap: Option<u64>) -> (Vec<u8>, u64) {
    let input_rate = Pricing::input_rate(pricing);
    let output_rate = Pricing::output_rate(pricing);
    let input_tokens = ((body.len() as u64).saturating_add(2) / 3).max(1);
    let input_cost = safe_micro_usd(input_tokens, input_rate);
    let floor = MIN_HOLD_MICRO_USD.max(pricing.and_then(|p| p.protocol_cap_micro_usd).unwrap_or(0));

    let Ok(Value::Object(mut root)) = serde_json::from_slice::<Value>(&body) else {
        let output_cost = safe_micro_usd(DEFAULT_UNBOUNDED_OUTPUT_TOKENS, output_rate);
        return (body, floor.max(input_cost.saturating_add(output_cost)));
    };

    let asked_tokens = |key: &str| root.get(key).and_then(Value::as_i64);
    if let Some(max_out) = asked_tokens("max_completion_tokens")
        .or_else(|| asked_tokens("max_tokens"))
        .filter(|tokens| *tokens > 0)
    {
        let output_cost = safe_micro_usd(max_out as u64, output_rate);
        return (body, floor.max(input_cost.saturating_add(output_cost)));
    }

    let Some(cap) = cap else {
        let output_cost = (DEFAULT_UNBOUNDED_OUTPUT_TOKENS as f64 * output_rate).ceil() as u64;
        return (body, floor.max(input_cost.saturating_add(output_cost)));
    };
    if input_cost < cap {
        let affordable = ((cap - input_cost) as f64 / output_rate.max(0.01)).floor();
        let tokens = if affordable >= MAX_CAPPED_OUTPUT_TOKENS as f64 {
            MAX_CAPPED_OUTPUT_TOKENS
        } else {
            affordable.max(0.0) as u64
        };
        if tokens >= MIN_ALLOWED_OUTPUT_TOKENS {
            root.insert("max_tokens".to_string(), Value::from(tokens));
            let capped = serde_json::to_vec(&root).unwrap_or(body);
            let output_cost = safe_micro_usd(tokens, output_rate);
            return (capped, floor.max(input_cost.saturating_add(output_cost)));
        }
    }
    let shortest = (MIN_ALLOWED_OUTPUT_TOKENS as f64 * output_rate).ceil() as u64;
    let needed = input_cost.saturating_add(shortest);
    (body, floor.max(needed).max(cap.saturating_add(1)))
}

/// Structured billing outcome computed from a provider's completion payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChargeOutcome {
    /// Provider explicitly reported billing currency cost (e.g. Venice `cost: { usd, diem }`).
    Reported {
        compute_micro_usd: u64,
        diem_micro_usd: Option<u64>,
        usd_micro_usd: Option<u64>,
    },
    /// Estimated from provider-reported token counts and model pricing.
    Estimated { compute_micro_usd: u64 },
    /// Provider returned neither explicit cost nor token counts; keep hold ambiguous.
    Unknown,
}

/// Computes the exact reported cost, token-based estimate, or explicit `Unknown`
/// ambiguity from a provider's completion payload.
pub(crate) fn charge_detailed(
    completion: &[u8],
    pricing: Option<Pricing>,
    route: DoorRoute,
) -> ChargeOutcome {
    if route == DoorRoute::Venice
        && let Some(reported) = VeniceCost::from_completion_json(completion)
        && let Some(compute_micro_usd) = reported.total_compute_micro_usd()
    {
        return ChargeOutcome::Reported {
            compute_micro_usd,
            diem_micro_usd: reported.diem_micro_units(),
            usd_micro_usd: reported.usd_micro_units(),
        };
    }

    let Some(usage) = serde_json::from_slice::<Value>(completion)
        .ok()
        .and_then(|v| v.get("usage").cloned())
    else {
        return ChargeOutcome::Unknown;
    };
    let count = |a: &str, b: &str| {
        usage
            .get(a)
            .and_then(Value::as_i64)
            .or_else(|| usage.get(b).and_then(Value::as_i64))
            .unwrap_or(0)
    };
    let input = count("prompt_tokens", "input_tokens");
    let output = count("completion_tokens", "output_tokens");
    if input <= 0 && output <= 0 {
        return ChargeOutcome::Unknown;
    }
    let cost =
        input as f64 * Pricing::input_rate(pricing) + output as f64 * Pricing::output_rate(pricing);
    ChargeOutcome::Estimated {
        compute_micro_usd: (cost.ceil() as u64).max(1),
    }
}

/// What the answer cost by the provider's token counts and the model's price,
/// not cut down to the hold; `hold` when the answer counts no tokens
/// (`actualMicroUSD`).
#[cfg(test)]
pub(crate) fn charge(completion: &[u8], pricing: Option<Pricing>, hold: u64) -> u64 {
    match charge_detailed(completion, pricing, DoorRoute::Tempo) {
        ChargeOutcome::Reported { compute_micro_usd, .. }
        | ChargeOutcome::Estimated { compute_micro_usd } => compute_micro_usd,
        ChargeOutcome::Unknown => hold,
    }
}

/// Whether a paid request that failed certainly cost nothing, so its hold is
/// released: the provider turned it away (400, 401, 402, 403, 404 or 429,
/// which carry the Mac's no-funds, no-wallet and no-model codes here), or it
/// stopped on this PC before anything was sent. Any other failure may follow
/// a charge, so its hold stays counted (`isDefinitePreChargeFailure`,
/// `Door.swift:2169`).
pub(crate) fn nothing_charged(failure: &DoorFailure) -> bool {
    matches!(failure.status.as_u16(), 400 | 401 | 402 | 403 | 404 | 429)
        || matches!(
            failure.code,
            // Venice: the request cannot have left the sender.
            "venice_unavailable"
                // Boundless and Venice: Cloak stopped, so the Sealed VM's
                // sender was not there or not reached.
                | "cloak_stopped"
                // Venice: the helper on this PC did not start.
                | "sender_sidecar_unavailable"
                // Boundless: cloak-sender not reached, or no turn given.
                | "sender_unreachable"
                | "sender_no_turn"
                // zkAPI: the sealed VM not running, cloak-pay not reached, or too large to send.
                | "zkapi_requires_sealed_vm"
                | "zkapi_unreachable"
                | "pay_frame_too_large"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &[u8] = br#"{"model":"m","messages":[{"role":"user","content":"hello"}]}"#;

    fn max_tokens(body: &[u8]) -> Option<u64> {
        serde_json::from_slice::<Value>(body).unwrap()["max_tokens"].as_u64()
    }

    #[test]
    fn an_answer_length_the_app_set_is_held_in_full_and_not_changed() {
        let body = br#"{"model":"m","messages":[],"max_tokens":10000}"#.to_vec();
        let (sent, hold) = plan(body.clone(), None, Some(1_000));
        assert_eq!(sent, body);
        // 16 input tokens at $5 and 10,000 output tokens at $15 per million.
        assert_eq!(hold, 80 + 150_000);
    }

    #[test]
    fn a_request_without_an_answer_length_is_capped_to_fit_the_limit() {
        let (sent, hold) = plan(CHAT.to_vec(), None, Some(100_000));
        let tokens = max_tokens(&sent).unwrap();
        // 20 input tokens cost $0.0001; $0.0999 of $15 per million is 6,660 tokens.
        assert_eq!(tokens, 6_660);
        assert_eq!(hold, 100 + 99_900);
        assert!(hold <= 100_000);
        assert_eq!(
            max_tokens(&plan(CHAT.to_vec(), None, Some(u64::MAX)).0),
            Some(16_384)
        );
    }

    #[test]
    fn a_request_that_cannot_fit_holds_more_than_the_limit() {
        // The $0.05 floor alone is over a $0.01 limit.
        let (_, hold) = plan(CHAT.to_vec(), None, Some(10_000));
        assert_eq!(hold, MIN_HOLD_MICRO_USD);
        assert!(hold > 10_000);
        // A limit too small for the request and the shortest answer is exceeded.
        let dear = Pricing {
            protocol_cap_micro_usd: None,
            input_per_million_usd: Some(1_000_000.0),
            output_per_million_usd: Some(1_000_000.0),
        };
        let (_, hold) = plan(CHAT.to_vec(), Some(dear), Some(60_000));
        assert!(hold > 60_000);
    }

    #[test]
    fn a_huge_answer_length_holds_the_most_without_overflowing() {
        let body = format!(r#"{{"model":"m","messages":[],"max_tokens":{}}}"#, i64::MAX);
        assert_eq!(plan(body.into_bytes(), None, None).1, u64::MAX);
        let extreme = Pricing {
            protocol_cap_micro_usd: Some(u64::MAX),
            input_per_million_usd: Some(f64::INFINITY),
            output_per_million_usd: Some(f64::MAX),
        };
        let (_, hold) = plan(CHAT.to_vec(), Some(extreme), Some(u64::MAX));
        assert_eq!(hold, u64::MAX);
        assert_eq!(safe_micro_usd(u64::MAX, f64::MAX), u64::MAX);
        let usage = br#"{"usage":{"prompt_tokens":9223372036854775807,"completion_tokens":9223372036854775807}}"#;
        assert_eq!(charge(usage, None, 1), u64::MAX);
    }

    #[test]
    fn the_charge_is_the_providers_token_count_at_the_listed_price() {
        let list = br#"{"data":[{"id":"m","pricing":{"input":0.5,"output":"2"}},{"id":"z","oaRequestLimitMicroUsd":"70000","pricing":{"prompt":0.000001,"completion":0.000004}}]}"#;
        let m = Pricing::in_list(list, "m");
        let z = Pricing::in_list(list, "z");
        assert_eq!(Pricing::in_list(list, "gone"), None);
        let completion = br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#;
        assert_eq!(charge(completion, m, 50_000), 500 + 1_000);
        assert_eq!(charge(completion, z, 50_000), 1_000 + 2_000);
        assert_eq!(charge(completion, None, 50_000), 5_000 + 7_500);
        assert_eq!(charge(br#"{"choices":[]}"#, m, 50_000), 50_000);
        // zkAPI's own ceiling raises the hold.
        assert_eq!(plan(CHAT.to_vec(), z, None).1, 70_000);
    }

    #[test]
    fn charge_detailed_prefers_venice_reported_diem_and_marks_missing_usage_unknown() {
        let venice_models = br#"{"data":[{"id":"qwen","model_spec":{"pricing":{"input":{"usd":0.4},"output":{"usd":1.6}}}}]}"#;
        let pricing = Pricing::in_list(venice_models, "qwen");
        assert!(pricing.is_some());

        let reported = br#"{"cost":{"usd":0,"diem":0.25},"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#;
        assert_eq!(
            charge_detailed(reported, pricing, DoorRoute::Venice),
            ChargeOutcome::Reported {
                compute_micro_usd: 250_000,
                diem_micro_usd: Some(250_000),
                usd_micro_usd: None,
            }
        );

        let mixed = br#"{"cost":{"usd":0.02,"diem":0.10}}"#;
        assert_eq!(
            charge_detailed(mixed, pricing, DoorRoute::Venice),
            ChargeOutcome::Reported {
                compute_micro_usd: 120_000,
                diem_micro_usd: Some(100_000),
                usd_micro_usd: Some(20_000),
            }
        );

        let estimated = br#"{"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#;
        assert_eq!(
            charge_detailed(estimated, pricing, DoorRoute::Venice),
            ChargeOutcome::Estimated {
                compute_micro_usd: 400 + 800,
            }
        );

        let opaque = br#"{"choices":[{"message":{"content":"hi"}}]}"#;
        assert_eq!(
            charge_detailed(opaque, pricing, DoorRoute::Venice),
            ChargeOutcome::Unknown
        );
    }

    /// Every failure a paid request can end in, and whether its hold is
    /// released (`true`) or stays counted (`false`).
    #[test]
    fn a_failed_paid_request_releases_its_hold_only_when_nothing_was_charged() {
        let kinds: &[(u16, &str, bool)] = &[
            // Any route: the request did not read, on this PC or at the provider.
            (400, "invalid_request_error", true),
            // Venice.
            (401, "venice_api_key_missing", true),
            (503, "venice_unavailable", true),
            (503, "sender_sidecar_unavailable", true),
            (502, "venice_failed", false),
            (401, "venice_unauthorized", true),
            (402, "insufficient_funds", true),
            (404, "model_not_found", true),
            (429, "rate_limited", true),
            (502, "venice_upstream_error", false),
            (502, "invalid_upstream_response", false),
            // Boundless, through cloak-sender.
            (402, "tempo_wallet_required", true),
            (503, "sender_unreachable", true),
            (503, "sender_no_turn", true),
            (502, "sender_io_error", false),
            (502, "sender_closed", false),
            (502, "sender_protocol_error", false),
            (500, "deposit_persist_failed", false),
            (500, "sender_task_failed", false),
            (401, "wallet_refused", true),
            (404, "model_unavailable", true),
            (503, "tor_down", false),
            (503, "tor_exit_blocked", false),
            (502, "sender_failed", false),
            // zkAPI, through cloak-pay.
            (503, "zkapi_requires_sealed_vm", true),
            (503, "zkapi_unreachable", true),
            (413, "pay_frame_too_large", true),
            (503, "pay_stream_closed", false),
            (502, "pay_stream_closed", false),
            (502, "pay_frame_error", false),
            (502, "pay_invalid_held", false),
            (502, "pay_invalid_answer", false),
            (502, "pay_unknown_frame", false),
            (500, "zkapi_task_failed", false),
            (408, "request_stopped", false),
            (402, "funding_required", true),
            (409, "withdrawal_pending", false),
            (429, "busy", true),
            (404, "invalid_model", true),
            (402, "model_budget_unavailable", true),
            (502, "provider_failed", false),
            (408, "request_cancelled", false),
            (502, "zkapi_failed", false),
        ];
        for &(status, code, released) in kinds {
            let failure = DoorFailure::new(
                axum::http::StatusCode::from_u16(status).unwrap(),
                code,
                "",
            );
            assert_eq!(nothing_charged(&failure), released, "{status} {code}");
        }
    }
}
