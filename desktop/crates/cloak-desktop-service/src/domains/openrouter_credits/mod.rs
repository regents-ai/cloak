//! Single-owner DesktopService domain for OpenRouter Agent Credit Purchases (MPP via Tempo).
//!
//! Coordinates encrypted Management Key storage (`openrouter_management` in `credentials.enc`),
//! shared Cloak Tempo wallet (`WalletKind::Tempo`) balance queries & signing, Owner Presence
//! confirmation, Door `SpendLedger` reservation/settlement, crash-safe journal persistence,
//! and status polling / 24h unpaid idempotency recovery over Cloak's Tor/pinned HTTP client.

mod purchase;

use std::path::Path;

use chrono::Utc;
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey};
use cloak_core::openrouter_credits::{
    OPENROUTER_CREDITS_PURCHASES_URL, OPENROUTER_CREDITS_URL, OPENROUTER_MANAGEMENT_KEY_ID,
    OPENROUTER_TEMPO_RPC_URL, OpenRouterAccountContinuity, OpenRouterAccountCredits,
    OpenRouterCreditJournal, OpenRouterCreditQuote, OpenRouterPurchaseRecord,
    OpenRouterTempoWalletBalances, build_openrouter_http_client, fetch_openrouter_account_credits,
    fetch_openrouter_tempo_balances, request_openrouter_credit_quote,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{SecretStore, with_file_lock};
use cloak_core::vault::WalletKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::door_gateway::discover_live_tor_proxy;
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::DesktopService;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterCreditsServiceSnapshot {
    pub has_management_key: bool,
    pub management_key_hint: Option<String>,
    pub has_api_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo_wallet_account_id: Option<Uuid>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Resolves the connected `openrouter.credits` public `(account_id, address)` without unsealing
/// any signing keys.
pub(super) fn resolve_openrouter_payer_account_readonly(data_dir: &Path) -> Option<(Uuid, String)> {
    let view = cloak_core::shared_wallet::public_snapshot(data_dir).ok()?;
    let acct = view.active_account("openrouter.credits")?;
    Some((acct.id, acct.address.clone()))
}

pub(super) fn load_tempo_wallet_with_account_readonly(
    data_dir: &Path,
) -> Result<(Uuid, String, WalletSigningKey), String> {
    let before = resolve_openrouter_payer_account_readonly(data_dir);
    let store = read_existing_credentials_readonly(data_dir)?
        .ok_or_else(|| "Create or unlock a Tempo wallet first.".to_owned())?;
    let (addr, key) = store
        .signer_for_app("openrouter.credits")
        .ok_or_else(|| "Connect a wallet to OpenRouter in Cloud → Wallets first.".to_owned())?;
    let after = resolve_openrouter_payer_account_readonly(data_dir);
    if before != after {
        return Err("OpenRouter payer changed. Refresh the account and review a new quote.".into());
    }
    let (account_id, _) = after
        .filter(|(_, a)| a.eq_ignore_ascii_case(&addr))
        .ok_or("Connect a payer and get a new quote.")?;
    Ok((account_id, addr, key))
}

impl DesktopService {
    fn openrouter_session(&self, via_tor: bool) -> Result<(u64, u64, bool), String> {
        let g = self.lock_inner();
        if g.meta.locked || g.fixture_mode {
            return Err("Unlock Cloak before using OpenRouter.".into());
        }
        Ok((g.meta.service_generation, g.meta.policy_epoch, via_tor))
    }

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
        let (locked, fixture_mode, data_dir, generation) = {
            let g = self.lock_inner();
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
            (
                g.meta.locked,
                g.fixture_mode,
                dir,
                g.meta.service_generation,
            )
        };
        if locked || fixture_mode {
            return OpenRouterCreditsServiceSnapshot::default();
        }
        let mut snap = OpenRouterCreditsServiceSnapshot::default();
        (snap.has_management_key, snap.has_api_key) = self.openrouter_key_presence();
        snap.management_key_hint = snap.has_management_key.then(|| "••••••".into());
        if let Some((acct_id, addr)) = resolve_openrouter_payer_account_readonly(&data_dir) {
            snap.tempo_wallet_account_id = Some(acct_id);
            snap.tempo_wallet_address = Some(addr);
        }
        match OpenRouterCreditJournal::list_readonly(&data_dir) {
            Ok(records) => snap.purchases = records,
            Err(err) => snap.journal_error = Some(err),
        }
        let g = self.lock_inner();
        if g.meta.locked || g.meta.service_generation != generation {
            return OpenRouterCreditsServiceSnapshot::default();
        }
        snap
    }

    /// Side-effect-free check of whether the currently saved OpenRouter Management Key matches
    /// the original account identity recorded for `record_id` (exposes zero secrets/fingerprints).
    pub fn openrouter_account_continuity(
        &self,
        record_id: Uuid,
    ) -> Result<OpenRouterAccountContinuity, String> {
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
            return Ok(OpenRouterAccountContinuity::MissingKey);
        }
        let Ok(key) = load_management_key_readonly(&data_dir) else {
            return Ok(OpenRouterAccountContinuity::MissingKey);
        };
        OpenRouterCreditJournal::check_account_continuity(&data_dir, record_id, key.as_str())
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

    pub fn import_cloud_wallets(
        &self,
        generation: u64,
        source: &Path,
        passphrase: &str,
        selection: Option<([u8; 32], usize)>,
    ) -> Result<String, String> {
        let reason = if selection.is_some() {
            "Restore the selected account from your verified backup"
        } else {
            "Restore wallets from an encrypted backup"
        };
        self.verify_wallet_owner(generation, reason)?;
        let restored = self
            .import_verified_archive(source, passphrase, selection)
            .map_err(|e| e.to_string())?;
        if restored.imported_count > 0 {
            self.emit_openrouter_credits_event();
        }
        Ok(restored.summary)
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn create_arkhai_identity(
        &self,
        generation: u64,
        prior: Option<&str>,
        backup: cloak_core::credentials::NewWalletBackup,
    ) -> Result<String, String> {
        let reason = if prior.is_some() {
            "Back up both identities and replace the Arkhai buyer ID"
        } else {
            "Create and back up the Arkhai buyer ID"
        };
        self.verify_wallet_owner(generation, reason)?;
        cloak_core::arkhai::identity::create_identity_with_backup(
            &self.data_dir(),
            prior,
            &backup.destination,
            &backup.passphrase,
        )
        .map_err(|e| e.to_string())?;
        Ok(if prior.is_some() {
            "Both IDs backed up. The earlier file ends in -previous.cloakvault."
        } else {
            "Buyer ID ready · Backup verified."
        }
        .into())
    }

    pub fn save_cloud_wallet_backup(
        &self,
        generation: u64,
        destination: &Path,
        passphrase: &str,
        create: Option<WalletKind>,
    ) -> Result<String, String> {
        let reason = match create {
            Some(WalletKind::Tempo) => {
                "Create a wallet for Base and Tempo and save its encrypted backup"
            }
            Some(WalletKind::Arkhai) => "Create an Arkhai wallet and save its encrypted backup",
            Some(WalletKind::Venice) => "Create and back up your Venice wallet",
            Some(WalletKind::Surplus) => "Create and back up your Surplus wallet",
            Some(WalletKind::OpenGradient) => "Create and back up your OpenGradient wallet",
            Some(_) => return Err("Use this wallet’s own setup screen.".into()),
            None => "Save an encrypted backup of your Cloud and Work wallets",
        };
        self.verify_wallet_owner(generation, reason)?;
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        let message = with_file_lock(&cred_path, || {
            let mut store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let Some(kind) = create else {
                return store
                    .export_cloakvault(passphrase, destination)
                    .map(|s| s.summary)
                    .map_err(|e| std::io::Error::other(e.to_string()));
            };
            if store.wallet_address_for_kind(kind).is_some() {
                return Err(std::io::Error::other(
                    "A wallet already exists. Back it up from Cloud.",
                ));
            }
            store
                .create_wallet_with_backup(kind, kind.title(), destination, passphrase)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok("Wallet created · Backup verified. Keep a copy off this device.".to_owned())
        })
        .map_err(|e: std::io::Error| e.to_string())?;
        if create.is_some() {
            self.door_gateway_reload_credentials();
            self.emit_openrouter_credits_event();
        }
        Ok(message)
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
        let session = self.openrouter_session(posture.via_tor)?;
        let wallets = cloak_core::shared_wallet::public_snapshot(&data_dir)?;
        let wallet_addr = wallets
            .active_account("openrouter.credits")
            .map(|a| a.address.clone());
        let reader_key =
            tokio::task::spawn_blocking(move || load_credits_reader_key_readonly(&data_dir))
                .await
                .map_err(|_| "Could not read local credentials.".to_owned())??;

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

        if session != self.openrouter_session(posture.via_tor)?
            || wallets.revision
                != cloak_core::shared_wallet::public_snapshot(&self.data_dir())?.revision
            || posture != self.openrouter_net_posture(requested_via_tor)?
        {
            return Err("Account or connection changed. Refresh balances.".into());
        }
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
        let session = self.openrouter_session(posture.via_tor)?;
        let wallets = cloak_core::shared_wallet::public_snapshot(&data_dir)?;
        let mgmt_key = tokio::task::spawn_blocking(move || load_management_key_readonly(&data_dir))
            .await
            .map_err(|_| "Could not load Management Key.".to_owned())??;

        let client = build_openrouter_http_client(
            OPENROUTER_CREDITS_PURCHASES_URL,
            posture.via_tor,
            posture.tor_proxy.clone(),
        )
        .await?;
        let quote =
            request_openrouter_credit_quote(&client, &mgmt_key, amount_raw, &wallets, session)
                .await?;
        let current = self.openrouter_net_posture(requested_via_tor)?;
        let data_dir = self.data_dir();
        quote.verify_review(
            load_management_key_readonly(&data_dir)?.as_str(),
            &cloak_core::shared_wallet::public_snapshot(&data_dir)?,
            self.openrouter_session(current.via_tor)?,
        )?;
        Ok(quote)
    }
}
