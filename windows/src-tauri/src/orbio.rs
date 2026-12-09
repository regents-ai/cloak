//! Tauri IPC bridge for the Full Orbio Suite (delegates directly to `cloak_core::orbio::OrbioService`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use cloak_core::orbio::{
    ORBIO_LOOPBACK_REDIRECT_URI, OrbioError, OrbioInfraCallRequest, OrbioPrivateTextRequest,
    OrbioServingProvider, OrbioToolCallRequest, oauth::OrbioOAuthManager, service::OrbioService,
};
use serde_json::{Value, json};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::{AppError, CloakRuntime};

pub(crate) fn shared_orbio(data_dir: PathBuf, tor_socks: Option<String>) -> Arc<OrbioService> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, Option<String>), Arc<OrbioService>>>> = OnceLock::new();
    let key = (data_dir.clone(), tor_socks.clone());
    let mut g = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(svc) = g.get(&key) {
        return Arc::clone(svc);
    }
    let svc = Arc::new(OrbioService::new(data_dir, tor_socks));
    g.insert(key, Arc::clone(&svc));
    svc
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
    let via_tor = p.get("viaTor").and_then(Value::as_bool).unwrap_or(false);
    let svc = shared_orbio(rt.data_dir.clone(), tor_proxy);

    match action.as_str() {
        "status" => serde_json::to_value(svc.suite_status(profile)).map_err(|e| AppError::Runtime(e.to_string())),
        "start_oauth" => {
            let redirect_uri = p
                .get("redirectUri")
                .and_then(Value::as_str)
                .unwrap_or(ORBIO_LOOPBACK_REDIRECT_URI);
            let extra_scopes: Vec<String> = p
                .get("extraScopes")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let pending = svc
                .start_oauth(profile, redirect_uri, &extra_scopes)
                .await
                .map_err(map_err)?;
            let auth_url = pending.auth_url.clone();
            if redirect_uri == ORBIO_LOOPBACK_REDIRECT_URI {
                let svc_bg = Arc::clone(&svc);
                let app_bg = app.clone();
                let rt_bg = Arc::clone(&rt);
                tokio::spawn(async move {
                    if let Ok((code, state, iss)) =
                        OrbioOAuthManager::await_loopback_callback(Duration::from_secs(300)).await
                    {
                        let prof = rt_bg.door_state.config().security_profile();
                        let _ = svc_bg.complete_oauth(prof, &state, &code, iss.as_deref()).await;
                        crate::emit_snapshot(&app_bg, &rt_bg);
                    }
                });
            }
            let _ = app.opener().open_url(&auth_url, None::<&str>);
            serde_json::to_value(pending).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "complete_oauth" => {
            let state = p.get("state").and_then(Value::as_str).unwrap_or("");
            let code = p.get("code").and_then(Value::as_str).unwrap_or("");
            let iss = p.get("iss").and_then(Value::as_str);
            let status = svc
                .complete_oauth(profile, state, code, iss)
                .await
                .map_err(map_err)?;
            serde_json::to_value(status).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "refresh_key_info" => {
            let info = svc.refresh_key_info(profile).await.map_err(map_err)?;
            serde_json::to_value(info).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "disconnect_local" => {
            svc.disconnect_local().await.map_err(map_err)?;
            serde_json::to_value(svc.suite_status(profile)).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "revoke_upstream" => {
            let revoked = svc.revoke_upstream(profile).await.map_err(map_err)?;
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
                .unwrap_or("deepseek/deepseek-v3.2");
            svc.doctor(profile, provider, model, via_tor).await.map_err(map_err)
        }
        "run_private_text" => {
            let req: OrbioPrivateTextRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid private text request: {e}")))?;
            let mut ledger = cloak_core::SpendLedger::open(Some(rt.data_dir.join("spend-ledger.json")), 200);
            let res = svc
                .run_private_text(profile, &req, &cfg.spend_policy, &mut ledger, |_| {})
                .await
                .map_err(map_err)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "list_tools" => {
            let list = svc.list_tools(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(list).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "call_tool" => {
            let req: OrbioToolCallRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid tool request: {e}")))?;
            let mut ledger = cloak_core::SpendLedger::open(Some(rt.data_dir.join("spend-ledger.json")), 200);
            let res = svc
                .call_tool(profile, &req, &cfg.spend_policy, &mut ledger)
                .await
                .map_err(map_err)?;
            serde_json::to_value(res).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "list_infra_tools" => {
            let list = svc.list_infra_tools(profile, via_tor).await.map_err(map_err)?;
            serde_json::to_value(list).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "call_infra" => {
            let req: OrbioInfraCallRequest = serde_json::from_value(p.clone())
                .map_err(|e| AppError::InvalidInput(format!("invalid infra request: {e}")))?;
            let mut ledger = cloak_core::SpendLedger::open(Some(rt.data_dir.join("spend-ledger.json")), 200);
            let res = svc
                .call_infra_tool(profile, &req, &cfg.spend_policy, &mut ledger)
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
