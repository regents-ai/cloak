//! Tauri v2 IPC bridge for Visa CLI Work (`Work -> Visa`) on Windows and Linux.
//!
//! Enforces live `PolicyEpochStore` observation, Windows Hello / Linux Polkit owner
//! confirmation on free submissions, symlink-safe bounded file staging, and strict
//! `https://app.visacli.sh` handoff URL verification.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::visa::{self, Command, Request};
use serde_json::{Value, json};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

use crate::{AppError, CloakRuntime, agent_home_policy, taskmarket_auth};

const ALLOWED_STATIC_VISA_URLS: &[&str] = &[
    "https://app.visacli.sh",
    "https://app.visacli.sh/docs/client-integrations",
    "https://app.visacli.sh/agents",
    "https://app.visacli.sh/wallet",
];

fn parse_action_command(action: &str) -> Result<Command, AppError> {
    match action {
        "state" => Ok(Command::State),
        "inspect" => Ok(Command::Inspect),
        "install" => Ok(Command::Install),
        "enable" => Ok(Command::Enable),
        "disable" => Ok(Command::Disable),
        "disconnect" => Ok(Command::Disconnect),
        "save" => Ok(Command::Save),
        "stage" | "stage_paths" => Ok(Command::Stage),
        "clear_files" | "clearFiles" => Ok(Command::ClearFiles),
        "compose" => Ok(Command::Compose),
        "review" => Ok(Command::Review),
        "connect" => Ok(Command::Connect),
        "refresh" => Ok(Command::Refresh),
        "find" => Ok(Command::Find),
        "include_all" | "includeAll" => Ok(Command::IncludeAll),
        "submit" => Ok(Command::Submit),
        "check" => Ok(Command::Check),
        "record_payout" | "recordPayout" => Ok(Command::RecordPayout),
        "dismiss_proposal" | "dismissProposal" => Ok(Command::DismissProposal),
        other => Err(AppError::InvalidInput(format!(
            "Unsupported Visa action '{other}'."
        ))),
    }
}

pub(crate) fn is_allowed_visa_external_url(url: &str, agent_connected: bool) -> bool {
    ALLOWED_STATIC_VISA_URLS.contains(&url.trim()) || visa::valid_handoff_url(url, agent_connected)
}

#[tauri::command]
pub async fn visa_action(
    action: String,
    params: Value,
    app: AppHandle,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let trimmed_action = action.trim();
    let command = parse_action_command(trimmed_action)?;
    if !matches!(command, Command::State | Command::Inspect) && window.label() != "main" {
        return Err(AppError::InvalidInput(
            "Visa actions are only permitted from the main Cloak window.".into(),
        ));
    }
    let cfg = runtime.door_state.config();
    let host_ctx = agent_home_policy::host_policy_context(&runtime, &cfg);
    let live_policy =
        agent_home_policy::observe_live_policy(&runtime.data_dir, &cfg, &host_ctx, Utc::now())
            .map_err(|e| AppError::Runtime(format!("Policy snapshot unavailable: {e}")))?;

    let mut obj = match params {
        Value::Object(map) => map,
        Value::Null => serde_json::Map::new(),
        _ => {
            return Err(AppError::InvalidInput(
                "Visa parameters must be a JSON object.".into(),
            ));
        }
    };
    let stage_paths: Option<Vec<PathBuf>> = if trimmed_action == "stage_paths" {
        let paths: Vec<String> = obj
            .remove("paths")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if paths.is_empty() {
            return Err(AppError::InvalidInput("Choose files to stage.".into()));
        }
        Some(paths.into_iter().map(PathBuf::from).collect())
    } else {
        None
    };

    let external = matches!(
        command,
        Command::Install
            | Command::Connect
            | Command::Refresh
            | Command::Find
            | Command::IncludeAll
            | Command::Submit
            | Command::Check
    );
    if external && !obj.contains_key("epoch") {
        obj.insert("epoch".into(), json!(visa::epoch()));
    }
    let cmd_value = serde_json::to_value(command).map_err(|e| AppError::Runtime(e.to_string()))?;
    let profile_value = serde_json::to_value(cfg.effective_security_profile())
        .map_err(|e| AppError::Runtime(e.to_string()))?;
    obj.insert("command".into(), cmd_value);
    obj.insert("profile".into(), profile_value);
    obj.insert("offline".into(), json!(cfg.offline_session_enforced));
    obj.insert("terms".into(), json!(cfg.wallet_terms_accepted()));
    if command == Command::Submit && !obj.contains_key("expectedPolicyEpoch") {
        obj.insert(
            "expectedPolicyEpoch".into(),
            json!(live_policy.policy_epoch),
        );
    }

    let mut request: Request = serde_json::from_value(Value::Object(obj))
        .map_err(|e| AppError::InvalidInput(format!("Invalid Visa request: {e}")))?;
    if let Some(paths) = stage_paths {
        let selections =
            tokio::task::spawn_blocking(move || visa::read_selections_from_paths(&paths))
                .await
                .map_err(|_| AppError::Runtime("Could not read selected files.".into()))?
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        request.files = Some(selections);
    }

    if command == Command::Submit {
        let task_title = request
            .task
            .as_ref()
            .map(|t| t.title.as_str())
            .unwrap_or("Visa bounty");
        let prompt = format!(
            "Publish draft for '{}' through Visa with a 0 OUSD fee limit (epoch {})",
            task_title, live_policy.policy_epoch
        );
        taskmarket_auth::verify_owner_and_recheck_epoch(&runtime, &app, &prompt, &live_policy)
            .await?;
    }

    let rt = Arc::clone(&runtime);
    let start_epoch = live_policy.policy_epoch;
    let allowed = move || {
        let live_cfg = rt.door_state.config();
        let profile_ok = live_cfg.effective_security_profile() == SecurityProfile::PrivateCloud
            && !live_cfg.offline_session_enforced;
        let epoch_ok = cloak_core::PolicyEpochStore::open(&rt.data_dir)
            .current(Utc::now())
            .ok()
            .flatten()
            .is_none_or(|snap| snap.policy_epoch == start_epoch);
        profile_ok && epoch_ok
    };
    let snapshot = visa::run_in(&runtime.data_dir, request, allowed)
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::Other {
                AppError::Runtime(err.to_string())
            } else {
                AppError::Runtime(
                    "Visa could not complete the request. Check Activity before continuing.".into(),
                )
            }
        })?;
    serde_json::to_value(snapshot).map_err(|e| AppError::Runtime(e.to_string()))
}

#[tauri::command]
pub fn visa_stop() -> Result<(), AppError> {
    visa::stop();
    Ok(())
}

#[tauri::command]
pub async fn open_visa_url(
    url: String,
    agent_connected: bool,
    window: WebviewWindow,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let trimmed_url = url.trim();
    let cfg = runtime.door_state.config();
    if window.label() != "main"
        || cfg.effective_security_profile() != SecurityProfile::PrivateCloud
        || cfg.offline_session_enforced
        || !is_allowed_visa_external_url(trimmed_url, agent_connected)
    {
        return Err(AppError::SecurityProfileBlocked(
            "This Visa link is unavailable under the current security settings.".into(),
        ));
    }
    window
        .opener()
        .open_url(trimmed_url, None::<&str>)
        .map_err(|_| {
            AppError::Runtime("Could not open the browser. Check your default browser.".into())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn external_url_allowlist_blocks_untrusted_origins() {
        assert!(is_allowed_visa_external_url(
            "https://app.visacli.sh/docs/client-integrations",
            false
        ));
        assert!(is_allowed_visa_external_url(
            "https://app.visacli.sh/connect/session-1",
            false
        ));
        assert!(!is_allowed_visa_external_url(
            "https://evil.example/connect/session-1",
            false
        ));
        assert!(!is_allowed_visa_external_url(
            "http://app.visacli.sh/wallet",
            true
        ));
    }

    #[test]
    fn stage_paths_rejects_hidden_and_oversized_files() {
        let dir = tempdir().unwrap();
        let hidden = dir.path().join(".env");
        std::fs::write(&hidden, b"SECRET=1").unwrap();
        assert!(read_stage_selections(&[hidden.to_string_lossy().into()]).is_err());

        let clean = dir.path().join("notes.txt");
        std::fs::write(&clean, b"Clean public summary").unwrap();
        let ok = read_stage_selections(&[clean.to_string_lossy().into()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0]["name"], "notes.txt");
        assert_eq!(ok[0]["mime"], "text/plain");
    }

    #[test]
    fn parse_action_command_maps_all_visa_actions() {
        assert_eq!(parse_action_command("state").unwrap(), Command::State);
        assert_eq!(parse_action_command("stage_paths").unwrap(), Command::Stage);
        assert_eq!(
            parse_action_command("dismiss_proposal").unwrap(),
            Command::DismissProposal
        );
        assert!(parse_action_command("unknown_cmd").is_err());
    }
}
