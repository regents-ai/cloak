//! Connected Apps & Agent Home shared row models and dev-only `/break-ui` fixtures.
//! Release builds without `fixture-pilot` compile zero synthetic fixtures.

use super::state::AppsPostureStamp;
use cloak_core::agent_home::JobState;
use cloak_core::app_platform::PendingProposalStatus;
use cloak_core::permissions::PermissionGrant;
use cloak_core::remote_mcp::RemoteMcpLeaseSummary;
use cloak_core::security_profile::DoorRoute;
use cloak_core::spend_guard::AppSpendSummary;
use cloak_desktop_service::AgentHomeOp;
use cloak_desktop_service::domains::types::{
    DoorRoutingMapSnapshot, DoorTransportKind, SPEND_LEDGER_RETENTION_CAP,
};
use cloak_ui_kit::BreakUiMode;
use std::collections::BTreeSet;
use uuid::Uuid;

pub const ALL_MCP_DOMAINS: &[(&str, &str)] = &[
    ("core_context", "Core Context"),
    ("taskmarket", "Taskmarket"),
    ("science_bio_mol", "Bio & Molecule"),
    ("notebooks", "Notebooks"),
    ("local_ai", "Local AI"),
    ("agent_home_packs", "Agent Home Packs"),
    ("imd", "IMD Swarm"),
    ("arkhai", "Arkhai SCM"),
    ("pearl", "Pearl"),
    ("regents_work", "Regents Work"),
    ("malibu", "Malibu"),
    ("yukon", "Yukon"),
    ("poidh", "POIDH"),
    ("darkbloom", "Darkbloom"),
    ("model_swarm", "Model Swarm"),
    ("antseed", "Antseed"),
    ("aztec_zkmoney", "Aztec zk.money"),
    ("zama", "Zama"),
    ("blackthorn", "Blackthorn"),
    ("visa", "Visa"),
    ("siwa", "SIWA"),
    ("private_funds", "Private Funds"),
];

pub fn canonical_domain_filter_id(raw: &str) -> String {
    match raw {
        "science" | "bio" | "molecule" => "science_bio_mol",
        "agent_home" => "agent_home_packs",
        "regents" => "regents_work",
        "aztec" => "aztec_zkmoney",
        other => other,
    }
    .to_owned()
}

#[derive(Debug, Clone)]
pub struct UnifiedProposalRow {
    pub id: String,
    pub domain_id: String,
    pub domain_title: String,
    pub title: String,
    pub exact_effect: String,
    pub proposed_by: String,
    pub status: PendingProposalStatus,
    pub stale_reason: Option<String>,
    pub cost_micro_usd: Option<u64>,
    pub wallet_proposal_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContextPackRow {
    pub id: String,
    pub title: String,
    pub version: u64,
    pub sha256: String,
    pub handoff_count: usize,
    pub scopes_summary: String,
}

#[derive(Debug, Clone)]
pub struct JobRow {
    pub job_id: String,
    pub op_id: String,
    pub state: JobState,
    pub summary: String,
    pub updated_label: String,
    pub stop_op: Option<AgentHomeOp>,
    pub proposal_id: Option<Uuid>,
    pub can_recover_handoff: bool,
}

#[derive(Debug, Clone)]
pub struct PreviewSpendCapApp {
    pub app_id: Uuid,
    pub rev: Uuid,
    pub name: String,
    pub daily_limit: Option<u64>,
    pub monthly_limit: Option<u64>,
    pub per_request_limit: Option<u64>,
    pub summary: AppSpendSummary,
}

#[derive(Debug, Clone)]
pub struct LiveActivityRow {
    pub request_id: Option<Uuid>,
    pub seq: u64,
    pub category: &'static str,
    pub source: String,
    pub title: String,
    pub detail: String,
    pub outcome: &'static str,
    pub timestamp_label: String,
}

fn empty_routing_snapshot(
    stamp: AppsPostureStamp,
    generated_at: Option<chrono::DateTime<chrono::Utc>>,
) -> DoorRoutingMapSnapshot {
    DoorRoutingMapSnapshot {
        events: Vec::new(),
        blocked_events: Vec::new(),
        active_cooldowns: Vec::new(),
        default_route: DoorRoute::Local,
        default_provider: "Local AI".into(),
        default_transport: DoorTransportKind::Local,
        security_profile: stamp.effective_profile,
        offline_session_enforced: stamp.offline,
        door_paused: false,
        smart_auto_failover: true,
        retained_count: 0,
        retention_cap: SPEND_LEDGER_RETENTION_CAP,
        generated_at,
        total_answered: 0,
        total_blocked: 0,
        total_fallback_hops: 0,
        total_masked_details: 0,
        total_restored_details: 0,
    }
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
mod imp {
    use super::*;
    macro_rules! empty_fns {
        ($($name:ident($($ty:ty),*) -> $ret:ty);* $(;)?) => {
            $(pub fn $name($(_: $ty),*) -> Vec<$ret> { Vec::new() })*
        };
    }
    empty_fns! {
        preview_remote_leases(BreakUiMode, &BTreeSet<String>) -> RemoteMcpLeaseSummary;
        preview_perm_grants(BreakUiMode, &BTreeSet<String>) -> PermissionGrant;
        build_unified_proposals(BreakUiMode, u64, bool) -> UnifiedProposalRow;
        build_context_packs(BreakUiMode) -> ContextPackRow;
        build_job_journal_rows(BreakUiMode) -> JobRow;
        build_extra_activity_rows(BreakUiMode, u64) -> LiveActivityRow;
    }

    pub fn preview_routing_snapshot(
        _: BreakUiMode,
        stamp: AppsPostureStamp,
    ) -> DoorRoutingMapSnapshot {
        empty_routing_snapshot(stamp, None)
    }

    pub fn preview_spend_caps(_: BreakUiMode) -> (Vec<PreviewSpendCapApp>, Option<String>) {
        (Vec::new(), None)
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod imp {
    use super::*;
    use chrono::{Duration, Utc};
    use cloak_core::permissions::{ContextPermissionScope as S, PermissionDuration as D};
    use cloak_desktop_service::domains::types::{
        DoorRoutingEvent, DoorRoutingOutcome, ModelCooldownSnapshot, ProviderCooldownSnapshot,
        RoutingOutcomeKind, SkippedRouteAttempt,
    };
    use cloak_ui_kit::{BreakUiHarness as H, Format};

    fn take_n(mode: BreakUiMode, len: usize, huge: usize) -> usize {
        match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => 0,
            BreakUiMode::One => len.min(1),
            BreakUiMode::WorstCase => len,
            BreakUiMode::Huge => huge,
        }
    }

    pub fn preview_remote_leases(
        mode: BreakUiMode,
        skip: &BTreeSet<String>,
    ) -> Vec<RemoteMcpLeaseSummary> {
        const ROWS: &[&str] = &[
            "rmcp-preview-01|Preview Cloud Hermes Runner|cloak-rmcp-7f2a…|42|5|19|2",
            "rmcp-worst-01|enterprise-eu-automated-release-orchestrator-runner-01|cloak-rmcp-ffff9999…|5|14|9842|47",
        ];
        Format::pipe_parse(&ROWS[..take_n(mode, 2, 2)], 7, |p| RemoteMcpLeaseSummary {
            id: p[0].into(),
            label: p[1].into(),
            token_prefix: p[2].into(),
            created_at: String::new(),
            expires_at: String::new(),
            remaining_minutes: p[3].parse().unwrap_or(0),
            allowed_tools: vec![String::new(); p[4].parse().unwrap_or(0)],
            call_count: p[5].parse().unwrap_or(0),
            secrets_redacted_count: p[6].parse().unwrap_or(0),
        })
        .into_iter()
        .filter(|l| !skip.contains(&l.id))
        .collect()
    }

    pub fn preview_perm_grants(mode: BreakUiMode, skip: &BTreeSet<String>) -> Vec<PermissionGrant> {
        let now = Utc::now();
        let rows = [
            (
                1u128,
                "Claude Code",
                S::ReadLibraryFiles,
                D::OneHour,
                12,
                2_500_000,
            ),
            (
                2,
                "UnbreakableLongThirdPartyCodingAgentWorkspaceRunnerApp-v2026.12",
                S::ReadProjects,
                D::Once,
                1,
                999_999_990_000,
            ),
        ];
        rows[..take_n(mode, 2, 2)]
            .iter()
            .filter_map(|&(raw, app, scope, duration, uses, cap)| {
                let id = Uuid::from_u128(raw);
                (!skip.contains(&id.to_string())).then(|| PermissionGrant {
                    id,
                    app_id: id,
                    app_name: app.into(),
                    scope,
                    duration,
                    granted_at: now,
                    expires_at: None,
                    remaining_uses: Some(uses),
                    allowed_profile_categories: Vec::new(),
                    allowed_output_folder: None,
                    inference_budget_micro_usd: Some(cap),
                    inference_spent_micro_usd: 0,
                })
            })
            .collect()
    }

    pub fn build_unified_proposals(
        mode: BreakUiMode,
        epoch: u64,
        off: bool,
    ) -> Vec<UnifiedProposalRow> {
        (0..take_n(mode, 3, 1_020))
            .map(|i| {
                let (dom_id, dom_title) = ALL_MCP_DOMAINS[i % ALL_MCP_DOMAINS.len()];
                let stale = off || (mode == BreakUiMode::WorstCase && i == 1) || (i % 19 == 0);
                let title = if mode == BreakUiMode::WorstCase && i == 0 {
                    format!("{} · Submit benchmark bundle", H::WORST_NAME)
                } else {
                    format!("{dom_title} proposal #{:04}", i + 1)
                };
                UnifiedProposalRow {
                    id: format!("prop-{}-{i:04}", mode.id()),
                    domain_id: dom_id.into(),
                    domain_title: dom_title.into(),
                    title,
                    exact_effect: format!(
                        "Canonical JCS digest bound to epoch {epoch} ({}).",
                        H::WORST_HASH
                    ),
                    proposed_by: Format::pick(i % 2 == 0, "Claude Code", H::WORST_EMAIL).into(),
                    status: if stale {
                        PendingProposalStatus::Stale
                    } else {
                        PendingProposalStatus::Pending
                    },
                    stale_reason: stale
                        .then(|| format!("Policy epoch {epoch} or offline requires re-check.")),
                    cost_micro_usd: (i % 4 == 0).then_some(((i as u64 % 25) + 1) * 50_000),
                    wallet_proposal_id: None,
                }
            })
            .collect()
    }

    pub fn build_context_packs(mode: BreakUiMode) -> Vec<ContextPackRow> {
        const ROWS: &[&str] = &[
            "pack-juniper|Juniper Pottery|3|sha256:4a9c71e2b8f014c9d3a108f2e6b7c5412a8e910f|1|ReadProjects · WritePackHandoffs",
            "pack-gpui|Regents Cloak Desktop Rebuild|11|sha256:9c18d4e07f5a3b2c1d8e6f4a0921b3c7d5e8f1a2|7|ReadLibraryFiles · ReadProjects",
        ];
        Format::pipe_parse(&ROWS[..take_n(mode, 2, 2)], 6, |p| ContextPackRow {
            id: p[0].into(),
            title: if mode == BreakUiMode::WorstCase && p[0] == "pack-juniper" {
                format!("Juniper Pottery · {}", H::WORST_NAME)
            } else {
                p[1].into()
            },
            version: p[2].parse().unwrap_or(1),
            sha256: p[3].into(),
            handoff_count: p[4].parse().unwrap_or(0),
            scopes_summary: p[5].into(),
        })
    }

    pub fn build_job_journal_rows(mode: BreakUiMode) -> Vec<JobRow> {
        let all = [
            (
                "job-9a01c4",
                "agent_home.handoff.commit",
                JobState::Completed,
                "Handoff committed.",
                "10m ago",
            ),
            (
                "job-7b22f0",
                "agent_home.handoff.commit",
                JobState::PartialCompleted,
                "Receipt seal ready.",
                "1h ago",
            ),
            (
                "job-4e88d1",
                "local_ai.lora.plan",
                JobState::Queued,
                "Awaiting owner review.",
                "2h ago",
            ),
        ];
        all[..take_n(mode, 3, 3)]
            .iter()
            .map(|&(id, op, state, sum, upd)| JobRow {
                job_id: id.into(),
                op_id: op.into(),
                state,
                summary: sum.into(),
                updated_label: upd.into(),
                stop_op: None,
                proposal_id: None,
                can_recover_handoff: false,
            })
            .collect()
    }

    pub fn build_extra_activity_rows(mode: BreakUiMode, base_seq: u64) -> Vec<LiveActivityRow> {
        const CATS: &[&str] = &["Firewall", "MCP", "Proposals", "Lifecycle"];
        const OUTS: &[&str] = &["Allowed", "Scrubbed", "Blocked", "Logged"];
        (0..take_n(mode, 3, 1_080))
            .map(|i| {
                let (seq, cat) = (base_seq + i as u64 + 1, CATS[i % 4]);
                let source = if mode == BreakUiMode::WorstCase && i == 0 {
                    format!("{} · {}", H::WORST_NAME, H::WORST_EMAIL)
                } else {
                    Format::pick(i % 2 == 0, "Claude Code", "Hermes").into()
                };
                LiveActivityRow {
                    request_id: None,
                    seq,
                    category: cat,
                    source,
                    title: format!("Virtualized event #{:04} · {cat}", i + 1),
                    detail: format!("127.0.0.1:8742 · policy seq {seq}"),
                    outcome: OUTS[i % 4],
                    timestamp_label: format!("{}m ago", i + 1),
                }
            })
            .collect()
    }

    pub fn preview_routing_snapshot(
        mode: BreakUiMode,
        stamp: AppsPostureStamp,
    ) -> DoorRoutingMapSnapshot {
        let now = Utc::now();
        let empty = empty_routing_snapshot(stamp, Some(now));
        if matches!(mode, BreakUiMode::Empty | BreakUiMode::Normal) {
            return empty;
        }
        let det_id = |n: u128| Uuid::from_u128(0xC10A_0000_0000_0000_0000_0000_0000_0000 + n);
        let long_model = "organization/enterprise-eu-strict-zero-retention-confidential-\
                          inference-v4-llama-405b-fp8-instruct";
        let long_host =
            "enterprise-eu-confidential-gateway.northwind-industries-holdings.example.com";
        let mk = |n: u128,
                  app: &str,
                  (req, sel, tr): (DoorRoute, DoorRoute, DoorTransportKind),
                  masked: usize,
                  outcome: DoorRoutingOutcome,
                  worst: bool| {
            let blk = outcome == DoorRoutingOutcome::Blocked;
            let skipped = if req != sel {
                vec![
                    SkippedRouteAttempt {
                        route: req,
                        provider_name: req.provider_name().into(),
                        reason: "Temporarily busy (45s cooldown)".into(),
                        error_code: Some("rate_limit_429".into()),
                    },
                    SkippedRouteAttempt {
                        route: DoorRoute::OpenRouter,
                        provider_name: DoorRoute::OpenRouter.provider_name().into(),
                        reason: "Funding required (300s cooldown)".into(),
                        error_code: Some("insufficient_credits_402".into()),
                    },
                ]
            } else {
                Vec::new()
            };
            DoorRoutingEvent {
                id: det_id(n),
                timestamp: now - Duration::seconds((n as i64) * 12),
                app_id: None,
                app_name: app.into(),
                endpoint: Format::pick(
                    worst,
                    "/v1/organizations/enterprise-eu/confidential/chat/completions",
                    "/v1/chat/completions",
                )
                .into(),
                requested_route: req,
                requested_provider: req.provider_name().into(),
                selected_route: sel,
                selected_provider: sel.provider_name().into(),
                model: Some(Format::pick(worst, long_model, "qwen3-coder-30b").into()),
                skipped_alternatives: skipped,
                fallback_reason: (req != sel)
                    .then(|| "Primary model busy; routed to backup tier".into()),
                transport: tr,
                destination_host: Some(
                    Format::pick(worst, long_host, sel.destination_host()).into(),
                ),
                masked_count: masked,
                restored_count: masked,
                reworded_count: usize::from(worst),
                blocked_secret_kinds: if blk {
                    vec!["AWS Access Key".into(), "Private Key PEM".into()]
                } else {
                    Vec::new()
                },
                prompt_tokens: Some(if worst { 1_284_992 } else { 1_420 }),
                cached_prompt_tokens: Some(if worst { 980_412 } else { 980 }),
                completion_tokens: Some(if worst { 14_285 } else { 310 }),
                duration_ms: if worst { 14_285 } else { 418 },
                status_code: if blk { 403 } else { 200 },
                outcome,
                error_code: blk.then(|| "secret_blocked".into()),
                summary: Format::pick(
                    blk,
                    "Blocked outbound secret before request left this computer.",
                    "Answered and restored masked personal details locally.",
                )
                .into(),
                blocked_action_hint: blk
                    .then(|| "Review Secret Firewall rules in Apps & Rules.".into()),
            }
        };
        let mk_cd = |route, outcome, secs, model: Option<&str>| ProviderCooldownSnapshot {
            route,
            provider_outcome: outcome,
            provider_remaining_secs: secs,
            busy_models: model
                .map(|m| {
                    vec![ModelCooldownSnapshot {
                        model_id: m.into(),
                        remaining_secs: 45,
                    }]
                })
                .unwrap_or_default(),
        };
        let cooldowns = if mode == BreakUiMode::One {
            vec![mk_cd(DoorRoute::Venice, None, 0, Some("qwen3-235b"))]
        } else {
            vec![
                mk_cd(DoorRoute::Venice, None, 0, Some(long_model)),
                mk_cd(
                    DoorRoute::OpenRouter,
                    Some(RoutingOutcomeKind::FundingRequired),
                    300,
                    None,
                ),
                mk_cd(
                    DoorRoute::Near,
                    Some(RoutingOutcomeKind::Unavailable),
                    120,
                    None,
                ),
                mk_cd(
                    DoorRoute::Pearl,
                    Some(RoutingOutcomeKind::TemporarilyBusy),
                    60,
                    None,
                ),
            ]
        };
        let (tor_trip, loc_trip, dir_trip, blk_trip) = (
            (DoorRoute::Venice, DoorRoute::Near, DoorTransportKind::Tor),
            (DoorRoute::Local, DoorRoute::Local, DoorTransportKind::Local),
            (
                DoorRoute::OpenRouter,
                DoorRoute::Pearl,
                DoorTransportKind::Direct,
            ),
            (
                DoorRoute::OpenRouter,
                DoorRoute::OpenRouter,
                DoorTransportKind::Direct,
            ),
        );
        let (events, blocked_events) = match mode {
            BreakUiMode::One => (
                vec![mk(
                    1,
                    "Claude Code",
                    tor_trip,
                    3,
                    DoorRoutingOutcome::Answered,
                    false,
                )],
                Vec::new(),
            ),
            BreakUiMode::WorstCase => (
                vec![
                    mk(
                        1,
                        H::WORST_EMAIL,
                        tor_trip,
                        12,
                        DoorRoutingOutcome::Answered,
                        true,
                    ),
                    mk(2, "Jo", loc_trip, 0, DoorRoutingOutcome::Answered, false),
                    mk(
                        3,
                        "OpenAI Codex Enterprise Runner",
                        dir_trip,
                        2,
                        DoorRoutingOutcome::Answered,
                        false,
                    ),
                ],
                vec![mk(
                    4,
                    H::WORST_EMAIL,
                    blk_trip,
                    0,
                    DoorRoutingOutcome::Blocked,
                    true,
                )],
            ),
            BreakUiMode::Huge => {
                let (mut evs, mut blk) = (Vec::with_capacity(900), Vec::with_capacity(150));
                for i in 1..=1_050u128 {
                    if i % 7 == 0 {
                        let app = Format::pick(i == 7, H::WORST_EMAIL, "Cursor Agent");
                        blk.push(mk(i, app, blk_trip, 0, DoorRoutingOutcome::Blocked, i == 7));
                    } else {
                        let (trip, masked) = match i % 3 {
                            0 => (loc_trip, 0),
                            1 => (tor_trip, 3),
                            _ => (dir_trip, 1),
                        };
                        let app = Format::pick(i == 1, H::WORST_EMAIL, "Claude Code");
                        evs.push(mk(
                            i,
                            app,
                            trip,
                            masked,
                            DoorRoutingOutcome::Answered,
                            i == 1,
                        ));
                    }
                }
                (evs, blk)
            }
            BreakUiMode::Normal | BreakUiMode::Empty => unreachable!(),
        };
        let (total_answered, total_blocked) = (events.len(), blocked_events.len());
        let total_fallback_hops = events
            .iter()
            .filter(|e| e.requested_route != e.selected_route)
            .count();
        let total_masked_details = events.iter().map(|e| e.masked_count).sum();
        let total_restored_details = events.iter().map(|e| e.restored_count).sum();
        DoorRoutingMapSnapshot {
            retained_count: total_answered + total_blocked,
            events,
            blocked_events,
            active_cooldowns: cooldowns,
            default_route: DoorRoute::Near,
            default_provider: "NEAR AI".into(),
            default_transport: DoorTransportKind::Tor,
            total_answered,
            total_blocked,
            total_fallback_hops,
            total_masked_details,
            total_restored_details,
            ..empty
        }
    }

    pub fn preview_spend_caps(mode: BreakUiMode) -> (Vec<PreviewSpendCapApp>, Option<String>) {
        let mk = |n: u128,
                  name: String,
                  caps: (Option<u64>, Option<u64>, Option<u64>),
                  (sd, rd, sm, rm)| PreviewSpendCapApp {
            app_id: Uuid::from_u128(0x5EED_0000_0000_0000_0000_0000_0000_0000 + n),
            rev: Uuid::from_u128(0x5EED_0000_0000_0000_0000_0000_0000_0100 + n),
            name,
            daily_limit: caps.0,
            monthly_limit: caps.1,
            per_request_limit: caps.2,
            summary: AppSpendSummary {
                spent_today_micro_usd: sd,
                reserved_micro_usd: rd,
                spent_this_month_micro_usd: sm,
                reserved_this_month_micro_usd: rm,
            },
        };
        match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => (Vec::new(), None),
            BreakUiMode::One => (
                vec![mk(
                    1,
                    "Claude Code".into(),
                    (Some(10_000_000), Some(150_000_000), Some(2_000_000)),
                    (4_250_000, 500_000, 42_100_000, 500_000),
                )],
                None,
            ),
            BreakUiMode::WorstCase => (
                vec![
                    mk(
                        1,
                        format!("{} · {}", H::WORST_NAME, H::WORST_EMAIL),
                        (
                            Some(1_500_000_000_000),
                            Some(2_500_000_000_000),
                            Some(50_000_000_000),
                        ),
                        (
                            1_284_992_480_000,
                            14_250_000_000,
                            1_850_400_120_000,
                            14_250_000_000,
                        ),
                    ),
                    mk(2, "Jo".into(), (None, None, None), (0, 0, 0, 0)),
                ],
                Some(
                    "Preview corrupt-ledger stress check: spend_ledger.json checksum mismatch \
                     (paid sends paused until recovered)."
                        .into(),
                ),
            ),
            BreakUiMode::Huge => (
                (1..=16u128)
                    .map(|i| {
                        let u = i as u64;
                        let held = if i % 3 == 0 { 250_000 } else { 0 };
                        let caps = if i % 2 == 0 {
                            (Some(u * 5_000_000), Some(u * 50_000_000), Some(1_000_000))
                        } else {
                            (None, None, None)
                        };
                        mk(
                            i,
                            format!("Connected Coding Agent #{i:02}"),
                            caps,
                            (u * 1_250_000, held, u * 12_500_000, held),
                        )
                    })
                    .collect(),
                None,
            ),
        }
    }
}

pub use imp::*;
