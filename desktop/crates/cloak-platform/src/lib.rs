//! Cross-OS platform adapter traits, OS presence/vault/tray/hotkey primitives,
//! lossless legacy migration, and shell chrome controllers for the Cloak GPUI desktop shell.

pub mod capabilities;
pub use capabilities::{
    ExecutionGuestBackend, HostArch, HostOs, HotkeyGlyphStyle, MuseInferenceBackend,
    PlatformCapabilities, UpdateChannel, UpdaterInstallMode,
};
pub mod chrome;
pub mod interaction_sound;
pub mod linux;
pub mod local_media;
#[cfg(not(target_os = "macos"))]
pub mod login_item;
#[cfg(not(target_os = "macos"))]
pub use login_item::LoginItem;
#[cfg(target_os = "macos")]
pub use macos::LoginItem;
pub mod macos;
pub mod macos_apple_fm;
pub mod macos_keychain;
#[cfg(target_os = "macos")]
pub mod macos_live_screen;
pub mod macos_move_app;
pub mod macos_personal_data;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod macos_sealed_guest;
pub mod macos_services;
pub mod macos_widget_bridge;
pub mod migration;
pub mod passkey;
pub mod windows;

pub use macos_apple_fm::{
    APPLE_FOUNDATION_DISPLAY_LABEL, APPLE_FOUNDATION_MAX_PROMPT_CHARS,
    APPLE_INTELLIGENCE_SETTINGS_URL, AppleFoundationStatus, bound_apple_foundation_prompt,
    probe_apple_foundation_status,
};
pub use macos_move_app::{
    mounted_cloak_volume_for, prompt_move_to_applications_if_needed,
    should_prompt_move_to_applications,
};
pub use macos_personal_data::{
    PersonalDataAccessStatus, PersonalDataSource, PersonalDataStatuses,
    fetch_matching_contact_lines, fetch_open_reminder_lines, fetch_upcoming_calendar_lines,
    personal_data_statuses, request_personal_data_access,
};
pub use macos_services::{
    OsTextServiceRequest, ScrubTextFn, next_os_text_service_request, register_os_text_services,
    shutdown_os_text_services,
};
pub use macos_widget_bridge::{
    DispatchedWidgetCommand, MACOS_WIDGET_APP_GROUP, MACOS_WIDGET_DARWIN_NOTIFICATION,
    WidgetCommandKind, WidgetSnapshotPayload, claim_widget_command_id, encode_widget_snapshot_json,
    ensure_widget_url_token, next_widget_command_wakeup, parse_authenticated_widget_action_url,
    register_widget_command_observer, reload_os_widgets_and_controls,
    shutdown_widget_command_observer, take_pending_widget_command, write_widget_snapshot,
};

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use unsupported_os::{
    UnsupportedHotkeys as NativeHotkeys, UnsupportedTray as NativeTray, post_notification,
};
#[cfg(target_os = "windows")]
use windows::{
    WindowsGlobalHotkeyBackend as NativeHotkeys, WindowsNativeTray as NativeTray,
    post_windows_redacted_notification as post_notification,
};

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod unsupported_os {
    use super::*;

    pub(crate) struct UnsupportedTray;

    impl UnsupportedTray {
        pub(crate) fn attach(_: NativeTrayConfig, _: TrayEventCallback) -> Self {
            Self
        }
        pub(crate) fn status(&self) -> TrayStatus {
            TrayStatus::Unavailable {
                reason: "Native system tray is not supported on this host OS.".into(),
            }
        }
        pub(crate) fn update(&self, _: &TrayMenuState) {}
    }

    #[derive(Default)]
    pub(crate) struct UnsupportedHotkeys(InMemoryHotkeyRegistry);

    impl UnsupportedHotkeys {
        pub(crate) fn new(_: HotkeyEventCallback) -> Self {
            Self::default()
        }
        pub(crate) fn status(&self) -> GlobalHotkeyBackendStatus {
            hotkey_status(
                GlobalHotkeyScope::InAppOnly,
                "In-app fallback",
                "In-app only",
                "Global hotkeys are not implemented for this operating system.",
            )
        }
    }

    impl GlobalHotkeyRegistry for UnsupportedHotkeys {
        fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
            self.0.register(spec)
        }
        fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            self.0.unregister(action_id)
        }
        fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
            self.0.active_hotkeys()
        }
    }

    pub(crate) fn post_notification(
        _: &str,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("unsupported host OS"))
    }
}

pub const MAX_DEEP_LINK_BYTES: usize = 2048;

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

pub(crate) fn lock_storage<'a, T>(
    storage: &'a Mutex<T>,
    error: &str,
) -> Result<MutexGuard<'a, T>, PlatformError> {
    storage
        .lock()
        .map_err(|_| PlatformError::Storage(error.into()))
}

pub(crate) fn check_read_only_vault(
    read_only: bool,
    op: &str,
    label: &str,
) -> Result<(), PlatformError> {
    if read_only {
        return Err(PlatformError::Storage(format!(
            "refusing {op} on read-only {label} handle"
        )));
    }
    Ok(())
}

pub(crate) fn is_valid_keychain_field(raw: &str, allow_empty: bool) -> bool {
    (allow_empty || !raw.trim().is_empty()) && !raw.chars().any(char::is_control)
}

pub(crate) fn sanitize_presence_reason(reason: &str, label: &str) -> Result<String, PlatformError> {
    let cleaned = sanitize_notification_text(reason, 256);
    if cleaned.is_empty() {
        return Err(PlatformError::InvalidInput(format!(
            "{label} requires a reason"
        )));
    }
    Ok(cleaned)
}

pub(crate) fn env_nonempty(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| !value.trim().is_empty())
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
                Ok(
                    crate::lock_storage(&self.owned_sha256, "clipboard guard poisoned")?
                        .take()
                        .is_some(),
                )
            }
        }
    };
}
pub(crate) use impl_owned_clipboard_guard;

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

/// Zero-dependency native OS notification sink delivering strictly redacted banners.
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
        let non_empty_or = |raw: &str, max: usize, fallback: &str| {
            let s = sanitize_notification_text(raw, max);
            if s.is_empty() { fallback.to_owned() } else { s }
        };
        let sender = if cfg!(target_os = "windows") {
            non_empty_or(&self.app_id, 120, windows::WINDOWS_APP_USER_MODEL_ID)
        } else if cfg!(target_os = "linux") {
            non_empty_or(&self.app_name, 80, "Regents Cloak")
        } else {
            clean_id
        };
        post_notification(&sender, &clean_title, &clean_body, play_sound)
    }
}

/// Typed action emitted when the user activates an item in the native OS menu bar / system tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayAction {
    OpenCloak,
    OpenChat,
    ToggleDoor,
    ToggleCloudRouting,
    CycleCloudProvider,
    ToggleCloudTor,
    CloudAllowance,
    ConnectCodingAgents,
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
    PickNear,
    PickVenice,
    PickTempo,
    PickZkapi,
    StopCloudSession,
    SetAppRequests(bool),
    SetIncognito(bool),
    SetCloudRouting(bool),
    SetCloudTor(bool),
    SelectCloudRoute(usize),
    OpenProviderSettings,
    ReviewDailyCap(Option<u32>),
}

impl TrayAction {
    const ALL: [Self; 24] = {
        use TrayAction::*;
        [
            OpenCloak,
            OpenChat,
            ToggleDoor,
            ToggleCloudRouting,
            CycleCloudProvider,
            ToggleCloudTor,
            CloudAllowance,
            ConnectCodingAgents,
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
            PickNear,
            PickVenice,
            PickTempo,
            PickZkapi,
            StopCloudSession,
            OpenProviderSettings,
        ]
    };

    /// Only the fixed items in the Windows and Linux menus have numeric IDs.
    /// Interactive controls pass the full action directly to the callback.
    pub fn tag(self) -> i32 {
        Self::ALL
            .iter()
            .position(|item| *item == self)
            .map_or(0, |i| i as i32 + 1)
    }

    pub const fn from_tag(tag: isize) -> Option<Self> {
        if tag >= 1 && (tag as usize) <= Self::ALL.len() {
            Some(Self::ALL[(tag - 1) as usize])
        } else {
            None
        }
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

impl TrayMenuEntry {
    const SEPARATOR: Self = Self {
        tag: 0,
        label: String::new(),
        enabled: false,
        is_separator: true,
        key_equivalent: "",
    };
}

/// Extra controls in a native panel. Route IDs index the fixed catalog, never a
/// filtered or ranked list, so a ranking change cannot redirect an open picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayRoute {
    pub id: usize,
    pub title: &'static str,
    pub method: Option<&'static str>,
    pub selected: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TrayPanelState {
    pub incognito: bool,
    pub routed_apps: usize,
    pub routes: Vec<TrayRoute>,
    pub provider_logo: Option<(&'static [u8], bool)>,
    pub cloud_balance: Option<String>,
    pub daily_presets: &'static [u32],
}

/// Live state snapshot reflected in the native OS menu bar / system tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayMenuState {
    #[serde(skip)]
    pub panel: TrayPanelState,
    pub door_port: u16,
    pub door_running: bool,
    pub door_paused: bool,
    pub door_suspended: bool,
    pub offline_session: bool,
    pub locked: bool,
    pub update_allowed: bool,
    pub available_version: Option<String>,
    pub profile_label: String,
    #[serde(default)]
    pub cloud_routing_enabled: bool,
    #[serde(default)]
    pub cloud_route_label: String,
    #[serde(default)]
    pub cloud_next_route_label: String,
    #[serde(default)]
    pub cloud_choices: Vec<(TrayAction, String)>,
    #[serde(default)]
    pub cloud_tor_enabled: bool,
    #[serde(default)]
    pub cloud_tor_available: bool,
    #[serde(default)]
    pub cloud_can_toggle_tor: bool,
    #[serde(default)]
    pub cloud_allowance_label: String,
    #[serde(default)]
    pub cloud_has_active_session: bool,
    #[serde(default)]
    pub cloud_routing_blocked: bool,
}

impl Default for TrayMenuState {
    fn default() -> Self {
        Self {
            panel: TrayPanelState::default(),
            door_port: 8742,
            door_running: false,
            door_paused: false,
            door_suspended: false,
            offline_session: false,
            locked: false,
            update_allowed: false,
            available_version: None,
            profile_label: "Local only".into(),
            cloud_routing_enabled: false,
            cloud_route_label: "Boundless · Tempo".into(),
            cloud_next_route_label: "Boundless · Base".into(),
            cloud_choices: Vec::new(),
            cloud_tor_enabled: true,
            cloud_tor_available: false,
            cloud_can_toggle_tor: true,
            cloud_allowance_label: "Standard limits".into(),
            cloud_has_active_session: false,
            cloud_routing_blocked: false,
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

impl TrayMenuState {
    fn door_status(&self) -> (&'static str, bool) {
        if self.offline_session {
            ("Offline", false)
        } else if self.door_suspended || self.locked {
            ("Locked", false)
        } else if self.door_running {
            ("Running", true)
        } else if self.door_paused {
            ("Paused", true)
        } else {
            ("Stopped", true)
        }
    }

    fn route_names(&self) -> (&str, &str) {
        let current = if self.cloud_route_label.is_empty() {
            "Boundless · Tempo"
        } else {
            &self.cloud_route_label
        };
        let next = if self.cloud_next_route_label.is_empty() {
            "NEAR AI"
        } else {
            &self.cloud_next_route_label
        };
        (current, next)
    }

    fn transport_label(&self) -> &'static str {
        match (self.cloud_tor_enabled, self.cloud_tor_available) {
            (true, false) => "Tor unavailable",
            (true, true) => "Tor",
            (false, _) => "Direct HTTPS",
        }
    }
}

/// Formats the single concise CloakDoor status line used in the native tray menu.
pub fn format_tray_door_status(state: &TrayMenuState) -> (String, bool) {
    let (status, enabled) = state.door_status();
    (
        format!("CloakDoor: localhost:{} ({status})", state.door_port),
        enabled,
    )
}

/// Builds the canonical native tray menu layout with zero redundant status clutter.
pub fn build_native_tray_menu(state: &TrayMenuState, is_macos: bool) -> Vec<TrayMenuEntry> {
    use TrayAction::*;
    let item = |action: TrayAction, label: String, enabled, key| TrayMenuEntry {
        tag: action.tag(),
        label,
        enabled,
        is_separator: false,
        key_equivalent: if is_macos { key } else { "" },
    };
    let (door_label, door_ok) = format_tray_door_status(state);
    let upd_label = state
        .available_version
        .as_deref()
        .filter(|v| state.update_allowed && !v.trim().is_empty())
        .map_or_else(
            || "Check for Updates…".into(),
            |v| format!("Update Available v{}", v.trim_start_matches('v')),
        );
    let (quick, wheel) = if is_macos {
        ("Quick Bar", "Command Wheel (⌥⇧Space)")
    } else {
        ("Quick Bar (Alt+Space)", "Command Wheel (Alt+Shift+Space)")
    };
    let unlk = !state.locked;
    let (route_name, next_name) = state.route_names();
    let transport_tag = state.transport_label();
    let cloud_toggle_label = if !unlk {
        "Cloud Routing".into()
    } else if state.offline_session {
        "Cloud Routing: Offline".into()
    } else if state.door_paused {
        format!("Cloud Routing · Apps paused · {route_name}")
    } else if state.cloud_routing_enabled {
        format!("✓ Cloud Routing: On ({route_name} · {transport_tag})")
    } else {
        format!("Cloud Routing: Off (Local · Next: {route_name})")
    };
    let cloud_tor_label = if state.cloud_tor_enabled {
        "Use Direct HTTPS"
    } else {
        "Use Tor"
    };
    let cloud_ok = unlk && !state.offline_session && !state.cloud_routing_blocked;
    let mut rows = vec![
        item(OpenCloak, "Open Cloak".into(), true, ""),
        item(OpenChat, "Open Chat".into(), true, ""),
        item(ToggleDoor, door_label, door_ok, ""),
        TrayMenuEntry::SEPARATOR,
        item(ToggleCloudRouting, cloud_toggle_label, cloud_ok, ""),
    ];
    if unlk && !state.offline_session {
        for (action, label) in &state.cloud_choices {
            rows.push(item(*action, label.clone(), true, ""));
        }
        if next_name != route_name {
            rows.push(item(
                CycleCloudProvider,
                format!("Next Provider · {next_name}"),
                true,
                "",
            ));
        }
        rows.push(item(
            ToggleCloudTor,
            cloud_tor_label.into(),
            cloud_ok && state.cloud_can_toggle_tor,
            "",
        ));
    }
    let limits = if state.cloud_has_active_session && unlk {
        rows.push(item(
            StopCloudSession,
            format!("Stop Session · {}", state.cloud_allowance_label),
            true,
            "",
        ));
        "Spending Limits…".into()
    } else if state.cloud_allowance_label.is_empty() || !unlk {
        "Spending Limits…".into()
    } else {
        format!("Spending Limits · {}…", state.cloud_allowance_label)
    };
    rows.extend([
        item(CloudAllowance, limits, unlk, ""),
        item(
            ConnectCodingAgents,
            "Connect Coding Agents…".into(),
            unlk,
            "",
        ),
        TrayMenuEntry::SEPARATOR,
        item(OpenQuickBar, quick.into(), unlk, ""),
        item(OpenCommandWheel, wheel.into(), unlk, ""),
        TrayMenuEntry::SEPARATOR,
        item(ShowLocal, "Local".into(), true, ""),
        item(ShowWork, "Work".into(), true, ""),
        item(ShowCloud, "Cloud".into(), true, ""),
        item(ShowPrivateFunds, "Private Funds".into(), true, ""),
        TrayMenuEntry::SEPARATOR,
        item(CheckUpdates, upd_label, unlk, ""),
        item(OpenSettings, "Settings…".into(), true, ","),
        TrayMenuEntry::SEPARATOR,
        item(LockNow, "Lock Now".into(), unlk, ""),
        item(Quit, "Quit Cloak".into(), true, "q"),
    ]);
    rows
}

/// Renders the canonical 13-block Regents Crown geometry (matching `cloak-ui-kit`
/// `CROWN_13_BLOCKS`) by invoking `put(x, y)` for every solid pixel.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) fn draw_regents_crown(
    pad_x: usize,
    pad_y: usize,
    cell: usize,
    step: usize,
    mut put: impl FnMut(usize, usize),
) {
    const ROWS: [&[usize]; 3] = [&[0, 2, 4], &[0, 1, 2, 3, 4], &[0, 1, 2, 3, 4]];
    for (row, columns) in ROWS.into_iter().enumerate() {
        let top = pad_y + row * step;
        for &col in columns {
            let left = pad_x + col * step;
            for y in top..top + cell {
                for x in left..left + cell {
                    put(x, y);
                }
            }
        }
    }
}

/// Cross-platform zero-dependency handle to the live OS menu bar / system tray icon.
/// Automatically removes the OS tray icon on `Drop`.
pub struct NativeTrayHandle {
    inner: NativeTray,
}

impl NativeTrayHandle {
    pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
        Self {
            inner: NativeTray::attach(config, callback),
        }
    }

    pub fn status(&self) -> TrayStatus {
        self.inner.status()
    }

    pub fn set_visible(&self, visible: bool) {
        #[cfg(target_os = "macos")]
        self.inner.set_visible(visible);
        #[cfg(not(target_os = "macos"))]
        let _ = visible;
    }

    /// A live call owns the menu bar Stop button until it releases it with None.
    /// False means the button was pressed or is unavailable.
    pub fn voice_level(&self, level: Option<u8>) -> bool {
        #[cfg(target_os = "macos")]
        return self.inner.voice_level(level);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = level;
            false
        }
    }

    pub fn update(&self, state: &TrayMenuState) {
        self.inner.update(state);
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
    PlatformCapabilities::current()
        .pick_shortcut_label(macos, other)
        .into()
}

impl GlobalHotkeySpec {
    fn preset(id: &str, keys: (&str, &str), mods: &[&str], key: &str, hold: bool) -> Self {
        Self {
            action_id: id.into(),
            display_keys: shortcut_label(keys.0, keys.1),
            modifiers: mods.iter().map(|s| (*s).into()).collect(),
            key: key.into(),
            hold_flick_supported: hold,
        }
    }

    pub fn default_quick_bar() -> Self {
        Self::preset(
            "quick_bar",
            ("⌥Space", "Alt+Space"),
            &["alt"],
            "space",
            false,
        )
    }

    pub fn default_command_wheel() -> Self {
        let keys = ("⌥⇧Space", "Alt+Shift+Space");
        Self::preset("command_wheel", keys, &["alt", "shift"], "space", true)
    }

    pub fn default_pop_out_chat() -> Self {
        let primary = PlatformCapabilities::current().primary_modifier_name();
        Self::preset(
            "pop_out_chat",
            ("⌘⇧P", "Ctrl+Shift+P"),
            &[primary, "shift"],
            "p",
            false,
        )
    }

    /// Canonical sorted lowercase modifier set for order-independent collision detection.
    pub fn normalized_modifiers(&self) -> Vec<String> {
        let set: BTreeSet<String> = self
            .modifiers
            .iter()
            .filter_map(|m| match m.trim().to_ascii_lowercase().as_str() {
                "" => None,
                "super" | "meta" => Some("cmd".to_owned()),
                other => Some(other.to_owned()),
            })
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
        if norm_key.is_empty() || norm_key != normalize_hotkey_key_name(&self.key) {
            return false;
        }
        let (mut cmd, mut ctl, mut al, mut sh) = (false, false, false, false);
        for m in &self.modifiers {
            match m.trim().to_ascii_lowercase().as_str() {
                "cmd" | "super" | "meta" => cmd = true,
                "ctrl" => ctl = true,
                "alt" => al = true,
                "shift" => sh = true,
                _ => return false,
            }
        }
        platform_cmd == cmd && ctrl == ctl && alt == al && shift == sh
    }

    pub fn validate(&self) -> Result<(), PlatformError> {
        let invalid = |msg: &str| Err(PlatformError::InvalidInput(msg.into()));
        let lower_key = normalize_hotkey_key_name(&self.key);
        if self.action_id.trim().is_empty() || lower_key.is_empty() {
            return invalid("shortcut requires an action and a key");
        }
        let mods = self.normalized_modifiers();
        let is_fn_key = lower_key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n));
        let msg = if mods.is_empty() {
            Some("global shortcuts require at least one modifier key")
        } else if mods
            .iter()
            .any(|m| !matches!(m.as_str(), "cmd" | "ctrl" | "alt" | "shift"))
        {
            Some("global shortcut contains an unsupported modifier")
        } else if mods.len() == 1 && mods[0] == "shift" && !is_fn_key {
            Some("Shift alone cannot be bound as a global shortcut for text keys")
        } else {
            None
        };
        if let Some(m) = msg {
            return invalid(m);
        }
        let primary = PlatformCapabilities::current().primary_modifier_name();
        let key = lower_key.as_str();
        let app_command = mods.iter().any(|m| m == primary)
            && ((mods.len() == 1
                && matches!(
                    key,
                    "n" | "a" | "f" | "z" | "," | "[" | "]" | "1" | "2" | "3" | "4"
                ))
                || (mods.len() == 2
                    && mods.iter().any(|m| m == "alt")
                    && matches!(key, "s" | "1" | "2" | "3" | "4" | "5" | "6" | "7")));
        let reserved = app_command
            || (mods.len() == 1
                && matches!(mods[0].as_str(), "cmd" | "ctrl")
                && matches!(lower_key.as_str(), "q" | "w" | "c" | "v" | "x" | "tab"))
            || (mods.len() == 1 && mods[0] == "alt" && lower_key == "f4");
        if reserved {
            return Err(PlatformError::InvalidInput(format!(
                "{} is already in use. Try another shortcut.",
                self.display_keys
            )));
        }
        Ok(())
    }
}

/// Validates `spec` and converts modifiers using `[cmd, shift, alt, ctrl]` bitmasks.
pub(crate) fn map_hotkey_modifiers(
    spec: &GlobalHotkeySpec,
    bits: [u32; 4],
    os: &str,
) -> Result<(String, u32), PlatformError> {
    spec.validate()?;
    let mut mods = 0u32;
    for m in spec.normalized_modifiers() {
        match m.as_str() {
            "cmd" | "super" | "meta" => mods |= bits[0],
            "shift" => mods |= bits[1],
            "alt" => mods |= bits[2],
            "ctrl" => mods |= bits[3],
            other => {
                return Err(PlatformError::InvalidInput(format!(
                    "unsupported {os} shortcut modifier '{other}'"
                )));
            }
        }
    }
    Ok((normalize_hotkey_key_name(&spec.key), mods))
}

pub(crate) fn check_hotkey_conflict<'a>(
    existing: impl IntoIterator<Item = (&'a String, &'a GlobalHotkeySpec)>,
    spec: &GlobalHotkeySpec,
) -> Result<(), PlatformError> {
    let chord = spec.canonical_chord();
    for (existing_id, existing_spec) in existing {
        if existing_id != &spec.action_id && existing_spec.canonical_chord() == chord {
            return Err(PlatformError::InvalidInput(format!(
                "shortcut '{}' is already bound to '{existing_id}'",
                spec.display_keys
            )));
        }
    }
    Ok(())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlobalHotkeyScope {
    Global,
    InAppOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalHotkeyBackendStatus {
    pub scope: GlobalHotkeyScope,
    pub backend_label: String,
    pub status_label: String,
    pub detail: String,
}

pub(crate) fn hotkey_status(
    scope: GlobalHotkeyScope,
    backend: &str,
    status: &str,
    detail: impl Into<String>,
) -> GlobalHotkeyBackendStatus {
    GlobalHotkeyBackendStatus {
        scope,
        backend_label: backend.into(),
        status_label: status.into(),
        detail: detail.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalHotkeyEvent {
    pub action_id: String,
}

pub type HotkeyEventCallback = Arc<dyn Fn(GlobalHotkeyEvent) + Send + Sync>;

pub trait GlobalHotkeyRegistry: Send + Sync {
    fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError>;
    fn unregister(&self, action_id: &str) -> Result<bool, PlatformError>;
    fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec>;
}

/// Cross-platform native OS global hotkey manager (macOS Carbon `RegisterEventHotKey`,
/// Windows Win32 `RegisterHotKey`, Linux X11 `XGrabKey` / honest Wayland `InAppOnly`).
pub struct NativeGlobalHotkeyManager {
    inner: NativeHotkeys,
}

impl NativeGlobalHotkeyManager {
    pub fn new(callback: HotkeyEventCallback) -> Self {
        Self {
            inner: NativeHotkeys::new(callback),
        }
    }

    pub fn status(&self) -> GlobalHotkeyBackendStatus {
        self.inner.status()
    }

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
        for prev in &previous {
            if !desired_ids.contains(prev.action_id.as_str()) {
                let _ = self.unregister(&prev.action_id);
            }
        }
        for mut spec in desired.iter().cloned() {
            spec.modifiers = spec.normalized_modifiers();
            let chord = spec.canonical_chord();
            for cur in self.active_hotkeys() {
                if cur.action_id != spec.action_id && cur.canonical_chord() == chord {
                    let _ = self.unregister(&cur.action_id);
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
        check_hotkey_conflict(bindings.iter(), &spec)?;
        bindings.insert(spec.action_id.clone(), spec);
        Ok(())
    }

    fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
        Ok(lock_storage(&self.bindings, "hotkey registry poisoned")?
            .remove(action_id)
            .is_some())
    }

    fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
        self.bindings
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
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

    fn unlocked_entries(&self) -> Result<MutexGuard<'_, VaultEntries>, PlatformError> {
        if *lock_storage(&self.locked, "vault lock poisoned")? {
            return Err(PlatformError::StoreLocked("in-memory vault locked".into()));
        }
        lock_storage(&self.entries, "vault lock poisoned")
    }

    fn key(s: &str, a: &str) -> (String, String) {
        (s.to_owned(), a.to_owned())
    }
}

impl SecretVault for InMemorySecretVault {
    fn get_secret(&self, s: &str, a: &str) -> Result<Option<String>, PlatformError> {
        Ok(self.unlocked_entries()?.get(&Self::key(s, a)).cloned())
    }

    fn set_secret(&self, s: &str, a: &str, val: &str) -> Result<(), PlatformError> {
        self.unlocked_entries()?
            .insert(Self::key(s, a), val.to_owned());
        Ok(())
    }

    fn delete_secret(&self, s: &str, a: &str) -> Result<bool, PlatformError> {
        Ok(self.unlocked_entries()?.remove(&Self::key(s, a)).is_some())
    }

    fn has_secret_non_interactive(&self, s: &str, a: &str) -> Result<bool, PlatformError> {
        let map = self.unlocked_entries()?;
        Ok(if a.is_empty() {
            map.keys().any(|(name, _)| name == s)
        } else {
            map.contains_key(&Self::key(s, a))
        })
    }
}

pub(crate) fn wait_child_bounded(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
    poll_ms: u64,
    on_timeout: impl FnOnce() -> PlatformError,
    on_err: impl FnOnce(std::io::Error) -> PlatformError,
) -> Result<std::process::ExitStatus, PlatformError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(poll_ms));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(on_timeout());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(on_err(err));
            }
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn await_worker_ready<T>(
    spawned: bool,
    rx: std::sync::mpsc::Receiver<Result<T, String>>,
    stop: &std::sync::atomic::AtomicBool,
    label: &str,
) -> (Result<T, String>, bool) {
    if !spawned {
        return (Err(format!("Failed to spawn {label} thread.")), false);
    }
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(res) => (res, false),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(rx);
            (Err(format!("{label} initialization timed out.")), true)
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            (
                Err(format!("{label} thread exited before initialization.")),
                false,
            )
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn join_thread(slot: &Mutex<Option<std::thread::JoinHandle<()>>>) {
    if let Ok(mut g) = slot.lock()
        && let Some(h) = g.take()
    {
        let _ = h.join();
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) mod hotkey_worker {
    use super::{GlobalHotkeySpec, PlatformError, join_thread, lock_storage};
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::JoinHandle;

    pub(crate) type HotkeySnapshot = Arc<Mutex<BTreeMap<String, GlobalHotkeySpec>>>;
    pub(crate) type CmdQueue<K> = Arc<Mutex<VecDeque<HotkeyCmd<K>>>>;

    pub(crate) enum HotkeyCmd<K> {
        Register {
            spec: GlobalHotkeySpec,
            native: K,
            reply: mpsc::SyncSender<Result<(), PlatformError>>,
        },
        Unregister {
            action_id: String,
            reply: mpsc::SyncSender<Result<bool, PlatformError>>,
        },
        Shutdown,
    }

    pub(crate) trait HotkeyWake: Send + Sync {
        fn is_alive(&self) -> bool {
            true
        }
        fn wake(&self) -> Result<(), PlatformError>;
    }

    pub(crate) struct WorkerHandle<K, W: HotkeyWake> {
        wake: W,
        queue: CmdQueue<K>,
        snapshot: HotkeySnapshot,
        thread: Mutex<Option<JoinHandle<()>>>,
        os: &'static str,
    }

    impl<K, W: HotkeyWake> WorkerHandle<K, W> {
        pub(crate) fn new(
            wake: W,
            queue: CmdQueue<K>,
            snapshot: HotkeySnapshot,
            thread: Option<JoinHandle<()>>,
            os: &'static str,
        ) -> Self {
            Self {
                wake,
                queue,
                snapshot,
                thread: Mutex::new(thread),
                os,
            }
        }

        pub(crate) fn send_cmd(&self, cmd: HotkeyCmd<K>) -> Result<(), PlatformError> {
            if !self.wake.is_alive() {
                return Err(PlatformError::Unavailable(format!(
                    "{} global hotkey loop is unavailable",
                    self.os
                )));
            }
            lock_storage(&self.queue, "hotkey queue poisoned")?.push_back(cmd);
            self.wake.wake()
        }

        fn request<T>(
            &self,
            build: impl FnOnce(mpsc::SyncSender<Result<T, PlatformError>>) -> HotkeyCmd<K>,
        ) -> Result<T, PlatformError> {
            let (tx, rx) = mpsc::sync_channel(1);
            self.send_cmd(build(tx))?;
            rx.recv().map_err(|_| {
                PlatformError::Unavailable(format!("{} hotkey worker disconnected", self.os))
            })?
        }

        pub(crate) fn register(
            &self,
            mut spec: GlobalHotkeySpec,
            to_native: impl FnOnce(&GlobalHotkeySpec) -> Result<K, PlatformError>,
        ) -> Result<(), PlatformError> {
            spec.modifiers = spec.normalized_modifiers();
            let native = to_native(&spec)?;
            self.request(|reply| HotkeyCmd::Register {
                spec,
                native,
                reply,
            })
        }

        pub(crate) fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            self.request(|reply| HotkeyCmd::Unregister {
                action_id: action_id.to_owned(),
                reply,
            })
        }

        pub(crate) fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
            self.snapshot
                .lock()
                .map(|g| g.values().cloned().collect())
                .unwrap_or_default()
        }
    }

    impl<K, W: HotkeyWake> Drop for WorkerHandle<K, W> {
        fn drop(&mut self) {
            if self.wake.is_alive() {
                let _ = self.send_cmd(HotkeyCmd::Shutdown);
            }
            join_thread(&self.thread);
        }
    }

    pub(crate) fn pop_cmd<K>(queue: &CmdQueue<K>) -> Option<HotkeyCmd<K>> {
        queue.lock().ok().and_then(|mut q| q.pop_front())
    }

    pub(crate) fn snap_insert(snap: &HotkeySnapshot, spec: GlobalHotkeySpec) {
        if let Ok(mut g) = snap.lock() {
            g.insert(spec.action_id.clone(), spec);
        }
    }

    pub(crate) fn snap_remove(snap: &HotkeySnapshot, id: &str) {
        if let Ok(mut g) = snap.lock() {
            g.remove(id);
        }
    }

    pub(crate) fn snap_clear(snap: &HotkeySnapshot) {
        if let Ok(mut g) = snap.lock() {
            g.clear();
        }
    }
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
                Self::compress(&mut self.h, &self.buf);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for chunk in chunks {
            Self::compress(&mut self.h, chunk);
        }
        self.buf[..rem.len()].copy_from_slice(rem);
        self.buf_len = rem.len();
    }

    pub(crate) fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            Self::compress(&mut self.h, &self.buf);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.h, &self.buf);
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
        for (i, c) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*c);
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
            (hh, g, f, e, d, c, b, a) = (
                g,
                f,
                e,
                d.wrapping_add(t1),
                c,
                b,
                a,
                t1.wrapping_add(s0.wrapping_add(maj)),
            );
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
        let (b0, b1, b2) = (
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        );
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
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        for action in TrayAction::ALL {
            assert_eq!(TrayAction::from_tag(action.tag() as isize), Some(action));
        }
        assert_eq!(TrayAction::from_tag(0), None);
        assert_eq!(TrayAction::from_tag(99), None);
    }
}
