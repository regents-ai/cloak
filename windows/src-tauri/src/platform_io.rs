//! Shared OS & platform I/O helpers: PowerShell runner, WinRT toast error mapping,
//! owner-only file dialogs, hidden child process spawning, SQLite opening, hostname lookup,
//! and Windows registry access.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use cloak_core::write_owner_only_atomically;
use rusqlite::Connection;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use crate::AppError;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg_attr(not(windows), allow(dead_code))]
const POWERSHELL_LIMIT: Duration = Duration::from_secs(20);

pub fn host_device_name(fallback: &str) -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok()
        .or_else(|| fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().replace(['\r', '\n'], ""))
        .filter(|s| !s.is_empty() && s.len() <= 80)
        .unwrap_or_else(|| fallback.to_string())
}

pub fn open_folder_in_os(dir: &Path) -> Result<(), AppError> {
    #[cfg(windows)] let status = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")] let status = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(not(windows), not(target_os = "macos")))] let status = std::process::Command::new("xdg-open").arg(dir).spawn();
    status.map(|_| ()).map_err(|_| AppError::InvalidInput("Couldn't open the folder.".to_string()))
}

pub fn configure_hidden_std(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(CREATE_NO_WINDOW); }
    cloak_core::configure_child_death_signal(cmd);
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn configure_hidden_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cloak_core::configure_child_death_signal(cmd.as_std_mut());
    cmd.kill_on_drop(true);
}

pub fn open_sqlite(path: &Path, init_sql: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    if !init_sql.is_empty() { db.execute_batch(init_sql)?; }
    Ok(db)
}

pub async fn save_owner_only_dialog(
    app: AppHandle, title: &'static str, file_name: String,
    filter_name: &'static str, ext: &'static str, bytes: Vec<u8>, write_err: &'static str,
) -> Result<Option<String>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).set_file_name(&file_name).add_filter(filter_name, &[ext]).blocking_save_file()
        else { return Ok(None); };
        let path = picked.into_path().map_err(|_| AppError::Storage("Cloak can't save files to that location.".to_string()))?;
        write_owner_only_atomically(&path, &bytes).map_err(|_| AppError::Storage(write_err.to_string()))?;
        Ok(Some(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(file_name)))
    }).await.map_err(|_| AppError::Storage("Saving stopped before it finished.".to_string()))?
}

pub async fn pick_file_dialog(app: AppHandle, title: &'static str, filter_name: &'static str, ext: &'static str) -> Result<Option<PathBuf>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).add_filter(filter_name, &[ext]).blocking_pick_file() else { return Ok(None); };
        picked.into_path().map(Some).map_err(|_| AppError::Storage("Cloak can't open files from that place.".to_string()))
    }).await.map_err(|_| AppError::Storage("File picker stopped before it finished.".to_string()))?
}

pub async fn save_file_path_dialog(app: AppHandle, title: &'static str, file_name: &'static str, filter_name: &'static str, ext: &'static str) -> Result<Option<PathBuf>, AppError> {
    tokio::task::spawn_blocking(move || {
        let Some(picked) = app.dialog().file().set_title(title).set_file_name(file_name).add_filter(filter_name, &[ext]).blocking_save_file()
        else { return Ok(None); };
        picked.into_path().map(Some).map_err(|e| AppError::InvalidInput(e.to_string()))
    }).await.map_err(|_| AppError::InvalidInput("Background export interrupted.".to_string()))?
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
    #[cfg(target_os = "linux")] { cloak_core::configure_child_death_signal(command.as_std_mut()); }
    let label = if cfg!(windows) { "Windows PowerShell" } else { "System command" };
    let child = command.spawn().map_err(|_| format!("{label} didn't start."))?;
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(_)) => Err(format!("{label} stopped answering.")),
        Err(_) => Err(format!("{label} didn't answer within {} seconds.", limit.as_secs())),
    }
}

#[cfg(windows)]
pub fn system_powershell() -> Result<PathBuf, String> {
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32; }
    use std::os::windows::ffi::OsStringExt;
    let mut dir = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if n == 0 || n >= dir.len() { return Err("Windows system tools are unavailable.".into()); }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&dir[..n])).join("WindowsPowerShell/v1.0/powershell.exe"))
}

#[cfg(windows)]
pub async fn run_powershell(script: &'static str, input: Option<(&'static str, &std::ffi::OsStr)>) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(system_powershell()?);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW);
    if let Some((k, v)) = input { cmd.env(k, v); }
    let out = run_bounded(cmd, POWERSHELL_LIMIT).await?;
    if !out.status.success() { return Err("Windows PowerShell stopped before it finished.".to_string()); }
    Ok(String::from_utf8_lossy(&out.stdout).trim().trim_start_matches('\u{feff}').to_string())
}

#[cfg(windows)]
pub mod win_registry {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    #[derive(Clone, Copy)]
    pub enum Hive { CurrentUser, LocalMachine }
    impl Hive {
        fn key(self) -> HKEY { match self { Self::CurrentUser => HKEY_CURRENT_USER, Self::LocalMachine => HKEY_LOCAL_MACHINE } }
    }
    pub fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() }
    pub fn read_text(hive: Hive, key: &str, name: &str) -> Option<String> {
        let (k, n, mut buf) = (wide(key), wide(name), [0u16; 1024]);
        let mut bytes = std::mem::size_of_val(&buf) as u32;
        // SAFETY: `k` and `n` are NUL-terminated UTF-16; `bytes` holds `buf` byte length.
        if unsafe { RegGetValueW(hive.key(), k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) } != ERROR_SUCCESS {
            return None;
        }
        String::from_utf16_lossy(&buf[..(bytes as usize / 2).min(buf.len())]).split('\0').next().map(str::to_string)
    }
    pub fn read_first_byte(hive: Hive, key: &str, name: &str) -> Option<u8> {
        let (k, n, mut buf) = (wide(key), wide(name), [0u8; 64]);
        let mut bytes = buf.len() as u32;
        // SAFETY: `k` and `n` are NUL-terminated UTF-16; `bytes` holds `buf` byte length.
        let ok = unsafe { RegGetValueW(hive.key(), k.as_ptr(), n.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
        (ok == ERROR_SUCCESS && bytes > 0).then_some(buf[0])
    }
    pub fn write_text(hive: Hive, key: &str, name: &str, value: &str) {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        // SAFETY: `k`, `n`, `v` are NUL-terminated UTF-16 with matching byte count.
        unsafe { RegSetKeyValueW(hive.key(), k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), std::mem::size_of_val(v.as_slice()) as u32); }
    }
    pub fn delete_value(hive: Hive, key: &str, name: &str) {
        let (k, n) = (wide(key), wide(name));
        // SAFETY: `k` and `n` are NUL-terminated UTF-16.
        unsafe { RegDeleteKeyValueW(hive.key(), k.as_ptr(), n.as_ptr()); }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_runs_end_at_the_limit() {
        let started = std::time::Instant::now();
        let mut sleep = tokio::process::Command::new("sleep");
        sleep.arg("5");
        assert!(run_bounded(sleep, Duration::from_millis(200)).await.is_err() && started.elapsed() < Duration::from_secs(2));
        let mut echo = tokio::process::Command::new("echo");
        echo.arg("hi");
        assert_eq!(run_bounded(echo, Duration::from_secs(5)).await.unwrap().stdout, b"hi\n");
    }
}
