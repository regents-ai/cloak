//! Pure Visa snapshot wire models, amount/timestamp formatting, URL validation,
//! and setup-flow state transitions extracted from `cloak-desktop`.

use crate::catalog::VisaDraft;
use cloak_core::visa::{
    Brief, CampaignDetail, CampaignSummary, CardPayOutcome, CardPayState, CardPaymentSummary,
    Command::{self, *},
    DailyCapBucket, DailyCapHeadroom, EphemeralCard, OwnerStep, VisaProposal,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq, Copy, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VisaRuntimeState {
    Ready,
    NotInstalled,
    NodeMissing,
    NodeUnverified,
    WrongVersion,
    EntryMismatch,
    DependenciesDrifted,
    UnsupportedPlatform,
    #[serde(other)]
    Error,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaInspection {
    pub state: VisaRuntimeState,
    pub version: Option<String>,
    pub expected_version: String,
    pub fingerprint: Option<String>,
    pub can_install: bool,
    pub ready: bool,
    pub detail: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaAccount {
    pub agent: String,
    pub name: String,
    pub wallet: String,
    #[serde(default)]
    pub directory: String,
    pub refreshed: Option<i64>,
    pub balance: Option<u64>,
    pub allowance: Option<u64>,
    #[serde(default)]
    pub daily_cap: Option<DailyCapHeadroom>,
    #[serde(default)]
    pub owner_steps: Vec<OwnerStep>,
}

impl VisaAccount {
    pub fn ready_to_submit(&self) -> bool {
        let dir_ok = matches!(
            self.directory.as_str(),
            "production" | "https://agenticdirectory.visa.com"
        );
        dir_ok && cloak_core::vault::is_valid_evm_address(&self.wallet)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaListing {
    pub task: Brief,
    pub deposit: Option<u64>,
    pub fee_cap: Option<u64>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub places_left: Option<u64>,
    #[serde(default)]
    pub task_url: Option<String>,
    pub eligible: bool,
}

impl VisaListing {
    pub fn free(&self) -> bool {
        let live = self
            .task
            .due
            .is_some_and(|t| t > chrono::Utc::now().timestamp());
        self.eligible && self.deposit == Some(0) && self.fee_cap == Some(0) && live
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaWorkspaceData {
    pub drafts: BTreeMap<String, VisaDraft>,
    #[serde(default)]
    pub recorded_payouts: BTreeMap<Uuid, u64>,
    pub results: Vec<VisaListing>,
    pub alternative: bool,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub unrestricted: bool,
    pub searched: Option<i64>,
    pub query: String,
}

#[derive(Deserialize)]
pub struct VisaEvent {
    pub title: String,
    pub time: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaSubmission {
    pub id: Uuid,
    pub task: String,
    pub title: String,
    pub outcome: VisaOutcome,
    #[serde(default)]
    pub matches_account: bool,
    #[serde(default)]
    pub settled: bool,
    pub revision: Option<u64>,
    pub terms: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VisaOutcome {
    Waiting,
    Submitted,
    Declined,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisaSnapshot {
    pub enabled: bool,
    pub disclosure: Option<u32>,
    pub account: Option<VisaAccount>,
    pub workspace: VisaWorkspaceData,
    pub submissions: Vec<VisaSubmission>,
    #[serde(default)]
    pub campaigns: Vec<CampaignSummary>,
    #[serde(default)]
    pub campaign_detail: Option<CampaignDetail>,
    #[serde(default)]
    pub card_payments: Vec<CardPaymentSummary>,
    #[serde(default)]
    pub ephemeral_card: Option<EphemeralCard>,
    pub activity: Vec<VisaEvent>,
    pub proposals: Vec<VisaProposal>,
    pub policy_epoch: u64,
    pub posture_hash: Option<String>,
    pub setting_up: bool,
    pub link: Option<String>,
    #[serde(default)]
    pub checklist: Vec<String>,
    pub retry_after_seconds: Option<u64>,
    pub inspection: Option<VisaInspection>,
    pub message: Option<String>,
}

impl VisaSnapshot {
    pub fn enabled(&self) -> bool {
        self.enabled && self.disclosure == Some(1)
    }

    pub fn pending(&self) -> impl Iterator<Item = &VisaProposal> {
        self.proposals.iter().filter(|p| p.status == "pending")
    }

    pub fn waiting(&self, d: &VisaDraft) -> Option<Uuid> {
        self.submissions
            .iter()
            .find(|o| {
                o.outcome == VisaOutcome::Waiting
                    && o.matches_account
                    && o.task == d.task.id
                    && o.revision == Some(d.revision)
                    && o.terms == d.task.source
            })
            .map(|o| o.id)
    }

    pub fn proposal_current(&self, p: &VisaProposal) -> bool {
        let unexp = chrono::DateTime::parse_from_rfc3339(&p.expires_at)
            .is_ok_and(|t| t > chrono::Utc::now());
        let ok_d = self.workspace.drafts.get(&p.task_id).is_some_and(|d| {
            p.draft_revision == d.revision && d.task.source.as_ref() == Some(&p.terms_sha256)
        });
        p.policy_epoch == self.policy_epoch
            && self.posture_hash.as_ref() == Some(&p.posture_hash)
            && unexp
            && ok_d
    }

    pub fn ready(&self) -> bool {
        self.inspection.as_ref().is_some_and(|r| r.ready)
    }
}

pub const CONSOLE: &str = "https://app.visacli.sh";
pub const DOCS: &str = "https://app.visacli.sh/docs/client-integrations";
pub const AGENTS: &str = "https://app.visacli.sh/agents";
pub const WALLET: &str = "https://app.visacli.sh/wallet";
pub const MCP_PROMPT: &str = concat!(
    "Use Cloak's local Visa MCP tools (cloak_visa_status, cloak_visa_list_tasks, ",
    "cloak_visa_draft_save, cloak_visa_review_draft, cloak_visa_propose_submission) ",
    "to draft and stage a free 0 OUSD bounty submission for my review. ",
    "Never bypass Cloak's disclosure checks or spend funds."
);

pub fn is_static_visa_url(url: &str) -> bool {
    matches!(url, CONSOLE | DOCS | AGENTS | WALLET)
}

pub fn timestamp(v: Option<i64>) -> String {
    v.and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Unknown".into())
}

pub fn format_plain_ousd(m: u64) -> String {
    let v = format!("{}.{:06}", m / 1_000_000, m % 1_000_000);
    v.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub fn format_ousd(m: Option<u64>) -> String {
    m.map_or_else(|| "—".into(), |v| format!("{} OUSD", format_plain_ousd(v)))
}

pub fn format_usd(m: u64) -> String {
    let raw = format!("{}.{:06}", m / 1_000_000, m % 1_000_000);
    let trimmed = raw.trim_end_matches('0');
    let body = if let Some(w) = trimmed.strip_suffix('.') {
        format!("{w}.00")
    } else if trimmed.split_once('.').is_some_and(|(_, f)| f.len() == 1) {
        format!("{trimmed}0")
    } else {
        trimmed.to_owned()
    };
    format!("${body}")
}

pub fn format_daily_cap_bucket(b: &DailyCapBucket) -> String {
    match b.state.as_str() {
        "unlimited" => "No daily cap".into(),
        "available" => b.remaining_micros.map_or_else(
            || "Available".into(),
            |m| format!("{} left today", format_usd(m)),
        ),
        "exhausted" => match &b.available_at {
            Some(at) => format!("Daily limit reached · room around {at}"),
            None => "Daily limit reached · frees up automatically".into(),
        },
        _ => "Unavailable".into(),
    }
}

pub fn card_pay_state_label(state: CardPayState) -> &'static str {
    match state {
        CardPayState::AwaitingApproval => "Waiting for approval in Visa",
        CardPayState::HandedOver => "One-time card ready in memory",
        CardPayState::Paid => "Paid",
        CardPayState::Declined => "Declined",
        CardPayState::NotSent => "Not sent",
        CardPayState::Cancelled => "Cancelled",
        CardPayState::Unknown => "Outcome unknown · check status first",
    }
}

pub fn parse_ousd_micros(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (w, f) = match s.split_once('.') {
        Some((w, f)) if !w.is_empty() && !f.is_empty() && f.len() <= 6 => (w, f),
        None => (s, ""),
        _ => return None,
    };
    let ok = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    (ok(w) && ok(f))
        .then(|| {
            w.parse::<u64>()
                .ok()?
                .checked_mul(1_000_000)?
                .checked_add(format!("{f:0<6}").parse().ok()?)
        })
        .flatten()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum VisaPage {
    #[default]
    Overview,
    Tasks,
    Campaigns,
    CardPay,
    Activity,
}

impl VisaPage {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Overview, "Overview"),
        (Self::Tasks, "Tasks"),
        (Self::Campaigns, "Campaigns"),
        (Self::CardPay, "Card Pay"),
        (Self::Activity, "Activity"),
    ];
}

#[derive(Clone, PartialEq, Eq)]
pub enum VisaConfirm {
    Disconnect,
    ClearFiles,
    Submit,
    SettleTask {
        op: Uuid,
        title: String,
    },
    PostCampaign,
    SettleEntry {
        task_id: String,
        worker: String,
    },
    RejectEntry {
        task_id: String,
        worker: String,
    },
    CloseCampaign {
        task_id: String,
    },
    CardPay,
    ReportCardOutcome {
        op: Uuid,
        outcome: CardPayOutcome,
        confirmed_not_pressed: bool,
    },
}

#[derive(Clone, Copy)]
pub enum VisaNavTarget {
    Boundless,
    Apps,
    Taskmarket,
}

#[derive(Clone)]
pub enum VisaAction {
    Run(Command),
    Page(VisaPage),
    Drafts,
    Settings,
    Nav(VisaNavTarget),
    Link(&'static str),
    ExternalUrl(String),
    OpenActiveHandoff,
    DismissActiveHandoff,
    Arm(VisaConfirm),
    Stop,
    Cancel,
    Confirm,
    Details,
    Fingerprint,
    CopyText(&'static str),
    CopyDynamic(String),
    ClearEphemeralCard,
    NewDraft,
    UpdateBrief,
    AttachFiles,
    ComposeChat,
}

pub fn next_step(s: &VisaSnapshot, online: bool, terms: bool) -> (&'static str, VisaAction) {
    use VisaAction::*;
    use VisaRuntimeState::*;
    let Some(r) = &s.inspection else {
        return ("Check installation", Run(Inspect));
    };
    if !r.ready {
        return match (r.state, online && r.can_install) {
            (NotInstalled | NodeMissing | NodeUnverified, true) => {
                ("Install Visa CLI", Run(Install))
            }
            (DependenciesDrifted, true) => ("Sync Visa CLI", Run(Install)),
            (WrongVersion, true) => ("Update Visa CLI", Run(Install)),
            (EntryMismatch, true) => ("Reinstall Visa CLI", Run(Install)),
            _ => ("Check again", Run(Inspect)),
        };
    }
    if !online {
        ("Open Settings", Settings)
    } else if !terms || !s.enabled() {
        let cmd = if s.account.is_some() {
            Refresh
        } else {
            Connect
        };
        (
            "Verify Visa card & connect",
            Run(if s.enabled() { cmd } else { Enable }),
        )
    } else if s.account.is_some() {
        ("Find work", Page(VisaPage::Tasks))
    } else {
        (
            if s.setting_up {
                "Continue setup"
            } else {
                "Add & verify Visa card"
            },
            Run(Connect),
        )
    }
}

pub fn online_cmd(cmd: Command) -> bool {
    matches!(
        cmd,
        Install
            | Enable
            | Connect
            | Refresh
            | Find
            | IncludeAll
            | Submit
            | Check
            | Settle
            | PostCampaign
            | CheckCampaign
            | CampaignStatus
            | ManageCampaign
            | CardPay
            | CheckCardPay
            | CardCheckoutResult
            | CancelPayment
    )
}
