//! Monerium API v2 (SEPA Instant <-> EURe) desktop service domain.
//!
//! Security & lifecycle invariants:
//! - Strictly side-effect-free reads (`monerium_snapshot`, `probe_monerium_rail_status`).
//! - Startup-only crash recovery (`reconcile_monerium_on_startup`) transitions interrupted
//!   `Submitting` intents to `Reconciling` so double-sending a SEPA wire is prevented.
//! - Mandatory Private Funds Tor routing (`socks5h://` or verified local Tor Unix socket) under
//!   `SecurityProfile::PrivateCloud`; blocks under `LocalOnly`, `AnonCloud`, `OfflineSession`,
//!   `Locked`, or missing Tor circuit with zero clearnet downgrade.
//! - User-supplied per-environment `client_id` persisted atomically in `monerium/config.json`
//!   (field-scoped update, zero hardcoded secrets).
//! - Generation + `policy_epoch` fencing before AND after every async network call.
//! - Fresh one-use verified OS owner presence (`PresenceEvidence`) required for Production unlock,
//!   SIWE wallet linking, IBAN provisioning, raising daily EUR limits, and SEPA order execution.

use chrono::{Duration, Utc};
use cloak_core::monerium::{
    BeginMoneriumExecutionInput, MONERIUM_CLOAK_REDIRECT_URI, MONERIUM_LOOPBACK_REDIRECT_URI,
    MONERIUM_OWNERSHIP_MESSAGE, MoneriumAccountKind, MoneriumCallPosture, MoneriumChain,
    MoneriumClient, MoneriumDailySpendSummary, MoneriumEgressDecision, MoneriumEnvironment,
    MoneriumError, MoneriumJournal, MoneriumOAuthStart, MoneriumOrder, MoneriumOrderIntent,
    MoneriumOrderPhase, MoneriumPreparedOrder, MoneriumRecipientKind, MoneriumSessionStatus,
    MoneriumSiweChallenge, PrepareRedeemOrderInput, StartOAuthRequest, SubmitRedeemOrderRequest,
    build_eip4361_siwe_message, cancel_prepared_monerium_execution,
    claim_verified_monerium_execution, clear_monerium_display_history, dismiss_monerium_draft,
    evaluate_monerium_egress, finalize_monerium_execution, format_eur_cents, format_iban_display,
    is_ambiguous_http_status, journal::record_monerium_sync_snapshot_with_access,
    load_monerium_accounting_read_only, load_monerium_config_read_only,
    load_monerium_journal_read_only, parse_eur_to_cents, prepare_monerium_redeem_order,
    reconcile_monerium_interrupted_on_startup, reserve_verified_monerium_execution,
    resolved_monerium_client_id, save_monerium_client_id, save_monerium_use_tor,
    update_monerium_daily_limit, verify_eoa_eip191_signature,
};
use cloak_core::security_profile::SecurityProfile;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use crate::domains::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::custody_bridge::{
    RailConnectionState, RailRuntimeStatus, probe_private_funds_tor_socks,
};
use crate::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use crate::host_readonly::OAuthCallbackParams;
use crate::ledger::{ActivityOutcome, ClearSignActivityRecord};
use crate::service::{DesktopService, ServiceInner, wire_to_profile};

/// Secret-free read-only projection of Monerium state for GPUI Private Funds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumServiceSnapshot {
    pub environment: MoneriumEnvironment,
    pub configured_client_id: Option<String>,
    pub client_id_source: Option<String>,
    pub use_tor: bool,
    pub active_wallet_address: Option<String>,
    pub session: MoneriumSessionStatus,
    pub egress: MoneriumEgressDecision,
    pub journal: MoneriumJournal,
    pub daily_spend: MoneriumDailySpendSummary,
    pub production_unlocked: bool,
    pub has_pending_oauth_callback: bool,
    pub loopback_listening: bool,
    pub last_oauth_error: Option<String>,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

/// Phase 1 order review parameters supplied by the user (or loaded from a pending MCP draft).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoneriumPrepareOrderParams {
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub source_address: String,
    pub recipient_name: String,
    pub recipient_kind: MoneriumRecipientKind,
    pub recipient_country: Option<String>,
    pub recipient_iban: String,
    pub amount_eur: String,
    pub memo: Option<String>,
    pub source_draft_id: Option<String>,
}

/// Phase 2 verified order execution parameters after explicit ERC-7730 review + owner presence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoneriumExecuteOrderParams {
    pub environment: MoneriumEnvironment,
    pub intent_id: String,
    pub signature_hex: String,
    pub risk_acknowledged: bool,
    pub expected_service_generation: u64,
    pub expected_policy_epoch: u64,
}

/// Result returned when Monerium accepts a reviewed & signed SEPA redeem order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumExecutionResult {
    pub intent: MoneriumOrderIntent,
    pub order: MoneriumOrder,
    pub daily_spend: MoneriumDailySpendSummary,
}

struct LiveMoneriumContext {
    data_dir: PathBuf,
    profile: SecurityProfile,
    offline: bool,
    use_tor: bool,
    production_unlocked: bool,
    service_generation: u64,
    policy_epoch: u64,
    tor_proxy: Option<String>,
    #[cfg(test)]
    loopback_override: Option<String>,
}

impl LiveMoneriumContext {
    fn prefer_tor(&self) -> bool {
        #[cfg(test)]
        {
            self.loopback_override.is_none() && self.use_tor
        }
        #[cfg(not(test))]
        {
            self.use_tor
        }
    }

    fn posture(&self) -> MoneriumCallPosture {
        MoneriumCallPosture {
            profile: self.profile,
            offline_enforced: self.offline,
            prefer_tor: self.prefer_tor(),
            production_opted_in: self.production_unlocked,
        }
    }

    fn build_client(&self, env: MoneriumEnvironment) -> Result<MoneriumClient, ServiceError> {
        #[cfg(test)]
        if let Some(ref base) = self.loopback_override {
            return MoneriumClient::with_loopback_base(self.data_dir.clone(), env, base.clone())
                .map_err(map_monerium_err);
        }
        Ok(MoneriumClient::new(
            self.data_dir.clone(),
            env,
            self.tor_proxy.clone(),
        ))
    }
}

fn normalize_tor_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("unix://")
        .or_else(|| trimmed.strip_prefix("unix:"))
        .unwrap_or(trimmed)
        .to_owned()
}

fn map_monerium_err(err: MoneriumError) -> ServiceError {
    match err {
        MoneriumError::PolicyBlocked { message, .. }
        | MoneriumError::ApprovalFailed { message, .. }
        | MoneriumError::DisallowedUrl(message) => ServiceError::ExecutionBlocked(message),
        MoneriumError::ProductionOptInRequired => ServiceError::ExecutionBlocked(
            "Production moves live EUR on mainnet. Unlock Production with owner verification first."
                .into(),
        ),
        other => ServiceError::Runtime(other.to_string()),
    }
}

fn production_unlocked_for(g: &ServiceInner) -> bool {
    !g.meta.locked
        && !g.meta.offline_session_enforced
        && wire_to_profile(&g.meta.security_profile) == SecurityProfile::PrivateCloud
        && g.monerium_prod_unlocked_fence
            .is_some_and(|(generation, epoch, _)| {
                generation == g.meta.service_generation && epoch == g.meta.policy_epoch
            })
}

fn generate_siwe_nonce() -> String {
    let mut raw = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    hex::encode(raw)
}

fn probe_monerium_tor(data_dir: &Path, tor_available: bool) -> Option<String> {
    if !tor_available {
        return None;
    }
    probe_private_funds_tor_socks(data_dir).map(|raw| normalize_tor_endpoint(&raw))
}

impl DesktopService {
    /// Test-only helper to point `MoneriumClient` at a local `http://127.0.0.1:<port>` mock API.
    #[cfg(test)]
    pub fn set_monerium_loopback_override_for_test(&self, base: Option<String>) {
        let mut g = self.inner.lock().expect("service lock");
        g.monerium_loopback_override = base;
    }

    /// Explicit startup-only crash reconciliation for interrupted `Submitting` SEPA intents.
    pub(crate) fn reconcile_monerium_on_startup(&self) {
        let dir = self.data_dir();
        if reconcile_monerium_interrupted_on_startup(&dir, Utc::now()).is_err() {
            eprintln!("Cloak could not finish Monerium order recovery. Review the pending orders.");
        }
    }

    /// Side-effect-free runtime status probe used by `probe_all_private_rails_status`.
    pub(crate) fn probe_monerium_rail_status(
        &self,
        tor_endpoint: Option<&str>,
    ) -> RailRuntimeStatus {
        let dir = self.data_dir();
        let now = Utc::now();
        let norm_tor = tor_endpoint.map(normalize_tor_endpoint);
        let cfg = load_monerium_config_read_only(&dir).unwrap_or_default();
        let sb_client =
            MoneriumClient::new(dir.clone(), MoneriumEnvironment::Sandbox, norm_tor.clone());
        let pr_client = MoneriumClient::new(
            dir.clone(),
            MoneriumEnvironment::Production,
            norm_tor.clone(),
        );
        let sb = sb_client.session_status(now);
        let pr = pr_client.session_status(now);
        let (env, sess) = if pr.connected {
            (MoneriumEnvironment::Production, pr)
        } else if sb.connected {
            (MoneriumEnvironment::Sandbox, sb)
        } else if cfg.client_id_for(MoneriumEnvironment::Production).is_some()
            && cfg.client_id_for(MoneriumEnvironment::Sandbox).is_none()
        {
            (MoneriumEnvironment::Production, pr)
        } else {
            (MoneriumEnvironment::Sandbox, sb)
        };
        let Ok(journal) = load_monerium_journal_read_only(&dir, env) else {
            return RailRuntimeStatus {
                rail: PrivateFundsRailId::Monerium,
                connection: if sess.connected {
                    RailConnectionState::ConnectedAwaitingSync
                } else {
                    RailConnectionState::NotConnected
                },
                detail: "Order history unavailable. Check storage and reopen Monerium.".into(),
                balance_summary: None,
            };
        };
        let total_cents: u64 = journal
            .balances
            .iter()
            .fold(0u64, |acc, b| acc.saturating_add(b.amount_cents));
        let balance_summary = (sess.connected || total_cents > 0)
            .then(|| format!("{} EURe", format_eur_cents(total_cents)));
        let has_client_id = !sess.client_id.trim().is_empty();
        let has_tor = norm_tor.is_some();
        let transport_ready = !cfg.use_tor || has_tor;
        let (connection, detail) = if sess.connected && transport_ready {
            let route_note = if cfg.use_tor {
                "Private Funds Tor ready"
            } else {
                "Direct HTTPS"
            };
            (
                RailConnectionState::ConnectedSynced,
                format!(
                    "Connected ({}) · {} IBAN(s) · {route_note}.",
                    env.display_name(),
                    journal.ibans.len()
                ),
            )
        } else if sess.connected {
            (
                RailConnectionState::ConnectedAwaitingSync,
                format!(
                    "Connected ({}) · Start Private Funds Tor to sync or submit SEPA orders.",
                    env.display_name()
                ),
            )
        } else if sess.has_pending_oauth {
            (
                RailConnectionState::StagedDisconnected,
                format!(
                    "OAuth PKCE sign-in pending ({}) · Finish callback in browser.",
                    env.display_name()
                ),
            )
        } else if has_client_id {
            (
                RailConnectionState::StagedDisconnected,
                format!(
                    "{} OAuth client_id ready · Sign in to connect IBAN & EURe.",
                    env.display_name()
                ),
            )
        } else {
            (
                RailConnectionState::NotConnected,
                "Configure your Monerium OAuth client_id to connect SEPA Instant <-> EURe.".into(),
            )
        };
        RailRuntimeStatus {
            rail: PrivateFundsRailId::Monerium,
            connection,
            detail,
            balance_summary,
        }
    }

    fn live_monerium_context(
        &self,
        require_unlocked: bool,
    ) -> Result<LiveMoneriumContext, ServiceError> {
        let data_dir = self.data_dir();
        let g = self.inner.lock().expect("service lock");
        if require_unlocked {
            g.require_wallet_unlocked()?;
        }
        let profile = wire_to_profile(&g.meta.security_profile);
        let offline = g.meta.offline_session_enforced;
        let tor_available = g.meta.tor_available;
        let production_unlocked = production_unlocked_for(&g);
        let service_generation = g.meta.service_generation;
        let policy_epoch = g.meta.policy_epoch;
        #[cfg(test)]
        let loopback_override = g.monerium_loopback_override.clone();
        drop(g);

        let use_tor = load_monerium_config_read_only(&data_dir)
            .map(|c| c.use_tor)
            .unwrap_or(true);
        let tor_proxy = probe_monerium_tor(&data_dir, tor_available);
        Ok(LiveMoneriumContext {
            data_dir,
            profile,
            offline,
            use_tor,
            production_unlocked,
            service_generation,
            policy_epoch,
            tor_proxy,
            #[cfg(test)]
            loopback_override,
        })
    }

    fn check_monerium_fence(
        &self,
        expected_gen: u64,
        expected_epoch: u64,
        require_network: bool,
    ) -> Result<(), ServiceError> {
        let data_dir = self.data_dir();
        let use_tor = load_monerium_config_read_only(&data_dir)
            .map(|c| c.use_tor)
            .unwrap_or(true);
        let g = self.lock_inner();
        Self::check_monerium_access_with_tor(
            &g,
            expected_gen,
            expected_epoch,
            require_network,
            use_tor,
        )
    }

    fn check_monerium_access(
        g: &ServiceInner,
        expected_gen: u64,
        expected_epoch: u64,
        require_network: bool,
    ) -> Result<(), ServiceError> {
        let dir = g
            .db_path
            .parent()
            .unwrap_or(&g.workspace_agent.workspace_root);
        let use_tor = load_monerium_config_read_only(dir)
            .map(|c| c.use_tor)
            .unwrap_or(true);
        Self::check_monerium_access_with_tor(
            g,
            expected_gen,
            expected_epoch,
            require_network,
            use_tor,
        )
    }

    fn check_monerium_access_with_tor(
        g: &ServiceInner,
        expected_gen: u64,
        expected_epoch: u64,
        require_network: bool,
        use_tor: bool,
    ) -> Result<(), ServiceError> {
        g.require_wallet_unlocked()?;
        if g.meta.service_generation != expected_gen || g.meta.policy_epoch != expected_epoch {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: expected_epoch,
                got_rev: g.meta.policy_epoch,
                expected_gen,
                got_gen: g.meta.service_generation,
            });
        }
        if require_network {
            let profile = wire_to_profile(&g.meta.security_profile);
            if g.meta.offline_session_enforced || profile != SecurityProfile::PrivateCloud {
                return Err(ServiceError::ExecutionBlocked(
                    "Monerium paused because Cloak posture changed.".into(),
                ));
            }
            #[cfg(test)]
            let allow_no_tor = g.monerium_loopback_override.is_some();
            #[cfg(not(test))]
            let allow_no_tor = false;
            if !allow_no_tor && use_tor && !g.meta.tor_available {
                return Err(ServiceError::ExecutionBlocked(
                    "Private Funds Tor became unavailable; Monerium request aborted.".into(),
                ));
            }
        }
        Ok(())
    }

    fn sync_monerium_policy_epoch(&self) -> Result<(PathBuf, u64, u64), ServiceError> {
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        let (data_dir, live) = {
            let g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
            let dir = g
                .db_path
                .parent()
                .unwrap_or(&g.workspace_agent.workspace_root)
                .to_path_buf();
            (dir, live_posture_from_meta(&g.meta))
        };
        resolve_live_policy_for_mutation(&data_dir, live, Utc::now())
            .map_err(ServiceError::ExecutionBlocked)?;
        Ok((data_dir, live.service_generation, live.policy_epoch))
    }

    fn verify_and_consume_monerium_presence(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<(u64, u64), ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        g.require_wallet_unlocked()?;
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            return Err(ServiceError::PresenceFailed(
                "Fresh verified OS owner presence is required for this Monerium action.".into(),
            ));
        }
        Ok((g.meta.service_generation, g.meta.policy_epoch))
    }

    /// Strictly side-effect-free snapshot of Monerium config, session, journal, and daily cap.
    pub fn monerium_snapshot(
        &self,
        env: MoneriumEnvironment,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let now = Utc::now();
        let ctx = self.live_monerium_context(false)?;
        let (has_pending_oauth_callback, loopback_listening, last_oauth_error) = {
            let g = self.inner.lock().expect("service lock");
            let cb = !g.meta.locked
                && !g.meta.offline_session_enforced
                && g.pending_oauth_callbacks.contains_key("monerium");
            let listening = g
                .monerium_loopback_task
                .as_ref()
                .is_some_and(|h| !h.is_finished());
            (cb, listening, g.monerium_loopback_error.clone())
        };
        let resolved_cid = resolved_monerium_client_id(&ctx.data_dir, env);
        let client = ctx.build_client(env)?;
        let session = client.session_status(now);
        let egress = evaluate_monerium_egress(
            ctx.profile,
            ctx.offline,
            ctx.prefer_tor(),
            ctx.tor_proxy.as_deref(),
            env,
            ctx.production_unlocked,
            false,
        );
        let journal =
            load_monerium_journal_read_only(&ctx.data_dir, env).map_err(map_monerium_err)?;
        let accounting =
            load_monerium_accounting_read_only(&ctx.data_dir).map_err(map_monerium_err)?;
        let daily_spend = accounting.summary_for(env, now);
        self.check_monerium_fence(ctx.service_generation, ctx.policy_epoch, false)?;
        Ok(MoneriumServiceSnapshot {
            environment: env,
            configured_client_id: resolved_cid.as_ref().map(|(cid, _)| cid.clone()),
            client_id_source: resolved_cid.map(|(_, src)| src.to_owned()),
            use_tor: ctx.use_tor,
            active_wallet_address: self.active_evm_wallet_address(),
            session,
            egress,
            journal,
            daily_spend,
            production_unlocked: ctx.production_unlocked,
            has_pending_oauth_callback,
            loopback_listening,
            last_oauth_error,
            service_generation: ctx.service_generation,
            policy_epoch: ctx.policy_epoch,
        })
    }

    /// Field-scoped update of the user-supplied per-environment Monerium OAuth `client_id`.
    pub fn monerium_save_client_id(
        &self,
        env: MoneriumEnvironment,
        client_id: Option<&str>,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        {
            let g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
        }
        let data_dir = self.data_dir();
        let _ = save_monerium_client_id(&data_dir, env, client_id).map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Field-scoped update of Monerium's explicit Tor preference (`true` = require Private Funds
    /// Tor; `false` = explicit direct HTTPS under All modes if Production WAF blocks Tor exits).
    pub fn monerium_set_use_tor(
        &self,
        env: MoneriumEnvironment,
        use_tor: bool,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        {
            let mut g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
            g.monerium_prod_unlocked_fence = None;
        }
        let data_dir = self.data_dir();
        let _ = save_monerium_use_tor(&data_dir, use_tor).map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Unlocks Monerium Production (live EUR mainnet) for the current `(service_generation, policy_epoch)`.
    pub fn monerium_unlock_production(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let ctx = self.live_monerium_context(true)?;
        let egress = evaluate_monerium_egress(
            ctx.profile,
            ctx.offline,
            ctx.prefer_tor(),
            ctx.tor_proxy.as_deref(),
            MoneriumEnvironment::Production,
            true,
            true,
        );
        if !egress.allowed {
            return Err(ServiceError::ExecutionBlocked(
                egress
                    .reason
                    .unwrap_or_else(|| "Monerium Production blocked by current posture.".into()),
            ));
        }
        let mut g = self.inner.lock().expect("service lock");
        g.require_wallet_unlocked()?;
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            return Err(ServiceError::PresenceFailed(
                "Fresh verified OS owner presence is required to unlock Monerium Production."
                    .into(),
            ));
        }
        // A later unlock must not revive a submission that was waiting on storage or token refresh.
        let fence = (
            g.meta.service_generation,
            g.meta.policy_epoch,
            uuid::Uuid::new_v4(),
        );
        g.monerium_prod_unlocked_fence = Some(fence);
        let _ = g.ledger.record_audit(
            "monerium",
            fence.1,
            "monerium_production_unlocked",
            "Unlocked Monerium Production for active session generation.",
        );
        drop(g);
        self.monerium_snapshot(MoneriumEnvironment::Production)
    }

    /// Immediately re-locks Monerium Production live EUR writes.
    pub fn monerium_lock_production(&self) -> Result<(), ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        g.monerium_prod_unlocked_fence = None;
        Ok(())
    }

    /// Starts an OAuth 2.0 PKCE (S256) flow bound to `cloak://oauth/monerium/callback`.
    pub fn monerium_start_oauth(
        &self,
        env: MoneriumEnvironment,
        client_id_override: Option<&str>,
        prefill_email: Option<&str>,
    ) -> Result<MoneriumOAuthStart, ServiceError> {
        self.monerium_start_oauth_with_redirect(env, client_id_override, prefill_email, false)
    }

    /// Starts an OAuth 2.0 PKCE (S256) flow bound either to `cloak://oauth/monerium/callback`
    /// (installed release app deep link) or pre-bound `http://127.0.0.1:47814/oauth/monerium/callback`
    /// (cross-platform dev & unpacked binary loopback listener).
    pub fn monerium_start_oauth_with_redirect(
        &self,
        env: MoneriumEnvironment,
        client_id_override: Option<&str>,
        prefill_email: Option<&str>,
        use_loopback_redirect: bool,
    ) -> Result<MoneriumOAuthStart, ServiceError> {
        let ctx = self.live_monerium_context(true)?;
        {
            let mut g = self.inner.lock().expect("service lock");
            g.abort_monerium_loopback();
            g.monerium_loopback_error = None;
        }
        if let Some(cid) = client_id_override.map(str::trim).filter(|s| !s.is_empty()) {
            let _ =
                save_monerium_client_id(&ctx.data_dir, env, Some(cid)).map_err(map_monerium_err)?;
        }
        let redirect_uri = if use_loopback_redirect {
            MONERIUM_LOOPBACK_REDIRECT_URI
        } else {
            MONERIUM_CLOAK_REDIRECT_URI
        };
        let listener = if use_loopback_redirect {
            Some(
                self.runtime_bridge()
                    .block_on(MoneriumClient::bind_loopback_callback())
                    .map_err(map_monerium_err)?,
            )
        } else {
            None
        };
        let client = ctx.build_client(env)?;
        let started = client
            .start_pkce_oauth(
                ctx.posture(),
                &StartOAuthRequest {
                    client_id: client_id_override,
                    redirect_uri: Some(redirect_uri),
                    prefill_email,
                    skip_kyc_sandbox: !env.is_production(),
                },
                Utc::now(),
            )
            .map_err(map_monerium_err)?;
        if let Some(listener) = listener {
            let inner = std::sync::Arc::clone(&self.inner);
            let sgen = ctx.service_generation;
            let handle = self.runtime_bridge().spawn(async move {
                match MoneriumClient::await_loopback_callback(listener, StdDuration::from_secs(300))
                    .await
                {
                    Ok((code, state)) => {
                        if let Ok(mut g) = inner.lock() {
                            if !g.meta.locked
                                && !g.meta.offline_session_enforced
                                && g.meta.service_generation == sgen
                            {
                                g.pending_oauth_callbacks.insert(
                                    "monerium".into(),
                                    OAuthCallbackParams::from_loopback("monerium", code, state),
                                );
                                g.monerium_loopback_error = None;
                            }
                            g.monerium_loopback_task = None;
                        }
                    }
                    Err(err) => {
                        if let Ok(mut g) = inner.lock() {
                            g.monerium_loopback_error = Some(err.to_string());
                            g.monerium_loopback_task = None;
                        }
                    }
                }
            });
            let mut g = self.inner.lock().expect("service lock");
            g.monerium_loopback_task = Some(handle);
        }
        Ok(started)
    }

    /// Completes the PKCE OAuth exchange using the one-shot in-memory `cloak://oauth/monerium/callback`
    /// handoff (or explicit fallback code/state), enforcing CSRF state match, mandatory Tor, and
    /// generation/epoch fencing before and after network I/O.
    pub fn monerium_complete_oauth_callback(
        &self,
        env: MoneriumEnvironment,
        expected_service_generation: u64,
        expected_policy_epoch: u64,
        manual_override: Option<(String, String)>,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        self.check_monerium_fence(expected_service_generation, expected_policy_epoch, true)?;
        let ctx = self.live_monerium_context(true)?;
        let (code, state) = match manual_override {
            Some((c, s)) if !c.trim().is_empty() && !s.trim().is_empty() => (c, s),
            _ => {
                let cb = self
                    .take_pending_oauth_callback("monerium")
                    .ok_or_else(|| {
                        ServiceError::ExecutionBlocked(
                            "No pending cloak://oauth/monerium/callback handoff in memory.".into(),
                        )
                    })?;
                if let Some(err) = cb.error() {
                    let detail = cb
                        .error_description()
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default();
                    return Err(ServiceError::ExecutionBlocked(format!(
                        "Monerium OAuth returned error '{err}'{detail}"
                    )));
                }
                let code = cb.code().map(str::to_owned).ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "Monerium OAuth callback missing required authorization code.".into(),
                    )
                })?;
                let state = cb.state().map(str::to_owned).ok_or_else(|| {
                    ServiceError::ExecutionBlocked(
                        "Monerium OAuth callback missing required CSRF state parameter.".into(),
                    )
                })?;
                (code, state)
            }
        };
        let client = ctx.build_client(env)?;
        let posture = ctx.posture();
        let connected = self
            .runtime_bridge()
            .block_on(client.exchange_oauth_code(posture, &state, &code, Utc::now()))
            .map_err(map_monerium_err)?;
        if let Err(stale) =
            self.check_monerium_fence(expected_service_generation, expected_policy_epoch, true)
        {
            let _ = client.disconnect_if_current(connected.revision);
            return Err(stale);
        }
        self.monerium_snapshot(env)
    }

    /// Removes sealed Monerium session & pending PKCE tokens locally (works offline).
    pub fn monerium_disconnect(
        &self,
        env: MoneriumEnvironment,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        {
            let mut g = self.inner.lock().expect("service lock");
            g.abort_monerium_loopback();
            g.monerium_loopback_error = None;
            g.pending_oauth_callbacks.remove("monerium");
            if env.is_production() {
                g.monerium_prod_unlocked_fence = None;
            }
        }
        let client = MoneriumClient::new(self.data_dir(), env, None);
        self.runtime_bridge()
            .block_on(client.disconnect_local())
            .map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Syncs `/auth/context`, `/ibans`, `/balances`, and `/orders` over mandatory Tor,
    /// re-checking generation/epoch fence before persisting snapshot updates.
    pub fn monerium_sync(
        &self,
        env: MoneriumEnvironment,
        fallback_address: Option<&str>,
        expected_service_generation: u64,
        expected_policy_epoch: u64,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let check_access =
            || self.check_monerium_fence(expected_service_generation, expected_policy_epoch, true);
        check_access()?;
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(env)?;
        let connection = client.connection_revision();
        let snap = self
            .runtime_bridge()
            .block_on(client.sync_snapshot(ctx.posture(), fallback_address, Utc::now()))
            .map_err(map_monerium_err)?;
        client
            .with_current_connection(connection, || {
                record_monerium_sync_snapshot_with_access(&ctx.data_dir, &snap, || {
                    check_access().map_err(|error| MoneriumError::PolicyBlocked {
                        code: "monerium_access_changed".into(),
                        message: error.to_string(),
                    })
                })
            })
            .map_err(map_monerium_err)?;
        check_access()?;
        self.monerium_snapshot(env)
    }

    /// Builds a deterministic EIP-4361 SIWE + Monerium ownership proof challenge (never signs silently).
    pub fn monerium_build_siwe_challenge(
        &self,
        env: MoneriumEnvironment,
        chain: MoneriumChain,
        address: &str,
    ) -> Result<MoneriumSiweChallenge, ServiceError> {
        let now = Utc::now();
        build_eip4361_siwe_message(
            env,
            chain,
            address,
            &generate_siwe_nonce(),
            now,
            now + Duration::minutes(10),
        )
        .map_err(map_monerium_err)
    }

    /// Links a self-custody EVM or Safe address (`POST /addresses`) after explicit owner presence.
    /// For `SelfCustodyEoa`, verifies the EIP-191 ownership signature locally before network I/O.
    pub fn monerium_link_address(
        &self,
        env: MoneriumEnvironment,
        target: (&str, &str, MoneriumChain, MoneriumAccountKind),
        signature_hex: &str,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let (profile_id, address, chain, account_kind) = target;
        if profile_id.trim().is_empty() {
            return Err(ServiceError::ExecutionBlocked(
                "Sync your Monerium profile first so a valid profile ID is available.".into(),
            ));
        }
        if account_kind == MoneriumAccountKind::SelfCustodyEoa {
            verify_eoa_eip191_signature(address, MONERIUM_OWNERSHIP_MESSAGE, signature_hex)
                .map_err(map_monerium_err)?;
        }
        let (sgen, epoch) = self.verify_and_consume_monerium_presence(presence)?;
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(env)?;
        let _ = self
            .runtime_bridge()
            .block_on(client.link_address(
                ctx.posture(),
                profile_id,
                address,
                chain,
                signature_hex,
                Utc::now(),
            ))
            .map_err(map_monerium_err)?;
        self.check_monerium_fence(sgen, epoch, true)?;
        let _ = self.monerium_sync(env, Some(address), sgen, epoch);
        self.monerium_snapshot(env)
    }

    /// Signs Monerium's ownership proof inside `cloak-wallet` (zero key exposure) after fresh
    /// verified OS owner presence and submits `POST /addresses`.
    pub fn monerium_sign_and_link_address(
        &self,
        env: MoneriumEnvironment,
        profile_id: &str,
        address: &str,
        chain: MoneriumChain,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        if profile_id.trim().is_empty() {
            return Err(ServiceError::ExecutionBlocked(
                "Sync your Monerium profile first so a valid profile ID is available.".into(),
            ));
        }
        let (sgen, epoch) = self.verify_and_consume_monerium_presence(presence)?;
        let (signed_addr, signature_hex) = self.wallet_personal_sign_message(
            MONERIUM_OWNERSHIP_MESSAGE,
            Some(address),
            "monerium_link_address",
        )?;
        verify_eoa_eip191_signature(&signed_addr, MONERIUM_OWNERSHIP_MESSAGE, &signature_hex)
            .map_err(map_monerium_err)?;
        self.check_monerium_fence(sgen, epoch, true)?;
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(env)?;
        let _ = self
            .runtime_bridge()
            .block_on(client.link_address(
                ctx.posture(),
                profile_id,
                &signed_addr,
                chain,
                &signature_hex,
                Utc::now(),
            ))
            .map_err(map_monerium_err)?;
        self.check_monerium_fence(sgen, epoch, true)?;
        let _ = self.monerium_sync(env, Some(&signed_addr), sgen, epoch);
        self.monerium_snapshot(env)
    }

    /// Builds Ledger/Trezor USB HID personal-message packets and/or verifies a hardware signature.
    pub fn monerium_hardware_sign_message(&self, req: Value) -> Result<Value, ServiceError> {
        self.wallet_hardware_sign_message(req)
    }

    /// Provisions a dedicated SEPA Instant IBAN (`POST /ibans`) after explicit owner presence.
    pub fn monerium_provision_iban(
        &self,
        env: MoneriumEnvironment,
        address: &str,
        chain: MoneriumChain,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let (sgen, epoch) = self.verify_and_consume_monerium_presence(presence)?;
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(env)?;
        let res = self
            .runtime_bridge()
            .block_on(client.provision_iban(ctx.posture(), address, chain, Utc::now()))
            .map_err(map_monerium_err)?;
        self.check_monerium_fence(sgen, epoch, true)?;
        let _ = self.monerium_sync(env, Some(address), sgen, epoch);
        if res
            .get("movedRequired")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(ServiceError::ExecutionBlocked(
                "This profile already has a dedicated IBAN. Use 'Move IBAN to Selected Chain' on your existing IBAN row to reassign it."
                    .into(),
            ));
        }
        self.monerium_snapshot(env)
    }

    /// Moves an existing dedicated SEPA IBAN (`PATCH /ibans/{iban}`) to another linked wallet
    /// address or chain after explicit owner presence.
    pub fn monerium_move_iban(
        &self,
        env: MoneriumEnvironment,
        iban: &str,
        address: &str,
        chain: MoneriumChain,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let (sgen, epoch) = self.verify_and_consume_monerium_presence(presence)?;
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(env)?;
        let _ = self
            .runtime_bridge()
            .block_on(client.move_iban(ctx.posture(), iban, address, chain, Utc::now()))
            .map_err(map_monerium_err)?;
        self.check_monerium_fence(sgen, epoch, true)?;
        let _ = self.monerium_sync(env, Some(address), sgen, epoch);
        self.monerium_snapshot(env)
    }

    /// Phase 1: Prepares a deterministic ERC-7730 clear-sign preview + durable pre-broadcast
    /// `MoneriumOrderIntent` bound to `ApprovalBindingV3` and live `PolicyEpochStore`.
    pub fn monerium_prepare_redeem_order(
        &self,
        req: &MoneriumPrepareOrderParams,
    ) -> Result<MoneriumPreparedOrder, ServiceError> {
        let (data_dir, _, _) = self.sync_monerium_policy_epoch()?;
        let amount_cents = parse_eur_to_cents(&req.amount_eur).map_err(map_monerium_err)?;
        let use_tor = load_monerium_config_read_only(&data_dir)
            .map(|c| c.use_tor)
            .unwrap_or(true);
        prepare_monerium_redeem_order(
            &data_dir,
            &PrepareRedeemOrderInput {
                env: req.environment,
                chain: req.chain,
                account_kind: req.account_kind,
                source_address: &req.source_address,
                recipient_name: &req.recipient_name,
                recipient_kind: req.recipient_kind,
                recipient_country: req.recipient_country.as_deref(),
                recipient_iban: &req.recipient_iban,
                amount_cents,
                memo: req.memo.as_deref(),
                source_draft_id: req.source_draft_id.as_deref(),
                approving_principal_id: self.owner_principal_id,
                approving_device_id: &self.device_id,
                via_tor: use_tor,
                ttl_seconds: 300,
            },
            Utc::now(),
        )
        .map_err(map_monerium_err)
    }

    /// Phase 2 (Native Cloak Wallet EOA Signing): Verifies fresh owner presence FIRST, signs
    /// `placeOrderMessage` inside `cloak-wallet` (zero key exposure), then executes the order.
    pub fn monerium_sign_and_execute_redeem_order(
        &self,
        env: MoneriumEnvironment,
        intent_id: &str,
        risk_acknowledged: bool,
        expected_service_generation: u64,
        expected_policy_epoch: u64,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumExecutionResult, ServiceError> {
        let original_unlock = {
            let g = self.lock_inner();
            Self::check_monerium_access(&g, expected_service_generation, expected_policy_epoch, true)?;
            g.monerium_prod_unlocked_fence
        };
        let (data_dir, _, _) = self.sync_monerium_policy_epoch()?;
        let existing_journal =
            load_monerium_journal_read_only(&data_dir, env).map_err(map_monerium_err)?;
        let intent_preview = existing_journal
            .intents
            .iter()
            .find(|i| i.intent_id == intent_id)
            .ok_or_else(|| ServiceError::NotFound(format!("Monerium order intent '{intent_id}'")))?
            .clone();
        if intent_preview.phase != MoneriumOrderPhase::Prepared {
            return Err(ServiceError::ExecutionBlocked(
                "Reopen the original Monerium order.".into(),
            ));
        }
        if intent_preview.account_kind != MoneriumAccountKind::SelfCustodyEoa {
            return Err(ServiceError::ExecutionBlocked(
                "One-click Cloak Wallet signing applies to Self-Custody EOA orders; Safe v1.4.1 requires EIP-1271 signatures."
                    .into(),
            ));
        }
        let _ = self.verify_and_consume_monerium_presence(presence)?;
        let (_, signature_hex) = self.wallet_personal_sign_message(
            &intent_preview.preview.place_order_message,
            Some(&intent_preview.source_address),
            "monerium_sepa_redeem",
        )?;
        self.execute_redeem_order_after_presence(
            &intent_preview,
            &data_dir,
            original_unlock,
            &MoneriumExecuteOrderParams {
                environment: env,
                intent_id: intent_id.to_owned(),
                signature_hex,
                risk_acknowledged,
                expected_service_generation,
                expected_policy_epoch,
            },
        )
    }

    /// Phase 2: Revalidates owner presence, EOA EIP-191 signature (when EOA), `PolicyEpochStore`,
    /// `ApprovalBindingV3`, Tor/direct posture, Production opt-in, durable daily EUR cap, and
    /// anti-double-send journal before submitting `POST /orders`.
    pub fn monerium_execute_redeem_order(
        &self,
        req: &MoneriumExecuteOrderParams,
        presence: &PresenceEvidence,
    ) -> Result<MoneriumExecutionResult, ServiceError> {
        let original_unlock = {
            let g = self.lock_inner();
            Self::check_monerium_access(
                &g,
                req.expected_service_generation,
                req.expected_policy_epoch,
                true,
            )?;
            g.monerium_prod_unlocked_fence
        };
        let (data_dir, _, _) = self.sync_monerium_policy_epoch()?;
        let existing_journal = load_monerium_journal_read_only(&data_dir, req.environment)
            .map_err(map_monerium_err)?;
        let intent_preview = existing_journal
            .intents
            .iter()
            .find(|i| i.intent_id == req.intent_id)
            .ok_or_else(|| {
                ServiceError::NotFound(format!("Monerium order intent '{}'", req.intent_id))
            })?
            .clone();
        if intent_preview.phase != MoneriumOrderPhase::Prepared {
            return Err(ServiceError::ExecutionBlocked(
                "Reopen the original Monerium order.".into(),
            ));
        }
        if intent_preview.account_kind == MoneriumAccountKind::SelfCustodyEoa {
            verify_eoa_eip191_signature(
                &intent_preview.source_address,
                &intent_preview.preview.place_order_message,
                &req.signature_hex,
            )
            .map_err(map_monerium_err)?;
        }

        self.verify_and_consume_monerium_presence(presence)?;
        self.execute_redeem_order_after_presence(&intent_preview, &data_dir, original_unlock, req)
    }

    fn execute_redeem_order_after_presence(
        &self,
        intent_preview: &MoneriumOrderIntent,
        data_dir: &Path,
        original_unlock: Option<(u64, u64, uuid::Uuid)>,
        req: &MoneriumExecuteOrderParams,
    ) -> Result<MoneriumExecutionResult, ServiceError> {
        if intent_preview.account_kind == MoneriumAccountKind::SelfCustodyEoa {
            verify_eoa_eip191_signature(
                &intent_preview.source_address,
                &intent_preview.preview.place_order_message,
                &req.signature_hex,
            )
            .map_err(map_monerium_err)?;
        }
        let ctx = self.live_monerium_context(true)?;
        let client = ctx.build_client(req.environment)?;
        let connection = client.connection_revision();
        let input = BeginMoneriumExecutionInput {
            env: req.environment,
            intent_id: &req.intent_id,
            profile: ctx.profile,
            offline_enforced: ctx.offline,
            prefer_tor: ctx.prefer_tor(),
            tor_socks_proxy: ctx.tor_proxy.as_deref(),
            production_opted_in: ctx.production_unlocked,
            risk_acknowledged: req.risk_acknowledged,
            owner_verified: true,
        };
        let check_access = |g: &ServiceInner| {
            Self::check_monerium_access(
                g,
                req.expected_service_generation,
                req.expected_policy_epoch,
                true,
            )?;
            if req.environment.is_production()
                && (g.monerium_prod_unlocked_fence != original_unlock
                    || !production_unlocked_for(g))
            {
                return Err(map_monerium_err(MoneriumError::ProductionOptInRequired));
            }
            Ok(())
        };
        let current_access = || {
            client
                .with_current_connection(connection, || Ok(check_access(&self.lock_inner())))
                .map_err(map_monerium_err)?
        };
        current_access()?;
        let reserved = reserve_verified_monerium_execution(data_dir, &input, Utc::now())
            .map_err(map_monerium_err)?;

        // A session refresh can fail with an HTTP status of its own. It is never an order response.
        let submission = self
            .runtime_bridge()
            .block_on(client.prepare_redeem_submission(
                ctx.posture(),
                &SubmitRedeemOrderRequest {
                    chain: reserved.chain,
                    address: &reserved.source_address,
                    amount_cents: reserved.amount_cents,
                    recipient_iban: &reserved.recipient_iban,
                    recipient_name: &reserved.recipient_name,
                    recipient_kind: reserved.recipient_kind,
                    recipient_country: reserved.recipient_country.as_deref(),
                    memo: reserved.memo.as_deref(),
                    message: &reserved.preview.place_order_message,
                    signature: &req.signature_hex,
                },
                Utc::now(),
            ));
        let before_send_error = |cause, cleanup: Result<MoneriumOrderIntent, MoneriumError>| {
            if cleanup.is_ok_and(|intent| intent.release_confirmed) {
                cause
            } else {
                ServiceError::ExecutionBlocked(format!(
                    "{cause} Reopen this order to check its status and daily allowance before trying again."
                ))
            }
        };
        let send = match submission
            .map_err(map_monerium_err)
            .and_then(|send| current_access().map(|()| send))
        {
            Ok(send) => send,
            Err(error) => {
                let cleanup = cancel_prepared_monerium_execution(
                    data_dir,
                    req.environment,
                    &req.intent_id,
                    Utc::now(),
                );
                return Err(before_send_error(error, cleanup));
            }
        };
        // The journal alone decides whether Cancel or this claim won. A failed claim
        // gives this caller no authority to send or release the hold.
        claim_verified_monerium_execution(data_dir, &input, Utc::now())
            .map_err(map_monerium_err)?;
        let result = self.runtime_bridge().block_on(async {
            current_access()?;
            if !reserved.can_submit_at(Utc::now()) {
                return Err(ServiceError::ExecutionBlocked(
                    "The order review expired before submission.".into(),
                ));
            }
            Ok(send.await)
        });
        let result = match result {
            Ok(response) => response,
            Err(error) => {
                // Only the winning caller knows the send future was never polled.
                let cleanup = finalize_monerium_execution(
                    data_dir,
                    req.environment,
                    &req.intent_id,
                    None,
                    None,
                    Some("The order was not sent. Access changed or the review expired."),
                    Utc::now(),
                );
                return Err(before_send_error(error, cleanup));
            }
        };
        let (order, uncertain, refusal) = match &result {
            Ok(order) => (Some(order), None, None),
            Err(MoneriumError::ApiError { status, .. })
                if (400..500).contains(status) && !is_ambiguous_http_status(*status) =>
            {
                (
                    None,
                    None,
                    Some(format!("Monerium declined the order (HTTP {status}).")),
                )
            }
            Err(_) => (
                None,
                Some("The order response could not be verified."),
                None,
            ),
        };
        let intent = finalize_monerium_execution(
            data_dir,
            req.environment,
            &req.intent_id,
            order,
            uncertain,
            refusal.as_deref(),
            Utc::now(),
        )
        .map_err(|_| ServiceError::Runtime(
            "The order result could not be saved. Reopen Monerium to check this order before doing anything else.".into(),
        ))?;
        self.check_monerium_fence(
            req.expected_service_generation,
            req.expected_policy_epoch,
            false,
        )?;
        match intent.phase {
            MoneriumOrderPhase::Submitted | MoneriumOrderPhase::Processed => {}
            MoneriumOrderPhase::Failed => {
                return Err(ServiceError::ExecutionBlocked(
                    "Monerium declined the order.".into(),
                ));
            }
            _ => {
                return Err(ServiceError::Runtime(
                    "Order status unknown. Review this order in Monerium.".into(),
                ));
            }
        }
        let submitted_order = result.map_err(map_monerium_err)?;
        let _ = self.record_clear_sign_outcome(&ClearSignActivityRecord {
            attempt_id: intent.intent_id.clone(),
            proposal_id: format!("monerium-{}", intent.intent_id),
            rail_key: format!("{:?}", PrivateFundsRailId::Monerium),
            headline: format!(
                "SEPA Redeem → {} ({})",
                intent.recipient_name,
                intent.environment.display_name()
            ),
            detail: format!(
                "Order {} · {} · {}",
                submitted_order.id,
                intent.chain.display_name(),
                format_iban_display(&intent.recipient_iban)
            ),
            amount_display: intent.preview.amount_eur_formatted.clone(),
            outcome: ActivityOutcome::Submitted,
            tx_hash: Some(submitted_order.id.clone()),
            updated_at: Utc::now().to_rfc3339(),
        });
        let daily_spend = load_monerium_accounting_read_only(data_dir)
            .map_err(map_monerium_err)?
            .summary_for(req.environment, Utc::now());
        Ok(MoneriumExecutionResult {
            intent,
            order: submitted_order,
            daily_spend,
        })
    }

    pub fn monerium_cancel_prepared_order(
        &self,
        env: MoneriumEnvironment,
        intent_id: &str,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let dir = self.data_dir();
        self.lock_inner().require_wallet_unlocked()?;
        cancel_prepared_monerium_execution(&dir, env, intent_id, Utc::now())
            .map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Activity reads the same order records as the original review, including late updates.
    pub fn monerium_activity(&self) -> Result<Vec<MoneriumOrderIntent>, ServiceError> {
        let dir = self.data_dir();
        let (generation, epoch) = {
            let g = self.lock_inner();
            g.require_wallet_unlocked()?;
            (g.meta.service_generation, g.meta.policy_epoch)
        };
        let mut orders = Vec::new();
        for env in [
            MoneriumEnvironment::Sandbox,
            MoneriumEnvironment::Production,
        ] {
            let journal = load_monerium_journal_read_only(&dir, env).map_err(map_monerium_err)?;
            orders.extend(journal.intents.into_iter().filter(|order| {
                !matches!(
                    order.phase,
                    MoneriumOrderPhase::Prepared | MoneriumOrderPhase::Cancelled
                )
            }));
        }
        self.check_monerium_fence(generation, epoch, false)?;
        Ok(orders)
    }

    /// Dismisses a pending MCP agent SEPA order draft.
    pub fn monerium_dismiss_draft(
        &self,
        env: MoneriumEnvironment,
        draft_id: &str,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        {
            let g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
        }
        let _ =
            dismiss_monerium_draft(&self.data_dir(), env, draft_id).map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Clears displayed order receipts while preserving durable daily EUR accounting & active intents.
    pub fn monerium_clear_display_history(
        &self,
        env: MoneriumEnvironment,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        {
            let g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
        }
        clear_monerium_display_history(&self.data_dir(), env).map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }

    /// Updates the durable daily EUR spend cap (raising the cap requires fresh owner presence).
    pub fn monerium_update_daily_limit(
        &self,
        env: MoneriumEnvironment,
        new_limit_cents: u64,
        presence: Option<&PresenceEvidence>,
    ) -> Result<MoneriumServiceSnapshot, ServiceError> {
        let data_dir = self.data_dir();
        let current = load_monerium_accounting_read_only(&data_dir)
            .map_err(map_monerium_err)?
            .limit_for(env);
        if new_limit_cents > current {
            let ev = presence.ok_or_else(|| {
                ServiceError::PresenceFailed(
                    "Raising the daily EUR cap requires fresh verified OS owner presence.".into(),
                )
            })?;
            let _ = self.verify_and_consume_monerium_presence(ev)?;
        } else {
            let g = self.inner.lock().expect("service lock");
            g.require_wallet_unlocked()?;
        }
        let _ = update_monerium_daily_limit(&data_dir, env, new_limit_cents, Utc::now())
            .map_err(map_monerium_err)?;
        self.monerium_snapshot(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::types::LifecycleEvent;
    use crate::domains::wallet_review::private_funds_policy::{
        PostureEvalInput, evaluate_private_funds_posture,
    };
    use crate::host_readonly::DeepLinkAction;
    use cloak_core::colony_crypto::personal_sign_utf8;
    use cloak_core::monerium::{MONERIUM_API_V2_ACCEPT, MoneriumOrderPhase};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const TEST_KEY: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const TEST_ADDR: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
    const OTHER_KEY: &str = "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";

    fn open_unlocked_private_cloud(tmp: &TempDir) -> DesktopService {
        let svc = DesktopService::open_fixture_pilot(tmp.path()).expect("open fixture svc");
        svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
            .expect("unlock");
        svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ))
        .expect("switch to PrivateCloud");
        svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
            .expect("unlock after profile change");
        svc.handle_lifecycle_event(LifecycleEvent::TorAvailabilityChanged(true))
            .expect("enable tor");
        svc
    }

    fn spawn_mock_monerium_http(
        rt: &crate::runtime_bridge::RuntimeBridge,
        fail_orders_503: Arc<AtomicBool>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("local_addr");
            let handle = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let fail_503 = Arc::clone(&fail_orders_503);
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 16_384];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or("");
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or("");
                        let path = parts.next().unwrap_or("");
                        let has_v2 = req.to_ascii_lowercase().contains(
                            &format!("accept: {MONERIUM_API_V2_ACCEPT}").to_ascii_lowercase(),
                        );
                        let (status, body) = if !has_v2 {
                            (
                                "406 Not Acceptable",
                                r#"{"code":"missing_v2_accept"}"#.to_owned(),
                            )
                        } else if method == "POST" && path == "/auth/token" {
                            (
                                "200 OK",
                                serde_json::json!({
                                    "access_token": "tok_secret_access_123",
                                    "refresh_token": "tok_secret_refresh_456",
                                    "token_type": "Bearer",
                                    "expires_in": 3600
                                })
                                .to_string(),
                            )
                        } else if method == "GET" && path == "/auth/context" {
                            (
                                "200 OK",
                                serde_json::json!({
                                    "userId": "usr-gpui-1",
                                    "email": "owner@example.org",
                                    "name": "Owner",
                                    "roles": ["user"],
                                    "defaultProfile": "prof-gpui-1",
                                    "profiles": [{
                                        "id": "prof-gpui-1",
                                        "kind": "personal",
                                        "name": "Owner",
                                        "state": "approved"
                                    }]
                                })
                                .to_string(),
                            )
                        } else if method == "GET" && path == "/ibans" {
                            (
                                "200 OK",
                                serde_json::json!({
                                    "ibans": [{
                                        "iban": "IS140159260076545510730339",
                                        "bic": "EURIISREXXX",
                                        "address": TEST_ADDR,
                                        "chain": "chiado",
                                        "profile": "prof-gpui-1",
                                        "state": "approved",
                                        "name": "Owner",
                                        "emailNotifications": false
                                    }]
                                })
                                .to_string(),
                            )
                        } else if method == "GET" && path.starts_with("/balances/") {
                            (
                                "200 OK",
                                serde_json::json!({
                                    "balances": [{ "currency": "eur", "amount": "250.00" }]
                                })
                                .to_string(),
                            )
                        } else if method == "GET" && path == "/orders" {
                            ("200 OK", serde_json::json!({ "orders": [] }).to_string())
                        } else if method == "POST" && path == "/addresses" {
                            ("200 OK", serde_json::json!({ "linked": true }).to_string())
                        } else if method == "POST" && path == "/ibans" {
                            (
                                "200 OK",
                                serde_json::json!({ "status": "provisioning" }).to_string(),
                            )
                        } else if method == "POST" && path == "/orders" {
                            if fail_503.load(Ordering::SeqCst) {
                                (
                                    "503 Service Unavailable",
                                    r#"{"message":"upstream timeout"}"#.to_owned(),
                                )
                            } else {
                                (
                                    "200 OK",
                                    serde_json::json!({
                                        "id": "ord-gpui-77",
                                        "profile": "prof-gpui-1",
                                        "kind": "redeem",
                                        "state": "placed",
                                        "amount": "45.00",
                                        "currency": "eur",
                                        "chain": "chiado",
                                        "address": TEST_ADDR,
                                        "memo": "Invoice 77"
                                    })
                                    .to_string(),
                                )
                            }
                        } else {
                            ("404 Not Found", r#"{"error":"not_found"}"#.to_owned())
                        };
                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    });
                }
            });
            (format!("http://{addr}"), handle)
        })
    }

    #[test]
    fn monerium_snapshot_is_side_effect_free_and_enforces_mandatory_tor() {
        let tmp = TempDir::new().expect("tempdir");
        let svc = open_unlocked_private_cloud(&tmp);

        let snap = svc
            .monerium_snapshot(MoneriumEnvironment::Sandbox)
            .expect("read-only snapshot");
        assert!(!snap.session.connected);
        assert!(snap.configured_client_id.is_none());
        assert!(!tmp.path().join("monerium").exists());

        // Mandatory Private Funds Tor: without Tor proxy, Monerium MUST block (zero clearnet downgrade).
        let no_tor = evaluate_private_funds_posture(&PostureEvalInput {
            rail: PrivateFundsRailId::Monerium,
            profile: SecurityProfile::PrivateCloud,
            offline_enforced: false,
            private_funds_tor_available: false,
            locked: false,
            lock_reason: None,
            monerium_is_production: false,
            monerium_prod_opted_in: false,
            is_consequential_write: false,
        });
        assert!(!no_tor.network_allowed && !no_tor.writes_allowed);
        assert_eq!(no_tor.status_code, "private_funds_tor_required");

        // AnonCloud is blocked (KYC-linked IBAN); LocalOnly & Offline require hard teardown.
        for (prof, off, expect_teardown) in [
            (SecurityProfile::AnonCloud, false, false),
            (SecurityProfile::LocalOnly, false, true),
            (SecurityProfile::PrivateCloud, true, true),
        ] {
            let dec = evaluate_private_funds_posture(&PostureEvalInput {
                rail: PrivateFundsRailId::Monerium,
                profile: prof,
                offline_enforced: off,
                private_funds_tor_available: true,
                locked: false,
                lock_reason: None,
                monerium_is_production: false,
                monerium_prod_opted_in: false,
                is_consequential_write: true,
            });
            assert!(!dec.network_allowed && !dec.writes_allowed);
            assert_eq!(dec.requires_hard_teardown, expect_teardown);
        }

        // Starting OAuth without Tor proxy in real mode is blocked cleanly.
        svc.monerium_save_client_id(MoneriumEnvironment::Sandbox, Some("user-cid-001"))
            .expect("save client_id");
        svc.handle_lifecycle_event(LifecycleEvent::TorAvailabilityChanged(false))
            .expect("disable tor");
        let err = svc
            .monerium_start_oauth(MoneriumEnvironment::Sandbox, None, None)
            .unwrap_err();
        assert!(matches!(err, ServiceError::ExecutionBlocked(_)));
    }

    #[test]
    fn monerium_oauth_deep_link_siwe_and_signed_order_lifecycle_end_to_end() {
        let tmp = TempDir::new().expect("tempdir");
        let svc = open_unlocked_private_cloud(&tmp);
        let fail_503 = Arc::new(AtomicBool::new(false));
        let (base_url, server) =
            spawn_mock_monerium_http(svc.runtime_bridge(), Arc::clone(&fail_503));
        svc.set_monerium_loopback_override_for_test(Some(base_url));

        // 1. User-supplied client_id is required; never falls back to hardcoded defaults.
        assert!(
            svc.monerium_start_oauth(MoneriumEnvironment::Sandbox, None, None)
                .is_err()
        );
        let saved = svc
            .monerium_save_client_id(MoneriumEnvironment::Sandbox, Some("sean-sandbox-client"))
            .expect("save client_id");
        assert_eq!(
            saved.configured_client_id.as_deref(),
            Some("sean-sandbox-client")
        );

        // 2. Start PKCE OAuth with strict cloak://oauth/monerium/callback redirect URI.
        let started = svc
            .monerium_start_oauth(
                MoneriumEnvironment::Sandbox,
                None,
                Some("owner@example.org"),
            )
            .expect("start oauth");
        assert_eq!(started.redirect_uri, MONERIUM_CLOAK_REDIRECT_URI);
        assert!(started.auth_url.contains("client_id=sean-sandbox-client"));

        // 3. Deliver cloak://oauth/monerium/callback deep link with wrong CSRF state -> rejected!
        let bad_action = svc
            .handle_deep_link("cloak://oauth/monerium/callback?code=CODE_1&state=WRONG_STATE")
            .expect("accept callback");
        assert_eq!(
            bad_action,
            DeepLinkAction::OAuthCallbackRedacted {
                provider: "monerium".into()
            }
        );
        let meta = svc.snapshot().expect("snap");
        assert!(
            svc.monerium_complete_oauth_callback(
                MoneriumEnvironment::Sandbox,
                meta.service_generation,
                meta.policy_epoch,
                None,
            )
            .is_err()
        );

        // 4. Deliver valid callback and verify generation-fenced completion!
        svc.handle_deep_link(&format!(
            "cloak://oauth/monerium/callback?code=CODE_GOOD&state={}",
            started.state
        ))
        .expect("accept valid callback");
        // Stale generation must be rejected before consuming callback.
        assert!(matches!(
            svc.monerium_complete_oauth_callback(
                MoneriumEnvironment::Sandbox,
                meta.service_generation.saturating_sub(1),
                meta.policy_epoch,
                None,
            ),
            Err(ServiceError::StaleRevisionOrGeneration { .. })
        ));
        let connected = svc
            .monerium_complete_oauth_callback(
                MoneriumEnvironment::Sandbox,
                meta.service_generation,
                meta.policy_epoch,
                None,
            )
            .expect("complete oauth");
        assert!(connected.session.connected);
        assert_eq!(
            connected.session.default_profile.as_deref(),
            Some("prof-gpui-1")
        );

        // 5. Sync over live API and verify IBAN + balance populate honestly.
        let synced = svc
            .monerium_sync(
                MoneriumEnvironment::Sandbox,
                Some(TEST_ADDR),
                meta.service_generation,
                meta.policy_epoch,
            )
            .expect("sync");
        assert_eq!(synced.journal.ibans.len(), 1);
        assert_eq!(synced.journal.balances[0].amount_cents, 25_000);

        // 6. SIWE challenge & EOA EIP-191 ownership verification (wrong signer blocked!).
        let siwe = svc
            .monerium_build_siwe_challenge(
                MoneriumEnvironment::Sandbox,
                MoneriumChain::Gnosis,
                TEST_ADDR,
            )
            .expect("siwe");
        assert!(siwe.siwe_message.contains("Chain ID: 10200"));
        let presence = PresenceEvidence::simulated_verified(meta.service_generation);
        let wrong_sig = personal_sign_utf8(OTHER_KEY, MONERIUM_OWNERSHIP_MESSAGE).expect("sign");
        assert!(
            svc.monerium_link_address(
                MoneriumEnvironment::Sandbox,
                (
                    "prof-gpui-1",
                    TEST_ADDR,
                    MoneriumChain::Gnosis,
                    MoneriumAccountKind::SelfCustodyEoa,
                ),
                &wrong_sig,
                &presence,
            )
            .is_err()
        );
        let good_owner_sig =
            personal_sign_utf8(TEST_KEY, MONERIUM_OWNERSHIP_MESSAGE).expect("sign");
        svc.monerium_link_address(
            MoneriumEnvironment::Sandbox,
            (
                "prof-gpui-1",
                TEST_ADDR,
                MoneriumChain::Gnosis,
                MoneriumAccountKind::SelfCustodyEoa,
            ),
            &good_owner_sig,
            &presence,
        )
        .expect("link address");

        // 7. Phase 1 prepare + Phase 2 execute with EIP-191 verification & durable daily cap.
        let prepared = svc
            .monerium_prepare_redeem_order(&MoneriumPrepareOrderParams {
                environment: MoneriumEnvironment::Sandbox,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: TEST_ADDR.into(),
                recipient_name: "Northwind GmbH".into(),
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE".into()),
                recipient_iban: "DE89370400440532013000".into(),
                amount_eur: "45.00".into(),
                memo: Some("Invoice 77".into()),
                source_draft_id: None,
            })
            .expect("prepare");
        let order_sig = personal_sign_utf8(TEST_KEY, &prepared.intent.preview.place_order_message)
            .expect("sign placeOrderMessage");
        let exec = svc
            .monerium_execute_redeem_order(
                &MoneriumExecuteOrderParams {
                    environment: MoneriumEnvironment::Sandbox,
                    intent_id: prepared.intent.intent_id.clone(),
                    signature_hex: order_sig,
                    risk_acknowledged: true,
                    expected_service_generation: meta.service_generation,
                    expected_policy_epoch: meta.policy_epoch,
                },
                &presence,
            )
            .expect("execute order");
        assert_eq!(exec.order.id, "ord-gpui-77");
        assert_eq!(exec.daily_spend.used_cents, 4_500);

        // Clearing displayed history MUST preserve durable daily EUR spend accounting!
        let after_clear = svc
            .monerium_clear_display_history(MoneriumEnvironment::Sandbox)
            .expect("clear history");
        assert!(after_clear.journal.orders.is_empty());
        assert_eq!(after_clear.daily_spend.used_cents, 4_500);

        // 8. Ambiguous HTTP 503 MUST leave intent in Reconciling (blocks double-send!).
        fail_503.store(true, Ordering::SeqCst);
        let prep2 = svc
            .monerium_prepare_redeem_order(&MoneriumPrepareOrderParams {
                environment: MoneriumEnvironment::Sandbox,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: TEST_ADDR.into(),
                recipient_name: "Northwind GmbH".into(),
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE".into()),
                recipient_iban: "DE89370400440532013000".into(),
                amount_eur: "20.00".into(),
                memo: None,
                source_draft_id: None,
            })
            .expect("prepare 2");
        let sig2 = personal_sign_utf8(TEST_KEY, &prep2.intent.preview.place_order_message)
            .expect("sign 2");
        assert!(
            svc.monerium_execute_redeem_order(
                &MoneriumExecuteOrderParams {
                    environment: MoneriumEnvironment::Sandbox,
                    intent_id: prep2.intent.intent_id.clone(),
                    signature_hex: sig2,
                    risk_acknowledged: true,
                    expected_service_generation: meta.service_generation,
                    expected_policy_epoch: meta.policy_epoch,
                },
                &presence,
            )
            .is_err()
        );
        let snap_after_503 = svc
            .monerium_snapshot(MoneriumEnvironment::Sandbox)
            .expect("snap");
        let rec_intent = snap_after_503
            .journal
            .intents
            .iter()
            .find(|i| i.intent_id == prep2.intent.intent_id)
            .expect("intent");
        assert_eq!(rec_intent.phase, MoneriumOrderPhase::Reconciling);

        // 9. Production unlock clears unconditionally on Offline / LocalOnly / Lock!
        let prod_snap = svc
            .monerium_unlock_production(&presence)
            .expect("unlock prod");
        assert!(prod_snap.production_unlocked);
        svc.handle_lifecycle_event(LifecycleEvent::OfflineEnforced(true))
            .expect("offline");
        let after_offline = svc
            .monerium_snapshot(MoneriumEnvironment::Production)
            .expect("snap");
        assert!(!after_offline.production_unlocked);
        assert!(!after_offline.egress.allowed);

        server.abort();
    }
}
