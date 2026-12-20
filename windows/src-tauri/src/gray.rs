//! Tauri v2 IPC bridge for MegaETH Gray.ai (Cloud & Work) on Windows and Linux.
//!
//! Enforces main-window origin checks, fresh live SecurityProfile / OfflineSession posture,
//! decoupled `gray_via_tor` routing (never downgraded via IPC), and zero secret logging.

use std::sync::Arc;

use cloak_core::app_platform::{
    EgressTransport, evaluate_egress_policy_with_proxy, gray_mcp_tool_definitions,
};
use cloak_core::{
    DoorRoute, GRAY_DEFAULT_MODEL, GrayDisclosureFacts, GrayEndpointValidationInput,
    GrayProviderAuthHeader, GrayProviderProtocol, GrayRoutePlanInput, GrayRoutingHeaderConfig,
    GrayRoutingMode, SecurityProfile, build_gray_agent_route_plan, contains_gray_secret,
    fetch_gray_catalog_snapshot, fetch_gray_key_status, find_routes_for_ref, is_valid_gray_ref_hex,
    load_cached_gray_catalog_snapshot, probe_gray_provider_endpoint,
    save_cached_gray_catalog_snapshot, validate_gray_provider_endpoint,
};
use serde_json::{Value, json};
use tauri::{AppHandle, State, WebviewWindow};
use zeroize::Zeroizing;

use crate::{AppError, CloakRuntime, lock_state};

const TOR_DOWNGRADE_REFUSAL: &str =
    "Gray.ai Tor routing is enabled; refusing to downgrade to direct HTTPS.";

fn is_tor_running(rt: &CloakRuntime) -> bool {
    rt.tor_manager.socks_addr().is_some() || rt.tor_manager.status().unix_socks_path.is_some()
}

fn tor_socks_proxy_url(rt: &CloakRuntime) -> Option<String> {
    rt.tor_manager
        .socks_addr()
        .map(|addr| format!("socks5h://{addr}"))
        .or_else(|| rt.tor_manager.status().unix_socks_path)
}

fn has_gray_key(rt: &CloakRuntime) -> bool {
    lock_state(&rt.credentials)
        .ok()
        .and_then(|c| c.provider_api_key("gray").map(|s| !s.trim().is_empty()))
        .unwrap_or(false)
}

fn read_gray_key(rt: &CloakRuntime) -> Result<Zeroizing<String>, AppError> {
    let creds = lock_state(&rt.credentials)?;
    if creds.is_locked() {
        return Err(AppError::SecurityProfileBlocked(
            "Saved credentials are locked. Unlock Cloak first.".into(),
        ));
    }
    let key = creds
        .provider_api_key("gray")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Zeroizing::new(s.to_string()))
        .ok_or_else(|| AppError::InvalidInput("Save your Gray.ai API key first.".into()))?;
    Ok(key)
}

fn guard_no_secret(field: &str, text: &str) -> Result<(), AppError> {
    if contains_gray_secret(text) {
        return Err(AppError::InvalidInput(format!(
            "Gray / Bedrock credentials are blocked in {field}."
        )));
    }
    Ok(())
}

fn routing_header_from_cfg(cfg: &cloak_core::CloakConfig) -> GrayRoutingHeaderConfig {
    let only_refs = cfg
        .gray_pin_ref
        .as_deref()
        .filter(|s| is_valid_gray_ref_hex(s))
        .map(|s| vec![s.to_ascii_lowercase()])
        .unwrap_or_default();
    GrayRoutingHeaderConfig {
        mode: cfg.gray_routing_mode,
        trusted_hosts: cfg.gray_trusted_hosts,
        exclude_relay_changes: cfg.gray_exclude_relay_changes,
        allow_fallbacks: only_refs.is_empty(),
        session_affinity: true,
        only_refs,
        max_input_microusd_per_million: None,
        max_output_microusd_per_million: None,
    }
}

fn parse_validation(
    p: &Value,
) -> Result<(GrayEndpointValidationInput, Option<Zeroizing<String>>), AppError> {
    let base_url = p
        .get("baseUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let custom_model_path = p
        .get("customModelPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bedrock_profile_arn = p
        .get("bedrockProfileArn")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    guard_no_secret("baseUrl", &base_url)?;
    if let Some(ref c) = custom_model_path {
        guard_no_secret("customModelPath", c)?;
    }
    if let Some(ref a) = bedrock_profile_arn {
        guard_no_secret("bedrockProfileArn", a)?;
    }
    let protocol = p
        .get("protocol")
        .and_then(Value::as_str)
        .map(GrayProviderProtocol::parse)
        .unwrap_or_default();
    let auth_header = p
        .get("authHeader")
        .and_then(Value::as_str)
        .map(GrayProviderAuthHeader::parse)
        .unwrap_or_default();
    let api_key = p
        .get("apiKey")
        .and_then(Value::as_str)
        .map(|s| Zeroizing::new(s.to_string()));
    let (key_byte_len, key_has_control_chars, key_starts_with_bedrock_short_term) =
        if let Some(ref k) = api_key {
            let t = k.trim();
            if t.is_empty() {
                (None, false, false)
            } else {
                (
                    Some(t.len()),
                    t.chars().any(char::is_control),
                    t.starts_with("bedrock-api-key-"),
                )
            }
        } else {
            (
                p.get("keyByteLen")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                p.get("keyHasControlChars")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                p.get("keyStartsWithBedrockShortTerm")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
        };
    Ok((
        GrayEndpointValidationInput {
            base_url,
            protocol,
            auth_header,
            custom_model_path,
            bedrock_profile_arn,
            key_byte_len,
            key_has_control_chars,
            key_starts_with_bedrock_short_term,
        },
        api_key,
    ))
}

fn status_payload(rt: &CloakRuntime, model_override: Option<&str>) -> Value {
    let cfg = rt.door_state.config();
    let profile = cfg.effective_security_profile();
    let offline = cfg.offline_session_enforced;
    let proxy = tor_socks_proxy_url(rt);
    let tor_up = is_tor_running(rt);
    let has_key = has_gray_key(rt);
    let catalog = load_cached_gray_catalog_snapshot(&rt.data_dir);
    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cfg.chat_models
                .get(&DoorRoute::Gray)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or(GRAY_DEFAULT_MODEL);
    let fw = &cfg.firewall_snapshot;
    let shield_on = fw.block_secrets || fw.mask_entities;
    let route_plan = build_gray_agent_route_plan(GrayRoutePlanInput {
        door_port: rt.door_port(),
        model_id: Some(model),
        routing: routing_header_from_cfg(&cfg),
        profile,
        offline_session_enforced: offline,
        via_tor: cfg.gray_via_tor,
        tor_running: tor_up,
        privacy_shield_enabled: Some(shield_on),
        api_key_configured: has_key,
        harness_filter: None,
    });
    let transport = if profile == SecurityProfile::PrivateCloud && cfg.gray_via_tor {
        EgressTransport::HttpsTorCapable
    } else {
        EgressTransport::DirectPrivateCloudOnly
    };
    let egress = evaluate_egress_policy_with_proxy(
        profile,
        offline,
        cfg.gray_via_tor,
        proxy.as_deref(),
        transport,
    );
    let allowed = profile == SecurityProfile::PrivateCloud
        && !offline
        && cfg.security_profile().allows_route(DoorRoute::Gray)
        && egress.allowed;
    let tools = gray_mcp_tool_definitions();
    json!({
        "config": {
            "routingMode": cfg.gray_routing_mode.as_str(),
            "trustedHosts": cfg.gray_trusted_hosts,
            "excludeRelayChanges": cfg.gray_exclude_relay_changes,
            "viaTor": cfg.gray_via_tor,
            "pinRef": cfg.gray_pin_ref,
            "selectedModel": model,
        },
        "catalog": catalog,
        "disclosures": GrayDisclosureFacts::default(),
        "defaultModel": GRAY_DEFAULT_MODEL,
        "routePlan": route_plan,
        "readiness": {
            "allowedByPosture": allowed,
            "reason": egress.reason,
            "securityProfile": profile.as_str(),
            "offlineSessionEnforced": offline,
            "viaTor": cfg.gray_via_tor,
            "torRunning": tor_up,
            "hasApiKey": has_key,
        },
        "hasApiKey": has_key,
        "doorPort": rt.door_port(),
        "mcpToolCount": tools.len(),
    })
}

#[tauri::command]
pub async fn gray_action(
    _app: AppHandle,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
    action: String,
    params: Option<Value>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::SecurityProfileBlocked(
            "Gray.ai controls are restricted to the main Cloak window.".into(),
        ));
    }
    let p = params.unwrap_or_else(|| json!({}));
    match action.as_str() {
        "status" | "load_state" => {
            let model = p.get("modelId").and_then(Value::as_str).map(str::to_string);
            let rt = Arc::clone(&runtime);
            tokio::task::spawn_blocking(move || status_payload(&rt, model.as_deref()))
                .await
                .map_err(|e| AppError::Runtime(e.to_string()))
        }
        "save_config" => {
            let mode = p
                .get("routingMode")
                .and_then(Value::as_str)
                .map(GrayRoutingMode::parse);
            let trusted = p.get("trustedHosts").and_then(Value::as_bool);
            let exclude = p.get("excludeRelayChanges").and_then(Value::as_bool);
            let via_tor = p.get("viaTor").and_then(Value::as_bool);
            let pin_update = match p.get("pinRef") {
                Some(Value::Null) => Some(None),
                Some(Value::String(raw)) => {
                    let t = raw.trim();
                    if t.is_empty() {
                        Some(None)
                    } else {
                        guard_no_secret("pinRef", t)?;
                        if !is_valid_gray_ref_hex(t) {
                            return Err(AppError::InvalidInput(
                                "pinRef must be empty or exactly 64 hex characters.".into(),
                            ));
                        }
                        Some(Some(t.to_ascii_lowercase()))
                    }
                }
                None => None,
                Some(_) => {
                    return Err(AppError::InvalidInput(
                        "pinRef must be a 64-character hex string or empty.".into(),
                    ));
                }
            };
            let selected_model = match p.get("selectedModel").and_then(Value::as_str) {
                Some(raw) => {
                    let t = raw.trim();
                    guard_no_secret("selectedModel", t)?;
                    Some(t.to_string())
                }
                None => None,
            };
            let updated = runtime.door_state.update_config(|cfg| {
                if let Some(m) = mode {
                    cfg.gray_routing_mode = m;
                }
                if let Some(v) = trusted {
                    cfg.gray_trusted_hosts = v;
                }
                if let Some(v) = exclude {
                    cfg.gray_exclude_relay_changes = v;
                }
                if let Some(v) = via_tor {
                    cfg.gray_via_tor = v;
                }
                if let Some(ref pin) = pin_update {
                    cfg.gray_pin_ref = pin.clone();
                }
                if let Some(ref m) = selected_model {
                    if m.is_empty() {
                        cfg.chat_models.remove(&DoorRoute::Gray);
                    } else {
                        cfg.chat_models.insert(DoorRoute::Gray, m.clone());
                    }
                }
            });
            runtime.save_config_and_sync(&updated)?;
            let rt = Arc::clone(&runtime);
            tokio::task::spawn_blocking(move || status_payload(&rt, None))
                .await
                .map_err(|e| AppError::Runtime(e.to_string()))
        }
        "check_balance" => {
            let cfg = runtime.door_state.config();
            let profile = cfg.effective_security_profile();
            let offline = cfg.offline_session_enforced;
            let via_tor =
                crate::platform_io::resolve_via_tor(cfg.gray_via_tor, &p, TOR_DOWNGRADE_REFUSAL)?;
            let proxy = tor_socks_proxy_url(&runtime);
            let key = read_gray_key(&runtime)?;
            let status =
                fetch_gray_key_status(key.as_str(), profile, offline, via_tor, proxy.as_deref())
                    .await
                    .map_err(AppError::Runtime)?;
            serde_json::to_value(status).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "refresh_catalog" => {
            let cfg = runtime.door_state.config();
            let profile = cfg.effective_security_profile();
            let offline = cfg.offline_session_enforced;
            let via_tor =
                crate::platform_io::resolve_via_tor(cfg.gray_via_tor, &p, TOR_DOWNGRADE_REFUSAL)?;
            let proxy = tor_socks_proxy_url(&runtime);
            let snap = fetch_gray_catalog_snapshot(profile, offline, via_tor, proxy.as_deref())
                .await
                .map_err(AppError::Runtime)?;
            let data_dir = runtime.data_dir.clone();
            let snap_clone = snap.clone();
            tokio::task::spawn_blocking(move || {
                save_cached_gray_catalog_snapshot(&data_dir, &snap_clone)
            })
            .await
            .map_err(|e| AppError::Runtime(e.to_string()))?
            .map_err(AppError::Storage)?;
            serde_json::to_value(snap).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "validate_v29" => {
            let (input, _) = parse_validation(&p)?;
            let report = validate_gray_provider_endpoint(&input);
            serde_json::to_value(report).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "probe_endpoint" => {
            let (input, api_key) = parse_validation(&p)?;
            let cfg = runtime.door_state.config();
            let profile = cfg.effective_security_profile();
            let offline = cfg.offline_session_enforced;
            let via_tor =
                crate::platform_io::resolve_via_tor(cfg.gray_via_tor, &p, TOR_DOWNGRADE_REFUSAL)?;
            let proxy = tor_socks_proxy_url(&runtime);
            let key_str = api_key.as_deref().map(String::as_str).unwrap_or("");
            let res = probe_gray_provider_endpoint(
                &input,
                key_str,
                profile,
                offline,
                via_tor,
                proxy.as_deref(),
            )
            .await
            .map_err(AppError::Runtime)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "find_routes" => {
            let ref_hex = p
                .get("refHex")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            guard_no_secret("refHex", &ref_hex)?;
            let data_dir = runtime.data_dir.clone();
            tokio::task::spawn_blocking(move || -> Result<Value, AppError> {
                let Some(snap) = load_cached_gray_catalog_snapshot(&data_dir) else {
                    return Ok(json!({ "cached": false, "routes": [] }));
                };
                let routes =
                    find_routes_for_ref(&snap, &ref_hex).map_err(AppError::InvalidInput)?;
                Ok(json!({ "cached": true, "fetchedAt": snap.fetched_at, "routes": routes }))
            })
            .await
            .map_err(|e| AppError::Runtime(e.to_string()))?
        }
        "mcp_readiness" => {
            let rt = Arc::clone(&runtime);
            let payload = tokio::task::spawn_blocking(move || status_payload(&rt, None))
                .await
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({
                "domainId": "gray",
                "remoteSafe": false,
                "postureSupport": "privateCloudOnly",
                "readiness": payload["readiness"],
                "tools": gray_mcp_tool_definitions(),
            }))
        }
        other => Err(AppError::InvalidInput(format!(
            "Unknown Gray.ai action '{other}'."
        ))),
    }
}
