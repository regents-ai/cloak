//! Windows Funds IPC commands (plan rows 69, 71, 72, 73, 74, 77, 78, 79, 80, 81, 82, 130, 132).
//!
//! Every wallet-reading or value-moving command fails closed until local wallet terms
//! are accepted (`wallet_terms_accepted`) and `SecurityProfile` + `SpendPolicy` allow
//! the operation. Private keys are never logged or returned in read-only list DTOs.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use cloak_core::{
    CURRENT_WALLET_TERMS_VERSION, CloakConfig, DoorRoute, GatewayTransferRecord, PaymentNetworkId,
    PendingCctpBurn, SecurityProfile, WalletKind,
};
use cloak_door::{
    ArcTransferReceipt, BoundlessWithdrawReceipt, CircleCctpAttestation, CircleCctpBurnReceipt,
    CircleCctpMintReceipt, CircleGatewayDepositReceipt, CircleGatewayEstimate, CircleGatewayStatus,
    CircleGatewayTransferReceipt, DoorFailure, PayPress, PayQuote, PayRoute, VeniceClient,
    VeniceModelRateLimit, VeniceStop, VeniceStopKind, VeniceTopUp, WithdrawalFeeEstimate,
    ZkApiClient, ZkApiState, ZkApiWallet, fresh_64_hex_identity, is_tx_hash, press_stop_words,
    quote_went_stale, read_stop_words, recommended_gateway_max_fee,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::contract::AppStateSnapshot;
use crate::{AppError, CloakRuntime, note_failure, storage, sync_tray_and_emit};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevealedPrivateKeyDto {
    pub wallet_id: Uuid,
    pub address: String,
    pub private_key_hex: String,
}

/// One read of the zkAPI wallet after its follow calls, and the state it
/// gives (`Payer.refresh`, `Payer.state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkApiWalletStatusDto {
    pub wallet: ZkApiWallet,
    pub state: ZkApiState,
    /// Why the follow calls after the read stopped, in plain words.
    pub stop: Option<String>,
}

/// How one press of a zkAPI review's button ended (`Payer.confirm`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum ZkApiApproveOutcome {
    Sent { transaction: Option<String> },
    /// `stale` when the payer turned the quote away as expired or changed:
    /// the review then asks for a new quote.
    Stopped { message: String, stale: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceCreditBalanceDto {
    pub api_key_usd: Option<f64>,
    pub api_key_diem: Option<f64>,
    pub api_key_bundled_credits: Option<f64>,
    pub api_key_can_spend: Option<bool>,
    pub api_key_next_epoch_begins: Option<String>,
    pub api_key_expiration: Option<String>,
    pub api_key_rate_limits: Vec<VeniceModelRateLimit>,
    pub api_key_checked_at: Option<String>,
    /// Plain-English reason why the Venice API key balance did not read.
    pub api_key_stop: Option<String>,
    pub wallet_credit_usd: Option<f64>,
    pub wallet_can_consume: Option<bool>,
    /// One or two words for why the wallet's credit did not read.
    pub wallet_credit_stop: Option<String>,
    pub wallet_base_usdc_micro: Option<u64>,
    /// The least Venice takes for a top-up, in USDC millionths, when its terms read.
    pub top_up_least_micro_usd: Option<u64>,
    pub via_tor: bool,
}

/// Read-only on-chain Base Mainnet `VVV`, `sVVV`, and liquid `DIEM` balances
/// (strictly separate from Venice API daily DIEM inference credits).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceOnChainHoldingsDto {
    pub address: String,
    pub vvv_wei: String,
    pub svvv_wei: String,
    pub diem_wei: String,
    pub vvv_formatted: String,
    pub svvv_formatted: String,
    pub diem_formatted: String,
    pub checked_at: String,
    pub via_tor: bool,
}

/// Formats an 18-decimal base-10 wei string with up to 4 fractional digits using
/// exact string math (no floating-point precision loss for large balances).
pub(crate) fn format_erc20_18(wei: &str) -> String {
    let trimmed = wei.trim().trim_start_matches('0');
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return "0".to_string();
    }
    let (whole, frac_raw) = if trimmed.len() <= 18 {
        let mut padded = String::with_capacity(18);
        for _ in 0..(18 - trimmed.len()) {
            padded.push('0');
        }
        padded.push_str(trimmed);
        ("0", padded)
    } else {
        let split = trimmed.len() - 18;
        (&trimmed[..split], trimmed[split..].to_string())
    };
    let frac4 = &frac_raw[..4];
    let frac_trimmed = frac4.trim_end_matches('0');
    if frac_trimmed.is_empty() {
        if whole == "0" {
            // Non-zero dust below 0.0001
            "<0.0001".to_string()
        } else {
            whole.to_string()
        }
    } else {
        format!("{whole}.{frac_trimmed}")
    }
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

impl VeniceTopUpOutcome {
    /// A top-up's result, its stop's words naming Tor only when the top-up
    /// went over it.
    fn new(result: Result<VeniceTopUp, VeniceStop>, via_tor: bool) -> Self {
        match result {
            Ok(VeniceTopUp { credited, balance }) => Self::Added { credited, balance },
            Err(stop) if stop.sent && stop.kind != VeniceStopKind::PaymentRefused => Self::Stopped {
                message: "The top-up was sent and may still settle on Base. Check balances before trying again."
                    .to_string(),
                uncertain: true,
            },
            Err(stop) => Self::Stopped {
                message: format!("{}: {}", stop.kind.title(via_tor), stop.kind.words(via_tor)),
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
/// `Wallet.canConnect`): a cloud wallet, and Cloak running when Tor routing
/// is on, since their requests then go through the Sealed VM.
pub(crate) fn ensure_token_wallet(cfg: &CloakConfig, cloak_running: bool) -> Result<(), AppError> {
    ensure_cloud_wallet(cfg)?;
    if cfg.firewall_snapshot.token_tor && !cloak_running {
        return Err(AppError::Runtime(crate::START_CLOAK_WORDS.to_string()));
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

#[cfg(any(windows, test))]
const HELLO_FAILED: &str = "Windows Hello couldn't confirm it's you, so the key stays hidden. Try again.";

/// What one Windows Hello answer (`UserConsentVerificationResult`) means for
/// showing a private key: only Verified shows it, and Canceled shows nothing,
/// as the Mac's `ExportPrivateKeyButton` stays quiet on a cancel.
#[cfg(any(windows, test))]
fn hello_answer(code: i32) -> Result<bool, AppError> {
    let words = match code {
        0 => return Ok(true),
        6 => return Ok(false),
        1 | 2 => {
            "Windows Hello isn't set up on this PC. Add a PIN, fingerprint or face in Windows Settings under Accounts, then try again."
        }
        3 => "Windows Hello is turned off on this PC by its administrator, so the key can't be shown.",
        4 => "Windows Hello is busy. Try again in a moment.",
        5 => "Windows Hello couldn't confirm it's you after several tries. Try again later.",
        _ => HELLO_FAILED,
    };
    Err(AppError::Vault(words.to_string()))
}

/// Asks Windows Hello, over Cloak's main window, to confirm the person at
/// this PC before a private key is read or a shielded spend is authorized
/// (`LAContext.evaluatePolicy` in the Mac app). False when the person cancels.
#[cfg(windows)]
pub(crate) async fn confirm_owner_for(app: &AppHandle, prompt: &str) -> Result<bool, AppError> {
    use tauri::Manager;

    let failed = || AppError::Vault(HELLO_FAILED.to_string());
    let window = app.get_webview_window("main").ok_or_else(failed)?;
    // The handle crosses to the blocking thread as a number: a raw pointer is not `Send`.
    let hwnd = window.hwnd().map_err(|_| failed())?.0 as isize;
    let prompt_owned = prompt.to_string();
    let code = tauri::async_runtime::spawn_blocking(move || -> windows::core::Result<i32> {
        use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
        use windows::core::{HSTRING, factory};
        use windows_future::IAsyncOperation;

        let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        // SAFETY: `hwnd` is the live handle of Cloak's main window, which owns the prompt.
        let answer: IAsyncOperation<UserConsentVerificationResult> = unsafe {
            interop.RequestVerificationForWindowAsync(
                HWND(hwnd as *mut core::ffi::c_void),
                &HSTRING::from(prompt_owned),
            )
        }?;
        Ok(answer.get()?.0)
    })
    .await
    .map_err(|_| failed())?
    .map_err(|_| failed())?;
    hello_answer(code)
}

#[cfg(any(target_os = "linux", test))]
const POLKIT_ACTION_REVEAL_KEY: &str = "sh.regents.cloak.reveal-key";
#[cfg(target_os = "linux")]
const POLKIT_ACTION_FALLBACK: &str = "org.freedesktop.policykit.exec";

/// Parses `/proc/self/stat` field 22 (`starttime`) for Polkit's race-free
/// `--process pid,start-time` subject argument.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat_start_time(stat_line: &str) -> Option<&str> {
    let after_comm = stat_line.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(19)
}

/// Classifies `pkcheck` exit code and stderr output into verified (`Ok(true)`),
/// user-canceled (`Ok(false)`), or plain-English error (`Err`).
#[cfg(any(target_os = "linux", test))]
fn classify_pkcheck_result(code: Option<i32>, stderr: &str) -> Result<bool, AppError> {
    if code == Some(0) {
        return Ok(true);
    }
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("dismissed") || lower.contains("canceled") || lower.contains("cancelled") {
        return Ok(false);
    }
    if lower.contains("no authentication agent") || lower.contains("not authorized") {
        return Err(AppError::Vault(
            "Your Linux desktop couldn't show an authentication prompt, so the key stays hidden. Make sure a Polkit authentication agent is running and try again."
                .to_string(),
        ));
    }
    Err(AppError::Vault(
        "Linux couldn't confirm it's you, so the key stays hidden. Try again.".to_string(),
    ))
}

#[cfg(any(target_os = "linux", test))]
fn is_unregistered_polkit_action(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not registered") || lower.contains("unknown action")
}

/// Asks Linux Polkit (`pkcheck --allow-user-interaction`) to re-authenticate the
/// signed-in desktop user before revealing a key or authorizing a sensitive spend.
#[cfg(target_os = "linux")]
pub(crate) async fn confirm_owner_for(_app: &AppHandle, _prompt: &str) -> Result<bool, AppError> {
    let pid = std::process::id();
    let subject = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|line| parse_proc_stat_start_time(&line).map(|st| format!("{pid},{st}")))
        .unwrap_or_else(|| pid.to_string());

    async fn run_pkcheck(action_id: &str, subject: &str) -> Result<std::process::Output, AppError> {
        let mut cmd = tokio::process::Command::new("pkcheck");
        cmd.args([
            "--action-id",
            action_id,
            "--process",
            subject,
            "--allow-user-interaction",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
        cloak_core::configure_child_death_signal(cmd.as_std_mut());
        cmd.output().await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                AppError::Vault(
                    "Linux Polkit (pkcheck) isn't installed on this PC, so the key stays hidden. Install polkitd and try again."
                        .to_string(),
                )
            } else {
                AppError::Vault(
                    "Linux couldn't start the authentication prompt, so the key stays hidden. Try again."
                        .to_string(),
                )
            }
        })
    }

    let first = run_pkcheck(POLKIT_ACTION_REVEAL_KEY, &subject).await?;
    let first_err = String::from_utf8_lossy(&first.stderr);
    if !first.status.success() && is_unregistered_polkit_action(&first_err) {
        // Portable bundles (e.g. AppImage without /usr/share/polkit-1/actions installed) fall
        // back to the standard system Polkit exec action so owner re-auth still works.
        let fallback = run_pkcheck(POLKIT_ACTION_FALLBACK, &subject).await?;
        let fallback_err = String::from_utf8_lossy(&fallback.stderr);
        return classify_pkcheck_result(fallback.status.code(), &fallback_err);
    }
    classify_pkcheck_result(first.status.code(), &first_err)
}

/// Only Windows Hello (Windows) or Polkit (Linux) may confirm the person before a sensitive
/// wallet operation proceeds.
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) async fn confirm_owner_for(_app: &AppHandle, _prompt: &str) -> Result<bool, AppError> {
    Err(AppError::Vault(
        "This sensitive wallet action requires OS owner re-authentication.".to_string(),
    ))
}

async fn confirm_owner(app: &AppHandle) -> Result<bool, AppError> {
    confirm_owner_for(app, "Confirm it's you to show this wallet's private key.").await
}

/// The wallet's key once Windows Hello confirms the person; nothing when they cancel.
#[tauri::command]
pub async fn reveal_wallet_private_key(
    wallet_id: Uuid,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<RevealedPrivateKeyDto>, AppError> {
    ensure_wallet_terms(&runtime.door_state.config())?;
    if !confirm_owner(&app).await? {
        return Ok(None);
    }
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
    Ok(Some(RevealedPrivateKeyDto {
        wallet_id,
        address: address.to_string(),
        private_key_hex: formatted,
    }))
}

/// Wallet terms accepted and a security profile that allows zkAPI: what the
/// Mac asks of every zkAPI wallet read and press.
pub(crate) fn ensure_zkapi_wallet(cfg: &CloakConfig) -> Result<(), AppError> {
    ensure_wallet_terms(cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Zkapi) {
        return Err(AppError::SecurityProfileBlocked(
            "Set Allowed connections to Cloud allowed or zkAPI only to use this wallet.".to_string(),
        ));
    }
    Ok(())
}

/// The zkAPI client, once `ensure_zkapi_wallet` allows it and the Sealed VM runs.
pub(crate) fn zkapi_client(runtime: &CloakRuntime) -> Result<Arc<ZkApiClient>, AppError> {
    ensure_zkapi_wallet(&runtime.door_state.config())?;
    runtime
        .current_zkapi_client()
        .ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".to_string()))
}

/// Keeps the deposit's expiry as `wallet` reads it, none once the chain shows the
/// deposit taken, for its reminders and the automatic withdrawal (`Payer.refresh`'s
/// `keep`). A new expiry wakes the guard, which schedules its reminders.
pub(crate) fn keep_deposit_expiry(runtime: &CloakRuntime, wallet: &ZkApiWallet) -> Result<(), AppError> {
    let expiry = match wallet.state() {
        ZkApiState::Taken => None,
        _ => wallet.view.wallet.note.as_ref().map(|note| note.expiry_ts),
    };
    if runtime.door_state.config().deposit_expires == expiry {
        return Ok(());
    }
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.deposit_expires = expiry;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    runtime.expiry_nudge.notify_one();
    Ok(())
}

fn press_stop(press: PayPress, failure: DoorFailure) -> AppError {
    note_failure("zkapi", &failure);
    AppError::Runtime(press_stop_words(press, &failure))
}

/// Why a read of the zkAPI wallet stopped, with what lies under it in this session's log.
fn read_stop(failure: DoorFailure) -> String {
    note_failure("zkapi", &failure);
    read_stop_words(&failure)
}

#[tauri::command]
pub async fn get_zkapi_wallet_status(
    retry: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ZkApiWalletStatusDto, AppError> {
    let (wallet, stop) = zkapi_client(&runtime)?
        .follow_wallet(retry)
        .await
        .map_err(|failure| AppError::Runtime(read_stop(failure)))?;
    keep_deposit_expiry(&runtime, &wallet)?;
    Ok(ZkApiWalletStatusDto {
        state: wallet.state(),
        wallet,
        stop: stop.map(read_stop),
    })
}

#[tauri::command]
pub async fn quote_zkapi_deposit(
    micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PayQuote, AppError> {
    zkapi_client(&runtime)?
        .quote_funding(micro_usd)
        .await
        .map_err(|failure| press_stop(PayPress::Quote, failure))
}

#[tauri::command]
pub async fn estimate_zkapi_withdrawal_fee(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<WithdrawalFeeEstimate, AppError> {
    zkapi_client(&runtime)?
        .estimate_withdrawal_fee()
        .await
        .map_err(|failure| press_stop(PayPress::Quote, failure))
}

#[tauri::command]
pub async fn quote_zkapi_withdrawal(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PayQuote, AppError> {
    let client = zkapi_client(&runtime)?;
    let wallet = client
        .read_wallet()
        .await
        .map_err(|failure| press_stop(PayPress::Quote, failure))?;
    client
        .quote_withdrawal(&wallet)
        .await
        .map_err(|failure| press_stop(PayPress::Quote, failure))
}

#[tauri::command]
pub async fn quote_zkapi_send_eth(
    destination: String,
    amount_wei: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<PayQuote, AppError> {
    zkapi_client(&runtime)?
        .quote_return(&destination, &amount_wei)
        .await
        .map_err(|failure| press_stop(PayPress::Quote, failure))
}

#[tauri::command]
pub async fn approve_zkapi_quote(
    route: PayRoute,
    quote_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ZkApiApproveOutcome, AppError> {
    Ok(match zkapi_client(&runtime)?.approve(route, &quote_id).await {
        Ok(transaction) => ZkApiApproveOutcome::Sent { transaction },
        Err(failure) => ZkApiApproveOutcome::Stopped {
            stale: quote_went_stale(&failure),
            message: press_stop_words(PayPress::Approve, &failure),
        },
    })
}

#[tauri::command]
pub async fn get_venice_credit_balance(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceCreditBalanceDto, AppError> {
    let cfg = runtime.door_state.config();
    if cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Set Allowed connections to Cloud allowed to check Venice credits.".to_string(),
        ));
    }
    if cfg.firewall_snapshot.token_tor && runtime.vm_sender().is_none() {
        return Err(AppError::Runtime(crate::START_CLOAK_WORDS.to_string()));
    }
    let (api_key, venice_wallet) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        let key = guard.venice_api_key().map(str::to_string);
        let wallet = if cfg.wallet_terms_accepted() {
            guard
                .wallet_address_for_kind(WalletKind::Venice)
                .zip(guard.wallet_private_key_for_kind(WalletKind::Venice))
                .map(|(a, k)| (a.to_string(), k.to_string()))
        } else {
            None
        };
        (key, wallet)
    };
    if api_key.is_none() && !cfg.wallet_terms_accepted() {
        ensure_wallet_terms(&cfg)?;
    }
    let use_tor = cfg.firewall_snapshot.token_tor;
    let mut out = VeniceCreditBalanceDto {
        api_key_usd: None,
        api_key_diem: None,
        api_key_bundled_credits: None,
        api_key_can_spend: None,
        api_key_next_epoch_begins: None,
        api_key_expiration: None,
        api_key_rate_limits: Vec::new(),
        api_key_checked_at: None,
        api_key_stop: None,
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
        let sender = runtime.ensure_sender_client().await?;
        let client = VeniceClient::new(sender, fresh_64_hex_identity(), use_tor);
        match client.fetch_api_key_balance(&key).await {
            Ok(bal) => {
                out.api_key_usd = bal.usd;
                out.api_key_diem = bal.diem;
                out.api_key_bundled_credits = bal.bundled_credits;
                out.api_key_can_spend = Some(bal.can_spend);
                out.api_key_next_epoch_begins = bal.next_epoch_begins;
                out.api_key_expiration = bal.key_expiration;
                out.api_key_rate_limits = bal.rate_limits;
                out.api_key_checked_at = Some(bal.checked_at);
                out.via_tor = bal.via_tor;
                crate::expiry_care::sync_venice_key_expiry(
                    &runtime,
                    out.api_key_expiration.as_deref(),
                )
                .await;
            }
            Err(err) => {
                note_failure("venice", &err);
                out.api_key_stop = Some(err.message);
            }
        }
    } else {
        crate::expiry_care::sync_venice_key_expiry(&runtime, None).await;
    }

    if let Some((addr, priv_key)) = venice_wallet {
        let sender = runtime.ensure_sender_client().await?;
        let identity = fresh_64_hex_identity();
        if let Ok(usdc) = sender.read_venice_base_balance(&addr).await {
            out.wallet_base_usdc_micro = Some(usdc);
        }
        match sender.read_venice_wallet_balance(&priv_key, &addr, &identity).await {
            Ok(wb) => {
                out.wallet_credit_usd = Some(wb.balance_usd);
                out.wallet_can_consume = Some(wb.can_consume);
            }
            Err(stop) => out.wallet_credit_stop = Some(stop.kind.title(use_tor).to_string()),
        }
        if let Ok(terms) = sender.venice_top_up_terms(&identity).await {
            out.top_up_least_micro_usd = Some(terms.least);
        }
    }
    Ok(out)
}

/// Reads on-chain Base Mainnet `VVV`, `sVVV`, and liquid `DIEM` balances for a
/// user-provided watch address via `cloak-sender` (`op: "venice_tokens"`).
/// Read-only; never signs transactions and stays strictly separate from Venice API credits.
#[tauri::command]
pub async fn get_venice_onchain_holdings(
    address: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceOnChainHoldingsDto, AppError> {
    let cfg = runtime.door_state.config();
    if cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Set Allowed connections to Cloud allowed to read on-chain Base holdings.".to_string(),
        ));
    }
    let use_tor = cfg.firewall_snapshot.token_tor;
    if use_tor && runtime.vm_sender().is_none() {
        return Err(AppError::Runtime(crate::START_CLOAK_WORDS.to_string()));
    }
    let clean = address.trim().to_string();
    let sender = runtime.ensure_sender_client().await?;
    let tokens = sender
        .read_venice_tokens(&clean)
        .await
        .map_err(|f| wallet_stop(f, "Base tokens", use_tor, false))?;
    Ok(VeniceOnChainHoldingsDto {
        address: clean,
        vvv_formatted: format_erc20_18(&tokens.vvv_wei),
        svvv_formatted: format_erc20_18(&tokens.svvv_wei),
        diem_formatted: format_erc20_18(&tokens.diem_wei),
        vvv_wei: tokens.vvv_wei,
        svvv_wei: tokens.svvv_wei,
        diem_wei: tokens.diem_wei,
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        via_tor: use_tor,
    })
}

#[tauri::command]
pub async fn top_up_venice_credit(
    amount_micro_usd: u64,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceTopUpOutcome, AppError> {
    let _in_flight = runtime.venice_top_up_gate.try_lock().map_err(|_| {
        AppError::Runtime("A Venice top-up is already in progress. Wait for it to finish.".to_string())
    })?;
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    if cfg.venice_uncertain_top_up.is_some() {
        return Err(AppError::Runtime(
            "An earlier Venice top-up has an uncertain status. Check your Base USDC and Venice credit balances and clear the alert before trying again."
                .to_string(),
        ));
    }
    let (addr, mut key) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Venice)
            .zip(guard.wallet_private_key_for_kind(WalletKind::Venice))
            .map(|(a, k)| (a.to_string(), k.to_string()))
            .ok_or_else(|| AppError::NotFound("Create a Venice wallet first.".to_string()))?
    };
    let sender = match runtime.ensure_sender_client().await {
        Ok(s) => s,
        Err(err) => {
            crate::wipe_secret_string(&mut key);
            return Err(err);
        }
    };
    // Persist the anti-double-charge guard BEFORE transmitting any signed top-up authorization
    // so an app crash or network drop cannot leave an unguarded retry window.
    let now_unix = Utc::now().timestamp().max(0) as u64;
    let guard_entry = cloak_core::VeniceTopUpGuard {
        address: addr.clone(),
        amount_micro_usd,
        started_at_unix: now_unix,
        expires_at_unix: now_unix.saturating_add(300),
    };
    let persisted = runtime.door_state.update_config(|c| {
        c.venice_uncertain_top_up = Some(guard_entry);
    });
    if let Err(err) = runtime.save_config_and_sync(&persisted) {
        let reverted = runtime.door_state.update_config(|c| {
            c.venice_uncertain_top_up = None;
        });
        let _ = runtime.save_config_and_sync(&reverted);
        crate::wipe_secret_string(&mut key);
        return Err(err);
    }
    let result = sender
        .add_venice_credit(&key, &addr, amount_micro_usd, &fresh_64_hex_identity())
        .await;
    crate::wipe_secret_string(&mut key);
    let outcome = VeniceTopUpOutcome::new(result, cfg.firewall_snapshot.token_tor);
    let is_uncertain = matches!(outcome, VeniceTopUpOutcome::Stopped { uncertain: true, .. });
    if !is_uncertain {
        let cleared = runtime.door_state.update_config(|c| {
            c.venice_uncertain_top_up = None;
        });
        let _ = runtime.save_config_and_sync(&cleared);
    }
    sync_tray_and_emit(&app, &runtime.snapshot());
    Ok(outcome)
}

#[tauri::command]
pub async fn clear_venice_uncertain_top_up(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated = runtime.door_state.update_config(|cfg| {
        cfg.venice_uncertain_top_up = None;
    });
    runtime.save_config_and_sync(&updated)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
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
    note_failure("payment", &failure);
    let words = match failure.code {
        // Cloak's own checks, already in plain words.
        "invalid_request_error" => return AppError::InvalidInput(failure.message),
        "insufficient_funds" => format!("Not enough funds. Add {asset} to the wallet, then try again."),
        "wallet_refused" => "The provider declined this wallet.".to_string(),
        "model_unavailable" => "This model can't be used now. Pick another in Chat.".to_string(),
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
    let _tempo_lock = runtime.tempo_gate.lock().await;
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let deposit = saved_boundless_deposit(&runtime)?;
    let mut key = wallet_key(&runtime, WalletKind::Tempo, "Create a Boundless wallet first.")?;
    let deposit_path = runtime.tempo_deposit_path();
    let res = runtime
        .ensure_sender_client()
        .await?
        .close_boundless_channel(&key, deposit, &model, move |kept| {
            storage::write_owner_only_atomically(&deposit_path, kept).map_err(|e| e.to_string())
        })
        .await
        .map_err(|f| wallet_stop(f, "USDC.e on Tempo", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    res
}

/// The network's own close of the saved Boundless deposit (`Wallet.withdraw`).
#[tauri::command]
pub async fn withdraw_boundless_channel(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BoundlessWithdrawReceipt, AppError> {
    let _tempo_lock = runtime.tempo_gate.lock().await;
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let deposit = saved_boundless_deposit(&runtime)?;
    let mut key = wallet_key(&runtime, WalletKind::Tempo, "Create a Boundless wallet first.")?;
    let res = runtime
        .ensure_sender_client()
        .await?
        .withdraw_boundless_channel(&key, deposit)
        .await
        .map_err(|f| wallet_stop(f, "USDC.e on Tempo", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    res
}

/// Sends Arc USDC (`ArcMode.transferUSDC`).
#[tauri::command]
pub async fn send_arc_usdc(
    to: String,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ArcTransferReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc])?;
    let mut key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    let res = runtime
        .ensure_sender_client()
        .await?
        .send_arc_usdc(&key, &to, amount_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    res
}

/// Deposits Arc USDC into Circle Gateway on Arc (`ArcMode.depositToGateway`).
#[tauri::command]
pub async fn circle_gateway_deposit(
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayDepositReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc])?;
    let mut key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    let res = runtime
        .ensure_sender_client()
        .await?
        .circle_gateway_deposit(&key, amount_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    res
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
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let depositor = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Arc)
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
            .to_string()
    };
    let estimate = runtime
        .ensure_sender_client()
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
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc, PaymentNetworkId::Base])?;
    {
        let journal = runtime.arc_bridge_journal.lock().map_err(|_| AppError::StateLock)?;
        if let Some(err) = journal.corruption_error() {
            return Err(AppError::Storage(err.to_string()));
        }
    }
    let mut key = wallet_key(&runtime, WalletKind::Arc, "Create an Arc wallet first.")?;
    let receipt = runtime
        .ensure_sender_client()
        .await?
        .circle_gateway_transfer(&key, &recipient, amount_micro_usd, max_fee_micro_usd)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    let receipt = receipt?;
    keep_gateway_bridge(&runtime, &recipient, amount_micro_usd, &receipt)?;
    Ok(receipt)
}

/// Reads where a Circle Gateway bridge has got to and keeps it
/// (`ArcMode.checkGatewayTransferStatus`).
#[tauri::command]
pub async fn circle_gateway_status(
    transfer_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleGatewayStatus, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let status = runtime
        .ensure_sender_client()
        .await?
        .circle_gateway_status(&transfer_id)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, false))?;
    keep_gateway_status(&runtime, &transfer_id, &status)?;
    Ok(status)
}

/// Keeps a Gateway bridge Circle gave a number, so its Check Status still
/// works after Cloak closes (`ArcMode.bridgeArcToBaseViaGateway`).
fn keep_gateway_bridge(
    runtime: &CloakRuntime,
    recipient: &str,
    amount_micro_usd: u64,
    receipt: &CircleGatewayTransferReceipt,
) -> Result<(), AppError> {
    let Some(transfer_id) = receipt.transfer_id.as_deref().filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    let status = if receipt.mint_tx_hash.is_some() { "completed" } else { "forwarding" };
    runtime
        .arc_bridge_journal
        .lock()
        .map_err(|_| AppError::StateLock)?
        .record_gateway_transfer(GatewayTransferRecord {
            transfer_id: transfer_id.to_string(),
            recipient: recipient.trim().to_string(),
            amount_micro_units: amount_micro_usd,
            fee_usdc: receipt.total_fee_usdc.clone(),
            status: status.to_string(),
            mint_tx_hash: receipt.mint_tx_hash.clone(),
            created_at: Utc::now(),
        })
        .map_err(|_| {
            AppError::Storage(
                "The bridge was sent, but Cloak couldn't save it in your history. Check free space."
                    .to_string(),
            )
        })
}

/// Keeps what Circle last said of a kept Gateway bridge.
fn keep_gateway_status(
    runtime: &CloakRuntime,
    transfer_id: &str,
    status: &CircleGatewayStatus,
) -> Result<(), AppError> {
    runtime
        .arc_bridge_journal
        .lock()
        .map_err(|_| AppError::StateLock)?
        .update_gateway_status(transfer_id.trim(), &status.status, status.mint_tx_hash.clone())
        .map(|_| ())
        .map_err(|_| {
            AppError::Storage(
                "Couldn't save this transfer's status. Check free space, then try again.".to_string(),
            )
        })
}

/// A kept CCTP V2 burn, and whether Circle's last answer lets it mint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CctpBurnDto {
    #[serde(flatten)]
    pub burn: PendingCctpBurn,
    pub ready: bool,
}

/// The Arc bridges Cloak keeps across restarts, newest first
/// (`ArcBridgeJournal.Snapshot`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArcBridgesDto {
    pub cctp_burns: Vec<CctpBurnDto>,
    pub gateway_transfers: Vec<GatewayTransferRecord>,
}

/// Where a kept burn has got to with Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CctpBurnCheckDto {
    pub status: String,
    pub ready: bool,
    pub already_minted: bool,
}

fn arc_bridges(runtime: &CloakRuntime) -> Result<ArcBridgesDto, AppError> {
    let journal = runtime.arc_bridge_journal.lock().map_err(|_| AppError::StateLock)?;
    let attestations = runtime.cctp_attestations.lock().map_err(|_| AppError::StateLock)?;
    let kept = journal.snapshot();
    Ok(ArcBridgesDto {
        cctp_burns: kept
            .pending_cctp_burns
            .iter()
            .map(|burn| CctpBurnDto {
                ready: attestations
                    .get(&burn.burn_tx_hash.to_ascii_lowercase())
                    .is_some_and(CircleCctpAttestation::is_ready),
                burn: burn.clone(),
            })
            .collect(),
        gateway_transfers: kept.recent_gateway_transfers.clone(),
    })
}

/// Lets a kept burn go, with Circle's attestation of it
/// (`ArcMode.removeActivePendingCCTPBurn`).
fn forget_cctp_burn(runtime: &CloakRuntime, burn_tx_hash: &str, failed: &str) -> Result<(), AppError> {
    runtime
        .cctp_attestations
        .lock()
        .map_err(|_| AppError::StateLock)?
        .remove(&burn_tx_hash.to_ascii_lowercase());
    runtime
        .arc_bridge_journal
        .lock()
        .map_err(|_| AppError::StateLock)?
        .remove_cctp_burn(burn_tx_hash)
        .map_err(|_| AppError::Storage(failed.to_string()))
}

/// The Arc bridges Cloak keeps, so each can be checked after a restart.
#[tauri::command]
pub async fn list_arc_bridges(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ArcBridgesDto, AppError> {
    ensure_wallet_terms(&runtime.door_state.config())?;
    arc_bridges(&runtime)
}

/// Burns Arc USDC for `recipient` on Base and keeps the burn, so it can be
/// minted even after Cloak closes (`ArcMode.bridgeArcToBaseViaCCTP`).
#[tauri::command]
pub async fn circle_cctp_burn(
    recipient: String,
    amount_micro_usd: u64,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleCctpBurnReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc, PaymentNetworkId::Base])?;
    {
        let journal = runtime.arc_bridge_journal.lock().map_err(|_| AppError::StateLock)?;
        if let Some(err) = journal.corruption_error() {
            return Err(AppError::Storage(err.to_string()));
        }
    }
    let (arc_address, mut key) = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Arc)
            .zip(guard.wallet_private_key_for_kind(WalletKind::Arc))
            .map(|(a, k)| (a.to_string(), k.to_string()))
            .ok_or_else(|| AppError::NotFound("Create an Arc wallet first.".to_string()))?
    };
    let helper = match runtime.ensure_sender_client().await {
        Ok(s) => s,
        Err(err) => {
            crate::wipe_secret_string(&mut key);
            return Err(err);
        }
    };
    let fast_fee_bps = helper
        .read_arc_balance(&arc_address)
        .await
        .ok()
        .and_then(|snap| snap.cctp_arc_to_base_fast_fee_bps);
    let receipt = helper
        .circle_cctp_burn(&key, &recipient, amount_micro_usd, fast_fee_bps)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    let receipt = receipt?;
    runtime
        .arc_bridge_journal
        .lock()
        .map_err(|_| AppError::StateLock)?
        .record_cctp_burn(PendingCctpBurn {
            burn_tx_hash: receipt.burn_tx_hash.clone(),
            recipient: receipt.recipient.clone(),
            amount_micro_units: amount_micro_usd,
            created_at: Utc::now(),
        })
        .map_err(|_| {
            AppError::Storage(format!(
                "The burn was sent, but Cloak couldn't save it. Check free space, then use Resume with {}.",
                receipt.burn_tx_hash
            ))
        })?;
    Ok(receipt)
}

/// Asks Circle whether a burn can mint. A burn Cloak does not keep yet, such
/// as one sent before Cloak was reinstalled, is kept first
/// (`ArcMode.recoverCCTPBurn`, `pollPendingCCTPAttestation`).
#[tauri::command]
pub async fn check_cctp_burn(
    burn_tx_hash: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CctpBurnCheckDto, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let hash = burn_tx_hash.trim();
    if !is_tx_hash(hash) {
        return Err(AppError::InvalidInput(
            "That transaction does not read. Check it, then try again.".to_string(),
        ));
    }
    let arc_address = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard
            .wallet_address_for_kind(WalletKind::Arc)
            .map(|address| address.to_string())
            .unwrap_or_default()
    };
    {
        let mut journal = runtime.arc_bridge_journal.lock().map_err(|_| AppError::StateLock)?;
        if let Some(err) = journal.corruption_error() {
            return Err(AppError::Storage(err.to_string()));
        }
        if journal.cctp_burn(hash).is_none() {
            journal
                .record_cctp_burn(PendingCctpBurn {
                    burn_tx_hash: hash.to_string(),
                    recipient: arc_address,
                    amount_micro_units: 0,
                    created_at: Utc::now(),
                })
                .map_err(|_| {
                    AppError::Storage("Couldn't save this burn. Check free space, then try again.".to_string())
                })?;
        }
    }
    let attestation = runtime
        .ensure_sender_client()
        .await?
        .circle_cctp_attestation(hash)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, false))?;
    if attestation.is_already_minted() {
        let _ = forget_cctp_burn(
            &runtime,
            hash,
            "This burn was already minted on Base, but Cloak couldn't take it off its list. Press Clear.",
        );
        return Ok(CctpBurnCheckDto {
            status: "already_minted".to_string(),
            ready: false,
            already_minted: true,
        });
    }
    let check = CctpBurnCheckDto {
        status: attestation.status.clone(),
        ready: attestation.is_ready(),
        already_minted: false,
    };
    runtime
        .cctp_attestations
        .lock()
        .map_err(|_| AppError::StateLock)?
        .insert(hash.to_ascii_lowercase(), attestation);
    Ok(check)
}

/// Resolves which local wallet pays native Base ETH gas for permissionless
/// `MessageTransmitterV2.receiveMessage` (`ArcMode.MintGasWallet`).
fn resolve_cctp_mint_gas_key(
    runtime: &CloakRuntime,
    gas_wallet: Option<&str>,
) -> Result<String, AppError> {
    let requested = gas_wallet.map(str::trim).filter(|s| !s.is_empty());
    match requested {
        Some("venice") | Some("veniceBase") => wallet_key(
            runtime,
            WalletKind::Venice,
            "Create a Venice Base wallet first, or pick another wallet for Base ETH gas.",
        ),
        Some("surplus") | Some("surplusBase") => wallet_key(
            runtime,
            WalletKind::Surplus,
            "Create a Surplus Base wallet first, or pick another wallet for Base ETH gas.",
        ),
        Some("arc") => wallet_key(
            runtime,
            WalletKind::Arc,
            "Create an Arc wallet first, or pick another wallet for Base ETH gas.",
        ),
        Some(other) => Err(AppError::InvalidInput(format!(
            "Unknown Base gas wallet '{other}'. Choose Venice Base, Surplus Base, or Arc."
        ))),
        None => wallet_key(runtime, WalletKind::Venice, "")
            .or_else(|_| wallet_key(runtime, WalletKind::Arc, ""))
            .or_else(|_| {
                wallet_key(
                    runtime,
                    WalletKind::Surplus,
                    "Create an Arc, Venice Base, or Surplus Base wallet with Base ETH for gas first.",
                )
            }),
    }
}

/// Mints a burn's USDC on Base with Circle's attestation, read at this press,
/// paying Base gas from the chosen Base ETH wallet, then lets the burn go
/// (`ArcMode.completePendingCCTPMint`). A burn Circle has not finished is
/// refused in plain words and stays on the list; a burn already minted on-chain
/// is cleared without broadcasting a reverting transaction.
#[tauri::command]
pub async fn circle_cctp_mint(
    burn_tx_hash: String,
    gas_wallet: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CircleCctpMintReceipt, AppError> {
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    ensure_spend_networks(&cfg, &[PaymentNetworkId::Base])?;
    let hash = burn_tx_hash.trim();
    let mut key = resolve_cctp_mint_gas_key(&runtime, gas_wallet.as_deref())?;
    let helper = match runtime.ensure_sender_client().await {
        Ok(s) => s,
        Err(err) => {
            crate::wipe_secret_string(&mut key);
            return Err(err);
        }
    };
    let attestation = match helper
        .circle_cctp_attestation(hash)
        .await
        .map_err(|f| wallet_stop(f, "USDC on Arc", cfg.firewall_snapshot.token_tor, false))
    {
        Ok(a) => a,
        Err(err) => {
            crate::wipe_secret_string(&mut key);
            return Err(err);
        }
    };
    if attestation.is_already_minted() {
        crate::wipe_secret_string(&mut key);
        let _ = forget_cctp_burn(
            &runtime,
            hash,
            "This burn was already minted on Base, but Cloak couldn't take it off its list. Press Clear.",
        );
        return Ok(CircleCctpMintReceipt {
            mint_tx_hash: String::new(),
            destination_domain: 6,
            already_minted: Some(true),
        });
    }
    runtime
        .cctp_attestations
        .lock()
        .map_err(|_| AppError::StateLock)?
        .insert(hash.to_ascii_lowercase(), attestation.clone());
    let receipt = helper
        .circle_cctp_mint(&key, &attestation)
        .await
        .map_err(|f| wallet_stop(f, "ETH on Base", cfg.firewall_snapshot.token_tor, true));
    crate::wipe_secret_string(&mut key);
    let receipt = receipt?;
    forget_cctp_burn(
        &runtime,
        hash,
        "The mint was sent, but Cloak couldn't take the burn off its list. Check free space, then press Clear.",
    )?;
    Ok(receipt)
}

/// Takes a kept burn off the list without minting it (`ArcMode.dismissPendingCCTPBurn`).
#[tauri::command]
pub async fn clear_cctp_burn(
    burn_tx_hash: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    ensure_wallet_terms(&runtime.door_state.config())?;
    forget_cctp_burn(
        &runtime,
        burn_tx_hash.trim(),
        "Couldn't clear this burn. Check free space, then try again.",
    )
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
    fn venice_and_boundless_wallets_need_cloak_running_only_when_tor_routing_is_on() {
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
    fn arc_bridges_are_still_listed_for_check_status_after_cloak_reopens() {
        let tmp = crate::TempDirGuard::new("arc-bridges");
        let open = || CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let dest = "0x2222222222222222222222222222222222222222";
        let burn = format!("0x{}", "ab".repeat(32));
        let mint = format!("0x{}", "cd".repeat(32));
        let sent = |transfer_id: Option<&str>| CircleGatewayTransferReceipt {
            transfer_id: transfer_id.map(str::to_string),
            attestation: None,
            operator_signature: None,
            total_fee_usdc: Some("0.02".to_string()),
            mint_tx_hash: None,
            source_domain: 26,
            destination_domain: 6,
            amount: "5000000".to_string(),
        };
        {
            let rt = open();
            keep_gateway_bridge(&rt, &format!(" {dest} "), 5_000_000, &sent(Some("tr_1"))).unwrap();
            // Without Circle's number there is nothing to check later, so nothing is kept.
            keep_gateway_bridge(&rt, dest, 1_000_000, &sent(None)).unwrap();
            rt.arc_bridge_journal
                .lock()
                .unwrap()
                .record_cctp_burn(PendingCctpBurn {
                    burn_tx_hash: burn.clone(),
                    recipient: dest.to_string(),
                    amount_micro_units: 2_000_000,
                    created_at: Utc::now(),
                })
                .unwrap();
            rt.cctp_attestations.lock().unwrap().insert(
                burn.clone(),
                CircleCctpAttestation {
                    status: "complete".to_string(),
                    message: Some("0x0102".to_string()),
                    attestation: Some("0x0304".to_string()),
                    already_minted: None,
                },
            );
            assert!(arc_bridges(&rt).unwrap().cctp_burns[0].ready);
        }

        let rt = open();
        let kept = arc_bridges(&rt).unwrap();
        let bridge = &kept.gateway_transfers[..];
        assert_eq!(bridge.len(), 1);
        assert_eq!(
            (bridge[0].transfer_id.as_str(), bridge[0].recipient.as_str(), bridge[0].amount_micro_units),
            ("tr_1", dest, 5_000_000)
        );
        assert_eq!((bridge[0].status.as_str(), bridge[0].fee_usdc.as_deref()), ("forwarding", Some("0.02")));
        // Circle's attestation is not kept, so a reopened burn asks for Check Status again, as on the Mac.
        assert_eq!(kept.cctp_burns.len(), 1);
        assert_eq!(kept.cctp_burns[0].burn.amount_micro_units, 2_000_000);
        assert!(!kept.cctp_burns[0].ready);

        let checked = CircleGatewayStatus {
            transfer_id: "tr_1".to_string(),
            status: "completed".to_string(),
            mint_tx_hash: Some(mint.clone()),
            has_attestation: true,
        };
        keep_gateway_status(&rt, " tr_1 ", &checked).unwrap();
        forget_cctp_burn(&rt, &burn.to_ascii_uppercase().replacen("0X", "0x", 1), "failed").unwrap();
        drop(rt);

        let kept = arc_bridges(&open()).unwrap();
        assert_eq!(kept.gateway_transfers[0].status, "completed");
        assert_eq!(kept.gateway_transfers[0].mint_tx_hash.as_deref(), Some(mint.as_str()));
        assert!(kept.cctp_burns.is_empty());
    }

    #[test]
    fn only_a_verified_windows_hello_answer_shows_a_key() {
        assert!(matches!(hello_answer(0), Ok(true)));
        assert!(matches!(hello_answer(6), Ok(false)));
        for refused in [1, 2, 3, 4, 5, 7, -1] {
            assert!(matches!(hello_answer(refused), Err(AppError::Vault(_))));
        }
    }

    #[test]
    fn a_top_up_is_uncertain_only_when_it_may_have_reached_venice() {
        let stop = |kind, sent| {
            VeniceTopUpOutcome::new(
                Err(VeniceStop {
                    kind,
                    sent,
                    detail: String::new(),
                }),
                true,
            )
        };
        let uncertain = |outcome| matches!(outcome, VeniceTopUpOutcome::Stopped { uncertain, .. } if uncertain);
        assert!(uncertain(stop(VeniceStopKind::Failed, true)));
        assert!(uncertain(stop(VeniceStopKind::Unreachable, true)));
        assert!(!uncertain(stop(VeniceStopKind::PaymentRefused, true)));
        assert!(!uncertain(stop(VeniceStopKind::Unreachable, false)));
        assert!(!uncertain(stop(VeniceStopKind::BelowLeast, false)));
        assert_eq!(
            VeniceTopUpOutcome::new(Ok(VeniceTopUp { credited: 5.0, balance: 7.5 }), true),
            VeniceTopUpOutcome::Added { credited: 5.0, balance: 7.5 }
        );
    }

    #[test]
    fn linux_polkit_pkcheck_answers_map_authorized_cancel_and_errors() {
        assert_eq!(POLKIT_ACTION_REVEAL_KEY, "sh.regents.cloak.reveal-key");
        assert!(matches!(classify_pkcheck_result(Some(0), ""), Ok(true)));
        assert!(matches!(
            classify_pkcheck_result(Some(1), "Error checking for authorization: dismissed"),
            Ok(false)
        ));
        assert!(matches!(
            classify_pkcheck_result(Some(2), "Authentication dialog was cancelled by user"),
            Ok(false)
        ));
        assert!(matches!(
            classify_pkcheck_result(Some(1), "Not authorized. No authentication agent found."),
            Err(AppError::Vault(_))
        ));
        assert!(is_unregistered_polkit_action(
            "Action sh.regents.cloak.reveal-key is not registered"
        ));
        assert!(!is_unregistered_polkit_action("dismissed"));

        let stat_sample = "4242 (regents (cloak)) S 1 4242 4242 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 4 0 987654 123456 10";
        assert_eq!(parse_proc_stat_start_time(stat_sample), Some("987654"));
    }

    #[test]
    fn formats_18_decimal_erc20_wei_without_float_loss() {
        assert_eq!(format_erc20_18("0"), "0");
        assert_eq!(format_erc20_18(""), "0");
        assert_eq!(format_erc20_18("1000000000000000000"), "1");
        assert_eq!(format_erc20_18("1250000000000000000"), "1.25");
        assert_eq!(format_erc20_18("1234567890000000000000"), "1234.5678");
        assert_eq!(format_erc20_18("50000000000000"), "<0.0001");
        assert_eq!(format_erc20_18("100000000000000"), "0.0001");
    }

    #[test]
    fn rows_77_to_82_and_132_enforce_all_runtime_funds_invariants() {
        let tmp = crate::TempDirGuard::new("funds-invariants");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        // Rows 78 & 79 (zkAPI): allowed under AnonCloud and PrivateCloud once terms accepted, blocked under LocalOnly.
        let mut cfg = signed_cloud();
        assert!(ensure_zkapi_wallet(&cfg).is_ok());
        cfg.set_security_profile(SecurityProfile::AnonCloud);
        assert!(ensure_zkapi_wallet(&cfg).is_ok());
        cfg.set_security_profile(SecurityProfile::LocalOnly);
        assert!(matches!(
            ensure_zkapi_wallet(&cfg),
            Err(AppError::SecurityProfileBlocked(_))
        ));

        // Row 80 (Boundless): close/withdraw strictly reads saved tempo-deposit.json and forgets only when unchanged.
        assert!(rt.load_tempo_deposit().is_none());
        let saved = serde_json::json!({
            "channelId": "0x1111111111111111111111111111111111111111111111111111111111111111",
            "depositMicros": 5_000_000u64,
        });
        let deposit_path = rt.tempo_deposit_path();
        storage::write_owner_only_atomically(
            &deposit_path,
            serde_json::to_vec(&saved).unwrap().as_slice(),
        )
        .unwrap();
        assert_eq!(rt.load_tempo_deposit(), Some(saved.clone()));
        // A different deposit object does NOT forget the saved one.
        rt.forget_tempo_deposit_if_unchanged(&serde_json::json!({ "channelId": "0x2222" }));
        assert_eq!(rt.load_tempo_deposit(), Some(saved.clone()));
        // Matching deposit object cleanly forgets it (writes JSON null).
        rt.forget_tempo_deposit_if_unchanged(&saved);
        assert!(rt.load_tempo_deposit().is_none());

        // Row 81 (Arc Gateway): fee cap follows Mac's 1.5x rule clamped within $0.25..=$50.00.
        assert_eq!(recommended_gateway_max_fee(10_000), 250_000);
        assert_eq!(recommended_gateway_max_fee(1_000_000), 1_500_000);
        assert_eq!(recommended_gateway_max_fee(40_000_000), 50_000_000);

        // Row 81, 82, 132 (Arc Send, Gateway, CCTP V2): tx hash validation & spend network guardrails.
        assert!(is_tx_hash(&format!("0x{}", "a1".repeat(32))));
        assert!(!is_tx_hash("0x1234"));
        let mut net_cfg = signed_cloud();
        net_cfg.spend_policy.enabled = true;
        net_cfg.spend_policy.allowed_networks = [PaymentNetworkId::Base].into_iter().collect();
        // Arc send blocked when Arc network is unchecked; Base-only mint allowed.
        assert!(ensure_spend_networks(&net_cfg, &[PaymentNetworkId::Arc]).is_err());
        assert!(ensure_spend_networks(&net_cfg, &[PaymentNetworkId::Base]).is_ok());
        assert!(
            ensure_spend_networks(&net_cfg, &[PaymentNetworkId::Arc, PaymentNetworkId::Base])
                .is_err()
        );

        // CCTP V2 Base mint gas wallet selection honors explicit wallet choice, rejects unknown values,
        // and falls back cleanly (Venice -> Arc -> Surplus) when omitted.
        assert!(matches!(
            resolve_cctp_mint_gas_key(&rt, Some("bogus")),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            resolve_cctp_mint_gas_key(&rt, None),
            Err(AppError::NotFound(_))
        ));
        {
            let mut creds = rt.credentials.lock().unwrap();
            creds.create_wallet(WalletKind::Arc, "Arc").unwrap();
            creds.create_wallet(WalletKind::Venice, "Venice").unwrap();
            creds.create_wallet(WalletKind::Surplus, "Surplus").unwrap();
        }
        let arc_key = wallet_key(&rt, WalletKind::Arc, "").unwrap();
        let venice_key = wallet_key(&rt, WalletKind::Venice, "").unwrap();
        let surplus_key = wallet_key(&rt, WalletKind::Surplus, "").unwrap();
        assert_eq!(resolve_cctp_mint_gas_key(&rt, None).unwrap(), venice_key);
        assert_eq!(resolve_cctp_mint_gas_key(&rt, Some("venice")).unwrap(), venice_key);
        assert_eq!(resolve_cctp_mint_gas_key(&rt, Some("surplus")).unwrap(), surplus_key);
        assert_eq!(resolve_cctp_mint_gas_key(&rt, Some("arc")).unwrap(), arc_key);
    }
}
