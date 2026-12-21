//! Cross-OS platform adapter traits, hardware custody, lifecycle hooks, PKCE handoff,
//! lossless legacy migration, and shell chrome controllers for the Cloak GPUI desktop shell.

pub mod chrome;
pub mod linux;
#[cfg(not(target_os = "macos"))]
pub mod login_item;
#[cfg(not(target_os = "macos"))]
pub use login_item::LoginItem;
#[cfg(target_os = "macos")]
pub use macos::LoginItem;
pub mod macos;
pub mod macos_keychain;
pub mod migration;
pub mod passkey;
pub mod windows;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[cfg(target_os = "linux")]
use linux::{
    LinuxGlobalHotkeyBackend as NativeHotkeys, LinuxNativeTray as NativeTray,
    post_linux_redacted_notification as post_notification,
};
#[cfg(target_os = "macos")]
use macos::{
    MacOsCarbonHotkeyBackend as NativeHotkeys, MacOsNativeTray as NativeTray,
    post_macos_redacted_notification as post_notification,
};
#[cfg(target_os = "windows")]
use windows::{
    WindowsGlobalHotkeyBackend as NativeHotkeys, WindowsNativeTray as NativeTray,
    post_windows_redacted_notification as post_notification,
};

pub const MAX_DEEP_LINK_BYTES: usize = 2048;
pub const DEFAULT_PKCE_TTL_SECS: u64 = 300;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("platform capability unavailable: {0}")]
    Unavailable(String),
    #[error("owner authentication denied or cancelled: {0}")]
    AuthDenied(String),
    #[error("secret not found for service '{service}' account '{account}'")]
    SecretNotFound { service: String, account: String },
    #[error("platform storage error: {0}")]
    Storage(String),
    #[error("secret store locked; refusing to rotate or overwrite existing keys: {0}")]
    StoreLocked(String),
    #[error("invalid platform input: {0}")]
    InvalidInput(String),
    #[error("unsupported on {0}")]
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayBackend {
    TrayIconNative,
    LinuxKsniDbus,
    HeadlessStub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxBackend {
    MacOsSeatbeltAndVirtualization,
    WindowsAppContainer,
    LinuxBwrapLandlockAppArmor,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub os: &'static str,
    pub arch: &'static str,
    pub tray_backend: TrayBackend,
    pub sandbox_backend: SandboxBackend,
    pub supports_macos_keychain_migration: bool,
    pub requires_zero_gtk3: bool,
}

impl PlatformCapabilities {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        let (tray_backend, sandbox_backend) = (
            TrayBackend::TrayIconNative,
            SandboxBackend::MacOsSeatbeltAndVirtualization,
        );
        #[cfg(target_os = "windows")]
        let (tray_backend, sandbox_backend) = (
            TrayBackend::TrayIconNative,
            SandboxBackend::WindowsAppContainer,
        );
        #[cfg(target_os = "linux")]
        let (tray_backend, sandbox_backend) = (
            TrayBackend::LinuxKsniDbus,
            SandboxBackend::LinuxBwrapLandlockAppArmor,
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        let (tray_backend, sandbox_backend) = (TrayBackend::HeadlessStub, SandboxBackend::None);
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            tray_backend,
            sandbox_backend,
            supports_macos_keychain_migration: cfg!(target_os = "macos"),
            requires_zero_gtk3: cfg!(target_os = "linux"),
        }
    }
}

fn lock_storage<'a, T>(
    storage: &'a Mutex<T>,
    error: &str,
) -> Result<MutexGuard<'a, T>, PlatformError> {
    storage
        .lock()
        .map_err(|_| PlatformError::Storage(error.into()))
}

/// Abstract OS secret storage boundary (Keychain / DPAPI / Freedesktop Secret Service `oo7`).
pub trait SecretVault: Send + Sync {
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, PlatformError>;
    fn set_secret(&self, service: &str, account: &str, value: &str) -> Result<(), PlatformError>;
    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, PlatformError>;

    /// Non-interactive presence check; never creates or overwrites an unreadable store.
    fn has_secret_non_interactive(
        &self,
        service: &str,
        account: &str,
    ) -> Result<bool, PlatformError> {
        Ok(self.get_secret(service, account)?.is_some())
    }
}

/// Hardware custody metadata matching `ShieldedWalletHardwareCustody.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareCustodyMetadata {
    pub custody_model: String,
    pub vendor: String,
    pub model: String,
    pub transport: String,
    pub firmware_version: String,
    #[serde(default)]
    pub app_version: Option<String>,
    pub account_index: u32,
    pub derivation_path: String,
    pub device_address: String,
    pub secure_enclave_wrapped: bool,
}

/// Envelope written by macOS `ShieldedSecureEnclaveWrapper` (version 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShieldedSecureEnclaveEnvelope {
    pub version: u32,
    pub wrapped_with_secure_enclave: bool,
    pub key_tag: String,
    pub ciphertext_base64: String,
    pub metadata: HardwareCustodyMetadata,
}

impl ShieldedSecureEnclaveEnvelope {
    pub const FORMAT_VERSION: u32 = 1;
    pub const ALGORITHM: &'static str = "eciesEncryptionCofactorX963SHA256AESGCM";

    pub fn validate(&self) -> Result<(), PlatformError> {
        if self.version != Self::FORMAT_VERSION || !self.wrapped_with_secure_enclave {
            return Err(PlatformError::InvalidInput(
                "invalid Secure Enclave envelope header".into(),
            ));
        }
        if self.key_tag.trim().is_empty() || self.ciphertext_base64.trim().is_empty() {
            return Err(PlatformError::InvalidInput(
                "Secure Enclave envelope missing keyTag or ciphertext".into(),
            ));
        }
        Ok(())
    }
}

pub trait HardwareCustodyUnwrap: Send + Sync {
    fn is_hardware_enclave_available(&self) -> bool;
    fn unwrap_secure_enclave(
        &self,
        envelope: &ShieldedSecureEnclaveEnvelope,
    ) -> Result<Vec<u8>, PlatformError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresenceMechanism {
    TouchId,
    WindowsHello,
    PolkitPam,
    PasscodeFallback,
    Unavailable,
}

/// Abstract owner presence prompt (Touch ID / Windows Hello / Polkit-PAM -> `ApprovalBindingV3`).
pub trait OwnerPresenceAuth: Send + Sync {
    fn verify_presence(
        &self,
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError>;

    fn verify_presence_evidence(
        &self,
        owner_principal_id: &str,
        device_id: &str,
        reason: &str,
        auth_generation: u64,
        nonce: &str,
    ) -> Result<PresenceEvidencePayload, PlatformError> {
        if owner_principal_id.trim().is_empty()
            || device_id.trim().is_empty()
            || nonce.trim().is_empty()
        {
            return Err(PlatformError::InvalidInput(
                "owner presence evidence requires non-empty principal, device, and nonce".into(),
            ));
        }
        let res = self.verify_presence(reason, auth_generation)?;
        if !res.verified || res.auth_generation != auth_generation {
            return Err(PlatformError::AuthDenied(
                "owner presence did not match active authorization generation".into(),
            ));
        }
        let lower = res.mechanism.to_ascii_lowercase();
        let mechanism = if lower.contains("touch") {
            PresenceMechanism::TouchId
        } else if lower.contains("hello") {
            PresenceMechanism::WindowsHello
        } else if lower.contains("polkit") || lower.contains("pam") {
            PresenceMechanism::PolkitPam
        } else if lower.contains("passcode") {
            PresenceMechanism::PasscodeFallback
        } else {
            return Err(PlatformError::Unavailable(
                "unrecognized or unavailable owner presence mechanism".into(),
            ));
        };
        Ok(PresenceEvidencePayload {
            owner_principal_id: owner_principal_id.to_owned(),
            device_id: device_id.to_owned(),
            auth_generation: res.auth_generation,
            verified: true,
            mechanism,
            attested_at_unix: now_unix_secs(),
            nonce: nonce.to_owned(),
            reason: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerPresenceResult {
    pub auth_generation: u64,
    pub verified: bool,
    pub mechanism: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceEvidencePayload {
    pub owner_principal_id: String,
    pub device_id: String,
    pub auth_generation: u64,
    pub verified: bool,
    pub mechanism: PresenceMechanism,
    pub attested_at_unix: u64,
    pub nonce: String,
    pub reason: Option<String>,
}

/// Abstract owned clipboard secret guard (Wayland-safe, clears only Cloak-owned secrets).
pub trait ClipboardGuard: Send + Sync {
    fn write_owned_secret(&self, secret: &str) -> Result<(), PlatformError>;
    fn clear_owned_secret(&self) -> Result<bool, PlatformError>;
}

macro_rules! impl_owned_clipboard_guard {
    ($name:ident) => {
        #[derive(Default)]
        pub struct $name {
            owned_sha256: std::sync::Mutex<Option<[u8; 32]>>,
        }
        impl $name {
            pub fn matches_owned_secret(&self, candidate: &str) -> bool {
                let digest = crate::sha256_bytes(candidate.as_bytes());
                self.owned_sha256
                    .lock()
                    .is_ok_and(|saved| *saved == Some(digest))
            }
        }
        impl crate::ClipboardGuard for $name {
            fn write_owned_secret(&self, secret: &str) -> Result<(), crate::PlatformError> {
                *crate::lock_storage(&self.owned_sha256, "clipboard guard poisoned")? =
                    Some(crate::sha256_bytes(secret.as_bytes()));
                Ok(())
            }
            fn clear_owned_secret(&self) -> Result<bool, crate::PlatformError> {
                let mut saved =
                    crate::lock_storage(&self.owned_sha256, "clipboard guard poisoned")?;
                Ok(saved.take().is_some())
            }
        }
    };
}
pub(crate) use impl_owned_clipboard_guard;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardSafetyPosture {
    pub backend: String,
    pub tracks_ownership_sequence: bool,
    pub excludes_os_history: bool,
    pub wayland_data_control_restricted: bool,
    pub summary: String,
}

pub trait NotificationSink: Send + Sync {
    fn post_redacted(&self, id: &str, title: &str, body: &str) -> Result<(), PlatformError>;
}

/// Strips control characters and truncates text passed to OS notification APIs.
pub fn sanitize_notification_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

/// Zero-dependency native OS notification sink delivering strictly redacted banners
/// (macOS `UNUserNotificationCenter` / argv `osascript`, Windows tray balloon / WinRT toast,
/// Linux `notify-send` / `gdbus` over `org.freedesktop.Notifications`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeNotificationSink {
    pub app_id: String,
    pub app_name: String,
}

impl Default for NativeNotificationSink {
    fn default() -> Self {
        Self {
            app_id: "sh.regents.cloak".into(),
            app_name: "Regents Cloak".into(),
        }
    }
}

impl NativeNotificationSink {
    pub fn post_redacted_with_sound(
        &self,
        id: &str,
        title: &str,
        body: &str,
        play_sound: bool,
    ) -> Result<(), PlatformError> {
        let clean_id = sanitize_notification_text(id, 128);
        let clean_title = sanitize_notification_text(title, 120);
        let clean_body = sanitize_notification_text(body, 240);
        if clean_id.is_empty() || clean_title.is_empty() {
            return Err(PlatformError::InvalidInput(
                "notification requires non-empty id and title".into(),
            ));
        }
        #[cfg(target_os = "macos")]
        let sender = &clean_id;
        #[cfg(target_os = "windows")]
        let (app, default) = (
            sanitize_notification_text(&self.app_id, 120),
            windows::WINDOWS_APP_USER_MODEL_ID,
        );
        #[cfg(target_os = "linux")]
        let (app, default) = (
            sanitize_notification_text(&self.app_name, 80),
            "Regents Cloak",
        );
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let sender = if app.is_empty() { default } else { &app };
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            post_notification(sender, &clean_title, &clean_body, play_sound)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = (clean_body, play_sound);
            Err(PlatformError::Unsupported("unsupported host OS"))
        }
    }
}

impl NotificationSink for NativeNotificationSink {
    fn post_redacted(&self, id: &str, title: &str, body: &str) -> Result<(), PlatformError> {
        self.post_redacted_with_sound(id, title, body, true)
    }
}

/// Typed action emitted when the user activates an item in the native OS menu bar / system tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayAction {
    OpenCloak,
    OpenChat,
    ToggleDoor,
    OpenQuickBar,
    OpenCommandWheel,
    ShowLocal,
    ShowWork,
    ShowCloud,
    ShowPrivateFunds,
    CheckUpdates,
    OpenSettings,
    LockNow,
    Quit,
}

impl TrayAction {
    const fn metadata(self) -> (i32, &'static str) {
        match self {
            Self::OpenCloak => (1, "tray.open_cloak"),
            Self::OpenChat => (2, "tray.show_chat"),
            Self::ToggleDoor => (3, "tray.toggle_door"),
            Self::OpenQuickBar => (4, "tray.quick_bar"),
            Self::OpenCommandWheel => (5, "tray.command_wheel"),
            Self::ShowLocal => (6, "tray.show_local"),
            Self::ShowWork => (7, "tray.show_work"),
            Self::ShowCloud => (8, "tray.show_cloud"),
            Self::ShowPrivateFunds => (9, "tray.show_private_funds"),
            Self::CheckUpdates => (10, "tray.check_updates"),
            Self::OpenSettings => (11, "tray.show_settings"),
            Self::LockNow => (12, "tray.lock_now"),
            Self::Quit => (13, "tray.quit"),
        }
    }

    pub const fn tag(self) -> i32 {
        self.metadata().0
    }

    pub const fn from_tag(tag: isize) -> Option<Self> {
        match tag {
            1 => Some(Self::OpenCloak),
            2 => Some(Self::OpenChat),
            3 => Some(Self::ToggleDoor),
            4 => Some(Self::OpenQuickBar),
            5 => Some(Self::OpenCommandWheel),
            6 => Some(Self::ShowLocal),
            7 => Some(Self::ShowWork),
            8 => Some(Self::ShowCloud),
            9 => Some(Self::ShowPrivateFunds),
            10 => Some(Self::CheckUpdates),
            11 => Some(Self::OpenSettings),
            12 => Some(Self::LockNow),
            13 => Some(Self::Quit),
            _ => None,
        }
    }

    pub const fn action_key(self) -> &'static str {
        self.metadata().1
    }
}

/// Single-source native tray menu row shared by macOS, Windows, and Linux backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuEntry {
    pub tag: i32,
    pub label: String,
    pub enabled: bool,
    pub is_separator: bool,
    pub key_equivalent: &'static str,
}

/// Live state snapshot reflected in the native OS menu bar / system tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayMenuState {
    pub door_port: u16,
    pub door_running: bool,
    pub door_paused: bool,
    pub door_suspended: bool,
    pub offline_session: bool,
    pub locked: bool,
    pub update_allowed: bool,
    pub available_version: Option<String>,
    pub profile_label: String,
}

impl Default for TrayMenuState {
    fn default() -> Self {
        Self {
            door_port: 8742,
            door_running: false,
            door_paused: false,
            door_suspended: false,
            offline_session: false,
            locked: false,
            update_allowed: false,
            available_version: None,
            profile_label: "Local only".into(),
        }
    }
}

/// Launch configuration isolating dev/prod menu bar and tray handles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeTrayConfig {
    pub bundle_id: String,
    pub display_name: String,
    pub dev_letter: Option<char>,
    pub is_dev: bool,
    pub initial_state: TrayMenuState,
}

/// Honest attachment status returned by [`NativeTrayHandle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrayStatus {
    Attached {
        backend: TrayBackend,
        detail: String,
    },
    Unavailable {
        reason: String,
    },
}

/// Thread-safe callback invoked when the user clicks a native tray menu item.
pub type TrayEventCallback = Arc<dyn Fn(TrayAction) + Send + Sync>;

/// Formats the single concise CloakDoor status line used in the native tray menu.
pub fn format_tray_door_status(state: &TrayMenuState) -> (String, bool) {
    let (status, enabled) = if state.offline_session {
        ("Offline", false)
    } else if state.door_suspended || state.locked {
        ("Locked", false)
    } else if state.door_running {
        ("Running", true)
    } else if state.door_paused {
        ("Paused", true)
    } else {
        ("Stopped", true)
    };
    let port = state.door_port;
    (format!("CloakDoor: localhost:{port} ({status})"), enabled)
}

/// Builds the canonical native tray menu layout with zero redundant status clutter.
pub fn build_native_tray_menu(state: &TrayMenuState, is_macos: bool) -> Vec<TrayMenuEntry> {
    use TrayAction::*;

    let entry =
        |action: TrayAction, label: String, enabled: bool, key: &'static str| TrayMenuEntry {
            tag: action.tag(),
            label,
            enabled,
            is_separator: false,
            key_equivalent: if is_macos { key } else { "" },
        };
    let sep = || TrayMenuEntry {
        tag: 0,
        label: String::new(),
        enabled: false,
        is_separator: true,
        key_equivalent: "",
    };
    let (door_label, door_enabled) = format_tray_door_status(state);
    let update_label = match state
        .available_version
        .as_deref()
        .filter(|v| state.update_allowed && !v.trim().is_empty())
    {
        Some(v) if v.starts_with('v') => format!("Update Available {v}"),
        Some(v) => format!("Update Available v{v}"),
        None => "Check for Updates…".into(),
    };
    // The macOS Quick Bar shortcut is optional and can be reassigned in Settings.
    let (quick_label, wheel_label) = if is_macos {
        ("Quick Bar", "Command Wheel (⌥⇧Space)")
    } else {
        ("Quick Bar (Alt+Space)", "Command Wheel (Alt+Shift+Space)")
    };
    let unlocked = !state.locked;
    vec![
        entry(OpenCloak, "Open Cloak".into(), true, ""),
        entry(OpenChat, "Open Chat".into(), true, ""),
        entry(ToggleDoor, door_label, door_enabled, ""),
        sep(),
        entry(OpenQuickBar, quick_label.into(), unlocked, ""),
        entry(OpenCommandWheel, wheel_label.into(), unlocked, ""),
        sep(),
        entry(ShowLocal, "Local".into(), true, ""),
        entry(ShowWork, "Work".into(), true, ""),
        entry(ShowCloud, "Cloud".into(), true, ""),
        entry(ShowPrivateFunds, "Private Funds".into(), true, ""),
        sep(),
        entry(CheckUpdates, update_label, unlocked, ""),
        entry(OpenSettings, "Settings…".into(), true, ","),
        sep(),
        entry(LockNow, "Lock Now".into(), unlocked, ""),
        entry(Quit, "Quit Cloak".into(), true, "q"),
    ]
}

/// Cross-platform zero-dependency handle to the live OS menu bar / system tray icon.
/// Automatically removes the OS tray icon on `Drop`.
pub struct NativeTrayHandle {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    inner: NativeTray,
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    status: TrayStatus,
}

impl NativeTrayHandle {
    pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            Self {
                inner: NativeTray::attach(config, callback),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = (config, callback);
            Self {
                status: TrayStatus::Unavailable {
                    reason: "Native system tray is not supported on this host OS.".into(),
                },
            }
        }
    }

    pub fn attach_channel(
        config: NativeTrayConfig,
    ) -> (Self, std::sync::mpsc::Receiver<TrayAction>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = Self::attach(
            config,
            Arc::new(move |action| {
                let _ = tx.send(action);
            }),
        );
        (handle, rx)
    }

    pub fn status(&self) -> TrayStatus {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            self.inner.status()
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            self.status.clone()
        }
    }

    #[cfg(target_os = "macos")]
    pub fn set_visible(&self, visible: bool) {
        self.inner.set_visible(visible);
    }

    pub fn update(&self, state: &TrayMenuState) {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        self.inner.update(state);
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let _ = state;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemLifecycleTrigger {
    SystemSleep,
    ScreenLock,
    SessionLock,
    UserSwitch,
    WindowHidden,
    ProfileDowngradedToLocal,
    OfflineSessionEnabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeardownRecord {
    pub generation: u64,
    pub trigger: SystemLifecycleTrigger,
    pub clipboard_cleared: bool,
    pub pkce_purged: usize,
    pub hooks_invoked: usize,
}

type TeardownHookFn = Arc<dyn Fn(SystemLifecycleTrigger, u64) + Send + Sync>;

/// Unconditional Sleep/Lock/Hide teardown coordinator with monotonic generation fencing.
#[derive(Default)]
pub struct TeardownDispatcher {
    generation: AtomicU64,
    hooks: Mutex<Vec<TeardownHookFn>>,
    history: Mutex<Vec<TeardownRecord>>,
}

impl TeardownDispatcher {
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn register_hook(&self, hook: TeardownHookFn) {
        if let Ok(mut list) = self.hooks.lock() {
            list.push(hook);
        }
    }

    pub fn trigger(
        &self,
        trigger: SystemLifecycleTrigger,
        clipboard: Option<&dyn ClipboardGuard>,
        pkce_store: Option<&PkceHandoffStore>,
    ) -> TeardownRecord {
        let next_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let clipboard_cleared = clipboard
            .and_then(|c| c.clear_owned_secret().ok())
            .unwrap_or(false);
        let pkce_purged = pkce_store.map(|s| s.purge_all()).unwrap_or(0);
        let snapshot: Vec<TeardownHookFn> =
            self.hooks.lock().map(|l| l.clone()).unwrap_or_default();
        for hook in &snapshot {
            hook(trigger, next_gen);
        }
        let rec = TeardownRecord {
            generation: next_gen,
            trigger,
            clipboard_cleared,
            pkce_purged,
            hooks_invoked: snapshot.len(),
        };
        if let Ok(mut hist) = self.history.lock() {
            if hist.len() >= 32 {
                hist.remove(0);
            }
            hist.push(rec.clone());
        }
        rec
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalHotkeySpec {
    pub action_id: String,
    pub display_keys: String,
    pub modifiers: Vec<String>,
    pub key: String,
    pub hold_flick_supported: bool,
}

fn shortcut_label(macos: &str, other: &str) -> String {
    if cfg!(target_os = "macos") {
        macos
    } else {
        other
    }
    .into()
}

impl GlobalHotkeySpec {
    pub fn default_quick_bar() -> Self {
        Self {
            action_id: "quick_bar".into(),
            display_keys: shortcut_label("⌥Space", "Alt+Space"),
            modifiers: vec!["alt".into()],
            key: "space".into(),
            hold_flick_supported: false,
        }
    }

    pub fn default_command_wheel() -> Self {
        Self {
            action_id: "command_wheel".into(),
            display_keys: shortcut_label("⌥⇧Space", "Alt+Shift+Space"),
            modifiers: vec!["alt".into(), "shift".into()],
            key: "space".into(),
            hold_flick_supported: true,
        }
    }

    pub fn default_pop_out_chat() -> Self {
        Self {
            action_id: "pop_out_chat".into(),
            display_keys: shortcut_label("⌘⇧P", "Ctrl+Shift+P"),
            modifiers: vec![shortcut_label("cmd", "ctrl"), "shift".into()],
            key: "p".into(),
            hold_flick_supported: false,
        }
    }

    /// Canonical sorted lowercase modifier set for order-independent collision detection.
    pub fn normalized_modifiers(&self) -> Vec<String> {
        let set: BTreeSet<String> = self
            .modifiers
            .iter()
            .map(|m| match m.trim().to_ascii_lowercase().as_str() {
                "super" | "meta" => "cmd".to_owned(),
                other => other.to_owned(),
            })
            .filter(|m| !m.is_empty())
            .collect();
        set.into_iter().collect()
    }

    /// Canonical `(lowercase_key, sorted_lowercase_modifiers)` chord identity.
    pub fn canonical_chord(&self) -> (String, Vec<String>) {
        (
            normalize_hotkey_key_name(&self.key),
            self.normalized_modifiers(),
        )
    }

    /// Matches a live keystroke `(raw_key, platform_cmd, ctrl, alt, shift)` against this spec.
    pub fn matches_chord(
        &self,
        raw_key: &str,
        platform_cmd: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> bool {
        let norm_key = normalize_hotkey_key_name(raw_key);
        let spec_key = normalize_hotkey_key_name(&self.key);
        if norm_key.is_empty() || norm_key != spec_key {
            return false;
        }
        let (mut want_cmd, mut want_ctrl, mut want_alt, mut want_shift) =
            (false, false, false, false);
        for m in &self.modifiers {
            match m.trim().to_ascii_lowercase().as_str() {
                "cmd" | "super" | "meta" => want_cmd = true,
                "ctrl" => want_ctrl = true,
                "alt" => want_alt = true,
                "shift" => want_shift = true,
                _ => return false,
            }
        }
        platform_cmd == want_cmd && ctrl == want_ctrl && alt == want_alt && shift == want_shift
    }

    pub fn validate(&self) -> Result<(), PlatformError> {
        let invalid = |message: &str| Err(PlatformError::InvalidInput(message.into()));
        let lower_key = normalize_hotkey_key_name(&self.key);
        if self.action_id.trim().is_empty() || lower_key.is_empty() {
            return invalid("shortcut requires an action and a key");
        }
        let mods = self.normalized_modifiers();
        if mods.is_empty() {
            return invalid("global shortcuts require at least one modifier key");
        }
        if mods
            .iter()
            .any(|modifier| !matches!(modifier.as_str(), "cmd" | "ctrl" | "alt" | "shift"))
        {
            return invalid("global shortcut contains an unsupported modifier");
        }
        let is_function_key = lower_key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n));
        if mods.len() == 1 && mods[0] == "shift" && !is_function_key {
            return invalid("Shift alone cannot be bound as a global shortcut for text keys");
        }
        let reserved = (mods.len() == 1
            && matches!(mods[0].as_str(), "cmd" | "ctrl")
            && matches!(lower_key.as_str(), "q" | "w" | "c" | "v" | "x" | "tab"))
            || (mods.len() == 1 && mods[0] == "alt" && lower_key == "f4");
        if reserved {
            return Err(PlatformError::InvalidInput(format!(
                "shortcut '{}' conflicts with a reserved system shortcut",
                self.display_keys
            )));
        }
        Ok(())
    }
}

/// Normalizes key names across GPUI, Carbon, Win32, and X11 (`" "` -> `"space"`, etc.).
pub fn normalize_hotkey_key_name(raw: &str) -> String {
    if raw == " " {
        return "space".into();
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => String::new(),
        "space" | "spacebar" => "space".into(),
        "return" | "enter" => "enter".into(),
        "esc" | "escape" => "escape".into(),
        "arrowup" | "up" => "up".into(),
        "arrowdown" | "down" => "down".into(),
        "arrowleft" | "left" => "left".into(),
        "arrowright" | "right" => "right".into(),
        other => other.to_owned(),
    }
}

/// Scope of hotkey delivery supported by the live desktop session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlobalHotkeyScope {
    /// OS-wide global hotkeys fire even when another application has focus.
    Global,
    /// Compositor or headless session restricts grabs; shortcuts work inside Cloak windows only.
    InAppOnly,
}

/// Honest runtime report of the active host OS global hotkey backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalHotkeyBackendStatus {
    pub scope: GlobalHotkeyScope,
    pub backend_label: String,
    pub status_label: String,
    pub detail: String,
}

/// Event emitted when a registered native OS global hotkey fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalHotkeyEvent {
    pub action_id: String,
}

/// Thread-safe callback invoked by the native OS hotkey backend when a global chord fires.
pub type HotkeyEventCallback = Arc<dyn Fn(GlobalHotkeyEvent) + Send + Sync>;

pub trait GlobalHotkeyRegistry: Send + Sync {
    fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError>;
    fn unregister(&self, action_id: &str) -> Result<bool, PlatformError>;
    fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec>;
}

/// Cross-platform native OS global hotkey manager (macOS Carbon `RegisterEventHotKey`,
/// Windows Win32 `RegisterHotKey`, Linux X11 `XGrabKey` / honest Wayland `InAppOnly`).
pub struct NativeGlobalHotkeyManager {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    inner: NativeHotkeys,
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    inner: InMemoryHotkeyRegistry,
}

impl NativeGlobalHotkeyManager {
    pub fn new(callback: HotkeyEventCallback) -> Self {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            Self {
                inner: NativeHotkeys::new(callback),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = callback;
            Self {
                inner: InMemoryHotkeyRegistry::default(),
            }
        }
    }

    pub fn status(&self) -> GlobalHotkeyBackendStatus {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            self.inner.status()
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            GlobalHotkeyBackendStatus {
                scope: GlobalHotkeyScope::InAppOnly,
                backend_label: "In-app fallback".into(),
                status_label: "In-app only".into(),
                detail: "Global hotkeys are not implemented for this operating system.".into(),
            }
        }
    }

    /// Registers or rebinds `spec` atomically: if OS registration fails or conflicts, the
    /// previously active binding for `spec.action_id` remains untouched.
    pub fn rebind_atomic(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
        self.register(spec)
    }

    /// Synchronizes all active bindings to `desired`. Rolls back to previous bindings if any
    /// new chord fails OS registration.
    pub fn sync_bindings(&self, desired: &[GlobalHotkeySpec]) -> Result<(), PlatformError> {
        let previous = self.active_hotkeys();
        let desired_ids: BTreeSet<&str> = desired.iter().map(|s| s.action_id.as_str()).collect();
        let mut seen_chords = BTreeMap::new();
        for spec in desired {
            spec.validate()?;
            if let Some(other) = seen_chords.insert(spec.canonical_chord(), spec.action_id.as_str())
                && other != spec.action_id
            {
                return Err(PlatformError::InvalidInput(format!(
                    "shortcut '{}' is already bound to '{other}'",
                    spec.display_keys
                )));
            }
        }
        // Unregister removed actions first, then register/update each desired binding.
        for prev in &previous {
            if !desired_ids.contains(prev.action_id.as_str()) {
                let _ = self.unregister(&prev.action_id);
            }
        }
        // Handle swaps between two actions (e.g. A<->B) by unregistering colliding targets first.
        for mut spec in desired.iter().cloned() {
            spec.modifiers = spec.normalized_modifiers();
            let chord = spec.canonical_chord();
            for current in self.active_hotkeys() {
                if current.action_id != spec.action_id && current.canonical_chord() == chord {
                    let _ = self.unregister(&current.action_id);
                }
            }
            if let Err(err) = self.register(spec) {
                for cur in self.active_hotkeys() {
                    let _ = self.unregister(&cur.action_id);
                }
                for old in previous {
                    let _ = self.register(old);
                }
                return Err(err);
            }
        }
        Ok(())
    }
}

impl GlobalHotkeyRegistry for NativeGlobalHotkeyManager {
    fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
        self.inner.register(spec)
    }

    fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
        self.inner.unregister(action_id)
    }

    fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
        self.inner.active_hotkeys()
    }
}

#[derive(Default)]
pub struct InMemoryHotkeyRegistry {
    bindings: Mutex<BTreeMap<String, GlobalHotkeySpec>>,
}

impl GlobalHotkeyRegistry for InMemoryHotkeyRegistry {
    fn register(&self, mut spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
        spec.modifiers = spec.normalized_modifiers();
        spec.validate()?;
        let mut bindings = lock_storage(&self.bindings, "hotkey registry poisoned")?;
        let chord = spec.canonical_chord();
        for (existing_id, existing) in bindings.iter() {
            if existing_id != &spec.action_id && existing.canonical_chord() == chord {
                return Err(PlatformError::InvalidInput(format!(
                    "shortcut '{}' is already bound to '{}'",
                    spec.display_keys, existing_id
                )));
            }
        }
        bindings.insert(spec.action_id.clone(), spec);
        Ok(())
    }

    fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
        let mut bindings = lock_storage(&self.bindings, "hotkey registry poisoned")?;
        Ok(bindings.remove(action_id).is_some())
    }

    fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
        self.bindings
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }
}

/// Strictly in-memory OAuth PKCE callback payload (never `Serialize`, redacted `Debug`).
#[derive(Clone, PartialEq, Eq)]
pub struct PkceDeepLinkCallback {
    provider: String,
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    received_at_unix: u64,
    ttl_secs: u64,
}

impl PkceDeepLinkCallback {
    pub fn provider(&self) -> &str {
        &self.provider
    }
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }
    pub fn state(&self) -> Option<&str> {
        self.state.as_deref()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix.saturating_sub(self.received_at_unix) > self.ttl_secs
    }
}

impl fmt::Debug for PkceDeepLinkCallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkceDeepLinkCallback")
            .field("provider", &self.provider)
            .field("code", &self.code.as_ref().map(|_| "[REDACTED]"))
            .field("state", &self.state.as_ref().map(|_| "[REDACTED]"))
            .field("error", &self.error.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Splits a valid Cloak deep-link scheme (`cloak://`, `cloak-dev://`, or
/// `cloak-dev-<a-z>://`, ASCII case-insensitive) into `(scheme, rest)`.
pub fn split_cloak_url_scheme(raw: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = raw.split_once("://")?;
    let lower = scheme.to_ascii_lowercase();
    let valid = lower == "cloak"
        || lower == "cloak-dev"
        || lower
            .strip_prefix("cloak-dev-")
            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic());
    valid.then_some((scheme, rest))
}

#[derive(Default)]
pub struct PkceHandoffStore {
    pending: Mutex<BTreeMap<String, PkceDeepLinkCallback>>,
}

impl PkceHandoffStore {
    pub fn take(&self, provider: &str) -> Option<PkceDeepLinkCallback> {
        let now = now_unix_secs();
        let mut g = self.pending.lock().ok()?;
        g.retain(|_, v| !v.is_expired(now));
        g.remove(&provider.to_ascii_lowercase())
    }

    pub fn purge_all(&self) -> usize {
        self.pending
            .lock()
            .map(|mut g| {
                let n = g.len();
                g.clear();
                n
            })
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfinementStatus {
    pub backend: SandboxBackend,
    pub available: bool,
    pub enforces_child_death_signal: bool,
    pub network_isolation_supported: bool,
    pub vm_hypervisor_label: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfinementPlan {
    pub worker_name: String,
    pub allow_loopback_only: bool,
    pub unshare_network: bool,
    pub read_only_paths: Vec<String>,
    pub scratch_rw_paths: Vec<String>,
    pub die_with_parent: bool,
}

pub trait ConfinementAdapter: Send + Sync {
    fn probe_status(&self) -> ConfinementStatus;
    fn validate_plan(&self, plan: &ConfinementPlan) -> Result<(), PlatformError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformAutomationAction {
    StartCloak,
    PauseCloak,
    ToggleCoverTraffic,
    OpenNewChat { mode_hint: Option<String> },
    ShowChat,
    OpenFunds,
    OpenWelcomeTour,
    OpenSettings,
    QueryStatus,
    QueryIsRunning,
    SwitchSecurityProfile { profile_wire: String },
    ScrubClipboardSecrets,
    ScrubText { text: String },
    OpenQuickBar,
    UnloadLocalModels,
    OpenVoiceNotes,
    ShowAgents,
    ShowDarkbloom,
    ShowDetails,
}

/// Signed updater gate preserving `0.11.4` `AnonCloud` + `LocalOnly` + `Offline Session` parity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedUpdaterGate {
    pub check_allowed: bool,
    pub auto_check_effective: bool,
    pub paused_reason: Option<String>,
    pub pq_verification_required: bool,
}

pub fn evaluate_signed_updater_gate(
    profile_wire: &str,
    offline_session_enforced: bool,
    auto_check_requested: bool,
) -> SignedUpdaterGate {
    let paused = if offline_session_enforced {
        Some("Signed update checks are paused while Offline Session is active.")
    } else {
        match profile_wire {
            "localOnly" => Some("Signed update checks are paused under Local only."),
            "anonCloud" => Some(
                "Signed update checks use direct connections and are paused under Anonymous cloud.",
            ),
            "privateCloud" => None,
            _ => Some("Unknown security profile; signed update checks paused."),
        }
    };
    SignedUpdaterGate {
        check_allowed: paused.is_none(),
        auto_check_effective: paused.is_none() && auto_check_requested,
        paused_reason: paused.map(ToOwned::to_owned),
        pq_verification_required: true,
    }
}

type VaultEntries = BTreeMap<(String, String), String>;

#[derive(Default)]
pub struct InMemorySecretVault {
    entries: Mutex<VaultEntries>,
    locked: Mutex<bool>,
}

impl InMemorySecretVault {
    pub fn set_locked(&self, is_locked: bool) {
        if let Ok(mut g) = self.locked.lock() {
            *g = is_locked;
        }
    }

    fn ensure_unlocked(&self) -> Result<(), PlatformError> {
        let locked = lock_storage(&self.locked, "vault lock poisoned")?;
        if *locked {
            return Err(PlatformError::StoreLocked("in-memory vault locked".into()));
        }
        Ok(())
    }

    fn unlocked_entries(&self) -> Result<MutexGuard<'_, VaultEntries>, PlatformError> {
        self.ensure_unlocked()?;
        lock_storage(&self.entries, "vault lock poisoned")
    }
}

impl SecretVault for InMemorySecretVault {
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, PlatformError> {
        let entries = self.unlocked_entries()?;
        Ok(entries
            .get(&(service.to_owned(), account.to_owned()))
            .cloned())
    }

    fn set_secret(&self, service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
        let mut entries = self.unlocked_entries()?;
        entries.insert((service.to_owned(), account.to_owned()), value.to_owned());
        Ok(())
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, PlatformError> {
        let mut entries = self.unlocked_entries()?;
        Ok(entries
            .remove(&(service.to_owned(), account.to_owned()))
            .is_some())
    }

    fn has_secret_non_interactive(
        &self,
        service: &str,
        account: &str,
    ) -> Result<bool, PlatformError> {
        let entries = self.unlocked_entries()?;
        if account.is_empty() {
            Ok(entries.keys().any(|(name, _)| name == service))
        } else {
            Ok(entries.contains_key(&(service.to_owned(), account.to_owned())))
        }
    }
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Streaming zero-dependency FIPS 180-4 SHA-256 digest used for migration verification,
/// clipboard ownership hashing, and macOS profile-hash Keychain accounts.
pub(crate) struct Sha256Hasher {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256Hasher {
    pub(crate) fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.h, &block);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for chunk in chunks {
            Self::compress(&mut self.h, chunk);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    pub(crate) fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            let block = self.buf;
            Self::compress(&mut self.h, &block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.h, &block);
        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(h: &mut [u32; 8], chunk: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

pub(crate) fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize()
}

pub(crate) fn sha256_hex_digest(digest: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    sha256_hex_digest(sha256_bytes(data))
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(T[(b0 >> 2) as usize] as char);
        out.push(T[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_vault_and_platform_capabilities() {
        let vault = InMemorySecretVault::default();
        assert_eq!(vault.get_secret("svc", "acct").unwrap(), None);
        vault.set_secret("svc", "acct", "val-1").unwrap();
        assert_eq!(
            vault.get_secret("svc", "acct").unwrap().as_deref(),
            Some("val-1")
        );
        assert!(vault.delete_secret("svc", "acct").unwrap());
        assert!(!vault.delete_secret("svc", "acct").unwrap());
        let caps = PlatformCapabilities::current();
        assert_eq!(caps.os, std::env::consts::OS);
        #[cfg(target_os = "linux")]
        assert!(caps.requires_zero_gtk3);
    }
}
