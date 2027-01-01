//! Quill → Agents. Proposals across MCP domains, read-only
//! Peer Bridge handoff summary, live OS Owner Presence approve/decline & legacy pre-V3
//! re-rehearsal, `PolicyEpoch` & hard-blocked scopes, Project Context Packs, Job Journal,
//! and Ed25519 receipts.

mod jobs;
mod patch;
mod peer;

pub(super) use patch::PeerPatchState;

use super::break_ui::{
    ContextPackRow, JobRow, UnifiedProposalRow, build_context_packs, build_job_journal_rows,
    build_unified_proposals, canonical_domain_filter_id,
};
use super::state::{
    AgentHomeDiskSnapshot, AgentHomeProposalEntry, AppsPostureStamp, AppsUiState,
    ProposalActionKind, Slot, VerifiedProposalKind, format_relative_age,
    is_recoverable_handoff_job, proposal_status_label, stamp_from_session, store_notice,
    summarize_pack_scopes,
};
use crate::integration_shell::{
    PostureRequirement, check_posture, spawn_bg_apply, spawn_bg_guarded,
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::agent_home::{
    CapabilityScope, JobState, Proposal, ProposalStatus, StagedHandoffPreview,
    current_runtime_session_id,
};
use cloak_core::app_platform::{PendingProposalItem, PendingProposalStatus, compute_posture_hash};
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, V3_REQUIRED_OPERATION_IDS, requires_approval_binding_v3,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::siwa_identity::{SiwaGrantProposal, SiwaGrantProposalStatus};
use cloak_core::task_grant::ShieldedReservation;
use cloak_desktop_service::domains::agent_home::{
    AGENT_TURN_OP_ID, ASSIGNMENT_OP_ID, CONSULT_OP_ID, PEER_MESSAGE_OP_ID, agent_run,
};
use cloak_desktop_service::domains::workspace_agent::ChildRole;
use cloak_desktop_service::{AgentHomeOp, AgentHomePosture, DesktopService, VerifiedAgentHomeOp};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    QuillSubRoute, RegentsSubRoute, WorkSubRoute,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, EmptyState, FormPageBuilder, Format, NoticeTone, PageHeader,
    PostureBanner, Row, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, button::Button, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use uuid::Uuid;
use wallet_clear_sign_core::InboxProposalRef;

const WORK_ROUTES: &[(&str, WorkSubRoute)] = &[
    ("taskmarket", WorkSubRoute::Taskmarket),
    ("bio", WorkSubRoute::Bio),
    ("arkhai", WorkSubRoute::Arkhai),
    ("yukon", WorkSubRoute::Yukon),
    ("malibu", WorkSubRoute::Malibu),
    ("poidh", WorkSubRoute::Poidh),
    ("imd", WorkSubRoute::Imd),
    ("antseed", WorkSubRoute::Antseed),
    ("darkbloom", WorkSubRoute::Darkbloom),
    ("visa", WorkSubRoute::Visa),
];

fn cross_domain_dest(it: &PendingProposalItem) -> Option<CloakDestination> {
    let (sp, tab, dom) = (
        it.sphere.as_str(),
        it.tab_id.as_str(),
        it.domain_id.as_str(),
    );
    let work = |sub| CloakDestination::Work {
        sub,
        item_id: if sub == WorkSubRoute::Taskmarket && Uuid::parse_str(&it.id).is_ok() {
            Some(it.id.clone())
        } else {
            it.target_id.clone()
        },
    };
    if let Some(&(_, sub)) = WORK_ROUTES
        .iter()
        .find(|&&(k, _)| (sp == "localWork" && tab == k) || dom == k)
    {
        return Some(work(sub));
    }
    let loc = |sub| CloakDestination::Local { sub };
    let pf = |sub| CloakDestination::PrivateFunds { sub };
    Some(match (sp, tab, dom) {
        (_, _, "science" | "molecule") => work(WorkSubRoute::Bio),
        ("local", "notebooks", _) | (_, _, "notebooks") => loc(LocalSubRoute::Notebooks),
        ("local", "models", _) | (_, _, "local_ai") => loc(LocalSubRoute::Models),
        ("local", "swarm", _) | (_, _, "model_swarm") => loc(LocalSubRoute::Swarm),
        (_, _, "core_context") => loc(LocalSubRoute::AiProfile),
        ("privateFunds", "zama", _) | (_, _, "zama") => pf(PrivateFundsSubRoute::Zama),
        ("privateFunds", "aztec", _) | (_, _, "aztec" | "aztec_zkmoney") => {
            pf(PrivateFundsSubRoute::Aztec)
        }
        ("privateFunds", "monerium", _) | (_, _, "monerium") => pf(PrivateFundsSubRoute::Monerium),
        ("privateFunds", "gnosisVpn", _) | (_, _, "gnosis_vpn") => {
            pf(PrivateFundsSubRoute::GnosisVpn)
        }
        ("privateFunds", "coinbase", _) | (_, _, "coinbase") => pf(PrivateFundsSubRoute::Coinbase),
        ("privateFunds", "privacyPools" | "privacy_pools_v2", _) | (_, _, "private_funds") => {
            pf(PrivateFundsSubRoute::PrivacyPools)
        }
        ("cloud" | "localWork", "pearl", _) | (_, _, "pearl") => CloakDestination::Cloud {
            sub: CloudSubRoute::Pearl,
        },
        ("cloud", "blackthorn", _) | (_, _, "blackthorn") => CloakDestination::Cloud {
            sub: CloudSubRoute::Blackthorn,
        },
        ("regents", _, _) | (_, _, "regents" | "regents_work") => CloakDestination::Regents {
            sub: RegentsSubRoute::Today,
            item_id: it.target_id.clone(),
        },
        _ => return None,
    })
}

fn proposal_entry(
    (id, domain_id, domain_title): (String, &str, &str),
    (title, exact_effect, proposed_by): (String, String, String),
    stale_reason: Option<String>,
    cost_micro_usd: Option<u64>,
    wallet_proposal_id: Option<String>,
    action: ProposalActionKind,
) -> AgentHomeProposalEntry {
    let status = if stale_reason.is_some() {
        PendingProposalStatus::Stale
    } else {
        PendingProposalStatus::Pending
    };
    let row = UnifiedProposalRow {
        id,
        domain_id: domain_id.into(),
        domain_title: domain_title.into(),
        title,
        exact_effect,
        proposed_by,
        status,
        stale_reason,
        cost_micro_usd,
        wallet_proposal_id,
    };
    AgentHomeProposalEntry { row, action }
}

fn build_pack_entry(
    p: &Proposal,
    epoch: u64,
    hash: Option<&str>,
    mismatch: bool,
    now: DateTime<Utc>,
) -> AgentHomeProposalEntry {
    let is_ho = p.op_id.eq_ignore_ascii_case("cloak_pack_save_handoff");
    let pend = p.status == ProposalStatus::Pending;
    let no_v3 = pend && requires_approval_binding_v3(&p.op_id) && p.approval_binding_v3.is_none();
    let drift = pend
        && (mismatch
            || (epoch > 0 && p.policy_epoch != epoch)
            || hash.is_some_and(|h| !h.is_empty() && p.posture_hash != h));
    let stale = if no_v3 {
        Some("Legacy draft lacks ApprovalBindingV3 — click Re-rehearse (V3) under the current posture before approving.".into())
    } else if pend && now >= p.expires_at {
        Some("Proposal expired before approval — ask the agent to rehearse again.".into())
    } else if p.status == ProposalStatus::Stale || drift {
        Some(format!(
            "Security posture changed since Epoch #{} — re-stage before approving.",
            p.policy_epoch
        ))
    } else {
        None
    };
    let title = if p.plain_english_summary.trim().is_empty() {
        format!("Agent Home · {}", p.op_id)
    } else {
        p.plain_english_summary.clone()
    };
    let by = if p.destination_label.trim().is_empty() {
        "Connected Agent".into()
    } else {
        p.destination_label.clone()
    };
    let action = ProposalActionKind::OwnerVerified {
        proposal_id: p.proposal_id,
        proposal_hash: p.proposal_hash.clone(),
        policy_epoch: p.policy_epoch,
        kind: VerifiedProposalKind::Handoff {
            is_handoff: is_ho,
            missing_v3_binding: is_ho && no_v3,
        },
        can_approve: is_ho && stale.is_none() && !no_v3,
        can_deny: pend || p.status == ProposalStatus::Stale,
    };
    proposal_entry(
        (p.proposal_id.to_string(), "agent_home_packs", "Agent Home"),
        (title, p.exact_effect.clone(), by),
        stale,
        (p.cost_ceiling_micro_usd > 0).then_some(p.cost_ceiling_micro_usd),
        None,
        action,
    )
}

fn build_siwa_entry(p: &SiwaGrantProposal, epoch: u64, mismatch: bool) -> AgentHomeProposalEntry {
    let stale = if p.policy_epoch == 0 {
        Some("Missing valid PolicyEpoch — run cloak siwa grant again.".into())
    } else if mismatch || (epoch > 0 && p.policy_epoch != epoch) {
        Some(format!(
            "Security posture changed since Epoch #{} — re-propose before approving.",
            p.policy_epoch
        ))
    } else {
        None
    };
    let acts = p
        .allowed_actions
        .iter()
        .map(|a| a.summary())
        .collect::<Vec<_>>()
        .join(", ");
    let effect = format!(
        "Allow {acts} (up to {} calls) after OS owner verification.",
        p.max_calls
    );
    let action = ProposalActionKind::OwnerVerified {
        proposal_id: p.proposal_id,
        proposal_hash: p.proposal_hash.clone(),
        policy_epoch: p.policy_epoch,
        kind: VerifiedProposalKind::SiwaGrant {
            agent_name: p.agent_name.clone(),
        },
        can_approve: stale.is_none(),
        can_deny: p.status == SiwaGrantProposalStatus::Pending,
    };
    proposal_entry(
        (p.proposal_id.to_string(), "agent_home_packs", "SIWA Agents"),
        (
            format!("Grant access for {}", p.agent_name),
            effect,
            "SIWA Agent".into(),
        ),
        stale,
        None,
        None,
        action,
    )
}

fn build_shielded_entry(
    p: &ShieldedReservation,
    epoch: u64,
    blocked: bool,
) -> AgentHomeProposalEntry {
    let stale = blocked.then(|| {
        "Private Money requires Anon only (Tor) or Normal Web with Offline Session off.".into()
    });
    let summary = format!("{} ({})", p.asset_symbol, p.merchant_id);
    let sha: String = p.plan_sha256.chars().take(12).collect();
    let effect = format!(
        "Reserve {} atomic {} for {} (plan {sha}…)",
        p.amount_atomic, p.asset_symbol, p.merchant_id
    );
    let action = ProposalActionKind::OwnerVerified {
        proposal_id: p.reservation_id,
        proposal_hash: p.plan_sha256.clone(),
        policy_epoch: epoch,
        kind: VerifiedProposalKind::ShieldedPrivatePay {
            summary: summary.clone(),
        },
        can_approve: stale.is_none() && epoch > 0,
        can_deny: true,
    };
    proposal_entry(
        (
            p.reservation_id.to_string(),
            "private_funds",
            "Private Funds · Privacy Pools v2",
        ),
        (
            format!("Private payment proposal: {summary}"),
            effect,
            p.caller_label.clone(),
        ),
        stale,
        None,
        None,
        action,
    )
}

fn wallet_entry(it: &InboxProposalRef) -> AgentHomeProposalEntry {
    let status = super::wallet_review_status(&it.state);
    let effect = format!(
        "Revision {} · {status} · {}",
        it.revision, it.environment_badge
    );
    let stale = (it.state != "awaiting_review").then(|| effect.clone());
    proposal_entry(
        (
            format!("wallet-{}", it.proposal_id),
            "agent_home_packs",
            "Wallet Review",
        ),
        (
            format!("Proposal ID {} · {}", it.proposal_id, it.summary_label),
            effect,
            "Owner / Wallet Broker".into(),
        ),
        stale,
        None,
        Some(it.proposal_id.clone()),
        ProposalActionKind::Wallet,
    )
}

pub(super) fn agent_home_snapshot(service: &DesktopService) -> AgentHomeDiskSnapshot {
    let Some(mut snap) = service.load_agent_home_disk_snapshot() else {
        return AgentHomeDiskSnapshot {
            jobs_error: Some("Couldn’t read the task journal. Refresh to try again.".into()),
            ..Default::default()
        };
    };
    let (now, epoch) = (Utc::now(), snap.epoch);
    let persisted = (epoch.policy_epoch > 0).then_some(epoch.policy_epoch);
    let live_ep = persisted.unwrap_or(snap.live.policy_epoch);
    let hash = (!epoch.last_posture_hash.is_empty()).then_some(epoch.last_posture_hash);
    let mismatch = epoch.last_dimensions.is_some_and(|d| {
        d.security_profile != snap.live.effective_profile
            || d.offline_session_enforced != snap.live.offline
            || d.apps_paused != snap.live.apps_paused
    });
    let (mut pack_props, mut approved) = (BTreeMap::new(), BTreeSet::new());
    for p in snap.context.proposals {
        if p.status == ProposalStatus::Approved {
            approved.insert(p.proposal_id);
        } else if matches!(p.status, ProposalStatus::Pending | ProposalStatus::Stale) {
            pack_props.insert(p.proposal_id.to_string(), p);
        }
    }
    let packs = snap
        .context
        .packs
        .into_iter()
        .map(|pk| {
            let sha256 = if pk.pack_sha256.trim().is_empty() {
                pk.compute_digest()
                    .unwrap_or_else(|_| "sha256:uncomputed".into())
            } else {
                pk.pack_sha256.clone()
            };
            ContextPackRow {
                sha256,
                scopes_summary: summarize_pack_scopes(&pk),
                id: pk.project_id.to_string(),
                title: pk.name,
                version: pk.pack_version,
                handoff_count: pk.handoff_artifacts.len(),
            }
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut proposals: Vec<_> = pack_props
        .into_iter()
        .map(|(id, p)| {
            seen.insert(id);
            build_pack_entry(&p, live_ep, hash.as_deref(), mismatch, now)
        })
        .collect();
    for p in snap
        .grant_proposals
        .into_iter()
        .filter(|p| p.status == SiwaGrantProposalStatus::Pending)
    {
        if seen.insert(p.proposal_id.to_string()) {
            proposals.push(build_siwa_entry(&p, live_ep, mismatch));
        }
    }
    let pp_blk = snap.live.offline || snap.live.effective_profile == SecurityProfile::LocalOnly;
    for p in snap.shielded_proposals {
        if seen.insert(p.reservation_id.to_string()) {
            proposals.push(build_shielded_entry(&p, live_ep, pp_blk));
        }
    }
    for it in snap.proposals {
        if !seen.insert(it.id.clone()) {
            continue;
        }
        let action = cross_domain_dest(&it).map_or(ProposalActionKind::ReadOnly, |dest| {
            ProposalActionKind::CrossDomainRoute {
                dest,
                target_id: it.target_id.clone(),
                label: "Open",
            }
        });
        let row = UnifiedProposalRow {
            id: it.id,
            domain_id: canonical_domain_filter_id(&it.domain_id),
            domain_title: it.domain_title,
            title: it.title,
            exact_effect: it.exact_effect,
            proposed_by: it.proposed_by,
            status: it.status,
            stale_reason: it.stale_reason,
            cost_micro_usd: it.cost_micro_usd,
            wallet_proposal_id: None,
        };
        proposals.push(AgentHomeProposalEntry { row, action });
    }
    let (sid, mut abandoned) = (current_runtime_session_id(), 0usize);
    let mut callers = BTreeMap::new();
    if !snap.peers.items.is_empty() || snap.jobs.iter().any(|job| job.op_id == ASSIGNMENT_OP_ID) {
        let (apps, error) = service.connected_app_snapshot();
        if error.is_none() {
            callers.extend(apps.into_iter().filter_map(|app| {
                let role = ChildRole::peer(app.saved.cli_tool.as_deref()?);
                (!matches!(role, ChildRole::Peer | ChildRole::Unknown))
                    .then_some((app.saved.id, role.label()))
            }));
        }
    }
    for item in &mut snap.peers.items {
        if let Some(name) = item.delegated_to.and_then(|id| callers.get(&id)) {
            item.peer_route = format!("Quill → {name} · {}", &item.proposal_id.to_string()[..8]);
        }
    }
    let mut reviews = BTreeMap::new();
    for job in &snap.jobs {
        if job.op_id == CONSULT_OP_ID
            && let Some(pid) = job.parent_job_id
        {
            *reviews.entry((pid, job.principal_id)).or_insert(0usize) += 1;
        }
    }
    let since = now - chrono::Duration::hours(24);
    let completed_day = snap
        .jobs
        .iter()
        .filter(|job| job.state == JobState::Completed && (since..=now).contains(&job.updated_at))
        .count();
    let jobs = snap
        .jobs
        .into_iter()
        .map(|job| {
            if job.owner_session_id.as_deref() != Some(sid)
                && matches!(job.state, JobState::Running | JobState::StopRequested)
            {
                abandoned += 1;
            }
            use JobState::*;
            let job_id = job.job_id;
            let stop_op = match job.op_id.as_str() {
                AGENT_TURN_OP_ID | ASSIGNMENT_OP_ID
                    if job.state == Running
                        || (job.op_id == ASSIGNMENT_OP_ID && job.state == AwaitingApproval) =>
                {
                    agent_run(&job).map(|(_, run_generation)| AgentHomeOp::StopAgentTurn {
                        job_id,
                        run_generation,
                    })
                }
                AGENT_TURN_OP_ID | ASSIGNMENT_OP_ID | CONSULT_OP_ID | PEER_MESSAGE_OP_ID => None,
                _ => match job.state {
                    Running | Queued | Reconciling | SuspendedOnSleep => {
                        Some(AgentHomeOp::RequestJobStop { job_id })
                    }
                    StopRequested | StopUnconfirmed => Some(AgentHomeOp::ConfirmJobStop { job_id }),
                    _ => None,
                },
            };
            let app = job.proposal_id.is_some_and(|id| approved.contains(&id));
            let review_count = reviews
                .get(&(job_id, job.principal_id))
                .copied()
                .unwrap_or(0);
            JobRow {
                job_id: job_id.to_string(),
                summary: if job.op_id == AGENT_TURN_OP_ID
                    && job.state == JobState::Running
                    && stop_op.is_none()
                {
                    "This run needs review in Chat.".into()
                } else {
                    jobs::summary(&job, callers.get(&job.principal_id).copied(), review_count)
                },
                updated_label: format_relative_age(job.updated_at, now),
                can_recover_handoff: is_recoverable_handoff_job(
                    &job.op_id,
                    job.state,
                    app,
                    job.checkpoint_json.is_some(),
                ),
                stop_op,
                op_id: job.op_id,
                state: job.state,
                proposal_id: job.proposal_id,
            }
        })
        .collect();
    AgentHomeDiskSnapshot {
        peers: snap.peers,
        persisted_policy_epoch: persisted,
        policy_epoch_error: snap.policy_epoch_error,
        proposals,
        packs,
        packs_error: snap.packs_error,
        siwa_error: snap.siwa_error,
        jobs,
        completed_day: Some(completed_day),
        jobs_error: snap.jobs_error,
        receipts: snap.receipts,
        receipts_error: snap.receipts_error,
        abandoned_job_count: abandoned,
    }
}

fn service_posture(s: AppsPostureStamp, apps_paused: bool) -> AgentHomePosture {
    AgentHomePosture {
        policy_epoch: s.policy_epoch,
        service_generation: s.service_generation,
        effective_profile: s.effective_profile,
        offline: s.offline,
        apps_paused,
    }
}

impl WorkspaceWindow {
    #[cfg(feature = "pack-peer-bridge")]
    pub(crate) fn review_child(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let sub = QuillSubRoute::Agents;
        if self.navigate_destination(CloakDestination::Quill { sub }, w, cx) {
            self.update_local_ui(cx, |ui| ui.quill_focus_task = Some(id));
        }
    }

    pub(crate) fn render_crown_cli_workers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return None;
        }
        let (active_count, workers) = self.service.live_peer_cli_workers();
        peer::render_crown_cli_workers(
            &workers,
            active_count,
            |wid, t: &mut Self, cx| {
                t.service.stop_peer_cli_worker_async(wid);
                cx.notify();
            },
            |t: &mut Self, cx| {
                t.service.stop_all_peer_cli_workers_async();
                cx.notify();
            },
            cx,
        )
    }

    pub(crate) fn trigger_agent_home_refresh(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let start_gen = sess.service_generation;
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::AhAction).busy {
            return;
        }
        let (seq, svc) = (st.slot_mut(Slot::AhSnap).next(), self.service.clone());
        spawn_bg_guarded(
            cx,
            move || agent_home_snapshot(&svc),
            move |t, cx| {
                t.apps_session_current(start_gen, cx)
                    && t.apps_ui(cx).is_some_and(|st| {
                        st.slot(Slot::AhSnap).seq == seq && !st.slot(Slot::AhAction).busy
                    })
            },
            |t, snap, cx| t.update_apps_ui(cx, |st| st.set_agent_home(snap)),
        );
    }

    fn begin_ah_action(
        &self,
        action: &str,
        warn_busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<(AppSession, u64)> {
        let sess = self.session.read(cx).clone();
        if let Err(msg) = check_posture(&sess, PostureRequirement::UnlockedLocal, action) {
            self.apps_note(NoticeTone::SecurityOrange, msg, cx);
            return None;
        }
        if sess.os_auth_in_progress {
            if warn_busy {
                self.apps_note(
                    NoticeTone::SecurityOrange,
                    "Owner authentication is already in progress.",
                    cx,
                );
            }
            return None;
        }
        let brk = self.is_any_break_ui_active(cx);
        let st = self.apps_ui_mut(cx);
        st.clear_stale_agent_home_presence(
            self.presence_request_gen,
            self.pending_presence_task.is_some(),
        );
        (!brk)
            .then(|| st.slot_mut(Slot::AhAction).try_start().map(|s| (sess, s)))
            .flatten()
    }

    fn start_verified_ah_op(&mut self, op: VerifiedAgentHomeOp, cx: &mut Context<Self>) {
        let Some((sess, seq)) =
            self.begin_ah_action("approving or recovering Agent Home actions", true, cx)
        else {
            return;
        };
        if matches!(&op, VerifiedAgentHomeOp::ApplyPeerWorkerPatch { .. })
            && !self
                .apps_ui(cx)
                .is_some_and(|st| st.peer_patch.matches_op(&op))
        {
            self.update_apps_ui(cx, |st| {
                st.slot_mut(Slot::AhAction).finish(seq);
                st.clear_peer_patch();
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    "Review the exact patch before applying.",
                );
            });
            return;
        }
        if let VerifiedAgentHomeOp::ApprovePeerHandoff {
            expected_policy_epoch,
            ..
        }
        | VerifiedAgentHomeOp::ApprovePeerSpawn {
            expected_policy_epoch,
            ..
        }
        | VerifiedAgentHomeOp::GrantPeerCliLink {
            expected_policy_epoch,
            ..
        } = &op
            && (*expected_policy_epoch == 0 || *expected_policy_epoch != sess.policy_epoch)
        {
            self.update_apps_ui(cx, |st| {
                st.slot_mut(Slot::AhAction).finish(seq);
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    format!(
                        "Security posture changed (expected Epoch #{expected_policy_epoch}, \
                         live Epoch #{}). Re-stage and review again.",
                        sess.policy_epoch
                    ),
                );
            });
            self.trigger_agent_home_refresh(cx);
            return;
        }
        let stamp = stamp_from_session(&sess);
        let expected = service_posture(stamp, sess.apps_paused);
        let prompt = match &op {
            VerifiedAgentHomeOp::ApproveHandoff { title, .. } => format!(
                "Confirm it is you to approve handoff: {}",
                Format::end_truncate(title, 60)
            ),
            VerifiedAgentHomeOp::ApproveSiwaGrant { agent_name, .. } => {
                format!("Confirm it is you to approve SIWA grant for {agent_name}")
            }
            VerifiedAgentHomeOp::RecoverHandoff { job_short, .. } => {
                format!("Confirm it is you to recover handoff commit {job_short}")
            }
            VerifiedAgentHomeOp::ApproveShieldedProposal { summary, .. } => format!(
                "Confirm it is you to approve private payment reservation: {}",
                Format::end_truncate(summary, 60)
            ),
            VerifiedAgentHomeOp::ApprovePeerHandoff { route, .. } => format!(
                "Confirm it is you to send masked peer handoff: {}",
                Format::end_truncate(route, 60)
            ),
            VerifiedAgentHomeOp::ApprovePeerSpawn { title, .. } => format!(
                "Confirm it is you to start sandboxed Gemini subagent: {}",
                Format::end_truncate(title, 60)
            ),
            VerifiedAgentHomeOp::GrantPeerCliLink { project_name, .. } => format!(
                "Confirm it is you to allow Gemini CLI subagents for {project_name} (4 hours)"
            ),
            VerifiedAgentHomeOp::ApplyPeerWorkerPatch { title, .. } => format!(
                "Confirm it is you to apply isolated worktree patch: {}",
                Format::end_truncate(title, 60)
            ),
        };
        let pgen = self.start_owner_presence_task(prompt, stamp.service_generation, None, move |t, res, cx| {
            t.refresh_all_stores(cx);
            let live_s = t.session.read(cx).clone();
            let live = stamp_from_session(&live_s);
            let st = t.apps_ui_mut(cx);
            if st.slot(Slot::AhAction).seq != seq { return; }
            st.agent_home_presence_gen = None;
            let patch_ok = st.peer_patch.matches_op(&op);
            let reject = |msg: String, cx: &mut Context<Self>| t.update_apps_ui(cx, |st| {
                st.slot_mut(Slot::AhAction).busy = false;
                st.set_notice(NoticeTone::SecurityOrange, msg);
            });
            if live.locked || service_posture(live, live_s.apps_paused) != expected {
                return reject("Session or security posture changed during owner confirmation; action was not executed.".into(), cx);
            }
            if !patch_ok {
                return reject(
                    "Patch review changed or closed during owner confirmation; patch was not applied."
                        .into(),
                    cx,
                );
            }
            let pres = match res {
                Ok(Ok(p)) if p.is_verified() && p.auth_generation() == live.service_generation => p,
                Ok(Ok(p)) => return reject(p.reason().unwrap_or("Owner presence was not verified.").to_owned(), cx),
                Ok(Err(e)) => return reject(e.to_string(), cx),
                Err(_) => return reject("Owner authentication did not complete.".into(), cx),
            };
            let work = move |s: &DesktopService| s.execute_verified_agent_home_op(op, expected, &pres);
            t.run_ah_op(live.service_generation, seq, NoticeTone::LiveGreen, work, cx);
        }, cx);
        self.update_apps_ui(cx, |st| {
            st.agent_home_presence_gen = Some(pgen);
            st.set_notice(
                NoticeTone::InfoBlue,
                "Confirm your identity to authorize this Agent Home action…",
            );
        });
    }

    fn dispatch_simple_ah_op(&self, op: AgentHomeOp, cx: &mut Context<Self>) {
        let Some((sess, seq)) = self.begin_ah_action("modifying Agent Home items", false, cx)
        else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        if st.peer_patch.clear_for_op(&op) {
            st.slot_mut(Slot::AhPeerPatch).reset();
        }
        cx.notify();
        self.run_ah_op(
            sess.service_generation,
            seq,
            NoticeTone::InfoBlue,
            move |s| s.execute_agent_home_op(op),
            cx,
        );
    }

    fn run_ah_op(
        &self,
        start_gen: u64,
        seq: u64,
        ok_tone: NoticeTone,
        exec: impl FnOnce(&DesktopService) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.apps_ui_mut(cx).slot_mut(Slot::AhSnap).next();
        let svc = self.service.clone();
        spawn_bg_apply(
            cx,
            move || exec(&svc),
            move |t, res, cx| {
                let cur = t.apps_session_current(start_gen, cx) && !t.is_any_break_ui_active(cx);
                let mut applied = false;
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::AhAction).finish(seq) || !cur {
                        return;
                    }
                    applied = true;
                    match res {
                        Ok(msg) => {
                            st.draft_preview = None;
                            st.clear_peer_patch();
                            st.set_notice(ok_tone, msg);
                        }
                        Err(err) => {
                            if matches!(ok_tone, NoticeTone::LiveGreen) {
                                st.clear_peer_patch();
                            }
                            st.set_notice(NoticeTone::SecurityOrange, err);
                        }
                    }
                });
                if applied {
                    t.refresh_all_stores(cx);
                    t.trigger_agent_home_refresh(cx);
                }
            },
        );
    }

    fn trigger_inspect_handoff(&self, pid: Uuid, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::AhAction).busy {
            return;
        }
        let (seq, svc) = (st.slot_mut(Slot::AhInspect).next(), self.service.clone());
        spawn_bg_guarded(
            cx,
            move || svc.inspect_staged_handoff_readonly(pid),
            move |t, cx| {
                t.apps_session_current(start_gen, cx)
                    && !t.is_any_break_ui_active(cx)
                    && t.apps_ui(cx)
                        .is_some_and(|st| st.slot(Slot::AhInspect).seq == seq)
            },
            |t, res, cx| {
                t.update_apps_ui(cx, |st| match res {
                    Ok(prev) => st.draft_preview = Some(prev),
                    Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                })
            },
        );
    }

    pub(super) fn render_agent_home_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        auth_busy: bool,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let hash = compute_posture_hash(stamp.effective_profile, stamp.offline, sess.policy_epoch);
        let (snap, mode) = (&ui.agent_home, self.break_ui_mode(cx));
        let (mut props, packs, mut jobs, receipts) = match mode {
            BreakUiMode::Normal => {
                let mut seen = BTreeSet::new();
                let ps: Vec<_> = self
                    .inbox
                    .read(cx)
                    .items
                    .iter()
                    .map(wallet_entry)
                    .chain(snap.proposals.iter().cloned())
                    .filter(|e| seen.insert(e.row.id.clone()))
                    .collect();
                (
                    ps,
                    snap.packs.clone(),
                    snap.jobs.clone(),
                    snap.receipts.clone(),
                )
            }
            BreakUiMode::Empty => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
            m => (
                build_unified_proposals(m, sess.policy_epoch, stamp.offline)
                    .into_iter()
                    .map(|row| AgentHomeProposalEntry {
                        row,
                        action: ProposalActionKind::ReadOnly,
                    })
                    .collect(),
                build_context_packs(m),
                build_job_journal_rows(m),
                Vec::new(),
            ),
        };
        let filters = props
            .iter()
            .map(|p| (p.row.domain_id.clone(), p.row.domain_title.clone()))
            .collect::<BTreeMap<_, _>>();
        let show_filters = filters.len() > 1;
        let selected = ui
            .selected_domain_filter
            .as_deref()
            .filter(|dom| show_filters && filters.contains_key(*dom));
        if let Some(dom) = selected {
            props.retain(|e| e.row.domain_id == dom);
        }
        let awaiting = props
            .iter()
            .filter(|p| p.row.status == PendingProposalStatus::Pending)
            .count();
        let (len, locked, normal) = (props.len(), sess.locked, mode == BreakUiMode::Normal);
        let can_mut = !locked && !auth_busy && normal && !ui.slot(Slot::AhAction).busy;
        let grp = |t: &str, n, s: &str, p: &str| format!("{t} ({})", Format::plural(n, s, p));
        let saved_policy_differs = snap
            .persisted_policy_epoch
            .is_some_and(|e| e != sess.policy_epoch);
        let (drawer, now) = (ui.approval_binding_drawer_open, Utc::now());
        let chips = UiSurface::bar()
            .id("agent-home-domain-filter-chips")
            .gap_1()
            .children(filters.into_iter().map(|(id, lbl)| {
                let on = selected == Some(id.as_str());
                Btn::v_toggle(
                    format!("dom-chip-{id}"),
                    lbl,
                    on,
                    move |t, cx| {
                        t.update_apps_ui(cx, |st| {
                            st.selected_domain_filter = (st.selected_domain_filter.as_deref()
                                != Some(id.as_str()))
                            .then(|| id.to_owned())
                        });
                    },
                    cx,
                )
            }));
        let prop_list = if props.is_empty() {
            EmptyState::new(
                "agent-home-proposals-empty",
                if selected.is_some() {
                    "No matching requests"
                } else if !snap.peers.items.is_empty() || !snap.peers.spawn_proposals.is_empty() {
                    "See handoffs in Peer Bridge"
                } else {
                    "No pending requests"
                },
                "Agent requests for approval will appear here.",
            )
            .action(Btn::v_win(
                "agent-home-open-inbox",
                "Wallet Review Inbox",
                Btn::Ghost,
                !normal,
                |t: &mut Self, w, cx| {
                    t.select_sphere(crate::state::CloakSphere::Apps, w, cx);
                    t.update_apps_ui(cx, |st| st.inbox_open = Some(true));
                },
                cx,
            ))
            .render(cx)
            .into_any_element()
        } else if len <= 5 {
            // Keep short queues in the page scroll, including at large text sizes.
            UiSurface::group_box("agent-home-proposals-virtual", cx)
                .children(props.iter().enumerate().map(|(ix, entry)| {
                    render_proposal_row(ix, entry, locked, can_mut, compact, cx)
                }))
                .into_any_element()
        } else {
            // Let the list measure wrapped actions and scaled labels as rows appear.
            let estimate = window.rem_size() * if compact { 6. } else { 3.5 };
            let key = format!("agent-requests-{}", selected.unwrap_or("all"));
            let scroll = window
                .use_keyed_state(key, cx, |_, _| {
                    ListState::new(0, ListAlignment::Top, estimate)
                })
                .read(cx)
                .clone();
            let row = cx.processor(move |_, ix: usize, _, cx| {
                render_proposal_row(ix, &props[ix], locked, can_mut, compact, cx)
            });
            Self::quill_list(
                UiSurface::group_box("agent-home-proposals-virtual", cx).h(rems(16.25)),
                scroll,
                len,
                estimate,
                row,
            )
            .into_any_element()
        };
        let clear_btn = selected.is_some().then(|| {
            Btn::v_ghost(
                "agent-home-clear-domain-filter",
                "Show all",
                |t, cx| t.update_apps_ui(cx, |st| st.selected_domain_filter = None),
                cx,
            )
            .into_any_element()
        });
        let prop_hdr = PageHeader::new(format!("Requests ({})", Format::thousands(len as u64)))
            .compact()
            .subtitle(format!(
                "{} awaiting review",
                Format::thousands(awaiting as u64)
            ))
            .maybe_right(clear_btn)
            .render(cx);
        let packs_len = packs.len();
        let pack_entries: Vec<_> = packs
            .iter()
            .map(|p| {
                (
                    format!(
                        "{} · {} · v{}",
                        p.title,
                        Format::middle_truncate(&p.id, 18),
                        p.version
                    ),
                    format!(
                        "{} · {}",
                        Format::middle_truncate(&p.sha256, 36),
                        p.scopes_summary
                    ),
                    Format::plural(p.handoff_count, "handoff", "handoffs"),
                )
            })
            .collect();
        let receipts_len = receipts.len();
        let rcpt_entries: Vec<_> = receipts
            .iter()
            .map(|e| {
                let p = &e.receipt.payload;
                let sig = if e.verified {
                    "Verified"
                } else {
                    "Invalid signature"
                };
                (
                    format!(
                        "{} · {}",
                        Format::middle_truncate(&p.receipt_id.to_string(), 16),
                        p.op_id
                    ),
                    format!("Policy Epoch {} · {sig}", p.policy_epoch),
                    format_relative_age(p.recorded_at, now),
                )
            })
            .collect();
        let focus = if self.quill_page == Some(QuillSubRoute::Agents) && normal && !locked {
            crate::spheres::local::local_ui_entity(&self.window_id, cx)
                .read(cx)
                .quill_focus_task
        } else {
            None
        };
        let cloud_online = !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud;
        let (mut focused, peers) = peer::rows(
            &snap.peers,
            (&ui.peer_patch, sess.policy_epoch, focus),
            (locked, can_mut, normal, cloud_online),
            (
                |op, t: &mut Self, cx| t.dispatch_simple_ah_op(op, cx),
                |op, t: &mut Self, cx| t.start_verified_ah_op(op, cx),
                |prompt: String, t: &mut Self, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(prompt));
                    t.apps_note(
                        NoticeTone::LiveGreen,
                        "Copied Astra + Gemini delegation prompt.",
                        cx,
                    );
                },
                |wid, t: &mut Self, cx| t.review_peer_patch(wid, cx),
                |t: &mut Self, w, cx| {
                    t.set_help_search_query("", w, cx);
                    t.open_help_guide_at(
                        Some("cloak/desktop-workflow"),
                        Some("set-up-gemini-for-delegation".into()),
                        w,
                        cx,
                    );
                },
            ),
            cx,
        );
        if focused.is_none()
            && let Some(id) = focus
        {
            let key = id.to_string();
            if let Some(i) = jobs.iter().position(|j| j.job_id == key) {
                focused = self
                    .job_journal_rows(&[jobs.remove(i)], can_mut, mode, cx)
                    .pop();
            }
        }
        let (active, jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|job| {
            matches!(
                job.state,
                JobState::Queued
                    | JobState::Running
                    | JobState::AwaitingApproval
                    | JobState::StopRequested
            )
        });
        let active_rows = self.job_journal_rows(&active, can_mut, mode, cx);
        let jobs_len = jobs.len();
        let (jobs_virtual, job_rows) = if jobs_len > 8 {
            let estimate = window.rem_size() * if compact { 5.5 } else { 3.5 };
            let scroll = window
                .use_keyed_state("agent-home-jobs-scroll", cx, |_, _| {
                    ListState::new(0, ListAlignment::Top, estimate)
                })
                .read(cx)
                .clone();
            let data = Rc::new(jobs);
            let row = cx.processor(move |this, ix: usize, _, cx| {
                this.render_job_row(&data[ix], can_mut, mode, cx)
            });
            let el = Self::quill_list(
                UiSurface::group_box("agent-home-job-journal", cx).h(rems(16.25)),
                scroll,
                jobs_len,
                estimate,
                row,
            )
            .into_any_element();
            (Some(el), Vec::new())
        } else {
            (None, self.job_journal_rows(&jobs, can_mut, mode, cx))
        };
        let draft_el = ui
            .draft_preview
            .clone()
            .map(|p| render_draft_preview(p, cx));
        let posture_lbl = security_posture_summary(stamp, sess.apps_paused);
        let ep_sub = if saved_policy_differs {
            "Saved permissions differ from the current session. Review them before approving."
        } else {
            "Review requests and track agent work."
        };
        let ep_ctrl = UiSurface::row_wrap()
            .gap_1()
            .child(Btn::v_win_act(
                "agent-controls",
                "Agent controls",
                Btn::Secondary,
                |t, w, cx| {
                    t.navigate_with_return(
                        "Agents",
                        CloakDestination::Quill {
                            sub: QuillSubRoute::Agents,
                        },
                        CloakDestination::Quill {
                            sub: QuillSubRoute::Controls,
                        },
                        w,
                        cx,
                    )
                },
                cx,
            ))
            .child(Btn::view(
                "agent-home-refresh-btn",
                "Refresh",
                Btn::Ghost,
                !normal,
                |t: &mut Self, cx| t.trigger_agent_home_refresh(cx),
                cx,
            ))
            .child(Btn::v_ghost(
                "agent-home-toggle-v3-drawer",
                if drawer {
                    "Hide details"
                } else {
                    "Security details…"
                },
                |t, cx| {
                    t.update_apps_ui(cx, |st| {
                        st.approval_binding_drawer_open = !st.approval_binding_drawer_open
                    })
                },
                cx,
            ));
        let abandoned_msg = "Some jobs from a previous session could not be marked for recovery. Restart Cloak to try again.";
        let scroll = focus.map_or_else(
            || "agent-home-tab-scroll".to_owned(),
            |id| format!("agent-home-{id}"),
        );
        let page = FormPageBuilder::new(scroll)
            .gap(12.)
            .bare_section("agent-home-policy-epoch-group", cx)
            .sub(posture_lbl, ep_sub, ep_ctrl, cx)
            .when(drawer, |b| b.row(render_v3_drawer(&sess, &hash, cx)))
            .when_some(
                store_notice(&snap.policy_epoch_error, normal, cx),
                |b, n| b.standalone(n, cx),
            )
            .when_some(store_notice(&snap.siwa_error, normal, cx), |b, n| {
                b.standalone(n, cx)
            })
            .when(focus.is_some(), |b| {
                b.section("agent-home-focused", "From chat", cx)
                    .empty_fallback("Task unavailable. Refresh to check again.")
                    .rows(focused)
            })
            .when(!active_rows.is_empty(), |b| {
                b.section("agent-home-active", "Active tasks", cx)
                    .rows(active_rows)
            })
            .when(len > 0 || selected.is_some(), |b| {
                b.standalone(prop_hdr, cx)
            })
            .when(show_filters, |b| b.standalone(chips, cx))
            .when_some(draft_el, |b, el| b.standalone(el, cx))
            .when(focus.is_none() || len > 0, |b| b.standalone(prop_list, cx));
        let page = page
            .when(!peers.is_empty(), |b| {
                b.section_sub(
                    "agent-home-peer-bridge",
                    peer::heading(&snap.peers),
                    "Share masked messages with local agents and run sandboxed Gemini CLI subagents.",
                    cx,
                )
                .rows(peers)
            })
            .when_some(store_notice(&snap.packs_error, normal, cx), |b, n| {
                b.standalone(n, cx)
            });
        let page = jobs::append_kv_section(
            page,
            (
                "agent-home-context-packs",
                "agent-home-packs-list",
                "agent-home-pack-row",
            ),
            (
                grp("Project Context Packs", packs_len, "pack", "packs"),
                "Project details prepared for another agent.",
                "No saved packs.",
            ),
            pack_entries,
            cx,
        )
        .when_some(store_notice(&snap.jobs_error, normal, cx), |b, n| {
            b.standalone(n, cx)
        })
        .when(normal && snap.abandoned_job_count > 0, |b| {
            b.banner(NoticeTone::SecurityOrange, abandoned_msg, None, cx)
        })
        .when(jobs_len > 0 || active.is_empty(), |b| {
            if let Some(el) = jobs_virtual {
                let hdr = UiSurface::section_header(
                    grp("History and recovery", jobs_len, "job", "jobs"),
                    None,
                    cx,
                );
                b.standalone(hdr, cx).standalone(el, cx)
            } else {
                b.section(
                    "agent-home-job-journal",
                    grp("History and recovery", jobs_len, "job", "jobs"),
                    cx,
                )
                .empty_fallback("No tasks yet.")
                .rows(job_rows)
            }
        })
        .when_some(store_notice(&snap.receipts_error, normal, cx), |b, n| {
            b.standalone(n, cx)
        });
        jobs::append_kv_section(
            page,
            (
                "agent-home-receipts",
                "agent-home-receipts-list",
                "agent-home-rcpt-row",
            ),
            (
                grp(
                    "Verified Execution Receipts",
                    receipts_len,
                    "receipt",
                    "receipts",
                ),
                "Inspect the record of a completed action.",
                "No execution receipts recorded yet.",
            ),
            rcpt_entries,
            cx,
        )
        .finish_scroll(cx)
    }

    fn job_journal_rows(
        &self,
        jobs: &[JobRow],
        can_mut: bool,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        jobs.iter()
            .map(|job| self.render_job_row(job, can_mut, mode, cx))
            .collect()
    }

    fn render_job_row(
        &self,
        job: &JobRow,
        can_mut: bool,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut label = job.state.label();
        if job.op_id == ASSIGNMENT_OP_ID
            && job.state != JobState::AwaitingApproval
            && let Some(AgentHomeOp::StopAgentTurn {
                job_id,
                run_generation,
            }) = &job.stop_op
        {
            let thread = cloak_desktop_service::domains::agent_home::connected_task_thread(*job_id);
            if let Some(pacing) = self
                .service
                .skycloak_thread_pacing(&thread, *run_generation)
            {
                label = pacing.activity_label(label);
            }
        }
        let status = if job.op_id == PEER_MESSAGE_OP_ID {
            job.updated_label.clone()
        } else {
            format!("{label} · {}", job.updated_label)
        };
        let mut right = UiSurface::row_wrap()
            .gap_1()
            .child(UiSurface::quiet(status, cx));
        if mode == BreakUiMode::Normal {
            if job.op_id == ASSIGNMENT_OP_ID
                && (job.stop_op.is_some() || job.state == JobState::Reconciling)
            {
                let (label, target) = if job.stop_op.is_some() {
                    (
                        "Guide",
                        CloakDestination::Quill {
                            sub: QuillSubRoute::Controls,
                        },
                    )
                } else {
                    (
                        "Activity",
                        CloakDestination::Apps {
                            sub: AppsSubRoute::LiveActivity,
                        },
                    )
                };
                let focused = job.stop_op.as_ref().and_then(|_| job.job_id.parse().ok());
                right = right.child(Btn::v_win_act(
                    format!("ah-open-{}", job.job_id),
                    label,
                    Btn::Ghost,
                    move |t, w, cx| {
                        t.navigate_with_return(
                            "Agents",
                            CloakDestination::Quill {
                                sub: QuillSubRoute::Agents,
                            },
                            target.clone(),
                            w,
                            cx,
                        );
                        t.update_local_ui(cx, |ui| ui.quill_focus_task = focused);
                    },
                    cx,
                ));
            }
            if job.can_recover_handoff
                && let Some(pid) = job.proposal_id
            {
                let op = VerifiedAgentHomeOp::RecoverHandoff {
                    proposal_id: pid,
                    job_short: jobs::short_id(job).into(),
                };
                right = right.child(v_btn(
                    format!("ah-recover-{}", job.job_id),
                    "Recover",
                    op,
                    can_mut,
                    cx,
                ));
            }
            if let Some(op) = job.stop_op.clone() {
                let (pfx, lbl) = if matches!(op, AgentHomeOp::ConfirmJobStop { .. }) {
                    ("ah-confirm-stop", "Confirm Stop")
                } else {
                    ("ah-stop", "Stop")
                };
                right = right.child(s_btn(
                    format!("{pfx}-{}", job.job_id),
                    lbl,
                    Btn::Ghost,
                    op,
                    can_mut,
                    cx,
                ));
            }
        }
        Row::sub(jobs::title(job), job.summary.clone(), right, cx)
    }
}

fn security_posture_summary(stamp: AppsPostureStamp, apps_paused: bool) -> String {
    let mode = match (stamp.locked, stamp.offline, stamp.effective_profile) {
        (true, _, _) => return "Locked".into(),
        (_, true, _) => return "Offline session".into(),
        (_, _, SecurityProfile::LocalOnly) => "Local only",
        (_, _, SecurityProfile::AnonCloud) => "Anon only (Tor)",
        (_, _, SecurityProfile::PrivateCloud) => "Normal Web",
    };
    if apps_paused {
        format!("{mode} · Apps paused")
    } else {
        mode.into()
    }
}

fn render_v3_drawer(sess: &AppSession, hash: &str, cx: &App) -> Div {
    let head = format!(
        "Posture digest: {} · Policy Epoch #{} · ApprovalBindingV3 (schema v{APPROVAL_BINDING_SCHEMA_VERSION})",
        Format::middle_truncate(hash, 34),
        sess.policy_epoch,
    );
    let body = format!(
        "Required V3 operations ({}): {}\n\
         Hard-blocked scopes ({}): ReadFinancialInfo, ExternalPublication, ModifySecurityPosture. \
         Any security posture change increments the Policy Epoch and marks staged approvals stale automatically.",
        V3_REQUIRED_OPERATION_IDS.len(),
        Format::end_truncate(&V3_REQUIRED_OPERATION_IDS.join(", "), 150),
        CapabilityScope::HARD_BLOCKED.len(),
    );
    UiSurface::padded(
        PostureBanner::note(NoticeTone::InfoBlue, head, body, cx).id("approval-binding-v3-drawer"),
    )
}

fn render_draft_preview(
    prev: StagedHandoffPreview,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let bind = if prev.proposal.approval_binding_v3.is_some() {
        "ApprovalBindingV3 attached"
    } else {
        "Legacy pre-V3 draft (re-rehearse before approving)"
    };
    let sub = format!(
        "By {} · sha256:{} · {bind}",
        prev.proposer.label,
        Format::middle_truncate(&prev.content_sha256, 20)
    );
    ConfirmSheet::modal(
        "agent-home-draft-preview",
        format!("Staged Handoff Preview: {}", prev.title),
        Some(sub.into()),
        "ah-close-draft-preview",
        cx.listener(|t, _, _, cx| t.update_apps_ui(cx, |st| st.draft_preview = None)),
        cx,
    )
    .child(UiSurface::quiet(prev.proposal.exact_effect, cx))
    .child(UiSurface::inset_text(
        Format::end_truncate(&prev.content, 480),
        false,
        cx,
    ))
}

fn v_btn(
    id: String,
    lbl: &'static str,
    op: VerifiedAgentHomeOp,
    can: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    Btn::v_primary(
        id,
        lbl,
        !can,
        move |t, cx| t.start_verified_ah_op(op.clone(), cx),
        cx,
    )
}

fn s_btn(
    id: String,
    lbl: &'static str,
    k: Btn,
    op: AgentHomeOp,
    can: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    Btn::view(
        id,
        lbl,
        k,
        !can,
        move |t, cx| t.dispatch_simple_ah_op(op.clone(), cx),
        cx,
    )
}

fn render_proposal_row(
    ix: usize,
    entry: &AgentHomeProposalEntry,
    locked: bool,
    can_mut: bool,
    compact: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let p = &entry.row;
    let cost = p.cost_micro_usd.map(Format::usd_micros).unwrap_or_else(|| {
        if p.wallet_proposal_id.is_some() {
            "See details".into()
        } else {
            "No spend".into()
        }
    });
    let st_lbl = format!("{} · {cost}", proposal_status_label(p.status));
    let st_tone = if p.status == PendingProposalStatus::Stale {
        NoticeTone::SecurityOrange
    } else {
        NoticeTone::Neutral
    };
    let mut right = UiSurface::row_wrap()
        .gap_1()
        .max_w_full()
        .child(StatusPill::label(st_lbl, st_tone, cx).font_features(ThemeTokens::tabular_nums()));
    match entry.action.clone() {
        ProposalActionKind::Wallet => {
            if let Some(pid) = p.wallet_proposal_id.clone() {
                let id = format!("ah-open-wallet-{pid}");
                right = right.child(Btn::v_win(
                    id,
                    "Review",
                    Btn::Primary,
                    locked,
                    move |t, w, cx| t.open_proposal_review(&pid, w, cx),
                    cx,
                ));
            }
        }
        ProposalActionKind::OwnerVerified {
            proposal_id: id,
            proposal_hash: hash,
            policy_epoch: ep,
            kind,
            can_approve,
            can_deny,
        } => {
            let short = id.simple().to_string();
            let (pfx, app, den, no_v3) = match kind {
                VerifiedProposalKind::Handoff {
                    is_handoff,
                    missing_v3_binding,
                } => {
                    if is_handoff {
                        right = right.child(Btn::view(
                            format!("ah-inspect-{short}"),
                            "Inspect",
                            Btn::Ghost,
                            locked,
                            move |t, cx| t.trigger_inspect_handoff(id, cx),
                            cx,
                        ));
                    }
                    (
                        "ah",
                        VerifiedAgentHomeOp::ApproveHandoff {
                            proposal_id: id,
                            expected_proposal_hash: hash,
                            expected_policy_epoch: ep,
                            title: p.title.clone(),
                        },
                        AgentHomeOp::DenyHandoff { proposal_id: id },
                        missing_v3_binding,
                    )
                }
                VerifiedProposalKind::SiwaGrant { agent_name } => (
                    "ah-siwa",
                    VerifiedAgentHomeOp::ApproveSiwaGrant {
                        proposal_id: id,
                        expected_proposal_hash: hash,
                        expected_policy_epoch: ep,
                        agent_name,
                    },
                    AgentHomeOp::DenySiwaGrant { proposal_id: id },
                    false,
                ),
                VerifiedProposalKind::ShieldedPrivatePay { summary } => {
                    right = right.child(Btn::v_win_act(
                        format!("ah-pf-open-{short}"),
                        "Open Pool",
                        Btn::Ghost,
                        |t, w, cx| {
                            t.navigate_destination(
                                CloakDestination::PrivateFunds {
                                    sub: PrivateFundsSubRoute::PrivacyPools,
                                },
                                w,
                                cx,
                            );
                        },
                        cx,
                    ));
                    (
                        "ah-pf",
                        VerifiedAgentHomeOp::ApproveShieldedProposal {
                            reservation_id: id,
                            expected_plan_sha256: hash,
                            expected_policy_epoch: ep,
                            summary,
                        },
                        AgentHomeOp::ReleaseShieldedProposal { reservation_id: id },
                        false,
                    )
                }
            };
            if no_v3 {
                right = right.child(s_btn(
                    format!("ah-upgrade-v3-{short}"),
                    "Re-rehearse (V3)",
                    Btn::Primary,
                    AgentHomeOp::UpgradeLegacyHandoff { proposal_id: id },
                    can_mut,
                    cx,
                ));
            } else if can_approve {
                right = right.child(v_btn(
                    format!("{pfx}-approve-{short}"),
                    "Approve",
                    app,
                    can_mut,
                    cx,
                ));
            }
            if can_deny {
                right = right.child(s_btn(
                    format!("{pfx}-decline-{short}"),
                    "Decline",
                    Btn::Danger,
                    den,
                    can_mut,
                    cx,
                ));
            }
        }
        ProposalActionKind::CrossDomainRoute {
            dest,
            target_id,
            label,
        } => {
            right = right.child(Btn::v_win_act(
                format!("ah-open-domain-{ix}"),
                label,
                Btn::Ghost,
                move |t, w, cx| {
                    if matches!(
                        dest,
                        CloakDestination::Local {
                            sub: LocalSubRoute::Notebooks
                        }
                    ) {
                        t.stage_pending_notebook_target(target_id.clone(), cx);
                    }
                    t.navigate_destination(dest.clone(), w, cx);
                },
                cx,
            ));
        }
        ProposalActionKind::ReadOnly => {}
    }
    let title = if p.wallet_proposal_id.is_some() {
        p.title.clone()
    } else {
        format!("{} · {} · {}", p.title, p.domain_title, p.id)
    };
    let effect = p.stale_reason.as_deref().unwrap_or(&p.exact_effect);
    let detail = format!("{} · {effect}", p.proposed_by);
    let labels = v_flex()
        .min_w_0()
        .when_else(compact, |d| d.w_full(), |d| d.flex_1())
        .gap_0p5()
        .child(
            div()
                .truncate()
                .text_xs()
                .font_medium()
                .child(title.clone()),
        )
        .child(UiSurface::quiet_trunc(detail.clone(), cx));
    UiSurface::row_wrap()
        .id(("ah-prop-row", ix))
        .role(Role::ListItem)
        .aria_label(title.clone())
        .aria_description(detail.clone())
        .tooltip(UiSurface::hint(format!("{title}\n{detail}")))
        .w_full()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(labels)
        .child(right)
        .into_any_element()
}
