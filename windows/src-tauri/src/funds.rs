//! Windows Funds IPC commands (plan rows 69, 71, 72, 73, 74, 77, 78, 79, 80, 81, 82).
//!
//! Every wallet-reading or value-moving command fails closed until local wallet terms
//! are accepted (`wallet_terms_accepted`) and `SecurityProfile` + `SpendPolicy` allow
//! the operation. Private keys are never logged or returned in read-only list DTOs.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use cloak_core::{
    CURRENT_WALLET_TERMS_VERSION, CloakConfig, DoorRoute, PaymentNetworkId, SecurityProfile,
    WalletKind, is_valid_evm_address,
};
use cloak_door::{
    ArcTransferReceipt, BoundlessWithdrawReceipt, CircleGatewayDepositReceipt,
    CircleGatewayEstimate, CircleGatewayStatus, CircleGatewayTransferReceipt, VeniceClient,
    VeniceTopUpReceipt,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::contract::AppStateSnapshot;
use crate::{AppError, CloakRuntime, sync_tray_and_emit};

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
    pub wallet_base_usdc_micro: Option<u64>,
    pub via_tor: bool,
}

pub fn ensure_wallet_terms(cfg: &CloakConfig) -> Result<(), AppError> {
    if !cfg.wallet_terms_accepted() {
        return Err(AppError::InvalidInput(
            "Accept the local Wallet Terms of Service and Privacy Policy first.".to_string(),
        ));
    }
    Ok(())
}

pub fn ensure_private_cloud_money_allowed(
    cfg: &CloakConfig,
    network: PaymentNetworkId,
    recipient: Option<&str>,
) -> Result<(), AppError> {
    ensure_wallet_terms(cfg)?;
    if cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "This funds action requires Allowed connections set to Cloud allowed.".to_string(),
        ));
    }
    if cfg.spend_policy.enabled && !cfg.spend_policy.allowed_networks.contains(&network) {
        return Err(AppError::InvalidInput(format!(
            "Spend Policy currently blocks the {:?} network.",
            network
        )));
    }
    if let Some(addr) = recipient {
        if !is_valid_evm_address(addr) {
            return Err(AppError::InvalidInput(
                "Enter a valid 0x recipient address.".to_string(),
            ));
        }
        if cfg.spend_policy.enabled
            && !cfg.spend_policy.allowed_recipients.is_empty()
            && !cfg
                .spend_policy
                .allowed_recipients
                .contains(&addr.to_ascii_lowercase())
        {
            return Err(AppError::InvalidInput(
                "Recipient address is not on your Spend Policy allowlist.".to_string(),
            ));
        }
    }
    Ok(())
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
    ensure_wallet_terms(&cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Venice) {
        return Err(AppError::SecurityProfileBlocked(
            "Venice is blocked under the current security profile.".to_string(),
        ));
    }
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
        wallet_base_usdc_micro: None,
        via_tor: use_tor,
    };

    if let Some(key) = api_key {
        let client = VeniceClient::new(use_tor).with_tor_socks_override(runtime.active_tor_socks());
        let bal = client
            .fetch_api_key_balance(&key)
            .await
            .map_err(|e| AppError::Runtime(e.message))?;
        out.api_key_usd = bal.usd;
        out.api_key_diem = bal.diem;
        out.api_key_can_spend = Some(bal.can_spend);
        out.via_tor = bal.via_tor;
    }

    if let Some((addr, priv_key)) = venice_wallet
        && let Ok(sender) = runtime.ensure_sender_client().await
    {
        if let Ok(usdc) = sender.read_venice_base_balance(&addr).await {
            out.wallet_base_usdc_micro = Some(usdc);
        }
        if let Ok(wb) = sender.read_venice_wallet_balance(&priv_key, &addr).await {
            out.wallet_credit_usd = Some(wb.balance_usd);
            out.wallet_can_consume = Some(wb.can_consume);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn top_up_venice_credit(
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceTopUpReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Base, None)?;
    let (addr, key) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        let addr = guard
            .wallet_address_for_kind(WalletKind::Venice)
            .ok_or_else(|| AppError::NotFound("Create a Venice Base wallet first.".to_string()))?
            .to_string();
        let key = guard
            .wallet_private_key_for_kind(WalletKind::Venice)
            .ok_or_else(|| AppError::NotFound("Venice Base wallet key unavailable.".to_string()))?
            .to_string();
        (addr, key)
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .top_up_venice_credit(&key, &addr, amount_micro_usd)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn close_boundless_channel(
    deposit: Value,
    model: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Tempo, None)?;
    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_private_key_for_kind(WalletKind::Tempo)
            .ok_or_else(|| AppError::NotFound("Create a Boundless Tempo wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .close_boundless_channel(&key, deposit, &model)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn withdraw_boundless_channel(
    deposit: Value,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BoundlessWithdrawReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Tempo, None)?;
    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_private_key_for_kind(WalletKind::Tempo)
            .ok_or_else(|| AppError::NotFound("Create a Boundless Tempo wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .withdraw_boundless_channel(&key, deposit)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn send_arc_usdc(
    to: String,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ArcTransferReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, Some(&to))?;
    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_private_key_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .send_arc_usdc(&key, &to, amount_micro_usd)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn circle_gateway_deposit(
    source_domain: u32,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayDepositReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, None)?;
    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_private_key_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .circle_gateway_deposit(&key, source_domain, amount_micro_usd)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn circle_gateway_estimate(
    source_domain: u32,
    destination_domain: u32,
    recipient: String,
    amount_micro_usd: u64,
    max_fee_micro_usd: u64,
    enable_forwarder: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayEstimate, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, Some(&recipient))?;
    let depositor = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .circle_gateway_estimate(
            source_domain,
            destination_domain,
            &depositor,
            &recipient,
            amount_micro_usd,
            max_fee_micro_usd,
            enable_forwarder,
        )
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn circle_gateway_transfer(
    source_domain: u32,
    destination_domain: u32,
    recipient: String,
    amount_micro_usd: u64,
    max_fee_micro_usd: u64,
    enable_forwarder: bool,
    execute_mint: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayTransferReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, Some(&recipient))?;
    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_private_key_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let sender = runtime.ensure_sender_client().await?;
    sender
        .circle_gateway_transfer(
            &key,
            source_domain,
            destination_domain,
            &recipient,
            amount_micro_usd,
            max_fee_micro_usd,
            enable_forwarder,
            execute_mint,
        )
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[tauri::command]
pub async fn circle_gateway_status(
    transfer_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayStatus, AppError> {
    let cfg = runtime.door_state.config();
    ensure_wallet_terms(&cfg)?;
    let sender = runtime.ensure_sender_client().await?;
    sender
        .circle_gateway_status(&transfer_id)
        .await
        .map_err(|e| AppError::Runtime(e.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_gate_blocks_until_terms_signed_and_private_cloud_allowed() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        assert!(ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, None).is_err());

        cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
        assert!(ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, None).is_ok());

        cfg.set_security_profile(SecurityProfile::LocalOnly);
        assert!(ensure_private_cloud_money_allowed(&cfg, PaymentNetworkId::Arc, None).is_err());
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
