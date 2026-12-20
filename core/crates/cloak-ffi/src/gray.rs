//! Modular FFI dispatcher for MegaETH Gray.ai (`gray.*` ops).

use std::path::{Path, PathBuf};

use cloak_core::app_platform::{
    EgressTransport, OwnerOnlyJournal, evaluate_egress_policy_with_proxy, gray_mcp_tool_definitions,
};
use cloak_core::gray::{
    GRAY_DEFAULT_MODEL, GrayDisclosureFacts, GrayEndpointValidationInput, GrayProviderAuthHeader,
    GrayProviderProtocol, GrayRoutePlanInput, GrayRoutingHeaderConfig, GrayRoutingMode,
    build_gray_agent_route_plan, contains_gray_secret, fetch_gray_catalog_snapshot,
    fetch_gray_key_status, find_routes_for_ref, is_valid_gray_ref_hex,
    load_cached_gray_catalog_snapshot, max_supplier_microusd_per_million,
    probe_gray_provider_endpoint, save_cached_gray_catalog_snapshot,
    validate_gray_provider_endpoint,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::DEFAULT_DOOR_PORT;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{FfiError, FfiResult, val};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct GrayStoredConfig {
    pub routing_mode: GrayRoutingMode,
    pub trusted_hosts: bool,
    pub exclude_relay_changes: bool,
    pub via_tor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_model: Option<String>,
}

impl Default for GrayStoredConfig {
    fn default() -> Self {
        Self {
            routing_mode: GrayRoutingMode::Standard,
            trusted_hosts: true,
            exclude_relay_changes: false,
            via_tor: false,
            pin_ref: None,
            selected_model: None,
        }
    }
}

impl GrayStoredConfig {
    fn routing_header(&self) -> GrayRoutingHeaderConfig {
        let only_refs = self
            .pin_ref
            .as_deref()
            .filter(|s| is_valid_gray_ref_hex(s))
            .map(|s| vec![s.to_ascii_lowercase()])
            .unwrap_or_default();
        GrayRoutingHeaderConfig {
            mode: self.routing_mode,
            trusted_hosts: self.trusted_hosts,
            exclude_relay_changes: self.exclude_relay_changes,
            allow_fallbacks: only_refs.is_empty(),
            session_affinity: true,
            only_refs,
            max_input_microusd_per_million: None,
            max_output_microusd_per_million: None,
        }
    }
}

fn config_journal(data_dir: &Path) -> OwnerOnlyJournal<GrayStoredConfig> {
    OwnerOnlyJournal::new(data_dir.join("gray").join("config.json"))
}

/// Strictly side-effect-free load of persisted Gray routing/Tor settings.
fn load_config(data_dir: &Path) -> GrayStoredConfig {
    config_journal(data_dir)
        .load_read_only()
        .unwrap_or_default()
}

fn normalize_pin_ref(raw: &str) -> Result<Option<String>, FfiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if contains_gray_secret(trimmed) {
        return Err(FfiError::new(
            "disclosure_guard_blocked",
            "Gray credentials cannot be stored in route pinRef.",
        ));
    }
    if !is_valid_gray_ref_hex(trimmed) {
        return Err(FfiError::invalid(
            "pinRef must be exactly 64 hex characters.",
        ));
    }
    Ok(Some(trimmed.to_ascii_lowercase()))
}

fn guard_no_secret(field: &str, text: &str) -> Result<(), FfiError> {
    if contains_gray_secret(text) {
        return Err(FfiError::new(
            "disclosure_guard_blocked",
            format!("Gray / Bedrock credentials are blocked in {field}."),
        ));
    }
    Ok(())
}

fn readiness_json(
    profile: SecurityProfile,
    offline: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
    tor_running: bool,
    has_api_key: bool,
) -> Value {
    let transport = if profile == SecurityProfile::PrivateCloud && via_tor {
        EgressTransport::HttpsTorCapable
    } else {
        EgressTransport::DirectPrivateCloudOnly
    };
    let egress = if tor_socks_proxy.is_some() {
        evaluate_egress_policy_with_proxy(profile, offline, via_tor, tor_socks_proxy, transport)
    } else {
        cloak_core::app_platform::evaluate_egress_policy(
            profile,
            offline,
            via_tor,
            tor_running,
            transport,
        )
    };
    let allowed = profile == SecurityProfile::PrivateCloud && !offline && egress.allowed;
    let reason = if offline {
        Some("Offline Session is active — Gray.ai network calls are paused.".to_string())
    } else if profile != SecurityProfile::PrivateCloud {
        Some(
            "MegaETH Gray.ai requires Cloud allowed (disabled under Local only / Anon only)."
                .into(),
        )
    } else if !egress.allowed {
        egress.reason.clone()
    } else {
        None
    };
    json!({
        "allowedByPosture": allowed,
        "reason": reason,
        "securityProfile": profile.as_str(),
        "offlineSessionEnforced": offline,
        "viaTor": via_tor,
        "torRunning": tor_running,
        "hasApiKey": has_api_key,
        "egress": egress,
    })
}

fn parse_validation_input(
    params: Value,
) -> Result<
    (
        GrayEndpointValidationInput,
        Option<Zeroizing<String>>,
        Value,
    ),
    FfiError,
> {
    let base_url = params
        .get("baseUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let custom_model_path = params
        .get("customModelPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bedrock_profile_arn = params
        .get("bedrockProfileArn")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    guard_no_secret("baseUrl", &base_url)?;
    if let Some(ref p) = custom_model_path {
        guard_no_secret("customModelPath", p)?;
    }
    if let Some(ref a) = bedrock_profile_arn {
        guard_no_secret("bedrockProfileArn", a)?;
    }
    let protocol = params
        .get("protocol")
        .and_then(Value::as_str)
        .map(GrayProviderProtocol::parse)
        .unwrap_or_default();
    let auth_header = params
        .get("authHeader")
        .and_then(Value::as_str)
        .map(GrayProviderAuthHeader::parse)
        .unwrap_or_default();
    let api_key = params
        .get("apiKey")
        .and_then(Value::as_str)
        .map(|s| Zeroizing::new(s.to_string()));
    let (key_byte_len, key_has_control_chars, key_starts_with_bedrock_short_term) =
        if let Some(ref k) = api_key {
            let trimmed = k.trim();
            if trimmed.is_empty() {
                (None, false, false)
            } else {
                (
                    Some(trimmed.len()),
                    trimmed.chars().any(char::is_control),
                    trimmed.starts_with("bedrock-api-key-"),
                )
            }
        } else {
            (
                params
                    .get("keyByteLen")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                params
                    .get("keyHasControlChars")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                params
                    .get("keyStartsWithBedrockShortTerm")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
        };
    let input = GrayEndpointValidationInput {
        base_url,
        protocol,
        auth_header,
        custom_model_path,
        bedrock_profile_arn,
        key_byte_len,
        key_has_control_chars,
        key_starts_with_bedrock_short_term,
    };
    Ok((input, api_key, params))
}

pub(crate) fn dispatch(
    op: &str,
    params: Value,
    clamp_policy: fn(SecurityProfile, bool) -> (SecurityProfile, bool),
    rt: &tokio::runtime::Runtime,
) -> FfiResult {
    match op {
        "gray.status" | "gray.load_state" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] has_api_key: bool,
                #[serde(default)] tor_running: bool,
                #[serde(default)] tor_socks_proxy: Option<String>,
                #[serde(default)] door_port: Option<u16>,
                #[serde(default)] privacy_shield_enabled: Option<bool>,
                #[serde(default)] model_id: Option<String>
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let config = load_config(&p.data_dir);
            let catalog = load_cached_gray_catalog_snapshot(&p.data_dir);
            let model = p
                .model_id
                .as_deref()
                .or(config.selected_model.as_deref())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(GRAY_DEFAULT_MODEL);
            let has_proxy = p
                .tor_socks_proxy
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            let tor_up = p.tor_running || has_proxy;
            let route_plan = build_gray_agent_route_plan(GrayRoutePlanInput {
                door_port: p.door_port.unwrap_or(DEFAULT_DOOR_PORT),
                model_id: Some(model),
                routing: config.routing_header(),
                profile,
                offline_session_enforced: offline,
                via_tor: config.via_tor,
                tor_running: tor_up,
                privacy_shield_enabled: p.privacy_shield_enabled,
                api_key_configured: p.has_api_key,
                harness_filter: None,
            });
            let readiness = readiness_json(
                profile,
                offline,
                config.via_tor,
                p.tor_socks_proxy.as_deref(),
                tor_up,
                p.has_api_key,
            );
            let tools = gray_mcp_tool_definitions();
            val(json!({
                "config": config,
                "catalog": catalog,
                "disclosures": GrayDisclosureFacts::default(),
                "defaultModel": GRAY_DEFAULT_MODEL,
                "routePlan": route_plan,
                "readiness": readiness,
                "mcpToolCount": tools.len(),
                "mcpTools": tools,
            }))
        }
        "gray.save_config" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                #[serde(default)] routing_mode: Option<String>,
                #[serde(default)] trusted_hosts: Option<bool>,
                #[serde(default)] exclude_relay_changes: Option<bool>,
                #[serde(default)] via_tor: Option<bool>,
                #[serde(default)] pin_ref: Option<String>,
                #[serde(default)] selected_model: Option<String>
            );
            let next_pin = match p.pin_ref.as_deref() {
                Some(raw) => Some(normalize_pin_ref(raw)?),
                None => None,
            };
            if let Some(ref m) = p.selected_model {
                guard_no_secret("selectedModel", m)?;
            }
            let (updated, _) = config_journal(&p.data_dir).mutate_typed(
                |cfg| {
                    if let Some(ref mode) = p.routing_mode {
                        cfg.routing_mode = GrayRoutingMode::parse(mode);
                    }
                    if let Some(v) = p.trusted_hosts {
                        cfg.trusted_hosts = v;
                    }
                    if let Some(v) = p.exclude_relay_changes {
                        cfg.exclude_relay_changes = v;
                    }
                    if let Some(v) = p.via_tor {
                        cfg.via_tor = v;
                    }
                    if let Some(pin) = next_pin.clone() {
                        cfg.pin_ref = pin;
                    }
                    if let Some(ref m) = p.selected_model {
                        let t = m.trim();
                        cfg.selected_model = (!t.is_empty()).then(|| t.to_string());
                    }
                    Ok((true, ()))
                },
                |e| FfiError::new("symlink_refused", e.to_string()),
                |e| FfiError::failed("storage", e),
            )?;
            val(updated)
        }
        "gray.check_balance" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                api_key: String,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>
            );
            let key = Zeroizing::new(p.api_key);
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let persisted = load_config(&p.data_dir);
            let via_tor = p.via_tor || persisted.via_tor;
            let status = rt
                .block_on(fetch_gray_key_status(
                    key.as_str(),
                    profile,
                    offline,
                    via_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new("gray_key_error", e))?;
            val(status)
        }
        "gray.refresh_catalog" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let persisted = load_config(&p.data_dir);
            let via_tor = p.via_tor || persisted.via_tor;
            let snap = rt
                .block_on(fetch_gray_catalog_snapshot(
                    profile,
                    offline,
                    via_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new("gray_catalog_error", e))?;
            if let Err(err) = save_cached_gray_catalog_snapshot(&p.data_dir, &snap) {
                return Err(FfiError::new("gray_cache_error", err));
            }
            val(snap)
        }
        "gray.validate_v29" => {
            let (input, _key, _) = parse_validation_input(params)?;
            val(validate_gray_provider_endpoint(&input))
        }
        "gray.probe_endpoint" => {
            let (input, api_key, raw) = parse_validation_input(params)?;
            let p = ffi_params!(raw;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let persisted = load_config(&p.data_dir);
            let via_tor = p.via_tor || persisted.via_tor;
            let key_str = api_key.as_deref().map(String::as_str).unwrap_or("");
            let res = rt
                .block_on(probe_gray_provider_endpoint(
                    &input,
                    key_str,
                    profile,
                    offline,
                    via_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new("gray_probe_error", e))?;
            val(res)
        }
        "gray.find_routes" => {
            let p = ffi_params!(params; data_dir: PathBuf, ref_hex: String);
            guard_no_secret("refHex", &p.ref_hex)?;
            let Some(snap) = load_cached_gray_catalog_snapshot(&p.data_dir) else {
                return val(json!({ "cached": false, "routes": [] }));
            };
            let routes = find_routes_for_ref(&snap, &p.ref_hex)
                .map_err(|e| FfiError::new("invalid_gray_ref", e))?;
            val(json!({ "cached": true, "fetchedAt": snap.fetched_at, "routes": routes }))
        }
        "gray.mcp_readiness" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] has_api_key: bool,
                #[serde(default)] tor_running: bool,
                #[serde(default)] tor_socks_proxy: Option<String>
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let config = load_config(&p.data_dir);
            let has_proxy = p
                .tor_socks_proxy
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            let tor_up = p.tor_running || has_proxy;
            val(json!({
                "domainId": "gray",
                "remoteSafe": false,
                "postureSupport": "privateCloudOnly",
                "readiness": readiness_json(
                    profile,
                    offline,
                    config.via_tor,
                    p.tor_socks_proxy.as_deref(),
                    tor_up,
                    p.has_api_key,
                ),
                "tools": gray_mcp_tool_definitions(),
            }))
        }
        "gray.max_supplier_price" => {
            let p = ffi_params!(params; buyer_microusd_per_million: u64);
            val(json!({
                "buyerMicrousdPerMillion": p.buyer_microusd_per_million,
                "maxSupplierMicrousdPerMillion": max_supplier_microusd_per_million(p.buyer_microusd_per_million),
            }))
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported gray op: {op}"),
        )),
    }
}
