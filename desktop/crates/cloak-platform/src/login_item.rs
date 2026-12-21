#![cfg(any(windows, target_os = "linux"))]

use LoginItem::*;
use std::env;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LoginItem {
    #[default]
    Unavailable,
    Off,
    On,
    NeedsApproval,
}

impl LoginItem {
    pub fn current() -> Self {
        launch_at_login(None).unwrap_or_default()
    }

    pub fn set(enabled: bool) -> Self {
        launch_at_login(Some(enabled)).unwrap_or_default()
    }

    pub fn open_settings() {}
}

#[cfg(target_os = "linux")]
fn launch_at_login(change: Option<bool>) -> Option<LoginItem> {
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".config")))?;
    let exe = env::var_os("APPIMAGE").map_or(env::current_exe().ok()?, PathBuf::from);
    linux_in(&root, &exe, change)
}

#[cfg(target_os = "linux")]
pub fn linux_in(root: &Path, exe: &Path, change: Option<bool>) -> Option<LoginItem> {
    use std::{fs, io::Write};

    let dir = root.join("autostart");
    let path = dir.join("sh.regents.cloak.gpui.desktop");
    let cmd = exe
        .to_str()
        .filter(|s| !s.contains(['\\', '"', '$', '`', '%', '\n', '\r']))?;
    if !root.is_absolute() || !exe.is_absolute() || !exe.is_file() || path.is_symlink() {
        return None;
    }
    let entry = format!("[Desktop Entry]\nType=Application\nName=Regents Cloak\nExec=\"{cmd}\"\n");
    let disabled = ["Hidden=true", "X-GNOME-Autostart-enabled=false"];
    let read = || match fs::read_to_string(&path) {
        Ok(s) if s == entry => Some(On),
        Ok(s) if s.lines().any(|l| disabled.contains(&l.trim())) => Some(NeedsApproval),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Off),
        _ => None,
    };
    let _ = match (read()?, change) {
        (Off, Some(true)) => fs::create_dir_all(dir)
            .and_then(|_| fs::File::create_new(&path))
            .and_then(|mut f| f.write_all(entry.as_bytes())),
        (On, Some(false)) => fs::remove_file(&path),
        (state, _) => return Some(state),
    };
    read()
}

#[cfg(windows)]
fn launch_at_login(change: Option<bool>) -> Option<LoginItem> {
    use windows_sys::{Win32::System::Registry::*, core::w};
    let hkcu = HKEY_CURRENT_USER;
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = w!("Regents Cloak GPUI");
    let exe = env::current_exe().ok()?;
    let cmd: Vec<_> = format!("\"{}\"\0", exe.to_str()?).encode_utf16().collect();
    let bytes = cmd.len() as u32 * 2;
    let mut data = [0u16; 261];
    let mut len = std::mem::size_of_val(&data) as u32;
    let ptr = data.as_mut_ptr();
    let status = unsafe {
        RegGetValueW(
            hkcu,
            key,
            name,
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            ptr.cast(),
            &mut len,
        )
    };
    let state = match status {
        0 if bytes == len && data.starts_with(&cmd) => On,
        2 if cmd.len() <= data.len() => Off,
        _ => return None,
    };
    match (state, change) {
        (Off, Some(true)) => unsafe {
            RegSetKeyValueW(hkcu, key, name, REG_SZ, cmd.as_ptr().cast(), bytes)
        },
        (On, Some(false)) => unsafe { RegDeleteKeyValueW(hkcu, key, name) },
        _ => return Some(state),
    };
    launch_at_login(None)
}
