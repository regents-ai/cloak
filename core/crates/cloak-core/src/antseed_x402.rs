//! Decentralized seller-relayed x402 top-ups and local Antseed Gateway (`127.0.0.1:8379`)
//! coordination for Regents Cloak (macOS, Windows, Linux).
//!
//! Reuses Cloak's shared Base USDC x402 v2 (`exact` / EIP-3009) signing and EIP-681 primitives
//! in [`crate::x402_exact`] plus Cloak's existing EVM wallets (`WalletKind::Tempo`,
//! `WalletKind::Surplus`, `WalletKind::Venice`) so top-ups settle directly through Antseed P2P
//! seller relayers with no facilitator, never raise spend limits, and charge retries at most once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::credentials::WalletSigningKey;
use crate::integration_kit::{IntegrationHttp, TypedStore};
use crate::work_http::build_strict_loopback_client;
use crate::x402_exact::{
    X402ExactPolicy, build_base_usdc_eip681_uri, check_base_usdc_authorization_used,
    parse_usdc_decimal_bounded, parse_x402_settlement_response, sign_exact_base_usdc_payment,
    unix_now_secs, validate_exact_base_usdc_challenge,
};

pub const ANTSEED_GATEWAY_PORT: u16 = 8379;
pub const ANTSEED_GATEWAY_LOOPBACK_ROOT: &str = "http://127.0.0.1:8379";
pub const ANTSEED_BUYER_LOOPBACK_ROOT: &str = "http://127.0.0.1:8377";
pub const ANTSEED_GATEWAY_TOPUP_URL: &str = "http://127.0.0.1:8379/v1/key/topup";
pub const ANTSEED_GATEWAY_KEY_CREDENTIAL_ID: &str = "antseed_gateway";
pub const ANTSEED_X402_MIN_MICRO_USD: u64 = 2_000_000;
pub const ANTSEED_X402_MAX_MICRO_USD: u64 = 500_000_000;
pub const ANTSEED_X402_SWEEP_FEE_MICRO_USD: u64 = 50_000;
pub const ANTSEED_X402_EXPIRY_GRACE_SECS: u64 = 60;
const MAX_GATEWAY_RESPONSE_BYTES: usize = 256 * 1024;
const PENDING_TOPUP_REL_PATH: &str = "antseed/pending-x402-topup.json";

/// Structured deposit-watcher progress snapshot parsed from Antseed buyer
/// `GET /_antseed/deposits/status` plus any active x402 pending record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedDepositWatchSnapshot {
    pub watching: bool,
    /// `0` = idle, `1` = waiting/sent, `2` = detected/relayer, `3` = settling tx, `4` = credited.
    pub stage: u8,
    pub stage_label: String,
    pub detail: Option<String>,
    pub tx_hash: Option<String>,
    pub basescan_tx_url: Option<String>,
    pub available_usd: Option<String>,
    pub wallet_usd: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedGatewayProbe {
    pub reachable: bool,
    pub base_url: String,
    pub console_url: String,
    pub setup_complete: Option<bool>,
    pub key_configured: bool,
    pub topup_enabled: Option<bool>,
    pub buyer_address: Option<String>,
    pub available_usd: Option<String>,
    pub wallet_usd: Option<String>,
    pub detail: Option<String>,
}

/// Durable single-charge lock persisted `0600` before wire dispatch so a `202 pending`,
/// timeout, or restart always resends the exact same `PAYMENT-SIGNATURE` instead of
/// signing a second EIP-3009 nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedPendingTopupRecord {
    pub schema_version: u32,
    pub nonce_hex: String,
    pub payer: String,
    pub pay_to: String,
    pub amount_micro_usd: u64,
    pub amount_usd_display: String,
    pub valid_after: u64,
    pub valid_before: u64,
    pub payment_signature_header: String,
    pub created_at: String,
    pub retry_after_secs: u64,
    pub last_message: String,
}

/// Redacted summary safe for UI state and snapshots (never includes `PAYMENT-SIGNATURE`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedPendingTopupSummary {
    pub nonce_hex: String,
    pub payer: String,
    pub pay_to: String,
    pub amount_micro_usd: u64,
    pub amount_usd_display: String,
    pub valid_before: u64,
    pub created_at: String,
    pub retry_after_secs: u64,
    pub last_message: String,
}

impl From<&AntseedPendingTopupRecord> for AntseedPendingTopupSummary {
    fn from(r: &AntseedPendingTopupRecord) -> Self {
        Self {
            nonce_hex: r.nonce_hex.clone(),
            payer: r.payer.clone(),
            pay_to: r.pay_to.clone(),
            amount_micro_usd: r.amount_micro_usd,
            amount_usd_display: r.amount_usd_display.clone(),
            valid_before: r.valid_before,
            created_at: r.created_at.clone(),
            retry_after_secs: r.retry_after_secs,
            last_message: r.last_message.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AntseedX402TopupOutcome {
    Paid {
        topped_up_usd: String,
        buyer_address: String,
        transaction: String,
        payer: String,
        credits_available: String,
    },
    Pending {
        nonce_hex: String,
        amount_usd: String,
        retry_after_secs: u64,
        valid_before: u64,
        message: String,
    },
    Refused {
        code: String,
        message: String,
    },
}

pub fn parse_antseed_topup_usd(raw: &str) -> Result<(u64, String), String> {
    parse_usdc_decimal_bounded(
        raw,
        ANTSEED_X402_MIN_MICRO_USD,
        ANTSEED_X402_MAX_MICRO_USD,
        "Antseed x402 top-up",
    )
}

pub fn build_antseed_deposit_qr_uri(
    buyer_address: &str,
    amount_micro_usd: Option<u64>,
) -> Result<String, String> {
    build_base_usdc_eip681_uri(buyer_address, amount_micro_usd)
}

/// Validates a 32-byte `0x…` EVM transaction hash and constructs a canonical BaseScan URL.
pub fn validate_basescan_tx_url(tx_hash: &str) -> Option<String> {
    let trimmed = tx_hash.trim();
    let hex_part = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?;
    if hex_part.len() == 64 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!(
            "https://basescan.org/tx/0x{}",
            hex_part.to_ascii_lowercase()
        ))
    } else {
        None
    }
}

/// Switches Antseed buyer's deposit watcher between `"active"` (faster Base sweep polling while
/// the owner is funding via QR) and `"background"` (when leaving the QR view).
pub async fn set_buyer_deposit_watch_mode(active: bool, timeout: Duration) -> bool {
    let Ok(client) = build_strict_loopback_client(Some(Duration::from_secs(2)), timeout) else {
        return false;
    };
    let url = format!("{ANTSEED_BUYER_LOOPBACK_ROOT}/_antseed/deposits/watch");
    let mode = if active { "active" } else { "background" };
    client
        .post(url)
        .json(&json!({ "mode": mode }))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// Parses `GET /_antseed/deposits/status` + optional pending x402 top-up into a 4-stage stepper
/// snapshot (`0=idle`, `1=waiting`, `2=detected/relayer`, `3=settling tx`, `4=credited`).
pub fn parse_buyer_deposit_watch_snapshot(
    dep: Option<&Value>,
    pending: Option<&AntseedPendingTopupSummary>,
) -> AntseedDepositWatchSnapshot {
    let str_any = |keys: &[&str]| -> Option<String> {
        let d = dep?;
        keys.iter().find_map(|k| d.get(*k)).and_then(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    };
    let tx_hash = str_any(&[
        "sweepTxHash",
        "txHash",
        "tx_hash",
        "transaction",
        "lastTxHash",
    ]);
    let basescan_tx_url = tx_hash.as_deref().and_then(validate_basescan_tx_url);
    let raw_state = str_any(&["status", "state", "phase", "sweepStatus"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mode_active = dep.is_some_and(|d| {
        d.get("mode")
            .or_else(|| d.get("watchMode"))
            .and_then(Value::as_str)
            .is_some_and(|m| m.eq_ignore_ascii_case("active"))
            || d.get("watching").and_then(Value::as_bool) == Some(true)
    });
    let available_usd = str_any(&["available", "availableUsd", "depositsAvailable", "balance"]);
    let wallet_usd = str_any(&["walletUSDC", "walletUsd", "walletBalance", "usdc"]);
    let detail = str_any(&["message", "detail", "lastError", "error"])
        .or_else(|| pending.map(|p| p.last_message.clone()));

    let (stage, stage_label) = if raw_state.contains("credit")
        || raw_state.contains("confirm")
        || raw_state.contains("settled")
        || raw_state.contains("complete")
    {
        (4, "Credited")
    } else if raw_state.contains("sweep")
        || raw_state.contains("settl")
        || raw_state.contains("relay")
        || raw_state.contains("broadcast")
        || basescan_tx_url.is_some()
    {
        (3, "Settling on Base")
    } else if raw_state.contains("detect")
        || raw_state.contains("receiv")
        || raw_state.contains("pend")
        || pending.is_some()
    {
        (2, "Relayer / Detected")
    } else if mode_active || dep.is_some() {
        (1, "Watching Base")
    } else {
        (0, "Idle")
    };

    AntseedDepositWatchSnapshot {
        watching: mode_active || pending.is_some(),
        stage,
        stage_label: stage_label.into(),
        detail,
        tx_hash,
        basescan_tx_url,
        available_usd,
        wallet_usd,
    }
}

/// Clears a persisted `pending-x402-topup.json` lock ONLY after `valid_before + 60s` so an
/// in-flight EIP-3009 authorization can never execute after clearing, optionally checking
/// Base Mainnet USDC `authorizationState(address,bytes32)` first to report settlement honestly.
pub async fn clear_expired_pending_x402_topup(
    data_dir: &Path,
    check_onchain: bool,
) -> Result<(bool, String), String> {
    let Some(record) = read_pending_x402_topup_readonly(data_dir)? else {
        return Ok((false, "No pending Antseed x402 top-up is stored.".into()));
    };
    let now = unix_now_secs()?;
    let safe_after = record
        .valid_before
        .saturating_add(ANTSEED_X402_EXPIRY_GRACE_SECS);
    if now <= safe_after {
        let wait = safe_after.saturating_sub(now);
        return Err(format!(
            "Pending ${} authorization is still within its validity window ({wait}s left). \
             Click Check / Resume Pending so you are never charged twice.",
            record.amount_usd_display
        ));
    }
    let settled = if check_onchain {
        check_base_usdc_authorization_used(&record.payer, &record.nonce_hex)
            .await
            .ok()
    } else {
        None
    };
    clear_pending_x402_topup(data_dir);
    match settled {
        Some(true) => Ok((
            true,
            format!(
                "Base USDC confirmed the ${} authorization was settled on-chain. \
                 Cleared pending lock and refreshed credits.",
                record.amount_usd_display
            ),
        )),
        Some(false) => Ok((
            false,
            format!(
                "Base USDC confirmed the expired ${} authorization was unused ($0.00 charged). \
                 Cleared pending lock — ready for a fresh top-up.",
                record.amount_usd_display
            ),
        )),
        None => Ok((
            false,
            format!(
                "Cleared expired ${} authorization lock (validity window elapsed on Base). \
                 Refresh Wallet to verify final balance.",
                record.amount_usd_display
            ),
        )),
    }
}

/// Ensures a card-checkout console URL returned by `antseed gateway console-link` stays on
/// strict loopback `:8379` so a tampered binary can never send the owner to an external site.
pub fn validate_loopback_console_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return Err("Antseed console link is empty or malformed.".into());
    }
    let parsed =
        Url::parse(trimmed).map_err(|_| "Antseed console link is not a valid URL.".to_owned())?;
    let host_ok = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
    let port_ok = parsed.port() == Some(ANTSEED_GATEWAY_PORT);
    let auth_ok = parsed.username().is_empty() && parsed.password().is_none();
    if parsed.scheme() != "http" || !host_ok || !port_ok || !auth_ok {
        return Err(
            "Antseed console link must stay on loopback http://127.0.0.1:8379 or localhost:8379."
                .into(),
        );
    }
    Ok(trimmed.to_owned())
}

fn pending_topup_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PENDING_TOPUP_REL_PATH)
}

/// Strictly side-effect-free read of any in-flight Antseed x402 top-up record.
pub fn read_pending_x402_topup_readonly(
    data_dir: &Path,
) -> Result<Option<AntseedPendingTopupRecord>, String> {
    TypedStore::<AntseedPendingTopupRecord>::new(pending_topup_path(data_dir))
        .load_opt_read_only()
        .map_err(|e| format!("Could not read pending Antseed x402 top-up state: {e}"))
}

fn save_pending_x402_topup(
    data_dir: &Path,
    record: &AntseedPendingTopupRecord,
) -> Result<(), String> {
    let path = pending_topup_path(data_dir);
    if let Some(parent) = path.parent() {
        crate::storage::make_owner_only_dir(parent)
            .map_err(|e| format!("Could not prepare Antseed state dir: {e}"))?;
    }
    TypedStore::<AntseedPendingTopupRecord>::new(path)
        .save_atomic(record)
        .map_err(|e| format!("Could not persist pending Antseed x402 top-up state: {e}"))
}

fn clear_pending_x402_topup(data_dir: &Path) {
    let _ = std::fs::remove_file(pending_topup_path(data_dir));
}

fn collect_headers(resp: &reqwest::Response) -> BTreeMap<String, String> {
    resp.headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|s| (k.as_str().to_ascii_lowercase(), s.to_owned()))
        })
        .collect()
}

fn extract_gateway_error(body: &[u8]) -> (String, String) {
    let parsed = serde_json::from_slice::<Value>(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/code")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "topup_refused".into());
    let msg = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.pointer("/data/message"))
                .or_else(|| v.get("message"))
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&body[..body.len().min(320)])
                .trim()
                .to_owned()
        });
    (code, msg)
}

fn parse_retry_after(headers: &BTreeMap<String, String>, body: &[u8]) -> u64 {
    if let Some(secs) = headers
        .get("retry-after")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
    {
        return secs.min(120);
    }
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/data/retry_after_seconds")
                .and_then(Value::as_u64)
        })
        .filter(|&n| n > 0)
        .map_or(15, |n| n.min(120))
}

fn humanize_topup_error(code: &str, raw_msg: &str) -> (String, String) {
    let low = format!("{code} {raw_msg}").to_ascii_lowercase();
    if low.contains("credit_limit_exceeded") {
        let msg = if raw_msg.is_empty() {
            "Antseed wallet is at its current credit limit. Spend existing credits or top up less."
                .into()
        } else {
            raw_msg.to_owned()
        };
        return ("credit_limit_exceeded".into(), msg);
    }
    if low.contains("settlement_unavailable") {
        return (
            "settlement_unavailable".into(),
            "No Antseed seller relayer is reachable right now. Nothing was charged — try again shortly."
                .into(),
        );
    }
    if low.contains("amount_below_minimum") || low.contains("below-minimum") {
        return (
            "amount_below_minimum".into(),
            "Top-up is below Antseed’s minimum after the $0.05 relay fee. Enter at least $2.00."
                .into(),
        );
    }
    if low.contains("topup_not_allowed") {
        return (
            "topup_not_allowed".into(),
            "Top-ups are disabled on this Antseed gateway key. Recreate or enable top-ups on the key."
                .into(),
        );
    }
    if low.contains("topup_unavailable") {
        return (
            "topup_unavailable".into(),
            "Gateway has x402 top-ups disabled or is older than @antseed/cli 0.1.289.".into(),
        );
    }
    if low.contains("payment_already_used") {
        return (
            "payment_already_used".into(),
            "This x402 authorization nonce was already used or cancelled on Base.".into(),
        );
    }
    if low.contains("settlement_failed") {
        return (
            "settlement_failed".into(),
            "The x402 top-up expired before landing on Base. Nothing was charged — sign a fresh top-up."
                .into(),
        );
    }
    (
        code.to_owned(),
        if raw_msg.is_empty() {
            format!("Antseed gateway refused top-up ({code}).")
        } else {
            raw_msg.to_owned()
        },
    )
}

/// Strictly side-effect-free loopback probe of `http://127.0.0.1:8379` (auth config + optional
/// `GET /v1/key` when Cloak has a saved Antseed gateway key).
pub async fn probe_antseed_gateway(
    gateway_api_key: Option<&str>,
    timeout: Duration,
) -> AntseedGatewayProbe {
    let mut out = AntseedGatewayProbe {
        reachable: false,
        base_url: format!("{ANTSEED_GATEWAY_LOOPBACK_ROOT}/v1"),
        console_url: format!("{ANTSEED_GATEWAY_LOOPBACK_ROOT}/console"),
        key_configured: gateway_api_key.is_some_and(|k| !k.trim().is_empty()),
        ..Default::default()
    };
    let Ok(client) = build_strict_loopback_client(Some(Duration::from_secs(2)), timeout) else {
        out.detail = Some("Could not initialize loopback gateway client.".into());
        return out;
    };
    let cfg_url = format!("{ANTSEED_GATEWAY_LOOPBACK_ROOT}/console/api/auth/config");
    match client.get(cfg_url).send().await {
        Ok(mut resp) if resp.status().is_success() => {
            out.reachable = true;
            if let Ok(bytes) =
                IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES).await
                && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
            {
                out.setup_complete = val
                    .get("setupComplete")
                    .or_else(|| val.get("setup_complete"))
                    .and_then(Value::as_bool);
            }
        }
        Ok(resp) => {
            out.reachable = true;
            out.detail = Some(format!(
                "Gateway answered HTTP {} on auth config.",
                resp.status().as_u16()
            ));
        }
        Err(_) => {
            out.detail = Some("Antseed Gateway is not running on 127.0.0.1:8379.".into());
            return out;
        }
    }
    let Some(key) = gateway_api_key.map(str::trim).filter(|k| !k.is_empty()) else {
        return out;
    };
    let key_url = format!("{ANTSEED_GATEWAY_LOOPBACK_ROOT}/v1/key");
    if let Ok(mut resp) = client.get(key_url).bearer_auth(key).send().await
        && resp.status().is_success()
        && let Ok(bytes) =
            IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES).await
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
    {
        let root = val.get("data").unwrap_or(&val);
        out.topup_enabled = root
            .get("topup_enabled")
            .or_else(|| root.get("topupEnabled"))
            .and_then(Value::as_bool);
        out.buyer_address = root
            .get("buyer_address")
            .or_else(|| root.pointer("/wallet/address"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let str_or_num = |ptr: &str| {
            root.pointer(ptr).and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
        };
        out.available_usd = str_or_num("/balance/available_usd");
        out.wallet_usd = str_or_num("/balance/wallet_usd");
    }
    out
}

async fn submit_signed_topup(
    client: &reqwest::Client,
    data_dir: &Path,
    gateway_api_key: &str,
    record: &mut AntseedPendingTopupRecord,
) -> Result<AntseedX402TopupOutcome, String> {
    let body = json!({ "amount_usd": record.amount_usd_display });
    let resp = match client
        .post(ANTSEED_GATEWAY_TOPUP_URL)
        .bearer_auth(gateway_api_key.trim())
        .header("payment-signature", &record.payment_signature_header)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            record.last_message = format!(
                "Lost contact with Antseed gateway while settling ({e}). Resume to resend the exact same signature."
            );
            let _ = save_pending_x402_topup(data_dir, record);
            return Ok(AntseedX402TopupOutcome::Pending {
                nonce_hex: record.nonce_hex.clone(),
                amount_usd: record.amount_usd_display.clone(),
                retry_after_secs: record.retry_after_secs.max(15),
                valid_before: record.valid_before,
                message: record.last_message.clone(),
            });
        }
    };

    let status = resp.status().as_u16();
    let headers = collect_headers(&resp);
    let mut resp = resp;
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Antseed gateway top-up response error: {e}"))?;

    if status == 200 {
        clear_pending_x402_topup(data_dir);
        let settled = parse_x402_settlement_response(&headers, &bytes);
        let parsed = serde_json::from_slice::<Value>(&bytes).ok();
        let data = parsed
            .as_ref()
            .and_then(|v| v.get("data"))
            .or(parsed.as_ref());
        let field = |k: &str| {
            data.and_then(|d| d.get(k))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        return Ok(AntseedX402TopupOutcome::Paid {
            topped_up_usd: settled
                .amount
                .unwrap_or_else(|| record.amount_usd_display.clone()),
            buyer_address: field("buyer_address").unwrap_or_else(|| record.pay_to.clone()),
            transaction: settled.transaction.unwrap_or_default(),
            payer: settled.payer.unwrap_or_else(|| record.payer.clone()),
            credits_available: field("credits_available")
                .unwrap_or_else(|| "within about a minute".into()),
        });
    }

    if status == 202 {
        let retry_after = parse_retry_after(&headers, &bytes);
        let (_, msg) = extract_gateway_error(&bytes);
        record.retry_after_secs = retry_after;
        record.last_message = if msg.is_empty() {
            "Payment was handed to Antseed seller relayers and has not landed yet. Resending the same payment is charged at most once."
                .into()
        } else {
            msg
        };
        let _ = save_pending_x402_topup(data_dir, record);
        return Ok(AntseedX402TopupOutcome::Pending {
            nonce_hex: record.nonce_hex.clone(),
            amount_usd: record.amount_usd_display.clone(),
            retry_after_secs: retry_after,
            valid_before: record.valid_before,
            message: record.last_message.clone(),
        });
    }

    if status == 402 {
        clear_pending_x402_topup(data_dir);
        let (code, raw_msg) = extract_gateway_error(&bytes);
        let (norm_code, message) = humanize_topup_error(&code, &raw_msg);
        return Ok(AntseedX402TopupOutcome::Refused {
            code: norm_code,
            message,
        });
    }

    if matches!(status, 400 | 401 | 403 | 501) {
        let (code, raw_msg) = extract_gateway_error(&bytes);
        let (norm_code, mut message) = humanize_topup_error(&code, &raw_msg);
        if status == 403 || status == 501 {
            clear_pending_x402_topup(data_dir);
        } else if status == 401 {
            message = format!(
                "{message} (Gateway key rejected; rotate/re-create key or wait for expiry to clear pending lock.)"
            );
        }
        return Ok(AntseedX402TopupOutcome::Refused {
            code: norm_code,
            message,
        });
    }

    let (_, raw_msg) = extract_gateway_error(&bytes);
    record.last_message = if raw_msg.is_empty() {
        format!(
            "Gateway answered HTTP {status}; payment status is still pending. Resume to recheck without double-charging."
        )
    } else {
        format!("Gateway HTTP {status}: {raw_msg}. Resume to recheck without double-charging.")
    };
    let _ = save_pending_x402_topup(data_dir, record);
    Ok(AntseedX402TopupOutcome::Pending {
        nonce_hex: record.nonce_hex.clone(),
        amount_usd: record.amount_usd_display.clone(),
        retry_after_secs: record.retry_after_secs.max(15),
        valid_before: record.valid_before,
        message: record.last_message.clone(),
    })
}

/// Executes a new decentralized x402 top-up against local `http://127.0.0.1:8379/v1/key/topup`
/// using Cloak's shared Base x402 primitive and existing EVM wallet, persisting the signed
/// authorization BEFORE wire dispatch so a retry or crash never signs a second nonce.
pub async fn execute_antseed_x402_topup(
    data_dir: &Path,
    gateway_api_key: &str,
    payer_address: &str,
    wallet_key: &WalletSigningKey,
    amount_raw: &str,
    expected_pay_to: Option<&str>,
) -> Result<AntseedX402TopupOutcome, String> {
    if let Some(pending) = read_pending_x402_topup_readonly(data_dir)? {
        let expired = unix_now_secs().is_ok_and(|now| {
            now > pending
                .valid_before
                .saturating_add(ANTSEED_X402_EXPIRY_GRACE_SECS)
        });
        return Err(if expired {
            concat!(
                "An earlier Antseed x402 top-up expired on Base. Click Clear Expired Pending ",
                "to verify its on-chain nonce status before starting a new top-up."
            )
            .into()
        } else {
            concat!(
                "An earlier Antseed x402 top-up is still pending confirmation. ",
                "Use Check / Resume Pending Top-Up so the same payment is never charged twice."
            )
            .into()
        });
    }
    let key = gateway_api_key.trim();
    if key.is_empty() {
        return Err(
            "Create a Cloak Antseed Gateway key (--allow-topup) before running an x402 top-up."
                .into(),
        );
    }
    let (amount_micro, amount_display) = parse_antseed_topup_usd(amount_raw)?;
    let client =
        build_strict_loopback_client(Some(Duration::from_secs(3)), Duration::from_secs(90))
            .map_err(|e| format!("Could not initialize loopback x402 client: {e}"))?;

    let mut challenge_resp = client
        .post(ANTSEED_GATEWAY_TOPUP_URL)
        .bearer_auth(key)
        .json(&json!({ "amount_usd": amount_display }))
        .send()
        .await
        .map_err(|_| {
            "Antseed Gateway is not reachable on 127.0.0.1:8379. Start Antseed Gateway first."
                .to_owned()
        })?;
    let status = challenge_resp.status().as_u16();
    let headers = collect_headers(&challenge_resp);
    let body = IntegrationHttp::read_bounded(&mut challenge_resp, MAX_GATEWAY_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Could not read gateway 402 challenge: {e}"))?;

    if status != 402 {
        let (code, raw_msg) = extract_gateway_error(&body);
        let (norm_code, message) = humanize_topup_error(&code, &raw_msg);
        return Ok(AntseedX402TopupOutcome::Refused {
            code: norm_code,
            message,
        });
    }

    let policy = X402ExactPolicy {
        expected_amount_micro_usd: Some(amount_micro),
        min_micro_usd: ANTSEED_X402_MIN_MICRO_USD,
        max_micro_usd: ANTSEED_X402_MAX_MICRO_USD,
        expected_pay_to,
        require_eip3009: true,
        min_timeout_secs: 120,
        max_timeout_secs: 300,
        clock_skew_secs: 30,
    };
    let terms = validate_exact_base_usdc_challenge(&headers, &body, &policy)?;
    let signed = sign_exact_base_usdc_payment(wallet_key, payer_address, terms, &policy)?;

    let mut record = AntseedPendingTopupRecord {
        schema_version: 1,
        nonce_hex: signed.transfer.nonce_hex,
        payer: signed.transfer.from,
        pay_to: signed.transfer.to,
        amount_micro_usd: amount_micro,
        amount_usd_display: amount_display,
        valid_after: signed.transfer.valid_after,
        valid_before: signed.transfer.valid_before,
        payment_signature_header: signed.payment_signature_header.as_str().to_owned(),
        created_at: Utc::now().to_rfc3339(),
        retry_after_secs: 15,
        last_message: "Submitted signed EIP-3009 payment to Antseed seller relayers.".into(),
    };
    save_pending_x402_topup(data_dir, &record)?;
    submit_signed_topup(&client, data_dir, key, &mut record).await
}

/// Resends the exact persisted `PAYMENT-SIGNATURE` from an in-flight `202 pending` or
/// interrupted top-up so Antseed's chain-verified `recall()` resolves it without double-charging.
pub async fn resume_pending_antseed_x402_topup(
    data_dir: &Path,
    gateway_api_key: &str,
) -> Result<AntseedX402TopupOutcome, String> {
    let key = gateway_api_key.trim();
    if key.is_empty() {
        return Err("Cloak Antseed Gateway key is missing.".into());
    }
    let Some(mut record) = read_pending_x402_topup_readonly(data_dir)? else {
        return Err("No pending Antseed x402 top-up to resume.".into());
    };
    let client =
        build_strict_loopback_client(Some(Duration::from_secs(3)), Duration::from_secs(90))
            .map_err(|e| format!("Could not initialize loopback x402 client: {e}"))?;
    submit_signed_topup(&client, data_dir, key, &mut record).await
}

/// Dev-only `/break-ui` preview fixture bundle for `Work -> Antseed -> Use` (`1=Empty`,
/// `2=One`, `3=WorstCase`), shared across desktop targets without bloating UI code.
#[derive(Debug, Clone)]
pub struct AntseedUsePreviewFixture {
    pub cli: crate::antseed_mcp::AntseedCliDetection,
    pub verifier: crate::antseed_mcp::AntseedVerifierStatus,
    pub empty_mode: bool,
    pub wallet_address: Option<String>,
    pub usdc_balance: Option<String>,
    pub deposits_available: Option<String>,
    pub deposits_reserved: Option<String>,
    pub deposit_summary: Option<String>,
    pub deposit_qr_uri: Option<String>,
    pub gateway: Option<AntseedGatewayProbe>,
    pub cloak_evm_wallets: Vec<crate::x402_exact::CloakEvmWalletOption>,
    pub pending_x402_topup: Option<AntseedPendingTopupSummary>,
    pub deposit_watch: Option<AntseedDepositWatchSnapshot>,
    pub ants_summary: Option<String>,
    pub try_ask: Option<crate::colony_transport::AntseedTryAskOutcome>,
    pub console_url: Option<String>,
    pub tx_url: Option<String>,
}

pub fn build_antseed_use_preview_fixture(mode_tag: u8) -> Option<AntseedUsePreviewFixture> {
    if mode_tag == 0 {
        return None;
    }
    let empty = mode_tag == 1;
    let worst = mode_tag >= 3;
    let cli = crate::antseed_mcp::AntseedCliDetection {
        cli_installed: !empty,
        cli_path: (!empty).then(|| "/usr/local/bin/antseed".into()),
        cli_version: (!empty).then(|| "0.1.289".into()),
        cli_meets_minimum: !empty,
        node_path: (!empty).then(|| "/usr/local/bin/node".into()),
        node_version: (!empty).then(|| "v22.14.0".into()),
        node_major: (!empty).then_some(22),
        node_meets_minimum: !empty,
        install_hint: "npm install -g @antseed/cli@latest".into(),
    };
    let verifier = crate::antseed_mcp::AntseedVerifierStatus {
        status: "aligned".into(),
        package: "@antseed/antseed-verifier".into(),
        pinned_version: Some("0.1.14".into()),
        installed_version: Some("0.1.14".into()),
        host_peer_version: Some("0.1.289".into()),
        plugins_dir: "~/.antseed/plugins".into(),
        repair_command: None,
        detail: None,
    };
    if empty {
        return Some(AntseedUsePreviewFixture {
            cli,
            verifier,
            empty_mode: true,
            wallet_address: None,
            usdc_balance: None,
            deposits_available: None,
            deposits_reserved: None,
            deposit_summary: None,
            deposit_qr_uri: None,
            gateway: None,
            cloak_evm_wallets: Vec::new(),
            pending_x402_topup: None,
            deposit_watch: None,
            ants_summary: None,
            try_ask: None,
            console_url: None,
            tx_url: None,
        });
    }
    let addr = "0x71c7656ec7ab88b098defb751b7401b5f6d8976f";
    let qr =
        build_antseed_deposit_qr_uri(addr, Some(if worst { 25_000_000 } else { 5_000_000 })).ok();
    let now = unix_now_secs().unwrap_or(1_798_000_000);
    let wallets = if worst {
        vec![
            crate::x402_exact::CloakEvmWalletOption {
                kind: "tempo".into(),
                address: "0x9999888877776666555544443333222211110000".into(),
                usdc_micro: Some(12_345_680_000),
            },
            crate::x402_exact::CloakEvmWalletOption {
                kind: "surplus".into(),
                address: "0x0000111122223333444455556666777788889999".into(),
                usdc_micro: Some(0),
            },
            crate::x402_exact::CloakEvmWalletOption {
                kind: "venice".into(),
                address: "👩🏽‍💻0xabcdef0123456789abcdef0123456789abcdef01".into(),
                usdc_micro: Some(1_500_000),
            },
        ]
    } else {
        vec![crate::x402_exact::CloakEvmWalletOption {
            kind: "tempo".into(),
            address: "0x42a9000000000000000000000000000000007e3b".into(),
            usdc_micro: Some(18_420_000),
        }]
    };
    let pending = worst.then(|| AntseedPendingTopupSummary {
        nonce_hex: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        payer: wallets[0].address.clone(),
        pay_to: addr.into(),
        amount_micro_usd: 25_000_000,
        amount_usd_display: "25".into(),
        valid_before: now + 185,
        created_at: "2026-12-25T20:00:00Z".into(),
        retry_after_secs: 15,
        last_message: "Handed to Antseed seller relayers on Base; awaiting block inclusion.".into(),
    });
    let tx = "0x1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";
    let tx_url = worst.then(|| format!("https://basescan.org/tx/{tx}"));
    let avail = if worst { "12345.68" } else { "5.00" };
    let bal = if worst { "99999.99" } else { "18.42" };
    Some(AntseedUsePreviewFixture {
        cli,
        verifier,
        empty_mode: false,
        wallet_address: Some(addr.into()),
        usdc_balance: Some(bal.into()),
        deposits_available: Some(avail.into()),
        deposits_reserved: Some(if worst { "104.25" } else { "0.00" }.into()),
        deposit_summary: Some("Authorized · Auto-sweep active".into()),
        deposit_qr_uri: qr,
        gateway: Some(AntseedGatewayProbe {
            reachable: true,
            base_url: "http://127.0.0.1:8379/v1".into(),
            console_url: "http://127.0.0.1:8379/console".into(),
            setup_complete: Some(true),
            key_configured: true,
            topup_enabled: Some(true),
            buyer_address: Some(addr.into()),
            available_usd: Some(avail.into()),
            wallet_usd: Some(bal.into()),
            detail: None,
        }),
        cloak_evm_wallets: wallets,
        pending_x402_topup: pending,
        deposit_watch: Some(AntseedDepositWatchSnapshot {
            watching: true,
            stage: if worst { 3 } else { 1 },
            stage_label: if worst {
                "Settling on Base"
            } else {
                "Watching Base"
            }
            .into(),
            detail: Some(if worst {
                "Seller relayer broadcast Base USDC sweep transaction.".into()
            } else {
                "Waiting for Base Mainnet USDC transfer.".into()
            }),
            tx_hash: worst.then(|| tx.into()),
            basescan_tx_url: tx_url.clone(),
            available_usd: Some(avail.into()),
            wallet_usd: Some(bal.into()),
        }),
        ants_summary: Some("Staked: 1,250 ANTS · Claimable: 42.5".into()),
        try_ask: worst.then(
            || crate::colony_transport::AntseedTryAskOutcome::DepositRequired {
                detail: "Base USDC buyer deposit is empty or too low for this model.".into(),
            },
        ),
        console_url: worst.then(|| "http://127.0.0.1:8379/console/setup?token=preview".into()),
        tx_url,
    })
}
