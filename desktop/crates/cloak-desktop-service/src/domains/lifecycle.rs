//! Lifecycle teardown, clipboard guard, progress coalescing, and `MemoryGovernor` prover leases.

use chrono::Utc;
use cloak_core::memory_governor::{LeasePriority, Preemptibility, WorkLeaseKind};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::{CURRENT_WALLET_TERMS_VERSION, CloakConfig};
use cloak_core::storage::{reject_symlink_path, with_file_lock};
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::domains::door_gateway::{DoorLifecycleAction, load_readonly_cloak_config};
use crate::domains::types::{
    LifecycleEvent, PresenceEvidence, ProverLeaseHandle, ServiceError, ServiceEvent,
    ServiceEventKind, TeardownAck,
};
use crate::domains::wallet_review::custody_bridge::{OWNED_CLIPBOARD_MARKER, wipe_string};
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::{
    DesktopService, ServiceInner, broadcast_event, profile_to_wire, wire_to_profile,
};
use uuid::Uuid;

struct OsAuthInProgressGuard<'a> {
    service: &'a DesktopService,
    armed: bool,
}

impl<'a> OsAuthInProgressGuard<'a> {
    fn new(service: &'a DesktopService) -> Self {
        Self {
            service,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OsAuthInProgressGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut g) = self.service.inner.lock() {
            g.os_auth_in_progress = false;
            g.broadcast_presence();
        }
    }
}

impl ServiceInner {
    pub(super) fn broadcast_current(&mut self, kind: ServiceEventKind) {
        let event = ServiceEvent {
            seq: self.ledger.last_audit_seq().unwrap_or(0),
            service_generation: self.meta.service_generation,
            kind,
        };
        broadcast_event(self, event);
    }

    fn broadcast_presence(&mut self) {
        self.broadcast_current(ServiceEventKind::LifecycleChanged {
            locked: self.meta.locked,
            reason: self.meta.lock_reason.clone(),
            os_auth_in_progress: self.os_auth_in_progress,
        });
    }

    fn audit_system(&mut self, kind: &str, message: &str) {
        let _ = self.ledger.record_audit("system", 0, kind, message);
    }

    fn save_lifecycle_meta(&mut self) -> Result<(), ServiceError> {
        self.ledger.save_meta(&self.meta)?;
        self.ledger_was_fresh = false;
        if let Some(rt) = self.door_gateway.get() {
            rt.pause_save_pending.store(false, Ordering::Release);
        }
        Ok(())
    }

    pub(crate) fn abort_monerium_loopback(&mut self) {
        if let Some(handle) = self.monerium_loopback_task.take() {
            handle.abort();
        }
    }

    fn invalidate_presence(&mut self) {
        self.boundless_verified = None;
        self.presence_lock_epoch = self.presence_lock_epoch.saturating_add(1);
        self.pending_presence_nonces.clear();
        self.monerium_prod_unlocked_fence = None;
        self.abort_monerium_loopback();
    }

    fn unlock_session(&mut self) -> Result<(), ServiceError> {
        self.meta.locked = false;
        self.meta.lock_reason = None;
        self.meta.service_generation = self.meta.service_generation.saturating_add(1);
        self.invalidate_presence();
        self.save_lifecycle_meta()?;
        let live_gen = self.meta.service_generation;
        self.audit_system(
            "session_unlocked",
            &format!("Fresh authorized session started at gen {live_gen}."),
        );
        Ok(())
    }

    fn claimed_attempt_ids(&self) -> Result<Vec<String>, ServiceError> {
        Ok(self
            .ledger
            .list_attempts()?
            .into_iter()
            .filter(|attempt| {
                matches!(
                    attempt.stage.as_str(),
                    "dispatch_claimed" | "submitted" | "outcome_unknown"
                )
            })
            .map(|attempt| attempt.attempt_id)
            .collect())
    }
}

impl DesktopService {
    pub fn set_owned_clipboard_secret(
        &self,
        mut token: Option<String>,
    ) -> Result<(), ServiceError> {
        let marker = token.is_some().then(|| OWNED_CLIPBOARD_MARKER.to_owned());
        if let Some(ref mut raw) = token {
            wipe_string(raw);
        }
        drop(token);
        let mut g = self.inner.lock().expect("service lock");
        g.meta.owned_clipboard_token = marker;
        g.ledger.save_meta(&g.meta)?;
        Ok(())
    }

    /// Publishes high-rate coalesced progress while rejecting stale generations.
    pub fn publish_progress(&self, proposal_id: &str, percent: u8, generation: u64) -> bool {
        let mut g = self.inner.lock().expect("service lock");
        if generation < g.meta.service_generation {
            return false;
        }
        g.broadcast_current(ServiceEventKind::ProgressCoalesced {
            proposal_id: proposal_id.to_owned(),
            percent: percent.min(100),
            generation,
        });
        true
    }

    pub(super) fn presence_authorized(&self, inner: &ServiceInner, evidence: &PresenceEvidence) -> bool {
        evidence.is_authorized_for(
            self.owner_principal_id,
            &self.device_id,
            inner.meta.service_generation,
            inner.presence_lock_epoch,
            inner.fixture_mode,
        )
    }

    /// Runs OS owner presence verification off any service lock and issues a fresh,
    /// generation-fenced `PresenceEvidence` token on success.
    ///
    /// Never blocks while holding `self.inner.lock()`, and discards stale verifications if the
    /// session generation advances while the OS prompt is open.
    pub fn request_owner_presence(
        &self,
        reason: &str,
        expected_generation: u64,
    ) -> Result<PresenceEvidence, ServiceError> {
        let start_lock_epoch = {
            let mut g = self.inner.lock().expect("service lock");
            if g.os_auth_in_progress {
                return Err(ServiceError::PresenceFailed(
                    "Owner authentication is already in progress.".into(),
                ));
            }
            if g.meta.service_generation != expected_generation {
                return Err(ServiceError::PresenceFailed(format!(
                    "Session changed before owner authentication started (expected gen {expected_generation}, live gen {}).",
                    g.meta.service_generation
                )));
            }
            #[cfg(any(test, feature = "fixture-pilot"))]
            if g.fixture_mode {
                return Ok(PresenceEvidence::simulated_verified(expected_generation));
            }
            g.os_auth_in_progress = true;
            g.broadcast_presence();
            g.presence_lock_epoch
        };

        let mut panic_guard = OsAuthInProgressGuard::new(self);
        let nonce = Uuid::new_v4().to_string();
        let principal_str = self.owner_principal_id.to_string();
        let auth_res = self.owner_presence_auth.verify_presence_evidence(
            &principal_str,
            &self.device_id,
            reason,
            expected_generation,
            &nonce,
        );
        panic_guard.disarm();

        let mut g = self.inner.lock().expect("service lock");
        g.os_auth_in_progress = false;
        let live_gen = g.meta.service_generation;
        let live_lock_epoch = g.presence_lock_epoch;
        let outcome = match auth_res {
            Ok(payload)
                if !payload.verified
                    || payload.auth_generation != live_gen
                    || live_lock_epoch != start_lock_epoch
                    || payload.nonce != nonce =>
            {
                g.audit_system(
                    "stale_os_auth_discarded",
                    &format!(
                        "Discarded stale OS presence for gen {} (live gen {live_gen}).",
                        payload.auth_generation
                    ),
                );
                Err(ServiceError::PresenceFailed(format!(
                    "Owner authentication completed for stale session gen {} (live gen {live_gen}).",
                    payload.auth_generation
                )))
            }
            Ok(payload) => {
                let evidence = PresenceEvidence::from_platform_payload(
                    self.owner_principal_id,
                    &self.device_id,
                    &nonce,
                    live_lock_epoch,
                    payload,
                );
                if self.presence_authorized(&g, &evidence) {
                    if g.pending_presence_nonces.len() >= 32 {
                        g.pending_presence_nonces.clear();
                    }
                    g.pending_presence_nonces.insert(evidence.nonce.clone());
                    Ok(evidence)
                } else {
                    Err(ServiceError::PresenceFailed(
                        "Owner presence evidence was not valid for this session.".into(),
                    ))
                }
            }
            Err(err) => {
                g.audit_system(
                    "os_presence_failed",
                    &format!("Owner presence check did not verify: {err}"),
                );
                Err(ServiceError::PresenceFailed(err.to_string()))
            }
        };

        g.broadcast_presence();
        outcome
    }

    /// Launches OS owner presence verification on the background blocking pool and returns
    /// a one-shot `smol::channel::Receiver` so GPUI callers never block the UI thread.
    pub fn request_owner_presence_async(
        &self,
        reason: impl Into<String>,
        expected_generation: u64,
    ) -> smol::channel::Receiver<Result<PresenceEvidence, ServiceError>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        let prompt = reason.into();
        self.runtime_bridge().handle().spawn_blocking(move || {
            let res = svc
                .get()
                .request_owner_presence(&prompt, expected_generation);
            let _ = tx.send_blocking(res);
        });
        rx
    }

    /// Use the same one-use system confirmation as other owner-reviewed actions.
    pub async fn confirm_visa_publication(&self, generation: u64) -> Result<(), String> {
        // Finish consuming the one-use evidence even if the window closes during the OS prompt.
        let handle = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge()
            .handle()
            .spawn_blocking(move || {
                let service = handle.get();
                let evidence = service
                    .request_owner_presence(
                        "Publish the reviewed Visa task submission with a 0 OUSD limit.",
                        generation,
                    )
                    .map_err(|_| "Owner confirmation did not complete. Nothing was submitted.")?;
                let mut g = service.inner.lock().expect("service lock");
                let consumed = g.pending_presence_nonces.remove(&evidence.nonce);
                if consumed
                    && !g.meta.locked
                    && !g.fixture_mode
                    && service.presence_authorized(&g, &evidence)
                {
                    Ok(())
                } else {
                    Err("Session changed. Review the submission again.".to_owned())
                }
            })
            .await
            .map_err(|_| "Owner confirmation was interrupted.")?
    }

    /// One-use OS Owner Presence check for confined SEAL actions (Touch ID / Windows Hello / Polkit).
    pub async fn confirm_seal_action(&self, prompt: String, generation: u64) -> Result<(), String> {
        let handle = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge()
            .handle()
            .spawn_blocking(move || {
                let service = handle.get();
                let evidence = service
                    .request_owner_presence(&prompt, generation)
                    .map_err(|_| "Owner confirmation did not complete. Nothing was executed.")?;
                let mut g = service.inner.lock().expect("service lock");
                let consumed = g.pending_presence_nonces.remove(&evidence.nonce);
                if consumed
                    && !g.meta.locked
                    && !g.fixture_mode
                    && service.presence_authorized(&g, &evidence)
                {
                    Ok(())
                } else {
                    Err("Session changed. Start the SEAL action again.".to_owned())
                }
            })
            .await
            .map_err(|_| "Owner confirmation was interrupted.")?
    }

    /// Retry only the save. A newer Resume must never be undone by an old Retry.
    pub fn retry_door_pause_save(&self) -> Result<(), ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::Locked("Unlock Cloak to save Pause.".into()));
        }
        if g.meta.apps_paused
            && g.door_gateway
                .get()
                .is_some_and(|rt| rt.pause_save_pending.load(Ordering::Acquire))
        {
            g.save_lifecycle_meta()?;
            g.broadcast_presence();
        }
        Ok(())
    }

    /// Side-effect-free read of persisted self-custodial wallet terms acceptance.
    pub fn visa_terms_accepted_readonly(&self) -> bool {
        let dir = self.data_dir();
        let ro = {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked || g.fixture_mode {
                return false;
            }
            g.readonly_host_dir.clone()
        };
        load_readonly_cloak_config(&dir, ro.as_deref()).wallet_terms_accepted()
    }

    /// Field-scoped persistence for wallet terms acceptance (never across an await).
    pub fn set_visa_terms_accepted(&self, accepted: bool) -> Result<bool, String> {
        let dir = self.data_dir();
        {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked {
                return Err("Unlock Cloak before updating wallet terms.".into());
            }
            if g.fixture_mode || g.readonly_host_dir.as_deref().is_some_and(|ro| ro != dir) {
                return Ok(accepted);
            }
        }
        let path = dir.join("config.json");
        reject_symlink_path(&path).map_err(|_| "Could not access Cloak settings.".to_owned())?;
        with_file_lock(&path, || {
            let mut cfg = if path.exists() {
                CloakConfig::load_or_default(&path)
            } else {
                CloakConfig::default()
            };
            if accepted {
                cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
                cfg.wallet_terms_accepted_at = Some(Utc::now().to_rfc3339());
            } else {
                cfg.wallet_terms_version = 0;
                cfg.wallet_terms_accepted_at = None;
            }
            cfg.save(&path)
        })
        .map_err(|_| "Could not save wallet terms on this device.".to_owned())?;
        Ok(accepted)
    }

    /// Side-effect-free read of the active project profile ID (`None` = personal workspace).
    pub fn active_project_id_readonly(&self) -> Option<uuid::Uuid> {
        let dir = self.data_dir();
        let ro = {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked || g.fixture_mode {
                return None;
            }
            g.readonly_host_dir.clone()
        };
        load_readonly_cloak_config(&dir, ro.as_deref()).active_project_id
    }

    /// §6 Lifecycle handler preserving exact hard-lock vs. soft-deactivation vs. OS-auth semantics.
    pub fn handle_lifecycle_event(
        &self,
        event: LifecycleEvent,
    ) -> Result<TeardownAck, ServiceError> {
        let _gate = self.dispatch_invalidation_gate.lock().expect("gate");
        let mut g = self.inner.lock().expect("service lock");
        let mut hard_locked = false;
        let mut clipboard_cleared = false;
        let mut cancelled_unclaimed = Vec::new();
        let mut preserved_claimed = Vec::new();
        let mut door_action: Option<DoorLifecycleAction> = None;
        let mut pause_save = Ok(());
        let mut custody_teardown_reason: Option<&'static str> = None;
        let mut custody_clear_tor_cache = false;
        let mut displaced_agent_sessions = Vec::new();
        let mut wait_agent_exit = false;

        let message = match event {
            LifecycleEvent::ForegroundLossForOsAuth => {
                // Differentiate expected OS auth prompt from genuine lock!
                g.os_auth_in_progress = true;
                "OS presence prompt active; unrelated controls disabled.".into()
            }
            LifecycleEvent::OsAuthCompleted {
                auth_generation,
                succeeded,
            } => {
                g.os_auth_in_progress = false;
                if auth_generation != g.meta.service_generation {
                    g.audit_system(
                        "stale_os_auth_discarded",
                        &format!("Discarded stale OS auth result for gen {auth_generation}."),
                    );
                    "Stale OS auth result discarded.".into()
                } else if succeeded {
                    "OS presence completed for active revision.".into()
                } else {
                    "OS presence cancelled.".into()
                }
            }
            LifecycleEvent::UnlockWithFreshPresence => {
                #[cfg(any(test, feature = "fixture-pilot"))]
                let allow_fixture_shortcut = g.fixture_mode;
                #[cfg(not(any(test, feature = "fixture-pilot")))]
                let allow_fixture_shortcut = false;

                if !allow_fixture_shortcut {
                    g.audit_system(
                        "unlock_rejected_unverified_presence",
                        "Refused unverified unlock request without OS owner presence.",
                    );
                    return Err(ServiceError::PresenceFailed(
                        "Unlock requires verified OS owner presence.".into(),
                    ));
                }
                g.unlock_session()?;
                door_action = Some(DoorLifecycleAction::Unlocked);
                "Unlocked with fresh authorized snapshot.".into()
            }
            LifecycleEvent::UnlockWithVerifiedPresence(presence) => {
                let nonce_ok = self.presence_authorized(&g, &presence)
                    && (presence.simulated || g.pending_presence_nonces.remove(&presence.nonce));
                if !nonce_ok {
                    g.audit_system(
                        "unlock_rejected_unverified_presence",
                        "Refused unlock request with unverified, replayed, or stale owner presence.",
                    );
                    return Err(ServiceError::PresenceFailed(
                        presence.reason.unwrap_or_else(|| {
                            "Verified OS owner presence is required to unlock.".into()
                        }),
                    ));
                }
                g.unlock_session()?;
                door_action = Some(DoorLifecycleAction::Unlocked);
                "Unlocked with verified owner presence.".into()
            }
            LifecycleEvent::DoorPaused(paused) => {
                if g.meta.locked {
                    return Err(ServiceError::Locked(
                        "Unlock Cloak before changing Connected Apps pause state.".into(),
                    ));
                }
                let previous = (g.meta.apps_paused, g.meta.policy_epoch);
                g.meta.apps_paused = paused;
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                if paused {
                    crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                }
                if let Err(err) = g.save_lifecycle_meta() {
                    if !paused {
                        (g.meta.apps_paused, g.meta.policy_epoch) = previous;
                        return Err(err);
                    }
                    // Pause still has to close sessions and retire any pending prompt.
                    if let Some(rt) = g.door_gateway.get() {
                        rt.pause_save_pending.store(true, Ordering::Release);
                    }
                    pause_save = Err(err);
                }
                door_action = Some(DoorLifecycleAction::DoorPaused(paused));
                if paused {
                    "Connected Apps paused.".into()
                } else {
                    "Connected Apps resumed.".into()
                }
            }
            LifecycleEvent::TorAvailabilityChanged(avail) => {
                g.meta.tor_available = avail;
                g.save_lifecycle_meta()?;
                door_action = Some(DoorLifecycleAction::TorChanged(avail));
                if avail {
                    "Tor route available.".into()
                } else {
                    g.monerium_prod_unlocked_fence = None;
                    g.abort_monerium_loopback();
                    crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                    custody_teardown_reason = Some("Tor route unavailable");
                    custody_clear_tor_cache = true;
                    "Tor route unavailable.".into()
                }
            }
            LifecycleEvent::ForkReset { new_instance_gen } => {
                g.meta.chain_instance_gen = new_instance_gen.clone();
                g.meta.service_generation = g.meta.service_generation.saturating_add(1);
                g.invalidate_presence();
                g.save_lifecycle_meta()?;
                g.audit_system(
                    "fork_reset_detected",
                    &format!("Local chain instance changed to {new_instance_gen}."),
                );
                format!("Detected local chain fork reset ({new_instance_gen}).")
            }
            LifecycleEvent::RevokeGrant { grant_id } => {
                cancelled_unclaimed = g.ledger.mark_grant_revoked(&grant_id)?;
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                g.save_lifecycle_meta()?;
                format!("Revoked grant {grant_id}.")
            }
            LifecycleEvent::RpcCallerDisconnected { proposal_id } => {
                if let Some(mut att) = g.ledger.latest_attempt_for_proposal(&proposal_id)? {
                    att.rpc_caller_disconnected = true;
                    att.updated_at = Utc::now().to_rfc3339();
                    if matches!(att.stage.as_str(), "authorized" | "prepared_in_custody") {
                        att.stage = "cancelled_before_dispatch".into();
                        let mut positions = g.ledger.list_positions()?;
                        let p_hold = format!("hold-principal-{}", att.attempt_id);
                        let f_hold = format!("hold-fee-{}", att.attempt_id);
                        for pos in &mut positions {
                            pos.release_hold(&p_hold);
                            pos.release_hold(&f_hold);
                        }
                        g.ledger.upsert_attempt_and_positions(
                            &att,
                            &positions,
                            Some("caller_disconnected"),
                            "rpc_cancelled_before_dispatch",
                            &format!(
                                "Caller disconnected before dispatch claim for {proposal_id}; cancelled cleanly."
                            ),
                        )?;
                        cancelled_unclaimed.push(proposal_id);
                        "Pending caller disconnected before dispatch; cancelled cleanly.".into()
                    } else {
                        g.ledger.upsert_attempt_and_positions(
                            &att,
                            &[],
                            None,
                            "rpc_disconnected_after_claim",
                            &format!(
                                "Caller disconnected after dispatch claim for {}; reconciling.",
                                att.attempt_id
                            ),
                        )?;
                        preserved_claimed.push(att.attempt_id);
                        "Caller disconnected after dispatch claim; preserving attempt for reconciliation.".into()
                    }
                } else if let Some(rec) = g.ledger.get_proposal(&proposal_id)? {
                    if rec.review_state == "awaiting_review" {
                        let _ = g.ledger.commit_decline_cas(
                            &proposal_id,
                            rec.revision,
                            "rpc_disconnect",
                        )?;
                        cancelled_unclaimed.push(proposal_id);
                    }
                    "Pending request cancelled on caller disconnect.".into()
                } else {
                    "Caller disconnect recorded.".into()
                }
            }
            LifecycleEvent::LeavePrivateFunds
            | LifecycleEvent::RailChanged { .. }
            | LifecycleEvent::WindowHidden
            | LifecycleEvent::WindowMinimized
            | LifecycleEvent::WindowClosed => {
                clipboard_cleared = g.meta.owned_clipboard_token.take().is_some();
                g.meta.locked = true;
                g.invalidate_presence();
                let _ = g.skycloak.emergency_stop_locked("lifecycle_lock");
                crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                crate::domains::preferences::clear_all_chat_notes(&mut g);
                let reason: String = match event {
                    LifecycleEvent::LeavePrivateFunds => "Locked when leaving Private Funds".into(),
                    LifecycleEvent::RailChanged { ref new_rail } => {
                        format!("Locked after switching rail to {new_rail}")
                    }
                    _ => "Locked when window closed or hid".into(),
                };
                g.meta.lock_reason = Some(reason.clone());
                g.save_lifecycle_meta()?;
                preserved_claimed = g.claimed_attempt_ids()?;
                reason
            }
            LifecycleEvent::PreparingForExit
            | LifecycleEvent::SystemSleep
            | LifecycleEvent::ScreenSleep
            | LifecycleEvent::SessionLock
            | LifecycleEvent::UserSwitch
            | LifecycleEvent::EmergencyLockdown
            | LifecycleEvent::OfflineEnforced(true)
            | LifecycleEvent::SecurityProfileChanged(_) => {
                if let LifecycleEvent::SecurityProfileChanged(prof) = event {
                    let rank = |p: SecurityProfile| match p {
                        SecurityProfile::LocalOnly => 0u8,
                        SecurityProfile::AnonCloud => 1u8,
                        SecurityProfile::PrivateCloud => 2u8,
                    };
                    let cur = wire_to_profile(&g.meta.security_profile);
                    if g.meta.locked && rank(prof) > rank(cur) {
                        return Err(ServiceError::ExecutionBlocked(
                            "Unlock Cloak before widening Security Profile.".into(),
                        ));
                    }
                    if g.meta.offline_session_enforced && prof != SecurityProfile::LocalOnly {
                        return Err(ServiceError::ExecutionBlocked(
                            "Disable Offline Session before selecting a cloud Security Profile."
                                .into(),
                        ));
                    }
                    if g.door_gateway.is_paranoid_locked_against(prof) {
                        return Err(ServiceError::ExecutionBlocked(
                            "Connections are locked to Anonymous cloud (Tor) while Paranoid Mode is on. Turn off Paranoid Mode first."
                                .into(),
                        ));
                    }
                }
                hard_locked = true;
                g.pending_oauth_callbacks.clear();
                g.abort_monerium_loopback();
                clipboard_cleared = g.meta.owned_clipboard_token.take().is_some();
                let reason = match event {
                    LifecycleEvent::PreparingForExit => {
                        door_action = Some(DoorLifecycleAction::HardSuspend(
                            "Connected Apps stopped. Unlock Cloak to resume.",
                        ));
                        custody_teardown_reason = Some("application exit");
                        "Locked to stop background work".to_owned()
                    }
                    LifecycleEvent::SystemSleep | LifecycleEvent::ScreenSleep => {
                        door_action = Some(DoorLifecycleAction::HardSuspend(
                            "CloakDoor stopped on system sleep. Unlock to restart.",
                        ));
                        custody_teardown_reason = Some("system sleep");
                        "Locked when system went to sleep".to_owned()
                    }
                    LifecycleEvent::SessionLock => {
                        door_action = Some(DoorLifecycleAction::HardSuspend(
                            "CloakDoor stopped on OS session lock. Unlock to restart.",
                        ));
                        custody_teardown_reason = Some("OS session lock");
                        "Locked on OS session lock".to_owned()
                    }
                    LifecycleEvent::UserSwitch => {
                        door_action = Some(DoorLifecycleAction::HardSuspend(
                            "CloakDoor stopped on OS user switch. Unlock to restart.",
                        ));
                        custody_teardown_reason = Some("OS user switch");
                        "Locked on OS user switch".to_owned()
                    }
                    LifecycleEvent::EmergencyLockdown => {
                        door_action = Some(DoorLifecycleAction::HardSuspend(
                            "CloakDoor stopped by Emergency Lockdown. Unlock to restart.",
                        ));
                        custody_teardown_reason = Some("emergency lockdown");
                        "Locked by Emergency Lockdown".to_owned()
                    }
                    LifecycleEvent::OfflineEnforced(true) => {
                        g.meta.offline_session_enforced = true;
                        door_action = Some(DoorLifecycleAction::OfflineChanged(true));
                        custody_teardown_reason = Some("Offline Session enforced");
                        "Locked because Offline Session is enforced".to_owned()
                    }
                    LifecycleEvent::SecurityProfileChanged(prof) => {
                        g.meta.security_profile = profile_to_wire(prof).to_owned();
                        door_action = Some(DoorLifecycleAction::ProfileChanged(prof));
                        if prof == SecurityProfile::LocalOnly {
                            custody_teardown_reason = Some("Local only security profile");
                            "Locked in Local only security profile".to_owned()
                        } else {
                            "Locked after security profile change".to_owned()
                        }
                    }
                    _ => "Locked".to_owned(),
                };
                g.meta.locked = true;
                g.meta.lock_reason = Some(reason.clone());
                g.meta.service_generation = g.meta.service_generation.saturating_add(1);
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                g.invalidate_presence();
                crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                crate::domains::preferences::clear_all_chat_notes(&mut g);
                g.save_lifecycle_meta()?;
                #[cfg(any(test, feature = "fixture-pilot"))]
                {
                    let new_gen = g.meta.service_generation;
                    if let Some(worker) = g.worker.as_mut() {
                        let _ = worker.fence_session(new_gen);
                    }
                }
                preserved_claimed = g.claimed_attempt_ids()?;
                let live_gen = g.meta.service_generation;
                let live_epoch = g.meta.policy_epoch;
                let cur_prof = wire_to_profile(&g.meta.security_profile);
                let cur_off = g.meta.offline_session_enforced;
                let paranoid_enabled = g.door_gateway.is_paranoid_enabled();
                wait_agent_exit = matches!(event, LifecycleEvent::PreparingForExit);
                displaced_agent_sessions = g.workspace_agent.enforce_lifecycle_boundary(
                    true,
                    cur_prof,
                    cur_off,
                    paranoid_enabled,
                );
                let _ = g.skycloak.emergency_stop_locked("hard_lock_teardown");
                let lock_msg = format!("Hard lock teardown at gen {live_gen} epoch {live_epoch}.");
                g.audit_system("hard_lock_teardown", &lock_msg);
                reason
            }
            LifecycleEvent::OfflineEnforced(false) => {
                if g.meta.locked {
                    return Err(ServiceError::ExecutionBlocked(
                        "Unlock Cloak before disabling Offline Session.".into(),
                    ));
                }
                g.meta.offline_session_enforced = false;
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                g.save_lifecycle_meta()?;
                door_action = Some(DoorLifecycleAction::OfflineChanged(false));
                "Offline Session disabled.".into()
            }
        };

        let mut seq = g.ledger.last_audit_seq().unwrap_or(0);
        let sgen = g.meta.service_generation;
        let locked = g.meta.locked;
        let lock_reason = g.meta.lock_reason.clone();
        let mut os_auth = g.os_auth_in_progress;
        let cur_profile = wire_to_profile(&g.meta.security_profile);
        let cur_offline = g.meta.offline_session_enforced;
        let ack = TeardownAck {
            hard_locked,
            clipboard_cleared,
            service_generation: sgen,
            policy_epoch: g.meta.policy_epoch,
            cancelled_unclaimed_proposals: cancelled_unclaimed,
            preserved_claimed_attempts: preserved_claimed,
            message,
        };
        let enforce_broker = locked || cur_profile == SecurityProfile::LocalOnly || cur_offline;
        if enforce_broker
            || door_action.is_some()
            || custody_teardown_reason.is_some()
            || !displaced_agent_sessions.is_empty()
        {
            drop(g);
            if !displaced_agent_sessions.is_empty() {
                self.dispose_agent_sessions(displaced_agent_sessions, wait_agent_exit);
            }
            if custody_clear_tor_cache {
                self.clear_custody_cached_tor();
                let _ = cloak_core::seal_exec::cancel_active_executions(true);
            }
            if let Some(reason) = custody_teardown_reason {
                self.teardown_custody_sidecars(reason);
                self.teardown_aztec_runtime(reason);
                self.teardown_zama_runtime(reason);
            } else if enforce_broker {
                self.teardown_aztec_runtime("session locked or offline");
                self.teardown_zama_runtime("session locked or offline");
            }
            if enforce_broker {
                let _ = cloak_core::seal_exec::cancel_active_executions(!locked);
                let _ =
                    self.secrets_broker_enforce_policy_or_lock(locked, cur_profile, cur_offline);
                self.external_mcp_teardown_all();
            } else if matches!(
                door_action,
                Some(DoorLifecycleAction::DoorPaused(true) | DoorLifecycleAction::HardSuspend(_))
            ) {
                self.external_mcp_teardown_all();
            }
            if locked || cur_profile != SecurityProfile::PrivateCloud || cur_offline {
                let _ = self.voice_enforce_policy_teardown();
                cloak_core::visa::stop();
                self.stop_blackthorn_bridge();
                self.antseed_enforce_policy_teardown(
                    "Stopped Antseed and Colony because security posture changed or Cloak locked.",
                );
            }
            self.model_share_enforce_policy_teardown_async(cur_profile, cur_offline);
            if let Some(action) = door_action {
                self.door_gateway_handle_lifecycle(action);
            }
            g = self.inner.lock().expect("service lock");
            seq = g.ledger.last_audit_seq().unwrap_or(seq);
            os_auth = g.os_auth_in_progress;
        }
        broadcast_event(
            &mut g,
            ServiceEvent {
                seq,
                service_generation: sgen,
                kind: ServiceEventKind::LifecycleChanged {
                    locked,
                    reason: lock_reason,
                    os_auth_in_progress: os_auth,
                },
            },
        );
        pause_save.map(|()| ack)
    }

    /// §5 Resource pressure: acquires at most 1 active `WorkLeaseKind::Prover` job via `MemoryGovernor`.
    pub fn acquire_prover_lease(
        &self,
        job_id: &str,
        estimated_bytes: u64,
    ) -> Result<ProverLeaseHandle, ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        if let Some(active) = &g.active_prover {
            return Err(ServiceError::ProverBusy(format!(
                "Prover job {} is already active (stop_pending={}); max 1 prover job allowed.",
                active.job_id, active.stop_pending
            )));
        }
        let plan = g
            .governor
            .try_acquire_work_lease(
                WorkLeaseKind::Prover,
                LeasePriority::ExplicitCompute,
                Preemptibility::Checkpointable,
                estimated_bytes,
                Instant::now(),
            )
            .map_err(|e| ServiceError::ProverBusy(e.reason))?;
        let handle = ProverLeaseHandle {
            lease_id: plan.lease_id,
            job_id: job_id.to_owned(),
            stop_pending: false,
        };
        g.active_prover = Some(handle.clone());
        Ok(handle)
    }

    /// Marks a prover stop as pending; NEVER releases memory on timeout until matching quiescence ack!
    pub fn request_prover_stop(&self, lease_id: u64) -> bool {
        let mut g = self.inner.lock().expect("service lock");
        if let Some(active) = g.active_prover.as_mut()
            && active.lease_id == lease_id
        {
            active.stop_pending = true;
            return true;
        }
        false
    }

    /// Acknowledges prover quiescence for `lease_id`; ignores delayed/stale acks after a newer job starts!
    pub fn acknowledge_prover_quiescence(&self, lease_id: u64) -> bool {
        let mut g = self.inner.lock().expect("service lock");
        let matches_active = g
            .active_prover
            .as_ref()
            .is_some_and(|a| a.lease_id == lease_id);
        if !matches_active {
            return false;
        }
        let released = g
            .governor
            .release_work_lease_with_token(WorkLeaseKind::Prover, Some(lease_id));
        if released {
            g.active_prover = None;
        }
        released
    }

    pub fn active_prover_lease(&self) -> Option<ProverLeaseHandle> {
        self.inner
            .lock()
            .expect("service lock")
            .active_prover
            .clone()
    }

    pub fn prover_reserved_bytes(&self) -> u64 {
        self.inner
            .lock()
            .expect("service lock")
            .governor
            .snapshot()
            .total_estimated_bytes
    }
}
