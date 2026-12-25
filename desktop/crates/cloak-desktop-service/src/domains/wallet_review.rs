//! Wallet proposal admission, mutation, exact-effect `ApprovalBindingV3` review,
//! 7-step durable dispatch protocol, hold accounting, and crash reconciliation.

#[cfg(feature = "pack-private-crypto")]
pub(crate) mod confined_worker;
pub mod custody_bridge;
#[cfg(feature = "pack-private-crypto")]
pub mod starfish_prover;
#[cfg(feature = "pack-private-crypto")]
mod starfish_vault;
#[cfg(feature = "pack-private-crypto")]
pub mod starfish_wallet;

use chrono::{Duration, Utc};
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use cloak_core::security_profile::SecurityProfile;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use wallet_clear_sign_core::{
    AssetAmount, CallerStatusProjection, DecisionKind, DecisionRequest, ExecutionMode, HoldKind,
    InboxProposalRef, OperationSnapshot, OwnerChoice, OwnerReviewProjection, Position,
    PositionHold, RailKind, RecoveryAction, RedactionClass, ReviewPlanV1, ReviewSemantics,
    TxObservation, TxStatus, U256, decision_signing_payload, diff_review_plans,
    project_for_accessibility, project_for_caller, project_for_inbox, project_for_owner,
    types::UNCERTAIN_DISPATCH_MESSAGE,
};

use crate::domains::types::{
    DispatchFaultInjector, HostInterruptionPoint, LifecycleEvent, PresenceEvidence, ServiceError,
    ServiceEvent, ServiceEventKind,
};
#[cfg(any(test, feature = "fixture-pilot"))]
use crate::fake_worker::WorkerError;
use crate::ledger::{
    AttemptRecord, AuthorizeAttemptCommit, AuthorizeCommitOutcome, HeldPositionBinding,
    HoldEffectRole, IdempotencyLookup, ProposalRecord,
};
use crate::service::{
    DesktopService, ServiceInner, broadcast_event, build_policy_snapshot, wire_to_profile,
};

use self::custody_bridge::LiveAttemptDispatchResult;

fn blocked(msg: impl Into<String>) -> ServiceError {
    ServiceError::ExecutionBlocked(msg.into())
}
fn worker_err(msg: impl Into<String>) -> ServiceError {
    ServiceError::Worker(msg.into())
}
fn inconsistent(msg: impl Into<String>) -> ServiceError {
    ServiceError::AccountingInconsistency(msg.into())
}
fn stale_err(expected_rev: u64, got_rev: u64, expected_gen: u64, got_gen: u64) -> ServiceError {
    ServiceError::StaleRevisionOrGeneration {
        expected_rev,
        got_rev,
        expected_gen,
        got_gen,
    }
}
fn is_zcash_plan(plan: &ReviewPlanV1) -> bool {
    plan.chain_context.rail_kind == RailKind::ZcashShielded
        || plan.operation_kind.starts_with("zcash.")
}
fn is_pool_plan(plan: &ReviewPlanV1) -> bool {
    plan.chain_context.rail_kind == RailKind::PrivacyPools
        || plan.operation_kind.starts_with("ppv2.")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CustodyRoute {
    Live,
    #[cfg(any(test, feature = "fixture-pilot"))]
    Fixture,
}

impl DispatchFaultInjector {
    fn interrupt_at(&self, point: HostInterruptionPoint) -> Result<(), ServiceError> {
        if self.host_interrupt == Some(point) {
            return Err(ServiceError::InjectedHostInterruption(point));
        }
        Ok(())
    }
}

impl ServiceInner {
    pub(super) fn require_wallet_unlocked(&self) -> Result<(), ServiceError> {
        if !self.is_private_unlocked() {
            let reason = self
                .meta
                .lock_reason
                .clone()
                .unwrap_or_else(|| "Unlock Private to continue.".into());
            return Err(ServiceError::Locked(reason));
        }
        Ok(())
    }

    pub(super) fn require_custody_network(&self) -> Result<(), ServiceError> {
        if self.meta.offline_session_enforced
            || wire_to_profile(&self.meta.security_profile) == SecurityProfile::LocalOnly
        {
            return Err(blocked(
                "Custody dispatch blocked in Local only or Offline Session.",
            ));
        }
        Ok(())
    }

    pub(super) fn is_presence_authorized(
        &mut self,
        owner_principal_id: Uuid,
        device_id: &str,
        presence: &PresenceEvidence,
        consume: bool,
    ) -> bool {
        let valid = presence.is_authorized_for(
            owner_principal_id,
            device_id,
            self.meta.service_generation,
            self.presence_lock_epoch,
            self.fixture_mode,
        );
        valid
            && (presence.simulated
                || if consume {
                    self.pending_presence_nonces.remove(&presence.nonce)
                } else {
                    self.pending_presence_nonces.contains(&presence.nonce)
                })
    }

    fn persist_attempt_with_positions(
        &mut self,
        att: &mut AttemptRecord,
        positions: &[Position],
        audit_kind: &str,
        audit_msg: &str,
    ) -> Result<u64, ServiceError> {
        att.updated_at = Utc::now().to_rfc3339();
        let ev = self
            .ledger
            .upsert_attempt_and_positions(att, positions, None, audit_kind, audit_msg)?;
        if !positions.is_empty()
            && let Ok(live_meta) = self.ledger.load_meta()
        {
            self.meta.accounting_revision = live_meta.accounting_revision;
        }
        Ok(ev.sequence)
    }

    fn record_attempt_stage(
        &mut self,
        attempt_id: &str,
        stage: &str,
        audit_kind: &str,
        audit_msg: &str,
        edit: impl FnOnce(&mut AttemptRecord),
    ) -> Result<AttemptRecord, ServiceError> {
        let mut att = self.wallet_attempt(attempt_id)?;
        att.stage = stage.into();
        edit(&mut att);
        self.persist_attempt_with_positions(&mut att, &[], audit_kind, audit_msg)?;
        Ok(att)
    }

    fn evaluate_posture(
        &self,
        rail: private_funds_policy::PrivateFundsRailId,
        monerium_is_production: bool,
        monerium_prod_opted_in: bool,
        is_consequential_write: bool,
    ) -> private_funds_policy::PrivateFundsPostureDecision {
        let monerium_prefer_tor = if rail == private_funds_policy::PrivateFundsRailId::Monerium {
            let dir = self
                .db_path
                .parent()
                .unwrap_or(&self.workspace_agent.workspace_root);
            cloak_core::monerium::load_monerium_config_read_only(dir).map_or(true, |c| c.use_tor)
        } else {
            true
        };
        private_funds_policy::evaluate_private_funds_posture_with_monerium_tor(
            &private_funds_policy::PostureEvalInput {
                rail,
                profile: wire_to_profile(&self.meta.security_profile),
                offline_enforced: self.meta.offline_session_enforced,
                private_funds_tor_available: self.meta.tor_available,
                locked: !self.is_private_unlocked(),
                lock_reason: self.meta.lock_reason.as_deref(),
                monerium_is_production,
                monerium_prod_opted_in,
                is_consequential_write,
            },
            monerium_prefer_tor,
        )
    }

    fn audit(&mut self, id: &str, rev: u64, kind: &str, msg: &str) {
        let _ = self.ledger.record_audit(id, rev, kind, msg);
    }

    fn wallet_proposal(&self, id: &str) -> Result<ProposalRecord, ServiceError> {
        self.ledger
            .get_proposal(id)?
            .ok_or_else(|| ServiceError::NotFound(id.to_owned()))
    }

    fn wallet_attempt(&self, id: &str) -> Result<AttemptRecord, ServiceError> {
        self.ledger
            .get_attempt(id)?
            .ok_or_else(|| ServiceError::NotFound(id.to_owned()))
    }

    fn notify_wallet(&mut self, seq: u64, kind: ServiceEventKind) {
        let service_generation = self.meta.service_generation;
        broadcast_event(
            self,
            ServiceEvent {
                seq,
                service_generation,
                kind,
            },
        );
    }

    fn notify_operation(&mut self, seq: u64, att: &AttemptRecord) {
        self.notify_wallet(
            seq,
            ServiceEventKind::OperationUpdated {
                proposal_id: att.proposal_id.clone(),
                attempt_id: att.attempt_id.clone(),
                stage: att.stage.clone(),
                announcement: project_for_accessibility(&att.proposal_id, &att.stage).text,
            },
        );
    }
}

fn build_approval_binding(
    operation_kind: &str,
    destination: String,
    artifact_sha256: String,
    max_cost_micro_usd: Option<u64>,
    live_policy: &cloak_core::agent_home::PolicySnapshot,
    challenge_nonce: String,
    approver: (Uuid, String, chrono::DateTime<Utc>),
) -> ApprovalBindingV3 {
    ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: operation_kind.to_owned(),
        stage: ApprovalStage::from_op_id(operation_kind),
        destination,
        artifact_or_args_sha256: artifact_sha256,
        max_cost_micro_usd: max_cost_micro_usd.unwrap_or(0),
        currency: if max_cost_micro_usd.is_some() {
            "USD"
        } else {
            "UNVALUED"
        }
        .into(),
        expires_at_rfc3339: (approver.2 + Duration::minutes(5)).to_rfc3339(),
        policy_epoch: live_policy.policy_epoch,
        posture_hash: live_policy.posture_hash.clone(),
        challenge_nonce,
        approving_principal_id: approver.0,
        approving_device_id: approver.1,
    }
}

fn proposal_challenge_nonce(plan: &ReviewPlanV1) -> String {
    format!("chal-{}-r{}", plan.proposal_id, plan.revision)
}

fn risk_ack_id(code: wallet_clear_sign_core::RiskCode) -> String {
    format!("risk_{code:?}")
}

fn inbox_item(rec: &ProposalRecord) -> InboxProposalRef {
    project_for_inbox(&rec.plan, &rec.review_state, &rec.updated_at)
}

fn pending_observations(refs: &[String], status: TxStatus, message: &str) -> Vec<TxObservation> {
    refs.iter()
        .map(|r| TxObservation {
            tx_ref: r.clone(),
            status,
            status_message: message.to_owned(),
            block_ref: None,
            fee_charged: None,
            principal_settled: false,
            receipt_verified: false,
        })
        .collect()
}

pub(crate) fn is_regular_non_symlink(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file() && m.len() > 0)
}

pub(crate) fn load_or_create_sealed_32b_hex(
    data_dir: &std::path::Path,
    database: &std::path::Path,
    rel_path: &str,
    aad: &[u8],
    label: &str,
) -> Result<String, ServiceError> {
    use cloak_core::storage::{
        SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present,
        reject_symlink_path, set_owner_only_file_permissions,
    };
    use rand::RngCore;
    use std::io::Write;

    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let store = SecretStore::new(data_dir);
    if let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, label)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read {label}: {e}")))?
    {
        let mut plain = store.unprotect(&sealed, aad).map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Could not unseal {label}: {e}"))
        })?;
        if plain.len() != 32 {
            plain.fill(0);
            return Err(ServiceError::Worker(format!(
                "Sealed {label} has invalid length."
            )));
        }
        let hex_key = hex::encode(&plain);
        plain.fill(0);
        return Ok(hex_key);
    }
    if database.try_exists().map_err(|e| {
        ServiceError::ExecutionBlocked(format!("Could not check the wallet database: {e}"))
    })? {
        return Err(ServiceError::ExecutionBlocked(format!(
            "This wallet needs its original {label}. Restore it from a backup."
        )));
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let sealed = store.protect(&raw, aad);
    let hex_key = hex::encode(raw);
    raw.fill(0);
    let sealed = sealed
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal {label}: {e}")))?;
    // Two windows can start setup together. Never replace the key already used by one.
    let dir = path.parent().unwrap_or(data_dir);
    let persist = || -> std::io::Result<()> {
        make_owner_only_dir(dir)?;
        let mut key = tempfile::NamedTempFile::new_in(dir)?;
        set_owner_only_file_permissions(key.path())?;
        key.write_all(&sealed)?;
        key.as_file().sync_all()?;
        key.persist_noclobber(&path)?;
        Ok(())
    };
    persist()
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not persist {label}: {e}")))?;
    Ok(hex_key)
}

impl DesktopService {
    pub(crate) fn verify_wallet_owner(&self, generation: u64, reason: &str) -> Result<(), String> {
        {
            let g = self.wallet_lock();
            if g.meta.locked || g.meta.service_generation != generation {
                return Err("Unlock Cloak and try again.".into());
            }
            if g.fixture_mode || g.has_external_readonly_host() {
                return Err("Wallet changes require a writable profile.".into());
            }
        }
        let proof = self
            .request_owner_presence(reason, generation)
            .map_err(|_| "Verification cancelled.")?;
        let mut g = self.wallet_lock();
        if g.meta.locked
            || !g.is_presence_authorized(self.owner_principal_id, &self.device_id, &proof, true)
        {
            return Err("Verification expired. Try again.".into());
        }
        Ok(())
    }

    fn wallet_lock(&self) -> std::sync::MutexGuard<'_, ServiceInner> {
        self.inner.lock().expect("service lock")
    }

    pub(crate) fn wallet_posture_meta(&self) -> (bool, SecurityProfile, bool, u64, u64) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (
            !g.is_private_unlocked(),
            wire_to_profile(&g.meta.security_profile),
            g.meta.offline_session_enforced,
            g.meta.service_generation,
            g.meta.policy_epoch,
        )
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(crate) fn verify_owner_presence(
        &self,
        presence: &PresenceEvidence,
        msg: &str,
    ) -> Result<crate::domains::agent_home::AgentHomePosture, ServiceError> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.require_wallet_unlocked()?;
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            return Err(ServiceError::PresenceFailed(msg.into()));
        }
        Ok(crate::domains::agent_home::live_posture_from_meta(&g.meta))
    }

    /// Step 1: Admit and prepare proposal with strict idempotency key checking.
    pub fn admit_proposal(
        &self,
        caller_id: &str,
        idempotency_key: &str,
        plan: ReviewPlanV1,
        request_id: &str,
    ) -> Result<InboxProposalRef, ServiceError> {
        let plan_digest = plan.canonical_digest_sha256()?;
        let mut g = self.wallet_lock();
        if let Some(id) =
            match g
                .ledger
                .lookup_idempotency(caller_id, idempotency_key, &plan_digest)?
            {
                IdempotencyLookup::ExactMatch { proposal_id, .. } => Some(proposal_id),
                IdempotencyLookup::Conflict {
                    existing_proposal_id,
                } => {
                    return Err(ServiceError::IdempotencyConflict(existing_proposal_id));
                }
                IdempotencyLookup::Fresh => None,
            }
        {
            return Ok(inbox_item(&g.wallet_proposal(&id)?));
        }

        let rec = ProposalRecord {
            proposal_id: plan.proposal_id.clone(),
            request_id: request_id.to_owned(),
            caller_id: caller_id.to_owned(),
            revision: plan.revision,
            service_generation: plan.service_generation,
            review_state: "awaiting_review".into(),
            challenge_nonce: proposal_challenge_nonce(&plan),
            plan,
            plan_digest: plan_digest.clone(),
            prev_plan: None,
            decision_winner: None,
            decision_choice: None,
            decision_acks: BTreeSet::new(),
            decision_binding_json: None,
            decision_signing_sha256: None,
            grant_revoked: false,
            updated_at: Utc::now().to_rfc3339(),
        };
        let ev = g.ledger.commit_admit_proposal(
            caller_id,
            idempotency_key,
            &plan_digest,
            &rec,
            &format!(
                "Admitted proposal {} rev {}.",
                rec.proposal_id, rec.revision
            ),
        )?;
        let inbox = inbox_item(&rec);
        g.notify_wallet(
            ev.sequence,
            ServiceEventKind::InboxUpdated {
                item: inbox.clone(),
            },
        );
        Ok(inbox)
    }

    pub fn mutate_proposal(
        &self,
        proposal_id: &str,
        mut updated_plan: ReviewPlanV1,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let _gate = self.dispatch_invalidation_gate.lock().expect("gate");
        let mut g = self.wallet_lock();
        updated_plan.service_generation = g.meta.service_generation;
        let new_digest = updated_plan.canonical_digest_sha256()?;
        let new_challenge = proposal_challenge_nonce(&updated_plan);
        let (rec, ev) = g.ledger.commit_mutate_proposal(
            proposal_id,
            &updated_plan,
            &new_digest,
            &new_challenge,
        )?;
        let a11y = project_for_accessibility(&rec.proposal_id, "mutated_review_required");
        g.notify_wallet(
            ev.sequence,
            ServiceEventKind::ProposalMutated {
                proposal_id: rec.proposal_id.clone(),
                new_revision: rec.revision,
                announcement: a11y.text,
            },
        );
        build_owner_projection_locked(&g, &rec)
    }

    pub fn open_owner_review(
        &self,
        proposal_id: &str,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let g = self.wallet_lock();
        g.require_wallet_unlocked()?;
        build_owner_projection_locked(&g, &g.wallet_proposal(proposal_id)?)
    }

    pub fn get_caller_status(
        &self,
        requesting_caller_id: &str,
        proposal_id: &str,
    ) -> Result<Option<CallerStatusProjection>, ServiceError> {
        let g = self.wallet_lock();
        let Some(rec) = g.ledger.get_proposal(proposal_id)? else {
            return Ok(None);
        };
        let op = build_operation_snapshot_locked(&g, &rec)?;
        Ok(project_for_caller(
            requesting_caller_id,
            &rec.plan,
            &rec.request_id,
            op.as_ref(),
        ))
    }

    pub fn ensure_custody_ready(&self) -> Result<(), ServiceError> {
        self.ensure_custody_ready_for_rail(RailKind::Evm)
    }

    fn ensure_custody_ready_for_rail(&self, rail: RailKind) -> Result<(), ServiceError> {
        {
            let g = self.wallet_lock();
            if g.fixture_mode {
                return ensure_fixture_custody_ready_locked(&g);
            }
        }
        self.check_production_custody_ready_for_rail(rail)
    }

    pub fn submit_owner_decision(
        &self,
        req: &DecisionRequest,
        winner_window_id: &str,
        presence: &PresenceEvidence,
        faults: &DispatchFaultInjector,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let (rec, live_policy, meta_snap, positions_snap, fixture_mode, presence_valid) = {
            let mut g = self.wallet_lock();
            g.require_wallet_unlocked()?;
            let rec = g.wallet_proposal(&req.proposal_id)?;
            if rec.revision != req.expected_revision
                || g.meta.service_generation != req.expected_generation
            {
                let live_gen = g.meta.service_generation;
                g.audit(
                    &req.proposal_id,
                    req.expected_revision,
                    "stale_callback_ignored",
                    &format!(
                        "Ignored stale decision for {} rev {} gen {} (live rev {} gen {}).",
                        req.proposal_id,
                        req.expected_revision,
                        req.expected_generation,
                        rec.revision,
                        live_gen
                    ),
                );
                return Err(stale_err(
                    rec.revision,
                    req.expected_revision,
                    live_gen,
                    req.expected_generation,
                ));
            }
            if rec.grant_revoked {
                g.audit(
                    &rec.proposal_id,
                    rec.revision,
                    "decision_rejected_grant_revoked",
                    "Rejected decision because caller grant was revoked.",
                );
                return Err(ServiceError::GrantRevoked);
            }
            if rec.plan_digest != req.plan_digest_sha256 {
                return Err(ServiceError::PlanDigestMismatch);
            }
            if rec.challenge_nonce != req.challenge_nonce {
                return Err(ServiceError::ChallengeMismatch);
            }
            if rec.decision_winner.is_some() || rec.review_state != "awaiting_review" {
                return Err(ServiceError::DecisionAlreadyRecorded);
            }
            let (policy, positions) = (build_policy_snapshot(&g.meta)?, g.ledger.list_positions()?);
            let valid =
                g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, false);
            (
                rec,
                policy,
                g.meta.clone(),
                positions,
                g.fixture_mode,
                valid,
            )
        };

        if req.choice == OwnerChoice::Decline {
            let mut g = self.wallet_lock();
            let ev = g
                .ledger
                .commit_decline_cas(&rec.proposal_id, rec.revision, winner_window_id)?
                .ok_or(ServiceError::DecisionAlreadyRecorded)?;
            let updated = g.wallet_proposal(&rec.proposal_id)?;
            g.notify_wallet(
                ev.sequence,
                ServiceEventKind::InboxUpdated {
                    item: inbox_item(&updated),
                },
            );
            return build_owner_projection_locked(&g, &updated);
        }

        if rec.plan.execution_mode == ExecutionMode::PreviewOnly {
            return Err(blocked("Preview-only proposal has no execution path."));
        }
        let cap = rec
            .plan
            .chain_context
            .capability_for(&rec.plan.operation_kind);
        if !cap.supported {
            return Err(blocked(
                cap.reason.unwrap_or_else(|| "Unsupported operation".into()),
            ));
        }
        let missing: Vec<String> = rec
            .plan
            .required_ack_ids()
            .difference(&req.acknowledged_risk_ids)
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(ServiceError::MissingRiskAcknowledgments(missing));
        }
        if !presence_valid {
            self.wallet_lock().audit(
                &rec.proposal_id,
                rec.revision,
                "stale_or_failed_presence",
                "Owner presence did not match active generation, was already used, or was cancelled.",
            );
            return Err(ServiceError::PresenceFailed(
                presence
                    .reason
                    .clone()
                    .unwrap_or_else(|| "stale, replayed, or denied presence".into()),
            ));
        }
        faults.interrupt_at(HostInterruptionPoint::BeforeHostDecisionCommit)?;
        if !fixture_mode {
            let pools = is_pool_plan(&rec.plan);
            if pools
                || (matches!(rec.plan.semantics, ReviewSemantics::PrivateMultiTx { .. })
                    && !is_zcash_plan(&rec.plan))
            {
                return Err(blocked(if pools {
                    "Review a wallet-prepared Privacy Pools plan before sending."
                } else {
                    "A wallet-prepared quote is required for this private send."
                }));
            }
        }
        self.ensure_custody_ready_for_rail(rec.plan.chain_context.rail_kind)?;

        let (now, cost) = (
            Utc::now(),
            estimate_plan_micro_usd(&rec.plan, &positions_snap),
        );
        let binding = build_approval_binding(
            &rec.plan.operation_kind,
            rec.plan.chain_context.caip2.clone(),
            rec.plan_digest.clone(),
            cost.map(|(_, max)| max),
            &live_policy,
            req.challenge_nonce.clone(),
            (presence.owner_principal_id, presence.device_id.clone(), now),
        );
        fn reval_err(e: impl std::fmt::Display) -> ServiceError {
            ServiceError::ApprovalRevalidation(e.to_string())
        }
        verify_approval_binding_for_execution(
            &binding,
            &ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: &rec.plan.operation_kind,
                expected_stage: binding.stage,
                expected_destination: &rec.plan.chain_context.caip2,
                live_artifact_or_args_sha256: &rec.plan_digest,
                actual_cost_micro_usd: cost.map_or(0, |(actual, _)| actual),
                expected_currency: &binding.currency,
                now,
            },
        )
        .map_err(reval_err)?;

        let binding_jcs = String::from_utf8(binding.canonical_jcs_bytes().map_err(reval_err)?)
            .map_err(reval_err)?;
        let (_, decision_sig_sha256) =
            decision_signing_payload(&binding_jcs, DecisionKind::Approved);
        let attempt_id = format!(
            "att-{}-r{}-{}",
            rec.proposal_id,
            rec.revision,
            Uuid::new_v4().simple()
        );
        let nonce_account = plan_fee_payer_account(&rec.plan);

        let attempt = {
            let mut g = self.wallet_lock();
            g.require_wallet_unlocked()?;
            if g.meta.service_generation != meta_snap.service_generation {
                return Err(stale_err(
                    rec.revision,
                    req.expected_revision,
                    g.meta.service_generation,
                    meta_snap.service_generation,
                ));
            }
            if g.meta.policy_epoch != meta_snap.policy_epoch {
                return Err(ServiceError::ApprovalRevalidation(
                    "Security policy epoch changed before authorization commit.".into(),
                ));
            }
            if g.fixture_mode {
                ensure_fixture_custody_ready_locked(&g)?;
            } else {
                g.require_custody_network()?;
                if !g.meta.tor_available {
                    return Err(worker_err(
                        "Private Funds Tor circuit is unavailable; refusing clearnet fallback.",
                    ));
                }
            }
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, false)
            {
                return Err(ServiceError::PresenceFailed(
                    "Owner presence expired or was already consumed before commit.".into(),
                ));
            }
            let mut committed = None;
            for _ in 0..4 {
                if let Some(live_rec) = g.ledger.get_proposal(&rec.proposal_id)? {
                    if live_rec.grant_revoked {
                        return Err(ServiceError::GrantRevoked);
                    }
                    if live_rec.revision != rec.revision || live_rec.plan_digest != rec.plan_digest
                    {
                        return Err(ServiceError::PlanDigestMismatch);
                    }
                }
                let live_meta = g.ledger.load_meta()?;
                g.meta.accounting_revision = live_meta.accounting_revision;
                let reserved =
                    reserve_holds_for_plan(&rec.plan, &attempt_id, &g.ledger.list_positions()?)?;
                let nonce = g.ledger.next_nonce_for_account(
                    nonce_account,
                    &rec.plan.chain_context.caip2,
                    1,
                )?;
                let ts = Utc::now().to_rfc3339();
                let attempt = AttemptRecord {
                    attempt_id: attempt_id.clone(),
                    proposal_id: rec.proposal_id.clone(),
                    revision: rec.revision,
                    attempt_index: 1,
                    stage: "authorized".into(),
                    worker_session_gen: g.meta.service_generation,
                    worker_opaque_ref: None,
                    expected_tx_refs: Vec::new(),
                    tx_observations: Vec::new(),
                    reserved_principal: reserved.principal,
                    reserved_fee: reserved.fee,
                    actual_fee: None,
                    held_positions: reserved.held_positions,
                    chain_instance_gen: g.meta.chain_instance_gen.clone(),
                    nonce_allocated: Some(nonce),
                    rpc_caller_disconnected: false,
                    last_error: None,
                    created_at: ts.clone(),
                    updated_at: ts,
                };
                let mut new_meta = g.meta.clone();
                new_meta.accounting_revision = live_meta.accounting_revision.saturating_add(1);
                let commit = AuthorizeAttemptCommit {
                    proposal_id: &rec.proposal_id,
                    expected_revision: rec.revision,
                    expected_accounting_revision: live_meta.accounting_revision,
                    winner_id: winner_window_id,
                    acks: &req.acknowledged_risk_ids,
                    binding_json: &binding_jcs,
                    decision_signing_sha256: &decision_sig_sha256,
                    attempt: &attempt,
                    updated_positions: &reserved.touched_positions,
                    updated_meta: &new_meta,
                };
                match g.ledger.commit_authorize_attempt_cas(&commit)?.0 {
                    AuthorizeCommitOutcome::Committed => {
                        if !presence.simulated {
                            g.pending_presence_nonces.remove(&presence.nonce);
                        }
                        g.meta = new_meta;
                        committed = Some(attempt);
                        break;
                    }
                    AuthorizeCommitOutcome::DecisionAlreadyRecorded => {
                        return Err(ServiceError::DecisionAlreadyRecorded);
                    }
                    AuthorizeCommitOutcome::AccountingConflict => continue,
                }
            }
            committed.ok_or_else(|| {
                inconsistent(
                    "Concurrent accounting updates prevented atomic reservation; please retry.",
                )
            })?
        };

        faults.interrupt_at(HostInterruptionPoint::AfterHostDecisionCommitBeforeWorkerPrep)?;
        self.execute_attempt_from_authorized(&attempt.attempt_id, faults)
    }

    fn execute_attempt_from_authorized(
        &self,
        attempt_id: &str,
        faults: &DispatchFaultInjector,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        if self.wallet_lock().fixture_mode {
            #[cfg(any(test, feature = "fixture-pilot"))]
            return self.execute_attempt_via_fixture_worker(attempt_id, faults);
            #[cfg(not(any(test, feature = "fixture-pilot")))]
            return Err(ServiceError::FixtureDisabled);
        }
        self.execute_attempt_via_live_custody(attempt_id, faults)
    }

    fn maybe_disconnect_after_claim(&self, faults: &DispatchFaultInjector, proposal_id: &str) {
        if faults.disconnect_rpc_after_claim {
            let _ = self.handle_lifecycle_event(LifecycleEvent::RpcCallerDisconnected {
                proposal_id: proposal_id.to_owned(),
            });
        }
    }

    fn fail_attempt_stage(
        &self,
        attempt_id: &str,
        stage: &str,
        last_error: &str,
        audit_kind: &str,
        audit_msg: &str,
        worker_err: &str,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        self.wallet_lock().record_attempt_stage(
            attempt_id,
            stage,
            audit_kind,
            audit_msg,
            |att| {
                att.last_error = Some(last_error.to_owned());
            },
        )?;
        Err(ServiceError::Worker(worker_err.to_owned()))
    }

    fn claim_dispatch(
        &self,
        attempt_id: &str,
        proposal_id: &str,
        route: CustodyRoute,
        faults: &DispatchFaultInjector,
    ) -> Result<AttemptRecord, ServiceError> {
        if faults.disconnect_rpc_before_claim {
            let _ = self.handle_lifecycle_event(LifecycleEvent::RpcCallerDisconnected {
                proposal_id: proposal_id.to_owned(),
            });
            return Err(ServiceError::CallerDisconnectedBeforeDispatch);
        }
        faults.interrupt_at(HostInterruptionPoint::BeforeDispatchClaimCommit)?;

        let claimed_att = {
            let _gate = self.dispatch_invalidation_gate.lock().expect("gate");
            let mut g = self.wallet_lock();
            g.require_wallet_unlocked()?;
            if route == CustodyRoute::Live {
                g.require_custody_network()?;
            }
            let live_rec = g.wallet_proposal(proposal_id)?;
            let att = g.wallet_attempt(attempt_id)?;
            if live_rec.grant_revoked
                || att.rpc_caller_disconnected
                || att.stage == "cancelled_before_dispatch"
            {
                return Err(ServiceError::CallerDisconnectedBeforeDispatch);
            }
            if att.worker_session_gen != g.meta.service_generation {
                return Err(stale_err(
                    live_rec.revision,
                    att.revision,
                    g.meta.service_generation,
                    att.worker_session_gen,
                ));
            }
            if !g.meta.tor_available {
                return Err(worker_err(if route == CustodyRoute::Live {
                    "Private Funds Tor route unavailable; dispatch paused without clearnet fallback."
                } else {
                    "Tor route unavailable; dispatch claim paused without changing route."
                }));
            }
            if route != CustodyRoute::Live && att.worker_opaque_ref.is_none() {
                return Err(worker_err(
                    "Missing durable worker preparation proof before dispatch claim.",
                ));
            }
            let action = if route == CustodyRoute::Live {
                "Claimed live custody dispatch"
            } else {
                "Claimed dispatch"
            };
            g.record_attempt_stage(
                attempt_id,
                "dispatch_claimed",
                "dispatch_claimed",
                &format!("{action} for attempt {attempt_id}."),
                |_| {},
            )?
        };

        faults.interrupt_at(HostInterruptionPoint::AfterDispatchClaimBeforeWorkerSend)?;
        Ok(claimed_att)
    }

    fn execute_attempt_via_live_custody(
        &self,
        attempt_id: &str,
        faults: &DispatchFaultInjector,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let (attempt, rec) = {
            let g = self.wallet_lock();
            let att = g.wallet_attempt(attempt_id)?;
            let rec = g.wallet_proposal(&att.proposal_id)?;
            (att, rec)
        };
        faults.interrupt_at(HostInterruptionPoint::AfterWorkerPrepBeforeHostRecord)?;
        self.wallet_lock().record_attempt_stage(
            attempt_id,
            "prepared_in_custody",
            "worker_prepared",
            &format!("Prepared live custody dispatch for attempt {attempt_id}."),
            |att| att.worker_opaque_ref = Some(format!("custody-sidecar-{attempt_id}")),
        )?;

        let claimed_att =
            self.claim_dispatch(attempt_id, &attempt.proposal_id, CustodyRoute::Live, faults)?;
        let dispatch_res = self.dispatch_attempt_to_live_custody(&claimed_att, &rec);
        self.maybe_disconnect_after_claim(faults, &attempt.proposal_id);

        match dispatch_res {
            LiveAttemptDispatchResult::Observations {
                observations,
                chain_instance,
            } => self.apply_observations_and_reconcile(attempt_id, observations, chain_instance),
            LiveAttemptDispatchResult::FailedPreBroadcast(reason) => {
                self.record_attempt_failed_pre_broadcast(attempt_id, &reason)
            }
            LiveAttemptDispatchResult::OutcomeUnknown(reason) => {
                self.record_attempt_outcome_unknown(attempt_id, &reason, CustodyRoute::Live)
            }
            LiveAttemptDispatchResult::TorUnavailable(reason) => self.fail_attempt_stage(
                attempt_id,
                "blocked_tor_unavailable",
                &reason,
                "tor_unavailable",
                "Live custody dispatch blocked because Private Funds Tor is unavailable.",
                &reason,
            ),
        }
    }

    fn record_attempt_failed_pre_broadcast(
        &self,
        attempt_id: &str,
        reason: &str,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let mut g = self.wallet_lock();
        let mut att = g.wallet_attempt(attempt_id)?;
        let rec = g.wallet_proposal(&att.proposal_id)?;
        let mut positions = g.ledger.list_positions()?;
        ensure_held_bindings_populated(&mut att, &rec.plan);
        for binding in &att.held_positions {
            let _ = release_hold_exact(&mut positions, binding);
        }
        att.last_error = Some(reason.to_owned());
        att.stage = "failed".into();
        let seq = g.persist_attempt_with_positions(
            &mut att,
            &positions,
            "attempt_failed",
            &format!("Custody sidecar failed attempt {attempt_id} before broadcast."),
        )?;
        g.notify_operation(seq, &att);
        build_owner_projection_locked(&g, &rec)
    }

    fn record_attempt_outcome_unknown(
        &self,
        attempt_id: &str,
        reason: &str,
        route: CustodyRoute,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let mut g = self.wallet_lock();
        let mut att = g.wallet_attempt(attempt_id)?;
        att.last_error = Some(reason.to_owned());
        if route == CustodyRoute::Live
            && let Some(tx_hash) = custody_bridge::extract_tx_hash_from_text(reason)
            && !att
                .expected_tx_refs
                .iter()
                .any(|r| r.eq_ignore_ascii_case(&tx_hash))
        {
            att.expected_tx_refs.push(tx_hash);
        }
        if route != CustodyRoute::Live || att.tx_observations.is_empty() {
            att.tx_observations =
                pending_observations(&att.expected_tx_refs, TxStatus::OutcomeUnknown, reason);
        }
        let mut positions = g.ledger.list_positions()?;
        for h in positions
            .iter_mut()
            .flat_map(|p| &mut p.holds)
            .filter(|h| h.operation_id == att.attempt_id)
        {
            h.kind = HoldKind::UnknownOutcome;
        }
        let action = if route == CustodyRoute::Live {
            "Custody sidecar outcome unknown"
        } else {
            "Dispatch reply lost"
        };
        att.stage = "outcome_unknown".into();
        let seq = g.persist_attempt_with_positions(
            &mut att,
            &positions,
            "dispatch_outcome_unknown",
            &format!("{action} for {attempt_id}; holds retained for reconciliation."),
        )?;
        if route == CustodyRoute::Live {
            g.notify_operation(seq, &att);
        }
        build_owner_projection_locked(&g, &g.wallet_proposal(&att.proposal_id)?)
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn execute_attempt_via_fixture_worker(
        &self,
        attempt_id: &str,
        faults: &DispatchFaultInjector,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let no_worker = || blocked("Production custody sidecar is not attached.");
        let (attempt, prep_ack) = {
            let mut g = self.wallet_lock();
            let att = g.wallet_attempt(attempt_id)?;
            let rec = g.wallet_proposal(&att.proposal_id)?;
            let tx_count = planned_tx_count(&rec.plan);
            let worker = g.worker.as_mut().ok_or_else(no_worker)?;
            let ack = match worker.prepare_in_custody(
                &att.attempt_id,
                att.worker_session_gen,
                &rec.plan_digest,
                &att.chain_instance_gen,
                tx_count,
                &faults.worker_prep,
            ) {
                Ok(ack) => ack,
                Err(WorkerError::PrepReplyLost { .. }) => {
                    return Err(worker_err(
                        "Worker persisted preparation, but reply was lost; restart/reconcile will recover by attempt ID.",
                    ));
                }
                Err(e) => return Err(worker_err(e.to_string())),
            };
            (att, ack)
        };
        faults.interrupt_at(HostInterruptionPoint::AfterWorkerPrepBeforeHostRecord)?;

        self.wallet_lock().record_attempt_stage(
            attempt_id,
            "prepared_in_custody",
            "worker_prepared",
            &format!("Custody worker prepared attempt {attempt_id}."),
            |att| {
                att.worker_opaque_ref = Some(prep_ack.opaque_ref);
                att.expected_tx_refs = prep_ack.expected_tx_refs;
                att.tx_observations = pending_observations(
                    &att.expected_tx_refs,
                    TxStatus::PreparedNotSent,
                    "Prepared in custody; awaiting dispatch claim.",
                );
            },
        )?;

        let claimed = self.claim_dispatch(
            attempt_id,
            &attempt.proposal_id,
            CustodyRoute::Fixture,
            faults,
        )?;
        let dispatch_res = {
            let mut g = self.wallet_lock();
            g.worker.as_mut().ok_or_else(no_worker)?.dispatch_prepared(
                attempt_id,
                claimed.worker_session_gen,
                &faults.worker_dispatch,
            )
        };
        self.maybe_disconnect_after_claim(faults, &attempt.proposal_id);

        match dispatch_res {
            Ok(obs) => self.apply_observations_and_reconcile(attempt_id, obs, None),
            Err(WorkerError::DispatchReplyLost { .. }) => self.record_attempt_outcome_unknown(
                attempt_id,
                UNCERTAIN_DISPATCH_MESSAGE,
                CustodyRoute::Fixture,
            ),
            Err(WorkerError::TorUnavailable) => self.fail_attempt_stage(
                attempt_id,
                "blocked_tor_unavailable",
                "Tor route unavailable; no fallback used.",
                "tor_unavailable",
                "Dispatch blocked because Tor route is unavailable.",
                "Tor route unavailable; dispatch blocked without changing route.",
            ),
            Err(WorkerError::DispatchFailedBeforeSend(msg)) => self.fail_attempt_stage(
                attempt_id,
                "outcome_unknown",
                &msg,
                "dispatch_interrupted",
                &format!("Dispatch interrupted for {attempt_id}: status check required."),
                &msg,
            ),
            Err(e) => Err(ServiceError::Worker(e.to_string())),
        }
    }

    fn apply_observations_and_reconcile(
        &self,
        attempt_id: &str,
        obs: Vec<TxObservation>,
        observed_chain_instance: Option<String>,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let mut g = self.wallet_lock();
        let mut att = g.wallet_attempt(attempt_id)?;
        let mut positions = g.ledger.list_positions()?;
        let rec = g.wallet_proposal(&att.proposal_id)?;
        let plan = &rec.plan;
        ensure_held_bindings_populated(&mut att, plan);

        let chain_instance_changed = observed_chain_instance
            .as_deref()
            .is_some_and(|inst| inst != att.chain_instance_gen);
        if let Some(inst) = observed_chain_instance {
            att.chain_instance_gen = inst;
        }
        let merged = merge_tx_observations(&att.tx_observations, &obs, chain_instance_changed);
        let mut required_refs: BTreeSet<_> = att
            .expected_tx_refs
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| r.to_ascii_lowercase())
            .collect();
        for tx in &merged {
            if required_refs.insert(tx.tx_ref.to_ascii_lowercase()) {
                att.expected_tx_refs.push(tx.tx_ref.clone());
            }
        }
        // Merged receipts are unique by reference. A partial first poll must not
        // redefine how many transactions the reviewed operation requires.
        let all_final = merged.len() == required_refs.len()
            && merged.len() >= planned_tx_count(plan)
            && merged.iter().all(|t| {
                matches!(
                    t.status,
                    TxStatus::Confirmed | TxStatus::Expired | TxStatus::RevertedWithFees
                )
            });
        let has_status = |s| merged.iter().any(|t| t.status == s);
        let new_stage = if has_status(TxStatus::ReorgedMissing) {
            "reorged_missing"
        } else if has_status(TxStatus::OutcomeUnknown) {
            "outcome_unknown"
        } else if !all_final {
            "submitted"
        } else if merged.iter().all(|t| t.status == TxStatus::Confirmed) {
            "confirmed"
        } else if merged.iter().all(|t| t.status == TxStatus::Expired) {
            "expired"
        } else if has_status(TxStatus::RevertedWithFees) && !has_status(TxStatus::Confirmed) {
            "reverted_with_fees"
        } else {
            // A mixed result cannot settle or release the operation's whole principal.
            "outcome_unknown"
        };

        let mut remaining_fees = if matches!(new_stage, "confirmed" | "reverted_with_fees") {
            sum_observed_fees(&merged, plan)?
        } else {
            BTreeMap::new()
        };
        att.actual_fee = remaining_fees.values().next().cloned();
        let mut touched_indices = BTreeSet::new();
        for binding in &mut att.held_positions {
            if chain_instance_changed
                && let Some(idx) =
                    restore_reorged_hold_exact(&mut positions, binding, &att.attempt_id)?
            {
                touched_indices.insert(idx);
            }
            let changed = match (new_stage, binding.role) {
                ("confirmed", HoldEffectRole::Principal) => {
                    let amount = binding.reserved_amount.clone();
                    apply_settled_deduction_exact(&mut positions, binding, &amount)?
                }
                ("confirmed" | "reverted_with_fees", HoldEffectRole::Fee) => {
                    let key = (binding.chain_ref.clone(), binding.asset_id.clone());
                    if let Some(fee) = remaining_fees.get_mut(&key) {
                        let remaining = fee.atomic_u256()?;
                        let share = remaining.min(binding.reserved_amount.atomic_u256()?);
                        let mut amount = fee.clone();
                        amount.atomic_decimal = share.to_dec_string();
                        fee.atomic_decimal = remaining.saturating_sub(share).to_dec_string();
                        apply_settled_deduction_exact(&mut positions, binding, &amount)?
                    } else {
                        mark_hold_unknown_exact(&mut positions, binding)
                    }
                }
                ("expired", _) | ("reverted_with_fees", HoldEffectRole::Principal) => {
                    let restored =
                        restore_reorged_hold_exact(&mut positions, binding, &att.attempt_id)?;
                    release_hold_exact(&mut positions, binding).or(restored)
                }
                ("reorged_missing", _) => {
                    restore_reorged_hold_exact(&mut positions, binding, &att.attempt_id)?
                        .or_else(|| mark_hold_unknown_exact(&mut positions, binding))
                }
                ("outcome_unknown", _) => mark_hold_unknown_exact(&mut positions, binding),
                _ => None,
            };
            if let Some(idx) = changed {
                touched_indices.insert(idx);
            }
        }

        att.tx_observations = merged;
        let touched: Vec<Position> = touched_indices
            .into_iter()
            .filter_map(|i| positions.get(i).cloned())
            .collect();
        att.stage = new_stage.into();
        let seq = g.persist_attempt_with_positions(
            &mut att,
            &touched,
            "attempt_reconciled",
            &format!("Attempt {attempt_id} reconciled to stage {new_stage}."),
        )?;
        g.notify_operation(seq, &att);
        build_owner_projection_locked(&g, &rec)
    }

    /// Startup crash recovery: queries worker by `attempt_id` for every unresolved attempt
    /// without ever creating a duplicate send or dropping unresolved holds.
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn reconcile_on_startup(&self) -> Result<Vec<String>, ServiceError> {
        let attempts = {
            let g = self.wallet_lock();
            if g.worker.is_none() {
                return Ok(Vec::new());
            }
            g.ledger.list_attempts()?
        };
        let mut reconciled = Vec::new();
        for att in attempts {
            if matches!(
                att.stage.as_str(),
                "confirmed"
                    | "reverted_with_fees"
                    | "expired"
                    | "cancelled_before_dispatch"
                    | "failed"
            ) {
                continue;
            }
            let worker_state = {
                let g = self.wallet_lock();
                match g.worker.as_ref() {
                    Some(w) => w
                        .query_by_attempt_id(&att.attempt_id)
                        .map_err(|e| ServiceError::Worker(e.to_string()))?,
                    None => None,
                }
            };
            match worker_state {
                Some(ws) if ws.dispatched => {
                    self.apply_observations_and_reconcile(
                        &att.attempt_id,
                        ws.observations,
                        Some(ws.chain_instance_gen),
                    )?;
                    reconciled.push(att.attempt_id);
                }
                Some(ws) => {
                    self.wallet_lock().record_attempt_stage(
                        &att.attempt_id,
                        "prepared_not_sent_recovered",
                        "startup_recovered_prepared",
                        &format!(
                            "Recovered prepared (unbroadcast) attempt {} without sending.",
                            att.attempt_id
                        ),
                        |cur| {
                            cur.worker_opaque_ref = Some(ws.opaque_ref);
                            cur.expected_tx_refs = ws.expected_tx_refs;
                            cur.tx_observations = ws.observations;
                        },
                    )?;
                    reconciled.push(att.attempt_id);
                }
                None => {
                    let mut g = self.wallet_lock();
                    if g.wallet_attempt(&att.attempt_id)?.stage == "authorized" {
                        g.record_attempt_stage(
                            &att.attempt_id,
                            "authorized_interrupted",
                            "startup_recovered_authorized",
                            &format!("Recovered interrupted attempt {} safely.", att.attempt_id),
                            |cur| {
                                cur.last_error = Some(
                                    "Interrupted before custody worker preparation. No transaction was sent."
                                        .into(),
                                );
                            },
                        )?;
                        reconciled.push(att.attempt_id);
                    }
                }
            }
        }
        Ok(reconciled)
    }

    /// Explicit user-triggered status check ("Check status") on an attempt (also observes reorgs/forks).
    pub fn check_attempt_status(
        &self,
        attempt_id: &str,
    ) -> Result<OwnerReviewProjection, ServiceError> {
        let (is_fixture, att, rec) = {
            let g = self.wallet_lock();
            let att = g.wallet_attempt(attempt_id)?;
            let rec = g.wallet_proposal(&att.proposal_id)?;
            (g.fixture_mode, att, rec)
        };
        if is_fixture {
            #[cfg(any(test, feature = "fixture-pilot"))]
            {
                let obs_opt = {
                    let mut g = self.wallet_lock();
                    let inst = g.meta.chain_instance_gen.clone();
                    match g.worker.as_mut() {
                        Some(w) => w
                            .observe_attempt(attempt_id, &inst)
                            .map_err(|e| ServiceError::Worker(e.to_string()))?,
                        None => None,
                    }
                };
                if let Some((obs, inst)) = obs_opt {
                    return self.apply_observations_and_reconcile(attempt_id, obs, Some(inst));
                }
            }
            return self.open_owner_review(&att.proposal_id);
        }
        if let Some(poll) = self.query_live_attempt_status(&att, &rec.plan)? {
            self.apply_observations_and_reconcile(
                attempt_id,
                poll.observations,
                poll.chain_instance,
            )
        } else {
            self.open_owner_review(&att.proposal_id)
        }
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn worker_broadcast_count(&self) -> u64 {
        self.wallet_lock()
            .worker
            .as_ref()
            .map_or(0, |w| w.broadcast_count())
    }
}

struct ReservedHolds {
    principal: Option<AssetAmount>,
    fee: Option<AssetAmount>,
    held_positions: Vec<HeldPositionBinding>,
    touched_positions: Vec<Position>,
}

fn ensure_fixture_custody_ready_locked(g: &ServiceInner) -> Result<(), ServiceError> {
    #[cfg(any(test, feature = "fixture-pilot"))]
    if g.worker.is_some() {
        return Ok(());
    }
    let _ = g;
    Err(blocked("Fixture custody worker is not attached."))
}

fn planned_tx_count(plan: &ReviewPlanV1) -> usize {
    match &plan.semantics {
        ReviewSemantics::PrivateMultiTx {
            expected_tx_count, ..
        } => (*expected_tx_count).max(1) as usize,
        _ => 1,
    }
}

fn plan_fee_payer_account(plan: &ReviewPlanV1) -> &str {
    if let ReviewSemantics::SafeBatchV141(ref safe) = plan.semantics
        && !safe.fee_payer_account.trim().is_empty()
    {
        return safe.fee_payer_account.trim();
    }
    plan.submitting_account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&plan.account_id)
}

fn principal_account(plan: &ReviewPlanV1) -> &str {
    if let ReviewSemantics::SafeBatchV141(safe) = &plan.semantics
        && !safe.safe_address.trim().is_empty()
    {
        return safe.safe_address.trim();
    }
    &plan.account_id
}

fn fee_position_account(plan: &ReviewPlanV1) -> &str {
    let payer = plan_fee_payer_account(plan);
    if plan.execution_mode == ExecutionMode::SimulatedTestTransfer
        && let ReviewSemantics::EvmTransfer { from_address, .. } = &plan.semantics
        && payer.eq_ignore_ascii_case(from_address.trim())
        && payer.eq_ignore_ascii_case(plan.signer_route.signer_address.trim())
    {
        return &plan.account_id;
    }
    payer
}

fn principal_effects(plan: &ReviewPlanV1) -> impl Iterator<Item = Option<&AssetAmount>> {
    plan.effects
        .iter()
        .filter(|eff| {
            let action = eff.action.to_ascii_lowercase();
            !action.contains("approve") && !action.contains("allowance")
        })
        .map(|eff| eff.amount.as_ref())
}

fn estimate_plan_micro_usd(plan: &ReviewPlanV1, positions: &[Position]) -> Option<(u64, u64)> {
    let (mut principal_total, mut fee_total, mut any_quoted) = (0u128, 0u128, false);
    let value_of = |amt: &AssetAmount| -> Option<u128> {
        let quote = positions
            .iter()
            .find(|p| p.observed.same_asset(amt))
            .and_then(|p| p.valuation.as_ref())
            .filter(|v| v.fresh)?;
        let raw = amt.atomic_u256().ok()?;
        if raw.0[2] != 0 || raw.0[3] != 0 || amt.decimals > 38 {
            return None;
        }
        let atomic = u128::from(raw.0[0]) | (u128::from(raw.0[1]) << 64);
        atomic
            .checked_mul(u128::from(quote.micro_usd_per_unit))?
            .checked_div(10u128.checked_pow(u32::from(amt.decimals))?)
    };
    match &plan.semantics {
        ReviewSemantics::EvmTransfer { amount, .. } => {
            principal_total = principal_total.checked_add(value_of(amount)?)?;
            any_quoted = true;
        }
        ReviewSemantics::PrivateMultiTx { .. } => {
            for amount in principal_effects(plan) {
                let amount = amount?;
                if !amount.atomic_u256().ok()?.is_zero() {
                    principal_total = principal_total.checked_add(value_of(amount)?)?;
                    any_quoted = true;
                }
            }
            if principal_total == 0 {
                return None;
            }
        }
        _ => {}
    }
    for fee in &plan.max_fees {
        fee_total = fee_total.checked_add(value_of(fee)?)?;
        any_quoted = true;
    }
    any_quoted.then(|| {
        Some((
            u64::try_from(principal_total).ok()?,
            u64::try_from(principal_total.checked_add(fee_total)?).ok()?,
        ))
    })?
}

fn reserve_holds_for_plan(
    plan: &ReviewPlanV1,
    attempt_id: &str,
    positions: &[Position],
) -> Result<ReservedHolds, ServiceError> {
    let mut updated = positions.to_vec();
    let mut touched_indices = BTreeSet::new();
    let mut held_positions = Vec::new();
    let acct = principal_account(plan);
    let mut principal_items = Vec::new();
    match &plan.semantics {
        ReviewSemantics::EvmTransfer { amount, .. } => principal_items.push(amount.clone()),
        ReviewSemantics::EvmUnknownCall { value_amount, .. }
            if !value_amount.atomic_u256()?.is_zero() =>
        {
            principal_items.push(value_amount.clone());
        }
        ReviewSemantics::SafeBatchV141(safe)
            if !safe.safe_address.trim().is_empty()
                && !updated.iter().any(|p| p.account_id == acct) =>
        {
            return Err(inconsistent(format!(
                "No position for the Safe account {acct}."
            )));
        }
        ReviewSemantics::SafeBatchV141(_) | ReviewSemantics::PrivateMultiTx { .. } => {
            for amt in principal_effects(plan).flatten() {
                if !amt.atomic_u256()?.is_zero() {
                    principal_items.push(amt.clone());
                }
            }
        }
        ReviewSemantics::EvmUnknownCall { .. } | ReviewSemantics::EvmAllowanceChange { .. } => {}
    }

    let (principal, fee) = (
        principal_items.first().cloned(),
        plan.max_fees.first().cloned(),
    );
    let fee_payer = fee_position_account(plan);
    if fee.is_some() && !updated.iter().any(|p| p.account_id == fee_payer) {
        return Err(inconsistent(format!(
            "No position for the fee payer {fee_payer}."
        )));
    }

    for (role, label, account, amounts) in [
        (
            HoldEffectRole::Principal,
            "principal",
            acct,
            principal_items.as_slice(),
        ),
        (
            HoldEffectRole::Fee,
            "fee",
            fee_payer,
            plan.max_fees.as_slice(),
        ),
    ] {
        for (idx, amount) in amounts.iter().enumerate() {
            let need = amount.atomic_u256()?;
            let insufficient = || ServiceError::InsufficientBalance {
                asset_id: amount.asset_id.clone(),
            };
            let pos_idx = updated
                .iter()
                .position(|p| p.account_id == account && p.observed.same_asset(amount))
                .ok_or_else(insufficient)?;
            let pos = &mut updated[pos_idx];
            if pos.available_spendable()? < need {
                return Err(insufficient());
            }
            let hold_id = if idx == 0 {
                format!("hold-{label}-{attempt_id}")
            } else {
                format!("hold-{label}-{attempt_id}-{idx}")
            };
            pos.upsert_hold(PositionHold {
                hold_id: hold_id.clone(),
                operation_id: attempt_id.to_owned(),
                kind: HoldKind::Reserved,
                amount: amount.clone(),
                reflected_in_observed: false,
            })?;
            touched_indices.insert(pos_idx);
            held_positions.push(HeldPositionBinding {
                hold_id,
                account_id: account.to_owned(),
                chain_ref: amount.chain_ref.clone(),
                asset_id: amount.asset_id.clone(),
                role,
                reserved_amount: amount.clone(),
                settled_amount: None,
            });
        }
    }
    Ok(ReservedHolds {
        principal,
        fee,
        held_positions,
        touched_positions: touched_indices
            .into_iter()
            .map(|i| updated[i].clone())
            .collect(),
    })
}

fn ensure_held_bindings_populated(att: &mut AttemptRecord, plan: &ReviewPlanV1) {
    if !att.held_positions.is_empty() {
        return;
    }
    let candidates = [
        (
            att.reserved_principal.as_ref(),
            "principal",
            principal_account(plan),
            HoldEffectRole::Principal,
            (att.stage == "confirmed")
                .then(|| att.reserved_principal.clone())
                .flatten(),
        ),
        (
            att.reserved_fee.as_ref(),
            "fee",
            fee_position_account(plan),
            HoldEffectRole::Fee,
            matches!(att.stage.as_str(), "confirmed" | "reverted_with_fees")
                .then(|| att.actual_fee.clone())
                .flatten(),
        ),
    ];
    for (amt, label, acct, role, settled) in candidates {
        if let Some(a) = amt {
            att.held_positions.push(HeldPositionBinding {
                hold_id: format!("hold-{label}-{}", att.attempt_id),
                account_id: acct.to_owned(),
                chain_ref: a.chain_ref.clone(),
                asset_id: a.asset_id.clone(),
                role,
                reserved_amount: a.clone(),
                settled_amount: settled,
            });
        }
    }
}

fn find_bound_position_idx(positions: &[Position], b: &HeldPositionBinding) -> Option<usize> {
    positions.iter().position(|p| {
        p.account_id == b.account_id
            && p.observed.chain_ref == b.chain_ref
            && p.observed.asset_id == b.asset_id
    })
}

fn require_bound_position_idx(
    positions: &[Position],
    b: &HeldPositionBinding,
    ctx: &str,
) -> Result<usize, ServiceError> {
    find_bound_position_idx(positions, b).ok_or_else(|| {
        inconsistent(format!(
            "Missing position {ctx}on account {} asset {}:{}.",
            b.account_id, b.chain_ref, b.asset_id
        ))
    })
}

fn apply_settled_deduction_exact(
    positions: &mut [Position],
    binding: &mut HeldPositionBinding,
    settled_amt: &AssetAmount,
) -> Result<Option<usize>, ServiceError> {
    if binding.settled_amount.is_some() {
        return Ok(None);
    }
    let idx = require_bound_position_idx(positions, binding, "")?;
    let pos = &mut positions[idx];
    if !pos.holds.iter().any(|h| h.hold_id == binding.hold_id) {
        return Err(inconsistent(format!(
            "Missing hold {} on account {} asset {}; refusing guessed deduction.",
            binding.hold_id, binding.account_id, binding.asset_id
        )));
    }
    let (dec, cur) = (settled_amt.atomic_u256()?, pos.observed.atomic_u256()?);
    if cur < dec {
        return Err(inconsistent(format!(
            "Observed balance on {} is below settled amount for {}.",
            binding.account_id, binding.asset_id
        )));
    }
    pos.observed.atomic_decimal = cur.saturating_sub(dec).to_dec_string();
    pos.release_hold(&binding.hold_id);
    binding.settled_amount = Some(settled_amt.clone());
    Ok(Some(idx))
}

fn restore_reorged_hold_exact(
    positions: &mut [Position],
    binding: &mut HeldPositionBinding,
    attempt_id: &str,
) -> Result<Option<usize>, ServiceError> {
    let Some(prev) = binding.settled_amount.take() else {
        return Ok(None);
    };
    let idx = require_bound_position_idx(positions, binding, "for reorg restore ")?;
    let pos = &mut positions[idx];
    let restored = pos
        .observed
        .atomic_u256()?
        .checked_add(prev.atomic_u256()?)
        .ok_or_else(|| inconsistent("Overflow restoring reorged balance."))?;
    pos.observed.atomic_decimal = restored.to_dec_string();
    pos.upsert_hold(PositionHold {
        hold_id: binding.hold_id.clone(),
        operation_id: attempt_id.to_owned(),
        kind: HoldKind::UnknownOutcome,
        amount: binding.reserved_amount.clone(),
        reflected_in_observed: false,
    })?;
    Ok(Some(idx))
}

fn release_hold_exact(positions: &mut [Position], binding: &HeldPositionBinding) -> Option<usize> {
    let idx = find_bound_position_idx(positions, binding)?;
    positions[idx].release_hold(&binding.hold_id).then_some(idx)
}

fn mark_hold_unknown_exact(
    positions: &mut [Position],
    binding: &HeldPositionBinding,
) -> Option<usize> {
    let idx = find_bound_position_idx(positions, binding)?;
    let mut changed = false;
    for h in &mut positions[idx].holds {
        if h.hold_id == binding.hold_id && h.kind != HoldKind::UnknownOutcome {
            h.kind = HoldKind::UnknownOutcome;
            changed = true;
        }
    }
    changed.then_some(idx)
}

fn tx_status_rank(status: TxStatus) -> u8 {
    match status {
        TxStatus::PreparedNotSent => 0,
        TxStatus::Submitted => 1,
        TxStatus::AwaitingConfirmation => 2,
        TxStatus::OutcomeUnknown => 3,
        TxStatus::ReorgedMissing => 4,
        TxStatus::Expired | TxStatus::RevertedWithFees | TxStatus::Confirmed => 5,
    }
}

fn merge_tx_observations(
    existing: &[TxObservation],
    incoming: &[TxObservation],
    chain_instance_changed: bool,
) -> Vec<TxObservation> {
    let (mut order, mut by_key) = (Vec::new(), BTreeMap::<String, TxObservation>::new());
    let previous = if chain_instance_changed {
        &[]
    } else {
        existing
    };
    for item in previous
        .iter()
        .chain(incoming)
        .filter(|i| !i.tx_ref.is_empty())
    {
        let key = item.tx_ref.to_ascii_lowercase();
        if let Some(prev) = by_key.get_mut(&key) {
            let same = item.status == prev.status;
            let reorg =
                prev.status == TxStatus::Confirmed && item.status == TxStatus::ReorgedMissing;
            if same || reorg || tx_status_rank(item.status) > tx_status_rank(prev.status) {
                let mut next = item.clone();
                if same
                    && next.fee_charged.is_none()
                    && !matches!(item.status, TxStatus::ReorgedMissing | TxStatus::Expired)
                {
                    next.fee_charged = prev.fee_charged.take();
                }
                *prev = next;
            }
        } else {
            order.push(key.clone());
            by_key.insert(key, item.clone());
        }
    }
    order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect()
}

fn sum_observed_fees(
    obs: &[TxObservation],
    plan: &ReviewPlanV1,
) -> Result<BTreeMap<(String, String), AssetAmount>, ServiceError> {
    let per_leg =
        matches!(plan.semantics, ReviewSemantics::PrivateMultiTx { .. }) || plan.max_fees.len() > 1;
    let mut totals: BTreeMap<(String, String), (AssetAmount, U256)> = BTreeMap::new();
    for item in obs
        .iter()
        .filter(|i| matches!(i.status, TxStatus::Confirmed | TxStatus::RevertedWithFees))
    {
        let Some(ref fee) = item.fee_charged else {
            if per_leg {
                return Ok(BTreeMap::new());
            }
            continue;
        };
        let add = fee.atomic_u256()?;
        let key = (fee.chain_ref.clone(), fee.asset_id.clone());
        if let Some((_, sum)) = totals.get_mut(&key) {
            *sum = sum
                .checked_add(add)
                .ok_or_else(|| inconsistent("Overflow summing observed fees."))?;
        } else {
            totals.insert(key, (fee.clone(), add));
        }
    }
    Ok(totals
        .into_iter()
        .map(|(k, (mut tpl, sum))| {
            tpl.atomic_decimal = sum.to_dec_string();
            (k, tpl)
        })
        .collect())
}

fn build_operation_snapshot_locked(
    g: &ServiceInner,
    rec: &ProposalRecord,
) -> Result<Option<OperationSnapshot>, ServiceError> {
    let Some(att) = g.ledger.latest_attempt_for_proposal(&rec.proposal_id)? else {
        return Ok(None);
    };
    let recovery_actions = match att.stage.as_str() {
        "confirmed" => vec![RecoveryAction::InspectDetails],
        "reverted_with_fees" | "expired" | "failed" => {
            vec![
                RecoveryAction::InspectDetails,
                RecoveryAction::DismissFailed,
            ]
        }
        _ => vec![
            RecoveryAction::CheckStatus,
            RecoveryAction::RefreshObservation,
            RecoveryAction::InspectDetails,
        ],
    };
    let status_summary = match att.stage.as_str() {
        "confirmed" if g.fixture_mode => "Simulated test transfer confirmed.".into(),
        "confirmed" => "Confirmed on chain (custody sidecar receipt verified).".into(),
        "reverted_with_fees" => "Reverted on chain; network fee was charged.".into(),
        "expired" => {
            "Expired before block inclusion; no network fee was charged and holds were released."
                .into()
        }
        "failed" => att
            .last_error
            .clone()
            .unwrap_or_else(|| "Custody sidecar rejected or failed before broadcast.".into()),
        "reorged_missing" => {
            "Previously confirmed receipt disappeared after a reorg. Check status before trying again."
                .into()
        }
        "outcome_unknown" => UNCERTAIN_DISPATCH_MESSAGE.into(),
        "submitted" if g.fixture_mode => "Submitted; awaiting confirmation.".into(),
        "submitted" => "Broadcast by custody sidecar; awaiting confirmation.".into(),
        "prepared_in_custody" | "prepared_not_sent_recovered" => {
            "Prepared in isolated custody worker; not yet broadcast.".into()
        }
        "cancelled_before_dispatch" => {
            "Cancelled before dispatch; no transaction was broadcast.".into()
        }
        other => format!("Stage: {other}"),
    };
    Ok(Some(OperationSnapshot {
        request_id: rec.request_id.clone(),
        proposal_id: rec.proposal_id.clone(),
        attempt_id: Some(att.attempt_id),
        review_state: rec.review_state.clone(),
        execution_stage: att.stage,
        chain_instance_generation: att.chain_instance_gen,
        transactions: att.tx_observations,
        principal_amount: att.reserved_principal,
        actual_fee_charged: att.actual_fee,
        recovery_actions,
        status_summary,
        version: att.attempt_index,
        sequence: g.ledger.last_audit_seq().unwrap_or(0),
        redaction_class: RedactionClass::OwnerAuthorized,
    }))
}

fn build_owner_projection_locked(
    g: &ServiceInner,
    rec: &ProposalRecord,
) -> Result<OwnerReviewProjection, ServiceError> {
    let diffs = rec
        .prev_plan
        .as_ref()
        .map(|old| diff_review_plans(old, &rec.plan))
        .unwrap_or_default();
    let op = build_operation_snapshot_locked(g, rec)?;
    Ok(project_for_owner(
        &rec.plan,
        &rec.challenge_nonce,
        &rec.review_state,
        diffs,
        op,
    )?)
}

impl DesktopService {
    /// Side-effect-free Private Funds posture check across all 11 rails using Private Funds'
    /// independent Tor policy (never substituting Cloud AI token Tor settings).
    pub fn evaluate_rail_posture(
        &self,
        rail: private_funds_policy::PrivateFundsRailId,
        monerium_is_production: bool,
        monerium_prod_opted_in: bool,
        is_consequential_write: bool,
    ) -> private_funds_policy::PrivateFundsPostureDecision {
        self.wallet_lock().evaluate_posture(
            rail,
            monerium_is_production,
            monerium_prod_opted_in,
            is_consequential_write,
        )
    }

    /// Builds a revision- and generation-bound ERC-7730 Clear-Sign plan without broadcasting.
    pub fn build_private_clear_sign_review(
        &self,
        req: &private_funds_policy::PrivateClearSignRequest,
    ) -> Result<private_funds_policy::PrivateClearSignPlan, ServiceError> {
        let (policy, sgen, posture) = {
            let g = self.wallet_lock();
            (
                build_policy_snapshot(&g.meta)?,
                g.meta.service_generation,
                g.evaluate_posture(req.rail, req.is_mainnet, req.production_opted_in, true),
            )
        };
        if posture.status_code == "surface_locked" {
            return Err(ServiceError::Locked(posture.detail));
        }
        let blocked_posture = if req.rail == private_funds_policy::PrivateFundsRailId::PqaiEthereum
        {
            posture.requires_hard_teardown
        } else {
            !posture.network_allowed || !posture.writes_allowed
        };
        if blocked_posture {
            return Err(blocked(format!("{}: {}", posture.headline, posture.detail)));
        }
        private_funds_policy::build_clear_sign_plan(req, &policy, sgen)
    }

    /// Probing Private Funds Tor proxy reachability + whether a local Tor binary is installed.
    pub fn probe_private_funds_tor_readiness(&self) -> (Option<String>, bool) {
        (
            custody_bridge::probe_private_funds_tor_socks(&self.data_dir()),
            cloak_core::tor::locate_tor_binary().is_some(),
        )
    }

    /// Executes a Tor-routed Tacit STARFISH V2 live status fetch (or ERC-8810 PQ check) inside the service layer.
    pub fn tacit_fetch_live_network(
        &self,
        profile: SecurityProfile,
        offline: bool,
        tor: Option<&str>,
        pq_address: Option<&str>,
        req_id: &str,
    ) -> Result<
        Result<
            cloak_core::starfish_live::PqCoverageReport,
            cloak_core::starfish_live::StarfishLiveSnapshot,
        >,
        String,
    > {
        let rt = self.runtime_bridge();
        match pq_address {
            Some(addr) => rt
                .block_on(cloak_core::starfish_live::fetch_pq_coverage(
                    profile,
                    offline,
                    tor,
                    addr,
                    Some(req_id),
                ))
                .map(Ok)
                .map_err(|e| e.message),
            None => rt
                .block_on(cloak_core::starfish_live::fetch_starfish_live_status(
                    profile,
                    offline,
                    tor,
                    Some(req_id),
                ))
                .map(Err)
                .map_err(|e| e.message),
        }
    }

    /// Reads `<data_dir>/wallet/agent-proposals.json` strictly read-only (never mutating the file)
    /// and admits any new validated local MCP wallet proposals into the durable Wallet Review
    /// inbox idempotently via `admit_proposal` so agents can trigger human Clear-Sign review.
    pub fn ingest_agent_wallet_proposals(&self) -> usize {
        if self.is_fixture_mode() {
            return 0;
        }
        let (locked, sgen) = {
            let g = self.wallet_lock();
            (!g.is_private_unlocked(), g.meta.service_generation)
        };
        if locked {
            return 0;
        }
        let path = self.data_dir().join("wallet").join("agent-proposals.json");
        if cloak_core::storage::reject_symlink_path(&path).is_err() {
            return 0;
        }
        let Ok(Some(rows)) = cloak_core::app_platform::read_bounded_json::<Vec<serde_json::Value>>(
            &path,
            cloak_core::app_platform::DEFAULT_JOURNAL_MAX_BYTES,
        ) else {
            return 0;
        };
        let mut admitted = 0usize;
        for row in rows.into_iter().take(64) {
            let Some((caller_id, idem_key, request_id, plan)) =
                parse_agent_wallet_proposal_row(&row, sgen)
            else {
                continue;
            };
            if self
                .admit_proposal(&caller_id, &idem_key, plan, &request_id)
                .is_ok()
            {
                admitted += 1;
            }
        }
        admitted
    }
}

fn parse_agent_wallet_proposal_row(
    row: &serde_json::Value,
    service_generation: u64,
) -> Option<(String, String, String, ReviewPlanV1)> {
    use wallet_clear_sign_core::{
        CallerIdentity, CallerKind, ChainContext, DescriptorProvenance, DisclosureSummary,
        EffectiveRoute, NetworkClass, OperationCapability, PrecisionProvenance, PrivacyContext,
        RequiredAcknowledgment, ReviewRisk, RiskCode, RiskSeverity,
        SAFE_MULTISEND_CALL_ONLY_V141_HEX, SafeBatchSemantics, SafeTxInputCore, SignerRoute,
        SimulationObservation, SimulationStatus, TypedEffect, UntrustedSource, UntrustedText,
        VisibilityCode, compute_safe_tx_hashes_pure, decode_evm_calldata_local, eip55_checksum,
        parse_eip55_or_hex_address, parse_hex_bytes_strict,
    };
    let str_opt = |k: &str| {
        row.get(k)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let u64_or = |k: &str, d: u64| row.get(k).and_then(serde_json::Value::as_u64).unwrap_or(d);
    let nz_addr = |k: &str| {
        let b = parse_eip55_or_hex_address(str_opt(k)?).ok()?;
        (b != [0u8; 20]).then(|| eip55_checksum(&b))
    };
    let (proposal_id, caller_id, kind) = (
        str_opt("proposalId")?.to_owned(),
        str_opt("callerId")?.to_owned(),
        str_opt("kind")?,
    );
    let caller_label = str_opt("callerLabel")
        .unwrap_or("Local MCP Agent")
        .to_owned();
    let idem_key = str_opt("idempotencyKey").unwrap_or(&proposal_id).to_owned();
    let (chain_id, target_addr) = (u64_or("chainId", 1), nz_addr("targetAddress")?);
    let value_wei = U256::from_canonical_dec_str(str_opt("valueWei").unwrap_or("0")).ok()?;
    let calldata_hex = str_opt("calldataHex").unwrap_or("0x");
    let calldata = parse_hex_bytes_strict(calldata_hex).ok()?;
    let token_symbol = str_opt("tokenSymbol");
    let token_decimals = row
        .get("tokenDecimals")
        .and_then(serde_json::Value::as_u64)
        .and_then(|d| u8::try_from(d).ok());
    let summary_note = str_opt("summary").map(|s| {
        UntrustedText::new(
            UntrustedSource::CallerNote,
            s.chars().take(240).collect::<String>(),
        )
    });
    let caip2 = format!("eip155:{chain_id}");
    let network_class = match chain_id {
        31_337 => NetworkClass::LocalTestnet,
        c if private_funds_policy::is_known_mainnet_chain(c) => NetworkClass::Mainnet,
        _ => NetworkClass::PublicTestnet,
    };
    let (op_kind, headline, semantics) = match kind {
        "erc20_revoke" => {
            let (spender, sym, dec) = (
                nz_addr("spenderAddress")?,
                token_symbol.unwrap_or("ERC20").to_owned(),
                token_decimals.unwrap_or(18),
            );
            let zero_amt = AssetAmount {
                asset_id: format!("erc20:{}", target_addr.to_ascii_lowercase()),
                chain_ref: caip2.clone(),
                display_symbol: Some(sym.clone()),
                decimals: dec,
                atomic_decimal: "0".into(),
                precision: PrecisionProvenance::VerifiedRegistry,
            };
            (
                "evm.allowance.revoke".to_owned(),
                format!("Revoke {sym} allowance"),
                ReviewSemantics::EvmAllowanceChange {
                    owner_address: "active-wallet".into(),
                    token_contract: target_addr.clone(),
                    spender_address: spender.clone(),
                    spender_label: None,
                    current_allowance: None,
                    requested_allowance: zero_amt,
                    remaining_rights_summary: format!("Sets {sym} allowance for {spender} to 0."),
                    is_unlimited: false,
                },
            )
        }
        "safe_exec" => {
            let safe_addr = nz_addr("safeAddress")?;
            let (safe_op, safe_nonce) = (
                u8::try_from(u64_or("safeOperation", 0)).unwrap_or(0),
                u64_or("safeNonce", 0),
            );
            let z = "0x0000000000000000000000000000000000000000".to_owned();
            let hashes = compute_safe_tx_hashes_pure(&SafeTxInputCore {
                chain_id,
                safe_address: safe_addr.clone(),
                to: target_addr.clone(),
                value_wei: value_wei.to_dec_string(),
                data_hex: calldata_hex.to_owned(),
                operation: safe_op,
                safe_tx_gas: "0".into(),
                base_gas: "0".into(),
                gas_price: "0".into(),
                gas_token: z.clone(),
                refund_receiver: z,
                nonce: safe_nonce,
            })
            .ok()?;
            if safe_op == 1 && !hashes.pinned_multisend_call_only {
                return None;
            }
            (
                "safe.v141.execTransaction".to_owned(),
                "Gnosis Safe v1.4.1 execTransaction".to_owned(),
                ReviewSemantics::SafeBatchV141(SafeBatchSemantics {
                    safe_address: safe_addr,
                    safe_tx_hash_hex: hashes.safe_tx_hash_hex,
                    domain_separator_hex: hashes.domain_separator_hex,
                    struct_hash_hex: hashes.struct_hash_hex,
                    threshold: 1,
                    owner_count: 1,
                    nonce: safe_nonce,
                    outer_target: target_addr.clone(),
                    outer_operation: safe_op,
                    pinned_multisend_call_only: hashes.pinned_multisend_call_only
                        && target_addr.eq_ignore_ascii_case(SAFE_MULTISEND_CALL_ONLY_V141_HEX),
                    executor_account: "active-wallet".into(),
                    fee_payer_account: "active-wallet".into(),
                    signer_set: vec!["active-wallet".into()],
                    policy_summary:
                        "Proposed by local MCP agent; verify live Safe nonce and effects.".into(),
                }),
            )
        }
        "evm_call" => {
            let selector_hex = if calldata.len() >= 4 {
                format!("0x{}", hex::encode(&calldata[..4]))
            } else {
                "0x".into()
            };
            (
                "evm.eoa.call".to_owned(),
                format!("Agent EVM call to {target_addr}"),
                ReviewSemantics::EvmUnknownCall {
                    target_address: target_addr.clone(),
                    selector_hex,
                    calldata_byte_len: calldata.len(),
                    value_amount: AssetAmount {
                        asset_id: "native:eth".into(),
                        chain_ref: caip2.clone(),
                        display_symbol: Some("ETH".into()),
                        decimals: 18,
                        atomic_decimal: value_wei.to_dec_string(),
                        precision: PrecisionProvenance::VerifiedRegistry,
                    },
                },
            )
        }
        _ => return None,
    };

    let decoded = decode_evm_calldata_local(
        chain_id,
        &target_addr,
        value_wei,
        &calldata,
        token_symbol,
        token_decimals,
    )
    .ok();
    let (mut risks, mut acks) = (Vec::new(), Vec::new());
    for r in decoded.iter().flat_map(|d| &d.risks) {
        if r.requires_ack {
            acks.push(RequiredAcknowledgment {
                ack_id: risk_ack_id(r.code),
                label: r.title.clone(),
                risk_code: r.code,
            });
        }
        risks.push(r.clone());
    }
    if risks.is_empty() {
        risks.push(ReviewRisk {
            severity: RiskSeverity::Info,
            code: RiskCode::SimulationUnavailable,
            title: "Pre-broadcast simulation runs on confirmation".into(),
            detail: "Cloak simulates via cloak-wallet over Tor before signing.".into(),
            requires_ack: false,
        });
    }
    let caps = BTreeMap::from([(
        op_kind.clone(),
        OperationCapability {
            supported: true,
            reason: None,
            remedy: None,
        },
    )]);
    let dec_sum = decoded.as_ref().map(|d| d.summary.clone());
    let plan = ReviewPlanV1 {
        schema_version: wallet_clear_sign_core::types::REVIEW_PLAN_SCHEMA_VERSION,
        purpose: wallet_clear_sign_core::types::REVIEW_PLAN_PURPOSE.into(),
        proposal_id: proposal_id.clone(),
        operation_kind: op_kind.clone(),
        headline,
        caller: CallerIdentity {
            authenticated_id: caller_id.clone(),
            authenticated_label: caller_label,
            caller_kind: CallerKind::McpClient,
            grant_id: "local-mcp-write-drafts".into(),
            grant_revision: 1,
            caller_note: summary_note,
        },
        account_id: "active-wallet".into(),
        account_role: "Owner EOA / Safe".into(),
        signer_route: SignerRoute {
            signer_id: "cloak-wallet".into(),
            signer_label: "Cloak Native Wallet Signer".into(),
            signer_address: "active-wallet".into(),
            simulated_only: false,
        },
        submitting_account: None,
        chain_context: ChainContext {
            caip2,
            rail_kind: RailKind::Evm,
            network_class,
            chain_name: format!("EVM Chain {chain_id}"),
            instance_generation: "live".into(),
            privacy_context: PrivacyContext::Public,
            effective_route: if chain_id == 31_337 {
                EffectiveRoute::LocalLoopback
            } else {
                EffectiveRoute::TorOnion
            },
            operation_capabilities: caps,
        },
        execution_mode: ExecutionMode::OwnerSignedTestnet,
        semantics,
        effects: vec![TypedEffect {
            index: 0,
            action: op_kind,
            counterparty_label: dec_sum.clone().unwrap_or_else(|| target_addr.clone()),
            counterparty_address: target_addr,
            amount: None,
            summary: dec_sum.unwrap_or_else(|| "Inspect calldata before signing.".into()),
            verified_local_decode: decoded.is_some(),
        }],
        max_fees: Vec::new(),
        descriptor_provenance: DescriptorProvenance {
            source: "wallet-clear-sign-core (ERC-7730)".into(),
            verified_deployment_context: decoded.is_some(),
            local_decode_only: true,
        },
        simulation: SimulationObservation {
            status: SimulationStatus::Unavailable,
            label: "Simulated by cloak-wallet over Tor on confirmation".into(),
            observation_ref: None,
            revert_reason: None,
        },
        disclosure: DisclosureSummary {
            caller_receives: "Only opaque status after owner decision; zero private key access."
                .into(),
            network_services_see: "Tor-routed Ethereum RPC only.".into(),
            becomes_public: "Signed transaction calldata on the selected EVM chain if confirmed."
                .into(),
            online_checks_required: vec!["Tor-routed eth_call simulation & live nonce".into()],
        },
        risks,
        visibility_codes: vec![
            VisibilityCode::OwnerFullEffects,
            VisibilityCode::InboxOpaqueReferenceOnly,
            VisibilityCode::CallerScopedResponseOnly,
        ],
        required_acknowledgments: acks,
        service_generation,
        revision: 1,
    };
    Some((caller_id, idem_key, format!("req-mcp-{proposal_id}"), plan))
}

/// Schema, posture policy, exact integer validators, and ERC-7730 clear-sign builder for all 11 rails.
pub mod private_funds_policy {
    use chrono::Utc;
    use cloak_core::agent_home::PolicySnapshot;
    use cloak_core::approval_contract::ApprovalBindingV3;
    pub use cloak_core::monerium::{format_eur_cents, format_iban_display};
    use cloak_core::seal::{SEAL_MAINNET_AUDITED, SEPOLIA_CHAIN_ID};
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::zama::ZAMA_MAINNET_AUDITED;
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;
    use wallet_clear_sign_core::{
        DecodedEvmCall, SAFE_MULTISEND_CALL_ONLY_V141_HEX, SafeTxHashesCore, SafeTxInputCore, U256,
        UntrustedSource, UntrustedText, compute_safe_tx_hashes_pure, decode_evm_calldata_local,
        format_exact_decimal, parse_eip55_or_hex_address, parse_hex_bytes_strict,
        sha256_prefixed_jcs,
    };

    use super::seal_backend::{short_sha256, strip_sha};
    use super::{blocked, build_approval_binding, risk_ack_id};
    use crate::domains::types::ServiceError;

    pub const PQAI_MAINNET_LOCKED: bool = true;
    pub const AZTEC_MAINNET_LOCKED: bool = true;
    pub const SEAL_MAINNET_LOCKED: bool = !SEAL_MAINNET_AUDITED;
    pub const ZAMA_MAINNET_LOCKED: bool = !ZAMA_MAINNET_AUDITED;
    pub const ZCASH_MAINNET_LOCKED: bool = true;
    pub const HEGOTA_DEVNET_CHAIN_ID: u64 = 705_632_405;
    pub const HARDWARE_SIGNER_BOUNDARY_NOTICE: &str = concat!(
        "Native 3-OS USB HID transport and protocol framing (Ledger 0x04/0x0C, Trezor 452/464) ",
        "are wired in cloak-wallet and still awaiting independent physical device bench verification. ",
        "Hardware-derived 0zk custody seals derived keys locally and does not prove 0zk spends on the device screen."
    );

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum PrivateFundsRailId {
        Overview,
        PrivacyPoolsV2,
        Railgun,
        Zcash,
        PqaiEthereum,
        Tacit,
        Seal,
        Aztec,
        Zama,
        Monerium,
        GnosisVpn,
        Coinbase,
        NativeSignerDefi,
    }

    impl PrivateFundsRailId {
        pub const ALL: &'static [Self] = &[
            Self::Overview,
            Self::PrivacyPoolsV2,
            Self::Railgun,
            Self::Zcash,
            Self::PqaiEthereum,
            Self::Tacit,
            Self::Seal,
            Self::Aztec,
            Self::Zama,
            Self::Monerium,
            Self::GnosisVpn,
            Self::Coinbase,
            Self::NativeSignerDefi,
        ];
        pub const RAILS_ONLY: &'static [Self] = Self::ALL.split_first().unwrap().1;

        pub const fn key(self) -> &'static str {
            PRIVATE_RAIL_SPECS[self as usize].key
        }

        pub const fn spec(self) -> &'static PrivateRailSpec {
            &PRIVATE_RAIL_SPECS[self as usize]
        }

        pub const fn is_evm_rail(self) -> bool {
            matches!(
                self,
                Self::PrivacyPoolsV2
                    | Self::Railgun
                    | Self::Tacit
                    | Self::Seal
                    | Self::Zama
                    | Self::Monerium
                    | Self::NativeSignerDefi
            )
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum PrivateTransportPolicy {
        MandatoryTor,
        AllModesOnly,
        HoprMixnetIndependent,
        OfflineDevnetPreview,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PrivateRailSpec {
        pub id: PrivateFundsRailId,
        pub key: &'static str,
        pub title: &'static str,
        pub short_label: &'static str,
        pub network_label: &'static str,
        pub transport_policy: PrivateTransportPolicy,
        pub mainnet_compile_locked: bool,
        pub summary: &'static str,
        pub privacy_disclosure: &'static str,
        pub agent_context: &'static str,
        pub list_heading: Option<&'static str>,
        pub list_empty: &'static str,
    }

    macro_rules! rail_specs {
        ($(($id:ident, $key:literal, $title:literal, $short:literal, $net:literal, $tp:ident,
            $lk:expr, $sum:literal, $disc:literal, $ag:literal, $lh:expr, $le:literal)),* $(,)?) => {
            [$(PrivateRailSpec {
                id: PrivateFundsRailId::$id,
                key: $key,
                title: $title,
                short_label: $short,
                network_label: $net,
                transport_policy: PrivateTransportPolicy::$tp,
                mainnet_compile_locked: $lk,
                summary: $sum,
                privacy_disclosure: $disc,
                agent_context: $ag,
                list_heading: $lh,
                list_empty: $le,
            }),*]
        };
    }

    pub const PRIVATE_RAIL_SPECS: [PrivateRailSpec; 13] = rail_specs![
        (
            Overview,
            "overview",
            "Private Funds Overview",
            "Overview",
            "12 Unified Rails",
            MandatoryTor,
            false,
            "View balances, check rail status, fund AI, and manage encrypted vault backups.",
            "Private Funds enforces its own Tor policy and locks on switch, leave, or offline.",
            "Unified Private Funds overview across 12 rails: balances, rail health, \
             Relay.link swaps/funding/bridge, and .cloakvault recovery.",
            None,
            ""
        ),
        (
            PrivacyPoolsV2,
            "privacy-pools-v2",
            "Privacy Pools v2 (0xbow)",
            "Privacy Pools v2",
            "Base · ETH · Sepolia",
            MandatoryTor,
            false,
            "Shield, transfer, and withdraw privately over Tor with compliance screening.",
            "Per-tx isolated Tor circuits and bulk-only screening; Ragequit exits publicly.",
            "0xbow Privacy Pools v2 on Base/ETH/Sepolia: Tor-only shield/transfer/relayed \
             withdraw, bulk ASP screening, .eth ENS, and public Ragequit.",
            Some("Shielded Notes & Activity"),
            "Zero Privacy Pools v2 notes on this network"
        ),
        (
            Railgun,
            "railgun",
            "RAILGUN (0zk)",
            "RAILGUN",
            "Mainnet Opt-In · Tor",
            MandatoryTor,
            false,
            "Private EVM balances, shielded sends, and owner-approved viewing keys over Tor.",
            "Viewing keys require owner presence and clear immediately on lock or rail switch.",
            "RAILGUN 0zk via Kohaku: shielded balances, local Proof-of-Innocence (PoI), \
             ENS linkability guard, and ephemeral viewing keys.",
            Some("Shielded Activity & PoI Recovery"),
            "No RAILGUN shielded activity recorded"
        ),
        (
            Zcash,
            "zcash",
            "Zcash (ZEC)",
            "Zcash (ZEC)",
            "Testnet Beta · Orchard",
            MandatoryTor,
            ZCASH_MAINNET_LOCKED,
            "Shielded-only Zcash wallet with unified private addresses over Tor.",
            "Shielded addresses only; separate 24-word vault locks when Tor stops or goes offline.",
            "Pinned cloak-zcash-wallet sidecar using Orchard Unified Addresses and exact \
             zatoshis; zero transparent t-addresses; mainnet compile-locked.",
            Some("Orchard Notes & Activity"),
            "No shielded ZEC notes synced yet"
        ),
        (
            PqaiEthereum,
            "pqai-ethereum",
            "PQAI Ethereum",
            "PQAI Ethereum",
            "hegota-devnet-0 · EIP-8182",
            OfflineDevnetPreview,
            PQAI_MAINNET_LOCKED,
            "Offline preview for post-quantum Ethereum devnet testing and dry-run transactions.",
            "Public mainnets and testnets are locked off; devnet preview only.",
            "Hegota devnet-0 (Chain 705632405, EIP-8141) and offline EIP-8182 6-frame dry-runs; \
             Mainnet (1), Base (8453), Sepolia (11155111) compile-locked off.",
            Some("Tracked PQ Profiles & Devnets"),
            "No PQAI devnet profiles"
        ),
        (
            Tacit,
            "tacit",
            "Tacit",
            "Tacit",
            "Starfish Beta · Ethereum",
            MandatoryTor,
            false,
            "Check Starfish via Tor or inspect public archives offline.",
            "Network checks use Tor.",
            "Saved bookmarks, recovery notices and ERC-8810 checks. Public totals do not show a wallet balance.",
            Some("Starfish Beta & ERC-8810"),
            "No bookmarks saved"
        ),
        (
            Seal,
            "seal-sepolia",
            "SEAL (Sepolia)",
            "SEAL (Sepolia)",
            "Sepolia Preview · Hash-Based SNARK",
            MandatoryTor,
            SEAL_MAINNET_LOCKED,
            "Testnet preview for private payments, 12 Sepolia positions, and Aave Earn over Tor.",
            "Mainnet is locked off; 0600 encrypted backups verify against the pinned SEAL runtime.",
            "Sepolia hash-based SNARK pool (zero ASPs, 12 positions), Aave V3 Earn, peer \
             payments, and 0600 encrypted backups against pinned seal-mono-repo deployment.",
            Some("Private Cash, Aave Earn & Peer Payments"),
            "No Sepolia SEAL positions synced"
        ),
        (
            Aztec,
            "aztec-zkmoney",
            "Aztec · zk.money · Revolut zkTLS",
            "Aztec · zkTLS",
            "Sandbox / Testnet Alpha",
            MandatoryTor,
            AZTEC_MAINNET_LOCKED,
            "Testnet preview for Aztec private notes, backups, and mobile zkTLS handoff.",
            "Mainnet is locked off; banking secrets, card numbers, and account IDs are blocked.",
            "Preview Aztec notes, .cloakaztec encrypted backup, and 4-step Revolut -> zkTLS \
             mobile handoff with strict PII/wire-sim blocking.",
            Some("Aztec Notes & Mobile Handoffs"),
            "No Aztec notes or handoff sessions"
        ),
        (
            Zama,
            "zama-sepolia",
            "Zama (v1 Sepolia)",
            "Zama",
            "Sepolia Preview · Normal Web",
            AllModesOnly,
            ZAMA_MAINNET_LOCKED,
            "Testnet preview for confidential token balances with hidden amounts.",
            "Amounts stay encrypted while wallet addresses stay public; requires Normal Web.",
            "Zama fhEVM v1 Sepolia: confidential ERC-20 wrap, 2-phase unwrap reconciliation, \
             and 3-category ACL grants; requires Normal Web.",
            Some("Confidential Operations & Access Grants"),
            "No Zama operations or grants recorded"
        ),
        (
            Monerium,
            "monerium-sepa",
            "Monerium (SEPA IBAN ↔ EURe)",
            "Monerium",
            "Sandbox Default · API v2",
            AllModesOnly,
            false,
            "Connect a self-custody euro IBAN to move between bank transfers and on-chain EURe.",
            "Identity-linked bank account requires Normal Web and Private Funds Tor; defaults to Sandbox until you opt into Live.",
            "Monerium API v2: OAuth PKCE + SIWE over mandatory Tor, IBAN MOD-97 validation, \
             exact EUR cents, durable daily cap, and ERC-7730 clear-signing.",
            Some("SEPA Instant Orders & Reconciliation"),
            "No Monerium orders recorded"
        ),
        (
            GnosisVpn,
            "gnosis-vpn-hopr",
            "Gnosis VPN (HOPR Mixnet)",
            "Gnosis VPN",
            "HOPR Mixnet · Gnosis",
            HoprMixnetIndependent,
            false,
            "Route traffic through the decentralized HOPR mixnet using a verified local client.",
            "HOPR mixnet is separate from Cloak Tor, requires Normal Web, and stops when Offline.",
            "SHA-256 pinned gnosis_vpn-{ctl,root,worker} sidecars, HOPR exit selection, \
             Safe/wxHOPR/PIX funding checks, independent of Cloak Tor.",
            Some("HOPR Mixnet Exit Destinations"),
            "No HOPR exit destinations discovered"
        ),
        (
            Coinbase,
            "coinbase",
            "Coinbase CLI (Device Login)",
            "Coinbase CLI",
            "Custodial · Normal Web",
            AllModesOnly,
            false,
            "Check Coinbase Spot balances, agent spend limits, and approve agent trades or x402 payments.",
            "Custodial KYC Coinbase account over direct HTTPS (Normal Web); sign in via Device Login without storing API keys.",
            "Official @coinbase/coinbase-cli Device Login session: read-only Spot balances and \
             agent-controls guardrails, plus owner-approved orders create and x402 pay proposals.",
            Some("Coinbase Spot Balances & Agent Proposals"),
            "Sign in with Coinbase CLI Device Login above to view Spot balances"
        ),
        (
            NativeSignerDefi,
            "native-signer-defi",
            "Native Signer & Local DeFi",
            "Signer & DeFi",
            "Safe v1.4.1 · ERC-7730",
            MandatoryTor,
            false,
            "Review and sign transactions clearly, revoke token approvals, and connect USB hardware wallets.",
            "Every transaction is decoded locally in native UI before you approve it.",
            "4-state Allowance Revoker, Safe v1.4.1 + Zodiac spend caps, 4 local DeFi modules, \
             USB HID Ledger/Trezor framing, ERC-7730 clear-signing, zero webview.",
            None,
            ""
        ),
    ];

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PrivateFundsPostureDecision {
        pub network_allowed: bool,
        pub writes_allowed: bool,
        pub uses_private_funds_tor: bool,
        pub requires_hard_teardown: bool,
        pub status_code: &'static str,
        pub headline: String,
        pub detail: String,
    }

    impl PrivateFundsPostureDecision {
        pub const fn short_human_status(&self) -> &'static str {
            match self.status_code.as_bytes() {
                b"offline_session_enforced" => "Offline",
                b"local_only_profile" => "Local only",
                b"surface_locked" => "Locked",
                b"offline_devnet_preview" => "Devnet preview",
                b"private_funds_tor_required" => "Tor required",
                b"tor_ready" => "Tor proxy reachable",
                b"all_modes_required" => "Cloud allowed only",
                b"monerium_prod_gate" => "Prod opt-in",
                b"all_modes_ready" => "Ready",
                b"hopr_mixnet_ready" => "HOPR ready",
                _ => "Unavailable",
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct PostureEvalInput<'a> {
        pub rail: PrivateFundsRailId,
        pub profile: SecurityProfile,
        pub offline_enforced: bool,
        pub private_funds_tor_available: bool,
        pub locked: bool,
        pub lock_reason: Option<&'a str>,
        pub monerium_is_production: bool,
        pub monerium_prod_opted_in: bool,
        pub is_consequential_write: bool,
    }

    fn decision(
        flags: [bool; 4],
        code: &'static str,
        headline: &str,
        detail: &str,
    ) -> PrivateFundsPostureDecision {
        PrivateFundsPostureDecision {
            network_allowed: flags[0],
            writes_allowed: flags[1],
            uses_private_funds_tor: flags[2],
            requires_hard_teardown: flags[3],
            status_code: code,
            headline: headline.into(),
            detail: detail.into(),
        }
    }

    pub fn evaluate_private_funds_posture(i: &PostureEvalInput<'_>) -> PrivateFundsPostureDecision {
        evaluate_private_funds_posture_with_monerium_tor(i, true)
    }

    pub fn evaluate_private_funds_posture_with_monerium_tor(
        i: &PostureEvalInput<'_>,
        monerium_prefer_tor: bool,
    ) -> PrivateFundsPostureDecision {
        use PrivateTransportPolicy::*;
        let spec = i.rail.spec();
        if i.offline_enforced {
            return decision(
                [false, false, false, true],
                "offline_session_enforced",
                "Offline Session active — Private Funds networking stopped",
                "Active rails, HOPR tunnels, and clipboard secrets are cleared until Offline ends.",
            );
        }
        if i.profile == SecurityProfile::LocalOnly {
            let preview = spec.transport_policy == OfflineDevnetPreview;
            let (head, det) = if preview {
                (
                    "Local only — offline structural dry-run available",
                    "Zero network calls; offline EIP-8182 dry-runs remain readable.",
                )
            } else {
                (
                    "Local only — Private Funds network access paused",
                    "Live sessions tear down in Local only. Switch Connections to resume.",
                )
            };
            return decision(
                [false, false, false, !preview],
                "local_only_profile",
                head,
                det,
            );
        }
        if i.locked {
            return decision(
                [false, false, false, false],
                "surface_locked",
                "Private Funds locked",
                i.lock_reason
                    .unwrap_or("Unlock with fresh owner presence to resume."),
            );
        }
        let tor = i.private_funds_tor_available;
        match spec.transport_policy {
            OfflineDevnetPreview => decision(
                [false, false, false, false],
                "offline_devnet_preview",
                "Devnet preview · Mainnet compile-locked off",
                "Zero background network calls; Mainnet (1), Base (8453), and Sepolia blocked.",
            ),
            MandatoryTor if !tor => decision(
                [false, false, false, false],
                "private_funds_tor_required",
                "Private Funds Tor circuit required",
                "Blocks requests instead of clearnet downgrade (separate from AI-token Tor).",
            ),
            MandatoryTor => decision(
                [true, true, true, false],
                "tor_ready",
                "Private Funds Tor proxy reachable",
                "This check only confirms proxy access. It can’t verify a separate circuit for each operation.",
            ),
            AllModesOnly | HoprMixnetIndependent if i.profile != SecurityProfile::PrivateCloud => {
                decision(
                    [false, false, false, false],
                    "all_modes_required",
                    "Paused in Anonymous cloud",
                    spec.privacy_disclosure,
                )
            }
            AllModesOnly
                if i.rail == PrivateFundsRailId::Monerium && monerium_prefer_tor && !tor =>
            {
                decision(
                    [false, false, false, false],
                    "private_funds_tor_required",
                    "Private Funds Tor circuit required",
                    "Blocks Monerium requests instead of clearnet downgrade (separate from AI-token Tor).",
                )
            }
            AllModesOnly
                if i.rail == PrivateFundsRailId::Monerium
                    && i.monerium_is_production
                    && i.is_consequential_write
                    && !i.monerium_prod_opted_in =>
            {
                decision(
                    [true, false, monerium_prefer_tor && tor, false],
                    "monerium_prod_gate",
                    "Production EUR transfer locked until explicit opt-in",
                    "Sandbox (api.monerium.dev) is default; enable Prod opt-in for live EUR.",
                )
            }
            AllModesOnly if i.rail == PrivateFundsRailId::Monerium && !monerium_prefer_tor => {
                decision(
                    [true, true, false, false],
                    "all_modes_ready",
                    "Cloud allowed · Direct HTTPS (Monerium Tor off)",
                    "Monerium direct HTTPS enabled (required if Production blocks Tor exits). Shielded pools still require Tor.",
                )
            }
            AllModesOnly if i.rail == PrivateFundsRailId::Coinbase => decision(
                [true, true, false, false],
                "all_modes_ready",
                "Normal Web · Direct HTTPS (Coinbase CLI)",
                spec.privacy_disclosure,
            ),
            AllModesOnly => decision(
                [true, true, tor, false],
                "all_modes_ready",
                if tor {
                    "Cloud allowed · Tor proxy reachable"
                } else {
                    "Cloud allowed · Direct HTTPS (start Tor for IP isolation)"
                },
                spec.privacy_disclosure,
            ),
            HoprMixnetIndependent => decision(
                [true, true, false, false],
                "hopr_mixnet_ready",
                "HOPR Mixnet ready (separate from Cloak Tor)",
                "Routes OS tunnel over HOPR relays; disconnects on Local only or Offline.",
            ),
        }
    }

    pub use cloak_pack_sdk::path_safety::format_thousands as format_grouped_u64;

    pub fn format_zatoshis_exact(zatoshis: u64) -> String {
        format!(
            "{}.{:08} ZEC",
            format_grouped_u64(zatoshis / 100_000_000),
            zatoshis % 100_000_000
        )
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum AllowanceBadgeState {
        UnlimitedRisk,
        BoundedActive,
        RevokePending,
        RevokedVerified,
    }

    impl AllowanceBadgeState {
        pub const fn label(self) -> &'static str {
            match self {
                Self::UnlimitedRisk => "Unlimited",
                Self::BoundedActive => "Active · Bounded",
                Self::RevokePending => "Revoke pending",
                Self::RevokedVerified => "Revoked · Verified 0",
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum SealBackupGate {
        NotExported,
        ExportedUnverified {
            backup_path: String,
        },
        VerifiedByBinary {
            backup_sha256_prefix: String,
            binary_sha256_prefix: String,
        },
    }

    impl SealBackupGate {
        pub fn verify_with_binary(bin_sha: &str, bkp_sha: &str) -> Result<Self, String> {
            let ok = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
            let (b, k) = (strip_sha(bin_sha), strip_sha(bkp_sha));
            if !ok(b) {
                return Err("Verify pinned SEAL binary SHA-256 before verifying backups.".into());
            }
            if !ok(k) {
                return Err("Export a real encrypted 0600 SEAL backup archive first.".into());
            }
            Ok(Self::VerifiedByBinary {
                backup_sha256_prefix: short_sha256(k),
                binary_sha256_prefix: short_sha256(b),
            })
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SafeZodiacPolicyResult {
        pub allowed_within_policy: bool,
        pub reason: String,
    }

    pub fn evaluate_safe_zodiac_policy(
        to_addr: &str,
        operation: u8,
        requested_micro_usd: u64,
        daily_cap_micro_usd: u64,
    ) -> SafeZodiacPolicyResult {
        let is_ms = parse_eip55_or_hex_address(to_addr)
            .ok()
            .zip(parse_eip55_or_hex_address(SAFE_MULTISEND_CALL_ONLY_V141_HEX).ok())
            .is_some_and(|(a, b)| a == b);
        let (allowed_within_policy, reason) = if operation == 1 && !is_ms {
            (
                false,
                "Blocked: DELEGATECALL requires pinned Safe MultiSendCallOnly v1.4.1.",
            )
        } else if requested_micro_usd > daily_cap_micro_usd {
            (
                false,
                "Escalation required: exceeds Zodiac Roles daily cap; full Safe threshold needed.",
            )
        } else {
            (
                true,
                "Within Zodiac Roles daily cap and MultiSendCallOnly CALL-only guardrails.",
            )
        };
        SafeZodiacPolicyResult {
            allowed_within_policy,
            reason: reason.into(),
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PrivateClearSignRequest {
        pub rail: PrivateFundsRailId,
        pub operation_kind: String,
        pub headline: String,
        pub chain_id: u64,
        pub is_mainnet: bool,
        pub production_opted_in: bool,
        pub target_address: String,
        pub value_wei_dec: String,
        pub calldata_hex: String,
        pub token_symbol: Option<String>,
        pub token_decimals: Option<u8>,
        pub amount_display: String,
        pub disclosure_note: String,
        pub safe_tx: Option<SafeTxInputCore>,
        #[serde(default)]
        pub requested_micro_usd: Option<u64>,
        pub revision: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PrivateClearSignPlan {
        #[serde(skip)]
        pub prepared_pool: Option<Box<super::custody_bridge::PreparedPrivacyPoolsPlan>>,
        #[serde(skip)]
        pub prepared_railgun: Option<Box<super::custody_bridge::PreparedRailgunQuote>>,
        pub rail: PrivateFundsRailId,
        pub operation_kind: String,
        pub revision: u64,
        pub service_generation: u64,
        pub policy_epoch: u64,
        pub headline: String,
        pub chain_id: u64,
        pub is_mainnet: bool,
        pub amount_display: String,
        pub target_display: String,
        pub decoded_call: Option<DecodedEvmCall>,
        pub safe_hashes: Option<SafeTxHashesCore>,
        pub safe_operation: Option<u8>,
        pub requested_micro_usd: Option<u64>,
        pub plan_jcs_sha256: String,
        pub approval_binding: ApprovalBindingV3,
        pub required_acks: Vec<(String, String)>,
        pub disclosure_note: String,
        pub honest_execution_boundary: String,
        #[serde(default)]
        pub value_wei_dec: String,
        #[serde(default)]
        pub calldata_hex: String,
        #[serde(default)]
        pub safe_tx: Option<SafeTxInputCore>,
        #[serde(default)]
        pub token_symbol: Option<String>,
    }

    pub(super) const fn is_known_mainnet_chain(chain_id: u64) -> bool {
        matches!(
            chain_id,
            1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
        )
    }

    fn validate_rail_chain_policy(req: &PrivateClearSignRequest) -> Result<(), ServiceError> {
        let spec = req.rail.spec();
        if spec.mainnet_compile_locked {
            if req.is_mainnet || is_known_mainnet_chain(req.chain_id) {
                return Err(blocked(format!(
                    "{} is compile-locked off mainnet (Chain {} blocked).",
                    spec.title, req.chain_id
                )));
            }
            match req.rail {
                PrivateFundsRailId::PqaiEthereum if req.chain_id != HEGOTA_DEVNET_CHAIN_ID => {
                    return Err(blocked(format!(
                        "PQAI Ethereum is locked to hegota-devnet-0 (Chain {HEGOTA_DEVNET_CHAIN_ID})."
                    )));
                }
                PrivateFundsRailId::Seal | PrivateFundsRailId::Zama
                    if req.chain_id != SEPOLIA_CHAIN_ID =>
                {
                    return Err(blocked(format!(
                        "{} is locked to Sepolia (Chain {SEPOLIA_CHAIN_ID}).",
                        spec.title
                    )));
                }
                _ => {}
            }
        }
        if req.rail == PrivateFundsRailId::Monerium {
            if req.is_mainnet {
                if !req.production_opted_in {
                    return Err(blocked(
                        "Monerium Production requires explicit opt-in before live EUR orders.",
                    ));
                }
                if !matches!(req.chain_id, 1 | 100 | 137 | 8453) {
                    return Err(blocked(format!(
                        "Unsupported Monerium Production chain ID {}.",
                        req.chain_id
                    )));
                }
            } else if !matches!(req.chain_id, 10_200 | 84_532 | 11_155_111 | 80_002) {
                return Err(blocked(format!(
                    "Monerium Sandbox must target a testnet chain (Chain {} rejected).",
                    req.chain_id
                )));
            }
        }
        Ok(())
    }

    pub fn build_clear_sign_plan(
        req: &PrivateClearSignRequest,
        live_policy: &PolicySnapshot,
        service_generation: u64,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        fn block_err<E: std::fmt::Display>(e: E) -> ServiceError {
            blocked(e.to_string())
        }
        validate_rail_chain_policy(req)?;
        let data_bytes = parse_hex_bytes_strict(&req.calldata_hex).map_err(block_err)?;
        let value_wei = U256::from_canonical_dec_str(req.value_wei_dec.trim())?;
        let is_railgun_private_send = req.rail == PrivateFundsRailId::Railgun
            && req.operation_kind == "railgun.send"
            && req.target_address.trim().starts_with("0zk");
        let decoded_call = if is_railgun_private_send {
            let trimmed = req.target_address.trim();
            if trimmed.len() < 60 || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(blocked("Invalid RAILGUN 0zk recipient address."));
            }
            None
        } else if req.rail.is_evm_rail() || req.safe_tx.is_some() || !data_bytes.is_empty() {
            if parse_eip55_or_hex_address(&req.target_address).map_err(block_err)? == [0u8; 20] {
                return Err(blocked("Zero target EVM address is blocked."));
            }
            Some(
                decode_evm_calldata_local(
                    req.chain_id,
                    &req.target_address,
                    value_wei,
                    &data_bytes,
                    req.token_symbol.as_deref(),
                    req.token_decimals,
                )
                .map_err(block_err)?,
            )
        } else {
            None
        };
        let safe_operation = req.safe_tx.as_ref().map(|s| s.operation);
        let safe_hashes = req
            .safe_tx
            .as_ref()
            .map(|stx| -> Result<SafeTxHashesCore, ServiceError> {
                if stx.chain_id != req.chain_id {
                    return Err(blocked(
                        "Safe transaction chain ID does not match outer clear-sign request.",
                    ));
                }
                let outer_to =
                    parse_eip55_or_hex_address(&req.target_address).map_err(block_err)?;
                let safe_to = parse_eip55_or_hex_address(&stx.to).map_err(block_err)?;
                let safe_val = U256::from_canonical_dec_str(stx.value_wei.trim())?;
                let safe_data = parse_hex_bytes_strict(&stx.data_hex).map_err(block_err)?;
                if outer_to != safe_to || safe_val != value_wei || safe_data != data_bytes {
                    return Err(blocked(
                        "Safe transaction payload mismatches displayed target, value, or calldata.",
                    ));
                }
                let hashes = compute_safe_tx_hashes_pure(stx).map_err(block_err)?;
                if stx.operation == 1 && !hashes.pinned_multisend_call_only {
                    return Err(blocked(
                        "Blocked: Safe DELEGATECALL requires pinned MultiSendCallOnly v1.4.1.",
                    ));
                }
                Ok(hashes)
            })
            .transpose()?;
        let plan_jcs_sha256 = sha256_prefixed_jcs(&serde_json::json!({
            "rail": req.rail.key(),
            "op": req.operation_kind,
            "chainId": req.chain_id,
            "target": req.target_address,
            "valueWei": value_wei.to_dec_string(),
            "calldata": req.calldata_hex,
            "amount": req.amount_display,
            "safeAddress": req.safe_tx.as_ref().map(|s| s.safe_address.as_str()),
            "safeOperation": safe_operation,
            "safeNonce": req.safe_tx.as_ref().map(|s| s.nonce),
            "safeTxHash": safe_hashes.as_ref().map(|h| h.safe_tx_hash_hex.as_str()),
            "revision": req.revision,
            "policyEpoch": live_policy.policy_epoch,
        }))?;
        let approval_binding = build_approval_binding(
            &req.operation_kind,
            format!("eip155:{}:{}", req.chain_id, req.target_address),
            plan_jcs_sha256.clone(),
            req.requested_micro_usd,
            live_policy,
            format!(
                "pf-{}-r{}-g{}",
                req.rail.key(),
                req.revision,
                service_generation
            ),
            (Uuid::nil(), "local-desktop-owner".into(), Utc::now()),
        );
        let mut required_acks = Vec::new();
        if req.is_mainnet {
            required_acks.push((
                "mainnet_opt_in".into(),
                format!(
                    "Confirm live Mainnet intent on Chain {} (real funds).",
                    req.chain_id
                ),
            ));
        }
        if let Some(ref dec) = decoded_call {
            required_acks.extend(
                dec.risks
                    .iter()
                    .filter(|r| r.requires_ack)
                    .map(|r| (risk_ack_id(r.code), r.title.clone())),
            );
        }
        if required_acks.is_empty() {
            required_acks.push((
                "clear_sign_verified".into(),
                "I verified the exact recipient, amount, and privacy disclosure.".into(),
            ));
        }
        Ok(PrivateClearSignPlan {
            prepared_pool: None,
            prepared_railgun: None,
            rail: req.rail,
            operation_kind: req.operation_kind.clone(),
            revision: req.revision,
            service_generation,
            policy_epoch: live_policy.policy_epoch,
            headline: UntrustedText::new(UntrustedSource::CallerNote, &req.headline)
                .sanitized_display(),
            chain_id: req.chain_id,
            is_mainnet: req.is_mainnet,
            amount_display: if !req.amount_display.trim().is_empty() {
                req.amount_display.clone()
            } else {
                format!("{} ETH", format_exact_decimal(value_wei, 18, true))
            },
            target_display: decoded_call
                .as_ref()
                .map(|d| d.target.clone())
                .unwrap_or_else(|| req.target_address.clone()),
            decoded_call,
            safe_hashes,
            safe_operation,
            requested_micro_usd: req.requested_micro_usd,
            plan_jcs_sha256,
            approval_binding,
            required_acks,
            disclosure_note: UntrustedText::new(
                UntrustedSource::ContractLabel,
                &req.disclosure_note,
            )
            .sanitized_display(),
            honest_execution_boundary: concat!(
                "Verified locally with RFC 8785 JCS and ERC-7730 decoding. ",
                "Live broadcast requires an attached verified custody sidecar and fresh owner presence."
            )
            .into(),
            value_wei_dec: value_wei.to_dec_string(),
            calldata_hex: req.calldata_hex.clone(),
            safe_tx: req.safe_tx.clone(),
            token_symbol: req.token_symbol.clone(),
        })
    }
}

/// Reads a bounded, non-symlink STARFISH V2 archive file from disk.
pub fn read_starfish_archive_file(path: &std::path::Path) -> Result<String, String> {
    let bytes = cloak_core::storage::read_bounded_regular_file_if_present(
        path,
        cloak_core::starfish::MAX_ARCHIVE_BYTES as u64,
        "STARFISH archive",
    )
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Choose a file.".to_owned())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Locates and SHA-256-verifies a pinned sidecar binary against the bundled manifest.
pub fn locate_and_verify_sidecar_binary(
    env_var: &str,
    names: &[&str],
    data_dir: &std::path::Path,
    subdirs: &[&str],
) -> Result<std::path::PathBuf, String> {
    use cloak_core::sidecar_integrity::{
        locate_bundled_manifest, locate_installed_sidecar, verify_sidecar_against_manifest,
        verify_sidecar_before_spawn,
    };
    fn regular_file(p: &std::path::Path) -> Option<std::fs::Metadata> {
        std::fs::symlink_metadata(p)
            .ok()
            .filter(|m| !m.file_type().is_symlink() && m.is_file() && m.len() > 0)
    }
    fn valid_exec(p: &std::path::Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            regular_file(p).is_some_and(|m| {
                let mode = m.permissions().mode();
                (mode & 0o002) == 0 && (mode & 0o111) != 0
            })
        }
        #[cfg(not(unix))]
        regular_file(p).is_some()
    }
    let label = names.first().copied().unwrap_or("sidecar");
    let manifest = std::env::current_exe()
        .ok()
        .and_then(|e| locate_bundled_manifest(Some(&e)));
    let path = locate_installed_sidecar(env_var, names, subdirs, subdirs, &[], false)
        .filter(|p| regular_file(p).is_some())
        .or_else(|| {
            manifest.as_ref()?;
            subdirs.iter().find_map(|sub| {
                names
                    .iter()
                    .map(|n| data_dir.join(sub).join(n))
                    .find(|p| regular_file(p).is_some())
            })
        })
        .ok_or_else(|| {
            format!("{label} not installed (checked signed install dirs and {env_var}).")
        })?;
    let display = path.display();
    if !valid_exec(&path) {
        return Err(format!(
            "{label} at {display} is not a non-empty, owner-safe executable file."
        ));
    }
    let mp = manifest.ok_or_else(|| {
        format!(
            "{label} found at {display}, but no bundled manifest.json SHA-256 pin is available."
        )
    })?;
    verify_sidecar_against_manifest(&path, &mp)
        .and_then(|()| verify_sidecar_before_spawn(&path))
        .map_err(|e| format!("Sidecar SHA-256 verification failed for {display}: {e}"))?;
    Ok(path)
}

/// Pure service-layer backend for SEAL Sepolia (disk store, binary verification, confined worker).
pub mod seal_backend {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use cloak_core::integration_kit::TypedStore;
    use cloak_core::models::detect_system_memory_gib;
    use cloak_core::seal::{
        PROVER_MIN_HEADROOM_BYTES, SEPOLIA_DEFAULT_RPC_URL, SealAction, SealBackupReceipt,
        SealBalanceSnapshot, SealPositionSpec, registry_snapshot_with_reserved,
    };
    use cloak_core::seal_exec::{
        SealExecuteRequest, SealExecuteResult, SealSignerStatus, SealVerifiedBinary,
        cancel_active_executions, cancel_work_dir_executions, execute_confined,
        import_seal_signer_entry_in, load_seal_signer_key, prepare_owner_only_dir,
        seal_confinement_summary, seal_signer_status, verify_backup_file, verify_pinned_binary,
    };
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::sidecar_integrity::{
        env_override_binary, locate_bundled_manifest, verify_sidecar_against_manifest,
    };
    use cloak_core::trust_bundle::sha256_file_hex;
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use wallet_clear_sign_core::{U256, format_exact_decimal};

    use super::custody_bridge::probe_private_funds_tor_socks;
    use super::is_regular_non_symlink;
    use super::private_funds_policy::SealBackupGate;
    use crate::domains::runtime_packs::select_private_runtime_pack_root;
    use crate::domains::types::ServiceSnapshot;
    use crate::service::DesktopService;

    pub const QUOTE_TTL: Duration = Duration::from_secs(120);
    pub const SEAL_PACK_ID: &str = "anon_funds_seal";
    pub type ResolvedSealBinary = (SealVerifiedBinary, SealBinarySource);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SealBinarySource {
        RuntimePack,
        LocalPin,
        DevEnv,
    }

    impl SealBinarySource {
        pub const fn label(self) -> &'static str {
            match self {
                Self::RuntimePack => "Signed anon_funds_seal pack",
                Self::LocalPin => "Pinned local seal binary",
                Self::DevEnv => "Dev CLOAK_SEAL_BIN override",
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
    #[serde(rename_all = "camelCase", default)]
    pub struct SealDeploymentBackup {
        pub path: String,
        pub sha256_hex: String,
        pub mode_octal: String,
        pub verified_by_binary_sha256: String,
        pub verified_at_unix: u64,
        pub stale_reason: Option<String>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
    #[serde(rename_all = "camelCase", default)]
    pub struct SealRailDiskState {
        pub schema_version: u32,
        pub binary_path: Option<String>,
        pub binary_sha256: Option<String>,
        pub backups_by_deployment: BTreeMap<String, SealDeploymentBackup>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SealQuoteKind {
        Deposit,
        Convert,
        Withdraw,
    }

    #[derive(Debug, Clone)]
    pub struct SealBoundQuote {
        pub kind: SealQuoteKind,
        pub position_id: String,
        pub dest_position_id: Option<String>,
        pub amount_atomic: String,
        pub recipient_lower: Option<String>,
        pub quoted_out_atomic: String,
        pub min_out_atomic: String,
        pub out_decimals: u8,
        pub out_symbol: String,
        pub created_at: Instant,
    }

    impl SealBoundQuote {
        pub fn is_fresh(
            &self,
            kind: SealQuoteKind,
            pos: &str,
            dest: Option<&str>,
            amt: &str,
            recip: Option<&str>,
        ) -> bool {
            self.kind == kind
                && self.position_id.eq_ignore_ascii_case(pos)
                && self.dest_position_id.as_deref() == dest
                && self.amount_atomic == amt
                && self.recipient_lower.as_deref() == recip
                && self.created_at.elapsed() < QUOTE_TTL
        }

        fn from_action(action: &SealAction, data: &Value) -> Option<(Self, String)> {
            let (kind, pos, dst, amt, recip, meta_id, keys) = match action {
                SealAction::Deposit {
                    position,
                    amount_atomic,
                    execute: false,
                    ..
                } => (
                    SealQuoteKind::Deposit,
                    position.as_str(),
                    None,
                    amount_atomic.as_str(),
                    None,
                    position.as_str(),
                    ("shares", "minShares"),
                ),
                SealAction::Convert {
                    source,
                    destination,
                    shares,
                    execute: false,
                    ..
                } => (
                    SealQuoteKind::Convert,
                    source.as_str(),
                    Some(destination.as_str()),
                    shares.as_str(),
                    None,
                    destination.as_str(),
                    ("destinationShares", "minShares"),
                ),
                SealAction::Withdraw {
                    position,
                    shares,
                    recipient_evm,
                    execute: false,
                    ..
                } => (
                    SealQuoteKind::Withdraw,
                    position.as_str(),
                    None,
                    shares.as_str(),
                    recipient_evm.as_deref(),
                    position.as_str(),
                    ("assets", "minAssets"),
                ),
                _ => return None,
            };
            let p = find_pos(meta_id)?;
            let q = Self {
                kind,
                position_id: pos.to_owned(),
                dest_position_id: dst.map(str::to_owned),
                amount_atomic: amt.to_owned(),
                recipient_lower: recip.map(str::to_ascii_lowercase),
                quoted_out_atomic: review_str(data, keys.0)?,
                min_out_atomic: review_str(data, keys.1)?,
                out_decimals: p.decimals,
                out_symbol: p.symbol.clone(),
                created_at: Instant::now(),
            };
            let (qv, mv, lbl) = (
                fmt_atomic(&q.quoted_out_atomic, p.decimals),
                fmt_atomic(&q.min_out_atomic, p.decimals),
                pos_label(&p),
            );
            let msg = match kind {
                SealQuoteKind::Deposit => {
                    format!("Deposit quote ready: {qv} → min {mv} shares (valid 120s).")
                }
                SealQuoteKind::Convert => {
                    format!("Conversion quote ready: {qv} → min {mv} {lbl} shares (valid 120s).")
                }
                SealQuoteKind::Withdraw => {
                    format!(
                        "Withdrawal quote ready: {qv} {} (min {mv}, valid 120s).",
                        p.symbol
                    )
                }
            };
            Some((q, msg))
        }
    }

    #[derive(Clone)]
    pub enum SealJob {
        LoadDisk { manual: bool },
        PickAndPinBinary(String),
        ProvisionSigner,
        VerifyBackupFile,
        ImportWords(String),
        Exec(SealAction),
    }

    fn action_meta(action: &SealAction) -> (&'static str, bool, bool, bool) {
        use SealAction as A;
        let step = |e, a, b| (if e { a } else { b }, true, e, e);
        match action {
            A::Balance => ("Syncing Sepolia balances…", true, false, false),
            A::AccountNew { .. } => ("Creating SEAL account…", true, false, true),
            A::AccountImportWords { .. } => ("Restoring from 24 words…", true, false, false),
            A::AccountImportBackup { .. } => ("Importing encrypted backup…", true, false, false),
            A::AccountExport { .. } => ("Exporting 0600 backup…", false, false, false),
            A::PaymentImport { .. } => ("Importing payment file…", true, false, true),
            A::Deposit { execute: e, .. } => {
                step(*e, "Executing deposit…", "Quoting Sepolia deposit…")
            }
            A::Convert { execute: e, .. } => {
                step(*e, "Proving conversion…", "Quoting Cash ↔ Aave…")
            }
            A::Withdraw { execute: e, .. } => {
                step(*e, "Proving withdrawal…", "Quoting withdrawal…")
            }
            A::Consolidate { execute: e, .. } => {
                step(*e, "Consolidating notes…", "Planning consolidation…")
            }
            A::PaymentSend { execute: e, .. } => {
                step(*e, "Proving private payment…", "Checking private send…")
            }
            A::PaymentClaim { .. } => ("Claiming payment…", true, true, true),
            A::PaymentReclaim { .. } => ("Reclaiming payment…", true, true, true),
            A::RfqPrecommitment { .. } => ("Generating RFQ precommitment…", true, false, true),
            _ => ("Running SEAL action…", true, false, false),
        }
    }

    impl SealJob {
        pub fn meta(&self) -> (&'static str, bool, bool) {
            match self {
                Self::LoadDisk { .. } => ("Checking SEAL state…", false, false),
                Self::PickAndPinBinary(_) => ("Pinning local SEAL binary…", false, false),
                Self::ProvisionSigner => ("Creating Sepolia signer…", false, false),
                Self::VerifyBackupFile => ("Verifying backup file…", false, false),
                Self::ImportWords(_) => ("Restoring from 24 words…", true, false),
                Self::Exec(a) => {
                    let (l, net, lease, _) = action_meta(a);
                    (l, net, lease)
                }
            }
        }
        pub fn open_prompt(&self) -> Option<&'static str> {
            match self {
                Self::PickAndPinBinary(_) => Some("Select local seal binary"),
                Self::VerifyBackupFile => Some("Select encrypted SEAL backup"),
                Self::Exec(SealAction::AccountImportBackup { .. }) => {
                    Some("Import encrypted SEAL backup")
                }
                Self::Exec(SealAction::PaymentImport { .. }) => Some("Import SEAL payment file"),
                _ => None,
            }
        }
        pub fn is_export_backup(&self) -> bool {
            matches!(self, Self::Exec(SealAction::AccountExport { .. }))
        }
        pub fn marks_stale(&self) -> bool {
            matches!(self, Self::Exec(a) if action_meta(a).3)
        }
        fn presence_prompt(&self) -> Option<String> {
            use SealAction as A;
            match self {
                Self::ProvisionSigner => {
                    Some("Create a dedicated SEAL Sepolia signer key in Cloak.".into())
                }
                Self::ImportWords(_) => Some("Restore SEAL Sepolia account from 24 words.".into()),
                Self::Exec(a) => match a {
                    A::AccountNew { .. } => {
                        Some("Create a new SEAL Sepolia account (24 recovery words).".into())
                    }
                    A::AccountImportBackup { .. } => {
                        Some("Import encrypted SEAL backup into your Sepolia wallet.".into())
                    }
                    A::AccountExport { .. } => {
                        Some("Export encrypted 0600 SEAL Sepolia backup file.".into())
                    }
                    A::PaymentImport { .. } => {
                        Some("Import a private SEAL payment file into your Sepolia wallet.".into())
                    }
                    A::Deposit {
                        position,
                        execute: true,
                        ..
                    } => Some(format!(
                        "Execute public Sepolia deposit into {}.",
                        pos_lbl(position)
                    )),
                    A::Convert {
                        source,
                        destination,
                        execute: true,
                        ..
                    } => Some(format!(
                        "Prove and execute SEAL {} → {} conversion.",
                        pos_lbl(source),
                        pos_lbl(destination)
                    )),
                    A::Withdraw {
                        position,
                        execute: true,
                        ..
                    } => Some(format!(
                        "Prove and execute public withdrawal from {}.",
                        pos_lbl(position)
                    )),
                    A::Consolidate {
                        position,
                        execute: true,
                    } => Some(format!(
                        "Prove and consolidate SEAL notes in {}.",
                        pos_lbl(position)
                    )),
                    A::PaymentSend {
                        position,
                        direct_final,
                        execute: true,
                        ..
                    } => Some(format!(
                        "Prove and send {} SEAL payment in {}.",
                        payment_mode_label(*direct_final),
                        pos_lbl(position)
                    )),
                    A::PaymentClaim { .. } => {
                        Some("Prove and claim incoming SEAL payment on Sepolia.".into())
                    }
                    A::PaymentReclaim { .. } => {
                        Some("Prove and reclaim expired SEAL payment on Sepolia.".into())
                    }
                    A::RfqPrecommitment { position } => Some(format!(
                        "Generate SEAL RFQ precommitment for {}.",
                        pos_lbl(position)
                    )),
                    _ => None,
                },
                _ => None,
            }
        }
    }

    #[derive(Default)]
    pub struct SealJobOutcome {
        pub disk: Option<SealRailDiskState>,
        pub binary: Option<ResolvedSealBinary>,
        pub binary_note: Option<String>,
        pub signer: Option<SealSignerStatus>,
        pub balances: Option<SealBalanceSnapshot>,
        pub own_seal_address: Option<String>,
        pub recovery_words: Option<String>,
        pub quote: Option<SealBoundQuote>,
        pub dry_run_summary: Option<String>,
        pub payment_file: Option<String>,
        pub rfq_precommitment: Option<String>,
        pub status_msg: Option<String>,
        pub clear_words_draft: bool,
    }

    struct ProverLeaseGuard {
        svc: DesktopService,
        lease_id: u64,
    }
    impl Drop for ProverLeaseGuard {
        fn drop(&mut self) {
            let _ = self.svc.acknowledge_prover_quiescence(self.lease_id);
        }
    }

    pub use cloak_core::seal_exec::seal_work_dir as work_dir;
    fn disk_store(dir: &Path) -> TypedStore<SealRailDiskState> {
        TypedStore::new(work_dir(dir).join("rail-state.json"))
    }
    pub fn strip_sha(raw: &str) -> &str {
        let t = raw.trim();
        t.strip_prefix("sha256:").unwrap_or(t)
    }
    pub(super) fn short_sha256(hex: &str) -> String {
        format!("sha256:{}…", &hex[..12.min(hex.len())])
    }
    fn payment_mode_label(direct_final: bool) -> &'static str {
        if direct_final {
            "final direct"
        } else {
            "7-day reclaimable"
        }
    }
    pub fn host_ram_bytes() -> u64 {
        detect_system_memory_gib()
            .unwrap_or(16)
            .saturating_mul(1_073_741_824)
    }
    pub fn deployment_id() -> String {
        registry_snapshot_with_reserved(host_ram_bytes(), 0)
            .pins
            .deployment_id
    }
    fn find_pos(id: &str) -> Option<SealPositionSpec> {
        registry_snapshot_with_reserved(host_ram_bytes(), 0)
            .pins
            .positions
            .into_iter()
            .find(|p| p.id.eq_ignore_ascii_case(id))
    }
    fn pos_lbl(id: &str) -> String {
        find_pos(id).map_or_else(|| id.to_owned(), |p| pos_label(&p))
    }
    pub fn load_disk(dir: &Path) -> SealRailDiskState {
        disk_store(dir).load_read_only().unwrap_or_default()
    }
    pub fn confinement_summary() -> String {
        seal_confinement_summary()
    }
    pub fn cancel_active(network_only: bool) {
        let _ = cancel_active_executions(network_only);
    }
    pub fn cancel_work_dir(dir: &Path, network_only: bool) {
        let _ = cancel_work_dir_executions(&work_dir(dir), network_only);
    }
    pub fn fmt_atomic(raw: &str, dec: u8) -> String {
        U256::from_canonical_dec_str(raw.trim())
            .map_or_else(|_| raw.to_owned(), |u| format_exact_decimal(u, dec, true))
    }
    pub fn pos_label(p: &SealPositionSpec) -> String {
        format!(
            "{} {}",
            p.symbol,
            if p.mode == "aave" { "Aave" } else { "Cash" }
        )
    }
    fn review_str(d: &Value, k: &str) -> Option<String> {
        d.get("review")
            .and_then(|r| r.get(k))
            .or_else(|| d.get(k))?
            .as_str()
            .map(str::to_owned)
    }
    fn payment_addr(d: &Value) -> Option<String> {
        let s = d
            .get("paymentAddress")
            .or_else(|| d.get("account")?.get("paymentAddress"))?
            .as_str()?
            .trim();
        s.starts_with("SEAL_").then(|| s.to_owned())
    }
    fn mutate_disk(
        dir: &Path,
        f: impl FnOnce(&mut SealRailDiskState),
    ) -> Result<SealRailDiskState, String> {
        let _ = prepare_owner_only_dir(&work_dir(dir)).map_err(|e| e.message)?;
        disk_store(dir)
            .mutate_typed(
                |st| {
                    st.schema_version = 1;
                    f(st);
                    Ok((true, ()))
                },
                |e| format!("Refused symlink SEAL state file: {e}"),
                |e| format!("Cannot save SEAL state: {e}"),
            )
            .map(|(u, ())| u)
    }
    pub fn backup_gate_for(disk: &SealRailDiskState, dep: &str) -> SealBackupGate {
        let Some(b) = disk.backups_by_deployment.get(dep) else {
            return SealBackupGate::NotExported;
        };
        if b.stale_reason.is_none()
            && let Ok(v) =
                SealBackupGate::verify_with_binary(&b.verified_by_binary_sha256, &b.sha256_hex)
        {
            return v;
        }
        if !b.path.trim().is_empty() {
            SealBackupGate::ExportedUnverified {
                backup_path: b.path.clone(),
            }
        } else {
            SealBackupGate::NotExported
        }
    }
    fn verify_bin(
        path: &str,
        sha: &str,
        src: SealBinarySource,
    ) -> Result<Option<ResolvedSealBinary>, String> {
        Ok(Some((
            verify_pinned_binary(path, sha).map_err(|e| e.message)?,
            src,
        )))
    }
    fn resolve_binary(
        dir: &Path,
        disk: &SealRailDiskState,
    ) -> Result<Option<ResolvedSealBinary>, String> {
        let name = if cloak_platform::PlatformCapabilities::current().is_windows() {
            "seal.exe"
        } else {
            "seal"
        };
        let exe = std::env::current_exe().ok();
        if let Some(mp) = locate_bundled_manifest(exe.as_deref())
            && let Some(root) = select_private_runtime_pack_root(dir, exe.as_deref(), SEAL_PACK_ID)
        {
            let c = root.join(name);
            if is_regular_non_symlink(&c) && verify_sidecar_against_manifest(&c, &mp).is_ok() {
                let sha = sha256_file_hex(&c)
                    .map_err(|e| format!("Could not hash {SEAL_PACK_ID} binary: {e}"))?;
                return verify_bin(&c.to_string_lossy(), &sha, SealBinarySource::RuntimePack);
            }
        }
        fn trim_opt(o: &Option<String>) -> Option<&str> {
            o.as_deref().map(str::trim).filter(|s| !s.is_empty())
        }
        if let (Some(p), Some(sha)) = (trim_opt(&disk.binary_path), trim_opt(&disk.binary_sha256)) {
            return verify_bin(p, sha, SealBinarySource::LocalPin);
        }
        if let Some(env_bin) = env_override_binary("CLOAK_SEAL_BIN") {
            let raw = std::env::var("CLOAK_SEAL_BIN_SHA256").unwrap_or_default();
            let clean = strip_sha(&raw);
            if clean.is_empty() {
                return Err(
                    "CLOAK_SEAL_BIN is set, but CLOAK_SEAL_BIN_SHA256 is missing a 64-hex pin."
                        .into(),
                );
            }
            return verify_bin(&env_bin.to_string_lossy(), clean, SealBinarySource::DevEnv);
        }
        Ok(None)
    }
    fn need_binary(dir: &Path) -> Result<SealVerifiedBinary, String> {
        resolve_binary(dir, &load_disk(dir))?
            .map(|(b, _)| b)
            .ok_or_else(|| {
                "Install the signed anon_funds_seal pack or pin a verified local seal binary first."
                    .into()
            })
    }
    pub fn seal_fence(
        svc: &DesktopService,
        (sgen, epoch, is_net): (u64, u64, bool),
    ) -> Option<ServiceSnapshot> {
        svc.snapshot().ok().filter(|s| {
            !s.locked
                && s.private_unlocked
                && (s.service_generation, s.policy_epoch) == (sgen, epoch)
                && (!is_net
                    || (!s.offline_session_enforced
                        && s.security_profile != SecurityProfile::LocalOnly
                        && s.tor_available))
        })
    }
    fn mark_stale(dir: &Path, dep: &str, reason: &str) -> Option<SealRailDiskState> {
        mutate_disk(dir, |st| {
            if let Some(e) = st.backups_by_deployment.get_mut(dep) {
                e.stale_reason = Some(reason.to_owned());
            }
        })
        .ok()
    }
    fn record_backup(
        dir: &Path,
        dep: &str,
        rec: &SealBackupReceipt,
        sha: &str,
    ) -> Result<SealRailDiskState, String> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let entry = SealDeploymentBackup {
            path: rec.path.clone(),
            sha256_hex: rec.sha256_hex.clone(),
            mode_octal: rec.mode_octal.clone(),
            verified_by_binary_sha256: sha.to_owned(),
            verified_at_unix: ts,
            stale_reason: None,
        };
        mutate_disk(dir, |st| {
            st.backups_by_deployment.insert(dep.to_owned(), entry);
        })
    }
    fn build_exec_outcome(
        action: &SealAction,
        needs_lease: bool,
        res: SealExecuteResult,
        disk: Option<SealRailDiskState>,
    ) -> SealJobOutcome {
        let mut out = SealJobOutcome {
            disk,
            balances: res.balances,
            own_seal_address: payment_addr(&res.data),
            recovery_words: res.recovery_words,
            payment_file: res.payment_file_path,
            clear_words_draft: matches!(action, SealAction::AccountImportWords { .. }),
            ..Default::default()
        };
        if let Some((q, msg)) = SealBoundQuote::from_action(action, &res.data) {
            (out.quote, out.status_msg) = (Some(q), Some(msg));
            return out;
        }
        out.status_msg = match action {
            SealAction::Balance => {
                Some("Synced SEAL Sepolia balances and pending payments over Tor.".into())
            }
            SealAction::AccountNew { .. } => Some(
                "Created SEAL Sepolia account. Copy your 24 recovery words now and export a 0600 backup."
                    .into(),
            ),
            SealAction::AccountImportWords { .. } => Some(
                "Restored SEAL account from 24 words. Import your encrypted backup to restore memos and RFQ legs."
                    .into(),
            ),
            SealAction::AccountImportBackup { .. } => Some(
                if res.data.get("imported").and_then(Value::as_bool) == Some(false) {
                    "Backup opened, but contained no records for this Sepolia deployment (imported: false)."
                } else {
                    "Imported encrypted SEAL backup records into your Sepolia wallet."
                }
                .into(),
            ),
            SealAction::AccountExport { .. } => res.backup_receipt.map(|rec| {
                let sha = short_sha256(&rec.sha256_hex);
                format!("Exported and verified 0600 backup ({} bytes, {sha}).", rec.bytes)
            }),
            SealAction::Consolidate { position, execute: false } => find_pos(position).map(|p| {
                let n = res.data.pointer("/review/notes").and_then(Value::as_u64).unwrap_or(0);
                let sh = fmt_atomic(&review_str(&res.data, "shares").unwrap_or_default(), p.decimals);
                let s = format!("Consolidate dry-run: {n} notes ({sh} {}) ready in {}.", p.symbol, pos_label(&p));
                out.dry_run_summary = Some(s.clone());
                s
            }),
            SealAction::PaymentSend { position, direct_final, execute: false, .. } => {
                find_pos(position).map(|p| {
                    let sh = fmt_atomic(&review_str(&res.data, "shares").unwrap_or_default(), p.decimals);
                    let mode = payment_mode_label(*direct_final);
                    let s = format!("Dry-run OK: {sh} {} ({}, {mode}). No transaction broadcast.", p.symbol, pos_label(&p));
                    out.dry_run_summary = Some(s.clone());
                    s
                })
            }
            SealAction::RfqPrecommitment { position } => {
                out.rfq_precommitment = res
                    .data
                    .get("precommitmentHex")
                    .or_else(|| res.data.get("precommitment"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Some(format!(
                    "Created RFQ receiving precommitment for {}. Export an updated 0600 backup.",
                    pos_lbl(position)
                ))
            }
            SealAction::PaymentImport { .. } => {
                Some("Imported private SEAL payment file and synced balances.".into())
            }
            _ if needs_lease => {
                let sfx = res.data.get("txHash").and_then(Value::as_str).map_or_else(String::new, |h| {
                    let short = if h.len() > 18 {
                        format!("{}…{}", &h[..10], &h[h.len() - 6..])
                    } else {
                        h.to_owned()
                    };
                    format!(" (tx {short})")
                });
                Some(format!("SEAL Sepolia transaction confirmed{sfx}. Export an updated 0600 backup."))
            }
            _ => None,
        };
        out
    }

    pub async fn execute_seal_job(
        svc: DesktopService,
        job: SealJob,
        fence_key: (u64, u64, bool),
        picked_new: Option<PathBuf>,
        picked_open: Option<PathBuf>,
        backup: Option<cloak_core::credentials::NewWalletBackup>,
    ) -> Result<Option<SealJobOutcome>, String> {
        let (dir, dep, (_, is_net, needs_lease)) = (svc.data_dir(), deployment_id(), job.meta());
        let wdir = work_dir(&dir);
        let live = seal_fence(&svc, fence_key)
            .ok_or("Session or Tor policy changed; SEAL action cancelled.")?;
        let prompt = job.presence_prompt();
        if let Some(ref p) = prompt {
            svc.confirm_seal_action(p.clone(), fence_key.0).await?;
            seal_fence(&svc, fence_key).ok_or("Session changed after owner confirmation.")?;
        }
        let need_path = |p: Option<&PathBuf>, m: &'static str| {
            Ok::<_, String>(p.ok_or(m)?.to_string_lossy().into_owned())
        };
        let marks_stale = job.marks_stale();
        let (mut action, words) = match job {
            SealJob::LoadDisk { manual } => {
                let disk = load_disk(&dir);
                let signer = seal_signer_status(&dir, &wdir).ok();
                let (binary, binary_note) = match resolve_binary(&dir, &disk) {
                    Ok(b) => (b, None),
                    Err(e) => (None, Some(e)),
                };
                let status_msg = manual.then(|| {
                    let checked = chrono::Utc::now().format("%H:%M:%S UTC");
                    match (&binary, &binary_note) {
                        (Some((v, src)), _) => format!(
                            "Checked SEAL files at {checked} — verified {} binary ({}).",
                            src.label(),
                            short_sha256(&v.sha256_hex)
                        ),
                        (None, Some(note)) => {
                            format!("Checked SEAL files at {checked} — {note}")
                        }
                        (None, None) => format!(
                            "Checked SEAL files at {checked} — no verified seal binary found yet. \
                             Install the anon_funds_seal pack above or pin a local binary."
                        ),
                    }
                });
                return Ok(Some(SealJobOutcome {
                    disk: Some(disk),
                    status_msg,
                    binary,
                    binary_note,
                    signer,
                    ..Default::default()
                }));
            }
            SealJob::PickAndPinBinary(exp_sha) => {
                let path = need_path(picked_open.as_ref(), "Select a local seal binary.")?;
                let v = verify_pinned_binary(&path, &strip_sha(&exp_sha).to_ascii_lowercase())
                    .map_err(|e| e.message)?;
                let disk = mutate_disk(&dir, |st| {
                    st.binary_path = Some(v.executable_path.clone());
                    st.binary_sha256 = Some(v.sha256_hex.clone());
                })?;
                return Ok(Some(SealJobOutcome {
                    disk: Some(disk),
                    status_msg: Some(format!(
                        "Pinned verified SEAL binary ({}).",
                        short_sha256(&v.sha256_hex)
                    )),
                    binary: Some((v, SealBinarySource::LocalPin)),
                    ..Default::default()
                }));
            }
            SealJob::ProvisionSigner => {
                if seal_signer_status(&dir, &wdir)
                    .map_err(|e| e.message)?
                    .configured
                {
                    return Err(
                        "SEAL already has a signer. Back it up in Cloud → Wallet recovery.".into(),
                    );
                }
                let key = backup
                    .ok_or("Choose an encrypted backup first.")?
                    .create_signer_key(cloak_core::vault::VaultSigner::Seal)
                    .map_err(|e| e.to_string())?;
                seal_fence(&svc, fence_key).ok_or("Session changed. Keep your backup.")?;
                import_seal_signer_entry_in(&dir, &key).map_err(|e| e.message)?;
                let status = seal_signer_status(&dir, &wdir).map_err(|e| e.message)?;
                return Ok(Some(SealJobOutcome {
                    signer: Some(status),
                    status_msg: Some("SEAL signer ready · Backup verified.".into()),
                    ..Default::default()
                }));
            }
            SealJob::VerifyBackupFile => {
                let path = need_path(picked_open.as_ref(), "Select an encrypted SEAL backup.")?;
                let bin = need_binary(&dir)?;
                let rec = verify_backup_file(&path).map_err(|e| e.message)?;
                if !u32::from_str_radix(&rec.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0) {
                    return Err(format!(
                        "Refused backup (mode {}): owner-only 0600 permissions required.",
                        rec.mode_octal
                    ));
                }
                let disk = record_backup(&dir, &dep, &rec, &bin.sha256_hex)?;
                let sha = short_sha256(&rec.sha256_hex);
                return Ok(Some(SealJobOutcome {
                    disk: Some(disk),
                    status_msg: Some(format!(
                        "Verified encrypted 0600 SEAL backup ({} bytes, {sha}).",
                        rec.bytes
                    )),
                    ..Default::default()
                }));
            }
            SealJob::ImportWords(w) => (
                SealAction::AccountImportWords {
                    words_file: String::new(),
                },
                Some(w),
            ),
            SealJob::Exec(a) => (a, None),
        };
        let bin = need_binary(&dir)?;
        let Some((_, key)) = load_seal_signer_key(&dir, &wdir).map_err(|e| e.message)? else {
            return Err("Create a dedicated SEAL Sepolia signer in Overview first.".into());
        };
        let tor_proxy = is_net
            .then(|| {
                probe_private_funds_tor_socks(&dir)
                    .ok_or("Cloak's isolated Tor SOCKS transport is not reachable.")
            })
            .transpose()?;
        let _guard = needs_lease
            .then(|| {
                svc.acquire_prover_lease("seal-prover", PROVER_MIN_HEADROOM_BYTES)
                    .map(|l| ProverLeaseGuard {
                        svc: svc.clone(),
                        lease_id: l.lease_id,
                    })
                    .map_err(|e| e.to_string())
            })
            .transpose()?;
        let reserved = svc.prover_reserved_bytes().saturating_sub(if needs_lease {
            PROVER_MIN_HEADROOM_BYTES
        } else {
            0
        });
        let bkp_dest = matches!(action, SealAction::AccountExport { .. })
            .then(|| {
                need_path(
                    picked_new.as_ref(),
                    "Choose a destination for the 0600 SEAL backup.",
                )
            })
            .transpose()?;
        match &mut action {
            SealAction::AccountImportBackup { input_path } => {
                *input_path = need_path(picked_open.as_ref(), "Select a SEAL backup file.")?;
            }
            SealAction::PaymentImport { input_path } => {
                *input_path = need_path(picked_open.as_ref(), "Select a SEAL payment file.")?;
            }
            _ => {}
        }
        let mk_req = |act, recovery_words, backup_dest_path, touch_id_confirmed, timeout| {
            SealExecuteRequest {
                action: act,
                binary_path: bin.executable_path.clone(),
                expected_binary_sha256: bin.sha256_hex.clone(),
                work_dir: wdir.to_string_lossy().into_owned(),
                security_profile: live.security_profile,
                offline_session_enforced: live.offline_session_enforced,
                tor_socks_proxy: tor_proxy.clone(),
                rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
                signer_key_hex: Some(key.as_str().to_owned()),
                recovery_words,
                backup_dest_path,
                touch_id_confirmed,
                host_ram_bytes: Some(host_ram_bytes()),
                active_governor_bytes: Some(reserved),
                timeout_secs: Some(timeout),
            }
        };
        let rt = svc.runtime_bridge().handle().clone();
        let req = mk_req(
            action.clone(),
            words,
            bkp_dest,
            prompt.is_some(),
            if needs_lease { 180 } else { 90 },
        );
        let res = match rt
            .spawn(execute_confined(req))
            .await
            .map_err(|_| "SEAL worker task panicked.")?
        {
            Ok(r) => r,
            Err(e) => {
                if e.code == "seal_post_broadcast_error" {
                    let _ = mark_stale(
                        &dir,
                        &dep,
                        "Post-broadcast interruption — export a fresh 0600 backup.",
                    );
                }
                return Err(e.message);
            }
        };
        let mut own_addr = payment_addr(&res.data);
        if matches!(action, SealAction::Balance)
            && own_addr.is_none()
            && seal_fence(&svc, fence_key).is_some()
            && let Ok(Ok(r)) = rt
                .spawn(execute_confined(mk_req(
                    SealAction::AccountAddress,
                    None,
                    None,
                    false,
                    45,
                )))
                .await
        {
            own_addr = payment_addr(&r.data);
        }
        let updated_disk = if let Some(ref rec) = res.backup_receipt {
            record_backup(&dir, &dep, rec, &bin.sha256_hex).ok()
        } else if res.broadcast_attempted || marks_stale {
            mark_stale(
                &dir,
                &dep,
                "Activity occurred after last export — export a fresh 0600 backup.",
            )
        } else {
            None
        };
        let mut out = build_exec_outcome(&action, needs_lease, res, updated_disk);
        if out.own_seal_address.is_none() {
            out.own_seal_address = own_addr;
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod n2_to_n5_wallet_correctness_tests {
    use super::*;
    use crate::ledger::{ActivityOutcome, ClearSignActivityRecord, clear_sign_proposal_id};
    use tempfile::TempDir;
    use wallet_clear_sign_core::{
        FreshnessStatus, PrivacyContext, amount::PrecisionProvenance, fixtures,
    };

    fn make_amt(chain: &str, asset: &str, val: &str) -> AssetAmount {
        AssetAmount::new(
            chain,
            asset,
            Some(asset.into()),
            val,
            6,
            PrecisionProvenance::VerifiedFixture,
        )
        .unwrap()
    }

    fn make_pos(account: &str, chain: &str, asset: &str, val: &str) -> Position {
        Position {
            account_id: account.into(),
            privacy_context: PrivacyContext::Public,
            observed: make_amt(chain, asset, val),
            observed_source: "test".into(),
            observed_block_ref: "b1".into(),
            freshness: FreshnessStatus::Fresh,
            holds: Vec::new(),
            valuation: None,
        }
    }

    fn make_transfer_plan(
        proposal_id: &str,
        account_id: &str,
        submitting: Option<&str>,
        amount: &str,
        fee: Option<&str>,
    ) -> ReviewPlanV1 {
        let mut plan = fixtures::fixture_p3_simulated_confirm();
        plan.proposal_id = proposal_id.into();
        plan.account_id = account_id.into();
        plan.submitting_account = submitting.map(str::to_owned);
        plan.chain_context.caip2 = "eip155:1".into();
        plan.semantics = ReviewSemantics::EvmTransfer {
            from_label: account_id.into(),
            from_address: "0x1111111111111111111111111111111111111111".into(),
            to_label: "bob".into(),
            to_address: "0x2222222222222222222222222222222222222222".into(),
            token_contract: None,
            amount: make_amt("eip155:1", "erc20:usdc", amount),
        };
        plan.max_fees = fee
            .map(|f| vec![make_amt("eip155:1", "native:eth", f)])
            .unwrap_or_default();
        plan
    }

    #[test]
    fn n2_clear_sign_outcomes_persist_across_reopen_and_distinguish_same_revision_plans() {
        let dir = TempDir::new().unwrap();
        let p_a = clear_sign_proposal_id(1, "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let p_b = clear_sign_proposal_id(1, "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        assert_ne!(p_a, p_b);

        let rec = ClearSignActivityRecord {
            attempt_id: format!("att-pf-r1-{}", Uuid::new_v4().simple()),
            proposal_id: p_a.clone(),
            rail_key: "NativeSignerDefi".into(),
            headline: "Revoke USDC".into(),
            detail: "0x1234 · Chain 1 · Broadcast · Receipt pending".into(),
            amount_display: "0 USDC".into(),
            outcome: ActivityOutcome::from_stage("submitted", false),
            tx_hash: Some("0x1234".into()),
            updated_at: Utc::now().to_rfc3339(),
        };
        {
            let svc = DesktopService::open_production(dir.path(), None).unwrap();
            svc.record_clear_sign_outcome(&rec).unwrap();
        }
        let reopened = DesktopService::open_production(dir.path(), None).unwrap();
        let loaded = reopened.list_clear_sign_outcomes();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].proposal_id, p_a);
        assert_eq!(loaded[0].outcome, ActivityOutcome::Submitted);
        assert_ne!(loaded[0].outcome.label(), "Dry-run only");
    }

    #[test]
    fn n3_settlement_and_reorg_touch_only_bound_account_and_third_party_gas_payer() {
        let plan = make_transfer_plan("prop-1", "acct-a", Some("acct-gas"), "10", Some("5"));
        let mut positions = vec![
            make_pos("acct-a", "eip155:1", "erc20:usdc", "100"),
            make_pos("acct-b", "eip155:1", "erc20:usdc", "50"),
            make_pos("acct-gas", "eip155:1", "native:eth", "20"),
            make_pos("acct-b", "eip155:1", "native:eth", "30"),
        ];
        let mut res = reserve_holds_for_plan(&plan, "att-1", &positions).unwrap();
        assert_eq!(res.touched_positions.len(), 2);
        for tp in &res.touched_positions {
            let slot = positions
                .iter_mut()
                .find(|p| p.account_id == tp.account_id && p.observed.same_asset(&tp.observed))
                .unwrap();
            *slot = tp.clone();
        }
        // Settle principal 10 and actual fee 3 (not 5).
        let p_amt = res.held_positions[0].reserved_amount.clone();
        apply_settled_deduction_exact(&mut positions, &mut res.held_positions[0], &p_amt).unwrap();
        let fee_actual = make_amt("eip155:1", "native:eth", "3");
        apply_settled_deduction_exact(&mut positions, &mut res.held_positions[1], &fee_actual)
            .unwrap();
        assert_eq!(positions[0].observed.atomic_decimal, "90");
        assert_eq!(positions[1].observed.atomic_decimal, "50");
        assert!(positions[1].holds.is_empty());
        assert_eq!(positions[2].observed.atomic_decimal, "17");
        assert_eq!(positions[3].observed.atomic_decimal, "30");

        // Reorg restores exact settled amounts (100 and 20) with UnknownOutcome holds on A/gas only.
        restore_reorged_hold_exact(&mut positions, &mut res.held_positions[0], "att-1").unwrap();
        restore_reorged_hold_exact(&mut positions, &mut res.held_positions[1], "att-1").unwrap();
        assert_eq!(positions[0].observed.atomic_decimal, "100");
        assert_eq!(positions[1].observed.atomic_decimal, "50");
        assert!(positions[1].holds.is_empty());
        assert_eq!(positions[2].observed.atomic_decimal, "20");

        // Reconfirm twice -> idempotent, A stays 90 (not 80!).
        for _ in 0..2 {
            apply_settled_deduction_exact(&mut positions, &mut res.held_positions[0], &p_amt)
                .unwrap();
        }
        assert_eq!(positions[0].observed.atomic_decimal, "90");
        assert_eq!(positions[1].observed.atomic_decimal, "50");

        // Missing hold must error rather than guess a deduction.
        let mut bogus = HeldPositionBinding {
            hold_id: "hold-missing".into(),
            account_id: "acct-b".into(),
            chain_ref: "eip155:1".into(),
            asset_id: "erc20:usdc".into(),
            role: HoldEffectRole::Principal,
            reserved_amount: make_amt("eip155:1", "erc20:usdc", "10"),
            settled_amount: None,
        };
        let err = apply_settled_deduction_exact(
            &mut positions,
            &mut bogus,
            &make_amt("eip155:1", "erc20:usdc", "10"),
        )
        .unwrap_err();
        assert!(matches!(err, ServiceError::AccountingInconsistency(_)));
        assert_eq!(positions[1].observed.atomic_decimal, "50");

        // Allowance change alone produces zero principal debit.
        let mut allow_plan = fixtures::fixture_p1_rev7();
        allow_plan.max_fees.clear();
        allow_plan.semantics = ReviewSemantics::EvmAllowanceChange {
            owner_address: "0x1111111111111111111111111111111111111111".into(),
            token_contract: "0x3333333333333333333333333333333333333333".into(),
            spender_address: "0x4444444444444444444444444444444444444444".into(),
            spender_label: None,
            current_allowance: None,
            requested_allowance: make_amt("eip155:1", "erc20:usdc", "1000"),
            remaining_rights_summary: "1000".into(),
            is_unlimited: false,
        };
        let allow_res = reserve_holds_for_plan(&allow_plan, "att-allow", &[]).unwrap();
        assert!(allow_res.principal.is_none());
        assert!(allow_res.held_positions.is_empty());
    }

    #[test]
    fn n4_concurrent_distinct_proposals_cannot_double_reserve_and_nonces_are_per_account() {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        let initial_positions = vec![
            make_pos("acct-a", "eip155:1", "erc20:usdc", "10"),
            make_pos("acct-b", "eip155:1", "erc20:usdc", "50"),
        ];
        {
            svc.inner
                .lock()
                .unwrap()
                .ledger
                .save_positions(&initial_positions)
                .unwrap();
        }
        let p1 = make_transfer_plan("q1", "acct-a", None, "7", None);
        let p2 = make_transfer_plan("q2", "acct-a", None, "7", None);
        let p3 = make_transfer_plan("q3", "acct-b", None, "5", None);
        assert!(estimate_plan_micro_usd(&p1, &initial_positions).is_none());
        for (id, plan) in [("q1", &p1), ("q2", &p2), ("q3", &p3)] {
            svc.admit_proposal("caller", id, plan.clone(), id).unwrap();
        }
        let mut g = svc.inner.lock().unwrap();
        let ledger = &mut g.ledger;
        let meta0 = ledger.load_meta().unwrap();
        // Both read snapshot 10 before either commits.
        let r1 = reserve_holds_for_plan(&p1, "att-q1", &initial_positions).unwrap();
        let r2 = reserve_holds_for_plan(&p2, "att-q2", &initial_positions).unwrap();
        let mut meta1 = meta0.clone();
        meta1.accounting_revision += 1;
        let mk_att =
            |aid: &str, pid: &str, nonce: u64, held: Vec<HeldPositionBinding>| AttemptRecord {
                attempt_id: aid.into(),
                proposal_id: pid.into(),
                revision: 1,
                attempt_index: 1,
                stage: "authorized".into(),
                worker_session_gen: 1,
                worker_opaque_ref: None,
                expected_tx_refs: Vec::new(),
                tx_observations: Vec::new(),
                reserved_principal: None,
                reserved_fee: None,
                actual_fee: None,
                held_positions: held,
                chain_instance_gen: "g1".into(),
                nonce_allocated: Some(nonce),
                rpc_caller_disconnected: false,
                last_error: None,
                created_at: Utc::now().to_rfc3339(),
                updated_at: Utc::now().to_rfc3339(),
            };
        let n1 = ledger
            .next_nonce_for_account("acct-a", "eip155:1", 1)
            .unwrap();
        let a1 = mk_att("att-q1", "q1", n1, r1.held_positions);
        let c1 = AuthorizeAttemptCommit {
            proposal_id: "q1",
            expected_revision: 1,
            expected_accounting_revision: meta0.accounting_revision,
            winner_id: "w1",
            acks: &BTreeSet::new(),
            binding_json: "{}",
            decision_signing_sha256: "sig1",
            attempt: &a1,
            updated_positions: &r1.touched_positions,
            updated_meta: &meta1,
        };
        assert_eq!(
            ledger.commit_authorize_attempt_cas(&c1).unwrap().0,
            AuthorizeCommitOutcome::Committed
        );
        // Second proposal using stale accounting_revision gets AccountingConflict, not clobber!
        let a2 = mk_att("att-q2", "q2", n1, r2.held_positions);
        let c2 = AuthorizeAttemptCommit {
            proposal_id: "q2",
            expected_revision: 1,
            expected_accounting_revision: meta0.accounting_revision,
            winner_id: "w2",
            acks: &BTreeSet::new(),
            binding_json: "{}",
            decision_signing_sha256: "sig2",
            attempt: &a2,
            updated_positions: &r2.touched_positions,
            updated_meta: &meta1,
        };
        assert_eq!(
            ledger.commit_authorize_attempt_cas(&c2).unwrap().0,
            AuthorizeCommitOutcome::AccountingConflict
        );
        // Recomputing q2 against live positions fails InsufficientBalance (only 3 left).
        let live = ledger.list_positions().unwrap();
        assert!(matches!(
            reserve_holds_for_plan(&p2, "att-q2", &live),
            Err(ServiceError::InsufficientBalance { .. })
        ));
        // Nonces are per-account: acct-a advances to 2, acct-b starts independently at 1.
        assert_eq!(
            ledger
                .next_nonce_for_account("acct-a", "eip155:1", 1)
                .unwrap(),
            2
        );
        assert_eq!(
            ledger
                .next_nonce_for_account("acct-b", "eip155:1", 1)
                .unwrap(),
            1
        );
    }

    #[test]
    fn n5_partial_multi_tx_polls_missing_fee_and_zcash_expiry_reconcile_honestly() {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        let plan = make_transfer_plan("pm", "acct-a", None, "40", Some("50"));
        svc.admit_proposal("caller", "idem-pm", plan.clone(), "req-pm")
            .unwrap();
        let init_pos = vec![
            make_pos("acct-a", "eip155:1", "erc20:usdc", "100"),
            make_pos("acct-a", "eip155:1", "native:eth", "200"),
        ];
        let res = reserve_holds_for_plan(&plan, "att-pm", &init_pos).unwrap();
        let mut att_pos = init_pos.clone();
        for tp in &res.touched_positions {
            let slot = att_pos
                .iter_mut()
                .find(|p| p.account_id == tp.account_id && p.observed.same_asset(&tp.observed))
                .unwrap();
            *slot = tp.clone();
        }
        {
            let mut g = svc.inner.lock().unwrap();
            let att = AttemptRecord {
                attempt_id: "att-pm".into(),
                proposal_id: "pm".into(),
                revision: 1,
                attempt_index: 1,
                stage: "submitted".into(),
                worker_session_gen: 1,
                worker_opaque_ref: None,
                expected_tx_refs: vec!["0xaaa".into(), "0xbbb".into()],
                tx_observations: Vec::new(),
                reserved_principal: res.principal,
                reserved_fee: res.fee,
                actual_fee: None,
                held_positions: res.held_positions,
                chain_instance_gen: "g1".into(),
                nonce_allocated: Some(1),
                rpc_caller_disconnected: false,
                last_error: None,
                created_at: Utc::now().to_rfc3339(),
                updated_at: Utc::now().to_rfc3339(),
            };
            g.ledger
                .upsert_attempt_and_positions(&att, &att_pos, Some("authorized"), "test", "seed")
                .unwrap();
        }
        let obs_a_conf = TxObservation {
            tx_ref: "0xaaa".into(),
            status: TxStatus::Confirmed,
            status_message: "ok".into(),
            block_ref: Some("10".into()),
            fee_charged: None,
            principal_settled: true,
            receipt_verified: true,
        };
        // A-only & duplicate A must NOT confirm when 0xbbb is still missing!
        for _ in 0..2 {
            let proj = svc
                .apply_observations_and_reconcile("att-pm", vec![obs_a_conf.clone()], None)
                .unwrap();
            assert_eq!(proj.operation.unwrap().execution_stage, "submitted");
        }
        // B-only confirmed with NO fee -> principal 40 settles (60 left), fee hold stays UnknownOutcome!
        let obs_b_conf = TxObservation {
            tx_ref: "0xbbb".into(),
            status: TxStatus::Confirmed,
            status_message: "ok".into(),
            block_ref: Some("11".into()),
            fee_charged: None,
            principal_settled: true,
            receipt_verified: true,
        };
        let proj = svc
            .apply_observations_and_reconcile("att-pm", vec![obs_b_conf.clone()], None)
            .unwrap();
        let op = proj.operation.unwrap();
        assert_eq!(op.execution_stage, "confirmed");
        assert_eq!(op.transactions.len(), 2);
        let pos_after_b = svc.inner.lock().unwrap().ledger.list_positions().unwrap();
        assert_eq!(pos_after_b[0].observed.atomic_decimal, "60");
        assert_eq!(pos_after_b[1].observed.atomic_decimal, "200");
        assert_eq!(pos_after_b[1].holds[0].kind, HoldKind::UnknownOutcome);

        // Stale lower-rank poll for A cannot downgrade Confirmed.
        let obs_a_stale = TxObservation {
            tx_ref: "0xaaa".into(),
            status: TxStatus::Submitted,
            status_message: "stale".into(),
            block_ref: None,
            fee_charged: None,
            principal_settled: false,
            receipt_verified: false,
        };
        let proj_stale = svc
            .apply_observations_and_reconcile("att-pm", vec![obs_a_stale], None)
            .unwrap();
        assert_eq!(proj_stale.operation.unwrap().execution_stage, "confirmed");

        // Actual fee 15 arrives on B -> settles exact 15 (200 -> 185), NOT reserved 50!
        let mut obs_b_fee = obs_b_conf;
        obs_b_fee.fee_charged = Some(make_amt("eip155:1", "native:eth", "15"));
        let _ = svc
            .apply_observations_and_reconcile("att-pm", vec![obs_b_fee], None)
            .unwrap();
        let pos_after_fee = svc.inner.lock().unwrap().ledger.list_positions().unwrap();
        assert_eq!(pos_after_fee[0].observed.atomic_decimal, "60");
        assert_eq!(pos_after_fee[1].observed.atomic_decimal, "185");
        assert!(pos_after_fee[1].holds.is_empty());

        // Zcash expiry releases holds with zero deduction.
        let zplan = make_transfer_plan("pz", "acct-z", None, "25", Some("10"));
        svc.admit_proposal("caller", "idem-pz", zplan.clone(), "req-pz")
            .unwrap();
        let zinit = vec![
            make_pos("acct-z", "eip155:1", "erc20:usdc", "100"),
            make_pos("acct-z", "eip155:1", "native:eth", "50"),
        ];
        let zres = reserve_holds_for_plan(&zplan, "att-pz", &zinit).unwrap();
        {
            let mut g = svc.inner.lock().unwrap();
            let zatt = AttemptRecord {
                attempt_id: "att-pz".into(),
                proposal_id: "pz".into(),
                revision: 1,
                attempt_index: 1,
                stage: "submitted".into(),
                worker_session_gen: 1,
                worker_opaque_ref: None,
                expected_tx_refs: vec!["ztx1".into()],
                tx_observations: Vec::new(),
                reserved_principal: zres.principal,
                reserved_fee: zres.fee,
                actual_fee: None,
                held_positions: zres.held_positions,
                chain_instance_gen: "g1".into(),
                nonce_allocated: Some(1),
                rpc_caller_disconnected: false,
                last_error: None,
                created_at: Utc::now().to_rfc3339(),
                updated_at: Utc::now().to_rfc3339(),
            };
            g.ledger
                .upsert_attempt_and_positions(
                    &zatt,
                    &zres.touched_positions,
                    Some("authorized"),
                    "test",
                    "seed",
                )
                .unwrap();
        }
        let zexp = TxObservation {
            tx_ref: "ztx1".into(),
            status: TxStatus::Expired,
            status_message: "expired".into(),
            block_ref: None,
            fee_charged: None,
            principal_settled: false,
            receipt_verified: true,
        };
        let zproj = svc
            .apply_observations_and_reconcile("att-pz", vec![zexp], None)
            .unwrap();
        assert_eq!(zproj.operation.unwrap().execution_stage, "expired");
        let zpos = svc.inner.lock().unwrap().ledger.list_positions().unwrap();
        let za_u = zpos
            .iter()
            .find(|p| p.account_id == "acct-z" && p.observed.asset_id == "erc20:usdc")
            .unwrap();
        let za_e = zpos
            .iter()
            .find(|p| p.account_id == "acct-z" && p.observed.asset_id == "native:eth")
            .unwrap();
        assert_eq!(za_u.observed.atomic_decimal, "100");
        assert!(za_u.holds.is_empty());
        assert_eq!(za_e.observed.atomic_decimal, "50");
        assert!(za_e.holds.is_empty());
    }

    #[test]
    fn private_rail_specs_keep_plain_human_summaries_and_rich_agent_context() {
        let banned = [
            "fail-closed",
            "fail closed",
            "failing closed",
            "0600",
            "mod-97",
            "oauth pkce",
            "eip-8141",
            "eip-8182",
            "createx",
        ];
        for spec in private_funds_policy::PRIVATE_RAIL_SPECS {
            assert!(!spec.summary.trim().is_empty(), "{}", spec.key);
            assert!(!spec.agent_context.trim().is_empty(), "{}", spec.key);
            let lower = spec.summary.to_ascii_lowercase();
            for term in banned {
                assert!(
                    !lower.contains(term),
                    "rail `{}` summary contains internal jargon `{term}`: {}",
                    spec.key,
                    spec.summary
                );
            }
        }
    }
}
