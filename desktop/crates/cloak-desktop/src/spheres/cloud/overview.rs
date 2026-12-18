//! Cloud & Credits Overview (`wallets`) + Virtualized Activity (`activity`) views.

use super::break_ui::{build_cloud_activity_events, build_rail_balances, build_spend_series};
use super::schema::{
    CloudProviderSchema, CloudTab, is_cloud_tab_allowed, tag_accent_hex, tag_marker,
};
use super::state::{
    CloudPostureStamp, CloudSphereGlobal, CloudUiState, LiveBridgeQuoteView, StampedNote,
    VaultDiskReport, discover_live_tor_proxy_in,
};
use crate::spheres::settings::SettingsAnchor;
use crate::state::gallery;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::TorSocksResolver;
use cloak_core::bridge::{
    ArcBridgeSnapshot, BridgeAsset, BridgeExecutionKind, CrossRailBridgePolicy,
    RelayBasePermitPayload, RelayBridgeQuote, is_valid_relay_request_id,
};
use cloak_core::cloud_usage::{
    ActivityRangeFilter, CloudActivityEvent, CloudUsageStatus, build_cloud_spend_analytics,
    format_cloud_activity_csv,
};
use cloak_core::credentials::{
    CredentialError, EncryptedCredentialStore, WalletSigningKey as SecretBuf,
};
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::provider_registry::{
    EvaluatedPrivacyTaxonomy, PrivacyTagMeta, provider_matches_tags,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::SpendPolicy;
use cloak_core::state::CURRENT_WALLET_TERMS_VERSION;
use cloak_core::storage::{
    SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
};
use cloak_core::trust_bundle::decode_standard_base64;
use cloak_core::vault::{VaultEnvelope, WalletKind, WalletRecoveryVault, is_valid_evm_address};
use cloak_desktop_service::ServiceSnapshot;
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, banner, btn, btn_pair, card_box, check_row, choice_btn,
    choice_strip, empty_group, end_truncate, format_usd_micros, grouped_rows, header_bar,
    human_plural, list_or_notice, metrics_rows, middle_truncate, pick, quiet_value, row_sub,
    row_wrap, scroll_pane, section_heading_sm, section_heading_xs, section_sub, selectable_mono,
    settings_group, vlist_flex_frame, vlist_row,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _,
    chart::BarChart,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const RELAY_QUOTE_ENDPOINT: &str = "https://api.relay.link/quote/v2";
const CIRCLE_IRIS_FEES_BASE: &str = "https://iris-api.circle.com/v2/burn/USDC/fees";
const BASE_USDC_ADDRESS: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
const TEMPO_USDCE_ADDRESS: &str = "0x20C000000000000000000000b9537d11c60E8b50";
const ZERO_ADDRESS: &str = "0x0000000000000000000000000000000000000000";
const QUOTE_SIM_ADDRESS: &str = "0x000000000000000000000000000000000000dEaD";
const MAX_BRIDGE_HTTP_BYTES: usize = 2 * 1024 * 1024;
const PERMIT_MAX_FUTURE_VALID_AFTER_SECS: u64 = 300;
const PERMIT_MAX_LIFETIME_SECS: u64 = 86_400;

fn redacted_error(error: impl std::fmt::Display) -> String {
    redact_diagnostic_text(&error.to_string())
}

macro_rules! read_bridge_body_bounded {
    ($resp:expr, $limit:expr) => {{
        async {
            let limit: usize = $limit;
            let too_large = "Bridge response exceeded 2 MiB safety limit.";
            if $resp.content_length().is_some_and(|n| n > limit as u64) {
                return Err(too_large.to_owned());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = $resp.chunk().await.map_err(redacted_error)? {
                if bytes.len().saturating_add(chunk.len()) > limit {
                    return Err(too_large.to_owned());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
        .await
    }};
}

fn pinned_relay_currency(asset: BridgeAsset) -> &'static str {
    match asset {
        BridgeAsset::ArcUsdc | BridgeAsset::EthereumEth => ZERO_ADDRESS,
        BridgeAsset::BaseUsdc => BASE_USDC_ADDRESS,
        BridgeAsset::TempoUsdce => TEMPO_USDCE_ADDRESS,
    }
}

fn is_zero_evm_address(addr: &str) -> bool {
    addr.eq_ignore_ascii_case(ZERO_ADDRESS)
}

fn is_valid_bytes32_hex(value: &str) -> bool {
    value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn json_u64(v: &Value, key: &str) -> Option<u64> {
    let f = v.get(key)?;
    f.as_u64()
        .or_else(|| f.as_str().and_then(|s| s.parse::<u64>().ok()))
}

fn ptr_str<'a>(v: &'a Value, path: &str, default: &'a str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).unwrap_or(default)
}

fn ptr_usd_str(v: &Value, path: &str, label: &str) -> Result<(String, f64), String> {
    let raw = match v.pointer(path) {
        None | Some(Value::Null) => "0",
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err(format!("Relay quote {label} must be a USD string.")),
    };
    let parsed = raw
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or_else(|| format!("Relay quote {label} is not a finite non-negative amount."))?;
    Ok((raw.to_owned(), parsed))
}

fn parse_relay_quote_v2(
    payload: &Value,
    origin: BridgeAsset,
    dest: BridgeAsset,
    expected_user: &str,
    expected_amount: &str,
) -> Result<RelayBridgeQuote, String> {
    let steps = payload
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("Relay quote response missing steps.")?;
    let step = steps.first().ok_or("Relay quote returned zero steps.")?;
    let request_id = step
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|id| is_valid_relay_request_id(id))
        .ok_or("Relay quote missing valid requestId.")?
        .to_owned();
    let data = step
        .pointer("/items/0/data")
        .ok_or("Relay quote item missing execution data.")?;

    let (execution_kind, deposit_address, base_permit) = if origin.is_gasless_origin() {
        let sign = data
            .get("sign")
            .ok_or("Relay Base permit quote missing EIP-712 sign payload.")?;
        let ptype = ptr_str(sign, "/primaryType", "");
        if ptype != "ReceiveWithAuthorization" {
            return Err(format!("Unexpected Relay permit primaryType '{ptype}'."));
        }
        let domain = sign
            .get("domain")
            .ok_or("Relay permit missing EIP-712 domain.")?;
        let verifying = ptr_str(domain, "/verifyingContract", "");
        if domain.get("chainId").and_then(Value::as_u64) != Some(BridgeAsset::BaseUsdc.chain_id())
            || !verifying.eq_ignore_ascii_case(BASE_USDC_ADDRESS)
        {
            return Err("Relay permit domain does not match Base USDC (chain 8453).".into());
        }
        let msg = sign
            .get("value")
            .ok_or("Relay permit missing EIP-712 value.")?;
        let from = ptr_str(msg, "/from", "");
        let to = ptr_str(msg, "/to", "");
        let value_str = msg
            .get("value")
            .and_then(Value::as_str)
            .ok_or("Relay permit missing value.")?;
        let valid_after = json_u64(msg, "validAfter").unwrap_or(0);
        let valid_before =
            json_u64(msg, "validBefore").ok_or("Relay permit missing validBefore.")?;
        let nonce = ptr_str(msg, "/nonce", "");
        if !from.eq_ignore_ascii_case(expected_user) {
            return Err("Relay permit signer mismatch (from != origin wallet).".into());
        }
        if !is_valid_evm_address(to) || is_zero_evm_address(to) {
            return Err("Relay permit recipient address is invalid.".into());
        }
        if value_str != expected_amount {
            return Err(format!(
                "Relay permit value mismatch: requested {expected_amount}, got {value_str}."
            ));
        }
        if !is_valid_bytes32_hex(nonce) {
            return Err("Relay permit nonce is invalid.".into());
        }
        let api = ptr_str(data, "/post/body/api", "swap");
        if api != "swap" && api != "bridge" {
            return Err(format!("Unsupported Relay permit api '{api}'."));
        }
        let now_secs = Utc::now().timestamp().max(0) as u64;
        if valid_before <= valid_after {
            return Err("Relay permit validBefore must exceed validAfter.".into());
        }
        if valid_before <= now_secs {
            return Err("Relay permit has already expired (validBefore <= now).".into());
        }
        if valid_after > now_secs.saturating_add(PERMIT_MAX_FUTURE_VALID_AFTER_SECS) {
            return Err("Relay permit validAfter is too far in the future.".into());
        }
        if valid_before.saturating_sub(now_secs) > PERMIT_MAX_LIFETIME_SECS {
            return Err("Relay permit validBefore exceeds 24h safety bound.".into());
        }
        (
            BridgeExecutionKind::BaseEip3009Permit,
            None,
            Some(RelayBasePermitPayload {
                to: to.to_owned(),
                value: value_str.to_owned(),
                valid_after,
                valid_before,
                nonce: nonce.to_owned(),
                api: api.to_owned(),
            }),
        )
    } else {
        let dep = step
            .get("depositAddress")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_valid_evm_address(s) && !is_zero_evm_address(s))
            .ok_or("Relay quote missing valid depositAddress.")?;
        (
            BridgeExecutionKind::DepositAddress,
            Some(dep.to_owned()),
            None,
        )
    };

    let currency = |key: &str, asset: BridgeAsset, label: &str| {
        let value = &payload["details"][key];
        let formatted = ptr_str(value, "/amountFormatted", "").to_owned();
        let symbol = ptr_str(value, "/currency/symbol", asset.symbol()).to_owned();
        ptr_usd_str(value, "/amountUsd", label).map(|(usd, _)| (formatted, symbol, usd))
    };
    let (amount_in_formatted, amount_in_symbol, amount_in_usd) =
        currency("currencyIn", origin, "input USD")?;
    let (amount_out_formatted, amount_out_symbol, amount_out_usd) =
        currency("currencyOut", dest, "output USD")?;
    let (relayer_fee_usd, relayer_fee_val) =
        ptr_usd_str(payload, "/fees/relayer/amountUsd", "relayer fee USD")?;
    let (gas_fee_usd, gas_fee_val) = ptr_usd_str(payload, "/fees/gas/amountUsd", "gas fee USD")?;
    if !(relayer_fee_val + gas_fee_val).is_finite() {
        return Err("Relay quote total fee USD overflows finite bounds.".to_owned());
    }
    Ok(RelayBridgeQuote {
        request_id,
        origin_chain_id: origin.chain_id(),
        destination_chain_id: dest.chain_id(),
        execution_kind,
        deposit_address,
        base_permit,
        amount_in_atomic: expected_amount.to_owned(),
        amount_in_formatted,
        amount_in_symbol,
        amount_in_usd,
        amount_out_formatted,
        amount_out_symbol,
        amount_out_usd,
        relayer_fee_usd,
        gas_fee_usd,
        time_estimate_seconds: payload
            .pointer("/details/timeEstimate")
            .and_then(Value::as_u64)
            .unwrap_or(5),
    })
}

fn wallet_address_for_bridge_asset(
    store: &EncryptedCredentialStore,
    asset: BridgeAsset,
) -> Option<String> {
    let kinds: &[WalletKind] = match asset {
        BridgeAsset::ArcUsdc => &[WalletKind::Arc],
        BridgeAsset::BaseUsdc => &[
            WalletKind::Venice,
            WalletKind::Surplus,
            WalletKind::OpenGradient,
        ],
        BridgeAsset::TempoUsdce => &[WalletKind::Tempo],
        BridgeAsset::EthereumEth => &[WalletKind::Imd, WalletKind::Arkhai],
    };
    kinds
        .iter()
        .find_map(|&k| store.wallet_address_for_kind(k))
        .filter(|a| is_valid_evm_address(a) && !is_zero_evm_address(a))
        .map(str::to_owned)
}

fn lookup_bridge_addresses_readonly(
    data_dir: &Path,
    origin: BridgeAsset,
    dest: BridgeAsset,
) -> (String, String, bool) {
    let path = data_dir.join("credentials.enc");
    let store = EncryptedCredentialStore::open_existing(&path, SecretStore::new(data_dir)).ok();
    let [user, recipient] = [origin, dest].map(|asset| {
        store
            .as_ref()
            .and_then(|s| wallet_address_for_bridge_asset(s, asset))
    });
    let ready = user.is_some() && recipient.is_some();
    (
        user.unwrap_or_else(|| QUOTE_SIM_ADDRESS.into()),
        recipient.unwrap_or_else(|| QUOTE_SIM_ADDRESS.into()),
        ready,
    )
}

fn parse_circle_iris_fast_fee_bps(iris_val: &Value) -> Option<u64> {
    let entry = if let Some(arr) = iris_val.as_array() {
        arr.iter()
            .find(|v| v.get("finalityThreshold").and_then(Value::as_u64) == Some(1000))
            .or_else(|| arr.first())?
    } else {
        iris_val
    };
    let raw = entry.get("minimumFee").or_else(|| entry.get("feeBps"))?;
    raw.as_u64().or_else(|| {
        raw.as_f64()
            .filter(|f| f.is_finite() && *f >= 0.0 && *f <= (u64::MAX as f64))
            .map(|f| f.round() as u64)
    })
}

async fn fetch_live_bridge_quote(
    data_dir: PathBuf,
    route: (BridgeAsset, BridgeAsset),
    amount_preset: &'static str,
    spend_policy: SpendPolicy,
    via_tor: bool,
    tor_proxy: Option<String>,
    stamp: CloudPostureStamp,
) -> Result<LiveBridgeQuoteView, String> {
    let (origin, dest) = route;
    if stamp.offline || stamp.effective_profile != SecurityProfile::PrivateCloud {
        return Err(
            "Cross-rail bridge quotes require Private cloud with Offline Session off.".into(),
        );
    }
    if origin == dest {
        return Err("Choose two different networks to bridge between.".into());
    }
    // Reject disallowed routes before looking up or sending either wallet address.
    if spend_policy.enabled {
        for asset in [origin, dest] {
            if !spend_policy.allowed_networks.contains(&asset.network_id()) {
                return Err(
                    cloak_core::bridge::CrossRailBridgeViolation::NetworkBlocked(
                        asset.network_id(),
                    )
                    .to_string(),
                );
            }
        }
    }
    let amount_atomic = origin
        .parse_atomic_amount(amount_preset)
        .ok_or_else(|| format!("Invalid bridge amount '{amount_preset}'."))?;
    let (user_addr, recipient_addr, wallet_ready) =
        lookup_bridge_addresses_readonly(&data_dir, origin, dest);
    let use_permit = origin.is_gasless_origin();
    let body = json!({
        "user": user_addr,
        "recipient": recipient_addr,
        "refundTo": user_addr,
        "originChainId": origin.chain_id(),
        "destinationChainId": dest.chain_id(),
        "originCurrency": pinned_relay_currency(origin),
        "destinationCurrency": pinned_relay_currency(dest),
        "amount": amount_atomic,
        "tradeType": "EXACT_INPUT",
        "usePermit": use_permit,
        "useDepositAddress": !use_permit,
    });

    let tor = TorSocksResolver::new(tor_proxy);
    let client = tor.build_http_client(
        via_tor,
        Duration::from_secs(12),
        Some("Regents-Cloak-Desktop/1.0"),
        "Start Tor before requesting cross-rail quotes over Tor (clearnet fallback blocked).",
        |e| e,
        |e| redact_diagnostic_text(&e),
    )?;
    let mut resp = client
        .post(RELAY_QUOTE_ENDPOINT)
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Relay.link unreachable: {}", redacted_error(e)))?;
    let status = resp.status().as_u16();
    let bytes = read_bridge_body_bounded!(resp, MAX_BRIDGE_HTTP_BYTES)?;
    let payload: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("Relay.link returned unreadable response (HTTP {status})."))?;
    if !(200..300).contains(&status) {
        let msg = payload
            .get("message")
            .and_then(Value::as_str)
            .map(redact_diagnostic_text)
            .unwrap_or_else(|| format!("Relay.link quote failed with HTTP {status}."));
        return Err(format!(
            "Relay.link HTTP {status}: {}",
            end_truncate(&msg, 140)
        ));
    }
    let quote = parse_relay_quote_v2(&payload, origin, dest, &user_addr, &amount_atomic)?;
    let policy_violation = CrossRailBridgePolicy::validate(
        SecurityProfile::PrivateCloud,
        &spend_policy,
        origin,
        dest,
        &recipient_addr,
        &quote,
    )
    .err()
    .map(|e| e.to_string());

    let mut circle_cctp_fee_bps = None;
    let cctp_domain = |asset: BridgeAsset| match asset {
        BridgeAsset::ArcUsdc => Some(26u32),
        BridgeAsset::BaseUsdc => Some(6u32),
        _ => None,
    };
    if let (Some(src), Some(dst)) = (cctp_domain(origin), cctp_domain(dest)) {
        let iris_url = format!("{CIRCLE_IRIS_FEES_BASE}/{src}/{dst}");
        if let Ok(mut iris_resp) = client
            .get(&iris_url)
            .header("Accept", "application/json")
            .send()
            .await
            && iris_resp.status().as_u16() == 200
            && let Ok(iris_bytes) = read_bridge_body_bounded!(iris_resp, 256 * 1024)
            && let Ok(iris_val) = serde_json::from_slice::<Value>(&iris_bytes)
        {
            circle_cctp_fee_bps = parse_circle_iris_fast_fee_bps(&iris_val);
        }
    }

    Ok(LiveBridgeQuoteView {
        quote,
        circle_cctp_fee_bps,
        policy_violation,
        wallet_ready,
        via_tor,
        stamp,
    })
}

/// Side-effect-free read of `<data_dir>/wallet/arc-bridge-journal.json` (never quarantines/mutates).
fn inspect_arc_bridge_journal_readonly(data_dir: &Path) -> (usize, Option<String>) {
    let path = data_dir.join("wallet").join("arc-bridge-journal.json");
    match read_bounded_regular_file_if_present(&path, 2 * 1024 * 1024, "arc-bridge-journal.json") {
        Ok(None) => (0, None),
        Ok(Some(bytes)) => match serde_json::from_slice::<ArcBridgeSnapshot>(&bytes) {
            Ok(snap) => (snap.pending_cctp_burns.len(), None),
            Err(_) => (
                0,
                Some("arc-bridge-journal.json is unreadable or corrupt on disk.".into()),
            ),
        },
        Err(e) => (
            0,
            Some(format!(
                "arc-bridge-journal.json skipped: {}",
                redacted_error(e)
            )),
        ),
    }
}

/// Vault fields require canonical padded Base64. The shared decoder otherwise strips whitespace.
fn validate_std_base64_len(raw: &str, exact: Option<usize>, min_len: usize) -> bool {
    !raw.bytes().any(|b| b.is_ascii_whitespace())
        && decode_standard_base64(raw)
            .is_ok_and(|bytes| exact.map_or(bytes.len() >= min_len, |len| bytes.len() == len))
}

fn inspect_cloakvault_file_structural(path: &Path) -> Result<(), String> {
    let bytes = read_bounded_regular_file_if_present(
        path,
        WalletRecoveryVault::MAX_VAULT_BYTES as u64,
        "cloakvault",
    )
    .map_err(redacted_error)?
    .ok_or_else(|| "file disappeared during scan".to_owned())?;
    let env: VaultEnvelope =
        serde_json::from_slice(&bytes).map_err(|_| "invalid JSON envelope".to_owned())?;
    if env.format != WalletRecoveryVault::FORMAT_NAME {
        return Err(format!("unexpected format '{}'", env.format));
    }
    if env.version != WalletRecoveryVault::CURRENT_VERSION {
        return Err(format!("unsupported version {}", env.version));
    }
    if env.kdf != WalletRecoveryVault::KDF_NAME {
        return Err(format!("unsupported KDF '{}'", env.kdf));
    }
    if !(WalletRecoveryVault::MIN_ROUNDS..=WalletRecoveryVault::MAX_ROUNDS).contains(&env.rounds) {
        return Err(format!("KDF rounds {} out of range", env.rounds));
    }
    if !validate_std_base64_len(&env.salt_base64, Some(32), 32) {
        return Err("corrupt saltBase64 (expected 32 bytes)".into());
    }
    if !validate_std_base64_len(&env.ciphertext_base64, None, 28) {
        return Err("corrupt ciphertextBase64 (truncated nonce/tag)".into());
    }
    Ok(())
}

/// Strictly side-effect-free, symlink-safe disk inspection of `credentials.enc` and all
/// `*.cloakvault` envelopes inside `<data_dir>`, `backups/`, and `wallet/`.
fn inspect_vault_and_backups_readonly(data_dir: &Path) -> VaultDiskReport {
    let mut valid_envelopes = 0usize;
    let mut corrupt_envelopes = 0usize;
    let mut symlink_refused = 0usize;
    let mut corrupt_details = Vec::new();

    for dir in [
        data_dir.to_path_buf(),
        data_dir.join("backups"),
        data_dir.join("wallet"),
    ] {
        let Ok(dmeta) = std::fs::symlink_metadata(&dir) else {
            continue;
        };
        if dmeta.file_type().is_symlink() {
            symlink_refused += 1;
            corrupt_details.push(format!("{}: symlink directory refused", dir.display()));
            continue;
        }
        if !dmeta.file_type().is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten().take(256) {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("cloakvault"))
            {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive.cloakvault");
            let result = match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    symlink_refused += 1;
                    corrupt_details.push(format!("{name}: symlink refused"));
                    continue;
                }
                Ok(meta) if !meta.is_file() => Err("non-regular file".into()),
                Ok(_) => inspect_cloakvault_file_structural(&path),
                Err(e) => Err(redacted_error(e)),
            };
            match result {
                Ok(()) => valid_envelopes += 1,
                Err(reason) => {
                    corrupt_envelopes += 1;
                    corrupt_details.push(format!("{name}: {reason}"));
                }
            }
        }
    }

    let mut report = VaultDiskReport {
        scanned_dir: data_dir.display().to_string(),
        valid_envelopes,
        corrupt_envelopes,
        symlink_refused,
        keystore_status:
            "No credentials.enc on disk yet (create a wallet or save an API key first)".into(),
        keystore_corrupt: false,
        local_wallet_count: 0,
        configured_key_count: 0,
        corrupt_details,
    };
    if let Err(msg) = inspect_keystore(data_dir, &mut report) {
        report
            .corrupt_details
            .push(format!("credentials.enc: {msg}"));
        report.keystore_status = msg;
        report.keystore_corrupt = true;
    }
    report
}

fn inspect_keystore(data_dir: &Path, report: &mut VaultDiskReport) -> Result<(), String> {
    let path = data_dir.join("credentials.enc");
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Keystore unreadable: {}", redacted_error(e))),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            report.symlink_refused += 1;
            report
                .corrupt_details
                .push("credentials.enc: symlink or non-regular file refused".into());
            report.keystore_status =
                "Refused: credentials.enc is a symlink or non-regular file".into();
            report.keystore_corrupt = true;
            return Ok(());
        }
        Ok(_) => {}
    }
    let Some(bytes) = EncryptedCredentialStore::read_sealed_if_present(&path)
        .map_err(|e| format!("Keystore rejected: {}", redacted_error(e)))?
    else {
        return Ok(());
    };
    let backing = SecretStore::envelope_backing(&bytes).map_or("Unknown", |b| b.label());
    let store =
        EncryptedCredentialStore::open_from_bytes(&path, SecretStore::new(data_dir), &bytes)
            .map_err(|e| format!("Keystore locked or corrupt: {}", redacted_error(e)))?;
    report.keystore_status = format!("Readable ({backing})");
    report.local_wallet_count = store.list_wallets().len();
    report.configured_key_count = store.configured_provider_ids().len();
    Ok(())
}

fn with_locked_credentials<T>(
    data_dir: &Path,
    action: impl FnOnce(&mut EncryptedCredentialStore) -> Result<T, CredentialError>,
) -> Result<T, String> {
    let cred_path = data_dir.join("credentials.enc");
    reject_symlink_path(&cred_path).map_err(redacted_error)?;
    cloak_core::storage::with_file_lock(&cred_path, || {
        let mut store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(data_dir))?;
        action(&mut store)
    })
    .map_err(redacted_error)
}

fn verify_cloakvault_bytes(bytes: &[u8], passphrase: &str) -> Result<String, String> {
    let payload = EncryptedCredentialStore::inspect_cloakvault_bytes(bytes, passphrase)
        .map_err(redacted_error)?;
    let wallets: Vec<String> = payload
        .entries
        .iter()
        .map(|e| format!("{} ({})", e.kind.title(), middle_truncate(&e.address, 14)))
        .collect();
    Ok(format!(
        "Decrypted & verified {} (exported {}): {}",
        human_plural(payload.entries.len(), "wallet", "wallets"),
        payload.exported_at.format("%Y-%m-%d %H:%M UTC"),
        end_truncate(&wallets.join(", "), 140)
    ))
}

fn bridge_amounts(q: &RelayBridgeQuote) -> String {
    format!(
        "{} {} -> {} {}",
        q.amount_in_formatted, q.amount_in_symbol, q.amount_out_formatted, q.amount_out_symbol
    )
}

fn privacy_tag_label(meta: &PrivacyTagMeta) -> String {
    format!("{} {}", tag_marker(meta.id), meta.label)
}

pub(super) fn render_privacy_tag_chip(meta: &PrivacyTagMeta, dark: bool) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(rgb(tag_accent_hex(meta, dark)))
        .text_xs()
        .child(privacy_tag_label(meta))
}

#[derive(IntoElement)]
struct ProviderGallery {
    owner: WeakEntity<WorkspaceWindow>,
    generation: u64,
    allowed_count: usize,
    tags_active: bool,
    tags: Stateful<Div>,
    cards: Vec<(String, Stateful<Div>)>,
}

impl RenderOnce for ProviderGallery {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (filter, search) = cloak_ui_kit::gallery_search(
            "cloud-provider-filter",
            "Filter providers",
            self.generation,
            window,
            cx,
        );
        let query = filter.read(cx).value().trim().to_lowercase();
        let cards: Vec<_> = self
            .cards
            .into_iter()
            .filter_map(|(text, card)| text.contains(&query).then_some(card))
            .collect();
        let filtered = self.tags_active || !query.is_empty();
        let count = if filtered {
            format!("{} of {}", cards.len(), self.allowed_count)
        } else {
            cards.len().to_string()
        };
        let bar = cloak_ui_kit::wrap_bar()
            .justify_between()
            .child(section_heading_sm(format!("Cloud Providers · {count}")))
            .child(search);
        let tags = self.tags.when(filtered, |row| {
            row.child(act_btn(
                "cloud-clear-tag-filters",
                "Clear filters",
                Btn::Ghost,
                move |_, w, cx| {
                    filter.update(cx, |s, cx| s.set_value("", w, cx));
                    let _ = self.owner.update(cx, |ws, cx| {
                        ws.update_cloud_ui(cx, |st| st.selected_tags.clear())
                    });
                },
            ))
        });
        let grid = if cards.is_empty() {
            empty_group(
                "cloud-provider-gallery-empty",
                "No providers match. Try a different name or clear the filters.",
                cx,
            )
            .into_any_element()
        } else {
            cloak_ui_kit::GalleryGrid {
                id: "cloud-provider-gallery",
                min: 190.,
                max: 260.,
                gap: 10.,
                cards,
            }
            .into_any_element()
        };
        cloak_ui_kit::col()
            .gap(px(10.))
            .child(bar)
            .child(tags)
            .child(grid)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VaultAction {
    Export,
    Import,
    Verify,
}

impl VaultAction {
    fn needs_terms(self) -> bool {
        self != Self::Verify
    }
}

impl CloudUiState {
    fn vault_inputs(&self) -> [Option<Entity<InputState>>; 2] {
        [
            self.vault_passphrase_input.clone(),
            self.vault_confirm_input.clone(),
        ]
    }

    fn begin_vault_operation(&mut self, note: String) -> u64 {
        self.vault_op_gen = self.vault_op_gen.saturating_add(1);
        self.vault_busy = true;
        self.vault_status_note = Some(note);
        self.vault_op_gen
    }

    fn bridge_stamp(&self, session: &ServiceSnapshot) -> CloudPostureStamp {
        self.live_stamp(
            session.policy_epoch,
            session.service_generation,
            session.security_profile,
            session.offline_session_enforced,
            session.tor_available,
        )
    }

    fn cancel_bridge_quote(&mut self) {
        self.bridge_quote_abort.abort_now();
        self.bridge_quote_gen = self.bridge_quote_gen.saturating_add(1);
        self.bridge_quote_busy = false;
        self.bridge_status_note = None;
    }

    fn invalidate_bridge_quote(&mut self) {
        self.cancel_bridge_quote();
        self.bridge_live_quote = None;
    }
}

impl WorkspaceWindow {
    fn overview_ui_mut<'a>(&self, cx: &'a mut App) -> &'a mut CloudUiState {
        cx.default_global::<CloudSphereGlobal>()
            .entry_mut(&self.window_id)
    }

    fn cloud_overview_session(&self, cx: &App) -> Option<ServiceSnapshot> {
        let session = self.session.read(cx);
        if session.locked || self.is_any_break_ui_active(cx) {
            return None;
        }
        self.service
            .snapshot()
            .ok()
            .filter(|s| !s.locked && s.service_generation == session.service_generation)
    }

    fn trigger_bridge_journal_scan(&self, cx: &mut Context<Self>) {
        if !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        let data_dir = self.service.data_dir();
        let st = self.overview_ui_mut(cx);
        st.bridge_journal_loaded = true;
        st.bridge_journal_gen = st.bridge_journal_gen.saturating_add(1);
        let gen_id = st.bridge_journal_gen;
        cx.spawn(async move |weak, cx| {
            let (burns, note) = cx
                .background_executor()
                .spawn(async move { inspect_arc_bridge_journal_readonly(&data_dir) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !this.service.snapshot().is_ok_and(|s| !s.locked) {
                    return;
                }
                let st = this.overview_ui_mut(cx);
                if st.bridge_journal_gen != gen_id {
                    return;
                }
                st.bridge_pending_burns_count = burns;
                st.bridge_journal_note = note;
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_live_bridge_quote(&self, cx: &mut Context<Self>) {
        self.ensure_cloud_session_observer(cx);
        let Some(sess) = self.cloud_overview_session(cx) else {
            return;
        };
        if sess.offline_session_enforced || sess.security_profile != SecurityProfile::PrivateCloud {
            return;
        }
        let st = self.overview_ui_mut(cx);
        let (origin, dest) = (st.bridge_origin, st.bridge_dest);
        let via_tor = st.token_tor;
        if !st.terms_accepted || origin == dest || (via_tor && !sess.tor_available) {
            return;
        }
        let amount_preset = st.bridge_amount_preset;
        let live = st.bridge_stamp(&sess);
        st.invalidate_bridge_quote();
        st.bridge_quote_busy = true;
        st.bridge_status_note = Some(StampedNote {
            text: format!(
                "Fetching live Relay.link quote ({amount_preset} {} -> {})…",
                origin.short_label(),
                dest.short_label(),
            ),
            stamp: live,
        });
        let op_gen = st.bridge_quote_gen;
        let abort_slot = st.bridge_quote_abort.clone();
        cx.notify();

        let data_dir = self.service.data_dir();
        let policy = self.service.door_gateway_spend_policy();
        let tor_proxy = discover_live_tor_proxy_in(&data_dir, live.tor_available);
        let join = self.service.runtime_bridge().spawn(fetch_live_bridge_quote(
            data_dir,
            (origin, dest),
            amount_preset,
            policy.clone(),
            via_tor,
            tor_proxy,
            live,
        ));
        let ah = join.abort_handle();
        abort_slot.arm(move || ah.abort());

        cx.spawn(async move |weak, cx| {
            let Ok(res) = join.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                let session = this.cloud_overview_session(cx);
                let st = this.overview_ui_mut(cx);
                if st.bridge_quote_gen != op_gen {
                    return;
                }
                st.bridge_quote_abort.disarm();
                st.bridge_quote_busy = false;
                st.bridge_status_note = None;
                let Some(s) = session else {
                    return cx.notify();
                };
                let now_live = st.bridge_stamp(&s);
                if now_live != live
                    || !st.terms_accepted
                    || st.token_tor != via_tor
                    || st.bridge_origin != origin
                    || st.bridge_dest != dest
                    || st.bridge_amount_preset != amount_preset
                    || this.service.door_gateway_spend_policy() != policy
                {
                    return cx.notify();
                }
                let text = match &res {
                    Ok(view) => match &view.policy_violation {
                        Some(viol) => format!("Bridge quote blocked by policy: {viol}"),
                        None => {
                            let q = &view.quote;
                            format!(
                                "Live quote: {} (~${} · total fee ${:.2} · ~{}s).",
                                bridge_amounts(q),
                                q.amount_out_usd,
                                q.total_fee_usd(),
                                q.time_estimate_seconds,
                            )
                        }
                    },
                    Err(err) => format!("Bridge quote unavailable: {err}"),
                };
                st.bridge_live_quote = res.ok();
                st.bridge_status_note = Some(StampedNote {
                    text,
                    stamp: now_live,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_vault_disk_inspect(&self, cx: &mut Context<Self>) {
        self.ensure_cloud_session_observer(cx);
        let Some(session) = self.cloud_overview_session(cx) else {
            return;
        };
        let generation = session.service_generation;
        self.trigger_bridge_journal_scan(cx);
        let data_dir = self.service.data_dir();
        let op_gen = self
            .overview_ui_mut(cx)
            .begin_vault_operation("Scanning disk for .cloakvault archives and keystore…".into());
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let report = cx
                .background_executor()
                .spawn(async move { inspect_vault_and_backups_readonly(&data_dir) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let unlocked = this.cloud_overview_session(cx).is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if st.vault_op_gen != op_gen {
                    return;
                }
                st.vault_busy = false;
                if !unlocked {
                    st.vault_status_note = None;
                    return cx.notify();
                }
                st.vault_status_note = Some(format!(
                    "Disk inspect: {} valid, {} corrupt, {} symlink refused · Keystore: {} ({}, {}).",
                    report.valid_envelopes,
                    report.corrupt_envelopes,
                    report.symlink_refused,
                    report.keystore_status,
                    human_plural(report.local_wallet_count, "wallet", "wallets"),
                    human_plural(report.configured_key_count, "API key", "API keys"),
                ));
                st.vault_disk_report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    fn focus_vault_passphrase(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let existing = self.overview_ui_mut(cx).vault_passphrase_input.clone();
        let input = existing.unwrap_or_else(|| {
            let [passphrase, confirm] = [
                "Recovery passphrase (12+ characters)…",
                "Confirm recovery passphrase (for export)…",
            ]
            .map(|hint| {
                cx.new(|cx| cloak_ui_kit::capped_input(window, cx, hint, 256).masked(true))
            });
            let st = self.overview_ui_mut(cx);
            st.vault_passphrase_input = Some(passphrase.clone());
            st.vault_confirm_input = Some(confirm);
            passphrase
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn clear_vault_passphrase_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = self.overview_ui_mut(cx).vault_inputs();
        for input in inputs.into_iter().flatten() {
            input.update(cx, |s, cx| {
                s.set_value(String::new(), window, cx);
                s.set_masked(true, window, cx);
            });
        }
    }

    fn trigger_vault_picker(
        &self,
        action: VaultAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_cloud_session_observer(cx);
        let Some(session) = self.cloud_overview_session(cx) else {
            self.clear_vault_passphrase_inputs(window, cx);
            return;
        };
        let generation = session.service_generation;
        let st = self.overview_ui_mut(cx);
        let terms = st.terms_accepted;
        let [input, confirm] = st.vault_inputs();
        let pass = SecretBuf::new(
            input
                .map(|i| i.read(cx).value().to_string())
                .unwrap_or_default(),
        );
        let matches = action != VaultAction::Export
            || confirm.is_some_and(|i| i.read(cx).value().as_str() == pass.as_str());
        self.clear_vault_passphrase_inputs(window, cx);
        let needs_terms = action.needs_terms();
        let problem = if needs_terms && !terms {
            Some("Accept the self-custody terms before exporting or importing wallets.".into())
        } else if action == VaultAction::Export
            && pass.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
        {
            Some(format!(
                "Use a recovery passphrase of at least {} characters.",
                WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
            ))
        } else if !matches {
            Some("Recovery passphrase and confirmation do not match.".into())
        } else if pass.trim().is_empty() {
            Some("Enter the archive passphrase before selecting a .cloakvault file.".into())
        } else {
            None
        };
        if let Some(message) = problem {
            return self.update_cloud_ui(cx, |st| st.vault_status_note = Some(message));
        }

        let data_dir = self.service.data_dir();
        let prompt = match action {
            VaultAction::Export => "Choose a destination for your encrypted .cloakvault archive",
            VaultAction::Import => "Select .cloakvault archive to import",
            VaultAction::Verify => "Select .cloakvault archive to decrypt & verify",
        };
        let selection = if action == VaultAction::Export {
            let dir = data_dir.join("backups");
            if reject_symlink_path(&dir)
                .and_then(|()| make_owner_only_dir(&dir))
                .is_err()
            {
                return self.update_cloud_ui(cx, |st| {
                    st.vault_status_note = Some(
                        "Could not prepare the private backup folder. Check folder permissions."
                            .into(),
                    );
                });
            }
            let suggested = format!("cloak-recovery-{}.cloakvault", Utc::now().format("%Y%m%d"));
            let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
            cx.spawn(async move |_, _| rx.await.ok().and_then(Result::ok))
        } else {
            let rx = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(prompt.into()),
            });
            cx.spawn(async move |_, _| {
                rx.await
                    .ok()
                    .and_then(Result::ok)
                    .map(|paths| paths.and_then(|mut v| v.pop()))
            })
        };
        let pass_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(pass)));
        let op_gen = {
            let st = self.overview_ui_mut(cx);
            if let Some(prev) = st.pending_vault_passphrase.replace(pass_slot.clone())
                && let Ok(mut g) = prev.lock()
            {
                *g = None;
            }
            st.begin_vault_operation(format!("{prompt}…"))
        };
        cx.notify();

        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let selected = selection.await;
            let pass = pass_slot.lock().ok().and_then(|mut g| g.take());
            let ready = weak.update(cx, |this, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if st.vault_op_gen != op_gen {
                    return None;
                }
                st.pending_vault_passphrase = None;
                let note = match (selected, pass) {
                    _ if !unlocked || (needs_terms && !st.terms_accepted) => {
                        "Operation cancelled because the session changed."
                    }
                    (Some(Some(path)), Some(pass)) => return Some((path, pass)),
                    (None, _) => "Could not open the file picker. Try again.",
                    _ => "Archive selection cancelled.",
                };
                st.vault_busy = false;
                st.vault_status_note = Some(note.into());
                cx.notify();
                None
            });
            let Ok(Some((path, pass))) = ready else {
                return;
            };

            // Reload after a successful import even if the window closes during the write.
            let reload_tx = (action == VaultAction::Import).then(|| {
                let (tx, rx) = smol::channel::bounded::<()>(1);
                let service = svc.clone();
                cx.background_executor()
                    .spawn(async move {
                        if rx.recv().await.is_ok() {
                            service.door_gateway_reload_credentials();
                        }
                    })
                    .detach();
                tx
            });
            let res: Result<(String, Option<VaultDiskReport>), String> = cx
                .background_executor()
                .spawn(async move {
                    if !svc
                        .snapshot()
                        .is_ok_and(|s| !s.locked && s.service_generation == generation)
                    {
                        return Err("Operation cancelled because the session changed.".into());
                    }
                    let message = match action {
                        VaultAction::Export => {
                            reject_symlink_path(&path).map_err(redacted_error)?;
                            let sum = with_locked_credentials(&data_dir, |store| {
                                store.export_cloakvault(pass.as_str(), &path)
                            })?;
                            format!(
                                "{} (sha256:{}… · 0600 atomic write).",
                                sum.summary, sum.sha256_prefix
                            )
                        }
                        VaultAction::Import | VaultAction::Verify => {
                            let bytes = EncryptedCredentialStore::read_cloakvault(&path)
                                .map_err(redacted_error)?;
                            if action == VaultAction::Verify {
                                return Ok((verify_cloakvault_bytes(&bytes, pass.as_str())?, None));
                            }
                            let sum = with_locked_credentials(&data_dir, |store| {
                                store.import_cloakvault_bytes(&bytes, pass.as_str())
                            })?;
                            if sum.imported_count > 0
                                && let Some(tx) = reload_tx
                            {
                                let _ = tx.try_send(());
                            }
                            format!(
                                "Imported {} ({} duplicate(s) skipped) into encrypted SecretStore.",
                                human_plural(sum.imported_count, "wallet", "wallets"),
                                sum.skipped_duplicates
                            )
                        }
                    };
                    drop(pass);
                    Ok((message, Some(inspect_vault_and_backups_readonly(&data_dir))))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if st.vault_op_gen != op_gen {
                    return;
                }
                st.vault_busy = false;
                if !unlocked || (needs_terms && !st.terms_accepted) {
                    st.vault_status_note = None;
                    return cx.notify();
                }
                let ok_import = action == VaultAction::Import && res.is_ok();
                st.vault_status_note = Some(match res {
                    Ok((msg, report)) => {
                        if let Some(report) = report {
                            st.vault_disk_report = Some(report);
                        }
                        msg
                    }
                    Err(err) => {
                        let label = match action {
                            VaultAction::Export => "Export",
                            VaultAction::Import => "Import",
                            VaultAction::Verify => "Verification",
                        };
                        format!("{label} failed: {err}")
                    }
                });
                cx.notify();
                if ok_import {
                    this.trigger_cloud_vault_scan(true, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn render_cloud_overview(
        &self,
        ui: &CloudUiState,
        schemas: &[CloudProviderSchema],
        taxonomy: &EvaluatedPrivacyTaxonomy,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_cloud_session_observer(cx);
        if !ui.bridge_journal_loaded && !self.is_any_break_ui_active(cx) {
            self.trigger_bridge_journal_scan(cx);
        }
        let now = Utc::now();
        let break_mode = self.break_ui_mode(cx);
        let rails = build_rail_balances(break_mode);
        let events = build_cloud_activity_events(break_mode);
        let analytics = build_cloud_spend_analytics(&events, ui.analytics_range, None, now);
        let chart_points = build_spend_series(&events, ui.analytics_range, now);
        let dark = cx.theme().is_dark();

        let selected_vec: Vec<_> = ui.selected_tags.iter().copied().collect();
        let available = |schema: &&CloudProviderSchema| {
            let tab = CloudTab::Provider(schema.key);
            is_cloud_tab_allowed(tab, stamp.effective_profile, stamp.offline)
        };
        let mut filtered: Vec<_> = schemas.iter().filter(available).collect();
        let allowed_count = filtered.len();
        filtered.retain(|s| provider_matches_tags(&s.modes, &selected_vec));
        let weak_range = cx.weak_entity();
        let range_controls = btn_pair(
            choice_strip(
                "range",
                &[
                    (ActivityRangeFilter::Today, "Today"),
                    (ActivityRangeFilter::SevenDays, "7d"),
                    (ActivityRangeFilter::ThirtyDays, "30d"),
                    (ActivityRangeFilter::All, "All"),
                ],
                ui.analytics_range,
                move |rng, _, cx| {
                    let _ = weak_range.update(cx, |this, cx| {
                        this.update_cloud_ui(cx, |st| st.analytics_range = rng)
                    });
                },
            ),
            act_btn(
                "cloud-export-csv-preview",
                "Export CSV",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.update_cloud_ui(cx, |st| {
                        st.csv_export_preview_open = !st.csv_export_preview_open;
                    });
                }),
            ),
        )
        .gap_1()
        .into_any_element();

        let tags = row_wrap()
            .id("cloud-privacy-taxonomy-bar")
            .w_full()
            .min_w_0()
            .children(taxonomy.tags.iter().map(|meta| {
                let (tag, active) = (meta.id, ui.selected_tags.contains(&meta.id));
                div()
                    .id(format!("taxonomy-tag-{tag:?}"))
                    .cursor_pointer()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .text_xs()
                    .font_medium()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .text_color(cx.theme().foreground)
                    .when(active, |el| {
                        el.border_color(rgb(tag_accent_hex(meta, dark)))
                            .bg(cx.theme().primary)
                            .text_color(cx.theme().primary_foreground)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_cloud_ui(cx, |st| {
                            if !st.selected_tags.remove(&tag) {
                                st.selected_tags.insert(tag);
                            }
                        });
                    }))
                    .child(privacy_tag_label(meta))
            }));
        let content = cloak_ui_kit::col()
            .flex_shrink_0()
            .gap_4()
            .child(section_sub(
                "Unified Balance Summary",
                "Self-custodial wallet rails stay strictly separate from provider account credits.",
                cx,
            ))
            .child(list_or_notice(
                rails.is_empty(),
                pick(
                    break_mode == BreakUiMode::Normal,
                    "Pending live wallet & credit sync",
                    "No funded cloud rails",
                ),
                pick(
                    break_mode == BreakUiMode::Normal,
                    "No live cloud wallet balances synced yet. Connect a self-custodial rail or API key to inspect balances.",
                    "Configure an API key or fund a self-custodial rail below.",
                ),
                cx,
                |cx| {
                    metrics_rows(
                        rails.iter().map(|r| {
                            let scope = pick(r.separate_from_wallet, "Account Credit", "Wallet Rail");
                            (
                                format!("{} · {} ({scope})", r.rail_name, r.asset_label),
                                r.amount_display.clone(),
                                end_truncate(&r.note, 56),
                            )
                        }),
                        cx,
                    )
                },
            ))
            .child(header_bar(
                "Spend Analytics",
                Some(
                    format!(
                        "{} · Wallet {} · Account {} · DIEM {}",
                        human_plural(analytics.total_turns, "turn", "turns"),
                        format_usd_micros(analytics.wallet_stablecoins_micro_usd),
                        format_usd_micros(analytics.account_credits_micro_usd),
                        format_usd_micros(analytics.diem_credits_micro_usd),
                    )
                    .into(),
                ),
                Some(range_controls),
                cx,
            ))
            .child(
                settings_group("cloud-spend-chart-group", cx)
                    .p_3()
                    .gap_2()
                    .when(analytics.unresolved_turns > 0, |el| {
                        el.child(banner(
                            NoticeTone::SecurityOrange,
                            format!(
                                "{} with unresolved cost",
                                human_plural(analytics.unresolved_turns, "turn", "turns")
                            ),
                            "Interrupted or unpriced turns stay unresolved and never fake $0.",
                            cx,
                        ))
                    })
                    .when(analytics.total_turns == 0, |el| {
                        el.child(quiet_value("No cloud spend recorded in this range yet.", cx))
                    })
                    .when(analytics.total_turns > 0, |el| {
                        el.child(
                            div().w_full().min_w_0().h(px(150.)).child(
                                BarChart::new(chart_points)
                                    .id("cloud-30d-spend-bar-chart")
                                    .accessibility_label("Cloud inference spend in USD")
                                    .band(|p| p.label.clone())
                                    .value(|p| p.usd_f64)
                                    .tooltip_value(|p, v| {
                                        format!("${v:.2} ({})", human_plural(p.turns, "turn", "turns"))
                                            .into()
                                    })
                                    .tick_margin(2)
                                    .appear(false),
                            ),
                        )
                    })
                    .when(ui.csv_export_preview_open, |el| {
                        let recent = &analytics.recent_events;
                        let sample = format_cloud_activity_csv(&recent[..recent.len().min(4)]);
                        el.child(
                            quiet_value(
                                format!(
                                    "15-column formula-safe CSV preview (zero prompts/keys):\n{}",
                                    end_truncate(&sample, 420)
                                ),
                                cx,
                            )
                            .p_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(cx.theme().border),
                        )
                    }),
            )
            .child(ProviderGallery {
                owner: cx.weak_entity(),
                generation: stamp.service_generation,
                allowed_count,
                tags_active: !ui.selected_tags.is_empty(),
                tags,
                cards: self.provider_cards(filtered, taxonomy, dark, cx),
            })
            .child(section_sub(
                "Cross-Rail Bridge · Arc / Circle Gateway / CCTP",
                "Move funds between Base USDC, Arc USDC, Tempo USDC.e, and Ethereum ETH.",
                cx,
            ))
            .child(self.render_cross_rail_bridge_card(ui, stamp, cx))
            .child(section_sub(
                "Terms Gate & .cloakvault Recovery",
                "Portable PBKDF2-HMAC-SHA512 (600k) + ChaCha20-Poly1305 encrypted wallet backup.",
                cx,
            ))
            .child(self.render_terms_and_vault_card(ui, cx));
        scroll_pane("cloud-overview-scroll").child(content)
    }

    fn bridge_asset_bar(
        &self,
        prefix: &'static str,
        assets: impl Iterator<Item = BridgeAsset>,
        active: BridgeAsset,
        apply: fn(&mut CloudUiState, BridgeAsset),
        cx: &mut Context<Self>,
    ) -> Div {
        row_wrap().gap_1().children(assets.map(|asset| {
            choice_btn(
                format!("{prefix}-{}", asset.id()),
                asset.short_label(),
                active == asset,
                cx.listener(move |this, _, _, cx| {
                    this.update_cloud_ui(cx, |st| {
                        apply(st, asset);
                        st.invalidate_bridge_quote();
                    });
                }),
            )
        }))
    }

    fn render_cross_rail_bridge_card(
        &self,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tor_stopped = ui.token_tor && !stamp.tor_available;
        let allowed = !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && ui.terms_accepted
            && stamp.effective_profile == SecurityProfile::PrivateCloud
            && !stamp.offline
            && !tor_stopped;
        let (origin, dest) = (ui.bridge_origin, ui.bridge_dest);
        let circle = CrossRailBridgePolicy::circle_alternative_note(origin, dest)
            .unwrap_or_else(|| "Self-custodial Relay.link quote with hard $25 fee cap.".into());
        let privacy = CrossRailBridgePolicy::privacy_notice(origin, dest);
        let quote = ui.bridge_live_quote.as_ref();
        let same_transport = quote.is_none_or(|q| q.via_tor == ui.token_tor);
        let note = ui
            .bridge_status_note
            .as_ref()
            .filter(|_| same_transport)
            .and_then(|n| n.current(stamp))
            .map(str::to_owned);
        let live_quote = quote.filter(|q| same_transport && q.stamp == stamp);
        let burn_sub = match &ui.bridge_journal_note {
            Some(err) => format!("{err} · Max fee cap $25"),
            None => format!(
                "Pending CCTP burns: {} · Circle Gateway & Relay.link · Max fee cap $25",
                ui.bridge_pending_burns_count
            ),
        };
        let mut rows = Vec::new();
        let anonymous = stamp.effective_profile == SecurityProfile::AnonCloud;
        if anonymous || tor_stopped {
            let (title, detail) = if anonymous {
                (
                    "Cross-rail bridging paused under Anonymous cloud",
                    "Switch to Private cloud in Settings to fetch Relay.link / Circle Gateway quotes.",
                )
            } else {
                (
                    "Token Tor routing is enabled, but Tor is stopped",
                    "Bridge quote requests stop cleanly instead of falling back to clearnet.",
                )
            };
            let notice =
                banner(NoticeTone::SecurityOrange, title, detail, cx).when(anonymous, |el| {
                    el.child(row_wrap().child(act_btn(
                        "cloud-bridge-open-settings",
                        "Open Settings",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| {
                            this.open_settings_at(SettingsAnchor::Connections, window, cx);
                        }),
                    )))
                });
            rows.push(div().px_3().py_2().child(notice).into_any_element());
        }
        let select_origin = |st: &mut CloudUiState, asset: BridgeAsset| {
            st.bridge_origin = asset;
            st.bridge_amount_preset = asset.presets()[0];
            if st.bridge_dest == asset {
                st.bridge_dest = BridgeAsset::ALL
                    .into_iter()
                    .find(|a| *a != asset)
                    .unwrap_or(BridgeAsset::ArcUsdc);
            }
        };
        let origins = BridgeAsset::ALL.into_iter();
        let destinations = origins.clone().filter(|a| *a != origin);
        let from = self.bridge_asset_bar("bridge-orig", origins, origin, select_origin, cx);
        let to = self.bridge_asset_bar(
            "bridge-dest",
            destinations,
            dest,
            |st, asset| st.bridge_dest = asset,
            cx,
        );
        rows.push(row_sub("Origin rail", origin.gas_summary(), from, cx));
        rows.push(row_sub("Destination rail", circle, to, cx));

        let presets = origin.presets().iter().map(|&amt| {
            let selected = ui.bridge_amount_preset == amt;
            let click = cx.listener(move |this, _, _, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.bridge_amount_preset = amt;
                    st.invalidate_bridge_quote();
                });
            });
            choice_btn(format!("bridge-amt-{amt}"), amt, selected, click)
        });
        let busy = ui.bridge_quote_busy;
        let preview = btn(
            "cloud-bridge-preview-quote",
            pick(busy, "Fetching…", "Preview Live Quote"),
            Btn::Primary,
            !allowed || busy,
            cx.listener(|this, _, _, cx| this.trigger_live_bridge_quote(cx)),
        );
        let amounts = row_wrap()
            .children(presets)
            .child(preview)
            .when(busy, |row| {
                let cancel = cx.listener(|this, _, _, cx| {
                    this.update_cloud_ui(cx, CloudUiState::cancel_bridge_quote)
                });
                row.child(act_btn(
                    "cloud-bridge-cancel-quote",
                    "Cancel",
                    Btn::Ghost,
                    cancel,
                ))
            });
        rows.push(row_sub(
            "Amount preset & CCTP / Circle Gateway lifecycle",
            burn_sub,
            amounts,
            cx,
        ));
        if let Some(lq) = live_quote {
            let quote = &lq.quote;
            let route_detail = match (&quote.base_permit, &quote.deposit_address) {
                (Some(permit), _) => {
                    let exp = DateTime::<Utc>::from_timestamp(permit.valid_before as i64, 0)
                        .map(|dt| dt.format("%H:%M:%S UTC").to_string())
                        .unwrap_or_else(|| permit.valid_before.to_string());
                    format!(
                        "Gasless Base EIP-3009 permit ({}) · expires {exp} · spender {}",
                        permit.api,
                        middle_truncate(&permit.to, 18)
                    )
                }
                (_, Some(dep)) => {
                    format!("Deposit address route · to {}", middle_truncate(dep, 20))
                }
                _ => "Relay.link execution route".into(),
            };
            let cctp_note = lq
                .circle_cctp_fee_bps
                .map(|bps| format!(" · Circle IRIS CCTP min fee: {bps} bps"))
                .unwrap_or_default();
            let route = middle_truncate(&quote.request_id, 24);
            let amounts = bridge_amounts(quote);
            let fees = format!(
                "Relayer ${} · Gas ${} · Total ${:.2} · ETA ~{}s · {}{cctp_note}",
                quote.relayer_fee_usd,
                quote.gas_fee_usd,
                quote.total_fee_usd(),
                quote.time_estimate_seconds,
                pick(lq.via_tor, "Tor circuit", "Direct HTTPS"),
            );
            rows.push(
                v_flex()
                    .id("cloud-bridge-live-quote-box")
                    .px_3()
                    .py_2p5()
                    .gap_1()
                    .when_some(lq.policy_violation.clone(), |el, viol| {
                        el.child(banner(
                            NoticeTone::ErrorRed,
                            "Blocked by Cross-Rail Bridge Policy",
                            viol,
                            cx,
                        ))
                    })
                    .when(!lq.wallet_ready, |el| {
                        el.child(banner(
                            NoticeTone::SecurityOrange,
                            "Read-only fee estimate (local wallet not created yet)",
                            "Create self-custodial wallets for both chains before signing a bridge transfer.",
                            cx,
                        ))
                    })
                    .child(section_heading_xs(format!("{amounts} (~${})", quote.amount_out_usd)))
                    .child(quiet_value(fees, cx))
                    .child(selectable_mono(
                        "cloud-bridge-quote-route",
                        format!("{route_detail} · requestId {route}"),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        rows.push(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .child(quiet_value(privacy, cx))
                .when_some(note, |el, n| el.child(div().text_xs().child(n)))
                .into_any_element(),
        );
        grouped_rows("cloud-cross-rail-bridge-group", rows, cx)
    }

    fn render_terms_and_vault_card(
        &self,
        ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let unavailable = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let mut rows = vec![
            check_row(
                format!("Self-Custodial Terms Gate (v{CURRENT_WALLET_TERMS_VERSION})"),
                "Required before funding wallets, opening Tempo channels, or bridging.",
                (
                    "cloud-terms-accept-checkbox",
                    pick(ui.terms_accepted, "Accepted", "Accept terms"),
                    ui.terms_accepted,
                    unavailable,
                ),
                cx.listener(|this, checked, _, cx| {
                    this.update_cloud_ui(cx, |st| {
                        st.terms_accepted = *checked;
                        if !*checked {
                            st.invalidate_bridge_quote();
                        }
                    });
                }),
                cx,
            ),
            row_sub(
                ".cloakvault Encrypted Backup & Recovery",
                "Inspect disk archives, verify/decrypt backups, or export/import 0600 encrypted archives.",
                act_btn(
                    "cloud-vault-toggle",
                    pick(ui.vault_panel_open, "Hide Recovery", "Manage .cloakvault…"),
                    Btn::Ghost,
                    cx.listener(|this, _, window, cx| {
                        if this.overview_ui_mut(cx).vault_panel_open {
                            this.clear_vault_passphrase_inputs(window, cx);
                        }
                        this.update_cloud_ui(cx, |st| st.vault_panel_open = !st.vault_panel_open);
                    }),
                ),
                cx,
            ),
        ];
        if ui.vault_panel_open {
            let has_pass_inputs = ui.vault_passphrase_input.is_some();
            let disabled = unavailable || ui.vault_busy;
            let picker = |id: &'static str, label: &'static str, action: VaultAction| {
                let style = match action {
                    VaultAction::Export => Btn::Primary,
                    VaultAction::Verify | VaultAction::Import => Btn::Ghost,
                };
                let blocked = disabled || (action.needs_terms() && !ui.terms_accepted);
                let click = cx.listener(move |this, _, window, cx| {
                    this.trigger_vault_picker(action, window, cx)
                });
                btn(id, label, style, blocked, click)
            };
            let input_ids = ["cloud-vault-passphrase-input", "cloud-vault-confirm-input"];
            rows.push(
                v_flex()
                    .px_3()
                    .py_2p5()
                    .gap_2()
                    .child(quiet_value(
                        "Format: regents-cloak-wallet-vault v1 · PBKDF2-HMAC-SHA512 (600,000 iters) + ChaCha20-Poly1305 + versioned AAD.",
                        cx,
                    ))
                    .when(!unavailable, |el| {
                        let inputs = input_ids.into_iter().zip(ui.vault_inputs());
                        el.children(inputs.filter_map(|(id, input)| {
                            input.map(|state| Input::new(&state).id(id).mask_toggle().w_full())
                        }))
                    })
                    .child(
                        row_wrap()
                            .gap_1()
                            .child(btn(
                                "cloud-vault-inspect-btn",
                                pick(ui.vault_busy, "Scanning…", "Inspect Disk & Keystore"),
                                Btn::Ghost,
                                disabled,
                                cx.listener(|this, _, _, cx| this.trigger_vault_disk_inspect(cx)),
                            ))
                            .child(btn(
                                "cloud-vault-passphrase-btn",
                                pick(has_pass_inputs, "Focus Passphrase", "Enter Passphrase…"),
                                Btn::Ghost,
                                disabled,
                                cx.listener(|this, _, window, cx| this.focus_vault_passphrase(window, cx)),
                            ))
                            .child(picker("cloud-vault-export-btn", "Export .cloakvault…", VaultAction::Export))
                            .child(picker("cloud-vault-verify-btn", "Verify .cloakvault…", VaultAction::Verify))
                            .child(picker("cloud-vault-import-btn", "Import .cloakvault…", VaultAction::Import)),
                    )
                    .when_some(ui.vault_disk_report.as_ref(), |el, rep| {
                        let tone = if rep.keystore_corrupt
                            || rep.corrupt_envelopes > 0
                            || rep.symlink_refused > 0
                        {
                            NoticeTone::ErrorRed
                        } else {
                            NoticeTone::LiveGreen
                        };
                        let detail = if rep.corrupt_details.is_empty() {
                            format!(
                                "Scanned {} · Keystore: {} · {} · {}.",
                                middle_truncate(&rep.scanned_dir, 46),
                                rep.keystore_status,
                                human_plural(rep.local_wallet_count, "wallet", "wallets"),
                                human_plural(rep.configured_key_count, "API key", "API keys"),
                            )
                        } else {
                            format!(
                                "Keystore: {} · Issues: {}",
                                rep.keystore_status,
                                end_truncate(&rep.corrupt_details.join("; "), 180)
                            )
                        };
                        el.child(banner(
                            tone,
                            format!(
                                "Disk Inspect: {} valid · {} corrupt · {} symlink refused",
                                rep.valid_envelopes, rep.corrupt_envelopes, rep.symlink_refused
                            ),
                            detail,
                            cx,
                        ))
                    })
                    .when_some(ui.vault_status_note.clone(), |el, note| {
                        el.child(div().text_xs().child(note))
                    })
                    .into_any_element(),
            );
        }
        grouped_rows("cloud-terms-vault-group", rows, cx)
    }

    fn provider_cards(
        &self,
        mut providers: Vec<&CloudProviderSchema>,
        taxonomy: &EvaluatedPrivacyTaxonomy,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Vec<(String, Stateful<Div>)> {
        let pins = self.command_wheel_state(cx).pinned_sphere_apps;
        providers.sort_by_key(|s| !pins.contains(&format!("cloud.{}", s.key.id())));
        providers
            .into_iter()
            .map(|schema| {
                let key = schema.key;
                let (card, actions) = gallery::card(
                    card_box(format!("provider-card-{}", key.id()), cx),
                    cx.weak_entity(),
                    (&pins, format!("cloud.{}", key.id())),
                    &schema.display_name,
                    (format!("open-provider-{}", key.id()), "Configure"),
                    cx,
                    move |this, _, cx| {
                        this.update_cloud_ui(cx, |st| st.active_tab = CloudTab::Provider(key));
                    },
                );
                let mode = schema
                    .modes
                    .iter()
                    .find(|m| m.runnable)
                    .or(schema.modes.first());
                let chips = mode.into_iter().flat_map(|m| {
                    m.enforced_tags.iter().filter_map(|tag| {
                        taxonomy
                            .tags
                            .iter()
                            .find(|meta| meta.id == *tag)
                            .map(|meta| render_privacy_tag_chip(meta, dark))
                    })
                });
                let text = format!("{} {} {}", schema.display_name, key.id(), schema.subtitle)
                    .to_lowercase();
                let tile = card
                    .child(super::cloud_provider_mark(key, true, cx))
                    .child(section_heading_sm(schema.display_name.clone()))
                    .child(quiet_value(schema.subtitle, cx))
                    .child(row_wrap().mt_auto().children(chips))
                    .child(actions.justify_end());
                (text, tile)
            })
            .collect()
    }

    pub(super) fn render_cloud_activity_tab(
        &self,
        _ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let evs = build_cloud_activity_events(self.break_ui_mode(cx));
        let count = evs.len();
        v_flex()
            .id("cloud-activity-surface")
            .size_full()
            .min_w_0()
            .p_4()
            .gap_3()
            .child(header_bar(
                format!(
                    "Cloud Activity Ledger ({})",
                    human_plural(count, "event", "events")
                ),
                Some(
                    "Virtualized metadata-only ledger (zero prompt text or API keys stored)."
                        .into(),
                ),
                Some(quiet_value("Virtualized · 0 pagination footers", cx).into_any_element()),
                cx,
            ))
            .child(list_or_notice(
                count == 0,
                "No cloud activity recorded",
                "Live cloud inference turns and settlement receipts appear here automatically.",
                cx,
                |cx| {
                    let rows = cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|ix| activity_row(ix, &evs[ix], cx))
                            .collect::<Vec<_>>()
                    });
                    let list = uniform_list("cloud-activity-uniform-list", count, rows).size_full();
                    vlist_flex_frame("cloud-activity-virtual-frame", 240.0, list, cx)
                },
            ))
    }
}

fn activity_row(ix: usize, event: &CloudActivityEvent, cx: &App) -> AnyElement {
    let cost = event
        .compute_value_micro_usd
        .map(format_usd_micros)
        .unwrap_or_else(|| "Cost unknown".into());
    let status = match event.status {
        CloudUsageStatus::Settled => "Settled",
        CloudUsageStatus::Estimated => "Estimated",
        CloudUsageStatus::Unresolved => "Pending",
        CloudUsageStatus::Released => "Released",
        CloudUsageStatus::Failed => "Stopped",
    };
    let model = middle_truncate(&event.model, 36);
    let title = format!("{} · {model}", event.rail_label);
    let app = end_truncate(&event.app_name, 34);
    let subtitle = format!("{app} · {}", event.timestamp.format("%b %d · %H:%M UTC"));
    let right = h_flex()
        .gap_2()
        .items_center()
        .child(quiet_value(status, cx))
        .child(section_heading_xs(cost));
    vlist_row(
        ("cloud-act-row", ix),
        48.0,
        cx.theme().border,
        title,
        Some(subtitle.into()),
        right,
        cx,
    )
    .into_any_element()
}
