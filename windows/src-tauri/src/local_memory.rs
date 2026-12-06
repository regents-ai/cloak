//! Local AI memory (`USER.md` & `MEMORY.md`, `~/.hermes` sync) and basic PC snapshot
//! (`CloakChat/LocalContext.swift`, plan rows 57 & 58).
//!
//! Strictly Local AI only: never read or injected into any cloud request.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::Local;
use cloak_core::{
    CloakConfig, detect_system_memory_gib, make_owner_only_dir, user_home_dir,
    write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::near_traces::open_folder_in_os;
use crate::{AppError, CloakRuntime, sync_tray_and_emit};

/// Hard character limits matching `LocalMemoryStore` (`LocalContext.swift:22`).
pub const USER_MEMORY_LIMIT: usize = 1_375;
pub const MEMORY_LIMIT: usize = 2_200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemorySnapshotDto {
    pub user_md: String,
    pub memory_md: String,
    pub user_limit: usize,
    pub memory_limit: usize,
    pub has_hermes_memories: bool,
    pub memories_dir: String,
    pub use_memory: bool,
    pub sync_hermes: bool,
    pub share_machine_info: bool,
}

pub fn memories_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("memories")
}

pub fn hermes_memories_dir() -> Option<PathBuf> {
    user_home_dir().map(|h| h.join(".hermes").join("memories"))
}

fn clamp_chars(raw: &str, limit: usize) -> String {
    raw.chars().take(limit).collect()
}

fn read_text_with_mtime(path: &Path) -> Option<(String, Option<SystemTime>)> {
    let text = fs::read_to_string(path).ok()?;
    let mtime = fs::metadata(path).ok().and_then(|m| m.modified().ok());
    Some((text, mtime))
}

fn load_one_file(local_dir: &Path, hermes_dir: Option<&Path>, name: &str, limit: usize, sync_hermes: bool) -> String {
    let local = read_text_with_mtime(&local_dir.join(name));
    let hermes = if sync_hermes {
        hermes_dir.and_then(|dir| read_text_with_mtime(&dir.join(name)))
    } else {
        None
    };

    let chosen = match (local, hermes) {
        (Some((l_txt, l_mt)), Some((h_txt, h_mt))) if !h_txt.trim().is_empty() => {
            if l_txt.trim().is_empty() || h_mt > l_mt {
                h_txt
            } else {
                l_txt
            }
        }
        (None, Some((h_txt, _))) if !h_txt.trim().is_empty() => h_txt,
        (Some((l_txt, _)), _) => l_txt,
        _ => String::new(),
    };
    clamp_chars(&chosen, limit)
}

fn has_hermes_files(hermes_dir: Option<&Path>) -> bool {
    let Some(dir) = hermes_dir else {
        return false;
    };
    ["USER.md", "MEMORY.md"].iter().any(|name| {
        fs::read_to_string(dir.join(name))
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    })
}

/// Basic PC info shared strictly with Local AI when `local_share_machine_info` is enabled.
/// Never includes serial numbers, UUIDs, usernames, hostnames, or network addresses.
pub fn pc_snapshot_block() -> String {
    let now = Local::now().format("%A, %Y-%m-%d %H:%M %Z").to_string();
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let ram_line = detect_system_memory_gib()
        .map(|gb| format!("Memory: {gb} GB RAM\n"))
        .unwrap_or_default();
    format!(
        "## This PC\nCurrent local time: {now}\nOS: {os} ({arch})\nCPU cores: {cores}\n{ram_line}"
    )
    .trim_end()
    .to_string()
}

/// Assembles local-only context block (active project notes, basic PC info, USER.md, MEMORY.md).
/// MUST ONLY be called for `DoorRoute::Local` turns — never for cloud turns.
pub fn build_local_context_prefix(data_dir: &Path, cfg: &CloakConfig) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(block) = cfg.active_project().and_then(|p| p.local_context_block()) {
        sections.push(block);
    }
    if cfg.local_share_machine_info {
        sections.push(pc_snapshot_block());
    }
    if cfg.local_use_memory {
        let local_dir = memories_dir(data_dir);
        let hermes = hermes_memories_dir();
        let user_md = load_one_file(
            &local_dir,
            hermes.as_deref(),
            "USER.md",
            USER_MEMORY_LIMIT,
            cfg.local_sync_hermes_memory,
        );
        let memory_md = load_one_file(
            &local_dir,
            hermes.as_deref(),
            "MEMORY.md",
            MEMORY_LIMIT,
            cfg.local_sync_hermes_memory,
        );
        if !user_md.trim().is_empty() {
            sections.push(format!("## User Profile (USER.md)\n{}", user_md.trim()));
        }
        if !memory_md.trim().is_empty() {
            sections.push(format!("## Local Memory (MEMORY.md)\n{}", memory_md.trim()));
        }
    }
    if sections.is_empty() {
        return None;
    }
    Some(format!(
        "[Local Context — stays strictly on this PC; use when relevant to answer the user's request]\n{}\n[/Local Context]",
        sections.join("\n\n")
    ))
}

fn snapshot_from_disk(data_dir: &Path, cfg: &CloakConfig) -> LocalMemorySnapshotDto {
    let local_dir = memories_dir(data_dir);
    let hermes = hermes_memories_dir();
    LocalMemorySnapshotDto {
        user_md: load_one_file(
            &local_dir,
            hermes.as_deref(),
            "USER.md",
            USER_MEMORY_LIMIT,
            cfg.local_sync_hermes_memory,
        ),
        memory_md: load_one_file(
            &local_dir,
            hermes.as_deref(),
            "MEMORY.md",
            MEMORY_LIMIT,
            cfg.local_sync_hermes_memory,
        ),
        user_limit: USER_MEMORY_LIMIT,
        memory_limit: MEMORY_LIMIT,
        has_hermes_memories: has_hermes_files(hermes.as_deref()),
        memories_dir: local_dir.display().to_string(),
        use_memory: cfg.local_use_memory,
        sync_hermes: cfg.local_sync_hermes_memory,
        share_machine_info: cfg.local_share_machine_info,
    }
}

#[tauri::command]
pub async fn read_local_memory(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<LocalMemorySnapshotDto, AppError> {
    let cfg = runtime.door_state.config();
    Ok(snapshot_from_disk(&runtime.data_dir, &cfg))
}

#[tauri::command]
pub async fn save_local_memory(
    user_md: String,
    memory_md: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<LocalMemorySnapshotDto, AppError> {
    let cfg = runtime.door_state.config();
    let clamped_user = clamp_chars(&user_md, USER_MEMORY_LIMIT);
    let clamped_mem = clamp_chars(&memory_md, MEMORY_LIMIT);
    let local_dir = memories_dir(&runtime.data_dir);
    make_owner_only_dir(&local_dir).map_err(|e| AppError::Storage(e.to_string()))?;
    write_owner_only_atomically(&local_dir.join("USER.md"), clamped_user.as_bytes())
        .map_err(|e| AppError::Storage(e.to_string()))?;
    write_owner_only_atomically(&local_dir.join("MEMORY.md"), clamped_mem.as_bytes())
        .map_err(|e| AppError::Storage(e.to_string()))?;

    if cfg.local_sync_hermes_memory
        && let Some(hdir) = hermes_memories_dir()
    {
        make_owner_only_dir(&hdir).map_err(|e| AppError::Storage(e.to_string()))?;
        write_owner_only_atomically(&hdir.join("USER.md"), clamped_user.as_bytes())
            .map_err(|e| AppError::Storage(e.to_string()))?;
        write_owner_only_atomically(&hdir.join("MEMORY.md"), clamped_mem.as_bytes())
            .map_err(|e| AppError::Storage(e.to_string()))?;
    }
    Ok(snapshot_from_disk(&runtime.data_dir, &cfg))
}

#[tauri::command]
pub async fn import_hermes_memory(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<LocalMemorySnapshotDto, AppError> {
    let Some(hdir) = hermes_memories_dir() else {
        return Err(AppError::NotFound("No ~/.hermes folder found.".to_string()));
    };
    if !has_hermes_files(Some(&hdir)) {
        return Err(AppError::NotFound("No Hermes files found.".to_string()));
    }
    let user_md = fs::read_to_string(hdir.join("USER.md")).unwrap_or_default();
    let memory_md = fs::read_to_string(hdir.join("MEMORY.md")).unwrap_or_default();
    let local_dir = memories_dir(&runtime.data_dir);
    make_owner_only_dir(&local_dir).map_err(|e| AppError::Storage(e.to_string()))?;
    if !user_md.trim().is_empty() {
        write_owner_only_atomically(
            &local_dir.join("USER.md"),
            clamp_chars(&user_md, USER_MEMORY_LIMIT).as_bytes(),
        )
        .map_err(|e| AppError::Storage(e.to_string()))?;
    }
    if !memory_md.trim().is_empty() {
        write_owner_only_atomically(
            &local_dir.join("MEMORY.md"),
            clamp_chars(&memory_md, MEMORY_LIMIT).as_bytes(),
        )
        .map_err(|e| AppError::Storage(e.to_string()))?;
    }
    let cfg = runtime.door_state.config();
    Ok(snapshot_from_disk(&runtime.data_dir, &cfg))
}

#[tauri::command]
pub async fn open_local_memory_folder(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let dir = memories_dir(&runtime.data_dir);
    make_owner_only_dir(&dir).map_err(|e| AppError::Storage(e.to_string()))?;
    open_folder_in_os(&dir)
}

#[tauri::command]
pub async fn set_local_context_settings(
    use_memory: Option<bool>,
    sync_hermes: Option<bool>,
    share_machine_info: Option<bool>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<crate::contract::AppStateSnapshot, AppError> {
    let updated = runtime.door_state.update_config(|cfg| {
        if let Some(v) = use_memory {
            cfg.local_use_memory = v;
        }
        if let Some(v) = sync_hermes {
            cfg.local_sync_hermes_memory = v;
        }
        if let Some(v) = share_machine_info {
            cfg.local_share_machine_info = v;
        }
    });
    runtime.save_config_and_sync(&updated)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_memory_files_and_builds_local_context_without_cloud_leak() {
        let dir = tempfile::tempdir().unwrap();
        let mdir = memories_dir(dir.path());
        fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("USER.md"), "x".repeat(USER_MEMORY_LIMIT + 50)).unwrap();
        fs::write(mdir.join("MEMORY.md"), "Remember Q4 goals").unwrap();

        let mut cfg = CloakConfig::default();
        assert!(build_local_context_prefix(dir.path(), &cfg).is_none());

        cfg.local_use_memory = true;
        cfg.local_share_machine_info = true;
        let block = build_local_context_prefix(dir.path(), &cfg).unwrap();
        assert!(block.contains("## This PC"));
        assert!(block.contains("## User Profile (USER.md)"));
        assert!(block.contains("Remember Q4 goals"));
        assert_eq!(
            load_one_file(&mdir, None, "USER.md", USER_MEMORY_LIMIT, false)
                .chars()
                .count(),
            USER_MEMORY_LIMIT
        );
    }
}
