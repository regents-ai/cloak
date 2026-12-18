//! Shared OS & platform I/O helpers: HTTP clients, sealed keys, PowerShell/bounded runners,
//! owner-only file dialogs, hidden child spawning, SQLite opening, hostname lookup, and registry access.
use std::{fs, path::{Path, PathBuf}, process::{Output, Stdio}, sync::OnceLock, time::Duration};
use cloak_core::{SecretStore, make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically};
use rusqlite::Connection;
use serde::{Serialize, de::DeserializeOwned};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;
use crate::AppError;

pub fn platform_wire_name() -> &'static str { if cfg!(windows) { "windows" } else if cfg!(target_os = "linux") { "linux" } else { "macos" } }

pub fn canonical_profile_path(data_dir: &Path) -> String {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf()).to_string_lossy().replace('\\', "/")
}
pub fn prepare_non_symlink_owner_dir(dir: &Path) -> Result<(), ()> {
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) { return Err(()); }
    make_owner_only_dir(dir).map_err(|_| ())
}
pub enum RegularFileCheck { Present, Missing, Corrupt, IoError }
pub fn check_regular_non_symlink(path: &Path) -> RegularFileCheck {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_file() => RegularFileCheck::Present,
        Ok(_) => RegularFileCheck::Corrupt,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RegularFileCheck::Missing,
        Err(_) => RegularFileCheck::IoError,
    }
}
pub fn write_owner_only_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_owner_only_atomically(path, bytes).and_then(|()| set_owner_only_file_permissions(path))
}
pub fn parse_fixed_decimal_u128(raw: &str, scale: usize, reject_excess_frac: bool) -> Option<u128> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with(['-', '+']) { return None; }
    let (w, f) = s.split_once('.').unwrap_or((s, ""));
    if f.contains('.') || (w.is_empty() && f.is_empty()) || (reject_excess_frac && f.len() > scale) || !w.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit()) { return None; }
    let unit = 10u128.checked_pow(scale as u32)?;
    let whole = if w.is_empty() { 0 } else { w.parse::<u128>().ok()? };
    let frac = f.bytes().chain(std::iter::repeat(b'0')).take(scale).fold(0u128, |acc, b| acc * 10 + u128::from(b - b'0'));
    whole.checked_mul(unit)?.checked_add(frac)
}

pub fn http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT.get_or_init(|| cloak_core::http_client_builder().redirect(reqwest::redirect::Policy::default()).connect_timeout(Duration::from_secs(30)).read_timeout(Duration::from_secs(60)).user_agent("curl/8.7.1").build().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)
}
pub fn http_client_no_redirect() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT.get_or_init(|| cloak_core::http_client_builder().timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)
}
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> { fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()) }
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| AppError::Storage(e.to_string()))?;
    write_owner_only_atomically(path, &bytes).map_err(|e| AppError::Storage(e.to_string()))
}
pub fn to_json_value<T: Serialize>(value: T) -> Result<serde_json::Value, AppError> {
    serde_json::to_value(value).map_err(|e| AppError::Runtime(e.to_string()))
}
pub fn json_str_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(serde_json::Value::as_array)
        .map(|items| items.iter().filter_map(serde_json::Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}
pub fn tor_socks5h_proxy(rt: &crate::CloakRuntime) -> Option<String> {
    rt.tor_manager.socks_addr().map(|addr| format!("socks5h://{addr}"))
}
pub fn resolve_via_tor(cfg_tor: bool, p: &serde_json::Value, refusal: &str) -> Result<bool, AppError> {
    let req = p.get("viaTor").or_else(|| p.get("via_tor")).and_then(serde_json::Value::as_bool);
    if cfg_tor && req == Some(false) { return Err(AppError::SecurityProfileBlocked(refusal.into())); }
    Ok(req.unwrap_or(cfg_tor))
}
pub fn load_or_create_secret_key(data_dir: &Path, file: &str, domain: &[u8], allow_create: bool) -> Result<Zeroizing<[u8; 32]>, String> {
    let (store, key_path) = (SecretStore::new(data_dir), data_dir.join(file));
    match fs::read(&key_path) {
        Ok(enc) => {
            let raw = Zeroizing::new(store.unprotect(&enc, domain).map_err(|e| format!("Could not unlock sealed key: {e}"))?);
            <[u8; 32]>::try_from(raw.as_slice()).map(Zeroizing::new).map_err(|_| "Sealed key has invalid length.".into())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && allow_create => {
            let mut key = Zeroizing::new([0u8; 32]);
            cloak_core::state::fill_os_random(key.as_mut());
            let enc = store.protect(key.as_slice(), domain).map_err(|err| format!("Could not seal key: {err}"))?;
            write_owner_only_atomically(&key_path, &enc).map_err(|err| format!("Could not persist sealed key: {err}"))?;
            Ok(key)
        }
        Err(_) => Err("Could not open sealed key.".into()),
    }
}
pub fn cmp_rfc3339_desc(a: &str, b: &str) -> std::cmp::Ordering {
    match (chrono::DateTime::parse_from_rfc3339(b), chrono::DateTime::parse_from_rfc3339(a)) { (Ok(tb), Ok(ta)) => tb.cmp(&ta), _ => b.cmp(a) }
}

#[cfg(windows)] pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg_attr(not(windows), allow(dead_code))] const POWERSHELL_LIMIT: Duration = Duration::from_secs(20);

pub fn host_device_name(fallback: &str) -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().or_else(|| fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().replace(['\r', '\n'], "")).filter(|s| !s.is_empty() && s.len() <= 80).unwrap_or_else(|| fallback.into())
}
pub fn open_folder_in_os(dir: &Path) -> Result<(), AppError> {
    #[cfg(windows)] let status = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")] let status = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(not(windows), not(target_os = "macos")))] let status = std::process::Command::new("xdg-open").arg(dir).spawn();
    status.map(|_| ()).map_err(|_| AppError::InvalidInput("Couldn't open the folder.".into()))
}
#[cfg_attr(not(windows), allow(dead_code))]
pub fn configure_hidden_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)] cmd.creation_flags(CREATE_NO_WINDOW);
    cloak_core::configure_child_death_signal(cmd.as_std_mut());
    cmd.kill_on_drop(true);
}
pub fn open_sqlite(path: &Path, init_sql: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    if !init_sql.is_empty() { db.execute_batch(init_sql)?; }
    Ok(db)
}

pub fn write_export_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    if !parent.exists() { fs::create_dir_all(parent)?; }
    let tmp = parent.join(format!(".cloak-export-{}.tmp", uuid::Uuid::new_v4()));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = f.set_permissions(fs::Permissions::from_mode(0o600)); }
    if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) { let _ = fs::remove_file(&tmp); return Err(e); }
    drop(f);
    fs::rename(&tmp, path).inspect_err(|_| { let _ = fs::remove_file(&tmp); })
}

pub async fn save_owner_only_dialog(app: AppHandle, title: &'static str, file_name: String, filter_name: &'static str, ext: &'static str, bytes: Vec<u8>, write_err: &'static str) -> Result<Option<String>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).set_file_name(&file_name).add_filter(filter_name, &[ext]).blocking_save_file() else { return Ok(None); };
        let path = picked.into_path().map_err(|_| AppError::Storage("Cloak can't save files to that location.".into()))?;
        write_export_atomically(&path, &bytes).map_err(|_| AppError::Storage(write_err.into()))?;
        Ok(Some(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(file_name)))
    }).await.map_err(|_| AppError::Storage("Saving stopped before it finished.".into()))?
}
pub async fn pick_file_dialog(app: AppHandle, title: &'static str, filter_name: &'static str, ext: &'static str) -> Result<Option<PathBuf>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).add_filter(filter_name, &[ext]).blocking_pick_file() else { return Ok(None); };
        picked.into_path().map(Some).map_err(|_| AppError::Storage("Cloak can't open files from that place.".into()))
    }).await.map_err(|_| AppError::Storage("File picker stopped before it finished.".into()))?
}
pub async fn save_file_path_dialog(app: AppHandle, title: &'static str, file_name: &'static str, filter_name: &'static str, ext: &'static str) -> Result<Option<PathBuf>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).set_file_name(file_name).add_filter(filter_name, &[ext]).blocking_save_file() else { return Ok(None); };
        picked.into_path().map(Some).map_err(|e| AppError::InvalidInput(e.to_string()))
    }).await.map_err(|_| AppError::InvalidInput("Background export interrupted.".into()))?
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn toast_refusal_reason(answer: &str) -> Option<&'static str> {
    Some(match answer {
        "DisabledForApplication" => "Alerts from Cloak are off in Windows Settings.",
        "DisabledForUser" => "Alerts are off for this Windows account.",
        "DisabledByGroupPolicy" => "Your organization turned off alerts on this PC.",
        "DisabledByManifest" => "Windows doesn't allow alerts from this copy of Cloak.",
        _ => return None,
    })
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub async fn run_bounded(mut command: tokio::process::Command, limit: Duration) -> Result<Output, String> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(target_os = "linux")] cloak_core::configure_child_death_signal(command.as_std_mut());
    let label = if cfg!(windows) { "Windows PowerShell" } else { "System command" };
    let child = command.spawn().map_err(|_| format!("{label} didn't start."))?;
    #[cfg(windows)] let _job = child.id().and_then(|pid| cloak_core::ProcessJobObject::attach_pid(pid).ok());
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(_)) => Err(format!("{label} stopped answering.")),
        Err(_) => Err(format!("{label} didn't answer within {} seconds.", limit.as_secs())),
    }
}

#[cfg(windows)]
pub fn system_powershell() -> Result<PathBuf, String> {
    #[link(name = "kernel32")] unsafe extern "system" { fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32; }
    use std::os::windows::ffi::OsStringExt;
    let mut dir = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if n == 0 || n >= dir.len() { return Err("Windows system tools are unavailable.".into()); }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&dir[..n])).join("WindowsPowerShell/v1.0/powershell.exe"))
}
#[cfg(windows)]
pub async fn run_powershell(script: &'static str, input: Option<(&'static str, &std::ffi::OsStr)>) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(system_powershell()?);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script]).creation_flags(CREATE_NO_WINDOW);
    if let Some((k, v)) = input { cmd.env(k, v); }
    let out = run_bounded(cmd, POWERSHELL_LIMIT).await?;
    if !out.status.success() { return Err("Windows PowerShell stopped before it finished.".into()); }
    Ok(String::from_utf8_lossy(&out.stdout).trim().trim_start_matches('\u{feff}').into())
}

#[cfg(windows)]
pub mod win_registry {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW}};
    #[derive(Clone, Copy)] pub enum Hive { CurrentUser, LocalMachine }
    impl Hive { fn key(self) -> HKEY { match self { Self::CurrentUser => HKEY_CURRENT_USER, Self::LocalMachine => HKEY_LOCAL_MACHINE } } }
    pub fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() }
    pub fn read_text(hive: Hive, key: &str, name: &str) -> Option<String> {
        let (k, n, mut buf) = (wide(key), wide(name), [0u16; 1024]);
        let mut bytes = std::mem::size_of_val(&buf) as u32;
        if unsafe { RegGetValueW(hive.key(), k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &raw mut bytes) } != ERROR_SUCCESS { return None; }
        String::from_utf16_lossy(&buf[..(bytes as usize / 2).min(buf.len())]).split('\0').next().map(str::to_string)
    }
    pub fn read_first_byte(hive: Hive, key: &str, name: &str) -> Option<u8> {
        let (k, n, mut buf) = (wide(key), wide(name), [0u8; 64]);
        let mut bytes = buf.len() as u32;
        (unsafe { RegGetValueW(hive.key(), k.as_ptr(), n.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &raw mut bytes) } == ERROR_SUCCESS && bytes > 0).then_some(buf[0])
    }
    pub fn write_text(hive: Hive, key: &str, name: &str, value: &str) {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe { RegSetKeyValueW(hive.key(), k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), std::mem::size_of_val(v.as_slice()) as u32); }
    }
    pub fn delete_value(hive: Hive, key: &str, name: &str) {
        let (k, n) = (wide(key), wide(name));
        unsafe { RegDeleteKeyValueW(hive.key(), k.as_ptr(), n.as_ptr()); }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn bounded_runs_end_at_the_limit() {
        let started = std::time::Instant::now();
        let mut sleep = tokio::process::Command::new("sleep"); sleep.arg("5");
        assert!(run_bounded(sleep, Duration::from_millis(200)).await.is_err() && started.elapsed() < Duration::from_secs(2));
        let mut echo = tokio::process::Command::new("echo"); echo.arg("hi");
        assert_eq!(run_bounded(echo, Duration::from_secs(5)).await.unwrap().stdout, b"hi\n");
    }
}
