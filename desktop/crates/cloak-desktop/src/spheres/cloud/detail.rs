//! ONE parameterized `CloudProviderDetailView` driven by `CloudProviderSchema`,
//! resolving routes strictly by stable `route_id` and storing input subscriptions in
//! `CloudSphereGlobal` for clean per-window eviction.

use super::break_ui::preview_near_traces;
use super::overview::render_privacy_tag_chip_labeled;
use super::schema::{
    CloudProviderKey, CloudProviderSchema, CloudTab, account_linkage_label, cancellation_label,
    execution_location_label, is_cloud_tab_allowed, plaintext_access_label, tor_support_label,
    verification_status_label,
};
use super::state::{
    CloudPostureStamp, CloudSphereGlobal, CloudUiState, OpenGradientTab, OpenRouterPendingPkce,
    OrbioModeTab, ProviderHealthReport, ProviderVaultSnapshot, VeniceLiveRateRow,
    VeniceLiveSnapshot, mask_secret_hint,
};
use crate::runtime_packs::{RuntimePackStatus, inspect_single_pack_readonly};
use crate::spheres::settings::SettingsAnchor;
pub(super) use crate::spheres::shared_integration::redacted_error;
use crate::spheres::shared_integration::{
    copy_ephemeral_secret, ensure, nonempty_json_str, open_existing_vault,
    open_external_url_confirm_dialog, read_opt_input, readout_row, send_bounded_http,
    set_opt_input, tor_http_client, with_vault_lock,
};
use crate::state::{
    CloakSphere, GuardToken, MissingPack, Readiness, ReadinessChecks, readiness, spawn_guarded,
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
    PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PearlConnectionProfile, PearlResidency,
    StorePromptsPosture, commit_pearl_catalog_if_matching, key_fingerprint_prefix,
    mutate_pearl_state, parse_models_response, pearl_state_path, validate_custom_base_url,
};
use cloak_core::provider_registry::{
    CloudPrivacyTag, EvaluatedPrivacyTaxonomy, ExecutionLocation, PaymentVisibility,
    ProviderAuthType, ProviderDefinition, ProviderRegistry,
};
use cloak_core::security_profile::{PlatformKind, SecurityProfile};
use cloak_core::state::constant_time_eq;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_core::vault::WalletKind;
use cloak_core::{
    BLACKTHORN_DIRECT_CVM_BASE_URL, BlackthornConnectionMode, DOLPHIN_METRICS_MODELS_URL,
    DOLPHIN_METRICS_STATS_URL, build_strict_loopback_client,
    fetch_and_verify_blackthorn_attestation, fetch_gray_catalog_snapshot, fetch_gray_key_status,
    format_dolphin_pool_detail, parse_dolphin_models_metrics, parse_dolphin_pool_stats,
    probe_blackthorn_bridge, probe_blackthorn_direct_cvm, record_blackthorn_cvm_probe,
    validate_blackthorn_port,
};
use cloak_desktop_service::{BoundlessRailKind, DesktopService, TurnNearProof};
use cloak_platform::chrome::{CloakDestination, WorkSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, EmptyState, Format, InputCap, MetricStrip, NoticeTone, PageHeader,
    PostureBanner, Row, SectionTabs, StatusPill, ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{Input, InputEvent},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default)]
struct CloudLinkTimer(Option<Task<()>>);
impl Global for CloudLinkTimer {}

#[derive(Default)]
struct CloudJobs {
    scope: Option<GuardToken>,
    missing_pack: Option<MissingPack>,
}

#[derive(Default)]
struct CloudJobStore(BTreeMap<String, CloudJobs>);
impl Global for CloudJobStore {}

const MAX_CLOUD_HTTP_BYTES: usize = 2 * 1024 * 1024;
const MAX_VAULT_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_NEAR_ATTEST_MODEL: &str = "deepseek-ai/DeepSeek-V3.1";
const TOR_ON_SUB: &str = cloak_core::ui_settings_spec::SETTING_CLOUD_ROUTE_TOR.human_on;
const TOR_OFF_SUB: &str = cloak_core::ui_settings_spec::SETTING_CLOUD_ROUTE_TOR.human_off;

fn provider_vault_route_id(key: CloudProviderKey, ui: &CloudUiState) -> &'static str {
    match key {
        CloudProviderKey::Orbio => "orbio_gateway",
        _ => key.active_route_id(ui),
    }
}

fn provider_wallet_kind(key: CloudProviderKey, ui: &CloudUiState) -> Option<WalletKind> {
    match key {
        CloudProviderKey::Venice => Some(WalletKind::Venice),
        CloudProviderKey::Surplus => Some(WalletKind::Surplus),
        CloudProviderKey::Boundless => ui
            .boundless_method
            .requires_wallet_payment()
            .then_some(WalletKind::Tempo),
        CloudProviderKey::OpenGradient => Some(WalletKind::OpenGradient),
        _ => None,
    }
}

fn provider_accepts_api_key(key: CloudProviderKey, def: Option<&ProviderDefinition>) -> bool {
    key == CloudProviderKey::Orbio
        || def.is_some_and(|d| {
            matches!(
                d.auth_type,
                ProviderAuthType::BearerApiKey | ProviderAuthType::KeyOrWallet
            )
        })
}

fn valid_amount(v: Option<f64>) -> Option<f64> {
    v.filter(|n| n.is_finite() && *n >= 0.0)
}

fn usd_details(fields: impl IntoIterator<Item = (&'static str, Option<f64>)>) -> Vec<String> {
    fields
        .into_iter()
        .filter_map(|(lbl, val)| valid_amount(val).map(|a| format!("{lbl} ${a:.2}")))
        .collect()
}

fn has_bounded_file(path: &Path, label: &str) -> bool {
    read_bounded_regular_file_if_present(path, MAX_VAULT_FILE_BYTES, label)
        .is_ok_and(|b| b.is_some())
}

/// Strictly side-effect-free inspection of `<data_dir>/credentials.enc` and Orbio OAuth status.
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
            match store.connected_provider_addresses() {
                Ok(addresses) => {
                    snap.boundless_key_exportable =
                        addresses.get(&WalletKind::Tempo).is_some_and(|a| {
                            store.wallet_address_for_kind(WalletKind::Tempo) == Some(a.as_str())
                        });
                    snap.wallet_addresses = addresses;
                }
                Err(error) => snap.vault_error = Some(error),
            }
        }
        Ok(None) => {}
        Err(err) => snap.vault_error = Some(err),
    }
    if has_bounded_file(&data_dir.join("orbio-oauth.sealed"), "orbio-oauth.sealed") {
        let status = OrbioOAuthManager::new(data_dir.to_path_buf()).status(profile);
        snap.orbio_oauth_state = Some(status.state);
        if let Some(bal) = status.key_info.and_then(|i| valid_amount(i.balance_usd)) {
            snap.orbio_balance_label = Some(format!("${bal:.2} Orbio credit"));
        }
    }
    snap.opengradient_auth_present = has_bounded_file(
        &data_dir.join("opengradient-auth.sealed"),
        "opengradient-auth.sealed",
    );
    snap
}

fn write_provider_api_key_in(
    data_dir: &Path,
    route_id: &str,
    raw_key: Option<SecretBuf>,
) -> Result<Option<String>, String> {
    let clean = raw_key
        .map(|raw| {
            let trimmed = raw.trim();
            ensure!(
                !trimmed.is_empty(),
                "Enter a non-empty API key before saving."
            );
            ensure!(
                !trimmed.chars().any(char::is_control),
                "API key must not contain control or newline characters."
            );
            Ok::<_, String>(trimmed.to_owned())
        })
        .transpose()?;
    with_vault_lock(data_dir, |path| {
        let mut store = match clean {
            Some(_) => EncryptedCredentialStore::open(path, SecretStore::new(data_dir))
                .map_err(redacted_error)?,
            None => match open_existing_vault(data_dir)? {
                Some(s) => s,
                None => return Ok(None),
            },
        };
        let mask = clean.as_deref().map(mask_secret_hint);
        store
            .set_provider_api_key(route_id, clean)
            .map_err(redacted_error)?;
        Ok(mask)
    })
}

fn extract_http_error_summary(status: u16, body: &[u8]) -> String {
    let parsed = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        ["/error/message", "/message", "/detail", "/error"]
            .into_iter()
            .find_map(|p| v.pointer(p).and_then(nonempty_json_str))
            .map(redact_diagnostic_text)
    });
    let detail = parsed.unwrap_or_else(|| match status {
        401 => "Unauthorized — API key or OAuth session was rejected.".into(),
        402 => "Insufficient account credits (HTTP 402).".into(),
        403 => "Forbidden by provider policy or key scope.".into(),
        404 => "Health/balance endpoint returned HTTP 404.".into(),
        429 => "Rate limited by upstream provider.".into(),
        _ => format!("Upstream returned HTTP {status}."),
    });
    format!("HTTP {status}: {}", Format::end_truncate(&detail, 140))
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
                entry.get("tier").and_then(nonempty_json_str),
            ) {
                tiers.insert(id.to_owned(), tier.to_owned());
            }
        }
    }
    let rates = parsed
        .rate_limits
        .into_iter()
        .take(32)
        .map(|r| VeniceLiveRateRow {
            tier: tiers
                .get(&r.api_model_id)
                .cloned()
                .unwrap_or_else(|| "Private ZDR".into()),
            model_id: r.api_model_id,
            rpm: r.rpm,
            tpm: r.tpm,
        })
        .collect();
    let snap = VeniceLiveSnapshot {
        diem_balance: valid_amount(parsed.diem_balance).map(|f| format!("{f:.2} DIEM")),
        usd_balance: valid_amount(parsed.usd_balance).map(|f| format!("${f:.2}")),
        rates,
        stamp,
    };
    Some((snap, parsed.access_permitted))
}

fn parse_openrouter_key_summary(json: &Value) -> (String, Option<String>) {
    let data = json.get("data").unwrap_or(json);
    let label = data
        .get("label")
        .and_then(nonempty_json_str)
        .map(redact_diagnostic_text);
    let num = |k: &str| {
        data.get(k)
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
    };
    let mut parts = usd_details([
        ("Remaining", num("limit_remaining")),
        ("Used", num("usage")),
        ("Limit", num("limit")),
    ]);
    if data.get("is_free_tier").and_then(Value::as_bool) == Some(true) {
        parts.push("Free tier".into());
    }
    let summary = label.map_or_else(
        || "OpenRouter API key verified".into(),
        |l| format!("OpenRouter key '{l}' verified"),
    );
    (summary, (!parts.is_empty()).then(|| parts.join(" · ")))
}

fn extract_https_host(url: &str) -> Option<String> {
    let host = url
        .trim()
        .strip_prefix("https://")?
        .split(['/', ':'])
        .next()?
        .trim();
    (!host.is_empty()).then(|| host.to_owned())
}

fn count_models_in_json(body: &[u8]) -> Option<usize> {
    let val: Value = serde_json::from_slice(body).ok()?;
    val.get("data")
        .or_else(|| val.get("models"))
        .unwrap_or(&val)
        .as_array()
        .map(Vec::len)
}

type OAuthHandoff = (
    PathBuf,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
);

struct ProviderProbeContext {
    key: CloudProviderKey,
    route_id: &'static str,
    base_url: String,
    data_dir: PathBuf,
    stamp: CloudPostureStamp,
    via_tor: bool,
    tor_proxy: Option<String>,
    chutes_e2ee_enabled: bool,
    blackthorn_connection_mode: BlackthornConnectionMode,
    blackthorn_port: u16,
    runtime: cloak_desktop_service::RuntimeBridge,
    near_model_hint: Option<String>,
    service: DesktopService,
}

struct ProviderProbeOutcome {
    report: ProviderHealthReport,
    venice_live: Option<VeniceLiveSnapshot>,
    near_verified: bool,
    near_proof: Option<TurnNearProof>,
    pearl_verified_host: Option<String>,
    blackthorn_attestation: Option<cloak_core::BlackthornAttestationBundle>,
    blackthorn_cvm_attestation: Option<cloak_core::BlackthornGatewayAttestationSummary>,
    blackthorn_cli_report: Option<cloak_core::BlackthornCliVerifyReport>,
    blackthorn_bridge_probe: Option<cloak_core::BlackthornBridgeProbe>,
    refresh_vault: bool,
}

macro_rules! probe_ensure {
    ($cond:expr, $ctx:expr, $title:expr, $detail:expr) => {
        if !($cond) {
            return Err($ctx.fail($title, Some($detail.into())));
        }
    };
}

macro_rules! probe_fetch {
    ($ctx:expr, $req:expr, $fail_msg:expr, $detail:expr) => {{
        match send_bounded_http!($req, MAX_CLOUD_HTTP_BYTES, "Upstream response") {
            Ok((code, bytes)) if (200..300).contains(&code) => Ok((code, bytes)),
            Ok((code, bytes)) => Err($ctx.fail(extract_http_error_summary(code, &bytes), $detail)),
            Err(e) => Err($ctx.fail($fail_msg, Some(e))),
        }
    }};
}

impl ProviderProbeContext {
    fn report(
        &self,
        ok: bool,
        summary: impl Into<String>,
        detail: Option<String>,
    ) -> ProviderProbeOutcome {
        ProviderProbeOutcome {
            report: ProviderHealthReport {
                ok,
                summary: summary.into(),
                detail,
                live_models: Default::default(),
                stamp: self.stamp,
            },
            venice_live: None,
            near_verified: false,
            near_proof: None,
            pearl_verified_host: None,
            blackthorn_attestation: None,
            blackthorn_cvm_attestation: None,
            blackthorn_cli_report: None,
            blackthorn_bridge_probe: None,
            refresh_vault: false,
        }
    }
    fn ok(&self, summary: impl Into<String>, detail: Option<String>) -> ProviderProbeOutcome {
        self.report(true, summary, detail)
    }
    fn fail(
        &self,
        summary: impl Into<String>,
        detail: Option<String>,
    ) -> Box<ProviderProbeOutcome> {
        Box::new(self.report(false, summary, detail))
    }
    fn diag(&self, summary: &str, err: impl std::fmt::Display) -> Box<ProviderProbeOutcome> {
        self.fail(summary, Some(redacted_error(err)))
    }
}

async fn probe_provider_health_live(ctx: ProviderProbeContext) -> ProviderProbeOutcome {
    probe_provider_health_inner(&ctx)
        .await
        .unwrap_or_else(|e| *e)
}

async fn probe_blackthorn_live(
    ctx: &ProviderProbeContext,
) -> Result<ProviderProbeOutcome, Box<ProviderProbeOutcome>> {
    let (profile, offline) = (ctx.stamp.effective_profile, ctx.stamp.offline);
    if ctx.blackthorn_connection_mode == BlackthornConnectionMode::DirectCvm {
        let cvm =
            probe_blackthorn_direct_cvm(profile, offline, ctx.via_tor, ctx.tor_proxy.as_deref())
                .await
                .map_err(|e| ctx.diag("Could not check Blackthorn Direct CVM", &e))?;
        let _ = reject_symlink_path(&cloak_core::blackthorn::blackthorn_state_path(
            &ctx.data_dir,
        ))
        .ok()
        .and_then(|()| record_blackthorn_cvm_probe(&ctx.data_dir, cvm.clone()).ok());
        let models = if cvm.cvm_models.is_empty() {
            "No CVM models advertised".into()
        } else {
            format!("Live CVM models: {}", cvm.cvm_models.join(", "))
        };
        let mut out = ctx.report(cvm.nonce_matched, cvm.summary.clone(), Some(models));
        out.blackthorn_cvm_attestation = Some(cvm);
        return Ok(out);
    }
    let bundle = match fetch_and_verify_blackthorn_attestation(
        profile,
        offline,
        ctx.via_tor,
        ctx.tor_proxy.as_deref(),
    )
    .await
    {
        Ok(b) => b,
        Err(e) => {
            let mut out = *ctx.diag("Could not check the live Blackthorn policy", &e);
            out.blackthorn_bridge_probe =
                probe_blackthorn_bridge(profile, offline, ctx.blackthorn_port)
                    .await
                    .ok();
            return Ok(out);
        }
    };
    let policy_ok = bundle.verified && bundle.sigstore_verified;
    let mut notes = Vec::new();
    if !policy_ok {
        notes.push(bundle.summary.clone());
    } else if reject_symlink_path(&cloak_core::blackthorn::blackthorn_state_path(
        &ctx.data_dir,
    ))
    .is_err()
    {
        notes.push("Could not save the proof. Check the Blackthorn storage path.".into());
    } else if let Err(err) = cloak_core::mutate_blackthorn_state(&ctx.data_dir, |st| {
        st.last_attestation = Some(bundle.clone());
        Ok(())
    }) {
        notes.push(format!("Could not save the proof. {}", redacted_error(err)));
    }
    let cli_report = if ctx.via_tor {
        None
    } else {
        super::blackthorn::verify_hardware(&ctx.runtime, ctx.data_dir.clone(), ctx.stamp)
            .await
            .unwrap_or_else(|err| {
                notes.push(format!("Hardware check unavailable. {err}"));
                None
            })
    };
    let bridge_probe = match probe_blackthorn_bridge(profile, offline, ctx.blackthorn_port).await {
        Ok(probe) => {
            notes.push(probe.detail.clone());
            Some(probe)
        }
        Err(err) => {
            notes.push(format!(
                "Could not check the bridge. {}",
                redacted_error(err)
            ));
            None
        }
    };
    let cli_ok = cli_report.as_ref().is_none_or(|r| r.verified);
    let bridge_ok = bridge_probe.as_ref().is_some_and(|b| b.reachable);
    let summary = match (policy_ok, cli_ok, bridge_ok) {
        (false, ..) => "Blackthorn policy verification failed",
        (_, false, _) => "Policy & Sigstore verified · Hardware verification failed",
        (_, _, true) => "Policy, Sigstore & bridge verified",
        _ => "Policy & Sigstore verified · Start Local Bridge to chat",
    };
    let mut out = ctx.report(policy_ok && cli_ok, summary, Some(notes.join(" ")));
    out.blackthorn_attestation = Some(bundle);
    out.blackthorn_cli_report = cli_report;
    out.blackthorn_bridge_probe = bridge_probe;
    Ok(out)
}

async fn probe_provider_health_inner(
    ctx: &ProviderProbeContext,
) -> Result<ProviderProbeOutcome, Box<ProviderProbeOutcome>> {
    let (profile, offline) = (ctx.stamp.effective_profile, ctx.stamp.offline);
    probe_ensure!(
        !offline && profile != SecurityProfile::LocalOnly,
        ctx,
        "Blocked by Local only / Offline Session",
        "Zero network requests were sent."
    );
    probe_ensure!(
        profile != SecurityProfile::AnonCloud || ctx.key == CloudProviderKey::Zkapi,
        ctx,
        "Blocked under Anonymous cloud",
        "Only Anon Inference over Tor is available in Anonymous Cloud."
    );
    probe_ensure!(
        !(ctx.key == CloudProviderKey::Chutes && ctx.chutes_e2ee_enabled),
        ctx,
        "Chutes ML-KEM-768 E2EE is not active yet",
        "Stopped cleanly instead of downgrading to standard HTTPS."
    );
    if ctx.key == CloudProviderKey::Antseed {
        let client =
            build_strict_loopback_client(Some(Duration::from_secs(2)), Duration::from_secs(6))
                .map_err(|e| ctx.diag("Loopback client unavailable", e))?;
        let url = format!("{}/models", ctx.base_url.trim_end_matches('/'));
        let (_, bytes) = probe_fetch!(
            ctx,
            client.get(&url).header("Accept", "application/json"),
            "Antseed loopback proxy unreachable",
            Some(url.clone())
        )?;
        let summary = count_models_in_json(&bytes).map_or_else(
            || "Antseed loopback proxy reachable (HTTP 200)".into(),
            |n| {
                format!(
                    "Antseed loopback proxy reachable ({})",
                    Format::plural(n, "model", "models")
                )
            },
        );
        return Ok(ctx.ok(summary, Some(url)));
    }
    probe_ensure!(
        !ctx.via_tor || ctx.tor_proxy.is_some(),
        ctx,
        "Tor routing is required, but no live managed Tor proxy is available",
        "Requests stopped cleanly instead of falling back to direct HTTPS."
    );
    if ctx.key == CloudProviderKey::Blackthorn {
        return probe_blackthorn_live(ctx).await;
    }
    if ctx.key == CloudProviderKey::Zkapi {
        return match ctx.service.zkapi_probe_live().await {
            Ok((summary, detail)) => Ok(ctx.ok(summary, detail)),
            Err(err) => Err(ctx.fail("Anon Inference payment service check stopped", Some(err))),
        };
    }
    if ctx.key == CloudProviderKey::Boundless && ctx.route_id == "tempo" {
        let via = Format::pick(ctx.via_tor, "via Tor", "direct HTTPS");
        let models = ctx
            .service
            .boundless_models_async(BoundlessRailKind::Tempo)
            .recv()
            .await
            .map_err(|_| ctx.fail("Boundless Tempo model check was cancelled", None))?
            .map_err(|e| ctx.fail("Boundless Tempo models unavailable", Some(e)))?;
        let count = Format::plural(models.len(), "model", "models");
        return Ok(ctx.ok(
            format!("Boundless (Tempo) reachable · {count} ({via})"),
            Some("https://api.inference.boundless.network/mpp/v1/models".into()),
        ));
    }
    if ctx.key == CloudProviderKey::Orbio
        && read_bounded_regular_file_if_present(
            &ctx.data_dir.join("orbio-oauth.sealed"),
            MAX_VAULT_FILE_BYTES,
            "orbio-oauth.sealed",
        )
        .map_err(|e| ctx.diag("Orbio session file invalid", e))?
        .is_some()
    {
        let oauth = OrbioOAuthManager::with_broker(
            ctx.data_dir.clone(),
            OrbioNetworkBroker::new(ctx.tor_proxy.clone()),
        );
        if oauth.status(profile).state == OrbioConnectionState::Connected {
            let info = oauth
                .refresh_key_info(profile, ctx.via_tor, chrono::Utc::now())
                .await
                .map_err(|e| ctx.diag("Orbio live balance check failed", e))?;
            let mut parts = usd_details([("Balance", info.balance_usd), ("Used", info.usage_usd)]);
            if !info.scopes.is_empty() {
                parts.push(format!("Scopes: {}", info.scopes.join(", ")));
            }
            let mut out = ctx.ok(
                "Orbio OAuth session & balance verified",
                (!parts.is_empty()).then(|| parts.join(" · ")),
            );
            out.refresh_vault = true;
            return Ok(out);
        }
    }
    let (api_key, wallet_addr) = match open_existing_vault(&ctx.data_dir)
        .map_err(|e| ctx.fail("Vault read failed", Some(e)))?
    {
        Some(s) if ctx.key == CloudProviderKey::OpenGradient => {
            (None, s.connected_address(WalletKind::OpenGradient))
        }
        Some(s) => (
            s.provider_api_key(ctx.route_id)
                .map(|k| SecretBuf::new(k.to_owned())),
            None,
        ),
        None => (None, None),
    };
    let via = Format::pick(ctx.via_tor, "via Tor", "direct HTTPS");
    if ctx.key == CloudProviderKey::Gray {
        let proxy = ctx.tor_proxy.as_deref();
        let Some(key) = api_key else {
            let cat = fetch_gray_catalog_snapshot(profile, offline, ctx.via_tor, proxy)
                .await
                .map_err(|e| ctx.diag("Could not load the Gray.ai catalog", e))?;
            return Ok(ctx.ok(
                format!(
                    "Gray.ai lists {} ({via})",
                    Format::plural(cat.models.len(), "model", "models")
                ),
                Some("Add your Gray.ai API key to check your balance and chat.".into()),
            ));
        };
        let st = fetch_gray_key_status(key.as_str(), profile, offline, ctx.via_tor, proxy)
            .await
            .map_err(|e| ctx.diag("Could not check the Gray.ai key", e))?;
        let mut d = vec![st.balance_micro_usd.map_or_else(
            || "Gray.ai did not report a balance.".into(),
            |b| format!("Balance {}", Format::usd_micros(b)),
        )];
        if let Some(rem) = st.limit_remaining_micro_usd {
            d.push(format!("Key limit remaining {}", Format::usd_micros(rem)));
        }
        if st.trusted_hosts_only {
            d.push("This key requires trusted hosts.".into());
        }
        return Ok(ctx.ok(
            format!("Gray.ai accepted your key ({via})"),
            Some(d.join(" · ")),
        ));
    }
    if matches!(
        ctx.key,
        CloudProviderKey::Fluence | CloudProviderKey::OffRouter
    ) {
        let route = ctx.key.door_routes()[0];
        let models =
            cloak_desktop_service::domains::workspace_agent::runtime::discover_chat_models(
                route,
                ctx.tor_proxy.clone().filter(|_| ctx.via_tor),
                api_key.as_deref().map(String::as_str),
            )
            .await
            .map_err(|e| ctx.fail("Couldn’t refresh models", Some(e)))?;
        if models.is_empty() {
            return Err(ctx.fail("No eligible chat models", None));
        }
        let count = Format::plural(models.len(), "model", "models");
        let mut out = ctx.ok(format!("{count} · {via}"), None);
        out.report.live_models = models.into();
        return Ok(out);
    }
    let (_tor_resolver, client) = tor_http_client!(
        ctx.via_tor,
        ctx.tor_proxy.clone(),
        "Start Tor before probing this provider over Tor."
    )
    .map_err(|e| ctx.fail("Transport setup blocked", Some(e)))?;
    let json_get = |url: &str| {
        let req = client.get(url).header("Accept", "application/json");
        match &api_key {
            Some(k) => req.bearer_auth(k.as_str()),
            None => req,
        }
    };
    match ctx.key {
        CloudProviderKey::OpenRouter | CloudProviderKey::Venice if api_key.is_some() => {
            let or = ctx.key == CloudProviderKey::OpenRouter;
            let (url, fail_msg) = if or {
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
            let (_, bytes) = probe_fetch!(ctx, json_get(url), fail_msg, Some(url.into()))?;
            if or {
                let (summary, detail) = serde_json::from_slice::<Value>(&bytes)
                    .map(|v| parse_openrouter_key_summary(&v))
                    .unwrap_or_else(|_| ("OpenRouter key verified (HTTP 200)".into(), None));
                return Ok(ctx.ok(format!("{summary} ({via})"), detail));
            }
            let (live, permitted) = parse_venice_rate_limits_body(&bytes, ctx.via_tor, ctx.stamp)
                .ok_or_else(|| {
                ctx.fail(
                    "Venice rate-limits response was unreadable JSON",
                    Some(url.into()),
                )
            })?;
            let detail = format!(
                "DIEM: {} · USD: {} · {} rate limit(s)",
                live.diem_balance.as_deref().unwrap_or("—"),
                live.usd_balance.as_deref().unwrap_or("—"),
                live.rates.len()
            );
            let summary = format!(
                "Venice API key {} ({via})",
                Format::pick(
                    permitted,
                    "& rate limits synced",
                    "restricted (accessPermitted=false)"
                )
            );
            let mut out = ctx.report(permitted, summary, Some(detail));
            out.venice_live = Some(live);
            return Ok(out);
        }
        CloudProviderKey::OpenGradient => {
            let tees = fetch_active_tees(
                &client,
                OG_REGISTRY_RPC_URL,
                OG_TEE_REGISTRY_ADDRESS,
                OG_DEFAULT_EXCLUDED_TEE_IDS,
            )
            .await
            .map_err(|e| ctx.diag("OpenGradient TEE registry check failed", e))?;
            let mut parts = vec![format!("{} active TEE(s) on-chain", tees.len())];
            if let Some(addr) = wallet_addr.as_deref() {
                match fetch_opg_wallet_status(&client, OG_BASE_MAINNET_RPC, addr).await {
                    Ok(o) => parts.extend([
                        format!("OPG: {}", o.opg_balance_display),
                        format!("Permit2: {}", o.permit2_allowance_display),
                    ]),
                    Err(e) => parts.push(format!("Base OPG error: {}", redacted_error(e))),
                }
            }
            let ok = !tees.is_empty();
            let s = format!(
                "OpenGradient TEE registry {} ({via})",
                Format::pick(ok, "reachable", "returned 0 active TEEs")
            );
            return Ok(ctx.report(ok, s, Some(parts.join(" · "))));
        }
        CloudProviderKey::Near => {
            let model = ctx
                .near_model_hint
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_NEAR_ATTEST_MODEL)
                .to_owned();
            let (summary, proof) = ctx
                .service
                .verify_near_attestation_live(
                    model.clone(),
                    ctx.via_tor,
                    ctx.tor_proxy.clone(),
                    1_800,
                    false,
                )
                .await
                .map_err(|e| ctx.diag("NEAR hardware attestation appraisal failed", e))?;
            let mut out = ctx.ok(
                format!("NEAR hardware enclave verified ({summary})"),
                Some(format!(
                    "model {model} · modelKey {} · gatewayTlsSha256 {} · \
                     Proves enclave server & key, not model weights or host non-retention.",
                    Format::middle_truncate(&proof.model_key, 20),
                    Format::middle_truncate(&proof.gateway_tls_key_sha256, 20),
                )),
            );
            out.near_verified = true;
            out.near_proof = Some(proof);
            return Ok(out);
        }
        CloudProviderKey::Dolphin => {
            let live_models = match send_bounded_http!(
                client
                    .get(DOLPHIN_METRICS_MODELS_URL)
                    .header("Accept", "application/json"),
                MAX_CLOUD_HTTP_BYTES,
                "Dolphin metrics"
            ) {
                Ok((200..300, b)) => parse_dolphin_models_metrics(&b).unwrap_or_default(),
                _ => Vec::new(),
            };
            let pool_stats = match send_bounded_http!(
                client
                    .get(DOLPHIN_METRICS_STATS_URL)
                    .header("Accept", "application/json"),
                MAX_CLOUD_HTTP_BYTES,
                "Dolphin pool stats"
            ) {
                Ok((200..300, b)) => parse_dolphin_pool_stats(&b).ok(),
                _ => None,
            };
            let pool_detail = format_dolphin_pool_detail(&live_models, pool_stats.as_ref());
            if api_key.is_some() {
                let models_url = format!("{}/models", ctx.base_url.trim_end_matches('/'));
                let (code, bytes) = probe_fetch!(
                    ctx,
                    json_get(&models_url),
                    "Dolphin Lighthouse endpoint unreachable",
                    Some(models_url.clone())
                )?;
                let count = count_models_in_json(&bytes).map_or_else(
                    || format!("HTTP {code}"),
                    |n| Format::plural(n, "online model", "online models"),
                );
                let detail = if pool_detail.is_empty() {
                    Some(models_url)
                } else {
                    Some(pool_detail)
                };
                return Ok(ctx.ok(
                    format!("Dolphin accepted your key · {count} ({via})"),
                    detail,
                ));
            }
            if live_models.is_empty() && pool_stats.is_none() {
                return Err(ctx.fail(
                    "Could not load Dolphin public pool metrics",
                    Some(DOLPHIN_METRICS_MODELS_URL.into()),
                ));
            }
            let summary = format!(
                "Dolphin live pool lists {} ({via})",
                Format::plural(live_models.len(), "model", "models")
            );
            let detail = if pool_detail.is_empty() {
                "Add your Dolphin API key from app.dphn.ai to chat.".into()
            } else {
                format!("{pool_detail} · Add your Dolphin API key from app.dphn.ai to chat.")
            };
            return Ok(ctx.ok(summary, Some(detail)));
        }
        CloudProviderKey::Fireworks => {
            return match super::fireworks::probe_fireworks_live(
                ctx.via_tor,
                ctx.tor_proxy.clone(),
                &ctx.base_url,
                api_key.as_deref().map(String::as_str),
                via,
            )
            .await
            {
                Ok((summary, detail)) => Ok(ctx.ok(summary, detail)),
                Err((summary, detail)) => Err(ctx.fail(summary, detail)),
            };
        }
        CloudProviderKey::Lutheos => {
            return match super::abliterated_providers::probe_lutheos_live(
                ctx.via_tor,
                ctx.tor_proxy.clone(),
                api_key.as_deref().map(String::as_str),
                via,
            )
            .await
            {
                Ok((summary, detail)) => Ok(ctx.ok(summary, detail)),
                Err((summary, detail)) => Err(ctx.fail(summary, detail)),
            };
        }
        CloudProviderKey::Morph => {
            return match super::abliterated_providers::probe_morph_live(
                ctx.via_tor,
                ctx.tor_proxy.clone(),
                api_key.as_deref().map(String::as_str),
                via,
            )
            .await
            {
                Ok((summary, detail)) => Ok(ctx.ok(summary, detail)),
                Err((summary, detail)) => Err(ctx.fail(summary, detail)),
            };
        }
        _ => {}
    }

    let base = Format::pick(
        ctx.key == CloudProviderKey::Orbio,
        ORBIO_API_V1_BASE,
        ctx.base_url.trim_end_matches('/'),
    );
    if base.is_empty() {
        return Err(ctx.fail("No endpoint URL configured for this provider", None));
    }
    let models_url = format!("{base}/models");
    let (code, bytes) = probe_fetch!(
        ctx,
        json_get(&models_url),
        format!("{} endpoint unreachable", ctx.key.short_label()),
        Some(models_url.clone())
    )?;
    let auth = Format::pick(api_key.is_some(), "authenticated", "unauthenticated probe");
    let models = count_models_in_json(&bytes)
        .map_or_else(|| format!("HTTP {code}"), |n| format!("{n} live models"));
    let mut out = ctx.ok(
        format!(
            "{} reachable · {models} ({auth}, {via})",
            ctx.key.short_label()
        ),
        Some(models_url),
    );
    if ctx.key == CloudProviderKey::Pearl {
        out.pearl_verified_host = extract_https_host(base);
        if let (Some(host), Some(key)) = (out.pearl_verified_host.as_deref(), api_key.as_ref()) {
            let residency = if base.eq_ignore_ascii_case(PEARL_GLOBAL_BASE_URL) {
                PearlResidency::Global
            } else if base.eq_ignore_ascii_case(PEARL_EU_BASE_URL) {
                PearlResidency::EnterpriseEu
            } else {
                PearlResidency::EnterpriseCustom
            };
            let fp = key_fingerprint_prefix(key.as_str());
            if let Ok(snap) = parse_models_response(
                &bytes,
                residency,
                host.to_owned(),
                fp.clone(),
                chrono::Utc::now(),
            ) && let Ok(Some(store)) = open_existing_vault(&ctx.data_dir)
                && let Some(cur_key) = store.provider_api_key(ctx.route_id)
            {
                let exp_custom = (residency == PearlResidency::EnterpriseCustom).then_some(base);
                let cur_fp = key_fingerprint_prefix(cur_key);
                let _ = commit_pearl_catalog_if_matching(
                    &ctx.data_dir,
                    residency,
                    exp_custom,
                    &fp,
                    Some(&cur_fp),
                    snap,
                );
            }
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
pub(super) struct ProviderPanel<'a> {
    pub(super) schema: &'a CloudProviderSchema,
    definition: Option<&'a ProviderDefinition>,
    pub(super) ui: &'a CloudUiState,
    pub(super) stamp: CloudPostureStamp,
}

fn split_policy_source(raw: &str) -> (Option<&str>, Option<&str>) {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") {
        let (url, rest) = trimmed
            .find(char::is_whitespace)
            .map_or((trimmed, ""), |idx| {
                (&trimmed[..idx], trimmed[idx..].trim())
            });
        let note = rest
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(rest)
            .trim();
        (Some(url), (!note.is_empty()).then_some(note))
    } else {
        (None, (!trimmed.is_empty()).then_some(trimmed))
    }
}

const TOR_DISCONNECTED: Readiness =
    Readiness::Blocked("Tor is disconnected", Some("Open Tor settings"));
const PAYMENT_STOPPED: Readiness = Readiness::Blocked(
    "Sealed VM payment service is not running",
    Some("Start payment service"),
);

fn orbio_pack_help(pack: MissingPack) -> &'static str {
    match pack {
        MissingPack::Installable => "Install the Orbio Incognito runtime or choose Gateway.",
        MissingPack::Unpublished => {
            "The Orbio Incognito runtime is unavailable in this build. Choose Gateway to use Orbio."
        }
    }
}

impl ProviderPanel<'_> {
    fn route(self) -> (&'static str, NoticeTone, &'static str) {
        let key = self.schema.key;
        if self.definition.is_some_and(|d| {
            d.privacy_matrix.execution_location == ExecutionLocation::ExternalLoopback
        }) || (key == CloudProviderKey::Blackthorn
            && self.ui.blackthorn_connection_mode == BlackthornConnectionMode::LocalBridge)
        {
            (
                "Local proxy",
                NoticeTone::Neutral,
                "Uses a server on this device.",
            )
        } else if self.stamp.offline || self.stamp.effective_profile == SecurityProfile::LocalOnly {
            ("Offline", NoticeTone::Neutral, "Cloud requests are paused.")
        } else if self.ui.provider_uses_tor(key, self.stamp.effective_profile) {
            if self.schema.tor_ready {
                (
                    "Via Tor",
                    NoticeTone::InfoBlue,
                    "Cloak uses Tor for this route.",
                )
            } else {
                (
                    "Tor disconnected",
                    NoticeTone::SecurityOrange,
                    "Connect to Tor to use this route.",
                )
            }
        } else {
            (
                "Direct HTTPS",
                NoticeTone::Neutral,
                "This provider can see your IP address.",
            )
        }
    }

    fn tor_route_sub(self, selected: bool) -> &'static str {
        if self.stamp.offline || self.stamp.effective_profile == SecurityProfile::LocalOnly {
            return "Cloud requests paused";
        }
        match (selected, self.schema.tor_ready) {
            (true, false) => "Tor selected · Not connected",
            (true, true) => TOR_ON_SUB,
            (false, _) => TOR_OFF_SUB,
        }
    }

    fn base_url(self) -> String {
        if self.schema.key == CloudProviderKey::Blackthorn {
            return match self.ui.blackthorn_connection_mode {
                BlackthornConnectionMode::DirectCvm => BLACKTHORN_DIRECT_CVM_BASE_URL.into(),
                BlackthornConnectionMode::LocalBridge => {
                    cloak_core::blackthorn_bridge_base_url(self.ui.blackthorn_loopback_port)
                }
            };
        }
        if self.schema.key == CloudProviderKey::Fireworks {
            return self.ui.fireworks_residency.base_url().into();
        }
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
            .map(|m| m.upstream_model_id.clone());
        Btn::of(
            id,
            label,
            Btn::Primary,
            disabled,
            cx.listener(move |this, _, _, cx| {
                this.trigger_provider_health_probe(key, url.clone(), hint.clone(), cx)
            }),
        )
    }
}

pub(super) fn cloud_action(
    update: fn(&mut CloudUiState),
) -> impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) {
    move |view, cx| view.update_cloud_ui(cx, update)
}

fn provider_error_card(radius: f32, cx: &App) -> Div {
    UiSurface::col()
        .px_3()
        .gap_1()
        .rounded(px(radius))
        .bg(ThemeTokens::of(cx).card_surface)
        .border_1()
        .border_color(NoticeTone::ErrorRed.subtle_border(cx))
}

fn tor_blocked_banner(provider: &str, cx: &App) -> Div {
    PostureBanner::note(
        NoticeTone::SecurityOrange,
        format!("{provider} Tor routing enabled, but Tor is stopped"),
        "Requests stop cleanly instead of falling back to direct HTTPS.",
        cx,
    )
}

fn pearl_draft_text(ui: &CloudUiState, cx: &App) -> String {
    ui.pearl_url_input
        .as_ref()
        .map(|_| read_opt_input(&ui.pearl_url_input, cx))
        .unwrap_or_else(|| ui.pearl_custom_url_draft.clone())
}

pub(super) fn reset_cloud_transport(st: &mut CloudUiState) {
    st.abort_in_flight_network_ops();
    st.refresh_generation = st.refresh_generation.saturating_add(1);
    st.venice_live = None;
    st.orbio_auth_url = None;
    if let Some(p) = st.openrouter_pending_pkce.take() {
        p.clear();
    }
}

enum CloudRow {
    Info(&'static str, &'static str, &'static str),
    Sw(
        &'static str,
        &'static str,
        &'static str,
        bool,
        fn(&mut CloudUiState, bool),
    ),
    Tor(
        &'static str,
        &'static str,
        bool,
        fn(&mut CloudUiState, bool),
    ),
    El(AnyElement),
}

impl CloudUiState {
    fn needs_lock_cleanup(&self) -> bool {
        self.last_observed_locked != Some(true)
            || self.wallet_center.active()
            || !self.provider_key_inputs.is_empty()
            || self.vault_passphrase_input.is_some()
            || self.vault_confirm_input.is_some()
            || self.pearl_url_input.is_some()
            || self.blackthorn_port_input.is_some()
            || self.openrouter_pending_pkce.is_some()
            || self.orbio_auth_url.is_some()
    }
    fn clear_provider_checks(&mut self) {
        self.provider_health.clear();
        self.near_proof_verified_stamp = None;
        self.clear_blackthorn_checks();
        self.pearl_residency_verified_stamp = None;
        self.pearl_residency_verified_host = None;
        self.venice_live = None;
    }
    pub(super) fn checking_keys(&self) -> bool {
        self.vault_scan.busy || self.provider_key.busy || !self.vault_snapshot.loaded
    }
}

impl WorkspaceWindow {
    pub(super) fn cloud_state<'a>(&self, cx: &'a App) -> Option<&'a CloudUiState> {
        cx.try_global::<CloudSphereGlobal>()?
            .0
            .windows
            .get(&self.window_id)
    }
    pub(super) fn cloud_state_mut<'a>(&self, cx: &'a mut App) -> &'a mut CloudUiState {
        cx.default_global::<CloudSphereGlobal>()
            .entry_mut(&self.window_id)
    }

    pub(super) fn cloud_scope(&self, cx: &App) -> Option<GuardToken> {
        if self.active_sphere != CloakSphere::Cloud || self.is_any_break_ui_active(cx) {
            return None;
        }
        let (st, s) = (self.cloud_state(cx)?, self.session.read(cx));
        if !is_cloud_tab_allowed(
            st.active_tab,
            s.security_profile,
            s.offline_session_enforced,
        ) {
            return None;
        }
        let (route, via_tor) = match st.active_tab {
            CloudTab::Provider(k) => (
                k.active_route_id(st),
                st.provider_uses_tor(k, s.security_profile),
            ),
            CloudTab::Overview => ("overview", false),
            CloudTab::Wallets => return None,
            CloudTab::Activity => ("activity", false),
        };
        GuardToken::from_session(s, st.refresh_generation, Some(route), via_tor)
    }

    pub(super) fn sync_cloud_jobs(&self, cx: &mut Context<Self>) {
        if self.active_sphere != CloakSphere::Cloud
            && self
                .cloud_state(cx)
                .is_some_and(|ui| ui.wallet_center.active())
        {
            let state = self.cloud_state_mut(cx);
            state.wallet_center.reset();
            state.clear_idle_wallet_setup();
        }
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
        let Some(st) = cx
            .default_global::<CloudSphereGlobal>()
            .0
            .windows
            .get_mut(&self.window_id)
        else {
            return;
        };
        st.abort_blackthorn_op();
        st.provider_health_slot.cancel();
        st.zkapi_op.cancel();
        st.zkapi_busy_action = None;
        st.zkapi_fee_preview = None;
        st.zkapi_pending_quote = None;
        st.zkapi_quote_stale = false;
        st.vault_scan.cancel();
        st.provider_key.cancel();
        st.provider_health_busy = None;
        st.vault_snapshot = ProviderVaultSnapshot::default();
        st.clear_provider_checks();
        st.status_notice = None;
        cx.notify();
    }

    pub(super) fn cloud_guard(
        &self,
        cx: &App,
        start: CloudPostureStamp,
        gen_of: fn(&CloudUiState) -> u64,
    ) -> Option<GuardToken> {
        let mut token = self.cloud_scope(cx)?;
        let st = self.cloud_state(cx)?;
        let live = st.live_stamp(
            token.policy_epoch,
            token.service_gen,
            token.profile,
            token.offline,
            token.tor_available,
        );
        if live != start {
            return None;
        }
        token.domain_gen = gen_of(st);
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

    pub(super) fn live_cloud_ctx(&self, cx: &App) -> Option<(CloudUiState, CloudPostureStamp)> {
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
                st.set_notice("That link has expired. Start sign-in again.", live)
            });
        };
        let timer = copy_ephemeral_secret(cx, &self.service, &url, Duration::from_secs(30));
        cx.default_global::<CloudLinkTimer>().0 = Some(timer);
        self.update_cloud_ui(cx, |st| {
            st.set_notice("Sign-in link copied. It clears in 30 seconds.", live)
        });
    }

    pub(super) fn cloud_sw(
        &self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        checked: bool,
        mutate: fn(&mut CloudUiState, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Row::view_switch(
            title,
            sub,
            (id, checked, false),
            move |this, v, cx| this.update_cloud_ui(cx, |st| mutate(st, v)),
            cx,
        )
    }

    pub(super) fn set_token_tor_from_cloud_ui(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        match self.service.door_gateway_set_token_tor(enabled) {
            Ok(()) => self.update_cloud_ui(cx, |st| {
                reset_cloud_transport(st);
                st.token_tor = enabled;
                st.status_notice = None;
            }),
            Err(err) => self.update_cloud_ui(cx, |st| st.set_notice(err, live)),
        }
        self.refresh_all_stores(cx);
        self.sync_native_tray_state(cx);
    }

    pub(super) fn token_tor_switch_row(
        &self,
        id: &'static str,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Row::view_switch(
            "Use Tor for shared Cloud routes",
            panel.tor_route_sub(panel.ui.token_tor),
            (
                id,
                panel.ui.token_tor,
                self.session.read(cx).locked
                    || panel.stamp.offline
                    || panel.stamp.effective_profile == SecurityProfile::AnonCloud
                    || self.service.has_external_readonly_host(),
            ),
            |this, v, cx| this.set_token_tor_from_cloud_ui(v, cx),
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
        Row::view_switch(
            title,
            sub,
            (id, checked, self.session.read(cx).locked),
            move |this, v, cx| {
                if this.live_cloud_stamp(cx).is_some() {
                    this.update_cloud_ui(cx, |st| {
                        reset_cloud_transport(st);
                        on_toggle(st, v);
                    });
                }
            },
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
        Row::sub(title, sub, self.cloud_choices(spec, mutate, cx), cx)
    }

    fn cloud_choices<T: Copy + PartialEq + 'static>(
        &self,
        (id, items, active): (&'static str, &[(T, &'static str)], T),
        mutate: fn(&mut CloudUiState, T),
        cx: &Context<Self>,
    ) -> Div {
        SectionTabs::view_choices(
            id,
            items,
            active,
            move |this: &mut Self, val, cx| this.update_cloud_ui(cx, |st| mutate(st, val)),
            cx,
        )
    }

    pub(super) fn ensure_cloud_session_observer(&self, cx: &mut Context<Self>) {
        let locked = self.session.read(cx).locked;
        if !self
            .cloud_state(cx)
            .is_some_and(|st| st.session_observer_bound)
        {
            let sub = cx.observe(&self.session, |this, s, cx| {
                let snap = s.read(cx).clone();
                let (ep, sg, off, tor) = (
                    snap.policy_epoch,
                    snap.service_generation,
                    snap.offline_session_enforced,
                    snap.tor_available,
                );
                let eff = if off {
                    SecurityProfile::LocalOnly
                } else {
                    snap.security_profile
                };
                let token_tor =
                    (!snap.locked).then(|| this.service.door_route_settings().token_tor);
                let st = this.cloud_state_mut(cx);
                let prev_locked = st.last_observed_locked;
                let mut changed = false;
                if st.needs_reconcile(ep, sg, eff, off, tor) {
                    st.reconcile_posture_persistent(ep, sg, eff, off, tor);
                    changed = true;
                }
                if !snap.locked
                    && let Some(tor) = token_tor
                    && st.token_tor != tor
                {
                    reset_cloud_transport(st);
                    st.token_tor = tor;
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
            let win_sub = cx.observe_self(|this, cx| this.sync_cloud_jobs(cx));
            let route_sub = cx.observe_global::<CloudSphereGlobal>(|this, cx| {
                this.sync_saved_blackthorn_settings(cx);
                this.sync_cloud_jobs(cx);
            });
            cx.on_release(|this, cx| {
                if cx.has_global::<CloudJobStore>() {
                    cx.global_mut::<CloudJobStore>().0.remove(&this.window_id);
                }
                if cx.has_global::<CloudSphereGlobal>()
                    && let Some(st) = cx
                        .global_mut::<CloudSphereGlobal>()
                        .0
                        .windows
                        .get_mut(&this.window_id)
                {
                    st.wallet_center.reset();
                    st.abort_in_flight_network_ops();
                    st.vault_scan.cancel();
                    st.provider_key.cancel();
                }
            })
            .detach();
            let g = cx.default_global::<CloudSphereGlobal>();
            let st = g.entry_mut(&self.window_id);
            st.session_observer_bound = true;
            st.last_observed_locked = Some(locked);
            for s in [sub, win_sub, route_sub] {
                g.add_subscription(&self.window_id, s);
            }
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
        if st.provider_key.busy || (!force && st.vault_scan.busy) {
            return;
        }
        let incognito = st.active_tab == CloudTab::Provider(CloudProviderKey::Orbio)
            && st.orbio_mode == OrbioModeTab::Incognito;
        let gen_id = st.vault_scan.begin();
        let slot = st.vault_scan.abort.clone();
        let (data_dir, handle) = (
            self.service.data_dir(),
            self.service.runtime_bridge().handle(),
        );
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| this.cloud_guard(cx, start, |st| st.vault_scan.gen_id),
            async move {
                handle
                    .spawn_blocking(move || {
                        let missing = incognito
                            .then(|| {
                                match inspect_single_pack_readonly(&data_dir, "orbio_incognito") {
                                    RuntimePackStatus::Unpublished => {
                                        Some(MissingPack::Unpublished)
                                    }
                                    st if st.is_on_disk() => None,
                                    _ => Some(MissingPack::Installable),
                                }
                            })
                            .flatten();
                        (
                            inspect_credentials_vault_readonly(&data_dir, start.effective_profile),
                            missing,
                        )
                    })
                    .await
                    .unwrap_or_else(|_| {
                        (
                            ProviderVaultSnapshot {
                                loaded: true,
                                vault_error: Some("Could not check saved keys. Try again.".into()),
                                ..Default::default()
                            },
                            None,
                        )
                    })
            },
            move |this, (snap, missing), cx| {
                cx.default_global::<CloudJobStore>()
                    .0
                    .entry(this.window_id.clone())
                    .or_default()
                    .missing_pack = missing;
                this.update_cloud_ui(cx, |st| {
                    st.vault_scan.finish_if(gen_id);
                    if snap.vault_error.is_some()
                        || snap.configured_keys != st.vault_snapshot.configured_keys
                    {
                        st.clear_provider_checks();
                    }
                    st.vault_snapshot = snap;
                });
            },
        );
        self.cloud_state_mut(cx).vault_scan.busy = started;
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
        let (data_dir, svc, removing) =
            (self.service.data_dir(), self.service.clone(), key.is_none());
        let st = self.cloud_state_mut(cx);
        if st.checking_keys() || st.vault_snapshot.vault_error.is_some() {
            return;
        }
        if route_id == "blackthorn"
            && (st.blackthorn_bridge_busy || st.provider_health_busy.is_some())
        {
            st.abort_in_flight_network_ops();
        }
        st.clear_provider_checks();
        let gen_id = st.provider_key.begin();
        let slot = st.provider_key.abort.clone();
        let handle = self.service.runtime_bridge().handle();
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
                (provider_vault_route_id(provider, st) == route_id)
                    .then(|| this.cloud_guard(cx, start, |st| st.provider_key.gen_id))
                    .flatten()
            },
            async move {
                handle
                    .spawn_blocking(move || {
                        let session = svc
                            .snapshot()
                            .ok()
                            .filter(|s| start.matches_session(s))
                            .ok_or("Cloak locked or the session changed.")?;
                        let notice = match write_provider_api_key_in(&data_dir, route_id, key)? {
                            Some(mask) => format!(
                                "Saved the {route_id} API key ({mask}) in encrypted storage."
                            ),
                            None => format!("Removed the {route_id} API key."),
                        };
                        svc.door_gateway_reload_credentials();
                        if route_id == "blackthorn" {
                            svc.stop_blackthorn_bridge();
                        }
                        Ok::<_, String>((
                            notice,
                            inspect_credentials_vault_readonly(&data_dir, session.security_profile),
                        ))
                    })
                    .await
                    .map_err(|_| "Key update interrupted. Refresh the vault to check.")?
            },
            move |this, res, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.provider_key.finish_if(gen_id);
                    match res {
                        Ok((notice, snap)) => {
                            st.vault_scan.cancel();
                            st.vault_snapshot = snap;
                            if removing && route_id == "venice" {
                                st.venice_live = None;
                            }
                            st.set_notice(notice, start);
                        }
                        Err(err) => st.set_notice(
                            format!(
                                "Could not {} the {route_id} API key: {err}",
                                Format::pick(removing, "remove", "save")
                            ),
                            start,
                        ),
                    }
                });
            },
        );
        self.update_cloud_ui(cx, |st| st.provider_key.busy = started);
    }

    fn missing_orbio_pack(
        &self,
        key: CloudProviderKey,
        ui: &CloudUiState,
        cx: &App,
    ) -> Option<MissingPack> {
        (key == CloudProviderKey::Orbio && ui.orbio_mode == OrbioModeTab::Incognito)
            .then(|| {
                cx.try_global::<CloudJobStore>()
                    .and_then(|j| j.0.get(&self.window_id))
                    .and_then(|j| j.missing_pack)
            })
            .flatten()
    }

    pub(super) fn provider_readiness(&self, panel: ProviderPanel<'_>, cx: &App) -> Readiness {
        self.check_provider_access(
            panel.schema.key,
            panel.ui,
            panel.stamp,
            panel.schema.tor_ready,
            cx,
        )
    }

    fn check_provider_access(
        &self,
        key: CloudProviderKey,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        tor_ready: bool,
        cx: &App,
    ) -> Readiness {
        let route = key.active_route_id(ui);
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
                && ui.blackthorn_connection_mode == BlackthornConnectionMode::LocalBridge
                && validate_blackthorn_port(ui.blackthorn_loopback_port).is_err());
        let missing_pack = self.missing_orbio_pack(key, ui, cx);
        let s = self.session.read(cx);
        let state = readiness(ReadinessChecks {
            locked: s.locked,
            mode: self.break_ui_mode(cx),
            offline_forbidden: stamp.offline && (!loopback || key == CloudProviderKey::Blackthorn),
            local_only_forbidden: s.security_profile == SecurityProfile::LocalOnly,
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
        let caps = self.service.platform_capabilities();
        if key == CloudProviderKey::Zkapi
            && !(zkapi_supported_on_platform(platform) && caps.supports_zkapi_sealed_vm())
        {
            return Readiness::Blocked("Requires a Mac with Apple silicon", None);
        }
        if !def.is_some_and(|d| d.supported_platforms.supports(platform)) {
            return Readiness::Blocked("Unavailable for this build", None);
        }
        if key == CloudProviderKey::Chutes && ui.chutes_e2ee_enabled {
            return Readiness::Blocked("Encrypted Chutes requests are unavailable", None);
        }
        if ui.provider_uses_tor(key, stamp.effective_profile) && !tor_ready {
            return TOR_DISCONNECTED;
        }
        if key == CloudProviderKey::Zkapi
            && !self.service.door_gateway_snapshot().paranoid.zkapi_ready
        {
            return PAYMENT_STOPPED;
        }
        Readiness::Ready
    }

    pub(super) fn trigger_provider_health_probe(
        &self,
        key: CloudProviderKey,
        base_url: String,
        near_model_hint: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.ensure_cloud_session_observer(cx);
        self.sync_cloud_jobs(cx);
        let Some((ui, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        if ui.active_tab != CloudTab::Provider(key) || ui.provider_health_busy.is_some() {
            return;
        }
        let tor_ready = live.tor_available
            && self
                .service
                .door_gateway_snapshot()
                .cover_traffic
                .tor_available;
        if let Readiness::Blocked(reason, _) =
            self.check_provider_access(key, &ui, live, tor_ready, cx)
        {
            return self.update_cloud_ui(cx, |st| st.set_notice(reason, live));
        }
        let data_dir = self.service.data_dir();
        let probe_ctx = ProviderProbeContext {
            key,
            route_id: provider_vault_route_id(key, &ui),
            base_url,
            tor_proxy: self.service.discover_managed_tor_endpoint(tor_ready),
            data_dir,
            stamp: live,
            via_tor: ui.provider_uses_tor(key, live.effective_profile),
            chutes_e2ee_enabled: ui.chutes_e2ee_enabled,
            blackthorn_connection_mode: ui.blackthorn_connection_mode,
            blackthorn_port: ui.blackthorn_loopback_port,
            runtime: self.service.runtime_bridge().clone(),
            near_model_hint,
            service: self.service.clone(),
        };
        self.spawn_cloud_provider_op(
            key,
            live,
            probe_provider_health_live(probe_ctx),
            move |this, out, cx| {
                let refresh_vault = out.refresh_vault;
                let st = this.cloud_state_mut(cx);
                if let Some(v) = out.venice_live {
                    st.venice_live = Some(v);
                }
                if key == CloudProviderKey::Near {
                    st.near_proof_verified_stamp = out.near_verified.then_some(live);
                    st.near_live_stage1_proof = out.near_proof;
                    if out.near_verified {
                        st.near_proof_inspector_open = true;
                    }
                }
                if key == CloudProviderKey::Pearl {
                    st.pearl_residency_verified_stamp =
                        out.pearl_verified_host.as_ref().map(|_| live);
                    st.pearl_residency_verified_host = out.pearl_verified_host;
                }
                st.set_notice(out.report.summary.clone(), live);
                st.provider_health.insert(key, out.report);
                if key == CloudProviderKey::Blackthorn {
                    st.blackthorn_attestation = out.blackthorn_attestation;
                    st.blackthorn_cvm_attestation = out.blackthorn_cvm_attestation;
                    st.blackthorn_cli_report = out.blackthorn_cli_report;
                    let bundle = st.blackthorn_attestation.as_ref();
                    let cvm_ok = st
                        .blackthorn_cvm_attestation
                        .as_ref()
                        .is_some_and(|c| c.nonce_matched);
                    let policy_ok = cvm_ok
                        || (bundle.is_some_and(|b| b.verified && b.sigstore_verified)
                            && st.blackthorn_cli_report.as_ref().is_none_or(|r| r.verified));
                    st.blackthorn_policy_verified_stamp = policy_ok.then_some(live);
                    st.blackthorn_rekor_index =
                        bundle.and_then(|b| b.rekor_log_index).unwrap_or(-1);
                    if policy_ok {
                        st.blackthorn_verify_details_open = true;
                    }
                    let port = st.blackthorn_loopback_port;
                    if let Some(bp) = out.blackthorn_bridge_probe {
                        this.service
                            .record_blackthorn_bridge_probe(port, bp.reachable, bp.models);
                    }
                }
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
        let gen_id = st.provider_health_slot.begin();
        let slot = st.provider_health_slot.abort.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&slot, None),
            move |this, cx| {
                (this.cloud_state(cx)?.active_tab == CloudTab::Provider(key))
                    .then(|| this.cloud_guard(cx, start, |st| st.provider_health_slot.gen_id))
                    .flatten()
            },
            work,
            move |this, out, cx| {
                let st = this.cloud_state_mut(cx);
                st.provider_health_slot.finish_if(gen_id);
                st.provider_health_busy = None;
                apply(this, out, cx);
            },
        );
        self.update_cloud_ui(cx, |st| {
            st.provider_health_slot.busy = started;
            st.provider_health_busy = started.then_some(key);
        });
    }

    fn spawn_cloud_oauth_op<T: Send + 'static>(
        &self,
        key: CloudProviderKey,
        required_live: Option<CloudPostureStamp>,
        reload_on_ok: bool,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        on_done: impl FnOnce(&mut Self, Result<T, String>, CloudPostureStamp, &mut Context<Self>)
        + 'static,
        cx: &mut Context<Self>,
    ) {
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
                    svc.runtime_bridge()
                        .handle()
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

    fn set_oauth_status(
        &self,
        provider: CloudProviderKey,
        msg: impl Into<String>,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) {
        self.update_cloud_ui(cx, |st| {
            st.oauth_status.insert(provider, stamp.note(msg));
        });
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
            let msg = match provider {
                CloudProviderKey::Orbio => {
                    if ok {
                        st.orbio_auth_url = None;
                    }
                    result.unwrap_or_else(|e| format!("Orbio token exchange failed: {e}"))
                }
                CloudProviderKey::OpenRouter => match result {
                    Ok(m) => format!("OpenRouter connected. API key saved ({m})."),
                    Err(e) => format!("OpenRouter PKCE exchange failed: {e}"),
                },
                _ => unreachable!(),
            };
            st.oauth_status.insert(provider, stamp.note(msg.clone()));
            if ok && st.active_tab == CloudTab::Provider(provider) {
                st.set_notice(msg, stamp);
            }
        });
        if ok {
            self.trigger_cloud_vault_scan(true, cx);
        }
    }

    fn oauth_callback_ctx(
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

    fn start_oauth_action(&mut self, key: CloudProviderKey, cx: &mut Context<Self>) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        if live.offline || live.effective_profile != SecurityProfile::PrivateCloud {
            if key == CloudProviderKey::Orbio {
                self.update_cloud_ui(cx, |st| {
                    st.set_notice(
                        "Orbio OAuth requires Private cloud with Offline Session off.",
                        live,
                    )
                });
            }
            return;
        }
        if key == CloudProviderKey::Orbio {
            let data_dir = self.service.data_dir();
            return self.spawn_cloud_oauth_op(
                key,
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
                |this, res, now, cx| {
                    this.update_cloud_ui(cx, |st| {
                        let msg = match res {
                            Ok(url) => {
                                st.orbio_auth_url = Some(now.note(url));
                                "Orbio PKCE S256 session started; open the auth link in your \
                                 browser, then click Complete Callback."
                                    .into()
                            }
                            Err(err) => format!("Could not start Orbio OAuth: {err}"),
                        };
                        st.oauth_status
                            .insert(CloudProviderKey::Orbio, now.note(msg));
                    });
                },
                cx,
            );
        }
        let (verifier, challenge) = match cloak_core::regents_account::generate_pkce_pair() {
            Ok(p) => p,
            Err(e) => {
                return self.set_oauth_status(
                    key,
                    format!("PKCE generation failed: {e}"),
                    live,
                    cx,
                );
            }
        };
        let state = uuid::Uuid::new_v4().to_string();
        let auth_url = format!(
            "https://openrouter.ai/auth?callback_url=cloak%3A%2F%2Foauth%2Fopenrouter%2Fcallback\
             &code_challenge={challenge}&code_challenge_method=S256&state={state}"
        );
        let pending = OpenRouterPendingPkce::new(
            auth_url,
            state,
            chrono::Utc::now().timestamp() + 300,
            verifier,
        );
        self.update_cloud_ui(cx, |st| {
            if let Some(old) = st.openrouter_pending_pkce.take() {
                old.clear();
            }
            st.openrouter_pending_pkce = Some(pending);
            st.oauth_status.insert(
                key,
                live.note(
                    "OpenRouter PKCE S256 ready (5m TTL); copy the auth link, finish in browser, \
                     then click Exchange Callback.",
                ),
            );
        });
    }

    fn take_oauth_handoff(
        &self,
        provider: CloudProviderKey,
        via_tor: bool,
        live: CloudPostureStamp,
    ) -> Result<OAuthHandoff, String> {
        let (slug, label) = (provider.id(), provider.short_label());
        let data_dir = self.service.data_dir();
        let tor_proxy = self
            .service
            .discover_managed_tor_endpoint(live.tor_available);
        ensure!(
            !via_tor || tor_proxy.is_some(),
            format!("Start Tor to finish signing in to {label}. You can retry this step.")
        );
        let cb = self
            .service
            .take_pending_oauth_callback(slug)
            .ok_or_else(|| {
                format!("No pending cloak://oauth/{slug}/callback handoff in memory.")
            })?;
        if let Some(err) = cb.error() {
            let desc = cb
                .error_description()
                .map(|d| format!(": {}", redact_diagnostic_text(d)))
                .unwrap_or_default();
            return Err(format!(
                "{label} OAuth returned error '{}'{}",
                redact_diagnostic_text(err),
                desc
            ));
        }
        let code = cb.code().map(str::to_owned).ok_or_else(|| {
            format!("{label} OAuth callback missing required authorization code.")
        })?;
        Ok((
            data_dir,
            tor_proxy,
            code,
            cb.state().map(str::to_owned),
            cb.iss().map(str::to_owned),
        ))
    }

    fn complete_oauth_action(&mut self, key: CloudProviderKey, cx: &mut Context<Self>) {
        let Some((ui, live)) = self.oauth_callback_ctx(key, cx) else {
            return;
        };
        if key == CloudProviderKey::Orbio {
            let via_tor = ui.orbio_tor;
            let res = self
                .take_oauth_handoff(key, via_tor, live)
                .and_then(|(d, t, c, s, i)| {
                    let st = s.ok_or("Orbio OAuth callback was missing required state.")?;
                    Ok((d, t, c, st, i))
                });
            let (data_dir, tor_proxy, code, state, iss) = match res {
                Ok(v) => v,
                Err(msg) => return self.set_oauth_status(key, msg, live, cx),
            };
            return self.spawn_cloud_oauth_op(
                key,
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
                        .map(|s| {
                            format!(
                                "Orbio connected ({} granted).",
                                Format::plural(s.granted_scopes.len(), "scope", "scopes")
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
        let Some(pending) = ui.openrouter_pending_pkce.clone() else {
            return self.set_oauth_status(
                key,
                "Start sign-in here before returning from OpenRouter.",
                live,
                cx,
            );
        };
        let clear_err = |this: &mut Self, msg: &str, cx: &mut Context<Self>| {
            this.update_cloud_ui(cx, |st| {
                st.openrouter_pending_pkce = None;
                st.oauth_status.insert(key, live.note(msg));
            });
        };
        if chrono::Utc::now().timestamp() >= pending.expires_at_unix {
            pending.clear();
            return clear_err(
                self,
                "This sign-in link expired. Start again to get a new link.",
                cx,
            );
        }
        let via_tor = ui.provider_uses_tor(key, live.effective_profile);
        let (data_dir, tor_proxy, code, state, _) =
            match self.take_oauth_handoff(key, via_tor, live) {
                Ok(v) => v,
                Err(msg) => return self.set_oauth_status(key, msg, live, cx),
            };
        let state_ok = state
            .as_deref()
            .filter(|s| !s.is_empty() && !pending.state.is_empty())
            .is_some_and(|got| constant_time_eq(pending.state.as_bytes(), got.as_bytes()));
        if !state_ok {
            return self.set_oauth_status(
                key,
                "OpenRouter PKCE state missing or mismatch — callback rejected.",
                live,
                cx,
            );
        }
        let Some(verifier) = pending.take_verifier() else {
            return clear_err(
                self,
                "This sign-in link has already been used. Start again to get a new link.",
                cx,
            );
        };
        self.cloud_state_mut(cx).openrouter_pending_pkce = None;
        let svc = self.service.clone();
        self.spawn_cloud_oauth_op(
            key,
            Some(live),
            true,
            async move {
                let (_tor_resolver, client) = tor_http_client!(
                    via_tor,
                    tor_proxy,
                    "Start Tor before completing OpenRouter sign-in over Tor."
                )?;
                let (status, bytes) = send_bounded_http!(
                    client
                        .post("https://openrouter.ai/api/v1/auth/keys")
                        .header("Accept", "application/json")
                        .json(&json!({
                            "code": code,
                            "code_verifier": verifier.as_str(),
                            "code_challenge_method": "S256"
                        })),
                    MAX_CLOUD_HTTP_BYTES,
                    "Upstream response"
                )?;
                ensure!(
                    (200..300).contains(&status),
                    extract_http_error_summary(status, &bytes)
                );
                let parsed: Value = serde_json::from_slice(&bytes)
                    .map_err(|_| "OpenRouter key exchange returned unreadable JSON.")?;
                let api_key = SecretBuf::new(
                    parsed
                        .get("key")
                        .and_then(nonempty_json_str)
                        .ok_or("OpenRouter response missing key field.")?
                        .to_owned(),
                );
                ensure!(
                    svc.snapshot().is_ok_and(|s| live.matches_session(&s)),
                    "The session changed. Start OpenRouter sign-in again."
                );
                write_provider_api_key_in(&data_dir, "openrouter", Some(api_key))?
                    .ok_or_else(|| "Could not save OpenRouter key.".into())
            },
            |this, res, stamp, cx| {
                this.finish_cloud_sign_in(CloudProviderKey::OpenRouter, res, stamp, cx)
            },
            cx,
        );
    }

    fn disconnect_orbio_oauth_action(&mut self, cx: &mut Context<Self>) {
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
            |this, res, now, cx| {
                this.update_cloud_ui(cx, |st| {
                    st.orbio_auth_url = None;
                    let msg = match res {
                        Ok(()) => "Cleared local Orbio rotating OAuth session.".into(),
                        Err(e) => format!("Could not disconnect Orbio locally: {e}"),
                    };
                    st.oauth_status
                        .insert(CloudProviderKey::Orbio, now.note(msg));
                });
                this.trigger_cloud_vault_scan(true, cx);
            },
            cx,
        );
    }

    fn render_provider_vault_and_health_group(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (ui, stamp, key) = (panel.ui, panel.stamp, panel.schema.key);
        let sess_locked = self.session.read(cx).locked;
        let state = self.provider_readiness(panel, cx);
        let hidden = sess_locked || self.is_any_break_ui_active(cx);
        let checking = !hidden && ui.checking_keys();
        let denied = ui.vault_snapshot.vault_error.is_some();
        let live_disabled = hidden || checking || denied;
        let route_id = provider_vault_route_id(key, ui);
        let accepts_key = provider_accepts_api_key(key, panel.definition);
        let saved_mask = ui.vault_snapshot.configured_keys.get(route_id);
        let wallet_kind = provider_wallet_kind(key, ui);
        let wallet_addr = wallet_kind.and_then(|wk| ui.vault_snapshot.wallet_addresses.get(&wk));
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
        let can_probe = available
            && endpoint.is_ok()
            && !(key == CloudProviderKey::Blackthorn && ui.blackthorn_busy());
        let vault_sub = if checking {
            "Checking…".into()
        } else if hidden {
            "Saved keys are hidden.".into()
        } else if denied {
            "Saved keys unavailable. Your keys are unchanged.".into()
        } else {
            let vault = &ui.vault_snapshot;
            let mut parts = Vec::new();
            if key == CloudProviderKey::Orbio {
                let status = match vault.orbio_oauth_state {
                    Some(OrbioConnectionState::Connected) => "Connected",
                    Some(OrbioConnectionState::SuspendedByProfile) => {
                        "Suspended by Security Profile"
                    }
                    Some(OrbioConnectionState::RefreshUncertain) => "Refresh uncertain — reconnect",
                    Some(OrbioConnectionState::Revoked) => "Revoked — reconnect",
                    _ => "Disconnected",
                };
                parts.push(format!("OAuth: {status}"));
                parts.extend(vault.orbio_balance_label.clone());
                parts.extend(saved_mask.map(|m| format!("Gateway key {m}")));
            } else if accepts_key {
                parts.push(match saved_mask {
                    Some(m) => format!("API key saved · {m}"),
                    None if key == CloudProviderKey::Blackthorn => {
                        "API key optional with a signed-in bridge".into()
                    }
                    None => "No API key saved".into(),
                });
            }
            if key == CloudProviderKey::OpenGradient && vault.opengradient_auth_present {
                parts.push("OpenGradient CLI-auth session present".into());
            }
            if parts.is_empty() {
                parts.push(
                    match panel.definition.map(|d| d.auth_type) {
                        Some(ProviderAuthType::None) => "No API key required (loopback proxy)",
                        Some(ProviderAuthType::ZkTicket) => "One-time unlinkable ETH ticket pool",
                        Some(ProviderAuthType::Wallet) => "Self-custody",
                        _ => "Managed on this device",
                    }
                    .into(),
                );
            }
            parts.join(" · ")
        };
        let refresh = Btn::view(
            format!("cloud-vault-refresh-{}", key.id()),
            Format::pick(
                checking,
                "Checking…",
                Format::pick(denied, "Retry access", "Refresh"),
            ),
            Btn::Ghost,
            hidden || ui.provider_key.busy || ui.vault_scan.busy,
            |this, cx| this.trigger_cloud_vault_scan(true, cx),
            cx,
        );
        let mut rows = vec![Row::sub(
            "Provider access",
            vault_sub,
            refresh.tooltip("Check saved access on this device"),
            cx,
        )];
        if let Some(wk) = wallet_kind
            && !live_disabled
        {
            let prefix = key.id();
            let (w_sub, mut w_actions) = match wallet_addr.cloned() {
                Some(addr) => {
                    let short = Format::middle_truncate(&addr, 20);
                    let copy = Btn::view(
                        format!("cloud-wallet-copy-{prefix}"),
                        "Copy Address",
                        Btn::Ghost,
                        false,
                        move |this, cx| {
                            if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                                cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                            }
                        },
                        cx,
                    )
                    .accessibility_label("Copy wallet address")
                    .tooltip("Copy address");
                    (short.to_string(), UiSurface::row_wrap().gap_1().child(copy))
                }
                None => ("No wallet yet".into(), UiSurface::row_wrap().gap_1()),
            };
            w_actions = w_actions.children(self.wallet_actions(
                prefix,
                wallet_addr.is_none().then_some(wk),
                cx,
            ));
            rows.push(Row::sub(wk.title(), w_sub, w_actions, cx));
            if let Some(custody) = self.wallet_fields(prefix, cx) {
                rows.push(custody);
            }
        }
        if !live_disabled && self.settings_show_agent_tooltips(cx) {
            let storage = format!(
                "Encrypted storage · {} · Route {route_id}{}",
                ui.vault_snapshot.backing_label,
                Format::pick(
                    accepts_key,
                    " · Inference reads saved keys from credentials.enc",
                    ""
                ),
            );
            rows.push(
                UiSurface::padded(UiSurface::selectable_text(
                    format!("cloud-vault-storage-{}", key.id()),
                    storage,
                    cx,
                ))
                .into_any_element(),
            );
        }
        let existing = ui.provider_key_inputs.get(route_id).cloned();
        if accepts_key {
            let edit_lbl = Format::pick(
                existing.is_some(),
                "Edit key",
                Format::pick(saved_mask.is_some(), "Replace API Key…", "Add API Key…"),
            );
            let portal = match key {
                CloudProviderKey::Fluence => Some("https://inference.fluence.cloud/app/keys"),
                CloudProviderKey::OffRouter => Some("https://app.offrouter.org/"),
                _ => None,
            };
            let controls = UiSurface::row_wrap()
                .gap_1()
                .when_some(portal.filter(|_| saved_mask.is_none()), |bar, url| {
                    let open = cx.listener(move |view, _, w, cx| {
                        crate::spheres::shared_integration::open_external_url_confirm_dialog(
                            &view.service,
                            view.window_id.clone(),
                            "provider-key-portal",
                            url.into(),
                            w,
                            cx,
                        );
                    });
                    bar.child(Btn::of(
                        "get-provider-key",
                        "Get API Key…",
                        Btn::Ghost,
                        live_disabled,
                        open,
                    ))
                })
                .child(Btn::of(
                    format!("cloud-key-edit-{}", key.id()),
                    edit_lbl,
                    Btn::Ghost,
                    live_disabled,
                    cx.listener(move |this, _, w, cx| {
                        if this.live_cloud_stamp(cx).is_none() {
                            return;
                        }
                        let inp = this
                            .cloud_state_mut(cx)
                            .provider_key_inputs
                            .get(route_id)
                            .cloned()
                            .unwrap_or_else(|| {
                                let created = cx.new(|cx| {
                                    InputCap::capped_input(w, cx, "Paste API key…", 512)
                                        .masked(true)
                                });
                                this.cloud_state_mut(cx)
                                    .provider_key_inputs
                                    .insert(route_id.to_owned(), created.clone());
                                created
                            });
                        w.focus(&inp.focus_handle(cx), cx);
                        cx.notify();
                    }),
                ))
                .when(saved_mask.is_some(), |r| {
                    r.child(Btn::of(
                        format!("cloud-key-clear-{}", key.id()),
                        "Clear Key",
                        Btn::Danger,
                        live_disabled,
                        cx.listener(move |this, _, w, cx| {
                            let inp = this
                                .cloud_state_mut(cx)
                                .provider_key_inputs
                                .get(route_id)
                                .cloned();
                            set_opt_input(&inp, "", w, cx);
                            this.change_provider_key_action(route_id, None, cx);
                        }),
                    ))
                });
            rows.push(Row::sub(
                "API key",
                Format::pick(
                    sess_locked,
                    "Unlock Cloak to save or remove provider API keys.",
                    "Cloak encrypts saved keys on this device, masks them and never logs them.",
                ),
                controls,
                cx,
            ));
            if let Some(inp) = existing.filter(|_| !live_disabled) {
                let save_inp = inp.clone();
                let save_btn = Btn::of(
                    format!("cloud-key-save-{}", key.id()),
                    Format::pick(ui.provider_key.busy, "Saving…", "Save API key"),
                    Btn::Primary,
                    sess_locked || ui.provider_key.busy,
                    cx.listener(move |this, _, w, cx| {
                        let raw = SecretBuf::new(save_inp.read(cx).value().to_string());
                        save_inp.update(cx, |s, cx| s.set_value(String::new(), w, cx));
                        this.change_provider_key_action(route_id, Some(raw), cx);
                    }),
                );
                let close_inp = inp.clone();
                let close_btn = Btn::act(
                    format!("cloud-key-close-{}", key.id()),
                    "Close",
                    Btn::Ghost,
                    cx.listener(move |this, _, w, cx| {
                        close_inp.update(cx, |s, cx| s.set_value(String::new(), w, cx));
                        this.cloud_state_mut(cx)
                            .provider_key_inputs
                            .remove(route_id);
                        cx.notify();
                    }),
                );
                rows.push(
                    v_flex()
                        .id(format!("cloud-key-editor-{}", key.id()))
                        .px_3()
                        .py_2()
                        .gap_1p5()
                        .child(
                            Input::new(&inp)
                                .id(format!("cloud-key-input-{}", key.id()))
                                .aria_label(format!("{} API key", key.short_label()))
                                .mask_toggle()
                                .w_full(),
                        )
                        .child(Btn::pair(save_btn, close_btn))
                        .into_any_element(),
                );
            }
        }
        let (probe_title, probe_label) = match key {
            CloudProviderKey::Blackthorn
                if ui.blackthorn_connection_mode == BlackthornConnectionMode::DirectCvm =>
            {
                ("Blackthorn Direct CVM API", "Check Direct CVM")
            }
            CloudProviderKey::Blackthorn => (
                "Blackthorn bridge and live policy",
                "Verify policy and bridge",
            ),
            CloudProviderKey::Gray if saved_mask.is_none() => {
                ("Gray.ai public catalog", "Check models")
            }
            CloudProviderKey::Gray => ("Gray.ai account", "Check key and balance"),
            CloudProviderKey::Dolphin if saved_mask.is_none() => {
                ("Dolphin public pool & pricing", "Check pool & pricing")
            }
            CloudProviderKey::Dolphin => ("Dolphin key & live pool", "Check key & pool"),
            CloudProviderKey::Fireworks if saved_mask.is_none() => {
                ("Fireworks Serverless ZDR", "Check endpoint")
            }
            CloudProviderKey::Fireworks => (
                "Fireworks key & live serverless models",
                "Check key & models",
            ),
            CloudProviderKey::Lutheos if saved_mask.is_none() => {
                ("Lutheos Normal & Abliterated ZDR", "Check catalog")
            }
            CloudProviderKey::Lutheos => ("Lutheos key & live models", "Check key & models"),
            CloudProviderKey::Morph if saved_mask.is_none() => {
                ("Morph open & uncensored catalog", "Check catalog")
            }
            CloudProviderKey::Morph => ("Morph key & live models", "Check key & models"),
            CloudProviderKey::Fluence => ("Zero-retention models", "Refresh models"),
            CloudProviderKey::OffRouter => ("Chat models", "Refresh models"),
            CloudProviderKey::Boundless => ("Boundless API", "Check models"),
            _ => ("Live Endpoint Health & Balance", "Check Health & Balance"),
        };
        let orbio_pack =
            (!hidden && !stamp.offline && stamp.effective_profile == SecurityProfile::PrivateCloud)
                .then(|| self.missing_orbio_pack(key, ui, cx))
                .flatten();
        let tor_blocked = state == TOR_DISCONNECTED;
        let zkapi_needs_setup = state == PAYMENT_STOPPED;
        let (route_label, route_tone, _) = panel.route();
        let probe_sub = match state {
            Readiness::Blocked(..) if let Some(pack) = orbio_pack => orbio_pack_help(pack).into(),
            TOR_DISCONNECTED => "Connect to Tor to check this provider.".into(),
            Readiness::Blocked(..) if zkapi_needs_setup => {
                "Start the payment service below to check your connection and balance.".into()
            }
            Readiness::Blocked(r, Some(a)) => format!("{r} · {a}"),
            Readiness::Blocked(r, None) => r.to_owned(),
            Readiness::Ready if probe_busy => "Checking…".into(),
            Readiness::Ready if key == CloudProviderKey::Boundless => "Request the model list without sending a chat.".into(),
            Readiness::Ready
                if key == CloudProviderKey::Blackthorn
                    && ui.blackthorn_connection_mode == BlackthornConnectionMode::DirectCvm =>
            {
                "Check live CVM models and verify Arcium’s SEV-SNP gateway attestation nonce at bt-api.arcium.com/v1.".into()
            }
            Readiness::Ready if key == CloudProviderKey::Blackthorn => format!(
                "Check the bridge at 127.0.0.1:{} and compare Arcium’s live policy with its published statement.",
                ui.blackthorn_loopback_port
            ),
            Readiness::Ready if key == CloudProviderKey::Gray && saved_mask.is_none() => {
                "You can check available models before adding an API key.".into()
            }
            Readiness::Ready if key == CloudProviderKey::Dolphin && saved_mask.is_none() => {
                "Check live GPU pool capacity and pricing before adding an API key from app.dphn.ai."
                    .into()
            }
            Readiness::Ready if key == CloudProviderKey::Fireworks && saved_mask.is_none() => {
                format!(
                    "Add your Fireworks API key (fw_...) from app.fireworks.ai to check live \
                     serverless models on {}.",
                    ui.fireworks_residency.host()
                )
            }
            Readiness::Ready if key == CloudProviderKey::Lutheos && saved_mask.is_none() => {
                "Check the live Lutheos normal & abliterated catalog or add an lrsk-... API key \
                 from lutheos.com/sign-in."
                    .into()
            }
            Readiness::Ready if key == CloudProviderKey::Morph && saved_mask.is_none() => {
                "Check the live Morph catalog or add a Morph API key from \
                 morphllm.com/dashboard/api-keys."
                    .into()
            }
            Readiness::Ready if matches!(key, CloudProviderKey::Fluence | CloudProviderKey::OffRouter) => {
                if saved_mask.is_none() {
                    "Browse first. Add a key to chat.".into()
                } else {
                    "Compare prices and context windows.".into()
                }
            }
            Readiness::Ready => endpoint.as_ref().err().cloned().unwrap_or_else(|| {
                "Check the connection and available balance.".into()
            }),
        };
        let probe_id = if key == CloudProviderKey::Blackthorn {
            "blackthorn-verify-btn".into()
        } else {
            format!("cloud-health-probe-{}", key.id())
        };
        let probe_btns = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(route_label, route_tone, cx))
            .when(
                orbio_pack == Some(MissingPack::Installable) && !hidden,
                |r| {
                    r.child(Btn::v_win_act(
                        "orbio-probe-open-packs",
                        "Open Pack Setup",
                        Btn::Secondary,
                        WorkspaceWindow::open_cloud_runtime_packs,
                        cx,
                    ))
                },
            )
            .when(tor_blocked, |r| {
                r.child(Btn::v_win_act(
                    format!("cloud-tor-settings-{}", key.id()),
                    "Tor Settings",
                    Btn::Ghost,
                    |this, w, cx| {
                        this.open_settings_at(SettingsAnchor::Tor, w, cx);
                    },
                    cx,
                ))
            })
            .child(panel.probe_button(
                probe_id,
                Format::pick(checking || probe_busy, "Checking…", probe_label),
                !can_probe,
                endpoint.unwrap_or_default(),
                cx,
            ))
            .when(probe_busy, |r| {
                r.child(Btn::v_ghost(
                    format!("cloud-health-cancel-{}", key.id()),
                    "Cancel",
                    |this, cx| {
                        if let Some(live) = this.live_cloud_stamp(cx) {
                            this.update_cloud_ui(cx, |st| {
                                st.abort_in_flight_network_ops();
                                st.set_notice("Cancelled live provider health check.", live);
                            });
                        }
                    },
                    cx,
                ))
            });
        rows.push(Row::sub(probe_title, probe_sub, probe_btns, cx));
        UiSurface::col()
            .when_some(health, |el, r| {
                let tone = if r.ok {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::ErrorRed
                };
                let detail = r
                    .detail
                    .unwrap_or_else(|| "Verified live against endpoint.".into());
                el.child(PostureBanner::note(tone, r.summary, detail, cx))
            })
            .child(UiSurface::group_rows(
                format!("vault-health-{}", key.id()),
                rows,
                cx,
            ))
    }

    pub(super) fn render_provider_detail(
        &self,
        schema: &CloudProviderSchema,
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
                .is_some_and(|st| !st.vault_snapshot.loaded && !st.vault_scan.busy)
        {
            self.trigger_cloud_vault_scan(false, cx);
        }
        let ui = &cx.global::<CloudSphereGlobal>().read_for(&self.window_id);
        let (dark, active_id) = (cx.theme().is_dark(), schema.key.active_route_id(ui));
        let def_opt = schema.route_def_by_id(active_id);
        let panel = ProviderPanel {
            schema,
            definition: def_opt,
            ui,
            stamp,
        };
        let cooldowns = self.door_cooldowns_for_posture(stamp, cx);
        let (cooldown_pill, busy_models) = super::overview::resolve_detail_cooldown(
            schema,
            ui,
            stamp,
            &cooldowns,
            self.break_ui_mode(cx),
        );
        let guide = || schema.key.value_card(ui).map(|c| c.guide(cx));
        let content = UiSurface::col()
            .flex_shrink_0()
            .gap_4()
            .when_else(
                schema.key == CloudProviderKey::Boundless,
                |el| {
                    el.child(self.boundless_header(ui.boundless_method, cx))
                        .child(
                            UiSurface::row_wrap()
                                .gap_2()
                                .child(UiSurface::quiet("Status", cx))
                                .child(cooldown_pill.pill(cx))
                                .children(guide().map(|b| b.ml_auto())),
                        )
                },
                |el| {
                    el.child(
                        PageHeader::new(schema.display_name.clone())
                            .compact()
                            .subtitle(schema.subtitle)
                            .right(UiSurface::row_wrap().gap_2().child(cooldown_pill.pill(cx)).children(guide()))
                            .render(cx),
                    )
                },
            )
            .when(!busy_models.is_empty(), |el| {
                el.child(UiSurface::quiet(
                    format!("Model cooldowns active: {}", busy_models.join(" · ")),
                    cx,
                ))
            })
            .when_some(
                super::break_ui::preview_detail_error_card(self.break_ui_mode(cx)),
                |el, (title, body)| {
                    el.child(
                        provider_error_card(10., cx)
                            .py_2p5()
                            .child(UiSurface::heading_xs(title))
                            .child(UiSurface::selectable_text(
                                "cloud-worst-error-diag",
                                body,
                                cx,
                            )),
                    )
                },
            )
            .when_some(schema.platform_note.clone(), |el, note| {
                let tone = if schema.platform_supported { NoticeTone::Neutral } else { NoticeTone::SecurityOrange };
                el.child(PostureBanner::note(tone, "Platform & Runtime Scope", note, cx))
            })
            .when(def_opt.is_none(), |el| {
                el.child(PostureBanner::note(
                    NoticeTone::SecurityOrange,
                    "Provider route unavailable",
                    format!("Route '{active_id}' is missing from the bundled registry. Cloak won’t substitute another provider."),
                    cx,
                ))
            });
        #[cfg(feature = "pack-work-markets")]
        let content = if schema.key == CloudProviderKey::Pearl
            && !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
        {
            let content = content.child(self.pearl_sections(ui.pearl_section, cx));
            if ui.pearl_section != cloak_platform::chrome::CloudSubRoute::Pearl {
                return UiSurface::scroll_pane(format!(
                    "provider-detail-{}",
                    ui.pearl_section.canonical_slug()
                ))
                .child(content.child(self.render_pearl_workbench(ui.pearl_section, cx)));
            }
            content
        } else {
            content
        };
        let content = content
            .child(self.render_provider_modes_group(schema, taxonomy, ui, stamp, dark, cx))
            .when(schema.key != CloudProviderKey::Boundless || ui.boundless_method == BoundlessRailKind::ApiKey, |el| {
                el.child(self.render_provider_vault_and_health_group(panel, cx))
            })
            .when(!self.session.read(cx).locked, |el| el.child(self.render_provider_specific_panel(panel, cx)))
            .when_some(def_opt, |el, def| {
                let (pm, cap) = (&def.privacy_matrix, &def.capabilities);
                let payment = match &pm.payment_visibility {
                    PaymentVisibility::FreeLocal => "Free on this device".into(),
                    PaymentVisibility::UnlinkableEthDeposit => "Unlinkable ETH deposit".into(),
                    PaymentVisibility::OnchainWallet => "Self-custodial on-chain wallet".into(),
                    PaymentVisibility::AccountBilled { metering_delay_note } => {
                        metering_delay_note.clone().unwrap_or_else(|| "Billed to provider account".into())
                    }
                };
                let verification = match schema.key {
                    CloudProviderKey::Blackthorn => "The local bridge checks the GPU during inference.",
                    CloudProviderKey::Gray => "Cloak does not verify Gray.ai receipt IDs.",
                    _ => verification_status_label(pm.verification_status),
                };
                let mut pm_rows: Vec<AnyElement> = [
                    ("Execution location", execution_location_label(pm.execution_location)),
                    ("Account linkage", account_linkage_label(pm.account_linkage)),
                    ("Plaintext visibility", plaintext_access_label(pm.plaintext_access)),
                    ("Verification status", verification),
                ]
                .into_iter()
                .map(|(k, v)| Row::kv(k, None, v, cx))
                .collect();
                let (route_label, _, cloak_route_sub) = panel.route();
                pm_rows.extend([
                    Row::kv("Provider Tor support", None, tor_support_label(def.tor_support), cx),
                    Row::kv("Request cancellation", None, cancellation_label(def.cancellation_semantics), cx),
                    Row::kv_sub("Next Cloak connection", cloak_route_sub, route_label, cx),
                    readout_row(
                        format!("cloud-endpoint-{}", def.id),
                        "Billing & endpoint",
                        format!(
                            "{} · {} · {} · Route {}",
                            panel.base_url(),
                            Format::plural(def.allowed_origins.len(), "origin", "origins"),
                            payment,
                            def.id
                        ),
                        "Selectable URL",
                        cx,
                    ),
                ]);
                let (policy_url, policy_note) =
                    split_policy_source(&pm.retention_policy.policy_source);
                let evidence_text = policy_note
                    .or(policy_url)
                    .unwrap_or("No policy citation recorded.");
                let links_blocked = self.session.read(cx).locked
                    || stamp.offline
                    || stamp.effective_profile == SecurityProfile::LocalOnly;
                let source_ctrl: AnyElement = match policy_url {
                    Some(url) => {
                        let url_owned = url.to_owned();
                        Btn::v_win(
                            format!("cloud-policy-source-{}", schema.key.id()),
                            "Policy Source ↗",
                            Btn::Ghost,
                            links_blocked,
                            move |this, w, cx| {
                                open_external_url_confirm_dialog(
                                    &this.service,
                                    this.window_id.clone(),
                                    "cloud-policy-source",
                                    url_owned.clone(),
                                    w,
                                    cx,
                                );
                            },
                            cx,
                        )
                        .accessibility_label(format!(
                            "Open privacy policy source for {}",
                            schema.display_name
                        ))
                        .tooltip(url.to_owned())
                        .into_any_element()
                    }
                    None => div().into_any_element(),
                };
                pm_rows.push(Row::sub(
                    "Retention evidence",
                    evidence_text.to_owned(),
                    source_ctrl,
                    cx,
                ));
                let pm_sub = format!("Checked {}", pm.retention_policy.checked_at);
                let live_models = ui
                    .provider_health
                    .get(&schema.key)
                    .filter(|r| r.ok && r.stamp == stamp && !r.live_models.is_empty())
                    .map(|r| &r.live_models);
                let models_title = match live_models {
                    Some(models) => format!("Choose a model ({}) · Input / output per 1M tokens", models.len()),
                    None if schema.models.is_empty() => "Models".into(),
                    None => format!("Catalog models ({})", schema.models.len()),
                };
                let yn = |b| Format::pick(b, "Yes", "No");
                el.child(
                    UiSurface::col()
                        .child(UiSurface::section_header("6-Axis Privacy Fact Matrix", Some(pm_sub.into()), cx))
                        .child(UiSurface::group_rows(format!("pm-{}", schema.key.id()), pm_rows, cx)),
                )
                .child(UiSurface::section_header(
                    models_title,
                    Some(
                        format!(
                            "Streaming: {} · Tools: {} · Vision: {} · Prompt cache: {} · ZDR param: {}",
                            yn(cap.streaming), yn(cap.tools), yn(cap.vision), yn(cap.prompt_caching), yn(cap.zdr_parameter)
                        )
                        .into(),
                    ),
                    cx,
                ))
                .child(self.render_provider_models_group(schema, live_models, cx))
            });
        UiSurface::scroll_pane(format!("provider-detail-{}", schema.key.id())).child(content)
    }

    fn render_provider_modes_group(
        &self,
        schema: &CloudProviderSchema,
        taxonomy: &EvaluatedPrivacyTaxonomy,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let route_id = provider_vault_route_id(schema.key, ui);
        let has_key = ui.vault_snapshot.configured_keys.contains_key(route_id);
        let health = ui
            .provider_health
            .get(&schema.key)
            .filter(|r| r.ok && r.stamp == stamp);
        let connection_ready = match schema.key {
            CloudProviderKey::Blackthorn
                if ui.blackthorn_connection_mode == BlackthornConnectionMode::LocalBridge =>
            {
                health.is_some_and(|r| r.summary.contains("bridge verified"))
            }
            CloudProviderKey::Blackthorn | CloudProviderKey::Gray | CloudProviderKey::Fireworks => {
                has_key && health.is_some()
            }
            _ => false,
        };
        let rows = schema.modes.iter().map(|mode| {
            let chips =
                UiSurface::row_wrap()
                    .gap_1()
                    .children(mode.enforced_tags.iter().filter_map(|tag| {
                        taxonomy.tags.iter().find(|t| t.id == *tag).map(|m| {
                            let label = (schema.key == CloudProviderKey::Boundless
                                && *tag == CloudPrivacyTag::Zdr)
                                .then_some("Varies by model");
                            render_privacy_tag_chip_labeled(m, label, dark)
                        })
                    }));
            let st = match schema.key {
                CloudProviderKey::Orbio if mode.id == "incognito" => {
                    match self.missing_orbio_pack(schema.key, ui, cx) {
                        Some(MissingPack::Installable) => "Setup required",
                        Some(MissingPack::Unpublished) => "Unavailable in this build",
                        None if ui.orbio_mode == OrbioModeTab::Incognito => "Selected",
                        None => "Not selected",
                    }
                }
                CloudProviderKey::Boundless => match mode.id.as_str() {
                    "mpp" => "Session deposit",
                    "key" => "Account credits",
                    _ => "Pay per request",
                },
                CloudProviderKey::Blackthorn
                | CloudProviderKey::Gray
                | CloudProviderKey::Fireworks => {
                    if !mode.runnable {
                        "Not selected"
                    } else if connection_ready {
                        "Ready"
                    } else {
                        "Selected"
                    }
                }
                _ => Format::pick(mode.runnable, "Supported", "Off or unavailable"),
            };
            let sub = match (&mode.non_privacy_badge, &mode.caveat) {
                (Some(b), Some(c)) => Some(format!("{b} — {c}").into()),
                (None, Some(t)) | (Some(t), None) => Some(t.clone().into()),
                (None, None) => None,
            };
            let name = if schema.key == CloudProviderKey::Orbio && mode.id == "gateway" {
                "Gateway"
            } else {
                &mode.label
            };
            Row::custom(format!("{name} · {st}"), sub, chips, cx).into_any_element()
        });
        UiSurface::group_rows(format!("modes-{}", schema.key.id()), rows, cx)
    }

    fn build_cloud_rows(
        &self,
        panel: ProviderPanel<'_>,
        specs: Vec<CloudRow>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        specs
            .into_iter()
            .map(|r| match r {
                CloudRow::Info(t, d, v) => Row::kv_sub(t, d, v, cx),
                CloudRow::Sw(id, t, d, c, f) => self.cloud_sw(id, t, d, c, f, cx),
                CloudRow::Tor(id, t, c, f) => {
                    self.cloud_tor_sw(id, t, panel.tor_route_sub(c), c, f, cx)
                }
                CloudRow::El(el) => el,
            })
            .collect()
    }

    fn render_provider_specific_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use CloudProviderKey as K;
        use CloudRow::{El, Info, Sw, Tor};
        let (ui, stamp, key) = (panel.ui, panel.stamp, panel.schema.key);
        let (group_id, specs) = match key {
            K::Near => return self.render_near_panel(panel, cx).into_any_element(),
            K::Venice => return self.render_venice_panel(panel, cx).into_any_element(),
            K::Pearl => return self.render_pearl_panel(panel, cx).into_any_element(),
            K::Malibu => return self.render_malibu_panel(panel, cx).into_any_element(),
            K::Blackthorn => return self.render_blackthorn_panel(panel, cx).into_any_element(),
            K::Antseed => {
                let Some(def) = panel.definition else {
                    return EmptyState::quiet_group(
                        "antseed-panel",
                        "Antseed route is unavailable in the bundled provider registry.",
                        cx,
                    )
                    .into_any_element();
                };
                let auth = match def.auth_type {
                    ProviderAuthType::None => "none",
                    ProviderAuthType::BearerApiKey => "bearerApiKey",
                    ProviderAuthType::Wallet => "wallet",
                    ProviderAuthType::KeyOrWallet => "keyOrWallet",
                    ProviderAuthType::ZkTicket => "zkTicket",
                    ProviderAuthType::OAuthPkceRotating => "oauthPkceRotating",
                };
                let (state_lbl, state_tone, state_sub) =
                    match ui.provider_health.get(&K::Antseed).filter(|r| r.stamp == stamp) {
                        Some(r) if r.ok => (
                            "Connected",
                            NoticeTone::LiveGreen,
                            format!("{} · {}", r.summary, def.base_url),
                        ),
                        Some(_) => (
                            "Not running",
                            NoticeTone::SecurityOrange,
                            "Local proxy was not reachable. Start Antseed in Work → Antseed."
                                .into(),
                        ),
                        None => (
                            "Not checked",
                            NoticeTone::Neutral,
                            "Start the local Antseed proxy in Work → Antseed, then check \
                             connection above."
                                .into(),
                        ),
                    };
                let details_text = format!(
                    "Proxy URL: {}\nRoute ID: {}\nAuth type: {auth}\nHeaders: x-antseed-peer, \
                     x-antseed-service\nPlaintext: {}",
                    def.base_url,
                    def.id,
                    plaintext_access_label(def.privacy_matrix.plaintext_access)
                );
                let controls = UiSurface::row_wrap()
                    .gap_1()
                    .child(StatusPill::label(state_lbl, state_tone, cx))
                    .child(Btn::v_win_act(
                        "antseed-open-work-setup",
                        "Set Up Antseed",
                        Btn::Secondary,
                        |this, w, cx| {
                            this.navigate_destination(
                                CloakDestination::work(WorkSubRoute::Antseed),
                                w,
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(Btn::v_ghost(
                        "antseed-toggle-details",
                        Format::pick(ui.antseed_details_open, "Hide Details", "Connection Details"),
                        cloud_action(|st| st.antseed_details_open = !st.antseed_details_open),
                        cx,
                    ));
                let bound = format!(
                    "{} · Self-custodial Base wallet managed in Work → Antseed.",
                    tor_support_label(def.tor_support)
                );
                let mut rows = vec![
                    El(Row::sub("Local Antseed proxy", state_sub, controls, cx)),
                    El(Row::kv_sub(
                        "Tor & settlement",
                        bound,
                        "Direct P2P only",
                        cx,
                    )),
                ];
                if ui.antseed_details_open {
                    let copy_text = details_text.clone();
                    let copy_btn = Btn::view(
                        "antseed-copy-details",
                        "Copy Details",
                        Btn::Ghost,
                        self.session.read(cx).locked || self.is_any_break_ui_active(cx),
                        move |this, cx| {
                            if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_text.clone(),
                                ));
                            }
                        },
                        cx,
                    );
                    rows.push(El(Row::selectable(
                        format!("antseed-endpoint-{}", def.id),
                        "Connection details",
                        details_text,
                        true,
                        copy_btn,
                        cx,
                    )));
                }
                ("antseed-panel", rows)
            }
            K::Chutes => {
                let row = self.cloud_sw(
                    "chutes-e2ee-switch",
                    "Require Attested ML-KEM-768 E2EE",
                    "Standard HTTPS is the default. Selecting a TEE model over HTTPS does not add client-side E2EE.",
                    ui.chutes_e2ee_enabled,
                    |st, v| {
                        st.chutes_e2ee_enabled = v;
                        st.refresh_generation = st.refresh_generation.saturating_add(1);
                    },
                    cx,
                );
                return UiSurface::col()
                    .when(ui.chutes_e2ee_enabled, |el| {
                        el.child(PostureBanner::note(
                            NoticeTone::SecurityOrange,
                            "Attested ML-KEM-768 E2EE blocks requests until wired",
                            "Live ML-KEM-768 E2EE negotiation is not yet active; Cloak stops \
                             Chutes requests instead of silently downgrading to HTTPS.",
                            cx,
                        ))
                    })
                    .child(UiSurface::group_rows("chutes-panel", [row], cx))
                    .into_any_element();
            }
            K::Zkapi => return self.render_zkapi_panel(panel, cx),
            K::Fireworks => return self.render_fireworks_panel(ui, cx),
            K::Lutheos => return self.render_lutheos_panel(cx),
            K::Morph => return self.render_morph_panel(cx),
            K::Fluence | K::OffRouter | K::Phala | K::DeepInfra | K::AkashMl | K::Dolphin => {
                let (gid, title, sub, val) = match key {
                    K::Fluence => (
                        "fluence-panel",
                        "Zero retention",
                        "Fluence enforces this for every request. Your key’s fallback settings still apply.",
                        "Required",
                    ),
                    K::OffRouter => (
                        "offrouter-panel",
                        "Message privacy",
                        "OffRouter can read your messages. Retention varies by host.",
                        "Prepaid key",
                    ),
                    K::Phala => (
                        "phala-panel",
                        "Attested Gateway & Signed Per-Reply Receipts",
                        "Check the signed receipt for each reply. The provider sets retention terms.",
                        "Verify per reply",
                    ),
                    K::DeepInfra => (
                        "deepinfra-panel",
                        "DeepInfra API",
                        "Direct hosted models document ZDR with exceptions; third-party models are \
                         excluded and not filtered automatically.",
                        "Account key",
                    ),
                    K::Dolphin => (
                        "dolphin-panel",
                        "Dolphin Lighthouse Pool",
                        "Decentralized GPU pool with server-side logprobs checks; hardware faults \
                         fall back to OpenRouter ZDR. Create keys and credits at app.dphn.ai.",
                        "Prepaid USD",
                    ),
                    _ => (
                        "akashml-panel",
                        "AkashML Managed Credits",
                        "Transient inputs carry up to a 30-day error-log retention exception \
                         (not strict ZDR). No AKT wallet required.",
                        "Account credits",
                    ),
                };
                (gid, vec![Info(title, sub, val)])
            }
            K::Boundless => match ui.boundless_method {
                BoundlessRailKind::BaseX402 if panel.schema.platform_supported => {
                    return self.render_boundless_panel(cx);
                }
                BoundlessRailKind::BaseX402 => (
                    "boundless-base",
                    vec![Info("Base", "Payments are unavailable on this platform.", "USDC")],
                ),
                BoundlessRailKind::Tempo => return self.render_boundless_tempo_extras(panel, cx),
                BoundlessRailKind::ApiKey => return self.render_boundless_api_key_panel(cx),
            },
            K::Orbio => (
                "orbio-panel",
                vec![
                    El(self.cloud_ch(
                        "Active Orbio route",
                        "Incognito uses an attested server. Gateway hosts can read your prompts.",
                        (
                            "orbio-mode",
                            &[(OrbioModeTab::Incognito, "Incognito TEE"), (OrbioModeTab::Gateway, "Gateway")],
                            ui.orbio_mode,
                        ),
                        |st, m| st.orbio_mode = m,
                        cx,
                    )),
                    Tor("orbio-tor-switch", "Route Orbio over Tor", ui.orbio_tor, |st, v| st.orbio_tor = v),
                ],
            ),
            K::OpenGradient => (
                "og-panel",
                vec![
                    El(self.cloud_ch(
                        "OpenGradient route mode",
                        "OHTTP oblivious relay vs Base $OPG Permit2 x402 (commercial upstreams receive plaintext).",
                        (
                            "og-mode",
                            &[(OpenGradientTab::PrivateOhttp, "Private (OHTTP)"), (OpenGradientTab::VerifiedX402, "Verified ($OPG x402)")],
                            ui.og_mode,
                        ),
                        |st, m| st.og_mode = m,
                        cx,
                    )),
                    Sw(
                        "og-private-settlement-switch",
                        "PRIVATE settlement mode (default)",
                        "Avoids posting prompt/output hashes on-chain while verifying registry RSA-PSS signatures.",
                        ui.og_settlement_private,
                        |st, v| st.og_settlement_private = v,
                    ),
                ],
            ),
            K::Surplus => (
                "surplus-panel",
                vec![
                    Sw(
                        "surplus-zdr-switch",
                        "Strict Zero Retention (:zdr)",
                        "Sends x-si-require: data.zdr on /zdr route and stops if no ZDR provider is available.",
                        ui.surplus_require_zdr,
                        |st, v| st.surplus_require_zdr = v,
                    ),
                    El(self.token_tor_switch_row("surplus-token-tor-switch", panel, cx)),
                    El(Row::kv_sub(
                        "Base USDC Permit2 approval cap",
                        "Bounded Permit2 allowance; never grants unlimited ERC-20 approval.",
                        Format::usd_micros(ui.surplus_permit2_cap_micro_usd),
                        cx,
                    )),
                ],
            ),
            K::PrimeInference => (
                "prime-panel",
                vec![
                    Sw(
                        "prime-gateway-switch",
                        "Show Prime Gateway third-party models",
                        "Prime Hosted runs directly on Prime; Prime Gateway routes to third-party hosts.",
                        ui.prime_show_gateway,
                        |st, v| st.prime_show_gateway = v,
                    ),
                    Tor("prime-tor-switch", "Route Prime Inference over Tor", ui.prime_tor, |st, v| st.prime_tor = v),
                    Info(
                        "Optional team header & local spend cap",
                        "Supports x-prime-team-id. Cloak spend cap applies locally only.",
                        "Cloak-side cap only",
                    ),
                ],
            ),
            K::Gray => {
                let mut r = vec![
                    Info(
                        "Chat routing",
                        Format::pick(ui.gray_trusted_hosts, "Trusted hosts only", "Open market"),
                        ui.gray_routing_mode.as_str(),
                    ),
                    El(Row::kv(
                        "Relay changes",
                        None,
                        Format::pick(ui.gray_exclude_relay_changes, "Excluded", "Allowed"),
                        cx,
                    )),
                    Info(
                        "Connection",
                        "Applies to Gray.ai checks and chat.",
                        Format::pick(ui.gray_via_tor, "Tor required", "Direct HTTPS"),
                    ),
                    Info(
                        "Receipt IDs",
                        "For independent verification, use gray-lane-verify within 30 days.",
                        "Unverified by Cloak",
                    ),
                ];
                if let Some(pin) = ui
                    .gray_pin_ref
                    .as_deref()
                    .filter(|p| cloak_core::is_valid_gray_ref_hex(p))
                {
                    r.push(El(readout_row(
                        "gray-route-pin",
                        "Pinned provider or supplier",
                        pin.trim(),
                        "Only this route",
                        cx,
                    )));
                }
                ("gray-panel", r)
            }
            K::OpenRouter => return self.render_openrouter_panel(panel, cx),
            K::Engy => (
                "engy-panel",
                vec![
                    Sw(
                        "engy-zdr-switch",
                        "Require Certified ZDR (strict HTTP 503)",
                        "Sends provider.zdr=true and stops with HTTP 503 if unavailable. TOPLOC checks math, not hardware privacy.",
                        ui.engy_require_zdr,
                        |st, v| st.engy_require_zdr = v,
                    ),
                    El(self.cloud_ch(
                        "Region header (x-engy-region)",
                        "Pin worker region explicitly.",
                        ("engy-reg", &[("auto", "auto"), ("eu", "eu"), ("us", "us")], ui.engy_region),
                        |st, r| st.engy_region = r,
                        cx,
                    )),
                ],
            ),
        };
        let mut rows = self.build_cloud_rows(panel, specs, cx);
        if key == K::Orbio {
            self.append_oauth_rows(&mut rows, panel, cx);
        }
        UiSurface::group_rows(group_id, rows, cx).into_any_element()
    }

    pub(super) fn append_oauth_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) {
        let (ui, stamp, key) = (panel.ui, panel.stamp, panel.schema.key);
        let orbio = key == CloudProviderKey::Orbio;
        let orbio_pack = (!self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && !stamp.offline
            && stamp.effective_profile == SecurityProfile::PrivateCloud)
            .then(|| self.missing_orbio_pack(key, ui, cx))
            .flatten();
        let disabled = self.provider_readiness(panel, cx) != Readiness::Ready
            || ui.provider_health_busy.is_some();
        let (route_label, route_tone, _) = panel.route();
        let (title, help, url) = if orbio {
            (
                "Orbio sign-in",
                orbio_pack
                    .map(orbio_pack_help)
                    .unwrap_or("Sign in to Orbio to connect this device."),
                ui.orbio_auth_url.as_ref().and_then(|n| n.current(stamp)),
            )
        } else {
            (
                "OpenRouter sign-in",
                "Sign in to save your OpenRouter key encrypted on this device.",
                ui.openrouter_pending_pkce
                    .as_ref()
                    .map(|p| p.auth_url.as_str()),
            )
        };
        let connected =
            orbio && ui.vault_snapshot.orbio_oauth_state == Some(OrbioConnectionState::Connected);
        let controls = UiSurface::row_wrap()
            .gap_1()
            .child(StatusPill::label(route_label, route_tone, cx))
            .when(
                orbio_pack == Some(MissingPack::Installable)
                    && !self.session.read(cx).locked
                    && !self.is_any_break_ui_active(cx),
                |r| {
                    r.child(Btn::v_win_act(
                        "orbio-oauth-open-packs",
                        "Open Pack Setup",
                        Btn::Secondary,
                        WorkspaceWindow::open_cloud_runtime_packs,
                        cx,
                    ))
                },
            )
            .child(Btn::view(
                Format::pick(orbio, "orbio-start-pkce-btn", "openrouter-start-pkce-btn"),
                "Sign In…",
                Btn::Primary,
                disabled,
                move |this, cx| this.start_oauth_action(key, cx),
                cx,
            ))
            .child(Btn::view(
                Format::pick(orbio, "orbio-consume-pkce-btn", "openrouter-check-pkce-btn"),
                "Finish Sign-In",
                Btn::Ghost,
                disabled,
                move |this, cx| this.complete_oauth_action(key, cx),
                cx,
            ))
            .when(connected, |r| {
                r.child(Btn::view(
                    "orbio-disconnect-btn",
                    "Disconnect",
                    Btn::Danger,
                    self.session.read(cx).locked
                        || self.is_any_break_ui_active(cx)
                        || ui.checking_keys()
                        || ui.vault_snapshot.vault_error.is_some(),
                    Self::disconnect_orbio_oauth_action,
                    cx,
                ))
            });
        let sub = ui
            .oauth_status
            .get(&key)
            .and_then(|n| n.current(stamp))
            .unwrap_or(help);
        rows.push(Row::sub(title, sub.to_owned(), controls, cx));
        if let Some(url) = url {
            rows.push(Row::selectable(
                Format::pick(orbio, "orbio-auth-url-row", "openrouter-auth-url-row"),
                Format::pick(
                    orbio,
                    "Orbio Authorization URL (copy & open in browser)",
                    "OpenRouter PKCE URL (copy & open in browser)",
                ),
                Format::middle_truncate(url, 84),
                true,
                Btn::v_ghost(
                    Format::pick(orbio, "orbio-copy-auth-url", "openrouter-copy-auth-url"),
                    "Copy Link",
                    move |this, cx| this.copy_cloud_auth_link(key, cx),
                    cx,
                ),
                cx,
            ));
        }
    }

    fn render_near_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let tor_blocked = ui.near_via_tor && !panel.schema.tor_ready;
        let verified = !tor_blocked && ui.near_proof_verified_stamp == Some(stamp);
        let busy = ui.provider_health_busy == Some(CloudProviderKey::Near);
        let break_active = self.is_any_break_ui_active(cx);
        let traces = if break_active {
            preview_near_traces(self.break_ui_mode(cx))
        } else {
            Vec::new()
        };
        let trace = traces
            .get(ui.near_selected_trace_idx)
            .or_else(|| traces.first());
        let live_turns = if break_active {
            Vec::new()
        } else {
            self.service.list_recent_near_turn_proofs(12)
        };
        let live_turn = live_turns
            .get(ui.near_selected_trace_idx)
            .or_else(|| live_turns.first());
        let mut rows = vec![
            Row::sub(
                "Hardware + Ed25519 Proof Inspector",
                "Runs full Intel TDX + NVIDIA GPU TEE appraisal via bundled cloak-near \
                 (proves enclave server & key, not model weights or host non-retention).",
                Btn::pair(
                    panel.probe_button(
                        "near-verify-proof-btn",
                        Format::pick(
                            busy,
                            "Verifying…",
                            Format::pick(verified, "Re-verify Enclave", "Verify Now"),
                        ),
                        self.provider_readiness(panel, cx) != Readiness::Ready
                            || tor_blocked
                            || ui.provider_health_busy.is_some(),
                        panel.base_url(),
                        cx,
                    ),
                    Btn::v_ghost(
                        "near-toggle-inspector-btn",
                        Format::pick(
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
                cloak_core::ui_settings_spec::SETTING_NEAR_VERIFY_SIGNATURE.element_id,
                cloak_core::ui_settings_spec::SETTING_NEAR_VERIFY_SIGNATURE.title,
                cloak_core::ui_settings_spec::SETTING_NEAR_VERIFY_SIGNATURE
                    .human_copy(ui.near_require_signature, false),
                ui.near_require_signature,
                |st, v| st.near_require_signature = v,
                cx,
            ),
            self.cloud_tor_sw(
                "near-tor-switch",
                "Route NEAR AI over Tor",
                panel.tor_route_sub(ui.near_via_tor),
                ui.near_via_tor,
                |st, v| {
                    st.near_via_tor = v;
                    st.near_proof_verified_stamp = None;
                    st.near_live_stage1_proof = None;
                },
                cx,
            ),
        ];
        if ui.near_proof_inspector_open {
            let mono = |id: String, lbl: &str, val: &str, cx: &App| {
                UiSurface::selectable_mono(id, format!("{lbl}: {val}"), cx)
            };
            let turn_choice = |id: String, label: String, ix: usize, cx: &mut Context<Self>| {
                Btn::v_choice(
                    id,
                    label,
                    ix == ui.near_selected_trace_idx,
                    move |this: &mut Self, cx| {
                        this.update_cloud_ui(cx, |st| st.near_selected_trace_idx = ix)
                    },
                    cx,
                )
            };
            rows.push(
                v_flex()
                    .id("near-proof-inspector-drawer")
                    .px_3()
                    .py_2p5()
                    .gap_1p5()
                    .when(!break_active, |el| {
                        el.when_some(ui.near_live_stage1_proof.as_ref(), |inner, p| {
                            inner
                                .child(div().text_xs().font_medium().child(format!(
                                    "Stage 1 Verified · {} server(s), {} GPU(s){}",
                                    p.model_servers,
                                    p.gpus,
                                    Format::pick(p.hybrid_pqc, " · PQ-TLS", ""),
                                )))
                                .child(mono(
                                    "near-stage1-model-key".into(),
                                    "modelKey",
                                    &p.model_key,
                                    cx,
                                ))
                                .child(mono(
                                    "near-stage1-tls-sha".into(),
                                    "gatewayTlsSha256",
                                    &p.gateway_tls_key_sha256,
                                    cx,
                                ))
                        })
                        .when(!live_turns.is_empty(), |inner| {
                            inner
                                .child(UiSurface::row_wrap().children(
                                    live_turns.iter().enumerate().map(|(ix, (tid, ts, model, _))| {
                                        turn_choice(
                                            format!("near-live-turn-{ix}"),
                                            format!("{tid} · {} · {ts}", Format::end_truncate(model, 24)),
                                            ix,
                                            cx,
                                        )
                                    }),
                                ))
                                .when_some(live_turn, |detail_el, (tid, ts, model, p)| {
                                    let opt_fields = [
                                        ("signer", "signingAddress", p.signing_address.as_deref()),
                                        ("req", "requestHash", p.request_hash.as_deref()),
                                        ("resp", "responseHash", p.response_hash.as_deref()),
                                    ];
                                    detail_el
                                        .child(div().text_xs().font_medium().child(format!(
                                            "{tid} · {} · {ts} · Intel TDX/GPU: Verified ({}s/{}g) · Ed25519: {}",
                                            Format::end_truncate(model, 32),
                                            p.model_servers,
                                            p.gpus,
                                            Format::pick(p.signature_verified, "Verified", "Unverified"),
                                        )))
                                        .child(mono(format!("near-live-tls-{tid}"), "gatewayTlsSha256", &p.gateway_tls_key_sha256, cx))
                                        .child(mono(format!("near-live-key-{tid}"), "modelKey", &p.model_key, cx))
                                        .children(opt_fields.into_iter().filter_map(|(k, lbl, val)| {
                                            val.map(|v| mono(format!("near-live-{k}-{tid}"), lbl, v, cx))
                                        }))
                                })
                        })
                        .when(live_turns.is_empty() && ui.near_live_stage1_proof.is_none(), |inner| {
                            inner.child(UiSurface::quiet(
                                "Click Verify Now or complete a NEAR AI chat turn to inspect live TDX and Ed25519 proofs.",
                                cx,
                            ))
                        })
                        .child(UiSurface::quiet(
                            "Scope: proves hardware enclave server & Ed25519 response key, not model weights or host non-retention.",
                            cx,
                        ))
                        .child(self.render_near_exports(ui, stamp, cx))
                    })
                    .when(break_active && traces.is_empty(), |el| el.child(UiSurface::quiet("No preview traces.", cx)))
                    .when(break_active && !traces.is_empty(), |el| {
                        el.child(UiSurface::row_wrap().children(traces.iter().enumerate().map(|(ix, tr)| {
                            turn_choice(
                                format!("near-trace-{ix}"),
                                format!("{} · {}", tr.id, Format::end_truncate(&tr.model, 28)),
                                ix,
                                cx,
                            )
                        })))
                        .when_some(trace, |inner, tr| {
                            inner
                                .child(div().text_xs().font_medium().child(format!(
                                    "{} · {} · {} ms · Intel TDX/GPU: {} · Ed25519: {}",
                                    tr.id,
                                    tr.stage_label,
                                    tr.latency_ms,
                                    Format::pick(tr.tdx_verified, "Verified", "Unverified"),
                                    Format::pick(tr.ed25519_verified, "Verified", "Pending"),
                                )))
                                .child(mono(format!("near-tls-sha-{}", tr.id), "gatewayTlsSha256", &tr.gateway_tls_sha256, cx))
                                .child(mono(format!("near-wire-sha-{}", tr.id), "wireReceiptSha256", &tr.wire_receipt_sha256, cx))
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
        UiSurface::col()
            .when(tor_blocked, |el| {
                el.child(tor_blocked_banner("NEAR AI", cx))
            })
            .child(PostureBanner::note(
                tone,
                Format::pick(
                    verified,
                    "Two-Stage E2EE v4 · Stage 1 Hardware Enclave Verified",
                    "Two-Stage E2EE v4 · Stage 1 Enclave Appraisal Pending",
                ),
                "Verify Now runs full Intel TDX + NVIDIA GPU TEE appraisal in cloak-near; \
                 Ed25519 response signatures verify per turn (proves enclave server & key, \
                 not model weights or host non-retention).",
                cx,
            ))
            .child(UiSurface::group_rows("near-10x-controls", rows, cx))
    }

    fn preview_provider_metrics(&self, cx: &App) -> bool {
        !matches!(
            self.break_ui_mode(cx),
            BreakUiMode::Normal | BreakUiMode::Empty
        )
    }

    fn save_venice_choice(
        &mut self,
        choice: impl FnOnce(&mut cloak_desktop_service::domains::door_gateway::ModelPreferences),
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        let mut prefs = self.service.model_preferences();
        choice(&mut prefs);
        if self.save_model_preferences(prefs, cx) {
            self.update_cloud_ui(cx, |st| st.status_notice = None);
            self.refresh_all_stores(cx);
        } else {
            self.update_cloud_ui(cx, |st| {
                st.set_notice("Couldn’t save Venice settings.", live)
            });
        }
    }

    fn render_venice_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp) = (panel.ui, panel.stamp);
        let preview = self.preview_provider_metrics(cx);
        let live_venice = ui.venice_live.as_ref().filter(|v| v.stamp == stamp);
        let mut filtered = Vec::new();
        let mut add_rate = |model: &str, tier: &str, rpm: Option<u64>, tpm: Option<u64>| {
            if ui.venice_rate_tier_filter == "All" || tier == ui.venice_rate_tier_filter {
                let rate = match (rpm, tpm) {
                    (Some(r), Some(t)) => format!("{r} RPM · {} TPM", Format::thousands(t)),
                    (Some(r), None) => format!("{r} RPM"),
                    (None, Some(t)) => format!("{} TPM", Format::thousands(t)),
                    (None, None) => "Active".into(),
                };
                filtered.push(Row::kv_sub(model.to_owned(), tier.to_owned(), rate, cx));
            }
        };
        if preview {
            for (m, t, r, tp) in [
                ("venice-uncensored", "Private ZDR", 60, 250_000),
                ("qwen3-235b", "Private ZDR", 40, 200_000),
                ("llama-3.3-70b", "TEE Declared", 60, 300_000),
                ("deepseek-r1-671b", "TEE Declared", 25, 120_000),
            ] {
                add_rate(m, t, Some(r), Some(tp));
            }
        } else if let Some(live) = live_venice {
            for r in &live.rates {
                add_rate(&r.model_id, &r.tier, r.rpm, r.tpm);
            }
        }
        let tiers = ["All", "Private ZDR", "TEE Declared"].map(|t| (t, t));
        let mut rows = vec![
            Row::sub(
                "Pay with",
                "Applies to new Venice requests.",
                SectionTabs::view_choices(
                    "venice-pay",
                    &[(true, "Account · API key"), (false, "Base · USDC")],
                    ui.venice_pays_with_key,
                    |this: &mut Self, key, cx| {
                        let pays = if key {
                            cloak_core::VenicePays::Key
                        } else {
                            cloak_core::VenicePays::Wallet
                        };
                        this.save_venice_choice(|prefs| prefs.venice_pays = Some(pays), cx);
                    },
                    cx,
                ),
                cx,
            ),
            Row::view_switch(
                "Include anonymized models",
                "Upstream providers may retain prompts.",
                (
                    "venice-all-tiers-switch",
                    ui.venice_all_tiers,
                    stamp.offline || !stamp.effective_profile.allows_any_cloud(),
                ),
                |this: &mut Self, v, cx| {
                    this.save_venice_choice(|prefs| prefs.venice_all_tiers = v, cx)
                },
                cx,
            ),
            self.token_tor_switch_row("venice-token-tor-switch", panel, cx),
            Row::sub(
                "Model Rate Limits & Top-Up",
                if filtered.is_empty() && !preview {
                    "Save a Venice API key and run Check Health & Balance to load live RPM/TPM limits.".into()
                } else {
                    format!(
                        "{} shown · filter by tier",
                        Format::plural(filtered.len(), "model", "models")
                    )
                },
                Btn::pair(
                    self.cloud_choices(
                        ("venice-tier", &tiers, ui.venice_rate_tier_filter),
                        |st, t| st.venice_rate_tier_filter = t,
                        cx,
                    ),
                    Btn::v_ghost(
                        "venice-topup-toggle",
                        Format::pick(ui.venice_topup_open, "Hide Top-Up", "Top Up…"),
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
            rows.push(EmptyState::padded_quiet(
                "Top up Base USDC on-chain for x402 or stake VVV -> DIEM at venice.ai/token (requires Terms Gate).",
                cx,
            ));
        }
        let bal = |sample: &str, v: Option<&String>| {
            if preview {
                sample.into()
            } else {
                v.cloned().unwrap_or_else(|| "Not synced".into())
            }
        };
        let base_val = if preview {
            "$42.50".into()
        } else {
            ui.vault_snapshot
                .wallet_addresses
                .get(&WalletKind::Venice)
                .map(|a| Format::middle_truncate(a, 14))
                .unwrap_or_else(|| "No Base wallet".into())
        };
        let (diem, usd) = (
            live_venice.and_then(|l| l.diem_balance.as_ref()),
            live_venice.and_then(|l| l.usd_balance.as_ref()),
        );
        UiSurface::col()
            .child(MetricStrip::tuples(
                [
                    (
                        "Venice DIEM Credits",
                        bal("4.75 DIEM", diem),
                        "Daily allowance · separate from wallet",
                    ),
                    (
                        "Venice USD Credits",
                        bal("$12.50", usd),
                        "Account credit bucket · connect API key",
                    ),
                    (
                        "Base USDC Wallet (x402)",
                        base_val,
                        "Self-custodial on-chain rail",
                    ),
                ],
                cx,
            ))
            .child(UiSurface::group_rows("venice-10x-panel", rows, cx))
    }

    pub(super) fn persist_pearl_profile(
        &self,
        live: CloudPostureStamp,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut PearlConnectionProfile),
    ) -> bool {
        let (dir, seed) = (self.service.data_dir(), self.service.door_route_settings());
        let missing = !has_bounded_file(&pearl_state_path(&dir), "pearl_state.json");
        match mutate_pearl_state(&dir, |state| {
            let p = &mut state.profile;
            if missing {
                p.residency = seed.pearl_residency;
                p.custom_base_url = seed.pearl_custom_base_url;
                p.via_tor = seed.pearl_tor;
            }
            mutate(p);
            Ok((p.residency, p.custom_base_url.clone(), p.via_tor))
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

    fn apply_pearl_setting(
        &self,
        is_same: impl FnOnce(&CloudUiState) -> bool,
        should_persist: impl FnOnce(&CloudUiState) -> bool,
        persist: impl FnOnce(&mut PearlConnectionProfile),
        update: impl FnOnce(&mut CloudUiState),
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live_cloud_stamp(cx) else {
            return;
        };
        let (same, do_persist) = self
            .cloud_state(cx)
            .map_or((false, false), |st| (is_same(st), should_persist(st)));
        if same || (do_persist && !self.persist_pearl_profile(live, cx, persist)) {
            return;
        }
        self.update_cloud_ui(cx, update);
    }

    fn edit_pearl_custom_url(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.live_cloud_stamp(cx).is_none() {
            return;
        }
        let st = self.cloud_state_mut(cx);
        let (existing, initial) = (
            st.pearl_url_input.clone(),
            st.pearl_custom_url_draft.clone(),
        );
        let input = existing.unwrap_or_else(|| {
            let inp = cx.new(|cx| {
                let mut s = InputCap::capped_input(w, cx, "https://pearl.corp.example/v1", 2_048);
                if !initial.is_empty() {
                    s.set_value(initial, w, cx);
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
            g.entry_mut(&self.window_id).pearl_url_input = Some(inp.clone());
            g.add_subscription(&self.window_id, sub);
            inp
        });
        w.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn save_pearl_custom_url_action(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((snap, live)) = self.live_cloud_ctx(cx) else {
            return;
        };
        let norm = match validate_custom_base_url(&pearl_draft_text(&snap, cx)) {
            Ok(n) => n,
            Err(e) => {
                return self.update_cloud_ui(cx, |st| st.pearl_url_error = Some(e.to_string()));
            }
        };
        if !self.persist_pearl_profile(live, cx, |p| {
            p.residency = PearlResidency::EnterpriseCustom;
            p.custom_base_url = Some(norm.clone());
        }) {
            return;
        }
        let st = self.cloud_state_mut(cx);
        st.abort_in_flight_network_ops();
        if let Some(n) = st.save_pearl_custom_url(&norm, live) {
            set_opt_input(&snap.pearl_url_input, n, w, cx);
        }
        cx.notify();
    }

    fn pearl_choice<T: Copy + PartialEq + 'static>(
        &self,
        (title, sub): (&'static str, impl Into<SharedString>),
        (id, items, active): (&'static str, &[(T, &'static str)], T),
        (same, persist_if): (
            impl Fn(&CloudUiState, T) -> bool + 'static,
            impl Fn(&CloudUiState, T) -> bool + 'static,
        ),
        persist: impl Fn(&mut PearlConnectionProfile, T) + 'static,
        update: impl Fn(&mut CloudUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strip = SectionTabs::view_choices(
            id,
            items,
            active,
            move |this: &mut Self, val, cx| {
                this.apply_pearl_setting(
                    |st| same(st, val),
                    |st| persist_if(st, val),
                    |p| persist(p, val),
                    |st| update(st, val),
                    cx,
                );
            },
            cx,
        );
        Row::sub(title, sub, strip, cx)
    }

    fn render_pearl_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp, sess_locked) = (panel.ui, panel.stamp, self.session.read(cx).locked);
        let draft = pearl_draft_text(ui, cx);
        let differs = draft.trim() != ui.pearl_saved_custom_url.as_deref().unwrap_or("");
        let validation = (!draft.trim().is_empty()).then(|| validate_custom_base_url(&draft));
        let tor_blocked = ui.pearl_via_tor && !panel.schema.tor_ready;
        let verified = !tor_blocked
            && ui.pearl_residency_verified_stamp == Some(stamp)
            && ui.pearl_residency_verified_host.is_some();
        let mut res_rows = vec![self.pearl_choice(
            (
                "Residency pinning",
                "Enterprise EU pins strictly to inference-eu.pearlresearch.ai (never falls back to Global).",
            ),
            (
                "pearl-res",
                &[
                    (PearlResidency::Global, "Global"),
                    (PearlResidency::EnterpriseEu, "Enterprise EU"),
                    (PearlResidency::EnterpriseCustom, "Custom HTTPS"),
                ],
                ui.pearl_residency,
            ),
            (
                |st, r| st.pearl_residency == r,
                |st, r| r != PearlResidency::EnterpriseCustom || st.pearl_saved_custom_url.is_some(),
            ),
            |p, r| p.residency = r,
            |st, r| {
                st.abort_in_flight_network_ops();
                st.pearl_residency = r;
                st.pearl_residency_verified_host = None;
                st.pearl_residency_verified_stamp = None;
                st.pearl_url_error = None;
                st.refresh_generation = st.refresh_generation.saturating_add(1);
            },
            cx,
        )];
        if ui.pearl_residency == PearlResidency::EnterpriseCustom {
            res_rows.push(
                self.render_pearl_custom_url_editor(ui, differs, validation, cx)
                    .into_any_element(),
            );
        }
        res_rows.extend([
            self.pearl_choice(
                ("Store prompts honesty posture", ui.pearl_store_prompts.honesty_label()),
                (
                    "pearl-sp",
                    &[
                        (StorePromptsPosture::UnknownUserDeclared, "Unknown"),
                        (StorePromptsPosture::DeclaredOff, "Declared Off"),
                        (StorePromptsPosture::DeclaredOn, "Declared On"),
                    ],
                    ui.pearl_store_prompts,
                ),
                (|st, p| st.pearl_store_prompts == p, |_, _| true),
                |prof, p| prof.store_prompts = p,
                |st, p| st.pearl_store_prompts = p,
                cx,
            ),
            Row::view_switch(
                "Route Pearl over Tor",
                panel.tor_route_sub(ui.pearl_via_tor),
                ("pearl-tor-switch", ui.pearl_via_tor, sess_locked),
                |this, v, cx| {
                    this.apply_pearl_setting(
                        |st| st.pearl_via_tor == v,
                        |_| true,
                        |prof| prof.via_tor = v,
                        |st| {
                            reset_cloud_transport(st);
                            st.pearl_via_tor = v;
                            st.pearl_residency_verified_host = None;
                            st.pearl_residency_verified_stamp = None;
                        },
                        cx,
                    );
                },
                cx,
            ),
            Row::sub(
                "Region check & local privacy preview",
                "Live HTTPS /models check against the pinned host, or preview Privacy Shield with 0 bytes sent.",
                Btn::pair(
                    Btn::view(
                        "pearl-verify-residency-btn",
                        Format::pick(ui.provider_health_busy == Some(CloudProviderKey::Pearl), "Checking…", "Verify Residency"),
                        Btn::Primary,
                        self.provider_readiness(panel, cx) != Readiness::Ready
                            || tor_blocked
                            || ui.provider_health_busy.is_some(),
                        |this, cx| {
                            let Some((snap, _)) = this.live_cloud_ctx(cx) else { return };
                            let edited = snap.pearl_residency == PearlResidency::EnterpriseCustom
                                && pearl_draft_text(&snap, cx).trim() != snap.pearl_saved_custom_url.as_deref().unwrap_or("");
                            let ep = if edited {
                                Err("Save or discard your custom HTTPS URL draft before verifying.".into())
                            } else {
                                snap.pearl_active_endpoint()
                            };
                            match ep {
                                Ok(url) => this.trigger_provider_health_probe(CloudProviderKey::Pearl, url, None, cx),
                                Err(msg) => this.update_cloud_ui(cx, |st| st.pearl_url_error = Some(msg)),
                            }
                        },
                        cx,
                    ),
                    Btn::v_ghost(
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
                    .child(UiSurface::selectable_text(
                        "pearl-egress-preview-text",
                        prev,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        UiSurface::col()
            .when(tor_blocked, |el| el.child(tor_blocked_banner("Pearl", cx)))
            .child(MetricStrip::tuples(
                [(
                    "Residency Verification",
                    Format::pick(verified, "Verified", "Unverified"),
                    ui.pearl_residency_verified_host
                        .clone()
                        .unwrap_or_else(|| ui.pearl_residency.label().into()),
                )],
                cx,
            ))
            .child(UiSurface::group_rows(
                "pearl-10x-residency-group",
                res_rows,
                cx,
            ))
    }

    fn render_pearl_custom_url_editor(
        &self,
        ui: &CloudUiState,
        differs: bool,
        validation: Option<Result<String, cloak_core::pearl::PearlError>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess_locked = self.session.read(cx).locked;
        v_flex()
            .id("pearl-custom-url-editor")
            .px_3()
            .py_2p5()
            .gap_2()
            .child(
                UiSurface::col()
                    .gap_1()
                    .child(UiSurface::heading_xs(
                        "Enterprise Custom HTTPS URL (Draft-Before-Save)",
                    ))
                    .child(UiSurface::selectable_mono(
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
                        .id("pearl-custom-url-input")
                        .aria_label("Pearl server URL")
                        .w_full(),
                )
            })
            .child(
                ActionBar::new("pearl-custom-url-actions")
                    .secondary(Btn::of(
                        "pearl-edit-url-btn",
                        Format::pick(
                            ui.pearl_url_input.is_some(),
                            "Focus Editor",
                            "Edit Custom URL…",
                        ),
                        Btn::Ghost,
                        sess_locked,
                        cx.listener(|this, _, w, cx| this.edit_pearl_custom_url(w, cx)),
                    ))
                    .secondary(Btn::of(
                        "pearl-discard-url-btn",
                        "Discard Draft",
                        Btn::Ghost,
                        !differs || sess_locked,
                        cx.listener(|this, _, w, cx| {
                            if this.live_cloud_stamp(cx).is_none() {
                                return;
                            }
                            let st = this.cloud_state_mut(cx);
                            let (saved, inp) =
                                (st.discard_pearl_custom_url(), st.pearl_url_input.clone());
                            set_opt_input(&inp, saved, w, cx);
                            cx.notify();
                        }),
                    ))
                    .primary(Btn::of(
                        "pearl-save-url-btn",
                        "Save URL",
                        Btn::Primary,
                        !differs || sess_locked,
                        cx.listener(|this, _, w, cx| this.save_pearl_custom_url_action(w, cx)),
                    ))
                    .render(cx),
            )
            .when_some(ui.pearl_url_error.clone(), |el, err| {
                el.child(
                    provider_error_card(8., cx)
                        .py_2()
                        .child(UiSurface::heading_xs("Custom URL rejected"))
                        .child(UiSurface::selectable_text(
                            "pearl-custom-url-error-text",
                            err,
                            cx,
                        )),
                )
            })
            .when(ui.pearl_url_error.is_none(), |el| {
                el.when_some(validation, |inner, res| {
                    inner.child(match res {
                        Ok(ok) => UiSurface::selectable_mono(
                            "pearl-draft-valid-url",
                            format!("Draft valid HTTPS endpoint: {ok}"),
                            cx,
                        ),
                        Err(e) => UiSurface::selectable_text(
                            "pearl-draft-reject-msg",
                            format!("Draft rejected before save: {e}"),
                            cx,
                        ),
                    })
                })
            })
    }

    fn render_malibu_panel(&self, panel: ProviderPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (ui, stamp, preview) = (panel.ui, panel.stamp, self.preview_provider_metrics(cx));
        let route_note = ui
            .malibu_agent_route_note
            .as_ref()
            .and_then(|n| n.current(stamp))
            .unwrap_or(
                "Routes through Cloak Incognito (127.0.0.1:8742) with Privacy Shield active.",
            )
            .to_owned();
        let mut rows = Vec::new();
        let mut add_model = |id: &str, sub: String| {
            let (ix, selected, model) = (rows.len(), ui.malibu_selected_model == id, id.to_owned());
            rows.push(Row::view_action(
                model.clone(),
                sub,
                (
                    format!("malibu-use-{ix}"),
                    Format::pick(selected, "Active", "Use Model"),
                    Btn::Ghost,
                    selected || preview || self.session.read(cx).locked,
                ),
                move |this, cx| {
                    if !preview && this.live_cloud_stamp(cx).is_some() {
                        this.update_cloud_ui(cx, |st| st.malibu_selected_model = model.clone());
                    }
                },
                cx,
            ));
        };
        if preview {
            add_model(
                "glm-5.3-flash-uncensored",
                "HF alias: zai-org/GLM-5.3-Flash-Uncensored · Preview 12/14 hosts · TTFT 148 ms · 84.2 tok/s".into(),
            );
            add_model(
                "qwen3.8-27b-mlx",
                "HF alias: mlx-community/Qwen3.8-27B-4bit · Preview 8/9 hosts · TTFT 212 ms · 61.5 tok/s".into(),
            );
        } else {
            for m in &panel.schema.models {
                add_model(
                    &m.upstream_model_id,
                    format!("{} · Live pool telemetry loads on connect", m.display_name),
                );
            }
        }
        rows.extend([
            Row::selectable(
                "malibu-agent-route-plan",
                "Route Coding Agents via Malibu",
                route_note,
                true,
                Btn::view(
                    "malibu-route-agents-btn",
                    "Prepare Agent Route Plan",
                    Btn::Primary,
                    false,
                    |this, cx| {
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
                    },
                    cx,
                ),
                cx,
            ),
            Row::check(
                "Optional Cloak attribution headers",
                "Off by default. Sends HTTP-Referer and X-Title to api.malibu.tech.",
                ("malibu-attribution-check", "Send headers", ui.malibu_attribution, false),
                cx.listener(|this, checked, _, cx| this.update_cloud_ui(cx, |st| st.malibu_attribution = *checked)),
                cx,
            ),
        ]);
        UiSurface::col()
            .child(PostureBanner::note(
                NoticeTone::Neutral,
                "Cloud Client (3-OS) vs MLX Host (macOS Apple Silicon)",
                "Weight hashes are verified, but compute integrity proofs and relay-blind \
                 encryption are currently unavailable. Serving hosts read plaintext prompts.",
                cx,
            ))
            .child(UiSurface::group_rows("malibu-10x-panel", rows, cx))
    }
}
