//! Windows Funds IPC commands (plan rows 69, 71, 72, 73, 74, 77, 78, 79, 80, 81, 82).
//!
//! Every wallet-reading or value-moving command fails closed until local wallet terms
//! are accepted (`wallet_terms_accepted`) and `SecurityProfile` + `SpendPolicy` allow
//! the operation. Private keys are never logged or returned in read-only list DTOs.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use cloak_core::{
    CURRENT_WALLET_TERMS_VERSION, CloakConfig, DoorRoute, PaymentNetworkId, SecurityProfile,
    WalletKind,
};
use cloak_door::{
    ArcTransferReceipt, BoundlessWithdrawReceipt, CircleGatewayDepositReceipt,
    CircleGatewayEstimate, CircleGatewayStatus, CircleGatewayTransferReceipt, DoorFailure,
    SenderSidecarClient, VeniceClient, VeniceStop, VeniceStopKind, VeniceTopUp,
    fresh_64_hex_identity, recommended_gateway_max_fee,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::contract::AppStateSnapshot;
use crate::{AppError, CloakRuntime, storage, sync_tray_and_emit};

const EXPIRY_NEAR_SECS: i64 = 10 * 24 * 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevealedPrivateKeyDto {
    pub wallet_id: Uuid,
    pub address: String,
    pub private_key_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZkApiExpiryBand {
    None,
    Far,
    Near,
    Due,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkApiWalletStatusDto {
    pub vm_running: bool,
    pub has_note: bool,
    pub note_id: Option<u64>,
    pub note_status: Option<String>,
    pub expiry_ts: Option<i64>,
    pub expiry_band: ZkApiExpiryBand,
    pub days_until_expiry: Option<i64>,
    pub chain_paused: bool,
    pub pending_request: bool,
    pub funding_balance_wei: Option<String>,
    pub auto_withdraw: bool,
    pub active_reminders: Vec<String>,
    pub raw_view: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceCreditBalanceDto {
    pub api_key_usd: Option<f64>,
    pub api_key_diem: Option<f64>,
    pub api_key_can_spend: Option<bool>,
    pub wallet_credit_usd: Option<f64>,
    pub wallet_can_consume: Option<bool>,
    /// One or two words for why the wallet's credit did not read.
    pub wallet_credit_stop: Option<String>,
    pub wallet_base_usdc_micro: Option<u64>,
    /// The least Venice takes for a top-up, in USDC millionths, when its terms read.
    pub top_up_least_micro_usd: Option<u64>,
    pub via_tor: bool,
}

/// How one press of Top Up ended (`VeniceMode.topUp`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum VeniceTopUpOutcome {
    Added { credited: f64, balance: f64 },
    /// `uncertain` when the signed payment may have reached Venice and can
    /// still settle on Base.
    Stopped { message: String, uncertain: bool },
}

impl From<Result<VeniceTopUp, VeniceStop>> for VeniceTopUpOutcome {
    fn from(result: Result<VeniceTopUp, VeniceStop>) -> Self {
        match result {
            Ok(VeniceTopUp { credited, balance }) => Self::Added { credited, balance },
            Err(stop) if stop.sent && stop.kind != VeniceStopKind::PaymentRefused => Self::Stopped {
                message: "Top-up was submitted over Tor and may still settle on Base. Verify live balances before trying again."
                    .to_string(),
                uncertain: true,
            },
            Err(stop) => Self::Stopped {
                message: format!("{}: {}", stop.kind.title(), stop.kind.words()),
                uncertain: false,
            },
        }
    }
}

/// Wallet terms accepted at the current version (`walletTermsAccepted`).
pub fn ensure_wallet_terms(cfg: &CloakConfig) -> Result<(), AppError> {
    if !cfg.wallet_terms_accepted() {
        return Err(AppError::InvalidInput(
            "Accept the wallet terms in Private Cloud first.".to_string(),
        ));
    }
    Ok(())
}

/// Terms accepted and Cloud allowed: what the Mac asks of every Arc and
/// Circle Gateway action (`ArcMode.canUseNetwork`).
fn ensure_cloud_wallet(cfg: &CloakConfig) -> Result<(), AppError> {
    ensure_wallet_terms(cfg)?;
    if cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Set Allowed connections to Cloud allowed to use this wallet.".to_string(),
        ));
    }
    Ok(())
}

/// What the Mac asks of the Venice and Boundless wallets (`VeniceMode.running`,
/// `Wallet.canConnect`): a cloud wallet, and Tor running when Tor routing is on.
fn ensure_token_wallet(cfg: &CloakConfig, tor_running: bool) -> Result<(), AppError> {
    ensure_cloud_wallet(cfg)?;
    if cfg.firewall_snapshot.token_tor && !tor_running {
        return Err(AppError::Runtime(
            "Tor is not running. Start Tor in Private Cloud, then try again.".to_string(),
        ));
    }
    Ok(())
}

/// Spend limits' allowed networks, when they are on (`ArcMode.checkSpendNetworks`).
fn ensure_spend_networks(cfg: &CloakConfig, required: &[PaymentNetworkId]) -> Result<(), AppError> {
    if !cfg.spend_policy.enabled {
        return Ok(());
    }
    match required
        .iter()
        .find(|network| !cfg.spend_policy.allowed_networks.contains(network))
    {
        Some(network) => Err(AppError::InvalidInput(format!(
            "{} is turned off in Allowed networks under Apps & Firewall. Turn it on there to continue.",
            network.name()
        ))),
        None => Ok(()),
    }
}

pub fn compute_expiry_band(expiry_ts: Option<i64>, now_ts: i64) -> (ZkApiExpiryBand, Option<i64>, Vec<String>) {
    let Some(exp) = expiry_ts.filter(|&ts| ts > 0) else {
        return (ZkApiExpiryBand::None, None, Vec::new());
    };
    let remaining = exp - now_ts;
    let days = remaining / 86_400;
    let band = if remaining <= 0 {
        ZkApiExpiryBand::Due
    } else if remaining <= EXPIRY_NEAR_SECS {
        ZkApiExpiryBand::Near
    } else {
        ZkApiExpiryBand::Far
    };
    let mut reminders = Vec::new();
    for (lead_days, label) in [(10, "10d"), (5, "5d"), (2, "2d"), (1, "24h")] {
        if remaining > lead_days * 86_400 {
            reminders.push(label.to_string());
        }
    }
    (band, Some(days), reminders)
}

#[tauri::command]
pub async fn accept_wallet_terms(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let updated = runtime.door_state.update_config(|cfg| {
        cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
        cfg.wallet_terms_accepted_at = Some(now.clone());
    });
    runtime.save_config_and_sync(&updated)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn reveal_wallet_private_key(
    wallet_id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RevealedPrivateKeyDto, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
    let Some((address, key_hex)) = guard.wallet_private_key_by_id(wallet_id) else {
        return Err(AppError::NotFound("Wallet not found.".to_string()));
    };
    let trimmed = key_hex.trim();
    let formatted = if trimmed.starts_with("0x") || trimmed.starts_with("0X") {
        trimmed.to_ascii_lowercase()
    } else {
        format!("0x{}", trimmed.to_ascii_lowercase())
    };
    Ok(RevealedPrivateKeyDto {
        wallet_id,
        address: address.to_string(),
        private_key_hex: formatted,
    })
}

#[tauri::command]
pub async fn set_zkapi_auto_withdraw(
    enabled: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated = runtime.door_state.update_config(|cfg| {
        cfg.zkapi_auto_withdraw = enabled;
    });
    runtime.save_config_and_sync(&updated)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn get_zkapi_wallet_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ZkApiWalletStatusDto, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Zkapi) {
        return Err(AppError::SecurityProfileBlocked(
            "zkAPI is blocked under the current security profile.".to_string(),
        ));
    }
    let Some(client) = runtime.current_zkapi_client() else {
        return Ok(ZkApiWalletStatusDto {
            vm_running: false,
            has_note: false,
            note_id: None,
            note_status: None,
            expiry_ts: None,
            expiry_band: ZkApiExpiryBand::None,
            days_until_expiry: None,
            chain_paused: false,
            pending_request: false,
            funding_balance_wei: None,
            auto_withdraw: cfg.zkapi_auto_withdraw,
            active_reminders: Vec::new(),
            raw_view: None,
        });
    };

    let view = client
        .view_deposit(true)
        .await
        .map_err(|e| AppError::Runtime(e.message))?;
    let wallet = view.get("wallet");
    let chain = view.get("chain");
    let has_note = wallet
        .and_then(|w| w.get("has_note"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pending_request = wallet
        .and_then(|w| w.get("pending_request"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let note_id = wallet
        .and_then(|w| w.get("note"))
        .and_then(|n| n.get("note_id"))
        .and_then(Value::as_u64);
    let expiry_ts = chain
        .and_then(|c| c.get("note"))
        .and_then(|n| n.get("expiry_ts"))
        .and_then(Value::as_i64)
        .or_else(|| {
            wallet
                .and_then(|w| w.get("note"))
                .and_then(|n| n.get("expiry_ts"))
                .and_then(Value::as_i64)
        });
    let note_status = chain
        .and_then(|c| c.get("note"))
        .and_then(|n| n.get("status"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let chain_paused = chain
        .and_then(|c| c.get("paused"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let funding_balance_wei = chain
        .and_then(|c| c.get("balance_wei"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let now_ts = chain
        .and_then(|c| c.get("time"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| Utc::now().timestamp());
    let (expiry_band, days_until_expiry, active_reminders) = compute_expiry_band(expiry_ts, now_ts);

    Ok(ZkApiWalletStatusDto {
        vm_running: true,
        has_note,
        note_id,
        note_status,
        expiry_ts,
        expiry_band,
        days_until_expiry,
        chain_paused,
        pending_request,
        funding_balance_wei,
        auto_withdraw: cfg.zkapi_auto_withdraw,
        active_reminders,
        raw_view: Some(view),
    })
}

#[tauri::command]
pub async fn quote_zkapi_deposit(
    micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Zkapi) {
        return Err(AppError::SecurityProfileBlocked(
            "zkAPI is blocked under the current security profile.".to_string(),
        ));
    }
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .quote_funding(micro_usd)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn approve_zkapi_deposit(
    quote_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Zkapi) {
        return Err(AppError::SecurityProfileBlocked(
            "zkAPI is blocked under the current security profile.".to_string(),
        ));
    }
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .approve_funding(&quote_id)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn estimate_zkapi_withdrawal_fee(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .estimate_withdrawal_fee()
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn quote_zkapi_withdrawal(
    destination: String,
    note_id: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .quote_withdrawal(&destination, note_id)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn approve_zkapi_withdrawal(
    quote_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .approve_withdrawal(&quote_id)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn quote_zkapi_send_eth(
    destination: String,
    amount_wei: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .quote_return_eth(&destination, &amount_wei)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn approve_zkapi_send_eth(
    quote_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let client = runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))?;
    client
        .approve_return_eth(&quote_id)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn get_venice_credit_balance(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceCreditBalanceDto, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.active_tor_socks().is_some())?;
    let (api_key, venice_wallet) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        let key = guard.venice_api_key().map(str::to_string);
        let wallet = guard
            .wallet_address_for_kind(WalletKind::Venice)
            .zip(guard.wallet_private_key_for_kind(WalletKind::Venice))
            .map(|(a, k)| (a.to_string(), k.to_string()));
        (key, wallet)
    };
    let use_tor = cfg.firewall_snapshot.token_tor;
    let mut out = VeniceCreditBalanceDto {
        api_key_usd: None,
        api_key_diem: None,
        api_key_can_spend: None,
        wallet_credit_usd: None,
        wallet_can_consume: None,
        wallet_credit_stop: None,
        wallet_base_usdc_micro: None,
        top_up_least_micro_usd: None,
        via_tor: use_tor,
    };

    // A key that does not read leaves the wallet's figures to read
    // (`VeniceMode.refreshBalances`).
    if let Some(key) = api_key {
        let client = VeniceClient::new(use_tor).with_tor_socks_override(runtime.active_tor_socks());
        if let Ok(bal) = client.fetch_api_key_balance(&key).await {
            out.api_key_usd = bal.usd;
            out.api_key_diem = bal.diem;
            out.api_key_can_spend = Some(bal.can_spend);
            out.via_tor = bal.via_tor;
        }
    }

    if let Some((addr, priv_key)) = venice_wallet {
        let sender = payment_helper(&runtime).await?;
        let identity = fresh_64_hex_identity();
        if let Ok(usdc) = sender.read_venice_base_balance(&addr).await {
            out.wallet_base_usdc_micro = Some(usdc);
        }
        match sender.read_venice_wallet_balance(&priv_key, &addr, &identity).await {
            Ok(wb) => {
                out.wallet_credit_usd = Some(wb.balance_usd);
                out.wallet_can_consume = Some(wb.can_consume);
            }
            Err(stop) => out.wallet_credit_stop = Some(stop.kind.title().to_string()),
        }
        if let Ok(terms) = sender.venice_top_up_terms(&identity).await {
            out.top_up_least_micro_usd = Some(terms.least);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn top_up_venice_credit(
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceTopUpOutcome, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.active_tor_socks().is_some())?;
    let (addr, key) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Venice)
            .zip(guard.wallet_private_key_for_kind(WalletKind::Venice))
            .map(|(a, k)| (a.to_string(), k.to_string()))
            .ok_or_else(|| AppError::NotFound("Create a Venice wallet first.".to_string()))?
    };
    let sender = payment_helper(&runtime).await?;
    let result = sender
        .add_venice_credit(&key, &addr, amount_micro_usd, &fresh_64_hex_identity())
        .await;
    Ok(result.into())
}

/// Cloak's payment helper, which holds no keys and signs only what it is
/// sent (`Supervisor.exchange`).
async fn payment_helper(runtime: &CloakRuntime) -> Result<Arc<SenderSidecarClient>, AppError> {
    runtime.ensure_sender_client().await.map_err(|_| {
        AppError::Runtime(
            "Cloak's payment helper did not start. Restart Cloak, then try again.".to_string(),
        )
    })
}

/// The private key of the wallet of `kind`, or what to do when there is none.
fn wallet_key(runtime: &CloakRuntime, kind: WalletKind, missing: &str) -> Result<String, AppError> {
    let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
    guard
        .wallet_private_key_for_kind(kind)
        .map(str::to_string)
        .ok_or_else(|| AppError::NotFound(missing.to_string()))
}

/// How a wallet request stopped, in plain words (`RemoteStop.title` and
/// `words`). A request that moves money and stopped without a clear answer
/// may still land, so it says to check balances first.
fn wallet_stop(failure: DoorFailure, asset: &str, via_tor: bool, moves_money: bool) -> AppError {
    let words = match failure.code {
        // Cloak's own checks, already in plain words.
        "invalid_request_error" => return AppError::InvalidInput(failure.message),
        "insufficient_funds" => format!("Not enough funds. Add {asset} to the wallet, then try again."),
        "wallet_refused" => "Wallet declined. The provider declined this wallet.".to_string(),
        "model_unavailable" => {
            "Model unavailable. This model can't be used now. Pick another in Chat.".to_string()
        }
        "tor_down" if via_tor => "Tor couldn't reach the network (slow or dropped Tor circuit). Try again for a fresh Tor exit.".to_string(),
        "tor_down" => "Couldn't reach the network. Check your internet connection and try again.".to_string(),
        "tor_exit_blocked" if via_tor => "The provider's firewall blocked this Tor exit node. Try again to switch to a fresh Tor circuit.".to_string(),
        "tor_exit_blocked" => "The provider's firewall turned the request away. Try again in a moment.".to_string(),
        _ if moves_money => "No complete answer came back. It may still go through, so check balances before trying again.".to_string(),
        _ => "No complete answer came back. Try again.".to_string(),
    };
    AppError::Runtime(words)
}

/// The Boundless deposit this PC keeps, as the sender last reported it
/// (`Remote.kept`).
fn saved_boundless_deposit(runtime: &CloakRuntime) -> Result<Value, AppError> {
    runtime.load_tempo_deposit().ok_or_else(|| {
        AppError::NotFound("There is no open deposit, so there is nothing to refund.".to_string())
    })
}

/// Closes the saved Boundless deposit with the provider, which refunds what
/// is unspent, keeping each change the sender reports (`Wallet.close`).
#[tauri::command]
pub async fn close_boundless_channel(
    model: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.active_tor_socks().is_some())?;
    let deposit = saved_boundless_deposit(&runtime)?;
    let key = wallet_key(&runtime, WalletKind::Tempo, "Create a Boundless wallet first.")?;
    let deposit_path = runtime.tempo_deposit_path();
    payment_helper(&runtime)
        .await?
        .close_boundless_channel(&key, deposit, &model, move |kept| {
            storage::write_owner_only_atomically(&deposit_path, kept).map_err(|e| e.to_string())
        })
        .await
        .map_err(|f| wallet_stop(f, "USDC.e on Tempo", cfg.firewall_snapshot.token_tor, true))
}

/// The network's own close of the saved Boundless deposit (`Wallet.withdraw`).
#[tauri::command]
pub async fn withdraw_boundless_channel(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BoundlessWithdrawReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.active_tor_socks().is_some())?;
    let deposit = saved_boundless_deposit(&runtime)?;
    let key = wallet_key(&runtime, WalletKind::Tempo, "Create a Boundless wallet first.")?;
    payment_helper(&runtime)
        .await?
        .withdraw_boundless_channel(&key, deposit)
        .await
        .map_err(|f| wallet_stop(f, "USDC.e on Tempo", cfg.firewall_snapshot.token_tor, true))
}

/// Sends Arc USDC (`ArcMode.transferUSDC`).
#[tauri::command]
pub async fn send_arc_usdc(
    to: String,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ArcTransferReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_cloud_wallet(&cfg)?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc])?;
    let key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    payment_helper(&runtime)
        .await?
        .send_arc_usdc(&key, &to, amount_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true))
}

/// Deposits Arc USDC into Circle Gateway on Arc (`ArcMode.depositToGateway`).
#[tauri::command]
pub async fn circle_gateway_deposit(
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayDepositReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_cloud_wallet(&cfg)?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc])?;
    let key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    payment_helper(&runtime)
        .await?
        .circle_gateway_deposit(&key, amount_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true))
}

/// Circle Gateway's quote for a bridge from Arc to Base, with the fee cap
/// the bridge will sign (`CircleGatewayEstimate.recommendedMaxFee`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayBridgeQuote {
    #[serde(flatten)]
    pub estimate: CircleGatewayEstimate,
    pub max_fee_micros: u64,
}

/// Quotes a bridge from the Arc wallet's Gateway balance to `recipient` on
/// Base before it is confirmed (`ArcMode.estimateGatewayBridge`).
#[tauri::command]
pub async fn circle_gateway_estimate(
    recipient: String,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<GatewayBridgeQuote, AppError> {
    let cfg = runtime.door_state.config();
    ensure_cloud_wallet(&cfg)?;
    let depositor = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let estimate = payment_helper(&runtime)
        .await?
        .circle_gateway_estimate(&depositor, &recipient, amount_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, false))?;
    Ok(GatewayBridgeQuote {
        max_fee_micros: recommended_gateway_max_fee(estimate.total_fee_micros),
        estimate,
    })
}

/// Bridges Gateway USDC from Arc to `recipient` on Base, paying at most
/// the quote's fee cap (`ArcMode.bridgeArcToBaseViaGateway`).
#[tauri::command]
pub async fn circle_gateway_transfer(
    recipient: String,
    amount_micro_usd: u64,
    max_fee_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayTransferReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_cloud_wallet(&cfg)?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc, PaymentNetworkId::Base])?;
    let key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    payment_helper(&runtime)
        .await?
        .circle_gateway_transfer(&key, &recipient, amount_micro_usd, max_fee_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true))
}

/// Reads where a Circle Gateway bridge has got to (`ArcMode.checkGatewayTransferStatus`).
#[tauri::command]
pub async fn circle_gateway_status(
    transfer_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayStatus, AppError> {
    let cfg = runtime.door_state.config();
    ensure_cloud_wallet(&cfg)?;
    payment_helper(&runtime)
        .await?
        .circle_gateway_status(&transfer_id)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_cloud() -> CloakConfig {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
        cfg
    }

    #[test]
    fn wallets_wait_for_the_terms_and_cloud_allowed() {
        let mut cfg = signed_cloud();
        assert!(ensure_cloud_wallet(&cfg).is_ok());

        cfg.wallet_terms_version = 0;
        assert!(matches!(ensure_cloud_wallet(&cfg), Err(AppError::InvalidInput(_))));

        let mut local = signed_cloud();
        local.set_security_profile(SecurityProfile::LocalOnly);
        assert!(matches!(
            ensure_cloud_wallet(&local),
            Err(AppError::SecurityProfileBlocked(_))
        ));
    }

    #[test]
    fn venice_and_boundless_wallets_need_tor_running_only_when_tor_routing_is_on() {
        let mut cfg = signed_cloud();
        cfg.firewall_snapshot.token_tor = true;
        assert!(matches!(ensure_token_wallet(&cfg, false), Err(AppError::Runtime(_))));
        assert!(ensure_token_wallet(&cfg, true).is_ok());

        cfg.firewall_snapshot.token_tor = false;
        assert!(ensure_token_wallet(&cfg, false).is_ok());
    }

    #[test]
    fn allowed_networks_bind_only_while_spend_limits_are_on() {
        let mut cfg = signed_cloud();
        cfg.spend_policy.enabled = true;
        cfg.spend_policy.allowed_networks = [PaymentNetworkId::Arc].into_iter().collect();
        let bridge = [PaymentNetworkId::Arc, PaymentNetworkId::Base];
        assert!(ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc]).is_ok());
        assert!(ensure_spend_networks(&cfg, &bridge).is_err());

        cfg.spend_policy.enabled = false;
        assert!(ensure_spend_networks(&cfg, &bridge).is_ok());
    }

    #[test]
    fn a_top_up_is_uncertain_only_when_it_may_have_reached_venice() {
        let stop = |kind, sent| {
            VeniceTopUpOutcome::from(Err::<VeniceTopUp, _>(VeniceStop {
                kind,
                sent,
                detail: String::new(),
            }))
        };
        let uncertain = |outcome| matches!(outcome, VeniceTopUpOutcome::Stopped { uncertain, .. } if uncertain);
        assert!(uncertain(stop(VeniceStopKind::Failed, true)));
        assert!(uncertain(stop(VeniceStopKind::Unreachable, true)));
        assert!(!uncertain(stop(VeniceStopKind::PaymentRefused, true)));
        assert!(!uncertain(stop(VeniceStopKind::Unreachable, false)));
        assert!(!uncertain(stop(VeniceStopKind::BelowLeast, false)));
        assert_eq!(
            VeniceTopUpOutcome::from(Ok(VeniceTopUp { credited: 5.0, balance: 7.5 })),
            VeniceTopUpOutcome::Added { credited: 5.0, balance: 7.5 }
        );
    }

    #[test]
    fn expiry_band_classifies_far_near_and_due_with_reminders() {
        let now = 1_700_000_000;
        let (band_far, days_far, rem_far) = compute_expiry_band(Some(now + 20 * 86_400), now);
        assert_eq!(band_far, ZkApiExpiryBand::Far);
        assert_eq!(days_far, Some(20));
        assert_eq!(rem_far, vec!["10d", "5d", "2d", "24h"]);

        let (band_near, _, rem_near) = compute_expiry_band(Some(now + 4 * 86_400), now);
        assert_eq!(band_near, ZkApiExpiryBand::Near);
        assert_eq!(rem_near, vec!["2d", "24h"]);

        let (band_due, _, rem_due) = compute_expiry_band(Some(now - 60), now);
        assert_eq!(band_due, ZkApiExpiryBand::Due);
        assert!(rem_due.is_empty());
    }
}
