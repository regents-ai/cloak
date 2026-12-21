//! Connected Apps & Agent Home shared row models and dev-only `/break-ui` fixtures.
//! Release builds without `fixture-pilot` compile zero synthetic fixtures.

use cloak_core::agent_home::JobState;
use cloak_core::app_platform::PendingProposalStatus;
use cloak_core::permissions::PermissionGrant;
use cloak_core::remote_mcp::RemoteMcpLeaseSummary;
use cloak_ui_kit::{BreakUiHarness, BreakUiMode, Format};
const WORST_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_NAME;
const WORST_EMAIL: &str = cloak_ui_kit::BreakUiHarness::WORST_EMAIL;
const WORST_HASH: &str = cloak_ui_kit::BreakUiHarness::WORST_HASH;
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
    pub full_job_id: Option<Uuid>,
    pub proposal_id: Option<Uuid>,
    pub can_recover_handoff: bool,
    pub can_request_stop: bool,
    pub can_confirm_stop: bool,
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
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod imp {
    use super::*;
    use chrono::Utc;
    use cloak_core::permissions::{ContextPermissionScope as S, PermissionDuration as D};

    fn slice<T>(mode: BreakUiMode, rows: &[T]) -> &[T] {
        match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => &[],
            BreakUiMode::One => &rows[..rows.len().min(1)],
            BreakUiMode::WorstCase | BreakUiMode::Huge => rows,
        }
    }

    fn count(mode: BreakUiMode, huge: usize) -> usize {
        match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase => 3,
            BreakUiMode::Huge => huge,
        }
    }

    pub fn preview_remote_leases(
        mode: BreakUiMode,
        dismissed: &BTreeSet<String>,
    ) -> Vec<RemoteMcpLeaseSummary> {
        const ROWS: &[&str] = &[
            "rmcp-preview-01|Preview Cloud Hermes Runner|cloak-rmcp-7f2a…|42|5|19|2",
            "rmcp-worst-01|enterprise-eu-automated-release-orchestrator-runner-01|cloak-rmcp-ffff9999…|5|14|9842|47",
        ];
        Format::pipe_parse(slice(mode, ROWS), 7, |p| RemoteMcpLeaseSummary {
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
        .filter(|l| !dismissed.contains(&l.id))
        .collect()
    }

    pub fn preview_perm_grants(
        mode: BreakUiMode,
        dismissed: &BTreeSet<String>,
    ) -> Vec<PermissionGrant> {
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
        slice(mode, &rows)
            .iter()
            .filter_map(|&(raw, app, scope, duration, uses, cap)| {
                let id = Uuid::from_u128(raw);
                (!dismissed.contains(&id.to_string())).then(|| PermissionGrant {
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
        policy_epoch: u64,
        offline: bool,
    ) -> Vec<UnifiedProposalRow> {
        (0..count(mode, 1_020))
            .map(|i| {
                let (dom_id, dom_title) = ALL_MCP_DOMAINS[i % ALL_MCP_DOMAINS.len()];
                let stale = offline || (mode == BreakUiMode::WorstCase && i == 1) || (i % 19 == 0);
                UnifiedProposalRow {
                    id: format!("prop-{}-{i:04}", mode.id()),
                    domain_id: dom_id.into(),
                    domain_title: dom_title.into(),
                    title: if mode == BreakUiMode::WorstCase && i == 0 {
                        format!("{WORST_NAME} · Submit benchmark bundle")
                    } else {
                        format!("{dom_title} proposal #{:04}", i + 1)
                    },
                    exact_effect: format!(
                        "Canonical JCS digest bound to epoch {policy_epoch} ({WORST_HASH})."
                    ),
                    proposed_by: Format::pick(
                        i % 2 == 0,
                        "Claude Code",
                        BreakUiHarness::WORST_EMAIL,
                    )
                    .into(),
                    status: if stale {
                        PendingProposalStatus::Stale
                    } else {
                        PendingProposalStatus::Pending
                    },
                    stale_reason: stale.then(|| {
                        format!("Policy epoch {policy_epoch} or offline requires re-check.")
                    }),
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
        Format::pipe_parse(slice(mode, ROWS), 6, |p| ContextPackRow {
            id: p[0].into(),
            title: if mode == BreakUiMode::WorstCase && p[0] == "pack-juniper" {
                format!("Juniper Pottery · {WORST_NAME}")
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
        slice(mode, &all)
            .iter()
            .map(|&(job_id, op_id, state, summary, updated)| JobRow {
                job_id: job_id.into(),
                op_id: op_id.into(),
                state,
                summary: summary.into(),
                updated_label: updated.into(),
                full_job_id: None,
                proposal_id: None,
                can_recover_handoff: false,
                can_request_stop: false,
                can_confirm_stop: false,
            })
            .collect()
    }

    pub fn build_extra_activity_rows(mode: BreakUiMode, base_seq: u64) -> Vec<LiveActivityRow> {
        const CATS: &[&str] = &["Firewall", "MCP", "Proposals", "Lifecycle"];
        const OUTS: &[&str] = &["Allowed", "Masked", "Blocked", "Logged"];
        (0..count(mode, 1_080))
            .map(|i| {
                let (seq, cat) = (base_seq + i as u64 + 1, CATS[i % CATS.len()]);
                LiveActivityRow {
                    request_id: None,
                    seq,
                    category: cat,
                    source: if mode == BreakUiMode::WorstCase && i == 0 {
                        format!("{WORST_NAME} · {WORST_EMAIL}")
                    } else {
                        Format::pick(i % 2 == 0, "Claude Code", "Hermes").into()
                    },
                    title: format!("Virtualized event #{:04} · {cat}", i + 1),
                    detail: format!("127.0.0.1:8742 · policy seq {seq}"),
                    outcome: OUTS[i % OUTS.len()],
                    timestamp_label: format!("{}m ago", i + 1),
                }
            })
            .collect()
    }
}

pub use imp::*;
