//! Declarative schema for all 12 Local Work tabs, Action-Graph readiness engine,
//! `ApprovalBindingV3` review model, and dev-only `/break-ui` datasets.
//! Pure market row builders, isolated Taskmarket drafts, Arkhai classifiers, and Visa fixture
//! revalidation live in `cloak-pack-work-markets::catalog`.

use super::shell::app_shell::WorkPosture;
use crate::router::cloud_settings_anchor;
use crate::spheres::local::{notebook_trust_label, runtime_kind_label};
use crate::spheres::settings::SettingsAnchor;
use cloak_core::app_platform::MalibuHostProposal;
#[cfg(feature = "pack-work-markets")]
use cloak_core::arkhai::{AgentDealProposal, AlkahestDeal};
use cloak_core::notebooks::{NotebookDocument, NotebookPublishStatus};
#[cfg(feature = "pack-work-markets")]
use cloak_core::pearl::PearlUsageReceipt;
#[cfg(feature = "pack-work-markets")]
use cloak_core::poidh::{PoidhFeedItem, PoidhLocalDraft, PoidhOpRecord};
use cloak_core::science::{ScienceOpKind, ScienceOpPhase, ScienceOperation, SciencePrivacyProfile};
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-work-markets")]
use cloak_core::taskmarket::{RichTaskDetail, RichTaskSummary};
#[cfg(feature = "pack-work-markets")]
use cloak_core::visa::{self, Brief, Command, VisaProposal};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::DesktopService;
#[cfg(feature = "pack-work-markets")]
pub use cloak_pack_work_markets::catalog::{
    IsolatedTaskmarketDraft, TaskmarketPublicBrief, arkhai_stage_label, check_visa_tempo_collision,
    is_arkhai_deal_in_flight, parse_canonical_arkhai_quote_line,
};
#[cfg(feature = "pack-work-markets")]
pub(super) use cloak_pack_work_markets::catalog::{
    LiveVisaPosture, MarketRowData, VisaDraft, arkhai_deal_operation, arkhai_evidence_label,
    revalidate_visa_free_fixture, row_from_arkhai_deal, row_from_arkhai_proposal,
    row_from_pearl_receipt, row_from_poidh_draft, row_from_poidh_feed_item, row_from_poidh_op,
    row_from_taskmarket_detail, row_from_taskmarket_summary,
};
use cloak_platform::PlatformCapabilities;
use cloak_ui_kit::{BreakUiHarness, BreakUiMode, Format, NoticeTone};
#[cfg(feature = "pack-work-markets")]
use serde_json::json;
#[cfg(feature = "pack-work-markets")]
use std::collections::{BTreeMap, BTreeSet};

#[cfg(not(feature = "pack-work-markets"))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskmarketPublicBrief {
    pub reference_code: Option<String>,
    pub description: String,
    pub is_full_detail: bool,
}

const fn science_op_kind_label(kind: ScienceOpKind) -> &'static str {
    match kind {
        ScienceOpKind::BiosLiteratureResearch => "Literature research",
        ScienceOpKind::StageOpenLabsPost => "Stage OpenLabs post",
        ScienceOpKind::MoleculeStageUpload => "Stage Molecule upload",
        ScienceOpKind::MoleculeRoleChange => "Molecule role change",
        ScienceOpKind::LaunchpadAction => "Launchpad action",
        ScienceOpKind::MoleculeTokenizationProposal => "Tokenization proposal",
    }
}

const fn science_op_phase_label(phase: ScienceOpPhase) -> &'static str {
    match phase {
        ScienceOpPhase::Prepared => "Prepared",
        ScienceOpPhase::Approved => "Approved",
        ScienceOpPhase::ChallengeRequested => "Challenge requested",
        ScienceOpPhase::PaymentSigned => "Payment signed",
        ScienceOpPhase::Dispatched => "Dispatched",
        ScienceOpPhase::Reconciling => "Reconciling",
        ScienceOpPhase::Completed => "Completed",
        ScienceOpPhase::Failed => "Failed",
        ScienceOpPhase::Cancelled => "Cancelled",
    }
}

const fn science_privacy_label(profile: SciencePrivacyProfile) -> &'static str {
    match profile {
        SciencePrivacyProfile::LocalOnly => "Local only",
        SciencePrivacyProfile::ResearchNetwork => "Research network",
        SciencePrivacyProfile::Publish => "Publish",
        SciencePrivacyProfile::Financial => "Financial",
        SciencePrivacyProfile::Legal => "Legal",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum WorkTabId {
    #[default]
    Overview,
    Darkbloom,
    Antseed,
    Malibu,
    Taskmarket,
    Poidh,
    Arkhai,
    Yukon,
    Bio,
    Pearl,
    Imd,
    Visa,
}

impl WorkTabId {
    pub const ALL: &'static [Self] = &[
        Self::Overview,
        Self::Darkbloom,
        Self::Antseed,
        Self::Malibu,
        Self::Taskmarket,
        Self::Poidh,
        Self::Arkhai,
        Self::Yukon,
        Self::Bio,
        Self::Pearl,
        Self::Imd,
        Self::Visa,
    ];
    pub const fn slug(self) -> &'static str {
        self.spec().slug
    }
    pub const fn spec(self) -> &'static WorkTabSpec {
        &WORK_TAB_SPECS[self as usize]
    }
    pub fn from_slug(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "arkhai-scm" => Self::Arkhai,
            "molecule" | "bio-molecule" => Self::Bio,
            "visa-cli" => Self::Visa,
            slug => WORK_TAB_SPECS
                .iter()
                .find(|spec| spec.slug == slug)
                .map_or(Self::Overview, |spec| spec.id),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkCategory {
    Summary,
    EarnCompute,
    MarketsBounties,
    ScienceBio,
    MonitoringQuotes,
}

impl WorkCategory {
    pub const ALL: &'static [Self] = &[
        Self::Summary,
        Self::EarnCompute,
        Self::MarketsBounties,
        Self::ScienceBio,
        Self::MonitoringQuotes,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::EarnCompute => "Earn & Compute",
            Self::MarketsBounties => "Markets & Bounties",
            Self::ScienceBio => "Science & Bio",
            Self::MonitoringQuotes => "Monitoring & Quotes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformSupportKind {
    CrossPlatform,
    MacOsAppleSiliconHostOnly,
    ClientAllOsHostMacSilicon,
}

#[derive(Debug, Clone, Copy)]
pub struct WorkTabSpec {
    pub id: WorkTabId,
    pub slug: &'static str,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub category: WorkCategory,
    pub support: PlatformSupportKind,
    pub requires_private_cloud_online: bool,
    pub requires_tor_for_shielded_step: bool,
    pub mcp_domain: &'static str,
    pub mcp_tools_csv: &'static str,
    pub filter_hint: &'static str,
    pub item_nouns: (&'static str, &'static str),
    pub facets_pipe: &'static str,
}

use PlatformSupportKind::{
    ClientAllOsHostMacSilicon as ClientMac, CrossPlatform as AllOs,
    MacOsAppleSiliconHostOnly as MacHost,
};
use WorkCategory::{
    EarnCompute as Earn, MarketsBounties as Mkt, MonitoringQuotes as Mon, ScienceBio as Sci,
    Summary as Sum,
};

const fn tab(
    (id, slug, label): (WorkTabId, &'static str, &'static str),
    subtitle: &'static str,
    (category, support, requirements): (WorkCategory, PlatformSupportKind, u8),
    mcp_tools_csv: &'static str,
    filter_hint: &'static str,
    item_nouns: (&'static str, &'static str),
    facets_pipe: &'static str,
) -> WorkTabSpec {
    WorkTabSpec {
        id,
        slug,
        label,
        subtitle,
        category,
        support,
        requires_private_cloud_online: (requirements & 1) != 0,
        requires_tor_for_shielded_step: (requirements & 2) != 0,
        mcp_domain: match id {
            WorkTabId::Overview => "work.overview",
            WorkTabId::Bio => "science_bio_mol",
            _ => slug,
        },
        mcp_tools_csv,
        filter_hint,
        item_nouns,
        facets_pipe,
    }
}

pub const WORK_TAB_SPECS: [WorkTabSpec; 12] = [
    tab(
        (WorkTabId::Overview, "overview", "Overview"),
        "Cross-Work activity, earnings, capabilities, and quick launch.",
        (Sum, AllOs, 0),
        "",
        "activity or integration",
        ("activity record", "activity records"),
        "All|Ready|Needs Review|Local",
    ),
    tab(
        (WorkTabId::Darkbloom, "darkbloom", "Darkbloom"),
        "Apple Silicon host console, MemoryGovernor lease, loopback MCP.",
        (Earn, MacHost, 1),
        concat!(
            "cloak_darkbloom_status, cloak_darkbloom_models, cloak_darkbloom_hardware, ",
            "cloak_darkbloom_earnings, cloak_darkbloom_switch_model, cloak_darkbloom_autopilot",
        ),
        "model or telemetry",
        ("serving model", "serving models"),
        "All|Downloaded|Autopilot|Hardware",
    ),
    tab(
        (WorkTabId::Antseed, "antseed", "Antseed"),
        crate::state::ANTSEED_DESCRIPTION,
        (Earn, AllOs, 1),
        "cloak_antseed_health, cloak_antseed_market_search, cloak_antseed_job_status, cloak_antseed_propose_action",
        "peerId@service or model",
        ("peer offer", "peer offers"),
        "All|Lowest Cost|Reuse Ready|Colony",
    ),
    tab(
        (WorkTabId::Malibu, "malibu", "Malibu"),
        "Live pool status, HF-repo alias bridge, Incognito route, MLX host.",
        (Earn, ClientMac, 1),
        "cloak_malibu_pool_status, cloak_malibu_models, cloak_malibu_route_plan",
        "pool model or HF alias",
        ("pool model", "pool models"),
        "All|Online|HF Aliased|MLX Host",
    ),
    tab(
        (WorkTabId::Taskmarket, "taskmarket", "Taskmarket"),
        "Unlisted task lookup, isolated Local Chat drafts, holdout staging.",
        (Mkt, AllOs, 1),
        "cloak_tm_list_tasks, cloak_tm_stage_and_check, cloak_tm_propose_action, cloak_tm_reconcile_op",
        "TSK- ID, link, or keyword",
        ("task", "tasks"),
        "All|Base 8453|Tempo 4217|Holdout|Reconcile",
    ),
    tab(
        (WorkTabId::Poidh, "poidh", "POIDH"),
        "Multi-chain proof bounties, EXIF preflight, IPFS pin, Tor Step-1.",
        (Mkt, AllOs, 3),
        concat!(
            "cloak_poidh_status, cloak_poidh_list_bounties, cloak_poidh_verify_bounty, ",
            "cloak_poidh_list_claims, cloak_poidh_account_summary, ",
            "cloak_poidh_pending_withdrawals, cloak_poidh_preflight_proof, cloak_poidh_propose_tx",
        ),
        "bounty, claim, or chain",
        ("bounty claim", "bounty claims"),
        "All|Open|Voting|Withdrawable|Drafts|Closed",
    ),
    tab(
        (WorkTabId::Arkhai, "arkhai", "Arkhai SCM"),
        "Compare compute and API credits, manage escrow and publish offers.",
        (Mkt, AllOs, 0),
        concat!(
            "cloak_arkhai_compare_quotes, cloak_arkhai_route_intent, cloak_arkhai_propose_deal, ",
            "cloak_arkhai_verify_hardware, cloak_arkhai_deal_status, ",
            "cloak_arkhai_fetch_live_listings",
        ),
        "escrow hash or counterparty",
        ("SCM deal", "SCM deals"),
        "All|Lockable|Pending Reconcile|Reclaimable",
    ),
    tab(
        (WorkTabId::Yukon, "yukon", "Yukon"),
        "Research Workbench, frontier/Pareto, safe checkout inspector.",
        (Mkt, AllOs, 1),
        "cloak_yukon_challenges, cloak_yukon_inspect_checkout, cloak_yukon_preflight_scan, cloak_yukon_ops",
        "track, receipt, or run",
        ("research run", "research runs"),
        "All|Frontier|Pareto|Staged Op",
    ),
    tab(
        (WorkTabId::Bio, "bio", "Bio & Molecule"),
        "Explore 3D structures and BioEmu2-MLX, open notebooks, review evidence, scan lab files, and manage funding and IP proposals.",
        (Sci, AllOs, 0),
        "cloak_bio_search_research, cloak_mol_list_files, cloak_mol_stage_upload, cloak_notebook_create",
        "notebook, operation, or lab ID",
        ("science record", "science records"),
        "All|IP X-Ray|Evidence|Molecule Lab|BioEmu2",
    ),
    tab(
        (WorkTabId::Pearl, "pearl", "Pearl"),
        crate::state::PEARL_DESCRIPTION,
        (Earn, AllOs, 1),
        concat!(
            "cloak_pearl_status, cloak_pearl_list_models, cloak_pearl_validate_json, ",
            "cloak_pearl_check_tool_call, cloak_pearl_propose_run, cloak_pearl_audit_receipts",
        ),
        "model, agent, or residency",
        ("Pearl entry", "Pearl entries"),
        "All|Coding Agents|EU Residency|Global & Custom",
    ),
    tab(
        (WorkTabId::Imd, "imd", "IMD"),
        "Watch wallets and seats, review requests, and track payments on Ethereum.",
        (Mon, AllOs, 1),
        concat!(
            "cloak_imd_status, cloak_imd_list_workers, cloak_imd_get_worker, ",
            "cloak_imd_list_activity, cloak_imd_get_work_detail, cloak_imd_draft_request, ",
            "cloak_imd_propose_request, cloak_imd_reconcile_order",
        ),
        "worker, quote, or draft",
        ("IMD item", "IMD items"),
        "All|Cached|Quarantined|Quote Ready",
    ),
    tab(
        (WorkTabId::Visa, "visa", "Visa CLI Work"),
        "Save and review drafts on this device, even offline.",
        (Mkt, AllOs, 0),
        "cloak_visa_status, cloak_visa_list_tasks, cloak_visa_draft_save, cloak_visa_review_draft, cloak_visa_propose_submission",
        "zero-fee bounty or draft",
        ("Visa bounty", "Visa bounties"),
        "All|Zero-Fee Eligible|Local Draft|Tempo Guard",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockerSeverity {
    Blocking,
    Advisory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReadinessActionKind {
    OpenSettings(SettingsAnchor),
    ReviewProposal,
    ReconcileAll,
    ClearCollision,
    None,
}

#[derive(Clone)]
pub struct ActionBlocker {
    pub code: &'static str,
    pub severity: BlockerSeverity,
    pub title: String,
    pub detail: String,
    pub cta_label: Option<&'static str>,
    pub cta_kind: ReadinessActionKind,
    pub tone: NoticeTone,
}

#[derive(Debug, Clone)]
pub struct ActionGraphInput {
    pub tab: WorkTabId,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
    pub caps: PlatformCapabilities,
    pub pending_reconcile_count: usize,
    pub has_tempo_collision: bool,
    pub pearl_cap_reached: bool,
    pub has_open_proposal: bool,
}

#[derive(Debug, Clone)]
pub struct WorkItemRow {
    pub id: String,
    pub tab: WorkTabId,
    pub title: String,
    pub subtitle: String,
    pub identifier: String,
    pub facet: String,
    pub status_label: String,
    pub amount_micro_usd: Option<u64>,
    pub amount_display: Option<String>,
    pub chain_id: Option<u64>,
    pub needs_reconcile: bool,
    pub flagged_untrusted: bool,
    pub supports_isolated_draft: bool,
    pub proposal_operation_id: Option<String>,
    pub detail_notes: Vec<(String, String)>,
    pub public_brief: Option<TaskmarketPublicBrief>,
}

fn note(label: &str, value: impl Into<String>) -> (String, String) {
    (label.to_owned(), value.into())
}

#[cfg(feature = "pack-work-markets")]
fn from_market_row(tab: WorkTabId, d: MarketRowData) -> WorkItemRow {
    WorkItemRow {
        id: d.id,
        tab,
        title: d.title,
        subtitle: d.subtitle,
        identifier: d.identifier,
        facet: d.facet,
        status_label: d.status_label,
        amount_micro_usd: d.amount_micro_usd,
        amount_display: d.amount_display,
        chain_id: d.chain_id,
        needs_reconcile: d.needs_reconcile,
        flagged_untrusted: d.flagged_untrusted,
        supports_isolated_draft: d.supports_isolated_draft,
        proposal_operation_id: d.proposal_operation_id,
        detail_notes: d.detail_notes,
        public_brief: d.public_brief,
    }
}

impl WorkItemRow {
    pub(super) fn base(tab: WorkTabId, id: String) -> Self {
        Self {
            id,
            tab,
            title: String::new(),
            subtitle: String::new(),
            identifier: String::new(),
            facet: String::new(),
            status_label: String::new(),
            amount_micro_usd: None,
            amount_display: None,
            chain_id: None,
            needs_reconcile: false,
            flagged_untrusted: false,
            supports_isolated_draft: false,
            proposal_operation_id: None,
            detail_notes: Vec::new(),
            public_brief: None,
        }
    }

    pub fn has_full_taskmarket_detail(&self) -> bool {
        self.public_brief.as_ref().is_some_and(|b| b.is_full_detail)
    }

    pub fn formatted_value(&self) -> Option<String> {
        self.amount_display
            .clone()
            .or_else(|| self.amount_micro_usd.map(Format::usd_micros))
    }

    pub fn matches_filter(&self, query: &str, facet: &str) -> bool {
        if facet != "All" && !self.facet.eq_ignore_ascii_case(facet) {
            return false;
        }
        let q = query.trim();
        if q.is_empty() {
            return true;
        }
        let reference = self
            .public_brief
            .as_ref()
            .and_then(|b| b.reference_code.as_deref());
        #[cfg(feature = "pack-work-markets")]
        if self.tab == WorkTabId::Taskmarket
            && let Some(lookup) = super::taskmarket::extract_task_lookup(q)
            && lookup.matches_row(&self.id, reference)
        {
            return true;
        }
        let ql = q.to_ascii_lowercase();
        [
            &self.id,
            &self.title,
            &self.subtitle,
            &self.identifier,
            &self.status_label,
            &self.facet,
        ]
        .iter()
        .any(|f| f.to_ascii_lowercase().contains(&ql))
            || reference.is_some_and(|code| code.to_ascii_lowercase().contains(&ql))
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_taskmarket_summary(
        sum: &RichTaskSummary,
        extra_body: &str,
        source_label: &str,
    ) -> Self {
        from_market_row(
            WorkTabId::Taskmarket,
            row_from_taskmarket_summary(sum, extra_body, source_label),
        )
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_taskmarket_detail(detail: &RichTaskDetail, api_base: &str) -> Self {
        from_market_row(
            WorkTabId::Taskmarket,
            row_from_taskmarket_detail(detail, api_base),
        )
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_arkhai_deal(deal: &AlkahestDeal) -> Self {
        from_market_row(WorkTabId::Arkhai, row_from_arkhai_deal(deal))
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_arkhai_proposal(prop: &AgentDealProposal) -> Self {
        from_market_row(WorkTabId::Arkhai, row_from_arkhai_proposal(prop))
    }

    pub fn from_bio_notebook(doc: &NotebookDocument) -> Self {
        let trust = notebook_trust_label(doc.trust_state);
        let is_bioemu = doc.title.to_ascii_lowercase().contains("bioemu")
            || doc
                .dependencies
                .iter()
                .any(|d| d.eq_ignore_ascii_case("mlx"));
        let pending_edits = doc.proposed_edits.iter().filter(|e| !e.committed).count();
        let pending_pub = doc
            .publish_proposals
            .iter()
            .filter(|p| p.status == NotebookPublishStatus::Prepared)
            .count();
        Self {
            title: doc.title.clone(),
            subtitle: format!(
                "marimo {} · {} · {trust}",
                doc.provenance.marimo_version,
                Format::plural(doc.cells.len(), "cell", "cells")
            ),
            identifier: doc.source_path.to_string_lossy().into_owned(),
            facet: Format::pick(is_bioemu, "BioEmu2", "Evidence").into(),
            status_label: trust.into(),
            needs_reconcile: pending_edits > 0 || pending_pub > 0,
            detail_notes: vec![
                note("Runtime", runtime_kind_label(doc.runtime_kind)),
                note("Network", doc.network_policy.label()),
                note(
                    "Dependencies",
                    if doc.dependencies.is_empty() {
                        "Pure Python stdlib".into()
                    } else {
                        doc.dependencies.join(", ")
                    },
                ),
                note("Pending Edits", pending_edits.to_string()),
                note("Pending Publishes", pending_pub.to_string()),
            ],
            ..Self::base(WorkTabId::Bio, doc.document_id.clone())
        }
    }

    pub fn from_bio_science_op(op: &ScienceOperation) -> Self {
        let kind = science_op_kind_label(op.kind);
        let phase = science_op_phase_label(op.phase);
        Self {
            title: op.summary.clone(),
            subtitle: op.exact_effect.clone(),
            identifier: op
                .target_lab_id
                .clone()
                .unwrap_or_else(|| format!("science: {kind}")),
            facet: Format::pick(op.target_lab_id.is_some(), "Molecule Lab", "IP X-Ray").into(),
            status_label: phase.into(),
            amount_micro_usd: op.payment_binding.as_ref().map(|b| b.max_cost_micro_usd),
            needs_reconcile: matches!(
                op.phase,
                ScienceOpPhase::Prepared | ScienceOpPhase::Reconciling
            ),
            detail_notes: vec![
                note("Kind", kind),
                note("Phase", phase),
                note("Privacy", science_privacy_label(op.privacy_profile)),
            ],
            ..Self::base(WorkTabId::Bio, op.op_id.to_string())
        }
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_pearl_receipt(r: &PearlUsageReceipt, custom_base_url: Option<&str>) -> Self {
        from_market_row(WorkTabId::Pearl, row_from_pearl_receipt(r, custom_base_url))
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_poidh_op(
        op: &PoidhOpRecord,
        now: chrono::DateTime<chrono::Utc>,
        live_policy_epoch: Option<u64>,
    ) -> Self {
        from_market_row(
            WorkTabId::Poidh,
            row_from_poidh_op(op, now, live_policy_epoch),
        )
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_poidh_feed_item(item: &PoidhFeedItem) -> Self {
        from_market_row(WorkTabId::Poidh, row_from_poidh_feed_item(item))
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn from_poidh_draft(draft: &PoidhLocalDraft) -> Self {
        from_market_row(WorkTabId::Poidh, row_from_poidh_draft(draft))
    }

    pub fn from_malibu_proposal(prop: &MalibuHostProposal) -> Self {
        let pending = matches!(prop.status.as_str(), "pending" | "stale");
        Self {
            title: if prop.title.trim().is_empty() {
                format!("Malibu host {}", prop.kind)
            } else {
                prop.title.clone()
            },
            subtitle: prop.exact_effect.clone(),
            identifier: if prop.sha256.is_empty() {
                format!("malibu:{}", prop.kind)
            } else {
                prop.sha256.clone()
            },
            facet: "MLX Host".into(),
            status_label: prop.status.clone(),
            chain_id: Some(8453),
            needs_reconcile: pending,
            proposal_operation_id: pending.then(|| "malibu.review_host_proposal.v3".into()),
            detail_notes: vec![
                note("Kind", &prop.kind),
                note("Proposed By", &prop.proposed_by),
                note("Created", &prop.created_at),
            ],
            ..Self::base(WorkTabId::Malibu, prop.id.clone())
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkProposalDrawer {
    pub proposal_id: String,
    pub row_id: String,
    pub tab: WorkTabId,
    #[cfg(feature = "pack-work-markets")]
    pub chain_id: Option<u64>,
    pub operation_id: String,
    pub title: String,
    pub summary: String,
    pub clear_sign_lines: Vec<(String, String)>,
    pub required_ack_text: String,
    pub ack_checked: bool,
    pub bound_revision: u64,
    pub posture: WorkPosture,
    pub posture_hash: String,
    pub effect_digest_sha256: String,
    pub stale_reason: Option<String>,
    pub outcome_status: Option<String>,
}

impl WorkProposalDrawer {
    pub(super) fn revalidate(&mut self, live: WorkPosture, revision: u64) -> bool {
        let same = self.bound_revision == revision && self.posture.same_proposal_posture(live);
        if !same {
            self.ack_checked = false;
            self.stale_reason = Some(format!(
                "Posture drifted (epoch {}->{}, gen {}->{}, rev {}->{}, tor {}->{}). Re-review required.",
                self.posture.policy_epoch,
                live.policy_epoch,
                self.posture.service_generation,
                live.service_generation,
                self.bound_revision,
                revision,
                self.posture.tor_available,
                live.tor_available
            ));
        }
        same
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LiveLoadState<T> {
    #[default]
    NotLoaded,
    Loaded(T),
    Error {
        reason: String,
    },
}

impl<T> LiveLoadState<T> {
    pub fn loaded(&self) -> Option<&T> {
        match self {
            Self::Loaded(v) => Some(v),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Error { reason } => Some(reason.as_str()),
            _ => None,
        }
    }
}

#[cfg(feature = "pack-work-markets")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArkhaiSubTab {
    #[default]
    Market,
    Deals,
    Sell,
    Agents,
}

#[cfg(feature = "pack-work-markets")]
impl ArkhaiSubTab {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Market, "Market"),
        (Self::Deals, "Deals"),
        (Self::Sell, "Sell"),
        (Self::Agents, "Agents"),
    ];
}

#[cfg(feature = "pack-work-markets")]
pub(super) struct VisaLocalResult {
    pub drafts: BTreeMap<String, VisaDraft>,
    pub active: BTreeSet<String>,
    pub message: String,
}

#[cfg(feature = "pack-work-markets")]
pub(super) async fn visa_local_action(
    service: &DesktopService,
    generation: u64,
    project: Option<uuid::Uuid>,
    command: Command,
    mut draft: Option<VisaDraft>,
    text: String,
) -> Result<VisaLocalResult, String> {
    let live = service.snapshot().map_err(|e| e.to_string())?;
    if live.locked || live.service_generation != generation {
        return Err("Reopen Visa to continue.".into());
    }
    match command {
        Command::State => draft = None,
        Command::Save => {
            if service.has_external_readonly_host() {
                return Err("This workspace is read-only.".into());
            }
            if text.trim().is_empty() || text.len() > 64 * 1024 {
                return Err("Enter draft text up to 64 KB.".into());
            }
            let saved = draft.get_or_insert_with(|| VisaDraft {
                task: Brief {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: Format::end_truncate(text.trim().lines().next().unwrap_or_default(), 56),
                    description: String::new(),
                    flagged: false,
                    reward: None,
                    source: None,
                    due: None,
                    review_seconds: None,
                },
                revision: 0,
                text: String::new(),
                files: Vec::new(),
            });
            saved.text = text;
        }
        Command::Review if draft.as_ref().is_some_and(|d| d.text == text) => {}
        _ => return Err("Save this version before reviewing it.".into()),
    }
    let request = serde_json::from_value(json!({
        "project": project,
        "profile": live.security_profile, "offline": live.offline_session_enforced,
        "terms": false, "command": command,
        "task": draft.as_ref().map(|d| &d.task),
        "text": draft.as_ref().map(|d| &d.text),
        "revision": draft.as_ref().map(|d| d.revision),
    }))
    .map_err(|e| e.to_string())?;
    let reply = visa::run_in(&service.data_dir(), request, || false)
        .await
        .map_err(|e| e.to_string())?;
    let mut snapshot = serde_json::to_value(reply).map_err(|e| e.to_string())?;
    let mut drafts: BTreeMap<String, VisaDraft> =
        serde_json::from_value(snapshot["workspace"]["drafts"].take())
            .map_err(|e| e.to_string())?;
    let active: BTreeSet<_> = snapshot["submissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["outcome"] != "declined")
        .filter_map(|entry| entry["task"].as_str().map(str::to_owned))
        .collect();
    let mut message = if drafts.is_empty() {
        "No saved drafts yet."
    } else {
        "Choose a saved draft."
    };
    if let Some(draft) = draft {
        drafts.retain(|id, _| id == &draft.task.id);
        let saved = drafts
            .get(&draft.task.id)
            .ok_or("Reopen the saved draft.")?;
        let expected_revision = draft
            .revision
            .saturating_add(u64::from(command == Command::Save));
        if saved.revision != expected_revision
            || saved.text != draft.text
            || saved.task != draft.task
            || saved.files != draft.files
        {
            return Err("This draft changed. Reopen it before continuing.".into());
        }
        message = "Draft saved on this device.";
        if command == Command::Review {
            if snapshot["reviewClean"] != true {
                return Err(
                    "Check the draft for sensitive information or untrusted instructions.".into(),
                );
            }
            message = "Local review complete. Check the contents before sharing.";
            if service.is_fixture_mode()
                && !live.offline_session_enforced
                && live.security_profile == SecurityProfile::PrivateCloud
                && super::darkbloom::is_apple_silicon_host(&service.platform_capabilities())
                && let Some(proposals) = snapshot["proposals"].as_array()
            {
                let mut pending = proposals
                    .iter()
                    .filter(|p| p["taskId"] == saved.task.id && p["status"] == "pending");
                if let Some(proposal) = pending.next() {
                    if pending.next().is_some() || active.contains(&saved.task.id) {
                        return Err("Resolve the existing Visa records for this task first.".into());
                    }
                    let proposal: VisaProposal =
                        serde_json::from_value(proposal.clone()).map_err(|e| e.to_string())?;
                    let live_pos = LiveVisaPosture {
                        locked: live.locked,
                        offline: live.offline_session_enforced,
                        profile: live.security_profile,
                        policy_epoch: live.policy_epoch,
                        tor_available: live.tor_available,
                        apps_paused: live.apps_paused,
                    };
                    revalidate_visa_free_fixture(
                        &service.data_dir(),
                        &live_pos,
                        project,
                        saved,
                        &snapshot,
                        proposal,
                    )?;
                    message = "Free test proposal verified. Nothing was sent.";
                }
            }
        }
    }
    Ok(VisaLocalResult {
        drafts,
        active,
        message: message.into(),
    })
}

pub fn platform_honesty_notice(
    tab: WorkTabId,
    caps: &PlatformCapabilities,
) -> Option<(&'static str, String)> {
    let mac_silicon = caps.local_darkbloom_hosting;
    match tab.spec().support {
        MacHost if !mac_silicon => Some((
            "macOS Apple Silicon host required",
            format!(
                "Darkbloom hosting requires macOS Apple Silicon (host: {}/{}). Read-only status remains visible.",
                caps.os, caps.arch
            ),
        )),
        ClientMac if !mac_silicon => Some((
            "Client mode on this OS (MLX host is macOS Apple Silicon only)",
            format!(
                "Malibu pool works on {}/{}. Local MLX hosting requires macOS Apple Silicon.",
                caps.os, caps.arch
            ),
        )),
        _ => None,
    }
}

pub fn evaluate_action_graph(i: ActionGraphInput) -> Vec<ActionBlocker> {
    use BlockerSeverity::{Advisory as Adv, Blocking as Blk};
    use NoticeTone as N;
    use ReadinessActionKind as A;
    let spec = i.tab.spec();
    let mut out = Vec::new();
    let mut add =
        |code, severity, title: String, detail: String, cta: Option<(&'static str, A)>, tone| {
            out.push(ActionBlocker {
                code,
                severity,
                title,
                detail,
                cta_label: cta.map(|x| x.0),
                cta_kind: cta.map_or(A::None, |x| x.1),
                tone,
            });
        };
    if i.locked {
        add(
            "WORK_SURFACE_LOCKED",
            Blk,
            "Session locked".into(),
            "Unlock Cloak with fresh owner presence before authorizing Work actions.".into(),
            None,
            N::SecurityOrange,
        );
    }
    if spec.requires_private_cloud_online
        && (i.offline || i.profile != SecurityProfile::PrivateCloud)
    {
        let d = if i.offline {
            format!(
                "Strict Offline Session active — {} network reads/writes paused.",
                spec.label
            )
        } else {
            format!(
                "{} needs Cloud allowed in Settings. Local data stays readable.",
                spec.label
            )
        };
        add(
            "WORK_NETWORK_PAUSED",
            Blk,
            "Network actions paused by global privacy mode".into(),
            d,
            Some((
                "Open Settings",
                A::OpenSettings(cloud_settings_anchor(i.offline)),
            )),
            N::SecurityOrange,
        );
    }
    if spec.requires_tor_for_shielded_step && !i.tor_available {
        add(
            "WORK_TOR_REQUIRED_STEP1",
            Adv,
            "Tor required for Step-1 shield transfer".into(),
            "POIDH Step-1 shield routes strictly over Tor with zero clearnet fallback.".into(),
            Some(("Open Settings", A::OpenSettings(SettingsAnchor::Tor))),
            N::SecurityOrange,
        );
    }
    if let Some((t, d)) = platform_honesty_notice(i.tab, &i.caps) {
        add(
            "WORK_OS_CAPABILITY_BOUNDARY",
            Adv,
            t.into(),
            d,
            None,
            N::Neutral,
        );
    }
    if i.has_tempo_collision && matches!(i.tab, WorkTabId::Taskmarket | WorkTabId::Visa) {
        add(
            "WORK_TEMPO_COLLISION",
            Blk,
            "Active Tempo (4217) submission guard".into(),
            "Visa CLI Work owns an active Tempo (4217) op. Taskmarket Tempo writes stay blocked."
                .into(),
            Some(("Release Tempo Guard", A::ClearCollision)),
            N::SecurityOrange,
        );
    }
    if i.pearl_cap_reached && i.tab == WorkTabId::Pearl {
        add(
            "WORK_PEARL_CAP_REACHED",
            Blk,
            "Pearl durable UTC spend cap reached".into(),
            "Durable UTC daily/session cap reached. Clearing UI receipts never resets this cap."
                .into(),
            None,
            N::ErrorRed,
        );
    }
    if i.pending_reconcile_count > 0 {
        add(
            "WORK_PENDING_RECONCILE",
            Adv,
            format!(
                "{} pending reconciliation",
                Format::plural(i.pending_reconcile_count, "operation", "operations")
            ),
            "Inspect pending outcomes before preparing duplicate writes.".into(),
            Some(("Inspect Reconcile", A::ReconcileAll)),
            N::InfoBlue,
        );
    }
    if i.has_open_proposal {
        add(
            "WORK_PROPOSAL_OPEN",
            Adv,
            "ApprovalBindingV3 proposal open".into(),
            "Review the bound digest, posture, and risk acknowledgment before staging.".into(),
            Some(("Focus Review", A::ReviewProposal)),
            N::InfoBlue,
        );
    }
    out
}

fn preview_one_row(tab: WorkTabId) -> WorkItemRow {
    let spec = tab.spec();
    let preview = |id, status: &str| WorkItemRow {
        subtitle: spec.subtitle.into(),
        facet: spec.facets_pipe.split('|').nth(1).unwrap_or("All").into(),
        status_label: status.into(),
        detail_notes: vec![note("Preview", "Dev /break-ui single-row fixture")],
        ..WorkItemRow::base(tab, id)
    };
    match tab {
        WorkTabId::Taskmarket => WorkItemRow {
            title: "Highlighted Base 8453 task · RFC 8785 JCS audit".into(),
            identifier: "https://taskmarket.dev/tasks/0xfea6e38bafdd556e898c68eeae96668d506dcd87"
                .into(),
            amount_micro_usd: Some(18_500_000),
            chain_id: Some(8453),
            supports_isolated_draft: true,
            proposal_operation_id: Some("taskmarket.claim_and_stage.v3".into()),
            ..preview("tm-base-8453-042".into(), "Highlighted")
        },
        WorkTabId::Visa => WorkItemRow {
            title: "Summarize changelog (0.000000 OUSD stake)".into(),
            identifier: "visa:taskmarket:submit:tm-tempo-4217-01".into(),
            amount_micro_usd: Some(4_250_000),
            amount_display: Some("4.25 OUSD".into()),
            chain_id: Some(4217),
            proposal_operation_id: Some("visa.submit_free".into()),
            ..preview("tm-tempo-4217-01".into(), "0 OUSD Stake")
        },
        WorkTabId::Arkhai => WorkItemRow {
            title: "SCM Escrow #91e4 · GPU eval fulfillment".into(),
            identifier: "0x91e4f2b8c04d3a7f6100a9e2b3c4d5e6f7a8b9c0".into(),
            amount_micro_usd: Some(42_000_000),
            amount_display: Some("42.00 USDC".into()),
            chain_id: Some(8453),
            needs_reconcile: true,
            proposal_operation_id: Some("arkhai.erc7730_lock.v3".into()),
            ..preview("ark-deal-01".into(), "Preview")
        },
        WorkTabId::Imd => WorkItemRow {
            title: "IMD Worker Report · Offline quote #imd-8841".into(),
            identifier: "imd:order:8841:permit2".into(),
            amount_micro_usd: None,
            amount_display: Some("2.5 IMD".into()),
            chain_id: Some(1),
            needs_reconcile: true,
            proposal_operation_id: Some("imd.checkout_paid_order.v3".into()),
            ..preview("imd-quote-01".into(), "Quote Ready")
        },
        _ => WorkItemRow {
            title: spec.label.into(),
            identifier: spec.mcp_domain.into(),
            ..preview(format!("{}-preview-01", spec.slug), "Preview")
        },
    }
}

pub fn build_work_rows(tab: WorkTabId, mode: BreakUiMode) -> Vec<WorkItemRow> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![preview_one_row(tab)],
        BreakUiMode::WorstCase => worst_case_rows(tab),
        BreakUiMode::Huge => huge_rows(tab, 1_048),
    }
}

fn worst_case_rows(tab: WorkTabId) -> Vec<WorkItemRow> {
    use BreakUiHarness as B;
    let mut fs = tab.spec().facets_pipe.split('|').skip(1);
    let (f1, f2, s) = (
        fs.next().unwrap_or("All"),
        fs.next().unwrap_or("All"),
        tab.slug(),
    );
    let first_id = if matches!(tab, WorkTabId::Taskmarket | WorkTabId::Visa) {
        "tm-tempo-4217-01".into()
    } else {
        format!("{s}-wc-1")
    };
    vec![
        WorkItemRow {
            title: format!("{} · Verification (Phase 2C+2D)", B::WORST_NAME),
            subtitle: format!(
                "{} · https://registry.arkhai.io/escrows/0x91e4",
                B::WORST_EMAIL
            ),
            identifier: "0x91e4f2b8c04d3a7f6100a9e2b3c4d5e6f7a8b9c0ff112233".into(),
            facet: f1.into(),
            status_label: "Awaiting Approval".into(),
            amount_micro_usd: Some(999_999_990_000),
            chain_id: Some(4217),
            needs_reconcile: true,
            supports_isolated_draft: tab == WorkTabId::Taskmarket,
            proposal_operation_id: Some(format!("{s}.worst_case_review.v3")),
            detail_notes: vec![
                note("Literal Escaping", B::WORST_MARKUP),
                note("Multiline", B::WORST_MULTILINE),
                note("Suffix", B::WORST_SUFFIX_NAME),
            ],
            ..WorkItemRow::base(tab, first_id)
        },
        WorkItemRow {
            title: B::WORST_SHORT_NAME.into(),
            identifier: "id-1".into(),
            facet: f2.into(),
            status_label: "1 item".into(),
            amount_micro_usd: Some(1),
            chain_id: Some(8453),
            ..WorkItemRow::base(tab, format!("{s}-wc-2"))
        },
        WorkItemRow {
            title: format!(
                "{} · {} · {}",
                B::WORST_ZWJ_EMOJI,
                B::WORST_VIETNAMESE,
                B::WORST_CJK_RTL
            ),
            subtitle: "12D3KooWR8f4mK9xQ2vP7nL3LongPeerId@qwen3-235b".into(),
            identifier: "peer:non-latin:rtl-03".into(),
            facet: f1.into(),
            status_label: "Quarantined".into(),
            amount_micro_usd: Some(0),
            amount_display: Some("$0.00".into()),
            flagged_untrusted: true,
            detail_notes: vec![note("Script Safety", "Tall diacritics & RTL")],
            ..WorkItemRow::base(tab, format!("{s}-wc-3"))
        },
    ]
}

fn huge_rows(tab: WorkTabId, count: usize) -> Vec<WorkItemRow> {
    let spec = tab.spec();
    let mut facets = spec.facets_pipe.split('|').skip(1).cycle();
    (0..count)
        .map(|idx| {
            let facet = facets.next().unwrap_or("All");
            let number = idx + 1;
            let needs_reconcile = idx.is_multiple_of(17);
            WorkItemRow {
                title: format!("{} #{number:04} · {facet} verification job", spec.label),
                subtitle: format!("Virtualized entry {number} of {count}"),
                identifier: format!("0x{number:08x}a4f9{:08x}c21e", number * 7919),
                facet: facet.into(),
                status_label: Format::pick(needs_reconcile, "Needs Reconcile", "Ready").into(),
                amount_micro_usd: Some(((idx as u64 % 500) + 1) * 250_000),
                chain_id: Some([8453, 4217, 42161][idx % 3]),
                needs_reconcile,
                ..WorkItemRow::base(tab, format!("{}-huge-{number:04}", spec.slug))
            }
        })
        .collect()
}
