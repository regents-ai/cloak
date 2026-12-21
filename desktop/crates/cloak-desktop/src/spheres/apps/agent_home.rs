//! Connected Apps -> Agent Home sub-tab: unified Proposals Inbox across all 19 MCP domains
//! (`uniform_list`), live OS Owner Presence approve/decline & legacy pre-V3 re-rehearsal,
//! `PolicyEpoch` & hard-blocked scopes, Project Context Packs, strictly side-effect-free
//! read-only Job Journal inspection with explicit recovery, and verified Ed25519 receipts.

use super::break_ui::{
    ALL_MCP_DOMAINS, ContextPackRow, JobRow, UnifiedProposalRow, build_context_packs,
    build_job_journal_rows, build_unified_proposals, canonical_domain_filter_id,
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
    CapabilityScope, DurableJob, JobState, Proposal, ProposalStatus, StagedHandoffPreview,
    current_runtime_session_id,
};
use cloak_core::app_platform::{PendingProposalItem, PendingProposalStatus, compute_posture_hash};
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, V3_REQUIRED_OPERATION_IDS, requires_approval_binding_v3,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::siwa_identity::{SiwaGrantProposal, SiwaGrantProposalStatus};
use cloak_core::task_grant::ShieldedReservation;
use cloak_desktop_service::domains::agent_home::AGENT_TURN_OP_ID;
use cloak_desktop_service::{AgentHomeOp, AgentHomePosture, DesktopService, VerifiedAgentHomeOp};
use cloak_platform::chrome::{
    CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute, RegentsSubRoute,
    WorkSubRoute,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, adaptive_row, btn, end_truncate, format_usd_micros,
    header_bar, human_plural, kv_sub, list_or_notice, maybe_group_rows, middle_truncate,
    notice_banner, pick, quiet_value, row_divider, row_sub, row_wrap, section_heading_xs,
    section_sub, settings_group, titled_card, v_btn, v_ghost, v_primary, v_scroll, v_toggle,
    virtual_list_frame, vlist_row, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use wallet_clear_sign_core::InboxProposalRef;

const WORK_SUB_ROUTES: &[(&str, WorkSubRoute)] = &[
    ("taskmarket", WorkSubRoute::Taskmarket),
    ("bio", WorkSubRoute::Bio),
    ("arkhai", WorkSubRoute::Arkhai),
    ("yukon", WorkSubRoute::Yukon),
    ("malibu", WorkSubRoute::Malibu),
    ("poidh", WorkSubRoute::Poidh),
    ("imd", WorkSubRoute::Imd),
    ("antseed", WorkSubRoute::Antseed),
    ("darkbloom", WorkSubRoute::Darkbloom),
    ("pearl", WorkSubRoute::Pearl),
    ("visa", WorkSubRoute::Visa),
];

fn cross_domain_destination(item: &PendingProposalItem) -> Option<CloakDestination> {
    let (sphere, tab, dom) = (
        item.sphere.as_str(),
        item.tab_id.as_str(),
        item.domain_id.as_str(),
    );
    let work = |sub| CloakDestination::Work {
        sub,
        item_id: item.target_id.clone(),
    };
    if let Some(&(_, sub)) = WORK_SUB_ROUTES
        .iter()
        .find(|&&(k, _)| (sphere == "localWork" && tab == k) || dom == k)
    {
        return Some(work(sub));
    }
    Some(match (sphere, tab, dom) {
        (_, _, "science" | "molecule") => work(WorkSubRoute::Bio),
        ("local", "notebooks", _) | (_, _, "notebooks") => CloakDestination::Local {
            sub: LocalSubRoute::Notebooks,
        },
        ("local", "models", _) | (_, _, "local_ai") => CloakDestination::Local {
            sub: LocalSubRoute::Models,
        },
        ("local", "swarm", _) | (_, _, "model_swarm") => CloakDestination::Local {
            sub: LocalSubRoute::Swarm,
        },
        (_, _, "core_context") => CloakDestination::Local {
            sub: LocalSubRoute::AiProfile,
        },
        ("privateFunds", "zama", _) | (_, _, "zama") => CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::Zama,
        },
        ("privateFunds", "aztec", _) | (_, _, "aztec" | "aztec_zkmoney") => {
            CloakDestination::PrivateFunds {
                sub: PrivateFundsSubRoute::Aztec,
            }
        }
        ("privateFunds", "monerium", _) | (_, _, "monerium") => CloakDestination::PrivateFunds {
            sub: PrivateFundsSubRoute::Monerium,
        },
        ("privateFunds", "privacyPools" | "privacy_pools_v2", _) | (_, _, "private_funds") => {
            CloakDestination::PrivateFunds {
                sub: PrivateFundsSubRoute::PrivacyPools,
            }
        }
        ("cloud", "blackthorn", _) | (_, _, "blackthorn") => CloakDestination::Cloud {
            sub: CloudSubRoute::Blackthorn,
        },
        ("regents", _, _) | (_, _, "regents" | "regents_work") => CloakDestination::Regents {
            sub: RegentsSubRoute::Today,
            item_id: item.target_id.clone(),
        },
        _ => return None,
    })
}

fn proposal_status(stale: bool) -> PendingProposalStatus {
    if stale {
        PendingProposalStatus::Stale
    } else {
        PendingProposalStatus::Pending
    }
}

fn epoch_drift_reason(epoch: u64, verb: &str) -> String {
    format!("Security posture changed since Epoch #{epoch} — {verb} before approving.")
}

fn build_pack_proposal_entry(
    prop: &Proposal,
    live_epoch: u64,
    live_posture_hash: Option<&str>,
    posture_mismatched: bool,
    now: DateTime<Utc>,
) -> AgentHomeProposalEntry {
    let is_handoff = prop.op_id.eq_ignore_ascii_case("cloak_pack_save_handoff");
    let pending = prop.status == ProposalStatus::Pending;
    let missing_v3 =
        pending && requires_approval_binding_v3(&prop.op_id) && prop.approval_binding_v3.is_none();
    let epoch_drifted = pending
        && (posture_mismatched
            || (live_epoch > 0 && prop.policy_epoch != live_epoch)
            || live_posture_hash.is_some_and(|h| !h.is_empty() && prop.posture_hash != h));
    let stale_reason = if missing_v3 {
        Some("Legacy draft lacks ApprovalBindingV3 — click Re-rehearse (V3) under the current posture before approving.".into())
    } else if pending && now >= prop.expires_at {
        Some("Proposal expired before approval — ask the agent to rehearse again.".into())
    } else if prop.status == ProposalStatus::Stale || epoch_drifted {
        Some(epoch_drift_reason(prop.policy_epoch, "re-stage"))
    } else {
        None
    };
    let status = proposal_status(stale_reason.is_some());
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: prop.proposal_id.to_string(),
            domain_id: "agent_home_packs".into(),
            domain_title: "Agent Home".into(),
            title: if prop.plain_english_summary.trim().is_empty() {
                format!("Agent Home · {}", prop.op_id)
            } else {
                prop.plain_english_summary.clone()
            },
            exact_effect: prop.exact_effect.clone(),
            proposed_by: if prop.destination_label.trim().is_empty() {
                "Connected Agent".into()
            } else {
                prop.destination_label.clone()
            },
            status,
            stale_reason,
            cost_micro_usd: (prop.cost_ceiling_micro_usd > 0)
                .then_some(prop.cost_ceiling_micro_usd),
            wallet_proposal_id: None,
        },
        action: ProposalActionKind::OwnerVerified {
            proposal_id: prop.proposal_id,
            proposal_hash: prop.proposal_hash.clone(),
            policy_epoch: prop.policy_epoch,
            kind: VerifiedProposalKind::Handoff {
                is_handoff,
                missing_v3_binding: is_handoff && missing_v3,
            },
            can_approve: is_handoff && status == PendingProposalStatus::Pending && !missing_v3,
            can_deny: pending || prop.status == ProposalStatus::Stale,
        },
    }
}

fn build_siwa_proposal_entry(
    prop: &SiwaGrantProposal,
    live_epoch: u64,
    posture_mismatched: bool,
) -> AgentHomeProposalEntry {
    let stale_reason = if prop.policy_epoch == 0 {
        Some("Missing valid PolicyEpoch — run cloak siwa grant again.".into())
    } else if posture_mismatched || (live_epoch > 0 && prop.policy_epoch != live_epoch) {
        Some(epoch_drift_reason(prop.policy_epoch, "re-propose"))
    } else {
        None
    };
    let status = proposal_status(stale_reason.is_some());
    let actions: Vec<_> = prop.allowed_actions.iter().map(|a| a.summary()).collect();
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: prop.proposal_id.to_string(),
            domain_id: "agent_home_packs".into(),
            domain_title: "SIWA Agents".into(),
            title: format!("Grant access for {}", prop.agent_name),
            exact_effect: format!(
                "Allow {} (up to {} calls) after OS owner verification.",
                actions.join(", "),
                prop.max_calls
            ),
            proposed_by: "SIWA Agent".into(),
            status,
            stale_reason,
            cost_micro_usd: None,
            wallet_proposal_id: None,
        },
        action: ProposalActionKind::OwnerVerified {
            proposal_id: prop.proposal_id,
            proposal_hash: prop.proposal_hash.clone(),
            policy_epoch: prop.policy_epoch,
            kind: VerifiedProposalKind::SiwaGrant {
                agent_name: prop.agent_name.clone(),
            },
            can_approve: status == PendingProposalStatus::Pending,
            can_deny: prop.status == SiwaGrantProposalStatus::Pending,
        },
    }
}

fn build_shielded_proposal_entry(
    prop: &ShieldedReservation,
    live_epoch: u64,
    blocked_by_posture: bool,
) -> AgentHomeProposalEntry {
    let stale_reason = blocked_by_posture.then(|| {
        "Private Funds execution requires Anon only (Tor) or All modes with Offline Session off."
            .into()
    });
    let status = proposal_status(stale_reason.is_some());
    let summary = format!("{} ({})", prop.asset_symbol, prop.merchant_id);
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: prop.reservation_id.to_string(),
            domain_id: "private_funds".into(),
            domain_title: "Private Funds · Privacy Pools v2".into(),
            title: format!("Private payment proposal: {summary}"),
            exact_effect: format!(
                "Reserve {} atomic {} for {} (plan {}…)",
                prop.amount_atomic,
                prop.asset_symbol,
                prop.merchant_id,
                prop.plan_sha256.chars().take(12).collect::<String>(),
            ),
            proposed_by: prop.caller_label.clone(),
            status,
            stale_reason,
            cost_micro_usd: None,
            wallet_proposal_id: None,
        },
        action: ProposalActionKind::OwnerVerified {
            proposal_id: prop.reservation_id,
            proposal_hash: prop.plan_sha256.clone(),
            policy_epoch: live_epoch,
            kind: VerifiedProposalKind::ShieldedPrivatePay { summary },
            can_approve: status == PendingProposalStatus::Pending && live_epoch > 0,
            can_deny: true,
        },
    }
}

fn summarize_durable_job(job: &DurableJob) -> String {
    if let Some(r) = job
        .stop_unconfirmed_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return r.to_owned();
    }
    let mut parts = Vec::new();
    if let Some(pid) = job.proposal_id {
        parts.push(format!(
            "Proposal {}",
            pid.to_string().chars().take(8).collect::<String>()
        ));
    }
    if job.checkpoint_json.is_some() {
        parts.push("checkpoint saved".into());
    }
    if !job.output_resource_ids.is_empty() {
        parts.push(human_plural(
            job.output_resource_ids.len(),
            "output artifact",
            "output artifacts",
        ));
    }
    if !job.spend_reservation_ids.is_empty() {
        parts.push(human_plural(
            job.spend_reservation_ids.len(),
            "spend reservation",
            "spend reservations",
        ));
    }
    if parts.is_empty() {
        "Recorded in durable job journal (read-only view).".into()
    } else {
        parts.join(" · ")
    }
}

pub(super) fn agent_home_snapshot(service: &DesktopService) -> AgentHomeDiskSnapshot {
    let Some(snapshot) = service.load_agent_home_disk_snapshot() else {
        return AgentHomeDiskSnapshot::default();
    };
    let now = Utc::now();
    let epoch = snapshot.epoch;
    let persisted_policy_epoch = (epoch.policy_epoch > 0).then_some(epoch.policy_epoch);
    let live_epoch = persisted_policy_epoch.unwrap_or(snapshot.live.policy_epoch);
    let persisted_posture_hash =
        (!epoch.last_posture_hash.is_empty()).then_some(epoch.last_posture_hash);
    let posture_mismatched = epoch.last_dimensions.is_some_and(|d| {
        d.security_profile != snapshot.live.effective_profile
            || d.offline_session_enforced != snapshot.live.offline
            || d.apps_paused != snapshot.live.apps_paused
    });
    let (mut pack_proposals, mut approved_ids) = (BTreeMap::new(), BTreeSet::new());
    for p in snapshot.context.proposals {
        if p.status == ProposalStatus::Approved {
            approved_ids.insert(p.proposal_id);
        } else if matches!(p.status, ProposalStatus::Pending | ProposalStatus::Stale) {
            pack_proposals.insert(p.proposal_id.to_string(), p);
        }
    }
    let packs = snapshot
        .context
        .packs
        .into_iter()
        .map(|pack| ContextPackRow {
            sha256: if pack.pack_sha256.trim().is_empty() {
                pack.compute_digest()
                    .unwrap_or_else(|_| "sha256:uncomputed".into())
            } else {
                pack.pack_sha256.clone()
            },
            scopes_summary: summarize_pack_scopes(&pack),
            id: pack.project_id.to_string(),
            title: pack.name,
            version: pack.pack_version,
            handoff_count: pack.handoff_artifacts.len(),
        })
        .collect();

    let mut seen_ids = BTreeSet::new();
    let mut proposals: Vec<AgentHomeProposalEntry> = pack_proposals
        .into_iter()
        .map(|(id, prop)| {
            seen_ids.insert(id);
            build_pack_proposal_entry(
                &prop,
                live_epoch,
                persisted_posture_hash.as_deref(),
                posture_mismatched,
                now,
            )
        })
        .collect();
    for prop in snapshot
        .grant_proposals
        .into_iter()
        .filter(|p| p.status == SiwaGrantProposalStatus::Pending)
    {
        if seen_ids.insert(prop.proposal_id.to_string()) {
            proposals.push(build_siwa_proposal_entry(
                &prop,
                live_epoch,
                posture_mismatched,
            ));
        }
    }
    let pp_blocked =
        snapshot.live.offline || snapshot.live.effective_profile == SecurityProfile::LocalOnly;
    for prop in snapshot.shielded_proposals {
        if seen_ids.insert(prop.reservation_id.to_string()) {
            proposals.push(build_shielded_proposal_entry(&prop, live_epoch, pp_blocked));
        }
    }
    for item in snapshot.proposals {
        if !seen_ids.insert(item.id.clone()) {
            continue;
        }
        let action = match cross_domain_destination(&item) {
            Some(dest) => ProposalActionKind::CrossDomainRoute {
                dest,
                target_id: item.target_id.clone(),
                label: "Open",
            },
            None => ProposalActionKind::ReadOnly,
        };
        proposals.push(AgentHomeProposalEntry {
            row: UnifiedProposalRow {
                id: item.id,
                domain_id: canonical_domain_filter_id(&item.domain_id),
                domain_title: item.domain_title,
                title: item.title,
                exact_effect: item.exact_effect,
                proposed_by: item.proposed_by,
                status: item.status,
                stale_reason: item.stale_reason,
                cost_micro_usd: item.cost_micro_usd,
                wallet_proposal_id: None,
            },
            action,
        });
    }

    let current_sid = current_runtime_session_id();
    let mut abandoned_job_count = 0usize;
    let jobs = snapshot
        .jobs
        .into_iter()
        .map(|job| {
            if job.owner_session_id.as_deref() != Some(current_sid)
                && matches!(job.state, JobState::Running | JobState::StopRequested)
            {
                abandoned_job_count += 1;
            }
            let short: String = job.job_id.to_string().chars().take(8).collect();
            let live_turn = job.op_id == AGENT_TURN_OP_ID && job.state == JobState::Running;
            let approved = job.proposal_id.is_some_and(|id| approved_ids.contains(&id));
            JobRow {
                job_id: format!("job-{short}"),
                summary: if live_turn {
                    "To stop this job, open its conversation in Chat.".into()
                } else {
                    summarize_durable_job(&job)
                },
                updated_label: format_relative_age(job.updated_at, now),
                can_recover_handoff: is_recoverable_handoff_job(
                    &job.op_id,
                    job.state,
                    approved,
                    job.checkpoint_json.is_some(),
                ),
                can_request_stop: !live_turn
                    && matches!(
                        job.state,
                        JobState::Running
                            | JobState::Queued
                            | JobState::Reconciling
                            | JobState::SuspendedOnSleep
                    ),
                can_confirm_stop: matches!(
                    job.state,
                    JobState::StopRequested | JobState::StopUnconfirmed
                ),
                op_id: job.op_id,
                state: job.state,
                full_job_id: Some(job.job_id),
                proposal_id: job.proposal_id,
            }
        })
        .collect();

    AgentHomeDiskSnapshot {
        persisted_policy_epoch,
        policy_epoch_error: snapshot.policy_epoch_error,
        proposals,
        packs,
        packs_error: snapshot.packs_error,
        siwa_error: snapshot.siwa_error,
        jobs,
        jobs_error: snapshot.jobs_error,
        receipts: snapshot.receipts,
        receipts_error: snapshot.receipts_error,
        abandoned_job_count,
    }
}

fn posture_for_service(stamp: AppsPostureStamp, apps_paused: bool) -> AgentHomePosture {
    AgentHomePosture {
        policy_epoch: stamp.policy_epoch,
        service_generation: stamp.service_generation,
        effective_profile: stamp.effective_profile,
        offline: stamp.offline,
        apps_paused,
    }
}

impl WorkspaceWindow {
    pub(crate) fn trigger_agent_home_refresh(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::AhAction).busy {
            return;
        }
        let my_seq = st.slot_mut(Slot::AhSnap).next();
        let svc = self.service.clone();
        spawn_bg_guarded(
            cx,
            move || agent_home_snapshot(&svc),
            move |this, cx| {
                this.apps_session_current(start_gen, cx)
                    && this.apps_ui(cx).is_some_and(|st| {
                        st.slot(Slot::AhSnap).seq == my_seq && !st.slot(Slot::AhAction).busy
                    })
            },
            move |this, snap, cx| this.update_apps_ui(cx, |st| st.agent_home = snap),
        );
    }

    fn begin_agent_home_action(
        &self,
        action: &str,
        warn_auth_busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<(AppSession, u64)> {
        let sess = self.session.read(cx).clone();
        if let Err(msg) = check_posture(&sess, PostureRequirement::UnlockedLocal, action) {
            self.update_apps_ui(cx, |st| st.set_notice(NoticeTone::SecurityOrange, msg));
            return None;
        }
        if sess.os_auth_in_progress {
            if warn_auth_busy {
                self.update_apps_ui(cx, |st| {
                    st.set_notice(
                        NoticeTone::SecurityOrange,
                        "Owner authentication is already in progress.",
                    );
                });
            }
            return None;
        }
        let in_break = self.is_any_break_ui_active(cx);
        let st = self.apps_ui_mut(cx);
        st.clear_stale_agent_home_presence(
            self.presence_request_gen,
            self.pending_presence_task.is_some(),
        );
        if in_break {
            return None;
        }
        st.slot_mut(Slot::AhAction)
            .try_start()
            .map(|seq| (sess, seq))
    }

    fn start_verified_agent_home_op(&mut self, op: VerifiedAgentHomeOp, cx: &mut Context<Self>) {
        let Some((sess, action_seq)) =
            self.begin_agent_home_action("approving or recovering Agent Home actions", true, cx)
        else {
            return;
        };
        let stamp = stamp_from_session(&sess);
        let expected = posture_for_service(stamp, sess.apps_paused);
        let prompt = match &op {
            VerifiedAgentHomeOp::ApproveHandoff { title, .. } => {
                format!(
                    "Confirm it is you to approve handoff: {}",
                    end_truncate(title, 60)
                )
            }
            VerifiedAgentHomeOp::ApproveSiwaGrant { agent_name, .. } => {
                format!("Confirm it is you to approve SIWA grant for {agent_name}")
            }
            VerifiedAgentHomeOp::RecoverHandoff { job_short, .. } => {
                format!("Confirm it is you to recover handoff commit {job_short}")
            }
            VerifiedAgentHomeOp::ApproveShieldedProposal { summary, .. } => {
                format!(
                    "Confirm it is you to approve private payment reservation: {}",
                    end_truncate(summary, 60)
                )
            }
        };
        let my_pgen = self.start_owner_presence_task(
            prompt,
            stamp.service_generation,
            None,
            move |this, auth_res, cx| {
                this.refresh_all_stores(cx);
                let live_sess = this.session.read(cx).clone();
                let live_stamp = stamp_from_session(&live_sess);
                let st = this.apps_ui_mut(cx);
                if st.slot(Slot::AhAction).seq != action_seq {
                    return;
                }
                st.agent_home_presence_gen = None;
                let reject = |msg: String, cx: &mut Context<Self>| {
                    this.update_apps_ui(cx, |st| {
                        st.slot_mut(Slot::AhAction).busy = false;
                        st.set_notice(NoticeTone::SecurityOrange, msg);
                    });
                };
                if live_stamp.locked
                    || posture_for_service(live_stamp, live_sess.apps_paused) != expected
                {
                    return reject(
                        "Session or security posture changed during owner confirmation; action was not executed."
                            .into(),
                        cx,
                    );
                }
                let presence = match auth_res {
                    Ok(Ok(p))
                        if p.is_verified()
                            && p.auth_generation() == live_stamp.service_generation =>
                    {
                        p
                    }
                    Ok(Ok(p)) => {
                        return reject(
                            p.reason()
                                .unwrap_or("Owner presence was not verified.")
                                .to_owned(),
                            cx,
                        );
                    }
                    Ok(Err(err)) => return reject(err.to_string(), cx),
                    Err(_) => return reject("Owner authentication did not complete.".into(), cx),
                };
                let snap_seq = this.apps_ui_mut(cx).slot_mut(Slot::AhSnap).next();
                this.run_agent_home_op(
                    live_stamp.service_generation,
                    action_seq,
                    snap_seq,
                    NoticeTone::LiveGreen,
                    move |svc| svc.execute_verified_agent_home_op(op, expected, &presence),
                    cx,
                );
            },
            cx,
        );
        self.update_apps_ui(cx, |st| {
            st.agent_home_presence_gen = Some(my_pgen);
            st.set_notice(
                NoticeTone::InfoBlue,
                "Confirm your identity to authorize this Agent Home action…",
            );
        });
    }

    fn dispatch_simple_agent_home_op(&self, op: AgentHomeOp, cx: &mut Context<Self>) {
        let Some((sess, action_seq)) =
            self.begin_agent_home_action("modifying Agent Home items", false, cx)
        else {
            return;
        };
        let snap_seq = self.apps_ui_mut(cx).slot_mut(Slot::AhSnap).next();
        cx.notify();
        self.run_agent_home_op(
            sess.service_generation,
            action_seq,
            snap_seq,
            NoticeTone::InfoBlue,
            move |svc| svc.execute_agent_home_op(op),
            cx,
        );
    }

    fn run_agent_home_op(
        &self,
        start_gen: u64,
        action_seq: u64,
        snap_seq: u64,
        success_tone: NoticeTone,
        execute: impl FnOnce(&DesktopService) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        spawn_bg_apply(
            cx,
            move || (execute(&svc), agent_home_snapshot(&svc)),
            move |this, (res, snap), cx| {
                let current =
                    this.apps_session_current(start_gen, cx) && !this.is_any_break_ui_active(cx);
                let mut applied = false;
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::AhAction).finish(action_seq) || !current {
                        return;
                    }
                    applied = true;
                    if st.slot(Slot::AhSnap).seq == snap_seq {
                        st.agent_home = snap;
                    }
                    match res {
                        Ok(msg) => {
                            st.draft_preview = None;
                            st.set_notice(success_tone, msg);
                        }
                        Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                    }
                });
                if applied {
                    this.refresh_all_stores(cx);
                }
            },
        );
    }

    fn trigger_inspect_staged_handoff(&self, proposal_id: Uuid, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::AhAction).busy {
            return;
        }
        let my_seq = st.slot_mut(Slot::AhInspect).next();
        let svc = self.service.clone();
        spawn_bg_guarded(
            cx,
            move || svc.inspect_staged_handoff_readonly(proposal_id),
            move |this, cx| {
                this.apps_session_current(start_gen, cx)
                    && !this.is_any_break_ui_active(cx)
                    && this
                        .apps_ui(cx)
                        .is_some_and(|st| st.slot(Slot::AhInspect).seq == my_seq)
            },
            move |this, res, cx| {
                this.update_apps_ui(cx, |st| match res {
                    Ok(prev) => st.draft_preview = Some(prev),
                    Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                });
            },
        );
    }

    pub(super) fn render_agent_home_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        os_auth_in_progress: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let posture_hash =
            compute_posture_hash(stamp.effective_profile, stamp.offline, sess.policy_epoch);
        let (snap, break_mode) = (&ui.agent_home, self.break_ui_mode(cx));
        let (mut proposals, packs, jobs, receipts) = match break_mode {
            BreakUiMode::Normal => {
                let mut seen = BTreeSet::new();
                let props: Vec<_> = self
                    .inbox
                    .read(cx)
                    .items
                    .iter()
                    .map(wallet_proposal_entry)
                    .chain(snap.proposals.iter().cloned())
                    .filter(|e| seen.insert(e.row.id.clone()))
                    .collect();
                (
                    props,
                    snap.packs.clone(),
                    snap.jobs.clone(),
                    snap.receipts.clone(),
                )
            }
            BreakUiMode::Empty => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
            mode => (
                build_unified_proposals(mode, sess.policy_epoch, stamp.offline)
                    .into_iter()
                    .map(|row| AgentHomeProposalEntry {
                        row,
                        action: ProposalActionKind::ReadOnly,
                    })
                    .collect(),
                build_context_packs(mode),
                build_job_journal_rows(mode),
                Vec::new(),
            ),
        };
        if let Some(domain) = ui.selected_domain_filter.as_deref() {
            proposals.retain(|e| e.row.domain_id == domain);
        }
        let (filtered_len, locked) = (proposals.len(), sess.locked);
        let can_mutate = !locked
            && !os_auth_in_progress
            && break_mode == BreakUiMode::Normal
            && !ui.slot(Slot::AhAction).busy;
        let normal = break_mode == BreakUiMode::Normal;
        let group_title =
            |title: &str, n, s: &str, p: &str| format!("{title} ({})", human_plural(n, s, p));
        let store_epoch_note = snap
            .persisted_policy_epoch
            .filter(|&e| e != sess.policy_epoch)
            .map(|e| format!(" · Store Epoch {e}"))
            .unwrap_or_default();
        let drawer_open = ui.approval_binding_drawer_open;
        let policy = adaptive_row(
            format!(
                "PolicyEpoch {}{store_epoch_note} · Gen {} · Accounting Rev {}",
                sess.policy_epoch, sess.service_generation, sess.accounting_revision
            ),
            Some(
                format!(
                    "Posture digest: {} · Hard-blocked scopes: {} (never grantable)",
                    middle_truncate(&posture_hash, 34),
                    CapabilityScope::HARD_BLOCKED.len()
                )
                .into(),
            ),
            row_wrap()
                .gap_1()
                .child(v_ghost(
                    "agent-home-refresh-btn",
                    "Refresh",
                    |this, cx| this.trigger_agent_home_refresh(cx),
                    cx,
                ))
                .child(v_ghost(
                    "agent-home-toggle-v3-drawer",
                    pick(drawer_open, "Hide ApprovalBindingV3", "ApprovalBindingV3…"),
                    |this, cx| {
                        this.update_apps_ui(cx, |st| {
                            st.approval_binding_drawer_open = !st.approval_binding_drawer_open
                        })
                    },
                    cx,
                )),
            cx,
        );
        let now = Utc::now();
        v_scroll("agent-home-tab-scroll")
            .child(
                settings_group("agent-home-policy-epoch-group", cx)
                    .child(policy)
                    .when(drawer_open, |el| {
                        el.child(row_divider(cx)).child(
                            v_flex()
                                .id("approval-binding-v3-drawer")
                                .px_3()
                                .py_2()
                                .gap_1()
                                .child(section_heading_xs(format!(
                                    "ApprovalBindingV3 (schema v{}) · Canonical RFC 8785 JCS Execution Revalidation",
                                    APPROVAL_BINDING_SCHEMA_VERSION
                                )))
                                .child(quiet_value(
                                    format!(
                                        "Required V3 operation IDs ({}): {}",
                                        V3_REQUIRED_OPERATION_IDS.len(),
                                        end_truncate(&V3_REQUIRED_OPERATION_IDS.join(", "), 150)
                                    ),
                                    cx,
                                ))
                                .child(quiet_value(
                                    "Hard-blocked scopes: ReadFinancialInfo, ExternalPublication, \
                                     ModifySecurityPosture. Any epoch drift invalidates pending \
                                     approvals automatically.",
                                    cx,
                                )),
                        )
                    }),
            )
            .children(store_notice(&snap.policy_epoch_error, normal, cx))
            .children(store_notice(&snap.siwa_error, normal, cx))
            .child(header_bar(
                format!(
                    "Unified Proposals Inbox ({} across {} domains)",
                    human_plural(filtered_len, "proposal", "proposals"),
                    ALL_MCP_DOMAINS.len()
                ),
                Some("Virtualized feed across all 19 MCP domains · wallet proposals route to Lock #2 review.".into()),
                ui.selected_domain_filter.is_some().then(|| {
                    v_ghost(
                        "agent-home-clear-domain-filter",
                        "All Domains",
                        |this, cx| this.update_apps_ui(cx, |st| st.selected_domain_filter = None),
                        cx,
                    )
                    .into_any_element()
                }),
                cx,
            ))
            .child(
                wrap_bar()
                    .id("agent-home-domain-filter-chips")
                    .gap_1()
                    .children(ALL_MCP_DOMAINS.iter().map(|&(dom_id, dom_label)| {
                        v_toggle(
                            format!("dom-chip-{dom_id}"),
                            dom_label,
                            ui.selected_domain_filter.as_deref() == Some(dom_id),
                            move |this, cx| {
                                this.update_apps_ui(cx, |st| {
                                    st.selected_domain_filter =
                                        (st.selected_domain_filter.as_deref() != Some(dom_id))
                                            .then(|| dom_id.to_owned());
                                });
                            },
                            cx,
                        )
                    })),
            )
            .when_some(ui.draft_preview.clone(), |el, prev| el.child(render_draft_preview_card(prev, cx)))
            .child(list_or_notice(
                filtered_len == 0,
                pick(ui.selected_domain_filter.is_some(), "No proposals in this domain", "No pending proposals"),
                "Staged agent proposals across all 19 MCP domains appear here for owner review.",
                cx,
                |cx| {
                    virtual_list_frame(
                        "agent-home-proposals-virtual-box",
                        260.0,
                        uniform_list(
                            "agent-home-proposals-uniform-list",
                            filtered_len,
                            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|ix| render_proposal_row(ix, &proposals[ix], locked, can_mutate, cx))
                                    .collect()
                            }),
                        )
                        .size_full(),
                        cx,
                    )
                },
            ))
            .child(section_sub(
                group_title("Project Context Packs", packs.len(), "pack", "packs"),
                "Scoped project packs with non-overwriting 0600 handoff artifacts.",
                cx,
            ))
            .children(store_notice(&snap.packs_error, normal, cx))
            .child(maybe_group_rows(
                "agent-home-context-packs",
                "No Project Context Packs saved on disk yet.",
                packs
                    .iter()
                    .map(|p| {
                        kv_sub(
                            format!("{} · {} · v{}", p.title, middle_truncate(&p.id, 18), p.version),
                            format!("{} · {}", middle_truncate(&p.sha256, 36), p.scopes_summary),
                            human_plural(p.handoff_count, "handoff", "handoffs"),
                            cx,
                        )
                    })
                    .collect(),
                cx,
            ))
            .child(header_bar(
                group_title("Job Journal & Handoff Recovery", jobs.len(), "job", "jobs"),
                Some("Cloak checks for interrupted jobs at startup.".into()),
                None,
                cx,
            ))
            .children(store_notice(&snap.jobs_error, normal, cx))
            .when(break_mode == BreakUiMode::Normal && snap.abandoned_job_count > 0, |el| {
                el.child(notice_banner(
                    NoticeTone::SecurityOrange,
                    "Some jobs from a previous session could not be marked for recovery. Restart Cloak to try again.",
                    None,
                    cx,
                ))
            })
            .child(self.render_job_journal_group(&jobs, can_mutate, break_mode, cx))
            .child(section_sub(
                group_title("Verified Execution Receipts", receipts.len(), "receipt", "receipts"),
                "Ed25519-signed execution receipts verified read-only from disk.",
                cx,
            ))
            .children(store_notice(&snap.receipts_error, normal, cx))
            .child(maybe_group_rows(
                "agent-home-receipts",
                "No execution receipts recorded yet.",
                receipts
                    .iter()
                    .map(|e| {
                        let p = &e.receipt.payload;
                        kv_sub(
                            format!("{} · {}", middle_truncate(&p.receipt_id.to_string(), 16), p.op_id),
                            format!("PolicyEpoch {} · {}", p.policy_epoch, pick(e.verified, "Verified", "Invalid signature")),
                            format_relative_age(p.recorded_at, now),
                            cx,
                        )
                    })
                    .collect(),
                cx,
            ))
    }

    fn render_job_journal_group(
        &self,
        jobs: &[JobRow],
        can_mutate: bool,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows: Vec<AnyElement> = jobs
            .iter()
            .map(|job| {
                let mut right = row_wrap().gap_1().child(quiet_value(
                    format!("{} · {}", job_state_label(job.state), job.updated_label),
                    cx,
                ));
                if mode == BreakUiMode::Normal {
                    if job.can_recover_handoff
                        && let Some(pid) = job.proposal_id
                    {
                        right = right.child(verified_button(
                            format!("ah-recover-{}", job.job_id),
                            "Recover",
                            VerifiedAgentHomeOp::RecoverHandoff {
                                proposal_id: pid,
                                job_short: job.job_id.clone(),
                            },
                            can_mutate,
                            cx,
                        ));
                    }
                    if let Some(job_id) = job.full_job_id
                        && (job.can_confirm_stop || job.can_request_stop)
                    {
                        let (id, label, op) = if job.can_confirm_stop {
                            (
                                format!("ah-confirm-stop-{}", job.job_id),
                                "Confirm Stop",
                                AgentHomeOp::ConfirmJobStop { job_id },
                            )
                        } else {
                            (
                                format!("ah-stop-{}", job.job_id),
                                "Stop",
                                AgentHomeOp::RequestJobStop { job_id },
                            )
                        };
                        right =
                            right.child(simple_button(id, label, Btn::Ghost, op, can_mutate, cx));
                    }
                }
                row_sub(
                    format!("{} · {}", job.job_id, job.op_id),
                    job.summary.clone(),
                    right,
                    cx,
                )
            })
            .collect();
        maybe_group_rows(
            "agent-home-job-journal",
            "Job journal is empty (read-only inspection).",
            rows,
            cx,
        )
    }
}

fn wallet_proposal_entry(item: &InboxProposalRef) -> AgentHomeProposalEntry {
    let stale = item.state != "awaiting_review";
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: format!("wallet-{}", item.proposal_id),
            domain_id: "agent_home_packs".into(),
            domain_title: "Wallet Review".into(),
            title: format!("{} · {}", item.proposal_id, item.summary_label),
            exact_effect: format!(
                "rev {} · {} · {} (detail loads strictly on open)",
                item.revision, item.state, item.environment_badge
            ),
            proposed_by: "Owner / Wallet Broker".into(),
            status: proposal_status(stale),
            stale_reason: stale.then(|| format!("Current state: {}", item.state)),
            cost_micro_usd: None,
            wallet_proposal_id: Some(item.proposal_id.clone()),
        },
        action: ProposalActionKind::Wallet,
    }
}

fn render_draft_preview_card(
    prev: StagedHandoffPreview,
    cx: &mut Context<WorkspaceWindow>,
) -> impl IntoElement {
    let binding_label = pick(
        prev.proposal.approval_binding_v3.is_some(),
        "ApprovalBindingV3 attached",
        "Legacy pre-V3 draft (re-rehearse before approving)",
    );
    titled_card(
        "agent-home-draft-preview",
        format!("Staged Handoff Preview: {}", prev.title),
        Some(
            format!(
                "By {} · sha256:{} · {binding_label}",
                prev.proposer.label,
                middle_truncate(&prev.content_sha256, 20)
            )
            .into(),
        ),
        Some(
            v_ghost(
                "ah-close-draft-preview",
                "Close",
                |this, cx| this.update_apps_ui(cx, |st| st.draft_preview = None),
                cx,
            )
            .into_any_element(),
        ),
        cx,
    )
    .bg(cx.theme().secondary)
    .child(quiet_value(prev.proposal.exact_effect, cx))
    .child(
        div()
            .text_xs()
            .child(end_truncate(&prev.content, 480).to_string()),
    )
}

fn verified_button(
    id: String,
    label: &'static str,
    op: VerifiedAgentHomeOp,
    can_mutate: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    v_primary(
        id,
        label,
        !can_mutate,
        move |this, cx| this.start_verified_agent_home_op(op.clone(), cx),
        cx,
    )
}

fn simple_button(
    id: String,
    label: &'static str,
    kind: Btn,
    op: AgentHomeOp,
    can_mutate: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    v_btn(
        id,
        label,
        kind,
        !can_mutate,
        move |this, cx| this.dispatch_simple_agent_home_op(op.clone(), cx),
        cx,
    )
}

fn render_proposal_row(
    ix: usize,
    entry: &AgentHomeProposalEntry,
    locked: bool,
    can_mutate: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let prop = &entry.row;
    let cost = prop
        .cost_micro_usd
        .map(format_usd_micros)
        .unwrap_or_else(|| "No spend".into());
    let sub = prop.stale_reason.as_deref().unwrap_or(&prop.exact_effect);
    let mut right = h_flex().gap_1().items_center().child(quiet_value(
        format!("{} · {cost}", proposal_status_label(prop.status)),
        cx,
    ));

    match entry.action.clone() {
        ProposalActionKind::Wallet => {
            if let Some(pid) = prop.wallet_proposal_id.clone() {
                right = right.child(btn(
                    format!("ah-open-wallet-{pid}"),
                    "Review",
                    Btn::Primary,
                    locked,
                    cx.listener(move |this, _, window, cx| {
                        this.open_proposal_review(&pid, window, cx)
                    }),
                ));
            }
        }
        ProposalActionKind::OwnerVerified {
            proposal_id,
            proposal_hash,
            policy_epoch,
            kind,
            can_approve,
            can_deny,
        } => {
            let short = proposal_id.simple().to_string();
            let (id_pfx, approve_op, deny_op, missing_v3) = match kind {
                VerifiedProposalKind::Handoff {
                    is_handoff,
                    missing_v3_binding,
                } => {
                    if is_handoff {
                        right = right.child(v_btn(
                            format!("ah-inspect-{short}"),
                            "Inspect",
                            Btn::Ghost,
                            locked,
                            move |this, cx| this.trigger_inspect_staged_handoff(proposal_id, cx),
                            cx,
                        ));
                    }
                    (
                        "ah",
                        VerifiedAgentHomeOp::ApproveHandoff {
                            proposal_id,
                            expected_proposal_hash: proposal_hash,
                            expected_policy_epoch: policy_epoch,
                            title: prop.title.clone(),
                        },
                        AgentHomeOp::DenyHandoff { proposal_id },
                        missing_v3_binding,
                    )
                }
                VerifiedProposalKind::SiwaGrant { agent_name } => (
                    "ah-siwa",
                    VerifiedAgentHomeOp::ApproveSiwaGrant {
                        proposal_id,
                        expected_proposal_hash: proposal_hash,
                        expected_policy_epoch: policy_epoch,
                        agent_name,
                    },
                    AgentHomeOp::DenySiwaGrant { proposal_id },
                    false,
                ),
                VerifiedProposalKind::ShieldedPrivatePay { summary } => {
                    right = right.child(act_btn(
                        format!("ah-pf-open-{short}"),
                        "Open Pool",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| {
                            this.navigate_destination(
                                CloakDestination::PrivateFunds {
                                    sub: PrivateFundsSubRoute::PrivacyPools,
                                },
                                window,
                                cx,
                            );
                        }),
                    ));
                    (
                        "ah-pf",
                        VerifiedAgentHomeOp::ApproveShieldedProposal {
                            reservation_id: proposal_id,
                            expected_plan_sha256: proposal_hash,
                            expected_policy_epoch: policy_epoch,
                            summary,
                        },
                        AgentHomeOp::ReleaseShieldedProposal {
                            reservation_id: proposal_id,
                        },
                        false,
                    )
                }
            };
            if missing_v3 {
                right = right.child(simple_button(
                    format!("ah-upgrade-v3-{short}"),
                    "Re-rehearse (V3)",
                    Btn::Primary,
                    AgentHomeOp::UpgradeLegacyHandoff { proposal_id },
                    can_mutate,
                    cx,
                ));
            } else if can_approve {
                right = right.child(verified_button(
                    format!("{id_pfx}-approve-{short}"),
                    "Approve",
                    approve_op,
                    can_mutate,
                    cx,
                ));
            }
            if can_deny {
                right = right.child(simple_button(
                    format!("{id_pfx}-decline-{short}"),
                    "Decline",
                    Btn::Danger,
                    deny_op,
                    can_mutate,
                    cx,
                ));
            }
        }
        ProposalActionKind::CrossDomainRoute {
            dest,
            target_id,
            label,
        } => {
            right = right.child(act_btn(
                format!("ah-open-domain-{ix}"),
                label,
                Btn::Ghost,
                cx.listener(move |this, _, window, cx| {
                    if matches!(
                        dest,
                        CloakDestination::Local {
                            sub: LocalSubRoute::Notebooks
                        }
                    ) {
                        this.stage_pending_notebook_target(target_id.clone(), cx);
                    }
                    this.navigate_destination(dest.clone(), window, cx);
                }),
            ));
        }
        ProposalActionKind::ReadOnly => {}
    }

    vlist_row(
        ("ah-prop-row", ix),
        58.0,
        cx.theme().border,
        format!(
            "[{}] {} ({})",
            prop.domain_title,
            end_truncate(&prop.title, 42),
            middle_truncate(&prop.id, 14)
        ),
        Some(
            format!(
                "{} · {}",
                end_truncate(&prop.proposed_by, 20),
                end_truncate(sub, 50)
            )
            .into(),
        ),
        right,
        cx,
    )
    .into_any_element()
}

fn job_state_label(state: JobState) -> &'static str {
    match state {
        JobState::Drafted => "Drafted",
        JobState::Rehearsing => "Rehearsing",
        JobState::AwaitingApproval => "Awaiting approval",
        JobState::Queued => "Queued",
        JobState::Running => "Running",
        JobState::StopRequested => "Stopping",
        JobState::Stopped => "Stopped",
        JobState::StopUnconfirmed => "Stop unconfirmed",
        JobState::SuspendedOnSleep => "Suspended on sleep",
        JobState::Reconciling => "Needs recovery",
        JobState::Completed => "Completed",
        JobState::PartialCompleted => "Partial (recoverable)",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
    }
}
