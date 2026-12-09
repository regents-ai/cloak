//! Tauri IPC bridge for the Full Orbio Suite (delegates directly to `cloak_core::orbio::OrbioService`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use cloak_core::orbio::{
    DEFAULT_ORBIO_PHALA_MODEL, ORBIO_LOOPBACK_REDIRECT_URI, OrbioError, OrbioInfraCallRequest,
    OrbioPrivateTextRequest, OrbioServingProvider, OrbioToolCallRequest, oauth::OrbioOAuthManager,
    service::OrbioService,
};
use serde_json::{Value, json};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use crate::{AppError, CloakRuntime, session_log};

pub(crate) fn shared_orbio(data_dir: PathBuf, tor_socks: Option<String>) -> Arc<OrbioService> {
    let svc = OrbioService::shared(data_dir);
    svc.set_tor_socks_proxy(tor_socks);
    svc
}

fn last_oauth_error_slot() -> &'static Mutex<Option<String>> {
    static ERR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    ERR.get_or_init(|| Mutex::new(None))
}

fn map_err(e: OrbioError) -> AppError {
    match e {
        OrbioError::ProfileBlocked(msg) => AppError::SecurityProfileBlocked(msg),
        other => AppError::Runtime(other.to_string()),
    }
}

#[tauri::command]
pub async fn orbio_action(
    action: String,
    params: Option<Value>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let rt = Arc::clone(&runtime);
    let p = params.unwrap_or_else(|| json!({}));
    let cfg = rt.door_state.config();
    let profile = cfg.security_profile();
    let tor_proxy = rt
        .tor_manager
        .socks_addr()
        .map(|addr| format!("socks5h://{addr}"));
    // Default to Cloak's Tor setting (`firewall_snapshot.token_tor`) so UI actions fail closed
    // when Tor is enabled rather than silently falling back to clearnet.
    let via_tor = p
        .get("viaTor")
        .and_then(Value::as_bool)
        .unwrap_or(cfg.firewall_snapshot.token_tor);
    let svc = shared_orbio(rt.data_dir.clone(), tor_proxy);

    match action.as_str() {
        "status" => {
            let mut val = serde_json::to_value(svc.suite_status(profile))
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            if let Some(obj) = val.as_object_mut()
                && let Some(err) = last_oauth_error_slot().lock().ok().and_then(|g| g.clone())
            {
                obj.insert("lastOauthError".into(), Value::String(err));
            }
            Ok(val)
        }
        "start_oauth" => {
            if let Ok(mut g) = last_oauth_error_slot().lock() {
                *g = None;
            }
            let redirect_uri = p
                .get("redirectUri")
                .and_then(Value::as_str)
                .unwrap_or(ORBIO_LOOPBACK_REDIRECT_URI);
            let extra_scopes: Vec<String> = p
                .get("extraScopes")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            // Bind loopback port BEFORE opening the browser so fast callbacks never race listener setup.
            let listener = if redirect_uri == ORBIO_LOOPBACK_REDIRECT_URI {
                Some(
                    OrbioOAuthManager::bind_loopback_callback()
                        .await
                        .map_err(map_err)?,
                )
            } else {
                None
            };
            let pending = svc
                .start_oauth(profile, redirect_uri, &extra_scopes)
                .await
                .map_err(map_err)?;
            let auth_url = pending.auth_url.clone();
            if let Some(listener) = listener {
                let svc_bg = Arc::clone(&svc);
                let app_bg = app.clone();
                let rt_bg = Arc::clone(&rt);
                tokio::spawn(async move {
                    let outcome = match OrbioOAuthManager::await_loopback_callback_on(
                        listener,
                        Duration::from_secs(300),
                    )
                    .await
                    {
                        Ok((code, state, iss)) => {
                            let cfg_now = rt_bg.door_state.config();
                            let prof = cfg_now.security_profile();
                            let tor_now = rt_bg
                                .tor_manager
                                .socks_addr()
                                .map(|addr| format!("socks5h://{addr}"));
                            svc_bg.set_tor_socks_proxy(tor_now);
                            svc_bg
                                .complete_oauth(
                                    prof,
                                    &state,
                                    &code,
                                    iss.as_deref(),
                                    cfg_now.firewall_snapshot.token_tor,
                                )
                                .await
                                .map(|_| ())
                        }
                        Err(e) => Err(e),
                    };
                    match outcome {
                        Ok(()) => {
                            if let Ok(mut g) = last_oauth_error_slot().lock() {
                                *g = None;
                            }
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            session_log::note("orbio", &format!("OAuth callback failed: {msg}"));
                            if let Ok(mut g) = last_oauth_error_slot().lock() {
                                *g = Some(msg);
                            }
                        }
                    }
                    crate::emit_snapshot(&app_bg, &rt_bg);
                });
            }
            if let Err(err) = app.opener().open_url(&auth_url, None::<&str>) {
                return Err(AppError::Runtime(format!("Failed to open browser for Orbio sign-in: {err}")));
            }
            serde_json::to_value(pending).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "complete_oauth" => {
            let state = p.get("state").and_then(Value::as_str).unwrap_or("");
            let code = p.get("code").and_then(Value::as_str).unwrap_or("");
            let iss = p.get("iss").and_then(Value::as_str);
            let status = svc
                .complete_oauth(profile, state, code, iss, via_tor)
                .await
                .map_err(map_err)?;
            serde_json::to_value(status).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "refresh_key_info" => {
            let info = svc.refresh_key_info(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(info).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "disconnect_local" => {
            svc.disconnect_local().await.map_err(map_err)?;
            serde_json::to_value(svc.suite_status(profile)).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "revoke_upstream" => {
            let revoked = svc.revoke_upstream(profile, via_tor).await.map_err(map_err)?;
            Ok(json!({ "revoked": revoked, "status": svc.suite_status(profile) }))
        }
        "list_private_models" => {
            let models = svc.list_private_models(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(models).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "list_gateway_models" => {
            let models = svc.list_gateway_models(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(models).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "doctor" => {
            let provider = p
                .get("provider")
                .and_then(Value::as_str)
                .and_then(OrbioServingProvider::parse)
                .unwrap_or(OrbioServingProvider::Phala);
            let model = p
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_ORBIO_PHALA_MODEL);
            svc.doctor(profile, provider, model, via_tor).await.map_err(map_err)
        }
        "run_private_text" => {
            let mut req: OrbioPrivateTextRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid private text request: {e}")))?;
            if p.get("viaTor").is_none() {
                req.via_tor = via_tor;
            }
            let res = svc
                .run_private_text_with_sink(profile, &req, &cfg.spend_policy, &rt.door_state, |_| {})
                .await
                .map_err(map_err)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "cancel" => {
            let op_id = p
                .get("operationId")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let cancelled = match op_id {
                Some(id) => svc.cancel_operation(id),
                None => svc.cancel_all_active() > 0,
            };
            Ok(json!({ "cancelled": cancelled }))
        }
        "list_tools" => {
            let list = svc.list_tools(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(list).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "call_tool" => {
            let mut req: OrbioToolCallRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid tool request: {e}")))?;
            if p.get("viaTor").is_none() {
                req.via_tor = via_tor;
            }
            let res = svc
                .call_tool_with_sink(profile, &req, &cfg.spend_policy, &rt.door_state)
                .await
                .map_err(map_err)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "list_infra_tools" => {
            let list = svc.list_infra_tools(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(list).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "call_infra" => {
            let mut req: OrbioInfraCallRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid infra request: {e}")))?;
            if p.get("viaTor").is_none() {
                req.via_tor = via_tor;
            }
            let res = svc
                .call_infra_tool_with_sink(profile, &req, &cfg.spend_policy, &rt.door_state)
                .await
                .map_err(map_err)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "recent_receipts" => {
            serde_json::to_value(svc.recent_receipts()).map_err(|e| AppError::Runtime(e.to_string()))
        }
        other => Err(AppError::InvalidInput(format!("Unknown orbio_action '{other}'"))),
    }
}
