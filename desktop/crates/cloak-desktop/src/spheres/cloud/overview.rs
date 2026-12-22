//! Cloud & Credits Overview (`wallets`) + Virtualized Activity (`activity`) views.

use super::break_ui::{build_cloud_activity_events, build_rail_balances, build_spend_series};
use super::schema::{
    CloudProviderKey, CloudProviderSchema, CloudTab, is_cloud_tab_allowed, tag_accent_hex,
    tag_marker,
};
use super::state::{
    CloudPostureStamp, CloudSphereGlobal, CloudUiState, LiveBridgeQuoteView, OrbioModeTab,
    VaultDiskReport, discover_live_tor_proxy_in,
};
use crate::spheres::settings::SettingsAnchor;
use crate::spheres::shared_integration::{
    ensure, open_existing_vault, read_opt_input, redacted_error, send_bounded_http, spawn_bg_ui,
    spawn_tokio_checked, tor_http_client, with_vault_lock,
};
use crate::state::gallery;
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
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
    BreakUiMode, Btn, CatalogWorkbench, FormPageBuilder, Format, MetricItem, MetricStrip,
    NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, ThemeTokens, TierCooldown,
    TierStrategy, UiSurface, VirtualList, WaterfallEntry, WaterfallTier, WaterfallTierList,
};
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

const RELAY_QUOTE_ENDPOINT: &str = "https://api.relay.link/quote/v2";
const CIRCLE_IRIS_FEES_BASE: &str = "https://iris-api.circle.com/v2/burn/USDC/fees";
const BASE_USDC_ADDRESS: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
const TEMPO_USDCE_ADDRESS: &str = "0x20C000000000000000000000b9537d11c60E8b50";
const ZERO_ADDRESS: &str = "0x0000000000000000000000000000000000000000";
const QUOTE_SIM_ADDRESS: &str = "0x000000000000000000000000000000000000dEaD";
const MAX_BRIDGE_HTTP_BYTES: usize = 2 * 1024 * 1024;
const PERMIT_MAX_FUTURE_VALID_AFTER_SECS: u64 = 300;
const PERMIT_MAX_LIFETIME_SECS: u64 = 86_400;

fn pinned_relay_currency(asset: BridgeAsset) -> &'static str {
    match asset {
        BridgeAsset::ArcUsdc | BridgeAsset::EthereumEth => ZERO_ADDRESS,
        BridgeAsset::BaseUsdc => BASE_USDC_ADDRESS,
        BridgeAsset::TempoUsdce => TEMPO_USDCE_ADDRESS,
    }
}

fn is_zero_evm(addr: &str) -> bool {
    addr.eq_ignore_ascii_case(ZERO_ADDRESS)
}

fn is_bytes32_hex(v: &str) -> bool {
    v.strip_prefix("0x")
        .or_else(|| v.strip_prefix("0X"))
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn json_u64(v: &Value, key: &str) -> Option<u64> {
    let f = v.get(key)?;
    f.as_u64().or_else(|| f.as_str()?.parse().ok())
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

fn parse_relay_base_permit(
    data: &Value,
    expected_user: &str,
    expected_amount: &str,
) -> Result<RelayBasePermitPayload, String> {
    let sign = data
        .get("sign")
        .ok_or("Relay Base permit quote missing EIP-712 sign payload.")?;
    let ptype = ptr_str(sign, "/primaryType", "");
    ensure!(
        ptype == "ReceiveWithAuthorization",
        format!("Unexpected Relay permit primaryType '{ptype}'.")
    );
    let domain = sign
        .get("domain")
        .ok_or("Relay permit missing EIP-712 domain.")?;
    let msg = sign
        .get("value")
        .ok_or("Relay permit missing EIP-712 value.")?;
    let (from, to, nonce) = (
        ptr_str(msg, "/from", ""),
        ptr_str(msg, "/to", ""),
        ptr_str(msg, "/nonce", ""),
    );
    let value_str = msg
        .get("value")
        .and_then(Value::as_str)
        .ok_or("Relay permit missing value.")?;
    let valid_after = json_u64(msg, "validAfter").unwrap_or(0);
    let valid_before = json_u64(msg, "validBefore").ok_or("Relay permit missing validBefore.")?;
    let api = ptr_str(data, "/post/body/api", "swap");
    let now = Utc::now().timestamp().max(0) as u64;
    let domain_ok = domain.get("chainId").and_then(Value::as_u64)
        == Some(BridgeAsset::BaseUsdc.chain_id())
        && ptr_str(domain, "/verifyingContract", "").eq_ignore_ascii_case(BASE_USDC_ADDRESS);
    for (ok, err) in [
        (
            domain_ok,
            "Relay permit domain does not match Base USDC (chain 8453).",
        ),
        (
            from.eq_ignore_ascii_case(expected_user),
            "Relay permit signer mismatch (from != origin wallet).",
        ),
        (
            is_valid_evm_address(to) && !is_zero_evm(to),
            "Relay permit recipient address is invalid.",
        ),
        (is_bytes32_hex(nonce), "Relay permit nonce is invalid."),
        (
            valid_before > valid_after,
            "Relay permit validBefore must exceed validAfter.",
        ),
        (
            valid_before > now,
            "Relay permit has already expired (validBefore <= now).",
        ),
        (
            valid_after <= now.saturating_add(PERMIT_MAX_FUTURE_VALID_AFTER_SECS),
            "Relay permit validAfter is too far in the future.",
        ),
        (
            valid_before.saturating_sub(now) <= PERMIT_MAX_LIFETIME_SECS,
            "Relay permit validBefore exceeds 24h safety bound.",
        ),
    ] {
        ensure!(ok, err);
    }
    ensure!(
        value_str == expected_amount,
        format!("Relay permit value mismatch: requested {expected_amount}, got {value_str}.")
    );
    ensure!(
        api == "swap" || api == "bridge",
        format!("Unsupported Relay permit api '{api}'.")
    );
    Ok(RelayBasePermitPayload {
        to: to.to_owned(),
        value: value_str.to_owned(),
        valid_after,
        valid_before,
        nonce: nonce.to_owned(),
        api: api.to_owned(),
    })
}

fn parse_relay_quote_v2(
    payload: &Value,
    origin: BridgeAsset,
    dest: BridgeAsset,
    expected_user: &str,
    expected_amount: &str,
) -> Result<RelayBridgeQuote, String> {
    let step = payload
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("Relay quote response missing steps.")?
        .first()
        .ok_or("Relay quote returned zero steps.")?;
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
        let permit = parse_relay_base_permit(data, expected_user, expected_amount)?;
        (BridgeExecutionKind::BaseEip3009Permit, None, Some(permit))
    } else {
        let dep = step
            .get("depositAddress")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_valid_evm_address(s) && !is_zero_evm(s))
            .ok_or("Relay quote missing valid depositAddress.")?;
        (
            BridgeExecutionKind::DepositAddress,
            Some(dep.to_owned()),
            None,
        )
    };

    let currency = |key: &str, asset: BridgeAsset, label: &str| {
        let v = &payload["details"][key];
        ptr_usd_str(v, "/amountUsd", label).map(|(usd, _)| {
            (
                ptr_str(v, "/amountFormatted", "").to_owned(),
                ptr_str(v, "/currency/symbol", asset.symbol()).to_owned(),
                usd,
            )
        })
    };
    let (amount_in_formatted, amount_in_symbol, amount_in_usd) =
        currency("currencyIn", origin, "input USD")?;
    let (amount_out_formatted, amount_out_symbol, amount_out_usd) =
        currency("currencyOut", dest, "output USD")?;
    let (relayer_fee_usd, relayer_fee_val) =
        ptr_usd_str(payload, "/fees/relayer/amountUsd", "relayer fee USD")?;
    let (gas_fee_usd, gas_fee_val) = ptr_usd_str(payload, "/fees/gas/amountUsd", "gas fee USD")?;
    ensure!(
        (relayer_fee_val + gas_fee_val).is_finite(),
        "Relay quote total fee USD overflows finite bounds."
    );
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

fn lookup_bridge_addresses_readonly(
    data_dir: &Path,
    origin: BridgeAsset,
    dest: BridgeAsset,
) -> (String, String, bool) {
    let store = open_existing_vault(data_dir).ok().flatten();
    let [user, recipient] = [origin, dest].map(|asset| {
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
        store.as_ref().and_then(|s| {
            kinds
                .iter()
                .find_map(|&k| s.wallet_address_for_kind(k))
                .filter(|a| is_valid_evm_address(a) && !is_zero_evm(a))
                .map(str::to_owned)
        })
    });
    let ready = user.is_some() && recipient.is_some();
    (
        user.unwrap_or_else(|| QUOTE_SIM_ADDRESS.into()),
        recipient.unwrap_or_else(|| QUOTE_SIM_ADDRESS.into()),
        ready,
    )
}

fn parse_circle_iris_fast_fee_bps(iris_val: &Value) -> Option<u64> {
    let entry = match iris_val.as_array() {
        Some(arr) => arr
            .iter()
            .find(|v| v.get("finalityThreshold").and_then(Value::as_u64) == Some(1000))
            .or_else(|| arr.first())?,
        None => iris_val,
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
    (origin, dest): (BridgeAsset, BridgeAsset),
    amount_preset: &'static str,
    spend_policy: SpendPolicy,
    via_tor: bool,
    tor_proxy: Option<String>,
    stamp: CloudPostureStamp,
) -> Result<LiveBridgeQuoteView, String> {
    ensure!(
        !stamp.offline && stamp.effective_profile == SecurityProfile::PrivateCloud,
        "Cross-rail bridge quotes require Private cloud with Offline Session off."
    );
    ensure!(
        origin != dest,
        "Choose two different networks to bridge between."
    );
    if spend_policy.enabled {
        for asset in [origin, dest] {
            ensure!(
                spend_policy.allowed_networks.contains(&asset.network_id()),
                cloak_core::bridge::CrossRailBridgeViolation::NetworkBlocked(asset.network_id())
                    .to_string()
            );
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
    let client = tor_http_client!(
        via_tor,
        tor_proxy,
        "Start Tor before requesting cross-rail quotes over Tor (clearnet fallback blocked)."
    )?;
    let (status, bytes) = send_bounded_http!(
        client
            .post(RELAY_QUOTE_ENDPOINT)
            .header("Accept", "application/json")
            .json(&body),
        MAX_BRIDGE_HTTP_BYTES,
        "Bridge response"
    )
    .map_err(|e| format!("Relay.link error: {e}"))?;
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
            Format::end_truncate(&msg, 140)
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
    let cctp = |a: BridgeAsset| match a {
        BridgeAsset::ArcUsdc => Some(26u32),
        BridgeAsset::BaseUsdc => Some(6u32),
        _ => None,
    };
    if let (Some(src), Some(dst)) = (cctp(origin), cctp(dest))
        && let Ok((200, ib)) = send_bounded_http!(
            client
                .get(format!("{CIRCLE_IRIS_FEES_BASE}/{src}/{dst}"))
                .header("Accept", "application/json"),
            256 * 1024,
            "Circle IRIS response"
        )
        && let Ok(iv) = serde_json::from_slice::<Value>(&ib)
    {
        circle_cctp_fee_bps = parse_circle_iris_fast_fee_bps(&iv);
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

fn validate_std_base64_len(raw: &str, exact: Option<usize>, min_len: usize) -> bool {
    !raw.bytes().any(|b| b.is_ascii_whitespace())
        && decode_standard_base64(raw)
            .is_ok_and(|b| exact.map_or(b.len() >= min_len, |len| b.len() == len))
}

fn inspect_cloakvault_file_structural(path: &Path) -> Result<(), String> {
    let bytes = read_bounded_regular_file_if_present(
        path,
        WalletRecoveryVault::MAX_VAULT_BYTES as u64,
        "cloakvault",
    )
    .map_err(redacted_error)?
    .ok_or("file disappeared during scan")?;
    let env: VaultEnvelope = serde_json::from_slice(&bytes).map_err(|_| "invalid JSON envelope")?;
    for (ok, msg) in [
        (
            env.format == WalletRecoveryVault::FORMAT_NAME,
            format!("unexpected format '{}'", env.format),
        ),
        (
            env.version == WalletRecoveryVault::CURRENT_VERSION,
            format!("unsupported version {}", env.version),
        ),
        (
            env.kdf == WalletRecoveryVault::KDF_NAME,
            format!("unsupported KDF '{}'", env.kdf),
        ),
        (
            (WalletRecoveryVault::MIN_ROUNDS..=WalletRecoveryVault::MAX_ROUNDS)
                .contains(&env.rounds),
            format!("KDF rounds {} out of range", env.rounds),
        ),
        (
            validate_std_base64_len(&env.salt_base64, Some(32), 32),
            "corrupt saltBase64 (expected 32 bytes)".into(),
        ),
        (
            validate_std_base64_len(&env.ciphertext_base64, None, 28),
            "corrupt ciphertextBase64 (truncated nonce/tag)".into(),
        ),
    ] {
        ensure!(ok, msg);
    }
    Ok(())
}

fn inspect_vault_and_backups_readonly(data_dir: &Path) -> VaultDiskReport {
    let mut report = VaultDiskReport {
        scanned_dir: data_dir.display().to_string(),
        keystore_status:
            "No credentials.enc on disk yet (create a wallet or save an API key first)".into(),
        ..Default::default()
    };
    let record = |rep: &mut VaultDiskReport, symlink: bool, msg: String| {
        if symlink {
            rep.symlink_refused += 1;
        } else {
            rep.corrupt_envelopes += 1;
        }
        rep.corrupt_details.push(msg);
    };
    for dir in [
        data_dir.to_path_buf(),
        data_dir.join("backups"),
        data_dir.join("wallet"),
    ] {
        let Ok(dmeta) = std::fs::symlink_metadata(&dir) else {
            continue;
        };
        if dmeta.file_type().is_symlink() {
            record(
                &mut report,
                true,
                format!("{}: symlink directory refused", dir.display()),
            );
            continue;
        }
        let Ok(entries) = dmeta
            .file_type()
            .is_dir()
            .then(|| std::fs::read_dir(&dir))
            .transpose()
        else {
            continue;
        };
        for path in entries
            .into_iter()
            .flatten()
            .flatten()
            .take(256)
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("cloakvault"))
            })
        {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive.cloakvault");
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    record(&mut report, true, format!("{name}: symlink refused"))
                }
                Ok(m) if !m.is_file() => {
                    record(&mut report, false, format!("{name}: non-regular file"))
                }
                Ok(_) => match inspect_cloakvault_file_structural(&path) {
                    Ok(()) => report.valid_envelopes += 1,
                    Err(r) => record(&mut report, false, format!("{name}: {r}")),
                },
                Err(e) => record(&mut report, false, format!("{name}: {}", redacted_error(e))),
            }
        }
    }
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
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => {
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
    with_vault_lock(data_dir, |cred_path| {
        let mut store = EncryptedCredentialStore::open(cred_path, SecretStore::new(data_dir))
            .map_err(redacted_error)?;
        action(&mut store).map_err(redacted_error)
    })
}

fn verify_cloakvault_bytes(bytes: &[u8], passphrase: &str) -> Result<String, String> {
    let payload = EncryptedCredentialStore::inspect_cloakvault_bytes(bytes, passphrase)
        .map_err(redacted_error)?;
    let wallets: Vec<String> = payload
        .entries
        .iter()
        .map(|e| {
            format!(
                "{} ({})",
                e.kind.title(),
                Format::middle_truncate(&e.address, 14)
            )
        })
        .collect();
    Ok(format!(
        "Decrypted & verified {} (exported {}): {}",
        Format::plural(payload.entries.len(), "wallet", "wallets"),
        payload.exported_at.format("%Y-%m-%d %H:%M UTC"),
        Format::end_truncate(&wallets.join(", "), 140)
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
    fn prompt(self) -> &'static str {
        match self {
            Self::Export => "Choose a destination for your encrypted .cloakvault archive",
            Self::Import => "Select .cloakvault archive to import",
            Self::Verify => "Select .cloakvault archive to decrypt & verify",
        }
    }
    fn fail_label(self) -> &'static str {
        match self {
            Self::Export => "Export",
            Self::Import => "Import",
            Self::Verify => "Verification",
        }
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
        self.vault_status_note = Some(note);
        self.vault_op.begin()
    }
    fn bridge_stamp(&self, s: &ServiceSnapshot) -> CloudPostureStamp {
        self.live_stamp(
            s.policy_epoch,
            s.service_generation,
            s.security_profile,
            s.offline_session_enforced,
            s.tor_available,
        )
    }
    fn cancel_bridge_quote(&mut self) {
        self.bridge_quote.cancel();
        self.bridge_status_note = None;
    }
    fn invalidate_bridge_quote(&mut self) {
        self.cancel_bridge_quote();
        self.bridge_live_quote = None;
    }
}

fn waterfall_entry_cooldown(
    key: CloudProviderKey,
    disabled: bool,
    via_tor: bool,
    ui: &CloudUiState,
    stamp: CloudPostureStamp,
    break_mode: BreakUiMode,
) -> TierCooldown {
    if disabled {
        return TierCooldown::Disabled;
    }
    if via_tor && !stamp.tor_available {
        return TierCooldown::Degraded("Tor off".into());
    }
    if let Some(rep) = ui
        .provider_health
        .get(&key)
        .filter(|r| r.stamp == stamp && !r.ok)
    {
        let low = rep.summary.to_ascii_lowercase();
        let cd = |secs, reason: &'static str| TierCooldown::Cooldown {
            remaining: Format::countdown(secs).into(),
            reason: Some(reason.into()),
        };
        return if low.contains("429") || low.contains("rate limit") {
            cd(60, "Rate limited")
        } else if low.contains("402") || low.contains("credit") {
            cd(300, "Funding")
        } else if ["502", "503", "504", "unreachable"]
            .iter()
            .any(|k| low.contains(k))
        {
            cd(120, "Unavailable")
        } else {
            TierCooldown::Degraded(Format::end_truncate(&rep.summary, 28).into())
        };
    }
    if break_mode == BreakUiMode::WorstCase {
        if key == CloudProviderKey::Venice {
            return TierCooldown::Cooldown {
                remaining: Format::countdown(45).into(),
                reason: Some("Model busy".into()),
            };
        }
        if key == CloudProviderKey::OpenRouter {
            return TierCooldown::Cooldown {
                remaining: Format::countdown(300).into(),
                reason: Some("Funding".into()),
            };
        }
    }
    TierCooldown::Ready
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
        spawn_bg_ui(
            cx,
            move || inspect_arc_bridge_journal_readonly(&data_dir),
            move |this, (burns, note), cx| {
                if !this.service.snapshot().is_ok_and(|s| !s.locked) {
                    return;
                }
                let st = this.overview_ui_mut(cx);
                if st.bridge_journal_gen == gen_id {
                    st.bridge_pending_burns_count = burns;
                    st.bridge_journal_note = note;
                    cx.notify();
                }
            },
        );
    }

    fn trigger_live_bridge_quote(&mut self, cx: &mut Context<Self>) {
        self.ensure_cloud_session_observer(cx);
        let Some(sess) = self.cloud_overview_session(cx) else {
            return;
        };
        if sess.offline_session_enforced || sess.security_profile != SecurityProfile::PrivateCloud {
            return;
        }
        let st = self.overview_ui_mut(cx);
        let (origin, dest, via_tor, amount_preset) = (
            st.bridge_origin,
            st.bridge_dest,
            st.token_tor,
            st.bridge_amount_preset,
        );
        if !st.terms_accepted || origin == dest || (via_tor && !sess.tor_available) {
            return;
        }
        let live = st.bridge_stamp(&sess);
        st.invalidate_bridge_quote();
        let op_gen = st.bridge_quote.begin();
        st.bridge_status_note = Some(live.note(format!(
            "Fetching live Relay.link quote ({amount_preset} {} -> {})…",
            origin.short_label(),
            dest.short_label()
        )));
        let slot = st.bridge_quote.abort.clone();
        cx.notify();

        let data_dir = self.service.data_dir();
        let policy = self.service.door_gateway_spend_policy();
        let tor_proxy = discover_live_tor_proxy_in(&data_dir, live.tor_available);
        let policy_chk = policy.clone();
        spawn_tokio_checked(
            cx,
            &self.service.clone(),
            &slot,
            move |this, cx| {
                cx.try_global::<CloudSphereGlobal>()
                    .and_then(|g| g.0.windows.get(&this.window_id))
                    .is_some_and(|st| st.bridge_quote.gen_id == op_gen)
            },
            fetch_live_bridge_quote(
                data_dir,
                (origin, dest),
                amount_preset,
                policy,
                via_tor,
                tor_proxy,
                live,
            ),
            move |this, res, cx| {
                let session = this.cloud_overview_session(cx);
                let st = this.overview_ui_mut(cx);
                if !st.bridge_quote.finish_if(op_gen) {
                    return;
                }
                st.bridge_status_note = None;
                let Some(s) = session else { return cx.notify() };
                let now_live = st.bridge_stamp(&s);
                if now_live != live
                    || !st.terms_accepted
                    || st.token_tor != via_tor
                    || st.bridge_origin != origin
                    || st.bridge_dest != dest
                    || st.bridge_amount_preset != amount_preset
                    || this.service.door_gateway_spend_policy() != policy_chk
                {
                    return cx.notify();
                }
                let text = match &res {
                    Ok(v) => match &v.policy_violation {
                        Some(viol) => format!("Bridge quote blocked by policy: {viol}"),
                        None => format!(
                            "Live quote: {} (~${} · total fee ${:.2} · ~{}s).",
                            bridge_amounts(&v.quote),
                            v.quote.amount_out_usd,
                            v.quote.total_fee_usd(),
                            v.quote.time_estimate_seconds
                        ),
                    },
                    Err(err) => format!("Bridge quote unavailable: {err}"),
                };
                st.bridge_live_quote = res.ok();
                st.bridge_status_note = Some(now_live.note(text));
                cx.notify();
            },
        );
    }

    fn trigger_vault_disk_inspect(&mut self, cx: &mut Context<Self>) {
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
        spawn_bg_ui(
            cx,
            move || inspect_vault_and_backups_readonly(&data_dir),
            move |this, report, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if !st.vault_op.finish_if(op_gen) {
                    return;
                }
                if !unlocked {
                    st.vault_status_note = None;
                } else {
                    st.vault_status_note = Some(format!(
                        "Disk inspect: {} valid, {} corrupt, {} symlink refused · Keystore: {} ({}, {}).",
                        report.valid_envelopes,
                        report.corrupt_envelopes,
                        report.symlink_refused,
                        report.keystore_status,
                        Format::plural(report.local_wallet_count, "wallet", "wallets"),
                        Format::plural(report.configured_key_count, "API key", "API keys")
                    ));
                    st.vault_disk_report = Some(report);
                }
                cx.notify();
            },
        );
    }

    fn focus_vault_passphrase(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let existing = self.overview_ui_mut(cx).vault_passphrase_input.clone();
        let input = existing.unwrap_or_else(|| {
            let [pass, confirm] = [
                "Recovery passphrase (12+ characters)…",
                "Confirm recovery passphrase (for export)…",
            ]
            .map(|h| {
                cx.new(|cx| cloak_ui_kit::InputCap::capped_input(window, cx, h, 256).masked(true))
            });
            let st = self.overview_ui_mut(cx);
            st.vault_passphrase_input = Some(pass.clone());
            st.vault_confirm_input = Some(confirm);
            pass
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn clear_vault_passphrase_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        for input in self
            .overview_ui_mut(cx)
            .vault_inputs()
            .into_iter()
            .flatten()
        {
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
            return self.clear_vault_passphrase_inputs(window, cx);
        };
        let generation = session.service_generation;
        let st = self.overview_ui_mut(cx);
        let (terms, [input, confirm]) = (st.terms_accepted, st.vault_inputs());
        let pass = SecretBuf::new(read_opt_input(&input, cx));
        let matches = action != VaultAction::Export
            || confirm.is_some_and(|i| i.read(cx).value().as_str() == pass.as_str());
        self.clear_vault_passphrase_inputs(window, cx);
        let problem = if action.needs_terms() && !terms {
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
        if let Some(msg) = problem {
            return self.update_cloud_ui(cx, |st| st.vault_status_note = Some(msg));
        }
        let data_dir = self.service.data_dir();
        let prompt = action.prompt();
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
                    .map(|p| p.and_then(|mut v| v.pop()))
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
                if st.vault_op.gen_id != op_gen {
                    return None;
                }
                st.pending_vault_passphrase = None;
                let note = match (selected, pass) {
                    _ if !unlocked || (action.needs_terms() && !st.terms_accepted) => {
                        "Operation cancelled because the session changed."
                    }
                    (Some(Some(path)), Some(pass)) => return Some((path, pass)),
                    (None, _) => "Could not open the file picker. Try again.",
                    _ => "Archive selection cancelled.",
                };
                st.vault_op.finish_if(op_gen);
                st.vault_status_note = Some(note.into());
                cx.notify();
                None
            });
            let Ok(Some((path, pass))) = ready else {
                return;
            };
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
            let res = cx
                .background_executor()
                .spawn(async move {
                    ensure!(
                        svc.snapshot()
                            .is_ok_and(|s| !s.locked && s.service_generation == generation),
                        "Operation cancelled because the session changed."
                    );
                    let msg = match action {
                        VaultAction::Export => {
                            reject_symlink_path(&path).map_err(redacted_error)?;
                            let sum = with_locked_credentials(&data_dir, |s| {
                                s.export_cloakvault(pass.as_str(), &path)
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
                                return Ok::<_, String>((
                                    verify_cloakvault_bytes(&bytes, pass.as_str())?,
                                    None,
                                ));
                            }
                            let sum = with_locked_credentials(&data_dir, |s| {
                                s.import_cloakvault_bytes(&bytes, pass.as_str())
                            })?;
                            if sum.imported_count > 0
                                && let Some(tx) = reload_tx
                            {
                                let _ = tx.try_send(());
                            }
                            format!(
                                "Imported {} ({} duplicate(s) skipped) into encrypted SecretStore.",
                                Format::plural(sum.imported_count, "wallet", "wallets"),
                                sum.skipped_duplicates
                            )
                        }
                    };
                    drop(pass);
                    Ok((msg, Some(inspect_vault_and_backups_readonly(&data_dir))))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if !st.vault_op.finish_if(op_gen) {
                    return;
                }
                if !unlocked || (action.needs_terms() && !st.terms_accepted) {
                    st.vault_status_note = None;
                    return cx.notify();
                }
                let ok_import = action == VaultAction::Import && res.is_ok();
                st.vault_status_note = Some(match res {
                    Ok((msg, report)) => {
                        if let Some(r) = report {
                            st.vault_disk_report = Some(r);
                        }
                        msg
                    }
                    Err(err) => format!("{} failed: {err}", action.fail_label()),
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
        let (now, break_mode, dark) = (Utc::now(), self.break_ui_mode(cx), cx.theme().is_dark());
        let rails = build_rail_balances(break_mode);
        let events = self.cloud_activity_events(break_mode);
        let analytics = build_cloud_spend_analytics(&events, ui.analytics_range, None, now);
        let chart_points = build_spend_series(&events, ui.analytics_range, now);

        let selected_vec: Vec<_> = ui.selected_tags.iter().copied().collect();
        let mut filtered: Vec<_> = schemas
            .iter()
            .filter(|s| {
                is_cloud_tab_allowed(
                    CloudTab::Provider(s.key),
                    stamp.effective_profile,
                    stamp.offline,
                )
            })
            .collect();
        let allowed_count = filtered.len();
        filtered.retain(|s| provider_matches_tags(&s.modes, &selected_vec));

        let range_controls = Btn::pair(
            SectionTabs::view_choices(
                "range",
                &[
                    (ActivityRangeFilter::Today, "Today"),
                    (ActivityRangeFilter::SevenDays, "7d"),
                    (ActivityRangeFilter::ThirtyDays, "30d"),
                    (ActivityRangeFilter::All, "All"),
                ],
                ui.analytics_range,
                |this, rng, cx| this.update_cloud_ui(cx, |st| st.analytics_range = rng),
                cx,
            ),
            Btn::v_ghost(
                "cloud-export-csv-preview",
                "Export CSV",
                |this, cx| {
                    this.update_cloud_ui(cx, |st| {
                        st.csv_export_preview_open = !st.csv_export_preview_open
                    });
                },
                cx,
            ),
        )
        .gap_1();

        let tags = UiSurface::row_wrap()
            .id("cloud-privacy-taxonomy-bar")
            .w_full()
            .min_w_0()
            .children(taxonomy.tags.iter().map(|meta| {
                let (tag, active) = (meta.id, ui.selected_tags.contains(&meta.id));
                Btn::v_toggle(
                    format!("taxonomy-tag-{tag:?}"),
                    privacy_tag_label(meta),
                    active,
                    move |this, cx| {
                        this.update_cloud_ui(cx, |st| {
                            if !st.selected_tags.remove(&tag) {
                                st.selected_tags.insert(tag);
                            }
                        });
                    },
                    cx,
                )
            }));
        let owner = cx.weak_entity();
        let content = UiSurface::col()
            .flex_shrink_0()
            .gap_4()
            .child(UiSurface::section_header(
                "Unified Balance Summary",
                Some(
                    "Self-custodial wallet rails stay strictly separate from provider account \
                     credits."
                        .into(),
                ),
                cx,
            ))
            .child(VirtualList::or_empty(
                rails.is_empty(),
                Format::pick(break_mode == BreakUiMode::Normal, "Pending live wallet & credit sync", "No funded cloud rails"),
                Format::pick(
                    break_mode == BreakUiMode::Normal,
                    "No live cloud wallet balances synced yet. Connect a self-custodial rail or API key to inspect balances.",
                    "Configure an API key or fund a self-custodial rail below.",
                ),
                cx,
                |cx| {
                    MetricStrip::render(
                        rails.iter().enumerate().map(|(ix, r)| {
                            let scope = Format::pick(
                                r.separate_from_wallet,
                                "Account Credit",
                                "Wallet Rail",
                            );
                            let item = MetricItem::new(
                                format!("{} · {} ({scope})", r.rail_name, r.asset_label),
                                r.amount_display.clone(),
                            )
                            .subtitle(Format::end_truncate(&r.note, 56));
                            if ix == 0 { item.primary() } else { item }
                        }),
                        cx,
                    )
                },
            ))
            .child(
                PageHeader::new("Spend Analytics")
                    .compact()
                    .subtitle(format!(
                        "{} · Wallet {} · Account {} · DIEM {}",
                        Format::plural(analytics.total_turns, "turn", "turns"),
                        Format::usd_micros(analytics.wallet_stablecoins_micro_usd),
                        Format::usd_micros(analytics.account_credits_micro_usd),
                        Format::usd_micros(analytics.diem_credits_micro_usd)
                    ))
                    .right(range_controls)
                    .render(cx),
            )
            .child(
                UiSurface::group_box("cloud-spend-chart-group", cx)
                    .p_3()
                    .gap_2()
                    .when(analytics.unresolved_turns > 0, |el| {
                        el.child(
                            PostureBanner::new(
                                NoticeTone::SecurityOrange,
                                format!(
                                    "{} with unresolved cost",
                                    Format::plural(analytics.unresolved_turns, "turn", "turns")
                                ),
                            )
                            .body("Interrupted or unpriced turns stay unresolved and never fake $0.")
                            .render(cx),
                        )
                    })
                    .when(analytics.total_turns == 0, |el| {
                        el.child(UiSurface::quiet("No cloud spend recorded in this range yet.", cx))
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
                                        format!("${v:.2} ({})", Format::plural(p.turns, "turn", "turns")).into()
                                    })
                                    .tick_margin(2)
                                    .appear(false),
                            ),
                        )
                    })
                    .when(ui.csv_export_preview_open, |el| {
                        let recent = &analytics.recent_events;
                        let sample = format_cloud_activity_csv(&recent[..recent.len().min(4)]);
                        el.child(UiSurface::inset_text(
                            format!(
                                "15-column formula-safe CSV preview (zero prompts/keys):\n{}",
                                Format::end_truncate(&sample, 420)
                            ),
                            true,
                            cx,
                        ))
                    }),
            )
            .child(
                CatalogWorkbench::new(
                    [
                        "cloud-provider-filter",
                        "cloud-provider-gallery",
                        "cloud-provider-gallery-empty",
                        "cloud-clear-tag-filters",
                    ],
                    [
                        "Filter providers",
                        "Clear filters",
                        "No providers match.",
                        "Try a different name or clear the filters.",
                    ],
                    stamp.service_generation,
                    (190., 260., 10.),
                    self.provider_cards(filtered, taxonomy, dark, cx),
                )
                .heading("Cloud Providers", Some(allowed_count))
                .filter_bar(tags, !ui.selected_tags.is_empty(), move |_, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        ws.update_cloud_ui(cx, |st| st.selected_tags.clear())
                    });
                }),
            )
            .child(self.render_cloud_waterfall_section(ui, schemas, stamp, break_mode, cx))
            .child(self.render_cross_rail_bridge_card(ui, stamp, cx))
            .child(self.render_terms_and_vault_card(ui, cx));
        UiSurface::scroll_pane("cloud-overview-scroll").child(content)
    }

    fn render_cloud_waterfall_section(
        &self,
        ui: &CloudUiState,
        schemas: &[CloudProviderSchema],
        stamp: CloudPostureStamp,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut tiers = Vec::new();
        for (idx, &(title, tone, badge, keys)) in super::CLOUD_PROVIDER_TIERS.iter().enumerate() {
            let strategy = ui
                .waterfall_tier_strategies
                .get(idx)
                .copied()
                .unwrap_or(TierStrategy::Priority);
            let allowed_keys: Vec<_> = keys
                .iter()
                .copied()
                .filter(|&k| {
                    is_cloud_tab_allowed(
                        CloudTab::Provider(k),
                        stamp.effective_profile,
                        stamp.offline,
                    )
                })
                .collect();
            if allowed_keys.is_empty() {
                continue;
            }
            let enabled_count = allowed_keys
                .iter()
                .filter(|&&k| {
                    schemas
                        .iter()
                        .find(|s| s.key == k)
                        .is_some_and(|s| s.platform_supported)
                        && !(k == CloudProviderKey::Chutes && ui.chutes_e2ee_enabled)
                })
                .count();
            let mut weight_slot = 0usize;
            let entries: Vec<WaterfallEntry> = allowed_keys
                .into_iter()
                .filter_map(|key| {
                    let schema = schemas.iter().find(|s| s.key == key)?;
                    let disabled = !schema.platform_supported
                        || (key == CloudProviderKey::Chutes && ui.chutes_e2ee_enabled);
                    let via_tor = ui.provider_uses_tor(key, stamp.effective_profile);
                    let cooldown =
                        waterfall_entry_cooldown(key, disabled, via_tor, ui, stamp, break_mode);
                    let pinned = matches!(
                        key,
                        CloudProviderKey::Pearl
                            | CloudProviderKey::Antseed
                            | CloudProviderKey::Blackthorn
                    ) || (key == CloudProviderKey::Orbio
                        && ui.orbio_mode == OrbioModeTab::Incognito);
                    let weight_pct = if strategy == TierStrategy::WeightedRoundRobin
                        && !disabled
                        && enabled_count > 0
                    {
                        let base = 100 / enabled_count;
                        let rem = 100 % enabled_count;
                        let pct = (base + usize::from(weight_slot < rem)).min(100) as u8;
                        weight_slot += 1;
                        Some(pct)
                    } else {
                        None
                    };
                    let route_id = key.active_route_id(ui);
                    let has_key = ui.vault_snapshot.configured_keys.contains_key(route_id);
                    let meta = if pinned {
                        "Pinned · no auto-failover"
                    } else if via_tor {
                        Format::pick(has_key, "Tor · Key saved", "Tor")
                    } else {
                        Format::pick(has_key, "Direct · Key saved", "Direct")
                    };
                    let mut entry = WaterfallEntry::new(
                        format!("cloud-wf-entry-{}", key.id()),
                        super::cloud_provider_display_label(key),
                    )
                    .subtitle(schema.subtitle)
                    .mark(super::cloud_provider_mark(key, 18.0, cx))
                    .meta(meta)
                    .cooldown(cooldown)
                    .enabled(!disabled)
                    .trailing(Btn::v_ghost(
                        format!("cloud-wf-open-{}", key.id()),
                        "Configure",
                        move |this, cx| {
                            this.update_cloud_ui(cx, |st| st.active_tab = CloudTab::Provider(key));
                        },
                        cx,
                    ));
                    if let Some(pct) = weight_pct {
                        entry = entry.weight_pct(pct);
                    }
                    Some(entry)
                })
                .collect();
            let strat_id = match idx {
                0 => "wf-strat-0",
                1 => "wf-strat-1",
                2 => "wf-strat-2",
                _ => "wf-strat-3",
            };
            let strat_picker = SectionTabs::view_choices(
                strat_id,
                &[
                    (TierStrategy::Priority, "Priority"),
                    (TierStrategy::WeightedRoundRobin, "Weighted RR"),
                    (TierStrategy::FailoverOnly, "Failover"),
                ],
                strategy,
                move |this, next, cx| {
                    this.update_cloud_ui(cx, |st| {
                        if let Some(slot) = st.waterfall_tier_strategies.get_mut(idx) {
                            *slot = next;
                        }
                    });
                },
                cx,
            );
            let tier = WaterfallTier::new(
                format!("cloud-wf-tier-{}", idx + 1),
                idx + 1,
                title,
                strategy,
            )
            .posture(badge, tone)
            .header_action(strat_picker)
            .entries(entries);
            tiers.push(tier);
        }
        UiSurface::col()
            .id("cloud-waterfall-section")
            .gap_2()
            .child(
                PageHeader::new("Multi-Tier Cloud Waterfall")
                    .compact()
                    .subtitle(
                        "Privacy-ordered failover tiers with Weighted RR & cooldown tracking. \
                         Pinned routes never silently fail over.",
                    )
                    .right(Btn::v_ghost(
                        "cloud-waterfall-toggle",
                        Format::pick(ui.waterfall_expanded, "Hide Waterfall", "Show Waterfall"),
                        |this, cx| {
                            this.update_cloud_ui(cx, |st| {
                                st.waterfall_expanded = !st.waterfall_expanded
                            });
                        },
                        cx,
                    ))
                    .render(cx),
            )
            .when(ui.waterfall_expanded, |col| {
                col.child(
                    WaterfallTierList::new("cloud-waterfall-tiers")
                        .tiers(tiers)
                        .empty_message("No cloud tiers available in this privacy profile.")
                        .render(cx),
                )
            })
    }

    fn bridge_asset_bar(
        &self,
        prefix: &'static str,
        assets: impl Iterator<Item = BridgeAsset>,
        active: BridgeAsset,
        apply: fn(&mut CloudUiState, BridgeAsset),
        cx: &mut Context<Self>,
    ) -> Div {
        UiSurface::row_wrap().gap_1().children(assets.map(|asset| {
            Btn::v_choice(
                format!("{prefix}-{}", asset.id()),
                asset.short_label(),
                active == asset,
                move |this, cx| {
                    this.update_cloud_ui(cx, |st| {
                        apply(st, asset);
                        st.invalidate_bridge_quote();
                    });
                },
                cx,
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
        let quote = ui.bridge_live_quote.as_ref();
        let same_tx = quote.is_none_or(|q| q.via_tor == ui.token_tor);
        let note = ui
            .bridge_status_note
            .as_ref()
            .filter(|_| same_tx)
            .and_then(|n| n.current(stamp))
            .map(str::to_owned);
        let live_quote = quote.filter(|q| same_tx && q.stamp == stamp);
        let burn_sub = match &ui.bridge_journal_note {
            Some(err) => format!("{err} · Max fee cap $25"),
            None => format!(
                "Pending CCTP burns: {} · Circle Gateway & Relay.link · Max fee cap $25",
                ui.bridge_pending_burns_count
            ),
        };
        let anonymous = stamp.effective_profile == SecurityProfile::AnonCloud;
        let blocked_notice = (anonymous || tor_stopped).then(|| {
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
            PostureBanner::new(NoticeTone::SecurityOrange, title)
                .body(detail)
                .maybe_action(anonymous.then(|| {
                    Btn::act(
                        "cloud-bridge-open-settings",
                        "Open Settings",
                        Btn::Ghost,
                        cx.listener(|this, _, w, cx| {
                            this.open_settings_at(SettingsAnchor::Connections, w, cx);
                        }),
                    )
                    .into_any_element()
                }))
                .padded(cx)
        });
        let origins = BridgeAsset::ALL.into_iter();
        let busy = ui.bridge_quote.busy;
        let amounts = UiSurface::row_wrap()
            .children(origin.presets().iter().map(|&amt| {
                Btn::v_choice(
                    format!("bridge-amt-{amt}"),
                    amt,
                    ui.bridge_amount_preset == amt,
                    move |this, cx| {
                        this.update_cloud_ui(cx, |st| {
                            st.bridge_amount_preset = amt;
                            st.invalidate_bridge_quote();
                        });
                    },
                    cx,
                )
            }))
            .child(Btn::view(
                "cloud-bridge-preview-quote",
                Format::pick(busy, "Fetching…", "Preview Live Quote"),
                Btn::Primary,
                !allowed || busy,
                Self::trigger_live_bridge_quote,
                cx,
            ))
            .when(busy, |row| {
                row.child(Btn::v_ghost(
                    "cloud-bridge-cancel-quote",
                    "Cancel",
                    |this, cx| this.update_cloud_ui(cx, CloudUiState::cancel_bridge_quote),
                    cx,
                ))
            });
        FormPageBuilder::new("cloud-cross-rail-bridge-wrap")
            .section_sub(
                "cloud-cross-rail-bridge-group",
                "Cross-Rail Bridge · Arc / Circle Gateway / CCTP",
                "Move funds between Base USDC, Arc USDC, Tempo USDC.e, and Ethereum ETH.",
                cx,
            )
            .when_some(blocked_notice, FormPageBuilder::row)
            .sub(
                "Origin rail",
                origin.gas_summary(),
                self.bridge_asset_bar(
                    "bridge-orig",
                    origins.clone(),
                    origin,
                    |st, asset| {
                        st.bridge_origin = asset;
                        st.bridge_amount_preset = asset.presets()[0];
                        if st.bridge_dest == asset {
                            st.bridge_dest = BridgeAsset::ALL
                                .into_iter()
                                .find(|a| *a != asset)
                                .unwrap_or(BridgeAsset::ArcUsdc);
                        }
                    },
                    cx,
                ),
                cx,
            )
            .sub(
                "Destination rail",
                circle,
                self.bridge_asset_bar(
                    "bridge-dest",
                    origins.filter(|a| *a != origin),
                    dest,
                    |st, a| st.bridge_dest = a,
                    cx,
                ),
                cx,
            )
            .sub(
                "Amount preset & CCTP / Circle Gateway lifecycle",
                burn_sub,
                amounts,
                cx,
            )
            .when_some(live_quote, |f, lq| {
                let q = &lq.quote;
                let route_detail = match (&q.base_permit, &q.deposit_address) {
                    (Some(p), _) => {
                        let exp = DateTime::<Utc>::from_timestamp(p.valid_before as i64, 0)
                            .map(|dt| dt.format("%H:%M:%S UTC").to_string())
                            .unwrap_or_else(|| p.valid_before.to_string());
                        format!(
                            "Gasless Base EIP-3009 permit ({}) · expires {exp} · spender {}",
                            p.api,
                            Format::middle_truncate(&p.to, 18)
                        )
                    }
                    (_, Some(dep)) => {
                        format!(
                            "Deposit address route · to {}",
                            Format::middle_truncate(dep, 20)
                        )
                    }
                    _ => "Relay.link execution route".into(),
                };
                let cctp_note = lq
                    .circle_cctp_fee_bps
                    .map(|bps| format!(" · Circle IRIS CCTP min fee: {bps} bps"))
                    .unwrap_or_default();
                let fees = format!(
                    "Relayer ${} · Gas ${} · Total ${:.2} · ETA ~{}s · {}{cctp_note}",
                    q.relayer_fee_usd,
                    q.gas_fee_usd,
                    q.total_fee_usd(),
                    q.time_estimate_seconds,
                    Format::pick(lq.via_tor, "Tor circuit", "Direct HTTPS")
                );
                f.row(
                    v_flex()
                        .id("cloud-bridge-live-quote-box")
                        .px_3()
                        .py_2p5()
                        .gap_1()
                        .when_some(lq.policy_violation.clone(), |el, viol| {
                            el.child(
                                PostureBanner::new(
                                    NoticeTone::ErrorRed,
                                    "Blocked by Cross-Rail Bridge Policy",
                                )
                                .body(viol)
                                .render(cx),
                            )
                        })
                        .when(!lq.wallet_ready, |el| {
                            el.child(
                                PostureBanner::new(
                                    NoticeTone::SecurityOrange,
                                    "Read-only fee estimate (local wallet not created yet)",
                                )
                                .body(
                                    "Create self-custodial wallets for both chains before signing \
                                     a bridge transfer.",
                                )
                                .render(cx),
                            )
                        })
                        .child(UiSurface::heading_xs(format!(
                            "{} (~${})",
                            bridge_amounts(q),
                            q.amount_out_usd
                        )))
                        .child(UiSurface::quiet(fees, cx))
                        .child(UiSurface::selectable_mono(
                            "cloud-bridge-quote-route",
                            format!(
                                "{route_detail} · requestId {}",
                                Format::middle_truncate(&q.request_id, 24)
                            ),
                            cx,
                        )),
                )
            })
            .row(
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(UiSurface::quiet(
                        CrossRailBridgePolicy::privacy_notice(origin, dest),
                        cx,
                    ))
                    .when_some(note, |el, n| el.child(div().text_xs().child(n))),
            )
            .finish(cx)
    }

    fn render_terms_and_vault_card(
        &self,
        ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let unavailable = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let mut page = FormPageBuilder::new("cloud-terms-vault-wrap")
            .section_sub(
                "cloud-terms-vault-group",
                "Terms Gate & .cloakvault Recovery",
                "Portable PBKDF2-HMAC-SHA512 (600k) + ChaCha20-Poly1305 encrypted wallet backup.",
                cx,
            )
            .row(Row::check(
                format!("Self-Custodial Terms Gate (v{CURRENT_WALLET_TERMS_VERSION})"),
                "Required before funding wallets, opening Tempo channels, or bridging.",
                (
                    "cloud-terms-accept-checkbox",
                    Format::pick(ui.terms_accepted, "Accepted", "Accept terms"),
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
            ))
            .sub(
                ".cloakvault Encrypted Backup & Recovery",
                "Inspect disk archives, verify/decrypt backups, or export/import 0600 encrypted archives.",
                Btn::act(
                    "cloud-vault-toggle",
                    Format::pick(ui.vault_panel_open, "Hide Recovery", "Manage .cloakvault…"),
                    Btn::Ghost,
                    cx.listener(|this, _, w, cx| {
                        if this.overview_ui_mut(cx).vault_panel_open {
                            this.clear_vault_passphrase_inputs(w, cx);
                        }
                        this.update_cloud_ui(cx, |st| st.vault_panel_open = !st.vault_panel_open);
                    }),
                ),
                cx,
            );
        if ui.vault_panel_open {
            let disabled = unavailable || ui.vault_op.busy;
            let picker = |id: &'static str, label: &'static str, action: VaultAction| {
                let kind = if action == VaultAction::Export {
                    Btn::Primary
                } else {
                    Btn::Ghost
                };
                Btn::of(
                    id,
                    label,
                    kind,
                    disabled || (action.needs_terms() && !ui.terms_accepted),
                    cx.listener(move |this, _, w, cx| this.trigger_vault_picker(action, w, cx)),
                )
            };
            page = page.row(
                v_flex()
                    .px_3()
                    .py_2p5()
                    .gap_2()
                    .child(UiSurface::quiet(
                        "Format: regents-cloak-wallet-vault v1 · PBKDF2-HMAC-SHA512 (600,000 iters) + ChaCha20-Poly1305 + versioned AAD.",
                        cx,
                    ))
                    .when(!unavailable, |el| {
                        el.children(
                            ["cloud-vault-passphrase-input", "cloud-vault-confirm-input"]
                                .into_iter()
                                .zip(ui.vault_inputs())
                                .filter_map(|(id, i)| {
                                    i.map(|s| Input::new(&s).id(id).mask_toggle().w_full())
                                }),
                        )
                    })
                    .child(
                        UiSurface::row_wrap()
                            .gap_1()
                            .child(Btn::of(
                                "cloud-vault-inspect-btn",
                                Format::pick(ui.vault_op.busy, "Scanning…", "Inspect Disk & Keystore"),
                                Btn::Ghost,
                                disabled,
                                cx.listener(|this, _, _, cx| this.trigger_vault_disk_inspect(cx)),
                            ))
                            .child(Btn::of(
                                "cloud-vault-passphrase-btn",
                                Format::pick(
                                    ui.vault_passphrase_input.is_some(),
                                    "Focus Passphrase",
                                    "Enter Passphrase…",
                                ),
                                Btn::Ghost,
                                disabled,
                                cx.listener(|this, _, w, cx| this.focus_vault_passphrase(w, cx)),
                            ))
                            .child(picker("cloud-vault-export-btn", "Export .cloakvault…", VaultAction::Export))
                            .child(picker("cloud-vault-verify-btn", "Verify .cloakvault…", VaultAction::Verify))
                            .child(picker("cloud-vault-import-btn", "Import .cloakvault…", VaultAction::Import)),
                    )
                    .when_some(ui.vault_disk_report.as_ref(), |el, rep| {
                        let bad = rep.keystore_corrupt
                            || rep.corrupt_envelopes > 0
                            || rep.symlink_refused > 0;
                        let detail = if rep.corrupt_details.is_empty() {
                            format!(
                                "Scanned {} · Keystore: {} · {} · {}.",
                                Format::middle_truncate(&rep.scanned_dir, 46),
                                rep.keystore_status,
                                Format::plural(rep.local_wallet_count, "wallet", "wallets"),
                                Format::plural(rep.configured_key_count, "API key", "API keys")
                            )
                        } else {
                            format!(
                                "Keystore: {} · Issues: {}",
                                rep.keystore_status,
                                Format::end_truncate(&rep.corrupt_details.join("; "), 180)
                            )
                        };
                        el.child(
                            PostureBanner::new(
                                if bad { NoticeTone::ErrorRed } else { NoticeTone::LiveGreen },
                                format!(
                                    "Disk Inspect: {} valid · {} corrupt · {} symlink refused",
                                    rep.valid_envelopes, rep.corrupt_envelopes, rep.symlink_refused
                                ),
                            )
                            .body(detail)
                            .render(cx),
                        )
                    })
                    .when_some(ui.vault_status_note.clone(), |el, n| {
                        el.child(div().text_xs().child(n))
                    }),
            );
        }
        page.finish(cx)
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
                    UiSurface::card(format!("provider-card-{}", key.id()), cx),
                    cx.weak_entity(),
                    (&pins, format!("cloud.{}", key.id())),
                    &schema.display_name,
                    (format!("open-provider-{}", key.id()), "Configure"),
                    cx,
                    move |this, _, cx| {
                        this.update_cloud_ui(cx, |st| st.active_tab = CloudTab::Provider(key))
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
                            .map(|m| render_privacy_tag_chip(m, dark))
                    })
                });
                let text = format!("{} {} {}", schema.display_name, key.id(), schema.subtitle)
                    .to_lowercase();
                let tile = card
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(super::cloud_provider_mark(key, 20., cx))
                            .child(
                                UiSurface::heading_sm(schema.display_name.clone())
                                    .flex_1()
                                    .min_w_0(),
                            ),
                    )
                    .child(UiSurface::quiet(schema.subtitle, cx))
                    .child(UiSurface::row_wrap().mt_auto().children(chips))
                    .child(actions.justify_end());
                (text, tile)
            })
            .collect()
    }

    fn cloud_activity_events(&self, mode: BreakUiMode) -> Vec<CloudActivityEvent> {
        if mode != BreakUiMode::Normal {
            return build_cloud_activity_events(mode);
        }
        self.service
            .boundless_activity()
            .iter()
            .map(CloudActivityEvent::from_spend_receipt)
            .collect()
    }

    pub(super) fn render_cloud_activity_tab(
        &self,
        _ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let evs = self.cloud_activity_events(self.break_ui_mode(cx));
        let count = evs.len();
        v_flex()
            .id("cloud-activity-surface")
            .size_full()
            .min_w_0()
            .p_4()
            .gap_3()
            .child(
                PageHeader::new(format!(
                    "Cloud Activity Ledger ({})",
                    Format::plural(count, "event", "events")
                ))
                .compact()
                .subtitle("Virtualized metadata-only ledger (zero prompt text or API keys stored).")
                .right(UiSurface::quiet("Virtualized · 0 pagination footers", cx))
                .render(cx),
            )
            .child(VirtualList::or_empty(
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
                    VirtualList::flex(
                        "cloud-activity-virtual-frame",
                        240.0,
                        uniform_list("cloud-activity-uniform-list", count, rows).size_full(),
                        cx,
                    )
                },
            ))
    }
}

fn activity_row(ix: usize, event: &CloudActivityEvent, cx: &App) -> AnyElement {
    let cost = event
        .compute_value_micro_usd
        .map(Format::usd_micros)
        .unwrap_or_else(|| "Cost unknown".into());
    let status = match event.status {
        CloudUsageStatus::Settled => "Settled",
        CloudUsageStatus::Estimated => "Estimated",
        CloudUsageStatus::Unresolved => "Pending",
        CloudUsageStatus::Released => "Released",
        CloudUsageStatus::Failed => "Stopped",
    };
    let right = h_flex()
        .gap_2()
        .items_center()
        .child(UiSurface::quiet(status, cx))
        .child(UiSurface::heading_xs(cost).font_features(ThemeTokens::tabular_nums()));
    VirtualList::row(
        ("cloud-act-row", ix),
        48.0,
        cx.theme().border,
        format!(
            "{} · {}",
            event.rail_label,
            Format::middle_truncate(&event.model, 36)
        ),
        Some(
            format!(
                "{} · {}",
                Format::end_truncate(&event.app_name, 34),
                event.timestamp.format("%b %d · %H:%M UTC")
            )
            .into(),
        ),
        right,
        cx,
    )
    .into_any_element()
}
