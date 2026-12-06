//! Launch at login (plan row 125): Cloak's place among the apps Windows starts when its
//! owner signs in, as the Mac's `LoginItem` (`RegentsCloak/AppSettings.swift:1787`).
//! Windows keeps the entry in the signed-in user's `Run` key and, beside it, whether its
//! owner turned it off in Startup Apps. The switch always shows what Windows has now.

use crate::AppError;

/// The word after Cloak's path in its startup entry. Started with it, Cloak opens in the
/// tray without its window.
pub use cloak_core::control::BACKGROUND_FLAG;

#[cfg(windows)]
mod entry {
    use crate::win_registry::{Hive, delete_value, read_first_byte, read_text, write_text};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "Regents Cloak";

    /// What Windows runs at sign-in: this copy of Cloak, opening in the tray.
    fn command() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" {}", exe.display(), super::BACKGROUND_FLAG))
    }

    /// Whether Windows starts this copy of Cloak at sign-in: its entry is there, and its
    /// owner has not turned it off in Startup Apps, which marks that with an odd first byte.
    pub fn is_on() -> bool {
        let listed = command()
            .is_some_and(|command| read_text(Hive::CurrentUser, RUN_KEY, NAME) == Some(command));
        let turned_off = read_first_byte(Hive::CurrentUser, APPROVED_KEY, NAME)
            .is_some_and(|mark| mark % 2 == 1);
        listed && !turned_off
    }

    /// Adds the entry, and clears a mark that it was turned off in Startup Apps, or
    /// removes both.
    pub fn set(on: bool) {
        match command() {
            Some(command) if on => write_text(Hive::CurrentUser, RUN_KEY, NAME, &command),
            _ => delete_value(Hive::CurrentUser, RUN_KEY, NAME),
        }
        delete_value(Hive::CurrentUser, APPROVED_KEY, NAME);
    }
}

#[cfg(target_os = "linux")]
mod entry {
    use std::path::PathBuf;

    use cloak_core::storage;

    pub fn is_on() -> bool {
        let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let home = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        crate::linux_autostart_desktop_path(xdg.as_deref(), &home).is_file()
    }

    pub fn set(on: bool) {
        let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let home = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("regents-cloak"));
        let _ = crate::set_linux_autostart_in(xdg.as_deref(), &home, &exe, on);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod entry {
    pub fn is_on() -> bool {
        false
    }

    pub fn set(_on: bool) {}
}

/// Adds Cloak to the apps Windows starts at sign-in, or takes it out, and returns what
/// Windows has after. Says so when Windows did not do it, in the Mac's words.
pub fn turn(on: bool) -> Result<bool, AppError> {
    entry::set(on);
    let os_name = if cfg!(target_os = "linux") {
        "Linux"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Windows"
    };
    match (entry::is_on(), on) {
        (false, true) => Err(AppError::InvalidInput(format!(
            "{os_name} didn't add Cloak to its startup apps."
        ))),
        (true, false) => Err(AppError::InvalidInput(format!(
            "{os_name} didn't take Cloak out of its startup apps."
        ))),
        (now, _) => Ok(now),
    }
}

/// Whether Windows starts Cloak when its owner signs in.
#[tauri::command]
pub async fn get_launch_at_login() -> Result<bool, AppError> {
    Ok(entry::is_on())
}

/// Turns Launch at login on or off.
#[tauri::command]
pub async fn set_launch_at_login(on: bool) -> Result<bool, AppError> {
    turn(on)
}
