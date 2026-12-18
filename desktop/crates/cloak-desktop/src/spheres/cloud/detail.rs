//! ONE parameterized `CloudProviderDetailView` driven by `CloudProviderSchema`,
//! resolving routes strictly by stable `route_id` (zero silent fallback to Blackthorn)
//! and storing input subscriptions in `CloudSphereGlobal` for clean per-window eviction.

use super::break_ui::preview_near_traces;
use super::overview::render_privacy_tag_chip;
use super::schema::{
    BLACKTHORN_EXPECTED_POLICY_SHA256, BLACKTHORN_LIVE_POLICY, BLACKTHORN_PINNED_MPC_PARTIES,
    CloudProviderKey, CloudProviderSchema, CloudTab, account_linkage_label, cancellation_label,
    compute_blackthorn_policy_sha256, execution_location_label, is_cloud_tab_allowed,
    plaintext_access_label, tor_support_label, verification_status_label,
};
use super::state::{
    CloudPostureStamp, CloudSphereGlobal, CloudUiState, OpenGradientTab, OrbioModeTab,
    ProviderHealthReport, ProviderVaultSnapshot, StampedNote, VeniceLiveRateRow,
    VeniceLiveSnapshot, discover_live_tor_proxy_in, mask_secret_hint,
};
use crate::runtime_packs::{RuntimePackStatus, inspect_single_pack_readonly};
use crate::state::{
    AbortSlot, CloakSphere, GuardToken, MissingPack, Readiness, ReadinessChecks, readiness,
    spawn_guarded,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::cloud_usage::VeniceAccountStatus;
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey as SecretBuf};
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::hyperv_guest::zkapi_supported_on_platform;
use cloak_core::opengradient::registry::fetch_active_tees;
use cloak_core::opengradient::x402::fetch_opg_wallet_status;
use cloak_core::opengradient::{
    OG_BASE_MAINNET_RPC, OG_DEFAULT_EXCLUDED_TEE_IDS, OG_REGISTRY_RPC_URL, OG_TEE_REGISTRY_ADDRESS,
};
use cloak_core::orbio::broker::OrbioNetworkBroker;
use cloak_core::orbio::oauth::OrbioOAuthManager;
use cloak_core::orbio::{ORBIO_API_V1_BASE, ORBIO_MAC_REDIRECT_URI, OrbioConnectionState};
use cloak_core::pearl::{
    PearlConnectionProfile, PearlResidency, StorePromptsPosture, mutate_pearl_state,
    pearl_state_path, validate_custom_base_url,
};
use cloak_core::provider_registry::{
    EvaluatedPrivacyTaxonomy, ExecutionLocation, PaymentVisibility, ProviderAuthType,
    ProviderDefinition, ProviderRegistry,
};
use cloak_core::security_profile::{PlatformKind, SecurityProfile};
use cloak_core::state::constant_time_eq;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_core::vault::WalletKind;
use cloak_core::{
    TorSocksResolver, build_strict_loopback_client, fetch_and_verify_blackthorn_attestation,
    fetch_gray_catalog_snapshot, fetch_gray_key_status, probe_blackthorn_bridge,
    validate_blackthorn_port,
};
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    OWNED_CLIPBOARD_MARKER, random_clipboard_salt, salted_clipboard_digest,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, action_group, action_row, banner, btn, btn_pair,
    check_row, choice_btn, choice_strip, col, empty_group, end_truncate, format_thousands,
    format_usd_micros, grouped_rows, human_plural, kv_row, kv_sub, maybe_group_rows, metrics_rows,
    middle_truncate, padded_quiet, pick, quiet_value, row_sub, row_wrap, scroll_pane,
    section_heading_xs, section_sub, selectable_mono, selectable_row, selectable_text, switch_row,
    v_choice, v_ghost, v_row_btn,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

// The clipboard is shared by all windows. Recopying a link restarts its timer.
#[derive(Default)]
struct CloudLinkTimer(Option<Task<()>>);
impl Global for CloudLinkTimer {}

// Vault reads and key changes can run independently of the provider's network slot.
#[derive(Default)]
struct CloudJobs {
    scope: Option<GuardToken>,
    missing_pack: Option<MissingPack>,
    scan: AbortSlot,
    key: AbortSlot,
}

#[derive(Default)]
struct CloudJobStore(BTreeMap<String, CloudJobs>);
impl Global for CloudJobStore {}

const MAX_CLOUD_HTTP_BYTES: usize = 2 * 1024 * 1024;
const MAX_VAULT_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_NEAR_ATTEST_MODEL: &str = "deepseek-ai/DeepSeek-V3.1";

macro_rules! read_http_body_bounded {
    ($resp:expr, $limit:expr) => {{
        let too_large = "Upstream response exceeded 2 MiB safety limit.";
        if $resp.content_length().is_some_and(|n| n > ($limit as u64)) {
            Err(too_large.to_owned())
        } else {
            let mut buf = Vec::new();
            loop {
                match $resp.chunk().await {
                    Ok(Some(chunk)) if buf.len().saturating_add(chunk.len()) > $limit => {
                        break Err(too_large.to_owned());
                    }
                    Ok(Some(chunk)) => buf.extend_from_slice(&chunk),
                    Ok(None) => break Ok(buf),
                    Err(e) => break Err(redacted_error(e)),
                }
            }
        }
    }};
}

fn provider_vault_route_id(key: CloudProviderKey, ui: &CloudUiState) -> &'static str {
    match key {
        CloudProviderKey::Orbio => "orbio_gateway",
        CloudProviderKey::OpenGradient => key.active_route_id(ui.orbio_mode, ui.og_mode),
        _ => key.id(),
    }
}

fn provider_wallet_kind(key: CloudProviderKey) -> Option<WalletKind> {
    match key {
        CloudProviderKey::Venice => Some(WalletKind::Venice),
        CloudProviderKey::Surplus => Some(WalletKind::Surplus),
        CloudProviderKey::Boundless => Some(WalletKind::Tempo),
        CloudProviderKey::OpenGradient => Some(WalletKind::OpenGradient),
        _ => None,
    }
}

fn provider_accepts_api_key(key: CloudProviderKey, def_opt: Option<&ProviderDefinition>) -> bool {
    if key == CloudProviderKey::Orbio {
        return true;
    }
    def_opt.is_some_and(|d| {
        matches!(
            d.auth_type,
            ProviderAuthType::BearerApiKey | ProviderAuthType::KeyOrWallet
        )
    })
}

fn redacted_error(error: impl std::fmt::Display) -> String {
    redact_diagnostic_text(&error.to_string())
}

fn nonempty_text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn valid_amount(value: Option<f64>) -> Option<f64> {
    value.filter(|n| n.is_finite() && *n >= 0.0)
}

fn usd_details(fields: impl IntoIterator<Item = (&'static str, Option<f64>)>) -> Vec<String> {
    fields
        .into_iter()
        .filter_map(|(label, value)| {
            valid_amount(value).map(|amount| format!("{label} ${amount:.2}"))
        })
        .collect()
}

fn open_existing_vault(data_dir: &Path) -> Result<Option<EncryptedCredentialStore>, String> {
    let path = data_dir.join("credentials.enc");
    let bytes = EncryptedCredentialStore::read_sealed_if_present(&path).map_err(redacted_error)?;
    bytes
        .map(|bytes| {
            EncryptedCredentialStore::open_from_bytes(path, SecretStore::new(data_dir), &bytes)
        })
        .transpose()
        .map_err(redacted_error)
}

/// Strictly side-effect-free inspection of `<data_dir>/credentials.enc` and Orbio OAuth status.
/// Never creates files, mutates records, or exposes raw API keys or private keys.
pub(super) fn inspect_credentials_vault_readonly(
    data_dir: &Path,
    profile: SecurityProfile,
) -> ProviderVaultSnapshot {
    let mut snap = ProviderVaultSnapshot {
        loaded: true,
        backing_label: SecretStore::new(data_dir).backing().label().to_owned(),
        ..Default::default()
    };

    match open_existing_vault(data_dir) {
        Ok(Some(store)) => {
            snap.backing_label = store.secret_backing_status().label;
            for pid in store.configured_provider_ids() {
                if let Some(raw) = store.provider_api_key(&pid) {
                    snap.configured_keys.insert(pid, mask_secret_hint(raw));
                }
            }
            for wallet in store.list_wallets() {
                snap.wallet_addresses
                    .entry(wallet.kind.title().to_owned())
                    .or_insert(wallet.address);
            }
        }
        Ok(None) => {}
        Err(err) => snap.vault_error = Some(err),
    }

    let has_sealed_file = |name: &str| {
        read_bounded_regular_file_if_present(&data_dir.join(name), MAX_VAULT_FILE_BYTES, name)
            .is_ok_and(|bytes| bytes.is_some())
    };
    if has_sealed_file("orbio-oauth.sealed") {
        // Use OrbioOAuthManager directly so read-only scans never open OperationJournal.
        let status = OrbioOAuthManager::new(data_dir.to_path_buf()).status(profile);
        snap.orbio_oauth_state = Some(
            match status.state {
                OrbioConnectionState::Disconnected => "Disconnected",
                OrbioConnectionState::Connected => "Connected (rotating OAuth PKCE)",
                OrbioConnectionState::SuspendedByProfile => "Suspended by Security Profile",
                OrbioConnectionState::RefreshUncertain => "Refresh uncertain — reconnect",
                OrbioConnectionState::Revoked => "Revoked — reconnect",
            }
            .to_owned(),
        );
        if let Some(info) = status.key_info
            && let Some(bal) = valid_amount(info.balance_usd)
        {
            snap.orbio_balance_label = Some(format!("${bal:.2} Orbio credit"));
        }
    }

    snap.opengradient_auth_present = has_sealed_file("opengradient-auth.sealed");
    snap
}

fn with_vault_lock<T>(
    dir: &Path,
    action: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let path = dir.join("credentials.enc");
    cloak_core::storage::with_file_lock(&path, || Ok::<_, std::io::Error>(action(&path)))
        .map_err(redacted_error)?
}

fn save_provider_api_key_in(
    data_dir: &Path,
    route_id: &str,
    raw_key: SecretBuf,
) -> Result<String, String> {
    let trimmed = raw_key.trim();
    if trimmed.is_empty() {
        return Err("Enter a non-empty API key before saving.".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("API key must not contain control or newline characters.".into());
    }
    with_vault_lock(data_dir, |path| {
        reject_symlink_path(path).map_err(redacted_error)?;
        let mut store = EncryptedCredentialStore::open(path, SecretStore::new(data_dir))
            .map_err(redacted_error)?;
        store
            .set_provider_api_key(route_id, Some(trimmed.to_owned()))
            .map_err(redacted_error)?;
        Ok(mask_secret_hint(trimmed))
    })
}

fn clear_provider_api_key_in(data_dir: &Path, route_id: &str) -> Result<(), String> {
    with_vault_lock(data_dir, |_| {
        let Some(mut store) = open_existing_vault(data_dir)? else {
            return Ok(());
        };
        store
            .set_provider_api_key(route_id, None)
            .map_err(redacted_error)
    })
}

fn extract_http_error_summary(status: u16, body: &[u8]) -> String {
    let parsed_msg = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        v.pointer("/error/message")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("detail"))
            .or_else(|| v.get("error"))
            .and_then(nonempty_text)
            .map(redact_diagnostic_text)
    });
    let detail = parsed_msg.unwrap_or_else(|| match status {
        401 => "Unauthorized — API key or OAuth session was rejected.".into(),
        402 => "Insufficient account credits (HTTP 402).".into(),
        403 => "Forbidden by provider policy or key scope.".into(),
        404 => "Health/balance endpoint returned HTTP 404.".into(),
        429 => "Rate limited by upstream provider.".into(),
        _ => format!("Upstream returned HTTP {status}."),
    });
    format!("HTTP {status}: {}", end_truncate(&detail, 140))
}

fn parse_venice_rate_limits_body(
    body: &[u8],
    via_tor: bool,
    stamp: CloudPostureStamp,
) -> Option<(VeniceLiveSnapshot, bool)> {
    let parsed = VeniceAccountStatus::parse_rate_limits_body(body, via_tor)?;
    let mut tiers = BTreeMap::new();
    if let Ok(root) = serde_json::from_slice::<Value>(body) {
        let list = root
            .pointer("/data/rateLimits")
            .or_else(|| root.get("rateLimits"))
            .and_then(Value::as_array);
        for entry in list.into_iter().flatten() {
            if let (Some(id), Some(tier)) = (
                entry.get("apiModelId").and_then(Value::as_str),
                entry.get("tier").and_then(nonempty_text),
            ) {
                tiers.insert(id.to_owned(), tier.to_owned());
            }
        }
    }
    let rates = parsed
        .rate_limits
        .into_iter()
        .take(32)
        .map(|r| {
            let tier = tiers
                .get(&r.api_model_id)
                .cloned()
                .unwrap_or_else(|| "Private ZDR".to_owned());
            VeniceLiveRateRow {
                model_id: r.api_model_id,
                tier,
                rpm: r.rpm,
                tpm: r.tpm,
            }
        })
        .collect();
    Some((
        VeniceLiveSnapshot {
            diem_balance: valid_amount(parsed.diem_balance).map(|f| format!("{f:.2} DIEM")),
            usd_balance: valid_amount(parsed.usd_balance).map(|f| format!("${f:.2}")),
            rates,
            stamp,
        },
        parsed.access_permitted,
    ))
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn verify_openrouter_callback_state(expected: &str, returned: Option<&str>) -> bool {
    returned
        .filter(|s| !s.is_empty() && !expected.is_empty())
        .is_some_and(|got| constant_time_eq(expected.as_bytes(), got.as_bytes()))
}

fn parse_openrouter_key_summary(json: &Value) -> (String, Option<String>) {
    let data = json.get("data").unwrap_or(json);
    let label = data
        .get("label")
        .and_then(nonempty_text)
        .map(redact_diagnostic_text);
    let num = |key: &str| {
        let value = data.get(key)?;
        value.as_f64().or_else(|| value.as_str()?.parse().ok())
    };
    let mut parts = usd_details([
        ("Remaining", num("limit_remaining")),
        ("Used", num("usage")),
        ("Limit", num("limit")),
    ]);
    if data.get("is_free_tier").and_then(Value::as_bool) == Some(true) {
        parts.push("Free tier".into());
    }
    let summary = match label {
        Some(lbl) => format!("OpenRouter key '{lbl}' verified"),
        None => "OpenRouter API key verified".into(),
    };
    let detail = (!parts.is_empty()).then(|| parts.join(" · "));
    (summary, detail)
}

fn extract_https_host(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let host_port = rest.split('/').next()?;
    let host = host_port.split(':').next()?.trim();
    (!host.is_empty()).then(|| host.to_owned())
}

fn count_models_in_json(body: &[u8]) -> Option<usize> {
    let val: Value = serde_json::from_slice(body).ok()?;
    val.get("data")
        .and_then(Value::as_array)
        .or_else(|| val.get("models").and_then(Value::as_array))
        .or_else(|| val.as_array())
        .map(Vec::len)
}

struct ProviderProbeContext {
    key: CloudProviderKey,
    route_id: &'static str,
    base_url: String,
    data_dir: PathBuf,
    stamp: CloudPostureStamp,
    via_tor: bool,
    tor_proxy: Option<String>,
    chutes_e2ee_enabled: bool,
    blackthorn_port: u16,
    near_model_hint: Option<String>,
}

struct ProviderProbeOutcome {
    report: ProviderHealthReport,
    venice_live: Option<VeniceLiveSnapshot>,
    near_verified: bool,
    pearl_verified_host: Option<String>,
    blackthorn_rekor_index: Option<i64>,
    refresh_vault: bool,
}

impl ProviderProbeOutcome {
    fn from_report(
        ok: bool,
        summary: String,
        detail: Option<String>,
        stamp: CloudPostureStamp,
    ) -> Self {
        Self {
            report: ProviderHealthReport {
                ok,
                summary,
                detail,
                stamp,
            },
            venice_live: None,
            near_verified: false,
            pearl_verified_host: None,
            blackthorn_rekor_index: None,
            refresh_vault: false,
        }
    }
}

enum ProbeGetErr {
    Http(u16, Vec<u8>),
    Read(String),
    Transport(String),
}

macro_rules! probe_json_get {
    ($req:expr) => {{
        match $req.send().await {
            Ok(mut resp) => {
                let code = resp.status().as_u16();
                match read_http_body_bounded!(resp, MAX_CLOUD_HTTP_BYTES) {
                    Ok(bytes) if (200..300).contains(&code) => Ok((code, bytes)),
                    Ok(bytes) => Err(ProbeGetErr::Http(code, bytes)),
                    Err(e) => Err(ProbeGetErr::Read(e)),
                }
            }
            Err(e) => Err(ProbeGetErr::Transport(redacted_error(e))),
        }
    }};
}

async fn probe_provider_health_live(ctx: ProviderProbeContext) -> ProviderProbeOutcome {
    let profile = ctx.stamp.effective_profile;
    let offline = ctx.stamp.offline;
    let report =
        |ok, summary, detail| ProviderProbeOutcome::from_report(ok, summary, detail, ctx.stamp);
    let ok_out = |summary, detail| report(true, summary, detail);
    let fail = |summary, detail| report(false, summary, detail);

    let diagnostic = |summary: &str, error: &dyn std::fmt::Display| {
        fail(summary.to_owned(), Some(redacted_error(error)))
    };

    if offline || profile == SecurityProfile::LocalOnly {
        return fail(
            "Blocked by Local only / Offline Session".into(),
            Some("Zero network requests were sent.".into()),
        );
    }
    if profile == SecurityProfile::AnonCloud && ctx.key != CloudProviderKey::Zkapi {
        return fail(
            "Blocked under Anonymous cloud".into(),
            Some("Only Anon Inference (zkAPI over Tor) is allowed in Anonymous cloud.".into()),
        );
    }
    if ctx.key == CloudProviderKey::Chutes && ctx.chutes_e2ee_enabled {
        return fail(
            "Chutes ML-KEM-768 E2EE is not active yet".into(),
            Some("Stopped cleanly instead of downgrading to standard HTTPS.".into()),
        );
    }

    if ctx.key == CloudProviderKey::Antseed {
        let timeout = Some(Duration::from_secs(2));
        let client = match build_strict_loopback_client(timeout, Duration::from_secs(6)) {
            Ok(c) => c,
            Err(e) => return diagnostic("Loopback client unavailable", &e),
        };
        let url = format!("{}/models", ctx.base_url.trim_end_matches('/'));
        return match probe_json_get!(client.get(&url).header("Accept", "application/json")) {
            Ok((_, bytes)) => {
                let summary = match count_models_in_json(&bytes) {
                    Some(n) => format!(
                        "Antseed loopback proxy reachable ({})",
                        human_plural(n, "model", "models")
                    ),
                    None => "Antseed loopback proxy reachable (HTTP 200)".into(),
                };
                ok_out(summary, Some(url))
            }
            Err(ProbeGetErr::Http(code, bytes)) => {
                fail(extract_http_error_summary(code, &bytes), Some(url))
            }
            Err(ProbeGetErr::Read(e)) => fail(format!("Antseed read error: {e}"), Some(url)),
            Err(ProbeGetErr::Transport(e)) => {
                fail("Antseed loopback proxy unreachable".into(), Some(e))
            }
        };
    }

    if ctx.via_tor && ctx.tor_proxy.is_none() {
        return fail(
            "Tor routing is required, but no live managed Tor proxy is available".into(),
            Some("Requests stopped cleanly instead of falling back to direct HTTPS.".into()),
        );
    }

    if ctx.key == CloudProviderKey::Blackthorn {
        let bridge = match probe_blackthorn_bridge(profile, offline, ctx.blackthorn_port).await {
            Ok(bridge) if bridge.reachable => bridge,
            Ok(bridge) => return fail("Blackthorn bridge unavailable".into(), Some(bridge.detail)),
            Err(e) => return diagnostic("Could not check the Blackthorn bridge", &e),
        };
        let bundle = match fetch_and_verify_blackthorn_attestation(
            profile,
            offline,
            ctx.via_tor,
            ctx.tor_proxy.as_deref(),
        )
        .await
        {
            Ok(bundle) => bundle,
            Err(e) => return diagnostic("Could not check the live Blackthorn policy", &e),
        };
        if !bundle.verified || bundle.policy.policy_sha256 != BLACKTHORN_EXPECTED_POLICY_SHA256 {
            return fail(
                "Blackthorn policy mismatch".into(),
                Some(
                    "The live policy must match Cloak’s copy and Arcium’s published statement."
                        .into(),
                ),
            );
        }
        let route = pick(bundle.via_tor, "over Tor", "over HTTPS");
        let mut out = ok_out(
            format!("Blackthorn policy matched {route}"),
            Some(format!(
                "{} The bridge checks the GPU when you send a message.",
                bridge.detail
            )),
        );
        if bundle.transparency_logged {
            out.blackthorn_rekor_index = bundle.rekor_log_index;
        }
        return out;
    }

    if ctx.key == CloudProviderKey::Orbio {
        let orbio_path = ctx.data_dir.join("orbio-oauth.sealed");
        match read_bounded_regular_file_if_present(
            &orbio_path,
            MAX_VAULT_FILE_BYTES,
            "orbio-oauth.sealed",
        ) {
            Err(e) => return diagnostic("Orbio session file invalid", &e),
            Ok(Some(_)) => {
                let oauth = OrbioOAuthManager::with_broker(
                    ctx.data_dir.clone(),
                    OrbioNetworkBroker::new(ctx.tor_proxy.clone()),
                );
                if oauth.status(profile).state == OrbioConnectionState::Connected {
                    return match oauth
                        .refresh_key_info(profile, ctx.via_tor, chrono::Utc::now())
                        .await
                    {
                        Ok(info) => {
                            let mut parts = usd_details([
                                ("Balance", info.balance_usd),
                                ("Used", info.usage_usd),
                            ]);
                            if !info.scopes.is_empty() {
                                parts.push(format!("Scopes: {}", info.scopes.join(", ")));
                            }
                            let mut out = ok_out(
                                "Orbio OAuth session & balance verified".into(),
                                (!parts.is_empty()).then(|| parts.join(" · ")),
                            );
                            out.refresh_vault = true;
                            out
                        }
                        Err(e) => diagnostic("Orbio live balance check failed", &e),
                    };
                }
            }
            Ok(None) => {}
        }
    }

    let (api_key, wallet_addr) = match open_existing_vault(&ctx.data_dir) {
        Ok(Some(store)) if ctx.key == CloudProviderKey::OpenGradient => (
            None,
            store
                .wallet_address_for_kind(WalletKind::OpenGradient)
                .map(str::to_owned),
        ),
        Ok(Some(store)) => (
            store
                .provider_api_key(ctx.route_id)
                .map(|key| SecretBuf::new(key.to_owned())),
            None,
        ),
        Ok(None) => (None, None),
        Err(e) => return fail("Vault read failed".into(), Some(e)),
    };

    let route_via = pick(ctx.via_tor, "via Tor", "direct HTTPS");
    if ctx.key == CloudProviderKey::Gray {
        let proxy = ctx.tor_proxy.as_deref();
        if let Some(key) = api_key {
            return match fetch_gray_key_status(key.as_str(), profile, offline, ctx.via_tor, proxy)
                .await
            {
                Ok(status) => {
                    let mut details = vec![match status.balance_micro_usd {
                        Some(balance) => format!("Balance {}", format_usd_micros(balance)),
                        None => "Gray.ai did not report a balance.".into(),
                    }];
                    if let Some(remaining) = status.limit_remaining_micro_usd {
                        details.push(format!(
                            "Key limit remaining {}",
                            format_usd_micros(remaining)
                        ));
                    }
                    if status.trusted_hosts_only {
                        details.push("This key requires trusted hosts.".into());
                    }
                    ok_out(
                        format!("Gray.ai accepted your key ({route_via})"),
                        Some(details.join(" · ")),
                    )
                }
                Err(e) => diagnostic("Could not check the Gray.ai key", &e),
            };
        }
        return match fetch_gray_catalog_snapshot(profile, offline, ctx.via_tor, proxy).await {
            Ok(catalog) => ok_out(
                format!(
                    "Gray.ai lists {} ({route_via})",
                    human_plural(catalog.models.len(), "model", "models")
                ),
                Some("Add your Gray.ai API key to check your balance and chat.".into()),
            ),
            Err(e) => diagnostic("Could not load the Gray.ai catalog", &e),
        };
    }

    let tor = TorSocksResolver::new(ctx.tor_proxy.clone());
    let client = match tor.build_http_client(
        ctx.via_tor,
        Duration::from_secs(12),
        Some("Regents-Cloak-Desktop/1.0"),
        "Start Tor before probing this provider over Tor.",
        |e| e,
        |e| redact_diagnostic_text(&e),
    ) {
        Ok(c) => c,
        Err(e) => return fail("Transport setup blocked".into(), Some(e)),
    };

    let json_get = |url: &str| {
        let req = client.get(url).header("Accept", "application/json");
        match &api_key {
            Some(key) => req.bearer_auth(key.as_str()),
            None => req,
        }
    };
    match ctx.key {
        CloudProviderKey::OpenRouter | CloudProviderKey::Venice if api_key.is_some() => {
            let openrouter = ctx.key == CloudProviderKey::OpenRouter;
            let (url, failure) = if openrouter {
                (
                    "https://openrouter.ai/api/v1/key",
                    "OpenRouter health check failed",
                )
            } else {
                (
                    "https://api.venice.ai/api/v1/api_keys/rate_limits",
                    "Venice balance check failed",
                )
            };
            let bytes = match probe_json_get!(json_get(url)) {
                Ok((_, bytes)) => bytes,
                Err(ProbeGetErr::Http(code, bytes)) => {
                    return fail(extract_http_error_summary(code, &bytes), Some(url.into()));
                }
                Err(ProbeGetErr::Read(e)) => {
                    let name = pick(openrouter, "OpenRouter", "Venice");
                    return fail(format!("{name} read error: {e}"), None);
                }
                Err(ProbeGetErr::Transport(e)) => return fail(failure.into(), Some(e)),
            };
            if openrouter {
                let (summary, detail) = serde_json::from_slice::<Value>(&bytes)
                    .map(|v| parse_openrouter_key_summary(&v))
                    .unwrap_or_else(|_| ("OpenRouter key verified (HTTP 200)".into(), None));
                return ok_out(format!("{summary} ({route_via})"), detail);
            }
            let Some((live, access_permitted)) =
                parse_venice_rate_limits_body(&bytes, ctx.via_tor, ctx.stamp)
            else {
                return fail(
                    "Venice rate-limits response was unreadable JSON".into(),
                    Some(url.into()),
                );
            };
            let detail = format!(
                "DIEM: {} · USD: {} · {} rate limit(s)",
                live.diem_balance.as_deref().unwrap_or("—"),
                live.usd_balance.as_deref().unwrap_or("—"),
                live.rates.len()
            );
            let summary = if access_permitted {
                format!("Venice API key & rate limits synced ({route_via})")
            } else {
                format!("Venice API key restricted (accessPermitted=false, {route_via})")
            };
            let mut out = report(access_permitted, summary, Some(detail));
            out.venice_live = Some(live);
            return out;
        }
        CloudProviderKey::OpenGradient => {
            let tees_res = fetch_active_tees(
                &client,
                OG_REGISTRY_RPC_URL,
                OG_TEE_REGISTRY_ADDRESS,
                OG_DEFAULT_EXCLUDED_TEE_IDS,
            )
            .await;
            let opg_res = match wallet_addr.as_deref() {
                Some(addr) => {
                    Some(fetch_opg_wallet_status(&client, OG_BASE_MAINNET_RPC, addr).await)
                }
                None => None,
            };
            return match tees_res {
                Ok(tees) => {
                    let mut parts = vec![format!("{} active TEE(s) on-chain", tees.len())];
                    match opg_res {
                        Some(Ok(opg)) => {
                            parts.push(format!("OPG: {}", opg.opg_balance_display));
                            parts.push(format!("Permit2: {}", opg.permit2_allowance_display));
                        }
                        Some(Err(e)) => {
                            parts.push(format!("Base OPG error: {}", redacted_error(e)));
                        }
                        None => {}
                    }
                    let ok = !tees.is_empty();
                    let summary = if ok {
                        format!("OpenGradient TEE registry reachable ({route_via})")
                    } else {
                        format!("OpenGradient TEE registry returned 0 active TEEs ({route_via})")
                    };
                    report(ok, summary, Some(parts.join(" · ")))
                }
                Err(e) => diagnostic("OpenGradient TEE registry check failed", &e),
            };
        }
        CloudProviderKey::Near => {
            let base = ctx.base_url.trim_end_matches('/');
            let model = ctx
                .near_model_hint
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_NEAR_ATTEST_MODEL);
            let nonce = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            let att_url = format!(
                "{base}/attestation/report?model={}&provider=near&signing_algo=ed25519\
                 &include_tls_fingerprint=true&nonce={nonce}",
                percent_encode_query_component(model)
            );
            let req = json_get(&att_url).header("x-no-aliasing", "true");
            return match probe_json_get!(req) {
                Ok((_, bytes)) => {
                    let valid = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| {
                        let has_quote = ["intel_quote", "nvidia_payload", "signing_address"]
                            .into_iter()
                            .filter_map(|field| v.get(field))
                            .chain(v.pointer("/model_attestations/0"))
                            .any(|value| match value {
                                Value::String(text) => !text.trim().is_empty(),
                                Value::Object(fields) => !fields.is_empty(),
                                _ => false,
                            });
                        let signer = v
                            .get("signing_address")
                            .and_then(nonempty_text)
                            .map(|s| middle_truncate(s, 20));
                        has_quote.then_some(signer)
                    });
                    if let Some(signer) = valid {
                        let signer = signer
                            .map(|s| format!("Enclave signer {s} · "))
                            .unwrap_or_default();
                        let detail = format!(
                            "{signer}model {model} (full TDX/Ed25519 appraisal runs in cloak-near)"
                        );
                        let mut out = ok_out(
                            format!("NEAR Stage 1 attestation report received ({route_via})"),
                            Some(detail),
                        );
                        out.near_verified = true;
                        out
                    } else {
                        fail(
                            "NEAR attestation response missing enclave quote fields".into(),
                            Some(format!("model {model}")),
                        )
                    }
                }
                Err(ProbeGetErr::Http(code, bytes)) => fail(
                    extract_http_error_summary(code, &bytes),
                    Some(format!("model {model}")),
                ),
                Err(ProbeGetErr::Read(e)) => {
                    fail(format!("NEAR attestation read error: {e}"), None)
                }
                Err(ProbeGetErr::Transport(e)) => {
                    fail("NEAR attestation endpoint unreachable".into(), Some(e))
                }
            };
        }
        _ => {}
    }

    let base = pick(
        ctx.key == CloudProviderKey::Orbio,
        ORBIO_API_V1_BASE,
        ctx.base_url.trim_end_matches('/'),
    );
    if base.is_empty() {
        return fail("No endpoint URL configured for this provider".into(), None);
    }
    let models_url = format!("{base}/models");
    match probe_json_get!(json_get(&models_url)) {
        Ok((code, bytes)) => {
            let pearl_host = (ctx.key == CloudProviderKey::Pearl)
                .then(|| extract_https_host(base))
                .flatten();
            let auth_note = pick(api_key.is_some(), "authenticated", "unauthenticated probe");
            let models = count_models_in_json(&bytes)
                .map_or_else(|| format!("HTTP {code}"), |n| format!("{n} live models"));
            let summary = format!(
                "{} reachable · {models} ({auth_note}, {route_via})",
                ctx.key.short_label()
            );
            let mut out = ok_out(summary, Some(models_url));
            out.pearl_verified_host = pearl_host;
            out
        }
        Err(ProbeGetErr::Http(code, bytes)) => {
            fail(extract_http_error_summary(code, &bytes), Some(models_url))
        }
        Err(ProbeGetErr::Read(e)) => fail(format!("Provider read error: {e}"), Some(models_url)),
        Err(ProbeGetErr::Transport(e)) => fail(
            format!("{} endpoint unreachable", ctx.key.short_label()),
            Some(e),
        ),
    }
}

#[derive(Clone, Copy)]
struct ProviderPanel<'a> {
    schema: &'a CloudProviderSchema,
    definition: Option<&'a ProviderDefinition>,
    ui: &'a CloudUiState,
    stamp: CloudPostureStamp,
}

impl ProviderPanel<'_> {
    fn base_url(self) -> String {
        self.definition
            .map(|d| d.base_url.clone())
            .unwrap_or_default()
    }

    fn probe_button(
        self,
        id: impl Into<ElementId>,
        label: &'static str,
        disabled: bool,
        url: String,
        cx: &Context<WorkspaceWindow>,
    ) -> Button {
        let key = self.schema.key;
        let hint = self
            .schema
            .models
            .first()
            .filter(|_| key == CloudProviderKey::Near)
            .map(|model| model.upstream_model_id.clone());
        btn(
            id,
            label,
            Btn::Primary,
            disabled,
            cx.listener(move |this, _, _, cx| {
                this.trigger_provider_health_probe(key, url.clone(), hint.clone(), cx);
            }),
        )
    }
}

fn cloud_action(
    update: fn(&mut CloudUiState),
) -> impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) {
    move |view, cx| view.update_cloud_ui(cx, update)
}

fn provider_error_card(radius: f32, cx: &App) -> Div {
    col()
        .px_3()
        .gap_1()
        .rounded(px(radius))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(rgb(NoticeTone::ErrorRed.border_hex(cx.theme().is_dark())))
}

fn tor_blocked_banner(provider: &str, cx: &App) -> Div {
    banner(
        NoticeTone::SecurityOrange,
        format!("{provider} Tor routing enabled, but Tor is stopped"),
        "Requests stop cleanly instead of falling back to direct HTTPS.",
        cx,
    )
}

fn pearl_draft_text(ui: &CloudUiState, cx: &App) -> String {
    ui.pearl_url_input
        .as_ref()
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_else(|| ui.pearl_custom_url_draft.clone())
}

impl CloudPostureStamp {
    pub(super) fn matches_session(self, session: &cloak_desktop_service::ServiceSnapshot) -> bool {
        !session.locked
            && session.service_generation == self.service_generation
            && session.policy_epoch == self.policy_epoch
    }

    fn note(self, text: impl Into<String>) -> StampedNote {
        StampedNote {
            text: text.into(),
            stamp: self,
        }
    }
}

impl CloudUiState {
    fn needs_lock_cleanup(&self) -> bool {
        self.last_observed_locked != Some(true)
            || !self.provider_key_inputs.is_empty()
            || self.vault_passphrase_input.is_some()
            || self.vault_confirm_input.is_some()
            || self.pearl_url_input.is_some()
            || self.openrouter_pending_pkce.is_some()
            || self.orbio_auth_url.is_some()
    }

    fn clear_provider_checks(&mut self) {
        self.provider_health.clear();
        self.near_proof_verified_stamp = None;
        self.blackthorn_policy_verified_stamp = None;
        self.blackthorn_rekor_index = -1;
        self.pearl_residency_verified_stamp = None;
        self.pearl_residency_verified_host = None;
        self.venice_live = None;
    }

    fn checking_keys(&self) -> bool {
        self.vault_scan_busy || self.provider_key_busy || !self.vault_snapshot.loaded
    }
}

impl WorkspaceWindow {
    fn cloud_state<'a>(&self, cx: &'a App) -> Option<&'a CloudUiState> {
        cx.try_global::<CloudSphereGlobal>()?
            .0
            .windows
            .get(&self.window_id)
    }

    fn cloud_state_mut<'a>(&self, cx: &'a mut App) -> &'a mut CloudUiState {
        cx.default_global::<CloudSphereGlobal>()
            .entry_mut(&self.window_id)
    }

    fn cloud_scope(&self, cx: &App) -> Option<GuardToken> {
        if self.active_sphere != CloakSphere::Cloud || self.is_any_break_ui_active(cx) {
            return None;
        }
        let st = self.cloud_state(cx)?;
        let session = self.session.read(cx);
        if !is_cloud_tab_allowed(
            st.active_tab,
            session.security_profile,
            session.offline_session_enforced,
        ) {
            return None;
        }
        let (route, via_tor) = match st.active_tab {
            CloudTab::Provider(key) => (
                key.active_route_id(st.orbio_mode, st.og_mode),
                st.provider_uses_tor(key, session.security_profile),
            ),
            CloudTab::Overview => ("overview", false),
            CloudTab::Activity => ("activity", false),
        };
        GuardToken::from_session(session, st.refresh_generation, Some(route), via_tor)
    }

    fn sync_cloud_jobs(&self, cx: &mut Context<Self>) {
        let scope = self.cloud_scope(cx);
        let jobs = cx
            .default_global::<CloudJobStore>()
            .0
            .entry(self.window_id.clone())
            .or_default();
        if jobs.scope == scope {
            return;
        }
        jobs.scope = scope;
        jobs.missing_pack = None;
        jobs.scan.cancel();
        jobs.key.cancel();
        let Some(st) = cx
            .default_global::<CloudSphereGlobal>()
            .0
            .windows
            .get_mut(&self.window_id)
        else {
            return;
        };
        st.provider_health_abort.cancel();
        st.provider_health_gen = st.provider_health_gen.saturating_add(1);
        st.vault_scan_gen = st.vault_scan_gen.saturating_add(1);
        st.provider_key_gen = st.provider_key_gen.saturating_add(1);
        st.provider_health_busy = None;
        st.vault_scan_busy = false;
        st.vault_snapshot = ProviderVaultSnapshot::default();
        st.clear_provider_checks();
        st.status_notice = None;
        st.provider_key_busy = false;
        cx.notify();
    }

    fn cloud_guard(
        &self,
        cx: &App,
        start: CloudPostureStamp,
        generation: fn(&CloudUiState) -> u64,
    ) -> Option<GuardToken> {
        let mut token = self.cloud_scope(cx)?;
        let st = self.cloud_state(cx)?;
        if st.live_stamp(
            token.policy_epoch,
            token.service_gen,
            token.profile,
            token.offline,
            token.tor_available,
        ) != start
        {
            return None;
        }
        token.domain_gen = generation(st);
        Some(token)
    }

    pub(super) fn live_cloud_stamp(&self, cx: &App) -> Option<CloudPostureStamp> {
        if self.session.read(cx).locked {
            return None;
        }
        let s = self.service.snapshot().ok().filter(|s| !s.locked)?;
        let st = self.cloud_state(cx)?;
        let profile = if s.offline_session_enforced {
            SecurityProfile::LocalOnly
        } else {
            s.security_profile
        };
        Some(st.live_stamp(
            s.policy_epoch,
            s.service_generation,
            profile,
            s.offline_session_enforced,
            s.tor_available,
        ))
    }

    fn live_cloud_ctx(&self, cx: &App) -> Option<(CloudUiState, CloudPostureStamp)> {
        let live = self.live_cloud_stamp(cx)?;
        Some((
            cx.global::<CloudSphereGlobal>().read_for(&self.window_id),
            live,
        ))
    }

    fn copy_cloud_auth_link(&self, provider: CloudProviderKey, cx: &mut Context<Self>) {
        let Some((ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        if live.effective_profile != SecurityProfile::PrivateCloud {
            return;
        }
        let url = match provider {
            CloudProviderKey::Orbio => ui
                .orbio_auth_url
                .filter(|n| n.stamp == live)
                .map(|n| n.text),
            CloudProviderKey::OpenRouter => ui
                .openrouter_pending_pkce
                .filter(|p| p.expires_at_unix > chrono::Utc::now().timestamp())
                .map(|p| p.auth_url),
            _ => None,
        };
        let Some(url) = url else {
            return self.update_cloud_ui(cx, |st| {
                st.set_notice("That link has expired. Start sign-in again.", live);
            });
        };
        let salt = random_clipboard_salt();
        let digest = salted_clipboard_digest(&salt, &url);
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        let svc = self.service.clone();
        let _ = svc.set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
        let timer = cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            cx.update(|cx| {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .map(SecretBuf::new);
                if text
                    .is_some_and(|s| constant_time_eq(&salted_clipboard_digest(&salt, &s), &digest))
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                    let _ = svc.set_owned_clipboard_secret(None);
                }
            });
        });
        cx.default_global::<CloudLinkTimer>().0 = Some(timer);
        self.update_cloud_ui(cx, |st| {
            st.set_notice("Sign-in link copied. It clears in 30 seconds.", live)
        });
    }

    fn cloud_sw(
        &self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        checked: bool,
        mutate: fn(&mut CloudUiState, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        switch_row(
            title,
            sub,
            (id, checked, false),
            cx.listener(move |this, v: &bool, _, cx| {
                this.update_cloud_ui(cx, |st| mutate(st, *v));
            }),
            cx,
        )
    }

    fn cloud_tor_sw(
        &self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        checked: bool,
        on_toggle: fn(&mut CloudUiState, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        switch_row(
            title,
            sub,
            (id, checked, self.session.read(cx).locked),
            cx.listener(move |this, v: &bool, _, cx| {
                if this.live_cloud_stamp(cx).is_none() {
                    return;
                }
                this.update_cloud_ui(cx, |st| {
                    st.abort_in_flight_network_ops();
                    on_toggle(st, *v);
                    st.refresh_generation = st.refresh_generation.saturating_add(1);
                    st.venice_live = None;
                    st.orbio_auth_url = None;
                    if let Some(pending) = st.openrouter_pending_pkce.take() {
                        pending.clear();
                    }
                });
            }),
            cx,
        )
    }

    fn cloud_ch<T: Copy + PartialEq + 'static>(
        &self,
        title: &'static str,
        sub: impl Into<SharedString>,
        spec: (&'static str, &[(T, &'static str)], T),
        mutate: fn(&mut CloudUiState, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        row_sub(title, sub, self.cloud_choices(spec, mutate, cx), cx)
    }

    fn cloud_choices<T: Copy + PartialEq + 'static>(
        &self,
        (id, items, active): (&'static str, &[(T, &'static str)], T),
        mutate: fn(&mut CloudUiState, T),
        cx: &Context<Self>,
    ) -> Div {
        let (wid, weak) = (self.window_id.clone(), cx.weak_entity());
        choice_strip(id, items, active, move |val, _, cx| {
            mutate(
                cx.default_global::<CloudSphereGlobal>().entry_mut(&wid),
                val,
            );
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
    }

    pub(super) fn ensure_cloud_session_observer(&self, cx: &mut Context<Self>) {
        let locked = self.session.read(cx).locked;
        let already_bound = self
            .cloud_state(cx)
            .is_some_and(|st| st.session_observer_bound);
        if !already_bound {
            let sub = cx.observe(&self.session, |this, s, cx| {
                let snap = s.read(cx).clone();
                let eff = if snap.offline_session_enforced {
                    SecurityProfile::LocalOnly
                } else {
                    snap.security_profile
                };
                let st = this.cloud_state_mut(cx);
                let prev_locked = st.last_observed_locked;
                let mut changed = false;
                if st.needs_reconcile(
                    snap.policy_epoch,
                    snap.service_generation,
                    eff,
                    snap.offline_session_enforced,
                    snap.tor_available,
                ) {
                    st.reconcile_posture_persistent(
                        snap.policy_epoch,
                        snap.service_generation,
                        eff,
                        snap.offline_session_enforced,
                        snap.tor_available,
                    );
                    changed = true;
                }
                if snap.locked {
                    if st.needs_lock_cleanup() {
                        st.on_session_locked();
                        changed = true;
                    }
                } else if prev_locked != Some(false) {
                    if prev_locked == Some(true) {
                        st.vault_snapshot.loaded = false;
                    }
                    st.last_observed_locked = Some(false);
                    changed = true;
                }
                this.sync_cloud_jobs(cx);
                if changed {
                    cx.notify();
                }
            });
            let window = cx.observe_self(|this, cx| this.sync_cloud_jobs(cx));
            let route = cx.observe_global::<CloudSphereGlobal>(|this, cx| this.sync_cloud_jobs(cx));
            cx.on_release(|this, cx| {
                cx.default_global::<CloudJobStore>()
                    .0
                    .remove(&this.window_id);
            })
            .detach();
            let g = cx.default_global::<CloudSphereGlobal>();
            let st = g.entry_mut(&self.window_id);
            st.session_observer_bound = true;
            st.last_observed_locked = Some(locked);
            g.add_subscription(&self.window_id, sub);
            g.add_subscription(&self.window_id, window);
            g.add_subscription(&self.window_id, route);
        }
        if locked
            && self
                .cloud_state(cx)
                .is_some_and(CloudUiState::needs_lock_cleanup)
        {
            self.cloud_state_mut(cx).on_session_locked();
        }
    }

    pub(super) fn trigger_cloud_vault_scan(&self, force: bool, cx: &mut Context<Self>) {
        self.ensure_cloud_session_observer(cx);
        self.sync_cloud_jobs(cx);
        let Some(start) = self.live_cloud_stamp(cx) else {
            return;
        };
        let st = self.cloud_state_mut(cx);
        if st.provider_key_busy || (!force && st.vault_scan_busy) {
            return;
        }
        let incognito = st.active_tab == CloudTab::Provider(CloudProviderKey::Orbio)
            && st.orbio_mode == OrbioModeTab::Incognito;
        st.vault_scan_gen = st.vault_scan_gen.saturating_add(1);
        let slot = cx.global::<CloudJobStore>().0[&self.window_id].scan.clone();
        let data_dir = self.service.data_dir();
        let handle = self.service.runtime_bridge().handle();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| this.cloud_guard(cx, start, |st| st.vault_scan_gen),
            async move {
                handle
                    .spawn_blocking(move || {
                        let missing = if incognito {
                            match inspect_single_pack_readonly(&data_dir, "orbio_incognito") {
                                RuntimePackStatus::Unpublished => Some(MissingPack::Unpublished),
                                status if status.is_on_disk() => None,
                                _ => Some(MissingPack::Installable),
                            }
                        } else {
                            None
                        };
                        (
                            inspect_credentials_vault_readonly(&data_dir, start.effective_profile),
                            missing,
                        )
                    })
                    .await
                    .unwrap_or_else(|_| {
                        let snap = ProviderVaultSnapshot {
                            loaded: true,
                            vault_error: Some("Could not check saved keys. Try again.".into()),
                            ..Default::default()
                        };
                        (snap, None)
                    })
            },
            |this, (snap, missing), cx| {
                cx.default_global::<CloudJobStore>()
                    .0
                    .entry(this.window_id.clone())
                    .or_default()
                    .missing_pack = missing;
                this.update_cloud_ui(cx, |st| {
                    st.vault_scan_busy = false;
                    if snap.vault_error.is_some()
                        || snap.configured_keys != st.vault_snapshot.configured_keys
                    {
                        st.clear_provider_checks();
                    }
                    st.vault_snapshot = snap;
                });
            },
        );
        let st = self.cloud_state_mut(cx);
        st.vault_scan_busy = started;
        if started {
            cx.notify();
        }
    }

    fn change_provider_key_action(
        &self,
        route_id: &'static str,
        key: Option<SecretBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(start) = self.live_cloud_stamp(cx) else {
            return;
        };
        self.sync_cloud_jobs(cx);
        let data_dir = self.service.data_dir();
        let svc = self.service.clone();
        let removing = key.is_none();
        let st = self.cloud_state_mut(cx);
        if st.checking_keys() || st.vault_snapshot.vault_error.is_some() {
            return;
        }
        st.clear_provider_checks();
        st.provider_key_gen = st.provider_key_gen.saturating_add(1);
        let jobs = &cx.global::<CloudJobStore>().0[&self.window_id];
        let slot = jobs.key.clone();
        let scan = jobs.scan.clone();
        let handle = self.service.runtime_bridge().handle();
        let change_key = move || {
            let session = svc
                .snapshot()
                .ok()
                .filter(|s| start.matches_session(s))
                .ok_or("Cloak locked or the session changed.")?;
            let notice = match key {
                Some(raw) => {
                    let mask = save_provider_api_key_in(&data_dir, route_id, raw)?;
                    format!("Saved the {route_id} API key ({mask}) in encrypted storage.")
                }
                None => {
                    clear_provider_api_key_in(&data_dir, route_id)?;
                    format!("Removed the {route_id} API key.")
                }
            };
            svc.door_gateway_reload_credentials();
            let snap = inspect_credentials_vault_readonly(&data_dir, session.security_profile);
            Ok::<_, String>((notice, snap))
        };
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| {
                let st = this.cloud_state(cx)?;
                let CloudTab::Provider(provider) = st.active_tab else {
                    return None;
                };
                if provider_vault_route_id(provider, st) != route_id {
                    return None;
                }
                this.cloud_guard(cx, start, |st| st.provider_key_gen)
            },
            async move {
                handle
                    .spawn_blocking(change_key)
                    .await
                    .map_err(|_| "Key update interrupted. Refresh the vault to check.")?
            },
            move |this, res, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.provider_key_busy = false;
                    match res {
                        Ok((notice, snap)) => {
                            // An older vault read must not replace the post-write snapshot.
                            scan.cancel();
                            st.vault_scan_gen = st.vault_scan_gen.saturating_add(1);
                            st.vault_scan_busy = false;
                            st.vault_snapshot = snap;
                            if removing && route_id == "venice" {
                                st.venice_live = None;
                            }
                            st.set_notice(notice, start);
                        }
                        Err(err) => {
                            let verb = pick(removing, "remove", "save");
                            st.set_notice(
                                format!("Could not {verb} the {route_id} API key: {err}"),
                                start,
                            );
                        }
                    }
                });
            },
        );
        self.update_cloud_ui(cx, |st| st.provider_key_busy = started);
    }

    fn provider_readiness(
        &self,
        key: CloudProviderKey,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        cx: &App,
    ) -> Readiness {
        let route = key.active_route_id(ui.orbio_mode, ui.og_mode);
        let def = ProviderRegistry::bundled()
            .get(route)
            .filter(|d| d.id == route);
        let loopback = def.is_some_and(|d| {
            d.privacy_matrix.execution_location == ExecutionLocation::ExternalLoopback
        });
        let invalid_local_endpoint = (loopback
            && def.is_some_and(|d| {
                !cloak_core::local_models_studio::is_strict_loopback_endpoint(&d.base_url)
            }))
            || (key == CloudProviderKey::Blackthorn
                && validate_blackthorn_port(ui.blackthorn_loopback_port).is_err());
        let missing_pack = cx
            .try_global::<CloudJobStore>()
            .and_then(|jobs| jobs.0.get(&self.window_id))
            .and_then(|jobs| jobs.missing_pack);
        let session = self.session.read(cx);
        let state = readiness(ReadinessChecks {
            locked: session.locked,
            mode: self.break_ui_mode(cx),
            offline_forbidden: stamp.offline && (!loopback || key == CloudProviderKey::Blackthorn),
            local_only_forbidden: session.security_profile == SecurityProfile::LocalOnly,
            anon_cloud_forbidden: stamp.effective_profile == SecurityProfile::AnonCloud
                && key != CloudProviderKey::Zkapi,
            missing_pack,
            invalid_local_endpoint,
            key_access_denied: ui.vault_snapshot.vault_error.is_some(),
        });
        if state != Readiness::Ready {
            return state;
        }
        if ui.checking_keys() {
            return Readiness::Blocked("Checking…", None);
        }
        let platform = PlatformKind::current();
        if !def.is_some_and(|d| d.supported_platforms.supports(platform))
            || (key == CloudProviderKey::Zkapi && !zkapi_supported_on_platform(platform))
        {
            return Readiness::Blocked("Unavailable for this build", None);
        }
        if key == CloudProviderKey::Chutes && ui.chutes_e2ee_enabled {
            return Readiness::Blocked("Encrypted Chutes requests are unavailable", None);
        }
        if key == CloudProviderKey::Blackthorn
            && compute_blackthorn_policy_sha256(BLACKTHORN_LIVE_POLICY.as_bytes())
                != BLACKTHORN_EXPECTED_POLICY_SHA256
        {
            return Readiness::Blocked("Cloak’s copy of the Blackthorn policy is invalid", None);
        }
        if ui.provider_uses_tor(key, stamp.effective_profile) && !stamp.tor_available {
            return Readiness::Blocked("Tor is off", Some("Start Tor"));
        }
        if key == CloudProviderKey::Zkapi
            && !self.service.door_gateway_snapshot().paranoid.zkapi_ready
        {
            return Readiness::Blocked("zkAPI is unavailable on this device", None);
        }
        Readiness::Ready
    }

    fn trigger_provider_health_probe(
        &self,
        key: CloudProviderKey,
        base_url: String,
        near_model_hint: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.ensure_cloud_session_observer(cx);
        self.sync_cloud_jobs(cx);
        let Some((snap_ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        if snap_ui.active_tab != CloudTab::Provider(key) || snap_ui.provider_health_busy.is_some() {
            return;
        }
        if let Readiness::Blocked(reason, _) = self.provider_readiness(key, &snap_ui, live, cx) {
            return self.update_cloud_ui(cx, |st| st.set_notice(reason, live));
        }
        let route_id = provider_vault_route_id(key, &snap_ui);
        let data_dir = self.service.data_dir();
        let via_tor = snap_ui.provider_uses_tor(key, live.effective_profile);
        let tor_proxy = discover_live_tor_proxy_in(&data_dir, live.tor_available);
        let probe_ctx = ProviderProbeContext {
            key,
            route_id,
            base_url,
            data_dir,
            stamp: live,
            via_tor,
            tor_proxy,
            chutes_e2ee_enabled: snap_ui.chutes_e2ee_enabled,
            blackthorn_port: snap_ui.blackthorn_loopback_port,
            near_model_hint,
        };
        self.spawn_cloud_provider_op(
            key,
            live,
            probe_provider_health_live(probe_ctx),
            move |this, out, cx| {
                let refresh_vault = out.refresh_vault;
                let st = this.cloud_state_mut(cx);
                if let Some(venice) = out.venice_live {
                    st.venice_live = Some(venice);
                }
                if key == CloudProviderKey::Near {
                    st.near_proof_verified_stamp = out.near_verified.then_some(live);
                    if out.near_verified {
                        st.near_proof_inspector_open = true;
                    }
                }
                if key == CloudProviderKey::Pearl {
                    st.pearl_residency_verified_stamp =
                        out.pearl_verified_host.as_ref().map(|_| live);
                    st.pearl_residency_verified_host = out.pearl_verified_host;
                }
                if key == CloudProviderKey::Blackthorn {
                    st.blackthorn_policy_verified_stamp = out.report.ok.then_some(live);
                    if out.report.ok {
                        st.blackthorn_rekor_index = out.blackthorn_rekor_index.unwrap_or(-1);
                        st.blackthorn_verify_details_open = true;
                    } else {
                        st.blackthorn_rekor_index = -1;
                    }
                }
                st.set_notice(out.report.summary.clone(), live);
                st.provider_health.insert(key, out.report);
                cx.notify();
                if refresh_vault {
                    this.trigger_cloud_vault_scan(true, cx);
                }
            },
            cx,
        );
    }

    fn spawn_cloud_provider_op<T: Send + 'static>(
        &self,
        key: CloudProviderKey,
        start: CloudPostureStamp,
        work: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.sync_cloud_jobs(cx);
        let st = self.cloud_state_mut(cx);
        st.provider_health_gen = st.provider_health_gen.saturating_add(1);
        let slot = st.provider_health_abort.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| {
                if this.cloud_state(cx)?.active_tab != CloudTab::Provider(key) {
                    return None;
                }
                this.cloud_guard(cx, start, |st| st.provider_health_gen)
            },
            work,
            move |this, out, cx| {
                this.cloud_state_mut(cx).provider_health_busy = None;
                apply(this, out, cx);
            },
        );
        self.update_cloud_ui(cx, |st| st.provider_health_busy = started.then_some(key));
    }

    fn spawn_cloud_oauth_op<T, Fut, OnDone>(
        &self,
        key: CloudProviderKey,
        required_live: Option<CloudPostureStamp>,
        reload_on_ok: bool,
        work: Fut,
        on_done: OnDone,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        Fut: std::future::Future<Output = Result<T, String>> + Send + 'static,
        OnDone: FnOnce(
                &mut WorkspaceWindow,
                Result<T, String>,
                CloudPostureStamp,
                &mut Context<WorkspaceWindow>,
            ) + 'static,
    {
        let Some(start) = required_live.or_else(|| self.live_cloud_stamp(cx)) else {
            return;
        };
        let reload = reload_on_ok.then(|| self.service.clone());
        self.spawn_cloud_provider_op(
            key,
            start,
            async move {
                let value = work.await?;
                if let Some(svc) = reload {
                    // A committed change must reload even if the window closes.
                    let handle = svc.runtime_bridge().handle();
                    handle
                        .spawn_blocking(move || svc.door_gateway_reload_credentials())
                        .await
                        .map_err(|_| "Could not reload saved keys. Refresh the vault.")?;
                }
                Ok(value)
            },
            move |this, res, cx| on_done(this, res, start, cx),
            cx,
        );
    }

    fn start_orbio_oauth_action(&self, cx: &mut Context<Self>) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        if live.offline || live.effective_profile != SecurityProfile::PrivateCloud {
            return self.update_cloud_ui(cx, |st| {
                st.set_notice(
                    "Orbio OAuth requires Private cloud with Offline Session off.",
                    live,
                );
            });
        }
        let data_dir = self.service.data_dir();
        self.spawn_cloud_oauth_op(
            CloudProviderKey::Orbio,
            Some(live),
            false,
            async move {
                OrbioOAuthManager::new(data_dir)
                    .start_oauth(
                        SecurityProfile::PrivateCloud,
                        ORBIO_MAC_REDIRECT_URI,
                        &[],
                        chrono::Utc::now(),
                    )
                    .await
                    .map(|p| p.auth_url)
                    .map_err(redacted_error)
            },
            |this, res, now_live, cx| {
                this.update_cloud_ui(cx, |st| {
                    let message = match res {
                        Ok(auth_url) => {
                            st.orbio_auth_url = Some(now_live.note(auth_url));
                            concat!(
                                "Orbio PKCE S256 session started; open the auth link in your ",
                                "browser, then click Complete Callback."
                            )
                            .to_owned()
                        }
                        Err(err) => format!("Could not start Orbio OAuth: {err}"),
                    };
                    st.orbio_pkce_status = Some(now_live.note(message));
                });
            },
            cx,
        );
    }

    fn finish_cloud_sign_in(
        &self,
        provider: CloudProviderKey,
        result: Result<String, String>,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) {
        let ok = result.is_ok();
        self.update_cloud_ui(cx, |st| {
            let (status, message) = match provider {
                CloudProviderKey::Orbio => {
                    if ok {
                        st.orbio_auth_url = None;
                    }
                    let message = result.unwrap_or_else(|e| format!("Orbio token exchange failed: {e}"));
                    (&mut st.orbio_pkce_status, message)
                }
                CloudProviderKey::OpenRouter => {
                    let message = match result {
                        Ok(masked) => format!(
                            "OpenRouter PKCE complete: saved key ({masked}) to encrypted SecretStore."
                        ),
                        Err(e) => format!("OpenRouter PKCE exchange failed: {e}"),
                    };
                    (&mut st.openrouter_pkce_status, message)
                }
                _ => unreachable!(),
            };
            *status = Some(stamp.note(message.clone()));
            if ok && st.active_tab == CloudTab::Provider(provider) {
                st.set_notice(message, stamp);
            }
        });
        if ok {
            self.trigger_cloud_vault_scan(true, cx);
        }
    }

    fn oauth_callback_context(
        &self,
        provider: CloudProviderKey,
        cx: &App,
    ) -> Option<(CloudUiState, CloudPostureStamp)> {
        self.live_cloud_ctx(cx).filter(|(ui, live)| {
            !self.is_any_break_ui_active(cx)
                && ui.active_tab == CloudTab::Provider(provider)
                && !live.offline
                && live.effective_profile == SecurityProfile::PrivateCloud
        })
    }

    fn complete_orbio_oauth_action(&self, cx: &mut Context<Self>) {
        let Some((snap_ui, live)) = self.oauth_callback_context(CloudProviderKey::Orbio, cx) else {
            return;
        };
        let report = |text: &str, cx: &mut Context<Self>| {
            self.update_cloud_ui(cx, |st| st.orbio_pkce_status = Some(live.note(text)));
        };
        let via_tor = snap_ui.orbio_tor;
        let data_dir = self.service.data_dir();
        let tor_proxy = discover_live_tor_proxy_in(&data_dir, live.tor_available);
        if via_tor && tor_proxy.is_none() {
            return report(
                "Start Tor to finish signing in to Orbio. You can retry this step.",
                cx,
            );
        }
        let Some(cb) = self.service.take_pending_oauth_callback("orbio") else {
            return report(
                "No pending cloak://oauth/orbio/callback handoff in memory.",
                cx,
            );
        };
        if let Some(err) = cb.error() {
            let desc = cb
                .error_description()
                .map(|d| format!(": {}", redact_diagnostic_text(d)))
                .unwrap_or_default();
            return report(
                &format!(
                    "Orbio OAuth returned error '{}'{}",
                    redact_diagnostic_text(err),
                    desc
                ),
                cx,
            );
        }
        let (Some(code), Some(state)) =
            (cb.code().map(str::to_owned), cb.state().map(str::to_owned))
        else {
            return report(
                "Orbio OAuth callback was missing required code or state.",
                cx,
            );
        };
        let iss = cb.iss().map(str::to_owned);
        self.spawn_cloud_oauth_op(
            CloudProviderKey::Orbio,
            Some(live),
            true,
            async move {
                OrbioOAuthManager::with_broker(data_dir, OrbioNetworkBroker::new(tor_proxy))
                    .complete_oauth(
                        SecurityProfile::PrivateCloud,
                        &state,
                        &code,
                        iss.as_deref(),
                        via_tor,
                        chrono::Utc::now(),
                    )
                    .await
                    .map(|status| {
                        format!(
                            "Orbio connected ({} granted).",
                            human_plural(status.granted_scopes.len(), "scope", "scopes")
                        )
                    })
                    .map_err(redacted_error)
            },
            |this, res, stamp, cx| {
                this.finish_cloud_sign_in(CloudProviderKey::Orbio, res, stamp, cx)
            },
            cx,
        );
    }

    fn disconnect_orbio_oauth_action(&self, cx: &mut Context<Self>) {
        let data_dir = self.service.data_dir();
        self.spawn_cloud_oauth_op(
            CloudProviderKey::Orbio,
            None,
            true,
            async move {
                OrbioOAuthManager::new(data_dir)
                    .disconnect_local()
                    .await
                    .map_err(redacted_error)
            },
            |this, res, now_live, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.orbio_auth_url = None;
                    st.orbio_pkce_status = Some(now_live.note(match res {
                        Ok(()) => "Cleared local Orbio rotating OAuth session.".into(),
                        Err(e) => format!("Could not disconnect Orbio locally: {e}"),
                    }));
                });
                this.trigger_cloud_vault_scan(true, cx);
            },
            cx,
        );
    }

    fn start_openrouter_pkce_action(&self, cx: &mut Context<Self>) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        if live.offline || live.effective_profile != SecurityProfile::PrivateCloud {
            return;
        }
        let (verifier, challenge) = match cloak_core::regents_account::generate_pkce_pair() {
            Ok(pair) => pair,
            Err(err) => {
                return self.update_cloud_ui(cx, |st| {
                    st.openrouter_pkce_status =
                        Some(live.note(format!("PKCE generation failed: {err}")));
                });
            }
        };
        let state = uuid::Uuid::new_v4().to_string();
        let auth_url = format!(
            "https://openrouter.ai/auth?callback_url=cloak%3A%2F%2Foauth%2Fopenrouter%2Fcallback\
             &code_challenge={challenge}&code_challenge_method=S256&state={state}"
        );
        let expires = chrono::Utc::now().timestamp() + 300;
        let pending = super::state::OpenRouterPendingPkce::new(auth_url, state, expires, verifier);
        self.update_cloud_ui(cx, |st| {
            if let Some(old) = st.openrouter_pending_pkce.take() {
                old.clear();
            }
            st.openrouter_pending_pkce = Some(pending);
            st.openrouter_pkce_status = Some(live.note(
                "OpenRouter PKCE S256 ready (5m TTL); copy the auth link, finish in browser, \
                 then click Exchange Callback.",
            ));
        });
    }

    fn complete_openrouter_pkce_action(&self, cx: &mut Context<Self>) {
        let Some((snap_ui, live)) = self.oauth_callback_context(CloudProviderKey::OpenRouter, cx)
        else {
            return;
        };
        let report = |text: &str, cx: &mut Context<Self>| {
            self.update_cloud_ui(cx, |st| st.openrouter_pkce_status = Some(live.note(text)));
        };
        let Some(pending) = snap_ui.openrouter_pending_pkce.clone() else {
            return report("Start sign-in here before returning from OpenRouter.", cx);
        };
        if chrono::Utc::now().timestamp() >= pending.expires_at_unix {
            pending.clear();
            return self.update_cloud_ui(cx, |st| {
                st.openrouter_pending_pkce = None;
                st.openrouter_pkce_status =
                    Some(live.note("This sign-in link expired. Start again to get a new link."));
            });
        }
        let data_dir = self.service.data_dir();
        let via_tor =
            snap_ui.provider_uses_tor(CloudProviderKey::OpenRouter, live.effective_profile);
        let tor_proxy = discover_live_tor_proxy_in(&data_dir, live.tor_available);
        if via_tor && tor_proxy.is_none() {
            return report(
                "Start Tor to finish signing in to OpenRouter. You can retry this step.",
                cx,
            );
        }
        let Some(cb) = self.service.take_pending_oauth_callback("openrouter") else {
            return report(
                "No pending cloak://oauth/openrouter/callback handoff in memory.",
                cx,
            );
        };
        if let Some(err) = cb.error() {
            return report(
                &format!("OpenRouter OAuth error: {}", redact_diagnostic_text(err)),
                cx,
            );
        }
        let Some(code) = cb.code().map(str::to_owned) else {
            return report("OpenRouter callback missing authorization code.", cx);
        };
        if !verify_openrouter_callback_state(&pending.state, cb.state()) {
            return report(
                "OpenRouter PKCE state missing or mismatch — callback rejected.",
                cx,
            );
        }
        let Some(verifier) = pending.take_verifier() else {
            return self.update_cloud_ui(cx, |st| {
                st.openrouter_pending_pkce = None;
                st.openrouter_pkce_status = Some(live.note(
                    "This sign-in link has already been used. Start again to get a new link.",
                ));
            });
        };

        self.cloud_state_mut(cx).openrouter_pending_pkce = None;
        let svc = self.service.clone();
        self.spawn_cloud_oauth_op(
            CloudProviderKey::OpenRouter,
            Some(live),
            true,
            async move {
                let tor_resolver = TorSocksResolver::new(tor_proxy);
                let client = tor_resolver.build_http_client(
                    via_tor,
                    Duration::from_secs(12),
                    Some("Regents-Cloak-Desktop/1.0"),
                    "Start Tor before completing OpenRouter sign-in over Tor.",
                    |e| e,
                    |e| redact_diagnostic_text(&e),
                )?;
                let mut resp = client
                    .post("https://openrouter.ai/api/v1/auth/keys")
                    .header("Accept", "application/json")
                    .json(&json!({
                        "code": code,
                        "code_verifier": verifier.as_str(),
                        "code_challenge_method": "S256",
                    }))
                    .send()
                    .await
                    .map_err(redacted_error)?;
                let status = resp.status().as_u16();
                let bytes = read_http_body_bounded!(resp, MAX_CLOUD_HTTP_BYTES)?;
                if !(200..300).contains(&status) {
                    return Err(extract_http_error_summary(status, &bytes));
                }
                let parsed: Value = serde_json::from_slice(&bytes)
                    .map_err(|_| "OpenRouter key exchange returned unreadable JSON.".to_owned())?;
                let api_key = SecretBuf::new(
                    parsed
                        .get("key")
                        .and_then(nonempty_text)
                        .ok_or_else(|| "OpenRouter response missing key field.".to_owned())?
                        .to_owned(),
                );
                if !svc.snapshot().is_ok_and(|s| live.matches_session(&s)) {
                    return Err("The session changed. Start OpenRouter sign-in again.".into());
                }
                save_provider_api_key_in(&data_dir, "openrouter", api_key)
            },
            |this, res, stamp, cx| {
                this.finish_cloud_sign_in(CloudProviderKey::OpenRouter, res, stamp, cx)
            },
            cx,
        );
    }

    fn render_provider_vault_and_health_group(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let sess_locked = self.session.read(cx).locked;
        let key = panel.schema.key;
        let state = self.provider_readiness(key, ui, stamp, cx);
        let hidden = sess_locked || self.is_any_break_ui_active(cx);
        let checking = !hidden && ui.checking_keys();
        let vault = &ui.vault_snapshot;
        let denied = vault.vault_error.is_some();
        let live_disabled = hidden || checking || denied;
        let route_id = provider_vault_route_id(key, ui);
        let accepts_key = provider_accepts_api_key(key, panel.definition);
        let saved_mask = vault.configured_keys.get(route_id);
        let wallet_addr =
            provider_wallet_kind(key).and_then(|wk| vault.wallet_addresses.get(wk.title()));
        let probe_busy = ui.provider_health_busy == Some(key);
        let available = state == Readiness::Ready && ui.provider_health_busy.is_none();
        let health = ui
            .provider_health
            .get(&key)
            .filter(|r| available && r.stamp == stamp)
            .cloned();
        let endpoint = if key == CloudProviderKey::Pearl {
            ui.pearl_active_endpoint()
        } else {
            Ok(panel.base_url())
        };
        let can_probe = available && endpoint.is_ok();

        let vault_sub = if checking {
            "Checking…".to_owned()
        } else if hidden {
            "Saved keys are hidden.".to_owned()
        } else if denied {
            "Saved keys unavailable. Your keys are unchanged.".to_owned()
        } else {
            let mut parts = Vec::new();
            if key == CloudProviderKey::Orbio {
                let state = vault.orbio_oauth_state.as_deref().unwrap_or("Disconnected");
                parts.push(format!("OAuth: {state}"));
                parts.extend(vault.orbio_balance_label.clone());
                parts.extend(saved_mask.map(|mask| format!("Gateway key {mask}")));
            } else if accepts_key {
                parts.push(match saved_mask {
                    Some(m) => format!("API key {m} (shared with Chat & Agent runtime)"),
                    None if key == CloudProviderKey::Blackthorn => {
                        "API key optional with a signed-in bridge".into()
                    }
                    None => "No API key saved in encrypted SecretStore".into(),
                });
            }
            if let Some(addr) = wallet_addr {
                parts.push(format!("Wallet {}", middle_truncate(addr, 18)));
            }
            if key == CloudProviderKey::OpenGradient && vault.opengradient_auth_present {
                parts.push("OpenGradient CLI-auth session present".into());
            }
            if parts.is_empty() {
                let description = match panel.definition.map(|d| d.auth_type) {
                    Some(ProviderAuthType::None) => "No API key required (loopback proxy)",
                    Some(ProviderAuthType::ZkTicket) => "One-time unlinkable ETH ticket pool",
                    Some(ProviderAuthType::Wallet) => "Self-custodial wallet (none created yet)",
                    _ => "Managed via local encrypted SecretStore",
                };
                parts.push(description.into());
            }
            parts.push(format!("Backing: {}", vault.backing_label));
            parts.join(" · ")
        };

        let mut rows = vec![v_row_btn(
            format!("Encrypted SecretStore · route '{route_id}'"),
            vault_sub,
            (
                format!("cloud-vault-refresh-{}", key.id()),
                pick(
                    checking,
                    "Checking…",
                    pick(denied, "Retry access", "Refresh Vault"),
                ),
                Btn::Ghost,
                hidden || ui.provider_key_busy || ui.vault_scan_busy,
            ),
            |this, cx| this.trigger_cloud_vault_scan(true, cx),
            cx,
        )];

        if accepts_key {
            let current_input = move |this: &Self, cx: &mut Context<Self>| {
                this.cloud_state_mut(cx)
                    .provider_key_inputs
                    .get(route_id)
                    .cloned()
            };
            let existing_inp = ui.provider_key_inputs.get(route_id).cloned();
            let key_controls = row_wrap()
                .gap_1()
                .child(btn(
                    format!("cloud-key-edit-{}", key.id()),
                    pick(
                        existing_inp.is_some(),
                        "Focus Key Field",
                        pick(saved_mask.is_some(), "Rotate API Key…", "Add API Key…"),
                    ),
                    Btn::Ghost,
                    live_disabled,
                    cx.listener(move |this, _, window, cx| {
                        if this.live_cloud_stamp(cx).is_none() {
                            return;
                        }
                        let inp = current_input(this, cx).unwrap_or_else(|| {
                            let placeholder = format!("Paste {route_id} API key…");
                            let created = cx.new(|cx| {
                                cloak_ui_kit::capped_input(window, cx, placeholder, 512)
                                    .masked(true)
                            });
                            this.cloud_state_mut(cx)
                                .provider_key_inputs
                                .insert(route_id.to_owned(), created.clone());
                            created
                        });
                        let fh = inp.focus_handle(cx);
                        window.focus(&fh, cx);
                        cx.notify();
                    }),
                ))
                .when(saved_mask.is_some(), |row| {
                    row.child(btn(
                        format!("cloud-key-clear-{}", key.id()),
                        "Clear Key",
                        Btn::Danger,
                        live_disabled,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(inp) = current_input(this, cx) {
                                inp.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                            }
                            this.change_provider_key_action(route_id, None, cx);
                        }),
                    ))
                });
            rows.push(row_sub(
                "Provider API Key (Masked)",
                pick(
                    sess_locked,
                    "Unlock Cloak to save or remove provider API keys.",
                    "Stored encrypted in credentials.enc (exact store read by live inference). Raw keys are never logged or displayed.",
                ),
                key_controls,
                cx,
            ));
            if let Some(inp) = existing_inp.filter(|_| !live_disabled) {
                let inp_for_save = inp.clone();
                rows.push(
                    v_flex()
                        .id(format!("cloud-key-editor-{}", key.id()))
                        .px_3()
                        .py_2()
                        .gap_1p5()
                        .child(
                            Input::new(&inp)
                                .id(format!("cloud-key-input-{}", key.id()))
                                .mask_toggle()
                                .w_full(),
                        )
                        .child(btn_pair(
                            btn(
                                format!("cloud-key-save-{}", key.id()),
                                pick(ui.provider_key_busy, "Saving…", "Save to SecretStore"),
                                Btn::Primary,
                                sess_locked || ui.provider_key_busy,
                                cx.listener(move |this, _, window, cx| {
                                    let raw =
                                        SecretBuf::new(inp_for_save.read(cx).value().to_string());
                                    inp_for_save.update(cx, |s, cx| {
                                        s.set_value(String::new(), window, cx);
                                    });
                                    this.change_provider_key_action(route_id, Some(raw), cx);
                                }),
                            ),
                            act_btn(
                                format!("cloud-key-close-{}", key.id()),
                                "Close",
                                Btn::Ghost,
                                cx.listener(move |this, _, window, cx| {
                                    inp.update(cx, |s, cx| {
                                        s.set_value(String::new(), window, cx);
                                    });
                                    this.cloud_state_mut(cx)
                                        .provider_key_inputs
                                        .remove(route_id);
                                    cx.notify();
                                }),
                            ),
                        ))
                        .into_any_element(),
                );
            }
        }

        let (probe_title, probe_label) = match key {
            CloudProviderKey::Blackthorn => (
                "Blackthorn bridge and live policy",
                "Verify policy and bridge",
            ),
            CloudProviderKey::Gray if saved_mask.is_none() => {
                ("Gray.ai public catalog", "Check models")
            }
            CloudProviderKey::Gray => ("Gray.ai account", "Check key and balance"),
            _ => ("Live Endpoint Health & Balance", "Check Health & Balance"),
        };
        let probe_sub = match state {
            Readiness::Blocked(reason, Some(action)) => format!("{reason} · {action}"),
            Readiness::Blocked(reason, None) => reason.to_owned(),
            Readiness::Ready if probe_busy => "Checking…".to_owned(),
            Readiness::Ready if key == CloudProviderKey::Blackthorn => format!(
                "Check the bridge at 127.0.0.1:{} and compare Arcium’s live policy with its published statement.",
                ui.blackthorn_loopback_port
            ),
            Readiness::Ready if key == CloudProviderKey::Gray && saved_mask.is_none() => {
                "You can check available models before adding an API key.".into()
            }
            Readiness::Ready => endpoint.as_ref().err().cloned().unwrap_or_else(|| {
                let via = pick(
                    ui.provider_uses_tor(key, stamp.effective_profile),
                    "Tor",
                    "the selected route",
                );
                format!("Check this provider’s connection and balance over {via}.")
            }),
        };
        let probe_btns = h_flex()
            .gap_1()
            .child(panel.probe_button(
                if key == CloudProviderKey::Blackthorn {
                    "blackthorn-verify-btn".to_owned()
                } else {
                    format!("cloud-health-probe-{}", key.id())
                },
                pick(checking || probe_busy, "Checking…", probe_label),
                !can_probe,
                endpoint.unwrap_or_default(),
                cx,
            ))
            .when(probe_busy, |row| {
                row.child(act_btn(
                    format!("cloud-health-cancel-{}", key.id()),
                    "Cancel",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        let Some(live) = this.live_cloud_stamp(cx) else {
                            return;
                        };
                        this.update_cloud_ui(cx, |st| {
                            st.abort_in_flight_network_ops();
                            st.set_notice("Cancelled live provider health check.", live);
                        });
                    }),
                ))
            });
        rows.push(row_sub(probe_title, probe_sub, probe_btns, cx));

        col()
            .when_some(health, |el, r| {
                let tone = if r.ok {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::ErrorRed
                };
                el.child(banner(
                    tone,
                    r.summary,
                    r.detail
                        .unwrap_or_else(|| "Verified live against endpoint.".into()),
                    cx,
                ))
            })
            .child(grouped_rows(format!("vault-health-{}", key.id()), rows, cx))
    }

    pub(super) fn render_provider_detail(
        &self,
        schema: &CloudProviderSchema,
        _ui: &CloudUiState,
        taxonomy: &EvaluatedPrivacyTaxonomy,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_cloud_session_observer(cx);
        self.sync_cloud_jobs(cx);
        if !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && self
                .cloud_state(cx)
                .is_some_and(|st| !st.vault_snapshot.loaded && !st.vault_scan_busy)
        {
            self.trigger_cloud_vault_scan(false, cx);
        }
        // The caller's snapshot can predate a route or policy change in this render.
        let ui = &cx.global::<CloudSphereGlobal>().read_for(&self.window_id);
        let dark = cx.theme().is_dark();
        let active_id = schema.key.active_route_id(ui.orbio_mode, ui.og_mode);
        let def_opt = schema.route_def_by_id(active_id);
        let panel = ProviderPanel {
            schema,
            definition: def_opt,
            ui,
            stamp,
        };
        let header_sub = match def_opt {
            Some(d) => format!(
                "{} · Active route: {} ({})",
                schema.subtitle, d.display_name, d.id
            ),
            None => format!(
                "{} · Route '{active_id}' unavailable in registry",
                schema.subtitle
            ),
        };

        let content = col()
            .flex_shrink_0()
            .gap_4()
            .child(section_sub(schema.display_name.clone(), header_sub, cx))
            .when(self.break_ui_mode(cx) == BreakUiMode::WorstCase, |el| {
                let err_diag = "HTTP 503 upstream_zdr_pool_exhausted: organization/enterprise-eu-\
                    strict-zero-retention-confidential-inference-v4-llama-405b-fp8-\
                    instruct-20261216-canary returned no verified enclave host; \
                    stopped cleanly with zero silent failover.";
                el.child(
                    provider_error_card(10., cx)
                        .py_2p5()
                        .child(section_heading_xs(
                            "Worst-Case Upstream Error & Long Model ID Stress Check",
                        ))
                        .child(selectable_text("cloud-worst-error-diag", err_diag, cx)),
                )
            })
            .when_some(schema.platform_note.clone(), |el, note| {
                let note = if schema.key == CloudProviderKey::Zkapi && schema.platform_supported {
                    "zkAPI requires a connected client and Tor on this device.".to_owned()
                } else {
                    note
                };
                let tone = if schema.platform_supported {
                    NoticeTone::Neutral
                } else {
                    NoticeTone::SecurityOrange
                };
                el.child(banner(tone, "Platform & Runtime Scope", note, cx))
            })
            .when(def_opt.is_none(), |el| {
                el.child(banner(
                    NoticeTone::SecurityOrange,
                    format!("Route '{active_id}' unavailable"),
                    "This provider route is not present in the bundled registry. Cloak refuses to substitute another provider.",
                    cx,
                ))
            })
            .child(self.render_provider_modes_group(schema, taxonomy, dark, cx))
            .child(self.render_provider_vault_and_health_group(panel, cx))
            .when(!self.session.read(cx).locked, |el| {
                el.child(self.render_provider_specific_panel(panel, cx))
            })
            .when_some(def_opt, |el, def| {
                let (pm, cap) = (&def.privacy_matrix, &def.capabilities);
                let payment = match &pm.payment_visibility {
                    PaymentVisibility::FreeLocal => "Free on this device".into(),
                    PaymentVisibility::UnlinkableEthDeposit => "Unlinkable ETH deposit".into(),
                    PaymentVisibility::OnchainWallet => "Self-custodial on-chain wallet".into(),
                    PaymentVisibility::AccountBilled { metering_delay_note } => metering_delay_note
                        .clone()
                        .unwrap_or_else(|| "Billed to provider account".into()),
                };
                let verification = match schema.key {
                    CloudProviderKey::Blackthorn => "The local bridge checks the GPU during inference.",
                    CloudProviderKey::Gray => "Cloak does not verify Gray.ai receipt IDs.",
                    _ => verification_status_label(pm.verification_status),
                };
                let pm_rows = [
                    kv_row("Execution location", None, execution_location_label(pm.execution_location), cx),
                    kv_row("Account linkage", None, account_linkage_label(pm.account_linkage), cx),
                    kv_row("Plaintext visibility", None, plaintext_access_label(pm.plaintext_access), cx),
                    kv_row("Verification status", None, verification, cx),
                    kv_sub("Tor & cancellation", tor_support_label(def.tor_support), cancellation_label(def.cancellation_semantics), cx),
                    selectable_row(
                        format!("cloud-endpoint-{}", def.id),
                        "Billing & endpoint",
                        format!(
                            "{} ({} origin(s)) · {}",
                            def.base_url,
                            def.allowed_origins.len(),
                            end_truncate(&payment, 96)
                        ),
                        true,
                        quiet_value("Selectable URL", cx),
                        cx,
                    ),
                ];
                el.child(action_group(
                    format!("pm-{}", schema.key.id()),
                    "6-Axis Privacy Fact Matrix",
                    Some(
                        format!(
                            "Checked {} · {}",
                            pm.retention_policy.checked_at,
                            end_truncate(&pm.retention_policy.policy_source, 96)
                        )
                        .into(),
                    ),
                    pm_rows,
                    cx,
                ))
                .child(section_sub(
                    format!(
                        "Capabilities & Catalog Models ({})",
                        human_plural(schema.models.len(), "model", "models")
                    ),
                    format!(
                        "Streaming: {} · Tools: {} · Vision: {} · Prompt cache: {} · ZDR param: {}",
                        pick(cap.streaming, "Yes", "No"),
                        pick(cap.tools, "Yes", "No"),
                        pick(cap.vision, "Yes", "No"),
                        pick(cap.prompt_caching, "Yes", "No"),
                        pick(cap.zdr_parameter, "Yes", "No"),
                    ),
                    cx,
                ))
                .child(self.render_provider_models_group(schema, cx))
            });
        scroll_pane(format!("provider-detail-{}", schema.key.id())).child(content)
    }

    fn render_provider_modes_group(
        &self,
        schema: &CloudProviderSchema,
        taxonomy: &EvaluatedPrivacyTaxonomy,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows = schema.modes.iter().map(|mode| {
            let chips = row_wrap()
                .gap_1()
                .children(mode.enforced_tags.iter().filter_map(|tag| {
                    taxonomy
                        .tags
                        .iter()
                        .find(|t| t.id == *tag)
                        .map(|m| render_privacy_tag_chip(m, dark))
                }));
            let st = match schema.key {
                CloudProviderKey::Blackthorn | CloudProviderKey::Gray => {
                    pick(mode.runnable, "Configured", "Not selected")
                }
                _ => pick(mode.runnable, "Active", "Unavailable / Toggle off"),
            };
            let sub = match (&mode.non_privacy_badge, &mode.caveat) {
                (Some(b), Some(c)) => format!("{b} — {c}"),
                (None, Some(text)) | (Some(text), None) => text.clone(),
                (None, None) => st.to_owned(),
            };
            row_sub(format!("{} · {st}", mode.label), sub, chips, cx)
        });
        grouped_rows(format!("modes-{}", schema.key.id()), rows, cx)
    }

    fn render_provider_models_group(
        &self,
        schema: &CloudProviderSchema,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows: Vec<AnyElement> = schema
            .models
            .iter()
            .map(|m| {
                let price = match m
                    .pricing
                    .as_ref()
                    .and_then(|p| p.input_usd_per_mtok.zip(p.output_usd_per_mtok))
                {
                    Some((0.0, 0.0)) => "Free tier".into(),
                    Some((i, o)) => format!("${i:.2} / ${o:.2} per 1M tok"),
                    None => "Pricing live on connect".into(),
                };
                kv_sub(
                    m.display_name.clone(),
                    format!(
                        "{} · {} ctx · {}",
                        middle_truncate(&m.upstream_model_id, 46),
                        format_thousands(m.context_window),
                        pick(m.tools, "Tools", "Text only")
                    ),
                    price,
                    cx,
                )
            })
            .collect();
        maybe_group_rows(
            format!("models-{}", schema.key.id()),
            "Live GET /v1/models discovery loads dynamically once connected.",
            rows,
            cx,
        )
    }

    fn render_provider_specific_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ui, stamp) = (panel.ui, panel.stamp);
        use CloudProviderKey as K;
        let info_panel = |id, title: &'static str, detail: &'static str, value: &'static str| {
            (id, vec![kv_sub(title, detail, value, cx)])
        };
        let (group_id, mut rows) = match panel.schema.key {
            K::Antseed => {
                let Some(def) = panel.definition else {
                    return empty_group(
                        "antseed-panel",
                        "Antseed route is unavailable in the bundled provider registry.",
                        cx,
                    )
                    .into_any_element();
                };
                let auth_lbl = match def.auth_type {
                    ProviderAuthType::None => "none",
                    ProviderAuthType::BearerApiKey => "bearerApiKey",
                    ProviderAuthType::Wallet => "wallet",
                    ProviderAuthType::KeyOrWallet => "keyOrWallet",
                    ProviderAuthType::ZkTicket => "zkTicket",
                    ProviderAuthType::OAuthPkceRotating => "oauthPkceRotating",
                };
                return grouped_rows(
                    "antseed-panel",
                    [
                        selectable_row(
                            format!("antseed-endpoint-{}", def.id),
                            def.display_name.clone(),
                            format!(
                                "{} · route_id: {} · authType: {auth_lbl} · headers: x-antseed-peer, x-antseed-service · {}",
                                def.base_url,
                                def.id,
                                plaintext_access_label(def.privacy_matrix.plaintext_access)
                            ),
                            true,
                            quiet_value("Loopback Proxy", cx),
                            cx,
                        ),
                        kv_sub(
                            "Tor & Settlement Boundary",
                            format!(
                                "{} · Self-custodial Base wallet managed in Work → Antseed.",
                                tor_support_label(def.tor_support)
                            ),
                            "Direct P2P Only",
                            cx,
                        ),
                    ],
                    cx,
                )
                .into_any_element();
            }
            K::Near => return self.render_near_panel(panel, cx).into_any_element(),
            K::Venice => return self.render_venice_panel(panel, cx).into_any_element(),
            K::Pearl => return self.render_pearl_panel(panel, cx).into_any_element(),
            K::Malibu => return self.render_malibu_panel(panel, cx).into_any_element(),
            K::Blackthorn => return self.render_blackthorn_panel(panel, cx).into_any_element(),
            K::Chutes => {
                return col()
                    .when(ui.chutes_e2ee_enabled, |el| {
                        el.child(banner(
                            NoticeTone::SecurityOrange,
                            "Attested ML-KEM-768 E2EE blocks requests until wired",
                            "Live ML-KEM-768 E2EE negotiation is not yet active; Cloak stops \
                             Chutes requests instead of silently downgrading to HTTPS.",
                            cx,
                        ))
                    })
                    .child(grouped_rows(
                        "chutes-panel",
                        [self.cloud_sw(
                            "chutes-e2ee-switch",
                            "Require Attested ML-KEM-768 E2EE",
                            "Standard HTTPS is active by default (selecting a TEE model over HTTPS does not add client-side E2EE).",
                            ui.chutes_e2ee_enabled,
                            |st, v| {
                                st.chutes_e2ee_enabled = v;
                                st.refresh_generation = st.refresh_generation.saturating_add(1);
                            },
                            cx,
                        )],
                        cx,
                    ))
                    .into_any_element();
            }
            K::Zkapi => (
                "zkapi-panel",
                vec![
                    kv_sub(
                        "Tor circuit requirement",
                        "zkAPI unconditionally requires Tor; never falls back to direct HTTPS.",
                        pick(stamp.tor_available, "Tor ready", "Tor stopped (blocked)"),
                        cx,
                    ),
                    kv_sub(
                        "Unlinkable ETH ticket pool",
                        "Each prompt spends a fresh one-time ZK ticket with zero account linkage.",
                        "Auto-withdraw 3d pre-expiry",
                        cx,
                    ),
                ],
            ),
            K::Phala => info_panel(
                "phala-panel",
                "Attested Gateway & Signed Per-Reply Receipts",
                "Check the signed receipt for each reply. The provider sets the data retention terms.",
                "Verify per reply",
            ),
            K::Boundless => info_panel(
                "boundless-panel",
                "Tempo MPP Channel (Chain 4217 · USDC.e)",
                "Accountless pay-per-prompt; Tempo channel/wallet remains linkable and turns are non-cancellable once accepted.",
                pick(ui.terms_accepted, "Terms accepted", "Accept Terms Gate"),
            ),
            K::DeepInfra => info_panel(
                "deepinfra-panel",
                "DeepInfra Direct API",
                "Direct hosted models document ZDR with exceptions; third-party models are excluded and not filtered automatically.",
                "Direct HTTPS",
            ),
            K::AkashMl => info_panel(
                "akashml-panel",
                "AkashML Managed Credits",
                "Transient inputs carry up to a 30-day error-log retention exception (not strict ZDR). No AKT wallet required.",
                "Direct HTTPS",
            ),
            K::Orbio => (
                "orbio-panel",
                vec![
                    self.cloud_ch(
                        "Active Orbio route",
                        "Switch between Attested Incognito TEE (keyCustodyAppraised=false) and 737-Model Gateway.",
                        (
                            "orbio-mode",
                            &[(OrbioModeTab::Incognito, "Incognito TEE"), (OrbioModeTab::Gateway, "737-Model Gateway")],
                            ui.orbio_mode,
                        ),
                        |st, m| st.orbio_mode = m,
                        cx,
                    ),
                    self.cloud_tor_sw(
                        "orbio-tor-switch",
                        "Route Orbio over Tor",
                        "Optional Tor routing; stops cleanly if enabled while Tor is stopped.",
                        ui.orbio_tor,
                        |st, v| st.orbio_tor = v,
                        cx,
                    ),
                ],
            ),
            K::OpenGradient => (
                "og-panel",
                vec![
                    self.cloud_ch(
                        "OpenGradient route mode",
                        "OHTTP oblivious relay vs Base $OPG Permit2 x402 (commercial upstreams receive plaintext).",
                        (
                            "og-mode",
                            &[(OpenGradientTab::PrivateOhttp, "Private (OHTTP)"), (OpenGradientTab::VerifiedX402, "Verified ($OPG x402)")],
                            ui.og_mode,
                        ),
                        |st, m| st.og_mode = m,
                        cx,
                    ),
                    self.cloud_sw(
                        "og-private-settlement-switch",
                        "PRIVATE settlement mode (default)",
                        "Avoids posting prompt/output hashes on-chain while verifying registry RSA-PSS signatures.",
                        ui.og_settlement_private,
                        |st, v| st.og_settlement_private = v,
                        cx,
                    ),
                ],
            ),
            K::Surplus => (
                "surplus-panel",
                vec![
                    self.cloud_sw(
                        "surplus-zdr-switch",
                        "Strict Zero Retention (:zdr)",
                        "Sends x-si-require: data.zdr on /zdr route and stops if no ZDR provider is available.",
                        ui.surplus_require_zdr,
                        |st, v| st.surplus_require_zdr = v,
                        cx,
                    ),
                    kv_sub(
                        "Base USDC Permit2 approval cap",
                        "Bounded Permit2 allowance; never grants unlimited ERC-20 approval.",
                        format_usd_micros(ui.surplus_permit2_cap_micro_usd),
                        cx,
                    ),
                ],
            ),
            K::PrimeInference => (
                "prime-panel",
                vec![
                    self.cloud_sw(
                        "prime-gateway-switch",
                        "Show Prime Gateway third-party models",
                        "Prime Hosted runs directly on Prime; Prime Gateway routes to third-party hosts.",
                        ui.prime_show_gateway,
                        |st, v| st.prime_show_gateway = v,
                        cx,
                    ),
                    self.cloud_tor_sw(
                        "prime-tor-switch",
                        "Route Prime Inference over Tor",
                        "Optional Tor routing; stops cleanly if enabled while Tor is stopped.",
                        ui.prime_tor,
                        |st, v| st.prime_tor = v,
                        cx,
                    ),
                    kv_sub(
                        "Optional team header & local spend cap",
                        "Supports x-prime-team-id. Cloak spend cap applies locally only.",
                        "Cloak-side cap only",
                        cx,
                    ),
                ],
            ),
            K::Gray => {
                let mut rows = vec![
                    kv_sub(
                        "Chat routing",
                        pick(ui.gray_trusted_hosts, "Trusted hosts only", "Open market"),
                        ui.gray_routing_mode.as_str(),
                        cx,
                    ),
                    kv_row(
                        "Relay changes",
                        None,
                        pick(ui.gray_exclude_relay_changes, "Excluded", "Allowed"),
                        cx,
                    ),
                    kv_sub(
                        "Connection",
                        "Applies to Gray.ai checks and chat.",
                        pick(ui.gray_via_tor, "Tor required", "Direct HTTPS"),
                        cx,
                    ),
                    kv_sub(
                        "Receipt IDs",
                        "For independent verification, use gray-lane-verify within 30 days.",
                        "Unverified by Cloak",
                        cx,
                    ),
                ];
                if let Some(pin) = ui.gray_pin_ref.as_deref().filter(|p| cloak_core::is_valid_gray_ref_hex(p)) {
                    rows.push(selectable_row(
                        "gray-route-pin",
                        "Pinned provider or supplier",
                        pin.trim().to_owned(),
                        true,
                        quiet_value("Only this route", cx),
                        cx,
                    ));
                }
                ("gray-panel", rows)
            }
            K::OpenRouter => (
                "openrouter-panel",
                vec![
                    self.cloud_sw(
                        "openrouter-zdr-switch",
                        "Require ZDR endpoints (allow_fallbacks: false)",
                        "Disables plugins and fallbacks. Verify Safety Retention is off in your OpenRouter account.",
                        ui.openrouter_require_zdr,
                        |st, v| st.openrouter_require_zdr = v,
                        cx,
                    ),
                ],
            ),
            K::Engy => (
                "engy-panel",
                vec![
                    self.cloud_sw(
                        "engy-zdr-switch",
                        "Require Certified ZDR (strict HTTP 503)",
                        "Sends provider.zdr=true and stops with HTTP 503 if unavailable. TOPLOC checks math, not hardware privacy.",
                        ui.engy_require_zdr,
                        |st, v| st.engy_require_zdr = v,
                        cx,
                    ),
                    self.cloud_ch(
                        "Region header (x-engy-region)",
                        "Pin worker region explicitly.",
                        ("engy-reg", &[("auto", "auto"), ("eu", "eu"), ("us", "us")], ui.engy_region),
                        |st, r| st.engy_region = r,
                        cx,
                    ),
                ],
            ),
        };
        let key = panel.schema.key;
        if matches!(key, K::Orbio | K::OpenRouter) {
            let disabled = self.provider_readiness(key, ui, stamp, cx) != Readiness::Ready
                || ui.provider_health_busy.is_some();
            let orbio = key == K::Orbio;
            let (title, status, help) = if orbio {
                (
                    "OAuth PKCE rotating session",
                    &ui.orbio_pkce_status,
                    "OAuth 2.1 PKCE rotating session sealed in orbio-oauth.sealed.",
                )
            } else {
                (
                    "OAuth PKCE key handoff",
                    &ui.openrouter_pkce_status,
                    "Exchanges single-use PKCE S256 callback directly into encrypted SecretStore.",
                )
            };
            let subtitle = status
                .as_ref()
                .and_then(|n| n.current(stamp))
                .unwrap_or(help);
            let controls = btn_pair(
                btn(
                    pick(orbio, "orbio-start-pkce-btn", "openrouter-start-pkce-btn"),
                    pick(orbio, "Start OAuth…", "Start PKCE…"),
                    Btn::Primary,
                    disabled,
                    cx.listener(move |this, _, _, cx| {
                        if orbio {
                            this.start_orbio_oauth_action(cx);
                        } else {
                            this.start_openrouter_pkce_action(cx);
                        }
                    }),
                ),
                btn(
                    pick(orbio, "orbio-consume-pkce-btn", "openrouter-check-pkce-btn"),
                    pick(orbio, "Complete Callback", "Exchange Callback"),
                    Btn::Ghost,
                    disabled,
                    cx.listener(move |this, _, _, cx| {
                        if orbio {
                            this.complete_orbio_oauth_action(cx);
                        } else {
                            this.complete_openrouter_pkce_action(cx);
                        }
                    }),
                ),
            );
            let connected = orbio
                && ui
                    .vault_snapshot
                    .orbio_oauth_state
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Connected"));
            let controls = controls.when(orbio, |el| el.gap_1()).when(connected, |r| {
                r.child(btn(
                    "orbio-disconnect-btn",
                    "Disconnect",
                    Btn::Danger,
                    self.session.read(cx).locked
                        || self.is_any_break_ui_active(cx)
                        || ui.checking_keys()
                        || ui.vault_snapshot.vault_error.is_some(),
                    cx.listener(|this, _, _, cx| this.disconnect_orbio_oauth_action(cx)),
                ))
            });
            rows.push(row_sub(title, subtitle.to_owned(), controls, cx));
            let url = if orbio {
                ui.orbio_auth_url.as_ref().and_then(|n| n.current(stamp))
            } else {
                ui.openrouter_pending_pkce
                    .as_ref()
                    .map(|p| p.auth_url.as_str())
            };
            if let Some(url) = url {
                rows.push(selectable_row(
                    pick(orbio, "orbio-auth-url-row", "openrouter-auth-url-row"),
                    pick(
                        orbio,
                        "Orbio Authorization URL (copy & open in browser)",
                        "OpenRouter PKCE URL (copy & open in browser)",
                    ),
                    middle_truncate(url, 84),
                    true,
                    act_btn(
                        pick(orbio, "orbio-copy-auth-url", "openrouter-copy-auth-url"),
                        "Copy Link",
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| this.copy_cloud_auth_link(key, cx)),
                    ),
                    cx,
                ));
            }
        }
        grouped_rows(group_id, rows, cx).into_any_element()
    }

    fn render_near_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let tor_blocked = ui.near_via_tor && !stamp.tor_available;
        let verified = !tor_blocked && ui.near_proof_verified_stamp == Some(stamp);
        let busy = ui.provider_health_busy == Some(CloudProviderKey::Near);
        let traces = preview_near_traces(self.break_ui_mode(cx));
        let trace = traces
            .get(ui.near_selected_trace_idx)
            .or_else(|| traces.first());
        let mut rows = vec![
            row_sub(
                "Hardware + Ed25519 Proof Inspector",
                "Fetches a live Stage 1 enclave attestation report from NEAR AI \
                 (full TDX + Ed25519 appraisal runs inside cloak-near).",
                btn_pair(
                    panel.probe_button(
                        "near-verify-proof-btn",
                        pick(
                            busy,
                            "Verifying…",
                            pick(verified, "Re-fetch Report", "Fetch Enclave Report"),
                        ),
                        self.provider_readiness(CloudProviderKey::Near, ui, stamp, cx)
                            != Readiness::Ready
                            || tor_blocked
                            || ui.provider_health_busy.is_some(),
                        panel.base_url(),
                        cx,
                    ),
                    v_ghost(
                        "near-toggle-inspector-btn",
                        pick(
                            ui.near_proof_inspector_open,
                            "Hide Inspector",
                            "Inspect Proof & Traces",
                        ),
                        cloud_action(|st| {
                            st.near_proof_inspector_open = !st.near_proof_inspector_open;
                            st.near_exports = None;
                        }),
                        cx,
                    ),
                ),
                cx,
            ),
            self.cloud_sw(
                "near-req-sig-switch",
                "Require Ed25519 wire-byte receipt signature",
                "Blocks replies if the model enclave omits or alters the Ed25519 receipt.",
                ui.near_require_signature,
                |st, v| st.near_require_signature = v,
                cx,
            ),
            self.cloud_tor_sw(
                "near-tor-switch",
                "Route NEAR AI over Tor",
                "Optional Tor circuit; stops cleanly if enabled while Tor is stopped.",
                ui.near_via_tor,
                |st, v| {
                    st.near_via_tor = v;
                    st.near_proof_verified_stamp = None;
                },
                cx,
            ),
        ];
        if ui.near_proof_inspector_open {
            rows.push(
                v_flex()
                    .id("near-proof-inspector-drawer")
                    .px_3()
                    .py_2p5()
                    .gap_1p5()
                    .when(!self.is_any_break_ui_active(cx), |el| {
                        el.child(self.render_near_exports(ui, stamp, cx))
                    })
                    .when(self.is_any_break_ui_active(cx) && traces.is_empty(), |el| {
                        el.child(quiet_value("No preview traces.", cx))
                    })
                    .when(!traces.is_empty(), |el| {
                        el.child(
                            row_wrap().children(traces.iter().enumerate().map(|(ix, tr)| {
                                choice_btn(
                                    format!("near-trace-{ix}"),
                                    format!("{} · {}", tr.id, end_truncate(&tr.model, 28)),
                                    trace.is_some_and(|selected| selected.id == tr.id),
                                    cx.listener(move |this, _, _, cx| {
                                        this.update_cloud_ui(cx, |st| {
                                            st.near_selected_trace_idx = ix
                                        });
                                    }),
                                )
                            })),
                        )
                        .when_some(trace, |inner, tr| {
                            inner
                                .child(div().text_xs().font_medium().child(format!(
                                    "{} · {} · {} ms · Intel TDX/GPU: {} · Ed25519: {}",
                                    tr.id,
                                    tr.stage_label,
                                    tr.latency_ms,
                                    pick(tr.tdx_verified, "Verified", "Unverified"),
                                    pick(tr.ed25519_verified, "Verified", "Pending"),
                                )))
                                .child(selectable_mono(
                                    format!("near-tls-sha-{}", tr.id),
                                    format!("gatewayTlsSha256: {}", tr.gateway_tls_sha256),
                                    cx,
                                ))
                                .child(selectable_mono(
                                    format!("near-wire-sha-{}", tr.id),
                                    format!("wireReceiptSha256: {}", tr.wire_receipt_sha256),
                                    cx,
                                ))
                        })
                    })
                    .into_any_element(),
            );
        }
        let tone = if verified {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::InfoBlue
        };
        col()
            .when(tor_blocked, |el| {
                el.child(tor_blocked_banner("NEAR AI", cx))
            })
            .child(banner(
                tone,
                pick(
                    verified,
                    "Two-Stage E2EE v4 · Stage 1 Attestation Report Received",
                    "Two-Stage E2EE v4 · Stage 1 Proof Verification Pending",
                ),
                "Fetches a live Stage 1 enclave report; full TDX quote + Ed25519 receipt \
                 appraisal runs in cloak-near during live turns.",
                cx,
            ))
            .child(grouped_rows("near-10x-controls", rows, cx))
    }

    fn preview_provider_metrics(&self, cx: &App) -> bool {
        !matches!(
            self.break_ui_mode(cx),
            BreakUiMode::Normal | BreakUiMode::Empty
        )
    }

    fn render_venice_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let preview = self.preview_provider_metrics(cx);
        let live_venice = ui.venice_live.as_ref().filter(|v| v.stamp == stamp);
        let mut filtered = Vec::new();
        let mut add_rate = |model: &str, tier: &str, rpm: Option<u64>, tpm: Option<u64>| {
            if ui.venice_rate_tier_filter == "All" || tier == ui.venice_rate_tier_filter {
                let rate = match (rpm, tpm) {
                    (Some(rpm), Some(tpm)) => format!("{rpm} RPM · {} TPM", format_thousands(tpm)),
                    (Some(rpm), None) => format!("{rpm} RPM"),
                    (None, Some(tpm)) => format!("{} TPM", format_thousands(tpm)),
                    (None, None) => "Active".into(),
                };
                filtered.push(kv_sub(model.to_owned(), tier.to_owned(), rate, cx));
            }
        };
        if preview {
            let samples = [
                ("venice-uncensored", "Private ZDR", 60, 250_000),
                ("qwen3-235b", "Private ZDR", 40, 200_000),
                ("llama-3.3-70b", "TEE Declared", 60, 300_000),
                ("deepseek-r1-671b", "TEE Declared", 25, 120_000),
            ];
            let count = match self.break_ui_mode(cx) {
                BreakUiMode::One => 1,
                _ => samples.len(),
            };
            for &(model, tier, rpm, tpm) in &samples[..count] {
                add_rate(model, tier, Some(rpm), Some(tpm));
            }
        } else if let Some(live) = live_venice {
            for r in &live.rates {
                add_rate(&r.model_id, &r.tier, r.rpm, r.tpm);
            }
        }
        let tiers = ["All", "Private ZDR", "TEE Declared"].map(|tier| (tier, tier));
        let mut rows = vec![
            self.cloud_ch(
                "Pay with",
                "Choose whether new Venice chats spend DIEM/USD key credits or Base USDC x402.",
                ("venice-pay", &[(true, "Venice Account (DIEM)"), (false, "Base USDC (x402)")], ui.venice_pays_with_key),
                |st, v| st.venice_pays_with_key = v,
                cx,
            ),
            self.cloud_sw(
                "venice-all-tiers-switch",
                "Show Anonymized (All Tiers) models",
                "Off by default. Non-private tiers allow upstream model companies to retain prompts.",
                ui.venice_all_tiers,
                |st, v| st.venice_all_tiers = v,
                cx,
            ),
            self.cloud_tor_sw(
                "venice-token-tor-switch",
                "Route token rails (Venice / Surplus / Boundless) over Tor",
                "Off by default. Stops token rail traffic if enabled while Tor is stopped.",
                ui.token_tor,
                |st, v| st.token_tor = v,
                cx,
            ),
            row_sub(
                "Model Rate Limits & Top-Up",
                if !filtered.is_empty() {
                    format!(
                        "{} shown · filter by tier",
                        human_plural(filtered.len(), "model", "models")
                    )
                } else if preview || live_venice.is_some_and(|live| !live.rates.is_empty()) {
                    "No models match this tier. Select All to see the available models.".into()
                } else if self.is_any_break_ui_active(cx) {
                    "No model rate limits in this preview.".into()
                } else if live_venice.is_some() {
                    "Venice returned no model rate limits.".into()
                } else {
                    "Save a Venice API key and run Check Health & Balance to load live RPM/TPM limits.".into()
                },
                btn_pair(
                    self.cloud_choices(
                        ("venice-tier", &tiers, ui.venice_rate_tier_filter),
                        |st, tier| st.venice_rate_tier_filter = tier,
                        cx,
                    ),
                    v_ghost(
                        "venice-topup-toggle",
                        pick(ui.venice_topup_open, "Hide Top-Up", "Top Up…"),
                        cloud_action(|st| st.venice_topup_open = !st.venice_topup_open),
                        cx,
                    ),
                )
                .gap_1(),
                cx,
            ),
        ];
        rows.extend(filtered);
        if ui.venice_topup_open {
            rows.push(padded_quiet(
                "Top up Base USDC on-chain for x402 or stake VVV -> DIEM at venice.ai/token (requires Terms Gate).",
                cx,
            ));
        }
        let balance = |sample: &str, value: Option<&String>| {
            if preview {
                sample.to_owned()
            } else {
                value.cloned().unwrap_or_else(|| "Not synced".into())
            }
        };
        let diem_val = balance(
            "4.75 DIEM",
            live_venice.and_then(|l| l.diem_balance.as_ref()),
        );
        let usd_val = balance("$12.50", live_venice.and_then(|l| l.usd_balance.as_ref()));
        let base_wallet_val = if preview {
            "$42.50".into()
        } else {
            ui.vault_snapshot
                .wallet_addresses
                .get(WalletKind::Venice.title())
                .map(|a| middle_truncate(a, 14))
                .unwrap_or_else(|| "No Base wallet".into())
        };
        col()
            .child(metrics_rows(
                [
                    (
                        "Venice DIEM Credits",
                        diem_val,
                        "Daily allowance · separate from wallet",
                    ),
                    (
                        "Venice USD Credits",
                        usd_val,
                        "Account credit bucket · connect API key",
                    ),
                    (
                        "Base USDC Wallet (x402)",
                        base_wallet_val,
                        "Self-custodial on-chain rail",
                    ),
                ],
                cx,
            ))
            .child(grouped_rows("venice-10x-panel", rows, cx))
    }

    fn persist_pearl_profile(
        &self,
        live: CloudPostureStamp,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut PearlConnectionProfile),
    ) -> bool {
        let dir = self.service.data_dir();
        let seed = self.service.door_route_settings();
        match mutate_pearl_state(&dir, |state| {
            let profile = &mut state.profile;
            if pearl_state_path(&dir).symlink_metadata().is_err() {
                profile.residency = seed.pearl_residency;
                profile.custom_base_url = seed.pearl_custom_base_url;
                profile.via_tor = seed.pearl_tor;
            }
            mutate(profile);
            Ok((
                profile.residency,
                profile.custom_base_url.clone(),
                profile.via_tor,
            ))
        }) {
            Ok((res, custom, tor)) => {
                self.service.sync_pearl_profile(res, custom, tor);
                true
            }
            Err(err) => {
                self.update_cloud_ui(cx, |st| {
                    st.set_notice(format!("Could not save Pearl settings: {err}"), live)
                });
                false
            }
        }
    }

    fn render_pearl_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let sess_locked = self.session.read(cx).locked;
        let read_only = sess_locked || self.is_any_break_ui_active(cx);
        let draft = pearl_draft_text(ui, cx);
        let differs = draft.trim() != ui.pearl_saved_custom_url.as_deref().unwrap_or("");
        let validation = (!draft.trim().is_empty()).then(|| validate_custom_base_url(&draft));
        let tor_blocked = ui.pearl_via_tor && !stamp.tor_available;
        let verified = !tor_blocked
            && ui.pearl_residency_verified_stamp == Some(stamp)
            && ui.pearl_residency_verified_host.is_some();

        let residency_options = h_flex().gap_1().flex_wrap().children(
            [
                (PearlResidency::Global, "Global"),
                (PearlResidency::EnterpriseEu, "Enterprise EU"),
                (PearlResidency::EnterpriseCustom, "Custom HTTPS"),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (res, label))| {
                v_choice(
                    format!("pearl-res-{ix}"),
                    label,
                    ui.pearl_residency == res,
                    move |this, cx| {
                        let Some(live) = this.live_cloud_stamp(cx) else {
                            return;
                        };
                        let (same, has_custom) =
                            this.cloud_state(cx).map_or((false, false), |st| {
                                (
                                    st.pearl_residency == res,
                                    st.pearl_saved_custom_url.is_some(),
                                )
                            });
                        if same {
                            return;
                        }
                        // Keep the current route until the first custom URL is saved.
                        if (res != PearlResidency::EnterpriseCustom || has_custom)
                            && !this.persist_pearl_profile(live, cx, |p| p.residency = res)
                        {
                            return;
                        }
                        this.update_cloud_ui(cx, |st| {
                            st.abort_in_flight_network_ops();
                            st.pearl_residency = res;
                            st.pearl_residency_verified_host = None;
                            st.pearl_residency_verified_stamp = None;
                            st.pearl_url_error = None;
                            st.refresh_generation = st.refresh_generation.saturating_add(1);
                        });
                    },
                    cx,
                )
                .disabled(read_only)
            }),
        );
        let mut res_rows = vec![row_sub(
            "Residency pinning",
            "Enterprise EU pins strictly to inference-eu.pearlresearch.ai (never falls back to Global).",
            residency_options,
            cx,
        )];
        if ui.pearl_residency == PearlResidency::EnterpriseCustom {
            res_rows.push(
                self.render_pearl_custom_url_editor(ui, differs, validation, read_only, cx)
                    .into_any_element(),
            );
        }
        res_rows.extend([
            row_sub(
                "Store prompts honesty posture",
                ui.pearl_store_prompts.honesty_label(),
                h_flex().gap_1().flex_wrap().children(
                    [
                        (StorePromptsPosture::UnknownUserDeclared, "Unknown"),
                        (StorePromptsPosture::DeclaredOff, "Declared Off"),
                        (StorePromptsPosture::DeclaredOn, "Declared On"),
                    ].into_iter().enumerate().map(|(ix, (p, label))| {
                        v_choice(format!("pearl-sp-{ix}"), label, ui.pearl_store_prompts == p, move |this, cx| {
                            let Some(live) = this.live_cloud_stamp(cx) else {
                                return;
                            };
                            if this.cloud_state(cx).is_some_and(|st| st.pearl_store_prompts == p) {
                                return;
                            }
                            if this.persist_pearl_profile(live, cx, |profile| profile.store_prompts = p) {
                                this.update_cloud_ui(cx, |st| st.pearl_store_prompts = p);
                            }
                        }, cx).disabled(read_only)
                    }),
                ),
                cx,
            ),
            switch_row(
                "Route Pearl over Tor",
                "Optional Tor circuit; stops cleanly if enabled while Tor is stopped.",
                ("pearl-tor-switch", ui.pearl_via_tor, read_only),
                cx.listener(move |this, v: &bool, _, cx| {
                    let Some(live) = this.live_cloud_stamp(cx) else {
                        return;
                    };
                    if this.cloud_state(cx).is_some_and(|st| st.pearl_via_tor == *v) {
                        return;
                    }
                    if !this.persist_pearl_profile(live, cx, |profile| profile.via_tor = *v) {
                        return;
                    }
                    this.update_cloud_ui(cx, |st| {
                        st.abort_in_flight_network_ops();
                        st.pearl_via_tor = *v;
                        st.pearl_residency_verified_host = None;
                        st.pearl_residency_verified_stamp = None;
                        st.refresh_generation = st.refresh_generation.saturating_add(1);
                        st.venice_live = None;
                        st.orbio_auth_url = None;
                        if let Some(pending) = st.openrouter_pending_pkce.take() {
                            pending.clear();
                        }
                    });
                }),
                cx,
            ),
            row_sub(
                "Residency check & $0 local egress preview",
                "Live HTTPS /models check against the pinned host, or preview Privacy Shield with 0 bytes sent.",
                btn_pair(
                    btn(
                        "pearl-verify-residency-btn",
                        pick(
                            ui.provider_health_busy == Some(CloudProviderKey::Pearl),
                            "Checking…",
                            "Verify Residency",
                        ),
                        Btn::Primary,
                        self.provider_readiness(CloudProviderKey::Pearl, ui, stamp, cx) != Readiness::Ready
                            || tor_blocked || ui.provider_health_busy.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            let Some((snap, _)) = this.live_cloud_ctx(cx) else { return };
                            let edited = snap.pearl_residency == PearlResidency::EnterpriseCustom
                                && pearl_draft_text(&snap, cx).trim() != snap.pearl_saved_custom_url.as_deref().unwrap_or("");
                            let endpoint = if edited {
                                Err("Save or discard your custom HTTPS URL draft before verifying.".into())
                            } else {
                                snap.pearl_active_endpoint()
                            };
                            match endpoint {
                                Ok(url) => this.trigger_provider_health_probe(CloudProviderKey::Pearl, url, None, cx),
                                Err(msg) => this.update_cloud_ui(cx, |st| st.pearl_url_error = Some(msg)),
                            }
                        }),
                    ),
                    v_ghost(
                        "pearl-egress-preview-btn",
                        "$0 Local Egress Preview",
                        cloud_action(CloudUiState::run_pearl_local_egress_preview),
                        cx,
                    ),
                ),
                cx,
            ),
        ]);
        if let Some(prev) = ui.pearl_local_egress_preview.clone() {
            res_rows.push(
                div()
                    .id("pearl-local-egress-preview-box")
                    .px_3()
                    .py_2()
                    .child(selectable_text("pearl-egress-preview-text", prev, cx))
                    .into_any_element(),
            );
        }

        let residency = v_flex()
            .gap_3()
            .when(tor_blocked, |el| el.child(tor_blocked_banner("Pearl", cx)))
            .child(metrics_rows(
                [(
                    "Residency Verification",
                    pick(verified, "Verified", "Unverified"),
                    ui.pearl_residency_verified_host
                        .clone()
                        .unwrap_or_else(|| ui.pearl_residency.label().into()),
                )],
                cx,
            ))
            .child(grouped_rows("pearl-10x-residency-group", res_rows, cx));

        // These counters and receipts come solely from record_pearl_test_turn.
        if !cloak_ui_kit::SHOW_BREAK_UI || !self.is_any_break_ui_active(cx) {
            return residency.child(padded_quiet(
                "View live Pearl spending and receipts in Work → Pearl.",
                cx,
            ));
        }
        let sample_action = |action: fn(&mut CloudUiState, CloudPostureStamp)| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                if this.is_any_break_ui_active(cx)
                    && let Some(live) = this.live_cloud_stamp(cx)
                {
                    this.update_cloud_ui(cx, |st| action(st, live));
                }
            })
        };
        let mut rcpt_rows = vec![row_sub(
            format!(
                "Sample receipts ({})",
                human_plural(ui.pearl_receipts.len(), "turn", "turns")
            ),
            "Clearing this list keeps the sample totals.",
            h_flex()
                .gap_1()
                .flex_wrap()
                .child(btn(
                    "pearl-record-sample-btn",
                    "Record Test Turn ($0.125)",
                    Btn::Ghost,
                    sess_locked,
                    sample_action(|st, live| {
                        st.record_pearl_test_turn(
                            125_000,
                            "meta-llama/Llama-3.3-70B-Instruct",
                            live,
                        );
                    }),
                ))
                .child(btn(
                    "pearl-clear-receipts-btn",
                    "Clear History",
                    Btn::Ghost,
                    sess_locked || ui.pearl_receipts.is_empty(),
                    sample_action(CloudUiState::clear_pearl_receipts_preserving_durable_spend),
                )),
            cx,
        )];
        if ui.pearl_receipts.is_empty() {
            rcpt_rows.push(padded_quiet("No sample turns recorded yet.", cx));
        } else {
            rcpt_rows.extend(ui.pearl_receipts.iter().take(6).map(|r| {
                selectable_row(
                    format!("pearl-rcpt-{}", r.id),
                    format!("{} · {}", r.residency.label(), r.timestamp_label),
                    format!("{} · {} · {}", r.id, r.model_id, r.status),
                    true,
                    quiet_value(format_usd_micros(r.cost_micro_usd), cx),
                    cx,
                )
            }));
        }

        residency
            .child(metrics_rows(
                [
                    (
                        format!("Sample spending on {}", ui.pearl_durable_utc_day),
                        format_usd_micros(ui.pearl_durable_daily_spend_micro_usd),
                        format!(
                            "Daily limit {}",
                            format_usd_micros(ui.pearl_daily_cap_micro_usd)
                        ),
                    ),
                    (
                        "Sample session spending".into(),
                        format_usd_micros(ui.pearl_session_spend_micro_usd),
                        format!(
                            "Session limit {}",
                            format_usd_micros(ui.pearl_session_cap_micro_usd)
                        ),
                    ),
                ],
                cx,
            ))
            .child(grouped_rows("pearl-receipts-group", rcpt_rows, cx))
    }

    fn render_pearl_custom_url_editor(
        &self,
        ui: &CloudUiState,
        differs: bool,
        validation: Option<Result<String, cloak_core::pearl::PearlError>>,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .id("pearl-custom-url-editor")
            .px_3()
            .py_2p5()
            .gap_2()
            .child(
                col()
                    .gap_1()
                    .child(section_heading_xs(
                        "Enterprise Custom HTTPS URL (Draft-Before-Save)",
                    ))
                    .child(selectable_mono(
                        "pearl-saved-custom-url",
                        format!(
                            "Saved: {}",
                            ui.pearl_saved_custom_url
                                .as_deref()
                                .unwrap_or("None saved yet")
                        ),
                        cx,
                    )),
            )
            .when_some(ui.pearl_url_input.clone(), |el, inp| {
                el.child(
                    Input::new(&inp)
                        .disabled(read_only)
                        .id("pearl-custom-url-input")
                        .w_full(),
                )
            })
            .child(
                row_wrap()
                    .child(btn(
                        "pearl-edit-url-btn",
                        pick(
                            ui.pearl_url_input.is_some(),
                            "Focus Editor",
                            "Edit Custom URL…",
                        ),
                        Btn::Ghost,
                        read_only,
                        cx.listener(|this, _, window, cx| {
                            if this.live_cloud_stamp(cx).is_none() {
                                return;
                            }
                            let st = this.cloud_state_mut(cx);
                            let existing = st.pearl_url_input.clone();
                            let initial = st.pearl_custom_url_draft.clone();
                            let input = existing.unwrap_or_else(|| {
                                let inp = cx.new(|cx| {
                                    let mut s = cloak_ui_kit::capped_input(
                                        window,
                                        cx,
                                        "https://pearl.corp.example/v1",
                                        2_048,
                                    );
                                    if !initial.is_empty() {
                                        s.set_value(initial, window, cx);
                                    }
                                    s
                                });
                                let sub = cx.subscribe(&inp, |this, state, ev: &InputEvent, cx| {
                                    if matches!(ev, InputEvent::Change) {
                                        let val = state.read(cx).value().to_string();
                                        this.update_cloud_ui(cx, |st| {
                                            st.pearl_custom_url_draft = val;
                                            st.pearl_url_error = None;
                                        });
                                    }
                                });
                                let g = cx.default_global::<CloudSphereGlobal>();
                                g.entry_mut(&this.window_id).pearl_url_input = Some(inp.clone());
                                g.add_subscription(&this.window_id, sub);
                                inp
                            });
                            let fh = input.focus_handle(cx);
                            window.focus(&fh, cx);
                            cx.notify();
                        }),
                    ))
                    .child(btn(
                        "pearl-save-url-btn",
                        "Save URL",
                        Btn::Primary,
                        !differs || read_only,
                        cx.listener(|this, _, window, cx| {
                            let Some((snap, live)) = this.live_cloud_ctx(cx) else {
                                return;
                            };
                            let d = pearl_draft_text(&snap, cx);
                            let norm = match validate_custom_base_url(&d) {
                                Ok(norm) => norm,
                                Err(err) => {
                                    return this.update_cloud_ui(cx, |st| {
                                        st.pearl_url_error = Some(err.to_string());
                                    });
                                }
                            };
                            if !this.persist_pearl_profile(live, cx, |profile| {
                                profile.residency = PearlResidency::EnterpriseCustom;
                                profile.custom_base_url = Some(norm.clone());
                            }) {
                                return;
                            }
                            let st = this.cloud_state_mut(cx);
                            st.abort_in_flight_network_ops();
                            let saved = st.save_pearl_custom_url(&norm, live);
                            if let (Some(n), Some(inp)) = (saved, snap.pearl_url_input) {
                                inp.update(cx, |i, cx| i.set_value(n, window, cx));
                            }
                            cx.notify();
                        }),
                    ))
                    .child(btn(
                        "pearl-discard-url-btn",
                        "Discard Draft",
                        Btn::Ghost,
                        !differs || read_only,
                        cx.listener(|this, _, window, cx| {
                            if this.live_cloud_stamp(cx).is_none() {
                                return;
                            }
                            let (saved, inp_opt) = {
                                let st = this.cloud_state_mut(cx);
                                (st.discard_pearl_custom_url(), st.pearl_url_input.clone())
                            };
                            if let Some(inp) = inp_opt {
                                inp.update(cx, |i, cx| i.set_value(saved, window, cx));
                            }
                            cx.notify();
                        }),
                    )),
            )
            .when_some(ui.pearl_url_error.clone(), |el, err| {
                el.child(
                    provider_error_card(8., cx)
                        .py_2()
                        .child(section_heading_xs("Custom URL rejected"))
                        .child(selectable_text("pearl-custom-url-error-text", err, cx)),
                )
            })
            .when(ui.pearl_url_error.is_none(), |el| {
                el.when_some(validation, |inner, res| {
                    inner.child(match res {
                        Ok(ok) => selectable_mono(
                            "pearl-draft-valid-url",
                            format!("Draft valid HTTPS endpoint: {ok}"),
                            cx,
                        ),
                        Err(e) => selectable_text(
                            "pearl-draft-reject-msg",
                            format!("Draft rejected before save: {e}"),
                            cx,
                        ),
                    })
                })
            })
    }

    fn render_malibu_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let preview = self.preview_provider_metrics(cx);
        let route_note = ui
            .malibu_agent_route_note
            .as_ref()
            .and_then(|n| n.current(stamp))
            .unwrap_or(
                "Routes through Cloak Incognito (127.0.0.1:8742) with Privacy Shield active.",
            )
            .to_owned();
        let mut rows = Vec::new();
        let mut model_row = |id: &str, sub: String| {
            let ix = rows.len();
            let selected = ui.malibu_selected_model == id;
            let model = id.to_owned();
            rows.push(action_row(
                model.clone(),
                sub,
                (
                    format!("malibu-use-{ix}"),
                    pick(selected, "Active", "Use Model"),
                    Btn::Ghost,
                    selected || preview || self.session.read(cx).locked,
                ),
                cx.listener(move |this, _, _, cx| {
                    if preview || this.live_cloud_stamp(cx).is_none() {
                        return;
                    }
                    this.update_cloud_ui(cx, |st| st.malibu_selected_model = model.clone());
                }),
                cx,
            ));
        };
        if preview {
            model_row(
                "glm-5.3-flash-uncensored",
                "HF alias: zai-org/GLM-5.3-Flash-Uncensored · Preview 12/14 hosts · TTFT 148 ms · 84.2 tok/s".into(),
            );
            model_row(
                "qwen3.8-27b-mlx",
                "HF alias: mlx-community/Qwen3.8-27B-4bit · Preview 8/9 hosts · TTFT 212 ms · 61.5 tok/s".into(),
            );
        } else {
            for model in &panel.schema.models {
                model_row(
                    &model.upstream_model_id,
                    format!(
                        "{} · Live pool telemetry loads on connect",
                        model.display_name
                    ),
                );
            }
        }
        rows.extend([
            selectable_row(
                "malibu-agent-route-plan",
                "Route Coding Agents via Malibu",
                route_note,
                true,
                btn(
                    "malibu-route-agents-btn",
                    "Prepare Agent Route Plan",
                    Btn::Primary,
                    false,
                    cx.listener(|this, _, _, cx| {
                        let Some(live) = this.live_cloud_stamp(cx) else { return };
                        if live.offline || live.effective_profile != SecurityProfile::PrivateCloud {
                            return;
                        }
                        let port = this.host_readonly.read(cx).host.door_port;
                        this.update_cloud_ui(cx, |st| {
                            st.malibu_agent_route_note = Some(live.note(format!(
                                    "Agent route ready: OPENAI_BASE_URL=http://127.0.0.1:{port}/v1 (model: {})",
                                    st.malibu_selected_model
                                )));
                        });
                    }),
                ),
                cx,
            ),
            check_row(
                "Optional Cloak attribution headers",
                "Off by default. Sends HTTP-Referer and X-Title to api.malibu.tech.",
                ("malibu-attribution-check", "Send headers", ui.malibu_attribution, false),
                cx.listener(|this, checked, _, cx| {
                    let v = *checked;
                    this.update_cloud_ui(cx, |st| st.malibu_attribution = v);
                }),
                cx,
            ),
        ]);

        col()
            .child(banner(
                NoticeTone::Neutral,
                "Cloud Client (3-OS) vs MLX Host (macOS Apple Silicon)",
                "Weight hashes are verified, but compute integrity proofs and relay-blind \
                 encryption are currently unavailable. Serving hosts read plaintext prompts.",
                cx,
            ))
            .child(grouped_rows("malibu-10x-panel", rows, cx))
    }

    fn render_blackthorn_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let verified = ui.blackthorn_policy_verified_stamp == Some(stamp)
            && ui.provider_health_busy.is_none()
            && self.provider_readiness(CloudProviderKey::Blackthorn, ui, stamp, cx)
                == Readiness::Ready;
        let mut rows = vec![
            self.cloud_tor_sw(
                "blackthorn-tor-switch",
                "Check the Blackthorn policy over Tor",
                "Only remote checks use Tor. Chat connects directly to the local bridge.",
                ui.blackthorn_via_tor,
                |st, v| {
                    st.blackthorn_via_tor = v;
                    st.blackthorn_policy_verified_stamp = None;
                    st.blackthorn_rekor_index = -1;
                },
                cx,
            ),
            v_row_btn(
                "Gateway policy",
                pick(
                    verified,
                    "The live policy and published statement match Cloak’s copy.",
                    "Check the live policy before relying on this copy.",
                ),
                (
                    "blackthorn-toggle-details-btn",
                    pick(
                        ui.blackthorn_verify_details_open,
                        "Hide details",
                        "Show details",
                    ),
                    Btn::Ghost,
                    false,
                ),
                cloud_action(|st| {
                    st.blackthorn_verify_details_open = !st.blackthorn_verify_details_open
                }),
                cx,
            ),
        ];
        if ui.blackthorn_verify_details_open {
            rows.push(selectable_row(
                "blackthorn-policy-sha256",
                "Bundled policy SHA-256",
                BLACKTHORN_EXPECTED_POLICY_SHA256,
                true,
                quiet_value(pick(verified, "Matched", "Reference"), cx),
                cx,
            ));
            if verified {
                let entry = match u64::try_from(ui.blackthorn_rekor_index) {
                    Ok(index) => format!("#{} · Unverified", format_thousands(index)),
                    Err(_) => "No entry reported".into(),
                };
                rows.push(kv_sub(
                    "Sigstore Rekor",
                    "Run `blackthorn verify` to check the signature and transparency log.",
                    entry,
                    cx,
                ));
            }
            rows.push(
                v_flex()
                    .id("blackthorn-mpc-roster")
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(section_heading_xs("Pinned Arcium signing keys"))
                    .children(
                        BLACKTHORN_PINNED_MPC_PARTIES
                            .iter()
                            .enumerate()
                            .map(|(ix, pk)| {
                                selectable_mono(
                                    format!("blackthorn-mpc-party-{}", ix + 1),
                                    format!("Party {}: {pk}", ix + 1),
                                    cx,
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }
        grouped_rows("blackthorn-10x-panel", rows, cx)
    }
}
