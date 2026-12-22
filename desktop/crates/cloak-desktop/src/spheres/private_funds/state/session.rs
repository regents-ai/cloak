//! Keep Private views in sync with lock, policy, and Tor changes.

use super::*;

impl PrivateFundsUiState {
    pub(in super::super) fn sync_with_session(&mut self, sess: &AppSession) {
        if self.active_modal != ActivePrivateModal::PrivacyAudit {
            (self.wallet_views.vaults, self.wallet_views.sweep) = (None, None);
            if matches!(
                self.wallet_views.pending,
                Some((WalletRead::Vaults | WalletRead::Sweep(_), _))
            ) {
                self.wallet_views.pending = None;
            }
        }
        if self.privacy_shield_hidden {
            self.activity.load = ActivityLoad::Idle;
            self.wallet_views = WalletViews {
                pending: self
                    .wallet_views
                    .pending
                    .filter(|(k, _)| !k.shows_balances()),
                ..Default::default()
            };
        }
        if self.privacy_shield_hidden || self.active_modal != ActivePrivateModal::ClearSign {
            self.discard_quote();
        } else if self
            .cs
            .plan
            .as_ref()
            .filter(|p| p.rail == PrivateFundsRailId::Overview)
            .is_some_and(|p| quote_expiry(p, self.wallet_views.quote.as_ref()).is_none())
        {
            self.discard_quote();
            self.set_status("Preview expired. Review the request again.");
        }
        let initial = self.sync.profile.is_none();
        let restricted =
            sess.security_profile == SecurityProfile::LocalOnly || sess.offline_session_enforced;
        let was_restricted =
            self.sync.offline || self.sync.profile == Some(SecurityProfile::LocalOnly);
        let locked_now = sess.private_locked();
        let became_locked = locked_now && !self.sync.locked;
        let became_unlocked = !initial && self.sync.locked && !locked_now;
        let profile_changed = !initial && self.sync.profile != Some(sess.security_profile);
        let binding_changed = !initial
            && (self.sync.service_generation, self.sync.policy_epoch)
                != (sess.service_generation, sess.policy_epoch);
        let tor_dropped = !initial && self.sync.tor_available && !sess.tor_available;
        let tor_restored = !initial && !self.sync.tor_available && sess.tor_available;
        #[cfg(feature = "pack-private-crypto")]
        let (monerium_direct, aztec_sandbox) = (
            self.monerium.snapshot.as_ref().is_some_and(|s| !s.use_tor),
            self.aztec.network == cloak_core::aztec::AztecNetwork::Sandbox,
        );
        #[cfg(not(feature = "pack-private-crypto"))]
        let (monerium_direct, aztec_sandbox) = (false, false);
        if (restricted && (initial || !was_restricted))
            || became_locked
            || (!initial
                && !became_unlocked
                && self.sync.service_generation != sess.service_generation)
        {
            let notice = if sess.offline_session_enforced {
                "Offline Session enforced: rails and previews cleared."
            } else if sess.security_profile == SecurityProfile::LocalOnly {
                "Local only active: rails and previews cleared."
            } else if locked_now {
                "Private Funds locked. Previews and approvals cleared."
            } else {
                "Session changed. Review pending requests again."
            };
            self.force_volatile_teardown(Some(notice), true);
        } else if became_unlocked {
            self.cancel_pending_reviews();
            (
                self.cs.mutated_banner,
                self.status_banner,
                self.error_banner,
            ) = (None, None, None);
            #[cfg(feature = "pack-private-crypto")]
            {
                self.tacit.pool_mining_opt_in = false;
            }
            if restricted {
                self.runtime.status_gen = None;
                self.clear_sensitive_operations();
                self.disconnect_rails();
            } else {
                self.runtime.status_loaded = false;
                self.runtime.status_gen = None;
                self.gnosis_vpn.snapshot_loaded = false;
                #[cfg(feature = "pack-private-crypto")]
                {
                    if sess.security_profile != SecurityProfile::PrivateCloud {
                        self.monerium.teardown(false);
                        self.zama.teardown(false);
                    }
                    self.monerium.mark_snapshot_stale(true);
                    self.zama.mark_snapshot_stale();
                    self.aztec.mark_snapshot_stale(false);
                }
            }
        } else if restricted || locked_now {
            self.runtime.status_gen = None;
            self.cancel_pending_reviews();
            self.clear_sensitive_operations();
            self.disconnect_rails();
            if locked_now {
                self.active_modal = ActivePrivateModal::None;
                self.pending_modal_focus = false;
            }
        } else if binding_changed || profile_changed {
            let notice =
                binding_changed.then_some("Access changed. Review pending requests again.");
            self.force_volatile_teardown(notice, false);
            if profile_changed {
                self.runtime = WalletRuntimeState::default();
            } else if tor_dropped {
                self.runtime
                    .clear_tor_custody_session(monerium_direct, aztec_sandbox);
            } else {
                self.runtime.status_gen = None;
                self.runtime.status_loaded = false;
            }
            #[cfg(feature = "pack-private-crypto")]
            {
                self.monerium.mark_snapshot_stale(true);
                self.zama.mark_snapshot_stale();
                self.aztec
                    .mark_snapshot_stale(tor_dropped && !aztec_sandbox);
            }
            self.flag_stale_plan(sess.service_generation, sess.policy_epoch);
        } else if tor_dropped {
            self.clear_tor_dependent_state(monerium_direct, aztec_sandbox);
            if self.cs.live_receipt.is_none()
                && self.cs.plan.as_ref().is_some_and(|p| {
                    p.rail.spec().transport_policy == PrivateTransportPolicy::MandatoryTor
                })
            {
                self.cs.mutated_banner =
                    Some("Tor circuit dropped — acknowledgments cleared.".into());
            }
            let active_non_tor = matches!(
                self.active_rail,
                PrivateFundsRailId::PqaiEthereum | PrivateFundsRailId::GnosisVpn
            ) || (monerium_direct
                && self.active_rail == PrivateFundsRailId::Monerium)
                || (aztec_sandbox && self.active_rail == PrivateFundsRailId::Aztec);
            if !active_non_tor {
                self.set_status("Tor disconnected. Quotes paused.");
            }
        } else if tor_restored {
            self.runtime.status_gen = None;
            self.runtime.status_loaded = false;
            if self.status_banner.as_deref() == Some("Tor disconnected. Quotes paused.") {
                self.status_banner = None;
            }
            #[cfg(feature = "pack-private-crypto")]
            {
                if sess.security_profile == SecurityProfile::PrivateCloud {
                    if self.zama.snapshot.is_none() {
                        self.zama.cancel_in_flight();
                        self.zama.snapshot_loaded = false;
                    } else if self
                        .zama
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| !s.egress.allowed || !s.egress.use_tor)
                    {
                        self.zama.snapshot_loaded = false;
                    }
                }
                if !aztec_sandbox {
                    if self.aztec.snapshot.is_none() {
                        self.aztec.cancel_in_flight();
                        self.aztec.snapshot_loaded = false;
                    } else if self
                        .aztec
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| !s.tor_available)
                    {
                        self.aztec.snapshot_loaded = false;
                    }
                }
                if self.monerium.snapshot.is_none() {
                    self.monerium.cancel_in_flight();
                    self.monerium.mark_reload_pending();
                } else if self
                    .monerium
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.use_tor && !s.egress.allowed)
                {
                    self.monerium.mark_reload_pending();
                }
            }
        }
        if self.active_modal != ActivePrivateModal::SeedRecovery
            && (self.recovery.evm_seed.is_some()
                || self.recovery.zcash_seed.is_some()
                || !self.recovery.import_draft.is_empty()
                || !self.recovery.passphrase_draft.is_empty())
        {
            self.clear_recovery_secrets();
            self.pending_clipboard_scrub |= self.owned_clipboard_digest.is_some();
        }
        #[cfg(feature = "pack-private-crypto")]
        if sess.security_profile != SecurityProfile::PrivateCloud
            || sess.offline_session_enforced
            || !sess.tor_available
        {
            self.tacit.pool_mining_opt_in = false;
        }
        self.mark_session_synced(sess);
    }

    pub fn mark_session_synced(&mut self, sess: &AppSession) {
        self.sync = SessionSyncStamp {
            service_generation: sess.service_generation,
            policy_epoch: sess.policy_epoch,
            profile: Some(sess.security_profile),
            offline: sess.offline_session_enforced,
            locked: sess.private_locked(),
            tor_available: sess.tor_available,
        };
    }

    fn clear_tor_dependent_state(&mut self, monerium_direct: bool, aztec_sandbox: bool) {
        self.clear_pool_inner(true);
        self.discard_quote_inner(true);
        self.cancel_pending_reviews();
        let keep_lean = matches!(
            self.wallet_views.pending,
            Some((WalletRead::LeanPcsStatus, _))
        );
        if !keep_lean {
            self.wallet_views.pending = None;
        }
        (
            self.wallet_views.pool,
            self.wallet_views.vaults,
            self.wallet_views.sweep,
        ) = (None, None, None);
        (
            self.ppv2.ens_resolved,
            self.ens_last_result,
            self.safe_state_gen,
            self.safe_live_state,
            self.defi_read_gen,
            self.defi_plan_gen,
            self.defi_live_state,
        ) = (None, None, None, None, None, None, None);
        self.cs.dry_run_confirmed = false;
        self.runtime
            .clear_tor_custody_session(monerium_direct, aztec_sandbox);
        #[cfg(feature = "pack-private-crypto")]
        {
            self.seal.cancel_network_only();
            self.tacit.cancel_network_only();
            if monerium_direct {
                self.monerium.clear_prod_unlock_only();
            } else {
                self.monerium.teardown(false);
                self.monerium.mark_snapshot_stale(true);
            }
            if !aztec_sandbox {
                self.aztec.teardown(false);
                self.aztec.mark_snapshot_stale(true);
            }
            if self.zama.snapshot.as_ref().is_none_or(|s| s.egress.use_tor) {
                self.zama.teardown(false);
                self.zama.mark_snapshot_stale();
            } else {
                self.zama.clear_volatile_balances();
            }
        }
    }
}
