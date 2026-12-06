//! Opt-in NEAR AI Gateway trace export (`NearTraces.swift`, `NearTraceExporter.swift`, plan rows 26 & 76).
//!
//! Writes Letta Trajectory v1 JSON files (`<chat_id>.json`) atomically with owner-only
//! permissions into `<data_dir>/Traces/`. Never automatic: only chats explicitly exported
//! by the user are written to disk, and deleting a NEAR chat removes its exported trace.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use cloak_core::{make_owner_only_dir, write_owner_only_atomically};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::{AppError, CloakRuntime, sync_tray_and_emit};

/// One answered user/assistant exchange handed to `export_near_trace`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearTraceTurnInput {
    pub sent: String,
    pub answer: String,
}

/// Metadata for one exported trace file in `<data_dir>/Traces/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearTraceFileDto {
    pub chat_id: String,
    pub turn_count: usize,
    pub bytes: u64,
    pub exported_at: String,
}

/// Complete state of exported NEAR traces on this PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearTracesSnapshotDto {
    pub share_traces: bool,
    pub traces_dir: String,
    pub exported: Vec<NearTraceFileDto>,
}

/// The largest trace file read to count its turns.
const MAX_TRACE_READ_BYTES: u64 = 64 * 1024 * 1024;

pub fn traces_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("Traces")
}

/// Validates that `chat_id` is a canonical UUID so it can never escape `Traces/`.
fn trace_file_path(data_dir: &Path, chat_id: &str) -> Result<(Uuid, PathBuf), AppError> {
    let parsed = Uuid::parse_str(chat_id.trim())
        .map_err(|_| AppError::InvalidInput("This chat can't be exported.".to_string()))?;
    let name = format!("{}.json", parsed.to_string().to_lowercase());
    Ok((parsed, traces_dir(data_dir).join(name)))
}

/// Encodes answered NEAR turns as Letta Trajectory v1 JSON (`NearTraceExporter.swift:53`).
pub fn encode_letta_trajectory_v1(
    model: &str,
    created_ms: i64,
    turns: &[NearTraceTurnInput],
) -> Result<Vec<u8>, AppError> {
    let eligible: Vec<(&str, &str)> = turns
        .iter()
        .filter_map(|t| {
            let sent = t.sent.trim();
            let ans = t.answer.trim();
            (!sent.is_empty() && !ans.is_empty()).then_some((sent, ans))
        })
        .collect();
    if eligible.is_empty() {
        return Err(AppError::InvalidInput(
            "Wait for at least one reply before exporting this chat.".to_string(),
        ));
    }

    let base_secs = created_ms / 1000;
    let resolved_model = if model.trim().is_empty() {
        cloak_door::DEFAULT_NEAR_MODEL
    } else {
        model.trim()
    };

    let mut entries: Vec<serde_json::Map<String, Value>> = Vec::with_capacity(1 + eligible.len() * 2);
    let mut meta = serde_json::Map::new();
    meta.insert("model".to_string(), Value::String(resolved_model.to_string()));
    meta.insert("role".to_string(), Value::String("meta".to_string()));
    meta.insert("source".to_string(), Value::String("cloak".to_string()));
    entries.push(meta);

    let mut step: i64 = 0;
    for (sent, answer) in eligible {
        for (role, content) in [("user", sent), ("assistant", answer)] {
            let ts = Utc
                .timestamp_opt(base_secs.saturating_add(step), 0)
                .single()
                .unwrap_or_else(Utc::now)
                .to_rfc3339_opts(SecondsFormat::Secs, true);
            step += 1;
            let mut item = serde_json::Map::new();
            item.insert("content".to_string(), Value::String(content.to_string()));
            item.insert("role".to_string(), Value::String(role.to_string()));
            item.insert("timestamp".to_string(), Value::String(ts));
            entries.push(item);
        }
    }

    serde_json::to_vec_pretty(&entries).map_err(|e| AppError::Storage(e.to_string()))
}

fn scan_traces_dir(dir: &Path) -> Vec<NearTraceFileDto> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(uuid) = Uuid::parse_str(stem) else {
            continue;
        };
        // Only files Cloak wrote: a link in the folder is not followed.
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let bytes = meta.len();
        let exported_at = meta
            .modified()
            .ok()
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_default();
        let turn_count = (bytes <= MAX_TRACE_READ_BYTES)
            .then(|| fs::read(&path).ok())
            .flatten()
            .and_then(|raw| serde_json::from_slice::<Vec<Value>>(&raw).ok())
            .map(|items| {
                items
                    .iter()
                    .filter(|v| v.get("role").and_then(Value::as_str) == Some("assistant"))
                    .count()
            })
            .unwrap_or(0);
        out.push(NearTraceFileDto {
            chat_id: uuid.to_string().to_lowercase(),
            turn_count,
            bytes,
            exported_at,
        });
    }
    out.sort_by(|a, b| b.exported_at.cmp(&a.exported_at));
    out
}

pub fn read_traces_snapshot(runtime: &CloakRuntime) -> NearTracesSnapshotDto {
    let dir = traces_dir(&runtime.data_dir);
    NearTracesSnapshotDto {
        share_traces: runtime.door_state.config().near_share_traces,
        traces_dir: dir.display().to_string(),
        exported: scan_traces_dir(&dir),
    }
}

#[tauri::command]
pub async fn list_near_traces(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearTracesSnapshotDto, AppError> {
    Ok(read_traces_snapshot(&runtime))
}

#[tauri::command]
pub async fn export_near_trace(
    chat_id: String,
    model: String,
    created_ms: i64,
    turns: Vec<NearTraceTurnInput>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearTracesSnapshotDto, AppError> {
    let (_, path) = trace_file_path(&runtime.data_dir, &chat_id)?;
    let bytes = encode_letta_trajectory_v1(&model, created_ms, &turns)?;
    let dir = traces_dir(&runtime.data_dir);
    make_owner_only_dir(&dir)
        .map_err(|_| AppError::InvalidInput("Couldn't create the Traces folder. Check free space and try again.".to_string()))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|_| AppError::InvalidInput("Couldn't save the trace. Check free space and try again.".to_string()))?;

    // Exporting a trace turns opt-in sharing on if it was off (`NearTraces.swift:97`).
    if !runtime.door_state.config().near_share_traces {
        let updated = runtime.door_state.update_config(|cfg| {
            cfg.near_share_traces = true;
        });
        runtime.save_config_and_sync(&updated)?;
        let snapshot = runtime.snapshot();
        sync_tray_and_emit(&app, &snapshot);
    }
    Ok(read_traces_snapshot(&runtime))
}

#[tauri::command]
pub async fn remove_near_trace(
    chat_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearTracesSnapshotDto, AppError> {
    let (_, path) = trace_file_path(&runtime.data_dir, &chat_id)?;
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|_| AppError::InvalidInput("Couldn't remove the exported trace.".to_string()))?;
    }
    Ok(read_traces_snapshot(&runtime))
}

#[tauri::command]
pub async fn set_near_share_traces(
    enabled: bool,
    delete_files: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearTracesSnapshotDto, AppError> {
    let dir = traces_dir(&runtime.data_dir);
    if enabled {
        make_owner_only_dir(&dir).map_err(|_| {
            AppError::InvalidInput(
                "Couldn't create the Traces folder. Check free space and try again.".to_string(),
            )
        })?;
    } else if delete_files && dir.exists() {
        let entries = fs::read_dir(&dir)
            .map_err(|_| AppError::InvalidInput("Couldn't remove some exported traces.".to_string()))?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                fs::remove_file(&p).map_err(|_| {
                    AppError::InvalidInput("Couldn't remove some exported traces.".to_string())
                })?;
            }
        }
    }
    let updated = runtime.door_state.update_config(|cfg| {
        cfg.near_share_traces = enabled;
    });
    runtime.save_config_and_sync(&updated)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(read_traces_snapshot(&runtime))
}

#[tauri::command]
pub async fn open_near_traces_folder(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let dir = traces_dir(&runtime.data_dir);
    make_owner_only_dir(&dir)
        .map_err(|_| AppError::InvalidInput("Couldn't open the Traces folder.".to_string()))?;
    open_folder_in_os(&dir)
}

pub fn open_folder_in_os(dir: &Path) -> Result<(), AppError> {
    #[cfg(windows)]
    let status = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(dir).spawn();
    status
        .map(|_| ())
        .map_err(|_| AppError::InvalidInput("Couldn't open the folder.".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_letta_trajectory_v1_with_monotonic_timestamps_and_blocks_traversal() {
        let dir = tempfile::tempdir().unwrap();
        assert!(trace_file_path(dir.path(), "../../etc/passwd").is_err());

        let bytes = encode_letta_trajectory_v1(
            "deepseek-ai/DeepSeek-V3.1",
            1_700_000_000_000,
            &[
                NearTraceTurnInput {
                    sent: "Hello".into(),
                    answer: "Hi there".into(),
                },
                NearTraceTurnInput {
                    sent: "   ".into(),
                    answer: "skipped".into(),
                },
            ],
        )
        .unwrap();
        let arr: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["role"], "meta");
        assert_eq!(arr[0]["source"], "cloak");
        assert_eq!(arr[1]["role"], "user");
        assert_eq!(arr[2]["role"], "assistant");
        assert!(arr[1]["timestamp"].as_str().unwrap() < arr[2]["timestamp"].as_str().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn trace_list_reads_only_files_cloak_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let traces = traces_dir(dir.path());
        fs::create_dir_all(&traces).unwrap();
        let outside = dir.path().join("outside.json");
        fs::write(&outside, r#"[{"role":"assistant","content":"private"}]"#).unwrap();
        let linked = Uuid::new_v4();
        std::os::unix::fs::symlink(&outside, traces.join(format!("{linked}.json"))).unwrap();
        fs::write(traces.join("notes.json"), "[]").unwrap();
        let (written, path) = trace_file_path(dir.path(), &Uuid::new_v4().to_string()).unwrap();
        let bytes = encode_letta_trajectory_v1(
            "",
            0,
            &[NearTraceTurnInput {
                sent: "Hi".into(),
                answer: "Hello".into(),
            }],
        )
        .unwrap();
        write_owner_only_atomically(&path, &bytes).unwrap();

        let listed = scan_traces_dir(&traces);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].chat_id, written.to_string());
        assert_eq!(listed[0].turn_count, 1);
        assert_eq!(
            fs::read_to_string(&outside).unwrap(),
            r#"[{"role":"assistant","content":"private"}]"#
        );
    }
}
