//! Connected Apps & Agent Home shared row models and dev-only `/break-ui` fixtures.
//! Honesty contract: release builds without `fixture-pilot` compile zero synthetic fixtures.

use super::state::{PermissionGrantUiRow, RemoteLeaseUiRow};
use cloak_core::agent_home::JobState;
use cloak_core::app_platform::PendingProposalStatus;
use cloak_ui_kit::BreakUiMode;
use std::collections::BTreeSet;
use uuid::Uuid;

/// All canonical Agent Home MCP domains.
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
        "science" | "bio" | "molecule" => "science_bio_mol".into(),
        "agent_home" => "agent_home_packs".into(),
        "regents" => "regents_work".into(),
        "aztec" => "aztec_zkmoney".into(),
        other => other.to_owned(),
    }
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
pub struct ContextPackUiRow {
    pub id: String,
    pub title: String,
    pub version: u64,
    pub sha256: String,
    pub handoff_count: usize,
    pub scopes_summary: String,
}

#[derive(Debug, Clone)]
pub struct JobJournalUiRow {
    pub job_id: String,
    pub op_id: String,
    pub state: JobState,
    pub summary: String,
    pub updated_label: String,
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
pub fn preview_remote_leases(_: BreakUiMode, _: &BTreeSet<String>) -> Vec<RemoteLeaseUiRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn preview_perm_grants(_: BreakUiMode, _: &BTreeSet<String>) -> Vec<PermissionGrantUiRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_unified_proposals(_: BreakUiMode, _: u64, _: bool) -> Vec<UnifiedProposalRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_context_packs(_: BreakUiMode) -> Vec<ContextPackUiRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_job_journal_rows(_: BreakUiMode) -> Vec<JobJournalUiRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub fn build_extra_activity_rows(_: BreakUiMode, _: u64) -> Vec<LiveActivityRow> {
    Vec::new()
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod fixtures {
    use super::*;
    use cloak_core::permissions::{ContextPermissionScope, PermissionDuration};
    use cloak_ui_kit::{WORST_EMAIL, WORST_HASH, WORST_NAME, pick, pipe_parse};

    pub fn preview_remote_leases(
        mode: BreakUiMode,
        dismissed: &BTreeSet<String>,
    ) -> Vec<RemoteLeaseUiRow> {
        const ROWS: &[&str] = &[
            "rmcp-preview-01|Preview Cloud Hermes Runner|cloak-rmcp-7f2a…|42|5|19|2",
            "rmcp-worst-01|enterprise-eu-automated-release-orchestrator-runner-01|cloak-rmcp-ffff9999…|5|14|9842|47",
        ];
        let slice = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => &[][..],
            BreakUiMode::One => &ROWS[..1],
            BreakUiMode::WorstCase | BreakUiMode::Huge => ROWS,
        };
        pipe_parse(slice, 7, |p| RemoteLeaseUiRow {
            id: p[0].into(),
            label: p[1].into(),
            token_prefix: p[2].into(),
            remaining_minutes: p[3].parse().unwrap_or(0),
            allowed_tool_count: p[4].parse().unwrap_or(0),
            call_count: p[5].parse().unwrap_or(0),
            secrets_redacted: p[6].parse().unwrap_or(0),
        })
        .into_iter()
        .filter(|l| !dismissed.contains(&l.id))
        .collect()
    }

    pub fn preview_perm_grants(
        mode: BreakUiMode,
        dismissed: &BTreeSet<String>,
    ) -> Vec<PermissionGrantUiRow> {
        let rows = [
            (
                "grant-preview-01",
                "Claude Code",
                ContextPermissionScope::ReadLibraryFiles,
                PermissionDuration::OneHour,
                Some(12),
                "$2.50 remaining",
            ),
            (
                "grant-worst-01",
                "UnbreakableLongThirdPartyCodingAgentWorkspaceRunnerApp-v2026.12",
                ContextPermissionScope::ReadProjects,
                PermissionDuration::Once,
                Some(1),
                "$999,999.99 remaining",
            ),
        ];
        let n = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase | BreakUiMode::Huge => rows.len(),
        };
        rows[..n]
            .iter()
            .filter(|r| !dismissed.contains(r.0))
            .map(
                |&(id, app, scope, duration, remaining_uses, budget)| PermissionGrantUiRow {
                    id: id.into(),
                    app_name: app.into(),
                    scope,
                    duration,
                    remaining_uses,
                    budget_label: budget.into(),
                },
            )
            .collect()
    }

    pub fn build_unified_proposals(
        mode: BreakUiMode,
        policy_epoch: u64,
        offline: bool,
    ) -> Vec<UnifiedProposalRow> {
        let count = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => return Vec::new(),
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase => 3,
            BreakUiMode::Huge => 1_020,
        };
        (0..count)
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
                    proposed_by: pick(i % 2 == 0, "Claude Code", WORST_EMAIL).into(),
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

    pub fn build_context_packs(mode: BreakUiMode) -> Vec<ContextPackUiRow> {
        const ROWS: &[&str] = &[
            "pack-juniper|Juniper Pottery|3|sha256:4a9c71e2b8f014c9d3a108f2e6b7c5412a8e910f|1|ReadProjects · WritePackHandoffs",
            "pack-gpui|Regents Cloak Desktop Rebuild|11|sha256:9c18d4e07f5a3b2c1d8e6f4a0921b3c7d5e8f1a2|7|ReadLibraryFiles · ReadProjects",
        ];
        let slice = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => &[][..],
            BreakUiMode::One => &ROWS[..1],
            BreakUiMode::WorstCase | BreakUiMode::Huge => ROWS,
        };
        pipe_parse(slice, 6, |p| ContextPackUiRow {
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

    pub fn build_job_journal_rows(mode: BreakUiMode) -> Vec<JobJournalUiRow> {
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
        let n = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => 0,
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase | BreakUiMode::Huge => all.len(),
        };
        all[..n]
            .iter()
            .map(
                |&(job_id, op_id, state, summary, updated)| JobJournalUiRow {
                    job_id: job_id.into(),
                    op_id: op_id.into(),
                    state,
                    summary: summary.into(),
                    updated_label: updated.into(),
                },
            )
            .collect()
    }

    pub fn build_extra_activity_rows(mode: BreakUiMode, base_seq: u64) -> Vec<LiveActivityRow> {
        const CATS: &[&str] = &["Firewall", "MCP", "Proposals", "Lifecycle"];
        const OUTS: &[&str] = &["Allowed", "Masked", "Blocked", "Logged"];
        let count = match mode {
            BreakUiMode::Normal | BreakUiMode::Empty => return Vec::new(),
            BreakUiMode::One => 1,
            BreakUiMode::WorstCase => 3,
            BreakUiMode::Huge => 1_080,
        };
        (0..count)
            .map(|i| {
                let seq = base_seq + i as u64 + 1;
                let cat = CATS[i % CATS.len()];
                LiveActivityRow {
                    request_id: None,
                    seq,
                    category: cat,
                    source: if mode == BreakUiMode::WorstCase && i == 0 {
                        format!("{WORST_NAME} · {WORST_EMAIL}")
                    } else {
                        pick(i % 2 == 0, "Claude Code", "Hermes").into()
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

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub use fixtures::{
    build_context_packs, build_extra_activity_rows, build_job_journal_rows,
    build_unified_proposals, preview_perm_grants, preview_remote_leases,
};
