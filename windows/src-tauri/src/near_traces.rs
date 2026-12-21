//! Opt-in NEAR AI Gateway trace export: writes Letta Trajectory v1 JSON files atomically
//! with owner-only permissions into `<data_dir>/Traces/`.

use std::{fs, path::{Path, PathBuf}, sync::Arc};
use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use cloak_core::{
    CloakConfig, PrivacyShield, RedactionMap, make_owner_only_dir,
    storage::reject_symlink_path, write_owner_only_atomically,
};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;
use crate::{AppError, CloakRuntime, platform_io, sync_tray_and_emit};

camel_struct!(@de pub struct NearTraceTurnInput { pub sent: String, pub answer: String });
camel_struct!(pub struct NearTraceFileDto { pub chat_id: String, pub turn_count: usize, pub bytes: u64, pub exported_at: String });
camel_struct!(pub struct NearTracesSnapshotDto { pub share_traces: bool, pub traces_dir: String, pub exported: Vec<NearTraceFileDto> });

const MAX_TRACE_READ_BYTES: u64 = 64 * 1024 * 1024;
fn inv(msg: &str) -> AppError { AppError::InvalidInput(msg.into()) }
pub fn traces_dir(data_dir: &Path) -> PathBuf { data_dir.join("Traces") }

fn trace_file_path(data_dir: &Path, chat_id: &str) -> Result<(Uuid, PathBuf), AppError> {
    let parsed = Uuid::parse_str(chat_id.trim()).map_err(|_| inv("This chat can't be exported."))?;
    Ok((parsed, traces_dir(data_dir).join(format!("{}.json", parsed.to_string().to_lowercase()))))
}

pub fn encode_letta_trajectory_v1(model: &str, created_ms: i64, turns: &[NearTraceTurnInput]) -> Result<Vec<u8>, AppError> {
    let eligible: Vec<_> = turns.iter().filter_map(|t| {
        let (s, a) = (t.sent.trim(), t.answer.trim());
        (!s.is_empty() && !a.is_empty()).then_some((s, a))
    }).collect();
    if eligible.is_empty() { return Err(inv("Wait for at least one reply before exporting this chat.")); }
    let (base_secs, resolved_model) = (created_ms / 1000, if model.trim().is_empty() { cloak_door::DEFAULT_NEAR_MODEL } else { model.trim() });
    let mut entries = Vec::with_capacity(1 + eligible.len() * 2);
    entries.push(serde_json::json!({ "model": resolved_model, "role": "meta", "source": "cloak" }));
    let mut step = 0i64;
    for (sent, answer) in eligible {
        for (role, content) in [("user", sent), ("assistant", answer)] {
            let ts = Utc.timestamp_opt(base_secs.saturating_add(step), 0).single().unwrap_or_else(Utc::now).to_rfc3339_opts(SecondsFormat::Secs, true);
            step += 1;
            entries.push(serde_json::json!({ "content": content, "role": role, "timestamp": ts }));
        }
    }
    serde_json::to_vec_pretty(&entries).map_err(|e| AppError::Storage(e.to_string()))
}

fn encode_protected_trace(
    model: &str,
    created_ms: i64,
    turns: &[NearTraceTurnInput],
    cfg: &CloakConfig,
) -> Result<Vec<u8>, AppError> {
    let raw = encode_letta_trajectory_v1(model, created_ms, turns)?;
    let records: Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::Storage(e.to_string()))?;
    let input = serde_json::to_vec(&serde_json::json!({ "messages": records }))
        .map_err(|e| AppError::Storage(e.to_string()))?;
    // Saved chats hold display text (including restored aliases). Mask both sides again before export.
    let mut policy = cfg.privacy_shield_policy();
    policy.block_secrets = true;
    policy.mask_entities = true;
    policy.neural_pii = false;
    let masked = PrivacyShield::protect_request_json(&input, &mut RedactionMap::new(), &policy)
        .map_err(|_| inv("Privacy Shield blocked this export. Review the chat and try again."))?;
    let output: Value = serde_json::from_slice(&masked.data)
        .map_err(|e| AppError::Storage(e.to_string()))?;
    let bytes = serde_json::to_vec_pretty(&output["messages"])
        .map_err(|e| AppError::Storage(e.to_string()))?;
    if bytes.len() as u64 > MAX_TRACE_READ_BYTES {
        return Err(inv("This trace exceeds 64 MB. Choose a shorter chat."));
    }
    Ok(bytes)
}

pub fn remove_exported_trace_if_present(data_dir: &Path, chat_id: &str) {
    let Ok((_, path)) = trace_file_path(data_dir, chat_id) else { return };
    if reject_symlink_path(&path).is_err() { return; }
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        let _ = fs::remove_file(&path);
    }
}

pub fn remove_all_exported_traces_if_present(data_dir: &Path) {
    let dir = traces_dir(data_dir);
    if reject_symlink_path(&dir).is_err() { return; }
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_uuid_json = path.extension().and_then(|e| e.to_str()) == Some("json")
            && path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()).is_some();
        if is_uuid_json && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn scan_traces_dir(dir: &Path) -> Vec<NearTraceFileDto> {
    if reject_symlink_path(dir).is_err() { return Vec::new(); }
    let mut out: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") { return None; }
        let uuid = path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok())?;
        let meta = fs::symlink_metadata(&path).ok().filter(|m| m.file_type().is_file())?;
        let bytes = meta.len();
        let exported_at = meta.modified().ok().map(|t| DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Secs, true)).unwrap_or_default();
        let turn_count = (bytes <= MAX_TRACE_READ_BYTES).then(|| platform_io::read_json::<Vec<Value>>(&path)).flatten()
            .map_or(0, |items| items.iter().filter(|v| v.get("role").and_then(Value::as_str) == Some("assistant")).count());
        Some(NearTraceFileDto { chat_id: uuid.to_string().to_lowercase(), turn_count, bytes, exported_at })
    }).collect();
    out.sort_by(|a, b| platform_io::cmp_rfc3339_desc(&a.exported_at, &b.exported_at));
    out
}

pub fn read_traces_snapshot(runtime: &CloakRuntime) -> NearTracesSnapshotDto {
    let dir = traces_dir(&runtime.data_dir);
    NearTracesSnapshotDto { share_traces: runtime.door_state.config().near_share_traces, traces_dir: dir.display().to_string(), exported: scan_traces_dir(&dir) }
}

fn save_share_flag(app: &AppHandle, runtime: &CloakRuntime, enabled: bool) -> Result<(), AppError> {
    let updated = runtime.door_state.update_config(|cfg| cfg.near_share_traces = enabled);
    runtime.save_config_and_sync(&updated)?;
    sync_tray_and_emit(app, &runtime.snapshot());
    Ok(())
}

tauri_rt_cmd!(pub list_near_traces() -> NearTracesSnapshotDto, |rt| Ok(read_traces_snapshot(rt)));
tauri_rt_cmd!(pub remove_near_trace(chat_id: String) -> NearTracesSnapshotDto, |rt| {
    let (_, path) = trace_file_path(&rt.data_dir, &chat_id)?;
    reject_symlink_path(&path).map_err(|_| inv("Couldn't remove the exported trace."))?;
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        fs::remove_file(&path).map_err(|_| inv("Couldn't remove the exported trace."))?;
    }
    Ok(read_traces_snapshot(rt))
});
tauri_rt_cmd!(pub open_near_traces_folder() -> (), |rt| {
    let dir = traces_dir(&rt.data_dir);
    reject_symlink_path(&dir).map_err(|_| inv("Couldn't open the Traces folder."))?;
    make_owner_only_dir(&dir).map_err(|_| inv("Couldn't open the Traces folder."))?;
    platform_io::open_folder_in_os(&dir)
});

#[tauri::command]
pub async fn export_near_trace(
    chat_id: String, model: String, created_ms: i64, turns: Vec<NearTraceTurnInput>,
    app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearTracesSnapshotDto, AppError> {
    let dir = traces_dir(&runtime.data_dir);
    let (_, path) = trace_file_path(&runtime.data_dir, &chat_id)?;
    reject_symlink_path(&dir).map_err(|_| inv("Couldn't create the Traces folder. Check free space and try again."))?;
    reject_symlink_path(&path).map_err(|_| inv("Couldn't save the trace. Check free space and try again."))?;
    let cfg = runtime.door_state.config();
    let bytes = encode_protected_trace(&model, created_ms, &turns, &cfg)?;
    make_owner_only_dir(&dir).map_err(|_| inv("Couldn't create the Traces folder. Check free space and try again."))?;
    write_owner_only_atomically(&path, &bytes).map_err(|_| inv("Couldn't save the trace. Check free space and try again."))?;
    if !cfg.near_share_traces { save_share_flag(&app, &runtime, true)?; }
    Ok(read_traces_snapshot(&runtime))
}

#[tauri::command]
pub async fn set_near_share_traces(enabled: bool, delete_files: bool, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<NearTracesSnapshotDto, AppError> {
    let dir = traces_dir(&runtime.data_dir);
    if enabled {
        reject_symlink_path(&dir).map_err(|_| inv("Couldn't create the Traces folder. Check free space and try again."))?;
        make_owner_only_dir(&dir).map_err(|_| inv("Couldn't create the Traces folder. Check free space and try again."))?;
    } else if delete_files && dir.exists() {
        let rm_err = |_| inv("Couldn't remove some exported traces.");
        reject_symlink_path(&dir).map_err(rm_err)?;
        for p in fs::read_dir(&dir).map_err(rm_err)?.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json")) {
            if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file()) {
                fs::remove_file(&p).map_err(rm_err)?;
            }
        }
    }
    save_share_flag(&app, &runtime, enabled)?;
    Ok(read_traces_snapshot(&runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_letta_trajectory_v1_with_monotonic_timestamps_and_blocks_traversal() {
        let dir = tempfile::tempdir().unwrap();
        assert!(trace_file_path(dir.path(), "../../etc/passwd").is_err());
        let bytes = encode_letta_trajectory_v1("deepseek-ai/DeepSeek-V3.1", 1_700_000_000_000, &[
            NearTraceTurnInput { sent: "Hello".into(), answer: "Hi there".into() },
            NearTraceTurnInput { sent: "   ".into(), answer: "skipped".into() },
        ]).unwrap();
        let arr: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!((arr.len(), arr[0]["role"].as_str(), arr[0]["source"].as_str(), arr[1]["role"].as_str(), arr[2]["role"].as_str()),
            (3, Some("meta"), Some("cloak"), Some("user"), Some("assistant")));
        assert!(arr[1]["timestamp"].as_str().unwrap() < arr[2]["timestamp"].as_str().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn trace_list_reads_only_files_cloak_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let (traces, outside) = (traces_dir(dir.path()), dir.path().join("outside.json"));
        fs::create_dir_all(&traces).unwrap();
        fs::write(&outside, r#"[{"role":"assistant","content":"private"}]"#).unwrap();
        std::os::unix::fs::symlink(&outside, traces.join(format!("{}.json", Uuid::new_v4()))).unwrap();
        fs::write(traces.join("notes.json"), "[]").unwrap();
        let (written, path) = trace_file_path(dir.path(), &Uuid::new_v4().to_string()).unwrap();
        write_owner_only_atomically(&path, &encode_letta_trajectory_v1("", 0, &[NearTraceTurnInput { sent: "Hi".into(), answer: "Hello".into() }]).unwrap()).unwrap();
        let listed = scan_traces_dir(&traces);
        assert_eq!((listed.len(), listed[0].chat_id.as_str(), listed[0].turn_count), (1, written.to_string().as_str(), 1));
        assert_eq!(fs::read_to_string(&outside).unwrap(), r#"[{"role":"assistant","content":"private"}]"#);
    }
}
