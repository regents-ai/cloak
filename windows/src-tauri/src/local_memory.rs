//! Local AI memory (`USER.md` & `MEMORY.md`, `~/.hermes` sync) and basic PC snapshot.
//! Strictly Local AI only: never read or injected into any cloud request.

use std::{fs::{self, File}, io::Read, path::{Path, PathBuf}, time::SystemTime};
use chrono::Local;
use cloak_core::{CloakConfig, detect_system_memory_gib, make_owner_only_dir, user_home_dir, write_owner_only_atomically};
use crate::{AppError, platform_io::open_folder_in_os};

pub const USER_MEMORY_LIMIT: usize = 1_375;
pub const MEMORY_LIMIT: usize = 2_200;

camel_struct!(pub struct LocalMemorySnapshotDto {
    pub user_md: String, pub memory_md: String, pub user_limit: usize, pub memory_limit: usize,
    pub has_hermes_memories: bool, pub memories_dir: String, pub use_memory: bool, pub sync_hermes: bool, pub share_machine_info: bool,
});

pub fn memories_dir(data_dir: &Path) -> PathBuf { data_dir.join("memories") }
pub fn hermes_memories_dir() -> Option<PathBuf> { user_home_dir().map(|h| h.join(".hermes").join("memories")) }
fn clamp_chars(raw: &str, limit: usize) -> String { raw.chars().take(limit).collect() }

fn read_memory_file(path: &Path, limit: usize) -> Option<(String, Option<SystemTime>)> {
    let meta = fs::symlink_metadata(path).ok().filter(|m| m.file_type().is_file())?;
    let mut bytes = Vec::new();
    File::open(path).and_then(|f| f.take((limit * 4) as u64).read_to_end(&mut bytes)).ok()?;
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) if err.utf8_error().error_len().is_none() => { let v = err.utf8_error().valid_up_to(); let mut b = err.into_bytes(); b.truncate(v); String::from_utf8(b).ok()? }
        Err(_) => return None,
    };
    Some((clamp_chars(&text, limit), meta.modified().ok()))
}
fn load_one_file(local_dir: &Path, hermes_dir: Option<&Path>, name: &str, limit: usize, sync_hermes: bool) -> String {
    let local = read_memory_file(&local_dir.join(name), limit);
    let hermes = sync_hermes.then(|| hermes_dir.and_then(|d| read_memory_file(&d.join(name), limit))).flatten();
    let chosen = match (local, hermes) {
        (Some((l, lt)), Some((h, ht))) if !h.trim().is_empty() => if l.trim().is_empty() || ht > lt { h } else { l },
        (None, Some((h, _))) if !h.trim().is_empty() => h,
        (Some((l, _)), _) => l,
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
    use crate::platform_io::win_registry::{Hive, read_text};
    fn described(key: &str, name: &str) -> Option<String> { read_text(Hive::LocalMachine, key, name).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) }
    pub fn zone() -> Option<String> { described(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "TimeZoneKeyName") }
    pub fn model() -> Option<String> {
        let p: Vec<String> = ["SystemManufacturer", "SystemProductName"].into_iter().filter_map(|n| described(r"HARDWARE\DESCRIPTION\System\BIOS", n)).collect();
        (!p.is_empty()).then(|| p.join(" "))
    }
    pub fn chip() -> String { described(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_else(|| std::env::consts::ARCH.into()) }
    pub fn system() -> String {
        const VER: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let (build, mut name) = (described(VER, "CurrentBuild"), described(VER, "ProductName").unwrap_or_else(|| "Windows".into()));
        if build.as_deref().and_then(|b| b.parse::<u32>().ok()).is_some_and(|b| b >= 22_000) && name.starts_with("Windows 10") { name = name.replacen("Windows 10", "Windows 11", 1); }
        if let Some(rel) = described(VER, "DisplayVersion") { name = format!("{name} {rel}"); }
        match build { Some(b) => format!("{name} (build {b})"), None => name }
    }
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_os_release_pretty_name(raw: &str) -> Option<String> {
    raw.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim().trim_matches(['"', '\'']).trim().to_string()).filter(|s| !s.is_empty()))
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cpuinfo_model_name(raw: &str) -> Option<String> {
    ["model name", "Hardware", "Processor"].into_iter().find_map(|prefix| {
        raw.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim() == prefix).map(|(_, v)| v.trim().to_string()).filter(|s| !s.is_empty()))
    })
}
#[cfg(target_os = "linux")]
mod pc {
    use std::fs;
    pub fn zone() -> Option<String> {
        fs::read_to_string("/etc/timezone").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .or_else(|| fs::read_link("/etc/localtime").ok().and_then(|p| p.to_string_lossy().split_once("zoneinfo/").map(|(_, z)| z.into())))
    }
    pub fn model() -> Option<String> {
        let clean = |p: &str| fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("to be filled by o.e.m.") && !s.eq_ignore_ascii_case("default string"));
        let p: Vec<String> = ["/sys/class/dmi/id/sys_vendor", "/sys/class/dmi/id/product_name"].into_iter().filter_map(clean).collect();
        (!p.is_empty()).then(|| p.join(" "))
    }
    pub fn chip() -> String { fs::read_to_string("/proc/cpuinfo").ok().as_deref().and_then(super::parse_cpuinfo_model_name).unwrap_or_else(|| std::env::consts::ARCH.into()) }
    pub fn system() -> String { fs::read_to_string("/etc/os-release").ok().as_deref().and_then(super::parse_os_release_pretty_name).unwrap_or_else(|| "Linux".into()) }
}
#[cfg(not(any(windows, target_os = "linux")))]
mod pc {
    pub fn zone() -> Option<String> { None } pub fn model() -> Option<String> { None }
    pub fn chip() -> String { std::env::consts::ARCH.into() } pub fn system() -> String { std::env::consts::OS.into() }
}

pub fn pc_snapshot_block() -> String {
    let now = Local::now().format("%A, %Y-%m-%d %H:%M %Z").to_string();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut lines = vec![pc::zone().map_or_else(|| format!("Current local time: {now}"), |z| format!("Current local time: {now} ({z})"))];
    lines.extend(pc::model().map(|m| format!("PC model: {m}")));
    lines.push(format!("CPU: {} ({cores} cores)", pc::chip()));
    lines.extend(detect_system_memory_gib().map(|gb| format!("Memory: {gb} GB RAM")));
    lines.push(format!("OS: {}", pc::system()));
    let root = if cfg!(windows) { format!("{}\\", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())) } else { "/".into() };
    lines.extend(crate::memory::available_disk_bytes(Path::new(&root)).map(|b| format!("Available disk space: {} GB", b / 1_000_000_000)));
    format!("## This PC\n{}", lines.join("\n"))
}
pub fn build_local_context_prefix(data_dir: &Path, cfg: &CloakConfig) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(block) = cfg.active_project().and_then(|p| p.local_context_block()) { sections.push(block); }
    if cfg.local_share_machine_info { sections.push(pc_snapshot_block()); }
    if cfg.local_use_memory {
        let (local_dir, hermes) = (memories_dir(data_dir), hermes_memories_dir());
        for (name, lim, heading) in [("USER.md", USER_MEMORY_LIMIT, "User Profile (USER.md)"), ("MEMORY.md", MEMORY_LIMIT, "Local Memory (MEMORY.md)")] {
            let txt = load_one_file(&local_dir, hermes.as_deref(), name, lim, cfg.local_sync_hermes_memory);
            if !txt.trim().is_empty() { sections.push(format!("## {heading}\n{}", txt.trim())); }
        }
    }
    if cfg.local_use_ai_profile && let Some(block) = cloak_core::AiProfileStore::open(data_dir).local_prompt_block() { sections.push(block); }
    (!sections.is_empty()).then(|| format!("[Local Context — stays strictly on this PC; use when relevant to answer the user's request]\n{}\n[/Local Context]", sections.join("\n\n")))
}
fn snapshot_from_disk(data_dir: &Path, cfg: &CloakConfig) -> LocalMemorySnapshotDto {
    let (local_dir, hermes) = (memories_dir(data_dir), hermes_memories_dir());
    LocalMemorySnapshotDto {
        user_md: load_one_file(&local_dir, hermes.as_deref(), "USER.md", USER_MEMORY_LIMIT, cfg.local_sync_hermes_memory),
        memory_md: load_one_file(&local_dir, hermes.as_deref(), "MEMORY.md", MEMORY_LIMIT, cfg.local_sync_hermes_memory),
        user_limit: USER_MEMORY_LIMIT, memory_limit: MEMORY_LIMIT, has_hermes_memories: has_hermes_files(hermes.as_deref()),
        memories_dir: local_dir.display().to_string(), use_memory: cfg.local_use_memory, sync_hermes: cfg.local_sync_hermes_memory, share_machine_info: cfg.local_share_machine_info,
    }
}
fn couldnt_save() -> AppError { AppError::InvalidInput("Couldn't save".into()) }
fn write_memory_files(dir: &Path, user_md: &str, memory_md: &str) -> Result<(), AppError> {
    fs::create_dir_all(dir).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("USER.md"), user_md.as_bytes()).map_err(|_| couldnt_save())?;
    write_owner_only_atomically(&dir.join("MEMORY.md"), memory_md.as_bytes()).map_err(|_| couldnt_save())
}
const HERMES_BLOCK_START: &str = "<!-- cloak-memory:start -->";
const HERMES_BLOCK_END: &str = "<!-- cloak-memory:end -->";
fn strip_cloak_block(text: &str) -> String {
    let Some(s) = text.find(HERMES_BLOCK_START) else { return text.to_string(); };
    let Some(rel_e) = text[s + HERMES_BLOCK_START.len()..].find(HERMES_BLOCK_END) else { return text.to_string(); };
    let e = s + HERMES_BLOCK_START.len() + rel_e + HERMES_BLOCK_END.len();
    format!("{}{}", &text[..s], &text[e..])
}
fn merge_into_hermes_file(dir: &Path, name: &str, cloak_text: &str) -> Result<(), AppError> {
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) { return Ok(()); }
    let target = dir.join(name);
    if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) { return Ok(()); }
    let trimmed = cloak_text.trim();
    if trimmed.is_empty() { return Ok(()); }
    fs::create_dir_all(dir).map_err(|_| couldnt_save())?;
    let existing = fs::read_to_string(&target).unwrap_or_default();
    let merged = if existing.trim().is_empty() {
        cloak_text.to_string()
    } else {
        let base = strip_cloak_block(&existing).trim().to_string();
        if base.is_empty() { format!("{HERMES_BLOCK_START}\n{cloak_text}\n{HERMES_BLOCK_END}\n") }
        else if base == trimmed || base.contains(trimmed) { return Ok(()); }
        else { format!("{base}\n\n{HERMES_BLOCK_START}\n{cloak_text}\n{HERMES_BLOCK_END}\n") }
    };
    if merged == existing { return Ok(()); }
    crate::platform_io::write_export_atomically(&target, merged.as_bytes()).map_err(|_| couldnt_save())
}
pub fn read_memory_pair(data_dir: &Path, cfg: &CloakConfig) -> (String, String) { let s = snapshot_from_disk(data_dir, cfg); (s.user_md, s.memory_md) }
pub fn write_memory_pair(data_dir: &Path, cfg: &CloakConfig, user_md: &str, memory_md: &str) -> Result<(), AppError> {
    let (cu, cm) = (clamp_chars(user_md, USER_MEMORY_LIMIT), clamp_chars(memory_md, MEMORY_LIMIT));
    write_memory_files(&memories_dir(data_dir), &cu, &cm)?;
    if cfg.local_sync_hermes_memory && let Some(hdir) = hermes_memories_dir() {
        merge_into_hermes_file(&hdir, "USER.md", &cu)?;
        merge_into_hermes_file(&hdir, "MEMORY.md", &cm)?;
    }
    Ok(())
}

tauri_rt_cmd!(pub read_local_memory() -> LocalMemorySnapshotDto, |rt| Ok(snapshot_from_disk(&rt.data_dir, &rt.door_state.config())));
tauri_rt_cmd!(pub save_local_memory(user_md: String, memory_md: String) -> LocalMemorySnapshotDto, |rt| {
    let cfg = rt.door_state.config(); write_memory_pair(&rt.data_dir, &cfg, &user_md, &memory_md)?; Ok(snapshot_from_disk(&rt.data_dir, &cfg))
});
tauri_rt_cmd!(pub import_hermes_memory() -> LocalMemorySnapshotDto, |rt| {
    let no_files = || AppError::InvalidInput("No Hermes files found".into());
    let hdir = hermes_memories_dir().filter(|d| has_hermes_files(Some(d))).ok_or_else(no_files)?;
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
    make_owner_only_dir(&dir).map_err(|_| AppError::InvalidInput("Couldn't open the folder.".into()))?;
    open_folder_in_os(&dir)
});

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clamps_memory_files_builds_context_and_parses_linux_hardware() {
        let dir = tempfile::tempdir().unwrap(); let mdir = memories_dir(dir.path()); fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("USER.md"), "x".repeat(USER_MEMORY_LIMIT + 50)).unwrap();
        fs::write(mdir.join("MEMORY.md"), "Remember Q4 goals").unwrap();
        let mut cfg = CloakConfig::default();
        assert!(build_local_context_prefix(dir.path(), &cfg).is_none());
        (cfg.local_use_memory, cfg.local_share_machine_info) = (true, true);
        let block = build_local_context_prefix(dir.path(), &cfg).unwrap();
        assert!(block.contains("## This PC") && block.contains("## User Profile (USER.md)") && block.contains("Remember Q4 goals"));
        assert_eq!(load_one_file(&mdir, None, "USER.md", USER_MEMORY_LIMIT, false).chars().count(), USER_MEMORY_LIMIT);
        assert_eq!(parse_os_release_pretty_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\n").as_deref(), Some("Ubuntu 26.04 LTS"));
        assert_eq!(parse_cpuinfo_model_name("processor\t: 0\nmodel name\t: AMD Ryzen 9 9950X\n").as_deref(), Some("AMD Ryzen 9 9950X"));
    }
    #[cfg(unix)]
    #[test]
    fn memory_files_never_follow_links_or_read_past_their_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (local, hermes, outside) = (memories_dir(dir.path()), dir.path().join(".hermes").join("memories"), dir.path().join("id_ed25519"));
        fs::create_dir_all(&local).unwrap(); fs::create_dir_all(&hermes).unwrap(); fs::write(&outside, "PRIVATE KEY").unwrap();
        std::os::unix::fs::symlink(&outside, hermes.join("USER.md")).unwrap(); std::os::unix::fs::symlink(&outside, local.join("MEMORY.md")).unwrap();
        fs::write(local.join("USER.md"), "é".repeat(USER_MEMORY_LIMIT * 3)).unwrap();
        assert!(!has_hermes_files(Some(&hermes)) && load_one_file(&local, Some(&hermes), "MEMORY.md", MEMORY_LIMIT, true).is_empty());
        assert_eq!(load_one_file(&local, Some(&hermes), "USER.md", USER_MEMORY_LIMIT, true).chars().count(), USER_MEMORY_LIMIT);
        write_memory_files(&hermes, "Me", "Notes").unwrap();
        assert_eq!((fs::read_to_string(&outside).unwrap(), fs::read_to_string(hermes.join("USER.md")).unwrap()), ("PRIVATE KEY".into(), "Me".into()));
        assert!(fs::symlink_metadata(hermes.join("USER.md")).unwrap().file_type().is_file());
        // Non-destructive Hermes merge preserves pre-existing longer content and never wipes on empty save.
        let long_hermes = format!("# Hermes Profile\n{}", "h".repeat(USER_MEMORY_LIMIT + 400));
        fs::write(hermes.join("USER.md"), &long_hermes).unwrap();
        merge_into_hermes_file(&hermes, "USER.md", "Cloak extra note").unwrap();
        let merged = fs::read_to_string(hermes.join("USER.md")).unwrap();
        assert!(merged.contains(&long_hermes) && merged.contains("Cloak extra note"));
        merge_into_hermes_file(&hermes, "USER.md", "").unwrap();
        assert_eq!(fs::read_to_string(hermes.join("USER.md")).unwrap(), merged);
    }
}
