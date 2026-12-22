//! Dedicated FFI dispatcher for `Private -> Monerium` (`monerium.*` ops).
//!
//! Keeps `dispatch.rs` modular while exposing full Monerium API v2, OAuth PKCE,
//! EIP-4361 SIWE linking, IBAN provisioning, ERC-7730 clear-sign preparation,
//! `ApprovalBindingV3` execution, durable accounting, and local-only MCP dispatch
//! to native macOS Swift (`CloakFFI`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration as StdDuration;

use chrono::{Duration, Utc};
use cloak_core::app_platform::DomainMcpCallContext;
use cloak_core::monerium::{
    BeginMoneriumExecutionInput, MONERIUM_API_V2_ACCEPT, MONERIUM_LOOPBACK_REDIRECT_URI,
    MoneriumAccountKind, MoneriumCallPosture, MoneriumChain, MoneriumClient, MoneriumEnvironment,
    MoneriumError, MoneriumRecipientKind, PrepareRedeemOrderInput, StartOAuthRequest,
    SubmitRedeemOrderRequest, begin_verified_monerium_execution, build_eip4361_siwe_message,
    clear_monerium_display_history, dismiss_monerium_draft, dispatch_monerium_mcp_tool,
    evaluate_monerium_egress, finalize_monerium_execution, is_ambiguous_http_status,
    load_monerium_accounting_read_only, load_monerium_config_read_only,
    load_monerium_journal_read_only, parse_eur_to_cents, prepare_monerium_redeem_order,
    reconcile_monerium_interrupted_on_startup, record_monerium_sync_snapshot,
    resolved_monerium_client_id, save_monerium_client_id, save_monerium_use_tor,
    update_monerium_daily_limit, verify_eoa_eip191_signature,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::default_data_dir;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{FfiError, FfiResult, val};

static LAST_OAUTH_ERROR: Mutex<Option<String>> = Mutex::new(None);
static OAUTH_LOOPBACK_TASK: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);

fn set_last_oauth_error(err: Option<String>) {
    if let Ok(mut g) = LAST_OAUTH_ERROR.lock() {
        *g = err;
    }
}

fn abort_oauth_loopback() {
    if let Ok(mut g) = OAUTH_LOOPBACK_TASK.lock()
        && let Some(h) = g.take()
    {
        h.abort();
    }
}

fn is_loopback_listening() -> bool {
    OAUTH_LOOPBACK_TASK
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|h| !h.is_finished()))
        .unwrap_or(false)
}

fn default_true() -> bool {
    true
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoneriumNetParams {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    environment: Option<String>,
    #[serde(default)]
    security_profile: Option<SecurityProfile>,
    #[serde(default)]
    offline_session_enforced: bool,
    #[serde(default)]
    prefer_tor: Option<bool>,
    #[serde(default)]
    tor_socks_proxy: Option<String>,
    #[serde(default)]
    production_opted_in: bool,
}

impl MoneriumNetParams {
    fn resolve(
        &self,
        clamp_policy: fn(SecurityProfile, bool) -> (SecurityProfile, bool),
    ) -> Result<
        (
            PathBuf,
            MoneriumEnvironment,
            MoneriumCallPosture,
            Option<String>,
        ),
        FfiError,
    > {
        let dir = self.data_dir.clone().unwrap_or_else(default_data_dir);
        let env = parse_env(self.environment.as_deref())?;
        let (profile, offline) = clamp_policy(
            self.security_profile.unwrap_or(SecurityProfile::LocalOnly),
            self.offline_session_enforced,
        );
        let tor_proxy = self
            .tor_socks_proxy
            .clone()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let prefer_tor = self.prefer_tor.unwrap_or_else(|| {
            load_monerium_config_read_only(&dir)
                .map(|c| c.use_tor)
                .unwrap_or(true)
        });
        let posture = MoneriumCallPosture {
            profile,
            offline_enforced: offline,
            prefer_tor,
            production_opted_in: self.production_opted_in,
        };
        Ok((dir, env, posture, tor_proxy))
    }
}

fn map_err(e: MoneriumError) -> FfiError {
    FfiError::new(e.code(), e.to_string())
}

fn parse_env(raw: Option<&str>) -> Result<MoneriumEnvironment, FfiError> {
    raw.map(MoneriumEnvironment::parse)
        .transpose()
        .map_err(map_err)
        .map(|v| v.unwrap_or(MoneriumEnvironment::Sandbox))
}

fn parse_chain(raw: Option<&str>) -> Result<MoneriumChain, FfiError> {
    raw.map(MoneriumChain::parse)
        .transpose()
        .map_err(map_err)
        .map(|c| c.unwrap_or(MoneriumChain::Gnosis))
}

fn parse_account_kind(raw: Option<&str>) -> Result<MoneriumAccountKind, FfiError> {
    raw.map(MoneriumAccountKind::parse)
        .transpose()
        .map_err(map_err)
        .map(|k| k.unwrap_or(MoneriumAccountKind::SelfCustodyEoa))
}

fn parse_recipient_kind(raw: Option<&str>) -> Result<MoneriumRecipientKind, FfiError> {
    raw.map(MoneriumRecipientKind::parse)
        .transpose()
        .map_err(map_err)
        .map(|k| k.unwrap_or(MoneriumRecipientKind::Company))
}

fn require_owner_verified(verified: bool, action: &str) -> Result<(), FfiError> {
    if verified {
        Ok(())
    } else {
        Err(FfiError::new(
            "owner_auth_required",
            format!("Owner biometric verification is required for {action}."),
        ))
    }
}

fn make_client(
    data_dir: &Path,
    env: MoneriumEnvironment,
    tor_proxy: Option<String>,
) -> MoneriumClient {
    MoneriumClient::new(data_dir.to_path_buf(), env, tor_proxy)
}

pub(crate) fn dispatch(
    op: &str,
    params: Value,
    rt: fn() -> &'static tokio::runtime::Runtime,
    clamp_policy: fn(SecurityProfile, bool) -> (SecurityProfile, bool),
) -> FfiResult {
    let now = Utc::now();
    match op {
        "monerium.status" => {
            let p: MoneriumNetParams = crate::parse_params(params)?;
            let (dir, env, posture, tor_proxy) = p.resolve(clamp_policy)?;
            let egress = evaluate_monerium_egress(
                posture.profile,
                posture.offline_enforced,
                posture.prefer_tor,
                tor_proxy.as_deref(),
                env,
                posture.production_opted_in,
                false,
            );
            let client = make_client(&dir, env, tor_proxy);
            let session = client.session_status(now);
            let journal = load_monerium_journal_read_only(&dir, env).map_err(map_err)?;
            let accounting = load_monerium_accounting_read_only(&dir).map_err(map_err)?;
            let cfg = load_monerium_config_read_only(&dir).unwrap_or_default();
            let resolved_cid = resolved_monerium_client_id(&dir, env);
            let daily_spend = accounting.summary_for(env, now);
            let last_oauth_error = LAST_OAUTH_ERROR.lock().ok().and_then(|g| g.clone());
            let chains: Vec<Value> = MoneriumChain::ALL
                .iter()
                .map(|&c| {
                    json!({
                        "chain": c.api_name(),
                        "wireChain": c.wire_name_for(env),
                        "displayName": c.display_name(),
                        "chainId": c.chain_id(env),
                        "eureContract": c.eure_contract_address(env),
                    })
                })
                .collect();
            val(json!({
                "environment": env.as_str(),
                "apiBase": env.api_base(),
                "apiVersionHeader": MONERIUM_API_V2_ACCEPT,
                "configuredClientId": resolved_cid.as_ref().map(|(id, _)| id.as_str()),
                "clientIdSource": resolved_cid.as_ref().map(|(_, src)| *src),
                "useTor": cfg.use_tor,
                "loopbackListening": is_loopback_listening(),
                "lastOauthError": last_oauth_error,
                "egress": egress,
                "session": session,
                "journal": journal,
                "dailySpend": daily_spend,
                "supportedChains": chains,
            }))
        }
        "monerium.save_client_id" => {
            let p = ffi_params!(
                params;
                #[serde(default)] data_dir: Option<PathBuf>,
                #[serde(default)] environment: Option<String>,
                #[serde(default)] client_id: Option<String>,
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let env = parse_env(p.environment.as_deref())?;
            let cfg =
                save_monerium_client_id(&dir, env, p.client_id.as_deref()).map_err(map_err)?;
            val(json!({ "clientId": cfg.client_id_for(env) }))
        }
        "monerium.set_use_tor" => {
            let p = ffi_params!(
                params;
                #[serde(default)] data_dir: Option<PathBuf>,
                use_tor: bool,
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let cfg = save_monerium_use_tor(&dir, p.use_tor).map_err(map_err)?;
            val(json!({ "useTor": cfg.use_tor }))
        }
        "monerium.abort_oauth" => {
            abort_oauth_loopback();
            set_last_oauth_error(None);
            val(json!({ "aborted": true }))
        }
        "monerium.reconcile_startup" => {
            let p = ffi_params!(default params; #[serde(default)] data_dir: Option<PathBuf>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let reconciled =
                reconcile_monerium_interrupted_on_startup(&dir, now).map_err(map_err)?;
            val(json!({ "reconciledCount": reconciled }))
        }
        "monerium.start_oauth" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                #[serde(default)] client_id: Option<String>,
                #[serde(default)] redirect_uri: Option<String>,
                #[serde(default)] prefill_email: Option<String>,
                #[serde(default = "default_true")] skip_kyc_sandbox: bool,
                #[serde(default)] owner_verified: bool,
            );
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            if env.is_production() {
                require_owner_verified(p.owner_verified, "monerium.start_oauth (Production)")?;
            }
            if let Some(cid) = p
                .client_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let _ = save_monerium_client_id(&dir, env, Some(cid)).map_err(map_err)?;
            }
            abort_oauth_loopback();
            set_last_oauth_error(None);
            let use_loopback = p.redirect_uri.as_deref() == Some(MONERIUM_LOOPBACK_REDIRECT_URI);
            let listener = if use_loopback {
                Some(
                    rt().block_on(MoneriumClient::bind_loopback_callback())
                        .map_err(map_err)?,
                )
            } else {
                None
            };
            let client = make_client(&dir, env, tor_proxy.clone());
            let started = client
                .start_pkce_oauth(
                    posture,
                    &StartOAuthRequest {
                        client_id: p.client_id.as_deref(),
                        redirect_uri: p.redirect_uri.as_deref(),
                        prefill_email: p.prefill_email.as_deref(),
                        skip_kyc_sandbox: p.skip_kyc_sandbox,
                    },
                    now,
                )
                .map_err(map_err)?;
            if let Some(listener) = listener {
                let bg_dir = dir.clone();
                let bg_tor = tor_proxy.clone();
                let init_profile = posture.profile;
                let init_offline = posture.offline_enforced;
                let prod_opted_in = posture.production_opted_in;
                let handle = rt().spawn(async move {
                    let res = match MoneriumClient::await_loopback_callback(
                        listener,
                        StdDuration::from_secs(300),
                    )
                    .await
                    {
                        Ok((code, state)) => {
                            let (live_profile, live_offline) =
                                clamp_policy(init_profile, init_offline);
                            if live_offline || live_profile != SecurityProfile::PrivateCloud {
                                Err(MoneriumError::PolicyBlocked {
                                    code: "security_posture_changed".into(),
                                    message: "Security posture changed before OAuth callback; exchange cancelled.".into(),
                                })
                            } else {
                                let live_use_tor = load_monerium_config_read_only(&bg_dir)
                                    .map(|c| c.use_tor)
                                    .unwrap_or(true);
                                let live_posture = MoneriumCallPosture {
                                    profile: live_profile,
                                    offline_enforced: live_offline,
                                    prefer_tor: live_use_tor,
                                    production_opted_in: prod_opted_in,
                                };
                                let live_proxy = if live_use_tor { bg_tor } else { None };
                                let bg_client = make_client(&bg_dir, env, live_proxy);
                                bg_client
                                    .exchange_oauth_code(live_posture, &state, &code, Utc::now())
                                    .await
                                    .map(|_| ())
                            }
                        }
                        Err(e) => Err(e),
                    };
                    set_last_oauth_error(res.err().map(|e| e.to_string()));
                });
                if let Ok(mut g) = OAUTH_LOOPBACK_TASK.lock() {
                    *g = Some(handle);
                }
            }
            val(started)
        }
        "monerium.complete_oauth" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                state: String,
                code: String,
            );
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let client = make_client(&dir, env, tor_proxy);
            let status = rt()
                .block_on(client.exchange_oauth_code(posture, &p.state, &p.code, now))
                .map_err(map_err)?;
            abort_oauth_loopback();
            set_last_oauth_error(None);
            val(status)
        }
        "monerium.disconnect" => {
            let p: MoneriumNetParams = crate::parse_params(params)?;
            let (dir, env, _, _) = p.resolve(clamp_policy)?;
            abort_oauth_loopback();
            set_last_oauth_error(None);
            let client = make_client(&dir, env, None);
            rt().block_on(client.disconnect_local()).map_err(map_err)?;
            val(client.session_status(now))
        }
        "monerium.build_siwe_link" => {
            let p = ffi_params!(
                params;
                #[serde(default)] environment: Option<String>,
                #[serde(default)] chain: Option<String>,
                address: String,
                #[serde(default)] nonce: Option<String>,
                #[serde(default)] ttl_seconds: Option<i64>,
            );
            let env = parse_env(p.environment.as_deref())?;
            let chain = parse_chain(p.chain.as_deref())?;
            let nonce = p
                .nonce
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
            let ttl = p.ttl_seconds.unwrap_or(600).clamp(60, 1_800);
            let challenge = build_eip4361_siwe_message(
                env,
                chain,
                &p.address,
                &nonce,
                now,
                now + Duration::seconds(ttl),
            )
            .map_err(map_err)?;
            val(challenge)
        }
        "monerium.link_address" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                profile_id: String,
                address: String,
                #[serde(default)] chain: Option<String>,
                signature: String,
                #[serde(default)] owner_verified: bool,
            );
            require_owner_verified(p.owner_verified, "monerium.link_address")?;
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let chain = parse_chain(p.chain.as_deref())?;
            let client = make_client(&dir, env, tor_proxy);
            let out = rt()
                .block_on(client.link_address(
                    posture,
                    &p.profile_id,
                    &p.address,
                    chain,
                    &p.signature,
                    now,
                ))
                .map_err(map_err)?;
            val(out)
        }
        "monerium.provision_iban" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                address: String,
                #[serde(default)] chain: Option<String>,
                #[serde(default)] owner_verified: bool,
            );
            require_owner_verified(p.owner_verified, "monerium.provision_iban")?;
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let chain = parse_chain(p.chain.as_deref())?;
            let client = make_client(&dir, env, tor_proxy);
            let out = rt()
                .block_on(client.provision_iban(posture, &p.address, chain, now))
                .map_err(map_err)?;
            val(out)
        }
        "monerium.move_iban" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                iban: String,
                address: String,
                #[serde(default)] chain: Option<String>,
                #[serde(default)] owner_verified: bool,
            );
            require_owner_verified(p.owner_verified, "monerium.move_iban")?;
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let chain = parse_chain(p.chain.as_deref())?;
            let client = make_client(&dir, env, tor_proxy);
            let out = rt()
                .block_on(client.move_iban(posture, &p.iban, &p.address, chain, now))
                .map_err(map_err)?;
            val(out)
        }
        "monerium.sync" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                #[serde(default)] fallback_address: Option<String>,
            );
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let client = make_client(&dir, env, tor_proxy);
            let snap = rt()
                .block_on(client.sync_snapshot(posture, p.fallback_address.as_deref(), now))
                .map_err(map_err)?;
            let journal = record_monerium_sync_snapshot(&dir, &snap).map_err(map_err)?;
            val(json!({ "snapshot": snap, "journal": journal }))
        }
        "monerium.prepare_order" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                #[serde(default)] chain: Option<String>,
                #[serde(default)] account_kind: Option<String>,
                source_address: String,
                recipient_name: String,
                #[serde(default)] recipient_kind: Option<String>,
                #[serde(default)] recipient_country: Option<String>,
                recipient_iban: String,
                amount_eur: String,
                #[serde(default)] memo: Option<String>,
                #[serde(default)] source_draft_id: Option<String>,
                approving_principal_id: Uuid,
                approving_device_id: String,
                #[serde(default)] ttl_seconds: Option<i64>,
            );
            let (dir, env, posture, _) = p.net.resolve(clamp_policy)?;
            let chain = parse_chain(p.chain.as_deref())?;
            let amount_cents = parse_eur_to_cents(&p.amount_eur).map_err(map_err)?;
            let prepared = prepare_monerium_redeem_order(
                &dir,
                &PrepareRedeemOrderInput {
                    env,
                    chain,
                    account_kind: parse_account_kind(p.account_kind.as_deref())?,
                    source_address: &p.source_address,
                    recipient_name: &p.recipient_name,
                    recipient_kind: parse_recipient_kind(p.recipient_kind.as_deref())?,
                    recipient_country: p.recipient_country.as_deref(),
                    recipient_iban: &p.recipient_iban,
                    amount_cents,
                    memo: p.memo.as_deref(),
                    source_draft_id: p.source_draft_id.as_deref(),
                    approving_principal_id: p.approving_principal_id,
                    approving_device_id: &p.approving_device_id,
                    via_tor: posture.prefer_tor,
                    ttl_seconds: p.ttl_seconds.unwrap_or(300),
                },
                now,
            )
            .map_err(map_err)?;
            val(prepared)
        }
        "monerium.execute_order" => {
            let p = ffi_params!(
                params;
                #[serde(flatten)] net: MoneriumNetParams,
                intent_id: String,
                signature: String,
                #[serde(default)] risk_acknowledged: bool,
                #[serde(default)] owner_verified: bool,
                #[serde(default)] submit_remote: bool,
            );
            let (dir, env, posture, tor_proxy) = p.net.resolve(clamp_policy)?;
            let journal_snap = load_monerium_journal_read_only(&dir, env).map_err(map_err)?;
            if let Some(preview_intent) = journal_snap
                .intents
                .iter()
                .find(|i| i.intent_id == p.intent_id)
                && preview_intent.account_kind == MoneriumAccountKind::SelfCustodyEoa
            {
                verify_eoa_eip191_signature(
                    &preview_intent.source_address,
                    &preview_intent.preview.place_order_message,
                    &p.signature,
                )
                .map_err(map_err)?;
            }
            let locked = begin_verified_monerium_execution(
                &dir,
                &BeginMoneriumExecutionInput {
                    env,
                    intent_id: &p.intent_id,
                    profile: posture.profile,
                    offline_enforced: posture.offline_enforced,
                    prefer_tor: posture.prefer_tor,
                    tor_socks_proxy: tor_proxy.as_deref(),
                    production_opted_in: posture.production_opted_in,
                    risk_acknowledged: p.risk_acknowledged,
                    owner_verified: p.owner_verified,
                },
                now,
            )
            .map_err(map_err)?;
            if locked.environment != env {
                return Err(FfiError::new(
                    "environment_mismatch",
                    "Requested environment does not match prepared intent environment.",
                ));
            }
            if !p.submit_remote {
                return val(json!({
                    "intent": locked,
                    "submittedRemote": false,
                }));
            }
            let client = make_client(&dir, locked.environment, tor_proxy);
            match rt().block_on(client.submit_redeem_order(
                posture,
                &SubmitRedeemOrderRequest {
                    chain: locked.chain,
                    address: &locked.source_address,
                    amount_cents: locked.amount_cents,
                    recipient_iban: &locked.recipient_iban,
                    recipient_name: &locked.recipient_name,
                    recipient_kind: locked.recipient_kind,
                    recipient_country: locked.recipient_country.as_deref(),
                    memo: locked.memo.as_deref(),
                    message: &locked.preview.place_order_message,
                    signature: &p.signature,
                },
                now,
            )) {
                Ok(order) => {
                    let done = finalize_monerium_execution(
                        &dir,
                        locked.environment,
                        &locked.intent_id,
                        Some(&order),
                        None,
                        None,
                        Utc::now(),
                    )
                    .map_err(map_err)?;
                    val(json!({ "intent": done, "order": order, "submittedRemote": true }))
                }
                Err(MoneriumError::ApiError { status, message })
                    if (400..500).contains(&status) && !is_ambiguous_http_status(status) =>
                {
                    let msg = format!("HTTP {status}: {message}");
                    let failed = finalize_monerium_execution(
                        &dir,
                        locked.environment,
                        &locked.intent_id,
                        None,
                        None,
                        Some(&msg),
                        Utc::now(),
                    )
                    .map_err(map_err)?;
                    Err(FfiError::new(
                        "monerium_api_error",
                        format!(
                            "Order rejected before settlement ({}): {msg}",
                            failed.intent_id
                        ),
                    ))
                }
                Err(err) => {
                    let msg = err.to_string();
                    let _ = finalize_monerium_execution(
                        &dir,
                        locked.environment,
                        &locked.intent_id,
                        None,
                        Some(&msg),
                        None,
                        Utc::now(),
                    );
                    Err(map_err(err))
                }
            }
        }
        "monerium.dismiss_draft" => {
            let p = ffi_params!(
                params;
                #[serde(default)] data_dir: Option<PathBuf>,
                #[serde(default)] environment: Option<String>,
                draft_id: String,
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let env = parse_env(p.environment.as_deref())?;
            val(dismiss_monerium_draft(&dir, env, &p.draft_id).map_err(map_err)?)
        }
        "monerium.clear_history" => {
            let p = ffi_params!(
                default params;
                #[serde(default)] data_dir: Option<PathBuf>,
                #[serde(default)] environment: Option<String>,
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let env = parse_env(p.environment.as_deref())?;
            val(clear_monerium_display_history(&dir, env).map_err(map_err)?)
        }
        "monerium.update_daily_limit" => {
            let p = ffi_params!(
                params;
                #[serde(default)] data_dir: Option<PathBuf>,
                #[serde(default)] environment: Option<String>,
                limit_eur: String,
                #[serde(default)] owner_verified: bool,
            );
            require_owner_verified(p.owner_verified, "monerium.update_daily_limit")?;
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let env = parse_env(p.environment.as_deref())?;
            let cents = parse_eur_to_cents(&p.limit_eur).map_err(map_err)?;
            val(update_monerium_daily_limit(&dir, env, cents, now).map_err(map_err)?)
        }
        "monerium.mcp_call" => {
            let p = ffi_params!(
                params;
                #[serde(default)] data_dir: Option<PathBuf>,
                name: String,
                #[serde(default)] arguments: Value,
                #[serde(default)] caller_label: Option<String>,
                #[serde(default)] is_remote: bool,
                #[serde(default)] security_profile: Option<SecurityProfile>,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] require_tor: Option<bool>,
                #[serde(default)] tor_socks_port: Option<u16>,
                #[serde(default)] tor_socks_unix_path: Option<String>,
                #[serde(default)] private_terms: Vec<String>,
                #[serde(default)] private_corpus: Vec<(String, String)>,
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let (profile, offline) = clamp_policy(
                p.security_profile.unwrap_or(SecurityProfile::LocalOnly),
                p.offline_session_enforced,
            );
            let ctx = DomainMcpCallContext {
                caller_label: p.caller_label,
                is_remote: p.is_remote,
                security_profile: Some(profile),
                offline_session_enforced: offline,
                require_tor: p.require_tor,
                tor_socks_port: p.tor_socks_port,
                tor_socks_unix_path: p.tor_socks_unix_path,
                private_terms: p.private_terms,
                private_corpus: p.private_corpus,
            };
            dispatch_monerium_mcp_tool(&dir, &p.name, &p.arguments, &ctx)
                .map_err(|(_, code, msg)| FfiError::new(code, msg))
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported monerium op: {op}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore};

    #[test]
    fn ffi_monerium_status_siwe_prepare_and_mcp_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        PolicyEpochStore::open(&data_dir)
            .observe(PolicyDimensions::default(), Utc::now())
            .unwrap();

        let status = crate::dispatch::dispatch(
            "monerium.status",
            json!({
                "dataDir": data_dir,
                "environment": "sandbox",
                "securityProfile": "privateCloud",
                "offlineSessionEnforced": false,
                "preferTor": false
            }),
        )
        .unwrap();
        assert_eq!(status["environment"], json!("sandbox"));
        assert_eq!(status["apiVersionHeader"], json!(MONERIUM_API_V2_ACCEPT));
        assert_eq!(status["supportedChains"].as_array().unwrap().len(), 4);

        let siwe = crate::dispatch::dispatch(
            "monerium.build_siwe_link",
            json!({
                "environment": "sandbox",
                "chain": "gnosis",
                "address": "0x59cFC408d310697f9D3598e1BE75B0157a072407"
            }),
        )
        .unwrap();
        assert_eq!(siwe["chainId"], json!(10200));

        let prepared = crate::dispatch::dispatch(
            "monerium.prepare_order",
            json!({
                "dataDir": data_dir,
                "environment": "sandbox",
                "chain": "base",
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Northwind GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "88.25",
                "approvingPrincipalId": Uuid::new_v4(),
                "approvingDeviceId": "mac-local-touchid",
                "securityProfile": "privateCloud",
                "preferTor": false
            }),
        )
        .unwrap();
        assert_eq!(
            prepared["intent"]["preview"]["amountEurFormatted"],
            json!("€88.25")
        );

        let mcp = crate::dispatch::dispatch(
            "monerium.mcp_call",
            json!({
                "dataDir": data_dir,
                "name": "cloak_monerium_status",
                "arguments": {},
                "securityProfile": "privateCloud"
            }),
        )
        .unwrap();
        assert_eq!(mcp["capabilities"]["canSignOrExecute"], json!(false));

        // Consequential FFI ops reject unverified owner calls & cross-env execution.
        for (op, body) in [
            (
                "monerium.provision_iban",
                json!({
                    "dataDir": data_dir,
                    "address": "0x59cFC408d310697f9D3598e1BE75B0157a072407"
                }),
            ),
            (
                "monerium.update_daily_limit",
                json!({ "dataDir": data_dir, "environment": "production", "limitEur": "50000.00" }),
            ),
            (
                "monerium.start_oauth",
                json!({
                    "dataDir": data_dir,
                    "environment": "production",
                    "securityProfile": "privateCloud",
                    "productionOptedIn": true
                }),
            ),
        ] {
            let err = crate::dispatch::dispatch(op, body).unwrap_err();
            assert_eq!(
                err.code, "owner_auth_required",
                "op {op} must require owner auth"
            );
        }
        let intent_id = prepared["intent"]["intentId"].as_str().unwrap();
        let cross_env = crate::dispatch::dispatch(
            "monerium.execute_order",
            json!({
                "dataDir": data_dir,
                "environment": "production",
                "intentId": intent_id,
                "signature": format!("0x{}", "ab".repeat(65)),
                "securityProfile": "privateCloud",
                "preferTor": false,
                "productionOptedIn": true,
                "riskAcknowledged": true,
                "ownerVerified": true,
                "submitRemote": false
            }),
        );
        assert!(cross_env.is_err());

        let bad_kind = crate::dispatch::dispatch(
            "monerium.prepare_order",
            json!({
                "dataDir": data_dir,
                "environment": "sandbox",
                "chain": "base",
                "accountKind": "unknown_kind",
                "sourceAddress": "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                "recipientName": "Northwind GmbH",
                "recipientIban": "DE89370400440532013000",
                "amountEur": "10.00",
                "approvingPrincipalId": Uuid::new_v4(),
                "approvingDeviceId": "mac"
            }),
        );
        assert!(bad_kind.is_err());
    }
}
