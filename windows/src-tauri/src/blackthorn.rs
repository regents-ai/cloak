//! Tauri v2 IPC bridge for Arcium Blackthorn (`Cloud AI -> Blackthorn`) on Windows and Linux.
//!
//! Enforces main-window origin checks, fresh live SecurityProfile / OfflineSession posture,
//! Tor SOCKS (including Linux Unix-socket Tor), bounded remote attestation verification,
//! and durable spend accounting separate from clearable receipt history.

use std::sync::Arc;

use chrono::Utc;
use cloak_core::{
    BlackthornConnectionMode, BlackthornMcpDispatchContext, DoorRoute,
    apply_blackthorn_connection_mode, blackthorn_active_spend_summary,
    clear_blackthorn_receipts_preserving_spend, evaluate_blackthorn_readiness,
    fetch_and_verify_blackthorn_attestation, known_blackthorn_models, load_blackthorn_state,
    mutate_blackthorn_state, probe_blackthorn_bridge, probe_blackthorn_direct_cvm,
    record_blackthorn_cvm_probe, validate_blackthorn_port,
};
use serde_json::{Value, json};
use tauri::{AppHandle, State, WebviewWindow};

use crate::{AppError, CloakRuntime, lock_state};

fn is_tor_running(rt: &CloakRuntime) -> bool {
    rt.tor_manager.socks_addr().is_some() || rt.tor_manager.status().unix_socks_path.is_some()
}

fn tor_socks_proxy_url(rt: &CloakRuntime) -> Option<String> {
    rt.tor_manager
        .socks_addr()
        .map(|addr| format!("socks5h://{addr}"))
        .or_else(|| rt.tor_manager.status().unix_socks_path)
}

fn has_blackthorn_key(rt: &CloakRuntime) -> bool {
    lock_state(&rt.credentials)
        .ok()
        .and_then(|c| {
            c.provider_api_key("blackthorn")
                .map(|s| !s.trim().is_empty())
        })
        .unwrap_or(false)
}

const TOR_DOWNGRADE_REFUSAL: &str =
    "Blackthorn Tor routing is enabled; refusing to downgrade to direct HTTPS.";

fn parse_optional_port(p: &Value) -> Result<Option<u16>, AppError> {
    let Some(raw) = p.get("bridgePort") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let val = raw
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| {
            AppError::InvalidInput("Bridge port must be an integer between 1024 and 65535.".into())
        })?;
    validate_blackthorn_port(val)
        .map(Some)
        .map_err(|e| AppError::InvalidInput(e.to_string()))
}

fn parse_optional_u64_field(p: &Value, key: &str, label: &str) -> Result<Option<u64>, AppError> {
    let Some(raw) = p.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_u64().map(Some).ok_or_else(|| {
        AppError::InvalidInput(format!(
            "{label} must be a non-negative whole number of micro-USD."
        ))
    })
}

fn resolve_blackthorn_via_tor(
    cfg_tor: bool,
    persisted_tor: bool,
    p: &Value,
) -> Result<bool, AppError> {
    crate::platform_io::resolve_via_tor(cfg_tor || persisted_tor, p, TOR_DOWNGRADE_REFUSAL)
}

#[tauri::command]
pub async fn blackthorn_action(
    app: AppHandle,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
    action: String,
    params: Option<Value>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::SecurityProfileBlocked(
            "Blackthorn controls are restricted to the main Cloak window.".into(),
        ));
    }
    let p = params.unwrap_or_else(|| json!({}));
    let cfg = runtime.door_state.config();
    let profile = cfg.effective_security_profile();
    let offline = cfg.offline_session_enforced;

    match action.as_str() {
        "status" => {
            let runtime = Arc::clone(&*runtime);
            tokio::task::spawn_blocking(move || {
                let has_key = has_blackthorn_key(&runtime);
                let state = load_blackthorn_state(&runtime.data_dir);
                let now = Utc::now();
                let spend = blackthorn_active_spend_summary(&state, now);
                let ctx = BlackthornMcpDispatchContext {
                    data_dir: &runtime.data_dir,
                    security_profile: profile,
                    has_api_key: has_key,
                    is_remote_lease: false,
                    offline_session_enforced: offline,
                    tor_running: is_tor_running(&runtime),
                };
                let readiness = evaluate_blackthorn_readiness(&ctx, &state, now);
                json!({
                    "state": state,
                    "spend": spend,
                    "cli": cloak_core::detect_blackthorn_cli_in(Some(&runtime.data_dir)),
                    "bridge": cloak_core::blackthorn_bridge_status(&runtime.data_dir, state.config.bridge_port),
                    "nativeCliSupported": cloak_core::blackthorn_cli_platform_asset().is_some(),
                    "knownModels": known_blackthorn_models(),
                    "readiness": readiness,
                    "hasApiKey": has_key,
                    "doorPort": runtime.door_port(),
                })
            })
            .await
            .map_err(AppError::from)
        }
        "save_config" => {
            let mode_opt = match p.get("connectionMode").and_then(Value::as_str) {
                Some(raw) => Some(BlackthornConnectionMode::parse(raw).ok_or_else(|| {
                    AppError::InvalidInput("Unknown Blackthorn connectionMode.".into())
                })?),
                None => None,
            };
            let port_opt = parse_optional_port(&p)?;
            let model_opt = p
                .get("selectedModelId")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let via_tor_opt = p.get("viaTorAttestation").and_then(Value::as_bool);
            let req_att_opt = p.get("requireVerifiedAttestation").and_then(Value::as_bool);
            let daily_cap_opt =
                parse_optional_u64_field(&p, "dailySpendCapMicroUsd", "Daily local spend cap")?;
            let per_req_cap_opt =
                parse_optional_u64_field(&p, "perRequestCapMicroUsd", "Per-request spend cap")?;

            let mut stop_bridge = false;
            let next = mutate_blackthorn_state(&runtime.data_dir, |st| {
                if let Some(mode) = mode_opt {
                    stop_bridge |= apply_blackthorn_connection_mode(st, mode, model_opt.is_some());
                }
                if let Some(port) = port_opt.filter(|&port| port != st.config.bridge_port) {
                    stop_bridge = true;
                    st.config.bridge_port = port;
                    st.last_bridge_models.clear();
                    st.last_bridge_checked_at = None;
                }
                if let Some(ref mid) = model_opt {
                    st.config.selected_model_id = mid.clone();
                }
                if let Some(vt) = via_tor_opt {
                    st.config.via_tor_attestation = vt;
                }
                if let Some(ra) = req_att_opt {
                    st.config.require_verified_attestation = ra;
                }
                if let Some(dc) = daily_cap_opt {
                    st.config.daily_spend_cap_micro_usd = dc;
                }
                if let Some(pr) = per_req_cap_opt {
                    st.config.per_request_cap_micro_usd = pr;
                }
                Ok(())
            })
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            if stop_bridge {
                cloak_core::stop_managed_blackthorn_bridge();
            }

            let _ = crate::update_cfg_and_emit(&app, &runtime, |c| {
                c.blackthorn_connection_mode = next.config.connection_mode;
                c.blackthorn_port = next.config.bridge_port;
                c.blackthorn_tor = next.config.via_tor_attestation;
                c.blackthorn_require_attestation = next.config.require_verified_attestation;
                c.chat_models
                    .insert(DoorRoute::Blackthorn, next.config.selected_model_id.clone());
            })?;
            runtime
                .door_state
                .invalidate_models_cache(Some(DoorRoute::Blackthorn));
            Ok(json!({ "state": next }))
        }
        "probe_cvm_direct" => {
            let cur = load_blackthorn_state(&runtime.data_dir);
            let via_tor =
                resolve_blackthorn_via_tor(cfg.blackthorn_tor, cur.config.via_tor_attestation, &p)?;
            let proxy = tor_socks_proxy_url(&runtime);
            let summary = probe_blackthorn_direct_cvm(profile, offline, via_tor, proxy.as_deref())
                .await
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            let post_cfg = runtime.door_state.config();
            let post_tor = post_cfg.blackthorn_tor
                || load_blackthorn_state(&runtime.data_dir)
                    .config
                    .via_tor_attestation;
            if post_cfg.effective_security_profile() != cloak_core::SecurityProfile::PrivateCloud
                || post_cfg.offline_session_enforced
                || (post_tor && !via_tor)
            {
                return Err(AppError::SecurityProfileBlocked(
                    "Blackthorn Direct CVM check cancelled after posture changed.".into(),
                ));
            }
            record_blackthorn_cvm_probe(&runtime.data_dir, summary.clone())
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({ "cvmAttestation": summary }))
        }
        "install_cli" => {
            cloak_core::enforce_blackthorn_network_allowed(profile, offline)
                .map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;
            let cur = load_blackthorn_state(&runtime.data_dir);
            let via_tor =
                resolve_blackthorn_via_tor(cfg.blackthorn_tor, cur.config.via_tor_attestation, &p)?;
            let proxy = tor_socks_proxy_url(&runtime);
            let cli = cloak_core::install_blackthorn_cli(
                &runtime.data_dir,
                profile,
                offline,
                via_tor,
                proxy.as_deref(),
            )
            .await
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({ "cli": cli }))
        }
        "verify_live" => {
            let cur = load_blackthorn_state(&runtime.data_dir);
            let via_tor =
                resolve_blackthorn_via_tor(cfg.blackthorn_tor, cur.config.via_tor_attestation, &p)?;
            let include_cli = p
                .get("includeCliVerify")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let proxy = tor_socks_proxy_url(&runtime);
            let mut bundle = fetch_and_verify_blackthorn_attestation(
                profile,
                offline,
                via_tor,
                proxy.as_deref(),
            )
            .await
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            let mid_cfg = runtime.door_state.config();
            let mid_profile = mid_cfg.effective_security_profile();
            let mid_offline = mid_cfg.offline_session_enforced;
            let mid_persisted_tor = load_blackthorn_state(&runtime.data_dir)
                .config
                .via_tor_attestation;
            let mid_tor = mid_cfg.blackthorn_tor || mid_persisted_tor;
            if mid_profile != cloak_core::SecurityProfile::PrivateCloud || mid_offline {
                return Err(AppError::SecurityProfileBlocked(
                    "Blackthorn policy check cancelled after posture changed.".into(),
                ));
            }
            if mid_tor && !via_tor {
                return Err(AppError::SecurityProfileBlocked(
                    "Blackthorn Tor routing was enabled during check; discarding direct result."
                        .into(),
                ));
            }
            // Never invoke external `blackthorn` CLI when Tor routing is enabled.
            if include_cli && !via_tor && !mid_tor {
                let data_dir = runtime.data_dir.clone();
                let cli_res = tokio::task::spawn_blocking(move || {
                    cloak_core::run_blackthorn_cli_verify_in(
                        Some(&data_dir),
                        mid_profile,
                        mid_offline,
                    )
                })
                .await?;
                match cli_res {
                    Ok(report) => {
                        bundle.cli_checks = report.checks;
                        bundle.cli_gpu_device = report.gpu_device_name;
                        bundle.cli_driver_version = report.driver_version;
                        bundle.cli_vbios_version = report.vbios_version;
                        bundle.verified &= report.verified;
                        if !report.verified {
                            bundle.summary = "Blackthorn GPU verification failed.".into();
                        }
                    }
                    Err(cloak_core::BlackthornError::InvalidConfig(_)) => {}
                    Err(err) => {
                        bundle.verified = false;
                        let detail = cloak_core::redact_and_truncate_line(&err.to_string(), 256);
                        bundle.summary = format!("GPU verification did not finish. {detail}");
                    }
                }
            }
            let post_cfg = runtime.door_state.config();
            let post_profile = post_cfg.effective_security_profile();
            let post_offline = post_cfg.offline_session_enforced;
            let post_tor = post_cfg.blackthorn_tor
                || load_blackthorn_state(&runtime.data_dir)
                    .config
                    .via_tor_attestation;
            if post_profile != cloak_core::SecurityProfile::PrivateCloud
                || post_offline
                || (post_tor && !via_tor)
            {
                return Err(AppError::SecurityProfileBlocked(
                    "Blackthorn policy check cancelled before saving after posture changed.".into(),
                ));
            }
            mutate_blackthorn_state(&runtime.data_dir, |st| {
                st.last_attestation = Some(bundle.clone());
                Ok(())
            })
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({ "attestation": bundle }))
        }
        "start_bridge" => {
            cloak_core::enforce_blackthorn_network_allowed(profile, offline)
                .map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;
            let cur = load_blackthorn_state(&runtime.data_dir);
            let port = parse_optional_port(&p)?.unwrap_or(cur.config.bridge_port);
            let key_opt = lock_state(&runtime.credentials)?
                .provider_api_key("blackthorn")
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(|key| cloak_core::credentials::WalletSigningKey::new(key.to_owned()));
            let rt_arc = Arc::clone(&*runtime);
            let data_dir = runtime.data_dir.clone();
            let status = tokio::task::spawn_blocking(move || {
                cloak_core::start_managed_blackthorn_bridge(&data_dir, port, key_opt, move || {
                    let c = rt_arc.door_state.config();
                    cloak_core::enforce_blackthorn_network_allowed(
                        c.effective_security_profile(),
                        c.offline_session_enforced,
                    )
                })
            })
            .await?
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({ "bridge": status }))
        }
        "stop_bridge" => {
            cloak_core::stop_managed_blackthorn_bridge();
            Ok(json!({ "stopped": true }))
        }
        "probe_bridge" => {
            let cur = load_blackthorn_state(&runtime.data_dir);
            let port = parse_optional_port(&p)?.unwrap_or(cur.config.bridge_port);
            let probe = probe_blackthorn_bridge(profile, offline, port)
                .await
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            let post_cfg = runtime.door_state.config();
            if post_cfg.effective_security_profile() != cloak_core::SecurityProfile::PrivateCloud
                || post_cfg.offline_session_enforced
            {
                return Err(AppError::SecurityProfileBlocked(
                    "Blackthorn bridge probe cancelled after posture changed.".into(),
                ));
            }
            mutate_blackthorn_state(&runtime.data_dir, |st| {
                if st.config.bridge_port != cur.config.bridge_port {
                    return Err(cloak_core::BlackthornError::InvalidConfig(
                        "Blackthorn bridge port changed during the check.".into(),
                    ));
                }
                st.last_bridge_models.clone_from(&probe.models);
                st.last_bridge_checked_at = Some(probe.checked_at.clone());
                Ok(())
            })
            .map_err(|e| AppError::Runtime(e.to_string()))?;
            cloak_core::record_blackthorn_bridge_probe(
                &runtime.data_dir,
                port,
                probe.reachable,
                probe.models.clone(),
            );
            Ok(json!({ "probe": probe }))
        }
        "clear_receipts" => {
            let next = clear_blackthorn_receipts_preserving_spend(&runtime.data_dir)
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            Ok(json!({ "state": next }))
        }
        other => Err(AppError::Runtime(format!(
            "Unsupported Blackthorn action: {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackthorn_tor_setting_cannot_be_downgraded_by_ipc_param() {
        assert!(matches!(
            resolve_blackthorn_via_tor(true, false, &json!({ "viaTor": false })),
            Err(AppError::SecurityProfileBlocked(_))
        ));
        assert!(matches!(
            resolve_blackthorn_via_tor(false, true, &json!({ "viaTor": false })),
            Err(AppError::SecurityProfileBlocked(_))
        ));
        assert!(matches!(
            resolve_blackthorn_via_tor(true, true, &json!({ "via_tor": false })),
            Err(AppError::SecurityProfileBlocked(_))
        ));
        assert!(resolve_blackthorn_via_tor(false, true, &json!({})).unwrap());
        assert!(resolve_blackthorn_via_tor(false, false, &json!({ "viaTor": true })).unwrap());
        assert!(!resolve_blackthorn_via_tor(false, false, &json!({})).unwrap());
    }

    #[test]
    fn blackthorn_save_config_rejects_invalid_port_and_spend_caps() {
        assert_eq!(parse_optional_port(&json!({})).unwrap(), None);
        assert_eq!(
            parse_optional_port(&json!({ "bridgePort": 8123 })).unwrap(),
            Some(8123)
        );
        for bad in [
            json!({ "bridgePort": 80 }),
            json!({ "bridgePort": 70000 }),
            json!({ "bridgePort": -1 }),
            json!({ "bridgePort": 8000.5 }),
            json!({ "bridgePort": "8000abc" }),
        ] {
            assert!(matches!(
                parse_optional_port(&bad),
                Err(AppError::InvalidInput(_))
            ));
        }

        assert_eq!(
            parse_optional_u64_field(
                &json!({ "dailySpendCapMicroUsd": 0 }),
                "dailySpendCapMicroUsd",
                "Cap"
            )
            .unwrap(),
            Some(0)
        );
        for bad in [
            json!({ "dailySpendCapMicroUsd": -5 }),
            json!({ "dailySpendCapMicroUsd": 12.5 }),
            json!({ "dailySpendCapMicroUsd": "10abc" }),
            json!({ "dailySpendCapMicroUsd": 1e30 }),
        ] {
            assert!(matches!(
                parse_optional_u64_field(&bad, "dailySpendCapMicroUsd", "Cap"),
                Err(AppError::InvalidInput(_))
            ));
        }
    }
}
