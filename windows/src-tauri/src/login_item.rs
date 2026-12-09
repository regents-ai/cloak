//! Launch-at-login registration for Windows (`Run` / `StartupApproved\Run`) and Linux XDG autostart.
use crate::AppError;
pub use cloak_core::control::BACKGROUND_FLAG;

#[cfg(windows)]
mod entry {
    use crate::platform_io::win_registry::{Hive, delete_value, read_first_byte, read_text, write_text};
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "Regents Cloak";

    fn command() -> Option<String> {
        Some(format!("\"{}\" {}", std::env::current_exe().ok()?.display(), super::BACKGROUND_FLAG))
    }
    pub fn is_on() -> bool {
        let listed = command().is_some_and(|cmd| read_text(Hive::CurrentUser, RUN_KEY, NAME) == Some(cmd));
        let off = read_first_byte(Hive::CurrentUser, APPROVED_KEY, NAME).is_some_and(|m| m % 2 == 1);
        listed && !off
    }
    pub fn set(on: bool) {
        match command() {
            Some(cmd) if on => write_text(Hive::CurrentUser, RUN_KEY, NAME, &cmd),
            _ => delete_value(Hive::CurrentUser, RUN_KEY, NAME),
        }
        delete_value(Hive::CurrentUser, APPROVED_KEY, NAME);
    }
}

#[cfg(any(target_os = "linux", test))]
fn resolve_linux_autostart_exe(appimage: Option<&std::ffi::OsStr>, current: std::path::PathBuf) -> std::path::PathBuf {
    appimage.filter(|p| !p.is_empty()).map(std::path::PathBuf::from).unwrap_or(current)
}
#[cfg(any(target_os = "linux", test))]
fn linux_autostart_entry_valid(content: &str) -> bool {
    content.lines().find_map(|l| l.strip_prefix("Exec=")).is_some_and(|exec| {
        let target = exec.trim().strip_prefix('"').and_then(|s| s.split('"').next()).unwrap_or_else(|| exec.split_whitespace().next().unwrap_or(""));
        !target.is_empty() && !target.starts_with("/tmp/.mount_") && (!target.starts_with('/') || std::path::Path::new(target).exists())
    })
}
#[cfg(target_os = "linux")]
mod entry {
    use std::path::PathBuf;
    fn paths() -> (Option<PathBuf>, PathBuf) { (std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from), cloak_core::storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."))) }
    pub fn is_on() -> bool { let (x, h) = paths(); std::fs::read_to_string(crate::linux_autostart_desktop_path(x.as_deref(), &h)).is_ok_and(|c| super::linux_autostart_entry_valid(&c)) }
    pub fn set(on: bool) {
        let (x, h) = paths();
        let exe = super::resolve_linux_autostart_exe(std::env::var_os("APPIMAGE").as_deref(), std::env::current_exe().unwrap_or_else(|_| PathBuf::from("regents-cloak")));
        let _ = crate::set_linux_autostart_in(x.as_deref(), &h, &exe, on);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod entry { pub fn is_on() -> bool { false } pub fn set(_on: bool) {} }

pub fn turn(on: bool) -> Result<bool, AppError> {
    entry::set(on);
    let os = if cfg!(target_os = "linux") { "Linux" } else if cfg!(target_os = "macos") { "macOS" } else { "Windows" };
    match (entry::is_on(), on) {
        (false, true) => Err(AppError::InvalidInput(format!("{os} didn't add Cloak to its startup apps."))),
        (true, false) => Err(AppError::InvalidInput(format!("{os} didn't take Cloak out of its startup apps."))),
        (now, _) => Ok(now),
    }
}

tauri_async_cmd!(pub get_launch_at_login() -> Result<bool, AppError> => Ok(entry::is_on()));
tauri_async_cmd!(pub set_launch_at_login(on: bool) -> Result<bool, AppError> => turn(on));
#[cfg(test)]
#[test]
fn linux_autostart_prefers_appimage_and_rejects_stale_mount() {
    assert_eq!(resolve_linux_autostart_exe(Some(std::ffi::OsStr::new("/home/u/Cloak.AppImage")), "/tmp/.mount_x/cloak".into()), std::path::PathBuf::from("/home/u/Cloak.AppImage"));
    assert!(!linux_autostart_entry_valid("Exec=\"/tmp/.mount_abc/usr/bin/regents-cloak\" --background\n") && linux_autostart_entry_valid("Exec=\"regents-cloak\" --background\n"));
}
