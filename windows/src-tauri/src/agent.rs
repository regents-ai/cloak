//! Thin Tauri command dispatcher for Cloak Agent v1 (`project_agent_action`).
//!
//! Routes all worker confinement, file grants, diff review, ApprovalBindingV3 validation,
//! atomic Apply, and cancellation through shared `cloak-agent-client`, and routes every
//! local model turn through CloakDoor `/v1/responses` with `X-Cloak-Agent-Policy: project_agent`.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use cloak_agent_client::{
    AgentService, AgentServiceConfig, DoorHttpTransport, HostModelTransport,
    locate_agent_worker_binary,
};
use cloak_core::PolicySnapshot;
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::{AppError, CloakRuntime};

const AGENT_WORKER_REL: &str = if cfg!(windows) {
    "binaries/cloak-agent.exe"
} else {
    "binaries/cloak-agent"
};

pub(crate) fn new_agent_service(worker_binary: Option<PathBuf>) -> Arc<AgentService> {
    Arc::new(AgentService::new(AgentServiceConfig {
        worker_binary,
        ..AgentServiceConfig::default()
    }))
}

fn resolve_bundled_worker(app: &AppHandle) -> Option<PathBuf> {
    if let Ok(res_dir) = app.path().resource_dir() {
        let candidate = res_dir.join(AGENT_WORKER_REL);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    locate_agent_worker_binary()
}

fn live_policy_snapshot(runtime: &CloakRuntime) -> Result<PolicySnapshot, AppError> {
    let cfg = runtime.door_state.config();
    let ctx = crate::agent_home_policy::host_policy_context(runtime, &cfg);
    crate::agent_home_policy::observe_live_policy(&runtime.data_dir, &cfg, &ctx, Utc::now())
        .map_err(|e| AppError::Storage(format!("Could not verify live security posture: {e}")))
}

fn parse_payload<T: for<'de> Deserialize<'de>>(payload: Value) -> Result<T, AppError> {
    serde_json::from_value(payload)
        .map_err(|e| AppError::InvalidInput(format!("Invalid agent request: {e}")))
}

#[tauri::command]
pub async fn project_agent_action(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    action: String,
    payload: Option<Value>,
) -> Result<Value, AppError> {
    let payload = payload.unwrap_or_else(|| json!({}));
    let svc = Arc::clone(&runtime.project_agent);

    match action.as_str() {
        "capabilities" => {
            if let Some(bin) = resolve_bundled_worker(&app) {
                svc.set_worker_binary(bin);
            }
            let caps = svc.capabilities();
            serde_json::to_value(caps).map_err(|e| AppError::Storage(e.to_string()))
        }
        "observe" => {
            serde_json::to_value(svc.observe()).map_err(|e| AppError::Storage(e.to_string()))
        }
        "review" => {
            serde_json::to_value(svc.review()).map_err(|e| AppError::Storage(e.to_string()))
        }
        "pick_folder" => {
            let picked = tokio::task::spawn_blocking(move || {
                app.dialog()
                    .file()
                    .set_title("Choose a project folder")
                    .blocking_pick_folder()
            })
            .await
            .map_err(|_| AppError::Storage("Folder picker was interrupted.".into()))?;
            let Some(path) = picked else {
                return Ok(Value::Null);
            };
            let path_buf = path
                .into_path()
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            let name = path_buf
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Project")
                .to_owned();
            Ok(json!({
                "path": path_buf.to_string_lossy(),
                "name": name,
            }))
        }
        "choose_project" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                dir: PathBuf,
                pinned_model: String,
                #[serde(default)]
                model_label: String,
            }
            let p: P = parse_payload(payload)?;
            let snap = svc
                .choose_project(&p.dir, p.pinned_model, p.model_label)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        "choose_sample" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                pinned_model: String,
                #[serde(default)]
                model_label: String,
            }
            let p: P = parse_payload(payload)?;
            let snap = svc
                .choose_sample_project(p.pinned_model, p.model_label)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        "start_turn" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                prompt: String,
            }
            let p: P = parse_payload(payload)?;
            let cfg = runtime.door_state.config();
            if cfg.local_server_url.is_some() {
                return Err(AppError::Model(
                    "Cloak Agent uses a built-in local model. Switch back to Cloak's built-in engine in Local Models.".into(),
                ));
            }
            let llama_status = runtime.managed_llama.status();
            if !llama_status.running {
                return Err(AppError::Model(
                    "Start your selected built-in local model in Local Models before running Cloak Agent.".into(),
                ));
            }
            let snap = svc.observe();
            if let Some(pinned) = snap
                .pinned_model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let running_id = llama_status.model_id.as_deref().unwrap_or("").trim();
                let running_name = llama_status.model_name.as_deref().unwrap_or("").trim();
                let matches = running_id.eq_ignore_ascii_case(pinned)
                    || running_name.eq_ignore_ascii_case(pinned);
                if !matches {
                    let running_label = if !running_name.is_empty() {
                        running_name
                    } else if !running_id.is_empty() {
                        running_id
                    } else {
                        "another local model"
                    };
                    return Err(AppError::Model(format!(
                        "Built-in local engine is running '{running_label}', not pinned model '{pinned}'. \
                         Switch back to '{pinned}' in Local Models or clear this Agent session."
                    )));
                }
            }
            if let Some(worker_path) = resolve_bundled_worker(&app) {
                if crate::pins::is_pinned(crate::pins::PINS, crate::pins::AGENT_WORKER) {
                    crate::pins::check(
                        crate::pins::PINS,
                        crate::pins::AGENT_WORKER,
                        Some(&worker_path),
                    )
                    .map_err(|(_, detail)| AppError::Storage(detail))?;
                }
                svc.set_worker_binary(worker_path);
            }
            let _ = runtime.turn_door(true).await;
            let door_port = runtime.door_port();
            let token = runtime.door_state.register_internal_project_agent_token();
            let door_url = format!("http://127.0.0.1:{door_port}");
            let transport: Arc<dyn HostModelTransport> = Arc::new(
                DoorHttpTransport::new(door_url, token)
                    .map_err(|e| AppError::Model(e.to_string()))?,
            );
            let rt_clone = Arc::clone(&runtime);
            let initial_policy = live_policy_snapshot(&rt_clone)?;
            let policy_fn: Arc<dyn Fn() -> PolicySnapshot + Send + Sync> = Arc::new(move || {
                live_policy_snapshot(&rt_clone).unwrap_or_else(|_| initial_policy.clone())
            });
            let snap = svc
                .start_turn(p.prompt, transport, policy_fn)
                .await
                .map_err(|e| AppError::Model(e.to_string()))?;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        "stop" => {
            let snap = svc
                .stop()
                .await
                .map_err(|e| AppError::Model(e.to_string()))?;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        "apply" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                operation_id: Uuid,
            }
            let p: P = parse_payload(payload)?;
            let live_policy = live_policy_snapshot(&runtime)?;
            let outcome = svc
                .apply(p.operation_id, &live_policy)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            serde_json::to_value(outcome).map_err(|e| AppError::Storage(e.to_string()))
        }
        "discard" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                operation_id: Uuid,
            }
            let p: P = parse_payload(payload)?;
            let snap = svc
                .discard(p.operation_id)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        "clear" => {
            let snap = svc.clear().await;
            serde_json::to_value(snap).map_err(|e| AppError::Storage(e.to_string()))
        }
        other => Err(AppError::InvalidInput(format!(
            "Unsupported project agent action '{other}'."
        ))),
    }
}
