//! Local AI memory (`USER.md` & `MEMORY.md`, `~/.hermes` sync) and basic PC snapshot
//! (`CloakChat/LocalContext.swift`, plan rows 57 & 58).
//!
//! Strictly Local AI only: never read or injected into any cloud request.

use std::fs::{self, File};
use std::io::Read;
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

/// The first `limit` characters of a memory file and when it last changed. Only a plain
/// file is read, never a link or a device, and never more bytes than `limit` characters
/// can take, so a file put in the memory folders cannot pull another file or a huge one in.
fn read_memory_file(path: &Path, limit: usize) -> Option<(String, Option<SystemTime>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take((limit * 4) as u64).read_to_end(&mut bytes))
        .ok()?;
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        // A cut through the last character is not an encoding error.
        Err(err) if err.utf8_error().error_len().is_none() => {
            let valid = err.utf8_error().valid_up_to();
            let mut bytes = err.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()?
        }
        Err(_) => return None,
    };
    Some((clamp_chars(&text, limit), meta.modified().ok()))
}

fn load_one_file(local_dir: &Path, hermes_dir: Option<&Path>, name: &str, limit: usize, sync_hermes: bool) -> String {
    let local = read_memory_file(&local_dir.join(name), limit);
    let hermes = if sync_hermes {
        hermes_dir.and_then(|dir| read_memory_file(&dir.join(name), limit))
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
    [("USER.md", USER_MEMORY_LIMIT), ("MEMORY.md", MEMORY_LIMIT)]
        .iter()
        .any(|(name, limit)| {
            read_memory_file(&dir.join(name), *limit).is_some_and(|(text, _)| !text.trim().is_empty())
        })
}

/// What Windows says about this PC, for [`pc_snapshot_block`]: read from the registry's
/// description of the hardware and of Windows, and from the system drive.
#[cfg(windows)]
mod pc {
    use crate::win_registry::{Hive, read_text, wide};

    fn described(key: &str, name: &str) -> Option<String> {
        read_text(Hive::LocalMachine, key, name)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    }

    /// Windows' name for the time zone, such as "W. Europe Standard Time".
    pub fn zone() -> Option<String> {
        described(
            r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation",
            "TimeZoneKeyName",
        )
    }

    /// The maker and the model, as the PC's firmware states them.
    pub fn model() -> Option<String> {
        const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
        let parts: Vec<String> = ["SystemManufacturer", "SystemProductName"]
            .into_iter()
            .filter_map(|name| described(BIOS, name))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// The chip's own name, or its type when Windows does not give one.
    pub fn chip() -> String {
        described(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
    }

    /// Windows' edition, release and build, such as "Windows 11 Pro 24H2 (build 26100)".
    pub fn system() -> String {
        const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let build = described(VERSION, "CurrentBuild");
        let mut name = described(VERSION, "ProductName").unwrap_or_else(|| "Windows".to_string());
        // Windows 11 still calls itself Windows 10 here; it starts at build 22000.
        let eleven = build
            .as_deref()
            .and_then(|build| build.parse::<u32>().ok())
            .is_some_and(|build| build >= 22_000);
        if eleven && name.starts_with("Windows 10") {
            name = name.replacen("Windows 10", "Windows 11", 1);
        }
        if let Some(release) = described(VERSION, "DisplayVersion") {
            name = format!("{name} {release}");
        }
        match build {
            Some(build) => format!("{name} (build {build})"),
            None => name,
        }
    }

    /// Free space on the drive Windows is on, in GB as the Mac counts them.
    pub fn free_disk_gb() -> Option<u64> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let root = wide(&format!("{drive}\\"));
        let mut free = 0u64;
        // SAFETY: `root` ends in a zero and `free` outlives the call; the other two
        // answers are not asked for.
        let answered = unsafe {
            GetDiskFreeSpaceExW(
                root.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (answered != 0).then_some(free / 1_000_000_000)
    }
}

/// Off Windows there is no registry to ask, so the block says what Rust knows.
#[cfg(not(windows))]
mod pc {
    pub fn zone() -> Option<String> {
        None
    }

    pub fn model() -> Option<String> {
        None
    }

    pub fn chip() -> String {
        std::env::consts::ARCH.to_string()
    }

    pub fn system() -> String {
        std::env::consts::OS.to_string()
    }

    pub fn free_disk_gb() -> Option<u64> {
        None
    }
}

/// Basic PC info shared strictly with Local AI when `local_share_machine_info` is enabled,
/// in the lines the Mac gives (`MacSnapshot.current`, `LocalContext.swift:157`): the
/// time and its zone, the PC's model, the chip and its cores, memory, Windows' version
/// and free disk space.
/// Never includes serial numbers, UUIDs, usernames, hostnames, or network addresses.
pub fn pc_snapshot_block() -> String {
    let now = Local::now().format("%A, %Y-%m-%d %H:%M %Z").to_string();
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut lines = vec![match pc::zone() {
        Some(zone) => format!("Current local time: {now} ({zone})"),
        None => format!("Current local time: {now}"),
    }];
    lines.extend(pc::model().map(|model| format!("PC model: {model}")));
    lines.push(format!("CPU: {} ({cores} cores)", pc::chip()));
    lines.extend(detect_system_memory_gib().map(|gb| format!("Memory: {gb} GB RAM")));
    lines.push(format!("OS: {}", pc::system()));
    lines.extend(pc::free_disk_gb().map(|gb| format!("Available disk space: {gb} GB")));
    format!("## This PC\n{}", lines.join("\n"))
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
    if cfg.local_use_ai_profile
        && let Some(profile_block) = cloak_core::AiProfileStore::open(data_dir).local_prompt_block()
    {
        sections.push(profile_block);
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

fn couldnt_save() -> AppError {
    AppError::InvalidInput("Couldn't save".to_string())
}

/// Writes both memory files into `dir`, each replaced whole and owner-only. A link in
/// place of a file is replaced by the file, so a write never lands outside `dir`.
fn write_memory_files(dir: &Path, user_md: &str, memory_md: &str) -> Result<(), AppError> {
    make_owner_only_dir(dir).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("USER.md"), user_md.as_bytes()).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("MEMORY.md"), memory_md.as_bytes())
        .map_err(|_| couldnt_save())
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
    write_memory_files(&local_dir, &clamped_user, &clamped_mem)?;
    if cfg.local_sync_hermes_memory
        && let Some(hdir) = hermes_memories_dir()
    {
        write_memory_files(&hdir, &clamped_user, &clamped_mem)?;
    }
    Ok(snapshot_from_disk(&runtime.data_dir, &cfg))
}

#[tauri::command]
pub async fn import_hermes_memory(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<LocalMemorySnapshotDto, AppError> {
    let no_files = || AppError::InvalidInput("No Hermes files found".to_string());
    let hdir = hermes_memories_dir().ok_or_else(no_files)?;
    if !has_hermes_files(Some(&hdir)) {
        return Err(no_files());
    }
    let local_dir = memories_dir(&runtime.data_dir);
    make_owner_only_dir(&local_dir).map_err(|_| couldnt_save())?;
    for (name, limit) in [("USER.md", USER_MEMORY_LIMIT), ("MEMORY.md", MEMORY_LIMIT)] {
        if let Some((text, _)) = read_memory_file(&hdir.join(name), limit)
            && !text.trim().is_empty()
        {
            write_owner_only_atomically(&local_dir.join(name), text.as_bytes())
                .map_err(|_| couldnt_save())?;
        }
    }
    let cfg = runtime.door_state.config();
    Ok(snapshot_from_disk(&runtime.data_dir, &cfg))
}

#[tauri::command]
pub async fn open_local_memory_folder(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let dir = memories_dir(&runtime.data_dir);
    make_owner_only_dir(&dir)
        .map_err(|_| AppError::InvalidInput("Couldn't open the folder.".to_string()))?;
    open_folder_in_os(&dir)
}

pub fn read_memory_pair(data_dir: &Path, cfg: &CloakConfig) -> (String, String) {
    let snap = snapshot_from_disk(data_dir, cfg);
    (snap.user_md, snap.memory_md)
}

pub fn write_memory_pair(
    data_dir: &Path,
    cfg: &CloakConfig,
    user_md: &str,
    memory_md: &str,
) -> Result<(), AppError> {
    let clamped_user = clamp_chars(user_md, USER_MEMORY_LIMIT);
    let clamped_mem = clamp_chars(memory_md, MEMORY_LIMIT);
    let local_dir = memories_dir(data_dir);
    write_memory_files(&local_dir, &clamped_user, &clamped_mem)?;
    if cfg.local_sync_hermes_memory
        && let Some(hdir) = hermes_memories_dir()
    {
        write_memory_files(&hdir, &clamped_user, &clamped_mem)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn set_local_context_settings(
    use_memory: Option<bool>,
    sync_hermes: Option<bool>,
    share_machine_info: Option<bool>,
    use_ai_profile: Option<bool>,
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
        if let Some(v) = use_ai_profile {
            cfg.local_use_ai_profile = v;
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

    #[cfg(unix)]
    #[test]
    fn memory_files_never_follow_links_or_read_past_their_limit() {
        let dir = tempfile::tempdir().unwrap();
        let local = memories_dir(dir.path());
        let hermes = dir.path().join(".hermes").join("memories");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&hermes).unwrap();
        let outside = dir.path().join("id_ed25519");
        fs::write(&outside, "PRIVATE KEY").unwrap();
        std::os::unix::fs::symlink(&outside, hermes.join("USER.md")).unwrap();
        std::os::unix::fs::symlink(&outside, local.join("MEMORY.md")).unwrap();
        fs::write(local.join("USER.md"), "é".repeat(USER_MEMORY_LIMIT * 3)).unwrap();

        assert!(!has_hermes_files(Some(&hermes)));
        let user = load_one_file(&local, Some(&hermes), "USER.md", USER_MEMORY_LIMIT, true);
        assert_eq!(user.chars().count(), USER_MEMORY_LIMIT);
        assert!(load_one_file(&local, Some(&hermes), "MEMORY.md", MEMORY_LIMIT, true).is_empty());

        write_memory_files(&hermes, "Me", "Notes").unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "PRIVATE KEY");
        assert!(fs::symlink_metadata(hermes.join("USER.md")).unwrap().file_type().is_file());
        assert_eq!(fs::read_to_string(hermes.join("USER.md")).unwrap(), "Me");
    }
}
