//! Dev-only `/break-ui` preview fixtures for Connected Apps & Agent Home (19 MCP domains).
//! Honesty contract: `BreakUiMode::Normal` NEVER fabricates proposals, packs, jobs, leases, grants, or activity.

use super::state::{PermissionGrantUiRow, RemoteLeaseUiRow};
use cloak_core::agent_home::JobState;
use cloak_core::app_platform::PendingProposalStatus;
use cloak_core::permissions::{ContextPermissionScope, PermissionDuration};
use cloak_ui_kit::{
    BreakUiMode, WORST_EMAIL, WORST_HASH, WORST_MARKUP, WORST_MULTILINE, WORST_NAME,
    WORST_SHORT_NAME, WORST_SUFFIX_NAME, WORST_VIETNAMESE, WORST_ZWJ_EMOJI, pick, pipe_parse,
};
use std::collections::BTreeSet;
use uuid::Uuid;

/// All 19 canonical Agent Home MCP domains (17 core + Zama + Arcium Blackthorn).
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

/// Normalizes domain IDs emitted by `cloak_core::app_platform::collect_pending_proposals`
/// to match the canonical filter chip IDs in `ALL_MCP_DOMAINS`.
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

fn mk_prop(
    id: &str,
    dom: (&str, &str),
    text: (String, String, &str),
    status: PendingProposalStatus,
    stale: Option<String>,
    cost: Option<u64>,
) -> UnifiedProposalRow {
    UnifiedProposalRow {
        id: id.into(),
        domain_id: dom.0.into(),
        domain_title: dom.1.into(),
        title: text.0,
        exact_effect: text.1,
        proposed_by: text.2.into(),
        status,
        stale_reason: stale,
        cost_micro_usd: cost,
        wallet_proposal_id: None,
    }
}

pub fn preview_remote_leases(
    mode: BreakUiMode,
    dismissed: &BTreeSet<String>,
) -> Vec<RemoteLeaseUiRow> {
    const ROWS: &[&str] = &[
        "rmcp-preview-01|Preview Cloud Hermes Runner|cloak-rmcp-7f2a…|42|5|19|2",
        "rmcp-worst-01|enterprise-eu-automated-release-orchestrator-runner-01|cloak-rmcp-ffff9999…|5|14|9842|47",
    ];
    let pick_rows: &[&str] = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => &[],
        BreakUiMode::One => &ROWS[..1],
        BreakUiMode::WorstCase | BreakUiMode::Huge => ROWS,
    };
    pipe_parse(pick_rows, 7, |p| RemoteLeaseUiRow {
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
    let mk =
        |id: &str, app: &str, scope, duration, remaining_uses, budget: &str| PermissionGrantUiRow {
            id: id.into(),
            app_name: app.into(),
            scope,
            duration,
            remaining_uses,
            budget_label: budget.into(),
        };
    let items = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![mk(
            "grant-preview-01",
            "Claude Code",
            ContextPermissionScope::ReadLibraryFiles,
            PermissionDuration::OneHour,
            Some(12),
            "$2.50 remaining",
        )],
        BreakUiMode::WorstCase => vec![
            mk(
                "grant-worst-01",
                "UnbreakableLongThirdPartyCodingAgentWorkspaceRunnerApp-v2026.12",
                ContextPermissionScope::ReadLibraryFiles,
                PermissionDuration::Once,
                Some(1),
                "$999,999.99 remaining",
            ),
            mk(
                "grant-preview-02",
                "Hermes",
                ContextPermissionScope::ReadProjects,
                PermissionDuration::UntilRevoked,
                None,
                "Local $0",
            ),
        ],
        BreakUiMode::Huge => (1..=1_000)
            .map(|i| {
                mk(
                    &format!("grant-large-{i:04}"),
                    &format!("ThirdPartyCodingAgentWorkspaceRunnerApp-{i:04}"),
                    ContextPermissionScope::ReadProjects,
                    PermissionDuration::OneHour,
                    None,
                    "No spend cap",
                )
            })
            .collect(),
    };
    items
        .into_iter()
        .filter(|g| !dismissed.contains(&g.id))
        .collect()
}

pub fn build_unified_proposals(
    mode: BreakUiMode,
    policy_epoch: u64,
    offline: bool,
) -> Vec<UnifiedProposalRow> {
    use PendingProposalStatus as S;
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![mk_prop(
            "prop-one-1",
            ("agent_home_packs", "Agent Home Packs"),
            ("Commit handoff summary to Juniper Pottery pack".into(), "Write 1 owner-only handoff (0600).".into(), "Claude Code"),
            S::Pending,
            None,
            None,
        )],
        BreakUiMode::WorstCase => vec![
            mk_prop(
                "prop-wc-1",
                ("taskmarket", "Taskmarket"),
                (
                    format!("{WORST_NAME} · Submit benchmark bundle #9948271"),
                    format!("Upload redacted archive ({WORST_HASH}) to Taskmarket"),
                    WORST_EMAIL,
                ),
                if offline { S::Stale } else { S::Pending },
                offline.then(|| "Strict Offline Session active — submission blocked.".into()),
                Some(4_950_000),
            ),
            mk_prop(
                "prop-wc-2",
                ("aztec_zkmoney", "Aztec zk.money"),
                (
                    format!("{WORST_SHORT_NAME} · Shielded note reconciliation (PolicyEpoch mismatch)"),
                    format!("Re-prepare shielded approval · {WORST_MARKUP} · {WORST_MULTILINE}"),
                    WORST_SUFFIX_NAME,
                ),
                S::Stale,
                Some(format!("Prepared under stale epoch; current is {policy_epoch}.")),
                Some(25_000_001),
            ),
            mk_prop(
                "prop-wc-3",
                ("science_bio_mol", "Bio & Molecule"),
                (
                    format!("{WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE} · BioEmu2-MLX (日本語ラボ)"),
                    "Local draft room only · Rights not computed by Cloak.".into(),
                    "marimo Notebook Agent",
                ),
                S::Pending,
                None,
                None,
            ),
        ],
        BreakUiMode::Huge => (0..1_020usize)
            .map(|i| {
                let (dom_id, dom_title) = ALL_MCP_DOMAINS[i % ALL_MCP_DOMAINS.len()];
                let stale = offline || (i % 19 == 0);
                mk_prop(
                    &format!("prop-huge-{i:04}"),
                    (dom_id, dom_title),
                    (
                        format!("{dom_title} proposal #{:04} · review staged effect", i + 1),
                        format!("Canonical JCS digest bound to epoch {policy_epoch} (0 unapproved writes)."),
                        pick(i % 2 == 0, "Claude Code", "Hermes"),
                    ),
                    if stale { S::Stale } else { S::Pending },
                    stale.then(|| "Policy epoch or offline posture requires re-check.".into()),
                    (i % 4 == 0).then_some(((i as u64 % 25) + 1) * 50_000),
                )
            })
            .collect(),
    }
}

pub fn build_context_packs(mode: BreakUiMode) -> Vec<ContextPackUiRow> {
    const ROWS: &[&str] = &[
        "pack-juniper|Juniper Pottery|3|sha256:4a9c71e2b8f014c9d3a108f2e6b7c5412a8e910f|1|ReadProjects · WritePackHandoffs",
        "pack-gpui|Regents Cloak Desktop Rebuild|11|sha256:9c18d4e07f5a3b2c1d8e6f4a0921b3c7d5e8f1a2|7|ReadLibraryFiles · ReadProjects",
    ];
    let slice: &[&str] = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => &[],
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
            "Handoff committed + Ed25519 receipt sealed.",
            "10m ago",
        ),
        (
            "job-7b22f0",
            "agent_home.handoff.commit",
            JobState::PartialCompleted,
            "Artifact written; receipt seal ready for recovery.",
            "1h ago",
        ),
        (
            "job-4e88d1",
            "local_ai.lora.plan",
            JobState::Queued,
            "Awaiting owner review before starting local MLX run.",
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
    let mk = |seq, category, source: String, title: String, detail: String, outcome, ts: String| {
        LiveActivityRow {
            request_id: None,
            seq,
            category,
            source,
            title,
            detail,
            outcome,
            timestamp_label: ts,
        }
    };
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![mk(
            base_seq + 1,
            "Firewall",
            "Claude Code".into(),
            "Privacy Shield rewrote 2 personal details".into(),
            "Rehydrated locally; 0 secrets exposed.".into(),
            "Masked",
            "Just now".into(),
        )],
        BreakUiMode::WorstCase => vec![
            mk(
                base_seq + 1,
                "Firewall",
                format!("{WORST_NAME} · {WORST_EMAIL}"),
                "Blocked Stripe live key + AWS key before localhost:8742".into(),
                "0 bytes transmitted · Automatic secret blocking active.".into(),
                "Blocked",
                "2m ago".into(),
            ),
            mk(
                base_seq + 2,
                "MCP",
                "Hermes (Remote MCP Lease cloak-rmcp-7f2a…)".into(),
                "Denied cloak_tm_propose_action (not in remote allowlist)".into(),
                "MCP Authz enforces remoteAllowedByDefault=false.".into(),
                "Denied",
                "14m ago".into(),
            ),
            mk(
                base_seq + 3,
                "Lifecycle",
                "Cloak Host".into(),
                "Hard-locked review session and cleared clipboard on sleep".into(),
                "Fresh presence snapshot required.".into(),
                "Locked",
                "1h ago".into(),
            ),
        ],
        BreakUiMode::Huge => {
            const CATS: &[&str] = &["Firewall", "MCP", "Proposals", "Lifecycle"];
            const SRCS: &[&str] = &[
                "Claude Code",
                "Hermes",
                "OpenCode",
                "Codex",
                "Aider",
                "Zed",
                "Cloak Host",
            ];
            const OUTS: &[&str] = &["Allowed", "Masked", "Blocked", "Logged"];
            (0..1_080usize)
                .map(|i| {
                    let (seq, cat) = (base_seq + i as u64 + 1, CATS[i % CATS.len()]);
                    mk(
                        seq,
                        cat,
                        SRCS[i % SRCS.len()].into(),
                        format!("Virtualized event #{:04} · {cat}", i + 1),
                        format!("127.0.0.1:8742 · policy seq {seq}"),
                        OUTS[i % OUTS.len()],
                        format!("{}m ago", i + 1),
                    )
                })
                .collect()
        }
    }
}
