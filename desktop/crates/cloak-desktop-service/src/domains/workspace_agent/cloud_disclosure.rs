//! Folder disclosure for cloud agents. Rebuild the exact review after route resolution.
use super::*;
use crate::domains::boundless_sessions::BoundlessRailKind;

impl WorkspaceAgentState {
    /// A replacement spending session needs a fresh review, including in background chats.
    pub(crate) fn dismiss_boundless_reviews(&mut self, rail: BoundlessRailKind) {
        let mut changed = false;
        for thread in &mut self.threads {
            if thread.cloud_inspector.as_ref().is_some_and(|review| {
                review.spend_cap_micros.is_some()
                    && BoundlessRailKind::from_route_id(&review.route_id) == Some(rail)
            }) {
                let thread = Arc::make_mut(thread);
                thread.restore_cloud_draft();
                thread.run_state = AgentRunState::Ready;
                changed = true;
            }
        }
        if changed {
            self.bump_search_revision();
        }
    }

    pub(super) fn cloud_approval_current(&self, t: &ConversationThread, policy_epoch: u64) -> bool {
        let (Some(pending), Some(grant), Some(preview)) = (
            t.pending_cloud_prompt.as_deref(),
            self.project_grant(t),
            t.cloud_inspector.as_ref(),
        ) else {
            return false;
        };
        let route_id = t.effective_route_id();
        let Some(route) = ROUTE_CATALOG.iter().find(|r| r.route_id == route_id) else {
            return false;
        };
        // The prepared route, payload and cap are compared after the unlocked preflight.
        t.mode == ChatMode::Agent
            && !pending.trim().is_empty()
            && !grant.revoked
            && route.is_cloud
            && preview.route_id == route_id
            && preview.approval_binding.as_ref().is_some_and(|b| {
                b.policy_epoch == policy_epoch
                    && b.destination == route.destination_host
                    && chrono::DateTime::parse_from_rfc3339(&b.expires_at_rfc3339)
                        .is_ok_and(|exp| exp.with_timezone(&Utc) >= Utc::now())
            })
    }
}

impl CloudRequestPreview {
    // A lower cap or a changed route gets a new review. A higher live cap
    // never expands a previous approval.
    pub(super) fn for_dispatch(
        plan: &mut runtime::CloudAgentPlan,
        thread: &ConversationThread,
        grant: &ProjectGrant,
        trimmed: &str,
        prior_history_notes: &[String],
        policy_snap: &cloak_core::agent_home::PolicySnapshot,
        review: Option<&Self>,
    ) -> Option<Self> {
        if let Some(cap) = review.and_then(|p| p.spend_cap_micros) {
            plan.per_request_cap = plan.per_request_cap.min(cap);
        }
        let spend_cap = plan.wallet.is_some().then_some(plan.per_request_cap);
        let payer = plan.wallet.as_ref().map(|(address, _)| address);
        let digest = sha256_hex(
            &serde_json::to_vec(&(
                &grant.id,
                grant.generation,
                plan.route.as_str(),
                &plan.model_id,
                &plan.transport,
                plan.sender_bin.is_some(),
                payer,
                trimmed,
                &prior_history_notes,
                &thread.pending_agent_notes,
                spend_cap,
            ))
            .expect("cloud disclosure fields are JSON primitives"),
        );
        let approved = review.is_some_and(|preview| {
            preview.spend_cap_micros == spend_cap
                && preview.model_name == plan.model_id
                && preview.approval_binding.as_ref().is_some_and(|b| {
                    b.max_cost_micro_usd == spend_cap.unwrap_or(0)
                        && b.artifact_or_args_sha256.strip_prefix("sha256:") == Some(&digest)
                })
        });
        if approved {
            return None;
        }
        let route_def = route_by_id(thread.effective_route_id());
        let op_id = short_id("op-cloud", 8);
        let binding = build_workspace_approval_binding(
            "cloak_cloud_folder_disclosure",
            route_def.destination_host,
            &digest,
            spend_cap.unwrap_or(0),
            policy_snap,
        );
        Some(Self {
            operation_id: op_id,
            route_id: thread.effective_route_id().to_owned(),
            provider_name: route_def.display_name.to_owned(),
            destination_host: route_def.destination_host.to_owned(),
            model_name: plan.model_id.clone(),
            transport_label: if plan.tor_proxy.is_some() {
                "Tor"
            } else {
                "Direct HTTPS"
            },
            eligible_categories: vec![
                format!("Selected project text files in '{}'", grant.name),
                if prior_history_notes.is_empty() && thread.pending_agent_notes.is_empty() {
                    "Your message".into()
                } else {
                    "Your message and recent context from this chat".into()
                },
            ],
            excluded_categories: vec![
                "On-device AI Profile & local memory".into(),
                "Secret files (.env*, *.pem, *.key, SSH keys)".into(),
                "Other conversations & unrelated attachments".into(),
            ],
            spend_cap_micros: spend_cap,
            approval_binding: Some(binding),
        })
    }
}

impl DesktopService {
    /// Explicit owner decision on pre-flight Cloud Folder Disclosure (`PRD §4.2, §7.3`).
    pub fn workspace_resolve_cloud_disclosure(
        &self,
        approve: bool,
        exclude_folder: bool,
    ) -> Result<WorkspaceAgentSnapshot, ServiceError> {
        let (id, run_gen) = self.active_run_identity()?;
        self.workspace_resolve_cloud_disclosure_for(&id, run_gen, approve, exclude_folder)
    }

    fn active_run_identity(&self) -> Result<(String, u64), ServiceError> {
        let g = self.lock_inner();
        let t = g
            .workspace_agent
            .active_thread()
            .ok_or_else(|| ServiceError::NotFound("active thread".into()))?;
        Ok((t.id.clone(), t.active_run_generation))
    }

    pub fn workspace_resolve_cloud_disclosure_for(
        &self,
        thread_id: &str,
        run_gen: u64,
        approve: bool,
        exclude_folder: bool,
    ) -> Result<WorkspaceAgentSnapshot, ServiceError> {
        let (prompt, generation, saved_turn) = {
            let mut g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::Locked(
                    "Unlock Cloak before resolving cloud folder disclosure.".into(),
                ));
            }
            let active_id = thread_id.to_owned();
            let current = g.workspace_agent.require_thread(thread_id)?;
            if current.active_run_generation != run_gen
                || !matches!(current.run_state, AgentRunState::AwaitingApproval { .. })
                || current.pending_cloud_prompt.is_none()
            {
                return Err(ServiceError::ExecutionBlocked(
                    "This review is no longer active.".into(),
                ));
            }
            if !approve {
                if let Some(t) = g.workspace_agent.thread_mut_by_id(thread_id)
                    && t.restore_cloud_draft()
                {
                    if exclude_folder {
                        t.project_grant_id = None;
                        t.mode = ChatMode::Ask;
                    }
                    t.last_submission_rejected = None;
                    t.run_state = AgentRunState::Ready;
                    t.log_event(
                        "disclosure",
                        if exclude_folder {
                            "Folder excluded from cloud request; switched to Ask without sending folder files."
                        } else {
                            "Cloud folder disclosure declined. Nothing was sent."
                        },
                    );
                }
                return Ok(finish_ws_update(&mut g, Some(active_id)));
            }
            let t = g.workspace_agent.require_thread(thread_id)?;
            let prompt = t
                .pending_cloud_prompt
                .clone()
                .ok_or_else(|| ServiceError::NotFound("pending review".into()))?;
            (prompt, t.thread_generation, t.pending_cloud_turn.clone())
        };
        if let Some(turn) = saved_turn {
            return self.resume_saved_cloud_turn(&turn, &prompt, (generation, run_gen));
        }
        self.execute_turn_internal(thread_id, &prompt, Some((generation, run_gen)), None)
            .map(TurnSubmissionOutcome::into_snapshot)
    }
}
