use std::sync::Arc;

use chrono::Utc;
use cloak_core::SecurityProfile;
use serde_json::Value;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

use crate::{CloakRuntime, regents_ctx};

#[tauri::command]
pub(crate) async fn yukon_read(
    request: cloak_core::yukon::YukonRequest,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<cloak_core::yukon::YukonReply, String> {
    if window.label() != "main" {
        return Err("Open Yukon in the main window.".into());
    }
    if let cloak_core::yukon::YukonRequest::Cancel { ref request_id } = request {
        cloak_core::yukon::cancel_request(request_id);
        return Ok(cloak_core::yukon::YukonReply::Cancelled);
    }
    let (profile, offline, via_tor, tor) = regents_ctx(&runtime);
    cloak_core::yukon::run(profile, offline, via_tor, tor.as_deref(), request)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn yukon_preflight_scan(
    request: cloak_core::yukon::YukonPreflightRequest,
    window: WebviewWindow,
) -> Result<cloak_core::yukon::YukonPreflightReply, String> {
    if window.label() != "main" {
        return Err("Open Yukon in the main window.".into());
    }
    tokio::task::spawn_blocking(move || cloak_core::yukon::preflight_scan(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn yukon_inspect_checkout(
    request: cloak_core::yukon::YukonCheckoutInspectRequest,
    window: WebviewWindow,
) -> Result<cloak_core::yukon::YukonCheckoutInspectReply, String> {
    if window.label() != "main" {
        return Err("Open Yukon in the main window.".into());
    }
    tokio::task::spawn_blocking(move || cloak_core::yukon::inspect_checkout(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn yukon_ops(
    action: String,
    payload: Value,
    app: AppHandle,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("Open Yukon in the main window.".into());
    }
    if action == "approve" || action == "begin_dispatch" {
        let prompt = if action == "approve" {
            "Confirm it's you to approve this frozen Yukon submission plan."
        } else {
            "Confirm it's you to lock this Yukon submission for one attempt and copy the command."
        };
        let confirmed = crate::funds::confirm_owner_for(&app, prompt)
            .await
            .map_err(|e| e.to_string())?;
        if !confirmed {
            return Err("Owner confirmation was cancelled.".into());
        }
    }
    let dir = runtime.data_dir.clone();
    let (profile, offline, _, _) = regents_ctx(&runtime);
    let private_terms = cloak_core::PrivacyShieldPolicy::parse_private_terms(
        &runtime.door_state.config().effective_private_words(None),
    );
    let epoch = cloak_core::agent_home::PolicyEpochStore::open(&dir)
        .current(Utc::now())
        .map_err(|e| format!("Policy epoch store unavailable: {e}"))?
        .map(|s| s.policy_epoch)
        .unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        cloak_core::yukon_ops::dispatch_yukon_ops_action(
            &dir,
            &action,
            payload,
            profile,
            offline,
            epoch,
            &private_terms,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn open_yukon_url(
    url: String,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), String> {
    let cfg = runtime.door_state.config();
    if window.label() != "main"
        || cfg.security_profile() != SecurityProfile::PrivateCloud
        || cfg.offline_session_enforced
        || !cloak_core::yukon::valid_external_url(&url)
    {
        return Err("This link is unavailable in the current session.".into());
    }
    window
        .opener()
        .open_url(url, None::<&str>)
        .map_err(|_| "Could not open the browser. Check your default browser and try again.".into())
}
