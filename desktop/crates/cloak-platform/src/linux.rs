//! Linux platform adapters: Freedesktop Secret Service (`oo7`), Polkit/PAM presence,
//! pure D-Bus `ksni` tray (**ZERO GTK3**), Wayland clipboard guard,
//! bubblewrap + Landlock + AppArmor + `PR_SET_PDEATHSIG` confinement, and X11/Wayland hotkeys.

use crate::{
    ConfinementAdapter, ConfinementPlan, ConfinementStatus, GlobalHotkeyBackendStatus,
    GlobalHotkeyScope, GlobalHotkeySpec, OwnerPresenceAuth, OwnerPresenceResult, PlatformError,
    SandboxBackend, SecretVault, check_read_only_vault, map_hotkey_modifiers,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const LINUX_POLKIT_ACTION_AUTHORIZE_TX: &str = "sh.regents.cloak.authorize-tx";
pub const LINUX_POLKIT_ACTION_REVEAL_KEY: &str = "sh.regents.cloak.reveal-key";
pub const LINUX_POLKIT_ACTION_SECRETS_BROKER: &str = "sh.regents.cloak.secrets-broker";
pub const LINUX_POLKIT_ACTION_UNLOCK_WALLET: &str = "sh.regents.cloak.unlock-wallet";
pub const LINUX_POLKIT_ACTION_EXPORT_VAULT: &str = "sh.regents.cloak.export-vault";
pub const LINUX_POLKIT_ACTION_ID: &str = LINUX_POLKIT_ACTION_AUTHORIZE_TX;
pub const LINUX_POLKIT_POLICY_PATH: &str = "/usr/share/polkit-1/actions/sh.regents.cloak.policy";
pub const LINUX_KSNI_INTERFACE: &str = "org.kde.StatusNotifierItem";

/// Freedesktop Secret Service (`oo7`) vault enforcing `CLKSEC02` non-destructive lock checks.
#[derive(Debug, Clone)]
pub struct LinuxOo7SecretVault {
    pub collection_label: String,
    pub read_only: bool,
}

impl Default for LinuxOo7SecretVault {
    fn default() -> Self {
        Self {
            collection_label: "default".into(),
            read_only: false,
        }
    }
}

impl SecretVault for LinuxOo7SecretVault {
    fn get_secret(&self, _: &str, _: &str) -> Result<Option<String>, PlatformError> {
        Err(PlatformError::Unavailable(
            "Linux Freedesktop Secret Service read is not wired in this build.".into(),
        ))
    }

    fn set_secret(&self, _: &str, _: &str, _: &str) -> Result<(), PlatformError> {
        check_read_only_vault(self.read_only, "write", "Linux Secret Service")?;
        Err(PlatformError::Unavailable(
            "Linux Freedesktop Secret Service write is not wired in this build.".into(),
        ))
    }

    fn delete_secret(&self, _: &str, _: &str) -> Result<bool, PlatformError> {
        check_read_only_vault(self.read_only, "delete", "Linux Secret Service")?;
        Err(PlatformError::Unavailable(
            "Linux Freedesktop Secret Service delete is not wired in this build.".into(),
        ))
    }
}

#[derive(Debug, Default, Clone)]
pub struct LinuxPolkitPamAuth;

impl LinuxPolkitPamAuth {
    pub fn is_polkit_policy_installed(&self) -> bool {
        let fixed = [
            LINUX_POLKIT_POLICY_PATH,
            "/usr/local/share/polkit-1/actions/sh.regents.cloak.policy",
            "/run/current-system/sw/share/polkit-1/actions/sh.regents.cloak.policy",
        ];
        fixed.iter().any(|p| Path::new(p).is_file())
            || std::env::var_os("XDG_DATA_DIRS").is_some_and(|dirs| {
                std::env::split_paths(&dirs).any(|dir| {
                    dir.join("polkit-1/actions/sh.regents.cloak.policy")
                        .is_file()
                })
            })
    }
}

/// Maps an owner-presence prompt reason to the matching Cloak Polkit action ID.
pub fn polkit_action_for_reason(reason: &str) -> &'static str {
    let lower = reason.trim().to_ascii_lowercase();
    if lower.starts_with("confirm it is you to authorize")
        || lower.starts_with("confirm it's you to authorize")
    {
        return LINUX_POLKIT_ACTION_AUTHORIZE_TX;
    }
    if lower.contains("private key") || lower.contains("recovery phrase") {
        LINUX_POLKIT_ACTION_REVEAL_KEY
    } else if lower.contains("export") || lower.contains("backup") {
        LINUX_POLKIT_ACTION_EXPORT_VAULT
    } else if lower.contains("unlock") {
        LINUX_POLKIT_ACTION_UNLOCK_WALLET
    } else if lower.contains("secret") || lower.contains("ssh key") || lower.contains("log into") {
        LINUX_POLKIT_ACTION_SECRETS_BROKER
    } else {
        LINUX_POLKIT_ACTION_AUTHORIZE_TX
    }
}

/// Extracts process start time (field 22) from `/proc/self/stat` for race-free Polkit `--process`.
pub fn parse_proc_stat_start_time(stat_line: &str) -> Option<&str> {
    stat_line
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

/// Formats the `pkcheck --process` subject tuple (`pid,start_time,uid` when available).
pub fn format_polkit_process_subject(
    pid: u32,
    start_time: Option<&str>,
    uid: Option<u32>,
) -> String {
    match (start_time, uid) {
        (Some(start), Some(u)) => format!("{pid},{start},{u}"),
        (Some(start), None) => format!("{pid},{start}"),
        (None, _) => pid.to_string(),
    }
}

fn is_unregistered_polkit_action(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not registered") || lower.contains("unknown action")
}

/// Classifies `pkcheck` exit status and stderr into honest `OwnerPresenceResult` or `PlatformError`.
pub fn classify_polkit_result(
    code: Option<i32>,
    stderr: &str,
    action_id: &str,
    auth_generation: u64,
) -> Result<OwnerPresenceResult, PlatformError> {
    if code == Some(0) {
        return Ok(OwnerPresenceResult {
            auth_generation,
            verified: true,
            mechanism: "polkit_pam".into(),
        });
    }
    let lower = stderr.to_ascii_lowercase();
    if ["dismissed", "canceled", "cancelled"]
        .iter()
        .any(|k| lower.contains(k))
    {
        return Err(PlatformError::AuthDenied(
            "Linux Polkit owner authentication was cancelled.".into(),
        ));
    }
    if is_unregistered_polkit_action(stderr) {
        return Err(PlatformError::Unavailable(format!(
            "Cloak Polkit policy ({action_id}) is not installed at {LINUX_POLKIT_POLICY_PATH}."
        )));
    }
    if lower.contains("no authentication agent") {
        return Err(PlatformError::Unavailable(
            "No Polkit authentication agent is running on this Linux desktop.".into(),
        ));
    }
    if lower.contains("not authorized") {
        return Err(PlatformError::AuthDenied(
            "Linux Polkit denied owner authentication.".into(),
        ));
    }
    let detail = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map_or_else(String::new, |l| format!(": {l}"));
    Err(PlatformError::Unavailable(format!(
        "Linux Polkit owner authentication failed (status {code:?}){detail}"
    )))
}

#[cfg(target_os = "linux")]
fn resolve_pkcheck_binary() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    [
        "/usr/bin/pkcheck",
        "/bin/pkcheck",
        "/run/current-system/sw/bin/pkcheck",
    ]
    .into_iter()
    .find_map(|candidate| {
        let canon = std::fs::canonicalize(candidate).ok()?;
        let meta = std::fs::symlink_metadata(&canon).ok()?;
        let mode = meta.permissions().mode();
        (meta.file_type().is_file()
            && meta.uid() == 0
            && (mode & 0o111) != 0
            && (mode & 0o022) == 0)
            .then_some(canon)
    })
}

#[cfg(target_os = "linux")]
fn run_pkcheck_bounded(
    pkcheck: &Path,
    action_id: &str,
    subject: &str,
) -> Result<(Option<i32>, String), PlatformError> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let mut child = Command::new(pkcheck)
        .env_clear()
        .args([
            "--action-id",
            action_id,
            "--process",
            subject,
            "--allow-user-interaction",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                PlatformError::Unavailable(
                    "Linux Polkit (pkcheck) is not installed on this system.".into(),
                )
            } else {
                PlatformError::Unavailable(format!("failed to start Polkit prompt: {e}"))
            }
        })?;
    let stderr_reader = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err.read_to_string(&mut buf);
            buf
        })
    });
    let status = crate::wait_child_bounded(
        &mut child,
        Duration::from_secs(120),
        25,
        || PlatformError::AuthDenied("Linux Polkit owner authentication timed out.".into()),
        |e| PlatformError::Unavailable(format!("failed waiting for Polkit prompt: {e}")),
    );
    let stderr_buf = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status?.code(), stderr_buf))
}

impl OwnerPresenceAuth for LinuxPolkitPamAuth {
    fn verify_presence(
        &self,
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        if reason.trim().is_empty() {
            return Err(PlatformError::InvalidInput(
                "Polkit/PAM requires a reason".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt as _;
            let pkcheck = resolve_pkcheck_binary().ok_or_else(|| {
                PlatformError::Unavailable(
                    "Linux Polkit (pkcheck) is not installed on this system.".into(),
                )
            })?;
            let stat_raw = std::fs::read_to_string("/proc/self/stat").ok();
            let start = stat_raw.as_deref().and_then(parse_proc_stat_start_time);
            let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
            let subject = format_polkit_process_subject(std::process::id(), start, uid);
            let action_id = polkit_action_for_reason(reason);
            let (code, stderr) = run_pkcheck_bounded(&pkcheck, action_id, &subject)?;
            if action_id != LINUX_POLKIT_ACTION_AUTHORIZE_TX
                && is_unregistered_polkit_action(&stderr)
            {
                let (fb_code, fb_err) =
                    run_pkcheck_bounded(&pkcheck, LINUX_POLKIT_ACTION_AUTHORIZE_TX, &subject)?;
                let reported = if is_unregistered_polkit_action(&fb_err) {
                    action_id
                } else {
                    LINUX_POLKIT_ACTION_AUTHORIZE_TX
                };
                return classify_polkit_result(fb_code, &fb_err, reported, auth_generation);
            }
            classify_polkit_result(code, &stderr, action_id, auth_generation)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = auth_generation;
            Err(PlatformError::Unsupported("non-Linux host"))
        }
    }
}

/// Pure D-Bus `ksni` (`org.kde.StatusNotifierItem` + `com.canonical.dbusmenu`) — ZERO GTK3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxKsniTrayModel {
    pub id: String,
    pub title: String,
    pub status: KsniStatus,
    pub icon_name: String,
    pub requires_zero_gtk3: bool,
    pub menu_items: Vec<KsniMenuItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KsniStatus {
    Passive,
    Active,
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KsniMenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub is_separator: bool,
    pub action_key: String,
}

impl LinuxKsniTrayModel {
    pub fn build(
        profile_label: &str,
        apps_paused: bool,
        door_port: u16,
        locked: bool,
        update_allowed: bool,
    ) -> Self {
        let host = format!("Cloak Incognito · localhost:{door_port}");
        let toggle = if apps_paused {
            "Turn On Cloak Incognito"
        } else {
            "Pause Cloak Incognito"
        };
        let updates = if update_allowed {
            "Check for Updates…"
        } else {
            "Updates Paused by Privacy Profile"
        };
        let rows = [
            (1, host.as_str(), false, false, "status.host"),
            (2, toggle, true, false, "tray.toggle_pause"),
            (3, "", false, true, "sep.1"),
            (4, "Open Cloak", true, false, "tray.show_chat"),
            (5, "Settings…", true, false, "tray.show_settings"),
            (6, updates, update_allowed, false, "tray.check_updates"),
            (7, "Lock Now", !locked, false, "tray.lock_now"),
            (8, "Quit Regents Cloak", true, false, "tray.quit"),
        ];
        Self {
            id: "sh.regents.cloak".into(),
            title: format!("Regents Cloak ({profile_label})"),
            status: if locked || apps_paused {
                KsniStatus::NeedsAttention
            } else {
                KsniStatus::Active
            },
            icon_name: if apps_paused {
                "regents-cloak-paused"
            } else {
                "regents-cloak"
            }
            .into(),
            requires_zero_gtk3: true,
            menu_items: rows
                .into_iter()
                .map(
                    |(id, label, enabled, is_separator, action_key)| KsniMenuItem {
                        id,
                        label: label.into(),
                        enabled,
                        is_separator,
                        action_key: action_key.into(),
                    },
                )
                .collect(),
        }
    }
}

crate::impl_owned_clipboard_guard!(LinuxClipboardGuard);

impl LinuxClipboardGuard {
    pub fn is_wayland_session() -> bool {
        crate::env_nonempty("WAYLAND_DISPLAY")
    }
}

#[derive(Debug, Default, Clone)]
pub struct LinuxConfinementAdapter;

impl LinuxConfinementAdapter {
    pub fn detect_ubuntu_apparmor_userns_restriction() -> bool {
        std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
            .is_ok_and(|s| s.trim() == "1")
    }

    pub fn detect_bwrap_available() -> bool {
        ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"]
            .into_iter()
            .any(|p| Path::new(p).is_file())
    }

    pub fn detect_kvm_available() -> bool {
        Path::new("/dev/kvm").exists()
    }
}

impl ConfinementAdapter for LinuxConfinementAdapter {
    fn probe_status(&self) -> ConfinementStatus {
        let is_linux = cfg!(target_os = "linux");
        let bwrap = is_linux && Self::detect_bwrap_available();
        let apparmor_restricted = is_linux && Self::detect_ubuntu_apparmor_userns_restriction();
        let kvm = is_linux && Self::detect_kvm_available();
        let active = bwrap && !apparmor_restricted;
        ConfinementStatus {
            backend: SandboxBackend::LinuxBwrapLandlockAppArmor,
            available: active,
            enforces_child_death_signal: is_linux,
            network_isolation_supported: active,
            vm_hypervisor_label: if kvm {
                "KVM (/dev/kvm) + pinned Firecracker (virtio initramfs)"
            } else {
                "KVM unavailable (/dev/kvm not accessible)"
            }
            .into(),
            summary: if !is_linux {
                "Linux confinement inactive on this host OS."
            } else if !bwrap {
                "bubblewrap (bwrap) not installed; install bubblewrap for full worker isolation."
            } else if apparmor_restricted {
                "AppArmor restricts unprivileged userns; install Cloak AppArmor profile for bwrap."
            } else {
                "bubblewrap + Landlock + PR_SET_PDEATHSIG active."
            }
            .into(),
        }
    }

    fn validate_plan(&self, plan: &ConfinementPlan) -> Result<(), PlatformError> {
        if plan.worker_name.trim().is_empty() {
            return Err(PlatformError::InvalidInput("worker name required".into()));
        }
        if !plan.die_with_parent {
            return Err(PlatformError::InvalidInput(
                "Linux workers must set PR_SET_PDEATHSIG (die_with_parent = true)".into(),
            ));
        }
        Ok(())
    }
}

/// Honestly classifies Linux global hotkey availability from session environment variables.
/// Wayland is checked FIRST so XWayland's `DISPLAY` never pretends global key grabs work.
pub fn detect_linux_hotkey_status_from_env(
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> GlobalHotkeyBackendStatus {
    let is_wayland = xdg_session_type
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("wayland"))
        || wayland_display
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    if is_wayland {
        crate::hotkey_status(
            GlobalHotkeyScope::InAppOnly,
            "Wayland compositor",
            "In-app only (Wayland session)",
            "Wayland blocks background global key grabs by design; shortcuts remain active \
             whenever a Cloak window has focus.",
        )
    } else if x11_display.map(str::trim).is_some_and(|s| !s.is_empty()) {
        crate::hotkey_status(
            GlobalHotkeyScope::Global,
            "X11 (libX11 XGrabKey)",
            "Global",
            "X11 global key grabs active across desktop windows.",
        )
    } else {
        crate::hotkey_status(
            GlobalHotkeyScope::InAppOnly,
            "Headless Linux session",
            "In-app only (no X11 display)",
            "No X11 DISPLAY detected; shortcuts remain active inside Cloak windows.",
        )
    }
}

const X11_NAMED_KEYSYMS: &[(&str, u64)] = &[
    ("space", 0x0020),
    ("enter", 0xFF0D),
    ("tab", 0xFF09),
    ("escape", 0xFF1B),
    ("backspace", 0xFF08),
    ("delete", 0xFFFF),
    ("left", 0xFF51),
    ("up", 0xFF52),
    ("right", 0xFF53),
    ("down", 0xFF54),
];

/// Converts a validated `GlobalHotkeySpec` into X11 `(KeySym, modifier_mask)`.
pub fn linux_x11_keysym_and_mods(spec: &GlobalHotkeySpec) -> Result<(u64, u32), PlatformError> {
    let (key, mods) = map_hotkey_modifiers(spec, [1 << 6, 1 << 0, 1 << 3, 1 << 2], "Linux")?;
    let keysym = if let [b] = key.as_bytes()
        && b.is_ascii_graphic()
    {
        u64::from(*b)
    } else if let Some(num) = key
        .strip_prefix('f')
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        0xFFBE + (num - 1)
    } else {
        X11_NAMED_KEYSYMS
            .iter()
            .find_map(|&(k, sym)| (k == key).then_some(sym))
            .ok_or_else(|| {
                PlatformError::InvalidInput(format!(
                    "key '{key}' cannot be bound as an X11 global hotkey"
                ))
            })?
    };
    Ok((keysym, mods))
}

#[cfg(target_os = "linux")]
mod linux_sys {
    use std::ffi::{c_char, c_int, c_ulong, c_void};
    use std::ptr;

    pub(super) const POLLIN: i16 = 0x0001;
    pub(super) const POLL_FATAL: i16 = 0x0008 | 0x0010 | 0x0020;
    pub(super) const RTLD_LAZY: c_int = 1;
    pub(super) const RTLD_LOCAL: c_int = 0;
    const F_SETFD: c_int = 2;
    const FD_CLOEXEC: c_int = 1;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    const F_SETFL: c_int = 4;
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    const O_NONBLOCK: c_int = 0o4000;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    #[link(name = "dl")]
    unsafe extern "C" {
        pub(super) fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        pub(super) fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub(super) fn dlclose(handle: *mut c_void) -> c_int;
    }

    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        fn pipe(fds: *mut c_int) -> c_int;
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        pub(super) fn close(fd: c_int) -> c_int;
    }

    pub(super) fn poll_worker(source: i32, wake: i32) -> std::io::Result<[i16; 2]> {
        let mut fds = [source, wake].map(|fd| PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        });
        if unsafe { poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fds.map(|fd| fd.revents))
    }

    pub(super) struct WakeRx(c_int);

    impl WakeRx {
        pub(super) fn fd(&self) -> c_int {
            self.0
        }

        pub(super) fn drain(&self) {
            let mut buf = [0u8; 32];
            let _ = unsafe { read(self.0, buf.as_mut_ptr().cast(), buf.len()) };
        }
    }

    impl Drop for WakeRx {
        fn drop(&mut self) {
            unsafe { close(self.0) };
        }
    }

    pub(super) struct WakeTx(c_int);

    impl WakeTx {
        pub(super) fn signal(&self) {
            let b = 1u8;
            let _ = unsafe { write(self.0, ptr::from_ref(&b).cast(), 1) };
        }
    }

    impl Drop for WakeTx {
        fn drop(&mut self) {
            unsafe { close(self.0) };
        }
    }

    pub(super) fn wake_pipe(nonblocking: bool) -> Option<(WakeRx, WakeTx)> {
        let mut fds = [-1 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        if nonblocking {
            for fd in fds {
                unsafe { fcntl(fd, F_SETFD, FD_CLOEXEC) };
                #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                unsafe {
                    fcntl(fd, F_SETFL, O_NONBLOCK);
                }
            }
        }
        Some((WakeRx(fds[0]), WakeTx(fds[1])))
    }

    macro_rules! dl_library {
        ($name:ident, $soname:expr, {
            $($field:ident => $sym:literal : unsafe extern "C" fn($($arg:ty),*) $(-> $ret:ty)?;)+
        }) => {
            struct $name {
                dl: *mut std::ffi::c_void,
                $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            }
            impl $name {
                fn load() -> Option<Self> {
                    let dl = unsafe {
                        $crate::linux::linux_sys::dlopen(
                            $soname.as_ptr(),
                            $crate::linux::linux_sys::RTLD_LAZY
                                | $crate::linux::linux_sys::RTLD_LOCAL,
                        )
                    };
                    if dl.is_null() {
                        return None;
                    }
                    let loaded = (|| unsafe {
                        $(
                            let p = $crate::linux::linux_sys::dlsym(dl, $sym.as_ptr());
                            if p.is_null() {
                                return None;
                            }
                            let $field = std::mem::transmute::<
                                *mut std::ffi::c_void,
                                unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                            >(p);
                        )+
                        Some(Self { dl, $($field,)+ })
                    })();
                    if loaded.is_none() {
                        unsafe { $crate::linux::linux_sys::dlclose(dl) };
                    }
                    loaded
                }
            }
            impl Drop for $name {
                fn drop(&mut self) {
                    if !self.dl.is_null() {
                        unsafe { $crate::linux::linux_sys::dlclose(self.dl) };
                        self.dl = std::ptr::null_mut();
                    }
                }
            }
        };
    }
    pub(super) use dl_library;
}

#[cfg(target_os = "linux")]
mod linux_hotkeys {
    use super::linux_sys::{
        POLL_FATAL, POLLIN, WakeRx, WakeTx, dl_library, poll_worker, wake_pipe,
    };
    use super::{detect_linux_hotkey_status_from_env, linux_x11_keysym_and_mods};
    use crate::hotkey_worker::{
        CmdQueue, HotkeyCmd, HotkeySnapshot, HotkeyWake, WorkerHandle, pop_cmd, snap_clear,
        snap_insert, snap_remove,
    };
    use crate::{
        GlobalHotkeyBackendStatus, GlobalHotkeyEvent, GlobalHotkeyRegistry, GlobalHotkeyScope,
        GlobalHotkeySpec, HotkeyEventCallback, InMemoryHotkeyRegistry, PlatformError,
        check_hotkey_conflict, hotkey_status,
    };
    use std::collections::BTreeMap;
    use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Arc, mpsc};

    const KEY_PRESS: c_int = 2;
    const GRAB_MODE_ASYNC: c_int = 1;
    const LOCK_MASK: u32 = 1 << 1;
    const MOD2_MASK: u32 = 1 << 4;
    const RELEVANT_MOD_MASK: u32 = (1 << 0) | (1 << 2) | (1 << 3) | (1 << 6);
    const BAD_ACCESS: c_int = 10;
    const LOCK_VARIANTS: [u32; 4] = [0, LOCK_MASK, MOD2_MASK, LOCK_MASK | MOD2_MASK];

    #[repr(C)]
    struct XErrorEvent {
        _type: c_int,
        _display: *mut c_void,
        _resourceid: c_ulong,
        _serial: c_ulong,
        error_code: u8,
        _request_code: u8,
        _minor_code: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct XKeyEvent {
        _event_type: c_int,
        _serial: c_ulong,
        _send_event: c_int,
        _display: *mut c_void,
        _window: c_ulong,
        _root: c_ulong,
        _subwindow: c_ulong,
        _time: c_ulong,
        _x: c_int,
        _y: c_int,
        _x_root: c_int,
        _y_root: c_int,
        state: c_uint,
        keycode: c_uint,
        _same_screen: c_int,
    }

    #[repr(C)]
    union XEvent {
        event_type: c_int,
        xkey: XKeyEvent,
        _pad: [c_long; 24],
    }

    type XErrorHandler = unsafe extern "C" fn(*mut c_void, *mut XErrorEvent) -> c_int;

    static LAST_X11_ERROR: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" fn capture_x11_error(_dpy: *mut c_void, ev: *mut XErrorEvent) -> c_int {
        if !ev.is_null() {
            LAST_X11_ERROR.store(i32::from(unsafe { (*ev).error_code }), Ordering::SeqCst);
        }
        0
    }

    dl_library!(LibX11, c"libX11.so.6", {
        open_display => c"XOpenDisplay": unsafe extern "C" fn(*const c_char) -> *mut c_void;
        close_display => c"XCloseDisplay": unsafe extern "C" fn(*mut c_void) -> c_int;
        default_root_window => c"XDefaultRootWindow": unsafe extern "C" fn(*mut c_void) -> c_ulong;
        connection_number => c"XConnectionNumber": unsafe extern "C" fn(*mut c_void) -> c_int;
        keysym_to_keycode => c"XKeysymToKeycode": unsafe extern "C" fn(*mut c_void, c_ulong) -> u8;
        grab_key => c"XGrabKey": unsafe extern "C" fn(*mut c_void, c_int, c_uint, c_ulong, c_int, c_int, c_int) -> c_int;
        ungrab_key => c"XUngrabKey": unsafe extern "C" fn(*mut c_void, c_int, c_uint, c_ulong) -> c_int;
        sync => c"XSync": unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
        pending => c"XPending": unsafe extern "C" fn(*mut c_void) -> c_int;
        next_event => c"XNextEvent": unsafe extern "C" fn(*mut c_void, *mut XEvent) -> c_int;
        set_error_handler => c"XSetErrorHandler": unsafe extern "C" fn(Option<XErrorHandler>) -> Option<XErrorHandler>;
    });

    struct GrabbedX11Key {
        keycode: c_int,
        mods: u32,
        spec: GlobalHotkeySpec,
    }

    impl HotkeyWake for WakeTx {
        fn wake(&self) -> Result<(), PlatformError> {
            self.signal();
            Ok(())
        }
    }

    type X11Worker = WorkerHandle<(u64, u32), WakeTx>;

    fn start_x11_worker(callback: HotkeyEventCallback) -> Option<X11Worker> {
        let (wake_rx, wake_tx) = wake_pipe(false)?;
        let queue = CmdQueue::default();
        let snapshot = HotkeySnapshot::default();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
        let (q_w, s_w) = (Arc::clone(&queue), Arc::clone(&snapshot));
        let handle = std::thread::Builder::new()
            .name("cloak-x11-hotkeys".into())
            .spawn(move || run_x11_worker(wake_rx, q_w, s_w, callback, ready_tx))
            .ok();
        if handle.is_some() && ready_rx.recv().unwrap_or(false) {
            return Some(WorkerHandle::new(
                wake_tx,
                queue,
                snapshot,
                handle,
                "Linux X11",
            ));
        }
        if let Some(h) = handle {
            let _ = h.join();
        }
        None
    }

    struct X11Ctx<'a> {
        x11: &'a LibX11,
        dpy: *mut c_void,
        root: c_ulong,
    }

    impl X11Ctx<'_> {
        fn ungrab_variants(&self, keycode: c_int, mods: u32) {
            for mask in LOCK_VARIANTS {
                unsafe { (self.x11.ungrab_key)(self.dpy, keycode, mods | mask, self.root) };
            }
        }
    }

    fn run_x11_worker(
        wake_rx: WakeRx,
        queue: CmdQueue<(u64, u32)>,
        snapshot: HotkeySnapshot,
        callback: HotkeyEventCallback,
        ready_tx: mpsc::SyncSender<bool>,
    ) {
        let Some(x11) = LibX11::load() else {
            let _ = ready_tx.send(false);
            return;
        };
        let dpy = unsafe { (x11.open_display)(ptr::null()) };
        if dpy.is_null() {
            let _ = ready_tx.send(false);
            return;
        }
        let ctx = X11Ctx {
            x11: &x11,
            dpy,
            root: unsafe { (x11.default_root_window)(dpy) },
        };
        let x_fd = unsafe { (x11.connection_number)(dpy) };
        let _ = ready_tx.send(true);

        let mut bindings: BTreeMap<String, GrabbedX11Key> = BTreeMap::new();
        let (mut should_exit, mut x_disconnected) = (false, false);

        while !should_exit {
            let [events, wake_events] = match poll_worker(x_fd, wake_rx.fd()) {
                Ok(ev) => ev,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if (events & POLL_FATAL) != 0 {
                x_disconnected = true;
                break;
            }
            if (wake_events & POLL_FATAL) != 0 {
                break;
            }
            if (wake_events & POLLIN) != 0 {
                wake_rx.drain();
                while let Some(cmd) = pop_cmd(&queue) {
                    match cmd {
                        HotkeyCmd::Register {
                            spec,
                            native: (keysym, mods),
                            reply,
                        } => {
                            let res = handle_x11_register(
                                &ctx,
                                &mut bindings,
                                &snapshot,
                                spec,
                                keysym,
                                mods,
                            );
                            let _ = reply.send(res);
                        }
                        HotkeyCmd::Unregister { action_id, reply } => {
                            let removed = if let Some(prev) = bindings.remove(&action_id) {
                                ctx.ungrab_variants(prev.keycode, prev.mods);
                                unsafe { (x11.sync)(dpy, 0) };
                                snap_remove(&snapshot, &action_id);
                                true
                            } else {
                                false
                            };
                            let _ = reply.send(Ok(removed));
                        }
                        HotkeyCmd::Shutdown => {
                            should_exit = true;
                            break;
                        }
                    }
                }
            }
            while !should_exit && unsafe { (x11.pending)(dpy) } > 0 {
                let mut ev = XEvent { event_type: 0 };
                unsafe { (x11.next_event)(dpy, &mut ev) };
                if unsafe { ev.event_type } == KEY_PRESS {
                    let xkey = unsafe { ev.xkey };
                    let clean_mods = xkey.state & RELEVANT_MOD_MASK;
                    if let Some(action_id) = bindings.iter().find_map(|(aid, b)| {
                        (b.keycode == xkey.keycode as c_int && b.mods == clean_mods)
                            .then(|| aid.clone())
                    }) {
                        callback(GlobalHotkeyEvent { action_id });
                    }
                }
            }
        }
        if !x_disconnected {
            for (_, prev) in bindings {
                ctx.ungrab_variants(prev.keycode, prev.mods);
            }
            unsafe {
                (x11.sync)(dpy, 0);
                (x11.close_display)(dpy);
            }
        }
        snap_clear(&snapshot);
    }

    fn handle_x11_register(
        ctx: &X11Ctx<'_>,
        bindings: &mut BTreeMap<String, GrabbedX11Key>,
        snapshot: &HotkeySnapshot,
        spec: GlobalHotkeySpec,
        keysym: u64,
        mods: u32,
    ) -> Result<(), PlatformError> {
        let (x11, dpy, root) = (ctx.x11, ctx.dpy, ctx.root);
        check_hotkey_conflict(bindings.iter().map(|(id, b)| (id, &b.spec)), &spec)?;
        let keycode = c_int::from(unsafe {
            (x11.keysym_to_keycode)(dpy, c_ulong::try_from(keysym).unwrap_or(0))
        });
        if keycode == 0 {
            return Err(PlatformError::InvalidInput(format!(
                "key '{}' is not mapped on the current X11 keyboard layout",
                spec.key
            )));
        }
        if let Some(cur) = bindings.get_mut(&spec.action_id)
            && cur.keycode == keycode
            && cur.mods == mods
        {
            cur.spec = spec.clone();
            snap_insert(snapshot, spec);
            return Ok(());
        }
        let prev_handler = unsafe { (x11.set_error_handler)(Some(capture_x11_error)) };
        LAST_X11_ERROR.store(0, Ordering::SeqCst);
        let mut grabbed = Vec::with_capacity(LOCK_VARIANTS.len());
        let mut err_code = 0;
        for mask in LOCK_VARIANTS {
            unsafe {
                (x11.grab_key)(
                    dpy,
                    keycode,
                    mods | mask,
                    root,
                    0,
                    GRAB_MODE_ASYNC,
                    GRAB_MODE_ASYNC,
                );
                (x11.sync)(dpy, 0);
            }
            let code = LAST_X11_ERROR.swap(0, Ordering::SeqCst);
            if code != 0 {
                err_code = code;
                break;
            }
            grabbed.push(mask);
        }
        if err_code != 0 {
            for mask in grabbed {
                unsafe { (x11.ungrab_key)(dpy, keycode, mods | mask, root) };
            }
            unsafe {
                (x11.sync)(dpy, 0);
                (x11.set_error_handler)(prev_handler);
            }
            let msg = if err_code == BAD_ACCESS {
                format!(
                    "Shortcut '{}' is already grabbed by X11 or another application (BadAccess).",
                    spec.display_keys
                )
            } else {
                format!(
                    "X11 refused global shortcut '{}' (X11 error {err_code}).",
                    spec.display_keys
                )
            };
            return Err(PlatformError::InvalidInput(msg));
        }
        unsafe { (x11.set_error_handler)(prev_handler) };
        if let Some(prev) = bindings.insert(
            spec.action_id.clone(),
            GrabbedX11Key {
                keycode,
                mods,
                spec: spec.clone(),
            },
        ) {
            ctx.ungrab_variants(prev.keycode, prev.mods);
            unsafe { (x11.sync)(dpy, 0) };
        }
        snap_insert(snapshot, spec);
        Ok(())
    }

    enum LinuxHotkeyMode {
        X11Global(X11Worker),
        InAppOnly(InMemoryHotkeyRegistry),
    }

    pub struct LinuxGlobalHotkeyBackend {
        status: GlobalHotkeyBackendStatus,
        mode: LinuxHotkeyMode,
    }

    impl LinuxGlobalHotkeyBackend {
        pub fn new(callback: HotkeyEventCallback) -> Self {
            let var = |k| std::env::var(k).ok();
            let (xdg, wayland, x11_disp) = (
                var("XDG_SESSION_TYPE"),
                var("WAYLAND_DISPLAY"),
                var("DISPLAY"),
            );
            let detected = detect_linux_hotkey_status_from_env(
                xdg.as_deref(),
                wayland.as_deref(),
                x11_disp.as_deref(),
            );
            if detected.scope == GlobalHotkeyScope::Global {
                if let Some(worker) = start_x11_worker(callback) {
                    return Self {
                        status: detected,
                        mode: LinuxHotkeyMode::X11Global(worker),
                    };
                }
                return Self {
                    status: hotkey_status(
                        GlobalHotkeyScope::InAppOnly,
                        "X11 (libX11 unavailable)",
                        "In-app only (X11 display unavailable)",
                        "Could not open X11 display via libX11.so.6; shortcuts remain active inside Cloak windows.",
                    ),
                    mode: LinuxHotkeyMode::InAppOnly(InMemoryHotkeyRegistry::default()),
                };
            }
            Self {
                status: detected,
                mode: LinuxHotkeyMode::InAppOnly(InMemoryHotkeyRegistry::default()),
            }
        }

        pub fn status(&self) -> GlobalHotkeyBackendStatus {
            self.status.clone()
        }
    }

    impl GlobalHotkeyRegistry for LinuxGlobalHotkeyBackend {
        fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
            match &self.mode {
                LinuxHotkeyMode::X11Global(w) => w.register(spec, linux_x11_keysym_and_mods),
                LinuxHotkeyMode::InAppOnly(mem) => mem.register(spec),
            }
        }

        fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            match &self.mode {
                LinuxHotkeyMode::X11Global(w) => w.unregister(action_id),
                LinuxHotkeyMode::InAppOnly(mem) => mem.unregister(action_id),
            }
        }

        fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
            match &self.mode {
                LinuxHotkeyMode::X11Global(w) => w.active_hotkeys(),
                LinuxHotkeyMode::InAppOnly(mem) => mem.active_hotkeys(),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux_hotkeys::LinuxGlobalHotkeyBackend;

#[cfg(target_os = "linux")]
mod linux_native_shell {
    use super::linux_sys::{
        POLL_FATAL, POLLIN, WakeRx, WakeTx, dl_library, poll_worker, wake_pipe,
    };
    use super::{KsniStatus, LINUX_KSNI_INTERFACE, LinuxKsniTrayModel};
    use crate::{
        NativeTrayConfig, PlatformError, TrayAction, TrayBackend, TrayEventCallback, TrayMenuState,
        TrayStatus, await_worker_ready, build_native_tray_menu, draw_regents_crown, env_nonempty,
    };
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::JoinHandle;

    const DBUS_BUS_SESSION: c_int = 0;
    const DBUS_NAME_FLAG_DO_NOT_QUEUE: c_uint = 0x4;
    const DBUS_HANDLER_HANDLED: c_int = 0;
    const DBUS_HANDLER_NOT_YET: c_int = 1;
    const DBUS_DISPATCH_DATA_REMAINS: c_int = 0;
    const DBUS_TYPE_BYTE: c_int = b'y' as c_int;
    const DBUS_TYPE_BOOLEAN: c_int = b'b' as c_int;
    const DBUS_TYPE_INT32: c_int = b'i' as c_int;
    const DBUS_TYPE_UINT32: c_int = b'u' as c_int;
    const DBUS_TYPE_STRING: c_int = b's' as c_int;
    const DBUS_TYPE_OBJECT_PATH: c_int = b'o' as c_int;
    const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
    const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
    const DBUS_TYPE_STRUCT: c_int = b'r' as c_int;
    const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;

    const SNI_INTROSPECT_XML: &str = concat!(
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" ",
        "\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\"><node>",
        "<interface name=\"org.kde.StatusNotifierItem\">",
        "<method name=\"Activate\"><arg name=\"x\" type=\"i\" direction=\"in\"/><arg name=\"y\" type=\"i\" direction=\"in\"/></method>",
        "<method name=\"SecondaryActivate\">",
        "<arg name=\"x\" type=\"i\" direction=\"in\"/>",
        "<arg name=\"y\" type=\"i\" direction=\"in\"/></method>",
        "<property name=\"Category\" type=\"s\" access=\"read\"/>",
        "<property name=\"Id\" type=\"s\" access=\"read\"/>",
        "<property name=\"Title\" type=\"s\" access=\"read\"/>",
        "<property name=\"Status\" type=\"s\" access=\"read\"/>",
        "<property name=\"IconName\" type=\"s\" access=\"read\"/>",
        "<property name=\"IconPixmap\" type=\"a(iiay)\" access=\"read\"/>",
        "<property name=\"ItemIsMenu\" type=\"b\" access=\"read\"/>",
        "<property name=\"Menu\" type=\"o\" access=\"read\"/>",
        "</interface></node>"
    );

    const MENU_INTROSPECT_XML: &str = concat!(
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" ",
        "\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\"><node>",
        "<interface name=\"com.canonical.dbusmenu\">",
        "<method name=\"GetLayout\"><arg type=\"i\" direction=\"in\"/><arg type=\"i\" direction=\"in\"/>",
        "<arg type=\"as\" direction=\"in\"/><arg type=\"u\" direction=\"out\"/><arg type=\"(ia{sv}av)\" direction=\"out\"/></method>",
        "<method name=\"GetGroupProperties\"><arg type=\"ai\" direction=\"in\"/>",
        "<arg type=\"as\" direction=\"in\"/><arg type=\"a(ia{sv})\" direction=\"out\"/></method>",
        "<method name=\"AboutToShow\"><arg type=\"i\" direction=\"in\"/><arg type=\"b\" direction=\"out\"/></method>",
        "<method name=\"EventGroup\"><arg type=\"a(isvu)\" direction=\"in\"/><arg type=\"ai\" direction=\"out\"/></method>",
        "<method name=\"Event\"><arg type=\"i\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/>",
        "<arg type=\"v\" direction=\"in\"/><arg type=\"u\" direction=\"in\"/></method>",
        "<property name=\"Version\" type=\"u\" access=\"read\"/>",
        "<property name=\"Status\" type=\"s\" access=\"read\"/>",
        "</interface></node>"
    );

    #[repr(C)]
    struct DBusError {
        _name: *const c_char,
        _message: *const c_char,
        _dummy: c_uint,
        _pad: *mut c_void,
    }

    #[repr(C)]
    struct DBusMessageIter {
        _d: [*mut c_void; 2],
        _u: u32,
        _i: [c_int; 9],
        _p: [*mut c_void; 2],
    }

    #[repr(C)]
    struct DBusObjectPathVTable {
        _unregister: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        _message: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int>,
        _pads: [Option<unsafe extern "C" fn(*mut c_void)>; 4],
    }

    dl_library!(LibDbus, c"libdbus-1.so.3", {
        err_init => c"dbus_error_init": unsafe extern "C" fn(*mut DBusError);
        err_free => c"dbus_error_free": unsafe extern "C" fn(*mut DBusError);
        err_is_set => c"dbus_error_is_set": unsafe extern "C" fn(*const DBusError) -> u32;
        bus_get_private => c"dbus_bus_get_private": unsafe extern "C" fn(c_int, *mut DBusError) -> *mut c_void;
        bus_request_name => c"dbus_bus_request_name": unsafe extern "C" fn(*mut c_void, *const c_char, c_uint, *mut DBusError) -> c_int;
        bus_name_has_owner => c"dbus_bus_name_has_owner": unsafe extern "C" fn(*mut c_void, *const c_char, *mut DBusError) -> u32;
        set_exit_on_disconnect => c"dbus_connection_set_exit_on_disconnect": unsafe extern "C" fn(*mut c_void, u32);
        register_path => c"dbus_connection_register_object_path":
            unsafe extern "C" fn(*mut c_void, *const c_char, *const DBusObjectPathVTable, *mut c_void) -> u32;
        unregister_path => c"dbus_connection_unregister_object_path":
            unsafe extern "C" fn(*mut c_void, *const c_char) -> u32;
        get_unix_fd => c"dbus_connection_get_unix_fd":
            unsafe extern "C" fn(*mut c_void, *mut c_int) -> u32;
        read_write => c"dbus_connection_read_write":
            unsafe extern "C" fn(*mut c_void, c_int) -> u32;
        dispatch => c"dbus_connection_dispatch":
            unsafe extern "C" fn(*mut c_void) -> c_int;
        send => c"dbus_connection_send":
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut u32) -> u32;
        call_block => c"dbus_connection_send_with_reply_and_block":
            unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut DBusError) -> *mut c_void;
        flush => c"dbus_connection_flush": unsafe extern "C" fn(*mut c_void);
        conn_close => c"dbus_connection_close": unsafe extern "C" fn(*mut c_void);
        conn_unref => c"dbus_connection_unref": unsafe extern "C" fn(*mut c_void);
        new_call => c"dbus_message_new_method_call":
            unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut c_void;
        new_return => c"dbus_message_new_method_return":
            unsafe extern "C" fn(*mut c_void) -> *mut c_void;
        new_error => c"dbus_message_new_error":
            unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> *mut c_void;
        new_signal => c"dbus_message_new_signal":
            unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> *mut c_void;
        is_call => c"dbus_message_is_method_call":
            unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> u32;
        msg_unref => c"dbus_message_unref": unsafe extern "C" fn(*mut c_void);
        iter_init => c"dbus_message_iter_init":
            unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter) -> u32;
        iter_append_init => c"dbus_message_iter_init_append":
            unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter);
        iter_next => c"dbus_message_iter_next":
            unsafe extern "C" fn(*mut DBusMessageIter) -> u32;
        iter_recurse => c"dbus_message_iter_recurse":
            unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter);
        iter_arg_type => c"dbus_message_iter_get_arg_type":
            unsafe extern "C" fn(*mut DBusMessageIter) -> c_int;
        iter_get_basic => c"dbus_message_iter_get_basic":
            unsafe extern "C" fn(*mut DBusMessageIter, *mut c_void);
        iter_append_basic => c"dbus_message_iter_append_basic":
            unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_void) -> u32;
        iter_append_fixed_array => c"dbus_message_iter_append_fixed_array":
            unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_void, c_int) -> u32;
        iter_open => c"dbus_message_iter_open_container":
            unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_char, *mut DBusMessageIter) -> u32;
        iter_close => c"dbus_message_iter_close_container":
            unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter) -> u32;
    });

    fn zero_iter() -> DBusMessageIter {
        unsafe { std::mem::zeroed() }
    }

    fn cstr_safe(s: &str) -> CString {
        CString::new(s.replace('\0', " ")).unwrap_or_else(|_| c"".to_owned())
    }

    unsafe fn append_basic<T>(d: &LibDbus, it: &mut DBusMessageIter, ty: c_int, val: &T) {
        unsafe { (d.iter_append_basic)(it, ty, ptr::from_ref(val).cast()) };
    }

    unsafe fn append_str(d: &LibDbus, it: &mut DBusMessageIter, ty: c_int, s: &str) {
        let cs = cstr_safe(s);
        let p = cs.as_ptr();
        unsafe { append_basic(d, it, ty, &p) };
    }

    unsafe fn with_container(
        d: &LibDbus,
        parent: &mut DBusMessageIter,
        ty: c_int,
        sig: Option<&CStr>,
        f: impl FnOnce(&mut DBusMessageIter),
    ) {
        let mut sub = zero_iter();
        unsafe { (d.iter_open)(parent, ty, sig.map_or(ptr::null(), CStr::as_ptr), &mut sub) };
        f(&mut sub);
        unsafe { (d.iter_close)(parent, &mut sub) };
    }

    unsafe fn append_crown_pixmap(d: &LibDbus, it: &mut DBusMessageIter, paused: bool) {
        let mut pixels = [[[0u8; 4]; 32]; 32];
        let ink = [if paused { 192 } else { 255 }, 255, 255, 255];
        draw_regents_crown(1, 7, 5, 6, |x, y| pixels[y][x] = ink);
        let size = 32i32;
        let data = pixels.as_ptr().cast::<u8>();
        unsafe {
            with_container(d, it, DBUS_TYPE_ARRAY, Some(c"(iiay)"), |icons| {
                with_container(d, icons, DBUS_TYPE_STRUCT, None, |icon| {
                    append_basic(d, icon, DBUS_TYPE_INT32, &size);
                    append_basic(d, icon, DBUS_TYPE_INT32, &size);
                    with_container(d, icon, DBUS_TYPE_ARRAY, Some(c"y"), |bytes| {
                        (d.iter_append_fixed_array)(
                            bytes,
                            DBUS_TYPE_BYTE,
                            ptr::from_ref(&data).cast(),
                            std::mem::size_of_val(&pixels) as c_int,
                        );
                    });
                });
            });
        }
    }

    #[derive(Clone, Copy)]
    enum TrayValue<'a> {
        Text(&'a str),
        ObjectPath(&'a str),
        IconPixmap { paused: bool },
        Bool(bool),
        Uint(u32),
    }

    impl TrayValue<'_> {
        unsafe fn append(self, d: &LibDbus, it: &mut DBusMessageIter) {
            let sig = match self {
                Self::Text(_) => c"s",
                Self::ObjectPath(_) => c"o",
                Self::IconPixmap { .. } => c"a(iiay)",
                Self::Bool(_) => c"b",
                Self::Uint(_) => c"u",
            };
            unsafe {
                with_container(d, it, DBUS_TYPE_VARIANT, Some(sig), |sub| match self {
                    Self::Text(s) => append_str(d, sub, DBUS_TYPE_STRING, s),
                    Self::ObjectPath(s) => append_str(d, sub, DBUS_TYPE_OBJECT_PATH, s),
                    Self::IconPixmap { paused } => append_crown_pixmap(d, sub, paused),
                    Self::Bool(b) => append_basic(d, sub, DBUS_TYPE_BOOLEAN, &u32::from(b)),
                    Self::Uint(v) => append_basic(d, sub, DBUS_TYPE_UINT32, &v),
                });
            }
        }

        unsafe fn append_entry(self, d: &LibDbus, dict: &mut DBusMessageIter, key: &str) {
            unsafe {
                with_container(d, dict, DBUS_TYPE_DICT_ENTRY, None, |entry| {
                    append_str(d, entry, DBUS_TYPE_STRING, key);
                    self.append(d, entry);
                });
            }
        }
    }

    unsafe fn is_call(d: &LibDbus, msg: *mut c_void, iface: &CStr, method: &CStr) -> bool {
        unsafe { (d.is_call)(msg, iface.as_ptr(), method.as_ptr()) != 0 }
    }

    unsafe fn read_i32_arg(d: &LibDbus, msg: *mut c_void, it: &mut DBusMessageIter) -> Option<i32> {
        if unsafe { (d.iter_init)(msg, it) } == 0 {
            return None;
        }
        unsafe { read_i32(d, it) }
    }

    unsafe fn read_i32(d: &LibDbus, it: &mut DBusMessageIter) -> Option<i32> {
        if unsafe { (d.iter_arg_type)(it) } != DBUS_TYPE_INT32 {
            return None;
        }
        let mut v = 0i32;
        unsafe { (d.iter_get_basic)(it, ptr::from_mut(&mut v).cast()) };
        Some(v)
    }

    unsafe fn read_str_arg(d: &LibDbus, it: &mut DBusMessageIter) -> Option<String> {
        if unsafe { (d.iter_arg_type)(it) } != DBUS_TYPE_STRING {
            return None;
        }
        let mut p: *const c_char = ptr::null();
        unsafe { (d.iter_get_basic)(it, ptr::from_mut(&mut p).cast()) };
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    unsafe fn send_and_unref(d: &LibDbus, conn: *mut c_void, msg: *mut c_void) {
        if !msg.is_null() {
            unsafe {
                (d.send)(conn, msg, ptr::null_mut());
                (d.flush)(conn);
                (d.msg_unref)(msg);
            }
        }
    }

    unsafe fn send_return(
        d: &LibDbus,
        conn: *mut c_void,
        msg: *mut c_void,
        fill: impl FnOnce(&mut DBusMessageIter),
    ) {
        let rep = unsafe { (d.new_return)(msg) };
        if !rep.is_null() {
            let mut it = zero_iter();
            unsafe { (d.iter_append_init)(rep, &mut it) };
            fill(&mut it);
            unsafe { send_and_unref(d, conn, rep) };
        }
    }

    fn emit_signal(
        d: &LibDbus,
        conn: *mut c_void,
        path: &CStr,
        iface: &CStr,
        name: &CStr,
        fill: impl FnOnce(&mut DBusMessageIter),
    ) {
        let sig = unsafe { (d.new_signal)(path.as_ptr(), iface.as_ptr(), name.as_ptr()) };
        if !sig.is_null() {
            let mut it = zero_iter();
            unsafe { (d.iter_append_init)(sig, &mut it) };
            fill(&mut it);
            unsafe { send_and_unref(d, conn, sig) };
        }
    }

    struct KsniCtx<'a> {
        dbus: &'a LibDbus,
        state: Arc<Mutex<TrayMenuState>>,
        revision: Arc<AtomicU32>,
        callback: TrayEventCallback,
        bundle_id: String,
        display_name: String,
    }

    impl KsniCtx<'_> {
        fn model(&self) -> (TrayMenuState, LinuxKsniTrayModel) {
            let st = self.state.lock().map(|g| g.clone()).unwrap_or_default();
            let mut m = LinuxKsniTrayModel::build(
                &st.profile_label,
                st.door_paused || st.offline_session,
                st.door_port,
                st.locked,
                st.update_allowed,
            );
            if !self.bundle_id.trim().is_empty() {
                m.id = self.bundle_id.clone();
            }
            if !self.display_name.trim().is_empty() {
                m.title = format!("{} ({})", self.display_name.trim(), st.profile_label);
            }
            (st, m)
        }
    }

    fn ksni_status_str(s: KsniStatus) -> &'static str {
        match s {
            KsniStatus::Passive => "Passive",
            KsniStatus::Active => "Active",
            KsniStatus::NeedsAttention => "NeedsAttention",
        }
    }

    enum TrayObject {
        Item,
        Menu,
    }

    unsafe fn handle_tray_query(
        ctx: &KsniCtx<'_>,
        conn: *mut c_void,
        msg: *mut c_void,
        object: TrayObject,
    ) -> c_int {
        let d = ctx.dbus;
        if unsafe {
            is_call(
                d,
                msg,
                c"org.freedesktop.DBus.Introspectable",
                c"Introspect",
            )
        } {
            let xml = match object {
                TrayObject::Item => SNI_INTROSPECT_XML,
                TrayObject::Menu => MENU_INTROSPECT_XML,
            };
            unsafe { send_return(d, conn, msg, |it| append_str(d, it, DBUS_TYPE_STRING, xml)) };
            return DBUS_HANDLER_HANDLED;
        }
        let iface = c"org.freedesktop.DBus.Properties";
        let get = unsafe { is_call(d, msg, iface, c"Get") };
        if !get && !unsafe { is_call(d, msg, iface, c"GetAll") } {
            return DBUS_HANDLER_NOT_YET;
        }
        match object {
            TrayObject::Item => {
                let (state, model) = ctx.model();
                let props = [
                    ("Category", TrayValue::Text("ApplicationStatus")),
                    ("Id", TrayValue::Text(&model.id)),
                    ("Title", TrayValue::Text(&model.title)),
                    ("Status", TrayValue::Text(ksni_status_str(model.status))),
                    ("IconName", TrayValue::Text(&model.icon_name)),
                    (
                        "IconPixmap",
                        TrayValue::IconPixmap {
                            paused: state.door_paused || state.offline_session,
                        },
                    ),
                    ("ItemIsMenu", TrayValue::Bool(false)),
                    ("Menu", TrayValue::ObjectPath("/StatusNotifierMenu")),
                ];
                unsafe {
                    reply_properties(
                        d,
                        conn,
                        msg,
                        get,
                        &props,
                        c"Unknown StatusNotifierItem property",
                    )
                }
            }
            TrayObject::Menu => {
                let props = [
                    ("Version", TrayValue::Uint(3)),
                    ("Status", TrayValue::Text("normal")),
                    ("TextDirection", TrayValue::Text("ltr")),
                ];
                unsafe { reply_properties(d, conn, msg, get, &props, c"Unknown dbusmenu property") }
            }
        }
    }

    unsafe fn reply_properties(
        d: &LibDbus,
        conn: *mut c_void,
        msg: *mut c_void,
        get: bool,
        properties: &[(&str, TrayValue<'_>)],
        unknown: &CStr,
    ) -> c_int {
        let rep = unsafe { (d.new_return)(msg) };
        if rep.is_null() {
            return DBUS_HANDLER_HANDLED;
        }
        let mut out = zero_iter();
        unsafe { (d.iter_append_init)(rep, &mut out) };
        if get {
            let mut it = zero_iter();
            let prop = if unsafe { (d.iter_init)(msg, &mut it) != 0 && (d.iter_next)(&mut it) != 0 }
            {
                unsafe { read_str_arg(d, &mut it) }
            } else {
                None
            };
            let Some((_, value)) = properties
                .iter()
                .find(|(key, _)| Some(*key) == prop.as_deref())
            else {
                unsafe {
                    (d.msg_unref)(rep);
                    let err = (d.new_error)(
                        msg,
                        c"org.freedesktop.DBus.Error.UnknownProperty".as_ptr(),
                        unknown.as_ptr(),
                    );
                    send_and_unref(d, conn, err);
                }
                return DBUS_HANDLER_HANDLED;
            };
            unsafe { value.append(d, &mut out) };
        } else {
            unsafe {
                with_container(d, &mut out, DBUS_TYPE_ARRAY, Some(c"{sv}"), |dict| {
                    for (key, value) in properties {
                        value.append_entry(d, dict, key);
                    }
                });
            }
        }
        unsafe { send_and_unref(d, conn, rep) };
        DBUS_HANDLER_HANDLED
    }

    fn dispatch_dbus_cb(
        conn: *mut c_void,
        msg: *mut c_void,
        user_data: *mut c_void,
        f: impl FnOnce(&KsniCtx<'_>, *mut c_void, *mut c_void) -> c_int,
    ) -> c_int {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if conn.is_null() || msg.is_null() || user_data.is_null() {
                return DBUS_HANDLER_NOT_YET;
            }
            f(unsafe { &*(user_data as *const KsniCtx<'_>) }, conn, msg)
        }))
        .unwrap_or(DBUS_HANDLER_NOT_YET)
    }

    unsafe extern "C" fn handle_sni_msg(
        conn: *mut c_void,
        msg: *mut c_void,
        user_data: *mut c_void,
    ) -> c_int {
        dispatch_dbus_cb(conn, msg, user_data, |ctx, conn, msg| {
            let d = ctx.dbus;
            let iface = cstr_safe(LINUX_KSNI_INTERFACE);
            if unsafe {
                is_call(d, msg, &iface, c"Activate")
                    || is_call(d, msg, &iface, c"SecondaryActivate")
            } {
                (ctx.callback)(TrayAction::OpenCloak);
                unsafe { send_and_unref(d, conn, (d.new_return)(msg)) };
                return DBUS_HANDLER_HANDLED;
            }
            unsafe { handle_tray_query(ctx, conn, msg, TrayObject::Item) }
        })
    }

    // GetLayout and GTK's property refresh must describe the very same rows.
    fn menu_rows(state: &TrayMenuState) -> impl Iterator<Item = (i32, crate::TrayMenuEntry)> {
        build_native_tray_menu(state, false)
            .into_iter()
            .enumerate()
            .map(|(idx, item)| {
                let id = if item.is_separator {
                    1000 + idx as i32
                } else {
                    item.tag
                };
                (id, item)
            })
    }

    unsafe fn append_menu_row(
        d: &LibDbus,
        node: &mut DBusMessageIter,
        id: i32,
        item: Option<&crate::TrayMenuEntry>,
    ) {
        unsafe {
            append_basic(d, node, DBUS_TYPE_INT32, &id);
            with_container(d, node, DBUS_TYPE_ARRAY, Some(c"{sv}"), |props| {
                if id == 0 {
                    TrayValue::Text("submenu").append_entry(d, props, "children-display");
                } else if let Some(item) = item {
                    if item.is_separator {
                        TrayValue::Text("separator").append_entry(d, props, "type");
                    } else {
                        let esc = item.label.replace('_', "__");
                        TrayValue::Text(&esc).append_entry(d, props, "label");
                        TrayValue::Bool(item.enabled).append_entry(d, props, "enabled");
                        TrayValue::Bool(true).append_entry(d, props, "visible");
                    }
                }
            });
        }
    }

    unsafe extern "C" fn handle_menu_msg(
        conn: *mut c_void,
        msg: *mut c_void,
        user_data: *mut c_void,
    ) -> c_int {
        dispatch_dbus_cb(conn, msg, user_data, |ctx, conn, msg| {
            let d = ctx.dbus;
            let menu_iface = c"com.canonical.dbusmenu";
            if unsafe { is_call(d, msg, menu_iface, c"GetLayout") } {
                let (st, _) = ctx.model();
                let rev = ctx.revision.load(Ordering::SeqCst);
                let mut req_it = zero_iter();
                let parent_id = unsafe { read_i32_arg(d, msg, &mut req_it) }.unwrap_or(0);
                unsafe {
                    send_return(d, conn, msg, |out| {
                        append_basic(d, out, DBUS_TYPE_UINT32, &rev);
                        with_container(d, out, DBUS_TYPE_STRUCT, None, |root| {
                            let row = menu_rows(&st).find(|(id, _)| *id == parent_id);
                            append_menu_row(d, root, parent_id, row.as_ref().map(|(_, item)| item));
                            with_container(d, root, DBUS_TYPE_ARRAY, Some(c"v"), |children| {
                                if parent_id != 0 {
                                    return;
                                }
                                for (id, item) in menu_rows(&st) {
                                    with_container(
                                        d,
                                        children,
                                        DBUS_TYPE_VARIANT,
                                        Some(c"(ia{sv}av)"),
                                        |var| {
                                            with_container(
                                                d,
                                                var,
                                                DBUS_TYPE_STRUCT,
                                                None,
                                                |node| {
                                                    append_menu_row(d, node, id, Some(&item));
                                                    with_container(
                                                        d,
                                                        node,
                                                        DBUS_TYPE_ARRAY,
                                                        Some(c"v"),
                                                        |_| {},
                                                    );
                                                },
                                            );
                                        },
                                    );
                                }
                            });
                        });
                    });
                }
                return DBUS_HANDLER_HANDLED;
            }
            if unsafe { is_call(d, msg, menu_iface, c"GetGroupProperties") } {
                let (st, _) = ctx.model();
                let mut it = zero_iter();
                let mut ids = std::collections::BTreeSet::new();
                unsafe {
                    if (d.iter_init)(msg, &mut it) != 0
                        && (d.iter_arg_type)(&mut it) == DBUS_TYPE_ARRAY
                    {
                        let mut entries = zero_iter();
                        (d.iter_recurse)(&mut it, &mut entries);
                        while let Some(id) = read_i32(d, &mut entries) {
                            ids.insert(id);
                            if (d.iter_next)(&mut entries) == 0 {
                                break;
                            }
                        }
                    }
                    send_return(d, conn, msg, |out| {
                        with_container(d, out, DBUS_TYPE_ARRAY, Some(c"(ia{sv})"), |rows| {
                            let all = std::iter::once((0, None))
                                .chain(menu_rows(&st).map(|(id, item)| (id, Some(item))));
                            for (id, item) in all {
                                if ids.is_empty() || ids.contains(&id) {
                                    with_container(d, rows, DBUS_TYPE_STRUCT, None, |row| {
                                        append_menu_row(d, row, id, item.as_ref());
                                    });
                                }
                            }
                        });
                    });
                }
                return DBUS_HANDLER_HANDLED;
            }
            if unsafe { is_call(d, msg, menu_iface, c"AboutToShow") } {
                unsafe {
                    send_return(d, conn, msg, |out| {
                        append_basic(d, out, DBUS_TYPE_BOOLEAN, &0u32)
                    });
                }
                return DBUS_HANDLER_HANDLED;
            }
            // GTK batches menu clicks. KDE can send a single click instead.
            let grouped = unsafe { is_call(d, msg, menu_iface, c"EventGroup") };
            if grouped || unsafe { is_call(d, msg, menu_iface, c"Event") } {
                let mut it = zero_iter();
                let dispatch = |event: &mut DBusMessageIter| -> Option<i32> {
                    let id = unsafe { read_i32(d, event)? };
                    if unsafe { (d.iter_next)(event) } == 0
                        || unsafe { read_str_arg(d, event) }.as_deref() != Some("clicked")
                    {
                        return None;
                    }
                    if let Some(action) = TrayAction::from_tag(id as isize)
                        && menu_rows(&ctx.model().0).any(|(tag, item)| tag == id && item.enabled)
                    {
                        (ctx.callback)(action);
                        None
                    } else {
                        Some(id)
                    }
                };
                unsafe {
                    let present = (d.iter_init)(msg, &mut it) != 0;
                    if grouped {
                        send_return(d, conn, msg, |out| {
                            with_container(d, out, DBUS_TYPE_ARRAY, Some(c"i"), |errors| {
                                if !present || (d.iter_arg_type)(&mut it) != DBUS_TYPE_ARRAY {
                                    return;
                                }
                                let mut list = zero_iter();
                                (d.iter_recurse)(&mut it, &mut list);
                                while (d.iter_arg_type)(&mut list) == DBUS_TYPE_STRUCT {
                                    let mut event = zero_iter();
                                    (d.iter_recurse)(&mut list, &mut event);
                                    if let Some(id) = dispatch(&mut event) {
                                        append_basic(d, errors, DBUS_TYPE_INT32, &id);
                                    }
                                    if (d.iter_next)(&mut list) == 0 {
                                        break;
                                    }
                                }
                            });
                        });
                    } else {
                        if present {
                            dispatch(&mut it);
                        }
                        send_and_unref(d, conn, (d.new_return)(msg));
                    }
                }
                return DBUS_HANDLER_HANDLED;
            }
            unsafe { handle_tray_query(ctx, conn, msg, TrayObject::Menu) }
        })
    }

    struct DbusConn<'a> {
        dbus: &'a LibDbus,
        raw: *mut c_void,
        reg_sni: bool,
        reg_menu: bool,
    }

    impl Drop for DbusConn<'_> {
        fn drop(&mut self) {
            unsafe {
                if self.reg_menu {
                    (self.dbus.unregister_path)(self.raw, c"/StatusNotifierMenu".as_ptr());
                }
                if self.reg_sni {
                    (self.dbus.unregister_path)(self.raw, c"/StatusNotifierItem".as_ptr());
                }
                (self.dbus.conn_close)(self.raw);
                (self.dbus.conn_unref)(self.raw);
            }
        }
    }

    struct KsniWorkerArgs {
        wake_rx: WakeRx,
        stop: Arc<AtomicBool>,
        dirty: Arc<AtomicBool>,
        state: Arc<Mutex<TrayMenuState>>,
        revision: Arc<AtomicU32>,
        callback: TrayEventCallback,
        bundle_id: String,
        display_name: String,
        ready_tx: mpsc::SyncSender<Result<String, String>>,
    }

    fn init_ksni_bus<'a>(
        dbus: &'a LibDbus,
        ctx: &KsniCtx<'a>,
        stop: &AtomicBool,
        sni_vt: &DBusObjectPathVTable,
        menu_vt: &DBusObjectPathVTable,
    ) -> Result<(DbusConn<'a>, c_int, String), String> {
        let mut err: DBusError = unsafe { std::mem::zeroed() };
        unsafe { (dbus.err_init)(&mut err) };
        let raw = unsafe { (dbus.bus_get_private)(DBUS_BUS_SESSION, &mut err) };
        let init_err = raw.is_null() || unsafe { (dbus.err_is_set)(&err) != 0 };
        unsafe { (dbus.err_free)(&mut err) };
        let mut conn = if raw.is_null() {
            return Err("Failed to connect to D-Bus session bus.".into());
        } else {
            DbusConn {
                dbus,
                raw,
                reg_sni: false,
                reg_menu: false,
            }
        };
        if init_err {
            return Err("Failed to connect to D-Bus session bus.".into());
        }
        unsafe { (dbus.set_exit_on_disconnect)(conn.raw, 0) };
        let watcher_bus = [
            c"org.kde.StatusNotifierWatcher",
            c"org.freedesktop.StatusNotifierWatcher",
        ]
        .into_iter()
        .find(|cand| {
            let ok = unsafe { (dbus.bus_name_has_owner)(conn.raw, cand.as_ptr(), &mut err) != 0 };
            unsafe { (dbus.err_free)(&mut err) };
            ok
        })
        .ok_or_else(|| "No StatusNotifierWatcher running on D-Bus session bus.".to_owned())?;
        static SNI_SEQ: AtomicU32 = AtomicU32::new(1);
        let svc = format!(
            "org.kde.StatusNotifierItem-{}-{}",
            std::process::id(),
            SNI_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let svc_c = cstr_safe(&svc);
        let req = unsafe {
            (dbus.bus_request_name)(
                conn.raw,
                svc_c.as_ptr(),
                DBUS_NAME_FLAG_DO_NOT_QUEUE,
                &mut err,
            )
        };
        let has_err = unsafe { (dbus.err_is_set)(&err) != 0 };
        unsafe { (dbus.err_free)(&mut err) };
        if !matches!(req, 1 | 4) || has_err {
            return Err("Failed to claim StatusNotifierItem D-Bus name.".into());
        }
        let ctx_ptr = ptr::from_ref(ctx).cast_mut().cast();
        conn.reg_sni = unsafe {
            (dbus.register_path)(conn.raw, c"/StatusNotifierItem".as_ptr(), sni_vt, ctx_ptr) != 0
        };
        conn.reg_menu = conn.reg_sni
            && unsafe {
                (dbus.register_path)(conn.raw, c"/StatusNotifierMenu".as_ptr(), menu_vt, ctx_ptr)
                    != 0
            };
        if !conn.reg_menu {
            return Err("Failed to register StatusNotifierItem object paths.".into());
        }
        let reg = unsafe {
            (dbus.new_call)(
                watcher_bus.as_ptr(),
                c"/StatusNotifierWatcher".as_ptr(),
                watcher_bus.as_ptr(),
                c"RegisterStatusNotifierItem".as_ptr(),
            )
        };
        let mut registered = false;
        if !reg.is_null() {
            let mut it = zero_iter();
            unsafe {
                (dbus.iter_append_init)(reg, &mut it);
                append_str(dbus, &mut it, DBUS_TYPE_STRING, &svc);
                let rep = (dbus.call_block)(conn.raw, reg, 2000, &mut err);
                (dbus.msg_unref)(reg);
                if !rep.is_null() {
                    registered = (dbus.err_is_set)(&err) == 0;
                    (dbus.msg_unref)(rep);
                }
                (dbus.err_free)(&mut err);
            }
        }
        if !registered || stop.load(Ordering::SeqCst) {
            return Err("StatusNotifierWatcher rejected tray registration.".into());
        }
        let mut bus_fd = -1;
        if unsafe { (dbus.get_unix_fd)(conn.raw, &mut bus_fd) == 0 } || bus_fd < 0 {
            return Err("Could not obtain D-Bus socket descriptor.".into());
        }
        Ok((conn, bus_fd, svc))
    }

    fn run_ksni_worker(a: KsniWorkerArgs) {
        let Some(dbus) = LibDbus::load() else {
            let _ = a.ready_tx.send(Err(
                "libdbus-1.so.3 is unavailable; Linux system tray disabled (zero-GTK3).".into(),
            ));
            return;
        };
        let ctx = KsniCtx {
            dbus: &dbus,
            state: a.state,
            revision: a.revision,
            callback: a.callback,
            bundle_id: a.bundle_id,
            display_name: a.display_name,
        };
        let mk_vt = |f| DBusObjectPathVTable {
            _unregister: None,
            _message: Some(f),
            _pads: [None; 4],
        };
        let (sni_vt, menu_vt) = (mk_vt(handle_sni_msg), mk_vt(handle_menu_msg));
        let (conn, bus_fd, svc) = match init_ksni_bus(&dbus, &ctx, &a.stop, &sni_vt, &menu_vt) {
            Ok(ready) => ready,
            Err(err) => {
                let _ = a.ready_tx.send(Err(err));
                return;
            }
        };
        let _ = a
            .ready_tx
            .send(Ok(format!("Pure D-Bus StatusNotifierItem ({svc})")));

        let sni_iface = cstr_safe(LINUX_KSNI_INTERFACE);
        while !a.stop.load(Ordering::SeqCst) {
            while unsafe { (dbus.dispatch)(conn.raw) == DBUS_DISPATCH_DATA_REMAINS } {}
            let [events, wake_events] = match poll_worker(bus_fd, a.wake_rx.fd()) {
                Ok(ev) => ev,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if (events & POLL_FATAL) != 0 || (wake_events & POLL_FATAL) != 0 {
                break;
            }
            if (wake_events & POLLIN) != 0 {
                a.wake_rx.drain();
            }
            if a.stop.load(Ordering::SeqCst) {
                break;
            }
            if a.dirty.swap(false, Ordering::SeqCst) {
                let (_, model) = ctx.model();
                let rev = ctx.revision.fetch_add(1, Ordering::SeqCst) + 1;
                for sig in [c"NewTitle", c"NewIcon"] {
                    emit_signal(
                        &dbus,
                        conn.raw,
                        c"/StatusNotifierItem",
                        &sni_iface,
                        sig,
                        |_| {},
                    );
                }
                emit_signal(
                    &dbus,
                    conn.raw,
                    c"/StatusNotifierItem",
                    &sni_iface,
                    c"NewStatus",
                    |it| unsafe {
                        append_str(&dbus, it, DBUS_TYPE_STRING, ksni_status_str(model.status));
                    },
                );
                emit_signal(
                    &dbus,
                    conn.raw,
                    c"/StatusNotifierMenu",
                    c"com.canonical.dbusmenu",
                    c"LayoutUpdated",
                    |it| unsafe {
                        append_basic(&dbus, it, DBUS_TYPE_UINT32, &rev);
                        append_basic(&dbus, it, DBUS_TYPE_INT32, &0i32);
                    },
                );
            }
            if (events & POLLIN) != 0 {
                if unsafe { (dbus.read_write)(conn.raw, 0) == 0 } {
                    break;
                }
                while unsafe { (dbus.dispatch)(conn.raw) == DBUS_DISPATCH_DATA_REMAINS } {}
            }
        }
        // `conn` must drop before `ctx` and `sni_vt`/`menu_vt` (handlers borrow them)!
        drop(conn);
    }

    struct KsniWorker {
        wake_tx: WakeTx,
        stop: Arc<AtomicBool>,
        dirty: Arc<AtomicBool>,
        state: Arc<Mutex<TrayMenuState>>,
        handle: Mutex<Option<JoinHandle<()>>>,
    }

    impl Drop for KsniWorker {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.wake_tx.signal();
            crate::join_thread(&self.handle);
        }
    }

    pub struct LinuxNativeTray {
        worker: Option<KsniWorker>,
        status: TrayStatus,
    }

    impl LinuxNativeTray {
        pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
            let unavailable = |reason: String| Self {
                worker: None,
                status: TrayStatus::Unavailable { reason },
            };
            if !env_nonempty("DBUS_SESSION_BUS_ADDRESS") {
                return unavailable(
                    "D-Bus session bus unavailable (DBUS_SESSION_BUS_ADDRESS not set).".into(),
                );
            }
            let Some((wake_rx, wake_tx)) = wake_pipe(true) else {
                return unavailable("Failed to allocate Linux tray wake pipe.".into());
            };
            let stop = Arc::new(AtomicBool::new(false));
            let dirty = Arc::new(AtomicBool::new(false));
            let state = Arc::new(Mutex::new(config.initial_state));
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let (s_w, d_w, st_w) = (Arc::clone(&stop), Arc::clone(&dirty), Arc::clone(&state));
            let handle = std::thread::Builder::new()
                .name("cloak-linux-ksni-tray".into())
                .spawn(move || {
                    run_ksni_worker(KsniWorkerArgs {
                        wake_rx,
                        stop: s_w,
                        dirty: d_w,
                        state: st_w,
                        revision: Arc::new(AtomicU32::new(1)),
                        callback,
                        bundle_id: config.bundle_id,
                        display_name: config.display_name,
                        ready_tx,
                    });
                })
                .ok();
            let (res, timed_out) =
                await_worker_ready(handle.is_some(), ready_rx, &stop, "Linux tray");
            match res {
                Ok(detail) => Self {
                    worker: Some(KsniWorker {
                        wake_tx,
                        stop,
                        dirty,
                        state,
                        handle: Mutex::new(handle),
                    }),
                    status: TrayStatus::Attached {
                        backend: TrayBackend::LinuxKsniDbus,
                        detail,
                    },
                },
                Err(reason) => {
                    drop(wake_tx);
                    if !timed_out && let Some(h) = handle {
                        let _ = h.join();
                    }
                    unavailable(reason)
                }
            }
        }

        pub fn status(&self) -> TrayStatus {
            self.status.clone()
        }

        pub fn update(&self, state: &TrayMenuState) {
            let Some(ref w) = self.worker else {
                return;
            };
            if let Ok(mut g) = w.state.lock() {
                if *g == *state {
                    return;
                }
                *g = state.clone();
            }
            w.dirty.store(true, Ordering::SeqCst);
            w.wake_tx.signal();
        }
    }

    fn find_binary(name: &str) -> Option<PathBuf> {
        ["/usr/bin", "/bin", "/usr/local/bin"]
            .into_iter()
            .map(|d| Path::new(d).join(name))
            .find(|p| p.is_file())
            .or_else(|| {
                std::env::var_os("PATH").and_then(|paths| {
                    std::env::split_paths(&paths)
                        .map(|dir| dir.join(name))
                        .find(|p| p.is_file())
                })
            })
    }

    pub(super) fn post_linux_redacted_notification(
        app_name: &str,
        title: &str,
        body: &str,
        play_sound: bool,
    ) -> Result<(), PlatformError> {
        if !env_nonempty("DBUS_SESSION_BUS_ADDRESS")
            || (!env_nonempty("DISPLAY") && !env_nonempty("WAYLAND_DISPLAY"))
        {
            return Err(PlatformError::Unavailable(
                "Linux desktop notification bus or display is unavailable.".into(),
            ));
        }
        let run = |cmd: &mut Command| {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        };
        if let Some(bin) = find_binary("notify-send") {
            let mut cmd = Command::new(bin);
            cmd.args(["--app-name", app_name]);
            if !play_sound {
                cmd.args(["-h", "boolean:suppress-sound:true"]);
            }
            if run(cmd.args(["--", title, body])).is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
        if let Some(bin) = find_binary("gdbus") {
            let gv = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
            let hints = if play_sound {
                "@a{sv} {}"
            } else {
                "{'suppress-sound': <true>}"
            };
            let status = run(Command::new(bin).args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.Notifications",
                "--object-path",
                "/org/freedesktop/Notifications",
                "--method",
                "org.freedesktop.Notifications.Notify",
                &gv(app_name),
                "uint32 0",
                "'regents-cloak'",
                &gv(title),
                &gv(body),
                "@as []",
                hints,
                "int32 5000",
            ]))
            .map_err(|e| PlatformError::Unavailable(format!("gdbus notify failed: {e}")))?;
            if status.success() {
                return Ok(());
            }
            return Err(PlatformError::Unavailable(format!(
                "Linux D-Bus notification exited with status {:?}",
                status.code()
            )));
        }
        Err(PlatformError::Unavailable(
            "Neither notify-send nor gdbus is installed on this system.".into(),
        ))
    }
}

#[cfg(target_os = "linux")]
pub use linux_native_shell::LinuxNativeTray;

#[cfg(target_os = "linux")]
pub(crate) fn post_linux_redacted_notification(
    app_name: &str,
    title: &str,
    body: &str,
    play_sound: bool,
) -> Result<(), PlatformError> {
    linux_native_shell::post_linux_redacted_notification(app_name, title, body, play_sound)
}
