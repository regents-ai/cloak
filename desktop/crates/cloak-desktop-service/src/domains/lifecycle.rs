//! Lifecycle teardown, clipboard guard, progress coalescing, and `MemoryGovernor` prover leases.

use chrono::Utc;
use cloak_core::memory_governor::{LeasePriority, Preemptibility, WorkLeaseKind};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::{CURRENT_WALLET_TERMS_VERSION, CloakConfig};
use cloak_core::storage::{SecretStore, reject_symlink_path, with_file_lock};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::domains::door_gateway::{DoorLifecycleAction, load_readonly_cloak_config};
use crate::domains::types::{
    LifecycleEvent, PRIVATE_UNLOCK_TTL_SECS, PresenceEvidence, ProverLeaseHandle, ServiceError,
    ServiceEvent, ServiceEventKind, TeardownAck,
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

    pub(crate) fn is_private_unlocked(&self) -> bool {
        if self.fixture_mode {
            return !self.meta.locked;
        }
        if self.meta.locked {
            return false;
        }
        let now_unix = Utc::now().timestamp();
        self.private_unlock_monotonic
            .is_some_and(|deadline| Instant::now() < deadline)
            && self
                .meta
                .private_unlocked_until_unix
                .is_some_and(|until| now_unix < until)
    }

    pub(crate) fn effective_private_unlocked_until_unix(&self) -> Option<i64> {
        self.is_private_unlocked()
            .then_some(self.meta.private_unlocked_until_unix)
            .flatten()
    }

    fn clear_private_unlock(&mut self) {
        self.private_unlock_monotonic = None;
        self.meta.private_unlocked_until_unix = None;
    }

    fn unlock_session(&mut self) -> Result<(), ServiceError> {
        self.meta.locked = false;
        self.meta.lock_reason = None;
        let now_unix = Utc::now().timestamp();
        self.meta.private_unlocked_until_unix =
            Some(now_unix.saturating_add(PRIVATE_UNLOCK_TTL_SECS));
        self.private_unlock_monotonic =
            Some(Instant::now() + Duration::from_secs(PRIVATE_UNLOCK_TTL_SECS as u64));
        self.meta.service_generation = self.meta.service_generation.saturating_add(1);
        self.invalidate_presence();
        self.save_lifecycle_meta()?;
        let live_gen = self.meta.service_generation;
        self.audit_system(
            "session_unlocked",
            &format!("Private unlocked for 60 minutes at gen {live_gen}."),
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
    /// Expires a 60-minute Private unlock window once its deadline has passed.
    pub fn expire_private_unlock_if_due(&self) -> bool {
        let expired = {
            let mut g = self.inner.lock().expect("service lock");
            if g.fixture_mode || g.is_private_unlocked() {
                false
            } else if g.meta.private_unlocked_until_unix.is_some()
                || g.private_unlock_monotonic.is_some()
            {
                g.clear_private_unlock();
                g.meta.owned_clipboard_token = None;
                g.meta.lock_reason = Some("Private locked after 60 minutes.".into());
                g.invalidate_presence();
                let _ = g.save_lifecycle_meta();
                g.audit_system(
                    "private_unlock_expired",
                    "Private unlock expired after 60m.",
                );
                g.broadcast_presence();
                true
            } else {
                false
            }
        };
        if expired {
            SecretStore::clear_cached_keys();
            std::thread::scope(|s| {
                s.spawn(|| {
                    self.teardown_custody_sidecars("Private unlock expired after 60 minutes")
                });
                s.spawn(|| self.teardown_aztec_runtime("Private unlock expired after 60 minutes"));
                s.spawn(|| self.teardown_zama_runtime("Private unlock expired after 60 minutes"));
                let _ = cloak_core::seal_exec::cancel_active_executions(false);
            });
        }
        expired
    }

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

    pub(super) fn presence_authorized(
        &self,
        inner: &ServiceInner,
        evidence: &PresenceEvidence,
    ) -> bool {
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

    async fn confirm_owner_action(
        &self,
        prompt: String,
        generation: u64,
        incomplete_msg: &'static str,
        changed_msg: &'static str,
    ) -> Result<(), String> {
        // Finish consuming the one-use evidence even if the window closes during the OS prompt.
        let handle = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge()
            .handle()
            .spawn_blocking(move || {
                let service = handle.get();
                let evidence = service
                    .request_owner_presence(&prompt, generation)
                    .map_err(|_| incomplete_msg)?;
                let mut g = service.inner.lock().expect("service lock");
                let consumed = g.pending_presence_nonces.remove(&evidence.nonce);
                if consumed
                    && !g.meta.locked
                    && !g.fixture_mode
                    && service.presence_authorized(&g, &evidence)
                {
                    Ok(())
                } else {
                    Err(changed_msg.to_owned())
                }
            })
            .await
            .map_err(|_| "Owner confirmation was interrupted.")?
    }

    /// Use the same one-use system confirmation as other owner-reviewed actions.
    pub async fn confirm_visa_publication(&self, generation: u64) -> Result<(), String> {
        self.confirm_visa_action(
            "Publish the reviewed Visa task submission with a 0 OUSD limit.".to_owned(),
            generation,
        )
        .await
    }

    /// One-use OS Owner Presence check for Visa actions (submit, settle, campaign post/manage,
    /// and experimental one-time card checkout).
    pub async fn confirm_visa_action(&self, prompt: String, generation: u64) -> Result<(), String> {
        self.confirm_owner_action(
            prompt,
            generation,
            "Owner confirmation did not complete. Nothing was sent.",
            "Session changed. Review the Visa action again.",
        )
        .await
    }

    /// One-use OS Owner Presence check for confined SEAL actions (Touch ID / Windows Hello / Polkit).
    pub async fn confirm_seal_action(&self, prompt: String, generation: u64) -> Result<(), String> {
        self.confirm_owner_action(
            prompt,
            generation,
            "Owner confirmation did not complete. Nothing was executed.",
            "Session changed. Start the SEAL action again.",
        )
        .await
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

    pub(super) fn readonly_cloak_config_if_unlocked(&self) -> Option<CloakConfig> {
        let (dir, ro) = {
            let g = self.inner.lock().expect("service lock");
            if g.meta.locked || g.fixture_mode {
                return None;
            }
            let dir = g
                .db_path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
            (dir, g.readonly_host_dir.clone())
        };
        Some(load_readonly_cloak_config(&dir, ro.as_deref()))
    }

    /// Side-effect-free read of persisted self-custodial wallet terms acceptance.
    pub fn visa_terms_accepted_readonly(&self) -> bool {
        self.readonly_cloak_config_if_unlocked()
            .is_some_and(|c| c.wallet_terms_accepted())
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
        self.readonly_cloak_config_if_unlocked()
            .and_then(|c| c.active_project_id)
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
        let mut lifecycle_save = Ok(());
        let mut custody_teardown_reason: Option<&'static str> = None;
        let mut custody_clear_tor_cache = false;
        let cancel_seal_all = matches!(
            event,
            LifecycleEvent::PreparingForExit
                | LifecycleEvent::SystemSleep
                | LifecycleEvent::ScreenSleep
                | LifecycleEvent::SessionLock
                | LifecycleEvent::LockPrivate
                | LifecycleEvent::UserSwitch
                | LifecycleEvent::EmergencyLockdown
        );
        if cancel_seal_all {
            // Immediately zeroize cached SecretStore master keys on any lock, sleep, or exit.
            SecretStore::clear_cached_keys();
        }
        let mut displaced_agent_sessions = Vec::new();
        let mut wait_agent_exit = false;
        let sync_model_share = matches!(
            event,
            LifecycleEvent::SecurityProfileChanged(_)
                | LifecycleEvent::OfflineEnforced(_)
                | LifecycleEvent::PreparingForExit
                | LifecycleEvent::LockPrivate
                | LifecycleEvent::SessionLock
                | LifecycleEvent::UserSwitch
                | LifecycleEvent::EmergencyLockdown
        );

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
                    lifecycle_save = Err(err);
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
            LifecycleEvent::LeavePrivateFunds | LifecycleEvent::RailChanged { .. } => {
                // A navigation change clears wallet state without locking unrelated work.
                clipboard_cleared = g.meta.owned_clipboard_token.take().is_some();
                g.invalidate_presence();
                g.pending_oauth_callbacks.remove("monerium");
                custody_teardown_reason = Some("Private Funds view changed");
                if clipboard_cleared {
                    g.save_lifecycle_meta()?;
                }
                preserved_claimed = g.claimed_attempt_ids()?;
                "Private details cleared.".into()
            }
            LifecycleEvent::SecurityProfileChanged(prof) => {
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
                        "Disable Offline Session before selecting a cloud Security Profile.".into(),
                    ));
                }
                if g.door_gateway.is_paranoid_locked_against(prof) {
                    return Err(ServiceError::ExecutionBlocked(
                        "Connections are locked to Anon only (Tor) while Paranoid Mode is on. Turn off Paranoid Mode first."
                            .into(),
                    ));
                }
                g.meta.security_profile = profile_to_wire(prof).to_owned();
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                if prof != SecurityProfile::PrivateCloud {
                    g.pending_oauth_callbacks.clear();
                    g.abort_monerium_loopback();
                }
                if prof == SecurityProfile::LocalOnly {
                    custody_teardown_reason = Some("Local only security profile");
                }
                crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                g.save_lifecycle_meta()?;
                door_action = Some(DoorLifecycleAction::ProfileChanged(prof));
                preserved_claimed = g.claimed_attempt_ids()?;
                let cur_off = g.meta.offline_session_enforced;
                let paranoid_enabled = g.door_gateway.is_paranoid_enabled();
                displaced_agent_sessions = g.workspace_agent.enforce_lifecycle_boundary(
                    false,
                    prof,
                    cur_off,
                    paranoid_enabled,
                );
                if prof == SecurityProfile::LocalOnly {
                    let _ = g.skycloak.emergency_stop_locked("local_only_profile");
                }
                format!("Connections set to {}.", prof.short_title())
            }
            LifecycleEvent::OfflineEnforced(true) => {
                g.meta.offline_session_enforced = true;
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                g.pending_oauth_callbacks.clear();
                g.abort_monerium_loopback();
                crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                g.save_lifecycle_meta()?;
                door_action = Some(DoorLifecycleAction::OfflineChanged(true));
                custody_teardown_reason = Some("Offline Session enforced");
                preserved_claimed = g.claimed_attempt_ids()?;
                let cur_prof = wire_to_profile(&g.meta.security_profile);
                let paranoid_enabled = g.door_gateway.is_paranoid_enabled();
                displaced_agent_sessions = g.workspace_agent.enforce_lifecycle_boundary(
                    false,
                    cur_prof,
                    true,
                    paranoid_enabled,
                );
                let _ = g.skycloak.emergency_stop_locked("offline_session_enforced");
                "Offline Session enabled.".into()
            }
            LifecycleEvent::WindowHidden
            | LifecycleEvent::WindowMinimized
            | LifecycleEvent::WindowClosed
            | LifecycleEvent::PreparingForExit
            | LifecycleEvent::SystemSleep
            | LifecycleEvent::ScreenSleep => {
                clipboard_cleared = g.meta.owned_clipboard_token.take().is_some();
                g.pending_oauth_callbacks.clear();
                g.abort_monerium_loopback();
                let custody_msg = match event {
                    LifecycleEvent::PreparingForExit => "application exit",
                    LifecycleEvent::SystemSleep | LifecycleEvent::ScreenSleep => "system sleep",
                    _ => "workspace hidden or closed",
                };
                custody_teardown_reason = Some(custody_msg);
                if matches!(event, LifecycleEvent::PreparingForExit) {
                    door_action = Some(DoorLifecycleAction::HardSuspend(
                        "Connected Apps stopped on exit.",
                    ));
                    wait_agent_exit = true;
                    let cur_prof = wire_to_profile(&g.meta.security_profile);
                    let cur_off = g.meta.offline_session_enforced;
                    let paranoid_enabled = g.door_gateway.is_paranoid_enabled();
                    displaced_agent_sessions = g.workspace_agent.enforce_lifecycle_boundary(
                        true,
                        cur_prof,
                        cur_off,
                        paranoid_enabled,
                    );
                    let _ = g.skycloak.emergency_stop_locked("preparing_for_exit");
                }
                if clipboard_cleared {
                    g.save_lifecycle_meta()?;
                }
                preserved_claimed = g.claimed_attempt_ids()?;
                format!("Sensitive state cleared ({custody_msg}).")
            }
            LifecycleEvent::LockPrivate
            | LifecycleEvent::SessionLock
            | LifecycleEvent::UserSwitch
            | LifecycleEvent::EmergencyLockdown => {
                g.pending_oauth_callbacks.clear();
                g.abort_monerium_loopback();
                clipboard_cleared = g.meta.owned_clipboard_token.take().is_some();
                let (door_msg, custody_msg, lock_msg) = match event {
                    LifecycleEvent::LockPrivate => {
                        ("Private locked.", "private lock", "Private locked.")
                    }
                    LifecycleEvent::SessionLock => (
                        "CloakDoor stopped on OS session lock. Unlock to restart.",
                        "OS session lock",
                        "Cloak is locked.",
                    ),
                    LifecycleEvent::UserSwitch => (
                        "CloakDoor stopped on OS user switch. Unlock to restart.",
                        "OS user switch",
                        "Cloak locked after a user switch.",
                    ),
                    _ => (
                        "CloakDoor stopped by Emergency Lockdown. Unlock to restart.",
                        "emergency lockdown",
                        "Emergency Lockdown is active.",
                    ),
                };
                custody_teardown_reason = Some(custody_msg);
                g.clear_private_unlock();
                g.meta.lock_reason = Some(lock_msg.to_owned());
                g.meta.service_generation = g.meta.service_generation.saturating_add(1);
                g.meta.policy_epoch = g.meta.policy_epoch.saturating_add(1);
                g.invalidate_presence();
                crate::domains::boundless_sessions::invalidate_boundless_in(&mut g);
                // Lock & Wipe is scoped to Private. Explicit session locks stop every surface.
                if event != LifecycleEvent::LockPrivate || g.fixture_mode {
                    hard_locked = true;
                    g.meta.locked = true;
                    door_action = Some(DoorLifecycleAction::HardSuspend(door_msg));
                    crate::domains::preferences::clear_all_chat_notes(&mut g);
                    #[cfg(any(test, feature = "fixture-pilot"))]
                    {
                        let new_gen = g.meta.service_generation;
                        if let Some(worker) = g.worker.as_mut() {
                            let _ = worker.fence_session(new_gen);
                        }
                    }
                    let cur_prof = wire_to_profile(&g.meta.security_profile);
                    let cur_off = g.meta.offline_session_enforced;
                    let paranoid_enabled = g.door_gateway.is_paranoid_enabled();
                    displaced_agent_sessions = g.workspace_agent.enforce_lifecycle_boundary(
                        true,
                        cur_prof,
                        cur_off,
                        paranoid_enabled,
                    );
                    let _ = g.skycloak.emergency_stop_locked("hard_lock_teardown");
                }
                // Still stop active work and notify every window if storage is unavailable.
                lifecycle_save = g.save_lifecycle_meta();
                match g.claimed_attempt_ids() {
                    Ok(ids) => preserved_claimed = ids,
                    Err(err) => lifecycle_save = lifecycle_save.and(Err(err)),
                }
                let scope = if hard_locked {
                    "hard_lock_teardown"
                } else {
                    "private_lock_teardown"
                };
                let lock_audit = format!(
                    "{lock_msg} Generation {}, epoch {}.",
                    g.meta.service_generation, g.meta.policy_epoch
                );
                g.audit_system(scope, &lock_audit);
                lock_msg.to_owned()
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
        let restrict_services =
            locked || cur_profile != SecurityProfile::PrivateCloud || cur_offline;
        if enforce_broker
            || door_action.is_some()
            || custody_teardown_reason.is_some()
            || !displaced_agent_sessions.is_empty()
            || sync_model_share
        {
            drop(g);
            if custody_clear_tor_cache {
                self.clear_custody_cached_tor();
            }
            if restrict_services || wait_agent_exit {
                let cancel_seal =
                    enforce_broker || custody_clear_tor_cache || custody_teardown_reason.is_some();
                let teardown_mcp = enforce_broker
                    || matches!(
                        door_action,
                        Some(
                            DoorLifecycleAction::DoorPaused(true)
                                | DoorLifecycleAction::HardSuspend(_)
                        )
                    );
                std::thread::scope(|s| {
                    if !displaced_agent_sessions.is_empty() {
                        s.spawn(move || {
                            self.dispose_agent_sessions(displaced_agent_sessions, wait_agent_exit);
                        });
                    }
                    s.spawn(|| {
                        if cancel_seal {
                            let _ = cloak_core::seal_exec::cancel_active_executions(
                                !locked && !cancel_seal_all,
                            );
                        }
                        if let Some(reason) = custody_teardown_reason {
                            self.teardown_custody_sidecars(reason);
                            self.teardown_aztec_runtime(reason);
                            self.teardown_zama_runtime(reason);
                        } else if enforce_broker {
                            self.teardown_aztec_runtime("session locked or offline");
                            self.teardown_zama_runtime("session locked or offline");
                        }
                    });
                    s.spawn(|| {
                        if enforce_broker {
                            let _ = self.secrets_broker_enforce_policy_or_lock(
                                locked,
                                cur_profile,
                                cur_offline,
                            );
                        }
                        if teardown_mcp {
                            self.external_mcp_teardown_all();
                        }
                        #[cfg(feature = "pack-peer-bridge")]
                        super::nanocode::delegation::stop_matching(self, None, None);
                        self.teardown_peer_workers(
                            "Stopped Gemini CLI subagents because security posture changed or Cloak locked.",
                        );
                    });
                    if restrict_services {
                        let _ = self.voice_enforce_policy_teardown();
                        cloak_core::visa::stop();
                        self.stop_blackthorn_bridge();
                        #[cfg(feature = "pack-p2p-serving")]
                        self.antseed_enforce_policy_teardown(
                            "Stopped Antseed and Colony because security posture changed or Cloak locked.",
                        );
                        let gnosis_reason = if locked {
                            "session_locked"
                        } else if cur_offline {
                            "offline_session_enforced"
                        } else {
                            "security_profile_restricted"
                        };
                        self.gnosis_vpn_enforce_policy_teardown_async(gnosis_reason);
                    }
                });
            } else {
                if !displaced_agent_sessions.is_empty() {
                    self.dispose_agent_sessions(displaced_agent_sessions, wait_agent_exit);
                }
                if enforce_broker || custody_clear_tor_cache || custody_teardown_reason.is_some() {
                    let _ = cloak_core::seal_exec::cancel_active_executions(
                        !locked && !cancel_seal_all,
                    );
                }
                if let Some(reason) = custody_teardown_reason {
                    self.teardown_custody_sidecars(reason);
                    self.teardown_aztec_runtime(reason);
                    self.teardown_zama_runtime(reason);
                }
                if matches!(
                    door_action,
                    Some(
                        DoorLifecycleAction::DoorPaused(true) | DoorLifecycleAction::HardSuspend(_)
                    )
                ) {
                    self.external_mcp_teardown_all();
                }
            }
            if sync_model_share {
                self.model_share_enforce_policy_teardown_async(cur_profile, cur_offline);
            }
            if let Some(action) = door_action {
                self.door_gateway_handle_lifecycle(action);
            }
            g = self.inner.lock().expect("service lock");
            seq = g.ledger.last_audit_seq().unwrap_or(seq);
            os_auth = g.os_auth_in_progress;
        }
        if cancel_seal_all || hard_locked || locked {
            // Re-clear after teardown in case any shutdown/lock flush touched SecretStore.
            SecretStore::clear_cached_keys();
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
        lifecycle_save.map(|()| ack)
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
