//! Cloud & Credits spend bucketing and dev-only `/break-ui` fixtures (feature-gated).

use super::schema::CloudProviderKey;
use super::state::NearTraceRow;
use chrono::{DateTime, Duration, Utc};
use cloak_core::cloud_usage::{ActivityRangeFilter, CloudActivityEvent, CloudUsageStatus};
use cloak_ui_kit::{BreakUiMode, TierCooldown};

#[derive(Debug, Clone)]
pub struct SpendBucketPoint {
    pub label: String,
    pub usd_f64: f64,
    pub turns: usize,
}

#[derive(Debug, Clone)]
pub struct RailBalanceFixture {
    pub rail_name: String,
    pub asset_label: String,
    pub amount_display: String,
    pub note: String,
    pub separate_from_wallet: bool,
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_rail_balances(_: BreakUiMode) -> Vec<RailBalanceFixture> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_cloud_activity_events(_: BreakUiMode) -> Vec<CloudActivityEvent> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn preview_near_traces(_: BreakUiMode) -> Vec<NearTraceRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn preview_provider_cooldown(_: CloudProviderKey, _: BreakUiMode) -> Option<TierCooldown> {
    None
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn preview_activity_extras(_: BreakUiMode) -> (u64, u64, u64, usize, bool, Option<String>) {
    (0, 0, 0, 0, false, None)
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn preview_detail_error_card(_: BreakUiMode) -> Option<(&'static str, &'static str)> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod fixtures {
    use super::*;
    use cloak_core::cloud_usage::{CloudCostSource, CloudFundingKind};
    use cloak_ui_kit::{BreakUiHarness, Format};

    pub fn build_rail_balances(mode: BreakUiMode) -> Vec<RailBalanceFixture> {
        const WORST: &[&str] = &[
            "Base Mainnet|USDC|$1,284,992.48|Venice x402 · Treasury|0",
            "Tempo (Chain 4217)|USDC.e|$0.0042|Boundless MPP|0",
            "Ethereum (zkAPI)|ETH|0.048500 ETH|Unlinkable ticket pool (Tor)|0",
            "Venice Credits (Separate)|DIEM + USD|14.25 DIEM · $19.50|Never summed into wallet.|1",
        ];
        let rows: &[&str] = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => &[],
            BreakUiMode::One => &WORST[..1],
            BreakUiMode::WorstCase | BreakUiMode::Huge => WORST,
        };
        Format::pipe_parse(rows, 5, |p| RailBalanceFixture {
            rail_name: p[0].into(),
            asset_label: p[1].into(),
            amount_display: p[2].into(),
            note: p[3].into(),
            separate_from_wallet: p[4] == "1",
        })
    }

    pub fn build_cloud_activity_events(mode: BreakUiMode) -> Vec<CloudActivityEvent> {
        use CloudFundingKind::{AccountCredit as Acct, WalletPayment as Wal};
        use CloudUsageStatus::{Settled as Set, Unresolved as Unr};
        const PROVS: &[(&str, &str, &str, CloudFundingKind)] = &[
            ("near", "Qwen/Qwen3.8-27B", "NEAR E2EE v4", Acct),
            ("venice", "venice-uncensored", "Venice DIEM", Acct),
            ("pearl", "Llama-3.3-70B-EU", "Pearl Enterprise EU", Acct),
            ("surplus", "claude-sonnet-4.5:zdr", "Base USDC Permit2", Wal),
        ];
        let count = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => return Vec::new(),
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase => 4,
            BreakUiMode::Huge => 1_050,
        };
        let now = Utc::now();
        (0..count)
            .map(|i| {
                let (prov, model, rail, fk) = PROVS[i % PROVS.len()];
                let worst_hero = mode == BreakUiMode::WorstCase && i == 0;
                let cost = if worst_hero {
                    1_284_992_480_000
                } else {
                    ((i as u64 * 1_733) % 85_000) + 1_200
                };
                let unr = (mode == BreakUiMode::WorstCase && i == 1) || i % 47 == 0;
                CloudActivityEvent {
                    id: format!("ev-{}-{i:04}", mode.id()),
                    timestamp: now - Duration::minutes((i as i64) * 38),
                    source: Format::pick(i % 3 == 0, "chat", "app").into(),
                    app_name: if worst_hero {
                        BreakUiHarness::WORST_EMAIL.into()
                    } else {
                        Format::pick(i % 3 == 0, "Cloak Chat", "Claude Code").into()
                    },
                    provider: prov.into(),
                    model: if worst_hero {
                        "organization/enterprise-eu-strict-zero-retention-confidential-\
                         inference-v4-llama-405b-fp8-instruct"
                            .into()
                    } else {
                        model.into()
                    },
                    funding_kind: fk,
                    cost_source: if unr {
                        CloudCostSource::Unknown
                    } else {
                        CloudCostSource::Reported
                    },
                    status: if unr { Unr } else { Set },
                    prompt_tokens: Some(1_240),
                    completion_tokens: Some(418),
                    compute_value_micro_usd: (!unr).then_some(cost),
                    diem_credits_micro_usd: (prov == "venice" && !unr).then_some(cost),
                    usd_credits_micro_usd: (fk == Acct && prov != "venice" && !unr).then_some(cost),
                    eth_spent_gwei: None,
                    rail_label: rail.into(),
                    note: worst_hero.then(|| {
                        "Enterprise confidential enclave settlement with long audit note".into()
                    }),
                }
            })
            .collect()
    }

    pub fn preview_provider_cooldown(
        key: CloudProviderKey,
        mode: BreakUiMode,
    ) -> Option<TierCooldown> {
        match mode {
            BreakUiMode::Normal => None,
            BreakUiMode::Empty => Some(TierCooldown::Idle),
            BreakUiMode::One => Some(if key == CloudProviderKey::Venice {
                TierCooldown::Busy {
                    remaining: Format::countdown(45).into(),
                    detail: Some("qwen3-235b".into()),
                }
            } else {
                TierCooldown::Idle
            }),
            BreakUiMode::WorstCase | BreakUiMode::Huge => Some(match key {
                CloudProviderKey::Venice => TierCooldown::Busy {
                    remaining: Format::countdown(45).into(),
                    detail: Some(
                        Format::middle_truncate(
                            "organization/enterprise-eu-strict-zdr-llama-405b-fp8",
                            18,
                        )
                        .into(),
                    ),
                },
                CloudProviderKey::OpenRouter => TierCooldown::FundingRequired {
                    remaining: Some(Format::countdown(300).into()),
                },
                CloudProviderKey::Near => TierCooldown::Unavailable {
                    remaining: Some(Format::countdown(120).into()),
                },
                CloudProviderKey::Boundless => TierCooldown::Configured,
                _ => TierCooldown::Idle,
            }),
        }
    }

    pub fn preview_activity_extras(
        mode: BreakUiMode,
    ) -> (u64, u64, u64, usize, bool, Option<String>) {
        match mode {
            BreakUiMode::WorstCase => (
                14_250_000_000,
                2_480_000,
                185_500_000,
                3,
                true,
                Some(
                    "Preview corrupt-ledger stress check: spend_ledger.json checksum mismatch \
                     (quarantined copy preserved; paid cloud sends paused)."
                        .into(),
                ),
            ),
            BreakUiMode::Huge => (42_500_000, 18_750_000, 4_250_000, 12, false, None),
            _ => (0, 0, 0, 0, false, None),
        }
    }

    pub fn preview_detail_error_card(mode: BreakUiMode) -> Option<(&'static str, &'static str)> {
        (mode == BreakUiMode::WorstCase).then_some((
            "Worst-Case Upstream Error & Long Model ID Stress Check",
            "HTTP 503 upstream_zdr_pool_exhausted: \
             organization/enterprise-eu-strict-zero-retention-confidential-\
             inference-v4-llama-405b-fp8-instruct-20261216-canary returned no \
             verified enclave host; stopped cleanly with zero silent failover.",
        ))
    }

    pub fn preview_near_traces(mode: BreakUiMode) -> Vec<NearTraceRow> {
        let n = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase | BreakUiMode::Huge => 2,
        };
        (0..n)
            .map(|i| NearTraceRow {
                id: format!("near-tr-{i:02}"),
                model: Format::pick(i == 0, "Qwen/Qwen3.8-27B", "deepseek-ai/DeepSeek-V3.1").into(),
                stage_label: "Authenticated E2EE v4 stream".into(),
                tdx_verified: true,
                ed25519_verified: true,
                gateway_tls_sha256: BreakUiHarness::WORST_HASH.into(),
                wire_receipt_sha256: BreakUiHarness::WORST_HASH.into(),
                latency_ms: 412 + (i as u32) * 126,
            })
            .collect()
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub use fixtures::{
    build_cloud_activity_events, build_rail_balances, preview_activity_extras,
    preview_detail_error_card, preview_near_traces, preview_provider_cooldown,
};

pub fn build_spend_series(
    events: &[CloudActivityEvent],
    range: ActivityRangeFilter,
    now: DateTime<Utc>,
) -> Vec<SpendBucketPoint> {
    let (count, span, fmt) = match range {
        ActivityRangeFilter::Today => (12usize, 7_200i64, "%H:00"),
        ActivityRangeFilter::SevenDays => (7, 86_400, "%b %d"),
        ActivityRangeFilter::ThirtyDays => (15, 172_800, "%b %d"),
        ActivityRangeFilter::All => (12, 259_200, "%b %d"),
    };
    let window = (count as i64) * span;
    let mut buckets: Vec<(String, u64, usize)> = (0..count)
        .rev()
        .map(|i| {
            (
                (now - Duration::seconds(i as i64 * span))
                    .format(fmt)
                    .to_string(),
                0,
                0,
            )
        })
        .collect();
    for ev in events {
        if matches!(
            ev.status,
            CloudUsageStatus::Released | CloudUsageStatus::Failed
        ) {
            continue;
        }
        let age = (now - ev.timestamp).num_seconds();
        if age < 0 || (range != ActivityRangeFilter::All && age >= window) {
            continue;
        }
        let offset = (age / span).min((count - 1) as i64) as usize;
        if let Some(slot) = buckets.get_mut((count - 1).saturating_sub(offset)) {
            slot.1 = slot
                .1
                .saturating_add(ev.compute_value_micro_usd.unwrap_or(0));
            slot.2 += 1;
        }
    }
    buckets
        .into_iter()
        .map(|(label, m, turns)| SpendBucketPoint {
            label,
            usd_f64: m as f64 / 1_000_000.0,
            turns,
        })
        .collect()
}
