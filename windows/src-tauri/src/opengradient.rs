//! Tauri v2 IPC commands for dual-track OpenGradient (`opengradient_private` OHTTP & `opengradient_verified` `$OPG` x402).

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use cloak_core::{
    SecurityProfile, WalletKind, WalletSigningKey,
    opengradient::{OpenGradientError, OpenGradientSettlementMode, service::OpenGradientService},
};
use cloak_door::providers::shared_opengradient_service;
use serde_json::{Value, json};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use crate::{AppError, CloakRuntime, funds, lock_state, sync_tray_and_emit};

fn map_og_err(e: OpenGradientError) -> AppError {
    match e {
        OpenGradientError::ProfileBlocked(msg) => AppError::SecurityProfileBlocked(msg),
        OpenGradientError::UnsupportedRequest(msg) | OpenGradientError::DisallowedUrl(msg) => AppError::InvalidInput(msg),
        other => AppError::Runtime(other.to_string()),
    }
}

fn cli_auth_listener_task() -> &'static Mutex<Option<tokio::task::JoinHandle<()>>> {
    static T: OnceLock<Mutex<Option<tokio::task::JoinHandle<()>>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}

fn allowed_cli_auth_origin(req: &str) -> Option<&'static str> {
    let header_block = req.split("\r\n\r\n").next().unwrap_or(req);
    for line in header_block.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("origin")
        {
            return match v.trim() {
                "https://chat.opengradient.ai" => Some("https://chat.opengradient.ai"),
                "https://app.opengradient.ai" => Some("https://app.opengradient.ai"),
                _ => None,
            };
        }
    }
    None
}

pub(crate) fn opengradient_service(rt: &CloakRuntime) -> Arc<OpenGradientService> {
    let tor = rt.tor_manager.socks_addr().map(|a| format!("socks5h://{a}"));
    shared_opengradient_service(rt.data_dir.clone(), tor)
}

pub(crate) fn opengradient_wallet(rt: &CloakRuntime) -> Result<Option<(String, WalletSigningKey)>, AppError> {
    let g = lock_state(&rt.credentials)?;
    Ok(g.wallet_address_for_kind(WalletKind::OpenGradient)
        .zip(g.wallet_private_key_for_kind(WalletKind::OpenGradient))
        .map(|(a, k)| (a.to_string(), WalletSigningKey::new(k.to_string()))))
}

#[tauri::command]
pub async fn opengradient_action(
    action: String,
    params: Option<Value>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let params = params.unwrap_or_else(|| json!({}));
    let rt = Arc::clone(&runtime);
    let cfg = rt.door_state.config();
    let profile = cfg.security_profile();
    let via_tor = params.get("viaTor").and_then(Value::as_bool).unwrap_or(cfg.firewall_snapshot.token_tor);
    let svc = opengradient_service(&rt);
    let wallet_addr = lock_state(&rt.credentials)?.wallet_address_for_kind(WalletKind::OpenGradient).map(str::to_string);

    match action.as_str() {
        "status" => Ok(serde_json::to_value(svc.suite_status(profile, wallet_addr)).unwrap_or_default()),
        "set_api_key" => {
            let key = params.get("apiKey").and_then(Value::as_str).map(str::to_string);
            svc.set_api_key(key).map_err(map_og_err)?;
            rt.door_state.invalidate_models_cache(Some(cloak_core::DoorRoute::OpenGradientPrivate));
            sync_tray_and_emit(&app, &rt.snapshot());
            Ok(serde_json::to_value(svc.suite_status(profile, wallet_addr)).unwrap_or_default())
        }
        "disconnect" => {
            svc.disconnect().map_err(map_og_err)?;
            sync_tray_and_emit(&app, &rt.snapshot());
            Ok(json!({ "disconnected": true }))
        }
        "start_cli_auth" => {
            if profile != SecurityProfile::PrivateCloud {
                return Err(AppError::SecurityProfileBlocked(profile.refusal_message("OpenGradient")));
            }
            let port = params.get("callbackPort").and_then(Value::as_u64).unwrap_or(17661) as u16;
            let prev = cli_auth_listener_task().lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(prev) = prev {
                prev.abort();
                tokio::task::yield_now().await;
            }
            let listener = match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(l) => l,
                Err(_) if port != 0 => {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    TcpListener::bind(("127.0.0.1", port))
                        .await
                        .map_err(|e| AppError::Runtime(format!("Could not listen on 127.0.0.1:{port} for OpenGradient sign-in: {e}")))?
                }
                Err(e) => return Err(AppError::Runtime(format!("Could not listen on 127.0.0.1:{port} for OpenGradient sign-in: {e}"))),
            };
            let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
            let auth_url = OpenGradientService::build_cli_auth_url(bound_port);
            let svc_bg = Arc::clone(&svc);
            let app_bg = app.clone();
            let rt_bg = Arc::clone(&rt);
            let handle = tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(120), accept_cli_auth_callback(listener, svc_bg, app_bg, rt_bg)).await;
            });
            *cli_auth_listener_task().lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            let _ = app.opener().open_url(&auth_url, None::<&str>);
            Ok(json!({ "authUrl": auth_url, "callbackPort": bound_port }))
        }
        "ingest_cli_auth" => {
            let bundle = params.get("bundle").unwrap_or(&params);
            svc.ingest_cli_auth_bundle(bundle).map_err(map_og_err)?;
            sync_tray_and_emit(&app, &rt.snapshot());
            Ok(serde_json::to_value(svc.suite_status(profile, wallet_addr)).unwrap_or_default())
        }
        "list_models" => Ok(serde_json::to_value(svc.list_models()).unwrap_or_default()),
        "list_active_tees" => Ok(serde_json::to_value(svc.list_active_tees(profile, via_tor).await.map_err(map_og_err)?).unwrap_or_default()),
        "set_pcr_pin" => {
            let pin = params.get("pcrHash").and_then(Value::as_str).map(str::to_string);
            Ok(serde_json::to_value(svc.set_pcr_pin(pin).map_err(map_og_err)?).unwrap_or_default())
        }
        "set_settlement_mode" => {
            let raw = params.get("settlementMode").and_then(Value::as_str).unwrap_or("private");
            let mode = OpenGradientSettlementMode::parse(raw).ok_or_else(|| AppError::InvalidInput(format!("Invalid settlementMode '{raw}'")))?;
            Ok(serde_json::to_value(svc.set_settlement_mode(mode).map_err(map_og_err)?).unwrap_or_default())
        }
        "set_relay_url" => {
            let raw = params.get("relayUrl").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("relayUrl is required".into()))?;
            Ok(serde_json::to_value(svc.set_relay_url(raw).map_err(map_og_err)?).unwrap_or_default())
        }
        "create_wallet" => {
            funds::ensure_wallet_terms(&cfg)?;
            let mut g = lock_state(&rt.credentials)?;
            let addr = if let Some(existing) = g.wallet_address_for_kind(WalletKind::OpenGradient) {
                existing.to_string()
            } else {
                g.create_wallet(WalletKind::OpenGradient, "OpenGradient Base")
                    .map_err(|e| AppError::Vault(e.to_string()))?
                    .address
            };
            drop(g);
            sync_tray_and_emit(&app, &rt.snapshot());
            Ok(json!({ "address": addr, "status": svc.suite_status(profile, Some(addr.clone())) }))
        }
        "opg_status" => {
            let addr = params
                .get("address")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(wallet_addr)
                .ok_or_else(|| AppError::NotFound("Create an OpenGradient Base wallet first.".into()))?;
            Ok(serde_json::to_value(svc.opg_wallet_status(profile, &addr, via_tor).await.map_err(map_og_err)?).unwrap_or_default())
        }
        "opg_approve_permit2" => {
            funds::ensure_wallet_terms(&cfg)?;
            let cap = params.get("opgCap").and_then(Value::as_str).unwrap_or("5.0");
            let (addr, key) = opengradient_wallet(&rt)?.ok_or_else(|| AppError::NotFound("Create an OpenGradient Base wallet first.".into()))?;
            svc.approve_opg_permit2(profile, &key, &addr, cap, via_tor).await.map_err(map_og_err)
        }
        "doctor" => svc.doctor(profile, wallet_addr.as_deref(), via_tor).await.map_err(map_og_err),
        "run_private_chat" => {
            let body = params.get("body").cloned().ok_or_else(|| AppError::InvalidInput("body JSON is required".into()))?;
            let res = svc.run_private_ohttp(profile, &body, via_tor, &cfg.spend_policy, Some(&rt.door_state)).await.map_err(map_og_err)?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "run_verified_chat" => {
            funds::ensure_wallet_terms(&cfg)?;
            let body = params.get("body").cloned().ok_or_else(|| AppError::InvalidInput("body JSON is required".into()))?;
            let sm = params.get("settlementMode").and_then(Value::as_str).and_then(OpenGradientSettlementMode::parse);
            let (addr, key) = opengradient_wallet(&rt)?.ok_or_else(|| AppError::NotFound("Create an OpenGradient Base wallet first.".into()))?;
            let res = svc.run_verified_x402(profile, &body, &key, &addr, sm, via_tor, &cfg.spend_policy, Some(&rt.door_state)).await.map_err(map_og_err)?;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }
        "recent_receipts" => Ok(serde_json::to_value(svc.recent_receipts()).unwrap_or_default()),
        "clear_payment_guard" => {
            svc.clear_expired_or_reconciled_guard();
            Ok(json!({ "cleared": true }))
        }
        _ => Err(AppError::InvalidInput(format!("Unknown opengradient action '{action}'"))),
    }
}

async fn accept_cli_auth_callback(listener: TcpListener, svc: Arc<OpenGradientService>, app: AppHandle, rt: Arc<CloakRuntime>) {
    for _ in 0..8 {
        let Ok((mut stream, _)) = listener.accept().await else { return };
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 4096];
        let mut expected_len: Option<usize> = None;
        while buf.len() < 32_768 {
            let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await else { break };
            if n == 0 { break; }
            buf.extend_from_slice(&chunk[..n]);
            if expected_len.is_none()
                && let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let headers = String::from_utf8_lossy(&buf[..idx]);
                if headers.starts_with("OPTIONS ") {
                    expected_len = Some(idx + 4);
                } else {
                    let cl = headers.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                    }).unwrap_or(0);
                    expected_len = Some(idx + 4 + cl);
                }
            }
            if expected_len.is_some_and(|want| buf.len() >= want) { break; }
        }
        if buf.is_empty() { continue; }
        let req = String::from_utf8_lossy(&buf);
        let Some(origin) = allowed_cli_auth_origin(&req) else {
            let forbidden = "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: 31\r\n\r\n{\"ok\":false,\"error\":\"origin\"}";
            let _ = stream.write_all(forbidden.as_bytes()).await;
            continue;
        };
        if req.starts_with("OPTIONS ") {
            let resp = format!("HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.write_all(resp.as_bytes()).await;
            continue;
        }
        if let Some(idx) = req.find("\r\n\r\n") {
            let body = &req[idx + 4..];
            if let Ok(bundle) = serde_json::from_str::<Value>(body.trim()) && svc.ingest_cli_auth_bundle(&bundle).is_ok() {
                let ok = format!("HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}");
                let _ = stream.write_all(ok.as_bytes()).await;
                sync_tray_and_emit(&app, &rt.snapshot());
                return;
            }
        }
        let bad = format!("HTTP/1.1 400 Bad Request\r\nAccess-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nContent-Length: 12\r\n\r\n{{\"ok\":false}}");
        let _ = stream.write_all(bad.as_bytes()).await;
    }
}
