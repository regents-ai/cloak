//! Tauri v2 IPC commands for Antseed (`Work -> Antseed`) on Windows and Linux.
//!
//! Keeps Antscan marketplace browsing bound to Cloak's Tor/offline posture and
//! pins local buyer probing strictly to loopback `http://127.0.0.1:8377`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cloak_core::SecurityProfile;
use cloak_core::antseed_mcp::{
    AntseedVerifierStatus, inspect_antseed_verifier_drift, is_valid_strict_semver,
    repair_antseed_verifier_pinned,
};
use serde_json::{Value, json};
use tauri::{AppHandle, State};

use crate::{AppError, CloakRuntime, platform_io};

const ANTSCAN_URL: &str = "https://antscan.co/api/marketplace?limit=5000";
const BUYER_LOOPBACK_BASE: &str = "http://127.0.0.1:8377";
const BUYER_LOOPBACK_V1: &str = "http://127.0.0.1:8377/v1";
const MAX_ANTSCAN_BYTES: usize = 8 * 1024 * 1024;
const MAX_LOOPBACK_BYTES: usize = 2 * 1024 * 1024;

#[tauri::command]
pub async fn fetch_antscan_marketplace(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    if cfg.offline_session_enforced || profile == SecurityProfile::LocalOnly {
        return Err(AppError::SecurityProfileBlocked(
            "Choose Anon Cloud (over Tor) or Cloud allowed with Offline Session off to browse Antscan offers."
                .into(),
        ));
    }
    let use_tor = profile == SecurityProfile::AnonCloud || cfg.firewall_snapshot.token_tor;
    let mut resp = if use_tor {
        let addr = runtime.tor_manager.socks_addr().ok_or_else(|| {
            let msg = if profile == SecurityProfile::PrivateCloud {
                "Start Tor in Cloak to browse Antscan over Tor, or turn off Tor routing in Settings / Connected Apps → Firewall."
            } else {
                "Start Tor in Cloak to browse Antscan over Tor, or switch to Cloud allowed."
            };
            AppError::Runtime(msg.into())
        })?;
        let tor_proxy = reqwest::Proxy::all(format!("socks5h://{addr}"))
            .map_err(|e| AppError::Runtime(e.to_string()))?
            .basic_auth(&uuid::Uuid::new_v4().to_string(), "cloak");
        let tor_client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .proxy(tor_proxy)
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| AppError::Runtime(e.to_string()))?;
        tor_client.get(ANTSCAN_URL).send().await
    } else {
        platform_io::http_client_no_redirect()
            .map_err(AppError::Runtime)?
            .get(ANTSCAN_URL)
            .timeout(Duration::from_secs(20))
            .send()
            .await
    }
    .map_err(|e| AppError::Runtime(format!("Couldn't reach Antscan: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Runtime(format!(
            "Antscan returned HTTP {}.",
            resp.status().as_u16()
        )));
    }
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_ANTSCAN_BYTES as u64)
    {
        return Err(AppError::Runtime(
            "Antscan response exceeded 8 MB safety limit.".into(),
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| AppError::Runtime(format!("Couldn't read Antscan response: {e}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_ANTSCAN_BYTES {
            return Err(AppError::Runtime(
                "Antscan response exceeded 8 MB safety limit.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Value>(&bytes)
        .map_err(|e| AppError::Runtime(format!("Antscan returned unreadable JSON: {e}")))
}

async fn antseed_loopback_json(client: &reqwest::Client, path: &str) -> Option<Value> {
    let mut resp = client
        .get(format!("{BUYER_LOOPBACK_BASE}{path}"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > MAX_LOOPBACK_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Value>(&bytes).ok()
}

#[tauri::command]
pub async fn probe_antseed_buyer(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    if cfg.offline_session_enforced || cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Antseed P2P buyer requires Cloud allowed with Offline Session off.".into(),
        ));
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| AppError::Runtime(e.to_string()))?;
    let Some(status) = antseed_loopback_json(&client, "/_antseed/status")
        .await
        .filter(|v| v.get("ok").and_then(Value::as_bool) == Some(true))
    else {
        return Ok(json!({
            "running": false,
            "models": [],
            "loopbackUrl": BUYER_LOOPBACK_V1,
        }));
    };
    let models = antseed_loopback_json(&client, "/v1/models")
        .await
        .and_then(|v| v.get("data").cloned())
        .unwrap_or_else(|| json!([]));
    let deposits = antseed_loopback_json(&client, "/_antseed/deposits/status").await;
    Ok(json!({
        "running": true,
        "loopbackUrl": BUYER_LOOPBACK_V1,
        "peerCount": status.get("peerCount").and_then(Value::as_u64),
        "discovering": status
            .get("discovering")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "models": models,
        "deposits": deposits,
    }))
}

fn antseed_user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

#[tauri::command]
pub async fn inspect_antseed_verifier() -> Result<AntseedVerifierStatus, AppError> {
    let Some(home) = antseed_user_home() else {
        return Err(AppError::Runtime("User home directory unavailable.".into()));
    };
    tokio::task::spawn_blocking(move || inspect_antseed_verifier_drift(None, &home))
        .await
        .map_err(|e| AppError::Runtime(format!("Verifier inspection task failed: {e}")))
}

#[tauri::command]
pub async fn repair_antseed_verifier(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    expected_pin: String,
) -> Result<AntseedVerifierStatus, AppError> {
    if !is_valid_strict_semver(&expected_pin) {
        return Err(AppError::InvalidInput(
            "Invalid pinned verifier version string.".into(),
        ));
    }
    let cfg = runtime.door_state.config();
    if cfg.offline_session_enforced || cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Repairing @antseed/antseed-verifier from npm requires Cloud allowed with Offline Session off.".into(),
        ));
    }
    let prompt = format!(
        "Install pinned @antseed/antseed-verifier@{expected_pin} with --ignore-scripts into ~/.antseed/plugins"
    );
    if !crate::funds::confirm_owner_for(&app, &prompt).await? {
        return Err(AppError::Vault(
            "Owner confirmation cancelled verifier repair.".into(),
        ));
    }
    let post_cfg = runtime.door_state.config();
    if post_cfg.offline_session_enforced
        || post_cfg.security_profile() != SecurityProfile::PrivateCloud
    {
        return Err(AppError::SecurityProfileBlocked(
            "Security posture changed during confirmation. Choose Cloud allowed and retry.".into(),
        ));
    }
    let Some(home) = antseed_user_home() else {
        return Err(AppError::Runtime("User home directory unavailable.".into()));
    };
    tokio::task::spawn_blocking(move || {
        repair_antseed_verifier_pinned(None, &home, &expected_pin, Duration::from_secs(120))
    })
    .await
    .map_err(|e| AppError::Runtime(format!("Verifier repair task failed: {e}")))?
    .map_err(AppError::Runtime)
}
