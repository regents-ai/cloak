//! Single-owner DesktopService domain for OpenRouter Agent Credit Purchases (MPP via Tempo).
//!
//! Coordinates encrypted Management Key storage (`openrouter_management` in `credentials.enc`),
//! shared Cloak Tempo wallet (`WalletKind::Tempo`) balance queries & signing, Owner Presence
//! confirmation, Door `SpendLedger` reservation/settlement, crash-safe journal persistence,
//! and status polling / 24h unpaid idempotency recovery over Cloak's Tor/pinned HTTP client.

use std::path::Path;

use chrono::{Duration as ChronoDuration, Utc};
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey};
use cloak_core::openrouter_credits::{
    OPENROUTER_AWAITING_SUPPORT_SECS, OPENROUTER_CREDITS_PURCHASES_URL, OPENROUTER_CREDITS_URL,
    OPENROUTER_IDEMPOTENCY_WINDOW_SECS, OPENROUTER_MANAGEMENT_KEY_ID, OPENROUTER_TEMPO_CHAIN_ID,
    OPENROUTER_TEMPO_RPC_URL, OpenRouterAccountCredits, OpenRouterCreditJournal,
    OpenRouterCreditQuote, OpenRouterPurchasePhase, OpenRouterPurchaseRecord,
    OpenRouterRecoverOutcome, OpenRouterSubmitOutcome, OpenRouterTempoToken,
    OpenRouterTempoWalletBalances, apply_poll_data_to_record, build_openrouter_http_client,
    fetch_openrouter_account_credits, fetch_openrouter_tempo_balances, poll_openrouter_purchase,
    recover_openrouter_possibly_sent, request_openrouter_credit_quote, sign_openrouter_tempo_offer,
    submit_openrouter_tempo_purchase,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::{
    PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendQuote, SpendSink,
    format_micro_usd,
};
use cloak_core::storage::{SecretStore, with_file_lock};
use cloak_core::vault::WalletKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::door_gateway::discover_live_tor_proxy;
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::{DesktopService, broadcast_workspace_update};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterCreditsServiceSnapshot {
    pub has_management_key: bool,
    pub management_key_hint: Option<String>,
    pub has_api_key: bool,
    pub tempo_wallet_address: Option<String>,
    pub purchases: Vec<OpenRouterPurchaseRecord>,
    pub journal_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OpenRouterLiveBalances {
    pub tempo: Option<OpenRouterTempoWalletBalances>,
    pub account_credits: Option<OpenRouterAccountCredits>,
    pub account_credits_error: Option<String>,
    pub via_tor: bool,
}

#[derive(Debug, Clone)]
struct OpenRouterNetPosture {
    via_tor: bool,
    tor_proxy: Option<String>,
}

fn mask_key_hint(raw: &str) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count < 12 {
        return "•••••• (saved)".into();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    let suffix: String = trimmed.chars().skip(count - 4).collect();
    format!("{prefix}••••{suffix}")
}

fn read_existing_credentials_readonly(
    data_dir: &Path,
) -> Result<Option<EncryptedCredentialStore>, String> {
    let path = data_dir.join("credentials.enc");
    let Some(bytes) = EncryptedCredentialStore::read_sealed_if_present(&path)
        .map_err(|e| format!("Could not read credentials store: {e}"))?
    else {
        return Ok(None);
    };
    EncryptedCredentialStore::open_from_bytes(&path, SecretStore::new(data_dir), &bytes)
        .map(Some)
        .map_err(|e| format!("Could not unlock credentials store: {e}"))
}

fn load_management_key_readonly(data_dir: &Path) -> Result<WalletSigningKey, String> {
    let store = read_existing_credentials_readonly(data_dir)?
        .ok_or_else(|| "Save an OpenRouter Management Key first.".to_owned())?;
    store
        .provider_api_key(OPENROUTER_MANAGEMENT_KEY_ID)
        .map(|s| WalletSigningKey::new(s.to_owned()))
        .ok_or_else(|| {
            "Save an account-level OpenRouter Management Key (billing:write) first.".to_owned()
        })
}

fn load_credits_reader_key_readonly(data_dir: &Path) -> Result<Option<WalletSigningKey>, String> {
    let Some(store) = read_existing_credentials_readonly(data_dir)? else {
        return Ok(None);
    };
    let key = store
        .provider_api_key(OPENROUTER_MANAGEMENT_KEY_ID)
        .or_else(|| store.provider_api_key("openrouter"))
        .map(|s| WalletSigningKey::new(s.to_owned()));
    Ok(key)
}

fn load_tempo_wallet_readonly(data_dir: &Path) -> Result<(String, WalletSigningKey), String> {
    let store = read_existing_credentials_readonly(data_dir)?
        .ok_or_else(|| "Create or unlock a Tempo wallet first.".to_owned())?;
    let addr = store
        .wallet_address_for_kind(WalletKind::Tempo)
        .map(str::to_owned)
        .ok_or_else(|| "Create a Tempo wallet before paying with Tempo MPP.".to_owned())?;
    let key = store
        .wallet_signing_key_for_kind(WalletKind::Tempo)
        .ok_or_else(|| "Tempo wallet private key is unavailable.".to_owned())?;
    Ok((addr, key))
}

impl DesktopService {
    fn openrouter_net_posture(
        &self,
        requested_via_tor: bool,
    ) -> Result<OpenRouterNetPosture, String> {
        let rt = self.door_rt();
        if self.is_fixture_mode() {
            return Err("OpenRouter credit purchases are unavailable in this session.".into());
        }
        let (locked, profile, offline, tor_available, readonly_host) = {
            let g = self.lock_inner();
            let cfg = rt.door_state.config();
            (
                g.meta.locked,
                cfg.effective_security_profile(),
                cfg.offline_session_enforced || g.meta.offline_session_enforced,
                g.meta.tor_available,
                g.readonly_host_dir.clone(),
            )
        };
        if locked {
            return Err("Unlock Cloak before using OpenRouter credit purchases.".into());
        }
        if offline {
            return Err(
                "Strict Offline Session is active. End Offline Session to reach OpenRouter.".into(),
            );
        }
        if profile == SecurityProfile::LocalOnly {
            return Err(
                "Local only mode blocks OpenRouter requests. Switch to Cloud Mode first.".into(),
            );
        }
        let via_tor = requested_via_tor || profile == SecurityProfile::AnonCloud;
        let data_dir = self.data_dir();
        let tor_proxy = if via_tor {
            let found = discover_live_tor_proxy(&data_dir, readonly_host.as_deref(), tor_available);
            if found.is_none() {
                return Err("Start Tor before contacting OpenRouter over Tor.".into());
            }
            found
        } else {
            None
        };
        Ok(OpenRouterNetPosture { via_tor, tor_proxy })
    }

    /// Strictly side-effect-free snapshot of OpenRouter Management Key status, shared Tempo
    /// wallet address, and persisted credit purchase journal.
    pub fn openrouter_credits_snapshot(&self) -> OpenRouterCreditsServiceSnapshot {
        let (locked, fixture_mode, data_dir) = {
            let g = self.lock_inner();
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
            (g.meta.locked, g.fixture_mode, dir)
        };
        if locked || fixture_mode {
            return OpenRouterCreditsServiceSnapshot::default();
        }
        let mut snap = OpenRouterCreditsServiceSnapshot::default();
        if let Ok(Some(store)) = read_existing_credentials_readonly(&data_dir) {
            if let Some(raw) = store.provider_api_key(OPENROUTER_MANAGEMENT_KEY_ID) {
                snap.has_management_key = true;
                snap.management_key_hint = Some(mask_key_hint(raw));
            }
            snap.has_api_key = store.provider_api_key("openrouter").is_some();
            snap.tempo_wallet_address = store
                .wallet_address_for_kind(WalletKind::Tempo)
                .map(str::to_owned);
        }
        match OpenRouterCreditJournal::list_readonly(&data_dir) {
            Ok(records) => snap.purchases = records,
            Err(err) => snap.journal_error = Some(err),
        }
        snap
    }

    /// Saves or clears the account-level OpenRouter Management Key in encrypted `credentials.enc`.
    pub fn openrouter_set_management_key_async(
        &self,
        raw_key: Option<WalletSigningKey>,
    ) -> smol::channel::Receiver<Result<Option<String>, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().handle().spawn_blocking(move || {
            let res = svc.get().openrouter_set_management_key_blocking(raw_key);
            let _ = tx.send_blocking(res);
        });
        rx
    }

    fn openrouter_set_management_key_blocking(
        &self,
        raw_key: Option<WalletSigningKey>,
    ) -> Result<Option<String>, String> {
        {
            let g = self.lock_inner();
            if g.meta.locked || g.fixture_mode {
                return Err("Unlock Cloak before saving an OpenRouter Management Key.".into());
            }
        }
        let clean = raw_key
            .map(|buf| {
                let trimmed = buf.trim();
                if trimmed.is_empty() {
                    return Err("Enter a non-empty OpenRouter Management Key.".to_owned());
                }
                if trimmed.chars().any(char::is_control) {
                    return Err("Management Key must not contain control characters.".to_owned());
                }
                Ok(trimmed.to_owned())
            })
            .transpose()?;
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        let hint = with_file_lock(&cred_path, || {
            let mut store = match clean.as_ref() {
                Some(_) => EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
                    .map_err(|e| std::io::Error::other(e.to_string()))?,
                None => match read_existing_credentials_readonly(&data_dir)
                    .map_err(std::io::Error::other)?
                {
                    Some(s) => s,
                    None => return Ok(None),
                },
            };
            let mask = clean.as_deref().map(mask_key_hint);
            store
                .set_provider_api_key(OPENROUTER_MANAGEMENT_KEY_ID, clean)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok(mask)
        })
        .map_err(|e: std::io::Error| format!("Could not update Management Key: {e}"))?;
        self.door_gateway_reload_credentials();
        self.emit_openrouter_credits_event();
        Ok(hint)
    }

    /// Creates Cloak's shared Tempo wallet (`WalletKind::Tempo`) if not yet present,
    /// returning its EIP-55 address.
    pub fn openrouter_ensure_tempo_wallet_async(
        &self,
    ) -> smol::channel::Receiver<Result<String, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().handle().spawn_blocking(move || {
            let res = svc.get().openrouter_ensure_tempo_wallet_blocking();
            let _ = tx.send_blocking(res);
        });
        rx
    }

    fn openrouter_ensure_tempo_wallet_blocking(&self) -> Result<String, String> {
        {
            let g = self.lock_inner();
            if g.meta.locked || g.fixture_mode {
                return Err("Unlock Cloak before creating a Tempo wallet.".into());
            }
        }
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        let addr = with_file_lock(&cred_path, || {
            let mut store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            if let Some(existing) = store.wallet_address_for_kind(WalletKind::Tempo) {
                return Ok(existing.to_owned());
            }
            let created = store
                .create_wallet(WalletKind::Tempo, "Tempo Wallet")
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok(created.address)
        })
        .map_err(|e: std::io::Error| format!("Could not create Tempo wallet: {e}"))?;
        self.door_gateway_reload_credentials();
        self.emit_openrouter_credits_event();
        Ok(addr)
    }

    /// Fetches Tempo Mainnet OUSD + USDC.e balances AND OpenRouter `/api/v1/credits` balance.
    pub fn openrouter_refresh_balances_async(
        &self,
        via_tor: bool,
    ) -> smol::channel::Receiver<Result<OpenRouterLiveBalances, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc.openrouter_refresh_balances_inner(via_tor).await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_refresh_balances_inner(
        &self,
        requested_via_tor: bool,
    ) -> Result<OpenRouterLiveBalances, String> {
        let posture = self.openrouter_net_posture(requested_via_tor)?;
        let data_dir = self.data_dir();
        let (wallet_addr, reader_key) = tokio::task::spawn_blocking(move || {
            let addr = read_existing_credentials_readonly(&data_dir)
                .ok()
                .flatten()
                .and_then(|s| {
                    s.wallet_address_for_kind(WalletKind::Tempo)
                        .map(str::to_owned)
                });
            let key = load_credits_reader_key_readonly(&data_dir).ok().flatten();
            (addr, key)
        })
        .await
        .map_err(|_| "Could not read local credentials.".to_owned())?;

        let tempo = if let Some(addr) = wallet_addr {
            match build_openrouter_http_client(
                OPENROUTER_TEMPO_RPC_URL,
                posture.via_tor,
                posture.tor_proxy.clone(),
            )
            .await
            {
                Ok(rpc_client) => {
                    Some(fetch_openrouter_tempo_balances(rpc_client, &addr, None).await)
                }
                Err(err) => Some(OpenRouterTempoWalletBalances {
                    address: addr,
                    ousd_micro_usd: 0,
                    usdce_micro_usd: 0,
                    rpc_error: Some(err),
                    checked_at: Utc::now(),
                }),
            }
        } else {
            None
        };

        let (account_credits, account_credits_error) = if let Some(key) = reader_key {
            match build_openrouter_http_client(
                OPENROUTER_CREDITS_URL,
                posture.via_tor,
                posture.tor_proxy.clone(),
            )
            .await
            {
                Ok(or_client) => match fetch_openrouter_account_credits(&or_client, &key).await {
                    Ok(c) => (Some(c), None),
                    Err(e) => (None, Some(e)),
                },
                Err(e) => (None, Some(e)),
            }
        } else {
            (None, None)
        };

        Ok(OpenRouterLiveBalances {
            tempo,
            account_credits,
            account_credits_error,
            via_tor: posture.via_tor,
        })
    }

    /// Step 1 — Requests a live unpaid `402` quote from OpenRouter (charges nothing).
    pub fn openrouter_request_quote_async(
        &self,
        amount_raw: String,
        via_tor: bool,
    ) -> smol::channel::Receiver<Result<OpenRouterCreditQuote, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc
                .openrouter_request_quote_inner(&amount_raw, via_tor)
                .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_request_quote_inner(
        &self,
        amount_raw: &str,
        requested_via_tor: bool,
    ) -> Result<OpenRouterCreditQuote, String> {
        let posture = self.openrouter_net_posture(requested_via_tor)?;
        let data_dir = self.data_dir();
        let mgmt_key = tokio::task::spawn_blocking(move || load_management_key_readonly(&data_dir))
            .await
            .map_err(|_| "Could not load Management Key.".to_owned())??;
        let client = build_openrouter_http_client(
            OPENROUTER_CREDITS_PURCHASES_URL,
            posture.via_tor,
            posture.tor_proxy,
        )
        .await?;
        request_openrouter_credit_quote(&client, &mgmt_key, amount_raw).await
    }

    /// Steps 2–3 — Owner Presence confirmation + durable SpendLedger & journal reservation +
    /// one-shot Tempo MPP payment submission (`0x78` sponsored or `0x76` self-paid).
    pub fn openrouter_execute_purchase_async(
        &self,
        quote: OpenRouterCreditQuote,
        token: OpenRouterTempoToken,
        via_tor: bool,
    ) -> smol::channel::Receiver<Result<OpenRouterPurchaseRecord, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc
                .openrouter_execute_purchase_inner(quote, token, via_tor)
                .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_execute_purchase_inner(
        &self,
        quote: OpenRouterCreditQuote,
        token: OpenRouterTempoToken,
        requested_via_tor: bool,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        let rt = self.door_rt();
        if self.has_external_readonly_host() {
            return Err("OpenRouter purchases are unavailable in read-only host mode.".into());
        }
        let posture = self.openrouter_net_posture(requested_via_tor)?;
        let now = Utc::now();
        if quote.is_expired(now) {
            return Err("This quote expired. Request a fresh quote before paying.".into());
        }
        let offer = quote
            .offer_for(token)
            .cloned()
            .ok_or_else(|| format!("OpenRouter did not offer {} in this quote.", token.symbol()))?;

        // Capture generation & policy epoch before Owner Presence prompt (never hold mutex across OS UI).
        let (generation, policy_epoch) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err("Unlock Cloak before approving a payment.".into());
            }
            (g.meta.service_generation, g.meta.policy_epoch)
        };
        let prompt = format!(
            "Buy {} OpenRouter credits for {} {} on Tempo",
            format_micro_usd(offer.credit_micro_usd),
            format_micro_usd(offer.total_micro_usd).trim_start_matches('$'),
            offer.token.symbol()
        );
        let svc_presence = OffRuntimeServiceHandle::new(self.clone());
        let evidence = tokio::task::spawn_blocking(move || {
            svc_presence
                .get()
                .request_owner_presence(&prompt, generation)
        })
        .await
        .map_err(|_| "Verification interrupted.".to_owned())?
        .map_err(|_| "Verification cancelled. No payment was sent.".to_owned())?;

        // Revalidate lock, presence nonce, generation, policy_epoch, and quote freshness!
        {
            let mut g = self.lock_inner();
            if g.meta.locked
                || g.meta.service_generation != generation
                || g.meta.policy_epoch != policy_epoch
                || !self.presence_authorized(&g, &evidence)
                || !g.pending_presence_nonces.remove(&evidence.nonce)
            {
                return Err(
                    "Session or policy changed during verification. No payment was sent.".into(),
                );
            }
        }
        let posture_after = self.openrouter_net_posture(requested_via_tor)?;
        if posture_after.via_tor != posture.via_tor {
            return Err(
                "Transport settings changed during verification. Request a fresh quote.".into(),
            );
        }
        let after_auth = Utc::now();
        if quote.is_expired(after_auth) {
            return Err("This quote expired during verification. Request a fresh quote.".into());
        }

        // Load Management Key + Tempo wallet strictly on blocking pool inside Zeroizing buffers.
        let data_dir = self.data_dir();
        let data_dir_read = data_dir.clone();
        let (mgmt_key, (payer_addr, wallet_key)) = tokio::task::spawn_blocking(move || {
            let key = load_management_key_readonly(&data_dir_read)?;
            let wallet = load_tempo_wallet_readonly(&data_dir_read)?;
            Ok::<_, String>((key, wallet))
        })
        .await
        .map_err(|_| "Could not read wallet or Management Key.".to_owned())??;

        // Authorize & reserve in Door's durable SpendLedger (preserves network/provider allowlists,
        // corrupt-ledger guard, clock-rollback guard, and duplicate idempotency-key guard).
        let spend_quote = SpendQuote {
            idempotency_key: format!("openrouter-credits:{}", quote.idempotency_key),
            app_id: None,
            service: "openrouter_credits".into(),
            provider: "openrouter".into(),
            recipient: Some(offer.recipient.clone()),
            network: Some(PaymentNetworkId::Tempo),
            expected_chain_id: Some(OPENROUTER_TEMPO_CHAIN_ID),
            asset: offer.token.symbol().into(),
            max_micro_usd: offer.total_micro_usd,
            leaves_this_device: format!(
                "Buy {} OpenRouter credits via Tempo {} ({})",
                format_micro_usd(offer.credit_micro_usd),
                offer.token.symbol(),
                if posture_after.via_tor {
                    "Tor"
                } else {
                    "Direct HTTPS"
                }
            ),
            funding_kind: SpendFundingKind::WalletPayment,
        };
        let mut policy = rt.door_state.config().spend_policy;
        let snap = rt.door_state.spend_snapshot();
        // Owner explicitly Touch-ID-approved this >= $5 credit top-up; lift inference per-call /
        // daily / monthly numeric ceilings while preserving allowlists & integrity checks.
        policy.per_call_limit_micro_usd =
            policy.per_call_limit_micro_usd.max(offer.total_micro_usd);
        let needed_daily = snap
            .spent_today_micro_usd
            .saturating_add(snap.reserved_micro_usd)
            .saturating_add(offer.total_micro_usd);
        policy.daily_limit_micro_usd = policy.daily_limit_micro_usd.max(needed_daily);
        if let Some(m) = policy.monthly_limit_micro_usd.as_mut() {
            let needed_monthly = snap
                .spent_this_month_micro_usd
                .saturating_add(snap.reserved_this_month_micro_usd)
                .saturating_add(offer.total_micro_usd);
            *m = (*m).max(needed_monthly);
        }

        let reservation_id = match rt.door_state.authorize(&spend_quote, &policy, after_auth) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            SpendDecision::IdempotentReplay { .. } => {
                return Err("This OpenRouter purchase was already settled.".into());
            }
            SpendDecision::Rejected(rej) => return Err(rej.to_string()),
        };

        // Persist durable journal record BEFORE signing or network dispatch!
        let mut record = OpenRouterPurchaseRecord {
            id: Uuid::new_v4(),
            idempotency_key: quote.idempotency_key.clone(),
            body_json: quote.body_json.clone(),
            credit_amount_usd: quote.credit_amount_usd.clone(),
            credit_micro_usd: offer.credit_micro_usd,
            fee_micro_usd: offer.fee_micro_usd,
            total_micro_usd: offer.total_micro_usd,
            token: offer.token,
            chain_id: offer.chain_id,
            payer: payer_addr,
            recipient: offer.recipient.clone(),
            fee_payer: offer.fee_payer,
            purchase_id: None,
            location: None,
            tx_hash: None,
            spend_reservation_id: Some(reservation_id),
            phase: OpenRouterPurchasePhase::Reserved,
            status_message: "Reserved locally; signing Tempo MPP transfer…".into(),
            failure_reason: None,
            via_tor: posture_after.via_tor,
            created_at: after_auth,
            submitted_at: None,
            updated_at: after_auth,
            idempotency_expires_at: after_auth
                + ChronoDuration::seconds(OPENROUTER_IDEMPOTENCY_WINDOW_SECS),
        };
        if let Err(err) = OpenRouterCreditJournal::upsert(&data_dir, record.clone()) {
            rt.door_state.release(reservation_id, true);
            return Err(err);
        }

        // Build HTTP client before signing so transport setup errors abort cleanly with zero send!
        let client = match build_openrouter_http_client(
            OPENROUTER_CREDITS_PURCHASES_URL,
            posture_after.via_tor,
            posture_after.tor_proxy,
        )
        .await
        {
            Ok(c) => c,
            Err(err) => {
                record.phase = OpenRouterPurchasePhase::Failed;
                record.failure_reason = Some(err.clone());
                record.status_message = format!("Aborted before signing: {err}");
                record.updated_at = Utc::now();
                let _ = OpenRouterCreditJournal::upsert(&data_dir, record);
                rt.door_state.release(reservation_id, true);
                return Err(err);
            }
        };

        // Sign Tempo MPP credential in memory (`wallet_key` drops right after signing).
        let sign_now = Utc::now();
        let auth_payment = match sign_openrouter_tempo_offer(&offer, wallet_key.as_str(), sign_now)
        {
            Ok((signed_payer, header)) => {
                record.payer = signed_payer;
                WalletSigningKey::new(header)
            }
            Err(err) => {
                drop(wallet_key);
                record.phase = OpenRouterPurchasePhase::Failed;
                record.failure_reason = Some(err.clone());
                record.status_message = format!("Signing failed before send: {err}");
                record.updated_at = Utc::now();
                let _ = OpenRouterCreditJournal::upsert(&data_dir, record);
                rt.door_state.release(reservation_id, true);
                return Err(err);
            }
        };
        drop(wallet_key);

        // Transition BOTH SpendLedger (Ambiguous) and Journal (PossiblySent) BEFORE network send!
        rt.door_state
            .mark_ambiguous(reservation_id, Some(SpendCostSource::Reported));
        let send_ts = Utc::now();
        record.phase = OpenRouterPurchasePhase::PossiblySent;
        record.submitted_at = Some(send_ts);
        record.updated_at = send_ts;
        record.status_message = "Submitting Tempo MPP payment to OpenRouter…".into();
        OpenRouterCreditJournal::upsert(&data_dir, record.clone())?;
        self.emit_openrouter_credits_event();

        // Dispatch paid POST ONCE!
        let outcome = submit_openrouter_tempo_purchase(
            &client,
            &mgmt_key,
            &record.idempotency_key,
            &record.body_json,
            auth_payment.as_str(),
        )
        .await;
        drop(auth_payment);

        let done_ts = Utc::now();
        match outcome {
            OpenRouterSubmitOutcome::Accepted(data) => {
                apply_poll_data_to_record(&mut record, &data, done_ts);
                if record.phase == OpenRouterPurchasePhase::Credited {
                    rt.door_state.settle(
                        reservation_id,
                        record.total_micro_usd,
                        SpendCostSource::Reported,
                        record.tx_hash.clone(),
                    );
                } else if record.phase == OpenRouterPurchasePhase::Failed
                    && record.tx_hash.is_none()
                {
                    rt.door_state.release(reservation_id, true);
                }
            }
            OpenRouterSubmitOutcome::DeferredPoll {
                purchase_id,
                location,
                message,
            } => {
                record.purchase_id = Some(purchase_id);
                record.location = Some(location);
                record.phase = OpenRouterPurchasePhase::AwaitingPayment;
                record.status_message = message;
                record.updated_at = done_ts;
            }
            OpenRouterSubmitOutcome::AuthRejected(err) => {
                // Management key auth failed before server could broadcast pull-mode Tempo tx.
                record.phase = OpenRouterPurchasePhase::Failed;
                record.failure_reason = Some(err.clone());
                record.status_message = err;
                record.updated_at = done_ts;
                rt.door_state.release(reservation_id, true);
            }
            OpenRouterSubmitOutcome::Uncertain(msg) => {
                record.phase = OpenRouterPurchasePhase::PossiblySent;
                record.status_message = msg;
                record.updated_at = done_ts;
            }
        }
        let _ = OpenRouterCreditJournal::upsert(&data_dir, record.clone());
        self.emit_openrouter_credits_event();
        Ok(record)
    }

    /// Step 4 — Polls `GET /api/v1/credits/purchases/{id}` when a `purchase_id` is known,
    /// OR executes OpenRouter's safe unpaid 24-hour recovery POST when `PossiblySent` lacks an ID.
    /// NEVER signs or pays a new `402` challenge!
    pub fn openrouter_poll_or_recover_async(
        &self,
        record_id: Uuid,
        via_tor: bool,
    ) -> smol::channel::Receiver<Result<OpenRouterPurchaseRecord, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc
                .openrouter_poll_or_recover_inner(record_id, via_tor)
                .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_poll_or_recover_inner(
        &self,
        record_id: Uuid,
        requested_via_tor: bool,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        let posture = self.openrouter_net_posture(requested_via_tor)?;
        let data_dir = self.data_dir();
        let records = OpenRouterCreditJournal::list_readonly(&data_dir)?;
        let mut record = records
            .into_iter()
            .find(|r| r.id == record_id)
            .ok_or_else(|| "Purchase record not found.".to_owned())?;

        if matches!(
            record.phase,
            OpenRouterPurchasePhase::Credited | OpenRouterPurchasePhase::Failed
        ) {
            return Ok(record);
        }

        let dir_for_key = data_dir.clone();
        let mgmt_key =
            tokio::task::spawn_blocking(move || load_management_key_readonly(&dir_for_key))
                .await
                .map_err(|_| "Could not load Management Key.".to_owned())??;
        let client = build_openrouter_http_client(
            OPENROUTER_CREDITS_PURCHASES_URL,
            posture.via_tor,
            posture.tor_proxy,
        )
        .await?;

        let now = Utc::now();
        let rt = self.door_rt();

        if let Some(purchase_id) = record.purchase_id.clone() {
            let data = poll_openrouter_purchase(&client, &mgmt_key, &purchase_id).await?;
            apply_poll_data_to_record(&mut record, &data, now);
            if let Some(res_id) = record.spend_reservation_id {
                if record.phase == OpenRouterPurchasePhase::Credited {
                    rt.door_state.settle(
                        res_id,
                        record.total_micro_usd,
                        SpendCostSource::Reported,
                        record.tx_hash.clone(),
                    );
                } else if record.phase == OpenRouterPurchasePhase::Failed
                    && record.tx_hash.is_none()
                {
                    rt.door_state.release(res_id, true);
                }
            }
        } else {
            // PossiblySent without purchase_id: strictly unpaid recovery within 24h window.
            if !record.is_within_idempotency_window(now) {
                record.phase = OpenRouterPurchasePhase::NeedsSupport;
                record.status_message = "24-hour idempotency recovery window expired. Check your Tempo wallet and contact OpenRouter Support with the Idempotency-Key.".into();
                record.updated_at = now;
            } else {
                match recover_openrouter_possibly_sent(
                    &client,
                    &mgmt_key,
                    &record.idempotency_key,
                    &record.body_json,
                )
                .await
                {
                    OpenRouterRecoverOutcome::Recovered(data) => {
                        apply_poll_data_to_record(&mut record, &data, now);
                        if record.phase == OpenRouterPurchasePhase::Credited
                            && let Some(res_id) = record.spend_reservation_id
                        {
                            rt.door_state.settle(
                                res_id,
                                record.total_micro_usd,
                                SpendCostSource::Reported,
                                record.tx_hash.clone(),
                            );
                        }
                    }
                    OpenRouterRecoverOutcome::DeferredPoll {
                        purchase_id,
                        location,
                    } => {
                        record.purchase_id = Some(purchase_id);
                        record.location = Some(location);
                        record.phase = OpenRouterPurchasePhase::AwaitingPayment;
                        record.status_message =
                            "Recovered Purchase ID; waiting for Tempo transfer confirmation…"
                                .into();
                        record.updated_at = now;
                    }
                    OpenRouterRecoverOutcome::NotYetSeen(msg) => {
                        let anchor = record.submitted_at.unwrap_or(record.created_at);
                        let elapsed = now.signed_duration_since(anchor).num_seconds().max(0);
                        if elapsed >= OPENROUTER_AWAITING_SUPPORT_SECS {
                            record.phase = OpenRouterPurchasePhase::NeedsSupport;
                            record.status_message = "OpenRouter still has not seen a transfer after 10 minutes. Do not pay again — check your Tempo wallet and contact OpenRouter Support with the Idempotency-Key.".into();
                        } else {
                            record.status_message = msg;
                        }
                        record.updated_at = now;
                    }
                    OpenRouterRecoverOutcome::Error(err) => {
                        return Err(err);
                    }
                }
            }
        }

        OpenRouterCreditJournal::upsert(&data_dir, record.clone())?;
        self.emit_openrouter_credits_event();
        Ok(record)
    }

    fn emit_openrouter_credits_event(&self) {
        let mut g = self.lock_inner();
        broadcast_workspace_update(&mut g, None);
    }
}
