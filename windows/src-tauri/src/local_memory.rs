//! Local AI memory (`USER.md` & `MEMORY.md`, `~/.hermes` sync) and basic PC snapshot.
//! Strictly Local AI only: never read or injected into any cloud request.
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use chrono::Local;
use cloak_core::{
    CloakConfig, detect_system_memory_gib, make_owner_only_dir, user_home_dir,
    write_owner_only_atomically,
};
use crate::platform_io::open_folder_in_os;
use crate::AppError;
pub const USER_MEMORY_LIMIT: usize = 1_375;
pub const MEMORY_LIMIT: usize = 2_200;
camel_struct!(pub struct LocalMemorySnapshotDto {
    pub user_md: String, pub memory_md: String, pub user_limit: usize, pub memory_limit: usize,
    pub has_hermes_memories: bool, pub memories_dir: String,
    pub use_memory: bool, pub sync_hermes: bool, pub share_machine_info: bool,
});
pub fn memories_dir(data_dir: &Path) -> PathBuf { data_dir.join("memories") }
pub fn hermes_memories_dir() -> Option<PathBuf> { user_home_dir().map(|h| h.join(".hermes").join("memories")) }
fn clamp_chars(raw: &str, limit: usize) -> String {
    if raw.chars().count() <= limit { return raw.to_string(); }
    if raw.contains("\n§\n") {
        let mut out = String::new();
        for entry in raw.split("\n§\n") {
            let add = if out.is_empty() { entry.chars().count() } else { 3 + entry.chars().count() };
            if out.chars().count() + add > limit { break; }
            if !out.is_empty() { out.push_str("\n§\n"); }
            out.push_str(entry);
        }
        if !out.is_empty() { return out; }
    }
    raw.chars().take(limit).collect()
}
fn read_memory_file(path: &Path, limit: usize) -> Option<(String, Option<SystemTime>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() { return None; }
    let mut bytes = Vec::new();
    File::open(path).and_then(|f| f.take((limit * 4) as u64).read_to_end(&mut bytes)).ok()?;
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) if err.utf8_error().error_len().is_none() => {
            let valid = err.utf8_error().valid_up_to();
            let mut b = err.into_bytes();
            b.truncate(valid);
            String::from_utf8(b).ok()?
        }
        Err(_) => return None,
    };
    Some((clamp_chars(&text, limit), meta.modified().ok()))
}
fn load_one_file(local_dir: &Path, hermes_dir: Option<&Path>, name: &str, limit: usize, sync_hermes: bool) -> String {
    let local = read_memory_file(&local_dir.join(name), limit);
    let hermes = sync_hermes.then(|| hermes_dir.and_then(|d| read_memory_file(&d.join(name), limit))).flatten();
    let chosen = match (local, hermes) {
        (Some((l_txt, l_mt)), Some((h_txt, h_mt))) if !h_txt.trim().is_empty() => if l_txt.trim().is_empty() || h_mt > l_mt { h_txt } else { l_txt },
        (None, Some((h_txt, _))) if !h_txt.trim().is_empty() => h_txt,
        (Some((l_txt, _)), _) => l_txt,
        _ => String::new(),
    };
    clamp_chars(&chosen, limit)
}
fn has_hermes_files(hermes_dir: Option<&Path>) -> bool {
    hermes_dir.is_some_and(|dir| [("USER.md", USER_MEMORY_LIMIT), ("MEMORY.md", MEMORY_LIMIT)]
        .iter().any(|(n, lim)| read_memory_file(&dir.join(n), *lim).is_some_and(|(t, _)| !t.trim().is_empty())))
}
#[cfg(windows)]
mod pc {
    use crate::platform_io::win_registry::{Hive, read_text, wide};
    fn described(key: &str, name: &str) -> Option<String> {
        read_text(Hive::LocalMachine, key, name).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
    }
    pub fn zone() -> Option<String> { described(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "TimeZoneKeyName") }
    pub fn model() -> Option<String> {
        let parts: Vec<String> = ["SystemManufacturer", "SystemProductName"].into_iter()
            .filter_map(|n| described(r"HARDWARE\DESCRIPTION\System\BIOS", n)).collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
    pub fn chip() -> String {
        described(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString")
            .unwrap_or_else(|| std::env::consts::ARCH.to_string())
    }
    pub fn system() -> String {
        const VER: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let build = described(VER, "CurrentBuild");
        let mut name = described(VER, "ProductName").unwrap_or_else(|| "Windows".to_string());
        if build.as_deref().and_then(|b| b.parse::<u32>().ok()).is_some_and(|b| b >= 22_000) && name.starts_with("Windows 10") {
            name = name.replacen("Windows 10", "Windows 11", 1);
        }
        if let Some(rel) = described(VER, "DisplayVersion") { name = format!("{name} {rel}"); }
        match build { Some(b) => format!("{name} (build {b})"), None => name }
    }
    pub fn free_disk_gb() -> Option<u64> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let root = wide(&format!("{}\\", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string())));
        let mut free = 0u64;
        // SAFETY: `root` ends in a zero and `free` outlives the call.
        let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free / 1_000_000_000)
    }
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_os_release_pretty_name(raw: &str) -> Option<String> {
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
            let trimmed = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !trimmed.is_empty() { return Some(trimmed.to_string()); }
        }
    }
    None
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cpuinfo_model_name(raw: &str) -> Option<String> {
    for prefix in ["model name", "Hardware", "Processor"] {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') && k.trim() == prefix {
                let val = v.trim();
                if !val.is_empty() { return Some(val.to_string()); }
            }
        }
    }
    None
}
#[cfg(target_os = "linux")]
mod pc {
    use std::fs;
    pub fn zone() -> Option<String> {
        if let Ok(tz) = fs::read_to_string("/etc/timezone") {
            let t = tz.trim();
            if !t.is_empty() { return Some(t.to_string()); }
        }
        fs::read_link("/etc/localtime").ok()
            .and_then(|p| p.to_string_lossy().split_once("zoneinfo/").map(|(_, z)| z.to_string()))
    }
    pub fn model() -> Option<String> {
        let clean = |p: &str| fs::read_to_string(p).ok().map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("to be filled by o.e.m.") && !s.eq_ignore_ascii_case("default string"));
        let parts: Vec<String> = ["/sys/class/dmi/id/sys_vendor", "/sys/class/dmi/id/product_name"].into_iter().filter_map(clean).collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
    pub fn chip() -> String {
        fs::read_to_string("/proc/cpuinfo").ok().as_deref().and_then(super::parse_cpuinfo_model_name)
            .unwrap_or_else(|| std::env::consts::ARCH.to_string())
    }
    pub fn system() -> String {
        fs::read_to_string("/etc/os-release").ok().as_deref().and_then(super::parse_os_release_pretty_name)
            .unwrap_or_else(|| "Linux".to_string())
    }
    pub fn free_disk_gb() -> Option<u64> {
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: NUL-terminated static path and zeroed `statvfs` struct.
        if unsafe { libc::statvfs(c"/".as_ptr(), &raw mut st) } != 0 { return None; }
        #[allow(clippy::unnecessary_cast)]
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64) / 1_000_000_000)
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
mod pc {
    pub fn zone() -> Option<String> { None }
    pub fn model() -> Option<String> { None }
    pub fn chip() -> String { std::env::consts::ARCH.to_string() }
    pub fn system() -> String { std::env::consts::OS.to_string() }
    pub fn free_disk_gb() -> Option<u64> { None }
}
pub fn pc_snapshot_block() -> String {
    let now = Local::now().format("%A, %Y-%m-%d %H:%M %Z").to_string();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut lines = vec![match pc::zone() {
        Some(z) => format!("Current local time: {now} ({z})"),
        None => format!("Current local time: {now}"),
    }];
    lines.extend(pc::model().map(|m| format!("PC model: {m}")));
    lines.push(format!("CPU: {} ({cores} cores)", pc::chip()));
    lines.extend(detect_system_memory_gib().map(|gb| format!("Memory: {gb} GB RAM")));
    lines.push(format!("OS: {}", pc::system()));
    lines.extend(pc::free_disk_gb().map(|gb| format!("Available disk space: {gb} GB")));
    format!("## This PC\n{}", lines.join("\n"))
}
pub fn build_local_context_prefix(data_dir: &Path, cfg: &CloakConfig) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(block) = cfg.active_project().and_then(|p| p.local_context_block()) { sections.push(block); }
    if cfg.local_share_machine_info { sections.push(pc_snapshot_block()); }
    if cfg.local_use_memory {
        let (local_dir, hermes) = (memories_dir(data_dir), hermes_memories_dir());
        let user_md = load_one_file(&local_dir, hermes.as_deref(), "USER.md", USER_MEMORY_LIMIT, cfg.local_sync_hermes_memory);
        let mem_md = load_one_file(&local_dir, hermes.as_deref(), "MEMORY.md", MEMORY_LIMIT, cfg.local_sync_hermes_memory);
        if !user_md.trim().is_empty() { sections.push(format!("## User Profile (USER.md)\n{}", user_md.trim())); }
        if !mem_md.trim().is_empty() { sections.push(format!("## Local Memory (MEMORY.md)\n{}", mem_md.trim())); }
    }
    if cfg.local_use_ai_profile && let Some(block) = cloak_core::AiProfileStore::open(data_dir).local_prompt_block() {
        sections.push(block);
    }
    (!sections.is_empty()).then(|| format!(
        "[Local Context — stays strictly on this PC; use when relevant to answer the user's request]\n{}\n[/Local Context]",
        sections.join("\n\n")
    ))
}
fn snapshot_from_disk(data_dir: &Path, cfg: &CloakConfig) -> LocalMemorySnapshotDto {
    let (local_dir, hermes) = (memories_dir(data_dir), hermes_memories_dir());
    LocalMemorySnapshotDto {
        user_md: load_one_file(&local_dir, hermes.as_deref(), "USER.md", USER_MEMORY_LIMIT, cfg.local_sync_hermes_memory),
        memory_md: load_one_file(&local_dir, hermes.as_deref(), "MEMORY.md", MEMORY_LIMIT, cfg.local_sync_hermes_memory),
        user_limit: USER_MEMORY_LIMIT, memory_limit: MEMORY_LIMIT,
        has_hermes_memories: has_hermes_files(hermes.as_deref()),
        memories_dir: local_dir.display().to_string(),
        use_memory: cfg.local_use_memory, sync_hermes: cfg.local_sync_hermes_memory, share_machine_info: cfg.local_share_machine_info,
    }
}
fn couldnt_save() -> AppError { AppError::InvalidInput("Couldn't save".to_string()) }
fn write_memory_files(dir: &Path, user_md: &str, memory_md: &str) -> Result<(), AppError> {
    make_owner_only_dir(dir).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("USER.md"), user_md.as_bytes()).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("MEMORY.md"), memory_md.as_bytes()).map_err(|_| couldnt_save())
}
pub fn read_memory_pair(data_dir: &Path, cfg: &CloakConfig) -> (String, String) {
    let snap = snapshot_from_disk(data_dir, cfg);
    (snap.user_md, snap.memory_md)
}
pub fn write_memory_pair(data_dir: &Path, cfg: &CloakConfig, user_md: &str, memory_md: &str) -> Result<(), AppError> {
    let (cu, cm) = (clamp_chars(user_md, USER_MEMORY_LIMIT), clamp_chars(memory_md, MEMORY_LIMIT));
    write_memory_files(&memories_dir(data_dir), &cu, &cm)?;
    if cfg.local_sync_hermes_memory && let Some(hdir) = hermes_memories_dir() { write_memory_files(&hdir, &cu, &cm)?; }
    Ok(())
}
tauri_rt_cmd!(pub read_local_memory() -> LocalMemorySnapshotDto, |rt| Ok(snapshot_from_disk(&rt.data_dir, &rt.door_state.config())));
tauri_rt_cmd!(pub save_local_memory(user_md: String, memory_md: String) -> LocalMemorySnapshotDto, |rt| {
    let cfg = rt.door_state.config();
    write_memory_pair(&rt.data_dir, &cfg, &user_md, &memory_md)?;
    Ok(snapshot_from_disk(&rt.data_dir, &cfg))
});
tauri_rt_cmd!(pub import_hermes_memory() -> LocalMemorySnapshotDto, |rt| {
    let no_files = || AppError::InvalidInput("No Hermes files found".to_string());
    let hdir = hermes_memories_dir().ok_or_else(no_files)?;
    if !has_hermes_files(Some(&hdir)) { return Err(no_files()); }
    let local_dir = memories_dir(&rt.data_dir);
    make_owner_only_dir(&local_dir).map_err(|_| couldnt_save())?;
    for (name, limit) in [("USER.md", USER_MEMORY_LIMIT), ("MEMORY.md", MEMORY_LIMIT)] {
        if let Some((text, _)) = read_memory_file(&hdir.join(name), limit) && !text.trim().is_empty() {
            write_owner_only_atomically(&local_dir.join(name), text.as_bytes()).map_err(|_| couldnt_save())?;
        }
    }
    Ok(snapshot_from_disk(&rt.data_dir, &rt.door_state.config()))
});
tauri_rt_cmd!(pub open_local_memory_folder() -> (), |rt| {
    let dir = memories_dir(&rt.data_dir);
    make_owner_only_dir(&dir).map_err(|_| AppError::InvalidInput("Couldn't open the folder.".to_string()))?;
    open_folder_in_os(&dir)
});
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
        (cfg.local_use_memory, cfg.local_share_machine_info) = (true, true);
        let block = build_local_context_prefix(dir.path(), &cfg).unwrap();
        assert!(block.contains("## This PC") && block.contains("## User Profile (USER.md)") && block.contains("Remember Q4 goals"));
        assert_eq!(load_one_file(&mdir, None, "USER.md", USER_MEMORY_LIMIT, false).chars().count(), USER_MEMORY_LIMIT);
    }
    #[cfg(unix)]
    #[test]
    fn memory_files_never_follow_links_or_read_past_their_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (local, hermes, outside) = (memories_dir(dir.path()), dir.path().join(".hermes").join("memories"), dir.path().join("id_ed25519"));
        fs::create_dir_all(&local).unwrap(); fs::create_dir_all(&hermes).unwrap();
        fs::write(&outside, "PRIVATE KEY").unwrap();
        std::os::unix::fs::symlink(&outside, hermes.join("USER.md")).unwrap();
        std::os::unix::fs::symlink(&outside, local.join("MEMORY.md")).unwrap();
        fs::write(local.join("USER.md"), "é".repeat(USER_MEMORY_LIMIT * 3)).unwrap();
        assert!(!has_hermes_files(Some(&hermes)));
        assert_eq!(load_one_file(&local, Some(&hermes), "USER.md", USER_MEMORY_LIMIT, true).chars().count(), USER_MEMORY_LIMIT);
        assert!(load_one_file(&local, Some(&hermes), "MEMORY.md", MEMORY_LIMIT, true).is_empty());
        write_memory_files(&hermes, "Me", "Notes").unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "PRIVATE KEY");
        assert!(fs::symlink_metadata(hermes.join("USER.md")).unwrap().file_type().is_file());
        assert_eq!(fs::read_to_string(hermes.join("USER.md")).unwrap(), "Me");
    }
    #[test]
    fn linux_os_release_and_cpuinfo_parsers_extract_clean_strings() {
        assert_eq!(parse_os_release_pretty_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\n").as_deref(), Some("Ubuntu 26.04 LTS"));
        assert_eq!(parse_cpuinfo_model_name("processor\t: 0\nmodel name\t: AMD Ryzen 9 9950X\n").as_deref(), Some("AMD Ryzen 9 9950X"));
    }
}
