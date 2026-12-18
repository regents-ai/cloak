//! Connected Apps -> Agent Home sub-tab: unified Proposals Inbox across MCP domains
//! (`uniform_list`), live OS Owner Presence approve/decline & legacy pre-V3 re-rehearsal,
//! `PolicyEpoch` & hard-blocked scopes, Project Context Packs, strictly side-effect-free
//! read-only Job Journal inspection with explicit recovery, and verified Ed25519 receipts.

use super::break_ui::{
    ALL_MCP_DOMAINS, ContextPackUiRow, JobJournalUiRow, UnifiedProposalRow, build_context_packs,
    build_job_journal_rows, build_unified_proposals, canonical_domain_filter_id,
};
use super::state::{
    AgentHomeDiskSnapshot, AgentHomeJobEntry, AgentHomeProposalEntry, AgentHomeReceiptRow,
    AppsPostureStamp, AppsUiState, ProposalActionKind, StagedDraftPreviewUi, format_relative_age,
    is_recoverable_handoff_job, proposal_status_label, stamp_from_session, summarize_pack_scopes,
};
use crate::spheres::chat::popout::{self, PopOutCommand};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::agent_home::{
    CapabilityScope, DurableJob, JobState, Proposal, ProposalStatus, current_runtime_session_id,
};
use cloak_core::app_platform::{PendingProposalItem, PendingProposalStatus, compute_posture_hash};
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, V3_REQUIRED_OPERATION_IDS, requires_approval_binding_v3,
};
use cloak_core::siwa_identity::{SiwaGrantProposal, SiwaGrantProposalStatus};
use cloak_desktop_service::domains::agent_home::AGENT_TURN_OP_ID;
use cloak_desktop_service::{
    AgentHomeOp, AgentHomePosture, AgentRunState, DesktopService, VerifiedAgentHomeOp,
};
use cloak_platform::chrome::{
    CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute, RegentsSubRoute,
    WorkSubRoute,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, adaptive_row, btn, end_truncate, format_usd_micros,
    header_bar, human_plural, kv_sub, list_or_notice, maybe_group_rows, middle_truncate,
    notice_banner, pick, quiet_value, row_divider, row_sub, row_wrap, section_heading_xs,
    section_sub, settings_group, v_btn, v_ghost, v_primary, v_scroll, v_toggle, virtual_list_frame,
    vlist_row, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use wallet_clear_sign_core::InboxProposalRef;

fn cross_domain_destination(item: &PendingProposalItem) -> Option<CloakDestination> {
    let work = |sub| CloakDestination::Work {
        sub,
        item_id: item.target_id.clone(),
    };
    let local = |sub| CloakDestination::Local { sub };
    let funds = |sub| CloakDestination::PrivateFunds { sub };
    Some(
        match (
            item.sphere.as_str(),
            item.tab_id.as_str(),
            item.domain_id.as_str(),
        ) {
            ("localWork", "taskmarket", _) | (_, _, "taskmarket") => work(WorkSubRoute::Taskmarket),
            ("localWork", "bio", _) | (_, _, "science" | "bio" | "molecule") => {
                work(WorkSubRoute::Bio)
            }
            ("local", "notebooks", _) | (_, _, "notebooks") => local(LocalSubRoute::Notebooks),
            ("local", "models", _) | (_, _, "local_ai") => local(LocalSubRoute::Models),
            ("localWork", "arkhai", _) | (_, _, "arkhai") => work(WorkSubRoute::Arkhai),
            ("localWork", "yukon", _) | (_, _, "yukon") => work(WorkSubRoute::Yukon),
            ("localWork", "malibu", _) | (_, _, "malibu") => work(WorkSubRoute::Malibu),
            ("localWork", "poidh", _) | (_, _, "poidh") => work(WorkSubRoute::Poidh),
            ("local", "swarm", _) | (_, _, "model_swarm") => local(LocalSubRoute::Swarm),
            ("localWork", "imd", _) | (_, _, "imd") => work(WorkSubRoute::Imd),
            ("localWork", "antseed", _) | (_, _, "antseed") => work(WorkSubRoute::Antseed),
            ("localWork", "darkbloom", _) | (_, _, "darkbloom") => work(WorkSubRoute::Darkbloom),
            ("localWork", "pearl", _) | (_, _, "pearl") => work(WorkSubRoute::Pearl),
            ("localWork", "visa", _) | (_, _, "visa") => work(WorkSubRoute::Visa),
            ("privateFunds", "zama", _) | (_, _, "zama") => funds(PrivateFundsSubRoute::Zama),
            ("privateFunds", "aztec", _) | (_, _, "aztec" | "aztec_zkmoney") => {
                funds(PrivateFundsSubRoute::Aztec)
            }
            ("cloud", "blackthorn", _) | (_, _, "blackthorn") => CloakDestination::Cloud {
                sub: CloudSubRoute::Blackthorn,
            },
            ("regents", _, _) | (_, _, "regents" | "regents_work") => CloakDestination::Regents {
                sub: RegentsSubRoute::Today,
                item_id: item.target_id.clone(),
            },
            (_, _, "core_context") => local(LocalSubRoute::AiProfile),
            _ => return None,
        },
    )
}

fn proposal_status(stale: bool) -> PendingProposalStatus {
    if stale {
        PendingProposalStatus::Stale
    } else {
        PendingProposalStatus::Pending
    }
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
    let expired = pending && now >= prop.expires_at;
    let epoch_drifted = pending
        && (posture_mismatched
            || (live_epoch > 0 && prop.policy_epoch != live_epoch)
            || live_posture_hash.is_some_and(|h| !h.is_empty() && prop.posture_hash != h));
    let stale_reason = if missing_v3 {
        Some(
            "Legacy draft lacks ApprovalBindingV3 — click Re-rehearse (V3) under the current \
             posture before approving."
                .into(),
        )
    } else if expired {
        Some("Proposal expired before approval — ask the agent to rehearse again.".into())
    } else if prop.status == ProposalStatus::Stale || epoch_drifted {
        Some(format!(
            "Security posture changed since Epoch #{} — re-stage before approving.",
            prop.policy_epoch
        ))
    } else {
        None
    };
    let status = proposal_status(stale_reason.is_some());
    let title = if prop.plain_english_summary.trim().is_empty() {
        format!("Agent Home · {}", prop.op_id)
    } else {
        prop.plain_english_summary.clone()
    };
    let can_approve = is_handoff && status == PendingProposalStatus::Pending && !missing_v3;
    let can_deny = pending || prop.status == ProposalStatus::Stale;
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: prop.proposal_id.to_string(),
            domain_id: "agent_home_packs".into(),
            domain_title: "Agent Home".into(),
            title,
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
        action: ProposalActionKind::Handoff {
            proposal_id: prop.proposal_id,
            proposal_hash: prop.proposal_hash.clone(),
            policy_epoch: prop.policy_epoch,
            is_handoff,
            missing_v3_binding: is_handoff && missing_v3,
            can_approve,
            can_deny,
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
        Some(format!(
            "Security posture changed since Epoch #{} — re-propose before approving.",
            prop.policy_epoch
        ))
    } else {
        None
    };
    let status = proposal_status(stale_reason.is_some());
    let actions = prop
        .allowed_actions
        .iter()
        .map(|a| a.summary())
        .collect::<Vec<_>>()
        .join(", ");
    AgentHomeProposalEntry {
        row: UnifiedProposalRow {
            id: prop.proposal_id.to_string(),
            domain_id: "siwa".into(),
            domain_title: "SIWA Agents".into(),
            title: format!("Grant access for {}", prop.agent_name),
            exact_effect: format!(
                "Allow {} (up to {} calls) after OS owner verification.",
                actions, prop.max_calls
            ),
            proposed_by: "SIWA Agent".into(),
            status,
            stale_reason,
            cost_micro_usd: None,
            wallet_proposal_id: None,
        },
        action: ProposalActionKind::SiwaGrant {
            proposal_id: prop.proposal_id,
            proposal_hash: prop.proposal_hash.clone(),
            policy_epoch: prop.policy_epoch,
            agent_name: prop.agent_name.clone(),
            can_approve: status == PendingProposalStatus::Pending,
            can_deny: prop.status == SiwaGrantProposalStatus::Pending,
        },
    }
}

fn summarize_durable_job(job: &DurableJob) -> String {
    if let Some(reason) = job
        .stop_unconfirmed_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return reason.to_owned();
    }
    if job.op_id == AGENT_TURN_OP_ID {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(pid) = job.proposal_id {
        let short: String = pid.to_string().chars().take(8).collect();
        parts.push(format!("Proposal {short}"));
    }
    if job.checkpoint_json.is_some() {
        parts.push("checkpoint saved".into());
    }
    let outputs = job.output_resource_ids.len();
    if outputs > 0 {
        parts.push(human_plural(outputs, "output artifact", "output artifacts"));
    }
    let reservations = job.spend_reservation_ids.len();
    if reservations > 0 {
        parts.push(human_plural(
            reservations,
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
    let mut pack_proposals_by_id = BTreeMap::new();
    let mut approved_proposal_ids = BTreeSet::new();
    for p in snapshot.context.proposals {
        if p.status == ProposalStatus::Approved {
            approved_proposal_ids.insert(p.proposal_id);
        } else if matches!(p.status, ProposalStatus::Pending | ProposalStatus::Stale) {
            pack_proposals_by_id.insert(p.proposal_id.to_string(), p);
        }
    }
    let packs = snapshot
        .context
        .packs
        .into_iter()
        .map(|pack| {
            let sha256 = if pack.pack_sha256.trim().is_empty() {
                pack.compute_digest()
                    .unwrap_or_else(|_| "sha256:uncomputed".into())
            } else {
                pack.pack_sha256.clone()
            };
            let scopes_summary = summarize_pack_scopes(&pack);
            ContextPackUiRow {
                id: pack.project_id.to_string(),
                title: pack.name,
                version: pack.pack_version,
                sha256,
                handoff_count: pack.handoff_artifacts.len(),
                scopes_summary,
            }
        })
        .collect();

    let mut siwa_by_id = BTreeMap::new();
    for p in snapshot.grant_proposals {
        if p.status == SiwaGrantProposalStatus::Pending {
            siwa_by_id.insert(p.proposal_id.to_string(), p);
        }
    }

    // Pack IDs take priority over SIWA and then cross-domain proposals.
    let mut seen_ids = BTreeSet::new();
    let mut proposals = Vec::new();
    for (id, prop) in pack_proposals_by_id {
        seen_ids.insert(id);
        proposals.push(build_pack_proposal_entry(
            &prop,
            live_epoch,
            persisted_posture_hash.as_deref(),
            posture_mismatched,
            now,
        ));
    }
    for (id, prop) in siwa_by_id {
        if seen_ids.insert(id) {
            proposals.push(build_siwa_proposal_entry(
                &prop,
                live_epoch,
                posture_mismatched,
            ));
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
            let abandoned = job.owner_session_id.as_deref() != Some(current_sid)
                && matches!(job.state, JobState::Running | JobState::StopRequested);
            if abandoned {
                abandoned_job_count += 1;
            }
            let short_prefix: String = job.job_id.to_string().chars().take(8).collect();
            let summary = summarize_durable_job(&job);
            let thread_id = job
                .checkpoint_json
                .as_ref()
                .filter(|_| job.op_id == AGENT_TURN_OP_ID)
                .and_then(|checkpoint| checkpoint["threadId"].as_str())
                .map(str::to_owned);
            let job_id = job.job_id;
            let mut state = job.state;
            // A conversation worker confirms its own stop. Never mark it stopped by hand.
            let stop = match (job.op_id.as_str(), job.state) {
                (AGENT_TURN_OP_ID, JobState::Running | JobState::StopRequested) => {
                    if !abandoned && let Some(thread) = service.active_agent_turn(&job) {
                        if thread.run_state == AgentRunState::Stopping {
                            state = JobState::StopRequested;
                        }
                        (state == JobState::Running).then(|| AgentHomeOp::StopAgentTurn {
                            thread_id: thread.id.clone(),
                            run_gen: thread.active_run_generation,
                        })
                    } else {
                        state = JobState::Reconciling;
                        None
                    }
                }
                (AGENT_TURN_OP_ID, _) => None,
                (
                    _,
                    JobState::Running
                    | JobState::Queued
                    | JobState::Reconciling
                    | JobState::SuspendedOnSleep,
                ) => Some(AgentHomeOp::RequestJobStop { job_id }),
                (_, JobState::StopRequested | JobState::StopUnconfirmed) => {
                    Some(AgentHomeOp::ConfirmJobStop { job_id })
                }
                _ => None,
            };
            let updated_label = format_relative_age(job.updated_at, now);
            let proposal_approved = job
                .proposal_id
                .is_some_and(|id| approved_proposal_ids.contains(&id));
            let can_recover = is_recoverable_handoff_job(
                &job.op_id,
                job.state,
                proposal_approved,
                job.checkpoint_json.is_some(),
            );
            AgentHomeJobEntry {
                row: JobJournalUiRow {
                    job_id: format!("job-{short_prefix}"),
                    op_id: job.op_id,
                    state,
                    summary,
                    updated_label,
                },
                thread_id,
                proposal_id: job.proposal_id,
                can_recover_handoff: can_recover,
                stop,
            }
        })
        .collect();
    let receipts = snapshot
        .receipts
        .into_iter()
        .map(|e| AgentHomeReceiptRow {
            receipt_id: e.receipt.payload.receipt_id.to_string(),
            op_id: e.receipt.payload.op_id,
            policy_epoch: e.receipt.payload.policy_epoch,
            verified: e.verified,
            recorded_label: format_relative_age(e.receipt.payload.recorded_at, now),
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
        receipts,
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

impl AppsUiState {
    pub(super) fn clear_draft_preview(&mut self) {
        self.next_agent_home_inspect_gen();
        self.draft_preview = None;
    }
}

impl WorkspaceWindow {
    fn run_agent_home_task<T: Send + 'static>(
        &self,
        work: impl FnOnce(&DesktopService) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx.background_spawn(async move { work(&service) }).await;
            let _ = weak.update(cx, |this, cx| apply(this, result, cx));
        })
        .detach();
    }

    pub(crate) fn trigger_agent_home_refresh(&self, cx: &mut Context<Self>) {
        // A worker can confirm Stop while the action's earlier snapshot is still in flight.
        let my_gen = self.apps_ui_mut(cx).next_agent_home_gen();
        self.run_agent_home_task(
            agent_home_snapshot,
            move |this, snap, cx| {
                this.update_apps_ui(cx, |st| {
                    if st.agent_home_gen == my_gen {
                        st.agent_home = Some(snap.into());
                    }
                });
            },
            cx,
        );
    }

    fn start_verified_agent_home_op(&mut self, op: VerifiedAgentHomeOp, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || sess.os_auth_in_progress {
            self.update_apps_ui(cx, |st| {
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    if sess.locked {
                        "Unlock Cloak before approving or recovering Agent Home actions."
                    } else {
                        "Owner authentication is already in progress."
                    },
                );
            });
            return;
        }
        let stamp = stamp_from_session(&sess);
        let expected = posture_for_service(stamp, sess.apps_paused);
        let mode = self.break_ui_mode(cx);
        let state = self.reconcile_agent_home_presence(cx);
        if mode != BreakUiMode::Normal || state.agent_home_busy {
            return;
        }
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
        };
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_presence_gen = self.presence_request_gen;
        state.agent_home_busy = true;
        state.agent_home_presence_gen = Some(my_presence_gen);
        state.set_notice(
            NoticeTone::InfoBlue,
            "Confirm your identity to authorize this Agent Home action…",
        );
        let action_gen = state.next_agent_home_action_gen();
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            cx.notify();
        });
        cx.notify();

        let rx = self
            .service
            .request_owner_presence_async(prompt, stamp.service_generation);
        self.pending_presence_task = Some(cx.spawn(async move |weak_self, cx| {
            let auth_res = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                if this.presence_request_gen != my_presence_gen {
                    return;
                }
                this.pending_presence_task = None;
                this.refresh_all_stores(cx);
                let live_sess = this.session.read(cx).clone();
                let live_stamp = stamp_from_session(&live_sess);
                let state = this.apps_ui_mut(cx);
                if state.agent_home_action_gen != action_gen {
                    return;
                }
                state.agent_home_presence_gen = None;
                let reject = |message: String, cx: &mut Context<Self>| {
                    this.update_apps_ui(cx, |state| {
                        state.agent_home_busy = false;
                        state.set_notice(NoticeTone::SecurityOrange, message);
                    });
                };
                if live_stamp.locked
                    || posture_for_service(live_stamp, live_sess.apps_paused) != expected
                {
                    return reject(
                        "Session or security posture changed during owner confirmation; \
                         action was not executed."
                            .into(),
                        cx,
                    );
                }
                let presence = match auth_res {
                    Ok(Ok(presence))
                        if presence.is_verified()
                            && presence.auth_generation() == live_stamp.service_generation =>
                    {
                        presence
                    }
                    Ok(Ok(presence)) => {
                        return reject(
                            presence
                                .reason()
                                .unwrap_or("Owner presence was not verified.")
                                .to_owned(),
                            cx,
                        );
                    }
                    Ok(Err(err)) => return reject(err.to_string(), cx),
                    Err(_) => return reject("Owner authentication did not complete.".into(), cx),
                };
                let snapshot_gen = this.apps_ui_mut(cx).next_agent_home_gen();
                this.run_agent_home_op(
                    action_gen,
                    snapshot_gen,
                    NoticeTone::LiveGreen,
                    move |service| service.execute_verified_agent_home_op(op, expected, &presence),
                    cx,
                );
            });
        }));
    }

    fn reconcile_agent_home_presence<'a>(&self, cx: &'a mut App) -> &'a mut AppsUiState {
        let state = self.apps_ui_mut(cx);
        state.clear_stale_agent_home_presence(
            self.presence_request_gen,
            self.pending_presence_task.is_some(),
        );
        state
    }

    fn dispatch_simple_agent_home_op(&self, op: AgentHomeOp, cx: &mut Context<Self>) {
        let sess = self.session.read(cx).clone();
        if sess.locked || sess.os_auth_in_progress {
            self.update_apps_ui(cx, |st| {
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    "Unlock Cloak before modifying Agent Home items.",
                );
            });
            return;
        }
        let in_break = self.is_any_break_ui_active(cx);
        let state = self.reconcile_agent_home_presence(cx);
        if in_break || state.agent_home_busy {
            return;
        }
        state.agent_home_busy = true;
        let action_gen = state.next_agent_home_action_gen();
        let snapshot_gen = state.next_agent_home_gen();
        cx.notify();
        self.run_agent_home_op(
            action_gen,
            snapshot_gen,
            NoticeTone::InfoBlue,
            move |service| service.execute_agent_home_op(op),
            cx,
        );
    }

    fn run_agent_home_op(
        &self,
        action_gen: u64,
        snapshot_gen: u64,
        success_tone: NoticeTone,
        execute: impl FnOnce(&DesktopService) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run_agent_home_task(
            move |service| {
                let result = execute(service);
                (result, agent_home_snapshot(service))
            },
            move |this, (res, snap), cx| {
                let mut applied = false;
                this.update_apps_ui(cx, |st| {
                    if st.agent_home_action_gen != action_gen {
                        return;
                    }
                    applied = true;
                    st.agent_home_busy = false;
                    if st.agent_home_gen == snapshot_gen {
                        st.agent_home = Some(snap.into());
                    }
                    match res {
                        Ok(msg) => {
                            st.clear_draft_preview();
                            st.set_notice(success_tone, msg);
                        }
                        Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                    }
                });
                if applied {
                    this.refresh_all_stores(cx);
                }
            },
            cx,
        );
    }

    fn trigger_inspect_staged_handoff(&self, proposal_id: Uuid, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let state = self.apps_ui_mut(cx);
        if state.agent_home_busy {
            return;
        }
        state.clear_draft_preview();
        let my_gen = state.agent_home_inspect_gen;
        cx.notify();
        self.run_agent_home_task(
            move |service| {
                let prev = service.inspect_staged_handoff_readonly(proposal_id)?;
                Ok::<_, String>(StagedDraftPreviewUi {
                    title: prev.title,
                    proposer: prev.proposer.label,
                    content_sha256: prev.content_sha256,
                    excerpt: end_truncate(&prev.content, 480).to_string(),
                    exact_effect: prev.proposal.exact_effect,
                    has_v3_binding: prev.proposal.approval_binding_v3.is_some(),
                })
            },
            move |this, res, cx| {
                let locked_now = this.session.read(cx).locked;
                let in_break = this.is_any_break_ui_active(cx);
                this.update_apps_ui(cx, |st| {
                    if st.agent_home_inspect_gen != my_gen || locked_now || in_break {
                        return;
                    }
                    match res {
                        Ok(prev) => st.draft_preview = Some(prev),
                        Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                    }
                });
            },
            cx,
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
        let break_mode = self.break_ui_mode(cx);
        let snap = match (break_mode, ui.agent_home.as_deref()) {
            (BreakUiMode::Normal, Some(snapshot)) => snapshot,
            (BreakUiMode::Normal, None) => {
                return quiet_value("Loading Agent Home…", cx).into_any_element();
            }
            _ => &AgentHomeDiskSnapshot::default(),
        };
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
                    .filter(|entry| seen.insert(entry.row.id.clone()))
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
                build_job_journal_rows(mode)
                    .into_iter()
                    .map(|row| AgentHomeJobEntry {
                        row,
                        thread_id: None,
                        proposal_id: None,
                        can_recover_handoff: false,
                        stop: None,
                    })
                    .collect(),
                Vec::new(),
            ),
        };

        if let Some(domain) = ui.selected_domain_filter.as_deref() {
            proposals.retain(|entry| entry.row.domain_id == domain);
        }
        let filtered_len = proposals.len();
        let chat_titles = if break_mode == BreakUiMode::Normal
            && jobs.iter().any(|entry| entry.thread_id.is_some())
        {
            self.service.saved_chat_titles()
        } else {
            BTreeMap::new()
        };
        let (running, jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|entry| {
            entry.row.op_id == AGENT_TURN_OP_ID
                && matches!(entry.row.state, JobState::Running | JobState::StopRequested)
                && break_mode == BreakUiMode::Normal
        });
        let locked = sess.locked;
        let can_mutate = !locked
            && !os_auth_in_progress
            && break_mode == BreakUiMode::Normal
            && !ui.agent_home_busy;
        let empty_title = pick(
            ui.selected_domain_filter.is_some(),
            "No proposals in this domain",
            "No pending proposals",
        );
        let incomplete = snap.policy_epoch_error.is_some()
            || snap.siwa_error.is_some()
            || snap.packs_error.is_some();
        let store_error = |error: &Option<String>, cx: &App| {
            error
                .as_ref()
                .map(|message| notice_banner(NoticeTone::SecurityOrange, message.clone(), None, cx))
        };
        let group_title = |title: &str, count, singular: &str, plural: &str, unavailable: bool| {
            if unavailable {
                return title.to_owned();
            }
            format!("{title} ({})", human_plural(count, singular, plural))
        };
        let store_epoch_note = snap
            .persisted_policy_epoch
            .filter(|&e| e != sess.policy_epoch)
            .map(|e| format!(" · Store Epoch {e}"))
            .unwrap_or_default();

        let drawer_open = ui.approval_binding_drawer_open;
        let refresh = (break_mode == BreakUiMode::Normal).then(|| {
            v_ghost(
                "agent-home-refresh-btn",
                "Refresh",
                |this, cx| {
                    this.update_apps_ui(cx, AppsUiState::clear_draft_preview);
                    this.trigger_agent_home_refresh(cx);
                },
                cx,
            )
        });
        let toggle = v_ghost(
            "agent-home-toggle-v3-drawer",
            pick(drawer_open, "Hide ApprovalBindingV3", "ApprovalBindingV3…"),
            |this, cx| {
                this.update_apps_ui(cx, |st| {
                    st.approval_binding_drawer_open = !st.approval_binding_drawer_open;
                });
            },
            cx,
        );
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
            row_wrap().gap_1().children(refresh).child(toggle),
            cx,
        );
        v_scroll("agent-home-tab-scroll")
            .when(!running.is_empty(), |el| {
                el.child(section_heading_xs("Skycloak Guide"))
                    .child(self.render_job_journal_group("guide-live-tasks", &running, &chat_titles, can_mutate, break_mode, cx))
            })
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
                                    "ApprovalBindingV3 (schema v{}) · Canonical RFC 8785 JCS \
                                     Execution Revalidation",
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
            .children(store_error(&snap.policy_epoch_error, cx))
            .children(store_error(&snap.siwa_error, cx))
            .child(header_bar(
                group_title("Unified Proposals Inbox", filtered_len, "proposal", "proposals", incomplete),
                Some("Choose a domain to filter proposals. Wallet proposals open separately for review.".into()),
                ui.selected_domain_filter.is_some().then(|| {
                    v_ghost("agent-home-clear-domain-filter", "All Domains", |this, cx| {
                        this.update_apps_ui(cx, |st| {
                            st.clear_draft_preview();
                            st.selected_domain_filter = None;
                        });
                    }, cx)
                    .into_any_element()
                }),
                cx,
            ))
            .child(
                wrap_bar()
                    .id("agent-home-domain-filter-chips")
                    .gap_1()
                    .children(ALL_MCP_DOMAINS.iter().map(|&(dom_id, dom_label)| {
                        let active = ui.selected_domain_filter.as_deref() == Some(dom_id);
                        v_toggle(
                            format!("dom-chip-{dom_id}"),
                            dom_label,
                            active,
                            move |this, cx| {
                                this.update_apps_ui(cx, |st| {
                                    st.clear_draft_preview();
                                    st.selected_domain_filter = (st.selected_domain_filter.as_deref() != Some(dom_id))
                                        .then(|| dom_id.to_owned());
                                });
                            },
                            cx,
                        )
                    })),
            )
            .when_some(ui.draft_preview.clone(), |el, prev| {
                el.child(render_draft_preview_card(prev, cx))
            })
            .child(list_or_notice(
                filtered_len == 0,
                pick(incomplete, "Some proposals couldn’t be loaded", empty_title),
                pick(incomplete, "Check the read errors and try Refresh.", "Proposals appear here when an agent requests your review."),
                cx,
                |cx| {
                    virtual_list_frame(
                        "agent-home-proposals-virtual-box",
                        260.0,
                        uniform_list(
                            "agent-home-proposals-uniform-list",
                            filtered_len,
                            cx.processor(move |_this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|ix| {
                                        let entry = &proposals[ix];
                                        render_proposal_row(ix, entry, locked, can_mutate, cx)
                                    })
                                    .collect()
                            }),
                        )
                        .size_full(),
                        cx,
                    )
                },
            ))
            .child(section_sub(
                group_title("Project Context Packs", packs.len(), "pack", "packs", snap.packs_error.is_some()),
                "Scoped project packs with non-overwriting 0600 handoff artifacts.",
                cx,
            ))
            .children(store_error(&snap.packs_error, cx))
            .when(snap.packs_error.is_none(), |el| el.child(render_context_packs_group(&packs, cx)))
            .child(header_bar(
                group_title("Job Journal & Handoff Recovery", jobs.len(), "job", "jobs", snap.jobs_error.is_some()),
                Some("Cloak checks for interrupted jobs at startup.".into()),
                None,
                cx,
            ))
            .children(store_error(&snap.jobs_error, cx))
            .when(break_mode == BreakUiMode::Normal && snap.abandoned_job_count > 0, |el| {
                el.child(notice_banner(
                    NoticeTone::SecurityOrange,
                    "Some jobs from a previous session could not be marked for recovery. Restart Cloak to try again.",
                    None, cx,
                ))
            })
            .when(snap.jobs_error.is_none(), |el| {
                el.child(self.render_job_journal_group("agent-home-job-journal", &jobs, &chat_titles, can_mutate, break_mode, cx))
            })
            .child(section_sub(
                group_title("Verified Execution Receipts", receipts.len(), "receipt", "receipts", snap.receipts_error.is_some()),
                "Ed25519-signed execution receipts verified read-only from disk.",
                cx,
            ))
            .children(store_error(&snap.receipts_error, cx))
            .when(snap.receipts_error.is_none(), |el| el.child(render_receipts_group(&receipts, cx)))
            .into_any_element()
    }

    fn open_agent_job_chat(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) || !self.service.saved_chat_titles().contains_key(id) {
            cx.notify();
        } else if popout::is_thread_popped_out(id, cx) {
            let cmd = PopOutCommand::PopOutOrFocus(id.to_owned());
            popout::execute_popout_command(self, cmd, window, cx);
        } else {
            let dest = CloakDestination::Chat {
                item_id: Some(id.to_owned()),
            };
            self.navigate_destination(dest, window, cx);
        }
    }

    fn render_job_journal_group(
        &self,
        id: &'static str,
        jobs: &[AgentHomeJobEntry],
        chat_titles: &BTreeMap<String, String>,
        can_mutate: bool,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows: Vec<AnyElement> = jobs
            .iter()
            .map(|entry| {
                let job = &entry.row;
                let state = job_state_label(job);
                let mut summary = job.summary.clone();
                let mut right = row_wrap()
                    .gap_1()
                    .child(quiet_value(format!("{state} · {}", job.updated_label), cx));
                if mode == BreakUiMode::Normal {
                    if job.op_id == AGENT_TURN_OP_ID {
                        let chat = entry
                            .thread_id
                            .as_ref()
                            .and_then(|id| chat_titles.get_key_value(id));
                        let label = if let Some((id, title)) = chat {
                            let id = id.clone();
                            let open = act_btn(
                                format!("ah-open-chat-{}", job.job_id),
                                "Open Chat",
                                Btn::Ghost,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_agent_job_chat(&id, window, cx);
                                }),
                            );
                            right = right.child(open.tooltip(title.clone()));
                            end_truncate(title, 72)
                        } else {
                            "Chat unavailable.".into()
                        };
                        summary = if summary.is_empty() {
                            label
                        } else {
                            format!("{label} · {summary}")
                        };
                    }
                    if entry.can_recover_handoff
                        && let Some(pid) = entry.proposal_id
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
                    if let Some(op) = &entry.stop {
                        let confirm = matches!(op, AgentHomeOp::ConfirmJobStop { .. });
                        let kind = pick(confirm, "confirm-stop", "stop");
                        right = right.child(simple_button(
                            format!("ah-{kind}-{}", job.job_id),
                            pick(confirm, "Confirm Stop", "Stop"),
                            if job.op_id == AGENT_TURN_OP_ID {
                                Btn::Danger
                            } else {
                                Btn::Ghost
                            },
                            op.clone(),
                            can_mutate,
                            cx,
                        ));
                    }
                }
                let name = pick(job.op_id == AGENT_TURN_OP_ID, "Nanocode", &job.op_id);
                row_sub(format!("{name} · {}", job.job_id), summary, right, cx)
            })
            .collect();
        maybe_group_rows(id, "No recorded jobs.", rows, cx)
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
    prev: StagedDraftPreviewUi,
    cx: &mut Context<WorkspaceWindow>,
) -> impl IntoElement {
    let binding_label = pick(
        prev.has_v3_binding,
        "ApprovalBindingV3 attached",
        "Legacy pre-V3 draft (re-rehearse before approving)",
    );
    v_flex()
        .id("agent-home-draft-preview")
        .p_3()
        .gap_1p5()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .justify_between()
                .child(section_heading_xs(format!(
                    "Staged Handoff Preview: {}",
                    prev.title
                )))
                .child(v_ghost(
                    "ah-close-draft-preview",
                    "Close",
                    |this, cx| {
                        this.update_apps_ui(cx, AppsUiState::clear_draft_preview);
                    },
                    cx,
                )),
        )
        .child(quiet_value(
            format!(
                "By {} · sha256:{} · {binding_label}",
                prev.proposer,
                middle_truncate(&prev.content_sha256, 20)
            ),
            cx,
        ))
        .child(quiet_value(prev.exact_effect, cx))
        .child(div().text_xs().child(prev.excerpt))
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
    let status = proposal_status_label(prop.status);
    let sub = prop.stale_reason.as_deref().unwrap_or(&prop.exact_effect);
    let mut right = h_flex()
        .gap_1()
        .child(quiet_value(format!("{status} · {cost}"), cx));

    let approve = |id, op, cx: &mut Context<WorkspaceWindow>| {
        verified_button(id, "Approve", op, can_mutate, cx)
    };
    let decline = |id, op, cx: &mut Context<WorkspaceWindow>| {
        simple_button(id, "Decline", Btn::Danger, op, can_mutate, cx)
    };

    match entry.action.clone() {
        ProposalActionKind::Wallet => {
            if let Some(proposal_id) = prop.wallet_proposal_id.clone() {
                right = right.child(btn(
                    format!("ah-open-wallet-{proposal_id}"),
                    "Review",
                    Btn::Primary,
                    locked,
                    cx.listener(move |this, _, window, cx| {
                        this.open_proposal_review(&proposal_id, window, cx);
                    }),
                ));
            }
        }
        ProposalActionKind::Handoff {
            proposal_id,
            proposal_hash,
            policy_epoch,
            is_handoff,
            missing_v3_binding,
            can_approve,
            can_deny,
        } => {
            let short = proposal_id.simple().to_string();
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
            if missing_v3_binding {
                right = right.child(simple_button(
                    format!("ah-upgrade-v3-{short}"),
                    "Re-rehearse (V3)",
                    Btn::Primary,
                    AgentHomeOp::UpgradeLegacyHandoff { proposal_id },
                    can_mutate,
                    cx,
                ));
            } else if can_approve {
                right = right.child(approve(
                    format!("ah-approve-{short}"),
                    VerifiedAgentHomeOp::ApproveHandoff {
                        proposal_id,
                        expected_proposal_hash: proposal_hash,
                        expected_policy_epoch: policy_epoch,
                        title: prop.title.clone(),
                    },
                    cx,
                ));
            }
            if can_deny {
                right = right.child(decline(
                    format!("ah-decline-{short}"),
                    AgentHomeOp::DenyHandoff { proposal_id },
                    cx,
                ));
            }
        }
        ProposalActionKind::SiwaGrant {
            proposal_id,
            proposal_hash,
            policy_epoch,
            agent_name,
            can_approve,
            can_deny,
        } => {
            let short = proposal_id.simple().to_string();
            if can_approve {
                right = right.child(approve(
                    format!("ah-siwa-approve-{short}"),
                    VerifiedAgentHomeOp::ApproveSiwaGrant {
                        proposal_id,
                        expected_proposal_hash: proposal_hash,
                        expected_policy_epoch: policy_epoch,
                        agent_name,
                    },
                    cx,
                ));
            }
            if can_deny {
                right = right.child(decline(
                    format!("ah-siwa-decline-{short}"),
                    AgentHomeOp::DenySiwaGrant { proposal_id },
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
        format!("[{}] {} ({})", prop.domain_title, prop.title, prop.id),
        Some(format!("{} · {sub}", prop.proposed_by).into()),
        right,
        cx,
    )
    .into_any_element()
}

fn job_state_label(job: &JobJournalUiRow) -> &'static str {
    match job.state {
        JobState::Drafted => "Drafted",
        JobState::Rehearsing => "Rehearsing",
        JobState::AwaitingApproval => "Awaiting approval",
        JobState::Queued => "Queued",
        JobState::Running => "Running",
        JobState::StopRequested => "Stopping",
        JobState::Stopped => "Stopped",
        JobState::StopUnconfirmed => "Stop unconfirmed",
        JobState::SuspendedOnSleep => "Suspended on sleep",
        JobState::Reconciling if job.op_id == AGENT_TURN_OP_ID => "Activity unconfirmed",
        JobState::Reconciling => "Needs recovery",
        JobState::Completed => "Completed",
        JobState::PartialCompleted => "Partial (recoverable)",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
    }
}

fn render_context_packs_group(packs: &[ContextPackUiRow], cx: &App) -> impl IntoElement {
    let rows = packs
        .iter()
        .map(|p| {
            kv_sub(
                format!(
                    "{} · {} · v{}",
                    p.title,
                    middle_truncate(&p.id, 18),
                    p.version
                ),
                format!("{} · {}", middle_truncate(&p.sha256, 36), p.scopes_summary),
                human_plural(p.handoff_count, "handoff", "handoffs"),
                cx,
            )
        })
        .collect();
    maybe_group_rows(
        "agent-home-context-packs",
        "No Project Context Packs saved on disk yet.",
        rows,
        cx,
    )
}

fn render_receipts_group(receipts: &[AgentHomeReceiptRow], cx: &App) -> impl IntoElement {
    let rows = receipts
        .iter()
        .map(|r| {
            let badge = pick(r.verified, "Verified", "Invalid signature");
            kv_sub(
                format!("{} · {}", middle_truncate(&r.receipt_id, 16), r.op_id),
                format!("PolicyEpoch {} · {}", r.policy_epoch, badge),
                r.recorded_label.clone(),
                cx,
            )
        })
        .collect();
    maybe_group_rows(
        "agent-home-receipts",
        "No execution receipts recorded yet.",
        rows,
        cx,
    )
}
