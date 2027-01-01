//! Extensible 3-OS host capability contract shared by `cloak-platform`,
//! `cloak-desktop-service`, and `cloak-desktop`.
//!
//! All UI presentation differences across macOS, Windows, and Linux—as well as
//! future optional third-party runtime packs—query [`PlatformCapabilities`]
//! instead of scattering raw `cfg!(target_os = ...)` checks across shared UI.

use crate::{
    GlobalHotkeyBackendStatus, GlobalHotkeyScope, LoginItem, SandboxBackend, TrayBackend,
    hotkey_status, linux::detect_linux_hotkey_status_from_env,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;

/// Normalized host operating system family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostOs {
    MacOs,
    Windows,
    Linux,
    Other,
}

impl HostOs {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Other => "other",
        }
    }
}

/// Normalized host CPU architecture family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostArch {
    Aarch64,
    X86_64,
    Other,
}

impl HostArch {
    pub const fn current() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Aarch64
        } else if cfg!(target_arch = "x86_64") {
            Self::X86_64
        } else {
            Self::Other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aarch64 => "aarch64",
            Self::X86_64 => "x86_64",
            Self::Other => "other",
        }
    }
}

/// Isolated Linux execution guest hypervisor backend available on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionGuestBackend {
    MacOsVirtualizationFramework,
    LinuxKvmFirecracker,
    WindowsHyperVHcs,
    Unavailable,
}

/// Host backend for Meta `muse-inference` (ExecuTorch local text/vision/video decoding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MuseInferenceBackend {
    /// Apple Silicon macOS (26.2+): ExecuTorch Metal/MLX `.pte` + native AVFoundation MP4 decoder.
    MacOsMetalExecuTorch,
    /// Linux x86_64 (glibc 2.34+): ExecuTorch CUDA `.pte` (FFmpeg H.264 MP4) or ROCm `.ptn`.
    LinuxCudaOrRocmExecuTorch,
    /// Windows and other targets (no upstream `muse-inference` wheels published yet).
    Unavailable,
}

/// How verified signed update artifacts are installed or launched on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdaterInstallMode {
    MacOsAppBundle,
    WindowsInstaller,
    LinuxAppImageOrPackage,
    ManualOnly,
}

/// Modifier glyph convention used when rendering keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotkeyGlyphStyle {
    MacSymbols,
    WindowsText,
    LinuxText,
}

/// Unified signed update feed channel shared identically across all three OSes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl UpdateChannel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
        }
    }

    /// Unified 3-OS default update channel rule: `Beta` iff dev build or prerelease
    /// version string (contains `'-'`), `Stable` otherwise.
    pub fn default_for_version(is_dev: bool, short_version: &str) -> Self {
        if is_dev || short_version.contains('-') {
            Self::Beta
        } else {
            Self::Stable
        }
    }
}

/// Single-source host & optional-pack capability profile for the unified GPUI desktop shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub host_os: HostOs,
    pub host_arch: HostArch,
    pub os: &'static str,
    pub arch: &'static str,
    pub tray_backend: TrayBackend,
    pub sandbox_backend: SandboxBackend,
    pub supports_macos_keychain_migration: bool,
    pub requires_zero_gtk3: bool,
    pub apple_silicon_mlx: bool,
    pub muse_inference_backend: MuseInferenceBackend,
    pub local_darkbloom_hosting: bool,
    pub execution_guest_backend: ExecutionGuestBackend,
    pub native_dictation_helper: bool,
    pub app_intents: bool,
    pub applescript: bool,
    pub airdrop_share: bool,
    pub app_icon_visibility_control: bool,
    pub supports_dock_reopen_without_windows: bool,
    pub zkapi_sealed_vm: bool,
    pub offline_media_search_pack: bool,
    pub runtime_pack_os: &'static str,
    pub runtime_pack_arch: &'static str,
    pub updater_install_mode: UpdaterInstallMode,
    pub hotkey_glyph_style: HotkeyGlyphStyle,
    pub transparent_titlebar: bool,
    pub login_item_requires_system_approval: bool,
    /// Extensible capability registry for downloaded optional/third-party packs
    /// (e.g. `"cuda-llama"`, `"vulkan-llama"`, `"zkapi-sealed-vm"`, `"qvac-media-v1"`).
    #[serde(default)]
    pub optional_packs: BTreeSet<String>,
}

static CURRENT_CAPABILITIES: OnceLock<PlatformCapabilities> = OnceLock::new();

impl PlatformCapabilities {
    /// Returns the host platform capability profile (derived once from compile-time target).
    pub fn current() -> Self {
        CURRENT_CAPABILITIES
            .get_or_init(|| {
                let mut caps = Self::for_target(HostOs::current(), HostArch::current());
                if caps.host_os == HostOs::Other {
                    caps.os = std::env::consts::OS;
                    caps.runtime_pack_os = std::env::consts::OS;
                }
                if caps.host_arch == HostArch::Other {
                    caps.arch = std::env::consts::ARCH;
                    caps.runtime_pack_arch = std::env::consts::ARCH;
                }
                caps
            })
            .clone()
    }

    /// Deterministic constructor for any `(HostOs, HostArch)` target so all 3 OS behaviors
    /// can be unit-tested on any host machine.
    pub fn for_target(host_os: HostOs, host_arch: HostArch) -> Self {
        let (tray_backend, sandbox_backend, updater_install_mode, hotkey_glyph_style) =
            match host_os {
                HostOs::MacOs => (
                    TrayBackend::TrayIconNative,
                    SandboxBackend::MacOsSeatbeltAndVirtualization,
                    UpdaterInstallMode::MacOsAppBundle,
                    HotkeyGlyphStyle::MacSymbols,
                ),
                HostOs::Windows => (
                    TrayBackend::TrayIconNative,
                    SandboxBackend::WindowsAppContainer,
                    UpdaterInstallMode::WindowsInstaller,
                    HotkeyGlyphStyle::WindowsText,
                ),
                HostOs::Linux => (
                    TrayBackend::LinuxKsniDbus,
                    SandboxBackend::LinuxBwrapLandlockAppArmor,
                    UpdaterInstallMode::LinuxAppImageOrPackage,
                    HotkeyGlyphStyle::LinuxText,
                ),
                HostOs::Other => (
                    TrayBackend::HeadlessStub,
                    SandboxBackend::None,
                    UpdaterInstallMode::ManualOnly,
                    HotkeyGlyphStyle::LinuxText,
                ),
            };
        let execution_guest_backend = match (host_os, host_arch) {
            (HostOs::MacOs, HostArch::Aarch64) => {
                ExecutionGuestBackend::MacOsVirtualizationFramework
            }
            (HostOs::Linux, HostArch::X86_64 | HostArch::Aarch64) => {
                ExecutionGuestBackend::LinuxKvmFirecracker
            }
            (HostOs::Windows, HostArch::X86_64) => ExecutionGuestBackend::WindowsHyperVHcs,
            _ => ExecutionGuestBackend::Unavailable,
        };
        let muse_inference_backend = match (host_os, host_arch) {
            (HostOs::MacOs, HostArch::Aarch64) => MuseInferenceBackend::MacOsMetalExecuTorch,
            (HostOs::Linux, HostArch::X86_64) => MuseInferenceBackend::LinuxCudaOrRocmExecuTorch,
            _ => MuseInferenceBackend::Unavailable,
        };
        let is_macos = host_os == HostOs::MacOs;
        let is_apple_silicon = is_macos && host_arch == HostArch::Aarch64;
        let os_str = host_os.as_str();
        let arch_str = host_arch.as_str();

        Self {
            host_os,
            host_arch,
            os: os_str,
            arch: arch_str,
            tray_backend,
            sandbox_backend,
            supports_macos_keychain_migration: is_macos,
            requires_zero_gtk3: host_os == HostOs::Linux,
            apple_silicon_mlx: is_apple_silicon,
            muse_inference_backend,
            local_darkbloom_hosting: is_apple_silicon,
            execution_guest_backend,
            native_dictation_helper: is_macos,
            app_intents: is_macos,
            applescript: is_macos,
            airdrop_share: is_macos,
            app_icon_visibility_control: is_macos,
            supports_dock_reopen_without_windows: is_macos,
            zkapi_sealed_vm: is_apple_silicon,
            offline_media_search_pack: host_os == HostOs::Windows,
            runtime_pack_os: os_str,
            runtime_pack_arch: arch_str,
            updater_install_mode,
            hotkey_glyph_style,
            transparent_titlebar: is_macos,
            login_item_requires_system_approval: is_macos,
            optional_packs: BTreeSet::new(),
        }
    }

    /// Adds a downloaded optional/third-party pack capability (builder pattern).
    pub fn with_optional_pack(mut self, pack_id: impl Into<String>) -> Self {
        self.register_optional_pack(pack_id);
        self
    }

    /// Adds multiple downloaded optional/third-party pack capabilities (builder pattern).
    pub fn with_optional_packs<I, S>(mut self, packs: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for pack in packs {
            self.register_optional_pack(pack);
        }
        self
    }

    /// Applies an explicit override closure for deterministic cross-OS tests.
    pub fn with_override(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Registers a normalized optional pack capability identifier.
    pub fn register_optional_pack(&mut self, pack_id: impl Into<String>) -> bool {
        let normalized = pack_id.into().trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return false;
        }
        self.optional_packs.insert(normalized)
    }

    /// Returns `true` if the given optional/third-party pack capability is enabled.
    pub fn has_optional_pack(&self, pack_id: &str) -> bool {
        let normalized = pack_id.trim().to_ascii_lowercase();
        !normalized.is_empty() && self.optional_packs.contains(&normalized)
    }

    pub const fn is_macos(&self) -> bool {
        matches!(self.host_os, HostOs::MacOs)
    }

    pub const fn is_windows(&self) -> bool {
        matches!(self.host_os, HostOs::Windows)
    }

    pub const fn is_linux(&self) -> bool {
        matches!(self.host_os, HostOs::Linux)
    }

    pub const fn has_execution_guest_backend(&self) -> bool {
        !matches!(
            self.execution_guest_backend,
            ExecutionGuestBackend::Unavailable
        )
    }

    /// Requires native, window-scoped Accessibility observation and semantic presses.
    pub const fn supports_live_screen(&self) -> bool {
        self.is_macos() && self.native_dictation_helper
    }

    /// Whether zkAPI Sealed VM is available natively or via a staged guest pack on a supported
    /// hypervisor backend.
    pub fn supports_zkapi_sealed_vm(&self) -> bool {
        self.zkapi_sealed_vm
            || (self.has_execution_guest_backend() && self.has_optional_pack("zkapi-sealed-vm"))
    }

    /// Whether the offline media search pack runner is available natively or via a staged pack.
    pub fn supports_offline_media_search_pack(&self) -> bool {
        self.offline_media_search_pack || self.has_optional_pack("qvac-media-v1")
    }

    /// Whether Meta `muse-inference` (ExecuTorch) is supported on this host OS/architecture.
    pub const fn supports_muse_inference(&self) -> bool {
        !matches!(
            self.muse_inference_backend,
            MuseInferenceBackend::Unavailable
        )
    }

    /// Whether on-device private MP4 video decoding (`muse-inference` or Apple Silicon
    /// `oMLX >= 0.8.8`) is available on this host.
    pub fn supports_local_video_decoding(&self) -> bool {
        self.supports_muse_inference()
            || self.apple_silicon_mlx
            || self.has_optional_pack("muse-inference")
    }

    /// Plain-English summary of the active on-device video decoding pipeline for this host.
    pub const fn muse_inference_video_pipeline_label(&self) -> &'static str {
        match self.muse_inference_backend {
            MuseInferenceBackend::MacOsMetalExecuTorch => {
                "ExecuTorch Metal/MLX (.pte) + native Apple AVFoundation MP4 decoding \
                 (H.264/HEVC, up to 2 FPS / 600 frames, ≤20 MiB); on macOS 15 Sequoia+, \
                 oMLX 0.8.8+ also decodes inline MP4 video"
            }
            MuseInferenceBackend::LinuxCudaOrRocmExecuTorch => {
                "ExecuTorch CUDA (.pte + local FFmpeg H.264 MP4, ≤20 MiB) or ROCm (.ptn native vision)"
            }
            MuseInferenceBackend::Unavailable => {
                "Unavailable on this OS — upstream muse-inference ships Apple Silicon macOS (26.2+) and Linux x86_64 builds only"
            }
        }
    }

    /// Actionable install guidance for `muse-inference` tailored to this host backend.
    pub const fn muse_inference_install_hint(&self) -> &'static str {
        match self.muse_inference_backend {
            MuseInferenceBackend::MacOsMetalExecuTorch => {
                "Requires Apple Silicon macOS 26.2+. Install via `uv tool install \
                 muse-inference`, pull the vision+video export (`muse-inference pull \
                 glimmer --variant metal-int4-text-vision`), then click Detect Runtime."
            }
            MuseInferenceBackend::LinuxCudaOrRocmExecuTorch => {
                "Requires Linux x86_64 (glibc 2.34+) with CUDA 13.2 or ROCm 10.0. Install \
                 `muse-inference`, pull the vision export (`cuda-int4-text-vision` / \
                 `cuda-nvfp4-text-vision` / `native-int4`), then click Detect Runtime."
            }
            MuseInferenceBackend::Unavailable => {
                "Not available on Windows yet (upstream muse-inference publishes macOS \
                 arm64 and Linux x86_64 wheels only). Use built-in llama-server, Ollama, \
                 or custom loopback servers above."
            }
        }
    }

    // ---- UI shortcut & modifier helpers ----

    pub const fn uses_mac_shortcut_glyphs(&self) -> bool {
        matches!(self.hotkey_glyph_style, HotkeyGlyphStyle::MacSymbols)
    }

    pub const fn primary_modifier_name(&self) -> &'static str {
        if self.uses_mac_shortcut_glyphs() {
            "cmd"
        } else {
            "ctrl"
        }
    }

    pub const fn is_primary_key_modifier(&self, platform_cmd: bool, control: bool) -> bool {
        if self.uses_mac_shortcut_glyphs() {
            platform_cmd
        } else {
            control
        }
    }

    pub const fn super_modifier_glyph(&self) -> &'static str {
        match self.hotkey_glyph_style {
            HotkeyGlyphStyle::MacSymbols => "⌘",
            HotkeyGlyphStyle::WindowsText => "Win+",
            HotkeyGlyphStyle::LinuxText => "Super+",
        }
    }

    pub const fn ctrl_modifier_glyph(&self) -> &'static str {
        if self.uses_mac_shortcut_glyphs() {
            "⌃"
        } else {
            "Ctrl+"
        }
    }

    pub const fn alt_modifier_glyph(&self) -> &'static str {
        if self.uses_mac_shortcut_glyphs() {
            "⌥"
        } else {
            "Alt+"
        }
    }

    pub const fn shift_modifier_glyph(&self) -> &'static str {
        if self.uses_mac_shortcut_glyphs() {
            "⇧"
        } else {
            "Shift+"
        }
    }

    pub fn format_modifier<'a>(&self, modifier: &'a str) -> &'a str {
        match modifier {
            "cmd" | "super" | "meta" => self.super_modifier_glyph(),
            "ctrl" => self.ctrl_modifier_glyph(),
            "alt" => self.alt_modifier_glyph(),
            "shift" => self.shift_modifier_glyph(),
            other => other,
        }
    }

    pub fn format_shortcut_display(&self, mods: &[String], key: &str) -> String {
        let parts: Vec<&str> = mods
            .iter()
            .map(|m| self.format_modifier(m.as_str()))
            .collect();
        let k = if key.eq_ignore_ascii_case("space") {
            "Space".to_owned()
        } else {
            key.to_ascii_uppercase()
        };
        format!("{}{k}", parts.join(""))
    }

    pub const fn sphere_shortcut_prefix(&self) -> &'static str {
        if self.uses_mac_shortcut_glyphs() {
            "⌘⌥"
        } else {
            "Ctrl+Alt+"
        }
    }

    pub const fn onboarding_shortcut_labels(&self) -> (&'static str, &'static str) {
        if self.uses_mac_shortcut_glyphs() {
            ("⌘⌥1–7", "⌘[ · ⌘, · Esc")
        } else {
            ("Ctrl+Alt+1–7", "Ctrl+[ · Ctrl+, · Esc")
        }
    }

    pub const fn pick_shortcut_label<'a>(&self, mac_keys: &'a str, other_keys: &'a str) -> &'a str {
        if self.uses_mac_shortcut_glyphs() {
            mac_keys
        } else {
            other_keys
        }
    }

    pub const fn default_quick_bar_hotkey_bound(&self) -> bool {
        !self.is_macos()
    }

    pub const fn allows_clearing_quick_bar_hotkey(&self) -> bool {
        self.is_macos()
    }

    // ---- File manager, path & executable helpers ----

    pub const fn file_manager_reveal_label(&self) -> &'static str {
        match self.host_os {
            HostOs::MacOs => "Show in Finder",
            HostOs::Windows => "Show in Explorer",
            HostOs::Linux | HostOs::Other => "Open Folder",
        }
    }

    /// Returns `(program, args)` to reveal `path` in the OS file manager without invoking a shell.
    pub fn reveal_file_command(&self, path: &Path) -> Option<(&'static str, Vec<OsString>)> {
        match self.host_os {
            HostOs::MacOs => Some((
                "/usr/bin/open",
                vec![OsString::from("-R"), path.as_os_str().to_owned()],
            )),
            HostOs::Windows => Some((
                "explorer.exe",
                vec![OsString::from("/select,"), path.as_os_str().to_owned()],
            )),
            HostOs::Linux => path
                .parent()
                .map(|parent| ("xdg-open", vec![parent.as_os_str().to_owned()])),
            HostOs::Other => None,
        }
    }

    pub const fn executable_suffix(&self) -> &'static str {
        if self.is_windows() { ".exe" } else { "" }
    }

    pub fn executable_name(&self, stem: &str) -> String {
        if self.is_windows() {
            format!("{stem}.exe")
        } else {
            stem.to_owned()
        }
    }

    pub const fn venv_bin_dir(&self) -> &'static str {
        if self.is_windows() { "Scripts" } else { "bin" }
    }

    pub const fn default_device_label(&self) -> &'static str {
        match self.host_os {
            HostOs::Windows => "Cloak on Windows",
            HostOs::Linux => "Cloak on Linux",
            HostOs::MacOs | HostOs::Other => "Cloak Desktop",
        }
    }

    pub const fn supports_apple_code_signature(&self) -> bool {
        self.is_macos()
    }

    pub const fn login_item_help_text(&self, state: LoginItem) -> &'static str {
        match state {
            LoginItem::Unavailable if self.is_macos() => "Available in the installed macOS app.",
            LoginItem::Unavailable => "Cloak couldn’t read its startup entry.",
            LoginItem::NeedsApproval => {
                "Check your system settings to allow Cloak to open at login."
            }
            _ if self.is_windows() => {
                "Registers Cloak for startup. Windows can disable it in Startup Apps."
            }
            _ => "Opens Cloak at login. Local models load on demand.",
        }
    }

    // ---- Hotkey backend status & app verification commands ----

    pub fn default_hotkey_backend_status(&self) -> GlobalHotkeyBackendStatus {
        let env = |k| std::env::var(k).ok();
        self.default_hotkey_backend_status_with_env(
            env("XDG_SESSION_TYPE").as_deref(),
            env("WAYLAND_DISPLAY").as_deref(),
            env("DISPLAY").as_deref(),
        )
    }

    pub fn default_hotkey_backend_status_with_env(
        &self,
        xdg_session_type: Option<&str>,
        wayland_display: Option<&str>,
        x11_display: Option<&str>,
    ) -> GlobalHotkeyBackendStatus {
        match self.host_os {
            HostOs::MacOs => hotkey_status(
                GlobalHotkeyScope::Global,
                "macOS Carbon RegisterEventHotKey",
                "Global (macOS Carbon)",
                "Active across all apps via Carbon RegisterEventHotKey.",
            ),
            HostOs::Windows => hotkey_status(
                GlobalHotkeyScope::Global,
                "Win32 RegisterHotKey",
                "Global (Windows Win32)",
                "Active across all desktop windows via Win32 RegisterHotKey.",
            ),
            HostOs::Linux => {
                detect_linux_hotkey_status_from_env(xdg_session_type, wayland_display, x11_display)
            }
            HostOs::Other => hotkey_status(
                GlobalHotkeyScope::InAppOnly,
                "In-app fallback",
                "In-app only",
                "Global hotkeys are not implemented on this host OS.",
            ),
        }
    }

    /// Shell and command for checking the SHA-256 of a local file.
    pub fn file_checksum_command(&self, path: &str) -> (&'static str, String) {
        match self.host_os {
            HostOs::Windows => (
                "PowerShell",
                format!(
                    "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash",
                    path.replace('\'', "''")
                ),
            ),
            HostOs::MacOs => (
                "Terminal",
                format!("shasum -a 256 '{}'", path.replace('\'', "'\\''")),
            ),
            HostOs::Linux | HostOs::Other => (
                "Terminal",
                format!("sha256sum '{}'", path.replace('\'', "'\\''")),
            ),
        }
    }

    /// Returns shell-escaped verification commands to fingerprint the running executable.
    pub fn app_fingerprint_commands(&self, path: &str) -> Vec<(&'static str, String)> {
        if path.is_empty() {
            return Vec::new();
        }
        let mut commands = vec![("App fingerprint", self.file_checksum_command(path).1)];
        if self.host_os == HostOs::MacOs {
            let escaped = path.replace('\'', "'\\''");
            commands.push((
                "Apple signature",
                format!("codesign -dvv --strict '{escaped}'"),
            ));
            commands.push((
                "Check signature",
                format!("codesign --verify --verbose '{escaped}'"),
            ));
        }
        commands
    }

    // ---- Unified updater helpers ----

    /// Returns the default signed update channel for `(is_dev, short_version)`.
    /// Identical across macOS, Windows, and Linux (`Beta` iff dev/prerelease, `Stable` otherwise).
    pub fn default_update_channel(&self, is_dev: bool, short_version: &str) -> UpdateChannel {
        UpdateChannel::default_for_version(is_dev, short_version)
    }

    pub const fn updater_uses_appcast(&self) -> bool {
        matches!(
            self.updater_install_mode,
            UpdaterInstallMode::MacOsAppBundle
        )
    }

    /// Whether Settings should describe updates as manual package-manager installs.
    /// On Linux, AppImage installs support direct launch, whereas `.deb`/`.rpm` system
    /// packages stay honest about manual package-manager installation.
    pub const fn updater_requires_manual_install(&self, running_as_appimage: bool) -> bool {
        match self.updater_install_mode {
            UpdaterInstallMode::MacOsAppBundle | UpdaterInstallMode::WindowsInstaller => false,
            UpdaterInstallMode::LinuxAppImageOrPackage => !running_as_appimage,
            UpdaterInstallMode::ManualOnly => true,
        }
    }

    pub fn updater_requires_manual_install_current(&self) -> bool {
        let appimage = std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty());
        self.updater_requires_manual_install(appimage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_profiles_cover_macos_windows_and_linux_deterministically() {
        let mac_arm = PlatformCapabilities::for_target(HostOs::MacOs, HostArch::Aarch64);
        assert_eq!(mac_arm.os, "macos");
        assert_eq!(mac_arm.arch, "aarch64");
        assert!(mac_arm.apple_silicon_mlx);
        assert!(mac_arm.local_darkbloom_hosting);
        assert_eq!(
            mac_arm.execution_guest_backend,
            ExecutionGuestBackend::MacOsVirtualizationFramework
        );
        assert!(mac_arm.native_dictation_helper);
        assert!(mac_arm.app_intents);
        assert!(mac_arm.applescript);
        assert!(mac_arm.airdrop_share);
        assert!(mac_arm.transparent_titlebar);
        assert!(mac_arm.login_item_requires_system_approval);
        assert_eq!(mac_arm.file_manager_reveal_label(), "Show in Finder");
        assert_eq!(mac_arm.hotkey_glyph_style, HotkeyGlyphStyle::MacSymbols);
        assert_eq!(
            mac_arm.updater_install_mode,
            UpdaterInstallMode::MacOsAppBundle
        );
        assert_eq!(mac_arm.sphere_shortcut_prefix(), "⌘⌥");
        assert_eq!(
            mac_arm.format_shortcut_display(&["cmd".into(), "shift".into()], "p"),
            "⌘⇧P"
        );
        assert_eq!(
            mac_arm
                .app_fingerprint_commands("/Applications/Cloak.app")
                .len(),
            3
        );
        assert!(mac_arm.supports_zkapi_sealed_vm());
        assert!(!mac_arm.supports_offline_media_search_pack());

        let mac_intel = PlatformCapabilities::for_target(HostOs::MacOs, HostArch::X86_64);
        assert!(!mac_intel.apple_silicon_mlx);
        assert!(!mac_intel.local_darkbloom_hosting);
        assert_eq!(
            mac_intel.execution_guest_backend,
            ExecutionGuestBackend::Unavailable
        );
        assert!(mac_intel.airdrop_share);

        let win = PlatformCapabilities::for_target(HostOs::Windows, HostArch::X86_64);
        assert_eq!(win.os, "windows");
        assert_eq!(win.arch, "x86_64");
        assert!(!win.apple_silicon_mlx);
        assert!(!win.local_darkbloom_hosting);
        assert_eq!(
            win.execution_guest_backend,
            ExecutionGuestBackend::WindowsHyperVHcs
        );
        assert!(!win.native_dictation_helper);
        assert!(!win.app_intents);
        assert!(!win.applescript);
        assert!(!win.airdrop_share);
        assert!(!win.transparent_titlebar);
        assert!(!win.login_item_requires_system_approval);
        assert_eq!(win.file_manager_reveal_label(), "Show in Explorer");
        assert_eq!(win.hotkey_glyph_style, HotkeyGlyphStyle::WindowsText);
        assert_eq!(
            win.updater_install_mode,
            UpdaterInstallMode::WindowsInstaller
        );
        assert_eq!(win.sphere_shortcut_prefix(), "Ctrl+Alt+");
        assert_eq!(
            win.format_shortcut_display(&["cmd".into(), "ctrl".into(), "shift".into()], "p"),
            "Win+Ctrl+Shift+P"
        );
        assert_eq!(win.executable_name("cloak-handoff"), "cloak-handoff.exe");
        assert_eq!(win.venv_bin_dir(), "Scripts");
        assert!(win.supports_offline_media_search_pack());
        assert!(!win.supports_zkapi_sealed_vm());
        let win_cmds = win.app_fingerprint_commands(r"C:\Program Files\O'Cloak\cloak-desktop.exe");
        assert_eq!(win_cmds.len(), 1);
        assert!(win_cmds[0].1.contains("Get-FileHash -Algorithm SHA256"));
        assert!(win_cmds[0].1.contains("O''Cloak"));

        let linux = PlatformCapabilities::for_target(HostOs::Linux, HostArch::X86_64);
        assert_eq!(linux.os, "linux");
        assert_eq!(linux.arch, "x86_64");
        assert!(linux.requires_zero_gtk3);
        assert!(!linux.apple_silicon_mlx);
        assert!(!linux.local_darkbloom_hosting);
        assert_eq!(
            linux.execution_guest_backend,
            ExecutionGuestBackend::LinuxKvmFirecracker
        );
        assert!(!linux.airdrop_share);
        assert!(!linux.transparent_titlebar);
        assert_eq!(linux.file_manager_reveal_label(), "Open Folder");
        assert_eq!(linux.hotkey_glyph_style, HotkeyGlyphStyle::LinuxText);
        assert_eq!(
            linux.updater_install_mode,
            UpdaterInstallMode::LinuxAppImageOrPackage
        );
        assert_eq!(
            linux.format_shortcut_display(&["cmd".into(), "alt".into()], "space"),
            "Super+Alt+Space"
        );
        assert_eq!(linux.executable_name("cloak-handoff"), "cloak-handoff");
        assert_eq!(linux.venv_bin_dir(), "bin");
        assert!(linux.updater_requires_manual_install(false));
        assert!(!linux.updater_requires_manual_install(true));
        let lin_cmds = linux.app_fingerprint_commands("/usr/bin/cloak-desktop");
        assert_eq!(
            lin_cmds,
            vec![(
                "App fingerprint",
                "sha256sum '/usr/bin/cloak-desktop'".into()
            )]
        );

        let wayland =
            linux.default_hotkey_backend_status_with_env(Some("wayland"), Some("wayland-0"), None);
        assert_eq!(wayland.scope, GlobalHotkeyScope::InAppOnly);
        let x11 = linux.default_hotkey_backend_status_with_env(Some("x11"), None, Some(":0"));
        assert_eq!(x11.scope, GlobalHotkeyScope::Global);
        assert_eq!(
            mac_arm.default_hotkey_backend_status().scope,
            GlobalHotkeyScope::Global
        );
        assert_eq!(
            win.default_hotkey_backend_status().scope,
            GlobalHotkeyScope::Global
        );
    }

    #[test]
    fn default_update_channel_is_identical_across_all_three_oses() {
        let profiles = [
            PlatformCapabilities::for_target(HostOs::MacOs, HostArch::Aarch64),
            PlatformCapabilities::for_target(HostOs::Windows, HostArch::X86_64),
            PlatformCapabilities::for_target(HostOs::Linux, HostArch::X86_64),
        ];
        for caps in &profiles {
            assert_eq!(
                caps.default_update_channel(false, "0.12.0"),
                UpdateChannel::Stable,
                "stable release must select Stable on {}",
                caps.os
            );
            assert_eq!(
                caps.default_update_channel(true, "0.12.0"),
                UpdateChannel::Beta,
                "dev build must select Beta on {}",
                caps.os
            );
            assert_eq!(
                caps.default_update_channel(false, "0.12.0-beta.1"),
                UpdateChannel::Beta,
                "prerelease version must select Beta on {}",
                caps.os
            );
            assert_eq!(
                caps.default_update_channel(false, "0.12.0-dev"),
                UpdateChannel::Beta,
                "dev-tagged version must select Beta on {}",
                caps.os
            );
        }
    }

    #[test]
    fn optional_pack_capabilities_and_overrides_are_extensible() {
        let linux = PlatformCapabilities::for_target(HostOs::Linux, HostArch::X86_64)
            .with_optional_pack("CUDA-LLAMA")
            .with_optional_packs(["zkapi-sealed-vm", "qvac-media-v1"]);
        assert!(linux.has_optional_pack("cuda-llama"));
        assert!(linux.supports_zkapi_sealed_vm());
        assert!(linux.supports_offline_media_search_pack());

        let intel_mac = PlatformCapabilities::for_target(HostOs::MacOs, HostArch::X86_64)
            .with_optional_pack("zkapi-sealed-vm")
            .with_override(|c| c.local_darkbloom_hosting = true);
        assert!(intel_mac.local_darkbloom_hosting);
        assert!(intel_mac.has_optional_pack("zkapi-sealed-vm"));
    }
}
