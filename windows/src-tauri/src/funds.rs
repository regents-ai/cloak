//! Windows Funds IPC commands.
//! Every wallet-reading or value-moving command fails closed until local wallet terms
//! are accepted and `SecurityProfile` + `SpendPolicy` allow the operation.

use std::sync::Arc;
use chrono::{SecondsFormat, Utc};
use cloak_core::{CloakConfig, DoorRoute, GatewayTransferRecord, PaymentNetworkId, PendingCctpBurn, SecurityProfile, WalletKind};
use cloak_door::{
    ArcTransferReceipt, BoundlessWithdrawReceipt, CircleCctpAttestation, CircleCctpBurnReceipt, CircleCctpMintReceipt,
    CircleGatewayDepositReceipt, CircleGatewayEstimate, CircleGatewayStatus, CircleGatewayTransferReceipt, DoorFailure,
    PayPress, PayQuote, PayRoute, SenderSidecarClient, VeniceClient, VeniceModelRateLimit, VeniceStop, VeniceStopKind,
    VeniceTopUp, WithdrawalFeeEstimate, ZkApiClient, ZkApiState, ZkApiWallet, fresh_64_hex_identity, is_tx_hash,
    press_stop_words, quote_went_stale, read_stop_words, recommended_gateway_max_fee,
};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;
use zeroize::Zeroizing;
use crate::{AppError, CloakRuntime, lock_state, note_failure, storage, sync_tray_and_emit};

camel_struct!(pub struct RevealedPrivateKeyDto { pub wallet_id: Uuid, pub address: String, pub private_key_hex: String });
camel_struct!(@ser_eq pub struct ZkApiWalletStatusDto { pub wallet: ZkApiWallet, pub state: ZkApiState, pub stop: Option<String> });
camel_struct!(@ser_eq pub struct GatewayBridgeQuote { #[serde(flatten)] pub estimate: CircleGatewayEstimate, pub max_fee_micros: u64 });
camel_struct!(@ser_eq pub struct CctpBurnDto { #[serde(flatten)] pub burn: PendingCctpBurn, pub ready: bool });
camel_struct!(@ser_eq pub struct ArcBridgesDto { pub cctp_burns: Vec<CctpBurnDto>, pub gateway_transfers: Vec<GatewayTransferRecord> });
camel_struct!(@ser_eq pub struct CctpBurnCheckDto { pub status: String, pub ready: bool, pub already_minted: bool });
camel_struct!(@f #[derive(Default)] pub struct VeniceCreditBalanceDto {
    pub api_key_usd: Option<f64>, pub api_key_diem: Option<f64>, pub api_key_bundled_credits: Option<f64>, pub api_key_can_spend: Option<bool>,
    pub api_key_next_epoch_begins: Option<String>, pub api_key_expiration: Option<String>, pub api_key_rate_limits: Vec<VeniceModelRateLimit>,
    pub api_key_checked_at: Option<String>, pub api_key_stop: Option<String>, pub wallet_credit_usd: Option<f64>, pub wallet_can_consume: Option<bool>,
    pub wallet_credit_stop: Option<String>, pub wallet_base_usdc_micro: Option<u64>, pub top_up_least_micro_usd: Option<u64>, pub via_tor: bool,
});
camel_struct!(pub struct VeniceOnChainHoldingsDto {
    pub address: String, pub vvv_wei: String, pub svvv_wei: String, pub diem_wei: String,
    pub vvv_formatted: String, pub svvv_formatted: String, pub diem_formatted: String, pub checked_at: String, pub via_tor: bool,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(tag = "outcome", rename_all = "camelCase")]
pub enum ZkApiApproveOutcome { Sent { transaction: Option<String> }, Stopped { message: String, stale: bool } }
#[derive(Debug, Clone, PartialEq, Serialize)] #[serde(tag = "outcome", rename_all = "camelCase")]
pub enum VeniceTopUpOutcome { Added { credited: f64, balance: f64 }, Stopped { message: String, uncertain: bool } }

impl VeniceTopUpOutcome {
    fn new(result: Result<VeniceTopUp, VeniceStop>, via_tor: bool) -> Self {
        match result {
            Ok(VeniceTopUp { credited, balance }) => Self::Added { credited, balance },
            Err(stop) if stop.sent && stop.kind != VeniceStopKind::PaymentRefused => Self::Stopped { message: "The top-up was sent and may still settle on Base. Check balances before trying again.".into(), uncertain: true },
            Err(stop) => Self::Stopped { message: format!("{}: {}", stop.kind.title(via_tor), stop.kind.words(via_tor)), uncertain: false },
        }
    }
}

pub(crate) fn format_erc20_18(wei: &str) -> String {
    let t = wei.trim().trim_start_matches('0');
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit()) { return "0".into(); }
    let (whole, frac) = if t.len() <= 18 { ("0", format!("{}{t}", "0".repeat(18 - t.len()))) } else { let s = t.len() - 18; (&t[..s], t[s..].into()) };
    match frac[..4].trim_end_matches('0') { "" if whole == "0" => "<0.0001".into(), "" => whole.into(), f => format!("{whole}.{f}") }
}

pub fn ensure_wallet_terms(cfg: &CloakConfig) -> Result<(), AppError> {
    if !cfg.wallet_terms_accepted() { return Err(AppError::InvalidInput("Accept the wallet terms in Private Cloud first.".into())); }
    Ok(())
}
fn ensure_private_cloud(cfg: &CloakConfig, msg: &str) -> Result<(), AppError> {
    if cfg.security_profile() != SecurityProfile::PrivateCloud { return Err(AppError::SecurityProfileBlocked(msg.into())); }
    Ok(())
}
fn ensure_cloud_wallet(cfg: &CloakConfig) -> Result<(), AppError> { ensure_wallet_terms(cfg)?; ensure_private_cloud(cfg, "Set Allowed connections to Cloud allowed to use this wallet.") }
pub(crate) fn ensure_token_wallet(cfg: &CloakConfig, cloak_running: bool) -> Result<(), AppError> {
    ensure_cloud_wallet(cfg)?;
    if cfg.firewall_snapshot.token_tor && !cloak_running { return Err(AppError::Runtime(crate::START_CLOAK_WORDS.into())); }
    Ok(())
}
fn ensure_cloud_tor_ready(cfg: &CloakConfig, rt: &CloakRuntime, msg: &str) -> Result<bool, AppError> {
    ensure_private_cloud(cfg, msg)?;
    let use_tor = cfg.firewall_snapshot.token_tor;
    if use_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime(crate::START_CLOAK_WORDS.into())); }
    Ok(use_tor)
}
fn ensure_spend_networks(cfg: &CloakConfig, required: &[PaymentNetworkId]) -> Result<(), AppError> {
    if cfg.spend_policy.enabled && let Some(n) = required.iter().find(|n| !cfg.spend_policy.allowed_networks.contains(n)) {
        return Err(AppError::InvalidInput(format!("{} is turned off in Allowed networks under Apps & Firewall. Turn it on there to continue.", n.name())));
    }
    Ok(())
}

#[cfg(any(windows, test))] const HELLO_FAILED: &str = "Windows Hello couldn't confirm it's you, so the key stays hidden. Try again.";
#[cfg(any(windows, test))]
fn hello_answer(code: i32) -> Result<bool, AppError> {
    Err(AppError::Vault(match code {
        0 => return Ok(true), 6 => return Ok(false),
        1 | 2 => "Windows Hello isn't set up on this PC. Add a PIN, fingerprint or face in Windows Settings under Accounts, then try again.",
        3 => "Windows Hello is turned off on this PC by its administrator, so the key can't be shown.",
        4 => "Windows Hello is busy. Try again in a moment.",
        5 => "Windows Hello couldn't confirm it's you after several tries. Try again later.",
        _ => HELLO_FAILED,
    }.into()))
}
#[cfg(windows)]
pub(crate) async fn confirm_owner_for(app: &AppHandle, prompt: &str) -> Result<bool, AppError> {
    use tauri::Manager;
    let failed = || AppError::Vault(HELLO_FAILED.into());
    let (hwnd, prompt_owned) = (app.get_webview_window("main").ok_or_else(failed)?.hwnd().map_err(|_| failed())?.0 as isize, prompt.to_string());
    let code = tauri::async_runtime::spawn_blocking(move || -> windows::core::Result<i32> {
        use windows::{Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier}, Win32::{Foundation::HWND, System::WinRT::IUserConsentVerifierInterop}, core::{HSTRING, factory}};
        let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        // SAFETY: `hwnd` is the live handle of Cloak's main window, which owns the prompt.
        let answer: windows_future::IAsyncOperation<UserConsentVerificationResult> = unsafe { interop.RequestVerificationForWindowAsync(HWND(hwnd as *mut core::ffi::c_void), &HSTRING::from(prompt_owned)) }?;
        Ok(answer.get()?.0)
    }).await.map_err(|_| failed())?.map_err(|_| failed())?;
    hello_answer(code)
}
#[cfg(any(target_os = "linux", test))]
fn polkit_action_for_prompt(prompt: &str) -> (&'static str, &'static str) {
    let l = prompt.to_ascii_lowercase();
    if l.contains("private key") || l.contains("recovery phrase") { ("sh.regents.cloak.reveal-key", "the secret stays hidden") }
    else if l.contains("export") || l.contains("backup") { ("sh.regents.cloak.export-vault", "the backup was not exported") }
    else if l.contains("unlock") { ("sh.regents.cloak.unlock-wallet", "the wallet stays locked") }
    else if l.contains("secret") || l.contains("ssh key") || l.contains("log into") { ("sh.regents.cloak.secrets-broker", "the request was denied") }
    else { ("sh.regents.cloak.authorize-tx", "the transaction was not sent") }
}
#[cfg(any(target_os = "linux", test))] fn parse_proc_stat_start_time(stat_line: &str) -> Option<&str> { stat_line.rsplit_once(')')?.1.split_whitespace().nth(19) }
#[cfg(any(target_os = "linux", test))] fn is_unregistered_polkit_action(stderr: &str) -> bool { let l = stderr.to_ascii_lowercase(); l.contains("not registered") || l.contains("unknown action") }
#[cfg(any(target_os = "linux", test))]
fn classify_pkcheck_result(code: Option<i32>, stderr: &str, action_id: &str, consequence: &str) -> Result<bool, AppError> {
    if code == Some(0) { return Ok(true); }
    let l = stderr.to_ascii_lowercase();
    if ["dismissed", "canceled", "cancelled"].iter().any(|k| l.contains(k)) { return Ok(false); }
    if is_unregistered_polkit_action(stderr) { return Err(AppError::Vault(format!("Cloak's Polkit policy ({action_id}) is not installed on this Linux system (common in standalone AppImages), so {consequence}. Install the .deb/.rpm package or copy sh.regents.cloak.policy into /usr/share/polkit-1/actions/."))); }
    Err(AppError::Vault(if l.contains("no authentication agent") || l.contains("not authorized") { format!("Your Linux desktop couldn't show an authentication prompt, so {consequence}. Make sure a Polkit authentication agent is running and try again.") } else { format!("Linux couldn't confirm it's you, so {consequence}. Try again.") }))
}
#[cfg(target_os = "linux")]
pub(crate) async fn confirm_owner_for(_app: &AppHandle, prompt: &str) -> Result<bool, AppError> {
    let (action_id, consequence) = polkit_action_for_prompt(prompt);
    let pid = std::process::id();
    let subject = std::fs::read_to_string("/proc/self/stat").ok().and_then(|l| parse_proc_stat_start_time(&l).map(|st| format!("{pid},{st}"))).unwrap_or_else(|| pid.to_string());
    let run_pk = |aid: &str| {
        let mut cmd = tokio::process::Command::new("pkcheck");
        cmd.args(["--action-id", aid, "--process", &subject, "--allow-user-interaction"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        crate::platform_io::configure_hidden_tokio(&mut cmd);
        cmd
    };
    let map_spawn = |e: std::io::Error| AppError::Vault(if e.kind() == std::io::ErrorKind::NotFound {
        format!("Linux Polkit (pkcheck) isn't installed on this PC, so {consequence}. Install polkitd and try again.")
    } else { format!("Linux couldn't start the authentication prompt, so {consequence}. Try again.") });
    let out = run_pk(action_id).output().await.map_err(map_spawn)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if action_id == "sh.regents.cloak.secrets-broker" && is_unregistered_polkit_action(&stderr) {
        let fb = run_pk("sh.regents.cloak.authorize-tx").output().await.map_err(map_spawn)?;
        return classify_pkcheck_result(fb.status.code(), &String::from_utf8_lossy(&fb.stderr), "sh.regents.cloak.authorize-tx", consequence);
    }
    classify_pkcheck_result(out.status.code(), &stderr, action_id, consequence)
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) async fn confirm_owner_for(_app: &AppHandle, _prompt: &str) -> Result<bool, AppError> { Err(AppError::Vault("This sensitive wallet action requires OS owner re-authentication.".into())) }

#[tauri::command]
pub async fn reveal_wallet_private_key(wallet_id: Uuid, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Option<RevealedPrivateKeyDto>, AppError> {
    ensure_wallet_terms(&runtime.door_state.config())?;
    if !confirm_owner_for(&app, "Confirm it's you to show this wallet's private key.").await? { return Ok(None); }
    let guard = lock_state(&runtime.credentials)?;
    let (address, key_hex) = guard.wallet_private_key_by_id(wallet_id).ok_or_else(|| AppError::NotFound("Wallet not found.".into()))?;
    let t = key_hex.trim();
    let private_key_hex = if t.starts_with("0x") || t.starts_with("0X") { t.to_ascii_lowercase() } else { format!("0x{}", t.to_ascii_lowercase()) };
    Ok(Some(RevealedPrivateKeyDto { wallet_id, address: address.into(), private_key_hex }))
}

pub(crate) fn ensure_zkapi_wallet(cfg: &CloakConfig) -> Result<(), AppError> {
    ensure_wallet_terms(cfg)?;
    if !cfg.security_profile().allows_route(DoorRoute::Zkapi) { return Err(AppError::SecurityProfileBlocked("Set Allowed connections to Cloud allowed or zkAPI only to use this wallet.".into())); }
    Ok(())
}
pub(crate) fn zkapi_client(runtime: &CloakRuntime) -> Result<Arc<ZkApiClient>, AppError> {
    ensure_zkapi_wallet(&runtime.door_state.config())?;
    if !cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current()) {
        return Err(AppError::Runtime("zkAPI Anon Inference is not yet available on this platform (requires sealed payment disk support).".into()));
    }
    runtime.current_zkapi_client().ok_or_else(|| AppError::Runtime("Start Tor and the Sealed VM first.".into()))
}
pub(crate) fn keep_deposit_expiry(runtime: &CloakRuntime, wallet: &ZkApiWallet) -> Result<(), AppError> {
    let expiry = match wallet.state() { ZkApiState::Taken => None, _ => wallet.view.wallet.note.as_ref().map(|n| n.expiry_ts) };
    if runtime.door_state.config().deposit_expires == expiry { return Ok(()); }
    runtime.save_config_and_sync(&runtime.door_state.update_config(|cfg| cfg.deposit_expires = expiry))?;
    runtime.expiry_nudge.notify_one();
    Ok(())
}
fn press_stop(press: PayPress, f: DoorFailure) -> AppError { note_failure("zkapi", &f); AppError::Runtime(press_stop_words(press, &f)) }
fn read_stop(f: DoorFailure) -> String { note_failure("zkapi", &f); read_stop_words(&f) }
fn wallet_missing(kind: WalletKind) -> AppError {
    AppError::NotFound(match kind { WalletKind::Arc => "Create an Arc wallet first.", WalletKind::Tempo => "Create a Boundless wallet first.", WalletKind::Venice => "Create a Venice wallet first.", WalletKind::Surplus => "Create a Surplus wallet first.", WalletKind::OpenGradient => "Create an OpenGradient Base wallet first.", WalletKind::Taskmarket => "Create a dedicated Taskmarket wallet first." }.into())
}
fn wallet_key(runtime: &CloakRuntime, kind: WalletKind) -> Result<Zeroizing<String>, AppError> {
    lock_state(&runtime.credentials)?.wallet_private_key_for_kind(kind).map(|k| Zeroizing::new(k.into())).ok_or_else(|| wallet_missing(kind))
}
fn wallet_addr_and_key(runtime: &CloakRuntime, kind: WalletKind) -> Result<(String, Zeroizing<String>), AppError> {
    let g = lock_state(&runtime.credentials)?;
    g.wallet_address_for_kind(kind).zip(g.wallet_private_key_for_kind(kind)).map(|(a, k)| (a.into(), Zeroizing::new(k.into()))).ok_or_else(|| wallet_missing(kind))
}
fn ensure_arc_journal_healthy(runtime: &CloakRuntime) -> Result<(), AppError> {
    if let Some(err) = lock_state(&runtime.arc_bridge_journal)?.corruption_error() { return Err(AppError::Storage(err.into())); }
    Ok(())
}
fn wallet_stop(failure: DoorFailure, asset: &str, via_tor: bool, moves_money: bool) -> AppError {
    note_failure("payment", &failure);
    let words = match failure.code {
        "invalid_request_error" => return AppError::InvalidInput(failure.message),
        "insufficient_funds" => format!("Not enough funds. Add {asset} to the wallet, then try again."),
        "wallet_refused" => "The provider declined this wallet.".into(),
        "model_unavailable" => "This model can't be used now. Pick another in Chat.".into(),
        "tor_down" if via_tor => "Tor couldn't reach the network (slow or dropped Tor circuit). Try again for a fresh Tor exit.".into(),
        "tor_down" => "Couldn't reach the network. Check your internet connection and try again.".into(),
        "tor_exit_blocked" if via_tor => "The provider's firewall blocked this Tor exit node. Try again to switch to a fresh Tor circuit.".into(),
        "tor_exit_blocked" => "The provider's firewall turned the request away. Try again in a moment.".into(),
        _ if moves_money => "No complete answer came back. It may still go through, so check balances before trying again.".into(),
        _ => "No complete answer came back. Try again.".into(),
    };
    AppError::Runtime(words)
}
fn saved_boundless_deposit(rt: &CloakRuntime) -> Result<Value, AppError> { rt.load_tempo_deposit().ok_or_else(|| AppError::NotFound("There is no open deposit, so there is nothing to refund.".into())) }
async fn token_wallet_sender(rt: &CloakRuntime, networks: &[PaymentNetworkId]) -> Result<(bool, Arc<SenderSidecarClient>), AppError> {
    let cfg = rt.door_state.config();
    ensure_token_wallet(&cfg, rt.vm_sender().is_some())?;
    if !networks.is_empty() { ensure_spend_networks(&cfg, networks)?; }
    Ok((cfg.firewall_snapshot.token_tor, rt.ensure_sender_client().await?))
}
async fn wallet_sender_key(rt: &CloakRuntime, networks: &[PaymentNetworkId], kind: WalletKind) -> Result<(bool, Arc<SenderSidecarClient>, Zeroizing<String>), AppError> {
    let (tor, sender) = token_wallet_sender(rt, networks).await?;
    Ok((tor, sender, wallet_key(rt, kind)?))
}

macro_rules! funds_cmds {
    (zkapi_quote $($n:ident ($($a:ident : $t:ty),*) -> $r:ty, |$c:ident| $b:expr;)*) => {
        $( tauri_rt_cmd!(pub $n($($a: $t),*) -> $r, |rt| { let $c = zkapi_client(rt)?; $b.map_err(|f| press_stop(PayPress::Quote, f)) }); )*
    };
    ($($n:ident ($($a:ident : $t:ty),*) -> $r:ty, |$rt:ident| $b:expr;)*) => {
        $( tauri_rt_cmd!(pub $n($($a: $t),*) -> $r, |$rt| $b); )*
    };
}
funds_cmds! { zkapi_quote
    quote_zkapi_deposit(micro_usd: u64) -> PayQuote, |c| c.quote_funding(micro_usd).await;
    estimate_zkapi_withdrawal_fee() -> WithdrawalFeeEstimate, |c| c.estimate_withdrawal_fee().await;
    quote_zkapi_withdrawal() -> PayQuote, |c| { let w = c.read_wallet().await.map_err(|f| press_stop(PayPress::Quote, f))?; c.quote_withdrawal(&w).await };
    quote_zkapi_send_eth(destination: String, amount_wei: String) -> PayQuote, |c| c.quote_return(&destination, &amount_wei).await;
}

#[tauri::command]
pub async fn top_up_venice_credit(amount_micro_usd: u64, before_usdc_micro_usd: Option<u64>, before_credit_micro_usd: Option<u64>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<VeniceTopUpOutcome, AppError> {
    let _in_flight = runtime.venice_top_up_gate.try_lock().map_err(|_| AppError::Runtime("A Venice top-up is already in progress. Wait for it to finish.".into()))?;
    let cfg = runtime.door_state.config();
    ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
    let now = Utc::now().timestamp().max(0) as u64;
    if let Some(g) = &cfg.venice_uncertain_top_up {
        if now < g.expires_at_unix { return Err(AppError::Runtime("An earlier Venice top-up has an uncertain status. Check your Base USDC and Venice credit balances and clear the alert before trying again.".into())); }
        let _ = runtime.save_config_and_sync(&runtime.door_state.update_config(|c| c.venice_uncertain_top_up = None));
    }
    let ((addr, key), sender) = (wallet_addr_and_key(&runtime, WalletKind::Venice)?, runtime.ensure_sender_client().await?);
    let set_guard = |g: Option<cloak_core::VeniceTopUpGuard>| runtime.save_config_and_sync(&runtime.door_state.update_config(|c| c.venice_uncertain_top_up = g));
    let mut persisted_guard = false;
    let result = sender.add_venice_credit_with_guard(&key, &addr, amount_micro_usd, &fresh_64_hex_identity(), before_usdc_micro_usd, before_credit_micro_usd, |guard| {
        persisted_guard = true;
        set_guard(Some(guard)).map_err(|e| e.to_string())
    }).await;
    drop(key);
    let outcome = VeniceTopUpOutcome::new(result, cfg.firewall_snapshot.token_tor);
    if persisted_guard && !matches!(outcome, VeniceTopUpOutcome::Stopped { uncertain: true, .. })
        && let Err(e) = set_guard(None)
    {
        crate::session_log::note("venice", format!("failed clearing Venice top-up guard: {e}"));
        if !matches!(outcome, VeniceTopUpOutcome::Added { .. }) { sync_tray_and_emit(&app, &runtime.snapshot()); return Err(e); }
    }
    sync_tray_and_emit(&app, &runtime.snapshot());
    Ok(outcome)
}

fn keep_gateway_bridge(rt: &CloakRuntime, recipient: &str, amount_micro_usd: u64, r: &CircleGatewayTransferReceipt) -> Result<(), AppError> {
    let Some(transfer_id) = r.transfer_id.as_deref().filter(|id| !id.is_empty()) else { return Ok(()); };
    lock_state(&rt.arc_bridge_journal)?.record_gateway_transfer(GatewayTransferRecord {
        transfer_id: transfer_id.into(), recipient: recipient.trim().into(), amount_micro_units: amount_micro_usd,
        fee_usdc: r.total_fee_usdc.clone(), status: if r.mint_tx_hash.is_some() { "completed" } else { "forwarding" }.into(),
        mint_tx_hash: r.mint_tx_hash.clone(), created_at: Utc::now(),
    }).map_err(|_| AppError::Storage("The bridge was sent, but Cloak couldn't save it in your history. Check free space.".into()))
}
fn keep_gateway_status(rt: &CloakRuntime, transfer_id: &str, status: &CircleGatewayStatus) -> Result<(), AppError> {
    lock_state(&rt.arc_bridge_journal)?.update_gateway_status(transfer_id.trim(), &status.status, status.mint_tx_hash.clone())
        .map(|_| ()).map_err(|_| AppError::Storage("Couldn't save this transfer's status. Check free space, then try again.".into()))
}
fn arc_bridges(rt: &CloakRuntime) -> Result<ArcBridgesDto, AppError> {
    let (journal, attestations) = (lock_state(&rt.arc_bridge_journal)?, lock_state(&rt.cctp_attestations)?);
    let kept = journal.snapshot();
    Ok(ArcBridgesDto {
        cctp_burns: kept.pending_cctp_burns.iter().map(|b| CctpBurnDto { ready: attestations.get(&b.burn_tx_hash.to_ascii_lowercase()).is_some_and(CircleCctpAttestation::is_ready), burn: b.clone() }).collect(),
        gateway_transfers: kept.recent_gateway_transfers.clone(),
    })
}
fn forget_cctp_burn(rt: &CloakRuntime, burn_tx_hash: &str, failed: &str) -> Result<(), AppError> {
    lock_state(&rt.arc_bridge_journal)?.remove_cctp_burn(burn_tx_hash).map_err(|_| AppError::Storage(failed.into()))?;
    lock_state(&rt.cctp_attestations)?.remove(&burn_tx_hash.to_ascii_lowercase());
    Ok(())
}
async fn fetch_cctp_attestation(rt: &CloakRuntime, helper: &SenderSidecarClient, hash: &str, tor: bool) -> Result<Option<CircleCctpAttestation>, AppError> {
    let att = helper.circle_cctp_attestation(hash).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, false))?;
    if att.is_already_minted() {
        let _ = forget_cctp_burn(rt, hash, "This burn was already minted on Base, but Cloak couldn't take it off its list. Press Clear.");
        return Ok(None);
    }
    lock_state(&rt.cctp_attestations)?.insert(hash.to_ascii_lowercase(), att.clone());
    Ok(Some(att))
}
fn resolve_cctp_mint_gas_key(rt: &CloakRuntime, gas_wallet: Option<&str>) -> Result<Zeroizing<String>, AppError> {
    let (kind, label) = match gas_wallet.map(str::trim).filter(|s| !s.is_empty()) {
        Some("venice" | "veniceBase") => (WalletKind::Venice, "a Venice Base"),
        Some("surplus" | "surplusBase") => (WalletKind::Surplus, "a Surplus Base"),
        Some("opengradient" | "opengradientBase") => (WalletKind::OpenGradient, "an OpenGradient Base"),
        Some("arc") => (WalletKind::Arc, "an Arc"),
        Some(other) => return Err(AppError::InvalidInput(format!("Unknown Base gas wallet '{other}'. Choose Venice Base, Surplus Base, or Arc."))),
        None => return [WalletKind::Venice, WalletKind::Arc, WalletKind::Surplus].into_iter().find_map(|k| wallet_key(rt, k).ok())
            .ok_or_else(|| AppError::NotFound("Create an Arc, Venice Base, or Surplus Base wallet with Base ETH for gas first.".into())),
    };
    wallet_key(rt, kind).map_err(|_| AppError::NotFound(format!("Create {label} wallet first, or pick another wallet for Base ETH gas.")))
}

funds_cmds! {
    get_zkapi_wallet_status(retry: bool) -> ZkApiWalletStatusDto, |rt| {
        let (wallet, stop) = zkapi_client(rt)?.follow_wallet(retry).await.map_err(|f| AppError::Runtime(read_stop(f)))?;
        keep_deposit_expiry(rt, &wallet)?;
        Ok(ZkApiWalletStatusDto { state: wallet.state(), wallet, stop: stop.map(read_stop) })
    };
    approve_zkapi_quote(route: PayRoute, quote_id: String) -> ZkApiApproveOutcome, |rt| Ok(match zkapi_client(rt)?.approve(route, &quote_id).await {
        Ok(transaction) => ZkApiApproveOutcome::Sent { transaction },
        Err(f) => ZkApiApproveOutcome::Stopped { stale: quote_went_stale(&f), message: press_stop_words(PayPress::Approve, &f) },
    });
    get_venice_credit_balance() -> VeniceCreditBalanceDto, |rt| {
        let cfg = rt.door_state.config();
        let use_tor = ensure_cloud_tor_ready(&cfg, rt, "Set Allowed connections to Cloud allowed to check Venice credits.")?;
        let (api_key, venice_wallet) = {
            let g = lock_state(&rt.credentials)?;
            let w = cfg.wallet_terms_accepted().then(|| g.wallet_address_for_kind(WalletKind::Venice).zip(g.wallet_private_key_for_kind(WalletKind::Venice)).map(|(a, k)| (a.to_string(), Zeroizing::new(k.to_string())))).flatten();
            (g.venice_api_key().map(str::to_string), w)
        };
        if api_key.is_none() && !cfg.wallet_terms_accepted() { ensure_wallet_terms(&cfg)?; }
        let mut out = VeniceCreditBalanceDto { via_tor: use_tor, ..Default::default() };
        if let Some(key) = api_key {
            match VeniceClient::new(rt.ensure_sender_client().await?, fresh_64_hex_identity(), use_tor).fetch_api_key_balance(&key).await {
                Ok(b) => {
                    out.api_key_usd = b.usd; out.api_key_diem = b.diem; out.api_key_bundled_credits = b.bundled_credits; out.api_key_can_spend = Some(b.can_spend);
                    out.api_key_next_epoch_begins = b.next_epoch_begins; out.api_key_expiration = b.key_expiration; out.api_key_rate_limits = b.rate_limits;
                    out.api_key_checked_at = Some(b.checked_at); out.via_tor = b.via_tor;
                    crate::expiry_care::sync_venice_key_expiry(rt, out.api_key_expiration.as_deref()).await;
                }
                Err(err) => { note_failure("venice", &err); out.api_key_stop = Some(err.message); }
            }
        } else { crate::expiry_care::sync_venice_key_expiry(rt, None).await; }
        if let Some((addr, priv_key)) = venice_wallet {
            let (sender, id) = (rt.ensure_sender_client().await?, fresh_64_hex_identity());
            out.wallet_base_usdc_micro = sender.read_venice_base_balance(&addr).await.ok();
            match sender.read_venice_wallet_balance(&priv_key, &addr, &id).await {
                Ok(wb) => { out.wallet_credit_usd = Some(wb.balance_usd); out.wallet_can_consume = Some(wb.can_consume); }
                Err(stop) => out.wallet_credit_stop = Some(stop.kind.title(use_tor).into()),
            }
            out.top_up_least_micro_usd = sender.venice_top_up_terms(&id).await.ok().map(|t| t.least);
        }
        Ok(out)
    };
    get_venice_onchain_holdings(address: String) -> VeniceOnChainHoldingsDto, |rt| {
        let (use_tor, clean) = (ensure_cloud_tor_ready(&rt.door_state.config(), rt, "Set Allowed connections to Cloud allowed to read on-chain Base holdings.")?, address.trim().to_string());
        let t = rt.ensure_sender_client().await?.read_venice_tokens(&clean).await.map_err(|f| wallet_stop(f, "Base tokens", use_tor, false))?;
        Ok(VeniceOnChainHoldingsDto { address: clean, vvv_formatted: format_erc20_18(&t.vvv_wei), svvv_formatted: format_erc20_18(&t.svvv_wei), diem_formatted: format_erc20_18(&t.diem_wei), vvv_wei: t.vvv_wei, svvv_wei: t.svvv_wei, diem_wei: t.diem_wei, checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true), via_tor: use_tor })
    };
    close_boundless_channel(model: String) -> (), |rt| {
        let _tempo_lock = rt.tempo_gate.lock().await;
        let ((tor, sender, key), deposit, path) = (wallet_sender_key(rt, &[], WalletKind::Tempo).await?, saved_boundless_deposit(rt)?, rt.tempo_deposit_path());
        sender.close_boundless_channel(&key, deposit, &model, move |kept| storage::write_owner_only_atomically(&path, kept).map_err(|e| e.to_string())).await.map_err(|f| wallet_stop(f, "USDC.e on Tempo", tor, true))
    };
    withdraw_boundless_channel() -> BoundlessWithdrawReceipt, |rt| {
        let _tempo_lock = rt.tempo_gate.lock().await;
        let ((tor, sender, key), deposit) = (wallet_sender_key(rt, &[], WalletKind::Tempo).await?, saved_boundless_deposit(rt)?);
        let receipt = sender.withdraw_boundless_channel(&key, deposit.clone()).await.map_err(|f| wallet_stop(f, "USDC.e on Tempo", tor, true))?;
        if receipt.step == "withdrawn" { rt.forget_tempo_deposit_if_unchanged(&deposit); }
        Ok(receipt)
    };
    send_arc_usdc(to: String, amount_micro_usd: u64) -> ArcTransferReceipt, |rt| {
        let (tor, sender, key) = wallet_sender_key(rt, &[PaymentNetworkId::Arc], WalletKind::Arc).await?;
        sender.send_arc_usdc(&key, &to, amount_micro_usd).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, true))
    };
    circle_gateway_deposit(amount_micro_usd: u64) -> CircleGatewayDepositReceipt, |rt| {
        let (tor, sender, key) = wallet_sender_key(rt, &[PaymentNetworkId::Arc], WalletKind::Arc).await?;
        sender.circle_gateway_deposit(&key, amount_micro_usd).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, true))
    };
    circle_gateway_estimate(recipient: String, amount_micro_usd: u64) -> GatewayBridgeQuote, |rt| {
        let (tor, sender) = token_wallet_sender(rt, &[]).await?;
        let depositor = lock_state(&rt.credentials)?.wallet_address_for_kind(WalletKind::Arc).ok_or_else(|| wallet_missing(WalletKind::Arc))?.to_string();
        let estimate = sender.circle_gateway_estimate(&depositor, &recipient, amount_micro_usd).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, false))?;
        Ok(GatewayBridgeQuote { max_fee_micros: recommended_gateway_max_fee(estimate.total_fee_micros), estimate })
    };
    circle_gateway_transfer(recipient: String, amount_micro_usd: u64, max_fee_micro_usd: u64) -> CircleGatewayTransferReceipt, |rt| {
        let (tor, sender) = token_wallet_sender(rt, &[PaymentNetworkId::Arc, PaymentNetworkId::Base]).await?;
        ensure_arc_journal_healthy(rt)?;
        let key = wallet_key(rt, WalletKind::Arc)?;
        let receipt = sender.circle_gateway_transfer(&key, &recipient, amount_micro_usd, max_fee_micro_usd).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, true))?;
        drop(key);
        keep_gateway_bridge(rt, &recipient, amount_micro_usd, &receipt)?;
        Ok(receipt)
    };
    circle_gateway_status(transfer_id: String) -> CircleGatewayStatus, |rt| {
        let (tor, sender) = token_wallet_sender(rt, &[]).await?;
        let status = sender.circle_gateway_status(&transfer_id).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, false))?;
        keep_gateway_status(rt, &transfer_id, &status)?;
        Ok(status)
    };
    list_arc_bridges() -> ArcBridgesDto, |rt| { ensure_wallet_terms(&rt.door_state.config())?; arc_bridges(rt) };
    circle_cctp_burn(recipient: String, amount_micro_usd: u64) -> CircleCctpBurnReceipt, |rt| {
        let (tor, helper) = token_wallet_sender(rt, &[PaymentNetworkId::Arc, PaymentNetworkId::Base]).await?;
        ensure_arc_journal_healthy(rt)?;
        let (arc_address, key) = wallet_addr_and_key(rt, WalletKind::Arc)?;
        let fast_fee_bps = helper.read_arc_balance(&arc_address).await.ok().and_then(|s| s.cctp_arc_to_base_fast_fee_bps);
        let receipt = helper.circle_cctp_burn(&key, &recipient, amount_micro_usd, fast_fee_bps).await.map_err(|f| wallet_stop(f, "USDC on Arc", tor, true))?;
        drop(key);
        lock_state(&rt.arc_bridge_journal)?.record_cctp_burn(PendingCctpBurn { burn_tx_hash: receipt.burn_tx_hash.clone(), recipient: receipt.recipient.clone(), amount_micro_units: amount_micro_usd, created_at: Utc::now() })
            .map_err(|_| AppError::Storage(format!("The burn was sent, but Cloak couldn't save it. Check free space, then use Resume with {}.", receipt.burn_tx_hash)))?;
        Ok(receipt)
    };
    check_cctp_burn(burn_tx_hash: String) -> CctpBurnCheckDto, |rt| {
        let ((tor, helper), hash) = (token_wallet_sender(rt, &[]).await?, burn_tx_hash.trim());
        if !is_tx_hash(hash) { return Err(AppError::InvalidInput("That transaction does not read. Check it, then try again.".into())); }
        let arc_addr = lock_state(&rt.credentials)?.wallet_address_for_kind(WalletKind::Arc).map(str::to_string).unwrap_or_default();
        {
            let mut j = lock_state(&rt.arc_bridge_journal)?;
            if let Some(err) = j.corruption_error() { return Err(AppError::Storage(err.into())); }
            if j.cctp_burn(hash).is_none() { j.record_cctp_burn(PendingCctpBurn { burn_tx_hash: hash.into(), recipient: arc_addr, amount_micro_units: 0, created_at: Utc::now() }).map_err(|_| AppError::Storage("Couldn't save this burn. Check free space, then try again.".into()))?; }
        }
        Ok(match fetch_cctp_attestation(rt, &helper, hash, tor).await? {
            None => CctpBurnCheckDto { status: "already_minted".into(), ready: false, already_minted: true },
            Some(att) => CctpBurnCheckDto { ready: att.is_ready(), status: att.status, already_minted: false },
        })
    };
    circle_cctp_mint(burn_tx_hash: String, gas_wallet: Option<String>) -> CircleCctpMintReceipt, |rt| {
        let _mint_lock = rt.cctp_mint_gate.lock().await;
        let ((tor, helper), hash, key) = (token_wallet_sender(rt, &[PaymentNetworkId::Base]).await?, burn_tx_hash.trim(), resolve_cctp_mint_gas_key(rt, gas_wallet.as_deref())?);
        let Some(att) = fetch_cctp_attestation(rt, &helper, hash, tor).await? else { return Ok(CircleCctpMintReceipt { mint_tx_hash: String::new(), destination_domain: 6, already_minted: Some(true) }); };
        let receipt = helper.circle_cctp_mint(&key, &att).await.map_err(|f| wallet_stop(f, "ETH on Base", tor, true))?;
        drop(key);
        forget_cctp_burn(rt, hash, "The mint was sent, but Cloak couldn't take the burn off its list. Check free space, then press Clear.")?;
        Ok(receipt)
    };
    clear_cctp_burn(burn_tx_hash: String) -> (), |rt| { ensure_wallet_terms(&rt.door_state.config())?; forget_cctp_burn(rt, burn_tx_hash.trim(), "Couldn't clear this burn. Check free space, then try again.") };
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signed_cloud() -> CloakConfig { let mut c = CloakConfig::default(); c.set_security_profile(SecurityProfile::PrivateCloud); c.wallet_terms_version = cloak_core::CURRENT_WALLET_TERMS_VERSION; c }

    #[test]
    fn wallets_wait_for_the_terms_and_cloud_allowed() {
        let mut cfg = signed_cloud();
        assert!(ensure_cloud_wallet(&cfg).is_ok());
        cfg.wallet_terms_version = 0;
        assert!(matches!(ensure_cloud_wallet(&cfg), Err(AppError::InvalidInput(_))));
        let mut local = signed_cloud(); local.set_security_profile(SecurityProfile::LocalOnly);
        assert!(matches!(ensure_cloud_wallet(&local), Err(AppError::SecurityProfileBlocked(_))));
    }
    #[test]
    fn venice_and_boundless_wallets_need_cloak_running_only_when_tor_routing_is_on() {
        let mut cfg = signed_cloud();
        cfg.firewall_snapshot.token_tor = true;
        assert!(matches!(ensure_token_wallet(&cfg, false), Err(AppError::Runtime(_))) && ensure_token_wallet(&cfg, true).is_ok());
        cfg.firewall_snapshot.token_tor = false;
        assert!(ensure_token_wallet(&cfg, false).is_ok());
    }
    #[test]
    fn allowed_networks_bind_only_while_spend_limits_are_on() {
        let mut cfg = signed_cloud();
        cfg.spend_policy.enabled = true; cfg.spend_policy.allowed_networks = [PaymentNetworkId::Arc].into_iter().collect();
        let bridge = [PaymentNetworkId::Arc, PaymentNetworkId::Base];
        assert!(ensure_spend_networks(&cfg, &[PaymentNetworkId::Arc]).is_ok() && ensure_spend_networks(&cfg, &bridge).is_err());
        cfg.spend_policy.enabled = false;
        assert!(ensure_spend_networks(&cfg, &bridge).is_ok());
    }
    #[test]
    fn arc_bridges_are_still_listed_for_check_status_after_cloak_reopens() {
        let tmp = crate::TempDirGuard::new("arc-bridges");
        let open = || CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let (dest, burn, mint) = ("0x2222222222222222222222222222222222222222", format!("0x{}", "ab".repeat(32)), format!("0x{}", "cd".repeat(32)));
        let sent = |id: Option<&str>| CircleGatewayTransferReceipt { transfer_id: id.map(str::to_string), attestation: None, operator_signature: None, total_fee_usdc: Some("0.02".into()), mint_tx_hash: None, source_domain: 26, destination_domain: 6, amount: "5000000".into() };
        {
            let rt = open();
            keep_gateway_bridge(&rt, &format!(" {dest} "), 5_000_000, &sent(Some("tr_1"))).unwrap();
            keep_gateway_bridge(&rt, dest, 1_000_000, &sent(None)).unwrap();
            rt.arc_bridge_journal.lock().unwrap().record_cctp_burn(PendingCctpBurn { burn_tx_hash: burn.clone(), recipient: dest.into(), amount_micro_units: 2_000_000, created_at: Utc::now() }).unwrap();
            rt.cctp_attestations.lock().unwrap().insert(burn.clone(), CircleCctpAttestation { status: "complete".into(), message: Some("0x0102".into()), attestation: Some("0x0304".into()), already_minted: None });
            assert!(arc_bridges(&rt).unwrap().cctp_burns[0].ready);
        }
        let rt = open();
        let kept = arc_bridges(&rt).unwrap();
        let b = &kept.gateway_transfers[..];
        assert_eq!((b.len(), b[0].transfer_id.as_str(), b[0].recipient.as_str(), b[0].amount_micro_units, b[0].status.as_str(), b[0].fee_usdc.as_deref()), (1, "tr_1", dest, 5_000_000, "forwarding", Some("0.02")));
        assert_eq!((kept.cctp_burns.len(), kept.cctp_burns[0].burn.amount_micro_units, kept.cctp_burns[0].ready), (1, 2_000_000, false));
        keep_gateway_status(&rt, " tr_1 ", &CircleGatewayStatus { transfer_id: "tr_1".into(), status: "completed".into(), mint_tx_hash: Some(mint.clone()), has_attestation: true }).unwrap();
        forget_cctp_burn(&rt, &burn.to_ascii_uppercase().replacen("0X", "0x", 1), "failed").unwrap();
        drop(rt);
        let kept = arc_bridges(&open()).unwrap();
        assert_eq!((kept.gateway_transfers[0].status.as_str(), kept.gateway_transfers[0].mint_tx_hash.as_deref(), kept.cctp_burns.is_empty()), ("completed", Some(mint.as_str()), true));
    }
    #[test]
    fn only_a_verified_windows_hello_answer_shows_a_key() {
        assert!(matches!(hello_answer(0), Ok(true)) && matches!(hello_answer(6), Ok(false)));
        for r in [1, 2, 3, 4, 5, 7, -1] { assert!(matches!(hello_answer(r), Err(AppError::Vault(_)))); }
    }
    #[test]
    fn a_top_up_is_uncertain_only_when_it_may_have_reached_venice() {
        let stop = |kind, sent| VeniceTopUpOutcome::new(Err(VeniceStop { kind, sent, detail: String::new() }), true);
        let unc = |o| matches!(o, VeniceTopUpOutcome::Stopped { uncertain: true, .. });
        assert!(unc(stop(VeniceStopKind::Failed, true)) && unc(stop(VeniceStopKind::Unreachable, true)) && !unc(stop(VeniceStopKind::PaymentRefused, true)) && !unc(stop(VeniceStopKind::Unreachable, false)) && !unc(stop(VeniceStopKind::BelowLeast, false)));
        assert_eq!(VeniceTopUpOutcome::new(Ok(VeniceTopUp { credited: 5.0, balance: 7.5 }), true), VeniceTopUpOutcome::Added { credited: 5.0, balance: 7.5 });
    }
    #[test]
    fn linux_polkit_pkcheck_answers_map_authorized_cancel_and_errors() {
        for (p, exp) in [("show this wallet's private key", "sh.regents.cloak.reveal-key"), ("export your Cloak wallet backup", "sh.regents.cloak.export-vault"), ("unlock Cloak Private Funds", "sh.regents.cloak.unlock-wallet"), ("sign and broadcast this transaction", "sh.regents.cloak.authorize-tx")] {
            assert_eq!(polkit_action_for_prompt(p).0, exp);
        }
        assert!(matches!(classify_pkcheck_result(Some(0), "", "sh.regents.cloak.authorize-tx", "the transaction was not sent"), Ok(true)));
        for (c, s) in [(1, "Error checking for authorization: dismissed"), (2, "Authentication dialog was cancelled by user")] { assert!(matches!(classify_pkcheck_result(Some(c), s, "sh.regents.cloak.authorize-tx", "the transaction was not sent"), Ok(false))); }
        let no_agent = classify_pkcheck_result(Some(1), "Not authorized. No authentication agent found.", "sh.regents.cloak.authorize-tx", "the transaction was not sent").unwrap_err().to_string();
        assert!(no_agent.contains("transaction was not sent") && !no_agent.contains("key stays hidden"));
        let unreg = classify_pkcheck_result(Some(1), "Action sh.regents.cloak.authorize-tx is not registered", "sh.regents.cloak.authorize-tx", "the transaction was not sent").unwrap_err().to_string();
        assert!(unreg.contains("AppImages") && unreg.contains("sh.regents.cloak.authorize-tx") && is_unregistered_polkit_action("Action sh.regents.cloak.reveal-key is not registered") && !is_unregistered_polkit_action("dismissed"));
        assert_eq!(parse_proc_stat_start_time("4242 (regents (cloak)) S 1 4242 4242 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 4 0 987654 123456 10"), Some("987654"));
    }
    #[test]
    fn formats_18_decimal_erc20_wei_without_float_loss() {
        for (i, e) in [("0", "0"), ("", "0"), ("1000000000000000000", "1"), ("1250000000000000000", "1.25"), ("1234567890000000000000", "1234.5678"), ("50000000000000", "<0.0001"), ("100000000000000", "0.0001")] { assert_eq!(format_erc20_18(i), e); }
    }
    #[test]
    fn rows_77_to_82_and_132_enforce_all_runtime_funds_invariants() {
        let tmp = crate::TempDirGuard::new("funds-invariants");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        for (p, ok) in [(SecurityProfile::PrivateCloud, true), (SecurityProfile::AnonCloud, true), (SecurityProfile::LocalOnly, false)] {
            let mut cfg = signed_cloud(); cfg.set_security_profile(p);
            assert_eq!(ensure_zkapi_wallet(&cfg).is_ok(), ok);
        }
        assert!(rt.load_tempo_deposit().is_none());
        let saved = serde_json::json!({ "channelId": "0x1111111111111111111111111111111111111111111111111111111111111111", "depositMicros": 5_000_000u64 });
        storage::write_owner_only_atomically(&rt.tempo_deposit_path(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(rt.load_tempo_deposit(), Some(saved.clone()));
        rt.forget_tempo_deposit_if_unchanged(&serde_json::json!({ "channelId": "0x2222" }));
        assert_eq!(rt.load_tempo_deposit(), Some(saved.clone()));
        rt.forget_tempo_deposit_if_unchanged(&saved);
        assert!(rt.load_tempo_deposit().is_none() && is_tx_hash(&format!("0x{}", "a1".repeat(32))) && !is_tx_hash("0x1234"));
        assert_eq!((recommended_gateway_max_fee(10_000), recommended_gateway_max_fee(1_000_000), recommended_gateway_max_fee(40_000_000)), (250_000, 1_500_000, 50_000_000));
        let mut nc = signed_cloud(); nc.spend_policy.enabled = true; nc.spend_policy.allowed_networks = [PaymentNetworkId::Base].into_iter().collect();
        assert!(ensure_spend_networks(&nc, &[PaymentNetworkId::Arc]).is_err() && ensure_spend_networks(&nc, &[PaymentNetworkId::Base]).is_ok() && ensure_spend_networks(&nc, &[PaymentNetworkId::Arc, PaymentNetworkId::Base]).is_err());
        assert!(matches!(resolve_cctp_mint_gas_key(&rt, Some("bogus")), Err(AppError::InvalidInput(_))) && matches!(resolve_cctp_mint_gas_key(&rt, None), Err(AppError::NotFound(_))));
        { let mut c = rt.credentials.lock().unwrap(); for (k, n) in [(WalletKind::Arc, "Arc"), (WalletKind::Venice, "Venice"), (WalletKind::Surplus, "Surplus")] { c.create_wallet(k, n).unwrap(); } }
        let (arc_k, venice_k, surplus_k) = (wallet_key(&rt, WalletKind::Arc).unwrap(), wallet_key(&rt, WalletKind::Venice).unwrap(), wallet_key(&rt, WalletKind::Surplus).unwrap());
        for (sel, exp) in [(None, &venice_k), (Some("venice"), &venice_k), (Some("surplus"), &surplus_k), (Some("arc"), &arc_k)] { assert_eq!(&resolve_cctp_mint_gas_key(&rt, sel).unwrap(), exp); }
    }
}
